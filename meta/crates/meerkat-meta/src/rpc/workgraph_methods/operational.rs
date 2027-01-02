//! Operational fields come from the same scoped snapshot as each item.
//! Observing an attempt never starts a mob, an agent or a reconciler.
use super::*;
use meerkat::{
    WorkClaimState, WorkDispositionRequest, WorkExecutionAuthority, WorkOperationalRow,
    WorkOperationalState, WorkWaitReason,
};
use meerkat_mob::{CommandAuthority, MobControlPrincipal, WorkGraphFlowObserver};
use serde_json::json;

fn signed_in(surface: WorkgraphSurface<'_>) -> Option<WorkOwnerKey> {
    match surface {
        WorkgraphSurface::Console {
            authenticated_principal,
            ..
        } => console_trusted_principal(authenticated_principal),
        WorkgraphSurface::HostStdin => None,
    }
}

fn permits_disposition(surface: WorkgraphSurface<'_>) -> bool {
    signed_in(surface).is_some()
        && console_view(&surface).is_none_or(|view| {
            view.allows(crate::access::ACTION_WORKGRAPH_VIEW)
                && view.allows(crate::access::ACTION_WORKGRAPH_MANAGE)
        })
}

pub(super) async fn dispose(
    service: &WorkGraphService,
    admission: &WorkGraphAdmission,
    surface: WorkgraphSurface<'_>,
    request: WorkDispositionRequest,
    params: &Value,
) -> Result<Value, JsonRpcError> {
    if !permits_disposition(surface) {
        return Err(invalid_params(
            "Grouped changes require a signed-in operator with WorkGraph view and manage access",
        ));
    }
    if !(1..=32).contains(&request.items.len()) {
        return Err(invalid_params("Review between 1 and 32 work items"));
    }
    let _permit = admission.acquire().await.map_err(admission_error_to_rpc)?;
    let access = console_view(&surface);
    for pin in request.items.iter().chain(request.retained.iter()) {
        refuse_withheld_item(
            access,
            service,
            admission,
            request.namespace.clone(),
            &pin.id,
        )
        .await?;
    }
    let live = access.map(crate::access::AccessView::refreshed);
    for method in ["meta/workgraph/snapshot", "meta/workgraph/dispose"] {
        if let Some(error) =
            crate::http_console::console_rpc_access_violation(live.as_ref(), method, params)
        {
            return Err(error);
        }
    }
    let receipt = service
        .dispose_group(request)
        .await
        .map_err(workgraph_error_to_rpc)?;
    Ok(to_result_value(&receipt))
}

fn observed_by(
    surface: WorkgraphSurface<'_>,
    admission: &WorkGraphAdmission,
) -> Option<(meerkat_mob::MobHandle, WorkExecutionAuthority)> {
    let handle = admission.mob_handle().clone();
    match surface {
        WorkgraphSurface::HostStdin => Some((handle, WorkExecutionAuthority::TargetOwner)),
        WorkgraphSurface::Console { .. } => {
            let id = meerkat_core::auth::PrincipalId::new(signed_in(surface)?.id).ok()?;
            let handle = handle.with_command_authority(CommandAuthority::principal(
                MobControlPrincipal::External(id.clone()),
            ));
            Some((handle, WorkExecutionAuthority::principal(id)))
        }
    }
}

pub(super) async fn snapshot(
    service: &WorkGraphService,
    admission: &WorkGraphAdmission,
    surface: WorkgraphSurface<'_>,
    filter: WorkGraphSnapshotFilter,
) -> Result<Value, JsonRpcError> {
    let caller = observed_by(surface, admission);
    let runtime = caller
        .as_ref()
        .map(|(handle, authority)| WorkGraphFlowObserver::new(service, handle, authority.clone()));
    let page = service
        .operational_snapshot_with_counts(
            filter,
            runtime
                .as_ref()
                .map(|reader| reader as &dyn meerkat::WorkRuntimeReader),
        )
        .await
        .map_err(workgraph_error_to_rpc)?;
    let mut answer = to_result_value(&page.snapshot);
    let rows = page.rows;
    if let Some(counts) = page.finished_counts {
        answer["finished_counts"] = json!(counts);
    }
    let items = answer
        .get_mut("items")
        .and_then(Value::as_array_mut)
        .ok_or_else(read_not_judged)?;
    if items.len() != rows.len() {
        return Err(read_not_judged());
    }
    for (item, row) in items.iter_mut().zip(rows) {
        if item["id"] != json!(row.work_ref.item_id)
            || item["revision"] != row.revision
            || item["realm_id"] != row.work_ref.realm_id
            || item["namespace"] != json!(row.work_ref.namespace)
        {
            return Err(read_not_judged());
        }
        item["operational"] = wire_row(&row);
    }
    answer["operational"] = json!(true);
    answer["supports_wait_note"] = json!(service.store().keeps_item_targets());
    answer["supports_disposition"] = json!(permits_disposition(surface));
    Ok(answer)
}

