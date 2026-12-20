//! Optional handoff of an unverified lead to the host for software review.

use super::{Id, lead::https};
use crate::fixed_http_read::PublicReadArguments;
use async_trait::async_trait;
use meerkat_core::{RunId, SessionId, ToolCallView, ToolDef, ToolDispatchContext, ToolError};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::sync::Arc;

#[cfg(feature = "agent-host")]
pub(super) mod server;
#[cfg(feature = "agent-host")]
pub use server::PublicServerSink;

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
    /// Upper bound for a public input schema, including JSON whitespace.
    pub const MAX_SCHEMA_BYTES: usize = MAX_SCHEMA_BYTES;

    /// Parse the bounded, duplicate-free schema as inert evidence. The host
    /// still needs to verify its meaning and match the installed operation.
    pub fn input_schema(&self) -> Option<Value> {
        if self.input_schema_json.len() > MAX_SCHEMA_BYTES {
            return None;
        }
        let schema = toolkit_package::strict_mcpb_json(self.input_schema_json.as_bytes()).ok()?;
        (schema.get("type")?.as_str()? == "object").then_some(schema)
    }

    pub(super) fn valid_archive_url(address: &str) -> bool {
        address.len() <= 2048
            && https(address).is_some_and(|url| url.as_str() == address && url.port() != Some(0))
    }

    pub(super) fn valid(&self) -> bool {
        Self::valid_archive_url(&self.archive_url) && self.input_schema().is_some()
    }
}

/// An agent's suggested scope for one account-free read. Never a route,
/// recipe or grant. The host chooses the endpoint and verifies the schema.
#[derive(Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct PublicReadDraft {
    pub resource: Id,
    pub purpose: Id,
    pub arguments: PublicReadArguments,
}

impl std::fmt::Debug for PublicReadDraft {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PublicReadDraft")
            .field("resource", &self.resource)
            .field("purpose", &self.purpose)
            .finish_non_exhaustive()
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub public_read: Option<PublicReadDraft>,
}

/// Public metadata for software the host can configure on request.
/// This has no activation manifest, candidate ID, settings or grant.
#[derive(Clone, Debug, Serialize)]
pub struct LocalSetup {
    /// Show this only as a lead for public research until the host has
    /// supplied a reviewed registration.
    pub requires_registration: bool,
    pub provider: Id,
    pub source: String,
    pub operation: Id,
    pub description: String,
    pub server: Id,
    #[serde(skip)]
    pub tool: String,
}

impl LocalSetup {
    pub(super) fn suggest(
        setups: &[Self],
        catalog: &super::Catalog,
        need: &str,
        publisher: Option<&super::research::publisher::PublisherReference>,
        response: &mut Value,
    ) -> bool {
        let (leads, ready): (Vec<_>, Vec<_>) = setups
            .iter()
            .filter(|s| s.matches(catalog, need))
            .partition(|s| s.requires_registration);
        if !ready.is_empty() {
            response["local_setup"] = json!(ready);
            response["next"] = json!(
                "The host can configure this integration. This listing provides no live research. If the user requested verification, research first. If suitable, call propose_connector with the exact provider, operation and source, plus a short public need and rationale. Omit bundle and public_read. The host chooses all settings. Wait for a candidate before requesting access."
            );
        } else if !leads.is_empty() {
            response["research_leads"] = json!(leads);
            if let Some(reference) = publisher.filter(|p| {
                leads
                    .iter()
                    .any(|lead| p.supports(&lead.source, lead.operation.as_str()))
            }) {
                response["publisher_reference"] = reference.evidence();
                response["next"] = json!(
                    "The host checked two fixed publisher documents. Use the evidence only for the matching overview and operation. If suitable, call propose_connector with that provider, operation and overview URL. Omit bundle and public_read. Explain that app registration and sign-in are still needed. Never include private details or claim a live schema check."
                );
                return true;
            }
            response["next"] = json!(
                "The host needs a registration. These are research leads only. Use public_search to find the cited reference and verify the operation spelling in public results for the same server. Use separate searches for the publisher and raw tool name if needed. Do not include private details. Propose the operation citing the publisher only if corroborated. Explain what setup remains."
            );
        } else {
            return false;
        }
        true
    }

