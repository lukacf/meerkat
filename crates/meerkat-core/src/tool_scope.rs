//! Tool visibility scope and external filter staging.

use crate::session::{
    AuthorizedSessionToolVisibilityState, DeferredToolLoadAuthority, SessionToolVisibilityState,
    ToolVisibilityWitness, WitnessedToolFilter,
};
use crate::types::{ToolDef, ToolName, ToolNameSet};
use std::collections::BTreeSet;
use std::collections::HashSet;
use std::fmt;
use std::sync::atomic::AtomicBool;
#[cfg(test)]
use std::sync::atomic::Ordering;
use std::sync::{Arc, RwLock};

/// Visibility filter for tools.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum ToolFilter {
    /// All tools are visible.
    #[default]
    All,
    /// Only listed tools are visible.
    Allow(ToolNameSet),
    /// Listed tools are hidden.
    Deny(ToolNameSet),
}

impl ToolFilter {
    fn names(&self) -> Option<&ToolNameSet> {
        match self {
            Self::All => None,
            Self::Allow(names) | Self::Deny(names) => Some(names),
        }
    }

    /// The filter admitting exactly the tools both `self` and `other` admit.
    /// Never wider than either side; an empty allow-set stays deny-all.
    #[must_use]
    pub fn narrowed_by(&self, other: &ToolFilter) -> ToolFilter {
        match (self, other) {
            (Self::All, filter) | (filter, Self::All) => filter.clone(),
            (Self::Allow(left), Self::Allow(right)) => Self::Allow(
                left.iter()
                    .filter(|name| right.contains(name.as_str()))
                    .cloned()
                    .collect(),
            ),
            (Self::Allow(allow), Self::Deny(deny)) | (Self::Deny(deny), Self::Allow(allow)) => {
                Self::Allow(
                    allow
                        .iter()
                        .filter(|name| !deny.contains(name.as_str()))
                        .cloned()
                        .collect(),
                )
            }
            (Self::Deny(left), Self::Deny(right)) => {
                let mut union = left.clone();
                union.extend(right.iter().cloned());
                Self::Deny(union)
            }
        }
    }
}

/// Session metadata key storing the persisted external tool filter.
pub const EXTERNAL_TOOL_FILTER_METADATA_KEY: &str = "tool_scope_external_filter";

/// Session metadata key storing the inherited tool filter from a parent agent.
///
/// When a child session is created from a parent mob, the parent's visible tool
/// set is captured as a base filter. On session rebuild, this key is recovered
/// and applied as the `ToolScope` base filter.
pub const INHERITED_TOOL_FILTER_METADATA_KEY: &str = "tool_scope_inherited_filter";

/// Monotonic revision for staged external visibility updates.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[repr(transparent)]
pub struct ToolScopeRevision(pub u64);

/// Diagnostic snapshot of the current live tool-scope state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolScopeSnapshot {
    pub known_base_names: Vec<ToolName>,
    pub visible_names: Vec<ToolName>,
    pub capability_base_filter: ToolFilter,
    pub base_filter: ToolFilter,
    /// Names the session's execution policy makes unreachable, hidden from
    /// the visible scope (see `SessionToolVisibilityState::policy_base_filter`).
    pub policy_base_filter: ToolFilter,
    pub active_external_filter: ToolFilter,
    pub active_turn_allow: Option<Vec<ToolName>>,
    pub active_turn_deny: Vec<ToolName>,
    pub active_revision: ToolScopeRevision,
    pub staged_external_filter: ToolFilter,
    pub staged_revision: ToolScopeRevision,
}

/// Global phase of the live external tool-surface machine.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExternalToolSurfaceGlobalPhase {
    Operating,
    Shutdown,
}

/// Base lifecycle state for one external tool surface.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExternalToolSurfaceBaseState {
    Absent,
    Active,
    Removing,
    Removed,
}

/// Pending async operation for one external tool surface.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExternalToolSurfacePendingOp {
    None,
    Add,
    Reload,
}

/// Staged-but-not-yet-applied operation for one external tool surface.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExternalToolSurfaceStagedOp {
    None,
    Add,
    Remove,
    Reload,
}

/// Last emitted lifecycle delta operation for one external tool surface.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExternalToolSurfaceDeltaOperation {
    None,
    Add,
    Remove,
    Reload,
}

/// Last emitted lifecycle delta phase for one external tool surface.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExternalToolSurfaceDeltaPhase {
    None,
    Pending,
    Applied,
    Draining,
    Failed,
    Forced,
}

/// Closed cause set for external tool surface failures and call rejections.
///
/// These codes are the stable external projection for MCP/router callers. Keep
/// `as_str` and serde in snake_case because older consumers already observe
/// these string codes at the surface boundary.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExternalToolSurfaceFailureCause {
    PendingFailed,
    SurfaceDraining,
    SurfaceUnavailable,
}

impl ExternalToolSurfaceFailureCause {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::PendingFailed => "pending_failed",
            Self::SurfaceDraining => "surface_draining",
            Self::SurfaceUnavailable => "surface_unavailable",
        }
    }
}

impl fmt::Display for ExternalToolSurfaceFailureCause {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Diagnostic snapshot of one external tool surface entry.
///
/// This is an observational surface over the canonical external-tool authority.
/// It does not create a second semantic owner.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExternalToolSurfaceEntrySnapshot {
    pub surface_id: String,
    pub visible: bool,
    pub base_state: ExternalToolSurfaceBaseState,
    pub has_removal_timing: bool,
    pub pending_op: ExternalToolSurfacePendingOp,
    pub staged_op: ExternalToolSurfaceStagedOp,
    pub staged_intent_sequence: u64,
    pub pending_task_sequence: u64,
    pub pending_lineage_sequence: u64,
    pub inflight_call_count: u64,
    pub last_delta_operation: ExternalToolSurfaceDeltaOperation,
    pub last_delta_phase: ExternalToolSurfaceDeltaPhase,
}

/// Diagnostic snapshot of the live external tool-surface machine state.
///
/// This keeps external tool mutation lineage and publication alignment visible
/// for MeerkatMachine mapping work without changing who owns the underlying
/// lifecycle truth.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExternalToolSurfaceSnapshot {
    pub phase: ExternalToolSurfaceGlobalPhase,
    pub snapshot_epoch: u64,
    pub snapshot_aligned_epoch: u64,
    pub entries: Vec<ExternalToolSurfaceEntrySnapshot>,
}

#[derive(Debug, Clone, thiserror::Error, PartialEq, Eq)]
pub enum ToolScopeStageError {
    #[error("Unknown tool(s) in filter: {names:?}")]
    UnknownTools { names: Vec<ToolName> },
    #[error("Missing tool visibility witness(es) for deferred tool(s): {names:?}")]
    MissingWitnesses { names: Vec<ToolName> },
    #[error("Missing tool visibility witness(es) for filter tool(s): {names:?}")]
    MissingFilterWitnesses { names: Vec<ToolName> },
    #[error("Invalid tool visibility witness(es) for deferred tool(s): {names:?}")]
    InvalidWitnesses { names: Vec<ToolName> },
    #[error("Invalid tool visibility witness(es) for filter tool(s): {names:?}")]
    InvalidFilterWitnesses { names: Vec<ToolName> },
    #[error("Tool scope state lock poisoned")]
    LockPoisoned,
    #[error("Tool visibility owner error: {message}")]
    Owner { message: String },
    #[error("failed to persist durable tool visibility projection: {message}")]
    DurableProjectionPersist { message: String },
}

#[derive(Debug, Clone, thiserror::Error, PartialEq, Eq)]
pub enum ToolScopeApplyError {
    #[error("Tool scope state lock poisoned")]
    LockPoisoned,
    #[error("Injected boundary failure for testing")]
    InjectedFailure,
    #[error("Tool visibility owner error: {message}")]
    Owner { message: String },
}

/// Mechanical bridge for durable tool-visibility state.
///
/// Generated visibility authority is carried separately by
/// [`GeneratedToolVisibilityOwner`]. Raw trait objects are not sufficient to
/// install semantic visibility authority on a [`ToolScope`].
pub trait ToolVisibilityOwner: Send + Sync {
    fn visibility_state(&self) -> Result<SessionToolVisibilityState, ToolScopeApplyError>;

    fn replace_visibility_state(
        &self,
        visibility_state: SessionToolVisibilityState,
    ) -> Result<(), ToolScopeApplyError>;

    fn stage_persistent_filter(
        &self,
        filter: ToolFilter,
        witnesses: std::collections::BTreeMap<ToolName, ToolVisibilityWitness>,
    ) -> Result<ToolScopeRevision, ToolScopeStageError>;

    fn stage_requested_deferred_names(
        &self,
        names: BTreeSet<ToolName>,
    ) -> Result<ToolScopeRevision, ToolScopeStageError>;

    fn request_deferred_tools(
        &self,
        authorities: Vec<DeferredToolLoadAuthority>,
    ) -> Result<ToolScopeRevision, ToolScopeStageError>;

    fn replace_deferred_tool_authority_catalog(
        &self,
        _catalog: std::collections::BTreeMap<ToolName, ToolVisibilityWitness>,
    ) -> Result<(), ToolScopeApplyError> {
        Ok(())
    }

    fn replace_filter_tool_authority_catalog(
        &self,
        _catalog: std::collections::BTreeMap<ToolName, ToolVisibilityWitness>,
    ) -> Result<(), ToolScopeApplyError> {
        Ok(())
    }

    /// The deferred tool names this owner backs, each with the witness it
    /// holds for the name: what the last replacement of its deferred tool
    /// authority catalog left. A request for a deferred tool that this
    /// catalog does not back from the same source is one the owner refuses.
    ///
    /// The default keeps no such catalog and answers `None`: it accepts
    /// every replacement, so a caller has nothing to hold a request against.
    fn deferred_tool_authority_catalog(
        &self,
    ) -> Result<
        Option<std::collections::BTreeMap<ToolName, ToolVisibilityWitness>>,
        ToolScopeApplyError,
    > {
        Ok(None)
    }

    fn set_turn_overlay(
        &self,
        _allow: Option<BTreeSet<ToolName>>,
        _deny: BTreeSet<ToolName>,
    ) -> Result<ToolScopeTurnOverlay, ToolScopeStageError> {
        Err(ToolScopeStageError::Owner {
            message: "generated MeerkatMachine turn tool overlay authority is required".to_string(),
        })
    }

    fn clear_turn_overlay(&self) -> Result<ToolScopeTurnOverlay, ToolScopeStageError> {
        Err(ToolScopeStageError::Owner {
            message: "generated MeerkatMachine turn tool overlay authority is required".to_string(),
        })
    }

    /// Replace this build's grant gate: the names it marked grant-gated, the
    /// MCP servers it gated, the unconfigured-servers mode, the servers it
    /// configures ungated and the role entries it ignored as not mounted.
    /// Every open name closes, so a new build starts closed.
    ///
    /// The default has no gate authority: it accepts a gate that records
    /// nothing and refuses any other, so a gated build fails closed on such
    /// an owner.
    fn replace_tool_grant_gate(
        &self,
        gate: crate::tool_grant::InstalledToolGrantGate,
    ) -> Result<(), ToolScopeApplyError> {
        if gate.is_empty() {
            Ok(())
        } else {
            Err(ToolScopeApplyError::Owner {
                message: "generated MeerkatMachine tool grant gate authority is required"
                    .to_string(),
            })
        }
    }

    /// Gate the names the MCP server `server` provides now: a model-request
    /// boundary extends the gate this way for a server the gate gates. The
    /// gated names only grow, and no name opens; an extension for a server
    /// the gate does not gate is refused.
    ///
    /// The default has no gate authority and refuses.
    fn extend_tool_grant_gate(
        &self,
        server: &str,
        gated: BTreeSet<ToolName>,
    ) -> Result<(), ToolScopeApplyError> {
        let _ = (server, gated);
        Err(ToolScopeApplyError::Owner {
            message: "generated MeerkatMachine tool grant gate authority is required".to_string(),
        })
    }

    /// Apply the gated names a live grant opens at this boundary. A set that
    /// names an ungated name is refused, and the gate stays as it was.
    ///
    /// The default opens nothing: it accepts an empty set and refuses any
    /// other, so the gate stays closed.
    fn apply_tool_grant_open_set(
        &self,
        open: BTreeSet<ToolName>,
    ) -> Result<(), ToolScopeApplyError> {
        if open.is_empty() {
            Ok(())
        } else {
            Err(ToolScopeApplyError::Owner {
                message: "generated MeerkatMachine tool grant gate authority is required"
                    .to_string(),
            })
        }
    }

    fn requires_filter_witnesses(&self) -> bool {
        false
    }

    fn boundary_applied(&self) -> Result<SessionToolVisibilityState, ToolScopeApplyError>;
}

/// Generated-authority handoff for durable tool-visibility state.
///
/// This is the only owner shape accepted by `ToolScope`/`AgentBuilder` for
/// semantic visibility changes and durable persistence. Production instances
/// are minted by the MeerkatMachine runtime authority; tests may wrap fixtures
/// that deliberately exercise generated-authority failure paths.
#[derive(Clone)]
pub struct GeneratedToolVisibilityOwner {
    owner: Arc<dyn ToolVisibilityOwner>,
}

impl GeneratedToolVisibilityOwner {
    #[doc(hidden)]
    #[cfg_attr(not(meerkat_internal_generated_authority_bridge), allow(dead_code))]
    pub(crate) fn from_generated_authority(owner: Arc<dyn ToolVisibilityOwner>) -> Self {
        Self { owner }
    }

    pub(crate) fn owner(&self) -> Arc<dyn ToolVisibilityOwner> {
        Arc::clone(&self.owner)
    }

    pub fn visibility_state(&self) -> Result<SessionToolVisibilityState, ToolScopeApplyError> {
        self.owner.visibility_state()
    }

    pub fn replace_visibility_state(
        &self,
        visibility_state: SessionToolVisibilityState,
    ) -> Result<(), ToolScopeApplyError> {
        self.owner.replace_visibility_state(visibility_state)
    }

    pub fn stage_persistent_filter(
        &self,
        filter: ToolFilter,
        witnesses: std::collections::BTreeMap<ToolName, ToolVisibilityWitness>,
    ) -> Result<ToolScopeRevision, ToolScopeStageError> {
        self.owner.stage_persistent_filter(filter, witnesses)
    }

    pub fn stage_requested_deferred_names(
        &self,
        names: BTreeSet<ToolName>,
    ) -> Result<ToolScopeRevision, ToolScopeStageError> {
        self.owner.stage_requested_deferred_names(names)
    }

    pub fn request_deferred_tools(
        &self,
        authorities: Vec<DeferredToolLoadAuthority>,
    ) -> Result<ToolScopeRevision, ToolScopeStageError> {
        self.owner.request_deferred_tools(authorities)
    }

    pub fn replace_deferred_tool_authority_catalog(
        &self,
        catalog: std::collections::BTreeMap<ToolName, ToolVisibilityWitness>,
    ) -> Result<(), ToolScopeApplyError> {
        self.owner.replace_deferred_tool_authority_catalog(catalog)
    }

    pub fn replace_filter_tool_authority_catalog(
        &self,
        catalog: std::collections::BTreeMap<ToolName, ToolVisibilityWitness>,
    ) -> Result<(), ToolScopeApplyError> {
        self.owner.replace_filter_tool_authority_catalog(catalog)
    }

    pub fn set_turn_overlay(
        &self,
        allow: Option<BTreeSet<ToolName>>,
        deny: BTreeSet<ToolName>,
    ) -> Result<ToolScopeTurnOverlay, ToolScopeStageError> {
        self.owner.set_turn_overlay(allow, deny)
    }

    pub fn clear_turn_overlay(&self) -> Result<ToolScopeTurnOverlay, ToolScopeStageError> {
        self.owner.clear_turn_overlay()
    }

    pub fn replace_tool_grant_gate(
        &self,
        gate: crate::tool_grant::InstalledToolGrantGate,
    ) -> Result<(), ToolScopeApplyError> {
        self.owner.replace_tool_grant_gate(gate)
    }

    pub fn extend_tool_grant_gate(
        &self,
        server: &str,
        gated: BTreeSet<ToolName>,
    ) -> Result<(), ToolScopeApplyError> {
        self.owner.extend_tool_grant_gate(server, gated)
    }

    pub fn apply_tool_grant_open_set(
        &self,
        open: BTreeSet<ToolName>,
    ) -> Result<(), ToolScopeApplyError> {
        self.owner.apply_tool_grant_open_set(open)
    }

    pub fn requires_filter_witnesses(&self) -> bool {
        self.owner.requires_filter_witnesses()
    }

    pub fn boundary_applied(&self) -> Result<SessionToolVisibilityState, ToolScopeApplyError> {
        self.owner.boundary_applied()
    }
}

#[cfg(test)]
pub(crate) fn generated_test_tool_visibility_owner_from(
    owner: Arc<dyn ToolVisibilityOwner>,
) -> GeneratedToolVisibilityOwner {
    GeneratedToolVisibilityOwner::from_generated_authority(owner)
}

impl std::fmt::Debug for GeneratedToolVisibilityOwner {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GeneratedToolVisibilityOwner")
            .field("owner", &"<dyn ToolVisibilityOwner>")
            .finish()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ToolVisibilityAuthorityKind {
    GeneratedMachine,
    LocalReadOnlyProjection,
}

fn generated_visibility_authority_required_message(context: &str) -> String {
    format!("generated MeerkatMachine tool visibility authority is required for {context}")
}

/// Read-only local projection used when no runtime-backed MeerkatMachine owner is supplied.
///
/// This owner exists so standalone callers can inspect the default visibility
/// projection, but it is deliberately not a behavior authority: semantic
/// visibility changes must be routed through a generated machine owner.
#[derive(Debug, Clone, Default)]
pub struct LocalToolVisibilityOwner {
    state: Arc<RwLock<SessionToolVisibilityState>>,
}

impl LocalToolVisibilityOwner {
    pub fn new() -> Self {
        Self {
            state: Arc::new(RwLock::new(SessionToolVisibilityState::default())),
        }
    }

    /// A local owner whose fixed projection is `state`: for tests that need
    /// a gate the owner reports without a generated machine.
    #[cfg(test)]
    pub(crate) fn with_state(state: SessionToolVisibilityState) -> Self {
        Self {
            state: Arc::new(RwLock::new(state)),
        }
    }
}

fn local_visibility_owner_read_only_message() -> String {
    "local tool visibility owner is read-only; generated MeerkatMachine visibility authority is required for semantic visibility changes"
        .to_string()
}

impl ToolVisibilityOwner for LocalToolVisibilityOwner {
    fn visibility_state(&self) -> Result<SessionToolVisibilityState, ToolScopeApplyError> {
        self.state
            .read()
            .map(|state| state.clone())
            .map_err(|_| ToolScopeApplyError::LockPoisoned)
    }

    fn replace_visibility_state(
        &self,
        visibility_state: SessionToolVisibilityState,
    ) -> Result<(), ToolScopeApplyError> {
        let state = self
            .state
            .read()
            .map_err(|_| ToolScopeApplyError::LockPoisoned)?;
        if *state == visibility_state {
            Ok(())
        } else {
            Err(ToolScopeApplyError::Owner {
                message: local_visibility_owner_read_only_message(),
            })
        }
    }

    fn stage_persistent_filter(
        &self,
        _filter: ToolFilter,
        _witnesses: std::collections::BTreeMap<ToolName, ToolVisibilityWitness>,
    ) -> Result<ToolScopeRevision, ToolScopeStageError> {
        Err(ToolScopeStageError::Owner {
            message: local_visibility_owner_read_only_message(),
        })
    }

    fn stage_requested_deferred_names(
        &self,
        names: BTreeSet<ToolName>,
    ) -> Result<ToolScopeRevision, ToolScopeStageError> {
        if names.is_empty() {
            let state = self
                .state
                .read()
                .map_err(|_| ToolScopeStageError::LockPoisoned)?;
            Ok(ToolScopeRevision(state.staged_revision))
        } else {
            Err(ToolScopeStageError::Owner {
                message: local_visibility_owner_read_only_message(),
            })
        }
    }

    fn request_deferred_tools(
        &self,
        _authorities: Vec<DeferredToolLoadAuthority>,
    ) -> Result<ToolScopeRevision, ToolScopeStageError> {
        Err(ToolScopeStageError::Owner {
            message: local_visibility_owner_read_only_message(),
        })
    }

    fn boundary_applied(&self) -> Result<SessionToolVisibilityState, ToolScopeApplyError> {
        let state = self
            .state
            .read()
            .map_err(|_| ToolScopeApplyError::LockPoisoned)?;
        if state.active_filter != state.staged_filter
            || state.active_requested_deferred_names != state.staged_requested_deferred_names
            || state.active_revision != state.staged_revision
        {
            return Err(ToolScopeApplyError::Owner {
                message: local_visibility_owner_read_only_message(),
            });
        }
        Ok(state.clone())
    }
}

fn default_tool_visibility_owner() -> Arc<dyn ToolVisibilityOwner> {
    Arc::new(LocalToolVisibilityOwner::new())
}

#[cfg(test)]
#[allow(clippy::expect_used)]
mod generated_visibility_test_owner {
    use std::collections::BTreeMap;

    use super::*;
    #[cfg(feature = "workspace-tests")]
    use meerkat_machine_kernels::generated::meerkat;
    #[cfg(feature = "workspace-tests")]
    use meerkat_machine_kernels::test_oracle::{
        GeneratedMachineKernel, KernelInput, KernelSignal, KernelState, KernelValue,
        TransitionRefusal,
    };
    #[cfg(feature = "workspace-tests")]
    use meerkat_machine_schema::identity::{
        EnumTypeId, EnumVariantId, FieldId, InputVariantId, NamedTypeId, SignalVariantId,
    };

    #[cfg(feature = "workspace-tests")]
    fn field_id(slug: &str) -> FieldId {
        FieldId::parse(slug).expect("generated MeerkatMachine field id")
    }

    #[cfg(feature = "workspace-tests")]
    fn input_id(slug: &str) -> InputVariantId {
        InputVariantId::parse(slug).expect("generated MeerkatMachine input id")
    }

    #[cfg(feature = "workspace-tests")]
    fn signal_id(slug: &str) -> SignalVariantId {
        SignalVariantId::parse(slug).expect("generated MeerkatMachine signal id")
    }

    #[cfg(feature = "workspace-tests")]
    fn named_type_id(slug: &str) -> NamedTypeId {
        NamedTypeId::parse(slug).expect("generated MeerkatMachine named type id")
    }

    #[cfg(feature = "workspace-tests")]
    fn enum_type_id(slug: &str) -> EnumTypeId {
        EnumTypeId::parse(slug).expect("generated MeerkatMachine enum type id")
    }

    #[cfg(feature = "workspace-tests")]
    fn enum_variant_id(slug: &str) -> EnumVariantId {
        EnumVariantId::parse(slug).expect("generated MeerkatMachine enum variant id")
    }

    #[cfg(feature = "workspace-tests")]
    fn named_string(type_name: &str, value: String) -> KernelValue {
        KernelValue::Named {
            type_name: named_type_id(type_name),
            value: Box::new(KernelValue::String(value)),
        }
    }

    #[cfg(feature = "workspace-tests")]
    fn enum_value(enum_name: &str, variant: &str) -> KernelValue {
        KernelValue::NamedVariant {
            enum_name: enum_type_id(enum_name),
            variant: enum_variant_id(variant),
        }
    }

    #[cfg(feature = "workspace-tests")]
    fn input(
        variant: &str,
        fields: impl IntoIterator<Item = (&'static str, KernelValue)>,
    ) -> KernelInput {
        KernelInput {
            variant: input_id(variant),
            fields: fields
                .into_iter()
                .map(|(name, value)| (field_id(name), value))
                .collect(),
        }
    }

    #[cfg(feature = "workspace-tests")]
    fn named_payload<'a>(value: &'a KernelValue, expected_type: &str) -> Option<&'a KernelValue> {
        match value {
            KernelValue::Named { type_name, value } if type_name.as_str() == expected_type => {
                Some(value.as_ref())
            }
            _ => None,
        }
    }

