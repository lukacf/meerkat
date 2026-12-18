//! An account-backed Slack channel read for embedding hosts. Core owns
//! the OAuth client, sign-in and grant. The host owns all operator choices.
mod example;
pub use example::{publisher_example, publisher_reference};
mod identity;
use super::{
    ContentDigest, Id,
    http::HttpOffer,
    proposal::{LocalSetup, Proposal},
};
use meerkat::{
    HostAuthService, McpOAuthAccountStrategy, McpOAuthClientAuthMethod, McpOAuthClientProfile,
    McpOAuthClientSecret, McpServerIdentity,
};
use serde::Deserialize;
use serde_json::json;
use std::sync::{Arc, OnceLock};

#[derive(Clone, Copy, Debug, thiserror::Error)]
pub enum SlackError {
    #[error("Expected a valid Slack app registration matching the review digest")]
    Registration,
    #[error("Choose a public Slack channel ID and a limit from 1 to 100")]
    Channel,
    #[error("The registered Slack app does not match this account or client")]
    Mismatch,
    #[error("The host did not supply the registered client secret")]
    Secret,
    #[error("Core could not confirm the registered Slack client profile")]
    Profile,
}

pub const ENDPOINT: &str = "https://mcp.slack.com/mcp";
const ISSUER: &str = "https://mcp.slack.com";
pub const OPERATION: &str = "slack_read_channel";
pub const SCOPE: &str = "channels:history";
const REFERENCE: &str = "https://docs.slack.dev/ai/slack-mcp-server/";
const SERVER: &str = "slack";
const TOOL: &str = "slack_channel_history";
const DESCRIPTION: &str = "Read a single page of recent public Slack channel messages. This may omit older messages and thread replies.";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Registration {
    app_id: String,
    client_id: String,
    account: String,
    callback_port: u16,
}

/// Non-secret, host-reviewed app registration for one workspace user.
pub struct SlackApp {
    registration: Registration,
}

/// One reviewed app and its host-side settings, published together. Core's
/// account strategy reads only the immutable profile. The host can use the
/// settings to locate private input after separate login confirmation.
pub struct SlackRegistration<T = ()> {
    pub profile: Arc<SlackApp>,
    pub settings: T,
}

impl From<Arc<SlackApp>> for SlackRegistration {
    fn from(profile: Arc<SlackApp>) -> Self {
        Self {
            profile,
            settings: (),
        }
    }
}

fn slack_id(value: &str, prefix: char) -> bool {
    (2..=64).contains(&value.len())
        && value.starts_with(prefix)
        && value
            .bytes()
            .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit())
}

fn channel_read(proposal: &Proposal) -> bool {
    proposal.operation == OPERATION && proposal.bundle.is_none() && proposal.public_read.is_none()
}

/// Classify a citation for operator review. Never selects an app or scope.
pub fn suggestion(proposal: &Proposal) -> bool {
    channel_read(proposal)
        && (proposal.source == REFERENCE || proposal.source == REFERENCE.trim_end_matches('/'))
}

/// Help the agent correct a citation. This never rewrites a submitted proposal.
pub fn review_reference(proposal: &Proposal) -> Option<&'static str> {
    (channel_read(proposal) && !suggestion(proposal)).then_some(REFERENCE)
}

/// The host understands this operation, but still needs app registration
/// and independent verification. Never treat the lead as search evidence.
pub fn research_lead() -> LocalSetup {
    LocalSetup {
        requires_registration: true,
        provider: Id::new("Slack").expect("valid publisher"),
        source: REFERENCE.into(),
        operation: Id::new(OPERATION).expect("valid Slack operation"),
        description: format!("Account sign-in required for channel history. {DESCRIPTION}"),
        server: Id::new(SERVER).expect("valid Slack server"),
        tool: TOOL.into(),
    }
}

impl SlackApp {
    /// A registered host can invite a request for channel history before
    /// choosing a channel. No workspace, account or client data is exposed.
    pub fn setup(&self) -> LocalSetup {
        LocalSetup {
            requires_registration: false,
            ..research_lead()
        }
    }