fn wire_row(row: &WorkOperationalRow) -> Value {
    let (state, observed) = match (row.state, &row.running, &row.queued) {
        (WorkOperationalState::Queued, None, Some(run)) => ("queued", Some(("queued", run))),
        (WorkOperationalState::Executing, Some(run), None) => ("executing", Some(("running", run))),
        (WorkOperationalState::Ready, None, None) => ("ready", None),
        (WorkOperationalState::Waiting, None, None) => ("waiting", None),
        (WorkOperationalState::Deferred, None, None) => ("deferred", None),
        (WorkOperationalState::Terminal, None, None) => ("terminal", None),
        _ => ("unknown", None),
    };
    let claim = match row.claim {
        WorkClaimState::Unclaimed => "unclaimed",
        WorkClaimState::Leased => "leased",
        WorkClaimState::Expired => "expired",
        WorkClaimState::Indefinite => "indefinite",
        _ => "unknown",
    };
    let waits: Vec<Value> = row
        .waiting_on
        .iter()
        .filter_map(|reason| {
            Some(match reason {
                WorkWaitReason::Blocked => json!({"kind":"blocked"}),
                WorkWaitReason::ChildJoin => json!({"kind":"child_join"}),
                WorkWaitReason::UnresolvedBlocker(id) => {
                    json!({"kind":"unresolved_blocker","item_id":id})
                }
                WorkWaitReason::DueAt(at) => json!({"kind":"due_at","at":at}),
                WorkWaitReason::NotBefore(at) => json!({"kind":"not_before","at":at}),
                WorkWaitReason::SnoozedUntil(at) => json!({"kind":"snoozed_until","at":at}),
                _ => return None,
            })
        })
        .collect();
    let mut value = json!({"work_ref":row.work_ref,"revision":row.revision,"claim":claim,"state":state,"ready":row.ready,"waiting_on":waits});
    if let Some((key, run)) = observed {
        value[key] = json!({"mob_id":run.mob_id,"flow_id":run.flow_id,"run_id":run.run_id,"observed_at":run.observed_at});
    }
    if let Some(at) = &row.last_progress_at {
        value["progress_at"] = json!(at);
    }
    if let Some(stale) = row.stale {
        value["stale"] = json!(stale);
    }
    if let Some(key) = &row.display_holder {
        value["display_holder"] = json!(key);
    }
    value
}

// Console member visibility can be narrower than the Core audience.
// Do not leave a second route to withheld IDs via operational diagnostics.
pub(super) fn restrict_to_visible_items(answer: &mut Value) {
    let Some(items) = answer.get_mut("items").and_then(Value::as_array_mut) else {
        return;
    };
    let visible: std::collections::BTreeSet<String> = items
        .iter()
        .filter_map(|item| item["id"].as_str().map(str::to_owned))
        .collect();
    for item in items {
        let Some(row) = item.get_mut("operational") else {
            continue;
        };
        let Some(reasons) = row.get_mut("waiting_on").and_then(Value::as_array_mut) else {
            continue;
        };
        reasons.retain(|reason| {
            reason["item_id"]
                .as_str()
                .is_none_or(|id| visible.contains(id))
        });
        if reasons.is_empty() && row["state"] == "waiting" {
            row["state"] = json!("unknown");
        }
    }
    if let Some(ids) = answer
        .get_mut("ready_item_ids")
        .and_then(Value::as_array_mut)
    {
        ids.retain(|id| id.as_str().is_some_and(|id| visible.contains(id)));
    }
}

#[cfg(test)]
#[cfg(any(not(feature = "unit-split"), feature = "unit-part-2"))]
mod tests {
    use super::*;
    use meerkat::{
        CreateWorkItemRequest, MemoryWorkGraphStore, WorkExecutionBinding, WorkExecutionBindingId,
        WorkExecutionMachine, WorkExecutionTarget, WorkRunObservation,
    };

    #[tokio::test]
    async fn operational_wire_separates_queued_and_running_and_omits_private_inputs()
    -> Result<(), Box<dyn std::error::Error>> {
        let service = WorkGraphService::new(std::sync::Arc::new(MemoryWorkGraphStore::new()));
        service
            .create(CreateWorkItemRequest {
                title: "flow target".into(),
                ..Default::default()
            })
            .await?;
        let mut row = service
            .operational_page(Default::default(), None)
            .await?
            .rows
            .pop()
            .ok_or("no row")?;
        let run_id = "15dd6283-56ac-510a-8ad3-db2377e30218";
        let digest = format!("sha256:{}", "a".repeat(64));
        let params = json!({"private_input": "value"});
        let target = WorkExecutionTarget::mob_flow(
            "team",
            "flow",
            &digest,
            run_id,
            WorkExecutionAuthority::TargetOwner,
            params.clone(),
        )?;
        let binding_id = WorkExecutionBindingId::generated();
        let (machine_state, _) = WorkExecutionMachine::bind(&binding_id, target.run_id())?;
        let binding = WorkExecutionBinding {
            binding_id,
            work_ref: row.work_ref.clone(),
            target,
            idempotency_key: "private-idempotency".into(),
            correlation_id: "private-correlation".into(),
            supersedes: None,
            machine_state,
            created_at: chrono::Utc::now(),
        };
        let sample = WorkRunObservation::from_mob_flow(
            &binding,
            "team",
            "flow",
            run_id,
            Some(&digest),
            &params,
        )
        .ok_or("no sample")?;
        let expected = json!({"mob_id":"team","flow_id":"flow","run_id":run_id,"observed_at":sample.observed_at});
        row.state = WorkOperationalState::Queued;
        row.queued = Some(sample.clone());
        let queued = wire_row(&row);
        assert_eq!(queued["state"], "queued");
        assert_eq!(queued["queued"], expected);
        assert!(queued.get("running").is_none());
        assert!(!queued.to_string().contains("private"));
        row.running = Some(sample);
        let conflict = wire_row(&row);
        assert_eq!(conflict["state"], "unknown");
        assert!(conflict.get("queued").is_none() && conflict.get("running").is_none());
        row.queued = None;
        row.state = WorkOperationalState::Executing;
        let running = wire_row(&row);
        assert_eq!(running["state"], "executing");
        assert_eq!(running["running"], expected);
        assert!(running.get("queued").is_none());
        Ok(())
    }
}
