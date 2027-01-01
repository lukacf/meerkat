//! Offer an independently reviewed HTTP read to one agent.
//! The host reviews the service, its account, resource and effect. Core owns
//! sign-in, session grants and transport. A catalog entry grants no access.

use super::{Catalog, Connector, ContentDigest, DeclaredEffect, Id};
use crate::{
    embedded::ServiceAccess,
    fixed_http_read::{FixedHttpRead, PublicReadArguments},
};
use meerkat_core::{
    McpServerConfig,
    mcp_config::{McpServerAccess, McpTransportConfig},
};
use serde::{Deserialize, Serialize};
use std::{sync::Arc, time::Duration};

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Descriptor {
    server: Id,
    operation: Id,
    tool: String,
    url: String,
    account: Option<String>,
    resource: Id,
    purpose: Id,
    public_arguments: PublicReadArguments,
    description: String,
}

#[derive(Debug, thiserror::Error)]
pub enum HttpOfferError {
    #[error("Expected a reviewed HTTP read of at most 64 KiB matching the host's SHA-256")]
    Pin,
    #[error("Could not enumerate the reviewed public server and close the inspection connection")]
    Inspection,
    #[error("The public tool definition changed. Stop and review the service profile again.")]
    ProfileChanged,
    #[error("Expected one matching public operation and a bounded input schema")]
    Operation,
    #[error("Fixed arguments do not match the inspected input schema")]
    Arguments,
    #[error(
        "The public description and fixed arguments together exceed the catalog description limit of {} bytes",
        Catalog::MAX_DESCRIPTION_BYTES
    )]
    Description,
    #[error("Expected a strict HTTP read object with one operation and explicit public arguments")]
    Document,
    #[error(
        "Expected a canonical HTTPS endpoint or a loopback HTTP fixture without credentials, query or fragment"
    )]
    Endpoint,
    #[error("Invalid HTTP read account, scope or public connector declaration")]
    Read,
}

pub(crate) fn endpoint(value: &str) -> Result<(), HttpOfferError> {
    let url = url::Url::parse(value).map_err(|_| HttpOfferError::Endpoint)?;
    let fixture =
        url.scheme() == "http" && url.host_str() == Some("127.0.0.1") && url.port().is_some();
    if !(url.scheme() == "https" || fixture)
        || url.host().is_none()
        || url.port() == Some(0)
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
        || url.as_str() != value
    {
        return Err(HttpOfferError::Endpoint);
    }
    Ok(())
}

/// Immutable pair of the discoverable offer and its dedicated call policy.
/// The endpoint and expected subject stay on the host. Only use public data in
/// the description, names and arguments, which are visible before approval.
pub struct HttpOffer {
    offer: Connector,
    read: Arc<FixedHttpRead>,
    definition: Option<ContentDigest>,
}

impl HttpOffer {
    pub const MAX_REVIEW_BYTES: usize = 64 * 1024;
    const DURATION_MS: u64 = 600_000;

    /// Use the exact bytes and digest from the trusted operator review.
    /// Never derive the account or route from agent or team input. Confirm
    /// that the service enforces a read-only scope for the given resource.
    /// Install this offer's call policy on the session before attachment.
    pub fn reviewed(bytes: &[u8], expected: &ContentDigest) -> Result<Self, HttpOfferError> {
        if bytes.len() > Self::MAX_REVIEW_BYTES || ContentDigest::of_bytes(bytes) != *expected {
            return Err(HttpOfferError::Pin);
        }
        let object =
            toolkit_package::strict_mcpb_json(bytes).map_err(|_| HttpOfferError::Document)?;
        if !object.is_object() {
            return Err(HttpOfferError::Document);
        }
        let input: Descriptor =
            serde_json::from_value(object).map_err(|_| HttpOfferError::Document)?;
        if input.account.is_none() {
            return Err(HttpOfferError::Read);
        }
        Self::from_descriptor(input, expected.clone(), None)
    }

    /// Render the exact model-visible description before the operator accepts a draft.
    pub fn read_description(
        description: &str,
        arguments: &PublicReadArguments,
    ) -> Result<String, HttpOfferError> {
        let arguments = serde_json::to_string(arguments).map_err(|_| HttpOfferError::Document)?;
        let text = format!("{description} Use exactly these arguments {arguments}");
        if text.len() > Catalog::MAX_DESCRIPTION_BYTES {
            return Err(HttpOfferError::Description);
        }
        Ok(text)
    }

