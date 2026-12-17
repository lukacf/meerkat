//! The generated owners decide all changes to a request and its notice.
//! This bridge keeps the immutable request payload, indexes and typed
//! evidence together. The bounded audit is only consulted on v1/v2 import.

mod encoding;
pub(crate) mod rows;
pub(crate) use encoding::Encoder;

use super::machine::*;
use super::notice::*;
use super::*;
use std::collections::{BTreeSet, VecDeque};

const CLOSED_LIMIT: usize = 512;
// A slow steward cannot lose a verdict to unrelated traffic. A new
// promotion waits if its own proof budget is full.
const PROMOTION_LIMIT: usize = 512;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Verdict {
    Approved {
        approver: String,
        requested: Option<String>,
    },
    Rejected,
    Expired,
    Withdrawn,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Publication {
    Reserved,
    Dispatching,
    Acknowledged(String),
    Refused(String),
    Abandoned,
    Uncertain(Option<String>),
}

impl Publication {
    fn phase(&self) -> NoticePhase {
        match self {
            Self::Reserved => NoticePhase::Reserved,
            Self::Dispatching => NoticePhase::Dispatching,
            Self::Acknowledged(_) => NoticePhase::Acknowledged,
            Self::Refused(_) => NoticePhase::Refused,
            Self::Abandoned => NoticePhase::Abandoned,
            Self::Uncertain(_) => NoticePhase::Uncertain,
        }
    }

    fn unfinished(&self) -> bool {
        matches!(self, Self::Reserved | Self::Dispatching)
    }
}

/// Preserve attribution until the notice settles. The request itself
/// can have ended while the adapter was still working.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct NoticeContext {
    pub actor_id: String,
    pub origin: Option<GatingOrigin>,
    pub route_id: String,
}

#[derive(Debug)]
pub(super) struct Interrupted {
    pub action: String,
    pub id: String,
    pub context: NoticeContext,
    pub outcome: GatingOutcome,
}

/// A chain has a fixed action ID, original request time, mob, deadline
/// and one immutable ID per hop. Only the last hop can be decided.
/// Imported chains can lack a prefix. Never reconstruct it from time,
/// counter arithmetic or the identity of the current reviewer.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Chain {
    hops: Vec<String>,
    // The payload and chain indexes are stored separately in one document.
    // Check the exact request being decided after each restore.
    request_digest: String,
    opened_ms: Option<u64>,
    request_mob: GatingRequestMob,
    deadline_ms: u64,
    promotion: bool,
    publication: Option<Publication>,
    context: Option<NoticeContext>,
    end: Option<Verdict>,
}

/// Versioned, positional wire input. A receipt can arrive after admission,
/// so the delivery ID is checked against the notice separately. This checks
/// consistency between records. The metadata store is still the trust root.
fn request_digest(
    entry: &GatingPendingEntry,
    mob: &GatingRequestMob,
    opened: Option<u64>,
) -> Option<String> {
    use sha2::{Digest, Sha256};
    let payload = serde_json::to_vec(&(
        "meta.approval.v3",
        &entry.action_id,
        &entry.pending_id,
        &entry.action,
        &entry.actor_id,
        &entry.risk_tier,
        &entry.requested_approver,
        &entry.approval_recipient,
        &entry.approval_channel,
        &entry.approval_route_id,
        entry.created_at_ms,
        entry.deadline_at_ms,
        &entry.rationale,
        &entry.origin,
        mob,
        opened,
    ))
    .ok()?;
    Some(format!("{:x}", Sha256::digest(&payload)))
}

impl Chain {
    fn recent(&self) -> bool {
        self.end.is_some()
            && !self.promotion
            && !self
                .publication
                .as_ref()
                .is_some_and(Publication::unfinished)
    }

    fn outcome(&self) -> GatingOutcome {
        match self.end {
            None => GatingOutcome::PendingApproval,
            Some(Verdict::Approved { .. }) => GatingOutcome::Allowed,
            Some(_) => GatingOutcome::SafeDraft,
        }
    }

    fn recover(&self) -> Option<ApprovalChainMachineAuthority> {
        let phase = match self.end {
            None => ApprovalPhase::Open,
            Some(Verdict::Approved { .. }) => ApprovalPhase::Approved,
            Some(Verdict::Rejected) => ApprovalPhase::Rejected,
            Some(Verdict::Withdrawn) => ApprovalPhase::Withdrawn,
            Some(Verdict::Expired) => ApprovalPhase::Expired,
        };
        let state = ApprovalChainMachineState {
            lifecycle_phase: phase,
            current: self.hops.last()?.clone(),
            lineage: self.hops.iter().cloned().collect(),
            deadline: self.deadline_ms,
        };
        if state.lineage.len() != self.hops.len() {
            return None;
        }
        ApprovalChainMachineAuthority::recover_from_state(state).ok()
    }