    #[cfg(feature = "workspace-tests")]
    fn state_field<'a>(state: &'a KernelState, name: &str) -> Option<&'a KernelValue> {
        state.fields.get(&field_id(name))
    }

    fn owner_projection_error(reason: impl Into<String>) -> ToolScopeApplyError {
        ToolScopeApplyError::Owner {
            message: format!(
                "generated MeerkatMachine visibility authority projection failed: {}",
                reason.into()
            ),
        }
    }

    fn map_projection_for_stage(err: ToolScopeApplyError) -> ToolScopeStageError {
        ToolScopeStageError::Owner {
            message: err.to_string(),
        }
    }

    #[cfg(feature = "workspace-tests")]
    fn required_state_field<'a>(
        state: &'a KernelState,
        name: &str,
    ) -> Result<&'a KernelValue, ToolScopeApplyError> {
        state_field(state, name)
            .ok_or_else(|| owner_projection_error(format!("missing required state field `{name}`")))
    }

    #[cfg(feature = "workspace-tests")]
    fn state_u64(state: &KernelState, name: &str) -> Result<u64, ToolScopeApplyError> {
        match required_state_field(state, name)? {
            KernelValue::U64(value) => Ok(*value),
            _ => Err(owner_projection_error(format!(
                "field `{name}` was not u64"
            ))),
        }
    }

    #[cfg(feature = "workspace-tests")]
    fn state_bool(state: &KernelState, name: &str) -> Result<bool, ToolScopeApplyError> {
        match required_state_field(state, name)? {
            KernelValue::Bool(value) => Ok(*value),
            _ => Err(owner_projection_error(format!(
                "field `{name}` was not bool"
            ))),
        }
    }

    #[cfg(feature = "workspace-tests")]
    fn state_string_set(
        state: &KernelState,
        name: &str,
    ) -> Result<BTreeSet<ToolName>, ToolScopeApplyError> {
        match required_state_field(state, name)? {
            KernelValue::Set(values) => values
                .iter()
                .map(|value| match value {
                    KernelValue::String(value) => Ok(ToolName::from(value.clone())),
                    _ => Err(owner_projection_error(format!(
                        "field `{name}` contained a non-string set member"
                    ))),
                })
                .collect(),
            _ => Err(owner_projection_error(format!(
                "field `{name}` was not a string set"
            ))),
        }
    }

    #[cfg(feature = "workspace-tests")]
    fn kernel_string_set(values: &BTreeSet<ToolName>) -> KernelValue {
        KernelValue::Set(
            values
                .iter()
                .map(|name| KernelValue::String(name.as_str().to_owned()))
                .collect(),
        )
    }

    #[cfg(feature = "workspace-tests")]
    fn tool_filter_value(filter: &ToolFilter) -> KernelValue {
        match filter {
            ToolFilter::All => enum_value("ToolFilter", "All"),
            ToolFilter::Allow(names) | ToolFilter::Deny(names) => {
                let tag = match filter {
                    ToolFilter::Allow(_) => "Allow",
                    ToolFilter::Deny(_) => "Deny",
                    ToolFilter::All => unreachable!(),
                };
                KernelValue::Named {
                    type_name: named_type_id("ToolFilter"),
                    value: Box::new(KernelValue::Map(BTreeMap::from([
                        (
                            KernelValue::String("tag".to_string()),
                            KernelValue::String(tag.to_string()),
                        ),
                        (
                            KernelValue::String("names".to_string()),
                            KernelValue::Set(
                                names
                                    .iter()
                                    .map(|name| KernelValue::String(name.as_str().to_string()))
                                    .collect(),
                            ),
                        ),
                    ]))),
                }
            }
        }
    }

    #[cfg(feature = "workspace-tests")]
    fn tool_filter_from_value(value: &KernelValue) -> Result<ToolFilter, ToolScopeApplyError> {
        let Some(payload) = named_payload(value, "ToolFilter") else {
            return match value {
                KernelValue::NamedVariant { enum_name, variant }
                    if enum_name.as_str() == "ToolFilter" && variant.as_str() == "All" =>
                {
                    Ok(ToolFilter::All)
                }
                _ => Err(owner_projection_error(
                    "tool filter was not generated ToolFilter authority value",
                )),
            };
        };
        match payload {
            KernelValue::String(tag) if tag == "All" => Ok(ToolFilter::All),
            KernelValue::Map(fields) => {
                let tag = fields
                    .get(&KernelValue::String("tag".to_string()))
                    .and_then(|value| match value {
                        KernelValue::String(value) => Some(value.as_str()),
                        _ => None,
                    })
                    .ok_or_else(|| {
                        owner_projection_error("ToolFilter map missing string `tag` field")
                    })?;
                let names_value = fields
                    .get(&KernelValue::String("names".to_string()))
                    .ok_or_else(|| {
                        owner_projection_error("ToolFilter map missing `names` field")
                    })?;
                let KernelValue::Set(values) = names_value else {
                    return Err(owner_projection_error("ToolFilter `names` was not a set"));
                };
                let names = values
                    .iter()
                    .map(|value| match value {
                        KernelValue::String(value) => Ok(value.clone()),
                        _ => Err(owner_projection_error(
                            "ToolFilter `names` contained non-string member",
                        )),
                    })
                    .collect::<Result<ToolNameSet, _>>()?;
                match tag {
                    "Allow" => Ok(ToolFilter::Allow(names)),
                    "Deny" => Ok(ToolFilter::Deny(names)),
                    "All" if names.is_empty() => Ok(ToolFilter::All),
                    _ => Err(owner_projection_error(format!(
                        "unknown generated ToolFilter tag `{tag}`"
                    ))),
                }
            }
            _ => Err(owner_projection_error(
                "ToolFilter payload was neither tag string nor field map",
            )),
        }
    }

    fn tool_source_kind_variant(kind: crate::types::ToolSourceKind) -> &'static str {
        match kind {
            crate::types::ToolSourceKind::Builtin => "Builtin",
            crate::types::ToolSourceKind::Shell => "Shell",
            crate::types::ToolSourceKind::Comms => "Comms",
            crate::types::ToolSourceKind::Memory => "Memory",
            crate::types::ToolSourceKind::Schedule => "Schedule",
            crate::types::ToolSourceKind::WorkGraph => "WorkGraph",
            crate::types::ToolSourceKind::Mob => "Mob",
            crate::types::ToolSourceKind::Callback => "Callback",
            crate::types::ToolSourceKind::Mcp => "Mcp",
            crate::types::ToolSourceKind::RustBundle => "RustBundle",
        }
    }

    fn tool_source_kind_from_variant(variant: &str) -> Option<crate::types::ToolSourceKind> {
        Some(match variant {
            "Builtin" => crate::types::ToolSourceKind::Builtin,
            "Shell" => crate::types::ToolSourceKind::Shell,
            "Comms" => crate::types::ToolSourceKind::Comms,
            "Memory" => crate::types::ToolSourceKind::Memory,
            "Schedule" => crate::types::ToolSourceKind::Schedule,
            "WorkGraph" => crate::types::ToolSourceKind::WorkGraph,
            "Mob" => crate::types::ToolSourceKind::Mob,
            "Callback" => crate::types::ToolSourceKind::Callback,
            "Mcp" => crate::types::ToolSourceKind::Mcp,
            "RustBundle" => crate::types::ToolSourceKind::RustBundle,
            _ => return None,
        })
    }

    #[cfg(feature = "workspace-tests")]
    fn tool_provenance_value(provenance: &crate::types::ToolProvenance) -> KernelValue {
        KernelValue::Map(BTreeMap::from([
            (
                KernelValue::String("kind".to_string()),
                enum_value(
                    "ToolSourceKind",
                    tool_source_kind_variant(provenance.kind.clone()),
                ),
            ),
            (
                KernelValue::String("source_id".to_string()),
                KernelValue::String(provenance.source_id.to_string()),
            ),
        ]))
    }

    #[cfg(feature = "workspace-tests")]
    fn tool_provenance_from_value(
        value: &KernelValue,
    ) -> Result<crate::types::ToolProvenance, ToolScopeApplyError> {
        let payload = named_payload(value, "ToolProvenance").unwrap_or(value);
        let KernelValue::Map(fields) = payload else {
            return Err(owner_projection_error(
                "ToolProvenance payload was not generated map",
            ));
        };
        let kind = fields
            .get(&KernelValue::String("kind".to_string()))
            .and_then(|value| match value {
                KernelValue::NamedVariant { variant, .. } => {
                    tool_source_kind_from_variant(variant.as_str())
                }
                KernelValue::Named { value, .. } => match value.as_ref() {
                    KernelValue::String(value) => tool_source_kind_from_variant(value),
                    _ => None,
                },
                KernelValue::String(value) => tool_source_kind_from_variant(value),
                _ => None,
            })
            .ok_or_else(|| owner_projection_error("ToolProvenance missing valid `kind`"))?;
        let source_id = fields
            .get(&KernelValue::String("source_id".to_string()))
            .and_then(|value| match value {
                KernelValue::String(value) => Some(value.clone()),
                KernelValue::Named { .. } => match named_payload(value, "ToolSourceId") {
                    Some(KernelValue::String(value)) => Some(value.clone()),
                    _ => None,
                },
                _ => None,
            })
            .ok_or_else(|| owner_projection_error("ToolProvenance missing valid `source_id`"))?;
        Ok(crate::types::ToolProvenance {
            kind,
            source_id: source_id.into(),
            artifact: None,
        })
    }

    #[cfg(feature = "workspace-tests")]
    fn witness_value(witness: &ToolVisibilityWitness) -> KernelValue {
        let mut fields = BTreeMap::new();
        if let Some(provenance) = witness.last_seen_provenance.as_ref() {
            fields.insert(
                KernelValue::String("last_seen_provenance".to_string()),
                tool_provenance_value(provenance),
            );
        }
        KernelValue::Named {
            type_name: named_type_id("ToolVisibilityWitness"),
            value: Box::new(KernelValue::Map(fields)),
        }
    }

    #[cfg(feature = "workspace-tests")]
    fn witness_from_value(
        value: &KernelValue,
    ) -> Result<ToolVisibilityWitness, ToolScopeApplyError> {
        let payload = named_payload(value, "ToolVisibilityWitness").unwrap_or(value);
        let KernelValue::Map(fields) = payload else {
            return Err(owner_projection_error(
                "ToolVisibilityWitness payload was not generated map",
            ));
        };
        let last_seen_provenance =
            match fields.get(&KernelValue::String("last_seen_provenance".to_string())) {
                Some(value) => Some(tool_provenance_from_value(value)?),
                None => None,
            };
        Ok(ToolVisibilityWitness {
            last_seen_provenance,
        })
    }

    #[cfg(feature = "workspace-tests")]
    fn witness_map_value(witnesses: &BTreeMap<ToolName, ToolVisibilityWitness>) -> KernelValue {
        KernelValue::Map(
            witnesses
                .iter()
                .map(|(name, witness)| {
                    (
                        KernelValue::String(name.as_str().to_owned()),
                        witness_value(witness),
                    )
                })
                .collect(),
        )
    }

    #[cfg(feature = "workspace-tests")]
    fn witness_map_from_value(
        value: &KernelValue,
    ) -> Result<BTreeMap<ToolName, ToolVisibilityWitness>, ToolScopeApplyError> {
        match value {
            KernelValue::Map(entries) => entries
                .iter()
                .map(|(key, value)| match key {
                    KernelValue::String(name) => witness_from_value(value)
                        .map(|witness| (ToolName::from(name.clone()), witness)),
                    _ => Err(owner_projection_error(
                        "witness map contained non-string key",
                    )),
                })
                .collect(),
            _ => Err(owner_projection_error(
                "witness map was not a generated map",
            )),
        }
    }

    #[cfg(feature = "workspace-tests")]
    fn state_witness_map(
        state: &KernelState,
        name: &str,
    ) -> Result<BTreeMap<ToolName, ToolVisibilityWitness>, ToolScopeApplyError> {
        witness_map_from_value(required_state_field(state, name)?)
    }

    fn authority_witnesses_for_names(
        names: &BTreeSet<ToolName>,
        witnesses: &BTreeMap<ToolName, ToolVisibilityWitness>,
    ) -> Result<BTreeMap<ToolName, ToolVisibilityWitness>, ToolScopeApplyError> {
        names
            .iter()
            .map(|name| {
                witnesses
                    .get(name)
                    .cloned()
                    .map(|witness| (name.clone(), witness))
                    .ok_or_else(|| {
                        owner_projection_error(format!(
                            "missing visibility witness for deferred tool `{name}`"
                        ))
                    })
            })
            .collect()
    }

    #[cfg(feature = "workspace-tests")]
    fn map_apply_refusal(err: TransitionRefusal, context: &str) -> ToolScopeApplyError {
        ToolScopeApplyError::Owner {
            message: format!(
                "generated MeerkatMachine visibility authority rejected {context}: {err}"
            ),
        }
    }

    #[cfg(feature = "workspace-tests")]
    fn map_stage_refusal(err: TransitionRefusal, context: &str) -> ToolScopeStageError {
        ToolScopeStageError::Owner {
            message: format!(
                "generated MeerkatMachine visibility authority rejected {context}: {err}"
            ),
        }
    }

    /// Test-only visibility owner backed by the generated MeerkatMachine kernel.
    #[cfg(feature = "workspace-tests")]
    #[derive(Debug)]
    pub(crate) struct GeneratedTestToolVisibilityOwner {
        kernel: GeneratedMachineKernel,
        state: RwLock<KernelState>,
    }

    #[cfg(feature = "workspace-tests")]
    impl GeneratedTestToolVisibilityOwner {
        pub(crate) fn new() -> Self {
            let kernel = GeneratedMachineKernel::new(meerkat::schema());
            let mut state = kernel
                .initial_state()
                .expect("generated MeerkatMachine initial state");
            state = kernel
                .transition_signal(
                    &state,
                    &KernelSignal {
                        variant: signal_id("Initialize"),
                        fields: BTreeMap::new(),
                    },
                )
                .expect("generated MeerkatMachine initialize")
                .next_state;
            state = kernel
                .transition(
                    &state,
                    &input(
                        "RegisterSession",
                        [
                            (
                                "session_id",
                                named_string("SessionId", "tool-scope-test-session".to_string()),
                            ),
                            // The kernel refuses an input missing any DECLARED
                            // field, so the registration-owned runtime epoch is
                            // present even where this fixture registers
                            // epochlessly (no runtime binding is involved in
                            // tool visibility).
                            ("runtime_epoch_id", KernelValue::None),
                            (
                                "initial_run_start_holds",
                                KernelValue::Set(std::collections::BTreeSet::new()),
                            ),
                        ],
                    ),
                )
                .expect("generated MeerkatMachine register session")
                .next_state;
            Self {
                kernel,
                state: RwLock::new(state),
            }
        }

        fn apply_for_apply(
            &self,
            input: KernelInput,
            context: &str,
        ) -> Result<SessionToolVisibilityState, ToolScopeApplyError> {
            let mut state = self
                .state
                .write()
                .map_err(|_| ToolScopeApplyError::LockPoisoned)?;
            let outcome = self
                .kernel
                .transition(&state, &input)
                .map_err(|err| map_apply_refusal(err, context))?;
            *state = outcome.next_state;
            visibility_state_from_kernel(&state)
        }

        fn apply_for_stage(
            &self,
            input: KernelInput,
            context: &str,
        ) -> Result<ToolScopeRevision, ToolScopeStageError> {
            let mut state = self
                .state
                .write()
                .map_err(|_| ToolScopeStageError::LockPoisoned)?;
            let outcome = self
                .kernel
                .transition(&state, &input)
                .map_err(|err| map_stage_refusal(err, context))?;
            *state = outcome.next_state;
            state_u64(&state, "staged_visibility_revision")
                .map(ToolScopeRevision)
                .map_err(map_projection_for_stage)
        }
    }

    #[cfg(feature = "workspace-tests")]
    fn visibility_state_from_kernel(
        state: &KernelState,
    ) -> Result<SessionToolVisibilityState, ToolScopeApplyError> {
        Ok(SessionToolVisibilityState {
            capability_base_filter: tool_filter_from_value(required_state_field(
                state,
                "current_session_capability_base_filter",
            )?)?,
            inherited_base_filter: tool_filter_from_value(required_state_field(
                state,
                "inherited_base_filter",
            )?)?,
            policy_base_filter: tool_filter_from_value(required_state_field(
                state,
                "policy_base_filter",
            )?)?,
            active_filter: tool_filter_from_value(required_state_field(state, "active_filter")?)?,
            staged_filter: tool_filter_from_value(required_state_field(state, "staged_filter")?)?,
            active_requested_deferred_names: state_string_set(state, "active_deferred_names")?,
            staged_requested_deferred_names: state_string_set(state, "staged_deferred_names")?,
            active_revision: state_u64(state, "active_visibility_revision")?,
            staged_revision: state_u64(state, "staged_visibility_revision")?,
            requested_witnesses: state_witness_map(state, "requested_visibility_witnesses")?,
            filter_witnesses: state_witness_map(state, "filter_visibility_witnesses")?,
            tool_grant_gated_names: state_string_set(state, "tool_grant_gated_names")?,
            tool_grant_open_names: state_string_set(state, "tool_grant_open_names")?,
            tool_grant_gated_servers: server_names(state_string_set(
                state,
                "tool_grant_gated_servers",
            )?),
            tool_grant_gates_unconfigured_servers: state_bool(
                state,
                "tool_grant_gates_unconfigured_servers",
            )?,
            tool_grant_ungated_servers: server_names(state_string_set(
                state,
                "tool_grant_ungated_servers",
            )?),
            tool_grant_not_mounted_names: state_string_set(state, "tool_grant_not_mounted_names")?,
        })
    }

    /// Server names read through the string-set reader.
    #[cfg(feature = "workspace-tests")]
    fn server_names(names: BTreeSet<ToolName>) -> BTreeSet<String> {
        names
            .into_iter()
            .map(|name| name.as_str().to_owned())
            .collect()
    }

    #[cfg(feature = "workspace-tests")]
    fn kernel_server_set(servers: &BTreeSet<String>) -> KernelValue {
        KernelValue::Set(
            servers
                .iter()
                .map(|server| KernelValue::String(server.clone()))
                .collect(),
        )
    }

    #[cfg(feature = "workspace-tests")]
    impl ToolVisibilityOwner for GeneratedTestToolVisibilityOwner {
        fn visibility_state(&self) -> Result<SessionToolVisibilityState, ToolScopeApplyError> {
            self.state
                .read()
                .map_err(|_| ToolScopeApplyError::LockPoisoned)
                .and_then(|state| visibility_state_from_kernel(&state))
        }

        fn replace_visibility_state(
            &self,
            visibility_state: SessionToolVisibilityState,
        ) -> Result<(), ToolScopeApplyError> {
            let active_deferred_authorities = authority_witnesses_for_names(
                &visibility_state.active_requested_deferred_names,
                &visibility_state.requested_witnesses,
            )?;
            let staged_deferred_authorities = authority_witnesses_for_names(
                &visibility_state.staged_requested_deferred_names,
                &visibility_state.requested_witnesses,
            )?;
            self.apply_for_apply(
                input(
                    "ReplaceVisibilityState",
                    [
                        (
                            "capability_base_filter",
                            tool_filter_value(&visibility_state.capability_base_filter),
                        ),
                        (
                            "inherited_base_filter",
                            tool_filter_value(&visibility_state.inherited_base_filter),
                        ),
                        (
                            "policy_base_filter",
                            tool_filter_value(&visibility_state.policy_base_filter),
                        ),
                        (
                            "active_filter",
                            tool_filter_value(&visibility_state.active_filter),
                        ),
                        (
                            "staged_filter",
                            tool_filter_value(&visibility_state.staged_filter),
                        ),
                        (
                            "active_revision",
                            KernelValue::U64(visibility_state.active_revision),
                        ),
                        (
                            "staged_revision",
                            KernelValue::U64(visibility_state.staged_revision),
                        ),
                        (
                            "active_deferred_names",
                            kernel_string_set(&visibility_state.active_requested_deferred_names),
                        ),
                        (
                            "staged_deferred_names",
                            kernel_string_set(&visibility_state.staged_requested_deferred_names),
                        ),
                        (
                            "requested_witnesses",
                            witness_map_value(&visibility_state.requested_witnesses),
                        ),
                        (
                            "filter_witnesses",
                            witness_map_value(&visibility_state.filter_witnesses),
                        ),
                        (
                            "active_deferred_authorities",
                            witness_map_value(&active_deferred_authorities),
                        ),
                        (
                            "staged_deferred_authorities",
                            witness_map_value(&staged_deferred_authorities),
                        ),
                    ],
                ),
                "ReplaceVisibilityState",
            )?;
            Ok(())
        }

        fn stage_persistent_filter(
            &self,
            filter: ToolFilter,
            witnesses: BTreeMap<ToolName, ToolVisibilityWitness>,
        ) -> Result<ToolScopeRevision, ToolScopeStageError> {
            let mut filter_witnesses = self
                .visibility_state()
                .map_err(|err| ToolScopeStageError::Owner {
                    message: err.to_string(),
                })?
                .filter_witnesses;
            filter_witnesses.extend(witnesses);
            self.apply_for_stage(
                input(
                    "StageVisibilityFilter",
                    [
                        ("filter", tool_filter_value(&filter)),
                        ("witnesses", witness_map_value(&filter_witnesses)),
                    ],
                ),
                "StageVisibilityFilter",
            )
        }

        fn stage_requested_deferred_names(
            &self,
            names: BTreeSet<ToolName>,
        ) -> Result<ToolScopeRevision, ToolScopeStageError> {
            if !names.is_empty() {
                return Err(ToolScopeStageError::MissingWitnesses {
                    names: names.into_iter().collect(),
                });
            }
            self.apply_for_stage(
                input("StageDeferredNames", [("names", kernel_string_set(&names))]),
                "StageDeferredNames",
            )
        }

        fn request_deferred_tools(
            &self,
            authorities: Vec<DeferredToolLoadAuthority>,
        ) -> Result<ToolScopeRevision, ToolScopeStageError> {
            let authorities = deferred_load_authority_map(&authorities)?;
            if authorities.is_empty() {
                return Err(ToolScopeStageError::Owner {
                    message: "deferred tool request requires at least one authority".to_string(),
                });
            }
            let state = self
                .state
                .read()
                .map_err(|_| ToolScopeStageError::LockPoisoned)?;
            let mut target_authorities = state_witness_map(&state, "staged_deferred_authorities")
                .map_err(map_projection_for_stage)?;
            drop(state);
            target_authorities.extend(authorities);
            self.apply_for_stage(
                input(
                    "RequestDeferredTools",
                    [("authorities", witness_map_value(&target_authorities))],
                ),
                "RequestDeferredTools",
            )
        }

        fn replace_deferred_tool_authority_catalog(
            &self,
            catalog: BTreeMap<ToolName, ToolVisibilityWitness>,
        ) -> Result<(), ToolScopeApplyError> {
            self.apply_for_apply(
                input(
                    "ReplaceDeferredToolAuthorityCatalog",
                    [("catalog", witness_map_value(&catalog))],
                ),
                "ReplaceDeferredToolAuthorityCatalog",
            )?;
            Ok(())
        }

        fn replace_filter_tool_authority_catalog(
            &self,
            catalog: BTreeMap<ToolName, ToolVisibilityWitness>,
        ) -> Result<(), ToolScopeApplyError> {
            self.apply_for_apply(
                input(
                    "ReplaceFilterToolAuthorityCatalog",
                    [("catalog", witness_map_value(&catalog))],
                ),
                "ReplaceFilterToolAuthorityCatalog",
            )?;
            Ok(())
        }

        fn deferred_tool_authority_catalog(
            &self,
        ) -> Result<Option<BTreeMap<ToolName, ToolVisibilityWitness>>, ToolScopeApplyError>
        {
            self.state
                .read()
                .map_err(|_| ToolScopeApplyError::LockPoisoned)
                .and_then(|state| {
                    state_witness_map(&state, "deferred_visibility_authority_catalog")
                })
                .map(Some)
        }

        fn set_turn_overlay(
            &self,
            allow: Option<BTreeSet<ToolName>>,
            deny: BTreeSet<ToolName>,
        ) -> Result<ToolScopeTurnOverlay, ToolScopeStageError> {
            let allow_active = allow.is_some();
            let allow_names = allow.unwrap_or_default();
            self.apply_for_stage(
                input(
                    "SetTurnToolOverlay",
                    [
                        ("allow_active", KernelValue::Bool(allow_active)),
                        ("allow_names", kernel_string_set(&allow_names)),
                        ("deny_names", kernel_string_set(&deny)),
                    ],
                ),
                "SetTurnToolOverlay",
            )?;
            let state = self
                .state
                .read()
                .map_err(|_| ToolScopeStageError::LockPoisoned)?;
            let allow = if state_bool(&state, "turn_tool_overlay_allow_active")
                .map_err(map_projection_for_stage)?
            {
                Some(
                    state_string_set(&state, "turn_tool_overlay_allow_names")
                        .map_err(map_projection_for_stage)?,
                )
            } else {
                None
            };
            let deny = state_string_set(&state, "turn_tool_overlay_deny_names")
                .map_err(map_projection_for_stage)?;
            Ok(ToolScopeTurnOverlay::from_string_sets(allow, deny))
        }

        fn clear_turn_overlay(&self) -> Result<ToolScopeTurnOverlay, ToolScopeStageError> {
            self.apply_for_stage(input("ClearTurnToolOverlay", []), "ClearTurnToolOverlay")?;
            Ok(ToolScopeTurnOverlay::cleared())
        }

        fn replace_tool_grant_gate(
            &self,
            gate: crate::tool_grant::InstalledToolGrantGate,
        ) -> Result<(), ToolScopeApplyError> {
            self.apply_for_apply(
                input(
                    "ReplaceToolGrantGate",
                    [
                        ("gated", kernel_string_set(&gate.gated)),
                        ("gated_servers", kernel_server_set(&gate.gated_servers)),
                        (
                            "gates_unconfigured_servers",
                            KernelValue::Bool(gate.gates_unconfigured_servers),
                        ),
                        ("ungated_servers", kernel_server_set(&gate.ungated_servers)),
                        (
                            "not_mounted_names",
                            kernel_string_set(&gate.not_mounted_names),
                        ),
                    ],
                ),
                "ReplaceToolGrantGate",
            )?;
            Ok(())
        }

        fn extend_tool_grant_gate(
            &self,
            server: &str,
            gated: BTreeSet<ToolName>,
        ) -> Result<(), ToolScopeApplyError> {
            self.apply_for_apply(
                input(
                    "ExtendToolGrantGate",
                    [
                        ("server", KernelValue::String(server.to_owned())),
                        ("gated", kernel_string_set(&gated)),
                    ],
                ),
                "ExtendToolGrantGate",
            )?;
            Ok(())
        }

        fn apply_tool_grant_open_set(
            &self,
            open: BTreeSet<ToolName>,
        ) -> Result<(), ToolScopeApplyError> {
            self.apply_for_apply(
                input(
                    "ApplyToolGrantOpenSet",
                    [("open", kernel_string_set(&open))],
                ),
                "ApplyToolGrantOpenSet",
            )?;
            Ok(())
        }

        fn requires_filter_witnesses(&self) -> bool {
            true
        }

        fn boundary_applied(&self) -> Result<SessionToolVisibilityState, ToolScopeApplyError> {
            let (staged_filter, staged_revision, staged_authorities) = {
                let state = self
                    .state
                    .read()
                    .map_err(|_| ToolScopeApplyError::LockPoisoned)?;
                (
                    tool_filter_from_value(required_state_field(&state, "staged_filter")?)?,
                    state_u64(&state, "staged_visibility_revision")?,
                    state_witness_map(&state, "staged_deferred_authorities")?,
                )
            };
            self.apply_for_apply(
                input(
                    "CommitVisibilityFilter",
                    [
                        ("filter", tool_filter_value(&staged_filter)),
                        ("revision", KernelValue::U64(staged_revision)),
                    ],
                ),
                "CommitVisibilityFilter",
            )?;
            self.apply_for_apply(
                input(
                    "CommitDeferredNames",
                    [("authorities", witness_map_value(&staged_authorities))],
                ),
                "CommitDeferredNames",
            )
        }
    }
}

#[cfg(feature = "workspace-tests")]
#[cfg(test)]
pub(crate) use generated_visibility_test_owner::GeneratedTestToolVisibilityOwner;

#[derive(Debug, Clone)]
struct ToolScopeState {
    base_tools: Arc<[Arc<ToolDef>]>,
    known_base_names: ToolNameSet,
    control_tool_names: ToolNameSet,
    deferred_tool_names: ToolNameSet,
    active_turn_allow: Option<ToolNameSet>,
    active_turn_deny: ToolNameSet,
    // Observational intersection only: generated authority owns the accepted
    // turn allow/deny set, the immutable catalog owns exact definition
    // identity, and the dispatcher owns execution authority. This projection
    // cannot add a definition or authorize dispatch.
    active_turn_deferred_names: ToolNameSet,
}

/// Projection payload accepted by the generated turn-overlay authority.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolScopeTurnOverlay {
    pub allow: Option<ToolNameSet>,
    pub deny: ToolNameSet,
}

impl ToolScopeTurnOverlay {
    pub fn from_string_sets(allow: Option<BTreeSet<ToolName>>, deny: BTreeSet<ToolName>) -> Self {
        Self {
            allow: allow.map(|names| names.into_iter().collect()),
            deny: deny.into_iter().collect(),
        }
    }

    pub fn cleared() -> Self {
        Self {
            allow: None,
            deny: ToolNameSet::new(),
        }
    }
}

/// Tools that are never offered, and so never callable, more widely than
/// another tool. Where a rule that works by name leaves the second out (a
/// deny or an allow list, a session filter, a turn's block list, a grant gate
/// that is closed for it), the first is out with it, whatever the rule says
/// of the first's own name. `monitor_start` runs a script as `shell` runs a
/// command, so a rule that closes `shell` must not leave it open.
const NEVER_WIDER_THAN: &[(&str, &str)] = &[("monitor_start", "shell")];

/// The tool that bounds `name`: `name` is never offered or callable where a
/// rule by name leaves that tool out.
#[must_use]
pub fn tool_never_wider_than(name: &str) -> Option<&'static str> {
    NEVER_WIDER_THAN
        .iter()
        .find(|(tool, _)| *tool == name)
        .map(|(_, bound)| *bound)
}

#[cfg(test)]
thread_local! {
    /// How many times this thread composed a scope's staged session filters:
    /// what a row reads to tell how often a boundary composes them.
    static STAGED_SESSION_FILTER_COMPOSITIONS: std::cell::Cell<usize> =
        const { std::cell::Cell::new(0) };
}

/// Test-only: the staged session filter compositions this thread has made.
#[cfg(test)]
pub(crate) fn staged_session_filter_compositions() -> usize {
    STAGED_SESSION_FILTER_COMPOSITIONS.with(std::cell::Cell::get)
}

/// Composed filter representation using most-restrictive semantics.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ComposedToolFilter {
    allow: Option<ToolNameSet>,
    deny: ToolNameSet,
}

impl ComposedToolFilter {
    /// Whether the composed filters let the model see and call `name`: its
    /// own name is admitted, and so is the tool it is never wider than
    /// ([`tool_never_wider_than`]). Every layer that works by name is
    /// composed here, so this one rule holds for all of them.
    pub fn allows(&self, name: &str) -> bool {
        self.admits_name(name)
            && tool_never_wider_than(name).is_none_or(|bound| self.admits_name(bound))
    }

    /// Whether the composed filters admit `name` taken alone.
    fn admits_name(&self, name: &str) -> bool {
        let allowed = self.allow.as_ref().is_none_or(|set| set.contains(name));
        allowed && !self.deny.contains(name)
    }
}

/// Runtime tool scope used to determine provider-visible tools.
#[derive(Clone)]
pub struct ToolScope {
    state: Arc<RwLock<ToolScopeState>>,
    visibility_owner: Arc<dyn ToolVisibilityOwner>,
    visibility_authority: ToolVisibilityAuthorityKind,
    fail_next_boundary_apply: Arc<AtomicBool>,
}

#[derive(Debug, Clone)]
pub struct ToolScopeBoundaryResult {
    pub previous_base_names: HashSet<ToolName>,
    pub current_base_names: HashSet<ToolName>,
    pub previous_visible_names: Vec<ToolName>,
    pub visible_names: Vec<ToolName>,
    pub previous_active_revision: ToolScopeRevision,
    pub applied_revision: ToolScopeRevision,
    pub tools: Arc<[Arc<ToolDef>]>,
}

impl ToolScopeBoundaryResult {
    pub fn base_changed(&self) -> bool {
        self.previous_base_names != self.current_base_names
    }

    pub fn visible_changed(&self) -> bool {
        self.previous_visible_names != self.visible_names
    }

    pub fn changed(&self) -> bool {
        self.base_changed() || self.visible_changed()
    }
}

/// A read-only preview of how the next model-call boundary shows each base
/// tool to the model, taken from one read of the visibility state.
#[derive(Debug)]
pub(crate) struct CatalogVisibilityPreview {
    pub(crate) visibility:
        std::collections::BTreeMap<ToolName, crate::tool_catalog::ToolCatalogVisibility>,
    /// Whether a staged visibility change waits for the next boundary.
    pub(crate) staged_changes_pending: bool,
}

impl ToolScope {
    /// Build a scope with no base restriction.
    pub fn new(base_tools: Arc<[Arc<ToolDef>]>) -> Self {
        Self::new_with_projection_names(base_tools, HashSet::new(), HashSet::new())
    }

