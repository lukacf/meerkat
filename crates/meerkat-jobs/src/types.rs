use std::fmt;

use meerkat_core::{SessionId, ToolCredentialContextRef};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::DetachedJobError;
use crate::machines::detached_job as dsl;

macro_rules! string_id {
    ($(#[$meta:meta])* $name:ident, $label:literal) => {
        $(#[$meta])*
        #[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
        #[serde(transparent)]
        pub struct $name(String);

        impl $name {
            pub fn new(value: impl Into<String>) -> Result<Self, DetachedJobError> {
                let value = value.into();
                let trimmed = value.trim();
                if trimmed.is_empty() || trimmed.chars().any(char::is_control) {
                    return Err(DetachedJobError::InvalidInput(format!(
                        "{} must be non-empty and contain no control characters",
                        $label
                    )));
                }
                Ok(Self(trimmed.to_string()))
            }

            pub fn as_str(&self) -> &str {
                &self.0
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(self.as_str())
            }
        }
    };
}

string_id!(JobId, "job id");
string_id!(AttemptId, "attempt id");
string_id!(WorkerId, "worker id");
string_id!(JobSubmissionKey, "job submission key");
string_id!(CanonicalArgumentsHash, "canonical arguments hash");
string_id!(CheckpointRef, "checkpoint reference");
string_id!(RunnerHandleRef, "runner handle reference");
string_id!(RunnerSpecificationRef, "runner specification reference");
string_id!(JobResultRef, "job result reference");
string_id!(JobFailureCode, "job failure code");
string_id!(
    /// The mob member a detached job was started for
    /// ([`JobSpec::origin_member_id`]). A host that runs mobs records the
    /// member delivery address
    /// `rt:mob-member:{mob}:{incarnation}:{identity}:{generation}` (before
    /// 0.9.4, `rt:member:{mob}:{identity}:{generation}`) of the member whose
    /// current session submitted the job, and the job's runtime deliveries
    /// then follow that member incarnation across a repoint to a successor
    /// session. Any other value is an opaque id.
    OriginMemberId,
    "origin member id"
);
string_id!(NotificationId, "notification id");
string_id!(NotificationIdempotencyKey, "notification idempotency key");
string_id!(
    PredicateDeliveryIdempotencyKey,
    "predicate delivery idempotency key"
);
string_id!(JobSubscriptionId, "job subscription id");

/// Stable identity of one Schedule-owned predicate realization.
///
/// The idempotency key is unique only inside the owning job. The occurrence
/// and runnable fields are persisted with it so accidental reuse for a
/// different effect fails closed instead of silently deduplicating.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PredicateDeliveryIdentity {
    idempotency_key: PredicateDeliveryIdempotencyKey,
    occurrence_id: String,
    runnable: String,
}

impl PredicateDeliveryIdentity {
    pub fn new(
        idempotency_key: PredicateDeliveryIdempotencyKey,
        occurrence_id: impl Into<String>,
        runnable: impl Into<String>,
    ) -> Result<Self, DetachedJobError> {
        if idempotency_key.as_str().len() > 4 * 1_024 {
            return Err(DetachedJobError::InvalidInput(
                "predicate delivery idempotency key exceeds the 4096-byte limit".into(),
            ));
        }
        Ok(Self {
            idempotency_key,
            occurrence_id: validate_bounded_component(
                "predicate delivery occurrence id",
                occurrence_id.into(),
                4 * 1_024,
            )?,
            runnable: validate_bounded_component(
                "predicate delivery runnable",
                runnable.into(),
                4 * 1_024,
            )?,
        })
    }

    pub fn idempotency_key(&self) -> &PredicateDeliveryIdempotencyKey {
        &self.idempotency_key
    }

    pub fn occurrence_id(&self) -> &str {
        &self.occurrence_id
    }

    pub fn runnable(&self) -> &str {
        &self.runnable
    }
}

impl JobId {
    pub fn generated() -> Self {
        Self(format!("job_{}", Uuid::now_v7()))
    }
}

/// Realm-qualified durable job identity used by cross-domain composition.
///
/// A bare [`JobId`] is intentionally insufficient at Schedule, WorkGraph, and
/// session-await boundaries: those callers must carry the realm that owns the
/// job and fail closed rather than searching across realms.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct JobReference {
    realm_id: String,
    job_id: JobId,
}

