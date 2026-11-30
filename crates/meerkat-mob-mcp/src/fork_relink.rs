//! Re-link fork_off children after a host restart.
//!
//! A detached fork child's outcome is delivered by a process-local custodian.
//! If the host restarts while a child runs, that custodian is gone while the
//! child (and its durable [`meerkat_mob::ForkJobRecord`]) survives. This pass
//! runs once after restore and, for every seated child with a fork job:
//!
//! - job already over (its completion was admitted to the forker before the
//!   restart): left alone, whatever its limit, since the child may be doing
//!   later work that is not this job's; except a job that ended by its limit
//!   (its committed record is `max_run_elapsed`), whose child is retired if a
//!   crash or failure left it seated;
//! - already finished (its reply to the job is durable: the runtime's
//!   terminal receipt for the job turn's input, or, for a record without a
//!   turn delivery identity, the child's transcript after the fork prefix):
//!   delivers that result, however late the restart landed, and leaves the
//!   child seated; the opt-in `max_run` limit only bounds a run still going;
//! - still running: waits for the run to end, racing the opt-in `max_run`
//!   limit measured from the original start, then delivers the outcome; when
//!   the limit wins, the run is cancelled and `max_run_elapsed` delivered,
//!   and the child (with its descendants) is retired only once that outcome
//!   is settled, so a delivery that must wait keeps the job on record;
//! - idle with its durable reply: delivers that result;
//! - idle without one (the turn did not survive the restart): delivers a
//!   `restart_interrupted` outcome and leaves the child seated for its forker.
//!
//! A job whose turn was admitted under a stable delivery identity (every job
//! on a runtime-backed host) is settled from the runtime's terminal receipt
//! for that input alone (`relink_by_receipt`): a completed turn is
//! `completed`; the turn's own failure is `failed` with its typed error, and
//! the child is retired as the live custodian retires it; an end imposed from
//! outside (stop, destroy, cancel), an input no run answered, or one never
//! admitted is `restart_interrupted`. An input still owed a terminal is
//! watched, never settled from member status: after a restart it is requeued
//! and the child can read idle before the recovered run opens.
//!
//! A status read that does not observe the child (the mob's status
//! observation capacity stayed full past its admission wait, the actor did
//! not answer, or a read failed) says nothing about the child's state: the
//! pass reads again after a growing pause, and never takes it for an idle
//! child.
//! A read whose run state is unknown (the member was busy and the status
//! projection's bounded runtime read did not answer) is settled by reading
//! the child's runtime state directly.
//!
//! The owner is resolved from the job's owner session before anything can
//! retire the child, never from the child's roster entry. A member of the
//! child's mob is revived through its mob. A child forked in its forker's
//! turn (fork_off) is owned by a member of its own mob, so an owner session
//! no longer seated there (the forker was respawned or retired) is gone. Any
//! other owner (a job a library host bound) is looked up among the host's
//! managed mobs when delivering, read afresh, and is otherwise a plain
//! session, revived through the host's owner hook.
//!
//! Delivery is what the live custodian does: the outcome is committed once
//! as the child mob's `ForkJobTerminal` and submitted to the owner as a
//! continuation under the job's key (`fork_off:{job_id}`), so a job already
//! delivered before the restart is never recorded twice. The continuation is
//! durable from submission: a forker that cannot be served yet (its mob is
//! not running, or the mob's resume of it is still in progress) receives it
//! when it is, from the host's delivery owner, with no pass of its own.
//!
//! A retirement the settled outcome requires (the job turn's own failure, or
//! `max_run_elapsed`) that fails is retried for at most
//! `CHILD_RETIREMENT_RETRY_BUDGET`, within that child's own settlement, and
//! its result is typed ([`ChildRetirement`], in each [`ForkRelinkReport`]
//! and [`ForkRelinkOutcome`]). A child whose retirement still fails stays
//! seated with its job record, and the next pass retires it.

use std::sync::Arc;
use std::time::Duration;

use std::collections::BTreeMap;

use meerkat_mob::{
    AgentIdentity, ForkJobRecord, MemberRunState, MobControlPrincipal, MobError, MobHandle, MobId,
};
use meerkat_runtime::stack_relief::{OwnFrameFuture, box_in_own_frame};

use crate::MobMcpState;
use crate::agent_tools::{
    ForkOffCompletion, ForkOffCompletionStatus, RestartInterruptedReason, TOOL_FORK_OFF,
};
#[cfg(target_arch = "wasm32")]
use crate::tokio;

/// What the re-link pass did for one child.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum ForkRelinkAction {
    /// The outcome was recorded in the forker's transcript now.
    Delivered,
    /// The outcome had already been recorded before the restart.
    AlreadyDelivered,
    /// The forker is gone (retired, or its session archived or deleted), so
    /// the outcome can never be delivered.
    OwnerGone,
    /// Delivery failed.
    Failed(String),
}

/// The retirement a child's settled outcome requires (its own turn failed,
/// or it ran past its `max_run`), as the re-link left it.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum ChildRetirement {
    /// Nothing to retire now: the outcome does not retire the child, or its
    /// delivery did not settle.
    NotRequired,
    /// The child, with its descendants, is retired (or was already gone).
    Retired,
    /// A retirement of the child was still in progress when the re-link's
    /// retries ended. Its saga keeps the child's teardown authority, and
    /// finishes when it converges or when the retirement is driven again, as
    /// the next pass does.
    InProgress,
    /// The retirement failed, retries included: the re-link retries a failed
    /// retirement for about ten seconds. The child stays seated with its job
    /// record, so the next pass (after a restart, or an explicit
    /// `MobMcpState::relink_restored_fork_children`) retires it.
    Failed {
        /// The last retirement error.
        error: String,
    },
}

/// What re-linking one child did: its delivery, and the retirement its
/// outcome requires.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct ForkRelinkOutcome {
    pub action: ForkRelinkAction,
    pub child_retirement: ChildRetirement,
}

impl ForkRelinkOutcome {
    fn new(action: ForkRelinkAction, child_retirement: ChildRetirement) -> Self {
        Self {
            action,
            child_retirement,
        }
    }

    /// A delivery whose outcome retires nothing.
    fn retiring_nothing(action: ForkRelinkAction) -> Self {
        Self::new(action, ChildRetirement::NotRequired)
    }
}

/// One child's re-link result.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ForkRelinkReport {
    pub mob_id: MobId,
    pub child: AgentIdentity,
    pub job_id: String,
    pub action: ForkRelinkAction,
    /// The retirement the child's outcome requires.
    pub child_retirement: ChildRetirement,
}

/// How a re-link delivers an outcome to a job's owner.
#[derive(Clone)]
pub struct RelinkDelivery {
    /// The runtime whose durable inputs hold the job turns' receipts and any
    /// completion admitted before the restart.
    runtime: Option<Arc<meerkat_runtime::MeerkatMachine>>,
    /// Where outcomes are submitted; `None` on a host that never bound its
    /// delivery inbox, which cannot deliver.
    completions: Option<crate::detached_completion_sink::DetachedCompletionSink>,
    /// The host's managed mobs, read afresh each time an owner bound outside
    /// the child's mob is looked up, so a mob inserted later is found.
    managed_mobs: Option<ManagedMobs>,
    /// Scripted outcomes for the next child retirements, one per retirement,
    /// before any reaches the mob (a test seam: a test build's field only).
    #[cfg(test)]
    #[cfg(not(target_arch = "wasm32"))]
    child_retirement_script:
        Option<Arc<std::sync::Mutex<std::collections::VecDeque<InjectedChildRetirement>>>>,
}

/// What a scripted child retirement does instead of reaching the mob (a test
/// seam: see [`RelinkDelivery::with_child_retirement_script`]).
#[cfg(test)]
#[cfg(not(target_arch = "wasm32"))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum InjectedChildRetirement {
    /// Fails, as a retirement whose cleanup fails does.
    Fail,
    /// Answers that the retirement is still in progress, as a saga whose
    /// runtime teardown did not converge does: it keeps the teardown
    /// authority for a retry to finish.
    InProgress,
    /// Never answers.
    Hang,
}

impl RelinkDelivery {
    /// The delivery of `state`: its runtime, its continuation owner, and its
    /// managed mobs as a live view.
    pub fn from_state(state: &MobMcpState) -> Self {
        Self {
            runtime: state.runtime_adapter_for_relink(),
            completions: state.detached_delivery_route().ok(),
            managed_mobs: Some(state.managed_mobs()),
            #[cfg(test)]
            #[cfg(not(target_arch = "wasm32"))]
            child_retirement_script: None,
        }
    }

    /// This delivery looking an owner up in the child's own mob only: any
    /// other owner is a plain session.
    #[doc(hidden)]
    #[must_use]
    pub fn without_managed_mobs(mut self) -> Self {
        self.managed_mobs = None;
        self
    }

    /// This delivery failing its next `count` child retirements before they
    /// reach the mob, as a retirement whose cleanup fails does (a test seam).
    #[cfg(test)]
    #[cfg(not(target_arch = "wasm32"))]
    #[must_use]
    pub(crate) fn with_child_retirement_faults(self, count: usize) -> Self {
        self.with_child_retirement_script(std::iter::repeat_n(InjectedChildRetirement::Fail, count))
    }

    /// This delivery answering its next child retirements from `script`, one
    /// per retirement, before any reaches the mob; once the script is spent,
    /// retirements reach the mob (a test seam).
    #[cfg(test)]
    #[cfg(not(target_arch = "wasm32"))]
    #[must_use]
    pub(crate) fn with_child_retirement_script(
        mut self,
        script: impl IntoIterator<Item = InjectedChildRetirement>,
    ) -> Self {
        self.child_retirement_script = Some(Arc::new(std::sync::Mutex::new(
            script.into_iter().collect(),
        )));
        self
    }

    /// Retire `child` with its descendants: every retirement the re-link
    /// makes goes through here. In a test build a scripted outcome, while
    /// one is left, answers in the mob's place; no other build has a script
    /// to read, so there the delivery itself is not read.
    async fn retire_child(
        &self,
        handle: &MobHandle,
        child: &AgentIdentity,
    ) -> Result<(), MobError> {
        #[cfg(test)]
        #[cfg(not(target_arch = "wasm32"))]
        {
            let injected = self.child_retirement_script.as_ref().and_then(|script| {
                script
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .pop_front()
            });
            if let Some(injected) = injected {
                return match injected {
                    InjectedChildRetirement::Fail => Err(MobError::Internal(
                        "injected re-link child retirement failure".to_string(),
                    )),
                    InjectedChildRetirement::InProgress => Err(MobError::RetirementInProgress {
                        session_id: meerkat_core::SessionId::new(),
                        stage: "injected: the runtime teardown did not converge".to_string(),
                    }),
                    InjectedChildRetirement::Hang => std::future::pending().await,
                };
            }
        }
        handle.retire_with_descendants(child.clone()).await
    }

    /// The member seated on `owner_session_id` in a mob other than
    /// `child_mob`, among the managed mobs now.
    async fn member_elsewhere(
        &self,
        child_mob: &MobId,
        owner_session_id: &meerkat_core::SessionId,
    ) -> Option<(MobHandle, AgentIdentity)> {
        let candidates = match &self.managed_mobs {
            Some(managed) => managed.handles().await,
            None => Vec::new(),
        };
        for candidate in candidates {
            if candidate.mob_id() == child_mob {
                continue;
            }
            let owner = candidate
                .roster()
                .await
                .find_by_bridge_session_id(owner_session_id)
                .map(|entry| entry.agent_identity.clone());
            if let Some(owner) = owner {
                return Some((candidate, owner));
            }
        }
        None
    }
}

/// A live view of the mobs a host manages (see
/// `RelinkDelivery::managed_mobs`).
#[derive(Clone)]
pub struct ManagedMobs {
    hosted: Arc<crate::hosted_set::HostedSet>,
    principal: MobControlPrincipal,
}

impl ManagedMobs {
    pub(crate) fn new(
        hosted: Arc<crate::hosted_set::HostedSet>,
        principal: MobControlPrincipal,
    ) -> Self {
        Self { hosted, principal }
    }

    /// The handles of every mob managed now.
    async fn handles(&self) -> Vec<MobHandle> {
        self.hosted
            .read()
            .await
            .managed_handles()
            .map(|(_, handle)| {
                handle
                    .clone()
                    .with_command_authority(meerkat_mob::CommandAuthority::principal(
                        self.principal.clone(),
                    ))
            })
            .collect()
    }
}

const WATCH_INTERVAL: Duration = Duration::from_millis(500);

/// How long the re-link keeps waiting on a child whose member status reads
/// settled while its last turn's boundary commit is not confirmed, before it
/// stops waiting for that commit.
///
/// The commit is unconfirmed while the runtime shows machine evidence that it
/// has not landed (a run input still `Staged`, `Applied` or
/// `AppliedPendingConsumption`, or degraded durability after a boundary
/// commit failed) or while its read is inconclusive (it timed out or failed).
/// A healthy boundary commit is one store transaction behind the run (23-76
/// ms measured on a loaded 4-core runner), so five minutes is far past any
/// commit that is going to land. The ceiling bounds the ones that do not,
/// for example a commit whose failure left durability degraded, which a job
/// without `max_run` would otherwise wait on for good.
///
/// At the ceiling the re-link delivers `restart_interrupted`. The typed
/// reason `commit_never_landed` is set only when the reading at the ceiling
/// is machine evidence; an inconclusive reading carries no reason. Only a
/// reading that shows the child running again restarts the wait; a status
/// read that did not observe the child does not. [`relink_child_within`]
/// takes the ceiling explicitly.
pub const COMMIT_PENDING_CEILING: Duration = Duration::from_mins(5);

/// Upper bound on one read of a child's run inputs. The read waits for the
/// child's session driver, which a boundary commit in progress holds; a read
/// that has not answered in this long is inconclusive (the driver was busy,
/// with a commit or with other work), not evidence of a pending commit.
const RUN_INPUT_READ_TIMEOUT: Duration = Duration::from_secs(5);

/// Upper bound on one read of a child's member status in the receipt watch
/// (it reads the mob actor, and may read the runtime); a read that does not
/// answer in this long is inconclusive.
const STATUS_READ_TIMEOUT: Duration = Duration::from_secs(5);

/// How long one wait on a job turn's receipt lasts before the re-link looks
/// at the child's status again (the wait returns as soon as the receipt
/// exists). The last read of the receipt before a ceiling delivery waits
/// this long too.
const RECEIPT_WAIT_SLICE: Duration = Duration::from_secs(2);

/// Last receipt reads at the commit ceiling in a row that may say nothing
/// (the read did not observe the member or its runtime within its bound, or
/// it failed) before the receipt watch stops waiting. Such a read is not
/// evidence that no receipt exists: a read that waits for a driver the
/// receipt's own commit holds reads the same. Once this many are spent the
/// watch delivers `restart_interrupted` naming no cause; a reading that
/// shows the child running starts the count again.
const MAX_INCONCLUSIVE_CEILING_READS: u32 = 3;