    fn notice_step(
        &mut self,
        input: NoticeInput,
        delivery: Option<String>,
    ) -> Option<NoticeEffect> {
        let mut machine =
            ApprovalNoticeMachineAuthority::recover_from_state(ApprovalNoticeMachineState {
                effect_id: self.hops.first()?.clone(),
                notice_phase: self.publication.as_ref()?.phase(),
            })
            .ok()?;
        let [effect] = <[_; 1]>::try_from(machine.apply(input).ok()?.into_effects()).ok()?;
        self.publication = Some(match &effect {
            NoticeEffect::Publish => Publication::Dispatching,
            NoticeEffect::Accepted => Publication::Acknowledged(delivery?),
            NoticeEffect::Refused => Publication::Refused(delivery?),
            NoticeEffect::Abandoned => Publication::Abandoned,
            NoticeEffect::Unknown => Publication::Uncertain(delivery),
            NoticeEffect::Reserved => return None,
        });
        if !self
            .publication
            .as_ref()
            .is_some_and(Publication::unfinished)
        {
            self.context = None;
        }
        Some(effect)
    }

    fn standing(&self, action: &str, id: &str) -> Option<GatingRequestStanding> {
        let index = self.hops.iter().position(|hop| hop == id)?;
        let successor = self.hops.get(index + 1);
        let (cause, approval) = if successor.is_some() {
            ("escalation_decided", None)
        } else {
            match self.end.as_ref() {
                Some(Verdict::Approved {
                    approver,
                    requested,
                }) => (
                    "approval_decided",
                    Some(classify_approval(requested.as_deref(), Some(approver))),
                ),
                Some(Verdict::Rejected) => ("rejection_decided", None),
                Some(Verdict::Expired) => ("timeout_fallback", None),
                Some(Verdict::Withdrawn) => ("withdrawn", None),
                None => {
                    return Some(GatingRequestStanding::Held {
                        deadline_passed: gating_time_ms() >= self.deadline_ms,
                    });
                }
            }
        };
        Some(GatingRequestStanding::Ended {
            notice: GatingResolutionNotice {
                pending_id: id.to_owned(),
                action_id: action.to_owned(),
                approved: approval.is_some(),
                next_pending_id: successor.cloned(),
                cause: cause.to_owned(),
            },
            approval,
        })
    }
}

fn classify_approval(named: Option<&str>, by: Option<&str>) -> GatingRecordedApproval {
    match by.filter(|by| !by.trim().is_empty()) {
        None => GatingRecordedApproval::ApproverNotOnRecord,
        Some(by) if named.is_none_or(|named| named == by) => GatingRecordedApproval::AsRequested,
        Some(_) => GatingRecordedApproval::NotAsRequested,
    }
}

/// A legacy end has no full chain. Keep only the proof actually available
/// during import. It cannot change when the old audit is pruned.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct LegacyEnd {
    action: String,
    verdict: LegacyVerdict,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum LegacyVerdict {
    Approved(GatingRecordedApproval),
    Rejected,
    Escalated(String),
    Expired,
    Withdrawn,
}

