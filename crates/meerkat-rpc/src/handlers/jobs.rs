//! Durable detached-job RPC handlers.

use std::path::Path;
use std::sync::Arc;

use meerkat::{
    AttemptId, AttemptWriteAuthority, CheckpointRef, DetachedJobError, FenceToken, JobDeliveryKind,
    JobFailureCode, JobId, JobProgress, JobResultRef, JobSubscription, JobSubscriptionId,
};
use meerkat_contracts::{
    JobArtifactRef, JobAttemptAuthority, JobHealthStatus, JobHealthSummary, JobRestartClass,
    JobsArtifactsParams, JobsArtifactsResult, JobsCancelParams, JobsCancelResult, JobsGetParams,
    JobsGetResult, JobsHealthResult, JobsListParams, JobsListResult, JobsProgressParams,
    JobsProgressResult, JobsResultParams, JobsResultResult, JobsRetryParams, JobsRetryResult,
    JobsSubscribeParams, JobsSubscribeResult, JobsUnsubscribeParams, JobsUnsubscribeResult,
    MetaJobCancelAckParams, MetaJobCheckpointParams, MetaJobCompleteParams, MetaJobFailParams,
    MetaJobHeartbeatParams, MetaJobMutationResult, MetaJobProgressParams, MonitorOutputProtocol,
    MonitorsStartParams, MonitorsStartResult,
};
use serde::de::DeserializeOwned;
use serde_json::value::RawValue;

use super::{RpcResponseExt, parse_params, parse_session_id_for_runtime};
use crate::error;
use crate::protocol::{RpcId, RpcResponse};
use crate::session_runtime::SessionRuntime;

#[allow(clippy::result_large_err)]
fn parse<T: DeserializeOwned>(
    id: Option<RpcId>,
    params: Option<&RawValue>,
) -> Result<T, RpcResponse> {
    parse_params(params).map_err(|response| response.with_id(id))
}

fn job_id(raw: &str) -> Result<JobId, DetachedJobError> {
    JobId::new(raw)
}

fn write_authority(
    authority: JobAttemptAuthority,
) -> Result<(JobId, AttemptWriteAuthority), DetachedJobError> {
    Ok((
        job_id(&authority.job_id)?,
        AttemptWriteAuthority {
            attempt_id: AttemptId::new(authority.attempt_id)?,
            fence: FenceToken::new(authority.fence),
        },
    ))
}

async fn projected(
    runtime: &SessionRuntime,
    job_id: &JobId,
) -> Result<meerkat_contracts::JobSummary, DetachedJobError> {
    described(runtime, job_id)
        .await
        .map(meerkat::project_job_description)
}

async fn described(
    runtime: &SessionRuntime,
    job_id: &JobId,
) -> Result<meerkat::JobDescription, DetachedJobError> {
    let realm_id = runtime.realm_id().ok_or_else(|| {
        DetachedJobError::InvalidInput("durable jobs require an active realm".to_string())
    })?;
    runtime
        .detached_job_service()
        .describe_for_realm(realm_id.as_str(), job_id)
        .await?
        .ok_or_else(|| DetachedJobError::NotFound(job_id.clone()))
}

fn response_error(id: Option<RpcId>, failure: DetachedJobError) -> RpcResponse {
    let code = match failure {
        DetachedJobError::InvalidInput(_)
        | DetachedJobError::NotFound(_)
        | DetachedJobError::InvalidTransition { .. }
        | DetachedJobError::StaleAttempt { .. }
        | DetachedJobError::SubmissionConflict => error::INVALID_PARAMS,
        DetachedJobError::StaleRevision { .. }
        | DetachedJobError::Store(_)
        | DetachedJobError::Sqlite(_) => error::INTERNAL_ERROR,
    };
    RpcResponse::error(id, code, failure.to_string())
}

pub async fn handle_get(
    id: Option<RpcId>,
    params: Option<&RawValue>,
    runtime: &Arc<SessionRuntime>,
) -> RpcResponse {
    let params: JobsGetParams = match parse(id.clone(), params) {
        Ok(params) => params,
        Err(response) => return response,
    };
    let job_id = match job_id(&params.job_id) {
        Ok(job_id) => job_id,
        Err(error) => return response_error(id, error),
    };
    match projected(runtime, &job_id).await {
        Ok(job) => RpcResponse::success(id, JobsGetResult { job }),
        Err(error) => response_error(id, error),
    }
}