/// First pause before reading a child's status again after a read that did
/// not observe it. Each further unobserved read in a row doubles the pause, up
/// to [`UNOBSERVED_RETRY_MAX_INTERVAL`]; an observed read resets it.
const UNOBSERVED_RETRY_INITIAL_INTERVAL: Duration = Duration::from_millis(250);

/// Longest pause between unobserved reads. An unobserved read already waited
/// out the status lane's own admission bound, so retrying faster only adds
/// load to a mob whose status capacity is saturated.
const UNOBSERVED_RETRY_MAX_INTERVAL: Duration = Duration::from_secs(5);

/// Pause schedule between status reads that did not observe a child.
#[derive(Debug, Default)]
struct UnobservedBackoff {
    consecutive: u32,
}

impl UnobservedBackoff {
    /// The pause before the next read after one more unobserved read.
    fn next_pause(&mut self) -> Duration {
        let pause = UNOBSERVED_RETRY_INITIAL_INTERVAL
            .saturating_mul(2_u32.saturating_pow(self.consecutive))
            .min(UNOBSERVED_RETRY_MAX_INTERVAL);
        self.consecutive = self.consecutive.saturating_add(1);
        pause
    }

    /// An observed read restarts the schedule.
    fn reset(&mut self) {
        self.consecutive = 0;
    }
}

fn now_ms() -> u64 {
    u64::try_from(
        meerkat_core::time_compat::SystemTime::now()
            .duration_since(meerkat_core::time_compat::UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis(),
    )
    .unwrap_or(u64::MAX)
}

/// `bound`, cut to the time left before the job's `max_run` deadline
/// (`deadline_ms`, unix milliseconds) when it has one, so that no pause or
/// read in a watch outlasts the limit.
fn within_limit(bound: Duration, deadline_ms: Option<u64>) -> Duration {
    deadline_ms.map_or(bound, |deadline| {
        bound.min(Duration::from_millis(deadline.saturating_sub(now_ms())))
    })
}

/// Re-link every fork child in every managed mob whose job started before
/// `restored_before_ms` (children forked by this process already have a live
/// custodian).
pub async fn relink_restored_fork_children(
    state: &Arc<MobMcpState>,
    restored_before_ms: u64,
    respect_claims: bool,
) -> Vec<ForkRelinkReport> {
    let mut reports = Vec::new();
    let Ok(handles) = state.mob_handles_snapshot().await else {
        return reports;
    };
    let delivery = RelinkDelivery::from_state(state);
    for (mob_id, handle) in handles {
        let claimed = state.claim_fork_relink(&mob_id);
        if claimed || !respect_claims {
            reports.extend(
                relink_mob_fork_children(
                    state.session_service(),
                    delivery.clone(),
                    &mob_id,
                    &handle,
                    restored_before_ms,
                )
                .await,
            );
        }
    }
    reports
}

/// Re-link the fork children of one mob (see the module docs).
pub async fn relink_mob_fork_children(
    service: Arc<dyn meerkat_mob::MobSessionService>,
    delivery: RelinkDelivery,
    mob_id: &MobId,
    handle: &MobHandle,
    restored_before_ms: u64,
) -> Vec<ForkRelinkReport> {
    relink_mob_fork_children_where(
        service,
        delivery,
        mob_id,
        handle,
        restored_before_ms,
        |_, _| true,
    )
    .await
}

/// [`relink_mob_fork_children`] for the children `select` picks (by the
/// child's identity and its job).
async fn relink_mob_fork_children_where(
    service: Arc<dyn meerkat_mob::MobSessionService>,
    delivery: RelinkDelivery,
    mob_id: &MobId,
    handle: &MobHandle,
    restored_before_ms: u64,
    select: impl Fn(&AgentIdentity, &ForkJobRecord) -> bool,
) -> Vec<ForkRelinkReport> {
    // One roster read lists the children and, before anything can retire a
    // child, resolves each job's owner among the mob's members.
    //
    // Known gap (#1497 B.5, owned by the event replay work): only seated
    // children are scanned. A child the previous process's supervisor
    // retired (failed or timed out) before its outcome was committed is not
    // seated, so its job is not found here; the fix scans fork spawn events
    // that have no `ForkJobTerminal`.
    let roster = handle.roster().await;
    let mut children = Vec::new();
    for entry in roster.list() {
        let Some(job) = entry.fork_job.clone() else {
            continue;
        };
        if job.started_at_ms >= restored_before_ms || !select(&entry.agent_identity, &job) {
            continue;
        }
        let owner = match roster.find_by_bridge_session_id(&job.owner_session_id) {
            Some(owner) => JobOwner::Member(handle.clone(), owner.agent_identity.clone()),
            None => JobOwner::unseated(entry.spawned_by.is_some()),
        };
        children.push((entry.agent_identity.clone(), job, owner));
    }
    // The children settle concurrently: observing a member waits for its
    // turn boundary, so one busy child must not hold up the others. They run
    // inside this pass's own task, not on tasks of their own, so a
    // stand-down that aborts the pass has stopped every child's settlement
    // once the pass is dropped. Each child's future, and the settlement it
    // awaits, is built in its own frame and boxed: at opt-level 0 the join's
    // per-child poll frame and this future's own poll frame otherwise each
    // reserved the settlement's full size (about 155 KiB) beneath it.
    let tasks = children
        .into_iter()
        .map(|(child, job, owner)| {
            let service = Arc::clone(&service);
            let delivery = delivery.clone();
            let mob_id = mob_id.clone();
            let handle = handle.clone();
            box_in_own_frame(move || async move {
                let outcome = box_in_own_frame(|| {
                    relink_owned_child(
                        service,
                        &delivery,
                        &mob_id,
                        &handle,
                        &child,
                        &job,
                        owner,
                        COMMIT_PENDING_CEILING,
                    )
                })
                .await;
                ForkRelinkReport {
                    mob_id,
                    child,
                    job_id: job.job_id.clone(),
                    action: outcome.action,
                    child_retirement: outcome.child_retirement,
                }
            })
        })
        .collect::<Vec<_>>();
    futures::future::join_all(tasks).await
}

/// Who receives a fork job's outcome. Resolved from the job's owner session
/// before anything can retire the child, never from the child's own roster
/// entry (a retired child has none).
#[derive(Clone)]
enum JobOwner {
    /// A member of the child's mob: revived through its mob.
    Member(MobHandle, AgentIdentity),
    /// The child was forked in its forker's turn (fork_off), so its owner is
    /// a member of its own mob; that session is not seated there any more
    /// (the forker was respawned or retired). The owner is gone.
    Gone,
    /// Bound to a session outside the child's mob (a job a library host
    /// bound): looked up among the host's mobs when delivering, and a plain
    /// session if it is a member of none.
    Elsewhere,
}

impl JobOwner {
    /// The owner of a job whose owner session is not seated in the child's
    /// mob. `forked_in_turn` is whether the child records its forker as its
    /// spawner.
    fn unseated(forked_in_turn: bool) -> Self {
        if forked_in_turn {
            Self::Gone
        } else {
            Self::Elsewhere
        }
    }

    /// The owner of `child`'s job, read from the child's mob (`handle`).
    async fn resolve(
        handle: &MobHandle,
        child: &AgentIdentity,
        owner_session_id: &meerkat_core::SessionId,
    ) -> Self {
        let roster = handle.roster().await;
        match roster.find_by_bridge_session_id(owner_session_id) {
            Some(owner) => Self::Member(handle.clone(), owner.agent_identity.clone()),
            None => Self::unseated(
                roster
                    .get_by_identity(child)
                    .is_some_and(|entry| entry.spawned_by.is_some()),
            ),
        }
    }
}

/// Settle one fork child and deliver its outcome to the job's owner.
///
/// A child whose reply to the job is already durable delivers that reply
/// first, before any limit is evaluated: the restart may land long after the
/// child finished within its limit, and its real outcome must not be replaced
/// by `max_run_elapsed`. Otherwise observing the child waits for its current
/// turn boundary. With an opt-in `max_run`, that wait is raced against the
/// limit measured from the job's original start. When the limit wins (with
/// still no durable reply) the child's run is cancelled and
/// `max_run_elapsed` delivered; the child and its descendants are retired
/// only once that outcome is settled (delivered, or its owner gone), so a
/// delivery that must wait leaves the job on record for the next pass.
///
/// The owner is resolved from the job's owner session first (see the module
/// docs).
pub async fn relink_child(
    service: Arc<dyn meerkat_mob::MobSessionService>,
    delivery: &RelinkDelivery,
    mob_id: &MobId,
    handle: &MobHandle,
    child: &AgentIdentity,
    job: &ForkJobRecord,
) -> ForkRelinkOutcome {
    relink_child_within(
        service,
        delivery,
        mob_id,
        handle,
        child,
        job,
        COMMIT_PENDING_CEILING,
    )
    .await
}

/// [`relink_child`] with an explicit bound on how long a finished turn's
/// boundary commit is waited for (see [`COMMIT_PENDING_CEILING`]).
pub async fn relink_child_within(
    service: Arc<dyn meerkat_mob::MobSessionService>,
    delivery: &RelinkDelivery,
    mob_id: &MobId,
    handle: &MobHandle,
    child: &AgentIdentity,
    job: &ForkJobRecord,
    commit_pending_ceiling: Duration,
) -> ForkRelinkOutcome {
    let owner = JobOwner::resolve(handle, child, &job.owner_session_id).await;
    box_in_own_frame(|| {
        relink_owned_child(
            service,
            delivery,
            mob_id,
            handle,
            child,
            job,
            owner,
            commit_pending_ceiling,
        )
    })
    .await
}

#[allow(clippy::too_many_arguments)]
async fn relink_owned_child(
    service: Arc<dyn meerkat_mob::MobSessionService>,
    delivery: &RelinkDelivery,
    mob_id: &MobId,
    handle: &MobHandle,
    child: &AgentIdentity,
    job: &ForkJobRecord,
    owner: JobOwner,
    commit_pending_ceiling: Duration,
) -> ForkRelinkOutcome {
    let runtime = delivery.runtime.as_deref();
    // A job whose completion the forker's runtime already admitted is over.
    // The child stays seated for further work that is no longer this job's,
    // so neither the job's limit nor another delivery applies to it. A job
    // whose delivered outcome retires its child (it ended by its limit, or
    // its own turn failed) is the exception: the child is retired, which a
    // crash or failure after delivery can have left undone (retiring is
    // idempotent). The delivered outcome is read typed from the committed
    // record: `restart_interrupted` shares the record's `failed` notice
    // status and must stay seated.
    //
    // The read, like every large future this settlement awaits, is built in
    // its own frame: at opt-level 0 this poll frame otherwise reserved all of
    // them at once (316,592 bytes), beneath the read's whole path through
    // the runtime's command dispatch.
    if let Some(runtime) = runtime
        && let Some(admitted) = box_in_own_frame(|| {
            crate::detached_delivery::admitted_detached_completion(
                runtime,
                &job.owner_session_id,
                TOOL_FORK_OFF,
                &job.job_id,
            )
        })
        .await
    {
        // While the completion input is pending its outcome is only in the
        // admitted input (a crash between admission and the owner's commit
        // leaves exactly that); once its payload is retired the committed
        // record carries it.
        // An outcome that cannot be read retires no child.
        let delivered = match pending_completion(&admitted, mob_id, child, job) {
            Some(pending) => Some(pending),
            None => match committed_completion(&service, mob_id, child, job).await {
                Ok(committed) => committed,
                Err(error) => {
                    tracing::warn!(
                        mob_id = %mob_id,
                        child = %child,
                        %error,
                        "fork_off re-link could not read the owner's committed completion; the child is not retired"
                    );
                    None
                }
            },
        };
        let child_retirement = if delivered.is_some_and(|delivered| delivered.retires_child()) {
            retire_owed_child(
                delivery,
                mob_id,
                handle,
                child,
                "fork_off re-link: the child whose delivered outcome retires it",
            )
            .await
        } else {
            ChildRetirement::NotRequired
        };
        return ForkRelinkOutcome::new(ForkRelinkAction::AlreadyDelivered, child_retirement);
    }
    // A job whose outcome is already committed (its custodian recorded it,
    // then the host went down before the owner admitted it) is settled by
    // that outcome alone: submitted again, idempotently by its key.
    match recorded_terminal(handle, child, job).await {
        Ok(Some(recorded)) => {
            let action =
                box_in_own_frame(|| submit_terminal(delivery, &owner, mob_id, job, &recorded))
                    .await;
            let retires = serde_json::from_value::<CommittedOutcome>(recorded.outcome.clone())
                .is_ok_and(|committed| committed.status.retires_child());
            let child_retirement = if retires
                && matches!(
                    action,
                    ForkRelinkAction::Delivered
                        | ForkRelinkAction::AlreadyDelivered
                        | ForkRelinkAction::OwnerGone
                ) {
                retire_owed_child(
                    delivery,
                    mob_id,
                    handle,
                    child,
                    "fork_off re-link: the child whose recorded outcome retires it",
                )
                .await
            } else {
                ChildRetirement::NotRequired
            };
            return ForkRelinkOutcome::new(action, child_retirement);
        }
        Ok(None) => {}
        Err(error) => return ForkRelinkOutcome::retiring_nothing(ForkRelinkAction::Failed(error)),
    }
    if let Some(turn_delivery) = &job.turn_delivery {
        return box_in_own_frame(|| {
            relink_by_receipt(
                &service,
                delivery,
                &owner,
                mob_id,
                handle,
                child,
                job,
                turn_delivery,
                commit_pending_ceiling,
            )
        })
        .await;
    }
    match durable_reply(&service, mob_id, handle, child, job).await {
        Ok(Some(completion)) => {
            return ForkRelinkOutcome::retiring_nothing(
                deliver(delivery, &owner, mob_id, handle, child, job, completion).await,
            );
        }
        Ok(None) => {}
        Err(error) => tracing::warn!(
            mob_id = %mob_id,
            child = %child,
            %error,
            "fork_off re-link could not read the child's durable reply; observing the child"
        ),
    }
    let deadline_ms = job
        .max_run_ms
        .map(|limit| job.started_at_ms.saturating_add(limit));
    let mut unobserved_backoff = UnobservedBackoff::default();
    let mut commit_watch = CommitWatch::new(commit_pending_ceiling);
    loop {
        // A limit already passed decides at once: the child's run is over
        // unless its reply is durable. Racing a status read against a
        // zero-length timer would decide by chance.
        let remaining_ms = deadline_ms.map(|deadline| deadline.saturating_sub(now_ms()));
        if remaining_ms == Some(0) {
            let completion = match durable_reply(&service, mob_id, handle, child, job).await {
                Ok(Some(completion)) => completion,
                Ok(None) => {
                    return limit_elapsed(&service, delivery, &owner, mob_id, handle, child, job)
                        .await;
                }
                Err(error) => unreadable_reply(mob_id, child, &error),
            };
            return ForkRelinkOutcome::retiring_nothing(
                deliver(delivery, &owner, mob_id, handle, child, job, completion).await,
            );
        }
        let observe = box_in_own_frame(|| observe_child(runtime, handle, child));
        let observed = match remaining_ms {
            None => Some(observe.await),
            Some(remaining_ms) => {
                tokio::select! {
                    observed = observe => Some(observed),
                    () = tokio::time::sleep(Duration::from_millis(remaining_ms)) => None,
                }
            }
        };
        let Some(observed) = observed else {
            // The limit ran down while the child was observed: the next
            // iteration decides it.
            continue;
        };
        if !matches!(observed, ChildObservation::Unobserved(_)) {
            unobserved_backoff.reset();
        }
        let (evidence, detail) = match observed {
            ChildObservation::Running => {
                commit_watch.progressed();
                tokio::time::sleep(within_limit(WATCH_INTERVAL, deadline_ms)).await;
                continue;
            }
            ChildObservation::Settled => {
                let completion = settled_outcome(&service, mob_id, handle, child, job).await;
                return ForkRelinkOutcome::retiring_nothing(
                    deliver(delivery, &owner, mob_id, handle, child, job, completion).await,
                );
            }
            ChildObservation::Unobserved(detail) => {
                // The read says nothing about the child's state, so it
                // neither starts nor restarts the commit wait. A child that
                // finished meanwhile has a durable reply; otherwise read
                // again.
                match durable_reply(&service, mob_id, handle, child, job).await {
                    Ok(Some(completion)) => {
                        return ForkRelinkOutcome::retiring_nothing(
                            deliver(delivery, &owner, mob_id, handle, child, job, completion).await,
                        );
                    }
                    Ok(None) => {}
                    Err(error) => tracing::debug!(
                        mob_id = %mob_id,
                        child = %child,
                        %error,
                        "fork_off re-link could not read the child's durable reply"
                    ),
                }
                tracing::debug!(
                    mob_id = %mob_id,
                    child = %child,
                    detail = %detail,
                    "fork_off re-link could not observe the child; reading again"
                );
                tokio::time::sleep(within_limit(unobserved_backoff.next_pause(), deadline_ms))
                    .await;
                continue;
            }
            ChildObservation::CommitPending(evidence) => {
                // Degraded durability does not say the turn's own commit
                // failed: a reply that is durable is delivered now, not
                // held back to the ceiling.
                if evidence == CommitEvidence::DurabilityDegraded {
                    match durable_reply(&service, mob_id, handle, child, job).await {
                        Ok(Some(completion)) => {
                            return ForkRelinkOutcome::retiring_nothing(
                                deliver(delivery, &owner, mob_id, handle, child, job, completion)
                                    .await,
                            );
                        }
                        Ok(None) => {}
                        Err(error) => tracing::debug!(
                            mob_id = %mob_id,
                            child = %child,
                            %error,
                            "fork_off re-link could not read the child's durable reply"
                        ),
                    }
                }
                (Some(evidence), None)
            }
            ChildObservation::CommitUnconfirmed(detail) => (None, Some(detail)),
        };
        let CommitWatchStep::Ceiling { reason } =
            commit_watch.unconfirmed(meerkat_core::time_compat::Instant::now(), evidence)
        else {
            tokio::time::sleep(within_limit(WATCH_INTERVAL, deadline_ms)).await;
            continue;
        };
        // A reply that did land wins over the bound; one that cannot be
        // read decides nothing about the commit.
        match durable_reply(&service, mob_id, handle, child, job).await {
            Ok(Some(completion)) => {
                return ForkRelinkOutcome::retiring_nothing(
                    deliver(delivery, &owner, mob_id, handle, child, job, completion).await,
                );
            }
            Ok(None) => {}
            Err(error) => {
                return ForkRelinkOutcome::retiring_nothing(
                    deliver(
                        delivery,
                        &owner,
                        mob_id,
                        handle,
                        child,
                        job,
                        unreadable_reply(mob_id, child, &error),
                    )
                    .await,
                );
            }
        }
        tracing::warn!(
            mob_id = %mob_id,
            child = %child,
            evidence = ?evidence,
            detail = ?detail,
            "fork_off re-link: the child's last turn never confirmed its commit; \
             delivering restart_interrupted"
        );
        let mut completion = ForkOffCompletion::empty(
            child.to_string(),
            member_ref(mob_id, child),
            ForkOffCompletionStatus::RestartInterrupted,
        );
        completion.restart_reason = reason;
        return ForkRelinkOutcome::retiring_nothing(
            deliver(delivery, &owner, mob_id, handle, child, job, completion).await,
        );
    }
}

/// Machine evidence that a settled child's last boundary commit has not
/// landed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CommitEvidence {
    /// A run input is still `Staged`, `Applied` or
    /// `AppliedPendingConsumption`: the run's boundary has not consumed it.
    InputAwaitsBoundary,
    /// The child's runtime reports durability degraded: a durable write
    /// failed after the runtime changed its live state (a boundary commit
    /// that failed after the run consumed its inputs, or another operation's
    /// durable write), so the durable history may lag the live state. The
    /// turn's reply may still be durable, so the re-link checks for it.
    DurabilityDegraded,
}

