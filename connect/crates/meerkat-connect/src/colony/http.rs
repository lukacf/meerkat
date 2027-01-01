//! Trusted destination configuration. The portable team and agent messages
//! cannot supply routes, account names, server parameters or login callbacks.
#[cfg(test)]
mod live_tests;
pub(super) mod login;
#[cfg(any(unix, windows))]
mod lookup;
mod prompt;

#[cfg(any(unix, windows))]
pub(super) use lookup::{inputs::fields as input_fields, lookup_account};

use super::{DestinationReads, Id, Result};
use meerkat::{
    HostAuthError, HostAuthService, HostConfinement, HostMcpAuthPhase, McpOAuthBrowserLaunch,
    McpOAuthClientSecret, McpOAuthError, McpOAuthLoopbackBegin, McpServerIdentity,
    OidcUserInfoAccountStrategy, TokenStoreBackend,
};
use meerkat_auth_core::connector_oauth::ConnectorOAuthRefusal;
use meerkat_connect::{
    hosted_read,
    portable::{
        destination::{HttpBinding, SlackSecretSource},
        host::HostReads,
        live::LiveReads,
    },
    provisioning::slack::{self, SlackApp, SlackError, SlackRegistration},
};
use std::{
    path::Path,
    sync::{Arc, OnceLock},
    time::Duration,
};

// Keep the reviewed binding beside the secret source. The Core account
// strategy only sees the immutable profile in this single publication.
struct SlackRoute {
    source: SlackSecretSource,
    binding: HttpBinding,
}

type SlackSlot = Arc<OnceLock<SlackRegistration<SlackRoute>>>;
pub(super) const ACCOUNT_MISMATCH: &str = "Sign-in refused. The account did not match the saved setup. Sign in again with the approved account. For Slack, check the workspace too.";
const SLACK_PROFILE: &str = "Could not verify the reviewed Slack app for this account.";

fn slack_error(error: SlackError) -> &'static str {
    match error {
        SlackError::Secret => "Check the private Slack client file on the destination host.",
        _ => SLACK_PROFILE,
    }
}

#[cfg(any(unix, windows))]
fn slack_secret(path: &Path) -> Option<McpOAuthClientSecret> {
    let mut bytes = super::report::private_bytes(path, 4096)?;
    if bytes.last() == Some(&b'\n') {
        bytes.pop();
        #[cfg(windows)]
        if bytes.last() == Some(&b'\r') {
            bytes.pop();
        }
    }
    Some(McpOAuthClientSecret::new(String::from_utf8(bytes).ok()?))
}

#[cfg(not(any(unix, windows)))]
fn slack_secret(_: &Path) -> Option<McpOAuthClientSecret> {
    None
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum AccountAction {
    Status,
    Login,
    Logout,
    SetSlack,
    ReloadSlack,
}

pub(super) fn candidates() -> Result<Vec<serde_json::Value>> {
    hosted_read::candidates()?
        .into_iter()
        .map(|pin| {
            let endpoint = pin.resolve()?;
            Ok(serde_json::json!({"hosted":pin, "endpoint":endpoint}))
        })
        .collect()
}

/// Only the host thread touches the account service. The member gets the
/// resolver from this same owner. No login link travels over operator RPC.
pub(super) struct Accounts<'a> {
    auth: HostAuthService,
    slack: SlackSlot,
    sources: &'a DestinationReads,
    live: Option<LiveReads>,
    confinement: HostConfinement,
}

pub(super) struct Owner {
    auth: HostAuthService,
    slack: SlackSlot,
    confinement: HostConfinement,
}

impl Owner {
    pub fn for_reads(self, sources: &DestinationReads) -> Accounts<'_> {
        self.for_destination(sources, None)
    }

    pub fn for_destination<'a>(
        self,
        sources: &'a DestinationReads,
        live: Option<&LiveReads>,
    ) -> Accounts<'a> {
        let accounts = Accounts {
            auth: self.auth,
            slack: self.slack,
            confinement: self.confinement,
            sources,
            live: live.cloned(),
        };
        // Replaying a committed Slack read must initialize the same Core
        // strategy before any member can resume, even without opening the UI.
        let _ = accounts.slack_app();
        accounts
    }
}

impl<'a> Accounts<'a> {
    pub fn attach(
        sources: &'a DestinationReads,
        state: Option<&Path>,
        config: &meerkat_core::Config,
    ) -> Result<(HostReads, Option<Self>)> {
        if sources.http_reads().is_empty() {
            return Ok((
                sources.host_reads(None)?.allow_unconfigured_optional(),
                None,
            ));
        }
        let (resolver, owner) = Self::open(sources.project().as_str(), state, config)?;
        let reads = sources
            .host_reads(Some(resolver))?
            .allow_unconfigured_optional();
        Ok((reads, Some(owner.for_reads(sources))))
    }

    pub fn open(
        project: &str,
        state: Option<&Path>,
        config: &meerkat_core::Config,
    ) -> Result<(Arc<dyn meerkat_mcp::McpAuthResolver>, Owner)> {
        let confinement =
            HostConfinement::resolve(&config.confinement, Some(&std::env::current_dir()?))?;
        let backend = match state {
            None => TokenStoreBackend::Ephemeral,
            Some(dir) => {
                let root = dir.join("mcp-accounts");
                #[cfg(windows)]
                {
                    // Core's Windows file store inherits its parent ACL. Verify
                    // the selected generation and the store before attaching.
                    use forge_windows::storage::{create_private_dir, verify_private_dir};
                    verify_private_dir(dir)?;
                    if let Err(error) = create_private_dir(&root)
                        && error.kind() != std::io::ErrorKind::AlreadyExists
                    {
                        return Err(error.into());
                    }
                    verify_private_dir(&root)?;
                }
                TokenStoreBackend::File { root }
            }
        };
        let slack = Arc::new(OnceLock::new());
        let auth = HostAuthService::new(
            backend.open_with_refresh_authority()?,
            meerkat_runtime::MeerkatMachine::ephemeral().provider_auth_runtime_authority(),
        )
        .with_mcp_realm(meerkat_core::mob_realm_id(project)?)
        .with_mcp_account_strategy(SlackApp::deferred_account_strategy(
            slack.clone(),
            Arc::new(OidcUserInfoAccountStrategy::new()),
        ));
        let resolver = Arc::new(auth.mcp_oauth_authority()?);
        Ok((
            resolver,
            Owner {
                auth,
                slack,
                confinement,
            },
        ))
    }

