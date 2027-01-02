use std::collections::BTreeSet;
use std::fmt;
use std::str::FromStr;

use chrono::{DateTime, Utc};
use meerkat_core::SessionId;
use meerkat_core::auth::PrincipalId;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;

use crate::WorkGraphError;
pub use crate::machines::work_attention_lifecycle::WorkAttentionLifecycleMachineState as WorkAttentionMachineState;
pub use crate::machines::work_execution_lifecycle::WorkExecutionEvidenceKind;
pub use crate::machines::work_execution_lifecycle::WorkExecutionLifecycleMachineState as WorkExecutionMachineState;
pub use crate::machines::work_item_admission::WorkItemAdmissionMachineState as WorkItemAdmissionState;
use crate::machines::workgraph_lifecycle as wg_dsl;
pub use crate::machines::workgraph_lifecycle::WorkGraphLifecycleMachineState as WorkGraphMachineState;

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(transparent)]
pub struct WorkItemId(String);

impl WorkItemId {
    pub fn new(value: impl Into<String>) -> Result<Self, WorkGraphError> {
        validate_token("work item id", value.into()).map(Self)
    }

    pub fn generated() -> Self {
        Self(format!("work_{}", Uuid::now_v7()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(transparent)]
pub struct WorkAttentionBindingId(String);

impl WorkAttentionBindingId {
    pub fn new(value: impl Into<String>) -> Result<Self, WorkGraphError> {
        validate_token("work attention binding id", value.into()).map(Self)
    }

    pub fn generated() -> Self {
        Self(format!("attention_{}", Uuid::now_v7()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for WorkAttentionBindingId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for WorkAttentionBindingId {
    type Err = WorkGraphError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        Self::new(value)
    }
}

/// Stable identity for one WorkGraph-to-execution association.
///
/// Binding identity and target specification are immutable once inserted. The
/// generated execution-handoff machine state advances by CAS while the target
/// runtime remains the sole owner of run state and outputs.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(transparent)]
pub struct WorkExecutionBindingId(String);

impl WorkExecutionBindingId {
    pub fn new(value: impl Into<String>) -> Result<Self, WorkGraphError> {
        validate_token("work execution binding id", value.into()).map(Self)
    }

    pub fn generated() -> Self {
        Self(format!("execution_{}", Uuid::now_v7()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for WorkExecutionBindingId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for WorkExecutionBindingId {
    type Err = WorkGraphError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        Self::new(value)
    }
}

impl fmt::Display for WorkItemId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for WorkItemId {
    type Err = WorkGraphError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        Self::new(value)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(transparent)]
pub struct WorkNamespace(String);

impl WorkNamespace {
    pub fn new(value: impl Into<String>) -> Result<Self, WorkGraphError> {
        validate_token("work namespace", value.into()).map(Self)
    }

    pub fn default_namespace() -> Self {
        Self("default".to_string())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl Default for WorkNamespace {
    fn default() -> Self {
        Self::default_namespace()
    }
}

impl fmt::Display for WorkNamespace {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for WorkNamespace {
    type Err = WorkGraphError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        Self::new(value)
    }
}

/// Maximum byte length of a [`WorkAdmissionKey`], matching the mob
/// external-delivery idempotency key bound.
pub const WORK_ADMISSION_KEY_MAX_BYTES: usize = 512;

/// Caller-owned key that makes one work item admission exact and durable.
///
/// Within a realm and namespace the key admits at most one item. Repeating a
/// keyed create with the same request returns that item
/// ([`WorkAdmissionOutcome::Replayed`]); the same key with a different request
/// is a typed [`WorkAdmissionOutcome::Conflict`], never a silent duplicate or an
/// overwrite. The key is admission identity only: it grants no authority and is
/// not a display or provenance reference (use [`ExternalWorkRef`] for those).
///
/// Unlike [`WorkItemId`], the value must already be canonical: surrounding
/// whitespace is rejected rather than trimmed, so two distinct caller strings
/// can never collapse onto one admission.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(try_from = "String", into = "String")]
pub struct WorkAdmissionKey(String);

impl WorkAdmissionKey {
    pub fn new(value: impl Into<String>) -> Result<Self, WorkGraphError> {
        let value = value.into();
        if value.is_empty()
            || value.trim() != value
            || value.len() > WORK_ADMISSION_KEY_MAX_BYTES
            || value.chars().any(char::is_control)
        {
            return Err(WorkGraphError::InvalidInput(format!(
                "work admission key must be canonical nonempty text no longer than {WORK_ADMISSION_KEY_MAX_BYTES} bytes"
            )));
        }
        Ok(Self(value))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for WorkAdmissionKey {
    type Error = WorkGraphError;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        Self::new(value)
    }
}

impl From<WorkAdmissionKey> for String {
    fn from(value: WorkAdmissionKey) -> Self {
        value.0
    }
}

impl fmt::Display for WorkAdmissionKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Result of [`crate::WorkGraphService::create_idempotent`].
///
/// `Created` and `Replayed` both carry the one item admitted under the key.
/// A replay returns the item's current state (possibly advanced or terminal);
/// it is historical admission evidence, not a fresh creation or a claim.
#[derive(Debug, Clone, PartialEq)]
pub enum WorkAdmissionOutcome {
    /// The key was new: the item was created and its `Created` event appended.
    Created(WorkItem),
    /// The key was already admitted with an identical request. Nothing was
    /// written.
    Replayed(WorkItem),
    /// The key was already admitted with a different request. Nothing was
    /// written; `existing_item_id` names the item that owns the key.
    Conflict {
        admission_key: WorkAdmissionKey,
        existing_item_id: WorkItemId,
    },
}

impl WorkAdmissionOutcome {
    /// The admitted item for `Created`/`Replayed`; `None` for a conflict.
    pub fn item(&self) -> Option<&WorkItem> {
        match self {
            Self::Created(item) | Self::Replayed(item) => Some(item),
            Self::Conflict { .. } => None,
        }
    }
}

/// The exact identity of one keyed admission: its key and the canonical digest
/// of the complete scope-resolved creation request.
///
/// [`crate::WorkGraphService::admission_identity`] computes it without touching
/// the store, and a [`crate::WorkGraphAdmissionFence`] receives it so the host
/// can bind its current authority to this exact admission. Holding it grants no
/// creation, replay or namespace permission.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct WorkAdmission {
    pub key: WorkAdmissionKey,
    pub request_digest: String,
}

fn validate_token(name: &str, value: String) -> Result<String, WorkGraphError> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return Err(WorkGraphError::InvalidInput(format!(
            "{name} must not be empty"
        )));
    }
    if trimmed.chars().any(char::is_control) {
        return Err(WorkGraphError::InvalidInput(format!(
            "{name} must not contain control characters"
        )));
    }
    Ok(trimmed.to_string())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum WorkStatus {
    #[default]
    Open,
    InProgress,
    Blocked,
    Completed,
    Cancelled,
    Failed,
}

/// Policy applied when a direct child linked by a `parent` edge fails.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum FailedChildJoinPolicy {
    #[default]
    RequireSuccess,
    Propagate,
    Accept,
}

/// Policy applied when a direct child linked by a `parent` edge is cancelled.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum CancelledChildJoinPolicy {
    #[default]
    RequireSuccess,
    Propagate,
    Accept,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, Default)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum WorkPriority {
    Low,
    #[default]
    Medium,
    High,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum WorkEdgeKind {
    Blocks,
    Parent,
    Related,
    Supersedes,
    DerivedFrom,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum WorkOwnerKind {
    Principal,
    Agent,
    Session,
    Mob,
    Label,
}

impl WorkOwnerKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Principal => "principal",
            Self::Agent => "agent",
            Self::Session => "session",
            Self::Mob => "mob",
            Self::Label => "label",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct WorkOwnerKey {
    pub kind: WorkOwnerKind,
    pub id: String,
}

impl WorkOwnerKey {
    pub fn new(kind: WorkOwnerKind, id: impl Into<String>) -> Result<Self, WorkGraphError> {
        Ok(Self {
            kind,
            id: validate_token("work owner id", id.into())?,
        })
    }

    pub fn principal(id: impl Into<String>) -> Result<Self, WorkGraphError> {
        Self::new(WorkOwnerKind::Principal, id)
    }

    pub fn agent(id: impl Into<String>) -> Result<Self, WorkGraphError> {
        Self::new(WorkOwnerKind::Agent, id)
    }

    pub fn session(id: impl Into<String>) -> Result<Self, WorkGraphError> {
        Self::new(WorkOwnerKind::Session, id)
    }

    pub fn mob(id: impl Into<String>) -> Result<Self, WorkGraphError> {
        Self::new(WorkOwnerKind::Mob, id)
    }

    pub fn label(id: impl Into<String>) -> Result<Self, WorkGraphError> {
        Self::new(WorkOwnerKind::Label, id)
    }

    pub fn canonical(&self) -> String {
        format!("{}:{}", self.kind.as_str(), self.id)
    }

    /// The owner key of one mob member: kind `Agent`, id
    /// `mob/<mob_id>/agent/<agent_identity>`. This is the only shape a mob
    /// runtime lowers a member identity to, and the only shape a member's
    /// attention overlay resolution recognizes, so both segments must be
    /// non-empty and free of `/`.
    pub fn mob_agent(mob_id: &str, agent_identity: &str) -> Result<Self, WorkGraphError> {
        for (label, value) in [("mob_id", mob_id), ("agent_identity", agent_identity)] {
            if value.is_empty() || value.contains('/') {
                return Err(WorkGraphError::InvalidInput(format!(
                    "mob attention owner key {label} must be non-empty and must not contain '/'"
                )));
            }
        }
        Self::agent(format!("mob/{mob_id}/agent/{agent_identity}"))
    }

    /// The mob member this key names, when it has the [`Self::mob_agent`]
    /// shape. Any other agent key (or any non-agent kind) yields `None`.
    pub fn as_mob_agent(&self) -> Option<MobAgentOwner<'_>> {
        if self.kind != WorkOwnerKind::Agent {
            return None;
        }
        let (mob_id, agent_identity) = mob_agent_owner_id_parts(&self.id)?;
        Some(MobAgentOwner {
            mob_id,
            agent_identity,
        })
    }
}

/// Split a `mob/<mob_id>/agent/<agent_identity>` owner id into its two
/// segments. Returns `None` for any other shape, including empty segments or
/// segments that contain `/`.
pub fn mob_agent_owner_id_parts(owner_id: &str) -> Option<(&str, &str)> {
    let rest = owner_id.strip_prefix("mob/")?;
    let (mob_id, agent_identity) = rest.split_once("/agent/")?;
    if mob_id.is_empty()
        || agent_identity.is_empty()
        || mob_id.contains('/')
        || agent_identity.contains('/')
    {
        return None;
    }
    Some((mob_id, agent_identity))
}

/// A mob member named by a [`WorkOwnerKey::mob_agent`] key.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MobAgentOwner<'a> {
    pub mob_id: &'a str,
    pub agent_identity: &'a str,
}

impl MobAgentOwner<'_> {
    /// The WorkGraph realm a member of this mob builds in and resolves its
    /// attention bindings from (`mob.<mob_id>`, see
    /// `meerkat_core::mob_realm_id`). A binding that names this member but
    /// lives in another realm is never visible to the member.
    pub fn realm_id(&self) -> Result<String, WorkGraphError> {
        meerkat_core::mob_realm_id(self.mob_id)
            .map(|realm| realm.as_str().to_string())
            .map_err(|error| {
                WorkGraphError::InvalidInput(format!(
                    "mob '{}' has no valid WorkGraph realm: {error}",
                    self.mob_id
                ))
            })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct WorkOwner {
    pub key: WorkOwnerKey,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_name: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum WorkCompletionPolicy {
    #[default]
    SelfAttest,
    HostConfirmed,
    PrincipalConfirmed,
    Supervisor {
        owner_key: WorkOwnerKey,
    },
    ReviewerQuorum {
        #[cfg_attr(feature = "schema", schemars(range(min = 1, max = 64)))]
        threshold: u16,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum PublicGoalCompletionPolicy {
    #[default]
    SelfAttest,
}

impl From<PublicGoalCompletionPolicy> for WorkCompletionPolicy {
    fn from(policy: PublicGoalCompletionPolicy) -> Self {
        match policy {
            PublicGoalCompletionPolicy::SelfAttest => Self::SelfAttest,
        }
    }
}

impl WorkCompletionPolicy {
    pub fn requires_trusted_principal(&self) -> bool {
        matches!(
            self,
            Self::PrincipalConfirmed | Self::Supervisor { .. } | Self::ReviewerQuorum { .. }
        )
    }

    pub(crate) fn to_machine(&self) -> wg_dsl::WorkCompletionPolicy {
        match self {
            Self::SelfAttest => wg_dsl::WorkCompletionPolicy::SelfAttest,
            Self::HostConfirmed => wg_dsl::WorkCompletionPolicy::HostConfirmed,
            Self::PrincipalConfirmed => wg_dsl::WorkCompletionPolicy::PrincipalConfirmed,
            Self::Supervisor { .. } => wg_dsl::WorkCompletionPolicy::Supervisor,
            Self::ReviewerQuorum { .. } => wg_dsl::WorkCompletionPolicy::ReviewerQuorum,
        }
    }

    pub(crate) fn supervisor_owner_key(&self) -> Option<wg_dsl::WorkOwnerKey> {
        match self {
            Self::Supervisor { owner_key } => Some(work_owner_key_to_machine(owner_key)),
            _ => None,
        }
    }

    pub(crate) fn reviewer_quorum_threshold(&self) -> Option<u64> {
        match self {
            Self::ReviewerQuorum { threshold } => Some(u64::from(*threshold)),
            _ => None,
        }
    }

    pub(crate) fn from_machine(
        policy: wg_dsl::WorkCompletionPolicy,
        supervisor_owner_key: Option<wg_dsl::WorkOwnerKey>,
        reviewer_quorum_threshold: Option<u64>,
    ) -> Self {
        match policy {
            wg_dsl::WorkCompletionPolicy::SelfAttest => Self::SelfAttest,
            wg_dsl::WorkCompletionPolicy::HostConfirmed => Self::HostConfirmed,
            wg_dsl::WorkCompletionPolicy::PrincipalConfirmed => Self::PrincipalConfirmed,
            wg_dsl::WorkCompletionPolicy::Supervisor => Self::Supervisor {
                owner_key: supervisor_owner_key
                    .map(work_owner_key_from_machine)
                    .unwrap_or_else(|| WorkOwnerKey {
                        kind: WorkOwnerKind::Principal,
                        id: "supervisor".to_string(),
                    }),
            },
            wg_dsl::WorkCompletionPolicy::ReviewerQuorum => Self::ReviewerQuorum {
                threshold: reviewer_quorum_threshold
                    .and_then(|threshold| u16::try_from(threshold).ok())
                    .unwrap_or(1),
            },
        }
    }
}

impl WorkOwner {
    pub fn new(key: WorkOwnerKey) -> Self {
        Self {
            key,
            display_name: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct WorkClaim {
    pub owner: WorkOwner,
    /// Revision emitted by the claim transition. Keeps a later claim by
    /// the same owner distinct, even within one clock tick. Older stores
    /// have no such witness until the next claim.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub claim_revision: Option<u64>,
    pub claimed_at: DateTime<Utc>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lease_expires_at: Option<DateTime<Utc>>,
    /// Durable witness that the expired lease fact has already been emitted.
    /// This is observation provenance, not a second lease authority.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expiry_observed_at: Option<DateTime<Utc>>,
}

/// Public upper bound for relative WorkGraph claim leases. Absolute leases
/// remain supported, but callers must choose exactly one lease representation.
pub const MAX_WORK_CLAIM_LEASE_SECONDS: u64 =
    meerkat_core::WorkGraphAttentionHostKeys::MAX_INTERVAL_SECONDS;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct ExternalWorkRef {
    pub kind: String,
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
}

/// Typed classification of confirmation evidence.
///
/// This is the canonical signal the `WorkGraphLifecycleMachine` consumes to
/// decide completion-policy satisfaction. The producer
/// (`confirmation_evidence_for_policy`) sets this field; the raw
/// [`WorkEvidenceRef::kind`] string remains only as opaque provenance/display
/// and is never re-read to classify evidence for the satisfaction decision.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, Default,
)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum WorkEvidenceKind {
    /// Generic / self-attested evidence that does not satisfy any
    /// confirmation policy on its own.
    #[default]
    SelfAttest,
    HostConfirmation,
    PrincipalConfirmation,
    SupervisorConfirmation,
    ReviewerConfirmation,
}

impl WorkEvidenceKind {
    pub(crate) fn to_machine(self) -> wg_dsl::WorkEvidenceKind {
        match self {
            Self::SelfAttest => wg_dsl::WorkEvidenceKind::SelfAttest,
            Self::HostConfirmation => wg_dsl::WorkEvidenceKind::HostConfirmation,
            Self::PrincipalConfirmation => wg_dsl::WorkEvidenceKind::PrincipalConfirmation,
            Self::SupervisorConfirmation => wg_dsl::WorkEvidenceKind::SupervisorConfirmation,
            Self::ReviewerConfirmation => wg_dsl::WorkEvidenceKind::ReviewerConfirmation,
        }
    }

    /// Parse a reserved confirmation classification out of the opaque
    /// provenance/display [`WorkEvidenceRef::kind`] string at the ingress
    /// boundary. The recognized reserved literals map 1:1 onto a confirmation
    /// variant; the generic `"self_attest"` literal and every other string
    /// (including the empty string) carry no reserved confirmation and yield
    /// `None`. This is the single place the opaque string is classified — every
    /// downstream decision reads the typed classification, not the string.
    pub(crate) fn from_kind_str(kind: &str) -> Option<Self> {
        match kind {
            "host_confirmation" => Some(Self::HostConfirmation),
            "principal_confirmation" => Some(Self::PrincipalConfirmation),
            "supervisor_confirmation" => Some(Self::SupervisorConfirmation),
            "reviewer_confirmation" => Some(Self::ReviewerConfirmation),
            _ => None,
        }
    }

    /// Whether this classification is a reserved confirmation that may only be
    /// stamped by the trusted goal-confirm producer. Generic
    /// [`WorkEvidenceKind::SelfAttest`] evidence is never reserved.
    pub(crate) fn is_reserved_confirmation(self) -> bool {
        !matches!(self, Self::SelfAttest)
    }

    /// Project the typed classification into the machine-owned confirmation
    /// observation the `WorkGraphLifecycleMachine` consumes. Generic
    /// self-attested evidence projects to the `Other` observation; the
    /// empty-display case is handled separately by the caller.
    pub(crate) fn to_confirmation_observation(self) -> wg_dsl::WorkConfirmationEvidenceObservation {
        match self {
            Self::SelfAttest => wg_dsl::WorkConfirmationEvidenceObservation::Other,
            Self::HostConfirmation => wg_dsl::WorkConfirmationEvidenceObservation::HostConfirmation,
            Self::PrincipalConfirmation => {
                wg_dsl::WorkConfirmationEvidenceObservation::PrincipalConfirmation
            }
            Self::SupervisorConfirmation => {
                wg_dsl::WorkConfirmationEvidenceObservation::SupervisorConfirmation
            }
            Self::ReviewerConfirmation => {
                wg_dsl::WorkConfirmationEvidenceObservation::ReviewerConfirmation
            }
        }
    }
}

/// A typed pointer to evidence for a work item. Evidence is append-only:
/// nothing edits or removes a ref, and a later ref can withdraw earlier ones
/// by listing their ids in `withdraws`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct WorkEvidenceRef {
    /// Opaque provenance/display label for the evidence. It is parsed into the
    /// typed confirmation classification at the ingress boundary only; no
    /// completion-policy satisfaction decision re-reads this string. The typed
    /// [`WorkEvidenceRef::confirmation_kind`] is the authoritative carrier.
    pub kind: String,
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,
    /// Typed confirmation classification set by the trusted producer. Drives the
    /// machine-owned completion-policy satisfaction decision. Generic evidence
    /// leaves this unset (treated as `SelfAttest`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub confirmation_kind: Option<WorkEvidenceKind>,
    /// Typed identity of the confirming owner for supervisor/reviewer
    /// confirmations. Set by the trusted producer; the machine records distinct
    /// owners per confirmation kind.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub confirming_owner_key: Option<WorkOwnerKey>,
    /// Typed execution provenance stamped only by the execution bridge. The
    /// opaque `id` remains a display/dedup projection and is never interpreted
    /// as mutation authority.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "schema", schemars(with = "Option<String>"))]
    pub execution_binding_id: Option<WorkExecutionBindingId>,
    /// Ids of earlier evidence refs on the same item that this ref withdraws.
    /// A ref is withdrawn when a later ref on the item lists its id; nothing
    /// is edited or removed. A withdrawal names only earlier refs, never its
    /// own id or another withdrawal; confirmation and execution evidence can
    /// neither be withdrawn nor withdraw. Omitted when empty, so a ref without
    /// withdrawals keeps its encoding.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub withdraws: BTreeSet<String>,
}

impl WorkEvidenceRef {
    /// Generic evidence of `kind` with `id`: no label, summary or
    /// withdrawals, and no confirmation or execution provenance.
    ///
    /// The struct is `#[non_exhaustive]`, so code outside this crate builds a
    /// ref here and sets the rest with the `with_*` builders or the public
    /// fields. Generic evidence paths refuse confirmation and execution
    /// provenance; only the trusted goal-confirm and execution-bridge
    /// producers set them. [`WorkItem::is_evidence_withdrawn`] reads
    /// withdrawals.
    pub fn new(kind: impl Into<String>, id: impl Into<String>) -> Self {
        Self {
            kind: kind.into(),
            id: id.into(),
            label: None,
            summary: None,
            confirmation_kind: None,
            confirming_owner_key: None,
            execution_binding_id: None,
            withdraws: BTreeSet::new(),
        }
    }

    /// Set the human label.
    pub fn with_label(mut self, label: impl Into<String>) -> Self {
        self.label = Some(label.into());
        self
    }

    /// Set the short explanation.
    pub fn with_summary(mut self, summary: impl Into<String>) -> Self {
        self.summary = Some(summary.into());
        self
    }

    /// Set the ids of earlier evidence on the same item that this ref
    /// withdraws (see [`WorkEvidenceRef::withdraws`]).
    pub fn with_withdraws<I, S>(mut self, ids: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        self.withdraws = ids.into_iter().map(Into::into).collect();
        self
    }

    /// The effective typed confirmation classification carried by this evidence,
    /// considering BOTH carriers: the typed [`WorkEvidenceRef::confirmation_kind`]
    /// field (authoritative when set) and the reserved confirmation literals that
    /// may be encoded only in the opaque [`WorkEvidenceRef::kind`] string at
    /// ingress. Returns `None` for generic self-attested evidence.
    ///
    /// This is the single typed read every confirmation decision uses, so a
    /// reserved classification surfaces regardless of which carrier the caller
    /// supplied — closing the gap where the machine honored a forged
    /// `confirmation_kind` while the guards inspected only the `kind` string.
    pub(crate) fn confirmation_classification(&self) -> Option<WorkEvidenceKind> {
        self.confirmation_kind
            .filter(|kind| kind.is_reserved_confirmation())
            .or_else(|| WorkEvidenceKind::from_kind_str(&self.kind))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct WorkItemRef {
    pub realm_id: String,
    pub namespace: WorkNamespace,
    pub item_id: WorkItemId,
}

/// Durable target-runtime principal under which one execution attempt was
/// admitted. Recovery must re-present this exact authority rather than inherit
/// the ambient principal of whichever host happens to reconcile the binding.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum WorkExecutionAuthority {
    TargetOwner,
    Principal { principal_id: PrincipalId },
}

impl WorkExecutionAuthority {
    pub fn principal(principal_id: PrincipalId) -> Self {
        Self::Principal { principal_id }
    }

    fn validate(&self) -> Result<(), WorkGraphError> {
        match self {
            Self::TargetOwner => Ok(()),
            Self::Principal { .. } => Ok(()),
        }
    }
}

/// Exact execution identity bound to a durable WorkGraph commitment.
///
/// This enum intentionally carries stable domain identifiers and canonical
/// input bytes, never process-local handles. The target runtime remains the
/// sole owner of execution status and outputs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum WorkExecutionTarget {
    MobFlow {
        mob_id: String,
        flow_id: String,
        flow_config_digest: String,
        run_id: String,
        execution_authority: WorkExecutionAuthority,
        activation_params: Value,
    },
}

impl WorkExecutionTarget {
    const MAX_ACTIVATION_PARAMS_BYTES: usize = 64 * 1024;

    pub fn mob_flow(
        mob_id: impl Into<String>,
        flow_id: impl Into<String>,
        flow_config_digest: impl Into<String>,
        run_id: impl Into<String>,
        execution_authority: WorkExecutionAuthority,
        activation_params: Value,
    ) -> Result<Self, WorkGraphError> {
        let mob_id = validate_token("mob id", mob_id.into())?;
        let flow_id = validate_token("flow id", flow_id.into())?;
        let flow_config_digest =
            validate_sha256_digest("Flow run config digest", flow_config_digest.into())?;
        let run_id = validate_token("flow run id", run_id.into())?;
        execution_authority.validate()?;
        Self::validate_activation_params(&activation_params)?;
        Ok(Self::MobFlow {
            mob_id,
            flow_id,
            flow_config_digest,
            run_id,
            execution_authority,
            activation_params,
        })
    }

    pub fn run_id(&self) -> &str {
        match self {
            Self::MobFlow { run_id, .. } => run_id,
        }
    }

    fn validate_activation_params(value: &Value) -> Result<(), WorkGraphError> {
        let bytes = serde_json::to_vec(value).map_err(|error| {
            WorkGraphError::InvalidInput(format!(
                "Flow activation parameters are not serializable: {error}"
            ))
        })?;
        if bytes.len() > Self::MAX_ACTIVATION_PARAMS_BYTES {
            return Err(WorkGraphError::InvalidInput(format!(
                "Flow activation parameters exceed the {} byte durable binding limit",
                Self::MAX_ACTIVATION_PARAMS_BYTES
            )));
        }
        Ok(())
    }
}

/// Durable association between one WorkGraph item and one execution attempt.
///
/// Retries form a single append-only chain through `supersedes`. The binding
/// specification is immutable. Only `machine_state` advances, by
/// CAS through `WorkExecutionLifecycleMachine`. There is no copied execution
/// status here: reconciliation always reads the target runtime's canonical run
/// state. Evidence projection is deduplicated by [`Self::evidence_id`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct WorkExecutionBinding {
    pub binding_id: WorkExecutionBindingId,
    pub work_ref: WorkItemRef,
    pub target: WorkExecutionTarget,
    pub idempotency_key: String,
    pub correlation_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub supersedes: Option<WorkExecutionBindingId>,
    #[cfg_attr(feature = "schema", schemars(with = "WorkExecutionMachineStateSchema"))]
    pub machine_state: WorkExecutionMachineState,
    pub created_at: DateTime<Utc>,
}

#[cfg(feature = "schema")]
#[derive(schemars::JsonSchema)]
#[allow(dead_code)]
struct WorkExecutionMachineStateSchema {
    lifecycle_phase: String,
    binding_id: String,
    run_id: String,
    revision: u64,
    last_failure_detail: Option<String>,
    evidence_kind: Option<String>,
}

impl WorkExecutionBinding {
    const MAX_IDEMPOTENCY_KEY_BYTES: usize = 256;

    pub fn evidence_id(&self) -> String {
        format!("work_execution:{}", self.binding_id)
    }

    pub(crate) fn validate(&self) -> Result<(), WorkGraphError> {
        validate_token(
            "work execution idempotency key",
            self.idempotency_key.clone(),
        )?;
        if self.idempotency_key.len() > Self::MAX_IDEMPOTENCY_KEY_BYTES {
            return Err(WorkGraphError::InvalidInput(format!(
                "work execution idempotency key exceeds {} bytes",
                Self::MAX_IDEMPOTENCY_KEY_BYTES
            )));
        }
        let correlation = Uuid::parse_str(&self.correlation_id).map_err(|_| {
            WorkGraphError::InvalidInput(
                "work execution correlation id must be a canonical UUID".to_string(),
            )
        })?;
        if correlation.is_nil() || correlation.to_string() != self.correlation_id {
            return Err(WorkGraphError::InvalidInput(
                "work execution correlation id must be a canonical non-nil UUID".to_string(),
            ));
        }
        match &self.target {
            WorkExecutionTarget::MobFlow {
                mob_id,
                flow_id,
                flow_config_digest,
                run_id,
                execution_authority,
                activation_params,
            } => {
                validate_token("mob id", mob_id.clone())?;
                validate_token("flow id", flow_id.clone())?;
                validate_sha256_digest("Flow run config digest", flow_config_digest.clone())?;
                validate_token("flow run id", run_id.clone())?;
                execution_authority.validate()?;
                WorkExecutionTarget::validate_activation_params(activation_params)?;
            }
        }
        Ok(())
    }

    /// Whether two projections describe the same immutable execution attempt.
    ///
    /// Stores call this independently of the service so a direct trait caller
    /// cannot rewrite authority-bearing identity while advancing machine state.
    pub(crate) fn has_same_immutable_spec(&self, other: &Self) -> bool {
        self.binding_id == other.binding_id
            && self.work_ref == other.work_ref
            && self.target == other.target
            && self.idempotency_key == other.idempotency_key
            && self.correlation_id == other.correlation_id
            && self.supersedes == other.supersedes
            && self.created_at == other.created_at
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkExecutionEvidenceProjection {
    pub kind: WorkExecutionEvidenceKind,
    pub label: Option<String>,
    pub summary: Option<String>,
}

fn validate_sha256_digest(name: &str, value: String) -> Result<String, WorkGraphError> {
    let valid = value.len() == "sha256:".len() + 64
        && value.strip_prefix("sha256:").is_some_and(|hex| {
            hex.bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
        });
    if !valid {
        return Err(WorkGraphError::InvalidInput(format!(
            "{name} must be a canonical lowercase SHA-256 digest"
        )));
    }
    Ok(value)
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum WorkAttentionTarget {
    Session { session_id: SessionId },
    LoweredOwner { owner_key: WorkOwnerKey },
}

impl WorkAttentionTarget {
    pub fn owner_key(&self) -> Result<WorkOwnerKey, WorkGraphError> {
        match self {
            Self::Session { session_id } => WorkOwnerKey::session(session_id.to_string()),
            Self::LoweredOwner { owner_key } => Ok(owner_key.clone()),
        }
    }

    /// Canonical query/uniqueness key for an attention target. This string is
    /// persisted as an indexed store column and backs the
    /// active-binding-per-target invariant, so it must be stable and
    /// injective over the target vocabulary.
    pub fn target_key(&self) -> String {
        match self {
            Self::Session { session_id } => format!("session:{session_id}"),
            Self::LoweredOwner { owner_key } => {
                format!("owner:{}:{}", owner_key.kind.as_str(), owner_key.id)
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum GoalAttentionTarget {
    Session { session_id: SessionId },
    Owner { owner_key: WorkOwnerKey },
}

impl GoalAttentionTarget {
    pub fn to_attention_target(&self) -> WorkAttentionTarget {
        match self {
            Self::Session { session_id } => WorkAttentionTarget::Session {
                session_id: session_id.clone(),
            },
            Self::Owner { owner_key } => WorkAttentionTarget::LoweredOwner {
                owner_key: owner_key.clone(),
            },
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum WorkAttentionMode {
    #[default]
    Pursue,
    Coordinate,
    Review,
    Falsify,
    Judge,
    Observe,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "state", rename_all = "snake_case")]
// `status_key()` below mirrors this serde tag vocabulary; keep them in sync.
pub enum WorkAttentionStatus {
    #[default]
    Active,
    Paused {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        until: Option<DateTime<Utc>>,
    },
    Superseded,
    Stopped,
}

impl WorkAttentionStatus {
    /// Canonical status key persisted as an indexed store column (SQL query
    /// pushdown + the active-binding-per-target occupancy guard). Mirrors the
    /// serde `state` tag vocabulary.
    pub fn status_key(&self) -> &'static str {
        match self {
            Self::Active => "active",
            Self::Paused { .. } => "paused",
            Self::Superseded => "superseded",
            Self::Stopped => "stopped",
        }
    }

    /// Terminal statuses are eligible for store pruning: no lifecycle
    /// transition leads out of them.
    pub fn is_terminal(&self) -> bool {
        matches!(self, Self::Superseded | Self::Stopped)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum AttentionDelegatedAuthority {
    #[default]
    AddEvidence,
    CloseOwnReviewItem,
    RequestClosure,
    CloseIfPolicyAllows,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct AttentionProjectionPolicy {
    #[serde(default = "default_projection_max_text_chars")]
    pub max_text_chars: u32,
    #[serde(default = "default_include_parent_context")]
    pub include_parent_context: bool,
}

fn default_include_parent_context() -> bool {
    true
}

impl Default for AttentionProjectionPolicy {
    fn default() -> Self {
        Self {
            max_text_chars: default_projection_max_text_chars(),
            include_parent_context: true,
        }
    }
}

fn default_projection_max_text_chars() -> u32 {
    4096
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct WorkAttentionBinding {
    pub binding_id: WorkAttentionBindingId,
    pub work_ref: WorkItemRef,
    pub target: WorkAttentionTarget,
    pub mode: WorkAttentionMode,
    pub status: WorkAttentionStatus,
    #[serde(default = "default_work_attention_machine_state")]
    #[cfg_attr(feature = "schema", schemars(with = "WorkAttentionMachineStateSchema"))]
    pub machine_state: WorkAttentionMachineState,
    pub delegated_authority: AttentionDelegatedAuthority,
    #[serde(default)]
    pub projection_policy: AttentionProjectionPolicy,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[cfg(feature = "schema")]
#[derive(schemars::JsonSchema)]
#[allow(dead_code)]
struct WorkAttentionMachineStateSchema {
    lifecycle_phase: String,
    revision: u64,
    paused_until_utc_ms: Option<u64>,
    superseded_by_binding_key: Option<String>,
    terminal_at_utc_ms: Option<u64>,
}

fn default_work_attention_machine_state() -> WorkAttentionMachineState {
    WorkAttentionMachineState::default()
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct WorkItem {
    pub id: WorkItemId,
    pub realm_id: String,
    pub namespace: WorkNamespace,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    pub status: WorkStatus,
    #[serde(default)]
    pub completion_policy: WorkCompletionPolicy,
    #[serde(default)]
    pub failed_child_join_policy: FailedChildJoinPolicy,
    #[serde(default)]
    pub cancelled_child_join_policy: CancelledChildJoinPolicy,
    pub priority: WorkPriority,
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub labels: BTreeSet<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner: Option<WorkOwner>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub claim: Option<WorkClaim>,
    pub machine_state: WorkGraphMachineState,
    pub revision: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub due_at: Option<DateTime<Utc>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub not_before: Option<DateTime<Utc>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub snoozed_until: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub terminal_at: Option<DateTime<Utc>>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub external_refs: Vec<ExternalWorkRef>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub evidence_refs: Vec<WorkEvidenceRef>,
}

// Chrono writes UTC timestamps in RFC 3339. Use its dedicated parser
// for the SQLite row. Escaped strings and other spellings fall back to
// the regular item and target readers in row_item_with_targets.
#[cfg(not(target_arch = "wasm32"))]
fn stored_time<'de, D: serde::Deserializer<'de>>(d: D) -> Result<DateTime<Utc>, D::Error> {
    DateTime::parse_from_rfc3339(<&str>::deserialize(d)?)
        .map(|dt| dt.to_utc())
        .map_err(serde::de::Error::custom)
}

#[cfg(not(target_arch = "wasm32"))]
fn optional_stored_time<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<Option<DateTime<Utc>>, D::Error> {
    Option::<&str>::deserialize(d)?
        .map(DateTime::parse_from_rfc3339)
        .transpose()
        .map(|dt| dt.map(|dt| dt.to_utc()))
        .map_err(serde::de::Error::custom)
}

// The SQLite row carries the item's fields and its targets side by side.
// Give serde a flat field list for each reader so it can stream the row
// directly into the typed fields without buffering every value for flatten.
// The bare WorkItem reader still ignores targets, even invalid ones.
macro_rules! work_item_wire {
    ($($(#[$attr:meta])* $field:ident: $ty:ty $(=> $stored_reader:literal)?,)*) => {
        #[derive(Deserialize)]
        struct WorkItemWire {
            $($(#[$attr])* $field: $ty,)*
        }

        #[cfg(not(target_arch = "wasm32"))]
        #[derive(Deserialize)]
        pub(crate) struct StoredWorkItemWire {
            $($(#[$attr])* $(#[serde(deserialize_with = $stored_reader)])? $field: $ty,)*
            #[serde(default, deserialize_with = "optional_stored_time")]
            finish_by: Option<DateTime<Utc>>,
            #[serde(default)]
            wait_note: Option<crate::targets::WorkWaitNote>,
        }

        #[cfg(not(target_arch = "wasm32"))]
        impl StoredWorkItemWire {
            pub(crate) fn into_parts<E: serde::de::Error>(
                self,
            ) -> Result<(WorkItem, crate::targets::WorkItemTargets), E> {
                let wire = WorkItemWire { $($field: self.$field,)* };
                let targets = crate::targets::WorkItemTargets {
                    finish_by: self.finish_by,
                    wait_note: self.wait_note,
                };
                Ok((WorkItem::from_wire(wire)?, targets))
            }
        }
    };
}

work_item_wire! {
    id: WorkItemId,
    realm_id: String,
    namespace: WorkNamespace,
    title: String,
    #[serde(default)]
    description: Option<String>,
    status: WorkStatus,
    #[serde(default)]
    completion_policy: WorkCompletionPolicy,
    #[serde(default)]
    failed_child_join_policy: FailedChildJoinPolicy,
    #[serde(default)]
    cancelled_child_join_policy: CancelledChildJoinPolicy,
    priority: WorkPriority,
    #[serde(default)]
    labels: BTreeSet<String>,
    #[serde(default)]
    owner: Option<WorkOwner>,
    #[serde(default)]
    claim: Option<WorkClaim>,
    #[serde(default)]
    machine_state: Option<WorkGraphMachineState>,
    revision: u64,
    #[serde(default)]
    due_at: Option<DateTime<Utc>> => "optional_stored_time",
    #[serde(default)]
    not_before: Option<DateTime<Utc>> => "optional_stored_time",
    #[serde(default)]
    snoozed_until: Option<DateTime<Utc>> => "optional_stored_time",
    created_at: DateTime<Utc> => "stored_time",
    updated_at: DateTime<Utc> => "stored_time",
    #[serde(default)]
    terminal_at: Option<DateTime<Utc>> => "optional_stored_time",
    #[serde(default)]
    external_refs: Vec<ExternalWorkRef>,
    #[serde(default)]
    evidence_refs: Vec<WorkEvidenceRef>,
}

impl<'de> Deserialize<'de> for WorkItem {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        Self::from_wire(WorkItemWire::deserialize(deserializer)?)
    }
}

impl WorkItem {
    fn from_wire<E: serde::de::Error>(mut wire: WorkItemWire) -> Result<Self, E> {
        let machine_state = wire.machine_state.take().ok_or_else(|| {
            serde::de::Error::custom(
                "WorkItem is missing `machine_state`: lifecycle/revision authority is machine-owned \
                 and cannot be reconstructed from projected fields",
            )
        })?;
        Ok(Self {
            id: wire.id,
            realm_id: wire.realm_id,
            namespace: wire.namespace,
            title: wire.title,
            description: wire.description,
            status: wire.status,
            completion_policy: wire.completion_policy,
            failed_child_join_policy: wire.failed_child_join_policy,
            cancelled_child_join_policy: wire.cancelled_child_join_policy,
            priority: wire.priority,
            labels: wire.labels,
            owner: wire.owner,
            claim: wire.claim,
            machine_state,
            revision: wire.revision,
            due_at: wire.due_at,
            not_before: wire.not_before,
            snoozed_until: wire.snoozed_until,
            created_at: wire.created_at,
            updated_at: wire.updated_at,
            terminal_at: wire.terminal_at,
            external_refs: wire.external_refs,
            evidence_refs: wire.evidence_refs,
        })
    }
}

impl WorkItem {
    /// Whether the evidence ref at `index` in [`WorkItem::evidence_refs`] is
    /// withdrawn: a later ref on this item lists its id in
    /// [`WorkEvidenceRef::withdraws`]. The read is positional. A withdrawal
    /// covers every earlier ref with the id, and a ref added after it with
    /// the same id is not withdrawn, so adding evidence again reinstates it.
    /// A withdrawn ref stays in `evidence_refs`. `false` for an index past the
    /// end.
    pub fn is_evidence_withdrawn(&self, index: usize) -> bool {
        let Some(evidence) = self.evidence_refs.get(index) else {
            return false;
        };
        self.evidence_refs
            .iter()
            .skip(index + 1)
            .any(|later| later.withdraws.contains(&evidence.id))
    }
}

#[cfg(feature = "schema")]
impl schemars::JsonSchema for WorkItem {
    // NOTE (K21): this manual schema inlines the composite field shapes
    // (`owner`, `claim`, `completion_policy`, `external_refs`,
    // `evidence_refs`). The SDK generator's inline-object promotion pass
    // (tools/sdk-codegen/generate.py) dedupes them by structural content
    // against the derived sibling schemas (`WorkOwnerKey`,
    // `WorkCompletionPolicy`, `WorkEvidenceRef`); keep these inline copies
    // structurally identical to the derived shapes or the generator will
    // mint `WorkItem*`-named twins (visible in the regen diff and the
    // promotion report).
    fn schema_name() -> std::borrow::Cow<'static, str> {
        "WorkItem".into()
    }

    fn json_schema(_generator: &mut schemars::SchemaGenerator) -> schemars::Schema {
        schemars::json_schema!({
            "type": "object",
            "required": [
                "id",
                "realm_id",
                "namespace",
                "title",
                "status",
                "completion_policy",
                "failed_child_join_policy",
                "cancelled_child_join_policy",
                "priority",
                "machine_state",
                "revision",
                "created_at",
                "updated_at"
            ],
            "properties": {
                "id": { "type": "string" },
                "realm_id": { "type": "string" },
                "namespace": { "type": "string" },
                "title": { "type": "string" },
                "description": { "type": ["string", "null"] },
                "status": {
                    "type": "string",
                    "enum": ["open", "in_progress", "blocked", "completed", "cancelled", "failed"]
                },
                "completion_policy": {
                    "oneOf": [
                        {
                            "type": "object",
                            "required": ["kind"],
                            "properties": { "kind": { "type": "string", "const": "self_attest" } }
                        },
                        {
                            "type": "object",
                            "required": ["kind"],
                            "properties": { "kind": { "type": "string", "const": "host_confirmed" } }
                        },
                        {
                            "type": "object",
                            "required": ["kind"],
                            "properties": { "kind": { "type": "string", "const": "principal_confirmed" } }
                        },
                        {
                            "type": "object",
                            "required": ["kind", "owner_key"],
                            "properties": {
                                "kind": { "type": "string", "const": "supervisor" },
                                "owner_key": {
                                    "type": "object",
                                    "required": ["kind", "id"],
                                    "properties": {
                                        "kind": {
                                            "type": "string",
                                            "enum": ["principal", "agent", "session", "mob", "label"]
                                        },
                                        "id": { "type": "string" }
                                    }
                                }
                            }
                        },
                        {
                            "type": "object",
                            "required": ["kind", "threshold"],
                            "properties": {
                                "kind": { "type": "string", "const": "reviewer_quorum" },
                                "threshold": { "type": "integer", "format": "uint16", "minimum": 1, "maximum": 64 }
                            }
                        }
                    ]
                },
                "failed_child_join_policy": {
                    "type": "string",
                    "enum": ["require_success", "propagate", "accept"]
                },
                "cancelled_child_join_policy": {
                    "type": "string",
                    "enum": ["require_success", "propagate", "accept"]
                },
                "priority": {
                    "type": "string",
                    "enum": ["low", "medium", "high"]
                },
                "labels": {
                    "type": "array",
                    "uniqueItems": true,
                    "items": { "type": "string" }
                },
                "owner": {
                    "anyOf": [
                        {
                            "type": "object",
                            "required": ["key"],
                            "properties": {
                                "key": {
                                    "type": "object",
                                    "required": ["kind", "id"],
                                    "properties": {
                                        "kind": {
                                            "type": "string",
                                            "enum": ["principal", "agent", "session", "mob", "label"]
                                        },
                                        "id": { "type": "string" }
                                    }
                                },
                                "display_name": { "type": ["string", "null"] }
                            }
                        },
                        { "type": "null" }
                    ]
                },
                "claim": {
                    "anyOf": [
                        {
                            "type": "object",
                            "required": ["owner", "claimed_at"],
                            "properties": {
                                "owner": {
                                    "type": "object",
                                    "required": ["key"],
                                    "properties": {
                                        "key": {
                                            "type": "object",
                                            "required": ["kind", "id"],
                                            "properties": {
                                                "kind": {
                                                    "type": "string",
                                                    "enum": ["principal", "agent", "session", "mob", "label"]
                                                },
                                                "id": { "type": "string" }
                                            }
                                        },
                                        "display_name": { "type": ["string", "null"] }
                                    }
                                },
                                "claim_revision": { "type": ["integer", "null"], "format": "uint64", "minimum": 0 },
                                "claimed_at": { "type": "string", "format": "date-time" },
                                "lease_expires_at": { "type": ["string", "null"], "format": "date-time" },
                                "expiry_observed_at": { "type": ["string", "null"], "format": "date-time" }
                            }
                        },
                        { "type": "null" }
                    ]
                },
                "machine_state": {
                    "type": "object",
                    "description": "Catalog-generated WorkGraphLifecycleMachine state projection."
                },
                "revision": { "type": "integer", "format": "uint64", "minimum": 0 },
                "due_at": { "type": ["string", "null"], "format": "date-time" },
                "not_before": { "type": ["string", "null"], "format": "date-time" },
                "snoozed_until": { "type": ["string", "null"], "format": "date-time" },
                "created_at": { "type": "string", "format": "date-time" },
                "updated_at": { "type": "string", "format": "date-time" },
                "terminal_at": { "type": ["string", "null"], "format": "date-time" },
                "external_refs": {
                    "type": "array",
                    "items": {
                        "type": "object",
                        "required": ["kind", "id"],
                        "properties": {
                            "kind": { "type": "string" },
                            "id": { "type": "string" },
                            "url": { "type": ["string", "null"] }
                        }
                    }
                },
                "evidence_refs": {
                    "type": "array",
                    "items": {
                        "type": "object",
                        "required": ["kind", "id"],
                        "properties": {
                            "kind": { "type": "string" },
                            "id": { "type": "string" },
                            "label": { "type": ["string", "null"] },
                            "summary": { "type": ["string", "null"] },
                            "confirmation_kind": {
                                "anyOf": [
                                    {
                                        "oneOf": [
                                            {
                                                "type": "string",
                                                "enum": [
                                                    "host_confirmation",
                                                    "principal_confirmation",
                                                    "supervisor_confirmation",
                                                    "reviewer_confirmation"
                                                ]
                                            },
                                            { "type": "string", "const": "self_attest" }
                                        ]
                                    },
                                    { "type": "null" }
                                ]
                            },
                            "confirming_owner_key": {
                                "anyOf": [
                                    {
                                        "type": "object",
                                        "required": ["kind", "id"],
                                        "properties": {
                                            "kind": {
                                                "type": "string",
                                                "enum": ["principal", "agent", "session", "mob", "label"]
                                            },
                                            "id": { "type": "string" }
                                        }
                                    },
                                    { "type": "null" }
                                ]
                            },
                            "execution_binding_id": {
                                "type": ["string", "null"]
                            },
                            "withdraws": {
                                "type": "array",
                                "uniqueItems": true,
                                "items": { "type": "string" }
                            }
                        }
                    }
                }
            }
        })
    }
}

pub(crate) fn work_lifecycle_state_from_status(status: WorkStatus) -> wg_dsl::WorkLifecycleState {
    match status {
        WorkStatus::Open => wg_dsl::WorkLifecycleState::Open,
        WorkStatus::InProgress => wg_dsl::WorkLifecycleState::InProgress,
        WorkStatus::Blocked => wg_dsl::WorkLifecycleState::Blocked,
        WorkStatus::Completed => wg_dsl::WorkLifecycleState::Completed,
        WorkStatus::Cancelled => wg_dsl::WorkLifecycleState::Cancelled,
        WorkStatus::Failed => wg_dsl::WorkLifecycleState::Failed,
    }
}

pub(crate) fn work_owner_kind_to_machine(kind: WorkOwnerKind) -> wg_dsl::WorkOwnerKind {
    match kind {
        WorkOwnerKind::Principal => wg_dsl::WorkOwnerKind::Principal,
        WorkOwnerKind::Agent => wg_dsl::WorkOwnerKind::Agent,
        WorkOwnerKind::Session => wg_dsl::WorkOwnerKind::Session,
        WorkOwnerKind::Mob => wg_dsl::WorkOwnerKind::Mob,
        WorkOwnerKind::Label => wg_dsl::WorkOwnerKind::Label,
    }
}

pub(crate) fn work_owner_key_to_machine(owner: &WorkOwnerKey) -> wg_dsl::WorkOwnerKey {
    wg_dsl::WorkOwnerKey {
        kind: work_owner_kind_to_machine(owner.kind),
        id: owner.id.clone(),
    }
}

fn work_owner_key_from_machine(owner: wg_dsl::WorkOwnerKey) -> WorkOwnerKey {
    let kind = match owner.kind {
        wg_dsl::WorkOwnerKind::Principal => WorkOwnerKind::Principal,
        wg_dsl::WorkOwnerKind::Agent => WorkOwnerKind::Agent,
        wg_dsl::WorkOwnerKind::Session => WorkOwnerKind::Session,
        wg_dsl::WorkOwnerKind::Mob => WorkOwnerKind::Mob,
        wg_dsl::WorkOwnerKind::Label => WorkOwnerKind::Label,
    };
    WorkOwnerKey { kind, id: owner.id }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct WorkEdge {
    pub realm_id: String,
    pub namespace: WorkNamespace,
    pub kind: WorkEdgeKind,
    pub from_id: WorkItemId,
    pub to_id: WorkItemId,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum WorkGraphEventKind {
    Created,
    Updated,
    ReadinessObserved,
    Claimed,
    Released,
    Blocked,
    Unblocked,
    Closed,
    Linked,
    EvidenceAdded,
    AttentionCreated,
    AttentionUpdated,
    ExecutionBound,
    ExecutionTransitioned,
}

/// Typed transition facts recorded by the same durable commit as the mutation
/// that first observes them. These are ledger facts, not wake instructions.
/// Schedule may cause an observing mutation, but WorkGraph never owns a timer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum WorkGraphFact {
    ItemReady {
        item_id: WorkItemId,
        item_revision: u64,
    },
    LeaseExpired {
        item_id: WorkItemId,
        expired_owner: WorkOwnerKey,
        lease_expires_at: DateTime<Utc>,
        observed_at: DateTime<Utc>,
    },
    NamespaceTerminal {
        namespace: WorkNamespace,
        observed_at: DateTime<Utc>,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct WorkGraphEvent {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seq: Option<i64>,
    pub realm_id: String,
    pub namespace: WorkNamespace,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub item_id: Option<WorkItemId>,
    pub kind: WorkGraphEventKind,
    pub at: DateTime<Utc>,
    #[serde(default, skip_serializing_if = "Value::is_null")]
    pub payload: Value,
    /// Facts atomically observed by this mutation. A fact is never appended by
    /// a read-only query or by an observability projection after commit.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub facts: Vec<WorkGraphFact>,
}

impl WorkGraphEvent {
    pub fn item(
        realm_id: String,
        namespace: WorkNamespace,
        item_id: WorkItemId,
        kind: WorkGraphEventKind,
        at: DateTime<Utc>,
        payload: Value,
    ) -> Self {
        Self {
            seq: None,
            realm_id,
            namespace,
            item_id: Some(item_id),
            kind,
            at,
            payload,
            facts: Vec::new(),
        }
    }

    pub fn graph(
        realm_id: String,
        namespace: WorkNamespace,
        kind: WorkGraphEventKind,
        at: DateTime<Utc>,
        payload: Value,
    ) -> Self {
        Self {
            seq: None,
            realm_id,
            namespace,
            item_id: None,
            kind,
            at,
            payload,
            facts: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct CreateWorkItemRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub realm_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub namespace: Option<WorkNamespace>,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default)]
    pub priority: WorkPriority,
    #[serde(default)]
    pub completion_policy: WorkCompletionPolicy,
    #[serde(default)]
    pub failed_child_join_policy: FailedChildJoinPolicy,
    #[serde(default)]
    pub cancelled_child_join_policy: CancelledChildJoinPolicy,
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub labels: BTreeSet<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub due_at: Option<DateTime<Utc>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub not_before: Option<DateTime<Utc>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub snoozed_until: Option<DateTime<Utc>>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub external_refs: Vec<ExternalWorkRef>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub evidence_refs: Vec<WorkEvidenceRef>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<WorkStatus>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct UpdateWorkItemRequest {
    pub id: WorkItemId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub realm_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub namespace: Option<WorkNamespace>,
    pub expected_revision: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub priority: Option<WorkPriority>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub completion_policy: Option<WorkCompletionPolicy>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub labels: Option<BTreeSet<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub due_at: Option<DateTime<Utc>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub not_before: Option<DateTime<Utc>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub snoozed_until: Option<DateTime<Utc>>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub external_refs: Vec<ExternalWorkRef>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct PolicyEscalateRequest {
    pub id: WorkItemId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub realm_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub namespace: Option<WorkNamespace>,
    pub expected_revision: u64,
    pub authority_projection: AttentionContextProjection,
    pub completion_policy: WorkCompletionPolicy,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct ClaimWorkItemRequest {
    pub id: WorkItemId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub realm_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub namespace: Option<WorkNamespace>,
    pub expected_revision: u64,
    pub owner: WorkOwner,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lease_seconds: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lease_expires_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct ReleaseWorkItemRequest {
    pub id: WorkItemId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub realm_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub namespace: Option<WorkNamespace>,
    pub expected_revision: u64,
}

/// Schedule-owned sweeps and other trusted hosts use this to ask WorkGraph to
/// observe one row at a supplied observation time. WorkGraph validates expiry
/// from the durable claim row and commits the release plus `LeaseExpired` fact;
/// it never schedules or wakes itself.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct ObserveLeaseExpiryRequest {
    pub id: WorkItemId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub realm_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub namespace: Option<WorkNamespace>,
    pub expected_revision: u64,
    pub observed_at: DateTime<Utc>,
}

/// Trusted host observation of a time-dependent ready transition. Schedule may
/// invoke this as a sweep target, while WorkGraph validates all non-time ledger
/// conditions and commits `ItemReady` atomically. WorkGraph owns no wake loop.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct ObserveReadinessRequest {
    pub id: WorkItemId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub realm_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub namespace: Option<WorkNamespace>,
    pub expected_revision: u64,
    pub observed_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct CloseWorkItemRequest {
    pub id: WorkItemId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub realm_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub namespace: Option<WorkNamespace>,
    pub expected_revision: u64,
    #[serde(default = "default_terminal_status")]
    pub status: WorkStatus,
}

fn default_terminal_status() -> WorkStatus {
    WorkStatus::Completed
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct LinkWorkItemsRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub realm_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub namespace: Option<WorkNamespace>,
    pub kind: WorkEdgeKind,
    pub from_id: WorkItemId,
    pub to_id: WorkItemId,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct AddEvidenceRequest {
    pub id: WorkItemId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub realm_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub namespace: Option<WorkNamespace>,
    pub expected_revision: u64,
    pub evidence: WorkEvidenceRef,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct GoalCreateRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub realm_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub namespace: Option<WorkNamespace>,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    pub target: GoalAttentionTarget,
    #[serde(default)]
    pub mode: WorkAttentionMode,
    #[serde(default)]
    pub completion_policy: WorkCompletionPolicy,
    #[serde(default)]
    pub failed_child_join_policy: FailedChildJoinPolicy,
    #[serde(default)]
    pub cancelled_child_join_policy: CancelledChildJoinPolicy,
    #[serde(default)]
    pub priority: WorkPriority,
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub labels: BTreeSet<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub due_at: Option<DateTime<Utc>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub not_before: Option<DateTime<Utc>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub snoozed_until: Option<DateTime<Utc>>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub external_refs: Vec<ExternalWorkRef>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub evidence_refs: Vec<WorkEvidenceRef>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<WorkStatus>,
    #[serde(default)]
    pub delegated_authority: AttentionDelegatedAuthority,
    #[serde(default)]
    pub projection_policy: AttentionProjectionPolicy,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct PublicGoalCreateRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub realm_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub namespace: Option<WorkNamespace>,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    pub target: GoalAttentionTarget,
    #[serde(default)]
    pub mode: WorkAttentionMode,
    #[serde(default)]
    pub completion_policy: PublicGoalCompletionPolicy,
    #[serde(default)]
    pub failed_child_join_policy: FailedChildJoinPolicy,
    #[serde(default)]
    pub cancelled_child_join_policy: CancelledChildJoinPolicy,
    #[serde(default)]
    pub priority: WorkPriority,
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub labels: BTreeSet<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub due_at: Option<DateTime<Utc>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub not_before: Option<DateTime<Utc>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub snoozed_until: Option<DateTime<Utc>>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub external_refs: Vec<ExternalWorkRef>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub evidence_refs: Vec<WorkEvidenceRef>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<WorkStatus>,
    #[serde(default)]
    pub delegated_authority: AttentionDelegatedAuthority,
    #[serde(default)]
    pub projection_policy: AttentionProjectionPolicy,
}

impl From<PublicGoalCreateRequest> for GoalCreateRequest {
    fn from(request: PublicGoalCreateRequest) -> Self {
        Self {
            realm_id: request.realm_id,
            namespace: request.namespace,
            title: request.title,
            description: request.description,
            target: request.target,
            mode: request.mode,
            completion_policy: request.completion_policy.into(),
            failed_child_join_policy: request.failed_child_join_policy,
            cancelled_child_join_policy: request.cancelled_child_join_policy,
            priority: request.priority,
            labels: request.labels,
            due_at: request.due_at,
            not_before: request.not_before,
            snoozed_until: request.snoozed_until,
            external_refs: request.external_refs,
            evidence_refs: request.evidence_refs,
            status: request.status,
            delegated_authority: request.delegated_authority,
            projection_policy: request.projection_policy,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct GoalCreateResult {
    pub item: WorkItem,
    pub attention: WorkAttentionBinding,
}

/// Bind goal attention to an already durable WorkGraph item. The item revision
/// and attention row are checked/inserted in one store transaction.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct GoalBindExistingRequest {
    pub item_id: WorkItemId,
    pub expected_item_revision: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub realm_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub namespace: Option<WorkNamespace>,
    pub target: GoalAttentionTarget,
    #[serde(default)]
    pub mode: WorkAttentionMode,
    #[serde(default)]
    pub delegated_authority: AttentionDelegatedAuthority,
    #[serde(default)]
    pub projection_policy: AttentionProjectionPolicy,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct GoalStatusRequest {
    pub binding_id: WorkAttentionBindingId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub realm_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub namespace: Option<WorkNamespace>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct GoalStatusResult {
    pub item: WorkItem,
    pub attention: WorkAttentionBinding,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct GoalConfirmRequest {
    pub binding_id: WorkAttentionBindingId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub realm_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub namespace: Option<WorkNamespace>,
    pub expected_revision: u64,
    pub evidence: WorkEvidenceRef,
    #[serde(skip)]
    #[cfg_attr(feature = "schema", schemars(skip))]
    pub principal: Option<WorkOwnerKey>,
    #[serde(skip)]
    #[cfg_attr(feature = "schema", schemars(skip))]
    pub trusted_principal: Option<WorkOwnerKey>,
}

impl GoalConfirmRequest {
    /// Promote an already-authenticated host principal into the service authority field.
    pub fn with_trusted_principal(mut self, principal: Option<WorkOwnerKey>) -> Self {
        if self.trusted_principal.is_none() {
            self.trusted_principal = principal;
        }
        self
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct GoalConfirmResult {
    pub item: WorkItem,
    pub attention: WorkAttentionBinding,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct GoalRequestCloseRequest {
    pub binding_id: WorkAttentionBindingId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub realm_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub namespace: Option<WorkNamespace>,
    pub expected_revision: u64,
    #[serde(default)]
    pub status: GoalTerminalStatus,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum GoalTerminalStatus {
    #[default]
    Completed,
    Cancelled,
    Failed,
}

impl From<GoalTerminalStatus> for WorkStatus {
    fn from(status: GoalTerminalStatus) -> Self {
        match status {
            GoalTerminalStatus::Completed => Self::Completed,
            GoalTerminalStatus::Cancelled => Self::Cancelled,
            GoalTerminalStatus::Failed => Self::Failed,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct PublicGoalRequestCloseRequest {
    pub binding_id: WorkAttentionBindingId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub realm_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub namespace: Option<WorkNamespace>,
    pub expected_revision: u64,
    #[serde(default)]
    pub status: GoalTerminalStatus,
}

impl From<PublicGoalRequestCloseRequest> for GoalRequestCloseRequest {
    fn from(request: PublicGoalRequestCloseRequest) -> Self {
        Self {
            binding_id: request.binding_id,
            realm_id: request.realm_id,
            namespace: request.namespace,
            expected_revision: request.expected_revision,
            status: request.status,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct GoalRequestCloseResult {
    pub item: WorkItem,
    pub attention: WorkAttentionBinding,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct AttentionListRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub realm_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub namespace: Option<WorkNamespace>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<WorkAttentionTarget>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<WorkAttentionStatus>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct AttentionListResult {
    pub attention: Vec<WorkAttentionBinding>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct AttentionBindingRequest {
    pub binding_id: WorkAttentionBindingId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub realm_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub namespace: Option<WorkNamespace>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct AttentionPauseRequest {
    pub binding_id: WorkAttentionBindingId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub realm_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub namespace: Option<WorkNamespace>,
    pub expected_revision: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub until: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct AttentionResumeRequest {
    pub binding_id: WorkAttentionBindingId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub realm_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub namespace: Option<WorkNamespace>,
    pub expected_revision: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct AttentionReassignRequest {
    pub binding_id: WorkAttentionBindingId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub realm_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub namespace: Option<WorkNamespace>,
    pub expected_revision: u64,
    pub authority_projection: AttentionContextProjection,
    pub target: GoalAttentionTarget,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct AttentionBindingResult {
    pub attention: WorkAttentionBinding,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct AttentionReassignResult {
    pub previous: WorkAttentionBinding,
    pub attention: WorkAttentionBinding,
}

/// Break-glass host-plane reassignment (host API only — never exposed on the
/// agent tool surface or any wire catalog). WorkGraphs are agent-operated;
/// the agent-native transfer is a coordinate-mode agent executing the move.
/// This request exists for the one case the graph cannot heal agent-natively:
/// a binding stuck on a wedged/retired agent with no coordinator holding
/// authority over it. It carries mandatory attribution and is audit-logged in
/// the workgraph event stream.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BreakGlassAttentionReassignRequest {
    pub binding_id: WorkAttentionBindingId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub realm_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub namespace: Option<WorkNamespace>,
    pub expected_revision: u64,
    pub target: GoalAttentionTarget,
    /// Authenticated principal performing the break-glass move. Recorded in
    /// the audit event; must identify a human/host operator, not an agent.
    pub principal: String,
    /// Operator-supplied justification. Recorded in the audit event.
    pub reason: String,
}

/// Break-glass release of a work item's claim (host-plane only, never on the
/// agent tool surface or any wire catalog): an operator hands back a claim
/// it does not own, such as one whose owner is gone or one with no lease to
/// end. It carries mandatory attribution and is audit-logged in the
/// workgraph event stream with the claim it released.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BreakGlassReleaseWorkItemRequest {
    pub id: WorkItemId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub realm_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub namespace: Option<WorkNamespace>,
    pub expected_revision: u64,
    /// Authenticated principal performing the break-glass release. Recorded
    /// in the audit event; must identify a human/host operator, not an agent.
    pub principal: String,
}

/// Prune request for TERMINAL (superseded/stopped) attention bindings. The
/// event stream keeps the full audit history; pruning removes only the
/// binding rows, which otherwise grow monotonically with reassignment churn.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct AttentionPruneRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub realm_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub namespace: Option<WorkNamespace>,
    /// Only prune bindings last updated strictly before this instant; `None`
    /// prunes every terminal binding in scope.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub updated_before: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AttentionPruneResult {
    pub pruned: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum AttentionContinueOutcome {
    Accepted,
    Deduplicated,
    Rejected,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct AttentionContinueResult {
    pub outcome: AttentionContinueOutcome,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub existing_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct AttentionProjectionRequest {
    pub binding_id: WorkAttentionBindingId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub realm_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub namespace: Option<WorkNamespace>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct AttentionProjectionResult {
    pub projection: AttentionContextProjection,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct AttentionContextProjection {
    pub binding_id: WorkAttentionBindingId,
    pub work_ref: WorkItemRef,
    pub mode: WorkAttentionMode,
    pub binding_revision: u64,
    pub item_revision: u64,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub parent_refs: Vec<WorkItemRef>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub parent_context: Vec<AttentionProjectionParentContext>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub evidence_refs: Vec<WorkEvidenceRef>,
    pub authority: ProjectedAttentionAuthority,
    pub text: AttentionProjectionText,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct AttentionProjectionParentContext {
    pub work_ref: WorkItemRef,
    pub status: WorkStatus,
    pub revision: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct ProjectedAttentionAuthority {
    pub can_get: bool,
    pub can_add_evidence: bool,
    pub can_release: bool,
    pub can_update: bool,
    pub can_block: bool,
    pub can_create: bool,
    pub can_link: bool,
    pub can_link_parent: bool,
    pub can_link_related: bool,
    pub can_link_derived_from: bool,
    #[serde(default)]
    pub can_close_own_review_item: bool,
    pub can_close_if_policy_allows: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct AttentionProjectionText {
    pub title: String,
    pub rendered: String,
    pub truncated: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct WorkItemFilter {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub realm_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub namespace: Option<WorkNamespace>,
    #[serde(default)]
    pub all_namespaces: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub statuses: Vec<WorkStatus>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub labels: Vec<String>,
    #[serde(default)]
    pub include_terminal: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<usize>,
    /// Continue a walk: the `next_cursor` the previous page of this read
    /// returned. The page holds the rows after the cursor's position, in the
    /// same order.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cursor: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct WorkExecutionBindingFilter {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub realm_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub namespace: Option<WorkNamespace>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub item_id: Option<WorkItemId>,
    #[serde(default)]
    pub current_only: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<usize>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct ReadyWorkFilter {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub realm_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub namespace: Option<WorkNamespace>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub labels: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<usize>,
    /// Continue a walk: the `next_cursor` the previous page of this read
    /// returned. The page holds the rows after the cursor's position, in the
    /// same order.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cursor: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct WorkGraphSnapshotFilter {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub realm_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub namespace: Option<WorkNamespace>,
    #[serde(default)]
    pub all_namespaces: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub statuses: Vec<WorkStatus>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub labels: Vec<String>,
    #[serde(default)]
    pub include_terminal: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<usize>,
    /// Continue a walk: the `next_cursor` the previous page of this read
    /// returned. The page holds the rows after the cursor's position, in the
    /// same order.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cursor: Option<String>,
}

/// Parameters identifying a single WorkGraph item by id within an optional
/// realm/namespace scope (`workgraph/get`).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct WorkGraphIdParams {
    pub id: WorkItemId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub realm_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub namespace: Option<WorkNamespace>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct WorkGraphSnapshot {
    pub realm_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub namespace: Option<WorkNamespace>,
    pub all_namespaces: bool,
    pub captured_at: DateTime<Utc>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub event_high_water_mark: Option<i64>,
    pub items: Vec<WorkItem>,
    pub edges: Vec<WorkEdge>,
    #[serde(default)]
    pub attention: Vec<WorkAttentionBinding>,
    pub ready_item_ids: Vec<WorkItemId>,
    /// Items that matched the filter in this snapshot, before the cursor and
    /// `limit` cut them. Absent only from a server that predates the field.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub total_items: Option<usize>,
    /// Matching items exist after the last item returned. Absent only from a
    /// server that predates the field, which does not mean the page is
    /// complete.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub truncated: Option<bool>,
    /// Pass back as `cursor` for the next page. Present exactly when
    /// `truncated` is true, except on a `limit: 0` page, which returns only
    /// the totals.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_cursor: Option<String>,
    /// The event ledger's high-water mark when the walk began: the first
    /// page's own `event_high_water_mark`, then carried by the cursor. Absent
    /// when the ledger had no event then, and from a server that predates the
    /// field.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub anchor_event_seq: Option<i64>,
    /// The ledger has moved past `anchor_event_seq`: an item can have
    /// changed or appeared since the walk began, and a later page can miss
    /// it. `events` with `after_seq` set to `anchor_event_seq` names every
    /// such item. Absent only from a server that predates the field.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub changed_since_anchor: Option<bool>,
}

/// One page of work items: `list` (most recently updated first) or `ready`
/// (priority, then creation time, then id).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct WorkGraphItemsResponse {
    pub items: Vec<WorkItem>,
    /// Items that matched the filter at this read (for `ready`, the ready
    /// items), before the cursor and `limit` cut them. Absent only from a
    /// server that predates the field.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub total_items: Option<usize>,
    /// Matching items exist after the last item returned. Absent only from a
    /// server that predates the field, which does not mean the page is
    /// complete.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub truncated: Option<bool>,
    /// Pass back as `cursor` for the next page. Present exactly when
    /// `truncated` is true, except on a `limit: 0` page, which returns only
    /// the totals.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_cursor: Option<String>,
    /// The event ledger's high-water mark when the walk began: read before
    /// the first page's rows, then carried by the cursor. Absent when the
    /// ledger had no event then, and from a server that predates the field.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub anchor_event_seq: Option<i64>,
    /// The ledger has moved past `anchor_event_seq`: an item can have
    /// changed or appeared since the walk began, and a later page can miss
    /// it. `events` with `after_seq` set to `anchor_event_seq` names every
    /// such item. Absent only from a server that predates the field.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub changed_since_anchor: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct WorkGraphEventsResponse {
    pub events: Vec<WorkGraphEvent>,
    /// Matching events exist after the last event returned. Absent only from
    /// a server that predates the field, which does not mean the page is
    /// complete.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub truncated: Option<bool>,
    /// Pass back as `after_seq` for the next page: the `seq` of the last
    /// event returned. Present exactly when `truncated` is true, except on a
    /// `limit: 0` page.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_after_seq: Option<i64>,
    /// The ledger's highest sequence in the namespace at this read, internal
    /// execution events included, so it can pass the last public event.
    /// Absent when the ledger is empty, and from a server that predates the
    /// field.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub event_high_water_mark: Option<i64>,
}

#[cfg(test)]
#[allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]
mod tests {
    use super::*;
    use crate::machine::WorkGraphMachine;

    fn machine_item() -> WorkItem {
        WorkGraphMachine::create_item(
            CreateWorkItemRequest {
                title: "deserialize-authority".to_string(),
                ..Default::default()
            },
            "realm".to_string(),
            WorkNamespace::default(),
            Utc::now(),
        )
        .expect("machine create_item")
        .0
    }

    #[test]
    fn work_item_round_trip_preserves_machine_state() {
        let item = machine_item();
        let json = serde_json::to_string(&item).expect("serialize work item");
        let decoded: WorkItem = serde_json::from_str(&json).expect("deserialize work item");
        assert_eq!(
            decoded, item,
            "round-trip must preserve the whole work item"
        );
        assert_eq!(
            decoded.machine_state, item.machine_state,
            "round-trip must preserve machine-owned lifecycle authority verbatim"
        );
    }

    #[test]
    fn work_item_without_machine_state_fails_closed() {
        let item = machine_item();
        let mut value = serde_json::to_value(&item).expect("serialize work item to value");
        value
            .as_object_mut()
            .expect("work item json object")
            .remove("machine_state");

        let result: Result<WorkItem, _> = serde_json::from_value(value);
        let err = result.expect_err(
            "deserializing a WorkItem without machine_state must fail closed, \
             never fabricate lifecycle/revision authority from projected fields",
        );
        assert!(
            err.to_string().contains("machine_state"),
            "fail-closed error must cite the missing machine_state authority, got: {err}"
        );
    }

    #[test]
    fn evidence_ref_constructor_sets_no_provenance_and_keeps_the_encoding() {
        let evidence = WorkEvidenceRef::new("finding", "e1");
        assert!(evidence.label.is_none() && evidence.summary.is_none());
        assert!(evidence.confirmation_kind.is_none());
        assert!(evidence.confirming_owner_key.is_none());
        assert!(evidence.execution_binding_id.is_none());
        assert!(evidence.withdraws.is_empty());
        assert_eq!(
            serde_json::to_value(&evidence).expect("serialize evidence"),
            serde_json::json!({ "kind": "finding", "id": "e1" }),
            "a ref that withdraws nothing encodes as before the field existed"
        );

        let withdrawing = WorkEvidenceRef::new("finding", "e3")
            .with_label("correction")
            .with_summary("replaces two readings")
            .with_withdraws(["e2", "e1", "e2"]);
        assert_eq!(
            serde_json::to_value(&withdrawing).expect("serialize evidence"),
            serde_json::json!({
                "kind": "finding",
                "id": "e3",
                "label": "correction",
                "summary": "replaces two readings",
                "withdraws": ["e1", "e2"]
            })
        );
    }

    fn item_with_evidence(evidence_refs: Vec<WorkEvidenceRef>) -> WorkItem {
        WorkGraphMachine::create_item(
            CreateWorkItemRequest {
                title: "withdrawal reads".to_string(),
                evidence_refs,
                ..Default::default()
            },
            "realm".to_string(),
            WorkNamespace::default(),
            Utc::now(),
        )
        .expect("machine create_item")
        .0
    }

    #[test]
    fn evidence_withdrawal_reads_by_position() {
        let finding = |id: &str| WorkEvidenceRef::new("finding", id);
        let withdrawal = |id: &str| WorkEvidenceRef::new("finding", id).with_withdraws(["e1"]);
        let withdrawn = |item: &WorkItem| -> Vec<bool> {
            (0..=item.evidence_refs.len())
                .map(|index| item.is_evidence_withdrawn(index))
                .collect()
        };

        // A withdrawal covers every earlier ref with the id and no later one:
        // adding the id again reinstates it. The index past the end reads
        // false.
        let item = item_with_evidence(vec![
            finding("e1"),
            finding("e1"),
            withdrawal("w1"),
            finding("e1"),
        ]);
        assert_eq!(withdrawn(&item), [true, true, false, false, false]);

        // Two withdrawals of one id: the ref reads withdrawn, and neither
        // withdrawal does.
        let item = item_with_evidence(vec![finding("e1"), withdrawal("w1"), withdrawal("w2")]);
        assert_eq!(withdrawn(&item), [true, false, false, false]);
    }

    /// Guard: the hand-written `WorkItem` schema inlines the evidence shape,
    /// and the SDK generator reuses the derived `WorkEvidenceRef` type for it
    /// only while the two agree (otherwise it mints a `WorkItem*` twin). The
    /// inline properties are the derived ones, and `withdraws` has the
    /// derived shape.
    #[cfg(feature = "schema")]
    #[test]
    fn manual_work_item_schema_inlines_the_derived_evidence_shape() {
        let derived =
            serde_json::to_value(schemars::schema_for!(WorkEvidenceRef)).expect("derived schema");
        let manual = serde_json::to_value(schemars::schema_for!(WorkItem)).expect("manual schema");
        let inline = &manual["properties"]["evidence_refs"]["items"];
        let property_names = |schema: &serde_json::Value| -> BTreeSet<String> {
            schema["properties"]
                .as_object()
                .expect("schema properties")
                .keys()
                .cloned()
                .collect()
        };
        assert_eq!(property_names(inline), property_names(&derived));

        let mut derived_withdraws = derived["properties"]["withdraws"].clone();
        derived_withdraws
            .as_object_mut()
            .expect("derived withdraws schema")
            .remove("description");
        assert_eq!(inline["properties"]["withdraws"], derived_withdraws);
    }
}
