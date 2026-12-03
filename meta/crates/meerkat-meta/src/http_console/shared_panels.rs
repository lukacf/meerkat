//! Read-only inspection of the native stores registered with a shared console.
//! Runtime selection is explicit when more than one repository is present.
use super::*;
use crate::console_aggregator::ConsolePanelRuntime;

#[derive(serde::Serialize)]
pub(super) struct PanelRuntimeDescriptor<'a> {
    key: &'a str,
    label: String,
    namespace: &'a str,
    memory: bool,
    workgraph: bool,
}

pub(super) fn descriptor(runtime: &ConsolePanelRuntime) -> PanelRuntimeDescriptor<'_> {
    PanelRuntimeDescriptor {
        key: &runtime.key,
        label: runtime.runtime.handle().mob_id().to_string(),
        namespace: &runtime.namespace,
        memory: runtime.memory.is_some(),
        workgraph: runtime.runtime.workgraph_service().is_some(),
    }
}

pub(super) const MEMORY_READ_METHODS: &[&str] = &[
    "meta/memory/panel/records",
    "meta/memory/panel/record",
    "meta/memory/panel/quarantine",
    "meta/memory/panel/dreams",
    "meta/memory/panel/dream_runs",
    "meta/memory/panel/audit_verdicts",
    "meta/memory/panel/overview",
    "meta/memory/panel/proposals",
    "meta/memory/panel/injections",
    "meta/memory/panel/harvests",
];

/// The identity a record listing is filtered by, when the generic entry
/// check would judge the listing by that name: `identity` given, with no mob
/// or operator `scope`. The name is the store's bare identity, so this
/// Console judges it in [`dispatch`] instead, under the name it gives the
/// identity and after recording its runtimes' access attributes.
pub(super) fn identity_listing(method: &str, params: &Value) -> Option<String> {
    if method != "meta/memory/panel/records"
        || matches!(
            memory_panel_scope_param(params).as_deref(),
            Some("mob" | "operator")
        )
    {
        return None;
    }
    normalized_console_rpc_string_param(params, "identity")
}

pub(super) fn is_read(method: &str) -> bool {
    MEMORY_READ_METHODS.contains(&method)
        || crate::rpc::workgraph_methods::is_workgraph_read_method(method)
}

pub(super) fn supports(runtime: &ConsolePanelRuntime, method: &str) -> bool {
    if MEMORY_READ_METHODS.contains(&method) {
        runtime.memory.is_some()
    } else {
        runtime.runtime.workgraph_service().is_some()
    }
}

