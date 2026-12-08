//! `meta/agent_memory/verdicts` and `meta/agent_memory/keep`: the calls'
//! params, their answers and their stdio handlers.
//!
//! The memory steward's usage audit queues a verdict on a record that was
//! put into turns while no reply depended on it
//! ([`crate::memory::verdicts`]). A host reads the open ones on an
//! identity's records with `verdicts` and answers that a record is kept
//! with `keep`. The member's own `memory` tool has the same two actions
//! over its own scope; these calls are the host's, for an identity it
//! names.

use serde_json::{Map, Value};

use super::memory_methods::{
    MemoryParamsError, parse_agent_memory_identity, parse_agent_memory_realm,
};
use super::memory_scope_methods::{scoped_memory_invalid_params, scoped_memory_response};
use super::{JsonRpcResponse, agent_memory_rpc_error};
use crate::memory::records::{MemoryAuthor, MemoryScope};
use crate::memory::verdicts::{
    KeepNotApplied, MAX_OPEN_VERDICTS_PAGE, OpenVerdictCursor, OpenVerdictsPage,
    RecordUnderVerdict, VerdictKeepReceipt,
};

pub(crate) const VERDICTS_METHOD: &str = "meta/agent_memory/verdicts";
pub(crate) const KEEP_METHOD: &str = "meta/agent_memory/keep";

/// The records a `verdicts` request that names no `limit` is answered.
const DEFAULT_PAGE: usize = 16;

/// `meta/agent_memory/verdicts`: the identity whose records are asked for,
/// where the last page ended, and how many records a page holds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct AgentMemoryVerdictsRpcRequest {
    pub(crate) scope: MemoryScope,
    pub(crate) after: Option<OpenVerdictCursor>,
    pub(crate) limit: usize,
}

pub(crate) fn parse_agent_memory_verdicts_params(
    params: &Value,
) -> Result<AgentMemoryVerdictsRpcRequest, String> {
    let object = params
        .as_object()
        .ok_or_else(|| MemoryParamsError::ParamsMustBeObject.message())?;
    let (realm, identity) = realm_and_identity(object)?;
    let after = match object.get("cursor") {
        None | Some(Value::Null) => None,
        Some(cursor) => Some(
            cursor
                .as_str()
                .and_then(OpenVerdictCursor::decode)
                .ok_or_else(|| {
                    "cursor must be the next_cursor a verdicts page answered, as it was given"
                        .to_string()
                })?,
        ),
    };
    let limit = match object.get("limit") {
        None | Some(Value::Null) => DEFAULT_PAGE,
        Some(limit) => limit
            .as_u64()
            .and_then(|limit| usize::try_from(limit).ok())
            .filter(|limit| (1..=MAX_OPEN_VERDICTS_PAGE).contains(limit))
            .ok_or_else(|| {
                format!("limit must be an integer from 1 to {MAX_OPEN_VERDICTS_PAGE}")
            })?,
    };
    Ok(AgentMemoryVerdictsRpcRequest {
        scope: MemoryScope::Identity { realm, identity },
        after,
        limit,
    })
}

/// `meta/agent_memory/keep`: the identity whose record is kept, the record,
/// the reason, and who is recorded as having answered.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct AgentMemoryKeepRpcRequest {
    pub(crate) scope: MemoryScope,
    pub(crate) record_id: String,
    pub(crate) reason: String,
    pub(crate) resolved_by: MemoryAuthor,
}

/// The record is named by `record_id`: any id of the record names it, and
/// the keep answers for its active revision. `resolver` says who is
/// recorded as having answered: `"application"` (the default) or
/// `"member"`, which is the agent the request's `identity` names and never
/// another name.
pub(crate) fn parse_agent_memory_keep_params(
    params: &Value,
) -> Result<AgentMemoryKeepRpcRequest, String> {
    let object = params
        .as_object()
        .ok_or_else(|| MemoryParamsError::ParamsMustBeObject.message())?;
    let (realm, identity) = realm_and_identity(object)?;
    let record_id = required_text(object, "record_id")
        .ok_or_else(|| "record_id is required: the id of the record that is kept".to_string())?;
    let reason = required_text(object, "reason")
        .ok_or_else(|| "reason is required: why the record is kept".to_string())?;
    let resolved_by = match object.get("resolver") {
        None | Some(Value::Null) => MemoryAuthor::Application,
        Some(resolver) => match resolver.as_str() {
            Some("application") => MemoryAuthor::Application,
            Some("member") => MemoryAuthor::Agent {
                identity: identity.clone(),
            },
            _ => {
                return Err("resolver must be \"application\" or \"member\"".to_string());
            }
        },
    };
    Ok(AgentMemoryKeepRpcRequest {
        scope: MemoryScope::Identity { realm, identity },
        record_id,
        reason,
        resolved_by,
    })
}

/// The realm a request names (or the default one) and the identity it
/// names.
fn realm_and_identity(object: &Map<String, Value>) -> Result<(String, String), String> {
    let realm = parse_agent_memory_realm(object).map_err(|err| err.message())?;
    let identity = parse_agent_memory_identity(object).map_err(|err| err.message())?;
    Ok((realm, identity.as_str().to_string()))
}

