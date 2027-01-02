//! Durable background-shell runner and mechanical projections.
//!
//! `DetachedJobMachine` owns lifecycle, attempts, fencing, cancellation, loss,
//! terminality, and delivery. This module owns only shell process mechanics,
//! bounded output capture, and app-facing projections.

use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use async_trait::async_trait;
use base64::Engine;
use meerkat_core::completion_feed::{
    CompletionEnrichment, CompletionEnrichmentData, CompletionEnrichmentProvider,
};
use meerkat_core::ops_lifecycle::{
    DurableJobBehind, EndHostEventClaim, JobEndDeliveryLedger, OperationId, OperationKind,
    OperationLifecycleSnapshot, OperationResult, OperationSpec, OperationStatus, OpsLifecycleError,
    OpsLifecycleRegistry, StarterJobEndApplier, StarterJobEndKind,
};
use meerkat_core::session::ToolCallSubmissionVersion;
use meerkat_core::types::SessionId;
use meerkat_core::{BlobId, BlobPayload, BlobStore, ExecutionPlacement};
use meerkat_jobs::{
    AttemptClaim, AttemptClaimReceipt, AttemptWriteAuthority, CanonicalArgumentsHash,
    CapacityAttemptClaim, DetachedJobError, DetachedJobService, DetachedJobStore,
    ExecutionIntentId, InteractionLineageId, JobCapacityLimit, JobCapacityRequest,
    JobCapacityScope, JobCapacityWait, JobEndHostEventClaim, JobFailureCode, JobHealthCondition,
    JobNotification, JobPhase, JobProgress, JobReceipt, JobResultRef, JobSpec, JobSubmissionKey,
    JobSubscription, JobSubscriptionId, JobTerminalApplication, JobTerminalResult, RestartClass,
    RunnerHandleRef, RunnerIdentity, RunnerSpecificationRef, ToolIdentity, WorkerId,
};
use meerkat_runtime::RuntimeOpsLifecycleRegistry;
use serde::{Deserialize, Serialize};
use tokio::io::AsyncReadExt;

use tokio::sync::{Mutex, Notify};
use tokio::task::JoinHandle;
use tracing::{debug, info, instrument, warn};

use super::config::{
    ShellCapacityRefusal, ShellCapacityRefusalCause, ShellConfig, ShellError, ShellJobLimits,
};
use super::monitor_protocol::{
    MonitorAction, MonitorLineOutcome, MonitorOutputProtocol, MonitorProtocolDecoder,
    MonitorProtocolError, MonitorProtocolLimits,
};
use super::output::{
    CapturedStream, OutputCaps, capture_bytes_for_chars, read_stream_head_tail, redact_line,
    redact_values, redacted_tail, without_trailing_line_ends,
};
use super::process_lifecycle::{OwnedProcessGroup, join_output_bounded, join_reader_bounded};
use super::types::{
    BackgroundJob, JobId, JobQueueFacts, JobQueueScope, JobStatus, JobSummary, JobSummaryStatus,
};

const MAX_VISIBLE_ORIGIN_JOBS: usize = 10_000;
const LEASE_SETTLEMENT_MARGIN: Duration = Duration::from_mins(1);
#[cfg(not(test))]
const MONITOR_SETTLEMENT_STORE_TIMEOUT: Duration = Duration::from_secs(2);
#[cfg(test)]
const MONITOR_SETTLEMENT_STORE_TIMEOUT: Duration = Duration::from_millis(50);
const ATTEMPT_SETTLEMENT_BASE_CONFLICT_BUDGET: usize = 4;
const ATTEMPT_SETTLEMENT_MAX_BACKOFF: Duration = Duration::from_millis(16);
const PROCESS_CONTAINMENT_MAX_BACKOFF: Duration = Duration::from_secs(1);
const SHELL_RUNNER_MEDIA_TYPE: &str = "application/vnd.meerkat.shell-runner+json";
const SHELL_RESULT_MEDIA_TYPE: &str = "application/vnd.meerkat.shell-result+json";
/// The runner of a background shell command this manager starts.
const SHELL_RUNNER_NAME: &str = "meerkat.shell";
/// The runner of a script monitor this manager starts.
const MONITOR_RUNNER_NAME: &str = "meerkat.monitor_script";
/// The source label of a shell job's operation in the session's registry.
const JOB_OPERATION_SOURCE: &str = "durable_shell_job";
/// The runners whose jobs are shell processes under a mob's or realm's limit.
const SHELL_PROCESS_RUNNERS: [&str; 2] = [SHELL_RUNNER_NAME, MONITOR_RUNNER_NAME];

/// A detached call carries Core's complete round identity when it has one.
/// Direct callers supply their own stable id. The run alone (also used for
/// process custody) does not identify a round.
pub(crate) enum JobCall<'a> {
    OutsideRound(&'a str, Option<&'a meerkat_core::RunId>),
    Round(
        meerkat_core::ToolCallDedupeKey,
        ToolCallSubmissionVersion,
        Option<meerkat_core::AssistantMessageId>,
    ),
}

impl<'a> JobCall<'a> {
    pub(super) fn dispatched(
        call: meerkat_core::ToolCallView<'a>,
        context: &'a meerkat_core::ToolDispatchContext,
    ) -> Result<Self, ShellError> {
        let Some(version) = context.tool_call_submission_version() else {
            return Ok(Self::OutsideRound(call.id, context.run_id()));
        };
        context
            .tool_call_dedupe_key(call)
            .map(|key| Self::Round(key, version, context.round_assistant_message_id()))
            .ok_or_else(|| shell_io("missing tool-call dedupe key for a bound round"))
    }

    pub(super) fn id(&self) -> &str {
        match self {
            Self::OutsideRound(id, _) => id,
            Self::Round(key, ..) => &key.call_id,
        }
    }

    pub(super) fn run_id(&self) -> Option<&meerkat_core::RunId> {
        match self {
            Self::OutsideRound(_, run_id) => *run_id,
            Self::Round(key, ..) => Some(&key.run_id),
        }
    }

    pub(super) fn tool_round(&self) -> Option<meerkat_core::tool_process::ToolProcessRound> {
        match self {
            Self::OutsideRound(..) => None,
            Self::Round(key, _, id) => {
                Some(meerkat_core::tool_process::ToolProcessRound::new(key, *id))
            }
        }
    }

    /// A call resumed from an unversioned cursor could already have produced
    /// a job under the old session + call id key. That key cannot prove which
    /// round it belongs to. Only an exact round key proves a replay.
    async fn check_prior_submission(
        &self,
        durable: &DurableShellJobRuntime,
        runner: &str,
        tool: &ToolIdentity,
        submission_key: &JobSubmissionKey,
    ) -> Result<(), ShellError> {
        let Self::Round(key, ToolCallSubmissionVersion::Unversioned, _) = self else {
            return Ok(());
        };
        if durable
            .job_store
            .get_by_submission_key(&durable.realm_id, submission_key)
            .await
            .map_err(shell_job_error)?
            .is_some()
        {
            return Ok(());
        }
        let (_, old_key) = JobCall::OutsideRound(&key.call_id, None)
            .job_keys(runner, &durable.origin_session_id)?;
        if let Some(prior) = durable
            .job_store
            .get_by_submission_key(&durable.realm_id, &old_key)
            .await
            .map_err(shell_job_error)?
        {
            return Err(ShellError::AmbiguousResumedJob {
                tool_name: tool.name().to_owned(),
                job_id: prior.job_id,
            });
        }
        Ok(())
    }

    fn job_keys(
        &self,
        runner: &str,
        session: &SessionId,
    ) -> Result<(ExecutionIntentId, JobSubmissionKey), ShellError> {
        let id = validate_call_identity(self.id())?;
        // Keep the stored direct-call format. Round keys occupy a separate
        // namespace, so no caller-supplied id can alias them. The fixed-width
        // digest comes last to preserve even trailing spaces in a provider id.
        let (intent, submission) = match self {
            Self::OutsideRound(..) => (
                format!("{runner}-call:{id}"),
                format!("{runner}:{session}:{id}"),
            ),
            Self::Round(key, ..) => {
                let identity = format!(
                    "{}:{}:{}:{}",
                    key.run_id, key.round, key.call_id, key.call_digest
                );
                (
                    format!("{runner}-round:{identity}"),
                    format!("{runner}-round:{session}:{identity}"),
                )
            }
        };
        Ok((
            ExecutionIntentId::from_string(intent).map_err(shell_job_error)?,
            JobSubmissionKey::new(submission).map_err(shell_job_error)?,
        ))
    }
}

/// What the limits said about one background shell job.
enum Admission {
    /// Every limit had room: the attempt is claimed and the job's operation
    /// is registered.
    Admitted {
        claim: AttemptClaimReceipt,
        operation_id: OperationId,
    },
    /// The limit of this scope had no room; the job is unchanged.
    Held(Held),
}

/// The limit that held a job back, as it stood when the job was judged.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Held {
    scope: JobCapacityWait,
    limit: u64,
    running: u64,
    /// When a mob's or the realm's limit holds the job: the earliest instant
    /// at which a counted job's attempt lease runs out, in Unix
    /// milliseconds. Nothing announces a lease running out, so the queue's
    /// waiter judges again then.
    recheck_at_ms: Option<u64>,
}

fn queue_scope(scope: JobCapacityWait) -> Option<JobQueueScope> {
    match scope {
        JobCapacityWait::NotWaiting => None,
        JobCapacityWait::Session => Some(JobQueueScope::Session),
        JobCapacityWait::Mob => Some(JobQueueScope::Mob),
        JobCapacityWait::Realm => Some(JobQueueScope::Realm),
    }
}

/// What a background shell job may do when a limit holds it back, as judged
/// before anything of it was stored.
struct QueueJudgement {
    /// Whether a job that a limit holds back waits for a slot.
    may_wait: bool,
    /// The session's jobs that already wait, oldest first.
    waiting: Vec<meerkat_jobs::StoredJob>,
    /// Where nothing may wait: the job's slot under the session's limit,
    /// taken before the job was stored.
    slot: Option<SyncSlotGuard>,
    /// The call's submission was admitted before: it joins its job.
    replay: bool,
}

/// What one pass over a session's waiting jobs left.
#[derive(Debug, Clone, Copy, Default)]
struct QueuePass {
    /// Whether a job of the session still waits.
    still_waiting: bool,
    /// When the first job still held is worth judging again without any
    /// other signal: the earliest lease expiry its limit's store named.
    recheck_at_ms: Option<u64>,
}

/// The waiter of one session's queue. Dropping it ends it.
struct QueueWaiter {
    task: JoinHandle<()>,
    /// Set by the waiter's own pass, under the admission lock, when it found
    /// nothing waiting and is about to end. A job held after that arms a new
    /// waiter; one held before it was seen by that pass.
    retired: Arc<AtomicBool>,
}

impl QueueWaiter {
    fn serves(&self) -> bool {
        !self.task.is_finished() && !self.retired.load(Ordering::Acquire)
    }
}

impl Drop for QueueWaiter {
    fn drop(&mut self) {
        self.task.abort();
    }
}

/// A background shell job that a limit on running processes holds back. A
/// queued job with no recorded scope is not one: it was submitted and never
/// judged (its call was cut off), and only a replay of that call claims it.
fn is_waiting_shell_job(job: &meerkat_jobs::StoredJob) -> bool {
    job.machine_state.lifecycle_phase == JobPhase::Queued
        && job.machine_state.capacity_wait != JobCapacityWait::NotWaiting
        && job.spec.runner.name() == SHELL_RUNNER_NAME
}

/// The part of a member delivery address that names its mob, for the store's
/// mob limit: every address of that mob begins with it, and it ends with the
/// separator, so a mob whose id only begins with another's is not counted
/// with it.
///
/// `None` for an origin member id outside the member address namespaces: it
/// names no mob, and its job is held to no mob limit. An id inside a member
/// namespace that does not parse names no mob that can be read; it is its
/// own scope, whole, so a mob limit still holds its jobs and no readable
/// mob's count includes them.
fn mob_scope_prefix(member: &meerkat_jobs::OriginMemberId) -> Option<String> {
    let address = member.as_str();
    match meerkat_runtime::LogicalRuntimeId::new(address).member_address() {
        Ok(Some(_)) => {
            // The canonical spelling ends with `:{identity}:{generation}`,
            // and a `:` inside a component is escaped.
            let mut parts = address.rsplitn(3, ':');
            match (parts.next(), parts.next(), parts.next()) {
                (Some(_generation), Some(_identity), Some(mob)) => Some(format!("{mob}:")),
                _ => Some(address.to_string()),
            }
        }
        Ok(None) => None,
        Err(_) => Some(address.to_string()),
    }
}

#[async_trait]
pub trait ShellJobDeliveryProjector: Send + Sync {
    /// Project the terminal outbox entry for exactly this job.
    ///
    /// A successful return means this job's runtime-inbox submission is
    /// durable (or was already durably submitted), never merely that some
    /// bounded global delivery batch completed.
    async fn project_job(&self, job_id: &str) -> Result<(), String>;

    /// Advance runtime delivery only after the completion-feed projection is
    /// durably accepted. Implementations may treat an already-applied delivery
    /// as success.
    async fn acknowledge_applied(&self, _job_id: &str) -> Result<(), String> {
        Ok(())
    }
}

/// The failure code of a waiting shell job whose stored specification could
/// not be read when its turn came.
const SPECIFICATION_UNREADABLE: &str = "shell_runner_specification_unreadable";

/// The failure code of a waiting shell job that the host process which held
/// it left behind: a later process ends it and does not start it.
const LEFT_WAITING_BY_AN_EARLIER_PROCESS: &str = "shell_job_left_waiting_at_host_restart";

/// What the session is told of such a job's end. It claims no restart: the
/// process that ends the job knows only that it does not hold it, which is
/// so after a restart and also where the process that held the job still
/// lives and no longer serves the session.
const LEFT_WAITING_TOLD: &str = "the host process that held this shell job in its queue no longer \
                                 serves this session; the job was not started";

/// The background shell jobs this host process holds waiting for a slot.
///
/// A job that waits records what it waits for and nothing of who holds it:
/// no process and no time. This set is what tells a job this process left
/// waiting (a session's tools that were rebuilt keep it) from one an earlier
/// process left, which no waiter of this process serves. It decides only
/// that; a restart forgets it, so every job that waits in the store then is
/// one an earlier process left.
#[derive(Debug, Default)]
struct WaitingHolds(std::sync::Mutex<std::collections::HashSet<String>>);

impl WaitingHolds {
    /// The one set of this host process.
    fn of_this_process() -> Arc<Self> {
        static THIS_PROCESS: std::sync::OnceLock<Arc<WaitingHolds>> = std::sync::OnceLock::new();
        Arc::clone(THIS_PROCESS.get_or_init(Arc::default))
    }

    fn held(&self) -> std::sync::MutexGuard<'_, std::collections::HashSet<String>> {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// This process holds `job_id` waiting from now on.
    fn hold(&self, job_id: &meerkat_jobs::JobId) {
        self.held().insert(job_id.as_str().to_owned());
    }

    /// Whether this process holds `job_id` waiting.
    fn holds(&self, job_id: &meerkat_jobs::JobId) -> bool {
        self.held().contains(job_id.as_str())
    }

    /// `job_id` waits no more.
    fn release(&self, job_id: &meerkat_jobs::JobId) {
        self.held().remove(job_id.as_str());
    }
}

/// The manager a session's `shell` calls go through at this moment, for each
/// session of this host process that has one.
///
/// A job's worker outlives the registration that started it: it belongs to
/// the manager of that registration and applies the job's end to that
/// registration's operations. Once the session was taken down and built
/// again, that apply is refused, and the manager of the session's present
/// registration is the one whose next model-call boundary can tell the end.
/// This table says which manager that is, so the refused worker can ask it
/// to read the session's jobs at its next boundary.
///
/// It holds no fact of any job: the job's record stays the authority, and
/// the asked manager reads it. The handles are weak, an entry is replaced
/// when the session's tool binds a newer manager and taken out when its
/// manager is dropped, and a restart forgets the table.
#[derive(Default)]
struct SessionShellManagers(
    std::sync::Mutex<HashMap<(String, SessionId), std::sync::Weak<JobManager>>>,
);

impl SessionShellManagers {
    /// The one table of this host process.
    fn of_this_process() -> &'static Self {
        static THIS_PROCESS: std::sync::OnceLock<SessionShellManagers> = std::sync::OnceLock::new();
        THIS_PROCESS.get_or_init(Self::default)
    }

    fn entries(
        &self,
    ) -> std::sync::MutexGuard<'_, HashMap<(String, SessionId), std::sync::Weak<JobManager>>> {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// `manager` is the one the session's `shell` calls go through from now.
    fn bind(&self, realm_id: &str, session_id: &SessionId, manager: &Arc<JobManager>) {
        self.entries().insert(
            (realm_id.to_owned(), session_id.clone()),
            Arc::downgrade(manager),
        );
    }

    /// The entry of the session leaves if it still names `manager`.
    fn unbind(&self, realm_id: &str, session_id: &SessionId, manager: &JobManager) {
        let key = (realm_id.to_owned(), session_id.clone());
        let mut entries = self.entries();
        if entries
            .get(&key)
            .is_some_and(|bound| std::ptr::eq(bound.as_ptr(), manager))
        {
            entries.remove(&key);
        }
    }

    /// The manager the session's `shell` calls go through, if one lives.
    fn current(&self, realm_id: &str, session_id: &SessionId) -> Option<Arc<JobManager>> {
        self.entries()
            .get(&(realm_id.to_owned(), session_id.clone()))
            .and_then(std::sync::Weak::upgrade)
    }
}

/// Ask the manager of the session's present registration to read the
/// session's jobs at its next model-call boundary. Called by a job's worker
/// whose own registration refused the job's end: the asked manager finds the
/// end in the job's record. Nothing is passed along; where the session has
/// no manager at this moment, nothing is asked, and the first boundary of
/// its next build reads the record.
fn ask_the_sessions_present_manager_to_read(durable: &DurableShellJobRuntime) {
    if let Some(manager) = SessionShellManagers::of_this_process()
        .current(&durable.realm_id, &durable.origin_session_id)
    {
        manager.owe_boundary_recovery();
    }
}

/// What the session's own tool call states of the start of the job it asks
/// for: the retained work of the run that made the call, if that run holds
/// any. A call the session's own tool did not make states nothing.
#[derive(Debug, Clone, Copy)]
struct CallStarter<'a> {
    retained_work: Option<&'a meerkat_core::retained_work::RetainedWorkIdentity>,
}

/// The failure code of a recorded monitor that was not run again because its
/// session may no longer start one.
const MONITOR_START_NOT_PERMITTED: &str = "monitor_start_not_permitted";
/// Why a recorded job was ended without a run: its stored specification
/// names a secret slot the manager that would run it does not hold, or a
/// slot that does not resolve. The same word a shell call's slot refusal
/// carries as its kind.
const SECRET_SLOT_REFUSED: &str = "shell_secret_slot_refused";
/// What a waiting job's end says when the session's present grant lacks a
/// slot the job was stored under.
const WAITING_JOB_SLOT_NO_LONGER_GRANTED: &str =
    "a secret slot this job was stored under is no longer granted to its session";

/// The version of the `monitor_start` tool identity a job records when the
/// session's own tool started the monitor. Every earlier release recorded
/// `v1` for a monitor whoever started it, and the host's route still does,
/// so `v1` reads as "the host's, or not known".
const SESSION_TOOL_MONITOR_VERSION: &str = "v2";

/// Who starts a background shell job.
///
/// Only for the session's own `shell` tool call does the shell declare the
/// job as its operation's starter job
/// (`OpsLifecycleRegistry::declare_operation_starter_job`), the typed fact
/// from which the operation registry lets the job's end give that agent a
/// turn of its own. The host's start, every monitor (its declared delivery
/// governs it) and every registration made for an existing job (recovery, a
/// re-attached monitor, a cancellation that found no registration) declare
/// none.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BackgroundJobStarter {
    /// The session's own `shell` tool call, in a run of its agent.
    SessionTool,
    /// The host, or any caller that is not the session's own tool call.
    Host,
}

/// Who starts a monitor, as its job records it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MonitorStarter {
    /// The session's own `monitor_start` tool.
    SessionTool,
    /// The host: an operator's monitor route for the session.
    Host,
}

impl MonitorStarter {
    const fn recorded_version(self) -> &'static str {
        match self {
            Self::SessionTool => SESSION_TOOL_MONITOR_VERSION,
            Self::Host => "v1",
        }
    }
}

/// The session's say on running one of its recorded monitors again.
///
/// A host restart loses a monitor's worker, and recovery runs a resumable
/// monitor (`replayable`, or `checkpoint_resumable` with a checkpoint) again.
/// Whoever builds the session's tools binds this to answer, at that moment,
/// whether the session may start a monitor: `monitor_start` enabled for it,
/// not denied, not closed by a grant gate, and the session not read-only. A
/// monitor that is not admitted is never run again by the session. If the
/// session's own tool started it, it is ended as needing attention; a
/// monitor the host's route started, or one recorded before jobs said who
/// started them, is left as it is for the host's route.
#[async_trait]
pub trait MonitorRerunAdmission: Send + Sync {
    /// Whether the origin session may start a monitor now.
    async fn answer(&self) -> MonitorRerunAnswer;
}

/// The session's answer on running one of its recorded monitors again.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MonitorRerunAnswer {
    /// The session may start a monitor now: the recorded one is run again.
    Admitted,
    /// The session may not start a monitor now: the recorded one is never
    /// run again by the session, and one its own tool started is ended.
    Refused,
    /// What the session may do could not be read at this moment (its tool
    /// filters or its grants were unreadable). Nothing is decided: the
    /// recorded monitor is neither run again nor ended, and the next
    /// recovery asks again.
    NotKnown,
}

/// Durable resources required before detached shell admission is advertised.
#[derive(Clone)]
pub struct DurableShellJobRuntime {
    realm_id: String,
    origin_session_id: SessionId,
    job_store: Arc<dyn DetachedJobStore>,
    blob_store: Arc<dyn BlobStore>,
    delivery_projector: Arc<dyn ShellJobDeliveryProjector>,
    monitor_rerun_admission: Option<Arc<dyn MonitorRerunAdmission>>,
    /// The bound of the session's queue and the limits of its mob and of
    /// the realm, which act only through this runtime's store.
    job_limits: ShellJobLimits,
    /// The waiting jobs this host process holds: one set for the process,
    /// which every runtime of it shares.
    waiting_holds: Arc<WaitingHolds>,
}

impl std::fmt::Debug for DurableShellJobRuntime {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("DurableShellJobRuntime")
            .field("realm_id", &self.realm_id)
            .field("origin_session_id", &self.origin_session_id)
            .field(
                "monitor_rerun_admission",
                &self.monitor_rerun_admission.is_some(),
            )
            .field("job_limits", &self.job_limits)
            .finish_non_exhaustive()
    }
}

impl DurableShellJobRuntime {
    pub fn new(
        realm_id: impl Into<String>,
        origin_session_id: SessionId,
        job_store: Arc<dyn DetachedJobStore>,
        blob_store: Arc<dyn BlobStore>,
        delivery_projector: Arc<dyn ShellJobDeliveryProjector>,
    ) -> Result<Self, ShellError> {
        let realm_id = realm_id.into();
        if realm_id.trim().is_empty()
            || realm_id != realm_id.trim()
            || realm_id.chars().any(char::is_control)
        {
            return Err(shell_io("durable shell realm id is invalid"));
        }
        if !job_store.is_persistent() {
            return Err(shell_io(
                "detached shell requires a persistent detached-job store",
            ));
        }
        if !blob_store.is_persistent() {
            return Err(shell_io(
                "detached shell requires a persistent result/specification blob store",
            ));
        }
        Ok(Self {
            realm_id,
            origin_session_id,
            job_store,
            blob_store,
            delivery_projector,
            monitor_rerun_admission: None,
            job_limits: ShellJobLimits::default(),
            waiting_holds: WaitingHolds::of_this_process(),
        })
    }

    /// Stand for another host process: a runtime that holds none of the jobs
    /// this process left waiting. For the rows on a host restart, which have
    /// one process to run in.
    #[cfg(test)]
    #[must_use]
    pub(crate) fn in_a_process_of_its_own(mut self) -> Self {
        self.waiting_holds = Arc::default();
        self
    }

    /// Set the limits this runtime holds for the session's background jobs:
    /// the bound of its queue, and its mob's and the realm's limit on running
    /// processes, which the job store judges. A runtime that is given none
    /// holds the defaults: 100 waiting jobs, no mob limit, no realm limit.
    /// The session's own limit is `ShellConfig::max_concurrent_processes`.
    #[must_use]
    pub fn with_job_limits(mut self, limits: ShellJobLimits) -> Self {
        self.job_limits = limits;
        self
    }

    /// The limits this runtime holds for the session's background jobs.
    pub fn job_limits(&self) -> &ShellJobLimits {
        &self.job_limits
    }

    /// Bind the session's say on running its recorded monitors again.
    ///
    /// Without a binding every recorded resumable monitor of the session is
    /// run again: that is the host's own authority, as an operator's monitor
    /// route holds it, and no session policy bounds it.
    #[must_use]
    pub fn with_monitor_rerun_admission(
        mut self,
        admission: Arc<dyn MonitorRerunAdmission>,
    ) -> Self {
        self.monitor_rerun_admission = Some(admission);
        self
    }

    fn service(&self) -> DetachedJobService {
        DetachedJobService::new(self.job_store.clone())
    }

    fn job_end_delivery_ledger(&self) -> Arc<dyn JobEndDeliveryLedger> {
        Arc::new(DurableJobEndDeliveryLedger {
            realm_id: self.realm_id.clone(),
            origin_session_id: self.origin_session_id.clone(),
            job_store: self.job_store.clone(),
        })
    }
}

/// The ledger of job end delivery over the durable job store: the two facts
/// of a job's end that outlive the session registration that told it (its
/// host event was emitted; a completed run took it) are typed state of the
/// job record's own machine, written here.
///
/// An operation is matched to its job by the operation id every
/// registration of the session derives from the job id, so the ledger a
/// rebuilt registration installs answers for the ends an earlier one told.
struct DurableJobEndDeliveryLedger {
    realm_id: String,
    origin_session_id: SessionId,
    job_store: Arc<dyn DetachedJobStore>,
}

/// What the ledger reads of the durable job behind an operation.
#[derive(Clone)]
struct JobBehindOperation {
    job_id: meerkat_jobs::JobId,
    /// Whether the record's machine holds the job in its lost-worker phase.
    worker_lost: bool,
}

impl DurableJobEndDeliveryLedger {
    /// The durable job of this session behind each of `operations`, if any.
    async fn jobs_behind(
        &self,
        operations: &[OperationId],
    ) -> Result<Vec<Option<JobBehindOperation>>, DetachedJobError> {
        let jobs = self
            .job_store
            .list_for_origin(&self.realm_id, &self.origin_session_id, usize::MAX)
            .await?;
        let by_operation: HashMap<OperationId, JobBehindOperation> = jobs
            .into_iter()
            .map(|job| {
                (
                    operation_id_for_job(&JobId::from_string(job.job_id.as_str())),
                    JobBehindOperation {
                        worker_lost: job.machine_state.lifecycle_phase == JobPhase::WorkerLost,
                        job_id: job.job_id,
                    },
                )
            })
            .collect();
        Ok(operations
            .iter()
            .map(|operation| by_operation.get(operation).cloned())
            .collect())
    }
}

#[async_trait]
impl JobEndDeliveryLedger for DurableJobEndDeliveryLedger {
    async fn durable_jobs_behind(&self, operations: &[OperationId]) -> Vec<DurableJobBehind> {
        match self.jobs_behind(operations).await {
            Ok(jobs) => jobs
                .into_iter()
                .map(|job| match job {
                    Some(JobBehindOperation {
                        job_id,
                        worker_lost: true,
                    }) => DurableJobBehind::LostJob(job_id.to_string()),
                    Some(JobBehindOperation {
                        job_id,
                        worker_lost: false,
                    }) => DurableJobBehind::Job(job_id.to_string()),
                    None => DurableJobBehind::NoRecord,
                })
                .collect(),
            Err(error) => {
                warn!(
                    session_id = %self.origin_session_id,
                    %error,
                    "the session's durable jobs could not be read; these job ends are not matched to what the transcript keeps"
                );
                vec![DurableJobBehind::Unreadable; operations.len()]
            }
        }
    }

    async fn claim_end_host_events(&self, operations: &[OperationId]) -> Vec<EndHostEventClaim> {
        let jobs = match self.jobs_behind(operations).await {
            Ok(jobs) => jobs,
            Err(error) => {
                warn!(
                    session_id = %self.origin_session_id,
                    %error,
                    "the session's durable jobs could not be read; no host event is emitted for these job ends"
                );
                return vec![EndHostEventClaim::Unknown; operations.len()];
            }
        };
        let service = DetachedJobService::new(self.job_store.clone());
        let mut claims = Vec::with_capacity(jobs.len());
        for job in jobs {
            let claim = match job {
                None => EndHostEventClaim::NoRecord,
                Some(JobBehindOperation { job_id, .. }) => match service
                    .claim_end_host_event(&job_id)
                    .await
                {
                    Ok(JobEndHostEventClaim::RecordedNow) => EndHostEventClaim::RecordedNow,
                    Ok(JobEndHostEventClaim::RecordedBefore) => EndHostEventClaim::RecordedBefore,
                    Ok(JobEndHostEventClaim::Untracked) => EndHostEventClaim::Unknown,
                    // The claim's answers are open to later ones. An answer
                    // this build does not name says nothing it can act on,
                    // so no event is emitted for the end on a guess.
                    Ok(unnamed) => {
                        warn!(
                            %job_id,
                            claim = ?unnamed,
                            "the claim of the job end's host event answered in a form this build does not name; no event is emitted for it"
                        );
                        EndHostEventClaim::Unknown
                    }
                    Err(error) => {
                        warn!(
                            %job_id,
                            %error,
                            "the job's record could not hold its end's host event as emitted; no event is emitted for it"
                        );
                        EndHostEventClaim::Unknown
                    }
                },
            };
            claims.push(claim);
        }
        claims
    }

    async fn record_ends_taken(&self, operations: &[OperationId]) {
        let jobs = match self.jobs_behind(operations).await {
            Ok(jobs) => jobs,
            Err(error) => {
                warn!(
                    session_id = %self.origin_session_id,
                    %error,
                    "the session's durable jobs could not be read; the ends a completed run took are told again by a later registration"
                );
                return;
            }
        };
        let service = DetachedJobService::new(self.job_store.clone());
        for JobBehindOperation { job_id, .. } in jobs.into_iter().flatten() {
            if let Err(error) = service.record_end_taken_by_completed_run(&job_id).await {
                warn!(
                    %job_id,
                    %error,
                    "the job's record could not hold its end as taken; a later registration tells it again"
                );
            }
        }
    }

    /// The realm this ledger's records are stored under. A host's own job
    /// route and the session's tools can bind one registry under different
    /// realms; the registry keeps the ledger of each and asks both.
    fn record_scope(&self) -> String {
        self.realm_id.clone()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct ShellRunnerSpecification {
    command: String,
    working_dir: String,
    placement: ExecutionPlacement,
    timeout_secs: u64,
    /// Text the call gave for the command's standard input. It is part of
    /// what the job runs, so a replayed call that gives other text is a
    /// different specification, as a changed command is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    stdin: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    monitor: Option<MonitorRunnerSpecification>,
    /// The named secret slots the launch resolved, by name; never a value.
    /// A manager that re-runs this specification must hold every one of
    /// them: a re-run without them would start the command from the host's
    /// whole environment, which the first launch never had.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    secret_slots: BTreeSet<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct MonitorRunnerSpecification {
    protocol: MonitorOutputProtocol,
    limits: MonitorProtocolLimits,
    delivery: meerkat_jobs::JobDeliveryKind,
}

#[derive(Debug, Clone)]
pub struct MonitorStartOptions {
    pub protocol: MonitorOutputProtocol,
    pub restart_class: RestartClass,
    pub limits: MonitorProtocolLimits,
    pub delivery: meerkat_jobs::JobDeliveryKind,
}

impl Default for MonitorStartOptions {
    fn default() -> Self {
        Self {
            protocol: MonitorOutputProtocol::FramedJsonl,
            restart_class: RestartClass::NonResumable,
            limits: MonitorProtocolLimits::default(),
            delivery: meerkat_jobs::JobDeliveryKind::Notification,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct ShellResultRecord {
    exit_code: Option<i32>,
    stdout: String,
    stderr: String,
    duration_secs: f64,
}

#[derive(Debug, Clone)]
struct JobProjection {
    view: BackgroundJob,
}

#[derive(Debug)]
struct ActiveAttempt {
    cancel: Arc<Notify>,
    _task: JoinHandle<()>,
}

/// Acknowledgement level returned by a shell-job cancellation request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CancelJobDisposition {
    CancellationRequested,
    Cancelled,
}

/// When a model-call boundary next reads a session's jobs to find one its
/// host lost.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BoundaryRecovery {
    /// The next boundary reads.
    Owed,
    /// The first boundary after this time (Unix milliseconds) reads: the
    /// earliest lease end among the jobs that were running at the last read.
    AfterLeaseEnd(u64),
    /// No job was running at the last read: no boundary reads again until
    /// this manager starts a job, which owes the read again.
    Nothing,
}

/// A manager's [`BoundaryRecovery`] and how often a read was marked owed
/// from outside a boundary's own read. A boundary computes its answer from
/// lists it read before any mark that arrives while it works, so it writes
/// that answer only where no mark arrived since it began: a mark stands for
/// the next boundary.
#[derive(Debug)]
struct BoundaryRecoveryState {
    next: BoundaryRecovery,
    owed_marks: u64,
}

/// Marks a model-call boundary's recovery pass for as long as it lives, so
/// the mark is taken down when the pass ends, fails or is dropped.
struct BoundaryPassMark<'a>(&'a std::sync::atomic::AtomicBool);

impl<'a> BoundaryPassMark<'a> {
    fn set(mark: &'a std::sync::atomic::AtomicBool) -> Self {
        mark.store(true, std::sync::atomic::Ordering::Release);
        Self(mark)
    }
}

impl Drop for BoundaryPassMark<'_> {
    fn drop(&mut self) {
        self.0.store(false, std::sync::atomic::Ordering::Release);
    }
}

/// Whether the recovery pass has anything to do for `job`: it has not ended
/// and is not running under a lease that still stands at `now`.
fn owes_recovery(job: &meerkat_jobs::StoredJob, now: u64) -> bool {
    job.terminal_result.is_none()
        && !(job.machine_state.lifecycle_phase == JobPhase::Running
            && job
                .machine_state
                .lease_expires_at_ms
                .is_none_or(|lease_expires_at_ms| now <= lease_expires_at_ms))
}

/// When the next boundary reads, given the session's `jobs` as just read.
fn next_boundary_recovery(jobs: &[meerkat_jobs::StoredJob]) -> BoundaryRecovery {
    jobs.iter()
        .filter(|job| {
            job.terminal_result.is_none() && job.machine_state.lifecycle_phase == JobPhase::Running
        })
        .filter_map(|job| job.machine_state.lease_expires_at_ms)
        .min()
        .map_or(BoundaryRecovery::Nothing, BoundaryRecovery::AfterLeaseEnd)
}

impl Drop for JobManager {
    /// A manager that is dropped is no longer the one its session's `shell`
    /// calls go through: its entry in the process's table leaves with it.
    fn drop(&mut self) {
        if let Some(durable) = &self.durable
            && self.shared_handle.get().is_some()
        {
            SessionShellManagers::of_this_process().unbind(
                &durable.realm_id,
                &durable.origin_session_id,
                self,
            );
        }
    }
}

/// Mechanical shell runner. It never derives lifecycle transitions.
pub struct JobManager {
    config: ShellConfig,
    confinement: super::custody_spawn::ConfinementBinding,
    resolved_shell_path: Arc<Mutex<Option<PathBuf>>>,
    ops_registry: Arc<dyn OpsLifecycleRegistry>,
    owner_bridge_session_id: SessionId,
    owner_session_bound: bool,
    ops_registry_bound: bool,
    durable: Option<DurableShellJobRuntime>,
    /// Whether the dispatcher that owns this manager enables `monitor_start`.
    /// A manager nobody told otherwise runs recorded monitors again.
    monitor_tool_enabled: bool,
    /// The named secret slots every launch of this manager, and of the
    /// foreground tool that shares it, resolves. The one carrier: a tool
    /// reads them here, never from a copy of its own.
    secret_slots: super::config::ShellSecretSlots,
    recovery_lock: Mutex<()>,
    /// One admission of a background shell job at a time for this session:
    /// a submit and a pass over the session's waiting jobs never interleave,
    /// so waiting jobs start in the order they were submitted.
    admission_lock: Mutex<()>,
    /// This manager's shared handle, bound by the tool that owns it, so the
    /// waiter of its queue can reach it when a slot may have become free.
    shared_handle: std::sync::OnceLock<std::sync::Weak<JobManager>>,
    /// The waiter that is armed only while this manager holds a waiting job.
    queue_waiter: std::sync::Mutex<Option<QueueWaiter>>,
    /// When a model-call boundary next reads this session's jobs. A pure
    /// cache of what the store said at this manager's last boundary read: it
    /// decides when a boundary READS, never what is true of a job. A restart
    /// forgets it: a new manager owes the first read again.
    boundary_recovery: std::sync::Mutex<BoundaryRecoveryState>,
    /// Set while a model-call boundary runs the recovery pass, under
    /// `recovery_lock`. A boundary asks no monitor admission; see
    /// `monitor_rerun_answer`.
    boundary_pass: std::sync::atomic::AtomicBool,
    /// Whether the owning dispatcher has handed this manager out as an
    /// agent's completion enrichment, which an agent's build does when it
    /// wires the agent's completion feed. Only that agent's model-call
    /// boundaries read the feed, so only from then on does a poll recover;
    /// see `recover_at_model_call_boundary`.
    serves_an_agent: std::sync::atomic::AtomicBool,
    projections: Arc<Mutex<HashMap<JobId, JobProjection>>>,
    active_attempts: Arc<Mutex<HashMap<JobId, ActiveAttempt>>>,
    canonical_job_ops: Arc<std::sync::Mutex<HashMap<JobId, OperationId>>>,
    /// Durable, incarnation-bound custody for foreground shell processes.
    /// Bound by the host only after earlier-incarnation custody for the same
    /// scope has been settled.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    process_custody: std::sync::OnceLock<Arc<super::custody::ProcessCustody>>,
}

// `JobManager` is shared between a session's tools and its tasks. A private
// member that is not `Send + Sync` (a trait object without those bounds, an
// `Rc`), or one that is not `Unpin` held inline, would take that away from
// every holder without a word; it stops the build here.
const _: () = {
    const fn keeps_its_auto_traits<T: Send + Sync + Unpin>() {}
    keeps_its_auto_traits::<JobManager>();
};

impl std::fmt::Debug for JobManager {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("JobManager")
            .field("config", &self.config)
            .field("durable", &self.durable.is_some())
            .field(
                "exports_canonical_async_ops",
                &self.exports_canonical_async_ops(),
            )
            .finish_non_exhaustive()
    }
}

impl JobManager {
    pub fn new(config: ShellConfig) -> Self {
        let confinement = super::custody_spawn::ConfinementBinding::new(&config.confinement);
        Self {
            config,
            confinement,
            resolved_shell_path: Arc::new(Mutex::new(None)),
            ops_registry: Arc::new(RuntimeOpsLifecycleRegistry::new()),
            owner_bridge_session_id: SessionId::new(),
            owner_session_bound: false,
            ops_registry_bound: false,
            durable: None,
            monitor_tool_enabled: true,
            secret_slots: super::config::ShellSecretSlots::default(),
            recovery_lock: Mutex::new(()),
            admission_lock: Mutex::new(()),
            shared_handle: std::sync::OnceLock::new(),
            queue_waiter: std::sync::Mutex::new(None),
            boundary_recovery: std::sync::Mutex::new(BoundaryRecoveryState {
                next: BoundaryRecovery::Owed,
                owed_marks: 0,
            }),
            boundary_pass: std::sync::atomic::AtomicBool::new(false),
            serves_an_agent: std::sync::atomic::AtomicBool::new(false),
            projections: Arc::new(Mutex::new(HashMap::new())),
            active_attempts: Arc::new(Mutex::new(HashMap::new())),
            canonical_job_ops: Arc::new(std::sync::Mutex::new(HashMap::new())),
            #[cfg(any(target_os = "linux", target_os = "macos"))]
            process_custody: std::sync::OnceLock::new(),
        }
    }

    /// A foreground tool must use the same host requirement as its manager.
    pub(super) fn confinement_binding(
        &self,
        requested: &super::config::ShellConfinement,
    ) -> Result<&super::custody_spawn::ConfinementBinding, meerkat_sandbox::ConfinementRefusal>
    {
        if requested != &self.config.confinement {
            return Err(meerkat_sandbox::ConfinementRefusal::InvalidRequirement);
        }
        Ok(&self.confinement)
    }

    /// Bind durable process custody for foreground shell calls.
    ///
    /// A [`super::ProcessCustody`] exists only after
    /// [`super::ProcessCustody::recover_and_open`] settled every earlier
    /// incarnation's record for its scope, so binding it is the admission
    /// fence for this job manager's shell processes. Returns the rejected
    /// handle when custody is already bound.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    pub fn bind_process_custody(
        &self,
        custody: Arc<super::custody::ProcessCustody>,
    ) -> Result<(), Arc<super::custody::ProcessCustody>> {
        self.process_custody.set(custody)
    }

    /// The bound process custody, if any.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    pub(crate) fn bound_process_custody(&self) -> Option<Arc<super::custody::ProcessCustody>> {
        self.process_custody.get().cloned()
    }

    /// Durable custody for this manager's spawns (unbound when absent).
    pub(super) fn custody_binding(&self) -> super::custody_spawn::CustodyBinding {
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        {
            super::custody_spawn::CustodyBinding::new(self.process_custody.get().cloned())
        }
        #[cfg(not(any(target_os = "linux", target_os = "macos")))]
        {
            super::custody_spawn::CustodyBinding::default()
        }
    }

    /// Give this manager's launches named secret slots: every command it
    /// starts, detached or through the foreground tool that shares it, then
    /// starts from an empty environment and receives each slot's value from
    /// the slots' custody at that launch. See
    /// [`super::config::ShellSecretSlots`].
    #[must_use]
    pub fn with_secret_slots(mut self, slots: super::config::ShellSecretSlots) -> Self {
        self.secret_slots = slots;
        self
    }

    /// The named secret slots this manager's launches resolve.
    pub fn secret_slots(&self) -> &super::config::ShellSecretSlots {
        &self.secret_slots
    }

    pub(crate) fn with_owner_bridge_session_id(mut self, session_id: SessionId) -> Self {
        self.owner_bridge_session_id = session_id;
        self.owner_session_bound = true;
        self
    }

    pub(crate) fn with_ops_registry(mut self, registry: Arc<dyn OpsLifecycleRegistry>) -> Self {
        self.ops_registry = registry;
        self.ops_registry_bound = true;
        self.install_job_end_delivery_ledger();
        self
    }

    /// The registry this manager projects its jobs into reaches the durable
    /// job records through the ledger installed here, whichever of the two
    /// (the registry, the durable runtime) the manager was given last. The
    /// registry keeps one ledger per realm: this one replaces the ledger an
    /// earlier manager of the same realm installed and stands beside the
    /// ledger of a manager of another realm bound to the same registry.
    fn install_job_end_delivery_ledger(&self) {
        if let Some(durable) = self.durable.as_ref() {
            self.ops_registry
                .install_job_end_delivery_ledger(durable.job_end_delivery_ledger());
        }
    }

    pub fn bind_canonical_async_ops(
        self,
        owner_bridge_session_id: SessionId,
        ops_registry: Arc<dyn OpsLifecycleRegistry>,
    ) -> Self {
        self.with_owner_bridge_session_id(owner_bridge_session_id)
            .with_ops_registry(ops_registry)
    }

    pub fn with_durable_job_runtime(mut self, durable: DurableShellJobRuntime) -> Self {
        self.owner_bridge_session_id = durable.origin_session_id.clone();
        self.owner_session_bound = true;
        self.durable = Some(durable);
        self.install_job_end_delivery_ledger();
        self
    }

    /// Say whether the dispatcher that owns this manager enables
    /// `monitor_start`. Where it does not, the session cannot start a monitor
    /// and a recorded one is not run again.
    pub(crate) fn with_monitor_tool_enabled(mut self, enabled: bool) -> Self {
        self.monitor_tool_enabled = enabled;
        self
    }

    pub fn exports_canonical_async_ops(&self) -> bool {
        self.owner_session_bound && self.ops_registry_bound && self.durable.is_some()
    }

    /// Give this manager its own shared handle. The tool that owns the
    /// manager binds it once; the waiter of the session's queue holds it
    /// weakly, so a manager nobody else holds is not kept alive by its queue.
    ///
    /// The binding is also what makes a manager the judge of the session's
    /// queue ([`Self::judges_session_queue`]): it is bound by the session's
    /// shell tool and by nothing else.
    pub(crate) fn bind_shared_handle(self: &Arc<Self>) {
        // A second binding names the same manager; the first stands.
        let _ = self.shared_handle.set(Arc::downgrade(self));
        // The session's `shell` calls go through this manager from now: a
        // job's worker that an earlier registration of the session left
        // behind asks it to read the session's jobs.
        if let Some(durable) = &self.durable {
            SessionShellManagers::of_this_process().bind(
                &durable.realm_id,
                &durable.origin_session_id,
                self,
            );
        }
    }

    /// Whether this manager is the one the session's `shell` calls go
    /// through. Only that manager judges the session's queue: it lets a
    /// background job wait, and it starts the jobs that wait. A manager a
    /// host builds for another route of the session (its monitors, a cancel)
    /// may count in a registry of its own and holds none of the session's
    /// limits, and nobody calls it when a slot is free: it lets nothing wait
    /// and starts no waiting job. The same manager is the one that holds the
    /// session's secret slots, so it alone ends a recorded monitor stored
    /// under a slot it cannot launch with.
    fn judges_session_queue(&self) -> bool {
        self.shared_handle.get().is_some()
    }

    /// The bound of the session's queue as this manager holds it: 0 where
    /// nothing can wait, which is a manager with no durable job runtime, a
    /// job store that judges no capacity, and a manager that does not judge
    /// the session's queue.
    fn queue_bound(&self) -> usize {
        match &self.durable {
            Some(durable) if self.judges_session_queue() && durable.job_store.judges_capacity() => {
                durable.job_limits.max_queued_jobs
            }
            _ => 0,
        }
    }

    /// Whether the origin session may start a monitor at this moment, which
    /// is what running a recorded one again amounts to.
    async fn monitor_rerun_answer(&self, durable: &DurableShellJobRuntime) -> MonitorRerunAnswer {
        // A model-call boundary asks nothing. Its poll runs before the
        // boundary applies a staged tool filter, so an admission read there
        // could admit a monitor that filter refuses. The recorded monitors
        // are left as they are for the session's next shell job call.
        if self
            .boundary_pass
            .load(std::sync::atomic::Ordering::Acquire)
        {
            return MonitorRerunAnswer::NotKnown;
        }
        if !self.monitor_tool_enabled {
            return MonitorRerunAnswer::Refused;
        }
        let answer = match &durable.monitor_rerun_admission {
            Some(admission) => admission.answer().await,
            None => MonitorRerunAnswer::Admitted,
        };
        if answer == MonitorRerunAnswer::NotKnown {
            tracing::warn!(
                session_id = %durable.origin_session_id,
                "whether the session may start a monitor could not be read; \
                 its recorded monitors are left as they are until a later recovery"
            );
        }
        answer
    }

    fn durable(&self) -> Result<&DurableShellJobRuntime, ShellError> {
        self.durable.as_ref().ok_or_else(|| {
            shell_io(
                "detached shell execution requires a durable realm job/blob runtime; \
                 process-local background execution is not available",
            )
        })
    }

    /// The dispatcher that owns this manager has handed it out as an agent's
    /// completion enrichment: that agent's model-call boundaries read the
    /// completion feed, so from now on a poll recovers.
    pub(crate) fn serve_an_agents_boundaries(&self) {
        self.serves_an_agent
            .store(true, std::sync::atomic::Ordering::Release);
    }

    /// The recovery owed at a model-call boundary, where the agent polls the
    /// session's dispatcher for external updates. With it a session that
    /// calls no shell job tool still learns of a job its host lost: the pass
    /// ends the job and puts its end on the completion feed, which the
    /// boundary reads next.
    ///
    /// An agent's build polls the same entry while it waits for its MCP
    /// servers, before the agent exists. An end found there would sit on the
    /// feed with no model call to carry it, and the runtime's completion wake
    /// would act on it. So a poll recovers only once the dispatcher has
    /// handed this manager out as an agent's completion enrichment
    /// (`serve_an_agents_boundaries`), which a build does after that wait,
    /// when it wires the agent's completion feed.
    ///
    /// A new manager owes one read of its session's jobs at its first such
    /// poll. Where one of them has not ended and is not running under a
    /// lease that still stands, the recovery pass runs as a shell job call
    /// runs it, with two exceptions. It asks no monitor admission, so it
    /// runs no recorded monitor again and ends none. And it starts no job
    /// that a limit holds back: a waiting job this process holds starts at
    /// the session's next shell job call and at the queue's own triggers,
    /// and one an earlier host process left waiting is ended here, told, as
    /// a shell job call ends it. After
    /// that the next read is owed only at the first poll after the earliest
    /// lease end among the jobs still running, and with none running no
    /// poll reads again until this manager starts a job, a waiting one the
    /// queue starts included. Two things owe the next poll's read all the
    /// same: a read marked owed while this poll worked (the mark stands; the
    /// poll's own answer is not written over it), and a job that ended while
    /// the poll's pass ran and whose end this registry does not hold.
    ///
    /// The poll does not wait for a pass another caller is running and does
    /// not fail by a store error: either leaves the read owed at the next
    /// poll, with nothing remembered.
    pub(crate) async fn recover_at_model_call_boundary(&self) {
        let Some(durable) = &self.durable else {
            return;
        };
        if !self
            .serves_an_agent
            .load(std::sync::atomic::Ordering::Acquire)
        {
            return;
        }
        let now = unix_time_ms();
        let (due, marks_seen) = {
            let state = self
                .boundary_recovery
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let due = match state.next {
                BoundaryRecovery::Owed => true,
                BoundaryRecovery::AfterLeaseEnd(lease_end_ms) => now > lease_end_ms,
                BoundaryRecovery::Nothing => false,
            };
            (due, state.owed_marks)
        };
        if !due {
            return;
        }
        let Ok(_guard) = self.recovery_lock.try_lock() else {
            return;
        };
        match self.recover_what_a_boundary_owes(durable, now).await {
            Ok(next) => {
                let mut state = self
                    .boundary_recovery
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                // A read marked owed since this boundary began stands: the
                // answer here comes from lists read before that mark (a job
                // may have ended since, and its worker asked for the read).
                if state.owed_marks == marks_seen {
                    state.next = next;
                }
            }
            Err(error) => warn!(
                session_id = %durable.origin_session_id,
                %error,
                "the recovery of the session's shell jobs at a model-call boundary failed; \
                 the next boundary tries again"
            ),
        }
    }

    /// Starting a job through this manager leaves whatever the last boundary
    /// read remembered: the next poll reads again, so a job started after a
    /// read that found none running is looked at like any other. The same
    /// mark is what a job's worker asks for when its own registration
    /// refused the job's end. A boundary that is reading while the mark
    /// arrives does not write its own answer over it.
    fn owe_boundary_recovery(&self) {
        let mut state = self
            .boundary_recovery
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        state.next = BoundaryRecovery::Owed;
        state.owed_marks = state.owed_marks.wrapping_add(1);
    }

    /// Whether the next model-call boundary reads this session's jobs. For
    /// the rows on what owes that read.
    #[cfg(test)]
    pub(crate) fn boundary_read_owed(&self) -> bool {
        self.boundary_recovery
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .next
            == BoundaryRecovery::Owed
    }

    /// The admission lock, taken at once as a pass of the session's queue
    /// holds it while it works through its list, or `None` where it is held.
    /// For the row on what a cancel may do meanwhile.
    #[cfg(test)]
    pub(crate) fn admission_as_a_pass_holds_it(&self) -> Option<tokio::sync::MutexGuard<'_, ()>> {
        self.admission_lock.try_lock().ok()
    }

    /// Whether this host process holds `job_id` as a job that waits. For the
    /// same row.
    #[cfg(test)]
    pub(crate) fn holds_as_waiting(&self, job_id: &JobId) -> bool {
        let Some(durable) = self.durable.as_ref() else {
            return false;
        };
        meerkat_jobs::JobId::new(job_id.to_string())
            .is_ok_and(|domain_id| durable.waiting_holds.holds(&domain_id))
    }

    /// One boundary's read, the pass where a job owes it, and when the next
    /// boundary reads. The caller holds `recovery_lock`.
    async fn recover_what_a_boundary_owes(
        &self,
        durable: &DurableShellJobRuntime,
        now: u64,
    ) -> Result<BoundaryRecovery, ShellError> {
        let jobs = durable
            .job_store
            .list_for_origin(&durable.realm_id, &durable.origin_session_id, usize::MAX)
            .await
            .map_err(shell_job_error)?;
        if !jobs
            .iter()
            .any(|job| owes_recovery(job, now) || self.end_not_applied_here(job))
        {
            return Ok(next_boundary_recovery(&jobs));
        }
        // The jobs that had ended when this boundary began: the pass below
        // is given every one of them.
        let ended_before: Vec<meerkat_jobs::JobId> = jobs
            .iter()
            .filter(|job| job.terminal_result.is_some())
            .map(|job| job.job_id.clone())
            .collect();
        {
            let _no_admission_asked = BoundaryPassMark::set(&self.boundary_pass);
            self.reconcile_recovered_jobs().await?;
        }
        let jobs = durable
            .job_store
            .list_for_origin(&durable.realm_id, &durable.origin_session_id, usize::MAX)
            .await
            .map_err(shell_job_error)?;
        // A job that ended while the pass ran, after the pass read the list
        // its last loop works through, has its end in this list and not in
        // this registry: the next boundary reads again for it. Only such a
        // job owes that read. One that had ended when this boundary began
        // was given to the pass, whatever the registry keeps of it now (it
        // keeps a bounded number of ended operations), so one end owes no
        // read without end.
        if jobs
            .iter()
            .any(|job| !ended_before.contains(&job.job_id) && self.end_not_applied_here(job))
        {
            return Ok(BoundaryRecovery::Owed);
        }
        Ok(next_boundary_recovery(&jobs))
    }

    /// Whether the pass has `job`'s end to apply here: the job has ended, no
    /// completed run took its end, and this manager's registry holds no
    /// operation for it. That is a job whose end the session's present
    /// registration has not been given: one that ended while the session
    /// was not loaded, or whose worker belongs to an earlier registration
    /// that refused the end. The pass registers its operation and applies
    /// the record's end, which the boundary then tells. A registry that
    /// cannot be read owes nothing here: the next read asks again.
    fn end_not_applied_here(&self, job: &meerkat_jobs::StoredJob) -> bool {
        job.terminal_result.is_some()
            && !job.machine_state.end_taken_by_completed_run
            && self
                .ops_registry
                .snapshot(&operation_id_for_job(&JobId::from_string(
                    job.job_id.as_str(),
                )))
                .is_ok_and(|operation| operation.is_none())
    }

    async fn ensure_recovered(&self) -> Result<(), ShellError> {
        let _guard = self.recovery_lock.lock().await;
        self.reconcile_recovered_jobs().await
    }

    async fn reconcile_recovered_jobs(&self) -> Result<(), ShellError> {
        let Some(durable) = &self.durable else {
            return Ok(());
        };
        let jobs = durable
            .job_store
            .list_for_origin(&durable.realm_id, &durable.origin_session_id, usize::MAX)
            .await
            .map_err(shell_job_error)?;
        let service = durable.service();
        let now = unix_time_ms();
        for job in &jobs {
            if let Some(write) = expired_running_attempt(job, now)? {
                service
                    .observe_lease_expired(&job.job_id, write, now)
                    .await
                    .map_err(shell_job_error)?;
            }
        }
        let loss_observed = durable
            .job_store
            .list_for_origin(&durable.realm_id, &durable.origin_session_id, usize::MAX)
            .await
            .map_err(shell_job_error)?;
        // Asked at most once per pass, and only when a resumable monitor is
        // about to be run again.
        let mut monitor_rerun_answer: Option<MonitorRerunAnswer> = None;
        for job in &loss_observed {
            let lost = job.machine_state.lifecycle_phase == JobPhase::LossObserved;
            // A cancel request stands until the job ends. A cancellation
            // accepted before the worker lease expired remains the durable
            // lifecycle intent: the generated RequestCancelLossObserved arm
            // terminalizes the lost job before replay, checkpoint resume or
            // worker-loss classification is considered. A job that waits
            // for a retry with its request set ends the same way
            // (RequestCancelRetryScheduled) and is not started again below;
            // a retry is refused to a job whose cancel was requested, so
            // only a record written before that refusal existed waits so.
            if job.machine_state.cancel_requested
                && (lost || job.machine_state.lifecycle_phase == JobPhase::RetryScheduled)
            {
                service
                    .request_cancel(&job.job_id)
                    .await
                    .map_err(shell_job_error)?;
                continue;
            }
            if !lost {
                continue;
            }
            // A resumable monitor is run again only while its session may
            // still start one. Where it may not, the session's own tool's
            // monitor ends here, so no later recovery runs it either, and
            // any other monitor is left as it is for the host's route. Where
            // the session's say could not be read, nothing is decided: the
            // monitor is left as it is and the next recovery asks again.
            if is_resumable_monitor_job(job) {
                let answer = match monitor_rerun_answer {
                    Some(answer) => answer,
                    None => *monitor_rerun_answer.insert(self.monitor_rerun_answer(durable).await),
                };
                match answer {
                    MonitorRerunAnswer::Admitted => {}
                    MonitorRerunAnswer::Refused => {
                        if monitor_started_by_session_tool(job) {
                            end_monitor_not_permitted(&service, &job.job_id, now).await?;
                        }
                        continue;
                    }
                    MonitorRerunAnswer::NotKnown => continue,
                }
            }
            match job.spec.restart_class {
                RestartClass::Replayable => {
                    service
                        .schedule_retry(&job.job_id, now)
                        .await
                        .map_err(shell_job_error)?;
                }
                RestartClass::CheckpointResumable if job.machine_state.checkpoint_ref.is_some() => {
                    service
                        .schedule_retry(&job.job_id, now)
                        .await
                        .map_err(shell_job_error)?;
                }
                RestartClass::CheckpointResumable => {
                    service
                        .mark_needs_attention(
                            &job.job_id,
                            now,
                            JobFailureCode::new("monitor_checkpoint_missing")
                                .map_err(shell_job_error)?,
                        )
                        .await
                        .map_err(shell_job_error)?;
                }
                RestartClass::Adoptable => {
                    service
                        .mark_needs_attention(
                            &job.job_id,
                            now,
                            JobFailureCode::new("adoptable_runner_reconciliation_unavailable")
                                .map_err(shell_job_error)?,
                        )
                        .await
                        .map_err(shell_job_error)?;
                }
                RestartClass::NonResumable => {
                    service
                        .classify_worker_loss(&job.job_id, now)
                        .await
                        .map_err(shell_job_error)?;
                }
            }
        }
        let restartable = durable
            .job_store
            .list_for_origin(&durable.realm_id, &durable.origin_session_id, usize::MAX)
            .await
            .map_err(shell_job_error)?;
        for job in restartable {
            if !matches!(
                job.machine_state.lifecycle_phase,
                JobPhase::Queued | JobPhase::RetryScheduled
            ) || !matches!(
                job.spec.restart_class,
                RestartClass::Replayable | RestartClass::CheckpointResumable
            ) || (job.machine_state.lifecycle_phase == JobPhase::RetryScheduled
                && job
                    .machine_state
                    .retry_due_at_ms
                    .is_some_and(|retry_due_at_ms| now < retry_due_at_ms))
            {
                continue;
            }
            let runner_spec = load_runner_spec(durable, &job).await?;
            let Some(monitor) = runner_spec.monitor.clone() else {
                continue;
            };
            // The same rule for a monitor whose retry was already scheduled,
            // or that was submitted and never claimed: it starts only while
            // its session may still start one, and is left as it is where
            // the session's say could not be read.
            let answer = match monitor_rerun_answer {
                Some(answer) => answer,
                None => *monitor_rerun_answer.insert(self.monitor_rerun_answer(durable).await),
            };
            match answer {
                MonitorRerunAnswer::Admitted => {}
                MonitorRerunAnswer::Refused => {
                    if monitor_started_by_session_tool(&job) {
                        end_monitor_not_permitted(&service, &job.job_id, now).await?;
                    }
                    continue;
                }
                MonitorRerunAnswer::NotKnown => continue,
            }
            self.start_recovered_monitor(durable.clone(), job, runner_spec, monitor)
                .await?;
        }
        // The session's shell jobs that a limit holds back start here when a
        // slot is free: every shell job call of the session runs this pass.
        // A job an earlier host process left waiting is not started: the
        // pass ends it, told. A pass that fails leaves the jobs as they are
        // and does not fail the call. A model-call boundary's pass starts
        // none (it is there to tell, and its poll runs before the boundary
        // applies a staged tool filter, as for the recorded monitors above):
        // it only ends what an earlier process left waiting, which the read
        // below then delivers like the end of a job the host lost.
        let queue_pass = if self
            .boundary_pass
            .load(std::sync::atomic::Ordering::Acquire)
        {
            self.end_jobs_an_earlier_process_left_waiting().await
        } else {
            self.start_waiting_jobs().await.map(|_still_waiting| ())
        };
        if let Err(error) = queue_pass {
            warn!(%error, "a pass over the session's waiting shell jobs failed");
        }
        let recovered = durable
            .job_store
            .list_for_origin(&durable.realm_id, &durable.origin_session_id, usize::MAX)
            .await
            .map_err(shell_job_error)?;
        for job in recovered {
            let Some(terminal_result) = job.terminal_result.as_ref() else {
                continue;
            };
            let public_job_id = JobId::from_string(job.job_id.as_str());
            durable
                .delivery_projector
                .project_job(public_job_id.as_ref())
                .await
                .map_err(|error| {
                    shell_io(format!(
                        "job delivery recovery failed for {public_job_id}: {error}"
                    ))
                })?;
            // A completed run of the agent took this end under an earlier
            // registration of the session, and the job's record holds that:
            // it is not registered again, so no run is told it and no host
            // event is emitted for it. The job stays readable by its id.
            if job.machine_state.end_taken_by_completed_run {
                durable
                    .delivery_projector
                    .acknowledge_applied(public_job_id.as_ref())
                    .await
                    .map_err(|error| {
                        shell_io(format!(
                            "runtime delivery acknowledgement failed for {public_job_id}: {error}"
                        ))
                    })?;
                continue;
            }
            // An ended job runs nothing: its operation is registered without
            // a capacity check, under the admission lock like every
            // registration.
            let operation_id = {
                let _admission = self.admission_lock.lock().await;
                self.register_operation_within(&public_job_id, None)?
            };
            // The operation holds a job's end already: a party applied this
            // end, and only the acknowledgement is left. An operation that
            // is over for another reason (its registration's teardown ended
            // it) holds no job's end and is not taken for one.
            if operation_holds_a_job_end(&*self.ops_registry, &operation_id)
                .map_err(shell_ops_error)?
            {
                durable
                    .delivery_projector
                    .acknowledge_applied(public_job_id.as_ref())
                    .await
                    .map_err(|error| {
                        shell_io(format!(
                            "runtime delivery acknowledgement failed for {public_job_id}: {error}"
                        ))
                    })?;
                continue;
            }
            let status = match hydrate_job(durable, job.clone()).await {
                Ok(hydrated) => hydrated.status,
                Err(error) => terminal_projection_status(terminal_result, error.to_string()),
            };
            // The stored end was read into a status with the admission lock
            // let go, and another party may have applied the same end
            // meanwhile: the job's own worker, a shell cancel, the queue's
            // pass, a pass of the session's other manager. The operation is
            // therefore read again here, after the last thing this pass
            // awaits for the job, and the end is applied only to an
            // operation that is not over.
            let end_is_held = {
                let _admission = self.admission_lock.lock().await;
                apply_end_unless_over(
                    &*self.ops_registry,
                    &operation_id,
                    &status,
                    stored_end_applier(&job),
                )
                .map_err(shell_ops_error)?
                    || operation_holds_a_job_end(&*self.ops_registry, &operation_id)
                        .map_err(shell_ops_error)?
            };
            // Nothing was applied for the job and its operation holds no
            // job's end: the operation is over for another reason. The end
            // is not acknowledged as applied, so its delivery stays pending
            // for a registration that can take it.
            if !end_is_held {
                warn!(
                    job_id = %public_job_id,
                    "the job's operation is over without the job's end; its delivery stays pending"
                );
                continue;
            }
            durable
                .delivery_projector
                .acknowledge_applied(public_job_id.as_ref())
                .await
                .map_err(|error| {
                    shell_io(format!(
                        "runtime delivery acknowledgement failed for {public_job_id}: {error}"
                    ))
                })?;
        }
        Ok(())
    }

    async fn resolved_shell_path(&self) -> Result<PathBuf, ShellError> {
        if let Some(path) = self.resolved_shell_path.lock().await.as_ref() {
            return Ok(path.clone());
        }
        let path = self.config.resolve_shell_path_auto_async().await?;
        *self.resolved_shell_path.lock().await = Some(path.clone());
        Ok(path)
    }

    /// The session's limit as the registry judges it: the configured
    /// number plus this session's registered, not started operations of
    /// waiting jobs, which the registry counts and the limit does not.
    fn operation_admission_limit(&self) -> Result<Option<usize>, ShellError> {
        Ok(match self.config.max_concurrent_processes {
            0 => None,
            limit => Some(limit.saturating_add(self.waiting_operation_count()?)),
        })
    }

    /// This session's shell job operations that are registered and not
    /// started: the operations of its waiting jobs. Read from the
    /// session's registry, the one record of them, so every manager of
    /// the session and a registry recovered after a restart give the same
    /// number. Every registration of a job's operation is made under the
    /// admission lock, as every judgement is, so a job that starts at once
    /// is never counted here between its registration and its start.
    fn waiting_operation_count(&self) -> Result<usize, ShellError> {
        Ok(self
            .ops_registry
            .list_operations()
            .map_err(shell_ops_error)?
            .iter()
            .filter(|operation| {
                operation.kind == OperationKind::BackgroundToolOp
                    && operation.source_label == JOB_OPERATION_SOURCE
                    && operation.status == OperationStatus::Provisioning
            })
            .count())
    }

    /// The jobs whose operations this manager registered and that are still
    /// registered and not started: the jobs it holds waiting, by the
    /// session's registry.
    fn waiting_operation_jobs(&self) -> Result<Vec<JobId>, ShellError> {
        let registered: Vec<(JobId, OperationId)> = self
            .canonical_job_ops
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .iter()
            .map(|(job_id, operation_id)| (job_id.clone(), operation_id.clone()))
            .collect();
        let mut waiting = Vec::new();
        for (job_id, operation_id) in registered {
            if self
                .ops_registry
                .snapshot(&operation_id)
                .map_err(shell_ops_error)?
                .is_some_and(|snapshot| snapshot.status == OperationStatus::Provisioning)
            {
                waiting.push(job_id);
            }
        }
        Ok(waiting)
    }

    /// Register the operation of a job that waits: registered in the
    /// session's registry, not started, and without a capacity check. It
    /// exists from the submit on, so whatever is recorded about a job's
    /// operation is recorded for a waiting job as for a running one, and
    /// the session reads as holding an operation while its job waits. The
    /// queue pass starts it under the same id. Registering one that is
    /// registered changes nothing.
    fn register_waiting_operation(&self, job_id: &JobId) -> Result<OperationId, ShellError> {
        let operation_id = operation_id_for_job(job_id);
        let registered = self
            .ops_registry
            .snapshot(&operation_id)
            .map_err(shell_ops_error)?;
        match registered {
            None => {
                self.ops_registry
                    .register_operation_with_admission_limit(
                        self.job_operation_spec(job_id, &operation_id),
                        None,
                    )
                    .map_err(shell_ops_error)?;
            }
            // Started or over already: it is not a waiting operation.
            Some(snapshot) if snapshot.status != OperationStatus::Provisioning => {
                return Ok(operation_id);
            }
            Some(_) => {}
        }
        self.canonical_job_ops
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(job_id.clone(), operation_id.clone());
        Ok(operation_id)
    }

    fn job_operation_spec(&self, job_id: &JobId, operation_id: &OperationId) -> OperationSpec {
        // A job of the durable job store has a record of its own, and that
        // record tells the job's end to its session. The operation says so
        // by its typed source: a background tool operation whose source is
        // a detached job is one whose end the job's record tells, so the
        // registry does not hold that end as untold and does not keep the
        // operation for a later registration.
        let operation_source = self.durable.as_ref().map(|durable| {
            meerkat_core::ops_lifecycle::OperationSource::DetachedJob {
                realm_id: durable.realm_id.clone(),
                job_id: job_id.to_string(),
            }
        });
        OperationSpec {
            id: operation_id.clone(),
            kind: OperationKind::BackgroundToolOp,
            owner_session_id: self.owner_bridge_session_id.clone(),
            display_name: format!("shell background job {job_id}"),
            source_label: JOB_OPERATION_SOURCE.to_string(),
            operation_source,
            child_session_id: None,
            expect_peer_channel: false,
        }
    }

    fn register_operation(&self, job_id: &JobId) -> Result<OperationId, ShellError> {
        self.register_operation_within(job_id, self.operation_admission_limit()?)
    }

    /// Register the job's operation under `limit` and start it. `None`
    /// registers it without a capacity check: for a job whose place a
    /// capacity slot already holds, and for a job that is already over,
    /// which runs nothing. An operation that was registered while its job
    /// waited is started here and stops being a waiting operation.
    fn register_operation_within(
        &self,
        job_id: &JobId,
        limit: Option<usize>,
    ) -> Result<OperationId, ShellError> {
        let operation_id = operation_id_for_job(job_id);
        if let Some(registered) = self
            .ops_registry
            .snapshot(&operation_id)
            .map_err(shell_ops_error)?
        {
            if registered.status == OperationStatus::Provisioning {
                self.ops_registry
                    .provisioning_succeeded(&operation_id)
                    .map_err(shell_ops_error)?;
            }
            self.canonical_job_ops
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .insert(job_id.clone(), operation_id.clone());
            return Ok(operation_id);
        }
        self.ops_registry
            .register_operation_with_admission_limit(
                self.job_operation_spec(job_id, &operation_id),
                limit,
            )
            .map_err(shell_ops_error)?;
        self.ops_registry
            .provisioning_succeeded(&operation_id)
            .map_err(shell_ops_error)?;
        self.canonical_job_ops
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(job_id.clone(), operation_id.clone());
        Ok(operation_id)
    }

    /// Direct callers without a stable tool-call key get a new job each time.
    pub async fn spawn_job(
        &self,
        command: &str,
        working_dir: Option<&Path>,
        timeout_secs: u64,
    ) -> Result<JobId, ShellError> {
        let nonce = meerkat_core::time_compat::new_uuid_v7().to_string();
        self.spawn_job_for_call(command, working_dir, timeout_secs, &nonce)
            .await
    }

    #[instrument(
        skip(self, command, working_dir, tool_call_id),
        fields(timeout_secs, has_working_dir = working_dir.is_some())
    )]
    pub async fn spawn_job_for_call(
        &self,
        command: &str,
        working_dir: Option<&Path>,
        timeout_secs: u64,
        tool_call_id: &str,
    ) -> Result<JobId, ShellError> {
        self.spawn_job_for_call_in_run(command, working_dir, timeout_secs, tool_call_id, None, None)
            .await
    }

    /// Like [`Self::spawn_job_for_call`], recording the run the call belongs
    /// to in the job's process custody. `stdin` is the text the call gave
    /// for the command's standard input, if any.
    ///
    /// This is the route of every caller that is not the session's own tool
    /// call (the host, a call without a tool call identity): the job's end is
    /// a notice for the session and starts no turn of its own.
    pub(crate) async fn spawn_job_for_call_in_run(
        &self,
        command: &str,
        working_dir: Option<&Path>,
        timeout_secs: u64,
        tool_call_id: &str,
        run_id: Option<&meerkat_core::RunId>,
        stdin: Option<&str>,
    ) -> Result<JobId, ShellError> {
        self.spawn_runner_for_call(
            command,
            working_dir,
            timeout_secs,
            JobCall::OutsideRound(tool_call_id, run_id),
            stdin,
            None,
            None,
            Some(BackgroundJobStarter::Host),
            None,
            RestartClass::NonResumable,
            None,
        )
        .await
    }

    /// The session's own `shell` tool call starts a background job, running
    /// the call's single native entry step immediately before the durable job
    /// handoff. A refusal publishes no job and spawns nothing. `stdin` is the
    /// text the call gave for the command's standard input, if any. This is
    /// the only start whose job, when it ends, gives the session's idle agent
    /// a turn of its own with the result.
    #[allow(clippy::too_many_arguments)]
    pub(crate) async fn spawn_job_for_call_in_run_entering(
        &self,
        command: &str,
        working_dir: Option<&Path>,
        timeout_secs: u64,
        call: JobCall<'_>,
        stdin: Option<&str>,
        entry: super::custody_spawn::EntryHook<'_>,
        starter_work: Option<&meerkat_core::retained_work::RetainedWorkIdentity>,
    ) -> Result<JobId, ShellError> {
        self.spawn_runner_for_call(
            command,
            working_dir,
            timeout_secs,
            call,
            stdin,
            None,
            None,
            Some(BackgroundJobStarter::SessionTool),
            starter_work,
            RestartClass::NonResumable,
            entry,
        )
        .await
    }

    pub async fn spawn_monitor_for_call(
        &self,
        command: &str,
        working_dir: Option<&Path>,
        timeout_secs: u64,
        tool_call_id: &str,
        options: MonitorStartOptions,
    ) -> Result<JobId, ShellError> {
        // The host's own route: the job records that the session's tool
        // did not start this monitor.
        self.spawn_monitor(
            command,
            working_dir,
            timeout_secs,
            JobCall::OutsideRound(tool_call_id, None),
            options,
            None,
            MonitorStarter::Host,
        )
        .await
    }

    /// The session's own tool starts a monitor. Like
    /// [`Self::spawn_monitor_for_call`], recording the run the call belongs to
    /// in the monitor's process custody, so interrupted-run evidence covers
    /// monitors like any other tool process, and running the call's single
    /// native entry step, when it has one, immediately before the durable job
    /// handoff, after every local validation step. A refusal publishes no job.
    #[allow(clippy::too_many_arguments)]
    pub(crate) async fn spawn_monitor_for_call_in_run_entering(
        &self,
        command: &str,
        working_dir: Option<&Path>,
        timeout_secs: u64,
        call: JobCall<'_>,
        options: MonitorStartOptions,
        entry: super::custody_spawn::EntryHook<'_>,
    ) -> Result<JobId, ShellError> {
        // The session's own tool: the job records it.
        self.spawn_monitor(
            command,
            working_dir,
            timeout_secs,
            call,
            options,
            entry,
            MonitorStarter::SessionTool,
        )
        .await
    }

    #[allow(clippy::too_many_arguments)]
    async fn spawn_monitor(
        &self,
        command: &str,
        working_dir: Option<&Path>,
        timeout_secs: u64,
        call: JobCall<'_>,
        options: MonitorStartOptions,
        entry: super::custody_spawn::EntryHook<'_>,
        starter: MonitorStarter,
    ) -> Result<JobId, ShellError> {
        if options.restart_class == RestartClass::Adoptable {
            return Err(shell_io(
                "agent-authored script monitors cannot claim adoptable restart semantics",
            ));
        }
        if options.protocol == MonitorOutputProtocol::Lines
            && options.restart_class != RestartClass::NonResumable
        {
            return Err(shell_io(
                "line monitor protocol is non-resumable because it has no caller-stable \
                 notification identity; use framed_jsonl with stable keys for recovery",
            ));
        }
        MonitorProtocolDecoder::new(options.protocol, options.limits)
            .map_err(|error| shell_io(error.to_string()))?;
        self.spawn_runner_for_call(
            command,
            working_dir,
            timeout_secs,
            call,
            // A monitor is given no standard-input text.
            None,
            Some(MonitorRunnerSpecification {
                protocol: options.protocol,
                limits: options.limits,
                delivery: options.delivery,
            }),
            Some(starter),
            None,
            None,
            options.restart_class,
            entry,
        )
        .await
    }

    #[allow(clippy::too_many_arguments)]
    async fn spawn_runner_for_call(
        &self,
        command: &str,
        working_dir: Option<&Path>,
        timeout_secs: u64,
        call: JobCall<'_>,
        stdin: Option<&str>,
        monitor: Option<MonitorRunnerSpecification>,
        monitor_starter: Option<MonitorStarter>,
        job_starter: Option<BackgroundJobStarter>,
        starter_work: Option<&meerkat_core::retained_work::RetainedWorkIdentity>,
        restart_class: RestartClass,
        entry: super::custody_spawn::EntryHook<'_>,
    ) -> Result<JobId, ShellError> {
        if !self.exports_canonical_async_ops() {
            return Err(shell_io(
                "detached shell requires canonical session, operation, and durable storage binding",
            ));
        }
        self.config.check_allowlist(command)?;
        self.ensure_recovered().await?;
        let durable = self.durable()?.clone();

        let resolved_dir = if let Some(dir) = working_dir {
            self.config.validate_working_dir_async(dir).await?
        } else {
            self.config.default_working_dir_async().await?
        };
        let placement = self
            .config
            .execution_placement_for_working_dir_async(&resolved_dir)
            .await?;
        let shell_path = self.resolved_shell_path().await?;
        // Judged here on the program this manager launches: the calling tool
        // judges its own resolved program, and a tool can be paired with a
        // manager of another configuration. Refused before the specification
        // is stored.
        if stdin.is_some() && !super::custody_spawn::takes_stdin(&shell_path) {
            return Err(shell_io(super::custody_spawn::stdin_not_taken(&shell_path)));
        }
        // A declared secret slot with no value refuses the job here, before
        // its specification is stored or anything is spawned.
        let mut launch_environment = super::custody_spawn::environment(
            &self.config,
            &self.secret_slots,
            &resolved_dir,
            &self.confinement,
        )
        .await?;
        let redactions = launch_redactions(&self.config, &launch_environment);
        // The command and the standard-input text are both written into the
        // durable specification.
        if redactions.iter().any(|resolved_value| {
            command.contains(resolved_value)
                || stdin.is_some_and(|text| text.contains(resolved_value))
        }) {
            return Err(shell_io(
                "detached command or its standard-input text contains a resolved environment \
                 value; reference the environment variable instead of persisting credential \
                 material",
            ));
        }
        let submitted_at_unix = unix_time_secs();
        let runner_spec = ShellRunnerSpecification {
            command: command.to_string(),
            working_dir: resolved_dir.display().to_string(),
            placement: placement.clone(),
            timeout_secs,
            stdin: stdin.map(str::to_owned),
            monitor: monitor.clone(),
            secret_slots: self
                .secret_slots
                .declared
                .iter()
                .map(|slot| slot.as_str().to_owned())
                .collect(),
        };
        let encoded_spec = encode_shell_artifact(&runner_spec).map_err(|error| {
            shell_io(format!("cannot encode shell runner specification: {error}"))
        })?;
        let runner_label = if monitor.is_some() {
            "monitor"
        } else {
            "shell"
        };
        let (execution_intent_id, submission_key) =
            call.job_keys(runner_label, &durable.origin_session_id)?;
        let interaction_lineage_id = InteractionLineageId::from_string(format!(
            "{runner_label}-session:{}",
            durable.origin_session_id
        ))
        .map_err(shell_job_error)?;
        let (tool, runner) = if monitor.is_some() {
            (
                ToolIdentity::new(
                    "monitor_start",
                    monitor_starter.map_or("v1", MonitorStarter::recorded_version),
                )
                .map_err(shell_job_error)?,
                RunnerIdentity::new(MONITOR_RUNNER_NAME, "v1").map_err(shell_job_error)?,
            )
        } else {
            (
                ToolIdentity::new("shell", "v1").map_err(shell_job_error)?,
                RunnerIdentity::new(SHELL_RUNNER_NAME, "v1").map_err(shell_job_error)?,
            )
        };
        // One admission of a background job at a time for this session, so
        // waiting jobs keep the order they were submitted in. What a shell
        // job may do when a limit holds it back is judged here, before
        // anything of it is stored: a job the queue has no room for, or one
        // that may not wait, is refused with nothing written.
        let _admission = self.admission_lock.lock().await;
        call.check_prior_submission(&durable, runner_label, &tool, &submission_key)
            .await?;
        let queue = if monitor.is_none() {
            Some(
                self.judge_queue_before_submit(&durable, &submission_key)
                    .await?,
            )
        } else {
            None
        };
        // A monitor never waits. Its place under the session's limit is
        // taken here, before anything of it is stored, so a monitor over the
        // limit is refused with nothing written and no failed job. A replay
        // of an admitted call is judged where it claims.
        let mut monitor_slot = None;
        if monitor.is_some()
            && !matches!(
                durable
                    .job_store
                    .get_by_submission_key(&durable.realm_id, &submission_key)
                    .await,
                Ok(Some(_))
            )
        {
            match self.try_capacity_slot()? {
                Ok(slot) => monitor_slot = Some(slot),
                Err(held) => return Err(self.capacity_refusal(held, 0)),
            }
        }
        // Reviewed entry boundary for a detached call: before its first
        // externally visible write (the durable runner specification
        // artifact), after pure validation only. A refusal persists no
        // command or runner data, publishes no job and spawns nothing. The
        // artifact, the job handoff and the later spawn by the job owner are
        // this one entered effect, not further entries.
        super::custody_spawn::enter_physical(entry).map_err(ShellError::Io)?;
        let spec_blob = durable
            .blob_store
            .put_artifact(SHELL_RUNNER_MEDIA_TYPE, &encoded_spec)
            .await
            .map_err(|error| {
                shell_io(format!(
                    "cannot persist shell runner specification: {error}"
                ))
            })?;
        let spec_ref =
            RunnerSpecificationRef::new(spec_blob.blob_id.to_string()).map_err(shell_job_error)?;
        let canonical_arguments_hash =
            CanonicalArgumentsHash::new(spec_blob.blob_id.to_string()).map_err(shell_job_error)?;
        let spec = JobSpec::new(
            durable.realm_id.clone(),
            durable.origin_session_id.clone(),
            execution_intent_id,
            interaction_lineage_id,
            tool,
            runner,
            restart_class,
            canonical_arguments_hash,
            submission_key.clone(),
        )
        .with_runner_specification_ref(spec_ref)
        // The shell projects the terminal into its own completion feed and
        // re-derives it from the job store on recovery.
        .with_terminal_application(JobTerminalApplication::Producer);
        let service = durable.service();
        let receipt = match service.submit(spec.clone()).await {
            Ok(receipt) => receipt,
            Err(DetachedJobError::SubmissionConflict) => {
                resubmit_under_recorded_specification(&durable, &service, spec, &runner_spec)
                    .await?
            }
            Err(error) => return Err(shell_job_error(error)),
        };
        let public_job_id = JobId::from_string(receipt.job_id.as_str());
        if receipt.deduplicated {
            let existing = service
                .get(&receipt.job_id)
                .await
                .map_err(shell_job_error)?
                .ok_or_else(|| shell_io("deduplicated shell job disappeared"))?;
            if existing.phase != JobPhase::Queued {
                return Ok(public_job_id);
            }
        }
        if let Some(monitor) = &monitor {
            service
                .subscribe(
                    &receipt.job_id,
                    JobSubscription::new(
                        JobSubscriptionId::new("monitor-origin").map_err(shell_job_error)?,
                        durable.origin_session_id.clone(),
                        monitor.delivery.clone(),
                    ),
                )
                .await
                .map_err(shell_job_error)?;
        }

        let (claim, operation_id) = match queue {
            // A background shell job: the limits decide whether it starts now
            // or waits.
            Some(queue) => {
                // Only the session's own tool call states a starter for the
                // job it asks for.
                let call_starter = (job_starter == Some(BackgroundJobStarter::SessionTool))
                    .then_some(CallStarter {
                        retained_work: starter_work,
                    });
                match self
                    .admit_submitted_shell_job(
                        &durable,
                        &service,
                        &receipt,
                        timeout_secs,
                        queue,
                        call_starter,
                    )
                    .await?
                {
                    Some(admitted) => admitted,
                    // The job waits for a slot, or the call joined a job that
                    // does: its receipt names the job, and nothing started.
                    None => return Ok(public_job_id),
                }
            }
            // A monitor: under the session's limit only, and it never waits.
            None => {
                // A replay of a call whose monitor was stored and never
                // claimed takes its place here. Over the limit it is refused
                // and the monitor stays queued for a later replay.
                let slot = match monitor_slot {
                    Some(slot) => slot,
                    None => match self.try_capacity_slot()? {
                        Ok(slot) => slot,
                        Err(held) => return Err(self.capacity_refusal(held, 0)),
                    },
                };
                let claimed_at_ms = unix_time_ms();
                let lease_expires_at_ms = attempt_lease_expiry_ms(claimed_at_ms, timeout_secs);
                let claim = match service
                    .claim_attempt(
                        &receipt.job_id,
                        AttemptClaim::new(
                            WorkerId::new(format!("{runner_label}-worker:{}", std::process::id()))
                                .map_err(shell_job_error)?,
                            claimed_at_ms,
                            lease_expires_at_ms,
                            RunnerHandleRef::new(format!(
                                "inproc-{runner_label}:{}",
                                receipt.job_id
                            ))
                            .map_err(shell_job_error)?,
                        ),
                    )
                    .await
                {
                    Ok(claim) => claim,
                    Err(error) if receipt.deduplicated => {
                        let current = service
                            .get(&receipt.job_id)
                            .await
                            .map_err(shell_job_error)?
                            .ok_or_else(|| shell_io("deduplicated shell job disappeared"))?;
                        if current.phase != JobPhase::Queued {
                            return Ok(public_job_id);
                        }
                        return Err(shell_job_error(error));
                    }
                    Err(error) => return Err(shell_job_error(error)),
                };
                let write = AttemptWriteAuthority::from(&claim);
                // The slot holds the monitor's place, so its operation is
                // registered without a second check.
                let operation_id = match self.register_operation_within(&public_job_id, None) {
                    Ok(operation_id) => operation_id,
                    Err(error) => {
                        terminal_fail(
                            &service,
                            &receipt.job_id,
                            write,
                            "shell_operation_admission_failed",
                        )
                        .await;
                        if let Err(delivery_error) = durable
                            .delivery_projector
                            .project_job(public_job_id.as_ref())
                            .await
                        {
                            warn!(
                                job_id = %public_job_id,
                                %delivery_error,
                                "shell admission failure delivery remains pending"
                            );
                        }
                        return Err(error);
                    }
                };
                drop(slot);
                (claim, operation_id)
            }
        };
        let write = AttemptWriteAuthority::from(&claim);

        // The one call that declares the starter fact for a job that starts
        // at once: a fresh start of a background shell job (never a monitor)
        // by the session's own tool call, before the job's process exists.
        // A job the call leaves waiting is declared where it is held
        // (`admit_submitted_shell_job`).
        if monitor.is_none() && job_starter == Some(BackgroundJobStarter::SessionTool) {
            self.declare_starter_job(&operation_id, &public_job_id, starter_work);
        }

        let spawner = if monitor.is_some() {
            super::ToolProcessSpawner::Monitor {
                job_id: public_job_id.to_string(),
            }
        } else {
            super::ToolProcessSpawner::BackgroundJob {
                job_id: public_job_id.to_string(),
            }
        };
        if monitor.is_some() {
            launch_environment.variables.insert(
                "MEERKAT_MONITOR_SUBMISSION_KEY".into(),
                submission_key.as_str().into(),
            );
            if let Some(checkpoint) = &claim.resume_checkpoint {
                launch_environment.variables.insert(
                    "MEERKAT_MONITOR_CHECKPOINT".into(),
                    checkpoint.as_str().into(),
                );
            }
        }
        let spawned = super::custody_spawn::spawn_in_custody(
            &self.custody_binding(),
            super::custody_spawn::SpawnIdentity {
                spawner,
                tool_call_id: Some(call.id()),
                run_id: call.run_id(),
                tool_round: call.tool_round(),
            },
            &self.confinement,
            super::custody_spawn::ShellLaunch {
                program: shell_path.as_os_str(),
                args: &super::custody_spawn::shell_arguments(&shell_path, command, stdin.is_some()),
                directory: &resolved_dir,
                environment: &launch_environment.variables,
                clear_host_environment: launch_environment.clear_host_environment,
                stdin: stdin.map(str::as_bytes),
            },
            None,
            OwnedProcessGroup::new,
        )
        .await;
        let super::custody_spawn::SpawnedInCustody {
            child,
            process_group,
            hold: custody,
            stdin_feed,
        } = match spawned {
            Ok(spawned) => spawned,
            Err(error) => {
                let confinement_code = confinement_spawn_failure_code(&error);
                // The start call itself reports this failure to the agent, in
                // the turn that made the call. The shell states that fact
                // (a failed end, applied by the start call); the registry's
                // machine withdraws the starter fact for it.
                if let Err(withdraw_error) = self.ops_registry.settle_operation_starter_job(
                    &operation_id,
                    StarterJobEndKind::Failed,
                    StarterJobEndApplier::StartCall,
                ) {
                    warn!(
                        job_id = %public_job_id,
                        %withdraw_error,
                        "the starter fact of a job that failed to spawn could not be withdrawn"
                    );
                }
                terminal_fail(
                    &service,
                    &receipt.job_id,
                    write,
                    confinement_code.unwrap_or("shell_spawn_failed"),
                )
                .await;
                match durable
                    .delivery_projector
                    .project_job(public_job_id.as_ref())
                    .await
                {
                    Ok(()) => {
                        if let Err(projection_error) = self.ops_registry.fail_operation(
                            &operation_id,
                            confinement_code.map_or_else(
                                || format!("shell spawn failed: {error}"),
                                str::to_owned,
                            ),
                        ) {
                            warn!(
                                job_id = %public_job_id,
                                %projection_error,
                                "runtime delivery committed but spawn-failure feed projection remains pending"
                            );
                        } else if let Err(ack_error) = durable
                            .delivery_projector
                            .acknowledge_applied(public_job_id.as_ref())
                            .await
                        {
                            warn!(
                                job_id = %public_job_id,
                                %ack_error,
                                "spawn-failure feed committed but runtime delivery acknowledgement remains pending"
                            );
                        }
                    }
                    Err(delivery_error) => {
                        warn!(
                            job_id = %public_job_id,
                            %delivery_error,
                            "shell spawn failure delivery remains pending; refusing early completion-feed projection"
                        );
                    }
                }
                return Err(ShellError::Io(error));
            }
        };
        let view = BackgroundJob {
            id: public_job_id.clone(),
            command: command.to_string(),
            working_dir: Some(resolved_dir.display().to_string()),
            placement: Some(placement),
            timeout_secs,
            started_at_unix: submitted_at_unix,
            status: JobStatus::Running {
                started_at_unix: submitted_at_unix,
            },
        };
        self.projections
            .lock()
            .await
            .insert(public_job_id.clone(), JobProjection { view });
        let cancel = Arc::new(Notify::new());
        let attempt = AttemptTask {
            job_id: receipt.job_id,
            public_job_id: public_job_id.clone(),
            write,
            timeout_secs,
            child,
            process_group,
            cancel: cancel.clone(),
            durable,
            projections: self.projections.clone(),
            active_attempts: self.active_attempts.clone(),
            ops_registry: self.ops_registry.clone(),
            operation_id,
            redactions,
            resume_progress_cursor: 0,
            output_caps: OutputCaps::from_max_output_chars(self.config.max_output_chars),
            custody,
            stdin_feed,
        };
        let task = match monitor {
            Some(monitor) => spawn_monitor_attempt_task(attempt, monitor),
            None => spawn_attempt_task(attempt),
        };
        self.active_attempts.lock().await.insert(
            public_job_id.clone(),
            ActiveAttempt {
                cancel,
                _task: task,
            },
        );
        self.owe_boundary_recovery();
        info!(job_id = %public_job_id, runner = runner_label, "durable attempt started");
        Ok(public_job_id)
    }

    /// The limits the durable job runtime holds: the queue's bound and the
    /// mob's and the realm's limit. A manager with no durable runtime starts
    /// no background job and reads the defaults.
    fn job_limits(&self) -> ShellJobLimits {
        self.durable
            .as_ref()
            .map(|durable| durable.job_limits.clone())
            .unwrap_or_default()
    }

    /// The limit of `scope` on shell processes that run at once.
    fn limit_of(&self, scope: JobCapacityWait) -> u64 {
        let limit = match scope {
            JobCapacityWait::Session | JobCapacityWait::NotWaiting => {
                self.config.max_concurrent_processes
            }
            JobCapacityWait::Mob => self.job_limits().max_concurrent_processes_per_mob,
            JobCapacityWait::Realm => self.job_limits().max_concurrent_processes_per_realm,
        };
        u64::try_from(limit).unwrap_or(u64::MAX)
    }

    /// The limits above the session's own, which the job store judges with
    /// the claim: the mob of the member the host recorded on the job, and the
    /// realm. A job of no mob member is held to no mob limit.
    fn shared_capacity(&self, stored: &meerkat_jobs::StoredJob) -> JobCapacityRequest {
        let mut limits = Vec::new();
        if self.job_limits().max_concurrent_processes_per_mob > 0
            && let Some(member) = &stored.spec.origin_member_id
            && let Some(mob) = mob_scope_prefix(member)
        {
            limits.push(JobCapacityLimit::new(
                JobCapacityScope::OriginMemberPrefix(mob),
                self.limit_of(JobCapacityWait::Mob),
            ));
        }
        if self.job_limits().max_concurrent_processes_per_realm > 0 {
            limits.push(JobCapacityLimit::new(
                JobCapacityScope::Store,
                self.limit_of(JobCapacityWait::Realm),
            ));
        }
        JobCapacityRequest::new(
            SHELL_PROCESS_RUNNERS
                .iter()
                .map(|runner| (*runner).to_string())
                .collect(),
            limits,
        )
    }

    /// This session's background shell jobs that a limit holds back, in the
    /// order they were submitted.
    async fn own_waiting_jobs(
        &self,
        durable: &DurableShellJobRuntime,
    ) -> Result<Vec<meerkat_jobs::StoredJob>, ShellError> {
        let mut waiting = durable
            .job_store
            .list_for_origin(&durable.realm_id, &durable.origin_session_id, usize::MAX)
            .await
            .map_err(shell_job_error)?
            .into_iter()
            .filter(is_waiting_shell_job)
            .collect::<Vec<_>>();
        // Submission order. A job id is `job_` and a version 7 UUID, and
        // the UUIDs one process generates are ordered by their creation,
        // also within a millisecond (the uuid crate's shared context). One
        // session's submits come from one process, one at a time under the
        // admission lock.
        waiting.sort_by(|left, right| left.job_id.as_str().cmp(right.job_id.as_str()));
        Ok(waiting)
    }

    /// Why and where `stored` waits among `waiting`, this session's waiting
    /// jobs. `None` for a job no limit holds back.
    fn queue_facts_among(
        &self,
        waiting: &[meerkat_jobs::StoredJob],
        stored: &meerkat_jobs::StoredJob,
    ) -> Option<JobQueueFacts> {
        let scope = queue_scope(stored.machine_state.capacity_wait)?;
        let ahead = waiting.iter().position(|job| job.job_id == stored.job_id)?;
        Some(JobQueueFacts {
            scope,
            limit: self.limit_of(stored.machine_state.capacity_wait),
            position: u64::try_from(ahead).unwrap_or(u64::MAX).saturating_add(1),
        })
    }

    /// What a background shell job may do when a limit holds it back, judged
    /// before anything of it is stored.
    ///
    /// Where the job store judges capacity and the queue has a bound, a held
    /// job waits, unless the session's queue is full: then the call is
    /// refused. Where nothing may wait (a bound of 0, a store that judges no
    /// capacity, or a manager that does not judge the session's queue: see
    /// [`Self::queue_bound`]), the session's limit is judged at once, by
    /// taking the job's slot now, and a call over it is refused. A store that
    /// judges no capacity cannot hold a mob's or a realm's limit either, so a
    /// call under such a limit is refused there. A replay of an admitted call
    /// is never refused here: it joins its job.
    async fn judge_queue_before_submit(
        &self,
        durable: &DurableShellJobRuntime,
        submission_key: &JobSubmissionKey,
    ) -> Result<QueueJudgement, ShellError> {
        let judges_capacity = durable.job_store.judges_capacity();
        let queue_bound = self.queue_bound();
        let admitted_before = matches!(
            durable
                .job_store
                .get_by_submission_key(&durable.realm_id, submission_key)
                .await,
            Ok(Some(_))
        );
        if admitted_before {
            return Ok(QueueJudgement {
                may_wait: queue_bound > 0,
                waiting: Vec::new(),
                slot: None,
                replay: true,
            });
        }
        if !judges_capacity
            && (self.job_limits().max_concurrent_processes_per_mob > 0
                || self.job_limits().max_concurrent_processes_per_realm > 0)
        {
            return Err(self.store_judges_no_limit_refusal());
        }
        let may_wait = queue_bound > 0;
        if !may_wait {
            return match self.try_capacity_slot()? {
                Ok(slot) => Ok(QueueJudgement {
                    may_wait,
                    waiting: Vec::new(),
                    slot: Some(slot),
                    replay: false,
                }),
                Err(held) => Err(self.capacity_refusal(held, 0)),
            };
        }
        let waiting = self.own_waiting_jobs(durable).await?;
        if let Some(head) = waiting.first()
            && waiting.len() >= queue_bound
        {
            let scope = head.machine_state.capacity_wait;
            let limit = self.limit_of(scope);
            return Err(self.capacity_refusal(
                Held {
                    scope,
                    limit,
                    running: limit,
                    recheck_at_ms: None,
                },
                waiting.len(),
            ));
        }
        Ok(QueueJudgement {
            may_wait,
            waiting,
            slot: None,
            replay: false,
        })
    }

    /// Judge the limits for one stored, queued shell job and, where every
    /// one has room, claim its attempt and register its operation.
    ///
    /// The session's own limit is judged first, as a capacity slot in the
    /// session's machine; then the job store judges the mob's and the realm's
    /// limit together with the claim, as one atomic step. A limit without
    /// room gives the slot back and leaves the job queued, so the store never
    /// admits a claim the session then refuses, and no job ends for want of
    /// capacity. The job's operation is registered without a second check:
    /// the slot holds its place until it is.
    async fn admit(
        &self,
        durable: &DurableShellJobRuntime,
        service: &DetachedJobService,
        stored: &meerkat_jobs::StoredJob,
        timeout_secs: u64,
        slot: Option<SyncSlotGuard>,
    ) -> Result<Admission, ShellError> {
        let public_job_id = JobId::from_string(stored.job_id.as_str());
        let slot = match slot {
            Some(slot) => slot,
            None => match self.try_capacity_slot()? {
                Ok(slot) => slot,
                Err(held) => return Ok(Admission::Held(held)),
            },
        };
        let claimed_at_ms = unix_time_ms();
        let claim = AttemptClaim::new(
            WorkerId::new(format!("shell-worker:{}", std::process::id()))
                .map_err(shell_job_error)?,
            claimed_at_ms,
            attempt_lease_expiry_ms(claimed_at_ms, timeout_secs),
            RunnerHandleRef::new(format!("inproc-shell:{}", stored.job_id))
                .map_err(shell_job_error)?,
        );
        let capacity = self.shared_capacity(stored);
        let receipt = if capacity.limits.is_empty() {
            service
                .claim_attempt(&stored.job_id, claim)
                .await
                .map_err(shell_job_error)?
        } else {
            match service
                .claim_attempt_within_capacity(&stored.job_id, claim, &capacity)
                .await
                .map_err(shell_job_error)?
            {
                CapacityAttemptClaim::Claimed(receipt) => receipt,
                CapacityAttemptClaim::Held {
                    scope,
                    limit,
                    running,
                    next_lease_expiry_ms,
                } => {
                    // The slot is dropped here: the session's place is given
                    // back.
                    return Ok(Admission::Held(Held {
                        scope: match scope {
                            JobCapacityScope::Store => JobCapacityWait::Realm,
                            _ => JobCapacityWait::Mob,
                        },
                        limit,
                        running,
                        recheck_at_ms: next_lease_expiry_ms,
                    }));
                }
                _ => {
                    return Err(shell_io(
                        "the job store answered a capacity claim in a form this shell does \
                         not know",
                    ));
                }
            }
        };
        let operation_id = match self.register_operation_within(&public_job_id, None) {
            Ok(operation_id) => operation_id,
            Err(error) => {
                terminal_fail(
                    service,
                    &stored.job_id,
                    AttemptWriteAuthority::from(&receipt),
                    "shell_operation_admission_failed",
                )
                .await;
                if let Err(delivery_error) = durable
                    .delivery_projector
                    .project_job(public_job_id.as_ref())
                    .await
                {
                    warn!(
                        job_id = %public_job_id,
                        %delivery_error,
                        "shell admission failure delivery remains pending"
                    );
                }
                return Err(error);
            }
        };
        drop(slot);
        Ok(Admission::Admitted {
            claim: receipt,
            operation_id,
        })
    }

    /// Declare `job_id` as the starter job of `operation_id`: the session's
    /// own tool call asked for the job. A registry that cannot hold the fact
    /// refuses: the job runs, and its end is a notice only. The shell states
    /// one more raw fact with it: the retained work of the run that made the
    /// call, if that run holds any (a governed run), read from the dispatch.
    /// It decides nothing from that fact.
    fn declare_starter_job(
        &self,
        operation_id: &OperationId,
        job_id: &JobId,
        retained_work: Option<&meerkat_core::retained_work::RetainedWorkIdentity>,
    ) {
        let declared = match retained_work {
            Some(retained_work) => self
                .ops_registry
                .declare_operation_starter_job_with_retained_work(
                    operation_id,
                    job_id.as_ref(),
                    retained_work.clone(),
                ),
            None => self
                .ops_registry
                .declare_operation_starter_job(operation_id, job_id.as_ref()),
        };
        if let Err(error) = declared {
            debug!(
                %job_id,
                %error,
                "the operation registry holds no starter fact for this job; its end will be a notice only"
            );
        }
    }

    /// Admit a background shell job that was just submitted, or leave it
    /// waiting. `Some` is the claim and the operation of a job that starts
    /// now; `None` means the job waits for a slot (or the call joined a job
    /// that already does), and nothing started. `starter` is what the call
    /// states of the job's start when the session's own tool made it: a job
    /// this call leaves waiting is declared with it here, in this call.
    async fn admit_submitted_shell_job(
        &self,
        durable: &DurableShellJobRuntime,
        service: &DetachedJobService,
        receipt: &JobReceipt,
        timeout_secs: u64,
        queue: QueueJudgement,
        starter: Option<CallStarter<'_>>,
    ) -> Result<Option<(AttemptClaimReceipt, OperationId)>, ShellError> {
        let stored = durable
            .job_store
            .get(&receipt.job_id)
            .await
            .map_err(shell_job_error)?
            .ok_or_else(|| shell_io("submitted shell job disappeared"))?;
        if stored.machine_state.lifecycle_phase != JobPhase::Queued {
            // A replay of a call whose job has been claimed joins it.
            return Ok(None);
        }
        if stored.machine_state.capacity_wait != JobCapacityWait::NotWaiting {
            // A replay of a call whose job waits joins it where it stands.
            // Only the manager that judges the session's queue holds the
            // job's operation and a waiter for it.
            if self.judges_session_queue() {
                self.register_waiting_operation(&JobId::from_string(receipt.job_id.as_str()))?;
                self.arm_queue_waiter(durable);
            }
            return Ok(None);
        }
        let waiting = if queue.replay && queue.may_wait {
            self.own_waiting_jobs(durable).await?
        } else {
            queue.waiting
        };
        let admission = match waiting.first() {
            // Jobs of this session already wait: this one waits behind them,
            // for what the first of them waits for.
            Some(head) if queue.may_wait => {
                let scope = head.machine_state.capacity_wait;
                let limit = self.limit_of(scope);
                Admission::Held(Held {
                    scope,
                    limit,
                    running: limit,
                    recheck_at_ms: None,
                })
            }
            _ => match self
                .admit(durable, service, &stored, timeout_secs, queue.slot)
                .await
            {
                Ok(admission) => admission,
                Err(error) if receipt.deduplicated => {
                    let current = service
                        .get(&receipt.job_id)
                        .await
                        .map_err(shell_job_error)?
                        .ok_or_else(|| shell_io("deduplicated shell job disappeared"))?;
                    if current.phase != JobPhase::Queued {
                        return Ok(None);
                    }
                    return Err(error);
                }
                Err(error) => return Err(error),
            },
        };
        match admission {
            Admission::Admitted {
                claim,
                operation_id,
            } => Ok(Some((claim, operation_id))),
            Admission::Held(held) if queue.may_wait => {
                // This process holds the job from before its record says
                // that it waits, so no pass of this process takes it for one
                // an earlier process left.
                durable.waiting_holds.hold(&receipt.job_id);
                if let Err(error) = service.hold_for_capacity(&receipt.job_id, held.scope).await {
                    durable.waiting_holds.release(&receipt.job_id);
                    return Err(shell_job_error(error));
                }
                // The job's operation exists from here on, registered and
                // not started; the queue pass starts it under the same id.
                let waiting_job = JobId::from_string(receipt.job_id.as_str());
                let operation_id = self.register_waiting_operation(&waiting_job)?;
                // The session's own tool call asked for this job, and this
                // is still that call: it declares the job as its operation's
                // starter job now, as the call of a job that starts at once
                // does. The fact is the registry's from here on. The session
                // reads as owing the job a turn while the job waits, so the
                // end of something else does not retire the registration
                // that waits for it; the job's own end, whenever a pass has
                // started it, gives the agent its turn; and an end no
                // attempt observed (a cancel while it waits, a job that
                // cannot be started from its specification) withdraws the
                // fact as for any job. A replay that joins a job that
                // already waits declares nothing: the first call's fact
                // stands, in the registration that took it.
                if let Some(starter) = starter {
                    self.declare_starter_job(&operation_id, &waiting_job, starter.retained_work);
                }
                self.arm_queue_waiter(durable);
                info!(
                    job_id = %receipt.job_id,
                    scope = ?held.scope,
                    "background shell job waits for a slot"
                );
                Ok(None)
            }
            Admission::Held(held) => {
                // Nothing may wait here, and the session's own limit was
                // judged before the job was stored: a mob's or the realm's
                // limit holds it, which only the store can judge, with the
                // member the host recorded at the insert. The stored job
                // never ran; it is ended as cancelled, its end is delivered
                // as any job's, and the call is refused.
                match service.request_cancel(&receipt.job_id).await {
                    Ok(_) => {
                        if let Err(delivery_error) = durable
                            .delivery_projector
                            .project_job(receipt.job_id.as_str())
                            .await
                        {
                            warn!(
                                job_id = %receipt.job_id,
                                %delivery_error,
                                "the delivery of a refused background shell job's end remains pending"
                            );
                        }
                    }
                    Err(error) => {
                        // The job is stored and was not ended: the answer
                        // says that, not that it was cancelled. It is
                        // queued and was never held, so nothing starts it
                        // but a replay of this call.
                        return Err(shell_io(format!(
                            "a limit on shell processes refused background job {}, and the \
                             job could not be ended: it stays stored as queued ({error})",
                            receipt.job_id
                        )));
                    }
                }
                Err(self.capacity_refusal(held, 0))
            }
        }
    }

    /// Start this session's waiting shell jobs for which a slot is free, in
    /// the order they were submitted, and say whether any still wait.
    ///
    /// The first job a limit still holds back stops the pass: the jobs of
    /// one session start in order. Called when the session's own shell calls
    /// run their recovery pass and when a foreground call gives its slot
    /// back; the queue's waiter runs the same pass.
    pub(crate) async fn start_waiting_jobs(&self) -> Result<bool, ShellError> {
        Ok(self.waiting_jobs_pass(None).await?.still_waiting)
    }

    /// One pass over this session's waiting jobs. `waiter` is the retirement
    /// mark of the queue's waiter when the waiter itself runs the pass: a
    /// pass that leaves nothing waiting sets it before it lets go of the
    /// admission lock, so a job held afterwards arms a new waiter.
    async fn waiting_jobs_pass(
        &self,
        waiter: Option<&AtomicBool>,
    ) -> Result<QueuePass, ShellError> {
        let Some(durable) = self.durable.clone() else {
            return Ok(QueuePass::default());
        };
        if !durable.job_store.judges_capacity() || !self.judges_session_queue() {
            return Ok(QueuePass::default());
        }
        let _admission = self.admission_lock.lock().await;
        let service = durable.service();
        // A job an earlier host process left waiting is not this process's
        // to start: it ends here, told, before anything is registered or
        // started.
        let mut waiting = Vec::new();
        for stored in self.own_waiting_jobs(&durable).await? {
            if durable.waiting_holds.holds(&stored.job_id) {
                waiting.push(stored);
            } else {
                self.end_job_an_earlier_process_left_waiting(&durable, &service, &stored)
                    .await;
            }
        }
        // Every waiting job has its operation registered, not started: also
        // one the session's rebuilt tools found waiting in this process.
        for stored in &waiting {
            self.register_waiting_operation(&JobId::from_string(stored.job_id.as_str()))?;
        }
        // A job this manager holds waiting that another door ended in the
        // store (the host's cancel of a job, the end of an archived
        // session's jobs) is in no queue any more, and no attempt will ever
        // observe its end. Its operation is still registered and not
        // started, and may hold the starter its call declared: it is closed
        // here, as the session's recovery pass closes an ended job, so the
        // session does not go on holding an operation, and owing a turn,
        // for a job that is over. An operation that another manager of the
        // session started or ended no longer reads as registered and not
        // started, and is not taken here. The rule for what such a close
        // wakes is the one for every job: an end applied by anyone but the
        // job's own worker or its own failed start wakes nobody.
        for job_id in self.waiting_operation_jobs()? {
            if waiting
                .iter()
                .any(|stored| stored.job_id.as_str() == job_id.as_ref())
            {
                continue;
            }
            let Ok(domain_id) = meerkat_jobs::JobId::new(job_id.to_string()) else {
                continue;
            };
            let Some(stored) = durable
                .job_store
                .get(&domain_id)
                .await
                .map_err(shell_job_error)?
            else {
                continue;
            };
            let Some(terminal_result) = stored.terminal_result.clone() else {
                continue;
            };
            durable.waiting_holds.release(&domain_id);
            let status = match hydrate_job(&durable, stored).await {
                Ok(hydrated) => hydrated.status,
                Err(error) => terminal_projection_status(&terminal_result, error.to_string()),
            };
            if let Err(error) = self.close_unstarted_job(&durable, &job_id, &status).await {
                // The job is over in the store: the session's next shell
                // job call delivers its end and ends its operation.
                warn!(
                    %job_id,
                    %error,
                    "the end of a waiting shell job that another door ended was not delivered \
                     in this pass"
                );
            }
        }
        let mut still_waiting = waiting.len();
        let mut recheck_at_ms = None;
        for stored in waiting {
            // The session's own slot first: it is judged in memory, and a
            // session that is full reads nothing more in this pass.
            let slot = match self.try_capacity_slot()? {
                Ok(slot) => slot,
                Err(held) => {
                    if stored.machine_state.capacity_wait != held.scope {
                        service
                            .hold_for_capacity(&stored.job_id, held.scope)
                            .await
                            .map_err(shell_job_error)?;
                    }
                    break;
                }
            };
            let runner_spec = match load_runner_spec(&durable, &stored).await {
                Ok(runner_spec) => runner_spec,
                Err(error) => {
                    // The job cannot be started from a specification that
                    // cannot be read. It is not stepped over, which would
                    // let the jobs behind it overtake a job that still
                    // waits: it ends, typed, and leaves the queue, and its
                    // end is delivered and its operation ended here, with
                    // no shell call.
                    warn!(
                        job_id = %stored.job_id,
                        %error,
                        "a waiting shell job's specification could not be read; the job ends"
                    );
                    let reason =
                        JobFailureCode::new(SPECIFICATION_UNREADABLE).map_err(shell_job_error)?;
                    let status = JobStatus::NeedsAttention {
                        error: reason.to_string(),
                    };
                    service
                        .mark_needs_attention(&stored.job_id, unix_time_ms(), reason)
                        .await
                        .map_err(shell_job_error)?;
                    durable.waiting_holds.release(&stored.job_id);
                    if let Err(error) = self
                        .close_unstarted_job(
                            &durable,
                            &JobId::from_string(stored.job_id.as_str()),
                            &status,
                        )
                        .await
                    {
                        // The job is over in the store: the session's next
                        // shell job call delivers its end and ends its
                        // operation, as for any ended job.
                        warn!(
                            job_id = %stored.job_id,
                            %error,
                            "the end of a waiting shell job that could not be started was not \
                             delivered in this pass"
                        );
                    }
                    still_waiting = still_waiting.saturating_sub(1);
                    continue;
                }
            };
            match self
                .admit(
                    &durable,
                    &service,
                    &stored,
                    runner_spec.timeout_secs,
                    Some(slot),
                )
                .await?
            {
                Admission::Held(held) => {
                    if stored.machine_state.capacity_wait != held.scope {
                        service
                            .hold_for_capacity(&stored.job_id, held.scope)
                            .await
                            .map_err(shell_job_error)?;
                    }
                    recheck_at_ms = held.recheck_at_ms;
                    break;
                }
                Admission::Admitted {
                    claim,
                    operation_id,
                } => {
                    still_waiting = still_waiting.saturating_sub(1);
                    durable.waiting_holds.release(&stored.job_id);
                    if let Err(error) = self
                        .start_admitted_shell_job(
                            durable.clone(),
                            stored,
                            runner_spec,
                            claim,
                            operation_id,
                        )
                        .await
                    {
                        // That job ended as failed to start, with its own
                        // record; the jobs behind it are still judged.
                        warn!(%error, "a waiting shell job could not be started");
                    }
                }
            }
        }
        if still_waiting > 0 {
            self.arm_queue_waiter(&durable);
        } else if let Some(retired) = waiter {
            retired.store(true, Ordering::Release);
        } else {
            // Nothing waits any more: the waiter is not kept.
            drop(
                self.queue_waiter
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .take(),
            );
        }
        Ok(QueuePass {
            still_waiting: still_waiting > 0,
            recheck_at_ms,
        })
    }

    /// The part of the queue's pass a model-call boundary runs: the jobs of
    /// this session that an earlier host process left waiting end, told,
    /// and nothing is registered or started.
    async fn end_jobs_an_earlier_process_left_waiting(&self) -> Result<(), ShellError> {
        let Some(durable) = self.durable.clone() else {
            return Ok(());
        };
        if !durable.job_store.judges_capacity() || !self.judges_session_queue() {
            return Ok(());
        }
        let _admission = self.admission_lock.lock().await;
        let service = durable.service();
        for stored in self.own_waiting_jobs(&durable).await? {
            if !durable.waiting_holds.holds(&stored.job_id) {
                self.end_job_an_earlier_process_left_waiting(&durable, &service, &stored)
                    .await;
            }
        }
        Ok(())
    }

    /// End a job of this session that an earlier host process left waiting.
    ///
    /// A waiting job does not outlive the host process that held it, as a
    /// running one does not: the process that held its place in the queue
    /// and its waiter is gone, or lives and no longer serves the session,
    /// and starting it now would run a command long after the call that
    /// asked for it. It never ran. It ends as needing
    /// attention with a code that says why, its end is delivered and its
    /// operation ended, as for a waiting job that cannot be started. Only
    /// the manager that judges the session's queue does this, for its own
    /// session: another host process on the same job store cannot tell a
    /// job a live process holds from one a dead process left. The caller
    /// holds the admission lock. A failure leaves the job to the next pass.
    async fn end_job_an_earlier_process_left_waiting(
        &self,
        durable: &DurableShellJobRuntime,
        service: &DetachedJobService,
        stored: &meerkat_jobs::StoredJob,
    ) {
        let ended = async {
            let reason =
                JobFailureCode::new(LEFT_WAITING_BY_AN_EARLIER_PROCESS).map_err(shell_job_error)?;
            // What the session is told: the notice of the job's end carries
            // this sentence; the stored job carries the code.
            let status = JobStatus::NeedsAttention {
                error: LEFT_WAITING_TOLD.to_string(),
            };
            service
                .mark_needs_attention(&stored.job_id, unix_time_ms(), reason)
                .await
                .map_err(shell_job_error)?;
            self.close_unstarted_job(
                durable,
                &JobId::from_string(stored.job_id.as_str()),
                &status,
            )
            .await
        }
        .await;
        match ended {
            Ok(()) => info!(
                job_id = %stored.job_id,
                "a shell job an earlier host process left waiting ended without having run"
            ),
            Err(error) => warn!(
                job_id = %stored.job_id,
                %error,
                "a shell job an earlier host process left waiting could not be ended, or its \
                 end could not be delivered, in this pass; the next pass ends a job that still \
                 waits, and the session's next read of its jobs delivers an end already written"
            ),
        }
    }

    /// Close a waiting job that ended without having run: deliver its end
    /// and end the operation it held since its submit, registered and never
    /// started, as the session's recovery pass does for an ended job. The
    /// caller holds the admission lock.
    async fn close_unstarted_job(
        &self,
        durable: &DurableShellJobRuntime,
        job_id: &JobId,
        status: &JobStatus,
    ) -> Result<(), ShellError> {
        durable
            .delivery_projector
            .project_job(job_id.as_ref())
            .await
            .map_err(|error| shell_io(format!("job delivery failed: {error}")))?;
        let operation_id = self.register_operation_within(job_id, None)?;
        // No attempt ran this job, so no attempt observed its end: it is
        // applied as a recovery pass applies an end it finds in the store,
        // and like that pass only to an operation that is not over (the
        // session's other manager has a lock of its own and may have
        // applied the end while this pass delivered it).
        apply_end_unless_over(
            &*self.ops_registry,
            &operation_id,
            status,
            StarterJobEndApplier::RecoveryPass,
        )
        .map_err(shell_ops_error)?;
        durable
            .delivery_projector
            .acknowledge_applied(job_id.as_ref())
            .await
            .map_err(|error| {
                shell_io(format!(
                    "runtime delivery acknowledgement failed for {job_id}: {error}"
                ))
            })
    }

    /// Start the process of a waiting shell job whose attempt is claimed,
    /// from the specification it was stored with. The call that submitted it
    /// has returned, so the process is recorded with no call and no run, as
    /// a recovered monitor's is.
    ///
    /// A job the session's own tool asked for was declared as its
    /// operation's starter job by the call that left it waiting
    /// (`admit_submitted_shell_job`), in the registration that took the
    /// call: nothing is declared here.
    async fn start_admitted_shell_job(
        &self,
        durable: DurableShellJobRuntime,
        stored: meerkat_jobs::StoredJob,
        runner_spec: ShellRunnerSpecification,
        claim: AttemptClaimReceipt,
        operation_id: OperationId,
    ) -> Result<(), ShellError> {
        let public_job_id = JobId::from_string(stored.job_id.as_str());
        let service = durable.service();
        let write = AttemptWriteAuthority::from(&claim);
        let launch_place = async {
            let resolved_dir = self
                .config
                .validate_working_dir_async(Path::new(&runner_spec.working_dir))
                .await?;
            let shell_path = self.resolved_shell_path().await?;
            Ok::<_, ShellError>((resolved_dir, shell_path))
        }
        .await;
        let (resolved_dir, shell_path) = match launch_place {
            Ok(place) => place,
            Err(error) => {
                self.fail_unstarted_job(
                    &durable,
                    &service,
                    &stored.job_id,
                    &public_job_id,
                    AttemptWriteAuthority::from(&claim),
                    &operation_id,
                    "shell_spawn_failed",
                    format!("shell spawn failed: {error}"),
                )
                .await;
                return Err(error);
            }
        };
        // The job waited, so the values of its secret slots are read now:
        // every launch asks the custody at its own moment. The session's
        // tools may have been built again while it waited, so the slots the
        // job was stored under are judged against this manager's grant
        // first. A job stored under a slot this manager does not hold, or
        // whose slots do not resolve, is never started from another
        // environment: it ends as failed to start, with the code that says
        // why. That includes a custody that cannot answer at this moment: a
        // waiting job that cannot be started ends and leaves the queue,
        // where a call made at once is refused and can be made again.
        //
        // The check runs one way. A job stored under no slot, or under
        // fewer than this manager holds now, starts under the present
        // grant, as a recorded monitor does: a launch takes the environment
        // of its own moment.
        let no_longer_granted = runner_spec.secret_slots.iter().any(|recorded| {
            !self
                .secret_slots
                .declared
                .iter()
                .any(|held| held.as_str() == recorded.as_str())
        });
        // What the job's end says: the refusal's own sentence, which holds
        // a slot's name at most.
        let launch_environment = if no_longer_granted {
            Err((
                WAITING_JOB_SLOT_NO_LONGER_GRANTED.to_owned(),
                shell_io(WAITING_JOB_SLOT_NO_LONGER_GRANTED),
            ))
        } else {
            super::custody_spawn::environment(
                &self.config,
                &self.secret_slots,
                &resolved_dir,
                &self.confinement,
            )
            .await
            .map_err(|refusal| (refusal.to_string(), ShellError::from(refusal)))
        };
        let launch_environment = match launch_environment {
            Ok(launch_environment) => launch_environment,
            Err((told, error)) => {
                self.fail_unstarted_job(
                    &durable,
                    &service,
                    &stored.job_id,
                    &public_job_id,
                    AttemptWriteAuthority::from(&claim),
                    &operation_id,
                    SECRET_SLOT_REFUSED,
                    format!("the job was not started: {told}"),
                )
                .await;
                return Err(error);
            }
        };
        let redactions = launch_redactions(&self.config, &launch_environment);
        let spawned = super::custody_spawn::spawn_in_custody(
            &self.custody_binding(),
            super::custody_spawn::SpawnIdentity {
                spawner: super::ToolProcessSpawner::BackgroundJob {
                    job_id: public_job_id.to_string(),
                },
                tool_call_id: None,
                run_id: None,
                tool_round: None,
            },
            &self.confinement,
            super::custody_spawn::ShellLaunch {
                program: shell_path.as_os_str(),
                args: &super::custody_spawn::shell_arguments(
                    &shell_path,
                    &runner_spec.command,
                    runner_spec.stdin.is_some(),
                ),
                directory: &resolved_dir,
                environment: &launch_environment.variables,
                clear_host_environment: launch_environment.clear_host_environment,
                stdin: runner_spec.stdin.as_deref().map(str::as_bytes),
            },
            None,
            OwnedProcessGroup::new,
        )
        .await;
        let super::custody_spawn::SpawnedInCustody {
            child,
            process_group,
            hold: custody,
            stdin_feed,
        } = match spawned {
            Ok(spawned) => spawned,
            Err(error) => {
                let confinement_code = confinement_spawn_failure_code(&error);
                self.fail_unstarted_job(
                    &durable,
                    &service,
                    &stored.job_id,
                    &public_job_id,
                    AttemptWriteAuthority::from(&claim),
                    &operation_id,
                    confinement_code.unwrap_or("shell_spawn_failed"),
                    confinement_code
                        .map_or_else(|| format!("shell spawn failed: {error}"), str::to_owned),
                )
                .await;
                return Err(ShellError::Io(error));
            }
        };
        let started_at_unix = unix_time_secs();
        self.projections.lock().await.insert(
            public_job_id.clone(),
            JobProjection {
                view: BackgroundJob {
                    id: public_job_id.clone(),
                    command: runner_spec.command,
                    working_dir: Some(resolved_dir.display().to_string()),
                    placement: Some(runner_spec.placement),
                    timeout_secs: runner_spec.timeout_secs,
                    started_at_unix,
                    status: JobStatus::Running { started_at_unix },
                },
            },
        );
        let cancel = Arc::new(Notify::new());
        let task = spawn_attempt_task(AttemptTask {
            job_id: stored.job_id,
            public_job_id: public_job_id.clone(),
            write,
            timeout_secs: runner_spec.timeout_secs,
            child,
            process_group,
            cancel: cancel.clone(),
            durable,
            projections: self.projections.clone(),
            active_attempts: self.active_attempts.clone(),
            ops_registry: self.ops_registry.clone(),
            operation_id,
            redactions,
            resume_progress_cursor: 0,
            output_caps: OutputCaps::from_max_output_chars(self.config.max_output_chars),
            custody,
            stdin_feed,
        });
        self.active_attempts.lock().await.insert(
            public_job_id.clone(),
            ActiveAttempt {
                cancel,
                _task: task,
            },
        );
        // A job the queue starts is a job this manager starts: the next
        // model-call boundary reads the session's jobs again, so that one
        // its host then loses is found like any other.
        self.owe_boundary_recovery();
        info!(job_id = %public_job_id, "waiting shell job started");
        Ok(())
    }

    /// End a claimed job whose process could not be started, as the submit
    /// path ends one: the job fails with `code`, its end is delivered, and
    /// its operation is failed once the delivery is committed.
    #[allow(clippy::too_many_arguments)]
    async fn fail_unstarted_job(
        &self,
        durable: &DurableShellJobRuntime,
        service: &DetachedJobService,
        job_id: &meerkat_jobs::JobId,
        public_job_id: &JobId,
        write: AttemptWriteAuthority,
        operation_id: &OperationId,
        code: &'static str,
        detail: String,
    ) {
        terminal_fail(service, job_id, write, code).await;
        match durable
            .delivery_projector
            .project_job(public_job_id.as_ref())
            .await
        {
            Ok(()) => {
                if let Err(projection_error) =
                    self.ops_registry.fail_operation(operation_id, detail)
                {
                    warn!(
                        job_id = %public_job_id,
                        %projection_error,
                        "runtime delivery committed but spawn-failure feed projection remains pending"
                    );
                } else if let Err(ack_error) = durable
                    .delivery_projector
                    .acknowledge_applied(public_job_id.as_ref())
                    .await
                {
                    warn!(
                        job_id = %public_job_id,
                        %ack_error,
                        "spawn-failure feed committed but runtime delivery acknowledgement remains pending"
                    );
                }
            }
            Err(delivery_error) => {
                warn!(
                    job_id = %public_job_id,
                    %delivery_error,
                    "shell spawn failure delivery remains pending; refusing early completion-feed projection"
                );
            }
        }
    }

    /// Whether the waiter of this session's queue is armed. It is armed only
    /// while a job of the session waits: a session with no waiting job holds
    /// no waiter, no subscription to the job store's signal and no wait on
    /// its completion feed.
    pub(crate) fn queue_waiter_armed(&self) -> bool {
        self.queue_waiter
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .as_ref()
            .is_some_and(QueueWaiter::serves)
    }

    /// Arm the waiter of this session's queue, unless it is armed. Called
    /// under the admission lock.
    ///
    /// The waiter exists only while this manager holds a waiting job. It
    /// runs one pass over the session's waiting jobs each time a slot may
    /// have become free in this process: when a job ends (the job store's
    /// commit signal ticks at every terminal commit, which frees a mob's or
    /// the realm's slot) and when an operation of this session ends (the
    /// session's completion feed advances, which frees a slot of the session:
    /// a shell job's operation ends after its terminal commit, and the
    /// session's limit counts its other operations too). It ends when no job
    /// is left waiting. It runs a first pass at once and reads the feed's
    /// mark before each pass, so an end that falls between a hold and the
    /// wait is not lost. Where a mob's or the realm's limit holds the first
    /// job, it also judges again just after the earliest attempt lease the
    /// store named runs out: a worker that died ends nothing, and its place
    /// is free once its lease is over. A manager without a shared handle arms
    /// nothing: its waiting jobs start at the session's next shell call.
    fn arm_queue_waiter(&self, durable: &DurableShellJobRuntime) {
        let Some(handle) = self.shared_handle.get().cloned() else {
            return;
        };
        let mut waiter = self
            .queue_waiter
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if waiter.as_ref().is_some_and(QueueWaiter::serves) {
            return;
        }
        let job_signal = durable.job_store.outbox_commit_signal();
        let mut job_ends = job_signal.subscribe();
        let mut store_changes = job_signal.subscribe_store_changes();
        let operation_ends = self.ops_registry.completion_feed();
        let retired = Arc::new(AtomicBool::new(false));
        let retiring = retired.clone();
        let task = tokio::spawn(async move {
            loop {
                let seen = operation_ends.as_ref().map(|feed| feed.watermark());
                let recheck_at_ms;
                {
                    let Some(manager) = handle.upgrade() else {
                        return;
                    };
                    match manager.waiting_jobs_pass(Some(&retiring)).await {
                        Ok(pass) if pass.still_waiting => recheck_at_ms = pass.recheck_at_ms,
                        Ok(_) => return,
                        Err(error) => {
                            // The jobs still wait; a store that could not be
                            // read announces nothing when it can be again.
                            warn!(%error, "a pass over the session's waiting shell jobs failed");
                            recheck_at_ms = Some(unix_time_ms().saturating_add(1_000));
                        }
                    }
                }
                // A lease that runs out announces nothing: where the store
                // named one, the next pass is due just after it.
                let lease_ran_out = async {
                    match recheck_at_ms {
                        Some(at_ms) => {
                            let wait_ms = at_ms.saturating_sub(unix_time_ms()).saturating_add(1);
                            tokio::time::sleep(Duration::from_millis(wait_ms)).await;
                        }
                        None => std::future::pending::<()>().await,
                    }
                };
                let operation_ended = async {
                    match (&operation_ends, seen) {
                        (Some(feed), Some(seen)) => {
                            feed.wait_for_advance(seen).await;
                        }
                        _ => std::future::pending::<()>().await,
                    }
                };
                tokio::select! {
                    changed = job_ends.changed() => {
                        if changed.is_err() {
                            return;
                        }
                    }
                    changed = store_changes.changed() => {
                        if changed.is_err() {
                            return;
                        }
                    }
                    () = operation_ended => {}
                    () = lease_ran_out => {}
                }
            }
        });
        *waiter = Some(QueueWaiter { task, retired });
    }

    /// A foreground call ended and gave its slot back: start what waits.
    pub(crate) async fn foreground_slot_released(&self) {
        if !self.queue_waiter_armed() {
            return;
        }
        if let Err(error) = self.start_waiting_jobs().await {
            warn!(%error, "a pass over the session's waiting shell jobs failed");
        }
    }

    async fn start_recovered_monitor(
        &self,
        durable: DurableShellJobRuntime,
        stored: meerkat_jobs::StoredJob,
        runner_spec: ShellRunnerSpecification,
        monitor: MonitorRunnerSpecification,
    ) -> Result<(), ShellError> {
        let public_job_id = JobId::from_string(stored.job_id.as_str());
        if self
            .active_attempts
            .lock()
            .await
            .contains_key(&public_job_id)
        {
            return Ok(());
        }
        // A recorded monitor whose launch resolved named secret slots is run
        // again only by a manager that holds every one of them. Any other
        // manager would start the command from the host's whole environment,
        // which its first launch never had: it starts nothing. While the
        // session stands, who then ends the monitor is the session alone: the
        // manager the session's own shell tool holds
        // ([`Self::judges_session_queue`]), whose present grant lacks a
        // recorded name, ends it with the code that says why. A host's own
        // route (built from the shell configuration alone, it holds no slot
        // and cannot know the session's grant) leaves the record as it is,
        // for the session's own tools. A session that is over has no tools
        // left: its monitors are ended with its other jobs, as at its archive
        // ([`end_session_shell_jobs`]), which reads no slot and runs nothing.
        if runner_spec.secret_slots.iter().any(|recorded| {
            !self
                .secret_slots
                .declared
                .iter()
                .any(|held| held.as_str() == recorded.as_str())
        }) {
            if self.judges_session_queue() {
                end_monitor_secret_slot_refused(&durable.service(), &stored.job_id, unix_time_ms())
                    .await?;
            }
            return Ok(());
        }
        let resolved_dir = self
            .config
            .validate_working_dir_async(Path::new(&runner_spec.working_dir))
            .await?;
        let shell_path = self.resolved_shell_path().await?;
        // The values are read now, before anything is claimed. A slot the
        // session holds whose name no longer resolves (no value is stored,
        // or nothing serves its custody) launches nothing: the session's own
        // manager ends the monitor with the same code, and any other manager
        // leaves the record as it is. A store that did not answer decides
        // nothing: the record is left and the next recovery reads again.
        // Either way this one record's refusal fails no other job.
        let mut launch_environment = match super::custody_spawn::environment(
            &self.config,
            &self.secret_slots,
            &resolved_dir,
            &self.confinement,
        )
        .await
        {
            Ok(environment) => environment,
            Err(refusal) => {
                let unresolved = matches!(
                    refusal,
                    meerkat_core::auth::ShellSecretSlotRefusal::NotStored { .. }
                        | meerkat_core::auth::ShellSecretSlotRefusal::NoCustody
                );
                if unresolved && self.judges_session_queue() {
                    end_monitor_secret_slot_refused(
                        &durable.service(),
                        &stored.job_id,
                        unix_time_ms(),
                    )
                    .await?;
                }
                return Ok(());
            }
        };
        let service = durable.service();
        let claimed_at_ms = unix_time_ms();
        let claim = service
            .claim_attempt(
                &stored.job_id,
                AttemptClaim::new(
                    WorkerId::new(format!("monitor-worker:{}", std::process::id()))
                        .map_err(shell_job_error)?,
                    claimed_at_ms,
                    attempt_lease_expiry_ms(claimed_at_ms, runner_spec.timeout_secs),
                    RunnerHandleRef::new(format!("inproc-monitor:{}", stored.job_id))
                        .map_err(shell_job_error)?,
                ),
            )
            .await
            .map_err(shell_job_error)?;
        let write = AttemptWriteAuthority::from(&claim);
        let operation_id = {
            let _admission = self.admission_lock.lock().await;
            self.register_operation(&public_job_id)?
        };
        let redactions = launch_redactions(&self.config, &launch_environment);
        launch_environment.variables.insert(
            "MEERKAT_MONITOR_SUBMISSION_KEY".into(),
            stored.spec.submission_key.as_str().into(),
        );
        if let Some(checkpoint) = &claim.resume_checkpoint {
            launch_environment.variables.insert(
                "MEERKAT_MONITOR_CHECKPOINT".into(),
                checkpoint.as_str().into(),
            );
        }
        let spawned = super::custody_spawn::spawn_in_custody(
            &self.custody_binding(),
            super::custody_spawn::SpawnIdentity {
                spawner: super::ToolProcessSpawner::Monitor {
                    job_id: public_job_id.to_string(),
                },
                tool_call_id: None,
                run_id: None,
                tool_round: None,
            },
            &self.confinement,
            super::custody_spawn::ShellLaunch {
                program: shell_path.as_os_str(),
                args: &super::custody_spawn::shell_arguments(
                    &shell_path,
                    &runner_spec.command,
                    runner_spec.stdin.is_some(),
                ),
                directory: &resolved_dir,
                environment: &launch_environment.variables,
                clear_host_environment: launch_environment.clear_host_environment,
                stdin: runner_spec.stdin.as_deref().map(str::as_bytes),
            },
            None,
            OwnedProcessGroup::new,
        )
        .await;
        let super::custody_spawn::SpawnedInCustody {
            child,
            process_group,
            hold: custody,
            stdin_feed,
        } = match spawned {
            Ok(spawned) => spawned,
            Err(error) => {
                terminal_fail(
                    &service,
                    &stored.job_id,
                    write,
                    confinement_spawn_failure_code(&error)
                        .unwrap_or("monitor_recovery_spawn_failed"),
                )
                .await;
                return Err(ShellError::Io(error));
            }
        };
        let started_at_unix = unix_time_secs();
        self.projections.lock().await.insert(
            public_job_id.clone(),
            JobProjection {
                view: BackgroundJob {
                    id: public_job_id.clone(),
                    command: runner_spec.command,
                    working_dir: Some(resolved_dir.display().to_string()),
                    placement: Some(runner_spec.placement),
                    timeout_secs: runner_spec.timeout_secs,
                    started_at_unix,
                    status: JobStatus::Running { started_at_unix },
                },
            },
        );
        let cancel = Arc::new(Notify::new());
        let resume_progress_cursor = stored
            .progress
            .as_ref()
            .map_or(0, |progress| progress.cursor);
        let task = spawn_monitor_attempt_task(
            AttemptTask {
                job_id: stored.job_id,
                public_job_id: public_job_id.clone(),
                write,
                timeout_secs: runner_spec.timeout_secs,
                child,
                process_group,
                cancel: cancel.clone(),
                durable,
                projections: self.projections.clone(),
                active_attempts: self.active_attempts.clone(),
                ops_registry: self.ops_registry.clone(),
                operation_id,
                redactions,
                resume_progress_cursor,
                output_caps: OutputCaps::from_max_output_chars(self.config.max_output_chars),
                custody,
                stdin_feed,
            },
            monitor,
        );
        self.active_attempts.lock().await.insert(
            public_job_id,
            ActiveAttempt {
                cancel,
                _task: task,
            },
        );
        self.owe_boundary_recovery();
        Ok(())
    }

    /// The job with this id, when it is this manager's session's own: one it
    /// holds in memory, or a shell job its session submitted under its realm
    /// tag. Any other id, a job of another session, realm tag or kind
    /// included, is `None`.
    pub async fn get_status(&self, job_id: &JobId) -> Result<Option<BackgroundJob>, ShellError> {
        self.ensure_recovered().await?;
        if let Some(projection) = self.projections.lock().await.get(job_id).cloned() {
            return Ok(Some(projection.view));
        }
        let durable = match &self.durable {
            Some(durable) => durable,
            None => return Ok(None),
        };
        let domain_id = meerkat_jobs::JobId::new(job_id.to_string()).map_err(shell_job_error)?;
        let Some(stored) = own_stored_job(durable, &domain_id).await? else {
            return Ok(None);
        };
        Ok(Some(hydrate_job(durable, stored).await?))
    }

    /// Why and where this session's job `job_id` waits, when a limit on
    /// running processes holds it back; `None` for a job that does not wait
    /// and for any id that is not this session's own shell job. Read beside
    /// [`Self::get_status`]: the job's status then reads queued.
    pub async fn job_queue(&self, job_id: &JobId) -> Result<Option<JobQueueFacts>, ShellError> {
        Ok(self
            .waiting_job_queues()
            .await?
            .into_iter()
            .find_map(|(waiting, facts)| (waiting == *job_id).then_some(facts)))
    }

    /// This session's waiting jobs with why and where each waits, in the
    /// order they were submitted. Read beside [`Self::list_jobs`].
    pub async fn waiting_job_queues(&self) -> Result<Vec<(JobId, JobQueueFacts)>, ShellError> {
        self.ensure_recovered().await?;
        let Some(durable) = &self.durable else {
            return Ok(Vec::new());
        };
        let waiting = self.own_waiting_jobs(durable).await?;
        Ok(waiting
            .iter()
            .filter_map(|stored| {
                self.queue_facts_among(&waiting, stored)
                    .map(|facts| (JobId::from_string(stored.job_id.as_str()), facts))
            })
            .collect())
    }

    pub async fn list_jobs(&self) -> Result<Vec<JobSummary>, ShellError> {
        self.ensure_recovered().await?;
        let local = self.projections.lock().await.clone();
        let mut summaries = local
            .values()
            .map(|projection| JobSummary {
                id: projection.view.id.clone(),
                command: projection.view.command.clone(),
                status: JobSummaryStatus::from(&projection.view.status),
                started_at_unix: projection.view.started_at_unix,
            })
            .collect::<Vec<_>>();
        let Some(durable) = &self.durable else {
            return Ok(summaries);
        };
        let stored = durable
            .job_store
            .list_for_origin(
                &durable.realm_id,
                &durable.origin_session_id,
                MAX_VISIBLE_ORIGIN_JOBS,
            )
            .await
            .map_err(shell_job_error)?;
        for job in stored {
            let hydrated = hydrate_job(durable, job).await?;
            if local.contains_key(&hydrated.id) {
                continue;
            }
            summaries.push(JobSummary {
                id: hydrated.id,
                command: hydrated.command,
                status: JobSummaryStatus::from(&hydrated.status),
                started_at_unix: hydrated.started_at_unix,
            });
        }
        Ok(summaries)
    }

    pub async fn cancel_job(&self, job_id: &JobId) -> Result<CancelJobDisposition, ShellError> {
        self.cancel_job_entering(job_id, None).await
    }

    /// The single native entry step runs after the job lookup and terminal
    /// validation, immediately before the first cancellation effect: the
    /// durable `request_cancel` (or, without durable storage, the synthetic
    /// projection change). A refusal requests nothing and signals nothing.
    ///
    /// The lookup finds only this manager's session's own shell jobs: a job
    /// of another session, realm tag or kind is [`ShellError::JobNotFound`],
    /// as an id that was never submitted, and nothing is requested for it.
    pub(crate) async fn cancel_job_entering(
        &self,
        job_id: &JobId,
        entry: super::custody_spawn::EntryHook<'_>,
    ) -> Result<CancelJobDisposition, ShellError> {
        self.ensure_recovered().await?;
        if self.durable.is_none()
            && let Some(projection) = self.projections.lock().await.get_mut(job_id)
        {
            let operation_id = self
                .canonical_operation_for_job(job_id)
                .ok_or_else(|| ShellError::JobNotFound(job_id.to_string()))?;
            super::custody_spawn::enter_physical(entry)?;
            projection.view.status = JobStatus::Cancelled { duration_secs: 0.0 };
            self.ops_registry
                .cancel_operation(&operation_id, Some("cancelled synthetic operation".into()))
                .map_err(shell_ops_error)?;
            return Ok(CancelJobDisposition::Cancelled);
        }
        let durable = self.durable()?;
        let domain_id = meerkat_jobs::JobId::new(job_id.to_string()).map_err(shell_job_error)?;
        let own = own_stored_job(durable, &domain_id)
            .await?
            .ok_or_else(|| ShellError::JobNotFound(job_id.to_string()))?;
        if own.terminal_result.is_some() {
            return Err(ShellError::JobNotRunning);
        }
        super::custody_spawn::enter_physical(entry)?;
        let requested = durable
            .service()
            .request_cancel(&domain_id)
            .await
            .map_err(shell_job_error)?;
        if requested.terminal_result == Some(JobTerminalResult::Cancelled) {
            // It waits no more, if it did. The hold is given up under the
            // admission lock: a pass lists the waiting jobs under that lock,
            // so one that listed this job before its cancel was written still
            // finds it held, and one that comes later does not list it. A
            // pass can therefore never take a job that was just cancelled
            // for one an earlier host process left waiting.
            {
                let _admission = self.admission_lock.lock().await;
                durable.waiting_holds.release(&domain_id);
            }
            durable
                .delivery_projector
                .project_job(job_id.as_ref())
                .await
                .map_err(|error| shell_io(format!("job delivery failed: {error}")))?;
            // The job is over and runs nothing: its operation is registered
            // without a capacity check, so a job that waited because the
            // session was full can be cancelled.
            //
            // Another party may have applied this end already. The write of
            // this cancel is what wakes the queue's pass, which closes a
            // waiting job it finds ended in the store (`waiting_jobs_pass`),
            // and a recovery pass of the session finds the ended job too.
            // Whoever applies it, the rule is the same (an end no attempt
            // observed wakes nobody). So the registration, the read of the
            // operation and the apply are made under the admission lock,
            // with nothing awaited between them, and an operation that is
            // over is left as it is: only the delivery is acknowledged, as
            // the recovery pass does for an operation it finds ended.
            {
                let _admission = self.admission_lock.lock().await;
                let operation_id = self.register_operation_within(job_id, None)?;
                apply_end_unless_over(
                    &*self.ops_registry,
                    &operation_id,
                    &JobStatus::Cancelled { duration_secs: 0.0 },
                    StarterJobEndApplier::CancelEntry,
                )
                .map_err(shell_ops_error)?;
            }
            durable
                .delivery_projector
                .acknowledge_applied(job_id.as_ref())
                .await
                .map_err(|error| {
                    shell_io(format!(
                        "runtime delivery acknowledgement failed for {job_id}: {error}"
                    ))
                })?;
            return Ok(CancelJobDisposition::Cancelled);
        }
        if requested.terminal_result.is_some() {
            return Err(ShellError::JobNotRunning);
        }
        if let Some(attempt) = self.active_attempts.lock().await.get(job_id) {
            attempt.cancel.notify_one();
        }
        // The active attempt may be owned by another manager instance. Its
        // heartbeat observes the durable cancel_requested fact and performs
        // containment; local Notify is only a latency optimization.
        Ok(CancelJobDisposition::CancellationRequested)
    }

    pub async fn remove_job(&self, job_id: &JobId) -> bool {
        let projection = self.projections.lock().await.remove(job_id).is_some();
        self.canonical_job_ops
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(job_id);
        projection
    }

    pub fn canonical_operation_for_job(&self, job_id: &JobId) -> Option<OperationId> {
        self.canonical_job_ops
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(job_id)
            .cloned()
    }

    /// Durable inbox delivery is the only agent-visible completion path.
    pub async fn drain_completed(&self) -> Vec<meerkat_core::agent::DetachedOpCompletion> {
        Vec::new()
    }

    pub async fn job_count(&self) -> usize {
        self.list_jobs().await.map_or(0, |jobs| jobs.len())
    }

    pub async fn completed_job_count(&self) -> usize {
        self.list_jobs().await.map_or(0, |jobs| {
            jobs.into_iter()
                .filter(|job| {
                    matches!(
                        job.status,
                        JobSummaryStatus::Completed
                            | JobSummaryStatus::Failed
                            | JobSummaryStatus::Cancelled
                            | JobSummaryStatus::WorkerLost
                            | JobSummaryStatus::NeedsAttention
                    )
                })
                .count()
        })
    }

    pub async fn running_job_count(&self) -> Result<usize, ShellError> {
        Ok(self
            .list_jobs()
            .await?
            .into_iter()
            .filter(|job| job.status == JobSummaryStatus::Running)
            .count())
    }

    /// A place under the session's limit on running processes, taken in the
    /// session's machine. `Ok(Err(held))` when the limit has no room.
    fn try_capacity_slot(&self) -> Result<Result<SyncSlotGuard, Held>, ShellError> {
        let operation_id = OperationId::new();
        // The registry counts the operations of waiting jobs, which hold
        // no place: the limit is judged with them added, and what is
        // reported is the configured limit and what runs.
        let waiting = self.waiting_operation_count()?;
        match self.ops_registry.register_operation_with_admission_limit(
            OperationSpec {
                id: operation_id.clone(),
                kind: OperationKind::BackgroundToolCapacitySlot,
                owner_session_id: self.owner_bridge_session_id.clone(),
                display_name: "shell:sync-slot".to_string(),
                source_label: "shell_sync_slot".to_string(),
                operation_source: None,
                child_session_id: None,
                expect_peer_channel: false,
            },
            match self.config.max_concurrent_processes {
                0 => None,
                limit => Some(limit.saturating_add(waiting)),
            },
        ) {
            Ok(()) => {}
            Err(OpsLifecycleError::MaxConcurrentExceeded { limit, active }) => {
                return Ok(Err(Held {
                    scope: JobCapacityWait::Session,
                    limit: u64::try_from(limit.saturating_sub(waiting)).unwrap_or(u64::MAX),
                    running: u64::try_from(active.saturating_sub(waiting)).unwrap_or(u64::MAX),
                    recheck_at_ms: None,
                }));
            }
            Err(error) => return Err(shell_ops_error(error)),
        }
        self.ops_registry
            .provisioning_succeeded(&operation_id)
            .map_err(shell_ops_error)?;
        Ok(Ok(SyncSlotGuard {
            ops_registry: self.ops_registry.clone(),
            operation_id,
        }))
    }

    /// The typed refusal of a call that `held` holds back and that cannot
    /// wait, with the session's `queued` waiting jobs.
    fn capacity_refusal(&self, held: Held, queued: usize) -> ShellError {
        let queued = u64::try_from(queued).unwrap_or(u64::MAX);
        let queue_bound = u64::try_from(self.queue_bound()).unwrap_or(u64::MAX);
        ShellCapacityRefusal {
            cause: if queue_bound > 0 && queued >= queue_bound {
                ShellCapacityRefusalCause::QueueFull
            } else {
                ShellCapacityRefusalCause::NoRoom
            },
            scope: queue_scope(held.scope).unwrap_or(JobQueueScope::Session),
            limit: held.limit,
            running: held.running,
            queued,
            queue_bound,
        }
        .into_error()
    }

    /// The typed refusal of a background command on a host whose job store
    /// judges no capacity while a mob's or the realm's limit is configured:
    /// that store can hold no job to such a limit.
    fn store_judges_no_limit_refusal(&self) -> ShellError {
        let scope = if self.job_limits().max_concurrent_processes_per_mob > 0 {
            JobCapacityWait::Mob
        } else {
            JobCapacityWait::Realm
        };
        ShellCapacityRefusal {
            cause: ShellCapacityRefusalCause::StoreJudgesNoLimit,
            scope: queue_scope(scope).unwrap_or(JobQueueScope::Realm),
            limit: self.limit_of(scope),
            running: 0,
            queued: 0,
            queue_bound: 0,
        }
        .into_error()
    }

    /// The slot of a foreground call. A foreground call holds its turn, so it
    /// never waits: over the session's limit it is refused, typed
    /// ([`ShellCapacityRefusal`]).
    pub async fn acquire_sync_slot(&self) -> Result<SyncSlotGuard, ShellError> {
        // Judged under the queue's lock: the number of waiting operations
        // the limit is judged with does not move under it.
        let _admission = self.admission_lock.lock().await;
        match self.try_capacity_slot()? {
            Ok(slot) => Ok(slot),
            Err(held) => Err(self.capacity_refusal(held, 0)),
        }
    }

    /// Test/support projection that does not launch a subprocess.
    pub async fn register_synthetic_running_job(
        &self,
        command: &str,
        working_dir: Option<&Path>,
        timeout_secs: u64,
    ) -> Result<JobId, ShellError> {
        if !self.owner_session_bound || !self.ops_registry_bound {
            return Err(shell_io(
                "synthetic shell job requires canonical session binding",
            ));
        }
        let job_id = JobId::new();
        {
            let _admission = self.admission_lock.lock().await;
            self.register_operation(&job_id)?;
        }
        self.projections.lock().await.insert(
            job_id.clone(),
            JobProjection {
                view: BackgroundJob {
                    id: job_id.clone(),
                    command: command.to_string(),
                    working_dir: working_dir.map(|path| path.display().to_string()),
                    placement: None,
                    timeout_secs,
                    started_at_unix: unix_time_secs(),
                    status: JobStatus::Running {
                        started_at_unix: unix_time_secs(),
                    },
                },
            },
        );
        Ok(job_id)
    }

    pub async fn ops_lifecycle_snapshot(
        &self,
        job_id: &JobId,
    ) -> Result<Option<OperationLifecycleSnapshot>, ShellError> {
        let operation_id = self
            .canonical_operation_for_job(job_id)
            .ok_or_else(|| ShellError::JobNotFound(job_id.to_string()))?;
        self.ops_registry
            .snapshot(&operation_id)
            .map_err(shell_ops_error)
    }
}

struct AttemptTask {
    job_id: meerkat_jobs::JobId,
    public_job_id: JobId,
    write: AttemptWriteAuthority,
    timeout_secs: u64,
    child: meerkat_sandbox::ProcessChild,
    process_group: OwnedProcessGroup,
    cancel: Arc<Notify>,
    durable: DurableShellJobRuntime,
    projections: Arc<Mutex<HashMap<JobId, JobProjection>>>,
    active_attempts: Arc<Mutex<HashMap<JobId, ActiveAttempt>>>,
    ops_registry: Arc<dyn OpsLifecycleRegistry>,
    operation_id: OperationId,
    /// Attempt-local resolved values that must never enter durable job state.
    redactions: Vec<String>,
    resume_progress_cursor: u64,
    /// Caps on the stdout and stderr an ordinary shell attempt retains.
    output_caps: OutputCaps,
    /// Durable custody of the attempt's process group; settled once
    /// group exit is observed.
    custody: super::custody_spawn::CustodyHold,
    /// The write of the call's standard-input text, kept while the attempt
    /// waits for its process.
    stdin_feed: super::custody_spawn::StdinFeed,
}

enum MonitorStreamItem {
    Line(String),
    LineTooLong { actual: usize },
    ReadFailed(String),
}

fn spawn_monitor_attempt_task(
    task: AttemptTask,
    monitor: MonitorRunnerSpecification,
) -> JoinHandle<()> {
    tokio::spawn(async move {
        let AttemptTask {
            job_id,
            public_job_id,
            write,
            timeout_secs,
            mut child,
            mut process_group,
            cancel,
            durable,
            projections,
            active_attempts,
            ops_registry,
            operation_id,
            redactions,
            resume_progress_cursor,
            output_caps: _,
            custody,
            stdin_feed,
        } = task;
        let started = Instant::now();
        let (stdout_tx, mut stdout_rx) = tokio::sync::mpsc::channel(64);
        let stdout_task = child.take_stdout().map(|stdout| {
            tokio::spawn(read_monitor_lines(
                stdout,
                monitor.limits.max_line_bytes,
                stdout_tx,
            ))
        });
        let stderr_task = child.take_stderr().map(|stderr| {
            tokio::spawn(read_stream_with_limit(
                stderr,
                monitor.limits.max_retained_diagnostic_bytes,
            ))
        });
        let mut decoder = match MonitorProtocolDecoder::new(monitor.protocol, monitor.limits) {
            Ok(decoder) => decoder,
            Err(error) => {
                warn!(job_id = %public_job_id, %error, "persisted monitor protocol is invalid");
                active_attempts.lock().await.remove(&public_job_id);
                return;
            }
        };
        enum MonitorWaitOutcome {
            Exited(Option<i32>),
            ExplicitComplete,
            WaitFailed(String),
            ProtocolFailed(String),
            TimedOut,
            Cancelled,
        }
        let service = durable.service();
        let mut last_progress_cursor = resume_progress_cursor;
        let mut last_heartbeat_at_ms = unix_time_ms();
        let mut stdout_open = true;
        let wait_outcome = {
            let child_wait = child.wait();
            tokio::pin!(child_wait);
            let timeout = tokio::time::sleep(Duration::from_secs(timeout_secs));
            tokio::pin!(timeout);
            let mut heartbeat = tokio::time::interval(lease_heartbeat_interval());
            heartbeat.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            heartbeat.tick().await;
            let mut child_exit = None;
            let mut child_wait_open = true;
            loop {
                if !stdout_open && let Some(outcome) = child_exit.take() {
                    break outcome;
                }
                tokio::select! {
                    () = cancel.notified() => break MonitorWaitOutcome::Cancelled,
                    result = &mut child_wait, if child_wait_open => {
                        child_wait_open = false;
                        child_exit = Some(match result {
                            Ok(status) => MonitorWaitOutcome::Exited(status.code()),
                            Err(error) => MonitorWaitOutcome::WaitFailed(error.to_string()),
                        });
                    }
                    () = &mut timeout => break MonitorWaitOutcome::TimedOut,
                    item = stdout_rx.recv(), if stdout_open => {
                        let Some(item) = item else {
                            stdout_open = false;
                            continue;
                        };
                        match item {
                            MonitorStreamItem::Line(line) => {
                                // The stream was split at its line ends, so
                                // a value that holds one is replaced line by
                                // line, where the split left it. A frame's
                                // text is stored as it reads after decoding:
                                // it is replaced again there, and so is what
                                // a refused frame's error says of it.
                                let line = redact_line(&line, &redactions);
                                let decoded = decoder
                                    .decode_stdout_line_at(&line, unix_time_ms())
                                    .map(|outcome| redact_decoded(outcome, &redactions))
                                    .map_err(|error| redact_frame_error(&error, &redactions));
                                match decoded {
                                    Ok(MonitorLineOutcome::Action(MonitorAction::Notify {
                                        key,
                                        title,
                                        message,
                                    })) => {
                                        let notification_id = monitor_notification_id(&job_id, &key);
                                        match JobNotification::new(
                                            notification_id,
                                            key,
                                            title,
                                            message,
                                        )
                                        .map_err(shell_job_error)
                                        {
                                            Ok(notification) => {
                                                // A notification commit may
                                                // wait behind a contended
                                                // persistent store. Keep that
                                                // write independently owned so
                                                // cancel/timeout remains a
                                                // control-plane edge, not a
                                                // best-effort poll between
                                                // application awaits.
                                                let notification_service = service.clone();
                                                let notification_job_id = job_id.clone();
                                                let notification_write = write.clone();
                                                let notification_public_job_id =
                                                    public_job_id.clone();
                                                let notification_commit = tokio::spawn(async move {
                                                    let result = notification_service
                                                        .emit_notification(
                                                            &notification_job_id,
                                                            notification_write,
                                                            unix_time_ms(),
                                                            notification,
                                                        )
                                                        .await;
                                                    if let Err(error) = &result {
                                                        warn!(
                                                            job_id = %notification_public_job_id,
                                                            %error,
                                                            "monitor notification commit failed"
                                                        );
                                                    }
                                                    result
                                                });
                                                let notification_result = tokio::select! {
                                                    biased;
                                                    () = cancel.notified() => {
                                                        break MonitorWaitOutcome::Cancelled;
                                                    }
                                                    () = &mut timeout => {
                                                        break MonitorWaitOutcome::TimedOut;
                                                    }
                                                    result = notification_commit => result,
                                                };
                                                match notification_result {
                                                    Ok(Ok(_)) => {
                                                        // Runtime-inbox
                                                        // projection is owned
                                                        // by the durable
                                                        // delivery driver. It
                                                        // must never delay
                                                        // monitor liveness.
                                                    }
                                                    Err(error) => {
                                                        break MonitorWaitOutcome::WaitFailed(
                                                            format!(
                                                                "monitor notification task failed: {error}"
                                                            ),
                                                        );
                                                    }
                                                    Ok(Err(error)) => {
                                                        break MonitorWaitOutcome::WaitFailed(
                                                            format!(
                                                                "monitor notification commit failed: {error}"
                                                            ),
                                                        );
                                                    }
                                                }
                                            }
                                            Err(error) => {
                                                report_monitor_health(
                                                    &service,
                                                    &job_id,
                                                    &write,
                                                    &mut last_progress_cursor,
                                                    JobHealthCondition::MonitorMalformedOutput,
                                                    format!("monitor_malformed_notification:{error}"),
                                                )
                                                .await;
                                            }
                                        }
                                    }
                                    Ok(MonitorLineOutcome::Action(MonitorAction::Checkpoint {
                                        value,
                                    })) => {
                                        let checkpoint = match meerkat_jobs::CheckpointRef::new(value) {
                                            Ok(checkpoint) => checkpoint,
                                            Err(error) => {
                                                report_monitor_health(
                                                    &service,
                                                    &job_id,
                                                    &write,
                                                    &mut last_progress_cursor,
                                                    JobHealthCondition::MonitorMalformedOutput,
                                                    format!("monitor_malformed_checkpoint:{error}"),
                                                )
                                                .await;
                                                continue;
                                            }
                                        };
                                        if let Err(error) = service
                                            .record_checkpoint(
                                                &job_id,
                                                write.clone(),
                                                checkpoint,
                                                unix_time_ms(),
                                            )
                                            .await
                                        {
                                            break MonitorWaitOutcome::WaitFailed(format!(
                                                "monitor checkpoint commit failed: {error}"
                                            ));
                                        }
                                    }
                                    Ok(MonitorLineOutcome::Action(MonitorAction::Progress {
                                        cursor,
                                        message,
                                    })) => {
                                        if cursor <= last_progress_cursor {
                                            report_monitor_health(
                                                &service,
                                                &job_id,
                                                &write,
                                                &mut last_progress_cursor,
                                                JobHealthCondition::MonitorMalformedOutput,
                                                format!(
                                                    "monitor_nonmonotonic_progress:received={cursor}"
                                                ),
                                            )
                                            .await;
                                            continue;
                                        }
                                        let progress = match JobProgress::new(cursor, message) {
                                            Ok(progress) => progress,
                                            Err(error) => {
                                                report_monitor_health(
                                                    &service,
                                                    &job_id,
                                                    &write,
                                                    &mut last_progress_cursor,
                                                    JobHealthCondition::MonitorMalformedOutput,
                                                    format!("monitor_malformed_progress:{error}"),
                                                )
                                                .await;
                                                continue;
                                            }
                                        };
                                        match service
                                            .report_progress(
                                                &job_id,
                                                write.clone(),
                                                progress,
                                                unix_time_ms(),
                                            )
                                            .await
                                        {
                                            Ok(_) => last_progress_cursor = cursor,
                                            Err(error) => {
                                                break MonitorWaitOutcome::WaitFailed(format!(
                                                    "monitor progress commit failed: {error}"
                                                ));
                                            }
                                        }
                                    }
                                    Ok(MonitorLineOutcome::Action(MonitorAction::Complete)) => {
                                        break MonitorWaitOutcome::ExplicitComplete;
                                    }
                                    Ok(MonitorLineOutcome::Diagnostic) => {}
                                    Ok(MonitorLineOutcome::Suppressed {
                                        reason,
                                        total_suppressed,
                                    }) => {
                                        report_monitor_health(
                                            &service,
                                            &job_id,
                                            &write,
                                            &mut last_progress_cursor,
                                            JobHealthCondition::MonitorNotificationRateLimited {
                                                total_suppressed,
                                            },
                                            format!(
                                                "monitor_notification_suppressed:{reason:?}:total={total_suppressed}"
                                            ),
                                        )
                                        .await;
                                    }
                                    Err(error) => {
                                        report_monitor_health(
                                            &service,
                                            &job_id,
                                            &write,
                                            &mut last_progress_cursor,
                                            JobHealthCondition::MonitorMalformedOutput,
                                            format!("monitor_protocol_error:{error}"),
                                        )
                                        .await;
                                    }
                                }
                            }
                            MonitorStreamItem::LineTooLong { actual } => {
                                report_monitor_health(
                                    &service,
                                    &job_id,
                                    &write,
                                    &mut last_progress_cursor,
                                    JobHealthCondition::MonitorOutputTruncated {
                                        dropped_bytes: u64::try_from(
                                            actual.saturating_sub(
                                                monitor.limits.max_line_bytes
                                            ),
                                        )
                                        .unwrap_or(u64::MAX),
                                    },
                                    format!(
                                        "monitor_line_too_long:actual={actual}:limit={}",
                                        monitor.limits.max_line_bytes
                                    ),
                                )
                                .await;
                            }
                            MonitorStreamItem::ReadFailed(error) => {
                                break MonitorWaitOutcome::ProtocolFailed(format!(
                                    "monitor_stdout_read_failed:{error}"
                                ));
                            }
                        }
                    }
                    _ = heartbeat.tick() => {
                        let heartbeat_at_ms = unix_time_ms();
                        let lease_expires_at_ms =
                            attempt_lease_expiry_ms(heartbeat_at_ms, timeout_secs);
                        let renewal = spawn_attempt_lease_renewal(
                            service.clone(),
                            job_id.clone(),
                            write.clone(),
                            heartbeat_at_ms,
                            lease_expires_at_ms,
                        );
                        let renewal_result = tokio::select! {
                            biased;
                            () = cancel.notified() => {
                                break MonitorWaitOutcome::Cancelled;
                            }
                            () = &mut timeout => {
                                break MonitorWaitOutcome::TimedOut;
                            }
                            result = renewal => result,
                        };
                        match renewal_result {
                            Ok(Ok(snapshot)) if snapshot.cancel_requested => {
                                break MonitorWaitOutcome::Cancelled;
                            }
                            Ok(Ok(_)) => {
                                last_heartbeat_at_ms = heartbeat_at_ms;
                            }
                            Ok(Err(error)) => {
                                break MonitorWaitOutcome::WaitFailed(format!(
                                    "monitor lease renewal failed: {error}"
                                ));
                            }
                            Err(error) => {
                                break MonitorWaitOutcome::WaitFailed(format!(
                                    "monitor lease renewal task failed: {error}"
                                ));
                            }
                        }
                    }
                }
            }
        };
        // Once the monitor has explicitly completed, timed out, or been
        // cancelled, no later stdout frame is admissible. Drop the receiver
        // before containment so a producer cannot remain pipe-blocked behind
        // post-completion output while the process group is asked to exit.
        drop(stdout_rx);
        drop(stdin_feed);
        // Containment is the first await after the control loop. No store or
        // delivery work may delay revoking the process group's ability to
        // execute.
        let mut containment_failures = 0usize;
        loop {
            match process_group.terminate(&mut child).await {
                Ok(()) => {
                    // The execution fence permits operation settlement. The
                    // existing exit watcher owns durable record release.
                    custody.retain();
                    break;
                }
                Err(error) => {
                    containment_failures = containment_failures.saturating_add(1);
                    warn!(
                        job_id = %public_job_id,
                        %error,
                        containment_failures,
                        "monitor containment unproven; retaining ownership and retrying"
                    );
                    let heartbeat_at_ms = unix_time_ms();
                    match spawn_attempt_lease_renewal(
                        service.clone(),
                        job_id.clone(),
                        write.clone(),
                        heartbeat_at_ms,
                        attempt_lease_expiry_ms(heartbeat_at_ms, timeout_secs),
                    )
                    .await
                    {
                        Ok(Ok(_)) => last_heartbeat_at_ms = heartbeat_at_ms,
                        Ok(Err(renew_error)) => {
                            warn!(
                                job_id = %public_job_id,
                                %renew_error,
                                "monitor containment retry lease renewal was rejected"
                            );
                        }
                        Err(renew_error) => {
                            warn!(
                                job_id = %public_job_id,
                                %renew_error,
                                "monitor containment retry lease task failed"
                            );
                        }
                    }
                    tokio::time::sleep(process_containment_retry_backoff(containment_failures))
                        .await;
                }
            }
        }
        // A script that exited can have left a process that still held the
        // error stream: containment then signalled a group with a member
        // left, and that member did not end its writing itself.
        let containment_ended_a_member = process_group.signalled_live_group();
        let mut cancellation_was_requested = matches!(&wait_outcome, MonitorWaitOutcome::Cancelled);
        // Containment is the cancellation acknowledgement boundary. Commit it
        // before bounded reader drains, diagnostic processing, or any other
        // store write can consume the lease's settlement margin.
        let mut cancellation_terminal = if cancellation_was_requested {
            Some(
                settle_attempt_after_containment(
                    &service,
                    &job_id,
                    write.clone(),
                    unix_time_ms(),
                    AttemptSettlement::Cancel,
                )
                .await,
            )
        } else {
            None
        };
        if let Some(task) = stdout_task {
            join_reader_bounded(task, "durable monitor stdout").await;
        }
        let stderr = match stderr_task {
            Some(task) => join_output_bounded(task, "durable monitor stderr").await,
            None => Vec::new(),
        };
        // Cancellation was acknowledged immediately after containment. A
        // redundant renewal here would add a second SQLite CAS between the
        // durable cancel request and terminality; if that best-effort write
        // timed out, returning would strand the job in Running with
        // cancel_requested=true.
        if !cancellation_was_requested {
            let heartbeat_at_ms = unix_time_ms().max(last_heartbeat_at_ms.saturating_add(1));
            if let Err(error) = renew_monitor_settlement_lease_bounded(
                service.clone(),
                job_id.clone(),
                write.clone(),
                heartbeat_at_ms,
                attempt_lease_expiry_ms(heartbeat_at_ms, timeout_secs),
            )
            .await
            {
                match acknowledge_committed_monitor_cancel(
                    &service,
                    &job_id,
                    write.clone(),
                    unix_time_ms(),
                )
                .await
                {
                    Ok(Some(cancelled)) => {
                        cancellation_was_requested = true;
                        cancellation_terminal = Some(Ok(cancelled));
                    }
                    Ok(None) => {
                        warn!(
                            job_id = %public_job_id,
                            %error,
                            "monitor settlement lease renewal failed; converging terminal state against any late renewal"
                        );
                    }
                    Err(cancel_error) => {
                        warn!(
                            job_id = %public_job_id,
                            %error,
                            %cancel_error,
                            "monitor settlement renewal failed and cancellation observation was unavailable; converging terminal state"
                        );
                    }
                }
            }
            if !cancellation_was_requested {
                match acknowledge_committed_monitor_cancel(
                    &service,
                    &job_id,
                    write.clone(),
                    unix_time_ms(),
                )
                .await
                {
                    Ok(Some(cancelled)) => {
                        cancellation_was_requested = true;
                        cancellation_terminal = Some(Ok(cancelled));
                    }
                    Ok(None) => {}
                    Err(error) => {
                        warn!(
                            job_id = %public_job_id,
                            %error,
                            "monitor cancellation observation failed before terminal settlement; settlement will reload authoritative state"
                        );
                    }
                }
            }
        }
        let diagnostics = decoder.retained_diagnostics();
        let protocol_health = decoder.health();
        if !cancellation_was_requested && protocol_health.diagnostic_bytes_dropped > 0 {
            report_monitor_health(
                &service,
                &job_id,
                &write,
                &mut last_progress_cursor,
                JobHealthCondition::MonitorOutputTruncated {
                    dropped_bytes: protocol_health.diagnostic_bytes_dropped,
                },
                format!(
                    "monitor_diagnostics_truncated:dropped_bytes={}",
                    protocol_health.diagnostic_bytes_dropped
                ),
            )
            .await;
        }
        let duration_secs = started.elapsed().as_secs_f64();
        let completed_at_ms = unix_time_ms();
        let wait_outcome = if cancellation_was_requested {
            MonitorWaitOutcome::Cancelled
        } else {
            wait_outcome
        };
        // Replaced on everything the reader kept, then cut to the limit.
        // The reader keeps the whole stream while it is shorter than the
        // limit and drops down to exactly the limit when it overflows
        // (`read_stream_with_limit`), so kept bytes shorter than the limit
        // are the stream from its start, and anything else may have lost it.
        // Only a process that exited by itself ended the stream itself: any
        // other outcome (the frame that completes the monitor among them)
        // had the launch stop it, and so did containment that ended a
        // process the script left.
        let stderr_limit = monitor.limits.max_retained_diagnostic_bytes;
        let stderr = redacted_tail(
            &stderr,
            stderr.len() >= stderr_limit,
            containment_ended_a_member || !matches!(wait_outcome, MonitorWaitOutcome::Exited(_)),
            stderr_limit,
            &redactions,
        );
        let (view_status, terminal) = match wait_outcome {
            MonitorWaitOutcome::Exited(Some(0)) | MonitorWaitOutcome::ExplicitComplete => {
                let result = ShellResultRecord {
                    exit_code: Some(0),
                    stdout: diagnostics.clone(),
                    stderr: stderr.clone(),
                    duration_secs,
                };
                match persist_result(&durable, &result).await {
                    Ok(result_ref) => (
                        JobStatus::Completed {
                            exit_code: Some(0),
                            stdout: diagnostics,
                            stderr,
                            duration_secs,
                        },
                        settle_attempt_after_containment(
                            &service,
                            &job_id,
                            write.clone(),
                            completed_at_ms,
                            AttemptSettlement::Complete {
                                result_ref: Some(result_ref),
                            },
                        )
                        .await,
                    ),
                    Err(error) => (
                        JobStatus::Failed {
                            error: error.to_string(),
                            duration_secs,
                        },
                        settle_attempt_after_containment(
                            &service,
                            &job_id,
                            write.clone(),
                            completed_at_ms,
                            AttemptSettlement::Fail {
                                code: "monitor_result_persistence_failed",
                                detail_ref: None,
                            },
                        )
                        .await,
                    ),
                }
            }
            MonitorWaitOutcome::Cancelled => {
                let terminal = cancellation_terminal.unwrap_or_else(|| {
                    Err(DetachedJobError::Store(
                        "monitor cancellation reached settlement without an acknowledgement".into(),
                    ))
                });
                (JobStatus::Cancelled { duration_secs }, terminal)
            }
            MonitorWaitOutcome::TimedOut => (
                JobStatus::Failed {
                    error: "monitor timed out".into(),
                    duration_secs,
                },
                settle_attempt_after_containment(
                    &service,
                    &job_id,
                    write.clone(),
                    completed_at_ms,
                    AttemptSettlement::Fail {
                        code: "monitor_timeout",
                        detail_ref: None,
                    },
                )
                .await,
            ),
            MonitorWaitOutcome::Exited(exit_code) => (
                JobStatus::Failed {
                    error: format!("monitor exited with {exit_code:?}"),
                    duration_secs,
                },
                settle_attempt_after_containment(
                    &service,
                    &job_id,
                    write.clone(),
                    completed_at_ms,
                    AttemptSettlement::Fail {
                        code: "monitor_exit_nonzero",
                        detail_ref: None,
                    },
                )
                .await,
            ),
            MonitorWaitOutcome::WaitFailed(error) | MonitorWaitOutcome::ProtocolFailed(error) => (
                JobStatus::Failed {
                    error,
                    duration_secs,
                },
                settle_attempt_after_containment(
                    &service,
                    &job_id,
                    write.clone(),
                    completed_at_ms,
                    AttemptSettlement::Fail {
                        code: "monitor_runner_failed",
                        detail_ref: None,
                    },
                )
                .await,
            ),
        };
        finalize_attempt_projection(
            &public_job_id,
            view_status,
            terminal,
            &durable,
            &projections,
            &*ops_registry,
            &operation_id,
        )
        .await;
        active_attempts.lock().await.remove(&public_job_id);
    })
}

async fn report_monitor_health(
    service: &DetachedJobService,
    job_id: &meerkat_jobs::JobId,
    write: &AttemptWriteAuthority,
    last_progress_cursor: &mut u64,
    condition: JobHealthCondition,
    detail: String,
) {
    let cursor = last_progress_cursor.saturating_add(1);
    if cursor == *last_progress_cursor {
        return;
    }
    let Ok(progress) = JobProgress::health(cursor, condition, detail) else {
        return;
    };
    match service
        .report_progress(job_id, write.clone(), progress, unix_time_ms())
        .await
    {
        Ok(_) => *last_progress_cursor = cursor,
        Err(error) => {
            warn!(job_id = %job_id, %error, "monitor health projection remains stale");
        }
    }
}

fn monitor_notification_id(job_id: &meerkat_jobs::JobId, key: &str) -> String {
    format!(
        "notification_{}",
        uuid::Uuid::new_v5(
            &uuid::Uuid::NAMESPACE_OID,
            format!("{}:{key}", job_id.as_str()).as_bytes(),
        )
    )
}

/// The configured values a launch keeps out of its output, longest first,
/// and each that ends with line ends once more without them.
fn configured_redactions(config: &ShellConfig) -> Vec<String> {
    let mut values = Vec::new();
    for value in config.env_vars.values().filter(|value| !value.is_empty()) {
        values.push(value.clone());
        if let Some(kept) = without_trailing_line_ends(value) {
            values.push(kept.to_owned());
        }
    }
    values.sort_by_key(|value| std::cmp::Reverse(value.len()));
    values.dedup();
    values
}

/// What one launch keeps out of its output and records: the configured
/// values and the secret slot values this launch injected, longest first.
fn launch_redactions(
    config: &ShellConfig,
    environment: &super::custody_spawn::LaunchEnvironment,
) -> Vec<String> {
    let mut values = configured_redactions(config);
    values.extend(environment.slot_values.iter().cloned());
    values.sort_by(|left, right| right.len().cmp(&left.len()).then_with(|| left.cmp(right)));
    values.dedup();
    values
}

/// `input`, a whole line or text that was not cut, with every value the
/// launch keeps out replaced: the one replacement rule of the shell tools.
fn redact_sensitive(input: &str, redactions: &[String]) -> String {
    redact_values(input, redactions, false, false)
}

/// A decoded monitor line with every value the launch keeps out replaced in
/// the text it carries. A frame's text is stored as it reads after decoding,
/// which need not be the text of the raw line.
fn redact_decoded(outcome: MonitorLineOutcome, redactions: &[String]) -> MonitorLineOutcome {
    let MonitorLineOutcome::Action(action) = outcome else {
        return outcome;
    };
    MonitorLineOutcome::Action(match action {
        MonitorAction::Notify {
            key,
            title,
            message,
        } => MonitorAction::Notify {
            key: redact_sensitive(&key, redactions),
            title: redact_sensitive(&title, redactions),
            message: redact_sensitive(&message, redactions),
        },
        MonitorAction::Checkpoint { value } => MonitorAction::Checkpoint {
            value: redact_sensitive(&value, redactions),
        },
        MonitorAction::Progress { cursor, message } => MonitorAction::Progress {
            cursor,
            message: redact_sensitive(&message, redactions),
        },
        MonitorAction::Complete => MonitorAction::Complete,
    })
}

/// What a monitor protocol error says, with every value the launch keeps out
/// replaced. The error of a refused frame can quote a string of the frame:
/// as it reads after decoding, or in the `Debug` form of that, which is how
/// the decoder quotes a string of the wrong type.
fn redact_frame_error(error: &MonitorProtocolError, redactions: &[String]) -> String {
    let mut quoted: Vec<String> = redactions
        .iter()
        .flat_map(|value| {
            let debug_form = format!("{value:?}");
            // The `Debug` form without the quote it opens and closes with.
            let inner = debug_form
                .strip_prefix('"')
                .and_then(|rest| rest.strip_suffix('"'))
                .unwrap_or(&debug_form)
                .to_owned();
            [value.clone(), inner]
        })
        .collect();
    quoted.sort_by(|left, right| right.len().cmp(&left.len()).then_with(|| left.cmp(right)));
    quoted.dedup();
    redact_values(&error.to_string(), &quoted, false, false)
}

async fn read_monitor_lines<R>(
    mut reader: R,
    max_line_bytes: usize,
    sender: tokio::sync::mpsc::Sender<MonitorStreamItem>,
) where
    R: tokio::io::AsyncRead + Unpin,
{
    let mut chunk = [0_u8; 8 * 1024];
    let mut line = Vec::new();
    let mut actual = 0_usize;
    let mut discarding = false;
    loop {
        let read = match reader.read(&mut chunk).await {
            Ok(read) => read,
            Err(error) => {
                let _ = sender
                    .send(MonitorStreamItem::ReadFailed(error.to_string()))
                    .await;
                return;
            }
        };
        if read == 0 {
            if actual > 0 {
                let item = finish_monitor_line(&mut line, actual, discarding);
                let _ = sender.send(item).await;
            }
            return;
        }
        for byte in &chunk[..read] {
            if *byte == b'\n' {
                let item = finish_monitor_line(&mut line, actual, discarding);
                if sender.send(item).await.is_err() {
                    return;
                }
                actual = 0;
                discarding = false;
                continue;
            }
            actual = actual.saturating_add(1);
            if !discarding {
                if line.len() < max_line_bytes {
                    line.push(*byte);
                } else {
                    discarding = true;
                }
            }
        }
    }
}

fn finish_monitor_line(line: &mut Vec<u8>, actual: usize, discarding: bool) -> MonitorStreamItem {
    if discarding {
        line.clear();
        return MonitorStreamItem::LineTooLong { actual };
    }
    if line.last() == Some(&b'\r') {
        line.pop();
    }
    let decoded = String::from_utf8_lossy(line).into_owned();
    line.clear();
    MonitorStreamItem::Line(decoded)
}

async fn finalize_attempt_projection(
    public_job_id: &JobId,
    view_status: JobStatus,
    terminal: Result<meerkat_jobs::JobSnapshot, DetachedJobError>,
    durable: &DurableShellJobRuntime,
    projections: &Arc<Mutex<HashMap<JobId, JobProjection>>>,
    ops_registry: &dyn OpsLifecycleRegistry,
    operation_id: &OperationId,
) {
    match terminal {
        Ok(snapshot) => {
            let view_status = match reconcile_terminal_view(&snapshot, view_status) {
                Ok(status) => status,
                Err(error) => {
                    warn!(
                        job_id = %public_job_id,
                        %error,
                        "durable terminal snapshot could not be reconciled; refusing projection"
                    );
                    return;
                }
            };
            if let Some(projection) = projections.lock().await.get_mut(public_job_id) {
                projection.view.status = view_status.clone();
            }
            match durable
                .delivery_projector
                .project_job(public_job_id.as_ref())
                .await
            {
                Ok(()) => {
                    // A recovery pass may have applied this job's end
                    // already, which is no failure of this worker and
                    // nothing to warn of: see
                    // `apply_end_its_worker_observed`. The delivery is
                    // acknowledged whichever party applied the end.
                    if let Err(error) =
                        apply_end_its_worker_observed(ops_registry, operation_id, &view_status)
                    {
                        warn!(
                            job_id = %public_job_id,
                            %error,
                            "runtime delivery committed but completion projection remains pending"
                        );
                        // The registration this worker belongs to refused
                        // the end (it was taken down while the job ran).
                        // The session's present manager, if it has one, is
                        // asked to read the session's jobs at its next
                        // model-call boundary: it finds this end in the
                        // job's record.
                        ask_the_sessions_present_manager_to_read(durable);
                    } else if let Err(error) = durable
                        .delivery_projector
                        .acknowledge_applied(public_job_id.as_ref())
                        .await
                    {
                        warn!(
                            job_id = %public_job_id,
                            %error,
                            "completion projection committed but runtime delivery acknowledgement remains pending"
                        );
                    }
                }
                Err(error) => {
                    warn!(
                        job_id = %public_job_id,
                        %error,
                        "durable job delivery remains pending; refusing early completion projection"
                    );
                }
            }
            debug!(
                job_id = %public_job_id,
                phase = ?snapshot.phase,
                "durable attempt terminal committed"
            );
        }
        Err(error) => {
            warn!(
                job_id = %public_job_id,
                %error,
                "durable attempt terminal commit failed; refusing volatile terminal projection"
            );
        }
    }
}

fn reconcile_terminal_view(
    snapshot: &meerkat_jobs::JobSnapshot,
    proposed: JobStatus,
) -> Result<JobStatus, DetachedJobError> {
    let duration_secs = match &proposed {
        JobStatus::Completed { duration_secs, .. }
        | JobStatus::Failed { duration_secs, .. }
        | JobStatus::Cancelled { duration_secs } => *duration_secs,
        JobStatus::Queued
        | JobStatus::Running { .. }
        | JobStatus::WorkerLost { .. }
        | JobStatus::NeedsAttention { .. } => 0.0,
    };
    match snapshot.terminal_result.as_ref() {
        Some(JobTerminalResult::Succeeded { .. }) => match proposed {
            completed @ JobStatus::Completed { .. } => Ok(completed),
            _ => Ok(JobStatus::Completed {
                exit_code: None,
                stdout: String::new(),
                stderr: String::new(),
                duration_secs,
            }),
        },
        Some(JobTerminalResult::Failed { code, .. }) => Ok(JobStatus::Failed {
            error: code.to_string(),
            duration_secs,
        }),
        Some(JobTerminalResult::Cancelled) => Ok(JobStatus::Cancelled { duration_secs }),
        Some(JobTerminalResult::WorkerLost) => Ok(JobStatus::WorkerLost {
            error: "non-resumable shell worker was lost".to_string(),
        }),
        Some(JobTerminalResult::NeedsAttention { reason }) => Ok(JobStatus::NeedsAttention {
            error: reason.to_string(),
        }),
        None => Err(DetachedJobError::Store(format!(
            "job {} returned a non-terminal settlement snapshot",
            snapshot.job_id
        ))),
    }
}

fn spawn_attempt_task(task: AttemptTask) -> JoinHandle<()> {
    tokio::spawn(async move {
        let AttemptTask {
            job_id,
            public_job_id,
            write,
            timeout_secs,
            mut child,
            mut process_group,
            cancel,
            durable,
            projections,
            active_attempts,
            ops_registry,
            operation_id,
            redactions,
            resume_progress_cursor: _,
            output_caps,
            custody,
            stdin_feed,
        } = task;
        let started = Instant::now();
        let stdout = child.take_stdout();
        let stderr = child.take_stderr();
        let stdout_side_bytes = capture_bytes_for_chars(output_caps.stdout_chars);
        let stderr_side_bytes = capture_bytes_for_chars(output_caps.stderr_chars);
        let stdout_task = tokio::spawn(async move {
            match stdout {
                Some(stream) => read_stream_head_tail(stream, stdout_side_bytes).await,
                None => Ok(CapturedStream::default()),
            }
        });
        let stderr_task = tokio::spawn(async move {
            match stderr {
                Some(stream) => read_stream_head_tail(stream, stderr_side_bytes).await,
                None => Ok(CapturedStream::default()),
            }
        });
        enum WaitOutcome {
            Completed(Option<i32>),
            WaitFailed(String),
            TimedOut,
            Cancelled,
        }
        let service = durable.service();
        let wait_outcome = {
            let child_wait = child.wait();
            tokio::pin!(child_wait);
            let timeout = tokio::time::sleep(Duration::from_secs(timeout_secs));
            tokio::pin!(timeout);
            let mut heartbeat = tokio::time::interval(lease_heartbeat_interval());
            heartbeat.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            heartbeat.tick().await;
            loop {
                tokio::select! {
                    () = cancel.notified() => break WaitOutcome::Cancelled,
                    result = &mut child_wait => {
                        break match result {
                            Ok(status) => WaitOutcome::Completed(status.code()),
                            Err(error) => WaitOutcome::WaitFailed(error.to_string()),
                        };
                    }
                    () = &mut timeout => break WaitOutcome::TimedOut,
                    _ = heartbeat.tick() => {
                        let heartbeat_at_ms = unix_time_ms();
                        let lease_expires_at_ms =
                            attempt_lease_expiry_ms(heartbeat_at_ms, timeout_secs);
                        let renewal = spawn_attempt_lease_renewal(
                            service.clone(),
                            job_id.clone(),
                            write.clone(),
                            heartbeat_at_ms,
                            lease_expires_at_ms,
                        );
                        let renewal_result = tokio::select! {
                            biased;
                            () = cancel.notified() => break WaitOutcome::Cancelled,
                            () = &mut timeout => break WaitOutcome::TimedOut,
                            result = renewal => result,
                        };
                        match renewal_result {
                            Ok(Ok(snapshot)) if snapshot.cancel_requested => {
                                break WaitOutcome::Cancelled;
                            }
                            Ok(Ok(_)) => {}
                            Ok(Err(error)) => {
                                break WaitOutcome::WaitFailed(format!(
                                    "shell attempt lease renewal failed: {error}"
                                ));
                            }
                            Err(error) => {
                                break WaitOutcome::WaitFailed(format!(
                                    "shell attempt lease renewal task failed: {error}"
                                ));
                            }
                        }
                    }
                }
            }
        };
        // The wait is over: nothing reads the call's standard-input text any
        // more, so a write still under way stops here.
        drop(stdin_feed);
        let settled_at_ms = unix_time_ms();
        let mut containment_failures = 0usize;
        loop {
            match process_group.terminate(&mut child).await {
                Ok(()) => {
                    // The execution fence permits operation settlement. The
                    // existing exit watcher owns durable record release.
                    custody.retain();
                    break;
                }
                Err(error) => {
                    containment_failures = containment_failures.saturating_add(1);
                    warn!(
                        job_id = %public_job_id,
                        %error,
                        containment_failures,
                        "shell containment unproven; retaining ownership and retrying"
                    );
                    let heartbeat_at_ms = unix_time_ms();
                    match spawn_attempt_lease_renewal(
                        service.clone(),
                        job_id.clone(),
                        write.clone(),
                        heartbeat_at_ms,
                        attempt_lease_expiry_ms(heartbeat_at_ms, timeout_secs),
                    )
                    .await
                    {
                        Ok(Ok(_)) => {}
                        Ok(Err(renew_error)) => {
                            warn!(
                                job_id = %public_job_id,
                                %renew_error,
                                "shell containment retry lease renewal was rejected"
                            );
                        }
                        Err(renew_error) => {
                            warn!(
                                job_id = %public_job_id,
                                %renew_error,
                                "shell containment retry lease task failed"
                            );
                        }
                    }
                    tokio::time::sleep(process_containment_retry_backoff(containment_failures))
                        .await;
                }
            }
        }
        let (stdout, stderr) = tokio::join!(
            join_output_bounded(stdout_task, "durable shell stdout"),
            join_output_bounded(stderr_task, "durable shell stderr")
        );
        // Only a command that ran to its exit, with every process it started,
        // ended its streams itself: a command that did not complete was
        // stopped by the launch, and containment that signalled a group with
        // a member left ended a process the command's shell left behind.
        let ended_by_launch = process_group.signalled_live_group()
            || !matches!(wait_outcome, WaitOutcome::Completed(_));
        let stdout =
            stdout.bounded_text_redacted(output_caps.stdout_chars, &redactions, ended_by_launch);
        let stderr =
            stderr.bounded_text_redacted(output_caps.stderr_chars, &redactions, ended_by_launch);
        let duration_secs = started.elapsed().as_secs_f64();
        let (view_status, terminal) = match wait_outcome {
            WaitOutcome::Completed(exit_code) => {
                let result = ShellResultRecord {
                    exit_code,
                    stdout: stdout.clone(),
                    stderr: stderr.clone(),
                    duration_secs,
                };
                match persist_result(&durable, &result).await {
                    Ok(result_ref) => (
                        JobStatus::Completed {
                            exit_code,
                            stdout,
                            stderr,
                            duration_secs,
                        },
                        settle_attempt_after_containment(
                            &service,
                            &job_id,
                            write.clone(),
                            settled_at_ms,
                            AttemptSettlement::Complete {
                                result_ref: Some(result_ref),
                            },
                        )
                        .await,
                    ),
                    Err(error) => {
                        warn!(job_id = %public_job_id, %error, "shell result persistence failed");
                        (
                            JobStatus::Failed {
                                error: format!("shell result persistence failed: {error}"),
                                duration_secs,
                            },
                            settle_attempt_after_containment(
                                &service,
                                &job_id,
                                write.clone(),
                                settled_at_ms,
                                AttemptSettlement::Fail {
                                    code: "shell_result_persistence_failed",
                                    detail_ref: None,
                                },
                            )
                            .await,
                        )
                    }
                }
            }
            WaitOutcome::Cancelled => (
                JobStatus::Cancelled { duration_secs },
                settle_attempt_after_containment(
                    &service,
                    &job_id,
                    write.clone(),
                    settled_at_ms,
                    AttemptSettlement::Cancel,
                )
                .await,
            ),
            WaitOutcome::TimedOut => (
                JobStatus::Failed {
                    error: "background job timed out".to_string(),
                    duration_secs,
                },
                settle_attempt_after_containment(
                    &service,
                    &job_id,
                    write.clone(),
                    settled_at_ms,
                    AttemptSettlement::Fail {
                        code: "shell_timeout",
                        detail_ref: None,
                    },
                )
                .await,
            ),
            WaitOutcome::WaitFailed(error) => (
                JobStatus::Failed {
                    error,
                    duration_secs,
                },
                settle_attempt_after_containment(
                    &service,
                    &job_id,
                    write,
                    settled_at_ms,
                    AttemptSettlement::Fail {
                        code: "shell_wait_failed",
                        detail_ref: None,
                    },
                )
                .await,
            ),
        };
        finalize_attempt_projection(
            &public_job_id,
            view_status,
            terminal,
            &durable,
            &projections,
            &*ops_registry,
            &operation_id,
        )
        .await;
        active_attempts.lock().await.remove(&public_job_id);
    })
}

fn project_legacy_operation(
    registry: &dyn OpsLifecycleRegistry,
    operation_id: &OperationId,
    status: &JobStatus,
    applied_by: StarterJobEndApplier,
) -> Result<(), OpsLifecycleError> {
    // The shell states the end it read and who applies it; which end keeps
    // the starter fact is decided by the registry's machine.
    let end_kind = match status {
        JobStatus::Completed { .. } => Some(StarterJobEndKind::Completed),
        JobStatus::Failed { .. } => Some(StarterJobEndKind::Failed),
        JobStatus::Cancelled { .. } => Some(StarterJobEndKind::Cancelled),
        JobStatus::WorkerLost { .. } => Some(StarterJobEndKind::WorkerLost),
        JobStatus::NeedsAttention { .. } => Some(StarterJobEndKind::NeedsAttention),
        JobStatus::Queued | JobStatus::Running { .. } => None,
    };
    if let Some(end_kind) = end_kind {
        registry.settle_operation_starter_job(operation_id, end_kind, applied_by)?;
    }
    match status {
        JobStatus::Completed {
            stdout,
            stderr,
            duration_secs,
            ..
        } => registry.complete_operation(
            operation_id,
            OperationResult {
                id: operation_id.clone(),
                content: if stdout.is_empty() {
                    stderr.clone()
                } else {
                    stdout.clone()
                },
                is_error: false,
                duration_ms: (*duration_secs * 1000.0) as u64,
                tokens_used: 0,
            },
        ),
        JobStatus::Failed { error, .. }
        | JobStatus::WorkerLost { error }
        | JobStatus::NeedsAttention { error } => {
            registry.fail_operation(operation_id, error.clone())
        }
        JobStatus::Cancelled { .. } => {
            registry.cancel_operation(operation_id, Some("cancelled by caller".into()))
        }
        JobStatus::Queued | JobStatus::Running { .. } => Ok(()),
    }
}

/// Whether the registry holds `operation_id` as over.
fn operation_is_over(
    registry: &dyn OpsLifecycleRegistry,
    operation_id: &OperationId,
) -> Result<bool, OpsLifecycleError> {
    Ok(registry
        .snapshot(operation_id)?
        .is_some_and(|snapshot| snapshot.terminal))
}

/// Apply a job's end to its operation unless the operation is over, and say
/// whether this call applied it.
///
/// One stored end can be found by several parties: the job's own worker, a
/// shell cancel of a job that never ran, the queue's pass, and a recovery
/// pass of each manager of the session. The registry takes one end for an
/// operation and refuses a second. So the operation is read first, and an
/// operation that is over is left as it is. The parties do not all share a
/// lock (the worker holds none, and each manager of a session has its own),
/// so one of them can still end the operation between that read and the
/// apply: see [`over_after_refusal`].
fn apply_end_unless_over(
    registry: &dyn OpsLifecycleRegistry,
    operation_id: &OperationId,
    status: &JobStatus,
    applied_by: StarterJobEndApplier,
) -> Result<bool, OpsLifecycleError> {
    if operation_is_over(registry, operation_id)? {
        return Ok(false);
    }
    match project_legacy_operation(registry, operation_id, status, applied_by) {
        Ok(()) => Ok(true),
        Err(refusal) => over_after_refusal(registry, operation_id, refusal).map(|()| false),
    }
}

/// What a refused apply of a job's end means. The operation is read again:
/// one that then holds a job's end was ended by another party after this
/// one read it, which is the state this party was about to make, and is no
/// error. One that does not was refused for another reason, and the refusal
/// stands: an operation that its registration's teardown ended is over and
/// holds no job's end, so nothing was applied for the job. The registry's
/// typed state decides; the refusal's text is not read.
fn over_after_refusal(
    registry: &dyn OpsLifecycleRegistry,
    operation_id: &OperationId,
    refusal: OpsLifecycleError,
) -> Result<(), OpsLifecycleError> {
    if operation_holds_a_job_end(registry, operation_id)? {
        Ok(())
    } else {
        Err(refusal)
    }
}

/// Whether the registry holds `operation_id` as ended by a job's end:
/// completed, failed or cancelled, the three ends a party applies for a
/// job. An operation that its registration's teardown ended (terminated,
/// retired, aborted) is over too, and holds no job's end.
fn operation_holds_a_job_end(
    registry: &dyn OpsLifecycleRegistry,
    operation_id: &OperationId,
) -> Result<bool, OpsLifecycleError> {
    Ok(registry.snapshot(operation_id)?.is_some_and(|snapshot| {
        matches!(
            snapshot.status,
            OperationStatus::Completed | OperationStatus::Failed | OperationStatus::Cancelled
        )
    }))
}

/// Apply the end a job's own worker observed, unless a party has applied
/// the job's end already.
///
/// A recovery pass finds the ended job in the store as soon as the attempt
/// has settled it, and may apply and acknowledge the end before the worker
/// comes to it. The operation then holds the job's end: the worker applies
/// nothing and has nothing to report. An operation that is over for another
/// reason (the registration that started the job was torn down while the
/// job ran) holds no job's end: the worker's apply is refused, as before,
/// and the caller reports it and acknowledges nothing, so the delivery
/// stays pending for the session's next build.
fn apply_end_its_worker_observed(
    registry: &dyn OpsLifecycleRegistry,
    operation_id: &OperationId,
    status: &JobStatus,
) -> Result<(), OpsLifecycleError> {
    if operation_holds_a_job_end(registry, operation_id)? {
        return Ok(());
    }
    project_legacy_operation(
        registry,
        operation_id,
        status,
        StarterJobEndApplier::LiveAttempt,
    )
    .or_else(|refusal| over_after_refusal(registry, operation_id, refusal))
}

/// Whether a stored cancelled end is the write of the job's own attempt.
///
/// The detached job machine ends a job as cancelled in two ways. An attempt
/// acknowledges a requested cancel, from running or from waiting on an
/// external party, and only while it is claimed and its lease is not
/// recorded as run out. Or the request itself ends a job that no attempt
/// runs: a queued job, which no attempt ever claimed (its count of attempts
/// is zero), or a job whose worker was lost (loss observed, or a retry
/// scheduled), whose lease the machine recorded as run out when the loss
/// was observed. Only a claim clears that record, and a claim leaves the job
/// running. So these two stored members tell the two ways apart.
///
/// Nothing here reads a clock: a cancellation its attempt acknowledged
/// inside its lease reads as the attempt's own however long after that
/// lease's time it is read.
fn cancelled_by_its_attempt(job: &meerkat_jobs::StoredJob) -> bool {
    job.terminal_result == Some(JobTerminalResult::Cancelled)
        && job.machine_state.attempt_count > 0
        && !job.machine_state.lease_expired
}

/// Who a pass states as the applier of a stored end it applies.
///
/// A cancelled end that the job's own attempt wrote is that attempt's
/// settlement, as every completed and failed end is, and the pass applies
/// it as the attempt does ([`StarterJobEndApplier::LiveAttempt`] is what the
/// registry is told for an end the job's own attempt observed). The job
/// then keeps the agent that started it whichever of the attempt and a pass
/// applies the end first, and whichever manager of the session the pass
/// belongs to. Every other end a pass finds is applied as a recovery
/// pass's.
fn stored_end_applier(job: &meerkat_jobs::StoredJob) -> StarterJobEndApplier {
    if cancelled_by_its_attempt(job) {
        StarterJobEndApplier::LiveAttempt
    } else {
        StarterJobEndApplier::RecoveryPass
    }
}

fn terminal_projection_status(
    terminal_result: &JobTerminalResult,
    hydration_error: String,
) -> JobStatus {
    match terminal_result {
        JobTerminalResult::Succeeded { .. } => JobStatus::Completed {
            exit_code: None,
            stdout: String::new(),
            stderr: format!("durable result unavailable during recovery: {hydration_error}"),
            duration_secs: 0.0,
        },
        JobTerminalResult::Failed { code, .. } => JobStatus::Failed {
            error: format!("{code}: {hydration_error}"),
            duration_secs: 0.0,
        },
        JobTerminalResult::Cancelled => JobStatus::Cancelled { duration_secs: 0.0 },
        JobTerminalResult::WorkerLost => JobStatus::WorkerLost {
            error: "non-resumable shell worker was lost".to_string(),
        },
        JobTerminalResult::NeedsAttention { reason } => JobStatus::NeedsAttention {
            error: reason.to_string(),
        },
    }
}

async fn persist_result(
    durable: &DurableShellJobRuntime,
    result: &ShellResultRecord,
) -> Result<JobResultRef, ShellError> {
    let encoded = encode_shell_artifact(result)
        .map_err(|error| shell_io(format!("cannot encode shell result: {error}")))?;
    let blob = durable
        .blob_store
        .put_artifact(SHELL_RESULT_MEDIA_TYPE, &encoded)
        .await
        .map_err(|error| shell_io(format!("cannot persist shell result: {error}")))?;
    JobResultRef::new(blob.blob_id.to_string()).map_err(shell_job_error)
}

/// The stored shell job with this id that the runtime's own session
/// submitted under its own realm tag.
///
/// The store holds the jobs of every session and realm tag of its host, of
/// every kind, and a job id reaches this module from the model. A job under
/// another realm tag, from another origin session, or with a runner this
/// manager does not start (a host's own durable job) is no shell job of this
/// session: it is absent here exactly as an id that was never submitted, so
/// callers answer both alike. Realm tag and origin session are the predicate
/// of [`DetachedJobService::get_authorized_for_session`] and the scope of
/// `list_for_origin`.
async fn own_stored_job(
    durable: &DurableShellJobRuntime,
    job_id: &meerkat_jobs::JobId,
) -> Result<Option<meerkat_jobs::StoredJob>, ShellError> {
    Ok(durable
        .job_store
        .get(job_id)
        .await
        .map_err(shell_job_error)?
        .filter(|job| {
            job.spec.realm_id == durable.realm_id
                && job.spec.origin_session_id == durable.origin_session_id
                && matches!(
                    job.spec.runner.name(),
                    SHELL_RUNNER_NAME | MONITOR_RUNNER_NAME
                )
        }))
}

/// The write authority of the attempt that runs `job`, when its lease has
/// expired at `now_ms`: the worker that claimed the job stopped renewing it,
/// so no attempt is left to settle the job or to read a request for it.
/// `None` for a job that is not running or whose lease still holds.
///
/// # Errors
///
/// The job is running without a committed attempt.
fn expired_running_attempt(
    job: &meerkat_jobs::StoredJob,
    now_ms: u64,
) -> Result<Option<AttemptWriteAuthority>, ShellError> {
    let lease_expired = job.machine_state.lifecycle_phase == JobPhase::Running
        && job
            .machine_state
            .lease_expires_at_ms
            .is_some_and(|lease_expires_at_ms| now_ms > lease_expires_at_ms);
    if !lease_expired {
        return Ok(None);
    }
    let attempt_id = job
        .machine_state
        .current_attempt_id
        .as_ref()
        .ok_or_else(|| {
            shell_io(format!(
                "running job {} has no committed attempt",
                job.job_id
            ))
        })?;
    Ok(Some(AttemptWriteAuthority {
        attempt_id: meerkat_jobs::AttemptId::new(attempt_id).map_err(shell_job_error)?,
        fence: meerkat_jobs::FenceToken::new(job.machine_state.current_fence),
    }))
}

/// What became of the shell jobs of a session that is over, when their end
/// was requested ([`end_session_shell_jobs`]).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct SessionShellJobsEnd {
    /// Jobs no attempt was running (never claimed, waiting for a retry, or
    /// claimed by a worker whose lease expired): each is cancelled now.
    pub cancelled: Vec<meerkat_jobs::JobId>,
    /// Jobs an attempt is running: each now holds a durable cancel request.
    /// The attempt reads it on its next lease heartbeat, ends the job's
    /// process group and commits the cancellation. Until that commit the job
    /// is not ended: a job that keeps a cancel request without a terminal
    /// result has an attempt that did not stop it.
    pub cancel_requested: Vec<meerkat_jobs::JobId>,
    /// Jobs whose request the store refused, each with the store's error.
    /// Nothing was requested for these.
    pub unanswered: Vec<(meerkat_jobs::JobId, String)>,
    /// Jobs that were not asked because the caller's deadline had passed
    /// before their turn came. They are untouched.
    pub not_reached: Vec<meerkat_jobs::JobId>,
}

/// Request the end of every shell job and monitor whose origin is the
/// session `origin_session_id` under the realm tag `realm_id` and that is
/// not ended yet.
///
/// For a session that is over (archived): nothing of it reads a job's
/// result any more, so a job it left running is ended instead of running on
/// without an owner. The jobs are found as `own_stored_job` finds one: the
/// same realm tag, the same origin session, a runner this module starts. A
/// monitor an operator started for the session through the host's route is
/// one of them: its notices have nowhere to go. A job of another session,
/// realm tag or kind is not touched.
///
/// The request is the durable one a `shell_job_cancel` call makes, so it
/// reaches an attempt whichever process runs it, and it records its cause on
/// the job's record (`JobCancelCause::OriginSessionArchived`), which tells
/// a job ended this way from one a caller cancelled. A job whose cancel was
/// already requested keeps what that request recorded. A job whose worker's lease
/// expired is first observed as lost, as a recovery of the session's jobs
/// observes it, and the request then ends it at once: the session will not
/// be built again, so no later recovery would. One job's refused request
/// does not stop the others: it is listed and the rest are still asked.
///
/// `ask_until` is the caller's deadline (an archive's own). It is read before
/// each job's request: once it has passed no further job is asked, and the
/// jobs left are listed as not reached and untouched. A request in flight
/// ends first, bounded by the store's own waits, and the listing is made
/// whatever the deadline. A job store's calls may never yield (the SQLite
/// store runs its statements where it is called), so a timeout around this
/// future could not stop it between jobs; the deadline is checked here.
///
/// # Errors
///
/// The store could not list the session's jobs. Nothing was requested.
pub async fn end_session_shell_jobs(
    job_store: Arc<dyn DetachedJobStore>,
    realm_id: &str,
    origin_session_id: &SessionId,
    ask_until: Option<Instant>,
) -> Result<SessionShellJobsEnd, ShellError> {
    let jobs = job_store
        .list_for_origin(realm_id, origin_session_id, usize::MAX)
        .await
        .map_err(shell_job_error)?;
    let service = DetachedJobService::new(job_store);
    let now = unix_time_ms();
    let mut end = SessionShellJobsEnd::default();
    for job in jobs {
        if job.terminal_result.is_some()
            || !matches!(
                job.spec.runner.name(),
                SHELL_RUNNER_NAME | MONITOR_RUNNER_NAME
            )
        {
            continue;
        }
        if ask_until.is_some_and(|deadline| Instant::now() >= deadline) {
            end.not_reached.push(job.job_id);
            continue;
        }
        // A job whose worker stopped renewing its lease has no attempt to
        // read a request. As a recovery of the session's jobs does, the loss
        // is observed first, so that the request ends the job at once. An
        // observation that is refused (the worker renewed after all) leaves
        // the plain request, which a live attempt reads.
        match expired_running_attempt(&job, now) {
            Ok(Some(write)) => {
                if let Err(error) = service.observe_lease_expired(&job.job_id, write, now).await {
                    debug!(
                        job_id = %job.job_id,
                        %error,
                        "the expired lease of an ended session's job was not observed"
                    );
                }
            }
            Ok(None) => {}
            Err(error) => {
                debug!(
                    job_id = %job.job_id,
                    %error,
                    "the attempt of an ended session's job could not be read"
                );
            }
        }
        match service
            .request_cancel_for_archived_origin(&job.job_id)
            .await
        {
            Ok(snapshot) => match snapshot.terminal_result {
                Some(JobTerminalResult::Cancelled) => end.cancelled.push(job.job_id),
                // The job ended by itself between the listing and the request.
                Some(_) => {}
                None => end.cancel_requested.push(job.job_id),
            },
            Err(error) => end.unanswered.push((job.job_id, error.to_string())),
        }
    }
    Ok(end)
}

/// The shell jobs and monitors whose origin is the session
/// `origin_session_id` under the realm tag `realm_id` and that have not
/// ended: no terminal result is recorded for them.
///
/// It reads and changes nothing. The jobs are found as
/// [`end_session_shell_jobs`] finds them (the same realm tag, the same origin
/// session, a runner this module starts), so after that call for an archived
/// session this names the jobs that were asked and have not ended yet, and
/// the jobs it did not reach or whose request the store refused. A job named
/// here may end a moment later: a running job is ended by its attempt on its
/// next lease heartbeat. Whether a named job has ended since is read from the
/// job itself.
///
/// # Errors
///
/// The store could not list the session's jobs.
pub async fn session_shell_jobs_not_ended(
    job_store: Arc<dyn DetachedJobStore>,
    realm_id: &str,
    origin_session_id: &SessionId,
) -> Result<Vec<meerkat_jobs::JobId>, ShellError> {
    let jobs = job_store
        .list_for_origin(realm_id, origin_session_id, usize::MAX)
        .await
        .map_err(shell_job_error)?;
    Ok(jobs
        .into_iter()
        .filter(|job| {
            job.terminal_result.is_none()
                && matches!(
                    job.spec.runner.name(),
                    SHELL_RUNNER_NAME | MONITOR_RUNNER_NAME
                )
        })
        .map(|job| job.job_id)
        .collect())
}

async fn hydrate_job(
    durable: &DurableShellJobRuntime,
    stored: meerkat_jobs::StoredJob,
) -> Result<BackgroundJob, ShellError> {
    let spec = load_runner_spec(durable, &stored).await?;
    let started_at_unix = stored.machine_state.heartbeat_at_ms.unwrap_or_default() / 1_000;
    let is_monitor = spec.monitor.is_some();
    let status = match stored.terminal_result {
        None if stored.machine_state.lifecycle_phase == JobPhase::Queued => JobStatus::Queued,
        None => JobStatus::Running { started_at_unix },
        Some(JobTerminalResult::Succeeded {
            result_ref: Some(result_ref),
        }) => {
            let result_payload = durable
                .blob_store
                .get(&BlobId::new(result_ref.as_str()))
                .await
                .map_err(|error| shell_io(format!("cannot read shell result: {error}")))?;
            let result: ShellResultRecord =
                decode_shell_artifact(&result_payload, SHELL_RESULT_MEDIA_TYPE)
                    .map_err(|error| shell_io(format!("shell result is corrupt: {error}")))?;
            JobStatus::Completed {
                exit_code: result.exit_code,
                stdout: result.stdout,
                stderr: result.stderr,
                duration_secs: result.duration_secs,
            }
        }
        Some(JobTerminalResult::Succeeded { result_ref: None }) if is_monitor => {
            JobStatus::Completed {
                exit_code: Some(0),
                stdout: String::new(),
                stderr: String::new(),
                duration_secs: 0.0,
            }
        }
        Some(JobTerminalResult::Succeeded { result_ref: None }) => JobStatus::Failed {
            error: "shell job succeeded without a durable result reference".to_string(),
            duration_secs: 0.0,
        },
        Some(JobTerminalResult::Failed { code, .. }) => JobStatus::Failed {
            error: code.to_string(),
            duration_secs: 0.0,
        },
        Some(JobTerminalResult::Cancelled) => JobStatus::Cancelled { duration_secs: 0.0 },
        Some(JobTerminalResult::WorkerLost) => JobStatus::WorkerLost {
            error: "non-resumable shell worker was lost".to_string(),
        },
        Some(JobTerminalResult::NeedsAttention { reason }) => JobStatus::NeedsAttention {
            error: reason.to_string(),
        },
    };
    Ok(BackgroundJob {
        id: JobId::from_string(stored.job_id.as_str()),
        command: spec.command,
        working_dir: Some(spec.working_dir),
        placement: Some(spec.placement),
        timeout_secs: spec.timeout_secs,
        started_at_unix,
        status,
    })
}

/// Whether `job` is a monitor that recovery would run again after its worker
/// was lost.
fn is_resumable_monitor_job(job: &meerkat_jobs::StoredJob) -> bool {
    job.spec.runner.name() == "meerkat.monitor_script"
        && match job.spec.restart_class {
            RestartClass::Replayable => true,
            RestartClass::CheckpointResumable => job.machine_state.checkpoint_ref.is_some(),
            RestartClass::Adoptable | RestartClass::NonResumable => false,
        }
}

/// Whether `job` records that the session's own `monitor_start` tool started
/// it. A monitor the host's route started, and every monitor recorded before
/// jobs said who started them, answers no.
fn monitor_started_by_session_tool(job: &meerkat_jobs::StoredJob) -> bool {
    job.spec.tool.name() == "monitor_start"
        && job.spec.tool.version() == SESSION_TOOL_MONITOR_VERSION
}

/// End a recorded monitor whose session may no longer start one: it needs
/// attention, with a reason that says so, and is never run again.
async fn end_monitor_not_permitted(
    service: &DetachedJobService,
    job_id: &meerkat_jobs::JobId,
    now: u64,
) -> Result<(), ShellError> {
    service
        .mark_needs_attention(
            job_id,
            now,
            JobFailureCode::new(MONITOR_START_NOT_PERMITTED).map_err(shell_job_error)?,
        )
        .await
        .map_err(shell_job_error)?;
    Ok(())
}

/// End a recorded monitor that this manager may not run again because its
/// stored specification names a secret slot the manager does not hold: it
/// needs attention, with a reason that says so, and nothing of it is
/// launched.
async fn end_monitor_secret_slot_refused(
    service: &DetachedJobService,
    job_id: &meerkat_jobs::JobId,
    now: u64,
) -> Result<(), ShellError> {
    service
        .mark_needs_attention(
            job_id,
            now,
            JobFailureCode::new(SECRET_SLOT_REFUSED).map_err(shell_job_error)?,
        )
        .await
        .map_err(shell_job_error)?;
    Ok(())
}

async fn load_runner_spec(
    durable: &DurableShellJobRuntime,
    stored: &meerkat_jobs::StoredJob,
) -> Result<ShellRunnerSpecification, ShellError> {
    let specification_ref = stored
        .spec
        .runner_specification_ref
        .as_ref()
        .ok_or_else(|| shell_io(format!("job {} has no runner specification", stored.job_id)))?;
    let payload = durable
        .blob_store
        .get(&BlobId::new(specification_ref.as_str()))
        .await
        .map_err(|error| shell_io(format!("cannot read shell runner specification: {error}")))?;
    let spec: ShellRunnerSpecification =
        decode_shell_artifact(&payload, SHELL_RUNNER_MEDIA_TYPE)
            .map_err(|error| shell_io(format!("shell runner specification is corrupt: {error}")))?;
    Ok(spec)
}

/// Encode a shell artifact for the blob contract, whose payload is
/// base64-encoded bytes: here, the exact JSON bytes of the record.
fn encode_shell_artifact<T: Serialize>(record: &T) -> Result<String, serde_json::Error> {
    Ok(base64::engine::general_purpose::STANDARD.encode(serde_json::to_vec(record)?))
}

/// Decode a shell artifact stored under exactly `media_type`.
///
/// Shell artifacts written before they were base64 encoded hold the literal
/// JSON object, and stores that keep payloads verbatim still return it. A JSON
/// object starts with `{`, which is outside the base64 alphabet, so the first
/// byte selects the representation. A malformed selected representation is an
/// error; it is never retried as the other one.
fn decode_shell_artifact<T: serde::de::DeserializeOwned>(
    payload: &BlobPayload,
    media_type: &str,
) -> Result<T, String> {
    if payload.media_type != media_type {
        return Err(format!(
            "media type {} is not {media_type}",
            payload.media_type
        ));
    }
    if payload.data.starts_with('{') {
        return serde_json::from_str(&payload.data).map_err(|error| error.to_string());
    }
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(payload.data.as_bytes())
        .map_err(|error| format!("invalid base64: {error}"))?;
    serde_json::from_slice(&bytes).map_err(|error| error.to_string())
}

/// Replay a call whose job was admitted before shell artifacts were base64
/// encoded.
///
/// That job's runner specification reference and canonical arguments hash are
/// the address of the literal JSON, so the same call now addresses its
/// specification differently and the store refuses the replay as another
/// submission. Read the job admitted under the same submission key. When its
/// recorded specification decodes to this call's specification, submit again
/// with the recorded reference and hash exactly, and let the store's unchanged
/// equivalence check decide every other field. An established mismatch keeps
/// the original refusal; a missing admitted job or a failed read is reported
/// as such, not as a mismatch.
async fn resubmit_under_recorded_specification(
    durable: &DurableShellJobRuntime,
    service: &DetachedJobService,
    spec: JobSpec,
    runner_spec: &ShellRunnerSpecification,
) -> Result<JobReceipt, ShellError> {
    let refused = || shell_job_error(DetachedJobError::SubmissionConflict);
    let Some(admitted) = durable
        .job_store
        .get_by_submission_key(&spec.realm_id, &spec.submission_key)
        .await
        .map_err(shell_job_error)?
    else {
        return Err(shell_io(format!(
            "detached shell submission {} conflicted with an admitted job that is unavailable",
            spec.submission_key
        )));
    };
    let Some(recorded_ref) = admitted.spec.runner_specification_ref.clone() else {
        return Err(refused());
    };
    if admitted.spec.canonical_arguments_hash.as_str() != recorded_ref.as_str() {
        return Err(refused());
    }
    if load_runner_spec(durable, &admitted).await? != *runner_spec {
        return Err(refused());
    }
    let mut replay = spec;
    replay.canonical_arguments_hash = admitted.spec.canonical_arguments_hash;
    replay.runner_specification_ref = Some(recorded_ref);
    // The admitted job's origin member: a replay from a session its member
    // has since left no longer derives it (#1790).
    replay.origin_member_id = admitted.spec.origin_member_id;
    // And the tool identity it recorded: joining a job never changes who
    // started it, and a starting call recorded before jobs said so still
    // joins its job.
    replay.tool = admitted.spec.tool;
    service.submit(replay).await.map_err(shell_job_error)
}

/// Preserve the backend's bounded mechanical refusal in the existing durable
/// failure code. IO text, errno and nested custody errors do not identify a
/// confinement refusal.
fn confinement_spawn_failure_code(error: &std::io::Error) -> Option<&'static str> {
    use meerkat_core::confinement::ConfinementRefusal;

    let refusal = error.get_ref()?.downcast_ref::<ConfinementRefusal>()?;
    Some(match refusal {
        ConfinementRefusal::InvalidRequirement => "confinement_refused_invalid_requirement",
        ConfinementRefusal::InvalidLaunch => "confinement_refused_invalid_launch",
        ConfinementRefusal::UnsupportedRequirement => "confinement_refused_unsupported_requirement",
        ConfinementRefusal::BackendUnavailable => "confinement_refused_backend_unavailable",
        ConfinementRefusal::PreparationFailed => "confinement_refused_preparation_failed",
        ConfinementRefusal::UntrustedConfigurationSource => {
            "confinement_refused_untrusted_configuration_source"
        }
    })
}

async fn terminal_fail(
    service: &DetachedJobService,
    job_id: &meerkat_jobs::JobId,
    write: AttemptWriteAuthority,
    code: &str,
) {
    if let Err(error) = fail_shell_attempt(service, job_id, write, unix_time_ms(), code).await {
        warn!(%job_id, %error, "failed to commit shell admission failure");
    }
}

async fn fail_shell_attempt(
    service: &DetachedJobService,
    job_id: &meerkat_jobs::JobId,
    write: AttemptWriteAuthority,
    observed_at_ms: u64,
    code: &str,
) -> Result<meerkat_jobs::JobSnapshot, DetachedJobError> {
    service
        .fail_attempt(
            job_id,
            write,
            observed_at_ms,
            JobFailureCode::new(code)?,
            None,
        )
        .await
}

fn validate_call_identity(value: &str) -> Result<&str, ShellError> {
    let trimmed = value.trim();
    if trimmed.is_empty() || trimmed.chars().any(char::is_control) {
        return Err(shell_io("shell tool-call identity is invalid"));
    }
    Ok(trimmed)
}

async fn read_stream_with_limit<R>(mut reader: R, max_bytes: usize) -> std::io::Result<Vec<u8>>
where
    R: tokio::io::AsyncRead + Unpin,
{
    let mut buffer = Vec::new();
    let mut chunk = [0u8; 8192];
    loop {
        let read = reader.read(&mut chunk).await?;
        if read == 0 {
            break;
        }
        buffer.extend_from_slice(&chunk[..read]);
        if buffer.len() > max_bytes.saturating_mul(2) {
            let keep_from = buffer.len().saturating_sub(max_bytes);
            buffer.drain(..keep_from);
        }
    }
    Ok(buffer)
}

fn operation_id_for_job(job_id: &JobId) -> OperationId {
    OperationId(uuid::Uuid::new_v5(
        &uuid::Uuid::NAMESPACE_OID,
        format!("meerkat-durable-shell:{}", job_id.as_ref()).as_bytes(),
    ))
}

fn unix_time_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

fn unix_time_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis()
        .try_into()
        .unwrap_or(u64::MAX)
}

fn attempt_lease_expiry_ms(now_ms: u64, timeout_secs: u64) -> u64 {
    let lease_ms = Duration::from_secs(timeout_secs)
        .saturating_add(LEASE_SETTLEMENT_MARGIN)
        .as_millis()
        .try_into()
        .unwrap_or(u64::MAX);
    now_ms.saturating_add(lease_ms)
}

fn lease_heartbeat_interval() -> Duration {
    #[cfg(test)]
    {
        Duration::from_millis(10)
    }
    #[cfg(not(test))]
    {
        Duration::from_secs(10)
    }
}

#[derive(Clone)]
enum AttemptSettlement {
    Cancel,
    Complete {
        result_ref: Option<JobResultRef>,
    },
    Fail {
        code: &'static str,
        detail_ref: Option<JobResultRef>,
    },
}

async fn acknowledge_committed_monitor_cancel(
    service: &DetachedJobService,
    job_id: &meerkat_jobs::JobId,
    write: AttemptWriteAuthority,
    acknowledged_at_ms: u64,
) -> Result<Option<meerkat_jobs::JobSnapshot>, DetachedJobError> {
    let snapshot = service
        .get(job_id)
        .await?
        .ok_or_else(|| DetachedJobError::NotFound(job_id.clone()))?;
    if snapshot.terminal_result == Some(JobTerminalResult::Cancelled) {
        return Ok(Some(snapshot));
    }
    if !snapshot.cancel_requested {
        return Ok(None);
    }
    settle_attempt_after_containment(
        service,
        job_id,
        write,
        acknowledged_at_ms,
        AttemptSettlement::Cancel,
    )
    .await
    .map(Some)
}

async fn settle_attempt_after_containment(
    service: &DetachedJobService,
    job_id: &meerkat_jobs::JobId,
    write: AttemptWriteAuthority,
    settled_at_ms: u64,
    settlement: AttemptSettlement,
) -> Result<meerkat_jobs::JobSnapshot, DetachedJobError> {
    let initial = service
        .get(job_id)
        .await?
        .ok_or_else(|| DetachedJobError::NotFound(job_id.clone()))?;
    ensure_attempt_snapshot_matches(job_id, &initial, &write)?;
    if initial.terminal_result.is_some() {
        return Ok(initial);
    }
    // After process containment, the only legitimate revision writers are:
    // one already-in-flight attempt mutation, one durable cancellation
    // request, one late heartbeat, and delivery acknowledgements for the
    // finite pending outbox. Budget exactly that closed writer set.
    let pending_delivery_writers = initial.outbox.iter().filter(|entry| !entry.applied).count();
    let conflict_budget =
        pending_delivery_writers.saturating_add(ATTEMPT_SETTLEMENT_BASE_CONFLICT_BUDGET);
    let mut conflicts = 0usize;
    loop {
        let current = service
            .get(job_id)
            .await?
            .ok_or_else(|| DetachedJobError::NotFound(job_id.clone()))?;
        ensure_attempt_snapshot_matches(job_id, &current, &write)?;
        if current.terminal_result.is_some() {
            return Ok(current);
        }
        let outcome = match &settlement {
            AttemptSettlement::Cancel => {
                service
                    .acknowledge_cancel(job_id, write.clone(), settled_at_ms)
                    .await
            }
            AttemptSettlement::Complete { result_ref } => {
                service
                    .complete_attempt(job_id, write.clone(), settled_at_ms, result_ref.clone())
                    .await
            }
            AttemptSettlement::Fail { code, detail_ref } => {
                service
                    .fail_attempt(
                        job_id,
                        write.clone(),
                        settled_at_ms,
                        JobFailureCode::new(*code)?,
                        detail_ref.clone(),
                    )
                    .await
            }
        };
        match outcome {
            Err(DetachedJobError::StaleRevision { .. }) if conflicts < conflict_budget => {
                conflicts = conflicts.saturating_add(1);
                tokio::time::sleep(attempt_settlement_backoff(conflicts)).await;
            }
            outcome => return outcome,
        }
    }
}

fn ensure_attempt_snapshot_matches(
    job_id: &meerkat_jobs::JobId,
    snapshot: &meerkat_jobs::JobSnapshot,
    write: &AttemptWriteAuthority,
) -> Result<(), DetachedJobError> {
    if snapshot.current_attempt_id.as_ref() != Some(&write.attempt_id)
        || snapshot.current_fence != write.fence
    {
        return Err(DetachedJobError::StaleAttempt {
            job_id: job_id.clone(),
            attempt_id: write.attempt_id.clone(),
            fence: write.fence,
        });
    }
    Ok(())
}

fn attempt_settlement_backoff(conflicts: usize) -> Duration {
    let shift = conflicts.saturating_sub(1).min(4);
    let millis = 1u64 << shift;
    Duration::from_millis(millis).min(ATTEMPT_SETTLEMENT_MAX_BACKOFF)
}

fn process_containment_retry_backoff(failures: usize) -> Duration {
    let shift = failures.saturating_sub(1).min(4);
    let millis = 100u64.saturating_mul(1u64 << shift);
    Duration::from_millis(millis).min(PROCESS_CONTAINMENT_MAX_BACKOFF)
}

async fn renew_monitor_settlement_lease_bounded(
    service: DetachedJobService,
    job_id: meerkat_jobs::JobId,
    write: AttemptWriteAuthority,
    heartbeat_at_ms: u64,
    lease_expires_at_ms: u64,
) -> Result<(), String> {
    let renewal =
        spawn_attempt_lease_renewal(service, job_id, write, heartbeat_at_ms, lease_expires_at_ms);
    match tokio::time::timeout(MONITOR_SETTLEMENT_STORE_TIMEOUT, renewal).await {
        Ok(Ok(Ok(_))) => Ok(()),
        Ok(Ok(Err(error))) => Err(error.to_string()),
        Ok(Err(error)) => Err(format!("settlement lease task failed: {error}")),
        Err(_) => Err(format!(
            "settlement lease renewal exceeded {} ms",
            MONITOR_SETTLEMENT_STORE_TIMEOUT.as_millis()
        )),
    }
}

fn spawn_attempt_lease_renewal(
    service: DetachedJobService,
    job_id: meerkat_jobs::JobId,
    write: AttemptWriteAuthority,
    heartbeat_at_ms: u64,
    lease_expires_at_ms: u64,
) -> JoinHandle<Result<meerkat_jobs::JobSnapshot, DetachedJobError>> {
    // SQLite-backed DetachedJobStore methods currently perform their
    // rusqlite work synchronously inside the async trait future. Every monitor
    // lease write therefore runs on the blocking pool: a 60-second SQLite busy
    // wait must not pin the monitor control task between cancel/timeout polls.
    let runtime = tokio::runtime::Handle::current();
    tokio::task::spawn_blocking(move || {
        runtime.block_on(service.renew_lease(&job_id, write, heartbeat_at_ms, lease_expires_at_ms))
    })
}

fn shell_io(message: impl Into<String>) -> ShellError {
    ShellError::Io(std::io::Error::other(message.into()))
}

fn shell_job_error(error: DetachedJobError) -> ShellError {
    shell_io(error.to_string())
}

fn shell_ops_error(error: OpsLifecycleError) -> ShellError {
    shell_io(error.to_string())
}

/// Foreground capacity guard. The generated operation registry owns admission.
pub struct SyncSlotGuard {
    ops_registry: Arc<dyn OpsLifecycleRegistry>,
    operation_id: OperationId,
}

impl std::fmt::Debug for SyncSlotGuard {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("SyncSlotGuard")
            .field("operation_id", &self.operation_id)
            .finish_non_exhaustive()
    }
}

impl Drop for SyncSlotGuard {
    fn drop(&mut self) {
        if let Err(error) = self.ops_registry.mark_retired(&self.operation_id) {
            warn!(operation_id = %self.operation_id, %error, "shell sync slot release failed");
        }
    }
}

impl CompletionEnrichmentProvider for JobManager {
    fn enrich(&self, operation_id: &OperationId) -> CompletionEnrichment {
        let canonical = self
            .canonical_job_ops
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let Some(job_id) = canonical
            .iter()
            .find_map(|(job_id, candidate)| (candidate == operation_id).then(|| job_id.clone()))
        else {
            return CompletionEnrichment::Missing;
        };
        drop(canonical);
        let Ok(projections) = self.projections.try_lock() else {
            return CompletionEnrichment::Busy;
        };
        let Some(projection) = projections.get(&job_id) else {
            return CompletionEnrichment::Missing;
        };
        CompletionEnrichment::Found(CompletionEnrichmentData {
            job_id: job_id.to_string(),
            detail: projection.view.status.render_completion_detail(),
        })
    }
}

#[cfg(test)]
#[allow(clippy::panic)]
mod durable_tests {
    use super::*;
    use meerkat_core::AgentToolDispatcher as _;
    use meerkat_core::{BlobRef, BlobStoreError};
    use meerkat_jobs::{
        DetachedJobService, InsertJobOutcome, JobOutboxEntry, SqliteDetachedJobStore, StoredJob,
    };
    use meerkat_store::FsBlobStore;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use tempfile::TempDir;

    #[derive(Debug)]
    struct NoopDeliveryProjector;

    #[async_trait]
    impl ShellJobDeliveryProjector for NoopDeliveryProjector {
        async fn project_job(&self, _job_id: &str) -> Result<(), String> {
            Ok(())
        }
    }

    #[derive(Debug)]
    struct GateDeliveryProjector {
        available: AtomicBool,
    }

    #[async_trait]
    impl ShellJobDeliveryProjector for GateDeliveryProjector {
        async fn project_job(&self, _job_id: &str) -> Result<(), String> {
            self.available
                .load(Ordering::SeqCst)
                .then_some(())
                .ok_or_else(|| "runtime inbox unavailable".to_string())
        }
    }

    #[derive(Debug, Default)]
    struct RecordingDeliveryProjector {
        project_calls: AtomicUsize,
        acknowledge_calls: AtomicUsize,
    }

    #[async_trait]
    impl ShellJobDeliveryProjector for RecordingDeliveryProjector {
        async fn project_job(&self, _job_id: &str) -> Result<(), String> {
            self.project_calls.fetch_add(1, Ordering::SeqCst);
            Ok(())
        }

        async fn acknowledge_applied(&self, _job_id: &str) -> Result<(), String> {
            self.acknowledge_calls.fetch_add(1, Ordering::SeqCst);
            Ok(())
        }
    }

    #[derive(Debug, Default)]
    struct BlockingDeliveryProjector {
        calls: AtomicUsize,
        entered: Notify,
        release: Notify,
    }

    #[async_trait]
    impl ShellJobDeliveryProjector for BlockingDeliveryProjector {
        async fn project_job(&self, _job_id: &str) -> Result<(), String> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            self.entered.notify_one();
            self.release.notified().await;
            Ok(())
        }
    }

    #[derive(Debug)]
    struct PausingHeartbeatStore {
        inner: Arc<SqliteDetachedJobStore>,
        heartbeat_pause_armed: AtomicBool,
        heartbeat_paused_once: AtomicBool,
        reject_cancel_settlement_renewal: AtomicBool,
        cancel_ack_stale_once: AtomicBool,
        cancel_ack_attempts: AtomicUsize,
        terminal_ack_cas_wins_remaining: AtomicUsize,
        terminal_ack_cas_wins: AtomicUsize,
        non_cancel_terminal_pause_armed: AtomicBool,
        non_cancel_terminal_paused_once: AtomicBool,
        cancel_request_pause_armed: AtomicBool,
        cancel_request_paused_once: AtomicBool,
        /// How many times a session's own jobs were listed.
        origin_list_reads: AtomicUsize,
        /// The next listing of a session's own jobs fails.
        fail_next_origin_list: AtomicBool,
        /// The listing of a session's own jobs with this number waits, after
        /// it has read, until it is released: its caller then goes on with
        /// what the store held before the wait. Zero waits at none.
        origin_list_pause_at: AtomicUsize,
        origin_list_paused: Notify,
        origin_list_release: Notify,
        heartbeat_entered: Notify,
        heartbeat_release: Notify,
        non_cancel_terminal_entered: Notify,
        non_cancel_terminal_release: Notify,
        cancel_request_entered: Notify,
        cancel_request_release: Notify,
    }

    impl PausingHeartbeatStore {
        fn open(path: PathBuf) -> Self {
            Self {
                inner: Arc::new(
                    SqliteDetachedJobStore::open(path).expect("open detached job store"),
                ),
                heartbeat_pause_armed: AtomicBool::new(false),
                heartbeat_paused_once: AtomicBool::new(false),
                reject_cancel_settlement_renewal: AtomicBool::new(false),
                cancel_ack_stale_once: AtomicBool::new(false),
                cancel_ack_attempts: AtomicUsize::new(0),
                terminal_ack_cas_wins_remaining: AtomicUsize::new(0),
                terminal_ack_cas_wins: AtomicUsize::new(0),
                non_cancel_terminal_pause_armed: AtomicBool::new(false),
                non_cancel_terminal_paused_once: AtomicBool::new(false),
                cancel_request_pause_armed: AtomicBool::new(false),
                cancel_request_paused_once: AtomicBool::new(false),
                origin_list_reads: AtomicUsize::new(0),
                fail_next_origin_list: AtomicBool::new(false),
                origin_list_pause_at: AtomicUsize::new(0),
                origin_list_paused: Notify::new(),
                origin_list_release: Notify::new(),
                heartbeat_entered: Notify::new(),
                heartbeat_release: Notify::new(),
                non_cancel_terminal_entered: Notify::new(),
                non_cancel_terminal_release: Notify::new(),
                cancel_request_entered: Notify::new(),
                cancel_request_release: Notify::new(),
            }
        }

        fn arm_heartbeat_pause(&self) {
            self.heartbeat_pause_armed.store(true, Ordering::SeqCst);
        }

        fn reject_cancel_settlement_renewal(&self) {
            self.reject_cancel_settlement_renewal
                .store(true, Ordering::SeqCst);
        }

        fn inject_one_cancel_ack_stale_revision(&self) {
            self.cancel_ack_stale_once.store(true, Ordering::SeqCst);
        }

        fn arm_non_cancel_terminal_pause(&self) {
            self.non_cancel_terminal_pause_armed
                .store(true, Ordering::SeqCst);
        }

        fn inject_delivery_ack_cas_wins(&self, count: usize) {
            self.terminal_ack_cas_wins_remaining
                .store(count, Ordering::SeqCst);
        }

        fn arm_cancel_request_pause(&self) {
            self.cancel_request_pause_armed
                .store(true, Ordering::SeqCst);
        }

        /// The `nth` listing of a session's own jobs from now waits, after
        /// it has read, until `origin_list_release` is notified.
        fn pause_after_origin_list(&self, nth: usize) {
            self.origin_list_pause_at.store(
                self.origin_list_reads.load(Ordering::SeqCst) + nth,
                Ordering::SeqCst,
            );
        }
    }

    #[async_trait]
    impl DetachedJobStore for PausingHeartbeatStore {
        async fn insert_deduplicated(
            &self,
            job: StoredJob,
        ) -> Result<InsertJobOutcome, DetachedJobError> {
            self.inner.insert_deduplicated(job).await
        }

        async fn get(
            &self,
            job_id: &meerkat_jobs::JobId,
        ) -> Result<Option<StoredJob>, DetachedJobError> {
            self.inner.get(job_id).await
        }

        async fn compare_and_swap(
            &self,
            expected_revision: u64,
            replacement: StoredJob,
        ) -> Result<StoredJob, DetachedJobError> {
            let current = self.inner.get(&replacement.job_id).await?;
            let is_cancel_request = current.as_ref().is_some_and(|current| {
                !current.machine_state.cancel_requested
                    && replacement.machine_state.cancel_requested
                    && replacement.terminal_result.is_none()
            });
            if is_cancel_request
                && self.cancel_request_pause_armed.load(Ordering::SeqCst)
                && self
                    .cancel_request_paused_once
                    .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
                    .is_ok()
            {
                self.cancel_request_entered.notify_one();
                self.cancel_request_release.notified().await;
            }
            if replacement.terminal_result.is_some()
                && self
                    .terminal_ack_cas_wins_remaining
                    .fetch_update(Ordering::SeqCst, Ordering::SeqCst, |remaining| {
                        remaining.checked_sub(1)
                    })
                    .is_ok()
            {
                let current = current
                    .as_ref()
                    .ok_or_else(|| DetachedJobError::NotFound(replacement.job_id.clone()))?;
                let delivery_sequence = current
                    .outbox
                    .iter()
                    .find(|entry| !entry.applied)
                    .map(|entry| entry.delivery_sequence)
                    .ok_or_else(|| {
                        DetachedJobError::Store(
                            "injected delivery acknowledgement has no pending outbox entry".into(),
                        )
                    })?;
                let applied = DetachedJobService::new(self.inner.clone())
                    .mark_delivery_applied(&replacement.job_id, delivery_sequence)
                    .await?;
                self.terminal_ack_cas_wins.fetch_add(1, Ordering::SeqCst);
                return Err(DetachedJobError::StaleRevision {
                    job_id: replacement.job_id,
                    expected: expected_revision,
                    actual: applied.revision,
                });
            }
            if replacement.terminal_result == Some(JobTerminalResult::Cancelled) {
                self.cancel_ack_attempts.fetch_add(1, Ordering::SeqCst);
                if self.cancel_ack_stale_once.swap(false, Ordering::SeqCst) {
                    return Err(DetachedJobError::StaleRevision {
                        job_id: replacement.job_id,
                        expected: expected_revision,
                        actual: expected_revision.saturating_add(1),
                    });
                }
            }
            if replacement.terminal_result.is_some()
                && replacement.terminal_result != Some(JobTerminalResult::Cancelled)
                && self.non_cancel_terminal_pause_armed.load(Ordering::SeqCst)
                && self
                    .non_cancel_terminal_paused_once
                    .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
                    .is_ok()
            {
                self.non_cancel_terminal_entered.notify_one();
                self.non_cancel_terminal_release.notified().await;
            }
            let is_heartbeat = current.as_ref().is_some_and(|current| {
                current.machine_state.heartbeat_at_ms != replacement.machine_state.heartbeat_at_ms
                    && current.machine_state.cancel_requested
                        == replacement.machine_state.cancel_requested
                    && current.outbox == replacement.outbox
                    && current.terminal_result == replacement.terminal_result
            });
            if is_heartbeat
                && current
                    .as_ref()
                    .is_some_and(|current| current.machine_state.cancel_requested)
                && self.reject_cancel_settlement_renewal.load(Ordering::SeqCst)
            {
                return Err(DetachedJobError::Store(
                    "injected cancellation settlement renewal failure".into(),
                ));
            }
            if is_heartbeat
                && self.heartbeat_pause_armed.load(Ordering::SeqCst)
                && self
                    .heartbeat_paused_once
                    .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
                    .is_ok()
            {
                self.heartbeat_entered.notify_one();
                self.heartbeat_release.notified().await;
            }
            self.inner
                .compare_and_swap(expected_revision, replacement)
                .await
        }

        async fn list_pending_outbox(
            &self,
            limit: usize,
        ) -> Result<Vec<JobOutboxEntry>, DetachedJobError> {
            self.inner.list_pending_outbox(limit).await
        }

        async fn list_for_origin(
            &self,
            realm_id: &str,
            origin_session_id: &SessionId,
            limit: usize,
        ) -> Result<Vec<StoredJob>, DetachedJobError> {
            let read = self.origin_list_reads.fetch_add(1, Ordering::SeqCst) + 1;
            if self.fail_next_origin_list.swap(false, Ordering::SeqCst) {
                return Err(DetachedJobError::Store(
                    "the listing was made to fail".to_string(),
                ));
            }
            let listed = self
                .inner
                .list_for_origin(realm_id, origin_session_id, limit)
                .await;
            if read == self.origin_list_pause_at.load(Ordering::SeqCst) {
                self.origin_list_paused.notify_one();
                self.origin_list_release.notified().await;
            }
            listed
        }

        async fn list_all(&self, limit: usize) -> Result<Vec<StoredJob>, DetachedJobError> {
            self.inner.list_all(limit).await
        }

        async fn count_pending_outbox_jobs(
            &self,
            realm_id: Option<&str>,
        ) -> Result<u64, DetachedJobError> {
            self.inner.count_pending_outbox_jobs(realm_id).await
        }

        async fn list_census_candidates(
            &self,
            realm_id: Option<&str>,
            limit: usize,
        ) -> Result<Vec<StoredJob>, DetachedJobError> {
            self.inner.list_census_candidates(realm_id, limit).await
        }

        fn is_persistent(&self) -> bool {
            true
        }

        fn outbox_commit_signal(&self) -> meerkat_jobs::JobOutboxCommitSignal {
            self.inner.outbox_commit_signal()
        }
    }

    fn durable_fixture_with_store_and_projector(
        temp: &TempDir,
        session_id: SessionId,
        job_store: Arc<dyn DetachedJobStore>,
        delivery_projector: Arc<dyn ShellJobDeliveryProjector>,
    ) -> (
        DurableShellJobRuntime,
        Arc<dyn DetachedJobStore>,
        ShellConfig,
    ) {
        let blob_store: Arc<dyn BlobStore> = Arc::new(FsBlobStore::new(temp.path().join("blobs")));
        durable_fixture_with_stores(temp, session_id, job_store, blob_store, delivery_projector)
    }

    fn durable_fixture_with_stores(
        temp: &TempDir,
        session_id: SessionId,
        job_store: Arc<dyn DetachedJobStore>,
        blob_store: Arc<dyn BlobStore>,
        delivery_projector: Arc<dyn ShellJobDeliveryProjector>,
    ) -> (
        DurableShellJobRuntime,
        Arc<dyn DetachedJobStore>,
        ShellConfig,
    ) {
        let runtime = DurableShellJobRuntime::new(
            "test-realm",
            session_id,
            job_store.clone(),
            blob_store,
            delivery_projector,
        )
        .expect("durable shell runtime");
        let mut config = ShellConfig::with_project_root(temp.path().to_path_buf());
        config.shell = "sh".to_string();
        config.shell_path = Some(PathBuf::from("/bin/sh"));
        (runtime, job_store, config)
    }

    fn durable_fixture_with_projector(
        temp: &TempDir,
        session_id: SessionId,
        delivery_projector: Arc<dyn ShellJobDeliveryProjector>,
    ) -> (
        DurableShellJobRuntime,
        Arc<dyn DetachedJobStore>,
        ShellConfig,
    ) {
        let job_store: Arc<dyn DetachedJobStore> = Arc::new(
            SqliteDetachedJobStore::open(temp.path().join("jobs.db"))
                .expect("open detached job store"),
        );
        durable_fixture_with_store_and_projector(temp, session_id, job_store, delivery_projector)
    }

    fn durable_fixture(
        temp: &TempDir,
        session_id: SessionId,
    ) -> (
        DurableShellJobRuntime,
        Arc<dyn DetachedJobStore>,
        ShellConfig,
    ) {
        durable_fixture_with_projector(temp, session_id, Arc::new(NoopDeliveryProjector))
    }

    /// The fixture's file store held to the base64 blob contract.
    ///
    /// A payload that is not base64 is refused at write, as a gateway's base64
    /// adapter refuses it, so a shell write of literal JSON fails here exactly
    /// as it fails in a gateway. Reads return what the file store holds, so
    /// records planted there keep their stored form.
    struct StrictBase64BlobStore {
        inner: FsBlobStore,
    }

    #[async_trait]
    impl BlobStore for StrictBase64BlobStore {
        async fn put_image(&self, media_type: &str, data: &str) -> Result<BlobRef, BlobStoreError> {
            base64::engine::general_purpose::STANDARD
                .decode(data.as_bytes())
                .map_err(|error| {
                    BlobStoreError::WriteFailed(format!("invalid blob base64: {error}"))
                })?;
            self.inner.put_image(media_type, data).await
        }

        async fn get(&self, blob_id: &BlobId) -> Result<BlobPayload, BlobStoreError> {
            self.inner.get(blob_id).await
        }

        async fn delete(&self, blob_id: &BlobId) -> Result<(), BlobStoreError> {
            self.inner.delete(blob_id).await
        }

        fn is_persistent(&self) -> bool {
            true
        }
    }

    /// [`durable_fixture`] over [`StrictBase64BlobStore`]. Calling it again
    /// for the same directory reopens the same job and blob stores.
    fn strict_durable_fixture(
        temp: &TempDir,
        session_id: SessionId,
    ) -> (
        DurableShellJobRuntime,
        Arc<dyn DetachedJobStore>,
        ShellConfig,
    ) {
        let job_store: Arc<dyn DetachedJobStore> = Arc::new(
            SqliteDetachedJobStore::open(temp.path().join("jobs.db"))
                .expect("open detached job store"),
        );
        let blob_store: Arc<dyn BlobStore> = Arc::new(StrictBase64BlobStore {
            inner: FsBlobStore::new(temp.path().join("blobs")),
        });
        durable_fixture_with_stores(
            temp,
            session_id,
            job_store,
            blob_store,
            Arc::new(NoopDeliveryProjector),
        )
    }

    /// The stored form of a planted shell artifact.
    #[derive(Debug, Clone, Copy)]
    enum PlantedEncoding {
        /// The literal JSON object that shells wrote before artifacts were
        /// base64 encoded.
        LegacyLiteral,
        /// The base64 of the JSON bytes, as shells write now.
        Base64,
    }

    /// Plant a shell artifact straight into the fixture's file store.
    ///
    /// The file store keeps either form verbatim, the way an earlier shell or
    /// this one left it.
    async fn plant_shell_artifact<T: Serialize>(
        temp: &TempDir,
        media_type: &str,
        record: &T,
        encoding: PlantedEncoding,
    ) -> BlobRef {
        let data = match encoding {
            PlantedEncoding::LegacyLiteral => {
                serde_json::to_string(record).expect("encode literal shell artifact")
            }
            PlantedEncoding::Base64 => {
                encode_shell_artifact(record).expect("encode base64 shell artifact")
            }
        };
        FsBlobStore::new(temp.path().join("blobs"))
            .put_artifact(media_type, &data)
            .await
            .expect("plant shell artifact")
    }

    /// The runner specification a detached shell call of `command` records.
    async fn shell_call_runner_spec(
        config: &ShellConfig,
        command: &str,
    ) -> ShellRunnerSpecification {
        let resolved_dir = config
            .default_working_dir_async()
            .await
            .expect("working dir");
        let placement = config
            .execution_placement_for_working_dir_async(&resolved_dir)
            .await
            .expect("placement");
        ShellRunnerSpecification {
            command: command.to_string(),
            working_dir: resolved_dir.display().to_string(),
            placement,
            timeout_secs: 5,
            stdin: None,
            monitor: None,
            secret_slots: BTreeSet::new(),
        }
    }

    /// The job a detached shell call submits, addressed by `spec_blob`.
    fn shell_call_job_spec(
        session_id: &SessionId,
        tool_call_id: &str,
        spec_blob: &BlobRef,
    ) -> JobSpec {
        JobSpec::new(
            "test-realm",
            session_id.clone(),
            ExecutionIntentId::from_string(format!("shell-call:{tool_call_id}")).expect("intent"),
            InteractionLineageId::from_string(format!("shell-session:{session_id}"))
                .expect("lineage"),
            ToolIdentity::new("shell", "v1").expect("tool"),
            RunnerIdentity::new("meerkat.shell", "v1").expect("runner"),
            RestartClass::NonResumable,
            CanonicalArgumentsHash::new(spec_blob.blob_id.to_string()).expect("hash"),
            JobSubmissionKey::new(format!("shell:{session_id}:{tool_call_id}"))
                .expect("submission key"),
        )
        .with_runner_specification_ref(
            RunnerSpecificationRef::new(spec_blob.blob_id.to_string()).expect("runner ref"),
        )
    }

    fn shell_artifact_payload(media_type: &str, data: String) -> BlobPayload {
        BlobPayload {
            blob_id: BlobId::new("sha256:planted"),
            media_type: media_type.to_string(),
            data,
        }
    }

    /// The JSON text of a shell artifact this shell wrote, which it stores as
    /// base64.
    fn written_shell_artifact_json(payload: &BlobPayload) -> String {
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(payload.data.as_bytes())
            .expect("shell artifacts are written as base64");
        String::from_utf8(bytes).expect("shell artifact JSON is UTF-8")
    }

    /// What a monitor's stderr cut rests on: the limited reader keeps the
    /// whole stream while it is shorter than the limit, and never fewer
    /// bytes than the limit once it has dropped any.
    #[tokio::test]
    async fn the_limited_reader_keeps_a_whole_stream_shorter_than_its_limit() {
        let stream: Vec<u8> = (0..40_000u32)
            .map(|index| u8::try_from(index % 251).expect("under 251"))
            .collect();
        for (length, limit) in [
            (0, 64),
            (63, 64),
            (64, 64),
            (128, 64),
            (129, 64),
            (300, 64),
            (20_000, 6_000),
            (40_000, 6_000),
            (40_000, 8_192),
        ] {
            let kept = read_stream_with_limit(&stream[..length], limit)
                .await
                .expect("an in-memory stream reads");
            assert!(
                stream[..length].ends_with(&kept),
                "{length} bytes under limit {limit}: the kept bytes are the stream's end"
            );
            if kept.len() < limit {
                assert_eq!(
                    kept.len(),
                    length,
                    "{length} bytes under limit {limit}: fewer kept bytes than the limit are the whole stream"
                );
            }
            if kept.len() < length {
                assert!(
                    kept.len() >= limit,
                    "{length} bytes under limit {limit}: a reader that dropped bytes kept at least the limit"
                );
            }
        }
    }

    fn sample_result() -> ShellResultRecord {
        ShellResultRecord {
            exit_code: Some(0),
            stdout: "out {\"x\":1}".to_string(),
            stderr: "err".to_string(),
            duration_secs: 0.5,
        }
    }

    #[test]
    fn shell_artifacts_are_base64_of_their_exact_json_and_decode_back() {
        let record = sample_result();
        let encoded = encode_shell_artifact(&record).expect("encode");
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(encoded.as_bytes())
            .expect("the payload is strict base64");
        assert_eq!(bytes, serde_json::to_vec(&record).expect("json"));
        let decoded: ShellResultRecord = decode_shell_artifact(
            &shell_artifact_payload(SHELL_RESULT_MEDIA_TYPE, encoded),
            SHELL_RESULT_MEDIA_TYPE,
        )
        .expect("decode");
        assert_eq!(
            serde_json::to_vec(&decoded).expect("json"),
            serde_json::to_vec(&record).expect("json")
        );
    }

    #[test]
    fn legacy_literal_shell_artifacts_still_decode() {
        let record = sample_result();
        let literal = serde_json::to_string(&record).expect("json");
        let decoded: ShellResultRecord = decode_shell_artifact(
            &shell_artifact_payload(SHELL_RESULT_MEDIA_TYPE, literal),
            SHELL_RESULT_MEDIA_TYPE,
        )
        .expect("legacy literal decodes");
        assert_eq!(decoded.stdout, record.stdout);
        assert_eq!(decoded.exit_code, record.exit_code);
    }

    #[test]
    fn shell_artifact_decoding_requires_the_exact_shell_media_type() {
        let encoded = encode_shell_artifact(&sample_result()).expect("encode");
        for media_type in [SHELL_RUNNER_MEDIA_TYPE, "application/json", "text/plain"] {
            let error = decode_shell_artifact::<ShellResultRecord>(
                &shell_artifact_payload(media_type, encoded.clone()),
                SHELL_RESULT_MEDIA_TYPE,
            )
            .expect_err("another media type is refused");
            assert!(error.contains("media type"), "{error}");
        }
    }

    #[test]
    fn a_malformed_selected_shell_artifact_form_is_never_retried_as_the_other() {
        let decode = |data: String| {
            decode_shell_artifact::<ShellResultRecord>(
                &shell_artifact_payload(SHELL_RESULT_MEDIA_TYPE, data),
                SHELL_RESULT_MEDIA_TYPE,
            )
        };
        // A leading brace selects the literal form; broken JSON is an error,
        // not a base64 attempt.
        let error = decode("{\"exit_code\":".to_string()).expect_err("broken literal");
        assert!(!error.contains("base64"), "{error}");
        // Anything else must be strict base64; broken base64 is an error,
        // not a JSON attempt.
        let error = decode("not base64!".to_string()).expect_err("broken base64");
        assert!(error.contains("invalid base64"), "{error}");
        // Valid base64 of something that is not the record is an error too.
        let error = decode(base64::engine::general_purpose::STANDARD.encode(b"\"not a record\""))
            .expect_err("base64 of another shape");
        assert!(!error.contains("invalid base64"), "{error}");
    }

    #[test]
    fn durable_spawn_code_preserves_only_exact_confinement_refusals() {
        use meerkat_core::confinement::ConfinementRefusal;

        for (refusal, code) in [
            (
                ConfinementRefusal::InvalidRequirement,
                "confinement_refused_invalid_requirement",
            ),
            (
                ConfinementRefusal::InvalidLaunch,
                "confinement_refused_invalid_launch",
            ),
            (
                ConfinementRefusal::UnsupportedRequirement,
                "confinement_refused_unsupported_requirement",
            ),
            (
                ConfinementRefusal::BackendUnavailable,
                "confinement_refused_backend_unavailable",
            ),
            (
                ConfinementRefusal::PreparationFailed,
                "confinement_refused_preparation_failed",
            ),
            (
                ConfinementRefusal::UntrustedConfigurationSource,
                "confinement_refused_untrusted_configuration_source",
            ),
        ] {
            assert_eq!(
                confinement_spawn_failure_code(&std::io::Error::other(refusal)),
                Some(code)
            );
            assert!(JobFailureCode::new(code).is_ok());
        }
        for error in [
            std::io::Error::new(std::io::ErrorKind::PermissionDenied, "ordinary IO"),
            std::io::Error::other(ConfinementRefusal::BackendUnavailable.to_string()),
            std::io::Error::other(std::io::Error::other(
                ConfinementRefusal::BackendUnavailable,
            )),
            std::io::Error::other(super::super::ProcessCustodyError::InvalidScope(
                "scope".into(),
            )),
        ] {
            assert_eq!(confinement_spawn_failure_code(&error), None);
        }
    }

    #[cfg(unix)]
    fn configure_spawn_failure(config: &mut ShellConfig, temp: &TempDir, confinement: bool) {
        use meerkat_core::confinement::{
            ConfinementSpec, FilesystemAccess, IpNetworkAccess, PlatformBaseline,
        };
        use std::os::unix::fs::PermissionsExt;

        if confinement {
            config.confinement = super::super::config::ShellConfinement::Required {
                requirement: ConfinementSpec {
                    baseline: PlatformBaseline::CommandRuntimeV1,
                    read: FilesystemAccess::Unrestricted,
                    write: FilesystemAccess::Unrestricted,
                    deny_read: vec![],
                    deny_write: vec![],
                    network: IpNetworkAccess::Denied,
                    unix_connect: vec![],
                    require_descendant_termination: true,
                }
                .try_into()
                .expect("valid requirement with unsupported descendant guarantee"),
            };
        } else {
            // Resolution accepts this existing path; actual spawn produces
            // ordinary permission IO before any target body can run.
            let shell = temp.path().join("non-executable-shell");
            std::fs::write(&shell, "not executable").expect("fixture shell");
            std::fs::set_permissions(&shell, std::fs::Permissions::from_mode(0o600))
                .expect("remove execute permission");
            config.shell_path = Some(shell);
        }
    }

    #[cfg(unix)]
    fn assert_failed_spawn_snapshot(
        snapshot: &meerkat_jobs::JobSnapshot,
        code: &str,
        attempts: u64,
    ) {
        let terminal = JobTerminalResult::Failed {
            code: JobFailureCode::new(code).expect("bounded code"),
            detail_ref: None,
        };
        assert_eq!(snapshot.phase, JobPhase::Failed);
        assert_eq!(snapshot.attempt_count, attempts);
        assert_eq!(snapshot.terminal_result.as_ref(), Some(&terminal));
        let terminal_entries = snapshot
            .outbox
            .iter()
            .filter_map(|entry| match &entry.payload {
                meerkat_jobs::JobOutboxPayload::Terminal(value) => Some(value),
                meerkat_jobs::JobOutboxPayload::Notification(_) => None,
            })
            .collect::<Vec<_>>();
        assert_eq!(terminal_entries, vec![&terminal]);
    }

    #[cfg(unix)]
    async fn assert_separate_trusted_job_completes(manager: &JobManager) {
        // The caller explicitly constructed a new TrustedHost manager. This
        // is unrelated permitted work, never a fallback for the refused job.
        let job = manager
            .spawn_job_for_call("printf permitted", None, 5, "separate-permitted-work")
            .await
            .expect("permitted new job");
        let completed = tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                let status = manager
                    .get_status(&job)
                    .await
                    .expect("status")
                    .expect("job");
                if !matches!(status.status, JobStatus::Queued | JobStatus::Running { .. }) {
                    break status;
                }
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("permitted job completion");
        assert!(
            matches!(completed.status, JobStatus::Completed { stdout, .. } if stdout == "permitted")
        );
    }

    #[tokio::test]
    #[cfg(unix)]
    async fn durable_spawn_refusal_and_io_remain_distinct_after_sqlite_reopen() {
        use crate::builtin::BuiltinToolError;
        use meerkat_core::confinement::ConfinementRefusal;

        for monitor in [false, true] {
            for confinement in [true, false] {
                let temp = TempDir::new().expect("tempdir");
                let session = SessionId::new();
                let (runtime, store, mut config) = durable_fixture(&temp, session.clone());
                configure_spawn_failure(&mut config, &temp, confinement);
                let registry: Arc<dyn OpsLifecycleRegistry> =
                    Arc::new(RuntimeOpsLifecycleRegistry::new());
                let manager = JobManager::new(config)
                    .bind_canonical_async_ops(session.clone(), registry.clone())
                    .with_durable_job_runtime(runtime);
                let command = "printf entered > must-not-enter";
                let error = if monitor {
                    manager
                        .spawn_monitor_for_call(
                            command,
                            None,
                            5,
                            "refused-call",
                            MonitorStartOptions::default(),
                        )
                        .await
                } else {
                    manager
                        .spawn_job_for_call(command, None, 5, "refused-call")
                        .await
                }
                .expect_err("launch must refuse before target entry");
                if confinement {
                    assert!(matches!(
                        BuiltinToolError::from(error),
                        BuiltinToolError::ConfinementRefused {
                            refusal: ConfinementRefusal::UnsupportedRequirement,
                        }
                    ));
                } else {
                    assert!(matches!(
                        BuiltinToolError::from(error),
                        BuiltinToolError::ExecutionFailed(_)
                    ));
                }
                let code = if confinement {
                    "confinement_refused_unsupported_requirement"
                } else {
                    "shell_spawn_failed"
                };
                let jobs = store
                    .list_for_origin("test-realm", &session, 10)
                    .await
                    .expect("stored jobs");
                assert_eq!(jobs.len(), 1);
                let id = jobs[0].job_id.clone();
                let public_id = JobId::from_string(id.as_str());
                let service = DetachedJobService::new(store.clone());
                let before = service.get(&id).await.expect("snapshot").expect("job");
                assert_failed_spawn_snapshot(&before, code, 1);
                assert!(!temp.path().join("must-not-enter").exists());
                assert!(manager.active_attempts.lock().await.is_empty());
                if confinement {
                    let operation = registry
                        .snapshot(&operation_id_for_job(&public_id))
                        .expect("operation snapshot")
                        .expect("operation");
                    assert_eq!(
                        operation.terminal_outcome,
                        Some(
                            meerkat_core::ops_lifecycle::OperationTerminalOutcome::Failed {
                                error: code.into()
                            }
                        )
                    );
                }
                // Every SQLite owner is dropped before opening a new store.
                drop(service);
                drop(manager);
                drop(store);
                drop(registry);
                let (runtime, reopened_store, config) = durable_fixture(&temp, session.clone());
                assert!(matches!(
                    config.confinement,
                    super::super::config::ShellConfinement::TrustedHost
                ));
                let reopened = JobManager::new(config)
                    .bind_canonical_async_ops(session, Arc::new(RuntimeOpsLifecycleRegistry::new()))
                    .with_durable_job_runtime(runtime);
                let status = reopened
                    .get_status(&public_id)
                    .await
                    .expect("reopen status")
                    .expect("job");
                assert!(matches!(status.status, JobStatus::Failed { error, .. } if error == code));
                assert_separate_trusted_job_completes(&reopened).await;
                let after = DetachedJobService::new(reopened_store)
                    .get(&id)
                    .await
                    .expect("retained snapshot")
                    .expect("job");
                assert_failed_spawn_snapshot(&after, code, 1);
                assert_eq!(after.current_attempt_id, before.current_attempt_id);
                assert_eq!(after.current_fence, before.current_fence);
                assert!(
                    !temp.path().join("must-not-enter").exists(),
                    "terminal refused work must not restart"
                );
            }
        }
    }

    #[tokio::test]
    #[cfg(unix)]
    async fn recovered_monitor_spawn_refusal_is_durable_without_another_retry() {
        for encoding in [PlantedEncoding::LegacyLiteral, PlantedEncoding::Base64] {
            recovered_monitor_spawn_refusal_case(encoding).await;
        }
    }

    /// One refused monitor recovery over the strict store, whose runner
    /// specification was recorded in `encoding`.
    #[cfg(unix)]
    async fn recovered_monitor_spawn_refusal_case(encoding: PlantedEncoding) {
        use crate::builtin::BuiltinToolError;
        use meerkat_core::confinement::ConfinementRefusal;

        for confinement in [true, false] {
            let temp = TempDir::new().expect("tempdir");
            let session = SessionId::new();
            let (runtime, store, mut config) = strict_durable_fixture(&temp, session.clone());
            let service = DetachedJobService::new(store.clone());
            let entry_marker = temp.path().join("recovered-must-not-enter");
            let spec_blob = plant_shell_artifact(
                &temp,
                SHELL_RUNNER_MEDIA_TYPE,
                &test_monitor_runner_spec("printf entered > recovered-must-not-enter"),
                encoding,
            )
            .await;
            let receipt = service
                .submit(test_monitor_job_spec_for_blob(
                    session.clone(),
                    "recover-refused",
                    &spec_blob,
                ))
                .await
                .expect("submit");
            let first = service
                .claim_attempt(
                    &receipt.job_id,
                    AttemptClaim::new(
                        WorkerId::new("before-loss").expect("worker"),
                        1,
                        2,
                        RunnerHandleRef::new("lost-monitor").expect("handle"),
                    ),
                )
                .await
                .expect("first claim");
            service
                .record_checkpoint(
                    &receipt.job_id,
                    (&first).into(),
                    meerkat_jobs::CheckpointRef::new("retained-checkpoint").expect("checkpoint"),
                    2,
                )
                .await
                .expect("checkpoint");
            configure_spawn_failure(&mut config, &temp, confinement);
            let manager = JobManager::new(config)
                .bind_canonical_async_ops(
                    session.clone(),
                    Arc::new(RuntimeOpsLifecycleRegistry::new()),
                )
                .with_durable_job_runtime(runtime);
            let error = manager
                .ensure_recovered()
                .await
                .expect_err("recovered launch must fail before entry");
            assert!(
                !entry_marker.exists(),
                "refused recovery must not enter the target"
            );
            if confinement {
                assert!(matches!(
                    BuiltinToolError::from(error),
                    BuiltinToolError::ConfinementRefused {
                        refusal: ConfinementRefusal::UnsupportedRequirement,
                    }
                ));
            } else {
                assert!(matches!(
                    BuiltinToolError::from(error),
                    BuiltinToolError::ExecutionFailed(_)
                ));
            }
            let code = if confinement {
                "confinement_refused_unsupported_requirement"
            } else {
                "monitor_recovery_spawn_failed"
            };
            let before = service
                .get(&receipt.job_id)
                .await
                .expect("snapshot")
                .expect("job");
            assert_failed_spawn_snapshot(&before, code, 2);
            assert_ne!(before.current_attempt_id.as_ref(), Some(&first.attempt_id));
            assert_eq!(before.current_fence.get(), first.fence.get() + 1);
            assert_eq!(
                before
                    .checkpoint_ref
                    .as_ref()
                    .map(meerkat_jobs::CheckpointRef::as_str),
                Some("retained-checkpoint")
            );
            assert!(manager.active_attempts.lock().await.is_empty());
            drop(service);
            drop(manager);
            drop(store);
            let (runtime, reopened_store, config) = strict_durable_fixture(&temp, session.clone());
            let reopened = JobManager::new(config)
                .bind_canonical_async_ops(session, Arc::new(RuntimeOpsLifecycleRegistry::new()))
                .with_durable_job_runtime(runtime);
            let public_id = JobId::from_string(receipt.job_id.as_str());
            let status = reopened
                .get_status(&public_id)
                .await
                .expect("reopen status")
                .expect("job");
            assert!(matches!(status.status, JobStatus::Failed { error, .. } if error == code));
            assert_separate_trusted_job_completes(&reopened).await;
            let after = DetachedJobService::new(reopened_store)
                .get(&receipt.job_id)
                .await
                .expect("retained snapshot")
                .expect("job");
            assert_failed_spawn_snapshot(&after, code, 2);
            assert_eq!(after.current_attempt_id, before.current_attempt_id);
            assert_eq!(after.current_fence, before.current_fence);
            assert_eq!(after.checkpoint_ref, before.checkpoint_ref);
            assert!(
                !entry_marker.exists(),
                "reopen and permitted work must not restart refused recovery"
            );
        }
    }

    fn test_job_spec(session_id: SessionId) -> JobSpec {
        JobSpec::new(
            "test-realm",
            session_id,
            ExecutionIntentId::from_string("recovery-intent").expect("intent"),
            InteractionLineageId::from_string("recovery-lineage").expect("lineage"),
            ToolIdentity::new("shell", "v1").expect("tool"),
            RunnerIdentity::new("meerkat.shell", "v1").expect("runner"),
            RestartClass::NonResumable,
            CanonicalArgumentsHash::new("sha256:test").expect("hash"),
            JobSubmissionKey::new("recovery-submission").expect("submission"),
        )
        .with_runner_specification_ref(
            RunnerSpecificationRef::new("sha256:runner").expect("runner ref"),
        )
    }

    async fn test_monitor_job_spec(
        runtime: &DurableShellJobRuntime,
        session_id: SessionId,
        submission_key: &str,
    ) -> JobSpec {
        test_monitor_job_spec_with_command(runtime, session_id, submission_key, "true").await
    }

    async fn test_monitor_job_spec_with_command(
        runtime: &DurableShellJobRuntime,
        session_id: SessionId,
        submission_key: &str,
        command: &str,
    ) -> JobSpec {
        let encoded = serde_json::to_string(&test_monitor_runner_spec(command))
            .expect("encode runner specification");
        let blob = runtime
            .blob_store
            .put_artifact(SHELL_RUNNER_MEDIA_TYPE, &encoded)
            .await
            .expect("persist runner specification");
        test_monitor_job_spec_for_blob(session_id, submission_key, &blob)
    }

    fn test_monitor_runner_spec(command: &str) -> ShellRunnerSpecification {
        ShellRunnerSpecification {
            command: command.to_string(),
            working_dir: ".".to_string(),
            placement: ExecutionPlacement::new(
                None::<String>,
                None::<PathBuf>,
                std::iter::empty::<PathBuf>(),
                None::<String>,
            )
            .expect("placement"),
            timeout_secs: 5,
            stdin: None,
            monitor: Some(MonitorRunnerSpecification {
                protocol: MonitorOutputProtocol::FramedJsonl,
                limits: MonitorProtocolLimits::default(),
                delivery: meerkat_jobs::JobDeliveryKind::Record,
            }),
            secret_slots: BTreeSet::new(),
        }
    }

    fn test_monitor_job_spec_for_blob(
        session_id: SessionId,
        submission_key: &str,
        blob: &BlobRef,
    ) -> JobSpec {
        JobSpec::new(
            "test-realm",
            session_id,
            ExecutionIntentId::from_string(format!("intent:{submission_key}")).expect("intent"),
            InteractionLineageId::from_string(format!("lineage:{submission_key}"))
                .expect("lineage"),
            ToolIdentity::new("monitor_start", "v1").expect("tool"),
            RunnerIdentity::new("meerkat.monitor_script", "v1").expect("runner"),
            RestartClass::CheckpointResumable,
            CanonicalArgumentsHash::new(blob.blob_id.to_string()).expect("hash"),
            JobSubmissionKey::new(submission_key).expect("submission key"),
        )
        .with_runner_specification_ref(
            RunnerSpecificationRef::new(blob.blob_id.to_string()).expect("runner ref"),
        )
    }

    #[tokio::test]
    async fn reopen_classifies_loss_without_advancing_attempt_or_fence() {
        let temp = TempDir::new().expect("tempdir");
        let session_id = SessionId::new();
        let (runtime, job_store, config) = durable_fixture(&temp, session_id.clone());
        let service = DetachedJobService::new(job_store);
        let receipt = service
            .submit(test_job_spec(session_id))
            .await
            .expect("submit");
        let claimed = service
            .claim_attempt(
                &receipt.job_id,
                AttemptClaim::new(
                    WorkerId::new("worker-before-crash").expect("worker"),
                    10,
                    10_000,
                    RunnerHandleRef::new("pid-before-crash").expect("handle"),
                ),
            )
            .await
            .expect("claim");

        let manager = JobManager::new(config).with_durable_job_runtime(runtime);
        manager.ensure_recovered().await.expect("recover");

        let reopened = service
            .get(&receipt.job_id)
            .await
            .expect("read")
            .expect("job");
        assert_eq!(reopened.phase, JobPhase::WorkerLost);
        assert_eq!(reopened.attempt_count, 1);
        assert_eq!(
            reopened.current_attempt_id.as_ref(),
            Some(&claimed.attempt_id)
        );
        assert_eq!(reopened.current_fence, claimed.fence);
        assert_eq!(
            reopened.runner_handle.as_ref().map(RunnerHandleRef::as_str),
            Some("pid-before-crash")
        );
    }

    #[tokio::test]
    async fn early_reopen_does_not_permanently_suppress_later_loss_recovery() {
        let temp = TempDir::new().expect("tempdir");
        let session_id = SessionId::new();
        let (runtime, job_store, config) = durable_fixture(&temp, session_id.clone());
        let service = DetachedJobService::new(job_store);
        let receipt = service
            .submit(test_job_spec(session_id))
            .await
            .expect("submit");
        let claimed_at_ms = unix_time_ms();
        let lease_expires_at_ms = claimed_at_ms + 5_000;
        let claimed = service
            .claim_attempt(
                &receipt.job_id,
                AttemptClaim::new(
                    WorkerId::new("worker-before-early-reopen").expect("worker"),
                    claimed_at_ms,
                    lease_expires_at_ms,
                    RunnerHandleRef::new("pid-before-early-reopen").expect("handle"),
                ),
            )
            .await
            .expect("claim");
        let manager = JobManager::new(config).with_durable_job_runtime(runtime);

        manager.ensure_recovered().await.expect("early reopen");
        assert_eq!(
            service
                .get(&receipt.job_id)
                .await
                .expect("read")
                .expect("job")
                .phase,
            JobPhase::Running
        );
        tokio::time::sleep(Duration::from_millis(
            lease_expires_at_ms
                .saturating_sub(unix_time_ms())
                .saturating_add(25),
        ))
        .await;
        manager
            .ensure_recovered()
            .await
            .expect("later reconciliation");

        let recovered = service
            .get(&receipt.job_id)
            .await
            .expect("read")
            .expect("job");
        assert_eq!(recovered.phase, JobPhase::WorkerLost);
        assert_eq!(recovered.attempt_count, 1);
        assert_eq!(
            recovered.current_attempt_id.as_ref(),
            Some(&claimed.attempt_id)
        );
        assert_eq!(recovered.current_fence, claimed.fence);
    }

    /// The dispatcher a session's tools are served by, over this durable
    /// shell. The agent loop calls its `poll_external_updates` before every
    /// model call of a run; the rows below call nothing else on it, so no
    /// shell job tool runs.
    fn session_dispatcher(
        temp: &TempDir,
        session_id: &SessionId,
        registry: Arc<RuntimeOpsLifecycleRegistry>,
        runtime: DurableShellJobRuntime,
        config: ShellConfig,
    ) -> crate::builtin::CompositeDispatcher {
        session_dispatcher_with(
            temp,
            session_id,
            registry,
            runtime,
            config,
            &crate::builtin::BuiltinToolConfig::default(),
        )
    }

    /// [`session_dispatcher`] under the tool policy `tools`.
    fn session_dispatcher_with(
        temp: &TempDir,
        session_id: &SessionId,
        registry: Arc<RuntimeOpsLifecycleRegistry>,
        runtime: DurableShellJobRuntime,
        config: ShellConfig,
        tools: &crate::builtin::BuiltinToolConfig,
    ) -> crate::builtin::CompositeDispatcher {
        let dispatcher =
            dispatcher_no_agent_took_yet(temp, session_id, registry, runtime, config, tools);
        // An agent's build takes the dispatcher's completion enrichment when
        // it wires the agent's completion feed; from then on the agent's
        // boundaries poll it.
        let _ = dispatcher.completion_enrichment();
        dispatcher
    }

    /// The dispatcher as an agent's build holds it before it wires the
    /// agent's completion feed: bound to the session and its registry, with
    /// its completion enrichment not yet taken.
    fn dispatcher_no_agent_took_yet(
        temp: &TempDir,
        session_id: &SessionId,
        registry: Arc<RuntimeOpsLifecycleRegistry>,
        runtime: DurableShellJobRuntime,
        mut config: ShellConfig,
        tools: &crate::builtin::BuiltinToolConfig,
    ) -> crate::builtin::CompositeDispatcher {
        config.enabled = true;
        crate::builtin::CompositeDispatcher::new_with_ops_lifecycle_and_durable_shell(
            Arc::new(crate::builtin::MemoryTaskStore::new()),
            tools,
            Some(temp.path().to_path_buf()),
            Some(config),
            None,
            Some(session_id.to_string()),
            Some(registry),
            Some(runtime),
        )
        .expect("composite dispatcher")
    }

    /// A shell job of the session that a worker of an earlier host claimed
    /// under a lease ending at `lease_expires_at_ms`. Nothing runs it.
    async fn job_an_earlier_host_left_running(
        service: &DetachedJobService,
        session_id: SessionId,
        claimed_at_ms: u64,
        lease_expires_at_ms: u64,
    ) -> meerkat_jobs::JobId {
        let receipt = service
            .submit(test_job_spec(session_id))
            .await
            .expect("submit");
        service
            .claim_attempt(
                &receipt.job_id,
                AttemptClaim::new(
                    WorkerId::new("worker-of-an-earlier-host").expect("worker"),
                    claimed_at_ms,
                    lease_expires_at_ms,
                    RunnerHandleRef::new("pid-of-an-earlier-host").expect("handle"),
                ),
            )
            .await
            .expect("claim");
        receipt.job_id
    }

    async fn phase_of(service: &DetachedJobService, job_id: &meerkat_jobs::JobId) -> JobPhase {
        service.get(job_id).await.expect("read").expect("job").phase
    }

    /// A session whose host died while its shell job ran, resumed on a new
    /// host, running a turn that calls no shell job tool: the first model
    /// call of that run finds the job lost and its end is in the session's
    /// completion feed, where the ordinary notice is made from. Once: later
    /// model calls, and a later host with the session's registry, add
    /// nothing.
    #[tokio::test]
    async fn a_model_call_boundary_tells_the_job_an_earlier_host_left_running() {
        let temp = TempDir::new().expect("tempdir");
        let session_id = SessionId::new();
        let (runtime, job_store, config) = durable_fixture(&temp, session_id.clone());
        let service = DetachedJobService::new(job_store);
        let job_id =
            job_an_earlier_host_left_running(&service, session_id.clone(), 10, 10_000).await;
        let registry = Arc::new(RuntimeOpsLifecycleRegistry::new());
        let feed = registry.completion_feed_handle();
        let dispatcher = session_dispatcher(
            &temp,
            &session_id,
            registry.clone(),
            runtime.clone(),
            config.clone(),
        );

        dispatcher.poll_external_updates().await;

        assert_eq!(
            phase_of(&service, &job_id).await,
            JobPhase::WorkerLost,
            "the model call of a run that calls no shell job tool finds the lost job"
        );
        let told = feed.list_since(0).entries;
        assert_eq!(told.len(), 1, "the job's end is in the feed once: {told:?}");
        assert_eq!(
            told[0].operation_id,
            operation_id_for_job(&JobId::from_string(job_id.as_str()))
        );

        // Later model calls of this run and of later runs.
        dispatcher.poll_external_updates().await;
        dispatcher.poll_external_updates().await;
        // A later host that serves the session again, with its registry.
        let later_host = session_dispatcher(&temp, &session_id, registry.clone(), runtime, config);
        later_host.poll_external_updates().await;
        later_host.poll_external_updates().await;

        assert_eq!(feed.list_since(0).entries.len(), 1, "the end is told once");
        assert_eq!(phase_of(&service, &job_id).await, JobPhase::WorkerLost);
    }

    /// A shell job of the session that ran and ended, under its own
    /// submission key. No registry was told of it.
    async fn job_that_ended(
        service: &DetachedJobService,
        session_id: SessionId,
        submission_key: &str,
    ) -> meerkat_jobs::JobId {
        let mut spec = test_job_spec(session_id);
        spec.submission_key = JobSubmissionKey::new(submission_key).expect("submission");
        let receipt = service.submit(spec).await.expect("submit");
        let claim = service
            .claim_attempt(
                &receipt.job_id,
                AttemptClaim::new(
                    WorkerId::new("worker-that-ended-the-job").expect("worker"),
                    1,
                    60_000,
                    RunnerHandleRef::new("pid-that-ended-the-job").expect("handle"),
                ),
            )
            .await
            .expect("claim");
        service
            .complete_attempt(
                &receipt.job_id,
                AttemptWriteAuthority::from(&claim),
                2,
                None,
            )
            .await
            .expect("the job ends");
        receipt.job_id
    }

    /// The told-again rule where a model call starts the shell's recovery
    /// pass. The session's store holds three shell jobs: one whose end a
    /// completed run of the agent took (the job's record holds that), one
    /// that ended and that no run took, and one an earlier host left
    /// running. The registration's registry holds none of them. A model
    /// call of a run that calls no shell job tool finds the lost job, and
    /// the pass it starts reads all the session's jobs. The lost job's end
    /// and the end no run took are in the completion feed, once each. The
    /// end a completed run took is not registered: the registry holds no
    /// operation for it and the feed no entry, at this model call and at
    /// later ones.
    #[tokio::test]
    async fn a_model_call_boundary_registers_no_end_a_completed_run_took() {
        let temp = TempDir::new().expect("tempdir");
        let session_id = SessionId::new();
        let (runtime, job_store, config) = durable_fixture(&temp, session_id.clone());
        let service = DetachedJobService::new(job_store);
        let taken = job_that_ended(&service, session_id.clone(), "taken-by-a-completed-run").await;
        service
            .record_end_taken_by_completed_run(&taken)
            .await
            .expect("the take is written to the job's record");
        let untaken = job_that_ended(&service, session_id.clone(), "taken-by-no-run").await;
        let lost = job_an_earlier_host_left_running(&service, session_id.clone(), 10, 10_000).await;
        let registry = Arc::new(RuntimeOpsLifecycleRegistry::new());
        let feed = registry.completion_feed_handle();
        let dispatcher = session_dispatcher(&temp, &session_id, registry.clone(), runtime, config);
        let operation_of = |job_id: &meerkat_jobs::JobId| {
            operation_id_for_job(&JobId::from_string(job_id.as_str()))
        };
        let registered = |job_id: &meerkat_jobs::JobId| {
            OpsLifecycleRegistry::snapshot(registry.as_ref(), &operation_of(job_id))
                .expect("the registry answers")
                .is_some()
        };
        assert!(
            !registered(&taken) && !registered(&untaken) && !registered(&lost),
            "staging: the registry holds none of the session's jobs"
        );

        dispatcher.poll_external_updates().await;
        dispatcher.poll_external_updates().await;

        assert_eq!(
            phase_of(&service, &lost).await,
            JobPhase::WorkerLost,
            "the model call finds the lost job"
        );
        let told: Vec<OperationId> = feed
            .list_since(0)
            .entries
            .iter()
            .map(|entry| entry.operation_id.clone())
            .collect();
        println!(
            "OBS the feed after two model calls: {told:?}; taken {:?} registered {}; untaken {:?} registered {}; lost {:?} registered {}",
            operation_of(&taken),
            registered(&taken),
            operation_of(&untaken),
            registered(&untaken),
            operation_of(&lost),
            registered(&lost)
        );
        assert_eq!(
            told.iter()
                .filter(|operation| **operation == operation_of(&lost))
                .count(),
            1,
            "the lost job's end is in the feed once: {told:?}"
        );
        assert_eq!(
            told.iter()
                .filter(|operation| **operation == operation_of(&untaken))
                .count(),
            1,
            "the contrast: an end no run took is read into the registry and is in the feed once: {told:?}"
        );
        assert!(
            !told.contains(&operation_of(&taken)),
            "the pass a model call started put an end a completed run took into the feed again: {told:?}"
        );
        assert!(
            !registered(&taken),
            "the pass a model call started registered an end a completed run took"
        );
        assert_eq!(told.len(), 2, "nothing else is in the feed: {told:?}");
    }

    /// What the shell's ledger of job end delivery answers the agent's
    /// boundary for the session's ends. A job an earlier host left running
    /// is found lost at a model call: its record stands in the lost-worker
    /// phase of its machine, and the ledger answers its end typed as that
    /// end, under the job's id. A job that ran and ended is answered by its
    /// id alone, and an operation of no job has no record. The typed answer
    /// is the phase of the record's machine: no word of an end is read.
    #[tokio::test]
    async fn the_ledger_answers_a_lost_worker_end_typed_and_another_end_by_its_job_alone() {
        let temp = TempDir::new().expect("tempdir");
        let session_id = SessionId::new();
        let (runtime, job_store, config) = durable_fixture(&temp, session_id.clone());
        let service = DetachedJobService::new(job_store);
        let ended = job_that_ended(&service, session_id.clone(), "ran-and-ended").await;
        let lost = job_an_earlier_host_left_running(&service, session_id.clone(), 10, 10_000).await;
        let registry = Arc::new(RuntimeOpsLifecycleRegistry::new());
        let dispatcher = session_dispatcher(&temp, &session_id, registry.clone(), runtime, config);
        dispatcher.poll_external_updates().await;
        assert_eq!(
            phase_of(&service, &lost).await,
            JobPhase::WorkerLost,
            "staging: the model call finds the lost job"
        );
        let ledger = OpsLifecycleRegistry::job_end_delivery_ledger(registry.as_ref())
            .expect("the shell installed its ledger at the registry");
        let operation_of = |job_id: &meerkat_jobs::JobId| {
            operation_id_for_job(&JobId::from_string(job_id.as_str()))
        };
        let answers = ledger
            .durable_jobs_behind(&[
                operation_of(&lost),
                operation_of(&ended),
                OperationId::new(),
            ])
            .await;
        assert_eq!(
            answers,
            vec![
                DurableJobBehind::LostJob(lost.to_string()),
                DurableJobBehind::Job(ended.to_string()),
                DurableJobBehind::NoRecord,
            ],
            "the lost job's end is answered typed as the lost-worker end, the ended job by its id alone, the operation of no job by no record"
        );
    }

    /// The ledger where two managers of one session bind one registry under
    /// different realms, as on a host whose own job route (the host's
    /// realm) binds the registry of a mob member's session (the mob's
    /// realm). The session's job ran and ended under the session's realm,
    /// and the route's manager is built after the session's tools, so its
    /// ledger is installed later. The registry's ledger still finds the
    /// session's record: the end is answered by the job's id, its host
    /// event is claimed once, and the take of a completed run is written to
    /// the job's record. A registration of the session built later then
    /// registers no operation for the end and puts nothing of it into the
    /// completion feed.
    #[tokio::test]
    async fn a_route_manager_of_another_realm_on_the_sessions_registry_leaves_the_sessions_ends_their_records()
     {
        let temp = TempDir::new().expect("tempdir");
        let session_id = SessionId::new();
        // The session's tools, under the fixture's realm.
        let (runtime, job_store, config) = durable_fixture(&temp, session_id.clone());
        let service = DetachedJobService::new(job_store.clone());
        let ended = job_that_ended(
            &service,
            session_id.clone(),
            "ended-under-the-session-realm",
        )
        .await;
        let registry = Arc::new(RuntimeOpsLifecycleRegistry::new());
        let _session_tools = session_dispatcher(
            &temp,
            &session_id,
            registry.clone(),
            runtime.clone(),
            config.clone(),
        );
        // The host's own job route for the session: the host's realm, the
        // same stores, the session's registry, built after the session's
        // tools.
        let route_runtime = DurableShellJobRuntime::new(
            "host-realm",
            session_id.clone(),
            job_store.clone(),
            Arc::new(FsBlobStore::new(temp.path().join("blobs"))),
            Arc::new(NoopDeliveryProjector),
        )
        .expect("the route's durable shell runtime");
        let _route = JobManager::new(config.clone())
            .bind_canonical_async_ops(session_id.clone(), registry.clone())
            .with_durable_job_runtime(route_runtime);

        let ledger = OpsLifecycleRegistry::job_end_delivery_ledger(registry.as_ref())
            .expect("the shell installed its ledgers at the registry");
        let operation = operation_id_for_job(&JobId::from_string(ended.as_str()));
        assert_eq!(
            ledger
                .durable_jobs_behind(std::slice::from_ref(&operation))
                .await,
            vec![DurableJobBehind::Job(ended.to_string())],
            "the session's end is answered by its job's id with the route's ledger installed after the session's"
        );
        assert_eq!(
            ledger
                .claim_end_host_events(std::slice::from_ref(&operation))
                .await,
            vec![EndHostEventClaim::RecordedNow],
            "the end's host event is claimed at the job's record"
        );
        assert_eq!(
            ledger
                .claim_end_host_events(std::slice::from_ref(&operation))
                .await,
            vec![EndHostEventClaim::RecordedBefore],
            "a second claim finds the event recorded before"
        );
        ledger
            .record_ends_taken(std::slice::from_ref(&operation))
            .await;
        let record = job_store
            .get(&ended)
            .await
            .expect("read the job's record")
            .expect("the store holds the job");
        assert!(
            record.machine_state.end_taken_by_completed_run,
            "the take of a completed run was not written to the job's record"
        );

        // A registration of the session built later, with a job an earlier
        // host left running so that its first model call starts the shell's
        // recovery pass over all the session's jobs.
        let lost = job_an_earlier_host_left_running(&service, session_id.clone(), 10, 10_000).await;
        let later_registry = Arc::new(RuntimeOpsLifecycleRegistry::new());
        let later_feed = later_registry.completion_feed_handle();
        let later = session_dispatcher(&temp, &session_id, later_registry.clone(), runtime, config);
        later.poll_external_updates().await;
        later.poll_external_updates().await;
        assert_eq!(
            phase_of(&service, &lost).await,
            JobPhase::WorkerLost,
            "staging: the model call found the lost job and started the recovery pass"
        );
        let told: Vec<OperationId> = later_feed
            .list_since(0)
            .entries
            .iter()
            .map(|entry| entry.operation_id.clone())
            .collect();
        assert!(
            !told.contains(&operation),
            "the recovery pass put the taken end into the feed again: {told:?}"
        );
        assert!(
            OpsLifecycleRegistry::snapshot(later_registry.as_ref(), &operation)
                .expect("the registry answers")
                .is_none(),
            "the recovery pass registered an end a completed run took"
        );
    }

    /// A run that starts before the job's lease has run out leaves the job
    /// running and is told nothing; the first model call after the lease's
    /// end, here of the same dispatcher, tells it.
    #[tokio::test]
    async fn a_model_call_before_the_lease_end_leaves_the_job_running_and_a_later_one_tells_it() {
        let temp = TempDir::new().expect("tempdir");
        let session_id = SessionId::new();
        let (runtime, job_store, config) = durable_fixture(&temp, session_id.clone());
        let service = DetachedJobService::new(job_store);
        let registry = Arc::new(RuntimeOpsLifecycleRegistry::new());
        let feed = registry.completion_feed_handle();
        let dispatcher = session_dispatcher(&temp, &session_id, registry.clone(), runtime, config);
        let claimed_at_ms = unix_time_ms();
        let lease_expires_at_ms = claimed_at_ms + 2_000;
        let job_id = job_an_earlier_host_left_running(
            &service,
            session_id,
            claimed_at_ms,
            lease_expires_at_ms,
        )
        .await;

        dispatcher.poll_external_updates().await;
        dispatcher.poll_external_updates().await;

        assert!(
            unix_time_ms() < lease_expires_at_ms,
            "the row's two early model calls came before the lease's end"
        );
        assert_eq!(phase_of(&service, &job_id).await, JobPhase::Running);
        assert!(
            feed.list_since(0).entries.is_empty(),
            "nothing is told while the lease holds"
        );

        // A runner that is alive after all renews the lease after the
        // dispatcher remembered its end: the job is read again late and
        // judged by the store, never marked on the remembered time.
        let claimed = service.get(&job_id).await.expect("read").expect("job");
        let renewed_until_ms = lease_expires_at_ms + 1_500;
        service
            .renew_lease(
                &job_id,
                AttemptWriteAuthority {
                    attempt_id: claimed.current_attempt_id.clone().expect("attempt"),
                    fence: claimed.current_fence,
                },
                unix_time_ms(),
                renewed_until_ms,
            )
            .await
            .expect("renew the lease");
        tokio::time::sleep(Duration::from_millis(
            lease_expires_at_ms
                .saturating_sub(unix_time_ms())
                .saturating_add(25),
        ))
        .await;
        dispatcher.poll_external_updates().await;
        assert!(
            unix_time_ms() < renewed_until_ms,
            "the row's model call after the remembered end came before the renewed one"
        );
        assert_eq!(phase_of(&service, &job_id).await, JobPhase::Running);
        assert!(feed.list_since(0).entries.is_empty());

        tokio::time::sleep(Duration::from_millis(
            renewed_until_ms
                .saturating_sub(unix_time_ms())
                .saturating_add(25),
        ))
        .await;
        dispatcher.poll_external_updates().await;

        assert_eq!(phase_of(&service, &job_id).await, JobPhase::WorkerLost);
        assert_eq!(feed.list_since(0).entries.len(), 1);
    }

    /// A store that cannot be read at a model call: the boundary returns
    /// (the model call goes out), nothing is marked, and the next model
    /// call finds the lost job.
    #[tokio::test]
    async fn a_model_call_whose_list_read_fails_marks_nothing_and_the_next_one_tells_the_job() {
        let temp = TempDir::new().expect("tempdir");
        let session_id = SessionId::new();
        let store = Arc::new(PausingHeartbeatStore::open(temp.path().join("jobs.db")));
        let (runtime, job_store, config) = durable_fixture_with_store_and_projector(
            &temp,
            session_id.clone(),
            store.clone(),
            Arc::new(NoopDeliveryProjector),
        );
        let service = DetachedJobService::new(job_store);
        let job_id =
            job_an_earlier_host_left_running(&service, session_id.clone(), 10, 10_000).await;
        let registry = Arc::new(RuntimeOpsLifecycleRegistry::new());
        let feed = registry.completion_feed_handle();
        let dispatcher = session_dispatcher(&temp, &session_id, registry.clone(), runtime, config);

        store.fail_next_origin_list.store(true, Ordering::SeqCst);
        dispatcher.poll_external_updates().await;

        assert!(
            !store.fail_next_origin_list.load(Ordering::SeqCst),
            "the boundary made the read that failed"
        );
        assert_eq!(phase_of(&service, &job_id).await, JobPhase::Running);
        assert!(feed.list_since(0).entries.is_empty());

        dispatcher.poll_external_updates().await;

        assert_eq!(phase_of(&service, &job_id).await, JobPhase::WorkerLost);
        assert_eq!(feed.list_since(0).entries.len(), 1);
    }

    /// At a model call no recorded monitor is run again and none is ended:
    /// whether the session may still start a monitor is not asked there. A
    /// lost shell job beside the monitor is told all the same. The monitor
    /// waits, as before, for the session's next shell job call, which asks
    /// and then runs it again or ends it.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_model_call_boundary_runs_no_recorded_monitor_again_and_ends_none() {
        for (lost, may_start) in [(true, true), (false, true), (true, false), (false, false)] {
            let temp = TempDir::new().expect("tempdir");
            let session = SessionId::new();
            let (runtime, store, config) = strict_durable_fixture(&temp, session.clone());
            let service = DetachedJobService::new(store);
            let monitor =
                plant_replayable_monitor(&temp, &service, session.clone(), lost, true).await;
            let mut shell_spec = test_job_spec(session.clone());
            shell_spec.submission_key =
                JobSubmissionKey::new("lost-shell-job-beside-the-monitor").expect("submission");
            let shell_job = service.submit(shell_spec).await.expect("submit").job_id;
            service
                .claim_attempt(
                    &shell_job,
                    AttemptClaim::new(
                        WorkerId::new("worker-of-an-earlier-host").expect("worker"),
                        10,
                        10_000,
                        RunnerHandleRef::new("pid-of-an-earlier-host").expect("handle"),
                    ),
                )
                .await
                .expect("claim");
            let attempts_before = service
                .get(&monitor)
                .await
                .expect("read")
                .expect("job")
                .attempt_count;
            // The session may start a monitor where its dispatcher enables
            // the tool and its admission admits; otherwise it may not.
            let tools = crate::builtin::BuiltinToolConfig {
                policy: if may_start {
                    crate::builtin::ToolPolicyLayer::new().enable_tool("monitor_start")
                } else {
                    crate::builtin::ToolPolicyLayer::new()
                },
                ..Default::default()
            };
            let dispatcher = session_dispatcher_with(
                &temp,
                &session,
                Arc::new(RuntimeOpsLifecycleRegistry::new()),
                runtime.with_monitor_rerun_admission(Arc::new(FixedMonitorAdmission(
                    if may_start {
                        MonitorRerunAnswer::Admitted
                    } else {
                        MonitorRerunAnswer::Refused
                    },
                ))),
                config,
                &tools,
            );

            dispatcher.poll_external_updates().await;
            dispatcher.poll_external_updates().await;

            let case = format!("lost {lost}, may start {may_start}");
            assert_eq!(
                phase_of(&service, &shell_job).await,
                JobPhase::WorkerLost,
                "{case}: the lost shell job is found"
            );
            tokio::time::sleep(Duration::from_millis(200)).await;
            let after = service.get(&monitor).await.expect("read").expect("job");
            assert!(
                after.terminal_result.is_none(),
                "{case}: the monitor is not ended at a model call: {:?}",
                after.terminal_result
            );
            assert_eq!(
                after.attempt_count, attempts_before,
                "{case}: the monitor is not claimed again at a model call"
            );
            assert!(
                !temp.path().join("monitor-ran").exists(),
                "{case}: the monitor's script did not run"
            );

            // The session's next shell job call asks and decides: this is
            // the recovery every such call runs first.
            dispatcher
                .shell_job_manager()
                .expect("the dispatcher's job manager")
                .ensure_recovered()
                .await
                .expect("the shell job call's recovery");
            let terminal = terminal_of(&service, &monitor, Duration::from_secs(15)).await;
            if may_start {
                assert!(
                    matches!(terminal, Some(JobTerminalResult::Succeeded { .. })),
                    "{case}: {terminal:?}"
                );
                assert!(temp.path().join("monitor-ran").exists(), "{case}");
            } else {
                assert!(is_not_permitted(terminal.as_ref()), "{case}: {terminal:?}");
            }
        }
    }

    /// What the boundary costs a session that has no running job and no end
    /// to tell: one read of its own jobs at the first model call a
    /// dispatcher serves, and no read at any later one. The session here
    /// has one job, long ended, whose end a completed run took.
    #[tokio::test]
    async fn a_session_without_a_running_job_costs_one_list_read_and_then_none() {
        let temp = TempDir::new().expect("tempdir");
        let session_id = SessionId::new();
        let store = Arc::new(PausingHeartbeatStore::open(temp.path().join("jobs.db")));
        let (runtime, job_store, config) = durable_fixture_with_store_and_projector(
            &temp,
            session_id.clone(),
            store.clone(),
            Arc::new(NoopDeliveryProjector),
        );
        let service = DetachedJobService::new(job_store);
        let ended =
            job_an_earlier_host_left_running(&service, session_id.clone(), 10, 10_000).await;
        let claimed = service.get(&ended).await.expect("read").expect("job");
        service
            .observe_lease_expired(
                &ended,
                AttemptWriteAuthority {
                    attempt_id: claimed.current_attempt_id.clone().expect("attempt"),
                    fence: claimed.current_fence,
                },
                20_000,
            )
            .await
            .expect("observe lease loss");
        service
            .classify_worker_loss(&ended, 20_001)
            .await
            .expect("classify loss");
        service
            .record_end_taken_by_completed_run(&ended)
            .await
            .expect("a completed run took the end");
        let registry = Arc::new(RuntimeOpsLifecycleRegistry::new());
        let dispatcher = session_dispatcher(&temp, &session_id, registry.clone(), runtime, config);
        let reads_before = store.origin_list_reads.load(Ordering::SeqCst);

        dispatcher.poll_external_updates().await;
        assert_eq!(
            store.origin_list_reads.load(Ordering::SeqCst) - reads_before,
            1,
            "the first model call reads the session's jobs once"
        );
        for _ in 0..3 {
            dispatcher.poll_external_updates().await;
        }
        assert_eq!(
            store.origin_list_reads.load(Ordering::SeqCst) - reads_before,
            1,
            "later model calls read nothing"
        );
        assert!(
            registry
                .completion_feed_handle()
                .list_since(0)
                .entries
                .is_empty(),
            "an end a completed run took is not told by the boundary"
        );
    }

    /// An ended job whose end no completed run took, in a registry that
    /// holds no operation for it: the session's present registration was
    /// not given that end (the job ended while the session was not loaded,
    /// or its worker belongs to an earlier registration). The first model
    /// call a dispatcher serves runs the pass, which puts the record's end
    /// on the feed once; no later model call reads again or tells it again.
    #[tokio::test]
    async fn the_first_model_call_tells_an_ended_job_no_completed_run_took() {
        let temp = TempDir::new().expect("tempdir");
        let session_id = SessionId::new();
        let store = Arc::new(PausingHeartbeatStore::open(temp.path().join("jobs.db")));
        let (runtime, job_store, config) = durable_fixture_with_store_and_projector(
            &temp,
            session_id.clone(),
            store.clone(),
            Arc::new(NoopDeliveryProjector),
        );
        let service = DetachedJobService::new(job_store);
        let ended =
            job_an_earlier_host_left_running(&service, session_id.clone(), 10, 10_000).await;
        let claimed = service.get(&ended).await.expect("read").expect("job");
        service
            .observe_lease_expired(
                &ended,
                AttemptWriteAuthority {
                    attempt_id: claimed.current_attempt_id.clone().expect("attempt"),
                    fence: claimed.current_fence,
                },
                20_000,
            )
            .await
            .expect("observe lease loss");
        service
            .classify_worker_loss(&ended, 20_001)
            .await
            .expect("classify loss");
        let registry = Arc::new(RuntimeOpsLifecycleRegistry::new());
        let dispatcher = session_dispatcher(&temp, &session_id, registry.clone(), runtime, config);
        let reads_before = store.origin_list_reads.load(Ordering::SeqCst);

        dispatcher.poll_external_updates().await;
        let told = registry.completion_feed_handle().list_since(0).entries;
        assert_eq!(
            told.len(),
            1,
            "the first model call puts the ended job's end on the feed: {told:?}"
        );
        let reads_after_first = store.origin_list_reads.load(Ordering::SeqCst);
        // What that one call costs: the read that finds the end owed, the
        // reads of the pass it then runs, and the read that says when the
        // next boundary reads. It is paid once.
        assert_eq!(
            reads_after_first - reads_before,
            6,
            "the first model call that tells an end reads the session's jobs six times"
        );
        for _ in 0..3 {
            dispatcher.poll_external_updates().await;
        }
        assert_eq!(
            store.origin_list_reads.load(Ordering::SeqCst),
            reads_after_first,
            "later model calls read nothing"
        );
        assert_eq!(
            registry
                .completion_feed_handle()
                .list_since(0)
                .entries
                .len(),
            1,
            "the end is told once"
        );
    }

    /// A second job of the session, left running by an earlier registration
    /// under its own submission key.
    async fn second_job_left_running(
        service: &DetachedJobService,
        session_id: SessionId,
        claimed_at_ms: u64,
        lease_expires_at_ms: u64,
    ) -> meerkat_jobs::JobId {
        let mut spec = test_job_spec(session_id);
        spec.submission_key =
            JobSubmissionKey::new("job-running-under-a-standing-lease").expect("submission");
        let job_id = service.submit(spec).await.expect("submit").job_id;
        service
            .claim_attempt(
                &job_id,
                AttemptClaim::new(
                    WorkerId::new("worker-of-an-earlier-registration").expect("worker"),
                    claimed_at_ms,
                    lease_expires_at_ms,
                    RunnerHandleRef::new("pid-of-an-earlier-registration").expect("handle"),
                ),
            )
            .await
            .expect("claim");
        job_id
    }

    /// Ends `job` in its record: the loss of its worker, observed at `now`.
    async fn end_by_worker_loss(service: &DetachedJobService, job: &meerkat_jobs::JobId, now: u64) {
        let claimed = service.get(job).await.expect("read").expect("job");
        service
            .observe_lease_expired(
                job,
                AttemptWriteAuthority {
                    attempt_id: claimed.current_attempt_id.clone().expect("attempt"),
                    fence: claimed.current_fence,
                },
                now,
            )
            .await
            .expect("observe lease loss");
        service
            .classify_worker_loss(job, now + 1)
            .await
            .expect("classify loss");
    }

    /// A read marked owed while a model call's boundary is reading stands.
    /// The boundary lists the session's jobs and finds one running under a
    /// lease that stands. Before it writes down when the next boundary
    /// reads, the job ends and the read is marked owed, as the job's worker
    /// asks of the session's present manager when its own registration
    /// refused the end. The boundary's answer comes from the list it read
    /// before that mark and is not written over it: the next model call
    /// reads again and tells the end.
    #[tokio::test]
    async fn a_read_marked_owed_while_a_boundary_reads_stands_for_the_next_boundary() {
        let temp = TempDir::new().expect("tempdir");
        let session_id = SessionId::new();
        let store = Arc::new(PausingHeartbeatStore::open(temp.path().join("jobs.db")));
        let (runtime, job_store, config) = durable_fixture_with_store_and_projector(
            &temp,
            session_id.clone(),
            store.clone(),
            Arc::new(NoopDeliveryProjector),
        );
        let service = DetachedJobService::new(job_store);
        let now = unix_time_ms();
        let running =
            job_an_earlier_host_left_running(&service, session_id.clone(), now, now + 600_000)
                .await;
        let registry = Arc::new(RuntimeOpsLifecycleRegistry::new());
        let feed = registry.completion_feed_handle();
        let dispatcher = session_dispatcher(&temp, &session_id, registry.clone(), runtime, config);
        let manager = dispatcher
            .shell_job_manager()
            .expect("the dispatcher's job manager");

        store.pause_after_origin_list(1);
        tokio::join!(dispatcher.poll_external_updates(), async {
            store.origin_list_paused.notified().await;
            end_by_worker_loss(&service, &running, now + 600_001).await;
            manager.owe_boundary_recovery();
            store.origin_list_release.notify_one();
        });
        assert!(
            feed.list_since(0).entries.is_empty(),
            "the boundary that listed the job as running tells nothing"
        );

        dispatcher.poll_external_updates().await;
        assert_eq!(
            feed.list_since(0).entries.len(),
            1,
            "the next model call reads again and tells the end"
        );
    }

    /// An end that arrives while a boundary's recovery pass runs is read at
    /// the next boundary. The session has one ended job no completed run
    /// took and one job running under a lease that stands. The first model
    /// call runs the pass for the ended one; after the pass has read the
    /// list its last loop works through, the running job ends. The pass
    /// tells the first job only. The boundary's own last list holds the
    /// second job as ended with its end not applied here, so the next
    /// model call reads again and tells it, whether or not anything marked
    /// the read owed meanwhile.
    #[tokio::test]
    async fn an_end_that_arrives_while_a_boundary_pass_runs_is_read_at_the_next_boundary() {
        for marked in [true, false] {
            let case = format!("the read marked owed meanwhile: {marked}");
            let temp = TempDir::new().expect("tempdir");
            let session_id = SessionId::new();
            let store = Arc::new(PausingHeartbeatStore::open(temp.path().join("jobs.db")));
            let (runtime, job_store, config) = durable_fixture_with_store_and_projector(
                &temp,
                session_id.clone(),
                store.clone(),
                Arc::new(NoopDeliveryProjector),
            );
            let service = DetachedJobService::new(job_store);
            let ended =
                job_an_earlier_host_left_running(&service, session_id.clone(), 10, 10_000).await;
            end_by_worker_loss(&service, &ended, 20_000).await;
            let now = unix_time_ms();
            let running =
                second_job_left_running(&service, session_id.clone(), now, now + 600_000).await;
            let registry = Arc::new(RuntimeOpsLifecycleRegistry::new());
            let feed = registry.completion_feed_handle();
            let dispatcher =
                session_dispatcher(&temp, &session_id, registry.clone(), runtime, config);
            let manager = dispatcher
                .shell_job_manager()
                .expect("the dispatcher's job manager");

            // The boundary's fifth listing is the one the pass's last loop
            // works through: the boundary's own read, then the pass's four.
            store.pause_after_origin_list(5);
            tokio::join!(dispatcher.poll_external_updates(), async {
                store.origin_list_paused.notified().await;
                end_by_worker_loss(&service, &running, now + 600_001).await;
                if marked {
                    manager.owe_boundary_recovery();
                }
                store.origin_list_release.notify_one();
            });
            assert_eq!(
                feed.list_since(0).entries.len(),
                1,
                "{case}: the pass tells the job that had ended and not the one that ended \
                 after its last list"
            );

            dispatcher.poll_external_updates().await;
            assert_eq!(
                feed.list_since(0).entries.len(),
                2,
                "{case}: the next model call reads again and tells the second end"
            );
        }
    }

    /// A job the pass was given owes no further read, whatever its registry
    /// keeps of it afterwards. The session has two ended jobs no completed
    /// run took, and its registry keeps one ended operation. The first
    /// model call's pass registers both operations and applies both ends;
    /// the registry drops the first operation as the second ends. Both jobs
    /// had ended before the boundary began and the pass had both: later
    /// model calls read nothing, so nothing is registered and told a second
    /// time. (The read a boundary owes for its last list is for a job that
    /// ended while the pass ran, the row above.)
    #[tokio::test]
    async fn a_job_the_pass_was_given_owes_no_further_read_when_its_operation_is_dropped() {
        let temp = TempDir::new().expect("tempdir");
        let session_id = SessionId::new();
        let store = Arc::new(PausingHeartbeatStore::open(temp.path().join("jobs.db")));
        let (runtime, job_store, config) = durable_fixture_with_store_and_projector(
            &temp,
            session_id.clone(),
            store.clone(),
            Arc::new(NoopDeliveryProjector),
        );
        let service = DetachedJobService::new(job_store);
        let first =
            job_an_earlier_host_left_running(&service, session_id.clone(), 10, 10_000).await;
        end_by_worker_loss(&service, &first, 20_000).await;
        let second = second_job_left_running(&service, session_id.clone(), 10, 10_000).await;
        end_by_worker_loss(&service, &second, 20_000).await;
        let registry = Arc::new(RuntimeOpsLifecycleRegistry::with_config(
            meerkat_runtime::OpsLifecycleConfig {
                max_completed: 1,
                max_concurrent: None,
            },
        ));
        let dispatcher = session_dispatcher(&temp, &session_id, registry.clone(), runtime, config);

        dispatcher.poll_external_updates().await;
        let manager = dispatcher
            .shell_job_manager()
            .expect("the dispatcher's job manager");
        let kept = [&first, &second]
            .into_iter()
            .filter(|job| {
                manager
                    .ops_registry
                    .snapshot(&operation_id_for_job(&JobId::from_string(job.as_str())))
                    .is_ok_and(|operation| operation.is_some())
            })
            .count();
        assert_eq!(
            kept, 1,
            "the registry kept one of the two ended operations and dropped the other"
        );
        let reads_after_first = store.origin_list_reads.load(Ordering::SeqCst);

        for _ in 0..3 {
            dispatcher.poll_external_updates().await;
        }
        assert_eq!(
            store.origin_list_reads.load(Ordering::SeqCst),
            reads_after_first,
            "later model calls read nothing: the pass was given both jobs"
        );
    }

    /// A dispatcher is polled before any agent can be told: an agent's build
    /// polls it while it waits for its MCP servers. Such a poll reads nothing
    /// and leaves the lost job as it is; an end found there would be on the
    /// completion feed with no model call to carry it. The recovery is owed
    /// from the moment the dispatcher hands its job manager out as an
    /// agent's completion enrichment, which a build does when it wires the
    /// agent's completion feed: the next poll, a model call's, tells the job.
    #[tokio::test]
    async fn a_poll_before_an_agent_takes_the_completion_feed_reads_nothing_and_a_later_one_tells_the_job()
     {
        let temp = TempDir::new().expect("tempdir");
        let session_id = SessionId::new();
        let store = Arc::new(PausingHeartbeatStore::open(temp.path().join("jobs.db")));
        let (runtime, job_store, config) = durable_fixture_with_store_and_projector(
            &temp,
            session_id.clone(),
            store.clone(),
            Arc::new(NoopDeliveryProjector),
        );
        let service = DetachedJobService::new(job_store);
        let job_id =
            job_an_earlier_host_left_running(&service, session_id.clone(), 10, 10_000).await;
        let registry = Arc::new(RuntimeOpsLifecycleRegistry::new());
        let dispatcher = dispatcher_no_agent_took_yet(
            &temp,
            &session_id,
            registry.clone(),
            runtime,
            config,
            &crate::builtin::BuiltinToolConfig::default(),
        );
        let reads_before = store.origin_list_reads.load(Ordering::SeqCst);

        // The build's polls.
        dispatcher.poll_external_updates().await;
        dispatcher.poll_external_updates().await;
        assert_eq!(
            store.origin_list_reads.load(Ordering::SeqCst) - reads_before,
            0,
            "a poll before an agent takes the completion feed reads nothing"
        );
        assert_eq!(phase_of(&service, &job_id).await, JobPhase::Running);
        assert!(
            registry
                .completion_feed_handle()
                .list_since(0)
                .entries
                .is_empty()
        );

        // The build wires the agent's completion feed; the agent's first
        // model call polls.
        let _ = dispatcher.completion_enrichment();
        dispatcher.poll_external_updates().await;
        assert_eq!(phase_of(&service, &job_id).await, JobPhase::WorkerLost);
        assert_eq!(
            registry
                .completion_feed_handle()
                .list_since(0)
                .entries
                .len(),
            1,
            "the model call tells the job"
        );
    }

    /// A read that found no job running does not stand for a job the same
    /// manager starts afterwards. Here the session's first model call finds
    /// none; then its manager starts a background job, and that job's worker
    /// is lost while the process lives: its runner's task ends without
    /// settling the job, so its lease is renewed no more and runs out. The
    /// first model call after the lease end finds the job and tells it,
    /// once; one before it leaves the job running.
    ///
    /// The row takes a minute: the shortest lease a started job holds is its
    /// one-second timeout plus the minute's margin, the store refuses to
    /// move a lease back, and the recovery reads the real clock.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_job_started_after_a_boundary_found_none_running_is_told_when_its_worker_is_lost() {
        let temp = TempDir::new().expect("tempdir");
        let session_id = SessionId::new();
        let (runtime, job_store, config) = durable_fixture(&temp, session_id.clone());
        let service = DetachedJobService::new(job_store.clone());
        let registry = Arc::new(RuntimeOpsLifecycleRegistry::new());
        let dispatcher = session_dispatcher(&temp, &session_id, registry.clone(), runtime, config);

        // The first model call: the session has no job.
        dispatcher.poll_external_updates().await;

        let manager = dispatcher
            .shell_job_manager()
            .expect("the dispatcher's job manager");
        let started = manager
            .spawn_job_for_call("sleep 90", None, 1, "call-after-the-first-boundary")
            .await
            .expect("start a background job");
        let job_id = meerkat_jobs::JobId::new(started.to_string()).expect("domain job id");

        // The worker is lost while the process lives: its task ends, and
        // with it the renewals of the job's lease.
        let attempt = manager
            .active_attempts
            .lock()
            .await
            .remove(&started)
            .expect("the manager runs the attempt");
        attempt._task.abort();
        let _ = attempt._task.await;
        let lease_expires_at_ms = job_store
            .get(&job_id)
            .await
            .expect("read")
            .expect("job")
            .machine_state
            .lease_expires_at_ms
            .expect("the started job holds a lease");

        // A model call while the lease stands leaves the job running.
        dispatcher.poll_external_updates().await;
        assert_eq!(phase_of(&service, &job_id).await, JobPhase::Running);

        tokio::time::sleep(Duration::from_millis(
            lease_expires_at_ms
                .saturating_sub(unix_time_ms())
                .saturating_add(50),
        ))
        .await;
        dispatcher.poll_external_updates().await;
        assert_eq!(
            phase_of(&service, &job_id).await,
            JobPhase::WorkerLost,
            "the first model call after the lease end finds the job this manager started"
        );
        let operation_id = operation_id_for_job(&started);
        let told = |registry: &RuntimeOpsLifecycleRegistry| {
            registry
                .completion_feed_handle()
                .list_since(0)
                .entries
                .iter()
                .filter(|entry| entry.operation_id == operation_id)
                .count()
        };
        assert_eq!(told(&registry), 1, "the lost job is told");
        dispatcher.poll_external_updates().await;
        dispatcher.poll_external_updates().await;
        assert_eq!(told(&registry), 1, "and told once");
    }

    /// Where the job-end wake meets the model call's recovery. A job the
    /// session's own tool call started holds the starter fact: an end that
    /// its own attempt observes gives the idle agent a turn of its own. Here
    /// the job's worker is lost while the process lives, and the first model
    /// call after the lease end finds it. The recovery states the end as one
    /// the attempt did not observe, which withdraws the fact before the end
    /// is applied: the end is told once on the completion feed, for the
    /// notice of that model call, and it is owed no turn of its own.
    ///
    /// The row takes a minute, for the reason of the row above.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_lost_job_the_agent_started_is_told_by_the_model_call_and_owes_no_turn_of_its_own() {
        let temp = TempDir::new().expect("tempdir");
        let session_id = SessionId::new();
        let (runtime, job_store, config) = durable_fixture(&temp, session_id.clone());
        let service = DetachedJobService::new(job_store.clone());
        let registry = Arc::new(RuntimeOpsLifecycleRegistry::new());
        let dispatcher = session_dispatcher(&temp, &session_id, registry.clone(), runtime, config);
        dispatcher.poll_external_updates().await;

        let manager = dispatcher
            .shell_job_manager()
            .expect("the dispatcher's job manager");
        let started = manager
            .spawn_job_for_call_in_run_entering(
                "sleep 90",
                None,
                1,
                JobCall::OutsideRound("the-agents-own-call", None),
                None,
                None,
                None,
            )
            .await
            .expect("the session tool's own start");
        let job_id = meerkat_jobs::JobId::new(started.to_string()).expect("domain job id");
        let operation_id = operation_id_for_job(&started);
        assert!(
            registry
                .starter_job_outstanding()
                .expect("the registry answers"),
            "staging: the agent's own start holds the starter fact, and its end is owed a turn"
        );

        // The worker is lost while the process lives.
        let attempt = manager
            .active_attempts
            .lock()
            .await
            .remove(&started)
            .expect("the manager runs the attempt");
        attempt._task.abort();
        let _ = attempt._task.await;
        let lease_expires_at_ms = job_store
            .get(&job_id)
            .await
            .expect("read")
            .expect("job")
            .machine_state
            .lease_expires_at_ms
            .expect("the started job holds a lease");
        tokio::time::sleep(Duration::from_millis(
            lease_expires_at_ms
                .saturating_sub(unix_time_ms())
                .saturating_add(50),
        ))
        .await;

        dispatcher.poll_external_updates().await;
        assert_eq!(
            phase_of(&service, &job_id).await,
            JobPhase::WorkerLost,
            "the first model call after the lease end finds the job the agent started"
        );
        let told = registry
            .completion_feed_handle()
            .list_since(0)
            .entries
            .iter()
            .filter(|entry| entry.operation_id == operation_id)
            .count();
        assert_eq!(told, 1, "the lost job is told once on the completion feed");
        assert_eq!(
            registry
                .classify_operation_starter_continuation(&operation_id)
                .expect("classify"),
            None,
            "an end the attempt did not observe continues no starter"
        );
        assert!(
            !registry
                .starter_job_outstanding()
                .expect("the registry answers"),
            "the lost job is owed no turn of its own: its fact was withdrawn before the end"
        );
    }

    #[tokio::test]
    async fn recovery_terminalizes_persisted_cancel_before_checkpoint_resume() {
        let temp = TempDir::new().expect("tempdir");
        let session_id = SessionId::new();
        let (runtime, job_store, config) = durable_fixture(&temp, session_id.clone());
        let service = DetachedJobService::new(job_store);
        let receipt = service
            .submit(
                test_monitor_job_spec(&runtime, session_id, "cancel-before-recovery-resume").await,
            )
            .await
            .expect("submit");
        let claimed = service
            .claim_attempt(
                &receipt.job_id,
                AttemptClaim::new(
                    WorkerId::new("worker-before-cancelled-recovery").expect("worker"),
                    1,
                    2,
                    RunnerHandleRef::new("monitor-before-cancelled-recovery").expect("handle"),
                ),
            )
            .await
            .expect("claim");
        service
            .record_checkpoint(
                &receipt.job_id,
                (&claimed).into(),
                meerkat_jobs::CheckpointRef::new("checkpoint:cancelled").expect("checkpoint"),
                2,
            )
            .await
            .expect("checkpoint");
        let requested = service
            .request_cancel(&receipt.job_id)
            .await
            .expect("persist cancellation before crash");
        assert_eq!(requested.phase, JobPhase::Running);
        assert!(requested.cancel_requested);

        let manager = JobManager::new(config).with_durable_job_runtime(runtime);
        manager
            .ensure_recovered()
            .await
            .expect("cancel intent wins recovery");

        let recovered = service
            .get(&receipt.job_id)
            .await
            .expect("read")
            .expect("job");
        assert_eq!(recovered.phase, JobPhase::Cancelled);
        assert_eq!(
            recovered.terminal_result,
            Some(JobTerminalResult::Cancelled)
        );
        assert_eq!(recovered.attempt_count, 1);
        assert_eq!(
            recovered.current_attempt_id.as_ref(),
            Some(&claimed.attempt_id)
        );
        assert_eq!(recovered.current_fence, claimed.fence);
    }

    #[tokio::test]
    async fn reopen_leaves_future_retry_committed_without_claiming_it() {
        let temp = TempDir::new().expect("tempdir");
        let session_id = SessionId::new();
        let (runtime, job_store, config) = durable_fixture(&temp, session_id.clone());
        let service = DetachedJobService::new(job_store.clone());
        let receipt = service
            .submit(test_monitor_job_spec(&runtime, session_id, "future-monitor-retry").await)
            .await
            .expect("submit");
        let first = service
            .claim_attempt(
                &receipt.job_id,
                AttemptClaim::new(
                    WorkerId::new("worker-before-future-retry").expect("worker"),
                    1,
                    2,
                    RunnerHandleRef::new("monitor-before-future-retry").expect("handle"),
                ),
            )
            .await
            .expect("claim");
        service
            .record_checkpoint(
                &receipt.job_id,
                (&first).into(),
                meerkat_jobs::CheckpointRef::new("checkpoint:v1").expect("checkpoint"),
                2,
            )
            .await
            .expect("checkpoint");
        service
            .observe_lease_expired(&receipt.job_id, (&first).into(), 3)
            .await
            .expect("observe loss");
        let retry_due_at_ms = unix_time_ms().saturating_add(60_000);
        service
            .schedule_retry(&receipt.job_id, retry_due_at_ms)
            .await
            .expect("schedule future retry");

        let manager = JobManager::new(config).with_durable_job_runtime(runtime);
        manager
            .ensure_recovered()
            .await
            .expect("future retry is valid dormant recovery state");

        let reopened = service
            .get(&receipt.job_id)
            .await
            .expect("read")
            .expect("job");
        assert_eq!(reopened.phase, JobPhase::RetryScheduled);
        assert_eq!(reopened.attempt_count, 1);
        assert_eq!(reopened.current_fence, first.fence);
        let stored = job_store
            .get(&receipt.job_id)
            .await
            .expect("read stored job")
            .expect("stored job");
        assert_eq!(stored.machine_state.retry_due_at_ms, Some(retry_due_at_ms));
    }

    /// A cancel request stands until the job ends. A monitor that waits for
    /// a retry, already due, with its cancel request set is ended cancelled
    /// by the recovery and is not started again. A retry is refused to a
    /// job whose cancel was requested, so only a record written before that
    /// refusal existed has this form: it is written here through the store.
    #[tokio::test]
    async fn recovery_ends_a_due_retry_whose_cancel_request_stands_without_starting_it() {
        let temp = TempDir::new().expect("tempdir");
        let session_id = SessionId::new();
        let (runtime, job_store, config) = durable_fixture(&temp, session_id.clone());
        let service = DetachedJobService::new(job_store.clone());
        let receipt = service
            .submit(
                test_monitor_job_spec(&runtime, session_id, "due-retry-with-standing-cancel").await,
            )
            .await
            .expect("submit");
        let first = service
            .claim_attempt(
                &receipt.job_id,
                AttemptClaim::new(
                    WorkerId::new("worker-before-cancelled-retry").expect("worker"),
                    1,
                    2,
                    RunnerHandleRef::new("monitor-before-cancelled-retry").expect("handle"),
                ),
            )
            .await
            .expect("claim");
        service
            .record_checkpoint(
                &receipt.job_id,
                (&first).into(),
                meerkat_jobs::CheckpointRef::new("checkpoint:v1").expect("checkpoint"),
                2,
            )
            .await
            .expect("checkpoint");
        service
            .observe_lease_expired(&receipt.job_id, (&first).into(), 3)
            .await
            .expect("observe loss");
        service
            .schedule_retry(&receipt.job_id, 4)
            .await
            .expect("schedule a retry that is due");
        let mut stored = job_store
            .get(&receipt.job_id)
            .await
            .expect("read stored job")
            .expect("stored job");
        stored.machine_state.cancel_requested = true;
        let revision = stored.revision;
        job_store
            .compare_and_swap(revision, stored)
            .await
            .expect("write the record with its cancel request set");
        let waiting = service
            .get(&receipt.job_id)
            .await
            .expect("read")
            .expect("job");
        assert_eq!(waiting.phase, JobPhase::RetryScheduled);
        assert!(waiting.cancel_requested);

        let manager = JobManager::new(config).with_durable_job_runtime(runtime);
        manager
            .ensure_recovered()
            .await
            .expect("the standing cancel request ends the job");

        let recovered = service
            .get(&receipt.job_id)
            .await
            .expect("read")
            .expect("job");
        assert_eq!(
            (
                recovered.phase,
                recovered.terminal_result.clone(),
                recovered.attempt_count
            ),
            (JobPhase::Cancelled, Some(JobTerminalResult::Cancelled), 1),
            "a job that waits for a retry with its cancel request standing is ended \
             cancelled, on the attempt it had"
        );
        assert_eq!(recovered.current_fence, first.fence);
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[tokio::test]
    async fn background_job_runs_in_durable_custody_until_contained() {
        use crate::builtin::shell::{ProcessCustody, ProcessCustodyScope};

        let temp = TempDir::new().expect("tempdir");
        let session_id = SessionId::new();
        let (runtime, _job_store, config) = durable_fixture(&temp, session_id.clone());
        let registry: Arc<dyn OpsLifecycleRegistry> = Arc::new(RuntimeOpsLifecycleRegistry::new());
        let manager = JobManager::new(config)
            .bind_canonical_async_ops(session_id.clone(), registry)
            .with_durable_job_runtime(runtime);
        let custody_root = temp.path().join("custody");
        let (custody, _) = ProcessCustody::recover_and_open(
            &custody_root,
            ProcessCustodyScope::session(&session_id),
        )
        .await
        .expect("open custody");
        manager.bind_process_custody(custody).expect("bind custody");
        let scope_dir = custody_root.join(session_id.to_string());
        let listing = temp.path().join("listing");
        let command = format!("ls '{}' > '{}'", scope_dir.display(), listing.display());

        let job_id = manager
            .spawn_job_for_call(&command, None, 5, "tool-call-custody")
            .await
            .expect("spawn");
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                let status = manager
                    .get_status(&job_id)
                    .await
                    .expect("status")
                    .expect("job");
                if matches!(status.status, JobStatus::Completed { .. }) {
                    break;
                }
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("completion");

        let recorded = std::fs::read_to_string(&listing).expect("listing");
        assert!(
            recorded.contains(".json"),
            "the job ran with a custody record: {recorded:?}"
        );
        let settled = tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                let records = std::fs::read_dir(&scope_dir)
                    .map(|entries| {
                        entries
                            .filter_map(Result::ok)
                            .filter(|entry| {
                                entry.path().extension().and_then(|e| e.to_str()) == Some("json")
                            })
                            .count()
                    })
                    .unwrap_or(0);
                if records == 0 {
                    break;
                }
                tokio::task::yield_now().await;
            }
        })
        .await;
        assert!(settled.is_ok(), "the record is settled after containment");
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[tokio::test]
    async fn monitor_submitted_in_a_run_records_the_run_in_custody() {
        use crate::builtin::shell::{ProcessCustody, ProcessCustodyScope};

        let temp = TempDir::new().expect("tempdir");
        let session_id = SessionId::new();
        let (runtime, _job_store, config) = durable_fixture(&temp, session_id.clone());
        let registry: Arc<dyn OpsLifecycleRegistry> = Arc::new(RuntimeOpsLifecycleRegistry::new());
        let manager = JobManager::new(config)
            .bind_canonical_async_ops(session_id.clone(), registry)
            .with_durable_job_runtime(runtime);
        let custody_root = temp.path().join("custody");
        let (custody, _) = ProcessCustody::recover_and_open(
            &custody_root,
            ProcessCustodyScope::session(&session_id),
        )
        .await
        .expect("open custody");
        manager.bind_process_custody(custody).expect("bind custody");
        let scope_dir = custody_root.join(session_id.to_string());
        let snapshot = temp.path().join("records");
        let command = format!(
            "cat '{}'/*.json > '{}.tmp' && mv '{}.tmp' '{}'",
            scope_dir.display(),
            snapshot.display(),
            snapshot.display(),
            snapshot.display()
        );
        let run_id = meerkat_core::RunId::new();

        manager
            .spawn_monitor_for_call_in_run_entering(
                &command,
                None,
                5,
                JobCall::OutsideRound("tool-call-monitor", Some(&run_id)),
                MonitorStartOptions::default(),
                None,
            )
            .await
            .expect("spawn monitor");
        let recorded = tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                if let Ok(recorded) = std::fs::read_to_string(&snapshot) {
                    break recorded;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("monitor ran");

        assert!(
            recorded.contains(&run_id.to_string()),
            "the monitor's custody record names its run: {recorded}"
        );
        assert!(
            recorded.contains("\"monitor\""),
            "spawner is a monitor: {recorded}"
        );
    }

    /// Live processes whose command line carries `marker`, read from the
    /// process table.
    #[cfg(target_os = "linux")]
    fn live_processes_carrying(marker: &str) -> usize {
        std::fs::read_dir("/proc")
            .expect("read the process table")
            .filter_map(Result::ok)
            .filter(|entry| {
                entry
                    .file_name()
                    .to_str()
                    .is_some_and(|name| name.bytes().all(|byte| byte.is_ascii_digit()))
            })
            .filter_map(|entry| std::fs::read(entry.path().join("cmdline")).ok())
            .filter(|cmdline| String::from_utf8_lossy(cmdline).contains(marker))
            .count()
    }

    #[test]
    fn job_keys_keep_every_part_of_cores_round_key() {
        let session = SessionId::new();
        let run = meerkat_core::RunId::new();
        let keys = |run, round, id: &str, args: &str| {
            let args = serde_json::value::RawValue::from_string(args.into()).expect("args");
            JobCall::Round(
                meerkat_core::ToolCallDedupeKey::new(run, round, id, "shell", &args)
                    .expect("round key"),
                ToolCallSubmissionVersion::RoundV1,
                None,
            )
            .job_keys("shell", &session)
            .expect("job keys")
        };
        let first = keys(run.clone(), 0, "fc_0", r#"{"command":"true"}"#);
        assert_eq!(
            first,
            keys(run.clone(), 0, "fc_0", r#"{ "command": "true" }"#)
        );
        for other in [
            keys(
                meerkat_core::RunId::new(),
                0,
                "fc_0",
                r#"{"command":"true"}"#,
            ),
            keys(run.clone(), 1, "fc_0", r#"{"command":"true"}"#),
            keys(run.clone(), 0, "fc_1", r#"{"command":"true"}"#),
            keys(run, 0, "fc_0", r#"{"command":"false"}"#),
            JobCall::OutsideRound("fc_0", None)
                .job_keys("shell", &session)
                .expect("direct call"),
        ] {
            assert_ne!(first.0, other.0);
            assert_ne!(first.1, other.1);
        }
    }

    /// A run that resumes in the process that ran it dispatches the call that
    /// started a background job again: the resumption leaves the job, which
    /// outlives that call, to its live owner and out of the run's
    /// interrupted-run evidence. Only the job's submission key (its session
    /// and Core's round key) dedupes the re-dispatch: it returns the running job's id,
    /// the job keeps its one attempt, and the job's one process is the only
    /// one that ran.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[tokio::test]
    async fn a_resumed_runs_re_dispatch_of_a_held_jobs_starting_call_joins_the_running_job() {
        use crate::builtin::shell::{ProcessCustody, ProcessCustodyScope};
        use meerkat_core::tool_process::InterruptedToolEvidence;

        let temp = TempDir::new().expect("tempdir");
        let session_id = SessionId::new();
        let (runtime, job_store, config) = durable_fixture(&temp, session_id.clone());
        let custody_root = temp.path().join("custody");
        let scope = ProcessCustodyScope::session(&session_id);
        let (custody, _) = ProcessCustody::recover_and_open(&custody_root, scope.clone())
            .await
            .expect("open custody");
        let owner = JobManager::new(config.clone())
            .bind_canonical_async_ops(
                session_id.clone(),
                Arc::new(RuntimeOpsLifecycleRegistry::new()),
            )
            .with_durable_job_runtime(runtime.clone());
        owner
            .bind_process_custody(custody.clone())
            .expect("bind custody");
        let run_id = meerkat_core::RunId::new();
        let call_id = "call-that-starts-the-job";
        // The process table is read for this marker. The shell waits on its
        // `sleep`, so every start of the command stays one live process.
        let marker = format!(
            "held-job-{}",
            meerkat_core::time_compat::new_uuid_v7().simple()
        );
        let command = format!("sleep 60; : {marker}");

        let args = serde_json::value::to_raw_value(&serde_json::json!({
            "command": command, "background": true, "timeout_secs": 60,
        }))
        .expect("shell arguments");
        let call = || {
            JobCall::Round(
                meerkat_core::ToolCallDedupeKey::new(run_id.clone(), 2, call_id, "shell", &args)
                    .expect("the round's key"),
                ToolCallSubmissionVersion::RoundV1,
                None,
            )
        };
        let job_id = owner
            .spawn_job_for_call_in_run_entering(&command, None, 60, call(), None, None, None)
            .await
            .expect("the run starts the job");
        // The job's process exists when the spawn returns; the process table
        // shows its command line once its exec has set that up, which a read
        // made at once can precede.
        #[cfg(target_os = "linux")]
        tokio::time::timeout(Duration::from_secs(10), async {
            while live_processes_carrying(&marker) != 1 {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("the job runs");

        // The run resumes in this process while its job runs on.
        let evidence = custody.run_resumes(&run_id).await.expect("the run resumes");
        assert!(
            evidence.is_empty(),
            "the job's starting call is not interrupted-run evidence: {evidence:?}"
        );

        // The resumed round dispatches the call again, through the session's
        // new manager over the same stores and the same open custody scope.
        let (reopened, _) = ProcessCustody::recover_and_open(&custody_root, scope)
            .await
            .expect("reopen custody");
        let resumed = JobManager::new(config)
            .bind_canonical_async_ops(
                session_id.clone(),
                Arc::new(RuntimeOpsLifecycleRegistry::new()),
            )
            .with_durable_job_runtime(runtime);
        resumed
            .bind_process_custody(reopened)
            .expect("bind custody");
        let redispatched = resumed
            .spawn_job_for_call_in_run_entering(&command, None, 60, call(), None, None, None)
            .await
            .expect("the re-dispatch joins the job");

        assert_eq!(
            redispatched, job_id,
            "the re-dispatch returns the running job"
        );
        let jobs = job_store
            .list_for_origin("test-realm", &session_id, 10)
            .await
            .expect("list jobs");
        assert_eq!(jobs.len(), 1, "one job for the call");
        assert_eq!(jobs[0].machine_state.lifecycle_phase, JobPhase::Running);
        assert_eq!(
            jobs[0].machine_state.attempt_count, 1,
            "the job was claimed once"
        );
        #[cfg(target_os = "linux")]
        assert_eq!(
            live_processes_carrying(&marker),
            1,
            "the job's one process is the only one that ran"
        );
        let records: Vec<serde_json::Value> =
            std::fs::read_dir(custody_root.join(session_id.to_string()))
                .expect("list custody records")
                .filter_map(Result::ok)
                .filter(|entry| entry.path().extension().and_then(|e| e.to_str()) == Some("json"))
                .map(|entry| {
                    serde_json::from_slice(&std::fs::read(entry.path()).expect("read record"))
                        .expect("custody record")
                })
                .collect();
        assert_eq!(records.len(), 1, "one custody record: {records:?}");
        assert_eq!(records[0]["tool_call_id"], call_id);
        assert_eq!(records[0]["run_id"], run_id.to_string());
        assert_eq!(records[0]["tool_round"]["round"], 2);
        assert_eq!(
            records[0]["tool_round"]["call_digest"],
            meerkat_core::session::tool_call_digest("shell", &args).expect("call digest")
        );
        assert_eq!(
            records[0]["phase"], "spawned",
            "the job's custody record stays with its owner: {records:?}"
        );

        owner.cancel_job(&job_id).await.expect("cancel the job");
        let domain_job_id = meerkat_jobs::JobId::new(job_id.to_string()).expect("domain job id");
        let service = DetachedJobService::new(job_store);
        tokio::time::timeout(Duration::from_secs(10), async {
            while service
                .get(&domain_job_id)
                .await
                .expect("read")
                .is_none_or(|snapshot| snapshot.terminal_result.is_none())
            {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("the job ends");
        #[cfg(target_os = "linux")]
        tokio::time::timeout(Duration::from_secs(10), async {
            while live_processes_carrying(&marker) > 0 {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("the job's process ends");
    }

    /// Every file the durable blob store wrote under `root`.
    fn blob_files(root: &std::path::Path) -> usize {
        let Ok(entries) = std::fs::read_dir(root) else {
            return 0;
        };
        entries
            .filter_map(Result::ok)
            .map(|entry| {
                let path = entry.path();
                if path.is_dir() { blob_files(&path) } else { 1 }
            })
            .sum()
    }

    /// A detached call's reviewed boundary precedes its first externally
    /// visible write, the durable runner specification artifact: a refused
    /// entry (shell or monitor) writes no artifact and publishes no job, so
    /// no command or runner data persists and no job record can claim a
    /// spawn failure. The paired allowed shell and monitor entries write
    /// their artifacts and publish.
    #[tokio::test]
    async fn refused_entry_before_the_durable_handoff_publishes_no_job() {
        let temp = TempDir::new().expect("tempdir");
        let session_id = SessionId::new();
        let (runtime, _job_store, config) = durable_fixture(&temp, session_id.clone());
        let registry: Arc<dyn OpsLifecycleRegistry> = Arc::new(RuntimeOpsLifecycleRegistry::new());
        let manager = JobManager::new(config)
            .bind_canonical_async_ops(session_id.clone(), registry)
            .with_durable_job_runtime(runtime);
        let refusal = meerkat_core::ToolError::ReviewUnavailable {
            kind: meerkat_core::ReviewUnavailableKind::DeadlineExpired,
        };
        let refuse: &(dyn Fn() -> Result<(), meerkat_core::ToolError> + Send + Sync) =
            &|| Err(refusal.clone());
        let refused_shell = manager
            .spawn_job_for_call_in_run_entering(
                "printf refused",
                None,
                5,
                JobCall::OutsideRound("refused-shell", None),
                None,
                Some(refuse),
                None,
            )
            .await
            .expect_err("refused shell entry");
        let refused_monitor = manager
            .spawn_monitor_for_call_in_run_entering(
                "printf refused",
                None,
                5,
                JobCall::OutsideRound("refused-monitor", None),
                MonitorStartOptions::default(),
                Some(refuse),
            )
            .await
            .expect_err("refused monitor entry");
        for error in [refused_shell, refused_monitor] {
            let converted = crate::builtin::BuiltinToolError::from(error);
            assert!(
                matches!(
                    &converted,
                    crate::builtin::BuiltinToolError::EntryRefused(typed) if **typed == refusal
                ),
                "typed entry refusal survives, got {converted:?}"
            );
        }
        assert!(
            manager.list_jobs().await.expect("jobs").is_empty(),
            "no job was published for a refused entry"
        );
        let blobs = temp.path().join("blobs");
        assert_eq!(
            blob_files(&blobs),
            0,
            "a refused entry persists no runner specification artifact"
        );

        let allow: &(dyn Fn() -> Result<(), meerkat_core::ToolError> + Send + Sync) = &|| Ok(());
        manager
            .spawn_job_for_call_in_run_entering(
                "printf allowed",
                None,
                5,
                JobCall::OutsideRound("allowed-shell", None),
                None,
                Some(allow),
                None,
            )
            .await
            .expect("allowed entry publishes the job");
        assert_eq!(manager.list_jobs().await.expect("jobs").len(), 1);
        let after_shell = blob_files(&blobs);
        assert!(
            after_shell > 0,
            "the allowed shell entry wrote its artifact"
        );
        manager
            .spawn_monitor_for_call_in_run_entering(
                "printf allowed",
                None,
                5,
                JobCall::OutsideRound("allowed-monitor", None),
                MonitorStartOptions::default(),
                Some(allow),
            )
            .await
            .expect("allowed entry publishes the monitor");
        assert_eq!(manager.list_jobs().await.expect("jobs").len(), 2);
        assert!(
            blob_files(&blobs) > after_shell,
            "the allowed monitor entry wrote its own artifact"
        );
    }

    /// A cancel call's reviewed boundary is the durable cancellation
    /// request, after the job lookup and terminal validation: a refused entry
    /// requests nothing (the job keeps running), an unknown job still fails
    /// its lookup without spending, and the allowed entry requests the cancel.
    #[tokio::test]
    async fn refused_entry_before_request_cancel_leaves_the_job_running() {
        let temp = TempDir::new().expect("tempdir");
        let session_id = SessionId::new();
        let (runtime, job_store, config) = durable_fixture(&temp, session_id.clone());
        let registry: Arc<dyn OpsLifecycleRegistry> = Arc::new(RuntimeOpsLifecycleRegistry::new());
        let manager = JobManager::new(config)
            .bind_canonical_async_ops(session_id.clone(), registry)
            .with_durable_job_runtime(runtime);
        let job_id = manager
            .spawn_job_for_call("sleep 30", None, 60, "cancel-target")
            .await
            .expect("spawn");
        let domain_id = meerkat_jobs::JobId::new(job_id.to_string()).expect("domain id");
        let service = DetachedJobService::new(job_store);

        let entries = std::sync::atomic::AtomicUsize::new(0);
        let refusal = meerkat_core::ToolError::ReviewUnsatisfied {
            kind: meerkat_core::ReviewUnsatisfiedKind::HumanConsentRequired,
            approval_id: None,
        };
        let refuse: &(dyn Fn() -> Result<(), meerkat_core::ToolError> + Send + Sync) = &|| {
            entries.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Err(refusal.clone())
        };
        let missing = manager
            .cancel_job_entering(&JobId::from_string("job_missing"), Some(refuse))
            .await;
        assert!(missing.is_err(), "an unknown job fails its lookup");
        assert_eq!(
            entries.load(std::sync::atomic::Ordering::SeqCst),
            0,
            "a failed lookup never reaches the entry"
        );

        let refused = manager
            .cancel_job_entering(&job_id, Some(refuse))
            .await
            .expect_err("refused cancel entry");
        match crate::builtin::BuiltinToolError::from(refused) {
            crate::builtin::BuiltinToolError::EntryRefused(typed) => assert_eq!(*typed, refusal),
            other => panic!("typed entry refusal survives, got {other:?}"),
        }
        let snapshot = service
            .get(&domain_id)
            .await
            .expect("snapshot")
            .expect("job");
        assert!(
            !snapshot.cancel_requested,
            "a refused entry requests no cancel"
        );
        assert!(snapshot.terminal_result.is_none(), "the job keeps running");

        let allow: &(dyn Fn() -> Result<(), meerkat_core::ToolError> + Send + Sync) = &|| Ok(());
        manager
            .cancel_job_entering(&job_id, Some(allow))
            .await
            .expect("allowed entry requests the cancel");
        let snapshot = service
            .get(&domain_id)
            .await
            .expect("snapshot")
            .expect("job");
        assert!(
            snapshot.cancel_requested || snapshot.terminal_result.is_some(),
            "the allowed entry requested the cancel"
        );
    }

    /// Only the session tool's own fresh start of a background shell job
    /// declares the job as its operation's starter job, the fact from which
    /// the registry lets the job's end give its agent a turn; and only an end
    /// the job's own attempt observed keeps it. The host's start and the
    /// session tool's own monitor declare none. A recovery pass that finds
    /// the worker of the agent's own job lost, in the registration that
    /// started it, withdraws the fact before it applies the failure; so does
    /// a pass that cancels a lost worker's job, and a cancel entry that ends
    /// a job no attempt was running. A pass that applies a job's own
    /// successful settlement before the attempt's projection keeps the fact.
    /// The registration a second manager's recovery pass makes for the same
    /// ended job on another registry declares none.
    #[tokio::test]
    async fn only_the_session_tools_own_background_start_declares_the_starter_job() {
        use meerkat_core::ops_lifecycle::{OperationStarterJob, OperationStatus};

        async fn ended(
            registry: &RuntimeOpsLifecycleRegistry,
            job_id: &JobId,
        ) -> OperationLifecycleSnapshot {
            let operation_id = operation_id_for_job(job_id);
            tokio::time::timeout(Duration::from_secs(20), async {
                loop {
                    if let Some(snapshot) = registry.snapshot(&operation_id).expect("snapshot")
                        && snapshot.terminal
                    {
                        return snapshot;
                    }
                    tokio::time::sleep(Duration::from_millis(20)).await;
                }
            })
            .await
            .expect("the job's operation ends")
        }
        let starter = |registry: &RuntimeOpsLifecycleRegistry, job_id: &JobId| {
            registry
                .classify_operation_starter_continuation(&operation_id_for_job(job_id))
                .expect("classify")
        };
        // A background shell job of this session as the job store records
        // one, under its own submission key.
        let shell_job = |session_id: &SessionId, key: &str| {
            JobSpec::new(
                "test-realm",
                session_id.clone(),
                ExecutionIntentId::from_string(format!("intent:{key}")).expect("intent"),
                InteractionLineageId::from_string(format!("lineage:{key}")).expect("lineage"),
                ToolIdentity::new("shell", "v1").expect("tool"),
                RunnerIdentity::new("meerkat.shell", "v1").expect("runner"),
                RestartClass::NonResumable,
                CanonicalArgumentsHash::new("sha256:test").expect("hash"),
                JobSubmissionKey::new(key).expect("submission"),
            )
            .with_runner_specification_ref(
                RunnerSpecificationRef::new("sha256:runner").expect("runner ref"),
            )
        };

        let temp = TempDir::new().expect("tempdir");
        let session_id = SessionId::new();
        let (runtime, job_store, config) = durable_fixture(&temp, session_id.clone());
        let service = DetachedJobService::new(job_store);
        let registry = Arc::new(RuntimeOpsLifecycleRegistry::new());
        let manager = JobManager::new(config.clone())
            .bind_canonical_async_ops(session_id.clone(), registry.clone())
            .with_durable_job_runtime(runtime.clone());

        // The session tool's own start, ended by its live attempt.
        let own = manager
            .spawn_job_for_call_in_run_entering(
                "printf own",
                None,
                5,
                JobCall::OutsideRound("own-call", None),
                None,
                None,
                None,
            )
            .await
            .expect("the session tool's own start");
        let own_end = ended(&registry, &own).await;
        assert_eq!(own_end.status, OperationStatus::Completed);
        assert_eq!(
            own_end.operation_source,
            Some(meerkat_core::ops_lifecycle::OperationSource::detached_job(
                "test-realm",
                own.to_string(),
            )),
            "the operation's source names the job of the durable store and nothing of its starter"
        );
        assert_eq!(
            starter(&registry, &own),
            Some(OperationStarterJob {
                job_id: own.to_string(),
            })
        );

        // The host's start of a background job on the same registry.
        let hosts = manager
            .spawn_job_for_call("printf host", None, 5, "host-call")
            .await
            .expect("the host's start");
        let hosts_end = ended(&registry, &hosts).await;
        assert_eq!(hosts_end.status, OperationStatus::Completed);
        assert_eq!(starter(&registry, &hosts), None);

        // The session tool's own monitor: its declared delivery governs it.
        let monitor = manager
            .spawn_monitor_for_call_in_run_entering(
                "printf '%s\\n' '{\"type\":\"complete\"}'",
                None,
                5,
                JobCall::OutsideRound("monitor-call", None),
                MonitorStartOptions::default(),
                None,
            )
            .await
            .expect("the session tool's own monitor");
        ended(&registry, &monitor).await;
        assert_eq!(starter(&registry, &monitor), None);

        // The agent's own job whose worker is lost while the registration
        // that started it lives: the job as the store holds it after a claim
        // whose lease ran out, its operation held with the starter fact as
        // the agent's start left it. The pass withdraws, then fails it.
        let lost = service
            .submit(shell_job(&session_id, "lost-worker"))
            .await
            .expect("submit");
        service
            .claim_attempt(
                &lost.job_id,
                AttemptClaim::new(
                    WorkerId::new("worker-before-loss").expect("worker"),
                    10,
                    10_000,
                    RunnerHandleRef::new("pid-before-loss").expect("handle"),
                ),
            )
            .await
            .expect("claim");
        let lost_id = JobId::from_string(lost.job_id.as_str());
        let lost_operation = manager.register_operation(&lost_id).expect("register");
        registry
            .declare_operation_starter_job(&lost_operation, lost_id.as_ref())
            .expect("declare");
        manager.ensure_recovered().await.expect("recovery pass");
        assert_eq!(
            service
                .get(&lost.job_id)
                .await
                .expect("read")
                .expect("job")
                .phase,
            JobPhase::WorkerLost
        );
        let lost_end = ended(&registry, &lost_id).await;
        assert_eq!(lost_end.status, OperationStatus::Failed);
        assert_eq!(
            starter(&registry, &lost_id),
            None,
            "a lost worker in the registration that started the job continues nothing"
        );

        // The agent's own job that no attempt is running (still queued),
        // ended by the cancel entry itself: withdrawn, then cancelled.
        let queued = service
            .submit(shell_job(&session_id, "queued-then-cancelled"))
            .await
            .expect("submit");
        let queued_id = JobId::from_string(queued.job_id.as_str());
        let queued_operation = manager.register_operation(&queued_id).expect("register");
        registry
            .declare_operation_starter_job(&queued_operation, queued_id.as_ref())
            .expect("declare");
        manager
            .cancel_job_entering(&queued_id, None)
            .await
            .expect("the cancel entry ends the queued job");
        let queued_end = ended(&registry, &queued_id).await;
        assert_eq!(queued_end.status, OperationStatus::Cancelled);
        assert_eq!(
            starter(&registry, &queued_id),
            None,
            "an end applied by the cancel entry continues nothing"
        );

        // The agent's own job whose worker is lost after a cancel was
        // requested: the pass cancels it in the store and applies that
        // cancellation. No attempt observed it: withdrawn, then cancelled.
        let lost_cancelled = service
            .submit(shell_job(&session_id, "lost-worker-cancel-requested"))
            .await
            .expect("submit");
        service
            .claim_attempt(
                &lost_cancelled.job_id,
                AttemptClaim::new(
                    WorkerId::new("worker-before-loss-2").expect("worker"),
                    10,
                    10_000,
                    RunnerHandleRef::new("pid-before-loss-2").expect("handle"),
                ),
            )
            .await
            .expect("claim");
        let lost_cancelled_id = JobId::from_string(lost_cancelled.job_id.as_str());
        let lost_cancelled_operation = manager
            .register_operation(&lost_cancelled_id)
            .expect("register");
        registry
            .declare_operation_starter_job(&lost_cancelled_operation, lost_cancelled_id.as_ref())
            .expect("declare");
        service
            .request_cancel(&lost_cancelled.job_id)
            .await
            .expect("request the cancel");
        manager.ensure_recovered().await.expect("recovery pass");
        let lost_cancelled_end = ended(&registry, &lost_cancelled_id).await;
        assert_eq!(lost_cancelled_end.status, OperationStatus::Cancelled);
        assert_eq!(
            starter(&registry, &lost_cancelled_id),
            None,
            "a cancellation no attempt observed continues nothing"
        );

        // The window between a live attempt's durable settlement and its own
        // projection: the agent's own job is durably succeeded, as its
        // attempt settled it, while its operation, held with the starter
        // fact, has not been ended yet. A recovery pass that runs in that
        // window applies the attempt's own end: only the attempt that holds
        // the job's fence can settle it as succeeded, so the fact stays and
        // the agent keeps its turn, whichever of the two applies the end.
        let raced = service
            .submit(shell_job(&session_id, "settled-not-yet-projected"))
            .await
            .expect("submit");
        let claimed_at_ms = unix_time_ms();
        let claim = service
            .claim_attempt(
                &raced.job_id,
                AttemptClaim::new(
                    WorkerId::new("live-attempt").expect("worker"),
                    claimed_at_ms,
                    claimed_at_ms + 60_000,
                    RunnerHandleRef::new("pid-live-attempt").expect("handle"),
                ),
            )
            .await
            .expect("claim");
        let raced_id = JobId::from_string(raced.job_id.as_str());
        let raced_operation = manager.register_operation(&raced_id).expect("register");
        registry
            .declare_operation_starter_job(&raced_operation, raced_id.as_ref())
            .expect("declare");
        service
            .complete_attempt(
                &raced.job_id,
                AttemptWriteAuthority::from(&claim),
                unix_time_ms(),
                None,
            )
            .await
            .expect("the live attempt settles the job durably");
        manager.ensure_recovered().await.expect("recovery pass");
        let raced_end = ended(&registry, &raced_id).await;
        assert_eq!(raced_end.status, OperationStatus::Completed);
        assert_eq!(
            starter(&registry, &raced_id),
            Some(OperationStarterJob {
                job_id: raced_id.to_string(),
            }),
            "a pass that applied the attempt's own settlement first keeps the agent's turn"
        );

        // A replaced registration: another registry, another manager on the
        // same durable jobs. Its recovery pass registers what it finds ended
        // and declares nothing.
        let replaced_registry = Arc::new(RuntimeOpsLifecycleRegistry::new());
        let replaced = JobManager::new(config)
            .bind_canonical_async_ops(session_id, replaced_registry.clone())
            .with_durable_job_runtime(runtime);
        replaced.ensure_recovered().await.expect("recovery pass");
        let own_again = ended(&replaced_registry, &own).await;
        assert_eq!(own_again.status, OperationStatus::Completed);
        assert_eq!(
            starter(&replaced_registry, &own),
            None,
            "the recovery pass registered the agent's own ended job without the starter fact"
        );
        assert_eq!(starter(&replaced_registry, &lost_id), None);
    }

    /// The shell tool chooses the start by the call it is given. A call with
    /// a provider call id is the session tool's own start and declares the
    /// starter job; a direct call without one takes the host's route under a
    /// key of its own and declares none. Both run the text given on `stdin`.
    #[tokio::test]
    async fn a_direct_shell_call_without_a_call_id_runs_its_text_as_the_hosts_start() {
        use meerkat_core::ops_lifecycle::OperationStarterJob;

        let temp = TempDir::new().expect("tempdir");
        let session_id = SessionId::new();
        let (runtime, _job_store, config) = durable_fixture(&temp, session_id.clone());
        let registry = Arc::new(RuntimeOpsLifecycleRegistry::new());
        let manager = Arc::new(
            JobManager::new(config.clone())
                .bind_canonical_async_ops(session_id, registry.clone())
                .with_durable_job_runtime(runtime),
        );
        let tool = crate::builtin::shell::ShellTool::with_job_manager(config, manager.clone());
        let background =
            |text: &str| serde_json::json!({ "command": "cat", "stdin": text, "background": true });
        let job_of = |output: crate::builtin::ToolOutput| {
            let receipt = output.into_json().expect("a background call answers JSON");
            JobId::from_string(
                receipt["job_id"]
                    .as_str()
                    .expect("the receipt names the job"),
            )
        };

        let direct = job_of(
            tool.call_with_tool_call_id(background("direct text\n"), None, None)
                .await
                .expect("a direct call without a call id starts its job"),
        );
        let own = job_of(
            tool.call_with_tool_call_id(background("own text\n"), Some("own-call"), None)
                .await
                .expect("the session tool's own call starts its job"),
        );

        for (job_id, text) in [(&direct, "direct text\n"), (&own, "own text\n")] {
            let completed = tokio::time::timeout(Duration::from_secs(20), async {
                loop {
                    let status = manager
                        .get_status(job_id)
                        .await
                        .expect("status")
                        .expect("job");
                    if matches!(status.status, JobStatus::Completed { .. }) {
                        break status;
                    }
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            })
            .await
            .expect("the job completes");
            let JobStatus::Completed { stdout, .. } = &completed.status else {
                panic!("the job must complete: {completed:?}");
            };
            assert_eq!(stdout, text, "the job ran the text its call gave");
        }

        let starter = |job_id: &JobId| {
            registry
                .classify_operation_starter_continuation(&operation_id_for_job(job_id))
                .expect("classify")
        };
        assert_eq!(
            starter(&direct),
            None,
            "a direct call without a call id is the host's start: its job's end wakes nobody"
        );
        assert_eq!(
            starter(&own),
            Some(OperationStarterJob {
                job_id: own.to_string(),
            }),
            "the call with a provider call id is the session tool's own start"
        );
    }

    #[tokio::test]
    async fn completed_shell_result_survives_manager_reconstruction() {
        let temp = TempDir::new().expect("tempdir");
        let session_id = SessionId::new();
        // The strict store refuses any shell artifact that is not base64, as
        // a gateway's base64 adapter does.
        let (runtime, job_store, config) = strict_durable_fixture(&temp, session_id.clone());
        let registry: Arc<dyn OpsLifecycleRegistry> = Arc::new(RuntimeOpsLifecycleRegistry::new());
        let manager = JobManager::new(config.clone())
            .bind_canonical_async_ops(session_id.clone(), registry)
            .with_durable_job_runtime(runtime.clone());
        let job_id = manager
            .spawn_job_for_call("printf durable-shell", None, 5, "tool-call-1")
            .await
            .expect("spawn");
        let replayed_job_id = manager
            .spawn_job_for_call("printf durable-shell", None, 5, "tool-call-1")
            .await
            .expect("replayed spawn");
        assert_eq!(replayed_job_id, job_id);

        let completed = tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                let status = manager
                    .get_status(&job_id)
                    .await
                    .expect("status")
                    .expect("job");
                if matches!(status.status, JobStatus::Completed { .. }) {
                    break status;
                }
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("completion");
        assert!(matches!(
            completed.status,
            JobStatus::Completed { ref stdout, .. } if stdout == "durable-shell"
        ));

        drop(manager);
        let reopened = JobManager::new(config)
            .bind_canonical_async_ops(session_id, Arc::new(RuntimeOpsLifecycleRegistry::new()))
            .with_durable_job_runtime(runtime);
        let restored = reopened
            .get_status(&job_id)
            .await
            .expect("reopened status")
            .expect("reopened job");
        assert!(matches!(
            restored.status,
            JobStatus::Completed { ref stdout, .. } if stdout == "durable-shell"
        ));
        assert_eq!(
            job_store
                .list_for_origin("test-realm", &reopened.owner_bridge_session_id, 10)
                .await
                .expect("list")
                .len(),
            1
        );
    }

    /// A shell job completed before artifacts were base64 encoded keeps its
    /// literal records. After a reopen its status still reads them, and a
    /// replay of the same call with the same arguments is the same job with
    /// no added attempt, while changed arguments under that call stay
    /// refused.
    #[tokio::test]
    async fn completed_legacy_shell_record_survives_reopen_and_its_call_replays_to_the_same_job() {
        let temp = TempDir::new().expect("tempdir");
        let session_id = SessionId::new();
        let tool_call_id = "legacy-completed-call";
        let command = "printf legacy-shell";
        let (_, job_store, config) = strict_durable_fixture(&temp, session_id.clone());
        let runner_spec = shell_call_runner_spec(&config, command).await;
        let spec_blob = plant_shell_artifact(
            &temp,
            SHELL_RUNNER_MEDIA_TYPE,
            &runner_spec,
            PlantedEncoding::LegacyLiteral,
        )
        .await;
        let result_blob = plant_shell_artifact(
            &temp,
            SHELL_RESULT_MEDIA_TYPE,
            &ShellResultRecord {
                exit_code: Some(0),
                stdout: "legacy-shell".to_string(),
                stderr: String::new(),
                duration_secs: 0.5,
            },
            PlantedEncoding::LegacyLiteral,
        )
        .await;
        let service = DetachedJobService::new(job_store.clone());
        let committed = service
            .submit(shell_call_job_spec(&session_id, tool_call_id, &spec_blob))
            .await
            .expect("legacy submission");
        let claim = service
            .claim_attempt(
                &committed.job_id,
                AttemptClaim::new(
                    WorkerId::new("legacy-worker").expect("worker"),
                    1,
                    60_000,
                    RunnerHandleRef::new("legacy-handle").expect("handle"),
                ),
            )
            .await
            .expect("legacy claim");
        service
            .complete_attempt(
                &committed.job_id,
                AttemptWriteAuthority::from(&claim),
                2,
                Some(JobResultRef::new(result_blob.blob_id.to_string()).expect("result ref")),
            )
            .await
            .expect("legacy completion");
        drop(service);
        drop(job_store);

        let (runtime, job_store, config) = strict_durable_fixture(&temp, session_id.clone());
        let service = DetachedJobService::new(job_store.clone());
        let manager = JobManager::new(config)
            .bind_canonical_async_ops(
                session_id.clone(),
                Arc::new(RuntimeOpsLifecycleRegistry::new()),
            )
            .with_durable_job_runtime(runtime);
        let public_id = JobId::from_string(committed.job_id.as_str());
        let restored = manager
            .get_status(&public_id)
            .await
            .expect("legacy status")
            .expect("legacy job");
        assert!(matches!(
            restored.status,
            JobStatus::Completed { ref stdout, .. } if stdout == "legacy-shell"
        ));

        let replayed = manager
            .spawn_job_for_call(command, None, 5, tool_call_id)
            .await
            .expect("replay of the legacy call");
        assert_eq!(replayed.to_string(), committed.job_id.as_str());
        let snapshot = service
            .get(&committed.job_id)
            .await
            .expect("read")
            .expect("job");
        assert_eq!(snapshot.attempt_count, 1);
        assert_eq!(
            snapshot.current_attempt_id.as_ref(),
            Some(&claim.attempt_id)
        );
        assert!(matches!(
            snapshot.terminal_result,
            Some(JobTerminalResult::Succeeded { .. })
        ));

        let refused = manager
            .spawn_job_for_call("printf changed-arguments", None, 5, tool_call_id)
            .await
            .expect_err("changed arguments under the same call stay refused");
        assert!(
            refused.to_string().contains("different specification"),
            "{refused}"
        );
        let after = service
            .get(&committed.job_id)
            .await
            .expect("read")
            .expect("job");
        assert_eq!(after.attempt_count, 1);
        assert_eq!(after.revision, snapshot.revision);
        assert_eq!(
            job_store
                .list_for_origin("test-realm", &session_id, 10)
                .await
                .expect("list")
                .len(),
            1
        );
    }

    /// #1790: a shell job admitted with the delivery address of the mob
    /// member whose session ran it is the job a replay of the same call
    /// joins after that member moved to a successor session, when the replay
    /// no longer derives the address: the store refuses the replay without it
    /// as another submission, and the conflict path adopts the admitted
    /// job's origin member along with its recorded specification.
    #[tokio::test]
    async fn a_replay_without_the_origin_member_joins_the_admitted_shell_job() {
        let temp = TempDir::new().expect("tempdir");
        let session_id = SessionId::new();
        let tool_call_id = "member-completed-call";
        let command = "printf member-shell";
        let (_, job_store, config) = strict_durable_fixture(&temp, session_id.clone());
        let runner_spec = shell_call_runner_spec(&config, command).await;
        let spec_blob = plant_shell_artifact(
            &temp,
            SHELL_RUNNER_MEDIA_TYPE,
            &runner_spec,
            PlantedEncoding::Base64,
        )
        .await;
        let result_blob = plant_shell_artifact(
            &temp,
            SHELL_RESULT_MEDIA_TYPE,
            &ShellResultRecord {
                exit_code: Some(0),
                stdout: "member-shell".to_string(),
                stderr: String::new(),
                duration_secs: 0.5,
            },
            PlantedEncoding::Base64,
        )
        .await;
        let member =
            meerkat_jobs::OriginMemberId::new("rt:member:team:worker:1").expect("member id");
        let service = DetachedJobService::new(job_store.clone());
        let committed = service
            .submit(
                shell_call_job_spec(&session_id, tool_call_id, &spec_blob)
                    .with_origin_member_id(member.clone()),
            )
            .await
            .expect("member submission");
        let claim = service
            .claim_attempt(
                &committed.job_id,
                AttemptClaim::new(
                    WorkerId::new("member-worker").expect("worker"),
                    1,
                    60_000,
                    RunnerHandleRef::new("member-handle").expect("handle"),
                ),
            )
            .await
            .expect("member claim");
        service
            .complete_attempt(
                &committed.job_id,
                AttemptWriteAuthority::from(&claim),
                2,
                Some(JobResultRef::new(result_blob.blob_id.to_string()).expect("result ref")),
            )
            .await
            .expect("member completion");

        let (runtime, job_store, config) = strict_durable_fixture(&temp, session_id.clone());
        let manager = JobManager::new(config)
            .bind_canonical_async_ops(
                session_id.clone(),
                Arc::new(RuntimeOpsLifecycleRegistry::new()),
            )
            .with_durable_job_runtime(runtime);
        let replayed = manager
            .spawn_job_for_call(command, None, 5, tool_call_id)
            .await
            .expect("the replay joins the admitted job");
        assert_eq!(replayed.to_string(), committed.job_id.as_str());
        let jobs = job_store
            .list_for_origin("test-realm", &session_id, 10)
            .await
            .expect("list");
        assert_eq!(jobs.len(), 1);
        assert_eq!(jobs[0].spec.origin_member_id, Some(member));
        assert_eq!(jobs[0].machine_state.attempt_count, 1);
    }

    #[tokio::test]
    async fn shell_schema_offers_background_only_with_a_durable_binding() {
        use crate::builtin::BuiltinTool;
        use crate::builtin::shell::ShellTool;

        let temp = TempDir::new().expect("tempdir");
        let session_id = SessionId::new();
        let (runtime, _job_store, config) = durable_fixture(&temp, session_id.clone());
        let bound = JobManager::new(config.clone())
            .bind_canonical_async_ops(
                session_id.clone(),
                Arc::new(RuntimeOpsLifecycleRegistry::new()),
            )
            .with_durable_job_runtime(runtime);
        assert!(bound.exports_canonical_async_ops());
        let schema = ShellTool::with_job_manager(config.clone(), Arc::new(bound))
            .def()
            .input_schema;
        assert_eq!(schema["properties"]["background"]["type"], "boolean");

        // An operation binding without durable stores cannot run background
        // jobs, so the mode stays hidden.
        let unbound = JobManager::new(config.clone())
            .bind_canonical_async_ops(session_id, Arc::new(RuntimeOpsLifecycleRegistry::new()));
        let schema = ShellTool::with_job_manager(config, Arc::new(unbound))
            .def()
            .input_schema;
        assert!(schema["properties"].get("background").is_none());
    }

    #[tokio::test]
    async fn background_output_keeps_head_and_tail_within_the_configured_cap() {
        let temp = TempDir::new().expect("tempdir");
        let session_id = SessionId::new();
        let (runtime, _job_store, mut config) = durable_fixture(&temp, session_id.clone());
        config.max_output_chars = 1_000;
        let manager = JobManager::new(config.clone())
            .bind_canonical_async_ops(
                session_id.clone(),
                Arc::new(RuntimeOpsLifecycleRegistry::new()),
            )
            .with_durable_job_runtime(runtime.clone());
        // Line N of the output is the number N.
        let command = "i=1; while [ $i -le 5000 ]; do echo $i; i=$((i+1)); done";
        let job_id = manager
            .spawn_job_for_call(command, None, 30, "tool-call-long-output")
            .await
            .expect("spawn");
        let completed = tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                let status = manager
                    .get_status(&job_id)
                    .await
                    .expect("status")
                    .expect("job");
                if matches!(status.status, JobStatus::Completed { .. }) {
                    break status;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("completion");
        let JobStatus::Completed { stdout, .. } = &completed.status else {
            panic!("job must complete: {completed:?}");
        };
        assert!(stdout.starts_with("1\n2\n3\n"), "{stdout}");
        assert!(stdout.ends_with("\n4999\n5000\n"), "{stdout}");
        assert!(stdout.contains(" of 5000 omitted ("), "{stdout}");
        assert!(stdout.contains("the head ends at line "), "{stdout}");
        assert!(
            stdout.chars().count() < 1_600,
            "the cap bounds the retained output: {} chars",
            stdout.chars().count()
        );

        // shell_job_status shows compact text, not the JSON envelope.
        let text = completed.render_for_model();
        assert!(
            text.starts_with(&format!("job {job_id} completed: exit code 0 (")),
            "{text}"
        );
        assert!(text.contains("s)\n1\n2\n3\n"), "{text}");
        assert!(!text.contains("\"stdout\"") && !text.contains("placement"));

        // The completion notice detail is the same rendering, not a Debug dump
        // of the status.
        let operation_id = manager
            .canonical_operation_for_job(&job_id)
            .expect("canonical operation");
        let detail = loop {
            match manager.enrich(&operation_id) {
                CompletionEnrichment::Found(data) => break data.detail,
                CompletionEnrichment::Busy => tokio::task::yield_now().await,
                CompletionEnrichment::Missing => panic!("completed job must enrich"),
            }
        };
        assert!(detail.starts_with("exit code 0 ("), "{detail}");
        assert!(detail.ends_with("\n4999\n5000"), "{detail}");
        assert!(!detail.contains("Completed {"), "{detail}");

        // The durable result holds the bounded output across restart.
        drop(manager);
        let reopened = JobManager::new(config)
            .bind_canonical_async_ops(session_id, Arc::new(RuntimeOpsLifecycleRegistry::new()))
            .with_durable_job_runtime(runtime);
        let restored = reopened
            .get_status(&job_id)
            .await
            .expect("reopened status")
            .expect("reopened job");
        assert!(matches!(
            &restored.status,
            JobStatus::Completed { stdout: restored_stdout, .. } if restored_stdout == stdout
        ));
    }

    #[tokio::test]
    async fn framed_monitor_notifies_checkpoints_and_continues_until_explicit_completion() {
        let temp = TempDir::new().expect("tempdir");
        let session_id = SessionId::new();
        let (runtime, job_store, config) = durable_fixture(&temp, session_id.clone());
        let service = DetachedJobService::new(job_store.clone());
        let manager = JobManager::new(config)
            .bind_canonical_async_ops(session_id, Arc::new(RuntimeOpsLifecycleRegistry::new()))
            .with_durable_job_runtime(runtime);
        let command = concat!(
            "printf '%s\\n' ",
            "'{\"type\":\"notify\",\"key\":\"release:v1\",\"message\":\"v1\"}' ",
            "'{\"type\":\"checkpoint\",\"value\":\"etag:v1\"}'; ",
            "sleep 0.05; ",
            "printf '%s\\n' ",
            "'{\"type\":\"notify\",\"key\":\"release:v2\",\"message\":\"v2\"}' ",
            "'{\"type\":\"complete\"}'"
        );
        let public_job_id = manager
            .spawn_monitor_for_call(
                command,
                None,
                5,
                "monitor-call-1",
                MonitorStartOptions {
                    restart_class: RestartClass::CheckpointResumable,
                    ..MonitorStartOptions::default()
                },
            )
            .await
            .expect("spawn monitor");
        let job_id = meerkat_jobs::JobId::new(public_job_id.to_string()).expect("domain job id");

        tokio::time::timeout(Duration::from_secs(15), async {
            loop {
                let snapshot = service.get(&job_id).await.expect("read").expect("job");
                if !snapshot.outbox.is_empty() && snapshot.checkpoint_ref.is_some() {
                    assert!(
                        snapshot.terminal_result.is_none(),
                        "a notification frame alone must not terminalize the monitor"
                    );
                    assert_eq!(
                        snapshot.checkpoint_ref.as_ref().map(|value| value.as_str()),
                        Some("etag:v1")
                    );
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("first notification");

        let completion = tokio::time::timeout(Duration::from_secs(15), async {
            loop {
                let snapshot = service.get(&job_id).await.expect("read").expect("job");
                if snapshot.terminal_result.is_some() {
                    break snapshot;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await;
        let completed = match completion {
            Ok(snapshot) => snapshot,
            Err(_) => {
                let snapshot = service
                    .get(&job_id)
                    .await
                    .expect("read timed-out monitor")
                    .expect("timed-out monitor job");
                let active = manager
                    .active_attempts
                    .lock()
                    .await
                    .contains_key(&public_job_id);
                let stored = job_store
                    .get(&job_id)
                    .await
                    .expect("read timed-out stored monitor")
                    .expect("timed-out stored monitor job");
                panic!(
                    "monitor completion timed out; active={active}; snapshot={snapshot:?}; stored={stored:?}"
                );
            }
        };
        assert_eq!(completed.attempt_count, 1);
        assert_eq!(completed.current_fence.get(), 1);
        assert_eq!(completed.outbox.len(), 3);
        assert!(matches!(
            &completed.outbox[0].payload,
            meerkat_jobs::JobOutboxPayload::Notification(notification)
                if notification.idempotency_key() == "release:v1"
        ));
        assert!(matches!(
            &completed.outbox[1].payload,
            meerkat_jobs::JobOutboxPayload::Notification(notification)
                if notification.idempotency_key() == "release:v2"
        ));
        assert!(matches!(
            &completed.outbox[2].payload,
            meerkat_jobs::JobOutboxPayload::Terminal(JobTerminalResult::Succeeded { .. })
        ));
    }

    #[test]
    fn a_configured_value_that_ends_with_line_ends_is_kept_out_without_them_too() {
        let temp = TempDir::new().expect("tempdir");
        let mut config = ShellConfig::with_project_root(temp.path().to_path_buf());
        config
            .env_vars
            .insert("ROW_TOKEN".into(), "row-canary-51ac\r\n".into());
        config
            .env_vars
            .insert("ROW_PLAIN".into(), "row-plain-88d".into());
        assert_eq!(
            configured_redactions(&config),
            ["row-canary-51ac\r\n", "row-canary-51ac", "row-plain-88d"],
            "longest first: the value, the value without its line ends, the value that has none"
        );
    }

    #[tokio::test]
    async fn resolved_monitor_credentials_are_redacted_without_entering_durable_spec_or_output() {
        let temp = TempDir::new().expect("tempdir");
        let session_id = SessionId::new();
        let (runtime, job_store, mut config) = durable_fixture(&temp, session_id.clone());
        let secret = "credential-redaction-canary-7f4c";
        config
            .env_vars
            .insert("MONITOR_TEST_TOKEN".into(), secret.into());
        let service = DetachedJobService::new(job_store.clone());
        let blob_store = runtime.blob_store.clone();
        let manager = JobManager::new(config)
            .bind_canonical_async_ops(session_id, Arc::new(RuntimeOpsLifecycleRegistry::new()))
            .with_durable_job_runtime(runtime);
        let command = concat!(
            "printf '%s\\n' ",
            "\"{\\\"type\\\":\\\"notify\\\",\\\"key\\\":\\\"key:$MONITOR_TEST_TOKEN\\\",",
            "\\\"message\\\":\\\"body:$MONITOR_TEST_TOKEN\\\"}\" ",
            "\"diagnostic:$MONITOR_TEST_TOKEN\" ",
            "'{\"type\":\"complete\"}'; ",
            "printf 'stderr:%s\\n' \"$MONITOR_TEST_TOKEN\" >&2"
        );
        let public_job_id = manager
            .spawn_monitor_for_call(
                command,
                None,
                5,
                "monitor-redaction-call",
                MonitorStartOptions::default(),
            )
            .await
            .expect("spawn monitor");
        let job_id = meerkat_jobs::JobId::new(public_job_id.to_string()).expect("domain job id");
        let completion = tokio::time::timeout(Duration::from_mins(1), async {
            loop {
                let snapshot = service.get(&job_id).await.expect("read").expect("job");
                if snapshot.terminal_result.is_some() {
                    break snapshot;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await;
        let completed = match completion {
            Ok(snapshot) => snapshot,
            Err(_) => {
                let snapshot = service
                    .get(&job_id)
                    .await
                    .expect("read timed-out monitor")
                    .expect("timed-out monitor job");
                let active = manager
                    .active_attempts
                    .lock()
                    .await
                    .contains_key(&public_job_id);
                let stored = job_store
                    .get(&job_id)
                    .await
                    .expect("read timed-out stored monitor")
                    .expect("timed-out stored monitor job");
                panic!(
                    "monitor completion timed out; active={active}; snapshot={snapshot:?}; stored={stored:?}"
                );
            }
        };

        let stored = job_store
            .get(&job_id)
            .await
            .expect("stored job")
            .expect("job");
        assert!(
            stored
                .progress
                .as_ref()
                .is_none_or(|progress| !progress.detail.contains(secret))
        );
        let notification = stored
            .outbox
            .iter()
            .find_map(|entry| match &entry.payload {
                meerkat_jobs::JobOutboxPayload::Notification(notification) => Some(notification),
                meerkat_jobs::JobOutboxPayload::Terminal(_) => None,
            })
            .expect("notification");
        assert!(!notification.idempotency_key().contains(secret));
        assert!(!notification.title().contains(secret));
        assert!(!notification.body().contains(secret));
        assert!(notification.body().contains("[REDACTED]"));

        let runner_blob_id = BlobId::new(
            stored
                .spec
                .runner_specification_ref
                .as_ref()
                .expect("runner spec")
                .as_str(),
        );
        let runner_blob = blob_store.get(&runner_blob_id).await.expect("runner blob");
        assert!(!written_shell_artifact_json(&runner_blob).contains(secret));

        let result_ref = match completed.terminal_result.expect("terminal result") {
            JobTerminalResult::Succeeded {
                result_ref: Some(result_ref),
            } => result_ref,
            other => panic!("unexpected terminal result: {other:?}"),
        };
        let result_blob = blob_store
            .get(&BlobId::new(result_ref.as_str()))
            .await
            .expect("result blob");
        let result_json = written_shell_artifact_json(&result_blob);
        assert!(!result_json.contains(secret));
        assert!(result_json.contains("[REDACTED]"));
    }

    #[tokio::test]
    async fn resolved_monitor_credential_literal_is_rejected_before_job_or_spec_persistence() {
        let temp = TempDir::new().expect("tempdir");
        let session_id = SessionId::new();
        let (runtime, job_store, mut config) = durable_fixture(&temp, session_id.clone());
        let secret = "credential-persistence-canary-94d1";
        config
            .env_vars
            .insert("MONITOR_TEST_TOKEN".into(), secret.into());
        let manager = JobManager::new(config)
            .bind_canonical_async_ops(
                session_id.clone(),
                Arc::new(RuntimeOpsLifecycleRegistry::new()),
            )
            .with_durable_job_runtime(runtime);
        let error = manager
            .spawn_monitor_for_call(
                &format!("printf '%s\\n' '{secret}'"),
                None,
                5,
                "monitor-secret-literal",
                MonitorStartOptions::default(),
            )
            .await
            .expect_err("resolved literal must fail closed");
        assert!(error.to_string().contains("resolved environment value"));
        assert!(
            job_store
                .list_for_origin("test-realm", &session_id, 10)
                .await
                .expect("list")
                .is_empty()
        );
    }

    #[tokio::test]
    async fn explicit_completion_cannot_deadlock_behind_post_complete_stdout_flood() {
        let temp = TempDir::new().expect("tempdir");
        let session_id = SessionId::new();
        let (runtime, job_store, config) = durable_fixture(&temp, session_id.clone());
        let service = DetachedJobService::new(job_store);
        let manager = JobManager::new(config)
            .bind_canonical_async_ops(session_id, Arc::new(RuntimeOpsLifecycleRegistry::new()))
            .with_durable_job_runtime(runtime);
        let public_job_id = manager
            .spawn_monitor_for_call(
                "printf '%s\\n' '{\"type\":\"complete\"}'; \
                 i=0; while test \"$i\" -lt 200; do printf 'after-complete-%s\\n' \"$i\"; \
                 i=$((i + 1)); done",
                None,
                5,
                "monitor-complete-flood",
                MonitorStartOptions::default(),
            )
            .await
            .expect("spawn monitor");
        let job_id = meerkat_jobs::JobId::new(public_job_id.to_string()).expect("domain job id");
        tokio::time::timeout(Duration::from_mins(1), async {
            loop {
                let snapshot = service.get(&job_id).await.expect("read").expect("job");
                if snapshot.terminal_result.is_some() {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("explicit completion must not deadlock");
    }

    #[tokio::test]
    async fn line_protocol_refuses_restart_classes_that_cannot_preserve_line_identity() {
        let temp = TempDir::new().expect("tempdir");
        let session_id = SessionId::new();
        let (runtime, job_store, config) = durable_fixture(&temp, session_id.clone());
        let manager = JobManager::new(config)
            .bind_canonical_async_ops(
                session_id.clone(),
                Arc::new(RuntimeOpsLifecycleRegistry::new()),
            )
            .with_durable_job_runtime(runtime);
        let error = manager
            .spawn_monitor_for_call(
                "printf 'notification\\n'",
                None,
                5,
                "line-restart",
                MonitorStartOptions {
                    protocol: MonitorOutputProtocol::Lines,
                    restart_class: RestartClass::Replayable,
                    ..MonitorStartOptions::default()
                },
            )
            .await
            .expect_err("line restart must fail closed");
        assert!(error.to_string().contains("non-resumable"));
        assert!(
            job_store
                .list_for_origin("test-realm", &session_id, 10)
                .await
                .expect("list")
                .is_empty()
        );
    }

    #[tokio::test]
    async fn checkpoint_monitor_recovery_claims_once_after_loss_and_resumes_from_committed_state() {
        for encoding in [PlantedEncoding::LegacyLiteral, PlantedEncoding::Base64] {
            checkpoint_monitor_recovery_case(encoding).await;
        }
    }

    /// One recovered checkpoint monitor over the strict store, whose runner
    /// specification was recorded in `encoding`. Its completion writes a
    /// result through the strict store, so the result writer is covered too.
    async fn checkpoint_monitor_recovery_case(encoding: PlantedEncoding) {
        let temp = TempDir::new().expect("tempdir");
        let session_id = SessionId::new();
        let (runtime, job_store, config) = strict_durable_fixture(&temp, session_id.clone());
        let service = DetachedJobService::new(job_store);
        let resolved_dir = config
            .default_working_dir_async()
            .await
            .expect("working dir");
        let placement = config
            .execution_placement_for_working_dir_async(&resolved_dir)
            .await
            .expect("placement");
        let command = concat!(
            "test \"$MEERKAT_MONITOR_CHECKPOINT\" = 'baseline:v1' || exit 9; ",
            "printf '%s\\n' ",
            "'{\"type\":\"progress\",\"cursor\":10,\"message\":\"resumed\"}' ",
            "'{\"type\":\"notify\",\"key\":\"observation:v2\",\"message\":\"v2\"}' ",
            "'{\"type\":\"checkpoint\",\"value\":\"baseline:v2\"}' ",
            "'{\"type\":\"notify\",\"key\":\"observation:v3\",\"message\":\"v3\"}' ",
            "'{\"type\":\"checkpoint\",\"value\":\"baseline:v3\"}' ",
            "'{\"type\":\"complete\"}'"
        );
        let runner_spec = ShellRunnerSpecification {
            command: command.to_string(),
            working_dir: resolved_dir.display().to_string(),
            placement,
            timeout_secs: 5,
            stdin: None,
            monitor: Some(MonitorRunnerSpecification {
                protocol: MonitorOutputProtocol::FramedJsonl,
                limits: MonitorProtocolLimits::default(),
                delivery: meerkat_jobs::JobDeliveryKind::Record,
            }),
            secret_slots: BTreeSet::new(),
        };
        let blob =
            plant_shell_artifact(&temp, SHELL_RUNNER_MEDIA_TYPE, &runner_spec, encoding).await;
        let receipt = service
            .submit(
                JobSpec::new(
                    "test-realm",
                    session_id.clone(),
                    ExecutionIntentId::from_string("monitor-recovery-intent").expect("intent"),
                    InteractionLineageId::from_string("monitor-recovery-lineage").expect("lineage"),
                    ToolIdentity::new("monitor_start", "v1").expect("tool"),
                    RunnerIdentity::new("meerkat.monitor_script", "v1").expect("runner"),
                    RestartClass::CheckpointResumable,
                    CanonicalArgumentsHash::new(blob.blob_id.to_string()).expect("hash"),
                    JobSubmissionKey::new("monitor-recovery-submission").expect("key"),
                )
                .with_runner_specification_ref(
                    RunnerSpecificationRef::new(blob.blob_id.to_string()).expect("ref"),
                ),
            )
            .await
            .expect("submit");
        let first = service
            .claim_attempt(
                &receipt.job_id,
                AttemptClaim::new(
                    WorkerId::new("monitor-before-crash").expect("worker"),
                    1,
                    10,
                    RunnerHandleRef::new("inproc-monitor:lost").expect("handle"),
                ),
            )
            .await
            .expect("claim");
        service
            .record_checkpoint(
                &receipt.job_id,
                (&first).into(),
                meerkat_jobs::CheckpointRef::new("baseline:v1").expect("checkpoint"),
                2,
            )
            .await
            .expect("baseline");
        service
            .report_progress(
                &receipt.job_id,
                (&first).into(),
                JobProgress::new(9, "before restart").expect("progress"),
                3,
            )
            .await
            .expect("baseline progress");

        let manager = JobManager::new(config)
            .bind_canonical_async_ops(session_id, Arc::new(RuntimeOpsLifecycleRegistry::new()))
            .with_durable_job_runtime(runtime);
        manager.ensure_recovered().await.expect("recover and claim");
        let completed = tokio::time::timeout(Duration::from_secs(15), async {
            loop {
                let snapshot = service
                    .get(&receipt.job_id)
                    .await
                    .expect("read")
                    .expect("job");
                if snapshot.terminal_result.is_some() {
                    break snapshot;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("recovered monitor completion");
        assert_eq!(completed.attempt_count, 2);
        assert_eq!(completed.current_fence.get(), 2);
        assert_ne!(
            completed.current_attempt_id.as_ref(),
            Some(&first.attempt_id)
        );
        assert_eq!(
            completed
                .checkpoint_ref
                .as_ref()
                .map(|value| value.as_str()),
            Some("baseline:v3")
        );
        assert_eq!(
            completed.progress.as_ref().map(|progress| progress.cursor),
            Some(10)
        );
        let keys = completed
            .outbox
            .iter()
            .filter_map(|entry| match &entry.payload {
                meerkat_jobs::JobOutboxPayload::Notification(notification) => {
                    Some(notification.idempotency_key())
                }
                meerkat_jobs::JobOutboxPayload::Terminal(_) => None,
            })
            .collect::<Vec<_>>();
        assert_eq!(keys, vec!["observation:v2", "observation:v3"]);
        // The explicit completion persisted its result through the strict
        // store; a literal JSON result would have failed the monitor with
        // `monitor_result_persistence_failed` instead.
        assert!(
            matches!(
                completed.terminal_result,
                Some(JobTerminalResult::Succeeded {
                    result_ref: Some(_)
                })
            ),
            "{encoding:?}: {:?}",
            completed.terminal_result
        );
    }

    #[tokio::test]
    async fn settlement_converges_after_one_and_two_delivery_acknowledgement_cas_wins() {
        for acknowledgement_wins in 1..=2 {
            let temp = TempDir::new().expect("tempdir");
            let session_id = SessionId::new();
            let pausing_store = Arc::new(PausingHeartbeatStore::open(temp.path().join("jobs.db")));
            let (runtime, job_store, _config) = durable_fixture_with_store_and_projector(
                &temp,
                session_id.clone(),
                pausing_store.clone(),
                Arc::new(NoopDeliveryProjector),
            );
            let service = DetachedJobService::new(job_store);
            let receipt = service
                .submit(
                    test_monitor_job_spec(
                        &runtime,
                        session_id,
                        &format!("delivery-ack-race-{acknowledgement_wins}"),
                    )
                    .await,
                )
                .await
                .expect("submit");
            let claim = service
                .claim_attempt(
                    &receipt.job_id,
                    AttemptClaim::new(
                        WorkerId::new(format!("delivery-ack-worker-{acknowledgement_wins}"))
                            .expect("worker"),
                        1,
                        100,
                        RunnerHandleRef::new(format!(
                            "inproc-monitor:delivery-ack-{acknowledgement_wins}"
                        ))
                        .expect("handle"),
                    ),
                )
                .await
                .expect("claim");
            let write = AttemptWriteAuthority::from(&claim);
            for index in 0..acknowledgement_wins {
                let key = format!("delivery-ack:{acknowledgement_wins}:{index}");
                service
                    .emit_notification(
                        &receipt.job_id,
                        write.clone(),
                        2 + u64::try_from(index).expect("small index"),
                        JobNotification::new(
                            monitor_notification_id(&receipt.job_id, &key),
                            key,
                            "delivery acknowledgement race",
                            "pending",
                        )
                        .expect("notification"),
                    )
                    .await
                    .expect("seed pending delivery");
            }
            pausing_store.inject_delivery_ack_cas_wins(acknowledgement_wins);

            let settled = settle_attempt_after_containment(
                &service,
                &receipt.job_id,
                write,
                50,
                AttemptSettlement::Complete { result_ref: None },
            )
            .await
            .expect("settlement must converge after finite delivery acknowledgements");

            assert_eq!(
                settled.terminal_result,
                Some(JobTerminalResult::Succeeded { result_ref: None })
            );
            assert_eq!(
                pausing_store.terminal_ack_cas_wins.load(Ordering::SeqCst),
                acknowledgement_wins
            );
            assert_eq!(
                settled
                    .outbox
                    .iter()
                    .filter(|entry| matches!(
                        entry.payload,
                        meerkat_jobs::JobOutboxPayload::Notification(_)
                    ))
                    .filter(|entry| entry.applied)
                    .count(),
                acknowledgement_wins
            );
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn settlement_converges_after_timed_out_renewal_commits_late() {
        let temp = TempDir::new().expect("tempdir");
        let session_id = SessionId::new();
        let pausing_store = Arc::new(PausingHeartbeatStore::open(temp.path().join("jobs.db")));
        let (runtime, job_store, _config) = durable_fixture_with_store_and_projector(
            &temp,
            session_id.clone(),
            pausing_store.clone(),
            Arc::new(NoopDeliveryProjector),
        );
        let service = DetachedJobService::new(job_store);
        let receipt = service
            .submit(test_monitor_job_spec(&runtime, session_id, "late-renewal").await)
            .await
            .expect("submit");
        let claim = service
            .claim_attempt(
                &receipt.job_id,
                AttemptClaim::new(
                    WorkerId::new("late-renewal-worker").expect("worker"),
                    1,
                    100,
                    RunnerHandleRef::new("inproc-monitor:late-renewal").expect("handle"),
                ),
            )
            .await
            .expect("claim");
        let write = AttemptWriteAuthority::from(&claim);

        pausing_store.arm_heartbeat_pause();
        let renewal = tokio::spawn(renew_monitor_settlement_lease_bounded(
            service.clone(),
            receipt.job_id.clone(),
            write.clone(),
            20,
            200,
        ));
        tokio::time::timeout(
            Duration::from_secs(5),
            pausing_store.heartbeat_entered.notified(),
        )
        .await
        .expect("renewal should enter the deterministic store gate");
        let renewal_error = tokio::time::timeout(Duration::from_secs(5), renewal)
            .await
            .expect("bounded renewal should return")
            .expect("renewal task")
            .expect_err("blocked store write must exceed the settlement timeout");
        assert!(renewal_error.contains("exceeded"));

        pausing_store.arm_non_cancel_terminal_pause();
        let settle_service = service.clone();
        let settle_job_id = receipt.job_id.clone();
        let settlement = tokio::spawn(async move {
            settle_attempt_after_containment(
                &settle_service,
                &settle_job_id,
                write,
                30,
                AttemptSettlement::Fail {
                    code: "shell_timeout",
                    detail_ref: None,
                },
            )
            .await
        });
        tokio::time::timeout(
            Duration::from_secs(5),
            pausing_store.non_cancel_terminal_entered.notified(),
        )
        .await
        .expect("terminal write should enter the deterministic store gate");

        pausing_store.heartbeat_release.notify_one();
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                let stored = pausing_store
                    .inner
                    .get(&receipt.job_id)
                    .await
                    .expect("read")
                    .expect("job");
                if stored.machine_state.heartbeat_at_ms == Some(20) {
                    break;
                }
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("timed-out renewal must be allowed to commit late");
        pausing_store.non_cancel_terminal_release.notify_one();

        let settled = tokio::time::timeout(Duration::from_secs(5), settlement)
            .await
            .expect("settlement should converge")
            .expect("settlement task")
            .expect("late renewal must only cause a retry");
        assert_eq!(settled.phase, JobPhase::Failed);
        assert!(matches!(
            settled.terminal_result,
            Some(JobTerminalResult::Failed { ref code, .. })
                if code.as_str() == "shell_timeout"
        ));
        assert_eq!(
            settled
                .outbox
                .iter()
                .filter(|entry| matches!(
                    entry.payload,
                    meerkat_jobs::JobOutboxPayload::Terminal(_)
                ))
                .count(),
            1
        );
    }

    #[tokio::test]
    async fn committed_cancel_dominates_complete_and_fail_in_every_public_projection() {
        for proposed_terminal in ["complete", "fail"] {
            let temp = TempDir::new().expect("tempdir");
            let session_id = SessionId::new();
            let projector = Arc::new(RecordingDeliveryProjector::default());
            let (runtime, job_store, config) =
                durable_fixture_with_projector(&temp, session_id.clone(), projector.clone());
            let service = DetachedJobService::new(job_store);
            let receipt = service
                .submit(
                    test_monitor_job_spec(
                        &runtime,
                        session_id.clone(),
                        &format!("cancel-vs-{proposed_terminal}"),
                    )
                    .await,
                )
                .await
                .expect("submit");
            let claim = service
                .claim_attempt(
                    &receipt.job_id,
                    AttemptClaim::new(
                        WorkerId::new(format!("cancel-vs-{proposed_terminal}-worker"))
                            .expect("worker"),
                        1,
                        100,
                        RunnerHandleRef::new(format!(
                            "inproc-monitor:cancel-vs-{proposed_terminal}"
                        ))
                        .expect("handle"),
                    ),
                )
                .await
                .expect("claim");
            service
                .request_cancel(&receipt.job_id)
                .await
                .expect("commit cancellation");
            let settlement = match proposed_terminal {
                "complete" => AttemptSettlement::Complete { result_ref: None },
                "fail" => AttemptSettlement::Fail {
                    code: "shell_wait_failed",
                    detail_ref: None,
                },
                _ => unreachable!(),
            };
            let terminal = settle_attempt_after_containment(
                &service,
                &receipt.job_id,
                AttemptWriteAuthority::from(&claim),
                50,
                settlement,
            )
            .await
            .expect("committed cancellation must settle as cancelled");
            assert_eq!(terminal.terminal_result, Some(JobTerminalResult::Cancelled));
            assert!(terminal.outbox.iter().any(|entry| matches!(
                entry.payload,
                meerkat_jobs::JobOutboxPayload::Terminal(JobTerminalResult::Cancelled)
            )));

            let registry = Arc::new(RuntimeOpsLifecycleRegistry::new());
            let manager = JobManager::new(config)
                .bind_canonical_async_ops(session_id, registry.clone())
                .with_durable_job_runtime(runtime.clone());
            let public_job_id = JobId::from_string(receipt.job_id.as_str());
            let operation_id = manager
                .register_operation(&public_job_id)
                .expect("register operation");
            manager.projections.lock().await.insert(
                public_job_id.clone(),
                JobProjection {
                    view: BackgroundJob {
                        id: public_job_id.clone(),
                        command: proposed_terminal.to_string(),
                        working_dir: None,
                        placement: None,
                        timeout_secs: 5,
                        started_at_unix: unix_time_secs(),
                        status: JobStatus::Running {
                            started_at_unix: unix_time_secs(),
                        },
                    },
                },
            );
            let proposed_view = match proposed_terminal {
                "complete" => JobStatus::Completed {
                    exit_code: Some(0),
                    stdout: "optimistic success".to_string(),
                    stderr: String::new(),
                    duration_secs: 1.0,
                },
                "fail" => JobStatus::Failed {
                    error: "optimistic failure".to_string(),
                    duration_secs: 1.0,
                },
                _ => unreachable!(),
            };
            finalize_attempt_projection(
                &public_job_id,
                proposed_view,
                Ok(terminal),
                &runtime,
                &manager.projections,
                &*registry,
                &operation_id,
            )
            .await;

            let projected = manager
                .projections
                .lock()
                .await
                .get(&public_job_id)
                .expect("projection")
                .view
                .status
                .clone();
            assert!(matches!(projected, JobStatus::Cancelled { .. }));
            let operation = registry
                .snapshot(&operation_id)
                .expect("operation snapshot")
                .expect("operation");
            assert_eq!(
                operation.status,
                meerkat_core::ops_lifecycle::OperationStatus::Cancelled
            );
            assert_eq!(
                operation.public_result_class,
                meerkat_core::ops_lifecycle::OperationPublicResultClass::Cancelled
            );
            assert!(matches!(
                operation.terminal_outcome,
                Some(meerkat_core::ops_lifecycle::OperationTerminalOutcome::Cancelled { .. })
            ));
            assert_eq!(projector.project_calls.load(Ordering::SeqCst), 1);
            assert_eq!(projector.acknowledge_calls.load(Ordering::SeqCst), 1);
        }
    }

    #[tokio::test]
    async fn committed_cancel_wins_after_non_cancel_settlement_has_started() {
        let temp = TempDir::new().expect("tempdir");
        let session_id = SessionId::new();
        let pausing_store = Arc::new(PausingHeartbeatStore::open(temp.path().join("jobs.db")));
        let (runtime, job_store, _config) = durable_fixture_with_store_and_projector(
            &temp,
            session_id.clone(),
            pausing_store.clone(),
            Arc::new(NoopDeliveryProjector),
        );
        let service = DetachedJobService::new(job_store);
        let receipt = service
            .submit(
                test_monitor_job_spec(&runtime, session_id, "late-cancel-settlement-race").await,
            )
            .await
            .expect("submit");
        let claim = service
            .claim_attempt(
                &receipt.job_id,
                AttemptClaim::new(
                    WorkerId::new("late-cancel-worker").expect("worker"),
                    1,
                    100,
                    RunnerHandleRef::new("inproc-monitor:late-cancel").expect("handle"),
                ),
            )
            .await
            .expect("claim");
        let write = AttemptWriteAuthority::from(&claim);

        pausing_store.arm_non_cancel_terminal_pause();
        let settle_service = service.clone();
        let settle_job_id = receipt.job_id.clone();
        let settle_write = write.clone();
        let settlement = tokio::spawn(async move {
            settle_attempt_after_containment(
                &settle_service,
                &settle_job_id,
                settle_write,
                2,
                AttemptSettlement::Complete { result_ref: None },
            )
            .await
        });
        tokio::time::timeout(
            Duration::from_secs(5),
            pausing_store.non_cancel_terminal_entered.notified(),
        )
        .await
        .expect("non-cancel settlement should enter the deterministic CAS gate");

        let requested = service
            .request_cancel(&receipt.job_id)
            .await
            .expect("commit cancellation during settlement");
        assert_eq!(requested.phase, JobPhase::Running);
        assert!(requested.cancel_requested);
        pausing_store.non_cancel_terminal_release.notify_one();

        let cancelled = tokio::time::timeout(Duration::from_secs(5), settlement)
            .await
            .expect("bounded settlement should finish")
            .expect("settlement task")
            .expect("committed cancellation should win");
        assert_eq!(cancelled.phase, JobPhase::Cancelled);
        assert_eq!(
            cancelled.terminal_result,
            Some(JobTerminalResult::Cancelled)
        );
        assert_eq!(cancelled.current_attempt_id, Some(claim.attempt_id));
        assert_eq!(cancelled.current_fence, claim.fence);
        assert_eq!(
            pausing_store.cancel_ack_attempts.load(Ordering::SeqCst),
            1,
            "one stale non-cancel CAS must reload directly into cancellation acknowledgement"
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn sqlite_recovered_monitor_cancel_preempts_racing_notification_projection() {
        let temp = TempDir::new().expect("tempdir");
        let session_id = SessionId::new();
        let projector = Arc::new(BlockingDeliveryProjector::default());
        let pausing_store = Arc::new(PausingHeartbeatStore::open(temp.path().join("jobs.db")));
        let (runtime, job_store, config) = durable_fixture_with_store_and_projector(
            &temp,
            session_id.clone(),
            pausing_store.clone(),
            projector.clone(),
        );
        let service = DetachedJobService::new(job_store);
        let resolved_dir = config
            .default_working_dir_async()
            .await
            .expect("working dir");
        let placement = config
            .execution_placement_for_working_dir_async(&resolved_dir)
            .await
            .expect("placement");
        let command = concat!(
            "test \"$MEERKAT_MONITOR_CHECKPOINT\" = 'cancel-baseline:v1' || exit 9; ",
            "printf '%s\\n' ",
            "'{\"type\":\"progress\",\"cursor\":10,\"message\":\"resumed for cancellation\"}' ",
            "'{\"type\":\"notify\",\"key\":\"cancel:resumed\",\"message\":\"ready\"}'; ",
            "while true; do sleep 1; done"
        );
        let runner_spec = ShellRunnerSpecification {
            command: command.to_string(),
            working_dir: resolved_dir.display().to_string(),
            placement,
            timeout_secs: 30,
            stdin: None,
            monitor: Some(MonitorRunnerSpecification {
                protocol: MonitorOutputProtocol::FramedJsonl,
                limits: MonitorProtocolLimits::default(),
                delivery: meerkat_jobs::JobDeliveryKind::Record,
            }),
            secret_slots: BTreeSet::new(),
        };
        let encoded = serde_json::to_string(&runner_spec).expect("encode");
        let blob = runtime
            .blob_store
            .put_artifact(SHELL_RUNNER_MEDIA_TYPE, &encoded)
            .await
            .expect("persist runner spec");
        let receipt = service
            .submit(
                JobSpec::new(
                    "test-realm",
                    session_id.clone(),
                    ExecutionIntentId::from_string("monitor-cancel-recovery-intent")
                        .expect("intent"),
                    InteractionLineageId::from_string("monitor-cancel-recovery-lineage")
                        .expect("lineage"),
                    ToolIdentity::new("monitor_start", "v1").expect("tool"),
                    RunnerIdentity::new("meerkat.monitor_script", "v1").expect("runner"),
                    RestartClass::CheckpointResumable,
                    CanonicalArgumentsHash::new(blob.blob_id.to_string()).expect("hash"),
                    JobSubmissionKey::new("monitor-cancel-recovery-submission").expect("key"),
                )
                .with_runner_specification_ref(
                    RunnerSpecificationRef::new(blob.blob_id.to_string()).expect("ref"),
                ),
            )
            .await
            .expect("submit");
        let first = service
            .claim_attempt(
                &receipt.job_id,
                AttemptClaim::new(
                    WorkerId::new("monitor-before-cancel-recovery").expect("worker"),
                    1,
                    10,
                    RunnerHandleRef::new("inproc-monitor:cancel-lost").expect("handle"),
                ),
            )
            .await
            .expect("claim");
        service
            .record_checkpoint(
                &receipt.job_id,
                (&first).into(),
                meerkat_jobs::CheckpointRef::new("cancel-baseline:v1").expect("checkpoint"),
                2,
            )
            .await
            .expect("baseline");

        let manager = JobManager::new(config)
            .bind_canonical_async_ops(session_id, Arc::new(RuntimeOpsLifecycleRegistry::new()))
            .with_durable_job_runtime(runtime);
        manager.ensure_recovered().await.expect("recover and claim");
        let resumed = tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                let snapshot = service
                    .get(&receipt.job_id)
                    .await
                    .expect("read")
                    .expect("job");
                if snapshot.phase == JobPhase::Running
                    && snapshot.attempt_count == 2
                    && snapshot
                        .progress
                        .as_ref()
                        .is_some_and(|progress| progress.cursor == 10)
                    && snapshot.outbox.iter().any(|entry| {
                        matches!(
                            &entry.payload,
                            meerkat_jobs::JobOutboxPayload::Notification(notification)
                                if notification.idempotency_key() == "cancel:resumed"
                        )
                    })
                {
                    break snapshot;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("recovered monitor must resume");
        assert_ne!(resumed.current_attempt_id.as_ref(), Some(&first.attempt_id));
        let notification_sequence = resumed
            .outbox
            .iter()
            .find_map(|entry| {
                matches!(
                    &entry.payload,
                    meerkat_jobs::JobOutboxPayload::Notification(notification)
                        if notification.idempotency_key() == "cancel:resumed"
                )
                .then_some(entry.delivery_sequence)
            })
            .expect("resumed notification delivery");

        // Model the production delivery driver's race: it can acknowledge the
        // durable job outbox while a monitor-owned inline projector is still
        // blocked. The monitor must not call the projector for notifications
        // at all; otherwise the applied row below would make the public
        // snapshot look ready while cancellation remained trapped in that
        // blocking call.
        service
            .mark_delivery_applied(&receipt.job_id, notification_sequence)
            .await
            .expect("racing delivery driver applies notification");
        assert_eq!(
            projector.calls.load(Ordering::SeqCst),
            0,
            "notification projection must not execute on the monitor liveness task"
        );

        // Deterministically park the monitor in the exact production failure
        // seam: a SQLite-backed heartbeat CAS whose async trait future is
        // blocked while the cancellation writer remains able to commit on a
        // separate connection. Cancel/timeout must preempt this heartbeat
        // owner; merely moving notification projection out of the loop is
        // insufficient.
        pausing_store.arm_heartbeat_pause();
        tokio::time::timeout(
            Duration::from_secs(5),
            pausing_store.heartbeat_entered.notified(),
        )
        .await
        .expect("monitor heartbeat should enter the deterministic SQLite gate");
        pausing_store.reject_cancel_settlement_renewal();
        pausing_store.inject_one_cancel_ack_stale_revision();

        let public_job_id = JobId::from_string(receipt.job_id.as_str());
        assert_eq!(
            manager
                .cancel_job(&public_job_id)
                .await
                .expect("request cancellation"),
            CancelJobDisposition::CancellationRequested
        );
        let cancelled = tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                let snapshot = service
                    .get(&receipt.job_id)
                    .await
                    .expect("read")
                    .expect("job");
                if snapshot.phase == JobPhase::Cancelled {
                    break snapshot;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("recovered monitor cancellation must terminalize");
        assert_eq!(cancelled.attempt_count, 2);
        assert_eq!(
            cancelled.terminal_result,
            Some(JobTerminalResult::Cancelled)
        );
        assert!(cancelled.outbox.iter().any(|entry| {
            matches!(
                &entry.payload,
                meerkat_jobs::JobOutboxPayload::Terminal(JobTerminalResult::Cancelled)
            )
        }));
        assert_eq!(
            pausing_store.cancel_ack_attempts.load(Ordering::SeqCst),
            2,
            "one preempted monitor mutation permits exactly one cancellation authority reload"
        );

        // Terminal delivery remains deliberately sequenced after the durable
        // cancellation commit. Release that projection so the attempt task can
        // finish and prove the blocking test double did not merely get leaked.
        tokio::time::timeout(Duration::from_secs(5), projector.entered.notified())
            .await
            .expect("terminal projector should run after cancellation commit");
        projector.release.notify_one();
        pausing_store.heartbeat_release.notify_one();
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                if !manager
                    .active_attempts
                    .lock()
                    .await
                    .contains_key(&public_job_id)
                {
                    break;
                }
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("attempt task should retire after terminal projection release");
        assert_eq!(
            projector.calls.load(Ordering::SeqCst),
            1,
            "only terminal projection belongs on the attempt settlement path"
        );
    }

    #[tokio::test]
    async fn running_shell_attempt_renews_its_committed_lease() {
        let temp = TempDir::new().expect("tempdir");
        let session_id = SessionId::new();
        let (runtime, job_store, config) = durable_fixture(&temp, session_id.clone());
        let service = DetachedJobService::new(job_store);
        let manager = JobManager::new(config)
            .bind_canonical_async_ops(session_id, Arc::new(RuntimeOpsLifecycleRegistry::new()))
            .with_durable_job_runtime(runtime);
        let public_job_id = manager
            .spawn_job_for_call("sleep 0.05", None, 5, "lease-heartbeat")
            .await
            .expect("spawn");
        let job_id =
            meerkat_jobs::JobId::new(public_job_id.to_string()).expect("domain job identity");

        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                let snapshot = service.get(&job_id).await.expect("read").expect("job");
                if snapshot.terminal_result.is_some() {
                    assert!(
                        snapshot.revision >= 3,
                        "submit, claim, lease renewal, and terminal commit must all be durable"
                    );
                    break;
                }
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("completion");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn ordinary_shell_observes_cancellation_requested_by_another_manager() {
        let temp = TempDir::new().expect("tempdir");
        let session_id = SessionId::new();
        let projector = Arc::new(RecordingDeliveryProjector::default());
        let pausing_store = Arc::new(PausingHeartbeatStore::open(temp.path().join("jobs.db")));
        let (runtime, job_store, config) = durable_fixture_with_store_and_projector(
            &temp,
            session_id.clone(),
            pausing_store.clone(),
            projector.clone(),
        );
        let service = DetachedJobService::new(job_store);
        let owner_registry = Arc::new(RuntimeOpsLifecycleRegistry::new());
        let owner = JobManager::new(config.clone())
            .bind_canonical_async_ops(session_id.clone(), owner_registry.clone())
            .with_durable_job_runtime(runtime.clone());
        let remote = Arc::new(
            JobManager::new(config)
                .bind_canonical_async_ops(session_id, Arc::new(RuntimeOpsLifecycleRegistry::new()))
                .with_durable_job_runtime(runtime),
        );

        let public_job_id = owner
            .spawn_job_for_call("while :; do sleep 1; done", None, 5, "cross-manager-cancel")
            .await
            .expect("spawn");
        let job_id =
            meerkat_jobs::JobId::new(public_job_id.to_string()).expect("domain job identity");
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                if service
                    .get(&job_id)
                    .await
                    .expect("read")
                    .is_some_and(|snapshot| snapshot.phase == JobPhase::Running)
                {
                    break;
                }
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("attempt should be running");

        let baseline_heartbeat = pausing_store
            .inner
            .get(&job_id)
            .await
            .expect("read baseline")
            .expect("job")
            .machine_state
            .heartbeat_at_ms;
        pausing_store.arm_cancel_request_pause();
        let cancel_remote = Arc::clone(&remote);
        let cancel_job_id = public_job_id.clone();
        let cancellation =
            tokio::spawn(async move { cancel_remote.cancel_job(&cancel_job_id).await });
        tokio::time::timeout(
            Duration::from_secs(5),
            pausing_store.cancel_request_entered.notified(),
        )
        .await
        .expect("cancel request should enter the deterministic CAS gate");
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                let heartbeat = pausing_store
                    .inner
                    .get(&job_id)
                    .await
                    .expect("read racing heartbeat")
                    .expect("job")
                    .machine_state
                    .heartbeat_at_ms;
                if heartbeat != baseline_heartbeat {
                    break;
                }
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("owner heartbeat must win the first cancellation CAS");
        pausing_store.cancel_request_release.notify_one();
        assert_eq!(
            cancellation
                .await
                .expect("cancellation task")
                .expect("remote cancellation request must converge"),
            CancelJobDisposition::CancellationRequested
        );
        let cancelled = tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                let snapshot = service.get(&job_id).await.expect("read").expect("job");
                if snapshot.phase == JobPhase::Cancelled {
                    break snapshot;
                }
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("owner heartbeat must observe durable cancellation");
        assert_eq!(
            cancelled.terminal_result,
            Some(JobTerminalResult::Cancelled)
        );
        assert!(cancelled.outbox.iter().any(|entry| matches!(
            entry.payload,
            meerkat_jobs::JobOutboxPayload::Terminal(JobTerminalResult::Cancelled)
        )));

        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                if !owner
                    .active_attempts
                    .lock()
                    .await
                    .contains_key(&public_job_id)
                {
                    break;
                }
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("owning attempt should finish projection");
        let view = owner
            .projections
            .lock()
            .await
            .get(&public_job_id)
            .expect("projection")
            .view
            .clone();
        assert!(matches!(view.status, JobStatus::Cancelled { .. }));
        let operation = owner_registry
            .snapshot(&operation_id_for_job(&public_job_id))
            .expect("operation snapshot")
            .expect("operation");
        assert_eq!(
            operation.status,
            meerkat_core::ops_lifecycle::OperationStatus::Cancelled
        );
        assert_eq!(
            operation.public_result_class,
            meerkat_core::ops_lifecycle::OperationPublicResultClass::Cancelled
        );
        assert!(matches!(
            operation.terminal_outcome,
            Some(meerkat_core::ops_lifecycle::OperationTerminalOutcome::Cancelled { .. })
        ));
        assert_eq!(projector.project_calls.load(Ordering::SeqCst), 1);
        assert_eq!(projector.acknowledge_calls.load(Ordering::SeqCst), 1);
    }

    /// A call whose job was committed before the crash, but never claimed,
    /// replays after a reopen to that one job and claims it once, whether its
    /// runner specification was recorded in the legacy literal form or in
    /// base64.
    #[tokio::test]
    async fn replay_after_submit_before_claim_claims_the_committed_job_once() {
        for encoding in [PlantedEncoding::LegacyLiteral, PlantedEncoding::Base64] {
            let temp = TempDir::new().expect("tempdir");
            let session_id = SessionId::new();
            let tool_call_id = "tool-call-before-receipt";
            let (_, job_store, config) = strict_durable_fixture(&temp, session_id.clone());
            let runner_spec = shell_call_runner_spec(&config, "printf recovered-submit").await;
            let blob =
                plant_shell_artifact(&temp, SHELL_RUNNER_MEDIA_TYPE, &runner_spec, encoding).await;
            let service = DetachedJobService::new(job_store.clone());
            let committed = service
                .submit(shell_call_job_spec(&session_id, tool_call_id, &blob))
                .await
                .expect("commit before crash");
            assert_eq!(
                service
                    .get(&committed.job_id)
                    .await
                    .expect("read")
                    .expect("job")
                    .phase,
                JobPhase::Queued
            );
            drop(service);
            drop(job_store);

            let (runtime, job_store, config) = strict_durable_fixture(&temp, session_id.clone());
            let service = DetachedJobService::new(job_store.clone());
            let manager = JobManager::new(config)
                .bind_canonical_async_ops(
                    session_id.clone(),
                    Arc::new(RuntimeOpsLifecycleRegistry::new()),
                )
                .with_durable_job_runtime(runtime);
            let replayed = manager
                .spawn_job_for_call("printf recovered-submit", None, 5, tool_call_id)
                .await
                .unwrap_or_else(|error| panic!("{encoding:?} replay: {error}"));
            assert_eq!(
                replayed.to_string(),
                committed.job_id.as_str(),
                "{encoding:?}"
            );

            let snapshot = service
                .get(&committed.job_id)
                .await
                .expect("read")
                .expect("job");
            assert_ne!(snapshot.phase, JobPhase::Queued, "{encoding:?}");
            assert_eq!(snapshot.attempt_count, 1, "{encoding:?}");
            assert_eq!(
                job_store
                    .list_for_origin("test-realm", &session_id, 10)
                    .await
                    .expect("list")
                    .len(),
                1,
                "{encoding:?}"
            );
        }
    }

    #[tokio::test]
    async fn completion_feed_waits_for_durable_delivery_and_recovers_afterward() {
        let temp = TempDir::new().expect("tempdir");
        let session_id = SessionId::new();
        let job_store: Arc<dyn DetachedJobStore> = Arc::new(
            SqliteDetachedJobStore::open(temp.path().join("jobs.db"))
                .expect("open detached job store"),
        );
        let blob_store: Arc<dyn BlobStore> = Arc::new(FsBlobStore::new(temp.path().join("blobs")));
        let projector = Arc::new(GateDeliveryProjector {
            available: AtomicBool::new(true),
        });
        let runtime = DurableShellJobRuntime::new(
            "test-realm",
            session_id.clone(),
            job_store.clone(),
            blob_store,
            projector.clone(),
        )
        .expect("runtime");
        let mut config = ShellConfig::with_project_root(temp.path().to_path_buf());
        config.shell = "sh".to_string();
        config.shell_path = Some(PathBuf::from("/bin/sh"));
        let registry = Arc::new(RuntimeOpsLifecycleRegistry::new());
        let manager = JobManager::new(config.clone())
            .bind_canonical_async_ops(session_id.clone(), registry.clone())
            .with_durable_job_runtime(runtime.clone());
        let job_id = manager
            .spawn_job_for_call(
                "sleep 0.2; printf delivery-gated",
                None,
                5,
                "delivery-gated-call",
            )
            .await
            .expect("spawn");
        projector.available.store(false, Ordering::SeqCst);
        let domain_job_id = meerkat_jobs::JobId::new(job_id.to_string()).expect("domain job id");
        let service = DetachedJobService::new(job_store);
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                if service
                    .get(&domain_job_id)
                    .await
                    .expect("read")
                    .is_some_and(|snapshot| snapshot.terminal_result.is_some())
                {
                    break;
                }
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("terminal commit");
        let operation_id = operation_id_for_job(&job_id);
        assert!(
            !registry
                .snapshot(&operation_id)
                .expect("snapshot")
                .expect("operation")
                .terminal,
            "completion feed must not publish before durable runtime delivery"
        );

        projector.available.store(true, Ordering::SeqCst);
        let reopened = JobManager::new(config)
            .bind_canonical_async_ops(session_id, registry.clone())
            .with_durable_job_runtime(runtime);
        reopened
            .get_status(&job_id)
            .await
            .expect("reconcile")
            .expect("job");
        assert!(
            registry
                .snapshot(&operation_id)
                .expect("snapshot")
                .expect("operation")
                .terminal,
            "reopen must publish the already-committed terminal delivery"
        );
    }

    /// A previous host subscribed the session, then stopped either side of
    /// the attempt claim, before it could record process custody. Its durable
    /// job still owns recovery. Redispatch must not admit a second job.
    #[cfg(unix)]
    #[tokio::test]
    async fn an_unversioned_round_cannot_duplicate_a_claimed_monitor() {
        for claimed in [true, false] {
            let temp = TempDir::new().expect("tempdir");
            let session = SessionId::new();
            let (runtime, store, config) = durable_fixture(&temp, session.clone());
            let service = DetachedJobService::new(store.clone());
            let command = "printf '%s\\n' '{\"type\":\"complete\"}'";
            let mut old = test_monitor_job_spec_with_command(
                &runtime,
                session.clone(),
                &format!("monitor:{session}:fc_0"),
                command,
            )
            .await;
            old.restart_class = RestartClass::Replayable;
            old.tool =
                ToolIdentity::new("monitor_start", SESSION_TOOL_MONITOR_VERSION).expect("tool");
            old.execution_intent_id =
                ExecutionIntentId::from_string("monitor-call:fc_0").expect("intent");
            let old_id = service.submit(old).await.expect("old job").job_id;
            service
                .subscribe(
                    &old_id,
                    JobSubscription::new(
                        JobSubscriptionId::new("monitor-origin").expect("subscriber"),
                        session.clone(),
                        meerkat_jobs::JobDeliveryKind::Record,
                    ),
                )
                .await
                .expect("subscribe before claim");
            if claimed {
                let now = unix_time_ms();
                service
                    .claim_attempt(
                        &old_id,
                        AttemptClaim::new(
                            WorkerId::new("before-loss").expect("worker"),
                            now,
                            now + 60_000,
                            RunnerHandleRef::new("before-custody").expect("handle"),
                        ),
                    )
                    .await
                    .expect("claimed before custody");
            }

            let manager = JobManager::new(config)
                .bind_canonical_async_ops(
                    session.clone(),
                    Arc::new(RuntimeOpsLifecycleRegistry::new()),
                )
                .with_durable_job_runtime(runtime)
                .with_monitor_tool_enabled(true);
            let args = serde_json::value::to_raw_value(&serde_json::json!({
                "command": command, "restart_class": "replayable", "timeout_secs": 5,
            }))
            .expect("args");
            let key = meerkat_core::ToolCallDedupeKey::new(
                meerkat_core::RunId::new(),
                1,
                "fc_0",
                "monitor_start",
                &args,
            )
            .expect("key");
            let options = || MonitorStartOptions {
                restart_class: RestartClass::Replayable,
                ..MonitorStartOptions::default()
            };
            let result = manager
                .spawn_monitor_for_call_in_run_entering(
                    command,
                    None,
                    5,
                    JobCall::Round(key.clone(), ToolCallSubmissionVersion::Unversioned, None),
                    options(),
                    None,
                )
                .await;
            let jobs = store
                .list_for_origin("test-realm", &session, 10)
                .await
                .expect("jobs");
            assert_eq!(
                jobs.len(),
                1,
                "only the original job can recover: {result:?}"
            );
            assert_eq!(jobs[0].job_id, old_id);
            assert_eq!(jobs[0].machine_state.attempt_count, 1);
            let error = result.expect_err("the old job's round is unknown");
            let crate::builtin::BuiltinToolError::EntryRefused(error) = error.into() else {
                panic!("the refusal must retain the typed uncertain outcome");
            };
            assert_eq!(error.error_code(), "outcome_uncertain");
            assert!(
                matches!(*error, meerkat_core::ToolError::OutcomeUncertain { name, reason }
                if name == "monitor_start" && reason.contains(old_id.as_str()))
            );
            if !claimed {
                let terminal = terminal_of(&service, &old_id, Duration::from_secs(15)).await;
                assert!(
                    matches!(terminal, Some(JobTerminalResult::Succeeded { .. })),
                    "the old queued job recovers: {terminal:?}"
                );
            }

            // A fresh run can reuse that provider id. Its exact round key wins
            // even if a later replay also has to consider the legacy key.
            let mut admitted = None;
            for version in [
                ToolCallSubmissionVersion::RoundV1,
                ToolCallSubmissionVersion::Unversioned,
            ] {
                let job = manager
                    .spawn_monitor_for_call_in_run_entering(
                        command,
                        None,
                        5,
                        JobCall::Round(key.clone(), version, None),
                        options(),
                        None,
                    )
                    .await
                    .expect("fresh call or exact replay");
                assert_ne!(job.as_ref(), old_id.as_str());
                assert_eq!(admitted.get_or_insert(job.clone()), &job);
            }
            let jobs = store
                .list_for_origin("test-realm", &session, 10)
                .await
                .expect("jobs");
            assert_eq!(jobs.len(), 2);
        }
    }

    /// A starting call whose monitor job was recorded before jobs said who
    /// started them, so as the host's route records one, joins that job when
    /// the session's tool dispatches the call again: no second job, no
    /// conflict with the record, and the job keeps the identity it recorded.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[tokio::test]
    async fn a_starting_call_recorded_before_jobs_said_who_started_them_joins_its_job() {
        let temp = TempDir::new().expect("tempdir");
        let session_id = SessionId::new();
        let (runtime, job_store, config) = durable_fixture(&temp, session_id.clone());
        let manager = || {
            JobManager::new(config.clone())
                .bind_canonical_async_ops(
                    session_id.clone(),
                    Arc::new(RuntimeOpsLifecycleRegistry::new()),
                )
                .with_durable_job_runtime(runtime.clone())
        };
        let call_id = "call-that-starts-the-monitor";
        let command = "sleep 60";

        // Every earlier release recorded a monitor's tool identity as the
        // host's route still does.
        let earlier = manager();
        let job_id = earlier
            .spawn_monitor_for_call(command, None, 60, call_id, MonitorStartOptions::default())
            .await
            .expect("the monitor starts");
        let recorded = job_store
            .list_for_origin("test-realm", &session_id, 10)
            .await
            .expect("list jobs");
        assert_eq!(recorded.len(), 1);
        assert_eq!(recorded[0].spec.tool.version(), "v1");

        // The same call, dispatched again through the session's own tool.
        let joined = manager()
            .spawn_monitor_for_call_in_run_entering(
                command,
                None,
                60,
                JobCall::OutsideRound(call_id, None),
                MonitorStartOptions::default(),
                None,
            )
            .await
            .expect("the re-dispatch joins the recorded job");
        assert_eq!(joined, job_id, "the re-dispatch returns the recorded job");
        let jobs = job_store
            .list_for_origin("test-realm", &session_id, 10)
            .await
            .expect("list jobs");
        assert_eq!(jobs.len(), 1, "one job for the call");
        assert_eq!(
            jobs[0].spec.tool.version(),
            "v1",
            "joining a job never changes who started it"
        );
        assert_eq!(
            jobs[0].machine_state.attempt_count, 1,
            "the job was claimed once"
        );

        earlier.cancel_job(&job_id).await.expect("cancel the job");
        let domain_job_id = meerkat_jobs::JobId::new(job_id.to_string()).expect("domain job id");
        let service = DetachedJobService::new(job_store);
        tokio::time::timeout(Duration::from_secs(10), async {
            while service
                .get(&domain_job_id)
                .await
                .expect("read")
                .is_none_or(|snapshot| snapshot.terminal_result.is_none())
            {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("the job ends");
    }

    /// A fixed answer to whether the session may start a monitor now.
    struct FixedMonitorAdmission(MonitorRerunAnswer);

    #[async_trait]
    impl MonitorRerunAdmission for FixedMonitorAdmission {
        async fn answer(&self) -> MonitorRerunAnswer {
            self.0
        }
    }

    /// Plant a replayable monitor of `session` whose script writes
    /// `monitor-ran` and completes: claimed by a worker whose lease expired
    /// long ago when `lost`, submitted and never claimed otherwise. It is
    /// recorded as the session's own tool records one when
    /// `by_session_tool`, and as the host's route and every earlier release
    /// record one otherwise.
    async fn plant_replayable_monitor(
        temp: &TempDir,
        service: &DetachedJobService,
        session: SessionId,
        lost: bool,
        by_session_tool: bool,
    ) -> meerkat_jobs::JobId {
        let spec_blob = plant_shell_artifact(
            temp,
            SHELL_RUNNER_MEDIA_TYPE,
            &test_monitor_runner_spec(
                "printf entered > monitor-ran; printf '%s\\n' '{\"type\":\"complete\"}'",
            ),
            PlantedEncoding::Base64,
        )
        .await;
        let mut spec = test_monitor_job_spec_for_blob(session, "rerun-admission", &spec_blob);
        spec.restart_class = RestartClass::Replayable;
        if by_session_tool {
            spec.tool =
                ToolIdentity::new("monitor_start", SESSION_TOOL_MONITOR_VERSION).expect("tool");
        }
        let receipt = service.submit(spec).await.expect("submit");
        if lost {
            service
                .claim_attempt(
                    &receipt.job_id,
                    AttemptClaim::new(
                        WorkerId::new("before-loss").expect("worker"),
                        1,
                        2,
                        RunnerHandleRef::new("lost-monitor").expect("handle"),
                    ),
                )
                .await
                .expect("first claim");
        }
        receipt.job_id
    }

    async fn terminal_of(
        service: &DetachedJobService,
        job_id: &meerkat_jobs::JobId,
        wait: Duration,
    ) -> Option<JobTerminalResult> {
        let deadline = Instant::now() + wait;
        loop {
            let terminal = service
                .get(job_id)
                .await
                .expect("read")
                .expect("job")
                .terminal_result;
            if terminal.is_some() || Instant::now() >= deadline {
                return terminal;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }

    fn is_not_permitted(terminal: Option<&JobTerminalResult>) -> bool {
        matches!(
            terminal,
            Some(JobTerminalResult::NeedsAttention { reason })
                if reason.as_str() == MONITOR_START_NOT_PERMITTED
        )
    }

    /// A monitor the session's own tool recorded, lost with its worker or
    /// never claimed, is ended as
    /// needing attention and never started while the session may not start a
    /// monitor: its bound admission refuses, or its dispatcher does not
    /// enable `monitor_start`. A second recovery leaves the ended job alone.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_recorded_monitor_is_ended_not_run_again_while_its_session_may_not_start_one() {
        for lost in [true, false] {
            for refused_by_admission in [true, false] {
                let temp = TempDir::new().expect("tempdir");
                let session = SessionId::new();
                let (runtime, store, config) = strict_durable_fixture(&temp, session.clone());
                let service = DetachedJobService::new(store);
                let job_id =
                    plant_replayable_monitor(&temp, &service, session.clone(), lost, true).await;
                let ran = temp.path().join("monitor-ran");

                let manager = JobManager::new(config).bind_canonical_async_ops(
                    session,
                    Arc::new(RuntimeOpsLifecycleRegistry::new()),
                );
                let manager = if refused_by_admission {
                    manager.with_durable_job_runtime(runtime.with_monitor_rerun_admission(
                        Arc::new(FixedMonitorAdmission(MonitorRerunAnswer::Refused)),
                    ))
                } else {
                    manager
                        .with_durable_job_runtime(runtime)
                        .with_monitor_tool_enabled(false)
                };
                manager.ensure_recovered().await.expect("recover");
                let terminal = terminal_of(&service, &job_id, Duration::ZERO).await;
                assert!(
                    is_not_permitted(terminal.as_ref()),
                    "lost {lost}, admission {refused_by_admission}: {terminal:?}"
                );
                manager.ensure_recovered().await.expect("recover again");
                assert!(
                    is_not_permitted(
                        terminal_of(&service, &job_id, Duration::ZERO)
                            .await
                            .as_ref()
                    ),
                    "the ended job stays ended"
                );
                assert!(manager.active_attempts.lock().await.is_empty());
                assert!(!ran.exists(), "the monitor's script must not start");
            }
        }
    }

    /// Where the session's say could not be read, nothing is decided: a
    /// monitor the session's own tool recorded, lost with its worker or never
    /// claimed, is neither run nor ended, with no new attempt, at a first and
    /// at a second recovery. A later recovery that can read the answer then
    /// acts on it: it runs the monitor again where the session may start
    /// one, and ends it where it may not.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_recorded_monitor_is_left_as_it_is_while_its_sessions_say_cannot_be_read() {
        for lost in [true, false] {
            for admitted_later in [true, false] {
                let temp = TempDir::new().expect("tempdir");
                let session = SessionId::new();
                let (runtime, store, config) = strict_durable_fixture(&temp, session.clone());
                let service = DetachedJobService::new(store);
                let job_id =
                    plant_replayable_monitor(&temp, &service, session.clone(), lost, true).await;
                let before = service.get(&job_id).await.expect("read").expect("job");
                let ran = temp.path().join("monitor-ran");
                let manager_answering =
                    |answer: MonitorRerunAnswer| {
                        JobManager::new(config.clone())
                            .bind_canonical_async_ops(
                                session.clone(),
                                Arc::new(RuntimeOpsLifecycleRegistry::new()),
                            )
                            .with_durable_job_runtime(runtime.clone().with_monitor_rerun_admission(
                                Arc::new(FixedMonitorAdmission(answer)),
                            ))
                    };

                let unreadable = manager_answering(MonitorRerunAnswer::NotKnown);
                unreadable.ensure_recovered().await.expect("recover");
                unreadable.ensure_recovered().await.expect("recover again");
                let after = service.get(&job_id).await.expect("read").expect("job");
                assert_eq!(
                    (
                        after.terminal_result.clone(),
                        after.attempt_count,
                        after.current_fence
                    ),
                    (None, before.attempt_count, before.current_fence),
                    "lost {lost}: left as it was while the answer cannot be read"
                );
                assert!(unreadable.active_attempts.lock().await.is_empty());
                assert!(!ran.exists(), "the monitor's script must not start");

                if admitted_later {
                    let readable = manager_answering(MonitorRerunAnswer::Admitted);
                    readable.ensure_recovered().await.expect("recover");
                    let terminal = terminal_of(&service, &job_id, Duration::from_secs(15)).await;
                    assert!(
                        matches!(terminal, Some(JobTerminalResult::Succeeded { .. })),
                        "lost {lost}: run again once the session may start one: {terminal:?}"
                    );
                    assert!(ran.exists(), "the monitor's script started");
                } else {
                    let readable = manager_answering(MonitorRerunAnswer::Refused);
                    readable.ensure_recovered().await.expect("recover");
                    let terminal = terminal_of(&service, &job_id, Duration::ZERO).await;
                    assert!(
                        is_not_permitted(terminal.as_ref()),
                        "lost {lost}: ended once the session is known not to start one: \
                         {terminal:?}"
                    );
                    assert!(!ran.exists(), "the monitor's script must not start");
                }
            }
        }
    }

    /// The same monitor is run again while its session may start one: a
    /// bound admission that admits, on a dispatcher that enables the tool.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_recorded_monitor_is_run_again_while_its_session_may_start_one() {
        for (lost, by_session_tool) in [(true, true), (false, true), (true, false), (false, false)]
        {
            let temp = TempDir::new().expect("tempdir");
            let session = SessionId::new();
            let (runtime, store, config) = strict_durable_fixture(&temp, session.clone());
            let service = DetachedJobService::new(store);
            let job_id =
                plant_replayable_monitor(&temp, &service, session.clone(), lost, by_session_tool)
                    .await;

            let manager = JobManager::new(config)
                .bind_canonical_async_ops(session, Arc::new(RuntimeOpsLifecycleRegistry::new()))
                .with_durable_job_runtime(runtime.with_monitor_rerun_admission(Arc::new(
                    FixedMonitorAdmission(MonitorRerunAnswer::Admitted),
                )))
                .with_monitor_tool_enabled(true);
            manager.ensure_recovered().await.expect("recover");
            let terminal = terminal_of(&service, &job_id, Duration::from_secs(15)).await;
            assert!(
                matches!(terminal, Some(JobTerminalResult::Succeeded { .. })),
                "lost {lost}, by the session's tool {by_session_tool}: {terminal:?}"
            );
            assert!(
                temp.path().join("monitor-ran").exists(),
                "the monitor's script ran"
            );
        }
    }

    /// A monitor the session's own tool did not start (the host's route
    /// started it, or it was recorded before jobs said who started them) is
    /// left exactly as it is by a session that may not start a monitor: not
    /// run, not ended, no new attempt, at a first and at a second recovery.
    /// The host's route, a manager with no say of the session bound, then
    /// runs it again.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_monitor_the_sessions_tool_did_not_start_is_left_to_the_hosts_route() {
        for lost in [true, false] {
            for refused_by_admission in [true, false] {
                let temp = TempDir::new().expect("tempdir");
                let session = SessionId::new();
                let (runtime, store, config) = strict_durable_fixture(&temp, session.clone());
                let service = DetachedJobService::new(store);
                let job_id =
                    plant_replayable_monitor(&temp, &service, session.clone(), lost, false).await;
                let before = service.get(&job_id).await.expect("read").expect("job");
                let ran = temp.path().join("monitor-ran");

                let member = JobManager::new(config.clone()).bind_canonical_async_ops(
                    session.clone(),
                    Arc::new(RuntimeOpsLifecycleRegistry::new()),
                );
                let member = if refused_by_admission {
                    member.with_durable_job_runtime(runtime.clone().with_monitor_rerun_admission(
                        Arc::new(FixedMonitorAdmission(MonitorRerunAnswer::Refused)),
                    ))
                } else {
                    member
                        .with_durable_job_runtime(runtime.clone())
                        .with_monitor_tool_enabled(false)
                };
                member.ensure_recovered().await.expect("recover");
                member.ensure_recovered().await.expect("recover again");
                let after = service.get(&job_id).await.expect("read").expect("job");
                assert_eq!(
                    (
                        after.terminal_result.clone(),
                        after.attempt_count,
                        after.current_fence
                    ),
                    (None, before.attempt_count, before.current_fence),
                    "lost {lost}, admission {refused_by_admission}: left as it was"
                );
                assert!(member.active_attempts.lock().await.is_empty());
                assert!(!ran.exists(), "the member must not start the script");

                let host = JobManager::new(config)
                    .bind_canonical_async_ops(session, Arc::new(RuntimeOpsLifecycleRegistry::new()))
                    .with_durable_job_runtime(runtime);
                host.ensure_recovered().await.expect("the host's recovery");
                let terminal = terminal_of(&service, &job_id, Duration::from_secs(15)).await;
                assert!(
                    matches!(terminal, Some(JobTerminalResult::Succeeded { .. })),
                    "lost {lost}: the host's route runs it again: {terminal:?}"
                );
                assert!(ran.exists(), "the host's route started the script");
            }
        }
    }

    /// Plants a recorded, never claimed monitor of `session` whose stored
    /// specification names the secret slots `slots`: what the session's
    /// tool stores when the session's shell commands receive them. Its
    /// script writes down whether it sees the host's `HOME` and how long the
    /// value of `ROW_SLOT` is.
    async fn plant_monitor_recorded_under(
        temp: &TempDir,
        service: &DetachedJobService,
        session: SessionId,
        slots: &[&str],
    ) -> meerkat_jobs::JobId {
        let mut runner = test_monitor_runner_spec(
            "printf 'home:%s slot:%s' \"${HOME+set}\" \"${#ROW_SLOT}\" > monitor-ran; \
             printf '%s\\n' '{\"type\":\"complete\"}'",
        );
        runner.secret_slots = slots.iter().map(|slot| (*slot).to_owned()).collect();
        let spec_blob = plant_shell_artifact(
            temp,
            SHELL_RUNNER_MEDIA_TYPE,
            &runner,
            PlantedEncoding::Base64,
        )
        .await;
        let mut spec = test_monitor_job_spec_for_blob(session, "recorded-under-a-slot", &spec_blob);
        spec.restart_class = RestartClass::Replayable;
        spec.tool = ToolIdentity::new("monitor_start", SESSION_TOOL_MONITOR_VERSION).expect("tool");
        service.submit(spec).await.expect("submit").job_id
    }

    /// A custody for the recorded-monitor rows: one value for every slot it
    /// is asked for, or, without a value, none for any.
    struct RowSlotCustody {
        holds_a_value: bool,
    }

    #[async_trait]
    impl meerkat_core::auth::ShellSecretSlotCustody for RowSlotCustody {
        async fn resolve(
            &self,
            slots: &BTreeSet<meerkat_core::auth::ShellSecretSlotName>,
        ) -> Result<
            meerkat_core::auth::ShellSecretSlotValues,
            meerkat_core::auth::ShellSecretSlotRefusal,
        > {
            let mut values = meerkat_core::auth::ShellSecretSlotValues::new();
            for slot in slots {
                if !self.holds_a_value {
                    return Err(meerkat_core::auth::ShellSecretSlotRefusal::NotStored {
                        slot: slot.clone(),
                    });
                }
                values.insert(slot, "recorded-monitor-canary".to_owned());
            }
            Ok(values)
        }
    }

    /// The grant of a manager that holds `ROW_SLOT`, over a custody that
    /// holds a value for it or none.
    fn row_slot_grant(holds_a_value: bool) -> crate::builtin::shell::ShellSecretSlots {
        crate::builtin::shell::ShellSecretSlots {
            declared: BTreeSet::from([
                meerkat_core::auth::ShellSecretSlotName::parse("ROW_SLOT").expect("slot name")
            ]),
            custody: Some(Arc::new(RowSlotCustody { holds_a_value })),
            ..Default::default()
        }
    }

    /// The manager of the session's own tools: the one the session's shell
    /// tool holds, which judges the session's queue.
    fn of_the_sessions_tools(manager: JobManager) -> Arc<JobManager> {
        let manager = Arc::new(manager);
        manager.bind_shared_handle();
        manager
    }

    /// What the rows read of a monitor's record: its terminal result, its
    /// attempts and its fence.
    async fn record_of(
        service: &DetachedJobService,
        job_id: &meerkat_jobs::JobId,
    ) -> (Option<JobTerminalResult>, u64, meerkat_jobs::FenceToken) {
        let job = service.get(job_id).await.expect("read").expect("job");
        (job.terminal_result, job.attempt_count, job.current_fence)
    }

    /// A monitor recorded under a named secret slot is never run again by a
    /// manager that does not hold the slot, and a host's route does not end
    /// it.
    ///
    /// The host's own route builds its manager from the shell configuration
    /// alone: it holds no slot and cannot know what the session is granted.
    /// Its recovery starts nothing and leaves the record as it is, so the
    /// session's own tools, which hold the slot, still run it again, from an
    /// empty environment with the slot's value from custody. A manager that
    /// is not the session's own and holds the slot runs it the same way.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_monitor_recorded_under_a_slot_is_run_again_only_by_a_manager_that_holds_it() {
        // The host's route first, then the session's own tools.
        {
            let temp = TempDir::new().expect("tempdir");
            let session = SessionId::new();
            let (runtime, store, config) = strict_durable_fixture(&temp, session.clone());
            let service = DetachedJobService::new(store);
            let job_id =
                plant_monitor_recorded_under(&temp, &service, session.clone(), &["ROW_SLOT"]).await;
            let before = record_of(&service, &job_id).await;

            let host = JobManager::new(config.clone())
                .bind_canonical_async_ops(
                    session.clone(),
                    Arc::new(RuntimeOpsLifecycleRegistry::new()),
                )
                .with_durable_job_runtime(runtime.clone());
            host.ensure_recovered().await.expect("the host's recovery");
            host.ensure_recovered()
                .await
                .expect("the host's recovery again");
            assert!(
                host.active_attempts.lock().await.is_empty(),
                "a manager without the slot started the recorded monitor: {:?}",
                std::fs::read_to_string(temp.path().join("monitor-ran"))
            );
            assert_eq!(
                record_of(&service, &job_id).await,
                before,
                "the host's route leaves the record as it is"
            );
            assert!(!temp.path().join("monitor-ran").exists());

            let member = of_the_sessions_tools(
                JobManager::new(config)
                    .with_secret_slots(row_slot_grant(true))
                    .bind_canonical_async_ops(session, Arc::new(RuntimeOpsLifecycleRegistry::new()))
                    .with_durable_job_runtime(runtime),
            );
            member.ensure_recovered().await.expect("recover");
            let terminal = terminal_of(&service, &job_id, Duration::from_secs(15)).await;
            assert!(
                matches!(terminal, Some(JobTerminalResult::Succeeded { .. })),
                "the session's own tools, which hold the slot, run the monitor again: \
                 {terminal:?}"
            );
            assert_eq!(
                std::fs::read_to_string(temp.path().join("monitor-ran")).expect("the script ran"),
                format!("home: slot:{}", "recorded-monitor-canary".len()),
                "it ran from an empty environment with the slot's value"
            );
        }

        // A manager that is not the session's own and holds the slot (a host
        // that gives its own manager the grant) runs the record.
        {
            let temp = TempDir::new().expect("tempdir");
            let session = SessionId::new();
            let (runtime, store, config) = strict_durable_fixture(&temp, session.clone());
            let service = DetachedJobService::new(store);
            let job_id =
                plant_monitor_recorded_under(&temp, &service, session.clone(), &["ROW_SLOT"]).await;

            let holder = JobManager::new(config)
                .with_secret_slots(row_slot_grant(true))
                .bind_canonical_async_ops(session, Arc::new(RuntimeOpsLifecycleRegistry::new()))
                .with_durable_job_runtime(runtime);
            holder.ensure_recovered().await.expect("recover");
            let terminal = terminal_of(&service, &job_id, Duration::from_secs(15)).await;
            assert!(
                matches!(terminal, Some(JobTerminalResult::Succeeded { .. })),
                "a manager that holds the slot runs the monitor again: {terminal:?}"
            );
            assert_eq!(
                std::fs::read_to_string(temp.path().join("monitor-ran")).expect("the script ran"),
                format!("home: slot:{}", "recorded-monitor-canary".len()),
                "it ran from an empty environment with the slot's value"
            );
        }
    }

    /// The manager of the session's own tools ends a monitor recorded under
    /// a slot it cannot launch with: one its present grant lacks, and one it
    /// holds for which no value is stored. Nothing starts, the monitor ends
    /// with the code that says why, and the refusal of this one record does
    /// not fail the recovery of the session's other jobs.
    #[cfg(unix)]
    #[tokio::test]
    async fn the_sessions_own_tools_end_a_monitor_recorded_under_a_slot_they_cannot_launch_with() {
        for (grant, case) in [
            (
                crate::builtin::shell::ShellSecretSlots::default(),
                "a grant without the slot",
            ),
            (row_slot_grant(false), "a slot with no stored value"),
        ] {
            let temp = TempDir::new().expect("tempdir");
            let session = SessionId::new();
            let (runtime, store, config) = strict_durable_fixture(&temp, session.clone());
            let service = DetachedJobService::new(store);
            let job_id =
                plant_monitor_recorded_under(&temp, &service, session.clone(), &["ROW_SLOT"]).await;

            let member = of_the_sessions_tools(
                JobManager::new(config)
                    .with_secret_slots(grant)
                    .bind_canonical_async_ops(session, Arc::new(RuntimeOpsLifecycleRegistry::new()))
                    .with_durable_job_runtime(runtime),
            );
            let recovered = member.ensure_recovered().await;
            assert!(
                recovered.is_ok(),
                "{case}: the recovery answers: {recovered:?}"
            );
            let terminal = terminal_of(&service, &job_id, Duration::from_secs(15)).await;
            assert!(
                !temp.path().join("monitor-ran").exists(),
                "{case}: the recorded monitor was started: {:?}",
                std::fs::read_to_string(temp.path().join("monitor-ran"))
            );
            assert!(
                matches!(
                    &terminal,
                    Some(JobTerminalResult::NeedsAttention { reason })
                        if reason.as_str() == "shell_secret_slot_refused"
                ),
                "{case}: the monitor ends with the refusal's code: {terminal:?}"
            );
            assert!(member.active_attempts.lock().await.is_empty());
        }
    }

    /// A monitor recorded under a slot whose worker was lost, met by the
    /// host's route. The route observes the loss and schedules the retry, as
    /// it does for every replayable monitor, and then neither starts nor
    /// ends it, however often it recovers. The session's own tools, which
    /// hold the slot, start it.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_hosts_route_neither_starts_nor_ends_a_lost_monitor_recorded_under_a_slot() {
        let temp = TempDir::new().expect("tempdir");
        let session = SessionId::new();
        let (runtime, store, config) = strict_durable_fixture(&temp, session.clone());
        let service = DetachedJobService::new(store);
        let job_id =
            plant_monitor_recorded_under(&temp, &service, session.clone(), &["ROW_SLOT"]).await;
        // Claimed by a worker whose lease expired long ago.
        service
            .claim_attempt(
                &job_id,
                AttemptClaim::new(
                    WorkerId::new("before-loss").expect("worker"),
                    1,
                    2,
                    RunnerHandleRef::new("lost-monitor").expect("handle"),
                ),
            )
            .await
            .expect("first claim");
        let claimed = service.get(&job_id).await.expect("read").expect("job");

        let host = JobManager::new(config.clone())
            .bind_canonical_async_ops(
                session.clone(),
                Arc::new(RuntimeOpsLifecycleRegistry::new()),
            )
            .with_durable_job_runtime(runtime.clone());
        for pass in ["first", "second"] {
            host.ensure_recovered().await.expect("the host's recovery");
            let job = service.get(&job_id).await.expect("read").expect("job");
            assert!(
                host.active_attempts.lock().await.is_empty()
                    && job.attempt_count == claimed.attempt_count
                    && !temp.path().join("monitor-ran").exists(),
                "{pass} recovery: the host's route started the lost monitor: attempts {}",
                job.attempt_count
            );
            assert_eq!(
                (job.phase, job.terminal_result),
                (JobPhase::RetryScheduled, None),
                "{pass} recovery: the loss is observed, the retry scheduled, nothing ended"
            );
        }

        let member = of_the_sessions_tools(
            JobManager::new(config)
                .with_secret_slots(row_slot_grant(true))
                .bind_canonical_async_ops(session, Arc::new(RuntimeOpsLifecycleRegistry::new()))
                .with_durable_job_runtime(runtime),
        );
        member.ensure_recovered().await.expect("recover");
        let terminal = terminal_of(&service, &job_id, Duration::from_secs(15)).await;
        assert!(
            matches!(terminal, Some(JobTerminalResult::Succeeded { .. })),
            "the session's own tools start the lost monitor: {terminal:?}"
        );
        assert_eq!(
            std::fs::read_to_string(temp.path().join("monitor-ran")).expect("the script ran"),
            format!("home: slot:{}", "recorded-monitor-canary".len()),
            "it ran from an empty environment with the slot's value"
        );
    }

    /// The manager that runs a recorded monitor again decides its
    /// environment, by its grant at that moment. A record that names no slot
    /// (recorded before the session received any, or started through the
    /// host's route) run again by a manager that holds a slot launches as
    /// every launch of that manager does: from an empty environment with the
    /// slot's value, not from the host's whole environment its first launch
    /// had.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_monitor_recorded_under_no_slot_is_run_again_under_the_recovering_managers_grant() {
        let temp = TempDir::new().expect("tempdir");
        let session = SessionId::new();
        let (runtime, store, config) = strict_durable_fixture(&temp, session.clone());
        let service = DetachedJobService::new(store);
        let job_id = plant_monitor_recorded_under(&temp, &service, session.clone(), &[]).await;

        let member = of_the_sessions_tools(
            JobManager::new(config)
                .with_secret_slots(row_slot_grant(true))
                .bind_canonical_async_ops(session, Arc::new(RuntimeOpsLifecycleRegistry::new()))
                .with_durable_job_runtime(runtime),
        );
        member.ensure_recovered().await.expect("recover");
        let terminal = terminal_of(&service, &job_id, Duration::from_secs(15)).await;
        assert!(
            matches!(terminal, Some(JobTerminalResult::Succeeded { .. })),
            "the monitor is run again: {terminal:?}"
        );
        assert_eq!(
            std::fs::read_to_string(temp.path().join("monitor-ran")).expect("the script ran"),
            format!("home: slot:{}", "recorded-monitor-canary".len()),
            "it ran from an empty environment with the recovering manager's slot"
        );
    }

    /// The mob a job is counted under is read from the member address the
    /// host recorded. An id outside the member namespaces names no mob, so
    /// its job is held to no mob limit; a member address that does not parse
    /// is a scope of its own.
    #[test]
    fn the_mob_scope_of_a_job_is_read_from_a_member_address_only() {
        let scope = |id: &str| {
            mob_scope_prefix(&meerkat_jobs::OriginMemberId::new(id).expect("origin member id"))
        };
        assert_eq!(
            scope("rt:mob-member:ops:018f6a3e-0000-7000-8000-000000000001:anna:1").as_deref(),
            Some("rt:mob-member:ops:018f6a3e-0000-7000-8000-000000000001:"),
            "every member of the mob's incarnation begins with it"
        );
        assert_eq!(
            scope("rt:member:ops:anna:1").as_deref(),
            Some("rt:member:ops:")
        );
        assert_eq!(
            scope("host-session-41"),
            None,
            "an id that is no member address names no mob"
        );
        assert_eq!(
            scope("rt:mob-member:ops:anna").as_deref(),
            Some("rt:mob-member:ops:anna"),
            "a member address that does not parse is its own scope, whole"
        );
    }

    /// The end of a session's shell jobs reads its caller's deadline before
    /// each job's request and asks no further job once it has passed. The
    /// SQLite job store runs its statements where it is called, so a timeout
    /// around the step could not stop it between jobs: without the check a
    /// step whose deadline had passed still asked every job. With a deadline
    /// that has passed no job is asked and each is listed as not reached;
    /// with one that holds every job is asked; a step without a deadline
    /// then finds nothing left to ask.
    #[tokio::test]
    async fn the_end_of_a_sessions_jobs_asks_no_job_once_its_deadline_has_passed() {
        let temp = TempDir::new().expect("tempdir");
        let store: Arc<dyn DetachedJobStore> = Arc::new(
            SqliteDetachedJobStore::open(temp.path().join("jobs.db"))
                .expect("open detached job store"),
        );
        let service = DetachedJobService::new(store.clone());
        let session = SessionId::new();
        let mut job_ids = Vec::new();
        for index in 0..3 {
            let mut spec = test_job_spec(session.clone());
            spec.execution_intent_id =
                ExecutionIntentId::from_string(format!("deadline-intent-{index}")).expect("intent");
            spec.submission_key =
                JobSubmissionKey::new(format!("deadline-submission-{index}")).expect("submission");
            job_ids.push(service.submit(spec).await.expect("submit").job_id);
        }

        let passed = Instant::now();
        let end = end_session_shell_jobs(store.clone(), "test-realm", &session, Some(passed))
            .await
            .expect("the step answers");
        let mut not_reached = end.not_reached.clone();
        not_reached.sort_by(|left, right| left.as_str().cmp(right.as_str()));
        let mut expected = job_ids.clone();
        expected.sort_by(|left, right| left.as_str().cmp(right.as_str()));
        assert_eq!(
            (
                end.cancelled.len(),
                end.cancel_requested.len(),
                end.unanswered.len(),
                not_reached
            ),
            (0, 0, 0, expected),
            "a step whose deadline has passed asks no job and lists each as not reached"
        );
        for job_id in &job_ids {
            let job = service.get(job_id).await.expect("read").expect("job");
            assert!(
                job.terminal_result.is_none() && !job.cancel_requested,
                "a job that was not reached is untouched: terminal {:?}, cancel requested: {}",
                job.terminal_result,
                job.cancel_requested
            );
        }

        let holds = Instant::now() + Duration::from_mins(1);
        let end = end_session_shell_jobs(store.clone(), "test-realm", &session, Some(holds))
            .await
            .expect("end the session's jobs");
        assert_eq!(
            (
                end.cancelled.len(),
                end.cancel_requested.len(),
                end.unanswered.len(),
                end.not_reached.len()
            ),
            (3, 0, 0, 0),
            "under a deadline that holds every unclaimed job of the session is cancelled: {end:?}"
        );

        let again = end_session_shell_jobs(store, "test-realm", &session, None)
            .await
            .expect("ask again");
        assert_eq!(
            again,
            SessionShellJobsEnd::default(),
            "a second step finds nothing left to ask"
        );
    }

    /// A job ended with its session holds the cause on its own record,
    /// read back through the SQLite store, and a job its caller cancelled
    /// holds none: the two are told apart by a typed fact of the record.
    #[tokio::test]
    async fn a_job_ended_with_its_session_holds_the_cause_and_a_callers_cancel_holds_none() {
        let temp = TempDir::new().expect("tempdir");
        let store: Arc<dyn DetachedJobStore> = Arc::new(
            SqliteDetachedJobStore::open(temp.path().join("jobs.db"))
                .expect("open detached job store"),
        );
        let service = DetachedJobService::new(store.clone());
        let session = SessionId::new();
        let mut job_ids = Vec::new();
        for name in ["by-caller", "with-session"] {
            let mut spec = test_job_spec(session.clone());
            spec.execution_intent_id =
                ExecutionIntentId::from_string(format!("cause-intent-{name}")).expect("intent");
            spec.submission_key =
                JobSubmissionKey::new(format!("cause-submission-{name}")).expect("submission");
            job_ids.push(service.submit(spec).await.expect("submit").job_id);
        }
        let (by_caller, with_session) = (job_ids[0].clone(), job_ids[1].clone());

        let cancelled = service
            .request_cancel(&by_caller)
            .await
            .expect("the caller's cancel");
        assert_eq!(
            cancelled.terminal_result,
            Some(JobTerminalResult::Cancelled)
        );

        let end = end_session_shell_jobs(store.clone(), "test-realm", &session, None)
            .await
            .expect("end the session's jobs");
        assert_eq!(
            (
                end.cancelled.clone(),
                end.cancel_requested.len(),
                end.unanswered.len(),
                end.not_reached.len()
            ),
            (vec![with_session.clone()], 0, 0, 0),
            "the session's one open job is cancelled: {end:?}"
        );

        let reopened = DetachedJobService::new(store);
        assert_eq!(
            reopened.cancel_cause(&with_session).await.expect("read"),
            Some(meerkat_jobs::JobCancelCause::OriginSessionArchived),
            "a job ended with its session holds no cause"
        );
        assert_eq!(
            reopened.cancel_cause(&by_caller).await.expect("read"),
            None,
            "a caller's cancel was given a cause"
        );
    }

    /// The read of a session's shell jobs that have not ended names exactly
    /// those: a job of the session with no terminal result. A job of the
    /// session that has ended, a job of another session, a job of the session
    /// that another runner runs and any job under another realm tag are not
    /// named. Once the named job has ended, none is named.
    #[tokio::test]
    async fn the_jobs_of_a_session_that_have_not_ended_are_named_and_no_other() {
        let temp = TempDir::new().expect("tempdir");
        let store: Arc<dyn DetachedJobStore> = Arc::new(
            SqliteDetachedJobStore::open(temp.path().join("jobs.db"))
                .expect("open detached job store"),
        );
        let service = DetachedJobService::new(store.clone());
        let session = SessionId::new();
        let other_session = SessionId::new();
        let a_spec = |origin: &SessionId, tag: &str| {
            let mut spec = test_job_spec(origin.clone());
            spec.execution_intent_id =
                ExecutionIntentId::from_string(format!("not-ended-intent-{tag}")).expect("intent");
            spec.submission_key =
                JobSubmissionKey::new(format!("not-ended-submission-{tag}")).expect("submission");
            spec
        };
        let open = service
            .submit(a_spec(&session, "open"))
            .await
            .expect("submit")
            .job_id;
        let ended = service
            .submit(a_spec(&session, "ended"))
            .await
            .expect("submit")
            .job_id;
        let cancelled = service.request_cancel(&ended).await.expect("cancel");
        assert_eq!(
            cancelled.terminal_result,
            Some(JobTerminalResult::Cancelled),
            "staging: an unclaimed job is cancelled at once"
        );
        service
            .submit(a_spec(&other_session, "other-session"))
            .await
            .expect("submit");
        let mut other_kind = a_spec(&session, "other-kind");
        other_kind.runner =
            meerkat_jobs::RunnerIdentity::new("host.callback", "v1").expect("runner");
        service.submit(other_kind).await.expect("submit");

        assert_eq!(
            session_shell_jobs_not_ended(store.clone(), "test-realm", &session)
                .await
                .expect("read the session's jobs"),
            vec![open.clone()],
            "only the session's own shell job without a terminal result is named"
        );
        assert!(
            session_shell_jobs_not_ended(store.clone(), "another-realm", &session)
                .await
                .expect("read under another realm tag")
                .is_empty(),
            "no job is named under another realm tag"
        );

        service.request_cancel(&open).await.expect("cancel");
        assert!(
            session_shell_jobs_not_ended(store, "test-realm", &session)
                .await
                .expect("read again")
                .is_empty(),
            "once its end is recorded the job is named no more"
        );
    }

    /// A job's end that the registry refuses, for an operation that then
    /// holds a job's end, is no error: another party applied that end after
    /// this one read the operation. A refusal for an operation that holds no
    /// job's end stands, whether the registry does not hold the operation or
    /// its registration's teardown ended it. And a party that reads the
    /// operation first applies nothing to one that is over.
    #[test]
    fn a_refused_end_of_an_operation_that_holds_a_job_end_is_no_error() {
        let registry = RuntimeOpsLifecycleRegistry::new();
        let ended = OperationId::new();
        registry
            .register_operation_with_admission_limit(
                OperationSpec {
                    id: ended.clone(),
                    kind: OperationKind::BackgroundToolOp,
                    owner_session_id: SessionId::new(),
                    display_name: "shell background job of this row".to_string(),
                    source_label: JOB_OPERATION_SOURCE.to_string(),
                    operation_source: None,
                    child_session_id: None,
                    expect_peer_channel: false,
                },
                None,
            )
            .expect("register the operation");
        registry
            .provisioning_succeeded(&ended)
            .expect("start the operation");
        let cancelled = JobStatus::Cancelled { duration_secs: 0.0 };

        // The first party applies the end.
        assert!(
            apply_end_unless_over(
                &registry,
                &ended,
                &cancelled,
                StarterJobEndApplier::CancelEntry
            )
            .expect("the first apply"),
            "the first party applied the end"
        );
        // A party that read the operation before that end applies it too:
        // the registry takes one end for an operation.
        let refusal = project_legacy_operation(
            &registry,
            &ended,
            &cancelled,
            StarterJobEndApplier::RecoveryPass,
        )
        .expect_err("the registry refuses a second end");
        over_after_refusal(&registry, &ended, refusal)
            .expect("the operation reads over, so the refusal is no error");
        // A party that reads first applies nothing.
        assert!(
            !apply_end_unless_over(
                &registry,
                &ended,
                &cancelled,
                StarterJobEndApplier::RecoveryPass
            )
            .expect("the later apply"),
            "nothing is applied to an operation that is over"
        );

        // A refusal for an operation that is not over stands.
        let unknown = OperationId::new();
        let refusal = project_legacy_operation(
            &registry,
            &unknown,
            &cancelled,
            StarterJobEndApplier::RecoveryPass,
        )
        .expect_err("an operation the registry does not hold is refused");
        assert!(
            over_after_refusal(&registry, &unknown, refusal).is_err(),
            "a refusal for an operation that does not read over stands"
        );

        // An operation that its registration's teardown ended is over and
        // holds no job's end: nothing was applied for the job, so the
        // refusal stands there too, and the worker applies to it as before.
        let torn_down = RuntimeOpsLifecycleRegistry::new();
        let live = OperationId::new();
        torn_down
            .register_operation_with_admission_limit(
                OperationSpec {
                    id: live.clone(),
                    kind: OperationKind::BackgroundToolOp,
                    owner_session_id: SessionId::new(),
                    display_name: "shell background job of a torn down registration".to_string(),
                    source_label: JOB_OPERATION_SOURCE.to_string(),
                    operation_source: None,
                    child_session_id: None,
                    expect_peer_channel: false,
                },
                None,
            )
            .expect("register the operation");
        torn_down
            .provisioning_succeeded(&live)
            .expect("start the operation");
        torn_down
            .terminate_owner("the registration is torn down".to_string())
            .expect("tear the registration down");
        assert!(operation_is_over(&torn_down, &live).expect("read the operation"));
        assert!(
            !operation_holds_a_job_end(&torn_down, &live).expect("read the operation"),
            "a teardown is not a job's end"
        );
        let refusal = project_legacy_operation(
            &torn_down,
            &live,
            &cancelled,
            StarterJobEndApplier::RecoveryPass,
        )
        .expect_err("an operation the teardown ended takes no end");
        assert!(
            over_after_refusal(&torn_down, &live, refusal).is_err(),
            "a refusal for an operation the teardown ended stands"
        );
        assert!(
            apply_end_its_worker_observed(&torn_down, &live, &cancelled).is_err(),
            "the worker's apply to an operation the teardown ended is refused"
        );
        // And the worker leaves an operation alone that holds a job's end.
        apply_end_its_worker_observed(&registry, &ended, &cancelled)
            .expect("the worker applies nothing to an operation that holds a job's end");
    }

    /// The store and service of the rows that pin which stored cancelled
    /// end is its attempt's own write.
    fn cancel_fact_store(temp: &TempDir) -> (Arc<dyn DetachedJobStore>, DetachedJobService) {
        let store: Arc<dyn DetachedJobStore> = Arc::new(
            SqliteDetachedJobStore::open(temp.path().join("cancel-fact.db"))
                .expect("open detached job store"),
        );
        (store.clone(), DetachedJobService::new(store))
    }

    /// A claim whose lease runs from `claimed_at_ms` to `lease_expires_at_ms`.
    fn claim_between(worker: &str, claimed_at_ms: u64, lease_expires_at_ms: u64) -> AttemptClaim {
        AttemptClaim::new(
            WorkerId::new(worker).expect("worker"),
            claimed_at_ms,
            lease_expires_at_ms,
            RunnerHandleRef::new(format!("handle-of-{worker}")).expect("handle"),
        )
    }

    async fn stored_cancelled(
        store: &Arc<dyn DetachedJobStore>,
        job_id: &meerkat_jobs::JobId,
    ) -> StoredJob {
        let stored = store
            .get(job_id)
            .await
            .expect("read the stored job")
            .expect("the stored job");
        assert_eq!(
            stored.terminal_result,
            Some(JobTerminalResult::Cancelled),
            "staging: the job is cancelled"
        );
        stored
    }

    /// A job cancelled while it was queued: no attempt was ever claimed, so
    /// the end is not an attempt's write, and a pass applies it as a
    /// recovery pass's.
    #[tokio::test]
    async fn a_job_cancelled_while_queued_is_not_cancelled_by_its_attempt() {
        let temp = TempDir::new().expect("tempdir");
        let (store, service) = cancel_fact_store(&temp);
        let job = service
            .submit(test_job_spec(SessionId::new()))
            .await
            .expect("submit")
            .job_id;
        service.request_cancel(&job).await.expect("cancel");

        let stored = stored_cancelled(&store, &job).await;
        assert_eq!(stored.machine_state.attempt_count, 0);
        assert!(!cancelled_by_its_attempt(&stored));
        assert_eq!(
            stored_end_applier(&stored),
            StarterJobEndApplier::RecoveryPass
        );
    }

    /// A job cancelled after its worker's lease ran out and the loss was
    /// observed: the request ended it, no attempt did.
    #[tokio::test]
    async fn a_job_cancelled_after_its_lease_ran_out_is_not_cancelled_by_its_attempt() {
        let temp = TempDir::new().expect("tempdir");
        let (store, service) = cancel_fact_store(&temp);
        let job = service
            .submit(test_job_spec(SessionId::new()))
            .await
            .expect("submit")
            .job_id;
        let claimed = service
            .claim_attempt(&job, claim_between("worker-that-is-lost", 1, 2))
            .await
            .expect("claim");
        service
            .observe_lease_expired(&job, (&claimed).into(), 3)
            .await
            .expect("observe the loss");
        service.request_cancel(&job).await.expect("cancel");

        let stored = stored_cancelled(&store, &job).await;
        assert_eq!(stored.machine_state.attempt_count, 1);
        assert!(
            stored.machine_state.lease_expired,
            "the machine recorded the lease as run out"
        );
        assert!(!cancelled_by_its_attempt(&stored));
        assert_eq!(
            stored_end_applier(&stored),
            StarterJobEndApplier::RecoveryPass
        );
    }

    /// A job cancelled while a retry was scheduled after its worker was
    /// lost: scheduling the retry does not clear the record that the lease
    /// ran out, and the request ended the job.
    #[tokio::test]
    async fn a_job_cancelled_with_a_retry_scheduled_is_not_cancelled_by_its_attempt() {
        let temp = TempDir::new().expect("tempdir");
        let session_id = SessionId::new();
        let (runtime, store, _config) = durable_fixture(&temp, session_id.clone());
        let service = DetachedJobService::new(store.clone());
        let job = service
            .submit(test_monitor_job_spec(&runtime, session_id, "cancel-fact-retry").await)
            .await
            .expect("submit")
            .job_id;
        let claimed = service
            .claim_attempt(&job, claim_between("worker-before-the-retry", 1, 2))
            .await
            .expect("claim");
        service
            .record_checkpoint(
                &job,
                (&claimed).into(),
                meerkat_jobs::CheckpointRef::new("checkpoint:v1").expect("checkpoint"),
                2,
            )
            .await
            .expect("checkpoint");
        service
            .observe_lease_expired(&job, (&claimed).into(), 3)
            .await
            .expect("observe the loss");
        service
            .schedule_retry(&job, unix_time_ms().saturating_add(60_000))
            .await
            .expect("schedule the retry");
        service.request_cancel(&job).await.expect("cancel");

        let stored = stored_cancelled(&store, &job).await;
        assert_eq!(stored.machine_state.attempt_count, 1);
        assert!(stored.machine_state.lease_expired);
        assert!(!cancelled_by_its_attempt(&stored));
        assert_eq!(
            stored_end_applier(&stored),
            StarterJobEndApplier::RecoveryPass
        );
    }

    /// A running job whose attempt acknowledged the requested cancel inside
    /// its lease: the end is the attempt's own write, and a pass applies it
    /// as the attempt does.
    #[tokio::test]
    async fn a_cancel_its_attempt_acknowledged_is_cancelled_by_its_attempt() {
        let temp = TempDir::new().expect("tempdir");
        let (store, service) = cancel_fact_store(&temp);
        let job = service
            .submit(test_job_spec(SessionId::new()))
            .await
            .expect("submit")
            .job_id;
        let now = unix_time_ms();
        let claimed = service
            .claim_attempt(
                &job,
                claim_between("worker-that-acknowledges", now, now.saturating_add(60_000)),
            )
            .await
            .expect("claim");
        let requested = service.request_cancel(&job).await.expect("request");
        assert_eq!(
            requested.terminal_result, None,
            "staging: a running job's cancel is only requested"
        );
        service
            .acknowledge_cancel(&job, (&claimed).into(), now)
            .await
            .expect("the attempt acknowledges the cancel");

        let stored = stored_cancelled(&store, &job).await;
        assert!(cancelled_by_its_attempt(&stored));
        assert_eq!(
            stored_end_applier(&stored),
            StarterJobEndApplier::LiveAttempt
        );
    }

    /// The same end read long after the lease's time, and after a recovery
    /// pass of the session's manager has run over the job: it still reads as
    /// the attempt's own. The fact is the stored members as the machine left
    /// them; no clock is compared with the lease when it is read.
    #[tokio::test]
    async fn a_cancel_its_attempt_acknowledged_reads_the_same_after_the_leases_time() {
        let temp = TempDir::new().expect("tempdir");
        let session_id = SessionId::new();
        let (runtime, store, config) = durable_fixture(&temp, session_id.clone());
        let service = DetachedJobService::new(store.clone());
        let job = service
            .submit(test_job_spec(session_id))
            .await
            .expect("submit")
            .job_id;
        // A lease that ran from 1 ms to 2 ms of the epoch: its time is long
        // past whenever this row runs.
        let claimed = service
            .claim_attempt(&job, claim_between("worker-of-a-short-lease", 1, 2))
            .await
            .expect("claim");
        service.request_cancel(&job).await.expect("request");
        service
            .acknowledge_cancel(&job, (&claimed).into(), 2)
            .await
            .expect("the attempt acknowledges the cancel inside its lease");
        assert!(unix_time_ms() > 2, "staging: the lease's time has passed");

        let stored = stored_cancelled(&store, &job).await;
        assert!(cancelled_by_its_attempt(&stored));

        let manager = JobManager::new(config).with_durable_job_runtime(runtime);
        manager
            .ensure_recovered()
            .await
            .expect("the recovery pass runs over the ended job");
        let stored = stored_cancelled(&store, &job).await;
        assert!(
            !stored.machine_state.lease_expired,
            "a pass records no lease expiry for a job that has ended"
        );
        assert!(cancelled_by_its_attempt(&stored));
        assert_eq!(
            stored_end_applier(&stored),
            StarterJobEndApplier::LiveAttempt
        );
    }
}
