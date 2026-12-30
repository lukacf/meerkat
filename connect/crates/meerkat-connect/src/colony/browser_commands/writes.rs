//! One destination-approved service per declared scope. A route can only
//! produce proposals. Only a fresh decision on verified workflow evidence
//! can spend the operator's approval, and Core still has to admit the call.
use super::{Effect, Host, Plan, Result, Review, STALE, runs, write_proposals};
use crate::{ContentDigest, Id, browser_registry::Endpoint, release_run};
use meerkat::{HostMcpAuthPhase, HostMcpAuthStatus, McpAuthMode};
use meerkat_auth_core::connector_oauth::AccountVerification;
use meerkat_connect::{
    portable::{
        publication::ServiceWriteRequest,
        write_grant::{WriteGrant, alias, public_server},
    },
    provisioning::write::{
        WriteDestination, WriteError, WriteLedger, WriteProposal, WriteReceipt, WriteRoute,
        WriteRouteReview, WriteStatus,
    },
};
use meerkat_core::{SessionId, ToolDef};
use meerkat_mcp::{
    HttpEgressProfile, McpAuthResolver, McpConnectAttempt, McpConnection, McpLocalTermination,
    McpRemoteSession,
};
use meerkat_mob::MobRun;
use serde::Deserialize;
use serde_json::{Value, json};
use std::{collections::BTreeSet, sync::Arc, time::Duration};

const STORAGE: &str =
    "Could not verify the saved write routes or decisions. Check this destination.";
const INSPECT: &str =
    "Could not verify the selected service operation. Check the endpoint and exact operation name.";
const LOGIN: &str = "Sign in to the selected account and review the write again.";
const DECIDED: &str = "This proposal already has a decision. Check the saved receipt.";
const UNKNOWN: &str = "The service outcome is unconfirmed. Check the saved receipt and the service before taking any further action.";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Addition {
    member: Id,
    operation: Id,
    resource: Id,
    purpose: Id,
    raw_operation: Id,
    #[serde(default, deserialize_with = "present")]
    identity: Option<Id>,
    #[serde(default, deserialize_with = "present")]
    tool: Option<Id>,
    #[serde(default, deserialize_with = "present")]
    url: Option<String>,
    confirm: String,
}

fn present<'de, D: serde::Deserializer<'de>, T: Deserialize<'de>>(
    input: D,
) -> std::result::Result<Option<T>, D::Error> {
    T::deserialize(input).map(Some)
}

fn ledger(host: &Host<'_>) -> Result<WriteLedger> {
    if !host.review.allow_public || host.review.writes.is_empty() {
        return Err(STALE);
    }
    WriteLedger::open(host.generation).map_err(|_| STORAGE)
}

fn matches_scope(scope: &ServiceWriteRequest, dest: &WriteDestination) -> bool {
    scope.member == dest.member
        && scope.operation == dest.operation
        && scope.resource == dest.resource
        && scope.purpose == dest.purpose
}

fn routes(host: &Host<'_>, ledger: &WriteLedger) -> Result<Vec<Arc<WriteRoute>>> {
    let routes = ledger.routes().map_err(|_| STORAGE)?;
    let mut seen = BTreeSet::new();
    for route in &routes {
        let d = route.destination();
        let scope = host
            .review
            .writes
            .iter()
            .find(|s| matches_scope(s, d))
            .ok_or(STORAGE)?;
        if d.project.as_str() != host.inputs.options.project
            || !seen.insert((&d.member, &d.operation, &d.resource, &d.purpose))
            || d.tool != alias(scope)
            || (d.account.is_none() && d.server.as_str() != public_server(scope))
        {
            return Err(STORAGE);
        }
    }
    Ok(routes)
}

struct Source {
    identity: String,
    tool: String,
    url: String,
    // Only optional accounts have the member-specific Core server gate.
    account: Option<(Id, String)>,
}

impl Source {
    fn view(&self) -> Result<Value> {
        Ok(
            json!({"identity":self.identity,"tool":self.tool,"origin":origin(&self.url)?,
            "account_required":self.account.is_some()}),
        )
    }
}

fn origin(url: &str) -> Result<String> {
    let parsed = url::Url::parse(url).map_err(|_| STALE)?;
    if parsed.scheme() != "https" || parsed.domain().is_none() {
        return Err(STALE);
    }
    Ok(parsed.origin().ascii_serialization())
}

