//! A single operator-approved collection for an already granted channel.
//! The member's fixed one-page MCP route never changes. Only this private
//! connection can follow a provider cursor or request a discovered thread.

mod pages;
#[cfg(test)]
mod tests;

use super::*;
use meerkat::{HostMcpAuthPhase, HostMcpAuthStatus, McpAuthMode};
use meerkat_auth_core::connector_oauth::AccountVerification;
use meerkat_connect::{
    portable::destination::{HttpBinding, matches_arguments},
    provisioning::slack::{ENDPOINT, OPERATION},
};
use meerkat_core::{ToolDef, mcp_config::McpServerAccess};
use meerkat_mcp::{
    HttpEgressProfile, McpConnectAttempt, McpConnection, McpLocalTermination, McpRemoteSession,
};
use std::{sync::Arc, time::SystemTime};

const THREAD: &str = "slack_read_thread";
const OPERATIONS: [&str; 2] = [OPERATION, THREAD];
const MAX_REQUESTS: usize = 100;
const MAX_MESSAGES: usize = 1_000;
const MAX_BYTES: usize = 512 * 1024;
const CHANGED: &str = "authority_changed";
const UNSUPPORTED: &str = "unsupported";
const PROVIDER: &str = "provider";
const CLOSE_BOUND: Duration = Duration::from_secs(5);

fn active(view: &Value) -> Option<&Value> {
    let [grant] = view["active"].as_array()?.as_slice() else {
        return None;
    };
    canonical_grant_id(grant["grant_id"].as_str()?)?;
    let now = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .ok()?
        .as_millis();
    (view["gated"] == true
        && view["complete"] == true
        && u128::from(grant["expires_at_ms"].as_u64()?) > now)
        .then_some(grant)
}

fn authorized(
    accounts: &Accounts<'_>,
    row: &Read,
    status: &HostMcpAuthStatus,
) -> Option<HttpBinding> {
    let server = row.mcp_server.as_ref()?;
    let binding = accounts.slack_history_binding(server)?;
    let target = binding.read.identity();
    let request = binding.read.request();
    (status.phase == HostMcpAuthPhase::Authorized
        && status.attempt.is_none()
        && status.account_verification == Some(AccountVerification::Verified)
        && status.account_id.is_some()
        && status.account_id.as_deref() == target.expected_account()
        && status.target.expected_account() == target.expected_account()
        && status.target.server_url() == ENDPOINT
        && status.target.server_name() == server.as_str()
        && binding.member == row.identity
        && request.tool == row.name.as_str()
        && request.access.operation == row.operation
        && request.access.resource == row.resource
        && request.purpose == row.purpose
        && binding.read.public_arguments() == &row.public_arguments)
        .then_some(binding)
}

pub(super) fn project(
    accounts: &Accounts<'_>,
    row: &Read,
    status: &HostMcpAuthStatus,
    view: &mut Value,
) {
    if active(view).is_some() && authorized(accounts, row, status).is_some() {
        view["can_read_slack_history"] = json!(true);
    }
}

pub(super) struct Collection<'a> {
    row: &'a Read,
    grant: Value,
    channel: &'a str,
    workspace: String,
    limit: u64,
}

pub(super) fn review<'a>(
    row: &'a Read,
    status: HostMcpAuthStatus,
    view: Value,
) -> Result<Plan<'a>> {
    if view["can_read_slack_history"] != true {
        return Err(STALE);
    }
    let grant = active(&view).ok_or(STALE)?.clone();
    let (workspace, _) = status
        .account_id
        .as_deref()
        .and_then(|subject| subject.split_once(':'))
        .ok_or(STALE)?;
    let workspace = workspace.to_owned();
    let args = row.public_arguments.as_map();
    let channel = args
        .get("channel_id")
        .and_then(Value::as_str)
        .ok_or(STALE)?;
    let limit = args.get("limit").and_then(Value::as_u64).ok_or(STALE)?;
    let mut details = access_details(&Operation::SlackHistory {}, view);
    details["history"] = json!({
        "channel_id": channel, "limit":limit, "operations":OPERATIONS,
        "max_requests":MAX_REQUESTS, "max_messages":MAX_MESSAGES, "max_bytes":MAX_BYTES,
    });
    Ok(Plan {
        summary: "Read this public channel and its thread replies once with the signed-in Slack account. The host follows provider cursors and parent timestamps. Only a complete bounded result goes to this browser. The member keeps its one-page access.",
        details,
        account: Some(Box::new(status)),
        effect: Effect::SlackHistory(Box::new(Collection {
            row,
            grant,
            channel,
            workspace,
            limit,
        })),
    })
}

