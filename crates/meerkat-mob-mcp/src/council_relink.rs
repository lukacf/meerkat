//! Re-link detached councils after a host restart, and the lease-aware
//! post-restore council sweep that drives it.
//!
//! A convener that runs `council` detached gets a job id back, and the live
//! process records the council's outcome in the convener's transcript from a
//! process-local task. If the host restarts before that record is written,
//! the task is gone, but the council's durable custody record still carries
//! the convener's job
//! ([`meerkat_mob::temporary_council::TemporaryCouncilJobBinding`]).
//!
//! `restore_sweep` runs once per state after restore, on every host whose
//! council store is durable. Each pass:
//!
//! 1. recovers unfinished councils ([`TemporaryCouncilCoordinator::sweep_unfinished`]):
//!    councils are never re-executed, so a council the dead coordinator never
//!    sealed is sealed as a typed `coordinator_interrupted` outcome;
//! 2. re-links every sealed council from an earlier process whose job is
//!    still owed an outcome, delivering that sealed outcome: the council's
//!    real result when it finished before the restart;
//! 3. if a record was skipped because the previous process's claim lease had
//!    not been observed expired (a restart inside the lease is the common
//!    case), waits until that lease expires and runs another pass;
//! 4. if an outcome is owed to a member of a mob this host knows and does
//!    not serve (the default mob that awaits its launch's serve, or a mob
//!    that is held or quarantined), leaves it owed, never committing it to
//!    the member's session as a plain session, and runs another pass when
//!    that mob is served. An ordinary mob that is merely not loaded is
//!    loaded for the delivery. While the default mob awaits its launch's
//!    serve, the unfinished councils over its members are left for the pass
//!    after the serve too, so they do not hold the others. Each pass logs
//!    what it leaves owed, one line per mob: the mob, the number of
//!    outcomes, and the state that holds them.
//!
//! The waiting is bounded: a record whose lease keeps being renewed belongs
//! to a live coordinator and stops being waited for, and the sweep stops
//! after a fixed number of passes. It holds the state weakly, so a dropped
//! state ends it.
//!
//! Delivery is what the live custodian does: the outcome is committed once on
//! the council's custody record (its job binding's terminal) and submitted to
//! the convener as a continuation under the job's key (`council:{job_id}`),
//! so the convener sees each job's outcome exactly once. The continuation is
//! durable from submission: a convener that cannot be served yet receives it
//! when it is, from the host's delivery owner. The binding is then marked
//! settled, so later restarts skip it.
//!
//! [`TemporaryCouncilCoordinator::sweep_unfinished`]: crate::TemporaryCouncilCoordinator::sweep_unfinished

use std::collections::BTreeMap;
use std::sync::{Arc, Weak};
use std::time::Duration;

use chrono::{DateTime, Utc};
use meerkat_mob::store::TemporaryCouncilRecord;
use meerkat_mob::temporary_council::{
    TemporaryCouncilId, TemporaryCouncilJobBinding, TemporaryCouncilJobTerminal,
};

use crate::MobMcpState;
use crate::agent_tools::{TOOL_COUNCIL, council_outcome_json, council_terminal_status};
use crate::detached_delivery::{
    DetachedCompletionDelivered, DetachedCompletionError, DetachedCompletionOwner,
};
use crate::temporary_council::sealed_outcome;
#[cfg(target_arch = "wasm32")]
use crate::tokio;

/// Passes the post-restore sweep makes at most.
const MAX_SWEEP_PASSES: usize = 16;

/// Lease renewals observed on one held record before the sweep treats it as
/// owned by a live coordinator and stops waiting for it.
const MAX_OBSERVED_RENEWALS: u32 = 2;

/// Slack after an observed lease expiry before the next pass, so the pass
/// observes the lease as expired.
const LEASE_EXPIRY_MARGIN: Duration = Duration::from_millis(250);

