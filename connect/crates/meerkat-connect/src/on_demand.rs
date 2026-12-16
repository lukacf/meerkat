//! A pre-reviewed local read provider that starts only after Core issues
//! the requested grant. Use a dedicated, standalone session factory with
//! one reserved server name, no configured servers and no other MCP hooks.
//! The host owns the immutable program, its environment and read semantics.
//! Nothing in a model call, downloaded team or server advertisement chooses
//! the program or classifies an operation as a read.

use crate::embedded::{McpRead, McpReadRequests, RegistrationError};
use async_trait::async_trait;
use meerkat::{AgentBuildConfig, AgentFactory, McpAdapterComposeRefusal, McpAdapterComposer};
use meerkat_core::{
    AgentToolDispatcher, McpObservationSlot, McpOperationObservation, McpOperationObserver,
    McpServerConfig, SessionId, SessionRuntimeBindings, ToolCallView, ToolDispatchContext,
    ToolMutationClass,
    approval::decision::DecisionId,
    mcp_attachment::McpAttachmentRefusal,
    mcp_config::{McpAccountDeclaration, McpServerAccess, McpTransportConfig},
    tool_grant::{GrantGatedTools, ToolGrantId, ToolGrantIssuer, ToolGrantSubject},
};
use meerkat_mcp::{
    McpAttemptCancellation, McpAttemptGuard, McpAttemptGuardFactory, McpAttemptGuardRequest,
    McpAttemptGuards, McpAttemptOperation, McpCallContext, McpCallContextError,
    McpCallContextProvider, McpCallTarget, McpGuardCompletion, McpRouterAdapter,
    McpRouterShutdownObservation,
};
use meerkat_runtime::{MeerkatMachine, tool_grant::ToolGrantStatus};
use serde_json::Value;
use std::{
    sync::{
        Arc, OnceLock, Weak,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

#[derive(Debug, thiserror::Error)]
pub enum ActivationError {
    #[error(transparent)]
    Registration(#[from] RegistrationError),
    #[error("expected a dedicated standalone host and a scoped local read")]
    Unsupported,
    #[error("the requesting construction is no longer current")]
    Retired,
    #[error("no current approval for this exact request")]
    NoGrant,
    #[error("this construction has already attempted attachment")]
    Attempted,
    #[error("could not confirm the reviewed operation on the current connection")]
    Unconfirmed,
    #[error("the host could not confirm complete shutdown")]
    Unsettled,
}

/// One reviewed operation, one session construction, at most one startup.
/// The host must serialize activation with agent turns. On an interrupted
/// activation close the construction and reconcile with Core before reuse.
pub struct OnDemandRead {
    machine: Arc<MeerkatMachine>,
    session: SessionId,
    live: Arc<Construction>,
    requests: Arc<McpReadRequests>,
    read: McpRead,
    config: McpServerConfig,
    raw: String,
    schema: Value,
    decision: OnceLock<DecisionId>,
    guards: OnceLock<McpAttemptGuards>,
    started: AtomicBool,
    epoch: OnceLock<u64>,
}

struct Construction {
    adapter: OnceLock<Weak<McpRouterAdapter>>,
    slot: McpObservationSlot,
    closed: AtomicBool,
}

impl Construction {
    fn current(&self) -> Option<Arc<McpRouterAdapter>> {
        let adapter = self.adapter.get()?.upgrade()?;
        let (_, observer) = self.slot.current()?;
        let expected: Arc<dyn McpOperationObserver> = adapter.clone();
        (Arc::ptr_eq(&observer?, &expected) && !self.closed.load(Ordering::Acquire))
            .then_some(adapter)
    }

    fn begin_close(&self) {
        self.closed.store(true, Ordering::Release);
        if let Some(adapter) = self.adapter.get().and_then(Weak::upgrade) {
            drop(adapter.begin_close());
        }
    }
}

// Closing the transport is synchronous to begin. The host still collects
// the result through close() after cancellation.
struct PendingStart<'a>(Option<&'a Construction>);

impl Drop for PendingStart<'_> {
    fn drop(&mut self) {
        if let Some(live) = self.0 {
            live.begin_close();
        }
    }
}

impl OnDemandRead {
    /// Reserve a reviewed, account-free stdio operation. Its existing
    /// access ceiling must permit the operation. Narrow it to that one name.
    pub fn new(
        machine: Arc<MeerkatMachine>,
        bindings: &SessionRuntimeBindings,
        read: McpRead,
        raw: &str,
        mut config: McpServerConfig,
        schema: Value,
    ) -> Result<Arc<Self>, ActivationError> {
        let McpTransportConfig::Stdio(stdio) = &config.transport else {
            return Err(ActivationError::Unsupported);
        };
        if bindings.configured_mcp_attachment().is_some()
            || !std::path::Path::new(&stdio.command).is_absolute()
            || !stdio.env.is_empty()
            || !stdio.secret_env.is_empty()
            || config.account != Some(McpAccountDeclaration::NoAccount)
            || config.connector.is_some()
            || config.name != read.server.as_str()
            || raw.trim().is_empty()
            || !config.permits_operation(raw)
            || config.tool_names.get(raw).map_or(raw, String::as_str) != read.tool
            || !schema.is_object()
        {
            return Err(ActivationError::Unsupported);
        }
        config.access = Some(McpServerAccess::allowing([raw]));
        let live = Arc::new(Construction {
            adapter: OnceLock::new(),
            closed: AtomicBool::new(false),
            slot: bindings
                .mcp_observation_slot()
                .cloned()
                .ok_or(ActivationError::Unsupported)?,
        });
        let reservation = live.clone();
        Ok(Arc::new(Self {
            machine,
            session: bindings.session_id().clone(),
            live,
            requests: Arc::new(McpReadRequests::for_reserved_server(
                bindings,
                read.clone(),
                move || reservation.current().is_some(),
            )?),
            read,
            config,
            raw: raw.to_owned(),
            schema,
            decision: OnceLock::new(),
            guards: OnceLock::new(),
            started: AtomicBool::new(false),
            epoch: OnceLock::new(),
        }))
    }

    /// Install the request tool and the matching Core grant gate together.
    /// Use a fresh factory. This owns its composer, call context provider
    /// and attempt guard. No program is staged at build time.
    pub fn install(
        self: &Arc<Self>,
        factory: AgentFactory,
        build: &mut AgentBuildConfig,
    ) -> Result<AgentFactory, ActivationError> {
        let meerkat_core::RuntimeBuildMode::SessionOwned(runtime) = &build.runtime_build_mode
        else {
            return Err(ActivationError::Unsupported);
        };
        if factory.mcp_attempt_guards().is_some()
            || self.live.closed.load(Ordering::Acquire)
            || runtime.session_id() != &self.session
            || !runtime
                .mcp_observation_slot()
                .is_some_and(|s| s.same_slot(&self.live.slot))
            || !build.mcp_servers.is_empty()
            || build.mob_member_binding.is_some()
            || build.external_tools.is_some()
        {
            return Err(ActivationError::Unsupported);
        }
        let guards =
            McpAttemptGuards::new(Arc::new(Startup(Arc::downgrade(self))), Default::default());
        self.guards
            .set(guards.clone())
            .map_err(|_| ActivationError::Attempted)?;
        build
            .grant_gated_tools
            .get_or_insert_default()
            .extend(&GrantGatedTools::default().with_mcp_server(self.config.name.clone()));
        build.external_tools = Some(self.requests.clone());
        Ok(factory
            .with_mcp_adapter_composer(self.clone())
            .mcp_call_context_provider(self.clone())
            .with_mcp_attempt_guards(guards))
    }

    async fn granted(&self, decision: &DecisionId) -> bool {
        if !self.requests.requested_reservation(decision) {
            return false;
        }
        let subject = ToolGrantSubject::session(self.session.clone());
        let Ok(list) = self.machine.list_tool_grants(&subject, None).await else {
            return false;
        };
        list.unreadable.is_empty() && list.grants.iter().any(|row| {
            row.record.grant_id == ToolGrantId::approved(decision)
                && row.record.subject == subject
                && row.status == ToolGrantStatus::Active
                && row.run_scope.is_none()
                && row.record.target == self.read.target()
                && row.record.reason.as_deref() == Some(self.read.reason().as_str())
                && matches!(&row.record.issuer, ToolGrantIssuer::Approval { approval_id } if approval_id == decision.as_str())
        })
    }

    /// Call between turns with the host's decision ID. A successful return
    /// means a matching connection, never a promise of model visibility.
    /// Core still checks the grant and the final catalog at each boundary.
    pub async fn activate(
        &self,
        decision: &DecisionId,
        wait: Duration,
    ) -> Result<(), ActivationError> {
        if self.decision.get().is_some() {
            return Err(ActivationError::Attempted);
        }
        if !self.granted(decision).await {
            return Err(ActivationError::NoGrant);
        }
        let adapter = self.live.current().ok_or(ActivationError::Retired)?;
        self.decision
            .set(decision.clone())
            .map_err(|_| ActivationError::Attempted)?;
        let mut pending = PendingStart(Some(&self.live));
        if let Err(error) = self.connect(&adapter, decision, wait).await {
            self.close().await?;
            return Err(error);
        }
        pending.0 = None;
        Ok(())
    }

    async fn connect(
        &self,
        adapter: &McpRouterAdapter,
        decision: &DecisionId,
        wait: Duration,
    ) -> Result<(), ActivationError> {
        use ActivationError::Unconfirmed;
        if !adapter.active_server_names().await.is_empty()
            || adapter
                .observe_operation(&self.config.name, &self.raw)
                .await
                != McpOperationObservation::Absent
        {
            return Err(Unconfirmed);
        }
        adapter
            .stage_add_gated(self.config.clone())
            .await
            .map_err(|_| Unconfirmed)?;
        let applied = adapter.apply_staged().await.map_err(|_| Unconfirmed)?;
        if !applied.delta.rejected_boundaries.is_empty() {
            return Err(Unconfirmed);
        }
        adapter
            .wait_until_ready(wait)
            .await
            .map_err(|_| Unconfirmed)?;
        let epoch = adapter.execution_binding_epoch(&self.read.tool);
        if !matches!(
            adapter
                .observe_operation(&self.config.name, &self.raw)
                .await,
            McpOperationObservation::Callable {
                connector: None,
                service_secret_launch: None,
                ..
            }
        ) || !self.granted(decision).await
            || self.live.current().is_none()
        {
            return Err(Unconfirmed);
        }
        let catalog = adapter.tool_catalog();
        let mut entries = catalog
            .iter()
            .filter(|entry| entry.tool.name.as_str() == self.read.tool);
        let entry = entries.next().ok_or(Unconfirmed)?;
        if entries.next().is_some()
            || !entry.currently_callable()
            || !entry.tool.audience.allows_model()
            || entry.tool.input_schema != self.schema
            || !entry.tool.provenance.as_ref().is_some_and(|p| {
                p.kind == meerkat_core::ToolSourceKind::Mcp
                    && p.source_id.as_str() == self.config.name
            })
            || adapter.tool_mutation_class(&self.read.tool) != ToolMutationClass::ReadOnly
            || adapter.execution_binding_epoch(&self.read.tool) != epoch
        {
            return Err(Unconfirmed);
        }
        self.epoch.set(epoch).map_err(|_| Unconfirmed)
    }

    /// Retire this dedicated construction, including any pending startup.
    /// Does not revoke a grant in the host's durable store.
    pub async fn close(&self) -> Result<(), ActivationError> {
        self.live.begin_close();
        let router_done = match self.live.adapter.get() {
            None => true,
            Some(weak) => match weak.upgrade() {
                None => false,
                Some(adapter) => matches!(adapter.shutdown_with_report().await,
                    McpRouterShutdownObservation::Reported(report)
                    if report.is_settled() && report.guards_completed()),
            },
        };
        let guards_done = if let Some(guards) = self.guards.get() {
            guards
                .close_and_join(tokio::time::Instant::now() + Duration::from_secs(10))
                .await
                .iter()
                .all(|r| matches!(r.completion, McpGuardCompletion::Completed))
        } else {
            true
        };
        if router_done && guards_done {
            Ok(())
        } else {
            Err(ActivationError::Unsettled)
        }
    }
}

impl McpAdapterComposer for OnDemandRead {
    fn compose(
        &self,
        adapter: &Arc<McpRouterAdapter>,
        session: &SessionId,
        member: Option<&meerkat_core::MobMemberBinding>,
    ) -> Result<Arc<dyn AgentToolDispatcher>, McpAdapterComposeRefusal> {
        if session != &self.session
            || member.is_some()
            || self.live.closed.load(Ordering::Acquire)
            || self.live.adapter.set(Arc::downgrade(adapter)).is_err()
        {
            return Err(McpAdapterComposeRefusal::new(
                "expected the dedicated requesting session",
            ));
        }
        Ok(adapter.clone())
    }
}

struct Startup(Weak<OnDemandRead>);

#[async_trait]
impl McpAttemptGuardFactory for Startup {
    async fn begin(
        &self,
        request: McpAttemptGuardRequest,
        cancel: McpAttemptCancellation,
    ) -> Result<Option<Box<dyn McpAttemptGuard>>, McpAttachmentRefusal> {
        let denied = McpAttachmentRefusal::Denied;
        let source = self.0.upgrade().ok_or(denied.clone())?;
        let decision = source.decision.get().ok_or(denied.clone())?;
        if request.operation != McpAttemptOperation::Add
            || request.owner.session_id != source.session
            || request.owner.member.is_some()
            || request.server != source.config
            || !source.granted(decision).await
            || !source
                .live
                .current()
                .is_some_and(|a| a.construction_id() == request.key.construction)
            || cancel.is_requested()
            || source.started.swap(true, Ordering::AcqRel)
        {
            return Err(denied);
        }
        Ok(None)
    }
}

#[async_trait]
impl McpCallContextProvider for OnDemandRead {
    fn tool_mutation_class(&self, config: &McpServerConfig, raw: &str) -> ToolMutationClass {
        if config == &self.config && raw == self.raw {
            ToolMutationClass::ReadOnly
        } else {
            ToolMutationClass::Unknown
        }
    }

    async fn prepare(
        &self,
        target: McpCallTarget<'_>,
        call: ToolCallView<'_>,
        context: &ToolDispatchContext,
    ) -> Result<Option<McpCallContext>, McpCallContextError> {
        if target.config != &self.config
            || target.raw_operation != self.raw
            || call.name != self.read.tool
            || context.origin_session_id() != Some(&self.session)
            || !self.live.current().is_some_and(|a| {
                self.epoch.get() == Some(&a.execution_binding_epoch(&self.read.tool))
            })
        {
            return Err(McpCallContextError::Denied);
        }
        let live = self.live.clone();
        let epoch = self
            .epoch
            .get()
            .copied()
            .ok_or(McpCallContextError::Denied)?;
        let tool = self.read.tool.clone();
        Ok(Some(
            McpCallContext::new(Default::default(), ()).with_final_check(move || {
                if !live
                    .current()
                    .is_some_and(|a| a.execution_binding_epoch(&tool) == epoch)
                {
                    return Err(McpCallContextError::Denied);
                }
                Ok(())
            }),
        ))
    }
}
