//! Tool-only receipts of a WorkGraph write.
//!
//! A mutation tool can answer a receipt: enough to go on (the item's id, its
//! revision, status and owner after the write, when it was written, what
//! the write changed, and the sequence of the event the write appended) and
//! to move a card that shows the item, and never the item itself. The whole
//! item is one `workgraph_get` away. The `answer` argument names which a
//! write answers, `receipt` or `full`; a call that names none gets the
//! surface's own, a receipt on an agent's tool dispatch and the whole item
//! on the unscoped call a host serves. No domain request or stored object
//! gains the option.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::targets::{WorkItemTargets, WorkItemTargetsUpdate, WorkItemView};
use crate::types::{
    UpdateWorkItemRequest, WorkEvidenceRef, WorkOwner, WorkOwnerKind, WorkPriority, WorkStatus,
};
use crate::{WorkGraphService, WorkItem, WorkItemId};

use super::{WorkGraphToolError, WorkGraphToolErrorCode, map_error};

/// The most characters of a title, an owner id, an evidence id or an
/// evidence kind a receipt repeats. A receipt names what changed; the text
/// itself is read from the item. With every string a head and every other
/// value of fixed size, a receipt has a ceiling whatever the item holds:
/// under a kibibyte for text of one byte a character, and a few hundred
/// bytes for an ordinary write.
const HEAD_CHARS: usize = 120;

/// The first `HEAD_CHARS` characters of `text`.
pub(super) fn head(text: &str) -> String {
    text.chars().take(HEAD_CHARS).collect()
}

/// What a mutation tool answers with: the `answer` argument.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum MutationAnswer {
    /// The receipt of the write.
    Receipt,
    /// The whole item as the write left it, as `workgraph_get` reads it:
    /// with its targets beside its released members.
    Full,
}

impl MutationAnswer {
    /// Read the `answer` argument of a mutation call. A call that names
    /// none is answered `unnamed`, the surface's own answer: a receipt on
    /// an agent's tool dispatch, the whole item on the unscoped call a
    /// host serves.
    pub(crate) fn of(arguments: &Value, unnamed: Self) -> Result<Self, WorkGraphToolError> {
        match arguments.get("answer") {
            None => Ok(unnamed),
            Some(value) => serde_json::from_value(value.clone()).map_err(|_| {
                WorkGraphToolError::new(
                    WorkGraphToolErrorCode::InvalidArguments,
                    "answer must be \"receipt\" or \"full\"",
                )
            }),
        }
    }
}

/// An owner as a receipt names it: its key and its display name, each cut
/// to a head.
#[derive(Serialize)]
pub(crate) struct OwnerHead {
    kind: WorkOwnerKind,
    id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    display_name: Option<String>,
}

impl OwnerHead {
    pub(super) fn of(owner: &WorkOwner) -> Self {
        Self {
            kind: owner.key.kind,
            id: head(&owner.key.id),
            display_name: owner.display_name.as_deref().map(head),
        }
    }
}

/// What a write changed, with the short new values a card of the item
/// shows. It never carries the description or the reference list.
#[derive(Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub(crate) enum Change {
    Created {
        title: String,
        priority: WorkPriority,
        #[serde(skip_serializing_if = "Option::is_none")]
        due_at: Option<DateTime<Utc>>,
        /// The finish-by target the new item starts with.
        #[serde(skip_serializing_if = "Option::is_none")]
        finish_by: Option<DateTime<Utc>>,
    },
    Claimed {
        #[serde(skip_serializing_if = "Option::is_none")]
        lease_expires_at: Option<DateTime<Utc>>,
    },
    Released,
    Updated {
        /// The fields the update set, by their argument names. An update
        /// that set or cleared the finish-by target names `finish_by`.
        fields: Vec<&'static str>,
        #[serde(skip_serializing_if = "Option::is_none")]
        title: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        priority: Option<WorkPriority>,
        #[serde(skip_serializing_if = "Option::is_none")]
        due_at: Option<DateTime<Utc>>,
        /// The finish-by target after an update that set it. An update
        /// that cleared it names the field and answers no target.
        #[serde(skip_serializing_if = "Option::is_none")]
        finish_by: Option<DateTime<Utc>>,
    },
    PolicyEscalated,
    Blocked,
    Unblocked,
    Closed,
    EvidenceAdded {
        evidence_id: String,
        evidence_kind: String,
        /// The item's references after the write, withdrawn ones included.
        evidence_count: usize,
    },
}

impl Change {
    /// A create, with the short values the new item starts with and the
    /// finish-by target it was given.
    pub(super) fn created(view: &WorkItemView) -> Self {
        Self::Created {
            title: head(&view.item.title),
            priority: view.item.priority,
            due_at: view.item.due_at,
            finish_by: view.targets.finish_by,
        }
    }

