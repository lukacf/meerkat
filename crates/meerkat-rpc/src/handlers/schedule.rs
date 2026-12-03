//! `schedule/*` method handlers.

use std::sync::Arc;

use meerkat::{
    ScheduleDomainError, ScheduleId, ScheduleService, ScheduleStoreError,
    handle_schedule_tools_call, schedule_tools_list,
};
use meerkat_contracts::{
    ListSchedulesParams, ScheduleAnswer, ScheduleCreateParams, ScheduleIdParams,
    ScheduleListAnswer, ScheduleOccurrencesAnswer, ScheduleOccurrencesParams, ScheduleUpdateParams,
};
// `schedule/tools` + `schedule/call` request/response types are canonical
// contracts wire types (single source of truth, schema-emitted).
pub use meerkat_contracts::wire::{ScheduleToolCallParams, ScheduleToolsResult};
use serde_json::{Value, value::RawValue};

use super::{RpcResponseExt, parse_params};
use crate::error;
use crate::protocol::{RpcId, RpcResponse};
use crate::session_runtime::SessionRuntime;

fn parse_schedule_id(id: Option<RpcId>, raw: &str) -> Result<ScheduleId, Box<RpcResponse>> {
    ScheduleId::parse(raw).map_err(|error| {
        Box::new(RpcResponse::error(
            id,
            error::INVALID_PARAMS,
            format!("invalid schedule_id '{raw}': {error}"),
        ))
    })
}

fn map_schedule_error(id: Option<RpcId>, error: ScheduleDomainError) -> RpcResponse {
    match error {
        ScheduleDomainError::Store(ScheduleStoreError::ScheduleNotFound { .. }) => {
            RpcResponse::error(id, error::SCHEDULE_NOT_FOUND, "schedule not found")
        }
        // No schedule capability here: the backend lacks it, or the schedule
        // host that judged identity targets has stopped (as the schedule
        // tools report it).
        ScheduleDomainError::Store(ScheduleStoreError::UnsupportedBackend { .. })
        | ScheduleDomainError::DriverStopped => RpcResponse::error(
            id,
            meerkat_contracts::ErrorCode::CapabilityUnavailable.jsonrpc_code(),
            error.to_string(),
        ),
        ScheduleDomainError::InvalidSchedule(_)
        | ScheduleDomainError::InvalidTrigger(_)
        | ScheduleDomainError::InvalidCron(_) => {
            RpcResponse::error(id, error::INVALID_PARAMS, error.to_string())
        }
        other => RpcResponse::error(id, error::INTERNAL_ERROR, other.to_string()),
    }
}

fn schedule_service(runtime: &SessionRuntime) -> ScheduleService {
    runtime.schedule_service()
}

/// Refuse a target on a host runnable the host reserved for itself (the
/// wait runnable of a host that serves WorkGraph waits). The typed doors
/// are a caller's doors, as the schedule tools are: the service's own
/// create and update are the host's writes and ask nothing.
#[allow(clippy::result_large_err)]
fn refuse_reserved_host_runnable(
    id: &Option<RpcId>,
    service: &ScheduleService,
    target: &meerkat::TargetBinding,
) -> Result<(), RpcResponse> {
    service
        .refuse_reserved_host_runnable(target)
        .map_err(|refusal| {
            RpcResponse::error(id.clone(), error::INVALID_PARAMS, refusal.to_string())
        })
}

/// Whether `schedule_id` names a schedule the host keeps as its own
/// ([`ScheduleService::is_host_owned`]). The occurrence read asks it: of the
/// host's own schedule a caller reads what it reads of an id that names
/// nothing. Every schedule service keeps the WorkGraph wait host's carrier
/// as the host's own from its construction, so the list is never empty and
/// the schedule is read once.
async fn names_a_hosts_own_schedule(
    service: &ScheduleService,
    schedule_id: &ScheduleId,
) -> Result<bool, ScheduleDomainError> {
    if service.host_owned_runnables().is_empty() {
        return Ok(false);
    }
    match service.get(schedule_id).await {
        Ok(schedule) => Ok(service.is_host_owned(&schedule)),
        Err(ScheduleDomainError::Store(ScheduleStoreError::ScheduleNotFound { .. })) => Ok(false),
        Err(error) => Err(error),
    }
}

pub async fn handle_create(
    id: Option<RpcId>,
    params: Option<&RawValue>,
    runtime: Arc<SessionRuntime>,
) -> RpcResponse {
    // The released create request, with the definition members it does not
    // hold beside it: a caller that sends the request alone is read as before.
    let params: ScheduleCreateParams = match parse_params(params) {
        Ok(params) => params,
        Err(response) => return response.with_id(id),
    };
    let options = params.definition_options();

    if let Err(error) = runtime.ensure_schedule_host_started().await {
        return map_schedule_error(id, error);
    }
    let service = schedule_service(&runtime);
    if let Err(response) = refuse_reserved_host_runnable(&id, &service, &params.request.target) {
        return response;
    }

    match service.create_with_options(params.request, &options).await {
        Ok(schedule) => RpcResponse::success(id, ScheduleAnswer::written(&schedule)),
        Err(error) => map_schedule_error(id, error),
    }
}

pub async fn handle_get(
    id: Option<RpcId>,
    params: Option<&RawValue>,
    runtime: Arc<SessionRuntime>,
) -> RpcResponse {
    let params: ScheduleIdParams = match parse_params(params) {
        Ok(params) => params,
        Err(response) => return response.with_id(id),
    };
    let schedule_id = match parse_schedule_id(id.clone(), &params.schedule_id) {
        Ok(schedule_id) => schedule_id,
        Err(response) => return *response,
    };

    // A caller's door: the host's own schedule reads as an id that names
    // nothing.
    match schedule_service(&runtime)
        .get_at_callers_door(&schedule_id)
        .await
    {
        Ok(schedule) => RpcResponse::success(id, ScheduleAnswer::read(&schedule)),
        Err(error) => map_schedule_error(id, error),
    }
}