    pub async fn command(&self, server: &Id, action: AccountAction) -> &'static str {
        self.try_command(server, action)
            .await
            .unwrap_or_else(|message| message)
    }

    pub(super) async fn phase(
        &self,
        server: &Id,
    ) -> std::result::Result<HostMcpAuthPhase, &'static str> {
        Ok(self.status(server).await?.phase)
    }

    // Look up the host's immutable binding on every operation. A pending
    // browser review has no entry here and cannot select an account.
    fn binding(&self, server: &Id) -> Option<HttpBinding> {
        self.sources
            .http_reads()
            .get(server)
            .cloned()
            .or_else(|| self.live.as_ref()?.http_read(server).as_deref().cloned())
    }

    // The operator may explicitly select an optional account for a new
    // reviewed write. Never use the resolver for an account-free endpoint.
    #[cfg(any(unix, windows))]
    pub(super) fn write_resolver(&self) -> Option<Arc<dyn meerkat_mcp::McpAuthResolver>> {
        Some(Arc::new(self.auth.mcp_oauth_authority().ok()?))
    }

    pub(super) fn target(
        &self,
        server: &Id,
    ) -> std::result::Result<McpServerIdentity, &'static str> {
        self.binding(server)
            .map(|binding| binding.read.identity().clone())
            .ok_or("Unknown HTTP route.")
    }

    // An empty slot stays available for the first approved live Slack
    // registration. A preview never publishes a profile or opens a secret.
    fn slack_app(&self) -> Option<&SlackRegistration<SlackRoute>> {
        if let Some(app) = self.slack.get() {
            return Some(app);
        }
        let registration = self
            .sources
            .slack_registration()
            .or_else(|| self.live.as_ref()?.slack_registration())?;
        let binding = self.binding(&registration.profile.setup().server)?;
        Some(self.slack.get_or_init(|| SlackRegistration {
            profile: registration.profile,
            settings: SlackRoute {
                source: registration.settings,
                binding,
            },
        }))
    }

    // Use the exact saved route used for sign-in. Never expose the account
    // subject or a path that may identify a private tenant to the browser.
    pub(super) fn origin(&self, server: &Id) -> Result<String> {
        Ok(url::Url::parse(self.target(server)?.server_url())?
            .origin()
            .ascii_serialization())
    }

    // Both startup and optional reads use the same validated destination.
    // This describes the configured limit, never login or grant status.
    pub(super) fn slack_page(&self) -> Option<(&str, u64)> {
        let binding = &self.slack_app()?.settings.binding;
        let limit = binding
            .read
            .public_arguments()
            .as_map()
            .get("limit")?
            .as_u64()?;
        Some((binding.member.as_str(), limit))
    }

    pub(super) fn slack_prompt(&self, server: &Id) -> bool {
        let Some(app) = self.slack_app() else {
            return false;
        };
        matches!(app.settings.source, SlackSecretSource::BrowserPrompt)
            && self.target(server).is_ok_and(|target| {
                target.server_url() == slack::ENDPOINT
                    && target.server_name() == app.profile.setup().server.as_str()
                    && target.expected_account() == Some(app.profile.account())
            })
    }

    pub(super) async fn can_set_slack(
        &self,
        server: &Id,
    ) -> std::result::Result<bool, &'static str> {
        Ok(self.slack_prompt(server) && !self.slack_installed(&self.target(server)?).await?)
    }

    pub(super) async fn can_reload_slack(
        &self,
        server: &Id,
    ) -> std::result::Result<bool, &'static str> {
        let target = &self.target(server)?;
        if target.server_url() != slack::ENDPOINT {
            return Ok(false);
        }
        self.slack_installed(target).await
    }

    async fn slack_installed(
        &self,
        target: &McpServerIdentity,
    ) -> std::result::Result<bool, &'static str> {
        let app = self.slack_app().ok_or(SLACK_PROFILE)?;
        app.profile
            .installed(&self.auth, target)
            .await
            .map_err(slack_error)
    }

    pub(super) async fn status(
        &self,
        server: &Id,
    ) -> std::result::Result<meerkat::HostMcpAuthStatus, &'static str> {
        let target = &self.target(server)?;
        let status = self
            .auth
            .mcp_status(target)
            .await
            .map_err(|_| "Account status unavailable.")?;
        if target.server_url() == slack::ENDPOINT {
            let installed = self.slack_installed(target).await?;
            if !installed && status.phase == HostMcpAuthPhase::Authorized {
                return Err(SLACK_PROFILE);
            }
        }
        Ok(status)
    }

    async fn prepare_login(
        &self,
        target: &McpServerIdentity,
    ) -> std::result::Result<(), &'static str> {
        if target.server_url() == slack::ENDPOINT {
            let app = self.slack_app().ok_or(SLACK_PROFILE)?;
            match &app.settings.source {
                SlackSecretSource::File(path) => app
                    .profile
                    .install(&self.auth, target, || slack_secret(path))
                    .await
                    .map_err(slack_error)?,
                SlackSecretSource::BrowserPrompt => {
                    if !self.slack_installed(target).await? {
                        return Err("Choose Set Slack secret before signing in.");
                    }
                }
            }
        }
        Ok(())
    }

    async fn prompt_slack(
        &self,
        server: &Id,
        replacing: bool,
        request: impl Future<Output = std::result::Result<McpOAuthClientSecret, &'static str>>,
    ) -> std::result::Result<(), &'static str> {
        let target = &self.target(server)?;
        let app = self.slack_app().ok_or(SLACK_PROFILE)?;
        if !self.slack_prompt(server) || self.slack_installed(target).await? != replacing {
            return Err(SLACK_PROFILE);
        }
        // A prompt can outlive the reviewed state. A stale set must never
        // become a replacement, nor can a reload create a missing client.
        let secret = request.await?;
        if self.slack_installed(target).await? != replacing {
            return Err("The Slack client changed. Review the account again.");
        }
        if replacing {
            app.profile
                .replace_secret(&self.auth, target, || Some(secret))
                .await
        } else {
            app.profile.install_new(&self.auth, target, secret).await
        }
        .map_err(slack_error)
    }

    // The browser can request a fresh check for one already approved
    // startup source. Never begin login here or retain a readiness flag.
    pub(super) async fn verify_inputs(&self, server: &Id) -> &'static str {
        if !self.sources.startup_servers().contains(server)
            || !matches!(self.phase(server).await, Ok(HostMcpAuthPhase::Authorized))
        {
            return "Check the required account and sign in before checking service inputs.";
        }
        let Ok(resolver) = self.auth.mcp_oauth_authority() else {
            return "The host could not check this account. Check account status before retrying.";
        };
        match self
            .sources
            .verify_startup_server(
                server,
                Arc::new(resolver),
                &meerkat_mcp::HttpEgressProfile::trusted_host(),
            )
            .await
        {
            Ok(()) => {
                "The current tool list matches the approved operation and inputs. No tool ran. Deployment checks again."
            }
            Err(_) => {
                "Could not confirm the approved operation and inputs. Check the service, account and current input requirements before deploying."
            }
        }
    }

    fn optional_binding(&self, server: &Id) -> Option<HttpBinding> {
        self.binding(server)
            .filter(|_| !self.sources.startup_servers().contains(server))
    }

    pub(super) fn optional_account(&self, server: &Id) -> bool {
        self.optional_binding(server).is_some()
    }

    // Only the registered optional read can underpin a separate, one-shot
    // operator collection. A generic MCP route with the same URL is insufficient.
    pub(super) fn slack_history_binding(&self, server: &Id) -> Option<HttpBinding> {
        let app = self.slack_app()?;
        let binding = self.optional_binding(server)?;
        (Arc::ptr_eq(&binding.read, &app.settings.binding.read)
            && binding.read.identity().expected_account() == Some(app.profile.account()))
        .then_some(binding)
    }

    pub(super) fn slack_history_resolver(
        &self,
        server: &Id,
    ) -> Option<Arc<dyn meerkat_mcp::McpAuthResolver>> {
        self.slack_history_binding(server)?;
        Some(Arc::new(self.auth.mcp_oauth_authority().ok()?))
    }

    // Listing tools contacts the provider. Only execute after confirmation,
    // with the same stored account and host policy as the selected read.
    pub(super) async fn verify_optional_inputs(&self, server: &Id) -> &'static str {
        const SIGN_IN: &str =
            "Check the optional account and sign in before checking service inputs.";
        let Some(binding) = self.optional_binding(server) else {
            return SIGN_IN;
        };
        if !matches!(self.phase(server).await, Ok(HostMcpAuthPhase::Authorized)) {
            return SIGN_IN;
        }
        let Ok(resolver) = self.auth.mcp_oauth_authority() else {
            return "The host could not check this account. Refresh before retrying.";
        };
        if binding
            .inputs_match(
                Arc::new(resolver),
                &meerkat_mcp::HttpEgressProfile::trusted_host(),
            )
            .await
        {
            "The current tool list matches the approved operation and inputs. No tool ran. This check does not grant access or guarantee a later call."
        } else {
            "Could not confirm the approved operation and inputs. Check the service, account and input requirements. Member grants stay unchanged."
        }
    }

    pub async fn verify_startup(&self, guided: bool) -> Result<()> {
        if self.sources.startup_servers().is_empty() {
            return Ok(());
        }
        for server in self.sources.startup_servers() {
            let phase = self.phase(server).await?;
            if phase == HostMcpAuthPhase::Authorized {
                continue;
            }
            if guided
                && matches!(
                    phase,
                    HostMcpAuthPhase::AuthorizationRequired | HostMcpAuthPhase::ReauthRequired
                )
            {
                let answer = super::draft::ask(
                    &mut std::io::stdin().lock(),
                    &format!("Type {server} to sign in using your browser"),
                )?;
                if answer != server.as_str() {
                    return Err("Sign-in cancelled.".into());
                }
                self.try_command(server, AccountAction::Login).await?;
            } else {
                return Err(format!("Required account unavailable. Check --startup-status {server} or use --startup-login {server} before launch.").into());
            }
        }
        let resolver = Arc::new(self.auth.mcp_oauth_authority()?);
        self.sources
            .verify_startup_http(resolver, &meerkat_mcp::HttpEgressProfile::trusted_host())
            .await?;
        Ok(())
    }

    pub async fn try_command(
        &self,
        server: &Id,
        action: AccountAction,
    ) -> std::result::Result<&'static str, &'static str> {
        self.account(server, action, self.browser_opener()).await
    }

    fn browser_opener(&self) -> impl FnOnce(String) -> std::io::Result<()> + Send + 'static {
        let guard = self.confinement.launch_guard();
        move |url| meerkat::open_system_browser_guarded(&url, guard.as_deref())
    }

    pub(super) async fn login(&self, server: &Id) -> std::result::Result<(), login::Failure> {
        self.login_with(server, self.browser_opener()).await
    }

    async fn account(
        &self,
        server: &Id,
        action: AccountAction,
        open: impl FnOnce(String) -> std::io::Result<()> + Send + 'static,
    ) -> std::result::Result<&'static str, &'static str> {
        if action == AccountAction::Login {
            return self
                .login_with(server, open)
                .await
                .map(|()| self.signed_in_message(server))
                .map_err(login::Failure::message);
        }
        let target = &self.target(server)?;
        if matches!(action, AccountAction::SetSlack | AccountAction::ReloadSlack) {
            if target.server_url() != slack::ENDPOINT {
                return Err("This account does not use a Slack app.");
            }
            let app = self.slack_app().ok_or(SLACK_PROFILE)?;
            let replacing = action == AccountAction::ReloadSlack;
            match &app.settings.source {
                SlackSecretSource::File(path) if replacing => app
                    .profile
                    .replace_secret(&self.auth, target, || slack_secret(path))
                    .await
                    .map_err(slack_error)?,
                SlackSecretSource::File(_) => {
                    return Err("This Slack app uses a private client file.");
                }
                SlackSecretSource::BrowserPrompt => {
                    self.prompt_slack(
                        server,
                        replacing,
                        prompt::request(&app.profile, replacing, &self.confinement),
                    )
                    .await?;
                }
            }
            return Ok(if replacing {
                "Reloaded the Slack client secret. Sign-in and member grants are unchanged."
            } else {
                "Slack client secret saved. Sign in separately. Member grants are unchanged."
            });
        }
        if action == AccountAction::Logout {
            return if self.auth.mcp_logout(target).await.is_ok() {
                Ok("Signed out locally. Member grants and provider permissions are unchanged.")
            } else {
                Err("Sign-out unconfirmed. Check account status before retrying.")
            };
        }
        Ok(match self.status(server).await?.phase {
            HostMcpAuthPhase::Authorized => self.signed_in_message(server),
            HostMcpAuthPhase::AuthorizationRequired => "Account sign-in required.",
            HostMcpAuthPhase::ReauthRequired => "Account needs a new sign-in.",
        })
    }

    fn signed_in_message(&self, server: &Id) -> &'static str {
        if self.sources.startup_servers().contains(server) {
            "Account authorized. Startup still checks the required operation."
        } else {
            "Account authorized. Check member grants separately with /reads."
        }
    }

    async fn login_with(
        &self,
        server: &Id,
        open: impl FnOnce(String) -> std::io::Result<()> + Send + 'static,
    ) -> std::result::Result<(), login::Failure> {
        let target = &self.target(server)?;
        if self.status(server).await?.phase == HostMcpAuthPhase::Authorized {
            return Ok(());
        }
        self.prepare_login(target).await?;
        let pending = match self.auth.mcp_begin_loopback_login(target, None).await {
            Ok(McpOAuthLoopbackBegin::Started(pending)) => pending,
            Ok(McpOAuthLoopbackBegin::Joined(_)) => {
                return Err("Sign-in already in progress.".into());
            }
            Err(HostAuthError::McpOAuth(McpOAuthError::Verification(
                ConnectorOAuthRefusal::AccountMismatch,
            ))) => {
                return Err(login::Failure::Refused(login::Refusal::AccountMismatch));
            }
            Err(_) => {
                return Err(
                    "Could not start sign-in. Verify the destination and account settings.".into(),
                );
            }
        };
        if pending.launch_browser(open).await == McpOAuthBrowserLaunch::Failed {
            let _ = pending.close().await;
            return Err(
                "Could not confirm browser launch. Check account status before retrying.".into(),
            );
        }
        match pending.complete(Duration::from_secs(180)).await {
            Err(error) => Err(login::completion_error(&error)),
            Ok(_)
                if self
                    .status(server)
                    .await
                    .is_ok_and(|s| s.phase == HostMcpAuthPhase::Authorized) =>
            {
                Ok(())
            }
            Ok(_) => Err(login::UNCONFIRMED),
        }
    }
}