fn sources(host: &Host<'_>) -> Vec<Source> {
    let mut sources = Vec::new();
    let review = host.review;
    for (identity, tool) in review.roster.required_tools().chain(
        review
            .available
            .iter()
            .map(|r| (r.identity.as_str(), r.name.as_str())),
    ) {
        if let Some(public) = review.public_reads.get(tool)
            && let Some(url) = public["url"].as_str()
        {
            sources.push(Source {
                identity: identity.to_owned(),
                tool: tool.to_owned(),
                url: url.to_owned(),
                account: None,
            });
        }
    }
    if let Some(accounts) = host.accounts {
        for row in &review.available {
            if let Some(server) = &row.mcp_server
                && !server.as_str().starts_with("connect_write_")
                && accounts.optional_account(server)
                && let Ok(target) = accounts.target(server)
                && let Some(account) = target.expected_account()
            {
                sources.push(Source {
                    identity: row.identity.to_string(),
                    tool: row.name.to_string(),
                    url: target.server_url().to_owned(),
                    account: Some((server.clone(), account.to_owned())),
                });
            }
        }
    }
    sources
}

// Recheck the destination's actual Known account and owner on both passes.
// Merely having access to a read, even on this server, never permits a write.
async fn account(
    host: &Host<'_>,
    destination: &WriteDestination,
) -> Result<Option<Box<HostMcpAuthStatus>>> {
    let Some(expected) = &destination.account else {
        return Ok(None);
    };
    let owner = host.accounts.ok_or(STALE)?;
    if !sources(host).iter().any(|s| {
        s.identity == destination.member.as_str()
            && s.url == destination.url
            && s.account.as_ref().is_some_and(|(server, account)| {
                server == &destination.server && account == expected
            })
    }) {
        return Err(STALE);
    }
    let status = owner.status(&destination.server).await?;
    if status.phase != HostMcpAuthPhase::Authorized
        || status.attempt.is_some()
        || status.account_verification != Some(AccountVerification::Verified)
        || status.account_id.as_deref() != Some(expected.as_str())
    {
        return Err(LOGIN);
    }
    Ok(Some(Box::new(status)))
}

fn resolver(
    host: &Host<'_>,
    destination: &WriteDestination,
) -> Result<Option<Arc<dyn McpAuthResolver>>> {
    if destination.account.is_some() {
        Ok(Some(
            host.accounts.ok_or(STALE)?.write_resolver().ok_or(LOGIN)?,
        ))
    } else {
        Ok(None)
    }
}

impl Addition {
    fn destination(
        &self,
        review: &Review,
        project: &str,
        sources: Vec<Source>,
    ) -> Result<(WriteDestination, Value)> {
        let scope = review
            .writes
            .iter()
            .find(|s| {
                self.member == s.member
                    && self.operation == s.operation
                    && self.resource == s.resource
                    && self.purpose == s.purpose
            })
            .ok_or(STALE)?;
        let (mut url, account, source) = match (&self.url, &self.identity, &self.tool) {
            (Some(url), None, None) => (url.clone(), None, json!({"url":url})),
            (None, Some(identity), Some(tool)) => {
                let mut matches = sources
                    .into_iter()
                    .filter(|s| s.identity == identity.as_str() && s.tool == tool.as_str());
                let s = matches.next().ok_or(STALE)?;
                if matches.next().is_some() || (s.account.is_some() && identity != &self.member) {
                    return Err(STALE);
                }
                (s.url, s.account, json!({"identity":identity,"tool":tool}))
            }
            _ => return Err(STALE),
        };
        let (server, account) = if let Some((server, account)) = account {
            let endpoint = url::Url::parse(&url).map_err(|_| STALE)?;
            let domain = endpoint.domain().ok_or(STALE)?;
            if endpoint.scheme() != "https" || self.confirm != format!("inspect {domain}") {
                return Err("Confirm the exact account service domain before inspection.");
            }
            (server, Some(account))
        } else {
            Endpoint::confirmed(url.clone(), &self.confirm)?;
            // Discovery also accepts a bare HTTPS origin. MCP expects the
            // canonical root slash, which must appear in the final review.
            url = url::Url::parse(&url).map_err(|_| STALE)?.to_string();
            (Id::new(public_server(scope)).map_err(|_| STALE)?, None)
        };
        let destination = WriteDestination {
            project: Id::new(project).map_err(|_| STALE)?,
            member: scope.member.clone(),
            operation: scope.operation.clone(),
            resource: scope.resource.clone(),
            purpose: scope.purpose.clone(),
            server,
            tool: alias(scope),
            url,
            account,
            raw_operation: self.raw_operation.clone(),
        };
        Ok((destination, source))
    }