impl LegacyEnd {
    fn standing(&self, id: &str) -> GatingRequestStanding {
        let (cause, approval, next_pending_id) = match &self.verdict {
            LegacyVerdict::Approved(proof) => ("approval_decided", Some(*proof), None),
            LegacyVerdict::Rejected => ("rejection_decided", None, None),
            LegacyVerdict::Escalated(next) => ("escalation_decided", None, Some(next.clone())),
            LegacyVerdict::Expired => ("timeout_fallback", None, None),
            LegacyVerdict::Withdrawn => ("withdrawn", None, None),
        };
        GatingRequestStanding::Ended {
            notice: GatingResolutionNotice {
                pending_id: id.to_owned(),
                action_id: self.action.clone(),
                approved: approval.is_some(),
                next_pending_id,
                cause: cause.to_owned(),
            },
            approval,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Ledger {
    chains: BTreeMap<String, Chain>,
    recent: VecDeque<String>,
    imported_ends: BTreeMap<String, LegacyEnd>,
}

/// All indexes are rebuilt once before a restored owner becomes visible.
#[derive(Default, Debug)]
pub(crate) struct Book {
    edits: rows::Edits,
    ledger: Ledger,
    by_hop: BTreeMap<String, String>,
    deadlines: BTreeSet<(u64, String)>,
    pending: BTreeMap<String, GatingPendingEntry>,
    order: Vec<String>,
    promotions: usize,
    // Only the previous process's dependencies can be reconciled from
    // the launch census. A new stage may be committing concurrently.
    restored_consumers: BTreeSet<String>,
    // Dropped on first read after recovery. The ledger already holds the
    // durable outcome, even when there is no room for another audit ID.
    interrupted: Vec<Interrupted>,
    unsettled_notices: usize,
}

#[derive(Debug)]
pub(super) enum Admission {
    Hold { publish: bool },
    Full,
}

pub(super) enum Command<'a> {
    Decide {
        approve: bool,
        by: &'a str,
        actor_is_decider: bool,
    },
    Escalate {
        successor: String,
        approver: String,
    },
    Withdraw {
        via: &'a str,
    },
    Expire,
}

pub(super) enum Change {
    Approved,
    Rejected,
    Superseded(Box<GatingPendingEntry>),
    Withdrawn,
    Expired,
}

impl Book {
    /// Recover the binding for a v1/v2 stage, and reclaim a proof if
    /// the previous process consumed its stage but stopped before marking
    /// the ledger. The caller supplies a successful full census exactly
    /// once. Any predecessor of a waiting promotion still needs the chain.
    pub(super) fn reconcile_consumers<'a>(
        &mut self,
        waiting: impl Iterator<Item = &'a str>,
    ) -> bool {
        let needed: BTreeSet<String> = waiting
            .filter_map(|id| self.by_hop.get(id).cloned())
            .collect();
        let mut changed = false;
        let mut retire = Vec::new();
        for action in std::mem::take(&mut self.restored_consumers) {
            let Some(chain) = self.ledger.chains.get_mut(&action) else {
                continue;
            };
            let expected = needed.contains(&action);
            if expected == chain.promotion {
                continue;
            }
            self.edits.changed(&action);
            if expected {
                self.promotions += 1;
                self.ledger.recent.retain(|id| id != &action);
            } else {
                self.promotions -= 1;
                if chain.end.is_some()
                    && !chain
                        .publication
                        .as_ref()
                        .is_some_and(Publication::unfinished)
                {
                    retire.push(action);
                }
            }
            chain.promotion = expected;
            changed = true;
        }
        for action in retire {
            self.retain_recent(action);
        }
        changed
    }

    pub(super) fn promotion_depends_on(&self, id: &str) -> bool {
        self.by_hop
            .get(id)
            .and_then(|action| self.ledger.chains.get(action))
            .is_some_and(|chain| chain.promotion)
    }

    pub(super) fn take_interrupted(&mut self) -> Vec<Interrupted> {
        std::mem::take(&mut self.interrupted)
    }

    pub(super) fn snapshot(&self) -> Ledger {
        self.ledger.clone()
    }

    pub(super) fn ordered(&self) -> impl Iterator<Item = &GatingPendingEntry> {
        self.order.iter().filter_map(|id| self.pending.get(id))
    }

    pub(super) fn get(&self, pending_id: &str) -> Option<&GatingPendingEntry> {
        self.pending.get(pending_id)
    }

    pub(super) fn pristine(&self) -> bool {
        self.ledger.chains.is_empty() && self.ledger.imported_ends.is_empty()
    }

    pub(super) fn due(&self, now: u64) -> Option<&GatingPendingEntry> {
        let (deadline, id) = self.deadlines.first()?;
        if *deadline > now {
            return None;
        }
        self.pending.get(id)
    }

    pub(super) fn current(&self, id: &str) -> Option<&GatingPendingEntry> {
        let chain = self.ledger.chains.get(self.by_hop.get(id)?)?;
        self.pending.get(chain.hops.last()?)
    }

    pub(super) fn standing(&self, id: &str) -> GatingRequestStanding {
        if let Some(action) = self.by_hop.get(id)
            && let Some(chain) = self.ledger.chains.get(action)
            && let Some(standing) = chain.standing(action, id)
        {
            return standing;
        }
        match self.ledger.imported_ends.get(id) {
            Some(end) => end.standing(id),
            None => GatingRequestStanding::NotKnown,
        }
    }

    pub(super) fn outcome(&self, action: &str) -> Option<GatingOutcome> {
        self.ledger.chains.get(action).map(Chain::outcome)
    }

    pub(super) fn binding(&self, action: &str) -> Option<(Option<u64>, &GatingRequestMob)> {
        let chain = self.ledger.chains.get(action)?;
        Some((chain.opened_ms, &chain.request_mob))
    }

    fn insert_payload(&mut self, entry: GatingPendingEntry) {
        self.edits.appended(&entry.action_id);
        self.index_payload(entry);
    }

    fn index_payload(&mut self, entry: GatingPendingEntry) {
        let id = entry.pending_id.clone();
        self.deadlines.insert((entry.deadline_at_ms, id.clone()));
        self.order.push(id.clone());
        self.pending.insert(id, entry);
    }

    pub(super) fn admit(
        &mut self,
        entry: &GatingPendingEntry,
        request_mob: GatingRequestMob,
        promotion: bool,
    ) -> Option<Admission> {
        let id = &entry.pending_id;
        if self.by_hop.contains_key(id) || self.ledger.chains.contains_key(&entry.action_id) {
            return None;
        }
        let mut machine = ApprovalChainMachineAuthority::new();
        let effects = machine
            .apply(ApprovalInput::Admit {
                pending: id.clone(),
                deadline_ms: entry.deadline_at_ms,
                now: entry.created_at_ms,
                room: self.pending.len() < GATING_PENDING_MAX_RETAINED
                    && (!promotion || self.promotions < PROMOTION_LIMIT)
                    && (entry.approval_route_id.is_none()
                        || self.unsettled_notices < GATING_PENDING_MAX_RETAINED),
                notify: entry.approval_route_id.is_some(),
            })
            .ok()?
            .into_effects();
        let publish = match effects.as_slice() {
            [ApprovalEffect::AtCapacity] => return Some(Admission::Full),
            [ApprovalEffect::Admitted { notify }] => *notify,
            _ => return None,
        };
        let publication = if publish {
            let effect = ApprovalNoticeMachineAuthority::new()
                .apply(NoticeInput::Reserve {
                    pending: id.clone(),
                })
                .ok()?
                .into_effects();
            if !matches!(effect.as_slice(), [NoticeEffect::Reserved]) {
                return None;
            }
            Some(Publication::Reserved)
        } else {
            None
        };
        let chain = Chain {
            hops: vec![machine.state().current.clone()],
            request_digest: request_digest(entry, &request_mob, Some(entry.created_at_ms))?,
            opened_ms: Some(entry.created_at_ms),
            deadline_ms: machine.state().deadline,
            request_mob,
            promotion,
            end: None,
            publication,
            context: entry
                .approval_route_id
                .as_ref()
                .map(|route_id| NoticeContext {
                    actor_id: entry.actor_id.clone(),
                    origin: entry.origin.clone(),
                    route_id: route_id.clone(),
                }),
        };
        self.by_hop.insert(id.clone(), entry.action_id.clone());
        self.ledger.chains.insert(entry.action_id.clone(), chain);
        self.promotions += usize::from(promotion);
        self.unsettled_notices += usize::from(publish);
        self.insert_payload(entry.clone());
        Some(Admission::Hold { publish })
    }

    pub(super) fn change(&mut self, id: &str, command: Command<'_>, now: u64) -> Option<Change> {
        let entry = self.pending.get(id)?;
        let action = entry.action_id.clone();
        let pending = id.to_owned();
        let input = match &command {
            Command::Decide {
                approve,
                actor_is_decider,
                ..
            } => ApprovalInput::Decide {
                pending,
                approve: *approve,
                actor_is_decider: *actor_is_decider,
                now,
            },
            Command::Escalate { successor, .. } => {
                if self.by_hop.contains_key(successor) {
                    return None;
                }
                ApprovalInput::Escalate {
                    pending,
                    successor: successor.clone(),
                    now,
                }
            }
            Command::Withdraw { via } => ApprovalInput::Withdraw {
                pending: (*via).to_owned(),
                now,
            },
            Command::Expire => ApprovalInput::Expire { now },
        };
        let chain = self.ledger.chains.get_mut(&action)?;
        let mut authority = chain.recover()?;
        let [effect] = <[_; 1]>::try_from(authority.apply(input).ok()?.into_effects()).ok()?;
        let (change, end) = match effect {
            ApprovalEffect::Approved => {
                let Command::Decide { by, .. } = command else {
                    return None;
                };
                (
                    Change::Approved,
                    Some(Verdict::Approved {
                        approver: by.to_owned(),
                        requested: entry.requested_approver.clone(),
                    }),
                )
            }
            ApprovalEffect::Rejected => (Change::Rejected, Some(Verdict::Rejected)),
            ApprovalEffect::Expired => (Change::Expired, Some(Verdict::Expired)),
            ApprovalEffect::Withdrawn { pending } if pending == id => {
                (Change::Withdrawn, Some(Verdict::Withdrawn))
            }
            ApprovalEffect::Superseded { successor } => {
                let Command::Escalate { approver, .. } = command else {
                    return None;
                };
                let next = GatingPendingEntry {
                    pending_id: successor.clone(),
                    requested_approver: Some(approver),
                    approval_route_id: None,
                    approval_delivery_id: None,
                    created_at_ms: now,
                    ..entry.clone()
                };
                chain.request_digest = request_digest(&next, &chain.request_mob, chain.opened_ms)?;
                self.by_hop.insert(successor.clone(), action.clone());
                chain.hops.push(successor);
                (Change::Superseded(Box::new(next)), None)
            }
            ApprovalEffect::Withdrawn { .. }
            | ApprovalEffect::Admitted { .. }
            | ApprovalEffect::AtCapacity => return None,
        };
        self.deadlines
            .remove(&(entry.deadline_at_ms, id.to_owned()));
        self.pending.remove(id);
        self.order.retain(|candidate| candidate != id);
        self.edits.changed(&action);
        chain.end = end;
        if let Change::Superseded(next) = &change {
            self.insert_payload((**next).clone());
        } else if !chain.promotion
            && !chain
                .publication
                .as_ref()
                .is_some_and(Publication::unfinished)
        {
            self.retain_recent(action);
        }
        Some(change)
    }

    fn retain_recent(&mut self, action: String) {
        self.edits.appended(&action);
        self.ledger.recent.push_back(action);
        if self.ledger.recent.len() > CLOSED_LIMIT
            && let Some(old) = self.ledger.recent.pop_front()
            && let Some(expired) = self.ledger.chains.remove(&old)
        {
            self.edits.removed(&old);
            for id in expired.hops {
                self.by_hop.remove(&id);
            }
        }
    }

    pub(super) fn committed_notice(&mut self, action: &str, id: &str, committed: bool) -> bool {
        let current = committed
            && self.pending.get(id).is_some_and(|entry| {
                entry.action_id == action && entry.deadline_at_ms > gating_time_ms()
            });
        let Some(chain) = self.ledger.chains.get_mut(action) else {
            return false;
        };
        self.edits.changed(action);
        let effect = chain.notice_step(
            NoticeInput::Commit {
                pending: id.to_owned(),
                current,
            },
            None,
        );
        if effect == Some(NoticeEffect::Abandoned) {
            self.unsettled_notices -= 1;
            if chain.end.is_some() && !chain.promotion {
                self.retain_recent(action.to_owned());
            }
        }
        effect == Some(NoticeEffect::Publish)
    }

    pub(super) fn finish_notice(
        &mut self,
        action: &str,
        id: &str,
        result: &Result<DeliveryRecord, DeliverySendError>,
    ) -> Option<&'static str> {
        let pending = id.to_owned();
        let delivery = result
            .as_ref()
            .ok()
            .map(|record| record.delivery_id.clone());
        let input = match result {
            Ok(DeliveryRecord {
                status: DeliveryStatus::Sent,
                ..
            }) => NoticeInput::Accept { pending },
            Ok(DeliveryRecord {
                status: DeliveryStatus::Failed,
                ..
            }) => NoticeInput::Refuse { pending },
            Ok(DeliveryRecord {
                status: DeliveryStatus::Unconfirmed,
                ..
            })
            | Err(DeliverySendError::MobRetired) => NoticeInput::Lost { pending },
            Err(_) => NoticeInput::NoEntry { pending },
        };
        let chain = self.ledger.chains.get_mut(action)?;
        self.edits.changed(action);
        let disposition = match chain.notice_step(input, delivery.clone())? {
            NoticeEffect::Accepted => {
                if let Some(entry) = self.pending.get_mut(id) {
                    entry.approval_delivery_id = delivery;
                }
                "acknowledged"
            }
            NoticeEffect::Refused => "not_delivered",
            NoticeEffect::Unknown => "unknown",
            NoticeEffect::Abandoned => "not_sent",
            NoticeEffect::Reserved | NoticeEffect::Publish => return None,
        };
        if chain.end.is_some() && !chain.promotion {
            self.retain_recent(action.to_owned());
        }
        self.unsettled_notices -= 1;
        Some(disposition)
    }

