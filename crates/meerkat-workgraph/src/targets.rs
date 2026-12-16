//! Targets of a work item that gate nothing, carried beside the released
//! item and request types.
//!
//! `WorkItem` and the create, update and goal-create requests keep the
//! members they were released with. A fact added to a work item after that
//! release lives here: in [`WorkItemTargets`] beside the item, in
//! [`WorkItemTargetsUpdate`] beside an update, and in the carriers that
//! flatten a released type together with it, so the JSON on the wire is one
//! object with the released members and the later ones side by side.
//!
//! Every type here is `#[non_exhaustive]`: a later target is one more member,
//! never a change to a released struct.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::types::{
    CreateWorkItemRequest, GoalCreateRequest, PublicGoalCreateRequest, UpdateWorkItemRequest,
    WorkAttentionBinding, WorkEdge, WorkGraphItemsResponse, WorkGraphSnapshot, WorkItem,
    WorkItemId, WorkNamespace,
};

/// Operator instructions retained with an item. Neither field changes
/// eligibility, proves progress or schedules an automatic wake.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct WorkWaitNote {
    #[serde(deserialize_with = "note_text")]
    #[cfg_attr(feature = "schema", schemars(length(min = 1, max = 512)))]
    reason: String,
    #[serde(deserialize_with = "note_text")]
    #[cfg_attr(feature = "schema", schemars(length(min = 1, max = 512)))]
    resume_when: String,
}

fn validate_note(value: &str) -> Result<String, &'static str> {
    let value = value.trim();
    if value.is_empty() || value.chars().count() > 512 || value.contains('\0') {
        return Err("wait note fields require 1 to 512 characters of text");
    }
    Ok(value.to_owned())
}

fn note_text<'de, D: serde::Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    validate_note(&String::deserialize(d)?).map_err(serde::de::Error::custom)
}

impl WorkWaitNote {
    pub fn new(reason: &str, resume_when: &str) -> Result<Self, crate::WorkGraphError> {
        let text = |s| validate_note(s).map_err(|e| crate::WorkGraphError::InvalidInput(e.into()));
        Ok(Self {
            reason: text(reason)?,
            resume_when: text(resume_when)?,
        })
    }

    pub fn reason(&self) -> &str {
        &self.reason
    }

    pub fn resume_when(&self) -> &str {
        &self.resume_when
    }
}

/// An explicit note change. Omitting the field preserves the prior note.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
#[non_exhaustive]
pub enum WorkWaitNoteUpdate {
    Set { value: WorkWaitNote },
    Clear {},
}

/// The targets a work item carries beside its released members.
///
/// A target is item data only: it does not gate readiness, a claim or a
/// close, and no machine holds it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct WorkItemTargets {
    /// Nonoperative finish-by target; it does not gate readiness or claims.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub finish_by: Option<DateTime<Utc>>,
    /// Informational instructions for a wait, independent of readiness.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wait_note: Option<WorkWaitNote>,
}

impl WorkItemTargets {
    /// No target at all: what an item without one, and a store that keeps
    /// none, answer.
    pub fn none() -> Self {
        Self::default()
    }

    /// Only a finish-by target.
    pub fn with_finish_by(finish_by: DateTime<Utc>) -> Self {
        Self {
            finish_by: Some(finish_by),
            ..Self::default()
        }
    }

    /// Whether no target is set.
    pub fn is_none(&self) -> bool {
        self.finish_by.is_none() && self.wait_note.is_none()
    }
}

/// Explicit update to the optional, nonoperative finish-by item data.
/// At the request field, absence and JSON null both mean Keep.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(
    tag = "op",
    content = "value",
    rename_all = "snake_case",
    deny_unknown_fields
)]
#[non_exhaustive]
pub enum WorkFinishByUpdate {
    Set(DateTime<Utc>),
    Clear,
}

impl<'de> Deserialize<'de> for WorkFinishByUpdate {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        // Struct variants make Clear reject a content key even when its value
        // is null. The ordinary adjacently tagged unit-variant decoder accepts
        // that spelling, while the published schema deliberately does not.
        #[derive(Deserialize)]
        #[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
        enum Wire {
            Set { value: DateTime<Utc> },
            Clear {},
        }
        match Wire::deserialize(deserializer)? {
            Wire::Set { value } => Ok(Self::Set(value)),
            Wire::Clear {} => Ok(Self::Clear),
        }
    }
}