    pub(super) async fn plan(&self, host: &Host<'_>) -> Result<Plan<'static>> {
        let ledger = ledger(host)?;
        let (destination, source) =
            self.destination(host.review, &host.inputs.options.project, sources(host))?;
        if routes(host, &ledger)?
            .iter()
            .any(|r| r.destination().tool == destination.tool)
        {
            return Err("This write scope already has a saved destination.");
        }
        let account = account(host, &destination).await?;
        host.check()?;
        let route = Box::pin(inspect(host, destination)).await?;
        host.check()?;
        let mut details = details("add_write_route", route.review());
        details["source"] = source;
        Ok(Plan {
            summary: "Recheck this operation and save its definition for this scope. Each write still requires a separate decision on the full payload.",
            details,
            account,
            effect: Effect::Write(Box::new(Decision::Register(route))),
        })
    }
}

fn select(destination: WriteDestination, tools: &[Arc<ToolDef>]) -> Result<Arc<WriteRoute>> {
    let mut matches = tools
        .iter()
        .filter(|t| t.name.as_str() == destination.raw_operation.as_str());
    let definition = matches.next().ok_or(INSPECT)?;
    if matches.next().is_some() || !definition.audience.allows_model() {
        return Err(INSPECT);
    }
    WriteRoute::new(destination, definition).map_err(|_| INSPECT)
}

// No login or invocation during inspection. Settle the unregistered transport
// before returning any untrusted description or schema to the operator.
async fn inspect(host: &Host<'_>, destination: WriteDestination) -> Result<Arc<WriteRoute>> {
    let config = destination.config().map_err(|_| INSPECT)?;
    let attempt = McpConnectAttempt::new();
    let close = Duration::from_secs(5);
    let resolver = resolver(host, &destination)?;
    let egress = resolver
        .as_ref()
        .and_then(|r| r.http_egress())
        .unwrap_or_else(HttpEgressProfile::trusted_host);
    let Ok(Ok((connection, tools))) = tokio::time::timeout(
        Duration::from_secs(25),
        McpConnection::connect_and_enumerate_in_attempt(
            &config,
            McpAuthMode::Stored,
            resolver,
            None,
            &egress,
            &attempt,
        ),
    )
    .await
    else {
        let _ = attempt.settle(close).await;
        return Err(INSPECT);
    };
    let matched = destination.matches_account(connection.operation_account());
    let closed = connection.close_in_attempt(&attempt, close).await;
    if !matched
        || closed.local != McpLocalTermination::Joined
        || closed.remote_session == McpRemoteSession::Unconfirmed
    {
        return Err(INSPECT);
    }
    select(destination, &tools)
}

fn details(operation: &str, route: &WriteRouteReview) -> Value {
    json!({"operation":operation,"destination":route.destination,
        "definition_sha256":route.definition_sha256,"provider_description":route.provider_description,
        "input_schema_json":route.input_schema.to_string()})
}

struct Item {
    proposal: WriteProposal,
    run_id: String,
    step: String,
    status: Option<WriteStatus>,
}

impl Item {
    fn view(&self) -> Value {
        let d = self.proposal.destination();
        json!({
            "member":d.member, "operation":d.operation, "resource":d.resource, "purpose":d.purpose,
            "proposal_id":self.proposal.digest(), "request_id":self.proposal.request_id(),
            "run_id":self.run_id, "step":self.step,
            "status":self.status.map_or_else(|| json!("pending"), |s| json!(s))
        })
    }

