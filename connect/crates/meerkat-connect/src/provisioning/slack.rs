//! An account-backed Slack channel read for embedding hosts. Core owns
//! the OAuth client, sign-in and grant. The host owns all operator choices.
#[cfg(all(feature = "agent-host", any(target_os = "linux", target_os = "macos")))]
mod example;
#[cfg(all(feature = "agent-host", any(target_os = "linux", target_os = "macos")))]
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

/// Keep the Slack MCP host out of general-purpose setup, including
/// alternate paths. Only the exact ENDPOINT is valid for the Slack client.
pub fn requires_registration(address: &str) -> bool {
    url::Url::parse(address).is_ok_and(|url| {
        url.host_str()
            .is_some_and(|host| host.trim_end_matches('.') == "mcp.slack.com")
    })
}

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
    server: Id,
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
            server: self.server.clone(),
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
        Self::validated(registration)
    }

    /// Restore settings from a destination the host has already reviewed
    /// and pinned. For a standalone registration file, use [Self::reviewed].
    pub fn from_settings(
        app_id: String,
        client_id: String,
        account: String,
        callback_port: u16,
    ) -> Result<Self, SlackError> {
        Self::validated(Registration {
            app_id,
            client_id,
            account,
            callback_port,
        })
    }

    fn validated(registration: Registration) -> Result<Self, SlackError> {
        let invalid = SlackError::Registration;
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
        Ok(Self {
            registration,
            server: Id::new(SERVER).expect("valid Slack server"),
        })
    }

    /// Bind the reviewed app to the destination's exact MCP server name.
    /// The standalone host uses `slack` by default.
    #[must_use]
    pub fn for_server(self, server: Id) -> Self {
        Self { server, ..self }
    }

    pub fn app_id(&self) -> &str {
        &self.registration.app_id
    }
    pub fn client_id(&self) -> &str {
        &self.registration.client_id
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
        target.server_name() == self.server.as_str()
            && target.server_url() == ENDPOINT
            && target.expected_account() == Some(self.registration.account.as_str())
    }

    /// Check Core's stored client facts without requesting private input.
    /// Only an empty slot returns false. A different profile is an error.
    pub async fn installed(
        &self,
        auth: &HostAuthService,
        target: &McpServerIdentity,
    ) -> Result<bool, SlackError> {
        if !self.matches(target) {
            return Err(SlackError::Mismatch);
        }
        let Some(installed) = auth
            .mcp_client_profile(target)
            .await
            .map_err(|_| SlackError::Profile)?
        else {
            return Ok(false);
        };
        if installed.client_id != self.registration.client_id
            || installed.issuer != ISSUER
            || installed.redirect_uri != self.redirect()
            || installed.resource.as_deref() != Some(ISSUER)
            || installed.auth_method != McpOAuthClientAuthMethod::ClientSecretPost
            || installed.scopes != Some([SCOPE.to_owned()].into())
        {
            return Err(SlackError::Mismatch);
        }
        Ok(true)
    }

    /// Called only after the operator confirms browser login. Core owns the
    /// realm slot, profile, authorization attempt and credential lifecycle.
    pub async fn install(
        &self,
        auth: &HostAuthService,
        target: &McpServerIdentity,
        secret: impl FnOnce() -> Option<McpOAuthClientSecret>,
    ) -> Result<(), SlackError> {
        if self.installed(auth, target).await? {
            return Ok(());
        }
        self.install_new(auth, target, secret().ok_or(SlackError::Secret)?)
            .await
    }

    /// A confirmed initial setup must not report success if another caller
    /// has filled the slot in the meantime. Core owns the atomic insertion.
    pub async fn install_new(
        &self,
        auth: &HostAuthService,
        target: &McpServerIdentity,
        secret: McpOAuthClientSecret,
    ) -> Result<(), SlackError> {
        if !self.matches(target) {
            return Err(SlackError::Mismatch);
        }
        auth.mcp_install_client_profile(target, self.client_profile(|| Some(secret))?)
            .await
            .map_err(|_| SlackError::Profile)
    }

    /// Rotate only the secret of the reviewed, installed client after
    /// operator confirmation. The host must serialize updates to this slot.
    pub async fn replace_secret(
        &self,
        auth: &HostAuthService,
        target: &McpServerIdentity,
        secret: impl FnOnce() -> Option<McpOAuthClientSecret>,
    ) -> Result<(), SlackError> {
        if !self.installed(auth, target).await? {
            return Err(SlackError::Profile);
        }
        auth.mcp_replace_client_profile(target, self.client_profile(secret)?)
            .await
            .map_err(|_| SlackError::Profile)
    }

    fn client_profile(
        &self,
        secret: impl FnOnce() -> Option<McpOAuthClientSecret>,
    ) -> Result<McpOAuthClientProfile, SlackError> {
        Ok(McpOAuthClientProfile::new(
            ISSUER,
            &self.registration.client_id,
            self.redirect(),
            McpOAuthClientAuthMethod::ClientSecretPost,
            secret().ok_or(SlackError::Secret)?,
        )
        .with_resource(ISSUER)
        .with_scopes([SCOPE]))
    }

    /// Construct a candidate for review, with no grant or network effect.
    pub fn offer(&self, channel: &str, limit: u32) -> Result<HttpOffer, SlackError> {
        if !slack_id(channel, 'C') || !(1..=100).contains(&limit) {
            return Err(SlackError::Channel);
        }
        let bytes = toolkit_package::canonical_json(&json!({
            "server":self.server, "operation":OPERATION, "tool":TOOL,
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
    #[test]
    fn reserved_host_is_independent_of_path_and_port() {
        for address in [
            super::ENDPOINT,
            "https://MCP.SLACK.COM./mcp/",
            "https://mcp.slack.com:8443/tools",
        ] {
            assert!(super::requires_registration(address));
        }
        for address in [
            "https://docs.slack.dev/",
            "https://mcp.slack.com.example.org/mcp",
            "https://example.org/mcp.slack.com",
        ] {
            assert!(!super::requires_registration(address));
        }
    }

    use super::*;

    pub(super) fn reviewed_app(client_id: &str) -> SlackApp {
        let bytes = serde_json::to_vec(&json!({
            "app_id":"ATEAM", "client_id":client_id, "account":"T1:U1", "callback_port":3118
        }))
        .unwrap();
        SlackApp::reviewed(&bytes, &ContentDigest::of_bytes(&bytes)).unwrap()
    }

    #[test]
    fn destination_settings_share_registration_checks_and_files_still_require_pins() {
        for (app, client, account, port, valid) in [
            ("ATEAM", "123.456", "T1:U1", 3118, true),
            ("TTEAM", "123.456", "T1:U1", 3118, false),
            ("ATEAM", "123 456", "T1:U1", 3118, false),
            ("ATEAM", "123.456", "T1:B1", 3118, false),
            ("ATEAM", "123.456", "T1:U1", 80, false),
        ] {
            let bytes = serde_json::to_vec(&json!({
                "app_id":app, "client_id":client, "account":account, "callback_port":port
            }))
            .unwrap();
            let pin = ContentDigest::of_bytes(&bytes);
            assert_eq!(SlackApp::reviewed(&bytes, &pin).is_ok(), valid);
            assert!(SlackApp::reviewed(&bytes, &ContentDigest::of_bytes(b"other")).is_err());
            assert_eq!(
                SlackApp::from_settings(app.into(), client.into(), account.into(), port).is_ok(),
                valid
            );
        }
    }

    #[test]
    fn server_selection_binds_setup_offer_and_account_strategy() {
        use meerkat::{McpOAuthCeremonyContext, OidcUserInfoAccountStrategy};
        use meerkat_auth_core::connector_oauth::AccountSelection;

        let app = reviewed_app("123.456");
        let standalone = app.offer("C1", 5).unwrap();
        assert_eq!(standalone.offer().server.as_str(), "slack");
        assert_eq!(app.setup().server, standalone.offer().server);
        let server = Id::new("connect-2").unwrap();
        let app = Arc::new(app.for_server(server.clone()));
        let route = app.offer("C1", 5).unwrap();
        assert_eq!(app.setup().server, server);
        assert_eq!(route.offer().server, server);
        assert_ne!(route.offer().manifest, standalone.offer().manifest);
        assert!(route.public_arguments() == standalone.public_arguments());
        let strategy = app.account_strategy(Arc::new(OidcUserInfoAccountStrategy::new()));
        let context = McpOAuthCeremonyContext {
            issuer: ISSUER,
            resource: ISSUER,
            client: "123.456",
            redirect_uri: &app.redirect(),
            account: &AccountSelection::Known(app.account().into()),
        };
        let accepts = |offer: &HttpOffer| {
            strategy
                .descriptor(offer.selected_read().unwrap().identity(), &context)
                .is_ok()
        };
        assert!(accepts(&route));
        assert!(!accepts(&standalone));
    }

    #[tokio::test]
    async fn restored_client_must_match_and_never_requests_private_input() {
        use meerkat::TokenStoreBackend;
        use meerkat_runtime::MeerkatMachine;

        let dir = tempfile::tempdir().unwrap();
        let open = || {
            let backend = TokenStoreBackend::File {
                root: dir.path().join("mcp-accounts"),
            };
            HostAuthService::new(
                backend.open_with_refresh_authority().unwrap(),
                MeerkatMachine::ephemeral().provider_auth_runtime_authority(),
            )
            .with_mcp_realm(meerkat_core::mob_realm_id("launch-brief").unwrap())
        };
        let app = |client| reviewed_app(client).for_server(Id::new("connect-2").unwrap());
        let reviewed = app("123.456");
        let route = reviewed.offer("C1", 5).unwrap();
        let target = route.selected_read().unwrap().identity();
        let auth = open();
        assert!(!reviewed.installed(&auth, target).await.unwrap());
        reviewed
            .install(&auth, target, || {
                Some(McpOAuthClientSecret::new("synthetic"))
            })
            .await
            .unwrap();
        drop(auth);

        let auth = open();
        assert!(reviewed.installed(&auth, target).await.unwrap());
        let unexpected =
            || -> Option<McpOAuthClientSecret> { panic!("unexpected private input request") };
        reviewed.install(&auth, target, unexpected).await.unwrap();
        for other in [app("789.012"), reviewed_app("123.456")] {
            assert!(matches!(
                other.installed(&auth, target).await,
                Err(SlackError::Mismatch)
            ));
            assert!(matches!(
                other.install(&auth, target, unexpected).await,
                Err(SlackError::Mismatch)
            ));
        }
        assert!(auth.mcp_status(target).await.unwrap().account_id.is_none());
    }

    fn rotation_owner() -> HostAuthService {
        HostAuthService::new(
            meerkat::TokenStoreBackend::Ephemeral
                .open_with_refresh_authority()
                .unwrap(),
            meerkat_runtime::MeerkatMachine::ephemeral().provider_auth_runtime_authority(),
        )
        .with_mcp_realm(meerkat_core::mob_realm_id("launch-brief").unwrap())
    }

    #[tokio::test]
    async fn rotation_refuses_missing_or_mismatched_clients_before_private_input() {
        let auth = rotation_owner();
        let app = reviewed_app("123.456");
        let route = app.offer("C1", 5).unwrap();
        let target = route.selected_read().unwrap().identity();
        let unexpected =
            || -> Option<McpOAuthClientSecret> { panic!("unexpected private input request") };
        assert!(matches!(
            app.replace_secret(&auth, target, unexpected).await,
            Err(SlackError::Profile)
        ));
        app.install(&auth, target, || {
            Some(McpOAuthClientSecret::new("original"))
        })
        .await
        .unwrap();
        assert!(matches!(
            app.install_new(&auth, target, McpOAuthClientSecret::new("different"))
                .await,
            Err(SlackError::Profile)
        ));
        let other = reviewed_app("789.012");
        assert!(matches!(
            other.replace_secret(&auth, target, unexpected).await,
            Err(SlackError::Mismatch)
        ));
        assert!(app.installed(&auth, target).await.unwrap());
    }

    #[tokio::test]
    async fn rotation_uses_core_and_preserves_the_installed_client_facts() {
        let auth = rotation_owner();
        let app = reviewed_app("123.456").for_server(Id::new("connect-2").unwrap());
        let route = app.offer("C1", 5).unwrap();
        let target = route.selected_read().unwrap().identity();
        app.install(&auth, target, || {
            Some(McpOAuthClientSecret::new("original"))
        })
        .await
        .unwrap();
        let before = auth.mcp_client_profile(target).await.unwrap().unwrap();
        assert!(matches!(
            app.replace_secret(&auth, target, || None).await,
            Err(SlackError::Secret)
        ));
        assert!(matches!(
            app.replace_secret(&auth, target, || Some(McpOAuthClientSecret::new("")))
                .await,
            Err(SlackError::Profile)
        ));
        app.replace_secret(&auth, target, || {
            Some(McpOAuthClientSecret::new("replacement"))
        })
        .await
        .unwrap();
        assert_eq!(
            auth.mcp_client_profile(target).await.unwrap().unwrap(),
            before
        );
        assert!(auth.mcp_status(target).await.unwrap().account_id.is_none());
    }

    #[cfg(feature = "agent-host")]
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

    #[cfg(feature = "agent-host")]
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