/// `mob/member_job`: one durable job of one mob member, read by member.
///
/// A member's background shell jobs are recorded under its mob's realm tag,
/// which `jobs/get` (the host's own realm tag) does not read. This read
/// takes the realm tag from the mob id, as the host derives it, never from
/// the caller, and answers a job only when its origin session is one the
/// mob's own records hold for that member.
///
/// Every miss is one answer, the answer `jobs/get` gives an unknown job id:
/// a job that does not exist, a job of another member or of another mob, a
/// member or a mob that does not exist, a caller the mob does not let read
/// the member's history, and a fact that could not be read. None of them
/// can be told from another by the answer.
///
/// The gate is the mob's own, as `mob/member_history` has it: the caller's
/// `ReadHistory` scope (and the journal read's `SubscribeEvents`). This
/// read knows no audience that hides a member from some of a host's people.
/// A host that has one and gives this read a door of its own owes that
/// check at its door, with the same single miss for a hidden member, and a
/// row that compares a hidden member with an unknown one value for value.
#[cfg(feature = "mob")]
pub async fn handle_member_job(
    id: Option<RpcId>,
    params: Option<&RawValue>,
    state: &Arc<meerkat_mob_mcp::MobMcpState>,
    runtime: &Arc<SessionRuntime>,
) -> RpcResponse {
    let params: meerkat_contracts::MobMemberJobParams = match parse(id.clone(), params) {
        Ok(params) => params,
        Err(response) => return response,
    };
    let job_id = match job_id(&params.job_id) {
        Ok(job_id) => job_id,
        Err(error) => return response_error(id, error),
    };
    let jobs = runtime.detached_job_service();
    match member_job(&params.member_ref, &job_id, state, &jobs).await {
        Some(result) => RpcResponse::success(id, result),
        None => {
            // One line for every miss, with no id and no reason: the answer
            // keeps the cases apart from the caller, and a line that named
            // the job beside the reason would tell a reader of the log what
            // the answer withholds.
            tracing::debug!("mob/member_job: not answered");
            response_error(id, DetachedJobError::NotFound(job_id))
        }
    }
}

/// The job store reads the member job read makes, behind one seam so that a
/// row can count them: none is made for a caller the mob's gate refuses.
#[cfg(feature = "mob")]
#[async_trait::async_trait]
pub(crate) trait MemberJobReads: Send + Sync {
    /// The job `job_id` when the realm tag `realm_id` holds it.
    async fn describe_for_realm(
        &self,
        realm_id: &str,
        job_id: &JobId,
    ) -> Result<Option<meerkat::JobDescription>, DetachedJobError>;

    /// Whether the session `session_id` started the job `reference` names.
    async fn started_by(
        &self,
        reference: &meerkat::JobReference,
        session_id: &meerkat_core::SessionId,
    ) -> Result<bool, DetachedJobError>;

    /// Why the cancel of the job `job_id` was requested, where its request
    /// named a cause.
    async fn cancel_cause(
        &self,
        job_id: &JobId,
    ) -> Result<Option<meerkat::JobCancelCause>, DetachedJobError>;
}

#[cfg(feature = "mob")]
#[async_trait::async_trait]
impl MemberJobReads for meerkat::DetachedJobService {
    async fn describe_for_realm(
        &self,
        realm_id: &str,
        job_id: &JobId,
    ) -> Result<Option<meerkat::JobDescription>, DetachedJobError> {
        meerkat::DetachedJobService::describe_for_realm(self, realm_id, job_id).await
    }

    async fn started_by(
        &self,
        reference: &meerkat::JobReference,
        session_id: &meerkat_core::SessionId,
    ) -> Result<bool, DetachedJobError> {
        match self.get_authorized_for_session(reference, session_id).await {
            Ok(_) => Ok(true),
            Err(DetachedJobError::NotFound(_)) => Ok(false),
            Err(error) => Err(error),
        }
    }

    async fn cancel_cause(
        &self,
        job_id: &JobId,
    ) -> Result<Option<meerkat::JobCancelCause>, DetachedJobError> {
        meerkat::DetachedJobService::cancel_cause(self, job_id).await
    }
}