fn required_text(object: &Map<String, Value>, member: &str) -> Option<String> {
    object
        .get(member)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
}

/// One record under an open verdict as a host is answered it: the record
/// whole, under the id that names it (`record_id`) and with the id of the
/// revision the verdicts judge (`memory_id`), how that revision was used,
/// and each open verdict with the steward's rationale.
fn record_under_verdict_answer(under: &RecordUnderVerdict) -> Value {
    let record = &under.record;
    let usage = &record.usage;
    let verdicts: Vec<Value> = under
        .verdicts
        .iter()
        .map(|verdict| {
            serde_json::json!({
                "run_id": verdict.run_id,
                "verdict": verdict.verdict,
                "rationale": verdict.rationale,
                "created_at_ms": verdict.created_at_ms,
            })
        })
        .collect();
    serde_json::json!({
        "record_id": under.record_id,
        "memory_id": record.id,
        "kind": record.kind.as_str(),
        "title": record.title,
        "description": record.description,
        "body": record.body,
        "tags": record.tags,
        "trust": record.trust.as_str(),
        "created_at_ms": under.first_written_at_ms,
        "updated_at_ms": record.updated_at_ms,
        "usage": {
            "injected_count": usage.injected_count,
            "turn_injections": under.turn_injections,
            "last_injected_at_ms": usage.last_injected_at_ms,
            "explicit_recall_count": usage.explicit_recall_count,
            "last_recalled_at_ms": usage.last_recalled_at_ms,
            "judged_useful_count": usage.judged_useful_count,
            "last_useful_at_ms": usage.last_useful_at_ms,
        },
        "verdicts": verdicts,
    })
}

/// The answer of `meta/agent_memory/verdicts`: the page's records and where
/// to read on (`next_cursor`, null when no record follows).
pub(crate) fn agent_memory_verdicts_answer(page: &OpenVerdictsPage) -> Value {
    serde_json::json!({
        "records": page
            .records
            .iter()
            .map(record_under_verdict_answer)
            .collect::<Vec<_>>(),
        "next_cursor": page.next.as_ref().map(OpenVerdictCursor::encode),
    })
}

/// The answer of `meta/agent_memory/keep`. `kept` is false for an id that
/// names no record of the identity's scope with an active revision (an id
/// no record has, a record of another scope, a forgotten record): the call
/// never confirms an id in a scope it was not given. A record that no open
/// verdict stands against is kept with `settled` 0.
///
/// `kept` is false, too, for a keep that was not applied, with `settled` 0
/// and `not_applied`: its `kind`, and for a keep whose keeper's writes are
/// held for review (`writes_held`) the `reason` they are held for.
pub(crate) fn agent_memory_keep_answer(
    record_id: &str,
    receipt: Option<&VerdictKeepReceipt>,
) -> Value {
    match receipt {
        Some(receipt) => match &receipt.not_applied {
            None => serde_json::json!({
                "record_id": receipt.record_id,
                "memory_id": receipt.revision_id,
                "kept": true,
                "settled": receipt.settled,
            }),
            Some(KeepNotApplied::WritesHeld { reason }) => serde_json::json!({
                "record_id": receipt.record_id,
                "memory_id": receipt.revision_id,
                "kept": false,
                "settled": 0,
                "not_applied": { "kind": "writes_held", "reason": reason },
            }),
        },
        None => serde_json::json!({
            "record_id": record_id,
            "kept": false,
            "settled": 0,
        }),
    }
}

/// The stdio handler of `meta/agent_memory/verdicts`.
pub(super) async fn handle_verdicts(
    identity_runtime: &crate::identity_first::IdentityRuntime,
    params: &Value,
    response_id: Value,
) -> JsonRpcResponse {
    let outcome = match parse_agent_memory_verdicts_params(params) {
        Ok(request) => identity_runtime
            .agent_memory_open_verdicts(&request.scope, request.after, request.limit)
            .await
            .map(|page| agent_memory_verdicts_answer(&page))
            .map_err(|err| agent_memory_rpc_error("verdicts", err)),
        Err(message) => Err(scoped_memory_invalid_params(message)),
    };
    scoped_memory_response(response_id, outcome)
}

/// The stdio handler of `meta/agent_memory/keep`: the host answers for the
/// identity it names, and the answer is recorded as the application's or,
/// where the request says so, as that identity's.
pub(super) async fn handle_keep(
    identity_runtime: &crate::identity_first::IdentityRuntime,
    params: &Value,
    response_id: Value,
) -> JsonRpcResponse {
    let outcome = match parse_agent_memory_keep_params(params) {
        Ok(request) => identity_runtime
            .keep_agent_memory_by(
                &request.scope,
                &request.record_id,
                &request.reason,
                request.resolved_by,
            )
            .await
            .map(|receipt| agent_memory_keep_answer(&request.record_id, receipt.as_ref()))
            .map_err(|err| agent_memory_rpc_error("keep", err)),
        Err(message) => Err(scoped_memory_invalid_params(message)),
    };
    scoped_memory_response(response_id, outcome)
}

#[cfg(test)]
#[cfg(any(not(feature = "unit-split"), feature = "unit-part-1"))]
mod tests;
