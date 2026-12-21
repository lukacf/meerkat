//! A browser-approved operator call retains the source member's real Core
//! grant subject. Its private MCP route is never installed in a session.
//! The executor durably claims the exact proposal before consuming this
//! authority. Core closes the one-call grant before any service effect.

use super::{DurableAgentSpec, host::HostError, publication::ServiceWriteRequest};
use crate::provisioning::write::{WriteAuthority, WriteDestination, WriteError, WriteProposal};
use meerkat_core::{
    SessionId,
    approval::decision::DecisionReference,
    tool_grant::{
        REQUEST_TOOL_GRANT_TOOL, SessionToolGrants, ToolGrantCall, ToolGrantIssuer,
        ToolGrantSubject, ToolGrantTarget,
    },
};
use meerkat_mob::{MemberToolGrant, MobDefinition, MobHandle};
use meerkat_mobkit::{UnifiedRuntime, member_comms_id::roster_member_id_for_identity};
use meerkat_runtime::{
    MeerkatMachine,
    tool_grant::{
        RuntimeSessionToolGrants, StoredToolGrant, ToolGrantRevocation, ToolGrantStatus,
        ToolGrantWindow,
    },
};
use std::{
    collections::BTreeSet,
    sync::{Arc, OnceLock},
    time::Duration,
};
use toolkit_package::{ContentDigest, Id};

/// The public operator route owns a dormant server gate per declaration.
/// Ids cannot contain NUL. No endpoint or tool is mounted by this name.
pub fn public_server(request: &ServiceWriteRequest) -> String {
    let key = format!(
        "{}\0{}\0{}\0{}",
        request.member, request.operation, request.resource, request.purpose
    );
    let digest = ContentDigest::of_bytes(key.as_bytes());
    format!("connect_write_public_{}", &digest.as_str()[..32])
}

/// The private operator alias names the exact write scope in Core grants.
/// The member catalog must never publish this name.
pub fn alias(scope: &ServiceWriteRequest) -> String {
    let digest = ContentDigest::of_bytes(serde_json::json!(scope).to_string().as_bytes());
    format!("connect_write_{}", &digest.as_str()[..32])
}

pub(super) fn reserve(
    definition: &mut MobDefinition,
    roster: &[DurableAgentSpec],
    requests: &[ServiceWriteRequest],
) -> Result<(), HostError> {
    for request in requests {
        let member = roster
            .iter()
            .find(|row| row.identity.as_str() == request.member.as_str())
            .ok_or(HostError::UnresolvedGate)?;
        let tools = &mut definition
            .profiles
            .get_mut(&member.profile)
            .and_then(|profile| profile.as_inline_mut())
            .ok_or(HostError::UnresolvedGate)?
            .tools;
        let server = public_server(request);
        if tools.mcp_servers.iter().any(|config| {
            config.name == server
                || config
                    .tool_names
                    .values()
                    .any(|alias| alias.starts_with("connect_write_"))
        }) || !tools.grant_gated.mcp_servers.insert(server)
        {
            return Err(HostError::UnresolvedGate);
        }
        if !tools
            .deny
            .iter()
            .any(|name| name == REQUEST_TOOL_GRANT_TOOL)
        {
            tools.deny.push(REQUEST_TOOL_GRANT_TOOL.into());
        }
    }
    Ok(())
}

/// A single confirmation bound to the member and proposal reviewed by the
/// host. Creating it does not publish a grant or contact a service.
pub struct WriteGrant {
    owner: Arc<MeerkatMachine>,
    handle: MobHandle,
    session: SessionId,
    digest: ContentDigest,
    request_id: Id,
    used: OnceLock<()>,
}

fn declared(
    project: &str,
    destination: &WriteDestination,
    requests: &[ServiceWriteRequest],
) -> bool {
    project == destination.project.as_str()
        && requests.iter().any(|r| {
            r.member == destination.member
                && r.operation == destination.operation
                && r.resource == destination.resource
                && r.purpose == destination.purpose
                && destination.tool == alias(r)
                && if destination.account.is_none() {
                    destination.server.as_str() == public_server(r)
                } else {
                    !destination.server.as_str().starts_with("connect_write_")
                }
        })
}

impl WriteGrant {
    /// Call only after rechecking the explicit operator confirmation. Pass
    /// the declaration list of the running deployment, never browser input.
    pub async fn issue(
        runtime: &UnifiedRuntime,
        session: &SessionId,
        proposal: &WriteProposal,
        requests: &[ServiceWriteRequest],
    ) -> Result<Self, WriteError> {
        let destination = proposal.destination();
        let handle = runtime.mob_handle();
        if !declared(handle.mob_id().as_str(), destination, requests) {
            return Err(WriteError::Authority);
        }
        let owner = runtime
            .mob_runtime()
            .session_service()
            .ok_or(WriteError::Authority)?
            .acquire_runtime_adapter(None)
            .map_err(|_| WriteError::Authority)?
            .ok_or(WriteError::Authority)?;
        let grant = Self {
            owner,
            handle,
            session: session.clone(),
            digest: proposal.digest().clone(),
            request_id: proposal.request_id().clone(),
            used: OnceLock::new(),
        };
        grant.check(proposal).await?;
        Ok(grant)
    }