pub(super) async fn dispatch(
    aggregator: &MetaConsoleAggregator,
    request: &JsonRpcRequest,
    access_view: Option<&AccessView>,
    absent: &ConsoleAbsentNames,
    operator: Option<&str>,
) -> Value {
    let id = request.id.clone().unwrap_or(Value::Null);
    let mut params = request.params.clone();
    let Some(object) = params.as_object_mut() else {
        return invalid_params(id, "panel params must be an object");
    };
    let requested = match object.remove("runtime_key") {
        Some(Value::String(key)) if !key.is_empty() => Some(key),
        None => None,
        _ => return invalid_params(id, "runtime_key must be a nonempty string"),
    };
    let runtimes = match aggregator.panel_runtimes() {
        Ok(runtimes) => runtimes,
        Err(error) => return internal_error(id, error.to_string()),
    };
    let selected = match requested.as_deref() {
        Some(key) => runtimes.iter().find(|runtime| runtime.key == key),
        None if runtimes.len() == 1 => runtimes.first(),
        None => return invalid_params(id, "Choose a repository runtime using runtime_key"),
    };
    let Some(selected) = selected else {
        return invalid_params(
            id,
            "The selected repository runtime is no longer registered",
        );
    };
    let store = selected.memory.as_deref();
    // The rows name the runtime's identities bare; this Console names them
    // in the runtime's namespace, which is how their access is judged.
    let caller = MemoryPanelCaller {
        view: access_view,
        namespace: &selected.namespace,
        operator,
    };
    let stale_id = id.clone();
    let response = match request.method.as_str() {
        "meta/memory/panel/records" => match identity_listing(&request.method, &params) {
            // A listing of an identity hidden from the caller is answered as
            // a listing of a name no identity holds. The identity is hidden
            // where the request's member resolution swapped its name
            // (`absent` holds what it swapped: the store's bare name is a
            // member hidden from the caller) or where the name this Console
            // gives it is hidden from the caller. The access rules judge
            // the name as the caller spelled it, as a name no entry
            // describes ([`memory_panel_unheld_identity_allowed`]), and
            // where they refuse it the caller reads their refusal, as for
            // any name the rules refuse. Otherwise the listing takes the
            // path of an identity that holds nothing: it is asked for a
            // name no identity holds, and its answer spelled with the
            // caller's.
            Some(identity)
                if absent.spelled_by_the_caller(&identity).is_some()
                    || caller.hides_identity(&identity) =>
            {
                let spelled = absent
                    .spelled_by_the_caller(&identity)
                    .unwrap_or_else(|| identity.clone());
                if !memory_panel_unheld_identity_allowed(caller, &spelled) {
                    memory_panel_identity_denied(id, caller, &spelled)
                } else if spelled == identity {
                    let absent = ConsoleAbsentNames::fresh();
                    params["identity"] = Value::String(absent.absent_spelling(&identity));
                    absent.restore(handle_memory_panel_records(store, caller, &params, id).await)
                } else {
                    // The request's member resolution swapped the name, and
                    // its caller spells the answer back.
                    handle_memory_panel_records(store, caller, &params, id).await
                }
            }
            Some(identity) if !memory_panel_identity_visible(caller, &identity) => {
                memory_panel_identity_denied(id, caller, &identity)
            }
            _ => handle_memory_panel_records(store, caller, &params, id).await,
        },
        "meta/memory/panel/record" => handle_memory_panel_record(store, caller, &params, id).await,
        "meta/memory/panel/quarantine" => {
            handle_memory_panel_quarantine(store, caller, &params, id).await
        }
        "meta/memory/panel/dreams" => handle_memory_panel_dreams(store, caller, &params, id).await,
        "meta/memory/panel/dream_runs" => {
            handle_memory_panel_dream_runs(store, caller, &params, id).await
        }
        "meta/memory/panel/audit_verdicts" => {
            handle_memory_panel_audit_verdicts(store, caller, &params, id).await
        }
        "meta/memory/panel/overview" => {
            handle_memory_panel_overview(store, caller, &params, id).await
        }
        "meta/memory/panel/proposals" => {
            handle_memory_panel_proposals(store, caller, &params, id).await
        }
        "meta/memory/panel/injections" => {
            handle_memory_panel_injections(store, caller, &params, id).await
        }
        "meta/memory/panel/harvests" => {
            handle_memory_panel_harvests(store, caller, &params, id).await
        }
        method => {
            let admission = selected.runtime.workgraph_admission();
            let service = selected.runtime.workgraph_service();
            let answer = crate::rpc::workgraph_methods::handle_workgraph_method(
                service.as_ref(),
                &admission,
                crate::rpc::workgraph_methods::WorkgraphSurface::Console {
                    authenticated_principal: None,
                    person: None,
                    access: None,
                },
                method,
                &params,
            )
            .await;
            // The caller reads what they may see, judged under the names
            // this Console gives the runtime's members.
            let answer = match (answer, access_view, service.as_ref()) {
                (Ok(result), Some(view), Some(service)) => {
                    crate::rpc::workgraph_methods::read_answer_for_audience(
                        service,
                        &admission,
                        crate::rpc::workgraph_methods::WorkgraphReadAudience {
                            view,
                            namespace: &selected.namespace,
                        },
                        method,
                        &params,
                        result,
                    )
                    .await
                }
                (answer, _, _) => answer,
            };
            match answer {
                Ok(result) => response_value(id, Some(result), None),
                Err(error) => response_value(id, None, Some(error)),
            }
        }
    };
    if aggregator.panel_runtime_is_current(selected) {
        response
    } else {
        invalid_params(
            stale_id,
            "The selected repository runtime changed during the read",
        )
    }
}
