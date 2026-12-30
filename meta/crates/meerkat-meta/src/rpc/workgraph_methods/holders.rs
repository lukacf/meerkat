//! A roster observation can connect two already visible holders for display.
//! It never supplies an owner, an audience, an actor or a claim transition.
use super::*;
use std::collections::{BTreeMap, BTreeSet};

const ROSTER_LIMIT: usize = 4096;

pub(super) async fn observe(admission: &WorkGraphAdmission, answer: &mut Value) {
    let handle = admission.mob_handle();
    let mob = handle.mob_id().as_str();
    let realm = meerkat_core::mob_realm_id(mob)
        .ok()
        .filter(|r| answer["realm_id"] == r.as_str());
    if answer["operational"] != true {
        return;
    }
    let Some(items) = answer["items"].as_array_mut() else {
        return;
    };
    if !items
        .iter()
        .any(|row| row["claim"]["owner"]["key"]["kind"] == "session")
    {
        return;
    }
    let Some(realm) = realm else {
        // A host-supplied realm may differ from the mob's realm. Do not
        // let the caller see an alias that bypassed the visible page.
        for row in items {
            if row["claim"]["owner"]["key"]["kind"] == "session" && row["operational"].is_object() {
                row["operational"]["display_holder"] = row["claim"]["owner"]["key"].clone();
            }
        }
        return;
    };
    let roster = handle.roster().await;
    // Never choose a match from a truncated or incoherent roster.
    let coherent = roster.len() <= ROSTER_LIMIT && roster.is_index_coherent();
    let seats = roster
        .list()
        .take(if coherent { ROSTER_LIMIT } else { 0 })
        .filter_map(|entry| {
            let id = entry.bridge_session_id()?;
            let identity = (entry.agent_runtime_id.identity == entry.agent_identity
                && entry.agent_runtime_id.generation == entry.generation)
                .then_some(entry.agent_identity.as_str());
            Some((id, identity))
        });
    project(items, mob, realm.as_str(), seats);
}

fn project<'a>(
    rows: &mut [Value],
    mob: &str,
    realm: &str,
    seats: impl Iterator<Item = (&'a meerkat::SessionId, Option<&'a str>)>,
) {
    let mut members = BTreeSet::new();
    let mut sessions = Vec::new();
    for (index, row) in rows.iter_mut().enumerate() {
        if row["realm_id"] != realm || !row["operational"].is_object() {
            continue;
        }
        let Some(ns) = row["namespace"].as_str().map(str::to_owned) else {
            continue;
        };
        let key = &row["claim"]["owner"]["key"];
        let Some(id) = key["id"].as_str() else {
            continue;
        };
        match key["kind"].as_str() {
            Some("agent") => {
                members.insert((ns, id.to_owned()));
            }
            Some("session") => {
                let id = id.to_owned();
                // The Core view may precede additional Console member filters.
                // Validate even an existing alias against this visible page.
                let prior = row["operational"]["display_holder"].clone();
                row["operational"]["display_holder"] = key.clone();
                if let Ok(session) = meerkat::SessionId::parse(&id)
                    && session.to_string() == id
                {
                    sessions.push((index, ns, id, prior));
                }
            }
            _ => {}
        }
    }
    if members.is_empty() || sessions.is_empty() {
        return;
    }
    let mut unique = BTreeMap::new();
    for (session, identity) in seats {
        unique
            .entry(session.to_string())
            .and_modify(|seat| *seat = None)
            .or_insert(identity);
    }
    for (index, ns, id, prior) in sessions {
        if let Some(Some(identity)) = unique.get(&id)
            && identity.trim() == *identity
            && let Ok(member) = WorkOwnerKey::mob_agent(mob, identity)
            && members.contains(&(ns, member.id.clone()))
            && (prior["kind"] != "agent" || prior["id"] == member.id)
        {
            rows[index]["operational"]["display_holder"] = serde_json::json!(member);
        }
    }
}

#[cfg(test)]
#[cfg(any(not(feature = "unit-split"), feature = "unit-part-2"))]
mod tests {
    use super::*;
    use serde_json::json;

    fn claimed(kind: &str, id: &str) -> Value {
        let key = json!({"kind": kind, "id": id});
        json!({"realm_id":"mob.team","namespace":"work","claim":{"owner":{"key":key}},
            "operational":{"display_holder":key}})
    }

    #[test]
    fn one_current_exact_bridge_groups_visible_claims_but_never_principals() {
        let session = meerkat::SessionId::new();
        let mut rows = [
            claimed("session", &session.to_string()),
            claimed("agent", "mob/team/agent/worker"),
            claimed("principal", "worker"),
        ];
        let before = rows.clone();
        project(
            &mut rows,
            "team",
            "mob.team",
            [(&session, Some("worker"))].into_iter(),
        );
        assert_eq!(
            rows[0]["operational"]["display_holder"],
            before[1]["claim"]["owner"]["key"]
        );
        assert_eq!(rows[0]["claim"], before[0]["claim"]);
        assert_eq!(&rows[1..], &before[1..]);
    }

    #[test]
    fn a_hidden_or_ambiguous_or_mismatched_seat_cannot_support_an_alias() {
        let session = meerkat::SessionId::new();
        let original = claimed("session", &session.to_string());
        let mut candidate = original.clone();
        let agent = claimed("agent", "mob/team/agent/worker");
        candidate["operational"] = agent["operational"].clone();
        let mut other_namespace = agent.clone();
        other_namespace["namespace"] = json!("other");
        let mut other_realm = agent.clone();
        other_realm["realm_id"] = json!("mob.other");
        for (second, seats) in [
            (agent.clone(), vec![]),
            (agent.clone(), vec![None]),
            (agent.clone(), vec![Some("worker ")]),
            (agent.clone(), vec![Some("worker"), Some("another")]),
            (agent, vec![Some("another")]),
            (other_namespace, vec![Some("worker")]),
            (other_realm, vec![Some("worker")]),
            (
                claimed("agent", "mob/other/agent/worker"),
                vec![Some("worker")],
            ),
            (Value::Null, vec![Some("worker")]),
        ] {
            let mut rows = [candidate.clone(), second];
            project(
                &mut rows,
                "team",
                "mob.team",
                seats.into_iter().map(|seat| (&session, seat)),
            );
            assert_eq!(rows[0], original);
        }
    }
}