/// The re-link's wait on a settled child whose commit is unconfirmed,
/// bounded by the commit ceiling.
struct CommitWatch {
    ceiling: Duration,
    since: Option<meerkat_core::time_compat::Instant>,
    /// Last receipt reads at the ceiling in a row that said nothing (see
    /// [`MAX_INCONCLUSIVE_CEILING_READS`]).
    inconclusive_ceiling_reads: u32,
}

/// What the commit wait decides after an unconfirmed reading.
#[derive(Debug, PartialEq, Eq)]
enum CommitWatchStep {
    KeepWatching,
    /// The ceiling passed. `reason` is `commit_never_landed` only when the
    /// reading at the ceiling was machine evidence.
    Ceiling {
        reason: Option<RestartInterruptedReason>,
    },
}

impl CommitWatch {
    fn new(ceiling: Duration) -> Self {
        Self {
            ceiling,
            since: None,
            inconclusive_ceiling_reads: 0,
        }
    }

    /// The child was read running again: the wait restarts, and so does the
    /// count of inconclusive reads at the ceiling.
    fn progressed(&mut self) {
        self.since = None;
        self.inconclusive_ceiling_reads = 0;
    }

    /// One more last receipt read at the ceiling said nothing. `true` once
    /// [`MAX_INCONCLUSIVE_CEILING_READS`] such reads in a row are spent: the
    /// watch stops waiting.
    fn inconclusive_ceiling_read(&mut self) -> bool {
        self.inconclusive_ceiling_reads = self.inconclusive_ceiling_reads.saturating_add(1);
        self.inconclusive_ceiling_reads >= MAX_INCONCLUSIVE_CEILING_READS
    }

    /// The child reads settled with its commit unconfirmed: by machine
    /// `evidence`, or inconclusively (`None`). The wait starts at the first
    /// such reading.
    fn unconfirmed(
        &mut self,
        now: meerkat_core::time_compat::Instant,
        evidence: Option<CommitEvidence>,
    ) -> CommitWatchStep {
        let since = *self.since.get_or_insert(now);
        if now.saturating_duration_since(since) < self.ceiling {
            return CommitWatchStep::KeepWatching;
        }
        CommitWatchStep::Ceiling {
            reason: evidence.map(|_| RestartInterruptedReason::CommitNeverLanded),
        }
    }
}

/// What reading a fork child's status says about it.
#[derive(Debug, PartialEq, Eq)]
enum ChildObservation {
    /// The child has a run open or work in flight.
    Running,
    /// The child's member status reads settled, but the runtime shows that
    /// its last turn's boundary commit (which makes its reply durable) has
    /// not landed. Its outcome is not readable yet.
    CommitPending(CommitEvidence),
    /// The child's member status reads settled, but the read of its run
    /// inputs was inconclusive: it timed out or failed. Not evidence either
    /// way.
    CommitUnconfirmed(String),
    /// The child is not running: idle with its commit landed, no longer
    /// seated, its runtime no longer holds it, or its mob's actor is gone
    /// (nothing runs it any more).
    Settled,
    /// The read did not observe the child, so it says nothing about the
    /// child's state: the mob's status observation capacity stayed full past
    /// its admission wait, the actor did not answer in time, or a read failed.
    Unobserved(String),
}

/// What a status read's run progress says, before any further read.
#[derive(Debug, PartialEq, Eq)]
enum ProgressVerdict {
    Running,
    Settled,
    /// The run state is unknown: the member was busy and the status
    /// projection's bounded runtime read did not answer. The runtime is
    /// asked directly.
    Undetermined,
}

impl ProgressVerdict {
    /// `progress` is the run state and in-flight work count of a status
    /// read, `None` when the read carries no run progress (a member placed
    /// on another host).
    fn of(progress: Option<(MemberRunState, u64)>) -> Self {
        match progress {
            Some((_, in_flight_work)) if in_flight_work > 0 => Self::Running,
            Some((MemberRunState::RunOpen, _)) => Self::Running,
            Some((MemberRunState::Unknown, _)) => Self::Undetermined,
            Some((MemberRunState::Idle, _)) | None => Self::Settled,
        }
    }
}

/// Read a fork child's status (see [`observe_child_run`]), where "settled"
/// also requires its last turn to be committed.
///
/// Member status reads the live agent, which is terminal before the turn's
/// boundary commit lands, while the outcome is read from the durable
/// transcript. The runtime owns the fact in between
/// ([`meerkat_runtime::MeerkatMachine::session_has_uncommitted_run_input`]):
/// a machine phase, not a comparison of transcripts, so a turn that compacted
/// inside the window reads the same. Its answer maps as follows:
/// - a run input awaiting its boundary, or degraded durability, is machine
///   evidence that the commit has not landed ([`ChildObservation::CommitPending`]);
/// - no such input, under healthy durability, settles the child;
/// - a runtime that no longer holds the child's session (not found,
///   destroyed, not ready) settles it too: for this workflow nothing is left
///   to wait for, and nothing more can be delivered from that runtime;
/// - a read that timed out or failed otherwise is inconclusive
///   ([`ChildObservation::CommitUnconfirmed`]).
async fn observe_child(
    runtime: Option<&meerkat_runtime::MeerkatMachine>,
    handle: &MobHandle,
    child: &AgentIdentity,
) -> ChildObservation {
    let observed = observe_child_run(runtime, handle, child).await;
    if observed != ChildObservation::Settled {
        return observed;
    }
    // Without a runtime nothing can be delivered on this host either.
    let Some(runtime) = runtime else {
        return ChildObservation::Settled;
    };
    let Some(session_id) = handle.resolve_bridge_session_id(child).await else {
        return ChildObservation::Settled;
    };
    commit_observation(
        tokio::time::timeout(
            RUN_INPUT_READ_TIMEOUT,
            runtime.session_has_uncommitted_run_input(&session_id),
        )
        .await
        .map_err(|_elapsed| ()),
    )
}

/// How the re-link reads the runtime's answer about a settled child's last
/// commit (see [`observe_child`]). `Err(())` is a read that timed out.
fn commit_observation(
    read: Result<Result<bool, meerkat_runtime::RuntimeDriverError>, ()>,
) -> ChildObservation {
    use meerkat_runtime::RuntimeDriverError;
    match read {
        Ok(Ok(true)) => ChildObservation::CommitPending(CommitEvidence::InputAwaitsBoundary),
        Ok(Ok(false)) => ChildObservation::Settled,
        Ok(Err(RuntimeDriverError::RecoveryRepairBlocked { .. })) => {
            ChildObservation::CommitPending(CommitEvidence::DurabilityDegraded)
        }
        Ok(Err(
            RuntimeDriverError::NotFound { .. }
            | RuntimeDriverError::Destroyed
            | RuntimeDriverError::NotReady { .. },
        )) => ChildObservation::Settled,
        Ok(Err(error)) => ChildObservation::CommitUnconfirmed(format!(
            "could not read the child's run inputs: {error}"
        )),
        Err(()) => ChildObservation::CommitUnconfirmed(format!(
            "the read of the child's run inputs did not answer within {RUN_INPUT_READ_TIMEOUT:?}"
        )),
    }
}

/// Read a fork child's run state: its member status, and when that leaves
/// the run state unknown, its runtime state.
async fn observe_child_run(
    runtime: Option<&meerkat_runtime::MeerkatMachine>,
    handle: &MobHandle,
    child: &AgentIdentity,
) -> ChildObservation {
    let snapshot = match handle.member_status(child).await {
        Ok(snapshot) => snapshot,
        Err(MobError::ActorCommandChannelClosed | MobError::ActorReplyChannelClosed) => {
            return ChildObservation::Settled;
        }
        Err(error) => return ChildObservation::Unobserved(error.to_string()),
    };
    let progress = snapshot
        .progress
        .as_ref()
        .map(|progress| (progress.run_state, progress.in_flight_work));
    match ProgressVerdict::of(progress) {
        ProgressVerdict::Running => ChildObservation::Running,
        ProgressVerdict::Settled => ChildObservation::Settled,
        ProgressVerdict::Undetermined => {
            let Some(runtime) = runtime else {
                // Nothing to ask; nothing can be delivered on this host
                // either.
                return ChildObservation::Settled;
            };
            let Some(session_id) = handle.resolve_bridge_session_id(child).await else {
                return ChildObservation::Settled;
            };
            use meerkat_runtime::SessionServiceRuntimeExt as _;
            let state = runtime.runtime_state(&session_id).await;
            let active_inputs = runtime
                .list_active_inputs(&session_id)
                .await
                .map(|inputs| inputs.len());
            from_runtime(state, active_inputs)
        }
    }
}

/// The child's runtime state, read directly: a run in progress, or a retired
/// runtime still draining admitted input, is running; a runtime that is idle,
/// attached with no run, stopped, destroyed or not held any more is settled;
/// a failed read or a state that says nothing yet is unobserved.
fn from_runtime(
    state: Result<meerkat_runtime::RuntimeState, meerkat_runtime::RuntimeDriverError>,
    active_inputs: Result<usize, meerkat_runtime::RuntimeDriverError>,
) -> ChildObservation {
    use meerkat_runtime::{RuntimeDriverError, RuntimeState};
    let gone = |error: &RuntimeDriverError| {
        matches!(
            error,
            RuntimeDriverError::NotFound { .. }
                | RuntimeDriverError::Destroyed
                | RuntimeDriverError::NotReady { .. }
        )
    };
    match state {
        Ok(RuntimeState::Running) => ChildObservation::Running,
        Ok(RuntimeState::Retired) => match active_inputs {
            Ok(0) => ChildObservation::Settled,
            Ok(_) => ChildObservation::Running,
            Err(error) if gone(&error) => ChildObservation::Settled,
            Err(error) => ChildObservation::Unobserved(error.to_string()),
        },
        Ok(
            RuntimeState::Idle
            | RuntimeState::Attached
            | RuntimeState::Stopped
            | RuntimeState::Destroyed,
        ) => ChildObservation::Settled,
        Ok(other) => ChildObservation::Unobserved(format!("the child's runtime is {other}")),
        Err(error) if gone(&error) => ChildObservation::Settled,
        Err(error) => ChildObservation::Unobserved(error.to_string()),
    }
}