    /// Retire the durable proof only after its dependent consumer has
    /// applied the terminal result. Following a successor still needs it.
    pub(super) fn consumed(&mut self, id: &str) -> bool {
        let Some(action) = self.by_hop.get(id) else {
            return false;
        };
        let Some(chain) = self.ledger.chains.get_mut(action) else {
            return false;
        };
        if !chain.promotion
            || chain.hops.last().is_none_or(|last| last != id)
            || chain.end.is_none()
        {
            return false;
        }
        self.edits.changed(action);
        chain.promotion = false;
        self.promotions -= 1;
        if !chain
            .publication
            .as_ref()
            .is_some_and(Publication::unfinished)
        {
            self.retain_recent(action.clone());
        }
        true
    }

    /// A v1/v2 snapshot has no ledger. Follow only unambiguous edges of
    /// this exact action. Absent evidence stays absent. A surviving hop
    /// can always be withdrawn directly by the host.
    fn import(snapshot: &GatingStateSnapshot) -> Result<Ledger, GatingStateRestoreError> {
        use GatingStateRestoreError::InvalidSnapshot;
        let mut ledger = Ledger::default();
        let mut requests = BTreeMap::new();
        let mut historical_actions = BTreeMap::new();
        let mut predecessor = BTreeMap::new();
        // Old builds retained only a suffix. Missing evidence is allowed.
        // Two actions sharing an ID, or two ends of one request, are not.
        for row in &snapshot.audit {
            let Some(id) = row.pending_id.as_deref() else {
                continue;
            };
            if historical_actions
                .insert(id, &row.action_id)
                .is_some_and(|action| action != &row.action_id)
            {
                return Err(InvalidSnapshot("ambiguous legacy action"));
            }
            if row.event_type == "pending_created" {
                let named = match row.detail.get("requested_approver") {
                    None | Some(Value::Null) => None,
                    Some(Value::String(name)) => Some(name.as_str()),
                    _ => return Err(InvalidSnapshot("invalid legacy approver")),
                };
                if requests.insert(id, named).is_some() {
                    return Err(InvalidSnapshot("duplicate legacy request"));
                }
            }
        }
        for row in &snapshot.audit {
            let Some(id) = row.pending_id.as_deref() else {
                continue;
            };
            let verdict = match row.event_type.as_str() {
                "approval_decided" => LegacyVerdict::Approved(match requests.get(id) {
                    None => GatingRecordedApproval::RequestNotOnRecord,
                    Some(named) => classify_approval(
                        *named,
                        row.detail.get("approver_id").and_then(Value::as_str),
                    ),
                }),
                "rejection_decided" => LegacyVerdict::Rejected,
                "escalation_decided" => {
                    let next = row
                        .detail
                        .get("next_pending_id")
                        .and_then(Value::as_str)
                        .ok_or(InvalidSnapshot("missing legacy successor"))?;
                    if !valid_snapshot_id(snapshot, next, "gate-pending-")
                        || historical_actions
                            .get(next)
                            .is_some_and(|action| **action != row.action_id)
                        || predecessor.insert(next, (id, &row.action_id)).is_some()
                    {
                        return Err(InvalidSnapshot("ambiguous legacy successor"));
                    }
                    LegacyVerdict::Escalated(next.to_owned())
                }
                "timeout_fallback" => LegacyVerdict::Expired,
                "request_withdrawn" => LegacyVerdict::Withdrawn,
                _ => continue,
            };
            if ledger
                .imported_ends
                .insert(
                    id.to_owned(),
                    LegacyEnd {
                        action: row.action_id.clone(),
                        verdict,
                    },
                )
                .is_some()
            {
                return Err(InvalidSnapshot("duplicate legacy verdict"));
            }
        }
        for entry in &snapshot.pending {
            let mut hops = vec![entry.pending_id.clone()];
            let mut next = entry.pending_id.as_str();
            if historical_actions
                .get(next)
                .is_some_and(|action| **action != entry.action_id)
            {
                return Err(InvalidSnapshot("ambiguous legacy membership"));
            }
            while let Some((prior, action)) = predecessor.get(next) {
                if **action != entry.action_id || hops.iter().any(|id| id.as_str() == *prior) {
                    return Err(InvalidSnapshot("ambiguous legacy escalation"));
                }
                hops.push((*prior).to_owned());
                next = prior;
            }
            hops.reverse();
            let opened_ms = snapshot
                .audit
                .iter()
                .find(|row| row.action_id == entry.action_id && gating_row_is_an_evaluations(row))
                .map(|row| row.timestamp_ms.min(entry.created_at_ms));
            let request_mob = GatingRequestMob::of_action(&snapshot.audit, &entry.action_id);
            for id in &hops {
                ledger.imported_ends.remove(id);
            }
            let chain = Chain {
                hops,
                request_digest: request_digest(entry, &request_mob, opened_ms)
                    .ok_or(InvalidSnapshot("cannot bind legacy request"))?,
                opened_ms,
                request_mob,
                deadline_ms: entry.deadline_at_ms,
                promotion: false,
                publication: None,
                context: None,
                end: None,
            };
            if ledger
                .chains
                .insert(entry.action_id.clone(), chain)
                .is_some()
            {
                return Err(InvalidSnapshot("duplicate active action"));
            }
        }
        Ok(ledger)
    }