/// The job `job_id` when it is a job of the member `member_ref` names, and
/// nothing in every other case (see [`handle_member_job`]). It writes no
/// log line that names the request: a store that could not be read is one
/// constant warning.
#[cfg(feature = "mob")]
pub(crate) async fn member_job(
    member_ref: &meerkat_contracts::WireMemberRef,
    job_id: &JobId,
    state: &Arc<meerkat_mob_mcp::MobMcpState>,
    jobs: &dyn MemberJobReads,
) -> Option<meerkat_contracts::MobMemberJobResult> {
    let (mob_id, identity) = member_ref.decode().ok()?;
    let realm_tag = meerkat_core::mob_realm_id(&mob_id).ok()?;
    let mob_id = meerkat_mob::MobId::from(mob_id);
    let identity = meerkat_mob::AgentIdentity::from(identity);
    // The mob's gate first, for every scope the read needs, before any job
    // is looked up: a mob that does not exist and a caller that lacks
    // either scope end here, and no store was read for them.
    let admitted = state.mob_admit_member_job_read(&mob_id).await.ok()?;
    // Then the job: an id no job of this mob's realm tag holds costs no read
    // of the mob's journal.
    let description = match jobs.describe_for_realm(realm_tag.as_str(), job_id).await {
        Ok(description) => description?,
        Err(_) => {
            tracing::warn!("mob/member_job: the job store could not be read");
            return None;
        }
    };
    // Then the mob's word on whose session started it, read on the handle
    // the gate admitted.
    let sessions =
        meerkat_mob_mcp::MobMcpState::mob_member_recorded_sessions_on(&admitted, &identity)
            .await
            .ok()?;
    let reference = meerkat::JobReference::new(realm_tag.as_str(), job_id.clone()).ok()?;
    for session_id in &sessions {
        match jobs.started_by(&reference, session_id).await {
            Ok(true) => {
                // Why its cancel was requested is read last, for a job the
                // mob's records already hold as this member's.
                let cancel_cause = match jobs.cancel_cause(job_id).await {
                    Ok(cause) => cause.map(meerkat::project_job_cancel_cause),
                    Err(_) => {
                        tracing::warn!("mob/member_job: the job store could not be read");
                        return None;
                    }
                };
                return Some(meerkat_contracts::MobMemberJobResult::new(
                    meerkat::project_job_description(description),
                    cancel_cause,
                ));
            }
            Ok(false) => {}
            Err(_) => {
                tracing::warn!("mob/member_job: the job store could not be read");
                return None;
            }
        }
    }
    None
}

pub async fn handle_list(
    id: Option<RpcId>,
    params: Option<&RawValue>,
    runtime: &Arc<SessionRuntime>,
) -> RpcResponse {
    let params: JobsListParams = match parse(id.clone(), params) {
        Ok(params) => params,
        Err(response) => return response,
    };
    let Some(raw_session_id) = params.session_id else {
        return RpcResponse::error(id, error::INVALID_PARAMS, "jobs/list requires session_id");
    };
    let session_id = match meerkat_core::SessionId::parse(&raw_session_id) {
        Ok(session_id) => session_id,
        Err(error) => {
            return RpcResponse::error(
                id,
                error::INVALID_PARAMS,
                format!("invalid jobs/list session_id: {error}"),
            );
        }
    };
    let Some(realm_id) = runtime.realm_id() else {
        return RpcResponse::error(
            id,
            error::INTERNAL_ERROR,
            "jobs/list requires an active realm",
        );
    };
    let limit = usize::try_from(params.limit.unwrap_or(100).min(1_000)).unwrap_or(1_000);
    match runtime
        .detached_job_service()
        .list_descriptions_for_origin(realm_id.as_str(), &session_id, limit)
        .await
    {
        Ok(jobs) => RpcResponse::success(
            id,
            JobsListResult {
                jobs: jobs
                    .into_iter()
                    .map(meerkat::project_job_description)
                    .collect(),
            },
        ),
        Err(error) => response_error(id, error),
    }
}

pub async fn handle_cancel(
    id: Option<RpcId>,
    params: Option<&RawValue>,
    runtime: &Arc<SessionRuntime>,
) -> RpcResponse {
    let callback_route = runtime.default_callback_route();
    handle_cancel_on_route(id, params, runtime, callback_route.as_ref()).await
}

