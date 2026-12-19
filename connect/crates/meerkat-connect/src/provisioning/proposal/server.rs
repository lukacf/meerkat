//! An unverified web address goes to the operator only. It is never a
//! catalog entry or a request to contact the server.
use super::{ProposalError, receipt_error};
use crate::provisioning::{SUGGEST_PUBLIC_SERVER as NAME, lead::HostedLead};
use async_trait::async_trait;
use meerkat_core::{RunId, SessionId, ToolCallView, ToolDef, ToolDispatchContext, ToolError};
use serde_json::{Value, json};
use std::sync::Arc;

/// Host intake for account-free hosted MCP suggestions. Deduplicate by
/// session, run and call ID across suggestion kinds. Never follow the
/// supplied URLs on receipt. Inspection needs an independent decision.
#[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
#[cfg_attr(not(target_arch = "wasm32"), async_trait)]
pub trait PublicServerSink: Send + Sync {
    async fn submit_server(
        &self,
        session: &SessionId,
        run: &RunId,
        call_id: &str,
        need: String,
        lead: HostedLead,
    ) -> Result<(), ProposalError>;
}

pub(in crate::provisioning) fn definition() -> Arc<ToolDef> {
    Arc::new(ToolDef::new(
        NAME,
        "Suggest a public account-free MCP server when the user wants the address reviewed first or the raw operation is unknown. For known operations prefer propose_connector. Use only an exact publisher-documented address from web research without a matching setup or directory entry. Never include private details. No server contact or access.",
        json!({
            "type":"object",
            "properties":{
                "need":{"type":"string","minLength":1,"maxLength":256},
                "provider":{"type":"string","minLength":1,"maxLength":128,
                    "description":"Display name starting with a letter or digit. Letters, numbers, spaces and ._-() only."},
                "source":{"type":"string","pattern":"^https://","maxLength":2048,
                    "description":"Publisher documentation URL without credentials, query or fragment."},
                "endpoint":{"type":"string","pattern":"^https://","maxLength":512,
                    "description":"Separate exact public MCP HTTPS URL from the publisher, without credentials, port, query or fragment."},
                "keywords":{"type":"array","minItems":1,"maxItems":3,"uniqueItems":true,
                    "description":"Short public service keywords in order of relevance.",
                    "items":{"type":"string","pattern":"^[a-z0-9][a-z0-9_.-]{1,79}$"}},
                "rationale":{"type":"string","minLength":1,"maxLength":1024}
            },
            "required":["need","provider","source","endpoint","keywords","rationale"],
            "additionalProperties":false
        }),
    ))
}

pub(in crate::provisioning) async fn dispatch(
    sink: &dyn PublicServerSink,
    call: ToolCallView<'_>,
    context: &ToolDispatchContext,
) -> Result<Value, ToolError> {
    let denied = || ToolError::access_denied(NAME);
    let session = context.origin_session_id().ok_or_else(denied)?;
    let run = context.run_id().ok_or_else(denied)?;
    let (need, lead) = HostedLead::parse_tool(call.args.get()).ok_or_else(|| {
        ToolError::invalid_arguments(NAME, "Use a public need, provider name, distinct publisher and MCP HTTPS URLs, one to three lowercase service keywords and a rationale. Omit operations, credentials and settings.")
    })?;
    let _entered = context.enter_reviewed_effect(call, None)?;
    sink.submit_server(session, run, call.id, need, lead)
        .await
        .map_err(|error| receipt_error(NAME, error))?;
    Ok(json!({
        "status":"submitted_for_review",
        "next":"The operator received the unverified address. No server was contacted, installed or approved. Wait for the operator to share live operation names."
    }))
}
