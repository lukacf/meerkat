//! A single operator-reviewed host action on a destination-selected MCP service.
//! No writer is installed in a member's session. Only the destination can
//! register a route or spend an operator's approval. The host must match the
//! complete declared write scope to the current roster and the original
//! durable workflow step, and present the entire review as untrusted data.
//! Keep the ledger in that deployment's private, durable state across restarts.
//! A new request ID is a new action, never a way to retry an uncertain one.

mod ledger;
mod transport;
pub use ledger::WriteLedger;

use super::{ContentDigest, Id, http, valid_public_operation};
use async_trait::async_trait;
use meerkat_auth_core::McpServerIdentity;
use meerkat_core::{
    McpAccountDeclaration, McpServerConfig, OperationAccount, ToolDef,
    mcp_config::{McpServerAccess, McpTransportConfig},
    types::ToolAudience,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::sync::Arc;
use toolkit_package::{canonical_json, strict_mcpb_json};

#[derive(Debug, thiserror::Error)]
pub enum WriteError {
    #[error("Expected a host-selected HTTP operation and explicit account choice")]
    Destination,
    #[error(
        "Expected one matching visible operation with the reviewed input schema and description"
    )]
    Definition,
    #[error("Expected a bounded JSON object matching the reviewed operation's input schema")]
    Arguments,
    #[error("The approved registration or exact write proposal changed")]
    Review,
    #[error("Cannot verify the private write ledger. Check the destination before proceeding.")]
    Storage,
    #[error("This request already has a decision. Check its receipt before proceeding.")]
    Decided,
    #[error("Could not verify the selected service and account. No write was sent.")]
    Inspection,
    #[error("Core did not authorize this write")]
    Authority,
}

type Result<T> = std::result::Result<T, WriteError>;

/// Host-selected operation. Never deserialize a route from a member proposal.
/// The workflow operation is a declaration. The raw operation is an MCP name.
/// The tool is a reserved grant alias and must never be mounted as a member tool.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WriteDestination {
    pub project: Id,
    pub member: Id,
    pub operation: Id,
    pub resource: Id,
    pub purpose: Id,
    pub server: Id,
    pub tool: String,
    pub url: String,
    /// A Known OAuth subject or an explicit account-free route.
    pub account: Option<String>,
    pub raw_operation: Id,
}

impl WriteDestination {
    /// For trusted host inspection. No arbitrary headers, login discovery,
    /// tool aliases, or credential data are accepted from the proposal.
    pub fn config(&self) -> Result<McpServerConfig> {
        if !crate::embedded::valid_member_identity(self.member.as_str())
            || self.operation.as_str() == "build.publish"
            || !valid_public_operation(self.raw_operation.as_str())
            || !self.tool.starts_with("connect_write_")
            || self.tool.len() > 64
            || !self
                .tool
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b))
            || self.url.len() > 2048
            || (!self.url.starts_with("https://") && !cfg!(test))
            || self.account.as_ref().is_some_and(|s| {
                !(1..=255).contains(&s.len()) || !s.bytes().all(|b| b.is_ascii_graphic())
            })
        {
            return Err(WriteError::Destination);
        }
        http::endpoint(&self.url).map_err(|_| WriteError::Destination)?;
        let mut config = McpServerConfig::streamable_http(
            self.server.to_string(),
            self.url.clone(),
            Default::default(),
        );
        let McpTransportConfig::Http(http) = &mut config.transport else {
            return Err(WriteError::Destination);
        };
        if let Some(account) = &self.account {
            http.oauth_account = Some(account.clone());
        } else {
            config.account = Some(McpAccountDeclaration::NoAccount);
        }
        config.access = Some(McpServerAccess::allowing([self.raw_operation.as_str()]));
        config
            .validate_access()
            .map_err(|_| WriteError::Destination)?;
        let identity =
            McpServerIdentity::from_config(&config).map_err(|_| WriteError::Destination)?;
        if identity.expected_account() != self.account.as_deref() {
            return Err(WriteError::Destination);
        }
        Ok(config)
    }

    pub fn matches_account(&self, account: &OperationAccount) -> bool {
        match (&self.account, account) {
            (None, OperationAccount::DeclaredNone) => true,
            (Some(expected), OperationAccount::Selected(actual)) => {
                actual.subject() == expected
                    && url::Url::parse(&self.url)
                        .is_ok_and(|url| url.origin().ascii_serialization() == actual.authority())
            }
            _ => false,
        }
    }
}

/// Untrusted provider description and schema are included in full. Only
/// the operation's live Core definition establishes its current identity.
#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct WriteRouteReview {
    pub destination: WriteDestination,
    pub definition_sha256: ContentDigest,
    pub provider_description: String,
    pub input_schema: Value,
}