    pub(super) fn restore(
        snapshot: &GatingStateSnapshot,
        frozen: bool,
        edits: rows::Edits,
    ) -> Result<Self, GatingStateRestoreError> {
        use GatingStateRestoreError::InvalidSnapshot;
        let ledger = match (snapshot.version, &snapshot.protocol) {
            (1 | 2, None) => Self::import(snapshot)?,
            (3, Some(ledger)) => ledger.clone(),
            _ => return Err(InvalidSnapshot("missing or unexpected approval ledger")),
        };
        let mut book = Self {
            edits,
            ledger,
            ..Self::default()
        };
        let recent = book.ledger.recent.iter().collect::<BTreeSet<_>>();
        if recent.len() != book.ledger.recent.len()
            || recent.len() > CLOSED_LIMIT
            || recent
                .iter()
                .any(|id| !book.ledger.chains.contains_key(*id))
            || book.ledger.imported_ends.len() > GATING_AUDIT_MAX_RETAINED
        {
            return Err(InvalidSnapshot("invalid approval retention"));
        }
        // The typed v3 representation makes a bare approval without
        // evidence unrepresentable. Check identities before accepting a
        // partial history. A successor may have aged out of an old audit.
        let mut successors = BTreeSet::new();
        for (id, end) in &book.ledger.imported_ends {
            if !valid_snapshot_id(snapshot, id, "gate-pending-")
                || !valid_snapshot_id(snapshot, &end.action, "gate-action-")
                || book.ledger.chains.contains_key(&end.action)
            {
                return Err(InvalidSnapshot("invalid legacy proof identity"));
            }
            if let LegacyVerdict::Escalated(next) = &end.verdict
                && (!valid_snapshot_id(snapshot, next, "gate-pending-")
                    || id == next
                    || !successors.insert(next)
                    || book
                        .ledger
                        .imported_ends
                        .get(next)
                        .is_some_and(|tail| tail.action != end.action))
            {
                return Err(InvalidSnapshot("invalid legacy successor"));
            }
        }
        // Each successor has at most one predecessor, so detecting cycles
        // in the retained suffix is linear in its number of links.
        let mut reached = BTreeSet::new();
        for id in book
            .ledger
            .imported_ends
            .keys()
            .filter(|id| !successors.contains(*id))
        {
            let mut current = id;
            while let Some(end) = book.ledger.imported_ends.get(current) {
                if !reached.insert(current) {
                    return Err(InvalidSnapshot("cyclic legacy proof"));
                }
                let LegacyVerdict::Escalated(next) = &end.verdict else {
                    break;
                };
                current = next;
            }
        }
        if reached.len() != book.ledger.imported_ends.len() {
            return Err(InvalidSnapshot("unreachable legacy proof"));
        }
        let mut recovered = Vec::new();
        let mut active = 0;
        for (action, chain) in &mut book.ledger.chains {
            if !valid_snapshot_id(snapshot, action, "gate-action-")
                || chain.recover().is_none()
                || matches!(&chain.end,Some(Verdict::Approved{approver,requested})
                    if classify_approval(requested.as_deref(),Some(approver))!=GatingRecordedApproval::AsRequested)
                || chain.opened_ms.is_some_and(|at| at > chain.deadline_ms)
                || matches!(&chain.request_mob,GatingRequestMob::Named(mob) if mob.as_str().trim().is_empty())
            {
                return Err(InvalidSnapshot("invalid approval state"));
            }
            for hop in &chain.hops {
                if !valid_snapshot_id(snapshot, hop, "gate-pending-")
                    || book.ledger.imported_ends.contains_key(hop)
                    || successors.contains(hop)
                    || book.by_hop.insert(hop.clone(), action.clone()).is_some()
                {
                    return Err(InvalidSnapshot("duplicate or invalid approval identity"));
                }
            }
            if chain.promotion || (snapshot.version < 3 && chain.end.is_none()) {
                book.restored_consumers.insert(action.clone());
            }
            book.promotions += usize::from(chain.promotion);
            active += usize::from(chain.end.is_none());
            let unfinished = chain
                .publication
                .as_ref()
                .is_some_and(Publication::unfinished);
            if recent.contains(action) != chain.recent() {
                return Err(InvalidSnapshot("inconsistent approval retention"));
            }
            if unfinished != chain.context.is_some()
                || chain.context.as_ref().is_some_and(|ctx| {
                    ctx.route_id.is_empty()
                        || ctx.origin.as_ref().is_some_and(|o| !valid_gating_origin(o))
                })
            {
                return Err(InvalidSnapshot("invalid notice context"));
            }
            book.unsettled_notices += usize::from(unfinished && frozen);
            if unfinished && !frozen {
                book.edits.changed(action);
                let pending = chain
                    .hops
                    .first()
                    .cloned()
                    .ok_or(InvalidSnapshot("missing notice key"))?;
                let context = chain
                    .context
                    .take()
                    .ok_or(InvalidSnapshot("missing notice context"))?;
                let outcome = chain.outcome();
                book.interrupted.push(Interrupted {
                    action: action.clone(),
                    id: pending.clone(),
                    context,
                    outcome,
                });
                if chain.notice_step(NoticeInput::Lost { pending }, None)
                    != Some(NoticeEffect::Unknown)
                {
                    return Err(InvalidSnapshot("invalid notification obligation"));
                }
                if chain.end.is_some() && !chain.promotion {
                    recovered.push(action.clone());
                }
            }
        }
        if book.promotions > PROMOTION_LIMIT
            || active != snapshot.pending.len()
            || book.unsettled_notices + book.interrupted.len() > GATING_PENDING_MAX_RETAINED
        {
            return Err(InvalidSnapshot("incomplete approval ledger"));
        }
        for action in recovered {
            book.retain_recent(action);
        }
        for entry in &snapshot.pending {
            let Some(chain) = book.ledger.chains.get(&entry.action_id) else {
                return Err(InvalidSnapshot("missing active approval"));
            };
            if chain.end.is_some()
                || chain.deadline_ms != entry.deadline_at_ms
                || chain.hops.last() != Some(&entry.pending_id)
                || request_digest(entry, &chain.request_mob, chain.opened_ms).as_ref()
                    != Some(&chain.request_digest)
                || chain.publication.as_ref().is_some_and(|notice| {
                    let delivered = match notice {
                        Publication::Acknowledged(id) if chain.hops.len() == 1 => Some(id),
                        _ => None,
                    };
                    entry.approval_delivery_id.as_ref() != delivered
                })
            {
                return Err(InvalidSnapshot("inconsistent active approval"));
            }
            // The stored row already has a position. Only actual
            // changes during recovery need a new write.
            book.index_payload(entry.clone());
        }
        Ok(book)
    }

