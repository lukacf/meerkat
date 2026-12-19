//! A single operator-confirmed inspection, before the destination is bound.
//! Core owns the temporary login. The reviewed read will have a separate
//! Known account login, even if the operator picks the same subject.

pub(crate) mod inputs;

use super::Accounts;
use meerkat::{
    HostAuthError, HostAuthService, HostConfinement, HostMcpAuthPhase, McpAuthMode,
    McpOAuthBrowserLaunch, McpOAuthError, McpOAuthLoopbackBegin, McpServerIdentity,
};
use meerkat_auth_core::connector_oauth::AccountVerification;
use meerkat_core::{
    Config, McpServerConfig, ToolDef,
    mcp_config::{McpOAuthAccountSelection, McpTransportConfig},
};
use meerkat_mcp::{
    HttpEgressProfile, McpConnectAttempt, McpConnection, McpLocalTermination, McpRemoteSession,
};
use serde_json::{Value, json};
use std::{collections::BTreeSet, sync::Arc, time::Duration};
use tokio::time::timeout;

#[derive(Debug, serde::Serialize)]
#[serde(rename_all = "snake_case")]
enum Failure {
    Unavailable,
    SignIn,
    Verification,
    Listing,
}

/// Startup review supplies the exact endpoint the operator confirmed.
pub(crate) async fn lookup_account(project: &str, config: &Config, url: &str) -> Value {
    lookup_with(project, config, url, |confinement| {
        let guard = confinement.launch_guard();
        move |url: String| meerkat::open_system_browser_guarded(&url, guard.as_deref())
    })
    .await
}

async fn lookup_with<F>(
    project: &str,
    config: &Config,
    url: &str,
    opener: impl FnOnce(&HostConfinement) -> F,
) -> Value
where
    F: FnOnce(String) -> std::io::Result<()> + Send + 'static,
{
    let lookup = async {
        // No destination directory, access grant, router or member session.
        let (resolver, owner) =
            Accounts::open(project, None, config).map_err(|_| Failure::Unavailable)?;
        let mut server =
            McpServerConfig::streamable_http("account-lookup", url, Default::default());
        let McpTransportConfig::Http(http) = &mut server.transport else {
            return Err(Failure::Unavailable);
        };
        http.oauth_account_selection = Some(McpOAuthAccountSelection::Discover);
        let target = McpServerIdentity::from_config(&server).map_err(|_| Failure::Unavailable)?;
        // Leave room inside the browser request for Core's bounded listing and close.
        let account = timeout(
            Duration::from_secs(200),
            sign_in(&owner.auth, &target, opener(&owner.confinement)),
        )
        .await
        .map_err(|_| Failure::SignIn)??;

        // Stored mode cannot start a second login. Close the unregistered
        // connection before inspecting even the first untrusted name.
        let attempt = McpConnectAttempt::new();
        let bound = Duration::from_secs(5);
        let Ok(Ok((connection, tools))) = timeout(
            Duration::from_secs(25),
            McpConnection::connect_and_enumerate_in_attempt(
                &server,
                McpAuthMode::Stored,
                Some(resolver),
                None,
                &HttpEgressProfile::trusted_host(),
                &attempt,
            ),
        )
        .await
        else {
            let _ = attempt.settle(bound).await;
            return Err(Failure::Listing);
        };
        let closed = connection.close_in_attempt(&attempt, bound).await;
        if closed.local != McpLocalTermination::Joined
            || closed.remote_session == McpRemoteSession::Unconfirmed
        {
            return Err(Failure::Listing);
        }
        listing(url, &account, &tools)
    };
    lookup
        .await
        .unwrap_or_else(|failure| json!({"url":url, "lookup_failed":failure}))
}

async fn sign_in(
    auth: &HostAuthService,
    target: &McpServerIdentity,
    open: impl FnOnce(String) -> std::io::Result<()> + Send + 'static,
) -> Result<String, Failure> {
    let pending = match auth.mcp_begin_loopback_login(target, None).await {
        Ok(McpOAuthLoopbackBegin::Started(pending)) => pending,
        Err(HostAuthError::McpOAuth(McpOAuthError::Verification(_))) => {
            return Err(Failure::Verification);
        }
        _ => return Err(Failure::Unavailable),
    };
    if !matches!(
        timeout(Duration::from_secs(15), pending.launch_browser(open)).await,
        Ok(McpOAuthBrowserLaunch::Launched)
    ) {
        let _ = pending.close().await;
        return Err(Failure::SignIn);
    }
    let completed =
        pending
            .complete(Duration::from_secs(180))
            .await
            .map_err(|error| match error {
                McpOAuthError::Verification(_) => Failure::Verification,
                _ => Failure::SignIn,
            })?;
    let status = auth
        .mcp_status(target)
        .await
        .map_err(|_| Failure::Unavailable)?;
    if status.phase != HostMcpAuthPhase::Authorized
        || status.account_verification != Some(AccountVerification::Verified)
        || completed.account_verification != AccountVerification::Verified
        || status.account_id != completed.account_id
    {
        return Err(Failure::Verification);
    }
    status
        .account_id
        .filter(|account| valid_subject(account))
        .ok_or(Failure::Verification)
}

fn valid_subject(account: &str) -> bool {
    (1..=255).contains(&account.len()) && account.bytes().all(|b| b.is_ascii_graphic())
}

fn listing(url: &str, account: &str, tools: &[Arc<ToolDef>]) -> Result<Value, Failure> {
    // Reject collisions even with a hidden or app-only operation.
    let mut seen = BTreeSet::new();
    let mut names = Vec::new();
    let mut hints = Vec::new();
    let mut remaining = 128;
    for tool in tools {
        let name = tool.name.as_str();
        if !seen.insert(name) {
            return Err(Failure::Listing);
        }
        if !tool.audience.allows_model() {
            continue;
        }
        if names.len() >= 128
            || !(1..=64).contains(&name.len())
            || !name.bytes().enumerate().all(|(i, b)| {
                b.is_ascii_alphanumeric() || b == b'_' || (i > 0 && matches!(b, b'.' | b'-'))
            })
        {
            return Err(Failure::Listing);
        }
        names.push(name);
        // A missing hint never removes a selectable operation. Only offer
        // complete field lists, even when near the response limit.
        if remaining > 0
            && let Some(fields) = inputs::fields(&tool.input_schema)
            && fields.len() <= remaining
        {
            remaining -= fields.len();
            hints.push(json!({"operation":name, "fields":fields}));
        }
    }
    if names.is_empty() {
        return Err(Failure::Listing);
    }
    let mut result = json!({"url":url, "account":account, "operations":names});
    if !hints.is_empty() {
        result["inputs"] = Value::Array(hints);
    }
    Ok(result)
}

#[cfg(test)]
mod tests;