/// What the re-link did for one detached council.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum CouncilRelinkAction {
    /// The outcome was delivered to the convener now.
    Delivered,
    /// The outcome had already been delivered.
    AlreadyDelivered,
    /// The council is not sealed yet: the previous process's claim holds it
    /// until `claim_lease_expires_at`, after which recovery seals it and a
    /// later pass delivers it.
    AwaitingSeal {
        claim_lease_expires_at: DateTime<Utc>,
    },
    /// The convener is gone (retired, or its session archived or deleted):
    /// the outcome can never be delivered, so the job is settled.
    OwnerGone,
    /// The convener is a member of mob `mob_id` of this host, which is not
    /// loaded: the outcome is owed to that member and is not committed to
    /// its session as a plain session. It stays owed; the sweep delivers it
    /// once the mob is served.
    AwaitingMob { mob_id: meerkat_mob::MobId },
    /// Delivery failed; a later re-link retries it.
    Failed(String),
}

/// One detached council's re-link result.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CouncilRelinkReport {
    pub council_id: TemporaryCouncilId,
    pub job_id: String,
    pub action: CouncilRelinkAction,
}

/// The post-restore council sweep: recovery, re-link, and a retry at the
/// lease expiry of every record a live-looking claim still held. See the
/// module docs.
pub(crate) async fn restore_sweep(state: Weak<MobMcpState>) {
    // Latest observed lease expiry and renewal count per held record.
    let mut observed: BTreeMap<TemporaryCouncilId, (DateTime<Utc>, u32)> = BTreeMap::new();
    for _ in 0..MAX_SWEEP_PASSES {
        let Some(strong) = state.upgrade() else {
            return;
        };
        let mut clock = strong.temporary_council_clock_changes();
        // Subscribed before the re-link below, so a mob registered after it
        // still wakes this pass's wait.
        let mut mob_set = strong.mob_set_changes();
        // Read before the pass: while the default mob awaits its launch's
        // serve, the pass leaves what is owed to its members (and the
        // unfinished councils over them) for a pass after the serve.
        let serve_awaited = strong.launch_serve_awaited().await.is_some();
        let held = match strong.temporary_council().sweep_unfinished().await {
            Ok(sweep) => {
                if !sweep.recovered.is_empty() {
                    tracing::info!(
                        recovered = sweep.recovered.len(),
                        "temporary council recovery sweep converged unfinished records"
                    );
                }
                for held in &sweep.held {
                    tracing::info!(
                        council_id = %held.council_id,
                        claim_lease_expires_at = %held.claim_lease_expires_at,
                        "temporary council held by another coordinator's claim; retrying after its lease"
                    );
                }
                sweep.held
            }
            Err(error) => {
                tracing::warn!(
                    error = %error,
                    "temporary council recovery sweep failed; records remain unfinished"
                );
                Vec::new()
            }
        };
        // After recovery, so councils it sealed deliver at once.
        let reports = relink_detached_councils(&strong, strong.created_at_ms).await;
        // A failed re-link (for example a convener whose mob is not
        // registered with this host yet, as when a host restores mob handles
        // after constructing the state) is retried when the managed-mob set
        // changes, instead of ending the sweep with the outcome owed.
        let awaiting_mob_set = reports
            .iter()
            .any(|report| matches!(report.action, CouncilRelinkAction::Failed(_)));
        // An outcome owed to a member of a mob that is not served waits for
        // that mob, not for any change of the set: the loads of other mobs
        // wake no pass for it, so they cannot use the sweep's passes up.
        let awaited_mobs = reports
            .iter()
            .filter_map(|report| match &report.action {
                CouncilRelinkAction::AwaitingMob { mob_id } => Some(mob_id.clone()),
                _ => None,
            })
            .collect::<Vec<_>>();
        // What the pass leaves owed, said once per mob and pass (not once
        // per outcome), with the state that holds it. Nothing owed is no
        // line.
        for owed in strong.owed_outcomes_by_mob(&awaited_mobs).await {
            tracing::info!(
                mob_id = %owed.mob_id,
                outcomes = owed.outcomes,
                state = owed.state.as_str(),
                "council outcomes left owed to members of this mob by this sweep pass; a later pass decides them again"
            );
        }
        let delivered = reports
            .iter()
            .filter(|report| report.action == CouncilRelinkAction::Delivered)
            .count();
        if delivered > 0 {
            tracing::info!(
                councils = delivered,
                "council re-link delivered detached outcomes from a previous process"
            );
        }

        let mut next_expiry: Option<DateTime<Utc>> = None;
        for record in held {
            let entry = observed
                .entry(record.council_id.clone())
                .or_insert((record.claim_lease_expires_at, 0));
            if record.claim_lease_expires_at > entry.0 {
                entry.0 = record.claim_lease_expires_at;
                entry.1 = entry.1.saturating_add(1);
            }
            if entry.1 > MAX_OBSERVED_RENEWALS {
                // A coordinator keeps renewing its claim: it is alive and
                // owns the record.
                continue;
            }
            next_expiry = Some(next_expiry.map_or(record.claim_lease_expires_at, |next| {
                next.min(record.claim_lease_expires_at)
            }));
        }
        strong.note_temporary_council_sweep_pass();
        if next_expiry.is_none() && !awaiting_mob_set && awaited_mobs.is_empty() && !serve_awaited {
            return;
        }
        let lease_wait = next_expiry.map(|next_expiry| {
            (next_expiry - strong.temporary_council_now())
                .to_std()
                .unwrap_or_default()
                .saturating_add(LEASE_EXPIRY_MARGIN)
        });
        // Wait without keeping the state alive.
        drop(strong);
        // A change of the managed mobs that this sweep has a reason to act
        // on. A failed re-link is retried at any change (a mob that was
        // registered may seat its convener). Otherwise the sweep waits for
        // the launch's serve to end, when it awaited it, or for one of the
        // mobs an outcome waits for to be served or gone. A dropped state
        // closes the channel, and the next pass then ends the sweep.
        let set_changed = async {
            loop {
                if mob_set.changed().await.is_err() || awaiting_mob_set {
                    return;
                }
                let Some(strong) = state.upgrade() else {
                    return;
                };
                if serve_awaited && strong.launch_serve_awaited().await.is_none() {
                    return;
                }
                for mob_id in &awaited_mobs {
                    if strong.awaited_mob_settled(mob_id).await {
                        return;
                    }
                }
            }
        };
        tokio::select! {
            () = async {
                match lease_wait {
                    Some(wait) => tokio::time::sleep(wait).await,
                    None => std::future::pending().await,
                }
            } => {}
            _ = clock.changed() => {}
            () = set_changed, if awaiting_mob_set || serve_awaited || !awaited_mobs.is_empty() => {}
        }
    }
    tracing::warn!(
        passes = MAX_SWEEP_PASSES,
        "temporary council recovery sweep stopped waiting for held records"
    );
}

