//! Personal group history for the primary Console, after the normal item and
//! member filters. A receipt belongs to its committing operator. It says
//! what happened then, not that the items or links still look that way.
use super::*;
use crate::access::{ACTION_WORKGRAPH_MANAGE, ACTION_WORKGRAPH_VIEW, AccessView};
use meerkat::WorkDispositionReceipt;
use std::collections::BTreeMap;

fn permits(view: Option<&AccessView>) -> bool {
    view.is_none_or(|view| {
        view.allows(ACTION_WORKGRAPH_VIEW) && view.allows(ACTION_WORKGRAPH_MANAGE)
    })
}

/// Read failures omit the optional history, never turning a restricted
/// item, an unknown key or an unreadable group into a second read channel.
pub(super) async fn add_history(
    scoped: &WorkGraphService,
    admission: &WorkGraphAdmission,
    surface: WorkgraphSurface<'_>,
    answer: &mut Value,
) {
    if answer["supports_disposition"] != true || answer["all_namespaces"] != false {
        return;
    }
    let WorkgraphSurface::Console {
        authenticated_principal,
        access,
        ..
    } = surface
    else {
        return;
    };
    let Some(operator) = console_trusted_principal(authenticated_principal) else {
        return;
    };
    let Some(ns) = answer["namespace"]
        .as_str()
        .and_then(|s| WorkNamespace::new(s).ok())
    else {
        return;
    };
    let Ok(captured) =
        serde_json::from_value::<chrono::DateTime<chrono::Utc>>(answer["captured_at"].clone())
    else {
        return;
    };
    let Some(rows) = answer["items"].as_array() else {
        return;
    };
    if rows.is_empty() || !permits(access) {
        return;
    }
    let Ok(recent) = scoped.recent_dispositions(Some(ns.clone())).await else {
        return;
    };
    let realm = scoped.default_realm_id();
    if recent.is_empty() || answer["realm_id"] != realm {
        return;
    }
    let mut append = BTreeMap::<String, Vec<Value>>::new();
    for receipt in recent {
        if receipt.actor != operator
            || receipt.namespace != ns
            || receipt.realm_id != realm
            || receipt.at > captured
        {
            continue;
        }
        let pins = pins_of(&receipt);
        if !rows
            .iter()
            .any(|row| row["id"].as_str().is_some_and(|id| pins.contains_key(id)))
        {
            continue;
        }
        let result = serde_json::json!(&receipt);
        if !visible_group(scoped, admission, access, &receipt, &result, rows, &pins).await {
            continue;
        }
        for id in pins.keys() {
            append
                .entry((*id).to_owned())
                .or_default()
                .push(result.clone());
        }
    }
    let live = access.map(AccessView::refreshed);
    if !permits(live.as_ref()) {
        return;
    }
    if let Some(rows) = answer["items"].as_array_mut() {
        for row in rows {
            if let Some(history) = row["id"].as_str().and_then(|id| append.remove(id))
                && row["operational"].is_object()
            {
                row["operational"]["dispositions"] = Value::Array(history);
            }
        }
    }
}

fn pins_of(receipt: &WorkDispositionReceipt) -> BTreeMap<&str, u64> {
    receipt
        .items
        .iter()
        .map(|item| (item.id.as_str(), item.revision))
        .chain(
            receipt
                .retained
                .iter()
                .map(|pin| (pin.id.as_str(), pin.expected_revision)),
        )
        .collect()
}

async fn visible_group(
    service: &WorkGraphService,
    admission: &WorkGraphAdmission,
    access: Option<&AccessView>,
    receipt: &WorkDispositionReceipt,
    result: &Value,
    rows: &[Value],
    pins: &BTreeMap<&str, u64>,
) -> bool {
    // Sources and retained items may be on different pages, especially
    // across live/terminal splits. Ask the same scoped item reader about
    // every absent pin. A missing item never counts as visible.
    let mob = &admission.mob_handle().definition().id;
    let mut named = NamedInAnswer::collect(mob, result);
    for (&id, &revision) in pins {
        if let Some(row) = rows.iter().find(|row| row["id"] == id) {
            if row["namespace"] != receipt.namespace.as_str()
                || row["realm_id"] != receipt.realm_id
                || row["revision"].as_u64().is_none_or(|seen| seen < revision)
            {
                return false;
            }
            collect_named_in_answer(mob, row, &mut named);
        } else {
            let Ok(key) = WorkItemId::new(id) else {
                return false;
            };
            let Ok(view) = service
                .get_view(None, Some(receipt.namespace.clone()), key)
                .await
            else {
                return false;
            };
            if view.item.revision < revision
                || view.item.realm_id != receipt.realm_id
                || view.item.namespace != receipt.namespace
                || view.item.id.as_str() != id
            {
                return false;
            }
            collect_named_in_answer(mob, &serde_json::json!(view), &mut named);
        }
    }
    let Some(access) = access else { return true };
    let view = access.refreshed();
    let audience = WorkgraphReadAudience {
        view: &view,
        namespace: "",
    };
    permits(Some(&view))
        && withheld_names(admission, audience, named)
            .await
            .is_ok_and(|withheld| withheld.is_empty())
}