    fn from_descriptor(
        input: Descriptor,
        manifest: ContentDigest,
        definition: Option<ContentDigest>,
    ) -> Result<Self, HttpOfferError> {
        endpoint(&input.url)?;
        if input.description.trim().is_empty() {
            return Err(HttpOfferError::Read);
        }
        let offer = Connector {
            manifest,
            server: input.server,
            operation: input.operation,
            tool: input.tool,
            effect: DeclaredEffect::Read,
            description: Self::read_description(&input.description, &input.public_arguments)?,
            duration_ms: Self::DURATION_MS,
        };
        Catalog::new(vec![offer.clone()]).map_err(|_| HttpOfferError::Read)?;

        let mut server = McpServerConfig::streamable_http(
            offer.server.to_string(),
            input.url,
            Default::default(),
        );
        let McpTransportConfig::Http(http) = &mut server.transport else {
            return Err(HttpOfferError::Read);
        };
        http.oauth_account = input.account;
        let reviewed = match (&definition, &http.oauth_account) {
            (Some(_), None) => {
                server.account = Some(meerkat_core::McpAccountDeclaration::NoAccount);
                FixedHttpRead::public
            }
            (None, Some(_)) => FixedHttpRead::reviewed,
            _ => return Err(HttpOfferError::Read),
        };
        server.access = Some(McpServerAccess::allowing([offer.operation.as_str()]));
        server
            .tool_names
            .insert(offer.operation.to_string(), offer.tool.clone());
        let read = reviewed(
            server,
            ServiceAccess {
                operation: offer.operation.clone(),
                resource: input.resource,
            },
            input.purpose,
            Duration::from_millis(offer.duration_ms),
        )
        .map_err(|_| HttpOfferError::Read)?
        .with_public_arguments(input.public_arguments);
        Ok(Self {
            offer,
            read: Arc::new(read),
            definition,
        })
    }

    pub fn offer(&self) -> &Connector {
        &self.offer
    }

    #[cfg(any(
        test,
        all(
            feature = "agent-host",
            any(target_os = "linux", target_os = "macos", windows)
        )
    ))]
    pub(super) fn read(&self) -> &FixedHttpRead {
        &self.read
    }

    /// Account-free routes are usable only through the dedicated router.
    pub fn selected_read(&self) -> Option<&FixedHttpRead> {
        self.account().map(|_| self.read.as_ref())
    }

    pub fn request(&self) -> crate::embedded::McpRead {
        self.read.request()
    }

    pub fn public_arguments(&self) -> &PublicReadArguments {
        self.read.public_arguments()
    }

    pub fn url(&self) -> &str {
        self.read.identity().server_url()
    }

    pub fn account(&self) -> Option<&str> {
        self.read.identity().expected_account()
    }

    /// Public reads must still have this definition when attached.
    #[cfg(any(
        test,
        all(
            feature = "agent-host",
            any(target_os = "linux", target_os = "macos", windows)
        )
    ))]
    pub(super) fn matches_definition(&self, tool: &meerkat_core::ToolDef) -> bool {
        self.definition.as_ref().is_none_or(|expected| {
            public::definition_digest(tool)
                .as_ref()
                .is_ok_and(|digest| digest == expected)
        })
    }

    pub fn definition_digest(&self) -> Option<&ContentDigest> {
        self.definition.as_ref()
    }
}

