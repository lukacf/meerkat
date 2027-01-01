//! Call-level tool execution authorization.
//!
//! [`ToolExecutionPolicy`] is the sealed, resolved form of the per-launch
//! [`crate::ops::ToolAccessPolicy`] vocabulary. `Inherit` is **not**
//! resolvable at this seam: the spawn chain resolves `Inherit` to the
//! parent's effective policy before the execution gate is constructed, so an
//! unresolved `Inherit` here is a wiring fault and fails closed with a typed
//! error.
//!
//! [`ExecutionPolicyGatedDispatcher`] enforces the resolved policy at
//! dispatch time while leaving the LLM-visible tool list
//! (`tools()`/`tool_catalog()`) byte-identical, so gating never changes the
//! prompt-cache prefix. The gate stays list-preserving: tools the policy
//! makes unreachable by name alone ([`ToolExecutionPolicy::static_visibility_filter`])
//! are removed earlier, by session visibility (the tool scope's
//! `policy_base_filter`, fixed for the session's build), so the model is not
//! offered them; the gate still refuses every denied call, and conditional
//! policy (read-only intent, consequence policy, dispatch admission) leaves
//! the visible list alone. A denied call surfaces as an ordinary
//! `access_denied` [`ToolError`] which the agent loop converts into an
//! `is_error` tool result via `terminal_tool_outcome_for_error` — the run
//! continues. Provider-native server tools never traverse
//! [`AgentToolDispatcher`] and cannot be gated here; hosts that need them
//! gated must disable the native capability on gated builds.
//!
//! # Read-only intent and the exact boundary of its guarantee
//!
//! [`ToolAccessPolicy::ReadOnly`] is the name-independent form: it admits a
//! call only when the dispatcher that owns the name declares
//! [`ToolMutationClass::ReadOnly`] for it. Declaration is made by the code
//! that owns the tool (`AgentToolDispatcher::tool_mutation_class`), so an
//! undeclared tool is [`ToolMutationClass::Unknown`] and is denied. That
//! fail-closed default is the whole design: over-denial is honest,
//! under-denial would be a false guarantee.
//!
//! What the declaration therefore does NOT promise:
//!
//! - **Provider-native server tools** (web search, code execution, computer
//!   use run by the provider) never traverse [`AgentToolDispatcher`], so this
//!   gate cannot see them. A read-only launch is only truthful when the host
//!   also disables native tool capabilities.
//! - **MCP tools** default to `Unknown` and are denied. A trusted process-local
//!   MCP context provider may explicitly declare the exact configured destination
//!   and raw operation read-only. The server's `readOnlyHint` annotation remains
//!   untrusted and is never used to establish that authority.
//! - **`shell`** is mutating: nothing in-tree classifies a command line, so
//!   there is no read-only shell. Read-only intent denies it outright, which
//!   also means the in-tree read surface is narrow (file reads go through
//!   `shell`); hosts that want a read-only agent to read files supply their
//!   own dispatcher and declare its read tools.
//! - **Host-supplied dispatchers** (rust bundles, external tool surfaces)
//!   are `Unknown` until they implement the declaration themselves.
//!
//! Within those boundaries the guarantee is exact: no call reaches the inner
//! dispatcher unless its owner declared it read-only.

use crate::agent::{
    AgentToolDispatcher, BindOutcome, DispatcherCapabilities, ExternalToolUpdate,
    OpsLifecycleBindError, ToolDispatchContext,
};
use crate::error::ToolError;
use crate::ops::{
    ToolAccessPolicy, ToolDispatchAdmissionSource, ToolDispatchSettlementFailure,
    ToolDispatchTerminalErrorKind,
};
use crate::tool_catalog::{ToolCatalogCapabilities, ToolCatalogEntry};
use crate::types::{ToolCallView, ToolDef, ToolNameSet};
use async_trait::async_trait;
use std::borrow::Cow;
use std::sync::Arc;

/// Process-local authority consulted immediately before an actual tool call.
///
/// This seam is intentionally asynchronous: provisional execution may resolve
/// and advertise the ordinary tool catalog while the final authority needed
/// to execute a call is still pending. Implementations wait for their owning
/// generated machine rather than returning a model-visible retry error.
///
/// The admission object does not replace [`ToolExecutionPolicy`]. Once it
/// admits a call, the ordinary access and consequence policies still apply.
#[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
#[cfg_attr(not(target_arch = "wasm32"), async_trait)]
pub trait ToolDispatchAdmission: Send + Sync {
    async fn await_dispatch_admission(
        &self,
        call: ToolCallView<'_>,
        context: Option<&ToolDispatchContext>,
        effect_kind: crate::LiveBridgeEffectKind,
    ) -> Result<(), ToolError>;

    /// Settle the physical result of the exact dispatch admitted above.
    ///
    /// The default is intentionally inert for ordinary process-local gates.
    /// Generated live bridge gates override it to move their consumed effect
    /// authority from in-flight to an exact terminal outcome. A failed
    /// publication must retain the selected outcome in the admission owner's
    /// existing custody for exact retry; it must not authorize another body
    /// dispatch or rewrite a completed result as a failed body.
    async fn record_dispatch_outcome(
        &self,
        _call: ToolCallView<'_>,
        _context: Option<&ToolDispatchContext>,
        _effect_kind: crate::LiveBridgeEffectKind,
        _outcome: crate::LiveBridgeEffectOutcome,
    ) -> Result<(), ToolError> {
        Ok(())
    }
}

/// Error resolving a [`ToolAccessPolicy`] into a [`ToolExecutionPolicy`].
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ToolExecutionPolicyError {
    /// `Inherit` reached the execution seam unresolved.
    ///
    /// The spawn chain owns `Inherit` resolution (a child inherits the
    /// parent's effective policy; host/operator launches with no parent
    /// resolve to unrestricted). By the time a policy is turned into an
    /// execution gate it must be a concrete allow/deny shape.
    #[error(
        "tool access policy 'inherit' is unresolved at the execution seam; \
         the spawn chain must resolve it to the parent's effective policy \
         before the dispatch gate is built"
    )]
    UnresolvedInherit,
    #[error("tool access constraints must not be empty")]
    EmptyConstraints,
}

impl ToolExecutionPolicyError {
    /// Stable machine-readable error code for wire surfaces.
    pub fn error_code(&self) -> &'static str {
        match self {
            Self::UnresolvedInherit => "tool_execution_policy_unresolved_inherit",
            Self::EmptyConstraints => "tool_execution_policy_empty_constraints",
        }
    }
}

/// Declared world-mutation semantics of one tool binding.
///
/// The declaration is made by the dispatcher that owns the tool name, never
/// inferred from the name or the schema. `Unknown` is the default because an
/// undeclared tool must not be treated as safe: read-only intent denies
/// everything that is not positively declared read-only.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ToolMutationClass {
    /// The tool cannot change state outside this session's own transcript:
    /// no filesystem writes, no network writes, no store mutation, no
    /// messages to other agents, no process spawning.
    ReadOnly,
    /// The tool can change state outside the session.
    Mutating,
    /// Mutation semantics are undeclared or not knowable at this seam
    /// (third-party MCP tools, host bundles that have not declared).
    #[default]
    Unknown,
}

impl ToolMutationClass {
    /// Whether this class is a positive read-only declaration.
    #[must_use]
    pub const fn is_declared_read_only(self) -> bool {
        matches!(self, Self::ReadOnly)
    }
}

/// Sealed resolved form of a per-launch tool access policy.
///
/// Constructed only through [`ToolExecutionPolicy::unrestricted`] or the
/// fallible [`ToolExecutionPolicy::resolve`]; the shape is private so no
/// caller can mint a policy that skipped `Inherit` resolution.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolExecutionPolicy {
    constraints: Vec<crate::ops::ToolAccessConstraint>,
}

impl ToolExecutionPolicy {
    /// A policy that permits every tool call.
    #[must_use]
    pub fn unrestricted() -> Self {
        Self {
            constraints: Vec::new(),
        }
    }

    /// Resolve the per-launch [`ToolAccessPolicy`] vocabulary into the sealed
    /// execution form.
    ///
    /// `AllowList`/`DenyList` carry over directly. `Inherit` fails with
    /// [`ToolExecutionPolicyError::UnresolvedInherit`] — the spawn chain must
    /// have replaced it with the parent's effective policy before this point.
    pub fn resolve(policy: ToolAccessPolicy) -> Result<Self, ToolExecutionPolicyError> {
        let constraints = match policy {
            ToolAccessPolicy::Inherit => Err(ToolExecutionPolicyError::UnresolvedInherit),
            ToolAccessPolicy::AllowList(names) => {
                Ok(vec![crate::ops::ToolAccessConstraint::AllowNames(names)])
            }
            ToolAccessPolicy::DenyList(names) => {
                Ok(vec![crate::ops::ToolAccessConstraint::DenyNames(names)])
            }
            ToolAccessPolicy::ReadOnly => Ok(vec![crate::ops::ToolAccessConstraint::ReadOnly]),
            ToolAccessPolicy::Constraints(constraints) if constraints.is_empty() => {
                Err(ToolExecutionPolicyError::EmptyConstraints)
            }
            ToolAccessPolicy::Constraints(constraints) => Ok(constraints),
        }?;
        Ok(Self {
            constraints: normalize_constraints(constraints),
        })
    }

    /// Whether this policy permits every tool call.
    #[must_use]
    pub fn is_unrestricted(&self) -> bool {
        self.constraints.is_empty()
    }

    /// Whether this policy admits calls solely on a read-only declaration.
    #[must_use]
    pub fn is_read_only_intent(&self) -> bool {
        self.constraints.len() == 1
            && matches!(
                self.constraints[0],
                crate::ops::ToolAccessConstraint::ReadOnly
            )
    }

    #[must_use]
    fn requires_mutation_declaration(&self) -> bool {
        self.constraints
            .iter()
            .any(|constraint| matches!(constraint, crate::ops::ToolAccessConstraint::ReadOnly))
    }

    /// Whether a call to the named tool is permitted, given the mutation class
    /// its owning dispatcher declares for that name.
    ///
    /// Name-list policies ignore the class; read-only intent decides on the
    /// class alone and admits nothing but a positive
    /// [`ToolMutationClass::ReadOnly`] declaration.
    ///
    /// A tool that is never wider than another
    /// ([`crate::tool_scope::tool_never_wider_than`]) is permitted only where
    /// the name lists also admit that other tool: a deny list that names
    /// `shell` refuses `monitor_start` too.
    #[must_use]
    pub fn permits_call(&self, name: &str, declared: ToolMutationClass) -> bool {
        self.constraints.iter().all(|constraint| match constraint {
            crate::ops::ToolAccessConstraint::AllowNames(names) => names.contains(name),
            crate::ops::ToolAccessConstraint::DenyNames(names) => !names.contains(name),
            crate::ops::ToolAccessConstraint::ReadOnly => declared.is_declared_read_only(),
        }) && crate::tool_scope::tool_never_wider_than(name)
            .is_none_or(|bound| self.name_lists_admit(bound))
    }

    /// Whether the policy's name lists admit `name`, whatever its mutation
    /// class.
    fn name_lists_admit(&self, name: &str) -> bool {
        self.constraints.iter().all(|constraint| match constraint {
            crate::ops::ToolAccessConstraint::AllowNames(names) => names.contains(name),
            crate::ops::ToolAccessConstraint::DenyNames(names) => !names.contains(name),
            crate::ops::ToolAccessConstraint::ReadOnly => true,
        })
    }

    /// Whether a call to the named tool is permitted without a declaration in
    /// hand.
    ///
    /// Equivalent to `permits_call(name, ToolMutationClass::Unknown)`: a
    /// caller that cannot supply the owning dispatcher's declaration gets the
    /// fail-closed answer under read-only intent. Callers that CAN reach the
    /// declaration (the dispatch gate) must use [`Self::permits_call`].
    #[must_use]
    pub fn permits(&self, name: &str) -> bool {
        self.permits_call(name, ToolMutationClass::Unknown)
    }

    /// The visibility filter for the tools this policy makes unreachable by
    /// name alone: the complement of an allow list (minus any denied names)
    /// or a deny list. Read-only intent decides per call on the owning
    /// dispatcher's declaration, so it contributes nothing here and its
    /// tools stay visible; so do tools gated by consequence policy or
    /// dispatch admission. The gate still refuses every denied call.
    #[must_use]
    pub fn static_visibility_filter(&self) -> crate::ToolFilter {
        let mut allow: Option<&ToolNameSet> = None;
        let mut deny: Option<&ToolNameSet> = None;
        for constraint in &self.constraints {
            match constraint {
                crate::ops::ToolAccessConstraint::AllowNames(names) => allow = Some(names),
                crate::ops::ToolAccessConstraint::DenyNames(names) => deny = Some(names),
                crate::ops::ToolAccessConstraint::ReadOnly => {}
            }
        }
        match (allow, deny) {
            (Some(allow), deny) => {
                let mut visible = allow.clone();
                if let Some(deny) = deny {
                    visible.retain(|name| !deny.contains(name.as_str()));
                }
                crate::ToolFilter::Allow(visible)
            }
            (None, Some(deny)) => crate::ToolFilter::Deny(deny.clone()),
            (None, None) => crate::ToolFilter::All,
        }
    }
}

fn normalize_constraints(
    constraints: Vec<crate::ops::ToolAccessConstraint>,
) -> Vec<crate::ops::ToolAccessConstraint> {
    use crate::ops::ToolAccessConstraint;
    let mut allow: Option<ToolNameSet> = None;
    let mut deny = ToolNameSet::default();
    let mut read_only = false;
    for constraint in constraints {
        match constraint {
            ToolAccessConstraint::AllowNames(names) => {
                allow = Some(match allow {
                    None => names,
                    Some(mut existing) => {
                        existing.retain(|name| names.contains(name.as_str()));
                        existing
                    }
                });
            }
            ToolAccessConstraint::DenyNames(names) => {
                for name in names.into_inner() {
                    deny.insert(name);
                }
            }
            ToolAccessConstraint::ReadOnly => read_only = true,
        }
    }
    let mut normalized = Vec::new();
    if let Some(names) = allow {
        normalized.push(ToolAccessConstraint::AllowNames(names));
    }
    if !deny.is_empty() {
        normalized.push(ToolAccessConstraint::DenyNames(deny));
    }
    if read_only {
        normalized.push(ToolAccessConstraint::ReadOnly);
    }
    normalized
}

/// A tool dispatcher that gates execution behind a [`ToolExecutionPolicy`]
/// while forwarding the entire [`AgentToolDispatcher`] surface unchanged.
///
/// Unlike [`crate::agent::FilteredToolDispatcher`] (a list-changing
/// visibility filter), this wrapper leaves `tools()`/`tool_catalog()`
/// byte-identical and denies only inside `dispatch`/`dispatch_with_context`,
/// so the denial reaches the transcript as an ordinary `is_error` tool
/// result and the run continues. It explicitly forwards
/// `bind_mcp_server_lifecycle_handle` and `bind_external_tool_surface_handle`
/// just like `FilteredToolDispatcher`, so either wrapper preserves MCP DSL
/// lifecycle mirroring from the inner dispatcher.
pub struct ExecutionPolicyGatedDispatcher<T: AgentToolDispatcher + ?Sized> {
    inner: Arc<T>,
    policy: ToolExecutionPolicy,
    consequence_policy: Option<crate::BoundToolConsequencePolicy>,
    dispatch_admission: Option<Arc<dyn ToolDispatchAdmission>>,
    tool_grant_gate: Option<crate::tool_grant::ToolGrantGate>,
}

impl<T: AgentToolDispatcher + ?Sized> ExecutionPolicyGatedDispatcher<T> {
    /// Wrap `inner` with the resolved execution policy.
    pub fn new(inner: Arc<T>, policy: ToolExecutionPolicy) -> Self {
        Self {
            inner,
            policy,
            consequence_policy: None,
            dispatch_admission: None,
            tool_grant_gate: None,
        }
    }

    /// Attach the build's scoped tool grant gate.
    ///
    /// A call of a grant-gated name is handed to the inner dispatcher only
    /// when a live grant admits it. The admission is the gate's last check:
    /// it runs after the dispatch admissions, the static policy, the
    /// consequence policy and any governed entry staging, and nothing awaits
    /// between its clock comparison and the hand-off. A refusal is a
    /// `policy_denied` tool error with a `tool_grant_*` code. An ungated name
    /// never consults the grants.
    #[must_use]
    pub fn with_tool_grant_gate(mut self, gate: crate::tool_grant::ToolGrantGate) -> Self {
        self.tool_grant_gate = Some(gate);
        self
    }

    /// Attach the already validated host policy binding to the same outermost gate.
    #[must_use]
    pub fn with_consequence_policy(
        mut self,
        consequence_policy: crate::BoundToolConsequencePolicy,
    ) -> Self {
        self.consequence_policy = Some(consequence_policy);
        self
    }

    /// Attach a process-local pre-dispatch admission authority.
    ///
    /// The factory applies this wrapper after every dispatcher composition, so
    /// the check covers built-ins, dynamic gateways, MCP, Mob, memory, and
    /// catalog-control tools at the last actual dispatch boundary.
    #[must_use]
    pub fn with_dispatch_admission(mut self, admission: Arc<dyn ToolDispatchAdmission>) -> Self {
        self.dispatch_admission = Some(admission);
        self
    }

    /// Whether the policy admits this call, consulting the inner dispatcher's
    /// own mutation declaration for the name.
    ///
    /// The declaration is only read for read-only intent; name-list policies
    /// must not pay for a forwarded lookup on every dispatch.
    fn permits_inner_call(&self, name: &str) -> bool {
        if self.policy.requires_mutation_declaration() {
            return self
                .policy
                .permits_call(name, self.inner.tool_mutation_class(name));
        }
        self.policy.permits(name)
    }

    /// Deny verdict for a call, preserving the `not_found` vs `access_denied`
    /// distinction: a name the inner dispatcher does not know is `not_found`
    /// (the tool genuinely does not exist), a known name blocked by policy is
    /// `access_denied` (precedent: `FilteredToolDispatcher`'s dispatch-deny
    /// arm).
    fn denial_error(&self, name: &str) -> ToolError {
        let inner_knows_tool = if self.inner.tool_catalog_capabilities().exact_catalog {
            self.inner
                .tool_catalog()
                .iter()
                .any(|entry| entry.tool.name == name)
        } else {
            self.inner.tools().iter().any(|tool| tool.name == name)
        };
        if inner_knows_tool {
            ToolError::access_denied(name)
        } else {
            ToolError::not_found(name)
        }
    }

    /// The build gate resolves the called name, its bound and both MCP
    /// provenances as one dispatch. This is the final await before handoff.
    async fn admit_grant_gated_call(
        &self,
        call: ToolCallView<'_>,
        context: Option<&ToolDispatchContext>,
    ) -> Result<(), ToolError> {
        let Some(gate) = self.tool_grant_gate.as_ref() else {
            return Ok(());
        };
        gate.admit_dispatch(
            call.name,
            call.id,
            context.and_then(ToolDispatchContext::run_id),
            &self.inner.tools(),
        )
        .await
        .map_err(|error| error.refusal.into_tool_error(&error.name))
    }

    async fn evaluate_consequence_policy(
        &self,
        call: ToolCallView<'_>,
        context: Option<&ToolDispatchContext>,
    ) -> Result<(), ToolError> {
        let Some(policy) = self.consequence_policy.as_ref() else {
            return Ok(());
        };
        policy
            .evaluate(call, context.and_then(ToolDispatchContext::run_id).cloned())
            .await
    }