    async fn check(&self, proposal: &WriteProposal) -> Result<(), WriteError> {
        let route = proposal.destination();
        let identity = roster_member_id_for_identity(route.member.as_str());
        let gate = self
            .handle
            .member_grant_gate(&identity)
            .await
            .map_err(|_| WriteError::Authority)?;
        let running = self
            .owner
            .tool_grant_gate(&self.session)
            .await
            .ok_or(WriteError::Authority)?;
        let server = route.server.as_str();
        if !gate.gated.mcp_servers.contains(server)
            || !running.gate.gated_servers.contains(server)
            || gate.gated.tools.contains(route.tool.as_str())
            || running.gate.gated.contains(route.tool.as_str())
            || (route.account.is_none()
                && (gate.configured_servers.contains(server)
                    || running.attached_servers.contains(server)))
            || self
                .handle
                .resolve_bridge_session_id(&identity)
                .await
                .as_ref()
                != Some(&self.session)
        {
            return Err(WriteError::Authority);
        }
        Ok(())
    }
}

fn target(server: &str, tool: &str) -> ToolGrantTarget {
    ToolGrantTarget::McpServer {
        server: server.to_owned(),
        tools: Some(BTreeSet::from([tool.into()])),
    }
}

#[async_trait::async_trait]
impl WriteAuthority for WriteGrant {
    async fn consume(&self, proposal: &WriteProposal) -> Result<(), WriteError> {
        if proposal.digest() != &self.digest
            || proposal.request_id() != &self.request_id
            || self.used.set(()).is_err()
        {
            return Err(WriteError::Authority);
        }
        self.check(proposal).await?;
        let route = proposal.destination();
        let member = roster_member_id_for_identity(route.member.as_str());
        let subject = ToolGrantSubject::member(
            self.handle.mob_id().as_str(),
            &self.handle.live_incarnation(),
            member.as_str(),
        );
        let grant = MemberToolGrant {
            target: target(route.server.as_str(), &route.tool),
            issuer: ToolGrantIssuer::Operator {
                caller: None,
                decision_ref: Some(
                    DecisionReference::new(self.digest.as_str().to_owned())
                        .map_err(|_| WriteError::Authority)?,
                ),
            },
            reason: Some(format!("Reviewed service write {}", self.request_id)),
            window: ToolGrantWindow::For(Duration::from_secs(10)),
            run_scope: None,
        };
        let row = self
            .handle
            .grant_member_tool(&member, grant, Some(&self.session))
            .await
            .map_err(|_| WriteError::Authority)?;
        let call = ToolGrantCall {
            name: &route.tool,
            server: Some(route.server.as_str()),
            call_id: self.request_id.as_str(),
            run_id: None,
        };
        let current = self.check(proposal).await.is_ok();
        spend(&self.owner, &self.session, &subject, &row, call, current).await
    }
}

// A different live grant can satisfy admit_call. Only a successful claim
// of this exact row can authorize dispatch. Core also returns changed=true
// when revoke settles an expiry, so check the resulting state.
async fn spend(
    owner: &MeerkatMachine,
    session: &SessionId,
    subject: &ToolGrantSubject,
    row: &StoredToolGrant,
    call: ToolGrantCall<'_>,
    current: bool,
) -> Result<(), WriteError> {
    let grants = RuntimeSessionToolGrants::for_member_subject(
        owner.tool_grant_service(),
        owner.tool_grant_deadlines().clone(),
        session.clone(),
        subject,
    );
    let admitted = current
        && &row.record.subject == subject
        && call
            .server
            .is_some_and(|server| row.record.target == target(server, call.name))
        && grants.admit_call(call).await.is_ok();
    let closed = owner
        .revoke_tool_grant(
            &row.record.grant_id,
            ToolGrantRevocation {
                actor: None,
                reason: Some(
                    if admitted {
                        "Claim reviewed write"
                    } else {
                        "Refuse reviewed write"
                    }
                    .into(),
                ),
            },
        )
        .await
        .map_err(|_| WriteError::Authority)?;
    if !admitted
        || !closed.changed
        || closed.grant.status != ToolGrantStatus::Revoked
        || closed.grant.record != row.record
        || closed.grant.subject_ended
    {
        return Err(WriteError::Authority);
    }
    Ok(())
}

#[cfg(test)]
mod tests;
