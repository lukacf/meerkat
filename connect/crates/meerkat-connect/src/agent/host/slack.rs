//! The app file and private input belong to this terminal alone.
use super::{Candidate, Result, Session, Terminal, offers, prepare, retained, storage};
use meerkat::{
    HostAuthService, McpOAuthClientSecret, McpServerIdentity, OidcUserInfoAccountStrategy,
};
pub(super) use meerkat_connect::provisioning::slack::{
    ENDPOINT, requires_registration, suggestion,
};
use meerkat_connect::provisioning::{
    ContentDigest,
    slack::{OPERATION, SCOPE, SlackApp, SlackRegistration},
};
use std::{
    path::{Path, PathBuf},
    sync::{Arc, OnceLock},
};

pub(super) struct ClientFile {
    secret_file: PathBuf,
    owner: storage::Owner,
}

pub(super) type App = SlackRegistration<ClientFile>;

pub(super) fn load_app(files: &[String], owner: storage::Owner) -> Result<App> {
    let [path, pin, secret] = files else {
        return Err("Expected Slack app file, SHA-256 and private secret file".into());
    };
    if !Path::new(secret).is_absolute() {
        return Err("Use an absolute private client file path".into());
    }
    let bytes = retained::read_private(Path::new(path), &owner, 4096)
        .map_err(|_| "Choose an owner-only Slack app file")?;
    let profile = SlackApp::reviewed(&bytes, &ContentDigest::parse(pin)?)?;
    Ok(App {
        profile: Arc::new(profile),
        settings: ClientFile {
            secret_file: secret.into(),
            owner,
        },
    })
}

pub(super) fn bind(slot: Arc<OnceLock<App>>, auth: HostAuthService) -> HostAuthService {
    auth.with_mcp_account_strategy(SlackApp::deferred_account_strategy(
        slot,
        Arc::new(OidcUserInfoAccountStrategy::new()),
    ))
}

async fn prompt(terminal: &Terminal, owner: storage::Owner) -> Result<App> {
    eprintln!(
        "Choose a reviewed Slack app registration. Enter only local file paths and the SHA-256 of the registration. Never paste a secret. Only login slack reads the private client file."
    );
    let path = terminal.ask("Slack app JSON path").await?;
    if !Path::new(&path).is_absolute() {
        return Err("Use an absolute registration path".into());
    }
    let pin = terminal.ask("Approved Slack app SHA-256").await?;
    let secret = terminal.ask("Private client file path").await?;
    load_app(&[path, pin, secret], owner)
}

pub(super) async fn install(
    app: &App,
    auth: &HostAuthService,
    target: &McpServerIdentity,
) -> Result<()> {
    app.profile
        .install(auth, target, || {
            let bytes =
                retained::read_private(&app.settings.secret_file, &app.settings.owner, 4096)
                    .ok()?;
            let mut secret = String::from_utf8(bytes).ok()?;
            if secret.ends_with('\n') {
                secret.pop();
                #[cfg(windows)]
                if secret.ends_with('\r') {
                    secret.pop();
                }
            }
            Some(McpOAuthClientSecret::new(secret))
        })
        .await?;
    Ok(())
}