    /// Build a scope with an explicit set of control-plane tool names.
    pub fn new_with_control_tool_names(
        base_tools: Arc<[Arc<ToolDef>]>,
        control_tool_names: HashSet<ToolName>,
    ) -> Self {
        Self::new_with_projection_names(base_tools, control_tool_names, HashSet::new())
    }

    /// Build a scope with explicit control-plane and deferred-session names.
    pub fn new_with_projection_names(
        base_tools: Arc<[Arc<ToolDef>]>,
        control_tool_names: HashSet<ToolName>,
        deferred_tool_names: HashSet<ToolName>,
    ) -> Self {
        Self::build_with_visibility_owner(
            base_tools,
            control_tool_names,
            deferred_tool_names.into_iter().collect(),
            default_tool_visibility_owner(),
            ToolVisibilityAuthorityKind::LocalReadOnlyProjection,
        )
    }

    /// Build a scope with an explicit generated durable visibility owner.
    ///
    /// The owner may be one an earlier build of the same session left in
    /// place, and its state may name tools this build does not mount, mounts
    /// from another source or no longer defers: a deferred tool the session
    /// loaded, a filter or an inherited ceiling. Both authority catalogs are
    /// therefore extended from the owner's current state before they replace
    /// the owner's, as the boundary refresh extends its own.
    ///
    /// The deferred catalog takes the state first: a name the state holds a
    /// load of keeps the source it was witnessed with, so this replacement
    /// is not refused for it and does not bind it to another source's tool.
    /// The filter catalog takes this build's tools, then the witnesses the
    /// state retains for names the build does not mount, then the inherited
    /// ceiling pinned to its witnesses. Projection still compares each
    /// mounted tool's source with its witness. What is accepted here is this
    /// step's alone: the build of a persisted session goes on to
    /// [`Self::set_visibility_state`], which decides the restore.
    ///
    /// An owner whose state cannot be read gives nothing to extend from. The
    /// replacement is then this build's alone, and the owner's own guard
    /// decides it. Nothing is put in the place of the state that could not
    /// be read: every later read of the scope fails with the owner's error,
    /// and a build that makes such a read (the restore, or the authorized
    /// state) is refused there, under that step's error.
    pub fn new_with_visibility_owner(
        base_tools: Arc<[Arc<ToolDef>]>,
        control_tool_names: HashSet<ToolName>,
        deferred_tool_names: HashSet<ToolName>,
        visibility_owner: GeneratedToolVisibilityOwner,
    ) -> Result<Self, ToolScopeApplyError> {
        let deferred_tool_names: ToolNameSet = deferred_tool_names.into_iter().collect();
        let visibility_owner = visibility_owner.owner();
        let current_visibility_state = visibility_owner.visibility_state().ok();

        let mut deferred_authority_catalog = std::collections::BTreeMap::new();
        if let Some(current_visibility_state) = current_visibility_state.as_ref() {
            extend_deferred_authority_catalog_from_visibility_state(
                &mut deferred_authority_catalog,
                current_visibility_state,
            );
        }
        for (name, witness) in
            deferred_authority_catalog_for_base_tools(&base_tools, &deferred_tool_names)
        {
            deferred_authority_catalog.entry(name).or_insert(witness);
        }
        visibility_owner.replace_deferred_tool_authority_catalog(deferred_authority_catalog)?;

        let mut filter_authority_catalog = base_tool_authority_catalog(&base_tools);
        if let Some(current_visibility_state) = current_visibility_state.as_ref() {
            extend_filter_authority_catalog_from_visibility_state(
                &mut filter_authority_catalog,
                current_visibility_state,
            );
            pin_inherited_ceiling_witnesses(
                &mut filter_authority_catalog,
                current_visibility_state,
            );
        }
        visibility_owner.replace_filter_tool_authority_catalog(filter_authority_catalog)?;

        Ok(Self::build_with_visibility_owner(
            base_tools,
            control_tool_names,
            deferred_tool_names,
            visibility_owner,
            ToolVisibilityAuthorityKind::GeneratedMachine,
        ))
    }

    fn build_with_visibility_owner(
        base_tools: Arc<[Arc<ToolDef>]>,
        control_tool_names: HashSet<ToolName>,
        deferred_tool_names: ToolNameSet,
        visibility_owner: Arc<dyn ToolVisibilityOwner>,
        visibility_authority: ToolVisibilityAuthorityKind,
    ) -> Self {
        let known_base_names: ToolNameSet = base_tools
            .iter()
            .map(|tool| tool.name.to_string())
            .collect();

        Self {
            state: Arc::new(RwLock::new(ToolScopeState {
                base_tools,
                known_base_names,
                control_tool_names: control_tool_names.into_iter().collect(),
                deferred_tool_names,
                active_turn_allow: None,
                active_turn_deny: ToolNameSet::new(),
                active_turn_deferred_names: ToolNameSet::new(),
            })),
            visibility_owner,
            visibility_authority,
            fail_next_boundary_apply: Arc::new(AtomicBool::new(false)),
        }
    }

    fn ensure_generated_authority_for_apply(
        &self,
        context: &'static str,
    ) -> Result<(), ToolScopeApplyError> {
        if self.visibility_authority == ToolVisibilityAuthorityKind::GeneratedMachine {
            Ok(())
        } else {
            Err(ToolScopeApplyError::Owner {
                message: generated_visibility_authority_required_message(context),
            })
        }
    }

    /// Whether this scope owns a durable (generated-MeerkatMachine) tool
    /// visibility projection that must be persisted on boundary apply.
    ///
    /// Standalone builds use a read-only local projection
    /// ([`ToolVisibilityAuthorityKind::LocalReadOnlyProjection`]) with no
    /// durable session-metadata projection to write, so publishing the
    /// committed visible set there is a legitimate no-op rather than a fault.
    pub(crate) fn owns_durable_visibility_projection(&self) -> bool {
        self.visibility_authority == ToolVisibilityAuthorityKind::GeneratedMachine
    }

    /// Returns the currently visible tools using base + active external filter composition.
    pub fn visible_tools(&self) -> Arc<[Arc<ToolDef>]> {
        match self.visible_tools_result() {
            Ok(tools) => tools,
            Err(_) => Vec::<Arc<ToolDef>>::new().into(),
        }
    }

    /// Returns current visible tools, or an explicit error for boundary fail-safe handling.
    pub fn visible_tools_result(&self) -> Result<Arc<[Arc<ToolDef>]>, ToolScopeApplyError> {
        let state = self
            .state
            .read()
            .map_err(|_| ToolScopeApplyError::LockPoisoned)?;
        let visibility_state = self.visibility_owner.visibility_state()?;
        let require_filter_witnesses = self.visibility_owner.requires_filter_witnesses();

        Ok(Self::visible_tools_for_state(
            &state,
            &visibility_state,
            require_filter_witnesses,
        ))
    }

    /// The visible tools with the scoped tool grant gate closed: without the
    /// gated names a live grant opened, from one read of the visibility
    /// state. A grant opens its subject's gate only, so a parent's snapshot
    /// for an inheriting child uses this.
    pub fn visible_tools_with_grant_gate_closed_result(
        &self,
    ) -> Result<Arc<[Arc<ToolDef>]>, ToolScopeApplyError> {
        let state = self
            .state
            .read()
            .map_err(|_| ToolScopeApplyError::LockPoisoned)?;
        let mut visibility_state = self.visibility_owner.visibility_state()?;
        visibility_state.tool_grant_open_names.clear();
        let require_filter_witnesses = self.visibility_owner.requires_filter_witnesses();

        Ok(Self::visible_tools_for_state(
            &state,
            &visibility_state,
            require_filter_witnesses,
        ))
    }

    /// Project source tools for host inspection through the committed member filters.
    ///
    /// This includes every audience without loading tools into the model's
    /// deferred catalog. It authorizes neither a new tool call nor fresh IO.
    pub fn host_visible_tools_result(&self) -> Result<Arc<[Arc<ToolDef>]>, ToolScopeApplyError> {
        let state = self
            .state
            .read()
            .map_err(|_| ToolScopeApplyError::LockPoisoned)?;
        let visibility_state = self.visibility_owner.visibility_state()?;
        let composed = Self::compose_state_filters(
            &state,
            &visibility_state,
            self.visibility_owner.requires_filter_witnesses(),
        );
        Ok(state
            .base_tools
            .iter()
            .filter(|tool| composed.allows(tool.name.as_str()))
            .map(Arc::clone)
            .collect::<Vec<_>>()
            .into())
    }

    pub fn host_visible_tool_names(&self) -> Result<Vec<ToolName>, ToolScopeApplyError> {
        self.host_visible_tools_result()
            .map(|tools| tools.iter().map(|tool| tool.name.clone()).collect())
    }

    /// Project app-callable targets through the same committed member filters.
    /// Reading this projection never changes requested tools or revisions.
    pub fn app_visible_tools_result(&self) -> Result<Arc<[Arc<ToolDef>]>, ToolScopeApplyError> {
        Ok(self
            .host_visible_tools_result()?
            .iter()
            .filter(|tool| tool.audience.allows_app())
            .cloned()
            .collect::<Vec<_>>()
            .into())
    }

    pub fn app_visible_tool_names(&self) -> Result<Vec<ToolName>, ToolScopeApplyError> {
        self.app_visible_tools_result()
            .map(|tools| tools.iter().map(|tool| tool.name.clone()).collect())
    }

    /// Return a handle for thread-safe staged external updates.
    pub fn handle(&self) -> ToolScopeHandle {
        ToolScopeHandle {
            state: Arc::clone(&self.state),
            visibility_owner: Arc::clone(&self.visibility_owner),
            visibility_authority: self.visibility_authority,
        }
    }

    /// Snapshot the current live scope state for diagnostics.
    pub fn snapshot(&self) -> Option<ToolScopeSnapshot> {
        let state = self.state.read().ok()?;
        let visibility_state = self.visibility_owner.visibility_state().ok()?;
        let require_filter_witnesses = self.visibility_owner.requires_filter_witnesses();
        Some(ToolScopeSnapshot {
            known_base_names: sorted_names(&state.known_base_names),
            visible_names: Self::visible_names_for_state(
                &state,
                &visibility_state,
                require_filter_witnesses,
            ),
            capability_base_filter: visibility_state.capability_base_filter.clone(),
            base_filter: visibility_state.inherited_base_filter.clone(),
            policy_base_filter: visibility_state.policy_base_filter.clone(),
            active_external_filter: visibility_state.active_filter.clone(),
            active_turn_allow: state.active_turn_allow.as_ref().map(sorted_names),
            active_turn_deny: sorted_names(&state.active_turn_deny),
            active_revision: ToolScopeRevision(visibility_state.active_revision),
            staged_external_filter: visibility_state.staged_filter.clone(),
            staged_revision: ToolScopeRevision(visibility_state.staged_revision),
        })
    }

    /// Atomically apply staged state at CallingLlm boundary.
    ///
    /// Sequence:
    /// 1) Refresh base from dispatcher snapshot.
    /// 2) Prune active/pending filters against base deltas.
    /// 3) Apply staged external filter revision.
    /// 4) Compute visible tools.
    pub fn apply_staged(
        &self,
        new_base_tools: Arc<[Arc<ToolDef>]>,
    ) -> Result<ToolScopeBoundaryResult, ToolScopeApplyError> {
        let (control_tool_names, deferred_tool_names) = self
            .state
            .read()
            .map(|state| {
                (
                    state.control_tool_names.clone(),
                    state.deferred_tool_names.clone(),
                )
            })
            .map_err(|_| ToolScopeApplyError::LockPoisoned)?;
        let previous_visibility_state = self.visibility_owner.visibility_state()?;
        let visibility_state = self.promote_staged_visibility()?;
        self.apply_staged_projection_with_previous(
            new_base_tools,
            control_tool_names,
            deferred_tool_names,
            &previous_visibility_state,
            &visibility_state,
        )
    }

    /// Promote the durable staged visibility state to the active boundary state.
    pub fn promote_staged_visibility(
        &self,
    ) -> Result<SessionToolVisibilityState, ToolScopeApplyError> {
        self.visibility_owner.boundary_applied()
    }

    /// Atomically apply refreshed projection inputs against a supplied boundary state.
    pub fn apply_staged_projection(
        &self,
        new_base_tools: Arc<[Arc<ToolDef>]>,
        control_tool_names: HashSet<ToolName>,
        deferred_tool_names: HashSet<ToolName>,
        visibility_state: &SessionToolVisibilityState,
    ) -> Result<ToolScopeBoundaryResult, ToolScopeApplyError> {
        let previous_visibility_state = self.visibility_owner.visibility_state()?;
        self.apply_staged_projection_with_previous(
            new_base_tools,
            control_tool_names.into_iter().collect(),
            deferred_tool_names.into_iter().collect(),
            &previous_visibility_state,
            visibility_state,
        )
    }

    pub(crate) fn apply_staged_projection_with_previous(
        &self,
        new_base_tools: Arc<[Arc<ToolDef>]>,
        control_tool_names: ToolNameSet,
        deferred_tool_names: ToolNameSet,
        previous_visibility_state: &SessionToolVisibilityState,
        visibility_state: &SessionToolVisibilityState,
    ) -> Result<ToolScopeBoundaryResult, ToolScopeApplyError> {
        if self
            .fail_next_boundary_apply
            .swap(false, std::sync::atomic::Ordering::SeqCst)
        {
            return Err(ToolScopeApplyError::InjectedFailure);
        }

        let mut deferred_authority_catalog = std::collections::BTreeMap::new();
        extend_deferred_authority_catalog_from_visibility_state(
            &mut deferred_authority_catalog,
            visibility_state,
        );
        for (name, witness) in
            deferred_authority_catalog_for_base_tools(&new_base_tools, &deferred_tool_names)
        {
            deferred_authority_catalog.entry(name).or_insert(witness);
        }
        self.visibility_owner
            .replace_deferred_tool_authority_catalog(deferred_authority_catalog)?;

        let mut filter_authority_catalog = base_tool_authority_catalog(&new_base_tools);
        extend_filter_authority_catalog_from_visibility_state(
            &mut filter_authority_catalog,
            visibility_state,
        );
        pin_inherited_ceiling_witnesses(&mut filter_authority_catalog, visibility_state);
        self.visibility_owner
            .replace_filter_tool_authority_catalog(filter_authority_catalog)?;

        let mut state = self
            .state
            .write()
            .map_err(|_| ToolScopeApplyError::LockPoisoned)?;
        let require_filter_witnesses = self.visibility_owner.requires_filter_witnesses();

        let previous_base_names = state.known_base_names.clone();
        let previous_visible_names = Self::visible_names_for_state(
            &state,
            previous_visibility_state,
            require_filter_witnesses,
        );
        let previous_active_revision = ToolScopeRevision(previous_visibility_state.active_revision);

        state.base_tools = new_base_tools;
        state.control_tool_names = control_tool_names;
        state.deferred_tool_names = deferred_tool_names;
        state.known_base_names = state
            .base_tools
            .iter()
            .map(|tool| tool.name.to_string())
            .collect::<ToolNameSet>();

        let tools =
            Self::visible_tools_for_state(&state, visibility_state, require_filter_witnesses);
        let visible_names = tools
            .iter()
            .map(|tool| tool.name.clone())
            .collect::<Vec<_>>();

        Ok(ToolScopeBoundaryResult {
            previous_base_names: previous_base_names.into_inner(),
            current_base_names: state.known_base_names.clone().into_inner(),
            previous_visible_names,
            visible_names,
            previous_active_revision,
            applied_revision: ToolScopeRevision(visibility_state.active_revision),
            tools,
        })
    }

    /// Compose filters with most-restrictive semantics.
    pub fn compose(filters: &[ToolFilter]) -> ComposedToolFilter {
        let mut allow: Option<ToolNameSet> = None;
        let mut deny = ToolNameSet::new();

        for filter in filters {
            match filter {
                ToolFilter::All => {}
                ToolFilter::Allow(names) => {
                    allow = Some(match allow {
                        Some(existing) => Self::allow_intersection(&existing, names),
                        None => names.clone(),
                    });
                }
                ToolFilter::Deny(names) => {
                    deny = Self::deny_union(&deny, names);
                }
            }
        }

        ComposedToolFilter { allow, deny }
    }

    /// Helper: intersection for allow-list composition.
    fn allow_intersection(left: &ToolNameSet, right: &ToolNameSet) -> ToolNameSet {
        left.iter()
            .filter(|name| right.contains(name.as_str()))
            .cloned()
            .collect()
    }

    /// Helper: union for deny-list composition.
    fn deny_union(left: &ToolNameSet, right: &ToolNameSet) -> ToolNameSet {
        let mut union = left.clone();
        union.extend(right.iter().cloned());
        union
    }

    fn visible_names_for_state(
        state: &ToolScopeState,
        visibility_state: &SessionToolVisibilityState,
        require_filter_witnesses: bool,
    ) -> Vec<ToolName> {
        let tools =
            Self::visible_tools_for_state(state, visibility_state, require_filter_witnesses);
        tools.iter().map(|tool| tool.name.clone()).collect()
    }

    fn visible_tools_for_state(
        state: &ToolScopeState,
        visibility_state: &SessionToolVisibilityState,
        require_filter_witnesses: bool,
    ) -> Arc<[Arc<ToolDef>]> {
        let composed =
            Self::compose_state_filters(state, visibility_state, require_filter_witnesses);

        state
            .base_tools
            .iter()
            .filter(|tool| {
                Self::tool_visibility(state, visibility_state, &composed, tool)
                    == crate::tool_catalog::ToolCatalogVisibility::Visible
            })
            .map(Arc::clone)
            .collect::<Vec<_>>()
            .into()
    }

    /// How one base tool shows to the model: a control-plane tool always,
    /// any other only when the composed filters allow it and, if it is
    /// deferred, it was requested. A deferred tool the filters allow but
    /// nothing requested is behind the deferred catalog.
    fn tool_visibility(
        state: &ToolScopeState,
        visibility_state: &SessionToolVisibilityState,
        composed: &ComposedToolFilter,
        tool: &ToolDef,
    ) -> crate::tool_catalog::ToolCatalogVisibility {
        use crate::tool_catalog::ToolCatalogVisibility;
        if !tool.audience.allows_model() {
            return ToolCatalogVisibility::Hidden;
        }
        if state.control_tool_names.contains(tool.name.as_str()) {
            return ToolCatalogVisibility::Visible;
        }
        if !composed.allows(tool.name.as_str()) {
            return ToolCatalogVisibility::Hidden;
        }
        if Self::is_requested_session_tool_visible(state, visibility_state, tool) {
            ToolCatalogVisibility::Visible
        } else {
            ToolCatalogVisibility::Deferred
        }
    }

    /// How a boundary that projected `base_tools` with these control-plane
    /// and deferred names would show each base tool to the model under the
    /// scope's active state, read without changing the scope, and whether a
    /// staged change waits for that boundary, from the same single read of
    /// the visibility state. A staged change the next boundary promotes is
    /// not applied.
    pub(crate) fn preview_catalog_visibility(
        &self,
        base_tools: Arc<[Arc<ToolDef>]>,
        control_tool_names: HashSet<ToolName>,
        deferred_tool_names: HashSet<ToolName>,
    ) -> Result<CatalogVisibilityPreview, ToolScopeApplyError> {
        let visibility_state = self.visibility_owner.visibility_state()?;
        let require_filter_witnesses = self.visibility_owner.requires_filter_witnesses();
        let preview = {
            let state = self
                .state
                .read()
                .map_err(|_| ToolScopeApplyError::LockPoisoned)?;
            ToolScopeState {
                known_base_names: base_tools
                    .iter()
                    .map(|tool| tool.name.to_string())
                    .collect(),
                base_tools,
                control_tool_names: control_tool_names.into_iter().collect(),
                deferred_tool_names: deferred_tool_names.into_iter().collect(),
                active_turn_allow: state.active_turn_allow.clone(),
                active_turn_deny: state.active_turn_deny.clone(),
                active_turn_deferred_names: state.active_turn_deferred_names.clone(),
            }
        };
        let composed =
            Self::compose_state_filters(&preview, &visibility_state, require_filter_witnesses);
        Ok(CatalogVisibilityPreview {
            visibility: preview
                .base_tools
                .iter()
                .map(|tool| {
                    (
                        tool.name.clone(),
                        Self::tool_visibility(&preview, &visibility_state, &composed, tool),
                    )
                })
                .collect(),
            staged_changes_pending: visibility_state.staged_revision
                != visibility_state.active_revision,
        })
    }

    fn compose_state_filters(
        state: &ToolScopeState,
        visibility_state: &SessionToolVisibilityState,
        require_filter_witnesses: bool,
    ) -> ComposedToolFilter {
        let mut filters = vec![
            Self::effective_filter_for_current_projection(
                state,
                visibility_state,
                &visibility_state.capability_base_filter,
                false,
            ),
            Self::effective_inherited_filter_for_current_projection(
                state,
                visibility_state,
                &visibility_state.inherited_base_filter,
            ),
            // Policy names need no witnesses: a deny may name a tool this
            // build never mounted.
            Self::effective_filter_for_current_projection(
                state,
                visibility_state,
                &visibility_state.policy_base_filter,
                false,
            ),
            Self::effective_filter_for_current_projection(
                state,
                visibility_state,
                &visibility_state.active_filter,
                require_filter_witnesses,
            ),
        ];
        if let Some(closed) = Self::closed_grant_gate_filter(state, visibility_state) {
            filters.push(closed);
        }
        if let Some(allow) = &state.active_turn_allow {
            filters.push(ToolFilter::Allow(allow.clone()));
        }
        if !state.active_turn_deny.is_empty() {
            filters.push(ToolFilter::Deny(state.active_turn_deny.clone()));
        }
        Self::compose(&filters)
    }

    /// The grant gate's layer: deny every gated name no live grant opened,
    /// and every base tool of an MCP server the gate gates whose name no live
    /// grant opened, by its provenance, so a gated server's tool is hidden
    /// from the moment it appears. Like the policy layer it needs no
    /// witnesses, since a gated name may not be mounted yet.
    fn closed_grant_gate_filter(
        state: &ToolScopeState,
        visibility_state: &SessionToolVisibilityState,
    ) -> Option<ToolFilter> {
        let mut closed = visibility_state.closed_tool_grant_gated_names();
        closed.extend(
            state
                .base_tools
                .iter()
                .filter(|tool| {
                    visibility_state
                        .tool_is_closed_by_grant_gate(tool.name.as_str(), tool.provenance.as_ref())
                })
                .map(|tool| tool.name.clone()),
        );
        (!closed.is_empty()).then(|| ToolFilter::Deny(closed.into_iter().collect()))
    }

