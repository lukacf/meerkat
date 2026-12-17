//! Read host-selected records without a provider process or a custom dispatcher.
//! The host supplies already excerpted, model-safe JSON. Never bind a whole
//! account export to a scope that should only expose a single record.

use super::{
    Id, PreparedRead, ReadIntent, ReadRequirement, ReadResolver, RegistrationError, ServiceAccess,
    valid_tool_name,
};
use async_trait::async_trait;
use meerkat_core::{SessionId, ToolCallView, ToolDef, ToolDispatchContext, ToolError};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, btree_map::Entry},
    num::NonZeroU64,
    sync::{Arc, Mutex},
};

/// A destination policy selection. Define it independently of the imported
/// team. A reviewed operation cannot be promoted to a startup prerequisite.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct SnapshotScope {
    pub project: Id,
    pub member: Id,
    pub access: ServiceAccess,
    pub purpose: Id,
    pub operator_reviewed: bool,
}

impl SnapshotScope {
    fn key(row: &ReadRequirement<'_>) -> Self {
        Self {
            project: row.project.clone(),
            member: row.member.clone(),
            access: row.access.clone(),
            purpose: row.purpose.clone(),
            operator_reviewed: row.operator_reviewed,
        }
    }
}

struct Record {
    definition: ToolDef,
    revision: NonZeroU64,
    data: Mutex<Option<Arc<Value>>>,
    permits: Box<dyn Fn(&ToolDispatchContext) -> bool + Send + Sync>,
}

impl Record {
    fn live(&self) -> bool {
        self.data.lock().is_ok_and(|data| data.is_some())
    }
}

/// A read resolver for a destination holding immutable snapshots. The same
/// record can serve multiple sessions. Core owns each session's grants.
#[derive(Default)]
pub struct SnapshotCatalog {
    records: BTreeMap<SnapshotScope, Arc<Record>>,
}

impl SnapshotCatalog {
    /// Register one already scoped record. Use a new catalog and a fresh
    /// revision for replacement, including after restart. The local caller
    /// check must be fast, side-effect free and valid for this revision.
    /// Withdraw the record when the host can no longer supply it.
    pub fn insert(
        &mut self,
        scope: SnapshotScope,
        name: &str,
        description: &str,
        revision: NonZeroU64,
        data: Value,
        permits: impl Fn(&ToolDispatchContext) -> bool + Send + Sync + 'static,
    ) -> Result<(), RegistrationError> {
        if !valid_tool_name(name) {
            return Err(RegistrationError::InvalidCatalog);
        }
        let Entry::Vacant(slot) = self.records.entry(scope) else {
            return Err(RegistrationError::InvalidCatalog);
        };
        slot.insert(Arc::new(Record {
            definition: ToolDef::new(
                name,
                description,
                json!({"type":"object","properties":{},"additionalProperties":false}),
            ),
            revision,
            data: Mutex::new(Some(Arc::new(data))),
            permits: Box::new(permits),
        }));
        Ok(())
    }

    /// Inventory only. Does not test caller access, submit a proposal or
    /// guarantee the tool name will be available in the final catalog.
    pub fn contains(&self, row: &ReadRequirement<'_>) -> bool {
        self.tool_name(row).is_some()
    }

    /// The local tool name for a live record in a destination review.
    /// The name alone says nothing about a session's ability to call it.
    pub fn tool_name(&self, row: &ReadRequirement<'_>) -> Option<&meerkat_core::types::ToolName> {
        let record = self.records.get(&SnapshotScope::key(row))?;
        record.live().then_some(&record.definition.name)
    }

    /// Permanently withdraw the record across all builds using this catalog.
    /// Data already acquired by an entered read or in a transcript remains there.
    pub fn revoke(&self, scope: &SnapshotScope) -> bool {
        self.records.get(scope).is_some_and(|record| {
            record
                .data
                .lock()
                .is_ok_and(|mut data| data.take().is_some())
        })
    }

    fn resolve(
        &self,
        intent: ReadIntent<'_>,
        operator_reviewed: bool,
    ) -> Option<Arc<dyn PreparedRead>> {
        let key = SnapshotScope::key(&ReadRequirement {
            project: intent.project,
            member: intent.member,
            access: intent.access,
            purpose: intent.purpose,
            operator_reviewed,
        });
        let record = self.records.get(&key)?;
        record.live().then(|| {
            Arc::new(SessionRead {
                session: intent.session.clone(),
                record: record.clone(),
            }) as Arc<dyn PreparedRead>
        })
    }
}

impl ReadResolver for SnapshotCatalog {
    fn reviewed_tool_name(
        &self,
        row: ReadRequirement<'_>,
    ) -> Option<meerkat_core::types::ToolName> {
        if !row.operator_reviewed {
            return None;
        }
        self.tool_name(&row).cloned()
    }

    fn required(&self, intent: ReadIntent<'_>) -> Option<Arc<dyn PreparedRead>> {
        self.resolve(intent, false)
    }

    fn operator_reviewed(&self, intent: ReadIntent<'_>) -> Option<Arc<dyn PreparedRead>> {
        self.resolve(intent, true)
    }
}

struct SessionRead {
    session: SessionId,
    record: Arc<Record>,
}

#[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
#[cfg_attr(not(target_arch = "wasm32"), async_trait)]
impl PreparedRead for SessionRead {
    fn definition(&self) -> ToolDef {
        self.record.definition.clone()
    }

    fn current_revision(&self) -> Option<u64> {
        self.record.live().then_some(self.record.revision.get())
    }

    fn permits(&self, context: &ToolDispatchContext) -> bool {
        context.origin_session_id() == Some(&self.session)
            && (self.record.permits)(context)
            && self.record.live()
    }

    async fn read(
        &self,
        revision: u64,
        call: ToolCallView<'_>,
        context: &ToolDispatchContext,
    ) -> Result<Value, ToolError> {
        let denied = || ToolError::access_denied(call.name);
        if call.name != self.record.definition.name.as_str()
            || revision != self.record.revision.get()
            || !self.permits(context)
        {
            return Err(denied());
        }
        if !matches!(call.parse_args::<Value>(), Ok(Value::Object(fields)) if fields.is_empty()) {
            return Err(ToolError::invalid_arguments(
                call.name,
                "expected an empty object",
            ));
        }
        // Pin the immutable value under the same lock that withdraws it.
        let data = self
            .record
            .data
            .lock()
            .map_err(|_| denied())?
            .clone()
            .ok_or_else(denied)?;
        Ok((*data).clone())
    }
}
