//! Attach a reviewed connector to a running standalone session.

use super::{Connector, mcpb::StagedMcpb};
use meerkat_core::{
    AgentToolDispatcher, McpAccountDeclaration, McpOperationObservation, McpServerAccess,
    SessionRuntimeBindings, ToolGrantId, ToolGrantIssuer, ToolGrantSubject, ToolSourceKind,
    approval::decision::{Sha256Digest, StoredDecision},
};
use meerkat_mcp::McpRouterAdapter;
use meerkat_runtime::{
    MeerkatMachine,
    tool_grant::{ToolGrantIssueBody, ToolGrantStatus},
};
use std::time::Duration;

#[derive(Debug, thiserror::Error)]
pub enum AttachError {
    #[error("governed sessions require their native attachment authority")]
    Governed,
    #[error("the supplied router is not the current adapter of this session")]
    Registration,
    #[error("the staged software or Node version does not match the connector")]
    Software,
    #[error("the held grant request does not match this session and connector")]
    Request,
    #[error("the exact approval grant could not be confirmed active")]
    Grant,
    #[error("the router has pending changes or the server or tool name is occupied")]
    Conflict,
    #[error("attachment could not be confirmed, inspect the router before retrying")]
    Unconfirmed,
}

// A rebuild can install a different router even for the same session ID.
fn current_adapter(bindings: &SessionRuntimeBindings, router: &McpRouterAdapter) -> bool {
    bindings
        .mcp_observation_slot()
        .and_then(|slot| slot.current())
        .and_then(|(_, observer)| observer)
        .is_some_and(|observer| std::ptr::addr_eq(observer.as_ref(), router))
}

async fn check_grant(
    machine: &MeerkatMachine,
    decision: &StoredDecision,
    body: &ToolGrantIssueBody,
) -> Result<(), AttachError> {
    // Listing settles expiry. A gated stage alone only checks the build's gate.
    let listing = machine
        .list_tool_grants(&body.subject, None)
        .await
        .map_err(|_| AttachError::Grant)?;
    let id = ToolGrantId::approved(&decision.decision_id);
    if !listing.unreadable.is_empty()
        || !listing.grants.iter().any(|grant| {
            grant.status == ToolGrantStatus::Active
                && grant.run_scope.is_none()
                && grant.record.grant_id == id
                && matches!(&grant.record.issuer, ToolGrantIssuer::Approval { approval_id }
                    if approval_id == decision.decision_id.as_str())
                && grant.record.subject == body.subject
                && grant.record.target == body.target
                && grant.record.reason == body.reason
                && grant.expires_at_ms.checked_sub(grant.issued_at_ms) == Some(body.duration_ms)
        })
    {
        return Err(AttachError::Grant);
    }
    Ok(())
}

/// Borrow the original runtime owners and the agent's combined tool view.
/// Supply `|| agent.tool_catalog_view()` for the current agent. The router
/// alone cannot see collisions with builtins and other dispatchers.
pub struct LiveSession<'a, F> {
    pub machine: &'a MeerkatMachine,
    pub bindings: &'a SessionRuntimeBindings,
    pub router: &'a McpRouterAdapter,
    pub catalog: F,
}

/// Start a reviewed MCPB on the original session's gated router between turns.
///
/// The host independently approves process launch, keeps custody of the staged
/// tree and executable, and supplies that executable's observed Node version.
/// Pass the native grant decision, which may be the original held snapshot.
/// Only a matching active grant in this machine allows attachment.
///
/// Serialize attachment with turns, rebuilds and other router mutations.
/// Applying a boundary affects the entire router. A cancelled future or an
/// [`AttachError::Unconfirmed`] can leave a staged or running server. Inspect
/// it before resuming the agent. Core checks the grant again on each call.
pub async fn attach(
    session: LiveSession<'_, impl Fn() -> Option<meerkat_core::ToolCatalogView>>,
    decision: &StoredDecision,
    offer: &Connector,
    staged: &StagedMcpb,
    node_version: &str,
) -> Result<(), AttachError> {
    attach_reviewed(
        session,
        decision,
        offer,
        Source::Bundle(staged, node_version),
    )
    .await
}

pub(super) enum Source<'a> {
    Bundle(&'a StagedMcpb, &'a str),
    #[cfg(feature = "agent-host")]
    Http(&'a super::http::HttpOffer),
}