#[cfg(all(test, windows))]
fn account_test_root() -> std::io::Result<forge_windows::temp::TempDir> {
    forge_windows::temp::private_tempdir("forge-account-test-", None)
}

#[cfg(all(test, not(windows)))]
use tempfile::tempdir as account_test_root;

#[cfg(test)]
mod tests {
    use super::super::*;
    use super::AccountAction;
    use meerkat::test_fixtures::mcp_oauth::{
        ISSUED_SECRET_CANARIES, McpOAuthFixture, SUBJECT, follow_authorize_url,
    };
    use serde_json::json;

    const TEAM: &[u8] = include_bytes!("../../tests/fixtures/portable/team.json");
    const PROJECT: &str = "launch-brief";
    const DEST: &[u8] =
        include_bytes!("../../examples/portable_team/launch-brief.destination.json");

    #[test]
    fn a_destination_must_assign_each_read_to_one_source() {
        let team = PortableTeam::parse(PROJECT, TEAM).unwrap();
        let doc: Value = serde_json::from_slice(DEST).unwrap();
        let check = |d: &Value| catalog(&team, Some(&serde_json::to_vec(d).unwrap()));
        assert!(check(&doc).is_ok());
        for (key, value) in [
            ("account", json!("")),
            ("url", json!("http://documents.example.org/mcp")),
            ("url", json!("https://user@documents.example.org/mcp")),
            ("url", json!("https://documents.example.org/mcp?q=demo")),
            ("url", json!("https://documents.example.org/mcp#fragment")),
            ("tool", json!("launch_history")),
            ("purpose", json!("other")),
            ("headers", json!({})),
            ("command", json!("example")),
        ] {
            let mut wrong = doc.clone();
            wrong["http_reads"][0][key] = value;
            assert!(check(&wrong).is_err(), "{key}");
        }
        let mut duplicate: Value = serde_json::from_slice(include_bytes!(
            "../../examples/portable_team/launch-brief.snapshots.json"
        ))
        .unwrap();
        duplicate["snapshots"][1]["tool"] = json!("other_decision");
        duplicate["http_reads"] = doc["http_reads"].clone();
        assert!(check(&duplicate).is_err());
        let mut required = doc.clone();
        required["snapshots"] = json!([]);
        let mut other = doc["http_reads"][0].clone();
        other["resource"] = json!("launch-channel");
        other["operation"] = json!("messages.history");
        other["purpose"] = json!("weekly-summary");
        other["server"] = json!("channel");
        other["tool"] = json!("history");
        required["http_reads"].as_array_mut().unwrap().push(other);
        assert!(check(&required).is_err());
    }

