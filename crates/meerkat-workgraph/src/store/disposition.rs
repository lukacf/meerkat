//! The two stores prepare a complete group against one locked graph. A receipt
//! holds the actual typed request, so equality on replay needs no lossy hash.
//! Group details live only in the operator's receipt. Ordinary events retain
//! their established payloads and audience rules.
use super::*;
use crate::{
    CloseWorkItemRequest, WorkDispositionAction, WorkDispositionReceipt, WorkDispositionRequest,
    WorkDispositionResult, WorkEdgeKind, WorkGraphAudienceGrant, WorkOrderState, WorkStatus,
};

#[cfg(test)]
mod rows;
#[cfg(not(target_arch = "wasm32"))]
mod sqlite;

type ReceiptKey = (String, WorkNamespace, WorkOwnerKey, WorkAdmissionKey);
const HISTORY_LIMIT: usize = 8;
type Answer = (Vec<WorkDispositionReceipt>, Vec<WorkItem>);
type ActorScope = (String, WorkNamespace, WorkOwnerKey);

#[derive(Default)]
pub(super) struct Receipts {
    by_key: BTreeMap<ReceiptKey, WorkDispositionReceipt>,
    recent: BTreeMap<ActorScope, std::collections::VecDeque<WorkAdmissionKey>>,
}

impl Receipts {
    fn insert(&mut self, key: ReceiptKey, receipt: WorkDispositionReceipt) {
        let recent = self
            .recent
            .entry((key.0.clone(), key.1.clone(), key.2.clone()))
            .or_default();
        recent.push_front(key.3.clone());
        recent.truncate(HISTORY_LIMIT);
        self.by_key.insert(key, receipt);
    }
}

/// An operation minted by the service. Stores that wrap a WorkGraph store
/// forward this value unchanged. No wire request can supply its authority.
pub struct WorkDispositionOperation {
    realm: String,
    namespace: WorkNamespace,
    actor: WorkOwnerKey,
    key: Option<WorkAdmissionKey>,
    reader: WorkGraphAudienceGrant,
    pub(crate) write: Option<(WorkDispositionRequest, DateTime<Utc>)>,
    pub(crate) mark: AttentionItemWriteMark,
}

impl WorkDispositionOperation {
    pub(crate) fn new(
        realm: String,
        namespace: WorkNamespace,
        actor: WorkOwnerKey,
        key: Option<WorkAdmissionKey>,
        reader: WorkGraphAudienceGrant,
    ) -> Self {
        Self {
            realm,
            namespace,
            actor,
            key,
            reader,
            write: None,
            mark: AttentionItemWriteMark::none(),
        }
    }

    fn receipt_key(&self, key: &WorkAdmissionKey) -> ReceiptKey {
        (
            self.realm.clone(),
            self.namespace.clone(),
            self.actor.clone(),
            key.clone(),
        )
    }

    // Before answering a conflict or a replay, judge all the items together.
    // A lookup of a receipt whose items are no longer given answers nothing.
    fn authorize(
        &self,
        saved: Option<&WorkDispositionReceipt>,
        mut given: impl FnMut(&WorkItemId) -> Result<bool, WorkGraphError>,
    ) -> Result<bool, WorkGraphError> {
        if let Some((request, _)) = &self.write {
            for pin in request.items.iter().chain(&request.retained) {
                if !given(&pin.id)? {
                    return Err(WorkGraphError::not_found(
                        self.realm.clone(),
                        self.namespace.clone(),
                        pin.id.clone(),
                    ));
                }
            }
        }
        if let Some(saved) = saved {
            if saved.actor != self.actor
                || saved.realm_id != self.realm
                || saved.namespace != self.namespace
                || self.key.as_ref().is_some_and(|key| key != &saved.key)
            {
                return Err(WorkGraphError::Store("invalid disposition identity".into()));
            }
            for id in saved
                .items
                .iter()
                .map(|row| &row.id)
                .chain(saved.retained.iter().map(|pin| &pin.id))
            {
                if !given(id)? {
                    return if self.write.is_none() {
                        Ok(false)
                    } else {
                        Err(key_conflict())
                    };
                }
            }
        }
        Ok(true)
    }