impl JobReference {
    pub fn new(realm_id: impl Into<String>, job_id: JobId) -> Result<Self, DetachedJobError> {
        let realm_id = realm_id.into();
        if realm_id.trim() != realm_id {
            return Err(DetachedJobError::InvalidInput(
                "job reference realm id must be canonical".into(),
            ));
        }
        Ok(Self {
            realm_id: validate_component("job reference realm id", realm_id)?,
            job_id,
        })
    }

    pub fn realm_id(&self) -> &str {
        &self.realm_id
    }

    pub fn job_id(&self) -> &JobId {
        &self.job_id
    }
}

impl AttemptId {
    pub fn generated() -> Self {
        Self(format!("attempt_{}", Uuid::now_v7()))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct ExecutionIntentId(String);

impl ExecutionIntentId {
    pub fn new() -> Self {
        Self(format!("intent_{}", Uuid::now_v7()))
    }

    pub fn from_string(value: impl Into<String>) -> Result<Self, DetachedJobError> {
        Ok(Self(validate_component(
            "execution intent id",
            value.into(),
        )?))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl Default for ExecutionIntentId {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct InteractionLineageId(String);

impl InteractionLineageId {
    pub fn new() -> Self {
        Self(format!("interaction_{}", Uuid::now_v7()))
    }

    pub fn from_string(value: impl Into<String>) -> Result<Self, DetachedJobError> {
        Ok(Self(validate_component(
            "interaction lineage id",
            value.into(),
        )?))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl Default for InteractionLineageId {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct FenceToken(u64);

impl FenceToken {
    pub const ZERO: Self = Self(0);

    pub const fn new(value: u64) -> Self {
        Self(value)
    }

    pub const fn get(self) -> u64 {
        self.0
    }
}

impl fmt::Display for FenceToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolIdentity {
    name: String,
    version: String,
}

impl ToolIdentity {
    pub fn new(
        name: impl Into<String>,
        version: impl Into<String>,
    ) -> Result<Self, DetachedJobError> {
        Ok(Self {
            name: validate_component("tool name", name.into())?,
            version: validate_component("tool version", version.into())?,
        })
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn version(&self) -> &str {
        &self.version
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunnerIdentity {
    name: String,
    version: String,
}

impl RunnerIdentity {
    pub fn new(
        name: impl Into<String>,
        version: impl Into<String>,
    ) -> Result<Self, DetachedJobError> {
        Ok(Self {
            name: validate_component("runner name", name.into())?,
            version: validate_component("runner version", version.into())?,
        })
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn version(&self) -> &str {
        &self.version
    }
}

fn validate_component(label: &str, value: String) -> Result<String, DetachedJobError> {
    let trimmed = value.trim();
    if trimmed.is_empty() || trimmed.chars().any(char::is_control) {
        return Err(DetachedJobError::InvalidInput(format!(
            "{label} must be non-empty and contain no control characters"
        )));
    }
    Ok(trimmed.to_string())
}

fn validate_bounded_component(
    label: &str,
    value: String,
    max_bytes: usize,
) -> Result<String, DetachedJobError> {
    let value = validate_component(label, value)?;
    if value.len() > max_bytes {
        return Err(DetachedJobError::InvalidInput(format!(
            "{label} exceeds the {max_bytes}-byte limit"
        )));
    }
    Ok(value)
}

pub type RestartClass = dsl::DetachedJobRestartClass;
pub type JobPhase = dsl::DetachedJobPhase;
pub type JobTerminalKind = dsl::DetachedJobTerminalKind;
/// Why a queued job has not been claimed: the scope whose limit on running
/// jobs held it at its last capacity judgement.
pub type JobCapacityWait = dsl::DetachedJobCapacityWait;

/// Why a job's cancel was requested, where the request named a cause (a fact
/// of the job's own record). A request that names none, a caller's own
/// cancel, has no value here.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum JobCancelCause {
    /// The session the job was started from was archived.
    OriginSessionArchived,
}

impl JobCancelCause {
    /// The cause as its stable word.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::OriginSessionArchived => "origin_session_archived",
        }
    }
}

impl From<dsl::DetachedJobCancelCause> for JobCancelCause {
    fn from(value: dsl::DetachedJobCancelCause) -> Self {
        match value {
            dsl::DetachedJobCancelCause::OriginSessionArchived => Self::OriginSessionArchived,
        }
    }
}

/// Whether the host event of a job's end was emitted (a fact of the job's
/// own record, so it outlives the session registration that emitted it).
pub type JobEndHostEvent = dsl::DetachedJobEndHostEvent;

/// What claiming the host event of a job's end answered.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum JobEndHostEventClaim {
    /// The record held the event as not emitted and now holds it as
    /// emitted: the caller emits it.
    RecordedNow,
    /// The record already held the event as emitted: it is not emitted
    /// again.
    RecordedBefore,
    /// The record was written before this fact existed. Nothing is known of
    /// its event, and none is emitted on a guess.
    Untracked,
}

/// Who applies a job's terminal outcome to the runtime that awaits it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum JobTerminalApplication {
    /// The delivery owner applies the terminal row to every subscription.
    #[default]
    Subscribers,
    /// The in-process producer applies the terminal itself and re-derives it
    /// from the job store after a crash. Its runtime delivery row is committed
    /// already acknowledged, so no delivery sink ever runs for it.
    Producer,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JobSpec {
    pub realm_id: String,
    pub origin_session_id: SessionId,
    /// The mob member the job was started for. A host that runs mobs
    /// records here the member delivery address
    /// (`rt:mob-member:{mob}:{incarnation}:{identity}:{generation}`; before
    /// 0.9.4, `rt:member:{mob}:{identity}:{generation}`) of the member whose
    /// current session submitted the job: the job's runtime deliveries are
    /// then addressed to that member incarnation, which survives a repoint
    /// to a successor session, instead of to the origin session. Any other
    /// value is an opaque id and leaves deliveries on the origin session's
    /// runtime. Part of the submission's replay identity.
    pub origin_member_id: Option<OriginMemberId>,
    pub execution_intent_id: ExecutionIntentId,
    pub interaction_lineage_id: InteractionLineageId,
    pub tool: ToolIdentity,
    pub runner: RunnerIdentity,
    pub runner_specification_ref: Option<RunnerSpecificationRef>,
    pub restart_class: RestartClass,
    pub canonical_arguments_hash: CanonicalArgumentsHash,
    pub credential_context_refs: Vec<ToolCredentialContextRef>,
    pub submission_key: JobSubmissionKey,
    pub terminal_application: JobTerminalApplication,
    /// The original requester of the run that submitted the job, as that
    /// run's tool dispatch context named it (direct or carried); `None` when
    /// the run had none. The submitting owner records it from the runtime,
    /// never from tool arguments, and every attempt the job starts names it
    /// to its host. Part of the submission's replay identity.
    pub requester: Option<meerkat_core::TurnRequester>,
}

impl JobSpec {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        realm_id: impl Into<String>,
        origin_session_id: SessionId,
        execution_intent_id: ExecutionIntentId,
        interaction_lineage_id: InteractionLineageId,
        tool: ToolIdentity,
        runner: RunnerIdentity,
        restart_class: RestartClass,
        canonical_arguments_hash: CanonicalArgumentsHash,
        submission_key: JobSubmissionKey,
    ) -> Self {
        Self {
            realm_id: realm_id.into(),
            origin_session_id,
            origin_member_id: None,
            execution_intent_id,
            interaction_lineage_id,
            tool,
            runner,
            runner_specification_ref: None,
            restart_class,
            canonical_arguments_hash,
            credential_context_refs: Vec::new(),
            submission_key,
            terminal_application: JobTerminalApplication::Subscribers,
            requester: None,
        }
    }

    /// Record the original requester of the run that submits the job
    /// ([`Self::requester`]).
    pub fn with_requester(mut self, requester: Option<meerkat_core::TurnRequester>) -> Self {
        self.requester = requester;
        self
    }

    pub fn with_terminal_application(
        mut self,
        terminal_application: JobTerminalApplication,
    ) -> Self {
        self.terminal_application = terminal_application;
        self
    }

    /// Record the mob member the job was started for
    /// ([`Self::origin_member_id`]).
    pub fn with_origin_member_id(mut self, origin_member_id: OriginMemberId) -> Self {
        self.origin_member_id = Some(origin_member_id);
        self
    }

    pub fn with_runner_specification_ref(
        mut self,
        runner_specification_ref: RunnerSpecificationRef,
    ) -> Self {
        self.runner_specification_ref = Some(runner_specification_ref);
        self
    }

    pub fn with_credential_context_refs(
        mut self,
        credential_context_refs: Vec<ToolCredentialContextRef>,
    ) -> Self {
        self.credential_context_refs = credential_context_refs;
        self
    }

    pub(crate) fn equivalent_submission(&self, other: &Self) -> bool {
        self.realm_id == other.realm_id
            && self.origin_session_id == other.origin_session_id
            && self.origin_member_id == other.origin_member_id
            && self.execution_intent_id == other.execution_intent_id
            && self.interaction_lineage_id == other.interaction_lineage_id
            && self.tool == other.tool
            && self.runner == other.runner
            && self.runner_specification_ref == other.runner_specification_ref
            && self.restart_class == other.restart_class
            && self.canonical_arguments_hash == other.canonical_arguments_hash
            && self.credential_context_refs == other.credential_context_refs
            && self.requester == other.requester
    }

    /// [`Self::equivalent_submission`] plus the admission-time facts that are
    /// not part of replay identity but never change after submit.
    ///
    /// `terminal_application` is one: a replay under the same submission key
    /// returns the original job with the value it was admitted with (a job
    /// committed before the field existed reads as `Subscribers`, and a newer
    /// producer replaying it must still find it), while no compare-and-swap
    /// may rewrite it.
    pub(crate) fn same_admission(&self, other: &Self) -> bool {
        self.equivalent_submission(other) && self.terminal_application == other.terminal_application
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AttemptClaim {
    pub worker_id: WorkerId,
    pub claimed_at_ms: u64,
    pub lease_expires_at_ms: u64,
    pub runner_handle: RunnerHandleRef,
}

impl AttemptClaim {
    pub fn new(
        worker_id: WorkerId,
        claimed_at_ms: u64,
        lease_expires_at_ms: u64,
        runner_handle: RunnerHandleRef,
    ) -> Self {
        Self {
            worker_id,
            claimed_at_ms,
            lease_expires_at_ms,
            runner_handle,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AttemptClaimReceipt {
    pub attempt_id: AttemptId,
    pub attempt_count: u64,
    pub fence: FenceToken,
    pub lease_expires_at_ms: u64,
    pub resume_checkpoint: Option<CheckpointRef>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AttemptWriteAuthority {
    pub attempt_id: AttemptId,
    pub fence: FenceToken,
}

impl From<&AttemptClaimReceipt> for AttemptWriteAuthority {
    fn from(value: &AttemptClaimReceipt) -> Self {
        Self {
            attempt_id: value.attempt_id.clone(),
            fence: value.fence,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct JobProgress {
    pub cursor: u64,
    pub detail: String,
    #[serde(default)]
    pub kind: JobProgressKind,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum JobProgressKind {
    #[default]
    Progress,
    Health {
        condition: JobHealthCondition,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "condition", rename_all = "snake_case")]
pub enum JobHealthCondition {
    Healthy,
    MonitorNotificationRateLimited { total_suppressed: u64 },
    MonitorMalformedOutput,
    MonitorOutputTruncated { dropped_bytes: u64 },
    PredicateSourceUnavailable { retry_after_secs: u64 },
}

impl JobProgress {
    pub fn new(cursor: u64, detail: impl Into<String>) -> Result<Self, DetachedJobError> {
        if cursor == 0 {
            return Err(DetachedJobError::InvalidInput(
                "progress cursor must be positive".into(),
            ));
        }
        Ok(Self {
            cursor,
            detail: validate_component("progress detail", detail.into())?,
            kind: JobProgressKind::Progress,
        })
    }

    pub fn health(
        cursor: u64,
        condition: JobHealthCondition,
        detail: impl Into<String>,
    ) -> Result<Self, DetachedJobError> {
        let mut progress = Self::new(cursor, detail)?;
        progress.kind = JobProgressKind::Health { condition };
        Ok(progress)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JobReceipt {
    pub job_id: JobId,
    pub phase: JobPhase,
    pub deduplicated: bool,
    pub restart_class: RestartClass,
}

/// Frozen targets shared by the job outbox and its runtime submission.
/// Arrays retain the released encoding for byte-exact retries. An empty
/// array on a subscriber delivery is the legacy implicit origin. Only a
/// genuinely empty manifest needs a new shape: a released Vec reader must
/// reject it, since it would discard a separate version field on rewrite.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum JobDeliveryTargets {
    #[serde(rename = "manifest_v1")]
    EmptyManifestV1([JobSubscription; 0]),
    #[serde(untagged)]
    Subscriptions(Vec<JobSubscription>),
}

impl JobDeliveryTargets {
    /// Decode a committed subscriber delivery without consulting today's subscriptions.
    pub fn into_manifest(
        self,
        origin: &SessionId,
    ) -> Result<Vec<JobSubscription>, DetachedJobError> {
        match self {
            Self::Subscriptions(targets) => subscriber_targets(origin, targets),
            Self::EmptyManifestV1([]) => Ok(Vec::new()),
        }
    }
}

/// Subscriber delivery falls back to a turn-free notification of the origin
/// when there are no active subscriptions, including after the last removal.
fn subscriber_targets(
    origin: &SessionId,
    mut subscriptions: Vec<JobSubscription>,
) -> Result<Vec<JobSubscription>, DetachedJobError> {
    if subscriptions.is_empty() {
        subscriptions.push(JobSubscription::new(
            JobSubscriptionId::new("origin")?,
            origin.clone(),
            JobDeliveryKind::Notification,
        ));
    }
    Ok(subscriptions)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JobOutboxEntry {
    pub job_id: JobId,
    pub delivery_id: String,
    pub delivery_sequence: u64,
    pub payload: JobOutboxPayload,
    pub targets: JobDeliveryTargets,
    pub applied: bool,
}

impl JobOutboxEntry {
    /// Resolve subscriber targets in the same commit as the job effect.
    /// Producer-applied terminals enter the inbox already acknowledged.
    /// Preserve their original subscription snapshot for released readers.
    pub(crate) fn committed(
        job: &crate::StoredJob,
        delivery_id: String,
        delivery_sequence: u64,
        payload: JobOutboxPayload,
    ) -> Result<Self, DetachedJobError> {
        let targets = if payload.producer_applied(&job.spec) {
            job.subscriptions.clone()
        } else {
            subscriber_targets(&job.spec.origin_session_id, job.subscriptions.clone())?
        };
        Ok(Self {
            job_id: job.job_id.clone(),
            delivery_id,
            delivery_sequence,
            payload,
            targets: JobDeliveryTargets::Subscriptions(targets),
            applied: false,
        })
    }

    pub fn runtime_delivery_id(&self) -> String {
        match &self.payload {
            JobOutboxPayload::Terminal(_) => self.job_id.to_string(),
            JobOutboxPayload::Notification(_) => {
                format!("{}:notification:{}", self.job_id, self.delivery_id)
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum JobOutboxPayload {
    Terminal(JobTerminalResult),
    Notification(JobNotification),
}

impl JobOutboxPayload {
    /// Whether this row enters the inbox already acknowledged.
    pub fn producer_applied(&self, spec: &JobSpec) -> bool {
        matches!(self, Self::Terminal(_))
            && spec.terminal_application == JobTerminalApplication::Producer
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum JobDeliveryKind {
    Record,
    Notification,
    Event {
        handling_mode: meerkat_core::HandlingMode,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct JobSubscription {
    subscription_id: JobSubscriptionId,
    session_id: SessionId,
    delivery: JobDeliveryKind,
}

impl JobSubscription {
    pub fn new(
        subscription_id: JobSubscriptionId,
        session_id: SessionId,
        delivery: JobDeliveryKind,
    ) -> Self {
        Self {
            subscription_id,
            session_id,
            delivery,
        }
    }

    pub fn subscription_id(&self) -> &JobSubscriptionId {
        &self.subscription_id
    }

    pub fn session_id(&self) -> &SessionId {
        &self.session_id
    }

    pub fn delivery(&self) -> &JobDeliveryKind {
        &self.delivery
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct JobNotification {
    notification_id: NotificationId,
    idempotency_key: NotificationIdempotencyKey,
    title: String,
    body: String,
}

impl JobNotification {
    pub fn new(
        notification_id: impl Into<String>,
        idempotency_key: impl Into<String>,
        title: impl Into<String>,
        body: impl Into<String>,
    ) -> Result<Self, DetachedJobError> {
        let notification_id =
            validate_bounded_component("notification id", notification_id.into(), 1_024)?;
        let idempotency_key = validate_bounded_component(
            "notification idempotency key",
            idempotency_key.into(),
            4 * 1_024,
        )?;
        Ok(Self {
            notification_id: NotificationId::new(notification_id)?,
            idempotency_key: NotificationIdempotencyKey::new(idempotency_key)?,
            title: validate_bounded_component("notification title", title.into(), 4 * 1_024)?,
            body: validate_bounded_component("notification body", body.into(), 64 * 1_024)?,
        })
    }

    pub fn notification_id(&self) -> &NotificationId {
        &self.notification_id
    }

    pub fn idempotency_key(&self) -> &str {
        self.idempotency_key.as_str()
    }

    pub fn title(&self) -> &str {
        &self.title
    }

    pub fn body(&self) -> &str {
        &self.body
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JobNotificationReceipt {
    pub snapshot: JobSnapshot,
    pub notification_id: NotificationId,
    pub delivery_sequence: u64,
    pub deduplicated: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PredicateEvaluationReceipt {
    pub evaluation: crate::PredicateEvaluation,
    pub notification: Option<JobNotificationReceipt>,
    pub snapshot: JobSnapshot,
}

/// Compact immutable result retained by the predicate-delivery ledger.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PredicateDeliveryReceipt {
    pub job_id: JobId,
    pub identity: PredicateDeliveryIdentity,
    pub committed_revision: u64,
    pub evaluation: crate::PredicateEvaluation,
    pub notification: Option<PredicateDeliveryNotificationReceipt>,
}

/// Exact notification disposition produced by a predicate delivery.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PredicateDeliveryNotificationReceipt {
    pub notification_id: NotificationId,
    pub delivery_sequence: u64,
    pub deduplicated: bool,
}

/// Proposed immutable result supplied to the atomic store commit.
///
/// The store mints `committed_revision` only after the job replacement and
/// this result can commit in the same transaction.
#[doc(hidden)]
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PredicateDeliveryCommit {
    pub identity: PredicateDeliveryIdentity,
    pub evaluation: crate::PredicateEvaluation,
    pub notification: Option<PredicateDeliveryNotificationReceipt>,
}

/// Durable disposition of one Schedule-owned predicate occurrence.
///
/// Both variants carry the exact immutable receipt first committed for this
/// job/occurrence/runnable identity. `snapshot` is the current job projection
/// at the time of the call and may be newer on a replay.
#[derive(Debug, Clone, PartialEq)]
pub enum PredicateDeliveryOutcome {
    Applied {
        receipt: PredicateDeliveryReceipt,
        snapshot: JobSnapshot,
    },
    Deduplicated {
        receipt: PredicateDeliveryReceipt,
        snapshot: JobSnapshot,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum JobTerminalResult {
    Succeeded {
        result_ref: Option<JobResultRef>,
    },
    Failed {
        code: JobFailureCode,
        detail_ref: Option<JobResultRef>,
    },
    Cancelled,
    WorkerLost,
    NeedsAttention {
        reason: JobFailureCode,
    },
}

impl JobTerminalResult {
    pub const fn kind(&self) -> JobTerminalKind {
        match self {
            Self::Succeeded { .. } => JobTerminalKind::Succeeded,
            Self::Failed { .. } => JobTerminalKind::Failed,
            Self::Cancelled => JobTerminalKind::Cancelled,
            Self::WorkerLost => JobTerminalKind::WorkerLost,
            Self::NeedsAttention { .. } => JobTerminalKind::NeedsAttention,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JobSnapshot {
    pub job_id: JobId,
    pub revision: u64,
    pub phase: JobPhase,
    pub attempt_count: u64,
    pub current_attempt_id: Option<AttemptId>,
    pub current_fence: FenceToken,
    pub lease_expires_at_ms: Option<u64>,
    pub checkpoint_ref: Option<CheckpointRef>,
    pub runner_handle: Option<RunnerHandleRef>,
    pub progress: Option<JobProgress>,
    pub cancel_requested: bool,
    pub terminal_kind: Option<JobTerminalKind>,
    pub terminal_result: Option<JobTerminalResult>,
    pub subscriptions: Vec<JobSubscription>,
    pub outbox: Vec<JobOutboxEntry>,
}

/// Safe application-facing projection of one detached job.
///
/// Attempt ids, fences, worker ids, runner handles, checkpoint authority, and
/// credential references are deliberately absent. Host write authority uses
/// [`AttemptWriteAuthority`] instead.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JobDescription {
    pub job_id: JobId,
    pub runner: RunnerIdentity,
    pub phase: JobPhase,
    pub restart_class: RestartClass,
    pub attempt_count: u64,
    pub progress: Option<JobProgress>,
    pub cancel_requested: bool,
    pub terminal_result: Option<JobTerminalResult>,
    pub subscription_count: u64,
    pub delivery_backlog: u64,
}

/// Whether a census read every row it needed to answer.
///
/// The phase counts below are derived from a bounded scan. When that scan
/// fills its window the rows behind it were never looked at, so the counts
/// are a labelled lower bound rather than a census. That distinction is the
/// whole point of the type: a truncated scan that reported plain numbers
/// would let a store report `queued: 0` because it never reached the queued
/// rows, which is a fabricated answer, not a partial one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum JobHealthCoverage {
    /// Every candidate row was read; the counts are exact.
    #[default]
    Complete,
    /// The scan window filled. `scanned` rows were read out of an unknown
    /// larger population, so nothing below is a census.
    Truncated { scanned: u64, limit: u64 },
}

impl JobHealthCoverage {
    pub const fn is_complete(&self) -> bool {
        matches!(self, Self::Complete)
    }
}

/// The rung a census may publish.
///
/// `Unreadable` is not a rung between `Ok` and `Degraded`: it says the census
/// did not establish anything. It is deliberately separate from `Degraded`
/// because `Degraded` asserts a specific, actionable fault - some job is
/// wedged - and a truncated scan observed no such thing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JobHealthReading {
    Ok,
    Degraded,
    Unreadable,
}

impl JobHealthReading {
    /// Fold two independent readings worst-wins.
    ///
    /// `Unreadable` outranks `Degraded`: a dimension that could not be read
    /// may be hiding anything, including the fault the other dimension found,
    /// so the caller is told to look rather than told a rung.
    pub const fn worst(self, other: Self) -> Self {
        match (self, other) {
            (Self::Unreadable, _) | (_, Self::Unreadable) => Self::Unreadable,
            (Self::Degraded, _) | (_, Self::Degraded) => Self::Degraded,
            (Self::Ok, Self::Ok) => Self::Ok,
        }
    }
}

/// Derived operational census over generated job authority.
///
/// `pending_outbox_jobs` counts JOBS carrying at least one unapplied outbox
/// entry, not entries. The name carries the unit because the count comes from
/// an exact indexed column read rather than from decoding every job document,
/// and a job-count published under an entry-count name would be a substituted
/// value.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct JobHealthSnapshot {
    pub queued: u64,
    pub running: u64,
    pub awaiting_members: u64,
    pub stale_leases: u64,
    pub needs_attention: u64,
    pub pending_outbox_jobs: u64,
    pub coverage: JobHealthCoverage,
}

impl JobHealthSnapshot {
    /// The rung this census may publish.
    ///
    /// Truncated coverage answers `Unreadable` before any count is consulted:
    /// the phase counts came off a window that did not reach every row, so
    /// `stale_leases == 0` means "none seen", not "none exist".
    pub const fn reading(&self) -> JobHealthReading {
        match self.coverage {
            JobHealthCoverage::Truncated { .. } => JobHealthReading::Unreadable,
            JobHealthCoverage::Complete => {
                if self.stale_leases > 0 || self.needs_attention > 0 || self.pending_outbox_jobs > 0
                {
                    JobHealthReading::Degraded
                } else {
                    JobHealthReading::Ok
                }
            }
        }
    }
}
