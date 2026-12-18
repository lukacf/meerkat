//! The app file and private input belong to this terminal alone.
use super::{Candidate, Result, Session, Terminal, offers, prepare, retained};
use meerkat::{
    HostAuthService, McpOAuthClientSecret, McpServerIdentity, OidcUserInfoAccountStrategy,
};
pub(super) use meerkat_connect::provisioning::slack::{ENDPOINT, suggestion};
use meerkat_connect::provisioning::{
    ContentDigest,
    slack::{OPERATION, SCOPE, SlackApp},
};
use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

pub(super) struct App {
    profile: Arc<SlackApp>,
    secret_file: PathBuf,
    uid: u32,
}

impl App {
    pub(super) fn setup(&self) -> super::LocalSetup {
        self.profile.setup()
    }

    pub(super) fn load(files: &[String], uid: u32) -> Result<Arc<Self>> {
        let [path, pin, secret] = files else {
            return Err("Expected Slack app file, SHA-256 and private secret file".into());
        };
        if !Path::new(secret).is_absolute() {
            return Err("Use an absolute private client file path".into());
        }
        let bytes = retained::read_private(Path::new(path), uid, 4096)
            .map_err(|_| "Choose an owner-only Slack app file")?;
        let profile = Arc::new(SlackApp::reviewed(&bytes, &ContentDigest::parse(pin)?)?);
        Ok(Arc::new(Self {
            profile,
            secret_file: secret.into(),
            uid,
        }))
    }

    pub(super) fn bind(&self, auth: HostAuthService) -> HostAuthService {
        auth.with_mcp_account_strategy(
            self.profile
                .account_strategy(Arc::new(OidcUserInfoAccountStrategy::new())),
        )
    }

    pub(super) async fn install(
        &self,
        auth: &HostAuthService,
        target: &McpServerIdentity,
    ) -> Result<()> {
        self.profile
            .install(auth, target, || {
                let bytes = retained::read_private(&self.secret_file, self.uid, 4096).ok()?;
                let mut secret = String::from_utf8(bytes).ok()?;
                if secret.ends_with('\n') {
                    secret.pop();
                }
                Some(McpOAuthClientSecret::new(secret))
            })
            .await?;
        Ok(())
    }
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
        let app = self
            .accounts
            .slack
            .as_ref()
            .ok_or("Start with --slack-app and a registered Slack application")?;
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
        // No model turn runs during operator review. Close the shared Exa
        // executor before the first turn that can see the channel ID.
        self.inbox.finish_search();
        eprintln!("Public search closed for this session.");
        self.publish(candidate, next)?;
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
    use std::{
        fs,
        os::unix::fs::{MetadataExt, PermissionsExt, symlink},
    };

    fn metadata() -> serde_json::Value {
        json!({"app_id":"ATEST","client_id":"123.456","account":"TEXAMPLE:UEXAMPLE","callback_port":3118})
    }

    fn load(dir: &Path, data: serde_json::Value) -> Result<Arc<App>> {
        let bytes = serde_json::to_vec(&data).unwrap();
        let file = dir.join("app");
        fs::write(&file, &bytes).unwrap();
        fs::set_permissions(&file, fs::Permissions::from_mode(0o600)).unwrap();
        App::load(
            &[
                file.display().to_string(),
                ContentDigest::of_bytes(&bytes).to_string(),
                dir.join("client").display().to_string(),
            ],
            dir.metadata().unwrap().uid(),
        )
    }

    #[test]
    fn discovery_advertises_only_the_public_slack_operation() {
        let dir = tempfile::tempdir().unwrap();
        let app = load(dir.path(), metadata()).unwrap();
        let info = app.setup();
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
        assert!(!app.secret_file.exists());
    }

    #[test]
    fn registration_is_local_pinned_and_never_supplies_a_route_or_grant() {
        let dir = tempfile::tempdir().unwrap();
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
            App::load(
                &[
                    dir.path().join("app").display().to_string(),
                    "0".repeat(64),
                    app.secret_file.display().to_string()
                ],
                app.uid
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
        let dir = tempfile::tempdir().unwrap();
        let app = load(dir.path(), metadata()).unwrap();
        let offer = app.profile.offer("CEXAMPLE", 20).unwrap();
        let target = offer.selected_read().unwrap().identity();
        let machine = MeerkatMachine::ephemeral();
        let auth = |realm: &str| {
            app.bind(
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
        assert!(app.install(&session, target).await.is_err());
        let private = dir.path().join("input");
        fs::write(&private, "local-test-canary\n").unwrap();
        fs::set_permissions(&private, fs::Permissions::from_mode(0o600)).unwrap();
        symlink(&private, &app.secret_file).unwrap();
        assert!(app.install(&session, target).await.is_err());
        fs::remove_file(&app.secret_file).unwrap();
        fs::rename(&private, &app.secret_file).unwrap();
        fs::set_permissions(&app.secret_file, fs::Permissions::from_mode(0o644)).unwrap();
        assert!(app.install(&session, target).await.is_err());
        fs::set_permissions(&app.secret_file, fs::Permissions::from_mode(0o600)).unwrap();
        app.install(&session, target).await.unwrap();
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
        fs::remove_file(&app.secret_file).unwrap();
        app.install(&session, target).await.unwrap();
    }
}