    fn plan(
        self,
        session: Option<SessionId>,
        account: Option<Box<HostMcpAuthStatus>>,
    ) -> Plan<'static> {
        let (operation, summary) = if session.is_some() {
            (
                "review_write",
                "Ask Core to authorize this single write. The service will receive the exact payload shown. This may have irreversible effects.",
            )
        } else {
            (
                "reject_write",
                "Reject this exact proposal permanently. No request will be sent to the service.",
            )
        };
        let review = self.proposal.review();
        let mut details = details(operation, &review.route);
        details["proposal_id"] = json!(self.proposal.digest());
        details["request_id"] = json!(self.proposal.request_id());
        details["arguments_json"] = json!(review.arguments.to_string());
        details["run_id"] = json!(self.run_id);
        details["step"] = json!(self.step);
        details["session"] = json!(session);
        let decision = match session {
            Some(session) => Decision::Execute(self.proposal, session),
            None => Decision::Reject(self.proposal),
        };
        Plan {
            summary,
            details,
            account,
            effect: Effect::Write(Box::new(decision)),
        }
    }
}

fn build(
    routes: &[Arc<WriteRoute>],
    evidence: &write_proposals::Proposal,
) -> Option<WriteProposal> {
    let route = routes.iter().find(|route| {
        let d = route.destination();
        d.member == evidence.member
            && d.operation == evidence.operation
            && d.resource == evidence.resource
            && d.purpose == evidence.purpose
    })?;
    route
        .propose(
            evidence.request_id.clone(),
            evidence.arguments_json.as_bytes(),
        )
        .ok()
}

async fn items(
    host: &Host<'_>,
    ledger: &WriteLedger,
    routes: &[Arc<WriteRoute>],
) -> Result<(Vec<Item>, bool)> {
    if routes.is_empty() {
        return Ok((Vec::new(), true));
    }
    let history = runs::list(host)
        .await
        .ok_or("The host could not verify workflow write proposals.")?;
    host.check()?;
    let result = history_items(host.review, ledger, routes, history)?;
    host.check()?;
    Ok(result)
}

const ITEM_LIMIT: usize = 32;

fn history_items(
    review: &Review,
    ledger: &WriteLedger,
    routes: &[Arc<WriteRoute>],
    history: Vec<MobRun>,
) -> Result<(Vec<Item>, bool)> {
    let mut items = Vec::new();
    let mut pending = 0;
    let mut complete = true;
    for run in write_proposals::completed(history)? {
        let Ok(record) = release_run::projection(&run) else {
            complete = false;
            continue;
        };
        if run.completed_at.is_none() {
            complete = false;
            continue;
        }
        for row in write_proposals::proposals(review, &run.run_id, &record) {
            let Some(proposal) = build(routes, &row) else {
                // Unconfigured scopes and invalid arguments cannot consume a slot.
                continue;
            };
            let receipt = ledger.status(proposal.request_id()).map_err(|_| STORAGE)?;
            let status = receipt.map(|r| checked_status(&proposal, &r)).transpose()?;
            // Scan oldest first. Insert at the boundary between pending
            // (oldest first) and decided (newest first). Only the oldest
            // receipt can be displaced. New arrivals never hide pending work.
            if items.len() == ITEM_LIMIT {
                if pending == ITEM_LIMIT {
                    return Ok((items, false));
                }
                items.pop();
                complete = false;
            }
            items.insert(
                pending,
                Item {
                    proposal,
                    run_id: row.run_id,
                    step: row.step,
                    status,
                },
            );
            if status.is_none() {
                pending += 1;
            }
        }
    }
    Ok((items, complete))
}

fn checked_status(proposal: &WriteProposal, receipt: &WriteReceipt) -> Result<WriteStatus> {
    if &receipt.request_id != proposal.request_id() || &receipt.digest != proposal.digest() {
        return Err(STORAGE);
    }
    Ok(receipt.status)
}

async fn inventory(host: &Host<'_>) -> Result<Value> {
    let ledger = ledger(host)?;
    let routes = routes(host, &ledger)?;
    let views = routes.iter().map(|route| {
        let d = route.destination();
        Ok(json!({"member":d.member,"operation":d.operation,"resource":d.resource,"purpose":d.purpose,
            "server":d.server,"tool":d.tool,"raw_operation":d.raw_operation,
            "origin":origin(&d.url)?,"account_required":d.account.is_some()}))
    }).collect::<Result<Vec<_>>>()?;
    let (proposals, complete) = items(host, &ledger, &routes).await?;
    let sources = sources(host)
        .iter()
        .filter_map(|s| s.view().ok())
        .collect::<Vec<_>>();
    Ok(json!({
        "write_scopes":host.review.writes,
        "write_sources":sources,
        "write_routes":views,
        "write_proposals_complete":complete,
        "write_proposals":proposals.iter().map(Item::view).collect::<Vec<_>>()
    }))
}