pub async fn handle_list(
    id: Option<RpcId>,
    params: Option<&RawValue>,
    runtime: Arc<SessionRuntime>,
) -> RpcResponse {
    let params: ListSchedulesParams = match params {
        Some(raw) => match serde_json::from_str(raw.get()) {
            Ok(params) => params,
            Err(error) => {
                return RpcResponse::error(
                    id,
                    error::INVALID_PARAMS,
                    format!("invalid params: {error}"),
                );
            }
        },
        None => ListSchedulesParams::default(),
    };

    let service = schedule_service(&runtime);
    match service.list().await {
        Ok(mut schedules) => {
            // The host's own schedules are never a caller's to list.
            schedules.retain(|schedule| !service.is_host_owned(schedule));
            if let Some(labels) = params.labels {
                schedules.retain(|schedule| {
                    labels
                        .iter()
                        .all(|(key, value)| schedule.config.labels.get(key) == Some(value))
                });
            }

            let offset = params.offset.unwrap_or(0);
            if offset > 0 {
                schedules = schedules.into_iter().skip(offset).collect();
            }
            if let Some(limit) = params.limit {
                schedules.truncate(limit);
            }

            RpcResponse::success(id, ScheduleListAnswer::from_domain(&schedules))
        }
        Err(error) => map_schedule_error(id, error),
    }
}

pub async fn handle_update(
    id: Option<RpcId>,
    params: Option<&RawValue>,
    runtime: Arc<SessionRuntime>,
) -> RpcResponse {
    let params: ScheduleUpdateParams = match parse_params(params) {
        Ok(params) => params,
        Err(response) => return response.with_id(id),
    };
    let schedule_id = match parse_schedule_id(id.clone(), &params.schedule_id) {
        Ok(schedule_id) => schedule_id,
        Err(response) => return *response,
    };

    if let Err(error) = runtime.ensure_schedule_host_started().await {
        return map_schedule_error(id, error);
    }
    let service = schedule_service(&runtime);
    if let Some(target) = &params.update.request.target
        && let Err(response) = refuse_reserved_host_runnable(&id, &service, target)
    {
        return response;
    }

    let options = params.update.definition_options();
    match service
        .update_with_options_at_callers_door(&schedule_id, params.update.request, &options)
        .await
    {
        Ok(schedule) => RpcResponse::success(id, ScheduleAnswer::written(&schedule)),
        Err(error) => map_schedule_error(id, error),
    }
}

pub async fn handle_pause(
    id: Option<RpcId>,
    params: Option<&RawValue>,
    runtime: Arc<SessionRuntime>,
) -> RpcResponse {
    let params: ScheduleIdParams = match parse_params(params) {
        Ok(params) => params,
        Err(response) => return response.with_id(id),
    };
    let schedule_id = match parse_schedule_id(id.clone(), &params.schedule_id) {
        Ok(schedule_id) => schedule_id,
        Err(response) => return *response,
    };

    if let Err(error) = runtime.ensure_schedule_host_started().await {
        return map_schedule_error(id, error);
    }

    let service = schedule_service(&runtime);
    // A caller's door: the host's own schedule is refused as an id that
    // names nothing, before anything is written.
    if let Err(error) = service.get_at_callers_door(&schedule_id).await {
        return map_schedule_error(id, error);
    }
    match service.pause(&schedule_id).await {
        Ok(schedule) => RpcResponse::success(id, ScheduleAnswer::written(&schedule)),
        Err(error) => map_schedule_error(id, error),
    }
}

pub async fn handle_resume(
    id: Option<RpcId>,
    params: Option<&RawValue>,
    runtime: Arc<SessionRuntime>,
) -> RpcResponse {
    let params: ScheduleIdParams = match parse_params(params) {
        Ok(params) => params,
        Err(response) => return response.with_id(id),
    };
    let schedule_id = match parse_schedule_id(id.clone(), &params.schedule_id) {
        Ok(schedule_id) => schedule_id,
        Err(response) => return *response,
    };

    if let Err(error) = runtime.ensure_schedule_host_started().await {
        return map_schedule_error(id, error);
    }

    let service = schedule_service(&runtime);
    // A caller's door: the host's own schedule is refused as an id that
    // names nothing, before anything is written.
    if let Err(error) = service.get_at_callers_door(&schedule_id).await {
        return map_schedule_error(id, error);
    }
    match service.resume(&schedule_id).await {
        Ok(schedule) => RpcResponse::success(id, ScheduleAnswer::written(&schedule)),
        Err(error) => map_schedule_error(id, error),
    }
}

pub async fn handle_delete(
    id: Option<RpcId>,
    params: Option<&RawValue>,
    runtime: Arc<SessionRuntime>,
) -> RpcResponse {
    let params: ScheduleIdParams = match parse_params(params) {
        Ok(params) => params,
        Err(response) => return response.with_id(id),
    };
    let schedule_id = match parse_schedule_id(id.clone(), &params.schedule_id) {
        Ok(schedule_id) => schedule_id,
        Err(response) => return *response,
    };

    let service = schedule_service(&runtime);
    // A caller's door: the host's own schedule is refused as an id that
    // names nothing, before anything is written.
    if let Err(error) = service.get_at_callers_door(&schedule_id).await {
        return map_schedule_error(id, error);
    }
    match service.delete(&schedule_id).await {
        Ok(schedule) => RpcResponse::success(id, ScheduleAnswer::written(&schedule)),
        Err(error) => map_schedule_error(id, error),
    }
}