/// As [`handle_cancel`], delivering any callback to the requesting connection's
/// route only.
pub async fn handle_cancel_on_route(
    id: Option<RpcId>,
    params: Option<&RawValue>,
    runtime: &Arc<SessionRuntime>,
    callback_route: Option<&crate::callback_dispatcher::CallbackRoute>,
) -> RpcResponse {
    let params: JobsCancelParams = match parse(id.clone(), params) {
        Ok(params) => params,
        Err(response) => return response,
    };
    let job_id = match job_id(&params.job_id) {
        Ok(job_id) => job_id,
        Err(error) => return response_error(id, error),
    };
    if let Err(error) = described(runtime, &job_id).await {
        return response_error(id, error);
    }
    match runtime.cancel_local_durable_runner(&job_id).await {
        Ok(true) => {
            return match projected(runtime, &job_id).await {
                Ok(job) => RpcResponse::success(id, JobsCancelResult { job }),
                Err(error) => response_error(id, error),
            };
        }
        Ok(false) => {}
        Err(error) => return RpcResponse::from_error(id, error),
    }
    let service = runtime.detached_job_service();
    match service.request_cancel(&job_id).await {
        Ok(_) => match projected(runtime, &job_id).await {
            Ok(job) => {
                if let Some(dispatcher) = callback_route
                    .map(|route| runtime.callback_tool_dispatcher_for_route(route, Vec::new()))
                {
                    let cancel_job_id = job_id.clone();
                    tokio::spawn(async move {
                        if let Err(error) = dispatcher.cancel_detached_job(&cancel_job_id).await {
                            tracing::warn!(%error, job_id = %cancel_job_id, "detached callback cancellation delivery failed");
                        }
                    });
                }
                RpcResponse::success(id, JobsCancelResult { job })
            }
            Err(error) => response_error(id, error),
        },
        Err(error) => response_error(id, error),
    }
}

pub async fn handle_monitor_start(
    id: Option<RpcId>,
    params: Option<&RawValue>,
    runtime: &Arc<SessionRuntime>,
) -> RpcResponse {
    let params: MonitorsStartParams = match parse(id.clone(), params) {
        Ok(params) => params,
        Err(response) => return response,
    };
    let session_id =
        match parse_session_id_for_runtime(id.clone(), &params.session_id, runtime.as_ref()) {
            Ok(session_id) => session_id,
            Err(response) => return response,
        };
    if params.timeout_secs == 0 {
        return RpcResponse::error(
            id,
            error::INVALID_PARAMS,
            "monitors/start timeout_secs must be greater than zero",
        );
    }
    if params.submission_key.trim().is_empty() {
        return RpcResponse::error(
            id,
            error::INVALID_PARAMS,
            "monitors/start submission_key must not be empty",
        );
    }
    let protocol = match params.protocol {
        MonitorOutputProtocol::FramedJsonl => {
            meerkat_tools::builtin::shell::MonitorOutputProtocol::FramedJsonl
        }
        MonitorOutputProtocol::Lines => meerkat_tools::builtin::shell::MonitorOutputProtocol::Lines,
    };
    let restart_class = match params.restart_class {
        JobRestartClass::Adoptable => {
            return RpcResponse::error(
                id,
                error::INVALID_PARAMS,
                "agent-authored script monitors cannot claim adoptable restart semantics",
            );
        }
        JobRestartClass::CheckpointResumable => meerkat::RestartClass::CheckpointResumable,
        JobRestartClass::Replayable => meerkat::RestartClass::Replayable,
        JobRestartClass::NonResumable => meerkat::RestartClass::NonResumable,
    };
    let delivery = match params.delivery {
        meerkat_contracts::JobDeliveryKind::Record => JobDeliveryKind::Record,
        meerkat_contracts::JobDeliveryKind::Notification => JobDeliveryKind::Notification,
        meerkat_contracts::JobDeliveryKind::Event { handling_mode } => JobDeliveryKind::Event {
            handling_mode: handling_mode.into(),
        },
    };
    let defaults = meerkat_tools::builtin::shell::MonitorProtocolLimits::default();
    let checked_usize =
        |name: &'static str, value: Option<u64>, default: usize| -> Result<usize, String> {
            match value {
                Some(value) => usize::try_from(value).map_err(|_| {
                    format!("monitors/start {name} exceeds this host's supported size")
                }),
                None => Ok(default),
            }
        };
    let limits = match (
        checked_usize(
            "max_line_bytes",
            params.max_line_bytes,
            defaults.max_line_bytes,
        ),
        checked_usize(
            "max_notifications_per_window",
            params.max_notifications_per_window,
            defaults.max_notifications_per_window,
        ),
        checked_usize(
            "max_retained_diagnostic_bytes",
            params.max_retained_diagnostic_bytes,
            defaults.max_retained_diagnostic_bytes,
        ),
    ) {
        (
            Ok(max_line_bytes),
            Ok(max_notifications_per_window),
            Ok(max_retained_diagnostic_bytes),
        ) => meerkat_tools::builtin::shell::MonitorProtocolLimits {
            max_line_bytes,
            max_notifications_per_window,
            notification_window_ms: params
                .notification_window_ms
                .unwrap_or(defaults.notification_window_ms),
            max_retained_diagnostic_bytes,
        },
        (Err(message), _, _) | (_, Err(message), _) | (_, _, Err(message)) => {
            return RpcResponse::error(id, error::INVALID_PARAMS, message);
        }
    };
    let manager = match runtime.monitor_job_manager_for_session(&session_id).await {
        Ok(manager) => manager,
        Err(error) => return RpcResponse::from_error(id, error),
    };
    let working_dir = params.working_dir.as_deref().map(Path::new);
    let options = meerkat_tools::builtin::shell::MonitorStartOptions {
        protocol,
        restart_class,
        limits,
        delivery,
    };
    let submitted = manager
        .spawn_monitor_for_call(
            &params.command,
            working_dir,
            params.timeout_secs,
            &params.submission_key,
            options,
        )
        .await;
    let submitted = match submitted {
        Ok(job_id) => job_id,
        Err(error) => {
            return RpcResponse::error(id, error::INVALID_PARAMS, error.to_string());
        }
    };
    let job_id = match job_id(submitted.as_ref()) {
        Ok(job_id) => job_id,
        Err(error) => return response_error(id, error),
    };
    match projected(runtime, &job_id).await {
        Ok(job) => RpcResponse::success(id, MonitorsStartResult { job }),
        Err(error) => response_error(id, error),
    }
}