    // An exact retry needs no decisions about new orders or bindings, only
    // the current access (checked above) and revision of every pinned item.
    fn check_replay(
        &self,
        receipt: &WorkDispositionReceipt,
        mut revision: impl FnMut(&WorkItemId) -> Result<u64, WorkGraphError>,
    ) -> Result<(), WorkGraphError> {
        let (request, _) = self.write.as_ref().ok_or_else(unsafe_change)?;
        if receipt.action != request.action
            || receipt.reason != request.reason
            || receipt.retained != request.retained
            || receipt.items.len() != request.items.len()
            || !receipt.items.iter().zip(&request.items).all(|(row, pin)| {
                row.id == pin.id && row.expected_revision == pin.expected_revision
            })
        {
            return Err(key_conflict());
        }

        for (id, expected) in receipt
            .items
            .iter()
            .map(|row| (&row.id, row.revision))
            .chain(
                receipt
                    .retained
                    .iter()
                    .map(|pin| (&pin.id, pin.expected_revision)),
            )
        {
            check_revision(id, expected, revision(id)?)?;
        }
        Ok(())
    }

    fn will_close(&self) -> bool {
        self.write
            .as_ref()
            .is_some_and(|(request, _)| request.action != WorkDispositionAction::Consolidate)
    }

    fn prepare(
        &mut self,
        mut items: Vec<WorkItem>,
        edges: &[WorkEdge],
        attention: &[WorkAttentionBinding],
        occupied: &BTreeSet<WorkItemId>,
    ) -> Result<Plan, WorkGraphError> {
        let (request, now) = self.write.take().ok_or_else(unsafe_change)?;
        for pin in request.items.iter().chain(&request.retained) {
            let item = items
                .iter()
                .find(|item| item.id == pin.id)
                .ok_or_else(unsafe_change)?;
            check_revision(&pin.id, pin.expected_revision, item.revision)?;
            if WorkGraphMachine::classify_terminality(item)? {
                return Err(WorkGraphError::InvalidTransition(
                    "disposition requires current nonterminal items".into(),
                ));
            }
        }
        let mut closes = Vec::new();
        let mut links = Vec::new();
        let mut results = Vec::new();
        for pin in &request.items {
            if let Some(retained) = &request.retained {
                let kind = if request.action == WorkDispositionAction::Supersede {
                    // A source already replaced has a successor. A retained item
                    // already replaced could also complete a supersession cycle.
                    if edges.iter().any(|edge| {
                        edge.kind == WorkEdgeKind::Supersedes
                            && (edge.to_id == pin.id || edge.to_id == retained.id)
                    }) {
                        return Err(unsafe_change());
                    }
                    WorkEdgeKind::Supersedes
                } else {
                    WorkEdgeKind::Related
                };
                let edge = WorkEdge {
                    realm_id: self.realm.clone(),
                    namespace: self.namespace.clone(),
                    kind,
                    from_id: retained.id.clone(),
                    to_id: pin.id.clone(),
                    created_at: now,
                };
                WorkGraphMachine::validate_link(&edge, &items, edges)?;
                let event = WorkGraphEvent::graph(
                    self.realm.clone(),
                    self.namespace.clone(),
                    WorkGraphEventKind::Linked,
                    now,
                    serde_json::json!({"edge":edge}),
                );
                links.push((edge, event));
            }
            let mut revision = pin.expected_revision;
            if request.action != WorkDispositionAction::Consolidate {
                let pos = items
                    .iter()
                    .position(|item| item.id == pin.id)
                    .ok_or_else(unsafe_change)?;
                let before = &items[pos];
                // Links have no item revision. Inspect the graph INSIDE the
                // commit. Never redirect a dependency, end another party's
                // commitment, or count a cancellation as success.
                if before
                    .owner
                    .as_ref()
                    .is_some_and(|owner| owner.key != self.actor)
                    || before
                        .claim
                        .as_ref()
                        .is_some_and(|claim| claim.owner.key != self.actor)
                    || occupied.contains(&pin.id)
                    || edges.iter().any(|edge| {
                        matches!(edge.kind, WorkEdgeKind::Blocks | WorkEdgeKind::Parent)
                            && (edge.from_id == pin.id || edge.to_id == pin.id)
                    })
                {
                    return Err(unsafe_change());
                }
                let (mut after, mut event) = WorkGraphMachine::close_item(
                    before.clone(),
                    CloseWorkItemRequest {
                        id: pin.id.clone(),
                        realm_id: Some(self.realm.clone()),
                        namespace: Some(self.namespace.clone()),
                        expected_revision: pin.expected_revision,
                        status: WorkStatus::Cancelled,
                    },
                    now,
                )?;
                // Earlier closes are in this private snapshot. In particular,
                // only the final close can record NamespaceTerminal.
                enrich_item_transition_facts(
                    Some(before),
                    &mut after,
                    items.iter(),
                    edges.iter(),
                    &mut event,
                )?;
                WorkGraphMachine::validate_item_projection(&after)?;
                revision = after.revision;
                items[pos] = after.clone();
                let mut stops = Vec::new();
                for binding in attention.iter().filter(|binding| {
                    binding.work_ref.item_id == pin.id && !binding.status.is_terminal()
                }) {
                    let old = binding.machine_state.revision;
                    let stopped = WorkAttentionMachine::stop(binding.clone(), old, now)?;
                    let event = attention_transition_event(&stopped, now);
                    stops.push((stopped, old, event));
                }
                closes.push(Close {
                    after,
                    before: pin.expected_revision,
                    event,
                    stops,
                    mark: self.mark.clone(),
                });
            }
            results.push(WorkDispositionResult {
                id: pin.id.clone(),
                expected_revision: pin.expected_revision,
                revision,
            });
        }
        let receipt = WorkDispositionReceipt {
            realm_id: self.realm.clone(),
            namespace: self.namespace.clone(),
            actor: self.actor.clone(),
            key: request.key,
            action: request.action,
            items: results,
            retained: request.retained,
            reason: request.reason,
            at: now,
        };
        Ok(Plan {
            receipt,
            closes,
            links,
        })
    }
}

