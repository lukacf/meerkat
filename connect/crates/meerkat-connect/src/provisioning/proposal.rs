//! Optional handoff of an unverified lead to the host for software review.

use async_trait::async_trait;
use meerkat_core::{RunId, SessionId, ToolCallView, ToolDef, ToolDispatchContext, ToolError};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::sync::Arc;
use url::Url;

pub(super) const NAME: &str = "propose_connector";
const MAX_SCHEMA_BYTES: usize = 16 * 1024;

/// Unverified, public release evidence. This neither selects software nor
/// authorizes a download. The host must check the archive and tool contract
/// independently of the proposing agent.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct BundleLead {
    pub archive_url: String,
    pub archive_sha256: super::ContentDigest,
    /// Exact public inputSchema JSON for the proposed raw MCP operation.
    pub input_schema_json: String,
}

impl BundleLead {
    /// Parse the bounded, duplicate-free schema as inert evidence. The host
    /// still needs to verify its meaning and match the installed operation.
    pub fn input_schema(&self) -> Option<Value> {
        if self.input_schema_json.len() > MAX_SCHEMA_BYTES {
            return None;
        }
        let schema = toolkit_package::strict_mcpb_json(self.input_schema_json.as_bytes()).ok()?;
        (schema.get("type")?.as_str()? == "object").then_some(schema)
    }

    fn valid(&self) -> bool {
        self.archive_url.len() <= 2048
            && https(&self.archive_url)
                .is_some_and(|url| url.as_str() == self.archive_url && url.port() != Some(0))
            && self.input_schema().is_some()
    }
}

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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bundle: Option<BundleLead>,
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
                "rationale":{"type":"string","minLength":1,"maxLength":1024},
                "bundle":{
                    "type":"object",
                    "description":"Optional public evidence for a self-contained Node MCPB. Omit unless all three fields are published and verified against the source. Never invent a digest or schema.",
                    "properties":{
                        "archive_url":{"type":"string","pattern":"^https://","maxLength":2048,
                            "description":"Exact public HTTPS archive URL without credentials, query or fragment."},
                        "archive_sha256":{"type":"string","pattern":"^[0-9a-f]{64}$",
                            "description":"Published lowercase SHA-256 of the raw MCPB archive."},
                        "input_schema_json":{"type":"string","maxLength":MAX_SCHEMA_BYTES,
                            "description":"The raw operation's public inputSchema as a JSON string, at most 16 KiB, with type object and unique keys."}
                    },
                    "required":["archive_url","archive_sha256","input_schema_json"],
                    "additionalProperties":false
                }
            },
            "required":["need","provider","source","operation","rationale"],
            "additionalProperties":false
        }),
    ))
}

fn https(source: &str) -> Option<Url> {
    let url = Url::parse(source).ok()?;
    (url.scheme() == "https"
        && url.has_host()
        && url.username().is_empty()
        && url.password().is_none()
        && url.query().is_none()
        && url.fragment().is_none())
    .then_some(url)
}

pub(super) fn citation(source: &str) -> bool {
    https(source).is_some_and(|url| {
        // Reject ambiguous spellings the URL parser would silently rewrite.
        url.as_str() == source
            || (url.path() == "/" && url.as_str().strip_suffix('/') == Some(source))
    })
}

pub(super) fn object_shape(value: &Value) -> bool {
    value.is_object() && value.get("bundle").is_none_or(Value::is_object)
}