/// What an update does to an item's targets. Each member absent keeps that
/// target as it is.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct WorkItemTargetsUpdate {
    /// Absent/null keeps the target; an explicit operation sets or clears it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub finish_by: Option<WorkFinishByUpdate>,
    /// Informational instructions for a wait, independent of readiness.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wait_note: Option<WorkWaitNoteUpdate>,
}

impl WorkItemTargetsUpdate {
    /// Keep every target.
    pub fn keep() -> Self {
        Self::default()
    }

    /// Set or clear the finish-by target and keep the others.
    pub fn with_finish_by(update: WorkFinishByUpdate) -> Self {
        Self {
            finish_by: Some(update),
            ..Self::default()
        }
    }

    /// Whether every target is kept.
    pub fn is_keep(&self) -> bool {
        self.finish_by.is_none() && self.wait_note.is_none()
    }

    /// The targets an item has after this update, given the ones it had.
    pub fn applied_to(&self, current: &WorkItemTargets) -> WorkItemTargets {
        let mut next = current.clone();
        match &self.finish_by {
            None => {}
            Some(WorkFinishByUpdate::Set(value)) => next.finish_by = Some(*value),
            Some(WorkFinishByUpdate::Clear) => next.finish_by = None,
        }
        match &self.wait_note {
            None => {}
            Some(WorkWaitNoteUpdate::Set { value }) => next.wait_note = Some(value.clone()),
            Some(WorkWaitNoteUpdate::Clear {}) => next.wait_note = None,
        }
        next
    }
}

/// A work item with its targets: what a surface answers with, and what a
/// reader of a target asks for. On the wire it is one object: the released
/// item members and, beside them, each target that is set.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct WorkItemView {
    #[serde(flatten)]
    pub item: WorkItem,
    #[serde(flatten)]
    pub targets: WorkItemTargets,
}

impl WorkItemView {
    pub fn new(item: WorkItem, targets: WorkItemTargets) -> Self {
        Self { item, targets }
    }

    /// An item with no target.
    pub fn without_targets(item: WorkItem) -> Self {
        Self::new(item, WorkItemTargets::none())
    }

    pub fn into_parts(self) -> (WorkItem, WorkItemTargets) {
        (self.item, self.targets)
    }
}

/// A goal's item, with its targets, and the attention binding a goal verb
/// answers with.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct WorkGoalView {
    pub item: WorkItemView,
    pub attention: WorkAttentionBinding,
}

impl WorkGoalView {
    pub fn new(item: WorkItemView, attention: WorkAttentionBinding) -> Self {
        Self { item, attention }
    }
}

/// [`CreateWorkItemRequest`] and the targets the new item starts with.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct CreateWorkItemWithTargets {
    #[serde(flatten)]
    pub request: CreateWorkItemRequest,
    #[serde(flatten)]
    pub targets: WorkItemTargets,
}

impl CreateWorkItemWithTargets {
    pub fn new(request: CreateWorkItemRequest, targets: WorkItemTargets) -> Self {
        Self { request, targets }
    }
}

/// [`UpdateWorkItemRequest`] and what the update does to the item's targets.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct UpdateWorkItemWithTargets {
    #[serde(flatten)]
    pub request: UpdateWorkItemRequest,
    #[serde(flatten)]
    pub targets: WorkItemTargetsUpdate,
}

impl UpdateWorkItemWithTargets {
    pub fn new(request: UpdateWorkItemRequest, targets: WorkItemTargetsUpdate) -> Self {
        Self { request, targets }
    }
}

/// [`GoalCreateRequest`] and the targets the goal's item starts with.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct GoalCreateWithTargets {
    #[serde(flatten)]
    pub request: GoalCreateRequest,
    #[serde(flatten)]
    pub targets: WorkItemTargets,
}

impl GoalCreateWithTargets {
    pub fn new(request: GoalCreateRequest, targets: WorkItemTargets) -> Self {
        Self { request, targets }
    }
}

/// [`PublicGoalCreateRequest`] and the targets the goal's item starts with.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct PublicGoalCreateWithTargets {
    #[serde(flatten)]
    pub request: PublicGoalCreateRequest,
    #[serde(flatten)]
    pub targets: WorkItemTargets,
}

impl PublicGoalCreateWithTargets {
    pub fn new(request: PublicGoalCreateRequest, targets: WorkItemTargets) -> Self {
        Self { request, targets }
    }
}

impl From<PublicGoalCreateWithTargets> for GoalCreateWithTargets {
    fn from(public: PublicGoalCreateWithTargets) -> Self {
        Self {
            request: public.request.into(),
            targets: public.targets,
        }
    }
}