pub async fn handle_occurrences(
    id: Option<RpcId>,
    params: Option<&RawValue>,
    runtime: Arc<SessionRuntime>,
) -> RpcResponse {
    let params: ScheduleOccurrencesParams = match parse_params(params) {
        Ok(params) => params,
        Err(response) => return response.with_id(id),
    };
    let schedule_id = match parse_schedule_id(id.clone(), &params.schedule_id) {
        Ok(schedule_id) => schedule_id,
        Err(response) => return *response,
    };

    let service = schedule_service(&runtime);
    match names_a_hosts_own_schedule(&service, &schedule_id).await {
        // Of the host's own schedule a caller reads what it reads of an id
        // that names nothing: no occurrence.
        Ok(true) => {
            return RpcResponse::success(id, ScheduleOccurrencesAnswer::from_domain(&[]));
        }
        Ok(false) => {}
        Err(error) => return map_schedule_error(id, error),
    }
    match service
        .list_occurrences_filtered(&schedule_id, params.include_terminal.unwrap_or(true))
        .await
    {
        Ok(occurrences) => {
            RpcResponse::success(id, ScheduleOccurrencesAnswer::from_domain(&occurrences))
        }
        Err(error) => map_schedule_error(id, error),
    }
}

pub async fn handle_tools(id: Option<RpcId>) -> RpcResponse {
    RpcResponse::success(
        id,
        ScheduleToolsResult {
            tools: schedule_tools_list(),
        },
    )
}