    /// Validate operator-supplied metadata against a separate review pin.
    pub fn reviewed(bytes: &[u8], pin: &ContentDigest) -> Result<Self, SlackError> {
        if bytes.len() > 4096 || ContentDigest::of_bytes(bytes) != *pin {
            return Err(SlackError::Registration);
        }
        let invalid = SlackError::Registration;
        let value = toolkit_package::strict_mcpb_json(bytes).map_err(|_| invalid)?;
        if !value.is_object() {
            return Err(invalid);
        }
        let registration: Registration = serde_json::from_value(value).map_err(|_| invalid)?;
        let (team, user) = registration.account.split_once(':').ok_or(invalid)?;
        if !slack_id(&registration.app_id, 'A')
            || !slack_id(team, 'T')
            || !(slack_id(user, 'U') || slack_id(user, 'W'))
            || matches!(registration.callback_port, 0 | 80)
            || !(1..=128).contains(&registration.client_id.len())
            || !registration
                .client_id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
        {
            return Err(invalid);
        }
        Ok(Self { registration })
    }

    pub fn app_id(&self) -> &str {
        &self.registration.app_id
    }
    pub fn account(&self) -> &str {
        &self.registration.account
    }
    pub fn redirect(&self) -> String {
        format!(
            "http://127.0.0.1:{}{}",
            self.registration.callback_port,
            meerkat::MCP_OAUTH_CALLBACK_PATH
        )
    }

    /// Compose with the host's account strategy for unrelated issuers.
    /// Use the result on the same HostAuthService as the MCP resolver.
    pub fn account_strategy(
        self: &Arc<Self>,
        ordinary: Arc<dyn McpOAuthAccountStrategy>,
    ) -> Arc<dyn McpOAuthAccountStrategy> {
        Self::deferred_account_strategy(
            Arc::new(OnceLock::from(SlackRegistration::from(self.clone()))),
            ordinary,
        )
    }