/// The child's reply to the job, when its durable transcript already holds
/// it after the fork prefix, as a `completed` outcome. The child stays
/// seated.
///
/// This is the read for a record without a turn delivery identity (a host
/// without a runtime, or a record written before the field existed). A
/// record with one is settled from the runtime's receipt for the job turn
/// instead (see [`relink_by_receipt`]), which compacting the child's
/// transcript cannot move.
///
/// The child's committed snapshot is read through the tolerant read, so a
/// run's provisional tail standing ahead of it is no failure. A read that
/// still fails is an error, never "no reply": the caller does not settle the
/// job on an absence it did not observe.
async fn durable_reply(
    service: &Arc<dyn meerkat_mob::MobSessionService>,
    mob_id: &MobId,
    handle: &MobHandle,
    child: &AgentIdentity,
    job: &ForkJobRecord,
) -> Result<Option<ForkOffCompletion>, meerkat_core::service::SessionError> {
    let Some(session_id) = handle.resolve_bridge_session_id(child).await else {
        return Ok(None);
    };
    let Some(session) = service
        .load_persisted_session_tolerating_tail(&session_id)
        .await?
    else {
        return Ok(None);
    };
    let Some(result) = job.durable_terminal_result(&session).ok().flatten() else {
        return Ok(None);
    };
    let mut completion = ForkOffCompletion::empty(
        child.to_string(),
        member_ref(mob_id, child),
        ForkOffCompletionStatus::Completed,
    );
    completion.bounded_result = Some(result.to_wire());
    Ok(Some(completion))
}

/// The outcome the re-link delivers when it cannot read whether the
/// child's reply is durable at a point where it must decide: inconclusive,
/// so `restart_interrupted` with the read error and no reason, and the
/// child stays seated. Never a verdict built on an absence it did not
/// observe (`max_run_elapsed`, a commit that never landed).
fn unreadable_reply(
    mob_id: &MobId,
    child: &AgentIdentity,
    error: &meerkat_core::service::SessionError,
) -> ForkOffCompletion {
    let mut completion = ForkOffCompletion::empty(
        child.to_string(),
        member_ref(mob_id, child),
        ForkOffCompletionStatus::RestartInterrupted,
    );
    completion.error = Some(format!(
        "the child's durable reply could not be read: {error}"
    ));
    completion
}

/// Re-link a job whose turn was admitted under a stable delivery identity:
/// its outcome is the runtime's terminal receipt for that exact input
/// ([`MobHandle::wait_bounded_work_for_identity_with_delivery_identity`]),
/// whatever the child's member status says in between.
///
/// - A receipt with a result delivers `completed`.
/// - A receipt of the turn's own failure (see [`receipt_failure`]) delivers
///   `failed` with the typed error and retires the child, as the live
///   custodian does.
/// - A receipt of an end the restart caused, an input no run answered, or an
///   input never admitted delivers `restart_interrupted`; the child stays
///   seated.
/// - An input still owed a terminal is watched, not settled: after a restart
///   the runtime requeues it and member status can read idle before the
///   recovered run opens. The watch waits on the receipt in slices, and is
///   bounded by `commit_pending_ceiling` only while the child is not seen
///   running. At the ceiling the receipt is read once more, as a real wait
///   ([`RECEIPT_WAIT_SLICE`]): a receipt found then is delivered. Only a
///   read that is evidence (the input still owed a terminal, never
///   admitted, no session, the member retired) delivers
///   `restart_interrupted`, typed `commit_never_landed` when the input's last
///   phase was taken up by a run (`Staged`, `Applied` or
///   `AppliedPendingConsumption`). A read that says nothing (not observed
///   within its bound, or failed) is not evidence: the watch goes on, and
///   delivers `restart_interrupted` naming no cause only after
///   [`MAX_INCONCLUSIVE_CEILING_READS`] such reads in a row.
/// - The opt-in `max_run` limit is measured from the original start, as for
///   every job; no read or pause in the watch outlasts it.
#[allow(clippy::too_many_arguments)]
async fn relink_by_receipt(
    service: &Arc<dyn meerkat_mob::MobSessionService>,
    delivery: &RelinkDelivery,
    owner: &JobOwner,
    mob_id: &MobId,
    handle: &MobHandle,
    child: &AgentIdentity,
    job: &ForkJobRecord,
    turn_delivery: &meerkat_mob::store::MobDeliveryIdentity,
    commit_pending_ceiling: Duration,
) -> ForkRelinkOutcome {
    let spec =
        match meerkat_mob::BoundedResultSpec::new(job.result_label.clone(), job.max_text_bytes) {
            Ok(spec) => spec,
            Err(error) => {
                return ForkRelinkOutcome::retiring_nothing(ForkRelinkAction::Failed(
                    error.to_string(),
                ));
            }
        };
    let runtime = delivery.runtime.as_deref();
    let deadline_ms = job
        .max_run_ms
        .map(|limit| job.started_at_ms.saturating_add(limit));
    let mut stall_watch = CommitWatch::new(commit_pending_ceiling);
    let mut unreadable_backoff = UnobservedBackoff::default();
    loop {
        let remaining_ms = deadline_ms.map(|deadline| deadline.saturating_sub(now_ms()));
        let limit_passed = remaining_ms == Some(0);
        // With the limit passed, one read decides: a receipt that already
        // exists is the job's outcome, anything else loses to the limit.
        let slice = if limit_passed {
            Duration::ZERO
        } else {
            remaining_ms.map_or(RECEIPT_WAIT_SLICE, |remaining_ms| {
                RECEIPT_WAIT_SLICE.min(Duration::from_millis(remaining_ms))
            })
        };
        let read = box_in_own_frame(|| {
            handle.wait_bounded_work_for_identity_with_delivery_identity(
                child,
                turn_delivery,
                &spec,
                meerkat_core::time_compat::Instant::now() + slice,
            )
        })
        .await;
        // The input's last phase while it is still owed a terminal; `None`
        // when the read was inconclusive.
        if read.is_ok() {
            unreadable_backoff.reset();
        }
        let phase = match read {
            Ok(report) => match report.into_parts().1 {
                meerkat_mob::DeliveryTerminalWait::Terminal(record) => {
                    // Past the limit only a completed turn wins: any other
                    // end loses to the limit, as it does for every job.
                    if limit_passed && !completed_receipt(&record) {
                        return limit_elapsed(service, delivery, owner, mob_id, handle, child, job)
                            .await;
                    }
                    return deliver_receipt(
                        service, delivery, owner, mob_id, handle, child, job, *record, None,
                    )
                    .await;
                }
                // A reading from before a final read that ran out says
                // nothing about the input now, so its phase is not used.
                meerkat_mob::DeliveryTerminalWait::NotTerminal {
                    cause: meerkat_mob::DeliveryNotTerminalCause::EvidenceReadTimedOut,
                    ..
                } => None,
                meerkat_mob::DeliveryTerminalWait::NotTerminal { phase, .. } => Some(phase),
                meerkat_mob::DeliveryTerminalWait::Unknown {
                    cause: meerkat_mob::DeliveryUnknownCause::NotObservedByDeadline,
                } => None,
                // Never admitted (the host went down between seating the
                // child and admitting its turn), no session, or retired
                // without the input: the turn did not survive.
                _ => {
                    if limit_passed {
                        return limit_elapsed(service, delivery, owner, mob_id, handle, child, job)
                            .await;
                    }
                    return ForkRelinkOutcome::retiring_nothing(
                        deliver(
                            delivery,
                            owner,
                            mob_id,
                            handle,
                            child,
                            job,
                            restart_interrupted(mob_id, child),
                        )
                        .await,
                    );
                }
            },
            Err(error) => {
                tracing::debug!(
                    mob_id = %mob_id,
                    child = %child,
                    error = %error,
                    "fork_off re-link could not read the job turn's receipt"
                );
                if !limit_passed {
                    tokio::time::sleep(within_limit(unreadable_backoff.next_pause(), deadline_ms))
                        .await;
                }
                None
            }
        };
        if limit_passed {
            return limit_elapsed(service, delivery, owner, mob_id, handle, child, job).await;
        }
        // The status read is bounded, and never outlasts the limit: a read
        // that does not answer in time is inconclusive, and the deadline is
        // evaluated again before anything else.
        let status_bound = within_limit(STATUS_READ_TIMEOUT, deadline_ms);
        let status = match tokio::time::timeout(
            status_bound,
            box_in_own_frame(|| observe_child_run(runtime, handle, child)),
        )
        .await
        {
            Ok(status) => status,
            Err(_elapsed) => ChildObservation::Unobserved(format!(
                "the child's status read did not answer within {status_bound:?}"
            )),
        };
        if deadline_ms.is_some_and(|deadline| now_ms() >= deadline) {
            continue;
        }
        let CommitWatchStep::Ceiling { reason } = in_flight_step(
            phase,
            &status,
            &mut stall_watch,
            meerkat_core::time_compat::Instant::now(),
        ) else {
            continue;
        };
        // A receipt that landed while the status was read wins over the
        // bound, so the exact receipt is read once more. That read is a real
        // wait on the runtime, never outlasting the limit: a read given only
        // the waiter's evidence floor can end while the receipt's own commit
        // still holds the session driver, and then it says nothing.
        let last_read = box_in_own_frame(|| {
            handle.wait_bounded_work_for_identity_with_delivery_identity(
                child,
                turn_delivery,
                &spec,
                meerkat_core::time_compat::Instant::now()
                    + within_limit(RECEIPT_WAIT_SLICE, deadline_ms),
            )
        })
        .await
        .map(|report| report.into_parts().1);
        // The read can end past the limit (the waiter keeps a 100 ms evidence
        // floor); the limit then decides, where only a completed turn wins,
        // including the one this read found.
        let limit_passed = deadline_ms.is_some_and(|deadline| now_ms() >= deadline);
        let reason =
            match past_limit_ceiling_receipt(ceiling_receipt(last_read), limit_passed, |record| {
                completed_receipt(record)
            }) {
                CeilingReceipt::Terminal(record) => {
                    return deliver_receipt(
                        service, delivery, owner, mob_id, handle, child, job, *record, None,
                    )
                    .await;
                }
                CeilingReceipt::Absent {
                    pending_input: None,
                } => reason,
                CeilingReceipt::Absent {
                    pending_input: Some(input_id),
                } => {
                    // The input is still admitted in the child's runtime, so a
                    // run could still answer it after this read. Fence it first:
                    // settle that exact input, then the job's outcome is its
                    // terminal.
                    match box_in_own_frame(|| {
                        fence_job_input(handle, child, turn_delivery, &spec, &input_id)
                    })
                    .await
                    {
                        FencedJobInput::Terminal(record) => {
                            return deliver_receipt(
                                service, delivery, owner, mob_id, handle, child, job, *record,
                                reason,
                            )
                            .await;
                        }
                        FencedJobInput::Unsettled(detail) => {
                            // The exact input could not be settled (its run is not
                            // current, or the cancellation failed), so a run could
                            // still answer it later. Retiring the child is the
                            // definitive fence: its runtime is retired and no run
                            // of it can take the input up any more. The outcome is
                            // then the input's terminal if one landed first, and
                            // `restart_interrupted` otherwise.
                            tracing::warn!(
                                mob_id = %mob_id,
                                child = %child,
                                detail = %detail,
                                "fork_off re-link could not settle the job input at the ceiling; \
                                 retiring the child to fence it"
                            );
                            return box_in_own_frame(|| {
                                fence_by_retirement(
                                    service,
                                    delivery,
                                    owner,
                                    mob_id,
                                    handle,
                                    child,
                                    job,
                                    turn_delivery,
                                    &spec,
                                    reason,
                                )
                            })
                            .await;
                        }
                    }
                }
                CeilingReceipt::LimitDecides => continue,
                CeilingReceipt::Inconclusive(detail) => {
                    if !stall_watch.inconclusive_ceiling_read() {
                        tracing::debug!(
                            mob_id = %mob_id,
                            child = %child,
                            detail = %detail,
                            "fork_off re-link: the last receipt read at the ceiling said nothing; \
                             watching on"
                        );
                        tokio::time::sleep(within_limit(
                            unreadable_backoff.next_pause(),
                            deadline_ms,
                        ))
                        .await;
                        continue;
                    }
                    // No read at the ceiling was evidence, so the outcome names
                    // no cause.
                    None
                }
            };
        tracing::warn!(
            mob_id = %mob_id,
            child = %child,
            phase = ?phase,
            "fork_off re-link: the job turn's input never reached a terminal \
             while the child sat idle; delivering restart_interrupted"
        );
        let mut completion = restart_interrupted(mob_id, child);
        completion.restart_reason = reason;
        return ForkRelinkOutcome::retiring_nothing(
            deliver(delivery, owner, mob_id, handle, child, job, completion).await,
        );
    }
}

/// What the last read of a job turn's receipt at the commit ceiling says.
/// `Record` is the receipt (generic only so the limit's rule can be tested
/// without a runtime).
#[derive(Debug)]
enum CeilingReceipt<Record = Box<meerkat_mob::DeliveryTerminalRecord>> {
    /// The receipt exists: it is the job's outcome.
    Terminal(Record),
    /// Evidence that no receipt exists: the waiter's final read found the
    /// input still owed a terminal when the read ended (a reading it takes
    /// armed on the runtime's own terminal signal), or the runtime holds no
    /// input for it that can arrive (never admitted, the member has no
    /// session, or it is retired). `pending_input` is the exact input in the
    /// first case: it stays admitted, so the watch fences it before an
    /// outcome is committed.
    Absent {
        pending_input: Option<meerkat_core::lifecycle::InputId>,
    },
    /// The job's `max_run` limit passed during the read and the read found no
    /// completed turn: the limit decides.
    LimitDecides,
    /// The read says nothing: its final evidence read ran out (for example
    /// while the receipt's own commit held the session driver) and only an
    /// earlier pending reading remains, it observed neither the member nor
    /// its runtime within its bound, it answered in a way this build does
    /// not know, or it failed.
    Inconclusive(String),
}