    #[test]
    fn hosted_selection_requires_one_reviewed_endpoint_and_exact_public_arguments() {
        let team = PortableTeam::parse(PROJECT, TEAM).unwrap();
        let base = include_bytes!("../../examples/portable_team/launch-brief.discovery.json");
        let file: Value = serde_json::from_slice(include_bytes!(
            "../../examples/portable_team/launch-brief.github.json"
        ))
        .unwrap();
        let check = |extra: &Value| {
            catalog_with_additions(&team, Some(base), &[serde_json::to_vec(extra).unwrap()])
        };
        let valid = check(&file).unwrap();
        assert_eq!(valid.hosted_recipes().len(), 1);
        assert_eq!(
            json!(valid.hosted_recipes()[0].hosted),
            file["http_reads"][0]["hosted"]
        );
        let read = &valid.http_reads().values().next().unwrap().read;
        assert_eq!(read.public_arguments().as_map()["issue_number"], 42);
        for (field, invalid) in [
            ("hosted", json!(null)),
            ("url", json!("https://other.example.org/mcp")),
            ("url", Value::Null),
            ("public_arguments", json!({"scope": ["other"]})),
            ("public_arguments", json!(null)),
            ("public_arguments", json!({"_meta": "other"})),
        ] {
            let mut wrong = file.clone();
            wrong["http_reads"][0][field] = invalid;
            assert!(check(&wrong).is_err(), "{field}");
        }
        let mut wrong = file.clone();
        wrong["http_reads"][0]["hosted"]["library_digest"] = json!("0".repeat(64));
        assert!(check(&wrong).is_err());
        let mut extra = file.clone();
        extra["hosted_discovery"] = json!(["researcher:main"]);
        assert!(check(&extra).is_err());
        let mut conflict = file;
        conflict["http_reads"][0]["tool"] = json!("list_integration_recipes");
        assert!(check(&conflict).is_err());
    }