pub(super) async fn attach_reviewed(
    session: LiveSession<'_, impl Fn() -> Option<meerkat_core::ToolCatalogView>>,
    decision: &StoredDecision,
    offer: &Connector,
    source: Source<'_>,
) -> Result<(), AttachError> {
    let LiveSession {
        machine,
        bindings,
        router,
        catalog: agent_catalog,
    } = session;
    if machine.has_native_work_authorization_host()
        || bindings.configured_mcp_attachment().is_some()
    {
        return Err(AttachError::Governed);
    }
    if machine
        .session_registration_witness_for_bindings(bindings)
        .await
        .is_none()
        || !current_adapter(bindings, router)
    {
        return Err(AttachError::Registration);
    }

    let server = offer.server.as_str();
    let operation = offer.operation.as_str();
    let config = match source {
        Source::Bundle(staged, node_version) => {
            let plan = staged.plan();
            if plan.manifest_digest != offer.manifest
                || plan.mcp_name != offer.server
                || plan.check_node_version(node_version).is_err()
            {
                return Err(AttachError::Software);
            }
            let mut config = staged.server().clone();
            config
                .tool_names
                .insert(operation.into(), offer.tool.clone());
            config.account = Some(McpAccountDeclaration::NoAccount);
            config
        }
        #[cfg(feature = "agent-host")]
        Source::Http(route) => {
            if route.offer().id() != offer.id() || route.read().request().target() != offer.target()
            {
                return Err(AttachError::Registration);
            }
            route.read().server().clone()
        }
    };
    if config.name != server
        || config.access != Some(McpServerAccess::allowing([operation]))
        || config.tool_names.get(operation) != Some(&offer.tool)
    {
        return Err(AttachError::Software);
    }

    let body = ToolGrantIssueBody::of(decision).map_err(|_| AttachError::Request)?;
    if decision.descriptor.decision_id() != decision.decision_id
        || decision.descriptor.request_digest
            != Sha256Digest::of(decision.descriptor.request.get().as_bytes())
        || body.subject != ToolGrantSubject::session(bindings.session_id().clone())
        || body.run_scope.is_some()
        || body.target != offer.target()
        || body.reason != Some(offer.reason())
        || body.duration_ms != offer.duration_ms
    {
        return Err(AttachError::Request);
    }

    let before = agent_catalog()
        .filter(|view| view.exact_catalog)
        .ok_or(AttachError::Conflict)?;
    if before
        .entries
        .iter()
        .any(|entry| entry.name.as_str() == offer.tool)
        || router
            .active_server_names()
            .await
            .iter()
            .any(|name| name == server)
        || router.observe_operation(server, operation).await != McpOperationObservation::Absent
        || router
            .tool_catalog()
            .iter()
            .any(|entry| entry.tool.name.as_str() == offer.tool)
        || router
            .tool_name_collisions()
            .await
            .map_err(|_| AttachError::Conflict)?
            .iter()
            .any(|collision| collision.exposed_name == offer.tool)
    {
        return Err(AttachError::Conflict);
    }
    let schema = match source {
        Source::Bundle(staged, _) => {
            let digest = staged.schema(operation).ok_or(AttachError::Software)?;
            if !staged.ready_for_launch().await {
                return Err(AttachError::Software);
            }
            Some(digest)
        }
        #[cfg(feature = "agent-host")]
        Source::Http(_) => None,
    };
    check_grant(machine, decision, &body).await?;
    if !current_adapter(bindings, router) {
        return Err(AttachError::Registration);
    }
    let surface = bindings.external_tool_surface();
    if surface.has_pending_or_staged() || !surface.removing_surfaces().is_empty() {
        return Err(AttachError::Conflict);
    }
    // Staging can fail during lifecycle notification after surface admission.
    router
        .stage_add_gated(config)
        .await
        .map_err(|_| AttachError::Unconfirmed)?;
    let applied = router
        .apply_staged()
        .await
        .map_err(|_| AttachError::Unconfirmed)?;
    if !applied.delta.rejected_boundaries.is_empty() {
        return Err(AttachError::Unconfirmed);
    }
    router
        .wait_until_ready(Duration::from_secs(10))
        .await
        .map_err(|_| AttachError::Unconfirmed)?;
    if !matches!(
        router.observe_operation(server, operation).await,
        McpOperationObservation::Callable {
            connector: None,
            service_secret_launch: None,
            ..
        }
    ) {
        return Err(AttachError::Unconfirmed);
    }
    let after = agent_catalog()
        .filter(|view| view.exact_catalog)
        .ok_or(AttachError::Unconfirmed)?;
    let mut matches = after
        .entries
        .iter()
        .filter(|entry| entry.name.as_str() == offer.tool);
    if !matches
        .next()
        .is_some_and(|entry| entry.callability == meerkat_core::ToolCallability::Callable)
        || matches.next().is_some()
    {
        return Err(AttachError::Unconfirmed);
    }
    let catalog = router.tool_catalog();
    let mut published = catalog.iter().filter(|entry| {
        entry.tool.provenance.as_ref().is_some_and(|source| {
            source.kind == ToolSourceKind::Mcp && source.source_id.as_str() == server
        })
    });
    if !published.next().is_some_and(|entry| {
        entry.currently_callable()
            && entry.tool.name.as_str() == offer.tool
            && schema.is_none_or(|digest| {
                toolkit_package::canonical_json(&entry.tool.input_schema)
                    .is_ok_and(|bytes| toolkit_package::ContentDigest::of_bytes(&bytes) == *digest)
            })
            && match source {
                Source::Bundle(_, _) => true,
                #[cfg(feature = "agent-host")]
                Source::Http(route) => {
                    route.matches_definition(&entry.tool)
                        && router.tool_mutation_class(&offer.tool)
                            == meerkat_core::ToolMutationClass::ReadOnly
                }
            }
    }) || published.next().is_some()
        || check_grant(machine, decision, &body).await.is_err()
        || !current_adapter(bindings, router)
    {
        return Err(AttachError::Unconfirmed);
    }
    Ok(())
}
