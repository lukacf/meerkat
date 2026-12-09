//! `meta/agent_memory/pending_promotions`: the promotions into shared
//! memory that wait on a gating decision, read by the host with the source
//! each would publish.
//!
//! A gate's own text names little more than a note's title. A host that
//! decides the steward's promotion gates (as the approver they name, or for
//! whoever judges under that id) reads here what it takes to judge one. The
//! Console has its own review of the same queue; this is the host's door,
//! and no agent reaches it.

use serde_json::{Map, Value};

use super::memory_methods::{MemoryParamsError, parse_agent_memory_realm};
use super::memory_scope_methods::{scoped_memory_invalid_params, scoped_memory_response};
use super::{JsonRpcResponse, agent_memory_rpc_error};

pub(crate) const PENDING_PROMOTIONS_METHOD: &str = "meta/agent_memory/pending_promotions";

/// The realm a request reads: `{realm?}`. Absent params name none, so the
/// wire's default realm is read, as for the other memory calls.
fn parse_pending_promotions_params(params: &Value) -> Result<String, String> {
    let named = match params {
        Value::Null => parse_agent_memory_realm(&Map::new()),
        params => parse_agent_memory_realm(
            params
                .as_object()
                .ok_or_else(|| MemoryParamsError::ParamsMustBeObject.message())?,
        ),
    };
    named.map_err(|err| err.message())
}

/// The stdio handler: the promotions that wait in the realm the request
/// names, in the memory `identity_runtime` serves, each with the gate the
/// host's gating owner holds for it.
pub(super) async fn handle_pending_promotions(
    runtime: &crate::UnifiedRuntime,
    identity_runtime: &crate::identity_first::IdentityRuntime,
    params: &Value,
    response_id: Value,
) -> JsonRpcResponse {
    let outcome = match parse_pending_promotions_params(params) {
        Ok(realm) => runtime
            .pending_agent_memory_promotions_of(identity_runtime, &realm)
            .await
            .map(|waiting| serde_json::to_value(waiting).unwrap_or(Value::Null))
            .map_err(|err| agent_memory_rpc_error("pending_promotions", err)),
        Err(message) => Err(scoped_memory_invalid_params(message)),
    };
    scoped_memory_response(response_id, outcome)
}