impl Session<'_> {
    pub(super) async fn add_slack(
        &mut self,
        index: usize,
        terminal: &Terminal,
    ) -> Result<prepare::AfterAcceptance> {
        let proposals = self.inbox.proposals()?;
        let proposal = proposals.get(index).ok_or("Unknown suggestion")?;
        if !suggestion(proposal) {
            return Err(
                "Expected a Slack channel read with the official Slack MCP documentation citation"
                    .into(),
            );
        }
        if self.options.web_search {
            return Err("Slack setup is unavailable with --web-search".into());
        }
        let catalog = self
            .catalog
            .read()
            .map_err(|_| "Catalog unavailable")?
            .clone();
        if !meerkat_connect::provisioning::slack::research_lead().available(&catalog) {
            return Err("Slack server or tool name already in use".into());
        }
        // The registration remains a draft until the operator accepts the
        // complete scope. Cancellation leaves the session's slot untouched.
        let pending = if self.accounts.slack().is_some() {
            None
        } else {
            let owner = storage::owner(self.root)?;
            Some(prompt(terminal, owner).await?)
        };
        let app = self
            .accounts
            .slack()
            .or(pending.as_ref())
            .ok_or("No Slack registration")?;
        eprintln!(
            "Check {OPERATION} at {ENDPOINT} independently. App {} for {}. Browser callback {}. The OAuth scope {SCOPE} covers public channel history. This tool will be limited to one fixed page. The model sees the channel ID and results.",
            app.profile.app_id(),
            app.profile.account(),
            app.profile.redirect()
        );
        let channel = terminal.ask("Public channel ID").await?;
        let limit = terminal
            .ask("Maximum messages (1 to 100)")
            .await?
            .parse()
            .map_err(|_| "Invalid message limit")?;
        let candidate = Candidate::Http(Arc::new(app.profile.offer(&channel, limit)?));
        let next = offers(&self.candidates, Some(&candidate))?;
        candidate.describe()?;
        eprintln!(
            "Review SHA-256 {}. Accepting ends public search and publishes this offer. Sign-in and grant review are separate.",
            candidate.offer().manifest
        );
        let action = prepare::acceptance(terminal, &candidate.offer().server).await?;
        // No model turn runs during operator review. Close both public
        // search routes before the first turn that can see the channel ID.
        self.inbox.finish_search();
        eprintln!("Public search closed for this session.");
        self.publish(candidate, next)?;
        if let Some(app) = pending {
            self.accounts.register_slack(app)?;
        }
        Ok(action)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const ISSUER: &str = "https://mcp.slack.com";
    use meerkat::{McpOAuthClientAuthMethod, TokenStoreBackend};
    use meerkat_core::RealmId;
    use meerkat_runtime::MeerkatMachine;
    use serde_json::json;
    use std::fs;
    #[cfg(unix)]
    use std::os::unix::fs::{PermissionsExt, symlink};

    fn metadata() -> serde_json::Value {
        json!({"app_id":"ATEST","client_id":"123.456","account":"TEXAMPLE:UEXAMPLE","callback_port":3118})
    }

    fn load(dir: &Path, data: serde_json::Value) -> Result<App> {
        let bytes = serde_json::to_vec(&data).unwrap();
        let file = dir.join("app");
        fs::write(&file, &bytes).unwrap();
        #[cfg(unix)]
        fs::set_permissions(&file, fs::Permissions::from_mode(0o600)).unwrap();
        load_app(
            &[
                file.display().to_string(),
                ContentDigest::of_bytes(&bytes).to_string(),
                dir.join("client").display().to_string(),
            ],
            storage::owner(dir)?,
        )
    }

    #[test]
    fn discovery_advertises_only_the_public_slack_operation() {
        let dir = storage::private_tempdir("slack-", None).unwrap();
        let app = load(dir.path(), metadata()).unwrap();
        let info = app.profile.setup();
        let encoded = serde_json::to_string(&info).unwrap();
        for value in [
            "ATEST",
            "123.456",
            "TEXAMPLE",
            "UEXAMPLE",
            "3118",
            "CEXAMPLE",
            dir.path().to_str().unwrap(),
        ] {
            assert!(!encoded.contains(value));
        }
        let route = app.profile.offer("CEXAMPLE", 20).unwrap();
        assert_eq!(info.server, route.offer().server);
        assert_eq!(info.tool, route.offer().tool);
        assert_eq!(info.operation, route.offer().operation);
        assert!(info.available(&super::super::Catalog::default()));
        assert!(!info.available(&super::super::Catalog::new(vec![route.offer().clone()]).unwrap()));
        assert!(!app.settings.secret_file.exists());
    }

    #[test]
    fn registration_is_local_pinned_and_never_supplies_a_route_or_grant() {
        let dir = storage::private_tempdir("slack-", None).unwrap();
        for (key, value) in [
            ("account", json!("not-a-workspace-user")),
            ("endpoint", json!(ENDPOINT)),
            ("callback_port", json!(0)),
            ("callback_port", json!(80)),
            ("callback_port", json!(70000)),
            ("client_secret", json!("not-a-setting")),
            ("grant", json!(true)),
            ("scopes", json!([SCOPE])),
        ] {
            let mut bad = metadata();
            bad[key] = value;
            assert!(load(dir.path(), bad).is_err());
        }
        let app = load(dir.path(), metadata()).unwrap();
        assert!(
            load_app(
                &[
                    dir.path().join("app").display().to_string(),
                    "0".repeat(64),
                    app.settings.secret_file.display().to_string()
                ],
                app.settings.owner
            )
            .is_err()
        );
        for (channel, limit) in [
            ("CEXAMPLE", 0),
            ("CEXAMPLE", 101),
            ("#launch", 10),
            ("DPRIVATE", 1),
            ("C123/other", 1),
        ] {
            assert!(app.profile.offer(channel, limit).is_err());
        }
        let offer = app.profile.offer("CEXAMPLE", 20).unwrap();
        assert_eq!(offer.url(), ENDPOINT);
        assert_eq!(offer.account(), Some("TEXAMPLE:UEXAMPLE"));
        assert_eq!(offer.offer().operation.as_str(), OPERATION);
        assert_eq!(
            json!(offer.public_arguments()),
            json!({"channel_id":"CEXAMPLE","limit":20})
        );
        let visible = serde_json::to_string(offer.offer()).unwrap();
        for private in ["TEXAMPLE", "UEXAMPLE", "ATEST", "123.456", ISSUER] {
            assert!(!visible.contains(private));
        }
    }

    #[tokio::test]
    async fn core_owns_the_profile_in_the_reviewed_session_without_signing_in() {
        let dir = storage::private_tempdir("slack-", None).unwrap();
        let app = load(dir.path(), metadata()).unwrap();
        let offer = app.profile.offer("CEXAMPLE", 20).unwrap();
        let target = offer.selected_read().unwrap().identity();
        let machine = MeerkatMachine::ephemeral();
        let slot = Arc::new(OnceLock::new());
        let auth = |realm: &str| {
            bind(
                slot.clone(),
                HostAuthService::new(
                    TokenStoreBackend::Ephemeral
                        .open_with_refresh_authority()
                        .unwrap(),
                    machine.provider_auth_runtime_authority(),
                )
                .with_mcp_realm(RealmId::parse(realm).unwrap()),
            )
        };
        let session = auth("connect");
        let _resolver = session.mcp_oauth_authority().unwrap();
        let app = slot.get_or_init(|| app);
        assert!(install(app, &session, target).await.is_err());
        let private = dir.path().join("input");
        fs::write(&private, "local-test-canary\n").unwrap();
        #[cfg(unix)]
        fs::set_permissions(&private, fs::Permissions::from_mode(0o600)).unwrap();
        #[cfg(unix)]
        symlink(&private, &app.settings.secret_file).unwrap();
        #[cfg(windows)]
        fs::hard_link(&private, &app.settings.secret_file).unwrap();
        assert!(install(app, &session, target).await.is_err());
        fs::remove_file(&app.settings.secret_file).unwrap();
        fs::rename(&private, &app.settings.secret_file).unwrap();
        #[cfg(unix)]
        {
            fs::set_permissions(&app.settings.secret_file, fs::Permissions::from_mode(0o644))
                .unwrap();
            assert!(install(app, &session, target).await.is_err());
            fs::set_permissions(&app.settings.secret_file, fs::Permissions::from_mode(0o600))
                .unwrap();
        }
        install(app, &session, target).await.unwrap();
        let stored = session.mcp_client_profile(target).await.unwrap().unwrap();
        assert_eq!(stored.scopes, Some([SCOPE.to_owned()].into()));
        assert_eq!(stored.resource.as_deref(), Some(ISSUER));
        assert_eq!(
            stored.auth_method,
            McpOAuthClientAuthMethod::ClientSecretPost
        );
        assert_eq!(
            stored.redirect_uri,
            "http://127.0.0.1:3118/mcp/oauth/callback"
        );
        assert!(!format!("{stored:?}").contains("local-test-canary"));
        assert!(
            auth("connect")
                .mcp_client_profile(target)
                .await
                .unwrap()
                .is_none()
        );
        assert!(
            session
                .mcp_status(target)
                .await
                .unwrap()
                .account_id
                .is_none()
        );
        fs::remove_file(&app.settings.secret_file).unwrap();
        install(app, &session, target).await.unwrap();
    }
}