/// Classify the last receipt read at the ceiling (see [`CeilingReceipt`]).
fn ceiling_receipt(
    read: Result<meerkat_mob::DeliveryTerminalWait, meerkat_mob::DeliveryTerminalWaitError>,
) -> CeilingReceipt {
    use meerkat_mob::{DeliveryNotTerminalCause, DeliveryTerminalWait, DeliveryUnknownCause};
    match read {
        Ok(DeliveryTerminalWait::Terminal(record)) => CeilingReceipt::Terminal(record),
        Ok(DeliveryTerminalWait::NotTerminal {
            cause: DeliveryNotTerminalCause::EvidenceReadTimedOut,
            ..
        }) => CeilingReceipt::Inconclusive(
            "the final evidence read ran out; the pending reading is from before it".to_string(),
        ),
        Ok(DeliveryTerminalWait::NotTerminal { input_id, .. }) => CeilingReceipt::Absent {
            pending_input: Some(input_id),
        },
        Ok(DeliveryTerminalWait::Unknown {
            cause:
                DeliveryUnknownCause::NotAdmittedByDeadline
                | DeliveryUnknownCause::MemberHasNoSession
                | DeliveryUnknownCause::MemberRetired,
        }) => CeilingReceipt::Absent {
            pending_input: None,
        },
        Ok(other) => CeilingReceipt::Inconclusive(format!("{other:?}")),
        Err(error) => CeilingReceipt::Inconclusive(error.to_string()),
    }
}

/// The last ceiling read, given whether the job's `max_run` limit passed
/// while it ran. Past the limit only a completed turn wins, as it does for
/// every job, so a completed receipt this read found is kept and delivered;
/// any other reading yields to the limit ([`CeilingReceipt::LimitDecides`]).
/// Discarding that receipt would leave the job to a second read, which past
/// the limit gets only the waiter's evidence floor and may say nothing.
/// `completed` says whether a receipt records a completed turn.
fn past_limit_ceiling_receipt<Record>(
    receipt: CeilingReceipt<Record>,
    limit_passed: bool,
    completed: impl FnOnce(&Record) -> bool,
) -> CeilingReceipt<Record> {
    if !limit_passed {
        return receipt;
    }
    match receipt {
        CeilingReceipt::Terminal(record) if completed(&record) => CeilingReceipt::Terminal(record),
        _ => CeilingReceipt::LimitDecides,
    }
}

/// Whether a job turn's receipt records a completed turn.
fn completed_receipt(record: &meerkat_mob::DeliveryTerminalRecord) -> bool {
    matches!(
        record.resolution(),
        meerkat_mob::DeliveryTerminalResolution::Receipt { result: Ok(_), .. }
    )
}

/// What fencing a job input still owed a terminal settled.
#[derive(Debug)]
enum FencedJobInput {
    /// The exact input is terminal: by the fence's cancellation, or by a run
    /// that answered it first. Its receipt is the job's outcome.
    Terminal(Box<meerkat_mob::DeliveryTerminalRecord>),
    /// The input was not settled (the child has no session, its runtime no
    /// longer holds the input live, the cancellation failed, or the terminal
    /// was not read), so a run may still answer it.
    Unsettled(String),
}

/// Fence the job turn's input `input_id` before its outcome is committed:
/// settle that exact input in the child's runtime and read its terminal
/// ([`MobHandle::settle_delivery_input_for_identity`]). A run that answered
/// it first wins; otherwise the cancellation's terminal is the job's.
async fn fence_job_input(
    handle: &MobHandle,
    child: &AgentIdentity,
    turn_delivery: &meerkat_mob::store::MobDeliveryIdentity,
    spec: &meerkat_mob::BoundedResultSpec,
    input_id: &meerkat_core::lifecycle::InputId,
) -> FencedJobInput {
    match handle
        .settle_delivery_input_for_identity(
            child,
            turn_delivery,
            input_id,
            spec,
            meerkat_core::time_compat::Instant::now() + RECEIPT_WAIT_SLICE,
        )
        .await
        .map(|report| report.into_parts().1)
    {
        Ok(meerkat_mob::DeliveryTerminalWait::Terminal(record)) => FencedJobInput::Terminal(record),
        Ok(other) => FencedJobInput::Unsettled(format!("the job input was not settled: {other:?}")),
        Err(error) => FencedJobInput::Unsettled(format!("settling the job input failed: {error}")),
    }
}

/// Fence a job input that could not be settled by retiring its child with
/// its descendants, then deliver the input's terminal if one landed before
/// the retirement took hold, and `restart_interrupted` (with the ceiling's
/// `reason`) otherwise. A retirement that fails fences nothing, so the job
/// and its child stay on record ([`ForkRelinkAction::Failed`]).
#[allow(clippy::too_many_arguments)]
async fn fence_by_retirement(
    service: &Arc<dyn meerkat_mob::MobSessionService>,
    delivery: &RelinkDelivery,
    owner: &JobOwner,
    mob_id: &MobId,
    handle: &MobHandle,
    child: &AgentIdentity,
    job: &ForkJobRecord,
    turn_delivery: &meerkat_mob::store::MobDeliveryIdentity,
    spec: &meerkat_mob::BoundedResultSpec,
    reason: Option<RestartInterruptedReason>,
) -> ForkRelinkOutcome {
    let fence = retire_owed_child(
        delivery,
        mob_id,
        handle,
        child,
        "fork_off re-link: the child whose job input it could not settle (the job stays owed)",
    )
    .await;
    let detail = match &fence {
        ChildRetirement::Retired => None,
        ChildRetirement::InProgress => Some("is already being retired".to_string()),
        ChildRetirement::Failed { error } => Some(format!("could not be retired: {error}")),
        ChildRetirement::NotRequired => Some("could not be retired".to_string()),
    };
    if let Some(detail) = detail {
        return ForkRelinkOutcome::new(
            ForkRelinkAction::Failed(format!(
                "the job turn's input could not be settled, and its child {detail}"
            )),
            fence,
        );
    }
    // The retired member's runtime no longer runs anything; a terminal it
    // finalized before retiring is durable and read from the store.
    let settled = box_in_own_frame(|| {
        handle.wait_bounded_work_for_identity_with_delivery_identity(
            child,
            turn_delivery,
            spec,
            meerkat_core::time_compat::Instant::now() + RECEIPT_WAIT_SLICE,
        )
    })
    .await
    .map(|report| report.into_parts().1);
    // The fence retired the child, whatever the delivered outcome requires.
    let action = if let Ok(meerkat_mob::DeliveryTerminalWait::Terminal(record)) = settled {
        deliver_receipt(
            service, delivery, owner, mob_id, handle, child, job, *record, reason,
        )
        .await
        .action
    } else {
        let mut completion = restart_interrupted(mob_id, child);
        completion.restart_reason = reason;
        deliver(delivery, owner, mob_id, handle, child, job, completion).await
    };
    ForkRelinkOutcome::new(action, ChildRetirement::Retired)
}

/// What the receipt watch does with a job input still owed a terminal
/// (`phase` is its last phase, `None` when the receipt read was
/// inconclusive), given the child's status: a running child is making
/// progress and restarts the wait; a status read that did not observe the
/// child changes nothing; a child that is not running counts toward the
/// ceiling. It never settles the job before the ceiling, whatever the
/// input's phase: a requeued input (`Queued`) behind an idle child is the
/// normal state between a restart and the recovered run opening. At the
/// ceiling the reason is `commit_never_landed` only when a run had taken the
/// input up (`Staged`, `Applied` or `AppliedPendingConsumption`).
fn in_flight_step(
    phase: Option<meerkat_runtime::InputLifecycleState>,
    status: &ChildObservation,
    watch: &mut CommitWatch,
    now: meerkat_core::time_compat::Instant,
) -> CommitWatchStep {
    match status {
        ChildObservation::Running => {
            watch.progressed();
            CommitWatchStep::KeepWatching
        }
        ChildObservation::Unobserved(_) => CommitWatchStep::KeepWatching,
        _ => {
            let evidence = matches!(
                phase,
                Some(
                    meerkat_runtime::InputLifecycleState::Staged
                        | meerkat_runtime::InputLifecycleState::Applied
                        | meerkat_runtime::InputLifecycleState::AppliedPendingConsumption
                )
            )
            .then_some(CommitEvidence::InputAwaitsBoundary);
            watch.unconfirmed(now, evidence)
        }
    }
}

/// Deliver the outcome a job turn's terminal receipt records. A receipt of
/// an end the restart caused delivers `restart_interrupted` with
/// `restart_reason`.
///
/// The future is built in its own frame and boxed, as [`deliver`]'s is.
#[allow(clippy::too_many_arguments)]
fn deliver_receipt<'a>(
    service: &'a Arc<dyn meerkat_mob::MobSessionService>,
    delivery: &'a RelinkDelivery,
    owner: &'a JobOwner,
    mob_id: &'a MobId,
    handle: &'a MobHandle,
    child: &'a AgentIdentity,
    job: &'a ForkJobRecord,
    record: meerkat_mob::DeliveryTerminalRecord,
    restart_reason: Option<RestartInterruptedReason>,
) -> OwnFrameFuture<'a, ForkRelinkOutcome> {
    box_in_own_frame(move || async move {
        let interrupted = || {
            let mut completion = restart_interrupted(mob_id, child);
            completion.restart_reason = restart_reason;
            completion
        };
        let terminal = record.terminal().clone();
        let failure = match record.into_resolution() {
            meerkat_mob::DeliveryTerminalResolution::Receipt {
                result: Ok(turn), ..
            } => {
                let mut completion = ForkOffCompletion::empty(
                    child.to_string(),
                    member_ref(mob_id, child),
                    ForkOffCompletionStatus::Completed,
                );
                completion.record_completed_turn(&turn);
                return ForkRelinkOutcome::retiring_nothing(
                    deliver(delivery, owner, mob_id, handle, child, job, completion).await,
                );
            }
            meerkat_mob::DeliveryTerminalResolution::Receipt {
                result: Err(failure),
                ..
            } => failure,
            // No run answered the input (superseded, coalesced, consumed on
            // accept, cancelled when the restarted host revived the child, or
            // abandoned before a run began), or a resolution this build does not
            // know: the turn did not survive.
            _ => {
                return ForkRelinkOutcome::retiring_nothing(
                    deliver(delivery, owner, mob_id, handle, child, job, interrupted()).await,
                );
            }
        };
        if receipt_failure(&failure, &terminal) == ReceiptFailure::RestartCaused {
            return ForkRelinkOutcome::retiring_nothing(
                deliver(delivery, owner, mob_id, handle, child, job, interrupted()).await,
            );
        }
        let mut completion = ForkOffCompletion::empty(
            child.to_string(),
            member_ref(mob_id, child),
            ForkOffCompletionStatus::Failed,
        );
        completion.error = Some(failure.to_string());
        let action = deliver(delivery, owner, mob_id, handle, child, job, completion).await;
        // The live custodian retires a child whose own turn failed; so does the
        // re-link, once that outcome is settled.
        let child_retirement = if retires_after_delivery(&action, service, mob_id, child, job).await
        {
            retire_owed_child(
                delivery,
                mob_id,
                handle,
                child,
                "fork_off re-link delivered a failed job; its child",
            )
            .await
        } else {
            ChildRetirement::NotRequired
        };
        ForkRelinkOutcome::new(action, child_retirement)
    })
}

/// Whose end a job turn's failed receipt records.
#[derive(Debug, PartialEq, Eq)]
enum ReceiptFailure {
    /// The turn itself failed: the live custodian reports it `failed` and
    /// retires the child.
    TurnFailed,
    /// The turn was ended from outside (the runtime stopped, destroyed,
    /// retired or reset it, or cancelled it), which is what a restart does:
    /// it stays `restart_interrupted`, and the child stays seated.
    RestartCaused,
}

/// Classify a failed receipt by its typed variant and the input's typed
/// terminal. An integrity failure of the receipt itself (a missing or
/// mismatched attribution, closed or broken completion plumbing) says
/// nothing about how the turn ended and is treated as restart-caused, which
/// keeps the child seated.
fn receipt_failure(
    failure: &meerkat_mob::BoundedTurnFailure,
    terminal: &meerkat_runtime::InputTerminalOutcome,
) -> ReceiptFailure {
    use meerkat_mob::BoundedTurnFailure;
    use meerkat_runtime::{InputAbandonReason, InputTerminalOutcome};
    match failure {
        BoundedTurnFailure::AbandonedWithError { .. }
        | BoundedTurnFailure::ExtractionFailed { .. }
        | BoundedTurnFailure::CompletedWithFinalizationFailure { .. }
        | BoundedTurnFailure::CompletedWithoutResult { .. }
        | BoundedTurnFailure::CallbackPending { .. }
        | BoundedTurnFailure::CallbackBatchPending { .. }
        | BoundedTurnFailure::DirectSessionFailure { .. } => ReceiptFailure::TurnFailed,
        // Abandoned without an error of its own: its typed reason says who
        // ended it. Running out of stage attempts is the turn's own failure;
        // every other reason is an end imposed from outside.
        BoundedTurnFailure::Abandoned { .. } => match terminal {
            InputTerminalOutcome::Abandoned {
                reason: InputAbandonReason::MaxAttemptsExhausted { .. },
            } => ReceiptFailure::TurnFailed,
            _ => ReceiptFailure::RestartCaused,
        },
        // A graceful stop (or a store fence gap) kept the turn's input queued
        // for the next start (or the fence's re-acquire), or that input aged
        // out before it ran: the stop ended it, never the turn itself.
        BoundedTurnFailure::RequeuedAcrossStop { .. }
        | BoundedTurnFailure::RequeueExpired { .. } => ReceiptFailure::RestartCaused,
        _ => ReceiptFailure::RestartCaused,
    }
}

fn restart_interrupted(mob_id: &MobId, child: &AgentIdentity) -> ForkOffCompletion {
    ForkOffCompletion::empty(
        child.to_string(),
        member_ref(mob_id, child),
        ForkOffCompletionStatus::RestartInterrupted,
    )
}

/// The opt-in limit won: cancel the child's run and deliver
/// `max_run_elapsed`, then retire the child with its descendants once that
/// outcome is settled. A delivery that must wait (or failed) keeps the child,
/// cancelled, and its job record, so the next pass delivers it. A delivery
/// deduplicated against a record admitted earlier retires the child only when
/// that record's outcome retires it (see [`retires_after_delivery`]).
///
/// The future is built in its own frame and boxed, as [`deliver`]'s is.
fn limit_elapsed<'a>(
    service: &'a Arc<dyn meerkat_mob::MobSessionService>,
    delivery: &'a RelinkDelivery,
    owner: &'a JobOwner,
    mob_id: &'a MobId,
    handle: &'a MobHandle,
    child: &'a AgentIdentity,
    job: &'a ForkJobRecord,
) -> OwnFrameFuture<'a, ForkRelinkOutcome> {
    box_in_own_frame(move || async move {
        let _ = handle.force_cancel_member(child.clone()).await;
        let mut completion = ForkOffCompletion::empty(
            child.to_string(),
            member_ref(mob_id, child),
            ForkOffCompletionStatus::MaxRunElapsed,
        );
        completion.max_run_secs = job.max_run_ms.map(|limit| limit / 1000);
        let action = deliver(delivery, owner, mob_id, handle, child, job, completion).await;
        let child_retirement = if retires_after_delivery(&action, service, mob_id, child, job).await
        {
            retire_owed_child(
                delivery,
                mob_id,
                handle,
                child,
                "fork_off re-link delivered max_run_elapsed; its child (seated, cancelled, for its forker)",
            )
            .await
        } else {
            ChildRetirement::NotRequired
        };
        ForkRelinkOutcome::new(action, child_retirement)
    })
}