pub async fn handle_get_progress(
    id: Option<RpcId>,
    params: Option<&RawValue>,
    runtime: &Arc<SessionRuntime>,
) -> RpcResponse {
    let params: JobsProgressParams = match parse(id.clone(), params) {
        Ok(params) => params,
        Err(response) => return response,
    };
    let job_id = match job_id(&params.job_id) {
        Ok(job_id) => job_id,
        Err(error) => return response_error(id, error),
    };
    match projected(runtime, &job_id).await {
        Ok(job) => RpcResponse::success(
            id,
            JobsProgressResult {
                job_id: job.job_id,
                phase: job.phase,
                progress: job.progress,
            },
        ),
        Err(error) => response_error(id, error),
    }
}

pub async fn handle_result(
    id: Option<RpcId>,
    params: Option<&RawValue>,
    runtime: &Arc<SessionRuntime>,
) -> RpcResponse {
    let params: JobsResultParams = match parse(id.clone(), params) {
        Ok(params) => params,
        Err(response) => return response,
    };
    let job_id = match job_id(&params.job_id) {
        Ok(job_id) => job_id,
        Err(error) => return response_error(id, error),
    };
    match projected(runtime, &job_id).await {
        Ok(job) => RpcResponse::success(
            id,
            JobsResultResult {
                job_id: job.job_id,
                phase: job.phase,
                result: job.terminal_result,
            },
        ),
        Err(error) => response_error(id, error),
    }
}

pub async fn handle_artifacts(
    id: Option<RpcId>,
    params: Option<&RawValue>,
    runtime: &Arc<SessionRuntime>,
) -> RpcResponse {
    let params: JobsArtifactsParams = match parse(id.clone(), params) {
        Ok(params) => params,
        Err(response) => return response,
    };
    let job_id = match job_id(&params.job_id) {
        Ok(job_id) => job_id,
        Err(error) => return response_error(id, error),
    };
    match described(runtime, &job_id).await {
        Ok(job) => {
            let artifacts = match job.terminal_result {
                Some(meerkat::JobTerminalResult::Succeeded {
                    result_ref: Some(reference),
                }) => vec![JobArtifactRef {
                    reference: reference.to_string(),
                }],
                Some(meerkat::JobTerminalResult::Failed {
                    detail_ref: Some(reference),
                    ..
                }) => vec![JobArtifactRef {
                    reference: reference.to_string(),
                }],
                _ => Vec::new(),
            };
            RpcResponse::success(
                id,
                JobsArtifactsResult {
                    job_id: job.job_id.to_string(),
                    artifacts,
                },
            )
        }
        Err(error) => response_error(id, error),
    }
}

pub async fn handle_retry(
    id: Option<RpcId>,
    params: Option<&RawValue>,
    runtime: &Arc<SessionRuntime>,
) -> RpcResponse {
    let callback_route = runtime.default_callback_route();
    handle_retry_on_route(id, params, runtime, callback_route.as_ref()).await
}