mod profile;
pub use profile::PublicReadProfile;
#[cfg(feature = "meta-host")]
mod search;
#[cfg(feature = "meta-host")]
pub use search::PublicSearch;
mod public;
#[cfg(feature = "remote-mcpb")]
pub(super) use public::definition_digest;
pub use public::{PublicInspection, PublicInventory, PublicResultLimit};

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    fn descriptor() -> Value {
        json!({
            "server":"slack","operation":"echo","tool":"slack_channel_history",
            "url":"https://service.example.org/mcp","account":"private-subject",
            "resource":"launch","purpose":"channel-report",
            "public_arguments":{"channel":"launch"},"description":"Slack launch numbers"
        })
    }

    fn review(input: &Value) -> Result<HttpOffer, HttpOfferError> {
        let bytes = serde_json::to_vec(input).unwrap();
        HttpOffer::reviewed(&bytes, &ContentDigest::of_bytes(&bytes))
    }

    #[test]
    fn exact_call_scope_and_account_stay_bound_to_the_review() {
        let value = descriptor();
        let route = review(&value).unwrap();
        let offer = route.offer();
        let request = route.read().request();
        assert_eq!(route.url(), "https://service.example.org/mcp");
        assert_eq!(route.account(), Some("private-subject"));
        assert_eq!(request.target(), offer.target());
        assert_eq!(request.duration, Duration::from_secs(600));
        assert_eq!(offer.duration_ms, 600_000);
        assert_eq!(offer.effect, DeclaredEffect::Read);
        assert_eq!(request.access.operation.as_str(), "echo");
        assert_eq!(request.access.resource.as_str(), "launch");
        assert_eq!(request.purpose.as_str(), "channel-report");
        assert_eq!(
            route.read().server().access,
            Some(McpServerAccess::allowing(["echo"]))
        );
        assert_eq!(
            serde_json::to_value(route.read().public_arguments()).unwrap(),
            value["public_arguments"]
        );
        assert!(offer.description.contains(r#"{"channel":"launch"}"#));
        for public in [offer.reason(), serde_json::to_string(offer).unwrap()] {
            assert!(!public.contains(route.url()) && !public.contains(route.account().unwrap()));
        }
        for (key, replacement) in [
            ("url", json!("https://other.example.org/mcp")),
            ("account", json!("different-subject")),
            ("purpose", json!("summary")),
            ("resource", json!("other")),
            ("public_arguments", json!({"channel":"other"})),
        ] {
            let mut changed = value.clone();
            changed[key] = replacement;
            let updated = review(&changed).unwrap();
            assert_ne!(offer.id(), updated.offer().id());
            assert_ne!(offer.reason(), updated.offer().reason());
        }
    }

    #[test]
    fn endpoint_is_exact_and_contains_no_private_parameters() {
        let mut value = descriptor();
        value["url"] = json!("http://127.0.0.1:8711/mcp");
        review(&value).unwrap();
        for url in [
            "http://service.example.org/mcp",
            "http://localhost:8181/mcp",
            "http://127.0.0.1/mcp",
            "http://127.0.0.2:8181/mcp",
            "http://127.1:8181/mcp",
            "http://127.0.0.1:0/mcp",
            "https://private@example.org/mcp",
            "https://u:private@example.org/mcp",
            "https://example.org/mcp?",
            "https://example.org/mcp?private",
            "https://example.org/mcp#private",
            "https://example.org/a/../mcp",
        ] {
            value["url"] = json!(url);
            assert!(
                matches!(review(&value), Err(HttpOfferError::Endpoint)),
                "{url}"
            );
        }
    }

    #[test]
    fn rejects_changed_bytes_duplicate_keys_and_ambiguous_or_unscoped_input() {
        let raw = descriptor().to_string();
        let pin = ContentDigest::of_bytes(raw.as_bytes());
        let changed = format!("{raw} ");
        assert!(matches!(
            HttpOffer::reviewed(changed.as_bytes(), &pin),
            Err(HttpOfferError::Pin)
        ));
        let oversized = vec![b' '; HttpOffer::MAX_REVIEW_BYTES + 1];
        assert!(matches!(
            HttpOffer::reviewed(&oversized, &ContentDigest::of_bytes(&oversized)),
            Err(HttpOfferError::Pin)
        ));
        for invalid in [
            raw.replacen('{', r#"{"\u0073erver":"alternate","#, 1),
            raw.replace(
                r#""channel":"launch""#,
                r#""channel":"other","\u0063hannel":"launch""#,
            ),
            "[]".to_owned(),
        ] {
            let bytes = invalid.as_bytes();
            assert!(matches!(
                HttpOffer::reviewed(bytes, &ContentDigest::of_bytes(bytes)),
                Err(HttpOfferError::Document)
            ));
        }
        for (key, replacement) in [
            ("headers", json!({"Authorization":"private"})),
            ("account", json!("")),
            ("tool", json!("request_connector")),
            ("description", json!(" ")),
            ("operation", json!(["echo", "other"])),
            ("effect", json!("write")),
            ("public_arguments", Value::Null),
            ("public_arguments", json!({"channel":"not an identifier"})),
        ] {
            let mut value = descriptor();
            value[key] = replacement;
            assert!(review(&value).is_err(), "{key}");
        }
        for key in descriptor().as_object().unwrap().keys() {
            let mut value = descriptor();
            value.as_object_mut().unwrap().remove(key);
            assert!(review(&value).is_err(), "missing {key}");
        }
    }
}