    /// A claim, with the lease the item holds after it. Who holds the item
    /// is the receipt's `owner`.
    pub(super) fn claimed(item: &WorkItem) -> Self {
        Self::Claimed {
            lease_expires_at: item.claim.as_ref().and_then(|claim| claim.lease_expires_at),
        }
    }

    /// The fields `request` set and what `targets` did to the item's
    /// targets. The title, the priority, the due time and the finish-by
    /// target are short and are repeated as the item holds them after the
    /// write: `item` is the item, `after` its targets, as the write left
    /// them. An update that keeps every target repeats none of `after`.
    pub(super) fn updated(
        request: &UpdateWorkItemRequest,
        targets: &WorkItemTargetsUpdate,
        item: &WorkItem,
        after: &WorkItemTargets,
    ) -> Self {
        let UpdateWorkItemRequest {
            id: _,
            realm_id: _,
            namespace: _,
            expected_revision: _,
            title,
            description,
            priority,
            completion_policy,
            labels,
            due_at,
            not_before,
            snoozed_until,
            external_refs,
        } = request;
        let WorkItemTargetsUpdate {
            finish_by,
            wait_note,
        } = targets;
        let set = [
            ("title", title.is_some()),
            ("description", description.is_some()),
            ("priority", priority.is_some()),
            ("completion_policy", completion_policy.is_some()),
            ("labels", labels.is_some()),
            ("due_at", due_at.is_some()),
            ("not_before", not_before.is_some()),
            ("snoozed_until", snoozed_until.is_some()),
            ("external_refs", !external_refs.is_empty()),
            ("finish_by", finish_by.is_some()),
            ("wait_note", wait_note.is_some()),
        ];
        Self::Updated {
            fields: set
                .into_iter()
                .filter_map(|(name, is_set)| is_set.then_some(name))
                .collect(),
            title: title.as_ref().map(|_| head(&item.title)),
            priority: priority.as_ref().map(|_| item.priority),
            due_at: due_at.as_ref().and(item.due_at),
            finish_by: finish_by.as_ref().and(after.finish_by),
        }
    }

    /// The reference a write added, and how many the item holds after it.
    pub(super) fn evidence_added(evidence: &WorkEvidenceRef, item: &WorkItem) -> Self {
        Self::EvidenceAdded {
            evidence_id: head(&evidence.id),
            evidence_kind: head(&evidence.kind),
            evidence_count: item.evidence_refs.len(),
        }
    }
}

#[derive(Serialize)]
struct Receipt<'a> {
    id: &'a WorkItemId,
    /// The item's revision after the write: the next write's
    /// `expected_revision`.
    revision: u64,
    status: WorkStatus,
    /// Who holds the item after the write. Absent when nobody does: a
    /// release, block, unblock or close leaves the item without an owner.
    #[serde(skip_serializing_if = "Option::is_none")]
    owner: Option<OwnerHead>,
    /// When the write happened: the item's `updated_at` after it, and its
    /// `created_at` when the write created it.
    updated_at: DateTime<Utc>,
    changed: Change,
    /// The sequence of the event the write appended. `workgraph_events`
    /// after it answers what happened since. Absent when the store holds no
    /// event for the write or could not be asked.
    #[serde(skip_serializing_if = "Option::is_none")]
    seq: Option<i64>,
}

/// The cause a whole answer names when the targets of a committed write
/// could not be read. One word, whatever made the read fail.
const TARGETS_NOT_READ_CAUSE: &str = "read_failed_after_write";

impl WorkGraphService {
    /// The whole answer of a write that committed and left `item`: the
    /// object a surface answers a caller that asked for the item.
    ///
    /// The item is answered as the write left it, with its released
    /// members. Its targets are read after the write, through this
    /// service and in its scope, only for this answer:
    ///
    /// - the read answers: `{"item": <the item with its targets>}`, the
    ///   targets flattened beside the released members as every read of an
    ///   item answers them;
    /// - the read fails: `{"item": <the item, its released members only>,
    ///   "targets_not_read": {"cause": "read_failed_after_write"}}`. The
    ///   item names no target, and that is not "the item has none": the
    ///   caller reads the item again, and does not repeat the write.
    ///
    /// The write is committed when this is called, so it never fails: a
    /// failed answer would have its caller repeat a write that happened.
    /// The cause is the same word for every failure of the read, and the
    /// log line of the failure names its kind and nothing of the item.
    pub async fn written_item_answer(&self, item: WorkItem) -> Value {
        match self.item_targets(std::slice::from_ref(&item)).await {
            Ok(mut targets) => {
                let targets = targets.pop().unwrap_or_default();
                json!({ "item": WorkItemView::new(item, targets) })
            }
            Err(error) => {
                tracing::warn!(
                    cause = TARGETS_NOT_READ_CAUSE,
                    error_kind = %map_error(error).code,
                    "the targets of a committed WorkGraph write could not be read; the whole answer carries the item without them"
                );
                json!({
                    "item": item,
                    "targets_not_read": { "cause": TARGETS_NOT_READ_CAUSE },
                })
            }
        }
    }
}