    /// Preserve the exact prepared call after awaited policy/admission work.
    /// A direct governed dispatch without its resolved binding refuses locally.
    async fn await_dispatch_admission(
        &self,
        call: ToolCallView<'_>,
        context: Option<&ToolDispatchContext>,
    ) -> Result<DispatchAdmissionCustody, ToolError> {
        let effect_kind = self.inner.live_bridge_effect_kind(call.name);
        let mut admissions = Vec::with_capacity(2);
        if let Some(admission) = self.dispatch_admission.as_ref() {
            admission
                .await_dispatch_admission(call, context, effect_kind)
                .await?;
            admissions.push((
                ToolDispatchAdmissionSource::ConfiguredGate,
                Arc::clone(admission),
            ));
        }
        if let Some(admission) = context.and_then(ToolDispatchContext::live_bridge_admission) {
            if let Err(error) = admission
                .admission()
                .await_dispatch_admission(call, context, effect_kind)
                .await
            {
                let failures = DispatchAdmissionCustody {
                    admissions,
                    effect_kind,
                }
                .settle(call, context, crate::LiveBridgeEffectOutcome::Failed)
                .await;
                return Err(error.with_settlement_failures(failures));
            }
            admissions.push((
                ToolDispatchAdmissionSource::ContextGate,
                Arc::clone(admission.admission()),
            ));
        }
        Ok(DispatchAdmissionCustody {
            admissions,
            effect_kind,
        })
    }

    /// The gate's own entry for one call, before any staging: its dispatch
    /// admissions, its policy and its consequence policy. An error met here
    /// comes back already settled with the admissions it held.
    async fn admit(
        &self,
        call: ToolCallView<'_>,
        context: Option<&ToolDispatchContext>,
    ) -> Result<DispatchAdmissionCustody, ToolError> {
        let custody = self.await_dispatch_admission(call, context).await?;
        let pre_dispatch = async {
            if !self.permits_inner_call(call.name) {
                return Err(self.denial_error(call.name));
            }
            self.evaluate_consequence_policy(call, context).await
        }
        .await;
        match pre_dispatch {
            Ok(()) => Ok(custody),
            Err(error) => Err(custody.settle_refused(call, context, error).await),
        }
    }

    /// Everything this gate runs for a call with a dispatch context before
    /// it invokes its inner dispatcher: [`Self::admit`], the read-only
    /// narrowing, and the entry staging after the gate's own awaits, where
    /// an owner change in progress meanwhile is waited out within the
    /// dispatch attempt's own bounds, as at the root staging. Returns the
    /// admissions to settle with the inner result and the context to
    /// dispatch under; an error met here comes back already settled with
    /// the admissions it held.
    async fn enter_with_context<'c>(
        &self,
        call: ToolCallView<'_>,
        context: &'c ToolDispatchContext,
        plan: Option<&crate::ResolvedToolExecutionPlan>,
    ) -> Result<(DispatchAdmissionCustody, Cow<'c, ToolDispatchContext>), ToolError> {
        let custody = self.admit(call, Some(context)).await?;
        let base = if self.policy.requires_mutation_declaration() {
            let mut narrowed = context.clone();
            narrowed.require_read_only_execution();
            Cow::Owned(narrowed)
        } else {
            Cow::Borrowed(context)
        };
        let staged = base
            .observe_tool_entry_after_owner_change_at(
                call,
                plan,
                crate::authorization::OperationEntryBoundary::ToolExecutionPolicy,
            )
            .await;
        match staged {
            Ok(Some(current)) => Ok((custody, Cow::Owned(current))),
            Ok(None) => Ok((custody, base)),
            Err(error) => Err(custody.settle_refused(call, Some(context), error).await),
        }
    }
}

struct DispatchAdmissionCustody {
    admissions: Vec<(ToolDispatchAdmissionSource, Arc<dyn ToolDispatchAdmission>)>,
    effect_kind: crate::LiveBridgeEffectKind,
}

impl DispatchAdmissionCustody {
    async fn settle(
        self,
        call: ToolCallView<'_>,
        context: Option<&ToolDispatchContext>,
        outcome: crate::LiveBridgeEffectOutcome,
    ) -> Vec<ToolDispatchSettlementFailure> {
        let mut failures = Vec::new();
        for (admission_source, admission) in self.admissions {
            if let Err(error) = admission
                .record_dispatch_outcome(call, context, self.effect_kind, outcome)
                .await
            {
                failures.push(ToolDispatchSettlementFailure {
                    admission_source,
                    effect_kind: self.effect_kind,
                    physical_outcome: outcome,
                    failure_kind: ToolDispatchTerminalErrorKind::from(error.primary_error()),
                });
            }
        }
        failures
    }

    /// Settle an error met before the inner dispatcher ran: the dispatch
    /// failed, and the error carries any settlement failure.
    async fn settle_refused(
        self,
        call: ToolCallView<'_>,
        context: Option<&ToolDispatchContext>,
        error: ToolError,
    ) -> ToolError {
        let failures = self
            .settle(call, context, crate::LiveBridgeEffectOutcome::Failed)
            .await;
        error.with_settlement_failures(failures)
    }

    async fn settle_result(
        self,
        call: ToolCallView<'_>,
        context: Option<&ToolDispatchContext>,
        outcome: crate::LiveBridgeEffectOutcome,
        result: Result<crate::ops::ToolDispatchOutcome, ToolError>,
    ) -> Result<crate::ops::ToolDispatchOutcome, ToolError> {
        let failures = self.settle(call, context, outcome).await;
        match result {
            Ok(mut result) => {
                result.extend_settlement_failures(failures);
                Ok(result)
            }
            Err(error) => Err(error.with_settlement_failures(failures)),
        }
    }
}