/// How long the re-link keeps retrying a required child retirement that
/// failed, retries and the pauses before them in all. The retries run in the
/// child's own settlement, and the pass settles its children concurrently,
/// so they never hold up another child's re-link.
const CHILD_RETIREMENT_RETRY_BUDGET: Duration = Duration::from_secs(10);

/// The pauses before the retries of a failed required child retirement.
const CHILD_RETIREMENT_RETRY_PAUSES: [Duration; 2] =
    [Duration::from_secs(1), Duration::from_secs(3)];

/// Retire `child`, whose settled outcome requires it, and say how that
/// ended. A failure, or an answer that the retirement is still in progress,
/// is retried within [`CHILD_RETIREMENT_RETRY_BUDGET`]: retiring is
/// idempotent, re-drives a stuck retirement, and joins or resumes a saga
/// still in progress (one whose runtime teardown did not converge keeps its
/// teardown authority until something drives it again). A child no longer
/// seated after a failed attempt is retired. A retry is only made when the
/// budget leaves time after its pause; one still running when the budget
/// runs out is dropped (its saga keeps going) and reported failed: the
/// re-link did not see it complete, and the next pass retires the child if
/// it is still seated.
async fn retire_owed_child(
    delivery: &RelinkDelivery,
    mob_id: &MobId,
    handle: &MobHandle,
    child: &AgentIdentity,
    subject: &'static str,
) -> ChildRetirement {
    let mut error = match delivery.retire_child(handle, child).await {
        Ok(()) => return ChildRetirement::Retired,
        Err(error) => error,
    };
    let deadline = meerkat_core::time_compat::Instant::now() + CHILD_RETIREMENT_RETRY_BUDGET;
    let remaining =
        || deadline.saturating_duration_since(meerkat_core::time_compat::Instant::now());
    for pause in CHILD_RETIREMENT_RETRY_PAUSES {
        if child_gone(handle, child).await || remaining() <= pause {
            break;
        }
        tokio::time::sleep(pause).await;
        match tokio::time::timeout(remaining(), delivery.retire_child(handle, child)).await {
            Ok(Ok(())) => return ChildRetirement::Retired,
            Ok(Err(retry_error)) => error = retry_error,
            Err(_) => {
                error = MobError::Internal(format!(
                    "the retirement did not finish within the re-link's {}s retry budget",
                    CHILD_RETIREMENT_RETRY_BUDGET.as_secs()
                ));
                break;
            }
        }
    }
    if child_gone(handle, child).await {
        return ChildRetirement::Retired;
    }
    report_child_retirement_incomplete(mob_id, child, &error, subject);
    if error.is_retirement_in_progress() {
        ChildRetirement::InProgress
    } else {
        ChildRetirement::Failed {
            error: error.to_string(),
        }
    }
}

/// Log each child of a pass whose required retirement still failed: the
/// automatic passes' reports have no caller to read them.
pub(crate) fn log_failed_child_retirements(reports: &[ForkRelinkReport]) {
    for report in reports {
        if let ChildRetirement::Failed { error } = &report.child_retirement {
            tracing::warn!(
                mob_id = %report.mob_id,
                child = %report.child,
                job_id = %report.job_id,
                error = %error,
                "fork_off re-link: a child whose outcome retires it stays seated; the next pass retires it"
            );
        }
    }
}

/// Whether `child` is no longer seated in its mob (an unreadable roster
/// entry counts as still seated).
async fn child_gone(handle: &MobHandle, child: &AgentIdentity) -> bool {
    matches!(handle.get_member(child).await, Ok(None))
}

/// How a re-link describes a child retirement that did not complete. A typed
/// retirement-in-progress answer ([`MobError::is_retirement_in_progress`]) is
/// not a failure: a retirement saga still owns the child's teardown, and
/// retrying the retirement joins or resumes it.
fn child_retirement_incomplete(error: &MobError) -> &'static str {
    if error.is_retirement_in_progress() {
        "is already being retired"
    } else {
        "could not be retired"
    }
}

/// Log a child retirement that did not complete, at the level its cause
/// warrants: a retirement already in progress is expected, anything else is
/// a failure.
fn report_child_retirement_incomplete(
    mob_id: &MobId,
    child: &AgentIdentity,
    error: &MobError,
    subject: &'static str,
) {
    let outcome = child_retirement_incomplete(error);
    if error.is_retirement_in_progress() {
        tracing::info!(mob_id = %mob_id, child = %child, error = %error, "{subject} {outcome}");
    } else {
        tracing::warn!(mob_id = %mob_id, child = %child, error = %error, "{subject} {outcome}");
    }
}

/// Whether the child is retired after delivering it an outcome that retires
/// it (a failed turn, or `max_run_elapsed`), given what the delivery did
/// (`action`). An outcome delivered now, or one whose owner is gone, is
/// settled and retires the child. A delivery deduplicated against a record
/// admitted earlier delivered nothing now: that record may carry another
/// outcome (`restart_interrupted` or `completed`), so the child is retired
/// only when the record's committed outcome retires it, read typed as the
/// re-link's entry reads it ([`committed_completion`]). Nothing else is
/// settled.
async fn retires_after_delivery(
    action: &ForkRelinkAction,
    service: &Arc<dyn meerkat_mob::MobSessionService>,
    mob_id: &MobId,
    child: &AgentIdentity,
    job: &ForkJobRecord,
) -> bool {
    match action {
        ForkRelinkAction::Delivered | ForkRelinkAction::OwnerGone => true,
        ForkRelinkAction::AlreadyDelivered => {
            match committed_completion(service, mob_id, child, job).await {
                Ok(committed) => committed.is_some_and(|committed| committed.retires_child()),
                // An outcome that cannot be read retires no child.
                Err(error) => {
                    tracing::warn!(
                        mob_id = %mob_id,
                        child = %child,
                        %error,
                        "fork_off re-link could not read the owner's committed completion; the child is not retired"
                    );
                    false
                }
            }
        }
        ForkRelinkAction::Failed(_) => false,
    }
}

/// The outcome of an idle child: its durable reply, or
/// `restart_interrupted` when the turn left none.
async fn settled_outcome(
    service: &Arc<dyn meerkat_mob::MobSessionService>,
    mob_id: &MobId,
    handle: &MobHandle,
    child: &AgentIdentity,
    job: &ForkJobRecord,
) -> ForkOffCompletion {
    match durable_reply(service, mob_id, handle, child, job).await {
        Ok(Some(completion)) => completion,
        Ok(None) => ForkOffCompletion::empty(
            child.to_string(),
            member_ref(mob_id, child),
            ForkOffCompletionStatus::RestartInterrupted,
        ),
        Err(error) => unreadable_reply(mob_id, child, &error),
    }
}

fn member_ref(mob_id: &MobId, child: &AgentIdentity) -> meerkat_contracts::WireMemberRef {
    meerkat_contracts::WireMemberRef::encode(mob_id.as_str(), child.as_str())
}

/// Job `job_id`'s completion record, once committed in the owner's durable
/// transcript: its typed notice status and the outcome it delivered.
struct CommittedCompletion {
    status: meerkat_core::event::BackgroundJobTerminalStatus,
    /// The delivered outcome's typed `status`, read from the record's detail
    /// (the completion's own serialization). `None` when the detail does not
    /// carry one.
    outcome: Option<ForkOffCompletionStatus>,
}

impl CommittedCompletion {
    /// Whether the delivered outcome retires the child. A record whose detail
    /// carries no typed outcome falls back to its notice status, where only
    /// `terminated` (a limit autokill) is unambiguous.
    fn retires_child(&self) -> bool {
        match &self.outcome {
            Some(outcome) => outcome.retires_child(),
            None => self.status == meerkat_core::event::BackgroundJobTerminalStatus::Terminated,
        }
    }
}

/// The delivered outcome carried in a completion record's detail.
#[derive(serde::Deserialize)]
struct CommittedOutcome {
    status: ForkOffCompletionStatus,
}

/// Whose outcome a completion record's detail carries: the child fields of
/// the completion's own serialization ([`ForkOffCompletion`]), decoded apart
/// from its outcome so that an outcome this build cannot read does not hide
/// whose it is.
#[derive(serde::Deserialize)]
struct CommittedChild {
    agent_identity: Option<AgentIdentity>,
    member_ref: Option<meerkat_contracts::WireMemberRef>,
}

impl CommittedChild {
    /// Whether the record names a child other than `child` of mob `mob_id`:
    /// by its identity, or by its member ref (mob and identity). A field the
    /// record lacks, or a member ref that does not decode, names no one.
    fn names_another_child(&self, mob_id: &MobId, child: &AgentIdentity) -> bool {
        let other_identity = self
            .agent_identity
            .as_ref()
            .is_some_and(|recorded| recorded != child);
        let other_member = self
            .member_ref
            .as_ref()
            .and_then(|member_ref| member_ref.decode().ok())
            .is_some_and(|(recorded_mob, recorded_identity)| {
                recorded_mob != mob_id.as_str() || recorded_identity != child.as_str()
            });
        other_identity || other_member
    }
}

/// `child`'s completion record for its job in the owner's durable
/// transcript, once the record is committed there.
///
/// A job id is not unique across children (a host binds it), and records are
/// keyed by owner session and job id, so a record whose detail names another
/// child (see [`CommittedChild`]) is not this child's. A record whose detail
/// names no child (it does not decode) is matched by its job id alone.
///
/// The owner's committed snapshot is read through the tolerant read, so the
/// owner's own run holding a provisional tail is no failure. A read that
/// still fails is an error, never "no record".
async fn committed_completion(
    service: &Arc<dyn meerkat_mob::MobSessionService>,
    mob_id: &MobId,
    child: &AgentIdentity,
    job: &ForkJobRecord,
) -> Result<Option<CommittedCompletion>, meerkat_core::service::SessionError> {
    let Some(session) = service
        .load_persisted_session_tolerating_tail(&job.owner_session_id)
        .await?
    else {
        return Ok(None);
    };
    Ok(session.messages().iter().find_map(|message| {
        let meerkat_core::Message::SystemNotice(notice) = message else {
            return None;
        };
        notice
            .blocks
            .iter()
            .find_map(|block| completion_in_block(block, mob_id, child, job))
    }))
}

/// `child`'s completion record for its job carried by an admitted completion
/// input that is still pending (see
/// [`crate::detached_delivery::admitted_completion_notice_blocks`]), read as
/// [`committed_completion`] reads the committed one. `None` once the input's
/// payload is retired.
fn pending_completion(
    admitted: &meerkat_runtime::input_state::StoredInputState,
    mob_id: &MobId,
    child: &AgentIdentity,
    job: &ForkJobRecord,
) -> Option<CommittedCompletion> {
    crate::detached_delivery::admitted_completion_notice_blocks(admitted)
        .find_map(|block| completion_in_block(block, mob_id, child, job))
}

/// The completion record `block` carries for `child`'s job, when it is one.
fn completion_in_block(
    block: &meerkat_core::types::SystemNoticeBlock,
    mob_id: &MobId,
    child: &AgentIdentity,
    job: &ForkJobRecord,
) -> Option<CommittedCompletion> {
    match block {
        meerkat_core::types::SystemNoticeBlock::BackgroundJob {
            job_id: recorded,
            display_name: Some(tool),
            status,
            detail,
            persisted: true,
            ..
        } if recorded == &job.job_id && tool == TOOL_FORK_OFF => {
            let detail = detail.as_deref();
            let names_another_child = detail
                .and_then(|detail| serde_json::from_str::<CommittedChild>(detail).ok())
                .is_some_and(|recorded| recorded.names_another_child(mob_id, child));
            if names_another_child {
                return None;
            }
            Some(CommittedCompletion {
                status: *status,
                outcome: detail
                    .and_then(|detail| serde_json::from_str::<CommittedOutcome>(detail).ok())
                    .map(|committed| committed.status),
            })
        }
        _ => None,
    }
}

/// Commit the job's outcome once, as the child mob's `ForkJobTerminal`, and
/// submit it to the job's owner as a continuation. A job whose terminal is
/// already recorded keeps that outcome: the recorded one is submitted.
///
/// The future is built in its own frame and boxed: the settlement awaits a
/// delivery from many branches, and at opt-level 0 each inline await site
/// reserved the whole future in the awaiting poll frame.
#[allow(clippy::too_many_arguments)]
fn deliver<'a>(
    delivery: &'a RelinkDelivery,
    owner: &'a JobOwner,
    child_mob: &'a MobId,
    handle: &'a MobHandle,
    child: &'a AgentIdentity,
    job: &'a ForkJobRecord,
    completion: ForkOffCompletion,
) -> OwnFrameFuture<'a, ForkRelinkAction> {
    box_in_own_frame(move || async move {
        if let JobOwner::Gone = owner {
            return ForkRelinkAction::OwnerGone;
        }
        // The forker's agent reads this outcome: a mob with a member tool
        // audience answers it no free text of a failed run.
        let completion = completion.for_agent(child_mob, handle.has_member_tool_audience());
        let outcome = match serde_json::to_value(&completion) {
            Ok(outcome) => outcome,
            Err(error) => return ForkRelinkAction::Failed(error.to_string()),
        };
        let terminal = match committed_terminal(
            handle,
            child,
            job,
            completion.status.terminal_status(),
            outcome,
        )
        .await
        {
            Ok(terminal) => terminal,
            Err(error) => return ForkRelinkAction::Failed(error),
        };
        box_in_own_frame(|| submit_terminal(delivery, owner, child_mob, job, &terminal)).await
    })
}

/// `child`'s committed terminal for `job`, recording one from `status` and
/// `outcome` when none is. The outcome's digest is computed here, once.
async fn committed_terminal(
    handle: &MobHandle,
    child: &AgentIdentity,
    job: &ForkJobRecord,
    status: meerkat_core::event::BackgroundJobTerminalStatus,
    outcome: serde_json::Value,
) -> Result<meerkat_mob::ForkJobTerminalEvent, String> {
    if let Some(recorded) = recorded_terminal(handle, child, job).await? {
        return Ok(recorded);
    }
    let terminal = meerkat_mob::ForkJobTerminalEvent {
        job_id: job.job_id.clone(),
        child: child.clone(),
        owner_session_id: job.owner_session_id.clone(),
        retained_work: job.retained_work.clone(),
        status,
        result_digest: meerkat_mob::detached_outcome_digest(&outcome),
        outcome,
    };
    match handle.record_fork_job_terminal(terminal.clone()).await {
        Ok(()) => Ok(terminal),
        // Another owner recorded it first: its outcome stands.
        Err(error) => recorded_terminal(handle, child, job)
            .await?
            .ok_or_else(|| error.to_string()),
    }
}