/// Deliver the sealed outcome of every detached council created before
/// `restored_before_ms` (councils run by this process have a live delivery
/// task) whose job is not yet settled. A council that is not sealed yet is
/// reported as [`CouncilRelinkAction::AwaitingSeal`].
pub async fn relink_detached_councils(
    state: &Arc<MobMcpState>,
    restored_before_ms: u64,
) -> Vec<CouncilRelinkReport> {
    let Ok(records) = state.temporary_council_store().list_all().await else {
        return Vec::new();
    };
    let restored_before_ms = i64::try_from(restored_before_ms).unwrap_or(i64::MAX);
    let tasks = records
        .into_iter()
        .filter(|record| {
            record
                .detached_job
                .as_ref()
                .is_some_and(|job| job.settled_at.is_none())
                && record.created_at.timestamp_millis() < restored_before_ms
        })
        .map(|record| {
            let state = Arc::clone(state);
            // The councils deliver concurrently: one convener's busy session
            // must not hold up the others. They run inside this pass's own
            // task, not on tasks of their own, so a stand-down that aborts
            // the pass has stopped every delivery once the pass is dropped.
            async move { relink_council(&state, record).await }
        })
        .collect::<Vec<_>>();
    futures::future::join_all(tasks).await
}

/// Deliver one detached council's sealed outcome to its convener.
pub async fn relink_council(
    state: &Arc<MobMcpState>,
    record: TemporaryCouncilRecord,
) -> CouncilRelinkReport {
    let council_id = record.council_id.clone();
    let Some(job) = record.detached_job.clone() else {
        return CouncilRelinkReport {
            council_id,
            job_id: String::new(),
            action: CouncilRelinkAction::Failed("the council has no detached job".to_string()),
        };
    };
    let report = |action| CouncilRelinkReport {
        council_id: council_id.clone(),
        job_id: job.job_id.clone(),
        action,
    };
    match record.recovery_verdict() {
        Ok(verdict) if !verdict.result_sealed => {
            return report(CouncilRelinkAction::AwaitingSeal {
                claim_lease_expires_at: record.claim_lease_expires_at,
            });
        }
        Ok(_) => {}
        Err(error) => {
            return report(CouncilRelinkAction::Failed(format!(
                "could not classify the council seal: {error:?}"
            )));
        }
    }
    let terminal = match record_terminal(state, &council_id, &job, true).await {
        Ok(Some(terminal)) => terminal,
        Ok(None) => {
            return report(CouncilRelinkAction::Failed(
                "the council no longer holds this job".to_string(),
            ));
        }
        Err(error) => return report(CouncilRelinkAction::Failed(error)),
    };
    let action = deliver(state, &job.owner_session_id, &job.job_id, &terminal).await;
    if matches!(
        action,
        CouncilRelinkAction::Delivered
            | CouncilRelinkAction::AlreadyDelivered
            | CouncilRelinkAction::OwnerGone
    ) {
        mark_settled(state, &council_id, &job, &terminal.result_digest).await;
    }
    report(action)
}