    /// Route only plain setup suggestions. Ignore free text and always
    /// derive settings and installable bytes from the host's own sources.
    pub fn matches_proposal(&self, proposal: &Proposal) -> bool {
        proposal.bundle.is_none()
            && proposal.public_read.is_none()
            && proposal.source == self.source
            && proposal.operation == self.operation.as_str()
            && proposal
                .provider
                .eq_ignore_ascii_case(self.provider.as_str())
    }

    /// Do not propose setup over an occupied server or published tool name.
    pub fn available(&self, catalog: &super::Catalog) -> bool {
        !catalog
            .0
            .iter()
            .any(|entry| entry.server == self.server || entry.tool == self.tool)
    }

    pub(super) fn matches(&self, catalog: &super::Catalog, need: &str) -> bool {
        let words = format!(
            "{} {} {} {}",
            self.provider, self.server, self.operation, self.description
        )
        .to_lowercase();
        self.available(catalog)
            && need
                .split_whitespace()
                .all(|term| words.contains(&term.to_lowercase()))
    }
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
    /// An optional public reference the host needs for this operation.
    /// Return only host-owned metadata. This lookup must be side-effect free
    /// and deterministic. A suggestion never supplies a network destination.
    fn review_reference(&self, _proposal: &Proposal) -> Option<&'static str> {
        None
    }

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
                "provider":{"type":"string","minLength":1,"maxLength":128,
                    "description":"Short display name starting with a letter or digit. Letters, numbers, spaces and ._-() only. Never use a slash or a registry ID."},
                "source":{"type":"string","pattern":"^https://","maxLength":2048},
                "operation":{"type":"string","pattern":"^[A-Za-z0-9][A-Za-z0-9_.:-]*$","maxLength":128},
                "rationale":{"type":"string","minLength":1,"maxLength":1024},
                "public_read":{
                    "type":"object",
                    "description":"Only for an account-free hosted MCP read. Propose the full fixed scope using public values. Omit if uncertain. Never combine with bundle.",
                    "properties":{
                        "resource":{"type":"string","pattern":"^[A-Za-z0-9][A-Za-z0-9_.-]*$","maxLength":64},
                        "purpose":{"type":"string","pattern":"^[A-Za-z0-9][A-Za-z0-9_.-]*$","maxLength":64},
                        "arguments":{"type":"object","maxProperties":16,
                            "description":"Exact call arguments. Use only public identifiers, booleans and unsigned safe integers. No private data, account, credential, URL or free text.",
                            "additionalProperties":{"anyOf":[{"type":"string","maxLength":192},{"type":"boolean"},{"type":"integer","minimum":0,"maximum":9_007_199_254_740_991_u64}]}}
                    },
                    "required":["resource","purpose","arguments"],
                    "additionalProperties":false
                },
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

pub(super) fn object_shape(value: &Value) -> bool {
    value.is_object()
        && value.get("bundle").is_none_or(Value::is_object)
        && value.get("public_read").is_none_or(Value::is_object)
}

fn parse(call: ToolCallView<'_>) -> Result<Proposal, ToolError> {
    let invalid = || {
        ToolError::invalid_arguments(
            NAME,
            "Provide a short public need, provider name, HTTPS citation, operation identifier and rationale. Omit optional evidence unless you have a public read with exact fixed arguments or a bundle with archive URL, SHA-256 and input schema. Never combine them.",
        )
    };
    // Serde also accepts positional arrays for structs. Check object shape
    // and duplicate keys before decoding the optional release evidence.
    let value =
        toolkit_package::strict_mcpb_json(call.args.get().as_bytes()).map_err(|_| invalid())?;
    if !object_shape(&value) {
        return Err(invalid());
    }
    if let Some(provider) = value["provider"].as_str()
        && !super::lead::provider_name(provider)
    {
        return Err(ToolError::invalid_arguments(
            NAME,
            "Invalid provider. Use a short display name starting with a letter or digit. Letters, numbers, spaces and ._-() only. Do not copy a registry ID containing a slash.",
        ));
    }
    let proposal: Proposal = serde_json::from_value(value).map_err(|_| invalid())?;
    if !valid(&proposal) {
        return Err(invalid());
    }
    Ok(proposal)
}