#[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
#[cfg_attr(not(target_arch = "wasm32"), async_trait)]
impl<T: AgentToolDispatcher + ?Sized + 'static> AgentToolDispatcher
    for ExecutionPolicyGatedDispatcher<T>
{
    async fn resolve_tool_application(
        &self,
        source_tool: &str,
        request: &crate::ToolApplicationRequest,
        invocation: &serde_json::Value,
        context: &ToolDispatchContext,
    ) -> Result<crate::tool_application::ToolApplicationResolution, ToolError> {
        // Source inspection and resources/read do not invoke the original
        // tool. A resolved target call still passes this execution gate later.
        if !self
            .policy
            .permits_call(source_tool, ToolMutationClass::ReadOnly)
        {
            return Err(self.denial_error(source_tool));
        }
        let mut context = context.clone();
        if self.policy.requires_mutation_declaration() {
            context.require_read_only_execution();
        }
        self.inner
            .resolve_tool_application(source_tool, request, invocation, &context)
            .await
    }

    fn tools(&self) -> Arc<[Arc<ToolDef>]> {
        self.inner.tools()
    }

    fn tool_catalog_capabilities(&self) -> ToolCatalogCapabilities {
        self.inner.tool_catalog_capabilities()
    }

    fn tool_catalog(&self) -> Arc<[ToolCatalogEntry]> {
        self.inner.tool_catalog()
    }

    fn tool_mutation_class(&self, tool_name: &str) -> ToolMutationClass {
        self.inner.tool_mutation_class(tool_name)
    }

    fn live_bridge_effect_kind(&self, tool_name: &str) -> crate::LiveBridgeEffectKind {
        self.inner.live_bridge_effect_kind(tool_name)
    }

    fn review_entry_support(&self, tool_name: &str) -> crate::approval::review::ReviewEntrySupport {
        self.inner.review_entry_support(tool_name)
    }

    fn execution_binding_epoch(&self, tool_name: &str) -> u64 {
        self.inner.execution_binding_epoch(tool_name)
    }

    fn pending_catalog_sources(&self) -> Arc<[String]> {
        self.inner.pending_catalog_sources()
    }

    /// The gate adjudicates scoped tool grants when it carries a grant gate;
    /// otherwise as far as its inner dispatcher does.
    fn adjudicates_tool_grants(&self) -> bool {
        self.tool_grant_gate.is_some() || self.inner.adjudicates_tool_grants()
    }

    fn execution_binding_fingerprint(
        &self,
        tool_name: &str,
    ) -> Result<crate::EphemeralToolBindingFingerprint, crate::ToolExecutionResolutionError> {
        if !self.permits_inner_call(tool_name) {
            return Err(match self.denial_error(tool_name) {
                ToolError::NotFound { .. } => crate::ToolExecutionResolutionError::NotFound {
                    tool_name: tool_name.to_string(),
                },
                _ => crate::ToolExecutionResolutionError::AccessDenied {
                    tool_name: tool_name.to_string(),
                },
            });
        }
        let catalog = self.tool_catalog();
        let entry = catalog
            .iter()
            .find(|entry| entry.tool.name == tool_name)
            .ok_or_else(|| crate::ToolExecutionResolutionError::NotFound {
                tool_name: tool_name.to_string(),
            })?;
        Ok(crate::ephemeral_tool_catalog_binding_fingerprint(entry)
            .with_live_authority(0, 0)
            .with_dependency(&self.inner.execution_binding_fingerprint(tool_name)?))
    }

    fn resolve_execution_plan(
        &self,
        call: ToolCallView<'_>,
        dispatch_context: &ToolDispatchContext,
        resolution_context: &crate::ToolExecutionResolutionContext,
    ) -> Result<crate::ResolvedToolExecutionPlan, crate::ToolExecutionResolutionError> {
        if !self.permits_inner_call(call.name) {
            return Err(match self.denial_error(call.name) {
                ToolError::NotFound { .. } => crate::ToolExecutionResolutionError::NotFound {
                    tool_name: call.name.to_string(),
                },
                _ => crate::ToolExecutionResolutionError::AccessDenied {
                    tool_name: call.name.to_string(),
                },
            });
        }
        self.inner
            .resolve_execution_plan(call, dispatch_context, resolution_context)
    }

    fn validate_resolved_execution_plan(
        &self,
        call: ToolCallView<'_>,
        resolution_context: &crate::ToolExecutionResolutionContext,
        plan: &crate::ResolvedToolExecutionPlan,
    ) -> Result<(), crate::ToolExecutionResolutionError> {
        if !self.permits_inner_call(call.name) {
            return Err(match self.denial_error(call.name) {
                ToolError::NotFound { .. } => crate::ToolExecutionResolutionError::NotFound {
                    tool_name: call.name.to_string(),
                },
                _ => crate::ToolExecutionResolutionError::AccessDenied {
                    tool_name: call.name.to_string(),
                },
            });
        }
        self.inner
            .validate_resolved_execution_plan(call, resolution_context, plan)
    }

    async fn dispatch(
        &self,
        call: ToolCallView<'_>,
    ) -> Result<crate::ops::ToolDispatchOutcome, ToolError> {
        let custody = match self.admit(call, None).await {
            Ok(custody) => custody,
            // The gate's one certification boundary: met before its inner
            // dispatcher ran.
            Err(refused) => return Err(refused.not_dispatched()),
        };
        // The grant gate's admission is the last await before the hand-off.
        if let Err(refused) = self.admit_grant_gated_call(call, None).await {
            return Err(custody
                .settle_refused(call, None, refused)
                .await
                .not_dispatched());
        }
        let result = if self.policy.requires_mutation_declaration() {
            let mut context = ToolDispatchContext::default();
            context.require_read_only_execution();
            self.inner.dispatch_with_context(call, &context).await
        } else {
            self.inner.dispatch(call).await
        };
        let outcome = if result.is_ok() {
            crate::LiveBridgeEffectOutcome::Committed
        } else {
            crate::LiveBridgeEffectOutcome::Unknown
        };
        custody.settle_result(call, None, outcome, result).await
    }

    async fn dispatch_with_context(
        &self,
        call: ToolCallView<'_>,
        context: &ToolDispatchContext,
    ) -> Result<crate::ops::ToolDispatchOutcome, ToolError> {
        let (custody, dispatch_context) = match self.enter_with_context(call, context, None).await {
            Ok(entered) => entered,
            // The gate's one certification boundary: met before its inner
            // dispatcher ran.
            Err(refused) => return Err(refused.not_dispatched()),
        };
        // The grant gate's admission is the last await before the hand-off.
        if let Err(refused) = self
            .admit_grant_gated_call(call, Some(&*dispatch_context))
            .await
        {
            return Err(custody
                .settle_refused(call, Some(context), refused)
                .await
                .not_dispatched());
        }
        let result = self
            .inner
            .dispatch_with_context(call, &dispatch_context)
            .await;
        let result = dispatch_context.observe_tool_outcome(custody.effect_kind, result);
        let outcome = if result.is_ok() {
            crate::LiveBridgeEffectOutcome::Committed
        } else {
            crate::LiveBridgeEffectOutcome::Unknown
        };
        custody
            .settle_result(call, Some(context), outcome, result)
            .await
    }

    async fn dispatch_resolved_with_context(
        &self,
        call: ToolCallView<'_>,
        context: &ToolDispatchContext,
        plan: &crate::ResolvedToolExecutionPlan,
    ) -> Result<crate::ops::ToolDispatchOutcome, ToolError> {
        let (custody, dispatch_context) =
            match self.enter_with_context(call, context, Some(plan)).await {
                Ok(entered) => entered,
                // The gate's one certification boundary: met before its
                // inner dispatcher ran.
                Err(refused) => return Err(refused.not_dispatched()),
            };
        // The grant gate's admission is the last await before the hand-off.
        if let Err(refused) = self
            .admit_grant_gated_call(call, Some(&*dispatch_context))
            .await
        {
            return Err(custody
                .settle_refused(call, Some(context), refused)
                .await
                .not_dispatched());
        }
        let result = self
            .inner
            .dispatch_resolved_with_context(call, &dispatch_context, plan)
            .await;
        let result = dispatch_context.observe_tool_outcome(custody.effect_kind, result);
        let outcome = if result.is_ok() {
            crate::LiveBridgeEffectOutcome::Committed
        } else {
            crate::LiveBridgeEffectOutcome::Unknown
        };
        custody
            .settle_result(call, Some(context), outcome, result)
            .await
    }

    async fn poll_external_updates(&self) -> ExternalToolUpdate {
        self.inner.poll_external_updates().await
    }

    fn external_tool_surface_snapshot(&self) -> Option<crate::ExternalToolSurfaceSnapshot> {
        self.inner.external_tool_surface_snapshot()
    }

    fn capabilities(&self) -> DispatcherCapabilities {
        self.inner.capabilities()
    }

    fn bind_ops_lifecycle(
        self: Arc<Self>,
        registry: Arc<dyn crate::ops_lifecycle::OpsLifecycleRegistry>,
        owner_bridge_session_id: crate::types::SessionId,
    ) -> Result<BindOutcome, OpsLifecycleBindError> {
        let owned = Arc::try_unwrap(self).map_err(|_| OpsLifecycleBindError::SharedOwnership)?;
        // An inner dispatcher that needs the binding but is still shared
        // cannot be rebound. Leaving it unbound would silently drop its owner
        // session and registry, so the bind is rejected.
        if owned.inner.capabilities().ops_lifecycle && Arc::strong_count(&owned.inner) != 1 {
            return Err(OpsLifecycleBindError::SharedOwnership);
        }
        if Arc::strong_count(&owned.inner) == 1 {
            let outcome = owned
                .inner
                .bind_ops_lifecycle(registry, owner_bridge_session_id)?;
            let bound = outcome.was_bound();
            let inner = outcome.into_dispatcher();
            let gated = Arc::new(ExecutionPolicyGatedDispatcher {
                inner,
                policy: owned.policy,
                consequence_policy: owned.consequence_policy,
                dispatch_admission: owned.dispatch_admission,
                tool_grant_gate: owned.tool_grant_gate,
            });
            Ok(if bound {
                BindOutcome::Bound(gated)
            } else {
                BindOutcome::Skipped(gated)
            })
        } else {
            Ok(BindOutcome::Skipped(Arc::new(
                ExecutionPolicyGatedDispatcher {
                    inner: owned.inner,
                    policy: owned.policy,
                    consequence_policy: owned.consequence_policy,
                    dispatch_admission: owned.dispatch_admission,
                    tool_grant_gate: owned.tool_grant_gate,
                },
            )))
        }
    }

    fn completion_enrichment(
        &self,
    ) -> Option<Arc<dyn crate::completion_feed::CompletionEnrichmentProvider>> {
        self.inner.completion_enrichment()
    }

    fn bind_mcp_server_lifecycle_handle(
        &self,
        handle: Arc<dyn crate::handles::McpServerLifecycleHandle>,
    ) {
        self.inner.bind_mcp_server_lifecycle_handle(handle);
    }

    fn bind_external_tool_surface_handle(
        &self,
        handle: Arc<dyn crate::handles::ExternalToolSurfaceHandle>,
    ) {
        self.inner.bind_external_tool_surface_handle(handle);
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
pub(crate) mod tests {
    use super::*;
    use crate::handles::{
        DslTransitionError, ExternalToolSurfaceHandle, ExternalToolSurfaceInput,
        ExternalToolSurfaceTransition, McpServerLifecycleHandle, SurfaceDiagnosticSnapshot,
        SurfaceSnapshot,
    };
    use crate::ops_lifecycle::{
        OperationCompletionWatch, OperationLifecycleSnapshot, OperationPeerHandle,
        OperationProgressUpdate, OpsLifecycleError, OpsLifecycleRegistry,
    };
    use crate::tool_scope::ExternalToolSurfaceGlobalPhase;
    use crate::types::ToolResult;
    use crate::{
        BoundToolConsequencePolicy, MobMemberBinding, PolicyDigest, PolicyEvaluationProvenance,
        PolicyEvaluationSupervisorConfig, PolicyId, PolicyProviderGeneration, PolicyProviderId,
        PolicyRevision, ToolConsequenceDenial, ToolConsequenceFailure,
        ToolConsequenceNarrowingPolicy, ToolConsequencePolicyRegistry,
        ToolConsequencePolicySnapshot, ToolConsequenceRequest, ToolConsequenceVerdict,
    };
    use std::collections::BTreeSet;
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicBool, Ordering};

    fn name_set(names: &[&str]) -> ToolNameSet {
        names.iter().copied().collect()
    }

    fn resolved(policy: ToolAccessPolicy) -> ToolExecutionPolicy {
        ToolExecutionPolicy::resolve(policy).expect("resolvable policy")
    }

    /// #1807: the names a policy makes unreachable by name alone become a
    /// visibility filter; read-only intent, decided per call on the owning
    /// dispatcher's declaration, contributes nothing.
    #[test]
    fn static_visibility_filter_covers_only_name_decidable_constraints() {
        assert_eq!(
            ToolExecutionPolicy::unrestricted().static_visibility_filter(),
            crate::ToolFilter::All
        );
        assert_eq!(
            resolved(ToolAccessPolicy::DenyList(name_set(&[
                "spawn_member",
                "wire_members"
            ])))
            .static_visibility_filter(),
            crate::ToolFilter::Deny(name_set(&["spawn_member", "wire_members"]))
        );
        assert_eq!(
            resolved(ToolAccessPolicy::AllowList(name_set(&["alpha", "beta"])))
                .static_visibility_filter(),
            crate::ToolFilter::Allow(name_set(&["alpha", "beta"]))
        );
        assert_eq!(
            resolved(ToolAccessPolicy::ReadOnly).static_visibility_filter(),
            crate::ToolFilter::All,
            "read-only intent is conditional: its tools stay visible"
        );
        assert_eq!(
            resolved(ToolAccessPolicy::Constraints(vec![
                crate::ops::ToolAccessConstraint::AllowNames(name_set(&["alpha", "beta"])),
                crate::ops::ToolAccessConstraint::DenyNames(name_set(&["beta"])),
                crate::ops::ToolAccessConstraint::ReadOnly,
            ]))
            .static_visibility_filter(),
            crate::ToolFilter::Allow(name_set(&["alpha"])),
            "an allow list minus its denied names; read-only adds nothing"
        );
        assert_eq!(
            resolved(ToolAccessPolicy::Constraints(vec![
                crate::ops::ToolAccessConstraint::DenyNames(name_set(&["beta"])),
                crate::ops::ToolAccessConstraint::ReadOnly,
            ]))
            .static_visibility_filter(),
            crate::ToolFilter::Deny(name_set(&["beta"]))
        );
    }

    struct BlockingAdmission {
        released: AtomicBool,
        notify: tokio::sync::Notify,
        effect_kinds: Mutex<Vec<crate::LiveBridgeEffectKind>>,
        outcomes: Mutex<Vec<crate::LiveBridgeEffectOutcome>>,
    }

    impl BlockingAdmission {
        fn new() -> Self {
            Self {
                released: AtomicBool::new(false),
                notify: tokio::sync::Notify::new(),
                effect_kinds: Mutex::new(Vec::new()),
                outcomes: Mutex::new(Vec::new()),
            }
        }

        fn release(&self) {
            self.released.store(true, Ordering::Release);
            self.notify.notify_waiters();
        }
    }

    #[async_trait::async_trait]
    impl ToolDispatchAdmission for BlockingAdmission {
        async fn await_dispatch_admission(
            &self,
            _call: ToolCallView<'_>,
            _context: Option<&ToolDispatchContext>,
            effect_kind: crate::LiveBridgeEffectKind,
        ) -> Result<(), ToolError> {
            self.effect_kinds.lock().unwrap().push(effect_kind);
            loop {
                let notified = self.notify.notified();
                if self.released.load(Ordering::Acquire) {
                    return Ok(());
                }
                notified.await;
            }
        }

        async fn record_dispatch_outcome(
            &self,
            _call: ToolCallView<'_>,
            _context: Option<&ToolDispatchContext>,
            _effect_kind: crate::LiveBridgeEffectKind,
            outcome: crate::LiveBridgeEffectOutcome,
        ) -> Result<(), ToolError> {
            self.outcomes.lock().unwrap().push(outcome);
            Ok(())
        }
    }

    fn tool_def(name: &str) -> Arc<ToolDef> {
        Arc::new(ToolDef::new(
            name,
            format!("test tool {name}"),
            serde_json::json!({ "type": "object" }),
        ))
    }

    fn empty_args() -> Box<serde_json::value::RawValue> {
        serde_json::value::RawValue::from_string("{}".to_string()).expect("valid args json")
    }

    /// Inner test dispatcher that records dispatched names and supports the
    /// optional bind surfaces so forwarding can be asserted.
    struct SpyDispatcher {
        tools: Arc<[Arc<ToolDef>]>,
        dispatched: Mutex<Vec<String>>,
        ops_bound: Mutex<bool>,
        mcp_handles_bound: Mutex<usize>,
        surface_handles_bound: Mutex<usize>,
    }

    impl SpyDispatcher {
        fn new(names: &[&str]) -> Self {
            Self {
                tools: names.iter().map(|name| tool_def(name)).collect(),
                dispatched: Mutex::new(Vec::new()),
                ops_bound: Mutex::new(false),
                mcp_handles_bound: Mutex::new(0),
                surface_handles_bound: Mutex::new(0),
            }
        }

        fn dispatched(&self) -> Vec<String> {
            self.dispatched.lock().unwrap().clone()
        }
    }

    #[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
    #[cfg_attr(not(target_arch = "wasm32"), async_trait)]
    impl AgentToolDispatcher for SpyDispatcher {
        fn tools(&self) -> Arc<[Arc<ToolDef>]> {
            Arc::clone(&self.tools)
        }

        async fn dispatch(
            &self,
            call: ToolCallView<'_>,
        ) -> Result<crate::ops::ToolDispatchOutcome, ToolError> {
            self.dispatched.lock().unwrap().push(call.name.to_string());
            Ok(crate::ops::ToolDispatchOutcome::from(ToolResult::new(
                call.id.to_string(),
                "ok".to_string(),
                false,
            )))
        }

        fn capabilities(&self) -> DispatcherCapabilities {
            DispatcherCapabilities {
                ops_lifecycle: true,
            }
        }

        fn bind_ops_lifecycle(
            self: Arc<Self>,
            _registry: Arc<dyn OpsLifecycleRegistry>,
            _owner_bridge_session_id: crate::types::SessionId,
        ) -> Result<BindOutcome, OpsLifecycleBindError> {
            *self.ops_bound.lock().unwrap() = true;
            Ok(BindOutcome::Bound(self))
        }

        fn bind_mcp_server_lifecycle_handle(&self, _handle: Arc<dyn McpServerLifecycleHandle>) {
            *self.mcp_handles_bound.lock().unwrap() += 1;
        }

        fn bind_external_tool_surface_handle(&self, _handle: Arc<dyn ExternalToolSurfaceHandle>) {
            *self.surface_handles_bound.lock().unwrap() += 1;
        }
    }

    /// Fully-unsupported registry stub: the spy dispatcher never calls into
    /// the registry, so every method fails loud if it ever does.
    pub(crate) struct UnsupportedOpsRegistry;

    fn unsupported(op: &str) -> OpsLifecycleError {
        OpsLifecycleError::Unsupported(op.into())
    }

    impl OpsLifecycleRegistry for UnsupportedOpsRegistry {
        fn register_operation(
            &self,
            _spec: crate::ops_lifecycle::OperationSpec,
        ) -> Result<(), OpsLifecycleError> {
            Err(unsupported("register_operation"))
        }

        fn provisioning_succeeded(
            &self,
            _id: &crate::ops::OperationId,
        ) -> Result<(), OpsLifecycleError> {
            Err(unsupported("provisioning_succeeded"))
        }

        fn provisioning_failed(
            &self,
            _id: &crate::ops::OperationId,
            _error: String,
        ) -> Result<(), OpsLifecycleError> {
            Err(unsupported("provisioning_failed"))
        }

        fn peer_ready(
            &self,
            _id: &crate::ops::OperationId,
            _peer: OperationPeerHandle,
        ) -> Result<(), OpsLifecycleError> {
            Err(unsupported("peer_ready"))
        }

        fn register_watcher(
            &self,
            _id: &crate::ops::OperationId,
        ) -> Result<OperationCompletionWatch, OpsLifecycleError> {
            Err(unsupported("register_watcher"))
        }

        fn report_progress(
            &self,
            _id: &crate::ops::OperationId,
            _update: OperationProgressUpdate,
        ) -> Result<(), OpsLifecycleError> {
            Err(unsupported("report_progress"))
        }

        fn complete_operation(
            &self,
            _id: &crate::ops::OperationId,
            _result: crate::ops::OperationResult,
        ) -> Result<(), OpsLifecycleError> {
            Err(unsupported("complete_operation"))
        }

        fn fail_operation(
            &self,
            _id: &crate::ops::OperationId,
            _error: String,
        ) -> Result<(), OpsLifecycleError> {
            Err(unsupported("fail_operation"))
        }

        fn abort_provisioning(
            &self,
            _id: &crate::ops::OperationId,
            _reason: Option<String>,
        ) -> Result<(), OpsLifecycleError> {
            Err(unsupported("abort_provisioning"))
        }

        fn cancel_operation(
            &self,
            _id: &crate::ops::OperationId,
            _reason: Option<String>,
        ) -> Result<(), OpsLifecycleError> {
            Err(unsupported("cancel_operation"))
        }

        fn request_retire(&self, _id: &crate::ops::OperationId) -> Result<(), OpsLifecycleError> {
            Err(unsupported("request_retire"))
        }

        fn mark_retired(&self, _id: &crate::ops::OperationId) -> Result<(), OpsLifecycleError> {
            Err(unsupported("mark_retired"))
        }

        fn snapshot(
            &self,
            _id: &crate::ops::OperationId,
        ) -> Result<Option<OperationLifecycleSnapshot>, OpsLifecycleError> {
            Err(unsupported("snapshot"))
        }

        fn list_operations(&self) -> Result<Vec<OperationLifecycleSnapshot>, OpsLifecycleError> {
            Err(unsupported("list_operations"))
        }

        fn terminate_owner(&self, _reason: String) -> Result<(), OpsLifecycleError> {
            Err(unsupported("terminate_owner"))
        }
    }

    struct NoopMcpLifecycleHandle;

    impl McpServerLifecycleHandle for NoopMcpLifecycleHandle {
        fn apply_connect_pending(&self, _server_id: &str) -> Result<(), DslTransitionError> {
            Ok(())
        }

        fn apply_connected(&self, _server_id: &str) -> Result<(), DslTransitionError> {
            Ok(())
        }

        fn apply_failed(&self, _server_id: &str, _error: &str) -> Result<(), DslTransitionError> {
            Ok(())
        }

        fn apply_disconnected(&self, _server_id: &str) -> Result<(), DslTransitionError> {
            Ok(())
        }

        fn apply_reload(&self, _server_id: &str) -> Result<(), DslTransitionError> {
            Ok(())
        }

        fn pending_server_ids(&self) -> BTreeSet<String> {
            BTreeSet::new()
        }
    }

    /// Rejecting external tool-surface handle stub — the spy dispatcher only
    /// records the bind, so no method is ever exercised.
    struct RejectingSurfaceHandle;

    impl RejectingSurfaceHandle {
        fn reject(context: &'static str) -> DslTransitionError {
            DslTransitionError::guard_rejected(context, "test stub rejects all surface inputs")
        }

        fn empty_snapshot() -> SurfaceDiagnosticSnapshot {
            SurfaceDiagnosticSnapshot {
                surface_phase: ExternalToolSurfaceGlobalPhase::Operating,
                known_surfaces: BTreeSet::new(),
                visible_surfaces: BTreeSet::new(),
                snapshot_epoch: 0,
                snapshot_aligned_epoch: 0,
                has_pending_or_staged: false,
                entries: Vec::new(),
            }
        }
    }

    impl ExternalToolSurfaceHandle for RejectingSurfaceHandle {
        fn apply_surface_input(
            &self,
            _input: ExternalToolSurfaceInput,
        ) -> Result<ExternalToolSurfaceTransition, DslTransitionError> {
            Err(Self::reject("RejectingSurfaceHandle::apply_surface_input"))
        }

        fn register(&self, _surface_id: String) -> Result<(), DslTransitionError> {
            Err(Self::reject("RejectingSurfaceHandle::register"))
        }

        fn stage_add(&self, _surface_id: String, _now_ms: u64) -> Result<(), DslTransitionError> {
            Err(Self::reject("RejectingSurfaceHandle::stage_add"))
        }

        fn stage_remove(
            &self,
            _surface_id: String,
            _now_ms: u64,
        ) -> Result<(), DslTransitionError> {
            Err(Self::reject("RejectingSurfaceHandle::stage_remove"))
        }

        fn stage_reload(
            &self,
            _surface_id: String,
            _now_ms: u64,
        ) -> Result<(), DslTransitionError> {
            Err(Self::reject("RejectingSurfaceHandle::stage_reload"))
        }

        fn apply_boundary(
            &self,
            _surface_id: String,
            _now_ms: u64,
            _staged_intent_sequence: u64,
            _applied_at_turn: u64,
        ) -> Result<(), DslTransitionError> {
            Err(Self::reject("RejectingSurfaceHandle::apply_boundary"))
        }

        fn mark_pending_succeeded(
            &self,
            _surface_id: String,
            _pending_task_sequence: u64,
            _staged_intent_sequence: u64,
        ) -> Result<(), DslTransitionError> {
            Err(Self::reject(
                "RejectingSurfaceHandle::mark_pending_succeeded",
            ))
        }

        fn mark_pending_failed(
            &self,
            _surface_id: String,
            _pending_task_sequence: u64,
            _staged_intent_sequence: u64,
            _cause: crate::tool_scope::ExternalToolSurfaceFailureCause,
        ) -> Result<(), DslTransitionError> {
            Err(Self::reject("RejectingSurfaceHandle::mark_pending_failed"))
        }

        fn call_started(&self, _surface_id: String) -> Result<(), DslTransitionError> {
            Err(Self::reject("RejectingSurfaceHandle::call_started"))
        }

        fn call_finished(&self, _surface_id: String) -> Result<(), DslTransitionError> {
            Err(Self::reject("RejectingSurfaceHandle::call_finished"))
        }

        fn finalize_removal_clean(&self, _surface_id: String) -> Result<(), DslTransitionError> {
            Err(Self::reject(
                "RejectingSurfaceHandle::finalize_removal_clean",
            ))
        }

        fn finalize_removal_forced(&self, _surface_id: String) -> Result<(), DslTransitionError> {
            Err(Self::reject(
                "RejectingSurfaceHandle::finalize_removal_forced",
            ))
        }

        fn snapshot_aligned(&self, _epoch: u64) -> Result<(), DslTransitionError> {
            Err(Self::reject("RejectingSurfaceHandle::snapshot_aligned"))
        }

        fn shutdown_surface(&self) -> Result<(), DslTransitionError> {
            Err(Self::reject("RejectingSurfaceHandle::shutdown_surface"))
        }

        fn surface_snapshot(&self, _surface_id: &str) -> Option<SurfaceSnapshot> {
            None
        }

        fn diagnostic_snapshot(&self) -> SurfaceDiagnosticSnapshot {
            Self::empty_snapshot()
        }

        fn visible_surfaces(&self) -> BTreeSet<String> {
            BTreeSet::new()
        }

        fn removing_surfaces(&self) -> BTreeSet<String> {
            BTreeSet::new()
        }

        fn pending_surfaces(&self) -> BTreeSet<String> {
            BTreeSet::new()
        }

        fn has_pending_or_staged(&self) -> bool {
            false
        }

        fn snapshot_epoch(&self) -> u64 {
            0
        }

        fn snapshot_aligned_epoch(&self) -> u64 {
            0
        }
    }

    fn allow_list(names: &[&str]) -> ToolExecutionPolicy {
        ToolExecutionPolicy::resolve(ToolAccessPolicy::AllowList(names.iter().copied().collect()))
            .expect("allow list resolves")
    }

    fn deny_list(names: &[&str]) -> ToolExecutionPolicy {
        ToolExecutionPolicy::resolve(ToolAccessPolicy::DenyList(names.iter().copied().collect()))
            .expect("deny list resolves")
    }

    fn read_only() -> ToolExecutionPolicy {
        ToolExecutionPolicy::resolve(ToolAccessPolicy::ReadOnly).expect("read-only resolves")
    }

    /// Inner dispatcher that both records dispatches and declares a mutation
    /// class per name, so the read-only gate can be tested against the exact
    /// declaration seam a real dispatcher implements.
    struct DeclaringDispatcher {
        inner: Arc<SpyDispatcher>,
        classes: Vec<(String, ToolMutationClass)>,
    }

    impl DeclaringDispatcher {
        fn new(declared: &[(&str, ToolMutationClass)], undeclared: &[&str]) -> Self {
            let names: Vec<&str> = declared
                .iter()
                .map(|(name, _)| *name)
                .chain(undeclared.iter().copied())
                .collect();
            Self {
                inner: Arc::new(SpyDispatcher::new(&names)),
                classes: declared
                    .iter()
                    .map(|(name, class)| ((*name).to_string(), *class))
                    .collect(),
            }
        }

        fn dispatched(&self) -> Vec<String> {
            self.inner.dispatched()
        }
    }

    #[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
    #[cfg_attr(not(target_arch = "wasm32"), async_trait)]
    impl AgentToolDispatcher for DeclaringDispatcher {
        fn tools(&self) -> Arc<[Arc<ToolDef>]> {
            self.inner.tools()
        }

        fn tool_mutation_class(&self, tool_name: &str) -> ToolMutationClass {
            self.classes
                .iter()
                .find(|(name, _)| name == tool_name)
                .map(|(_, class)| *class)
                .unwrap_or_default()
        }

        async fn dispatch(
            &self,
            call: ToolCallView<'_>,
        ) -> Result<crate::ops::ToolDispatchOutcome, ToolError> {
            self.inner.dispatch(call).await
        }

        async fn dispatch_with_context(
            &self,
            call: ToolCallView<'_>,
            context: &ToolDispatchContext,
        ) -> Result<crate::ops::ToolDispatchOutcome, ToolError> {
            self.inner.dispatch_with_context(call, context).await
        }
    }

    async fn dispatch_named<T: AgentToolDispatcher + ?Sized>(
        dispatcher: &T,
        name: &str,
    ) -> Result<crate::ops::ToolDispatchOutcome, ToolError> {
        let args = empty_args();
        let call = ToolCallView {
            id: "call-1",
            name,
            args: &args,
        };
        dispatcher.dispatch(call).await
    }

    async fn dispatch_named_with_context<T: AgentToolDispatcher + ?Sized>(
        dispatcher: &T,
        name: &str,
    ) -> Result<crate::ops::ToolDispatchOutcome, ToolError> {
        let args = empty_args();
        let call = ToolCallView {
            id: "call-1",
            name,
            args: &args,
        };
        dispatcher
            .dispatch_with_context(call, &ToolDispatchContext::default())
            .await
    }

    // ── Resolver ─────────────────────────────────────────────────────────

    #[test]
    fn resolve_inherit_fails_closed_with_typed_error() {
        let err = ToolExecutionPolicy::resolve(ToolAccessPolicy::Inherit)
            .expect_err("inherit must not resolve at the execution seam");
        assert_eq!(err, ToolExecutionPolicyError::UnresolvedInherit);
        assert_eq!(err.error_code(), "tool_execution_policy_unresolved_inherit");
    }

    #[test]
    fn resolve_allow_and_deny_lists_carry_over() {
        assert!(allow_list(&["a"]).permits("a"));
        assert!(!allow_list(&["a"]).permits("b"));
        assert!(!deny_list(&["a"]).permits("a"));
        assert!(deny_list(&["a"]).permits("b"));
        assert!(ToolExecutionPolicy::unrestricted().permits("anything"));
        assert!(ToolExecutionPolicy::unrestricted().is_unrestricted());
        assert!(!allow_list(&["a"]).is_unrestricted());
        assert!(!deny_list(&["a"]).is_unrestricted());
    }

    /// `monitor_start` is never wider than `shell`: a name list that leaves
    /// `shell` out refuses a `monitor_start` call too, and read-only intent
    /// still decides on the call's own class.
    #[test]
    fn a_name_list_that_leaves_shell_out_refuses_monitor_start() {
        use crate::ToolMutationClass::{Mutating, ReadOnly};

        assert!(!deny_list(&["shell"]).permits_call("monitor_start", Mutating));
        assert!(!deny_list(&["shell"]).permits("monitor_start"));
        assert!(deny_list(&["shell"]).permits("shell_jobs"));
        assert!(!allow_list(&["monitor_start"]).permits_call("monitor_start", Mutating));
        assert!(allow_list(&["monitor_start", "shell"]).permits_call("monitor_start", Mutating));
        assert!(deny_list(&["monitor_start"]).permits("shell"));
        assert!(deny_list(&["other"]).permits_call("monitor_start", Mutating));
        assert!(ToolExecutionPolicy::unrestricted().permits_call("monitor_start", Mutating));
        // Read-only refuses the monitor for its own class, and would admit a
        // read-only tool of that name whatever `shell` declares.
        assert!(!read_only().permits_call("monitor_start", Mutating));
        assert!(read_only().permits_call("monitor_start", ReadOnly));
    }

    // ── List preservation ────────────────────────────────────────────────

    #[test]
    fn gated_dispatcher_preserves_tools_and_catalog_byte_identically() {
        let inner = Arc::new(SpyDispatcher::new(&["alpha", "beta", "gamma"]));
        let inner_tools = inner.tools();
        let inner_catalog = inner.tool_catalog();
        let gated = ExecutionPolicyGatedDispatcher::new(Arc::clone(&inner), allow_list(&["alpha"]));

        let gated_tools = gated.tools();
        assert_eq!(gated_tools.len(), inner_tools.len());
        for (gated_tool, inner_tool) in gated_tools.iter().zip(inner_tools.iter()) {
            // Same Arc — content AND identity preserved, so the LLM-visible
            // list (and the prompt-cache prefix derived from it) is unchanged.
            assert!(Arc::ptr_eq(gated_tool, inner_tool));
        }
        let gated_catalog = gated.tool_catalog();
        assert_eq!(gated_catalog.len(), inner_catalog.len());
        for (gated_entry, inner_entry) in gated_catalog.iter().zip(inner_catalog.iter()) {
            assert!(Arc::ptr_eq(&gated_entry.tool, &inner_entry.tool));
        }
        assert_eq!(
            gated.tool_catalog_capabilities(),
            inner.tool_catalog_capabilities()
        );
        assert_eq!(gated.capabilities(), inner.capabilities());
    }

    #[tokio::test]
    async fn gated_dispatcher_denies_plan_resolution_and_resolved_dispatch() {
        let inner = Arc::new(SpyDispatcher::new(&["alpha", "beta"]));
        let gated = ExecutionPolicyGatedDispatcher::new(Arc::clone(&inner), allow_list(&["alpha"]));
        let args = empty_args();
        let call = ToolCallView {
            id: "call-plan",
            name: "beta",
            args: &args,
        };
        let resolution = crate::ToolExecutionResolutionContext::new(
            crate::ToolDeadlineChain::new(vec![crate::ToolDeadlineContributor::finite(
                crate::ToolDeadlineOwner::CoreToolDispatch,
                std::time::Duration::from_mins(10),
            )])
            .unwrap(),
        );

        let error = gated
            .resolve_execution_plan(call, &ToolDispatchContext::default(), &resolution)
            .expect_err("policy-denied tools must not resolve execution preparation");

        assert_eq!(
            error,
            crate::ToolExecutionResolutionError::AccessDenied {
                tool_name: "beta".to_string(),
            }
        );
        let bypass_plan = crate::ToolExecutionContract::default()
            .resolve_default(resolution.deadlines().clone())
            .expect("test fast plan resolves");
        let dispatch_error = gated
            .dispatch_resolved_with_context(call, &ToolDispatchContext::default(), &bypass_plan)
            .await
            .expect_err("policy gate must be rechecked at resolved dispatch");
        assert!(matches!(dispatch_error, ToolError::AccessDenied { .. }));
        assert!(inner.dispatched().is_empty());
    }

    // ── Allow/deny matrices ──────────────────────────────────────────────

    #[tokio::test]
    async fn allow_list_matrix_permits_listed_denies_rest() {
        let inner = Arc::new(SpyDispatcher::new(&["alpha", "beta"]));
        let gated = ExecutionPolicyGatedDispatcher::new(Arc::clone(&inner), allow_list(&["alpha"]));

        let outcome = dispatch_named(&gated, "alpha")
            .await
            .expect("allow-listed tool must dispatch");
        assert!(!outcome.result.is_error);

        let err = dispatch_named(&gated, "beta")
            .await
            .expect_err("non-listed known tool must be denied");
        assert_eq!(err, ToolError::access_denied("beta"));
        assert_eq!(err.error_code(), "access_denied");

        // Unknown name blocked by policy stays not_found — the gate must not
        // claim a policy denial for a tool that does not exist.
        let err = dispatch_named(&gated, "missing")
            .await
            .expect_err("unknown tool must not dispatch");
        assert_eq!(err, ToolError::not_found("missing"));

        assert_eq!(inner.dispatched(), vec!["alpha".to_string()]);
    }

    #[tokio::test]
    async fn deny_list_matrix_denies_listed_permits_rest() {
        let inner = Arc::new(SpyDispatcher::new(&["alpha", "beta"]));
        let gated = ExecutionPolicyGatedDispatcher::new(Arc::clone(&inner), deny_list(&["beta"]));

        dispatch_named_with_context(&gated, "alpha")
            .await
            .expect("non-denied tool must dispatch");

        let err = dispatch_named_with_context(&gated, "beta")
            .await
            .expect_err("deny-listed tool must be denied");
        assert_eq!(err, ToolError::access_denied("beta"));

        // Deny-listed name unknown to the inner dispatcher: not_found (the
        // tool does not exist; the policy verdict cannot invent it).
        let gated_ghost =
            ExecutionPolicyGatedDispatcher::new(Arc::clone(&inner), deny_list(&["ghost"]));
        let err = dispatch_named(&gated_ghost, "ghost")
            .await
            .expect_err("unknown deny-listed tool must not dispatch");
        assert_eq!(err, ToolError::not_found("ghost"));

        // Unknown name permitted by policy forwards to inner, which reports
        // its own truth (the spy dispatches anything, proving forwarding).
        dispatch_named(&gated, "gamma")
            .await
            .expect("policy-permitted unknown name forwards to inner");
        assert_eq!(
            inner.dispatched(),
            vec!["alpha".to_string(), "gamma".to_string()]
        );
    }

    #[tokio::test]
    async fn memory_search_denied_when_absent_from_allow_list() {
        let inner = Arc::new(SpyDispatcher::new(&["memory_search", "read_file"]));
        let gated =
            ExecutionPolicyGatedDispatcher::new(Arc::clone(&inner), allow_list(&["read_file"]));

        let err = dispatch_named(&gated, "memory_search")
            .await
            .expect_err("memory_search absent from allow list must be denied");
        assert_eq!(err, ToolError::access_denied("memory_search"));
        assert!(inner.dispatched().is_empty());
    }

    // ── Read-only intent ─────────────────────────────────────────────────

    async fn assert_read_only_context_survives_entry_reprepare(resolved: bool) {
        use crate::authorization::{
            AuthorizationOperation, OperationAuthorizationError, OperationAuthorizationFacts,
            OperationObservation, OperationObservationError, OperationRefusalKind,
            OperationRefused, PreparedAuthorizationBinding, PreparedOperationAuthorization,
            PreparedOperationCheck, ToolAuthorizationFacts, ToolAuthorizationTarget,
            WorkAuthorization, WorkAuthorizationContext,
        };
        use std::sync::atomic::AtomicUsize;

        struct Probe {
            refresh_on_entry: bool,
            refreshed: AtomicBool,
            preparations: AtomicUsize,
            observations: Mutex<Vec<(bool, OperationObservation)>>,
        }
        struct Work(Arc<Probe>);
        struct Prepared {
            probe: Arc<Probe>,
            binding: PreparedAuthorizationBinding,
            refreshed: bool,
        }
        impl WorkAuthorization for Work {
            fn prepare(
                &self,
                binding: &PreparedAuthorizationBinding,
            ) -> Result<Arc<dyn PreparedOperationAuthorization>, OperationAuthorizationError>
            {
                self.0.preparations.fetch_add(1, Ordering::SeqCst);
                Ok(Arc::new(Prepared {
                    probe: Arc::clone(&self.0),
                    binding: binding.clone(),
                    refreshed: self.0.refreshed.load(Ordering::SeqCst),
                }))
            }
        }
        impl PreparedOperationAuthorization for Prepared {
            fn review_tier(&self) -> crate::authorization::OperationReviewTier {
                crate::authorization::OperationReviewTier::R1
            }

            fn check_current(
                &self,
                binding: &PreparedAuthorizationBinding,
            ) -> Result<(), OperationAuthorizationError> {
                assert!(self.binding.same_operation(binding));
                if self.refreshed != self.probe.refreshed.load(Ordering::SeqCst) {
                    return Err(
                        OperationRefused::new(OperationRefusalKind::ReprepareRequired).into(),
                    );
                }
                Ok(())
            }

            fn observe(
                &self,
                binding: &PreparedAuthorizationBinding,
                event: OperationObservation,
            ) -> Result<(), OperationObservationError> {
                assert!(self.binding.same_operation(binding));
                if matches!(&event, OperationObservation::Entry(_)) && self.probe.refresh_on_entry {
                    self.probe.refreshed.store(true, Ordering::SeqCst);
                }
                self.probe
                    .observations
                    .lock()
                    .unwrap()
                    .push((self.refreshed, event));
                Ok(())
            }

            fn spend_at_entry(&self) -> Result<(), crate::OperationAuthorizationError> {
                Ok(())
            }
        }
        struct ContextProbe(Mutex<Vec<ToolDispatchContext>>);
        #[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
        #[cfg_attr(not(target_arch = "wasm32"), async_trait)]
        impl AgentToolDispatcher for ContextProbe {
            fn tools(&self) -> Arc<[Arc<ToolDef>]> {
                Arc::from([tool_def("alpha")])
            }

            fn tool_mutation_class(&self, _tool_name: &str) -> ToolMutationClass {
                ToolMutationClass::ReadOnly
            }

            async fn dispatch(
                &self,
                _call: ToolCallView<'_>,
            ) -> Result<crate::ops::ToolDispatchOutcome, ToolError> {
                panic!("governed dispatch must retain its context")
            }

            async fn dispatch_with_context(
                &self,
                call: ToolCallView<'_>,
                context: &ToolDispatchContext,
            ) -> Result<crate::ops::ToolDispatchOutcome, ToolError> {
                self.0.lock().unwrap().push(context.clone());
                Ok(crate::ops::ToolDispatchOutcome::from(ToolResult::new(
                    call.id.into(),
                    "read-completed".into(),
                    false,
                )))
            }
        }

        for nested in [false, true] {
            for refresh_on_entry in [false, true] {
                let probe = Arc::new(Probe {
                    refresh_on_entry,
                    refreshed: AtomicBool::new(false),
                    preparations: AtomicUsize::new(0),
                    observations: Mutex::new(Vec::new()),
                });
                let work = WorkAuthorizationContext::new(
                    Arc::new(Work(Arc::clone(&probe))),
                    crate::OperationExecutionScope::Domain,
                );
                let deadline =
                    crate::ToolDeadlineChain::new(vec![crate::ToolDeadlineContributor::finite(
                        crate::ToolDeadlineOwner::CoreToolDispatch,
                        std::time::Duration::from_secs(1),
                    )])
                    .unwrap();
                let plan = crate::ToolExecutionContract::default()
                    .resolve_default(deadline)
                    .unwrap();
                let binding = PreparedAuthorizationBinding::new(OperationAuthorizationFacts {
                    operation_id: crate::OperationId::new(),
                    execution_scope: crate::OperationExecutionScope::Domain,
                    run_id: None,
                    context_revision: None,
                    operation: AuthorizationOperation::Tool(ToolAuthorizationFacts {
                        call_id: Arc::from("read-call"),
                        name: "alpha".into(),
                        arguments: Arc::from(empty_args()),
                        target: ToolAuthorizationTarget::Dispatcher(Arc::new(plan)),
                    }),
                });
                let prepared = PreparedOperationCheck::prepare(work.clone(), binding).unwrap();
                let context = ToolDispatchContext::default()
                    .with_work_authorization(Some(work.clone()))
                    .with_prepared_authorization(prepared.clone());
                let leaf = Arc::new(ContextProbe(Mutex::new(Vec::new())));
                let inner: Arc<dyn AgentToolDispatcher> = if nested {
                    Arc::new(ExecutionPolicyGatedDispatcher::new(
                        Arc::clone(&leaf),
                        ToolExecutionPolicy::unrestricted(),
                    ))
                } else {
                    leaf.clone()
                };
                let gated = ExecutionPolicyGatedDispatcher::new(inner, read_only());
                let (call, plan) = prepared.tool_dispatch_parts().unwrap();
                let outcome = if resolved {
                    gated
                        .dispatch_resolved_with_context(call, &context, plan)
                        .await
                } else {
                    gated.dispatch_with_context(call, &context).await
                }
                .unwrap();
                assert_eq!(outcome.result.tool_use_id, "read-call");
                assert!(outcome.settlement_failures().is_empty());
                let contexts = leaf.0.lock().unwrap();
                assert_eq!(contexts.len(), 1);
                let dispatched = &contexts[0];
                assert!(dispatched.read_only_execution_required());
                assert!(!context.read_only_execution_required());
                assert!(dispatched.work_authorization().unwrap().same_context(&work));
                let current = dispatched.prepared_authorization().unwrap();
                assert!(current.binding().same_operation(prepared.binding()));
                assert_eq!(current.same_check(&prepared), !refresh_on_entry);
                assert_eq!(
                    probe.preparations.load(Ordering::SeqCst),
                    if refresh_on_entry { 2 } else { 1 }
                );
                let observations = probe.observations.lock().unwrap();
                let layers = if nested { 2 } else { 1 };
                assert_eq!(observations.len(), layers * 2);
                assert!(observations[..layers].iter().all(|(_, event)| {
                    // Each gate names its own staging boundary.
                    matches!(
                        event,
                        OperationObservation::Entry(
                            crate::authorization::OperationEntryBoundary::ToolExecutionPolicy
                        )
                    )
                }));
                assert!(observations[layers..].iter().all(|(refreshed, event)| {
                    *refreshed == refresh_on_entry
                        && matches!(event, OperationObservation::Outcome(_))
                }));
            }
        }
    }

    #[tokio::test]
    async fn read_only_context_survives_entry_reprepare() {
        assert_read_only_context_survives_entry_reprepare(false).await;
    }

    #[tokio::test]
    async fn read_only_resolved_context_survives_entry_reprepare() {
        assert_read_only_context_survives_entry_reprepare(true).await;
    }

    #[tokio::test]
    async fn read_only_admits_declared_reads_and_refuses_everything_else() {
        let inner = Arc::new(DeclaringDispatcher::new(
            &[
                ("datetime", ToolMutationClass::ReadOnly),
                ("shell", ToolMutationClass::Mutating),
            ],
            &["mcp_unknown_tool"],
        ));
        let gated = ExecutionPolicyGatedDispatcher::new(Arc::clone(&inner), read_only());

        let outcome = dispatch_named(&gated, "datetime")
            .await
            .expect("declared read-only tool must dispatch");
        assert!(!outcome.result.is_error);

        let err = dispatch_named(&gated, "shell")
            .await
            .expect_err("declared mutating tool must be denied");
        assert_eq!(err, ToolError::access_denied("shell"));
        assert_eq!(err.error_code(), "access_denied");

        // An undeclared tool (the MCP case) is Unknown, not safe.
        let err = dispatch_named(&gated, "mcp_unknown_tool")
            .await
            .expect_err("undeclared tool must be denied under read-only intent");
        assert_eq!(err, ToolError::access_denied("mcp_unknown_tool"));

        // Mutation check: exactly one call reached the inner dispatcher, so the
        // refusals happened before execution rather than after it.
        assert_eq!(inner.dispatched(), vec!["datetime".to_string()]);
    }

    #[tokio::test]
    async fn read_only_refusal_precedes_execution_on_every_dispatch_entry_point() {
        let inner = Arc::new(DeclaringDispatcher::new(
            &[("shell", ToolMutationClass::Mutating)],
            &[],
        ));
        let gated = ExecutionPolicyGatedDispatcher::new(Arc::clone(&inner), read_only());

        dispatch_named(&gated, "shell")
            .await
            .expect_err("dispatch must deny");
        dispatch_named_with_context(&gated, "shell")
            .await
            .expect_err("dispatch_with_context must deny");
        let args = empty_args();
        let call = ToolCallView {
            id: "call-1",
            name: "shell",
            args: &args,
        };
        let resolution = crate::ToolExecutionResolutionContext::new(
            crate::ToolDeadlineChain::new(vec![crate::ToolDeadlineContributor::finite(
                crate::ToolDeadlineOwner::CoreToolDispatch,
                std::time::Duration::from_mins(10),
            )])
            .expect("deadline chain"),
        );
        gated
            .resolve_execution_plan(call, &ToolDispatchContext::default(), &resolution)
            .expect_err("plan resolution must deny before any execution plan exists");
        assert!(
            inner.dispatched().is_empty(),
            "no read-only denial may reach the inner dispatcher"
        );
    }

    /// The declaration is a property of the owning dispatcher, so a policy
    /// without one in hand must not guess.
    #[test]
    fn read_only_policy_denies_when_no_declaration_is_supplied() {
        let policy = read_only();
        assert!(!policy.permits("datetime"));
        assert!(policy.permits_call("datetime", ToolMutationClass::ReadOnly));
        assert!(!policy.permits_call("datetime", ToolMutationClass::Mutating));
        assert!(!policy.permits_call("datetime", ToolMutationClass::Unknown));
        assert!(policy.is_read_only_intent());
        assert!(!policy.is_unrestricted());
    }

    /// Name-list policies must keep ignoring declarations: a deny-list host
    /// that never opted into read-only intent gets exactly its old behavior.
    #[test]
    fn name_list_policies_ignore_mutation_declarations() {
        assert!(allow_list(&["alpha"]).permits_call("alpha", ToolMutationClass::Mutating));
        assert!(!allow_list(&["alpha"]).permits_call("beta", ToolMutationClass::ReadOnly));
        assert!(deny_list(&["beta"]).permits_call("alpha", ToolMutationClass::Unknown));
        assert!(!deny_list(&["beta"]).permits_call("beta", ToolMutationClass::ReadOnly));
        assert!(
            ToolExecutionPolicy::unrestricted().permits_call("beta", ToolMutationClass::Unknown)
        );
    }

    #[test]
    fn conjunctive_constraints_never_widen_each_other() {
        let policy = ToolAccessPolicy::AllowList(["a"].into_iter().collect())
            .conjoin(ToolAccessPolicy::ReadOnly)
            .expect("concrete policies conjoin");
        let resolved = ToolExecutionPolicy::resolve(policy).expect("constraints resolve");
        assert!(resolved.permits_call("a", ToolMutationClass::ReadOnly));
        assert!(!resolved.permits_call("a", ToolMutationClass::Mutating));
        assert!(!resolved.permits_call("b", ToolMutationClass::ReadOnly));

        let denied = ToolAccessPolicy::AllowList(["a"].into_iter().collect())
            .conjoin(ToolAccessPolicy::DenyList(["a"].into_iter().collect()))
            .expect("concrete policies conjoin");
        assert!(
            !ToolExecutionPolicy::resolve(denied)
                .expect("constraints resolve")
                .permits_call("a", ToolMutationClass::ReadOnly)
        );
    }

    #[test]
    fn empty_constraint_set_is_rejected() {
        assert_eq!(
            ToolExecutionPolicy::resolve(ToolAccessPolicy::Constraints(Vec::new()))
                .expect_err("empty constraints are not unrestricted"),
            ToolExecutionPolicyError::EmptyConstraints
        );
    }

    #[tokio::test]
    async fn read_only_gate_keeps_the_llm_visible_tool_list_unchanged() {
        let inner = Arc::new(DeclaringDispatcher::new(
            &[
                ("datetime", ToolMutationClass::ReadOnly),
                ("shell", ToolMutationClass::Mutating),
            ],
            &[],
        ));
        let gated = ExecutionPolicyGatedDispatcher::new(Arc::clone(&inner), read_only());
        let before: Vec<String> = inner
            .tools()
            .iter()
            .map(|tool| tool.name.to_string())
            .collect();
        let after: Vec<String> = gated
            .tools()
            .iter()
            .map(|tool| tool.name.to_string())
            .collect();
        assert_eq!(
            before, after,
            "read-only gating must not change the prompt-cache prefix"
        );
    }

    // ── Bind survival ────────────────────────────────────────────────────

    #[tokio::test]
    async fn bind_ops_lifecycle_rewrap_keeps_gate_and_registry_binding() {
        let inner = Arc::new(SpyDispatcher::new(&["alpha", "beta"]));
        let gated: Arc<ExecutionPolicyGatedDispatcher<SpyDispatcher>> = Arc::new(
            ExecutionPolicyGatedDispatcher::new(Arc::clone(&inner), allow_list(&["alpha"])),
        );
        // Drop the local inner handle so the wrapper holds the only strong
        // reference and the re-wrap dance can take ownership.
        let inner_probe = Arc::downgrade(&inner);
        drop(inner);

        let outcome = gated
            .bind_ops_lifecycle(
                Arc::new(UnsupportedOpsRegistry),
                crate::types::SessionId::new(),
            )
            .expect("bind must succeed through the gate");
        assert!(outcome.was_bound(), "inner binding must be applied");
        let rebound = outcome.into_dispatcher();

        let inner_alive = inner_probe
            .upgrade()
            .expect("inner dispatcher must survive rebind");
        assert!(
            *inner_alive.ops_bound.lock().unwrap(),
            "ops registry binding must reach the inner dispatcher"
        );

        // The gate must survive the re-wrap: denied tool stays denied.
        let err = dispatch_named_with_context(rebound.as_ref(), "beta")
            .await
            .expect_err("gate must survive bind_ops_lifecycle re-wrap");
        assert_eq!(err, ToolError::access_denied("beta"));
        dispatch_named_with_context(rebound.as_ref(), "alpha")
            .await
            .expect("allow-listed tool must still dispatch after re-wrap");
    }

    #[test]
    fn bind_ops_lifecycle_shared_wrapper_reports_shared_ownership() {
        let inner = Arc::new(SpyDispatcher::new(&["alpha"]));
        let gated: Arc<ExecutionPolicyGatedDispatcher<SpyDispatcher>> = Arc::new(
            ExecutionPolicyGatedDispatcher::new(Arc::clone(&inner), allow_list(&["alpha"])),
        );
        let extra_handle = Arc::clone(&gated);
        let err = match gated.bind_ops_lifecycle(
            Arc::new(UnsupportedOpsRegistry),
            crate::types::SessionId::new(),
        ) {
            Ok(_) => panic!("shared wrapper ownership must refuse rebind"),
            Err(err) => err,
        };
        assert_eq!(err, OpsLifecycleBindError::SharedOwnership);
        drop(extra_handle);
    }

    /// A wrapper or composite whose ops-capable child is still shared cannot
    /// rebind that child. It rejects the bind with `SharedOwnership` and never
    /// returns a dispatcher with the child silently left unbound.
    #[test]
    fn shared_ops_capable_child_rejects_the_bind_in_every_wrapper() {
        fn bind(dispatcher: Arc<dyn AgentToolDispatcher>) -> Result<(), OpsLifecycleBindError> {
            dispatcher
                .bind_ops_lifecycle(
                    Arc::new(UnsupportedOpsRegistry),
                    crate::types::SessionId::new(),
                )
                .map(|_| ())
        }

        let shared: Arc<dyn AgentToolDispatcher> = Arc::new(SpyDispatcher::new(&["alpha"]));
        let wrappers: Vec<(&str, Arc<dyn AgentToolDispatcher>)> = vec![
            (
                "execution policy gate",
                Arc::new(ExecutionPolicyGatedDispatcher::new(
                    Arc::clone(&shared),
                    allow_list(&["alpha"]),
                )),
            ),
            (
                "filtered dispatcher",
                Arc::new(crate::agent::FilteredToolDispatcher::new(
                    Arc::clone(&shared),
                    vec!["alpha".to_string()],
                )),
            ),
            (
                "dynamic composite",
                Arc::new(crate::gateway::DynamicToolComposite::new(vec![Arc::clone(
                    &shared,
                )])),
            ),
            (
                "tool gateway",
                Arc::new(
                    crate::gateway::ToolGatewayBuilder::new()
                        .add_dispatcher(Arc::clone(&shared))
                        .build()
                        .expect("gateway builds"),
                ),
            ),
        ];
        for (label, wrapper) in wrappers {
            assert_eq!(
                bind(wrapper),
                Err(OpsLifecycleBindError::SharedOwnership),
                "{label} must reject a shared ops-capable child"
            );
        }

        // The same composites bind an exclusively owned child.
        let owned: Arc<dyn AgentToolDispatcher> = Arc::new(SpyDispatcher::new(&["alpha"]));
        bind(Arc::new(crate::gateway::DynamicToolComposite::new(vec![
            owned,
        ])))
        .expect("an exclusively owned child binds");
    }

    /// A shared child that does not need the binding passes through the bind
    /// unchanged, next to an exclusively owned ops-capable child that binds.
    #[tokio::test]
    async fn shared_non_ops_child_passes_through_while_the_owned_ops_child_binds() {
        struct PlainDispatcher {
            tools: Arc<[Arc<ToolDef>]>,
        }

        #[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
        #[cfg_attr(not(target_arch = "wasm32"), async_trait)]
        impl AgentToolDispatcher for PlainDispatcher {
            fn tools(&self) -> Arc<[Arc<ToolDef>]> {
                Arc::clone(&self.tools)
            }

            async fn dispatch(
                &self,
                call: ToolCallView<'_>,
            ) -> Result<crate::ops::ToolDispatchOutcome, ToolError> {
                Ok(crate::ops::ToolDispatchOutcome::from(ToolResult::new(
                    call.id.to_string(),
                    "plain".to_string(),
                    false,
                )))
            }
        }

        let plain: Arc<dyn AgentToolDispatcher> = Arc::new(PlainDispatcher {
            tools: Arc::from([tool_def("plain")]),
        });
        let held = Arc::clone(&plain);
        let spy = Arc::new(SpyDispatcher::new(&["alpha"]));
        let spy_probe = Arc::downgrade(&spy);
        let owned: Arc<dyn AgentToolDispatcher> = spy;
        let composite: Arc<dyn AgentToolDispatcher> =
            Arc::new(crate::gateway::DynamicToolComposite::new(vec![
                plain, owned,
            ]));
        let outcome = composite
            .bind_ops_lifecycle(
                Arc::new(UnsupportedOpsRegistry),
                crate::types::SessionId::new(),
            )
            .expect("a shared non-ops child does not block the bind");
        assert!(outcome.was_bound());
        let rebound = outcome.into_dispatcher();
        assert!(
            *spy_probe
                .upgrade()
                .expect("the owned child survives the rebind")
                .ops_bound
                .lock()
                .unwrap(),
            "the owned ops-capable child is bound"
        );
        dispatch_named_with_context(rebound.as_ref(), "plain")
            .await
            .expect("the shared plain child is still dispatchable");
        drop(held);
    }

    #[test]
    fn both_handle_binds_reach_inner_dispatcher() {
        let inner = Arc::new(SpyDispatcher::new(&["alpha"]));
        let gated = ExecutionPolicyGatedDispatcher::new(Arc::clone(&inner), allow_list(&["alpha"]));

        gated.bind_mcp_server_lifecycle_handle(Arc::new(NoopMcpLifecycleHandle));
        gated.bind_external_tool_surface_handle(Arc::new(RejectingSurfaceHandle));

        assert_eq!(
            *inner.mcp_handles_bound.lock().unwrap(),
            1,
            "bind_mcp_server_lifecycle_handle must forward to inner"
        );
        assert_eq!(
            *inner.surface_handles_bound.lock().unwrap(),
            1,
            "bind_external_tool_surface_handle must forward to inner"
        );
    }

    struct FixedConsequenceSnapshot {
        verdict: ToolConsequenceVerdict,
        /// Runs at each evaluation, before the verdict.
        on_evaluate: Option<Box<dyn Fn() + Send + Sync>>,
    }

    impl ToolConsequencePolicySnapshot for FixedConsequenceSnapshot {
        fn provenance(&self) -> PolicyEvaluationProvenance {
            PolicyEvaluationProvenance {
                revision: PolicyRevision(7),
                digest: PolicyDigest::from_canonical_bytes(b"fixed-test-policy"),
            }
        }

        fn evaluate(&self, _request: &ToolConsequenceRequest) -> ToolConsequenceVerdict {
            if let Some(on_evaluate) = &self.on_evaluate {
                on_evaluate();
            }
            self.verdict.clone()
        }
    }

    struct FixedConsequenceProvider {
        provider_id: PolicyProviderId,
        snapshot: Arc<dyn ToolConsequencePolicySnapshot>,
    }

    impl ToolConsequenceNarrowingPolicy for FixedConsequenceProvider {
        fn provider_id(&self) -> &PolicyProviderId {
            &self.provider_id
        }

        fn generation(&self) -> PolicyProviderGeneration {
            PolicyProviderGeneration(1)
        }

        fn snapshot(
            &self,
            _policy_id: &PolicyId,
        ) -> Result<Arc<dyn ToolConsequencePolicySnapshot>, ToolConsequenceFailure> {
            Ok(Arc::clone(&self.snapshot))
        }
    }

    fn bound_consequence_policy(
        verdict: ToolConsequenceVerdict,
        deadline: std::time::Duration,
    ) -> BoundToolConsequencePolicy {
        bound_fixed_consequence_policy(
            FixedConsequenceSnapshot {
                verdict,
                on_evaluate: None,
            },
            deadline,
        )
    }

    /// An allowing consequence policy that runs `on_evaluate` at each
    /// evaluation (on the policy's own worker thread).
    pub(crate) fn allowing_consequence_policy_running(
        on_evaluate: impl Fn() + Send + Sync + 'static,
    ) -> BoundToolConsequencePolicy {
        bound_fixed_consequence_policy(
            FixedConsequenceSnapshot {
                verdict: ToolConsequenceVerdict::Allow,
                on_evaluate: Some(Box::new(on_evaluate)),
            },
            std::time::Duration::from_secs(5),
        )
    }

    fn bound_fixed_consequence_policy(
        snapshot: FixedConsequenceSnapshot,
        deadline: std::time::Duration,
    ) -> BoundToolConsequencePolicy {
        let provider_id = PolicyProviderId::new("test-provider").expect("provider id");
        let policy_id = PolicyId::new("test-policy").expect("policy id");
        let provider: Arc<dyn ToolConsequenceNarrowingPolicy> =
            Arc::new(FixedConsequenceProvider {
                provider_id: provider_id.clone(),
                snapshot: Arc::new(snapshot),
            });
        let registry = Arc::new(
            ToolConsequencePolicyRegistry::new(
                vec![provider],
                PolicyEvaluationSupervisorConfig {
                    workers_per_provider: 1,
                    queue_capacity_per_provider: 1,
                    evaluation_deadline: deadline,
                },
                None,
            )
            .expect("registry"),
        );
        registry
            .bind(
                MobMemberBinding {
                    mob_id: "mob".to_string(),
                    role: "worker".to_string(),
                    member: "member".to_string(),
                },
                provider_id,
                policy_id,
            )
            .expect("binding")
    }

    /// The verdict comes from the policy's own worker thread, on the real
    /// clock. The row runs on a paused clock and holds a blocking task until
    /// the dispatch returned: the paused clock does not advance while a
    /// blocking task runs, so the 100 ms evaluation deadline cannot come due
    /// before the worker answers, however late it is scheduled. A worker that
    /// never answers ends the hold after a minute and fails the row on the
    /// deadline instead of hanging it.
    #[tokio::test(start_paused = true)]
    async fn application_denial_is_narrow_only_and_never_enters_inner_dispatcher() {
        let inner = Arc::new(SpyDispatcher::new(&["alpha"]));
        let gated = ExecutionPolicyGatedDispatcher::new(
            Arc::clone(&inner),
            ToolExecutionPolicy::unrestricted(),
        )
        .with_consequence_policy(bound_fixed_consequence_policy(
            FixedConsequenceSnapshot {
                verdict: ToolConsequenceVerdict::Deny(ToolConsequenceDenial::new(
                    "test_denied",
                    "denied by test policy",
                )),
                // The policy's worker thread runs late, as on a loaded host.
                on_evaluate: Some(Box::new(|| {
                    std::thread::sleep(std::time::Duration::from_millis(150));
                })),
            },
            std::time::Duration::from_millis(100),
        ));

        let (dispatched, hold_until) = std::sync::mpsc::channel::<()>();
        let clock_hold = tokio::task::spawn_blocking(move || {
            let _ = hold_until.recv_timeout(std::time::Duration::from_mins(1));
        });
        let error = dispatch_named_with_context(&gated, "alpha").await;
        drop(dispatched);
        clock_hold.await.unwrap();
        let error = error.expect_err("application policy must deny");
        assert!(matches!(error, ToolError::PolicyDenied { .. }), "{error:?}");
        assert!(inner.dispatched().is_empty());
    }

    #[tokio::test]
    async fn static_denial_precedes_application_policy() {
        let inner = Arc::new(SpyDispatcher::new(&["alpha", "beta"]));
        let gated = ExecutionPolicyGatedDispatcher::new(Arc::clone(&inner), allow_list(&["alpha"]))
            .with_consequence_policy(bound_consequence_policy(
                ToolConsequenceVerdict::Allow,
                std::time::Duration::from_millis(100),
            ));

        let error = dispatch_named_with_context(&gated, "beta")
            .await
            .expect_err("static policy must remain authoritative");
        assert_eq!(error, ToolError::access_denied("beta"));
        assert!(inner.dispatched().is_empty());
    }

    #[tokio::test]
    async fn dispatch_admission_is_outermost_and_still_intersects_ordinary_policy() {
        let inner = Arc::new(SpyDispatcher::new(&["alpha", "beta"]));
        let admission = Arc::new(BlockingAdmission::new());
        let gated = Arc::new(
            ExecutionPolicyGatedDispatcher::new(Arc::clone(&inner), allow_list(&["alpha"]))
                .with_dispatch_admission(Arc::clone(&admission) as Arc<dyn ToolDispatchAdmission>),
        );

        let pending = tokio::spawn({
            let gated = Arc::clone(&gated);
            async move { dispatch_named_with_context(gated.as_ref(), "alpha").await }
        });
        tokio::task::yield_now().await;
        assert!(
            inner.dispatched().is_empty(),
            "inner dispatcher must not observe a provisional tool call"
        );

        let denied = tokio::spawn({
            let gated = Arc::clone(&gated);
            async move { dispatch_named_with_context(gated.as_ref(), "beta").await }
        });
        tokio::task::yield_now().await;
        assert!(inner.dispatched().is_empty());

        admission.release();
        pending
            .await
            .expect("dispatch task")
            .expect("released exact operation must dispatch");
        let denied = denied
            .await
            .expect("denied dispatch task")
            .expect_err("ordinary policy must still narrow released admission");
        assert_eq!(denied, ToolError::access_denied("beta"));
        assert_eq!(inner.dispatched(), vec!["alpha"]);
        let outcomes = admission.outcomes.lock().unwrap().clone();
        assert_eq!(outcomes.len(), 2);
        assert!(outcomes.contains(&crate::LiveBridgeEffectOutcome::Committed));
        assert!(outcomes.contains(&crate::LiveBridgeEffectOutcome::Failed));
    }

    #[tokio::test]
    async fn entered_inner_dispatch_error_is_unknown_not_retriable_failure() {
        struct FailingDispatcher(SpyDispatcher);

        #[async_trait::async_trait]
        impl AgentToolDispatcher for FailingDispatcher {
            fn tools(&self) -> Arc<[Arc<ToolDef>]> {
                self.0.tools()
            }

            async fn dispatch(
                &self,
                _call: ToolCallView<'_>,
            ) -> Result<crate::ops::ToolDispatchOutcome, ToolError> {
                Err(ToolError::ExecutionFailed {
                    message: "physical outcome unavailable".to_string(),
                })
            }
        }

        let admission = Arc::new(BlockingAdmission::new());
        admission.release();
        let gated = ExecutionPolicyGatedDispatcher::new(
            Arc::new(FailingDispatcher(SpyDispatcher::new(&["external"]))),
            ToolExecutionPolicy::unrestricted(),
        )
        .with_dispatch_admission(Arc::clone(&admission) as Arc<dyn ToolDispatchAdmission>);

        dispatch_named(&gated, "external")
            .await
            .expect_err("inner dispatcher reports an error");
        assert_eq!(
            *admission.outcomes.lock().unwrap(),
            vec![crate::LiveBridgeEffectOutcome::Unknown],
            "an error after entering physical dispatch cannot be relabeled as a retryable failure"
        );
    }

    #[tokio::test]
    async fn operation_context_admission_receives_owner_declared_effect_kind() {
        struct MemoryEffectDispatcher(SpyDispatcher);

        #[async_trait::async_trait]
        impl AgentToolDispatcher for MemoryEffectDispatcher {
            fn tools(&self) -> Arc<[Arc<ToolDef>]> {
                self.0.tools()
            }

            fn live_bridge_effect_kind(&self, _tool_name: &str) -> crate::LiveBridgeEffectKind {
                crate::LiveBridgeEffectKind::ReadOnlyMemorySnapshot
            }

            async fn dispatch(
                &self,
                call: ToolCallView<'_>,
            ) -> Result<crate::ops::ToolDispatchOutcome, ToolError> {
                self.0.dispatch(call).await
            }
        }

        let inner = Arc::new(MemoryEffectDispatcher(SpyDispatcher::new(&[
            "memory_search",
        ])));
        let admission = Arc::new(BlockingAdmission::new());
        admission.release();
        let gated = ExecutionPolicyGatedDispatcher::new(inner, ToolExecutionPolicy::unrestricted());
        let context = ToolDispatchContext::default().with_live_bridge_admission(
            crate::LiveBridgeToolDispatchAdmission::new(
                "operation-1",
                Arc::clone(&admission) as Arc<dyn ToolDispatchAdmission>,
            ),
        );
        let args = empty_args();
        gated
            .dispatch_with_context(
                ToolCallView {
                    id: "call-1",
                    name: "memory_search",
                    args: &args,
                },
                &context,
            )
            .await
            .expect("owner-classified dispatch");
        assert_eq!(
            *admission.effect_kinds.lock().unwrap(),
            vec![crate::LiveBridgeEffectKind::ReadOnlyMemorySnapshot]
        );
        assert_eq!(
            *admission.outcomes.lock().unwrap(),
            vec![crate::LiveBridgeEffectOutcome::Committed]
        );
    }

    struct WedgedConsequenceSnapshot;

    impl ToolConsequencePolicySnapshot for WedgedConsequenceSnapshot {
        fn provenance(&self) -> PolicyEvaluationProvenance {
            PolicyEvaluationProvenance {
                revision: PolicyRevision(1),
                digest: PolicyDigest::from_canonical_bytes(b"wedged"),
            }
        }

        fn evaluate(&self, _request: &ToolConsequenceRequest) -> ToolConsequenceVerdict {
            std::thread::sleep(std::time::Duration::from_secs(1));
            ToolConsequenceVerdict::Allow
        }
    }

    #[tokio::test]
    async fn wedged_evaluator_deadlines_and_partition_then_fails_fast() {
        let provider_id = PolicyProviderId::new("wedged-provider").expect("provider id");
        let policy_id = PolicyId::new("policy").expect("policy id");
        let provider: Arc<dyn ToolConsequenceNarrowingPolicy> =
            Arc::new(FixedConsequenceProvider {
                provider_id: provider_id.clone(),
                snapshot: Arc::new(WedgedConsequenceSnapshot),
            });
        let registry = Arc::new(
            ToolConsequencePolicyRegistry::new(
                vec![provider],
                PolicyEvaluationSupervisorConfig {
                    workers_per_provider: 1,
                    queue_capacity_per_provider: 1,
                    evaluation_deadline: std::time::Duration::from_millis(5),
                },
                None,
            )
            .expect("registry"),
        );
        let policy = registry
            .bind(
                MobMemberBinding {
                    mob_id: "mob".to_string(),
                    role: "worker".to_string(),
                    member: "member".to_string(),
                },
                provider_id,
                policy_id,
            )
            .expect("binding");
        let inner = Arc::new(SpyDispatcher::new(&["alpha"]));
        let gated = ExecutionPolicyGatedDispatcher::new(
            Arc::clone(&inner),
            ToolExecutionPolicy::unrestricted(),
        )
        .with_consequence_policy(policy);

        let first = dispatch_named_with_context(&gated, "alpha")
            .await
            .expect_err("wedged policy must deadline");
        assert!(matches!(
            first,
            ToolError::PolicyIndeterminate {
                failure: ToolConsequenceFailure::DeadlineExceeded { .. }
            }
        ));
        let second = dispatch_named_with_context(&gated, "alpha")
            .await
            .expect_err("unhealthy partition must fail fast");
        assert!(matches!(
            second,
            ToolError::PolicyIndeterminate {
                failure: ToolConsequenceFailure::MechanicallyUnhealthy { .. }
            }
        ));
        assert!(inner.dispatched().is_empty());
    }
    struct SettlementProbe {
        admission_error: Option<ToolError>,
        settlement_error: Option<ToolError>,
        outcomes: Mutex<Vec<crate::LiveBridgeEffectOutcome>>,
    }

    impl SettlementProbe {
        fn failing() -> Self {
            Self {
                admission_error: None,
                settlement_error: Some(ToolError::execution_failed_with_data(
                    "private-settlement-secret",
                    serde_json::json!({"private_path": "/custody/secret"}),
                )),
                outcomes: Mutex::new(Vec::new()),
            }
        }
    }

    #[async_trait]
    impl ToolDispatchAdmission for SettlementProbe {
        async fn await_dispatch_admission(
            &self,
            _call: ToolCallView<'_>,
            _context: Option<&ToolDispatchContext>,
            _kind: crate::LiveBridgeEffectKind,
        ) -> Result<(), ToolError> {
            self.admission_error.clone().map_or(Ok(()), Err)
        }

        async fn record_dispatch_outcome(
            &self,
            _call: ToolCallView<'_>,
            _context: Option<&ToolDispatchContext>,
            _kind: crate::LiveBridgeEffectKind,
            outcome: crate::LiveBridgeEffectOutcome,
        ) -> Result<(), ToolError> {
            self.outcomes.lock().unwrap().push(outcome);
            self.settlement_error.clone().map_or(Ok(()), Err)
        }
    }

    #[tokio::test]
    async fn settlement_failure_preserves_prebody_denial_at_all_dispatch_entries() {
        let args = empty_args();
        let call = ToolCallView {
            id: "denied",
            name: "beta",
            args: &args,
        };
        let context = ToolDispatchContext::default();
        let resolution =
            crate::ToolDeadlineChain::new(vec![crate::ToolDeadlineContributor::finite(
                crate::ToolDeadlineOwner::CoreToolDispatch,
                std::time::Duration::from_secs(1),
            )])
            .unwrap();
        let plan = crate::ToolExecutionContract::default()
            .resolve_default(resolution)
            .unwrap();
        let inner = Arc::new(SpyDispatcher::new(&["alpha", "beta"]));
        let admission = Arc::new(SettlementProbe::failing());
        let gated = ExecutionPolicyGatedDispatcher::new(Arc::clone(&inner), allow_list(&["alpha"]))
            .with_dispatch_admission(admission.clone());
        let errors = [
            gated.dispatch(call).await.unwrap_err(),
            gated
                .dispatch_with_context(call, &context)
                .await
                .unwrap_err(),
            gated
                .dispatch_resolved_with_context(call, &context, &plan)
                .await
                .unwrap_err(),
        ];
        for error in errors {
            assert_eq!(error.primary_error(), &ToolError::access_denied("beta"));
            assert_eq!(error.error_code(), "access_denied");
            let outcome = crate::ops::terminal_tool_outcome_for_error(call.id, error);
            assert_eq!(
                outcome.terminal_cause().unwrap().kind(),
                ToolDispatchTerminalErrorKind::AccessDenied
            );
            assert_eq!(outcome.result.tool_use_id, "denied");
            let failures = outcome.settlement_failures();
            assert_eq!(failures.len(), 1);
            assert_eq!(
                failures[0].physical_outcome,
                crate::LiveBridgeEffectOutcome::Failed
            );
            assert_eq!(
                failures[0].failure_kind,
                ToolDispatchTerminalErrorKind::ExecutionFailed
            );
            let public = serde_json::to_string(&outcome.result).unwrap();
            assert!(!public.contains("private-settlement-secret"));
            assert!(!public.contains("/custody/secret"));
        }
        assert!(inner.dispatched().is_empty());
        assert_eq!(
            *admission.outcomes.lock().unwrap(),
            vec![crate::LiveBridgeEffectOutcome::Failed; 3]
        );
    }

    #[tokio::test]
    async fn settlement_failure_preserves_completed_effect_and_attempts_all_admissions() {
        struct CompletedEffect;
        #[async_trait]
        impl AgentToolDispatcher for CompletedEffect {
            fn tools(&self) -> Arc<[Arc<ToolDef>]> {
                Arc::from([tool_def("alpha")])
            }
            async fn dispatch(
                &self,
                call: ToolCallView<'_>,
            ) -> Result<crate::ops::ToolDispatchOutcome, ToolError> {
                Ok(crate::ops::ToolDispatchOutcome::new(
                    ToolResult::new(call.id.into(), "effect-completed".into(), false),
                    vec![crate::ops::AsyncOpRef::detached(
                        crate::ops::OperationId::new(),
                    )],
                    vec![crate::ops::SessionEffect::AppendAssistantBlocks {
                        blocks: vec![crate::types::AssistantBlock::Text {
                            text: "retained-effect".into(),
                            meta: None,
                        }],
                    }],
                ))
            }
        }
        let first = Arc::new(SettlementProbe::failing());
        let second = Arc::new(SettlementProbe {
            settlement_error: None,
            ..SettlementProbe::failing()
        });
        let gated = ExecutionPolicyGatedDispatcher::new(
            Arc::new(CompletedEffect),
            ToolExecutionPolicy::unrestricted(),
        )
        .with_dispatch_admission(first.clone());
        let context = ToolDispatchContext::default().with_live_bridge_admission(
            crate::LiveBridgeToolDispatchAdmission::new("operation", second.clone()),
        );
        let args = empty_args();
        let outcome = gated
            .dispatch_with_context(
                ToolCallView {
                    id: "effect",
                    name: "alpha",
                    args: &args,
                },
                &context,
            )
            .await
            .unwrap();
        assert_eq!(outcome.result.text_content(), "effect-completed");
        assert!(!outcome.result.is_error);
        assert_eq!(outcome.async_ops.len(), 1);
        assert_eq!(outcome.session_effects.len(), 1);
        assert_eq!(outcome.settlement_failures().len(), 1);
        assert_eq!(
            outcome.settlement_failures()[0].admission_source,
            ToolDispatchAdmissionSource::ConfiguredGate
        );
        assert_eq!(
            *first.outcomes.lock().unwrap(),
            vec![crate::LiveBridgeEffectOutcome::Committed]
        );
        assert_eq!(
            *second.outcomes.lock().unwrap(),
            vec![crate::LiveBridgeEffectOutcome::Committed]
        );
    }

    #[tokio::test]
    async fn partial_admission_cleanup_keeps_the_original_refusal() {
        let first = Arc::new(SettlementProbe::failing());
        let second = Arc::new(SettlementProbe {
            admission_error: Some(ToolError::access_denied("alpha")),
            ..SettlementProbe::failing()
        });
        let inner = Arc::new(SpyDispatcher::new(&["alpha"]));
        let gated =
            ExecutionPolicyGatedDispatcher::new(inner.clone(), ToolExecutionPolicy::unrestricted())
                .with_dispatch_admission(first.clone());
        let context = ToolDispatchContext::default().with_live_bridge_admission(
            crate::LiveBridgeToolDispatchAdmission::new("operation", second.clone()),
        );
        let args = empty_args();
        let error = gated
            .dispatch_with_context(
                ToolCallView {
                    id: "partial",
                    name: "alpha",
                    args: &args,
                },
                &context,
            )
            .await
            .unwrap_err();
        assert_eq!(error.primary_error(), &ToolError::access_denied("alpha"));
        assert_eq!(error.settlement_failures().count(), 1);
        assert_eq!(
            *first.outcomes.lock().unwrap(),
            vec![crate::LiveBridgeEffectOutcome::Failed]
        );
        assert!(second.outcomes.lock().unwrap().is_empty());
        assert!(inner.dispatched().is_empty());
    }

    // ── Scoped tool grant gate ───────────────────────────────────────────

    /// A session's grants over a host clock the test moves: one grant opens
    /// every gated name until `deadline`. It records each call it was asked
    /// to admit.
    struct ClockedGrants {
        clock: Arc<std::sync::atomic::AtomicU64>,
        deadline: u64,
        asked: Mutex<Vec<Vec<String>>>,
    }

    impl ClockedGrants {
        fn new(clock: &Arc<std::sync::atomic::AtomicU64>, deadline: u64) -> Self {
            Self {
                clock: Arc::clone(clock),
                deadline,
                asked: Mutex::new(Vec::new()),
            }
        }

        fn asked(&self) -> Vec<String> {
            self.asked
                .lock()
                .unwrap()
                .iter()
                .flatten()
                .cloned()
                .collect()
        }
    }

    #[async_trait::async_trait]
    impl crate::tool_grant::SessionToolGrants for ClockedGrants {
        async fn open_names(
            &self,
            view: &crate::tool_grant::GatedToolView,
            _run_id: Option<&crate::RunId>,
        ) -> Result<ToolNameSet, crate::tool_grant::ToolGrantRefusal> {
            Ok(if self.clock.load(Ordering::SeqCst) < self.deadline {
                view.gated().iter().cloned().collect()
            } else {
                ToolNameSet::new()
            })
        }

        async fn admit_dispatch(
            &self,
            dispatch: crate::tool_grant::ToolGrantDispatch<'_>,
        ) -> Result<(), crate::tool_grant::ToolGrantDispatchRefusal> {
            self.asked.lock().unwrap().push(
                dispatch
                    .targets()
                    .map(|call| call.name.to_owned())
                    .collect(),
            );
            // The seam's own await (its row read) comes before its clock read.
            tokio::task::yield_now().await;
            if self.clock.load(Ordering::SeqCst) < self.deadline {
                Ok(())
            } else {
                Err(dispatch
                    .first()
                    .refused(crate::tool_grant::ToolGrantRefusal::Expired {
                        grant_id: crate::tool_grant::ToolGrantId::mint(),
                        expires_at_ms: self.deadline,
                    }))
            }
        }

        async fn end_run(
            &self,
            _run_id: &crate::RunId,
        ) -> Result<(), crate::tool_grant::ToolGrantRefusal> {
            Ok(())
        }
    }

    /// A dispatch admission the gate awaits before its grant check: while it
    /// is awaited, the host clock reaches the grant's deadline.
    struct ClockAdvancingAdmission {
        clock: Arc<std::sync::atomic::AtomicU64>,
        to: u64,
    }

    #[async_trait::async_trait]
    impl ToolDispatchAdmission for ClockAdvancingAdmission {
        async fn await_dispatch_admission(
            &self,
            _call: ToolCallView<'_>,
            _context: Option<&ToolDispatchContext>,
            _effect_kind: crate::LiveBridgeEffectKind,
        ) -> Result<(), ToolError> {
            tokio::task::yield_now().await;
            self.clock.store(self.to, Ordering::SeqCst);
            Ok(())
        }
    }

    fn tool_grant_gate(
        grants: Arc<ClockedGrants>,
        gated: &[&str],
    ) -> crate::tool_grant::ToolGrantGate {
        crate::tool_grant::gate_over_names(grants, gated)
    }

    fn assert_grant_refusal(error: &ToolError, code: &str) {
        match error.primary_error() {
            ToolError::PolicyDenied { denial } => assert_eq!(denial.code, code),
            other => panic!("expected a policy_denied grant refusal, got {other:?}"),
        }
    }

    /// The grant is live when the call enters the gate, but the gate's
    /// earlier await (a dispatch admission) carries the clock to the
    /// deadline: the grant check runs after it, at the deadline, and the
    /// inner dispatcher never runs.
    #[tokio::test]
    async fn grant_gate_refuses_a_call_whose_adjudication_falls_after_the_deadline() {
        let clock = Arc::new(std::sync::atomic::AtomicU64::new(1_000));
        let grants = Arc::new(ClockedGrants::new(&clock, 2_000));
        let inner = Arc::new(SpyDispatcher::new(&["shell"]));
        let gated = ExecutionPolicyGatedDispatcher::new(
            Arc::clone(&inner),
            ToolExecutionPolicy::unrestricted(),
        )
        .with_dispatch_admission(Arc::new(ClockAdvancingAdmission {
            clock: Arc::clone(&clock),
            to: 2_000,
        }))
        .with_tool_grant_gate(tool_grant_gate(Arc::clone(&grants), &["shell"]));

        let error = dispatch_named(&gated, "shell")
            .await
            .expect_err("a call adjudicated at the deadline is refused");
        assert_grant_refusal(&error, crate::tool_grant::TOOL_GRANT_EXPIRED_CODE);

        clock.store(1_000, Ordering::SeqCst);
        let error = dispatch_named_with_context(&gated, "shell")
            .await
            .expect_err("the context entry adjudicates after its staging too");
        assert_grant_refusal(&error, crate::tool_grant::TOOL_GRANT_EXPIRED_CODE);

        assert!(
            inner.dispatched().is_empty(),
            "the inner dispatcher never runs for a refused grant"
        );
        assert_eq!(grants.asked(), ["shell", "shell"]);

        // Without the late clock, the same gate hands the call on.
        let admitted = ExecutionPolicyGatedDispatcher::new(
            Arc::clone(&inner),
            ToolExecutionPolicy::unrestricted(),
        )
        .with_tool_grant_gate(tool_grant_gate(Arc::clone(&grants), &["shell"]));
        clock.store(1_999, Ordering::SeqCst);
        dispatch_named(&admitted, "shell")
            .await
            .expect("a call adjudicated before the deadline is handed on");
        assert_eq!(inner.dispatched(), ["shell"]);
    }

    #[tokio::test]
    async fn ungated_names_never_consult_the_grant_gate() {
        let clock = Arc::new(std::sync::atomic::AtomicU64::new(5_000));
        // Every grant is past its deadline: a consulted gate would refuse.
        let grants = Arc::new(ClockedGrants::new(&clock, 1_000));
        let inner = Arc::new(SpyDispatcher::new(&["shell", "read_file"]));
        let gated = ExecutionPolicyGatedDispatcher::new(
            Arc::clone(&inner),
            ToolExecutionPolicy::unrestricted(),
        )
        .with_tool_grant_gate(tool_grant_gate(Arc::clone(&grants), &["shell"]));

        dispatch_named(&gated, "read_file")
            .await
            .expect("an ungated name is handed on");
        dispatch_named_with_context(&gated, "read_file")
            .await
            .expect("an ungated name is handed on with a context");
        assert_eq!(inner.dispatched(), ["read_file", "read_file"]);
        assert!(
            grants.asked().is_empty(),
            "the grants are never read for an ungated name"
        );

        let error = dispatch_named(&gated, "shell")
            .await
            .expect_err("the gated name is refused");
        assert_grant_refusal(&error, crate::tool_grant::TOOL_GRANT_EXPIRED_CODE);
        assert_eq!(grants.asked(), ["shell"]);
    }

    /// A gate on the name `shell` adjudicates a `monitor_start` call too.
    /// The monitor is never wider than `shell`, so it stands on the grant
    /// that opens `shell`: where that grant ended before the call is
    /// dispatched, the call is refused as `shell` is, and it never reaches
    /// the tool. While the grant is live the call is handed on.
    #[tokio::test]
    async fn a_gate_on_shell_adjudicates_a_monitor_start_call_as_a_use_of_shell() {
        let clock = Arc::new(std::sync::atomic::AtomicU64::new(5_000));
        // Every grant is past its deadline: the grant that opened `shell` at
        // the model request ended before the calls are dispatched.
        let grants = Arc::new(ClockedGrants::new(&clock, 1_000));
        let inner = Arc::new(SpyDispatcher::new(&["shell", "monitor_start", "read_file"]));
        let gated = ExecutionPolicyGatedDispatcher::new(
            Arc::clone(&inner),
            ToolExecutionPolicy::unrestricted(),
        )
        .with_tool_grant_gate(tool_grant_gate(Arc::clone(&grants), &["shell"]));

        let error = dispatch_named(&gated, "monitor_start")
            .await
            .expect_err("a monitor is refused where the grant of shell ended");
        assert_grant_refusal(&error, crate::tool_grant::TOOL_GRANT_EXPIRED_CODE);
        let error = dispatch_named_with_context(&gated, "monitor_start")
            .await
            .expect_err("the context entry refuses it too");
        assert_grant_refusal(&error, crate::tool_grant::TOOL_GRANT_EXPIRED_CODE);
        assert!(
            inner.dispatched().is_empty(),
            "the monitor never starts under an ended grant of shell"
        );
        assert_eq!(
            grants.asked(),
            ["shell", "shell"],
            "the call is adjudicated as a use of the grant of shell"
        );

        // A live grant of `shell` hands the monitor on.
        clock.store(500, Ordering::SeqCst);
        dispatch_named(&gated, "monitor_start")
            .await
            .expect("a monitor runs under a live grant of shell");
        assert_eq!(inner.dispatched(), ["monitor_start"]);

        // Both gated names must reach the owner in a single request.
        let both_grants = Arc::new(ClockedGrants::new(&clock, 1_000));
        let both = ExecutionPolicyGatedDispatcher::new(
            Arc::clone(&inner),
            ToolExecutionPolicy::unrestricted(),
        )
        .with_tool_grant_gate(tool_grant_gate(
            Arc::clone(&both_grants),
            &["shell", "monitor_start"],
        ));
        dispatch_named(&both, "monitor_start")
            .await
            .expect("both grants are live");
        assert_eq!(
            *both_grants.asked.lock().unwrap(),
            [["shell", "monitor_start"]]
        );
    }

    #[tokio::test]
    async fn a_monitor_cannot_combine_two_nonoverlapping_grants() {
        use crate::tool_grant::{
            GatedToolView, SessionToolGrants, ToolGrantDispatch, ToolGrantDispatchRefusal,
            ToolGrantRefusal,
        };

        // Each observation replaces the only live grant. A dispatcher asking
        // separately would see shell first and monitor_start next, admitting
        // the call without a point where both requirements were satisfied.
        #[derive(Default)]
        struct Alternating(std::sync::atomic::AtomicUsize);

        #[async_trait::async_trait]
        impl SessionToolGrants for Alternating {
            async fn open_names(
                &self,
                _view: &GatedToolView,
                _run_id: Option<&crate::RunId>,
            ) -> Result<ToolNameSet, ToolGrantRefusal> {
                Ok(ToolNameSet::new())
            }

            async fn admit_dispatch(
                &self,
                dispatch: ToolGrantDispatch<'_>,
            ) -> Result<(), ToolGrantDispatchRefusal> {
                tokio::task::yield_now().await;
                let live = ["shell", "monitor_start"][self.0.fetch_add(1, Ordering::SeqCst) % 2];
                for target in dispatch.targets() {
                    if target.name != live {
                        return Err(target.refused(ToolGrantRefusal::Required));
                    }
                }
                Ok(())
            }

            async fn end_run(&self, _run: &crate::RunId) -> Result<(), ToolGrantRefusal> {
                Ok(())
            }
        }

        let grants = Arc::new(Alternating::default());
        let inner = Arc::new(SpyDispatcher::new(&["shell", "monitor_start"]));
        let gated = ExecutionPolicyGatedDispatcher::new(
            Arc::clone(&inner),
            ToolExecutionPolicy::unrestricted(),
        )
        .with_tool_grant_gate(crate::tool_grant::gate_over_names(
            grants.clone(),
            &["shell", "monitor_start"],
        ));
        let error = dispatch_named(&gated, "monitor_start").await.unwrap_err();
        assert_grant_refusal(&error, crate::tool_grant::TOOL_GRANT_REQUIRED_CODE);
        assert_eq!(grants.0.load(Ordering::SeqCst), 1);
        let error = dispatch_named_with_context(&gated, "monitor_start")
            .await
            .unwrap_err();
        assert_grant_refusal(&error, crate::tool_grant::TOOL_GRANT_REQUIRED_CODE);
        assert_eq!(grants.0.load(Ordering::SeqCst), 2);
        assert!(inner.dispatched().is_empty());
    }

    /// Admits a gated call only when it comes from an MCP server the test
    /// granted, and records each call it was asked to admit with its server.
    #[derive(Default)]
    struct ServerGrants {
        granted: Mutex<Vec<String>>,
        asked: Mutex<Vec<(String, Option<String>)>>,
    }

    #[async_trait::async_trait]
    impl crate::tool_grant::SessionToolGrants for ServerGrants {
        async fn open_names(
            &self,
            _view: &crate::tool_grant::GatedToolView,
            _run_id: Option<&crate::RunId>,
        ) -> Result<ToolNameSet, crate::tool_grant::ToolGrantRefusal> {
            Ok(ToolNameSet::new())
        }

        async fn end_run(
            &self,
            _run_id: &crate::RunId,
        ) -> Result<(), crate::tool_grant::ToolGrantRefusal> {
            Ok(())
        }

        async fn admit_dispatch(
            &self,
            dispatch: crate::tool_grant::ToolGrantDispatch<'_>,
        ) -> Result<(), crate::tool_grant::ToolGrantDispatchRefusal> {
            let granted = self.granted.lock().unwrap();
            for call in dispatch.targets() {
                self.asked
                    .lock()
                    .unwrap()
                    .push((call.name.to_string(), call.server.map(str::to_owned)));
                if !call
                    .server
                    .is_some_and(|server| granted.iter().any(|g| g == server))
                {
                    return Err(call.refused(crate::tool_grant::ToolGrantRefusal::Required));
                }
            }
            Ok(())
        }
    }

    fn mcp_tool_def(name: &str, server: &str) -> Arc<ToolDef> {
        Arc::new(
            ToolDef::new(
                name,
                format!("{name} tool"),
                serde_json::json!({"type": "object"}),
            )
            .with_provenance(crate::types::ToolProvenance {
                kind: crate::types::ToolSourceKind::Mcp,
                source_id: server.into(),
                artifact: None,
            }),
        )
    }

    /// A tool of a gated MCP server is gated by its provenance at dispatch,
    /// before any boundary has gated its name (a tool that appeared after
    /// the last boundary): the call is adjudicated with its server and
    /// refused without a grant that covers it, and the inner dispatcher,
    /// where an MCP call's preparation runs, is never reached. A grant of the
    /// server admits it; another server's tool never consults the grants.
    #[tokio::test]
    async fn the_server_gate_refuses_by_provenance_before_the_inner_dispatcher() {
        let grants = Arc::new(ServerGrants::default());
        let mut inner = SpyDispatcher::new(&[]);
        inner.tools = vec![
            mcp_tool_def("open_ticket", "tickets"),
            mcp_tool_def("today", "calendar"),
        ]
        .into();
        let inner = Arc::new(inner);
        let gated = ExecutionPolicyGatedDispatcher::new(
            Arc::clone(&inner),
            ToolExecutionPolicy::unrestricted(),
        )
        .with_tool_grant_gate(crate::tool_grant::gate_over_install(
            Arc::clone(&grants) as Arc<dyn crate::tool_grant::SessionToolGrants>,
            crate::tool_grant::InstalledToolGrantGate {
                gated_servers: std::collections::BTreeSet::from(["tickets".to_string()]),
                ..Default::default()
            },
        ));

        let error = dispatch_named(&gated, "open_ticket")
            .await
            .expect_err("a gated server's tool needs a grant");
        assert_grant_refusal(&error, crate::tool_grant::TOOL_GRANT_REQUIRED_CODE);
        assert!(inner.dispatched().is_empty(), "nothing below the gate ran");
        dispatch_named(&gated, "today")
            .await
            .expect("an ungated server's tool is handed on");
        grants.granted.lock().unwrap().push("tickets".to_string());
        dispatch_named(&gated, "open_ticket")
            .await
            .expect("a grant of the server admits it");
        assert_eq!(inner.dispatched(), ["today", "open_ticket"]);
        assert_eq!(
            *grants.asked.lock().unwrap(),
            [
                ("open_ticket".to_string(), Some("tickets".to_string())),
                ("open_ticket".to_string(), Some("tickets".to_string())),
            ]
        );
    }

    /// A tool leaf's waiting effect entry
    /// ([`ToolDispatchContext::enter_reviewed_effect_held_after_owner_change`]),
    /// called from outside the agent module, behind the call-level execution
    /// policy gate. An adapter below the gate begins an owner change on the
    /// work's own publication after the gate staged the call, so the leaf's
    /// effect entry is the first staging that meets it.
    mod leaf_effect_entry_after_owner_change {
        use super::*;
        use crate::authorization::{
            OperationAuthorizationError, OperationEntryBoundary, OperationObservation,
            OperationObservationError, OperationRefusalKind, OperationRefused, OperationReviewTier,
            PreparedAuthorizationBinding, PreparedOperationAuthorization, WorkAuthorization,
        };
        use std::sync::atomic::{AtomicU64, AtomicUsize};
        use std::time::Duration;

        /// The publication facts the work and its decisions share.
        #[derive(Default)]
        struct OwnerChangeFacts {
            /// The work's own publication sequence, odd while an owner
            /// change is in progress.
            sequence: AtomicU64,
            /// How long the change in progress stays held once a
            /// preparation first meets it (`None`: held for good).
            hold: Mutex<Option<Duration>>,
            /// Preparations refused to rebuild while a change was in
            /// progress.
            refused_in_change: AtomicUsize,
            /// Every recorded entry: the sequence its decision was prepared
            /// at, and the boundary that recorded it.
            entries: Mutex<Vec<(u64, OperationEntryBoundary)>>,
        }

        /// Begin one owner change on the publication of `facts`. Another
        /// thread completes it `hold` after a preparation first meets it in
        /// progress, so a staging that reads the publication after the
        /// change began always meets it; `None` holds it for good.
        fn begin_owner_change(facts: &OwnerChangeFacts, hold: Option<Duration>) {
            *facts.hold.lock().unwrap() = hold;
            facts.sequence.fetch_add(1, Ordering::SeqCst);
        }

        /// A work owner whose decisions carry `tier`. While an owner change
        /// is in progress every preparation refuses to rebuild, and a
        /// decision whose publication moved on is stale.
        struct OwnerChangingWork {
            facts: Arc<OwnerChangeFacts>,
            tier: OperationReviewTier,
        }

        struct OwnerChangingDecision {
            facts: Arc<OwnerChangeFacts>,
            at: u64,
            tier: OperationReviewTier,
        }

        impl WorkAuthorization for OwnerChangingWork {
            fn owner_change_in_progress(
                &self,
            ) -> Option<crate::authorization::OwnerChangeInProgress> {
                let sequence = self.facts.sequence.load(Ordering::SeqCst);
                (sequence % 2 == 1).then(|| {
                    crate::authorization::OwnerChangeInProgress::new(uuid::Uuid::nil(), sequence)
                })
            }

            fn prepare(
                &self,
                _binding: &PreparedAuthorizationBinding,
            ) -> Result<Arc<dyn PreparedOperationAuthorization>, OperationAuthorizationError>
            {
                let at = self.facts.sequence.load(Ordering::SeqCst);
                if at % 2 == 1 {
                    self.facts.refused_in_change.fetch_add(1, Ordering::SeqCst);
                    // The first preparation that meets the change starts its
                    // hold: another thread completes the change that long
                    // after.
                    let hold = self.facts.hold.lock().unwrap().take();
                    if let Some(hold) = hold {
                        let facts = Arc::clone(&self.facts);
                        std::thread::spawn(move || {
                            std::thread::sleep(hold);
                            facts.sequence.fetch_add(1, Ordering::SeqCst);
                        });
                    }
                    return Err(
                        OperationRefused::new(OperationRefusalKind::ReprepareRequired).into(),
                    );
                }
                Ok(Arc::new(OwnerChangingDecision {
                    facts: Arc::clone(&self.facts),
                    at,
                    tier: self.tier,
                }))
            }

            /// The fixture work names no action account and no mandate.
            fn review_operation_context(
                &self,
                _binding: &PreparedAuthorizationBinding,
            ) -> Result<
                crate::authorization::ReviewOperationContextResolution,
                OperationAuthorizationError,
            > {
                Ok(crate::authorization::ReviewOperationContextResolution::NotApplicable)
            }
        }

        impl PreparedOperationAuthorization for OwnerChangingDecision {
            fn review_tier(&self) -> OperationReviewTier {
                self.tier
            }

            fn check_current(
                &self,
                _binding: &PreparedAuthorizationBinding,
            ) -> Result<(), OperationAuthorizationError> {
                if self.facts.sequence.load(Ordering::SeqCst) == self.at {
                    Ok(())
                } else {
                    Err(OperationRefused::new(OperationRefusalKind::ReprepareRequired).into())
                }
            }

            fn observe(
                &self,
                _binding: &PreparedAuthorizationBinding,
                event: OperationObservation,
            ) -> Result<(), OperationObservationError> {
                if let OperationObservation::Entry(boundary) = event {
                    self.facts.entries.lock().unwrap().push((self.at, boundary));
                }
                Ok(())
            }

            fn spend_at_entry(&self) -> Result<(), crate::OperationAuthorizationError> {
                Ok(())
            }
        }

        /// A leaf that makes its single consuming effect entry with the
        /// waiting form, then runs its body. It counts the calls that reached
        /// it and the bodies it ran.
        #[derive(Default)]
        struct WaitingEntryLeaf {
            invoked: AtomicUsize,
            bodies: AtomicUsize,
        }

        #[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
        #[cfg_attr(not(target_arch = "wasm32"), async_trait)]
        impl AgentToolDispatcher for WaitingEntryLeaf {
            fn tools(&self) -> Arc<[Arc<ToolDef>]> {
                Arc::from([tool_def("effect")])
            }

            fn review_entry_support(
                &self,
                _tool_name: &str,
            ) -> crate::approval::review::ReviewEntrySupport {
                crate::approval::review::ReviewEntrySupport::ConsumesAtEntry
            }

            async fn dispatch(
                &self,
                _call: ToolCallView<'_>,
            ) -> Result<crate::ops::ToolDispatchOutcome, ToolError> {
                panic!("a governed dispatch keeps its context")
            }

            async fn dispatch_with_context(
                &self,
                call: ToolCallView<'_>,
                context: &ToolDispatchContext,
            ) -> Result<crate::ops::ToolDispatchOutcome, ToolError> {
                self.invoked.fetch_add(1, Ordering::SeqCst);
                let (_entering, _custody) = context
                    .enter_reviewed_effect_held_after_owner_change(call, None)
                    .await?;
                self.bodies.fetch_add(1, Ordering::SeqCst);
                Ok(crate::ops::ToolDispatchOutcome::from(ToolResult::new(
                    call.id.to_string(),
                    "effect ran".to_string(),
                    false,
                )))
            }
        }

        /// An adapter below the execution policy gate: it begins an owner
        /// change held for `hold` once a preparation meets it (for good when
        /// `None`), then hands the call to its leaf with the context the gate
        /// staged.
        struct BeginsOwnerChange {
            leaf: Arc<WaitingEntryLeaf>,
            facts: Arc<OwnerChangeFacts>,
            hold: Option<Duration>,
        }

        #[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
        #[cfg_attr(not(target_arch = "wasm32"), async_trait)]
        impl AgentToolDispatcher for BeginsOwnerChange {
            fn tools(&self) -> Arc<[Arc<ToolDef>]> {
                self.leaf.tools()
            }

            fn review_entry_support(
                &self,
                tool_name: &str,
            ) -> crate::approval::review::ReviewEntrySupport {
                self.leaf.review_entry_support(tool_name)
            }

            async fn dispatch(
                &self,
                call: ToolCallView<'_>,
            ) -> Result<crate::ops::ToolDispatchOutcome, ToolError> {
                self.leaf.dispatch(call).await
            }

            async fn dispatch_with_context(
                &self,
                call: ToolCallView<'_>,
                context: &ToolDispatchContext,
            ) -> Result<crate::ops::ToolDispatchOutcome, ToolError> {
                begin_owner_change(&self.facts, self.hold);
                self.leaf.dispatch_with_context(call, context).await
            }
        }

        /// A model reviewer that allows every candidate and counts its
        /// reviews.
        #[derive(Default)]
        struct CountingAllow(AtomicUsize);

        #[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
        #[cfg_attr(not(target_arch = "wasm32"), async_trait)]
        impl crate::approval::review::OperationReviewer for CountingAllow {
            async fn review(
                &self,
                _candidate: &crate::approval::review::ReviewCandidate<'_>,
            ) -> Result<
                crate::approval::review::ReviewVerdict,
                crate::approval::review::ReviewerFailure,
            > {
                self.0.fetch_add(1, Ordering::SeqCst);
                Ok(crate::approval::review::ReviewVerdict::Allow)
            }
        }

        /// The owner-change waits traced on the thread that installs this
        /// subscriber (target `meerkat::authz::owner_change_wait`), as their
        /// `site` and `settled` fields.
        #[derive(Clone, Default)]
        struct WaitTraces(Arc<Mutex<Vec<(String, bool)>>>);

        /// One traced wait's `site` and `settled` fields.
        #[derive(Default)]
        struct TracedWait {
            site: String,
            settled: bool,
        }

        impl tracing::field::Visit for TracedWait {
            fn record_str(&mut self, field: &tracing::field::Field, value: &str) {
                if field.name() == "site" {
                    self.site = value.to_owned();
                }
            }

            fn record_bool(&mut self, field: &tracing::field::Field, value: bool) {
                if field.name() == "settled" {
                    self.settled = value;
                }
            }

            fn record_debug(
                &mut self,
                _field: &tracing::field::Field,
                _value: &dyn std::fmt::Debug,
            ) {
            }
        }

        impl tracing::Subscriber for WaitTraces {
            fn enabled(&self, metadata: &tracing::Metadata<'_>) -> bool {
                metadata.target() == "meerkat::authz::owner_change_wait"
            }

            fn new_span(&self, _span: &tracing::span::Attributes<'_>) -> tracing::span::Id {
                tracing::span::Id::from_u64(1)
            }

            fn record(&self, _span: &tracing::span::Id, _values: &tracing::span::Record<'_>) {}

            fn record_follows_from(&self, _span: &tracing::span::Id, _follows: &tracing::span::Id) {
            }

            fn event(&self, event: &tracing::Event<'_>) {
                let mut wait = TracedWait::default();
                event.record(&mut wait);
                self.0.lock().unwrap().push((wait.site, wait.settled));
            }

            fn enter(&self, _span: &tracing::span::Id) {}

            fn exit(&self, _span: &tracing::span::Id) {}
        }

        /// What one fenced call did.
        struct LeafEntryCall {
            result: Result<crate::ops::ToolDispatchOutcome, ToolError>,
            /// Calls that reached the leaf.
            invoked: usize,
            /// Bodies the leaf ran.
            bodies: usize,
            /// Reviews of the call's decisions.
            reviews: usize,
            /// The owner-change waits traced during the call, as their site
            /// and whether they settled.
            waits: Vec<(String, bool)>,
            facts: Arc<OwnerChangeFacts>,
            took: Duration,
        }

        /// One fenced call of the leaf's tool at `tier`, through the
        /// execution policy gate's resolved entry point, whose adapter below
        /// the gate begins one owner change held for `hold`. An R2 call is
        /// reviewed by a model reviewer that allows it.
        async fn leaf_entry_meeting_an_owner_change(
            tier: OperationReviewTier,
            hold: Option<Duration>,
        ) -> LeafEntryCall {
            let traces = WaitTraces::default();
            let capture = tracing::Dispatch::new(traces.clone());
            // A second registered dispatcher makes callsite interest come
            // from every dispatcher, so a callsite another thread reached
            // first under no subscriber still reaches this one.
            let _anchor = tracing::Dispatch::new(WaitTraces::default());
            let _guard = tracing::dispatcher::set_default(&capture);

            let facts = Arc::new(OwnerChangeFacts::default());
            let leaf = Arc::new(WaitingEntryLeaf::default());
            let root: Arc<dyn AgentToolDispatcher> = Arc::new(ExecutionPolicyGatedDispatcher::new(
                Arc::new(BeginsOwnerChange {
                    leaf: Arc::clone(&leaf),
                    facts: Arc::clone(&facts),
                    hold,
                }),
                ToolExecutionPolicy::unrestricted(),
            ));
            let reviewer = Arc::new(CountingAllow::default());
            let mut context = ToolDispatchContext::default().with_work_authorization(Some(
                crate::WorkAuthorizationContext::new(
                    Arc::new(OwnerChangingWork {
                        facts: Arc::clone(&facts),
                        tier,
                    }),
                    crate::OperationExecutionScope::Domain,
                ),
            ));
            if tier == OperationReviewTier::R2 {
                context = context.with_operation_review(Some(Arc::new(
                    crate::approval::review::BoundOperationReview::new(
                        Arc::clone(&reviewer)
                            as Arc<dyn crate::approval::review::OperationReviewer>,
                        crate::approval::ApprovalService::new(),
                        Duration::from_secs(30),
                    ),
                )));
            }
            let args = empty_args();
            let call = ToolCallView {
                id: "call-1",
                name: "effect",
                args: &args,
            };
            let resolution = crate::ToolExecutionResolutionContext::new(
                crate::ToolDeadlineChain::new(vec![crate::ToolDeadlineContributor::finite(
                    crate::ToolDeadlineOwner::CoreToolDispatch,
                    Duration::from_mins(1),
                )])
                .unwrap(),
            );
            let plan =
                crate::resolve_tool_execution_plan_fenced(&root, call, &context, &resolution)
                    .unwrap();
            let started = tokio::time::Instant::now();
            let result =
                crate::dispatch_tool_execution_plan_fenced(&root, call, &context, &plan).await;
            let took = started.elapsed();
            LeafEntryCall {
                result,
                invoked: leaf.invoked.load(Ordering::SeqCst),
                bodies: leaf.bodies.load(Ordering::SeqCst),
                reviews: reviewer.0.load(Ordering::SeqCst),
                waits: std::mem::take(&mut *traces.0.lock().unwrap()),
                facts,
                took,
            }
        }

        /// The model payload `data` of a fenced result's operation refusal:
        /// its closed kind and `tool_invoked`. `None` for any other result.
        fn refusal_data(
            result: &Result<crate::ops::ToolDispatchOutcome, ToolError>,
        ) -> Option<serde_json::Value> {
            let Err(error) = result else {
                return None;
            };
            matches!(
                error.primary_error(),
                ToolError::AuthorizationRefused { .. }
            )
            .then(|| error.to_error_payload()["data"].clone())
        }

        /// R1 work behind the call-level execution policy gate. The adapter
        /// below the gate begins an owner change after the gate staged the
        /// call, and another thread completes it 30 ms after the leaf's
        /// effect entry first meets it. The leaf's waiting effect entry waits
        /// it out within the dispatch attempt's bounds (one settled wait,
        /// traced at site `tool_entry`), stages again and enters once, under
        /// the decision prepared after the change: the body runs exactly
        /// once, and the effect entry is recorded once, for that decision.
        ///
        /// RED with the synchronous `enter_reviewed_effect_held` at the leaf:
        /// the entry meets the change in progress and refuses to rebuild,
        /// certified not dispatched (`reprepare_required`,
        /// `tool_invoked: false`), and no body runs.
        #[tokio::test]
        async fn a_leaf_effect_entry_waits_out_an_owner_change_begun_below_the_gate() {
            let call = leaf_entry_meeting_an_owner_change(
                OperationReviewTier::R1,
                Some(Duration::from_millis(30)),
            )
            .await;
            let refused_in_change = call.facts.refused_in_change.load(Ordering::SeqCst);
            assert!(
                call.result
                    .as_ref()
                    .is_ok_and(|outcome| !outcome.result.is_error),
                "the leaf's effect entry waits out the change, then enters; got {:?} \
                 (refusal data {:?}; preparations refused while the change was in \
                 progress: {refused_in_change})",
                call.result.as_ref().err(),
                refusal_data(&call.result),
            );
            assert_eq!(
                (call.invoked, call.bodies),
                (1, 1),
                "the body ran exactly once"
            );
            assert!(
                call.took >= Duration::from_millis(30),
                "it waited for the change: {:?}",
                call.took
            );
            assert_eq!(
                call.waits,
                [("tool_entry".to_string(), true)],
                "one settled wait, at the leaf's effect entry"
            );
            assert_eq!(
                call.facts.sequence.load(Ordering::SeqCst),
                2,
                "one change, completed"
            );
            assert_eq!(
                refused_in_change, 1,
                "the effect entry met the change in progress once"
            );
            assert_eq!(
                *call.facts.entries.lock().unwrap(),
                [
                    (0, OperationEntryBoundary::ToolDispatch),
                    (0, OperationEntryBoundary::ToolExecutionPolicy),
                    (2, OperationEntryBoundary::ToolEffect),
                ],
                "the effect entry is recorded once, for the decision prepared after the change"
            );
        }

        /// The reviewed (R2) twin of the row above: the leaf's waiting effect
        /// entry waits out the same change, then the retained review's check
        /// point finds the decision prepared after the change no longer the
        /// reviewed one. The entry never reviews again, so by design it
        /// settles as `review_unsatisfied` (`context_changed`): the call was
        /// reviewed once and no body runs.
        #[tokio::test]
        async fn a_reviewed_leaf_effect_entry_settles_a_decision_its_wait_saw_change() {
            let call = leaf_entry_meeting_an_owner_change(
                OperationReviewTier::R2,
                Some(Duration::from_millis(30)),
            )
            .await;
            assert!(
                matches!(
                    &call.result,
                    Err(ToolError::ReviewUnsatisfied {
                        kind: crate::approval::review::ReviewUnsatisfiedKind::ContextChanged,
                        ..
                    })
                ),
                "the leaf's effect entry waits out the change, then settles the changed \
                 decision: {:?}",
                call.result.as_ref().err()
            );
            assert_eq!(
                (call.invoked, call.bodies),
                (1, 0),
                "the leaf was invoked and no body ran"
            );
            assert_eq!(call.reviews, 1, "reviewed once, never again");
            assert!(
                call.took >= Duration::from_millis(30),
                "it waited for the change: {:?}",
                call.took
            );
            assert_eq!(
                call.waits,
                [("tool_entry".to_string(), true)],
                "one settled wait, at the leaf's effect entry"
            );
            assert_eq!(
                call.facts.sequence.load(Ordering::SeqCst),
                2,
                "one change, completed"
            );
        }

        /// The change is held past the owner-change wait bound: the leaf's
        /// waiting effect entry waits until the dispatch attempt's deadline
        /// (one unsettled wait, traced at site `tool_entry`), then answers
        /// the typed refusal to rebuild, certified not dispatched
        /// (`tool_invoked: false`). The leaf was invoked, nothing ran, and no
        /// effect entry was recorded.
        #[tokio::test(start_paused = true)]
        async fn a_leaf_effect_entry_held_past_the_wait_bound_is_refused_not_dispatched() {
            let call = leaf_entry_meeting_an_owner_change(OperationReviewTier::R1, None).await;
            let refusal = match call.result.as_ref().map_err(ToolError::primary_error) {
                Err(ToolError::AuthorizationRefused { refusal }) => *refusal,
                other => panic!("the typed refusal to rebuild: {other:?}"),
            };
            assert_eq!(refusal.kind(), OperationRefusalKind::ReprepareRequired);
            assert_eq!(
                refusal.dispatch(),
                crate::authorization::RefusalDispatch::NotDispatched,
                "met at the effect entry, before any effect"
            );
            assert_eq!(
                refusal_data(&call.result),
                Some(serde_json::json!({"kind": "reprepare_required", "tool_invoked": false}))
            );
            assert_eq!(
                (call.invoked, call.bodies),
                (1, 0),
                "the leaf was invoked and nothing ran"
            );
            let bound = crate::authorization::OWNER_CHANGE_WAIT_BOUND;
            assert!(
                call.took >= bound && call.took < bound + Duration::from_millis(100),
                "it waited until the bound, never past it: {:?}",
                call.took
            );
            assert_eq!(
                call.waits,
                [("tool_entry".to_string(), false)],
                "one unsettled wait, at the leaf's effect entry"
            );
            assert_eq!(
                call.facts.sequence.load(Ordering::SeqCst),
                1,
                "the change is still in progress"
            );
            assert_eq!(
                call.facts.refused_in_change.load(Ordering::SeqCst),
                1,
                "refused once, and never staged again"
            );
            assert_eq!(
                *call.facts.entries.lock().unwrap(),
                [
                    (0, OperationEntryBoundary::ToolDispatch),
                    (0, OperationEntryBoundary::ToolExecutionPolicy),
                ],
                "no effect entry was recorded"
            );
        }
    }

    /// [`ToolDispatchContext::check_tool_authorization_before_effect`],
    /// called from outside the agent module: a check made before the tool
    /// code it guards, which certifies a refusal met while no effect of the
    /// dispatch entered, records no entry and spends nothing.
    mod check_before_effect {
        use super::*;
        use crate::authorization::{
            AuthorizationOperation, OperationAuthorizationError, OperationAuthorizationFacts,
            OperationEntryBoundary, OperationObservation, OperationObservationError,
            OperationRefusalKind, OperationRefused, OperationReviewTier,
            PreparedAuthorizationBinding, PreparedOperationAuthorization, PreparedOperationCheck,
            RefusalDispatch, ToolAuthorizationFacts, ToolAuthorizationTarget, WorkAuthorization,
        };
        use std::sync::atomic::AtomicUsize;
        use std::time::Duration;

        /// Work owners whose decisions carry `tier` and answer `Denied` once
        /// `revoked` is set. They record every entry their decisions observe.
        struct RevocableOwners {
            tier: OperationReviewTier,
            revoked: AtomicBool,
            entries: Mutex<Vec<OperationEntryBoundary>>,
        }

        impl RevocableOwners {
            fn new(tier: OperationReviewTier) -> Arc<Self> {
                Arc::new(Self {
                    tier,
                    revoked: AtomicBool::new(false),
                    entries: Mutex::new(Vec::new()),
                })
            }

            fn answer(&self) -> Result<(), OperationAuthorizationError> {
                if self.revoked.load(Ordering::SeqCst) {
                    Err(OperationRefused::new(OperationRefusalKind::Denied).into())
                } else {
                    Ok(())
                }
            }

            fn entries(&self) -> Vec<OperationEntryBoundary> {
                self.entries.lock().unwrap().clone()
            }
        }

        struct RevocableWork(Arc<RevocableOwners>);

        struct RevocableDecision(Arc<RevocableOwners>);

        impl WorkAuthorization for RevocableWork {
            fn prepare(
                &self,
                _binding: &PreparedAuthorizationBinding,
            ) -> Result<Arc<dyn PreparedOperationAuthorization>, OperationAuthorizationError>
            {
                self.0.answer()?;
                Ok(Arc::new(RevocableDecision(Arc::clone(&self.0))))
            }

            /// The fixture work names no action account and no mandate.
            fn review_operation_context(
                &self,
                _binding: &PreparedAuthorizationBinding,
            ) -> Result<
                crate::authorization::ReviewOperationContextResolution,
                OperationAuthorizationError,
            > {
                Ok(crate::authorization::ReviewOperationContextResolution::NotApplicable)
            }
        }

        impl PreparedOperationAuthorization for RevocableDecision {
            fn review_tier(&self) -> OperationReviewTier {
                self.0.tier
            }

            fn check_current(
                &self,
                _binding: &PreparedAuthorizationBinding,
            ) -> Result<(), OperationAuthorizationError> {
                self.0.answer()
            }

            fn observe(
                &self,
                _binding: &PreparedAuthorizationBinding,
                event: OperationObservation,
            ) -> Result<(), OperationObservationError> {
                if let OperationObservation::Entry(boundary) = event {
                    self.0.entries.lock().unwrap().push(boundary);
                }
                Ok(())
            }

            fn spend_at_entry(&self) -> Result<(), crate::OperationAuthorizationError> {
                Ok(())
            }
        }

        /// One step a leaf takes with the context it was handed.
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        enum Step {
            /// The owners revoke the work's authority.
            Revoke,
            /// `check_tool_authorization_before_effect`.
            Check,
            /// `enter_reviewed_effect_held`, then one body.
            Enter,
        }

        /// One step's answer, with the number of entries the call's
        /// decisions had recorded once it answered.
        type Answer = (Step, Result<(), ToolError>, usize);

        /// A leaf that takes its steps in order and answers with its last
        /// step's answer. It keeps every step's answer and counts the bodies
        /// it ran.
        struct SteppingLeaf {
            owners: Arc<RevocableOwners>,
            steps: Vec<Step>,
            bodies: AtomicUsize,
            answers: Mutex<Vec<Answer>>,
        }

        #[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
        #[cfg_attr(not(target_arch = "wasm32"), async_trait)]
        impl AgentToolDispatcher for SteppingLeaf {
            fn tools(&self) -> Arc<[Arc<ToolDef>]> {
                Arc::from([tool_def("effect")])
            }

            fn review_entry_support(
                &self,
                _tool_name: &str,
            ) -> crate::approval::review::ReviewEntrySupport {
                crate::approval::review::ReviewEntrySupport::ConsumesAtEntry
            }

            async fn dispatch(
                &self,
                _call: ToolCallView<'_>,
            ) -> Result<crate::ops::ToolDispatchOutcome, ToolError> {
                panic!("a governed dispatch keeps its context")
            }

            async fn dispatch_with_context(
                &self,
                call: ToolCallView<'_>,
                context: &ToolDispatchContext,
            ) -> Result<crate::ops::ToolDispatchOutcome, ToolError> {
                let mut last = Ok(());
                for step in &self.steps {
                    let answer = match step {
                        Step::Revoke => {
                            self.owners.revoked.store(true, Ordering::SeqCst);
                            Ok(())
                        }
                        Step::Check => context
                            .check_tool_authorization_before_effect(call, None)
                            .map(drop),
                        Step::Enter => {
                            context
                                .enter_reviewed_effect_held(call, None)
                                .map(|_entered| {
                                    self.bodies.fetch_add(1, Ordering::SeqCst);
                                })
                        }
                    };
                    let entries = self.owners.entries.lock().unwrap().len();
                    self.answers
                        .lock()
                        .unwrap()
                        .push((*step, answer.clone(), entries));
                    last = answer;
                }
                last.map(|()| {
                    crate::ops::ToolDispatchOutcome::from(ToolResult::new(
                        call.id.to_string(),
                        "effect ran".to_string(),
                        false,
                    ))
                })
            }
        }

        /// A model reviewer that allows every candidate and counts its
        /// reviews.
        #[derive(Default)]
        struct CountingAllow(AtomicUsize);

        #[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
        #[cfg_attr(not(target_arch = "wasm32"), async_trait)]
        impl crate::approval::review::OperationReviewer for CountingAllow {
            async fn review(
                &self,
                _candidate: &crate::approval::review::ReviewCandidate<'_>,
            ) -> Result<
                crate::approval::review::ReviewVerdict,
                crate::approval::review::ReviewerFailure,
            > {
                self.0.fetch_add(1, Ordering::SeqCst);
                Ok(crate::approval::review::ReviewVerdict::Allow)
            }
        }

        /// What one fenced call of a [`SteppingLeaf`] did.
        struct SteppedCall {
            result: Result<crate::ops::ToolDispatchOutcome, ToolError>,
            answers: Vec<Answer>,
            bodies: usize,
            reviews: usize,
            entries: Vec<OperationEntryBoundary>,
        }

        /// One fenced call of a leaf taking `steps`, at `tier`. An R2 call
        /// is reviewed by a model reviewer that allows it.
        async fn stepped_call(tier: OperationReviewTier, steps: &[Step]) -> SteppedCall {
            let owners = RevocableOwners::new(tier);
            let leaf = Arc::new(SteppingLeaf {
                owners: Arc::clone(&owners),
                steps: steps.to_vec(),
                bodies: AtomicUsize::new(0),
                answers: Mutex::new(Vec::new()),
            });
            let root: Arc<dyn AgentToolDispatcher> =
                Arc::clone(&leaf) as Arc<dyn AgentToolDispatcher>;
            let reviewer = Arc::new(CountingAllow::default());
            let mut context = ToolDispatchContext::default().with_work_authorization(Some(
                crate::WorkAuthorizationContext::new(
                    Arc::new(RevocableWork(Arc::clone(&owners))),
                    crate::OperationExecutionScope::Domain,
                ),
            ));
            if tier == OperationReviewTier::R2 {
                context = context.with_operation_review(Some(Arc::new(
                    crate::approval::review::BoundOperationReview::new(
                        Arc::clone(&reviewer)
                            as Arc<dyn crate::approval::review::OperationReviewer>,
                        crate::approval::ApprovalService::new(),
                        Duration::from_secs(30),
                    ),
                )));
            }
            let args = empty_args();
            let call = ToolCallView {
                id: "call-1",
                name: "effect",
                args: &args,
            };
            let resolution = crate::ToolExecutionResolutionContext::new(
                crate::ToolDeadlineChain::new(vec![crate::ToolDeadlineContributor::finite(
                    crate::ToolDeadlineOwner::CoreToolDispatch,
                    Duration::from_mins(1),
                )])
                .unwrap(),
            );
            let plan =
                crate::resolve_tool_execution_plan_fenced(&root, call, &context, &resolution)
                    .unwrap();
            let result =
                crate::dispatch_tool_execution_plan_fenced(&root, call, &context, &plan).await;
            SteppedCall {
                result,
                answers: std::mem::take(&mut *leaf.answers.lock().unwrap()),
                bodies: leaf.bodies.load(Ordering::SeqCst),
                reviews: reviewer.0.load(Ordering::SeqCst),
                entries: owners.entries(),
            }
        }

        /// The operation refusal `error` carries, beside the model payload
        /// `data` it renders (its closed kind and `tool_invoked`).
        fn refusal_and_data(error: &ToolError) -> Option<(OperationRefused, serde_json::Value)> {
            let ToolError::AuthorizationRefused { refusal } = error.primary_error() else {
                return None;
            };
            Some((*refusal, error.to_error_payload()["data"].clone()))
        }

        /// A refusal the check meets while no effect of the dispatch entered
        /// is certified not dispatched: the model reads
        /// `tool_invoked: false`, the leaf's body never ran and the check
        /// recorded no entry.
        ///
        /// RED without the certification (the check answering
        /// `check_tool_authorization`'s refusal unchanged): `tool_invoked`
        /// reads `"unknown"`.
        #[tokio::test]
        async fn a_refusal_before_any_effect_is_certified_not_dispatched() {
            let call = stepped_call(OperationReviewTier::R1, &[Step::Revoke, Step::Check]).await;
            let Some((Step::Check, Err(error), entries)) = call.answers.last() else {
                panic!("the check refused: {:?}", call.answers);
            };
            let (refusal, data) = refusal_and_data(error).expect("an operation refusal");
            assert_eq!(refusal.kind(), OperationRefusalKind::Denied);
            assert_eq!(
                data,
                serde_json::json!({"kind": "denied", "tool_invoked": false}),
                "a refusal met before any effect is certified not dispatched"
            );
            assert_eq!(refusal.dispatch(), RefusalDispatch::NotDispatched);
            assert_eq!(
                call.result.as_ref().err(),
                Some(error),
                "the leaf answered with the check's refusal"
            );
            assert_eq!(call.bodies, 0, "no body ran");
            assert_eq!(
                (*entries, call.entries.as_slice()),
                (1, [OperationEntryBoundary::ToolDispatch].as_slice()),
                "the check recorded no entry"
            );
        }

        /// Once an effect of the dispatch entered (the leaf's own effect
        /// entry passed and its body ran), the same refusal makes no claim:
        /// the model reads `tool_invoked: "unknown"`.
        #[tokio::test]
        async fn after_an_effect_entered_the_refusal_makes_no_claim() {
            let call = stepped_call(
                OperationReviewTier::R1,
                &[Step::Enter, Step::Revoke, Step::Check],
            )
            .await;
            assert_eq!(
                call.answers.first(),
                Some(&(Step::Enter, Ok(()), 2)),
                "the effect entered first"
            );
            let Some((Step::Check, Err(error), _)) = call.answers.last() else {
                panic!("the check refused: {:?}", call.answers);
            };
            let (refusal, data) = refusal_and_data(error).expect("an operation refusal");
            assert_eq!(refusal.kind(), OperationRefusalKind::Denied);
            assert_eq!(
                (refusal.dispatch(), data),
                (
                    RefusalDispatch::Unknown,
                    serde_json::json!({"kind": "denied", "tool_invoked": "unknown"})
                ),
                "after an effect the refusal makes no claim"
            );
            assert_eq!(call.bodies, 1, "the body ran before the check");
        }

        /// Outside a fenced dispatch (a context without the dispatch's review
        /// entry) the check answers exactly as `check_tool_authorization`:
        /// current, malformed, ungoverned, and refused with no claim.
        #[test]
        fn outside_a_fenced_dispatch_the_answer_is_unchanged() {
            let owners = RevocableOwners::new(OperationReviewTier::R1);
            let work = crate::WorkAuthorizationContext::new(
                Arc::new(RevocableWork(Arc::clone(&owners))),
                crate::OperationExecutionScope::Domain,
            );
            let plan = crate::ToolExecutionContract::default()
                .resolve_default(
                    crate::ToolDeadlineChain::new(vec![crate::ToolDeadlineContributor::finite(
                        crate::ToolDeadlineOwner::CoreToolDispatch,
                        Duration::from_secs(1),
                    )])
                    .unwrap(),
                )
                .unwrap();
            let binding = PreparedAuthorizationBinding::new(OperationAuthorizationFacts {
                operation_id: crate::OperationId::new(),
                execution_scope: crate::OperationExecutionScope::Domain,
                run_id: None,
                context_revision: None,
                operation: AuthorizationOperation::Tool(ToolAuthorizationFacts {
                    call_id: Arc::from("call-1"),
                    name: "effect".into(),
                    arguments: Arc::from(empty_args()),
                    target: ToolAuthorizationTarget::Dispatcher(Arc::new(plan)),
                }),
            });
            let prepared = PreparedOperationCheck::prepare(work.clone(), binding).unwrap();
            let (call, _) = prepared.tool_dispatch_parts().unwrap();
            let governed = ToolDispatchContext::default()
                .with_work_authorization(Some(work.clone()))
                .with_prepared_authorization(prepared.clone());
            let malformed = ToolDispatchContext::default().with_work_authorization(Some(work));
            let ungoverned = ToolDispatchContext::default();
            let answers = |context: &ToolDispatchContext| {
                (
                    context
                        .check_tool_authorization_before_effect(call, None)
                        .map(|current| current.is_some()),
                    context
                        .check_tool_authorization(call, None)
                        .map(|current| current.is_some()),
                )
            };

            for (row, context) in [
                ("current", &governed),
                ("malformed", &malformed),
                ("ungoverned", &ungoverned),
            ] {
                let (before_effect, plain) = answers(context);
                assert_eq!(before_effect, plain, "{row}");
            }
            owners.revoked.store(true, Ordering::SeqCst);
            let (before_effect, plain) = answers(&governed);
            assert_eq!(before_effect, plain, "refused");
            let Err(error) = before_effect else {
                panic!("the check refused");
            };
            let (refusal, data) = refusal_and_data(&error).expect("an operation refusal");
            assert_eq!(
                (refusal.dispatch(), data),
                (
                    RefusalDispatch::Unknown,
                    serde_json::json!({"kind": "denied", "tool_invoked": "unknown"})
                ),
                "outside a fenced dispatch the refusal makes no claim"
            );
        }

        /// The check spends nothing: at R2, after two checks the leaf's own
        /// effect entry still spends the admitted review, once (a second
        /// entry finds it spent), and the call was reviewed once. Neither
        /// check recorded an entry.
        #[tokio::test]
        async fn the_check_leaves_the_review_to_the_effect_entry() {
            let call = stepped_call(
                OperationReviewTier::R2,
                &[Step::Check, Step::Check, Step::Enter, Step::Enter],
            )
            .await;
            assert_eq!(
                call.answers[..3],
                [
                    (Step::Check, Ok(()), 1),
                    (Step::Check, Ok(()), 1),
                    (Step::Enter, Ok(()), 2),
                ],
                "two checks recorded no entry, then the entry spent the review"
            );
            assert!(
                matches!(
                    &call.answers[3],
                    (
                        Step::Enter,
                        Err(ToolError::ReviewUnsatisfied {
                            kind: crate::approval::review::ReviewUnsatisfiedKind::AlreadyConsumed,
                            ..
                        }),
                        _
                    )
                ),
                "spent once, by the entry: {:?}",
                call.answers[3]
            );
            assert_eq!(call.bodies, 1, "one body ran");
            assert_eq!(call.reviews, 1, "reviewed once");
        }
    }
}