/// As [`handle_retry`], delivering any callback to the requesting connection's
/// route only.
pub async fn handle_retry_on_route(
    id: Option<RpcId>,
    params: Option<&RawValue>,
    runtime: &Arc<SessionRuntime>,
    callback_route: Option<&crate::callback_dispatcher::CallbackRoute>,
) -> RpcResponse {
    let params: JobsRetryParams = match parse(id.clone(), params) {
        Ok(params) => params,
        Err(response) => return response,
    };
    let job_id = match job_id(&params.job_id) {
        Ok(job_id) => job_id,
        Err(error) => return response_error(id, error),
    };
    let service = runtime.detached_job_service();
    if let Err(error) = described(runtime, &job_id).await {
        return response_error(id, error);
    }
    match service
        .schedule_retry(&job_id, params.retry_due_at_ms)
        .await
    {
        Ok(_) => match projected(runtime, &job_id).await {
            Ok(job) => {
                if let Some(dispatcher) = callback_route
                    .map(|route| runtime.callback_tool_dispatcher_for_route(route, Vec::new()))
                {
                    let retry_due_at_ms = params.retry_due_at_ms;
                    tokio::spawn(async move {
                        let now_ms = std::time::SystemTime::now()
                            .duration_since(std::time::UNIX_EPOCH)
                            .ok()
                            .and_then(|duration| u64::try_from(duration.as_millis()).ok())
                            .unwrap_or(retry_due_at_ms);
                        if retry_due_at_ms > now_ms {
                            tokio::time::sleep(std::time::Duration::from_millis(
                                retry_due_at_ms - now_ms,
                            ))
                            .await;
                        }
                        if let Err(error) = dispatcher.start_due_detached_jobs().await {
                            tracing::warn!(%error, "scheduled detached callback retry did not start");
                        }
                    });
                }
                RpcResponse::success(id, JobsRetryResult { job })
            }
            Err(error) => response_error(id, error),
        },
        Err(error) => response_error(id, error),
    }
}

pub async fn handle_health(id: Option<RpcId>, runtime: &Arc<SessionRuntime>) -> RpcResponse {
    let Some(realm_id) = runtime.realm_id() else {
        return RpcResponse::error(
            id,
            error::INTERNAL_ERROR,
            "jobs/health requires an active realm",
        );
    };
    let observed_at_ms = match std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH) {
        Ok(duration) => u64::try_from(duration.as_millis()).unwrap_or(u64::MAX),
        Err(error) => {
            return RpcResponse::error(
                id,
                error::INTERNAL_ERROR,
                format!("system clock is before the Unix epoch: {error}"),
            );
        }
    };
    match runtime
        .detached_job_service()
        .health_snapshot_for_realm(realm_id.as_str(), observed_at_ms, 10_000)
        .await
    {
        Ok(health) => {
            let runtime_backlog = match runtime.runtime_job_delivery_backlog().await {
                Ok(backlog) => backlog,
                Err(error) => {
                    return RpcResponse::error(id, error::INTERNAL_ERROR, error);
                }
            };
            let awaiting_members = match runtime.detached_job_awaiting_member_count().await {
                Ok(awaiting_members) => awaiting_members,
                Err(error) => {
                    return RpcResponse::from_error(id, error);
                }
            };
            RpcResponse::success(
                id,
                JobsHealthResult {
                    detached_jobs: job_health_summary(&health, runtime_backlog, awaiting_members),
                },
            )
        }
        Err(error) => response_error(id, error),
    }
}

/// The single fold from the two delivery sub-reads plus the job census onto
/// one published rung.
///
/// Both `runtime/health` and `jobs/health` route through here so there is one
/// owner of "what does this combination mean". The two backlogs stay separate
/// on the wire because merging them into one number loses which side is
/// wedged, but the RUNG folds worst-wins across them.
pub(crate) fn job_health_summary(
    health: &meerkat::JobHealthSnapshot,
    runtime_inbox_backlog: u64,
    awaiting_members: u64,
) -> JobHealthSummary {
    let inbox_reading = if runtime_inbox_backlog > 0 {
        meerkat::JobHealthReading::Degraded
    } else {
        meerkat::JobHealthReading::Ok
    };
    let status = match health.reading().worst(inbox_reading) {
        meerkat::JobHealthReading::Ok => JobHealthStatus::Ok,
        meerkat::JobHealthReading::Degraded => JobHealthStatus::Degraded,
        meerkat::JobHealthReading::Unreadable => JobHealthStatus::Unreadable,
    };
    JobHealthSummary {
        status,
        queued: health.queued,
        running: health.running,
        awaiting_members,
        stale_leases: health.stale_leases,
        needs_attention: health.needs_attention,
        pending_outbox_jobs: health.pending_outbox_jobs,
        runtime_inbox_backlog,
        coverage: match health.coverage {
            meerkat::JobHealthCoverage::Complete => meerkat_contracts::JobHealthCoverage::Complete,
            meerkat::JobHealthCoverage::Truncated { scanned, limit } => {
                meerkat_contracts::JobHealthCoverage::Truncated { scanned, limit }
            }
        },
    }
}

