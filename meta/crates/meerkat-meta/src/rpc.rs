//! JSON-RPC request handling for both module-only and unified runtime modes.

use std::collections::{BTreeMap, BTreeSet};
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::console_aggregator::is_implicit_delegate_member;
use crate::mob_handle_runtime::{topology_restore_failed_peer_ids, topology_restore_warning_json};
use crate::runtime::{
    BigQuerySessionStoreAdapter, BigQuerySessionStoreError, ConsoleRestJsonRequest,
    ConsoleRestJsonResponse, DeliveryHistoryRequest, DeliverySendError, DeliverySendRequest,
    GatingDecideError, GatingDecideRequest, GatingDecision, GatingEvaluateRequest, GatingRiskTier,
    GatingWithdrawError, GatingWithdrawRequest, LocalJsonMemoryStoreError, MemoryIndexError,
    MemoryIndexRequest, MemoryQueryRequest, MetaRuntimeHandle, ModuleRouteError,
    ModuleRouteRequest, ROUTING_RETRY_MAX_CAP, RoutingResolveError, RoutingResolveRequest,
    RuntimeDecisionState, RuntimeRoute, RuntimeRouteMutationError, SessionPersistenceRow,
    SubscribeError, SubscribeRequest, SubscribeScope, handle_console_rest_json_route,
    route_module_call,
};
use crate::unified_runtime::{EventQuery, MobEntryRef, UnifiedRuntime};

pub(crate) mod alert_methods;
mod console_ingress;
pub(crate) mod forget_methods;
mod gating_methods;
pub(crate) mod identity_methods;
pub(crate) mod memory_methods;
pub(crate) mod memory_scope_methods;
pub(crate) mod mob_addressing;
pub(crate) mod mob_host_methods;
pub(crate) mod mob_hosting;
pub(crate) mod mob_methods;
pub(crate) mod operator_methods;
pub(crate) mod params;
pub(crate) mod pending_promotion_methods;
pub(crate) mod purge_methods;
pub(crate) mod question_set_methods;
pub(crate) mod realm_mcp_methods;
mod routing_delivery_methods;
pub(crate) mod schedule_methods;
mod session_store_methods;
pub(crate) mod storage_methods;
mod subscribe_methods;
pub(crate) mod tool_grant_methods;
pub(crate) mod topology_methods;
pub(crate) mod verdict_methods;
pub(crate) mod work_order_exchange_methods;
pub(crate) mod work_order_methods;
pub(crate) mod work_register_methods;
pub(crate) mod workgraph_methods;

pub use console_ingress::handle_console_ingress_json;
pub use identity_methods::{HOST_RPC_SURFACE, IDENTITY_REFUSED_CODE};

use gating_methods::{
    GatingParamsError, gating_audit_result, gating_decide_rpc_error, gating_withdraw_rpc_error,
    parse_gating_audit_params, parse_gating_decide_params, parse_gating_evaluate_params,
    parse_gating_pending_params, parse_gating_withdraw_params,
};
pub(crate) use gating_methods::{
    gating_commit_unconfirmed_error, gating_ids_unavailable_rpc_error, parse_gating_audit_cursor,
};
use memory_methods::{
    MemoryParamsError, agent_memory_forget_answer, agent_memory_manifest_answer,
    agent_memory_recall_answer, agent_memory_remember_answer, agent_memory_target_rpc_error,
    agent_memory_update_answer, parse_agent_memory_forget_params,
    parse_agent_memory_manifest_params, parse_agent_memory_recall_params,
    parse_agent_memory_remember_params, parse_agent_memory_update_params,
    parse_memory_index_params, parse_memory_query_params, parse_memory_stores_params,
    with_review_by_applied,
};
use routing_delivery_methods::{
    RoutingDeliveryParamsError, parse_delivery_history_params, parse_delivery_send_params,
    parse_routing_resolve_params, parse_routing_route_add_params,
    parse_routing_route_delete_params, parse_routing_routes_list_params,
    resolution_of_another_mob_refusal,
};
use session_store_methods::{
    BigQuerySessionStoreOperation, BigQuerySessionStoreRpcError, format_bigquery_store_error,
    parse_bigquery_session_store_operation, parse_bigquery_session_store_params,
    run_bigquery_session_store_request,
};
use subscribe_methods::{SubscribeParamsError, parse_subscribe_request};

pub const JSONRPC_VERSION: &str = "2.0";
pub const META_CONTRACT_VERSION: &str = "0.6.0";
/// JSON-RPC code for a known feature that is unavailable on this host.
pub const CAPABILITY_UNAVAILABLE_CODE: i64 = -32004;
/// Revoke every Console session of one principal as of now: the Console's
/// verifier refuses each token of the principal issued before then, on
/// every route, and ends the streams and voice sessions such tokens opened.
pub const CONSOLE_REVOKE_SESSIONS_METHOD: &str = "meta/console/revoke_sessions";
/// Who the Console acts as for the calling request: the actor kind and its
/// assurance, the console's posture, when the caller's login stops being
/// accepted, and the caller scope a client sends back with a change. Served
/// on the Console route only; the stdin host is not a Console caller.
pub const CONSOLE_WHOAMI_METHOD: &str = "meta/console/whoami";
/// The console audit log: one row per console change, naming who made it and
/// how it ended, read a page at a time after a cursor. Served on the Console
/// route only, under the `audit.view` access action.
pub const CONSOLE_AUDIT_METHOD: &str = "meta/console/audit";
/// Sign the calling request's caller out of one Console login: the login its
/// token belongs to (the issuer's `sid`, or the token alone without one).
/// The Console refuses every token of that login issued before the
/// sign-out, on every route, and ends the streams and voice sessions such
/// tokens opened; the caller's other logins and its schedules are untouched.
/// Served on the Console route only.
pub const CONSOLE_SIGN_OUT_METHOD: &str = "meta/console/sign_out";
/// The caller's own person-addressed attention items, newest first: replies
/// meant for the caller that no private thread of theirs took. Served on the
/// Console route only; a caller who is not a verified person reads none.
pub const CONSOLE_ATTENTION_METHOD: &str = "meta/console/attention";
/// Dismiss one of the caller's own attention items. Served on the Console
/// route only.
pub const CONSOLE_ATTENTION_DISMISS_METHOD: &str = "meta/console/attention/dismiss";
/// `meta/capabilities.feature_capabilities` name of a keyed `meta/send` that
/// takes `handling_mode`; a gateway without it ignores the mode and queues.
pub(crate) const KEYED_SEND_HANDLING_MODE_FEATURE: &str = "keyed_send_handling_mode";
pub(crate) const MOBPACK_AUTHORING_METHODS: &[&str] = &[
    "meta/mobpacks/schema",
    "meta/mobpacks/catalogs",
    "meta/tools/catalog",
    "meta/skills/catalog",
    "meta/agent_definitions/list",
    "meta/mobpacks/templates",
    "meta/mobpacks/validate",
    "meta/mobpacks/source",
    "meta/mobpacks/export",
    "meta/mobpacks/import",
    "meta/mobpacks/list",
    "meta/mobpacks/get",
    "meta/mobpacks/create",
    "meta/mobpacks/save",
    "meta/mobpacks/delete",
    "meta/mobpacks/undo",
    "meta/mobpacks/redo",
    "meta/mobpacks/apply_operation",
    "meta/mobpacks/graph_projection",
    "meta/mobpacks/graph_to_flow",
    "meta/mobpacks/deploy_command",
    "meta/mobpacks/deploy",
];

pub(crate) fn mobpack_authoring_capabilities() -> Value {
    serde_json::json!({
        "domain": "mobpack_authoring",
        "runtime_mutation": false,
        "host_mutation_methods": {
            "meta/mobpacks/deploy": "when execute=true, writes a mobpack archive and runs rkat mob run on the host",
            "meta/mobpacks/validate": "when rkat_validate=true, writes a mobpack archive and runs rkat mob validate on the host"
        },
        "deploy_command": "rkat mob run",
        "methods": MOBPACK_AUTHORING_METHODS,
        "operations": crate::mobpack::mobpack_authoring_operations(),
    })
}

async fn mobpack_runtime_catalog_state(
    mob: &MobEntryRef<'_>,
) -> crate::mobpack::MobpackRuntimeCatalogState {
    let runtime = mob.runtime();
    let loaded_modules = runtime.loaded_modules().await;
    let mob_handle = mob.mob_handle();
    let definition = mob_handle.definition();
    // The runtime projects its own definition, as the host.
    let (runtime_flow_rows, runtime_agent_definition_sources, runtime_skill_realms) =
        crate::mobpack::with_host_path_skill_reads(|| {
            (
                crate::mobpack::runtime_flow_registry_rows_from_definition(definition),
                crate::mobpack::runtime_agent_definition_sources_from_definition(definition),
                crate::mobpack::runtime_skill_realms_from_definition(definition),
            )
        });
    let mut runtime_methods = vec![
        "meta/capabilities".to_string(),
        "meta/models/catalog".to_string(),
        "meta/spawn_member".to_string(),
        "meta/list_members".to_string(),
        "meta/get_member".to_string(),
        "meta/run_flow".to_string(),
        "meta/list_flows".to_string(),
        "meta/list_runs".to_string(),
    ];
    runtime_methods.extend(
        MOBPACK_AUTHORING_METHODS
            .iter()
            .map(std::string::ToString::to_string),
    );
    if runtime.has_contact_directory() {
        runtime_methods.push("meta/cross_mob/directory".to_string());
    }
    if (runtime.has_peer_mob_handles().await && runtime.has_inproc_contacts())
        || runtime.has_remote_contacts()
    {
        runtime_methods.extend([
            "meta/cross_mob/wire".to_string(),
            "meta/cross_mob/unwire".to_string(),
            "meta/cross_mob/send".to_string(),
        ]);
    }
    crate::mobpack::MobpackRuntimeCatalogState {
        loaded_modules,
        runtime_methods,
        has_contact_directory: runtime.has_contact_directory(),
        has_peer_mob_handles: runtime.has_peer_mob_handles().await,
        has_inproc_contacts: runtime.has_inproc_contacts(),
        runtime_flow_rows,
        runtime_agent_definition_sources,
        runtime_skill_realms,
    }
}

/// Whether a mobpack authoring method answers with the runtime catalog of
/// the mob a request addresses (that mob's definition: its flows, agent
/// definitions and skill realms). Such a read resolves the request's mob;
/// every other authoring method acts on the host alone and resolves none.
fn mobpack_method_reads_the_runtime_catalog(method: &str) -> bool {
    matches!(
        method,
        "meta/mobpacks/schema"
            | "meta/mobpacks/catalogs"
            | "meta/tools/catalog"
            | "meta/skills/catalog"
            | "meta/agent_definitions/list"
            | "meta/mobpacks/templates"
            | "meta/mobpacks/list"
            | "meta/mobpacks/get"
            | "meta/mobpacks/apply_operation"
    )
}

/// One mobpack authoring method on the unified dispatch.
/// `runtime_catalog_state` is the addressed mob's runtime catalog for a
/// method that reads it ([`mobpack_method_reads_the_runtime_catalog`]) and
/// `None` for every other method.
fn handle_unified_mobpack_authoring_rpc(
    runtime: &UnifiedRuntime,
    method: &str,
    params: &Value,
    response_id: Value,
    runtime_catalog_state: Option<crate::mobpack::MobpackRuntimeCatalogState>,
) -> JsonRpcResponse {
    if let Some(refusal) = explicit_provider_credentials_refusal(
        runtime.has_explicit_provider_credentials(),
        method,
        params,
        response_id.clone(),
    ) {
        return refusal;
    }
    // The host's own JSON-RPC channel (stdio, in-process SDK hosts): path
    // skills read as the host.
    crate::mobpack::with_host_path_skill_reads(|| {
        unified_mobpack_authoring_response(
            method,
            params,
            response_id,
            runtime_catalog_state.as_ref(),
        )
    })
}

fn unified_mobpack_authoring_response(
    method: &str,
    params: &Value,
    response_id: Value,
    runtime_catalog_state: Option<&crate::mobpack::MobpackRuntimeCatalogState>,
) -> JsonRpcResponse {
    let result = match method {
        "meta/mobpacks/catalogs" => Ok(crate::mobpack::mobpack_catalogs_response_with_runtime(
            runtime_catalog_state,
        )),
        "meta/tools/catalog" => Ok(crate::mobpack::mobpack_tools_catalog_response_with_runtime(
            runtime_catalog_state,
        )),
        "meta/skills/catalog" => {
            Ok(crate::mobpack::mobpack_skills_catalog_response_with_runtime(runtime_catalog_state))
        }
        "meta/agent_definitions/list" => Ok(
            crate::mobpack::mobpack_agent_definitions_response_with_runtime(runtime_catalog_state),
        ),
        "meta/mobpacks/templates" => Ok(crate::mobpack::mobpack_templates_response_with_runtime(
            runtime_catalog_state,
        )),
        _ => {
            return handle_mobpack_authoring_rpc_with_runtime(
                method,
                params,
                response_id.clone(),
                runtime_catalog_state,
            )
            .unwrap_or_else(|| JsonRpcResponse {
                jsonrpc: JSONRPC_VERSION.to_string(),
                id: response_id,
                result: None,
                error: Some(JsonRpcError {
                    code: -32601,
                    message: "Method not found".to_string(),
                    data: None,
                }),
            });
        }
    };
    match result {
        Ok(result) => JsonRpcResponse {
            jsonrpc: JSONRPC_VERSION.to_string(),
            id: response_id,
            result: Some(result),
            error: None,
        },
        Err(message) => JsonRpcResponse {
            jsonrpc: JSONRPC_VERSION.to_string(),
            id: response_id,
            result: None,
            error: Some(JsonRpcError {
                code: -32602,
                message,
                data: None,
            }),
        },
    }
}

pub(crate) fn handle_mobpack_authoring_rpc(
    method: &str,
    params: &Value,
    response_id: Value,
) -> Option<JsonRpcResponse> {
    handle_mobpack_authoring_rpc_with_runtime(method, params, response_id, None)
}

pub(crate) fn handle_mobpack_authoring_rpc_with_runtime(
    method: &str,
    params: &Value,
    response_id: Value,
    runtime: Option<&crate::mobpack::MobpackRuntimeCatalogState>,
) -> Option<JsonRpcResponse> {
    // A caller that set no path skill read policy reads only the files the
    // skills catalog lists: host reads are an explicit choice of the entry
    // point (see `crate::mobpack::with_host_path_skill_reads`).
    crate::mobpack::with_path_skill_reads_or_untrusted(runtime, || {
        mobpack_authoring_response(method, params, response_id, runtime)
    })
}

fn mobpack_authoring_response(
    method: &str,
    params: &Value,
    response_id: Value,
    runtime: Option<&crate::mobpack::MobpackRuntimeCatalogState>,
) -> Option<JsonRpcResponse> {
    if let Some(result) = crate::mobpack::mobpack_draft_store_method(method, params, runtime) {
        let (result, error) = match result {
            Ok(result) => (Some(result), None),
            Err(failure) => (
                None,
                Some(JsonRpcError {
                    code: -32602,
                    message: failure.message,
                    data: failure.data,
                }),
            ),
        };
        return Some(JsonRpcResponse {
            jsonrpc: JSONRPC_VERSION.to_string(),
            id: response_id,
            result,
            error,
        });
    }
    let result = match method {
        "meta/mobpacks/schema" => Ok(crate::mobpack::mobpack_schema_response_with_runtime(
            runtime,
        )),
        "meta/mobpacks/catalogs" => Ok(crate::mobpack::mobpack_catalogs_response_with_runtime(
            runtime,
        )),
        "meta/tools/catalog" => Ok(crate::mobpack::mobpack_tools_catalog_response_with_runtime(
            runtime,
        )),
        "meta/skills/catalog" => {
            Ok(crate::mobpack::mobpack_skills_catalog_response_with_runtime(runtime))
        }
        "meta/agent_definitions/list" => {
            Ok(crate::mobpack::mobpack_agent_definitions_response_with_runtime(runtime))
        }
        "meta/mobpacks/templates" => Ok(crate::mobpack::mobpack_templates_response_with_runtime(
            runtime,
        )),
        "meta/mobpacks/validate" => crate::mobpack::validate_mobpack(params)
            .and_then(|result| serde_json::to_value(result).map_err(|err| err.to_string())),
        "meta/mobpacks/source" => crate::mobpack::source_mobpack(params)
            .and_then(|result| serde_json::to_value(result).map_err(|err| err.to_string())),
        "meta/mobpacks/export" => crate::mobpack::export_mobpack(params)
            .and_then(|result| serde_json::to_value(result).map_err(|err| err.to_string())),
        "meta/mobpacks/import" => crate::mobpack::import_mobpack(params),
        "meta/mobpacks/apply_operation" => {
            crate::mobpack::apply_mobpack_authoring_operation_with_runtime(params, runtime)
        }
        "meta/mobpacks/graph_projection" => crate::mobpack::graph_projection_mobpack(params),
        "meta/mobpacks/graph_to_flow" => crate::mobpack::graph_to_flow_mobpack(params),
        "meta/mobpacks/deploy_command" => crate::mobpack::deploy_command_preview(params)
            .and_then(|result| serde_json::to_value(result).map_err(|err| err.to_string())),
        "meta/mobpacks/deploy" => crate::mobpack::deploy_mobpack(params)
            .and_then(|result| serde_json::to_value(result).map_err(|err| err.to_string())),
        _ => return None,
    };
    Some(match result {
        Ok(result) => JsonRpcResponse {
            jsonrpc: JSONRPC_VERSION.to_string(),
            id: response_id,
            result: Some(result),
            error: None,
        },
        Err(message) => JsonRpcResponse {
            jsonrpc: JSONRPC_VERSION.to_string(),
            id: response_id,
            result: None,
            error: Some(JsonRpcError {
                code: -32602,
                message,
                data: None,
            }),
        },
    })
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RpcCapabilitiesError {
    InvalidJson,
    InvalidSchema,
    MissingContractVersion,
    InvalidContractVersion,
}

impl std::fmt::Display for RpcCapabilitiesError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidJson => write!(f, "invalid JSON"),
            Self::InvalidSchema => write!(f, "invalid schema"),
            Self::MissingContractVersion => write!(f, "missing contract version"),
            Self::InvalidContractVersion => write!(f, "invalid contract version"),
        }
    }
}

impl std::error::Error for RpcCapabilitiesError {}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RpcCapabilities {
    pub contract_version: String,
    #[serde(default)]
    pub feature_capabilities: Vec<crate::live_contracts::FeatureCapability>,
    #[serde(flatten)]
    pub extra: BTreeMap<String, Value>,
}

impl RpcCapabilities {
    /// Whether this exact gateway admitted the strict v1 live identity
    /// envelope. Clients must check this before sending `execution_identity`.
    #[must_use]
    pub fn supports_live_execution_identity_v1(&self) -> bool {
        self.feature_capabilities.iter().any(|capability| {
            capability.as_str() == crate::live_contracts::LIVE_EXECUTION_IDENTITY_V1
        })
    }

    #[must_use]
    pub fn supports_live_execution_mode(
        &self,
        mode: crate::live_contracts::LiveExecutionMode,
    ) -> bool {
        self.feature_capabilities
            .iter()
            .any(|capability| capability.as_str() == mode.capability())
    }
}

pub fn parse_rpc_capabilities(line: &str) -> Result<RpcCapabilities, RpcCapabilitiesError> {
    let raw: Value = serde_json::from_str(line).map_err(|_| RpcCapabilitiesError::InvalidJson)?;
    let object = raw.as_object().ok_or(RpcCapabilitiesError::InvalidSchema)?;
    let contract = object
        .get("contract_version")
        .ok_or(RpcCapabilitiesError::MissingContractVersion)?;
    let contract_str = contract
        .as_str()
        .ok_or(RpcCapabilitiesError::InvalidContractVersion)?;
    if contract_str.trim().is_empty() {
        return Err(RpcCapabilitiesError::InvalidContractVersion);
    }
    serde_json::from_value(raw).map_err(|_| RpcCapabilitiesError::InvalidSchema)
}

/// JSON-RPC error code returned by `meta/mob_events/{query,subscribe}`
/// when the caller's `after_seq` is past the current ledger frontier.
/// The error `data` field carries `{ after_cursor, latest_cursor }` so
/// SDKs can surface a typed exception. Single source of truth — keep
/// this in sync with `MobEventsStaleError` in the Python and TypeScript
/// SDKs.
pub const MOB_EVENTS_STALE_CURSOR_CODE: i64 = -32010;

/// JSON-RPC error code returned by `meta/memory/index` and
/// `meta/memory/query` when the configured memory backend cannot
/// persist or retrieve the row. Distinct from
/// [`MOB_EVENTS_STALE_CURSOR_CODE`] so SDKs can branch on `-32010`
/// without misclassifying a memory backend failure as a stale-cursor
/// event.
pub const MEMORY_BACKEND_UNAVAILABLE_CODE: i64 = -32012;

/// JSON-RPC error code returned by `meta/console/query_timeline` when
/// the requested console cursor cannot be replayed from the durable console
/// timeline. Distinct from [`MOB_EVENTS_STALE_CURSOR_CODE`] because SDKs
/// reify `-32010` specifically as a mob-events ledger error.
pub const CONSOLE_TIMELINE_REPLAY_UNAVAILABLE_CODE: i64 = -32013;

/// JSON-RPC error code for the fail-closed storage refusals `rpc_gateway`
/// emits at `meta/init` (M5): file-name twins the layout refuses to pick
/// between, a store that failed to open where the silent fallback used to
/// be (session/runtime/blob/metadata/console/continuity), and state-root
/// creation failures. The message carries the remediation (the storage
/// doctor, or the explicit ephemeral declaration). Distinct from `-32603`
/// so SDKs can reify a deliberate durability refusal instead of reporting
/// a generic internal error. Single source of truth — keep in sync with
/// `StorageResolutionError` in the Python and TypeScript SDKs.
pub const STORAGE_RESOLUTION_CODE: i64 = -32014;

/// JSON-RPC error code the stdio gateway returns, at once, for an ordinary
/// request that arrives before `meta/init` has settled. Ordinary dispatch
/// starts only after init settles, so the request is refused rather than
/// queued behind startup: a provider callback that awaited it during init
/// would otherwise wait on itself. `meta/shutdown` and callback responses
/// are not refused. Keep in sync with `InitInProgressError` in the Python and
/// TypeScript SDKs.
pub const INIT_IN_PROGRESS_CODE: i64 = -32018;

/// JSON-RPC error code for the mob composition provenance refusals the
/// gateways (`rpc_gateway` and `meta_gateway`) emit at `meta/init`: a
/// persistent mob storage whose recorded composition the launch cannot be
/// proven to match (a diverged definition, a rehearsal-created store, a
/// candidate whose definition differs from the stored one, an unreadable,
/// malformed or unsupported manifest, or undeclared non-empty storage; an
/// absent manifest is adopted by an authoritative launch whose definition
/// matches the stored one rather than refused). The error `data` is a
/// [`crate::mob_composition_manifest::CompositionProvenanceRefusal`]: its
/// `kind` and, where the variant has them, the diverged `fields`. Distinct
/// from `-32603` so SDKs can reify a deliberate composition refusal instead of
/// a generic internal error. Keep in sync with `CompositionProvenanceError` in
/// the Python and TypeScript SDKs.
pub const COMPOSITION_PROVENANCE_CODE: i64 = -32019;

/// JSON-RPC error code returned by every `meta/workgraph/*` method when
/// the runtime has no WorkGraph service configured
/// (`data.kind = "workgraph_unavailable"`). Single source of truth — keep
/// in sync with the Python and TypeScript SDKs.
pub const WORKGRAPH_UNAVAILABLE_CODE: i64 = -32041;

/// JSON-RPC error code for WorkGraph CAS/revision conflicts (upstream
/// `StaleRevision`/`Conflict`), `data.kind = "workgraph_conflict"` with the
/// upstream message in `data.detail`. SDKs and the console retry by
/// refetching the current revision.
pub const WORKGRAPH_CONFLICT_CODE: i64 = -32042;

/// JSON-RPC error code for all other WorkGraph domain failures
/// (`data.kind = "workgraph_error"`, full detail — K2 disclosure posture).
pub const WORKGRAPH_ERROR_CODE: i64 = -32000;

/// JSON-RPC error code for a quarantine review the memory store refused
/// (`meta/memory/quarantine/decide`). Nothing was written.
/// `data.kind = "memory_quarantine_review_refused"`; `data.reason` is the
/// typed refusal (`not_found`, `content_mismatch`, `not_quarantined`,
/// `gate_pending`, `successor_conflict`, `secret_detected`, `stale_update`)
/// with its fields.
pub const MEMORY_QUARANTINE_REVIEW_REFUSED_CODE: i64 = -32043;

/// JSON-RPC error code `meta/query_events` answers when the event log
/// refuses the request's cursor instead of answering it short. `data.kind`
/// says which way: `event_log_history_trimmed` (rows the query could have
/// selected were dropped after its `after_seq`; or, for a request with
/// `require_complete` and no cursor, rows of its selection were dropped
/// before the first row kept) and `event_log_cursor_ahead` (`after_seq` is
/// past the newest row: the cursor is not of this log). With either kind
/// `data` carries `after_seq`, `earliest_retained_seq`, `latest_seq` and
/// `resume_after_seq`, the cursor the next request is answered with (null:
/// send none) ([`crate::unified_runtime::EventLogCursorRefusal`]). Keep in
/// sync with `EventLogHistoryTrimmedError` and `EventLogCursorAheadError` in
/// the Python and TypeScript SDKs.
pub const EVENT_LOG_CURSOR_REFUSED_CODE: i64 = -32063;

/// `meta/capabilities.feature_capabilities` name of a gateway that reads
/// `max_events`, `max_bytes` and `unbounded` in `runtime_options.event_log`,
/// answers a cursor its event log cannot serve with
/// [`EVENT_LOG_CURSOR_REFUSED_CODE`], and reads `require_complete` on
/// `meta/query_events`. A gateway without it ignores those keys and keeps
/// every event.
pub(crate) const EVENT_LOG_RETENTION_FEATURE: &str = "event_log_retention";

/// The answer to [`CONSOLE_REVOKE_SESSIONS_METHOD`]: the principal, the fence
/// (seconds since the epoch) and the earliest `iat` a token of the principal
/// is accepted with from now on. That is the fence plus the verifier's clock
/// leeway, so a sign-in within that window after the revocation is refused
/// too. `revoked_by` is the console caller whose revocation set the fence,
/// `null` when it named no one.
pub(crate) fn console_session_fence_json(
    fence: &crate::auth::session_fence::ConsoleSessionFence,
) -> Value {
    serde_json::json!({
        "principal": fence.principal,
        "not_before": fence.not_before_epoch_seconds,
        "accepts_tokens_issued_from": crate::runtime::session_fence_first_accepted_iat(
            fence.not_before_epoch_seconds,
        ),
        "revoked_by": fence.revoked_by,
    })
}

/// The answer to [`CONSOLE_SIGN_OUT_METHOD`]: what the login was
/// (`session`, the issuer's `sid`; `token`, a token without one) and, for a
/// `session` login, the earliest `iat` a token of it is accepted with from
/// now on (a sign-in again). A `token` login is no other token, so it has
/// none.
pub(crate) fn console_sign_out_json(signed_out: &crate::runtime::ConsoleSignedOut) -> Value {
    let (login, accepts_tokens_issued_from) = match signed_out.login {
        crate::runtime::ConsoleLoginKind::Session => (
            "session",
            Some(crate::runtime::session_fence_first_accepted_iat(
                signed_out.not_before_epoch_seconds,
            )),
        ),
        crate::runtime::ConsoleLoginKind::Token => ("token", None),
    };
    serde_json::json!({
        "login": login,
        "accepts_tokens_issued_from": accepts_tokens_issued_from,
    })
}

/// The `non_expiring_console_principals` field of `meta/status`: each
/// principal the Console accepted a token without `exp` for, as the
/// principal and its flag, or `None` (the field is omitted) when there is
/// none.
pub(crate) fn non_expiring_console_principals_status(
    fences: &crate::auth::session_fence::ConsoleSessionFences,
) -> Option<Value> {
    let principals = fences.non_expiring_principals();
    (!principals.is_empty()).then(|| {
        Value::Array(
            principals
                .into_iter()
                .map(
                    |principal| serde_json::json!({ "principal": principal, "non_expiring": true }),
                )
                .collect(),
        )
    })
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct JsonRpcRequest {
    pub jsonrpc: String,
    #[serde(default)]
    pub id: Option<Value>,
    pub method: String,
    #[serde(default)]
    pub params: Value,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct JsonRpcError {
    pub code: i64,
    pub message: String,
    /// Optional structured payload as defined by JSON-RPC 2.0. Used by
    /// typed errors (e.g. `event_query_stale` with `after_cursor` /
    /// `latest_cursor`) so SDKs can surface a typed exception. Existing
    /// construction sites can omit it via `..Default::default()`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data: Option<Value>,
}

impl JsonRpcError {
    pub fn new(code: i64, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            data: None,
        }
    }

    #[must_use]
    pub fn with_data(mut self, data: Value) -> Self {
        self.data = Some(data);
        self
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct JsonRpcResponse {
    pub jsonrpc: String,
    pub id: Value,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub result: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<JsonRpcError>,
}

pub fn handle_meta_rpc_json(
    runtime: &mut MetaRuntimeHandle,
    request_json: &str,
    timeout: Duration,
) -> String {
    // The request is walked as the text it is, in front of its first parse,
    // as the unified dispatch walks it (`handle_unified_rpc_json_inner`): a
    // caller of this function passes no door of a gateway.
    if let Some(refused) = meerkat::surface::RefusedJsonRpcLine::of(request_json) {
        return match refused.kind() {
            meerkat::surface::RefusedJsonRpcLineKind::Notification => String::new(),
            _ => crate::reserved_json_keys::json_rpc_refusal(&refused).to_string(),
        };
    }
    let raw_request: Value = match serde_json::from_str(request_json) {
        Ok(raw_request) => raw_request,
        Err(_) => {
            return serialize_response(&JsonRpcResponse {
                jsonrpc: JSONRPC_VERSION.to_string(),
                id: Value::Null,
                result: None,
                error: Some(JsonRpcError {
                    code: -32700,
                    message: "Parse error".to_string(),
                    data: None,
                }),
            });
        }
    };
    let response_id = raw_request
        .as_object()
        .and_then(|object| object.get("id"))
        .cloned()
        .unwrap_or(Value::Null);
    let request: JsonRpcRequest = match serde_json::from_value(raw_request) {
        Ok(request) => request,
        Err(_) => {
            return serialize_response(&JsonRpcResponse {
                jsonrpc: JSONRPC_VERSION.to_string(),
                id: response_id,
                result: None,
                error: Some(JsonRpcError {
                    code: -32600,
                    message: "Invalid Request".to_string(),
                    data: None,
                }),
            });
        }
    };
    let is_notification = request.id.is_none();
    let response_id = request.id.clone().unwrap_or(Value::Null);

    if request.jsonrpc != "2.0" {
        let response = JsonRpcResponse {
            jsonrpc: JSONRPC_VERSION.to_string(),
            id: response_id,
            result: None,
            error: Some(JsonRpcError {
                code: -32600,
                message: "Invalid Request".to_string(),
                data: None,
            }),
        };
        return if is_notification {
            String::new()
        } else {
            serialize_response(&response)
        };
    }

    if let Err(message) =
        crate::member_comms_id::validate_public_rpc_member_aliases(&request.params)
    {
        let response = JsonRpcResponse {
            jsonrpc: JSONRPC_VERSION.to_string(),
            id: response_id,
            result: None,
            error: Some(JsonRpcError {
                code: -32602,
                message: format!("Invalid params: {message}"),
                data: None,
            }),
        };
        return if is_notification {
            String::new()
        } else {
            serialize_response(&response)
        };
    }

    if let Some(response) = live_open_execution_identity_preflight(
        request.method.as_str(),
        &request.params,
        response_id.clone(),
        false,
    ) {
        return if is_notification {
            String::new()
        } else {
            serialize_response(&response)
        };
    }
    if let Some(response) = experimental_live_target_preflight(
        request.method.as_str(),
        &request.params,
        response_id.clone(),
    ) {
        return if is_notification {
            String::new()
        } else {
            serialize_response(&response)
        };
    }

    let response = match request.method.as_str() {
        // No `storage` object here: the module-only server holds a bare
        // `MetaRuntimeHandle` with no mob/unified runtime, so the
        // composition-time `ResolvedStorageSummary` (H1/H2) is not reachable
        // on this surface.
        "meta/status" => JsonRpcResponse {
            jsonrpc: JSONRPC_VERSION.to_string(),
            id: response_id,
            result: Some(serde_json::json!({
                "contract_version": META_CONTRACT_VERSION,
                "running": runtime.is_running(),
                "loaded_modules": runtime.loaded_modules(),
            })),
            error: None,
        },
        "meta/capabilities" => {
            let mut methods = vec![
                "meta/status",
                "meta/capabilities",
                "meta/reconcile",
                "meta/spawn_member",
                "meta/routing/resolve",
                "meta/routing/routes/list",
                "meta/routing/routes/add",
                "meta/routing/routes/delete",
                "meta/delivery/send",
                "meta/delivery/history",
                "meta/events/subscribe",
                "meta/memory/stores",
                "meta/memory/index",
                "meta/memory/query",
                "meta/session_store/bigquery",
                "meta/gating/evaluate",
                "meta/gating/pending",
                "meta/gating/questions",
                "meta/gating/decide",
                "meta/gating/withdraw",
                "meta/gating/audit",
                "meta/call_tool",
                "meta/models/catalog",
                storage_methods::STORAGE_DOCTOR_METHOD,
            ];
            methods.extend_from_slice(MOBPACK_AUTHORING_METHODS);
            // The alerts members raise to a person: named last, after
            // every method an earlier release named.
            methods.push("meta/gating/alerts");
            JsonRpcResponse {
                jsonrpc: JSONRPC_VERSION.to_string(),
                id: response_id,
                result: Some(serde_json::json!({
                    "contract_version": META_CONTRACT_VERSION,
                    "feature_capabilities": serde_json::json!([]),
                    "methods": methods,
                    "loaded_modules": runtime.loaded_modules(),
                    "runtime_capabilities": {
                        "can_spawn_members": false,
                        "can_send_messages": false,
                        "can_wire_members": false,
                        "can_retire_members": false,
                        "available_spawn_modes": ["module"],
                    },
                    "authoring_capabilities": mobpack_authoring_capabilities(),
                })),
                error: None,
            }
        }
        "meta/models/catalog" => JsonRpcResponse {
            jsonrpc: JSONRPC_VERSION.to_string(),
            id: response_id,
            result: Some(build_models_catalog_result()),
            error: None,
        },
        // Read-only state-directory diagnosis. The module-only server holds
        // no runtime state directory, so `state_dir` is required here and
        // the durability census always reports unavailable.
        storage_methods::STORAGE_DOCTOR_METHOD => {
            match storage_methods::parse_storage_doctor_params(&request.params) {
                Ok(Some(params)) => {
                    let diagnosis = crate::storage_doctor::diagnose_state_dir_blocking_with_options(
                        &params.scope(),
                        None,
                        params.doctor_options(),
                    );
                    JsonRpcResponse {
                        jsonrpc: JSONRPC_VERSION.to_string(),
                        id: response_id,
                        result: Some(storage_methods::storage_doctor_result_json(
                            &params, &diagnosis, None,
                        )),
                        error: None,
                    }
                }
                Ok(None) => JsonRpcResponse {
                    jsonrpc: JSONRPC_VERSION.to_string(),
                    id: response_id,
                    result: None,
                    error: Some(JsonRpcError {
                        code: -32602,
                        message: "Invalid params: state_dir required (the module-only runtime \
                                  has no state directory)"
                            .to_string(),
                        data: None,
                    }),
                },
                Err(reason) => JsonRpcResponse {
                    jsonrpc: JSONRPC_VERSION.to_string(),
                    id: response_id,
                    result: None,
                    error: Some(JsonRpcError {
                        code: -32602,
                        message: format!("Invalid params: {reason}"),
                        data: None,
                    }),
                },
            }
        }
        method if MOBPACK_AUTHORING_METHODS.contains(&method) => {
            // The host's own JSON-RPC channel: path skills read as the host.
            crate::mobpack::with_host_path_skill_reads(|| {
                handle_mobpack_authoring_rpc(method, &request.params, response_id.clone())
            })
            .unwrap_or_else(|| JsonRpcResponse {
                jsonrpc: JSONRPC_VERSION.to_string(),
                id: response_id,
                result: None,
                error: Some(JsonRpcError {
                    code: -32601,
                    message: "Method not found".to_string(),
                    data: None,
                }),
            })
        }
        "meta/reconcile" => {
            let modules = match params::required_string_array(&request.params, "modules") {
                Ok(m) => m,
                Err(reason) => {
                    return serialize_response(&JsonRpcResponse {
                        jsonrpc: JSONRPC_VERSION.to_string(),
                        id: response_id,
                        result: None,
                        error: Some(JsonRpcError {
                            code: -32602,
                            message: format!("Invalid params: {reason}"),
                            data: None,
                        }),
                    });
                }
            };

            match runtime.reconcile_modules(modules.clone(), timeout) {
                Ok(added) => JsonRpcResponse {
                    jsonrpc: JSONRPC_VERSION.to_string(),
                    id: response_id,
                    result: Some(serde_json::json!({
                        "accepted": true,
                        "reconciled_modules": modules,
                        "added": added
                    })),
                    error: None,
                },
                Err(err) => JsonRpcResponse {
                    jsonrpc: JSONRPC_VERSION.to_string(),
                    id: response_id,
                    result: None,
                    error: Some(JsonRpcError {
                        code: -32602,
                        message: format!("Invalid params: {err:?}"),
                        data: None,
                    }),
                },
            }
        }
        "meta/spawn_member" => {
            let module_id = request
                .params
                .get("module_id")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string();
            if module_id.is_empty() {
                JsonRpcResponse {
                    jsonrpc: JSONRPC_VERSION.to_string(),
                    id: response_id,
                    result: None,
                    error: Some(JsonRpcError {
                        code: -32602,
                        message: "Invalid params: module_id required".to_string(),
                        data: None,
                    }),
                }
            } else {
                match runtime.spawn_member(&module_id, timeout) {
                    Ok(()) => JsonRpcResponse {
                        jsonrpc: JSONRPC_VERSION.to_string(),
                        id: response_id,
                        result: Some(serde_json::json!({
                            "accepted": true,
                            "module_id": module_id
                        })),
                        error: None,
                    },
                    Err(err) => JsonRpcResponse {
                        jsonrpc: JSONRPC_VERSION.to_string(),
                        id: response_id,
                        result: None,
                        error: Some(JsonRpcError {
                            code: -32602,
                            message: format!("Invalid params: {err:?}"),
                            data: None,
                        }),
                    },
                }
            }
        }
        "meta/routing/resolve" => {
            match parse_routing_resolve_params(&request.params).and_then(|resolve_request| {
                runtime
                    .resolve_routing(resolve_request)
                    .map_err(RoutingDeliveryParamsError::Routing)
            }) {
                Ok(resolution) => JsonRpcResponse {
                    jsonrpc: JSONRPC_VERSION.to_string(),
                    id: response_id,
                    result: Some(serde_json::to_value(resolution).unwrap_or(Value::Null)),
                    error: None,
                },
                Err(err) => JsonRpcResponse {
                    jsonrpc: JSONRPC_VERSION.to_string(),
                    id: response_id,
                    result: None,
                    error: Some(JsonRpcError {
                        code: -32602,
                        message: format!("Invalid params: {}", err.message()),
                        data: None,
                    }),
                },
            }
        }
        "meta/routing/routes/list" => match parse_routing_routes_list_params(&request.params) {
            Ok(()) => JsonRpcResponse {
                jsonrpc: JSONRPC_VERSION.to_string(),
                id: response_id,
                result: Some(serde_json::json!({
                    "routes": runtime.list_runtime_routes()
                })),
                error: None,
            },
            Err(err) => JsonRpcResponse {
                jsonrpc: JSONRPC_VERSION.to_string(),
                id: response_id,
                result: None,
                error: Some(JsonRpcError {
                    code: -32602,
                    message: format!("Invalid params: {}", err.message()),
                    data: None,
                }),
            },
        },
        "meta/routing/routes/add" => {
            // The module runtime's own add, named by its type: the hosting
            // runtime has a method of the same name, which is a Rust host's
            // door and not a handler's.
            match parse_routing_route_add_params(&request.params).and_then(|route| {
                MetaRuntimeHandle::add_runtime_route(runtime, route)
                    .map_err(RoutingDeliveryParamsError::RouteMutation)
            }) {
                Ok(route) => JsonRpcResponse {
                    jsonrpc: JSONRPC_VERSION.to_string(),
                    id: response_id,
                    result: Some(serde_json::json!({ "route": route })),
                    error: None,
                },
                Err(err) => JsonRpcResponse {
                    jsonrpc: JSONRPC_VERSION.to_string(),
                    id: response_id,
                    result: None,
                    error: Some(JsonRpcError {
                        code: -32602,
                        message: format!("Invalid params: {}", err.message()),
                        data: None,
                    }),
                },
            }
        }
        "meta/routing/routes/delete" => match parse_routing_route_delete_params(&request.params)
            .and_then(|route_key| {
                runtime
                    .delete_runtime_route(&route_key)
                    .map_err(RoutingDeliveryParamsError::RouteMutation)
            }) {
            Ok(route) => JsonRpcResponse {
                jsonrpc: JSONRPC_VERSION.to_string(),
                id: response_id,
                result: Some(serde_json::json!({ "deleted": route })),
                error: None,
            },
            Err(err) => JsonRpcResponse {
                jsonrpc: JSONRPC_VERSION.to_string(),
                id: response_id,
                result: None,
                error: Some(JsonRpcError {
                    code: -32602,
                    message: format!("Invalid params: {}", err.message()),
                    data: None,
                }),
            },
        },
        "meta/delivery/send" => {
            match parse_delivery_send_params(&request.params).and_then(|send_request| {
                runtime
                    .send_delivery(send_request)
                    .map_err(RoutingDeliveryParamsError::Delivery)
            }) {
                Ok(record) => JsonRpcResponse {
                    jsonrpc: JSONRPC_VERSION.to_string(),
                    id: response_id,
                    result: Some(serde_json::to_value(record).unwrap_or(Value::Null)),
                    error: None,
                },
                Err(err) => JsonRpcResponse {
                    jsonrpc: JSONRPC_VERSION.to_string(),
                    id: response_id,
                    result: None,
                    error: Some(JsonRpcError {
                        code: -32602,
                        message: format!("Invalid params: {}", err.message()),
                        data: None,
                    }),
                },
            }
        }
        "meta/delivery/history" => match parse_delivery_history_params(&request.params) {
            Ok(history_request) => JsonRpcResponse {
                jsonrpc: JSONRPC_VERSION.to_string(),
                id: response_id,
                result: Some(
                    serde_json::to_value(runtime.delivery_history(history_request))
                        .unwrap_or(Value::Null),
                ),
                error: None,
            },
            Err(err) => JsonRpcResponse {
                jsonrpc: JSONRPC_VERSION.to_string(),
                id: response_id,
                result: None,
                error: Some(JsonRpcError {
                    code: -32602,
                    message: format!("Invalid params: {}", err.message()),
                    data: None,
                }),
            },
        },
        "meta/events/subscribe" => {
            match parse_subscribe_request(&request.params).and_then(|subscribe_request| {
                runtime
                    .subscribe_events(subscribe_request)
                    .map_err(SubscribeParamsError::Runtime)
            }) {
                Ok(subscribe_result) => JsonRpcResponse {
                    jsonrpc: JSONRPC_VERSION.to_string(),
                    id: response_id,
                    result: Some(serde_json::to_value(subscribe_result).unwrap_or(Value::Null)),
                    error: None,
                },
                Err(err) => JsonRpcResponse {
                    jsonrpc: JSONRPC_VERSION.to_string(),
                    id: response_id,
                    result: None,
                    error: Some(JsonRpcError {
                        code: -32602,
                        message: format!("Invalid params: {}", err.message()),
                        data: None,
                    }),
                },
            }
        }
        "meta/memory/stores" => match parse_memory_stores_params(&request.params) {
            Ok(()) => JsonRpcResponse {
                jsonrpc: JSONRPC_VERSION.to_string(),
                id: response_id,
                result: Some(serde_json::json!({
                    "stores": runtime.memory_stores(),
                })),
                error: None,
            },
            Err(err) => JsonRpcResponse {
                jsonrpc: JSONRPC_VERSION.to_string(),
                id: response_id,
                result: None,
                error: Some(JsonRpcError {
                    code: -32602,
                    message: format!("Invalid params: {}", err.message()),
                    data: None,
                }),
            },
        },
        "meta/memory/index" => match parse_memory_index_params(&request.params) {
            Ok(index_request) => match runtime.memory_index(index_request) {
                Ok(indexed) => JsonRpcResponse {
                    jsonrpc: JSONRPC_VERSION.to_string(),
                    id: response_id,
                    result: Some(serde_json::to_value(indexed).unwrap_or(Value::Null)),
                    error: None,
                },
                Err(MemoryIndexError::BackendPersistFailed(error)) => JsonRpcResponse {
                    jsonrpc: JSONRPC_VERSION.to_string(),
                    id: response_id,
                    result: None,
                    error: Some(JsonRpcError {
                        code: MEMORY_BACKEND_UNAVAILABLE_CODE,
                        message: format!(
                            "Memory backend unavailable: {}",
                            MemoryParamsError::backend_message(&error)
                        ),
                        data: None,
                    }),
                },
                Err(err) => JsonRpcResponse {
                    jsonrpc: JSONRPC_VERSION.to_string(),
                    id: response_id,
                    result: None,
                    error: Some(JsonRpcError {
                        code: -32602,
                        message: format!(
                            "Invalid params: {}",
                            MemoryParamsError::Index(err).message()
                        ),
                        data: None,
                    }),
                },
            },
            Err(err) => JsonRpcResponse {
                jsonrpc: JSONRPC_VERSION.to_string(),
                id: response_id,
                result: None,
                error: Some(JsonRpcError {
                    code: -32602,
                    message: format!("Invalid params: {}", err.message()),
                    data: None,
                }),
            },
        },
        "meta/memory/query" => match parse_memory_query_params(&request.params) {
            Ok(query_request) => JsonRpcResponse {
                jsonrpc: JSONRPC_VERSION.to_string(),
                id: response_id,
                result: Some(
                    serde_json::to_value(runtime.memory_query(query_request))
                        .unwrap_or(Value::Null),
                ),
                error: None,
            },
            Err(err) => JsonRpcResponse {
                jsonrpc: JSONRPC_VERSION.to_string(),
                id: response_id,
                result: None,
                error: Some(JsonRpcError {
                    code: -32602,
                    message: format!("Invalid params: {}", err.message()),
                    data: None,
                }),
            },
        },
        "meta/session_store/bigquery" => {
            match parse_bigquery_session_store_params(&request.params)
                .and_then(run_bigquery_session_store_request)
            {
                Ok(result) => JsonRpcResponse {
                    jsonrpc: JSONRPC_VERSION.to_string(),
                    id: response_id,
                    result: Some(result),
                    error: None,
                },
                Err(BigQuerySessionStoreRpcError::Params(message)) => JsonRpcResponse {
                    jsonrpc: JSONRPC_VERSION.to_string(),
                    id: response_id,
                    result: None,
                    error: Some(JsonRpcError {
                        code: -32602,
                        message: format!("Invalid params: {message}"),
                        data: None,
                    }),
                },
                Err(BigQuerySessionStoreRpcError::Store(error)) => JsonRpcResponse {
                    jsonrpc: JSONRPC_VERSION.to_string(),
                    id: response_id,
                    result: None,
                    error: Some(JsonRpcError {
                        code: -32011,
                        message: format!(
                            "BigQuery session store request failed: {}",
                            format_bigquery_store_error(&error)
                        ),
                        data: None,
                    }),
                },
            }
        }
        "meta/gating/evaluate" => match parse_gating_evaluate_params(&request.params) {
            Ok(gating_request) => JsonRpcResponse {
                jsonrpc: JSONRPC_VERSION.to_string(),
                id: response_id,
                result: Some(
                    serde_json::to_value(runtime.evaluate_gating_action(gating_request))
                        .unwrap_or(Value::Null),
                ),
                error: None,
            },
            Err(err) => JsonRpcResponse {
                jsonrpc: JSONRPC_VERSION.to_string(),
                id: response_id,
                result: None,
                error: Some(JsonRpcError {
                    code: -32602,
                    message: format!("Invalid params: {}", err.message()),
                    data: None,
                }),
            },
        },
        "meta/gating/pending" => match parse_gating_pending_params(&request.params) {
            Ok(()) => JsonRpcResponse {
                jsonrpc: JSONRPC_VERSION.to_string(),
                id: response_id,
                result: Some(serde_json::json!({
                    "pending": runtime.list_gating_pending(),
                })),
                error: None,
            },
            Err(err) => JsonRpcResponse {
                jsonrpc: JSONRPC_VERSION.to_string(),
                id: response_id,
                result: None,
                error: Some(JsonRpcError {
                    code: -32602,
                    message: format!("Invalid params: {}", err.message()),
                    data: None,
                }),
            },
        },
        // This runtime handle keeps no durable decisions: it holds no
        // question set (`crate::ask_user`).
        "meta/gating/questions" => {
            question_set_methods::gating_questions_response(None, &request.params, response_id)
        }
        // Nor an alert (`crate::ask_user::alerts`).
        "meta/gating/alerts" => {
            alert_methods::gating_alerts_response(None, &request.params, response_id)
        }
        "meta/gating/withdraw" => {
            // The RPC caller is the embedding host: it withdraws requests it
            // minted on an actor's behalf. Console sessions have no route.
            match parse_gating_withdraw_params(&request.params).and_then(|withdraw_request| {
                runtime
                    .withdraw_gating_action(withdraw_request)
                    .map_err(GatingParamsError::Withdrawal)
            }) {
                Ok(result) => JsonRpcResponse {
                    jsonrpc: JSONRPC_VERSION.to_string(),
                    id: response_id,
                    result: Some(serde_json::to_value(result).unwrap_or(Value::Null)),
                    error: None,
                },
                Err(err) => JsonRpcResponse {
                    jsonrpc: JSONRPC_VERSION.to_string(),
                    id: response_id,
                    result: None,
                    error: Some(gating_withdraw_rpc_error(err)),
                },
            }
        }
        "meta/gating/decide" => {
            match parse_gating_decide_params(&request.params).and_then(|decide_request| {
                runtime
                    .decide_gating_action(decide_request)
                    .map_err(GatingParamsError::Decision)
            }) {
                Ok(result) => JsonRpcResponse {
                    jsonrpc: JSONRPC_VERSION.to_string(),
                    id: response_id,
                    result: Some(serde_json::to_value(result).unwrap_or(Value::Null)),
                    error: None,
                },
                Err(err) => JsonRpcResponse {
                    jsonrpc: JSONRPC_VERSION.to_string(),
                    id: response_id,
                    result: None,
                    error: Some(gating_decide_rpc_error(err)),
                },
            }
        }
        "meta/gating/audit" => match parse_gating_audit_params(&request.params) {
            Ok(params) => {
                let (entries, gap) = match params.after_audit_id.as_deref() {
                    Some(cursor) => {
                        let page = runtime.gating_audit_after(Some(cursor));
                        (
                            page.entries.into_iter().take(params.limit).collect(),
                            page.gap,
                        )
                    }
                    None => (runtime.gating_audit_entries(params.limit), false),
                };
                JsonRpcResponse {
                    jsonrpc: JSONRPC_VERSION.to_string(),
                    id: response_id,
                    result: Some(gating_audit_result(
                        entries,
                        gap,
                        params.after_audit_id.as_deref(),
                        runtime.gating_retention(),
                    )),
                    error: None,
                }
            }
            Err(err) => JsonRpcResponse {
                jsonrpc: JSONRPC_VERSION.to_string(),
                id: response_id,
                result: None,
                error: Some(JsonRpcError {
                    code: -32602,
                    message: format!("Invalid params: {}", err.message()),
                    data: None,
                }),
            },
        },
        "meta/call_tool" => {
            let module_id = request.params.get("module_id").and_then(Value::as_str);
            let tool = request.params.get("tool").and_then(Value::as_str);
            let arguments = request
                .params
                .get("arguments")
                .cloned()
                .unwrap_or(serde_json::json!({}));

            match (module_id, tool) {
                (Some(module_id), Some(tool)) if !module_id.is_empty() && !tool.is_empty() => {
                    let route = route_module_call(
                        runtime,
                        &ModuleRouteRequest {
                            module_id: module_id.to_string(),
                            method: tool.to_string(),
                            params: arguments,
                        },
                        timeout,
                    );
                    match route {
                        Ok(response) => JsonRpcResponse {
                            jsonrpc: JSONRPC_VERSION.to_string(),
                            id: response_id,
                            result: Some(serde_json::json!({
                                "module_id": response.module_id,
                                "tool": response.method,
                                "result": response.payload
                            })),
                            error: None,
                        },
                        Err(ModuleRouteError::UnloadedModule(mid)) => JsonRpcResponse {
                            jsonrpc: JSONRPC_VERSION.to_string(),
                            id: response_id,
                            result: None,
                            error: Some(JsonRpcError {
                                code: -32601,
                                message: format!("Module '{mid}' not loaded"),
                                data: None,
                            }),
                        },
                        Err(err) => JsonRpcResponse {
                            jsonrpc: JSONRPC_VERSION.to_string(),
                            id: response_id,
                            result: None,
                            error: Some(JsonRpcError {
                                code: -32000,
                                message: format!("Tool call failed: {err:?}"),
                                data: None,
                            }),
                        },
                    }
                }
                _ => JsonRpcResponse {
                    jsonrpc: JSONRPC_VERSION.to_string(),
                    id: response_id,
                    result: None,
                    error: Some(JsonRpcError {
                        code: -32602,
                        message: "Invalid params: module_id and tool required".to_string(),
                        data: None,
                    }),
                },
            }
        }
        method if method.contains('/') && !method.starts_with("meta/") => {
            let module_id = method
                .split('/')
                .next()
                .map(ToString::to_string)
                .unwrap_or_default();
            let route = route_module_call(
                runtime,
                &ModuleRouteRequest {
                    module_id,
                    method: method.to_string(),
                    params: request.params,
                },
                timeout,
            );
            match route {
                Ok(response) => JsonRpcResponse {
                    jsonrpc: JSONRPC_VERSION.to_string(),
                    id: response_id,
                    result: Some(serde_json::json!({
                        "module_id": response.module_id,
                        "method": response.method,
                        "payload": response.payload
                    })),
                    error: None,
                },
                Err(ModuleRouteError::UnloadedModule(module_id)) => JsonRpcResponse {
                    jsonrpc: JSONRPC_VERSION.to_string(),
                    id: response_id,
                    result: None,
                    error: Some(JsonRpcError {
                        code: -32601,
                        message: format!("Module '{module_id}' not loaded"),
                        data: None,
                    }),
                },
                Err(err) => JsonRpcResponse {
                    jsonrpc: JSONRPC_VERSION.to_string(),
                    id: response_id,
                    result: None,
                    error: Some(JsonRpcError {
                        code: -32000,
                        message: format!("Module route failed: {err:?}"),
                        data: None,
                    }),
                },
            }
        }
        _ => JsonRpcResponse {
            jsonrpc: JSONRPC_VERSION.to_string(),
            id: response_id,
            result: None,
            error: Some(JsonRpcError {
                code: -32601,
                message: "Method not found".to_string(),
                data: None,
            }),
        },
    };
    if is_notification {
        String::new()
    } else {
        serialize_response(&response)
    }
}

/// Identity-first runtime context passed to the RPC handler.
#[derive(Clone)]
pub struct IdentityFirstContext {
    /// The owning public view: the context is handed to the RPC handler.
    pub runtime: crate::identity_first::PublicIdentityRuntime,
    pub roster_provider: std::sync::Arc<dyn crate::identity_first::contracts::RosterProvider>,
    pub topology_provider:
        Option<std::sync::Arc<dyn crate::identity_first::contracts::TopologyProvider>>,
    pub customizer: Option<std::sync::Arc<dyn crate::identity_first::contracts::AgentCustomizer>>,
    pub agent_memory_provider:
        Option<std::sync::Arc<dyn crate::identity_first::AgentMemoryProvider>>,
    pub mob_definition: Option<meerkat_mob::MobDefinition>,
    /// CONCRETE persistent session service reached through the transcript
    /// extension traits, for the `bound_member_transcript` operator verb (and
    /// `compact_member`'s before/after evidence). The erased
    /// `Arc<dyn MobSessionService>` cannot reach
    /// `SessionServiceTranscriptEditExt` (no trait upcasting), so composition
    /// must thread the typed handle here. `None` disables the verbs with a
    /// typed refusal.
    pub transcript_edit_service:
        Option<std::sync::Arc<dyn crate::memory::hygienist::TranscriptEditSessionService>>,
    /// The identity bridge's compaction-floor registry
    /// ([`crate::identity_first::MobSessionBridge::compaction_floors`]),
    /// shared here so the `compact_member` operator verb arms/disarms floors
    /// on the same registry the materialization path reads. `None` disables
    /// the verb with a typed refusal.
    pub compaction_floors: Option<std::sync::Arc<crate::identity_first::CompactionFloorRegistry>>,
}

/// The identity context of a mob this host serves, built from the mob's
/// own entry: the identity runtime, the roster, the topology and the agent
/// customizer of the identity context the host installed for that mob, the
/// mob's own definition, and the three services the host gave that mob's
/// entry for a request to its identity plane (the provider of its agent
/// memory, its transcript service, its compaction floors). `None` while the
/// mob's entry holds no identity context.
///
/// The stdio dispatch asks it for a mob that is not the launch mob; the
/// launch mob's context is the one the launch hands the dispatch. Every
/// member is read from the mob's entry and none is the launch's. A service
/// the host gave the entry none of is none here, and the verbs that need
/// it refuse for that mob, typed.
fn identity_context_of_a_served_mob(mob: &MobEntryRef<'_>) -> Option<IdentityFirstContext> {
    let context = mob.identity_first_context()?;
    let services = mob.identity_request_services().unwrap_or_default();
    Some(IdentityFirstContext {
        runtime: context.runtime(),
        roster_provider: std::sync::Arc::clone(&context.roster_provider),
        topology_provider: context.topology_provider.clone(),
        customizer: context.customizer.clone(),
        agent_memory_provider: services.agent_memory_provider,
        mob_definition: Some(mob.mob_handle().definition().clone()),
        transcript_edit_service: services.transcript_edit_service,
        compaction_floors: services.compaction_floors,
    })
}

/// The console events of the mob a request is for: its identities' pending
/// interactions, their run tracking and response phases, and their events.
/// Every key of a console event store is an identity name, and an identity
/// is a name inside one mob, so each mob has a store of its own. The launch
/// mob's is the host's store, the very one every reader of the launch mob's
/// console reads; any other mob's is its own store of the host's
/// ([`crate::unified_runtime::ConsoleEventStore::of_mob`]). An arm of the
/// dispatch, and a handler below it, takes a mob's console events here and
/// nowhere else, so a request for one mob's identity never reaches those of
/// another mob's identity of the same name.
fn console_events_of_a_served_mob(
    mob: &MobEntryRef<'_>,
) -> crate::unified_runtime::ConsoleEventStore {
    mob.console_events()
}

/// Test seam: the console events a handler of the unified dispatch takes
/// for the mob `mob` it resolved ([`console_events_of_a_served_mob`]).
#[cfg(test)]
pub(crate) fn console_events_of_a_served_mob_for_tests(
    mob: &MobEntryRef<'_>,
) -> crate::unified_runtime::ConsoleEventStore {
    console_events_of_a_served_mob(mob)
}

/// The params of an agent memory request, as its method parses them. A
/// request that carries no `realm` is for the memory realm of the mob it
/// names. The launch mob's is the wire's default realm, which the parse
/// supplies, as before. Any other mob's is the realm that mob's own agent
/// memory is configured with: it is read from the mob's identity runtime
/// and written into the params here. A realm the request names is left as
/// given, for either mob, and so are params that are no object.
async fn agent_memory_params_for<'a>(
    for_the_launch_mob: bool,
    identity_runtime: &crate::identity_first::IdentityRuntime,
    params: &'a Value,
) -> std::borrow::Cow<'a, Value> {
    if for_the_launch_mob {
        return std::borrow::Cow::Borrowed(params);
    }
    let Some(object) = params
        .as_object()
        .filter(|object| !object.contains_key("realm"))
    else {
        return std::borrow::Cow::Borrowed(params);
    };
    let Some(realm) = identity_runtime.agent_memory_realm().await else {
        return std::borrow::Cow::Borrowed(params);
    };
    let mut object = object.clone();
    object.insert("realm".to_string(), Value::String(realm));
    std::borrow::Cow::Owned(Value::Object(object))
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum IdentityMemberReadiness {
    Ready,
    TimedOut,
    Failed(String),
}

/// The owner readiness wait also collects fresh member snapshots. Retry
/// only refused snapshot observations, within the caller's remaining budget.
async fn wait_identity_members_ready_with_observation_retry<T, Wait, WaitFuture>(
    remaining: Duration,
    mut wait: Wait,
) -> IdentityMemberReadiness
where
    Wait: FnMut(Duration) -> WaitFuture,
    WaitFuture: Future<Output = Result<T, meerkat_mob::MobError>>,
{
    let deadline = tokio::time::Instant::now() + remaining;
    let result = if remaining.is_zero() {
        // A zero-timeout query has always admitted an immediately successful
        // owner read (including an empty roster). It cannot wait or retry.
        match tokio::time::timeout_at(deadline, wait(Duration::ZERO)).await {
            Ok(Err(meerkat_mob::MobError::LifecycleOperationAdmissionPending {
                intent,
                stage,
            })) if intent == "member_status_observation"
                && stage == "observation_lane_saturated" =>
            {
                return IdentityMemberReadiness::TimedOut;
            }
            Ok(result) => result,
            Err(_) => return IdentityMemberReadiness::TimedOut,
        }
    } else {
        crate::member_status_observation::retry_member_status_observation(deadline, || {
            wait(deadline.saturating_duration_since(tokio::time::Instant::now()))
        })
        .await
    };
    match result {
        Ok(_) => IdentityMemberReadiness::Ready,
        Err(meerkat_mob::MobError::ActorCommandTimedOut {
            command_kind: "MemberStatus",
            stage: "member_status_observation",
        }) => IdentityMemberReadiness::TimedOut,
        Err(error) if crate::unified_runtime::mob_ops::is_ready_wait_timeout(&error) => {
            IdentityMemberReadiness::TimedOut
        }
        Err(error) => IdentityMemberReadiness::Failed(error.to_string()),
    }
}

struct IdentityStartupReadyWait {
    status: crate::identity_first::IdentityBootstrapStatus,
    timed_out: bool,
    startup_ready: bool,
}

/// Join identity bootstrap terminality and mob-member readiness at one
/// bootstrap generation. The readiness callback takes owned ids so production
/// can move them into the mob future while deterministic tests inject a gated
/// completion/error without mocking the full mob actor.
async fn wait_identity_startup_ready<F, Fut>(
    identity_rt: &crate::identity_first::IdentityRuntime,
    wait_timeout: Duration,
    mut wait_members: F,
) -> Result<IdentityStartupReadyWait, String>
where
    F: FnMut(Vec<meerkat_mob::ids::AgentIdentity>, Duration) -> Fut + Send,
    Fut: Future<Output = IdentityMemberReadiness> + Send,
{
    let started = std::time::Instant::now();
    let (mut status, mut timed_out, mut generation) = identity_rt
        .wait_identity_bootstrap_terminal_with_generation(wait_timeout)
        .await;
    loop {
        if timed_out || !status.ready {
            return Ok(IdentityStartupReadyWait {
                status,
                timed_out,
                startup_ready: false,
            });
        }

        // Subscribe before validating the terminal snapshot so a reconcile
        // that starts during member readiness wakes this loop instead of
        // combining observations from two different passes.
        let mut bootstrap_changes = identity_rt.subscribe_identity_bootstrap_status();
        let (current_generation, current_status) =
            identity_rt.identity_bootstrap_status_with_generation();
        if current_generation != generation || current_status != status {
            let remaining = wait_timeout.saturating_sub(started.elapsed());
            if remaining.is_zero() {
                return Ok(IdentityStartupReadyWait {
                    status: current_status,
                    timed_out: true,
                    startup_ready: false,
                });
            }
            (status, timed_out, generation) = identity_rt
                .wait_identity_bootstrap_terminal_with_generation(remaining)
                .await;
            continue;
        }

        let member_ids = identity_rt
            .identity_bootstrap_member_ids_for_status(&status)
            .await
            .map_err(|error| {
                format!("identity bootstrap readiness could not read Core's members: {error}")
            })?;
        let (mapped_generation, mapped_status) =
            identity_rt.identity_bootstrap_status_with_generation();
        if mapped_generation != generation || mapped_status != status {
            let remaining = wait_timeout.saturating_sub(started.elapsed());
            if remaining.is_zero() {
                return Ok(IdentityStartupReadyWait {
                    status: mapped_status,
                    timed_out: true,
                    startup_ready: false,
                });
            }
            (status, timed_out, generation) = identity_rt
                .wait_identity_bootstrap_terminal_with_generation(remaining)
                .await;
            continue;
        }
        if member_ids.len() != status.identities.len() {
            return Err("identity bootstrap readiness mapping is incomplete".to_string());
        }

        let remaining = wait_timeout.saturating_sub(started.elapsed());
        let readiness = wait_members(member_ids, remaining);
        tokio::pin!(readiness);
        let readiness_result = tokio::select! {
            result = &mut readiness => Some(result),
            changed = bootstrap_changes.changed() => {
                if changed.is_err() {
                    return Err(
                        "identity bootstrap readiness status channel closed".to_string(),
                    );
                }
                None
            }
        };
        let Some(readiness_result) = readiness_result else {
            let remaining = wait_timeout.saturating_sub(started.elapsed());
            if remaining.is_zero() {
                let (_, latest) = identity_rt.identity_bootstrap_status_with_generation();
                return Ok(IdentityStartupReadyWait {
                    status: latest,
                    timed_out: true,
                    startup_ready: false,
                });
            }
            (status, timed_out, generation) = identity_rt
                .wait_identity_bootstrap_terminal_with_generation(remaining)
                .await;
            continue;
        };

        // `select!` may choose a simultaneously-ready stale member result
        // even though the bootstrap-change branch is ready too. Validate the
        // generation before handling success, timeout, or error alike.
        let (result_generation, result_status) =
            identity_rt.identity_bootstrap_status_with_generation();
        if result_generation != generation || result_status != status {
            let remaining = wait_timeout.saturating_sub(started.elapsed());
            if remaining.is_zero() {
                return Ok(IdentityStartupReadyWait {
                    status: result_status,
                    timed_out: true,
                    startup_ready: false,
                });
            }
            (status, timed_out, generation) = identity_rt
                .wait_identity_bootstrap_terminal_with_generation(remaining)
                .await;
            continue;
        }
        match readiness_result {
            IdentityMemberReadiness::Ready => {
                let (ready_generation, ready_status) =
                    identity_rt.identity_bootstrap_status_with_generation();
                if ready_generation == generation && ready_status == status {
                    return Ok(IdentityStartupReadyWait {
                        status,
                        timed_out: false,
                        startup_ready: true,
                    });
                }
                let remaining = wait_timeout.saturating_sub(started.elapsed());
                if remaining.is_zero() {
                    return Ok(IdentityStartupReadyWait {
                        status: ready_status,
                        timed_out: true,
                        startup_ready: false,
                    });
                }
                (status, timed_out, generation) = identity_rt
                    .wait_identity_bootstrap_terminal_with_generation(remaining)
                    .await;
            }
            IdentityMemberReadiness::TimedOut => {
                return Ok(IdentityStartupReadyWait {
                    status,
                    timed_out: true,
                    startup_ready: false,
                });
            }
            IdentityMemberReadiness::Failed(error) => {
                return Err(format!("identity bootstrap readiness failed: {error}"));
            }
        }
    }
}

pub fn handle_unified_rpc_json<'a>(
    runtime: &'a UnifiedRuntime,
    request_json: &'a str,
    timeout: Duration,
    http_base_url: Option<&'a str>,
    identity_ctx: Option<&'a IdentityFirstContext>,
) -> Pin<Box<dyn Future<Output = String> + Send + 'a>> {
    handle_unified_rpc_json_with_live(
        runtime,
        request_json,
        timeout,
        http_base_url,
        identity_ctx,
        None,
    )
}

/// Runtime-owned JSON-RPC dispatch. Hosts that keep the unified runtime in an
/// [`Arc`] should use this entrypoint so cancellation-safe member mutations
/// can move a runtime owner into the identity foreground supervisor.
pub fn handle_unified_rpc_json_arc<'a>(
    runtime: &'a Arc<UnifiedRuntime>,
    request_json: &'a str,
    timeout: Duration,
    http_base_url: Option<&'a str>,
    identity_ctx: Option<&'a IdentityFirstContext>,
) -> Pin<Box<dyn Future<Output = String> + Send + 'a>> {
    handle_unified_rpc_json_with_live_arc(
        runtime,
        request_json,
        timeout,
        http_base_url,
        identity_ctx,
        None,
    )
}

/// [`handle_unified_rpc_json`] plus the gateway's type-erased live handler
/// (`meta/live/*`). `None` keeps every live method answering the typed
/// `live_unavailable` error — the posture of an ephemeral gateway or a
/// deployment that did not opt into `runtime_options.live`.
pub fn handle_unified_rpc_json_with_live<'a>(
    runtime: &'a UnifiedRuntime,
    request_json: &'a str,
    timeout: Duration,
    http_base_url: Option<&'a str>,
    identity_ctx: Option<&'a IdentityFirstContext>,
    live: Option<&'a crate::live_wiring::LiveRpcHandler>,
) -> Pin<Box<dyn Future<Output = String> + Send + 'a>> {
    Box::pin(handle_unified_rpc_json_inner(
        runtime,
        None,
        request_json,
        timeout,
        http_base_url,
        identity_ctx,
        live,
    ))
}

/// [`handle_unified_rpc_json_with_live`] with an owned runtime available to
/// cancellation-safe foreground operations.
pub fn handle_unified_rpc_json_with_live_arc<'a>(
    runtime: &'a Arc<UnifiedRuntime>,
    request_json: &'a str,
    timeout: Duration,
    http_base_url: Option<&'a str>,
    identity_ctx: Option<&'a IdentityFirstContext>,
    live: Option<&'a crate::live_wiring::LiveRpcHandler>,
) -> Pin<Box<dyn Future<Output = String> + Send + 'a>> {
    Box::pin(handle_unified_rpc_json_inner(
        runtime.as_ref(),
        Some(runtime),
        request_json,
        timeout,
        http_base_url,
        identity_ctx,
        live,
    ))
}

/// Serialized RPC response plus any experimental live publication custody.
/// A transport owner settles this only after its actual write and flush
/// result is known.
pub struct SerializedRpcResponseDelivery {
    pub response: String,
    #[cfg(feature = "openai-live")]
    delivery: Option<crate::live_wiring::LiveRpcResponseDeliveryCustody>,
}

impl SerializedRpcResponseDelivery {
    #[must_use]
    pub fn plain(response: String) -> Self {
        Self {
            response,
            #[cfg(feature = "openai-live")]
            delivery: None,
        }
    }

    #[cfg(all(test, feature = "openai-live-test"))]
    pub(crate) fn with_delivery_for_test(
        response: String,
        delivery: meerkat::surface::LiveWebrtcAnswerDeliveryCustody,
    ) -> Self {
        Self {
            response,
            delivery: Some(
                crate::live_wiring::LiveRpcResponseDeliveryCustody::WebrtcAnswer(delivery),
            ),
        }
    }

    #[cfg(all(test, feature = "openai-live"))]
    pub(crate) fn with_open_delivery_for_test(
        response: String,
        delivery: crate::live_wiring::LiveOpenResponseDeliveryCustody,
    ) -> Self {
        Self {
            response,
            delivery: Some(crate::live_wiring::LiveRpcResponseDeliveryCustody::Open(
                delivery,
            )),
        }
    }

    /// Commit or reject live publication after the outer response write.
    pub async fn settle_delivery(&mut self, delivered: bool) -> Result<(), String> {
        #[cfg(feature = "openai-live")]
        if let Some(custody) = self.delivery.take() {
            return if delivered {
                custody.delivered().await
            } else {
                custody.rejected().await
            };
        }
        // Keep the public async contract identical when live custody is not
        // compiled in. The experimental branch above performs the real await.
        #[cfg(not(feature = "openai-live"))]
        std::future::ready(()).await;
        let _ = delivered;
        Ok(())
    }
}

impl Drop for SerializedRpcResponseDelivery {
    fn drop(&mut self) {
        #[cfg(feature = "openai-live")]
        drop(self.delivery.take());
    }
}

/// Delivery-aware variant used by an outer writer that can acknowledge the
/// actual response write instead of treating JSON encoding as publication.
pub fn handle_unified_rpc_json_with_live_arc_delivery<'a>(
    runtime: &'a Arc<UnifiedRuntime>,
    request_json: &'a str,
    timeout: Duration,
    http_base_url: Option<&'a str>,
    identity_ctx: Option<&'a IdentityFirstContext>,
    live: Option<&'a crate::live_wiring::LiveRpcHandler>,
) -> Pin<Box<dyn Future<Output = SerializedRpcResponseDelivery> + Send + 'a>> {
    Box::pin(async move {
        #[cfg(feature = "openai-live")]
        {
            let (response, mut delivery) = crate::live_wiring::capture_live_rpc_response_delivery(
                handle_unified_rpc_json_inner(
                    runtime.as_ref(),
                    Some(runtime),
                    request_json,
                    timeout,
                    http_base_url,
                    identity_ctx,
                    live,
                ),
            )
            .await;
            if response.is_empty()
                && let Some(custody) = delivery.take()
            {
                let _ = custody.rejected().await;
            }
            SerializedRpcResponseDelivery { response, delivery }
        }
        #[cfg(not(feature = "openai-live"))]
        SerializedRpcResponseDelivery {
            response: handle_unified_rpc_json_inner(
                runtime.as_ref(),
                Some(runtime),
                request_json,
                timeout,
                http_base_url,
                identity_ctx,
                live,
            )
            .await,
        }
    })
}

/// Typed error code for a read-only console arm that exhausted its deadline.
///
/// Continues the operator-verb block (`OPERATOR_SESSION_BUSY_CODE` -32015,
/// `OPERATOR_VERB_UNAVAILABLE_CODE` -32016). The `-32001..-32005` range is the
/// identity plane and `-32004` is the SDKs' reserved capability code, so the
/// read-timeout signal takes the next free code above the operator block.
pub const CONSOLE_READ_TIMEOUT_CODE: i64 = -32017;

/// Read budget for console/identity arms that cross the member's session task
/// or the mob actor loop.
///
/// Both seams are strict sequential command loops, so a member that is busy -
/// a long tool chain, a post-cycle compaction - makes every console read on
/// that member queue behind the turn with no signal at all. That is the production incident
/// shape (2026-08-16): `meta/identity/resolved_tools` hung past 60 seconds
/// and never completed, because a read has no way to say "the loop is busy".
///
/// Thirty seconds is deliberately generous. These arms take snapshot reads,
/// not turns, so a healthy one answers in milliseconds; a bound this loose
/// fires only when the loop is genuinely blocked rather than merely slow.
const CONSOLE_READ_BUDGET: Duration = Duration::from_secs(30);

/// Effective read budget: `META_CONSOLE_READ_TIMEOUT_SECS` overrides the
/// default, clamped to [1, 3600] seconds. The floor keeps `0` from failing
/// every read; the ceiling keeps a mistyped value from silently restoring the
/// unbounded wait this replaces (the `META_BRIDGE_ACTOR_ADMISSION_SECS`
/// idiom).
///
/// The dispatch `timeout` argument is deliberately NOT the source here: it is
/// the gateway's runtime-event drain budget reused as a dispatch parameter,
/// and callers pass values as low as one second. Deriving the read budget
/// from it would convert slow-but-working reads into typed failures.
fn console_read_budget() -> Duration {
    parse_console_read_budget(
        std::env::var("META_CONSOLE_READ_TIMEOUT_SECS")
            .ok()
            .as_deref(),
    )
}

fn parse_console_read_budget(raw: Option<&str>) -> Duration {
    raw.and_then(|value| value.trim().parse::<u64>().ok())
        .map(|secs| Duration::from_secs(secs.clamp(1, 3600)))
        .unwrap_or(CONSOLE_READ_BUDGET)
}

/// Bound a READ-ONLY console arm, converting a silent queue-behind-the-turn
/// hang into a typed error naming the arm and the seam it was awaiting.
///
/// Only pure reads may route through here. Abandoning the future drops the
/// reply oneshot of an in-flight `send_actor_command` or session-service read.
/// Meerkat skips queued member-list and member-status observations whose reply
/// receiver has closed; an observation already executing may finish, and other
/// pure reads may still execute before their reply send fails. Mutation and
/// lifecycle arms - and reads that run inside a member authority transaction,
/// such as `cross_mob/peer_info` - keep their own semantics and MUST NOT be
/// wrapped.
async fn with_read_deadline<F>(
    arm: &'static str,
    awaiting: &'static str,
    response_id: Value,
    fut: F,
) -> JsonRpcResponse
where
    F: Future<Output = JsonRpcResponse>,
{
    let budget = console_read_budget();
    match tokio::time::timeout(budget, fut).await {
        Ok(response) => response,
        Err(_) => console_read_timeout_response(arm, awaiting, budget, response_id),
    }
}

fn console_read_timeout_response(
    arm: &'static str,
    awaiting: &'static str,
    budget: Duration,
    response_id: Value,
) -> JsonRpcResponse {
    JsonRpcResponse {
        jsonrpc: JSONRPC_VERSION.to_string(),
        id: response_id,
        result: None,
        error: Some(JsonRpcError {
            code: CONSOLE_READ_TIMEOUT_CODE,
            message: format!(
                "{arm} timed out after {}s awaiting {awaiting}; the member's session task or \
                 the mob actor loop may be mid-turn, and both are strict sequential command \
                 loops - reads queue behind a running turn rather than degrading",
                budget.as_secs()
            ),
            data: Some(serde_json::json!({
                "kind": "console_read_timeout",
                "arm": arm,
                "awaiting": awaiting,
                "timeout_secs": budget.as_secs(),
            })),
        }),
    }
}

/// The methods of this dispatch that take `member_mob_id`, the mob a member
/// sits in when that is a mob a member of the served mob made: the member
/// release and the host's dispatch to a member. Sorted.
const STDIO_METHODS_TAKING_MEMBER_MOB_ID: &[&str] = &["meta/release_member", "meta/send_message"];

/// The refusal of a request that carries `member_mob_id` on a method that
/// does not take it: invalid params, naming the field and the method, with
/// no kind. Such a request is never read for the served mob's member of
/// the name it carries, which is another member than the one it names.
/// `null`, or no such member of params: not given.
fn member_mob_id_not_taken(method: &str, params: &Value) -> Option<JsonRpcError> {
    if STDIO_METHODS_TAKING_MEMBER_MOB_ID.contains(&method) {
        return None;
    }
    match params.get("member_mob_id") {
        None | Some(Value::Null) => None,
        Some(_) => Some(JsonRpcError {
            code: -32602,
            message: format!("Invalid params: {method} does not take member_mob_id"),
            data: None,
        }),
    }
}

/// The methods a candidate launch
/// (`runtime_options.mob_composition.authority = "candidate"`) refuses with
/// `-32047` `candidate_launch`, on every RPC surface that serves them. Each
/// retires a stored member, respawns or resets it, recomputes the roster or
/// rewires members, which is the authoritative launch's to change; decides a
/// pending gate, whose decision resumes the authoritative launch's work, or
/// withdraws one, which settles a request the authoritative launch raised
/// and still waits on; evaluates a gating action, in any risk tier (an
/// evaluation is an answer the gating owner records, and may hold for a
/// decision: the record is the authoritative launch's to make, and a
/// candidate can decide nothing it holds);
/// creates a session (a spawn, an ensure, a helper, a fork or an attach),
/// which nothing holds and whose turns could reach a held member through
/// peer comms; or admits input to a member or acts on its runs and session. A member input
/// admitted on a candidate would be served by a registration the candidate's
/// shutdown must then stop, ending the stored work with it, so a candidate
/// admits none. The operator mutations follow: each writes state the
/// authoritative launch reads from the shared state directory (routes,
/// memory, labels, the Console's access policy and session fences, blobs,
/// flow runs, jobs), invokes a tool or starts a monitor, or drives a live
/// channel, which a candidate opens none of. (`meta/reconcile_edges` is not
/// refused: a candidate answers it with a dry run. WorkGraph writes and the
/// host-executing arms of other methods are refused by
/// [`candidate_launch_refuses`].)
pub(crate) const CANDIDATE_LAUNCH_REFUSED_METHODS: &[&str] = &[
    "meta/retire",
    "meta/identity/warm",
    "meta/retire_member",
    "meta/release_member",
    "meta/respawn",
    "meta/respawn_member",
    "meta/reset",
    "meta/reset_all",
    "meta/delete_identity",
    "meta/reconcile_identity",
    "meta/rediscover",
    "meta/cross_mob/wire",
    "meta/cross_mob/unwire",
    "meta/cross_mob/wire_local",
    "meta/cross_mob/unwire_local",
    "meta/topology/apply",
    "meta/gating/decide",
    "meta/gating/withdraw",
    "meta/gating/evaluate",
    "meta/spawn_member",
    "meta/ensure_member",
    "meta/spawn_helper",
    "meta/fork_helper",
    "meta/fork_member",
    "meta/attach_existing_session",
    "meta/send",
    "meta/send_message",
    "meta/interact",
    "meta/dispatch",
    "meta/delivery/send",
    "meta/cross_mob/send",
    "meta/run_flow",
    "meta/reload_member",
    "meta/stop_member_run",
    "meta/force_cancel_member",
    "meta/compact_member",
    // Rewrites of a member's session transcript.
    "meta/bound_member_transcript",
    "meta/prune_member_system_rows",
    "meta/member_activate_instruction",
    "meta/live/open",
    "meta/console/send",
    crate::console_voice::VOICE_OPEN_METHOD,
    "meta/console/recover_send",
    // Operator instruction writes: the mob's journal, which the
    // authoritative launch delivers to its members.
    "meta/set_instruction",
    "meta/revoke_instruction",
    // Console schedules: a deferred send's definition or its end, in the
    // schedule store the authoritative launch drains.
    "meta/schedule/create",
    "meta/schedule/update",
    "meta/schedule/pause",
    "meta/schedule/resume",
    "meta/schedule/delete",
    // Operator mutations.
    "meta/call_tool",
    "meta/routing/routes/add",
    "meta/routing/routes/delete",
    // A resolution is one call to the host's router module, which is the
    // host's own program and can act.
    "meta/routing/resolve",
    "meta/memory/index",
    "meta/memory/quarantine/decide",
    "meta/agent_memory/purge",
    "meta/agent_memory/remember",
    "meta/agent_memory/update",
    "meta/agent_memory/forget",
    "meta/agent_memory/forget_in_scope",
    "meta/agent_memory/keep",
    "meta/mob_labels/set",
    "meta/mob_labels/delete",
    "meta/run_labels/set",
    "meta/run_labels/delete",
    "meta/access/set",
    "meta/access/enable",
    "meta/access/rules/upsert",
    "meta/access/rules/delete",
    "meta/access/groups/set",
    "meta/access/groups/delete",
    CONSOLE_REVOKE_SESSIONS_METHOD,
    CONSOLE_SIGN_OUT_METHOD,
    // A person's dismissal of one of their attention items, in the realm's
    // metadata store the authoritative launch reads.
    CONSOLE_ATTENTION_DISMISS_METHOD,
    "meta/blob/upload",
    "meta/cancel_flow",
    "jobs/cancel",
    "jobs/retry",
    "monitors/start",
    "meta/live/close",
    "meta/live/refresh",
    "meta/live/send_input",
    "meta/live/commit_input",
    "meta/live/interrupt",
    "meta/live/truncate",
    "meta/live/playback_complete",
    "meta/live/replacement_required",
    "meta/live/playback_owner/register",
    "meta/live/playback_owner/revoke",
    "live/webrtc/answer",
    // Starts the configured modules not loaded yet: external processes whose
    // start can act.
    "meta/reconcile",
];

/// Whether a candidate launch whose state directory is `state_dir` refuses
/// `method` with `params`: one of [`CANDIDATE_LAUNCH_REFUSED_METHODS`]; a
/// member declaration mutation (an identity adoption or a tool declaration
/// apply, [`mob_methods::is_member_declaration_mutating_method`]), which
/// writes durable member intent and schedules the identity convergence that
/// can replace a stored member; a scoped tool grant write
/// ([`tool_grant_methods::is_tool_grant_mutating_method`]), which writes the
/// runtime's grant rows and can seat a member; a realm MCP write
/// ([`realm_mcp_methods::is_realm_mcp_mutating_method`]), which writes the
/// realm's own config document or its credential store; a change of the
/// mob's long-term agents
/// ([`identity_methods::is_identity_family_mutating_method`]), which writes
/// the mob's identity store, its seats and its held decisions; a WorkGraph
/// write ([`workgraph_methods::is_workgraph_mutating_method`]); a change of
/// what the host declared for the responsibility register
/// ([`work_register_methods::is_work_register_host_mutating_method`]), which
/// only the launch that speaks for its composition records; the
/// host-executing or externally writing arm of a method a candidate
/// otherwise serves ([`candidate_launch_refuses_host_execution`]); or a
/// Flow Editor change ([`candidate_launch_refuses_mobpack_change`]); or a
/// change of the mobs of the host
/// ([`mob_hosting::is_mob_hosting_mutating_method`]): a create, a stop, a
/// resume or a destroy of a mob is the authoritative launch's; or a change
/// of a mob's member hosts
/// ([`mob_host_methods::is_mob_host_mutating_method`]): a bind and a revoke
/// write the mob's journal and its host authority record, and a revoke ends
/// the materializations a host holds. Reads
/// still answer: the declaration read, the grant reads, the WorkGraph reads,
/// the draft reads, a deploy plan, a structural validation, a BigQuery
/// read, the list of the host's mobs and the list of a mob's member hosts
/// among them.
pub(crate) fn candidate_launch_refuses(
    method: &str,
    params: &Value,
    state_dir: Option<&std::path::Path>,
) -> bool {
    CANDIDATE_LAUNCH_REFUSED_METHODS.contains(&method)
        || mob_methods::is_member_declaration_mutating_method(method)
        || tool_grant_methods::is_tool_grant_mutating_method(method)
        || realm_mcp_methods::is_realm_mcp_mutating_method(method)
        || identity_methods::is_identity_family_mutating_method(method)
        || workgraph_methods::is_workgraph_mutating_method(method)
        || work_register_methods::is_work_register_host_mutating_method(method)
        || mob_hosting::is_mob_hosting_mutating_method(method)
        || mob_host_methods::is_mob_host_mutating_method(method)
        || candidate_launch_refuses_host_execution(method, params)
        || candidate_launch_refuses_mobpack_change(method, params, state_dir)
}

/// What a Flow Editor change does on the host ([`mobpack_authoring_change`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum MobpackAuthoringChange {
    /// Writes the Flow Editor's draft store.
    DraftStoreWrite,
    /// Writes a mobpack archive and runs `rkat` on the host.
    HostRun,
}

/// The change a mobpack authoring request makes, `None` for one that only
/// reads and renders. This is the one list of the Flow Editor's changes:
/// the draft store writes (`meta/mobpacks/create`, `save`, `delete`, `undo`
/// and `redo`), a deploy with `execute` and a validation with
/// `rkat_validate`, each arm decided on the request as its handler parses
/// it. The Console's caller check of the Flow Editor
/// ([`is_mobpack_authoring_change`]) and a candidate launch's refusal
/// ([`candidate_launch_refuses_mobpack_change`]) both read it, so the two
/// cannot drift.
pub(crate) fn mobpack_authoring_change(
    method: &str,
    params: &Value,
) -> Option<MobpackAuthoringChange> {
    match method {
        "meta/mobpacks/create"
        | "meta/mobpacks/save"
        | "meta/mobpacks/delete"
        | "meta/mobpacks/undo"
        | "meta/mobpacks/redo" => Some(MobpackAuthoringChange::DraftStoreWrite),
        "meta/mobpacks/deploy" if crate::mobpack::deploy_execute_requested(params) => {
            Some(MobpackAuthoringChange::HostRun)
        }
        "meta/mobpacks/validate" if crate::mobpack::validate_with_rkat_requested(params) => {
            Some(MobpackAuthoringChange::HostRun)
        }
        _ => None,
    }
}

/// Whether a mobpack authoring request changes anything
/// ([`mobpack_authoring_change`]).
pub(crate) fn is_mobpack_authoring_change(method: &str, params: &Value) -> bool {
    mobpack_authoring_change(method, params).is_some()
}

/// Whether a candidate launch refuses a Flow Editor change
/// ([`mobpack_authoring_change`]): each one that runs `rkat` on the host,
/// and each draft store write but one to a store file the caller names
/// (`store_path`) outside the launch's `state_dir` and the gateway home
/// that is not the store `META_FLOW_EDITOR_DRAFT_STORE` names
/// ([`draft_store_write_reaches_a_read_store`]).
fn candidate_launch_refuses_mobpack_change(
    method: &str,
    params: &Value,
    state_dir: Option<&std::path::Path>,
) -> bool {
    match mobpack_authoring_change(method, params) {
        Some(MobpackAuthoringChange::HostRun) => true,
        Some(MobpackAuthoringChange::DraftStoreWrite) => draft_store_write_reaches_a_read_store(
            params,
            state_dir,
            crate::mobpack::env_draft_store_path().as_deref(),
        ),
        None => false,
    }
}

/// Whether a draft write with `params` reaches a store the authoritative
/// launch reads: the store a write names no file for (`env_store`, the one
/// `META_FLOW_EDITOR_DRAFT_STORE` names, or else the gateway home's), the
/// `env_store` file itself however a `store_path` spells it, and anything
/// under the launch's `state_dir` or the gateway home. Paths are compared as
/// the file system resolves them. A named path that climbs (`..`) reaches
/// one as well, since where it lands is not read here.
fn draft_store_write_reaches_a_read_store(
    params: &Value,
    state_dir: Option<&std::path::Path>,
    env_store: Option<&std::path::Path>,
) -> bool {
    let Some(named) = params
        .get("store_path")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|path| !path.is_empty())
        .map(std::path::Path::new)
    else {
        return true;
    };
    if named
        .components()
        .any(|component| matches!(component, std::path::Component::ParentDir))
    {
        return true;
    }
    let named = resolved_host_path(named);
    env_store.is_some_and(|store| named == resolved_host_path(store))
        || state_dir
            .map(std::path::Path::to_path_buf)
            .into_iter()
            .chain(crate::storage_layout::derived_gateway_home().ok())
            .any(|root| named.starts_with(resolved_host_path(&root)))
}

/// `path` as the file system resolves it, as far as it exists: its longest
/// existing ancestor canonicalized, with the rest appended, and a relative
/// path taken from the working directory.
fn resolved_host_path(path: &std::path::Path) -> std::path::PathBuf {
    let absolute = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir().map_or_else(|_| path.to_path_buf(), |cwd| cwd.join(path))
    };
    let mut existing = absolute.as_path();
    let mut rest = Vec::new();
    loop {
        if let Ok(canonical) = std::fs::canonicalize(existing) {
            return rest
                .iter()
                .rev()
                .fold(canonical, |resolved, part| resolved.join(part));
        }
        match (existing.parent(), existing.file_name()) {
            (Some(parent), Some(name)) => {
                rest.push(name.to_os_string());
                existing = parent;
            }
            _ => return absolute,
        }
    }
}

/// The arms of methods a candidate otherwise serves that run something on
/// the host or write outside it, other than the Flow Editor's changes
/// ([`candidate_launch_refuses_mobpack_change`]):
/// `meta/session_store/bigquery`'s row insert. It is decided on the request
/// as its handler parses it.
fn candidate_launch_refuses_host_execution(method: &str, params: &Value) -> bool {
    match method {
        "meta/session_store/bigquery" => matches!(
            parse_bigquery_session_store_operation(params),
            Ok(BigQuerySessionStoreOperation::StreamInsert)
        ),
        _ => false,
    }
}

/// The typed refusal of `meta/mobpacks/deploy` with `execute: true` on a
/// runtime whose agent factories hold a host-chosen provider credential
/// store, or whose members build from a native realm or with a member auth
/// binding, before anything is written or run: the deploy writes a mobpack
/// archive and runs `rkat mob run`, a process of its own that would resolve
/// provider credentials in the process default store and configuration
/// instead. `-32004` with `data.kind = "provider_credentials_not_carried"`.
/// `None` without either, and for every other request (deploy plans
/// included).
pub(crate) fn explicit_provider_credentials_refusal(
    explicit_provider_credentials: bool,
    method: &str,
    params: &Value,
    response_id: Value,
) -> Option<JsonRpcResponse> {
    let executes =
        method == "meta/mobpacks/deploy" && crate::mobpack::deploy_execute_requested(params);
    if !(explicit_provider_credentials && executes) {
        return None;
    }
    Some(JsonRpcResponse {
        jsonrpc: JSONRPC_VERSION.to_string(),
        id: response_id,
        result: None,
        error: Some(JsonRpcError {
            code: CAPABILITY_UNAVAILABLE_CODE,
            message: format!(
                "{method} with execute is refused: this runtime resolves provider \
                 credentials through a store, configuration or binding its host chose, and \
                 the rkat process a host deploy runs would resolve them in the process \
                 defaults instead; the deploy plan (execute: false) still answers"
            ),
            data: Some(serde_json::json!({ "kind": "provider_credentials_not_carried" })),
        }),
    })
}

/// A candidate launch's typed refusal of `method` with `params`, before
/// anything is read or written: `-32047` with `data.kind =
/// "candidate_launch"`, the refusal a candidate answers for a mob
/// announcement change. `None` for a launch that speaks for its
/// composition, and for a method a candidate serves
/// ([`candidate_launch_refuses`], over the launch's `state_dir`).
pub(crate) fn candidate_launch_refusal(
    speaks_for_composition: bool,
    state_dir: Option<&std::path::Path>,
    method: &str,
    params: &Value,
    response_id: Value,
) -> Option<JsonRpcResponse> {
    if speaks_for_composition || !candidate_launch_refuses(method, params, state_dir) {
        return None;
    }
    Some(candidate_launch_refused(method, response_id))
}

/// A candidate launch's typed refusal of `method`: `-32047` with
/// `data.kind = "candidate_launch"`. The refusal of a session revocation
/// names where to revoke instead.
fn candidate_launch_refused(method: &str, response_id: Value) -> JsonRpcResponse {
    let message = if method == CONSOLE_REVOKE_SESSIONS_METHOD {
        format!(
            "{method} is refused: this gateway is a candidate launch, which writes no session \
             fence; revoke the sessions on the authoritative launch, whose fence record this \
             launch's Console reads"
        )
    } else if method == CONSOLE_SIGN_OUT_METHOD {
        format!(
            "{method} is refused: this gateway is a candidate launch, which writes no session \
             fence; sign out on the authoritative launch, whose fence record this launch's \
             Console reads"
        )
    } else {
        format!(
            "{method} is refused: this gateway is a candidate launch, and its stored members' \
             roster and work, and the state it shares with the authoritative launch, belong \
             to that launch; reads still answer"
        )
    };
    JsonRpcResponse {
        jsonrpc: JSONRPC_VERSION.to_string(),
        id: response_id,
        result: None,
        error: Some(JsonRpcError {
            code: crate::mob_announcements::rpc::ANNOUNCEMENTS_REFUSED_CODE,
            message,
            data: Some(serde_json::json!({ "kind": "candidate_launch" })),
        }),
    }
}

/// Whether the stdio dispatch gives `method` to the live arm: every
/// `meta/live/*` method, and on an `openai-live` build the WebRTC answer
/// method `live/webrtc/answer`, the one live method outside `meta/`.
fn is_stdio_live_method(method: &str) -> bool {
    method.starts_with("meta/live/")
        || cfg!(feature = "openai-live") && method == "live/webrtc/answer"
}

/// Whether the stdio dispatch gives `method` to the loaded-module arm, as a
/// call of the module its first segment names: a method with a slash that is
/// outside `meta/` and is not a live method ([`is_stdio_live_method`]).
/// `live/webrtc/answer` has a module call's shape, and the exclusion keeps
/// the module arm from taking it as a call of a module named `live`. The
/// two arms' guards are disjoint, so their order in the match decides
/// nothing.
fn is_stdio_module_method(method: &str) -> bool {
    method.contains('/') && !method.starts_with("meta/") && !is_stdio_live_method(method)
}

/// The live arm's answer as the stdio dispatch gives it. On an `openai-live`
/// build an error answer first rejects the response custody its handler left
/// for the gateway's writer: an error publishes nothing, and the writer
/// settles a written answer as delivered whatever it says.
async fn stdio_live_answer(response: JsonRpcResponse) -> JsonRpcResponse {
    #[cfg(feature = "openai-live")]
    {
        crate::live_wiring::reject_live_rpc_response_delivery_of_error(response).await
    }
    #[cfg(not(feature = "openai-live"))]
    {
        response
    }
}

async fn handle_unified_rpc_json_inner(
    runtime: &UnifiedRuntime,
    runtime_owner: Option<&Arc<UnifiedRuntime>>,
    request_json: &str,
    timeout: Duration,
    http_base_url: Option<&str>,
    launch_identity_ctx: Option<&IdentityFirstContext>,
    live: Option<&crate::live_wiring::LiveRpcHandler>,
) -> String {
    // Every method enters here, whatever door handed the request over:
    // the stdio reader, the Console's HTTP door, or a host in process.
    // The request is walked as the text it is, in front of its first
    // parse. One that uses a key the JSON layer reserves for itself, or
    // nests deeper than a value is kept, is refused as an invalid
    // request under its own id: a value in it would be written into a
    // store of Meta's and could not be read back. A notification gets
    // no answer, as any notification.
    if let Some(refused) = meerkat::surface::RefusedJsonRpcLine::of(request_json) {
        return match refused.kind() {
            meerkat::surface::RefusedJsonRpcLineKind::Notification => String::new(),
            _ => crate::reserved_json_keys::json_rpc_refusal(&refused).to_string(),
        };
    }
    let raw_request: Value = match serde_json::from_str(request_json) {
        Ok(raw_request) => raw_request,
        Err(_) => {
            return serialize_response(&JsonRpcResponse {
                jsonrpc: JSONRPC_VERSION.to_string(),
                id: Value::Null,
                result: None,
                error: Some(JsonRpcError {
                    code: -32700,
                    message: "Parse error".to_string(),
                    data: None,
                }),
            });
        }
    };
    let response_id = raw_request
        .as_object()
        .and_then(|object| object.get("id"))
        .cloned()
        .unwrap_or(Value::Null);
    let request: JsonRpcRequest = match serde_json::from_value(raw_request) {
        Ok(request) => request,
        Err(_) => {
            return serialize_response(&JsonRpcResponse {
                jsonrpc: JSONRPC_VERSION.to_string(),
                id: response_id,
                result: None,
                error: Some(JsonRpcError {
                    code: -32600,
                    message: "Invalid Request".to_string(),
                    data: None,
                }),
            });
        }
    };
    let is_notification = request.id.is_none();
    let response_id = request.id.clone().unwrap_or(Value::Null);

    if request.jsonrpc != "2.0" {
        let response = JsonRpcResponse {
            jsonrpc: JSONRPC_VERSION.to_string(),
            id: response_id,
            result: None,
            error: Some(JsonRpcError {
                code: -32600,
                message: "Invalid Request".to_string(),
                data: None,
            }),
        };
        return if is_notification {
            String::new()
        } else {
            serialize_response(&response)
        };
    }

    if let Err(message) =
        crate::member_comms_id::validate_public_rpc_member_aliases(&request.params)
    {
        let response = JsonRpcResponse {
            jsonrpc: JSONRPC_VERSION.to_string(),
            id: response_id,
            result: None,
            error: Some(JsonRpcError {
                code: -32602,
                message: format!("Invalid params: {message}"),
                data: None,
            }),
        };
        return if is_notification {
            String::new()
        } else {
            serialize_response(&response)
        };
    }

    // The mob the request names: read once, after the member alias check
    // above, and taken off the params before the method's own parse reads
    // them (`mob_addressing`). On a method whose own parameter the id is, a
    // request by position names its mob as one by name does.
    let mut request = request;
    let taken = mob_addressing::take_named_mob_on_stdio(&request.method, &mut request.params);
    let named_mob = match taken {
        Ok(named_mob) => named_mob,
        Err(error) => {
            let response = JsonRpcResponse {
                jsonrpc: JSONRPC_VERSION.to_string(),
                id: response_id,
                result: None,
                error: Some(error),
            };
            return if is_notification {
                String::new()
            } else {
                serialize_response(&response)
            };
        }
    };

    // An id this host does not serve is refused here, on every addressed
    // method and before anything else judges the request. The question
    // loads nothing.
    let served_mob = match runtime.served_mob_id(named_mob.named()).await {
        Ok(served_mob) => served_mob,
        Err(error) => {
            let response = JsonRpcResponse {
                jsonrpc: JSONRPC_VERSION.to_string(),
                id: response_id,
                result: None,
                error: Some(mob_addressing::mob_resolve_refusal(&error)),
            };
            return if is_notification {
                String::new()
            } else {
                serialize_response(&response)
            };
        }
    };

    // The launch mob: the mob this host serves for a request that names
    // none. The question loads nothing.
    let launch_mob = match runtime.served_mob_id(None).await {
        Ok(launch_mob) => launch_mob,
        Err(error) => {
            let response = JsonRpcResponse {
                jsonrpc: JSONRPC_VERSION.to_string(),
                id: response_id,
                result: None,
                error: Some(mob_addressing::mob_resolve_refusal(&error)),
            };
            return if is_notification {
                String::new()
            } else {
                serialize_response(&response)
            };
        }
    };
    let for_the_launch_mob = served_mob == launch_mob;
    // How a record of the host's services names the mob this request is
    // for: nothing for the launch mob, the mob's id for any other. An arm
    // whose service is keyed by the mob reads this and does not resolve
    // the mob: the id was judged above, and that judgement loads nothing.
    let stored_mob = (!for_the_launch_mob).then(|| served_mob.clone());

    // The refusal of a `member_mob_id` that names a mob no member of the
    // mob the request is served for made: the typed refusal of a mob id,
    // with the mob the field named and the launch mob, and a sentence that
    // names the field (the named mob can be the launch mob itself, on the
    // door of another mob this host serves).
    let member_mob_not_served = |member_mob: &str| {
        let mut error = mob_addressing::foreign_mob_target(member_mob, launch_mob.as_str());
        error.message = format!(
            "member_mob_id names mob '{member_mob}', which no member of the mob this request \
             is served for made"
        );
        error
    };

    // The refusal of a request for another mob this host serves that the
    // dispatch does not serve for that mob. It is the typed refusal of a
    // mob id with both ids, and it says that the host has the mob: `hosted`
    // is in its data. A caller tells it from the refusal of an id the host
    // does not have by that member, never by its text.
    let hosted_mob_refusal = |message: String, without_an_identity_context: bool| {
        let mut error =
            mob_addressing::foreign_mob_target(served_mob.as_str(), launch_mob.as_str());
        error.message = message;
        if let Some(data) = error.data.as_mut().and_then(Value::as_object_mut) {
            data.insert("hosted".to_string(), Value::Bool(true));
            if without_an_identity_context {
                data.insert("identity_context".to_string(), Value::Bool(false));
            }
        }
        error
    };
    // What serves the launch mob alone: the text names what is not served
    // for that mob.
    let serves_the_launch_mob_only = |what: &str| {
        hosted_mob_refusal(
            format!(
                "mob '{}' is hosted on this gateway, but {what} serves the launch mob '{}' only",
                served_mob.as_str(),
                launch_mob.as_str()
            ),
            false,
        )
    };
    // A method that works with an identity context, asked for a mob whose
    // entry holds none on a host whose launch composed one. Its data says
    // so (`identity_context`), and its code is the one of a refused mob id:
    // not the code of a method the gateway does not have, which a client
    // reads as an older gateway and answers by another method.
    let has_no_identity_context = || {
        hosted_mob_refusal(
            format!(
                "identity-first runtime not configured for mob '{}'",
                served_mob.as_str()
            ),
            true,
        )
    };

    // A method that serves the launch mob alone (one whose arm acts on the
    // launch mob's services without resolving the request's mob, and the
    // live family, whose one transport the launch composed for its mob) is
    // refused here for another mob this host serves, before its arm.
    // The family of changes and reads of a mob's long-term agents (the
    // methods of `identity_methods::IDENTITY_FAMILY_METHODS`) is not such
    // a method: each mob has the family of its own agents, and its arm
    // takes the family of the mob the request names.
    // `meta/identity/warm`, `meta/identity/guidance_status`,
    // `meta/identity/launch_preview`, `meta/identity/resolved_tools` and
    // `meta/identity/routing_status` are not of the family and are served
    // for the mob a request names too.
    // A request that names no mob, or the launch mob, never meets this.
    let refused_for_another_mob = if for_the_launch_mob {
        None
    } else if mob_addressing::stdio_method_serves_the_launch_mob_only(request.method.as_str()) {
        Some(serves_the_launch_mob_only(request.method.as_str()))
    } else {
        None
    };
    if let Some(error) = refused_for_another_mob {
        let response = JsonRpcResponse {
            jsonrpc: JSONRPC_VERSION.to_string(),
            id: response_id,
            result: None,
            error: Some(error),
        };
        return if is_notification {
            String::new()
        } else {
            serialize_response(&response)
        };
    }

    let speaks_for_composition = runtime.speaks_for_composition();
    let state_dir = if speaks_for_composition {
        None
    } else {
        runtime
            .resolved_storage()
            .and_then(|storage| storage.state_dir)
    };
    if let Some(response) = candidate_launch_refusal(
        speaks_for_composition,
        state_dir.as_deref(),
        request.method.as_str(),
        &request.params,
        response_id.clone(),
    ) {
        return if is_notification {
            String::new()
        } else {
            serialize_response(&response)
        };
    }
    if let Some(error) = member_mob_id_not_taken(request.method.as_str(), &request.params) {
        return if is_notification {
            String::new()
        } else {
            serialize_response(&JsonRpcResponse {
                jsonrpc: JSONRPC_VERSION.to_string(),
                id: response_id.clone(),
                result: None,
                error: Some(error),
            })
        };
    }

    if let Some(response) = live_open_execution_identity_preflight(
        request.method.as_str(),
        &request.params,
        response_id.clone(),
        live.is_some_and(crate::live_wiring::LiveRpcHandler::supports_live_execution_identity_v1),
    ) {
        return if is_notification {
            String::new()
        } else {
            serialize_response(&response)
        };
    }
    if let Some(response) = experimental_live_target_preflight(
        request.method.as_str(),
        &request.params,
        response_id.clone(),
    ) {
        return if is_notification {
            String::new()
        } else {
            serialize_response(&response)
        };
    }

    // A mob-scoped arm resolves the request's mob at its top
    // (`request_mob!()`): the resolve is what loads a mob that is known and
    // not loaded. An arm of a host-scoped method never resolves: the id was
    // checked above, and that check loads nothing.
    macro_rules! request_mob {
        () => {
            match runtime.resolve_mob(named_mob.named()).await {
                Ok(mob) => mob,
                Err(error) => {
                    let response = JsonRpcResponse {
                        jsonrpc: JSONRPC_VERSION.to_string(),
                        id: response_id.clone(),
                        result: None,
                        error: Some(mob_addressing::mob_resolve_refusal(&error)),
                    };
                    return if is_notification {
                        String::new()
                    } else {
                        serialize_response(&response)
                    };
                }
            }
        };
    }

    // The identity context of a mob that is not the launch mob: an arm's
    // identity step builds it from that mob's entry, once, and it is kept
    // here for the arm's whole body.
    let served_identity_ctx: Option<IdentityFirstContext>;

    // The identity context an arm works with (`request_identity!()`) is the
    // identity context of the mob the request names. For the launch mob it
    // is the one the launch composed and handed this dispatch, or none on a
    // host that composed none. For any other mob the step resolves the mob
    // and answers the context its own entry holds. A mob whose entry holds
    // none is served like the launch mob of a host that composed none: the
    // arm is handed none and works on the resolved mob. Only where the
    // host composed an identity context and the mob's entry holds none is
    // the request refused: with the typed refusal of a mob id that says the
    // host has the mob and the mob has no identity context. No arm reads
    // the launch's context except through this step or the one below, so
    // no arm hands a handler the launch's identity runtime for another mob.
    macro_rules! request_identity {
        () => {
            if for_the_launch_mob {
                launch_identity_ctx
            } else {
                let mob_of_the_request = request_mob!();
                served_identity_ctx = identity_context_of_a_served_mob(&mob_of_the_request);
                if served_identity_ctx.is_none() && launch_identity_ctx.is_some() {
                    let response = JsonRpcResponse {
                        jsonrpc: JSONRPC_VERSION.to_string(),
                        id: response_id.clone(),
                        result: None,
                        error: Some(has_no_identity_context()),
                    };
                    return if is_notification {
                        String::new()
                    } else {
                        serialize_response(&response)
                    };
                }
                served_identity_ctx.as_ref()
            }
        };
    }

    // The same step for an arm that is never refused for want of an
    // identity context (`request_identity_if_any!()`): the launch's context
    // for the launch mob, and for any other mob the context its own entry
    // holds, or none. `meta/status` and `meta/capabilities` report on the
    // mob they answer for, with or without an identity context. The five
    // arms that wire, unwire and send across mobs hand their handlers the
    // identity runtime of the mob the request names, or none; a handler
    // handed none takes the resolved mob's own, so a request for a mob
    // that is not the launch mob is never asked of the launch's.
    macro_rules! request_identity_if_any {
        () => {
            if for_the_launch_mob {
                launch_identity_ctx
            } else {
                let mob_of_the_request = request_mob!();
                served_identity_ctx = identity_context_of_a_served_mob(&mob_of_the_request);
                served_identity_ctx.as_ref()
            }
        };
    }

    let response = match request.method.as_str() {
        "meta/status" => {
            let mob = request_mob!();
            let identity_ctx = request_identity_if_any!();
            // The last phase the mob's actor published, and, once the actor
            // has stopped, why: a fail-stopped actor keeps its last live
            // phase, so the phase alone reads a stopped mob as running.
            let observation = mob.mob_handle().lifecycle_observation();
            let mob_state = Some(observation.phase);
            let is_running = runtime.module_is_running().await;
            let loaded = runtime.loaded_modules().await;
            let mut result = serde_json::json!({
                "contract_version": META_CONTRACT_VERSION,
                "running": is_running,
                "loaded_modules": loaded,
                "mob_state": format!("{mob_state:?}"),
            });
            if let Some(failure) = &observation.failure {
                result["mob_failure"] = Value::String(failure.to_string());
            }
            if let Some(url) = http_base_url {
                result["http_base_url"] = Value::String(url.to_string());
            }
            if let Some(ctx) = identity_ctx {
                result["identity_bootstrap"] =
                    serde_json::to_value(ctx.runtime.identity_bootstrap_status())
                        .unwrap_or(Value::Null);
                // Whether the side effects of the identities' lifecycle steps
                // run: off, with why, when the session bridge cannot read
                // Core's journal; the events a predecessor still owes.
                result["lifecycle_projection"] =
                    serde_json::to_value(ctx.runtime.lifecycle_projection_status())
                        .unwrap_or(Value::Null);
            }
            result["member_restore"] =
                crate::mob_handle_runtime::member_restore_report(&mob.mob_handle());
            if let Some(storage) = mob.resolved_storage() {
                result["storage"] = storage.status_json();
            }
            if let Some(job_health) = runtime.job_health_projection() {
                result["detached_jobs"] = job_health
                    .get("detached_jobs")
                    .cloned()
                    .unwrap_or(Value::Null);
            }
            if let Some(announcements) = runtime.mob_announcements() {
                result["mob_announcements"] =
                    crate::mob_announcements::rpc::status_projection(&announcements).await;
            }
            // Members created under one of the console's runtime-plane
            // identities before every creation path refused them.
            if let Some(reserved) =
                crate::member_comms_id::reserved_identity_members_status(&mob.mob_handle()).await
            {
                result["reserved_identity_members"] = reserved;
            }
            // Members Core holds broken (it could not restore them): a
            // readiness probe's cue, as `/healthz` reports them. The
            // gateway's init result carries the same entries for the moment
            // it became ready.
            let broken_members =
                crate::mob_handle_runtime::broken_member_facts_of(&mob.mob_handle()).await;
            if !broken_members.is_empty() {
                result["broken_members"] =
                    crate::unified_runtime::http::broken_members_json(&broken_members);
            }
            // Members whose last wake ended for a cause that clears on its
            // own and that have not become live, broken or retired since:
            // not broken, serving nothing yet. Core wakes such a member
            // again itself where it owes the member its start; its next
            // caller wakes it otherwise. Each with MobMachine's kind of
            // that end. Present only when there is one; a list Core refused
            // is said to be unknown, never read as empty.
            crate::unified_runtime::http::write_retrying_members(
                &mut result,
                &crate::mob_handle_runtime::retrying_members_of(&mob.mob_handle()),
            );
            // The agents whose stored record this build cannot read: Core
            // holds each name reserved and nothing acts on it. Present only
            // when there is one; a list Core refused is said to be unknown,
            // never read as empty.
            match crate::mob_handle_runtime::unreadable_identities_of(&mob.mob_handle()).await {
                Ok(unreadable) if unreadable.is_empty() => {}
                Ok(unreadable) => {
                    result["unreadable_identities"] =
                        crate::unified_runtime::http::unreadable_identities_json(&unreadable);
                }
                Err(error) => {
                    result["unreadable_identities_error"] = Value::String(error.to_string());
                }
            }
            // The trust the gateway's start found missing, as its init
            // result carried it: present only when the start had an entry
            // to report, and absent on a runtime no gateway start reported
            // for.
            if let Some(missing_trust) = runtime.start_missing_trust() {
                missing_trust.write_into(&mut result);
            }
            // Persisted child mobs whose stores did not restore: hosted
            // here, kept quarantined, not running. A restore that failed as
            // a whole is named instead of an empty list.
            match runtime.quarantined_mobs().await {
                Ok(quarantined) if quarantined.is_empty() => {}
                Ok(quarantined) => {
                    result["quarantined_mobs"] =
                        crate::mob_handle_runtime::quarantined_mobs_json(&quarantined);
                }
                Err(error) => {
                    result["quarantined_mobs_error"] = Value::String(error.to_string());
                }
            }
            // Principals the Console accepted a token without `exp` for:
            // the principal and the flag, never a token.
            if let Some(non_expiring) =
                non_expiring_console_principals_status(runtime.console_session_fences())
            {
                result["non_expiring_console_principals"] = non_expiring;
            }
            JsonRpcResponse {
                jsonrpc: JSONRPC_VERSION.to_string(),
                id: response_id,
                result: Some(result),
                error: None,
            }
        }
        CONSOLE_REVOKE_SESSIONS_METHOD => {
            use crate::auth::session_fence::ConsoleSessionFencesError;
            let refusal = |code: i64, message: String| JsonRpcResponse {
                jsonrpc: JSONRPC_VERSION.to_string(),
                id: response_id.clone(),
                result: None,
                error: Some(JsonRpcError {
                    code,
                    message,
                    data: None,
                }),
            };
            match request.params.get("principal").and_then(Value::as_str) {
                None => refusal(
                    -32602,
                    "Invalid params: principal must be a string".to_string(),
                ),
                Some(principal) => match runtime
                    .console_session_fences()
                    .revoke_sessions(principal, std::time::SystemTime::now())
                {
                    Ok(fence) => JsonRpcResponse {
                        jsonrpc: JSONRPC_VERSION.to_string(),
                        id: response_id.clone(),
                        result: Some(console_session_fence_json(&fence)),
                        error: None,
                    },
                    Err(ConsoleSessionFencesError::InvalidPrincipal) => refusal(
                        -32602,
                        "Invalid params: principal must not be empty".to_string(),
                    ),
                    Err(error @ ConsoleSessionFencesError::NotDurable) => {
                        refusal(CAPABILITY_UNAVAILABLE_CODE, error.to_string())
                    }
                    // The revocation took effect; only its durability is not
                    // confirmed, which the message says.
                    Err(error @ ConsoleSessionFencesError::DurabilityUnconfirmed { .. }) => {
                        refusal(-32603, error.to_string())
                    }
                    Err(error) => refusal(
                        -32603,
                        format!("console session revocation failed: {error}"),
                    ),
                },
            }
        }
        "meta/capabilities" => {
            let mob = request_mob!();
            let identity_ctx = request_identity_if_any!();
            let loaded = runtime.loaded_modules().await;
            let mut methods = vec![
                "meta/init",
                "meta/status",
                "meta/capabilities",
                "meta/reconcile",
                "meta/spawn_member",
                "meta/routing/resolve",
                "meta/routing/routes/list",
                "meta/routing/routes/add",
                "meta/routing/routes/delete",
                "meta/delivery/send",
                "meta/delivery/history",
                "meta/events/subscribe",
                "meta/query_events",
                "meta/memory/stores",
                "meta/memory/index",
                "meta/memory/query",
                "meta/session_store/bigquery",
                "meta/gating/evaluate",
                "meta/gating/pending",
                "meta/gating/questions",
                "meta/gating/decide",
                "meta/gating/withdraw",
                "meta/gating/audit",
                "meta/call_tool",
                "meta/models/catalog",
                schedule_methods::SCHEDULE_TOOLS_METHOD,
                "meta/blob/get",
                "meta/send_message",
                "meta/find_members",
                "meta/ensure_member",
                "meta/list_members",
                "meta/get_member",
                "meta/member_health",
                "meta/retire_member",
                "meta/release_member",
                "meta/respawn_member",
                "meta/reload_member",
                "meta/reconcile_edges",
                "meta/rediscover",
                "meta/mob_events/query",
                "meta/mob_events/subscribe",
                // Always available: local-only member introspection
                "meta/cross_mob/peer_info",
                "meta/cross_mob/wire_local",
                "meta/cross_mob/unwire_local",
                "meta/peer_pubkey",
                "meta/member_status",
                "meta/identity/guidance_status",
                "meta/identity/resolved_tools",
                "meta/identity/routing_status",
                "meta/force_cancel_member",
                "meta/stop_member_run",
                "meta/spawn_helper",
                "meta/fork_helper",
                "meta/attach_existing_session",
                "meta/cancel_flow",
                "meta/flow_status",
                "meta/list_flows",
                "meta/list_runs",
                "meta/run_flow",
                "meta/collect_completed",
                "meta/wait_ready",
                "meta/mob_labels/set",
                "meta/mob_labels/get",
                "meta/mob_labels/delete",
                "meta/run_labels/set",
                "meta/run_labels/get",
                "meta/run_labels/delete",
                storage_methods::STORAGE_DOCTOR_METHOD,
                CONSOLE_REVOKE_SESSIONS_METHOD,
            ];
            methods.extend_from_slice(MOBPACK_AUTHORING_METHODS);
            // DERIVED from the canonical registry, never listed. #343 listed these
            // literally here and in the dispatch; 0.8.21 then shipped them dead on
            // the console plane. A derived list cannot disagree with the dispatcher
            // about membership.
            //
            // NOT added to `handle_meta_rpc_json`'s list: that surface takes a
            // `MetaRuntimeHandle` (the module runtime) and has no `MobHandle`, so
            // it cannot SERVE these. Advertising what a surface cannot serve is the
            // same defect as serving what it does not advertise.
            methods.extend_from_slice(mob_methods::MEMBER_DECLARATION_METHODS);
            // A mob's member hosts, derived from the family's registry: the
            // stdio dispatch serves them on the handle of the mob a request
            // names, as it serves the declaration family, and no other
            // surface does.
            methods.extend_from_slice(mob_host_methods::MOB_HOST_METHODS);
            // The scoped tool grant family, derived from its registry: a grant
            // names an identity the identity runtime serves, so the family is
            // served and advertised with it.
            if identity_ctx.is_some() || mob.identity_runtime_ref().is_some() {
                methods.extend_from_slice(tool_grant_methods::TOOL_GRANT_METHODS);
            }
            // The family of changes and reads of the mob's long-term agents,
            // derived from its registry: served and advertised by every
            // launch that has an identity runtime, which attached it.
            if identity_ctx
                .map(|ctx| ctx.runtime.runtime())
                .or_else(|| mob.identity_runtime_ref())
                .is_some_and(|identity_runtime| identity_runtime.identity_family().is_some())
            {
                methods.extend_from_slice(identity_methods::IDENTITY_FAMILY_METHODS);
            }
            // The stdio gateway's realm MCP administration, derived from its
            // registry: advertised by the runtime the stdio gateway composed
            // it on, and by no other.
            if runtime.realm_mcp_administration().is_some() {
                methods.extend_from_slice(realm_mcp_methods::REALM_MCP_METHODS);
            }
            // Workgraph methods are advertised only when the service is
            // configured (`runtime_options.workgraph = false` or a failed
            // store open leave them off).
            let workgraph_configured = mob.workgraph_service().is_some();
            if workgraph_configured {
                methods.extend_from_slice(workgraph_methods::WORKGRAPH_READ_METHODS);
                methods.extend_from_slice(workgraph_methods::WORKGRAPH_MUTATE_METHODS);
                // The host's declarations for the responsibility register,
                // which is kept in the same WorkGraph, on this door alone.
                methods.extend_from_slice(work_register_methods::WORK_REGISTER_HOST_READ_METHODS);
                methods.extend_from_slice(work_register_methods::WORK_REGISTER_HOST_MUTATE_METHODS);
                // The work order doors act through the same service; the
                // host's exchange declaration is applied and read beside
                // them, on this door.
                methods.extend_from_slice(work_order_methods::WORK_ORDER_READ_METHODS);
                methods.extend_from_slice(work_order_methods::WORK_ORDER_MUTATE_METHODS);
                methods.extend_from_slice(&[
                    work_order_exchange_methods::EXCHANGES_GET_METHOD,
                    work_order_exchange_methods::EXCHANGES_APPLY_METHOD,
                ]);
            }
            // Mob announcement methods are advertised only when the host
            // enabled them.
            if runtime.mob_announcements().is_some() {
                methods.extend_from_slice(crate::mob_announcements::rpc::ANNOUNCEMENT_METHODS);
            }
            // Live methods are advertised only when the gateway attached a
            // live transport (`runtime_options.live`, persistent mode).
            if live.is_some() {
                methods.extend_from_slice(&[
                    "meta/live/open",
                    "meta/live/status",
                    "meta/live/close",
                    "meta/live/refresh",
                    "meta/live/send_input",
                    "meta/live/commit_input",
                    "meta/live/interrupt",
                ]);
                if live.is_some_and(
                    crate::live_wiring::LiveRpcHandler::supports_live_execution_identity_v1,
                ) {
                    #[cfg(feature = "openai-live")]
                    methods.extend_from_slice(&[
                        "meta/live/replacement_required",
                        "meta/live/playback_owner/register",
                        "meta/live/playback_owner/revoke",
                        "meta/live/truncate",
                        "meta/live/playback_complete",
                        meerkat_live::LIVE_WEBRTC_ANSWER_METHOD,
                    ]);
                }
            }
            if identity_ctx.is_some() {
                methods.extend_from_slice(&[
                    "meta/send",
                    "meta/send_status",
                    "meta/input_facts",
                    "meta/registered_spec",
                    "meta/interact",
                    "meta/dispatch",
                    "meta/recover_delivery",
                    "meta/subscribe",
                    "meta/status_identity",
                    "meta/respawn",
                    "meta/retire",
                    "meta/reset",
                    "meta/delete_identity",
                    "meta/inspect_identity",
                    "meta/completion_cursor",
                    "meta/wait_for_completion",
                    "meta/turn_result",
                    "meta/wait_for_turn",
                    "meta/compact_member",
                    "meta/bound_member_transcript",
                    "meta/prune_member_system_rows",
                    "meta/member_activate_instruction",
                    "meta/member_instruction_activations",
                    "meta/set_instruction",
                    "meta/revoke_instruction",
                    "meta/instruction_status",
                    "meta/reconcile_identity",
                    "meta/status_identity_bootstrap",
                    "meta/wait_identity_bootstrap",
                    "meta/identity/warm",
                    "meta/identity/launch_preview",
                ]);
            }
            if identity_ctx
                .and_then(|ctx| ctx.agent_memory_provider.as_ref())
                .is_some()
            {
                methods.push("meta/agent_memory/recall");
                if identity_ctx
                    .and_then(|ctx| ctx.agent_memory_provider.as_ref())
                    .is_some_and(|provider| provider.supports_remember())
                {
                    methods.push("meta/agent_memory/remember");
                }
                if identity_ctx
                    .and_then(|ctx| ctx.agent_memory_provider.as_ref())
                    .is_some_and(|provider| provider.supports_forget())
                {
                    methods.push("meta/agent_memory/forget");
                }
                // A record of a shared scope is retired through the
                // provider's authored forget.
                if identity_ctx
                    .and_then(|ctx| ctx.agent_memory_provider.as_ref())
                    .is_some_and(|provider| provider.supports_authored_writes())
                {
                    methods.push(memory_scope_methods::FORGET_IN_SCOPE_METHOD);
                }
                if identity_ctx
                    .and_then(|ctx| ctx.agent_memory_provider.as_ref())
                    .is_some_and(|provider| provider.supports_supersede())
                {
                    methods.push("meta/agent_memory/update");
                }
                if identity_ctx
                    .and_then(|ctx| ctx.agent_memory_provider.as_ref())
                    .is_some_and(|provider| provider.supports_manifest())
                {
                    methods.push("meta/agent_memory/manifest");
                }
                if identity_ctx
                    .and_then(|ctx| ctx.agent_memory_provider.as_ref())
                    .is_some_and(|provider| provider.supports_purge())
                {
                    methods.push(purge_methods::PURGE_METHOD);
                }
            }
            // Cross-mob directory always advertised when configured
            if runtime.has_contact_directory() {
                methods.push("meta/cross_mob/directory");
            }
            // High-level wire/unwire/send are reachable through two shapes:
            // same-process peers (registered handles + inproc contacts) and
            // cross-process peers (TCP/UDS contact entries served by the
            // remote gateway's control listener).
            if (runtime.has_peer_mob_handles().await && runtime.has_inproc_contacts())
                || runtime.has_remote_contacts()
            {
                methods.extend_from_slice(&[
                    "meta/cross_mob/wire",
                    "meta/cross_mob/unwire",
                    "meta/cross_mob/send",
                ]);
            }
            let job_health = runtime.job_health_projection();
            if job_health.is_some() {
                methods.extend_from_slice(&[
                    "jobs/get",
                    "jobs/list",
                    "jobs/cancel",
                    "jobs/progress",
                    "jobs/result",
                    "jobs/artifacts",
                    "jobs/retry",
                    "jobs/health",
                    "jobs/subscribe",
                    "jobs/unsubscribe",
                ]);
                if job_health
                    .as_ref()
                    .and_then(|projection| projection.get("monitors_available"))
                    .and_then(Value::as_bool)
                    .unwrap_or(false)
                {
                    methods.push("monitors/start");
                }
            }
            let topology = mob.topology_runtime_handle();
            let (topology_methods, topology_capabilities) =
                topology_methods::capability_projection(&topology, None, false);
            methods.extend(topology_methods);
            // The list a mob is answered names what the dispatch serves for
            // it: a method that serves the launch mob alone is refused for
            // any other mob and is not listed for one. The family of a
            // mob's long-term agents is listed above for the mob that has
            // one.
            if !for_the_launch_mob {
                methods.retain(|method| {
                    !mob_addressing::stdio_method_serves_the_launch_mob_only(method)
                });
            }
            // The alerts members raise to a person, read as their question
            // sets are (the process's, whatever mob a request names): named
            // last, after every method an earlier release named.
            methods.push("meta/gating/alerts");
            // The open usage-audit verdicts on an identity's records and the
            // answer that a record is kept: listed wherever the provider
            // keeps such verdicts, with or without a steward (an empty page
            // is a truthful answer), and named after every method an earlier
            // release named.
            if identity_ctx
                .and_then(|ctx| ctx.agent_memory_provider.as_ref())
                .is_some_and(|provider| provider.supports_verdict_review())
            {
                methods.push(verdict_methods::VERDICTS_METHOD);
                methods.push(verdict_methods::KEEP_METHOD);
            }
            // The promotions a steward staged behind a gate, read by the
            // host with their sources: served where the memory provider has
            // the steward's surface, which keeps them. Named after every
            // method an earlier release named.
            if identity_ctx
                .and_then(|ctx| ctx.agent_memory_provider.as_ref())
                .is_some_and(|provider| provider.as_steward_store().is_some())
            {
                methods.push(pending_promotion_methods::PENDING_PROMOTIONS_METHOD);
            }
            // H1/H2 storage durability resolution — same object as
            // `meta/status`; `null` when the spec was composed externally
            // without a declaration.
            let storage = mob
                .resolved_storage()
                .map(|summary| summary.status_json())
                .unwrap_or(Value::Null);
            // The live transport is the launch mob's: its feature
            // capabilities are listed for the launch mob alone, as its
            // methods are.
            let mut feature_capabilities = live
                .filter(|_| for_the_launch_mob)
                .map(crate::live_wiring::LiveRpcHandler::feature_capabilities)
                .unwrap_or_default();
            // The module form of `meta/spawn_member` serves the launch mob
            // alone: another mob is offered the member form only.
            let available_spawn_modes: &[&str] = if for_the_launch_mob {
                &["module", "profile"]
            } else {
                &["profile"]
            };
            if runtime.mob_announcements().is_some() {
                for name in crate::mob_announcements::rpc::announcement_feature_capabilities() {
                    match crate::live_contracts::FeatureCapability::new(name) {
                        Ok(capability) => feature_capabilities.push(capability),
                        // The names are non-empty constants: a refusal is a
                        // defect to see, not a capability to drop unseen.
                        Err(error) => tracing::error!(
                            error,
                            name,
                            "mob announcement feature capability refused"
                        ),
                    }
                }
            }
            // `meta/run_flow` accepts `role_targets`. A client checks for this
            // before sending them: a server without it ignores the binding
            // and runs the flow role-wide.
            // It also accepts `idempotency_key`; a server without this
            // capability ignores the key, so a retry admits a second run.
            for name in [
                crate::flow_role_targets::FLOW_ROLE_TARGETS_FEATURE,
                crate::flow_role_targets::FLOW_RUN_IDEMPOTENCY_KEY_FEATURE,
            ] {
                match crate::live_contracts::FeatureCapability::new(name) {
                    Ok(capability) => feature_capabilities.push(capability),
                    Err(error) => {
                        tracing::error!(error, name, "flow run feature capability refused");
                    }
                }
            }
            // A keyed `meta/send` accepts `handling_mode`. A client checks
            // for this before sending a keyed steer: a server without it
            // ignores the mode and commits the content as a queued send.
            if identity_ctx.is_some() {
                match crate::live_contracts::FeatureCapability::new(
                    KEYED_SEND_HANDLING_MODE_FEATURE,
                ) {
                    Ok(capability) => feature_capabilities.push(capability),
                    Err(error) => tracing::error!(
                        error,
                        name = KEYED_SEND_HANDLING_MODE_FEATURE,
                        "keyed send feature capability refused"
                    ),
                }
            }
            // The gateway judges a request's `mob_id`. A client checks for
            // this before it sends one: a gateway without it ignores the id
            // on most methods and refuses it on the methods with strict
            // params.
            match crate::live_contracts::FeatureCapability::new(
                mob_addressing::MOB_ADDRESSING_FEATURE,
            ) {
                Ok(capability) => feature_capabilities.push(capability),
                Err(error) => tracing::error!(
                    error,
                    name = mob_addressing::MOB_ADDRESSING_FEATURE,
                    "mob addressing feature capability refused"
                ),
            }
            // The gateway reads how much a declared event log keeps
            // (`max_events`, `max_bytes`, `unbounded`) and refuses a cursor
            // the log cannot serve. A client that declared a limit checks
            // for this: a gateway without it ignores the keys and keeps
            // every event.
            match crate::live_contracts::FeatureCapability::new(EVENT_LOG_RETENTION_FEATURE) {
                Ok(capability) => feature_capabilities.push(capability),
                Err(error) => tracing::error!(
                    error,
                    name = EVENT_LOG_RETENTION_FEATURE,
                    "event log retention feature capability refused"
                ),
            }
            // The gateway serves work orders for this mob (it has a
            // WorkGraph), and says whether its launch carries the applied
            // exchange declaration. A client checks for the first before it
            // shows work orders. This door's caller is the host, an
            // operator of itself: the door lists it every order of the mob,
            // and names that too.
            if methods.contains(&"meta/workgraph/orders/list") {
                let mut names = vec![
                    work_order_methods::WORK_ORDERS_FEATURE,
                    work_order_methods::WORK_ORDERS_ALL_FEATURE,
                ];
                if work_order_exchange_methods::launch_declaration_stands(runtime.work_order_host())
                    .await
                {
                    names.push(work_order_exchange_methods::WORK_ORDER_LAUNCH_DECLARATION_FEATURE);
                }
                for name in names {
                    match crate::live_contracts::FeatureCapability::new(name) {
                        Ok(capability) => feature_capabilities.push(capability),
                        Err(error) => {
                            tracing::error!(error, name, "work order feature capability refused");
                        }
                    }
                }
            }
            // The gateway serves the methods over the mobs of its host
            // (`meta/mobs/*`): it lists them, and names the feature a
            // client checks for before it calls one.
            if mob_hosting::host_serves_mob_hosting(
                mob.mob_runtime(),
                runtime.mob_resolver().resolves_host_mobs(),
            ) {
                methods.extend_from_slice(mob_hosting::MOB_HOSTING_METHODS);
                // The family, and that it has `meta/mobs/standing`: a
                // client checks for the second before it asks a mob's
                // standing, as a gateway that serves the family without it
                // does not know the method.
                for name in [
                    mob_hosting::HOSTED_MOBS_FEATURE,
                    mob_hosting::MOB_STANDING_FEATURE,
                ] {
                    match crate::live_contracts::FeatureCapability::new(name) {
                        Ok(capability) => feature_capabilities.push(capability),
                        Err(error) => {
                            tracing::error!(error, name, "hosted mobs feature capability refused");
                        }
                    }
                }
            }
            // The Console routers of this runtime mount the Console's MCP
            // door (`POST /console/mcp`). A client checks for this before it
            // points an MCP client at the Console's listener: on a gateway
            // without it the path has no route.
            if runtime.serves_console_mcp() {
                let name = crate::http_console::mcp_door::CONSOLE_MCP_FEATURE;
                match crate::live_contracts::FeatureCapability::new(name) {
                    Ok(capability) => feature_capabilities.push(capability),
                    Err(error) => {
                        tracing::error!(error, name, "console MCP feature capability refused");
                    }
                }
            }
            let announcement_capabilities = crate::mob_announcements::rpc::capabilities_projection(
                runtime.mob_announcements().as_ref(),
            )
            .await;
            JsonRpcResponse {
                jsonrpc: JSONRPC_VERSION.to_string(),
                id: response_id,
                result: Some(serde_json::json!({
                    "contract_version": META_CONTRACT_VERSION,
                    // The live atoms in this projection revalidate upstream
                    // Gate0/operator/realm/factory qualification: it carries
                    // no live atom unless the same live registration carries
                    // open authority and its mechanically derived bound-ready
                    // binder beside the sealed WebRTC answer transport. It
                    // also names the non-live features this gateway serves
                    // (mob announcement sources, `flow_role_targets`).
                    "feature_capabilities": feature_capabilities,
                    // Mob announcement sources, as this gateway runs them;
                    // null when announcements are disabled.
                    "mob_announcements": announcement_capabilities,
                    "runtime_type": "unified",
                    "methods": methods,
                    "storage": storage,
                    // Doctrine flag: when true the identity RPC set is live
                    // and member RPCs route durable targets through the
                    // identity authority.
                    "identity_first": identity_ctx.is_some(),
                    // True when a WorkGraph service is configured and the
                    // meta/workgraph/* group is live.
                    "workgraph": workgraph_configured,
                    // Bootstrap migration of member-bound attention bindings
                    // into their mob realm (null without a WorkGraph service).
                    "workgraph_realm_migration": mob.workgraph_realm_migration()
                        .map(|report| serde_json::to_value(report.as_ref()).unwrap_or(Value::Null))
                        .unwrap_or(Value::Null),
                    // How this mob's start left the attention ledger of its
                    // WorkGraph store, tagged by `outcome`: set once at the
                    // start (null without a WorkGraph service, and for a
                    // launch that ran no start steps).
                    "workgraph_attention_ledger_start": mob.workgraph_attention_ledger_start()
                        .map(|start| serde_json::to_value(start).unwrap_or(Value::Null))
                        .unwrap_or(Value::Null),
                    "detached_jobs": job_health
                        .as_ref()
                        .and_then(|projection| projection.get("detached_jobs"))
                        .cloned()
                        .unwrap_or(Value::Null),
                    "loaded_modules": loaded,
                    "runtime_capabilities": {
                        "can_spawn_members": true,
                        "can_send_messages": true,
                        "can_wire_members": true,
                        "can_retire_members": true,
                        "available_spawn_modes": available_spawn_modes,
                    },
                    "authoring_capabilities": mobpack_authoring_capabilities(),
                    "topology_control": topology_capabilities,
                })),
                error: None,
            }
        }
        topology_methods::TOPOLOGY_QUERY_METHOD => {
            let mob = request_mob!();
            let topology = mob.topology_runtime_handle();
            topology_methods::handle_query(&topology, response_id, None, false).await
        }
        topology_methods::TOPOLOGY_PLAN_METHOD => {
            let mob = request_mob!();
            let topology = mob.topology_runtime_handle();
            topology_methods::handle_plan(&topology, response_id, &request.params, None).await
        }
        topology_methods::TOPOLOGY_APPLY_METHOD => {
            let mob = request_mob!();
            let topology = mob.topology_runtime_handle();
            topology_methods::handle_apply(
                &topology,
                response_id,
                &request.params,
                None,
                Some("local-host"),
                &crate::topology_control::TopologyApplyScope::LocalHost,
            )
            .await
        }
        topology_methods::TOPOLOGY_OPERATION_METHOD => {
            let mob = request_mob!();
            let topology = mob.topology_runtime_handle();
            topology_methods::handle_operation(&topology, response_id, &request.params, None).await
        }
        topology_methods::TOPOLOGY_AUDIT_METHOD => {
            let mob = request_mob!();
            let topology = mob.topology_runtime_handle();
            topology_methods::handle_audit(&topology, response_id, &request.params, None).await
        }
        "meta/reconcile" => {
            let modules = match params::required_string_array(&request.params, "modules") {
                Ok(m) => m,
                Err(reason) => {
                    return serialize_response(&JsonRpcResponse {
                        jsonrpc: JSONRPC_VERSION.to_string(),
                        id: response_id,
                        result: None,
                        error: Some(JsonRpcError {
                            code: -32602,
                            message: format!("Invalid params: {reason}"),
                            data: None,
                        }),
                    });
                }
            };

            match runtime.reconcile_modules(modules.clone(), timeout).await {
                Ok(added) => JsonRpcResponse {
                    jsonrpc: JSONRPC_VERSION.to_string(),
                    id: response_id,
                    result: Some(serde_json::json!({
                        "accepted": true,
                        "reconciled_modules": modules,
                        "added": added
                    })),
                    error: None,
                },
                Err(err) => JsonRpcResponse {
                    jsonrpc: JSONRPC_VERSION.to_string(),
                    id: response_id,
                    result: None,
                    error: Some(JsonRpcError {
                        code: -32602,
                        message: format!("Invalid params: {err:?}"),
                        data: None,
                    }),
                },
            }
        }
        "meta/spawn_member" => {
            // Support both legacy module_id pattern and mob profile+meerkat_id pattern
            let module_id = request.params.get("module_id").and_then(Value::as_str);
            // The host has one module runtime, the launch mob's: a module
            // spawn that names another mob is refused. It is judged here,
            // before the mob is resolved and before its identity context is
            // asked for: neither is the module runtime's.
            if module_id.is_some() && !for_the_launch_mob {
                let response = JsonRpcResponse {
                    jsonrpc: JSONRPC_VERSION.to_string(),
                    id: response_id,
                    result: None,
                    error: Some(serves_the_launch_mob_only(
                        "a module spawn (meta/spawn_member with module_id)",
                    )),
                };
                return if is_notification {
                    String::new()
                } else {
                    serialize_response(&response)
                };
            }
            let mob = request_mob!();
            let identity_ctx = request_identity!();
            let profile = request.params.get("profile").and_then(Value::as_str);
            let meerkat_id = request.params.get("meerkat_id").and_then(Value::as_str);

            if let Some(module_id) = module_id {
                // Legacy module spawn: {"module_id": "routing"}
                if module_id.is_empty() {
                    JsonRpcResponse {
                        jsonrpc: JSONRPC_VERSION.to_string(),
                        id: response_id,
                        result: None,
                        error: Some(JsonRpcError {
                            code: -32602,
                            message: "Invalid params: module_id required".to_string(),
                            data: None,
                        }),
                    }
                } else {
                    match runtime.spawn_member(module_id, timeout).await {
                        Ok(()) => JsonRpcResponse {
                            jsonrpc: JSONRPC_VERSION.to_string(),
                            id: response_id,
                            result: Some(serde_json::json!({
                                "accepted": true,
                                "module_id": module_id
                            })),
                            error: None,
                        },
                        Err(err) => JsonRpcResponse {
                            jsonrpc: JSONRPC_VERSION.to_string(),
                            id: response_id,
                            result: None,
                            error: Some(JsonRpcError {
                                code: -32602,
                                message: format!("Invalid params: {err:?}"),
                                data: None,
                            }),
                        },
                    }
                }
            } else if let (Some(profile), Some(meerkat_id)) = (profile, meerkat_id) {
                // The raw-target check refuses the reserved namespaces, the
                // console's runtime-plane identities among them.
                let target_identity_runtime = identity_ctx
                    .map(|ctx| ctx.runtime.runtime())
                    .or_else(|| mob.identity_runtime_ref());
                let raw_target_validation = crate::member_comms_id::validate_raw_member_target(
                    target_identity_runtime,
                    meerkat_id,
                )
                .await;
                // The member form's one typed option. It is read before
                // anything is reserved or spawned: a value outside its two is
                // refused, and nothing happens.
                let kickoff_notices = spawn_member_kickoff_notices(&request.params);
                if let Err(message) = kickoff_notices.as_ref() {
                    JsonRpcResponse {
                        jsonrpc: JSONRPC_VERSION.to_string(),
                        id: response_id,
                        result: None,
                        error: Some(JsonRpcError {
                            code: -32602,
                            message: format!("Invalid params: {message}"),
                            data: None,
                        }),
                    }
                } else if let Err(message) = raw_target_validation.as_ref() {
                    JsonRpcResponse {
                        jsonrpc: JSONRPC_VERSION.to_string(),
                        id: response_id,
                        result: None,
                        error: Some(JsonRpcError {
                            code: -32602,
                            message: format!("Invalid params: {message}"),
                            data: None,
                        }),
                    }
                } else {
                    // `runtime.spawn` takes the attached identity runtime's
                    // alias lock. Compatibility callers may instead supply an
                    // explicit identity context to a runtime without one; keep
                    // that authority's reservation through the lower-plane
                    // spawn without double-locking attached runtimes.
                    let compatibility_reservation = if mob.identity_runtime_ref().is_none() {
                        crate::member_comms_id::reserve_raw_member_target(
                            target_identity_runtime,
                            meerkat_id,
                        )
                        .await
                        .map(Some)
                    } else {
                        Ok(None)
                    };
                    match compatibility_reservation {
                        Err(message) => JsonRpcResponse {
                            jsonrpc: JSONRPC_VERSION.to_string(),
                            id: response_id,
                            result: None,
                            error: Some(JsonRpcError {
                                code: -32602,
                                message: format!("Invalid params: {message}"),
                                data: None,
                            }),
                        },
                        Ok(compatibility_reservation) => {
                            let member_id = compatibility_reservation
                                .as_ref()
                                .map(|reservation| reservation.alias().to_string())
                                .or_else(|| raw_target_validation.as_ref().ok().cloned())
                                .unwrap_or_else(|| meerkat_id.trim().to_string());
                            // Mob agent spawn: {"profile": "default", "meerkat_id": "agent-1"}
                            let mut spec = meerkat_mob::SpawnMemberSpec::from_wire(
                                profile.to_string(),
                                member_id.clone(),
                                request
                                    .params
                                    .get("initial_message")
                                    .and_then(Value::as_str)
                                    .map(|s| meerkat_core::ContentInput::from(s.to_string())),
                                None,
                                None,
                            );
                            if let Ok(Some(kickoff_notices)) = kickoff_notices {
                                spec = spec.with_kickoff_notices(kickoff_notices);
                            }
                            let spawn_result = Box::pin(mob.spawn(spec)).await;
                            drop(compatibility_reservation);
                            match spawn_result {
                                Ok(_member_ref) => JsonRpcResponse {
                                    jsonrpc: JSONRPC_VERSION.to_string(),
                                    id: response_id,
                                    result: Some(serde_json::json!({
                                        "accepted": true,
                                        "meerkat_id": member_id
                                    })),
                                    error: None,
                                },
                                Err(err) => JsonRpcResponse {
                                    jsonrpc: JSONRPC_VERSION.to_string(),
                                    id: response_id,
                                    result: None,
                                    error: Some(JsonRpcError {
                                        code: -32602,
                                        message: format!("Invalid params: {err}"),
                                        // A member build the launch's member
                                        // auth binding refuses keeps its kind.
                                        data: crate::native_realm::member_build_refusal_data(&err),
                                    }),
                                },
                            }
                        }
                    }
                }
            } else {
                JsonRpcResponse {
                    jsonrpc: JSONRPC_VERSION.to_string(),
                    id: response_id,
                    result: None,
                    error: Some(JsonRpcError {
                        code: -32602,
                        message: "Invalid params: module_id or (profile + meerkat_id) required"
                            .to_string(),
                        data: None,
                    }),
                }
            }
        }
        "meta/routing/resolve" => {
            let resolve_result = match parse_routing_resolve_params(&request.params) {
                Ok(mut resolve_request) => {
                    resolve_request.mob_id = stored_mob.clone();
                    runtime
                        .resolve_routing(resolve_request)
                        .await
                        .map_err(RoutingDeliveryParamsError::Routing)
                }
                Err(e) => Err(e),
            };
            match resolve_result {
                Ok(resolution) => JsonRpcResponse {
                    jsonrpc: JSONRPC_VERSION.to_string(),
                    id: response_id,
                    result: Some(serde_json::to_value(resolution).unwrap_or(Value::Null)),
                    error: None,
                },
                Err(err) => JsonRpcResponse {
                    jsonrpc: JSONRPC_VERSION.to_string(),
                    id: response_id,
                    result: None,
                    error: Some(JsonRpcError {
                        code: -32602,
                        message: format!("Invalid params: {}", err.message()),
                        data: None,
                    }),
                },
            }
        }
        "meta/routing/routes/list" => match parse_routing_routes_list_params(&request.params) {
            Ok(()) => {
                // The routing service holds the routes of every mob of the
                // host: a request is answered the routes of its own mob.
                let routes: Vec<_> = runtime
                    .list_runtime_routes()
                    .await
                    .into_iter()
                    .filter(|route| route.mob_id == stored_mob)
                    .collect();
                JsonRpcResponse {
                    jsonrpc: JSONRPC_VERSION.to_string(),
                    id: response_id,
                    result: Some(serde_json::json!({
                        "routes": routes
                    })),
                    error: None,
                }
            }
            Err(err) => JsonRpcResponse {
                jsonrpc: JSONRPC_VERSION.to_string(),
                id: response_id,
                result: None,
                error: Some(JsonRpcError {
                    code: -32602,
                    message: format!("Invalid params: {}", err.message()),
                    data: None,
                }),
            },
        },
        "meta/routing/routes/add" => {
            let add_result = match parse_routing_route_add_params(&request.params) {
                // The route's mob is stated here, in the form a record
                // names it: the routing service takes it as it is. (The
                // runtime's own `add_runtime_route` is a Rust host's door.)
                Ok(mut route) => {
                    route.mob_id = stored_mob.clone();
                    runtime
                        .module_runtime_handle()
                        .lock()
                        .await
                        .add_runtime_route(route)
                        .map_err(RoutingDeliveryParamsError::RouteMutation)
                }
                Err(e) => Err(e),
            };
            match add_result {
                Ok(route) => JsonRpcResponse {
                    jsonrpc: JSONRPC_VERSION.to_string(),
                    id: response_id,
                    result: Some(serde_json::json!({ "route": route })),
                    error: None,
                },
                Err(err) => JsonRpcResponse {
                    jsonrpc: JSONRPC_VERSION.to_string(),
                    id: response_id,
                    result: None,
                    error: Some(JsonRpcError {
                        code: -32602,
                        message: format!("Invalid params: {}", err.message()),
                        data: None,
                    }),
                },
            }
        }
        "meta/routing/routes/delete" => {
            let delete_result = match parse_routing_route_delete_params(&request.params) {
                // The route of the request's mob under that key: the same
                // key in another mob is another route and stays.
                Ok(route_key) => runtime
                    .module_runtime_handle()
                    .lock()
                    .await
                    .delete_mob_runtime_route(
                        stored_mob.as_ref().map(meerkat_mob::MobId::as_str),
                        &route_key,
                    )
                    .map_err(RoutingDeliveryParamsError::RouteMutation),
                Err(e) => Err(e),
            };
            match delete_result {
                Ok(route) => JsonRpcResponse {
                    jsonrpc: JSONRPC_VERSION.to_string(),
                    id: response_id,
                    result: Some(serde_json::json!({ "deleted": route })),
                    error: None,
                },
                Err(err) => JsonRpcResponse {
                    jsonrpc: JSONRPC_VERSION.to_string(),
                    id: response_id,
                    result: None,
                    error: Some(JsonRpcError {
                        code: -32602,
                        message: format!("Invalid params: {}", err.message()),
                        data: None,
                    }),
                },
            }
        }
        "meta/delivery/send" => {
            let send_result = match parse_delivery_send_params(&request.params) {
                Ok(mut send_request) => {
                    // The delivery is the request's mob's: the host's
                    // delivery service judges the resolution in that mob
                    // and records the delivery for it.
                    send_request.mob_id = stored_mob.clone();
                    runtime
                        .send_delivery(send_request)
                        .await
                        .map_err(RoutingDeliveryParamsError::Delivery)
                }
                Err(e) => Err(e),
            };
            match send_result {
                Ok(record) => JsonRpcResponse {
                    jsonrpc: JSONRPC_VERSION.to_string(),
                    id: response_id,
                    result: Some(serde_json::to_value(record).unwrap_or(Value::Null)),
                    error: None,
                },
                // A resolution made for another mob of the host: a refusal
                // of its own kind that names both mobs. Where the module
                // runtime names no mob it means the launch mob.
                Err(RoutingDeliveryParamsError::Delivery(
                    DeliverySendError::ResolutionOfAnotherMob {
                        resolution_mob_id,
                        request_mob_id,
                    },
                )) => JsonRpcResponse {
                    jsonrpc: JSONRPC_VERSION.to_string(),
                    id: response_id,
                    result: None,
                    error: Some(resolution_of_another_mob_refusal(
                        resolution_mob_id.as_ref().map(meerkat_mob::MobId::as_str),
                        request_mob_id.as_ref().map(meerkat_mob::MobId::as_str),
                        launch_mob.as_str(),
                    )),
                },
                Err(err) => JsonRpcResponse {
                    jsonrpc: JSONRPC_VERSION.to_string(),
                    id: response_id,
                    result: None,
                    error: Some(JsonRpcError {
                        code: -32602,
                        message: format!("Invalid params: {}", err.message()),
                        data: None,
                    }),
                },
            }
        }
        "meta/delivery/history" => match parse_delivery_history_params(&request.params) {
            Ok(mut history_request) => {
                // The deliveries of the request's mob, and of no other.
                history_request.mob_id = stored_mob.clone();
                let history = runtime.delivery_history(history_request).await;
                JsonRpcResponse {
                    jsonrpc: JSONRPC_VERSION.to_string(),
                    id: response_id,
                    result: Some(serde_json::to_value(history).unwrap_or(Value::Null)),
                    error: None,
                }
            }
            Err(err) => JsonRpcResponse {
                jsonrpc: JSONRPC_VERSION.to_string(),
                id: response_id,
                result: None,
                error: Some(JsonRpcError {
                    code: -32602,
                    message: format!("Invalid params: {}", err.message()),
                    data: None,
                }),
            },
        },
        // The subscription selects in the mob the request names: the
        // members of a mob of the host other than the launch mob, or, for a
        // request that names no mob, the launch selection. The mob's
        // incarnation is asked without loading the mob (`event_mob_of`): a
        // mob that is not loaded is answered what the buffer still holds
        // of it and stays not loaded.
        "meta/events/subscribe" => match parse_subscribe_request(&request.params) {
            Ok(subscribe_request) => match runtime
                .subscribe_events_of_mob(
                    subscribe_request,
                    event_mob_of(runtime, stored_mob.as_ref()).await.as_ref(),
                )
                .await
            {
                Ok(subscribe_result) => JsonRpcResponse {
                    jsonrpc: JSONRPC_VERSION.to_string(),
                    id: response_id,
                    result: Some(serde_json::to_value(subscribe_result).unwrap_or(Value::Null)),
                    error: None,
                },
                Err(err) => JsonRpcResponse {
                    jsonrpc: JSONRPC_VERSION.to_string(),
                    id: response_id,
                    result: None,
                    error: Some(JsonRpcError {
                        code: -32602,
                        message: format!("Invalid params: {err}"),
                        data: None,
                    }),
                },
            },
            Err(err) => JsonRpcResponse {
                jsonrpc: JSONRPC_VERSION.to_string(),
                id: response_id,
                result: None,
                error: Some(JsonRpcError {
                    code: -32602,
                    message: format!("Invalid params: {}", err.message()),
                    data: None,
                }),
            },
        },
        "meta/query_events" => {
            let mut query: EventQuery = if request.params.is_null() {
                EventQuery::default()
            } else {
                match serde_json::from_value(request.params.clone()) {
                    Ok(query) => query,
                    Err(err) => {
                        return serde_json::to_string(&JsonRpcResponse {
                            jsonrpc: JSONRPC_VERSION.to_string(),
                            id: response_id,
                            result: None,
                            error: Some(JsonRpcError {
                                code: -32602,
                                message: format!("Invalid params: invalid query params: {err}"),
                                data: None,
                            }),
                        })
                        .unwrap_or_else(|_| r#"{"error":"serialization failed"}"#.to_string());
                    }
                }
            };
            // The query selects in the mob the request names: the rows of a
            // mob of the host other than the launch mob, or, for a request
            // that names no mob, the rows that name none (the launch
            // selection). The store is told the mob, and the answer is
            // selected here as well: a store that does not read the mob
            // cannot widen a query to another mob's rows. A row of an
            // earlier mob of the same id names another incarnation and is
            // not this mob's. The mob's incarnation is asked without
            // loading the mob (`event_mob_of`): a mob that is not loaded is
            // answered its rows and stays not loaded, and a mob whose
            // incarnation no record names yet is answered no row.
            let event_mob = event_mob_of(runtime, stored_mob.as_ref()).await;
            query.mob_id = stored_mob.as_ref().map(ToString::to_string);
            query.mob_incarnation = event_mob.as_ref().and_then(|mob| mob.incarnation);
            // `require_complete` is the request's own key, beside the
            // query's: a request with no cursor that needs its selection
            // from the first row on asks to be refused when the start is
            // gone. A gateway that does not know the key ignores it, and
            // keeps every event, so its answer is complete.
            let require_complete = match request.params.get("require_complete") {
                None | Some(Value::Null) => false,
                Some(Value::Bool(require_complete)) => *require_complete,
                Some(_) => {
                    return serde_json::to_string(&JsonRpcResponse {
                        jsonrpc: JSONRPC_VERSION.to_string(),
                        id: response_id,
                        result: None,
                        error: Some(JsonRpcError {
                            code: -32602,
                            message: "Invalid params: require_complete must be a boolean"
                                .to_string(),
                            data: None,
                        }),
                    })
                    .unwrap_or_else(|_| r#"{"error":"serialization failed"}"#.to_string());
                }
            };
            let options = crate::unified_runtime::EventQueryOptions::new()
                .with_require_complete(require_complete);
            match runtime.event_log_store() {
                Some(store) => match store.query_with_options(query, options).await {
                    Ok(mut events) => {
                        events.retain(|event| {
                            row_is_of_the_selection(
                                event.mob_id.as_ref(),
                                event.mob_incarnation,
                                event_mob.as_ref(),
                            )
                        });
                        JsonRpcResponse {
                            jsonrpc: JSONRPC_VERSION.to_string(),
                            id: response_id,
                            result: Some(serde_json::to_value(events).unwrap_or(Value::Null)),
                            error: None,
                        }
                    }
                    Err(err) => {
                        // A store that cannot serve the request's cursor
                        // says so with a typed refusal: the reader is told
                        // where the log stands, not answered short.
                        let error = match err
                            .downcast_ref::<crate::unified_runtime::EventLogCursorRefusal>()
                        {
                            Some(refusal) => JsonRpcError {
                                code: EVENT_LOG_CURSOR_REFUSED_CODE,
                                message: refusal.to_string(),
                                // `resume_after_seq` is the cursor the next
                                // request is answered with; null: none.
                                data: Some(serde_json::json!({
                                    "kind": refusal.kind().as_str(),
                                    "after_seq": refusal.after_seq(),
                                    "earliest_retained_seq": refusal.earliest_retained_seq(),
                                    "latest_seq": refusal.latest_seq(),
                                    "resume_after_seq": refusal.resume_after_seq(),
                                })),
                            },
                            None => JsonRpcError {
                                code: -32603,
                                message: format!("query_events failed: {err}"),
                                data: None,
                            },
                        };
                        JsonRpcResponse {
                            jsonrpc: JSONRPC_VERSION.to_string(),
                            id: response_id,
                            result: None,
                            error: Some(error),
                        }
                    }
                },
                None => JsonRpcResponse {
                    jsonrpc: JSONRPC_VERSION.to_string(),
                    id: response_id,
                    result: Some(serde_json::json!({
                        "status": "no_event_log_configured",
                        "events": [],
                    })),
                    error: None,
                },
            }
        }
        "meta/memory/stores" => match parse_memory_stores_params(&request.params) {
            Ok(()) => {
                let stores = runtime.memory_stores().await;
                JsonRpcResponse {
                    jsonrpc: JSONRPC_VERSION.to_string(),
                    id: response_id,
                    result: Some(serde_json::json!({
                        "stores": stores,
                    })),
                    error: None,
                }
            }
            Err(err) => JsonRpcResponse {
                jsonrpc: JSONRPC_VERSION.to_string(),
                id: response_id,
                result: None,
                error: Some(JsonRpcError {
                    code: -32602,
                    message: format!("Invalid params: {}", err.message()),
                    data: None,
                }),
            },
        },
        "meta/memory/index" => match parse_memory_index_params(&request.params) {
            Ok(index_request) => match runtime.memory_index(index_request).await {
                Ok(indexed) => JsonRpcResponse {
                    jsonrpc: JSONRPC_VERSION.to_string(),
                    id: response_id,
                    result: Some(serde_json::to_value(indexed).unwrap_or(Value::Null)),
                    error: None,
                },
                Err(MemoryIndexError::BackendPersistFailed(error)) => JsonRpcResponse {
                    jsonrpc: JSONRPC_VERSION.to_string(),
                    id: response_id,
                    result: None,
                    error: Some(JsonRpcError {
                        code: MEMORY_BACKEND_UNAVAILABLE_CODE,
                        message: format!(
                            "Memory backend unavailable: {}",
                            MemoryParamsError::backend_message(&error)
                        ),
                        data: None,
                    }),
                },
                Err(err) => JsonRpcResponse {
                    jsonrpc: JSONRPC_VERSION.to_string(),
                    id: response_id,
                    result: None,
                    error: Some(JsonRpcError {
                        code: -32602,
                        message: format!(
                            "Invalid params: {}",
                            MemoryParamsError::Index(err).message()
                        ),
                        data: None,
                    }),
                },
            },
            Err(err) => JsonRpcResponse {
                jsonrpc: JSONRPC_VERSION.to_string(),
                id: response_id,
                result: None,
                error: Some(JsonRpcError {
                    code: -32602,
                    message: format!("Invalid params: {}", err.message()),
                    data: None,
                }),
            },
        },
        "meta/memory/query" => match parse_memory_query_params(&request.params) {
            Ok(query_request) => {
                let query_result = runtime.memory_query(query_request).await;
                JsonRpcResponse {
                    jsonrpc: JSONRPC_VERSION.to_string(),
                    id: response_id,
                    result: Some(serde_json::to_value(query_result).unwrap_or(Value::Null)),
                    error: None,
                }
            }
            Err(err) => JsonRpcResponse {
                jsonrpc: JSONRPC_VERSION.to_string(),
                id: response_id,
                result: None,
                error: Some(JsonRpcError {
                    code: -32602,
                    message: format!("Invalid params: {}", err.message()),
                    data: None,
                }),
            },
        },
        "meta/agent_memory/remember" => {
            let identity_ctx = request_identity!();
            let identity_runtime = match identity_ctx.map(|ctx| &*ctx.runtime) {
                Some(identity_runtime) => identity_runtime,
                None => {
                    return maybe_error_response(
                        is_notification,
                        response_id,
                        -32601,
                        "agent memory is not configured".to_string(),
                    );
                }
            };
            let params =
                agent_memory_params_for(for_the_launch_mob, identity_runtime, &request.params)
                    .await;
            match parse_agent_memory_remember_params(&params) {
                Ok(remember_request) => match identity_runtime
                    .remember_agent_memory(
                        &remember_request.realm,
                        &remember_request.identity,
                        remember_request.memory,
                    )
                    .await
                {
                    Ok(record) => JsonRpcResponse {
                        jsonrpc: JSONRPC_VERSION.to_string(),
                        id: response_id,
                        result: Some(
                            with_review_by_applied(
                                identity_runtime,
                                &remember_request.realm,
                                &remember_request.identity,
                                &record.memory_id,
                                remember_request.review_by,
                                crate::memory::records::MemoryAuthor::Application,
                                agent_memory_remember_answer(
                                    identity_runtime,
                                    &remember_request.realm,
                                    &record,
                                )
                                .await,
                            )
                            .await,
                        ),
                        error: None,
                    },
                    Err(err) => JsonRpcResponse {
                        jsonrpc: JSONRPC_VERSION.to_string(),
                        id: response_id,
                        result: None,
                        error: Some(agent_memory_rpc_error("write", err)),
                    },
                },
                Err(err) => JsonRpcResponse {
                    jsonrpc: JSONRPC_VERSION.to_string(),
                    id: response_id,
                    result: None,
                    error: Some(JsonRpcError {
                        code: -32602,
                        message: format!("Invalid params: {}", err.message()),
                        data: None,
                    }),
                },
            }
        }
        "meta/agent_memory/forget" => {
            let identity_ctx = request_identity!();
            let identity_runtime = match identity_ctx.map(|ctx| &*ctx.runtime) {
                Some(identity_runtime) => identity_runtime,
                None => {
                    return maybe_error_response(
                        is_notification,
                        response_id,
                        -32601,
                        "agent memory is not configured".to_string(),
                    );
                }
            };
            let params =
                agent_memory_params_for(for_the_launch_mob, identity_runtime, &request.params)
                    .await;
            match parse_agent_memory_forget_params(&params) {
                Ok(forget_request) => {
                    match forget_methods::forget_as_the_host(identity_runtime, &forget_request)
                        .await
                    {
                        Ok(forgotten) => JsonRpcResponse {
                            jsonrpc: JSONRPC_VERSION.to_string(),
                            id: response_id,
                            result: Some(agent_memory_forget_answer(&forgotten)),
                            error: None,
                        },
                        Err(err) => JsonRpcResponse {
                            jsonrpc: JSONRPC_VERSION.to_string(),
                            id: response_id,
                            result: None,
                            error: Some(agent_memory_target_rpc_error("forget", err)),
                        },
                    }
                }
                Err(err) => JsonRpcResponse {
                    jsonrpc: JSONRPC_VERSION.to_string(),
                    id: response_id,
                    result: None,
                    error: Some(JsonRpcError {
                        code: -32602,
                        message: format!("Invalid params: {}", err.message()),
                        data: None,
                    }),
                },
            }
        }
        "meta/agent_memory/forget_in_scope" => {
            let identity_ctx = request_identity!();
            let identity_runtime = match identity_ctx.map(|ctx| &*ctx.runtime) {
                Some(identity_runtime) => identity_runtime,
                None => {
                    return maybe_error_response(
                        is_notification,
                        response_id,
                        -32601,
                        "agent memory is not configured".to_string(),
                    );
                }
            };
            let params =
                agent_memory_params_for(for_the_launch_mob, identity_runtime, &request.params)
                    .await;
            memory_scope_methods::handle_forget_in_scope(identity_runtime, &params, response_id)
                .await
        }
        "meta/agent_memory/recall" => {
            let identity_ctx = request_identity!();
            let identity_runtime = match identity_ctx.map(|ctx| &*ctx.runtime) {
                Some(identity_runtime) => identity_runtime,
                None => {
                    return maybe_error_response(
                        is_notification,
                        response_id,
                        -32601,
                        "agent memory is not configured".to_string(),
                    );
                }
            };
            let params =
                agent_memory_params_for(for_the_launch_mob, identity_runtime, &request.params)
                    .await;
            match parse_agent_memory_recall_params(&params) {
                Ok(recall_request) => {
                    match agent_memory_recall_answer(identity_runtime, recall_request).await {
                        Ok(answer) => JsonRpcResponse {
                            jsonrpc: JSONRPC_VERSION.to_string(),
                            id: response_id,
                            result: Some(answer),
                            error: None,
                        },
                        Err(err) => JsonRpcResponse {
                            jsonrpc: JSONRPC_VERSION.to_string(),
                            id: response_id,
                            result: None,
                            error: Some(agent_memory_rpc_error("recall", err)),
                        },
                    }
                }
                Err(err) => JsonRpcResponse {
                    jsonrpc: JSONRPC_VERSION.to_string(),
                    id: response_id,
                    result: None,
                    error: Some(JsonRpcError {
                        code: -32602,
                        message: format!("Invalid params: {}", err.message()),
                        data: None,
                    }),
                },
            }
        }
        "meta/agent_memory/update" => {
            let identity_ctx = request_identity!();
            let identity_runtime = match identity_ctx.map(|ctx| &*ctx.runtime) {
                Some(identity_runtime) => identity_runtime,
                None => {
                    return maybe_error_response(
                        is_notification,
                        response_id,
                        -32601,
                        "agent memory is not configured".to_string(),
                    );
                }
            };
            let params =
                agent_memory_params_for(for_the_launch_mob, identity_runtime, &request.params)
                    .await;
            match parse_agent_memory_update_params(&params) {
                Ok(update_request) => match identity_runtime
                    .revise_agent_memory_by(
                        &update_request.realm,
                        &update_request.identity,
                        &update_request.target,
                        update_request.memory,
                        crate::memory::records::MemoryAuthor::Application,
                    )
                    .await
                {
                    Ok(revised) => JsonRpcResponse {
                        jsonrpc: JSONRPC_VERSION.to_string(),
                        id: response_id,
                        result: Some(
                            with_review_by_applied(
                                identity_runtime,
                                &update_request.realm,
                                &update_request.identity,
                                &revised.memory_id,
                                update_request.review_by,
                                crate::memory::records::MemoryAuthor::Application,
                                agent_memory_update_answer(&revised),
                            )
                            .await,
                        ),
                        error: None,
                    },
                    Err(err) => JsonRpcResponse {
                        jsonrpc: JSONRPC_VERSION.to_string(),
                        id: response_id,
                        result: None,
                        error: Some(agent_memory_target_rpc_error("update", err)),
                    },
                },
                Err(err) => JsonRpcResponse {
                    jsonrpc: JSONRPC_VERSION.to_string(),
                    id: response_id,
                    result: None,
                    error: Some(JsonRpcError {
                        code: -32602,
                        message: format!("Invalid params: {}", err.message()),
                        data: None,
                    }),
                },
            }
        }
        "meta/agent_memory/purge" => {
            let identity_ctx = request_identity!();
            let identity_runtime = match identity_ctx.map(|ctx| &*ctx.runtime) {
                Some(identity_runtime) => identity_runtime,
                None => {
                    return maybe_error_response(
                        is_notification,
                        response_id,
                        -32601,
                        "agent memory is not configured".to_string(),
                    );
                }
            };
            let params =
                agent_memory_params_for(for_the_launch_mob, identity_runtime, &request.params)
                    .await;
            purge_methods::handle_purge(identity_runtime, &params, response_id).await
        }
        "meta/agent_memory/pending_promotions" => {
            let identity_ctx = request_identity!();
            let identity_runtime = match identity_ctx.map(|ctx| &*ctx.runtime) {
                Some(identity_runtime) => identity_runtime,
                None => {
                    return maybe_error_response(
                        is_notification,
                        response_id,
                        -32601,
                        "agent memory is not configured".to_string(),
                    );
                }
            };
            let params =
                agent_memory_params_for(for_the_launch_mob, identity_runtime, &request.params)
                    .await;
            pending_promotion_methods::handle_pending_promotions(
                runtime,
                identity_runtime,
                &params,
                response_id,
            )
            .await
        }
        "meta/agent_memory/verdicts" => {
            let identity_ctx = request_identity!();
            let identity_runtime = match identity_ctx.map(|ctx| &*ctx.runtime) {
                Some(identity_runtime) => identity_runtime,
                None => {
                    return maybe_error_response(
                        is_notification,
                        response_id,
                        -32601,
                        "agent memory is not configured".to_string(),
                    );
                }
            };
            let params =
                agent_memory_params_for(for_the_launch_mob, identity_runtime, &request.params)
                    .await;
            verdict_methods::handle_verdicts(identity_runtime, &params, response_id).await
        }
        "meta/agent_memory/keep" => {
            let identity_ctx = request_identity!();
            let identity_runtime = match identity_ctx.map(|ctx| &*ctx.runtime) {
                Some(identity_runtime) => identity_runtime,
                None => {
                    return maybe_error_response(
                        is_notification,
                        response_id,
                        -32601,
                        "agent memory is not configured".to_string(),
                    );
                }
            };
            let params =
                agent_memory_params_for(for_the_launch_mob, identity_runtime, &request.params)
                    .await;
            verdict_methods::handle_keep(identity_runtime, &params, response_id).await
        }
        "meta/agent_memory/manifest" => {
            let identity_ctx = request_identity!();
            let identity_runtime = match identity_ctx.map(|ctx| &*ctx.runtime) {
                Some(identity_runtime) => identity_runtime,
                None => {
                    return maybe_error_response(
                        is_notification,
                        response_id,
                        -32601,
                        "agent memory is not configured".to_string(),
                    );
                }
            };
            let params =
                agent_memory_params_for(for_the_launch_mob, identity_runtime, &request.params)
                    .await;
            match parse_agent_memory_manifest_params(&params) {
                Ok(manifest_request) => {
                    match agent_memory_manifest_answer(identity_runtime, manifest_request).await {
                        Ok(answer) => JsonRpcResponse {
                            jsonrpc: JSONRPC_VERSION.to_string(),
                            id: response_id,
                            result: Some(answer),
                            error: None,
                        },
                        Err(err) => JsonRpcResponse {
                            jsonrpc: JSONRPC_VERSION.to_string(),
                            id: response_id,
                            result: None,
                            error: Some(agent_memory_rpc_error("manifest", err)),
                        },
                    }
                }
                Err(err) => JsonRpcResponse {
                    jsonrpc: JSONRPC_VERSION.to_string(),
                    id: response_id,
                    result: None,
                    error: Some(JsonRpcError {
                        code: -32602,
                        message: format!("Invalid params: {}", err.message()),
                        data: None,
                    }),
                },
            }
        }
        "meta/session_store/bigquery" => {
            match parse_bigquery_session_store_params(&request.params)
                .and_then(run_bigquery_session_store_request)
            {
                Ok(result) => JsonRpcResponse {
                    jsonrpc: JSONRPC_VERSION.to_string(),
                    id: response_id,
                    result: Some(result),
                    error: None,
                },
                Err(BigQuerySessionStoreRpcError::Params(message)) => JsonRpcResponse {
                    jsonrpc: JSONRPC_VERSION.to_string(),
                    id: response_id,
                    result: None,
                    error: Some(JsonRpcError {
                        code: -32602,
                        message: format!("Invalid params: {message}"),
                        data: None,
                    }),
                },
                Err(BigQuerySessionStoreRpcError::Store(error)) => JsonRpcResponse {
                    jsonrpc: JSONRPC_VERSION.to_string(),
                    id: response_id,
                    result: None,
                    error: Some(JsonRpcError {
                        code: -32011,
                        message: format!(
                            "BigQuery session store request failed: {}",
                            format_bigquery_store_error(&error)
                        ),
                        data: None,
                    }),
                },
            }
        }
        "meta/gating/evaluate" => match parse_gating_evaluate_params(&request.params) {
            Ok(gating_request) => {
                // The gating owner is the host's: the request names the mob
                // it was made for where that is not the launch mob.
                let gating_result = runtime
                    .evaluate_gating_action_of_mob(gating_request, stored_mob.as_ref())
                    .await;
                JsonRpcResponse {
                    jsonrpc: JSONRPC_VERSION.to_string(),
                    id: response_id,
                    result: Some(serde_json::to_value(gating_result).unwrap_or(Value::Null)),
                    error: None,
                }
            }
            Err(err) => JsonRpcResponse {
                jsonrpc: JSONRPC_VERSION.to_string(),
                id: response_id,
                result: None,
                error: Some(JsonRpcError {
                    code: -32602,
                    message: format!("Invalid params: {}", err.message()),
                    data: None,
                }),
            },
        },
        "meta/gating/pending" => match parse_gating_pending_params(&request.params) {
            Ok(()) => {
                let pending = runtime.list_gating_pending().await;
                JsonRpcResponse {
                    jsonrpc: JSONRPC_VERSION.to_string(),
                    id: response_id,
                    result: Some(serde_json::json!({
                        "pending": pending,
                    })),
                    error: None,
                }
            }
            Err(err) => JsonRpcResponse {
                jsonrpc: JSONRPC_VERSION.to_string(),
                id: response_id,
                result: None,
                error: Some(JsonRpcError {
                    code: -32602,
                    message: format!("Invalid params: {}", err.message()),
                    data: None,
                }),
            },
        },
        // The open question sets the runtime's members asked
        // (`crate::ask_user`): the host reads them all.
        "meta/gating/questions" => question_set_methods::gating_questions_response(
            runtime.ask_user_slot().decisions().as_ref(),
            &request.params,
            response_id,
        ),
        // A pending id that names a question set is answered through the
        // decision owner; any other id, a decision of another kind
        // included, is the gating owner's below.
        "meta/gating/decide"
            if question_set_methods::gating_decide_names_question_set(
                runtime.ask_user_slot(),
                &request.params,
            ) =>
        {
            question_set_methods::gating_decide_question_set(
                runtime.ask_user_slot(),
                &request.params,
                response_id,
            )
        }
        // The open alerts the runtime's members raised
        // (`crate::ask_user::alerts`): the host reads them all.
        "meta/gating/alerts" => alert_methods::gating_alerts_response(
            runtime.ask_user_slot().decisions().as_ref(),
            &request.params,
            response_id,
        ),
        // A pending id that names an alert is acknowledged through the
        // decision owner, on a branch of its own.
        "meta/gating/decide"
            if alert_methods::gating_decide_names_alert(
                runtime.ask_user_slot(),
                &request.params,
            ) =>
        {
            alert_methods::gating_decide_alert(
                runtime.ask_user_slot(),
                &request.params,
                response_id,
            )
        }
        "meta/gating/withdraw" => {
            // The RPC caller is the embedding host: it withdraws requests it
            // minted on an actor's behalf. Console sessions have no route.
            let withdraw_result = match parse_gating_withdraw_params(&request.params) {
                Ok(withdraw_request) => runtime
                    .withdraw_gating_action(withdraw_request)
                    .await
                    .map_err(GatingParamsError::Withdrawal),
                Err(e) => Err(e),
            };
            match withdraw_result {
                Ok(result) => JsonRpcResponse {
                    jsonrpc: JSONRPC_VERSION.to_string(),
                    id: response_id,
                    result: Some(serde_json::to_value(result).unwrap_or(Value::Null)),
                    error: None,
                },
                Err(err) => JsonRpcResponse {
                    jsonrpc: JSONRPC_VERSION.to_string(),
                    id: response_id,
                    result: None,
                    error: Some(gating_withdraw_rpc_error(err)),
                },
            }
        }
        "meta/gating/decide" => {
            let decide_result = match parse_gating_decide_params(&request.params) {
                Ok(decide_request) => runtime
                    .decide_gating_action(decide_request)
                    .await
                    .map_err(GatingParamsError::Decision),
                Err(e) => Err(e),
            };
            match decide_result {
                Ok(result) => JsonRpcResponse {
                    jsonrpc: JSONRPC_VERSION.to_string(),
                    id: response_id,
                    result: Some(serde_json::to_value(result).unwrap_or(Value::Null)),
                    error: None,
                },
                Err(err) => JsonRpcResponse {
                    jsonrpc: JSONRPC_VERSION.to_string(),
                    id: response_id,
                    result: None,
                    error: Some(gating_decide_rpc_error(err)),
                },
            }
        }
        "meta/gating/audit" => match parse_gating_audit_params(&request.params) {
            Ok(params) => {
                let (entries, gap) = match params.after_audit_id.as_deref() {
                    Some(cursor) => {
                        let page = runtime.gating_audit_after(Some(cursor)).await;
                        (
                            page.entries.into_iter().take(params.limit).collect(),
                            page.gap,
                        )
                    }
                    None => (runtime.gating_audit_entries(params.limit).await, false),
                };
                let retention = runtime.gating_retention().await;
                JsonRpcResponse {
                    jsonrpc: JSONRPC_VERSION.to_string(),
                    id: response_id,
                    result: Some(gating_audit_result(
                        entries,
                        gap,
                        params.after_audit_id.as_deref(),
                        retention,
                    )),
                    error: None,
                }
            }
            Err(err) => JsonRpcResponse {
                jsonrpc: JSONRPC_VERSION.to_string(),
                id: response_id,
                result: None,
                error: Some(JsonRpcError {
                    code: -32602,
                    message: format!("Invalid params: {}", err.message()),
                    data: None,
                }),
            },
        },
        "meta/call_tool" => {
            let module_id = request.params.get("module_id").and_then(Value::as_str);
            let tool = request.params.get("tool").and_then(Value::as_str);
            let arguments = request
                .params
                .get("arguments")
                .cloned()
                .unwrap_or(serde_json::json!({}));

            match (module_id, tool) {
                (Some(module_id), Some(tool)) if !module_id.is_empty() && !tool.is_empty() => {
                    let route = runtime
                        .route_module_call(
                            &ModuleRouteRequest {
                                module_id: module_id.to_string(),
                                method: tool.to_string(),
                                params: arguments,
                            },
                            timeout,
                        )
                        .await;
                    match route {
                        Ok(response) => JsonRpcResponse {
                            jsonrpc: JSONRPC_VERSION.to_string(),
                            id: response_id,
                            result: Some(serde_json::json!({
                                "module_id": response.module_id,
                                "tool": response.method,
                                "result": response.payload
                            })),
                            error: None,
                        },
                        Err(ModuleRouteError::UnloadedModule(mid)) => JsonRpcResponse {
                            jsonrpc: JSONRPC_VERSION.to_string(),
                            id: response_id,
                            result: None,
                            error: Some(JsonRpcError {
                                code: -32601,
                                message: format!("Module '{mid}' not loaded"),
                                data: None,
                            }),
                        },
                        Err(err) => JsonRpcResponse {
                            jsonrpc: JSONRPC_VERSION.to_string(),
                            id: response_id,
                            result: None,
                            error: Some(JsonRpcError {
                                code: -32000,
                                message: format!("Tool call failed: {err:?}"),
                                data: None,
                            }),
                        },
                    }
                }
                _ => JsonRpcResponse {
                    jsonrpc: JSONRPC_VERSION.to_string(),
                    id: response_id,
                    result: None,
                    error: Some(JsonRpcError {
                        code: -32602,
                        message: "Invalid params: module_id and tool required".to_string(),
                        data: None,
                    }),
                },
            }
        }
        "meta/models/catalog" => JsonRpcResponse {
            jsonrpc: JSONRPC_VERSION.to_string(),
            id: response_id,
            result: Some(build_models_catalog_result()),
            error: None,
        },
        // Static Meerkat schedule tool definitions, served without a schedule
        // store or host (see `schedule_methods`).
        schedule_methods::SCHEDULE_TOOLS_METHOD => JsonRpcResponse {
            jsonrpc: JSONRPC_VERSION.to_string(),
            id: response_id,
            result: Some(schedule_methods::schedule_tools_result()),
            error: None,
        },
        // Read-only state-directory diagnosis with the live H1/H2 durability
        // census attached. `state_dir` is explicit until the M2 layout
        // authority gives the runtime a reportable state directory.
        storage_methods::STORAGE_DOCTOR_METHOD => {
            match storage_methods::parse_storage_doctor_params(&request.params) {
                Ok(Some(params)) => {
                    // The host's storage summary: a fact of the state
                    // directory, read without resolving a mob.
                    let result =
                        storage_methods::run_storage_doctor(&params, runtime.resolved_storage())
                            .await;
                    JsonRpcResponse {
                        jsonrpc: JSONRPC_VERSION.to_string(),
                        id: response_id,
                        result: Some(result),
                        error: None,
                    }
                }
                Ok(None) => JsonRpcResponse {
                    jsonrpc: JSONRPC_VERSION.to_string(),
                    id: response_id,
                    result: None,
                    error: Some(storage_methods::storage_doctor_state_dir_unavailable_error()),
                },
                Err(reason) => JsonRpcResponse {
                    jsonrpc: JSONRPC_VERSION.to_string(),
                    id: response_id,
                    result: None,
                    error: Some(JsonRpcError {
                        code: -32602,
                        message: format!("Invalid params: {reason}"),
                        data: None,
                    }),
                },
            }
        }
        method if MOBPACK_AUTHORING_METHODS.contains(&method) => {
            // A catalog read answers with the addressed mob's definition, so
            // it resolves that mob. The other authoring methods act on the
            // host alone and resolve nothing.
            let runtime_catalog_state = if mobpack_method_reads_the_runtime_catalog(method) {
                let mob = request_mob!();
                Some(mobpack_runtime_catalog_state(&mob).await)
            } else {
                None
            };
            handle_unified_mobpack_authoring_rpc(
                runtime,
                method,
                &request.params,
                response_id,
                runtime_catalog_state,
            )
        }
        "meta/blob/get" => {
            mob_methods::handle_blob_get(runtime, response_id, &request.params).await
        }
        // ONE arm for the whole member-declaration family, dispatched from the
        // canonical registry. Three separate arms is what let the console plane
        // drift out of sync and ship dead methods in 0.8.21.
        method if mob_methods::is_member_declaration_method(method) => {
            let mob = request_mob!();
            let identity_ctx = request_identity!();
            let handle = mob.mob_handle();
            match mob_methods::handle_member_declaration_rpc(
                // The stdio dispatch answers its host.
                mob_addressing::MobRefusalDoor::Host,
                &handle,
                identity_ctx
                    .map(|ctx| ctx.runtime.runtime())
                    .or_else(|| mob.identity_runtime_ref()),
                mob_methods::DeclarationLaunch {
                    speaks_for_composition: mob.speaks_for_composition(),
                    member_auth_binding: mob.mob_runtime().member_auth_binding(),
                },
                method,
                response_id.clone(),
                &request.params,
            )
            .await
            {
                Some(response) => response,
                // Unreachable while the guard and the dispatcher read the SAME
                // registry. Kept as a loud fallthrough rather than unreachable!()
                // so a future divergence between them surfaces as a method error
                // instead of a panic.
                None => JsonRpcResponse {
                    jsonrpc: JSONRPC_VERSION.to_string(),
                    id: response_id,
                    result: None,
                    error: Some(JsonRpcError {
                        code: -32601,
                        message: format!(
                            "{method} is registered in the member-declaration family but has no dispatcher arm"
                        ),
                        data: None,
                    }),
                },
            }
        }
        // ONE arm for a mob's member hosts, from the family's registry: each
        // method is one call of the handle of the mob the request names.
        // The stdio host is the mob's operator, which runs the mob's other
        // host verbs through that handle; the Console serves none of these.
        method if mob_host_methods::is_mob_host_method(method) => {
            let mob = request_mob!();
            let handle = mob.mob_handle();
            match mob_host_methods::handle_mob_host_rpc(
                &handle,
                method,
                response_id.clone(),
                &request.params,
            )
            .await
            {
                Some(response) => response,
                // Unreachable while the guard and the handler read the same
                // registry; a divergence answers a method error.
                None => JsonRpcResponse {
                    jsonrpc: JSONRPC_VERSION.to_string(),
                    id: response_id,
                    result: None,
                    error: Some(JsonRpcError {
                        code: -32601,
                        message: format!(
                            "{method} is registered in the member host family but has no dispatcher arm"
                        ),
                        data: None,
                    }),
                },
            }
        }
        // ONE arm for the scoped tool grant family, from its registry, served
        // with the identity runtime as the capabilities advertise it. The
        // stdio host is the operator: no caller and no access view.
        method if tool_grant_methods::is_tool_grant_method(method) => {
            let mob = request_mob!();
            let identity_ctx = request_identity!();
            // A runtime without an identity runtime does not serve the
            // family: method not found, as its capabilities say.
            if identity_ctx.is_none() && mob.identity_runtime_ref().is_none() {
                let response = JsonRpcResponse {
                    jsonrpc: JSONRPC_VERSION.to_string(),
                    id: response_id,
                    result: None,
                    error: Some(JsonRpcError {
                        code: -32601,
                        message: "Method not found".to_string(),
                        data: None,
                    }),
                };
                return if is_notification {
                    String::new()
                } else {
                    serialize_response(&response)
                };
            }
            let surface = tool_grant_methods::ToolGrantSurface {
                mob: mob.mob_runtime(),
                identity_runtime: identity_ctx
                    .map(|ctx| ctx.runtime.runtime())
                    .or_else(|| mob.identity_runtime_ref()),
                caller: None,
                access: None,
            };
            match tool_grant_methods::handle_tool_grant_rpc(
                &surface,
                method,
                response_id.clone(),
                &request.params,
            )
            .await
            {
                Some(response) => response,
                None => JsonRpcResponse {
                    jsonrpc: JSONRPC_VERSION.to_string(),
                    id: response_id,
                    result: None,
                    error: Some(JsonRpcError {
                        code: -32601,
                        message: format!(
                            "{method} is registered in the tool grant family but has no dispatcher arm"
                        ),
                        data: None,
                    }),
                },
            }
        }
        // ONE arm for the family of changes and reads of the mob's long-term
        // agents, from its registry, served by a launch that has an
        // identity policy, which attached the family. The stdio host is the
        // operator, on the host surface `rpc`. The family is the one of
        // the mob the request names: its handle and its family are taken
        // from that one resolved mob.
        method if identity_methods::is_identity_family_method(method) => {
            let mob = request_mob!();
            let identity_ctx = request_identity!();
            // A launch without an identity policy attached no family:
            // method not found, as its capabilities say.
            if identity_ctx
                .map(|ctx| ctx.runtime.runtime())
                .or_else(|| mob.identity_runtime_ref())
                .is_none_or(|identity_runtime| identity_runtime.identity_family().is_none())
            {
                let response = JsonRpcResponse {
                    jsonrpc: JSONRPC_VERSION.to_string(),
                    id: response_id,
                    result: None,
                    error: Some(JsonRpcError {
                        code: -32601,
                        message: "Method not found".to_string(),
                        data: None,
                    }),
                };
                return if is_notification {
                    String::new()
                } else {
                    serialize_response(&response)
                };
            }
            let family = identity_ctx
                .map(|ctx| ctx.runtime.runtime())
                .or_else(|| mob.identity_runtime_ref())
                .and_then(|identity_runtime| identity_runtime.identity_family());
            let response = match family.as_ref() {
                Some(family) => {
                    let handle = mob.mob_runtime().handle();
                    let surface = identity_methods::IdentityFamilySurface {
                        mob: &handle,
                        family: family.as_ref(),
                        requester: identity_methods::stdio_requester(),
                        access: None,
                        // The stdio host's change is refused before the
                        // family only on a candidate launch.
                        tools_change_refused: (!speaks_for_composition)
                            .then_some(identity_methods::TOOLS_CHANGE_CANDIDATE_LAUNCH),
                        // The stdio host is the operator: its tool
                        // overrides are the family's to judge.
                        tools: identity_methods::SurfaceTools::Left,
                    };
                    identity_methods::handle_identity_family_rpc(
                        &surface,
                        method,
                        response_id.clone(),
                        &request.params,
                    )
                    .await
                }
                None => None,
            };
            response.unwrap_or_else(|| JsonRpcResponse {
                jsonrpc: JSONRPC_VERSION.to_string(),
                id: response_id,
                result: None,
                error: Some(JsonRpcError {
                    code: -32601,
                    message: format!(
                        "{method} is registered in the identity family but has no dispatcher arm"
                    ),
                    data: None,
                }),
            })
        }
        // ONE arm for the realm MCP administration family, from its registry,
        // served by the runtime the stdio gateway composed it on (its SDK host
        // administers the installation realm), as the capabilities advertise
        // it; every other runtime answers method not found.
        method
            if realm_mcp_methods::is_realm_mcp_method(method)
                && runtime.realm_mcp_administration().is_some() =>
        {
            let response = match runtime.realm_mcp_administration() {
                Some(administration) => {
                    realm_mcp_methods::handle_realm_mcp_rpc(
                        administration,
                        method,
                        response_id.clone(),
                        &request.params,
                    )
                    .await
                }
                None => None,
            };
            response.unwrap_or_else(|| JsonRpcResponse {
                jsonrpc: JSONRPC_VERSION.to_string(),
                id: response_id,
                result: None,
                error: Some(JsonRpcError {
                    code: -32601,
                    message: format!(
                        "{method} is registered in the realm MCP family but has no dispatcher arm"
                    ),
                    data: None,
                }),
            })
        }
        // Host RPCs have no authenticated human file principal. A required
        // attachment on any of these sends must not silently become a
        // caption-only dispatch. Inline image content stays on its own path.
        "meta/send_message"
        | "meta/send"
        | "meta/interact"
        | "meta/dispatch"
        | "meta/cross_mob/send"
            if crate::http_console::misplaced_files(&request.params) =>
        {
            JsonRpcResponse {
                jsonrpc: JSONRPC_VERSION.to_string(),
                id: response_id,
                result: None,
                error: Some(JsonRpcError {
                    code: -32602,
                    message: crate::http_console::FILES_REQUIRE_AUTHENTICATED_SEND.into(),
                    data: Some(serde_json::json!({"code": "unsupported"})),
                }),
            }
        }
        "meta/send_message" => {
            // The method carries no urgent notice: one is refused before
            // anything else, so its content is never sent as ordinary work.
            if let Some(message) = crate::operator_notice::refusal_on_method_without_notice(
                "meta/send_message",
                &request.params,
            ) {
                return maybe_error_response(is_notification, response_id, -32602, message);
            }
            let mob = request_mob!();
            let identity_ctx = request_identity!();
            // Pass the identity runtime so bare durable identities resolve
            // through the identity bridge. Every registered identity takes
            // that same path, whatever its status view, so Meta's admission
            // guards and delivery preparation are not bypassed; raw roster
            // rows preserve mob-plane semantics.
            // A `member_mob_id` that names a mob the launch's members did
            // not make is refused as a mob this gateway does not serve, in
            // the form this dispatch answers its host.
            Box::pin(mob_methods::handle_host_send_message(
                &mob,
                identity_ctx.map(|ctx| ctx.runtime.runtime()),
                response_id,
                &request.params,
                &member_mob_not_served,
            ))
            .await
        }
        "meta/find_members" => {
            let mob = request_mob!();
            let identity_ctx = request_identity!();
            with_read_deadline(
                "meta/find_members",
                "the mob actor roster search and the identity staleness reads",
                response_id.clone(),
                mob_methods::handle_find_members(
                    &mob,
                    identity_ctx.map(|ctx| ctx.runtime.runtime()),
                    response_id,
                    &request.params,
                ),
            )
            .await
        }
        "meta/ensure_member" => {
            let mob = request_mob!();
            let identity_ctx = request_identity!();
            Box::pin(mob_methods::handle_ensure_member(
                &mob,
                identity_ctx.map(|ctx| ctx.runtime.runtime()),
                response_id,
                &request.params,
            ))
            .await
        }
        "meta/list_members" => {
            let mob = request_mob!();
            let identity_ctx = request_identity!();
            with_read_deadline(
                "meta/list_members",
                "the mob actor roster snapshot and the identity staleness reads",
                response_id.clone(),
                mob_methods::handle_list_members(
                    &mob,
                    identity_ctx.map(|ctx| ctx.runtime.runtime()),
                    response_id,
                ),
            )
            .await
        }
        "meta/get_member" => {
            let mob = request_mob!();
            let identity_ctx = request_identity!();
            with_read_deadline(
                "meta/get_member",
                "the mob actor roster read and the identity staleness read",
                response_id.clone(),
                mob_methods::handle_get_member(
                    &mob,
                    identity_ctx.map(|ctx| ctx.runtime.runtime()),
                    response_id,
                    &request.params,
                ),
            )
            .await
        }
        "meta/retire_member" => {
            let mob = request_mob!();
            let identity_ctx = request_identity!();
            mob_methods::handle_retire_member(
                &mob,
                identity_ctx.map(|ctx| ctx.runtime.runtime()),
                response_id,
                &request.params,
            )
            .await
        }
        "meta/release_member" => {
            let mob = request_mob!();
            let identity_ctx = request_identity!();
            Box::pin(mob_methods::handle_release_member(
                &mob,
                identity_ctx.map(|ctx| ctx.runtime.runtime()),
                response_id,
                &request.params,
                &member_mob_not_served,
            ))
            .await
        }
        "meta/respawn_member" => {
            let mob = request_mob!();
            let identity_ctx = request_identity!();
            Box::pin(mob_methods::handle_respawn_member(
                &mob,
                identity_ctx.map(|ctx| ctx.runtime.runtime()),
                response_id,
                &request.params,
            ))
            .await
        }
        "meta/reload_member" => {
            let mob = request_mob!();
            let identity_ctx = request_identity!();
            Box::pin(mob_methods::handle_reload_member(
                &mob,
                identity_ctx.map(|ctx| ctx.runtime.runtime()),
                response_id,
                &request.params,
            ))
            .await
        }
        "meta/member_health" => {
            let mob = request_mob!();
            let identity_ctx = request_identity!();
            mob_methods::handle_member_health(
                &mob,
                identity_ctx.map(|ctx| ctx.runtime.runtime()),
                response_id,
                &request.params,
            )
            .await
        }
        "meta/reconcile_edges" => {
            let mob = request_mob!();
            mob_methods::handle_reconcile_edges(&mob, response_id).await
        }
        "meta/rediscover" => {
            let mob = request_mob!();
            mob_methods::handle_rediscover(&mob, response_id).await
        }
        "meta/mob_events/query" => {
            let mob = request_mob!();
            mob_methods::handle_mob_events_query(&mob, response_id, request.params).await
        }
        "meta/mob_events/subscribe" => {
            let mob = request_mob!();
            mob_methods::handle_mob_events_subscribe(&mob, response_id, request.params).await
        }
        "meta/cross_mob/wire" => {
            let mob = request_mob!();
            let identity_ctx = request_identity_if_any!();
            Box::pin(mob_methods::handle_cross_mob_wire(
                &mob,
                runtime_owner.cloned(),
                identity_ctx.map(|ctx| ctx.runtime.runtime()),
                response_id,
                &request.params,
            ))
            .await
        }
        "meta/cross_mob/unwire" => {
            let mob = request_mob!();
            let identity_ctx = request_identity_if_any!();
            Box::pin(mob_methods::handle_cross_mob_unwire(
                &mob,
                runtime_owner.cloned(),
                identity_ctx.map(|ctx| ctx.runtime.runtime()),
                response_id,
                &request.params,
            ))
            .await
        }
        "meta/cross_mob/send" => {
            // The method carries no urgent notice: one is refused before
            // anything else, so its content is never sent as ordinary work.
            if let Some(message) = crate::operator_notice::refusal_on_method_without_notice(
                "meta/cross_mob/send",
                &request.params,
            ) {
                return maybe_error_response(is_notification, response_id, -32602, message);
            }
            let mob = request_mob!();
            let identity_ctx = request_identity_if_any!();
            mob_methods::handle_cross_mob_send(
                &mob,
                runtime_owner.cloned(),
                identity_ctx.map(|ctx| ctx.runtime.runtime()),
                response_id,
                &request.params,
            )
            .await
        }
        "meta/cross_mob/directory" => {
            mob_methods::handle_cross_mob_directory(runtime, response_id).await
        }
        "meta/cross_mob/peer_info" => {
            let mob = request_mob!();
            mob_methods::handle_cross_mob_peer_info(&mob, response_id, &request.params).await
        }
        "meta/cross_mob/wire_local" => {
            let mob = request_mob!();
            let identity_ctx = request_identity_if_any!();
            mob_methods::handle_cross_mob_wire_local(
                &mob,
                runtime_owner.cloned(),
                identity_ctx.map(|ctx| ctx.runtime.runtime()),
                response_id,
                &request.params,
            )
            .await
        }
        "meta/cross_mob/unwire_local" => {
            let mob = request_mob!();
            let identity_ctx = request_identity_if_any!();
            mob_methods::handle_cross_mob_unwire_local(
                &mob,
                runtime_owner.cloned(),
                identity_ctx.map(|ctx| ctx.runtime.runtime()),
                response_id,
                &request.params,
            )
            .await
        }
        "meta/peer_pubkey" => mob_methods::handle_peer_pubkey(runtime, response_id).await,
        "meta/member_status" => {
            let mob = request_mob!();
            let identity_ctx = request_identity!();
            with_read_deadline(
                "meta/member_status",
                "the mob actor member-status round trip",
                response_id.clone(),
                mob_methods::handle_member_status(
                    &mob,
                    identity_ctx.map(|ctx| ctx.runtime.runtime()),
                    response_id,
                    &request.params,
                ),
            )
            .await
        }
        "meta/identity/resolved_tools" => {
            let mob = request_mob!();
            let identity_ctx = request_identity!();
            with_read_deadline(
                "meta/identity/resolved_tools",
                "the identity status read and the session tool-scope snapshot",
                response_id.clone(),
                mob_methods::handle_identity_resolved_tools(
                    &mob,
                    identity_ctx.map(|ctx| ctx.runtime.runtime()),
                    response_id,
                    &request.params,
                ),
            )
            .await
        }
        // The read of where a member's current session stands with each
        // guidance the product gives it. Same deadline posture: it crosses
        // the identity-runtime status read, then reads the session's
        // committed document, and wakes nothing.
        "meta/identity/guidance_status" => {
            let mob = request_mob!();
            let identity_ctx = request_identity!();
            with_read_deadline(
                "meta/identity/guidance_status",
                "the identity status read and the session's committed guidance state",
                response_id.clone(),
                mob_methods::handle_identity_guidance_status(
                    &mob,
                    identity_ctx.map(|ctx| ctx.runtime.runtime()),
                    response_id,
                    &request.params,
                ),
            )
            .await
        }
        // Same deadline posture as `resolved_tools`: this crosses the
        // identity-runtime status read and then a runtime-machine command,
        // so it can queue behind a member's in-flight turn exactly the way
        // the operator deployment observed for `resolved_tools`.
        "meta/identity/routing_status" => {
            let mob = request_mob!();
            let identity_ctx = request_identity!();
            with_read_deadline(
                "meta/identity/routing_status",
                "the identity status read and the session model-routing status",
                response_id.clone(),
                mob_methods::handle_identity_routing_status(
                    &mob,
                    identity_ctx.map(|ctx| ctx.runtime.runtime()),
                    response_id,
                    &request.params,
                ),
            )
            .await
        }
        // A no-turn warm of one identity: Core materializes its member (the
        // operator's cause, through the member build preparation), no input
        // is delivered and nothing is added to its transcript, and its live
        // tools are written to its tool record. Idempotent for a member that
        // is already live.
        "meta/identity/warm" => {
            let mob = request_mob!();
            let identity_ctx = request_identity!();
            let identity_rt = match identity_ctx {
                Some(ctx) => ctx.runtime.runtime(),
                None => return maybe_identity_not_configured(is_notification, response_id),
            };
            let identity_str = request
                .params
                .get("identity")
                .and_then(|v| v.as_str())
                .unwrap_or("");
            let target =
                match resolve_rpc_identity_control_target(&mob, identity_rt, identity_str).await {
                    Ok(target) => target,
                    Err(error) => {
                        return identity_target_error_response(is_notification, response_id, error);
                    }
                };
            let identity = target.identity.clone();
            if let Some(response) =
                rpc_stale_live_alias_error_response(identity_rt, &target, response_id.clone()).await
            {
                return if is_notification {
                    String::new()
                } else {
                    serialize_response(&response)
                };
            }
            match identity_rt
                .warm_tracked(&identity, mob.mob_runtime().session_service().cloned())
                .await
            {
                Ok(record) => JsonRpcResponse {
                    jsonrpc: JSONRPC_VERSION.to_string(),
                    id: response_id,
                    result: Some(serde_json::json!({
                        "identity": identity.as_str(),
                        "session_id": record.session_id.to_string(),
                        "tools": record.tools,
                        "record_revision": record.record_revision,
                        "published_at_ms": record.published_at_ms,
                    })),
                    error: None,
                },
                Err(e) => identity_error_response(response_id, &e),
            }
        }
        "meta/force_cancel_member" => {
            let mob = request_mob!();
            let identity_ctx = request_identity!();
            mob_methods::handle_force_cancel_member(
                &mob,
                identity_ctx.map(|ctx| ctx.runtime.runtime()),
                response_id,
                &request.params,
            )
            .await
        }
        "meta/stop_member_run" => {
            let mob = request_mob!();
            let identity_ctx = request_identity!();
            mob_methods::handle_stop_member_run(
                &mob,
                identity_ctx.map(|ctx| ctx.runtime.runtime()),
                response_id,
                &request.params,
            )
            .await
        }
        "meta/spawn_helper" => {
            let mob = request_mob!();
            let identity_ctx = request_identity!();
            Box::pin(mob_methods::handle_spawn_helper(
                &mob,
                identity_ctx.map(|ctx| ctx.runtime.runtime()),
                response_id,
                &request.params,
            ))
            .await
        }
        "meta/fork_helper" => {
            let mob = request_mob!();
            let identity_ctx = request_identity!();
            Box::pin(mob_methods::handle_fork_helper(
                &mob,
                identity_ctx.map(|ctx| ctx.runtime.runtime()),
                response_id,
                &request.params,
            ))
            .await
        }
        "meta/attach_existing_session" => {
            let mob = request_mob!();
            let identity_ctx = request_identity!();
            Box::pin(mob_methods::handle_attach_existing_session(
                &mob,
                identity_ctx.map(|ctx| ctx.runtime.runtime()),
                response_id,
                &request.params,
            ))
            .await
        }
        "meta/cancel_flow" => {
            let mob = request_mob!();
            mob_methods::handle_cancel_flow(&mob, response_id, &request.params).await
        }
        "meta/flow_status" => {
            let mob = request_mob!();
            with_read_deadline(
                "meta/flow_status",
                "the mob actor flow-status read",
                response_id.clone(),
                mob_methods::handle_flow_status(&mob, response_id, &request.params),
            )
            .await
        }
        "meta/list_flows" => {
            let mob = request_mob!();
            mob_methods::handle_list_flows(&mob, response_id).await
        }
        "meta/list_runs" => {
            let mob = request_mob!();
            with_read_deadline(
                "meta/list_runs",
                "the mob actor run-ledger read",
                response_id.clone(),
                mob_methods::handle_list_runs(&mob, response_id, &request.params),
            )
            .await
        }
        "meta/run_flow" => {
            let mob = request_mob!();
            let identity_ctx = request_identity!();
            Box::pin(mob_methods::handle_run_flow(
                &mob,
                identity_ctx.map(|ctx| ctx.runtime.runtime()),
                response_id,
                &request.params,
            ))
            .await
        }
        "meta/collect_completed" => {
            let mob = request_mob!();
            mob_methods::handle_collect_completed(&mob, response_id).await
        }
        "meta/wait_ready" => {
            let mob = request_mob!();
            mob_methods::handle_wait_ready(&mob, response_id, &request.params).await
        }
        method
            if matches!(
                method,
                "meta/mob_labels/set"
                    | "meta/mob_labels/get"
                    | "meta/mob_labels/delete"
                    | "meta/run_labels/set"
                    | "meta/run_labels/get"
                    | "meta/run_labels/delete",
            ) =>
        {
            let mob = request_mob!();
            mob_methods::handle_label_method(&mob, method, response_id, &request.params).await
        }
        // ----- identity-first methods -----
        "meta/send" => {
            let mob = request_mob!();
            let identity_ctx = request_identity!();
            let Some(ctx) = identity_ctx else {
                return maybe_identity_not_configured(is_notification, response_id);
            };
            let identity_rt = ctx.runtime.runtime();
            let identity_str = request
                .params
                .get("identity")
                .and_then(|v| v.as_str())
                .unwrap_or("");
            let target =
                match resolve_rpc_identity_control_target(&mob, identity_rt, identity_str).await {
                    Ok(target) => target,
                    Err(error) => {
                        return identity_target_error_response(is_notification, response_id, error);
                    }
                };
            let identity = target.identity.clone();
            if let Some(response) =
                rpc_stale_live_alias_error_response(identity_rt, &target, response_id.clone()).await
            {
                return if is_notification {
                    String::new()
                } else {
                    serialize_response(&response)
                };
            }
            let content_val = request
                .params
                .get("content")
                .cloned()
                .unwrap_or(Value::Null);
            let content = match serde_json::from_value::<meerkat_core::ContentInput>(content_val) {
                Ok(content) => content,
                Err(err) => {
                    return maybe_error_response(
                        is_notification,
                        response_id,
                        -32602,
                        format!("invalid content: {err}"),
                    );
                }
            };
            let expected_alias = crate::member_comms_id::is_reserved_generated_alias(identity_str)
                .then_some(identity_str);
            let expected_spec_digest = match request.params.get("expected_spec_digest") {
                None | Some(Value::Null) => None,
                Some(Value::String(digest)) => Some(digest.as_str()),
                Some(_) => {
                    return maybe_error_response(
                        is_notification,
                        response_id,
                        -32602,
                        "invalid expected_spec_digest: expected a string".to_string(),
                    );
                }
            };
            // `handling_mode` ("queue" or "steer", default "queue") is a keyed
            // send's: it is committed with the content under the key.
            let handling_mode = match mob_methods::parse_handling_mode(&request.params) {
                Ok(handling_mode) => handling_mode,
                Err(message) => {
                    return maybe_error_response(
                        is_notification,
                        response_id,
                        -32602,
                        message.to_string(),
                    );
                }
            };
            // `notice` ("urgent") makes a keyed send the operator's urgent
            // notice: committed with the content under the key, and taken
            // by the member's next turn before every other queued input.
            // A value that is no notice mark is refused, and so is a
            // notice that steers: nothing is committed.
            let operator_notice = match crate::operator_notice::mark_of_param(
                request.params.get(crate::operator_notice::NOTICE_PARAM),
            ) {
                Ok(mark) => mark,
                Err(message) => {
                    return maybe_error_response(is_notification, response_id, -32602, message);
                }
            };
            if operator_notice.is_some()
                && matches!(handling_mode, meerkat_core::types::HandlingMode::Steer)
            {
                return maybe_error_response(
                    is_notification,
                    response_id,
                    -32602,
                    crate::operator_notice::STEER_REFUSAL.to_string(),
                );
            }
            match request.params.get("idempotency_key") {
                None | Some(Value::Null) => {}
                Some(Value::String(idempotency_key)) => {
                    // A keyed send is committed as a member continuation: it
                    // answers the continuation's receipt and delivery status,
                    // never a turn, and is checked against no authored row.
                    let combined = if rpc_track_turn_requested(&request.params) {
                        Some("track_turn")
                    } else if expected_spec_digest.is_some() {
                        Some("expected_spec_digest")
                    } else {
                        None
                    };
                    if let Some(field) = combined {
                        return maybe_error_response(
                            is_notification,
                            response_id,
                            -32602,
                            format!("idempotency_key does not combine with {field}"),
                        );
                    }
                    let asked_notice = operator_notice.is_some();
                    // Debug builds reserve space for every send future even on unrelated RPCs.
                    // Build them in a separate frame so identity updates fit the worker stack.
                    let sent = crate::boxed_future::boxed(|| async {
                        match operator_notice {
                            Some(mark) => {
                                ctx.runtime
                                    .send_keyed_operator_notice(
                                        &identity,
                                        expected_alias,
                                        &content,
                                        mark,
                                        idempotency_key,
                                    )
                                    .await
                            }
                            None => {
                                ctx.runtime
                                    .send_keyed_with_handling_mode(
                                        &identity,
                                        expected_alias,
                                        &content,
                                        handling_mode,
                                        idempotency_key,
                                    )
                                    .await
                            }
                        }
                    })
                    .await;
                    let response = match sent {
                        Ok(receipt) => match serde_json::to_value(&receipt) {
                            Ok(continuation) => JsonRpcResponse {
                                jsonrpc: JSONRPC_VERSION.to_string(),
                                id: response_id,
                                result: Some(serde_json::json!({ "continuation": continuation })),
                                error: None,
                            },
                            Err(error) => {
                                return maybe_error_response(
                                    is_notification,
                                    response_id,
                                    -32603,
                                    format!("continuation receipt serialization failed: {error}"),
                                );
                            }
                        },
                        Err(error) => JsonRpcResponse {
                            jsonrpc: JSONRPC_VERSION.to_string(),
                            id: response_id,
                            result: None,
                            error: Some(keyed_send_refusal(&error, asked_notice)),
                        },
                    };
                    return if is_notification {
                        String::new()
                    } else {
                        serialize_response(&response)
                    };
                }
                Some(_) => {
                    return maybe_error_response(
                        is_notification,
                        response_id,
                        -32602,
                        "invalid idempotency_key: expected a string".to_string(),
                    );
                }
            }
            // A notice is a keyed send's: an unkeyed send with one is
            // refused, never delivered as ordinary work.
            if operator_notice.is_some() {
                return maybe_error_response(
                    is_notification,
                    response_id,
                    -32602,
                    "notice needs idempotency_key: an urgent notice is a keyed meta/send"
                        .to_string(),
                );
            }
            // An unkeyed send queues: a steer without a key is refused, never
            // queued unseen.
            if matches!(handling_mode, meerkat_core::types::HandlingMode::Steer) {
                return maybe_error_response(
                    is_notification,
                    response_id,
                    -32602,
                    "handling_mode \"steer\" needs idempotency_key: an unkeyed meta/send queues"
                        .to_string(),
                );
            }
            let send_result = crate::boxed_future::boxed(|| async {
                if let Some(expected_spec_digest) = expected_spec_digest {
                    // The input was authored from the registered row this digest
                    // names (`meta/registered_spec`); the send re-checks it under
                    // the identity's lifecycle lock before delivery.
                    identity_rt
                        .send_expecting_registered_spec(
                            &identity,
                            expected_alias,
                            &content,
                            meerkat_core::types::HandlingMode::Queue,
                            rpc_track_turn_requested(&request.params),
                            expected_spec_digest,
                        )
                        .await
                } else if rpc_track_turn_requested(&request.params) {
                    identity_rt
                        .send_with_turn_ticket(
                            &identity,
                            expected_alias,
                            &content,
                            meerkat_core::types::HandlingMode::Queue,
                            None,
                        )
                        .await
                        .map(|ticketed| (ticketed.admission, Some(ticketed.turn)))
                } else {
                    identity_rt
                        .send_admission_tracked(
                            &identity,
                            expected_alias,
                            &content,
                            meerkat_core::types::HandlingMode::Queue,
                            None,
                        )
                        .await
                        .map(|admission| (admission, None))
                }
            })
            .await;
            match send_result {
                Ok((admission, turn)) => {
                    let mut result = serde_json::json!({
                        "fencing_token": admission.fencing_token.get(),
                        // Cursor read before delivery: an identity-wide
                        // barrier (another delivery's completion also passes
                        // it). Wait on `turn.ticket` with meta/turn_result
                        // for THIS turn; never compare output text.
                        "completion_baseline": completion_cursor_json(admission.completion_baseline),
                    });
                    insert_turn_tracking(&mut result, turn.as_ref());
                    JsonRpcResponse {
                        jsonrpc: JSONRPC_VERSION.to_string(),
                        id: response_id,
                        result: Some(result),
                        error: None,
                    }
                }
                Err(e) => identity_error_response(response_id, &e),
            }
        }
        "meta/send_status" => {
            let mob = request_mob!();
            let identity_ctx = request_identity!();
            let Some(ctx) = identity_ctx else {
                return maybe_identity_not_configured(is_notification, response_id);
            };
            let identity_rt = ctx.runtime.runtime();
            let identity_str = request
                .params
                .get("identity")
                .and_then(|v| v.as_str())
                .unwrap_or("");
            // meta/send's own target checks, in its order; the identity's
            // addressability and its hold on the session are the runtime's.
            let target =
                match resolve_rpc_identity_control_target(&mob, identity_rt, identity_str).await {
                    Ok(target) => target,
                    Err(error) => {
                        return identity_target_error_response(is_notification, response_id, error);
                    }
                };
            let identity = target.identity.clone();
            if let Some(response) =
                rpc_stale_live_alias_error_response(identity_rt, &target, response_id.clone()).await
            {
                return if is_notification {
                    String::new()
                } else {
                    serialize_response(&response)
                };
            }
            let Some(session_id) = request
                .params
                .get("session_id")
                .and_then(Value::as_str)
                .and_then(|raw| meerkat_core::types::SessionId::parse(raw).ok())
            else {
                return maybe_error_response(
                    is_notification,
                    response_id,
                    -32602,
                    "invalid session_id: expected a session id".to_string(),
                );
            };
            let Some(input_id) = request
                .params
                .get("input_id")
                .and_then(Value::as_str)
                .and_then(|raw| uuid::Uuid::parse_str(raw).ok())
                .map(meerkat_core::lifecycle::InputId::from_uuid)
            else {
                return maybe_error_response(
                    is_notification,
                    response_id,
                    -32602,
                    "invalid input_id: expected an input id".to_string(),
                );
            };
            match ctx
                .runtime
                .send_status(&identity, &session_id, &input_id)
                .await
            {
                Ok(read) => match serde_json::to_value(&read) {
                    Ok(result) => JsonRpcResponse {
                        jsonrpc: JSONRPC_VERSION.to_string(),
                        id: response_id,
                        result: Some(result),
                        error: None,
                    },
                    Err(error) => {
                        return maybe_error_response(
                            is_notification,
                            response_id,
                            -32603,
                            format!("input state serialization failed: {error}"),
                        );
                    }
                },
                Err(error) => identity_error_response(response_id, &error),
            }
        }
        "meta/input_facts" => {
            let mob = request_mob!();
            let identity_ctx = request_identity!();
            let Some(ctx) = identity_ctx else {
                return maybe_identity_not_configured(is_notification, response_id);
            };
            let identity_rt = ctx.runtime.runtime();
            let identity_str = request
                .params
                .get("identity")
                .and_then(|v| v.as_str())
                .unwrap_or("");
            // meta/send_status's checks, in its order: the two reads refuse
            // alike. The identity's addressability and its hold on the
            // session are the runtime's.
            let target =
                match resolve_rpc_identity_control_target(&mob, identity_rt, identity_str).await {
                    Ok(target) => target,
                    Err(error) => {
                        return identity_target_error_response(is_notification, response_id, error);
                    }
                };
            let identity = target.identity.clone();
            if let Some(response) =
                rpc_stale_live_alias_error_response(identity_rt, &target, response_id.clone()).await
            {
                return if is_notification {
                    String::new()
                } else {
                    serialize_response(&response)
                };
            }
            let Some(session_id) = request
                .params
                .get("session_id")
                .and_then(Value::as_str)
                .and_then(|raw| meerkat_core::types::SessionId::parse(raw).ok())
            else {
                return maybe_error_response(
                    is_notification,
                    response_id,
                    -32602,
                    "invalid session_id: expected a session id".to_string(),
                );
            };
            let Some(input_id) = request
                .params
                .get("input_id")
                .and_then(Value::as_str)
                .and_then(|raw| uuid::Uuid::parse_str(raw).ok())
                .map(meerkat_core::lifecycle::InputId::from_uuid)
            else {
                return maybe_error_response(
                    is_notification,
                    response_id,
                    -32602,
                    "invalid input_id: expected an input id".to_string(),
                );
            };
            match ctx
                .runtime
                .input_facts(&identity, &session_id, &input_id)
                .await
            {
                Ok(read) => match serde_json::to_value(&read) {
                    Ok(result) => JsonRpcResponse {
                        jsonrpc: JSONRPC_VERSION.to_string(),
                        id: response_id,
                        result: Some(result),
                        error: None,
                    },
                    Err(error) => {
                        return maybe_error_response(
                            is_notification,
                            response_id,
                            -32603,
                            format!("input facts serialization failed: {error}"),
                        );
                    }
                },
                Err(error) => identity_error_response(response_id, &error),
            }
        }
        "meta/registered_spec" => {
            let identity_ctx = request_identity!();
            let identity_rt = match identity_ctx {
                Some(ctx) => ctx.runtime.runtime(),
                None => return maybe_identity_not_configured(is_notification, response_id),
            };
            let identity_str = request
                .params
                .get("identity")
                .and_then(|v| v.as_str())
                .unwrap_or("");
            let identity = match crate::identity_first::AgentIdentity::parse(identity_str) {
                Ok(identity) => identity,
                Err(e) => {
                    return maybe_error_response(
                        is_notification,
                        response_id,
                        -32602,
                        format!("invalid identity: {e}"),
                    );
                }
            };
            match identity_rt.registered_spec(&identity).await {
                Ok(registered) => match serde_json::to_value(&registered) {
                    Ok(mut result) => {
                        result["identity"] = Value::String(identity.to_string());
                        JsonRpcResponse {
                            jsonrpc: JSONRPC_VERSION.to_string(),
                            id: response_id,
                            result: Some(result),
                            error: None,
                        }
                    }
                    Err(e) => {
                        return maybe_error_response(
                            is_notification,
                            response_id,
                            -32603,
                            format!("registered row serialization failed: {e}"),
                        );
                    }
                },
                Err(e) => identity_error_response(response_id, &e),
            }
        }
        "meta/interact" => {
            // The method carries no urgent notice: one is refused before
            // anything else, so its content is never sent as ordinary work.
            if let Some(message) = crate::operator_notice::refusal_on_method_without_notice(
                "meta/interact",
                &request.params,
            ) {
                return maybe_error_response(is_notification, response_id, -32602, message);
            }
            let mob = request_mob!();
            let identity_ctx = request_identity!();
            let identity_rt = match identity_ctx {
                Some(ctx) => ctx.runtime.runtime(),
                None => return maybe_identity_not_configured(is_notification, response_id),
            };
            let identity_str = request
                .params
                .get("identity")
                .and_then(|v| v.as_str())
                .unwrap_or("");
            let target =
                match resolve_rpc_identity_control_target(&mob, identity_rt, identity_str).await {
                    Ok(target) => target,
                    Err(error) => {
                        return identity_target_error_response(is_notification, response_id, error);
                    }
                };
            let identity = target.identity.clone();
            if let Some(response) =
                rpc_stale_live_alias_error_response(identity_rt, &target, response_id.clone()).await
            {
                return if is_notification {
                    String::new()
                } else {
                    serialize_response(&response)
                };
            }
            let content_val = request
                .params
                .get("content")
                .cloned()
                .unwrap_or(Value::Null);
            let content =
                match serde_json::from_value::<meerkat_core::ContentInput>(content_val.clone()) {
                    Ok(content) => content,
                    Err(err) => {
                        return maybe_error_response(
                            is_notification,
                            response_id,
                            -32602,
                            format!("invalid content: {err}"),
                        );
                    }
                };
            let origin = request
                .params
                .get("origin")
                .and_then(|v| v.as_str())
                .unwrap_or("console");
            let caller_interaction_id = request
                .params
                .get("interaction_id")
                .and_then(|v| v.as_str())
                .map(ToString::to_string);
            let runtime_member_id = identity_rt
                .status(&identity)
                .await
                .ok()
                .and_then(|status| status.agent_runtime_id.map(|id| id.as_str().to_string()));

            let interaction_id = match caller_interaction_id {
                // A caller-supplied id rides into the runtime as the run's
                // transcript interaction id. Two in-flight sends under one id
                // would make both runs' frames and terminals ambiguous, so a
                // reuse while the first is still in flight is refused, typed,
                // before anything is delivered.
                Some(interaction_id) => {
                    if console_events_of_a_served_mob(&mob)
                        .reserve_caller_interaction_value(
                            identity.as_str(),
                            runtime_member_id.as_deref(),
                            &interaction_id,
                            origin,
                            content_val,
                        )
                        .await
                        .is_err()
                    {
                        if is_notification {
                            return String::new();
                        }
                        return serialize_response(&JsonRpcResponse {
                            jsonrpc: JSONRPC_VERSION.to_string(),
                            id: response_id,
                            result: None,
                            error: Some(JsonRpcError {
                                code: -32602,
                                message: format!(
                                    "interaction_id {interaction_id} is already in flight for {}",
                                    identity.as_str()
                                ),
                                data: Some(serde_json::json!({
                                    "code": "interaction_id_in_flight",
                                    "identity": identity.as_str(),
                                    "interaction_id": interaction_id,
                                })),
                            }),
                        });
                    }
                    interaction_id
                }
                None => {
                    let interaction_id = meerkat_core::types::SessionId::new().to_string();
                    if let Err(err) = console_events_of_a_served_mob(&mob)
                        .reserve_interaction_value(
                            identity.as_str(),
                            runtime_member_id.as_deref(),
                            &interaction_id,
                            origin,
                            content_val,
                        )
                        .await
                    {
                        return maybe_error_response(
                            is_notification,
                            response_id,
                            -32003,
                            format!("failed to reserve interaction: {err}"),
                        );
                    }
                    interaction_id
                }
            };

            let expected_alias = crate::member_comms_id::is_reserved_generated_alias(identity_str)
                .then_some(identity_str);
            let send_result = crate::boxed_future::boxed(|| async {
                if rpc_track_turn_requested(&request.params) {
                    // The reserved interaction id rides the admission unchanged;
                    // the ticket is minted per admission, so a caller reusing a
                    // settled interaction id still gets a ticket of its own.
                    identity_rt
                        .send_with_turn_ticket(
                            &identity,
                            expected_alias,
                            &content,
                            meerkat_core::types::HandlingMode::Queue,
                            Some(&interaction_id),
                        )
                        .await
                        .map(|ticketed| (ticketed.admission, Some(ticketed.turn)))
                } else {
                    // The untracked lane threads the same reserved id, so the
                    // run's typed lineage settles this exact reservation too.
                    identity_rt
                        .send_admission_tracked(
                            &identity,
                            expected_alias,
                            &content,
                            meerkat_core::types::HandlingMode::Queue,
                            Some(&interaction_id),
                        )
                        .await
                        .map(|admission| (admission, None))
                }
            })
            .await;
            match send_result {
                Ok((admission, turn)) => {
                    let mut result = serde_json::json!({
                        "interaction_id": interaction_id,
                        "fencing_token": admission.fencing_token.get(),
                        "completion_baseline": completion_cursor_json(admission.completion_baseline),
                    });
                    // The console stream of an identity's name is the launch
                    // mob's: it carries the launch mob's console events. An
                    // answer for another mob names no stream.
                    if for_the_launch_mob {
                        result["stream"] = serde_json::json!({
                            "route": format!("/console/identity/{}/stream", identity.as_str()),
                            "identity": identity.as_str(),
                        });
                    }
                    insert_turn_tracking(&mut result, turn.as_ref());
                    JsonRpcResponse {
                        jsonrpc: JSONRPC_VERSION.to_string(),
                        id: response_id,
                        result: Some(result),
                        error: None,
                    }
                }
                Err(e) => {
                    console_events_of_a_served_mob(&mob)
                        .record_lifecycle(
                            identity.as_str(),
                            "interaction_failed",
                            serde_json::json!({
                                "interaction_id": interaction_id,
                                "origin": origin,
                                "error": e.to_string(),
                            }),
                        )
                        .await;
                    identity_error_response(response_id, &e)
                }
            }
        }
        "meta/dispatch" => {
            // The method carries no urgent notice: one is refused before
            // anything else, so its content is never sent as ordinary work.
            if let Some(message) = crate::operator_notice::refusal_on_method_without_notice(
                "meta/dispatch",
                &request.params,
            ) {
                return maybe_error_response(is_notification, response_id, -32602, message);
            }
            let mob = request_mob!();
            let identity_ctx = request_identity!();
            let identity_rt = match identity_ctx {
                Some(ctx) => ctx.runtime.runtime(),
                None => return maybe_identity_not_configured(is_notification, response_id),
            };
            let identity_str = request
                .params
                .get("identity")
                .and_then(|v| v.as_str())
                .unwrap_or("");
            let target =
                match resolve_rpc_identity_control_target(&mob, identity_rt, identity_str).await {
                    Ok(target) => target,
                    Err(error) => {
                        return identity_target_error_response(is_notification, response_id, error);
                    }
                };
            let identity = target.identity.clone();
            if let Some(response) =
                rpc_stale_live_alias_error_response(identity_rt, &target, response_id.clone()).await
            {
                return if is_notification {
                    String::new()
                } else {
                    serialize_response(&response)
                };
            }
            let di_val = request
                .params
                .get("dispatch_input")
                .cloned()
                .unwrap_or(Value::Null);
            let content_val = di_val
                .get("content")
                .cloned()
                .unwrap_or_else(|| Value::String(String::new()));
            let content = match serde_json::from_value::<meerkat_core::ContentInput>(content_val) {
                Ok(content) => content,
                Err(err) => {
                    return maybe_error_response(
                        is_notification,
                        response_id,
                        -32602,
                        format!("invalid dispatch_input.content: {err}"),
                    );
                }
            };
            let origin_str = di_val
                .get("origin")
                .and_then(|v| v.as_str())
                .unwrap_or("system");
            let origin = match origin_str {
                "connector" => crate::identity_first::DispatchOrigin::Connector,
                "scheduler" => crate::identity_first::DispatchOrigin::Scheduler,
                "policy" => crate::identity_first::DispatchOrigin::Policy,
                "flow" => crate::identity_first::DispatchOrigin::Flow,
                _ => crate::identity_first::DispatchOrigin::System,
            };
            let correlation_id = di_val
                .get("correlation_id")
                .and_then(|v| v.as_str())
                .map(crate::identity_first::CorrelationId::new);
            let idempotency_key = di_val
                .get("idempotency_key")
                .and_then(|v| v.as_str())
                .map(crate::identity_first::DispatchIdempotencyKey::new);
            let dispatch_input = crate::identity_first::DispatchInput {
                content,
                origin,
                correlation_id,
                idempotency_key,
            };
            // Scope-bound dispatch: exact content to the session the caller
            // captured from `meta/status_identity` and persisted. Never
            // materializes, repairs, retargets or prepares the delivery.
            if let Some(scope_value) = request
                .params
                .get("expected_scope")
                .filter(|value| !value.is_null())
            {
                if rpc_track_turn_requested(&request.params) {
                    return maybe_error_response(
                        is_notification,
                        response_id,
                        -32602,
                        "expected_scope does not combine with track_turn".to_string(),
                    );
                }
                let scope = match crate::identity_first::DeliveryScope::from_json_value(
                    scope_value.clone(),
                ) {
                    Ok(scope) => scope,
                    Err(error) => {
                        return if is_notification {
                            String::new()
                        } else {
                            serialize_response(&invalid_delivery_scope_response(
                                response_id,
                                "expected_scope",
                                &error,
                            ))
                        };
                    }
                };
                return if is_notification {
                    String::new()
                } else {
                    serialize_response(&match identity_rt
                        .dispatch_at_scope(&identity, &scope, &dispatch_input)
                        .await
                    {
                        Ok(receipt) => JsonRpcResponse {
                            jsonrpc: JSONRPC_VERSION.to_string(),
                            id: response_id,
                            result: Some(scoped_dispatch_receipt_json(&receipt)),
                            error: None,
                        },
                        Err(error) => scoped_delivery_error_response(response_id, &error),
                    })
                };
            }
            let expected_alias = crate::member_comms_id::is_reserved_generated_alias(identity_str)
                .then_some(identity_str);
            let dispatch_result = if rpc_track_turn_requested(&request.params) {
                identity_rt
                    .dispatch_with_turn_ticket(&identity, expected_alias, &dispatch_input)
                    .await
                    .map(|ticketed| (ticketed.admission, Some(ticketed.turn)))
            } else {
                identity_rt
                    .dispatch_admission_tracked(&identity, expected_alias, &dispatch_input)
                    .await
                    .map(|admission| (admission, None))
            };
            match dispatch_result {
                Ok((admission, turn)) => {
                    let mut result = serde_json::json!({
                        "fencing_token": admission.fencing_token.get(),
                        "durable": admission.durable,
                        // See meta/send: an identity-wide barrier; wait on
                        // `turn.ticket` for the turn this dispatch started.
                        "completion_baseline": completion_cursor_json(admission.completion_baseline),
                    });
                    insert_turn_tracking(&mut result, turn.as_ref());
                    JsonRpcResponse {
                        jsonrpc: JSONRPC_VERSION.to_string(),
                        id: response_id,
                        result: Some(result),
                        error: None,
                    }
                }
                Err(e) => identity_error_response(response_id, &e),
            }
        }
        "meta/recover_delivery" => {
            let mob = request_mob!();
            let identity_ctx = request_identity!();
            let identity_rt = match identity_ctx {
                Some(ctx) => &ctx.runtime,
                None => return maybe_identity_not_configured(is_notification, response_id),
            };
            let identity_str = request
                .params
                .get("identity")
                .and_then(|v| v.as_str())
                .unwrap_or("");
            let target =
                match resolve_rpc_identity_control_target(&mob, identity_rt, identity_str).await {
                    Ok(target) => target,
                    Err(error) => {
                        return identity_target_error_response(is_notification, response_id, error);
                    }
                };
            let identity = target.identity.clone();
            let scope = match request
                .params
                .get("scope")
                .filter(|value| !value.is_null())
                .cloned()
            {
                Some(value) => match crate::identity_first::DeliveryScope::from_json_value(value) {
                    Ok(scope) => scope,
                    Err(error) => {
                        return if is_notification {
                            String::new()
                        } else {
                            serialize_response(&invalid_delivery_scope_response(
                                response_id,
                                "scope",
                                &error,
                            ))
                        };
                    }
                },
                None => {
                    return maybe_error_response(
                        is_notification,
                        response_id,
                        -32602,
                        "missing scope".to_string(),
                    );
                }
            };
            let timeout = match rpc_wait_timeout(&request.params) {
                Ok(timeout) => timeout,
                Err(message) => {
                    return maybe_error_response(is_notification, response_id, -32602, message);
                }
            };
            let mut lookup = crate::identity_first::DispatchInput::system("");
            lookup.idempotency_key = request
                .params
                .get("idempotency_key")
                .and_then(|v| v.as_str())
                .map(crate::identity_first::DispatchIdempotencyKey::new);
            lookup.correlation_id = request
                .params
                .get("correlation_id")
                .and_then(|v| v.as_str())
                .map(crate::identity_first::CorrelationId::new);
            match identity_rt
                .recover_at_scope(&identity, &scope, &lookup, timeout)
                .await
            {
                Ok(recovery) => JsonRpcResponse {
                    jsonrpc: JSONRPC_VERSION.to_string(),
                    id: response_id,
                    result: Some(serde_json::json!({
                        "identity": identity.as_str(),
                        "delivery_scope": scope.to_json_value(),
                        "recovery": scoped_recovery_json(&recovery),
                    })),
                    error: None,
                },
                Err(error) => scoped_delivery_error_response(response_id, &error),
            }
        }
        "meta/turn_result" | "meta/wait_for_turn" => {
            let mob = request_mob!();
            let identity_ctx = request_identity!();
            // `meta/wait_for_turn` is the same read, taken once the ticket
            // settles: the server waits on the ticket registry's change signal
            // (#468), so a caller never polls turn_result. `timeout_ms` is the
            // caller's deadline; reaching it returns the ticket still pending.
            let wait_timeout = if request.method == "meta/wait_for_turn" {
                match rpc_wait_timeout(&request.params) {
                    Ok(wait_timeout) => Some(wait_timeout),
                    Err(message) => {
                        return maybe_error_response(is_notification, response_id, -32602, message);
                    }
                }
            } else {
                None
            };
            let identity_rt = match identity_ctx {
                Some(ctx) => ctx.runtime.runtime(),
                None => return maybe_identity_not_configured(is_notification, response_id),
            };
            let identity_str = request
                .params
                .get("identity")
                .and_then(|v| v.as_str())
                .unwrap_or("");
            let target =
                match resolve_rpc_identity_control_target(&mob, identity_rt, identity_str).await {
                    Ok(target) => target,
                    Err(error) => {
                        return identity_target_error_response(is_notification, response_id, error);
                    }
                };
            let identity = target.identity.clone();
            let ticket = match request
                .params
                .get("ticket")
                .and_then(|v| v.as_str())
                .map(crate::identity_first::TurnTicket::parse)
            {
                Some(Ok(ticket)) => ticket,
                Some(Err(err)) => {
                    return maybe_error_response(
                        is_notification,
                        response_id,
                        -32602,
                        format!("invalid ticket: {err}"),
                    );
                }
                None => {
                    return maybe_error_response(
                        is_notification,
                        response_id,
                        -32602,
                        "missing ticket".to_string(),
                    );
                }
            };
            let (outcome, wait) = match wait_timeout {
                Some(wait_timeout) => match identity_rt
                    .wait_for_turn_outcome(&identity, ticket, wait_timeout)
                    .await
                {
                    crate::identity_first::TurnWait::Settled(outcome) => (outcome, Some("settled")),
                    crate::identity_first::TurnWait::TimedOut(outcome) => {
                        (outcome, Some("timed_out"))
                    }
                    crate::identity_first::TurnWait::ShuttingDown(outcome) => {
                        (outcome, Some("shutting_down"))
                    }
                },
                None => (identity_rt.turn_outcome(&identity, ticket), None),
            };
            let completion_cursor = identity_rt.completion_cursor(&identity).await;
            let mut result = turn_outcome_json(&outcome);
            if let (Value::Object(fields), Some(wait)) = (&mut result, wait) {
                // How the server-side wait ended: `settled`, `timed_out` (the
                // turn is still pending) or `shutting_down`.
                fields.insert("wait".to_string(), Value::from(wait));
            }
            if let Value::Object(fields) = &mut result {
                fields.insert("identity".to_string(), Value::from(identity.as_str()));
                fields.insert("ticket".to_string(), Value::from(ticket.to_string()));
                fields.insert(
                    "completion_cursor".to_string(),
                    completion_cursor_json(completion_cursor),
                );
            }
            JsonRpcResponse {
                jsonrpc: JSONRPC_VERSION.to_string(),
                id: response_id,
                result: Some(result),
                error: None,
            }
        }
        "meta/subscribe" => {
            let mob = request_mob!();
            let identity_ctx = request_identity!();
            let identity_rt = match identity_ctx {
                Some(ctx) => ctx.runtime.runtime(),
                None => return maybe_identity_not_configured(is_notification, response_id),
            };
            let identity_str = request
                .params
                .get("identity")
                .and_then(|v| v.as_str())
                .unwrap_or("");
            let target =
                match resolve_rpc_identity_control_target(&mob, identity_rt, identity_str).await {
                    Ok(target) => target,
                    Err(error) => {
                        return identity_target_error_response(is_notification, response_id, error);
                    }
                };
            let identity = target.identity.clone();
            if let Some(response) =
                rpc_stale_live_alias_error_response(identity_rt, &target, response_id.clone()).await
            {
                return if is_notification {
                    String::new()
                } else {
                    serialize_response(&response)
                };
            }
            match identity_rt.subscribe(&identity).await {
                Ok(_receiver) => JsonRpcResponse {
                    jsonrpc: JSONRPC_VERSION.to_string(),
                    id: response_id,
                    result: Some(serde_json::json!({
                        "identity": identity.as_str(),
                        "stream_id": identity.as_str(),
                        "subscribed": true,
                    })),
                    error: None,
                },
                Err(e) => identity_error_response(response_id, &e),
            }
        }
        // What the next start of the mob would do with each agent this
        // launch registered, and where each one's session stands: a read of
        // the mob's identity runtime and of Core's records, served by a
        // candidate launch too. It writes nothing and wakes no agent, and
        // its answer promises nothing about a later start.
        "meta/identity/launch_preview" => {
            let mob = request_mob!();
            let identity_ctx = request_identity!();
            let identity_rt = match identity_ctx {
                Some(ctx) => ctx.runtime.runtime(),
                None => return maybe_identity_not_configured(is_notification, response_id),
            };
            with_read_deadline(
                "meta/identity/launch_preview",
                "Core's preview of the launch's roster and its records of the agents' sessions",
                response_id.clone(),
                identity_methods::handle_identity_launch_preview(
                    &mob.mob_handle(),
                    identity_rt,
                    identity_methods::LaunchPreviewCaller::Host,
                    response_id,
                    &request.params,
                ),
            )
            .await
        }
        "meta/status_identity_bootstrap" => {
            let identity_ctx = request_identity!();
            let identity_rt = match identity_ctx {
                Some(ctx) => ctx.runtime.runtime(),
                None => return maybe_identity_not_configured(is_notification, response_id),
            };
            JsonRpcResponse {
                jsonrpc: JSONRPC_VERSION.to_string(),
                id: response_id,
                result: Some(
                    serde_json::to_value(identity_rt.identity_bootstrap_status())
                        .unwrap_or(Value::Null),
                ),
                error: None,
            }
        }
        "meta/wait_identity_bootstrap" => {
            let mob = request_mob!();
            let identity_ctx = request_identity!();
            let identity_rt = match identity_ctx {
                Some(ctx) => ctx.runtime.runtime(),
                None => return maybe_identity_not_configured(is_notification, response_id),
            };
            let params = match request.params.as_object() {
                Some(params) => params,
                None => {
                    return maybe_error_response(
                        is_notification,
                        response_id,
                        -32602,
                        "params must be an object".to_string(),
                    );
                }
            };
            if let Some(field) = params
                .keys()
                .find(|field| !matches!(field.as_str(), "target" | "timeout_ms"))
            {
                return maybe_error_response(
                    is_notification,
                    response_id,
                    -32602,
                    format!("unsupported parameter: {field}"),
                );
            }
            let target = match params.get("target") {
                None => "materialized".to_string(),
                Some(Value::String(target)) => target.clone(),
                Some(_) => {
                    return maybe_error_response(
                        is_notification,
                        response_id,
                        -32602,
                        "target must be a string".to_string(),
                    );
                }
            };
            if !matches!(target.as_str(), "materialized" | "startup_ready") {
                return maybe_error_response(
                    is_notification,
                    response_id,
                    -32602,
                    "target must be 'materialized' or 'startup_ready'".to_string(),
                );
            }
            let wait_timeout = match params.get("timeout_ms") {
                None => timeout,
                Some(value) => match value.as_u64() {
                    Some(value) => Duration::from_millis(value),
                    None => {
                        return maybe_error_response(
                            is_notification,
                            response_id,
                            -32602,
                            "timeout_ms must be a non-negative integer".to_string(),
                        );
                    }
                },
            };
            let (status, timed_out, startup_ready) = if target == "startup_ready" {
                let mob_handle = mob.mob_handle();
                let wait = wait_identity_startup_ready(
                    identity_rt,
                    wait_timeout,
                    move |member_ids, remaining| {
                        let mob_handle = mob_handle.clone();
                        async move {
                            wait_identity_members_ready_with_observation_retry(
                                remaining,
                                |remaining| {
                                    mob_handle.wait_for_members_ready(&member_ids, Some(remaining))
                                },
                            )
                            .await
                        }
                    },
                )
                .await;
                match wait {
                    Ok(wait) => (wait.status, wait.timed_out, Some(wait.startup_ready)),
                    Err(error) => {
                        return maybe_error_response(is_notification, response_id, -32000, error);
                    }
                }
            } else {
                let (status, timed_out) = identity_rt
                    .wait_identity_bootstrap_terminal(wait_timeout)
                    .await;
                (status, timed_out, None)
            };
            let mut result = serde_json::to_value(status).unwrap_or_else(|_| serde_json::json!({}));
            if let Some(object) = result.as_object_mut() {
                object.insert("timed_out".to_string(), Value::Bool(timed_out));
                object.insert("target".to_string(), Value::String(target));
                if let Some(startup_ready) = startup_ready {
                    object.insert("startup_ready".to_string(), Value::Bool(startup_ready));
                }
            }
            JsonRpcResponse {
                jsonrpc: JSONRPC_VERSION.to_string(),
                id: response_id,
                result: Some(result),
                error: None,
            }
        }
        "meta/status_identity" => {
            let mob = request_mob!();
            let identity_ctx = request_identity!();
            let identity_rt = match identity_ctx {
                Some(ctx) => ctx.runtime.runtime(),
                None => return maybe_identity_not_configured(is_notification, response_id),
            };
            let identity_str = request
                .params
                .get("identity")
                .and_then(|v| v.as_str())
                .unwrap_or("");
            let target =
                match resolve_rpc_identity_control_target(&mob, identity_rt, identity_str).await {
                    Ok(target) => target,
                    Err(error) => {
                        return identity_target_error_response(is_notification, response_id, error);
                    }
                };
            let identity = target.identity.clone();
            if let Some(response) =
                rpc_stale_live_alias_error_response(identity_rt, &target, response_id.clone()).await
            {
                return if is_notification {
                    String::new()
                } else {
                    serialize_response(&response)
                };
            }
            match identity_rt.status(&identity).await {
                Ok(status) => {
                    let mut result = identity_status_wire(&status);
                    insert_delivery_scope(
                        &mut result,
                        identity_rt.capture_delivery_scope(&identity).await,
                    );
                    JsonRpcResponse {
                        jsonrpc: JSONRPC_VERSION.to_string(),
                        id: response_id,
                        result: Some(result),
                        error: None,
                    }
                }
                Err(e @ crate::identity_first::IdentityRuntimeError::UnknownIdentity(_)) => {
                    if rpc_live_only_fallback_allowed(&target, identity_str)
                        && let Some(live) = target.live.as_ref()
                    {
                        JsonRpcResponse {
                            jsonrpc: JSONRPC_VERSION.to_string(),
                            id: response_id,
                            result: Some(rpc_live_identity_status_json(live)),
                            error: None,
                        }
                    } else {
                        identity_error_response(response_id, &e)
                    }
                }
                Err(e) => identity_error_response(response_id, &e),
            }
        }
        "meta/respawn" => {
            let mob = request_mob!();
            let identity_ctx = request_identity!();
            let identity_rt = match identity_ctx {
                Some(ctx) => ctx.runtime.runtime(),
                None => return maybe_identity_not_configured(is_notification, response_id),
            };
            let identity_str = request
                .params
                .get("identity")
                .and_then(|v| v.as_str())
                .unwrap_or("");
            let target =
                match resolve_rpc_identity_control_target(&mob, identity_rt, identity_str).await {
                    Ok(target) => target,
                    Err(error) => {
                        return identity_target_error_response(is_notification, response_id, error);
                    }
                };
            let identity = target.identity.clone();
            if let Some(response) =
                rpc_stale_live_alias_error_response(identity_rt, &target, response_id.clone()).await
            {
                return if is_notification {
                    String::new()
                } else {
                    serialize_response(&response)
                };
            }
            let expected_alias = crate::member_comms_id::is_reserved_generated_alias(identity_str)
                .then_some(identity_str);
            let respawn_result = identity_rt
                .respawn_identity_in_place_tracked(&identity, expected_alias)
                .await;
            match respawn_result {
                Ok(scope) => {
                    // A durable identity's member is replaced by its
                    // successor on its same session at a new Core
                    // generation, and woken. Raw-member
                    // respawn remains available only to unregistered/classic
                    // members because it rotates the session. Keep the legacy
                    // warning fields for wire compatibility. A peer-only
                    // member has no Core scope: its atoms are null.
                    let live_respawn_warning: Option<Value> = None;
                    let cleanup_warning: Option<Value> = None;
                    let generation = scope.as_ref().map(|scope| scope.generation().get());
                    console_events_of_a_served_mob(&mob)
                        .record_lifecycle(
                            identity.as_str(),
                            "identity_respawned",
                            serde_json::json!({
                                "generation": generation,
                                "live_respawn_warning": live_respawn_warning.clone(),
                                "cleanup_warning": cleanup_warning.clone(),
                            }),
                        )
                        .await;
                    JsonRpcResponse {
                        jsonrpc: JSONRPC_VERSION.to_string(),
                        id: response_id,
                        result: Some(serde_json::json!({
                            "identity": identity.as_str(),
                            "agent_runtime_id": scope.as_ref().map(|scope| {
                                crate::member_comms_id::public_runtime_alias(scope.runtime_id())
                            }),
                            "session_id": scope.as_ref().map(|scope| scope.session_id().to_string()),
                            "generation": generation,
                            "live_respawn_warning": live_respawn_warning,
                            "cleanup_warning": cleanup_warning,
                        })),
                        error: None,
                    }
                }
                Err(e @ crate::identity_first::IdentityRuntimeError::UnknownIdentity(_)) => {
                    if rpc_live_only_fallback_allowed(&target, identity_str)
                        && let Some(live) = target.live.as_ref()
                    {
                        match Box::pin(respawn_rpc_live_identity(&mob, live, "respawn")).await {
                            Ok(result) => {
                                console_events_of_a_served_mob(&mob)
                                    .record_lifecycle(
                                        live.identity.as_str(),
                                        "identity_respawned",
                                        serde_json::json!({}),
                                    )
                                    .await;
                                JsonRpcResponse {
                                    jsonrpc: JSONRPC_VERSION.to_string(),
                                    id: response_id,
                                    result: Some(result),
                                    error: None,
                                }
                            }
                            Err(error) => JsonRpcResponse {
                                jsonrpc: JSONRPC_VERSION.to_string(),
                                id: response_id,
                                result: None,
                                error: Some(error),
                            },
                        }
                    } else {
                        identity_error_response(response_id, &e)
                    }
                }
                Err(e) => identity_error_response(response_id, &e),
            }
        }
        "meta/retire" => {
            let mob = request_mob!();
            let identity_ctx = request_identity!();
            let identity_rt = match identity_ctx {
                Some(ctx) => ctx.runtime.runtime(),
                None => return maybe_identity_not_configured(is_notification, response_id),
            };
            let identity_str = request
                .params
                .get("identity")
                .and_then(|v| v.as_str())
                .unwrap_or("");
            let target =
                match resolve_rpc_identity_control_target(&mob, identity_rt, identity_str).await {
                    Ok(target) => target,
                    Err(error) => {
                        return identity_target_error_response(is_notification, response_id, error);
                    }
                };
            let identity = target.identity.clone();
            if let Some(response) =
                rpc_stale_live_alias_error_response(identity_rt, &target, response_id.clone()).await
            {
                return if is_notification {
                    String::new()
                } else {
                    serialize_response(&response)
                };
            }
            let cleanup_handle = mob.mob_handle();
            let cleanup_identity = identity.clone();
            let include_current = !identity_rt.has_session_bridge();
            let expected_alias = crate::member_comms_id::is_reserved_generated_alias(identity_str)
                .then_some(identity_str);
            let retire_result = identity_rt
                .retire_and_cleanup_live_members_tracked(
                    &identity,
                    expected_alias,
                    move |retired_alias| async move {
                        let stale_member_ids = stale_rpc_member_ids_for_identity_with_handle(
                            &cleanup_handle,
                            cleanup_identity.as_str(),
                            retired_alias
                                .as_ref()
                                .map(crate::identity_first::AgentRuntimeId::as_str),
                            include_current,
                        )
                        .await;
                        retire_rpc_member_ids_with_handle(&cleanup_handle, stale_member_ids)
                            .await
                            .err()
                            .map(|error| {
                                serde_json::json!({
                                    "kind": "stale_member_cleanup_failed_after_identity_retire",
                                    "message": error,
                                    "identity": cleanup_identity.as_str(),
                                })
                            })
                    },
                )
                .await;
            match retire_result {
                Ok(cleanup_warning) => {
                    // Core retired the member; Meta holds no fence of
                    // its own to report.
                    console_events_of_a_served_mob(&mob)
                        .record_lifecycle(
                            identity.as_str(),
                            "identity_retired",
                            serde_json::json!({
                                "cleanup_warning": cleanup_warning.clone(),
                            }),
                        )
                        .await;
                    JsonRpcResponse {
                        jsonrpc: JSONRPC_VERSION.to_string(),
                        id: response_id,
                        result: Some(serde_json::json!({
                            "identity": identity.as_str(),
                            "cleanup_warning": cleanup_warning,
                        })),
                        error: None,
                    }
                }
                Err(e @ crate::identity_first::IdentityRuntimeError::UnknownIdentity(_)) => {
                    if rpc_live_only_fallback_allowed(&target, identity_str)
                        && let Some(live) = target.live.as_ref()
                    {
                        match retire_rpc_live_identity(&mob, live).await {
                            Ok(()) => {
                                console_events_of_a_served_mob(&mob)
                                    .record_lifecycle(
                                        live.identity.as_str(),
                                        "identity_retired",
                                        serde_json::json!({}),
                                    )
                                    .await;
                                JsonRpcResponse {
                                    jsonrpc: JSONRPC_VERSION.to_string(),
                                    id: response_id,
                                    result: Some(
                                        serde_json::json!({ "identity": live.identity.as_str() }),
                                    ),
                                    error: None,
                                }
                            }
                            Err(err) => JsonRpcResponse {
                                jsonrpc: JSONRPC_VERSION.to_string(),
                                id: response_id,
                                result: None,
                                error: Some(JsonRpcError {
                                    code: -32000,
                                    message: format!("retire failed: {err}"),
                                    data: None,
                                }),
                            },
                        }
                    } else {
                        identity_error_response(response_id, &e)
                    }
                }
                Err(e) => identity_error_response(response_id, &e),
            }
        }
        "meta/reset" => {
            let mob = request_mob!();
            let identity_ctx = request_identity!();
            let identity_reset_ctx = match identity_ctx {
                Some(ctx) => ctx,
                None => return maybe_identity_not_configured(is_notification, response_id),
            };
            let identity_rt = identity_reset_ctx.runtime.runtime();
            let identity_str = request
                .params
                .get("identity")
                .and_then(|v| v.as_str())
                .unwrap_or("");
            let target =
                match resolve_rpc_identity_control_target(&mob, identity_rt, identity_str).await {
                    Ok(target) => target,
                    Err(error) => {
                        return identity_target_error_response(is_notification, response_id, error);
                    }
                };
            let identity = target.identity.clone();
            if let Some(response) =
                rpc_stale_live_alias_error_response(identity_rt, &target, response_id.clone()).await
            {
                return if is_notification {
                    String::new()
                } else {
                    serialize_response(&response)
                };
            }
            let _registered_status = match identity_rt.status(&identity).await {
                Ok(status) => {
                    if !identity_rt.has_session_bridge() {
                        let response = rpc_reset_requires_session_bridge_response(response_id);
                        return if is_notification {
                            String::new()
                        } else {
                            serialize_response(&response)
                        };
                    }
                    status
                }
                Err(e @ crate::identity_first::IdentityRuntimeError::UnknownIdentity(_)) => {
                    if rpc_live_only_fallback_allowed(&target, identity_str)
                        && let Some(live) = target.live.as_ref()
                    {
                        let response =
                            match Box::pin(respawn_rpc_live_identity(&mob, live, "reset")).await {
                                Ok(result) => {
                                    console_events_of_a_served_mob(&mob)
                                        .record_lifecycle(
                                            live.identity.as_str(),
                                            "identity_reset",
                                            serde_json::json!({}),
                                        )
                                        .await;
                                    JsonRpcResponse {
                                        jsonrpc: JSONRPC_VERSION.to_string(),
                                        id: response_id,
                                        result: Some(result),
                                        error: None,
                                    }
                                }
                                Err(error) => JsonRpcResponse {
                                    jsonrpc: JSONRPC_VERSION.to_string(),
                                    id: response_id,
                                    result: None,
                                    error: Some(error),
                                },
                            };
                        return if is_notification {
                            String::new()
                        } else {
                            serialize_response(&response)
                        };
                    }
                    let response = identity_error_response(response_id, &e);
                    return if is_notification {
                        String::new()
                    } else {
                        serialize_response(&response)
                    };
                }
                Err(e) => {
                    let response = identity_error_response(response_id, &e);
                    return if is_notification {
                        String::new()
                    } else {
                        serialize_response(&response)
                    };
                }
            };
            identity_rt.set_reset_roster_provider_context(
                Some(identity_reset_ctx.roster_provider.clone()),
                identity_reset_ctx.mob_definition.clone(),
            );
            let reset_result = if crate::member_comms_id::is_reserved_generated_alias(identity_str)
            {
                identity_rt
                    .reset_member_alias_tracked(&identity, identity_str)
                    .await
            } else {
                identity_rt.reset_tracked(&identity).await
            };
            match reset_result {
                Ok(binding) => {
                    // Core's binding of the fresh life: a live identity
                    // runs it now; a dormant one wakes onto it later.
                    let agent_runtime_id = crate::identity_first::live_binding_runtime_id(&binding)
                        .map(|runtime_id| runtime_id.as_str().to_string());
                    // The reset's successor transition retired the previous
                    // live member, so there is no cleanup to report (as for
                    // reset_all). Keep the legacy warning field, always null,
                    // for wire compatibility, as respawn does.
                    let cleanup_warning: Option<Value> = None;
                    console_events_of_a_served_mob(&mob)
                        .record_lifecycle(
                            identity.as_str(),
                            "identity_reset",
                            serde_json::json!({
                                "generation": binding.generation().get(),
                                "cleanup_warning": cleanup_warning.clone(),
                            }),
                        )
                        .await;
                    JsonRpcResponse {
                        jsonrpc: JSONRPC_VERSION.to_string(),
                        id: response_id,
                        result: Some(serde_json::json!({
                            "identity": identity.as_str(),
                            "agent_runtime_id": agent_runtime_id,
                            "session_id": binding.session_id().map(ToString::to_string),
                            "generation": binding.generation().get(),
                            "cleanup_warning": cleanup_warning,
                        })),
                        error: None,
                    }
                }
                Err(e @ crate::identity_first::IdentityRuntimeError::UnknownIdentity(_)) => {
                    if rpc_live_only_fallback_allowed(&target, identity_str)
                        && let Some(live) = target.live.as_ref()
                    {
                        match Box::pin(respawn_rpc_live_identity(&mob, live, "reset")).await {
                            Ok(result) => {
                                console_events_of_a_served_mob(&mob)
                                    .record_lifecycle(
                                        live.identity.as_str(),
                                        "identity_reset",
                                        serde_json::json!({}),
                                    )
                                    .await;
                                JsonRpcResponse {
                                    jsonrpc: JSONRPC_VERSION.to_string(),
                                    id: response_id,
                                    result: Some(result),
                                    error: None,
                                }
                            }
                            Err(error) => JsonRpcResponse {
                                jsonrpc: JSONRPC_VERSION.to_string(),
                                id: response_id,
                                result: None,
                                error: Some(error),
                            },
                        }
                    } else {
                        identity_error_response(response_id, &e)
                    }
                }
                Err(e) => identity_error_response(response_id, &e),
            }
        }
        "meta/delete_identity" => {
            let mob = request_mob!();
            let identity_ctx = request_identity!();
            let identity_rt = match identity_ctx {
                Some(ctx) => ctx.runtime.runtime(),
                None => return maybe_identity_not_configured(is_notification, response_id),
            };
            let identity_str = request
                .params
                .get("identity")
                .and_then(|v| v.as_str())
                .unwrap_or("");
            let target =
                match resolve_rpc_identity_control_target(&mob, identity_rt, identity_str).await {
                    Ok(target) => target,
                    Err(error) => {
                        return identity_target_error_response(is_notification, response_id, error);
                    }
                };
            let identity = target.identity.clone();
            if let Some(response) =
                rpc_stale_live_alias_error_response(identity_rt, &target, response_id.clone()).await
            {
                return if is_notification {
                    String::new()
                } else {
                    serialize_response(&response)
                };
            }
            let _registered_status = match identity_rt.status(&identity).await {
                Ok(status) => status,
                Err(e @ crate::identity_first::IdentityRuntimeError::UnknownIdentity(_)) => {
                    if target.live.is_some() {
                        let response = JsonRpcResponse {
                            jsonrpc: JSONRPC_VERSION.to_string(),
                            id: response_id,
                            result: None,
                            error: Some(JsonRpcError {
                                code: -32602,
                                message: format!(
                                    "delete_identity requires durable identity: {} is live-only",
                                    identity.as_str()
                                ),
                                data: Some(serde_json::json!({
                                    "kind": "live_only_identity_delete_unsupported",
                                    "identity": identity.as_str(),
                                })),
                            }),
                        };
                        return if is_notification {
                            String::new()
                        } else {
                            serialize_response(&response)
                        };
                    }
                    let response = identity_error_response(response_id, &e);
                    return if is_notification {
                        String::new()
                    } else {
                        serialize_response(&response)
                    };
                }
                Err(e) => {
                    let response = identity_error_response(response_id, &e);
                    return if is_notification {
                        String::new()
                    } else {
                        serialize_response(&response)
                    };
                }
            };
            let cleanup_handle = mob.mob_handle();
            let cleanup_identity = identity.clone();
            let include_current = !identity_rt.has_session_bridge();
            let expected_alias = crate::member_comms_id::is_reserved_generated_alias(identity_str)
                .then_some(identity_str);
            let delete_result = identity_rt
                .delete_identity_and_cleanup_live_members_tracked(
                    &identity,
                    expected_alias,
                    move |deleted_alias| async move {
                        let stale_member_ids = stale_rpc_member_ids_for_identity_with_handle(
                            &cleanup_handle,
                            cleanup_identity.as_str(),
                            deleted_alias
                                .as_ref()
                                .map(crate::identity_first::AgentRuntimeId::as_str),
                            include_current,
                        )
                        .await;
                        retire_rpc_member_ids_with_handle(&cleanup_handle, stale_member_ids)
                            .await
                            .err()
                            .map(|error| {
                                serde_json::json!({
                                    "kind": "stale_member_cleanup_failed_after_identity_delete",
                                    "identity": cleanup_identity.as_str(),
                                    "message": error,
                                })
                            })
                    },
                )
                .await;
            match delete_result {
                Ok(cleanup_warning) => {
                    console_events_of_a_served_mob(&mob)
                        .record_lifecycle(
                            identity.as_str(),
                            "identity_deleted",
                            serde_json::json!({
                                "cleanup_warning": cleanup_warning,
                            }),
                        )
                        .await;
                    JsonRpcResponse {
                        jsonrpc: JSONRPC_VERSION.to_string(),
                        id: response_id,
                        result: Some(serde_json::json!({
                            "identity": identity.as_str(),
                            "cleanup_warning": cleanup_warning,
                        })),
                        error: None,
                    }
                }
                Err(e) => identity_error_response(response_id, &e),
            }
        }
        "meta/wait_for_completion" => {
            let mob = request_mob!();
            let identity_ctx = request_identity!();
            // Server-side completion wait (#468): resolves when the identity's
            // completion cursor moves past `after` (or, with no `after`,
            // counts one completed turn), woken by the runtime's typed
            // completion and identity-table change signal. Nothing polls, and
            // the member session is never touched. `timeout_ms` is the
            // caller's deadline; reaching it is the typed `timed_out` outcome.
            let identity_rt = match identity_ctx {
                Some(ctx) => ctx.runtime.runtime(),
                None => return maybe_identity_not_configured(is_notification, response_id),
            };
            let wait_timeout = match rpc_wait_timeout(&request.params) {
                Ok(wait_timeout) => wait_timeout,
                Err(message) => {
                    return maybe_error_response(is_notification, response_id, -32602, message);
                }
            };
            let after = match request.params.get("after") {
                None | Some(Value::Null) => None,
                Some(value) => {
                    match serde_json::from_value::<crate::identity_first::CompletionCursor>(
                        value.clone(),
                    ) {
                        Ok(cursor) => Some(cursor),
                        Err(err) => {
                            return maybe_error_response(
                                is_notification,
                                response_id,
                                -32602,
                                format!("invalid after cursor: {err}"),
                            );
                        }
                    }
                }
            };
            let identity_str = request
                .params
                .get("identity")
                .and_then(|v| v.as_str())
                .unwrap_or("");
            let target =
                match resolve_rpc_identity_control_target(&mob, identity_rt, identity_str).await {
                    Ok(target) => target,
                    Err(error) => {
                        return identity_target_error_response(is_notification, response_id, error);
                    }
                };
            let identity = target.identity.clone();
            if let Some(response) =
                rpc_stale_live_alias_error_response(identity_rt, &target, response_id.clone()).await
            {
                return if is_notification {
                    String::new()
                } else {
                    serialize_response(&response)
                };
            }
            let registered = match identity_rt.status(&identity).await {
                Ok(_) => true,
                Err(crate::identity_first::IdentityRuntimeError::UnknownIdentity(_)) => false,
                Err(e) => {
                    return if is_notification {
                        String::new()
                    } else {
                        serialize_response(&identity_error_response(response_id, &e))
                    };
                }
            };
            if !registered && target.live.is_some() {
                // A raw live alias: no identity authority tracks its turns,
                // so there is nothing to wait on. Null, never a fabricated
                // zero cursor.
                JsonRpcResponse {
                    jsonrpc: JSONRPC_VERSION.to_string(),
                    id: response_id,
                    result: Some(serde_json::json!({
                        "identity": identity.as_str(),
                        "outcome": "untracked",
                        "completion_cursor": Value::Null,
                    })),
                    error: None,
                }
            } else if !registered && after.is_some() {
                // A baseline names an incarnation of a registered identity.
                // (A readiness wait, with no baseline, may start before its
                // identity materializes.)
                identity_error_response(
                    response_id,
                    &crate::identity_first::IdentityRuntimeError::UnknownIdentity(identity),
                )
            } else {
                let wait = identity_rt
                    .await_completion(&identity, after, wait_timeout)
                    .await;
                let (outcome, cursor) = (wait.wire_str(), wait.cursor());
                JsonRpcResponse {
                    jsonrpc: JSONRPC_VERSION.to_string(),
                    id: response_id,
                    result: Some(serde_json::json!({
                        "identity": identity.as_str(),
                        "outcome": outcome,
                        "completion_cursor": completion_cursor_json(cursor),
                    })),
                    error: None,
                }
            }
        }
        "meta/completion_cursor" => {
            let mob = request_mob!();
            let identity_ctx = request_identity!();
            // Cursor-only completion read for pollers (#468). It reads the
            // identity's in-memory completion cursor and lifecycle entry and
            // never touches the member session: unlike inspect_identity, it
            // sends no execution snapshot to the member's session task, so a
            // tight completion poll cannot hold a staged run.
            let identity_rt = match identity_ctx {
                Some(ctx) => ctx.runtime.runtime(),
                None => return maybe_identity_not_configured(is_notification, response_id),
            };
            let identity_str = request
                .params
                .get("identity")
                .and_then(|v| v.as_str())
                .unwrap_or("");
            let target =
                match resolve_rpc_identity_control_target(&mob, identity_rt, identity_str).await {
                    Ok(target) => target,
                    Err(error) => {
                        return identity_target_error_response(is_notification, response_id, error);
                    }
                };
            let identity = target.identity.clone();
            if let Some(response) =
                rpc_stale_live_alias_error_response(identity_rt, &target, response_id.clone()).await
            {
                return if is_notification {
                    String::new()
                } else {
                    serialize_response(&response)
                };
            }
            match identity_rt.status(&identity).await {
                Ok(status) => JsonRpcResponse {
                    jsonrpc: JSONRPC_VERSION.to_string(),
                    id: response_id,
                    result: Some(serde_json::json!({
                        "identity": identity.as_str(),
                        "state": identity_lifecycle_state_json(status.state),
                        "completion_cursor": completion_cursor_json(
                            identity_rt.completion_cursor(&identity).await,
                        ),
                    })),
                    error: None,
                },
                // Raw live aliases are not identity-first owned, so no
                // identity authority tracks their completions: null, as on
                // inspect_identity, never a fabricated zero.
                Err(crate::identity_first::IdentityRuntimeError::UnknownIdentity(_))
                    if target.live.is_some() =>
                {
                    JsonRpcResponse {
                        jsonrpc: JSONRPC_VERSION.to_string(),
                        id: response_id,
                        result: Some(serde_json::json!({
                            "identity": identity.as_str(),
                            "state": Value::Null,
                            "completion_cursor": Value::Null,
                        })),
                        error: None,
                    }
                }
                Err(e) => identity_error_response(response_id, &e),
            }
        }
        "meta/inspect_identity" => {
            let mob = request_mob!();
            let identity_ctx = request_identity!();
            let identity_rt = match identity_ctx {
                Some(ctx) => ctx.runtime.runtime(),
                None => return maybe_identity_not_configured(is_notification, response_id),
            };
            let identity_str = request
                .params
                .get("identity")
                .and_then(|v| v.as_str())
                .unwrap_or("");
            let target =
                match resolve_rpc_identity_control_target(&mob, identity_rt, identity_str).await {
                    Ok(target) => target,
                    Err(error) => {
                        return identity_target_error_response(is_notification, response_id, error);
                    }
                };
            let identity = target.identity.clone();
            let status = identity_rt.status(&identity).await;
            let completion_cursor = identity_rt.completion_cursor(&identity).await;
            if let Some(response) =
                rpc_stale_live_alias_error_response(identity_rt, &target, response_id.clone()).await
            {
                return if is_notification {
                    String::new()
                } else {
                    serialize_response(&response)
                };
            }
            match identity_rt.inspect(&identity).await {
                Ok(inspection) => {
                    let status = status.ok();
                    let mut result = serde_json::json!({
                            "identity": identity.as_str(),
                            "state": status.as_ref().map(|status| identity_lifecycle_state_json(status.state)),
                            "profile": status.as_ref().and_then(|status| status.profile.as_ref().map(meerkat_mob::ProfileName::as_str)),
                            "addressability": status.as_ref().map(|status| addressability_json(status.addressability)),
                            "display_name": status.as_ref().and_then(|status| status.display_name.as_ref().map(super::identity_first::DisplayName::as_str)),
                            "labels": status.as_ref().map(|status| status.labels.clone()).unwrap_or_default(),
                            "agent_runtime_id": status.as_ref().and_then(|status| status.agent_runtime_id.as_ref().map(super::identity_first::AgentRuntimeId::as_str)),
                            "session_id": status.as_ref().and_then(|status| status.session_id.as_ref().map(ToString::to_string)),
                            "generation": status.as_ref().and_then(|status| status.generation.map(meerkat_mob::Generation::get)),
                            "intent_managed": status.as_ref().is_some_and(|status| status.intent_managed),
                            "output_preview": inspection.output_preview,
                            // Typed (meerkat 0.8.45): why `output_preview`
                            // is not an observation. Null when it is one.
                            "preview_unavailable": inspection.preview_unavailable,
                            "is_final": inspection.is_final,
                            "peer_reachable_count": inspection.peer_reachable_count,
                            // Completion identity. `output_preview` cannot
                            // answer "did a new turn finish?" — two turns may
                            // emit identical text — so pollers compare this
                            // against the baseline their send/dispatch
                            // returned.
                            "completion_cursor": completion_cursor_json(completion_cursor),
                    });
                    if let Some(status) = status.as_ref() {
                        insert_identity_status_extras(&mut result, status);
                    }
                    JsonRpcResponse {
                        jsonrpc: JSONRPC_VERSION.to_string(),
                        id: response_id,
                        result: Some(result),
                        error: None,
                    }
                }
                Err(e @ crate::identity_first::IdentityRuntimeError::UnknownIdentity(_)) => {
                    if let Some(live) = target.live.as_ref() {
                        JsonRpcResponse {
                            jsonrpc: JSONRPC_VERSION.to_string(),
                            id: response_id,
                            result: Some(rpc_live_identity_inspect_json(&mob, live).await),
                            error: None,
                        }
                    } else {
                        identity_error_response(response_id, &e)
                    }
                }
                Err(e) => identity_error_response(response_id, &e),
            }
        }
        "meta/member_activate_instruction" => {
            let mob = request_mob!();
            let identity_ctx = request_identity!();
            let ctx = match identity_ctx {
                Some(ctx) => ctx,
                None => return maybe_identity_not_configured(is_notification, response_id),
            };
            Box::pin(operator_methods::handle_member_activate_instruction(
                &mob,
                ctx,
                &request.params,
                response_id,
            ))
            .await
        }
        "meta/member_instruction_activations" => {
            let mob = request_mob!();
            let identity_ctx = request_identity!();
            let ctx = match identity_ctx {
                Some(ctx) => ctx,
                None => return maybe_identity_not_configured(is_notification, response_id),
            };
            Box::pin(operator_methods::handle_member_instruction_activations(
                &mob,
                ctx,
                &request.params,
                response_id,
            ))
            .await
        }
        // The gateway mob's operator instructions (host verbs, listed with an
        // identity runtime): a member target names a Meta identity.
        "meta/set_instruction" => {
            let mob = request_mob!();
            let identity_ctx = request_identity!();
            let ctx = match identity_ctx {
                Some(ctx) => ctx,
                None => return maybe_identity_not_configured(is_notification, response_id),
            };
            Box::pin(operator_methods::handle_set_instruction(
                &mob,
                ctx,
                &request.params,
                response_id,
            ))
            .await
        }
        "meta/revoke_instruction" => {
            let mob = request_mob!();
            let identity_ctx = request_identity!();
            if identity_ctx.is_none() {
                return maybe_identity_not_configured(is_notification, response_id);
            }
            Box::pin(operator_methods::handle_revoke_instruction(
                &mob,
                &request.params,
                response_id,
            ))
            .await
        }
        "meta/instruction_status" => {
            let mob = request_mob!();
            let identity_ctx = request_identity!();
            let ctx = match identity_ctx {
                Some(ctx) => ctx,
                None => return maybe_identity_not_configured(is_notification, response_id),
            };
            Box::pin(operator_methods::handle_instruction_status(
                &mob,
                ctx,
                &request.params,
                response_id,
            ))
            .await
        }
        "meta/compact_member" => {
            let mob = request_mob!();
            let identity_ctx = request_identity!();
            let ctx = match identity_ctx {
                Some(ctx) => ctx,
                None => return maybe_identity_not_configured(is_notification, response_id),
            };
            Box::pin(operator_methods::handle_compact_member(
                &mob,
                ctx,
                &request.params,
                response_id,
            ))
            .await
        }
        "meta/bound_member_transcript" => {
            let mob = request_mob!();
            let identity_ctx = request_identity!();
            let ctx = match identity_ctx {
                Some(ctx) => ctx,
                None => return maybe_identity_not_configured(is_notification, response_id),
            };
            Box::pin(operator_methods::handle_bound_member_transcript(
                &mob,
                ctx,
                &request.params,
                response_id,
            ))
            .await
        }
        "meta/prune_member_system_rows" => {
            let mob = request_mob!();
            let identity_ctx = request_identity!();
            let ctx = match identity_ctx {
                Some(ctx) => ctx,
                None => return maybe_identity_not_configured(is_notification, response_id),
            };
            Box::pin(operator_methods::handle_prune_member_system_rows(
                &mob,
                ctx,
                &request.params,
                response_id,
            ))
            .await
        }
        "meta/reconcile_identity" => {
            let identity_ctx = request_identity!();
            let ctx = match identity_ctx {
                Some(ctx) => ctx,
                None => return maybe_identity_not_configured(is_notification, response_id),
            };
            // The attached runtime context owns the bootstrap policy. Reuse it
            // so lazy deployments never turn an ordinary reconcile into an
            // eager fleet hydration. The fallback preserves tests/embedders
            // that construct the public RPC context without attaching it.
            let mob = request_mob!();
            let reconciled = match mob.refresh_desired_topology().await {
                Ok(Some(result)) => Ok(result),
                Ok(None) => {
                    let roster_specs = match crate::identity_first::contracts::taken_roster(
                        ctx.roster_provider.as_ref(),
                        &crate::identity_first::RosterContext {
                            mob_definition: ctx.mob_definition.clone(),
                            previous_identities: Vec::new(),
                        },
                    )
                    .await
                    {
                        Ok(specs) => specs,
                        Err(e) => {
                            return maybe_error_response(
                                is_notification,
                                response_id,
                                -32603,
                                format!("roster provider failed: {e}"),
                            );
                        }
                    };
                    ctx.runtime
                        .runtime()
                        .restore_flow_tracked(
                            roster_specs,
                            ctx.topology_provider.clone(),
                            ctx.customizer.clone(),
                        )
                        .await
                }
                Err(error) => Err(error),
            };
            match reconciled {
                Ok(result) => {
                    let outcomes: serde_json::Map<String, Value> = result
                        .outcomes
                        .iter()
                        .map(|(id, outcome)| {
                            let val = match outcome {
                                // `replaced_session_id` stays on the wire, never
                                // set: Meta starts no fresh session in place of
                                // one Core holds no durable copy of.
                                crate::identity_first::RestoreOutcome::Created {
                                    binding, ..
                                } => {
                                    serde_json::json!({
                                        "outcome": "created",
                                        "identity": id.as_str(),
                                        "agent_runtime_id": binding.agent_runtime_id.as_str(),
                                        "session_id": binding.session_id.as_ref().map(ToString::to_string),
                                        "replaced_session_id": Value::Null,
                                    })
                                }
                                crate::identity_first::RestoreOutcome::Dormant { .. } => {
                                    serde_json::json!({
                                        "outcome": "dormant",
                                        "identity": id.as_str(),
                                    })
                                }
                                crate::identity_first::RestoreOutcome::Resumed {
                                    binding, ..
                                } => {
                                    serde_json::json!({
                                        "outcome": "resumed",
                                        "identity": id.as_str(),
                                        "agent_runtime_id": binding.agent_runtime_id.as_str(),
                                        "session_id": binding.session_id.as_ref().map(ToString::to_string),
                                    })
                                }
                                crate::identity_first::RestoreOutcome::Refused(error) => {
                                    serde_json::json!({
                                        "outcome": "refused",
                                        "identity": id.as_str(),
                                        "error": {
                                            "code": identity_error_code(error),
                                            "message": error.to_string(),
                                            "data": error.structured_data(),
                                        },
                                    })
                                }
                            };
                            (id.to_string(), val)
                        })
                        .collect();
                    JsonRpcResponse {
                        jsonrpc: JSONRPC_VERSION.to_string(),
                        id: response_id,
                        result: Some(serde_json::json!({
                            "outcomes": outcomes,
                            "managed_edges": result.managed_edges.len(),
                        })),
                        error: None,
                    }
                }
                Err(e) => identity_error_response(response_id, &e),
            }
        }
        // A candidate launch calls no loaded module: a module call is opaque
        // and can act, as a tool call can.
        method if is_stdio_module_method(method) => {
            if !speaks_for_composition {
                return if is_notification {
                    String::new()
                } else {
                    serialize_response(&candidate_launch_refused(method, response_id))
                };
            }
            let module_id = method
                .split('/')
                .next()
                .map(ToString::to_string)
                .unwrap_or_default();
            let route = runtime
                .route_module_call(
                    &ModuleRouteRequest {
                        module_id: module_id.clone(),
                        method: method.to_string(),
                        params: request.params,
                    },
                    timeout,
                )
                .await;
            match route {
                Ok(response) => JsonRpcResponse {
                    jsonrpc: JSONRPC_VERSION.to_string(),
                    id: response_id,
                    result: Some(serde_json::json!({
                        "module_id": response.module_id,
                        "method": response.method,
                        "payload": response.payload
                    })),
                    error: None,
                },
                Err(ModuleRouteError::UnloadedModule(module_id)) => JsonRpcResponse {
                    jsonrpc: JSONRPC_VERSION.to_string(),
                    id: response_id,
                    result: None,
                    error: Some(JsonRpcError {
                        code: -32601,
                        message: format!("Module '{module_id}' not loaded"),
                        data: None,
                    }),
                },
                Err(err) => JsonRpcResponse {
                    jsonrpc: JSONRPC_VERSION.to_string(),
                    id: response_id,
                    result: None,
                    error: Some(JsonRpcError {
                        code: -32000,
                        message: format!("Module route failed: {err:?}"),
                        data: None,
                    }),
                },
            }
        }
        method if is_stdio_live_method(method) => {
            let mob = request_mob!();
            let identity_ctx = request_identity!();
            // A raw `session_id` names no mob, and the launch's session
            // service holds the sessions of every mob of the host. The
            // session's stored member binding names the member's mob, and
            // the mob set's records say whether that mob is in the reach of
            // a mob the host hosts beside the launch mob. Such a session is
            // refused here as a request that names the hosted mob is,
            // before the live handler sees it. The launch mob's members,
            // and the members of the mobs they created, are served as
            // before.
            let another_mobs_session = if live.is_some() {
                let hosted_beside = match mob_addressing::mob_of_a_raw_live_session(
                    mob.mob_runtime().session_service(),
                    &launch_mob,
                    &request.params,
                )
                .await
                {
                    Ok(None) => Ok(None),
                    Ok(Some(bound_to)) => {
                        runtime
                            .mob_hosting(&meerkat_mob::MobId::from(bound_to))
                            .await
                    }
                    Err(error) => Err(error),
                };
                match hosted_beside {
                    Ok(None) => None,
                    Ok(Some(hosted_mob)) => {
                        let mut error = mob_addressing::foreign_mob_target(
                            hosted_mob.as_str(),
                            launch_mob.as_str(),
                        );
                        error.message = format!(
                            "mob '{}' is hosted on this gateway, but {method} serves the launch \
                             mob '{}' only",
                            hosted_mob.as_str(),
                            launch_mob.as_str()
                        );
                        if let Some(data) = error.data.as_mut().and_then(Value::as_object_mut) {
                            data.insert("hosted".to_string(), Value::Bool(true));
                        }
                        Some(error)
                    }
                    // Not decided: not served on a judgement that could not
                    // be made.
                    Err(error) => Some(JsonRpcError {
                        code: -32000,
                        message: format!("live target resolution failed: {error}"),
                        data: None,
                    }),
                }
            } else {
                None
            };
            // A gateway with no live handler answers every live method of a
            // mob it serves with the typed `live_unavailable` refusal.
            let response = match live {
                None => crate::live_wiring::live_unavailable_response(response_id),
                Some(_) if another_mobs_session.is_some() => JsonRpcResponse {
                    jsonrpc: JSONRPC_VERSION.to_string(),
                    id: response_id,
                    result: None,
                    error: another_mobs_session,
                },
                Some(live) => {
                    let params = request.params.clone();
                    let member_alias = live_member_alias(&params);
                    let identity_runtime = identity_ctx
                        .map(|context| context.runtime.runtime())
                        .or_else(|| mob.identity_runtime_ref());
                    let authority_target = if let Some(alias) = member_alias.as_deref()
                        && let Some(identity_runtime) = identity_runtime
                    {
                        identity_runtime.member_alias_lifecycle_target(alias).await
                    } else {
                        Ok(None)
                    };
                    match authority_target {
                        Err(error) => identity_error_response(response_id, &error),
                        Ok(None)
                            if member_alias.as_deref().is_some_and(
                                crate::member_comms_id::is_reserved_generated_alias,
                            ) =>
                        {
                            JsonRpcResponse {
                                jsonrpc: JSONRPC_VERSION.to_string(),
                                id: response_id,
                                result: None,
                                error: Some(JsonRpcError {
                                    code: -32000,
                                    message: format!(
                                        "generated live target requires current identity authority: {}",
                                        member_alias.as_deref().unwrap_or_default()
                                    ),
                                    data: None,
                                }),
                            }
                        }
                        Ok(Some(target)) => {
                            let canonical_target_identity = target.durable_identity().to_string();
                            let handle = mob.mob_handle();
                            let identity_runtime = identity_runtime.cloned();
                            let live = live.clone();
                            let method = method.to_string();
                            let operation_response_id = response_id.clone();
                            // The tracked operation runs on a task of its
                            // own: carry the request's delivery slot to it,
                            // so the custody of the handler's response
                            // reaches the gateway's writer.
                            #[cfg(feature = "openai-live")]
                            let delivery =
                                crate::live_wiring::CarriedLiveRpcResponseDelivery::current();
                            match crate::identity_first::IdentityRuntime::run_member_alias_targets_operation_tracked(
                            vec![target],
                            move || async move {
                                let session = resolve_live_target(
                                    &handle,
                                    identity_runtime.as_ref(),
                                    true,
                                    &params,
                                )
                                .await?;
                                let dispatch = live.dispatch(
                                    crate::live_wiring::LiveSurfaceAuthority::host_trusted_stdio(),
                                    session,
                                    Some(canonical_target_identity),
                                    method,
                                    params,
                                    operation_response_id,
                                );
                                #[cfg(feature = "openai-live")]
                                let dispatch = delivery.scope(dispatch);
                                Ok(dispatch.await)
                            },
                        )
                        .await
                        {
                            Ok(response) => response,
                            Err(error) => identity_error_response(response_id, &error),
                        }
                        }
                        Ok(None) => {
                            match resolve_live_target(&mob.mob_handle(), None, false, &params).await
                        {
                            Ok(session) => {
                                live.dispatch(
                                    crate::live_wiring::LiveSurfaceAuthority::host_trusted_stdio(),
                                    session,
                                    None,
                                    method.to_string(),
                                    params,
                                    response_id,
                                )
                                .await
                            }
                            Err(error) => JsonRpcResponse {
                                jsonrpc: JSONRPC_VERSION.to_string(),
                                id: response_id,
                                result: None,
                                error: Some(JsonRpcError {
                                    code: -32000,
                                    message: format!("live target resolution failed: {error}"),
                                    data: None,
                                }),
                            },
                        }
                        }
                    }
                }
            };
            stdio_live_answer(response).await
        }
        method if crate::mob_announcements::rpc::is_announcement_method(method) => {
            let service = runtime.mob_announcements();
            // The family is the host's: it resolves the mob a method of its
            // own names, and a method that names none is for the mob the
            // request names: the launch mob when the request names none.
            // The id is the one this dispatch judged, which resolves no mob.
            let own_mob = crate::mob_announcements::MobId::new(served_mob.to_string())
                .map_err(|error| JsonRpcError::new(-32000, error.to_string()));
            let outcome = match own_mob {
                Ok(own_mob) => {
                    crate::mob_announcements::rpc::handle_announcement_method(
                        service.as_ref(),
                        &own_mob,
                        method,
                        &request.params,
                    )
                    .await
                }
                Err(error) => Err(error),
            };
            match outcome {
                Ok(result) => JsonRpcResponse {
                    jsonrpc: JSONRPC_VERSION.to_string(),
                    id: response_id,
                    result: Some(result),
                    error: None,
                },
                Err(error) => JsonRpcResponse {
                    jsonrpc: JSONRPC_VERSION.to_string(),
                    id: response_id,
                    result: None,
                    error: Some(error),
                },
            }
        }
        method if mob_hosting::is_mob_hosting_method(method) => {
            // The family is the host's: it reads and changes the mobs of
            // the host's mob set and resolves no mob. A method of it that
            // acts on one mob reads its own `mob_id`.
            match mob_hosting::handle_mob_hosting_method(
                &runtime.mob_resolver(),
                mob_addressing::MobRefusalDoor::Host,
                method,
                &request.params,
            )
            .await
            {
                Ok(result) => JsonRpcResponse {
                    jsonrpc: JSONRPC_VERSION.to_string(),
                    id: response_id,
                    result: Some(result),
                    error: None,
                },
                Err(error) => JsonRpcResponse {
                    jsonrpc: JSONRPC_VERSION.to_string(),
                    id: response_id,
                    result: None,
                    error: Some(error),
                },
            }
        }
        // The host's declarations of the register's host facts act on the
        // mob the request names, through the host's one record of them. The
        // register is kept in the mob's WorkGraph: where the mob has none,
        // these methods answer as the WorkGraph's own do.
        method if work_register_methods::is_work_register_host_method(method) => {
            let mob = request_mob!();
            let served = if mob.workgraph_service().is_some() {
                work_register_methods::handle_work_register_host_method(
                    &runtime.work_register_declarations(),
                    &mob.mob_handle(),
                    method,
                    &request.params,
                )
                .await
            } else {
                Err(workgraph_methods::workgraph_unavailable_error())
            };
            match served {
                Ok(result) => JsonRpcResponse {
                    jsonrpc: JSONRPC_VERSION.to_string(),
                    id: response_id,
                    result: Some(result),
                    error: None,
                },
                Err(error) => JsonRpcResponse {
                    jsonrpc: JSONRPC_VERSION.to_string(),
                    id: response_id,
                    result: None,
                    error: Some(error),
                },
            }
        }
        // The exchange is the host's own, one for all its mobs: its doors
        // address no mob, and this is the host's door.
        method if work_order_exchange_methods::is_exchange_method(method) => {
            match work_order_exchange_methods::handle_exchange_method(
                runtime.work_order_host(),
                true,
                method,
                &request.params,
            )
            .await
            {
                Ok(result) => JsonRpcResponse {
                    jsonrpc: JSONRPC_VERSION.to_string(),
                    id: response_id,
                    result: Some(result),
                    error: None,
                },
                Err(error) => JsonRpcResponse {
                    jsonrpc: JSONRPC_VERSION.to_string(),
                    id: response_id,
                    result: None,
                    error: Some(error),
                },
            }
        }
        // The order doors act on the mob the request names, as the caller,
        // with the host's answers about an offer's acceptor.
        method if work_order_methods::is_work_order_method(method) => {
            let mob = request_mob!();
            let service = mob.workgraph_service();
            let admission = mob.workgraph_admission();
            let facts = runtime.work_order_host_facts(mob.mob_handle());
            match work_order_methods::handle_work_order_method(
                service.as_ref(),
                &admission,
                Some(facts),
                Some(runtime.work_order_host()),
                workgraph_methods::WorkgraphSurface::HostStdin,
                method,
                &request.params,
            )
            .await
            {
                Ok(result) => JsonRpcResponse {
                    jsonrpc: JSONRPC_VERSION.to_string(),
                    id: response_id,
                    result: Some(result),
                    error: None,
                },
                Err(error) => JsonRpcResponse {
                    jsonrpc: JSONRPC_VERSION.to_string(),
                    id: response_id,
                    result: None,
                    error: Some(error),
                },
            }
        }
        // This arm stays after the arms of the register's host methods, the
        // exchange and the order doors: the WorkGraph family is told by the
        // prefix `meta/workgraph/`, which their names share, so an arm of
        // theirs placed after this one would never be reached.
        method if workgraph_methods::is_workgraph_method(method) => {
            let mob = request_mob!();
            let service = mob.workgraph_service();
            let admission = mob.workgraph_admission();
            // The stdin surface is host-trusted; no wire principal exists to
            // promote into goal/confirm.
            match workgraph_methods::handle_workgraph_method(
                service.as_ref(),
                &admission,
                workgraph_methods::WorkgraphSurface::HostStdin,
                method,
                &request.params,
            )
            .await
            {
                Ok(result) => JsonRpcResponse {
                    jsonrpc: JSONRPC_VERSION.to_string(),
                    id: response_id,
                    result: Some(result),
                    error: None,
                },
                Err(error) => JsonRpcResponse {
                    jsonrpc: JSONRPC_VERSION.to_string(),
                    id: response_id,
                    result: None,
                    error: Some(error),
                },
            }
        }
        _ => JsonRpcResponse {
            jsonrpc: JSONRPC_VERSION.to_string(),
            id: response_id,
            result: None,
            error: Some(JsonRpcError {
                code: -32601,
                message: "Method not found".to_string(),
                data: None,
            }),
        },
    };
    if is_notification {
        String::new()
    } else {
        serialize_response(&response)
    }
}

fn build_models_catalog_result() -> Value {
    let entries: Vec<Value> = meerkat_models::catalog()
        .iter()
        .filter_map(|e| {
            let mut val = serde_json::to_value(e).ok()?;
            if let Some(provider) = meerkat_core::Provider::parse_strict(e.provider)
                && let Some(profile) = meerkat_models::profile_for(provider, e.id)
                && let Ok(p) = serde_json::to_value(&profile)
            {
                val["profile"] = p;
            }
            Some(val)
        })
        .collect();
    let defaults: Vec<Value> = meerkat_models::provider_defaults()
        .iter()
        .filter_map(|d| serde_json::to_value(d).ok())
        .collect();
    serde_json::json!({
        "models": entries,
        "provider_defaults": defaults,
    })
}

#[derive(Debug, Clone)]
pub(crate) struct RpcLiveIdentityAlias {
    pub(crate) identity: crate::identity_first::AgentIdentity,
    pub(crate) runtime_member_id: String,
    pub(crate) member: meerkat_mob::runtime::MobMemberListEntry,
    pub(crate) session_id: Option<String>,
}

#[derive(Debug, Clone)]
pub(crate) struct RpcIdentityControlTarget {
    pub(crate) identity: crate::identity_first::AgentIdentity,
    pub(crate) live: Option<RpcLiveIdentityAlias>,
    /// True when resolution observed this identity in the durable runtime.
    /// Live-only fallback must never be used after a later `UnknownIdentity`
    /// in this case: that transition means a concurrent delete won the race.
    pub(crate) was_registered: bool,
}

/// Whether an `UnknownIdentity` observed after target resolution may use the
/// legacy live-member compatibility path. Once durable ownership was seen,
/// a later miss means a concurrent delete won and must remain authoritative.
/// Generated `rt:*` names are never raw/live-only identities.
fn rpc_live_only_fallback_allowed(
    target: &RpcIdentityControlTarget,
    requested_identity: &str,
) -> bool {
    !target.was_registered
        && !crate::member_comms_id::is_reserved_generated_alias(requested_identity)
        && target.live.as_ref().is_some_and(|live| {
            // Resolution can race an identity delete after the durable entry
            // is removed but before its generated member is retired. Never
            // reinterpret such an identity-owned generation as a legacy raw
            // member, even when the request used the durable identity name.
            !crate::member_comms_id::is_reserved_generated_alias(&live.runtime_member_id)
        })
}

fn rpc_live_identity_alias_member_visible(
    member: &meerkat_mob::runtime::MobMemberListEntry,
) -> bool {
    rpc_live_identity_alias_visible(member.role.as_str(), &member.labels)
}

fn rpc_live_identity_alias_visible(
    member_role: &str,
    labels: &std::collections::BTreeMap<String, String>,
) -> bool {
    let projected_role = labels
        .get("role")
        .map(String::as_str)
        .unwrap_or(member_role);
    !is_implicit_delegate_member(member_role, labels)
        && !is_implicit_delegate_member(projected_role, labels)
}

/// Whether the stdio surface shows an identity, judged by its status: the
/// rule its live aliases follow, asked with the identity's profile and its
/// declared labels. A declaration does not say which mob an identity is of,
/// so a declared `source_mob_id` label is left out, as the console's records
/// of a status leave it out.
fn rpc_identity_status_visible(status: &crate::identity_first::IdentityStatus) -> bool {
    let profile = status
        .profile
        .as_ref()
        .map(meerkat_mob::ProfileName::as_str)
        .unwrap_or_default();
    let mut labels = status.labels.clone();
    labels.remove("source_mob_id");
    rpc_live_identity_alias_visible(profile, &labels)
}

impl TryFrom<crate::identity_control_target::LiveIdentityMember> for RpcLiveIdentityAlias {
    type Error = String;

    fn try_from(
        live: crate::identity_control_target::LiveIdentityMember,
    ) -> Result<Self, Self::Error> {
        let identity = crate::identity_first::AgentIdentity::parse(&live.identity)
            .map_err(|error| format!("invalid projected identity {}: {error}", live.identity))?;
        Ok(Self {
            identity,
            runtime_member_id: live.runtime_member_id,
            member: live.member,
            session_id: live.session_id,
        })
    }
}

/// Why a stdio identity-control target did not resolve.
#[derive(Debug)]
pub(crate) enum RpcIdentityTargetError {
    /// The request names no valid target. Answered `-32602 invalid
    /// identity: <detail>`, with the typed data `error_response` derives
    /// from the detail.
    Invalid(String),
    /// A generated runtime id of an identity the identity runtime still
    /// knows, but not its binding: answered with the typed stale-binding
    /// refusal (see [`rpc_stale_generated_alias_error`]).
    StaleRuntimeBinding(Box<JsonRpcError>),
    /// A generated runtime id of an identity whose binding could not be
    /// read: answered with the identity runtime's typed, retryable refusal
    /// (`-32052`), never as an unknown id or as a stale one.
    BindingUnreadable(Box<JsonRpcError>),
}

impl std::fmt::Display for RpcIdentityTargetError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Invalid(detail) => formatter.write_str(detail),
            Self::StaleRuntimeBinding(error) | Self::BindingUnreadable(error) => {
                formatter.write_str(&error.message)
            }
        }
    }
}

impl std::error::Error for RpcIdentityTargetError {}

impl RpcIdentityTargetError {
    fn into_response(self, response_id: Value) -> JsonRpcResponse {
        match self {
            Self::Invalid(detail) => JsonRpcResponse {
                jsonrpc: JSONRPC_VERSION.to_string(),
                id: response_id,
                result: None,
                error: Some(JsonRpcError {
                    code: -32602,
                    message: format!("invalid identity: {detail}"),
                    data: None,
                }),
            },
            Self::StaleRuntimeBinding(error) | Self::BindingUnreadable(error) => JsonRpcResponse {
                jsonrpc: JSONRPC_VERSION.to_string(),
                id: response_id,
                result: None,
                error: Some(*error),
            },
        }
    }
}

/// The response to a stdio identity-control target that did not resolve.
fn identity_target_error_response(
    is_notification: bool,
    response_id: Value,
    error: RpcIdentityTargetError,
) -> String {
    match error {
        RpcIdentityTargetError::Invalid(detail) => maybe_error_response(
            is_notification,
            response_id,
            -32602,
            format!("invalid identity: {detail}"),
        ),
        typed @ (RpcIdentityTargetError::StaleRuntimeBinding(_)
        | RpcIdentityTargetError::BindingUnreadable(_)) => {
            if is_notification {
                String::new()
            } else {
                serialize_response(&typed.into_response(response_id))
            }
        }
    }
}

/// The refusal of a generated runtime id the shared resolver left
/// unresolved: no identity is bound to it and no live member carries it.
/// When it names an identity the identity runtime still knows, that
/// identity's binding moved on (a reset published a new generation and
/// rebound its one roster row), so it answers the typed stale-binding
/// refusal the member methods give for the same id, naming the registered
/// binding. An identity the identity runtime does not know keeps "runtime
/// identity not found" (`None`). A binding that cannot be read answers the
/// read's typed, retryable refusal.
async fn rpc_stale_generated_alias_error(
    identity_rt: &crate::identity_first::IdentityRuntime,
    alias: &str,
) -> Option<RpcIdentityTargetError> {
    let identity = mob_methods::identity_from_runtime_alias(alias)?;
    let status = match identity_rt.status(&identity).await {
        Ok(status) => status,
        Err(crate::identity_first::IdentityRuntimeError::UnknownIdentity(_)) => return None,
        Err(error) => {
            return Some(RpcIdentityTargetError::BindingUnreadable(Box::new(
                identity_json_rpc_error(&error),
            )));
        }
    };
    // A stale id names the registered binding only of an identity the
    // stdio surface shows, by the rule its live aliases follow.
    if !rpc_identity_status_visible(&status) {
        return Some(RpcIdentityTargetError::Invalid(format!(
            "identity hidden by policy: {alias}"
        )));
    }
    let registered = status
        .agent_runtime_id
        .as_ref()
        .map(crate::identity_first::AgentRuntimeId::as_str);
    if registered == Some(alias) {
        return None;
    }
    Some(RpcIdentityTargetError::StaleRuntimeBinding(Box::new(
        crate::identity_control_target::stale_identity_runtime_binding_error(
            "",
            &identity,
            Some(&status),
            alias,
            None,
        ),
    )))
}

async fn resolve_rpc_identity_control_target(
    mob: &MobEntryRef<'_>,
    identity_rt: &crate::identity_first::IdentityRuntime,
    requested_identity: &str,
) -> Result<RpcIdentityControlTarget, RpcIdentityTargetError> {
    resolve_rpc_identity_control_target_with_handle(
        &mob.mob_handle(),
        identity_rt,
        requested_identity,
    )
    .await
}

pub(crate) async fn resolve_rpc_identity_control_target_with_handle(
    handle: &meerkat_mob::MobHandle,
    identity_rt: &crate::identity_first::IdentityRuntime,
    requested_identity: &str,
) -> Result<RpcIdentityControlTarget, RpcIdentityTargetError> {
    use crate::identity_control_target::IdentityControlResolution;

    let resolution = crate::identity_control_target::resolve_identity_control_target(
        handle,
        Some(identity_rt),
        requested_identity,
        |live| rpc_live_identity_alias_member_visible(&live.member),
    )
    .await
    .map_err(|error| RpcIdentityTargetError::Invalid(error.to_string()))?;

    match resolution {
        IdentityControlResolution::Resolved(target) => {
            let target = *target;
            Ok(RpcIdentityControlTarget {
                identity: target.identity,
                live: target
                    .live
                    .map(RpcLiveIdentityAlias::try_from)
                    .transpose()
                    .map_err(RpcIdentityTargetError::Invalid)?,
                was_registered: target.was_registered,
            })
        }
        IdentityControlResolution::Unresolved {
            requested_identity,
            parsed_identity,
            generated_runtime_alias,
        } => {
            if generated_runtime_alias {
                if let Some(error) =
                    rpc_stale_generated_alias_error(identity_rt, &requested_identity).await
                {
                    return Err(error);
                }
                return Err(RpcIdentityTargetError::Invalid(format!(
                    "runtime identity not found: {requested_identity}"
                )));
            }
            Ok(RpcIdentityControlTarget {
                identity: parsed_identity.map_err(RpcIdentityTargetError::Invalid)?,
                live: None,
                was_registered: false,
            })
        }
    }
}

fn rpc_reset_requires_session_bridge_response(response_id: Value) -> JsonRpcResponse {
    JsonRpcResponse {
        jsonrpc: JSONRPC_VERSION.to_string(),
        id: response_id,
        result: None,
        error: Some(JsonRpcError {
            code: -32602,
            message: "reset requires an identity runtime with a session bridge".to_string(),
            data: Some(serde_json::json!({
                "kind": "identity_reset_requires_session_bridge",
            })),
        }),
    }
}

fn rpc_live_alias_matches_status_runtime(
    alias: Option<&RpcLiveIdentityAlias>,
    status: &crate::identity_first::IdentityStatus,
) -> bool {
    let Some(alias) = alias else {
        return true;
    };
    // A registered binding must exist. A control call naming a live member for
    // an identity that has no runtime binding at all is not a match.
    if status.agent_runtime_id.is_none() {
        return false;
    }
    let registered_session = status.session_id.as_ref().map(ToString::to_string);
    // One centralized rule: live roster id decoded exactly to the durable
    // identity, plus EXACT session equality (a one-sided missing session fails
    // closed). `agent_runtime_id` stays binding bookkeeping and is not the
    // roster spelling.
    crate::member_comms_id::live_binding_matches_identity(
        &alias.runtime_member_id,
        alias.session_id.as_deref(),
        status.identity.as_str(),
        registered_session.as_deref(),
        status
            .agent_runtime_id
            .as_ref()
            .map(crate::identity_first::AgentRuntimeId::as_str),
    ) && alias.identity == status.identity
}

async fn rpc_stale_live_alias_error_response(
    identity_rt: &crate::identity_first::IdentityRuntime,
    target: &RpcIdentityControlTarget,
    response_id: Value,
) -> Option<JsonRpcResponse> {
    let live = target.live.as_ref()?;
    let status = match identity_rt.status(&target.identity).await {
        Ok(status) => status,
        // No registered binding to compare: a live-only target, which the
        // callers' live-only paths decide.
        Err(crate::identity_first::IdentityRuntimeError::UnknownIdentity(_)) => return None,
        // A binding that cannot be read never passes for current: refused
        // typed, as the verbs refuse their own failed status read.
        Err(error) => return Some(identity_error_response(response_id, &error)),
    };
    if rpc_live_alias_matches_status_runtime(Some(live), &status) {
        return None;
    }
    Some(JsonRpcResponse {
        jsonrpc: JSONRPC_VERSION.to_string(),
        id: response_id,
        result: None,
        error: Some(
            crate::identity_control_target::stale_identity_runtime_binding_error(
                "",
                &target.identity,
                Some(&status),
                &live.runtime_member_id,
                live.session_id.as_deref(),
            ),
        ),
    })
}

fn rpc_member_is_addressable(member: &meerkat_mob::runtime::MobMemberListEntry) -> bool {
    member
        .labels
        .get("addressable")
        .map(|value| !value.eq_ignore_ascii_case("false"))
        .unwrap_or(true)
}

fn rpc_live_identity_status_json(alias: &RpcLiveIdentityAlias) -> Value {
    serde_json::json!({
        "state": crate::mob_handle_runtime::member_status_state_string(alias.member.status),
        "identity": alias.identity.as_str(),
        "agent_runtime_id": alias.runtime_member_id,
        "session_id": alias.session_id,
        "profile": alias.member.role.to_string(),
        "addressability": if rpc_member_is_addressable(&alias.member) { "addressable" } else { "internal_only" },
        "display_name": alias.member.labels.get("display_name"),
        "labels": alias.member.labels,
        "generation": Value::Null,
        "intent_managed": false,
    })
}

async fn rpc_live_identity_inspect_json(
    mob: &MobEntryRef<'_>,
    alias: &RpcLiveIdentityAlias,
) -> Value {
    let snapshot = mob
        .mob_handle()
        .member_status(&crate::member_comms_id::mob_member_id(
            alias.runtime_member_id.as_str(),
        ))
        .await
        .ok();
    serde_json::json!({
        "identity": alias.identity.as_str(),
        "state": crate::mob_handle_runtime::member_status_state_string(alias.member.status),
        "profile": alias.member.role.to_string(),
        "addressability": if rpc_member_is_addressable(&alias.member) { "addressable" } else { "internal_only" },
        "display_name": alias.member.labels.get("display_name"),
        "labels": alias.member.labels,
        "agent_runtime_id": alias.runtime_member_id,
        "session_id": alias.session_id,
        "generation": Value::Null,
        "intent_managed": false,
        "output_preview": snapshot.as_ref().and_then(|snapshot| snapshot.output_preview.clone()),
        "preview_unavailable": snapshot.as_ref().and_then(|snapshot| snapshot.preview_unavailable),
        "is_final": snapshot.as_ref().map(|snapshot| snapshot.is_final).unwrap_or(false),
        "peer_reachable_count": alias.member.wired_to.len(),
        // Raw live aliases are not identity-first owned, so no identity
        // authority tracks their completions. Null rather than a fabricated
        // zero: a client must not mistake "not tracked" for "no turns yet".
        "completion_cursor": Value::Null,
        // Machine-owned liveness projection (meerkat 0.7.29, ask 14):
        // run_state / in_flight_work / health for operator triage.
        "progress": snapshot.as_ref().and_then(|snapshot| snapshot.progress.clone()),
    })
}

async fn retire_rpc_live_identity(
    mob: &MobEntryRef<'_>,
    alias: &RpcLiveIdentityAlias,
) -> Result<(), String> {
    retire_rpc_runtime_member_id(mob, alias.runtime_member_id.as_str()).await
}

async fn retire_rpc_runtime_member_id(
    mob: &MobEntryRef<'_>,
    runtime_member_id: &str,
) -> Result<(), String> {
    retire_rpc_runtime_member_id_with_handle(&mob.mob_handle(), runtime_member_id).await
}

async fn retire_rpc_runtime_member_id_with_handle(
    handle: &meerkat_mob::MobHandle,
    runtime_member_id: &str,
) -> Result<(), String> {
    match handle
        .retire(crate::member_comms_id::mob_member_id(runtime_member_id))
        .await
    {
        Ok(()) => Ok(()),
        Err(err) if mob_methods::lifecycle_archive_cleanup_completed(&err.to_string()) => Ok(()),
        Err(err) => Err(err.to_string()),
    }
}

fn rpc_member_id_matches_durable_identity(member_id: &str, durable_identity: &str) -> bool {
    // Roster ids are comms-safe encodings of public aliases (meerkat 0.7
    // MemberCommsName); compare in the public alias space.
    crate::member_comms_id::runtime_alias_str(member_id) == durable_identity
}

fn rpc_runtime_alias_generation(alias: &str, durable_identity: &str) -> Option<u64> {
    let alias = crate::member_comms_id::runtime_alias_str(alias);
    let rest = alias.strip_prefix("rt:")?;
    let (identity, generation) = rest.rsplit_once(':')?;
    if identity != durable_identity {
        return None;
    }
    generation.parse().ok()
}

async fn stale_rpc_member_ids_for_identity_with_handle(
    handle: &meerkat_mob::MobHandle,
    durable_identity: &str,
    current_runtime_member_id: Option<&str>,
    include_current: bool,
) -> Vec<String> {
    let Some(current_generation) = current_runtime_member_id
        .and_then(|alias| rpc_runtime_alias_generation(alias, durable_identity))
    else {
        return Vec::new();
    };
    handle
        .list_members_including_retiring()
        .await
        .into_iter()
        .filter(|member| {
            if !rpc_live_identity_alias_member_visible(member) {
                return false;
            }
            let matches_identity = rpc_member_id_matches_durable_identity(
                member.agent_identity.as_str(),
                durable_identity,
            ) || crate::member_comms_id::resolve_member_identity(
                handle,
                &member.agent_identity,
                &member.labels,
            )
            .is_some_and(|identity| identity == durable_identity);
            let public_alias =
                crate::member_comms_id::runtime_alias_str(member.agent_identity.as_str());
            matches_identity
                && rpc_runtime_alias_generation(public_alias.as_ref(), durable_identity)
                    .is_some_and(|generation| {
                        generation < current_generation
                            || (include_current && generation == current_generation)
                    })
        })
        // `retire_rpc_runtime_member_id` re-encodes; hand it the alias.
        .map(|member| {
            crate::member_comms_id::runtime_alias_str(member.agent_identity.as_str()).into_owned()
        })
        .collect()
}

async fn retire_rpc_member_ids_with_handle(
    handle: &meerkat_mob::MobHandle,
    member_ids: Vec<String>,
) -> Result<(), String> {
    for member_id in member_ids {
        retire_rpc_runtime_member_id_with_handle(handle, &member_id).await?;
    }
    Ok(())
}

/// Respawn `alias`, a live member no registered identity backs, for
/// `operation` (`respawn` or `reset`, the live fallbacks of `meta/respawn`
/// and `meta/reset`). A side chat is refused as the Console refuses it
/// ([`crate::side_chat::side_chat_restart_refusal`]): its successor would be
/// no fork of its agent. A respawn that fails answers `-32000`
/// (`{operation} failed: ...`).
async fn respawn_rpc_live_identity(
    mob: &MobEntryRef<'_>,
    alias: &RpcLiveIdentityAlias,
    operation: &str,
) -> Result<Value, JsonRpcError> {
    let member_id = crate::member_comms_id::mob_member_id(alias.runtime_member_id.as_str());
    if let Some(refusal) =
        crate::side_chat::side_chat_restart_refusal(&mob.mob_handle(), &member_id, operation).await
    {
        return Err(refusal);
    }
    let mut result = Box::pin(respawn_rpc_runtime_member_id(
        mob,
        alias.runtime_member_id.as_str(),
    ))
    .await
    .map_err(|err| JsonRpcError {
        code: -32000,
        message: format!("{operation} failed: {err}"),
        data: None,
    })?;
    result["identity"] = serde_json::json!(alias.identity.as_str());
    Ok(result)
}

async fn respawn_rpc_runtime_member_id(
    mob: &MobEntryRef<'_>,
    runtime_member_id: &str,
) -> Result<Value, String> {
    respawn_rpc_runtime_member_id_with_handle(
        &mob.mob_handle(),
        mob.mob_runtime()
            .implicit_delegate_retirement_overrides()
            .as_ref(),
        runtime_member_id,
    )
    .await
}

async fn respawn_rpc_runtime_member_id_with_handle(
    handle: &meerkat_mob::MobHandle,
    idle_retire_overrides: Option<&crate::mob_handle_runtime::ImplicitDelegateRetirementOverrides>,
    runtime_member_id: &str,
) -> Result<Value, String> {
    let member_id = crate::member_comms_id::mob_member_id(runtime_member_id);
    // Best-effort repair material: a faulted lookup degrades to None (the
    // respawn itself surfaces real faults).
    let entry_before_respawn = handle.get_member(&member_id).await.ok().flatten();
    let mut topology_restore_warning = None;
    match crate::mob_handle_runtime::respawn_carrying_idle_retire_opt_in(
        idle_retire_overrides,
        handle,
        &member_id,
        handle.respawn(member_id.clone(), None),
        Result::is_ok,
    )
    .await
    {
        Ok(_receipt) => {}
        Err(err) => {
            if let Some(failed_peer_ids) = topology_restore_failed_peer_ids(&err) {
                tracing::warn!(
                    member_id = %member_id,
                    failed_peer_count = failed_peer_ids.len(),
                    failed_peer_ids = ?failed_peer_ids,
                    "rpc member respawn restored member with isolated peer edges; continuing degraded respawn"
                );
                topology_restore_warning = Some(topology_restore_warning_json(&failed_peer_ids));
            } else if mob_methods::lifecycle_archive_cleanup_completed(&err.to_string()) {
                // A faulted lookup must not read as "absent" (that would mint
                // a spurious replacement member); surface it instead.
                if handle
                    .get_member(&member_id)
                    .await
                    .map_err(|lookup_err| lookup_err.to_string())?
                    .is_none()
                    && let Some(entry) = entry_before_respawn
                {
                    handle
                        .ensure_member(crate::mob_handle_runtime::archive_cleanup_respawn_spec(
                            member_id.clone(),
                            &entry.role,
                            &entry.labels,
                            entry.definition_wiring,
                        ))
                        .await
                        .map_err(|ensure_err| ensure_err.to_string())?;
                }
            } else {
                return Err(err.to_string());
            }
        }
    }
    let session_id = handle
        .resolve_bridge_session_id_observation(&member_id)
        .await
        .map(|session_id| session_id.to_string());
    Ok(serde_json::json!({
        "agent_runtime_id": runtime_member_id,
        "session_id": session_id,
        "generation": Value::Null,
        "topology_restore_warning": topology_restore_warning,
    }))
}

fn identity_not_configured(response_id: Value) -> String {
    error_response(response_id, -32601, "identity-first runtime not configured")
}

fn maybe_identity_not_configured(is_notification: bool, response_id: Value) -> String {
    if is_notification {
        String::new()
    } else {
        identity_not_configured(response_id)
    }
}

/// The caller's deadline for a server-side wait: `timeout_ms` when given,
/// else the dispatcher's RPC timeout.
/// Default deadline of a server-side wait (`meta/wait_for_completion`,
/// `meta/wait_for_turn`) when the caller gives no `timeout_ms`.
pub const RPC_WAIT_DEFAULT_TIMEOUT: Duration = Duration::from_mins(1);
/// Longest deadline one server-side wait accepts; a longer `timeout_ms` is
/// clamped to it (the SDKs re-issue the wait until their own deadline).
pub const RPC_WAIT_MAX_TIMEOUT: Duration = Duration::from_mins(10);

/// The caller's deadline for a server-side wait: `timeout_ms` when given
/// (clamped to [`RPC_WAIT_MAX_TIMEOUT`]), else [`RPC_WAIT_DEFAULT_TIMEOUT`].
/// Deliberately independent of the dispatcher's generic RPC timeout.
fn rpc_wait_timeout(params: &Value) -> Result<Duration, String> {
    match params.get("timeout_ms") {
        None | Some(Value::Null) => Ok(RPC_WAIT_DEFAULT_TIMEOUT),
        Some(value) => value
            .as_u64()
            .map(|ms| Duration::from_millis(ms).min(RPC_WAIT_MAX_TIMEOUT))
            .ok_or_else(|| "timeout_ms must be a non-negative integer".to_string()),
    }
}

/// Wire form of a [`CompletionCursor`]: the comparable atom a client polls to
/// learn that a NEW turn finished, without ever comparing output text.
///
/// [`CompletionCursor`]: crate::identity_first::CompletionCursor
fn completion_cursor_json(cursor: crate::identity_first::CompletionCursor) -> Value {
    serde_json::json!({
        "epoch": cursor.epoch.get(),
        "turns": cursor.turns,
    })
}

fn addressability_json(addressability: crate::identity_first::AgentAddressability) -> &'static str {
    match addressability {
        crate::identity_first::AgentAddressability::Addressable => "addressable",
        crate::identity_first::AgentAddressability::InternalOnly => "internal_only",
    }
}

/// Wire vocabulary for identity-first lifecycle states — see
/// [`crate::identity_first::IdentityLifecycleState::wire_str`].
fn identity_lifecycle_state_json(
    state: crate::identity_first::IdentityLifecycleState,
) -> &'static str {
    state.wire_str()
}

/// The `meta/status_identity` answer of a registered identity: its
/// roster policy and Core's facts, read per call. `agent_runtime_id`,
/// `session_id` and `generation` are always present (null when Core holds
/// no binding), and so are `runtime_mode` (the mode Core runs the identity's
/// member in; null while Core holds no member of it) and
/// `customizer_tools_pending` (null while the identity's customizer tools
/// are published); `convergence`, `wake_refusal` and `replaced_session`
/// only when set, and `archived` and `preparation_pending` only when true
/// (why no member holds the identity). Every field comes from the one
/// status read. The session repair hold is answered by
/// `meta/member_health`, not here.
pub(crate) fn identity_status_wire(status: &crate::identity_first::IdentityStatus) -> Value {
    let mut result = serde_json::json!({
        "state": identity_lifecycle_state_json(status.state),
        "identity": status.identity.as_str(),
        "agent_runtime_id": status.agent_runtime_id.as_ref().map(super::identity_first::AgentRuntimeId::as_str),
        "session_id": status.session_id.as_ref().map(ToString::to_string),
        "profile": status.profile.as_ref().map(meerkat_mob::ProfileName::as_str),
        "runtime_mode": status.runtime_mode,
        "addressability": addressability_json(status.addressability),
        "display_name": status.display_name.as_ref().map(super::identity_first::DisplayName::as_str),
        "labels": status.labels,
        "generation": status.generation.map(meerkat_mob::Generation::get),
        "intent_managed": status.intent_managed,
        "customizer_tools_pending": status.customizer_tools_pending,
    });
    insert_identity_status_extras(&mut result, status);
    result
}

/// The optional status fields: Core's mob member id of the identity's
/// binding, Core's convergence of a host-adopted identity, the last refused
/// wake, the session the last wake replaced, the mark of a roster listing
/// the identity's record supersedes, and why no member holds the identity
/// (archived, or awaiting its host's preparation), each written only when
/// it is so.
fn insert_identity_status_extras(
    result: &mut Value,
    status: &crate::identity_first::IdentityStatus,
) {
    let Value::Object(fields) = result else {
        return;
    };
    if let Some(member_id) = status.member_id.as_ref() {
        fields.insert("member_id".to_string(), Value::String(member_id.clone()));
    }
    insert_identity_status_marks(fields, status);
    if let Some(convergence) = status.convergence.as_ref()
        && let Ok(value) = serde_json::to_value(convergence)
    {
        fields.insert("convergence".to_string(), value);
    }
    if let Some(wake_refusal) = status.wake_refusal.as_ref()
        && let Ok(value) = serde_json::to_value(wake_refusal)
    {
        fields.insert("wake_refusal".to_string(), value);
    }
    if let Some(replaced_session) = status.replaced_session.as_ref()
        && let Ok(value) = serde_json::to_value(replaced_session)
    {
        fields.insert("replaced_session".to_string(), value);
    }
}

/// The marks of an identity's status, each written only when true: why no
/// member holds the identity (`archived`, or `preparation_pending` while it
/// awaits its host's preparation), and `roster_listing_superseded` when the
/// host's roster lists the name of an agent that is served from its record,
/// so the roster's entry is not applied. The stdio gateway's status answer
/// and the console's write them here, so the two answer them alike.
pub(crate) fn insert_identity_status_marks(
    fields: &mut serde_json::Map<String, Value>,
    status: &crate::identity_first::IdentityStatus,
) {
    for (mark, set) in [
        ("archived", status.record.archived),
        ("preparation_pending", status.record.preparation_pending),
        (
            "roster_listing_superseded",
            status.roster_listing_superseded,
        ),
    ] {
        if set {
            fields.insert(mark.to_string(), Value::Bool(true));
        }
    }
}

/// `track_turn: true` on `meta/send`, `meta/interact` or
/// `meta/dispatch` asks for the admitted turn to be tracked by ticket.
fn rpc_track_turn_requested(params: &Value) -> bool {
    params
        .get("track_turn")
        .and_then(Value::as_bool)
        .unwrap_or(false)
}

/// A tracked delivery's `turn`: `{"ticket": ...}` when the admitted turn is
/// tracked; `turn: null` plus `turn_unavailable: {"code", "reason",
/// "delivered"}` when it cannot be tracked (`code` is the stable
/// `TurnUntrackable` code, for example `autonomous_host`; `delivered` is
/// false only for `not_delivered`). Nothing when tracking was not requested.
fn insert_turn_tracking(result: &mut Value, turn: Option<&crate::identity_first::TurnTracking>) {
    let (Some(turn), Value::Object(fields)) = (turn, result) else {
        return;
    };
    match turn {
        crate::identity_first::TurnTracking::Tracked(ticket) => {
            fields.insert(
                "turn".to_string(),
                serde_json::json!({ "ticket": ticket.to_string() }),
            );
        }
        crate::identity_first::TurnTracking::Unavailable(reason) => {
            fields.insert("turn".to_string(), Value::Null);
            fields.insert(
                "turn_unavailable".to_string(),
                serde_json::json!({
                    "code": reason.code(),
                    "reason": reason.to_string(),
                    "delivered": reason.delivered(),
                }),
            );
        }
    }
}

/// `meta/turn_result`'s typed outcome: `state` is `pending`, `completed`,
/// `failed` or `unknown`. A completed turn carries `output_status` (`text`,
/// `empty`, `no_own_result` or `unavailable`), its own `output` text (only for
/// `text`) and `output_truncated`.
fn turn_outcome_json(outcome: &crate::identity_first::TurnOutcome) -> Value {
    use crate::identity_first::{TurnOutcome, TurnOutput};
    match outcome {
        TurnOutcome::Pending => serde_json::json!({ "state": "pending" }),
        TurnOutcome::Completed { output } => serde_json::json!({
            "state": "completed",
            "output_status": output.code(),
            "output": output.text(),
            "output_truncated": matches!(output, TurnOutput::Text { truncated: true, .. }),
        }),
        TurnOutcome::Failed { reason } => serde_json::json!({
            "state": "failed",
            "error": reason,
        }),
        TurnOutcome::Unknown => serde_json::json!({ "state": "unknown" }),
    }
}

/// JSON-RPC code for a delivery scope that no longer matches the identity's
/// binding (`StaleScopeError` in the SDKs). Nothing was submitted.
pub const STALE_DELIVERY_SCOPE_CODE: i64 = -32007;

/// JSON-RPC code of a wake Core refused for good: Core cannot
/// resume the identity's last session (archived beyond revival, or its
/// durable authority contradicts its body). Nothing was spawned;
/// `delete_identity` starts a fresh life.
pub const IDENTITY_UNRESUMABLE_CODE: i64 = -32051;

/// JSON-RPC code of a retryable wake: Core's member history could
/// not be read, or the wake failed transiently. Nothing was spawned; retry.
pub const IDENTITY_HISTORY_UNAVAILABLE_CODE: i64 = -32052;

/// JSON-RPC code of a Meta lifecycle verb on a host-adopted identity:
/// Core holds its identity intent row and drives it.
pub const IDENTITY_HOST_ADOPTED_CODE: i64 = -32053;

/// A scoped dispatch or recovery error: a stale scope has its own code, an
/// unsupported bridge is a capability gap, and every class carries `data.kind`
/// plus `data.admission_possible` (true only for an uncertain admission).
fn scoped_delivery_error_response(
    response_id: Value,
    err: &crate::identity_first::ScopedDeliveryError,
) -> JsonRpcResponse {
    use crate::identity_first::ScopedDeliveryError;
    let code = match err {
        ScopedDeliveryError::StaleScope { .. } => STALE_DELIVERY_SCOPE_CODE,
        ScopedDeliveryError::Unsupported { .. } => -32004,
        _ => -32603,
    };
    JsonRpcResponse {
        jsonrpc: JSONRPC_VERSION.to_string(),
        id: response_id,
        result: None,
        error: Some(JsonRpcError {
            code,
            message: err.to_string(),
            data: Some(err.structured_data()),
        }),
    }
}

fn invalid_delivery_scope_response(
    response_id: Value,
    param: &str,
    err: &crate::identity_first::DeliveryScopeError,
) -> JsonRpcResponse {
    JsonRpcResponse {
        jsonrpc: JSONRPC_VERSION.to_string(),
        id: response_id,
        result: None,
        error: Some(JsonRpcError {
            code: -32602,
            message: format!("invalid {param}: {err}"),
            data: Some(err.structured_data()),
        }),
    }
}

/// `meta/status_identity`'s `delivery_scope`: the versioned scope a host
/// persists before a scoped dispatch, or `null` plus
/// `delivery_scope_unavailable: {"kind", "reason"}` when none can be captured.
fn insert_delivery_scope(
    result: &mut Value,
    scope: Result<crate::identity_first::DeliveryScope, crate::identity_first::ScopedDeliveryError>,
) {
    let Value::Object(fields) = result else {
        return;
    };
    match scope {
        Ok(scope) => {
            fields.insert("delivery_scope".to_string(), scope.to_json_value());
        }
        Err(error) => {
            fields.insert("delivery_scope".to_string(), Value::Null);
            fields.insert(
                "delivery_scope_unavailable".to_string(),
                serde_json::json!({ "kind": error.kind(), "reason": error.to_string() }),
            );
        }
    }
}

/// A scoped dispatch's result: meerkat's receipt (`work_ref`, the `stage` it
/// proves, the admitted `session_id`) and the scope it was admitted under.
fn scoped_dispatch_receipt_json(receipt: &crate::identity_first::ScopedDispatchReceipt) -> Value {
    serde_json::json!({
        "receipt": {
            "work_ref": receipt.work_ref,
            "stage": receipt.stage,
            "session_id": receipt.session_id.to_string(),
        },
        "delivery_scope": receipt.scope.to_json_value(),
        "fencing_token": receipt.scope.lease_fencing_token().get(),
    })
}

/// `meta/recover_delivery`'s typed state: `absent`, `in_flight`,
/// `completed`, `failed`, `terminal_without_run`, `broken` or `unresolved`.
/// `absent` and `unresolved` are never permission to retry.
fn scoped_recovery_json(recovery: &crate::identity_first::ScopedRecovery) -> Value {
    use crate::identity_first::{ScopedRecovery, ScopedRecoveryUnresolved, TurnOutput};
    match recovery {
        ScopedRecovery::Absent => serde_json::json!({ "state": "absent" }),
        ScopedRecovery::InFlight {
            input_id,
            phase,
            durable_witness,
        } => serde_json::json!({
            "state": "in_flight",
            "input_id": input_id,
            "phase": phase,
            "durable_witness": durable_witness,
        }),
        ScopedRecovery::Completed { input_id, output } => serde_json::json!({
            "state": "completed",
            "input_id": input_id,
            "output_status": output.code(),
            "output": output.text(),
            "output_truncated": matches!(output, TurnOutput::Text { truncated: true, .. }),
        }),
        ScopedRecovery::Failed { input_id, error } => serde_json::json!({
            "state": "failed",
            "input_id": input_id,
            "error": error,
        }),
        ScopedRecovery::TerminalWithoutRun {
            input_id,
            terminal,
            last_run_id,
        } => serde_json::json!({
            "state": "terminal_without_run",
            "input_id": input_id,
            "terminal": terminal,
            "last_run_id": last_run_id,
        }),
        ScopedRecovery::Broken { input_id, reason } => serde_json::json!({
            "state": "broken",
            "input_id": input_id,
            "reason": reason,
        }),
        ScopedRecovery::Unresolved { cause } => serde_json::json!({
            "state": "unresolved",
            "cause": cause.code(),
            "detail": match cause {
                ScopedRecoveryUnresolved::OriginalOwnerUnavailable { detail } => Some(detail),
                _ => None,
            },
        }),
    }
}

#[cfg(test)]
#[cfg(any(not(feature = "unit-split"), feature = "unit-part-3"))]
mod scoped_delivery_json_tests {
    use super::scoped_recovery_json;
    use crate::identity_first::{ScopedRecovery, ScopedRecoveryUnresolved, TurnOutput};

    /// G9 at the gateway: every recovery class keeps its own wire state and
    /// fields; none collapses into another (an unresolved read is never
    /// absence, a run-less terminal is never completion).
    #[test]
    fn every_recovery_class_has_its_own_wire_state() {
        let cases = [
            (ScopedRecovery::Absent, "absent"),
            (
                ScopedRecovery::InFlight {
                    input_id: "in-1".to_string(),
                    phase: serde_json::json!("queued"),
                    durable_witness: true,
                },
                "in_flight",
            ),
            (
                ScopedRecovery::Completed {
                    input_id: "in-1".to_string(),
                    output: TurnOutput::Text {
                        text: "answer".to_string(),
                        truncated: true,
                    },
                },
                "completed",
            ),
            (
                ScopedRecovery::Failed {
                    input_id: "in-1".to_string(),
                    error: "boom".to_string(),
                },
                "failed",
            ),
            (
                ScopedRecovery::TerminalWithoutRun {
                    input_id: "in-1".to_string(),
                    terminal: serde_json::json!({"outcome_type": "abandoned"}),
                    last_run_id: None,
                },
                "terminal_without_run",
            ),
            (
                ScopedRecovery::Broken {
                    input_id: None,
                    reason: "inconsistent".to_string(),
                },
                "broken",
            ),
            (
                ScopedRecovery::Unresolved {
                    cause: ScopedRecoveryUnresolved::OriginalOwnerUnavailable {
                        detail: "store down".to_string(),
                    },
                },
                "unresolved",
            ),
        ];
        for (recovery, state) in &cases {
            assert_eq!(
                scoped_recovery_json(recovery)["state"],
                *state,
                "{recovery:?}"
            );
        }
        let in_flight = scoped_recovery_json(&cases[1].0);
        assert_eq!(in_flight["durable_witness"], true);
        assert_eq!(in_flight["phase"], "queued");
        let completed = scoped_recovery_json(&cases[2].0);
        assert_eq!(completed["output_status"], "text");
        assert_eq!(completed["output"], "answer");
        assert_eq!(completed["output_truncated"], true);
        let unresolved = scoped_recovery_json(&cases[6].0);
        assert_eq!(unresolved["cause"], "original_owner_unavailable");
        assert_eq!(unresolved["detail"], "store down");
        let no_own_result = scoped_recovery_json(&ScopedRecovery::Completed {
            input_id: "in-2".to_string(),
            output: TurnOutput::NoOwnResult,
        });
        assert_eq!(no_own_result["output_status"], "no_own_result");
        assert!(no_own_result["output"].is_null());
    }
}

/// The JSON-RPC code of an identity runtime error. -32003 and -32005 (the
/// retired lease codes) are never answered again.
pub(crate) fn identity_error_code(err: &crate::identity_first::IdentityRuntimeError) -> i64 {
    use crate::identity_first::IdentityRuntimeError;
    match err {
        IdentityRuntimeError::UnknownIdentity(_) => -32001,
        IdentityRuntimeError::NotAddressable(_) => -32002,
        // The send's expected registered row is no longer the identity's
        // registered row; nothing was submitted.
        IdentityRuntimeError::RegisteredSpecChanged { .. } => -32006,
        IdentityRuntimeError::IdentityUnresumable { .. } => IDENTITY_UNRESUMABLE_CODE,
        IdentityRuntimeError::IdentityHistoryUnavailable { .. }
        | IdentityRuntimeError::MemberHistoryUnavailable { .. }
        | IdentityRuntimeError::IdentityWakeRetryable { .. }
        | IdentityRuntimeError::IdentitySessionAbsent { .. } => IDENTITY_HISTORY_UNAVAILABLE_CODE,
        // A governed send held past its door's budget: retryable, nothing
        // was submitted (data `kind` "governed_input_held").
        IdentityRuntimeError::GovernedInput(crate::identity_first::GovernedInputError::Held(_)) => {
            IDENTITY_HISTORY_UNAVAILABLE_CODE
        }
        IdentityRuntimeError::IdentityHostAdopted { .. } => IDENTITY_HOST_ADOPTED_CODE,
        // The first-boot manifest: the migrated state directory and
        // Core's stores disagree, the storage-resolution class. So does a
        // name whose record Core cannot read.
        IdentityRuntimeError::FirstBootManifestUnreadable { .. }
        | IdentityRuntimeError::FirstBootRowRefused { .. }
        | IdentityRuntimeError::FirstBootRowPending { .. }
        | IdentityRuntimeError::IdentityNameUnreadable { .. } => STORAGE_RESOLUTION_CODE,
        // Core's own class for its refusal: invalid params for an invalid key
        // or a conflict, a capability gap, an unreadable status.
        IdentityRuntimeError::KeyedSendRefused { error, .. } => {
            crate::identity_first::runtime::mob_error_wire(error).map_or(-32603, |(code, _)| code)
        }
        IdentityRuntimeError::SessionNotHeldByIdentity { .. } => -32602,
        _ => -32603,
    }
}

fn identity_error_response(
    response_id: Value,
    err: &crate::identity_first::IdentityRuntimeError,
) -> JsonRpcResponse {
    JsonRpcResponse {
        jsonrpc: JSONRPC_VERSION.to_string(),
        id: response_id,
        result: None,
        error: Some(identity_json_rpc_error(err)),
    }
}

/// The JSON-RPC error this gateway answers an identity runtime refusal with.
pub(crate) fn identity_json_rpc_error(
    err: &crate::identity_first::IdentityRuntimeError,
) -> JsonRpcError {
    use crate::identity_first::IdentityRuntimeError;
    let message = match err {
        IdentityRuntimeError::UnknownIdentity(id) => format!("unknown identity: {id}"),
        IdentityRuntimeError::NotAddressable(na) => format!("not addressable: {}", na.identity),
        _ => format!("{err}"),
    };
    JsonRpcError {
        code: identity_error_code(err),
        message,
        data: err.structured_data(),
    }
}

/// The status of `identity` where it is a registered identity, for a read
/// that answers a member that is no registered identity from the member
/// plane. `None` for an unknown identity: the read falls through to the
/// member plane. Every other failure of the status read is that read's own
/// error: the read is refused with it, and never answers from the member
/// plane in the identity's place. The Console's and the stdio gateway's
/// `meta/identity/resolved_tools` both decide here.
pub(crate) async fn registered_identity_status(
    identity_runtime: &crate::identity_first::IdentityRuntime,
    identity: &crate::identity_first::AgentIdentity,
) -> Result<Option<crate::identity_first::IdentityStatus>, JsonRpcError> {
    match identity_runtime.status(identity).await {
        Ok(status) => Ok(Some(status)),
        Err(crate::identity_first::IdentityRuntimeError::UnknownIdentity(_)) => Ok(None),
        Err(err) => Err(identity_json_rpc_error(&err)),
    }
}

/// The JSON-RPC error a keyed `meta/send` answers a refusal of the identity
/// runtime with. A notice for an identity whose session this host does not
/// serve (externally bound, or placed on another host) is a notice the keyed
/// send cannot carry: invalid params (`-32602`) with the refusal's own
/// words, as its other notice refusals. That refusal of a send that asked no
/// notice, and every other refusal, keep the identity runtime's own class.
fn keyed_send_refusal(
    err: &crate::identity_first::IdentityRuntimeError,
    asked_notice: bool,
) -> JsonRpcError {
    use crate::identity_first::IdentityRuntimeError;
    use crate::identity_first::bridge::HostHumanInputError;
    match err {
        IdentityRuntimeError::HostHumanInput(HostHumanInputError::Unsupported(detail))
            if asked_notice =>
        {
            JsonRpcError {
                code: -32602,
                message: detail.clone(),
                data: None,
            }
        }
        _ => identity_json_rpc_error(err),
    }
}

#[cfg(test)]
#[cfg(any(not(feature = "unit-split"), feature = "unit-part-3"))]
#[allow(clippy::expect_used)]
mod keyed_send_refusal_tests {
    use super::{identity_json_rpc_error, keyed_send_refusal};
    use crate::identity_first::bridge::HostHumanInputError;
    use crate::identity_first::{AgentIdentity, IdentityRuntimeError};

    /// The identity runtime's refusal of a notice for an identity whose
    /// session this host does not serve.
    fn not_served_here() -> IdentityRuntimeError {
        IdentityRuntimeError::HostHumanInput(HostHumanInputError::Unsupported(
            crate::operator_notice::LANE_REFUSAL.to_string(),
        ))
    }

    /// A keyed notice for an identity that is externally bound or placed on
    /// another host is answered invalid params, with the refusal's own words
    /// and no data. The same refusal of a send that asked no notice keeps
    /// the identity runtime's class, and so does another refusal of a
    /// notice.
    #[test]
    fn a_notice_the_keyed_send_cannot_carry_is_invalid_params() {
        let refused = keyed_send_refusal(&not_served_here(), true);
        assert_eq!(
            (
                refused.code,
                refused.message.as_str(),
                refused.data.is_none()
            ),
            (-32602, crate::operator_notice::LANE_REFUSAL, true),
            "a notice the keyed send cannot carry is invalid params"
        );

        let without_a_notice = keyed_send_refusal(&not_served_here(), false);
        let the_runtimes_own = identity_json_rpc_error(&not_served_here());
        assert_eq!(
            (without_a_notice.code, without_a_notice.message),
            (the_runtimes_own.code, the_runtimes_own.message),
            "the refusal of a send that asked no notice keeps its class"
        );
        assert_eq!(the_runtimes_own.code, -32603);

        let nobody = AgentIdentity::parse("personal:nobody").expect("an identity");
        assert_eq!(
            keyed_send_refusal(&IdentityRuntimeError::UnknownIdentity(nobody), true).code,
            -32001,
            "another refusal of a notice keeps its class"
        );
    }
}

fn error_response(response_id: Value, code: i64, message: impl Into<String>) -> String {
    let message = message.into();
    let ambiguous_alias_rest = message
        .strip_prefix("ambiguous live identity alias ")
        .or_else(|| message.strip_prefix("invalid identity: ambiguous live identity alias "));
    let stale_live_alias_rest = message
        .strip_prefix("stale live identity alias: live console alias ")
        .or_else(|| {
            message.strip_prefix("invalid identity: stale live identity alias: live console alias ")
        });
    let hidden_policy_identity = message
        .strip_prefix("identity hidden by policy: ")
        .or_else(|| message.strip_prefix("invalid identity: identity hidden by policy: "));
    let data = if let Some(rest) = ambiguous_alias_rest {
        let (identity, candidates) = rest
            .split_once(": candidates [")
            .map(|(identity, candidates)| {
                (
                    identity.to_string(),
                    candidates
                        .trim_end_matches(']')
                        .split(',')
                        .map(str::trim)
                        .filter(|value| !value.is_empty())
                        .map(str::to_string)
                        .collect::<Vec<_>>(),
                )
            })
            .unwrap_or_else(|| (rest.to_string(), Vec::new()));
        Some(serde_json::json!({
            "kind": "ambiguous_live_identity_alias",
            "identity": identity,
            "candidates": candidates,
        }))
    } else if let Some(rest) = stale_live_alias_rest {
        let (identity, rest) = rest.split_once(" resolves to ").unwrap_or((rest, ""));
        let (runtime_member_id, bound_identity) = rest
            .split_once(", but identity runtime binding belongs to ")
            .unwrap_or((rest, ""));
        Some(serde_json::json!({
            "kind": "stale_live_identity_alias",
            "identity": identity,
            "live_runtime_member_id": runtime_member_id,
            "bound_identity": bound_identity,
        }))
    } else {
        hidden_policy_identity.map(|identity| {
            serde_json::json!({
                "kind": "identity_hidden_by_policy",
                "identity": identity,
            })
        })
    };
    serialize_response(&JsonRpcResponse {
        jsonrpc: JSONRPC_VERSION.to_string(),
        id: response_id,
        result: None,
        error: Some(JsonRpcError {
            code,
            message,
            data,
        }),
    })
}

/// Resolve a `meta/live/*` member target to the member's bridge session.
/// Accepts `{session_id}` verbatim, `{identity}` / `{member_id}` as a plain
/// member name, runtime alias, or durable identity (roster `agent_identity`
/// label fallback — the same resolution as `/agents/{id}/events` and
/// `cross_mob/peer_info`).
fn live_member_alias(params: &Value) -> Option<String> {
    if params.get("session_id").and_then(Value::as_str).is_some() {
        return None;
    }
    params
        .get("identity")
        .and_then(Value::as_str)
        .or_else(|| params.get("member_id").and_then(Value::as_str))
        .map(|raw| crate::member_comms_id::runtime_alias_str(raw).into_owned())
}

/// Validate and negotiate the execution-identity envelope before target
/// resolution or any live-channel side effect.
fn live_open_execution_identity_preflight(
    method: &str,
    params: &Value,
    response_id: Value,
    capability_available: bool,
) -> Option<JsonRpcResponse> {
    if method != "meta/live/open" {
        return None;
    }
    match crate::live_contracts::parse_live_open_execution_identity(params) {
        Ok(None) => None,
        Ok(Some(_))
            if let Err(error) =
                crate::live_contracts::validate_experimental_live_open_surface(params) =>
        {
            Some(JsonRpcResponse {
                jsonrpc: JSONRPC_VERSION.to_string(),
                id: response_id,
                result: None,
                error: Some(JsonRpcError {
                    code: -32602,
                    message: format!("Invalid params: {error}"),
                    data: None,
                }),
            })
        }
        Ok(Some(_)) if capability_available => None,
        Ok(Some(_)) => Some(JsonRpcResponse {
            jsonrpc: JSONRPC_VERSION.to_string(),
            id: response_id,
            result: None,
            error: Some(JsonRpcError {
                code: CAPABILITY_UNAVAILABLE_CODE,
                message: format!(
                    "capability {} is not available",
                    crate::live_contracts::LIVE_EXECUTION_IDENTITY_V1
                ),
                data: Some(serde_json::json!({
                    "capability": crate::live_contracts::LIVE_EXECUTION_IDENTITY_V1,
                })),
            }),
        }),
        Err(error) => Some(JsonRpcResponse {
            jsonrpc: JSONRPC_VERSION.to_string(),
            id: response_id,
            result: None,
            error: Some(JsonRpcError {
                code: -32602,
                message: format!("Invalid params: {error}"),
                data: None,
            }),
        }),
    }
}

fn experimental_live_target_preflight(
    method: &str,
    params: &Value,
    response_id: Value,
) -> Option<JsonRpcResponse> {
    let strict = method == "meta/live/playback_owner/register"
        || method == "meta/live/playback_owner/revoke"
        || params.get("pending_receipt").is_some()
        || params.get("activation_receipt").is_some()
        || params.get("readiness_receipt").is_some();
    if !strict {
        return None;
    }
    crate::live_contracts::validate_experimental_live_target_surface(params)
        .err()
        .map(|error| JsonRpcResponse {
            jsonrpc: JSONRPC_VERSION.to_string(),
            id: response_id,
            result: None,
            error: Some(JsonRpcError {
                code: -32602,
                message: format!("Invalid params: {error}"),
                data: None,
            }),
        })
}

pub(crate) async fn resolve_live_target(
    handle: &meerkat_mob::MobHandle,
    identity_runtime: Option<&Arc<crate::identity_first::IdentityRuntime>>,
    identity_authoritative: bool,
    params: &Value,
) -> Result<Option<meerkat_core::types::SessionId>, String> {
    if let Some(raw) = params.get("session_id").and_then(Value::as_str) {
        return Ok(meerkat_core::types::SessionId::parse(raw).ok());
    }
    let Some(raw) = live_member_alias(params) else {
        return Ok(None);
    };
    Ok(
        resolve_live_member_alias(handle, identity_runtime, identity_authoritative, raw)
            .await?
            .session,
    )
}

/// The roster member a live identity resolves to, and the bridge session
/// its machine binding names (`None` for an unmaterialized bridge).
#[cfg_attr(not(feature = "openai-live"), allow(dead_code))]
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct LiveMemberTarget {
    pub member: meerkat_mob::AgentIdentity,
    pub session: Option<meerkat_core::types::SessionId>,
}

/// [`resolve_live_target`] for a member identity, keeping the member it
/// resolved. The session is read from that member's own machine binding,
/// so the member is the session's owner without a roster scan.
#[cfg(feature = "openai-live")]
pub(crate) async fn resolve_live_member_target(
    handle: &meerkat_mob::MobHandle,
    identity_runtime: Option<&Arc<crate::identity_first::IdentityRuntime>>,
    identity_authoritative: bool,
    identity: &str,
) -> Result<LiveMemberTarget, String> {
    let raw = crate::member_comms_id::runtime_alias_str(identity).into_owned();
    resolve_live_member_alias(handle, identity_runtime, identity_authoritative, raw).await
}

async fn resolve_live_member_alias(
    handle: &meerkat_mob::MobHandle,
    identity_runtime: Option<&Arc<crate::identity_first::IdentityRuntime>>,
    identity_authoritative: bool,
    raw: String,
) -> Result<LiveMemberTarget, String> {
    let mut registered_session: Option<meerkat_core::types::SessionId> = None;
    let current_alias = if identity_authoritative {
        let identity_runtime = identity_runtime
            .ok_or_else(|| "durable live target lost its IdentityRuntime authority".to_string())?;
        let identity =
            crate::identity_first::IdentityRuntime::identity_for_generated_member_alias(&raw)
                .or_else(|| crate::identity_first::AgentIdentity::parse(&raw).ok())
                .ok_or_else(|| format!("invalid durable live target {raw:?}"))?;
        let status = identity_runtime
            .status(&identity)
            .await
            .map_err(|error| error.to_string())?;
        // A runtime binding must EXIST for this to be a live target, but it is
        // not the roster spelling. Since the stable-identity lowering the
        // roster is keyed by the encoded durable identity, so returning the
        // AgentRuntimeId here resolved a member id no roster row answers to.
        if status.agent_runtime_id.is_none() {
            return Err(format!("identity {identity} has no current runtime member"));
        }
        registered_session = status.session_id;
        identity.as_str().to_string()
    } else {
        let direct = crate::member_comms_id::mob_member_id(&raw);
        if handle
            .get_member(&direct)
            .await
            .map_err(|error| error.to_string())?
            .is_some()
        {
            raw.clone()
        } else {
            let candidates = handle
                .list_members_including_retiring()
                .await
                .into_iter()
                .filter(|entry| {
                    crate::member_comms_id::resolve_member_identity(
                        handle,
                        &entry.agent_identity,
                        &entry.labels,
                    )
                    .is_some_and(|identity| identity == raw)
                })
                .map(|entry| {
                    crate::member_comms_id::runtime_alias_str(entry.agent_identity.as_str())
                        .into_owned()
                })
                .collect::<BTreeSet<_>>();
            match candidates.len() {
                0 => raw.clone(),
                1 => candidates
                    .into_iter()
                    .next()
                    .ok_or_else(|| "live member alias candidate disappeared".to_string())?,
                _ => {
                    return Err(format!(
                        "ambiguous live member alias {raw}: candidates [{}]",
                        candidates.into_iter().collect::<Vec<_>>().join(", ")
                    ));
                }
            }
        }
    };
    let member_id = crate::member_comms_id::mob_member_id(&current_alias);
    let resolved = handle.resolve_bridge_session_id(&member_id).await;
    // When the identity runtime is authoritative, the session the machine
    // resolves for that roster member must be the session the binding is
    // registered for. Disagreement means we resolved a live target that
    // belongs to a different session, which is the shape that let a control
    // call act on the wrong member.
    //
    // A registered session with nothing resolved yet is NOT a disagreement:
    // that is an unmaterialized bridge, and the caller already handles `None`.
    if let (Some(registered), Some(resolved_id)) = (registered_session.as_ref(), resolved.as_ref())
        && registered != resolved_id
    {
        return Err(format!(
            "identity live target resolved session {resolved_id} but its runtime binding is \
             registered for {registered}"
        ));
    }
    Ok(LiveMemberTarget {
        member: member_id,
        session: resolved,
    })
}

fn maybe_error_response(
    is_notification: bool,
    response_id: Value,
    code: i64,
    message: impl Into<String>,
) -> String {
    if is_notification {
        String::new()
    } else {
        error_response(response_id, code, message)
    }
}

pub(crate) fn agent_memory_rpc_error(
    operation: &str,
    err: crate::identity_first::AgentMemoryError,
) -> JsonRpcError {
    let code = match &err {
        crate::identity_first::AgentMemoryError::InvalidConfig(_)
        | crate::identity_first::AgentMemoryError::InvalidRecord(_) => -32602,
        crate::identity_first::AgentMemoryError::Unsupported(_) => -32601,
        crate::identity_first::AgentMemoryError::Io(_)
        | crate::identity_first::AgentMemoryError::Parse(_)
        | crate::identity_first::AgentMemoryError::Timeout(_) => -32603,
    };
    JsonRpcError {
        code,
        message: format!("agent memory {operation} failed: {err}"),
        data: None,
    }
}

/// The mob a request of the event methods selects in, as the events are
/// kept: the mob the request names (`stored_mob`, none for the launch mob)
/// with that mob's incarnation, asked of the runtime by the question that
/// loads nothing ([`UnifiedRuntime::served_mob_incarnation`]): the one a
/// loaded mob runs at, or the one the mob set's records keep for a mob
/// that is not loaded. The events of an earlier mob of the same id were
/// kept at another incarnation and are not answered. A selection without
/// an incarnation (no record names it yet) is answered nothing. A request
/// that names no mob selects the launch selection, whose events are kept
/// under no mob.
async fn event_mob_of(
    runtime: &UnifiedRuntime,
    stored_mob: Option<&meerkat_mob::MobId>,
) -> Option<crate::runtime::EventMob> {
    let mob_id = stored_mob?;
    Some(crate::runtime::EventMob {
        mob_id: mob_id.clone(),
        incarnation: runtime.served_mob_incarnation(mob_id).await,
    })
}

/// Whether a row a store answered is of the selection a request of
/// `meta/query_events` asked: with `mob`, a row that names that mob at
/// that incarnation; with none, a row that names no mob. A selection that
/// names a mob and no incarnation is answered no row. `row_mob` and
/// `row_incarnation` are the row's own members.
pub(crate) fn row_is_of_the_selection(
    row_mob: Option<&meerkat_mob::MobId>,
    row_incarnation: Option<meerkat_core::service::MobIncarnationId>,
    mob: Option<&crate::runtime::EventMob>,
) -> bool {
    mob.is_none_or(|mob| mob.incarnation.is_some())
        && row_mob == mob.map(|mob| &mob.mob_id)
        && row_incarnation == mob.and_then(|mob| mob.incarnation)
}

/// The one typed option of `meta/spawn_member`'s member form: whether the
/// phases of the spawned member's kickoff are told to its wired peers
/// (`kickoff_notices`: `"wired_peers"` or `"off"`). A request that does not
/// state it, or states `null`, states nothing, and the member tells its
/// peers as before. Any other value is refused. The form's other members
/// are read by name as before, and a member of another name is still
/// ignored.
fn spawn_member_kickoff_notices(
    params: &Value,
) -> Result<Option<meerkat_mob::KickoffNotices>, String> {
    match params.get("kickoff_notices") {
        None => Ok(None),
        Some(stated) => {
            serde_json::from_value::<Option<meerkat_mob::KickoffNotices>>(stated.clone())
                .map_err(|error| format!("kickoff_notices: {error}"))
        }
    }
}

fn serialize_response(response: &JsonRpcResponse) -> String {
    serde_json::to_string(response).unwrap_or_else(|_| {
        r#"{"jsonrpc":"2.0","id":null,"error":{"code":-32603,"message":"Internal error"}}"#
            .to_string()
    })
}

/// Gateway RPC waits over a scripted ticket bridge; in-crate because they
/// use pub(crate) view constructors (D67).
#[cfg(test)]
#[cfg(any(not(feature = "unit-split"), feature = "unit-part-2"))]
#[allow(
    dead_code,
    reason = "shared fixtures moved with the turn-ticket RPC tests; not every test uses every helper"
)]
mod turn_ticket_rpc_tests;

/// Rows for the addressing id of a request (`mob_id`), over the method
/// table of both dispatchers and the event stream routes.
#[cfg(test)]
#[cfg(any(not(feature = "unit-split"), feature = "unit-part-1"))]
mod mob_addressing_tests;

/// Source guard for the handlers below the addressing seam.
#[cfg(test)]
#[cfg(any(not(feature = "unit-split"), feature = "unit-part-1"))]
mod mob_addressing_guard_tests;

/// Rows of the methods over the mobs of a host (`meta/mobs/*`).
#[cfg(test)]
#[cfg(any(not(feature = "unit-split"), feature = "unit-part-1"))]
pub(crate) mod mob_hosting_tests;

/// Rows for the delivery methods on a host that serves more than one mob.
#[cfg(test)]
#[cfg(any(not(feature = "unit-split"), feature = "unit-part-3"))]
mod hosted_delivery_tests;

/// Rows for a review-by time through the host's agent memory methods.
#[cfg(test)]
#[cfg(any(not(feature = "unit-split"), feature = "unit-part-2"))]
mod memory_review_by_tests;

/// Test-only: the identity-first member fixtures of this module's tests, for
/// the live rows that drive a stdio live method through the gateway's
/// delivery-aware dispatch.
#[cfg(all(test, feature = "openai-live"))]
pub(crate) use tests::{
    IdentityFirstLiveMember, identity_first_context_holding_for_test,
    identity_first_live_member_for_test,
};

#[cfg(test)]
#[allow(clippy::expect_used)]
mod tests {
    use super::{
        CONSOLE_READ_BUDGET, CONSOLE_READ_TIMEOUT_CODE, IdentityMemberReadiness, error_response,
        experimental_live_target_preflight, handle_unified_rpc_json, identity_error_response,
        live_open_execution_identity_preflight, parse_console_read_budget, resolve_live_target,
        resolve_rpc_identity_control_target, rpc_identity_status_visible,
        rpc_live_identity_alias_visible, rpc_member_id_matches_durable_identity,
        rpc_runtime_alias_generation, wait_identity_startup_ready, with_read_deadline,
    };
    use crate::identity_first::contracts::RosterProvider;
    use crate::identity_first::core_test_bridge::{CoreReadsBridge, bind_live, register_live};
    use crate::identity_first::core_test_members::CoreTestMembers;
    use crate::identity_first::{
        AgentAddressability, AgentBuildDraft, AgentIdentity, AgentMemoryProvider,
        AgentMemoryRecallRequest, AgentMemorySelection, AgentRuntimeId, BridgeError,
        DurabilityPolicy, DurableAgentSpec, IdentityLifecycleState, IdentityRuntime,
        IdentityRuntimeConfig, LocalContinuityStore, LocalLeaseProvider, ResumeSessionOutcome,
        RosterContext, RosterError, SessionBridge, SessionSnapshot,
    };
    use crate::memory::SqliteAgentMemoryStore;
    use crate::{
        DiscoverySpec, IdentityFirstContext, MetaConfig, MobBootstrapOptions, MobBootstrapSpec,
        UnifiedRuntime,
    };
    use async_trait::async_trait;
    use meerkat::{AgentFactory, Config, build_ephemeral_service};
    use meerkat_client::TestClient;
    use meerkat_mob::{MobDefinition, MobStorage, SpawnMemberSpec};
    use serde_json::{Value, json};
    use std::collections::BTreeMap;
    use std::sync::Arc;
    use std::time::Duration;

    mod scoped_memory;

    /// A candidate launch refuses each roster change, each member input and
    /// each operator mutation typed, with the refusal a candidate answers
    /// for an announcement change; a launch that speaks for its composition,
    /// and every read, pass to the dispatch.
    #[test]
    fn a_candidate_launch_refuses_roster_changes_and_member_input_typed() {
        let no_params = json!({});
        for method in super::CANDIDATE_LAUNCH_REFUSED_METHODS {
            let refusal =
                super::candidate_launch_refusal(false, None, method, &no_params, json!(7));
            assert!(refusal.is_some(), "a candidate refuses {method}");
            let refusal = refusal.expect("a candidate refuses every listed method");
            assert_eq!(refusal.id, json!(7));
            assert!(refusal.result.is_none());
            let error = refusal.error.expect("a typed refusal");
            assert_eq!(
                error.code,
                crate::mob_announcements::rpc::ANNOUNCEMENTS_REFUSED_CODE
            );
            assert_eq!(error.data, Some(json!({ "kind": "candidate_launch" })));
            assert!(error.message.starts_with(method), "{}", error.message);
            assert!(
                super::candidate_launch_refusal(true, None, method, &no_params, json!(7)).is_none(),
                "an authoritative launch serves {method}"
            );
        }
        let refused_kind = |method: &str, params: &Value| {
            super::candidate_launch_refusal(false, None, method, params, json!(7))
                .and_then(|refusal| refusal.error)
                .and_then(|error| error.data)
        };
        let candidate_launch = Some(json!({ "kind": "candidate_launch" }));
        // The member declaration family is derived from its registry, never
        // listed here: its two mutations are refused, its read answers.
        let mut declaration_mutations = 0;
        for &method in super::mob_methods::MEMBER_DECLARATION_METHODS {
            let refused = refused_kind(method, &no_params);
            if super::mob_methods::is_member_declaration_mutating_method(method) {
                declaration_mutations += 1;
                assert_eq!(refused, candidate_launch, "a candidate refuses {method}");
            } else {
                assert_eq!(refused, None, "a candidate still answers {method}");
            }
            assert!(
                super::candidate_launch_refusal(true, None, method, &no_params, json!(7)).is_none(),
                "an authoritative launch serves {method}"
            );
        }
        assert_eq!(
            declaration_mutations, 2,
            "adoption and the tool declaration apply"
        );
        // Every WorkGraph write is refused, from the WorkGraph's own
        // registry; its reads answer.
        for &method in super::workgraph_methods::WORKGRAPH_MUTATE_METHODS
            .iter()
            .chain(super::workgraph_methods::WORKGRAPH_CONSOLE_MUTATE_METHODS)
        {
            assert_eq!(
                refused_kind(method, &no_params),
                candidate_launch,
                "a candidate refuses {method}"
            );
        }
        for &method in super::workgraph_methods::WORKGRAPH_READ_METHODS {
            assert_eq!(
                refused_kind(method, &no_params),
                None,
                "a candidate still answers {method}"
            );
        }
        // A method that runs something on the host, or writes outside it,
        // is refused in exactly that arm.
        for (method, refused, served) in [
            (
                "meta/mobpacks/deploy",
                json!({ "execute": true }),
                json!({ "execute": false }),
            ),
            (
                "meta/mobpacks/validate",
                json!({ "rkat_validate": true }),
                json!({}),
            ),
            (
                "meta/mobpacks/validate",
                json!({ "rkatValidate": true }),
                json!({ "rkat_validate": false }),
            ),
            (
                "meta/session_store/bigquery",
                json!({ "operation": "stream_insert_rows" }),
                json!({ "operation": "read_rows" }),
            ),
            (
                "meta/session_store/bigquery",
                json!({ "operation": " stream_insert_rows" }),
                json!({ "operation": " read_latest " }),
            ),
            (
                "meta/session_store/bigquery",
                json!({ "operation": "stream_insert\t" }),
                json!({ "operation": "stream_insert_rows_later" }),
            ),
        ] {
            assert_eq!(
                (
                    refused_kind(method, &refused),
                    refused_kind(method, &served)
                ),
                (candidate_launch.clone(), None),
                "{method}: refused with {refused}, served with {served}"
            );
        }
        // A gating evaluation is refused in every tier, with an approval
        // route or without one, and before its params are read: a candidate
        // records no evaluation, so it gives none.
        for risk_tier in ["r0", "R1", "r2", "R3"] {
            let unrouted = json!({ "action": "deploy", "actor_id": "ops", "risk_tier": risk_tier });
            let mut routed = unrouted.clone();
            routed["approval_recipient"] = json!("lead@example.test");
            routed["approval_channel"] = json!("email");
            for params in [&unrouted, &routed, &no_params] {
                assert_eq!(
                    refused_kind("meta/gating/evaluate", params),
                    candidate_launch,
                    "a candidate refuses an evaluation with {params}"
                );
                assert!(
                    super::candidate_launch_refusal(
                        true,
                        None,
                        "meta/gating/evaluate",
                        params,
                        json!(7)
                    )
                    .is_none(),
                    "an authoritative launch serves an evaluation with {params}"
                );
            }
        }
        for method in [
            "meta/status",
            "meta/status_identity",
            "meta/list_members",
            "meta/collect_completed",
            "meta/memory/query",
            "meta/agent_memory/recall",
            "meta/routing/routes/list",
            "meta/mob_labels/get",
            "meta/mobpacks/list",
            "meta/mobpacks/get",
            "jobs/list",
        ] {
            assert_eq!(
                refused_kind(method, &no_params),
                None,
                "a candidate still answers {method}"
            );
        }
    }

    /// The Flow Editor's changes are one list, read by the Console's caller
    /// check and by a candidate launch's refusal alike, and each arm is
    /// decided on the request as its handler parses it: a change for one is
    /// a change for the other, and a read or an in-process arm is neither.
    /// (A candidate refuses every draft write that reaches a store the
    /// authoritative launch reads, as one naming no store does.)
    #[test]
    fn the_flow_editor_changes_are_one_list_for_both_checks() {
        let changes = [
            ("meta/mobpacks/create", json!({})),
            ("meta/mobpacks/save", json!({})),
            ("meta/mobpacks/delete", json!({})),
            ("meta/mobpacks/undo", json!({})),
            ("meta/mobpacks/redo", json!({})),
            ("meta/mobpacks/deploy", json!({ "execute": true })),
            ("meta/mobpacks/validate", json!({ "rkat_validate": true })),
            ("meta/mobpacks/validate", json!({ "rkatValidate": true })),
        ];
        let reads = [
            ("meta/mobpacks/list", json!({})),
            ("meta/mobpacks/get", json!({})),
            ("meta/mobpacks/catalogs", json!({})),
            ("meta/mobpacks/schema", json!({})),
            ("meta/mobpacks/templates", json!({})),
            ("meta/mobpacks/apply_operation", json!({})),
            ("meta/mobpacks/graph_projection", json!({})),
            ("meta/mobpacks/graph_to_flow", json!({})),
            ("meta/mobpacks/source", json!({})),
            ("meta/mobpacks/export", json!({})),
            ("meta/mobpacks/import", json!({})),
            ("meta/mobpacks/deploy_command", json!({ "execute": true })),
            ("meta/mobpacks/deploy", json!({ "execute": false })),
            ("meta/mobpacks/deploy", json!({ "execute": "true" })),
            ("meta/mobpacks/validate", json!({})),
            // The handler reads `rkat_validate` first and only falls back to
            // `rkatValidate` when it is absent.
            (
                "meta/mobpacks/validate",
                json!({ "rkat_validate": false, "rkatValidate": true }),
            ),
        ];
        for (method, params) in &changes {
            assert!(
                super::is_mobpack_authoring_change(method, params),
                "{method} with {params} is a change"
            );
            assert!(
                super::candidate_launch_refuses(method, params, None),
                "a candidate refuses {method} with {params}"
            );
        }
        for (method, params) in &reads {
            assert!(
                !super::is_mobpack_authoring_change(method, params),
                "{method} with {params} changes nothing"
            );
            assert!(
                !super::candidate_launch_refuses(method, params, None),
                "a candidate serves {method} with {params}"
            );
        }
    }

    /// An operator instruction write changes the mob's journal, which the
    /// authoritative launch delivers to its members: a candidate refuses
    /// both writes typed, with the candidate refusal, and still answers the
    /// status read; an authoritative launch serves all three.
    #[test]
    fn candidate_launch_refuses_instruction_writes() {
        let refusal = |method: &str, params: &Value| {
            super::candidate_launch_refusal(false, None, method, params, json!(7))
                .and_then(|refusal| refusal.error)
                .map(|error| (error.code, error.data))
        };
        let candidate_launch = Some((
            crate::mob_announcements::rpc::ANNOUNCEMENTS_REFUSED_CODE,
            Some(json!({ "kind": "candidate_launch" })),
        ));
        let write = json!({
            "namespace": "host",
            "key": "persona",
            "revision": 1,
            "body": "Answer as the release reviewer.",
            "target": { "kind": "member", "identity": "review:singleton" },
        });
        let revoke = json!({ "namespace": "host", "key": "persona", "revision": 2 });
        let read = json!({ "identity": "review:singleton" });
        assert_eq!(
            refusal("meta/set_instruction", &write),
            candidate_launch,
            "a candidate refuses meta/set_instruction"
        );
        assert_eq!(
            refusal("meta/revoke_instruction", &revoke),
            candidate_launch,
            "a candidate refuses meta/revoke_instruction"
        );
        assert_eq!(
            refusal("meta/instruction_status", &read),
            None,
            "a candidate still answers meta/instruction_status"
        );
        for (method, params) in [
            ("meta/set_instruction", &write),
            ("meta/revoke_instruction", &revoke),
            ("meta/instruction_status", &read),
        ] {
            assert!(
                super::candidate_launch_refusal(true, None, method, params, json!(7)).is_none(),
                "an authoritative launch serves {method}"
            );
        }
    }

    /// The guidance read changes nothing and wakes nothing: a candidate
    /// launch answers it, as an authoritative launch does.
    #[test]
    fn a_candidate_launch_answers_the_guidance_read() {
        let read = json!({ "identity": "review:singleton" });
        for authoritative in [false, true] {
            assert!(
                super::candidate_launch_refusal(
                    authoritative,
                    None,
                    "meta/identity/guidance_status",
                    &read,
                    json!(7)
                )
                .is_none(),
                "authoritative {authoritative}: the launch serves meta/identity/guidance_status"
            );
        }
    }

    /// A candidate launch acts nowhere: it refuses the operator verbs that
    /// write a member's session transcript, typed, as it refuses member
    /// input, and an authoritative launch serves them.
    #[test]
    fn a_candidate_launch_refuses_the_member_transcript_writes() {
        for method in [
            "meta/bound_member_transcript",
            "meta/prune_member_system_rows",
        ] {
            let refused =
                super::candidate_launch_refusal(false, None, method, &json!({}), json!(7))
                    .and_then(|refusal| refusal.error)
                    .and_then(|error| error.data);
            assert_eq!(
                refused,
                Some(json!({ "kind": "candidate_launch" })),
                "a candidate refuses {method}"
            );
            assert!(
                super::candidate_launch_refusal(true, None, method, &json!({}), json!(7)).is_none(),
                "an authoritative launch serves {method}"
            );
        }
    }

    /// A candidate launch refuses the grant writes typed (they change the
    /// grant rows the authoritative launch reads) and still answers the
    /// grant reads.
    #[test]
    fn a_candidate_launch_refuses_grant_writes_and_serves_grant_reads() {
        for method in ["meta/tool_grants/grant", "meta/tool_grants/revoke"] {
            let refused =
                super::candidate_launch_refusal(false, None, method, &json!({}), json!(7))
                    .and_then(|refusal| refusal.error)
                    .and_then(|error| error.data);
            assert_eq!(
                refused,
                Some(json!({ "kind": "candidate_launch" })),
                "a candidate refuses {method}"
            );
        }
        for method in ["meta/tool_grants/list", "meta/tool_grants/audit"] {
            assert!(
                super::candidate_launch_refusal(false, None, method, &json!({}), json!(7))
                    .is_none(),
                "a candidate serves {method}"
            );
        }
    }

    /// A candidate launch refuses the realm MCP writes (the realm's own
    /// config document and its credential store are the authoritative
    /// launch's) and serves the listing.
    #[test]
    fn a_candidate_launch_refuses_realm_mcp_writes_and_serves_the_listing() {
        for method in [
            "meta/realm_mcp/install",
            "meta/realm_mcp/set_secret",
            "meta/realm_mcp/remove_secret",
        ] {
            let refused =
                super::candidate_launch_refusal(false, None, method, &json!({}), json!(7))
                    .and_then(|refusal| refusal.error)
                    .and_then(|error| error.data);
            assert_eq!(
                refused,
                Some(json!({ "kind": "candidate_launch" })),
                "a candidate refuses {method}"
            );
        }
        assert!(
            super::candidate_launch_refusal(
                false,
                None,
                "meta/realm_mcp/servers",
                &json!({}),
                json!(7)
            )
            .is_none(),
            "a candidate serves the listing"
        );
    }

    /// A candidate's refusal of a session revocation sends the operator to
    /// the authoritative launch.
    #[test]
    fn a_candidate_launch_refusal_of_a_revocation_names_the_authoritative_launch() {
        let refusal = super::candidate_launch_refusal(
            false,
            None,
            super::CONSOLE_REVOKE_SESSIONS_METHOD,
            &json!({ "principal": "alice@example.test" }),
            json!(7),
        )
        .and_then(|refusal| refusal.error)
        .expect("a candidate refuses a revocation");
        assert_eq!(
            (
                refusal.code,
                refusal.data,
                refusal
                    .message
                    .contains("revoke the sessions on the authoritative launch"),
            ),
            (
                crate::mob_announcements::rpc::ANNOUNCEMENTS_REFUSED_CODE,
                Some(json!({ "kind": "candidate_launch" })),
                true,
            ),
            "{}",
            refusal.message
        );
    }

    /// A candidate launch refuses a sign-out, which would write the session
    /// fence record the authoritative launch reads, and sends the caller to
    /// the authoritative launch.
    #[test]
    fn a_candidate_launch_refusal_of_a_sign_out_names_the_authoritative_launch() {
        let refusal = super::candidate_launch_refusal(
            false,
            None,
            super::CONSOLE_SIGN_OUT_METHOD,
            &json!({}),
            json!(7),
        )
        .and_then(|refusal| refusal.error)
        .expect("a candidate refuses a sign-out");
        assert_eq!(
            (
                refusal.code,
                refusal.data,
                refusal
                    .message
                    .contains("sign out on the authoritative launch"),
            ),
            (
                crate::mob_announcements::rpc::ANNOUNCEMENTS_REFUSED_CODE,
                Some(json!({ "kind": "candidate_launch" })),
                true,
            ),
            "{}",
            refusal.message
        );
        assert!(
            super::candidate_launch_refusal(
                true,
                None,
                super::CONSOLE_SIGN_OUT_METHOD,
                &json!({}),
                json!(7)
            )
            .is_none(),
            "an authoritative launch serves it"
        );
    }

    /// A candidate launch writes no Flow Editor draft store the
    /// authoritative launch reads: a draft write to the default store, to a
    /// file in its state directory or to a path that climbs out of one is
    /// refused, and one to a file the caller names outside it answers, as
    /// every draft read does.
    #[test]
    fn a_candidate_launch_writes_only_a_caller_named_draft_store() {
        let state_dir = tempfile::tempdir().expect("state dir");
        let outside = tempfile::tempdir().expect("outside dir");
        let refuses = |method: &str, params: &Value| {
            super::candidate_launch_refusal(false, Some(state_dir.path()), method, params, json!(7))
                .is_some()
        };
        let in_state = json!({ "store_path": state_dir.path().join("drafts.json") });
        let climbing = json!({
            "store_path": outside.path().join("..").join("drafts.json")
        });
        let outside_store = json!({ "store_path": outside.path().join("drafts.json") });
        for method in [
            "meta/mobpacks/create",
            "meta/mobpacks/save",
            "meta/mobpacks/delete",
            "meta/mobpacks/undo",
            "meta/mobpacks/redo",
        ] {
            assert_eq!(
                (
                    refuses(method, &json!({})),
                    refuses(method, &in_state),
                    refuses(method, &climbing),
                    refuses(method, &outside_store),
                ),
                (true, true, true, false),
                "{method}"
            );
            assert!(
                super::candidate_launch_refusal(
                    true,
                    Some(state_dir.path()),
                    method,
                    &json!({}),
                    json!(7)
                )
                .is_none(),
                "an authoritative launch serves {method}"
            );
        }
        for method in ["meta/mobpacks/list", "meta/mobpacks/get"] {
            assert!(
                !refuses(method, &json!({})),
                "a candidate still answers {method}"
            );
        }
    }

    /// The store `META_FLOW_EDITOR_DRAFT_STORE` names is the authoritative
    /// launch's wherever it lies: a draft write whose `store_path` names it,
    /// however the path is spelled, reaches it and is refused, and so does a
    /// write that names no store; a write to another file beside it does
    /// not.
    #[test]
    fn a_candidate_launch_writes_no_draft_to_the_store_its_environment_names() {
        let state_dir = tempfile::tempdir().expect("state dir");
        let outside = tempfile::tempdir().expect("outside dir");
        let env_store = outside.path().join("drafts.json");
        let reaches = |params: &Value| {
            super::draft_store_write_reaches_a_read_store(
                params,
                Some(state_dir.path()),
                Some(env_store.as_path()),
            )
        };
        let named = |path: std::path::PathBuf| json!({ "store_path": path });
        assert_eq!(
            (
                reaches(&named(env_store.clone())),
                reaches(&named(outside.path().join(".").join("drafts.json"))),
                reaches(&json!({})),
                reaches(&named(outside.path().join("other-drafts.json"))),
            ),
            (true, true, true, false)
        );
        #[cfg(unix)]
        {
            let links = tempfile::tempdir().expect("link dir");
            let link = links.path().join("drafts-dir");
            std::os::unix::fs::symlink(outside.path(), &link).expect("symlink");
            assert!(
                reaches(&named(link.join("drafts.json"))),
                "a spelling through a symlinked directory reaches the store"
            );
        }
    }

    #[test]
    fn execution_identity_preflight_is_fail_closed_before_live_dispatch() {
        let unavailable = live_open_execution_identity_preflight(
            "meta/live/open",
            &json!({
                "identity": "identity:luka",
                "execution_identity": {"version": "v1", "profile_id": "example.device.open-room.v1"}
            }),
            json!(1),
            false,
        )
        .expect("experimental envelope must stop before live dispatch");
        let error = unavailable.error.expect("preflight must return an error");
        assert_eq!(error.code, -32004);
        assert_eq!(
            error.data,
            Some(json!({"capability": "live.execution_identity.v1"}))
        );

        let conflict = live_open_execution_identity_preflight(
            "meta/live/open",
            &json!({
                "model": "legacy",
                "execution_identity": {"version": "v1", "profile_id": "example.device.open-room.v1"}
            }),
            json!(2),
            true,
        )
        .expect("conflict must stop before live dispatch");
        assert_eq!(conflict.error.expect("conflict error").code, -32602);

        assert!(
            live_open_execution_identity_preflight(
                "meta/live/open",
                &json!({"model": "legacy"}),
                json!(3),
                false,
            )
            .is_none(),
            "legacy live/open remains on the existing path"
        );

        assert!(
            live_open_execution_identity_preflight(
                "meta/live/open",
                &json!({
                    "identity": "identity:luka",
                    "execution_identity": {"version": "v1", "profile_id": "example.device.open-room.v1"}
                }),
                json!(4),
                true,
            )
            .is_none(),
            "an admitted envelope continues to live target resolution"
        );

        for params in [
            json!({
                "session_id": "session:raw",
                "execution_identity": {"version": "v1"}
            }),
            json!({
                "identity": "identity:luka",
                "member_id": "rt:luka:0",
                "execution_identity": {"version": "v1"}
            }),
            json!({
                "identity": "identity:luka",
                "execution_mode": "responses",
                "execution_identity": {"version": "v1"}
            }),
            json!({
                "identity": "identity:luka",
                "responses_model": "gpt-5.5",
                "execution_identity": {"version": "v1"}
            }),
        ] {
            let response =
                live_open_execution_identity_preflight("meta/live/open", &params, json!(5), true)
                    .expect("ineligible target or provider-native field must fail preflight");
            assert_eq!(response.error.expect("preflight error").code, -32602);
        }

        let unavailable_raw_target = live_open_execution_identity_preflight(
            "meta/live/open",
            &json!({
                "session_id": "session:raw",
                "execution_identity": {"version": "v1"}
            }),
            json!(6),
            false,
        )
        .expect("strict targeting must fail before capability negotiation");
        assert_eq!(
            unavailable_raw_target
                .error
                .expect("strict target error")
                .code,
            -32602
        );
    }

    #[test]
    fn strict_live_receipts_reject_raw_mixed_and_runtime_alias_targets() {
        for params in [
            json!({"session_id": "session:raw", "pending_receipt": "pending"}),
            json!({
                "identity": "identity:luka",
                "member_id": "member:raw",
                "activation_receipt": "active"
            }),
            json!({
                "identity": "rt:identity:luka:0",
                "pending_receipt": "pending"
            }),
        ] {
            let response =
                experimental_live_target_preflight("meta/live/status", &params, json!(7))
                    .expect("ineligible strict target must fail before resolution");
            assert_eq!(response.error.expect("target error").code, -32602);
        }

        assert!(
            experimental_live_target_preflight(
                "meta/live/status",
                &json!({
                    "identity": "identity:luka",
                    "pending_receipt": "pending"
                }),
                json!(8),
            )
            .is_none(),
            "a durable identity claim continues to authoritative lifecycle resolution"
        );
    }

    /// a 2026-08-16 production incident: `meta/identity/resolved_tools` hung past 60 seconds
    /// with no completion because the member's session task was mid-turn and
    /// the read had no deadline - the session task is a strict sequential
    /// command loop, so the read queued instead of degrading. A read that
    /// never answers must now become a TYPED timeout naming the arm and the
    /// seam it was waiting on.
    #[tokio::test(start_paused = true)]
    async fn a_blocked_read_arm_returns_the_typed_timeout_instead_of_hanging() {
        let response = with_read_deadline(
            "meta/identity/resolved_tools",
            "the identity status read and the session tool-scope snapshot",
            json!(7),
            std::future::pending::<super::JsonRpcResponse>(),
        )
        .await;

        assert_eq!(
            response.id,
            json!(7),
            "the timeout answers the same request"
        );
        assert!(
            response.result.is_none(),
            "a timed-out read must not fabricate a result"
        );
        let error = response
            .error
            .expect("a blocked read must surface an error");
        assert_eq!(error.code, CONSOLE_READ_TIMEOUT_CODE);
        assert!(
            error.message.contains("meta/identity/resolved_tools")
                && error.message.contains("session tool-scope snapshot"),
            "the message must name the arm AND what it was awaiting: {}",
            error.message
        );
        let data = error
            .data
            .expect("the typed timeout carries structured data");
        assert_eq!(data["kind"], json!("console_read_timeout"));
        assert_eq!(data["arm"], json!("meta/identity/resolved_tools"));
        assert_eq!(data["timeout_secs"], json!(CONSOLE_READ_BUDGET.as_secs()));
    }

    /// A read that answers within its budget is returned untouched - the
    /// deadline must not change any healthy read's response.
    #[tokio::test(start_paused = true)]
    async fn a_read_arm_that_answers_within_budget_is_passed_through() {
        let response = with_read_deadline(
            "meta/member_status",
            "the mob actor member-status round trip",
            json!(1),
            async {
                tokio::time::sleep(Duration::from_secs(1)).await;
                super::JsonRpcResponse {
                    jsonrpc: super::JSONRPC_VERSION.to_string(),
                    id: json!(1),
                    result: Some(json!({"state": "idle"})),
                    error: None,
                }
            },
        )
        .await;

        assert!(response.error.is_none(), "a healthy read must not time out");
        assert_eq!(response.result, Some(json!({"state": "idle"})));
    }

    /// `META_CONSOLE_READ_TIMEOUT_SECS` is clamped like the bridge admission
    /// knob: `0` must not turn every console read into an instant failure, and
    /// an over-large value must not restore the unbounded wait.
    #[test]
    fn the_console_read_budget_knob_is_clamped_at_both_ends() {
        assert_eq!(parse_console_read_budget(None), CONSOLE_READ_BUDGET);
        assert_eq!(
            parse_console_read_budget(Some("not-a-number")),
            CONSOLE_READ_BUDGET,
            "an unparseable value falls back to the default"
        );
        assert_eq!(
            parse_console_read_budget(Some(" 45 ")),
            Duration::from_secs(45),
            "a plain value is honored (whitespace trimmed)"
        );
        assert_eq!(
            parse_console_read_budget(Some("0")),
            Duration::from_secs(1),
            "zero must not fail every read"
        );
        assert_eq!(
            parse_console_read_budget(Some("100000")),
            Duration::from_hours(1),
            "an over-large value must not restore the unbounded wait"
        );
    }

    /// `meta/status_identity` answers the identity's runtime mode and its
    /// unpublished customizer tools from the same status read as every
    /// other field, in the status record's own form: the docs and both SDKs
    /// read `runtime_mode` and `customizer_tools_pending` from this answer,
    /// which used to drop them. The session repair hold stays on
    /// `meta/member_health`, where it is documented: this answer carries no
    /// `session_repair_required` even while the record holds one.
    #[test]
    fn status_identity_answers_runtime_mode_and_pending_customizer_tools() {
        let mut status: crate::identity_first::IdentityStatus = serde_json::from_value(json!({
            "identity": "review:singleton",
            "state": "active",
            "addressability": "addressable",
        }))
        .expect("identity status");
        let unset = super::identity_status_wire(&status);
        assert_eq!(unset.get("runtime_mode"), Some(&Value::Null), "{unset}");
        assert_eq!(
            unset.get("customizer_tools_pending"),
            Some(&Value::Null),
            "{unset}"
        );

        status.runtime_mode = Some(meerkat_mob::MobRuntimeMode::TurnDriven);
        status.customizer_tools_pending = Some(crate::identity_first::CustomizerToolsPending {
            reason: "customize_build failed".to_string(),
            artifact_refusal: None,
        });
        status.session_repair_required = Some(
            crate::identity_first::SessionRepairRequired::audited_endpoint_divergence(
                meerkat_core::types::SessionId::new(),
                None,
                "Core held the session's resume",
            ),
        );
        let set = super::identity_status_wire(&status);
        assert_eq!(set["runtime_mode"], json!("turn_driven"), "{set}");
        assert_eq!(
            set["customizer_tools_pending"],
            json!({ "reason": "customize_build failed" }),
            "{set}"
        );
        let record = serde_json::to_value(&status).expect("the status record serializes");
        for key in ["runtime_mode", "customizer_tools_pending"] {
            assert_eq!(set.get(key), record.get(key), "{key}: {set}");
        }
        assert!(set.get("session_repair_required").is_none(), "{set}");
    }

    /// `meta/status_identity` answers why no member holds an identity in
    /// the status record's own form: `archived` and `preparation_pending`,
    /// each only when true, so the answer of an identity a member holds
    /// names neither.
    #[test]
    fn status_identity_answers_why_no_member_holds_an_identity() {
        let seated: crate::identity_first::IdentityStatus = serde_json::from_value(json!({
            "identity": "review:singleton",
            "state": "active",
            "addressability": "addressable",
        }))
        .expect("identity status");
        let unset = super::identity_status_wire(&seated);
        for member in ["archived", "preparation_pending"] {
            assert!(unset.get(member).is_none(), "{member}: {unset}");
        }
        for (member, other) in [
            ("archived", "preparation_pending"),
            ("preparation_pending", "archived"),
        ] {
            let mut read = json!({
                "identity": "review:singleton",
                "state": "dormant",
                "addressability": "addressable",
            });
            read[member] = json!(true);
            let status: crate::identity_first::IdentityStatus =
                serde_json::from_value(read).expect("identity status");
            let set = super::identity_status_wire(&status);
            let record = serde_json::to_value(&status).expect("the status record serializes");
            assert_eq!(set.get(member), Some(&json!(true)), "{member}: {set}");
            assert_eq!(set.get(member), record.get(member), "{member}: {set}");
            assert!(set.get(other).is_none(), "{other}: {set}");
        }
    }

    mod forget_owner_kept;
    mod purge;
    mod set_aside_reach;

    #[derive(Debug, Default)]
    struct EmptyRosterProvider;

    #[async_trait]
    impl RosterProvider for EmptyRosterProvider {
        async fn roster(
            &self,
            _context: &RosterContext,
        ) -> Result<Vec<DurableAgentSpec>, RosterError> {
            Ok(Vec::new())
        }
    }

    #[derive(Debug, Default)]
    struct ContextRequiredEmptyRosterProvider {
        missing_definition_calls: std::sync::atomic::AtomicUsize,
    }

    impl ContextRequiredEmptyRosterProvider {
        fn missing_definition_calls(&self) -> usize {
            self.missing_definition_calls
                .load(std::sync::atomic::Ordering::SeqCst)
        }
    }

    #[async_trait]
    impl RosterProvider for ContextRequiredEmptyRosterProvider {
        async fn roster(
            &self,
            context: &RosterContext,
        ) -> Result<Vec<DurableAgentSpec>, RosterError> {
            if context.mob_definition.is_none() {
                self.missing_definition_calls
                    .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                return Err(RosterError::ProviderUnavailable(
                    "mob definition required".to_string(),
                ));
            }
            Ok(Vec::new())
        }
    }

    #[derive(Debug)]
    struct ContextRequiredStaticRosterProvider {
        specs: Vec<DurableAgentSpec>,
        missing_definition_calls: std::sync::atomic::AtomicUsize,
    }

    impl ContextRequiredStaticRosterProvider {
        fn new(specs: Vec<DurableAgentSpec>) -> Self {
            Self {
                specs,
                missing_definition_calls: std::sync::atomic::AtomicUsize::new(0),
            }
        }

        fn missing_definition_calls(&self) -> usize {
            self.missing_definition_calls
                .load(std::sync::atomic::Ordering::SeqCst)
        }
    }

    #[async_trait]
    impl RosterProvider for ContextRequiredStaticRosterProvider {
        async fn roster(
            &self,
            context: &RosterContext,
        ) -> Result<Vec<DurableAgentSpec>, RosterError> {
            if context.mob_definition.is_none() {
                self.missing_definition_calls
                    .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                return Err(RosterError::ProviderUnavailable(
                    "mob definition required".to_string(),
                ));
            }
            Ok(self.specs.clone())
        }
    }

    /// Also the bridge of the rows that ask the stdio dispatch for a fresh
    /// life or a wake of one mob's identity beside another mob's
    /// (`rpc/mob_addressing_tests.rs`).
    #[derive(Default)]
    pub(super) struct RpcResetTestBridge {
        create_calls: std::sync::atomic::AtomicUsize,
        last_create_spec: tokio::sync::Mutex<Option<DurableAgentSpec>>,
        /// The members Core holds: a create or reset commits its binding here.
        pub(super) core: CoreTestMembers,
    }

    impl RpcResetTestBridge {
        async fn last_create_spec(&self) -> Option<DurableAgentSpec> {
            self.last_create_spec.lock().await.clone()
        }
    }

    #[async_trait]
    impl SessionBridge for RpcResetTestBridge {
        /// The single authoritative fresh-life transition: Core's rotation,
        /// which seats the successor spec at the next generation on a fresh
        /// session. The identity_first_builder reprofile pair proves the
        /// production path end to end on a real mob handle, with no double in
        /// the path.
        async fn rotate_member(
            &self,
            identity: &AgentIdentity,
            spec: &DurableAgentSpec,
            _draft: &AgentBuildDraft,
        ) -> Result<meerkat_core::types::SessionId, BridgeError> {
            self.create_calls
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            *self.last_create_spec.lock().await = Some(spec.clone());
            let generation = self.create_calls.load(std::sync::atomic::Ordering::SeqCst) as u64;
            let alias = format!("rt:{}:{generation}", identity.as_str());
            let agent_runtime_id =
                crate::identity_first::AgentRuntimeId::parse(&alias).map_err(|error| {
                    BridgeError::Mob(format!("test double minted an unusable successor: {error}"))
                })?;
            let session_id = meerkat_core::types::SessionId::new();
            let binding = crate::identity_first::MemberRuntimeBinding {
                agent_runtime_id,
                session_id: Some(session_id.clone()),
            };
            // Core's rotation retires the live incarnation and seats the
            // next one in one step, whose journal rows name each other.
            self.core.rotate(identity, &binding, &spec.profile);
            Ok(session_id)
        }

        async fn create_session(
            &self,
            identity: &AgentIdentity,
            spec: &DurableAgentSpec,
            _draft: &AgentBuildDraft,
        ) -> Result<crate::identity_first::MemberRuntimeBinding, BridgeError> {
            let agent_runtime_id = AgentRuntimeId::parse(&format!("rt:{identity}:0"))
                .map_err(|error| BridgeError::Mob(error.to_string()))?;
            let session_id = &meerkat_core::types::SessionId::new();
            self.create_calls
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            *self.last_create_spec.lock().await = Some(spec.clone());
            let binding = crate::identity_first::MemberRuntimeBinding {
                agent_runtime_id,
                session_id: Some(session_id.clone()),
            };
            self.core.bind(identity, &binding, &spec.profile);
            Ok(binding)
        }

        async fn resume_session(
            &self,
            identity: &AgentIdentity,
            _spec: &DurableAgentSpec,
            _draft: &AgentBuildDraft,
            session_id: &meerkat_core::types::SessionId,
            _resume_from_role: Option<&meerkat_mob::ProfileName>,
        ) -> Result<ResumeSessionOutcome, BridgeError> {
            let agent_runtime_id = AgentRuntimeId::parse(&format!("rt:{identity}:0"))
                .map_err(|error| BridgeError::Mob(error.to_string()))?;
            Ok(ResumeSessionOutcome::Resumed {
                session_id: session_id.clone(),
                agent_runtime_id,
            })
        }

        async fn live_member(
            &self,
            identity: &AgentIdentity,
        ) -> Result<Option<crate::identity_first::MemberRuntimeBinding>, BridgeError> {
            self.core.live_member(identity)
        }

        async fn live_member_scope(
            &self,
            identity: &AgentIdentity,
        ) -> Result<Option<meerkat_mob::MemberDeliveryScope>, BridgeError> {
            self.core.live_member_scope(identity)
        }

        async fn ensure_member_live(
            &self,
            identity: &AgentIdentity,
        ) -> Result<Option<crate::identity_first::MemberRuntimeBinding>, BridgeError> {
            self.core.live_member(identity)
        }

        async fn member_binding_history(
            &self,
        ) -> Result<meerkat_mob::MemberBindingHistory, BridgeError> {
            self.core.history()
        }

        async fn identity_entry(
            &self,
            identity: &crate::identity_first::AgentIdentity,
        ) -> Result<crate::identity_first::CoreIdentityEntry, crate::identity_first::BridgeError>
        {
            Ok(self.core.identity_entry(identity, false))
        }

        async fn last_member_binding(
            &self,
            identity: &AgentIdentity,
        ) -> Result<Option<meerkat_mob::MemberBinding>, BridgeError> {
            self.core.last_member_binding(identity)
        }

        async fn identity_management(
            &self,
            _identity: &AgentIdentity,
        ) -> Result<meerkat_mob::MemberIdentityManagement, BridgeError> {
            Ok(meerkat_mob::MemberIdentityManagement::CommandDriven)
        }

        async fn deliver_admitted(
            &self,
            _runtime_id: &AgentRuntimeId,
            _delivery: crate::identity_first::BridgeDelivery,
        ) -> Result<meerkat_core::types::SessionId, BridgeError> {
            Ok(meerkat_core::types::SessionId::new())
        }

        async fn checkpoint_session(
            &self,
            _runtime_id: &AgentRuntimeId,
            _session_id: &meerkat_core::types::SessionId,
        ) -> Result<SessionSnapshot, BridgeError> {
            Ok(SessionSnapshot { data: Vec::new() })
        }

        async fn retire_member(&self, runtime_id: &AgentRuntimeId) -> Result<(), BridgeError> {
            self.core.retire(runtime_id);
            Ok(())
        }

        async fn member_lifecycle_journal_head(
            &self,
        ) -> Result<crate::identity_first::MemberLifecycleJournalHead, BridgeError> {
            self.core.journal_head()
        }

        async fn member_lifecycle_journal_page(
            &self,
            after: u64,
            limit: usize,
        ) -> Result<crate::identity_first::MemberLifecycleJournalPage, BridgeError> {
            self.core.journal_page(after, limit)
        }

        async fn member_standing(
            &self,
            identity: &AgentIdentity,
        ) -> Result<crate::identity_first::MemberStanding, BridgeError> {
            self.core.member_standing(identity)
        }

        async fn apply_declared_roster(
            &self,
            roster: crate::identity_first::DeclaredRosterRequest,
        ) -> Result<crate::identity_first::DeclaredRosterAnswer, crate::identity_first::BridgeError>
        {
            Ok(crate::identity_first::DeclaredRosterAnswer::kept_for(
                &roster,
            ))
        }
    }

    /// A customizer that changes no build and records each seat it is told
    /// of.
    #[derive(Default)]
    struct RecordingAfterCreate {
        told: std::sync::Mutex<Vec<(AgentIdentity, meerkat_core::types::SessionId)>>,
    }

    impl RecordingAfterCreate {
        fn told(&self) -> Vec<(AgentIdentity, meerkat_core::types::SessionId)> {
            self.told
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .clone()
        }
    }

    #[async_trait]
    impl crate::identity_first::AgentCustomizer for RecordingAfterCreate {
        async fn customize_build(
            &self,
            _context: &crate::identity_first::AgentBuildContext,
            _spec: &DurableAgentSpec,
            _draft: &mut AgentBuildDraft,
        ) -> Result<(), crate::identity_first::CustomizerError> {
            Ok(())
        }

        async fn after_create(
            &self,
            identity: &AgentIdentity,
            session_id: &meerkat_core::types::SessionId,
            _context: &crate::mob_handle_runtime::SessionCreatedContext,
        ) -> Result<(), crate::identity_first::CustomizerError> {
            self.told
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .push((identity.clone(), session_id.clone()));
            Ok(())
        }
    }

    struct ReadOnlyAgentMemoryProvider;

    #[async_trait]
    impl crate::identity_first::AgentMemoryProvider for ReadOnlyAgentMemoryProvider {
        async fn recall(
            &self,
            _request: crate::identity_first::AgentMemoryRecallRequest,
        ) -> Result<
            Vec<crate::identity_first::AgentMemoryRecord>,
            crate::identity_first::AgentMemoryError,
        > {
            Ok(Vec::new())
        }
    }

    /// Per-test mob id: supervisor routes live in the process-global in-proc
    /// registry under `{mob_id}/__mob_supervisor__`, and meerkat 0.8.23
    /// refuses displacement, so concurrently running tests must not share an
    /// id.
    fn unique_rpc_test_mob_id() -> String {
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        format!(
            "rpc-identity-alias-test-{}",
            NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        )
    }

    mod forget_in_scope_realm;
    mod purge_realm;

    pub(super) fn rpc_test_mob_spec(
        temp_dir: &tempfile::TempDir,
    ) -> Result<MobBootstrapSpec, Box<dyn std::error::Error + Send + Sync>> {
        rpc_test_mob_spec_for(temp_dir, &unique_rpc_test_mob_id())
    }

    /// [`rpc_test_mob_spec`] of the mob `mob_id`.
    fn rpc_test_mob_spec_for(
        temp_dir: &tempfile::TempDir,
        mob_id: &str,
    ) -> Result<MobBootstrapSpec, Box<dyn std::error::Error + Send + Sync>> {
        let session_path = temp_dir.path().join("sessions");
        std::fs::create_dir_all(&session_path)?;
        let factory = AgentFactory::new(&session_path).comms(true);
        let session_service = Arc::new(build_ephemeral_service(factory, Config::default(), 16));
        let definition = MobDefinition::from_toml(&format!(
            r#"
[mob]
id = "{mob_id}"

[profiles.worker]
model = "gpt-5.5"
external_addressable = true

[profiles.worker.tools]
comms = true
"#
        ))?;
        Ok(
            MobBootstrapSpec::new(definition, MobStorage::in_memory(), session_service)
                .with_options(MobBootstrapOptions {
                    allow_ephemeral_sessions: true,
                    notify_orchestrator_on_resume: true,
                    default_llm_client: Some(Arc::new(TestClient::default())),
                }),
        )
    }

    /// [`rpc_test_mob_spec`] over a runtime with a store: the persistent
    /// session service and a persistent runtime authority over SQLite stores
    /// in `temp_dir`. Identity adoption needs one: Core refuses it on a
    /// runtime without a store
    /// (`mob_identity_adoption_requires_persistent_runtime`).
    fn rpc_test_store_backed_mob_spec(
        temp_dir: &tempfile::TempDir,
    ) -> Result<MobBootstrapSpec, Box<dyn std::error::Error + Send + Sync>> {
        let mob_id = unique_rpc_test_mob_id();
        let state = temp_dir.path().join("state");
        std::fs::create_dir_all(&state)?;
        let session_store: Arc<dyn meerkat::SessionStore> = Arc::new(
            meerkat_store::SqliteSessionStore::open(state.join("sessions.db"))?,
        );
        let runtime_store: Arc<dyn meerkat_runtime::RuntimeStore> = Arc::new(
            meerkat_runtime::store::SqliteRuntimeStore::new(state.join("runtime.sqlite"))?,
        );
        let blob_store: Arc<dyn meerkat_core::BlobStore> =
            Arc::new(meerkat_store::MemoryBlobStore::new());
        let factory = AgentFactory::new(&state).comms(true);
        let mut builder = meerkat::FactoryAgentBuilder::new(factory, Config::default());
        builder.default_session_store = Some(Arc::new(meerkat_store::StoreAdapter::new(
            session_store.clone(),
        )));
        builder.default_blob_store = Some(blob_store.clone());
        let machine = Arc::new(meerkat_runtime::MeerkatMachine::persistent(
            Arc::clone(&runtime_store),
            Arc::clone(&blob_store),
        )?);
        let session_service = Arc::new(meerkat_session::PersistentSessionService::new(
            builder,
            16,
            session_store,
            runtime_store,
            blob_store,
        ));
        let definition = MobDefinition::from_toml(&format!(
            r#"
[mob]
id = "{mob_id}"

[profiles.worker]
model = "gpt-5.5"
external_addressable = true

[profiles.worker.tools]
comms = true
"#
        ))?;
        Ok(
            MobBootstrapSpec::new(definition, MobStorage::in_memory(), session_service)
                .with_session_runtime_adapter(machine)?
                .with_options(MobBootstrapOptions {
                    allow_ephemeral_sessions: true,
                    notify_orchestrator_on_resume: true,
                    default_llm_client: Some(Arc::new(TestClient::default())),
                }),
        )
    }

    /// Test-only identity bridge seam. Public raw creation deliberately
    /// rejects generated aliases and runtime-owned `agent_identity` labels;
    /// fixtures exercising already-projected identity members must model the
    /// trusted lower plane that the identity runtime itself uses.
    async fn spawn_identity_projection_fixture(
        runtime: &UnifiedRuntime,
        mut spec: SpawnMemberSpec,
    ) -> Result<(), meerkat_mob::MobError> {
        let runtime_alias = spec.identity.to_string();
        spec.identity = crate::member_comms_id::mob_member_id(&runtime_alias);
        Box::pin(runtime.mob_handle().spawn_spec(spec)).await?;
        Ok(())
    }

    fn rpc_reprofile_mob_spec(
        temp_dir: &tempfile::TempDir,
    ) -> Result<MobBootstrapSpec, Box<dyn std::error::Error + Send + Sync>> {
        let session_path = temp_dir.path().join("sessions");
        std::fs::create_dir_all(&session_path)?;
        let factory = AgentFactory::new(&session_path).comms(true);
        let session_service = Arc::new(build_ephemeral_service(factory, Config::default(), 16));
        let definition = MobDefinition::from_toml(&format!(
            r#"
[mob]
id = "rpc-reset-reprofile-test-{}"

[profiles.domain]
model = "gpt-5.5"
external_addressable = true

[profiles.domain.tools]
comms = true

[profiles.security]
model = "gpt-5.5"
external_addressable = true

[profiles.security.tools]
comms = true
shell = true
"#,
            unique_rpc_test_mob_id()
        ))?;
        Ok(
            MobBootstrapSpec::new(definition, MobStorage::in_memory(), session_service)
                .with_options(MobBootstrapOptions {
                    allow_ephemeral_sessions: true,
                    notify_orchestrator_on_resume: true,
                    default_llm_client: Some(Arc::new(TestClient::default())),
                }),
        )
    }

    fn rpc_durable_spec(identity: &str, profile: &str) -> DurableAgentSpec {
        DurableAgentSpec {
            identity: AgentIdentity::parse(identity).expect("valid identity"),
            profile: meerkat_mob::ProfileName::from(profile),
            addressability: AgentAddressability::Addressable,
            display_name: None,
            labels: BTreeMap::new(),
            context: None,
            additional_instructions: Vec::new(),
            initial_message: None,
            runtime_mode_override: None,
            backend: None,
            binding: None,
            placement: None,
        }
    }

    /// A control handler composed without session-service access resolves
    /// no dialable address for a member whose runtime is local: it reports
    /// none rather than inventing one, while the member's peer id and
    /// transport key are still published.
    #[tokio::test]
    async fn lookup_member_without_session_service_reports_no_address_for_a_local_member()
    -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        let temp_dir = tempfile::tempdir()?;
        let runtime = Box::pin(
            UnifiedRuntime::builder()
                .mob_spec(rpc_test_mob_spec(&temp_dir)?)
                .module_config(MetaConfig {
                    modules: Vec::new(),
                    discovery: DiscoverySpec {
                        namespace: "rpc-lookup-no-session-service".to_string(),
                        modules: Vec::new(),
                    },
                    pre_spawn: Vec::new(),
                })
                .timeout(Duration::from_secs(1))
                .build(),
        )
        .await?;
        Box::pin(runtime.spawn(meerkat_mob::SpawnMemberSpec::from_wire(
            "worker".to_string(),
            "lookup-local".to_string(),
            None,
            Some(meerkat_mob::MobRuntimeMode::TurnDriven),
            None,
        )))
        .await
        .map_err(|error| error.to_string())?;
        let response = crate::runtime::cross_mob_control::handle_lookup_member_raw(
            &runtime.mob_handle(),
            None,
            "lookup-local",
        )
        .await
        .map_err(|(code, message)| format!("{code}: {message}"))?;
        match response {
            crate::runtime::cross_mob_control::ControlResponse::Member {
                advertised_address,
                pubkey_b64,
                ..
            } => {
                assert_eq!(advertised_address, None);
                assert!(pubkey_b64.is_some(), "the member's key is still published");
            }
            other => {
                return Err(format!("expected a Member response, got {other:?}").into());
            }
        }
        runtime.shutdown().await;
        Ok(())
    }

    /// `register_peer_runtime` carries the peer mob's session service, so a
    /// same-process cross-mob wire resolves the peer member's dialable
    /// address from that mob (a legacy `register_peer_mob` handle carries
    /// none).
    #[tokio::test]
    async fn registered_peer_runtime_carries_its_session_service()
    -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        let temp_dir = tempfile::tempdir()?;
        let runtime = Box::pin(
            UnifiedRuntime::builder()
                .mob_spec(rpc_test_mob_spec(&temp_dir)?)
                .module_config(MetaConfig {
                    modules: Vec::new(),
                    discovery: DiscoverySpec {
                        namespace: "rpc-peer-runtime-session-service".to_string(),
                        modules: Vec::new(),
                    },
                    pre_spawn: Vec::new(),
                })
                .timeout(Duration::from_secs(1))
                .build(),
        )
        .await?;
        let mob_id = runtime.mob_id();
        runtime
            .register_peer_mob(&mob_id, runtime.mob_handle())
            .await;
        assert!(!runtime.peer_mob_carries_session_service(&mob_id).await);
        runtime.register_peer_runtime(&runtime).await;
        assert!(runtime.peer_mob_carries_session_service(&mob_id).await);
        runtime.shutdown().await;
        Ok(())
    }

    /// On a runtime whose agents keep their provider credentials in a store
    /// the host named, a deploy that runs `rkat` is refused typed, and
    /// nothing else is: a deploy plan, a validation and other methods pass,
    /// as does every request on a runtime without such a store.
    #[test]
    fn a_named_credential_store_refuses_only_an_executing_deploy() {
        let refusal = super::explicit_provider_credentials_refusal(
            true,
            "meta/mobpacks/deploy",
            &json!({ "execute": true }),
            json!(7),
        )
        .expect("an executing deploy is refused");
        assert_eq!(refusal.id, json!(7));
        let error = refusal.error.expect("a typed error");
        assert_eq!(
            (error.code, error.data),
            (
                super::CAPABILITY_UNAVAILABLE_CODE,
                Some(json!({ "kind": "provider_credentials_not_carried" }))
            )
        );
        for (method, params) in [
            ("meta/mobpacks/deploy", json!({ "execute": false })),
            ("meta/mobpacks/deploy", json!({})),
            ("meta/mobpacks/validate", json!({ "rkat_validate": true })),
            ("meta/mobpacks/deploy_command", json!({ "execute": true })),
        ] {
            assert!(
                super::explicit_provider_credentials_refusal(true, method, &params, json!(7))
                    .is_none(),
                "{method} {params}"
            );
        }
        assert!(
            super::explicit_provider_credentials_refusal(
                false,
                "meta/mobpacks/deploy",
                &json!({ "execute": true }),
                json!(7),
            )
            .is_none()
        );
    }

    /// A runtime recorded as holding a host-chosen provider credential store
    /// refuses an executing deploy on its own RPC before anything runs; it
    /// still answers the deploy plan.
    #[tokio::test]
    async fn a_runtime_with_a_named_credential_store_refuses_an_executing_deploy()
    -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        let temp_dir = tempfile::tempdir()?;
        let mut runtime = Box::pin(
            UnifiedRuntime::builder()
                .mob_spec(rpc_test_mob_spec(&temp_dir)?)
                .module_config(MetaConfig {
                    modules: Vec::new(),
                    discovery: DiscoverySpec {
                        namespace: "rpc-named-credential-store-test".to_string(),
                        modules: Vec::new(),
                    },
                    pre_spawn: Vec::new(),
                })
                .timeout(Duration::from_secs(1))
                .build(),
        )
        .await?;
        runtime.set_explicit_provider_credentials(true);
        let deploy = |execute: bool| {
            json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "meta/mobpacks/deploy",
                "params": { "execute": execute },
            })
            .to_string()
        };

        let refused: Value = serde_json::from_str(
            &handle_unified_rpc_json(&runtime, &deploy(true), Duration::from_secs(1), None, None)
                .await,
        )?;
        assert_eq!(
            refused["error"]["code"],
            json!(super::CAPABILITY_UNAVAILABLE_CODE),
            "{refused:#?}"
        );
        assert_eq!(
            refused["error"]["data"]["kind"],
            json!("provider_credentials_not_carried"),
            "{refused:#?}"
        );
        let planned: Value = serde_json::from_str(
            &handle_unified_rpc_json(&runtime, &deploy(false), Duration::from_secs(1), None, None)
                .await,
        )?;
        assert_ne!(
            planned["error"]["data"]["kind"],
            json!("provider_credentials_not_carried"),
            "{planned:#?}"
        );
        let _ = runtime.mob_handle().stop().await;
        Ok(())
    }

    /// `_system` is the reserved runtime-plane console identity: the
    /// aggregator exempts it from the roster-visibility gate and identity
    /// namespacing (memory.* sink attribution), so a member spawned under
    /// that name would emit frames indistinguishable from runtime events
    /// and bypass the per-member hidden gate. The spawn surface must
    /// reject the name outright.
    #[tokio::test]
    async fn unified_rpc_spawn_rejects_reserved_system_identity()
    -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        let temp_dir = tempfile::tempdir()?;
        let runtime = Box::pin(
            UnifiedRuntime::builder()
                .mob_spec(rpc_test_mob_spec(&temp_dir)?)
                .module_config(MetaConfig {
                    modules: Vec::new(),
                    discovery: DiscoverySpec {
                        namespace: "rpc-reserved-identity-test".to_string(),
                        modules: Vec::new(),
                    },
                    pre_spawn: Vec::new(),
                })
                .timeout(Duration::from_secs(1))
                .build(),
        )
        .await?;

        let response: Value = serde_json::from_str(
            &handle_unified_rpc_json(
                &runtime,
                &json!({
                    "jsonrpc": "2.0",
                    "id": 1,
                    "method": "meta/spawn_member",
                    "params": {
                        "profile": "worker",
                        "meerkat_id": crate::console_contracts::SYSTEM_EVENT_IDENTITY,
                    },
                })
                .to_string(),
                Duration::from_secs(1),
                None,
                None,
            )
            .await,
        )?;

        assert_eq!(response["error"]["code"], json!(-32602), "{response:#?}");
        assert!(
            response["error"]["message"]
                .as_str()
                .is_some_and(|message| message.contains("reserved")),
            "rejection must name the reservation: {response:#?}"
        );
        let _ = runtime.mob_handle().stop().await;
        Ok(())
    }

    async fn reservation_test_runtime(
        temp_dir: &tempfile::TempDir,
        namespace: &str,
    ) -> Result<UnifiedRuntime, Box<dyn std::error::Error + Send + Sync>> {
        Ok(Box::pin(
            UnifiedRuntime::builder()
                .mob_spec(rpc_test_mob_spec(temp_dir)?)
                .module_config(MetaConfig {
                    modules: Vec::new(),
                    discovery: DiscoverySpec {
                        namespace: namespace.to_string(),
                        modules: Vec::new(),
                    },
                    pre_spawn: Vec::new(),
                })
                .timeout(Duration::from_secs(1))
                .build(),
        )
        .await?)
    }

    /// A gateway runtime with one identity-first member, for a row that
    /// drives a stdio live method which names the member: `identity` is
    /// registered with the identity runtime `identity_ctx` carries and bound
    /// to its roster row's session, so the live arm of the stdio dispatch
    /// takes the member's identity authority for the request.
    #[cfg(feature = "openai-live")]
    pub(crate) struct IdentityFirstLiveMember {
        pub(crate) runtime: Arc<UnifiedRuntime>,
        pub(crate) identity_ctx: IdentityFirstContext,
        pub(crate) identity: &'static str,
        _state: tempfile::TempDir,
    }

    /// [`IdentityFirstLiveMember`] in a mob of its own, under `namespace`.
    #[cfg(feature = "openai-live")]
    pub(crate) async fn identity_first_live_member_for_test(
        namespace: &str,
    ) -> Result<IdentityFirstLiveMember, Box<dyn std::error::Error + Send + Sync>> {
        let state = tempfile::tempdir()?;
        let runtime = reservation_test_runtime(&state, namespace).await?;
        let identity = "review:live-member";
        spawn_identity_projection_fixture(
            &runtime,
            SpawnMemberSpec::from_wire(
                "worker".to_string(),
                identity.to_string(),
                None,
                None,
                None,
            )
            .with_labels(BTreeMap::from([(
                "agent_identity".to_string(),
                identity.to_string(),
            )])),
        )
        .await?;
        let session = runtime
            .mob_handle()
            .resolve_bridge_session_id(&crate::member_comms_id::mob_member_id(identity))
            .await
            .ok_or("the member's roster row has a bridge session")?;
        let identity_ctx = identity_first_context_holding_for_test(
            &runtime, namespace, identity, "worker", session,
        )
        .await?;
        Ok(IdentityFirstLiveMember {
            runtime: Arc::new(runtime),
            identity_ctx,
            identity,
            _state: state,
        })
    }

    /// The identity-first context of an identity runtime that holds
    /// `identity`, a member of `runtime`'s mob under `profile`, live on
    /// `session`: the live arm of the stdio dispatch runs a request that
    /// names the member under its identity authority. The context is
    /// refused if the identity runtime answers no such authority.
    #[cfg(feature = "openai-live")]
    pub(crate) async fn identity_first_context_holding_for_test(
        runtime: &UnifiedRuntime,
        namespace: &str,
        identity: &str,
        profile: &str,
        session: meerkat_core::types::SessionId,
    ) -> Result<IdentityFirstContext, Box<dyn std::error::Error + Send + Sync>> {
        let core_bridge = Arc::new(CoreReadsBridge::default());
        let identity_runtime = Arc::new(IdentityRuntime::new(IdentityRuntimeConfig {
            continuity_store: Arc::new(LocalContinuityStore::in_memory()?),
            lease_provider: Arc::new(LocalLeaseProvider::new()),
            runtime_instance_id: namespace.to_string(),
            has_runtime_store: true,
            durability_policy: DurabilityPolicy::SyncWriteThrough,
            bridge: Some(core_bridge.clone()),
            default_timeout: None,
        }));
        register_live(
            &identity_runtime,
            &core_bridge.core,
            rpc_durable_spec(identity, profile),
            1,
            session,
        )
        .await?;
        if identity_runtime
            .member_alias_lifecycle_target(identity)
            .await?
            .is_none()
        {
            return Err("the identity runtime must hold the member".into());
        }
        Ok(IdentityFirstContext {
            runtime: crate::identity_first::PublicIdentityRuntime::new(
                identity_runtime,
                runtime.mob_runtime().clone(),
            ),
            roster_provider: Arc::new(EmptyRosterProvider),
            topology_provider: None,
            customizer: None,
            agent_memory_provider: None,
            mob_definition: Some(runtime.mob_handle().definition().clone()),
            transcript_edit_service: None,
            compaction_floors: None,
        })
    }

    /// An `openai-live` gateway with no live handler answers a stdio
    /// `live/webrtc/answer`, sent as the SDKs send it, with the typed
    /// `live_unavailable` refusal every `meta/live/*` method answers there.
    /// The method is a live method, not a call of a module named `live`.
    #[cfg(feature = "openai-live")]
    #[tokio::test]
    async fn stdio_live_webrtc_answer_without_a_live_handler_answers_live_unavailable()
    -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        let temp_dir = tempfile::tempdir()?;
        let runtime = reservation_test_runtime(&temp_dir, "rpc-live-answer-unavailable").await?;
        let response: Value = serde_json::from_str(
            &handle_unified_rpc_json(
                &runtime,
                &json!({
                    "jsonrpc": "2.0",
                    "id": 1,
                    "method": "live/webrtc/answer",
                    "params": {
                        "identity": "worker-1",
                        "channel_id": "no-such-channel",
                        "pending_receipt": "no-such-pending-receipt",
                        "readiness_receipt": "no-such-readiness-receipt",
                        "token": "no-such-token",
                        "offer_sdp": "v=0\r\n",
                    },
                })
                .to_string(),
                Duration::from_secs(1),
                None,
                None,
            )
            .await,
        )?;
        let _ = runtime.mob_handle().stop().await;
        assert_eq!(
            response["error"],
            json!({
                "code": crate::live_wiring::LIVE_UNAVAILABLE_CODE,
                "message": "live sessions are not available on this gateway",
                "data": { "kind": crate::live_wiring::LIVE_UNAVAILABLE_KIND },
            }),
            "a stdio live/webrtc/answer with no live handler must answer live_unavailable: \
             {response}"
        );
        Ok(())
    }

    /// An `openai-live` gateway with a live handler hands a stdio
    /// `live/webrtc/answer` to that handler. The handler here has no answer
    /// transport, so the request ends in the refusal only the live answer
    /// handler gives.
    #[cfg(feature = "openai-live")]
    #[tokio::test]
    async fn stdio_live_webrtc_answer_reaches_the_live_handler()
    -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        let temp_dir = tempfile::tempdir()?;
        let runtime = reservation_test_runtime(&temp_dir, "rpc-live-answer-handler").await?;
        let persistence = meerkat::PersistenceBundle::new(
            Arc::new(meerkat::MemoryStore::new()),
            Arc::new(meerkat_runtime::InMemoryRuntimeStore::new()),
            Arc::new(meerkat_store::MemoryBlobStore::new()),
        )
        .expect("live handler fixture persistence");
        let live_state = tempfile::tempdir()?;
        let factory = AgentFactory::new(live_state.path()).builtins(false);
        let mut builder = meerkat::FactoryAgentBuilder::new(factory.clone(), Config::default());
        builder.default_llm_client = Some(Arc::new(TestClient::default()));
        let (service, machine) =
            meerkat::surface::build_runtime_backed_service(builder, 4, persistence)
                .expect("compose the live handler fixture's service");
        let service = Arc::new(service);
        let context = Arc::new(crate::live_wiring::attach_live(
            Arc::clone(&service),
            Arc::clone(&machine),
            &factory,
            Config::default(),
            "ws://127.0.0.1/stdio-live-answer".to_string(),
            None,
        ));
        let live = crate::live_wiring::live_rpc_handler(context, Arc::clone(&service), machine);
        let response: Value = serde_json::from_str(
            &super::handle_unified_rpc_json_with_live(
                &runtime,
                &json!({
                    "jsonrpc": "2.0",
                    "id": 2,
                    "method": "live/webrtc/answer",
                    "params": {
                        "channel_id": "no-such-channel",
                        "token": "no-such-token",
                        "offer_sdp": "v=0\r\n",
                    },
                })
                .to_string(),
                Duration::from_secs(5),
                None,
                None,
                Some(&live),
            )
            .await,
        )?;
        service.shutdown().await;
        let _ = runtime.mob_handle().stop().await;
        assert_eq!(
            response["error"],
            json!({
                "code": super::CAPABILITY_UNAVAILABLE_CODE,
                "message": "experimental live WebRTC answer transport is not available",
            }),
            "a stdio live/webrtc/answer must reach the live answer handler: {response}"
        );
        Ok(())
    }

    /// The loaded-module arm of the stdio dispatch still takes every other
    /// method with a slash outside `meta/`, a name under `live/` that is not
    /// a live method included: with no such module loaded each answers
    /// `-32601` naming the module. On a build without `openai-live` that
    /// includes `live/webrtc/answer`, which is no live method there.
    #[tokio::test]
    async fn stdio_module_calls_still_reach_the_loaded_module_arm()
    -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        let temp_dir = tempfile::tempdir()?;
        let runtime = reservation_test_runtime(&temp_dir, "rpc-module-arm").await?;
        let mut calls = vec![("calendar/list", "calendar"), ("live/status", "live")];
        if cfg!(not(feature = "openai-live")) {
            calls.push(("live/webrtc/answer", "live"));
        }
        let mut answers = Vec::new();
        let mut expected = Vec::new();
        for (method, module) in calls {
            let response: Value = serde_json::from_str(
                &handle_unified_rpc_json(
                    &runtime,
                    &json!({"jsonrpc": "2.0", "id": 3, "method": method, "params": {}}).to_string(),
                    Duration::from_secs(1),
                    None,
                    None,
                )
                .await,
            )?;
            answers.push((method, response["error"].clone()));
            expected.push((
                method,
                json!({"code": -32601, "message": format!("Module '{module}' not loaded")}),
            ));
        }
        let _ = runtime.mob_handle().stop().await;
        assert_eq!(answers, expected);
        Ok(())
    }

    /// What a stdio `live/webrtc/answer` answers on a gateway with no live
    /// handler and no module named `live`, by build. The released gateways
    /// are built with `openai-live`: there it is a live method and answers
    /// the typed `live_unavailable` refusal. A build without the feature has
    /// no such live method and answers as a call of a module named `live`.
    #[tokio::test]
    async fn stdio_live_webrtc_answer_answers_by_the_build()
    -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        let temp_dir = tempfile::tempdir()?;
        let runtime = reservation_test_runtime(&temp_dir, "rpc-live-answer-by-build").await?;
        let response: Value = serde_json::from_str(
            &handle_unified_rpc_json(
                &runtime,
                &json!({
                    "jsonrpc": "2.0",
                    "id": 4,
                    "method": "live/webrtc/answer",
                    "params": {
                        "channel_id": "no-such-channel",
                        "token": "no-such-token",
                        "offer_sdp": "v=0\r\n",
                    },
                })
                .to_string(),
                Duration::from_secs(1),
                None,
                None,
            )
            .await,
        )?;
        let _ = runtime.mob_handle().stop().await;
        let expected = if cfg!(feature = "openai-live") {
            json!({
                "code": -32050,
                "message": "live sessions are not available on this gateway",
                "data": {"kind": "live_unavailable"},
            })
        } else {
            json!({"code": -32601, "message": "Module 'live' not loaded"})
        };
        assert_eq!(response["error"], expected, "{response}");
        Ok(())
    }

    /// The stdio dispatch gives a method with a slash to one arm only: a
    /// live method to the live arm, any other method outside `meta/` to the
    /// loaded-module arm. `live/webrtc/answer` is a live method on an
    /// `openai-live` build and a module call on a build without it.
    #[test]
    fn the_stdio_dispatch_gives_a_live_method_to_the_live_arm_only() {
        let answer_is_live = cfg!(feature = "openai-live");
        assert_eq!(
            super::is_stdio_live_method("live/webrtc/answer"),
            answer_is_live
        );
        assert_eq!(
            super::is_stdio_module_method("live/webrtc/answer"),
            !answer_is_live
        );
        for method in [
            "meta/live/open",
            "meta/live/status",
            "meta/live/playback_owner/register",
        ] {
            assert!(super::is_stdio_live_method(method), "{method}");
            assert!(!super::is_stdio_module_method(method), "{method}");
        }
        for method in [
            "calendar/list",
            "live/status",
            "live/webrtc",
            "live/webrtc/answer/extra",
        ] {
            assert!(super::is_stdio_module_method(method), "{method}");
            assert!(!super::is_stdio_live_method(method), "{method}");
        }
        for method in ["meta/status", "meta/send", "status"] {
            assert!(!super::is_stdio_module_method(method), "{method}");
            assert!(!super::is_stdio_live_method(method), "{method}");
        }
    }

    /// Source guard: the stdio dispatch decides its loaded-module arm and
    /// its live arm by the two predicates alone. An inline test of a
    /// method's slash, or of a live method's name, in the dispatch could
    /// claim a live method as a module call again.
    #[test]
    fn the_stdio_dispatch_guards_its_module_and_live_arms_by_the_predicates() {
        let source = include_str!("rpc.rs");
        let start = source
            .find("\nasync fn handle_unified_rpc_json_inner(")
            .expect("the stdio dispatch");
        let rest = &source[start..];
        // The function ends at its closing brace in the first column.
        let end = rest.find("\n}\n").expect("the stdio dispatch ends");
        let dispatch = &rest[..end];
        assert_eq!(
            dispatch
                .matches("method if is_stdio_module_method(method) =>")
                .count(),
            1,
            "the loaded-module arm is guarded by is_stdio_module_method"
        );
        assert_eq!(
            dispatch
                .matches("method if is_stdio_live_method(method) =>")
                .count(),
            1,
            "the live arm is guarded by is_stdio_live_method"
        );
        for inline in [
            "method.contains('/')",
            "method.starts_with(\"meta/live/\")",
            "\"live/webrtc/answer\"",
        ] {
            assert!(
                !dispatch.contains(inline),
                "the stdio dispatch tests `{inline}` inline; decide it in is_stdio_live_method \
                 or is_stdio_module_method"
            );
        }
    }

    /// The console treats frames under `_system` and `__console__` as the
    /// runtime's own events, so no member may take either. The RPC spawn
    /// refuses both, including spellings that become one once trimmed.
    #[tokio::test]
    async fn unified_rpc_spawn_refuses_every_runtime_plane_member_id()
    -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        let temp_dir = tempfile::tempdir()?;
        let runtime = reservation_test_runtime(&temp_dir, "rpc-runtime-plane-spawn").await?;
        for (request_id, meerkat_id) in
            [(1, "__console__"), (2, " _system"), (3, "_system\u{2003}")]
        {
            let response: Value = serde_json::from_str(
                &handle_unified_rpc_json(
                    &runtime,
                    &json!({
                        "jsonrpc": "2.0",
                        "id": request_id,
                        "method": "meta/spawn_member",
                        "params": { "profile": "worker", "meerkat_id": meerkat_id },
                    })
                    .to_string(),
                    Duration::from_secs(1),
                    None,
                    None,
                )
                .await,
            )?;
            assert_eq!(
                response["error"]["code"],
                json!(-32602),
                "{meerkat_id:?}: {response:#?}"
            );
            assert!(
                response["error"]["message"]
                    .as_str()
                    .is_some_and(|message| message.contains("reserved")),
                "{meerkat_id:?}: the refusal names the reservation: {response:#?}"
            );
        }
        assert!(
            runtime.mob_handle().list_members().await.is_empty(),
            "no member took a runtime-plane identity"
        );
        let status: Value = serde_json::from_str(
            &handle_unified_rpc_json(
                &runtime,
                &json!({"jsonrpc": "2.0", "id": 9, "method": "meta/status"}).to_string(),
                Duration::from_secs(1),
                None,
                None,
            )
            .await,
        )?;
        assert!(status["result"].is_object(), "{status:#?}");
        assert!(
            status["result"].get("reserved_identity_members").is_none(),
            "meta/status omits the field when no member holds a reserved identity: {status:#?}"
        );
        let _ = runtime.mob_handle().stop().await;
        Ok(())
    }

    /// The stdio `meta/status` of `runtime`.
    async fn unified_rpc_status(
        runtime: &UnifiedRuntime,
    ) -> Result<Value, Box<dyn std::error::Error + Send + Sync>> {
        Ok(serde_json::from_str(
            &handle_unified_rpc_json(
                runtime,
                &json!({"jsonrpc": "2.0", "id": 1, "method": "meta/status"}).to_string(),
                Duration::from_secs(1),
                None,
                None,
            )
            .await,
        )?)
    }

    /// The stdio `meta/status` names why a mob's actor stopped, beside
    /// `mob_state`, which stays the last phase the actor published: a
    /// fail-stopped actor keeps its last live phase, so the phase alone reads
    /// a stopped mob as running. A running mob's status names no failure.
    #[tokio::test(flavor = "multi_thread")]
    async fn unified_rpc_status_names_a_stopped_mob_actors_failure()
    -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        let running_dir = tempfile::tempdir()?;
        let running = reservation_test_runtime(&running_dir, "rpc-status-running").await?;
        let status = unified_rpc_status(&running).await?;
        assert!(
            status["result"].get("mob_failure").is_none(),
            "a running mob's status names no failure: {status:#?}"
        );
        let _ = running.mob_handle().stop().await;

        let stopped_dir = tempfile::tempdir()?;
        let mob_id = unique_rpc_test_mob_id();
        meerkat_mob::fail_stop_next_actor_start_for_test(&meerkat_mob::MobId::from(
            mob_id.as_str(),
        ));
        let stopped = Box::pin(
            UnifiedRuntime::builder()
                .mob_spec(rpc_test_mob_spec_for(&stopped_dir, &mob_id)?)
                .module_config(MetaConfig {
                    modules: Vec::new(),
                    discovery: DiscoverySpec {
                        namespace: "rpc-status-fail-stopped".to_string(),
                        modules: Vec::new(),
                    },
                    pre_spawn: Vec::new(),
                })
                .timeout(Duration::from_secs(1))
                .build(),
        )
        .await?;
        tokio::time::timeout(
            Duration::from_secs(30),
            stopped.mob_handle().actor_task_watch().wait(),
        )
        .await?;
        let status = unified_rpc_status(&stopped).await?;
        assert!(
            status["result"]["mob_failure"]
                .as_str()
                .is_some_and(|failure| !failure.is_empty()),
            "the stopped actor's failure is named: {status:#?}"
        );
        assert!(
            matches!(
                status["result"]["mob_state"].as_str(),
                Some("Some(Creating)" | "Some(Running)")
            ),
            "mob_state stays the last phase: {status:#?}"
        );
        Ok(())
    }

    /// `meta/ensure_member` with a `resume_session_id` reaches Core as a
    /// resume, which the spawn customizer guard admits, so the method's own
    /// check is what refuses a runtime-plane identity there.
    #[tokio::test]
    async fn unified_rpc_ensure_with_a_resume_session_refuses_runtime_plane_identities()
    -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        let temp_dir = tempfile::tempdir()?;
        let runtime = reservation_test_runtime(&temp_dir, "rpc-runtime-plane-resume").await?;
        let ensure = |request_id: u64, params: Value| {
            let request = json!({
                "jsonrpc": "2.0",
                "id": request_id,
                "method": "meta/ensure_member",
                "params": params,
            })
            .to_string();
            let runtime = &runtime;
            async move {
                handle_unified_rpc_json(runtime, &request, Duration::from_secs(5), None, None).await
            }
        };
        let seated: Value = serde_json::from_str(
            &ensure(1, json!({ "role": "worker", "agent_identity": "alice" })).await,
        )?;
        assert!(seated["error"].is_null(), "alice is seated: {seated:#?}");
        let session = runtime
            .mob_handle()
            .resolve_bridge_session_id(&meerkat_mob::AgentIdentity::from("alice"))
            .await
            .ok_or("alice has a session")?;
        for (request_id, agent_identity) in [(2, "__console__"), (3, "_system")] {
            let ensured: Value = serde_json::from_str(
                &ensure(
                    request_id,
                    json!({
                        "role": "worker",
                        "agent_identity": agent_identity,
                        "resume_session_id": session.to_string(),
                    }),
                )
                .await,
            )?;
            assert_eq!(
                ensured["error"]["code"],
                json!(-32602),
                "{agent_identity}: {ensured:#?}"
            );
            assert!(
                ensured["error"]["message"]
                    .as_str()
                    .is_some_and(|message| message.contains("reserved")),
                "{agent_identity}: the refusal names the reservation: {ensured:#?}"
            );
        }
        let members = runtime.mob_handle().list_members().await;
        assert!(
            members
                .iter()
                .all(|member| member.agent_identity.as_str() == "alice"),
            "no member took a runtime-plane identity: {members:?}"
        );
        let _ = runtime.mob_handle().stop().await;
        Ok(())
    }

    /// The Rust spawn API, its batch form and the declarative roster
    /// reconcile refuse the runtime-plane identities before any member exists.
    #[tokio::test]
    async fn unified_runtime_spawn_and_reconcile_refuse_runtime_plane_member_ids()
    -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        let temp_dir = tempfile::tempdir()?;
        let runtime = reservation_test_runtime(&temp_dir, "rust-runtime-plane-spawn").await?;
        let spawned = Box::pin(runtime.spawn(SpawnMemberSpec::new("worker", "__console__"))).await;
        assert!(spawned.is_err(), "spawn refuses `__console__`");
        let batch = Box::pin(runtime.spawn_many(vec![
            SpawnMemberSpec::new("worker", "batch-ok"),
            SpawnMemberSpec::new("worker", "_system"),
        ]))
        .await;
        assert!(
            batch.is_err(),
            "spawn_many refuses a batch naming `_system`"
        );
        let reconciled =
            Box::pin(runtime.reconcile(vec![SpawnMemberSpec::new("worker", "__console__")])).await;
        assert!(
            reconciled.is_err(),
            "reconcile refuses a desired `__console__` member"
        );
        assert!(
            runtime.mob_handle().list_members().await.is_empty(),
            "no member took a runtime-plane identity"
        );
        let _ = runtime.mob_handle().stop().await;
        Ok(())
    }

    #[tokio::test]
    async fn unified_rpc_spawn_member_rejects_generated_runtime_alias_namespace()
    -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        let temp_dir = tempfile::tempdir()?;
        let runtime = Box::pin(
            UnifiedRuntime::builder()
                .mob_spec(rpc_test_mob_spec(&temp_dir)?)
                .module_config(MetaConfig {
                    modules: Vec::new(),
                    discovery: DiscoverySpec {
                        namespace: "rpc-generated-alias-reservation-test".to_string(),
                        modules: Vec::new(),
                    },
                    pre_spawn: Vec::new(),
                })
                .timeout(Duration::from_secs(1))
                .build(),
        )
        .await?;

        let response: Value = serde_json::from_str(
            &handle_unified_rpc_json(
                &runtime,
                &json!({
                    "jsonrpc": "2.0",
                    "id": 1,
                    "method": "meta/spawn_member",
                    "params": {
                        "profile": "worker",
                        "meerkat_id": "rt:user:forged:0",
                    },
                })
                .to_string(),
                Duration::from_secs(1),
                None,
                None,
            )
            .await,
        )?;

        assert_eq!(response["error"]["code"], json!(-32602), "{response:#?}");
        assert!(
            response["error"]["message"]
                .as_str()
                .is_some_and(|message| message.contains("reserved")),
            "generated aliases must be rejected at admission: {response:#?}"
        );
        assert!(
            runtime.mob_handle().list_members().await.is_empty(),
            "reserved namespace rejection must happen before raw member spawn"
        );
        let _ = runtime.mob_handle().stop().await;
        Ok(())
    }

    #[tokio::test]
    async fn unified_rpc_spawn_holds_explicit_identity_context_alias_reservation()
    -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        let temp_dir = tempfile::tempdir()?;
        let runtime = Box::pin(
            UnifiedRuntime::builder()
                .mob_spec(rpc_test_mob_spec(&temp_dir)?)
                .module_config(MetaConfig {
                    modules: Vec::new(),
                    discovery: DiscoverySpec {
                        namespace: "rpc-explicit-identity-context-reservation-test".to_string(),
                        modules: Vec::new(),
                    },
                    pre_spawn: Vec::new(),
                })
                .timeout(Duration::from_secs(1))
                .build(),
        )
        .await?;
        assert!(runtime.identity_runtime().is_none());

        let identity_runtime = Arc::new(IdentityRuntime::new(IdentityRuntimeConfig {
            continuity_store: Arc::new(LocalContinuityStore::in_memory()?),
            lease_provider: Arc::new(LocalLeaseProvider::new()),
            runtime_instance_id: "rpc-explicit-identity-context-reservation-test".to_string(),
            has_runtime_store: true,
            durability_policy: DurabilityPolicy::SyncWriteThrough,
            bridge: None,
            default_timeout: None,
        }));
        let identity_ctx = IdentityFirstContext {
            runtime: crate::identity_first::PublicIdentityRuntime::new(
                identity_runtime.clone(),
                runtime.mob_runtime().clone(),
            ),
            roster_provider: Arc::new(EmptyRosterProvider),
            topology_provider: None,
            customizer: None,
            agent_memory_provider: None,
            mob_definition: Some(runtime.mob_handle().definition().clone()),
            transcript_edit_service: None,
            compaction_floors: None,
        };
        let held_lock = identity_runtime
            .raw_member_alias_lock("compat-worker")
            .await
            .lock_owned()
            .await;
        let request = json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "meta/spawn_member",
            "params": {
                "profile": "worker",
                "meerkat_id": " compat-worker ",
            },
        })
        .to_string();

        assert!(
            tokio::time::timeout(
                Duration::from_millis(25),
                handle_unified_rpc_json(
                    &runtime,
                    &request,
                    Duration::from_secs(1),
                    None,
                    Some(&identity_ctx),
                ),
            )
            .await
            .is_err(),
            "explicit identity authority must block the raw spawn on its canonical alias lock"
        );
        drop(held_lock);

        let response: Value = serde_json::from_str(
            &tokio::time::timeout(
                Duration::from_secs(2),
                handle_unified_rpc_json(
                    &runtime,
                    &request,
                    Duration::from_secs(1),
                    None,
                    Some(&identity_ctx),
                ),
            )
            .await?,
        )?;
        assert!(response["error"].is_null(), "{response:#?}");
        assert_eq!(response["result"]["meerkat_id"], json!("compat-worker"));

        let _ = runtime.mob_handle().stop().await;
        Ok(())
    }

    #[tokio::test]
    async fn unified_rpc_rejects_encoded_roster_ingress_and_authoritative_identity_labels()
    -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        let temp_dir = tempfile::tempdir()?;
        let runtime = Box::pin(
            UnifiedRuntime::builder()
                .mob_spec(rpc_test_mob_spec(&temp_dir)?)
                .module_config(MetaConfig {
                    modules: Vec::new(),
                    discovery: DiscoverySpec {
                        namespace: "rpc-public-alias-ingress-test".to_string(),
                        modules: Vec::new(),
                    },
                    pre_spawn: Vec::new(),
                })
                .timeout(Duration::from_secs(1))
                .build(),
        )
        .await?;

        let encoded = crate::member_comms_id::mob_member_id_str("rt:secret:0");
        let encoded_response: Value = serde_json::from_str(
            &handle_unified_rpc_json(
                &runtime,
                &json!({
                    "jsonrpc": "2.0",
                    "id": 1,
                    "method": "meta/get_member",
                    "params": { "member_id": encoded.as_ref() },
                })
                .to_string(),
                Duration::from_secs(1),
                None,
                None,
            )
            .await,
        )?;
        assert_eq!(
            encoded_response["error"]["code"],
            json!(-32602),
            "encoded roster spelling must be rejected before resolution: {encoded_response:#?}"
        );

        let forged_label_response: Value = serde_json::from_str(
            &handle_unified_rpc_json(
                &runtime,
                &json!({
                    "jsonrpc": "2.0",
                    "id": 2,
                    "method": "meta/ensure_member",
                    "params": {
                        "role": "worker",
                        "agent_identity": "raw-worker",
                        "labels": { "agent_identity": "secret" },
                    },
                })
                .to_string(),
                Duration::from_secs(1),
                None,
                None,
            )
            .await,
        )?;
        assert_eq!(
            forged_label_response["error"]["code"],
            json!(-32602),
            "raw creation must not mint runtime-authoritative identity labels: {forged_label_response:#?}"
        );
        assert!(runtime.mob_handle().list_members().await.is_empty());

        let _ = runtime.mob_handle().stop().await;
        Ok(())
    }

    #[tokio::test]
    async fn unified_capabilities_separate_mobpack_authoring_from_runtime_controls()
    -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        let temp_dir = tempfile::tempdir()?;
        let runtime = Box::pin(
            UnifiedRuntime::builder()
                .mob_spec(rpc_test_mob_spec(&temp_dir)?)
                .module_config(MetaConfig {
                    modules: Vec::new(),
                    discovery: DiscoverySpec {
                        namespace: "rpc-authoring-capabilities-test".to_string(),
                        modules: Vec::new(),
                    },
                    pre_spawn: Vec::new(),
                })
                .timeout(Duration::from_secs(1))
                .build(),
        )
        .await?;

        let response: Value = serde_json::from_str(
            &handle_unified_rpc_json(
                &runtime,
                &json!({
                    "jsonrpc": "2.0",
                    "id": 1,
                    "method": "meta/capabilities",
                })
                .to_string(),
                Duration::from_secs(1),
                None,
                None,
            )
            .await,
        )?;

        assert!(response["error"].is_null(), "{response:#?}");
        let methods = response["result"]["methods"]
            .as_array()
            .expect("methods array")
            .iter()
            .filter_map(Value::as_str)
            .collect::<Vec<_>>();
        for method in super::MOBPACK_AUTHORING_METHODS {
            assert!(
                methods.contains(method),
                "missing authoring method {method}"
            );
        }
        assert_eq!(
            response["result"]["authoring_capabilities"]["domain"],
            json!("mobpack_authoring")
        );
        assert_eq!(
            response["result"]["authoring_capabilities"]["runtime_mutation"],
            json!(false)
        );
        assert_eq!(
            response["result"]["authoring_capabilities"]["host_mutation_methods"]["meta/mobpacks/deploy"],
            json!("when execute=true, writes a mobpack archive and runs rkat mob run on the host")
        );
        assert_eq!(
            response["result"]["authoring_capabilities"]["methods"]
                .as_array()
                .expect("authoring methods")
                .iter()
                .filter_map(Value::as_str)
                .collect::<Vec<_>>(),
            super::MOBPACK_AUTHORING_METHODS
        );
        assert_eq!(
            response["result"]["authoring_capabilities"]["deploy_command"],
            json!("rkat mob run")
        );

        Ok(())
    }

    /// A library-mode runtime built without `schedule_store(...)`: no schedule
    /// store and no schedule host exist behind it.
    async fn schedule_tools_test_runtime(
        temp_dir: &tempfile::TempDir,
        namespace: &str,
    ) -> Result<UnifiedRuntime, Box<dyn std::error::Error + Send + Sync>> {
        let runtime = Box::pin(
            UnifiedRuntime::builder()
                .mob_spec(rpc_test_mob_spec(temp_dir)?)
                .module_config(MetaConfig {
                    modules: Vec::new(),
                    discovery: DiscoverySpec {
                        namespace: namespace.to_string(),
                        modules: Vec::new(),
                    },
                    pre_spawn: Vec::new(),
                })
                .timeout(Duration::from_secs(1))
                .build(),
        )
        .await?;
        Ok(runtime)
    }

    #[tokio::test]
    async fn unified_rpc_serves_the_schedule_tool_definitions_without_a_schedule_store()
    -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        let temp_dir = tempfile::tempdir()?;
        let runtime =
            schedule_tools_test_runtime(&temp_dir, "rpc-schedule-tools-serve-test").await?;

        let response: Value = serde_json::from_str(
            &handle_unified_rpc_json(
                &runtime,
                &json!({
                    "jsonrpc": "2.0",
                    "id": 1,
                    "method": "meta/schedule/tools",
                })
                .to_string(),
                Duration::from_secs(1),
                None,
                None,
            )
            .await,
        )?;
        let _ = runtime.mob_handle().stop().await;

        assert!(response["error"].is_null(), "{response:#?}");
        // Meerkat's own `schedule/tools` result, unchanged.
        assert_eq!(
            response["result"],
            json!({ "tools": meerkat::schedule_tools_list() })
        );
        let tools = response["result"]["tools"].as_array().expect("tools array");
        let names = tools
            .iter()
            .map(|tool| tool["name"].as_str().unwrap_or_default())
            .collect::<Vec<_>>();
        assert_eq!(names, meerkat_schedule::schedule_tool_names());
        assert!(
            tools.iter().all(|tool| tool["inputSchema"].is_object()),
            "{response:#?}"
        );
        Ok(())
    }

    #[tokio::test]
    async fn unified_capabilities_advertise_schedule_tools()
    -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        let temp_dir = tempfile::tempdir()?;
        let runtime =
            schedule_tools_test_runtime(&temp_dir, "rpc-schedule-tools-capabilities-test").await?;

        let capabilities: Value = serde_json::from_str(
            &handle_unified_rpc_json(
                &runtime,
                &json!({
                    "jsonrpc": "2.0",
                    "id": 1,
                    "method": "meta/capabilities",
                })
                .to_string(),
                Duration::from_secs(1),
                None,
                None,
            )
            .await,
        )?;
        let _ = runtime.mob_handle().stop().await;

        let advertised = capabilities["result"]["methods"]
            .as_array()
            .expect("methods array")
            .iter()
            .filter(|method| method.as_str() == Some("meta/schedule/tools"))
            .count();
        assert_eq!(advertised, 1, "{capabilities:#?}");
        Ok(())
    }

    /// A gateway that judges the `mob_id` of a request says so: the feature
    /// capabilities of `meta/capabilities` hold `mob_addressing`, once. A
    /// client sends the id only to a gateway that lists it. `hosted_mobs` is
    /// not listed: no method that hosts another mob exists.
    #[tokio::test]
    async fn unified_capabilities_list_mob_addressing()
    -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        let temp_dir = tempfile::tempdir()?;
        let runtime =
            schedule_tools_test_runtime(&temp_dir, "rpc-mob-addressing-capability-test").await?;

        let capabilities: Value = serde_json::from_str(
            &handle_unified_rpc_json(
                &runtime,
                &json!({
                    "jsonrpc": "2.0",
                    "id": 1,
                    "method": "meta/capabilities",
                })
                .to_string(),
                Duration::from_secs(1),
                None,
                None,
            )
            .await,
        )?;
        let _ = runtime.mob_handle().stop().await;

        let names: Vec<&str> = capabilities["result"]["feature_capabilities"]
            .as_array()
            .expect("feature capabilities")
            .iter()
            .filter_map(Value::as_str)
            .collect();
        let listed = names
            .iter()
            .filter(|name| **name == "mob_addressing")
            .count();
        assert_eq!(listed, 1, "{capabilities:#?}");
        assert!(!names.contains(&"hosted_mobs"), "{capabilities:#?}");
        Ok(())
    }

    /// The module-only surface has no mob and no members to give schedule
    /// tools to, so it neither serves nor advertises their definitions.
    #[test]
    fn module_only_rpc_neither_serves_nor_advertises_schedule_tools()
    -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        let config = MetaConfig {
            modules: Vec::new(),
            discovery: DiscoverySpec {
                namespace: "module-rpc-schedule-tools-test".to_string(),
                modules: Vec::new(),
            },
            pre_spawn: Vec::new(),
        };
        let mut runtime = crate::start_meta_runtime(config, Vec::new(), Duration::from_secs(1))?;
        let served: Value = serde_json::from_str(&super::handle_meta_rpc_json(
            &mut runtime,
            &json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "meta/schedule/tools",
            })
            .to_string(),
            Duration::from_secs(1),
        ))?;
        let capabilities: Value = serde_json::from_str(&super::handle_meta_rpc_json(
            &mut runtime,
            &json!({
                "jsonrpc": "2.0",
                "id": 2,
                "method": "meta/capabilities",
            })
            .to_string(),
            Duration::from_secs(1),
        ))?;
        let _ = runtime.shutdown();

        assert_eq!(served["error"]["code"], json!(-32601), "{served:#?}");
        assert!(
            !capabilities["result"]["methods"]
                .as_array()
                .expect("methods array")
                .iter()
                .any(|method| method.as_str() == Some("meta/schedule/tools")),
            "{capabilities:#?}"
        );
        Ok(())
    }

    #[tokio::test]
    async fn unified_rpc_dispatches_mobpack_authoring_methods()
    -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        let temp_dir = tempfile::tempdir()?;
        let runtime = Box::pin(
            UnifiedRuntime::builder()
                .mob_spec(rpc_test_mob_spec(&temp_dir)?)
                .module_config(MetaConfig {
                    modules: Vec::new(),
                    discovery: DiscoverySpec {
                        namespace: "rpc-authoring-dispatch-test".to_string(),
                        modules: Vec::new(),
                    },
                    pre_spawn: Vec::new(),
                })
                .timeout(Duration::from_secs(1))
                .build(),
        )
        .await?;

        let response: Value = serde_json::from_str(
            &handle_unified_rpc_json(
                &runtime,
                &json!({
                    "jsonrpc": "2.0",
                    "id": 1,
                    "method": "meta/mobpacks/schema",
                })
                .to_string(),
                Duration::from_secs(1),
                None,
                None,
            )
            .await,
        )?;

        assert!(response["error"].is_null(), "{response:#?}");
        assert_eq!(
            response["result"]["media_type"],
            json!("application/vnd.meerkat.mobpack")
        );
        assert_eq!(
            response["result"]["commands"]["deploy_rpc"],
            json!("meta/mobpacks/deploy")
        );
        assert_eq!(
            response["result"]["deploy_settings"]["runtime_backed"],
            json!(true)
        );
        assert_eq!(
            response["result"]["deploy_settings"]["authoring_provider"]["runtime_binding"],
            json!("bound")
        );
        assert_eq!(
            response["result"]["deploy_settings"]["provenance"]["source"],
            json!("UnifiedRuntime.authoring_provider.deploy_target")
        );
        assert!(response["result"]["sample_mobpacks"].is_null());
        assert!(response["result"]["agent_definitions"].is_null());

        let catalogs: Value = serde_json::from_str(
            &handle_unified_rpc_json(
                &runtime,
                &json!({
                    "jsonrpc": "2.0",
                    "id": 2,
                    "method": "meta/mobpacks/catalogs",
                })
                .to_string(),
                Duration::from_secs(1),
                None,
                None,
            )
            .await,
        )?;
        assert!(catalogs["error"].is_null(), "{catalogs:#?}");
        assert_eq!(catalogs["result"]["runtime_backed"], json!(true));
        assert_eq!(
            catalogs["result"]["authoring_provider"]["id"],
            json!("unified_runtime")
        );
        assert_eq!(
            catalogs["result"]["authoring_provider"]["runtime_binding"],
            json!("bound")
        );
        assert_eq!(
            catalogs["result"]["sources"]["runtime"],
            json!("unified_runtime")
        );
        assert_eq!(
            catalogs["result"]["sources"]["runtime_binding"],
            json!("bound")
        );
        assert!(
            catalogs["result"]["runtime_unavailable_reason"].is_null(),
            "{catalogs:#?}"
        );
        assert_eq!(
            catalogs["result"]["catalog_snapshot"]["runtime_backed"],
            json!(true)
        );
        assert_eq!(
            catalogs["result"]["authoring_provider"]["deploy_target"]["command"],
            json!("rkat mob run")
        );
        assert!(
            catalogs["result"]["authoring_provider"]["runtime_methods"]
                .as_array()
                .is_some_and(|methods| methods.contains(&json!("meta/mobpacks/deploy"))),
            "{catalogs:#?}"
        );

        Ok(())
    }

    #[tokio::test]
    async fn reconcile_identity_passes_mob_definition_to_roster_provider()
    -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        let temp_dir = tempfile::tempdir()?;
        let runtime = Box::pin(
            UnifiedRuntime::builder()
                .mob_spec(rpc_test_mob_spec(&temp_dir)?)
                .module_config(MetaConfig {
                    modules: Vec::new(),
                    discovery: DiscoverySpec {
                        namespace: "rpc-reconcile-roster-context-test".to_string(),
                        modules: Vec::new(),
                    },
                    pre_spawn: Vec::new(),
                })
                .timeout(Duration::from_secs(1))
                .build(),
        )
        .await?;
        let identity_rt = Arc::new(IdentityRuntime::new(IdentityRuntimeConfig {
            continuity_store: Arc::new(LocalContinuityStore::in_memory()?),
            lease_provider: Arc::new(LocalLeaseProvider::new()),
            runtime_instance_id: "rpc-reconcile-roster-context-test".to_string(),
            has_runtime_store: true,
            durability_policy: DurabilityPolicy::SyncWriteThrough,
            bridge: None,
            default_timeout: None,
        }));
        let roster_provider = Arc::new(ContextRequiredEmptyRosterProvider::default());
        let identity_ctx = IdentityFirstContext {
            runtime: crate::identity_first::PublicIdentityRuntime::new(
                identity_rt,
                runtime.mob_runtime().clone(),
            ),
            roster_provider: roster_provider.clone(),
            topology_provider: None,
            customizer: None,
            agent_memory_provider: None,
            mob_definition: Some(runtime.mob_handle().definition().clone()),
            transcript_edit_service: None,
            compaction_floors: None,
        };

        let response: Value = serde_json::from_str(
            &handle_unified_rpc_json(
                &runtime,
                &json!({
                    "jsonrpc": "2.0",
                    "id": 1,
                    "method": "meta/reconcile_identity",
                    "params": {},
                })
                .to_string(),
                Duration::from_secs(1),
                None,
                Some(&identity_ctx),
            )
            .await,
        )?;

        assert!(response["error"].is_null(), "{response:#?}");
        assert_eq!(
            roster_provider.missing_definition_calls(),
            0,
            "reconcile_identity must preserve mob_definition in roster context"
        );
        Ok(())
    }

    /// An identity whose held member a held pass did not publish owes its
    /// host a held completion. `meta/reconcile_identity` reports it refused
    /// with typed data on the internal-error code, so a host reads the
    /// pending admission without parsing the message.
    #[tokio::test]
    async fn reconcile_identity_reports_an_owed_held_completion_with_typed_data()
    -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        let temp_dir = tempfile::tempdir()?;
        let runtime = Box::pin(
            UnifiedRuntime::builder()
                .mob_spec(rpc_test_mob_spec(&temp_dir)?)
                .module_config(MetaConfig {
                    modules: Vec::new(),
                    discovery: DiscoverySpec {
                        namespace: "rpc-reconcile-owed-test".to_string(),
                        modules: Vec::new(),
                    },
                    pre_spawn: Vec::new(),
                })
                .timeout(Duration::from_secs(1))
                .build(),
        )
        .await?;
        let identity_rt = Arc::new(IdentityRuntime::new(IdentityRuntimeConfig {
            continuity_store: Arc::new(LocalContinuityStore::in_memory()?),
            lease_provider: Arc::new(LocalLeaseProvider::new()),
            runtime_instance_id: "rpc-reconcile-owed-test".to_string(),
            has_runtime_store: true,
            durability_policy: DurabilityPolicy::SyncWriteThrough,
            bridge: Some(Arc::new(CoreReadsBridge::default())),
            default_timeout: None,
        }));
        let owed = AgentIdentity::parse("owed-member")?;
        // Its host holds it (a held pass marked it and ended without
        // publishing it): Core never spawned it, and the identity owes its
        // host a held completion.
        identity_rt
            .mark_held_completion_owed(std::slice::from_ref(&owed))
            .await?;
        let roster_provider = Arc::new(ContextRequiredStaticRosterProvider::new(vec![
            DurableAgentSpec {
                identity: owed.clone(),
                profile: meerkat_mob::ProfileName::from("worker"),
                addressability: AgentAddressability::Addressable,
                display_name: None,
                labels: BTreeMap::new(),
                context: None,
                additional_instructions: Vec::new(),
                initial_message: None,
                runtime_mode_override: None,
                backend: None,
                binding: None,
                placement: None,
            },
        ]));
        let identity_ctx = IdentityFirstContext {
            runtime: crate::identity_first::PublicIdentityRuntime::new(
                identity_rt,
                runtime.mob_runtime().clone(),
            ),
            roster_provider: roster_provider.clone(),
            topology_provider: None,
            customizer: None,
            agent_memory_provider: None,
            mob_definition: Some(runtime.mob_handle().definition().clone()),
            transcript_edit_service: None,
            compaction_floors: None,
        };

        let response: Value = serde_json::from_str(
            &handle_unified_rpc_json(
                &runtime,
                &json!({
                    "jsonrpc": "2.0",
                    "id": 1,
                    "method": "meta/reconcile_identity",
                    "params": {},
                })
                .to_string(),
                Duration::from_secs(1),
                None,
                Some(&identity_ctx),
            )
            .await,
        )?;

        assert!(response["error"].is_null(), "{response:#?}");
        assert_eq!(roster_provider.missing_definition_calls(), 0);
        let outcome = &response["result"]["outcomes"]["owed-member"];
        assert_eq!(outcome["outcome"], json!("refused"), "{response:#?}");
        assert_eq!(outcome["error"]["code"], json!(-32603), "{response:#?}");
        assert_eq!(
            outcome["error"]["data"],
            json!({"kind": "held_completion_owed", "identity": "owed-member"}),
            "{response:#?}"
        );
        Ok(())
    }

    fn member_observation_contention() -> meerkat_mob::MobError {
        meerkat_mob::MobError::LifecycleOperationAdmissionPending {
            intent: "member_status_observation".to_string(),
            stage: "observation_lane_saturated",
        }
    }

    #[tokio::test(start_paused = true)]
    async fn startup_ready_observation_retries_only_until_actual_success_with_remaining_budget() {
        let mut budgets = Vec::new();
        let result = super::wait_identity_members_ready_with_observation_retry(
            Duration::from_millis(200),
            |remaining| {
                budgets.push(remaining);
                std::future::ready(if budgets.len() == 1 {
                    Err(member_observation_contention())
                } else {
                    Ok(())
                })
            },
        )
        .await;
        assert_eq!(result, IdentityMemberReadiness::Ready);
        assert_eq!(budgets.len(), 2);
        assert_eq!(budgets[0], Duration::from_millis(200));
        assert!(budgets[1] < budgets[0]);
        assert!(!budgets[1].is_zero());
    }

    #[tokio::test(start_paused = true)]
    async fn startup_ready_observation_preserves_other_errors_and_owner_timeout() {
        let errors = [
            meerkat_mob::MobError::LifecycleOperationAdmissionPending {
                intent: "member_resume".to_string(),
                stage: "observation_lane_saturated",
            },
            meerkat_mob::MobError::Internal(
                "observation_lane_saturated: member_status_observation".to_string(),
            ),
            meerkat_mob::MobError::ActorCommandTimedOut {
                command_kind: "DifferentOwnerRead",
                stage: "original_stage",
            },
            meerkat_mob::MobError::ReadyWaitTimedOut {
                pending_member_ids: vec![meerkat_mob::AgentIdentity::from("still-starting")],
            },
        ];
        for error in errors {
            let expected = if crate::unified_runtime::mob_ops::is_ready_wait_timeout(&error) {
                IdentityMemberReadiness::TimedOut
            } else {
                IdentityMemberReadiness::Failed(error.to_string())
            };
            let mut reply = Some(error);
            let result = super::wait_identity_members_ready_with_observation_retry(
                Duration::from_secs(1),
                |_| std::future::ready(Err::<(), _>(reply.take().expect("no extra read"))),
            )
            .await;
            assert_eq!(result, expected);
            assert!(reply.is_none());
        }
    }

    #[tokio::test(start_paused = true)]
    async fn startup_ready_observation_deadline_never_becomes_ready() {
        let start = tokio::time::Instant::now();
        let mut budgets = Vec::new();
        let result = super::wait_identity_members_ready_with_observation_retry(
            Duration::from_millis(51),
            |remaining| {
                budgets.push(remaining);
                std::future::ready(Err::<(), _>(member_observation_contention()))
            },
        )
        .await;
        assert_eq!(result, IdentityMemberReadiness::TimedOut);
        assert_eq!(start.elapsed(), Duration::from_millis(51));
        assert!(budgets.len() > 1);
        assert!(budgets.windows(2).all(|pair| pair[1] < pair[0]));

        let start = tokio::time::Instant::now();
        let hanging = super::wait_identity_members_ready_with_observation_retry(
            Duration::from_millis(30),
            |_| std::future::pending::<Result<(), meerkat_mob::MobError>>(),
        )
        .await;
        assert_eq!(hanging, IdentityMemberReadiness::TimedOut);
        assert_eq!(start.elapsed(), Duration::from_millis(30));
    }

    #[tokio::test(start_paused = true)]
    async fn startup_ready_observation_zero_budget_keeps_only_immediate_owner_success() {
        let ready = super::wait_identity_members_ready_with_observation_retry(
            Duration::ZERO,
            |remaining| {
                assert!(remaining.is_zero());
                std::future::ready(Ok::<_, meerkat_mob::MobError>(()))
            },
        )
        .await;
        assert_eq!(ready, IdentityMemberReadiness::Ready);
        let mut calls = 0;
        let contended =
            super::wait_identity_members_ready_with_observation_retry(Duration::ZERO, |_| {
                calls += 1;
                std::future::ready(Err::<(), _>(member_observation_contention()))
            })
            .await;
        assert_eq!(contended, IdentityMemberReadiness::TimedOut);
        assert_eq!(calls, 1);
    }

    #[tokio::test]
    async fn startup_ready_observation_retry_is_cancelled_by_bootstrap_generation_change()
    -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        let runtime = Arc::new(IdentityRuntime::new(IdentityRuntimeConfig {
            continuity_store: Arc::new(LocalContinuityStore::in_memory()?),
            lease_provider: Arc::new(LocalLeaseProvider::new()),
            runtime_instance_id: "rpc-startup-ready-observation-generation".to_string(),
            has_runtime_store: true,
            durability_policy: DurabilityPolicy::SyncWriteThrough,
            bridge: None,
            default_timeout: None,
        }));
        let generations = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let stale_reads = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let wait = wait_identity_startup_ready(&runtime, Duration::from_secs(1), {
            let runtime = runtime.clone();
            let generations = generations.clone();
            let stale_reads = stale_reads.clone();
            move |_ids, remaining| {
                let generation = generations.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                let runtime = runtime.clone();
                let stale_reads = stale_reads.clone();
                async move {
                    super::wait_identity_members_ready_with_observation_retry(remaining, |_| {
                        if generation == 0 {
                            let attempt =
                                stale_reads.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                            assert_eq!(attempt, 0, "cancelled generation must not retry");
                            runtime.test_supersede_identity_bootstrap_ready();
                            std::future::ready(Err(member_observation_contention()))
                        } else {
                            std::future::ready(Ok(()))
                        }
                    })
                    .await
                }
            }
        })
        .await?;
        assert!(wait.startup_ready);
        assert!(!wait.timed_out);
        assert_eq!(generations.load(std::sync::atomic::Ordering::SeqCst), 2);
        tokio::time::sleep(Duration::from_millis(30)).await;
        assert_eq!(stale_reads.load(std::sync::atomic::Ordering::SeqCst), 1);
        Ok(())
    }

    #[tokio::test]
    async fn startup_ready_wait_retries_stale_member_success_and_error_after_generation_change()
    -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        for stale_result in [
            IdentityMemberReadiness::Ready,
            IdentityMemberReadiness::Failed("stale member failure".to_string()),
        ] {
            let identity_runtime = Arc::new(IdentityRuntime::new(IdentityRuntimeConfig {
                continuity_store: Arc::new(LocalContinuityStore::in_memory()?),
                lease_provider: Arc::new(LocalLeaseProvider::new()),
                runtime_instance_id: "rpc-startup-ready-generation-test".to_string(),
                has_runtime_store: true,
                durability_policy: DurabilityPolicy::SyncWriteThrough,
                bridge: None,
                default_timeout: None,
            }));
            let calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
            let callback_runtime = identity_runtime.clone();
            let callback_calls = calls.clone();
            let wait = wait_identity_startup_ready(
                &identity_runtime,
                Duration::from_secs(1),
                move |_member_ids, _remaining| {
                    let call = callback_calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    let callback_runtime = callback_runtime.clone();
                    let stale_result = stale_result.clone();
                    async move {
                        if call == 0 {
                            // Supersede the pass in the same poll that returns
                            // the old member result. Whichever `select!` branch
                            // wins, the generation check must discard it.
                            callback_runtime.test_supersede_identity_bootstrap_ready();
                            stale_result
                        } else {
                            IdentityMemberReadiness::Ready
                        }
                    }
                },
            )
            .await?;

            assert!(wait.startup_ready);
            assert!(!wait.timed_out);
            assert!(wait.status.ready);
            assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 2);
        }
        Ok(())
    }

    #[tokio::test]
    async fn startup_ready_wait_reports_timeout_and_terminal_broken_status()
    -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        let timeout_runtime = IdentityRuntime::new(IdentityRuntimeConfig {
            continuity_store: Arc::new(LocalContinuityStore::in_memory()?),
            lease_provider: Arc::new(LocalLeaseProvider::new()),
            runtime_instance_id: "rpc-startup-ready-timeout-test".to_string(),
            has_runtime_store: true,
            durability_policy: DurabilityPolicy::SyncWriteThrough,
            bridge: None,
            default_timeout: None,
        });
        let timed_out = wait_identity_startup_ready(
            &timeout_runtime,
            Duration::from_secs(1),
            |_member_ids, _remaining| async { IdentityMemberReadiness::TimedOut },
        )
        .await?;
        assert!(timed_out.timed_out);
        assert!(!timed_out.startup_ready);

        let broken_runtime = IdentityRuntime::new(IdentityRuntimeConfig {
            continuity_store: Arc::new(LocalContinuityStore::in_memory()?),
            lease_provider: Arc::new(LocalLeaseProvider::new()),
            runtime_instance_id: "rpc-startup-ready-broken-test".to_string(),
            has_runtime_store: true,
            durability_policy: DurabilityPolicy::SyncWriteThrough,
            bridge: None,
            default_timeout: None,
        });
        broken_runtime.test_fail_identity_bootstrap("injected terminal failure");
        let readiness_calls = std::sync::atomic::AtomicUsize::new(0);
        let broken = wait_identity_startup_ready(
            &broken_runtime,
            Duration::from_secs(1),
            |_member_ids, _remaining| {
                readiness_calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                async { IdentityMemberReadiness::Ready }
            },
        )
        .await?;
        assert!(!broken.timed_out);
        assert!(!broken.startup_ready);
        assert!(!broken.status.ready);
        assert_eq!(broken.status.counts.broken, 1);
        assert!(
            broken
                .status
                .error
                .as_deref()
                .is_some_and(|error| error.contains("injected terminal failure"))
        );
        assert_eq!(
            readiness_calls.load(std::sync::atomic::Ordering::SeqCst),
            0,
            "terminal bootstrap failure must not enter member readiness"
        );
        Ok(())
    }

    #[tokio::test]
    async fn identity_bootstrap_status_and_wait_rpc_are_typed_and_advertised()
    -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        let temp_dir = tempfile::tempdir()?;
        let runtime = Box::pin(
            UnifiedRuntime::builder()
                .mob_spec(rpc_test_mob_spec(&temp_dir)?)
                .module_config(MetaConfig {
                    modules: Vec::new(),
                    discovery: DiscoverySpec {
                        namespace: "rpc-identity-bootstrap-status-test".to_string(),
                        modules: Vec::new(),
                    },
                    pre_spawn: Vec::new(),
                })
                .timeout(Duration::from_secs(1))
                .build(),
        )
        .await?;
        let identity_ctx = IdentityFirstContext {
            runtime: crate::identity_first::PublicIdentityRuntime::new(
                Arc::new(IdentityRuntime::new(IdentityRuntimeConfig {
                    continuity_store: Arc::new(LocalContinuityStore::in_memory()?),
                    lease_provider: Arc::new(LocalLeaseProvider::new()),
                    runtime_instance_id: "rpc-identity-bootstrap-status-test".to_string(),
                    has_runtime_store: true,
                    durability_policy: DurabilityPolicy::SyncWriteThrough,
                    bridge: None,
                    default_timeout: None,
                })),
                runtime.mob_runtime().clone(),
            ),
            roster_provider: Arc::new(ContextRequiredEmptyRosterProvider::default()),
            topology_provider: None,
            customizer: None,
            agent_memory_provider: None,
            mob_definition: Some(runtime.mob_handle().definition().clone()),
            transcript_edit_service: None,
            compaction_floors: None,
        };

        let runtime_ref = &runtime;
        let identity_ctx_ref = &identity_ctx;
        let call = move |method: &'static str, params: Value| {
            let request = serde_json::json!({
                "jsonrpc": "2.0",
                "id": method,
                "method": method,
                "params": params,
            })
            .to_string();
            async move {
                handle_unified_rpc_json(
                    runtime_ref,
                    &request,
                    Duration::from_secs(1),
                    None,
                    Some(identity_ctx_ref),
                )
                .await
            }
        };

        let status: Value = serde_json::from_str(
            &call("meta/status_identity_bootstrap", serde_json::json!({})).await,
        )?;
        assert_eq!(status["result"]["mode"]["mode"], json!("eager_materialize"));
        assert_eq!(status["result"]["complete"], json!(true));
        assert_eq!(status["result"]["ready"], json!(true));

        let waited: Value = serde_json::from_str(
            &call(
                "meta/wait_identity_bootstrap",
                serde_json::json!({"target": "materialized", "timeout_ms": 0}),
            )
            .await,
        )?;
        assert_eq!(waited["result"]["timed_out"], json!(false));
        assert_eq!(waited["result"]["target"], json!("materialized"));

        let default_waited: Value = serde_json::from_str(
            &call("meta/wait_identity_bootstrap", serde_json::json!({})).await,
        )?;
        assert_eq!(default_waited["result"]["target"], json!("materialized"));

        let startup_ready: Value = serde_json::from_str(
            &call(
                "meta/wait_identity_bootstrap",
                serde_json::json!({"target": "startup_ready", "timeout_ms": 0}),
            )
            .await,
        )?;
        assert_eq!(startup_ready["result"]["timed_out"], json!(false));
        assert_eq!(startup_ready["result"]["startup_ready"], json!(true));

        for (params, expected_message) in [
            (serde_json::json!(null), "params must be an object"),
            (serde_json::json!([]), "params must be an object"),
            (
                serde_json::json!({"target": null}),
                "target must be a string",
            ),
            (serde_json::json!({"target": 42}), "target must be a string"),
            (
                serde_json::json!({"target": "not_ready"}),
                "target must be 'materialized' or 'startup_ready'",
            ),
            (
                serde_json::json!({"timeout_ms": null}),
                "timeout_ms must be a non-negative integer",
            ),
            (
                serde_json::json!({"timeout_ms": -1}),
                "timeout_ms must be a non-negative integer",
            ),
            (
                serde_json::json!({"timeout_ms": 1.5}),
                "timeout_ms must be a non-negative integer",
            ),
            (
                serde_json::json!({"timeout_ms": true}),
                "timeout_ms must be a non-negative integer",
            ),
            (
                serde_json::json!({"unexpected": true}),
                "unsupported parameter: unexpected",
            ),
        ] {
            let response: Value =
                serde_json::from_str(&call("meta/wait_identity_bootstrap", params).await)?;
            assert_eq!(response["error"]["code"], json!(-32602));
            assert_eq!(response["error"]["message"], json!(expected_message));
        }

        let capabilities: Value =
            serde_json::from_str(&call("meta/capabilities", serde_json::json!({})).await)?;
        let methods = capabilities["result"]["methods"]
            .as_array()
            .expect("methods array");
        assert!(methods.contains(&json!("meta/status_identity_bootstrap")));
        assert!(methods.contains(&json!("meta/wait_identity_bootstrap")));
        Ok(())
    }

    /// An embedder that hands the RPC handler an identity context without
    /// attaching one to the unified runtime still gets a reset's lifecycle
    /// side effects: the public view the context carries binds the runtime's
    /// lifecycle projection, so the retirement hook hears of the incarnation
    /// the reset ended, and the runtime's customizer is told the fresh life's
    /// session.
    ///
    /// RED before that view bound the projection: nothing ran it for such a
    /// runtime, so the reset's retirement hook and its successor's
    /// `after_create` never came.
    #[tokio::test(flavor = "multi_thread")]
    async fn an_unattached_rpc_identity_context_still_runs_a_reset_s_side_effects()
    -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        let temp_dir = tempfile::tempdir()?;
        let runtime = Box::pin(
            UnifiedRuntime::builder()
                .mob_spec(rpc_reprofile_mob_spec(&temp_dir)?)
                .module_config(MetaConfig {
                    modules: Vec::new(),
                    discovery: DiscoverySpec {
                        namespace: "rpc-unattached-reset-effects-test".to_string(),
                        modules: Vec::new(),
                    },
                    pre_spawn: Vec::new(),
                })
                .timeout(Duration::from_secs(1))
                .build(),
        )
        .await?;
        let bridge = Arc::new(RpcResetTestBridge::default());
        bridge.core.keep_journal();
        let identity_rt = Arc::new(IdentityRuntime::new(IdentityRuntimeConfig {
            continuity_store: Arc::new(LocalContinuityStore::in_memory()?),
            lease_provider: Arc::new(LocalLeaseProvider::new()),
            runtime_instance_id: "rpc-unattached-reset-effects-test".to_string(),
            has_runtime_store: true,
            durability_policy: DurabilityPolicy::SyncWriteThrough,
            bridge: Some(bridge.clone()),
            default_timeout: None,
        }));
        let identity = AgentIdentity::parse("domain:security")?;
        register_live(
            &identity_rt,
            &bridge.core,
            rpc_durable_spec(identity.as_str(), "domain"),
            0,
            meerkat_core::types::SessionId::new(),
        )
        .await?;
        let seen = Arc::new(std::sync::Mutex::new(Vec::new()));
        let recorded = Arc::clone(&seen);
        let observer: crate::identity_first::runtime::RetiredMemberObserver =
            Arc::new(move |retired| {
                recorded
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .push(retired);
                Box::pin(async { Ok(()) })
            });
        identity_rt.set_retired_member_observer(Some(observer));
        let customizer = Arc::new(RecordingAfterCreate::default());
        identity_rt
            .set_agent_customizer(Some(
                Arc::clone(&customizer) as Arc<dyn crate::identity_first::AgentCustomizer>
            ))
            .await;
        let roster_provider = Arc::new(ContextRequiredStaticRosterProvider::new(vec![
            rpc_durable_spec(identity.as_str(), "domain"),
        ]));
        let identity_ctx = IdentityFirstContext {
            runtime: crate::identity_first::PublicIdentityRuntime::new(
                identity_rt.clone(),
                runtime.mob_runtime().clone(),
            ),
            roster_provider: roster_provider.clone(),
            topology_provider: None,
            customizer: None,
            agent_memory_provider: None,
            mob_definition: Some(runtime.mob_handle().definition().clone()),
            transcript_edit_service: None,
            compaction_floors: None,
        };

        let response: Value = serde_json::from_str(
            &handle_unified_rpc_json(
                &runtime,
                &json!({
                    "jsonrpc": "2.0",
                    "id": 1,
                    "method": "meta/reset",
                    "params": { "identity": identity.as_str() },
                })
                .to_string(),
                Duration::from_secs(5),
                None,
                Some(&identity_ctx),
            )
            .await,
        )?;
        assert!(response["error"].is_null(), "{response:#?}");

        let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
        loop {
            let hooked = !seen
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .is_empty();
            if hooked && !customizer.told().is_empty() {
                break;
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "the reset's side effects did not run: hook {:?}, after_create {:?}",
                seen.lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .len(),
                customizer.told()
            );
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        let calls = seen
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        assert_eq!(calls.len(), 1, "{calls:?}");
        assert_eq!(calls[0].cause.as_str(), "reset");
        assert_eq!(calls[0].generation, 0);
        let fresh = bridge
            .core
            .live_member(&identity)?
            .and_then(|live| live.session_id)
            .ok_or("the reset seats a fresh life")?;
        assert_eq!(customizer.told(), vec![(identity.clone(), fresh)]);
        Ok(())
    }

    #[tokio::test]
    async fn reset_identity_preserves_mob_definition_for_roster_reprofile()
    -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        let temp_dir = tempfile::tempdir()?;
        let runtime = Box::pin(
            UnifiedRuntime::builder()
                .mob_spec(rpc_reprofile_mob_spec(&temp_dir)?)
                .module_config(MetaConfig {
                    modules: Vec::new(),
                    discovery: DiscoverySpec {
                        namespace: "rpc-reset-roster-context-test".to_string(),
                        modules: Vec::new(),
                    },
                    pre_spawn: Vec::new(),
                })
                .timeout(Duration::from_secs(1))
                .build(),
        )
        .await?;

        let bridge = Arc::new(RpcResetTestBridge::default());
        let identity_rt = Arc::new(IdentityRuntime::new(IdentityRuntimeConfig {
            continuity_store: Arc::new(LocalContinuityStore::in_memory()?),
            lease_provider: Arc::new(LocalLeaseProvider::new()),
            runtime_instance_id: "rpc-reset-roster-context-test".to_string(),
            has_runtime_store: true,
            durability_policy: DurabilityPolicy::SyncWriteThrough,
            bridge: Some(bridge.clone()),
            default_timeout: None,
        }));

        let identity = AgentIdentity::parse("domain:security")?;
        // Core holds the identity's member at generation 0 under its old role.
        register_live(
            &identity_rt,
            &bridge.core,
            rpc_durable_spec(identity.as_str(), "domain"),
            0,
            meerkat_core::types::SessionId::new(),
        )
        .await?;

        let roster_provider = Arc::new(ContextRequiredStaticRosterProvider::new(vec![
            rpc_durable_spec(identity.as_str(), "security"),
        ]));
        let identity_ctx = IdentityFirstContext {
            runtime: crate::identity_first::PublicIdentityRuntime::new(
                identity_rt.clone(),
                runtime.mob_runtime().clone(),
            ),
            roster_provider: roster_provider.clone(),
            topology_provider: None,
            customizer: None,
            agent_memory_provider: None,
            mob_definition: Some(runtime.mob_handle().definition().clone()),
            transcript_edit_service: None,
            compaction_floors: None,
        };

        let response: Value = serde_json::from_str(
            &handle_unified_rpc_json(
                &runtime,
                &json!({
                    "jsonrpc": "2.0",
                    "id": 1,
                    "method": "meta/reset",
                    "params": { "identity": identity.as_str() },
                })
                .to_string(),
                Duration::from_secs(1),
                None,
                Some(&identity_ctx),
            )
            .await,
        )?;

        assert!(response["error"].is_null(), "{response:#?}");
        assert_eq!(
            roster_provider.missing_definition_calls(),
            0,
            "meta/reset must preserve mob_definition when installing the reset roster provider"
        );
        // The reset's successor transition retired the previous live member:
        // the reset reports no cleanup warning. The field stays, always null.
        // The result carries no `checkpoint_version`: Meta keeps no
        // continuity record, and Core's binding has none.
        let mut fields = response["result"]
            .as_object()
            .expect("reset result")
            .keys()
            .map(String::as_str)
            .collect::<Vec<_>>();
        fields.sort_unstable();
        assert_eq!(
            fields,
            [
                "agent_runtime_id",
                "cleanup_warning",
                "generation",
                "identity",
                "session_id"
            ],
            "{response:#?}"
        );
        assert_eq!(
            response["result"]["cleanup_warning"],
            Value::Null,
            "{response:#?}"
        );
        // The identity_reset lifecycle frame carries the same null field.
        let lifecycle = runtime
            .console_events()
            .replay_all(None)
            .await
            .map_err(|err| format!("replay_all: {}", err.error))?;
        let frame = lifecycle
            .iter()
            .find(|event| event.event_type == "identity_reset")
            .ok_or("the reset records an identity_reset frame")?;
        assert_eq!(
            frame.data,
            json!({
                "generation": response["result"]["generation"],
                "cleanup_warning": null,
            }),
            "{lifecycle:#?}"
        );
        assert_eq!(
            bridge
                .create_calls
                .load(std::sync::atomic::Ordering::SeqCst),
            1,
            "reset should rotate through the bridge"
        );
        let created = bridge
            .last_create_spec()
            .await
            .expect("reset should record created spec");
        assert_eq!(created.profile.as_str(), "security");
        assert_eq!(
            identity_rt
                .status(&identity)
                .await?
                .profile
                .expect("identity should keep profile")
                .as_str(),
            "security"
        );
        Ok(())
    }

    /// A provider that honestly supports only the required v1 read surface:
    /// every `supports_*` flag keeps its trait default of `false`. Rebuilt
    /// negative arm for the capability gates after the positive flip above -
    /// the gate intent (unadvertised ops stay off the wire) must be proven by
    /// a fixture that truly lacks support, not one that hides it.
    struct V1RecallOnlyMemoryProvider;

    #[async_trait]
    impl crate::identity_first::AgentMemoryProvider for V1RecallOnlyMemoryProvider {
        async fn recall(
            &self,
            _request: crate::identity_first::AgentMemoryRecallRequest,
        ) -> Result<
            Vec<crate::identity_first::AgentMemoryRecord>,
            crate::identity_first::AgentMemoryError,
        > {
            Ok(Vec::new())
        }
    }

    #[tokio::test]
    async fn agent_memory_capability_gates_keep_unsupported_v2_ops_off_the_wire()
    -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        let temp_dir = tempfile::tempdir()?;
        let runtime = Box::pin(
            UnifiedRuntime::builder()
                .mob_spec(rpc_test_mob_spec(&temp_dir)?)
                .module_config(MetaConfig {
                    modules: Vec::new(),
                    discovery: DiscoverySpec {
                        namespace: "rpc-agent-memory-gates-test".to_string(),
                        modules: Vec::new(),
                    },
                    pre_spawn: Vec::new(),
                })
                .timeout(Duration::from_secs(1))
                .build(),
        )
        .await?;
        let identity_rt = IdentityRuntime::new(IdentityRuntimeConfig {
            continuity_store: Arc::new(LocalContinuityStore::in_memory()?),
            lease_provider: Arc::new(LocalLeaseProvider::new()),
            runtime_instance_id: "rpc-agent-memory-gates-test".to_string(),
            has_runtime_store: true,
            durability_policy: DurabilityPolicy::SyncWriteThrough,
            bridge: None,
            default_timeout: None,
        });
        let provider: Arc<dyn crate::identity_first::AgentMemoryProvider> =
            Arc::new(V1RecallOnlyMemoryProvider);
        let identity_ctx = IdentityFirstContext {
            runtime: crate::identity_first::PublicIdentityRuntime::new(
                Arc::new(identity_rt),
                runtime.mob_runtime().clone(),
            ),
            roster_provider: Arc::new(EmptyRosterProvider),
            topology_provider: None,
            customizer: None,
            agent_memory_provider: Some(provider),
            mob_definition: None,
            transcript_edit_service: None,
            compaction_floors: None,
        };
        let capabilities: Value = serde_json::from_str(
            &handle_unified_rpc_json(
                &runtime,
                &json!({
                    "jsonrpc": "2.0",
                    "id": 1,
                    "method": "meta/capabilities",
                })
                .to_string(),
                Duration::from_secs(1),
                None,
                Some(&identity_ctx),
            )
            .await,
        )?;
        let advertised = capabilities["result"]["methods"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        // Positive control: the provider is visible at all.
        assert!(
            advertised.contains(&json!("meta/agent_memory/recall")),
            "{capabilities:#?}"
        );
        // The gate arm proper: nothing unsupported reaches the wire.
        for gated_method in [
            "meta/agent_memory/remember",
            "meta/agent_memory/forget",
            "meta/agent_memory/update",
            "meta/agent_memory/manifest",
        ] {
            assert!(
                !advertised.contains(&json!(gated_method)),
                "{gated_method} must stay off the wire for a provider without support: {capabilities:#?}"
            );
        }
        Ok(())
    }

    #[tokio::test]
    async fn unified_rpc_agent_memory_remember_writes_identity_scoped_record()
    -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        let temp_dir = tempfile::tempdir()?;
        let runtime = Box::pin(
            UnifiedRuntime::builder()
                .mob_spec(rpc_test_mob_spec(&temp_dir)?)
                .module_config(MetaConfig {
                    modules: Vec::new(),
                    discovery: DiscoverySpec {
                        namespace: "rpc-agent-memory-remember-test".to_string(),
                        modules: Vec::new(),
                    },
                    pre_spawn: Vec::new(),
                })
                .timeout(Duration::from_secs(1))
                .build(),
        )
        .await?;
        let identity_rt = IdentityRuntime::new(IdentityRuntimeConfig {
            continuity_store: Arc::new(LocalContinuityStore::in_memory()?),
            lease_provider: Arc::new(LocalLeaseProvider::new()),
            runtime_instance_id: "rpc-agent-memory-remember-test".to_string(),
            has_runtime_store: true,
            durability_policy: DurabilityPolicy::SyncWriteThrough,
            bridge: None,
            default_timeout: None,
        });
        let store = Arc::new(SqliteAgentMemoryStore::open(
            temp_dir.path().join("agent-memory"),
        )?);
        let provider: Arc<dyn crate::identity_first::AgentMemoryProvider> = store.clone();
        identity_rt
            .set_agent_memory(Some(
                crate::identity_first::AgentMemoryRuntimeInjector::new(
                    provider.clone(),
                    crate::identity_first::AgentMemoryConfig::default(),
                ),
            ))
            .await;
        let memory_identity = AgentIdentity::parse("identity:luka")?;
        identity_rt
            .register(DurableAgentSpec {
                identity: memory_identity.clone(),
                profile: meerkat_mob::ProfileName::from("worker"),
                addressability: AgentAddressability::Addressable,
                display_name: None,
                labels: Default::default(),
                context: None,
                additional_instructions: Vec::new(),
                initial_message: None,
                runtime_mode_override: None,
                backend: None,
                binding: None,
                placement: None,
            })
            .await
            .expect("the identity registers");
        let identity_ctx = IdentityFirstContext {
            runtime: crate::identity_first::PublicIdentityRuntime::new(
                Arc::new(identity_rt),
                runtime.mob_runtime().clone(),
            ),
            roster_provider: Arc::new(EmptyRosterProvider),
            topology_provider: None,
            customizer: None,
            agent_memory_provider: Some(provider),
            mob_definition: None,
            transcript_edit_service: None,
            compaction_floors: None,
        };

        let capabilities: Value = serde_json::from_str(
            &handle_unified_rpc_json(
                &runtime,
                &json!({
                    "jsonrpc": "2.0",
                    "id": 1,
                    "method": "meta/capabilities",
                })
                .to_string(),
                Duration::from_secs(1),
                None,
                Some(&identity_ctx),
            )
            .await,
        )?;
        assert!(
            capabilities["result"]["methods"]
                .as_array()
                .is_some_and(|methods| methods.contains(&json!("meta/agent_memory/remember"))),
            "{capabilities:#?}"
        );
        assert!(
            capabilities["result"]["methods"]
                .as_array()
                .is_some_and(|methods| methods.contains(&json!("meta/agent_memory/recall"))),
            "{capabilities:#?}"
        );
        assert!(
            capabilities["result"]["methods"]
                .as_array()
                .is_some_and(|methods| methods.contains(&json!("meta/agent_memory/forget"))),
            "{capabilities:#?}"
        );
        // Flipped at the meerkat 0.8.22 / mobkit 0.8.16 pair (release-lead
        // ruling 2026-08-13): SqliteAgentMemoryStore genuinely implements
        // supersede and manifest, so advertising them is truth surfacing.
        // The old binding hid that support behind a non-forwarding wrapper;
        // this assertion pinned the hidden state, not an intended contract.
        // The gates-keep-unsupported-ops-off-the-wire arm lives on in
        // `agent_memory_capability_gates_keep_unsupported_v2_ops_off_the_wire`
        // with a provider that honestly lacks the v2 surface.
        assert!(
            capabilities["result"]["methods"]
                .as_array()
                .is_some_and(|methods| methods.contains(&json!("meta/agent_memory/update"))),
            "{capabilities:#?}"
        );
        assert!(
            capabilities["result"]["methods"]
                .as_array()
                .is_some_and(|methods| methods.contains(&json!("meta/agent_memory/manifest"))),
            "{capabilities:#?}"
        );

        let response: Value = serde_json::from_str(
            &handle_unified_rpc_json(
                &runtime,
                &json!({
                    "jsonrpc": "2.0",
                    "id": 2,
                    "method": "meta/agent_memory/remember",
                    "params": {
                        "identity": "identity:luka",
                        "realm": "team",
                        "title": "Weekly standup",
                        "body": "Standup is before calendar planning.",
                        "tags": ["team", "calendar"]
                    },
                })
                .to_string(),
                Duration::from_secs(1),
                None,
                Some(&identity_ctx),
            )
            .await,
        )?;

        assert!(response["error"].is_null(), "{response:#?}");
        let memory_id = response["result"]["memory_id"]
            .as_str()
            .ok_or("memory_id should be present")?
            .to_string();
        assert_eq!(response["result"]["title"], json!("Weekly standup"));
        assert_eq!(
            response["result"]["body"],
            json!("Standup is before calendar planning.")
        );
        assert_eq!(response["result"]["tags"], json!(["calendar", "team"]));

        let records = store
            .recall(AgentMemoryRecallRequest {
                identity: memory_identity.clone(),
                realm: "team".to_string(),
                query_text: None,
                query_terms: Vec::new(),
                selection: AgentMemorySelection::Always,
                max_entries: 64,
            })
            .await?;
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].title, "Weekly standup");
        assert_eq!(records[0].tags, vec!["calendar", "team"]);

        let recall_response: Value = serde_json::from_str(
            &handle_unified_rpc_json(
                &runtime,
                &json!({
                    "jsonrpc": "2.0",
                    "id": 3,
                    "method": "meta/agent_memory/recall",
                    "params": {
                        "identity": "identity:luka",
                        "realm": "team",
                        "selection": "contextual",
                        "query_terms": ["standup"],
                        "max_entries": 4
                    },
                })
                .to_string(),
                Duration::from_secs(1),
                None,
                Some(&identity_ctx),
            )
            .await,
        )?;

        assert!(recall_response["error"].is_null(), "{recall_response:#?}");
        assert_eq!(
            recall_response["result"]["records"]
                .as_array()
                .map(Vec::len),
            Some(1)
        );
        assert_eq!(
            recall_response["result"]["records"][0]["body"],
            json!("Standup is before calendar planning.")
        );

        let forget_response: Value = serde_json::from_str(
            &handle_unified_rpc_json(
                &runtime,
                &json!({
                    "jsonrpc": "2.0",
                    "id": 4,
                    "method": "meta/agent_memory/forget",
                    "params": {
                        "identity": "identity:luka",
                        "realm": "team",
                        "memory_id": memory_id.clone()
                    },
                })
                .to_string(),
                Duration::from_secs(1),
                None,
                Some(&identity_ctx),
            )
            .await,
        )?;
        assert!(forget_response["error"].is_null(), "{forget_response:#?}");
        assert_eq!(forget_response["result"]["memory_id"], json!(memory_id));
        assert_eq!(forget_response["result"]["deleted"], json!(true));
        assert!(
            store
                .recall(AgentMemoryRecallRequest {
                    identity: memory_identity.clone(),
                    realm: "team".to_string(),
                    query_text: None,
                    query_terms: Vec::new(),
                    selection: AgentMemorySelection::Always,
                    max_entries: 64,
                })
                .await?
                .is_empty()
        );

        let recall_after_forget_response: Value = serde_json::from_str(
            &handle_unified_rpc_json(
                &runtime,
                &json!({
                    "jsonrpc": "2.0",
                    "id": 5,
                    "method": "meta/agent_memory/recall",
                    "params": {
                        "identity": "identity:luka",
                        "realm": "team",
                        "selection": "always"
                    },
                })
                .to_string(),
                Duration::from_secs(1),
                None,
                Some(&identity_ctx),
            )
            .await,
        )?;
        assert!(
            recall_after_forget_response["error"].is_null(),
            "{recall_after_forget_response:#?}"
        );
        assert_eq!(
            recall_after_forget_response["result"]["records"]
                .as_array()
                .map(Vec::len),
            Some(0)
        );

        let unknown_response: Value = serde_json::from_str(
            &handle_unified_rpc_json(
                &runtime,
                &json!({
                    "jsonrpc": "2.0",
                    "id": 6,
                    "method": "meta/agent_memory/remember",
                    "params": {
                        "identity": "identity:unknown",
                        "title": "Orphan",
                        "body": "This should not be written."
                    },
                })
                .to_string(),
                Duration::from_secs(1),
                None,
                Some(&identity_ctx),
            )
            .await,
        )?;
        assert_eq!(unknown_response["error"]["code"], json!(-32602));
        assert!(
            unknown_response["error"]["message"]
                .as_str()
                .is_some_and(|message| message.contains("unknown identity")),
            "{unknown_response:#?}"
        );

        let unknown_forget_response: Value = serde_json::from_str(
            &handle_unified_rpc_json(
                &runtime,
                &json!({
                    "jsonrpc": "2.0",
                    "id": 7,
                    "method": "meta/agent_memory/forget",
                    "params": {
                        "identity": "identity:unknown",
                        "memory_id": "mem-missing"
                    },
                })
                .to_string(),
                Duration::from_secs(1),
                None,
                Some(&identity_ctx),
            )
            .await,
        )?;
        assert_eq!(unknown_forget_response["error"]["code"], json!(-32602));
        assert!(
            unknown_forget_response["error"]["message"]
                .as_str()
                .is_some_and(|message| message.contains("unknown identity")),
            "{unknown_forget_response:#?}"
        );

        Ok(())
    }

    #[tokio::test]
    async fn unified_rpc_agent_memory_update_and_manifest_over_sqlite_store()
    -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        let temp_dir = tempfile::tempdir()?;
        let runtime = Box::pin(
            UnifiedRuntime::builder()
                .mob_spec(rpc_test_mob_spec(&temp_dir)?)
                .module_config(MetaConfig {
                    modules: Vec::new(),
                    discovery: DiscoverySpec {
                        namespace: "rpc-agent-memory-sqlite-test".to_string(),
                        modules: Vec::new(),
                    },
                    pre_spawn: Vec::new(),
                })
                .timeout(Duration::from_secs(1))
                .build(),
        )
        .await?;
        let identity_rt = IdentityRuntime::new(IdentityRuntimeConfig {
            continuity_store: Arc::new(LocalContinuityStore::in_memory()?),
            lease_provider: Arc::new(LocalLeaseProvider::new()),
            runtime_instance_id: "rpc-agent-memory-sqlite-test".to_string(),
            has_runtime_store: true,
            durability_policy: DurabilityPolicy::SyncWriteThrough,
            bridge: None,
            default_timeout: None,
        });
        let store = Arc::new(crate::memory::SqliteAgentMemoryStore::open(
            temp_dir.path().join("agent-memory"),
        )?);
        let provider: Arc<dyn crate::identity_first::AgentMemoryProvider> = store.clone();
        identity_rt
            .set_agent_memory(Some(
                crate::identity_first::AgentMemoryRuntimeInjector::new(
                    provider.clone(),
                    crate::identity_first::AgentMemoryConfig::default(),
                ),
            ))
            .await;
        let memory_identity = AgentIdentity::parse("identity:luka")?;
        identity_rt
            .register(DurableAgentSpec {
                identity: memory_identity.clone(),
                profile: meerkat_mob::ProfileName::from("worker"),
                addressability: AgentAddressability::Addressable,
                display_name: None,
                labels: Default::default(),
                context: None,
                additional_instructions: Vec::new(),
                initial_message: None,
                runtime_mode_override: None,
                backend: None,
                binding: None,
                placement: None,
            })
            .await
            .expect("the identity registers");
        let identity_ctx = IdentityFirstContext {
            runtime: crate::identity_first::PublicIdentityRuntime::new(
                Arc::new(identity_rt),
                runtime.mob_runtime().clone(),
            ),
            roster_provider: Arc::new(EmptyRosterProvider),
            topology_provider: None,
            customizer: None,
            agent_memory_provider: Some(provider),
            mob_definition: None,
            transcript_edit_service: None,
            compaction_floors: None,
        };

        // The sqlite store supports the v2 surface, so update/manifest are
        // advertised alongside the v1 methods.
        let capabilities: Value = serde_json::from_str(
            &handle_unified_rpc_json(
                &runtime,
                &json!({
                    "jsonrpc": "2.0",
                    "id": 1,
                    "method": "meta/capabilities",
                })
                .to_string(),
                Duration::from_secs(1),
                None,
                Some(&identity_ctx),
            )
            .await,
        )?;
        for method in [
            "meta/agent_memory/recall",
            "meta/agent_memory/remember",
            "meta/agent_memory/forget",
            "meta/agent_memory/update",
            "meta/agent_memory/manifest",
        ] {
            assert!(
                capabilities["result"]["methods"]
                    .as_array()
                    .is_some_and(|methods| methods.contains(&json!(method))),
                "missing {method}: {capabilities:#?}"
            );
        }

        let remember_response: Value = serde_json::from_str(
            &handle_unified_rpc_json(
                &runtime,
                &json!({
                    "jsonrpc": "2.0",
                    "id": 2,
                    "method": "meta/agent_memory/remember",
                    "params": {
                        "identity": "identity:luka",
                        "realm": "team",
                        "title": "Weekly standup",
                        "body": "Standup is before calendar planning.",
                    },
                })
                .to_string(),
                Duration::from_secs(1),
                None,
                Some(&identity_ctx),
            )
            .await,
        )?;
        assert!(
            remember_response["error"].is_null(),
            "{remember_response:#?}"
        );
        let memory_id = remember_response["result"]["memory_id"]
            .as_str()
            .ok_or("memory_id should be present")?
            .to_string();

        let update_response: Value = serde_json::from_str(
            &handle_unified_rpc_json(
                &runtime,
                &json!({
                    "jsonrpc": "2.0",
                    "id": 3,
                    "method": "meta/agent_memory/update",
                    "params": {
                        "identity": "identity:luka",
                        "realm": "team",
                        "memory_id": memory_id.clone(),
                        "title": "Weekly standup",
                        "body": "Standup moved to after calendar planning.",
                        "tags": ["team"]
                    },
                })
                .to_string(),
                Duration::from_secs(1),
                None,
                Some(&identity_ctx),
            )
            .await,
        )?;
        assert!(update_response["error"].is_null(), "{update_response:#?}");
        let new_id = update_response["result"]["memory_id"]
            .as_str()
            .ok_or("updated memory_id should be present")?
            .to_string();
        assert_ne!(new_id, memory_id);
        assert_eq!(update_response["result"]["supersedes"], json!(memory_id));

        // Only the successor is recallable after the supersede.
        let recall_response: Value = serde_json::from_str(
            &handle_unified_rpc_json(
                &runtime,
                &json!({
                    "jsonrpc": "2.0",
                    "id": 4,
                    "method": "meta/agent_memory/recall",
                    "params": {
                        "identity": "identity:luka",
                        "realm": "team",
                        "selection": "always"
                    },
                })
                .to_string(),
                Duration::from_secs(1),
                None,
                Some(&identity_ctx),
            )
            .await,
        )?;
        assert!(recall_response["error"].is_null(), "{recall_response:#?}");
        assert_eq!(
            recall_response["result"]["records"]
                .as_array()
                .map(Vec::len),
            Some(1)
        );
        assert_eq!(
            recall_response["result"]["records"][0]["memory_id"],
            json!(new_id)
        );

        let manifest_response: Value = serde_json::from_str(
            &handle_unified_rpc_json(
                &runtime,
                &json!({
                    "jsonrpc": "2.0",
                    "id": 5,
                    "method": "meta/agent_memory/manifest",
                    "params": {
                        "identity": "identity:luka",
                        "realm": "team",
                        "tier": "working_set",
                        "k": 4
                    },
                })
                .to_string(),
                Duration::from_secs(1),
                None,
                Some(&identity_ctx),
            )
            .await,
        )?;
        assert!(
            manifest_response["error"].is_null(),
            "{manifest_response:#?}"
        );
        let records = manifest_response["result"]["records"]
            .as_array()
            .ok_or("manifest records array")?;
        assert_eq!(records.len(), 1, "{manifest_response:#?}");
        assert_eq!(records[0]["id"], json!(new_id));
        assert_eq!(records[0]["kind"], json!("fact"));
        assert_eq!(records[0]["age_days"], json!(0));
        assert!(
            records[0].get("body").is_none(),
            "manifest is an index, never a dump: {manifest_response:#?}"
        );

        let bad_tier_response: Value = serde_json::from_str(
            &handle_unified_rpc_json(
                &runtime,
                &json!({
                    "jsonrpc": "2.0",
                    "id": 6,
                    "method": "meta/agent_memory/manifest",
                    "params": {
                        "identity": "identity:luka",
                        "tier": "everything"
                    },
                })
                .to_string(),
                Duration::from_secs(1),
                None,
                Some(&identity_ctx),
            )
            .await,
        )?;
        assert_eq!(bad_tier_response["error"]["code"], json!(-32602));

        Ok(())
    }

    /// One stdio call of `method` with `params`: the whole response.
    pub(super) async fn agent_memory_call(
        runtime: &UnifiedRuntime,
        identity_ctx: &IdentityFirstContext,
        method: &str,
        params: Value,
    ) -> Result<Value, Box<dyn std::error::Error + Send + Sync>> {
        Ok(serde_json::from_str(
            &handle_unified_rpc_json(
                runtime,
                &json!({"jsonrpc": "2.0", "id": 1, "method": method, "params": params}).to_string(),
                Duration::from_secs(1),
                None,
                Some(identity_ctx),
            )
            .await,
        )?)
    }

    /// A runtime that serves the agent memory methods over a SQLite store
    /// under `temp_dir`, with `identity` registered: the runtime, the identity
    /// context of its stdio calls, and the store as the provider it was given.
    pub(super) async fn agent_memory_rig(
        temp_dir: &tempfile::TempDir,
        namespace: &str,
        identity: &str,
    ) -> Result<
        (
            UnifiedRuntime,
            IdentityFirstContext,
            Arc<dyn crate::identity_first::AgentMemoryProvider>,
        ),
        Box<dyn std::error::Error + Send + Sync>,
    > {
        agent_memory_rig_over(temp_dir, namespace, identity, |store| store).await
    }

    /// [`agent_memory_rig`] whose runtime is given `provider_over(store)` as
    /// its memory provider, the SQLite store behind whatever the caller puts
    /// in front of it.
    async fn agent_memory_rig_over(
        temp_dir: &tempfile::TempDir,
        namespace: &str,
        identity: &str,
        provider_over: impl FnOnce(
            Arc<dyn crate::identity_first::AgentMemoryProvider>,
        ) -> Arc<dyn crate::identity_first::AgentMemoryProvider>,
    ) -> Result<
        (
            UnifiedRuntime,
            IdentityFirstContext,
            Arc<dyn crate::identity_first::AgentMemoryProvider>,
        ),
        Box<dyn std::error::Error + Send + Sync>,
    > {
        let runtime = Box::pin(
            UnifiedRuntime::builder()
                .mob_spec(rpc_test_mob_spec(temp_dir)?)
                .module_config(MetaConfig {
                    modules: Vec::new(),
                    discovery: DiscoverySpec {
                        namespace: namespace.to_string(),
                        modules: Vec::new(),
                    },
                    pre_spawn: Vec::new(),
                })
                .timeout(Duration::from_secs(1))
                .build(),
        )
        .await?;
        let identity_rt = IdentityRuntime::new(IdentityRuntimeConfig {
            continuity_store: Arc::new(LocalContinuityStore::in_memory()?),
            lease_provider: Arc::new(LocalLeaseProvider::new()),
            runtime_instance_id: namespace.to_string(),
            has_runtime_store: true,
            durability_policy: DurabilityPolicy::SyncWriteThrough,
            bridge: None,
            default_timeout: None,
        });
        let store: Arc<dyn crate::identity_first::AgentMemoryProvider> = Arc::new(
            crate::memory::SqliteAgentMemoryStore::open(temp_dir.path().join("agent-memory"))?,
        );
        let provider = provider_over(store);
        identity_rt
            .set_agent_memory(Some(
                crate::identity_first::AgentMemoryRuntimeInjector::new(
                    provider.clone(),
                    crate::identity_first::AgentMemoryConfig::default(),
                ),
            ))
            .await;
        identity_rt
            .register(DurableAgentSpec {
                identity: AgentIdentity::parse(identity)?,
                profile: meerkat_mob::ProfileName::from("worker"),
                addressability: AgentAddressability::Addressable,
                display_name: None,
                labels: Default::default(),
                context: None,
                additional_instructions: Vec::new(),
                initial_message: None,
                runtime_mode_override: None,
                backend: None,
                binding: None,
                placement: None,
            })
            .await
            .expect("the identity registers");
        let identity_ctx = IdentityFirstContext {
            runtime: crate::identity_first::PublicIdentityRuntime::new(
                Arc::new(identity_rt),
                runtime.mob_runtime().clone(),
            ),
            roster_provider: Arc::new(EmptyRosterProvider),
            topology_provider: None,
            customizer: None,
            agent_memory_provider: Some(provider.clone()),
            mob_definition: None,
            transcript_edit_service: None,
            compaction_floors: None,
        };
        Ok((runtime, identity_ctx, provider))
    }

    /// `answer` without the member `record_id`, in itself and in each of its
    /// `records`: the members an answer held before `record_id` was added.
    fn without_record_id(mut answer: Value) -> Value {
        if let Some(members) = answer.as_object_mut() {
            members.remove("record_id");
            if let Some(records) = members.get_mut("records").and_then(Value::as_array_mut) {
                for record in records {
                    if let Some(members) = record.as_object_mut() {
                        members.remove("record_id");
                    }
                }
            }
        }
        answer
    }

    /// The names of the members of `answer`, sorted.
    fn member_names(answer: &Value) -> Vec<&str> {
        let mut names: Vec<&str> = answer
            .as_object()
            .map(|members| members.keys().map(String::as_str).collect())
            .unwrap_or_default();
        names.sort_unstable();
        names
    }

    /// A whole replacement of the revision `prior` in the store, keeping the
    /// kind `preference` and `description`: the id of the new revision, the
    /// id an update over stdio answers as `memory_id`.
    async fn replaced_in_the_store(
        provider: &Arc<dyn crate::identity_first::AgentMemoryProvider>,
        realm: &str,
        identity: &str,
        prior: &str,
        (title, description, body): (&str, &str, &str),
    ) -> Result<String, Box<dyn std::error::Error + Send + Sync>> {
        Ok(provider
            .supersede(
                &crate::memory::records::MemoryScope::Identity {
                    realm: realm.to_string(),
                    identity: identity.to_string(),
                },
                prior,
                crate::memory::records::NewMemoryRecord {
                    kind: crate::memory::records::MemoryKind::Preference,
                    title: title.to_string(),
                    description: description.to_string(),
                    body: body.to_string(),
                    tags: Vec::new(),
                    evidence: Vec::new(),
                    verification: None,
                },
            )
            .await?)
    }

    /// A record as the agent's own tool writes it, with the kind `preference`
    /// and `description`: the id of its first revision, which is the record's
    /// id.
    async fn written_by_its_agent(
        provider: &Arc<dyn crate::identity_first::AgentMemoryProvider>,
        realm: &str,
        identity: &str,
        (title, description, body): (&str, &str, &str),
    ) -> Result<String, Box<dyn std::error::Error + Send + Sync>> {
        Ok(provider
            .remember_authored(
                &crate::memory::records::MemoryScope::Identity {
                    realm: realm.to_string(),
                    identity: identity.to_string(),
                },
                crate::memory::records::NewMemoryRecord {
                    kind: crate::memory::records::MemoryKind::Preference,
                    title: title.to_string(),
                    description: description.to_string(),
                    body: body.to_string(),
                    tags: Vec::new(),
                    evidence: Vec::new(),
                    verification: None,
                },
                crate::memory::records::MemoryAuthor::Agent {
                    identity: identity.to_string(),
                },
            )
            .await?
            .memory_id)
    }

    /// `meta/agent_memory/*` over stdio reach a record by its `record_id`,
    /// the id that stays the same across updates, and answer it beside
    /// `memory_id`. An update by `record_id` edits the record's active
    /// revision, whichever revision's id the request holds, and answers the
    /// new revision as `memory_id`, the replaced one as `supersedes` and the
    /// record as `record_id`; a recall by `record_id` reads that one record;
    /// a forget by `record_id` forgets the record. A request whose
    /// `memory_id` and `record_id` name different records is refused, typed,
    /// and changes nothing. Every unmet fact is reported, so one run shows
    /// all of them.
    ///
    /// The Console's arms build their answers with the same functions
    /// (`rpc/memory_methods.rs`, the answers of the agent memory methods)
    /// over the same runtime functions (`identity_first/runtime.rs`
    /// `revise_agent_memory_by`, `forget_agent_memory_target_by`,
    /// `recall_agent_memory_record`, `agent_memory_record_ids`).
    #[tokio::test]
    async fn unified_rpc_agent_memory_reaches_a_record_by_its_record_id()
    -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        const IDENTITY: &str = "identity:desk";
        const REALM: &str = "team";
        const TITLE: &str = "Standup time";
        const EDITED_TITLE: &str = "Daily standup time";
        const DESCRIPTION: &str = "when the daily standup starts";
        const THIRD_BODY: &str = "Standup is at ten.";

        let temp_dir = tempfile::tempdir()?;
        let (runtime, identity_ctx, provider) =
            agent_memory_rig(&temp_dir, "rpc-agent-memory-record-id-test", IDENTITY).await?;
        let scoped = |extra: Value| {
            let mut params = json!({"identity": IDENTITY, "realm": REALM});
            if let (Some(params), Some(extra)) = (params.as_object_mut(), extra.as_object()) {
                params.extend(extra.clone());
            }
            params
        };

        let record_id = written_by_its_agent(
            &provider,
            REALM,
            IDENTITY,
            (TITLE, DESCRIPTION, "Standup is at nine."),
        )
        .await?;
        // `second` is the record's active revision; `record_id`, its first
        // revision, is superseded.
        let second = replaced_in_the_store(
            &provider,
            REALM,
            IDENTITY,
            &record_id,
            (TITLE, DESCRIPTION, "Standup is at half past nine."),
        )
        .await?;
        assert_ne!(second, record_id);
        // Another record, for the request that names two records.
        let other = agent_memory_call(
            &runtime,
            &identity_ctx,
            "meta/agent_memory/remember",
            scoped(json!({"title": "Retro time", "body": "The retro is on Fridays."})),
        )
        .await?;
        let other_id = other["result"]["memory_id"]
            .as_str()
            .ok_or_else(|| format!("the remember answers an id: {other:#?}"))?
            .to_string();

        let mut unmet: Vec<String> = Vec::new();

        // An update by the record's id edits the active revision.
        let updated = agent_memory_call(
            &runtime,
            &identity_ctx,
            "meta/agent_memory/update",
            scoped(json!({"record_id": record_id, "title": EDITED_TITLE, "body": THIRD_BODY})),
        )
        .await?;
        let third = updated["result"]["memory_id"]
            .as_str()
            .unwrap_or_default()
            .to_string();
        if updated["error"].is_null() {
            if third.is_empty() || third == record_id || third == second {
                unmet.push(format!(
                    "the update's `memory_id` is not a new revision's id: {updated}"
                ));
            }
            if updated["result"]["supersedes"] != json!(second) {
                unmet.push(format!(
                    "the update does not name the active revision {second} as superseded: {updated}"
                ));
            }
            if updated["result"]["record_id"] != json!(record_id) {
                unmet.push(format!(
                    "the update does not answer the record's id {record_id}: {updated}"
                ));
            }
        } else {
            unmet.push(format!(
                "an update by `record_id` is refused: {}",
                updated["error"]
            ));
        }

        // A recall by the record's id reads that one record.
        let read = agent_memory_call(
            &runtime,
            &identity_ctx,
            "meta/agent_memory/recall",
            scoped(json!({"record_id": record_id})),
        )
        .await?;
        match read["result"]["records"].as_array().map(Vec::as_slice) {
            Some([record]) => {
                if record["record_id"] != json!(record_id) {
                    unmet.push(format!(
                        "a recall by `record_id` does not answer the record's id: {record}"
                    ));
                }
                if record["body"] != json!(THIRD_BODY) || record["memory_id"] != json!(third) {
                    unmet.push(format!(
                        "a recall by `record_id` does not read the active revision: {record}"
                    ));
                }
            }
            _ => unmet.push(format!(
                "a recall by `record_id` does not answer the one record: {read}"
            )),
        }

        // The manifest names the record beside the revision, and the update
        // kept the kind and the description the record held.
        let listed = agent_memory_call(
            &runtime,
            &identity_ctx,
            "meta/agent_memory/manifest",
            scoped(json!({"tier": "full"})),
        )
        .await?;
        let row = listed["result"]["records"]
            .as_array()
            .and_then(|rows| rows.iter().find(|row| row["title"] == json!(EDITED_TITLE)));
        match row {
            Some(row) => {
                if row["record_id"] != json!(record_id) {
                    unmet.push(format!(
                        "the manifest does not name the record's id beside the row: {row}"
                    ));
                }
                for (field, kept) in [("kind", "preference"), ("description", DESCRIPTION)] {
                    if row[field] != json!(kept) {
                        unmet.push(format!(
                            "the update did not keep the record's `{field}`: {}",
                            row[field]
                        ));
                    }
                }
            }
            None => unmet.push(format!(
                "the manifest lists no row with the edited title: {listed}"
            )),
        }

        // Remembering content the record holds answers its record id too.
        let remembered = agent_memory_call(
            &runtime,
            &identity_ctx,
            "meta/agent_memory/remember",
            scoped(json!({"title": EDITED_TITLE, "body": THIRD_BODY})),
        )
        .await?;
        if remembered["result"]["record_id"] != json!(record_id) {
            unmet.push(format!(
                "remembering content the record holds does not answer its record id: {remembered}"
            ));
        }

        // A request that names two records is refused, typed, and changes
        // nothing.
        for (method, extra) in [
            (
                "meta/agent_memory/update",
                json!({"title": "Refused", "body": "This update names two records."}),
            ),
            ("meta/agent_memory/forget", json!({})),
        ] {
            let mut params = scoped(json!({"memory_id": other_id, "record_id": record_id}));
            if let (Some(params), Some(extra)) = (params.as_object_mut(), extra.as_object()) {
                params.extend(extra.clone());
            }
            let refused = agent_memory_call(&runtime, &identity_ctx, method, params).await?;
            if refused["error"]["code"] != json!(-32602)
                || refused["error"]["data"]["kind"] != json!("memory_target_mismatch")
            {
                unmet.push(format!(
                    "{method} with a `memory_id` and a `record_id` of different records is not \
                     refused typed: {refused}"
                ));
            }
        }
        let both = agent_memory_call(
            &runtime,
            &identity_ctx,
            "meta/agent_memory/recall",
            scoped(json!({"selection": "always"})),
        )
        .await?;
        if both["result"]["records"].as_array().map(Vec::len) != Some(2) {
            unmet.push(format!(
                "after the refused requests the two records are not both recalled: {both}"
            ));
        }

        // A forget by `record_id` forgets the record, whichever revision's id
        // the request holds: here an earlier one.
        let forgotten = agent_memory_call(
            &runtime,
            &identity_ctx,
            "meta/agent_memory/forget",
            scoped(json!({"record_id": second})),
        )
        .await?;
        if forgotten["result"]["deleted"] != json!(true)
            || forgotten["result"]["record_id"] != json!(record_id)
            || forgotten["result"]["memory_id"] != json!(third)
        {
            unmet.push(format!(
                "a forget by `record_id` does not answer the record forgotten: {forgotten}"
            ));
        }
        let left = agent_memory_call(
            &runtime,
            &identity_ctx,
            "meta/agent_memory/recall",
            scoped(json!({"selection": "always"})),
        )
        .await?;
        let titles: Vec<&str> = left["result"]["records"]
            .as_array()
            .map(|records| {
                records
                    .iter()
                    .filter_map(|record| record["title"].as_str())
                    .collect()
            })
            .unwrap_or_default();
        if titles != ["Retro time"] {
            unmet.push(format!(
                "after the forget by `record_id` the recall answers {titles:?}"
            ));
        }

        assert!(unmet.is_empty(), "{unmet:#?}");
        Ok(())
    }

    /// A request as a caller of the released methods sends it, with
    /// `memory_id` alone, is answered as released in every member the answer
    /// had; `record_id` is the one member added. An update answers a new
    /// revision's id as `memory_id` and the id the request named as
    /// `supersedes`; recall and manifest name that revision; an update that
    /// names a revision a later one superseded is refused invalid params
    /// with the same message; a forget of such a revision answers
    /// `deleted: true` and leaves the record recalled; a forget of the
    /// active revision forgets the record. An update by an id the caller's
    /// scope holds no record of is refused as an id no record has, and a
    /// forget by it withdraws nothing. Every unmet fact is reported.
    #[tokio::test]
    async fn unified_rpc_agent_memory_answers_a_released_request_as_released()
    -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        const IDENTITY: &str = "identity:desk";
        const REALM: &str = "team";
        const TITLE: &str = "Standup time";
        const RECORD_MEMBERS: [&str; 6] = [
            "body",
            "created_at_ms",
            "memory_id",
            "tags",
            "title",
            "updated_at_ms",
        ];

        let temp_dir = tempfile::tempdir()?;
        let (runtime, identity_ctx, provider) =
            agent_memory_rig(&temp_dir, "rpc-agent-memory-released-test", IDENTITY).await?;
        let recall = || json!({"identity": IDENTITY, "realm": REALM, "selection": "always"});
        let update = |memory_id: &str, body: &str| {
            json!({
                "identity": IDENTITY,
                "realm": REALM,
                "memory_id": memory_id,
                "title": TITLE,
                "body": body,
                "tags": ["team"],
            })
        };
        let forget =
            |memory_id: &str| json!({"identity": IDENTITY, "realm": REALM, "memory_id": memory_id});

        let mut unmet: Vec<String> = Vec::new();

        let remembered = agent_memory_call(
            &runtime,
            &identity_ctx,
            "meta/agent_memory/remember",
            json!({
                "identity": IDENTITY,
                "realm": REALM,
                "title": TITLE,
                "body": "Standup is at nine.",
                "tags": ["team"],
            }),
        )
        .await?;
        let first = remembered["result"]["memory_id"]
            .as_str()
            .ok_or_else(|| format!("the remember answers an id: {remembered:#?}"))?
            .to_string();
        let as_released = without_record_id(remembered["result"].clone());
        if member_names(&as_released) != RECORD_MEMBERS
            || as_released["title"] != json!(TITLE)
            || as_released["body"] != json!("Standup is at nine.")
            || as_released["tags"] != json!(["team"])
        {
            unmet.push(format!(
                "the remember's answer is not the released record: {remembered}"
            ));
        }

        let updated = agent_memory_call(
            &runtime,
            &identity_ctx,
            "meta/agent_memory/update",
            update(&first, "Standup is at half past nine."),
        )
        .await?;
        let second = updated["result"]["memory_id"]
            .as_str()
            .ok_or_else(|| format!("the update answers an id: {updated:#?}"))?
            .to_string();
        if second == first
            || without_record_id(updated["result"].clone())
                != json!({"memory_id": second, "supersedes": first})
        {
            unmet.push(format!(
                "the update's answer is not a new `memory_id` and the named `supersedes`: {updated}"
            ));
        }

        let recalled = agent_memory_call(
            &runtime,
            &identity_ctx,
            "meta/agent_memory/recall",
            recall(),
        )
        .await?;
        match without_record_id(recalled["result"].clone())["records"]
            .as_array()
            .map(Vec::as_slice)
        {
            Some([record])
                if member_names(record) == RECORD_MEMBERS
                    && record["memory_id"] == json!(second) => {}
            _ => unmet.push(format!(
                "the recall does not answer the one record under the new revision's id: {recalled}"
            )),
        }
        let listed = agent_memory_call(
            &runtime,
            &identity_ctx,
            "meta/agent_memory/manifest",
            json!({"identity": IDENTITY, "realm": REALM, "tier": "full"}),
        )
        .await?;
        match without_record_id(listed["result"].clone())["records"]
            .as_array()
            .map(Vec::as_slice)
        {
            Some([row])
                if member_names(row) == ["age_days", "description", "id", "kind", "title"]
                    && row["id"] == json!(second) => {}
            _ => unmet.push(format!(
                "the manifest does not list the one row under the new revision's id: {listed}"
            )),
        }

        // `first` now names a revision that `second` superseded.
        let refused = agent_memory_call(
            &runtime,
            &identity_ctx,
            "meta/agent_memory/update",
            update(&first, "Standup is at ten."),
        )
        .await?;
        if refused["error"]
            != json!({
                "code": -32602,
                "message": format!(
                    "agent memory update failed: invalid agent memory record: op 0: record \
                     '{first}' is not active"
                ),
            })
        {
            unmet.push(format!(
                "an update that names a superseded revision is not refused as released: {refused}"
            ));
        }
        let of_the_earlier = agent_memory_call(
            &runtime,
            &identity_ctx,
            "meta/agent_memory/forget",
            forget(&first),
        )
        .await?;
        if without_record_id(of_the_earlier["result"].clone())
            != json!({"memory_id": first, "deleted": true})
        {
            unmet.push(format!(
                "a forget of a superseded revision does not answer as released: {of_the_earlier}"
            ));
        }
        let recalled = agent_memory_call(
            &runtime,
            &identity_ctx,
            "meta/agent_memory/recall",
            recall(),
        )
        .await?;
        if recalled["result"]["records"][0]["memory_id"] != json!(second) {
            unmet.push(format!(
                "after a forget of a superseded revision the record is not recalled: {recalled}"
            ));
        }

        let of_the_active = agent_memory_call(
            &runtime,
            &identity_ctx,
            "meta/agent_memory/forget",
            forget(&second),
        )
        .await?;
        if without_record_id(of_the_active["result"].clone())
            != json!({"memory_id": second, "deleted": true})
        {
            unmet.push(format!(
                "a forget of the active revision does not answer as released: {of_the_active}"
            ));
        }
        let recalled = agent_memory_call(
            &runtime,
            &identity_ctx,
            "meta/agent_memory/recall",
            recall(),
        )
        .await?;
        if recalled["result"] != json!({"records": []}) {
            unmet.push(format!(
                "after a forget of the active revision the recall is not empty: {recalled}"
            ));
        }
        let again = agent_memory_call(
            &runtime,
            &identity_ctx,
            "meta/agent_memory/forget",
            forget(&second),
        )
        .await?;
        if again["result"] != json!({"memory_id": second, "deleted": false}) {
            unmet.push(format!(
                "a forget of a forgotten revision does not answer as released: {again}"
            ));
        }

        // An id no record has, and the id of another identity's record: the
        // update is refused in one and the same words, as an id no record
        // has, and the forget withdraws nothing.
        let of_another_identity = written_as(
            &provider,
            REALM,
            "identity:other-desk",
            crate::memory::records::NewMemoryRecord {
                kind: crate::memory::records::MemoryKind::Fact,
                title: "Retro time".to_string(),
                description: String::new(),
                body: "The retro is on Fridays.".to_string(),
                tags: Vec::new(),
                evidence: Vec::new(),
                verification: None,
            },
        )
        .await?;
        for memory_id in ["mem-no-such-record".to_string(), of_another_identity] {
            let refused = agent_memory_call(
                &runtime,
                &identity_ctx,
                "meta/agent_memory/update",
                update(&memory_id, "Standup is at ten."),
            )
            .await?;
            if refused["error"]
                != json!({
                    "code": -32602,
                    "message": format!(
                        "agent memory update failed: invalid agent memory record: record \
                         '{memory_id}' does not exist"
                    ),
                })
            {
                unmet.push(format!(
                    "an update by an id the scope holds no record of is not refused as an id \
                     no record has: {refused}"
                ));
            }
            let nothing = agent_memory_call(
                &runtime,
                &identity_ctx,
                "meta/agent_memory/forget",
                forget(&memory_id),
            )
            .await?;
            if nothing["result"] != json!({"memory_id": memory_id, "deleted": false}) {
                unmet.push(format!(
                    "a forget by an id the scope holds no record of withdraws something: \
                     {nothing}"
                ));
            }
        }

        assert!(unmet.is_empty(), "{unmet:#?}");
        Ok(())
    }

    /// An update keeps what the request cannot name: the kind and the
    /// description of the record it edits. It wrote the kind `fact` and no
    /// description, whatever the record held.
    #[tokio::test]
    async fn unified_rpc_agent_memory_update_keeps_the_kind_and_the_description()
    -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        const IDENTITY: &str = "identity:desk";
        const REALM: &str = "team";
        const DESCRIPTION: &str = "when the daily standup starts";

        let temp_dir = tempfile::tempdir()?;
        let (runtime, identity_ctx, provider) =
            agent_memory_rig(&temp_dir, "rpc-agent-memory-kept-fields-test", IDENTITY).await?;
        let memory_id = written_by_its_agent(
            &provider,
            REALM,
            IDENTITY,
            ("Standup time", DESCRIPTION, "Standup is at nine."),
        )
        .await?;

        let updated = agent_memory_call(
            &runtime,
            &identity_ctx,
            "meta/agent_memory/update",
            json!({
                "identity": IDENTITY,
                "realm": REALM,
                "memory_id": memory_id,
                "title": "Daily standup time",
                "body": "Standup is at nine.",
            }),
        )
        .await?;
        assert!(updated["error"].is_null(), "{updated:#?}");
        let listed = agent_memory_call(
            &runtime,
            &identity_ctx,
            "meta/agent_memory/manifest",
            json!({"identity": IDENTITY, "realm": REALM, "tier": "full"}),
        )
        .await?;
        let rows = listed["result"]["records"]
            .as_array()
            .ok_or_else(|| format!("the manifest answers rows: {listed:#?}"))?;
        assert_eq!(rows.len(), 1, "{listed:#?}");
        assert_eq!(rows[0]["title"], json!("Daily standup time"), "{listed:#?}");
        assert_eq!(rows[0]["kind"], json!("preference"), "{listed:#?}");
        assert_eq!(rows[0]["description"], json!(DESCRIPTION), "{listed:#?}");
        Ok(())
    }

    /// The record `record` as an agent's own tool writes it into the memory
    /// of `identity`: the id of its first revision, which is the record's id.
    async fn written_as(
        provider: &Arc<dyn crate::identity_first::AgentMemoryProvider>,
        realm: &str,
        identity: &str,
        record: crate::memory::records::NewMemoryRecord,
    ) -> Result<String, Box<dyn std::error::Error + Send + Sync>> {
        Ok(provider
            .remember_authored(
                &crate::memory::records::MemoryScope::Identity {
                    realm: realm.to_string(),
                    identity: identity.to_string(),
                },
                record,
                crate::memory::records::MemoryAuthor::Agent {
                    identity: identity.to_string(),
                },
            )
            .await?
            .memory_id)
    }

    /// The stored revision `memory_id` of `realm`, as the store's panel
    /// reads it.
    async fn stored_revision(
        provider: &Arc<dyn crate::identity_first::AgentMemoryProvider>,
        realm: &str,
        memory_id: &str,
    ) -> Result<crate::memory::records::MemoryRecord, Box<dyn std::error::Error + Send + Sync>>
    {
        Ok(provider
            .as_memory_panel_store()
            .ok_or("the store reads its revisions")?
            .record_by_id(realm, memory_id)
            .await?
            .ok_or_else(|| format!("no stored revision {memory_id}"))?)
    }

    /// An update keeps how a fact was learned. The tag that records it
    /// (`epistemic:...`) stays when the request names other tags, and does
    /// not count against the request's limit of tags; the evidence and the
    /// verification claim stay while the body is unchanged and go when the
    /// request names another body. Every unmet fact is reported, so one run
    /// shows all of them.
    #[tokio::test]
    async fn unified_rpc_agent_memory_update_keeps_how_a_fact_was_learned()
    -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        const IDENTITY: &str = "identity:desk";
        const REALM: &str = "team";
        const BODY: &str = "Standup is at nine.";
        const LEARNED: &str = "epistemic:operator_said";

        let temp_dir = tempfile::tempdir()?;
        let (runtime, identity_ctx, provider) =
            agent_memory_rig(&temp_dir, "rpc-agent-memory-learned-test", IDENTITY).await?;
        let evidence = crate::memory::records::EvidenceRef {
            session_id: "session-1".to_string(),
            generation: 1,
            revision: None,
            range: None,
        };
        let claim = crate::memory::records::VerificationClaim {
            checked: "read the team calendar".to_string(),
            evidence: vec![evidence.clone()],
        };
        let first = written_as(
            &provider,
            REALM,
            IDENTITY,
            crate::memory::records::NewMemoryRecord {
                kind: crate::memory::records::MemoryKind::Fact,
                title: "Standup time".to_string(),
                description: String::new(),
                body: BODY.to_string(),
                tags: vec![LEARNED.to_string(), "standup".to_string()],
                evidence: vec![evidence.clone()],
                verification: Some(claim.clone()),
            },
        )
        .await?;
        let update = |memory_id: &str, body: &str, tags: Value| {
            json!({
                "identity": IDENTITY,
                "realm": REALM,
                "memory_id": memory_id,
                "title": "Daily standup time",
                "body": body,
                "tags": tags,
            })
        };
        let recalled_tags = || async {
            let recalled = agent_memory_call(
                &runtime,
                &identity_ctx,
                "meta/agent_memory/recall",
                json!({"identity": IDENTITY, "realm": REALM, "selection": "always"}),
            )
            .await?;
            Ok::<Value, Box<dyn std::error::Error + Send + Sync>>(
                recalled["result"]["records"][0]["tags"].clone(),
            )
        };

        let mut unmet: Vec<String> = Vec::new();

        // The request names another tag and keeps the body.
        let updated = agent_memory_call(
            &runtime,
            &identity_ctx,
            "meta/agent_memory/update",
            update(&first, BODY, json!(["team"])),
        )
        .await?;
        let second = updated["result"]["memory_id"]
            .as_str()
            .ok_or_else(|| format!("the update answers an id: {updated:#?}"))?
            .to_string();
        let tags = recalled_tags().await?;
        if tags != json!([LEARNED, "team"]) {
            unmet.push(format!(
                "after an update that names the tag `team` the record's tags are {tags}"
            ));
        }
        let revision = stored_revision(&provider, REALM, &second).await?;
        if revision.provenance.evidence != [evidence.clone()]
            || revision.provenance.verification.as_ref() != Some(&claim)
        {
            unmet.push(format!(
                "an update that keeps the body did not keep what backs it: {:?}",
                revision.provenance
            ));
        }

        // A request at the limit of tags is taken as before: the kept tag is
        // not one of the request's.
        let at_the_limit: Vec<String> = (1..=32).map(|n| format!("tag-{n:02}")).collect();
        let updated = agent_memory_call(
            &runtime,
            &identity_ctx,
            "meta/agent_memory/update",
            update(&second, BODY, json!(at_the_limit)),
        )
        .await?;
        let third = match updated["result"]["memory_id"].as_str() {
            Some(third) => third.to_string(),
            None => {
                unmet.push(format!(
                    "an update that names 32 tags is refused: {}",
                    updated["error"]
                ));
                second.clone()
            }
        };
        if updated["error"].is_null() {
            let tags = recalled_tags().await?;
            if tags.as_array().map(Vec::len) != Some(33)
                || !tags
                    .as_array()
                    .is_some_and(|tags| tags.contains(&json!(LEARNED)))
            {
                unmet.push(format!(
                    "after an update that names 32 tags the record's tags are {tags}"
                ));
            }
        }

        // The request names another body: what backed the earlier one goes,
        // the way the fact was learned stays.
        let updated = agent_memory_call(
            &runtime,
            &identity_ctx,
            "meta/agent_memory/update",
            update(&third, "Standup is at ten.", json!(["team"])),
        )
        .await?;
        let fourth = updated["result"]["memory_id"]
            .as_str()
            .ok_or_else(|| format!("the update answers an id: {updated:#?}"))?
            .to_string();
        let revision = stored_revision(&provider, REALM, &fourth).await?;
        if !revision.provenance.evidence.is_empty() || revision.provenance.verification.is_some() {
            unmet.push(format!(
                "an update that names another body kept what backed the earlier one: {:?}",
                revision.provenance
            ));
        }
        let tags = recalled_tags().await?;
        if tags != json!([LEARNED, "team"]) {
            unmet.push(format!(
                "after an update that names another body the record's tags are {tags}"
            ));
        }

        assert!(unmet.is_empty(), "{unmet:#?}");
        Ok(())
    }

    /// A request names no record of another identity. Two ids of one record
    /// in another identity's memory are answered as two ids no record has:
    /// the same bytes, for an update, a forget and a recall, by `memory_id`
    /// and `record_id` together and by `record_id` alone; and the other
    /// identity's record is left as it was. A recall by the `record_id` of a
    /// record that is held for review answers as one by an id no record has.
    #[tokio::test]
    async fn unified_rpc_agent_memory_names_no_record_of_another_identity()
    -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        const IDENTITY: &str = "identity:desk";
        const OTHER: &str = "identity:other-desk";
        const REALM: &str = "team";

        let record = || crate::memory::records::NewMemoryRecord {
            kind: crate::memory::records::MemoryKind::Fact,
            title: "Retro time".to_string(),
            description: String::new(),
            body: "The retro is on Fridays.".to_string(),
            tags: Vec::new(),
            evidence: Vec::new(),
            verification: None,
        };
        let requests = |first: &str, second: &str| {
            let scoped = |extra: Value| {
                let mut params = json!({"identity": IDENTITY, "realm": REALM});
                if let (Some(params), Some(extra)) = (params.as_object_mut(), extra.as_object()) {
                    params.extend(extra.clone());
                }
                params
            };
            vec![
                (
                    "meta/agent_memory/update",
                    scoped(json!({
                        "memory_id": first,
                        "record_id": second,
                        "title": "Taken",
                        "body": "Another identity's record.",
                    })),
                ),
                (
                    "meta/agent_memory/forget",
                    scoped(json!({"memory_id": first, "record_id": second})),
                ),
                (
                    "meta/agent_memory/forget",
                    scoped(json!({"memory_id": second, "record_id": first})),
                ),
                (
                    "meta/agent_memory/update",
                    scoped(json!({
                        "record_id": second,
                        "title": "Taken",
                        "body": "Another identity's record.",
                    })),
                ),
                (
                    "meta/agent_memory/forget",
                    scoped(json!({"record_id": second})),
                ),
                (
                    "meta/agent_memory/recall",
                    scoped(json!({"record_id": second})),
                ),
            ]
        };

        // The other identity's record, with two revisions.
        let with_dir = tempfile::tempdir()?;
        let (with_runtime, with_ctx, with_provider) =
            agent_memory_rig(&with_dir, "rpc-agent-memory-other-identity-test", IDENTITY).await?;
        let first = written_as(&with_provider, REALM, OTHER, record()).await?;
        let second = with_provider
            .supersede(
                &crate::memory::records::MemoryScope::Identity {
                    realm: REALM.to_string(),
                    identity: OTHER.to_string(),
                },
                &first,
                crate::memory::records::NewMemoryRecord {
                    body: "The retro is on Thursdays.".to_string(),
                    ..record()
                },
            )
            .await?;
        // A store that holds neither id.
        let without_dir = tempfile::tempdir()?;
        let (without_runtime, without_ctx, _without_provider) =
            agent_memory_rig(&without_dir, "rpc-agent-memory-no-such-ids-test", IDENTITY).await?;

        let mut differing: Vec<String> = Vec::new();
        for (method, params) in requests(&first, &second) {
            let with_the_record =
                agent_memory_call(&with_runtime, &with_ctx, method, params.clone()).await?;
            let without_it =
                agent_memory_call(&without_runtime, &without_ctx, method, params.clone()).await?;
            if with_the_record != without_it {
                differing.push(format!(
                    "{method} {params}: {with_the_record} where two ids no record has answer \
                     {without_it}"
                ));
            }
        }
        let left = stored_revision(&with_provider, REALM, &second).await?;
        if left.status != crate::memory::records::RecordStatus::Active
            || left.body != "The retro is on Thursdays."
        {
            differing.push(format!("the other identity's record was changed: {left:?}"));
        }

        // A held record of the asking identity is read as no record is.
        with_provider
            .as_taintable()
            .ok_or("the store takes a write gate")?
            .set_llm_write_gate(Arc::new(crate::memory::taint::TaintLlmWriteGate::new(
                None,
                crate::identity_first::AgentMemoryLlmWrites::Quarantined,
            )));
        let held = written_as(&with_provider, REALM, IDENTITY, record()).await?;
        let recall =
            |record_id: &str| json!({"identity": IDENTITY, "realm": REALM, "record_id": record_id});
        let of_the_held = agent_memory_call(
            &with_runtime,
            &with_ctx,
            "meta/agent_memory/recall",
            recall(&held),
        )
        .await?;
        let of_no_record = agent_memory_call(
            &with_runtime,
            &with_ctx,
            "meta/agent_memory/recall",
            recall("mem-no-such-record"),
        )
        .await?;
        if of_the_held != of_no_record || of_no_record["result"] != json!({"records": []}) {
            differing.push(format!(
                "a recall by a held record's id answers {of_the_held}, by an id no record has \
                 {of_no_record}"
            ));
        }

        assert!(differing.is_empty(), "{differing:#?}");
        Ok(())
    }

    /// A request names no record of another identity, whatever that record's
    /// stored rows hold. Both revisions of a record in another identity's
    /// memory are given a trust tier word this build does not know; an
    /// update and a forget by both ids (either way round), by `memory_id`
    /// alone and by `record_id` alone, and a recall by `record_id`, are
    /// answered with the same bytes as by two ids no record has, and no
    /// answer holds the word. Every id and word here is made up for this
    /// row, in stores of its own.
    #[tokio::test]
    async fn unified_rpc_agent_memory_names_no_record_of_another_identity_whose_rows_do_not_read()
    -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        const IDENTITY: &str = "identity:desk";
        const OTHER: &str = "identity:other-desk";
        const REALM: &str = "team";
        const UNREAD: &str = "tier-of-a-later-build";

        let record = || crate::memory::records::NewMemoryRecord {
            kind: crate::memory::records::MemoryKind::Fact,
            title: "Retro time".to_string(),
            description: String::new(),
            body: "The retro is on Fridays.".to_string(),
            tags: Vec::new(),
            evidence: Vec::new(),
            verification: None,
        };
        let requests = |first: &str, second: &str| {
            let scoped = |extra: Value| {
                let mut params = json!({"identity": IDENTITY, "realm": REALM});
                if let (Some(params), Some(extra)) = (params.as_object_mut(), extra.as_object()) {
                    params.extend(extra.clone());
                }
                params
            };
            let taken = |ids: Value| {
                let mut params = scoped(ids);
                if let Some(params) = params.as_object_mut() {
                    params.insert("title".to_string(), json!("Taken"));
                    params.insert("body".to_string(), json!("Another identity's record."));
                }
                params
            };
            vec![
                (
                    "meta/agent_memory/update",
                    taken(json!({"memory_id": first, "record_id": second})),
                ),
                (
                    "meta/agent_memory/update",
                    taken(json!({"memory_id": second, "record_id": first})),
                ),
                (
                    "meta/agent_memory/forget",
                    scoped(json!({"memory_id": first, "record_id": second})),
                ),
                (
                    "meta/agent_memory/forget",
                    scoped(json!({"memory_id": second, "record_id": first})),
                ),
                (
                    "meta/agent_memory/update",
                    taken(json!({"memory_id": second})),
                ),
                (
                    "meta/agent_memory/forget",
                    scoped(json!({"memory_id": second})),
                ),
                (
                    "meta/agent_memory/update",
                    taken(json!({"record_id": second})),
                ),
                (
                    "meta/agent_memory/forget",
                    scoped(json!({"record_id": second})),
                ),
                (
                    "meta/agent_memory/recall",
                    scoped(json!({"record_id": second})),
                ),
            ]
        };

        // The other identity's record, with two revisions; then both stored
        // rows hold the unread word.
        let with_dir = tempfile::tempdir()?;
        let (with_runtime, with_ctx, with_provider) =
            agent_memory_rig(&with_dir, "rpc-agent-memory-unread-rows-test", IDENTITY).await?;
        let first = written_as(&with_provider, REALM, OTHER, record()).await?;
        let second = with_provider
            .supersede(
                &crate::memory::records::MemoryScope::Identity {
                    realm: REALM.to_string(),
                    identity: OTHER.to_string(),
                },
                &first,
                crate::memory::records::NewMemoryRecord {
                    body: "The retro is on Thursdays.".to_string(),
                    ..record()
                },
            )
            .await?;
        let store = with_provider
            .as_bundled_store()
            .ok_or("the rig's provider is the bundled store")?;
        for id in [&first, &second] {
            assert_eq!(
                store.store_trust_word_for_test(REALM, id, UNREAD)?,
                1,
                "the row of {id} holds the unread word"
            );
        }
        // A store that holds neither id.
        let without_dir = tempfile::tempdir()?;
        let (without_runtime, without_ctx, _without_provider) =
            agent_memory_rig(&without_dir, "rpc-agent-memory-no-such-rows-test", IDENTITY).await?;

        let mut differing: Vec<String> = Vec::new();
        for (method, params) in requests(&first, &second) {
            let with_the_rows =
                agent_memory_call(&with_runtime, &with_ctx, method, params.clone()).await?;
            let without_them =
                agent_memory_call(&without_runtime, &without_ctx, method, params.clone()).await?;
            if with_the_rows != without_them {
                differing.push(format!(
                    "{method} {params}: {with_the_rows} where ids no record has answer \
                     {without_them}"
                ));
            }
            if with_the_rows.to_string().contains(UNREAD) {
                differing.push(format!(
                    "{method} {params}: the answer holds the row's word"
                ));
            }
        }
        assert!(differing.is_empty(), "{differing:#?}");
        Ok(())
    }

    /// A request that names a `memory_id` and a `record_id` of ONE record is
    /// served as its `memory_id` alone is: a forget that names a superseded
    /// revision withdraws that revision only, and an update that names the
    /// active revision replaces it.
    #[tokio::test]
    async fn unified_rpc_agent_memory_serves_two_ids_of_one_record_by_its_memory_id()
    -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        const IDENTITY: &str = "identity:desk";
        const REALM: &str = "team";

        let temp_dir = tempfile::tempdir()?;
        let (runtime, identity_ctx, _provider) =
            agent_memory_rig(&temp_dir, "rpc-agent-memory-two-ids-test", IDENTITY).await?;
        let call = |method: &'static str, extra: Value| {
            let mut params = json!({"identity": IDENTITY, "realm": REALM});
            if let (Some(params), Some(extra)) = (params.as_object_mut(), extra.as_object()) {
                params.extend(extra.clone());
            }
            agent_memory_call(&runtime, &identity_ctx, method, params)
        };

        let remembered = call(
            "meta/agent_memory/remember",
            json!({"title": "Standup time", "body": "Standup is at nine."}),
        )
        .await?;
        let first = remembered["result"]["memory_id"]
            .as_str()
            .ok_or_else(|| format!("the remember answers an id: {remembered:#?}"))?
            .to_string();
        let updated = call(
            "meta/agent_memory/update",
            json!({"memory_id": first, "title": "Standup time", "body": "Standup is at ten."}),
        )
        .await?;
        let second = updated["result"]["memory_id"]
            .as_str()
            .ok_or_else(|| format!("the update answers an id: {updated:#?}"))?
            .to_string();

        // `first` is superseded: the forget withdraws that revision only.
        let forgotten = call(
            "meta/agent_memory/forget",
            json!({"memory_id": first, "record_id": second}),
        )
        .await?;
        assert_eq!(
            forgotten["result"],
            json!({"memory_id": first, "deleted": true, "record_id": first}),
            "{forgotten:#?}"
        );
        let recalled = call("meta/agent_memory/recall", json!({"selection": "always"})).await?;
        assert_eq!(
            recalled["result"]["records"][0]["memory_id"],
            json!(second),
            "{recalled:#?}"
        );

        // `second` is the active revision: the update replaces it.
        let updated = call(
            "meta/agent_memory/update",
            json!({
                "memory_id": second,
                "record_id": first,
                "title": "Standup time",
                "body": "Standup is at eleven.",
            }),
        )
        .await?;
        assert!(updated["error"].is_null(), "{updated:#?}");
        assert_eq!(
            updated["result"]["supersedes"],
            json!(second),
            "{updated:#?}"
        );
        assert_eq!(updated["result"]["record_id"], json!(first), "{updated:#?}");
        assert_ne!(
            updated["result"]["memory_id"],
            json!(second),
            "{updated:#?}"
        );
        Ok(())
    }

    /// A memory provider that keeps no record ids: every operation is the
    /// SQLite store's, but for the whole-record surface, which it does not
    /// claim.
    struct NoRecordIds(Arc<dyn crate::identity_first::AgentMemoryProvider>);

    #[async_trait::async_trait]
    impl crate::identity_first::AgentMemoryProvider for NoRecordIds {
        async fn recall(
            &self,
            request: crate::identity_first::AgentMemoryRecallRequest,
        ) -> Result<
            Vec<crate::identity_first::AgentMemoryRecord>,
            crate::identity_first::AgentMemoryError,
        > {
            self.0.recall(request).await
        }

        async fn remember_by(
            &self,
            realm: &str,
            identity: &AgentIdentity,
            memory: crate::identity_first::NewAgentMemory,
            author: crate::memory::records::MemoryAuthor,
        ) -> Result<crate::identity_first::AgentMemoryRecord, crate::identity_first::AgentMemoryError>
        {
            self.0.remember_by(realm, identity, memory, author).await
        }

        fn supports_remember(&self) -> bool {
            true
        }

        async fn forget_by(
            &self,
            realm: &str,
            identity: &AgentIdentity,
            memory_id: &str,
            author: crate::memory::records::MemoryAuthor,
        ) -> Result<
            crate::identity_first::AgentMemoryForgetResult,
            crate::identity_first::AgentMemoryError,
        > {
            self.0.forget_by(realm, identity, memory_id, author).await
        }

        fn supports_forget(&self) -> bool {
            true
        }

        async fn supersede_by(
            &self,
            scope: &crate::memory::records::MemoryScope,
            prior: &str,
            record: crate::memory::records::NewMemoryRecord,
            author: crate::memory::records::MemoryAuthor,
        ) -> Result<crate::memory::records::MemoryId, crate::identity_first::AgentMemoryError>
        {
            self.0.supersede_by(scope, prior, record, author).await
        }

        fn supports_supersede(&self) -> bool {
            true
        }
    }

    /// With a provider that keeps no record ids, a request by `record_id` is
    /// refused as unsupported and changes nothing, and an answer holds no
    /// `record_id`: the released members alone.
    #[tokio::test]
    async fn unified_rpc_agent_memory_refuses_a_record_id_where_no_record_ids_are_kept()
    -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        const IDENTITY: &str = "identity:desk";
        const REALM: &str = "team";

        let temp_dir = tempfile::tempdir()?;
        let (runtime, identity_ctx, _provider) = agent_memory_rig_over(
            &temp_dir,
            "rpc-agent-memory-no-record-ids-test",
            IDENTITY,
            |store| Arc::new(NoRecordIds(store)),
        )
        .await?;
        let call = |method: &'static str, extra: Value| {
            let mut params = json!({"identity": IDENTITY, "realm": REALM});
            if let (Some(params), Some(extra)) = (params.as_object_mut(), extra.as_object()) {
                params.extend(extra.clone());
            }
            agent_memory_call(&runtime, &identity_ctx, method, params)
        };

        let remembered = call(
            "meta/agent_memory/remember",
            json!({"title": "Standup time", "body": "Standup is at nine."}),
        )
        .await?;
        let first = remembered["result"]["memory_id"]
            .as_str()
            .ok_or_else(|| format!("the remember answers an id: {remembered:#?}"))?
            .to_string();
        assert!(
            remembered["result"].get("record_id").is_none(),
            "{remembered:#?}"
        );

        for (method, extra) in [
            (
                "meta/agent_memory/update",
                json!({"record_id": first, "title": "Standup time", "body": "Standup is at ten."}),
            ),
            ("meta/agent_memory/forget", json!({"record_id": first})),
            ("meta/agent_memory/recall", json!({"record_id": first})),
            (
                "meta/agent_memory/forget",
                json!({"memory_id": first, "record_id": first}),
            ),
        ] {
            let refused = call(method, extra).await?;
            assert_eq!(
                refused["error"]["code"],
                json!(-32601),
                "{method}: {refused:#?}"
            );
        }

        // The record is as it was, and a request by `memory_id` is served
        // with the released members alone.
        let updated = call(
            "meta/agent_memory/update",
            json!({"memory_id": first, "title": "Standup time", "body": "Standup is at ten."}),
        )
        .await?;
        let second = updated["result"]["memory_id"]
            .as_str()
            .ok_or_else(|| format!("the update answers an id: {updated:#?}"))?
            .to_string();
        assert_eq!(
            updated["result"],
            json!({"memory_id": second, "supersedes": first}),
            "{updated:#?}"
        );
        let forgotten = call("meta/agent_memory/forget", json!({"memory_id": second})).await?;
        assert_eq!(
            forgotten["result"],
            json!({"memory_id": second, "deleted": true}),
            "{forgotten:#?}"
        );
        Ok(())
    }

    #[tokio::test]
    async fn unified_rpc_agent_memory_capabilities_do_not_advertise_read_only_writes()
    -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        let temp_dir = tempfile::tempdir()?;
        let runtime = Box::pin(
            UnifiedRuntime::builder()
                .mob_spec(rpc_test_mob_spec(&temp_dir)?)
                .module_config(MetaConfig {
                    modules: Vec::new(),
                    discovery: DiscoverySpec {
                        namespace: "rpc-agent-memory-read-only-test".to_string(),
                        modules: Vec::new(),
                    },
                    pre_spawn: Vec::new(),
                })
                .timeout(Duration::from_secs(1))
                .build(),
        )
        .await?;
        let identity_rt = IdentityRuntime::new(IdentityRuntimeConfig {
            continuity_store: Arc::new(LocalContinuityStore::in_memory()?),
            lease_provider: Arc::new(LocalLeaseProvider::new()),
            runtime_instance_id: "rpc-agent-memory-read-only-test".to_string(),
            has_runtime_store: true,
            durability_policy: DurabilityPolicy::SyncWriteThrough,
            bridge: None,
            default_timeout: None,
        });
        let provider: Arc<dyn crate::identity_first::AgentMemoryProvider> =
            Arc::new(ReadOnlyAgentMemoryProvider);
        let identity_ctx = IdentityFirstContext {
            runtime: crate::identity_first::PublicIdentityRuntime::new(
                Arc::new(identity_rt),
                runtime.mob_runtime().clone(),
            ),
            roster_provider: Arc::new(EmptyRosterProvider),
            topology_provider: None,
            customizer: None,
            agent_memory_provider: Some(provider),
            mob_definition: None,
            transcript_edit_service: None,
            compaction_floors: None,
        };

        let capabilities: Value = serde_json::from_str(
            &handle_unified_rpc_json(
                &runtime,
                &json!({
                    "jsonrpc": "2.0",
                    "id": 1,
                    "method": "meta/capabilities",
                })
                .to_string(),
                Duration::from_secs(1),
                None,
                Some(&identity_ctx),
            )
            .await,
        )?;
        let methods = capabilities["result"]["methods"]
            .as_array()
            .ok_or("methods should be an array")?;

        assert!(methods.contains(&json!("meta/agent_memory/recall")));
        assert!(!methods.contains(&json!("meta/agent_memory/remember")));
        assert!(!methods.contains(&json!("meta/agent_memory/forget")));
        Ok(())
    }

    #[test]
    fn identity_actor_timeout_rpc_preserves_owner_observations() {
        for stage in ["actor_command_admission", "actor_command_reply"] {
            let err = crate::identity_first::IdentityRuntimeError::ActorAdmissionTimeout {
                identity: crate::identity_first::AgentIdentity::parse("review:singleton")
                    .expect("valid identity"),
                operation: "deliver.submit_work",
                waited: std::time::Duration::from_millis(5),
                command: Some(crate::identity_first::ActorCommandTimeout {
                    command_kind: "SubmitWork",
                    stage,
                }),
            };
            let error = identity_error_response(json!("req-1"), &err)
                .error
                .expect("RPC error");
            assert_eq!(error.data, err.structured_data());
            let data = error.data.expect("timeout data");
            assert_eq!(data["stage"], stage);
            assert!(data.get("executed").is_none());
            assert!(data.get("retryable").is_none());
            assert!(error.message.contains("execution fate"));
            assert!(!error.message.contains("never started"));
        }
    }

    #[test]
    fn mobpack_authoring_rpc_helper_preserves_runtime_catalog_binding()
    -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        let runtime = crate::mobpack::MobpackRuntimeCatalogState {
            loaded_modules: vec!["editor-host".to_string()],
            runtime_methods: vec![
                "meta/mobpacks/catalogs".to_string(),
                "meta/mobpacks/apply_operation".to_string(),
                "meta/mobpacks/deploy".to_string(),
            ],
            has_contact_directory: true,
            has_peer_mob_handles: false,
            has_inproc_contacts: false,
            runtime_flow_rows: vec![json!({
                "id": "runtime_rpc_main",
                "source": "meta/runtime/flow_projection",
                "document": {
                    "mob_id": "runtime_rpc",
                    "flow": { "name": "main", "steps": [] },
                    "members": []
                },
                "validation": { "ok": true }
            })],
            runtime_agent_definition_sources: vec![json!({
                "id": "runtime_profiles_rpc",
                "name": "Runtime RPC profiles",
                "source": "meta/runtime/agent-definitions",
                "document": {
                    "mob_id": "runtime_rpc",
                    "members": [{
                        "id": "m_runtime_reviewer",
                        "name": "Runtime reviewer",
                        "role": "runtime_reviewer",
                        "profileBinding": "inline",
                        "model": "gpt-5.5",
                        "runtimeMode": "turn_driven",
                        "tools": ["builtins"],
                        "skills": ["mob.runtime.review"],
                        "schema": ""
                    }],
                    "schemas": []
                }
            })],
            runtime_skill_realms: vec![json!({
                "id": "runtime_rpc",
                "label": "Runtime RPC",
                "source": "meta/runtime/skills",
                "skills": [{
                    "id": "mob.runtime.review",
                    "label": "Runtime review",
                    "source": "inline",
                    "content": "Review runtime work."
                }]
            })],
        };

        let catalogs = super::handle_mobpack_authoring_rpc_with_runtime(
            "meta/mobpacks/catalogs",
            &json!({}),
            json!(1),
            Some(&runtime),
        )
        .expect("catalogs method");
        let catalogs: Value = serde_json::to_value(catalogs)?;
        assert_eq!(catalogs["result"]["runtime_backed"], json!(true));
        assert_eq!(
            catalogs["result"]["authoring_provider"]["runtime_binding"],
            json!("bound")
        );
        assert_eq!(
            catalogs["result"]["runtime_flows"][0]["id"],
            json!("runtime_rpc_main")
        );
        // The list also reads the draft store. An explicit store path keeps it
        // off the host's gateway home, which another Meta install on the same
        // machine may own (its drafts would add rows, and an unadopted
        // predecessor home refuses the call).
        let drafts = tempfile::tempdir()?;
        let listed = super::handle_mobpack_authoring_rpc_with_runtime(
            "meta/mobpacks/list",
            &json!({ "store_path": drafts.path().join("drafts.json") }),
            json!(2),
            Some(&runtime),
        )
        .expect("list method");
        let listed: Value = serde_json::to_value(listed)?;
        assert_eq!(listed["result"]["runtime_backed"], json!(true));
        assert_eq!(listed["result"]["rows"][0]["id"], json!("runtime_rpc_main"));
        assert_eq!(
            listed["result"]["rows"].as_array().map(Vec::len),
            Some(1),
            "an empty draft store adds no rows"
        );

        let fetched = super::handle_mobpack_authoring_rpc_with_runtime(
            "meta/mobpacks/get",
            &json!({ "id": "runtime_rpc_main" }),
            json!(3),
            Some(&runtime),
        )
        .expect("get method");
        let fetched: Value = serde_json::to_value(fetched)?;
        assert_eq!(fetched["result"]["runtime_backed"], json!(true));
        assert_eq!(fetched["result"]["row"]["id"], json!("runtime_rpc_main"));

        let definitions = super::handle_mobpack_authoring_rpc_with_runtime(
            "meta/agent_definitions/list",
            &json!({}),
            json!(4),
            Some(&runtime),
        )
        .expect("agent definitions method");
        let definitions: Value = serde_json::to_value(definitions)?;
        let runtime_definition = definitions["result"]["agent_definitions"]
            .as_array()
            .and_then(|rows| {
                rows.iter()
                    .find(|row| row["sourceOrigin"] == "meta/runtime/agent-definitions")
            })
            .expect("runtime profile definition");
        assert_eq!(runtime_definition["role"], json!("runtime_reviewer"));
        assert_eq!(
            runtime_definition["toolDefinitions"][0]["id"],
            json!("builtins")
        );
        assert_eq!(
            runtime_definition["skillDefinitions"][0]["id"],
            json!("mob.runtime.review")
        );
        assert_eq!(
            definitions["result"]["catalog_snapshot"]["runtime_backed"],
            json!(true)
        );

        let tools = super::handle_mobpack_authoring_rpc_with_runtime(
            "meta/tools/catalog",
            &json!({}),
            json!(5),
            Some(&runtime),
        )
        .expect("tools catalog method");
        let tools: Value = serde_json::to_value(tools)?;
        let mob_tool = tools["result"]["tool_catalog"]
            .as_array()
            .expect("tools")
            .iter()
            .find(|tool| tool["id"] == "mob")
            .expect("mob tool");
        assert_eq!(mob_tool["runtime_availability"]["available"], json!(false));

        let agents = super::handle_mobpack_authoring_rpc_with_runtime(
            "meta/agent_definitions/list",
            &json!({}),
            json!(3),
            Some(&runtime),
        )
        .expect("agent definitions method");
        let agents: Value = serde_json::to_value(agents)?;
        assert_eq!(agents["result"]["runtime_backed"], json!(true));
        let planner = agents["result"]["agent_definitions"]
            .as_array()
            .expect("agent definitions")
            .iter()
            .find(|definition| definition["role"] == "planner")
            .expect("planner definition");
        let planner_mob_tool = planner["toolDefinitions"]
            .as_array()
            .expect("planner tools")
            .iter()
            .find(|tool| tool["id"] == "mob")
            .expect("planner mob tool");
        assert_eq!(
            planner_mob_tool["runtimeAvailability"]["state"],
            json!("unavailable")
        );

        Ok(())
    }

    #[test]
    fn module_rpc_dispatches_mobpack_authoring_methods()
    -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        let config = MetaConfig {
            modules: Vec::new(),
            discovery: DiscoverySpec {
                namespace: "module-rpc-authoring-dispatch-test".to_string(),
                modules: Vec::new(),
            },
            pre_spawn: Vec::new(),
        };
        let mut runtime = crate::start_meta_runtime(config, Vec::new(), Duration::from_secs(1))?;

        let capabilities: Value = serde_json::from_str(&super::handle_meta_rpc_json(
            &mut runtime,
            &json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "meta/capabilities",
            })
            .to_string(),
            Duration::from_secs(1),
        ))?;
        let methods = capabilities["result"]["methods"]
            .as_array()
            .expect("methods array")
            .iter()
            .filter_map(Value::as_str)
            .collect::<Vec<_>>();
        for method in super::MOBPACK_AUTHORING_METHODS {
            assert!(
                methods.contains(method),
                "missing authoring method {method}"
            );
        }
        assert_eq!(
            capabilities["result"]["authoring_capabilities"]["runtime_mutation"],
            json!(false)
        );
        assert_eq!(
            capabilities["result"]["authoring_capabilities"]["host_mutation_methods"]["meta/mobpacks/deploy"],
            json!("when execute=true, writes a mobpack archive and runs rkat mob run on the host")
        );

        let schema: Value = serde_json::from_str(&super::handle_meta_rpc_json(
            &mut runtime,
            &json!({
                "jsonrpc": "2.0",
                "id": 2,
                "method": "meta/mobpacks/schema",
            })
            .to_string(),
            Duration::from_secs(1),
        ))?;
        assert!(schema["error"].is_null(), "{schema:#?}");
        assert_eq!(
            schema["result"]["commands"]["deploy_rpc"],
            json!("meta/mobpacks/deploy")
        );
        assert!(schema["result"]["agent_definitions"].is_null());

        let _ = runtime.shutdown();
        Ok(())
    }

    #[test]
    fn generated_runtime_ids_match_their_durable_identity_prefix() {
        assert!(!rpc_member_id_matches_durable_identity(
            "rt:review:singleton:0",
            "review:singleton",
        ));
        assert!(!rpc_member_id_matches_durable_identity(
            "review:singleton:gen1",
            "review:singleton",
        ));
        assert!(!rpc_member_id_matches_durable_identity(
            "review:singleton:1",
            "review:singleton",
        ));
        assert!(!rpc_member_id_matches_durable_identity(
            "rt:reviewer:singleton:0",
            "review:singleton",
        ));
        assert!(!rpc_member_id_matches_durable_identity(
            "rt:review:singleton:qa:0",
            "review:singleton",
        ));
        assert!(!rpc_member_id_matches_durable_identity(
            "review:singleton:qa",
            "review:singleton",
        ));
        assert_eq!(
            rpc_runtime_alias_generation("rt:review:singleton:7", "review:singleton"),
            Some(7)
        );
        assert_eq!(
            rpc_runtime_alias_generation("rt:review:singleton:8", "review:other"),
            None
        );
    }

    #[test]
    fn rpc_live_identity_visibility_matches_delegate_projection_labels() {
        assert!(rpc_live_identity_alias_visible("worker", &BTreeMap::new()));

        let mut labels = BTreeMap::new();
        labels.insert("role".to_string(), "delegate".to_string());
        labels.insert("source_mob_id".to_string(), "mob-a".to_string());
        labels.insert("agent_identity".to_string(), "review:singleton".to_string());
        assert!(!rpc_live_identity_alias_visible("worker", &labels));
        assert!(!rpc_live_identity_alias_visible("delegate", &labels));
    }

    /// A declaration says nothing of the mob an identity is of: an identity
    /// whose status declares a `source_mob_id` label is judged like one that
    /// does not, whatever profile or role it declares.
    #[test]
    fn an_identity_status_is_shown_without_a_declared_mob() {
        let status = |labels: Value| -> crate::identity_first::IdentityStatus {
            serde_json::from_value(json!({
                "identity": "review:declared",
                "state": "dormant",
                "addressability": "addressable",
                "profile": "delegate",
                "labels": labels,
            }))
            .expect("identity status")
        };
        let plain = status(json!({ "team": "review" }));
        let declared = status(json!({ "team": "review", "source_mob_id": "another-mob" }));
        assert!(rpc_identity_status_visible(&plain));
        assert_eq!(
            rpc_identity_status_visible(&declared),
            rpc_identity_status_visible(&plain),
            "the same answer with and without the declared label"
        );
    }

    #[test]
    fn ambiguous_live_alias_errors_include_structured_data() -> Result<(), serde_json::Error> {
        let response: Value = serde_json::from_str(&error_response(
            json!(1),
            -32602,
            "ambiguous live identity alias review:singleton: candidates [rt:review:singleton:0, rt:review:singleton:1]",
        ))?;

        assert_eq!(
            response["error"]["data"]["kind"],
            json!("ambiguous_live_identity_alias")
        );
        assert_eq!(
            response["error"]["data"]["identity"],
            json!("review:singleton")
        );
        assert_eq!(
            response["error"]["data"]["candidates"],
            json!(["rt:review:singleton:0", "rt:review:singleton:1"])
        );
        Ok(())
    }

    #[test]
    fn wrapped_ambiguous_live_alias_errors_include_structured_data() -> Result<(), serde_json::Error>
    {
        let response: Value = serde_json::from_str(&error_response(
            json!(1),
            -32602,
            "invalid identity: ambiguous live identity alias review:singleton: candidates [rt:review:singleton:0, rt:review:singleton:1]",
        ))?;

        assert_eq!(
            response["error"]["data"]["kind"],
            json!("ambiguous_live_identity_alias")
        );
        assert_eq!(
            response["error"]["data"]["identity"],
            json!("review:singleton")
        );
        assert_eq!(
            response["error"]["data"]["candidates"],
            json!(["rt:review:singleton:0", "rt:review:singleton:1"])
        );
        Ok(())
    }

    #[tokio::test]
    async fn runtime_id_live_only_resolution_rejects_duplicate_projected_identity()
    -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        let temp_dir = tempfile::tempdir()?;
        let runtime = Box::pin(
            UnifiedRuntime::builder()
                .mob_spec(rpc_test_mob_spec(&temp_dir)?)
                .module_config(MetaConfig {
                    modules: Vec::new(),
                    discovery: DiscoverySpec {
                        namespace: "rpc-identity-alias-test".to_string(),
                        modules: Vec::new(),
                    },
                    pre_spawn: Vec::new(),
                })
                .timeout(Duration::from_secs(1))
                .build(),
        )
        .await?;
        for runtime_id in ["rt:review:singleton:0", "rt:review:singleton:1"] {
            let mut labels = BTreeMap::new();
            labels.insert("agent_identity".to_string(), "review:singleton".to_string());
            spawn_identity_projection_fixture(
                &runtime,
                SpawnMemberSpec::from_wire(
                    "worker".to_string(),
                    runtime_id.to_string(),
                    Some("You are a duplicate Review Agent.".into()),
                    None,
                    None,
                )
                .with_labels(labels),
            )
            .await?;
        }
        let identity_rt = IdentityRuntime::new(IdentityRuntimeConfig {
            continuity_store: Arc::new(LocalContinuityStore::in_memory()?),
            lease_provider: Arc::new(LocalLeaseProvider::new()),
            runtime_instance_id: "rpc-identity-alias-test".to_string(),
            has_runtime_store: true,
            durability_policy: DurabilityPolicy::SyncWriteThrough,
            bridge: None,
            default_timeout: None,
        });

        let err = resolve_rpc_identity_control_target(
            &default_mob(&runtime).await,
            &identity_rt,
            "rt:review:singleton:0",
        )
        .await
        .expect_err("runtime-id live-only fallback should reject duplicate durable alias");
        assert!(
            err.to_string()
                .contains("ambiguous live identity alias review:singleton"),
            "unexpected error: {err}"
        );

        Ok(())
    }

    #[tokio::test]
    async fn stdio_identity_methods_refuse_a_stale_runtime_id_with_the_typed_binding_refusal()
    -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        // After a reset the predecessor's generated id is no identity's binding
        // and no live member carries it: the reset rebinds the identity's one
        // roster row. Here no member is live at all.
        let temp_dir = tempfile::tempdir()?;
        let runtime = Box::pin(
            UnifiedRuntime::builder()
                .mob_spec(rpc_test_mob_spec(&temp_dir)?)
                .module_config(MetaConfig {
                    modules: Vec::new(),
                    discovery: DiscoverySpec {
                        namespace: "rpc-stale-runtime-id-test".to_string(),
                        modules: Vec::new(),
                    },
                    pre_spawn: Vec::new(),
                })
                .timeout(Duration::from_secs(1))
                .build(),
        )
        .await?;
        let core_bridge = Arc::new(CoreReadsBridge::default());
        let identity_runtime = Arc::new(IdentityRuntime::new(IdentityRuntimeConfig {
            continuity_store: Arc::new(LocalContinuityStore::in_memory()?),
            lease_provider: Arc::new(LocalLeaseProvider::new()),
            runtime_instance_id: "rpc-stale-runtime-id-test".to_string(),
            has_runtime_store: true,
            durability_policy: DurabilityPolicy::SyncWriteThrough,
            bridge: Some(core_bridge.clone()),
            default_timeout: None,
        }));
        // An implicit delegate member the stdio surface hides, bound at
        // generation 1 like the singleton.
        let hidden_identity = AgentIdentity::parse("review:delegate")?;
        register_live(
            &identity_runtime,
            &core_bridge.core,
            DurableAgentSpec {
                identity: hidden_identity.clone(),
                profile: meerkat_mob::ProfileName::from("delegate"),
                addressability: AgentAddressability::Addressable,
                display_name: None,
                labels: BTreeMap::from([("source_mob_id".to_string(), "child-mob".to_string())]),
                context: None,
                additional_instructions: Vec::new(),
                initial_message: None,
                runtime_mode_override: None,
                backend: None,
                binding: None,
                placement: None,
            },
            1,
            meerkat_core::types::SessionId::new(),
        )
        .await?;
        let identity = AgentIdentity::parse("review:singleton")?;
        let session_id = meerkat_core::types::SessionId::new();
        register_live(
            &identity_runtime,
            &core_bridge.core,
            DurableAgentSpec {
                identity: identity.clone(),
                profile: meerkat_mob::ProfileName::from("worker"),
                addressability: AgentAddressability::Addressable,
                display_name: None,
                labels: BTreeMap::new(),
                context: None,
                additional_instructions: Vec::new(),
                initial_message: None,
                runtime_mode_override: None,
                backend: None,
                binding: None,
                placement: None,
            },
            1,
            session_id.clone(),
        )
        .await?;
        let identity_ctx = IdentityFirstContext {
            runtime: crate::identity_first::PublicIdentityRuntime::new(
                identity_runtime.clone(),
                runtime.mob_runtime().clone(),
            ),
            roster_provider: Arc::new(EmptyRosterProvider),
            topology_provider: None,
            customizer: None,
            agent_memory_provider: None,
            mob_definition: Some(runtime.mob_handle().definition().clone()),
            transcript_edit_service: None,
            // Wired, so meta/compact_member reaches its identity target.
            compaction_floors: Some(Arc::new(
                crate::identity_first::CompactionFloorRegistry::default(),
            )),
        };
        let call = |method: &'static str, requested: &'static str| {
            let runtime = &runtime;
            let identity_ctx = &identity_ctx;
            async move {
                let params = if method == "meta/get_member" {
                    json!({ "member_id": requested })
                } else {
                    json!({ "identity": requested })
                };
                let request = json!({
                    "jsonrpc": "2.0",
                    "id": 1,
                    "method": method,
                    "params": params,
                })
                .to_string();
                let response = handle_unified_rpc_json(
                    runtime,
                    &request,
                    Duration::from_secs(1),
                    None,
                    Some(identity_ctx),
                )
                .await;
                serde_json::from_str::<Value>(&response)
            }
        };

        // Every identity method the stale-binding refusal covers: the identity
        // status, inspect and lifecycle methods, the delivery methods, and
        // three operator member verbs (the operator path answers through its
        // own response conversion). meta/member_activate_instruction and
        // meta/bound_member_transcript need an activation and a wired
        // transcript service before they resolve; the operator verb harness
        // covers them (operator_verbs_with_preconditions_refuse_a_stale_runtime_id).
        // meta/set_instruction's member target is checked after the loop.
        for method in [
            "meta/status_identity",
            "meta/inspect_identity",
            "meta/retire",
            "meta/respawn",
            "meta/reset",
            "meta/delete_identity",
            "meta/send",
            "meta/send_status",
            "meta/input_facts",
            "meta/interact",
            "meta/dispatch",
            "meta/recover_delivery",
            "meta/turn_result",
            "meta/wait_for_turn",
            "meta/subscribe",
            "meta/wait_for_completion",
            "meta/completion_cursor",
            "meta/member_instruction_activations",
            "meta/compact_member",
            "meta/instruction_status",
        ] {
            let response = Box::pin(call(method, "rt:review:singleton:0")).await?;
            assert_eq!(
                response["error"],
                json!({
                    "code": -32000,
                    "message": "identity runtime binding for review:singleton points at \
                                rt:review:singleton:1, but requested live member is \
                                rt:review:singleton:0",
                    "data": {
                        "kind": "stale_identity_runtime_binding",
                        "identity": "review:singleton",
                        "registered_runtime_member_id": "rt:review:singleton:1",
                        "live_runtime_member_id": "rt:review:singleton:0",
                        "registered_session_id": session_id.to_string(),
                        "live_session_id": null,
                    },
                }),
                "{method} answers a stale runtime id with the typed refusal: {response:#?}"
            );

            // A runtime id of an identity the identity runtime does not know
            // stays not found.
            let unknown = Box::pin(call(method, "rt:review:nobody:0")).await?;
            assert_eq!(
                (&unknown["error"]["code"], &unknown["error"]["message"]),
                (
                    &json!(-32602),
                    &json!("invalid identity: runtime identity not found: rt:review:nobody:0")
                ),
                "{method}: {unknown:#?}"
            );

            // A declaration says nothing of the mob an identity is of: the
            // stale runtime id of an identity declared with the `delegate`
            // profile and a `source_mob_id` label answers the typed refusal
            // of any other identity, not "hidden by policy".
            let declared = Box::pin(call(method, "rt:review:delegate:0")).await?;
            assert_eq!(
                (
                    &declared["error"]["code"],
                    &declared["error"]["data"]["kind"],
                    &declared["error"]["data"]["identity"],
                    &declared["error"]["data"]["registered_runtime_member_id"],
                ),
                (
                    &json!(-32000),
                    &json!("stale_identity_runtime_binding"),
                    &json!("review:delegate"),
                    &json!("rt:review:delegate:1"),
                ),
                "{method}: {declared:#?}"
            );
        }

        // The stdio member methods send the same six-field data object.
        let member = Box::pin(call("meta/get_member", "rt:review:singleton:0")).await?;
        assert_eq!(
            member["error"],
            json!({
                "code": -32000,
                "message": "identity runtime binding for review:singleton points at \
                            rt:review:singleton:1, but requested live member is \
                            rt:review:singleton:0",
                "data": {
                    "kind": "stale_identity_runtime_binding",
                    "identity": "review:singleton",
                    "registered_runtime_member_id": "rt:review:singleton:1",
                    "live_runtime_member_id": "rt:review:singleton:0",
                    "registered_session_id": session_id.to_string(),
                    "live_session_id": null,
                },
            }),
            "{member:#?}"
        );
        // An operator instruction's member target passes the same gate, and
        // the refused write records nothing.
        let write = Box::pin(handle_unified_rpc_json(
            &runtime,
            &json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "meta/set_instruction",
                "params": {
                    "namespace": "host",
                    "key": "persona",
                    "revision": 1,
                    "body": "Answer as the reviewer.",
                    "target": { "kind": "member", "identity": "rt:review:singleton:0" },
                },
            })
            .to_string(),
            Duration::from_secs(1),
            None,
            Some(&identity_ctx),
        ))
        .await;
        let write = serde_json::from_str::<Value>(&write)?;
        assert_eq!(
            write["error"]["data"]["kind"],
            json!("stale_identity_runtime_binding"),
            "{write:#?}"
        );
        let records = runtime
            .mob_handle()
            .operator_instruction_status(meerkat_mob::OperatorInstructionStatusQuery::default())
            .await?;
        assert!(
            records.desired.is_empty(),
            "the refused write records nothing: {records:?}"
        );
        let status = identity_runtime.status(&identity).await?;
        assert_eq!(
            (
                status.state,
                status
                    .agent_runtime_id
                    .as_ref()
                    .map(|runtime_id| runtime_id.as_str().to_string()),
                status.session_id,
            ),
            (
                IdentityLifecycleState::Active,
                Some("rt:review:singleton:1".to_string()),
                Some(session_id),
            ),
            "refusing a stale runtime id changes nothing"
        );
        let _ = runtime.mob_handle().stop().await;
        Ok(())
    }

    #[tokio::test]
    async fn durable_resolution_prefers_registered_live_binding_over_stale_duplicates()
    -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        let temp_dir = tempfile::tempdir()?;
        let runtime = Box::pin(
            UnifiedRuntime::builder()
                .mob_spec(rpc_test_mob_spec(&temp_dir)?)
                .module_config(MetaConfig {
                    modules: Vec::new(),
                    discovery: DiscoverySpec {
                        namespace: "rpc-identity-alias-test".to_string(),
                        modules: Vec::new(),
                    },
                    pre_spawn: Vec::new(),
                })
                .timeout(Duration::from_secs(1))
                .build(),
        )
        .await?;
        for runtime_id in ["rt:review:singleton:0", "rt:review:singleton:1"] {
            let mut labels = BTreeMap::new();
            labels.insert("agent_identity".to_string(), "review:singleton".to_string());
            spawn_identity_projection_fixture(
                &runtime,
                SpawnMemberSpec::from_wire(
                    "worker".to_string(),
                    runtime_id.to_string(),
                    Some("You are a duplicate Review Agent.".into()),
                    None,
                    None,
                )
                .with_labels(labels),
            )
            .await?;
        }
        let core_bridge = Arc::new(CoreReadsBridge::default());
        let identity_rt = IdentityRuntime::new(IdentityRuntimeConfig {
            continuity_store: Arc::new(LocalContinuityStore::in_memory()?),
            lease_provider: Arc::new(LocalLeaseProvider::new()),
            runtime_instance_id: "rpc-identity-alias-test".to_string(),
            has_runtime_store: true,
            durability_policy: DurabilityPolicy::SyncWriteThrough,
            bridge: Some(core_bridge.clone()),
            default_timeout: None,
        });
        let identity = AgentIdentity::parse("review:singleton")?;
        register_live(
            &identity_rt,
            &core_bridge.core,
            DurableAgentSpec {
                identity,
                profile: meerkat_mob::ProfileName::from("worker"),
                addressability: AgentAddressability::Addressable,
                display_name: None,
                labels: BTreeMap::new(),
                context: None,
                additional_instructions: Vec::new(),
                initial_message: None,
                runtime_mode_override: None,
                backend: None,
                binding: None,
                placement: None,
            },
            1,
            meerkat_core::types::SessionId::new(),
        )
        .await?;

        let target = resolve_rpc_identity_control_target(
            &default_mob(&runtime).await,
            &identity_rt,
            "review:singleton",
        )
        .await?;
        assert_eq!(target.identity.as_str(), "review:singleton");
        assert_eq!(
            target
                .live
                .as_ref()
                .map(|alias| alias.runtime_member_id.as_str()),
            Some("rt:review:singleton:1")
        );

        let target = resolve_rpc_identity_control_target(
            &default_mob(&runtime).await,
            &identity_rt,
            "rt:review:singleton:1",
        )
        .await?;
        assert_eq!(
            target
                .live
                .as_ref()
                .map(|alias| alias.runtime_member_id.as_str()),
            Some("rt:review:singleton:1")
        );

        let stale_target = resolve_rpc_identity_control_target(
            &default_mob(&runtime).await,
            &identity_rt,
            "rt:review:singleton:0",
        )
        .await?;
        assert_eq!(
            stale_target
                .live
                .as_ref()
                .map(|alias| alias.runtime_member_id.as_str()),
            Some("rt:review:singleton:0")
        );
        let stale_response =
            super::rpc_stale_live_alias_error_response(&identity_rt, &stale_target, json!(99))
                .await
                .expect("old reset generation should be rejected as stale");
        assert_eq!(
            stale_response
                .error
                .as_ref()
                .and_then(|error| error.data.as_ref())
                .and_then(|data| data.get("kind")),
            Some(&json!("stale_identity_runtime_binding"))
        );
        assert_eq!(
            stale_response
                .error
                .as_ref()
                .and_then(|error| error.data.as_ref())
                .and_then(|data| data.get("registered_runtime_member_id")),
            Some(&json!("rt:review:singleton:1"))
        );
        assert_eq!(
            stale_response
                .error
                .as_ref()
                .and_then(|error| error.data.as_ref())
                .and_then(|data| data.get("live_runtime_member_id")),
            Some(&json!("rt:review:singleton:0"))
        );

        Ok(())
    }

    /// The stdio stale-live-alias guard never lets a live alias through
    /// unchecked: when the identity's binding cannot be read, the guard
    /// refuses typed and retryable, so a verb never acts on a stale
    /// generation's live member for want of the read.
    #[tokio::test]
    async fn stale_live_alias_guard_refuses_typed_when_the_binding_cannot_be_read()
    -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        let temp_dir = tempfile::tempdir()?;
        let runtime = Box::pin(
            UnifiedRuntime::builder()
                .mob_spec(rpc_test_mob_spec(&temp_dir)?)
                .module_config(MetaConfig {
                    modules: Vec::new(),
                    discovery: DiscoverySpec {
                        namespace: "rpc-identity-alias-unreadable-test".to_string(),
                        modules: Vec::new(),
                    },
                    pre_spawn: Vec::new(),
                })
                .timeout(Duration::from_secs(1))
                .build(),
        )
        .await?;
        for runtime_id in ["rt:review:singleton:0", "rt:review:singleton:1"] {
            let mut labels = BTreeMap::new();
            labels.insert("agent_identity".to_string(), "review:singleton".to_string());
            spawn_identity_projection_fixture(
                &runtime,
                SpawnMemberSpec::from_wire(
                    "worker".to_string(),
                    runtime_id.to_string(),
                    Some("You are a duplicate Review Agent.".into()),
                    None,
                    None,
                )
                .with_labels(labels),
            )
            .await?;
        }
        let core_bridge = Arc::new(CoreReadsBridge::default());
        let identity_rt = IdentityRuntime::new(IdentityRuntimeConfig {
            continuity_store: Arc::new(LocalContinuityStore::in_memory()?),
            lease_provider: Arc::new(LocalLeaseProvider::new()),
            runtime_instance_id: "rpc-identity-alias-unreadable-test".to_string(),
            has_runtime_store: true,
            durability_policy: DurabilityPolicy::SyncWriteThrough,
            bridge: Some(core_bridge.clone()),
            default_timeout: None,
        });
        register_live(
            &identity_rt,
            &core_bridge.core,
            DurableAgentSpec {
                identity: AgentIdentity::parse("review:singleton")?,
                profile: meerkat_mob::ProfileName::from("worker"),
                addressability: AgentAddressability::Addressable,
                display_name: None,
                labels: BTreeMap::new(),
                context: None,
                additional_instructions: Vec::new(),
                initial_message: None,
                runtime_mode_override: None,
                backend: None,
                binding: None,
                placement: None,
            },
            1,
            meerkat_core::types::SessionId::new(),
        )
        .await?;
        let stale_target = resolve_rpc_identity_control_target(
            &default_mob(&runtime).await,
            &identity_rt,
            "rt:review:singleton:0",
        )
        .await?;
        assert_eq!(
            stale_target
                .live
                .as_ref()
                .map(|alias| alias.runtime_member_id.as_str()),
            Some("rt:review:singleton:0")
        );

        // The target resolved; the guard's own read of the binding fails.
        core_bridge.fail_history_reads(0, u64::MAX);
        let response =
            super::rpc_stale_live_alias_error_response(&identity_rt, &stale_target, json!(99))
                .await
                .expect("a live alias whose binding cannot be read must be refused, not passed");
        assert!(response.result.is_none(), "{response:?}");
        let error = response.error.expect("the guard's refusal");
        assert_eq!(
            error.code,
            super::IDENTITY_HISTORY_UNAVAILABLE_CODE,
            "{error:?}"
        );
        assert_eq!(
            error.data,
            Some(json!({
                "kind": "identity_history_unavailable",
                "identity": "review:singleton",
                "retryable": true,
            }))
        );

        let _ = runtime.mob_handle().stop().await;
        Ok(())
    }

    #[tokio::test]
    async fn current_generation_resolvers_ignore_stale_reset_member_rows()
    -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        let temp_dir = tempfile::tempdir()?;
        let mut runtime = Box::pin(
            UnifiedRuntime::builder()
                .mob_spec(rpc_test_mob_spec(&temp_dir)?)
                .module_config(MetaConfig {
                    modules: Vec::new(),
                    discovery: DiscoverySpec {
                        namespace: "rpc-current-generation-target-test".to_string(),
                        modules: Vec::new(),
                    },
                    pre_spawn: Vec::new(),
                })
                .timeout(Duration::from_secs(1))
                .build(),
        )
        .await?;
        let durable_identity = "review:current-generation";
        // ONE stable roster row. This used to seat two, rt:...:0 and rt:...:1,
        // because the generation was part of the roster id and a reset left the
        // predecessor behind for resolvers to skip. Under the durable-roster
        // contract there is exactly one row per identity and a reset REPLACES
        // its binding, so two live generations cannot coexist as rows. The
        // property still worth guarding is that the resolver follows the
        // replacement and refuses a stale binding projection, which is what this
        // test now asserts.
        let successor_alias = "rt:review:current-generation:1";
        spawn_identity_projection_fixture(
            &runtime,
            SpawnMemberSpec::from_wire(
                "worker".to_string(),
                durable_identity.to_string(),
                None,
                None,
                None,
            )
            .with_labels(BTreeMap::from([(
                "agent_identity".to_string(),
                durable_identity.to_string(),
            )])),
        )
        .await?;

        let core_bridge = Arc::new(CoreReadsBridge::default());
        let identity_runtime = Arc::new(IdentityRuntime::new(IdentityRuntimeConfig {
            continuity_store: Arc::new(LocalContinuityStore::in_memory()?),
            lease_provider: Arc::new(LocalLeaseProvider::new()),
            runtime_instance_id: "rpc-current-generation-target-test".to_string(),
            has_runtime_store: true,
            durability_policy: DurabilityPolicy::SyncWriteThrough,
            bridge: Some(core_bridge.clone()),
            default_timeout: None,
        }));
        let identity = AgentIdentity::parse(durable_identity)?;
        // The row's ACTUAL bridge session. The old fixture registered a fresh
        // random SessionId here, which only went unnoticed because nothing
        // compared it; a real registered binding names the session its member is
        // actually bound to.
        let expected_session = runtime
            .mob_handle()
            .resolve_bridge_session_id(&crate::member_comms_id::mob_member_id(durable_identity))
            .await
            .ok_or("the stable roster row must have a bridge session")?;
        // Core holds the identity's successor at generation 1, bound to the
        // row's session.
        let core_runtime_id = register_live(
            &identity_runtime,
            &core_bridge.core,
            rpc_durable_spec(durable_identity, "worker"),
            1,
            expected_session.clone(),
        )
        .await?;
        assert_eq!(core_runtime_id.as_str(), successor_alias);
        let params = json!({"identity": durable_identity});
        let target = identity_runtime
            .member_alias_lifecycle_target(durable_identity)
            .await?
            .ok_or("durable identity must resolve to lifecycle authority")?;
        let operation_runtime = Arc::clone(&identity_runtime);
        let handle = runtime.mob_handle();
        let resolved_session = IdentityRuntime::run_member_alias_targets_operation_tracked(
            vec![target],
            move || async move {
                resolve_live_target(&handle, Some(&operation_runtime), true, &params).await
            },
        )
        .await?;
        assert_eq!(resolved_session, Some(expected_session.clone()));

        // A STALE BINDING PROJECTION must not be adopted. Core's history now
        // binds the identity to a session the row is not bound to -
        // the shape a resolver would see if it read a projection left behind by a
        // superseded incarnation - and require the resolver to refuse rather than
        // hand back a session that does not belong to the live member.
        bind_live(
            &core_bridge.core,
            &identity,
            &meerkat_mob::ProfileName::from("worker"),
            1,
            Some(meerkat_core::types::SessionId::new()),
        )?;
        let stale_target = identity_runtime
            .member_alias_lifecycle_target(durable_identity)
            .await?
            .ok_or("durable identity must resolve to lifecycle authority")?;
        let stale_runtime = Arc::clone(&identity_runtime);
        let stale_handle = runtime.mob_handle();
        let stale_params = json!({"identity": durable_identity});
        let stale_result = IdentityRuntime::run_member_alias_targets_operation_tracked(
            vec![stale_target],
            move || async move {
                resolve_live_target(&stale_handle, Some(&stale_runtime), true, &stale_params).await
            },
        )
        .await;
        let stale_error = stale_result
            .expect_err("a binding naming a session the live row is not bound to must be refused");
        assert!(
            stale_error.to_string().contains("registered for"),
            "the refusal must name the disagreeing registered session: {stale_error}"
        );

        // Restore the truthful binding for the remainder of the test.
        bind_live(
            &core_bridge.core,
            &identity,
            &meerkat_mob::ProfileName::from("worker"),
            1,
            Some(expected_session),
        )?;

        runtime.attach_identity_first_context(Arc::new(
            crate::identity_first::IdentityFirstRuntimeContext::new(
                Arc::clone(&identity_runtime),
                Arc::new(EmptyRosterProvider),
                None,
                None,
                None,
            ),
        ));
        let (_, comms_name, _) = runtime.local_member_peer_info(durable_identity).await?;
        assert!(
            comms_name
                .ends_with(crate::member_comms_id::mob_member_id_str(durable_identity).as_ref()),
            "peer info must name the stable roster row: {comms_name}"
        );

        let remote_comms_name = "remote-mob/worker/peer";
        let remote_pubkey = [42_u8; 32];
        let remote_peer_id =
            meerkat_core::comms::PeerId::from_ed25519_pubkey(&remote_pubkey).to_string();
        runtime
            .wire_local(
                durable_identity,
                remote_comms_name,
                &remote_peer_id,
                &format!("inproc://{remote_comms_name}"),
                Some(remote_pubkey),
            )
            .await?;
        // The wire lands on the stable row. The companion half of this - that a
        // STALE generation's row does not receive it - is unrepresentable now
        // that there is one row per identity; the wire cannot be delivered to a
        // predecessor that no longer exists as a row.
        let current = runtime
            .mob_handle()
            .get_member(&crate::member_comms_id::mob_member_id(durable_identity))
            .await?
            .ok_or("the stable roster row must exist")?;
        assert!(
            current
                .wired_to
                .iter()
                .any(|peer| peer.as_str() == remote_comms_name),
            "the stable roster row must receive the wire"
        );
        let rows = runtime.mob_handle().list_members_including_retiring().await;
        let matching = rows
            .iter()
            .filter(|row| {
                crate::member_comms_id::runtime_alias_str(row.agent_identity.as_str())
                    == durable_identity
            })
            .count();
        assert_eq!(
            matching, 1,
            "exactly one roster row may exist for a durable identity: {rows:#?}"
        );

        runtime.shutdown().await;
        Ok(())
    }

    #[tokio::test]
    async fn durable_resolution_rejects_hidden_registered_live_binding()
    -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        let temp_dir = tempfile::tempdir()?;
        let runtime = Box::pin(
            UnifiedRuntime::builder()
                .mob_spec(rpc_test_mob_spec(&temp_dir)?)
                .module_config(MetaConfig {
                    modules: Vec::new(),
                    discovery: DiscoverySpec {
                        namespace: "rpc-hidden-bound-test".to_string(),
                        modules: Vec::new(),
                    },
                    pre_spawn: Vec::new(),
                })
                .timeout(Duration::from_secs(1))
                .build(),
        )
        .await?;
        spawn_identity_projection_fixture(
            &runtime,
            SpawnMemberSpec::from_wire(
                "worker".to_string(),
                "rt:review:singleton:0".to_string(),
                Some("You are a hidden Review Agent.".into()),
                None,
                None,
            )
            .with_labels(BTreeMap::from([
                ("agent_identity".to_string(), "review:singleton".to_string()),
                ("role".to_string(), "delegate".to_string()),
                ("source_mob_id".to_string(), "upstream".to_string()),
            ])),
        )
        .await?;
        let core_bridge = Arc::new(CoreReadsBridge::default());
        let identity_rt = IdentityRuntime::new(IdentityRuntimeConfig {
            continuity_store: Arc::new(LocalContinuityStore::in_memory()?),
            lease_provider: Arc::new(LocalLeaseProvider::new()),
            runtime_instance_id: "rpc-hidden-bound-test".to_string(),
            has_runtime_store: true,
            durability_policy: DurabilityPolicy::SyncWriteThrough,
            bridge: Some(core_bridge.clone()),
            default_timeout: None,
        });
        let identity = AgentIdentity::parse("review:singleton")?;
        register_live(
            &identity_rt,
            &core_bridge.core,
            DurableAgentSpec {
                identity: identity.clone(),
                profile: meerkat_mob::ProfileName::from("worker"),
                addressability: AgentAddressability::Addressable,
                display_name: None,
                labels: BTreeMap::new(),
                context: None,
                additional_instructions: Vec::new(),
                initial_message: None,
                runtime_mode_override: None,
                backend: None,
                binding: None,
                placement: None,
            },
            0,
            meerkat_core::types::SessionId::new(),
        )
        .await?;

        for requested_identity in ["review:singleton", "rt:review:singleton:0"] {
            let err = resolve_rpc_identity_control_target(
                &default_mob(&runtime).await,
                &identity_rt,
                requested_identity,
            )
            .await
            .expect_err("hidden registered live binding must not resolve");
            assert!(
                err.to_string().contains("identity hidden by policy"),
                "unexpected error for {requested_identity}: {err}"
            );
        }

        Ok(())
    }

    #[tokio::test]
    async fn live_only_hidden_alias_reports_policy_error()
    -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        let temp_dir = tempfile::tempdir()?;
        let runtime = Box::pin(
            UnifiedRuntime::builder()
                .mob_spec(rpc_test_mob_spec(&temp_dir)?)
                .module_config(MetaConfig {
                    modules: Vec::new(),
                    discovery: DiscoverySpec {
                        namespace: "rpc-hidden-live-only-test".to_string(),
                        modules: Vec::new(),
                    },
                    pre_spawn: Vec::new(),
                })
                .timeout(Duration::from_secs(1))
                .build(),
        )
        .await?;
        spawn_identity_projection_fixture(
            &runtime,
            SpawnMemberSpec::from_wire(
                "worker".to_string(),
                "rt:review:singleton:0".to_string(),
                Some("You are a hidden Review Agent.".into()),
                None,
                None,
            )
            .with_labels(BTreeMap::from([
                ("agent_identity".to_string(), "review:singleton".to_string()),
                ("role".to_string(), "delegate".to_string()),
                ("source_mob_id".to_string(), "upstream".to_string()),
            ])),
        )
        .await?;
        let identity_rt = IdentityRuntime::new(IdentityRuntimeConfig {
            continuity_store: Arc::new(LocalContinuityStore::in_memory()?),
            lease_provider: Arc::new(LocalLeaseProvider::new()),
            runtime_instance_id: "rpc-hidden-live-only-test".to_string(),
            has_runtime_store: true,
            durability_policy: DurabilityPolicy::SyncWriteThrough,
            bridge: None,
            default_timeout: None,
        });

        for requested_identity in ["review:singleton", "rt:review:singleton:0"] {
            let err = resolve_rpc_identity_control_target(
                &default_mob(&runtime).await,
                &identity_rt,
                requested_identity,
            )
            .await
            .expect_err("hidden live-only alias must not collapse into unknown identity");
            assert!(
                err.to_string().contains("identity hidden by policy"),
                "unexpected error for {requested_identity}: {err}"
            );
        }

        let identity_ctx = IdentityFirstContext {
            runtime: crate::identity_first::PublicIdentityRuntime::new(
                Arc::new(identity_rt),
                runtime.mob_runtime().clone(),
            ),
            roster_provider: Arc::new(EmptyRosterProvider),
            topology_provider: None,
            customizer: None,
            agent_memory_provider: None,
            mob_definition: None,
            transcript_edit_service: None,
            compaction_floors: None,
        };
        for requested_identity in ["review:singleton", "rt:review:singleton:0"] {
            let response: Value = serde_json::from_str(
                &handle_unified_rpc_json(
                    &runtime,
                    &json!({
                        "jsonrpc": "2.0",
                        "id": 1,
                        "method": "meta/status_identity",
                        "params": { "identity": requested_identity },
                    })
                    .to_string(),
                    Duration::from_secs(1),
                    None,
                    Some(&identity_ctx),
                )
                .await,
            )?;
            assert_eq!(
                response["error"]["data"]["kind"],
                json!("identity_hidden_by_policy"),
                "unexpected hidden response for {requested_identity}: {response:#?}"
            );
        }

        Ok(())
    }

    #[tokio::test]
    async fn live_only_resolution_rejects_runtime_member_bound_to_other_durable_identity()
    -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        let temp_dir = tempfile::tempdir()?;
        let runtime = Box::pin(
            UnifiedRuntime::builder()
                .mob_spec(rpc_test_mob_spec(&temp_dir)?)
                .module_config(MetaConfig {
                    modules: Vec::new(),
                    discovery: DiscoverySpec {
                        namespace: "rpc-identity-alias-test".to_string(),
                        modules: Vec::new(),
                    },
                    pre_spawn: Vec::new(),
                })
                .timeout(Duration::from_secs(1))
                .build(),
        )
        .await?;
        let mut labels = BTreeMap::new();
        labels.insert("agent_identity".to_string(), "other:singleton".to_string());
        spawn_identity_projection_fixture(
            &runtime,
            SpawnMemberSpec::from_wire(
                "worker".to_string(),
                "rt:review:singleton:0".to_string(),
                Some("You are a wrong-projected Review Agent.".into()),
                None,
                None,
            )
            .with_labels(labels),
        )
        .await?;

        let core_bridge = Arc::new(CoreReadsBridge::default());
        let identity_rt = IdentityRuntime::new(IdentityRuntimeConfig {
            continuity_store: Arc::new(LocalContinuityStore::in_memory()?),
            lease_provider: Arc::new(LocalLeaseProvider::new()),
            runtime_instance_id: "rpc-identity-alias-test".to_string(),
            has_runtime_store: true,
            durability_policy: DurabilityPolicy::SyncWriteThrough,
            bridge: Some(core_bridge.clone()),
            default_timeout: None,
        });
        let identity = AgentIdentity::parse("review:singleton")?;
        register_live(
            &identity_rt,
            &core_bridge.core,
            DurableAgentSpec {
                identity: identity.clone(),
                profile: meerkat_mob::ProfileName::from("worker"),
                addressability: AgentAddressability::Addressable,
                display_name: None,
                labels: BTreeMap::new(),
                context: None,
                additional_instructions: Vec::new(),
                initial_message: None,
                runtime_mode_override: None,
                backend: None,
                binding: None,
                placement: None,
            },
            0,
            meerkat_core::types::SessionId::new(),
        )
        .await?;

        let err = resolve_rpc_identity_control_target(
            &default_mob(&runtime).await,
            &identity_rt,
            "other:singleton",
        )
        .await
        .expect_err("wrong-projected live alias must not resolve as live-only");
        assert!(
            err.to_string()
                .contains("identity runtime binding belongs to review:singleton"),
            "unexpected error: {err}"
        );

        Ok(())
    }

    /// Regression: a gateway-plane `meta/send_message` addressed to the bare
    /// durable identity (the only id the SDK hands out pre-burst) used to fail
    /// with `mob member not found`, because identity-first roster members were
    /// keyed `rt:{identity}:{generation}`. Roster members are now keyed by the
    /// durable identity itself, so the bare id resolves directly. Bridge
    /// resolution stays in place for callers that hand over a generated alias,
    /// and an exact roster member id match still keeps raw member-id semantics.
    #[tokio::test]
    async fn send_message_resolves_bare_durable_identity_through_identity_bridge()
    -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        let temp_dir = tempfile::tempdir()?;
        let runtime = Box::pin(
            UnifiedRuntime::builder()
                .mob_spec(rpc_test_mob_spec(&temp_dir)?)
                .module_config(MetaConfig {
                    modules: Vec::new(),
                    discovery: DiscoverySpec {
                        namespace: "rpc-send-message-identity-bridge-test".to_string(),
                        modules: Vec::new(),
                    },
                    pre_spawn: Vec::new(),
                })
                .timeout(Duration::from_secs(5))
                .build(),
        )
        .await?;

        // Identity-first roster shape: each durable identity IS the roster
        // identity, seated under its comms-safe encoding. This changed
        // deliberately - it used to seat `rt:{identity}:0` and this comment used
        // to say the bare identity was not a roster id. Meerkat's adoption takes
        // ONE identity for both the roster lookup and the durable intent key, so
        // a per-incarnation roster id could not carry intent across a respawn.
        // `AgentRuntimeId` is now incarnation detail only.
        for durable in ["atlas-base-001", "draco-base-001"] {
            spawn_identity_projection_fixture(
                &runtime,
                SpawnMemberSpec::from_wire(
                    "worker".to_string(),
                    durable.to_string(),
                    Some("You are a swarm base agent.".into()),
                    None,
                    None,
                )
                .with_labels(BTreeMap::from([(
                    "agent_identity".to_string(),
                    durable.to_string(),
                )])),
            )
            .await?;
        }
        // Raw roster member, on an id that is NOT a durable identity.
        //
        // This used to be a PRECEDENCE probe: a raw member seated under the same
        // name as a durable identity, asserting an exact roster-id match wins
        // over identity resolution. That collision is now unrepresentable - the
        // durable identity IS the roster id, so the two would be one row and the
        // second spawn would collide. The precedence rule still exists in the
        // resolver and still applies wherever a raw id and an identity differ;
        // what is gone is the case where they are the same string.
        runtime
            .spawn(SpawnMemberSpec::from_wire(
                "worker".to_string(),
                "raw-worker-001".to_string(),
                Some("You are the raw roster member.".into()),
                None,
                None,
            ))
            .await?;

        let session_service = runtime
            .mob_runtime()
            .session_service()
            .cloned()
            .expect("test mob spec has a session service");
        let bridge: Arc<dyn crate::identity_first::SessionBridge> = Arc::new(
            crate::identity_first::MobSessionBridge::with_session_service(
                runtime.mob_handle(),
                session_service,
            ),
        );
        let identity_rt = IdentityRuntime::new(IdentityRuntimeConfig {
            continuity_store: Arc::new(LocalContinuityStore::in_memory()?),
            lease_provider: Arc::new(LocalLeaseProvider::new()),
            runtime_instance_id: "rpc-send-message-identity-bridge-test".to_string(),
            has_runtime_store: true,
            durability_policy: DurabilityPolicy::SyncWriteThrough,
            bridge: Some(bridge),
            default_timeout: None,
        })
        .with_runtime_services(crate::identity_first::AgentRuntimeServices::new(
            runtime.mob_handle(),
        ));
        // Core holds both identities' members (the rows above), so each
        // registered identity is Active at Core's generation 0.
        for durable in ["atlas-base-001", "draco-base-001"] {
            let identity = AgentIdentity::parse(durable)?;
            identity_rt
                .register(DurableAgentSpec {
                    identity: identity.clone(),
                    profile: meerkat_mob::ProfileName::from("worker"),
                    addressability: AgentAddressability::Addressable,
                    display_name: None,
                    labels: BTreeMap::new(),
                    context: None,
                    additional_instructions: Vec::new(),
                    initial_message: None,
                    runtime_mode_override: None,
                    backend: None,
                    binding: None,
                    placement: None,
                })
                .await
                .expect("the identity registers");
        }
        let identity_ctx = IdentityFirstContext {
            runtime: crate::identity_first::PublicIdentityRuntime::new(
                Arc::new(identity_rt),
                runtime.mob_runtime().clone(),
            ),
            roster_provider: Arc::new(EmptyRosterProvider),
            topology_provider: None,
            customizer: None,
            agent_memory_provider: None,
            mob_definition: None,
            transcript_edit_service: None,
            compaction_floors: None,
        };

        let send = |id: u64, params: Value| {
            let runtime = &runtime;
            let identity_ctx = &identity_ctx;
            async move {
                let raw = handle_unified_rpc_json(
                    runtime,
                    &json!({
                        "jsonrpc": "2.0",
                        "id": id,
                        "method": "meta/send_message",
                        "params": params,
                    })
                    .to_string(),
                    Duration::from_secs(10),
                    None,
                    Some(identity_ctx),
                )
                .await;
                serde_json::from_str::<Value>(&raw)
            }
        };

        // 1. A bare durable identity reaches its roster member and reports the
        //    bridge session that took the delivery.
        let response = send(
            1,
            json!({ "member_id": "atlas-base-001", "message": "status check" }),
        )
        .await?;
        assert!(
            response["error"].is_null(),
            "bare identity send must bridge-resolve: {response:#?}"
        );
        assert_eq!(response["result"]["accepted"], json!(true));
        assert_eq!(response["result"]["member_id"], json!("atlas-base-001"));
        let atlas_session = runtime
            .mob_handle()
            .resolve_bridge_session_id(&crate::member_comms_id::mob_member_id("atlas-base-001"))
            .await
            .expect("atlas member has a bridge session after send")
            .to_string();
        assert_eq!(response["result"]["session_id"], json!(atlas_session));

        // 2. Steer rides the same bridge resolution.
        let response = send(
            2,
            json!({
                "member_id": "atlas-base-001",
                "message": "steer: stand down",
                "handling_mode": "steer",
            }),
        )
        .await?;
        assert!(
            response["error"].is_null(),
            "bare identity steer must bridge-resolve: {response:#?}"
        );
        assert_eq!(response["result"]["accepted"], json!(true));

        // 3. A raw roster member id keeps raw semantics: it takes the delivery
        //    directly, with no identity resolution involved.
        let response = send(
            3,
            json!({ "member_id": "raw-worker-001", "message": "raw roster delivery" }),
        )
        .await?;
        assert!(
            response["error"].is_null(),
            "exact roster member send must keep raw semantics: {response:#?}"
        );
        assert_eq!(response["result"]["accepted"], json!(true));
        let raw_session = runtime
            .mob_handle()
            .resolve_bridge_session_id(&crate::member_comms_id::mob_member_id("raw-worker-001"))
            .await
            .expect("raw roster member has a bridge session after send")
            .to_string();
        assert_eq!(response["result"]["session_id"], json!(raw_session));
        // And it is not the durable identity's session: a raw member id must not
        // be resolved through the identity plane.
        let draco_session = runtime
            .mob_handle()
            .resolve_bridge_session_id(&crate::member_comms_id::mob_member_id("draco-base-001"))
            .await
            .map(|session| session.to_string());
        assert_ne!(
            Some(raw_session),
            draco_session,
            "a raw roster member must not share a durable identity's bridge session"
        );

        // 4. Unknown ids keep raw member-not-found semantics.
        let response = send(
            4,
            json!({ "member_id": "phantom-base-999", "message": "nobody home" }),
        )
        .await?;
        assert_eq!(response["error"]["code"], json!(-32000), "{response:#?}");
        let message = response["error"]["message"]
            .as_str()
            .expect("error message");
        assert!(
            message.starts_with("send_message failed:"),
            "unexpected error message: {message}"
        );

        Ok(())
    }

    /// #469: `meta/send_message` used to reserve "meta-send-..." ids that
    /// no delivery path could thread, so every reservation stayed pending
    /// until the 256 cap evicted settled sends with a false
    /// `interaction_failed { reason: "queue_overflow" }`. The id is now a UUID
    /// carried as typed lineage on both delivery targets (identity bridge and
    /// raw roster member), and each run's terminal closes its reservation.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn send_message_reservations_close_on_their_run_past_the_pending_cap()
    -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        let definition = MobDefinition::from_toml(
            r#"
[mob]
id = "send-message-reservation-settlement-test"

[profiles.worker]
model = "gpt-5.5"
runtime_mode = "turn_driven"
external_addressable = true

[profiles.worker.tools]
comms = true

[profiles.autonomous]
model = "gpt-5.5"
runtime_mode = "autonomous_host"
external_addressable = true

[profiles.autonomous.tools]
comms = true
"#,
        )?;
        let identity = AgentIdentity::parse("identity:settler")?;
        let roster = Arc::new(crate::identity_first::MutableRosterProvider::new(vec![
            DurableAgentSpec {
                identity: identity.clone(),
                profile: meerkat_mob::ProfileName::from("worker"),
                addressability: AgentAddressability::Addressable,
                display_name: None,
                labels: BTreeMap::new(),
                context: None,
                additional_instructions: Vec::new(),
                initial_message: None,
                runtime_mode_override: Some(meerkat_mob::MobRuntimeMode::TurnDriven),
                backend: None,
                binding: None,
                placement: None,
            },
        ]));
        let scratch = tempfile::tempdir()?;
        let runtime = UnifiedRuntime::builder()
            .definition(definition)
            .continuity_store(Arc::new(LocalContinuityStore::in_memory()?))
            .lease_provider(Arc::new(LocalLeaseProvider::new()))
            .roster_provider(roster)
            .scratch_dir(scratch.path())
            .ephemeral_runtime_store(true)
            .identity_runtime_instance_id("send-message-reservation-settlement-test")
            .default_llm_client(Arc::new(TestClient::for_provider(
                meerkat_core::Provider::OpenAI,
            )))
            .build()
            .await?;
        runtime
            .spawn(SpawnMemberSpec::from_wire(
                "worker".to_string(),
                "raw-settler".to_string(),
                Some("You are a raw roster worker.".into()),
                None,
                None,
            ))
            .await?;
        // #479: an autonomous host must carry the send_message interaction id
        // on the run lineage it starts, the same as a turn-driven member.
        runtime
            .spawn(SpawnMemberSpec::from_wire(
                "autonomous".to_string(),
                "raw-autonomous-settler".to_string(),
                Some("You are an autonomous raw roster worker.".into()),
                None,
                None,
            ))
            .await?;

        let sends = crate::unified_runtime::console_events::PENDING_INTERACTION_CAP + 4;
        for member_id in [identity.as_str(), "raw-settler", "raw-autonomous-settler"] {
            for index in 0..sends {
                let raw = handle_unified_rpc_json(
                    &runtime,
                    &json!({
                        "jsonrpc": "2.0",
                        "id": index,
                        "method": "meta/send_message",
                        "params": {
                            "member_id": member_id,
                            "message": format!("probe {index}"),
                        },
                    })
                    .to_string(),
                    Duration::from_secs(10),
                    None,
                    None,
                )
                .await;
                let response: Value = serde_json::from_str(&raw)?;
                assert!(
                    response["error"].is_null(),
                    "send {index} to {member_id} must be accepted: {response:#?}"
                );

                let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
                loop {
                    runtime.drain_mob_agent_events().await?;
                    if runtime
                        .console_events()
                        .pending_interaction_ids(member_id)
                        .await
                        .is_empty()
                    {
                        break;
                    }
                    assert!(
                        tokio::time::Instant::now() < deadline,
                        "reservation for send {index} to {member_id} never closed: {:?}",
                        runtime
                            .console_events()
                            .pending_interaction_ids(member_id)
                            .await
                    );
                    tokio::time::sleep(Duration::from_millis(5)).await;
                }
            }

            let replay = runtime
                .console_events()
                .replay_all(None)
                .await
                .map_err(|err| format!("console replay unavailable: {err:?}"))?;
            let member_events = replay
                .iter()
                .filter(|event| event.identity == member_id)
                .collect::<Vec<_>>();
            let reserved = member_events
                .iter()
                .filter(|event| {
                    event.event_type == "user_input"
                        && event.data["origin"] == json!("meta/send_message")
                })
                .filter_map(|event| event.interaction_id.clone())
                .collect::<Vec<_>>();
            assert!(!reserved.is_empty(), "{member_id} sends must be recorded");
            for interaction_id in &reserved {
                assert!(
                    uuid::Uuid::parse_str(interaction_id).is_ok(),
                    "send_message reservation ids are UUIDs: {interaction_id}"
                );
                assert!(
                    member_events.iter().any(|event| {
                        event.event_type == "interaction_complete"
                            && event.interaction_id.as_deref() == Some(interaction_id)
                    }),
                    "{member_id} reservation {interaction_id} must settle from its own run"
                );
            }
            assert!(
                !member_events
                    .iter()
                    .any(|event| event.data.get("reason") == Some(&json!("queue_overflow"))),
                "{member_id}: no settled send may be evicted as queue overflow"
            );
        }

        runtime.shutdown().await;
        Ok(())
    }

    /// Regression for the SDK `handle.send()` door (`meta/send_message`):
    /// identity-first members use a stable roster id, so the old roster-first
    /// resolver took the raw MobMember arm and skipped `prepare_member_delivery`.
    /// A turn-surface ledger row is written synchronously by Meta preparation
    /// and means the memory was OFFERED; typed transcript materialization is the
    /// later DELIVERED fact owned by Meerkat activation.
    ///
    /// This 0.8.32 companion test is intentionally turn-driven. The paired
    /// Meerkat 0.8.33 regression covers the same typed carrier at an
    /// AutonomousHost wait-and-hold activation boundary.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn send_message_identity_roster_row_prepares_memory_exactly_once()
    -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        #[derive(Default)]
        struct CapturingMemoryProvider {
            recalls: std::sync::Mutex<Vec<AgentMemoryRecallRequest>>,
            injections: std::sync::Mutex<Vec<crate::memory::InjectionLogEntry>>,
        }

        #[async_trait]
        impl AgentMemoryProvider for CapturingMemoryProvider {
            async fn recall(
                &self,
                request: AgentMemoryRecallRequest,
            ) -> Result<
                Vec<crate::identity_first::AgentMemoryRecord>,
                crate::identity_first::AgentMemoryError,
            > {
                self.recalls
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .push(request);
                Ok(vec![crate::identity_first::AgentMemoryRecord {
                    memory_id: "mem-sdk-routing".to_string(),
                    title: "Archive code".to_string(),
                    body: "The archive code is ORCHID-7734.".to_string(),
                    tags: vec!["archive".to_string()],
                    created_at_ms: 1,
                    updated_at_ms: 1,
                }])
            }

            async fn mark_usage(
                &self,
                _ids: &[String],
                _event: crate::memory::UsageEvent,
            ) -> Result<(), crate::identity_first::AgentMemoryError> {
                Ok(())
            }

            async fn log_injections(
                &self,
                _realm: &str,
                entries: &[crate::memory::InjectionLogEntry],
            ) -> Result<(), crate::identity_first::AgentMemoryError> {
                self.injections
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .extend_from_slice(entries);
                Ok(())
            }
        }

        let definition = MobDefinition::from_toml(
            r#"
[mob]
id = "send-message-memory-preparation-test"

[profiles.worker]
model = "gpt-5.5"
runtime_mode = "turn_driven"
external_addressable = true

[profiles.worker.tools]
comms = true
"#,
        )?;
        let identity = AgentIdentity::parse("identity:archivist")?;
        let roster = Arc::new(crate::identity_first::MutableRosterProvider::new(vec![
            DurableAgentSpec {
                identity: identity.clone(),
                profile: meerkat_mob::ProfileName::from("worker"),
                addressability: AgentAddressability::Addressable,
                display_name: None,
                labels: BTreeMap::new(),
                context: None,
                additional_instructions: Vec::new(),
                initial_message: None,
                runtime_mode_override: Some(meerkat_mob::MobRuntimeMode::TurnDriven),
                backend: None,
                binding: None,
                placement: None,
            },
        ]));
        let memory = Arc::new(CapturingMemoryProvider::default());
        let scratch = tempfile::tempdir()?;
        let runtime = UnifiedRuntime::builder()
            .definition(definition)
            .continuity_store(Arc::new(LocalContinuityStore::in_memory()?))
            .lease_provider(Arc::new(LocalLeaseProvider::new()))
            .roster_provider(roster)
            .scratch_dir(scratch.path())
            .ephemeral_runtime_store(true)
            .identity_runtime_instance_id("send-message-memory-preparation-test")
            .agent_memory(
                memory.clone(),
                crate::identity_first::AgentMemoryConfig {
                    selection: AgentMemorySelection::Always,
                    max_entries: 1,
                    ..crate::identity_first::AgentMemoryConfig::default()
                },
            )
            .default_llm_client(Arc::new(TestClient::for_provider(
                meerkat_core::Provider::OpenAI,
            )))
            .build()
            .await?;

        let stable_roster_id =
            crate::member_comms_id::roster_member_id_for_identity(identity.as_str());
        assert!(
            runtime
                .mob_handle()
                .get_member(&stable_roster_id)
                .await?
                .is_some(),
            "fixture must exercise the exact roster-row branch"
        );

        let raw = handle_unified_rpc_json(
            &runtime,
            &json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "meta/send_message",
                "params": {
                    "member_id": identity.as_str(),
                    "message": "What is the archive code?"
                },
            })
            .to_string(),
            Duration::from_secs(10),
            None,
            None,
        )
        .await;
        let response: Value = serde_json::from_str(&raw)?;
        assert!(
            response["error"].is_null(),
            "SDK-style identity send must be accepted: {response:#?}"
        );
        assert_eq!(response["result"]["accepted"], json!(true));
        let response_session = response["result"]["session_id"]
            .as_str()
            .expect("identity delivery reports its bridge session");

        {
            let recalls = memory
                .recalls
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let turn_recalls = recalls
                .iter()
                .filter(|request| {
                    request.query_text.as_deref() == Some("What is the archive code?")
                })
                .count();
            assert_eq!(
                turn_recalls, 1,
                "the SDK door must invoke per-turn preparation exactly once"
            );
        }

        {
            let injections = memory
                .injections
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let turn_injections = injections
                .iter()
                .filter(|entry| entry.surface == crate::memory::InjectionSurface::Turn)
                .collect::<Vec<_>>();
            assert_eq!(
                turn_injections.len(),
                1,
                "one prepared record must produce one turn-surface offer"
            );
            assert_eq!(turn_injections[0].record_id, "mem-sdk-routing");
            assert_eq!(turn_injections[0].identity, identity.as_str());
            assert_eq!(
                turn_injections[0].session_key.as_deref(),
                Some(response_session)
            );
            assert!(turn_injections[0].at_ms > 0);
        }

        runtime.shutdown().await;
        Ok(())
    }

    /// Regression: the member-state wire vocabulary is lowercase
    /// (`"active"`/`"retiring"`, matching the published SDK constants) on
    /// BOTH member-state surfaces — the roster member rows and the
    /// identity-first status RPC. The identity surface used to Debug-format
    /// the lifecycle state (`"Active"`), so consumers comparing across the
    /// two surfaces broke on casing.
    #[tokio::test]
    async fn member_state_wire_vocabulary_is_lowercase_on_both_surfaces()
    -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        let temp_dir = tempfile::tempdir()?;
        let runtime = Box::pin(
            UnifiedRuntime::builder()
                .mob_spec(rpc_test_mob_spec(&temp_dir)?)
                .module_config(MetaConfig {
                    modules: Vec::new(),
                    discovery: DiscoverySpec {
                        namespace: "rpc-state-vocabulary-test".to_string(),
                        modules: Vec::new(),
                    },
                    pre_spawn: Vec::new(),
                })
                .timeout(Duration::from_secs(5))
                .build(),
        )
        .await?;
        runtime
            .spawn(SpawnMemberSpec::from_wire(
                "worker".to_string(),
                "worker-one".to_string(),
                None,
                None,
                None,
            ))
            .await?;

        // Surface 1: roster member rows.
        let raw = handle_unified_rpc_json(
            &runtime,
            &json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "meta/get_member",
                "params": { "member_id": "worker-one" },
            })
            .to_string(),
            Duration::from_secs(5),
            None,
            None,
        )
        .await;
        let response: Value = serde_json::from_str(&raw)?;
        assert_eq!(
            response["result"]["state"],
            json!("active"),
            "member rows must speak the lowercase SDK vocabulary: {response:#?}"
        );

        // Surface 2: identity-first status RPC.
        let core_bridge = Arc::new(CoreReadsBridge::default());
        let identity_rt = IdentityRuntime::new(IdentityRuntimeConfig {
            continuity_store: Arc::new(LocalContinuityStore::in_memory()?),
            lease_provider: Arc::new(LocalLeaseProvider::new()),
            runtime_instance_id: "rpc-state-vocabulary-test".to_string(),
            has_runtime_store: true,
            durability_policy: DurabilityPolicy::SyncWriteThrough,
            bridge: Some(core_bridge.clone()),
            default_timeout: None,
        });
        let identity = AgentIdentity::parse("review:singleton")?;
        register_live(
            &identity_rt,
            &core_bridge.core,
            DurableAgentSpec {
                identity: identity.clone(),
                profile: meerkat_mob::ProfileName::from("worker"),
                addressability: AgentAddressability::Addressable,
                display_name: None,
                labels: BTreeMap::new(),
                context: None,
                additional_instructions: Vec::new(),
                initial_message: None,
                runtime_mode_override: None,
                backend: None,
                binding: None,
                placement: None,
            },
            0,
            meerkat_core::types::SessionId::new(),
        )
        .await?;
        let identity_ctx = IdentityFirstContext {
            runtime: crate::identity_first::PublicIdentityRuntime::new(
                Arc::new(identity_rt),
                runtime.mob_runtime().clone(),
            ),
            roster_provider: Arc::new(EmptyRosterProvider),
            topology_provider: None,
            customizer: None,
            agent_memory_provider: None,
            mob_definition: None,
            transcript_edit_service: None,
            compaction_floors: None,
        };
        let raw = handle_unified_rpc_json(
            &runtime,
            &json!({
                "jsonrpc": "2.0",
                "id": 2,
                "method": "meta/status_identity",
                "params": { "identity": "review:singleton" },
            })
            .to_string(),
            Duration::from_secs(5),
            None,
            Some(&identity_ctx),
        )
        .await;
        let response: Value = serde_json::from_str(&raw)?;
        assert_eq!(
            response["result"]["state"],
            json!("active"),
            "identity status must speak the same lowercase vocabulary: {response:#?}"
        );

        Ok(())
    }

    /// `meta/send_message` takes the identity door for a registered durable
    /// identity even while the raw reconcile baseline declares a member under
    /// the same name and that member is transiently absent (a reconcile
    /// retired it before its replacement spawn landed). Registration, not the
    /// baseline, chooses the door: the baseline decides only members without
    /// a registered identity. On an identity-first runtime the baseline is
    /// empty by construction (`UnifiedRuntime::reconcile` refuses there), and
    /// since the stable-identity lowering a durable identity and a same-named
    /// raw member are one roster row. The identity is `InternalOnly`, so the
    /// identity door's own addressability refusal is the witness; the raw
    /// member door, which skips that guard, would answer member-not-found.
    #[tokio::test]
    async fn send_message_takes_the_identity_door_for_a_registered_identity_named_in_the_baseline()
    -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        let temp_dir = tempfile::tempdir()?;
        let runtime = Box::pin(
            UnifiedRuntime::builder()
                .mob_spec(rpc_test_mob_spec(&temp_dir)?)
                .module_config(MetaConfig {
                    modules: Vec::new(),
                    discovery: DiscoverySpec {
                        namespace: "rpc-send-message-baseline-pin-test".to_string(),
                        modules: Vec::new(),
                    },
                    pre_spawn: Vec::new(),
                })
                .timeout(Duration::from_secs(5))
                .build(),
        )
        .await?;

        // Identity-first member backing the durable identity, plus a raw
        // roster member with the colliding bare id.
        spawn_identity_projection_fixture(
            &runtime,
            SpawnMemberSpec::from_wire(
                "worker".to_string(),
                "rt:draco-base-001:0".to_string(),
                None,
                None,
                None,
            ),
        )
        .await?;
        runtime
            .spawn(
                SpawnMemberSpec::from_wire(
                    "worker".to_string(),
                    "draco-base-001".to_string(),
                    None,
                    None,
                    None,
                )
                // This regression needs roster membership, not an autonomous
                // kickoff. Keep the fixture quiescent so its deliberate retire
                // is the sole teardown owner and the test exercises baseline
                // dispatch precedence rather than kickoff/retire interleaving.
                .with_runtime_mode(meerkat_mob::MobRuntimeMode::TurnDriven),
            )
            .await?;

        let core_bridge = Arc::new(CoreReadsBridge::default());
        let identity_rt = IdentityRuntime::new(IdentityRuntimeConfig {
            continuity_store: Arc::new(LocalContinuityStore::in_memory()?),
            lease_provider: Arc::new(LocalLeaseProvider::new()),
            runtime_instance_id: "rpc-send-message-baseline-pin-test".to_string(),
            has_runtime_store: true,
            durability_policy: DurabilityPolicy::SyncWriteThrough,
            bridge: Some(core_bridge.clone()),
            default_timeout: None,
        });
        let identity = AgentIdentity::parse("draco-base-001")?;
        register_live(
            &identity_rt,
            &core_bridge.core,
            DurableAgentSpec {
                identity: identity.clone(),
                profile: meerkat_mob::ProfileName::from("worker"),
                addressability: AgentAddressability::InternalOnly,
                display_name: None,
                labels: BTreeMap::new(),
                context: None,
                additional_instructions: Vec::new(),
                initial_message: None,
                runtime_mode_override: None,
                backend: None,
                binding: None,
                placement: None,
            },
            0,
            meerkat_core::types::SessionId::new(),
        )
        .await?;
        let identity_ctx = IdentityFirstContext {
            runtime: crate::identity_first::PublicIdentityRuntime::new(
                Arc::new(identity_rt),
                runtime.mob_runtime().clone(),
            ),
            roster_provider: Arc::new(EmptyRosterProvider),
            topology_provider: None,
            customizer: None,
            agent_memory_provider: None,
            mob_definition: None,
            transcript_edit_service: None,
            compaction_floors: None,
        };

        // The raw roster member is part of the declared baseline ...
        runtime
            .mob_runtime()
            .set_baseline_member_specs(vec![SpawnMemberSpec::new(
                meerkat_mob::ProfileName::from("worker"),
                meerkat_mob::AgentIdentity::from("draco-base-001"),
            )])
            .await;
        // ... and is transiently absent (reconcile retired it; the
        // replacement spawn has not landed yet).
        runtime
            .mob_handle()
            .retire(meerkat_mob::AgentIdentity::from("draco-base-001"))
            .await?;

        let raw = handle_unified_rpc_json(
            &runtime,
            &json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "meta/send_message",
                "params": { "member_id": "draco-base-001", "message": "mid-reconcile send" },
            })
            .to_string(),
            Duration::from_secs(10),
            None,
            Some(&identity_ctx),
        )
        .await;
        let response: Value = serde_json::from_str(&raw)?;
        assert!(
            response["result"].is_null(),
            "nothing may be accepted: {response:#?}"
        );
        assert_eq!(response["error"]["code"], json!(-32000), "{response:#?}");
        assert_eq!(
            response["error"]["message"],
            json!(format!(
                "send_message failed: {}",
                crate::identity_first::IdentityRuntimeError::NotAddressable(
                    crate::identity_first::NotAddressable {
                        identity,
                        addressability: AgentAddressability::InternalOnly,
                    }
                )
            )),
            "a registered identity named in the baseline takes the identity door, which \
             refuses the external send; the raw member door would skip that guard: \
             {response:#?}"
        );

        Ok(())
    }

    /// An explicitly supplied identity context is authoritative even when it
    /// is not attached to the unified runtime. Generated aliases must still
    /// be generation-pinned before cross-mob or helper-fork lower-plane work.
    #[tokio::test]
    async fn separate_identity_context_pins_generated_alias_for_cross_mob_and_fork()
    -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        let temp_dir = tempfile::tempdir()?;
        let runtime = Arc::new(
            Box::pin(
                UnifiedRuntime::builder()
                    .mob_spec(rpc_test_mob_spec(&temp_dir)?)
                    .module_config(MetaConfig {
                        modules: Vec::new(),
                        discovery: DiscoverySpec {
                            namespace: "rpc-separate-identity-context-test".to_string(),
                            modules: Vec::new(),
                        },
                        pre_spawn: Vec::new(),
                    })
                    .timeout(Duration::from_secs(5))
                    .build(),
            )
            .await?,
        );
        let stale_alias = "rt:review:separate:0";
        let current_alias = "rt:review:separate:1";
        spawn_identity_projection_fixture(
            &runtime,
            SpawnMemberSpec::from_wire(
                "worker".to_string(),
                stale_alias.to_string(),
                None,
                None,
                None,
            )
            .with_labels(BTreeMap::from([(
                "agent_identity".to_string(),
                "review:separate".to_string(),
            )])),
        )
        .await?;

        let core_bridge = Arc::new(CoreReadsBridge::default());
        let identity_rt = Arc::new(IdentityRuntime::new(IdentityRuntimeConfig {
            continuity_store: Arc::new(LocalContinuityStore::in_memory()?),
            lease_provider: Arc::new(LocalLeaseProvider::new()),
            runtime_instance_id: "rpc-separate-identity-context-test".to_string(),
            has_runtime_store: true,
            durability_policy: DurabilityPolicy::SyncWriteThrough,
            bridge: Some(core_bridge.clone()),
            default_timeout: None,
        }));
        let identity = AgentIdentity::parse("review:separate")?;
        let core_runtime_id = register_live(
            &identity_rt,
            &core_bridge.core,
            rpc_durable_spec(identity.as_str(), "worker"),
            1,
            meerkat_core::types::SessionId::new(),
        )
        .await?;
        assert_eq!(core_runtime_id.as_str(), current_alias);
        let identity_ctx = IdentityFirstContext {
            runtime: crate::identity_first::PublicIdentityRuntime::new(
                identity_rt,
                runtime.mob_runtime().clone(),
            ),
            roster_provider: Arc::new(EmptyRosterProvider),
            topology_provider: None,
            customizer: None,
            agent_memory_provider: None,
            mob_definition: None,
            transcript_edit_service: None,
            compaction_floors: None,
        };
        assert!(
            runtime.identity_runtime().is_none(),
            "the regression requires a context supplied only at dispatch"
        );

        for (method, params) in [
            (
                "meta/cross_mob/wire",
                json!({
                    "local_member_id": stale_alias,
                    "remote_member_id": "remote-worker",
                    "remote_mob_id": "remote-mob",
                }),
            ),
            (
                "meta/fork_helper",
                json!({
                    "source_member_id": stale_alias,
                    "agent_identity": "fork-probe",
                    "task": "prove stale source rejection",
                    "result_label": "stale-source-probe",
                    "max_text_bytes": 4096,
                }),
            ),
        ] {
            let response: Value = serde_json::from_str(
                &super::handle_unified_rpc_json_arc(
                    &runtime,
                    &json!({
                        "jsonrpc": "2.0",
                        "id": method,
                        "method": method,
                        "params": params,
                    })
                    .to_string(),
                    Duration::from_secs(5),
                    None,
                    Some(&identity_ctx),
                )
                .await,
            )?;
            assert_eq!(response["error"]["code"], json!(-32000), "{response:#?}");
            assert!(
                response["error"]["message"]
                    .as_str()
                    .is_some_and(|message| message.contains("stale runtime alias")),
                "{method} must reject through identity authority before raw fallthrough: {response:#?}"
            );
        }

        assert!(
            runtime
                .mob_handle()
                .list_members_including_retiring()
                .await
                .iter()
                .any(|member| {
                    crate::member_comms_id::runtime_alias_str(member.agent_identity.as_str())
                        == stale_alias
                }),
            "the raw stale member remains present, proving rejection was not member-not-found"
        );
        let _ = runtime.mob_handle().stop().await;
        Ok(())
    }

    #[tokio::test]
    async fn embedded_rpc_uses_runtime_owned_identity_context_when_argument_is_absent()
    -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        let temp_dir = tempfile::tempdir()?;
        let mut runtime = Box::pin(
            UnifiedRuntime::builder()
                .mob_spec(rpc_test_mob_spec(&temp_dir)?)
                .module_config(MetaConfig {
                    modules: Vec::new(),
                    discovery: DiscoverySpec {
                        namespace: "rpc-owned-identity-context-test".to_string(),
                        modules: Vec::new(),
                    },
                    pre_spawn: Vec::new(),
                })
                .timeout(Duration::from_secs(5))
                .build(),
        )
        .await?;
        let stale_alias = "rt:review:owned-context:0";
        let current_alias = "rt:review:owned-context:1";
        spawn_identity_projection_fixture(
            &runtime,
            SpawnMemberSpec::from_wire(
                "worker".to_string(),
                stale_alias.to_string(),
                None,
                None,
                None,
            )
            .with_labels(BTreeMap::from([(
                "agent_identity".to_string(),
                "review:owned-context".to_string(),
            )])),
        )
        .await?;

        let core_bridge = Arc::new(CoreReadsBridge::default());
        let identity_runtime = Arc::new(IdentityRuntime::new(IdentityRuntimeConfig {
            continuity_store: Arc::new(LocalContinuityStore::in_memory()?),
            lease_provider: Arc::new(LocalLeaseProvider::new()),
            runtime_instance_id: "rpc-owned-identity-context-test".to_string(),
            has_runtime_store: true,
            durability_policy: DurabilityPolicy::SyncWriteThrough,
            bridge: Some(core_bridge.clone()),
            default_timeout: None,
        }));
        let identity = AgentIdentity::parse("review:owned-context")?;
        let core_runtime_id = register_live(
            &identity_runtime,
            &core_bridge.core,
            rpc_durable_spec(identity.as_str(), "worker"),
            1,
            meerkat_core::types::SessionId::new(),
        )
        .await?;
        assert_eq!(core_runtime_id.as_str(), current_alias);
        runtime.attach_identity_first_context(Arc::new(
            crate::identity_first::IdentityFirstRuntimeContext::new(
                identity_runtime,
                Arc::new(EmptyRosterProvider),
                None,
                None,
                None,
            ),
        ));
        let runtime = Arc::new(runtime);

        let list: Value = serde_json::from_str(
            &super::handle_unified_rpc_json_arc(
                &runtime,
                &json!({
                    "jsonrpc": "2.0",
                    "id": 1,
                    "method": "meta/list_members",
                    "params": {},
                })
                .to_string(),
                Duration::from_secs(5),
                None,
                None,
            )
            .await,
        )?;
        assert_eq!(list["result"], json!([]), "{list:#?}");

        let get: Value = serde_json::from_str(
            &super::handle_unified_rpc_json_arc(
                &runtime,
                &json!({
                    "jsonrpc": "2.0",
                    "id": 2,
                    "method": "meta/get_member",
                    "params": {"member_id": stale_alias},
                })
                .to_string(),
                Duration::from_secs(5),
                None,
                None,
            )
            .await,
        )?;
        assert_eq!(
            get["error"]["data"]["kind"],
            json!("stale_identity_runtime_binding"),
            "{get:#?}"
        );

        // #366: resolved tools decode a supplied runtime alias to its durable
        // member, so the stale-alias refusal must still come first here too.
        let resolved_tools: Value = serde_json::from_str(
            &super::handle_unified_rpc_json_arc(
                &runtime,
                &json!({
                    "jsonrpc": "2.0",
                    "id": 3,
                    "method": "meta/identity/resolved_tools",
                    "params": {"identity": stale_alias},
                })
                .to_string(),
                Duration::from_secs(5),
                None,
                None,
            )
            .await,
        )?;
        assert_eq!(
            resolved_tools["error"]["data"]["kind"],
            json!("stale_identity_runtime_binding"),
            "{resolved_tools:#?}"
        );

        // The member-declaration read maps a current runtime alias to the
        // durable row, so it refuses a stale one first, as `meta/get_member`
        // does.
        let declaration: Value = serde_json::from_str(
            &super::handle_unified_rpc_json_arc(
                &runtime,
                &json!({
                    "jsonrpc": "2.0",
                    "id": 4,
                    "method": crate::rpc::mob_methods::MEMBER_TOOL_DECLARATION,
                    "params": {
                        "mob_id": runtime.mob_handle().mob_id().to_string(),
                        "agent_identity": stale_alias,
                    },
                })
                .to_string(),
                Duration::from_secs(5),
                None,
                None,
            )
            .await,
        )?;
        assert_eq!(
            declaration["error"]["data"]["kind"],
            json!("stale_identity_runtime_binding"),
            "{declaration:#?}"
        );

        runtime.shutdown().await;
        Ok(())
    }

    /// The stdio `meta/member_status` decodes a supplied id the way
    /// `meta/get_member` and the console's `meta/member_status` do: the
    /// current runtime alias reads the member its durable identity names.
    /// Before, it read a member that does not exist and answered a snapshot
    /// with no session.
    #[tokio::test]
    async fn stdio_member_status_reads_every_spelling_of_one_member()
    -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        const DURABLE: &str = "review:status-alias";
        let temp_dir = tempfile::tempdir()?;
        let runtime = Box::pin(
            UnifiedRuntime::builder()
                .mob_spec(rpc_test_mob_spec(&temp_dir)?)
                .module_config(MetaConfig {
                    modules: Vec::new(),
                    discovery: DiscoverySpec {
                        namespace: "rpc-member-status-alias-test".to_string(),
                        modules: Vec::new(),
                    },
                    pre_spawn: Vec::new(),
                })
                .timeout(Duration::from_secs(5))
                .build(),
        )
        .await?;
        spawn_identity_projection_fixture(
            &runtime,
            SpawnMemberSpec::from_wire("worker".to_string(), DURABLE.to_string(), None, None, None),
        )
        .await?;
        let runtime = Arc::new(runtime);
        let session_of =
            async |member_id: &str| -> Result<Value, Box<dyn std::error::Error + Send + Sync>> {
                let response: Value = serde_json::from_str(
                    &super::handle_unified_rpc_json_arc(
                        &runtime,
                        &json!({
                            "jsonrpc": "2.0",
                            "id": 1,
                            "method": "meta/member_status",
                            "params": {"member_id": member_id},
                        })
                        .to_string(),
                        Duration::from_secs(5),
                        None,
                        None,
                    )
                    .await,
                )?;
                Ok(response["result"]["current_session_id"].clone())
            };

        let durable = session_of(DURABLE).await?;
        assert!(
            durable.is_string(),
            "the durable identity reads its member: {durable}"
        );
        let alias = format!("rt:{DURABLE}:0");
        assert_eq!(
            session_of(&alias).await?,
            durable,
            "{alias} must read the member {DURABLE} names"
        );

        runtime.shutdown().await;
        Ok(())
    }

    /// `meta/fork_helper` with the CURRENT runtime alias as its source forks
    /// the member the identity authority owns. The lifecycle target accepts
    /// the alias; the fork then has to name the durable roster row, not the
    /// alias's own encoding, which no row has ("mob member not found").
    #[tokio::test]
    async fn fork_helper_forks_the_source_its_current_runtime_alias_names()
    -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        const DURABLE: &str = "review:fork-current";
        let current_alias = "rt:review:fork-current:1";
        let temp_dir = tempfile::tempdir()?;
        let runtime = Arc::new(
            Box::pin(
                UnifiedRuntime::builder()
                    .mob_spec(rpc_test_mob_spec(&temp_dir)?)
                    .module_config(MetaConfig {
                        modules: Vec::new(),
                        discovery: DiscoverySpec {
                            namespace: "rpc-fork-current-alias-test".to_string(),
                            modules: Vec::new(),
                        },
                        pre_spawn: Vec::new(),
                    })
                    .timeout(Duration::from_secs(5))
                    .build(),
            )
            .await?,
        );
        spawn_identity_projection_fixture(
            &runtime,
            SpawnMemberSpec::from_wire("worker".to_string(), DURABLE.to_string(), None, None, None),
        )
        .await?;
        let core_bridge = Arc::new(CoreReadsBridge::default());
        let identity_rt = Arc::new(IdentityRuntime::new(IdentityRuntimeConfig {
            continuity_store: Arc::new(LocalContinuityStore::in_memory()?),
            lease_provider: Arc::new(LocalLeaseProvider::new()),
            runtime_instance_id: "rpc-fork-current-alias-test".to_string(),
            has_runtime_store: true,
            durability_policy: DurabilityPolicy::SyncWriteThrough,
            bridge: Some(core_bridge.clone()),
            default_timeout: None,
        }));
        let identity = AgentIdentity::parse(DURABLE)?;
        register_live(
            &identity_rt,
            &core_bridge.core,
            rpc_durable_spec(identity.as_str(), "worker"),
            1,
            meerkat_core::types::SessionId::new(),
        )
        .await?;
        let identity_ctx = IdentityFirstContext {
            runtime: crate::identity_first::PublicIdentityRuntime::new(
                identity_rt,
                runtime.mob_runtime().clone(),
            ),
            roster_provider: Arc::new(EmptyRosterProvider),
            topology_provider: None,
            customizer: None,
            agent_memory_provider: None,
            mob_definition: None,
            transcript_edit_service: None,
            compaction_floors: None,
        };

        let response: Value = serde_json::from_str(
            &super::handle_unified_rpc_json_arc(
                &runtime,
                &json!({
                    "jsonrpc": "2.0",
                    "id": 1,
                    "method": "meta/fork_helper",
                    "params": {
                        "source_member_id": current_alias,
                        "agent_identity": "fork-current-probe",
                        "task": "answer briefly",
                        "result_label": "fork-current-probe",
                        "max_text_bytes": 4096,
                    },
                })
                .to_string(),
                Duration::from_secs(5),
                None,
                Some(&identity_ctx),
            )
            .await,
        )?;
        assert!(
            !response.to_string().contains("mob member not found"),
            "a current runtime alias must fork its durable source member: {response:#?}"
        );

        runtime.shutdown().await;
        Ok(())
    }

    /// The member-declaration family follows the alias rule. The read takes a
    /// runtime alias to the durable row, like `meta/member_status`. The two
    /// writes have no identity authority to pin a generation, so they refuse
    /// a generated alias instead of collapsing it onto the durable row (or
    /// missing, as they did: the read answered "no durable identity intent"
    /// and apply reported a commit for an absent member).
    #[tokio::test]
    async fn member_declarations_read_a_runtime_alias_and_refuse_it_for_writes()
    -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        const DURABLE: &str = "review:declarations";
        let alias = "rt:review:declarations:0";
        let temp_dir = tempfile::tempdir()?;
        let runtime = Box::pin(
            UnifiedRuntime::builder()
                .mob_spec(rpc_test_store_backed_mob_spec(&temp_dir)?)
                .module_config(MetaConfig {
                    modules: Vec::new(),
                    discovery: DiscoverySpec {
                        namespace: "rpc-declaration-alias-test".to_string(),
                        modules: Vec::new(),
                    },
                    pre_spawn: Vec::new(),
                })
                .timeout(Duration::from_secs(5))
                .build(),
        )
        .await?;
        let mut spec = SpawnMemberSpec::from_wire(
            "worker".to_string(),
            DURABLE.to_string(),
            Some("Declaration alias fixture.".into()),
            None,
            None,
        );
        spec.runtime_mode = Some(meerkat_mob::MobRuntimeMode::TurnDriven);
        spawn_identity_projection_fixture(&runtime, spec).await?;
        let runtime = Arc::new(runtime);
        let handle = runtime.mob_handle();
        let mob_id = handle.mob_id().to_string();
        let session_id = handle
            .resolve_bridge_session_id(&crate::member_comms_id::mob_member_id(DURABLE))
            .await
            .ok_or("the spawned member must have a bridge session")?;
        let call = async |method: &str,
                          params: Value|
               -> Result<Value, Box<dyn std::error::Error + Send + Sync>> {
            Ok(serde_json::from_str(
                &super::handle_unified_rpc_json_arc(
                    &runtime,
                    &json!({
                        "jsonrpc": "2.0",
                        "id": method,
                        "method": method,
                        "params": params,
                    })
                    .to_string(),
                    Duration::from_secs(5),
                    None,
                    None,
                )
                .await,
            )?)
        };
        let adoption = |agent_identity: &str, request_id: &str| {
            json!({
                "mob_id": mob_id,
                "agent_identity": agent_identity,
                "request_id": request_id,
                "precondition": "expected_absent",
                "declaration_scope": "rpc-declaration-alias-test",
                "declaration_revision": 1,
                "session": {
                    "session_id": session_id.to_string(),
                    "lineage_id": format!("session:{session_id}"),
                    "lineage_generation": 0,
                    "authority_policy": "require_existing"
                },
                "member": {
                    "profile_name": "worker",
                    "runtime_mode": "turn_driven",
                    "execution": { "execution": "controlling_session" }
                },
                "owned_wiring": [],
                "convergence": { "kind": "drain", "max_wait_ms": 5000 }
            })
        };
        let refused = |response: &Value| {
            response["error"]["code"] == json!(-32602)
                && response["error"]["message"]
                    .as_str()
                    .is_some_and(|message| {
                        message.contains("generated member alias requires identity authority")
                    })
        };

        // Each of the three outcomes is recorded first and asserted together,
        // so one run shows all three: the adoption and the apply through the
        // alias, and the read through the alias against the durable read.
        let refused_adoption = call(
            crate::rpc::mob_methods::ADOPT_MEMBER_IDENTITY_DECLARATION,
            adoption(alias, "adopt-alias-1"),
        )
        .await?;
        let adopted = call(
            crate::rpc::mob_methods::ADOPT_MEMBER_IDENTITY_DECLARATION,
            adoption(DURABLE, "adopt-durable-1"),
        )
        .await?;
        assert_eq!(adopted["error"], Value::Null, "{adopted:#?}");

        let direct = call(
            crate::rpc::mob_methods::MEMBER_TOOL_DECLARATION,
            json!({ "mob_id": mob_id, "agent_identity": DURABLE }),
        )
        .await?;
        assert_eq!(
            direct["result"]["desired_intent_revision"],
            json!(1),
            "{direct:#?}"
        );
        let aliased = call(
            crate::rpc::mob_methods::MEMBER_TOOL_DECLARATION,
            json!({ "mob_id": mob_id, "agent_identity": alias }),
        )
        .await?;
        let refused_apply = call(
            crate::rpc::mob_methods::APPLY_MEMBER_TOOL_DECLARATION,
            json!({
                "mob_id": mob_id,
                "agent_identity": alias,
                "request_id": "apply-alias-1",
                "expected_intent_revision": 1,
                "declaration": direct["result"]["declaration"].clone(),
                "convergence": { "kind": "drain", "max_wait_ms": 5000 }
            }),
        )
        .await?;
        let read_matches = (
            &aliased["result"]["desired_intent_revision"],
            &aliased["result"]["declaration"],
        ) == (
            &direct["result"]["desired_intent_revision"],
            &direct["result"]["declaration"],
        );
        assert_eq!(
            (
                refused(&refused_adoption),
                read_matches,
                refused(&refused_apply)
            ),
            (true, true, true),
            "(adoption refused, alias read matches, apply refused) through {alias}:\n  \
             adoption: {refused_adoption:#?}\n  read: {aliased:#?}\n  apply: {refused_apply:#?}"
        );

        runtime.shutdown().await;
        Ok(())
    }

    async fn alias_rule_test_runtime(
        temp_dir: &tempfile::TempDir,
        namespace: &str,
    ) -> Result<UnifiedRuntime, Box<dyn std::error::Error + Send + Sync>> {
        Ok(Box::pin(
            UnifiedRuntime::builder()
                .mob_spec(rpc_test_mob_spec(temp_dir)?)
                .module_config(MetaConfig {
                    modules: Vec::new(),
                    discovery: DiscoverySpec {
                        namespace: namespace.to_string(),
                        modules: Vec::new(),
                    },
                    pre_spawn: Vec::new(),
                })
                .timeout(Duration::from_secs(5))
                .build(),
        )
        .await?)
    }

    /// `UnifiedRuntime::start_member_turn` follows the alias rule for a direct
    /// action without an identity gate: an encoded roster id is decoded, not
    /// encoded twice, and a generated runtime alias is refused instead of
    /// being collapsed onto the durable row.
    #[tokio::test]
    async fn start_member_turn_decodes_roster_ids_and_refuses_generated_aliases()
    -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        const DURABLE: &str = "review:turn-alias";
        let temp_dir = tempfile::tempdir()?;
        let runtime = alias_rule_test_runtime(&temp_dir, "rpc-start-turn-alias-test").await?;
        // Turn-driven: an autonomous host member takes no completion-bearing
        // turn whatever its id is spelled.
        spawn_identity_projection_fixture(
            &runtime,
            SpawnMemberSpec::from_wire(
                "worker".to_string(),
                DURABLE.to_string(),
                None,
                Some(meerkat_mob::MobRuntimeMode::TurnDriven),
                None,
            ),
        )
        .await?;
        let start = async |member: &str| {
            runtime
                .start_member_turn(
                    member,
                    meerkat_core::types::ContentInput::from("hello"),
                    meerkat_core::types::HandlingMode::Queue,
                    meerkat_mob::MemberTurnOptions::default(),
                    None,
                )
                .await
                .map(|admission| admission.session_id)
                .map_err(|error| error.to_string())
        };

        let durable = start(DURABLE).await;
        assert!(
            durable.is_ok(),
            "the durable identity starts a turn: {durable:?}"
        );
        let encoded = crate::member_comms_id::mob_member_id_str(DURABLE).into_owned();
        let encoded_turn = start(&encoded).await;
        let alias_turn = start(&format!("rt:{DURABLE}:0")).await;
        assert_eq!(
            (encoded_turn, alias_turn),
            (
                durable,
                Err(crate::mob_handle_runtime::MobRuntimeError::InvalidInput(
                    "generated member alias requires identity authority"
                )
                .to_string())
            ),
            "(encoded roster id, generated alias)"
        );

        runtime.shutdown().await;
        Ok(())
    }

    /// `UnifiedRuntime::reconcile` decodes an encoded roster id instead of
    /// seating a twice-encoded phantom member, and refuses a generated runtime
    /// alias, which only the identity authority can own, as spawn does.
    #[tokio::test]
    async fn reconcile_decodes_roster_ids_and_refuses_generated_aliases()
    -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        const DURABLE: &str = "review:reconcile-alias";
        let temp_dir = tempfile::tempdir()?;
        let runtime = alias_rule_test_runtime(&temp_dir, "rpc-reconcile-alias-test").await?;
        let worker = |identity: &str| {
            SpawnMemberSpec::from_wire("worker".to_string(), identity.to_string(), None, None, None)
        };

        let refused = runtime
            .reconcile(vec![worker(&format!("rt:{DURABLE}:0"))])
            .await
            .map(|_| ())
            .map_err(|error| error.to_string());
        let encoded = crate::member_comms_id::mob_member_id_str(DURABLE).into_owned();
        let seated = runtime
            .reconcile(vec![worker(&encoded)])
            .await
            .map(|_| ())
            .map_err(|error| error.to_string());
        let rows = runtime
            .mob_handle()
            .list_members_including_retiring()
            .await
            .into_iter()
            .map(|row| row.agent_identity.to_string())
            .collect::<Vec<_>>();
        assert_eq!(
            (
                refused
                    .as_ref()
                    .is_err_and(|error| error
                        .contains("generated member alias requires identity authority")),
                seated,
                rows
            ),
            (true, Ok(()), vec![encoded.clone()]),
            "(generated alias refused, encoded id reconciled, roster rows); refusal: {refused:?}"
        );

        runtime.shutdown().await;
        Ok(())
    }

    /// A reconcile the stopped mob refuses leaves the baseline of the last
    /// reconcile the mob took: the refused list is not recorded. After a
    /// resume the same list is taken and becomes the baseline.
    #[tokio::test]
    async fn reconcile_refused_by_a_stopped_mob_keeps_the_last_baseline()
    -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        let temp_dir = tempfile::tempdir()?;
        let runtime =
            alias_rule_test_runtime(&temp_dir, "rpc-reconcile-stopped-baseline-test").await?;
        let worker = |identity: &str| {
            SpawnMemberSpec::from_wire("worker".to_string(), identity.to_string(), None, None, None)
        };
        let baseline = |specs: Vec<SpawnMemberSpec>| {
            specs
                .into_iter()
                .map(|spec| spec.identity.to_string())
                .collect::<Vec<_>>()
        };

        let taken = runtime
            .reconcile(vec![worker("baseline-kept")])
            .await
            .map(|_| ())
            .map_err(|error| error.to_string());
        runtime.mob_handle().stop().await?;
        let refused = runtime
            .reconcile(vec![worker("baseline-refused")])
            .await
            .map(|_| ())
            .map_err(|error| error.to_string());
        let recorded = baseline(runtime.mob_runtime().baseline_member_specs().await);
        assert_eq!(
            (
                taken,
                refused
                    .as_ref()
                    .is_err_and(|error| error.contains("Stopped -> Running")),
                recorded
            ),
            (Ok(()), true, vec!["baseline-kept".to_string()]),
            "(running reconcile, stopped reconcile refused, baseline); refusal: {refused:?}"
        );

        // What a host does instead: resume, and the refused list is taken
        // and becomes the baseline.
        runtime.mob_handle().resume().await?;
        let resumed = runtime
            .reconcile(vec![worker("baseline-refused")])
            .await
            .map(|_| ())
            .map_err(|error| error.to_string());
        let recorded = baseline(runtime.mob_runtime().baseline_member_specs().await);
        assert_eq!(
            (resumed, recorded),
            (Ok(()), vec!["baseline-refused".to_string()]),
            "(reconcile after the resume, baseline)"
        );

        runtime.shutdown().await;
        Ok(())
    }

    /// `UnifiedRuntime::fork_member_with_identity_runtime` follows the alias
    /// rule for its source: a CURRENT runtime alias the identity authority owns
    /// forks the durable roster row it names, and without an identity runtime
    /// a generated source alias is refused instead of being encoded as a row
    /// nobody has.
    #[tokio::test]
    async fn fork_member_resolves_a_current_source_alias_and_refuses_an_unowned_one()
    -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        const DURABLE: &str = "review:fork-api";
        let current_alias = "rt:review:fork-api:1";
        let temp_dir = tempfile::tempdir()?;
        let runtime = alias_rule_test_runtime(&temp_dir, "rpc-fork-api-alias-test").await?;
        // Turn-driven, so the source session is idle: a fork refuses a source
        // whose session is running.
        spawn_identity_projection_fixture(
            &runtime,
            SpawnMemberSpec::from_wire(
                "worker".to_string(),
                DURABLE.to_string(),
                None,
                Some(meerkat_mob::MobRuntimeMode::TurnDriven),
                None,
            ),
        )
        .await?;
        let core_bridge = Arc::new(CoreReadsBridge::default());
        let identity_rt = Arc::new(IdentityRuntime::new(IdentityRuntimeConfig {
            continuity_store: Arc::new(LocalContinuityStore::in_memory()?),
            lease_provider: Arc::new(LocalLeaseProvider::new()),
            runtime_instance_id: "rpc-fork-api-alias-test".to_string(),
            has_runtime_store: true,
            durability_policy: DurabilityPolicy::SyncWriteThrough,
            bridge: Some(core_bridge.clone()),
            default_timeout: None,
        }));
        let identity = AgentIdentity::parse(DURABLE)?;
        register_live(
            &identity_rt,
            &core_bridge.core,
            rpc_durable_spec(identity.as_str(), "worker"),
            1,
            meerkat_core::types::SessionId::new(),
        )
        .await?;
        let child = |identity: &str| {
            SpawnMemberSpec::from_wire("worker".to_string(), identity.to_string(), None, None, None)
        };

        let owned = runtime
            .fork_member_with_identity_runtime(
                Some(&identity_rt),
                current_alias,
                child("fork-api-child"),
                None,
            )
            .await
            .map(|_| ())
            .map_err(|error| error.to_string());
        let unowned = runtime
            .fork_member_with_identity_runtime(
                None,
                "rt:review:fork-api-unowned:0",
                child("fork-api-orphan"),
                None,
            )
            .await
            .map(|_| ())
            .map_err(|error| error.to_string());
        // The test session service is ephemeral, so a fork that reached its
        // source member stops at the session service's durable transcript
        // fork authority. That refusal is the evidence the source resolved:
        // without the alias rule the fork stopped earlier, at "source member
        // has no session" for the row keyed by the alias's own encoding.
        assert_eq!(
            (
                owned
                    .as_ref()
                    .is_err_and(|error| error.contains("durable transcript fork authority")),
                unowned
                    .as_ref()
                    .is_err_and(|error| error.contains("requires identity authority")),
            ),
            (true, true),
            "(fork through the current alias reached its source, unowned alias refused): \
             owned {owned:?}, unowned {unowned:?}"
        );

        runtime.shutdown().await;
        Ok(())
    }

    /// The same-process topology primitives follow the member-id alias rule.
    /// Identity-first topology names each end by its durable identity; the
    /// primitives pin the identity's current runtime alias under its
    /// lifecycle lock and act on the durable roster row that alias names.
    /// Before, they handed the runtime alias itself to the mob, which no row
    /// has, so wiring an identity-first pair failed with MemberNotFound.
    #[tokio::test]
    async fn same_process_topology_reaches_identity_first_members_by_their_durable_rows()
    -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        async fn identity_first_runtime(
            temp_dir: &tempfile::TempDir,
            namespace: &str,
            durable: &str,
        ) -> Result<UnifiedRuntime, Box<dyn std::error::Error + Send + Sync>> {
            let mut runtime = alias_rule_test_runtime(temp_dir, namespace).await?;
            spawn_identity_projection_fixture(
                &runtime,
                SpawnMemberSpec::from_wire(
                    "worker".to_string(),
                    durable.to_string(),
                    None,
                    Some(meerkat_mob::MobRuntimeMode::TurnDriven),
                    None,
                )
                .with_labels(BTreeMap::from([(
                    "agent_identity".to_string(),
                    durable.to_string(),
                )])),
            )
            .await?;
            let identity_rt = Arc::new(IdentityRuntime::new(IdentityRuntimeConfig {
                continuity_store: Arc::new(LocalContinuityStore::in_memory()?),
                lease_provider: Arc::new(LocalLeaseProvider::new()),
                runtime_instance_id: namespace.to_string(),
                has_runtime_store: true,
                durability_policy: DurabilityPolicy::SyncWriteThrough,
                bridge: Some(Arc::new(crate::identity_first::MobSessionBridge::new(
                    runtime.mob_handle(),
                ))),
                default_timeout: None,
            }));
            let identity = AgentIdentity::parse(durable)?;
            // Declared as Core holds its member (turn-driven), so the
            // registration's declaration keeps the member as it is: a
            // declared runtime mode that differs restamps the member, whose
            // successor's comms runtime the wiring could reach before it is up.
            let mut spec = rpc_durable_spec(identity.as_str(), "worker");
            spec.runtime_mode_override = Some(meerkat_mob::MobRuntimeMode::TurnDriven);
            identity_rt
                .register(spec)
                .await
                .expect("the identity registers");
            runtime.attach_identity_first_context(Arc::new(
                crate::identity_first::IdentityFirstRuntimeContext::new(
                    identity_rt,
                    Arc::new(EmptyRosterProvider),
                    None,
                    None,
                    None,
                ),
            ));
            Ok(runtime)
        }

        let left_dir = tempfile::tempdir()?;
        let right_dir = tempfile::tempdir()?;
        let left = identity_first_runtime(&left_dir, "rpc-topology-left", "review:left").await?;
        let right =
            identity_first_runtime(&right_dir, "rpc-topology-right", "review:right").await?;

        let wired = left
            .wire_bilateral_same_process(&right, "review:left", "review:right")
            .await
            .map_err(|error| error.to_string());
        let after_wire = left
            .bilateral_same_process_state(&right, "review:left", "review:right")
            .await
            .map_err(|error| error.to_string());
        let unwired = left
            .unwire_bilateral_same_process(&right, "review:left", "review:right")
            .await
            .map_err(|error| error.to_string());
        let after_unwire = left
            .bilateral_same_process_state(&right, "review:left", "review:right")
            .await
            .map_err(|error| error.to_string());
        assert_eq!(
            (wired, after_wire, unwired, after_unwire),
            (Ok(()), Ok((true, true)), Ok(()), Ok((false, false))),
            "(wire, state after wire, unwire, state after unwire)"
        );

        left.shutdown().await;
        right.shutdown().await;
        Ok(())
    }

    /// Capturing durable ownership is a one-way authority decision for a
    /// request. If the identity disappears before the later status probe,
    /// the live projection must not resurrect it through compatibility mode.
    #[tokio::test]
    async fn durable_ownership_observed_before_unknown_identity_never_live_fallbacks()
    -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        let temp_dir = tempfile::tempdir()?;
        let runtime = Box::pin(
            UnifiedRuntime::builder()
                .mob_spec(rpc_test_mob_spec(&temp_dir)?)
                .module_config(MetaConfig {
                    modules: Vec::new(),
                    discovery: DiscoverySpec {
                        namespace: "rpc-durable-delete-race-test".to_string(),
                        modules: Vec::new(),
                    },
                    pre_spawn: Vec::new(),
                })
                .timeout(Duration::from_secs(1))
                .build(),
        )
        .await?;
        let durable_identity = "review:delete-race";
        let runtime_alias = "rt:review:delete-race:0";
        spawn_identity_projection_fixture(
            &runtime,
            SpawnMemberSpec::from_wire(
                "worker".to_string(),
                runtime_alias.to_string(),
                None,
                None,
                None,
            )
            .with_labels(BTreeMap::from([(
                "agent_identity".to_string(),
                durable_identity.to_string(),
            )])),
        )
        .await?;

        let core_bridge = Arc::new(CoreReadsBridge::default());
        let identity_rt = IdentityRuntime::new(IdentityRuntimeConfig {
            continuity_store: Arc::new(LocalContinuityStore::in_memory()?),
            lease_provider: Arc::new(LocalLeaseProvider::new()),
            runtime_instance_id: "rpc-durable-delete-race-test".to_string(),
            has_runtime_store: true,
            durability_policy: DurabilityPolicy::SyncWriteThrough,
            bridge: Some(core_bridge.clone()),
            default_timeout: None,
        });
        let identity = AgentIdentity::parse(durable_identity)?;
        register_live(
            &identity_rt,
            &core_bridge.core,
            rpc_durable_spec(durable_identity, "worker"),
            0,
            meerkat_core::types::SessionId::new(),
        )
        .await?;

        let target = resolve_rpc_identity_control_target(
            &default_mob(&runtime).await,
            &identity_rt,
            durable_identity,
        )
        .await?;
        assert!(
            target.was_registered,
            "resolution must capture durable ownership"
        );
        assert!(target.live.is_some(), "the race requires a live projection");

        identity_rt
            .remove_unrecorded_for_test(&identity)
            .await
            .expect("simulate a concurrent durable delete after resolution");
        // The status read of a name this runtime does not register answers
        // from Core's entry of it: while Core still holds the name declared,
        // the read is retryable until a roster pass registers it again.
        assert!(matches!(
            identity_rt.status(&identity).await,
            Err(crate::identity_first::IdentityRuntimeError::IdentityHistoryUnavailable { .. })
        ));
        // The durable delete removed the name in Core too: the read answers
        // it unknown.
        core_bridge.hold_removed(&identity);
        assert!(matches!(
            identity_rt.status(&identity).await,
            Err(crate::identity_first::IdentityRuntimeError::UnknownIdentity(_))
        ));
        assert!(
            !super::rpc_live_only_fallback_allowed(&target, durable_identity),
            "a later UnknownIdentity must preserve the observed durable delete"
        );

        let mut live_only = target.clone();
        live_only.was_registered = false;
        assert!(
            !super::rpc_live_only_fallback_allowed(&live_only, durable_identity),
            "a resolved generated alias must remain identity-owned even when registration vanished"
        );
        assert!(
            !super::rpc_live_only_fallback_allowed(&live_only, runtime_alias),
            "generated aliases never enter raw/live-only fallback"
        );
        live_only
            .live
            .as_mut()
            .expect("live projection")
            .runtime_member_id = "legacy-review-member".to_string();
        assert!(
            super::rpc_live_only_fallback_allowed(&live_only, durable_identity),
            "genuine bare live-only identities retain compatibility fallback"
        );

        let _ = runtime.mob_handle().stop().await;
        Ok(())
    }

    /// `meta/member_health` answers from identity-plane reads and
    /// `meta/reload_member` reloads NON-destructively: same session id, same
    /// generation, never the destructive reset `respawn_member` performs.
    #[tokio::test]
    async fn reload_member_and_member_health_rpcs_use_identity_authority()
    -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        let temp_dir = tempfile::tempdir()?;
        let runtime = Box::pin(
            UnifiedRuntime::builder()
                .mob_spec(rpc_test_mob_spec(&temp_dir)?)
                .module_config(MetaConfig {
                    modules: Vec::new(),
                    discovery: DiscoverySpec {
                        namespace: "rpc-reload-member-test".to_string(),
                        modules: Vec::new(),
                    },
                    pre_spawn: Vec::new(),
                })
                .timeout(Duration::from_secs(5))
                .build(),
        )
        .await?;
        let runtime_alias = "rt:review:reload:3";
        let continuity_store = Arc::new(LocalContinuityStore::in_memory()?);
        // Core reloads the member's registration in place (`discarded`): the
        // member keeps its session and its generation.
        let core_bridge = Arc::new(CoreReadsBridge::with_registration_reload(
            crate::identity_first::MemberReloadDisposition::Discarded,
        ));
        let identity_rt = Arc::new(IdentityRuntime::new(IdentityRuntimeConfig {
            continuity_store,
            lease_provider: Arc::new(LocalLeaseProvider::new()),
            runtime_instance_id: "rpc-reload-member-test".to_string(),
            has_runtime_store: true,
            durability_policy: DurabilityPolicy::SyncWriteThrough,
            bridge: Some(core_bridge.clone()),
            default_timeout: None,
        }));
        let identity = AgentIdentity::parse("review:reload")?;
        let session_id = meerkat_core::types::SessionId::new();
        register_live(
            &identity_rt,
            &core_bridge.core,
            DurableAgentSpec {
                identity: identity.clone(),
                profile: meerkat_mob::ProfileName::from("worker"),
                addressability: AgentAddressability::Addressable,
                display_name: None,
                labels: BTreeMap::new(),
                context: None,
                additional_instructions: Vec::new(),
                initial_message: None,
                runtime_mode_override: None,
                backend: None,
                binding: None,
                placement: None,
            },
            3,
            session_id.clone(),
        )
        .await?;
        let identity_ctx = IdentityFirstContext {
            runtime: crate::identity_first::PublicIdentityRuntime::new(
                Arc::clone(&identity_rt),
                runtime.mob_runtime().clone(),
            ),
            roster_provider: Arc::new(EmptyRosterProvider),
            topology_provider: None,
            customizer: None,
            agent_memory_provider: None,
            mob_definition: None,
            transcript_edit_service: None,
            compaction_floors: None,
        };
        let call = |id: u64, method: &'static str, params: Value| {
            let runtime = &runtime;
            let identity_ctx = &identity_ctx;
            async move {
                let raw = handle_unified_rpc_json(
                    runtime,
                    &json!({
                        "jsonrpc": "2.0",
                        "id": id,
                        "method": method,
                        "params": params,
                    })
                    .to_string(),
                    Duration::from_secs(5),
                    None,
                    Some(identity_ctx),
                )
                .await;
                serde_json::from_str::<Value>(&raw)
            }
        };

        let health = call(
            1,
            "meta/member_health",
            json!({ "member_id": runtime_alias }),
        )
        .await?;
        assert!(
            health["error"].is_null(),
            "member_health failed: {health:#?}"
        );
        assert_eq!(health["result"]["identity"], json!("review:reload"));
        assert_eq!(health["result"]["state"], json!("active"));
        assert_eq!(health["result"]["generation"], json!(3));
        assert_eq!(health["result"]["materialization_in_flight"], json!(false));
        assert!(
            health["result"]["actor_loop"]["state"].is_string(),
            "the probe verdict must be present: {health:#?}"
        );
        assert!(
            health["result"].get("durability").is_none(),
            "durability is absent until meerkat exposes it: {health:#?}"
        );

        let reload = call(
            2,
            "meta/reload_member",
            json!({ "member_id": runtime_alias }),
        )
        .await?;
        assert!(
            reload["error"].is_null(),
            "reload_member failed: {reload:#?}"
        );
        assert_eq!(reload["result"]["identity_first"], json!(true));
        assert_eq!(reload["result"]["reloaded"], json!(true));
        assert_eq!(reload["result"]["disposition"], json!("discarded"));
        assert_eq!(
            reload["result"]["session_id"],
            json!(session_id.to_string()),
            "a reload binds the SAME durable session"
        );
        assert_eq!(
            reload["result"]["generation"],
            json!(3),
            "a reload never advances the continuity generation (respawn_member does)"
        );
        let status = identity_rt.status(&identity).await?;
        assert_eq!(status.state, IdentityLifecycleState::Active);
        assert_eq!(status.session_id, Some(session_id));
        assert_eq!(status.generation, Some(meerkat_mob::Generation::new(3)));

        // A stale generated alias is rejected, exactly like the other member
        // verbs.
        let stale = call(
            3,
            "meta/reload_member",
            json!({ "member_id": "rt:review:reload:9" }),
        )
        .await?;
        assert_eq!(
            stale["error"]["data"]["kind"],
            json!("stale_identity_runtime_binding"),
            "{stale:#?}"
        );

        let _ = runtime.mob_handle().stop().await;
        Ok(())
    }

    /// A current identity-owned runtime alias must resolve through the durable
    /// identity authority, whose retire releases the member. A raw mob
    /// retirement would end the member behind the identity's back.
    #[tokio::test]
    async fn retire_member_current_runtime_alias_uses_identity_authority()
    -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        let temp_dir = tempfile::tempdir()?;
        let runtime = Box::pin(
            UnifiedRuntime::builder()
                .mob_spec(rpc_test_mob_spec(&temp_dir)?)
                .module_config(MetaConfig {
                    modules: Vec::new(),
                    discovery: DiscoverySpec {
                        namespace: "rpc-owned-retire-test".to_string(),
                        modules: Vec::new(),
                    },
                    pre_spawn: Vec::new(),
                })
                .timeout(Duration::from_secs(5))
                .build(),
        )
        .await?;
        let runtime_alias = "rt:review:owned:0";
        spawn_identity_projection_fixture(
            &runtime,
            SpawnMemberSpec::from_wire(
                "worker".to_string(),
                runtime_alias.to_string(),
                None,
                None,
                None,
            ),
        )
        .await?;

        let continuity_store = Arc::new(LocalContinuityStore::in_memory()?);
        let core_bridge = Arc::new(CoreReadsBridge::default());
        let identity_rt = Arc::new(IdentityRuntime::new(IdentityRuntimeConfig {
            continuity_store,
            lease_provider: Arc::new(LocalLeaseProvider::new()),
            runtime_instance_id: "rpc-owned-retire-test".to_string(),
            has_runtime_store: true,
            durability_policy: DurabilityPolicy::SyncWriteThrough,
            bridge: Some(core_bridge.clone()),
            default_timeout: None,
        }));
        let identity = AgentIdentity::parse("review:owned")?;
        register_live(
            &identity_rt,
            &core_bridge.core,
            DurableAgentSpec {
                identity: identity.clone(),
                profile: meerkat_mob::ProfileName::from("worker"),
                addressability: AgentAddressability::Addressable,
                display_name: None,
                labels: BTreeMap::new(),
                context: None,
                additional_instructions: Vec::new(),
                initial_message: None,
                runtime_mode_override: None,
                backend: None,
                binding: None,
                placement: None,
            },
            0,
            meerkat_core::types::SessionId::new(),
        )
        .await?;
        let identity_ctx = IdentityFirstContext {
            runtime: crate::identity_first::PublicIdentityRuntime::new(
                Arc::clone(&identity_rt),
                runtime.mob_runtime().clone(),
            ),
            roster_provider: Arc::new(EmptyRosterProvider),
            topology_provider: None,
            customizer: None,
            agent_memory_provider: None,
            mob_definition: None,
            transcript_edit_service: None,
            compaction_floors: None,
        };

        let raw = handle_unified_rpc_json(
            &runtime,
            &json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "meta/retire_member",
                "params": { "member_id": runtime_alias },
            })
            .to_string(),
            Duration::from_secs(5),
            None,
            Some(&identity_ctx),
        )
        .await;
        let response: Value = serde_json::from_str(&raw)?;
        assert!(
            response["error"].is_null(),
            "identity-owned retire_member failed: {response:#?}"
        );
        assert_eq!(response["result"]["identity_first"], json!(true));
        assert_eq!(
            identity_rt.status(&identity).await?.state,
            IdentityLifecycleState::Active,
            "the durable authority released the identity's member, which stays a member of \
             Core's mob"
        );
        assert!(
            runtime
                .mob_handle()
                .list_members_including_retiring()
                .await
                .iter()
                .any(|entry| {
                    crate::member_comms_id::runtime_alias_str(entry.agent_identity.as_str())
                        == runtime_alias
                }),
            "the test bridge releases only in its own Core history, so the row proves the raw \
             Mob retire was not invoked"
        );

        Ok(())
    }

    /// `meta/retire_member` by a name this runtime has not registered, which
    /// Core holds for an identity, answers the identity door's typed refusal,
    /// and the mob's raw plane retires nothing, though a raw member holds the
    /// name there: a removed name answers `-32001`, an unreadable name
    /// `-32014` (`identity_name_unreadable`), and an entry a host declared,
    /// before this process's roster pass registered it, `-32052`
    /// (`identity_history_unavailable`, retryable). An identity created at
    /// runtime is registered from its row and goes through its door, which
    /// serves the retire as any identity's: Core releases its member.
    ///
    /// RED: read `identity_for_member_mutation`'s refusal as "no identity"
    /// in the RPC member verbs: the raw plane retires the member under the
    /// name, and the verb answers it accepted.
    #[tokio::test]
    async fn retire_member_of_a_name_no_roster_pass_registers_is_refused_typed()
    -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        let temp_dir = tempfile::tempdir()?;
        let runtime = Box::pin(
            UnifiedRuntime::builder()
                .mob_spec(rpc_test_mob_spec(&temp_dir)?)
                .module_config(MetaConfig {
                    modules: Vec::new(),
                    discovery: DiscoverySpec {
                        namespace: "rpc-unregistered-retire-test".to_string(),
                        modules: Vec::new(),
                    },
                    pre_spawn: Vec::new(),
                })
                .timeout(Duration::from_secs(5))
                .build(),
        )
        .await?;
        let names = [
            "door-created",
            "door-removed",
            "door-unreadable",
            "door-declared",
        ];
        // A raw member holds each name in the mob: what a raw retire ends.
        for name in names {
            runtime
                .spawn(SpawnMemberSpec::from_wire(
                    "worker".to_string(),
                    name.to_string(),
                    None,
                    None,
                    None,
                ))
                .await?;
        }

        let core_bridge = Arc::new(CoreReadsBridge::default());
        let created = AgentIdentity::parse("door-created")?;
        let declared = AgentIdentity::parse("door-declared")?;
        // Core holds a member of the created entry and of the declared one.
        for identity in [&created, &declared] {
            bind_live(
                &core_bridge.core,
                identity,
                &meerkat_mob::ProfileName::from("worker"),
                1,
                Some(meerkat_core::types::SessionId::new()),
            )
            .map_err(|err| format!("Core's member of {identity}: {err:?}"))?;
        }
        core_bridge.hold_created(&created, "worker");
        core_bridge.hold_declared(&declared);
        core_bridge.hold_removed(&AgentIdentity::parse("door-removed")?);
        core_bridge.hold_unreadable(&AgentIdentity::parse("door-unreadable")?);
        // This process has run no roster pass: it registered nothing.
        let identity_rt = Arc::new(IdentityRuntime::new(IdentityRuntimeConfig {
            continuity_store: Arc::new(LocalContinuityStore::in_memory()?),
            lease_provider: Arc::new(LocalLeaseProvider::new()),
            runtime_instance_id: "rpc-unregistered-retire-test".to_string(),
            has_runtime_store: true,
            durability_policy: DurabilityPolicy::SyncWriteThrough,
            bridge: Some(core_bridge.clone()),
            default_timeout: None,
        }));
        let identity_ctx = IdentityFirstContext {
            runtime: crate::identity_first::PublicIdentityRuntime::new(
                Arc::clone(&identity_rt),
                runtime.mob_runtime().clone(),
            ),
            roster_provider: Arc::new(EmptyRosterProvider),
            topology_provider: None,
            customizer: None,
            agent_memory_provider: None,
            mob_definition: None,
            transcript_edit_service: None,
            compaction_floors: None,
        };

        // The door of the identity created at runtime registers it from its
        // row and serves the retire as any identity's: Core releases its
        // member, and the raw plane retires nothing.
        let raw = handle_unified_rpc_json(
            &runtime,
            &json!({
                "jsonrpc": "2.0",
                "id": 100,
                "method": "meta/retire_member",
                "params": { "member_id": "door-created" },
            })
            .to_string(),
            Duration::from_secs(5),
            None,
            Some(&identity_ctx),
        )
        .await;
        let response: Value = serde_json::from_str(&raw)?;
        assert!(
            response["error"].is_null(),
            "door-created: the identity's door serves the retire: {response:#?}"
        );
        assert_eq!(
            core_bridge.releases(),
            vec![created.clone()],
            "door-created: Core released the identity's member"
        );

        for (id, (name, code, data)) in [
            ("door-removed", -32001, Value::Null),
            (
                "door-unreadable",
                crate::rpc::STORAGE_RESOLUTION_CODE,
                json!({
                    "kind": "identity_name_unreadable",
                    "identity": "door-unreadable",
                    "remedy": "repair_or_upgrade",
                    "retryable": false,
                }),
            ),
            (
                "door-declared",
                crate::rpc::IDENTITY_HISTORY_UNAVAILABLE_CODE,
                json!({
                    "kind": "identity_history_unavailable",
                    "identity": "door-declared",
                    "retryable": true,
                }),
            ),
        ]
        .into_iter()
        .enumerate()
        {
            let raw = handle_unified_rpc_json(
                &runtime,
                &json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "method": "meta/retire_member",
                    "params": { "member_id": name },
                })
                .to_string(),
                Duration::from_secs(5),
                None,
                Some(&identity_ctx),
            )
            .await;
            let response: Value = serde_json::from_str(&raw)?;
            assert!(
                response["result"].is_null(),
                "{name}: meta/retire_member is refused: {response:#?}"
            );
            assert_eq!(
                (
                    response["error"]["code"].clone(),
                    response["error"]["data"].clone()
                ),
                (json!(code), data),
                "{name}: the identity door's typed refusal: {response:#?}"
            );
        }

        let members = runtime.mob_handle().list_members().await;
        for name in names {
            assert!(
                members
                    .iter()
                    .any(|entry| entry.agent_identity.as_str() == name),
                "{name}: the raw plane retired nothing: {members:?}"
            );
        }
        let _ = runtime.mob_handle().stop().await;
        Ok(())
    }

    /// Regression (meerkat 0.7.1 migration): an idle member's session
    /// machine sits in `Stopped`, where the archive step's final `Retire`
    /// transition is guard-rejected ("disposal completed but ArchiveSession
    /// failed: … guard rejected transition from Stopped for input::Retire").
    /// `meta/retire_member` and `meta/respawn_member` must treat that
    /// bookkeeping failure as completed cleanup instead of surfacing -32000,
    /// and a recovered respawn must leave an active replacement — never a
    /// member wedged in `retiring` with its session disposed.
    #[tokio::test]
    async fn retire_and_respawn_rpcs_succeed_for_idle_member()
    -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        let temp_dir = tempfile::tempdir()?;
        let runtime = Box::pin(
            UnifiedRuntime::builder()
                .mob_spec(rpc_test_mob_spec(&temp_dir)?)
                .module_config(MetaConfig {
                    modules: Vec::new(),
                    discovery: DiscoverySpec {
                        namespace: "rpc-idle-lifecycle-test".to_string(),
                        modules: Vec::new(),
                    },
                    pre_spawn: Vec::new(),
                })
                .timeout(Duration::from_secs(5))
                .build(),
        )
        .await?;

        for member in ["worker-one", "worker-two"] {
            runtime
                .spawn(SpawnMemberSpec::from_wire(
                    "worker".to_string(),
                    member.to_string(),
                    None,
                    None,
                    None,
                ))
                .await?;
        }

        let send = |id: u64, method: &'static str, params: Value| {
            let runtime = &runtime;
            async move {
                let raw = handle_unified_rpc_json(
                    runtime,
                    &json!({
                        "jsonrpc": "2.0",
                        "id": id,
                        "method": method,
                        "params": params,
                    })
                    .to_string(),
                    Duration::from_secs(10),
                    None,
                    None,
                )
                .await;
                serde_json::from_str::<Value>(&raw)
            }
        };

        // Retire an idle member: must report accepted and remove the member.
        let response = send(1, "meta/retire_member", json!({"member_id": "worker-one"})).await?;
        assert!(
            response["error"].is_null(),
            "retire_member must succeed for an idle member: {response:#?}"
        );
        assert_eq!(response["result"]["accepted"], json!(true));
        assert!(
            !runtime
                .mob_handle()
                .list_members_including_retiring()
                .await
                .iter()
                .any(|entry| entry.agent_identity.as_str() == "worker-one"),
            "retired member must leave the roster"
        );

        // Respawn an idle member: must report accepted and leave an active
        // (not retiring) replacement in the roster.
        let response = send(2, "meta/respawn_member", json!({"member_id": "worker-two"})).await?;
        assert!(
            response["error"].is_null(),
            "respawn_member must succeed for an idle member: {response:#?}"
        );
        assert_eq!(response["result"]["accepted"], json!(true));
        let members = runtime.mob_handle().list_members_including_retiring().await;
        let worker_two = members
            .iter()
            .find(|entry| entry.agent_identity.as_str() == "worker-two")
            .expect("respawned member must remain in the roster");
        assert_eq!(
            worker_two.status,
            meerkat_mob::MobMemberStatus::Active,
            "respawned member must be active, not wedged in retiring"
        );

        Ok(())
    }

    /// A side chat is never respawned or reset through the stdio gateway
    /// either: `meta/respawn`, `meta/respawn_member` and the live fallback of
    /// `meta/reset` refuse it as the Console does (`-32602`,
    /// `side_chat_restart_refused`, close it and fork again), and it keeps
    /// its session and stays a fork of its agent.
    #[tokio::test]
    async fn the_stdio_gateway_never_respawns_or_resets_a_side_chat()
    -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        let temp_dir = tempfile::tempdir()?;
        let runtime = Box::pin(
            UnifiedRuntime::builder()
                .mob_spec(rpc_test_store_backed_mob_spec(&temp_dir)?)
                .module_config(MetaConfig {
                    modules: Vec::new(),
                    discovery: DiscoverySpec {
                        namespace: "rpc-side-chat-restart-test".to_string(),
                        modules: Vec::new(),
                    },
                    pre_spawn: Vec::new(),
                })
                .timeout(Duration::from_secs(5))
                .build(),
        )
        .await?;
        let source = meerkat_mob::AgentIdentity::from("alpha");
        Box::pin(
            runtime.mob_handle().spawn_spec(
                SpawnMemberSpec::new("worker", source.clone())
                    .with_runtime_mode(meerkat_mob::MobRuntimeMode::TurnDriven),
            ),
        )
        .await?;
        let turn = runtime
            .mob_handle()
            .member(&source)
            .await?
            .start_turn(
                meerkat_core::types::ContentInput::Text("The code word is heron.".to_string()),
                meerkat_core::types::HandlingMode::Queue,
                meerkat_mob::MemberTurnOptions::new(),
                None,
            )
            .await?;
        turn.wait().await?;
        // Fork once the runtime has settled the source's turn.
        let mut forked = false;
        for _ in 0..50 {
            match Box::pin(crate::side_chat::fork_side_chat(
                runtime.mob_runtime(),
                None,
                "alpha",
                "alpha-side",
                None,
                None,
                None,
            ))
            .await
            {
                Ok(_) => {
                    forked = true;
                    break;
                }
                Err(crate::side_chat::SideChatError::Fork(crate::fork::ForkMemberError::Mob(
                    meerkat_mob::MobError::ForkSourceUnavailable {
                        cause: meerkat_mob::error::ForkSourceUnavailableCause::Running,
                        ..
                    },
                ))) => tokio::time::sleep(Duration::from_millis(100)).await,
                Err(error) => return Err(error.to_string().into()),
            }
        }
        assert!(forked, "the source settled its turn and was forked");
        let side_chat = meerkat_mob::AgentIdentity::from("alpha-side");
        let session = runtime
            .mob_handle()
            .get_member(&side_chat)
            .await?
            .and_then(|entry| entry.bridge_session_id().cloned());
        assert!(session.is_some(), "the side chat has a session");

        // `meta/respawn` and `meta/reset` need the identity authority; the
        // side chat is no identity of it, so both take their live fallback.
        let identity_runtime = Arc::new(IdentityRuntime::new(IdentityRuntimeConfig {
            continuity_store: Arc::new(LocalContinuityStore::in_memory()?),
            lease_provider: Arc::new(LocalLeaseProvider::new()),
            runtime_instance_id: "rpc-side-chat-restart-test".to_string(),
            has_runtime_store: true,
            durability_policy: DurabilityPolicy::SyncWriteThrough,
            bridge: Some(Arc::new(CoreReadsBridge::default())),
            default_timeout: None,
        }));
        let identity_ctx = IdentityFirstContext {
            runtime: crate::identity_first::PublicIdentityRuntime::new(
                identity_runtime,
                runtime.mob_runtime().clone(),
            ),
            roster_provider: Arc::new(EmptyRosterProvider),
            topology_provider: None,
            customizer: None,
            agent_memory_provider: None,
            mob_definition: None,
            transcript_edit_service: None,
            compaction_floors: None,
        };
        for (method, params, ctx, operation) in [
            (
                "meta/respawn",
                json!({ "identity": "alpha-side" }),
                Some(&identity_ctx),
                "respawn",
            ),
            (
                "meta/respawn_member",
                json!({ "member_id": "alpha-side" }),
                None,
                "respawn",
            ),
            (
                "meta/reset",
                json!({ "identity": "alpha-side" }),
                Some(&identity_ctx),
                "reset",
            ),
        ] {
            let raw = handle_unified_rpc_json(
                &runtime,
                &json!({
                    "jsonrpc": "2.0",
                    "id": 1,
                    "method": method,
                    "params": params,
                })
                .to_string(),
                Duration::from_secs(10),
                None,
                ctx,
            )
            .await;
            let response: Value = serde_json::from_str(&raw)?;
            assert_eq!(
                response["error"]["code"],
                json!(crate::side_chat::SIDE_CHAT_RESTART_REFUSED_CODE),
                "{method}: {response:#?}"
            );
            assert_eq!(
                response["error"]["data"],
                json!({
                    "kind": "side_chat_restart_refused",
                    "operation": operation,
                    "agent_identity": "alpha-side",
                    "source_member_id": "alpha",
                }),
                "{method}"
            );
        }
        assert_eq!(
            runtime
                .mob_handle()
                .get_member(&side_chat)
                .await?
                .and_then(|entry| entry.bridge_session_id().cloned()),
            session,
            "the side chat keeps its session"
        );
        assert!(
            crate::side_chat::verified_side_chats(&runtime.mob_handle())
                .await
                .contains_key("alpha-side"),
            "the side chat is still a fork of its agent"
        );
        Ok(())
    }

    /// The stdio gateway's `meta/retire` of a side chat on an identity-first
    /// gateway retires it: the identity runtime, whose bridge reads the
    /// runtime's own mob, holds no identity of the side chat's name, so the
    /// gateway retires Core's member, which leaves the roster. The answer is
    /// the live path's `{identity}`, with no `cleanup_warning`.
    #[tokio::test]
    async fn the_stdio_retire_of_a_side_chat_retires_it()
    -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        let temp_dir = tempfile::tempdir()?;
        let runtime = Box::pin(
            UnifiedRuntime::builder()
                .mob_spec(rpc_test_store_backed_mob_spec(&temp_dir)?)
                .module_config(MetaConfig {
                    modules: Vec::new(),
                    discovery: DiscoverySpec {
                        namespace: "rpc-side-chat-retire-test".to_string(),
                        modules: Vec::new(),
                    },
                    pre_spawn: Vec::new(),
                })
                .timeout(Duration::from_secs(5))
                .build(),
        )
        .await?;
        let source = meerkat_mob::AgentIdentity::from("alpha");
        Box::pin(
            runtime.mob_handle().spawn_spec(
                SpawnMemberSpec::new("worker", source.clone())
                    .with_runtime_mode(meerkat_mob::MobRuntimeMode::TurnDriven),
            ),
        )
        .await?;
        let turn = runtime
            .mob_handle()
            .member(&source)
            .await?
            .start_turn(
                meerkat_core::types::ContentInput::Text("The code word is heron.".to_string()),
                meerkat_core::types::HandlingMode::Queue,
                meerkat_mob::MemberTurnOptions::new(),
                None,
            )
            .await?;
        turn.wait().await?;
        // Fork once the runtime has settled the source's turn.
        let mut forked = false;
        for _ in 0..50 {
            match Box::pin(crate::side_chat::fork_side_chat(
                runtime.mob_runtime(),
                None,
                "alpha",
                "alpha-side",
                None,
                None,
                None,
            ))
            .await
            {
                Ok(_) => {
                    forked = true;
                    break;
                }
                Err(crate::side_chat::SideChatError::Fork(crate::fork::ForkMemberError::Mob(
                    meerkat_mob::MobError::ForkSourceUnavailable {
                        cause: meerkat_mob::error::ForkSourceUnavailableCause::Running,
                        ..
                    },
                ))) => tokio::time::sleep(Duration::from_millis(100)).await,
                Err(error) => return Err(error.to_string().into()),
            }
        }
        assert!(forked, "the source settled its turn and was forked");
        let side_chat = meerkat_mob::AgentIdentity::from("alpha-side");

        let identity_runtime = Arc::new(IdentityRuntime::new(IdentityRuntimeConfig {
            continuity_store: Arc::new(LocalContinuityStore::in_memory()?),
            lease_provider: Arc::new(LocalLeaseProvider::new()),
            runtime_instance_id: "rpc-side-chat-retire-test".to_string(),
            has_runtime_store: true,
            durability_policy: DurabilityPolicy::SyncWriteThrough,
            bridge: Some(Arc::new(crate::identity_first::MobSessionBridge::new(
                runtime.mob_handle(),
            ))),
            default_timeout: None,
        }));
        let identity_ctx = IdentityFirstContext {
            runtime: crate::identity_first::PublicIdentityRuntime::new(
                identity_runtime,
                runtime.mob_runtime().clone(),
            ),
            roster_provider: Arc::new(EmptyRosterProvider),
            topology_provider: None,
            customizer: None,
            agent_memory_provider: None,
            mob_definition: None,
            transcript_edit_service: None,
            compaction_floors: None,
        };
        // Asked again while Core still settles the side chat's last turn.
        let mut response = Value::Null;
        for _ in 0..50 {
            let raw = handle_unified_rpc_json(
                &runtime,
                &json!({
                    "jsonrpc": "2.0",
                    "id": 1,
                    "method": "meta/retire",
                    "params": { "identity": "alpha-side" },
                })
                .to_string(),
                Duration::from_secs(10),
                None,
                Some(&identity_ctx),
            )
            .await;
            response = serde_json::from_str(&raw)?;
            let settling = response["error"]["message"]
                .as_str()
                .is_some_and(|message| {
                    message.contains("still in progress") || message.contains("work in flight")
                });
            if !settling {
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        assert_eq!(
            response["result"],
            json!({ "identity": "alpha-side" }),
            "{response:#?}"
        );
        assert!(
            runtime.mob_handle().get_member(&side_chat).await?.is_none(),
            "the retired side chat leaves the roster"
        );
        Ok(())
    }

    /// The default mob of `runtime`, resolved: what a handler below the
    /// addressing seam takes.
    async fn default_mob(
        runtime: &crate::UnifiedRuntime,
    ) -> crate::unified_runtime::MobEntryRef<'_> {
        runtime
            .resolve_mob(None)
            .await
            .expect("the default mob resolves")
    }
}

#[cfg(test)]
#[cfg(any(not(feature = "unit-split"), feature = "unit-part-3"))]
#[allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]
mod memory_operator_contract {
    //! The Console contract for retiring and purging shared memory. Only setup and
    //! readback use the store directly; every operation under test is an HTTP RPC.

    use std::sync::Arc;

    use axum::Router;
    use axum::body::{Body, to_bytes};
    use axum::http::{Request, StatusCode, header};
    use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
    use jsonwebtoken::{EncodingKey, Header, encode, get_current_timestamp};
    use meerkat_mob::MobDefinition;
    use ring::rand::{SecureRandom, SystemRandom};
    use serde::de::DeserializeOwned;
    use serde_json::{Value, json};
    use tower::ServiceExt;

    use crate::access::{AccessControlConfig, AccessController, AccessRule};
    use crate::console_auth_config::parse_console_auth_config;
    use crate::identity_first::{
        AgentMemoryConfig, AgentMemoryForgetResult, AgentMemoryProvider, AgentMemoryPurgeResult,
        MutableRosterProvider,
    };
    use crate::memory::{
        MemoryAuthor, MemoryKind, MemoryPanelStore, MemoryRecord, MemoryScope, NewMemoryRecord,
        RecordStatus, SqliteAgentMemoryStore,
    };
    use crate::rpc::{JsonRpcError, JsonRpcResponse};
    use crate::{RuntimeDecisionState, UnifiedRuntime};

    const REALM: &str = "default";
    const RETIRER: &str = "retirer@example.invalid";
    const PURGER: &str = "purger@example.invalid";
    const ISSUER: &str = "http://127.0.0.1/memory-contract";
    const AUDIENCE: &str = "console-memory-contract";

    fn access_controller() -> AccessController {
        let allow = |id: &str, subject: &str, action: &str| AccessRule {
            id: id.into(),
            subjects: vec![subject.into()],
            actions: vec![action.into()],
            ..Default::default()
        };
        AccessController::new(AccessControlConfig {
            enabled: true,
            // Neither caller is an access administrator.
            admins: vec!["access-owner@example.invalid".into()],
            rules: vec![
                allow("retire-mob-records", RETIRER, "mob.memory.delete"),
                AccessRule {
                    agents: vec!["*".into()],
                    ..allow("purge-agent-records", RETIRER, "agent.memory.admin")
                },
                allow("purge-shared-records", PURGER, "agent.memory.admin"),
            ],
            ..Default::default()
        })
        .expect("valid access rules")
    }

    fn console_logins() -> (RuntimeDecisionState, String, String) {
        let mut bytes = [0; 32];
        SystemRandom::new().fill(&mut bytes).expect("test entropy");
        let secret = URL_SAFE_NO_PAD.encode(bytes);
        let decisions = parse_console_auth_config(&json!({
            "provider": "jwt", "accounts": "personal", "shared_secret": secret,
            "issuer": ISSUER, "audience": AUDIENCE, "email_allowlist": [RETIRER, PURGER],
        }))
        .expect("configure the in-process test issuer");
        let sign = |subject: &str| {
            let now = get_current_timestamp();
            encode(
                &Header::default(),
                &json!({"iss": ISSUER, "aud": AUDIENCE, "sub": subject, "email": subject,
                    "iat": now, "exp": now + 3600}),
                &EncodingKey::from_secret(secret.as_bytes()),
            )
            .expect("sign the test caller's token")
        };
        (decisions, sign(RETIRER), sign(PURGER))
    }

    struct Operator<'a> {
        router: &'a Router,
        token: String,
    }

    impl Operator<'_> {
        async fn rpc<R: DeserializeOwned>(
            &self,
            method: &str,
            params: &Value,
        ) -> Result<R, JsonRpcError> {
            let request = Request::post("/console/rpc")
                .header(header::CONTENT_TYPE, "application/json")
                .header(header::AUTHORIZATION, format!("Bearer {}", self.token))
                .body(Body::from(
                    json!({"jsonrpc": "2.0", "id": 1, "method": method, "params": params})
                        .to_string(),
                ))
                .expect("build the Console request");
            let response = self
                .router
                .clone()
                .oneshot(request)
                .await
                .expect("serve RPC");
            assert_eq!(response.status(), StatusCode::OK, "{method}");
            let body = to_bytes(response.into_body(), 64 * 1024)
                .await
                .expect("read bounded reply");
            let reply: JsonRpcResponse = serde_json::from_slice(&body).expect("JSON-RPC reply");
            assert_eq!(reply.jsonrpc, "2.0");
            assert_eq!(reply.id, 1);
            match (reply.result, reply.error) {
                (Some(result), None) => {
                    Ok(serde_json::from_value(result).expect("typed memory receipt"))
                }
                (None, Some(error)) => Err(error),
                other => panic!("expected exactly one result or error for {method}, got {other:?}"),
            }
        }

        async fn forget(&self, params: &Value) -> Result<AgentMemoryForgetResult, JsonRpcError> {
            self.rpc("meta/agent_memory/forget_in_scope", params).await
        }

        async fn purge(&self, params: &Value) -> Result<AgentMemoryPurgeResult, JsonRpcError> {
            self.rpc("meta/agent_memory/purge", params).await
        }
    }

    fn assert_denied(error: JsonRpcError, action: &str) {
        assert_eq!(error.code, -32030, "{error:?}");
        let data = error.data.expect("structured access refusal");
        assert_eq!(data["kind"], "access_denied");
        assert_eq!(data["action"], action);
    }

    async fn seed(store: &SqliteAgentMemoryStore, scope: &MemoryScope, title: &str) -> String {
        let receipt = store
            .remember_authored(
                scope,
                NewMemoryRecord {
                    kind: MemoryKind::Fact,
                    title: title.into(),
                    description: format!("Description of {title}"),
                    body: format!("Body of {title}"),
                    tags: vec!["contract".into()],
                    evidence: vec![],
                    verification: None,
                },
                MemoryAuthor::Application,
            )
            .await
            .expect("seed a shared record");
        assert_eq!(receipt.status, RecordStatus::Active);
        receipt.memory_id
    }

    async fn read_record(store: &SqliteAgentMemoryStore, id: &str) -> MemoryRecord {
        store
            .record_by_id(REALM, id)
            .await
            .expect("read SQLite")
            .expect("record must still exist")
    }

    #[tokio::test]
    async fn console_shared_memory_forget_and_purge_enforce_distinct_grants_and_exact_scope() {
        let dir = tempfile::tempdir().expect("disposable state");
        let memory_root = dir.path().join("memory");
        let store =
            Arc::new(SqliteAgentMemoryStore::open(&memory_root).expect("open runtime store"));
        let observer =
            SqliteAgentMemoryStore::open(&memory_root).expect("independent SQLite handle");
        let definition = MobDefinition::from_toml(
            r#"
        [mob]
        id = "memory-contract"
        [profiles.worker]
        model = "gpt-5.5"
        runtime_mode = "turn_driven"
    "#,
        )
        .expect("turn-driven profile");
        let mob = MemoryScope::Mob {
            realm: REALM.into(),
            mob: definition.id.to_string(),
        };
        let realm = MemoryScope::Realm {
            realm: REALM.into(),
        };
        let mob_id = seed(&store, &mob, "Mob note").await;
        let realm_id = seed(&store, &realm, "Realm note").await;
        let original = read_record(&observer, &mob_id).await;
        let sentinel = read_record(&observer, &realm_id).await;
        assert_eq!(original.scope, mob);
        assert_eq!(sentinel.scope, realm);
        assert_eq!(original.body, "Body of Mob note");

        let runtime = Box::pin(
            UnifiedRuntime::builder()
                .definition(definition)
                .persistent_state(dir.path().join("runtime"))
                .roster_provider(Arc::new(MutableRosterProvider::new(vec![])))
                .agent_memory(store, AgentMemoryConfig::default())
                .access_controller(access_controller())
                .build(),
        )
        .await
        .expect("build the idle identity runtime");
        let (decisions, retire_token, purge_token) = console_logins();
        let router = runtime.build_console_json_router(decisions);
        let retirer = Operator {
            router: &router,
            token: retire_token,
        };
        let purger = Operator {
            router: &router,
            token: purge_token,
        };
        let in_mob =
            |id: &str| json!({"scope": {"kind": "mob", "key": mob.key()}, "memory_id": id});
        let in_realm = |id: &str| json!({"scope": {"kind": "realm"}, "memory_id": id});

        // Same caller and same live realm record: a mob grant permits the call in
        // mob scope but not a realm mutation. Neither outcome retires the record.
        let miss = retirer
            .forget(&in_mob(&realm_id))
            .await
            .expect("allowed mob forget");
        assert_eq!(miss.memory_id, realm_id);
        assert!(!miss.deleted);
        assert_eq!(read_record(&observer, &realm_id).await, sentinel);
        assert_denied(
            retirer.forget(&in_realm(&realm_id)).await.unwrap_err(),
            "agent.memory.delete",
        );
        assert_eq!(read_record(&observer, &realm_id).await, sentinel);

        let active_error = purger.purge(&in_mob(&mob_id)).await.unwrap_err();
        assert_eq!(active_error.code, -32602);
        let data = active_error.data.expect("typed active-record refusal");
        assert_eq!(data["kind"], "record_not_tombstoned");
        assert_eq!(data["memory_id"], mob_id);
        assert_eq!(data["status"], "active");
        assert_eq!(read_record(&observer, &mob_id).await, original);

        let forgotten = retirer
            .forget(&in_mob(&mob_id))
            .await
            .expect("mob delete grant");
        assert!(forgotten.deleted);
        assert_eq!(forgotten.memory_id, mob_id);
        let revision = &forgotten.memory_id;
        let retired = read_record(&observer, revision).await;
        assert_eq!(retired.id, original.id);
        assert_eq!(retired.status, RecordStatus::Tombstoned);
        assert_eq!(retired.title, original.title);
        assert_eq!(retired.description, original.description);
        assert_eq!(retired.body, original.body);
        assert_eq!(retired.tags, original.tags);
        assert_eq!(retired.provenance, original.provenance);
        let retry = retirer
            .forget(&in_mob(revision))
            .await
            .expect("forget retry");
        assert!(!retry.deleted);

        // The caller holds agent.memory.admin on agents, not on shared records.
        assert_denied(
            retirer.purge(&in_mob(revision)).await.unwrap_err(),
            "agent.memory.admin",
        );
        assert_eq!(read_record(&observer, revision).await, retired);
        let wrong_scope = purger
            .purge(&in_realm(revision))
            .await
            .expect("allowed realm purge");
        assert_eq!(wrong_scope.memory_id, *revision);
        assert!(!wrong_scope.purged);
        assert!(wrong_scope.purged_ids.is_empty());
        assert_eq!(read_record(&observer, revision).await, retired);

        let purged = purger
            .purge(&in_mob(revision))
            .await
            .expect("unscoped memory admin grant");
        assert!(purged.purged);
        assert_eq!(purged.memory_id, *revision);
        assert_eq!(purged.purged_ids.as_slice(), std::slice::from_ref(revision));
        let blank = read_record(&observer, revision).await;
        assert_eq!(blank.id, retired.id);
        assert_eq!(blank.scope, mob);
        assert_eq!(blank.status, RecordStatus::Tombstoned);
        assert!(blank.title.is_empty());
        assert!(blank.description.is_empty());
        assert!(blank.body.is_empty());
        assert!(blank.tags.is_empty());
        assert_eq!(read_record(&observer, &realm_id).await, sentinel);

        drop(router);
        let report = runtime.shutdown().await;
        assert!(report.cleanup_completed(), "{report:?}");
    }
}
