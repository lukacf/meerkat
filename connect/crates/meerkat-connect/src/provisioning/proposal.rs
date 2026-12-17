//! Optional handoff of an unverified lead to the host for software review.

use async_trait::async_trait;
use meerkat_core::{RunId, SessionId, ToolCallView, ToolDef, ToolDispatchContext, ToolError};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::sync::Arc;
use url::Url;

pub(super) const NAME: &str = "propose_connector";

/// All fields are untrusted, including the claimed provider and citation.
/// Treat them as plain text. Never execute them or infer approval from them.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Proposal {
    pub need: String,
    pub provider: String,
    /// HTTPS citation only. Connect never follows this URL.
    pub source: String,
    pub operation: String,
    pub rationale: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProposalError {
    /// The host declined the suggestion without recording it.
    Refused,
    /// The host cannot confirm whether it recorded the suggestion.
    OutcomeUnknown,
}

/// Host-owned intake. Success acknowledges receipt only. Software review,
/// catalog publication and access decisions remain independent.
#[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
#[cfg_attr(not(target_arch = "wasm32"), async_trait)]
pub trait ProposalSink: Send + Sync {
    /// Deduplicate by session, run and call ID. Reject conflicting payloads
    /// under the same identity. Complete the handoff before returning.
    async fn submit(
        &self,
        session: &SessionId,
        run: &RunId,
        call_id: &str,
        proposal: Proposal,
    ) -> Result<(), ProposalError>;
}

pub(super) fn definition() -> Arc<ToolDef> {
    Arc::new(ToolDef::new(
        NAME,
        "Suggest one public MCP provider for independent host review. Include a public HTTPS citation without credentials, query or fragment. Omit commands, local paths, private configuration and approvals.",
        json!({
            "type":"object",
            "properties":{
                "need":{"type":"string","minLength":1,"maxLength":256},
                "provider":{"type":"string","minLength":1,"maxLength":128},
                "source":{"type":"string","pattern":"^https://","maxLength":2048},
                "operation":{"type":"string","pattern":"^[A-Za-z0-9][A-Za-z0-9_.:-]*$","maxLength":128},
                "rationale":{"type":"string","minLength":1,"maxLength":1024}
            },
            "required":["need","provider","source","operation","rationale"],
            "additionalProperties":false
        }),
    ))
}

pub(super) fn citation(source: &str) -> bool {
    let Ok(url) = Url::parse(source) else {
        return false;
    };
    url.scheme() == "https"
        && url.has_host()
        && url.username().is_empty()
        && url.password().is_none()
        && url.query().is_none()
        && url.fragment().is_none()
        // Reject ambiguous spellings the URL parser would silently rewrite.
        && (url.as_str() == source
            || (url.path() == "/" && url.as_str().strip_suffix('/') == Some(source)))
}

fn parse(call: ToolCallView<'_>) -> Result<Proposal, ToolError> {
    let invalid = || {
        ToolError::invalid_arguments(
            NAME,
            "Provide only a short public need, provider name, HTTPS citation, operation identifier and rationale.",
        )
    };
    // ConnectorTools bounds the raw object. Deserialize directly so duplicate
    // keys fail instead of silently replacing an earlier value.
    let proposal: Proposal = call.parse_args().map_err(|_| invalid())?;
    if !valid(&proposal) {
        return Err(invalid());
    }
    Ok(proposal)
}

pub(super) fn valid(proposal: &Proposal) -> bool {
    for (text, limit) in [
        (&proposal.need, 256),
        (&proposal.provider, 128),
        (&proposal.source, 2048),
        (&proposal.operation, 128),
        (&proposal.rationale, 1024),
    ] {
        if text.len() > limit || text.trim().is_empty() || text.chars().any(char::is_control) {
            return false;
        }
    }
    if !proposal.provider.starts_with(char::is_alphanumeric)
        || !proposal
            .provider
            .chars()
            .all(|c| c.is_alphanumeric() || " ._-()".contains(c))
        || !proposal.operation.as_bytes()[0].is_ascii_alphanumeric()
        || !proposal
            .operation
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"_.:-".contains(&c))
        || !citation(&proposal.source)
    {
        return false;
    }
    true
}

pub(super) async fn dispatch(
    sink: &dyn ProposalSink,
    call: ToolCallView<'_>,
    context: &ToolDispatchContext,
) -> Result<Value, ToolError> {
    let denied = || ToolError::access_denied(NAME);
    let session = context.origin_session_id().ok_or_else(denied)?;
    let run = context.run_id().ok_or_else(denied)?;
    let proposal = parse(call)?;
    let _entered = context.enter_reviewed_effect(call, None)?;
    sink.submit(session, run, call.id, proposal)
        .await
        .map_err(|e| match e {
            ProposalError::Refused => denied(),
            ProposalError::OutcomeUnknown => ToolError::execution_failed(
                "Proposal receipt is uncertain. Check with the host before submitting again.",
            ),
        })?;
    Ok(json!({
        "status":"submitted_for_review",
        "next":"The host received the suggestion. Nothing was installed or approved. Wait for independent review, then use find_connector to check for a candidate."
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::value::RawValue;

    fn input() -> Value {
        json!({
            "need":"Read issues",
            "provider":"Example Tracker",
            "source":"https://example.org/releases",
            "operation":"issues.read",
            "rationale":"Summarize open issues."
        })
    }

    fn decode(raw: &str) -> Result<Proposal, ToolError> {
        parse(ToolCallView {
            id: "submit",
            name: NAME,
            args: serde_json::from_str::<&RawValue>(raw).unwrap(),
        })
    }

    #[test]
    fn only_the_public_fields_survive() {
        let raw = input().to_string();
        assert_eq!(
            serde_json::to_value(decode(&raw).unwrap()).unwrap(),
            input()
        );
        let duplicate = raw.replacen('{', r#"{"\u006eeed":"other","#, 1);
        assert!(decode(&duplicate).is_err());
        for field in [
            "command", "path", "config", "approved", "session", "call_id",
        ] {
            let mut value = input();
            value[field] = json!("private");
            let error = decode(&value.to_string()).unwrap_err();
            assert!(!error.to_string().contains("private"));
        }
    }

    #[test]
    fn rejects_invalid_fields_before_submission() {
        for (field, text) in [
            ("need", "   "),
            ("rationale", "line\nbreak"),
            ("provider", "/usr/bin/tool"),
            ("operation", "run --command"),
            ("source", "http://example.org"),
            ("source", "https://"),
            ("source", "https://user:password@example.org/"),
            ("source", "https://example.org/?token=private"),
            ("source", "https://example.org/#private"),
            ("source", "https://example.org/a/../b"),
        ] {
            let mut value = input();
            value[field] = json!(text);
            assert!(decode(&value.to_string()).is_err(), "{field}");
        }
        let mut value = input();
        value["need"] = json!("é".repeat(128));
        assert!(decode(&value.to_string()).is_ok());
        value["need"] = json!("é".repeat(129));
        assert!(decode(&value.to_string()).is_err());
    }
}
