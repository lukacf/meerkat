//! Trusted destination configuration. The portable team and agent messages
//! cannot supply routes, account names, server parameters or login callbacks.
use super::{DestinationReads, Id, Result};
use meerkat::{
    HostAuthService, HostConfinement, HostMcpAuthPhase, McpOAuthBrowserLaunch,
    McpOAuthLoopbackBegin, TokenStoreBackend,
};
use meerkat_connect::{hosted_read, portable::host::HostReads};
use std::{path::Path, sync::Arc, time::Duration};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum AccountAction {
    Status,
    Login,
    Logout,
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
    sources: &'a DestinationReads,
    confinement: HostConfinement,
}

pub(super) struct Owner {
    auth: HostAuthService,
    confinement: HostConfinement,
}

impl Owner {
    pub fn for_reads(self, sources: &DestinationReads) -> Accounts<'_> {
        Accounts {
            auth: self.auth,
            confinement: self.confinement,
            sources,
        }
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
            Some(dir) => TokenStoreBackend::File {
                root: dir.join("mcp-accounts"),
            },
        };
        let auth = HostAuthService::new(
            backend.open_with_refresh_authority()?,
            meerkat_runtime::MeerkatMachine::ephemeral().provider_auth_runtime_authority(),
        )
        .with_mcp_realm(meerkat_core::mob_realm_id(project)?);
        let resolver = Arc::new(auth.mcp_oauth_authority()?);
        Ok((resolver, Owner { auth, confinement }))
    }

    pub async fn command(&self, server: &Id, action: AccountAction) -> &'static str {
        let guard = self.confinement.launch_guard();
        self.account(server, action, move |url| {
            meerkat::open_system_browser_guarded(&url, guard.as_deref())
        })
        .await
    }

    async fn account(
        &self,
        server: &Id,
        action: AccountAction,
        open: impl FnOnce(String) -> std::io::Result<()> + Send + 'static,
    ) -> &'static str {
        let Some(binding) = self.sources.http_reads().get(server) else {
            return "Unknown HTTP route.";
        };
        let target = binding.read.identity();
        if action == AccountAction::Logout {
            return if self.auth.mcp_logout(target).await.is_ok() {
                "Signed out locally. Member grants and provider permissions are unchanged."
            } else {
                "Sign-out unconfirmed. Check /account before retrying."
            };
        }
        let Ok(status) = self.auth.mcp_status(target).await else {
            return "Account status unavailable.";
        };
        const SIGNED_IN: &str = "Account authorized. Check member grants separately with /reads.";
        match status.phase {
            HostMcpAuthPhase::Authorized => return SIGNED_IN,
            HostMcpAuthPhase::AuthorizationRequired if action == AccountAction::Status => {
                return "Account sign-in required.";
            }
            HostMcpAuthPhase::ReauthRequired if action == AccountAction::Status => {
                return "Account needs a new sign-in.";
            }
            _ => (),
        }
        let pending = match self.auth.mcp_begin_loopback_login(target, None).await {
            Ok(McpOAuthLoopbackBegin::Started(pending)) => pending,
            Ok(McpOAuthLoopbackBegin::Joined(_)) => return "Sign-in already in progress.",
            Err(_) => {
                return "Could not start sign-in. Verify the destination and account settings.";
            }
        };
        if pending.launch_browser(open).await == McpOAuthBrowserLaunch::Failed {
            let _ = pending.close().await;
            return "Could not confirm browser launch. Check /account before retrying.";
        }
        if pending.complete(Duration::from_secs(180)).await.is_ok()
            && self
                .auth
                .mcp_status(target)
                .await
                .is_ok_and(|s| s.phase == HostMcpAuthPhase::Authorized)
        {
            SIGNED_IN
        } else {
            "Sign-in unconfirmed. Check /account before retrying."
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::*;
    use super::AccountAction;
    use meerkat::test_fixtures::mcp_oauth::{
        ECHO_REPLY, ISSUED_SECRET_CANARIES, McpOAuthFixture, SUBJECT, follow_authorize_url,
    };
    use serde_json::json;

    const TEAM: &[u8] = include_bytes!("../../tests/fixtures/portable/team.json");
    const PROJECT: &str = "launch-brief";
    const DEST: &[u8] = include_bytes!("launch-brief.destination.json");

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
        let mut duplicate: Value =
            serde_json::from_slice(include_bytes!("launch-brief.snapshots.json")).unwrap();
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
        let base = include_bytes!("launch-brief.discovery.json");
        let file: Value =
            serde_json::from_slice(include_bytes!("launch-brief.github.json")).unwrap();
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
        let mut base: Value =
            serde_json::from_slice(include_bytes!("launch-brief.discovery.json")).unwrap();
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
        let state = tempfile::tempdir().unwrap();
        let server = Id::new("launch-documents").unwrap();
        let open = |state| {
            let (_, owner) = http::Accounts::attach(&sources, state, &Default::default()).unwrap();
            owner.unwrap()
        };
        let first = open(Some(state.path()));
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
            .await;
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

    #[cfg(target_os = "linux")]
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    #[ignore = "Run after building the portable_team example. Requires Python 3 and Linux."]
    async fn http_operator_processes() {
        let peer = McpOAuthFixture::spawn().await.unwrap();
        let binary = std::env::current_exe()
            .unwrap()
            .with_file_name("portable_team");
        assert!(
            binary.is_file(),
            "Build the example before running the operator exercise"
        );
        let output = std::process::Command::new("python3")
            .arg("-B")
            .arg("examples/portable_team/http_acceptance.py")
            .arg(binary)
            .arg(peer.mcp_url())
            .arg(SUBJECT)
            .arg(ECHO_REPLY)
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
        assert_eq!(
            peer.request_paths()
                .iter()
                .filter(|p| p.as_str() == "/authorize")
                .count(),
            2
        );
    }
}