    #[test]
    fn discovery_members_must_be_declared_and_have_optional_reads() {
        let team = || PortableTeam::parse(PROJECT, TEAM).unwrap();
        let mut base: Value = serde_json::from_slice(include_bytes!(
            "../../examples/portable_team/launch-brief.discovery.json"
        ))
        .unwrap();
        let load = |doc: &Value| catalog(&team(), Some(&serde_json::to_vec(doc).unwrap()));
        base["hosted_discovery"] = json!(["researcher:main", "researcher:main"]);
        assert!(load(&base).is_err());
        base["hosted_discovery"] = json!(["absent:main"]);
        let sources = load(&base).unwrap();
        assert!(
            team()
                .prepare_meta(Some(
                    sources
                        .host_reads(None)
                        .unwrap()
                        .allow_unconfigured_optional()
                ))
                .is_err()
        );
        let mut design: Value = serde_json::from_slice(TEAM).unwrap();
        design["requirements"]["may_request"] = json!([]);
        let no_requests =
            PortableTeam::parse(PROJECT, &serde_json::to_vec(&design).unwrap()).unwrap();
        base["hosted_discovery"] = json!(["researcher:main"]);
        assert!(
            no_requests
                .prepare_meta(Some(
                    load(&base)
                        .unwrap()
                        .host_reads(None)
                        .unwrap()
                        .allow_unconfigured_optional()
                ))
                .is_err()
        );
    }

    fn slack_destination(settings: Value) -> DestinationReads {
        let team = PortableTeam::parse(PROJECT, TEAM).unwrap();
        let mut doc: Value = serde_json::from_slice(DEST).unwrap();
        let row = &mut doc["http_reads"][0];
        row["url"] = json!(super::slack::ENDPOINT);
        row["account"] = json!("T1:U1");
        row["raw_operation"] = json!(super::slack::OPERATION);
        row["public_arguments"] = json!({"channel_id":"C1","limit":10});
        row["slack"] = settings;
        catalog(&team, Some(&serde_json::to_vec(&doc).unwrap())).unwrap()
    }

    #[tokio::test]
    async fn slack_prompt_is_separate_from_sign_in_and_rechecks_the_client_after_input() {
        use super::McpOAuthClientSecret;
        let sources = slack_destination(json!({
            "app_id":"ATEST", "client_id":"123.456", "callback_port":3118, "browser_prompt":true
        }));
        let server = Id::new("launch-documents").unwrap();
        let (_, owner) = http::Accounts::open(PROJECT, None, &Default::default()).unwrap();
        let accounts = owner.for_reads(&sources);
        let target = &accounts.target(&server).unwrap();
        assert!(accounts.slack_prompt(&server));
        assert!(!accounts.slack_prompt(&Id::new("unknown").unwrap()));
        assert_eq!(accounts.can_set_slack(&server).await, Ok(true));
        assert_eq!(accounts.can_reload_slack(&server).await, Ok(false));
        assert_eq!(
            accounts.command(&server, AccountAction::Status).await,
            "Account sign-in required."
        );
        assert_eq!(
            accounts
                .account(&server, AccountAction::Login, |_| panic!("no browser"))
                .await,
            Err("Choose Set Slack secret before signing in.")
        );
        assert!(
            accounts
                .try_command(&server, AccountAction::Logout)
                .await
                .is_ok()
        );
        assert!(
            accounts
                .prompt_slack(&server, true, async { panic!("no prompt") })
                .await
                .is_err()
        );
        assert_eq!(
            accounts
                .prompt_slack(&server, false, async { Err("cancelled") })
                .await,
            Err("cancelled")
        );
        assert_eq!(accounts.can_set_slack(&server).await, Ok(true));

        let before = accounts.status(&server).await.unwrap();
        let input = || async { Ok(McpOAuthClientSecret::new("test-input")) };
        accounts
            .prompt_slack(&server, false, input())
            .await
            .unwrap();
        assert_eq!(accounts.can_set_slack(&server).await, Ok(false));
        assert_eq!(accounts.can_reload_slack(&server).await, Ok(true));
        assert!(
            accounts
                .prompt_slack(&server, false, async { panic!("no prompt") })
                .await
                .is_err()
        );
        accounts.prepare_login(target).await.unwrap();
        accounts
            .prompt_slack(&server, true, async {
                Ok(McpOAuthClientSecret::new("fresh-input"))
            })
            .await
            .unwrap();
        assert_eq!(accounts.status(&server).await.unwrap(), before);

        // Simulate a concurrent profile change while the operator is deciding.
        let removed = async {
            accounts
                .auth
                .mcp_remove_client_profile(target)
                .await
                .unwrap();
            input().await
        };
        assert!(accounts.prompt_slack(&server, true, removed).await.is_err());
        assert_eq!(accounts.can_set_slack(&server).await, Ok(true));
        let installed = async {
            accounts
                .prompt_slack(&server, false, input())
                .await
                .unwrap();
            input().await
        };
        assert!(
            accounts
                .prompt_slack(&server, false, installed)
                .await
                .is_err()
        );
        assert_eq!(accounts.can_set_slack(&server).await, Ok(false));
    }