    /// Bind the strategy before creating the session resolver. A host can
    /// supply a reviewed registration exactly once between turns. Until then
    /// Slack account checks fail closed. Other issuers use the ordinary strategy.
    pub fn deferred_account_strategy<T: Send + Sync + 'static>(
        registration: Arc<OnceLock<SlackRegistration<T>>>,
        ordinary: Arc<dyn McpOAuthAccountStrategy>,
    ) -> Arc<dyn McpOAuthAccountStrategy> {
        Arc::new(identity::Strategy::new(registration, ordinary))
    }

    fn matches(&self, target: &McpServerIdentity) -> bool {
        target.server_name() == SERVER
            && target.server_url() == ENDPOINT
            && target.expected_account() == Some(self.registration.account.as_str())
    }

    /// Called only after the operator confirms browser login. Core owns the
    /// realm slot, profile, authorization attempt and credential lifecycle.
    pub async fn install(
        &self,
        auth: &HostAuthService,
        target: &McpServerIdentity,
        secret: impl FnOnce() -> Option<McpOAuthClientSecret>,
    ) -> Result<(), SlackError> {
        if !self.matches(target) {
            return Err(SlackError::Mismatch);
        }
        if let Some(installed) = auth
            .mcp_client_profile(target)
            .await
            .map_err(|_| SlackError::Profile)?
        {
            if installed.client_id != self.registration.client_id
                || installed.issuer != ISSUER
                || installed.redirect_uri != self.redirect()
                || installed.resource.as_deref() != Some(ISSUER)
                || installed.auth_method != McpOAuthClientAuthMethod::ClientSecretPost
                || installed.scopes != Some([SCOPE.to_owned()].into())
            {
                return Err(SlackError::Mismatch);
            }
            return Ok(());
        }
        let profile = McpOAuthClientProfile::new(
            ISSUER,
            &self.registration.client_id,
            self.redirect(),
            McpOAuthClientAuthMethod::ClientSecretPost,
            secret().ok_or(SlackError::Secret)?,
        )
        .with_resource(ISSUER)
        .with_scopes([SCOPE]);
        auth.mcp_install_client_profile(target, profile)
            .await
            .map_err(|_| SlackError::Profile)?;
        Ok(())
    }

    /// Construct a candidate for review, with no grant or network effect.
    pub fn offer(&self, channel: &str, limit: u32) -> Result<HttpOffer, SlackError> {
        if !slack_id(channel, 'C') || !(1..=100).contains(&limit) {
            return Err(SlackError::Channel);
        }
        let bytes = toolkit_package::canonical_json(&json!({
            "server":SERVER, "operation":OPERATION, "tool":TOOL,
            "url":ENDPOINT, "account":self.registration.account,
            "resource":channel, "purpose":"channel-history",
            "description":DESCRIPTION,
            "public_arguments":{"channel_id":channel,"limit":limit}
        }))
        .map_err(|_| SlackError::Channel)?;
        HttpOffer::reviewed(&bytes, &ContentDigest::of_bytes(&bytes))
            .map_err(|_| SlackError::Channel)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn direct_reference_requires_both_mentions_and_never_supplies_setup_or_content() {
        use crate::provisioning::research::publisher::{PublisherExample, PublisherReference};
        let example = b"Private page text and `slack_read_channel`";
        let check = |html: &[u8]| {
            let pinned = PublisherExample::checked(
                REFERENCE,
                OPERATION,
                "https://example.org/summarize.md",
                ContentDigest::of_bytes(example),
                example,
            )
            .unwrap();
            PublisherReference::checked(pinned, ENDPOINT, SCOPE, html)
        };
        let html =
            b"untrusted text <span>https://mcp.slack.com/mcp</span><code>channels:history</code>";
        for invalid in [
            &b"<code>channels:history</code>"[..],
            b">https://mcp.slack.com/mcp<",
            b">https://mcp.slack.com/mcp/x< <code>channels:history</code>",
            b">https://mcp.slack.com/mcp< <code>channels:history.extra</code>",
            &[0xff],
            &vec![0; 524289],
        ] {
            assert!(check(invalid).is_none());
        }
        let reference = check(html).unwrap();
        assert!(reference.receipt(REFERENCE, "other").is_none());
        assert!(
            reference
                .receipt("https://elsewhere.example/", OPERATION)
                .is_none()
        );
        let receipt = reference.receipt(REFERENCE, OPERATION).unwrap();
        for bytes in [&html[..], &example[..]] {
            assert!(receipt.contains(ContentDigest::of_bytes(bytes).as_str()));
        }
        let mut response = json!({"candidates":[]});
        let catalog = crate::provisioning::Catalog::default();
        let mut setup = research_lead();
        assert!(LocalSetup::suggest(
            std::slice::from_ref(&setup),
            &catalog,
            "Slack",
            Some(&reference),
            &mut response
        ));
        let data = &response["publisher_reference"];
        assert_eq!(data["operation_mentioned"], OPERATION);
        assert_eq!(data["overview"], REFERENCE);
        assert_eq!(
            data["observed_sha256"],
            ContentDigest::of_bytes(html).as_str()
        );
        assert_eq!(
            data["pinned_sha256"],
            ContentDigest::of_bytes(example).as_str()
        );
        assert!(!response.to_string().contains("untrusted text"));
        assert!(!response.to_string().contains("Private page text"));
        assert_eq!(response["candidates"], json!([]));
        assert!(response.get("local_setup").is_none());
        assert!(response.get("research").is_none());
        setup.operation = Id::new("other").unwrap();
        let mut unrelated = json!({});
        assert!(LocalSetup::suggest(
            &[setup],
            &catalog,
            "Slack",
            Some(&reference),
            &mut unrelated
        ));
        assert!(unrelated.get("publisher_reference").is_none());
    }

    #[test]
    fn no_registration_yields_only_inert_research_metadata() {
        let mut response = json!({"candidates": [], "more": false});
        let setup = research_lead();
        let catalog = crate::provisioning::Catalog::default();
        assert!(LocalSetup::suggest(
            std::slice::from_ref(&setup),
            &catalog,
            "Slack",
            None,
            &mut response
        ));
        assert_eq!(response["research_leads"][0]["source"], REFERENCE);
        assert!(response["research_leads"][0].get("id").is_none());
        for key in [
            "local_setup",
            "research",
            "citations",
            "account",
            "credentials",
        ] {
            assert!(response.get(key).is_none());
        }
        let registered = LocalSetup {
            requires_registration: false,
            ..setup
        };
        let mut response = json!({"candidates": [], "more": false});
        assert!(LocalSetup::suggest(
            &[registered],
            &catalog,
            "Slack",
            None,
            &mut response
        ));
        assert_eq!(response["local_setup"][0]["operation"], OPERATION);
        assert!(response.get("research_leads").is_none());
    }
}