    #[cfg(test)]
    #[allow(dead_code, reason = "Used only in one of the split unit test builds")]
    pub(super) fn set_deadline_for_test(&mut self, id: &str, deadline: u64) {
        if let Some(entry) = self.pending.get_mut(id) {
            self.deadlines
                .remove(&(entry.deadline_at_ms, id.to_owned()));
            entry.deadline_at_ms = deadline;
            self.edits.changed(&entry.action_id);
            if let Some(chain) = self.ledger.chains.get_mut(&entry.action_id) {
                chain.deadline_ms = deadline;
                chain.request_digest =
                    request_digest(entry, &chain.request_mob, chain.opened_ms).unwrap_or_default();
            }
            self.deadlines.insert((deadline, id.to_owned()));
        }
    }
}

#[cfg(test)]
#[allow(dead_code, reason = "Used only in one of the split unit test builds")]
impl GatingStateSnapshot {
    pub(crate) fn sync_deadlines_for_test(&mut self) {
        let Some(ledger) = self.protocol.as_mut() else {
            return;
        };
        for entry in &self.pending {
            if let Some(chain) = ledger.chains.get_mut(&entry.action_id) {
                chain.deadline_ms = entry.deadline_at_ms;
                chain.request_digest =
                    request_digest(entry, &chain.request_mob, chain.opened_ms).unwrap_or_default();
            }
        }
    }

    pub(crate) fn as_v2_for_test(&mut self) {
        self.version = 2;
        self.protocol = None;
    }
}