/// The terminal recorded for `child`'s `job`, if any.
async fn recorded_terminal(
    handle: &MobHandle,
    child: &AgentIdentity,
    job: &ForkJobRecord,
) -> Result<Option<meerkat_mob::ForkJobTerminalEvent>, String> {
    handle
        .fork_job_terminal(&job.job_id, child)
        .await
        .map_err(|error| error.to_string())
}

/// Submit a recorded terminal to the job's owner: a member through its mob
/// (the child's, or another mob of this host's), anything else as a plain
/// session. Durable from submission; the host's delivery owner applies it
/// once the owner is served.
async fn submit_terminal(
    delivery: &RelinkDelivery,
    owner: &JobOwner,
    child_mob: &MobId,
    job: &ForkJobRecord,
    terminal: &meerkat_mob::ForkJobTerminalEvent,
) -> ForkRelinkAction {
    let Some(sink) = delivery.completions.as_ref() else {
        return ForkRelinkAction::Failed(
            "this host has no continuation owner to submit the completion to".to_string(),
        );
    };
    let member = match owner {
        JobOwner::Member(owner_mob, owner_identity) => {
            Some((owner_mob.clone(), owner_identity.clone()))
        }
        JobOwner::Elsewhere => {
            delivery
                .member_elsewhere(child_mob, &job.owner_session_id)
                .await
        }
        JobOwner::Gone => return ForkRelinkAction::OwnerGone,
    };
    let target = match member {
        Some((owner_mob, owner_identity)) => {
            crate::detached_delivery::DetachedCompletionOwner::Member(owner_mob, owner_identity)
        }
        None => crate::detached_delivery::DetachedCompletionOwner::Session,
    };
    match sink
        .submit(
            &target,
            &job.owner_session_id,
            TOOL_FORK_OFF,
            &job.job_id,
            terminal.status,
            &terminal.outcome,
            &terminal.result_digest,
        )
        .await
    {
        Ok(crate::detached_delivery::DetachedCompletionDelivered::Delivered) => {
            ForkRelinkAction::Delivered
        }
        Ok(_) => ForkRelinkAction::AlreadyDelivered,
        Err(crate::detached_delivery::DetachedCompletionError::OwnerGone { .. }) => {
            ForkRelinkAction::OwnerGone
        }
        Err(error) => ForkRelinkAction::Failed(error.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::{
        CeilingReceipt, ChildObservation, CommitEvidence, CommitWatch, CommitWatchStep,
        CommittedChild, CommittedCompletion, ForkRelinkAction, ForkRelinkReport,
        MAX_INCONCLUSIVE_CEILING_READS, ProgressVerdict, ReceiptFailure,
        UNOBSERVED_RETRY_INITIAL_INTERVAL, UNOBSERVED_RETRY_MAX_INTERVAL, UnobservedBackoff,
        ceiling_receipt, commit_observation, from_runtime, in_flight_step, now_ms,
        past_limit_ceiling_receipt, pending_completion, receipt_failure, unreadable_reply,
        within_limit,
    };
    use crate::agent_tools::RestartInterruptedReason;
    use meerkat_mob::{AgentIdentity, MemberRunState, MobId, MobState};
    use meerkat_runtime::{RuntimeDriverError, RuntimeState};
    use std::sync::atomic::{AtomicU32, Ordering};
    use std::time::Duration;

    /// A durable reply that cannot be read decides nothing at a decision point:
    /// the outcome is `restart_interrupted` with the read error and no reason,
    /// and it retires no child. It is never `max_run_elapsed` or a commit that
    /// never landed, which would be verdicts on an absence nobody observed.
    #[test]
    fn an_unreadable_reply_is_inconclusive_and_retires_no_child() {
        let mob_id = MobId::from("relink-mob");
        let child = AgentIdentity::from("child-1");
        let error = meerkat_core::service::SessionError::Agent(
            meerkat_core::error::AgentError::InternalError("the store is unreadable".to_string()),
        );
        let completion = unreadable_reply(&mob_id, &child, &error);
        assert!(matches!(
            completion.status,
            crate::agent_tools::ForkOffCompletionStatus::RestartInterrupted
        ));
        assert!(
            completion
                .error
                .as_deref()
                .is_some_and(|detail| detail.contains("the store is unreadable")),
            "the read error is carried: {:?}",
            completion.error
        );
        assert!(completion.restart_reason.is_none());
        assert!(!completion.status.retires_child());
    }

    /// Unobserved reads back off: the pause doubles from the initial interval
    /// up to the cap, and an observed read restarts it. A read that did not
    /// observe the child already waited out the status lane's admission
    /// bound, so a fixed short retry only loads a saturated mob.
    #[test]
    fn unobserved_reads_back_off_and_an_observed_read_resets_the_pause() {
        let mut backoff = UnobservedBackoff::default();
        let pauses: Vec<Duration> = (0..8).map(|_| backoff.next_pause()).collect();
        assert_eq!(pauses[0], UNOBSERVED_RETRY_INITIAL_INTERVAL);
        assert_eq!(pauses[1], UNOBSERVED_RETRY_INITIAL_INTERVAL * 2);
        assert_eq!(pauses[2], UNOBSERVED_RETRY_INITIAL_INTERVAL * 4);
        assert!(
            pauses.windows(2).all(|pair| pair[0] <= pair[1]),
            "the pause never shrinks while reads stay unobserved: {pauses:?}"
        );
        assert_eq!(pauses[7], UNOBSERVED_RETRY_MAX_INTERVAL);
        assert!(
            pauses
                .iter()
                .all(|pause| *pause <= UNOBSERVED_RETRY_MAX_INTERVAL)
        );
        for _ in 0..64 {
            assert_eq!(backoff.next_pause(), UNOBSERVED_RETRY_MAX_INTERVAL);
        }
        backoff.reset();
        assert_eq!(backoff.next_pause(), UNOBSERVED_RETRY_INITIAL_INTERVAL);
    }

    /// An unknown run state (the member was busy and the projection's
    /// bounded runtime read did not answer) is never taken for a settled
    /// child; the runtime is asked (lifecycle review: it was read as idle).
    #[test]
    fn an_unknown_run_state_is_not_settled() {
        assert_eq!(
            ProgressVerdict::of(Some((MemberRunState::Unknown, 0))),
            ProgressVerdict::Undetermined
        );
        assert_eq!(
            ProgressVerdict::of(Some((MemberRunState::Idle, 0))),
            ProgressVerdict::Settled
        );
        assert_eq!(
            ProgressVerdict::of(Some((MemberRunState::RunOpen, 0))),
            ProgressVerdict::Running
        );
        assert_eq!(
            ProgressVerdict::of(Some((MemberRunState::Unknown, 1))),
            ProgressVerdict::Running
        );
        assert_eq!(ProgressVerdict::of(None), ProgressVerdict::Settled);
    }

    /// The direct runtime read: a run in progress, or a retired runtime still
    /// draining admitted input, is running; no run, or a runtime that no
    /// longer holds the child (the turn did not survive a restart), is
    /// settled; a failed read or an initializing runtime is unobserved.
    #[test]
    fn the_runtime_state_settles_an_unknown_run_state() {
        let gone = || RuntimeDriverError::Destroyed;
        assert_eq!(
            from_runtime(Ok(RuntimeState::Running), Ok(0)),
            ChildObservation::Running
        );
        assert_eq!(
            from_runtime(Ok(RuntimeState::Retired), Ok(1)),
            ChildObservation::Running
        );
        assert_eq!(
            from_runtime(Ok(RuntimeState::Retired), Ok(0)),
            ChildObservation::Settled
        );
        for settled in [
            RuntimeState::Idle,
            RuntimeState::Attached,
            RuntimeState::Stopped,
            RuntimeState::Destroyed,
        ] {
            assert_eq!(from_runtime(Ok(settled), Ok(0)), ChildObservation::Settled);
        }
        assert_eq!(
            from_runtime(Err(gone()), Err(gone())),
            ChildObservation::Settled
        );
        assert!(matches!(
            from_runtime(Ok(RuntimeState::Initializing), Ok(0)),
            ChildObservation::Unobserved(_)
        ));
        assert!(matches!(
            from_runtime(
                Err(RuntimeDriverError::Internal(
                    "store unavailable".to_string()
                )),
                Ok(0)
            ),
            ChildObservation::Unobserved(_)
        ));
        assert!(matches!(
            from_runtime(
                Ok(RuntimeState::Retired),
                Err(RuntimeDriverError::Internal(
                    "store unavailable".to_string()
                ))
            ),
            ChildObservation::Unobserved(_)
        ));
    }

    /// The runtime's answer about a settled child's commit: a run input
    /// awaiting its boundary and degraded durability are machine evidence;
    /// a gone runtime settles the child for this workflow; a timeout or any
    /// other error is inconclusive, never settled.
    #[test]
    fn commit_observation_maps_the_owner_read() {
        assert_eq!(
            commit_observation(Ok(Ok(true))),
            ChildObservation::CommitPending(CommitEvidence::InputAwaitsBoundary)
        );
        assert_eq!(commit_observation(Ok(Ok(false))), ChildObservation::Settled);
        assert_eq!(
            commit_observation(Ok(Err(RuntimeDriverError::RecoveryRepairBlocked {
                evidence_digest: None,
                reason: "reload required".to_string(),
            }))),
            ChildObservation::CommitPending(CommitEvidence::DurabilityDegraded)
        );
        for gone in [
            RuntimeDriverError::Destroyed,
            RuntimeDriverError::NotReady {
                state: RuntimeState::Destroyed,
            },
        ] {
            assert_eq!(commit_observation(Ok(Err(gone))), ChildObservation::Settled);
        }
        for inconclusive in [
            Err(()),
            Ok(Err(RuntimeDriverError::StaleAuthority {
                reason: "driver replaced".to_string(),
            })),
            Ok(Err(RuntimeDriverError::Internal(
                "generated input lifecycle phase missing".to_string(),
            ))),
        ] {
            assert!(matches!(
                commit_observation(inconclusive),
                ChildObservation::CommitUnconfirmed(_)
            ));
        }
    }

    /// The wait starts at the first unconfirmed reading and only a running
    /// reading restarts it. At the ceiling, `commit_never_landed` is set only
    /// when that reading is machine evidence.
    #[test]
    fn commit_watch_names_commit_never_landed_only_on_machine_evidence() {
        let ceiling = Duration::from_mins(5);
        let start = meerkat_core::time_compat::Instant::now();
        let at = |secs| start + Duration::from_secs(secs);

        let mut watch = CommitWatch::new(ceiling);
        assert_eq!(
            watch.unconfirmed(at(0), Some(CommitEvidence::InputAwaitsBoundary)),
            CommitWatchStep::KeepWatching
        );
        // Inconclusive readings (a timeout) in between do not restart it.
        assert_eq!(
            watch.unconfirmed(at(200), None),
            CommitWatchStep::KeepWatching
        );
        assert_eq!(
            watch.unconfirmed(at(300), Some(CommitEvidence::DurabilityDegraded)),
            CommitWatchStep::Ceiling {
                reason: Some(RestartInterruptedReason::CommitNeverLanded)
            }
        );

        // Timeouts alone reach the ceiling without the typed reason.
        let mut watch = CommitWatch::new(ceiling);
        assert_eq!(
            watch.unconfirmed(at(0), None),
            CommitWatchStep::KeepWatching
        );
        assert_eq!(
            watch.unconfirmed(at(301), None),
            CommitWatchStep::Ceiling { reason: None }
        );

        // A running reading restarts the wait.
        let mut watch = CommitWatch::new(ceiling);
        assert_eq!(
            watch.unconfirmed(at(0), Some(CommitEvidence::InputAwaitsBoundary)),
            CommitWatchStep::KeepWatching
        );
        watch.progressed();
        assert_eq!(
            watch.unconfirmed(at(301), Some(CommitEvidence::InputAwaitsBoundary)),
            CommitWatchStep::KeepWatching
        );
        assert_eq!(
            watch.unconfirmed(at(601), Some(CommitEvidence::InputAwaitsBoundary)),
            CommitWatchStep::Ceiling {
                reason: Some(RestartInterruptedReason::CommitNeverLanded)
            }
        );
    }

    /// A job input still owed its receipt never settles the job before the
    /// ceiling. A requeued input behind an idle child (the state between a
    /// restart and the recovered run opening) keeps the watch going; a
    /// running child restarts it; at the ceiling only an input a run had
    /// taken up names `commit_never_landed`.
    #[test]
    fn an_in_flight_job_input_is_watched_not_settled() {
        use meerkat_runtime::InputLifecycleState;
        let ceiling = Duration::from_mins(5);
        let start = meerkat_core::time_compat::Instant::now();
        let at = |secs| start + Duration::from_secs(secs);
        let idle = ChildObservation::Settled;

        let mut watch = CommitWatch::new(ceiling);
        for secs in [0, 100, 299] {
            assert_eq!(
                in_flight_step(
                    Some(InputLifecycleState::Queued),
                    &idle,
                    &mut watch,
                    at(secs)
                ),
                CommitWatchStep::KeepWatching,
                "a requeued input behind an idle child is watched"
            );
        }
        assert_eq!(
            in_flight_step(
                Some(InputLifecycleState::Queued),
                &ChildObservation::Unobserved("lane busy".to_string()),
                &mut watch,
                at(299)
            ),
            CommitWatchStep::KeepWatching
        );
        assert_eq!(
            in_flight_step(None, &idle, &mut watch, at(300)),
            CommitWatchStep::Ceiling { reason: None },
            "an inconclusive read at the ceiling names no cause"
        );

        let mut watch = CommitWatch::new(ceiling);
        assert_eq!(
            in_flight_step(Some(InputLifecycleState::Queued), &idle, &mut watch, at(0)),
            CommitWatchStep::KeepWatching
        );
        assert_eq!(
            in_flight_step(
                Some(InputLifecycleState::Staged),
                &ChildObservation::Running,
                &mut watch,
                at(250)
            ),
            CommitWatchStep::KeepWatching,
            "the recovered run opened"
        );
        assert_eq!(
            in_flight_step(
                Some(InputLifecycleState::AppliedPendingConsumption),
                &idle,
                &mut watch,
                at(301)
            ),
            CommitWatchStep::KeepWatching,
            "the running reading restarted the wait"
        );
        assert_eq!(
            in_flight_step(
                Some(InputLifecycleState::AppliedPendingConsumption),
                &idle,
                &mut watch,
                at(601)
            ),
            CommitWatchStep::Ceiling {
                reason: Some(RestartInterruptedReason::CommitNeverLanded)
            }
        );
    }

    /// A failed job-turn receipt is classified by its typed variant and the
    /// input's typed terminal: the turn's own failures are `failed`, ends
    /// imposed from outside (what a restart does) stay `restart_interrupted`.
    #[test]
    fn a_failed_receipt_is_classified_by_its_typed_variant() {
        use meerkat_mob::BoundedTurnFailure;
        use meerkat_runtime::{InputAbandonReason, InputTerminalOutcome};
        let session_id = meerkat_core::SessionId::new();
        let error = || Box::new(meerkat_core::TurnErrorMetadata::runtime_apply_failure("x"));
        let abandoned = |reason| InputTerminalOutcome::Abandoned { reason };
        let consumed = InputTerminalOutcome::Consumed;

        for failure in [
            BoundedTurnFailure::AbandonedWithError {
                session_id: session_id.clone(),
                reason: "provider failed after retries".to_string(),
                error: error(),
            },
            BoundedTurnFailure::CompletedWithoutResult {
                session_id: session_id.clone(),
            },
            BoundedTurnFailure::CompletedWithFinalizationFailure {
                session_id: session_id.clone(),
                error: error(),
            },
        ] {
            assert_eq!(
                receipt_failure(&failure, &consumed),
                ReceiptFailure::TurnFailed,
                "{failure:?}"
            );
        }
        let abandoned_turn = || BoundedTurnFailure::Abandoned {
            session_id: session_id.clone(),
            reason: "abandoned".to_string(),
            error: error(),
        };
        assert_eq!(
            receipt_failure(
                &abandoned_turn(),
                &abandoned(InputAbandonReason::MaxAttemptsExhausted { attempts: 3 })
            ),
            ReceiptFailure::TurnFailed,
            "running out of stage attempts is the turn's own failure"
        );

        for reason in [
            InputAbandonReason::Stopped,
            InputAbandonReason::Destroyed,
            InputAbandonReason::Retired,
            InputAbandonReason::Reset,
            InputAbandonReason::Cancelled,
        ] {
            assert_eq!(
                receipt_failure(&abandoned_turn(), &abandoned(reason.clone())),
                ReceiptFailure::RestartCaused,
                "{reason:?}"
            );
        }
        for failure in [
            BoundedTurnFailure::RuntimeTerminated {
                session_id: session_id.clone(),
                reason: "runtime stopped".to_string(),
                error: error(),
            },
            BoundedTurnFailure::Cancelled {
                session_id: session_id.clone(),
            },
            BoundedTurnFailure::CompletionAuthorityClosed {
                admitted_session_id: session_id.clone(),
            },
            BoundedTurnFailure::RequeuedAcrossStop {
                session_id: session_id.clone(),
                input_id: meerkat_core::lifecycle::InputId::new(),
            },
            BoundedTurnFailure::RequeueExpired {
                session_id: session_id.clone(),
                input_id: meerkat_core::lifecycle::InputId::new(),
            },
        ] {
            assert_eq!(
                receipt_failure(&failure, &consumed),
                ReceiptFailure::RestartCaused,
                "{failure:?}"
            );
        }
    }

    /// The last receipt read at the ceiling: a receipt is delivered; a
    /// pending input or a typed not-admitted, no-session or retired cause is
    /// evidence; a read that did not observe the member or its runtime within
    /// its bound, or a failed read, says nothing (review: at the evidence
    /// floor a read held by the receipt's own commit counted as absence).
    #[test]
    fn only_evidence_at_the_ceiling_lets_restart_interrupted_through() {
        use meerkat_mob::{
            DeliveryNotTerminalCause, DeliveryTerminalWait, DeliveryTerminalWaitError,
            DeliveryUnknownCause,
        };
        for cause in [
            DeliveryNotTerminalCause::DeadlineElapsed,
            DeliveryNotTerminalCause::RuntimeDetached,
        ] {
            assert!(matches!(
                ceiling_receipt(Ok(DeliveryTerminalWait::NotTerminal {
                    input_id: meerkat_core::lifecycle::InputId::new(),
                    phase: meerkat_runtime::InputLifecycleState::Applied,
                    terminal: None,
                    last_run_id: None,
                    attempt_count: 1,
                    cause,
                })),
                CeilingReceipt::Absent {
                    pending_input: Some(_)
                }
            ));
        }
        for cause in [
            DeliveryUnknownCause::NotAdmittedByDeadline,
            DeliveryUnknownCause::MemberHasNoSession,
            DeliveryUnknownCause::MemberRetired,
        ] {
            assert!(
                matches!(
                    ceiling_receipt(Ok(DeliveryTerminalWait::Unknown { cause })),
                    CeilingReceipt::Absent {
                        pending_input: None
                    }
                ),
                "{cause:?}"
            );
        }
        assert!(matches!(
            ceiling_receipt(Ok(DeliveryTerminalWait::Unknown {
                cause: DeliveryUnknownCause::NotObservedByDeadline,
            })),
            CeilingReceipt::Inconclusive(_)
        ));
        assert!(matches!(
            ceiling_receipt(Err(DeliveryTerminalWaitError::RuntimeAdapterUnavailable)),
            CeilingReceipt::Inconclusive(_)
        ));
        // A pending reading from before a final read that ran out is not
        // evidence (review: a commit taking the driver mid-read left a stale
        // pending reading that counted as absence).
        assert!(matches!(
            ceiling_receipt(Ok(DeliveryTerminalWait::NotTerminal {
                input_id: meerkat_core::lifecycle::InputId::new(),
                phase: meerkat_runtime::InputLifecycleState::Applied,
                terminal: None,
                last_run_id: None,
                attempt_count: 1,
                cause: DeliveryNotTerminalCause::EvidenceReadTimedOut,
            })),
            CeilingReceipt::Inconclusive(_)
        ));
    }

    /// Inconclusive last reads at the ceiling are bounded: the watch stops on
    /// the last of `MAX_INCONCLUSIVE_CEILING_READS` in a row, and a reading of
    /// the child running starts the count again.
    #[test]
    fn inconclusive_ceiling_reads_are_bounded_and_progress_restarts_them() {
        let mut watch = CommitWatch::new(Duration::ZERO);
        for _ in 1..MAX_INCONCLUSIVE_CEILING_READS {
            assert!(!watch.inconclusive_ceiling_read());
        }
        watch.progressed();
        for _ in 1..MAX_INCONCLUSIVE_CEILING_READS {
            assert!(!watch.inconclusive_ceiling_read());
        }
        assert!(watch.inconclusive_ceiling_read(), "the extra wait is spent");
    }

    /// Pauses and reads are cut to the time left before a job's `max_run`
    /// deadline; a job without one keeps the full bound.
    #[test]
    fn a_pause_never_outlasts_the_limit() {
        let bound = Duration::from_secs(5);
        assert_eq!(within_limit(bound, None), bound);
        assert_eq!(within_limit(bound, Some(0)), Duration::ZERO);
        assert!(within_limit(bound, Some(now_ms() + 1_000)) <= Duration::from_secs(1));
        assert_eq!(within_limit(bound, Some(now_ms() + 60_000)), bound);
    }

    /// #1227 (d): the last receipt read at the ceiling can end just past an
    /// opt-in `max_run`. Past the limit only a completed turn wins, and the
    /// completed receipt that read found is that turn: it is kept, not
    /// discarded for a second read that may say nothing (which handed an
    /// already-completed job `max_run_elapsed`). Every other reading yields
    /// to the limit, and before the limit a reading is left as it is.
    #[test]
    fn a_completed_receipt_from_the_last_ceiling_read_wins_over_a_passed_limit() {
        let completed = |record: &&str| *record == "completed";
        assert!(matches!(
            past_limit_ceiling_receipt(CeilingReceipt::Terminal("completed"), true, completed),
            CeilingReceipt::Terminal("completed")
        ));
        let pending = meerkat_core::lifecycle::InputId::new();
        for reading in [
            CeilingReceipt::Terminal("failed"),
            CeilingReceipt::Absent {
                pending_input: Some(pending.clone()),
            },
            CeilingReceipt::Absent {
                pending_input: None,
            },
            CeilingReceipt::Inconclusive("the read failed".to_string()),
        ] {
            assert!(matches!(
                past_limit_ceiling_receipt(reading, true, completed),
                CeilingReceipt::LimitDecides
            ));
        }
        assert!(matches!(
            past_limit_ceiling_receipt(CeilingReceipt::Terminal("failed"), false, completed),
            CeilingReceipt::Terminal("failed")
        ));
        assert!(matches!(
            past_limit_ceiling_receipt(
                CeilingReceipt::<&str>::Absent {
                    pending_input: Some(pending.clone()),
                },
                false,
                completed,
            ),
            CeilingReceipt::Absent { pending_input: Some(id) } if id == pending
        ));
    }

    /// #1227 (a): an admitted completion input that is still pending carries
    /// the delivered outcome in its retained payload. That typed outcome is
    /// what the re-link's entry reads while the owner has not committed the
    /// record (a crash between admission and retirement), so a `failed` or
    /// `max_run_elapsed` outcome retires its child and `restart_interrupted`
    /// keeps it seated; another child's record and a retired payload say
    /// nothing.
    #[test]
    #[allow(clippy::expect_used)]
    fn a_pending_admitted_completion_carries_its_typed_outcome() {
        use crate::agent_tools::TOOL_FORK_OFF;
        use meerkat_core::event::BackgroundJobTerminalStatus;

        let (mob, child) = (MobId::from("mob-a"), AgentIdentity::from("child-a"));
        let job = meerkat_mob::ForkJobRecord {
            job_id: "job-a".to_string(),
            owner_session_id: meerkat_core::SessionId::new(),
            started_at_ms: 0,
            max_run_ms: None,
            prefix_message_count: 0,
            result_label: "fork_off_result".to_string(),
            max_text_bytes: 1024,
            turn_delivery: None,
            retained_work: None,
        };
        let admitted = |status: BackgroundJobTerminalStatus, detail: serde_json::Value| {
            let notice = crate::detached_delivery::detached_completion_notice(
                TOOL_FORK_OFF,
                &job.job_id,
                status,
                &detail,
            )
            .expect("encode the completion record");
            let input = meerkat_runtime::PromptInput::detached_job_completed(
                crate::detached_delivery::detached_completion_key(TOOL_FORK_OFF, &job.job_id),
                notice,
            );
            let mut state = meerkat_runtime::input_state::StoredInputState::new_accepted(
                input.header.id.clone(),
            );
            state.state.persisted_input = Some(meerkat_runtime::Input::Prompt(input));
            state
        };
        for (status, outcome, retires) in [
            (BackgroundJobTerminalStatus::Failed, "failed", true),
            (
                BackgroundJobTerminalStatus::Terminated,
                "max_run_elapsed",
                true,
            ),
            (
                BackgroundJobTerminalStatus::Failed,
                "restart_interrupted",
                false,
            ),
            (BackgroundJobTerminalStatus::Completed, "completed", false),
        ] {
            let pending = admitted(
                status,
                serde_json::json!({ "agent_identity": "child-a", "status": outcome }),
            );
            assert_eq!(
                pending_completion(&pending, &mob, &child, &job)
                    .map(|completion| completion.retires_child()),
                Some(retires),
                "{outcome}"
            );
        }
        let other_child = admitted(
            BackgroundJobTerminalStatus::Failed,
            serde_json::json!({ "agent_identity": "child-b", "status": "failed" }),
        );
        assert!(pending_completion(&other_child, &mob, &child, &job).is_none());
        let mut retired_payload = admitted(
            BackgroundJobTerminalStatus::Failed,
            serde_json::json!({ "agent_identity": "child-a", "status": "failed" }),
        );
        retired_payload.state.persisted_input = None;
        assert!(pending_completion(&retired_payload, &mob, &child, &job).is_none());
    }

    /// A completion record is another child's when its detail names another
    /// identity, or a member ref of another mob or identity; a detail that
    /// names no child (a field missing, or a member ref that does not decode)
    /// excludes no one (review: a job id is not unique across children).
    #[test]
    fn a_committed_record_is_matched_to_its_child_by_typed_fields() {
        let (mob, child) = (MobId::from("mob-a"), AgentIdentity::from("child-a"));
        // `None` when the child fields do not decode.
        let names_another = |detail: &serde_json::Value| {
            serde_json::from_value::<CommittedChild>(detail.clone())
                .ok()
                .map(|record| record.names_another_child(&mob, &child))
        };
        let member_ref =
            |mob: &str, identity: &str| meerkat_contracts::WireMemberRef::encode(mob, identity);
        for own in [
            serde_json::json!({
                "agent_identity": "child-a",
                "member_ref": member_ref("mob-a", "child-a"),
            }),
            serde_json::json!({ "agent_identity": "child-a" }),
            serde_json::json!({ "member_ref": member_ref("mob-a", "child-a") }),
            serde_json::json!({
                "agent_identity": "child-a",
                "member_ref": "not-a-member-ref",
            }),
            serde_json::json!({ "status": "failed" }),
        ] {
            assert_eq!(names_another(&own), Some(false), "{own}");
        }
        for other in [
            serde_json::json!({ "agent_identity": "child-b" }),
            serde_json::json!({
                "agent_identity": "child-a",
                "member_ref": member_ref("mob-b", "child-a"),
            }),
            serde_json::json!({ "member_ref": member_ref("mob-a", "child-b") }),
        ] {
            assert_eq!(names_another(&other), Some(true), "{other}");
        }
    }

    /// A record whose detail carries no typed outcome falls back to its
    /// notice status: only `terminated` (a limit autokill) retires the child.
    #[test]
    fn a_record_without_a_typed_outcome_retires_only_on_terminated() {
        use meerkat_core::event::BackgroundJobTerminalStatus;
        let untyped = |status| CommittedCompletion {
            status,
            outcome: None,
        };
        assert!(untyped(BackgroundJobTerminalStatus::Terminated).retires_child());
        assert!(!untyped(BackgroundJobTerminalStatus::Failed).retires_child());
        assert!(!untyped(BackgroundJobTerminalStatus::Completed).retires_child());
    }
}

#[cfg(test)]
mod child_retirement_wording_tests {
    use super::*;

    #[test]
    fn a_retirement_already_in_progress_is_not_reported_as_a_failure() {
        let in_progress = MobError::MemberRetirementInProgress {
            member_id: AgentIdentity::from("child"),
            stage: "archive".to_string(),
        };
        assert_eq!(
            child_retirement_incomplete(&in_progress),
            "is already being retired"
        );
        assert_eq!(
            child_retirement_incomplete(&MobError::Internal("store unavailable".to_string())),
            "could not be retired"
        );
    }
}