pub struct WriteRoute {
    review: WriteRouteReview,
    audience: ToolAudience,
    validator: jsonschema::Validator,
}

impl WriteRoute {
    /// Pass the unique raw definition from the operator-selected service.
    /// Constructing a route performs no I/O and grants no permission.
    pub fn new(destination: WriteDestination, definition: &ToolDef) -> Result<Arc<Self>> {
        destination.config()?;
        if definition.name.as_str() != destination.raw_operation.as_str() {
            return Err(WriteError::Definition);
        }
        let digest = http::definition_digest(definition).map_err(|_| WriteError::Definition)?;
        let validator = jsonschema::validator_for(&definition.input_schema)
            .map_err(|_| WriteError::Definition)?;
        Ok(Arc::new(Self {
            review: WriteRouteReview {
                destination,
                definition_sha256: digest,
                provider_description: definition.description.clone(),
                input_schema: definition.input_schema.clone(),
            },
            audience: definition.audience,
            validator,
        }))
    }

    pub fn destination(&self) -> &WriteDestination {
        &self.review.destination
    }

    pub fn review(&self) -> &WriteRouteReview {
        &self.review
    }

    fn matches(&self, tools: &[Arc<ToolDef>]) -> bool {
        let mut selected = tools
            .iter()
            .filter(|t| t.name.as_str() == self.destination().tool);
        selected.next().is_some_and(|tool| {
            selected.next().is_none()
                && http::definition_digest(tool)
                    .is_ok_and(|pin| pin == self.review.definition_sha256)
        })
    }

    /// Use the same host-owned ID for a step even if its output, selected
    /// route, or session changes. The digest binds the exact offered action.
    pub fn propose(&self, request_id: Id, raw_arguments: &[u8]) -> Result<WriteProposal> {
        if raw_arguments.len() > 16 * 1024 {
            return Err(WriteError::Arguments);
        }
        let arguments = strict_mcpb_json(raw_arguments).map_err(|_| WriteError::Arguments)?;
        if !arguments.is_object()
            || !valid_arguments(&arguments, 0)
            || !self.validator.is_valid(&arguments)
        {
            return Err(WriteError::Arguments);
        }
        let review = WriteReview {
            request_id,
            route: self.review.clone(),
            arguments,
        };
        let bytes = canonical_json(&review).map_err(|_| WriteError::Arguments)?;
        Ok(WriteProposal {
            review,
            digest: ContentDigest::of_bytes(&bytes),
        })
    }
}

// A browser must be able to present each selector and value exactly. Never
// accept caller-supplied protocol metadata, including in nested objects.
fn valid_arguments(value: &Value, depth: usize) -> bool {
    match value {
        Value::Object(map) => {
            depth < 16
                && map
                    .iter()
                    .all(|(key, item)| key != "_meta" && valid_arguments(item, depth + 1))
        }
        Value::Array(items) => {
            depth < 16 && items.iter().all(|item| valid_arguments(item, depth + 1))
        }
        Value::Number(n) => n.as_i64().is_some_and(|n| n.unsigned_abs() < 1 << 53),
        _ => true,
    }
}

#[derive(Clone, Serialize)]
pub struct WriteReview {
    pub request_id: Id,
    #[serde(flatten)]
    pub route: WriteRouteReview,
    pub arguments: Value,
}

#[derive(Clone)]
pub struct WriteProposal {
    review: WriteReview,
    digest: ContentDigest,
}

impl WriteProposal {
    pub fn destination(&self) -> &WriteDestination {
        &self.review.route.destination
    }

    pub fn request_id(&self) -> &Id {
        &self.review.request_id
    }

    pub fn digest(&self) -> &ContentDigest {
        &self.digest
    }

    pub fn review(&self) -> &WriteReview {
        &self.review
    }
}

/// The destination's native grant owner. Recheck the current member and
/// service scope and consume the Core grant for this exact request. Refusal
/// must not send a write. This is independent of operator confirmation.
#[async_trait]
pub trait WriteAuthority: Send + Sync {
    async fn consume(&self, proposal: &WriteProposal) -> Result<()>;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum WriteStatus {
    /// The operator declined the request.
    Rejected,
    /// The host or Core refused the request before sending a call.
    Refused,
    /// A dispatch may be in flight or completed. Never retry automatically.
    Uncertain,
    /// The MCP service returned a non-error result. No independent verification.
    Acknowledged,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WriteReceipt {
    pub request_id: Id,
    pub digest: ContentDigest,
    pub status: WriteStatus,
}

#[cfg(test)]
mod tests;