/// The answer of a mutation tool whose write left `item`: its receipt, or
/// the whole item when the call asked for it. The whole answer is the item
/// as the write left it, with its targets read after the write
/// ([`WorkGraphService::written_item_answer`]); a receipt costs no read of
/// the targets.
///
/// The write is committed when this is called, so no read made after it
/// fails the call. A store that cannot say which event it appended answers
/// the receipt without a sequence, and one that cannot read the targets
/// answers the item with `targets_not_read`; each failure is logged.
pub(crate) async fn mutation_answer(
    service: &WorkGraphService,
    answer: MutationAnswer,
    item: WorkItem,
    changed: Change,
) -> Result<Value, WorkGraphToolError> {
    match answer {
        MutationAnswer::Full => Ok(service.written_item_answer(item).await),
        MutationAnswer::Receipt => receipt_of(service, &item, changed).await,
    }
}

/// [`mutation_answer`] for a write that itself answered the item with its
/// targets (a create, an update, whether it names a target or keeps it):
/// the whole answer is that view, and no read follows the write.
pub(super) async fn view_mutation_answer(
    service: &WorkGraphService,
    answer: MutationAnswer,
    view: WorkItemView,
    changed: Change,
) -> Result<Value, WorkGraphToolError> {
    match answer {
        MutationAnswer::Full => Ok(json!({ "item": view })),
        MutationAnswer::Receipt => receipt_of(service, &view.item, changed).await,
    }
}

/// The receipt of the write that left `item`, with what it changed.
async fn receipt_of(
    service: &WorkGraphService,
    item: &WorkItem,
    changed: Change,
) -> Result<Value, WorkGraphToolError> {
    let seq = match service.item_write_event_seq(item).await {
        Ok(seq) => seq,
        Err(error) => {
            tracing::warn!(
                item_id = %item.id,
                revision = item.revision,
                %error,
                "the event of a committed WorkGraph write could not be read; its receipt carries no sequence"
            );
            None
        }
    };
    let receipt = serde_json::to_value(Receipt {
        id: &item.id,
        revision: item.revision,
        status: item.status,
        owner: item.owner.as_ref().map(OwnerHead::of),
        updated_at: item.updated_at,
        changed,
        seq,
    })
    .map_err(|error| {
        WorkGraphToolError::new(
            WorkGraphToolErrorCode::InternalError,
            format!("WorkGraph receipt is not encodable: {error}"),
        )
    })?;
    Ok(json!({ "receipt": receipt }))
}

#[cfg(test)]
#[allow(clippy::expect_used)]
mod tests {
    use super::*;

    /// The largest receipt each kind of write can answer for text of one
    /// byte a character: every string at its whole head, every optional
    /// value present, every field of an update set.
    fn largest(at: DateTime<Utc>, changed: Change) -> usize {
        let long = "x".repeat(HEAD_CHARS * 3);
        let id = WorkItemId::generated();
        let receipt = Receipt {
            id: &id,
            revision: u64::MAX,
            status: WorkStatus::InProgress,
            owner: Some(OwnerHead {
                kind: WorkOwnerKind::Principal,
                id: head(&long),
                display_name: Some(head(&long)),
            }),
            updated_at: at,
            changed,
            seq: Some(i64::MAX),
        };
        json!({ "receipt": receipt }).to_string().len()
    }

    #[test]
    fn a_receipt_of_any_write_stays_under_a_kibibyte_for_one_byte_text() {
        let long = "x".repeat(HEAD_CHARS * 3);
        // A time with every digit a timestamp can carry.
        let at =
            DateTime::<Utc>::from_timestamp(4_102_444_799, 999_999_999).expect("a time in range");
        let cases = [
            (
                "created",
                Change::Created {
                    title: head(&long),
                    priority: WorkPriority::Medium,
                    due_at: Some(at),
                    finish_by: Some(at),
                },
            ),
            (
                "claimed",
                Change::Claimed {
                    lease_expires_at: Some(at),
                },
            ),
            (
                "updated",
                Change::Updated {
                    fields: vec![
                        "title",
                        "description",
                        "priority",
                        "completion_policy",
                        "labels",
                        "due_at",
                        "not_before",
                        "snoozed_until",
                        "external_refs",
                        "finish_by",
                    ],
                    title: Some(head(&long)),
                    priority: Some(WorkPriority::Medium),
                    due_at: Some(at),
                    finish_by: Some(at),
                },
            ),
            (
                "evidence_added",
                Change::EvidenceAdded {
                    evidence_id: head(&long),
                    evidence_kind: head(&long),
                    evidence_count: usize::MAX,
                },
            ),
        ];
        for (kind, changed) in cases {
            let bytes = largest(at, changed);
            assert!(bytes <= 1024, "the largest {kind} receipt is {bytes} bytes");
        }
        assert_eq!(head(&long).chars().count(), HEAD_CHARS);
    }
}