pub async fn handle_subscribe(
    id: Option<RpcId>,
    params: Option<&RawValue>,
    runtime: &Arc<SessionRuntime>,
) -> RpcResponse {
    let params: JobsSubscribeParams = match parse(id.clone(), params) {
        Ok(params) => params,
        Err(response) => return response,
    };
    let job_id = match job_id(&params.job_id) {
        Ok(job_id) => job_id,
        Err(error) => return response_error(id, error),
    };
    let session_id = match meerkat_core::SessionId::parse(&params.session_id) {
        Ok(session_id) => session_id,
        Err(error) => {
            return RpcResponse::error(id, error::INVALID_PARAMS, error.to_string());
        }
    };
    let delivery = match params.delivery {
        meerkat_contracts::JobDeliveryKind::Record => JobDeliveryKind::Record,
        meerkat_contracts::JobDeliveryKind::Notification => JobDeliveryKind::Notification,
        meerkat_contracts::JobDeliveryKind::Event { handling_mode } => JobDeliveryKind::Event {
            handling_mode: handling_mode.into(),
        },
    };
    let subscription_id = match JobSubscriptionId::new(params.subscription_id) {
        Ok(value) => value,
        Err(error) => return response_error(id, error),
    };
    let service = runtime.detached_job_service();
    if let Err(error) = described(runtime, &job_id).await {
        return response_error(id, error);
    }
    match service
        .subscribe(
            &job_id,
            JobSubscription::new(subscription_id, session_id, delivery),
        )
        .await
    {
        Ok(_) => match projected(runtime, &job_id).await {
            Ok(job) => RpcResponse::success(id, JobsSubscribeResult { job }),
            Err(error) => response_error(id, error),
        },
        Err(error) => response_error(id, error),
    }
}

pub async fn handle_unsubscribe(
    id: Option<RpcId>,
    params: Option<&RawValue>,
    runtime: &Arc<SessionRuntime>,
) -> RpcResponse {
    let params: JobsUnsubscribeParams = match parse(id.clone(), params) {
        Ok(params) => params,
        Err(response) => return response,
    };
    let job_id = match job_id(&params.job_id) {
        Ok(job_id) => job_id,
        Err(error) => return response_error(id, error),
    };
    let subscription_id = match JobSubscriptionId::new(params.subscription_id) {
        Ok(value) => value,
        Err(error) => return response_error(id, error),
    };
    let service = runtime.detached_job_service();
    if let Err(error) = described(runtime, &job_id).await {
        return response_error(id, error);
    }
    match service.unsubscribe(&job_id, &subscription_id).await {
        Ok(_) => match projected(runtime, &job_id).await {
            Ok(job) => RpcResponse::success(id, JobsUnsubscribeResult { job }),
            Err(error) => response_error(id, error),
        },
        Err(error) => response_error(id, error),
    }
}

macro_rules! host_mutation {
    ($name:ident, $params:ty, |$service:ident, $job_id:ident, $write:ident, $value:ident| $body:expr) => {
        pub async fn $name(
            id: Option<RpcId>,
            params: Option<&RawValue>,
            runtime: &Arc<SessionRuntime>,
        ) -> RpcResponse {
            let $value: $params = match parse(id.clone(), params) {
                Ok(params) => params,
                Err(response) => return response,
            };
            let ($job_id, $write) = match write_authority($value.authority.clone()) {
                Ok(authority) => authority,
                Err(error) => return response_error(id, error),
            };
            let $service = runtime.detached_job_service();
            if let Err(error) = described(runtime, &$job_id).await {
                return response_error(id, error);
            }
            let mutation: Result<_, DetachedJobError> = async { $body.await }.await;
            match mutation {
                Ok(_) => match projected(runtime, &$job_id).await {
                    // The job service signals the delivery owner on every
                    // commit that carries an outbox entry.
                    Ok(job) => RpcResponse::success(id, MetaJobMutationResult { job }),
                    Err(error) => response_error(id, error),
                },
                Err(error) => response_error(id, error),
            }
        }
    };
}