pub async fn handle_call(
    id: Option<RpcId>,
    params: Option<&RawValue>,
    runtime: Arc<SessionRuntime>,
) -> RpcResponse {
    let params: ScheduleToolCallParams = match parse_params(params) {
        Ok(params) => params,
        Err(response) => return response.with_id(id),
    };

    if let Err(error) = runtime.ensure_schedule_host_started().await {
        return map_schedule_error(id, error);
    }

    match handle_schedule_tools_call(&schedule_service(&runtime), &params.name, &params.arguments)
        .await
    {
        Ok(value) => RpcResponse::success(id, value),
        // The tool error keeps its typed data.
        Err(error) => RpcResponse::from_error(
            id,
            crate::protocol::RpcError {
                code: error.code,
                message: error.message,
                data: error.data,
            },
        ),
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    use chrono::{Duration, Utc};
    use meerkat::{
        AgentFactory, CreateScheduleRequest, MemoryScheduleStore, MemoryStore,
        OccurrenceFailureClass, OccurrencePhase, PersistenceBundle, SessionStore,
    };
    use meerkat_contracts::Schedule as WireSchedule;
    use meerkat_core::{Config, SessionId};
    use serde_json::json;
    use tempfile::TempDir;

    fn memory_blob_store() -> Arc<dyn meerkat_core::BlobStore> {
        Arc::new(meerkat_store::MemoryBlobStore::new())
    }

    fn missing_target_schedule_tool_args() -> Value {
        json!({
            "name": "missing-target",
            "description": "create a due schedule through the tool surface",
            "trigger": {
                "type": "once",
                "due_at_utc": (Utc::now() - Duration::seconds(1)).to_rfc3339(),
            },
            "target": {
                "target_kind": "session",
                "type": "exact_session",
                "session_id": SessionId::new(),
                "action": {
                    "type": "prompt",
                    "prompt": "scheduled hello"
                }
            },
            "missing_target_policy": "mark_misfired",
            "planning_horizon_days": 1,
            "planning_horizon_occurrences": 1
        })
    }

    fn missing_target_schedule_request() -> Result<CreateScheduleRequest, serde_json::Error> {
        serde_json::from_value(missing_target_schedule_tool_args())
    }

    /// A schedule due tomorrow whose prompt is `prompt`: a started schedule
    /// host fires nothing while a row reads it.
    fn future_prompt_schedule_request(
        prompt: &str,
    ) -> Result<CreateScheduleRequest, serde_json::Error> {
        let mut args = missing_target_schedule_tool_args();
        args["trigger"] = json!({
            "type": "once",
            "due_at_utc": (Utc::now() + Duration::days(1)).to_rfc3339(),
        });
        args["target"]["action"]["prompt"] = json!(prompt);
        serde_json::from_value(args)
    }

    fn test_runtime(temp: &TempDir) -> Arc<SessionRuntime> {
        let factory = AgentFactory::new(temp.path().join("sessions"));
        let store: Arc<dyn SessionStore> = Arc::new(MemoryStore::new());
        Arc::new(
            SessionRuntime::new(
                factory,
                Config::default(),
                10,
                PersistenceBundle::new_with_schedule_store(
                    store,
                    Arc::new(meerkat_runtime::InMemoryRuntimeStore::new()),
                    memory_blob_store(),
                    Arc::new(MemoryScheduleStore::new()),
                )
                .unwrap(),
                crate::router::NotificationSink::noop(),
            )
            .expect("compose the RPC session runtime"),
        )
    }

    async fn wait_for_missing_target_misfire(
        runtime: &Arc<SessionRuntime>,
        schedule_id: &ScheduleId,
    ) -> Option<meerkat::Occurrence> {
        for _ in 0..40 {
            let occurrences_result = runtime
                .schedule_service()
                .list_occurrences(schedule_id)
                .await;
            assert!(
                occurrences_result.is_ok(),
                "list occurrences: {occurrences_result:?}"
            );
            let Ok(occurrences) = occurrences_result else {
                return None;
            };
            if let Some(occurrence) = occurrences.into_iter().find(|occurrence| {
                occurrence.phase == OccurrencePhase::Misfired
                    && occurrence.failure_class == Some(OccurrenceFailureClass::TargetMissing)
            }) {
                return Some(occurrence);
            }
            tokio::time::sleep(std::time::Duration::from_millis(25)).await;
        }
        None
    }

    fn schedule_id_raw(
        schedule_id: &ScheduleId,
    ) -> Result<Box<serde_json::value::RawValue>, serde_json::Error> {
        serde_json::value::RawValue::from_string(
            json!({ "schedule_id": schedule_id.to_string() }).to_string(),
        )
    }

    fn schedule_list_raw(
        value: Value,
    ) -> Result<Box<serde_json::value::RawValue>, serde_json::Error> {
        serde_json::value::RawValue::from_string(value.to_string())
    }

    fn schedule_occurrences_raw(
        schedule_id: &ScheduleId,
        include_terminal: bool,
    ) -> Result<Box<serde_json::value::RawValue>, serde_json::Error> {
        serde_json::value::RawValue::from_string(
            json!({
                "schedule_id": schedule_id.to_string(),
                "include_terminal": include_terminal
            })
            .to_string(),
        )
    }

    #[tokio::test]
    async fn schedule_call_starts_host_and_services_due_schedule() {
        let temp_result = TempDir::new();
        assert!(temp_result.is_ok(), "temp dir: {temp_result:?}");
        let Ok(temp) = temp_result else {
            return;
        };
        let runtime = test_runtime(&temp);
        let serialized_result = serde_json::to_string(&json!({
            "name": "meerkat_schedule_create",
            "arguments": missing_target_schedule_tool_args(),
        }));
        assert!(
            serialized_result.is_ok(),
            "serialize params: {serialized_result:?}"
        );
        let Ok(serialized) = serialized_result else {
            return;
        };
        let params_result = serde_json::value::RawValue::from_string(serialized);
        assert!(params_result.is_ok(), "raw value: {params_result:?}");
        let Ok(params) = params_result else {
            return;
        };

        let response =
            handle_call(Some(RpcId::Num(1)), Some(params.as_ref()), runtime.clone()).await;
        assert!(
            response.error.is_none(),
            "schedule/call should succeed: {:?}",
            response.error
        );

        assert!(
            response.result.is_some(),
            "schedule/call result should exist"
        );
        let Some(result) = response.result.as_ref() else {
            return;
        };
        let created_result: Result<Value, _> = serde_json::from_str(result.get());
        assert!(
            created_result.is_ok(),
            "valid JSON result: {created_result:?}"
        );
        let Ok(created) = created_result else {
            return;
        };
        let schedule_id_str = created["schedule_id"].as_str();
        assert!(
            schedule_id_str.is_some(),
            "schedule_id should be returned: {created:?}"
        );
        let Some(schedule_id_str) = schedule_id_str else {
            return;
        };
        let schedule_id_result = ScheduleId::parse(schedule_id_str);
        assert!(
            schedule_id_result.is_ok(),
            "valid schedule id: {schedule_id_result:?}"
        );
        let Ok(schedule_id) = schedule_id_result else {
            return;
        };

        let occurrence = wait_for_missing_target_misfire(&runtime, &schedule_id).await;
        assert!(
            occurrence.is_some(),
            "schedule/call should start the host and service due work"
        );
        let Some(occurrence) = occurrence else {
            return;
        };
        assert_eq!(occurrence.phase, OccurrencePhase::Misfired);
    }

    /// `schedule/call` answers a write as released: a call that names no
    /// `answer` gets the whole schedule, equal to the public wire schedule.
    /// Asked with `answer: "receipt"` it answers the short receipt of the
    /// write, whose shared members hold the schedule's values.
    #[tokio::test]
    async fn schedule_call_answers_the_whole_schedule_unless_it_asks_for_the_receipt() {
        let temp = TempDir::new().expect("temp dir");
        let runtime = test_runtime(&temp);
        let call = |name: &'static str, arguments: Value| {
            let runtime = runtime.clone();
            async move {
                let params = serde_json::value::RawValue::from_string(
                    json!({ "name": name, "arguments": arguments }).to_string(),
                )
                .expect("params");
                let response =
                    handle_call(Some(RpcId::Num(1)), Some(params.as_ref()), runtime).await;
                assert!(
                    response.error.is_none(),
                    "schedule/call {name}: {:?}",
                    response.error
                );
                let result = response.result.as_ref().expect("schedule/call result");
                serde_json::from_str::<Value>(result.get()).expect("schedule/call JSON")
            }
        };
        let whole = |runtime: Arc<SessionRuntime>, schedule_id: ScheduleId| async move {
            let stored = schedule_service(&runtime)
                .get(&schedule_id)
                .await
                .expect("stored schedule");
            serde_json::to_value(meerkat_contracts::wire::Schedule::from(&stored))
                .expect("public wire schedule")
        };

        let mut args = missing_target_schedule_tool_args();
        args["trigger"] = json!({
            "type": "once",
            "due_at_utc": (Utc::now() + Duration::days(1)).to_rfc3339(),
        });
        let created = call("meerkat_schedule_create", args).await;
        let schedule_id = ScheduleId::parse(
            created["schedule_id"]
                .as_str()
                .expect("the created schedule's id"),
        )
        .expect("valid schedule id");
        assert_eq!(
            created,
            whole(runtime.clone(), schedule_id.clone()).await,
            "a call that names no answer is answered the whole schedule, as released"
        );

        let paused = call(
            "meerkat_schedule_pause",
            json!({ "schedule_id": schedule_id.to_string(), "answer": "receipt" }),
        )
        .await;
        let mut members: Vec<&str> = paused
            .as_object()
            .expect("the receipt is an object")
            .keys()
            .map(String::as_str)
            .collect();
        members.sort_unstable();
        assert_eq!(
            members,
            [
                "changed",
                "next_occurrence_ordinal",
                "phase",
                "revision",
                "schedule_id"
            ],
            "asked for the receipt, schedule/call answers it: {paused}"
        );
        assert_eq!(paused["changed"]["kind"], "paused");
        let schedule = whole(runtime.clone(), schedule_id).await;
        for shared in [
            "schedule_id",
            "phase",
            "revision",
            "next_occurrence_ordinal",
        ] {
            assert_eq!(
                paused[shared], schedule[shared],
                "the receipt's {shared} is the schedule's"
            );
        }
    }

    #[tokio::test]
    async fn schedule_get_unknown_id_returns_schedule_not_found_code() {
        let temp_result = TempDir::new();
        assert!(temp_result.is_ok(), "temp dir: {temp_result:?}");
        let Ok(temp) = temp_result else {
            return;
        };
        let runtime = test_runtime(&temp);
        let raw_result = schedule_id_raw(&ScheduleId::new());
        assert!(raw_result.is_ok(), "raw value: {raw_result:?}");
        let Ok(raw) = raw_result else {
            return;
        };

        let response = handle_get(Some(RpcId::Num(1)), Some(raw.as_ref()), runtime.clone()).await;
        assert!(response.error.is_some(), "unknown schedule should error");
        let Some(error) = response.error else {
            return;
        };
        assert_eq!(error.code, crate::error::SCHEDULE_NOT_FOUND);
    }

    /// A runtime shutdown that lands after a handler's host start leaves no
    /// live schedule host to judge identity targets: the create reaches the
    /// wire as capability unavailable, as through the schedule tools.
    #[tokio::test]
    async fn schedule_create_after_its_host_stopped_is_capability_unavailable() {
        let temp = TempDir::new().expect("temp dir");
        let runtime = test_runtime(&temp);
        runtime
            .ensure_schedule_host_started()
            .await
            .expect("start the schedule host");
        runtime.shutdown().await;
        let request: CreateScheduleRequest = serde_json::from_value(json!({
            "name": "after-shutdown",
            "trigger": {
                "type": "once",
                "due_at_utc": (Utc::now() + Duration::days(1)).to_rfc3339(),
            },
            "target": {
                "target_kind": "identity",
                "type": "resumable_identity",
                "identity": "domain:ops",
                "action": { "type": "prompt", "prompt": "check in" }
            },
            "missing_target_policy": "mark_misfired",
            "planning_horizon_days": 1,
            "planning_horizon_occurrences": 1
        }))
        .expect("identity schedule request");

        let error = schedule_service(&runtime)
            .create(request)
            .await
            .expect_err("no stopped host judges an identity target");
        let response = map_schedule_error(Some(RpcId::Num(1)), error);
        let error = response.error.expect("the create is refused");
        assert_eq!(
            error.code,
            meerkat_contracts::ErrorCode::CapabilityUnavailable.jsonrpc_code()
        );
    }

    /// `schedule/create` and `schedule/update` refuse a `reasoning_effort`
    /// member written directly in a `create` spec or on a prompt action as
    /// invalid params, with a text that names the member: a refused create
    /// stores nothing, and a refused update leaves the schedule as it was.
    /// The same request with another unknown member in those places is taken
    /// as before. The SDK helpers send a request's target as it is given, so
    /// this is what they answer too.
    #[tokio::test]
    async fn schedule_create_and_update_refuse_a_direct_reasoning_effort_member() {
        let temp = TempDir::new().expect("temp dir");
        let runtime = test_runtime(&temp);
        let raw = |value: Value| {
            serde_json::value::RawValue::from_string(value.to_string()).expect("raw params")
        };
        let target = |create_extra: Option<(&str, Value)>, action_extra: Option<(&str, Value)>| {
            let mut target = json!({
                "target_kind": "session",
                "type": "materialize_on_demand_session",
                "create": {"model": "claude-sonnet-4-6"},
                "action": {"type": "prompt", "prompt": "Check."}
            });
            if let Some((key, value)) = create_extra {
                target["create"][key] = value;
            }
            if let Some((key, value)) = action_extra {
                target["action"][key] = value;
            }
            target
        };
        let create_request = |target: Value| {
            json!({
                "name": "nightly",
                "trigger": {
                    "type": "once",
                    "due_at_utc": (Utc::now() + Duration::days(1)).to_rfc3339(),
                },
                "target": target,
                "planning_horizon_days": 1,
                "planning_horizon_occurrences": 1
            })
        };
        let refused_targets = [
            (
                target(Some(("reasoning_effort", json!("high"))), None),
                "not accepted in a schedule's session settings",
            ),
            (
                target(None, Some(("reasoning_effort", json!("high")))),
                "not accepted on a schedule's prompt action",
            ),
        ];
        let assert_refused = |response: RpcResponse, sentence: &str| {
            let refusal = response.error.expect("the request is refused");
            assert_eq!(refusal.code, crate::error::INVALID_PARAMS, "{refusal:?}");
            assert!(
                refusal.message.contains("reasoning_effort") && refusal.message.contains(sentence),
                "{refusal:?}"
            );
        };

        for (refused, sentence) in &refused_targets {
            let params = raw(create_request(refused.clone()));
            let response =
                handle_create(Some(RpcId::Num(1)), Some(params.as_ref()), runtime.clone()).await;
            assert_refused(response, sentence);
        }
        assert!(
            schedule_service(&runtime)
                .list()
                .await
                .expect("list schedules")
                .is_empty(),
            "nothing is stored"
        );

        let mut accepted = missing_target_schedule_tool_args();
        accepted["trigger"] = json!({
            "type": "once",
            "due_at_utc": (Utc::now() + Duration::days(1)).to_rfc3339(),
        });
        accepted["target"]["action"]["colour"] = json!("blue");
        let params = raw(accepted);
        let response =
            handle_create(Some(RpcId::Num(2)), Some(params.as_ref()), runtime.clone()).await;
        assert!(
            response.error.is_none(),
            "another unknown member is taken as before: {:?}",
            response.error
        );
        let stored = schedule_service(&runtime)
            .list()
            .await
            .expect("list schedules");
        assert_eq!(stored.len(), 1);
        let before = serde_json::to_value(WireSchedule::from(&stored[0])).expect("wire schedule");
        assert!(!before.to_string().contains("colour"), "{before}");

        for (refused, sentence) in &refused_targets {
            let params = raw(json!({
                "schedule_id": stored[0].schedule_id.to_string(),
                "target": refused,
            }));
            let response =
                handle_update(Some(RpcId::Num(3)), Some(params.as_ref()), runtime.clone()).await;
            assert_refused(response, sentence);
        }
        let after = schedule_service(&runtime)
            .get(&stored[0].schedule_id)
            .await
            .expect("stored schedule");
        assert_eq!(
            serde_json::to_value(WireSchedule::from(&after)).expect("wire schedule"),
            before,
            "a refused update changes nothing"
        );
    }

    #[tokio::test]
    async fn schedule_pause_and_resume_round_trip() {
        let temp_result = TempDir::new();
        assert!(temp_result.is_ok(), "temp dir: {temp_result:?}");
        let Ok(temp) = temp_result else {
            return;
        };
        let runtime = test_runtime(&temp);
        let request_result = missing_target_schedule_request();
        assert!(
            request_result.is_ok(),
            "valid schedule request: {request_result:?}"
        );
        let Ok(request) = request_result else {
            return;
        };
        let schedule_result = runtime.schedule_service().create(request).await;
        assert!(
            schedule_result.is_ok(),
            "create schedule: {schedule_result:?}"
        );
        let Ok(schedule) = schedule_result else {
            return;
        };
        let raw_result = schedule_id_raw(&schedule.schedule_id);
        assert!(raw_result.is_ok(), "raw value: {raw_result:?}");
        let Ok(raw) = raw_result else {
            return;
        };

        let paused_response =
            handle_pause(Some(RpcId::Num(1)), Some(raw.as_ref()), runtime.clone()).await;
        assert!(
            paused_response.error.is_none(),
            "pause should succeed: {:?}",
            paused_response.error
        );
        let paused_result = runtime.schedule_service().get(&schedule.schedule_id).await;
        assert!(paused_result.is_ok(), "paused schedule: {paused_result:?}");
        let Ok(paused) = paused_result else {
            return;
        };
        assert_eq!(paused.phase, meerkat::SchedulePhase::Paused);

        let raw_result = schedule_id_raw(&schedule.schedule_id);
        assert!(raw_result.is_ok(), "raw value: {raw_result:?}");
        let Ok(raw) = raw_result else {
            return;
        };
        let resumed_response =
            handle_resume(Some(RpcId::Num(1)), Some(raw.as_ref()), runtime.clone()).await;
        assert!(
            resumed_response.error.is_none(),
            "resume should succeed: {:?}",
            resumed_response.error
        );
        let resumed_result = runtime.schedule_service().get(&schedule.schedule_id).await;
        assert!(
            resumed_result.is_ok(),
            "resumed schedule: {resumed_result:?}"
        );
        let Ok(resumed) = resumed_result else {
            return;
        };
        assert_eq!(resumed.phase, meerkat::SchedulePhase::Active);
    }

    #[tokio::test]
    async fn schedule_list_supports_label_filter_and_pagination() {
        let temp_result = TempDir::new();
        assert!(temp_result.is_ok(), "temp dir: {temp_result:?}");
        let Ok(temp) = temp_result else {
            return;
        };
        let runtime = test_runtime(&temp);

        let prod_result = missing_target_schedule_request();
        assert!(prod_result.is_ok(), "valid schedule: {prod_result:?}");
        let Ok(mut prod) = prod_result else {
            return;
        };
        prod.name = Some("prod".to_string());
        prod.labels.insert("env".to_string(), "prod".to_string());
        let create_prod_result = runtime.schedule_service().create(prod).await;
        assert!(
            create_prod_result.is_ok(),
            "create prod schedule: {create_prod_result:?}"
        );

        let dev_result = missing_target_schedule_request();
        assert!(dev_result.is_ok(), "valid schedule: {dev_result:?}");
        let Ok(mut dev) = dev_result else {
            return;
        };
        dev.name = Some("dev".to_string());
        dev.labels.insert("env".to_string(), "dev".to_string());
        let create_dev_result = runtime.schedule_service().create(dev).await;
        assert!(
            create_dev_result.is_ok(),
            "create dev schedule: {create_dev_result:?}"
        );

        let raw_result = schedule_list_raw(json!({
            "labels": { "env": "prod" },
            "limit": 1,
            "offset": 0
        }));
        assert!(raw_result.is_ok(), "raw list params: {raw_result:?}");
        let Ok(raw) = raw_result else {
            return;
        };

        let response = handle_list(Some(RpcId::Num(1)), Some(raw.as_ref()), runtime.clone()).await;
        assert!(response.error.is_none(), "schedule/list should succeed");
        assert!(
            response.result.is_some(),
            "schedule/list result should exist"
        );
        let Some(result) = response.result else {
            return;
        };
        let value_result: Result<Value, _> = serde_json::from_str(result.get());
        assert!(value_result.is_ok(), "valid json: {value_result:?}");
        let Ok(value) = value_result else {
            return;
        };
        let schedules_opt = value["schedules"].as_array();
        assert!(schedules_opt.is_some(), "schedules array should exist");
        let Some(schedules) = schedules_opt else {
            return;
        };
        assert_eq!(schedules.len(), 1);
        assert_eq!(schedules[0]["name"], "prod");
        assert!(schedules[0].get("config").is_none());
        assert!(schedules[0].get("machine_state").is_none());
        assert!(schedules[0]["planning_horizon_days"].is_u64());
        assert!(schedules[0]["planning_horizon_occurrences"].is_u64());
        assert!(schedules[0]["created_at_utc"].is_string());
        assert!(schedules[0]["updated_at_utc"].is_string());
    }

    /// `schedule/list` is a host contract, not the model's tool reply: it
    /// lists every schedule, unpaged, each the whole public wire schedule
    /// (its full target and action, its policies and planning state), and
    /// never machine state. Control row: the schedule tools' bounded
    /// summaries and pages do not move it.
    #[tokio::test]
    async fn schedule_list_rpc_contract_keeps_every_full_public_schedule() {
        let temp = TempDir::new().expect("temp dir");
        let runtime = test_runtime(&temp);
        let prompt = "full rpc listing body ".repeat(200);
        let mut created = Vec::new();
        for _ in 0..55 {
            let request = future_prompt_schedule_request(&prompt).expect("valid schedule request");
            let schedule = runtime
                .schedule_service()
                .create(request)
                .await
                .expect("create schedule");
            created.push(schedule.schedule_id);
        }

        let raw = schedule_list_raw(json!({})).expect("raw list params");
        let response = handle_list(Some(RpcId::Num(1)), Some(raw.as_ref()), runtime.clone()).await;
        assert!(
            response.error.is_none(),
            "schedule/list should succeed: {:?}",
            response.error
        );
        let result = response.result.expect("schedule/list result");
        let value: Value = serde_json::from_str(result.get()).expect("valid json");
        assert!(
            value.get("page").is_none(),
            "the RPC listing has no tool page: {value}"
        );
        let listed = value["schedules"].as_array().expect("schedules array");
        assert_eq!(listed.len(), 55, "every schedule, unpaged");
        for schedule_id in &created {
            let stored = runtime
                .schedule_service()
                .get(schedule_id)
                .await
                .expect("stored schedule");
            let expected =
                serde_json::to_value(WireSchedule::from(&stored)).expect("public wire schedule");
            let row = listed
                .iter()
                .find(|row| row["schedule_id"] == expected["schedule_id"])
                .expect("every created schedule is listed");
            assert_eq!(row, &expected, "the whole public wire schedule");
            assert_eq!(row["target"]["action"]["prompt"], json!(prompt));
            assert!(row.get("machine_state").is_none(), "{row}");
        }
    }

    /// `schedule/create` and `schedule/update` take a schedule's expiry and
    /// its overdue choice beside the released request, the schedule holds
    /// them, and the answers show them beside the released projection. An
    /// expiry that has passed ends the schedule and a read answers the end.
    /// A released request alone is read and answered as before.
    #[tokio::test]
    async fn schedule_create_and_update_carry_the_expiry_and_the_overdue_choice() {
        let temp = TempDir::new().expect("temp dir");
        let runtime = test_runtime(&temp);
        let raw = |value: Value| {
            serde_json::value::RawValue::from_string(value.to_string()).expect("raw params")
        };
        let answer = |response: RpcResponse| -> Value {
            assert!(response.error.is_none(), "{:?}", response.error);
            serde_json::from_str(response.result.expect("a result").get()).expect("valid json")
        };

        // A released request alone: the released answer.
        let mut released = missing_target_schedule_tool_args();
        released["trigger"] = json!({
            "type": "once",
            "due_at_utc": (Utc::now() + Duration::days(1)).to_rfc3339(),
        });
        let params = raw(released.clone());
        let plain = answer(
            handle_create(Some(RpcId::Num(1)), Some(params.as_ref()), runtime.clone()).await,
        );
        let plain_id = ScheduleId::parse(plain["schedule_id"].as_str().expect("an id"))
            .expect("a schedule id");
        let stored = runtime
            .schedule_service()
            .get(&plain_id)
            .await
            .expect("stored schedule");
        assert_eq!(
            plain,
            serde_json::to_value(WireSchedule::from(&stored)).expect("public wire schedule"),
            "a schedule without the new facts is answered as the released projection"
        );

        // The members beside the released request.
        let expires_at_utc = (Utc::now() + Duration::days(2)).to_rfc3339();
        let mut with_members = released;
        with_members["misfire_policy"] =
            json!({ "type": "catch_up_within", "window_seconds": 600 });
        with_members["expires_at_utc"] = json!(expires_at_utc);
        with_members["overdue"] = json!("latest_only");
        let params = raw(with_members);
        let created = answer(
            handle_create(Some(RpcId::Num(2)), Some(params.as_ref()), runtime.clone()).await,
        );
        assert_eq!(created["overdue"], json!("latest_only"));
        assert_eq!(
            created["misfire_policy"],
            json!({ "type": "catch_up_within", "window_seconds": 600 }),
            "the policy is the released object: the choice is beside it"
        );
        let schedule_id = ScheduleId::parse(created["schedule_id"].as_str().expect("an id"))
            .expect("a schedule id");
        let stored = runtime
            .schedule_service()
            .get(&schedule_id)
            .await
            .expect("stored schedule");
        assert_eq!(created["expires_at_utc"], json!(stored.expires_at_utc()));
        assert!(stored.expires_at_utc().is_some());

        let params = schedule_id_raw(&schedule_id).expect("raw id params");
        let read =
            answer(handle_get(Some(RpcId::Num(3)), Some(params.as_ref()), runtime.clone()).await);
        assert_eq!(read, created, "a read of a schedule that has not ended");

        // An update that leaves the members out keeps them; `null` removes
        // the expiry.
        let params = raw(json!({ "schedule_id": schedule_id.to_string(), "name": "renamed" }));
        let kept = answer(
            handle_update(Some(RpcId::Num(4)), Some(params.as_ref()), runtime.clone()).await,
        );
        assert_eq!(kept["expires_at_utc"], created["expires_at_utc"]);
        assert_eq!(kept["overdue"], json!("latest_only"));
        let params = raw(json!({ "schedule_id": schedule_id.to_string(), "expires_at_utc": null }));
        let cleared = answer(
            handle_update(Some(RpcId::Num(5)), Some(params.as_ref()), runtime.clone()).await,
        );
        assert!(cleared.get("expires_at_utc").is_none(), "{cleared}");
        assert_eq!(cleared["overdue"], json!("latest_only"));

        // The newest only beside the skip policy is refused as invalid params.
        let params = raw(json!({
            "schedule_id": schedule_id.to_string(),
            "misfire_policy": { "type": "skip" },
            "overdue": "latest_only",
        }));
        let refused =
            handle_update(Some(RpcId::Num(6)), Some(params.as_ref()), runtime.clone()).await;
        let refusal = refused.error.expect("the update is refused");
        assert_eq!(refusal.code, error::INVALID_PARAMS);
        assert!(
            refusal
                .message
                .contains("overdue latest_only applies only beside the catch_up_within"),
            "{}",
            refusal.message
        );

        // An expiry that has passed: the schedule holds it, the answer
        // shows it, the planner's next look at the schedule records its
        // end, and a read answers the end.
        let passed_utc = (Utc::now() - Duration::seconds(1)).to_rfc3339();
        let params = raw(json!({
            "schedule_id": schedule_id.to_string(),
            "expires_at_utc": passed_utc,
        }));
        let expired = answer(
            handle_update(Some(RpcId::Num(7)), Some(params.as_ref()), runtime.clone()).await,
        );
        let held = runtime
            .schedule_service()
            .get(&schedule_id)
            .await
            .expect("stored schedule");
        assert!(
            held.expires_at_utc()
                .is_some_and(|expiry| expiry < Utc::now()),
            "the schedule holds the expiry that was sent"
        );
        assert_eq!(expired["expires_at_utc"], json!(held.expires_at_utc()));
        let _planned = runtime
            .schedule_service()
            .refill_horizon(&schedule_id)
            .await
            .expect("the schedule is looked at again");
        let params = schedule_id_raw(&schedule_id).expect("raw id params");
        let ended =
            answer(handle_get(Some(RpcId::Num(8)), Some(params.as_ref()), runtime.clone()).await);
        assert_eq!(ended["ended"]["reason"], json!("expired"), "{ended}");
        assert!(ended["ended"]["at_utc"].is_string(), "{ended}");
        assert_eq!(ended["expires_at_utc"], expired["expires_at_utc"]);
    }

    #[tokio::test]
    async fn schedule_occurrences_honors_include_terminal_flag() {
        let temp_result = TempDir::new();
        assert!(temp_result.is_ok(), "temp dir: {temp_result:?}");
        let Ok(temp) = temp_result else {
            return;
        };
        let runtime = test_runtime(&temp);
        let request_result = missing_target_schedule_request();
        assert!(
            request_result.is_ok(),
            "valid schedule request: {request_result:?}"
        );
        let Ok(request) = request_result else {
            return;
        };
        let schedule_result = runtime.schedule_service().create(request).await;
        assert!(
            schedule_result.is_ok(),
            "create schedule: {schedule_result:?}"
        );
        let Ok(schedule) = schedule_result else {
            return;
        };
        let start_host_result = runtime.ensure_schedule_host_started().await;
        assert!(
            start_host_result.is_ok(),
            "start schedule host: {start_host_result:?}"
        );

        let occurrence = wait_for_missing_target_misfire(&runtime, &schedule.schedule_id).await;
        assert!(
            occurrence.is_some(),
            "expected terminal occurrence to be created"
        );

        let exclude_raw_result = schedule_occurrences_raw(&schedule.schedule_id, false);
        assert!(
            exclude_raw_result.is_ok(),
            "occurrence params: {exclude_raw_result:?}"
        );
        let Ok(exclude_raw) = exclude_raw_result else {
            return;
        };
        let exclude_response = handle_occurrences(
            Some(RpcId::Num(1)),
            Some(exclude_raw.as_ref()),
            runtime.clone(),
        )
        .await;
        assert!(
            exclude_response.error.is_none(),
            "schedule/occurrences exclude-terminal should succeed"
        );
        assert!(
            exclude_response.result.is_some(),
            "exclude result should exist"
        );
        let Some(exclude_result) = exclude_response.result else {
            return;
        };
        let exclude_value_result: Result<Value, _> = serde_json::from_str(exclude_result.get());
        assert!(
            exclude_value_result.is_ok(),
            "valid exclude json: {exclude_value_result:?}"
        );
        let Ok(exclude_value) = exclude_value_result else {
            return;
        };
        let exclude_occurrences = exclude_value["occurrences"].as_array();
        assert!(
            exclude_occurrences.is_some(),
            "exclude occurrences array should exist"
        );
        let Some(exclude_occurrences) = exclude_occurrences else {
            return;
        };
        assert_eq!(exclude_occurrences.len(), 0);

        let include_raw_result = schedule_occurrences_raw(&schedule.schedule_id, true);
        assert!(
            include_raw_result.is_ok(),
            "occurrence params: {include_raw_result:?}"
        );
        let Ok(include_raw) = include_raw_result else {
            return;
        };
        let include_response =
            handle_occurrences(Some(RpcId::Num(1)), Some(include_raw.as_ref()), runtime).await;
        assert!(
            include_response.error.is_none(),
            "schedule/occurrences include-terminal should succeed"
        );
        assert!(
            include_response.result.is_some(),
            "include result should exist"
        );
        let Some(include_result) = include_response.result else {
            return;
        };
        let include_value_result: Result<Value, _> = serde_json::from_str(include_result.get());
        assert!(
            include_value_result.is_ok(),
            "valid include json: {include_value_result:?}"
        );
        let Ok(include_value) = include_value_result else {
            return;
        };
        let include_occurrences = include_value["occurrences"].as_array();
        assert!(
            include_occurrences.is_some(),
            "include occurrences array should exist"
        );
        let Some(include_occurrences) = include_occurrences else {
            return;
        };
        assert_eq!(include_occurrences.len(), 1);
    }

    #[tokio::test]
    async fn schedule_delete_marks_schedule_deleted() {
        let temp_result = TempDir::new();
        assert!(temp_result.is_ok(), "temp dir: {temp_result:?}");
        let Ok(temp) = temp_result else {
            return;
        };
        let runtime = test_runtime(&temp);
        let request_result = missing_target_schedule_request();
        assert!(
            request_result.is_ok(),
            "valid schedule request: {request_result:?}"
        );
        let Ok(request) = request_result else {
            return;
        };
        let schedule_result = runtime.schedule_service().create(request).await;
        assert!(
            schedule_result.is_ok(),
            "create schedule: {schedule_result:?}"
        );
        let Ok(schedule) = schedule_result else {
            return;
        };
        let raw_result = schedule_id_raw(&schedule.schedule_id);
        assert!(raw_result.is_ok(), "raw value: {raw_result:?}");
        let Ok(raw) = raw_result else {
            return;
        };

        let response =
            handle_delete(Some(RpcId::Num(1)), Some(raw.as_ref()), runtime.clone()).await;
        assert!(
            response.error.is_none(),
            "delete should succeed: {:?}",
            response.error
        );

        let deleted_result = runtime.schedule_service().get(&schedule.schedule_id).await;
        assert!(
            deleted_result.is_ok(),
            "deleted schedule: {deleted_result:?}"
        );
        let Ok(deleted) = deleted_result else {
            return;
        };
        assert_eq!(deleted.phase, meerkat::SchedulePhase::Deleted);
        assert!(
            deleted.revision > schedule.revision,
            "delete should advance revision"
        );
    }
}