/// One page of work items with their targets: [`WorkGraphItemsResponse`] with
/// each item answered as a [`WorkItemView`].
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct WorkGraphItemViewsResponse {
    pub items: Vec<WorkItemView>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub total_items: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub truncated: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_cursor: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub anchor_event_seq: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub changed_since_anchor: Option<bool>,
}

impl WorkGraphItemViewsResponse {
    /// The page `response` with each item beside its targets. `targets` holds
    /// one entry per item of the page, in the page's order; an item past the
    /// end of `targets` is answered with none.
    pub fn new(response: WorkGraphItemsResponse, targets: Vec<WorkItemTargets>) -> Self {
        Self {
            items: views(response.items, targets),
            total_items: response.total_items,
            truncated: response.truncated,
            next_cursor: response.next_cursor,
            anchor_event_seq: response.anchor_event_seq,
            changed_since_anchor: response.changed_since_anchor,
        }
    }
}

/// [`WorkGraphSnapshot`] with each item answered as a [`WorkItemView`].
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct WorkGraphSnapshotView {
    pub realm_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub namespace: Option<WorkNamespace>,
    pub all_namespaces: bool,
    pub captured_at: DateTime<Utc>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub event_high_water_mark: Option<i64>,
    pub items: Vec<WorkItemView>,
    pub edges: Vec<WorkEdge>,
    #[serde(default)]
    pub attention: Vec<WorkAttentionBinding>,
    pub ready_item_ids: Vec<WorkItemId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub total_items: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub truncated: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_cursor: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub anchor_event_seq: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub changed_since_anchor: Option<bool>,
}

impl WorkGraphSnapshotView {
    /// The snapshot with each item beside its targets. `targets` holds one
    /// entry per item of the snapshot, in the snapshot's order; an item past
    /// the end of `targets` is answered with none.
    pub fn new(snapshot: WorkGraphSnapshot, targets: Vec<WorkItemTargets>) -> Self {
        Self {
            realm_id: snapshot.realm_id,
            namespace: snapshot.namespace,
            all_namespaces: snapshot.all_namespaces,
            captured_at: snapshot.captured_at,
            event_high_water_mark: snapshot.event_high_water_mark,
            items: views(snapshot.items, targets),
            edges: snapshot.edges,
            attention: snapshot.attention,
            ready_item_ids: snapshot.ready_item_ids,
            total_items: snapshot.total_items,
            truncated: snapshot.truncated,
            next_cursor: snapshot.next_cursor,
            anchor_event_seq: snapshot.anchor_event_seq,
            changed_since_anchor: snapshot.changed_since_anchor,
        }
    }
}

fn views(items: Vec<WorkItem>, targets: Vec<WorkItemTargets>) -> Vec<WorkItemView> {
    let mut targets = targets.into_iter();
    items
        .into_iter()
        .map(|item| WorkItemView::new(item, targets.next().unwrap_or_default()))
        .collect()
}

/// The stored row of a work item in the SQLite store: the released item
/// and, beside it in the same object, its targets. That store writes an
/// item only through this form, so a rewrite of the item by any verb keeps
/// the targets the row held. The in-memory store keeps an item's targets in
/// a map of its own and serializes no row, so the type exists only where
/// the SQLite store is built.
#[cfg(not(target_arch = "wasm32"))]
#[derive(Serialize)]
pub(crate) struct StoredItemRow<'a> {
    #[serde(flatten)]
    pub(crate) item: &'a WorkItem,
    #[serde(flatten)]
    pub(crate) targets: &'a WorkItemTargets,
}

/// `event` as a store records it: when it carries its item, the item's
/// targets ride beside the released members there too, so a projection
/// rebuilt from the events holds what the row held.
pub(crate) fn event_with_item_targets(
    mut event: crate::types::WorkGraphEvent,
    targets: &WorkItemTargets,
) -> Result<crate::types::WorkGraphEvent, crate::WorkGraphError> {
    if targets.is_none() {
        return Ok(event);
    }
    let Some(item) = event
        .payload
        .get_mut("item")
        .and_then(serde_json::Value::as_object_mut)
    else {
        return Ok(event);
    };
    let encoded = serde_json::to_value(targets).map_err(|err| {
        crate::WorkGraphError::Store(format!("work item targets are not encodable: {err}"))
    })?;
    if let serde_json::Value::Object(members) = encoded {
        item.extend(members);
    }
    Ok(event)
}