/// Submit a council's committed outcome to its convener: a member through
/// its mob, anything else as a plain session. A convener whose session no
/// longer reads (archived, deleted, or never persisted) is gone for good,
/// member or not.
async fn deliver(
    state: &Arc<MobMcpState>,
    owner_session_id: &meerkat_core::SessionId,
    job_id: &str,
    terminal: &TemporaryCouncilJobTerminal,
) -> CouncilRelinkAction {
    let sink = match state.detached_delivery_route() {
        Ok(sink) => sink,
        Err(unavailable) => {
            return CouncilRelinkAction::Failed(format!(
                "this host cannot submit the completion: {unavailable:?}"
            ));
        }
    };
    if let Err(meerkat_core::service::SessionError::NotFound { .. }) =
        state.session_service().read(owner_session_id).await
    {
        return CouncilRelinkAction::OwnerGone;
    }
    // A convener seated in a mob here is owed the outcome as that member, a
    // convener seated in none (a top-level RPC, REST or CLI convener) as its
    // session. A convener that is, or may be, a member of a mob this host
    // knows and does not serve is never taken for a plain session: its mob
    // is loaded for the delivery, or the outcome stays owed until the mob
    // is served ([`MobMcpState::detached_outcome_owner`]). A membership read
    // that fails decides nothing: the re-link fails and is retried.
    let owner = match state.detached_outcome_owner(owner_session_id).await {
        Ok(crate::DetachedOutcomeOwner::Member(handle, identity)) => {
            DetachedCompletionOwner::Member(handle, identity)
        }
        Ok(crate::DetachedOutcomeOwner::Session) => DetachedCompletionOwner::Session,
        Ok(crate::DetachedOutcomeOwner::AwaitingMob(mob_id)) => {
            return CouncilRelinkAction::AwaitingMob { mob_id };
        }
        Err(error) => return CouncilRelinkAction::Failed(error.to_string()),
    };
    match sink
        .submit(
            &owner,
            owner_session_id,
            TOOL_COUNCIL,
            job_id,
            terminal.status,
            &terminal.outcome,
            &terminal.result_digest,
        )
        .await
    {
        Ok(DetachedCompletionDelivered::Delivered) => CouncilRelinkAction::Delivered,
        Ok(_) => CouncilRelinkAction::AlreadyDelivered,
        Err(DetachedCompletionError::OwnerGone { .. }) => CouncilRelinkAction::OwnerGone,
        Err(error) => CouncilRelinkAction::Failed(error.to_string()),
    }
}