host_mutation!(
    handle_heartbeat,
    MetaJobHeartbeatParams,
    |service, job_id, write, value| service.renew_lease(
        &job_id,
        write,
        value.heartbeat_at_ms,
        value.lease_expires_at_ms
    )
);
host_mutation!(
    handle_progress,
    MetaJobProgressParams,
    |service, job_id, write, value| service.report_progress(
        &job_id,
        write,
        JobProgress::new(value.cursor, value.detail)?,
        value.observed_at_ms
    )
);
host_mutation!(
    handle_checkpoint,
    MetaJobCheckpointParams,
    |service, job_id, write, value| service.record_checkpoint(
        &job_id,
        write,
        CheckpointRef::new(value.checkpoint_ref)?,
        value.observed_at_ms
    )
);
host_mutation!(
    handle_complete,
    MetaJobCompleteParams,
    |service, job_id, write, value| service.complete_attempt(
        &job_id,
        write,
        value.completed_at_ms,
        value.result_ref.map(JobResultRef::new).transpose()?
    )
);
host_mutation!(
    handle_fail,
    MetaJobFailParams,
    |service, job_id, write, value| service.fail_attempt(
        &job_id,
        write,
        value.failed_at_ms,
        JobFailureCode::new(value.code)?,
        value.detail_ref.map(JobResultRef::new).transpose()?
    )
);
host_mutation!(
    handle_cancel_ack,
    MetaJobCancelAckParams,
    |service, job_id, write, value| service.acknowledge_cancel(
        &job_id,
        write,
        value.acknowledged_at_ms
    )
);

#[cfg(test)]
#[allow(clippy::expect_used)]
mod tests {
    use super::job_health_summary;
    use meerkat::{JobHealthCoverage, JobHealthSnapshot};
    use meerkat_contracts::JobHealthStatus;

    fn healthy() -> JobHealthSnapshot {
        JobHealthSnapshot {
            queued: 2,
            running: 1,
            ..JobHealthSnapshot::default()
        }
    }

    /// The one fold both `jobs/health` and `runtime/health` publish through,
    /// pinned arm by arm.
    ///
    /// Two independent sub-reads, one rung, and the rule that decides it:
    /// `Unreadable` outranks `Degraded` outranks `Ok`. The truncated arms are
    /// the ones that matter - a census that stopped at its window must not
    /// publish `degraded` either, because that asserts a specific wedge nobody
    /// observed. Expectations are literals rather than values re-derived from
    /// the function under test.
    #[test]
    fn the_two_delivery_reads_and_the_census_fold_worst_wins() {
        assert_eq!(
            job_health_summary(&healthy(), 0, 0).status,
            JobHealthStatus::Ok
        );
        assert_eq!(
            job_health_summary(&healthy(), 3, 0).status,
            JobHealthStatus::Degraded,
            "an undrained runtime inbox degrades on its own"
        );
        assert_eq!(
            job_health_summary(
                &JobHealthSnapshot {
                    pending_outbox_jobs: 1,
                    ..healthy()
                },
                0,
                0
            )
            .status,
            JobHealthStatus::Degraded,
            "an owed outbox delivery degrades on its own"
        );

        let truncated = JobHealthSnapshot {
            coverage: JobHealthCoverage::Truncated {
                scanned: 10,
                limit: 10,
            },
            ..healthy()
        };
        assert_eq!(
            job_health_summary(&truncated, 0, 0).status,
            JobHealthStatus::Unreadable,
            "a census that stopped at its window established nothing"
        );
        assert_eq!(
            job_health_summary(&truncated, 5, 0).status,
            JobHealthStatus::Unreadable,
            "unreadable outranks degraded: the unread rows may hold worse"
        );
    }

    /// The two backlogs reach the wire separately.
    ///
    /// Merging them into one number - which `jobs/health` used to do by
    /// summing - loses which side is wedged: work whose delivery was never
    /// handed to a runtime is a different fault from a delivery a runtime
    /// accepted and never drained.
    #[test]
    fn the_two_backlogs_are_reported_separately() {
        let summary = job_health_summary(
            &JobHealthSnapshot {
                pending_outbox_jobs: 4,
                ..healthy()
            },
            7,
            2,
        );
        assert_eq!(summary.pending_outbox_jobs, 4);
        assert_eq!(summary.runtime_inbox_backlog, 7);
        assert_eq!(summary.awaiting_members, 2);
        assert_eq!(
            summary.coverage,
            meerkat_contracts::JobHealthCoverage::Complete
        );
    }
}