    #[cfg(windows)]
    #[test]
    fn a_non_directory_cannot_become_the_account_store() {
        let root = super::account_test_root().unwrap();
        let path = root.path().join("mcp-accounts");
        fs::write(&path, b"untouched").unwrap();
        assert!(http::Accounts::open(PROJECT, Some(root.path()), &Default::default()).is_err());
        assert_eq!(fs::read(path).unwrap(), b"untouched");
    }

    #[cfg(any(unix, windows))]
    #[tokio::test]
    async fn slack_login_preparation_requires_private_input_once_and_checks_the_saved_client() {
        #[cfg(unix)]
        use std::os::unix::fs::{PermissionsExt, symlink};

        let root = super::account_test_root().unwrap();
        #[cfg(unix)]
        fs::set_permissions(root.path(), fs::Permissions::from_mode(0o700)).unwrap();
        let secret = root.path().canonicalize().unwrap().join("private-client");
        let destination = |client: &str| {
            slack_destination(json!({
                "app_id":"ATEST", "client_id":client, "callback_port":3118, "secret_file":secret
            }))
        };
        let open = || {
            http::Accounts::open(PROJECT, Some(root.path()), &Default::default())
                .unwrap()
                .1
        };
        let server = Id::new("launch-documents").unwrap();
        let sources = destination("123.456");
        let target = sources.http_reads()[&server].read.identity();
        let owner = open();
        assert!(owner.slack.get().is_none());
        let accounts = owner.for_reads(&sources);
        assert_eq!(accounts.origin(&server).unwrap(), "https://mcp.slack.com");
        assert!(accounts.origin(&Id::new("absent").unwrap()).is_err());
        assert!(!accounts.slack_prompt(&server));
        assert_eq!(accounts.can_set_slack(&server).await, Ok(false));
        assert!(
            accounts
                .try_command(&server, AccountAction::SetSlack)
                .await
                .is_err()
        );
        let required = "Account sign-in required.";
        assert_eq!(
            accounts.command(&server, AccountAction::Status).await,
            required
        );
        let error = accounts
            .account(&server, AccountAction::Login, |_| panic!("no browser"))
            .await
            .unwrap_err();
        assert_eq!(
            error,
            "Check the private Slack client file on the destination host."
        );

        let input = secret.with_extension("input");
        fs::write(&input, "test-canary\n").unwrap();
        #[cfg(unix)]
        {
            fs::set_permissions(&input, fs::Permissions::from_mode(0o600)).unwrap();
            symlink(&input, &secret).unwrap();
        }
        #[cfg(windows)]
        fs::hard_link(&input, &secret).unwrap();
        assert!(accounts.prepare_login(target).await.is_err());
        fs::remove_file(&secret).unwrap();
        fs::rename(&input, &secret).unwrap();
        for invalid in [vec![b'x'; 4097], vec![0xff], b"test-canary\n\n".to_vec()] {
            fs::write(&secret, invalid).unwrap();
            let message = accounts.prepare_login(target).await.unwrap_err();
            assert!(!message.contains("test-canary"));
            assert!(!message.contains("private-client"));
        }
        let line = if cfg!(windows) {
            "test-canary\r\n"
        } else {
            "test-canary\n"
        };
        fs::write(&secret, line).unwrap();
        assert_eq!(
            accounts.command(&server, AccountAction::Status).await,
            required
        );
        let reload = AccountAction::ReloadSlack;
        assert_eq!(accounts.can_reload_slack(&server).await, Ok(false));
        assert!(accounts.try_command(&server, reload).await.is_err());
        assert!(
            accounts
                .auth
                .mcp_client_profile(target)
                .await
                .unwrap()
                .is_none()
        );

        // Stop before any network call. Installing a client grants no access.
        accounts.prepare_login(target).await.unwrap();
        fs::remove_file(&secret).unwrap();
        drop(accounts);
        let restored = open().for_reads(&sources);
        // The saved client is usable without the file. Only a separately
        // confirmed reload needs the corrected destination input.
        assert_eq!(restored.can_reload_slack(&server).await, Ok(true));
        restored.prepare_login(target).await.unwrap();
        assert_eq!(restored.try_command(&server, reload).await, Err(error));
        let before = restored.status(&server).await.unwrap();
        assert_eq!(before.phase, super::HostMcpAuthPhase::AuthorizationRequired);
        fs::write(&secret, "corrected-canary\n").unwrap();
        #[cfg(unix)]
        fs::set_permissions(&secret, fs::Permissions::from_mode(0o644)).unwrap();
        #[cfg(windows)]
        fs::hard_link(&secret, &input).unwrap();
        assert_eq!(restored.try_command(&server, reload).await, Err(error));
        #[cfg(unix)]
        fs::set_permissions(&secret, fs::Permissions::from_mode(0o600)).unwrap();
        #[cfg(windows)]
        fs::remove_file(&input).unwrap();
        let message = restored
            .account(&server, reload, |_| panic!("no browser"))
            .await
            .unwrap();
        assert!(message.starts_with("Reloaded the Slack client secret."));
        assert!(!message.contains("corrected-canary"));
        assert_eq!(restored.status(&server).await.unwrap(), before);
        drop(restored);

        let changed = destination("789.012");
        let mismatch = open().for_reads(&changed);
        assert_eq!(
            mismatch.can_reload_slack(&server).await,
            Err(super::SLACK_PROFILE)
        );
        assert_eq!(
            mismatch.try_command(&server, reload).await,
            Err(super::SLACK_PROFILE)
        );
        assert_eq!(mismatch.phase(&server).await, Err(super::SLACK_PROFILE));
        assert_eq!(
            mismatch.command(&server, AccountAction::Login).await,
            super::SLACK_PROFILE
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn sign_in_refuses_a_different_account_without_disclosing_either_subject() {
        let team = PortableTeam::parse(PROJECT, TEAM).unwrap();
        let peer = McpOAuthFixture::spawn().await.unwrap();
        let mut doc: Value = serde_json::from_slice(DEST).unwrap();
        let row = &mut doc["http_reads"][0];
        row["url"] = json!(peer.mcp_url());
        row["account"] = json!("another-approved-subject");
        row["raw_operation"] = json!("echo");
        let sources = catalog(&team, Some(&serde_json::to_vec(&doc).unwrap())).unwrap();
        let (_, owner) = http::Accounts::attach(&sources, None, &Default::default()).unwrap();
        let accounts = owner.unwrap();
        let server = Id::new("launch-documents").unwrap();
        let handle = tokio::runtime::Handle::current();
        let refusal = accounts
            .account(&server, AccountAction::Login, move |url| {
                handle.block_on(follow_authorize_url(&url))
            })
            .await
            .unwrap_err();
        assert_eq!(refusal, super::ACCOUNT_MISMATCH);
        assert!(!refusal.contains(SUBJECT));
        assert!(!refusal.contains("another-approved-subject"));
        assert_eq!(
            accounts.command(&server, AccountAction::Status).await,
            "Account sign-in required."
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn successful_callback_with_failed_exchange_reports_the_stage_and_stays_signed_out() {
        let team = PortableTeam::parse(PROJECT, TEAM).unwrap();
        let peer = McpOAuthFixture::spawn().await.unwrap();
        peer.fail_token_exchange(true);
        let mut doc: Value = serde_json::from_slice(DEST).unwrap();
        let row = &mut doc["http_reads"][0];
        row["url"] = json!(peer.mcp_url());
        row["account"] = json!(SUBJECT);
        row["raw_operation"] = json!("echo");
        let sources = catalog(&team, Some(&serde_json::to_vec(&doc).unwrap())).unwrap();
        let (_, owner) = http::Accounts::attach(&sources, None, &Default::default()).unwrap();
        let accounts = owner.unwrap();
        let server = Id::new("launch-documents").unwrap();
        let handle = tokio::runtime::Handle::current();
        let refusal = accounts
            .login_with(&server, move |url| {
                handle.block_on(follow_authorize_url(&url))
            })
            .await
            .unwrap_err();
        assert_eq!(
            refusal,
            super::login::Failure::Refused(super::login::Refusal::Exchange)
        );
        let refusal = refusal.message();
        assert!(refusal.contains("exchange the authorization code"));
        assert!(!refusal.contains(SUBJECT));
        for secret in ISSUED_SECRET_CANARIES {
            assert!(!refusal.contains(secret));
        }
        assert_eq!(
            accounts.command(&server, AccountAction::Status).await,
            "Account sign-in required."
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn only_explicit_sign_in_contacts_the_provider_and_reopen_uses_the_same_account() {
        let team = PortableTeam::parse(PROJECT, TEAM).unwrap();
        let peer = McpOAuthFixture::spawn().await.unwrap();
        let mut doc: Value = serde_json::from_slice(DEST).unwrap();
        let row = &mut doc["http_reads"][0];
        row["url"] = json!(peer.mcp_url());
        row["account"] = json!(SUBJECT);
        row["raw_operation"] = json!("echo");
        let sources = catalog(&team, Some(&serde_json::to_vec(&doc).unwrap())).unwrap();
        let state = super::account_test_root().unwrap();
        let server = Id::new("launch-documents").unwrap();
        let open = |state| {
            let (_, owner) = http::Accounts::attach(&sources, state, &Default::default()).unwrap();
            owner.unwrap()
        };
        let first = open(Some(state.path()));
        assert!(!first.slack_prompt(&server));
        assert_eq!(first.can_set_slack(&server).await, Ok(false));
        assert!(
            first
                .try_command(&server, AccountAction::SetSlack)
                .await
                .is_err()
        );
        assert_eq!(first.can_reload_slack(&server).await, Ok(false));
        assert!(
            first
                .try_command(&server, AccountAction::ReloadSlack)
                .await
                .is_err()
        );
        assert_eq!(
            first.command(&server, AccountAction::Status).await,
            "Account sign-in required."
        );
        assert!(peer.request_paths().is_empty());
        let handle = tokio::runtime::Handle::current();
        let status = first
            .account(&server, AccountAction::Login, move |url| {
                handle.block_on(follow_authorize_url(&url))
            })
            .await
            .unwrap();
        assert!(status.starts_with("Account authorized."), "{status}");
        let paths = peer.request_paths();
        drop(first);
        let next = open(Some(state.path()));
        assert_eq!(next.command(&server, AccountAction::Status).await, status);
        assert_eq!(next.command(&server, AccountAction::Login).await, status);
        assert_eq!(
            open(None).command(&server, AccountAction::Status).await,
            "Account sign-in required."
        );
        assert_eq!(paths, peer.request_paths());
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn explicit_input_check_contacts_only_the_authorized_startup_server() {
        let team = PortableTeam::parse(PROJECT, TEAM).unwrap();
        let peer = McpOAuthFixture::spawn().await.unwrap();
        let other = McpOAuthFixture::spawn().await.unwrap();
        let mut doc: Value = serde_json::from_slice(DEST).unwrap();
        doc["http_reads"][0]["url"] = json!(other.mcp_url());
        doc["http_reads"][0]["account"] = json!(SUBJECT);
        doc["startup_http_reads"] = json!([{
            "member":"researcher:main", "operation":"messages.history", "resource":"launch-channel",
            "purpose":"weekly-summary", "tool":"launch_history", "server":"history",
            "url":peer.mcp_url(), "account":SUBJECT, "raw_operation":"echo",
            "public_arguments":{"channel":"launch"}
        }]);
        doc["snapshots"] = json!([]);
        let sources = catalog(&team, Some(&serde_json::to_vec(&doc).unwrap())).unwrap();
        let (_, account) = http::Accounts::attach(&sources, None, &Default::default()).unwrap();
        let account = account.unwrap();
        let server = Id::new("history").unwrap();
        for name in ["unknown", "launch-documents", "history"] {
            assert!(
                account
                    .verify_inputs(&Id::new(name).unwrap())
                    .await
                    .starts_with("Check the required account")
            );
        }
        assert!(peer.request_paths().is_empty());
        let handle = tokio::runtime::Handle::current();
        account
            .account(&server, AccountAction::Login, move |url| {
                handle.block_on(follow_authorize_url(&url))
            })
            .await
            .unwrap();
        let before = peer.request_paths();
        assert!(
            account
                .verify_optional_inputs(&server)
                .await
                .starts_with("Check the optional account")
        );
        assert_eq!(before, peer.request_paths());
        assert_eq!(
            account.verify_inputs(&server).await,
            "The current tool list matches the approved operation and inputs. No tool ran. Deployment checks again."
        );
        assert!(peer.request_paths().len() > before.len());
        assert!(other.request_paths().is_empty());
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn optional_input_check_needs_the_signed_in_route_and_uses_its_reviewed_operation() {
        let team = PortableTeam::parse(PROJECT, TEAM).unwrap();
        let peer = McpOAuthFixture::spawn().await.unwrap();
        let server = Id::new("launch-documents").unwrap();
        for (operation, matches) in [("echo", true), ("missing", false)] {
            let mut doc: Value = serde_json::from_slice(DEST).unwrap();
            let row = &mut doc["http_reads"][0];
            row["url"] = json!(peer.mcp_url());
            row["account"] = json!(SUBJECT);
            row["raw_operation"] = json!(operation);
            let sources = catalog(&team, Some(&serde_json::to_vec(&doc).unwrap())).unwrap();
            let (_, account) = http::Accounts::attach(&sources, None, &Default::default()).unwrap();
            let account = account.unwrap();
            let paths = peer.request_paths();
            assert!(
                account
                    .verify_optional_inputs(&server)
                    .await
                    .starts_with("Check the optional account")
            );
            assert_eq!(peer.request_paths(), paths);
            let handle = tokio::runtime::Handle::current();
            account
                .account(&server, AccountAction::Login, move |url| {
                    handle.block_on(follow_authorize_url(&url))
                })
                .await
                .unwrap();
            let paths = peer.request_paths();
            let before = account.status(&server).await.unwrap();
            assert!(
                account
                    .verify_inputs(&server)
                    .await
                    .starts_with("Check the required account")
            );
            assert!(
                account
                    .verify_optional_inputs(&Id::new("other").unwrap())
                    .await
                    .starts_with("Check the optional account")
            );
            assert_eq!(peer.request_paths(), paths);
            let reply = account.verify_optional_inputs(&server).await;
            assert_eq!(reply.starts_with("The current tool list matches"), matches);
            assert_eq!(reply.starts_with("Could not confirm"), !matches);
            assert!(peer.request_paths().len() > paths.len());
            assert_eq!(account.status(&server).await.unwrap(), before);
        }
    }

    #[cfg(target_os = "linux")]
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    #[ignore = "Run after building meerkat-colony. Requires Python 3 and Linux."]
    async fn http_operator_processes() {
        operator_processes("http_acceptance.py", 2).await;
    }

    #[cfg(target_os = "linux")]
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    #[ignore = "Run after building meerkat-colony. Requires Python 3 and Linux."]
    async fn startup_http_operator_processes() {
        operator_processes("startup_acceptance.py", 1).await;
    }

    #[cfg(target_os = "linux")]
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    #[ignore = "Requires the built meerkat-colony binary, Python 3 and Linux."]
    async fn connect_http_operator_processes() {
        operator_processes("connect_acceptance.py", 1).await;
    }

    #[cfg(target_os = "linux")]
    async fn operator_processes(script: &str, logins: usize) {
        let peer = McpOAuthFixture::spawn().await.unwrap();
        let binary = std::env::current_exe()
            .unwrap()
            .parent()
            .unwrap()
            .parent()
            .unwrap()
            .join("meerkat-colony");
        assert!(
            binary.is_file(),
            "Build meerkat-colony before running the operator exercise"
        );
        let output = std::process::Command::new("python3")
            .arg("-B")
            .arg(std::path::Path::new("examples/portable_team").join(script))
            .arg(binary)
            .arg(peer.mcp_url())
            .arg(SUBJECT)
            .arg(meerkat::test_fixtures::mcp_oauth::ECHO_REPLY)
            .output()
            .unwrap();
        let log = format!(
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        for marker in ISSUED_SECRET_CANARIES {
            assert!(!log.contains(marker));
        }
        assert!(output.status.success(), "{log}");
        if script == "connect_acceptance.py" {
            assert!(log.contains("Verified /connect through live read, restart and revocation."));
        }
        if script == "startup_acceptance.py"
            && std::env::var("CONNECT_GUIDED_INTERVIEW").as_deref() == Ok("1")
        {
            assert!(log.contains("Guide saved the accepted plan."));
            if std::env::var("CONNECT_FIND_READ").as_deref() == Ok("1") {
                assert!(log.contains("Verified disposable finder and selected calendar route."));
                eprintln!(
                    "Verified /find isolation, web search opt-in, argument correction and one live sign-in."
                );
            }
            eprintln!("Verified the downloaded Forge interview through the live read and restart.");
        }
        assert_eq!(
            peer.request_paths()
                .iter()
                .filter(|p| p.as_str() == "/authorize")
                .count(),
            logins
        );
    }
}
