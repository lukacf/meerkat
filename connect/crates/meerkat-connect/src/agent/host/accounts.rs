//! The operator signs in through Core's browser flow. Only the router
//! receives the resolver. The agent never receives a login link or account.
use super::{Result, Terminal};
use meerkat::{
    HostAuthService, HostConfinement, HostMcpAuthPhase, McpOAuthAttemptCleanup,
    McpOAuthBrowserLaunch, McpOAuthListenerCleanup, McpOAuthLoopbackBegin, TokenStoreBackend,
};
use meerkat_connect::fixed_http_read::FixedHttpRead;
use meerkat_core::{Config, RealmId};
use meerkat_mcp::McpAuthResolver;
use meerkat_runtime::MeerkatMachine;
use std::{
    sync::{Arc, OnceLock},
    time::Duration,
};

pub(super) struct Accounts {
    auth: HostAuthService,
    slack: Arc<OnceLock<super::slack::App>>,
    confinement: HostConfinement,
}

impl Accounts {
    pub(super) fn open(machine: &MeerkatMachine, config: &Config) -> Result<Self> {
        let confinement =
            HostConfinement::resolve(&config.confinement, Some(&std::env::current_dir()?))
                .map_err(|_| "Cannot determine the host's browser launch policy")?;
        let store = TokenStoreBackend::Ephemeral
            .open_with_refresh_authority()
            .map_err(|_| "Cannot open the session's account store")?;
        let auth = HostAuthService::new(store, machine.provider_auth_runtime_authority())
            .with_mcp_realm(RealmId::parse("connect")?);
        let slack = Arc::new(OnceLock::new());
        Ok(Self {
            auth: super::slack::bind(slack.clone(), auth),
            confinement,
            slack,
        })
    }

    pub(super) fn register_slack(&mut self, app: super::slack::App) -> Result<()> {
        self.slack
            .set(app)
            .map_err(|_| "A Slack app is already registered for this session".into())
    }

    pub(super) fn slack(&self) -> Option<&super::slack::App> {
        self.slack.get()
    }

    pub(super) fn resolver(&self) -> Result<Arc<dyn McpAuthResolver>> {
        let resolver = self
            .auth
            .mcp_oauth_authority()
            .map_err(|_| "Cannot open the session's MCP account resolver")?;
        Ok(Arc::new(resolver))
    }

    pub(super) async fn status(&self, read: &FixedHttpRead) -> Result<HostMcpAuthPhase> {
        let target = read.identity();
        let expected = target
            .expected_account()
            .ok_or("Missing reviewed account")?;
        let status = self
            .auth
            .mcp_status(target)
            .await
            .map_err(|_| "Account status unavailable")?;
        if status.phase == HostMcpAuthPhase::Authorized
            && status.account_id.as_deref() != Some(expected)
        {
            return Err("Cannot confirm the reviewed account".into());
        }
        Ok(status.phase)
    }

    pub(super) async fn logout(&self, read: &FixedHttpRead) -> Result<()> {
        self.auth
            .mcp_logout(read.identity())
            .await
            .map_err(|_| "Local sign-out unconfirmed")?;
        if self.status(read).await? != HostMcpAuthPhase::AuthorizationRequired {
            return Err("Local sign-out unconfirmed".into());
        }
        Ok(())
    }

    pub(super) async fn sign_in(&self, read: &FixedHttpRead, terminal: &Terminal) -> Result<()> {
        if self.status(read).await? == HostMcpAuthPhase::Authorized {
            return Ok(());
        }
        eprintln!("Sign in through your browser. Keep credentials and login links out of chat.");
        terminal
            .confirm(&format!("login {}", read.server().name))
            .await?;
        if read.identity().server_url() == super::slack::ENDPOINT {
            let app = self
                .slack()
                .ok_or("Slack requires a reviewed registration")?;
            super::slack::install(app, &self.auth, read.identity()).await?;
        }
        let guard = self.confinement.launch_guard();
        self.browser_login(read, terminal.interrupted(), move |url| {
            meerkat::open_system_browser_guarded(&url, guard.as_deref())
        })
        .await
    }

