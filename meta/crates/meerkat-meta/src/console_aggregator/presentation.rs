//! Display-only metadata for Console wire rows. The host's labels and
//! visibility inputs never contain any data added by this projection.

use std::collections::BTreeMap;

use meerkat_mob::{
    AgentIdentity, CreatedIdentityObservation, CreatedIdentityPresence, IdentityEntryOrigin,
    IdentityEntryRead, MobHandle, MobId,
};
use serde_json::{Value, json};

use super::{
    ConsoleIdentityInspection, ConsoleIdentityRecord, MetaConsoleAggregator, MobsBelow,
    apply_namespace,
};
use crate::identity_creation::core_member_name;

/// A single batched store read for created identities, including those
/// with no live member. Neither the entry nor the record read wakes one.
/// Missing or unreadable metadata leaves an ordinary, ungrouped row.
pub(crate) async fn groups(
    handle: &MobHandle,
    mut ids: Vec<AgentIdentity>,
) -> BTreeMap<AgentIdentity, String> {
    ids.retain(|id| matches!(handle.identity_entry(id),
        Ok(IdentityEntryRead::Entry(view)) if view.origin == IdentityEntryOrigin::Created && &view.identity == id
    ));
    if ids.is_empty() {
        return BTreeMap::new();
    }
    let Ok(records) = handle.identity_records(&ids).await else {
        return BTreeMap::new();
    };
    records
        .into_iter()
        .filter_map(|(id, observation)| {
            let CreatedIdentityObservation::Created(record) = observation else {
                return None;
            };
            if &record.mob_id != handle.mob_id()
                || record.agent_identity != id
                || record.presence == CreatedIdentityPresence::Removed
            {
                return None;
            }
            let spec = record.spec.as_ref()?;
            if spec.identity != id {
                return None;
            }
            Some((id, spec.presentation_group.clone()?))
        })
        .collect()
}

pub(crate) fn insert(row: &mut Value, group: Option<&String>) {
    if let Some(group) = group
        && let Some(object) = row.as_object_mut()
    {
        object.insert(
            "presentation_group".to_string(),
            Value::String(group.clone()),
        );
    }
}

pub(crate) async fn presented(
    handle: &MobHandle,
    id: Option<AgentIdentity>,
    mut row: Value,
) -> Value {
    if let Some(id) = id {
        let groups = groups(handle, vec![id.clone()]).await;
        insert(&mut row, groups.get(&id));
    }
    row
}

/// A generated alias only identifies a created agent through its Core
/// binding. A nested name must name a member in its recorded source mob.
/// The public name must agree, but is never used as a global lookup key.
fn member(
    record: &ConsoleIdentityRecord,
    namespace: &str,
    nested: Option<&str>,
) -> Option<AgentIdentity> {
    let alias = record.runtime_member_id.as_str();
    let generated = crate::member_comms_id::durable_identity_from_runtime_alias(alias);
    let (public, name) = if let Some(mob) = nested {
        (
            alias,
            crate::console_member_ref::nested_member_name(alias, mob)?,
        )
    } else if let Some(identity) = generated.as_deref() {
        record.member_id.as_ref()?;
        (identity, identity)
    } else {
        (alias, alias)
    };
    let id = core_member_name(name)?;
    if apply_namespace(public, namespace) != record.identity
        || record
            .member_id
            .as_deref()
            .is_some_and(|bound| bound != id.as_str())
    {
        return None;
    }
    Some(id)
}

impl MetaConsoleAggregator {
    /// Keep the groups aligned with their rows even when separate mobs
    /// list the same public name. Resolve each batch on its own handle.
    pub(crate) async fn presentation_groups(
        &self,
        mob: Option<&MobId>,
        records: &[ConsoleIdentityRecord],
    ) -> Vec<Option<String>> {
        let mut result = vec![None; records.len()];
        let Some(entries) = self.entries_of_mob(self.mob_of_a_lookup(mob).as_ref()) else {
            return result;
        };
        let mut batches = BTreeMap::new();
        for (index, record) in records.iter().enumerate() {
            let Some(entry) = entries.get(&record.runtime_key) else {
                continue;
            };
            // Only the roster walk supplies source_mob_id. Primary and
            // status rows have any declared value stripped.
            let nested = record.labels.get("source_mob_id").map(String::as_str);
            if let Some(id) = member(record, &entry.identity_namespace, nested) {
                batches
                    .entry((record.runtime_key.as_str(), nested))
                    .or_insert_with(Vec::new)
                    .push((index, id));
            }
        }
        let mut below = MobsBelow::default();
        for ((key, nested), batch) in batches {
            let Some(entry) = entries.get(key) else {
                continue;
            };
            let handle = if let Some(mob) = nested {
                let Some((_, handle)) = below
                    .of(entry)
                    .await
                    .iter()
                    .find(|(id, _)| id.as_str() == mob)
                else {
                    continue;
                };
                handle.clone()
            } else {
                entry.runtime.handle()
            };
            let found = groups(&handle, batch.iter().map(|(_, id)| id.clone()).collect()).await;
            for (index, id) in batch {
                result[index] = found.get(&id).cloned();
            }
        }
        result
    }

    pub(crate) async fn presented_identities(&self, records: &[ConsoleIdentityRecord]) -> Value {
        let groups = self.presentation_groups(None, records).await;
        let mut body = json!({"identities":records});
        if let Some(rows) = body["identities"].as_array_mut() {
            for (row, group) in rows.iter_mut().zip(&groups) {
                insert(row, group.as_ref());
            }
        }
        body
    }

    pub(crate) async fn presented_identity(
        &self,
        record: &ConsoleIdentityRecord,
        mut row: Value,
    ) -> Value {
        let groups = self
            .presentation_groups(None, std::slice::from_ref(record))
            .await;
        insert(&mut row, groups.first().and_then(Option::as_ref));
        row
    }

    pub(crate) async fn presented_inspection(
        &self,
        mob: Option<&MobId>,
        inspection: &ConsoleIdentityInspection,
    ) -> Value {
        let groups = self
            .presentation_groups(mob, std::slice::from_ref(&inspection.identity))
            .await;
        let mut value = serde_json::to_value(inspection).unwrap_or(Value::Null);
        if let Some(row) = value.get_mut("identity") {
            insert(row, groups.first().and_then(Option::as_ref));
        }
        value
    }
}