    fn current_projection_tool<'a>(state: &'a ToolScopeState, name: &str) -> Option<&'a ToolDef> {
        state
            .base_tools
            .iter()
            .find(|tool| tool.name == name)
            .map(Arc::as_ref)
    }

    fn witness_matches_tool(witness: Option<&ToolVisibilityWitness>, tool: &ToolDef) -> bool {
        let Some(witness) = witness else {
            return true;
        };
        // Visibility identity is the source (kind and source_id): the
        // artifact is attribution and must not unbind a filter or a
        // deferral witnessed before it was known.
        if let Some(expected_provenance) = witness.last_seen_provenance.as_ref()
            && !tool
                .provenance
                .as_ref()
                .is_some_and(|provenance| provenance.same_source(expected_provenance))
        {
            return false;
        }
        true
    }

    fn requested_witness_matches_tool(
        witness: Option<&ToolVisibilityWitness>,
        tool: &ToolDef,
    ) -> bool {
        witness.is_some_and(|witness| {
            witness.has_identity_witness() && Self::witness_matches_tool(Some(witness), tool)
        })
    }

    fn filter_name_applies(
        state: &ToolScopeState,
        visibility_state: &SessionToolVisibilityState,
        name: &str,
        require_filter_witnesses: bool,
    ) -> bool {
        let witness = visibility_state.filter_witnesses.get(name);
        Self::current_projection_tool(state, name).is_none_or(|tool| match witness {
            Some(witness) => {
                witness.has_identity_witness() && Self::witness_matches_tool(Some(witness), tool)
            }
            None => !require_filter_witnesses,
        })
    }

    fn inherited_filter_name_applies(
        state: &ToolScopeState,
        visibility_state: &SessionToolVisibilityState,
        name: &str,
    ) -> bool {
        Self::current_projection_tool(state, name).is_none_or(|tool| {
            match visibility_state.filter_witnesses.get(name) {
                Some(witness) => {
                    witness.has_identity_witness()
                        && Self::witness_matches_tool(Some(witness), tool)
                }
                None => true,
            }
        })
    }

    fn effective_filter_for_current_projection(
        state: &ToolScopeState,
        visibility_state: &SessionToolVisibilityState,
        filter: &ToolFilter,
        require_filter_witnesses: bool,
    ) -> ToolFilter {
        match filter {
            ToolFilter::All => ToolFilter::All,
            ToolFilter::Allow(names) => ToolFilter::Allow(
                names
                    .iter()
                    .filter(|name| {
                        Self::filter_name_applies(
                            state,
                            visibility_state,
                            name.as_str(),
                            require_filter_witnesses,
                        )
                    })
                    .cloned()
                    .collect(),
            ),
            ToolFilter::Deny(names) => ToolFilter::Deny(
                names
                    .iter()
                    .filter(|name| {
                        Self::filter_name_applies(
                            state,
                            visibility_state,
                            name.as_str(),
                            require_filter_witnesses,
                        )
                    })
                    .cloned()
                    .collect(),
            ),
        }
    }

    fn effective_inherited_filter_for_current_projection(
        state: &ToolScopeState,
        visibility_state: &SessionToolVisibilityState,
        filter: &ToolFilter,
    ) -> ToolFilter {
        match filter {
            ToolFilter::All => ToolFilter::All,
            ToolFilter::Allow(names) => ToolFilter::Allow(
                names
                    .iter()
                    .filter(|name| {
                        Self::inherited_filter_name_applies(state, visibility_state, name.as_str())
                    })
                    .cloned()
                    .collect(),
            ),
            ToolFilter::Deny(names) => ToolFilter::Deny(
                names
                    .iter()
                    .filter(|name| {
                        Self::inherited_filter_name_applies(state, visibility_state, name.as_str())
                    })
                    .cloned()
                    .collect(),
            ),
        }
    }

    fn is_requested_session_tool_visible(
        state: &ToolScopeState,
        visibility_state: &SessionToolVisibilityState,
        tool: &ToolDef,
    ) -> bool {
        if !state.deferred_tool_names.contains(tool.name.as_str()) {
            return true;
        }
        (visibility_state
            .active_requested_deferred_names
            .contains(tool.name.as_str())
            && Self::requested_witness_matches_tool(
                visibility_state.requested_witnesses.get(tool.name.as_str()),
                tool,
            ))
            || state
                .active_turn_deferred_names
                .contains(tool.name.as_str())
    }

    /// Set the base filter for this scope.
    ///
    /// The base filter is the most fundamental restriction layer — it is
    /// composed with external and turn-level filters using most-restrictive
    /// semantics. This is used for inherited tool visibility from a parent
    /// agent's scope.
    pub fn set_base_filter(&self, filter: ToolFilter) -> Result<(), ToolScopeApplyError> {
        self.ensure_generated_authority_for_apply("setting inherited base filter")?;
        let state = self
            .state
            .read()
            .map_err(|_| ToolScopeApplyError::LockPoisoned)?;
        let mut visibility_state = self.visibility_owner.visibility_state()?;
        extend_filter_witnesses(
            &state.base_tools,
            &mut visibility_state.filter_witnesses,
            &filter,
        );
        visibility_state.inherited_base_filter = filter;
        self.visibility_owner
            .replace_visibility_state(visibility_state)
    }

    /// Replace the durable tool visibility state carried by this projection bridge.
    ///
    /// The deferred authority catalog is replaced first, from three sources
    /// in this order: the owner's current state, this build's deferred
    /// tools, and the restored state for the names neither holds. The owner
    /// may be one an earlier build of the session left in place, and a name
    /// it holds a load of keeps the source that load was witnessed with. A
    /// restore on such an owner is therefore not refused because a same-name
    /// tool of another source waits in this build, and that tool is never
    /// the loaded one: projection still compares each mounted tool's source
    /// with its witness.
    ///
    /// The restored state does not outrank the tools this build mounts. A
    /// load it holds for a name this build defers from another source is not
    /// backed, and the owner's guard refuses the restore: a new owner cannot
    /// take such a state, and neither can an owner that holds a load of that
    /// name from another source than the restored state's.
    ///
    /// The filter authority catalog takes this build's tools, then the
    /// witnesses the states retain, then the restored state's inherited
    /// ceiling pinned to its witnesses. A filter name outside that ceiling
    /// that was witnessed with one source is not backed beside a same-name
    /// tool of another source, and that restore is refused.
    pub fn set_visibility_state(
        &self,
        visibility_state: SessionToolVisibilityState,
    ) -> Result<(), ToolScopeApplyError> {
        self.ensure_generated_authority_for_apply("replacing durable visibility state")?;
        let (base_tools, deferred_tool_names, current_visibility_state) = {
            let state = self
                .state
                .read()
                .map_err(|_| ToolScopeApplyError::LockPoisoned)?;
            (
                Arc::clone(&state.base_tools),
                state.deferred_tool_names.clone(),
                self.visibility_owner.visibility_state()?,
            )
        };
        let mut deferred_authority_catalog = std::collections::BTreeMap::new();
        extend_deferred_authority_catalog_from_visibility_state(
            &mut deferred_authority_catalog,
            &current_visibility_state,
        );
        for (name, witness) in
            deferred_authority_catalog_for_base_tools(&base_tools, &deferred_tool_names)
        {
            deferred_authority_catalog.entry(name).or_insert(witness);
        }
        extend_deferred_authority_catalog_from_visibility_state(
            &mut deferred_authority_catalog,
            &visibility_state,
        );
        self.visibility_owner
            .replace_deferred_tool_authority_catalog(deferred_authority_catalog)?;

        let mut filter_authority_catalog = base_tool_authority_catalog(&base_tools);
        extend_filter_authority_catalog_from_visibility_state(
            &mut filter_authority_catalog,
            &current_visibility_state,
        );
        extend_filter_authority_catalog_from_visibility_state(
            &mut filter_authority_catalog,
            &visibility_state,
        );
        pin_inherited_ceiling_witnesses(&mut filter_authority_catalog, &visibility_state);
        self.visibility_owner
            .replace_filter_tool_authority_catalog(filter_authority_catalog)?;
        self.visibility_owner
            .replace_visibility_state(visibility_state)
    }

    /// Snapshot the current durable visibility state.
    pub fn visibility_state(&self) -> Result<SessionToolVisibilityState, ToolScopeApplyError> {
        self.visibility_owner.visibility_state()
    }

    /// The deferred tool names the visibility owner backs at this moment,
    /// each with the witness it holds for the name, or `None` for an owner
    /// that keeps no deferred tool authority catalog.
    ///
    /// The catalog is the one the last model-call boundary installed (or the
    /// build, or a restore, when no boundary followed). It is read from the
    /// owner and not kept here. A request for a deferred tool that it does
    /// not back from the same source is refused by the owner, so a caller
    /// that decides whether to make such a request asks this first.
    pub fn deferred_authority_catalog(
        &self,
    ) -> Result<
        Option<std::collections::BTreeMap<ToolName, ToolVisibilityWitness>>,
        ToolScopeApplyError,
    > {
        self.visibility_owner.deferred_tool_authority_catalog()
    }

    /// Whether a live layer narrows this scope's tools now: an inherited,
    /// policy, active or staged filter other than "all", a per-turn overlay,
    /// or a scoped tool grant gate (a gated name, whether or not a grant
    /// holds it open now: an open name is still under the gate's bound; a
    /// gated server; or the mode that gates every server not configured
    /// ungated).
    ///
    /// The capability filter is not counted: it hides what the session's
    /// model cannot use, which restricts nothing the session was given.
    /// `None` when the state cannot be read: the answer is then unknown, and
    /// a reader that needs "nothing narrows" must not take it as that.
    #[must_use]
    pub fn narrowed_by_a_live_layer(&self) -> Option<bool> {
        let visibility = self.visibility_owner.visibility_state().ok()?;
        let state = self.state.read().ok()?;
        Some(
            visibility.inherited_base_filter != ToolFilter::All
                || visibility.policy_base_filter != ToolFilter::All
                || visibility.active_filter != ToolFilter::All
                || visibility.staged_filter != ToolFilter::All
                || !visibility.tool_grant_gated_names.is_empty()
                || !visibility.tool_grant_gated_servers.is_empty()
                || visibility.tool_grant_gates_unconfigured_servers
                || state.active_turn_allow.is_some()
                || !state.active_turn_deny.is_empty(),
        )
    }

    /// Snapshot the generated-authority-approved durable visibility projection.
    pub fn authorized_visibility_state(
        &self,
    ) -> Result<AuthorizedSessionToolVisibilityState, ToolScopeApplyError> {
        self.ensure_generated_authority_for_apply("authorizing durable visibility state")?;
        self.visibility_owner
            .visibility_state()
            .map(AuthorizedSessionToolVisibilityState::from_generated_authority)
    }

    /// Return the names currently visible to the session plane.
    pub fn visible_tool_names(&self) -> Result<BTreeSet<ToolName>, ToolScopeApplyError> {
        self.visible_tools_result().map(|tools| {
            tools
                .iter()
                .map(|tool| tool.name.clone())
                .collect::<BTreeSet<_>>()
        })
    }

    /// The staged durable session filters, composed: what decides whether a
    /// session-plane tool name may become visible after the next boundary.
    /// It is one read of the scope and of its visibility owner, whatever the
    /// number of names the caller then asks the answer about
    /// ([`ComposedToolFilter::allows`]): the capability base filter, the
    /// inherited base filter, the policy base filter, the staged filter, and
    /// the closed names of the tool grant gate.
    pub fn staged_session_filters(&self) -> Result<ComposedToolFilter, ToolScopeApplyError> {
        #[cfg(test)]
        STAGED_SESSION_FILTER_COMPOSITIONS.with(|count| count.set(count.get() + 1));
        let state = self
            .state
            .read()
            .map_err(|_| ToolScopeApplyError::LockPoisoned)?;
        let visibility_state = self.visibility_owner.visibility_state()?;
        let require_filter_witnesses = self.visibility_owner.requires_filter_witnesses();
        let mut filters = vec![
            Self::effective_filter_for_current_projection(
                &state,
                &visibility_state,
                &visibility_state.capability_base_filter,
                false,
            ),
            Self::effective_inherited_filter_for_current_projection(
                &state,
                &visibility_state,
                &visibility_state.inherited_base_filter,
            ),
            Self::effective_filter_for_current_projection(
                &state,
                &visibility_state,
                &visibility_state.policy_base_filter,
                false,
            ),
            Self::effective_filter_for_current_projection(
                &state,
                &visibility_state,
                &visibility_state.staged_filter,
                require_filter_witnesses,
            ),
        ];
        // A closed gated name stays closed to the deferred catalog too: only
        // a live grant opens it, at a boundary.
        if let Some(closed) = Self::closed_grant_gate_filter(&state, &visibility_state) {
            filters.push(closed);
        }
        Ok(Self::compose(&filters))
    }

    /// Return whether the staged durable session filters would allow a session-plane tool name
    /// to become visible after the next boundary. A caller that asks about
    /// several names at once composes the filters once with
    /// [`Self::staged_session_filters`] and asks that.
    pub fn staged_session_filters_allow_name(
        &self,
        name: &str,
    ) -> Result<bool, ToolScopeApplyError> {
        Ok(self.staged_session_filters()?.allows(name))
    }

    /// Replace this build's grant gate on the generated visibility owner:
    /// the names, servers, mode, ungated servers and ignored names the build
    /// resolved. Every open name closes.
    pub fn replace_tool_grant_gate(
        &self,
        gate: crate::tool_grant::InstalledToolGrantGate,
    ) -> Result<(), ToolScopeApplyError> {
        if !gate.is_empty() {
            self.ensure_generated_authority_for_apply("installing a tool grant gate")?;
        }
        self.visibility_owner.replace_tool_grant_gate(gate)
    }

    /// Gate the names a gated MCP server provides now. The generated owner
    /// refuses a server the gate does not gate, and opens nothing.
    pub fn extend_tool_grant_gate(
        &self,
        server: &str,
        gated: BTreeSet<ToolName>,
    ) -> Result<(), ToolScopeApplyError> {
        self.ensure_generated_authority_for_apply("extending a tool grant gate")?;
        self.visibility_owner.extend_tool_grant_gate(server, gated)
    }

    /// Apply the gated names a live grant opens at this boundary. The
    /// generated owner refuses a name the build did not gate.
    pub fn apply_tool_grant_open_set(
        &self,
        open: BTreeSet<ToolName>,
    ) -> Result<(), ToolScopeApplyError> {
        if !open.is_empty() {
            self.ensure_generated_authority_for_apply("opening grant-gated tools")?;
        }
        self.visibility_owner.apply_tool_grant_open_set(open)
    }

    /// The gated names a live grant opened at the last boundary.
    pub fn tool_grant_open_names(&self) -> Result<BTreeSet<ToolName>, ToolScopeApplyError> {
        self.visibility_owner
            .visibility_state()
            .map(|visibility_state| visibility_state.tool_grant_open_names)
    }

    /// Whether the closed grant gate is the only layer hiding `name` at the
    /// committed boundary: the name is gated (by name, or by the MCP server
    /// that provides it), no live grant opened it, and had one opened it the
    /// tool would be visible, or loadable from the deferred catalog. Such a
    /// call goes on to the dispatch gate, which adjudicates the grants and
    /// refuses it there, so a closed gated tool behind the deferred catalog
    /// is refused as one the model sees would be. A name that is never wider
    /// than another ([`tool_never_wider_than`]) is closed by that tool's
    /// gate too: `monitor_start` under a closed gate on `shell` goes on to
    /// the dispatch gate likewise.
    pub fn hidden_only_by_closed_grant_gate(
        &self,
        name: &str,
    ) -> Result<bool, ToolScopeApplyError> {
        let state = self
            .state
            .read()
            .map_err(|_| ToolScopeApplyError::LockPoisoned)?;
        let mut visibility_state = self.visibility_owner.visibility_state()?;
        // The gates that close the name: its own, and the gate of the tool
        // it is never wider than, whose grant it stands on.
        let closed: Vec<&str> = std::iter::once(name)
            .chain(tool_never_wider_than(name))
            .filter(|candidate| {
                let provenance = state
                    .base_tools
                    .iter()
                    .find(|tool| tool.name == *candidate)
                    .and_then(|tool| tool.provenance.clone());
                visibility_state.tool_is_closed_by_grant_gate(candidate, provenance.as_ref())
            })
            .collect();
        if closed.is_empty() {
            return Ok(false);
        }
        for candidate in closed {
            visibility_state
                .tool_grant_open_names
                .insert(ToolName::from(candidate));
        }
        let composed = Self::compose_state_filters(
            &state,
            &visibility_state,
            self.visibility_owner.requires_filter_witnesses(),
        );
        Ok(state.base_tools.iter().any(|tool| {
            tool.name == name
                && Self::tool_visibility(&state, &visibility_state, &composed, tool)
                    != crate::tool_catalog::ToolCatalogVisibility::Hidden
        }))
    }

    /// Return the current base tool snapshot.
    pub fn base_tools_snapshot(&self) -> Result<Arc<[Arc<ToolDef>]>, ToolScopeApplyError> {
        self.state
            .read()
            .map(|state| Arc::clone(&state.base_tools))
            .map_err(|_| ToolScopeApplyError::LockPoisoned)
    }

    /// Return the current base tool names.
    pub fn base_tool_names(&self) -> Result<BTreeSet<ToolName>, ToolScopeApplyError> {
        self.state
            .read()
            .map(|state| {
                state
                    .known_base_names
                    .iter()
                    .cloned()
                    .collect::<BTreeSet<_>>()
            })
            .map_err(|_| ToolScopeApplyError::LockPoisoned)
    }

    /// Derive the canonical visibility transaction for a capability-filter
    /// change without mutating either the generated owner or this projection.
    /// The returned plan is submitted to generated model-routing authority;
    /// only an accepted transition may publish it.
    pub(crate) fn propose_sticky_model_fallback_visibility(
        &self,
        target_capability_base_filter: ToolFilter,
    ) -> Result<
        (
            crate::handles::StickyModelFallbackVisibilityPlan,
            Arc<[Arc<ToolDef>]>,
        ),
        ToolScopeApplyError,
    > {
        let state = self
            .state
            .read()
            .map_err(|_| ToolScopeApplyError::LockPoisoned)?;
        let previous_state = self.visibility_owner.visibility_state()?;
        let require_filter_witnesses = self.visibility_owner.requires_filter_witnesses();
        let view_image_tool_available =
            state.known_base_names.contains(crate::VIEW_IMAGE_TOOL_NAME);
        let previous_view_image_visible = view_image_tool_available
            && Self::compose(&[
                previous_state.capability_base_filter.clone(),
                previous_state.inherited_base_filter.clone(),
                previous_state.policy_base_filter.clone(),
                previous_state.active_filter.clone(),
            ])
            .allows(crate::VIEW_IMAGE_TOOL_NAME);

        let mut next_state = previous_state.clone();
        next_state.capability_base_filter = target_capability_base_filter;
        let next_tools =
            Self::visible_tools_for_state(&state, &next_state, require_filter_witnesses);
        let next_view_image_visible = view_image_tool_available
            && Self::compose(&[
                next_state.capability_base_filter.clone(),
                next_state.inherited_base_filter.clone(),
                next_state.policy_base_filter.clone(),
                next_state.active_filter.clone(),
            ])
            .allows(crate::VIEW_IMAGE_TOOL_NAME);
        let committed_visible_set_changed = previous_view_image_visible != next_view_image_visible;
        if committed_visible_set_changed {
            let next_active_revision = previous_state
                .active_revision
                .max(previous_state.staged_revision)
                + 1;
            next_state.active_revision = next_active_revision;
            // A fallback is an immediate committed visibility change. Rebase
            // the staged lane onto that new monotonic point so the next normal
            // boundary can never promote an older revision. Preserve a real
            // pending staged change (staged > active) by minting it one revision
            // after the fallback; otherwise the staged lane converges on the
            // newly committed active revision.
            next_state.staged_revision =
                if previous_state.staged_revision > previous_state.active_revision {
                    next_active_revision + 1
                } else {
                    next_active_revision
                };
        }

        Ok((
            crate::handles::StickyModelFallbackVisibilityPlan {
                previous_state,
                next_state,
                view_image_tool_available,
                previous_view_image_visible,
                next_view_image_visible,
                committed_visible_set_changed,
                revision_bumped: committed_visible_set_changed,
            },
            next_tools,
        ))
    }

    /// Force the live projection closed after a boundary apply failure.
    ///
    /// This updates the projection state itself, not only the caller's local
    /// provider tool list, so later dispatch prechecks cannot accidentally
    /// observe the previous full tool set before the next healthy boundary.
    pub fn fail_closed_projection(&self) -> Result<Arc<[Arc<ToolDef>]>, ToolScopeApplyError> {
        let mut state = self
            .state
            .write()
            .map_err(|_| ToolScopeApplyError::LockPoisoned)?;
        state.base_tools = Arc::<[Arc<ToolDef>]>::from([]);
        state.known_base_names.clear();
        state.control_tool_names.clear();
        state.deferred_tool_names.clear();
        state.active_turn_allow = Some(ToolNameSet::new());
        state.active_turn_deny.clear();
        state.active_turn_deferred_names.clear();
        Ok(Arc::<[Arc<ToolDef>]>::from([]))
    }

    /// Return the currently configured active and staged revisions.
    pub fn revisions(&self) -> Result<(ToolScopeRevision, ToolScopeRevision), ToolScopeApplyError> {
        let visibility_state = self.visibility_owner.visibility_state()?;
        Ok((
            ToolScopeRevision(visibility_state.active_revision),
            ToolScopeRevision(visibility_state.staged_revision),
        ))
    }

    /// Return any requested deferred names that are not currently present in the base snapshot.
    pub fn missing_requested_names(&self) -> Result<BTreeSet<ToolName>, ToolScopeApplyError> {
        let state = self
            .state
            .read()
            .map_err(|_| ToolScopeApplyError::LockPoisoned)?;
        let visibility_state = self.visibility_owner.visibility_state()?;
        Ok(visibility_state
            .active_requested_deferred_names
            .iter()
            .filter(|name| !state.known_base_names.contains(name.as_str()))
            .cloned()
            .collect::<BTreeSet<_>>())
    }

    /// Return any durable filter names that are not currently present in the base snapshot.
    pub fn missing_filter_names(&self) -> Result<BTreeSet<ToolName>, ToolScopeApplyError> {
        let state = self
            .state
            .read()
            .map_err(|_| ToolScopeApplyError::LockPoisoned)?;
        let visibility_state = self.visibility_owner.visibility_state()?;
        Ok(durable_filter_names(&visibility_state)
            .into_iter()
            .filter(|name| !state.known_base_names.contains(name.as_str()))
            .collect::<BTreeSet<_>>())
    }

    /// Record durable requested deferred names for the next boundary.
    pub fn stage_requested_deferred_names(
        &self,
        names: BTreeSet<ToolName>,
    ) -> Result<ToolScopeRevision, ToolScopeStageError> {
        self.visibility_owner.stage_requested_deferred_names(names)
    }

    /// Add durable requested deferred authorities for the next boundary.
    pub fn add_requested_deferred_authorities(
        &self,
        authorities: &[DeferredToolLoadAuthority],
    ) -> Result<ToolScopeRevision, ToolScopeStageError> {
        if self.visibility_authority != ToolVisibilityAuthorityKind::GeneratedMachine {
            return Err(ToolScopeStageError::Owner {
                message: generated_visibility_authority_required_message(
                    "requesting deferred tools",
                ),
            });
        }
        self.visibility_owner
            .request_deferred_tools(authorities.to_vec())
    }

    #[cfg(test)]
    pub(crate) fn inject_boundary_failure_once_for_test(&self) {
        self.fail_next_boundary_apply.store(true, Ordering::SeqCst);
    }
}

/// Thread-safe handle for staging external scope updates.
#[derive(Clone)]
pub struct ToolScopeHandle {
    state: Arc<RwLock<ToolScopeState>>,
    visibility_owner: Arc<dyn ToolVisibilityOwner>,
    visibility_authority: ToolVisibilityAuthorityKind,
}

impl std::fmt::Debug for ToolScope {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ToolScope")
            .field("state", &"<projection>")
            .field("visibility_owner", &"<dyn ToolVisibilityOwner>")
            .finish()
    }
}

impl std::fmt::Debug for ToolScopeHandle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ToolScopeHandle")
            .field("state", &"<projection>")
            .field("visibility_owner", &"<dyn ToolVisibilityOwner>")
            .finish()
    }
}

impl ToolScopeHandle {
    fn ensure_generated_authority_for_stage(
        &self,
        context: &'static str,
    ) -> Result<(), ToolScopeStageError> {
        if self.visibility_authority == ToolVisibilityAuthorityKind::GeneratedMachine {
            Ok(())
        } else {
            Err(ToolScopeStageError::Owner {
                message: generated_visibility_authority_required_message(context),
            })
        }
    }

    /// Stage an external filter update and return its monotonic revision.
    pub fn stage_external_filter(
        &self,
        filter: ToolFilter,
    ) -> Result<ToolScopeRevision, ToolScopeStageError> {
        self.ensure_generated_authority_for_stage("staging external tool visibility")?;
        let state = self
            .state
            .read()
            .map_err(|_| ToolScopeStageError::LockPoisoned)?;
        let visibility_state =
            self.visibility_owner
                .visibility_state()
                .map_err(|err| ToolScopeStageError::Owner {
                    message: err.to_string(),
                })?;

        let mut known_names = state.known_base_names.clone();
        for control_name in &state.control_tool_names {
            known_names.remove(control_name.as_str());
        }
        known_names.extend(durable_filter_names(&visibility_state));
        validate_filter(&filter, &known_names)?;

        self.visibility_owner.stage_persistent_filter(
            filter.clone(),
            filter_witnesses_for_base_tools_or_existing(
                &state.base_tools,
                &visibility_state.filter_witnesses,
                &filter,
            ),
        )
    }

    pub(crate) fn staged_revision(&self) -> Result<ToolScopeRevision, ToolScopeStageError> {
        self.visibility_owner
            .visibility_state()
            .map(|state| ToolScopeRevision(state.staged_revision))
            .map_err(|err| ToolScopeStageError::Owner {
                message: err.to_string(),
            })
    }

    /// Set or clear an ephemeral per-turn overlay.
    pub fn set_turn_overlay(
        &self,
        allow: Option<HashSet<ToolName>>,
        deny: HashSet<ToolName>,
    ) -> Result<(), ToolScopeStageError> {
        self.set_turn_overlay_with_deferred_authorities(allow, deny, &[])
    }

    /// Set an ephemeral overlay and project catalog-witnessed deferred tools
    /// into provider visibility for this turn only. Generated authority first
    /// admits the turn allow/deny set; this layer intersects that result with
    /// the immutable base catalog. It cannot add definitions or authorize
    /// dispatch, which remains the dispatcher's responsibility.
    pub fn set_turn_overlay_with_deferred_authorities(
        &self,
        allow: Option<HashSet<ToolName>>,
        deny: HashSet<ToolName>,
        authorities: &[DeferredToolLoadAuthority],
    ) -> Result<(), ToolScopeStageError> {
        self.ensure_generated_authority_for_stage("setting turn tool overlay")?;
        let allow: Option<ToolNameSet> = allow.map(|names| names.into_iter().collect());
        let deny: ToolNameSet = deny.into_iter().collect();
        let mut activated = {
            let state = self
                .state
                .read()
                .map_err(|_| ToolScopeStageError::LockPoisoned)?;
            // Validate every turn authority against the immutable base
            // catalog, including dispatchers that intentionally stay in
            // inline mode. Only names selected into the deferred projection
            // need ephemeral activation; a correctly witnessed inline name is
            // an accepted no-op. Restricting validation itself to
            // `deferred_tool_names` makes a trusted overlay fail whenever an
            // exact-catalog surface is wrapped by a conservative non-exact
            // dispatcher, even though the definition is already visible.
            let catalog = base_tool_authority_catalog(&state.base_tools);
            // Diagnostic pre-check only: the generated guard stays the
            // authority for allow-name admission; this converts its generic
            // refusal into a typed error naming the offending tools. The
            // catalog mirror must match the guard's
            // `filter_visibility_authority_catalog` projection (base tools
            // extended with filter-witnessed names), or the pre-check would
            // refuse names the guard admits. Deny names are deliberately not
            // checked: deny only subtracts, so denying an absent tool is an
            // admitted no-op.
            if let Some(allow_names) = allow.as_ref() {
                let visibility_state = self.visibility_owner.visibility_state().map_err(|err| {
                    ToolScopeStageError::Owner {
                        message: err.to_string(),
                    }
                })?;
                let mut turn_allow_catalog = catalog.clone();
                extend_filter_authority_catalog_from_visibility_state(
                    &mut turn_allow_catalog,
                    &visibility_state,
                );
                let mut unknown: Vec<ToolName> = allow_names
                    .iter()
                    .filter(|name| !turn_allow_catalog.contains_key(name.as_str()))
                    .cloned()
                    .collect();
                if !unknown.is_empty() {
                    unknown.sort_unstable();
                    unknown.dedup();
                    return Err(ToolScopeStageError::UnknownTools { names: unknown });
                }
            }
            let mut activated = ToolNameSet::new();
            let mut invalid = Vec::new();
            for authority in authorities {
                let allowed = allow
                    .as_ref()
                    .is_some_and(|names| names.contains(authority.name.as_str()));
                if !allowed || catalog.get(authority.name.as_str()) != Some(&authority.witness) {
                    invalid.push(authority.name.clone());
                } else if state.deferred_tool_names.contains(authority.name.as_str()) {
                    activated.insert(authority.name.clone());
                }
            }
            if !invalid.is_empty() {
                invalid.sort_unstable();
                invalid.dedup();
                return Err(ToolScopeStageError::InvalidWitnesses { names: invalid });
            }
            activated
        };
        let accepted = self.visibility_owner.set_turn_overlay(
            allow.as_ref().map(tool_name_set_to_btree),
            tool_name_set_to_btree(&deny),
        )?;
        activated.retain(|name| {
            accepted
                .allow
                .as_ref()
                .is_some_and(|allow| allow.contains(name))
                && !accepted.deny.contains(name)
        });
        let mut state = self
            .state
            .write()
            .map_err(|_| ToolScopeStageError::LockPoisoned)?;

        state.active_turn_allow = accepted.allow;
        state.active_turn_deny = accepted.deny;
        state.active_turn_deferred_names = activated;
        Ok(())
    }

    /// Clear ephemeral per-turn overlay.
    pub fn clear_turn_overlay(&self) -> Result<(), ToolScopeStageError> {
        self.ensure_generated_authority_for_stage("clearing turn tool overlay")?;
        let accepted = self.visibility_owner.clear_turn_overlay()?;
        let mut state = self
            .state
            .write()
            .map_err(|_| ToolScopeStageError::LockPoisoned)?;
        state.active_turn_allow = accepted.allow;
        state.active_turn_deny = accepted.deny;
        state.active_turn_deferred_names.clear();
        Ok(())
    }
}

fn tool_name_set_to_btree(names: &ToolNameSet) -> BTreeSet<ToolName> {
    names.iter().cloned().collect()
}

// Persistent filters (including `ToolFilter::Deny`) intentionally keep the
// all-names-must-be-known rule: a durable filter naming an absent tool is a
// standing configuration error worth a typed refusal, and this path names the
// tools. The ephemeral turn overlay diverges by design: its deny names are
// admitted unchecked because a per-turn deny of an absent tool is a no-op
// (see `set_turn_overlay_with_deferred_authorities`).
fn validate_filter(
    filter: &ToolFilter,
    known_base_names: &ToolNameSet,
) -> Result<(), ToolScopeStageError> {
    let Some(names) = filter.names() else {
        return Ok(());
    };

    let mut unknown: Vec<ToolName> = names
        .iter()
        .filter(|name| !known_base_names.contains(name.as_str()))
        .cloned()
        .collect();

    if unknown.is_empty() {
        return Ok(());
    }

    unknown.sort_unstable();
    unknown.dedup();
    Err(ToolScopeStageError::UnknownTools { names: unknown })
}

pub fn witnessed_tool_filter_for_defs(
    filter: ToolFilter,
    tool_defs: &[ToolDef],
) -> WitnessedToolFilter {
    let witnesses = filter_witnesses_for_tool_defs(tool_defs, &filter);
    WitnessedToolFilter::new(filter, witnesses)
}

pub fn filter_witnesses_for_tool_defs(
    tool_defs: &[ToolDef],
    filter: &ToolFilter,
) -> std::collections::BTreeMap<ToolName, ToolVisibilityWitness> {
    let Some(filter_names) = filter.names() else {
        return Default::default();
    };

    let mut witnesses = std::collections::BTreeMap::new();
    for name in filter_names {
        if let Some(tool) = tool_defs.iter().find(|tool| tool.name == name.as_str()) {
            let witness = filter_witness_for_tool(tool);
            if witness.has_identity_witness() {
                witnesses.insert(name.clone(), witness);
            }
        }
    }
    witnesses
}

pub fn validate_inherited_filter_witnesses(
    filter: &ToolFilter,
    witnesses: &std::collections::BTreeMap<ToolName, ToolVisibilityWitness>,
) -> Result<(), ToolScopeStageError> {
    let Some(filter_names) = filter.names() else {
        return Ok(());
    };

    let mut missing = filter_names
        .iter()
        .filter(|name| {
            witnesses
                .get(name.as_str())
                .is_none_or(|witness| !witness.has_identity_witness())
        })
        .cloned()
        .collect::<Vec<_>>();

    if missing.is_empty() {
        return Ok(());
    }

    missing.sort_unstable();
    missing.dedup();
    Err(ToolScopeStageError::MissingFilterWitnesses { names: missing })
}

pub fn validate_filter_witnesses_match_catalog(
    filter: &ToolFilter,
    witnesses: &std::collections::BTreeMap<ToolName, ToolVisibilityWitness>,
    catalog: &std::collections::BTreeMap<ToolName, ToolVisibilityWitness>,
) -> Result<(), ToolScopeStageError> {
    validate_inherited_filter_witnesses(filter, witnesses)?;
    let Some(filter_names) = filter.names() else {
        return Ok(());
    };

    let mut invalid = filter_names
        .iter()
        .filter(|name| {
            let Some(expected) = catalog.get(name.as_str()) else {
                return false;
            };
            witnesses
                .get(name.as_str())
                .is_some_and(|witness| !filter_witness_matches_catalog(witness, expected))
        })
        .cloned()
        .collect::<Vec<_>>();

    if invalid.is_empty() {
        return Ok(());
    }

    invalid.sort_unstable();
    invalid.dedup();
    Err(ToolScopeStageError::InvalidFilterWitnesses { names: invalid })
}

pub fn validate_witnessed_filter_authority(
    filter: &ToolFilter,
    witnesses: &std::collections::BTreeMap<ToolName, ToolVisibilityWitness>,
) -> Result<(), ToolScopeStageError> {
    validate_inherited_filter_witnesses(filter, witnesses)?;
    let Some(filter_names) = filter.names() else {
        if witnesses.is_empty() {
            return Ok(());
        }
        let invalid = witnesses.keys().cloned().collect::<Vec<_>>();
        return Err(ToolScopeStageError::InvalidFilterWitnesses { names: invalid });
    };

    let mut invalid = witnesses
        .keys()
        .filter(|name| !filter_names.contains(name.as_str()))
        .cloned()
        .collect::<Vec<_>>();
    if invalid.is_empty() {
        return Ok(());
    }

    invalid.sort_unstable();
    invalid.dedup();
    Err(ToolScopeStageError::InvalidFilterWitnesses { names: invalid })
}