    async fn browser_login(
        &self,
        read: &FixedHttpRead,
        interrupted: impl Future<Output = ()>,
        open: impl FnOnce(String) -> std::io::Result<()> + Send + 'static,
    ) -> Result<()> {
        let mut pending = match self
            .auth
            .mcp_begin_loopback_login(read.identity(), None)
            .await
        {
            Ok(McpOAuthLoopbackBegin::Started(pending)) => pending,
            Ok(McpOAuthLoopbackBegin::Joined(_)) => {
                return Err("Sign-in already in progress".into());
            }
            Err(_) => return Err("Could not begin browser sign-in".into()),
        };
        // Borrow the pending login so even an interrupted wait can join the
        // listener and resolve the attempt through its original owner.
        let completed = tokio::select! {
            biased;
            _ = interrupted => false,
            result = async {
                if pending.launch_browser(open).await != McpOAuthBrowserLaunch::Launched {
                    return false;
                }
                pending.complete_until(tokio::time::Instant::now() + Duration::from_secs(180)).await.is_ok()
            } => result,
        };
        let closed = pending.close().await;
        if !completed
            || !matches!(closed.attempt, McpOAuthAttemptCleanup::Consumed)
            || !matches!(closed.listener, McpOAuthListenerCleanup::Joined(_))
            || self.status(read).await? != HostMcpAuthPhase::Authorized
        {
            return Err("Sign-in unconfirmed. Check account status before retrying".into());
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use meerkat::test_fixtures::mcp_oauth::{McpOAuthFixture, SUBJECT, follow_authorize_url};
    use meerkat_connect::embedded::{Id, ServiceAccess};
    use meerkat_core::{
        McpServerConfig,
        mcp_config::{McpServerAccess, McpTransportConfig},
    };

    fn reviewed(peer: &McpOAuthFixture, account: &str) -> FixedHttpRead {
        let mut config =
            McpServerConfig::streamable_http("tickets", peer.mcp_url(), Default::default());
        let McpTransportConfig::Http(http) = &mut config.transport else {
            unreachable!()
        };
        http.oauth_account = Some(account.to_owned());
        config.access = Some(McpServerAccess::allowing(["echo"]));
        config
            .tool_names
            .insert("echo".into(), "tickets_today".into());
        FixedHttpRead::reviewed(
            config,
            ServiceAccess {
                operation: Id::new("tickets.read").unwrap(),
                resource: Id::new("launch").unwrap(),
            },
            Id::new("report").unwrap(),
            Duration::from_secs(600),
        )
        .unwrap()
    }

    async fn login(accounts: &Accounts, read: &FixedHttpRead) -> Result<()> {
        let handle = tokio::runtime::Handle::current();
        accounts
            .browser_login(read, std::future::pending(), move |url| {
                handle.block_on(follow_authorize_url(&url))
            })
            .await
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn expected_account_is_local_to_this_host_and_logout_removes_it() {
        let peer = McpOAuthFixture::spawn().await.unwrap();
        let read = reviewed(&peer, SUBJECT);
        let machine = MeerkatMachine::ephemeral();
        let accounts = Accounts::open(&machine, &Config::default()).unwrap();
        let _resolver = accounts.resolver().unwrap();
        assert_eq!(
            accounts.status(&read).await.unwrap(),
            HostMcpAuthPhase::AuthorizationRequired
        );
        assert!(peer.request_paths().is_empty());
        login(&accounts, &read).await.unwrap();
        assert_eq!(
            accounts.status(&read).await.unwrap(),
            HostMcpAuthPhase::Authorized
        );
        let other = Accounts::open(&MeerkatMachine::ephemeral(), &Config::default()).unwrap();
        assert_eq!(
            other.status(&read).await.unwrap(),
            HostMcpAuthPhase::AuthorizationRequired
        );
        accounts.logout(&read).await.unwrap();
        assert_eq!(
            accounts.status(&read).await.unwrap(),
            HostMcpAuthPhase::AuthorizationRequired
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn interruption_retires_the_attempt_and_a_different_subject_cannot_sign_in() {
        let peer = McpOAuthFixture::spawn().await.unwrap();
        let read = reviewed(&peer, "different-account");
        let machine = MeerkatMachine::ephemeral();
        let accounts = Accounts::open(&machine, &Config::default()).unwrap();
        assert!(
            accounts
                .browser_login(&read, std::future::ready(()), |_| {
                    panic!("interrupted before browser launch")
                })
                .await
                .is_err()
        );
        assert!(
            accounts
                .auth
                .mcp_status(read.identity())
                .await
                .unwrap()
                .attempt
                .is_none()
        );
        let err = login(&accounts, &read).await.unwrap_err();
        assert!(!err.to_string().contains(SUBJECT));
        assert!(peer.request_paths().iter().any(|path| path == "/authorize"));
        assert_eq!(
            accounts.status(&read).await.unwrap(),
            HostMcpAuthPhase::AuthorizationRequired
        );
    }
}