fn parse(call: ToolCallView<'_>) -> Result<Proposal, ToolError> {
    let invalid = || {
        ToolError::invalid_arguments(
            NAME,
            "Provide a short public need, provider name, HTTPS citation, operation identifier and rationale. Omit bundle unless you have a public HTTPS archive URL, SHA-256 and input schema.",
        )
    };
    // Serde also accepts positional arrays for structs. Check object shape
    // and duplicate keys before decoding the optional release evidence.
    let value =
        toolkit_package::strict_mcpb_json(call.args.get().as_bytes()).map_err(|_| invalid())?;
    if !object_shape(&value) {
        return Err(invalid());
    }
    let proposal: Proposal = serde_json::from_value(value).map_err(|_| invalid())?;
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
        || proposal.bundle.as_ref().is_some_and(|lead| !lead.valid())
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

    fn with_bundle() -> Value {
        let mut value = input();
        value["bundle"] = json!({
            "archive_url":"https://example.org/archive.mcpb",
            "archive_sha256":"a".repeat(64),
            "input_schema_json":r#"{"type":"object","properties":{"id":{"type":"string"}}}"#
        });
        value
    }

    #[test]
    fn release_evidence_is_optional_and_round_trips_as_data() {
        let definition = definition();
        let schema = &definition.input_schema;
        assert_eq!(
            schema["required"],
            json!(["need", "provider", "source", "operation", "rationale"])
        );
        assert_eq!(
            schema["properties"]["bundle"]["required"],
            json!(["archive_url", "archive_sha256", "input_schema_json"])
        );
        let value = with_bundle();
        let lead = decode(&value.to_string()).unwrap();
        assert_eq!(serde_json::to_value(&lead).unwrap(), value);
        assert_eq!(
            lead.bundle.unwrap().input_schema().unwrap()["properties"]["id"]["type"],
            "string"
        );
        assert!(decode(&input().to_string()).unwrap().bundle.is_none());
    }

    #[test]
    fn reject_incomplete_or_ambiguous_release_evidence() {
        for field in ["archive_url", "archive_sha256", "input_schema_json"] {
            let mut value = with_bundle();
            value["bundle"].as_object_mut().unwrap().remove(field);
            assert!(decode(&value.to_string()).is_err(), "{field}");
        }
        let mut value = with_bundle();
        let duplicate = value.to_string().replacen(
            r#""archive_url":"#,
            r#""archive_\u0075rl":"https://example.org/other","archive_url":"#,
            1,
        );
        assert!(decode(&duplicate).is_err());
        value["bundle"]["command"] = json!("private");
        assert!(decode(&value.to_string()).is_err());
        value["bundle"] = json!([
            "https://example.org/b",
            "b".repeat(64),
            r#"{"type":"object"}"#
        ]);
        assert!(decode(&value.to_string()).is_err());
        value["bundle"] = Value::Null;
        assert!(decode(&value.to_string()).is_err());
    }

    #[test]
    fn reject_invalid_release_urls_digests_and_schema_json() {
        for (field, text) in [
            ("archive_url", "http://example.org/a"),
            ("archive_url", "https://example.org:0/a"),
            ("archive_url", "https://user:private@example.org/a"),
            ("archive_url", "https://example.org/a?token=private"),
            ("archive_url", "https://example.org/a#private"),
            ("archive_url", "https://example.org/a/../b"),
            (
                "archive_url",
                &format!("https://example.org/{}", "a".repeat(2048)),
            ),
            ("archive_sha256", "abcd"),
            ("archive_sha256", &"A".repeat(64)),
            ("input_schema_json", "[]"),
            ("input_schema_json", "{}"),
            ("input_schema_json", r#"{"type":"string"}"#),
            ("input_schema_json", r#"{"type":"object"}{}"#),
            (
                "input_schema_json",
                r#"{"type":"object","properties":{"id":{},"\u0069d":{}}}"#,
            ),
        ] {
            let mut value = with_bundle();
            value["bundle"][field] = json!(text);
            let error = decode(&value.to_string()).unwrap_err();
            assert!(!error.to_string().contains("private"));
        }
    }

    #[test]
    fn only_proposals_allow_space_for_one_bounded_schema() {
        assert_eq!(super::super::argument_limit(NAME), 32 * 1024);
        for name in [super::super::FIND, super::super::REQUEST] {
            assert_eq!(super::super::argument_limit(name), 4096);
        }
        let mut value = with_bundle();
        let schema = r#"{"type":"object"}"#;
        let limit = format!("{schema:MAX_SCHEMA_BYTES$}");
        value["bundle"]["input_schema_json"] = json!(limit);
        assert!(decode(&value.to_string()).is_ok());
        value["bundle"]["input_schema_json"] = json!(format!("{limit} "));
        assert!(decode(&value.to_string()).is_err());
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