pub(crate) fn filter_witness_matches_catalog(
    witness: &ToolVisibilityWitness,
    expected: &ToolVisibilityWitness,
) -> bool {
    if let Some(provenance) = witness.last_seen_provenance.as_ref()
        && !expected
            .last_seen_provenance
            .as_ref()
            .is_some_and(|expected| expected.same_source(provenance))
    {
        return false;
    }
    witness.has_identity_witness()
}

fn deferred_authority_catalog_for_base_tools(
    base_tools: &[Arc<ToolDef>],
    deferred_tool_names: &ToolNameSet,
) -> std::collections::BTreeMap<ToolName, ToolVisibilityWitness> {
    base_tools
        .iter()
        .filter(|tool| deferred_tool_names.contains(tool.name.as_str()))
        .filter_map(|tool| {
            let provenance = tool.provenance.as_ref()?;
            Some((
                tool.name.clone(),
                ToolVisibilityWitness {
                    last_seen_provenance: Some(provenance.clone()),
                },
            ))
        })
        .collect()
}

fn base_tool_authority_catalog(
    base_tools: &[Arc<ToolDef>],
) -> std::collections::BTreeMap<ToolName, ToolVisibilityWitness> {
    base_tools
        .iter()
        .filter_map(|tool| {
            let witness = filter_witness_for_tool(tool);
            witness
                .has_identity_witness()
                .then(|| (tool.name.clone(), witness))
        })
        .collect()
}

fn extend_deferred_authority_catalog_from_visibility_state(
    catalog: &mut std::collections::BTreeMap<ToolName, ToolVisibilityWitness>,
    visibility_state: &SessionToolVisibilityState,
) {
    for name in visibility_state
        .active_requested_deferred_names
        .iter()
        .chain(visibility_state.staged_requested_deferred_names.iter())
    {
        if catalog.contains_key(name.as_str()) {
            continue;
        }
        if let Some(witness) = visibility_state
            .requested_witnesses
            .get(name.as_str())
            .filter(|witness| witness.has_identity_witness())
        {
            catalog.insert(name.clone(), witness.clone());
        }
    }
}

/// Back every identity-bearing retained filter witness whose name has no
/// entry in the filter authority catalog. A ceiling or filter name whose
/// source is still connecting or was removed, and the retained witness of a
/// name a handoff narrowed away, stay authorized by the identity they were
/// witnessed with. A name the catalog already holds keeps that entry, and
/// projection still matches each mounted tool's source against its witness.
fn extend_filter_authority_catalog_from_visibility_state(
    catalog: &mut std::collections::BTreeMap<ToolName, ToolVisibilityWitness>,
    visibility_state: &SessionToolVisibilityState,
) {
    for (name, witness) in &visibility_state.filter_witnesses {
        if catalog.contains_key(name.as_str()) || !witness.has_identity_witness() {
            continue;
        }
        catalog.insert(name.clone(), witness.clone());
    }
}

/// Keep each inherited-ceiling name of the target visibility state on its
/// retained identity witness, over the entry a same-name tool of another
/// source put in the catalog. The mounted tool definitions and the source
/// comparison are unchanged: an inherited allow still hides that tool, and
/// an inherited deny still applies only to the witnessed identity. Each later
/// boundary still finds every retained ceiling witness backed by the catalog
/// instead of failing the whole tool set closed. Names outside the inherited
/// ceiling (active and staged filter names) keep the catalog's entry.
fn pin_inherited_ceiling_witnesses(
    catalog: &mut std::collections::BTreeMap<ToolName, ToolVisibilityWitness>,
    visibility_state: &SessionToolVisibilityState,
) {
    let Some(ceiling_names) = visibility_state.inherited_base_filter.names() else {
        return;
    };
    for name in ceiling_names {
        if let Some(witness) = visibility_state
            .filter_witnesses
            .get(name.as_str())
            .filter(|witness| witness.has_identity_witness())
        {
            catalog.insert(name.clone(), witness.clone());
        }
    }
}

#[cfg(test)]
fn deferred_load_authority_map(
    authorities: &[DeferredToolLoadAuthority],
) -> Result<std::collections::BTreeMap<ToolName, ToolVisibilityWitness>, ToolScopeStageError> {
    let mut by_name = std::collections::BTreeMap::new();
    let mut invalid = Vec::new();

    for authority in authorities {
        match by_name.insert(authority.name.clone(), authority.witness.clone()) {
            Some(existing) if existing != authority.witness => invalid.push(authority.name.clone()),
            _ => {}
        }
    }

    if invalid.is_empty() {
        return Ok(by_name);
    }

    invalid.sort_unstable();
    invalid.dedup();
    Err(ToolScopeStageError::InvalidWitnesses { names: invalid })
}

fn durable_filter_names(state: &SessionToolVisibilityState) -> ToolNameSet {
    let mut names = ToolNameSet::new();
    for filter in [
        &state.inherited_base_filter,
        &state.active_filter,
        &state.staged_filter,
    ] {
        if let Some(filter_names) = filter.names() {
            names.extend(filter_names.iter().cloned());
        }
    }
    names
}

fn filter_witnesses_for_base_tools(
    base_tools: &Arc<[Arc<ToolDef>]>,
    filter: &ToolFilter,
) -> std::collections::BTreeMap<ToolName, ToolVisibilityWitness> {
    let mut witnesses = std::collections::BTreeMap::new();
    extend_filter_witnesses(base_tools, &mut witnesses, filter);
    witnesses
}

fn filter_witnesses_for_base_tools_or_existing(
    base_tools: &Arc<[Arc<ToolDef>]>,
    existing: &std::collections::BTreeMap<ToolName, ToolVisibilityWitness>,
    filter: &ToolFilter,
) -> std::collections::BTreeMap<ToolName, ToolVisibilityWitness> {
    let mut witnesses = filter_witnesses_for_base_tools(base_tools, filter);
    let Some(filter_names) = filter.names() else {
        return witnesses;
    };

    for name in filter_names {
        if witnesses.contains_key(name.as_str()) {
            continue;
        }
        if let Some(witness) = existing
            .get(name.as_str())
            .filter(|witness| witness.has_identity_witness())
        {
            witnesses.insert(name.clone(), witness.clone());
        }
    }
    witnesses
}

fn extend_filter_witnesses(
    base_tools: &Arc<[Arc<ToolDef>]>,
    witnesses: &mut std::collections::BTreeMap<ToolName, ToolVisibilityWitness>,
    filter: &ToolFilter,
) {
    let Some(filter_names) = filter.names() else {
        return;
    };

    for name in filter_names {
        if let Some(tool) = base_tools.iter().find(|tool| tool.name == name.as_str()) {
            let witness = filter_witness_for_tool(tool);
            if witness.has_identity_witness() {
                witnesses.insert(name.clone(), witness);
            }
        }
    }
}

fn filter_witness_for_tool(tool: &ToolDef) -> ToolVisibilityWitness {
    ToolVisibilityWitness {
        last_seen_provenance: tool.provenance.clone(),
    }
}