fn supports(tools: &[Arc<ToolDef>], operation: &str, arguments: &Value) -> bool {
    let Some(tool) = tools.iter().find(|tool| tool.name.as_str() == operation) else {
        return false;
    };
    let schema = &tool.input_schema;
    let properties = &schema["properties"];
    schema["type"] == "object"
        && properties["channel_id"]["type"] == "string"
        && properties["limit"]["type"] == "integer"
        && properties["cursor"]["type"] == "string"
        && (operation == OPERATION
            || (operation == THREAD && properties["message_ts"]["type"] == "string"))
        && matches_arguments(tools, operation, arguments)
}

impl Collection<'_> {
    // Re-read the live Meta grant and the registered account before every
    // operation and release. Regranting the same tool cannot resume this read.
    async fn check(&self, host: &Host<'_>) -> Result<HttpBinding> {
        let accounts = host.accounts.ok_or(CHANGED)?;
        let server = self.row.mcp_server.as_ref().ok_or(CHANGED)?;
        let status = accounts.status(server).await.map_err(|_| CHANGED)?;
        let binding = authorized(accounts, self.row, &status).ok_or(CHANGED)?;
        let list = host.grants(self.row).await.map_err(|_| CHANGED)?;
        let view = read_view(host.review, self.row, &list, host.accounts);
        host.check().map_err(|_| CHANGED)?;
        if active(&view) != Some(&self.grant) {
            return Err(CHANGED);
        }
        Ok(binding)
    }

    async fn collect(
        &self,
        host: &Host<'_>,
        requests: &mut usize,
        attempt: &McpConnectAttempt,
    ) -> Result<Vec<Value>> {
        let binding = self.check(host).await?;
        let server = self.row.mcp_server.as_ref().ok_or(CHANGED)?;
        let resolver = host
            .accounts
            .and_then(|owner| owner.slack_history_resolver(server))
            .ok_or(CHANGED)?;
        // A new connection, never mounted on a session. Keep the exact
        // origin, account and transport. Permit only the two reviewed names.
        let mut config = binding.read.server().clone();
        config.access = Some(McpServerAccess::allowing(OPERATIONS));
        config.tool_names.clear();
        let (connection, tools) = McpConnection::connect_and_enumerate_in_attempt(
            &config,
            McpAuthMode::Stored,
            Some(resolver),
            None,
            &HttpEgressProfile::trusted_host(),
            attempt,
        )
        .await
        .map_err(|_| PROVIDER)?;
        let result = self.read(host, requests, &connection, &tools).await;
        let closed = connection.close_in_attempt(attempt, CLOSE_BOUND).await;
        let messages = result?;
        if closed.local != McpLocalTermination::Joined
            || closed.remote_session == McpRemoteSession::Unconfirmed
        {
            return Err(PROVIDER);
        }
        self.check(host).await?;
        Ok(messages)
    }

    async fn read(
        &self,
        host: &Host<'_>,
        requests: &mut usize,
        connection: &McpConnection,
        tools: &[Arc<ToolDef>],
    ) -> Result<Vec<Value>> {
        let mut pages = pages::Pages::new(self.channel, &self.workspace, self.limit);
        while let Some((operation, args)) = pages.next() {
            if *requests >= MAX_REQUESTS {
                return Err("request_limit");
            }
            if !supports(tools, operation, &args) {
                return Err(UNSUPPORTED);
            }
            self.check(host).await?;
            *requests += 1;
            let blocks = connection
                .call_tool(operation, &args)
                .await
                .map_err(|_| PROVIDER)?;
            pages.accept(&blocks)?;
        }
        pages.finish()
    }

    pub(super) async fn execute(&self, host: &Host<'_>, review_id: Uuid) -> Value {
        let mut requests = 0;
        let attempt = McpConnectAttempt::new();
        let result = tokio::time::timeout(
            Duration::from_secs(220),
            self.collect(host, &mut requests, &attempt),
        )
        .await
        .unwrap_or(Err("timeout"));
        if result.is_err() {
            attempt.cancel();
            let _ = attempt.settle(CLOSE_BOUND).await;
        }
        self.receipt(review_id, requests, result)
    }

    fn receipt(&self, review_id: Uuid, requests: usize, result: Result<Vec<Value>>) -> Value {
        let complete = result.is_ok();
        let (reason, messages) = match result {
            Ok(messages) => ("exhausted", messages),
            Err(reason) => (reason, vec![]),
        };
        json!({"slack_history":{
            "review_id":review_id, "identity":self.row.identity, "tool":self.row.name,
            "channel_id":self.channel, "complete":complete, "reason":reason,
            "requests":requests, "messages":messages,
        }})
    }
}