fn same_job(a: &TemporaryCouncilJobBinding, b: &TemporaryCouncilJobBinding) -> bool {
    a.job_id == b.job_id
        && a.owner_session_id == b.owner_session_id
        && a.retained_work == b.retained_work
}

/// The same owner read supplies the binding, seal and cleanup observation
/// for this CAS. A retry keeps the first terminal even after cleanup advances.
/// A pre-admission failure or joined call has no binding of its own (None).
/// For a bound job an unconfirmed seal or write leaves delivery owed.
pub(crate) async fn record_terminal(
    state: &MobMcpState,
    council_id: &TemporaryCouncilId,
    expected: &TemporaryCouncilJobBinding,
    replayed: bool,
) -> Result<Option<TemporaryCouncilJobTerminal>, String> {
    let store = state.temporary_council_store();
    for _ in 0..3 {
        let Some(mut record) = store
            .load(council_id)
            .await
            .map_err(|error| error.to_string())?
        else {
            return Ok(None);
        };
        let Some(mut job) = record
            .detached_job
            .take()
            .filter(|job| job.job_id == expected.job_id)
        else {
            return Ok(None);
        };
        if record.council_id != *council_id || !same_job(&job, expected) {
            return Err(format!(
                "council {council_id} has a different owner or retained work"
            ));
        }
        let sealed = sealed_outcome(&record, replayed).map_err(|error| error.to_string())?;
        let status = council_terminal_status(&sealed);
        let outcome = council_outcome_json(&sealed);
        if let Some(recorded) = job.terminal {
            if recorded.status != status
                || recorded.outcome.get("result") != outcome.get("result")
                || recorded.result_digest != meerkat_mob::detached_outcome_digest(&recorded.outcome)
            {
                return Err(format!(
                    "council {council_id}'s recorded terminal conflicts with its seal"
                ));
            }
            return Ok(Some(recorded));
        }
        let terminal = TemporaryCouncilJobTerminal {
            status,
            result_digest: meerkat_mob::detached_outcome_digest(&outcome),
            outcome,
        };
        job.terminal = Some(terminal.clone());
        record.detached_job = Some(job);
        match store.commit(&record).await {
            Ok(_) => return Ok(Some(terminal)),
            Err(meerkat_mob::store::MobStoreError::CasConflict(_)) => continue,
            Err(error) => {
                // The write might have landed. Confirm exactly the terminal
                // we attempted before the live custodian submits anything.
                if let Ok(Some(stored)) = store.load(council_id).await
                    && let Some(binding) = stored.detached_job
                    && same_job(&binding, expected)
                    && binding.terminal.as_ref() == Some(&terminal)
                {
                    return Ok(Some(terminal));
                }
                return Err(error.to_string());
            }
        }
    }
    Err(format!(
        "council {council_id}'s record kept changing while its outcome was recorded"
    ))
}

/// Mark the council's job settled so later restarts skip it. Best effort: a
/// lost race leaves it unmarked, and the next re-link finds the job already
/// delivered and marks it then.
pub(crate) async fn mark_settled(
    state: &MobMcpState,
    council_id: &TemporaryCouncilId,
    expected: &TemporaryCouncilJobBinding,
    digest: &str,
) {
    let store = state.temporary_council_store();
    for _ in 0..3 {
        let Ok(Some(mut record)) = store.load(council_id).await else {
            return;
        };
        let Some(job) = record.detached_job.as_mut() else {
            return;
        };
        if record.council_id != *council_id
            || !same_job(job, expected)
            || job
                .terminal
                .as_ref()
                .is_none_or(|terminal| terminal.result_digest != digest)
            || job.settled_at.is_some()
        {
            return;
        }
        job.settled_at = Some(state.temporary_council_now());
        match store.commit(&record).await {
            Ok(_) => return,
            Err(meerkat_mob::store::MobStoreError::CasConflict(_)) => continue,
            Err(error) => {
                tracing::debug!(
                    council_id = %council_id,
                    error = %error,
                    "could not mark a re-linked council job settled; a later re-link will"
                );
                return;
            }
        }
    }
}