fn check_revision(id: &WorkItemId, expected: u64, actual: u64) -> Result<(), WorkGraphError> {
    if actual != expected {
        return Err(WorkGraphError::StaleRevision {
            id: id.clone(),
            expected,
            actual,
        });
    }
    Ok(())
}

fn key_conflict() -> WorkGraphError {
    WorkGraphError::Conflict("disposition key was used for another request".into())
}

fn unsafe_change() -> WorkGraphError {
    WorkGraphError::Conflict("the selected work cannot be disposed together".into())
}

fn occupied_items<'a>(
    orders: impl Iterator<Item = &'a WorkOrder>,
    bindings: impl Iterator<Item = &'a WorkExecutionBinding>,
) -> Result<BTreeSet<WorkItemId>, WorkGraphError> {
    let mut occupied = BTreeSet::new();
    for order in orders.filter(|order| {
        matches!(
            order.state,
            WorkOrderState::Offered | WorkOrderState::Accepted
        )
    }) {
        if let Some(id) = order.subject.item_id() {
            occupied.insert(id.clone());
        }
        if let Some(parent) = &order.parent {
            occupied.insert(parent.item_id.clone());
        }
    }
    for binding in bindings {
        if !crate::WorkExecutionMachine::retry_eligible(binding).map_err(|_| unsafe_change())? {
            occupied.insert(binding.work_ref.item_id.clone());
        }
    }
    Ok(occupied)
}

struct Close {
    after: WorkItem,
    before: u64,
    event: WorkGraphEvent,
    stops: Vec<(WorkAttentionBinding, u64, WorkGraphEvent)>,
    mark: AttentionItemWriteMark,
}

struct Plan {
    receipt: WorkDispositionReceipt,
    closes: Vec<Close>,
    links: Vec<(WorkEdge, WorkGraphEvent)>,
}