fn sorted_names(names: &ToolNameSet) -> Vec<ToolName> {
    let mut values = names.iter().cloned().collect::<Vec<_>>();
    values.sort_unstable();
    values
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::ToolScopeRevision;
    use super::{
        GeneratedToolVisibilityOwner, LocalToolVisibilityOwner, ToolFilter, ToolScope,
        ToolScopeApplyError, ToolScopeStageError, ToolVisibilityOwner,
    };
    use crate::session::{
        DeferredToolLoadAuthority, SessionToolVisibilityState, ToolVisibilityWitness,
    };
    use crate::types::{ToolDef, ToolName, ToolNameSet, ToolProvenance, ToolSourceKind};
    use std::collections::{BTreeMap, BTreeSet, HashSet};
    use std::sync::Arc;

    fn name_set(list: &[&str]) -> ToolNameSet {
        list.iter().map(|name| (*name).to_string()).collect()
    }

    #[test]
    fn narrowed_by_admits_only_what_both_filters_admit() {
        let all = ToolFilter::All;
        let allow = ToolFilter::Allow(name_set(&["a", "b"]));
        let deny = ToolFilter::Deny(name_set(&["b", "c"]));
        assert_eq!(all.narrowed_by(&allow), allow);
        assert_eq!(allow.narrowed_by(&all), allow);
        assert_eq!(
            allow.narrowed_by(&ToolFilter::Allow(name_set(&["b", "c"]))),
            ToolFilter::Allow(name_set(&["b"]))
        );
        assert_eq!(
            allow.narrowed_by(&deny),
            ToolFilter::Allow(name_set(&["a"]))
        );
        assert_eq!(
            deny.narrowed_by(&allow),
            ToolFilter::Allow(name_set(&["a"]))
        );
        assert_eq!(
            deny.narrowed_by(&ToolFilter::Deny(name_set(&["d"]))),
            ToolFilter::Deny(name_set(&["b", "c", "d"]))
        );
        // An empty allow-set is a deny-all ceiling, never "no restriction".
        let deny_all = ToolFilter::Allow(name_set(&[]));
        assert_eq!(deny_all.narrowed_by(&all), deny_all);
        assert_eq!(all.narrowed_by(&deny_all), deny_all);
        assert_eq!(deny_all.narrowed_by(&deny), deny_all);
    }

    fn set(names: &[&str]) -> ToolNameSet {
        names.iter().map(|name| (*name).to_string()).collect()
    }

    fn raw_set(names: &[&str]) -> HashSet<ToolName> {
        names.iter().map(|name| ToolName::from(*name)).collect()
    }

    fn tools(names: &[&str]) -> Arc<[Arc<ToolDef>]> {
        names
            .iter()
            .map(|name| {
                Arc::new(ToolDef {
                    audience: Default::default(),
                    name: (*name).into(),
                    description: format!("{name} tool"),
                    input_schema: serde_json::json!({ "type": "object" }),
                    provenance: Some(ToolProvenance {
                        kind: ToolSourceKind::Callback,
                        source_id: (*name).into(),
                        artifact: None,
                    }),
                })
            })
            .collect::<Vec<_>>()
            .into()
    }

    fn tool_with_provenance(name: &str, source_id: &str) -> Arc<ToolDef> {
        Arc::new(ToolDef {
            audience: Default::default(),
            name: name.into(),
            description: format!("{name} tool"),
            input_schema: serde_json::json!({ "type": "object" }),
            provenance: Some(ToolProvenance {
                kind: ToolSourceKind::Callback,
                source_id: source_id.into(),
                artifact: None,
            }),
        })
    }

    fn generated_visibility_owner_from<T>(owner: Arc<T>) -> GeneratedToolVisibilityOwner
    where
        T: ToolVisibilityOwner + 'static,
    {
        let owner: Arc<dyn ToolVisibilityOwner> = owner;
        GeneratedToolVisibilityOwner::from_generated_authority(owner)
    }

    #[cfg(feature = "workspace-tests")]
    fn generated_visibility_owner() -> GeneratedToolVisibilityOwner {
        generated_visibility_owner_from(Arc::new(super::GeneratedTestToolVisibilityOwner::new()))
    }

    #[cfg(feature = "workspace-tests")]
    fn scope_with_generated_visibility(base_tools: Arc<[Arc<ToolDef>]>) -> ToolScope {
        ToolScope::new_with_visibility_owner(
            base_tools,
            HashSet::new(),
            HashSet::new(),
            generated_visibility_owner(),
        )
        .expect("generated test visibility owner should accept initial catalog authority")
    }

    #[cfg(feature = "workspace-tests")]
    fn scope_with_generated_projection_names(
        base_tools: Arc<[Arc<ToolDef>]>,
        deferred_tool_names: HashSet<ToolName>,
    ) -> ToolScope {
        ToolScope::new_with_visibility_owner(
            base_tools,
            HashSet::new(),
            deferred_tool_names,
            generated_visibility_owner(),
        )
        .expect("generated test visibility owner should accept projection authority")
    }

    #[cfg(feature = "workspace-tests")]
    #[test]
    fn tool_audience_app_projection_obeys_filters_without_loading_model_tools() {
        let definitions: Arc<[Arc<ToolDef>]> = [
            ("model", crate::ToolAudience::Model),
            ("app", crate::ToolAudience::App),
            ("deferred_app", crate::ToolAudience::App),
            ("both", crate::ToolAudience::ModelAndApp),
            ("hidden", crate::ToolAudience::Hidden),
        ]
        .into_iter()
        .map(|(name, audience)| {
            Arc::new(
                ToolDef::new(name, name, serde_json::json!({}))
                    .with_audience(audience)
                    .with_provenance(ToolProvenance {
                        kind: ToolSourceKind::Callback,
                        source_id: name.into(),
                        artifact: None,
                    }),
            )
        })
        .collect::<Vec<_>>()
        .into();
        let scope = scope_with_generated_projection_names(definitions, raw_set(&["deferred_app"]));
        let before = scope.visibility_state().unwrap();
        assert_eq!(
            scope.host_visible_tool_names().unwrap(),
            vec![
                ToolName::from("model"),
                ToolName::from("app"),
                ToolName::from("deferred_app"),
                ToolName::from("both"),
                ToolName::from("hidden"),
            ]
        );
        assert_eq!(
            scope.visible_tool_names().unwrap(),
            BTreeSet::from(["both".into(), "model".into()])
        );
        assert_eq!(
            scope.app_visible_tool_names().unwrap(),
            vec![
                ToolName::from("app"),
                ToolName::from("deferred_app"),
                ToolName::from("both")
            ]
        );
        assert_eq!(
            scope.visibility_state().unwrap(),
            before,
            "app discovery cannot load tools or change revisions"
        );
        scope
            .set_base_filter(ToolFilter::Allow(set(&["app"])))
            .unwrap();
        assert_eq!(
            scope.app_visible_tool_names().unwrap(),
            vec![ToolName::from("app")]
        );
        assert!(scope.visible_tool_names().unwrap().is_empty());
        scope
            .handle()
            .set_turn_overlay(None, raw_set(&["app"]))
            .unwrap();
        assert!(scope.app_visible_tool_names().unwrap().is_empty());
        assert!(scope.host_visible_tool_names().unwrap().is_empty());
    }

    #[cfg(feature = "workspace-tests")]
    fn scope_with_generated_control_tool_names(
        base_tools: Arc<[Arc<ToolDef>]>,
        control_tool_names: HashSet<ToolName>,
    ) -> ToolScope {
        ToolScope::new_with_visibility_owner(
            base_tools,
            control_tool_names,
            HashSet::new(),
            generated_visibility_owner(),
        )
        .expect("generated test visibility owner should accept control authority")
    }

    struct VisibilityReadFailingOwner;

    impl ToolVisibilityOwner for VisibilityReadFailingOwner {
        fn visibility_state(&self) -> Result<SessionToolVisibilityState, ToolScopeApplyError> {
            Err(ToolScopeApplyError::Owner {
                message: "visibility read fixture failed".to_string(),
            })
        }

        fn replace_visibility_state(
            &self,
            _visibility_state: SessionToolVisibilityState,
        ) -> Result<(), ToolScopeApplyError> {
            Ok(())
        }

        fn stage_persistent_filter(
            &self,
            _filter: ToolFilter,
            _witnesses: BTreeMap<ToolName, ToolVisibilityWitness>,
        ) -> Result<ToolScopeRevision, ToolScopeStageError> {
            Err(ToolScopeStageError::Owner {
                message: "visibility read fixture failed".to_string(),
            })
        }

        fn stage_requested_deferred_names(
            &self,
            _names: BTreeSet<ToolName>,
        ) -> Result<ToolScopeRevision, ToolScopeStageError> {
            Err(ToolScopeStageError::Owner {
                message: "visibility read fixture failed".to_string(),
            })
        }

        fn request_deferred_tools(
            &self,
            _authorities: Vec<DeferredToolLoadAuthority>,
        ) -> Result<ToolScopeRevision, ToolScopeStageError> {
            Err(ToolScopeStageError::Owner {
                message: "visibility read fixture failed".to_string(),
            })
        }

        fn boundary_applied(&self) -> Result<SessionToolVisibilityState, ToolScopeApplyError> {
            Err(ToolScopeApplyError::Owner {
                message: "visibility read fixture failed".to_string(),
            })
        }
    }

    #[test]
    fn tool_filter_typed_names_keep_legacy_string_wire_shape() -> Result<(), String> {
        let filter = ToolFilter::Allow(set(&["read_file", "shell"]));
        let value = serde_json::to_value(&filter).unwrap();
        let names = value["Allow"]
            .as_array()
            .expect("tool filter names remain string array-shaped");
        assert_eq!(names.len(), 2);
        assert!(names.contains(&serde_json::json!("read_file")));
        assert!(names.contains(&serde_json::json!("shell")));

        let parsed: ToolFilter = serde_json::from_value(value).unwrap();
        match parsed {
            ToolFilter::Allow(names) => {
                assert!(names.contains("read_file"));
                assert!(names.contains("shell"));
            }
            other => return Err(format!("expected allow filter, got {other:?}")),
        }
        Ok(())
    }

    #[test]
    fn local_visibility_owner_is_read_only() {
        let owner = LocalToolVisibilityOwner::new();
        assert_eq!(
            owner.boundary_applied().unwrap(),
            SessionToolVisibilityState::default()
        );
        let staged =
            owner.stage_persistent_filter(ToolFilter::Deny(set(&["secret"])), BTreeMap::new());
        assert!(matches!(staged, Err(ToolScopeStageError::Owner { .. })));

        let replaced = owner.replace_visibility_state(SessionToolVisibilityState {
            active_filter: ToolFilter::Deny(set(&["secret"])),
            staged_filter: ToolFilter::Deny(set(&["secret"])),
            ..Default::default()
        });
        assert!(matches!(replaced, Err(ToolScopeApplyError::Owner { .. })));
    }

    #[test]
    fn local_tool_scope_cannot_authorize_or_stage_visibility() {
        let scope = ToolScope::new(tools(&["visible", "secret"]));
        let authorized = scope.authorized_visibility_state();
        assert!(matches!(authorized, Err(ToolScopeApplyError::Owner { .. })));

        let staged = scope
            .handle()
            .stage_external_filter(ToolFilter::Deny(set(&["secret"])));
        assert!(matches!(staged, Err(ToolScopeStageError::Owner { .. })));
    }

    #[cfg(feature = "workspace-tests")]
    #[test]
    fn stage_revision_is_monotonic() {
        let scope = scope_with_generated_visibility(tools(&["a", "b", "c"]));
        let handle = scope.handle();

        let first = handle
            .stage_external_filter(ToolFilter::Deny(set(&["a"])))
            .unwrap();
        let second = handle
            .stage_external_filter(ToolFilter::Allow(set(&["b", "c"])))
            .unwrap();

        assert!(second > first);
        assert_eq!(handle.staged_revision().unwrap(), second);
    }

    #[cfg(feature = "workspace-tests")]
    #[test]
    fn sticky_fallback_rebases_pending_staged_revision_after_new_active_commit() {
        let scope = scope_with_generated_visibility(tools(&[crate::VIEW_IMAGE_TOOL_NAME, "shell"]));
        let pending = scope
            .handle()
            .stage_external_filter(ToolFilter::Deny(set(&["shell"])))
            .expect("stage pending filter");
        assert_eq!(pending, ToolScopeRevision(1));

        let (plan, _) = scope
            .propose_sticky_model_fallback_visibility(ToolFilter::Deny(set(&[
                crate::VIEW_IMAGE_TOOL_NAME,
            ])))
            .expect("derive fallback visibility transaction");

        assert_eq!(plan.previous_state.active_revision, 0);
        assert_eq!(plan.previous_state.staged_revision, 1);
        assert_eq!(plan.next_state.active_revision, 2);
        assert_eq!(
            plan.next_state.staged_revision, 3,
            "pending staged intent must be rebased after the immediate fallback commit"
        );
        assert_eq!(
            plan.next_state.staged_filter,
            ToolFilter::Deny(set(&["shell"])),
            "rebasing must preserve pending staged intent"
        );
    }

    #[test]
    fn owner_visibility_read_failure_fails_closed_without_local_defaults() {
        let scope = ToolScope::new_with_visibility_owner(
            tools(&["visible", "deferred"]),
            HashSet::new(),
            raw_set(&["deferred"]),
            generated_visibility_owner_from(Arc::new(VisibilityReadFailingOwner)),
        )
        .expect("read-failing fixture should still accept initial catalog authority");

        let err = scope
            .visible_tools_result()
            .expect_err("owner read failures must stay explicit");
        assert!(
            err.to_string().contains("visibility read fixture failed"),
            "unexpected visibility error: {err}"
        );
        assert!(
            scope.visible_tools().is_empty(),
            "fallible visible_tools facade must close the projected tool set"
        );
        assert!(
            scope.visible_tool_names().is_err(),
            "dispatch prechecks must not synthesize names from local defaults"
        );
    }

    /// A visibility owner whose gated `deploy` a live grant keeps opening
    /// and the next boundary keeps closing: consecutive reads disagree.
    struct GrantFlippingOwner {
        reads: std::sync::atomic::AtomicUsize,
        open_on_next_read: std::sync::atomic::AtomicBool,
    }

    impl ToolVisibilityOwner for GrantFlippingOwner {
        fn visibility_state(&self) -> Result<SessionToolVisibilityState, ToolScopeApplyError> {
            self.reads.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            let open = self
                .open_on_next_read
                .fetch_xor(true, std::sync::atomic::Ordering::SeqCst);
            let deploy = BTreeSet::from([ToolName::from("deploy")]);
            Ok(SessionToolVisibilityState {
                tool_grant_open_names: if open {
                    deploy.clone()
                } else {
                    BTreeSet::new()
                },
                tool_grant_gated_names: deploy,
                ..SessionToolVisibilityState::default()
            })
        }

        fn replace_visibility_state(
            &self,
            _visibility_state: SessionToolVisibilityState,
        ) -> Result<(), ToolScopeApplyError> {
            Ok(())
        }

        fn stage_persistent_filter(
            &self,
            _filter: ToolFilter,
            _witnesses: BTreeMap<ToolName, ToolVisibilityWitness>,
        ) -> Result<ToolScopeRevision, ToolScopeStageError> {
            Err(ToolScopeStageError::Owner {
                message: "grant flipping fixture stages nothing".to_string(),
            })
        }

        fn stage_requested_deferred_names(
            &self,
            _names: BTreeSet<ToolName>,
        ) -> Result<ToolScopeRevision, ToolScopeStageError> {
            Err(ToolScopeStageError::Owner {
                message: "grant flipping fixture stages nothing".to_string(),
            })
        }

        fn request_deferred_tools(
            &self,
            _authorities: Vec<DeferredToolLoadAuthority>,
        ) -> Result<ToolScopeRevision, ToolScopeStageError> {
            Err(ToolScopeStageError::Owner {
                message: "grant flipping fixture stages nothing".to_string(),
            })
        }

        fn boundary_applied(&self) -> Result<SessionToolVisibilityState, ToolScopeApplyError> {
            self.visibility_state()
        }
    }

    /// The closed-gate view a parent's snapshot for an inheriting child uses
    /// comes from one read of the visibility state, so a grant that opens or
    /// closes a gated name between two reads can never leak it into the view.
    #[test]
    fn the_closed_gate_view_reads_the_visibility_state_once() {
        let owner = Arc::new(GrantFlippingOwner {
            reads: std::sync::atomic::AtomicUsize::new(0),
            open_on_next_read: std::sync::atomic::AtomicBool::new(true),
        });
        let scope = ToolScope::new_with_visibility_owner(
            tools(&["read_file", "deploy"]),
            HashSet::new(),
            HashSet::new(),
            generated_visibility_owner_from(Arc::clone(&owner)),
        )
        .expect("the fixture accepts the initial catalogs");

        for open_first in [true, false] {
            owner.reads.store(0, std::sync::atomic::Ordering::SeqCst);
            owner
                .open_on_next_read
                .store(open_first, std::sync::atomic::Ordering::SeqCst);
            let names: Vec<String> = scope
                .visible_tools_with_grant_gate_closed_result()
                .expect("the view reads")
                .iter()
                .map(|tool| tool.name.to_string())
                .collect();
            assert_eq!(
                names,
                ["read_file"],
                "the gated name stays out of the view (open on the first read: {open_first})"
            );
            assert_eq!(
                owner.reads.load(std::sync::atomic::Ordering::SeqCst),
                1,
                "one read of the visibility state (open on the first read: {open_first})"
            );
        }
    }

    #[cfg(feature = "workspace-tests")]
    #[test]
    fn stage_rejects_unknown_tools() {
        let scope = scope_with_generated_visibility(tools(&["known"]));
        let handle = scope.handle();

        let err = handle
            .stage_external_filter(ToolFilter::Allow(set(&["known", "missing"])))
            .unwrap_err();

        assert_eq!(
            err,
            ToolScopeStageError::UnknownTools {
                names: vec!["missing".into()],
            }
        );
    }

    #[cfg(feature = "workspace-tests")]
    #[test]
    fn control_tools_remain_visible_and_unfilterable() {
        let scope = scope_with_generated_control_tool_names(
            tools(&["visible", "tool_catalog_search"]),
            raw_set(&["tool_catalog_search"]),
        );
        let handle = scope.handle();

        let err = handle
            .stage_external_filter(ToolFilter::Deny(set(&["tool_catalog_search"])))
            .unwrap_err();
        assert_eq!(
            err,
            ToolScopeStageError::UnknownTools {
                names: vec!["tool_catalog_search".into()],
            }
        );

        handle
            .stage_external_filter(ToolFilter::Deny(set(&["visible"])))
            .unwrap();
        let applied = scope
            .apply_staged(tools(&["visible", "tool_catalog_search"]))
            .unwrap();

        assert_eq!(
            applied.visible_names,
            vec!["tool_catalog_search".to_string()],
            "control tools should remain visible even when the session plane is filtered out"
        );
    }

    #[cfg(feature = "workspace-tests")]
    #[test]
    fn deferred_tools_stay_hidden_until_requested_boundary_applies() {
        let visible = tools(&["visible"])[0].clone();
        let deferred = tool_with_provenance("deferred", "owner-a");
        let scope = scope_with_generated_projection_names(
            vec![Arc::clone(&visible), Arc::clone(&deferred)].into(),
            raw_set(&["deferred"]),
        );

        assert_eq!(
            scope.visible_tool_names().unwrap(),
            ["visible".into()].into_iter().collect(),
            "deferred tools should be hidden until requested"
        );

        scope
            .add_requested_deferred_authorities(&[crate::DeferredToolLoadAuthority::new(
                "deferred",
                crate::ToolVisibilityWitness {
                    last_seen_provenance: deferred.provenance.clone(),
                },
            )])
            .unwrap();

        assert_eq!(
            scope.visible_tool_names().unwrap(),
            ["visible".into()].into_iter().collect(),
            "staged requests should not publish deferred tools before the next boundary"
        );

        let applied = scope
            .apply_staged(vec![Arc::clone(&visible), Arc::clone(&deferred)].into())
            .unwrap();
        assert_eq!(
            applied.visible_names,
            vec!["visible".to_string(), "deferred".to_string()],
            "the next boundary should promote requested deferred tools into the visible set"
        );
    }

    /// The generated owner as an earlier build of a session leaves it: the
    /// session loaded the tool `deferred` of the source `owner-a` from the
    /// catalog and a boundary applied the load. The scope of that build is
    /// gone; the owner stays for the next build's scope.
    #[cfg(feature = "workspace-tests")]
    fn kept_owner_with_a_loaded_tool() -> Arc<super::GeneratedTestToolVisibilityOwner> {
        let owner = Arc::new(super::GeneratedTestToolVisibilityOwner::new());
        let deferred = tool_with_provenance("deferred", "owner-a");
        let base: Arc<[Arc<ToolDef>]> =
            vec![tools(&["visible"])[0].clone(), Arc::clone(&deferred)].into();
        let scope = ToolScope::new_with_visibility_owner(
            Arc::clone(&base),
            HashSet::new(),
            raw_set(&["deferred"]),
            generated_visibility_owner_from(Arc::clone(&owner)),
        )
        .expect("the first build installs its catalogs");
        scope
            .add_requested_deferred_authorities(&[crate::DeferredToolLoadAuthority::new(
                "deferred",
                crate::ToolVisibilityWitness {
                    last_seen_provenance: deferred.provenance.clone(),
                },
            )])
            .expect("the load is accepted");
        let applied = scope
            .apply_staged(base)
            .expect("the boundary applies the load");
        assert_eq!(
            applied.visible_names,
            vec!["visible".to_string(), "deferred".to_string()]
        );
        assert_eq!(loaded_names(&scope), BTreeSet::from(["deferred".into()]));
        owner
    }

    /// The names the scope's owner holds as loaded from the catalog.
    #[cfg(feature = "workspace-tests")]
    fn loaded_names(scope: &ToolScope) -> BTreeSet<ToolName> {
        scope
            .visibility_state()
            .expect("the owner's visibility state reads")
            .active_requested_deferred_names
    }

    /// A build on an owner that an earlier build of the session left in
    /// place is not refused for a tool the session loaded from the catalog
    /// when the new build holds that tool inline, so that no tool of it
    /// waits. The tool is offered, and the owner still holds the load.
    #[cfg(feature = "workspace-tests")]
    #[test]
    fn a_build_on_a_kept_owner_keeps_a_loaded_tool_that_the_build_holds_inline() {
        let owner = kept_owner_with_a_loaded_tool();
        let scope = ToolScope::new_with_visibility_owner(
            vec![
                tools(&["visible"])[0].clone(),
                tool_with_provenance("deferred", "owner-a"),
            ]
            .into(),
            HashSet::new(),
            HashSet::new(),
            generated_visibility_owner_from(Arc::clone(&owner)),
        )
        .expect("a build that holds the loaded tool inline is not refused");
        assert_eq!(
            scope.visible_tool_names().unwrap(),
            BTreeSet::from(["visible".into(), "deferred".into()])
        );
        assert_eq!(
            loaded_names(&scope),
            BTreeSet::from(["deferred".into()]),
            "the owner still holds the load"
        );
    }

    /// The same build is not refused when no tool of it carries the loaded
    /// name. Nothing is offered under that name, the owner keeps the load,
    /// and a later boundary that mounts the tool behind the catalog again
    /// offers it without a second load.
    #[cfg(feature = "workspace-tests")]
    #[test]
    fn a_build_on_a_kept_owner_keeps_a_loaded_tool_that_the_build_does_not_mount() {
        let owner = kept_owner_with_a_loaded_tool();
        let visible = tools(&["visible"])[0].clone();
        let scope = ToolScope::new_with_visibility_owner(
            vec![Arc::clone(&visible)].into(),
            HashSet::new(),
            HashSet::new(),
            generated_visibility_owner_from(Arc::clone(&owner)),
        )
        .expect("a build without the loaded tool is not refused");
        assert_eq!(
            scope.visible_tool_names().unwrap(),
            BTreeSet::from(["visible".into()]),
            "a name no tool of the build carries is not offered"
        );
        assert_eq!(
            loaded_names(&scope),
            BTreeSet::from(["deferred".into()]),
            "the owner still holds the load"
        );

        let current = scope.visibility_state().unwrap();
        let applied = scope
            .apply_staged_projection(
                vec![visible, tool_with_provenance("deferred", "owner-a")].into(),
                HashSet::new(),
                raw_set(&["deferred"]),
                &current,
            )
            .expect("the boundary that mounts the tool applies");
        assert_eq!(
            applied.visible_names,
            vec!["visible".to_string(), "deferred".to_string()],
            "the load still stands once the tool is mounted again"
        );
    }

    /// The first step of the same build is not refused when the build mounts
    /// a tool of another source under the loaded name. The load stays bound
    /// to the source it was witnessed with: the other source's tool waits
    /// behind the catalog and is not offered as loaded. The whole build, the
    /// restore included, is in [`builds_after_a_load`].
    #[cfg(feature = "workspace-tests")]
    #[test]
    fn a_build_on_a_kept_owner_does_not_bind_a_load_to_another_source() {
        let owner = kept_owner_with_a_loaded_tool();
        let scope = ToolScope::new_with_visibility_owner(
            vec![
                tools(&["visible"])[0].clone(),
                tool_with_provenance("deferred", "owner-b"),
            ]
            .into(),
            HashSet::new(),
            raw_set(&["deferred"]),
            generated_visibility_owner_from(Arc::clone(&owner)),
        )
        .expect("a build with a same-name tool of another source is not refused");
        assert_eq!(
            scope.visible_tool_names().unwrap(),
            BTreeSet::from(["visible".into()]),
            "another source's tool does not take over the load"
        );
        let state = scope.visibility_state().unwrap();
        assert_eq!(
            state
                .requested_witnesses
                .get("deferred")
                .and_then(|witness| witness.last_seen_provenance.as_ref())
                .map(|provenance| provenance.source_id.to_string()),
            Some("owner-a".to_string()),
            "the load keeps the identity it was witnessed with"
        );
    }

    /// A build on a kept owner is not refused for a filter the session holds
    /// either, when no tool of the build carries a name of that filter. The
    /// filter stays as the owner holds it.
    #[cfg(feature = "workspace-tests")]
    #[test]
    fn a_build_on_a_kept_owner_keeps_a_filter_whose_tool_the_build_does_not_mount() {
        let owner = Arc::new(super::GeneratedTestToolVisibilityOwner::new());
        let base = tools(&["kept", "gone"]);
        let scope = ToolScope::new_with_visibility_owner(
            Arc::clone(&base),
            HashSet::new(),
            HashSet::new(),
            generated_visibility_owner_from(Arc::clone(&owner)),
        )
        .expect("the first build installs its catalogs");
        scope
            .handle()
            .stage_external_filter(ToolFilter::Deny(set(&["gone"])))
            .expect("the filter is staged");
        scope.apply_staged(base).expect("the boundary applies it");
        assert_eq!(
            scope.visibility_state().unwrap().active_filter,
            ToolFilter::Deny(set(&["gone"]))
        );
        drop(scope);

        let rebuilt = ToolScope::new_with_visibility_owner(
            tools(&["kept"]),
            HashSet::new(),
            HashSet::new(),
            generated_visibility_owner_from(Arc::clone(&owner)),
        )
        .expect("a build without the filtered tool is not refused");
        assert_eq!(
            rebuilt.visible_tool_names().unwrap(),
            BTreeSet::from(["kept".into()])
        );
        assert_eq!(
            rebuilt.visibility_state().unwrap().active_filter,
            ToolFilter::Deny(set(&["gone"])),
            "the owner still holds the filter"
        );
    }

    /// Nor is it refused for an inherited ceiling the session holds, when no
    /// tool of the build carries a name of that ceiling. The ceiling stays,
    /// with the identity each name was witnessed with.
    #[cfg(feature = "workspace-tests")]
    #[test]
    fn a_build_on_a_kept_owner_keeps_a_ceiling_whose_tool_the_build_does_not_mount() {
        let owner = Arc::new(super::GeneratedTestToolVisibilityOwner::new());
        let ceiling = ToolFilter::Allow(set(&["kept", "gone"]));
        let scope = ToolScope::new_with_visibility_owner(
            tools(&["kept", "gone"]),
            HashSet::new(),
            HashSet::new(),
            generated_visibility_owner_from(Arc::clone(&owner)),
        )
        .expect("the first build installs its catalogs");
        scope
            .set_base_filter(ceiling.clone())
            .expect("the ceiling is set");
        let witnessed = scope.visibility_state().unwrap().filter_witnesses;
        assert!(witnessed.contains_key("gone"));
        drop(scope);

        let rebuilt = ToolScope::new_with_visibility_owner(
            tools(&["kept"]),
            HashSet::new(),
            HashSet::new(),
            generated_visibility_owner_from(Arc::clone(&owner)),
        )
        .expect("a build without a tool of the ceiling is not refused");
        assert_eq!(
            rebuilt.visible_tool_names().unwrap(),
            BTreeSet::from(["kept".into()])
        );
        let state = rebuilt.visibility_state().unwrap();
        assert_eq!(state.inherited_base_filter, ceiling);
        assert_eq!(
            state.filter_witnesses, witnessed,
            "the ceiling keeps the identities it was witnessed with"
        );
    }

    /// One form a build of the session can take for the name `deferred`,
    /// which the session loaded from the source `owner-a`: the tools the
    /// build mounts, the names of them that wait behind the catalog, and what
    /// the visibility state the session stored holds (the state the load
    /// left, changed by `stored`).
    #[cfg(feature = "workspace-tests")]
    struct BuildAfterALoad {
        case: &'static str,
        tools: Arc<[Arc<ToolDef>]>,
        waiting: HashSet<ToolName>,
        stored: fn(&mut SessionToolVisibilityState),
    }

    /// What a build left for the name `deferred`: the tools the scope offers
    /// (the name with the description of the tool that is offered under it),
    /// the source the owner's load of the name is bound to (`None` when the
    /// owner holds no load of it), and what a load of the tool the build
    /// mounts under the name meets.
    #[cfg(feature = "workspace-tests")]
    #[derive(Debug, PartialEq, Eq)]
    struct AfterABuild {
        offered: Vec<String>,
        loaded_from: Option<String>,
        load_of_the_mounted_tool: &'static str,
    }

    /// Reads [`AfterABuild`] from a scope over `tools`. The load of the
    /// mounted tool is asked for as the catalog control tool asks for it,
    /// with the witness of the tool the build mounts, and a boundary follows.
    /// A refused load is asked for once more after that boundary.
    #[cfg(feature = "workspace-tests")]
    fn after_a_build(
        scope: &ToolScope,
        tools: &Arc<[Arc<ToolDef>]>,
        waiting: &HashSet<ToolName>,
    ) -> AfterABuild {
        let mut offered = scope
            .visible_tools_result()
            .expect("the visible tools read")
            .iter()
            .map(|tool| {
                if tool.name == "deferred" {
                    format!("deferred: {}", tool.description)
                } else {
                    tool.name.to_string()
                }
            })
            .collect::<Vec<_>>();
        offered.sort();
        let state = scope
            .visibility_state()
            .expect("the owner's visibility state reads");
        let loaded_from = state
            .active_requested_deferred_names
            .iter()
            .any(|name| *name == "deferred")
            .then(|| {
                state
                    .requested_witnesses
                    .get("deferred")
                    .and_then(|witness| witness.last_seen_provenance.as_ref())
                    .map_or_else(
                        || "no source".to_string(),
                        |provenance| provenance.source_id.to_string(),
                    )
            });
        let load_of_the_mounted_tool = match tools.iter().find(|tool| tool.name == "deferred") {
            None => "not mounted",
            Some(_) if !waiting.contains(&ToolName::from("deferred")) => "inline",
            Some(mounted) => {
                let accepted = || {
                    let asked = scope.add_requested_deferred_authorities(&[
                        crate::DeferredToolLoadAuthority::new(
                            "deferred",
                            crate::ToolVisibilityWitness {
                                last_seen_provenance: mounted.provenance.clone(),
                            },
                        ),
                    ]);
                    match asked {
                        Ok(_) => true,
                        Err(refusal) => {
                            assert!(
                                refusal.to_string().contains("RequestDeferredTools"),
                                "a refused load is refused by the generated authority: {refusal}"
                            );
                            false
                        }
                    }
                };
                let a_boundary_offers_it = || {
                    scope
                        .apply_staged(Arc::clone(tools))
                        .expect("a boundary after the build applies")
                        .visible_names
                        .iter()
                        .any(|name| *name == "deferred")
                };
                match (accepted(), a_boundary_offers_it()) {
                    (true, true) => "accepted, offered",
                    (true, false) => "accepted, not offered",
                    (false, true) => "refused, yet offered",
                    (false, false) => match (accepted(), a_boundary_offers_it()) {
                        (true, true) => "refused until a boundary, then accepted and offered",
                        (true, false) => "refused until a boundary, then accepted, not offered",
                        (false, true) => "refused twice, yet offered",
                        (false, false) => "refused, also after a boundary",
                    },
                }
            }
        };
        AfterABuild {
            offered,
            loaded_from,
            load_of_the_mounted_tool,
        }
    }

    /// A whole build of a persisted session on `owner`, as the agent builder
    /// runs it: the first step, then the restore of the visibility state the
    /// session stored. Answers what the build left, or the step that refused
    /// with the transition that refused it.
    #[cfg(feature = "workspace-tests")]
    fn whole_build(
        owner: &Arc<super::GeneratedTestToolVisibilityOwner>,
        stored: &SessionToolVisibilityState,
        tools: &Arc<[Arc<ToolDef>]>,
        waiting: &HashSet<ToolName>,
    ) -> Result<AfterABuild, String> {
        fn refused(step: &str, refusal: &dyn std::fmt::Display) -> String {
            let text = refusal.to_string();
            [
                "ReplaceDeferredToolAuthorityCatalog",
                "ReplaceFilterToolAuthorityCatalog",
                "ReplaceVisibilityState",
            ]
            .into_iter()
            .find(|transition| text.contains(*transition))
            .map_or_else(
                || format!("{step}: {text}"),
                |transition| format!("{step}: {transition} refused"),
            )
        }
        let scope = ToolScope::new_with_visibility_owner(
            Arc::clone(tools),
            HashSet::new(),
            waiting.clone(),
            generated_visibility_owner_from(Arc::clone(owner)),
        )
        .map_err(|refusal| refused("first step", &refusal))?;
        scope
            .set_visibility_state(stored.clone())
            .map_err(|refusal| refused("restore", &refusal))?;
        Ok(after_a_build(&scope, tools, waiting))
    }

    /// The forms a build after a load is checked in, each with what it must
    /// leave, on the owner the load was made on (`kept`) or on a new owner at
    /// a cold start.
    ///
    /// The loaded tool is offered where the build mounts it from the source
    /// it was loaded from, as that build defines it, unless a filter of the
    /// stored state hides it. A tool of the build that does not wait is
    /// offered as any tool that does not wait, whatever its source. Nothing
    /// is offered under the name where no tool carries it.
    ///
    /// Where a tool of another source waits under the name beside a load of
    /// it, the two owners differ. The owner the load was made on holds the
    /// load itself, and its state comes before the build's tools: the build
    /// is not refused, that tool is never the loaded one, the load stays
    /// bound to its first source, and a load of that tool is refused for as
    /// long as the owner holds the first one. A new owner holds nothing, so
    /// the stored load is held against the tool the build mounts, and the
    /// restore is refused as it was: a stored session does not outrank the
    /// mounted tools.
    ///
    /// A restore replaces the owner's state with the stored one. Where the
    /// stored state holds no load, the owner holds none after the build, and
    /// a tool of another source can be loaded: at once on a new owner, after
    /// one boundary on a kept one, whose deferred catalog names the first
    /// source until a boundary refreshes it. A boundary precedes every call
    /// of the model.
    #[cfg(feature = "workspace-tests")]
    fn builds_after_a_load(kept: bool) -> Vec<(BuildAfterALoad, Result<AfterABuild, String>)> {
        fn witness_of(tool: &ToolDef) -> crate::ToolVisibilityWitness {
            crate::ToolVisibilityWitness {
                last_seen_provenance: tool.provenance.clone(),
            }
        }
        fn as_the_load_left_it(_: &mut SessionToolVisibilityState) {}
        fn policy_denies_the_name(state: &mut SessionToolVisibilityState) {
            state.policy_base_filter = ToolFilter::Deny(set(&["deferred"]));
        }
        fn ceiling_without_the_name(state: &mut SessionToolVisibilityState) {
            state.inherited_base_filter = ToolFilter::Allow(set(&["visible"]));
            state
                .filter_witnesses
                .insert("visible".into(), witness_of(&tools(&["visible"])[0]));
        }
        fn without_the_load(state: &mut SessionToolVisibilityState) {
            state.active_requested_deferred_names.clear();
            state.staged_requested_deferred_names.clear();
            state.requested_witnesses.clear();
        }
        // The ceiling a fork child holds: its source's visible set, each name
        // with the witness of the tool the source saw.
        fn ceiling_of_a_fork_source(state: &mut SessionToolVisibilityState) {
            state.inherited_base_filter = ToolFilter::Allow(set(&["visible", "deferred"]));
            state
                .filter_witnesses
                .insert("visible".into(), witness_of(&tools(&["visible"])[0]));
            state.filter_witnesses.insert(
                "deferred".into(),
                witness_of(&tool_with_provenance("deferred", "owner-a")),
            );
        }
        fn fork_child_without_a_load(state: &mut SessionToolVisibilityState) {
            without_the_load(state);
            ceiling_of_a_fork_source(state);
        }

        let visible = || tools(&["visible"])[0].clone();
        let same_source = || tool_with_provenance("deferred", "owner-a");
        let another_source = || {
            let mut def = (*tool_with_provenance("deferred", "owner-b")).clone();
            def.description = "deferred tool of another source".to_string();
            Arc::new(def)
        };
        // The source the tool was loaded from still mounts the name, with
        // another description, another schema and an artifact it had not
        // named: nothing a visibility witness holds.
        let changed_entry = {
            let mut def = (*same_source()).clone();
            def.description = "deferred tool, second edition".to_string();
            def.input_schema = serde_json::json!({
                "type": "object",
                "properties": { "depth": { "type": "integer" } }
            });
            def.provenance = def.provenance.map(|provenance| {
                provenance.with_artifact(
                    crate::types::ToolArtifactRef::new("ext.deferred", "sha256:bb").unwrap(),
                )
            });
            Arc::new(def)
        };
        // The same with the artifact alone changed: a witness is bound to
        // the source, and the artifact is attribution.
        let another_artifact = {
            let mut def = (*same_source()).clone();
            def.provenance = def.provenance.map(|provenance| {
                provenance.with_artifact(
                    crate::types::ToolArtifactRef::new("ext.deferred", "sha256:cc").unwrap(),
                )
            });
            Arc::new(def)
        };
        let waits = || raw_set(&["deferred"]);
        let form =
            |case: &'static str,
             tools: Vec<Arc<ToolDef>>,
             waiting: HashSet<ToolName>,
             stored: fn(&mut SessionToolVisibilityState)| BuildAfterALoad {
                case,
                tools: tools.into(),
                waiting,
                stored,
            };
        let left = |offered: &[&str], loaded_from: Option<&str>, load: &'static str| {
            Ok(AfterABuild {
                offered: offered.iter().map(|name| (*name).to_string()).collect(),
                loaded_from: loaded_from.map(str::to_string),
                load_of_the_mounted_tool: load,
            })
        };
        let first = Some("owner-a");
        let loaded = ["deferred: deferred tool", "visible"];
        // A tool of another source waits beside a load of the name: kept and
        // never the loaded one on the owner that holds the load, refused at
        // the restore on a new owner.
        let beside_a_load = || {
            if kept {
                left(&["visible"], first, "refused, also after a boundary")
            } else {
                Err("restore: ReplaceVisibilityState refused".to_string())
            }
        };

        let mut forms = vec![
            (
                form(
                    "waits, same source",
                    vec![visible(), same_source()],
                    waits(),
                    as_the_load_left_it,
                ),
                left(&loaded, first, "accepted, offered"),
            ),
            (
                form(
                    "waits, same source, changed entry",
                    vec![visible(), changed_entry],
                    waits(),
                    as_the_load_left_it,
                ),
                left(
                    &["deferred: deferred tool, second edition", "visible"],
                    first,
                    "accepted, offered",
                ),
            ),
            (
                form(
                    "waits, same source, another artifact",
                    vec![visible(), another_artifact],
                    waits(),
                    as_the_load_left_it,
                ),
                left(&loaded, first, "accepted, offered"),
            ),
            (
                form(
                    "inline, same source",
                    vec![visible(), same_source()],
                    HashSet::new(),
                    as_the_load_left_it,
                ),
                left(&loaded, first, "inline"),
            ),
            (
                form(
                    "pinned, another tool waits",
                    vec![
                        visible(),
                        same_source(),
                        tool_with_provenance("other", "owner-a"),
                    ],
                    raw_set(&["other"]),
                    as_the_load_left_it,
                ),
                left(&loaded, first, "inline"),
            ),
            (
                form(
                    "not mounted",
                    vec![visible()],
                    HashSet::new(),
                    as_the_load_left_it,
                ),
                left(&["visible"], first, "not mounted"),
            ),
            (
                form(
                    "waits, another source",
                    vec![visible(), another_source()],
                    waits(),
                    as_the_load_left_it,
                ),
                beside_a_load(),
            ),
            (
                form(
                    "inline, another source",
                    vec![visible(), another_source()],
                    HashSet::new(),
                    as_the_load_left_it,
                ),
                left(
                    &["deferred: deferred tool of another source", "visible"],
                    first,
                    "inline",
                ),
            ),
            (
                form(
                    "policy denies the name; waits, same source",
                    vec![visible(), same_source()],
                    waits(),
                    policy_denies_the_name,
                ),
                left(&["visible"], first, "accepted, not offered"),
            ),
            (
                form(
                    "policy denies the name; waits, another source",
                    vec![visible(), another_source()],
                    waits(),
                    policy_denies_the_name,
                ),
                beside_a_load(),
            ),
            (
                form(
                    "ceiling without the name; waits, same source",
                    vec![visible(), same_source()],
                    waits(),
                    ceiling_without_the_name,
                ),
                left(&["visible"], first, "accepted, not offered"),
            ),
            (
                form(
                    "ceiling without the name; waits, another source",
                    vec![visible(), another_source()],
                    waits(),
                    ceiling_without_the_name,
                ),
                beside_a_load(),
            ),
            (
                form(
                    "stored without the load; waits, another source",
                    vec![visible(), another_source()],
                    waits(),
                    without_the_load,
                ),
                left(
                    &["visible"],
                    None,
                    if kept {
                        "refused until a boundary, then accepted and offered"
                    } else {
                        "accepted, offered"
                    },
                ),
            ),
        ];
        if !kept {
            // A fork child starts on an owner of its own.
            forms.push((
                form(
                    "fork child, its source's ceiling, no load; waits, another source",
                    vec![visible(), another_source()],
                    waits(),
                    fork_child_without_a_load,
                ),
                left(&["visible"], None, "accepted, not offered"),
            ));
            forms.push((
                form(
                    "fork child, its source's ceiling and its load; waits, another source",
                    vec![visible(), another_source()],
                    waits(),
                    ceiling_of_a_fork_source,
                ),
                beside_a_load(),
            ));
        }
        forms
    }

    /// Runs every form of [`builds_after_a_load`] as a whole build and names
    /// the forms whose outcome is not the one the table gives.
    #[cfg(feature = "workspace-tests")]
    fn builds_after_a_load_that_differ(kept: bool) -> Vec<String> {
        builds_after_a_load(kept)
            .into_iter()
            .filter_map(|(form, expected)| {
                let earlier = kept_owner_with_a_loaded_tool();
                let mut stored = earlier
                    .visibility_state()
                    .expect("the state the load left reads");
                (form.stored)(&mut stored);
                let owner = if kept {
                    earlier
                } else {
                    Arc::new(super::GeneratedTestToolVisibilityOwner::new())
                };
                let left = whole_build(&owner, &stored, &form.tools, &form.waiting);
                (left != expected).then(|| format!("`{}`: {left:?}, not {expected:?}", form.case))
            })
            .collect()
    }

    /// A whole build on the owner the load was made on, the restore of the
    /// stored state included, is refused for no form the loaded name can take
    /// in the new build, and leaves what [`builds_after_a_load`] says.
    #[cfg(feature = "workspace-tests")]
    #[test]
    fn a_whole_build_on_a_kept_owner_is_refused_for_no_form_of_a_loaded_name() {
        let differing = builds_after_a_load_that_differ(true);
        assert!(
            differing.is_empty(),
            "{} forms differ on a kept owner:\n{}",
            differing.len(),
            differing.join("\n")
        );
    }

    /// The same builds at a cold start: a new owner, and the state the
    /// session stored when it had loaded the tool. One kind of build is
    /// refused, as it was: a tool of another source waits under the name
    /// beside the stored load. The table states it as the restore's refusal.
    #[cfg(feature = "workspace-tests")]
    #[test]
    fn a_whole_build_at_a_cold_start_is_refused_only_beside_a_waiting_tool_of_another_source() {
        let differing = builds_after_a_load_that_differ(false);
        assert!(
            differing.is_empty(),
            "{} forms differ at a cold start:\n{}",
            differing.len(),
            differing.join("\n")
        );
    }

    /// What a build on the owner that holds a load is given is what a
    /// boundary already gives a session that is not built again. When
    /// another source takes the name of a loaded tool at a boundary, the
    /// boundary applies, the other source's tool is not offered, the load
    /// stays bound to its first source, and a load of the other source's
    /// tool is refused, also after one more boundary.
    #[cfg(feature = "workspace-tests")]
    #[test]
    fn a_boundary_at_which_another_source_takes_a_loaded_name_keeps_the_load_on_its_first_source() {
        let owner = kept_owner_with_a_loaded_tool();
        let visible = tools(&["visible"])[0].clone();
        let scope = ToolScope::new_with_visibility_owner(
            vec![
                Arc::clone(&visible),
                tool_with_provenance("deferred", "owner-a"),
            ]
            .into(),
            HashSet::new(),
            raw_set(&["deferred"]),
            generated_visibility_owner_from(Arc::clone(&owner)),
        )
        .expect("the same build on the kept owner");
        let moved: Arc<[Arc<ToolDef>]> =
            vec![visible, tool_with_provenance("deferred", "owner-b")].into();
        let waiting = raw_set(&["deferred"]);
        let current = scope.visibility_state().unwrap();
        let applied = scope
            .apply_staged_projection(
                Arc::clone(&moved),
                HashSet::new(),
                waiting.clone(),
                &current,
            )
            .expect("the boundary at which the other source takes the name applies");
        assert_eq!(applied.visible_names, vec!["visible".to_string()]);
        assert_eq!(
            after_a_build(&scope, &moved, &waiting),
            AfterABuild {
                offered: vec!["visible".to_string()],
                loaded_from: Some("owner-a".to_string()),
                load_of_the_mounted_tool: "refused, also after a boundary",
            }
        );
    }

    /// A PIN of what a restore refuses whatever its order: the owner holds a
    /// load of the name from one source and the stored state holds a load of
    /// the same name from another. No catalog backs both witnesses, and
    /// neither load is bound to the other's source: the restore is refused,
    /// whichever of the two sources the build mounts, and the owner keeps
    /// the load it had.
    #[cfg(feature = "workspace-tests")]
    #[test]
    fn a_restore_is_refused_when_the_owner_and_the_stored_state_hold_a_name_from_two_sources() {
        for mounted in ["owner-a", "owner-b"] {
            let owner = kept_owner_with_a_loaded_tool();
            let mut stored = owner.visibility_state().unwrap();
            stored.requested_witnesses.insert(
                "deferred".into(),
                crate::ToolVisibilityWitness {
                    last_seen_provenance: tool_with_provenance("deferred", "owner-b")
                        .provenance
                        .clone(),
                },
            );
            let mounted_tools: Arc<[Arc<ToolDef>]> = vec![
                tools(&["visible"])[0].clone(),
                tool_with_provenance("deferred", mounted),
            ]
            .into();
            let refusal = whole_build(&owner, &stored, &mounted_tools, &raw_set(&["deferred"]))
                .expect_err("a restore of a load of the same name from another source is refused");
            assert!(
                refusal.starts_with("restore: "),
                "the build mounts {mounted}: the restore is the step that refuses: {refusal}"
            );
            let state = owner.visibility_state().unwrap();
            assert_eq!(
                state.active_requested_deferred_names,
                BTreeSet::from(["deferred".into()]),
                "the build mounts {mounted}: the owner keeps its load"
            );
            assert_eq!(
                state
                    .requested_witnesses
                    .get("deferred")
                    .and_then(|witness| witness.last_seen_provenance.as_ref())
                    .map(|provenance| provenance.source_id.to_string()),
                Some("owner-a".to_string()),
                "the build mounts {mounted}: the load keeps its source"
            );
        }
    }

    /// On the owner a load was made on, a same-name tool of another source is
    /// never the loaded one: it is not offered after the build or after a
    /// later boundary, the load still names its first source, and the session
    /// cannot load the other source's tool, before that boundary or after it.
    /// The name stays with its first source for as long as the owner holds
    /// the load. (At a cold start that build is refused: the table of
    /// [`builds_after_a_load`] holds it.)
    #[cfg(feature = "workspace-tests")]
    #[test]
    fn a_kept_load_shadows_a_same_name_tool_of_another_source() {
        let owner = kept_owner_with_a_loaded_tool();
        let stored = owner.visibility_state().unwrap();
        let other = tool_with_provenance("deferred", "owner-b");
        let base: Arc<[Arc<ToolDef>]> =
            vec![tools(&["visible"])[0].clone(), Arc::clone(&other)].into();
        let scope = ToolScope::new_with_visibility_owner(
            Arc::clone(&base),
            HashSet::new(),
            raw_set(&["deferred"]),
            generated_visibility_owner_from(Arc::clone(&owner)),
        )
        .expect("the first step is not refused");
        scope
            .set_visibility_state(stored)
            .expect("the restore is not refused");
        assert_eq!(
            scope.visible_tool_names().unwrap(),
            BTreeSet::from(["visible".into()]),
            "the other source's tool is not offered"
        );
        let first_source = |scope: &ToolScope| {
            scope
                .visibility_state()
                .unwrap()
                .requested_witnesses
                .get("deferred")
                .and_then(|witness| witness.last_seen_provenance.as_ref())
                .map(|provenance| provenance.source_id.to_string())
        };
        assert_eq!(
            first_source(&scope),
            Some("owner-a".to_string()),
            "the load names the source it was witnessed with"
        );

        let load_of_the_other_source = || {
            scope
                .add_requested_deferred_authorities(&[crate::DeferredToolLoadAuthority::new(
                    "deferred",
                    crate::ToolVisibilityWitness {
                        last_seen_provenance: other.provenance.clone(),
                    },
                )])
                .expect_err("the session cannot load the other source's tool")
                .to_string()
        };
        let refused = load_of_the_other_source();
        assert!(
            refused.contains("RequestDeferredTools"),
            "the refusal is the generated authority's: {refused}"
        );
        let applied = scope.apply_staged(base).expect("a later boundary applies");
        assert_eq!(
            applied.visible_names,
            vec!["visible".to_string()],
            "a later boundary does not offer it either"
        );
        assert_eq!(first_source(&scope), Some("owner-a".to_string()));
        let refused_again = load_of_the_other_source();
        assert!(
            refused_again.contains("RequestDeferredTools"),
            "the load is refused after that boundary too: {refused_again}"
        );
    }

    /// A PIN of what a restore does with a deny, which the restore's deferred
    /// catalog order does not touch: the filter catalog is still built from
    /// the build's tools first. A deny is bound to the source it was
    /// witnessed with. Restored beside the tool of that source it hides the
    /// tool; restored beside a same-name tool of another source the restore
    /// is refused, on the owner the deny was made on and on a new one, as it
    /// was before this row was written. It never hides the other source's
    /// tool and never shows the denied one.
    #[cfg(feature = "workspace-tests")]
    #[test]
    fn a_restore_keeps_a_deny_on_the_source_it_was_witnessed_with() {
        let denied = tool_with_provenance("a", "owner-a");
        let other = tool_with_provenance("a", "owner-b");
        let visible = tool_with_provenance("b", "owner-b");
        let with_a_deny = || {
            let owner = Arc::new(super::GeneratedTestToolVisibilityOwner::new());
            let earlier: Arc<[Arc<ToolDef>]> =
                vec![Arc::clone(&denied), Arc::clone(&visible)].into();
            let scope = ToolScope::new_with_visibility_owner(
                Arc::clone(&earlier),
                HashSet::new(),
                HashSet::new(),
                generated_visibility_owner_from(Arc::clone(&owner)),
            )
            .unwrap();
            scope
                .handle()
                .stage_external_filter(ToolFilter::Deny(set(&["a"])))
                .unwrap();
            scope.apply_staged(earlier).unwrap();
            let stored = scope.visibility_state().unwrap();
            (owner, stored)
        };
        let restored = |owner: Arc<super::GeneratedTestToolVisibilityOwner>,
                        stored: SessionToolVisibilityState,
                        mounted: Vec<Arc<ToolDef>>|
         -> Result<Vec<String>, String> {
            let scope = ToolScope::new_with_visibility_owner(
                mounted.into(),
                HashSet::new(),
                HashSet::new(),
                generated_visibility_owner_from(owner),
            )
            .map_err(|err| format!("first step: {err}"))?;
            scope.set_visibility_state(stored).map_err(|err| {
                if err.to_string().contains("ReplaceVisibilityState") {
                    "restore: ReplaceVisibilityState refused".to_string()
                } else {
                    format!("restore: {err}")
                }
            })?;
            let mut names = scope
                .visible_tools_result()
                .map_err(|err| format!("read: {err}"))?
                .iter()
                .map(|tool| tool.name.to_string())
                .collect::<Vec<_>>();
            names.sort();
            Ok(names)
        };
        let mut table = Vec::new();
        for (case, mounted) in [
            (
                "same source",
                vec![Arc::clone(&denied), Arc::clone(&visible)],
            ),
            (
                "another source",
                vec![Arc::clone(&other), Arc::clone(&visible)],
            ),
        ] {
            let (owner, stored) = with_a_deny();
            table.push((
                format!("kept owner, {case}"),
                restored(owner, stored, mounted.clone()),
            ));
            let (_, stored) = with_a_deny();
            let fresh = Arc::new(super::GeneratedTestToolVisibilityOwner::new());
            table.push((
                format!("new owner, {case}"),
                restored(fresh, stored, mounted),
            ));
        }
        let hidden = || Ok(vec!["b".to_string()]);
        let refused = || Err("restore: ReplaceVisibilityState refused".to_string());
        assert_eq!(
            table,
            vec![
                ("kept owner, same source".to_string(), hidden()),
                ("new owner, same source".to_string(), hidden()),
                ("kept owner, another source".to_string(), refused()),
                ("new owner, another source".to_string(), refused()),
            ]
        );
    }

    /// The grant gate's layer: a gated name is hidden while its gate is
    /// closed, reappears once a live grant opens it, and hides again when a
    /// boundary's open set drops it. A new gate closes every open name, and
    /// an ungated name never opens.
    #[cfg(feature = "workspace-tests")]
    #[test]
    fn closed_gated_names_are_hidden_and_opened_names_reappear() {
        let scope = scope_with_generated_visibility(tools(&["read_file", "shell", "shell_jobs"]));
        let gated = BTreeSet::from([ToolName::from("shell"), ToolName::from("shell_jobs")]);
        scope
            .replace_tool_grant_gate(crate::tool_grant::InstalledToolGrantGate::names(
                gated.clone(),
            ))
            .unwrap();
        assert_eq!(
            scope.visible_tool_names().unwrap(),
            BTreeSet::from(["read_file".into()]),
            "every gated name starts closed"
        );
        assert_eq!(
            scope.visibility_state().unwrap().tool_grant_gated_names,
            gated
        );

        scope
            .apply_tool_grant_open_set(BTreeSet::from(["shell".into()]))
            .unwrap();
        assert_eq!(
            scope.visible_tool_names().unwrap(),
            BTreeSet::from(["read_file".into(), "shell".into()]),
            "the opened name reappears and the other gated name stays hidden"
        );
        assert_eq!(
            scope.tool_grant_open_names().unwrap(),
            BTreeSet::from(["shell".into()])
        );

        // The open set is the boundary's whole adjudication: one that finds
        // no live grant closes the name again.
        scope.apply_tool_grant_open_set(BTreeSet::new()).unwrap();
        assert_eq!(
            scope.visible_tool_names().unwrap(),
            BTreeSet::from(["read_file".into()])
        );

        // A new build's gate closes every open name, the regated ones too.
        scope.apply_tool_grant_open_set(gated.clone()).unwrap();
        assert_eq!(scope.visible_tool_names().unwrap().len(), 3);
        scope
            .replace_tool_grant_gate(crate::tool_grant::InstalledToolGrantGate::names(gated))
            .unwrap();
        assert_eq!(
            scope.visible_tool_names().unwrap(),
            BTreeSet::from(["read_file".into()]),
            "a replaced gate starts closed"
        );

        // An ungated name never opens: the generated owner refuses the set,
        // and the gate stays as it was.
        let err = scope
            .apply_tool_grant_open_set(BTreeSet::from(["read_file".into(), "shell".into()]))
            .expect_err("an ungated name must never open");
        assert!(
            err.to_string().contains("ApplyToolGrantOpenSet"),
            "the refusal comes from generated authority: {err}"
        );
        assert!(scope.tool_grant_open_names().unwrap().is_empty());
        assert_eq!(
            scope.visible_tool_names().unwrap(),
            BTreeSet::from(["read_file".into()])
        );
    }

    /// A deferred tool the build gated stays closed to the deferred catalog:
    /// the catalog's filter check refuses the name, and even a load the scope
    /// staged does not reveal it at the boundary. Only a live grant opens it.
    #[cfg(feature = "workspace-tests")]
    #[test]
    fn deferred_catalog_load_cannot_reveal_a_closed_gated_name() {
        let visible = tools(&["visible"])[0].clone();
        let deferred = tool_with_provenance("deploy", "owner-a");
        let base: Arc<[Arc<ToolDef>]> = vec![Arc::clone(&visible), Arc::clone(&deferred)].into();
        let scope = scope_with_generated_projection_names(Arc::clone(&base), raw_set(&["deploy"]));
        scope
            .replace_tool_grant_gate(crate::tool_grant::InstalledToolGrantGate::names(
                BTreeSet::from(["deploy".into()]),
            ))
            .unwrap();

        assert!(
            !scope.staged_session_filters_allow_name("deploy").unwrap(),
            "the deferred catalog must not offer a closed gated name"
        );
        assert!(scope.staged_session_filters_allow_name("visible").unwrap());

        scope
            .add_requested_deferred_authorities(&[crate::DeferredToolLoadAuthority::new(
                "deploy",
                crate::ToolVisibilityWitness {
                    last_seen_provenance: deferred.provenance.clone(),
                },
            )])
            .unwrap();
        let applied = scope.apply_staged(Arc::clone(&base)).unwrap();
        assert_eq!(
            applied.visible_names,
            vec!["visible".to_string()],
            "a loaded deferred tool stays hidden while its gate is closed"
        );

        scope
            .apply_tool_grant_open_set(BTreeSet::from(["deploy".into()]))
            .unwrap();
        assert!(
            scope.staged_session_filters_allow_name("deploy").unwrap(),
            "a live grant opens the name to the deferred catalog"
        );
        assert_eq!(
            scope.visible_tool_names().unwrap(),
            BTreeSet::from(["deploy".into(), "visible".into()]),
            "the loaded tool appears once a grant opens it"
        );
    }

    #[cfg(feature = "workspace-tests")]
    fn mcp_tool(name: &str, server: &str) -> Arc<ToolDef> {
        Arc::new(ToolDef {
            audience: Default::default(),
            name: name.into(),
            description: format!("{name} tool"),
            input_schema: serde_json::json!({ "type": "object" }),
            provenance: Some(ToolProvenance {
                kind: ToolSourceKind::Mcp,
                source_id: server.into(),
                artifact: None,
            }),
        })
    }

    /// A gated MCP server's tools are hidden by their provenance from the
    /// moment they appear, before any boundary gates their names; the
    /// unconfigured-servers mode hides every server's tools but the ungated
    /// servers', and never a callback tool's. A boundary gates a server's
    /// names, and a name a live grant opens reappears; the gate refuses to
    /// extend for a server it does not gate. A closed gated tool behind the
    /// deferred catalog is hidden only by its gate, so its call goes on to
    /// the dispatch gate.
    #[cfg(feature = "workspace-tests")]
    #[test]
    fn a_gated_servers_tools_are_hidden_by_their_provenance() {
        use crate::tool_grant::InstalledToolGrantGate;
        let base: Arc<[Arc<ToolDef>]> = vec![
            tools(&["read_file"])[0].clone(),
            mcp_tool("open_ticket", "tickets"),
            mcp_tool("today", "calendar"),
            mcp_tool("send_mail", "mail"),
        ]
        .into();
        let scope = scope_with_generated_visibility(Arc::clone(&base));
        scope
            .replace_tool_grant_gate(InstalledToolGrantGate {
                gated_servers: BTreeSet::from(["tickets".to_string()]),
                ..InstalledToolGrantGate::default()
            })
            .unwrap();
        assert_eq!(
            scope.visible_tool_names().unwrap(),
            BTreeSet::from(["read_file".into(), "send_mail".into(), "today".into()]),
            "a gated server's tool is hidden before its name is gated"
        );
        assert!(
            scope
                .hidden_only_by_closed_grant_gate("open_ticket")
                .unwrap()
        );
        assert!(!scope.hidden_only_by_closed_grant_gate("today").unwrap());

        scope
            .replace_tool_grant_gate(InstalledToolGrantGate {
                gates_unconfigured_servers: true,
                ungated_servers: BTreeSet::from(["calendar".to_string()]),
                ..InstalledToolGrantGate::default()
            })
            .unwrap();
        assert_eq!(
            scope.visible_tool_names().unwrap(),
            BTreeSet::from(["read_file".into(), "today".into()]),
            "the mode gates every server but the ungated ones"
        );

        scope
            .extend_tool_grant_gate("mail", BTreeSet::from(["send_mail".into()]))
            .unwrap();
        assert!(
            scope
                .visibility_state()
                .unwrap()
                .tool_grant_gated_names
                .contains("send_mail")
        );
        scope
            .apply_tool_grant_open_set(BTreeSet::from(["send_mail".into()]))
            .unwrap();
        assert_eq!(
            scope.visible_tool_names().unwrap(),
            BTreeSet::from(["read_file".into(), "send_mail".into(), "today".into()])
        );
        let refused = scope
            .extend_tool_grant_gate("calendar", BTreeSet::from(["today".into()]))
            .expect_err("an ungated server never joins the gate");
        assert!(
            refused.to_string().contains("ExtendToolGrantGate"),
            "the refusal comes from generated authority: {refused}"
        );

        let deferred =
            scope_with_generated_projection_names(Arc::clone(&base), raw_set(&["open_ticket"]));
        deferred
            .replace_tool_grant_gate(InstalledToolGrantGate {
                gated_servers: BTreeSet::from(["tickets".to_string()]),
                ..InstalledToolGrantGate::default()
            })
            .unwrap();
        assert!(
            deferred
                .hidden_only_by_closed_grant_gate("open_ticket")
                .unwrap(),
            "a closed gated tool behind the deferred catalog meets the dispatch gate"
        );
    }

    /// An owner without gate authority refuses a gate that gates only an
    /// MCP server, or only by the unconfigured-servers mode, as it refuses
    /// gated names, so such a build fails closed; it accepts a gate that
    /// records nothing, and refuses every extension.
    #[test]
    fn an_owner_without_gate_authority_refuses_a_server_gate() {
        use crate::tool_grant::InstalledToolGrantGate;
        let owner = LocalToolVisibilityOwner::new();
        for gate in [
            InstalledToolGrantGate {
                gated_servers: BTreeSet::from(["tickets".to_string()]),
                ..InstalledToolGrantGate::default()
            },
            InstalledToolGrantGate {
                gates_unconfigured_servers: true,
                ..InstalledToolGrantGate::default()
            },
            InstalledToolGrantGate {
                not_mounted_names: BTreeSet::from(["shell".into()]),
                ..InstalledToolGrantGate::default()
            },
        ] {
            assert!(
                ToolVisibilityOwner::replace_tool_grant_gate(&owner, gate.clone()).is_err(),
                "{gate:?}"
            );
        }
        ToolVisibilityOwner::replace_tool_grant_gate(&owner, InstalledToolGrantGate::default())
            .expect("the empty gate needs no authority");
        assert!(
            ToolVisibilityOwner::extend_tool_grant_gate(&owner, "tickets", BTreeSet::new())
                .is_err()
        );
    }

    #[cfg(feature = "workspace-tests")]
    #[test]
    fn catalog_witnessed_deferred_tool_activation_is_turn_scoped() {
        let visible = tools(&["visible"])[0].clone();
        let deferred = tool_with_provenance("deferred", "attention-binding-a");
        let scope = scope_with_generated_projection_names(
            vec![Arc::clone(&visible), Arc::clone(&deferred)].into(),
            raw_set(&["deferred"]),
        );
        let handle = scope.handle();
        let authority = crate::DeferredToolLoadAuthority::new(
            "deferred",
            crate::ToolVisibilityWitness {
                last_seen_provenance: deferred.provenance.clone(),
            },
        );

        handle
            .set_turn_overlay_with_deferred_authorities(
                Some(raw_set(&["deferred"])),
                raw_set(&[]),
                &[authority],
            )
            .expect("generated allow plus exact catalog witness should activate the definition");
        assert_eq!(
            scope.visible_tool_names().unwrap(),
            ["deferred".into()].into_iter().collect(),
            "turn activation should expose only the machine-allowed deferred definition"
        );

        handle.clear_turn_overlay().unwrap();
        assert_eq!(
            scope.visible_tool_names().unwrap(),
            ["visible".into()].into_iter().collect(),
            "clearing the turn overlay must remove ephemeral activation"
        );
    }

    #[cfg(feature = "workspace-tests")]
    #[test]
    fn catalog_witnessed_turn_authority_is_inert_for_inline_tool() {
        let inline = tool_with_provenance("inline", "attention-binding-a");
        let scope =
            scope_with_generated_projection_names(vec![Arc::clone(&inline)].into(), raw_set(&[]));
        let handle = scope.handle();
        let authority = crate::DeferredToolLoadAuthority::new(
            "inline",
            crate::ToolVisibilityWitness {
                last_seen_provenance: inline.provenance.clone(),
            },
        );

        handle
            .set_turn_overlay_with_deferred_authorities(
                Some(raw_set(&["inline"])),
                raw_set(&[]),
                &[authority],
            )
            .expect("an exact witness for an inline definition should be an accepted no-op");
        assert_eq!(
            scope.visible_tool_names().unwrap(),
            ["inline".into()].into_iter().collect(),
            "inline definitions stay visible without deferred activation"
        );
    }

    #[cfg(feature = "workspace-tests")]
    #[test]
    fn inline_turn_authority_still_rejects_forged_witness() {
        let inline = tool_with_provenance("inline", "attention-binding-a");
        let scope =
            scope_with_generated_projection_names(vec![Arc::clone(&inline)].into(), raw_set(&[]));
        let handle = scope.handle();
        let forged = crate::DeferredToolLoadAuthority::new(
            "inline",
            crate::ToolVisibilityWitness {
                last_seen_provenance: Some(ToolProvenance {
                    kind: ToolSourceKind::Callback,
                    source_id: "forged".into(),
                    artifact: None,
                }),
            },
        );

        let err = handle
            .set_turn_overlay_with_deferred_authorities(
                Some(raw_set(&["inline"])),
                raw_set(&[]),
                &[forged],
            )
            .expect_err("an inline definition must not weaken exact witness validation");
        assert_eq!(
            err,
            ToolScopeStageError::InvalidWitnesses {
                names: vec!["inline".into()],
            }
        );
    }

    #[test]
    fn late_deferred_names_stay_hidden_until_requested_after_projection_refresh() {
        let scope = ToolScope::new(tools(&["visible"]));

        let late_deferred = tools(&["visible", "late_deferred"]);
        let visibility_state = scope.visibility_state().unwrap();
        let applied = scope
            .apply_staged_projection(
                late_deferred,
                HashSet::new(),
                raw_set(&["late_deferred"]),
                &visibility_state,
            )
            .expect("projection refresh should succeed");

        assert_eq!(
            applied.visible_names,
            vec!["visible".to_string()],
            "late deferred additions should stay hidden until explicitly requested"
        );
    }

    #[cfg(feature = "workspace-tests")]
    #[test]
    fn snapshot_reflects_active_and_staged_scope_state() {
        let scope = scope_with_generated_visibility(tools(&["a", "b", "c"]));
        let handle = scope.handle();

        handle
            .stage_external_filter(ToolFilter::Deny(set(&["a"])))
            .unwrap();
        handle
            .set_turn_overlay(Some(raw_set(&["b", "c"])), raw_set(&["c"]))
            .unwrap();

        let snapshot = scope.snapshot().expect("snapshot should be available");

        assert_eq!(
            snapshot.known_base_names,
            vec!["a".to_string(), "b".to_string(), "c".to_string()]
        );
        assert_eq!(snapshot.visible_names, vec!["b".to_string()]);
        assert_eq!(snapshot.base_filter, ToolFilter::All);
        assert_eq!(snapshot.active_external_filter, ToolFilter::All);
        assert_eq!(
            snapshot.active_turn_allow,
            Some(vec!["b".into(), "c".into()])
        );
        assert_eq!(snapshot.active_turn_deny, vec!["c".to_string()]);
        assert_eq!(snapshot.active_revision, ToolScopeRevision(0));
        assert_eq!(snapshot.staged_revision, ToolScopeRevision(1));
        assert_eq!(
            snapshot.staged_external_filter,
            ToolFilter::Deny(set(&["a"]))
        );
    }

    #[test]
    fn filter_algebra_is_most_restrictive() {
        let allow_a_b = ToolFilter::Allow(set(&["a", "b"]));
        let allow_b_c = ToolFilter::Allow(set(&["b", "c"]));
        let deny_c = ToolFilter::Deny(set(&["c"]));
        let deny_b = ToolFilter::Deny(set(&["b"]));

        // Allow lists intersect.
        let composed_allow = ToolScope::compose(&[allow_a_b.clone(), allow_b_c]);
        assert!(composed_allow.allows("b"));
        assert!(!composed_allow.allows("a"));
        assert!(!composed_allow.allows("c"));

        // Deny lists union.
        let composed_deny = ToolScope::compose(&[deny_c, deny_b.clone()]);
        assert!(!composed_deny.allows("b"));
        assert!(!composed_deny.allows("c"));
        assert!(composed_deny.allows("a"));

        // Deny wins after allow.
        let composed_precedence = ToolScope::compose(&[allow_a_b, deny_b]);
        assert!(composed_precedence.allows("a"));
        assert!(!composed_precedence.allows("b"));
    }

    /// `monitor_start` is never wider than `shell`: a filter that leaves
    /// `shell` out by name leaves `monitor_start` out with it, whatever it
    /// says of the monitor's own name. Nothing else changes: a filter that
    /// names only the monitor leaves `shell` in, and other names are judged
    /// alone.
    #[test]
    fn a_tool_is_never_allowed_where_the_tool_that_bounds_it_is_not() {
        assert_eq!(super::tool_never_wider_than("monitor_start"), Some("shell"));
        assert_eq!(super::tool_never_wider_than("shell"), None);
        assert_eq!(super::tool_never_wider_than("shell_jobs"), None);

        let open = ToolScope::compose(&[ToolFilter::All]);
        assert!(open.allows("shell") && open.allows("monitor_start"));

        let shell_denied = ToolScope::compose(&[ToolFilter::Deny(set(&["shell"]))]);
        assert!(!shell_denied.allows("shell"));
        assert!(!shell_denied.allows("monitor_start"));
        assert!(shell_denied.allows("shell_jobs"));

        let monitor_allowed_alone =
            ToolScope::compose(&[ToolFilter::Allow(set(&["monitor_start", "shell_jobs"]))]);
        assert!(!monitor_allowed_alone.allows("monitor_start"));
        assert!(monitor_allowed_alone.allows("shell_jobs"));

        let both_allowed =
            ToolScope::compose(&[ToolFilter::Allow(set(&["monitor_start", "shell"]))]);
        assert!(both_allowed.allows("shell") && both_allowed.allows("monitor_start"));

        let monitor_denied = ToolScope::compose(&[ToolFilter::Deny(set(&["monitor_start"]))]);
        assert!(monitor_denied.allows("shell"));
        assert!(!monitor_denied.allows("monitor_start"));

        // A later layer that closes `shell` closes the monitor an earlier
        // layer allowed by name.
        let layered = ToolScope::compose(&[
            ToolFilter::Allow(set(&["monitor_start", "shell"])),
            ToolFilter::Deny(set(&["shell"])),
        ]);
        assert!(!layered.allows("monitor_start"));
    }

    /// The rule holds through the scope for each layer it composes, not only
    /// for the composed filter taken alone: the inherited base filter, the
    /// session's own filter once a boundary applied it, and a turn's block
    /// and allow lists each hide `monitor_start` when they hide `shell`.
    #[cfg(feature = "workspace-tests")]
    #[test]
    fn every_layer_that_hides_shell_hides_monitor_start() {
        let family = ["shell", "shell_jobs", "monitor_start"];
        let visible = |scope: &ToolScope| {
            scope
                .visible_tool_names()
                .unwrap()
                .into_iter()
                .map(|name| name.to_string())
                .collect::<Vec<_>>()
        };
        let without_shell = vec!["shell_jobs".to_string()];

        let open = scope_with_generated_visibility(tools(&family));
        assert_eq!(visible(&open), ["monitor_start", "shell", "shell_jobs"]);

        let inherited = scope_with_generated_visibility(tools(&family));
        inherited
            .set_base_filter(ToolFilter::Deny(set(&["shell"])))
            .unwrap();
        assert_eq!(visible(&inherited), without_shell);

        let session_filter = scope_with_generated_visibility(tools(&family));
        session_filter
            .handle()
            .stage_external_filter(ToolFilter::Deny(set(&["shell"])))
            .unwrap();
        session_filter.apply_staged(tools(&family)).unwrap();
        assert_eq!(visible(&session_filter), without_shell);

        let blocked = scope_with_generated_visibility(tools(&family));
        blocked
            .handle()
            .set_turn_overlay(None, raw_set(&["shell"]))
            .unwrap();
        assert_eq!(visible(&blocked), without_shell);

        let allowed_without_shell = scope_with_generated_visibility(tools(&family));
        allowed_without_shell
            .handle()
            .set_turn_overlay(
                Some(raw_set(&["monitor_start", "shell_jobs"])),
                raw_set(&[]),
            )
            .unwrap();
        assert_eq!(visible(&allowed_without_shell), without_shell);
    }

    /// A `monitor_start` that only the closed grant gate of `shell` hides
    /// meets the dispatch gate, like a closed gated name: its call is
    /// refused there, with the gate's refusal. Where something else hides
    /// it too, or the grant is open, it does not.
    #[cfg(feature = "workspace-tests")]
    #[test]
    fn a_monitor_start_hidden_only_by_the_gate_of_shell_meets_the_dispatch_gate() {
        use crate::tool_grant::InstalledToolGrantGate;
        let family = ["shell", "shell_jobs", "monitor_start"];
        let gate_on_shell =
            || InstalledToolGrantGate::names(BTreeSet::from([ToolName::from("shell")]));

        let closed = scope_with_generated_visibility(tools(&family));
        closed.replace_tool_grant_gate(gate_on_shell()).unwrap();
        assert_eq!(
            closed.visible_tool_names().unwrap(),
            BTreeSet::from(["shell_jobs".into()]),
            "the closed gate of shell hides the monitor too"
        );
        assert!(closed.hidden_only_by_closed_grant_gate("shell").unwrap());
        assert!(
            closed
                .hidden_only_by_closed_grant_gate("monitor_start")
                .unwrap(),
            "only the gate of shell hides the monitor"
        );
        assert!(
            !closed
                .hidden_only_by_closed_grant_gate("shell_jobs")
                .unwrap()
        );

        let open = scope_with_generated_visibility(tools(&family));
        open.replace_tool_grant_gate(gate_on_shell()).unwrap();
        open.apply_tool_grant_open_set(BTreeSet::from(["shell".into()]))
            .unwrap();
        assert!(
            !open
                .hidden_only_by_closed_grant_gate("monitor_start")
                .unwrap(),
            "an open grant of shell hides nothing"
        );

        let denied = scope_with_generated_visibility(tools(&family));
        denied.replace_tool_grant_gate(gate_on_shell()).unwrap();
        denied
            .set_base_filter(ToolFilter::Deny(set(&["monitor_start"])))
            .unwrap();
        assert!(
            !denied
                .hidden_only_by_closed_grant_gate("monitor_start")
                .unwrap(),
            "a deny hides the monitor whatever the gate says"
        );
    }

    #[cfg(feature = "workspace-tests")]
    #[test]
    fn staged_update_is_boundary_only_until_apply_staged() {
        let scope = scope_with_generated_visibility(tools(&["visible", "secret"]));
        let handle = scope.handle();

        assert_eq!(
            scope
                .visible_tools()
                .iter()
                .map(|t| t.name.to_string())
                .collect::<Vec<_>>(),
            vec!["visible".to_string(), "secret".to_string()]
        );

        handle
            .stage_external_filter(ToolFilter::Deny(set(&["secret"])))
            .unwrap();

        // Still unchanged until boundary apply.
        assert_eq!(
            scope
                .visible_tools()
                .iter()
                .map(|t| t.name.to_string())
                .collect::<Vec<_>>(),
            vec!["visible".to_string(), "secret".to_string()]
        );

        let applied = scope
            .apply_staged(tools(&["visible", "secret"]))
            .expect("boundary apply should succeed");
        assert!(applied.visible_changed());
        assert_eq!(applied.visible_names, vec!["visible".to_string()]);
        assert_eq!(
            scope
                .visible_tools()
                .iter()
                .map(|t| t.name.to_string())
                .collect::<Vec<_>>(),
            vec!["visible".to_string()]
        );
    }

    #[cfg(feature = "workspace-tests")]
    #[test]
    fn boundary_projection_uses_pre_promotion_visibility_for_change_detection() {
        let scope = scope_with_generated_visibility(tools(&["visible", "secret"]));
        let handle = scope.handle();

        handle
            .stage_external_filter(ToolFilter::Deny(set(&["secret"])))
            .unwrap();

        let previous_visibility_state = scope.visibility_state().unwrap();
        let promoted_visibility_state = scope.promote_staged_visibility().unwrap();
        let applied = scope
            .apply_staged_projection_with_previous(
                tools(&["visible", "secret"]),
                ToolNameSet::new(),
                ToolNameSet::new(),
                &previous_visibility_state,
                &promoted_visibility_state,
            )
            .expect("projection refresh should detect the promoted visibility change");

        assert!(applied.visible_changed());
        assert_eq!(applied.previous_visible_names, vec!["visible", "secret"]);
        assert_eq!(applied.visible_names, vec!["visible"]);
        assert_eq!(applied.previous_active_revision, ToolScopeRevision(0));
        assert_eq!(applied.applied_revision, ToolScopeRevision(1));
    }

    #[cfg(feature = "workspace-tests")]
    #[test]
    fn structural_base_change_preserves_dormant_filter_names() {
        let scope = scope_with_generated_visibility(tools(&["a", "b", "c"]));
        let handle = scope.handle();

        handle
            .stage_external_filter(ToolFilter::Deny(set(&["c"])))
            .unwrap();
        scope
            .apply_staged(tools(&["a", "b", "c"]))
            .expect("initial apply should succeed");
        assert_eq!(
            scope
                .visible_tools()
                .iter()
                .map(|t| t.name.to_string())
                .collect::<Vec<_>>(),
            vec!["a".to_string(), "b".to_string()]
        );

        // Pending filter still references `c`, and the durable state should
        // preserve that dormant intent even after the base snapshot shrinks.
        handle
            .stage_external_filter(ToolFilter::Allow(set(&["b", "c"])))
            .unwrap();

        let applied = scope
            .apply_staged(tools(&["a", "b"]))
            .expect("boundary apply after structural delta should succeed");

        assert!(applied.base_changed());
        assert_eq!(applied.visible_names, vec!["b".to_string()]);
        assert_eq!(
            scope
                .visible_tools()
                .iter()
                .map(|t| t.name.to_string())
                .collect::<Vec<_>>(),
            vec!["b".to_string()]
        );
        let visibility_state = scope.visibility_state().expect("visibility state");
        assert_eq!(
            visibility_state.active_filter,
            ToolFilter::Allow(set(&["b", "c"])),
            "missing names should remain in durable active filter state"
        );
        assert_eq!(
            visibility_state.staged_filter,
            ToolFilter::Allow(set(&["b", "c"])),
            "missing names should remain in durable staged filter state"
        );
    }

    #[cfg(feature = "workspace-tests")]
    #[test]
    fn requested_witness_mismatch_prevents_rebinding_a_dormant_deferred_name() {
        let requested = tool_with_provenance("deferred", "owner-a");
        let rebound = tool_with_provenance("deferred", "owner-b");
        let scope = scope_with_generated_projection_names(
            vec![Arc::clone(&requested)].into(),
            raw_set(&["deferred"]),
        );

        scope
            .add_requested_deferred_authorities(&[crate::DeferredToolLoadAuthority::new(
                "deferred",
                crate::ToolVisibilityWitness {
                    last_seen_provenance: requested.provenance.clone(),
                },
            )])
            .unwrap();
        let promoted = scope.promote_staged_visibility().unwrap();
        scope
            .apply_staged_projection(
                vec![Arc::clone(&requested)].into(),
                HashSet::new(),
                raw_set(&["deferred"]),
                &promoted,
            )
            .unwrap();
        assert_eq!(
            scope.visible_tool_names().unwrap(),
            ["deferred".into()].into_iter().collect(),
            "the matching owner should remain visible"
        );

        let current = scope.visibility_state().unwrap();
        scope
            .apply_staged_projection(
                vec![Arc::clone(&rebound)].into(),
                HashSet::new(),
                raw_set(&["deferred"]),
                &current,
            )
            .unwrap();
        assert!(
            scope.visible_tool_names().unwrap().is_empty(),
            "a different owner must not inherit prior deferred visibility intent"
        );
    }

    #[cfg(feature = "workspace-tests")]
    #[test]
    fn local_visibility_replace_rejects_empty_deferred_authority() {
        let requested = tool_with_provenance("deferred", "owner-a");
        let scope = scope_with_generated_projection_names(
            vec![Arc::clone(&requested)].into(),
            raw_set(&["deferred"]),
        );

        let err = scope
            .set_visibility_state(crate::SessionToolVisibilityState {
                active_requested_deferred_names: ["deferred".into()].into_iter().collect(),
                staged_requested_deferred_names: ["deferred".into()].into_iter().collect(),
                requested_witnesses: [("deferred".into(), crate::ToolVisibilityWitness::default())]
                    .into_iter()
                    .collect(),
                ..Default::default()
            })
            .expect_err("local replacement must reject empty deferred-tool authority");

        assert!(
            err.to_string().contains("ReplaceVisibilityState"),
            "generated visibility authority should reject the missing deferred authority: {err}"
        );
        assert!(
            scope
                .visibility_state()
                .unwrap()
                .active_requested_deferred_names
                .is_empty(),
            "failed local replacement must not install active deferred names"
        );
    }

    #[cfg(feature = "workspace-tests")]
    #[test]
    fn local_visibility_replace_rejects_mismatched_deferred_authority() {
        let requested = tool_with_provenance("deferred", "owner-a");
        let scope = scope_with_generated_projection_names(
            vec![Arc::clone(&requested)].into(),
            raw_set(&["deferred"]),
        );

        let err = scope
            .set_visibility_state(crate::SessionToolVisibilityState {
                active_requested_deferred_names: ["deferred".into()].into_iter().collect(),
                staged_requested_deferred_names: ["deferred".into()].into_iter().collect(),
                requested_witnesses: [(
                    "deferred".into(),
                    crate::ToolVisibilityWitness {
                        last_seen_provenance: Some(ToolProvenance {
                            kind: ToolSourceKind::Callback,
                            source_id: "owner-b".into(),
                            artifact: None,
                        }),
                    },
                )]
                .into_iter()
                .collect(),
                ..Default::default()
            })
            .expect_err("local replacement must reject forged deferred-tool authority");

        assert!(
            err.to_string().contains("ReplaceVisibilityState"),
            "generated visibility authority should reject the mismatched deferred authority: {err}"
        );
        assert!(
            scope
                .visibility_state()
                .unwrap()
                .staged_requested_deferred_names
                .is_empty(),
            "failed local replacement must not install staged deferred names"
        );
    }

    #[cfg(feature = "workspace-tests")]
    #[test]
    fn name_only_deferred_staging_rejects_without_witness_authority() {
        let requested = tool_with_provenance("deferred", "owner-a");
        let scope = scope_with_generated_projection_names(
            vec![Arc::clone(&requested)].into(),
            raw_set(&["deferred"]),
        );

        let err = scope
            .stage_requested_deferred_names(["deferred".into()].into_iter().collect())
            .expect_err("name-only deferred staging must not become authority");

        assert_eq!(
            err,
            ToolScopeStageError::MissingWitnesses {
                names: vec!["deferred".into()],
            }
        );
        assert!(
            scope
                .visibility_state()
                .unwrap()
                .staged_requested_deferred_names
                .is_empty(),
            "failed name-only staging must not stage deferred names"
        );
    }

    /// The scope reads from its owner which deferred names the owner backs,
    /// and from which source. The catalog is what the last boundary (or the
    /// build) installed: a tool a source brings is backed from the boundary
    /// that mounts it, and a name the session holds a load of keeps the
    /// source of that load when another source takes the name.
    #[cfg(feature = "workspace-tests")]
    #[test]
    fn the_deferred_authority_catalog_is_what_the_last_boundary_installed() {
        let first = tool_with_provenance("deferred", "owner-a");
        let second = tool_with_provenance("deferred", "owner-b");
        let late = tool_with_provenance("late", "owner-a");
        let witnessed = |tool: &Arc<ToolDef>| crate::ToolVisibilityWitness {
            last_seen_provenance: tool.provenance.clone(),
        };
        let scope = scope_with_generated_projection_names(
            vec![Arc::clone(&first)].into(),
            raw_set(&["deferred"]),
        );
        let backed = || {
            scope
                .deferred_authority_catalog()
                .expect("the owner's catalog reads")
                .expect("a generated owner keeps a catalog")
        };
        assert_eq!(
            backed(),
            BTreeMap::from([("deferred".into(), witnessed(&first))]),
            "the build backs the tools that wait at the build"
        );

        let boundary = |tools: Vec<Arc<ToolDef>>| {
            let promoted = scope
                .promote_staged_visibility()
                .expect("the boundary promotes the staged loads");
            scope
                .apply_staged_projection(
                    tools.into(),
                    HashSet::new(),
                    raw_set(&["deferred", "late"]),
                    &promoted,
                )
                .expect("the boundary applies");
        };
        boundary(vec![Arc::clone(&first), Arc::clone(&late)]);
        assert_eq!(
            backed(),
            BTreeMap::from([
                ("deferred".into(), witnessed(&first)),
                ("late".into(), witnessed(&late)),
            ]),
            "the boundary that mounts a tool backs it"
        );

        scope
            .add_requested_deferred_authorities(&[crate::DeferredToolLoadAuthority::new(
                "deferred",
                witnessed(&first),
            )])
            .expect("the load is accepted");
        boundary(vec![Arc::clone(&second), Arc::clone(&late)]);
        assert_eq!(
            backed(),
            BTreeMap::from([
                ("deferred".into(), witnessed(&first)),
                ("late".into(), witnessed(&late)),
            ]),
            "a loaded name keeps the source of its load when another source takes the name"
        );
    }

    /// An owner that keeps no deferred tool authority catalog answers `None`:
    /// it accepts every replacement, and a caller has nothing to hold a
    /// request against.
    #[test]
    fn an_owner_without_a_deferred_authority_catalog_answers_none() {
        let scope = ToolScope::new(vec![tool_with_provenance("deferred", "owner-a")].into());
        assert_eq!(
            scope
                .deferred_authority_catalog()
                .expect("the read answers"),
            None
        );
    }

    #[cfg(feature = "workspace-tests")]
    #[test]
    fn requested_deferred_names_reject_empty_witnesses() {
        let requested = tool_with_provenance("deferred", "owner-a");
        let scope = scope_with_generated_projection_names(
            vec![Arc::clone(&requested)].into(),
            raw_set(&["deferred"]),
        );

        let err = scope
            .add_requested_deferred_authorities(&[crate::DeferredToolLoadAuthority::new(
                "deferred",
                crate::ToolVisibilityWitness::default(),
            )])
            .expect_err("empty deferred-tool witnesses should fail");

        assert!(
            err.to_string().contains("RequestDeferredTools"),
            "generated visibility authority should reject empty deferred authority: {err}"
        );
        assert!(
            scope
                .visibility_state()
                .unwrap()
                .staged_requested_deferred_names
                .is_empty(),
            "failed empty-witness validation must not stage deferred names"
        );
    }

    #[cfg(feature = "workspace-tests")]
    #[test]
    fn requested_deferred_authorities_reject_mismatched_visible_catalog() {
        let requested = tool_with_provenance("deferred", "owner-a");
        let scope = scope_with_generated_projection_names(
            vec![Arc::clone(&requested)].into(),
            raw_set(&["deferred"]),
        );

        let err = scope
            .add_requested_deferred_authorities(&[crate::DeferredToolLoadAuthority::new(
                "deferred",
                crate::ToolVisibilityWitness {
                    last_seen_provenance: Some(ToolProvenance {
                        kind: ToolSourceKind::Callback,
                        source_id: "owner-b".into(),
                        artifact: None,
                    }),
                },
            )])
            .expect_err("mismatched deferred-tool authority should fail");

        assert!(
            err.to_string().contains("RequestDeferredTools"),
            "generated visibility authority should reject mismatched deferred authority: {err}"
        );
        assert!(
            scope
                .visibility_state()
                .unwrap()
                .staged_requested_deferred_names
                .is_empty(),
            "failed mismatch validation must not stage deferred names"
        );
    }

    #[cfg(feature = "workspace-tests")]
    #[test]
    fn requested_deferred_authorities_reject_conflicting_duplicate_authority_values() {
        let requested = tool_with_provenance("deferred", "owner-a");
        let scope = scope_with_generated_projection_names(
            vec![Arc::clone(&requested)].into(),
            raw_set(&["deferred"]),
        );

        let err = scope
            .add_requested_deferred_authorities(&[
                crate::DeferredToolLoadAuthority::new(
                    "deferred",
                    crate::ToolVisibilityWitness {
                        last_seen_provenance: requested.provenance.clone(),
                    },
                ),
                crate::DeferredToolLoadAuthority::new(
                    "deferred",
                    crate::ToolVisibilityWitness {
                        last_seen_provenance: Some(ToolProvenance {
                            kind: ToolSourceKind::Callback,
                            source_id: "forged".into(),
                            artifact: None,
                        }),
                    },
                ),
            ])
            .expect_err("conflicting authority values for one deferred route must fail");

        assert!(
            err.to_string().contains("deferred"),
            "duplicate authority rejection should name the conflicted tool: {err}"
        );
        assert!(
            scope
                .visibility_state()
                .unwrap()
                .staged_requested_deferred_names
                .is_empty(),
            "failed duplicate-authority validation must not stage deferred names"
        );
    }

    #[cfg(feature = "workspace-tests")]
    #[test]
    fn requested_deferred_names_reuse_existing_witnesses_for_extended_sets() {
        let requested_a = tool_with_provenance("deferred_a", "owner-a");
        let requested_b = tool_with_provenance("deferred_b", "owner-b");
        let scope = scope_with_generated_projection_names(
            vec![Arc::clone(&requested_a), Arc::clone(&requested_b)].into(),
            raw_set(&["deferred_a", "deferred_b"]),
        );

        scope
            .add_requested_deferred_authorities(&[crate::DeferredToolLoadAuthority::new(
                "deferred_a",
                crate::ToolVisibilityWitness {
                    last_seen_provenance: requested_a.provenance.clone(),
                },
            )])
            .expect("initial deferred request should stage witness");

        scope
            .add_requested_deferred_authorities(&[crate::DeferredToolLoadAuthority::new(
                "deferred_b",
                crate::ToolVisibilityWitness {
                    last_seen_provenance: requested_b.provenance.clone(),
                },
            )])
            .expect("extended deferred request should reuse already staged witnesses");

        let state = scope.visibility_state().unwrap();
        assert_eq!(
            state.staged_requested_deferred_names,
            ["deferred_a".into(), "deferred_b".into()]
                .into_iter()
                .collect::<std::collections::BTreeSet<ToolName>>()
        );
        assert!(state.requested_witnesses.contains_key("deferred_a"));
        assert!(state.requested_witnesses.contains_key("deferred_b"));
    }

    #[cfg(feature = "workspace-tests")]
    #[test]
    fn filter_witness_mismatch_prevents_rebinding_a_dormant_filter_name() {
        // The original carries a verified artifact; the staged witness
        // projection does not encode it, and must still bind the deny.
        let original = {
            let tool = tool_with_provenance("a", "owner-a");
            let mut def = (*tool).clone();
            def.provenance = def.provenance.map(|provenance| {
                provenance.with_artifact(
                    crate::types::ToolArtifactRef::new("ext.a", "sha256:aa").unwrap(),
                )
            });
            Arc::new(def)
        };
        let rebound = tool_with_provenance("a", "owner-b");
        let visible = tool_with_provenance("b", "owner-b");
        let scope = scope_with_generated_visibility(
            vec![Arc::clone(&original), Arc::clone(&visible)].into(),
        );
        let handle = scope.handle();

        handle
            .stage_external_filter(ToolFilter::Deny(set(&["a"])))
            .unwrap();
        scope
            .apply_staged(vec![Arc::clone(&original), Arc::clone(&visible)].into())
            .unwrap();
        assert_eq!(
            scope.visible_tool_names().unwrap(),
            ["b".into()].into_iter().collect(),
            "the original owner should be hidden by the deny filter"
        );

        scope
            .apply_staged(vec![Arc::clone(&rebound), Arc::clone(&visible)].into())
            .unwrap();
        assert_eq!(
            scope.visible_tool_names().unwrap(),
            ["a".into(), "b".into()].into_iter().collect(),
            "a different owner must not inherit the dormant filter intent"
        );
    }

    #[cfg(feature = "workspace-tests")]
    #[test]
    fn empty_inherited_witness_does_not_become_authority() {
        let original = tool_with_provenance("a", "owner-a");
        let scope = scope_with_generated_visibility(vec![Arc::clone(&original)].into());

        let err = scope
            .set_visibility_state(crate::SessionToolVisibilityState {
                inherited_base_filter: ToolFilter::Allow(set(&["a"])),
                filter_witnesses: [("a".into(), crate::ToolVisibilityWitness::default())]
                    .into_iter()
                    .collect(),
                ..Default::default()
            })
            .expect_err("generated visibility authority must reject empty inherited witnesses");

        assert!(
            err.to_string().contains("ReplaceVisibilityState"),
            "generated visibility authority should reject empty inherited witness: {err}"
        );
        assert!(
            matches!(
                scope.visibility_state().unwrap().inherited_base_filter,
                ToolFilter::All
            ),
            "failed inherited witness replacement must not install local visibility facts"
        );
    }

    #[cfg(feature = "workspace-tests")]
    #[test]
    fn inherited_filter_witness_mismatch_prevents_rebinding_a_dormant_name() {
        let original = tool_with_provenance("a", "owner-a");
        let rebound = tool_with_provenance("a", "owner-b");
        let scope = scope_with_generated_visibility(vec![Arc::clone(&original)].into());

        scope
            .set_visibility_state(crate::SessionToolVisibilityState {
                inherited_base_filter: ToolFilter::Allow(set(&["a"])),
                filter_witnesses: [(
                    "a".into(),
                    crate::ToolVisibilityWitness {
                        last_seen_provenance: original.provenance.clone(),
                    },
                )]
                .into_iter()
                .collect(),
                ..Default::default()
            })
            .unwrap();

        assert_eq!(
            scope.visible_tool_names().unwrap(),
            ["a".into()].into_iter().collect(),
            "matching inherited witness should keep the original tool visible"
        );

        let current = scope.visibility_state().unwrap();
        scope
            .apply_staged_projection(
                vec![Arc::clone(&rebound)].into(),
                HashSet::new(),
                HashSet::new(),
                &current,
            )
            .unwrap();
        assert!(
            scope.visible_tool_names().unwrap().is_empty(),
            "a different owner must not inherit prior inherited-base visibility intent"
        );
    }

    /// While another source serves an inherited ceiling name, the ceiling's
    /// witnessed identity stays the filter authority for that name: every
    /// later boundary applies (that tool hidden, the rest of the ceiling
    /// visible) instead of failing the whole tool set closed, and the
    /// witnessed tool lists again when its own source returns.
    #[cfg(feature = "workspace-tests")]
    #[test]
    fn inherited_witness_stays_the_filter_authority_while_another_source_serves_its_name() {
        let original = tool_with_provenance("a", "owner-a");
        let rebound = tool_with_provenance("a", "owner-b");
        let sibling = tool_with_provenance("b", "owner-sibling");
        let scope = scope_with_generated_visibility(
            vec![Arc::clone(&original), Arc::clone(&sibling)].into(),
        );
        let witness = |tool: &Arc<ToolDef>| ToolVisibilityWitness {
            last_seen_provenance: tool.provenance.clone(),
        };
        scope
            .set_visibility_state(crate::SessionToolVisibilityState {
                inherited_base_filter: ToolFilter::Allow(set(&["a", "b"])),
                filter_witnesses: [
                    ("a".into(), witness(&original)),
                    ("b".into(), witness(&sibling)),
                ]
                .into_iter()
                .collect(),
                ..Default::default()
            })
            .unwrap();

        for boundary in 1..=3 {
            let applied =
                scope.apply_staged(vec![Arc::clone(&rebound), Arc::clone(&sibling)].into());
            assert!(
                applied.is_ok(),
                "boundary {boundary} with another source serving `a` applies: {:?}",
                applied.err()
            );
            assert_eq!(
                scope.visible_tool_names().unwrap(),
                ["b".into()].into_iter().collect(),
                "boundary {boundary}: the other source's `a` stays hidden and the rest of the \
                 ceiling stays visible"
            );
        }

        scope
            .apply_staged(vec![Arc::clone(&original), Arc::clone(&sibling)].into())
            .expect("the witnessed source returns at a boundary");
        assert_eq!(
            scope.visible_tool_names().unwrap(),
            ["a".into(), "b".into()].into_iter().collect(),
            "the witnessed tool lists again once its own source returns"
        );
        assert_eq!(
            scope.visibility_state().unwrap().filter_witnesses.get("a"),
            Some(&witness(&original)),
            "the ceiling's identity is never reinterpreted"
        );
    }

    #[cfg(feature = "workspace-tests")]
    #[test]
    fn turn_overlay_is_ephemeral_and_most_restrictive() {
        let scope = scope_with_generated_visibility(tools(&["a", "b", "c"]));
        let handle = scope.handle();

        handle
            .stage_external_filter(ToolFilter::Allow(set(&["a", "b"])))
            .unwrap();
        scope
            .apply_staged(tools(&["a", "b", "c"]))
            .expect("initial apply should succeed");

        assert_eq!(
            scope
                .visible_tools()
                .iter()
                .map(|t| t.name.to_string())
                .collect::<Vec<_>>(),
            vec!["a".to_string(), "b".to_string()]
        );

        handle
            .set_turn_overlay(Some(raw_set(&["b", "c"])), raw_set(&["b"]))
            .unwrap();
        assert_eq!(
            scope
                .visible_tools()
                .iter()
                .map(|t| t.name.to_string())
                .collect::<Vec<_>>(),
            Vec::<String>::new(),
            "external allow(a,b) + turn allow(b,c) + turn deny(b) should be empty"
        );

        handle.clear_turn_overlay().unwrap();
        assert_eq!(
            scope
                .visible_tools()
                .iter()
                .map(|t| t.name.to_string())
                .collect::<Vec<_>>(),
            vec!["a".to_string(), "b".to_string()]
        );
    }

    /// A scope says whether a live layer narrows its tools: nothing does on
    /// a fresh scope; a per-turn overlay does while it is set; a filter a
    /// host stages on the session does from the moment it is staged, and
    /// while it is in force.
    #[cfg(feature = "workspace-tests")]
    #[test]
    fn a_scope_says_whether_a_live_layer_narrows_its_tools() {
        let scope = scope_with_generated_visibility(tools(&["a", "b", "c"]));
        let handle = scope.handle();
        assert_eq!(scope.narrowed_by_a_live_layer(), Some(false));

        handle.set_turn_overlay(None, raw_set(&["b"])).unwrap();
        assert_eq!(
            scope.narrowed_by_a_live_layer(),
            Some(true),
            "a per-turn overlay"
        );
        handle.clear_turn_overlay().unwrap();
        assert_eq!(scope.narrowed_by_a_live_layer(), Some(false));

        handle
            .stage_external_filter(ToolFilter::Deny(set(&["a"])))
            .unwrap();
        assert_eq!(
            scope.narrowed_by_a_live_layer(),
            Some(true),
            "a filter a host staged"
        );
        scope
            .apply_staged(tools(&["a", "b", "c"]))
            .expect("the staged filter applies");
        assert_eq!(
            scope.narrowed_by_a_live_layer(),
            Some(true),
            "a filter in force"
        );

        // A grant gate narrows while a name is closed and while a grant
        // holds it open: an open name is still under the gate's bound.
        let gated_scope = scope_with_generated_visibility(tools(&["a", "b", "c"]));
        assert_eq!(gated_scope.narrowed_by_a_live_layer(), Some(false));
        gated_scope
            .replace_tool_grant_gate(crate::tool_grant::InstalledToolGrantGate::names(
                BTreeSet::from([ToolName::from("b")]),
            ))
            .unwrap();
        assert_eq!(
            gated_scope.narrowed_by_a_live_layer(),
            Some(true),
            "a gated name no grant opened"
        );
        gated_scope
            .apply_tool_grant_open_set(BTreeSet::from(["b".into()]))
            .unwrap();
        assert_eq!(
            gated_scope.visible_tool_names().unwrap(),
            BTreeSet::from(["a".into(), "b".into(), "c".into()]),
            "the grant holds the gated name open"
        );
        assert_eq!(
            gated_scope.narrowed_by_a_live_layer(),
            Some(true),
            "a gated name a grant holds open"
        );
    }

    #[cfg(feature = "workspace-tests")]
    #[test]
    fn turn_overlay_deny_of_absent_tool_is_admitted_no_op() {
        let scope = scope_with_generated_visibility(tools(&["a", "b"]));
        let handle = scope.handle();

        handle
            .set_turn_overlay(None, raw_set(&["no_such_tool"]))
            .expect("denying an absent tool is a pure subtraction and must be admitted");

        assert_eq!(
            scope
                .visible_tools()
                .iter()
                .map(|t| t.name.to_string())
                .collect::<Vec<_>>(),
            vec!["a".to_string(), "b".to_string()],
            "denying an absent tool must leave the visible set unchanged"
        );
        let snapshot = scope.snapshot().expect("snapshot should be available");
        assert_eq!(
            snapshot.active_turn_deny,
            vec!["no_such_tool".to_string()],
            "the admitted deny must be recorded in the active turn overlay"
        );
    }

    #[cfg(feature = "workspace-tests")]
    #[test]
    fn turn_overlay_allow_of_unknown_tool_is_refused_with_typed_names() {
        let scope = scope_with_generated_visibility(tools(&["a", "b"]));
        let handle = scope.handle();

        let err = handle
            .set_turn_overlay(Some(raw_set(&["no_such_tool"])), raw_set(&[]))
            .expect_err("allowing an unknown tool grants visibility and must be refused");
        assert_eq!(
            err,
            ToolScopeStageError::UnknownTools {
                names: vec!["no_such_tool".into()],
            },
            "the refusal must name exactly the unknown allow tools"
        );
    }

    /// #1807: the policy filter hides the tools the execution policy makes
    /// unreachable, needs no witnesses (it may name a tool this build never
    /// mounted), shows in the snapshot, and composes with the other filters.
    #[cfg(feature = "workspace-tests")]
    #[test]
    fn policy_base_filter_hides_unreachable_tools_without_witnesses() {
        let scope = scope_with_generated_visibility(tools(&["a", "b", "c"]));
        let mut state = scope.visibility_state().unwrap();
        state.policy_base_filter = ToolFilter::Deny(set(&["b", "never_mounted"]));
        scope.set_visibility_state(state).unwrap();
        let visible = || {
            scope
                .visible_tools()
                .iter()
                .map(|t| t.name.to_string())
                .collect::<Vec<_>>()
        };
        assert_eq!(visible(), vec!["a".to_string(), "c".to_string()]);
        let snapshot = scope.snapshot().expect("snapshot");
        assert_eq!(
            snapshot.policy_base_filter,
            ToolFilter::Deny(set(&["b", "never_mounted"]))
        );
        assert!(
            !snapshot
                .visible_names
                .iter()
                .any(|name| name.as_str() == "b")
        );

        scope
            .set_base_filter(ToolFilter::Allow(set(&["a", "b"])))
            .unwrap();
        assert_eq!(visible(), vec!["a".to_string()], "filters compose");
    }

    #[cfg(feature = "workspace-tests")]
    #[test]
    fn set_base_filter_restricts_visible_tools() {
        let scope = scope_with_generated_visibility(tools(&["a", "b", "c"]));

        // All visible initially
        assert_eq!(
            scope
                .visible_tools()
                .iter()
                .map(|t| t.name.to_string())
                .collect::<Vec<_>>(),
            vec!["a".to_string(), "b".to_string(), "c".to_string()]
        );

        // Set base filter to allow only a and b
        scope
            .set_base_filter(ToolFilter::Allow(set(&["a", "b"])))
            .unwrap();

        assert_eq!(
            scope
                .visible_tools()
                .iter()
                .map(|t| t.name.to_string())
                .collect::<Vec<_>>(),
            vec!["a".to_string(), "b".to_string()]
        );
    }

    #[cfg(feature = "workspace-tests")]
    #[test]
    fn set_base_filter_composes_with_external_filter() {
        let scope = scope_with_generated_visibility(tools(&["a", "b", "c"]));
        let handle = scope.handle();

        // Base restricts to a and b
        scope
            .set_base_filter(ToolFilter::Allow(set(&["a", "b"])))
            .unwrap();

        // External further restricts to b and c
        handle
            .stage_external_filter(ToolFilter::Allow(set(&["b", "c"])))
            .unwrap();
        scope.apply_staged(tools(&["a", "b", "c"])).unwrap();

        // Most-restrictive: intersection = b only
        assert_eq!(
            scope
                .visible_tools()
                .iter()
                .map(|t| t.name.to_string())
                .collect::<Vec<_>>(),
            vec!["b".to_string()]
        );
    }

    #[test]
    fn inherited_metadata_key_is_distinct_from_external() {
        assert_ne!(
            super::INHERITED_TOOL_FILTER_METADATA_KEY,
            super::EXTERNAL_TOOL_FILTER_METADATA_KEY
        );
    }
}