pub(super) async fn controls(host: &Host<'_>, controls: &mut Value) {
    if !host.review.allow_public || host.review.writes.is_empty() {
        return;
    }
    // A damaged receipt must not affect access to the colony's other
    // controls. Never report a missing decision when storage is uncertain.
    match inventory(host).await {
        Ok(Value::Object(fields)) => {
            if let Some(controls) = controls.as_object_mut() {
                controls.extend(fields);
            }
        }
        _ => {
            controls["write_error"] = json!(
                "Could not verify the write history. Refresh the colony before reviewing writes."
            )
        }
    }
}

pub(super) async fn plan(
    host: &Host<'_>,
    id: &ContentDigest,
    reject: bool,
) -> Result<Plan<'static>> {
    let ledger = ledger(host)?;
    let routes = routes(host, &ledger)?;
    let (proposals, _) = items(host, &ledger, &routes).await?;
    let item = proposals
        .into_iter()
        .find(|item| item.proposal.digest() == id)
        .ok_or(STALE)?;
    if item.status.is_some() {
        return Err(DECIDED);
    }
    host.check()?;
    if reject {
        return Ok(item.plan(None, None));
    }
    let d = item.proposal.destination();
    let account = account(host, d).await?;
    let member = meerkat_mobkit::member_comms_id::roster_member_id_for_identity(d.member.as_str());
    let session = host
        .runtime
        .mob_handle()
        .resolve_bridge_session_id(&member)
        .await
        .ok_or("The member has no serving session. Check the member before approving a write.")?;
    host.check()?;
    Ok(item.plan(Some(session), account))
}

pub(super) enum Decision {
    Register(Arc<WriteRoute>),
    Reject(WriteProposal),
    Execute(WriteProposal, SessionId),
}

impl Decision {
    // Only the pending review owner calls this after consuming the review ID,
    // reconstructing the exact step, and matching every displayed field.
    pub(super) async fn apply(self, host: &Host<'_>) -> Result<Value> {
        let ledger = ledger(host)?;
        let (proposal, receipt) = match self {
            Self::Register(route) => {
                ledger.register(route).map_err(|_| STORAGE)?;
                return Ok(
                    json!({"message":"Write destination saved. Review each proposed payload separately."}),
                );
            }
            Self::Reject(proposal) => {
                let receipt = ledger
                    .reject(&proposal, proposal.digest())
                    .map_err(|_| STORAGE)?;
                (proposal, receipt)
            }
            Self::Execute(proposal, session) => {
                let resolver = resolver(host, proposal.destination())?;
                let authority = Box::pin(WriteGrant::issue(
                    host.runtime, &session, &proposal, &host.review.writes,
                )).await.map_err(|_| "Core could not verify the member and current write gate. No write was sent.")?;
                host.check()?;
                let receipt = Box::pin(ledger.execute_checked(&proposal, proposal.digest(), resolver, &authority, || host.check().is_ok()))
                    .await.map_err(|error| match error {
                        WriteError::Decided => DECIDED,
                        WriteError::Definition | WriteError::Inspection => "The service, definition or account could not be verified. No write was sent.",
                        WriteError::Review => STALE,
                        _ => UNKNOWN,
                    })?;
                (proposal, receipt)
            }
        };
        let message = match checked_status(&proposal, &receipt)? {
            WriteStatus::Rejected => "Write rejected. No service request was sent.",
            WriteStatus::Refused => {
                "The destination or Core refused this write. No write was sent."
            }
            WriteStatus::Acknowledged => {
                "The service acknowledged this write. Check the service to verify its effect."
            }
            WriteStatus::Uncertain => UNKNOWN,
        };
        Ok(json!({"message":message,"write_receipt":receipt}))
    }
}

#[cfg(test)]
mod tests;