impl MemoryWorkGraphStore {
    pub(super) async fn dispose_in_memory(
        &self,
        mut op: WorkDispositionOperation,
    ) -> Result<Answer, WorkGraphError> {
        let Some(key) = op.key.as_ref() else {
            let state = self.inner.read().await;
            let mut receipts = Vec::new();
            let scope = (op.realm.clone(), op.namespace.clone(), op.actor.clone());
            for input in state.dispositions.recent.get(&scope).into_iter().flatten() {
                let saved = state
                    .dispositions
                    .by_key
                    .get(&op.receipt_key(input))
                    .ok_or_else(unsafe_change)?;
                if op.authorize(Some(saved), |id| {
                    Ok(state.gives_item(&op.realm, &op.namespace, id, &op.reader))
                })? {
                    receipts.push(saved.clone());
                }
            }
            return Ok((receipts, Vec::new()));
        };
        let key = op.receipt_key(key);
        let mut state = self.inner.write().await;
        let saved = state.dispositions.by_key.get(&key).cloned();
        if !op.authorize(saved.as_ref(), |id| {
            Ok(state.gives_item(&op.realm, &op.namespace, id, &op.reader))
        })? {
            return Ok((Vec::new(), Vec::new()));
        }
        if op.write.is_none() {
            return Ok((saved.into_iter().collect(), Vec::new()));
        }
        if let Some(receipt) = saved {
            op.check_replay(&receipt, |id| {
                state
                    .items
                    .get(&item_key(&op.realm, &op.namespace, id))
                    .map(|item| item.revision)
                    .ok_or_else(unsafe_change)
            })?;
            return Ok((vec![receipt], Vec::new()));
        }
        let graph = state.namespace_snapshot(&op.realm, &op.namespace);
        let occupied = if op.will_close() {
            let (request, _) = op.write.as_ref().ok_or_else(unsafe_change)?;
            occupied_items(
                state
                    .orders
                    .values()
                    .filter(|order| order.realm_id == op.realm && order.namespace == op.namespace),
                state.execution_bindings.values().filter(|binding| {
                    binding.work_ref.realm_id == op.realm
                        && binding.work_ref.namespace == op.namespace
                        && request
                            .items
                            .iter()
                            .any(|pin| pin.id == binding.work_ref.item_id)
                }),
            )?
        } else {
            BTreeSet::new()
        };
        let Plan {
            receipt,
            closes,
            links,
        } = op.prepare(graph.items, &graph.edges, &graph.attention, &occupied)?;
        let mut staged = Vec::new();
        let mut waits = Vec::new();
        for mut close in closes {
            self.require_the_opt_in(&close.after)?;
            close.event = state.event_with_row_targets(close.event)?;
            let marks =
                state.order_step_item_write_marks(&close.after, close.before, &close.mark)?;
            waits.extend(state.waits_ended_by(&close.after)?);
            staged.push((close, marks));
        }
        // No fallible work after the first mutation.
        let recorded = |event| WorkGraphEventRecord::new(event).written_by(Some(&op.actor));
        for (edge, event) in links {
            state.edges.push(edge);
            state.push_event_record(recorded(event));
        }
        let mut changed = Vec::new();
        for (close, marks) in staged {
            state.items.insert(
                item_key(&op.realm, &op.namespace, &close.after.id),
                close.after.clone(),
            );
            state.push_event_record(recorded(close.event));
            state.apply_order_step_item_write_marks(marks);
            for (binding, _, event) in close.stops {
                state.attention.insert(
                    attention_key(&op.realm, &op.namespace, &binding.binding_id),
                    binding,
                );
                state.push_event_record(recorded(event));
            }
            changed.push(close.after);
        }
        let wakes = !waits.is_empty();
        state.put_waits(waits);
        state.dispositions.insert(key, receipt.clone());
        drop(state);
        if wakes {
            self.wait_timer.wakes_may_be_owed();
        }
        Ok((vec![receipt], changed))
    }
}