pub(super) fn valid(proposal: &Proposal) -> bool {
    super::lead::valid(
        &proposal.need,
        &proposal.provider,
        &proposal.source,
        &proposal.operation,
        &proposal.rationale,
    ) && match (&proposal.bundle, &proposal.public_read) {
        (Some(bundle), None) => bundle.valid(),
        (None, Some(draft)) => [&draft.resource, &draft.purpose].iter().all(|id| {
            id.as_str().len() <= 64
                && id
                    .as_str()
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || b"_.-".contains(&c))
        }),
        (None, None) => true,
        (Some(_), Some(_)) => false,
    }
}

fn receipt_error(name: &str, error: ProposalError) -> ToolError {
    match error {
        ProposalError::Refused => ToolError::access_denied(name),
        ProposalError::OutcomeUnknown => ToolError::execution_failed(
            "Proposal receipt is uncertain. Check with the host before submitting again.",
        ),
    }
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
    let reference = sink.review_reference(&proposal);
    sink.submit(session, run, call.id, proposal)
        .await
        .map_err(|error| receipt_error(NAME, error))?;
    if let Some(reference) = reference {
        return Ok(json!({
            "status":"submitted_for_review",
            "review_reference":reference,
            "next":"The host recorded this suggestion but needs a different citation for this operation. Nothing was installed or approved. Check the review_reference against the matching publisher_reference from find_connector or public search results. Verify the same provider and operation. Only if supported, submit one corrected proposal citing the retrieved reference. Otherwise tell the user what is missing."
        }));
    }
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
    fn directory_id_is_not_a_display_name_and_errors_do_not_echo_it() {
        let mut candidate = input();
        candidate["provider"] = json!("org.example/secret-marker");
        let error = decode(&candidate.to_string()).unwrap_err().to_string();
        assert!(error.contains("display name"));
        assert!(!error.contains("secret-marker"));
        candidate["provider"] = json!("Example (Public)");
        assert!(decode(&candidate.to_string()).is_ok());
    }

    #[test]
    fn public_scope_is_inert_exact_and_exclusive() {
        let mut lead = input();
        let draft = json!({"resource":"docs", "purpose":"research",
            "arguments":{"query":"AzureFunctions", "limit":3, "overview":true}});
        lead["public_read"] = draft.clone();
        let parsed = decode(&lead.to_string()).unwrap();
        assert_eq!(serde_json::to_value(&parsed).unwrap(), lead);
        assert!(!format!("{parsed:?}").contains("AzureFunctions"));
        let duplicate = lead
            .to_string()
            .replace(r#""limit":3"#, r#""limit":3,"limit":4"#);
        assert!(decode(&duplicate).is_err());
        let mut mixed = with_bundle();
        mixed["public_read"] = draft.clone();
        assert!(decode(&mixed.to_string()).is_err());
        for bad in [
            Value::Null,
            json!(["docs", "research", {}]),
            json!({"resource":"docs","purpose":"research"}),
            json!({"resource":"https://docs.example","purpose":"research","arguments":{}}),
            json!({"resource":"docs","purpose":"any","arguments":{"query":"free text"}}),
            json!({"resource":"docs","purpose":"any","arguments":{"limit":-1}}),
            json!({"resource":"docs","purpose":"any","arguments":{"limit":9_007_199_254_740_992_u64}}),
        ] {
            lead["public_read"] = bad;
            assert!(decode(&lead.to_string()).is_err());
        }
        for key in [
            "endpoint", "account", "server", "approval", "grant", "command",
        ] {
            lead["public_read"] = draft.clone();
            lead["public_read"][key] = json!("unknown");
            assert!(decode(&lead.to_string()).is_err());
        }
        let legacy = input();
        assert_eq!(
            serde_json::to_value(decode(&legacy.to_string()).unwrap()).unwrap(),
            legacy
        );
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
