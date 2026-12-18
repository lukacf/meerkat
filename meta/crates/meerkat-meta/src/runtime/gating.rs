//! Gating subsystem — policy evaluation, audit logging, and module-backed decisions.

use super::module_boundary::{
    CORE_MODULE_MCP_TIMEOUT, MEMORY_CONFLICT_READ_MCP_TOOL, call_module_mcp_tool_json,
    mcp_required_error, module_uses_mcp,
};
use super::*;

mod lookups;
mod machine;
mod notice;
mod protocol;

pub(crate) use protocol::Encoder as GatingSnapshotEncoder;
pub(crate) use protocol::rows::{Delta as GatingDelta, Edits as GatingEdits};
use protocol::{Admission, Change, Command};
pub(super) use protocol::{Book, Ledger, rows};

pub(crate) struct ApprovalIntent {
    pub(crate) entry: GatingPendingEntry,
    pub(crate) request: DeliverySendRequest,
}

/// The event type of the audit entry gating leaves when it cannot read
/// whether a memory conflict applies. Its `detail.error` is the failed
/// read's error text.
pub(crate) const MEMORY_CONFLICT_LOOKUP_FAILED_EVENT: &str = "memory_conflict_lookup_failed";

/// The `kind` of the delivery payload that notifies an approval route's
/// recipient of a pending request. The payload carries the request's id
/// and action text.
pub(crate) const APPROVAL_NOTIFICATION_KIND: &str = "gating_approval_request";

/// The key, in an audit row's `detail`, of the mob a request with no origin
/// was made for. A row carries this field only when the request names a
/// mob beside the launch mob. Later rows use the action's binding.
pub(crate) const GATING_REQUEST_MOB_KEY: &str = "request_mob_id";

/// The mob a gating request with no origin was made for. New requests
/// record it directly. Only legacy imports and audit display infer it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) enum GatingRequestMob {
    /// A row an evaluation writes is retained and no row names a mob: the
    /// launch mob's request, as every request was before a host served a
    /// second mob.
    Launch,
    /// A row names this mob ([`GATING_REQUEST_MOB_KEY`]).
    Named(meerkat_mob::MobId),
    /// No row that would tell is retained: neither a row that names a mob
    /// nor a row an evaluation writes. The audit keeps its newest rows.
    NotKnown,
}

impl GatingRequestMob {
    /// What is known of an action's request mob once the row `entry` of
    /// that action is read, given what its rows read before told.
    pub(crate) fn told_by(self, entry: &GatingAuditEntry) -> Self {
        if let Self::Named(mob_id) = self {
            return Self::Named(mob_id);
        }
        if let Some(mob_id) = entry
            .detail
            .get(GATING_REQUEST_MOB_KEY)
            .and_then(Value::as_str)
        {
            return Self::Named(meerkat_mob::MobId::from(mob_id));
        }
        if gating_row_is_an_evaluations(entry) {
            return Self::Launch;
        }
        self
    }

    /// The request mob of the action `action_id`, as the rows `audit` tell
    /// it.
    fn of_action(audit: &[GatingAuditEntry], action_id: &str) -> Self {
        audit
            .iter()
            .filter(|entry| entry.action_id == action_id)
            .fold(Self::NotKnown, Self::told_by)
    }
}

/// Whether `entry` is a row an evaluation writes for its action: one of
/// the evaluation's own event types, and never the pending row of an
/// escalation successor, which a decision writes.
pub(crate) fn gating_row_is_an_evaluations(entry: &GatingAuditEntry) -> bool {
    match entry.event_type.as_str() {
        "evaluated" | "conflict_blocked" | MEMORY_CONFLICT_LOOKUP_FAILED_EVENT => true,
        "pending_created" => entry.detail.get("escalated_from_pending_id").is_none(),
        _ => false,
    }
}

/// Name the request mob `mob_id` in an audit row's `detail`.
fn name_gating_request_mob(detail: &mut Value, mob_id: &str) {
    if detail.is_null() {
        *detail = Value::Object(serde_json::Map::new());
    }
    // A detail that is no object carries no key.
    if let Value::Object(detail) = detail {
        detail.insert(
            GATING_REQUEST_MOB_KEY.to_string(),
            Value::String(mob_id.to_string()),
        );
    }
}

fn valid_gating_origin(origin: &GatingOrigin) -> bool {
    !origin.identity.trim().is_empty()
        // The mob is half of the member's key: a blank one names no mob, and
        // is never read as the default mob.
        && origin
            .mob_id
            .as_ref()
            .is_none_or(|mob_id| !mob_id.as_str().trim().is_empty())
        && origin
            .conversation_id
            .as_deref()
            .is_none_or(|value| !value.trim().is_empty())
        && origin
            .interaction_id
            .as_deref()
            .is_none_or(|value| !value.trim().is_empty())
}

fn valid_gating_epoch(epoch: &str) -> bool {
    epoch.len() == 32
        && epoch
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

/// A gate identity in one of its two canonical forms.
enum GatingIdForm<'a> {
    /// `gate-<kind>-<sequence>`, minted before owner epochs.
    Legacy(u64),
    /// `gate-<kind>-v2-<epoch>-<sequence>`.
    Epoch { epoch: &'a str, sequence: u64 },
}

fn parse_gating_id<'a>(value: &'a str, prefix: &str) -> Option<GatingIdForm<'a>> {
    let canonical = |digits: &str| {
        digits
            .parse::<u64>()
            .ok()
            .filter(|sequence| digits == format!("{sequence:06}"))
    };
    let rest = value.strip_prefix(prefix)?;
    match rest
        .strip_prefix(GATING_ID_FORMAT)
        .and_then(|rest| rest.strip_prefix('-'))
    {
        Some(rest) => {
            let (epoch, digits) = rest.split_once('-')?;
            if !valid_gating_epoch(epoch) {
                return None;
            }
            Some(GatingIdForm::Epoch {
                epoch,
                sequence: canonical(digits)?,
            })
        }
        None => canonical(rest).map(GatingIdForm::Legacy),
    }
}

/// Whether `pending_id` is a pre-epoch sequential pending ID
/// (`gate-pending-<sequence>`). Every restart of an unpersisted owner
/// reissued those IDs, so one does not identify a single decision.
pub(crate) fn is_legacy_sequential_pending_id(pending_id: &str) -> bool {
    matches!(
        parse_gating_id(pending_id, "gate-pending-"),
        Some(GatingIdForm::Legacy(_))
    )
}

fn valid_snapshot_id(snapshot: &GatingStateSnapshot, value: &str, prefix: &str) -> bool {
    let legacy = snapshot.version == 1;
    match parse_gating_id(value, prefix) {
        Some(GatingIdForm::Legacy(sequence)) => !legacy || sequence < snapshot.next_sequence,
        Some(GatingIdForm::Epoch { epoch, sequence }) => {
            !legacy
                && (snapshot.owner_epoch.as_deref() != Some(epoch)
                    || sequence < snapshot.next_sequence)
        }
        None => false,
    }
}

fn validate_gating_snapshot(snapshot: &GatingStateSnapshot) -> Result<(), GatingStateRestoreError> {
    use GatingStateRestoreError::InvalidSnapshot;
    let legacy = match snapshot.version {
        1 => true,
        2 | 3 => false,
        version => return Err(GatingStateRestoreError::UnsupportedVersion(version)),
    };
    match snapshot.owner_epoch.as_deref() {
        Some(_) if legacy => {
            return Err(InvalidSnapshot("version 1 snapshot names an owner epoch"));
        }
        Some(epoch) if !valid_gating_epoch(epoch) => {
            return Err(InvalidSnapshot("invalid owner epoch"));
        }
        _ => {}
    }
    if snapshot.pending.len() > GATING_PENDING_MAX_RETAINED
        || snapshot.audit.len() > GATING_AUDIT_MAX_RETAINED
    {
        return Err(InvalidSnapshot("retention bounds exceeded"));
    }
    if legacy
        && snapshot
            .next_sequence
            .checked_add(snapshot.pending.len() as u64 + 1)
            .is_none()
    {
        return Err(InvalidSnapshot("sequence is exhausted"));
    }
    // A version 1 snapshot holds only its own sequential IDs, all below its
    // frontier. A version 2 snapshot may also hold restored legacy IDs and
    // IDs of earlier owners; only the exporting owner's IDs have a frontier.
    let valid_id = |value: &str, prefix: &str| valid_snapshot_id(snapshot, value, prefix);
    let mut pending_ids = BTreeSet::new();
    for entry in &snapshot.pending {
        if !valid_id(&entry.pending_id, "gate-pending-")
            || !valid_id(&entry.action_id, "gate-action-")
            || !pending_ids.insert(entry.pending_id.as_str())
        {
            return Err(InvalidSnapshot("invalid or duplicate pending ID"));
        }
        if !matches!(entry.risk_tier, GatingRiskTier::R3)
            || entry.deadline_at_ms < entry.created_at_ms
        {
            return Err(InvalidSnapshot("invalid pending policy or deadline"));
        }
        if entry
            .origin
            .as_ref()
            .is_some_and(|origin| !valid_gating_origin(origin))
        {
            return Err(InvalidSnapshot("invalid pending origin"));
        }
    }
    let mut audit_ids = BTreeSet::new();
    for entry in &snapshot.audit {
        if !valid_id(&entry.audit_id, "gate-audit-")
            || !valid_id(&entry.action_id, "gate-action-")
            || !audit_ids.insert(entry.audit_id.as_str())
            || entry
                .pending_id
                .as_deref()
                .is_some_and(|id| !valid_id(id, "gate-pending-"))
        {
            return Err(InvalidSnapshot("invalid or duplicate audit ID"));
        }
        if entry
            .pending_id
            .as_deref()
            .is_some_and(|id| pending_ids.contains(id))
            && matches!(
                entry.event_type.as_str(),
                "approval_decided"
                    | "rejection_decided"
                    | "escalation_decided"
                    | "timeout_fallback"
                    | "request_withdrawn"
            )
        {
            return Err(InvalidSnapshot("resolved request is also pending"));
        }
        if let Some(value) = entry.detail.get("origin").filter(|value| !value.is_null()) {
            let origin = serde_json::from_value::<GatingOrigin>(value.clone())
                .map_err(|_| InvalidSnapshot("invalid audit origin"))?;
            if !valid_gating_origin(&origin) {
                return Err(InvalidSnapshot("invalid audit origin"));
            }
        }
    }
    Ok(())
}

/// The `fallback_reason` of the safe draft a frozen owner answers an
/// evaluation with ([`MetaRuntimeHandle::freeze_gating`]): the launch does
/// not speak for its composition. It is the name the RPC surfaces refuse a
/// candidate's changes under.
const GATING_FROZEN_FALLBACK_REASON: &str = "candidate_launch";

impl GatingStateSnapshot {
    /// How many of this state's pending approvals are past their deadline
    /// now, by the clock a gating owner judges a deadline with: the ones an
    /// owner restored from it resolves as timed out at its restore.
    pub(crate) fn pending_past_deadline(&self) -> usize {
        let now_ms = gating_time_ms();
        self.pending
            .iter()
            .filter(|entry| now_ms >= entry.deadline_at_ms)
            .count()
    }
}

impl MetaRuntimeHandle {
    /// Export canonical gating state after applying owner timeout transitions.
    pub fn gating_state_snapshot(&mut self) -> GatingStateSnapshot {
        self.refresh_gating_timeouts();
        self.flush_gating_notices();
        GatingStateSnapshot {
            version: 3,
            protocol: Some(self.gates.snapshot()),
            owner_epoch: self.gating_epoch.clone(),
            next_sequence: self.gating_sequence,
            pending: self.gates.ordered().cloned().collect(),
            audit: self.gating_audit.clone(),
        }
    }

    /// Freeze this owner, for a launch that does not speak for its
    /// composition: from here on it holds the gating state it is restored
    /// from and changes none of it.
    ///
    /// It applies no deadline: an approval past its deadline stays pending
    /// in its reads, as the stored state holds it, and no notice of a
    /// timeout goes out. It gives no evaluation: one asked of it answers a
    /// safe draft whose fallback reason is `candidate_launch`, and is
    /// recorded nowhere. And it gives up its epoch, so it mints no gate
    /// identity: a decision or a withdrawal is refused
    /// ([`GatingIdUnavailable::EpochUnavailable`]) and leaves the request
    /// pending. The launch that speaks for the composition resolves what a
    /// frozen owner left.
    pub(crate) fn freeze_gating(&mut self) {
        self.gating_frozen = true;
        self.gating_epoch = None;
    }

    /// Restore trusted host persistence before any gating action is evaluated.
    /// Validation is atomic, and expired entries resolve through the existing
    /// owner timeout path instead of becoming silently approved or renewed
    /// (the owner of a launch that does not speak for its composition is
    /// frozen and leaves them pending).
    /// Restored IDs stay as they are; this owner keeps minting under its own
    /// epoch and never continues the snapshot's sequence.
    pub fn restore_gating_state(
        &mut self,
        snapshot: GatingStateSnapshot,
    ) -> Result<(), GatingStateRestoreError> {
        self.restore_gating_rows(snapshot, GatingEdits::default())
    }

    /// Only the SQLite read that supplied this snapshot knows the row
    /// positions. A document import always starts a new projection.
    pub(crate) fn restore_gating_rows(
        &mut self,
        snapshot: GatingStateSnapshot,
        edits: GatingEdits,
    ) -> Result<(), GatingStateRestoreError> {
        if self.gating_sequence != 0 || !self.gates.pristine() || !self.gating_audit.is_empty() {
            return Err(GatingStateRestoreError::RuntimeNotPristine);
        }
        validate_gating_snapshot(&snapshot)?;
        self.gates = Book::restore(&snapshot, self.gating_frozen, edits)?;
        self.gating_audit = snapshot.audit;
        for protocol::Interrupted {
            action,
            id,
            context,
            outcome,
        } in self.gates.take_interrupted()
        {
            let result = self.append_gating_audit(GatingAuditEntry {
                audit_id: String::new(),
                timestamp_ms: 0,
                event_type: "approval_notification".into(),
                action_id: action,
                pending_id: Some(id),
                actor_id: context.actor_id,
                risk_tier: GatingRiskTier::R3,
                outcome,
                detail: serde_json::json!({
                    "disposition":"unknown",
                    "approval_notification_error":"interrupted",
                    "approval_route_id":context.route_id,
                    "origin":context.origin,
                }),
            });
            if result.is_err() {
                tracing::warn!("recovered notice audit unavailable");
            }
        }
        self.refresh_gating_timeouts();
        // A launch restores before any observer of resolutions exists. The
        // notices of the timeouts just applied are held for the first
        // observer, not delivered to nobody.
        if self.gating_resolution_observers.is_empty() {
            self.gating_notices_held
                .append(&mut self.gating_notice_queue);
        } else {
            self.flush_gating_notices();
        }
        Ok(())
    }

    /// Whether this owner can mint `count` more gate identities.
    fn gating_ids_available(&self, count: u64) -> Result<(), GatingIdUnavailable> {
        if self.gating_epoch.is_none() {
            return Err(GatingIdUnavailable::EpochUnavailable);
        }
        self.gating_sequence
            .checked_add(count)
            .map(|_| ())
            .ok_or(GatingIdUnavailable::SequenceExhausted)
    }
    /// Build the next ID under the owner lock. A guarded command
    /// advances the sequence only if it accepts that ID.
    fn next_gating_id(&self, kind: &str) -> Result<(String, u64), GatingIdUnavailable> {
        let epoch = self
            .gating_epoch
            .as_deref()
            .ok_or(GatingIdUnavailable::EpochUnavailable)?;
        let sequence = self.gating_sequence;
        let next = sequence
            .checked_add(1)
            .ok_or(GatingIdUnavailable::SequenceExhausted)?;
        Ok((
            format!("gate-{kind}-{GATING_ID_FORMAT}-{epoch}-{sequence:06}"),
            next,
        ))
    }

    fn mint_gating_id(&mut self, kind: &str) -> Result<String, GatingIdUnavailable> {
        let (id, next) = self.next_gating_id(kind)?;
        self.gating_sequence = next;
        Ok(id)
    }

    fn append_gating_audit(&mut self, entry: GatingAuditEntry) -> Result<(), GatingIdUnavailable> {
        let audit_id = self.mint_gating_id("audit")?;
        self.record_gating_audit(audit_id, entry);
        Ok(())
    }
    fn record_gating_audit(&mut self, audit_id: String, mut entry: GatingAuditEntry) {
        entry.audit_id = audit_id;
        entry.timestamp_ms = gating_time_ms();
        if let Some((_, GatingRequestMob::Named(mob))) = self.gates.binding(&entry.action_id) {
            name_gating_request_mob(&mut entry.detail, mob.as_str());
        }
        self.gating_revision = self.gating_revision.saturating_add(1);
        // A wake only; readers pull what changed through the audit cursor.
        let _ = self.gating_changes.send(());
        self.gating_audit.push(entry);
        while self.gating_audit.len() > GATING_AUDIT_MAX_RETAINED {
            self.gating_audit.remove(0);
        }
    }
    fn refresh_gating_timeouts(&mut self) {
        self.refresh_gating_timeouts_at(gating_time_ms());
    }

    /// Apply expiry as of `now_ms`. A decision uses the same instant for its
    /// expiry check and its own timestamps, so an escalation successor can
    /// never be created after the deadline it inherits. A frozen owner
    /// applies none ([`Self::freeze_gating`]).
    fn refresh_gating_timeouts_at(&mut self, now_ms: u64) {
        if self.gating_frozen {
            return;
        }
        while let Some(expired_entry) = self.gates.due(now_ms).cloned() {
            let pending_id = expired_entry.pending_id.clone();
            // Without an audit identity the expiry cannot be recorded, so the
            // entry stays pending; deciding it is refused the same way.
            let audit_id = match self.mint_gating_id("audit") {
                Ok(audit_id) => audit_id,
                Err(unavailable) => {
                    tracing::warn!(%pending_id, %unavailable, "gating timeout not recorded");
                    return;
                }
            };
            if !matches!(
                self.gates.change(&pending_id, Command::Expire, now_ms),
                Some(Change::Expired)
            ) {
                tracing::error!("approval owner rejected its indexed deadline");
                return;
            }
            self.record_gating_audit(
                audit_id,
                GatingAuditEntry {
                    audit_id: String::new(),
                    timestamp_ms: 0,
                    event_type: "timeout_fallback".to_string(),
                    action_id: expired_entry.action_id.clone(),
                    pending_id: Some(pending_id.clone()),
                    actor_id: expired_entry.actor_id,
                    risk_tier: expired_entry.risk_tier,
                    outcome: GatingOutcome::SafeDraft,
                    detail: serde_json::json!({
                        "fallback": "safe_draft",
                        "reason": "approval_timeout",
                        "origin": expired_entry.origin,
                    }),
                },
            );
            self.gating_notice_queue.push(GatingResolutionNotice {
                pending_id,
                action_id: expired_entry.action_id,
                approved: false,
                next_pending_id: None,
                cause: "timeout_fallback".to_string(),
            });
        }
    }

    fn parse_memory_conflict_mcp_response(
        response: Value,
    ) -> Result<Option<MemoryConflictSignal>, RuntimeBoundaryError> {
        let candidate = response
            .as_object()
            .and_then(|payload| payload.get("conflict"))
            .cloned()
            .unwrap_or(response);
        if candidate.is_null() {
            return Ok(None);
        }
        serde_json::from_value::<MemoryConflictSignal>(candidate)
            .map(Some)
            .map_err(|error| {
                RuntimeBoundaryError::Mcp(McpBoundaryError::InvalidToolPayload {
                    module_id: "memory".to_string(),
                    tool: MEMORY_CONFLICT_READ_MCP_TOOL.to_string(),
                    reason: error.to_string(),
                })
            })
    }

    fn gating_memory_conflict_for_reference(
        &self,
        entity: Option<&str>,
        topic: Option<&str>,
    ) -> Result<Option<MemoryConflictSignal>, RuntimeBoundaryError> {
        if !self.is_module_loaded("memory") {
            return Ok(self.memory_conflict_for_reference(entity, topic));
        }

        let Some((memory_module, pre_spawn)) = self.module_and_prespawn("memory") else {
            return Err(mcp_required_error("memory", MEMORY_CONFLICT_READ_MCP_TOOL));
        };
        if !module_uses_mcp(memory_module, pre_spawn) {
            return Err(mcp_required_error("memory", MEMORY_CONFLICT_READ_MCP_TOOL));
        }

        let response = call_module_mcp_tool_json(
            memory_module,
            pre_spawn,
            MEMORY_CONFLICT_READ_MCP_TOOL,
            &serde_json::json!({
                "entity": entity,
                "topic": topic,
            }),
            CORE_MODULE_MCP_TIMEOUT,
        )?;
        Self::parse_memory_conflict_mcp_response(response)
    }

    pub fn evaluate_gating_action(
        &mut self,
        request: GatingEvaluateRequest,
    ) -> GatingEvaluateResult {
        self.evaluate_gating_action_of_mob(request, None)
    }

    /// Evaluate a request that has no origin and was made for the mob
    /// `request_mob`: a mob the host serves beside its launch mob, or none
    /// for the launch mob. The gating owner is the host's, one for every
    /// mob it serves, so a request for another mob names that mob on every
    /// audit row its evaluation writes ([`GATING_REQUEST_MOB_KEY`]): the
    /// console shows and takes such a request only from a caller who may
    /// address that mob. A request for the launch mob is written as it
    /// always was.
    pub(crate) fn evaluate_gating_action_of_mob(
        &mut self,
        request: GatingEvaluateRequest,
        request_mob: Option<&meerkat_mob::MobId>,
    ) -> GatingEvaluateResult {
        self.evaluate_gating_action_as(request, None, request_mob)
    }

    /// Evaluate at a trusted host action boundary with optional conversation
    /// provenance. Callers must derive origin from their authenticated action
    /// context. The ordinary RPC method never accepts an origin claim.
    pub fn evaluate_gating_action_with_origin(
        &mut self,
        request: GatingEvaluateRequest,
        origin: Option<GatingOrigin>,
    ) -> GatingEvaluateResult {
        self.evaluate_gating_action_as(request, origin, None)
    }

    fn evaluate_gating_action_as(
        &mut self,
        request: GatingEvaluateRequest,
        origin: Option<GatingOrigin>,
        request_mob: Option<&meerkat_mob::MobId>,
    ) -> GatingEvaluateResult {
        let (result, intent) =
            self.prepare_gating_action(request, origin, request_mob, false, None);
        if let Some(intent) = intent
            && self.commit_approval_notice(&intent, true)
        {
            let sent = self.send_delivery(intent.request);
            self.finish_approval_notice(&intent.entry, sent);
        }
        result
    }

    fn prepare_gating_action(
        &mut self,
        request: GatingEvaluateRequest,
        origin: Option<GatingOrigin>,
        request_mob: Option<&meerkat_mob::MobId>,
        promotion: bool,
        lookups: Option<lookups::Lookups>,
    ) -> (GatingEvaluateResult, Option<ApprovalIntent>) {
        let action = request.action.trim().to_string();
        let actor_id = request.actor_id.trim().to_string();
        let risk_tier = request.risk_tier.clone();
        if self.gating_frozen {
            return (
                GatingEvaluateResult {
                    action_id: String::new(),
                    action,
                    actor_id,
                    risk_tier,
                    outcome: GatingOutcome::SafeDraft,
                    pending_id: None,
                    fallback_reason: Some(
                        if self.gating_store_unavailable {
                            "gating_store_unavailable"
                        } else {
                            GATING_FROZEN_FALLBACK_REASON
                        }
                        .to_owned(),
                    ),
                },
                None,
            );
        }
        let mut intent = None;
        let result = self
            .evaluate_gating_action_minting(
                request,
                origin,
                request_mob,
                promotion,
                &mut intent,
                lookups,
            )
            .unwrap_or_else(|unavailable| GatingEvaluateResult {
                action_id: String::new(),
                action,
                actor_id,
                risk_tier,
                outcome: GatingOutcome::SafeDraft,
                pending_id: None,
                fallback_reason: Some(unavailable.fallback_reason().to_string()),
            });
        // The action's id was minted by this evaluation, so the retained
        // rows of that action are the rows it wrote: each names the mob
        // the request was made for.
        if let Some(mob_id) = request_mob
            && !result.action_id.is_empty()
        {
            for entry in self
                .gating_audit
                .iter_mut()
                .rev()
                .take_while(|row| row.action_id == result.action_id)
            {
                name_gating_request_mob(&mut entry.detail, mob_id.as_str());
            }
        }
        self.flush_gating_notices();
        (result, intent)
    }

    /// The caller has persisted this exact obligation, or has explicitly
    /// chosen process-only operation. Recheck the live hop after I/O.
    pub(crate) fn commit_approval_notice(
        &mut self,
        intent: &ApprovalIntent,
        committed: bool,
    ) -> bool {
        if self.gating_frozen {
            return false;
        }
        self.refresh_gating_timeouts();
        let entry = &intent.entry;
        let publish = self
            .gates
            .committed_notice(&entry.action_id, &entry.pending_id, committed);
        self.gating_revision = self.gating_revision.saturating_add(1);
        if !publish {
            self.record_approval_notice(entry, "not_sent", None);
        }
        self.flush_gating_notices();
        publish
    }

    pub(crate) fn finish_approval_notice(
        &mut self,
        entry: &GatingPendingEntry,
        sent: Result<DeliveryRecord, DeliverySendError>,
    ) {
        if self.gating_frozen {
            return;
        }
        self.refresh_gating_timeouts();
        if let Some(disposition) =
            self.gates
                .finish_notice(&entry.action_id, &entry.pending_id, &sent)
        {
            self.gating_revision = self.gating_revision.saturating_add(1);
            self.record_approval_notice(entry, disposition, sent.as_ref().ok());
        }
        self.flush_gating_notices();
    }

    fn record_approval_notice(
        &mut self,
        entry: &GatingPendingEntry,
        disposition: &str,
        record: Option<&DeliveryRecord>,
    ) {
        let delivery = record.map(|r| &r.delivery_id);
        let error = match record {
            Some(r) if r.status == DeliveryStatus::Sent => None,
            Some(r) => Some(format!("delivery_status:{}:{}", r.status, r.delivery_id)),
            None => Some(format!("delivery:{disposition}")),
        };
        if let Err(error) = self.append_gating_audit(GatingAuditEntry {
            audit_id: String::new(),
            timestamp_ms: 0,
            event_type: "approval_notification".to_owned(),
            action_id: entry.action_id.clone(),
            pending_id: Some(entry.pending_id.clone()),
            actor_id: entry.actor_id.clone(),
            risk_tier: entry.risk_tier.clone(),
            outcome: self
                .gates
                .outcome(&entry.action_id)
                .unwrap_or(GatingOutcome::SafeDraft),
            detail: serde_json::json!({
                "disposition":disposition,
                "approval_route_id":entry.approval_route_id,
                "approval_delivery_id":delivery,
                "approval_notification_error":error,
                "origin":entry.origin,
            }),
        }) {
            tracing::warn!(%error,"approval notice audit unavailable");
        }
    }

    pub(crate) fn mark_gating_store_unavailable(&mut self) {
        self.freeze_gating();
        self.gating_store_unavailable = true;
    }

    pub(crate) fn gating_commit_revision(&mut self) -> Option<u64> {
        self.refresh_gating_timeouts();
        self.flush_gating_notices();
        (!self.gating_store_unavailable).then_some(self.gating_revision)
    }

    pub(crate) fn gating_commit_rows(&mut self, prior: Option<u64>) -> rows::Delta {
        self.gates.changed_rows(
            prior,
            self.gating_revision,
            self.gating_epoch.clone(),
            self.gating_sequence,
            &self.gating_audit,
        )
    }

    pub(crate) fn gating_writer(
        &self,
    ) -> Option<Arc<crate::gating_persistence::GatingStatePersistence>> {
        self.gating_ends_told_once_stored.as_ref()?.writer()
    }

    pub(crate) fn gating_binding(&self, action: &str) -> Option<(Option<u64>, &GatingRequestMob)> {
        self.gates.binding(action)
    }

    pub(crate) fn gating_pending_binding(
        &self,
        pending: &str,
    ) -> Option<(&str, (Option<u64>, &GatingRequestMob))> {
        let action = self.gates.get(pending)?.action_id.as_str();
        Some((action, self.gates.binding(action)?))
    }

    pub(crate) fn reconcile_promotion_consumers<'a>(
        &mut self,
        waiting: impl Iterator<Item = &'a str>,
    ) {
        if !self.gating_frozen && self.gates.reconcile_consumers(waiting) {
            self.gating_revision = self.gating_revision.saturating_add(1);
            let _ = self.gating_changes.send(());
        }
    }

    /// Retained promotion lineage in re-key order, independent of audit pruning.
    pub(crate) fn promotion_hops(&self, id: &str) -> Option<&[String]> {
        self.gates.promotion_hops(id)
    }

    pub(crate) fn consume_promotion_end(&mut self, id: &str) {
        if !self.gating_frozen && self.gates.consumed(id) {
            self.gating_revision = self.gating_revision.saturating_add(1);
            let _ = self.gating_changes.send(());
        }
    }

    /// Evaluation body. It checks up front that every identity it can mint is
    /// available, so a refusal never leaves a partial pending entry, audit
    /// record or approval notification behind.
    fn evaluate_gating_action_minting(
        &mut self,
        request: GatingEvaluateRequest,
        origin: Option<GatingOrigin>,
        request_mob: Option<&meerkat_mob::MobId>,
        promotion: bool,
        intent: &mut Option<ApprovalIntent>,
        mut lookups: Option<lookups::Lookups>,
    ) -> Result<GatingEvaluateResult, GatingIdUnavailable> {
        // Optional correlation metadata must not erase an identity access boundary.
        let origin = origin.map(|mut origin| {
            origin.conversation_id = origin
                .conversation_id
                .filter(|value| !value.trim().is_empty());
            origin.interaction_id = origin
                .interaction_id
                .filter(|value| !value.trim().is_empty());
            origin
        });
        self.refresh_gating_timeouts();
        self.gating_ids_available(GATING_IDS_PER_EVALUATION)?;
        let action = request.action.trim().to_string();
        let actor_id = request.actor_id.trim().to_string();
        let requested_approver = request
            .requested_approver
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(ToString::to_string);
        let approval_recipient = request
            .approval_recipient
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(ToString::to_string);
        let approval_channel = request
            .approval_channel
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(ToString::to_string);
        let entity = request
            .entity
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(ToString::to_string);
        let topic = request
            .topic
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(ToString::to_string);
        let action_id = self.mint_gating_id("action")?;
        let risk_tier = request.risk_tier.clone();
        if origin
            .as_ref()
            .is_some_and(|origin| !valid_gating_origin(origin))
        {
            // Refuse malformed supplied identity without creating an unattributed
            // pending or audit row that global gating grants could disclose.
            return Ok(GatingEvaluateResult {
                action_id,
                action,
                actor_id,
                risk_tier,
                outcome: GatingOutcome::SafeDraft,
                pending_id: None,
                fallback_reason: Some("invalid_gating_origin".to_string()),
            });
        }

        if matches!(request.risk_tier, GatingRiskTier::R2 | GatingRiskTier::R3) {
            if !self.memory_conflicts.is_empty() && (entity.is_none() || topic.is_none()) {
                self.append_gating_audit(GatingAuditEntry {
                    audit_id: String::new(),
                    timestamp_ms: 0,
                    event_type: "conflict_blocked".to_string(),
                    action_id: action_id.clone(),
                    pending_id: None,
                    actor_id: actor_id.clone(),
                    risk_tier: risk_tier.clone(),
                    outcome: GatingOutcome::SafeDraft,
                    detail: serde_json::json!({
                        "policy": "memory_conflict_context_required_v0_1",
                        "reason": "memory_conflict_context_missing",
                        "action": action,
                        "reference": {
                            "entity": entity,
                            "topic": topic,
                        },
                        "missing_context": {
                            "entity": entity.is_none(),
                            "topic": topic.is_none(),
                        },
                        "conflict_count": self.memory_conflicts.len(),
                        "origin": origin,
                    }),
                })?;
                return Ok(GatingEvaluateResult {
                    action_id,
                    action,
                    actor_id,
                    risk_tier,
                    outcome: GatingOutcome::SafeDraft,
                    pending_id: None,
                    fallback_reason: Some("memory_conflict_context_missing".to_string()),
                });
            }
            let memory_read = match lookups.as_mut() {
                Some(cached) if self.is_module_loaded("memory") => {
                    cached.memory.take().unwrap_or_else(|| {
                        Err(mcp_required_error("memory", MEMORY_CONFLICT_READ_MCP_TOOL))
                    })
                }
                _ => self.gating_memory_conflict_for_reference(entity.as_deref(), topic.as_deref()),
            };
            let conflict = match memory_read {
                Ok(conflict) => conflict,
                Err(error) => {
                    self.append_gating_audit(GatingAuditEntry {
                        audit_id: String::new(),
                        timestamp_ms: 0,
                        event_type: MEMORY_CONFLICT_LOOKUP_FAILED_EVENT.to_string(),
                        action_id: action_id.clone(),
                        pending_id: None,
                        actor_id: actor_id.clone(),
                        risk_tier: risk_tier.clone(),
                        outcome: GatingOutcome::SafeDraft,
                        detail: serde_json::json!({
                            "policy": "memory_conflict_lookup_via_core_mcp",
                            "reason": "memory_conflict_lookup_failed",
                            "error": format!("{error:?}"),
                            "origin": origin,
                            "reference": {
                                "entity": entity,
                                "topic": topic,
                            },
                        }),
                    })?;
                    return Ok(GatingEvaluateResult {
                        action_id,
                        action,
                        actor_id,
                        risk_tier,
                        outcome: GatingOutcome::SafeDraft,
                        pending_id: None,
                        fallback_reason: Some("memory_conflict_lookup_failed".to_string()),
                    });
                }
            };
            if let Some(conflict) = conflict {
                self.append_gating_audit(GatingAuditEntry {
                    audit_id: String::new(),
                    timestamp_ms: 0,
                    event_type: "conflict_blocked".to_string(),
                    action_id: action_id.clone(),
                    pending_id: None,
                    actor_id: actor_id.clone(),
                    risk_tier: risk_tier.clone(),
                    outcome: GatingOutcome::SafeDraft,
                    detail: serde_json::json!({
                        "policy": "memory_conflict_block_v0_1",
                        "reason": "memory_conflict",
                        "action": action,
                        "reference": {
                            "entity": entity,
                            "topic": topic,
                        },
                        "conflict": conflict,
                        "origin": origin,
                    }),
                })?;
                return Ok(GatingEvaluateResult {
                    action_id,
                    action,
                    actor_id,
                    risk_tier,
                    outcome: GatingOutcome::SafeDraft,
                    pending_id: None,
                    fallback_reason: Some("memory_conflict".to_string()),
                });
            }
        }

        Ok(match request.risk_tier {
            GatingRiskTier::R0 | GatingRiskTier::R1 => {
                self.append_gating_audit(GatingAuditEntry {
                    audit_id: String::new(),
                    timestamp_ms: 0,
                    event_type: "evaluated".to_string(),
                    action_id: action_id.clone(),
                    pending_id: None,
                    actor_id: actor_id.clone(),
                    risk_tier: risk_tier.clone(),
                    outcome: GatingOutcome::Allowed,
                    detail: serde_json::json!({
                        "policy": "allow_immediate",
                        "origin": origin,
                        "rationale": request.rationale,
                        "action": action,
                    }),
                })?;
                GatingEvaluateResult {
                    action_id,
                    action,
                    actor_id,
                    risk_tier,
                    outcome: GatingOutcome::Allowed,
                    pending_id: None,
                    fallback_reason: None,
                }
            }
            GatingRiskTier::R2 => {
                self.append_gating_audit(GatingAuditEntry {
                    audit_id: String::new(),
                    timestamp_ms: 0,
                    event_type: "evaluated".to_string(),
                    action_id: action_id.clone(),
                    pending_id: None,
                    actor_id: actor_id.clone(),
                    risk_tier: risk_tier.clone(),
                    outcome: GatingOutcome::AllowedWithAudit,
                    detail: serde_json::json!({
                        "policy": "consequence_mode_allow_with_audit_v0_1",
                        "origin": origin,
                        "rationale": request.rationale,
                        "action": action,
                    }),
                })?;
                GatingEvaluateResult {
                    action_id,
                    action,
                    actor_id,
                    risk_tier,
                    outcome: GatingOutcome::AllowedWithAudit,
                    pending_id: None,
                    fallback_reason: None,
                }
            }
            GatingRiskTier::R3 => {
                let pending_id = self.mint_gating_id("pending")?;
                let created_at_ms = gating_time_ms();
                // Clamp both ends. The upper bound stops a deadline that
                // saturates past `u64::MAX` from never expiring (the
                // timeout-fallback guarantee must stay reachable). The lower
                // bound stops a tiny/zero `approval_timeout_ms` from minting a
                // pending entry that `refresh_gating_timeouts` treats as already
                // expired on the next RPC, which would make R3 approval
                // impossible to complete. Absent (`None`) still uses the
                // default, which already sits inside the clamp.
                let timeout_ms = request
                    .approval_timeout_ms
                    .unwrap_or(GATING_APPROVAL_TIMEOUT_DEFAULT_MS)
                    .clamp(
                        GATING_APPROVAL_TIMEOUT_MIN_MS,
                        GATING_APPROVAL_TIMEOUT_MAX_MS,
                    );
                // Route resolution carries no approval content, so it runs
                // before the commit; a routing failure is a pre-entry outcome.
                let deadline_at_ms = created_at_ms.saturating_add(timeout_ms);
                let mut resolution = None;
                let mut approval_notification_error = None;
                if let (Some(recipient), Some(channel)) =
                    (approval_recipient.as_ref(), approval_channel.as_ref())
                {
                    if self.is_module_loaded("router") && self.is_module_loaded("delivery") {
                        let query =
                            lookups::route_query(recipient, channel, origin.as_ref(), request_mob);
                        let read = lookups.and_then(|read| read.routing);
                        match self.resolve_routing_with_read(query, read) {
                            Ok(resolved) => resolution = Some(resolved),
                            Err(err) => {
                                tracing::warn!(class=?std::mem::discriminant(&err),"approval route lookup failed");
                                approval_notification_error = Some("routing_unavailable".into());
                            }
                        }
                    } else {
                        let mut missing_modules = Vec::new();
                        if !self.is_module_loaded("router") {
                            missing_modules.push("router");
                        }
                        if !self.is_module_loaded("delivery") {
                            missing_modules.push("delivery");
                        }
                        approval_notification_error = Some(format!(
                            "notification_modules_unavailable:{}",
                            missing_modules.join(",")
                        ));
                    }
                }
                // Commit the pending entry and its audit before anything is
                // published, so an approval request never names a gate the
                // owner does not hold. This is an in-memory commit; durable
                // persistence is a host concern (see GatingStateSnapshot).
                let pending_entry = GatingPendingEntry {
                    pending_id: pending_id.clone(),
                    action_id: action_id.clone(),
                    action: action.clone(),
                    actor_id: actor_id.clone(),
                    risk_tier: risk_tier.clone(),
                    requested_approver: requested_approver.clone(),
                    approval_recipient,
                    approval_channel,
                    approval_route_id: resolution
                        .as_ref()
                        .map(|resolution: &RoutingResolution| resolution.route_id.clone()),
                    approval_delivery_id: None,
                    created_at_ms,
                    deadline_at_ms,
                    rationale: request.rationale,
                    origin,
                };
                let binding = request_mob
                    .cloned()
                    .map_or(GatingRequestMob::Launch, GatingRequestMob::Named);
                let publish = match self.gates.admit(&pending_entry, binding, promotion) {
                    Some(Admission::Hold { publish }) => publish,
                    other => {
                        let reason = match other {
                            Some(Admission::Full) => "pending_capacity",
                            _ => "invalid_approval_state",
                        };
                        self.append_gating_audit(GatingAuditEntry {
                            audit_id:String::new(),timestamp_ms:0,
                            event_type:"evaluated".to_owned(),action_id:action_id.clone(),
                            actor_id:actor_id.clone(),risk_tier:risk_tier.clone(),pending_id:None,
                            outcome:GatingOutcome::SafeDraft,
                            detail:serde_json::json!({"reason":reason, "origin":pending_entry.origin}),
                        })?;
                        return Ok(GatingEvaluateResult {
                            action_id,
                            action,
                            actor_id,
                            risk_tier,
                            outcome: GatingOutcome::SafeDraft,
                            pending_id: None,
                            fallback_reason: Some(reason.to_owned()),
                        });
                    }
                };
                self.append_gating_audit(GatingAuditEntry {
                    audit_id: String::new(),
                    timestamp_ms: 0,
                    event_type: "pending_created".to_string(),
                    action_id: action_id.clone(),
                    pending_id: Some(pending_id.clone()),
                    actor_id: actor_id.clone(),
                    risk_tier: risk_tier.clone(),
                    outcome: GatingOutcome::PendingApproval,
                    detail: serde_json::json!({
                        "requested_approver": pending_entry.requested_approver,
                        "approval_recipient": pending_entry.approval_recipient,
                        "approval_channel": pending_entry.approval_channel,
                        "approval_route_id": pending_entry.approval_route_id,
                        "approval_delivery_id": pending_entry.approval_delivery_id,
                        "approval_notification_error": approval_notification_error,
                        "deadline_at_ms": pending_entry.deadline_at_ms,
                        "action": action,
                        "origin": pending_entry.origin,
                    }),
                })?;
                // Routing failure is pre-entry. A committed intent, if any,
                // is handed to the host only after the request is recorded.
                if resolution.is_none()
                    && let Some(error) = approval_notification_error
                {
                    self.append_gating_audit(GatingAuditEntry {
                        audit_id: String::new(),
                        timestamp_ms: 0,
                        event_type: "approval_notification".to_string(),
                        action_id: action_id.clone(),
                        pending_id: Some(pending_id.clone()),
                        actor_id: actor_id.clone(),
                        risk_tier: risk_tier.clone(),
                        outcome: GatingOutcome::PendingApproval,
                        detail: serde_json::json!({
                            "disposition": "not_sent",
                            "approval_route_id": null,
                            "approval_delivery_id": null,
                            "approval_notification_error": error,
                            "origin": pending_entry.origin,
                        }),
                    })?;
                }
                if publish && let Some(resolution) = resolution {
                    *intent = Some(ApprovalIntent {
                        entry: pending_entry,
                        request: DeliverySendRequest {
                            mob_id: resolution.mob_id.clone(),
                            resolution,
                            payload: serde_json::json!({
                                "kind": APPROVAL_NOTIFICATION_KIND,
                                "pending_id": pending_id,
                                "action_id": action_id,
                                "action": action,
                                "actor_id": actor_id,
                                "risk_tier": risk_tier,
                                "requested_approver": requested_approver,
                                "deadline_at_ms": deadline_at_ms,
                            }),
                            idempotency_key: Some(format!("gating-approval-{pending_id}")),
                        },
                    });
                }
                GatingEvaluateResult {
                    action_id,
                    action,
                    actor_id,
                    risk_tier,
                    outcome: GatingOutcome::PendingApproval,
                    pending_id: Some(pending_id),
                    fallback_reason: None,
                }
            }
        })
    }

    pub fn list_gating_pending(&mut self) -> Vec<GatingPendingEntry> {
        self.refresh_gating_timeouts();
        self.flush_gating_notices();
        self.gates.ordered().cloned().collect()
    }

    pub(crate) fn gating_request_standing(&self, pending_id: &str) -> GatingRequestStanding {
        self.gates.standing(pending_id)
    }
    /// Configure where escalated gates go. Without a route for an entry,
    /// escalation is refused and the entry stays pending.
    pub fn set_gating_escalation_routes(&mut self, routes: GatingEscalationRoutes) {
        self.gating_escalation_routes = routes;
    }

    /// Decide as `request.approver_id`. For trusted embedding hosts and the
    /// host's stdio RPC gateway, where the caller vouches for that id; the
    /// decision records device trust. An empty or blank approver id names
    /// nobody and is refused ([`GatingDecideError::EmptyPrincipal`]).
    pub fn decide_gating_action(
        &mut self,
        request: GatingDecideRequest,
    ) -> Result<GatingDecisionResult, GatingDecideError> {
        let result = self.decide_gating_action_as(request, None, None, false);
        self.flush_gating_notices();
        result
    }

    /// Decide as an authenticated principal. `request.approver_id` is
    /// ignored. A requested approver must be the principal or an approver id
    /// the principal holds, and the decision records both. The generic gate
    /// keeps its self-approval prohibition, checked against the principal and
    /// every held id. The host vouches for the principal, so the decision
    /// records device trust.
    pub fn decide_gating_action_for(
        &mut self,
        request: GatingDecideRequest,
        decider: &GatingDecider,
    ) -> Result<GatingDecisionResult, GatingDecideError> {
        let result = self.decide_gating_action_as(request, Some(decider), None, false);
        self.flush_gating_notices();
        result
    }

    /// Decide under a caller's authorization fence. `authorize` sees the
    /// current pending entry (after timeouts are applied, before anything
    /// changes) and returns the decider, or refuses with the caller's error
    /// without applying the requested decision. Timeout settlements already
    /// applied by this call remain, and their notices are returned too.
    /// Hold the fence that `authorize` reads
    /// across this whole call so revocation cannot land between the check
    /// and the mutation. Resolution notices are returned undelivered:
    /// deliver them after releasing the fence and the owner. Without the
    /// console's attestation the decision records device trust.
    ///
    /// What the caller owes the batch, and what its order is. The observers
    /// are told when a batch is delivered, in the order the batches are
    /// delivered, not in the order the decisions were taken. So deliver
    /// each batch as soon as the fence and the owner are released, and
    /// before the same caller takes another decision. Two callers that
    /// decide one right after the other can still deliver the wrong way
    /// round (an approval before the escalation that led to its gate), and
    /// nothing here orders them. Where the runtime that holds this owner
    /// keeps its gating state across restarts, the order does not rest on
    /// the caller: the ends are handed over inside this call, in the order
    /// they were decided, to be told once the state that records them is
    /// written, and the batch returned is empty. Delivering it is still
    /// right, and tells nobody.
    pub fn decide_gating_action_authorized<E>(
        &mut self,
        request: GatingDecideRequest,
        authorize: impl FnOnce(Option<&GatingPendingEntry>) -> Result<GatingDecider, E>,
    ) -> (
        Result<Result<GatingDecisionResult, GatingDecideError>, E>,
        GatingNoticeBatch,
    ) {
        self.decide_gating_action_fenced(request, None, |_| true, authorize)
    }

    /// [`Self::decide_gating_action_authorized`] for a decider whose
    /// authentication the caller attests: the decision's audit entry records
    /// `evidence` beside the deciding principal.
    ///
    /// The caller's surface may withhold a pending request from the caller
    /// it decides for. `shown` says, of the pending entry the request names,
    /// whether that caller may know of it. A request it may not know of is
    /// decided exactly as an id that is not pending: `authorize` is asked as
    /// for no entry, and the owner refuses as it refuses an unknown id, with
    /// the same checks in the same order, so the caller cannot tell a
    /// withheld request from an id that names none.
    pub(crate) fn decide_gating_action_attested<E>(
        &mut self,
        request: GatingDecideRequest,
        evidence: &GatingDecisionEvidence,
        shown: impl FnOnce(&GatingPendingEntry) -> bool,
        authorize: impl FnOnce(Option<&GatingPendingEntry>) -> Result<GatingDecider, E>,
    ) -> (
        Result<Result<GatingDecisionResult, GatingDecideError>, E>,
        GatingNoticeBatch,
    ) {
        self.decide_gating_action_fenced(request, Some(evidence), shown, authorize)
    }

    fn decide_gating_action_fenced<E>(
        &mut self,
        request: GatingDecideRequest,
        evidence: Option<&GatingDecisionEvidence>,
        shown: impl FnOnce(&GatingPendingEntry) -> bool,
        authorize: impl FnOnce(Option<&GatingPendingEntry>) -> Result<GatingDecider, E>,
    ) -> (
        Result<Result<GatingDecisionResult, GatingDecideError>, E>,
        GatingNoticeBatch,
    ) {
        self.refresh_gating_timeouts();
        let pending = self.gates.get(request.pending_id.trim()).cloned();
        let withheld = pending.as_ref().is_some_and(|entry| !shown(entry));
        let pending = pending.filter(|_| !withheld);
        let result = authorize(pending.as_ref()).map(|decider| {
            self.decide_gating_action_as(request, Some(&decider), evidence, withheld)
        });
        (result, self.take_gating_notices())
    }

    /// Deliver queued notices to the observers now.
    fn flush_gating_notices(&mut self) {
        self.take_gating_notices().deliver();
    }

    /// Hand the ends of this owner's operations to `ends` from now on,
    /// where the runtime has a writer of its gating state
    /// ([`crate::gating_persistence::EndsToldOnceStored`]). Set once, by
    /// the runtime that holds this owner.
    pub(crate) fn tell_gating_ends_once_stored(
        &mut self,
        ends: std::sync::Arc<crate::gating_persistence::EndsToldOnceStored>,
    ) {
        self.gating_ends_told_once_stored = Some(ends);
    }

    /// The ends of the operation that finishes, with the observers they
    /// are told to. Every door of this owner comes here while the owner is
    /// held, whether it tells the ends itself right away
    /// ([`Self::flush_gating_notices`]) or gives them to its caller to tell
    /// later (the Console's door).
    ///
    /// Where the runtime keeps this owner's state across restarts, the
    /// ends are handed over here, in the order they were decided, to be
    /// told once the state that records them is written, and the batch
    /// that goes back to the door holds none.
    fn take_gating_notices(&mut self) -> GatingNoticeBatch {
        let observers = self.gating_resolution_observers.observers();
        // The notices a restore held go out with the first batch an
        // observer can receive, ahead of the notices made since.
        let mut notices = if observers.is_empty() {
            Vec::new()
        } else {
            std::mem::take(&mut self.gating_notices_held)
        };
        notices.append(&mut self.gating_notice_queue);
        if let Some(ends) = self.gating_ends_told_once_stored.as_ref()
            && ends.take_in_order(&notices, &observers)
        {
            return GatingNoticeBatch {
                notices: Vec::new(),
                observers,
            };
        }
        GatingNoticeBatch { notices, observers }
    }

    /// The notices this owner has for its observers now, the ones a restore
    /// held for the first observer among them. For the caller that just
    /// registered an observer under the owner's lock: it delivers the batch
    /// once it has released the lock. Where the runtime keeps this owner's
    /// state across restarts the batch holds none: the notices are handed
    /// over to be told once that state is written, as every end is.
    pub(crate) fn gating_notices_due(&mut self) -> GatingNoticeBatch {
        self.take_gating_notices()
    }

    fn decide_gating_action_as(
        &mut self,
        request: GatingDecideRequest,
        decider: Option<&GatingDecider>,
        evidence: Option<&GatingDecisionEvidence>,
        withheld: bool,
    ) -> Result<GatingDecisionResult, GatingDecideError> {
        let now_ms = gating_time_ms();
        self.refresh_gating_timeouts_at(now_ms);
        // Every check runs against a copy of the entry before anything is
        // taken, so a refusal leaves the entry, its order, the ids and the
        // audit exactly as they were.
        if self.gating_store_unavailable {
            return Err(GatingDecideError::StateNotStored);
        }
        self.gating_ids_available(GATING_IDS_PER_DECISION)
            .map_err(GatingDecideError::IdsUnavailable)?;
        if decider.is_some_and(|decider| decider.principal.trim().is_empty()) {
            return Err(GatingDecideError::EmptyPrincipal);
        }
        // A host decision is made as the approver id the host passes. An
        // empty or blank one names nobody: nothing could say whose decision
        // it was, so it is refused as a decision without a principal is.
        if decider.is_none() && request.approver_id.trim().is_empty() {
            return Err(GatingDecideError::EmptyPrincipal);
        }
        let decision = request.decision.clone();
        let reason = request.reason.clone();
        let pending_id = request.pending_id.trim().to_string();
        // A request withheld from the caller is not pending for it: the
        // lookup answers as for an id that names no request, after the same
        // checks.
        let pending_entry = self
            .gates
            .get(&pending_id)
            .filter(|_| !withheld)
            .cloned()
            .ok_or_else(|| GatingDecideError::UnknownPendingId(pending_id.clone()))?;

        let requested = pending_entry.requested_approver.clone();
        let (approver_id, approver_binding) = match decider {
            None => (request.approver_id.trim().to_string(), None),
            Some(decider) => match requested.as_deref() {
                Some(requested) if decider.held_approver_ids.contains(requested) => {
                    (requested.to_string(), Some("held"))
                }
                _ => (decider.principal.clone(), Some("principal")),
            },
        };
        let actor_is_decider = match decider {
            None => approver_id == pending_entry.actor_id,
            Some(decider) => {
                decider.principal == pending_entry.actor_id
                    || decider.held_approver_ids.contains(&pending_entry.actor_id)
            }
        };
        if matches!(decision, GatingDecision::Approve) && actor_is_decider {
            return Err(GatingDecideError::SelfApprovalForbidden);
        }
        if let Some(expected_approver) = pending_entry.requested_approver.as_deref()
            && expected_approver != approver_id
        {
            let expected = expected_approver.to_string();
            return Err(GatingDecideError::ApproverMismatch {
                expected,
                provided: approver_id,
            });
        }

        // Escalation goes to a configured successor or not at all. The entry
        // keeps its exact candidate and expiry either way.
        let escalation_successor = if matches!(decision, GatingDecision::Escalate) {
            match self
                .gating_escalation_routes
                .successor_for(pending_entry.requested_approver.as_deref())
            {
                Some(successor) => Some(successor.to_string()),
                None => {
                    return Err(GatingDecideError::NoEscalationRoute {
                        requested_approver: pending_entry.requested_approver.clone(),
                    });
                }
            }
        } else {
            None
        };

        let mut next_sequence = self.gating_sequence;
        let command = if let Some(approver) = escalation_successor {
            let (successor, next) = self
                .next_gating_id("pending")
                .map_err(GatingDecideError::IdsUnavailable)?;
            next_sequence = next;
            Command::Escalate {
                successor,
                approver,
            }
        } else {
            Command::Decide {
                approve: matches!(decision, GatingDecision::Approve),
                by: &approver_id,
                actor_is_decider,
            }
        };
        let mut next_pending_id = None;
        let (outcome, event_type) = match self.gates.change(&pending_id, command, now_ms) {
            Some(Change::Approved) => (GatingOutcome::Allowed, "approval_decided"),
            Some(Change::Rejected) => (GatingOutcome::SafeDraft, "rejection_decided"),
            Some(Change::Superseded(successor_entry)) => {
                self.gating_sequence = next_sequence;
                let successor_pending_id = successor_entry.pending_id.clone();
                next_pending_id = Some(successor_pending_id.clone());
                self.append_gating_audit(GatingAuditEntry {
                    audit_id: String::new(),
                    timestamp_ms: 0,
                    event_type: "pending_created".to_string(),
                    action_id: successor_entry.action_id.clone(),
                    pending_id: Some(successor_pending_id),
                    actor_id: successor_entry.actor_id.clone(),
                    risk_tier: successor_entry.risk_tier.clone(),
                    outcome: GatingOutcome::PendingApproval,
                    detail: serde_json::json!({
                        "escalated_from_pending_id": pending_id.clone(),
                        "requested_approver": successor_entry.requested_approver,
                        "approval_recipient": successor_entry.approval_recipient,
                        "approval_channel": successor_entry.approval_channel,
                        "approval_route_id": successor_entry.approval_route_id,
                        "approval_delivery_id": successor_entry.approval_delivery_id,
                        "deadline_at_ms": successor_entry.deadline_at_ms,
                        "action": successor_entry.action,
                        "origin": successor_entry.origin,
                    }),
                })
                .map_err(GatingDecideError::IdsUnavailable)?;
                (GatingOutcome::PendingApproval, "escalation_decided")
            }
            _ if matches!(decision, GatingDecision::Escalate) => {
                return Err(GatingDecideError::EscalationLimit);
            }
            _ => return Err(GatingDecideError::UnknownPendingId(pending_id)),
        };
        let decided_at_ms = now_ms;
        let mut detail = serde_json::json!({
            "approver_id": approver_id,
            "deciding_principal": decider.map(|decider| decider.principal.clone()),
            "approver_binding": approver_binding,
            "decision": decision,
            "reason": reason,
            "approval_route_id": pending_entry.approval_route_id,
            "approval_delivery_id": pending_entry.approval_delivery_id,
            "next_pending_id": next_pending_id,
            "origin": pending_entry.origin,
        });
        match evidence {
            Some(evidence) => {
                detail["deciding_assurance"] = serde_json::json!(evidence.assurance);
                detail["login_scope_digest"] = serde_json::json!(evidence.login_scope_digest);
                if let Some(id) = &evidence.mcp_token_id {
                    detail["mcp_token_id"] = serde_json::json!(id);
                }
            }
            // A decision no console attested is the host's own (its stdio
            // RPC gateway, an embedding host): device trust, never a person.
            None => {
                detail["deciding_assurance"] =
                    serde_json::json!(meerkat_core::ApprovalAssurance::DeviceTrusted);
            }
        }
        self.append_gating_audit(GatingAuditEntry {
            audit_id: String::new(),
            timestamp_ms: 0,
            event_type: event_type.to_string(),
            action_id: pending_entry.action_id.clone(),
            pending_id: Some(pending_id.clone()),
            actor_id: pending_entry.actor_id.clone(),
            risk_tier: pending_entry.risk_tier.clone(),
            outcome: outcome.clone(),
            detail,
        })
        .map_err(GatingDecideError::IdsUnavailable)?;
        self.gating_notice_queue.push(GatingResolutionNotice {
            pending_id: pending_id.clone(),
            action_id: pending_entry.action_id.clone(),
            approved: matches!(decision, GatingDecision::Approve),
            next_pending_id: next_pending_id.clone(),
            cause: event_type.to_string(),
        });
        Ok(GatingDecisionResult {
            pending_id,
            action_id: pending_entry.action_id,
            approver_id,
            decision,
            outcome,
            decided_at_ms,
            reason,
            next_pending_id,
        })
    }

    /// Withdraw a pending request as the embedding host (its stdio RPC
    /// gateway, an in-process host), which vouches for the requests it
    /// minted. Not a decision: no approver is recorded and nothing runs.
    /// Runs on the same owner as decisions and timeouts, so a request has
    /// exactly one terminal outcome: after a withdrawal a decision gets an
    /// unknown id, and after a decision or timeout a withdrawal does. An
    /// escalated request is followed hop by hop along the `next_pending_id`
    /// its escalations recorded to the live successor, which is withdrawn;
    /// the result names the id actually withdrawn.
    pub fn withdraw_gating_action(
        &mut self,
        request: GatingWithdrawRequest,
    ) -> Result<GatingWithdrawResult, GatingWithdrawError> {
        let result = self.withdraw_gating_action_as_host(request);
        self.flush_gating_notices();
        result
    }

    fn live_successor(&self, pending_id: &str) -> Option<String> {
        self.gates
            .current(pending_id)
            .map(|entry| entry.pending_id.clone())
    }

    fn withdraw_gating_action_as_host(
        &mut self,
        request: GatingWithdrawRequest,
    ) -> Result<GatingWithdrawResult, GatingWithdrawError> {
        let now_ms = gating_time_ms();
        self.refresh_gating_timeouts_at(now_ms);
        // Every check runs before anything is taken: a refusal leaves the
        // entry, its order, the ids and the audit exactly as they were.
        if self.gating_store_unavailable {
            return Err(GatingWithdrawError::StateNotStored);
        }
        self.gating_ids_available(1)
            .map_err(GatingWithdrawError::IdsUnavailable)?;
        let requested_id = request.pending_id.trim().to_string();
        let pending_id = self
            .live_successor(&requested_id)
            .ok_or_else(|| GatingWithdrawError::UnknownPendingId(requested_id.clone()))?;
        let entry = self
            .gates
            .get(&pending_id)
            .cloned()
            .ok_or_else(|| GatingWithdrawError::UnknownPendingId(requested_id.clone()))?;
        let withdrawn_by = "host".to_string();
        let reason = request
            .reason
            .map(|reason| reason.trim().to_string())
            .filter(|reason| !reason.is_empty());

        // Commit: the entry leaves the pending set together with its audit.
        let audit_id = self
            .mint_gating_id("audit")
            .map_err(GatingWithdrawError::IdsUnavailable)?;
        if !matches!(
            self.gates.change(
                &pending_id,
                Command::Withdraw { via: &requested_id },
                now_ms
            ),
            Some(Change::Withdrawn)
        ) {
            return Err(GatingWithdrawError::UnknownPendingId(requested_id));
        }
        self.record_gating_audit(
            audit_id,
            GatingAuditEntry {
                audit_id: String::new(),
                timestamp_ms: 0,
                event_type: "request_withdrawn".to_string(),
                action_id: entry.action_id.clone(),
                pending_id: Some(pending_id.clone()),
                actor_id: entry.actor_id.clone(),
                risk_tier: entry.risk_tier,
                outcome: GatingOutcome::SafeDraft,
                detail: serde_json::json!({
                    "reason": reason,
                    "withdrawn_by": withdrawn_by,
                    "approval_route_id": entry.approval_route_id,
                    "approval_delivery_id": entry.approval_delivery_id,
                    "origin": entry.origin,
                }),
            },
        );
        self.gating_notice_queue.push(GatingResolutionNotice {
            pending_id: pending_id.clone(),
            action_id: entry.action_id.clone(),
            approved: false,
            next_pending_id: None,
            cause: "withdrawn".to_string(),
        });
        Ok(GatingWithdrawResult {
            pending_id,
            action_id: entry.action_id,
            actor_id: entry.actor_id,
            outcome: GatingOutcome::SafeDraft,
            withdrawn_at_ms: now_ms,
            withdrawn_by,
            reason,
        })
    }

    /// Withdraw, as the host, every pending request that names the mob
    /// `mob_id`. Asked before a mob is created under that id
    /// ([`Self::forget_mob`]): what names the id then is an earlier mob's,
    /// none of whose members waits for the answer, and the mob created
    /// under the id is not asked for a request of the earlier one. A
    /// request names the mob when its origin does; a request with no
    /// origin, when the audit rows of its action do
    /// ([`GatingRequestMob`]). A request with no origin whose rows name no
    /// mob (the launch mob's), name another mob, or tell no mob still
    /// waits: a create under an id says nothing of a request that does not
    /// name that id. Each is the host's
    /// withdrawal ([`Self::withdraw_gating_action`]): the request leaves
    /// the pending set together with its audit entry, and the audit keeps
    /// what it holds. A request whose withdrawal cannot be recorded stays
    /// pending, as one whose expiry cannot be recorded does; it cannot be
    /// decided either.
    pub(super) fn withdraw_gating_requests_of_mob(&mut self, mob_id: &meerkat_mob::MobId) {
        self.gating_mob_generation = self.gating_mob_generation.wrapping_add(1);
        self.refresh_gating_timeouts();
        let of_the_mob =
            self.gates
                .ordered()
                .filter_map(|entry| {
                    let pending_id = &entry.pending_id;
                    let reason = match entry.origin.as_ref() {
                        Some(origin) => (origin.mob_id.as_ref() == Some(mob_id))
                            .then_some("the mob of the request's origin is gone"),
                        None => match self.gates.binding(&entry.action_id)?.1 {
                            GatingRequestMob::Named(named) => (named == mob_id)
                                .then_some("the mob the request was made for is gone"),
                            GatingRequestMob::NotKnown | GatingRequestMob::Launch => None,
                        },
                    }?;
                    Some((pending_id.clone(), reason))
                })
                .collect::<Vec<_>>();
        for (pending_id, reason) in of_the_mob {
            // A request that expired since the listing is gone already: only
            // a withdrawal that cannot be recorded is worth a word.
            if let Err(GatingWithdrawError::IdsUnavailable(unavailable)) = self
                .withdraw_gating_action_as_host(GatingWithdrawRequest {
                    pending_id: pending_id.clone(),
                    reason: Some(reason.to_string()),
                })
            {
                tracing::warn!(
                    %pending_id,
                    %unavailable,
                    "a gone mob's gating request not withdrawn"
                );
            }
        }
        self.flush_gating_notices();
    }

    /// Audit entries strictly after `after_audit_id`, oldest first, or every
    /// retained entry without a cursor. See [`GatingAuditPage`] for the gap
    /// contract.
    pub fn gating_audit_after(&mut self, after_audit_id: Option<&str>) -> GatingAuditPage {
        self.refresh_gating_timeouts();
        self.flush_gating_notices();
        let start = match after_audit_id {
            None => Some(0),
            Some(cursor) => self
                .gating_audit
                .iter()
                .position(|entry| entry.audit_id == cursor)
                .map(|index| index + 1),
        };
        GatingAuditPage {
            entries: self.gating_audit[start.unwrap_or(0)..].to_vec(),
            gap: start.is_none(),
        }
    }

    /// Read attribution from the same revision that produced the page.
    /// The caller must already have refreshed deadlines for that page.
    pub(crate) fn retained_gating_audit(&self) -> &[GatingAuditEntry] {
        &self.gating_audit
    }

    /// Subscribe to audit change wakes. A wake carries no data and may be
    /// coalesced or lagged; readers resynchronize through the audit cursor.
    pub fn subscribe_gating_changes(&self) -> tokio::sync::broadcast::Receiver<()> {
        self.gating_changes.subscribe()
    }

    /// How long this owner's gating state (its pending entries and audit) is
    /// kept: `Durable` where the runtime keeps it in a durable metadata
    /// store, restored at startup and written after every change; `Process`
    /// otherwise. Gating audit reads report it.
    pub fn gating_retention(&self) -> RecordRetention {
        self.gating_retention
    }

    /// Record how long this owner's gating state is kept: the runtime that
    /// keeps it in a durable metadata store says so.
    pub(crate) fn set_gating_retention(&mut self, retention: RecordRetention) {
        self.gating_retention = retention;
    }

    pub fn gating_audit_entries(&mut self, limit: usize) -> Vec<GatingAuditEntry> {
        self.refresh_gating_timeouts();
        self.flush_gating_notices();
        self.gating_audit
            .iter()
            .rev()
            .take(limit)
            .cloned()
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .collect()
    }
}

#[cfg(test)]
#[cfg(any(not(feature = "unit-split"), feature = "unit-part-2"))]
#[allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]
mod gating_identity_tests {
    use super::*;

    fn owner() -> MetaRuntimeHandle {
        crate::start_meta_runtime(
            crate::MetaConfig {
                modules: vec![],
                discovery: crate::DiscoverySpec {
                    namespace: "gating-identity".to_string(),
                    modules: vec![],
                },
                pre_spawn: vec![],
            },
            vec![],
            Duration::from_secs(1),
        )
        .expect("runtime starts")
    }

    fn r3() -> GatingEvaluateRequest {
        GatingEvaluateRequest {
            action: "Deploy".to_string(),
            actor_id: "worker".to_string(),
            risk_tier: GatingRiskTier::R3,
            rationale: None,
            requested_approver: None,
            approval_recipient: None,
            approval_channel: None,
            approval_timeout_ms: None,
            entity: None,
            topic: None,
        }
    }

    #[test]
    fn minted_ids_carry_the_owner_epoch() {
        let mut first = owner();
        let epoch = first.gating_epoch.clone().expect("epoch");
        assert!(valid_gating_epoch(&epoch));
        let result = first.evaluate_gating_action(r3());
        assert_eq!(result.action_id, format!("gate-action-v2-{epoch}-000000"));
        assert_eq!(
            result.pending_id,
            Some(format!("gate-pending-v2-{epoch}-000001"))
        );
        assert_eq!(
            first.gating_audit_entries(1)[0].audit_id,
            format!("gate-audit-v2-{epoch}-000002")
        );
        assert_ne!(owner().gating_epoch, first.gating_epoch);
    }

    #[test]
    fn exhausted_sequence_refuses_typed_and_never_reuses() {
        let mut owner = owner();
        let pending_id = owner
            .evaluate_gating_action(r3())
            .pending_id
            .expect("pends");
        let before = owner.gating_state_snapshot();

        owner.gating_sequence = u64::MAX - 1;
        let refused = owner.evaluate_gating_action(r3());
        assert_eq!(refused.outcome, GatingOutcome::SafeDraft);
        assert_eq!(
            refused.fallback_reason.as_deref(),
            Some("gating_sequence_exhausted")
        );
        assert!(refused.pending_id.is_none());
        assert!(refused.action_id.is_empty());
        assert_eq!(owner.gating_sequence, u64::MAX - 1);
        assert_eq!(owner.list_gating_pending(), before.pending);
        assert_eq!(owner.gating_audit_entries(512), before.audit);
        assert!(matches!(
            owner.decide_gating_action(GatingDecideRequest {
                pending_id,
                approver_id: "operator".to_string(),
                decision: GatingDecision::Approve,
                reason: None,
            }),
            Err(GatingDecideError::IdsUnavailable(
                GatingIdUnavailable::SequenceExhausted
            ))
        ));
        assert_eq!(owner.list_gating_pending(), before.pending);

        // The last identities are minted once, then minting fails.
        // An R3 evaluation without a notification uses three of the four
        // identities it reserves.
        owner.gating_sequence = u64::MAX - GATING_IDS_PER_EVALUATION;
        assert!(owner.evaluate_gating_action(r3()).pending_id.is_some());
        assert_eq!(owner.gating_sequence, u64::MAX - 1);
        assert!(owner.mint_gating_id("audit").is_ok());
        assert_eq!(owner.gating_sequence, u64::MAX);
        assert_eq!(
            owner.mint_gating_id("audit"),
            Err(GatingIdUnavailable::SequenceExhausted)
        );
        assert_eq!(owner.gating_sequence, u64::MAX);
    }

    #[test]
    fn rpc_decide_reports_unavailable_ids_as_a_typed_internal_error() {
        let mut owner = owner();
        let pending_id = owner
            .evaluate_gating_action(r3())
            .pending_id
            .expect("pends");
        let decide = |pending_id: &str| {
            serde_json::json!({
                "jsonrpc": "2.0", "id": 1, "method": "meta/gating/decide",
                "params": {
                    "pending_id": pending_id, "approver_id": "operator", "decision": "approve",
                },
            })
            .to_string()
        };
        let unknown: Value = serde_json::from_str(&crate::handle_meta_rpc_json(
            &mut owner,
            &decide("gate-unknown"),
            Duration::from_secs(1),
        ))
        .expect("response");
        assert_eq!(unknown["error"]["code"], serde_json::json!(-32602));

        owner.gating_sequence = u64::MAX - 1;
        let before = owner.list_gating_pending();
        let refused: Value = serde_json::from_str(&crate::handle_meta_rpc_json(
            &mut owner,
            &decide(&pending_id),
            Duration::from_secs(1),
        ))
        .expect("response");
        assert_eq!(refused["error"]["code"], serde_json::json!(-32603));
        assert_eq!(
            refused["error"]["data"],
            serde_json::json!({
                "error": "gating_ids_unavailable",
                "reason": "gating_sequence_exhausted",
            })
        );
        assert_eq!(owner.list_gating_pending(), before);
    }

    /// A decision made on the host's own pipe (the stdio gateway's
    /// `meta/gating/decide`, or an embedding host deciding as a principal it
    /// authenticated) records device trust, never a person, and no login.
    #[test]
    fn host_decisions_record_device_trust() {
        let mut owner = owner();
        let stdio = owner
            .evaluate_gating_action(r3())
            .pending_id
            .expect("pends");
        let answer: Value = serde_json::from_str(&crate::handle_meta_rpc_json(
            &mut owner,
            &serde_json::json!({
                "jsonrpc": "2.0", "id": 1, "method": "meta/gating/decide",
                "params": { "pending_id": stdio, "approver_id": "operator", "decision": "approve" },
            })
            .to_string(),
            Duration::from_secs(1),
        ))
        .expect("response");
        assert!(answer["error"].is_null(), "{answer}");
        let host = owner
            .evaluate_gating_action(r3())
            .pending_id
            .expect("pends");
        owner
            .decide_gating_action_for(
                GatingDecideRequest {
                    pending_id: host.clone(),
                    approver_id: String::new(),
                    decision: GatingDecision::Approve,
                    reason: None,
                },
                &GatingDecider {
                    principal: "host-operator".to_string(),
                    ..GatingDecider::default()
                },
            )
            .expect("the host decides");
        let audit = owner.gating_state_snapshot().audit;
        for pending_id in [stdio, host] {
            let entry = audit
                .iter()
                .find(|entry| {
                    entry.event_type == "approval_decided"
                        && entry.pending_id.as_deref() == Some(pending_id.as_str())
                })
                .unwrap_or_else(|| panic!("the decision of {pending_id}"));
            assert_eq!(
                entry.detail["deciding_assurance"],
                serde_json::json!("device_trusted"),
                "{entry:?}"
            );
            assert!(
                entry.detail.get("login_scope_digest").is_none(),
                "{entry:?}"
            );
        }
    }

    #[test]
    fn an_empty_principal_cannot_decide() {
        let mut owner = owner();
        let pending_id = owner
            .evaluate_gating_action(r3())
            .pending_id
            .expect("pends");
        let before = owner.gating_state_snapshot();
        assert_eq!(
            owner.decide_gating_action_for(
                GatingDecideRequest {
                    pending_id,
                    approver_id: "operator".to_string(),
                    decision: GatingDecision::Approve,
                    reason: None,
                },
                &GatingDecider::default(),
            ),
            Err(GatingDecideError::EmptyPrincipal)
        );
        assert_eq!(owner.gating_state_snapshot(), before);
    }

    /// Resolution and timeout notices from a fenced decision are returned,
    /// not delivered under the fence: an observer that edits access while
    /// the fence is held would otherwise deadlock.
    #[test]
    fn fenced_decisions_deliver_notices_after_the_fence() {
        use crate::access::{AccessControlConfig, AccessController, AccessGroup};
        use std::sync::mpsc;

        struct EditsAccess(AccessController, std::sync::Mutex<Vec<String>>);
        impl GatingResolutionObserver for EditsAccess {
            fn on_gating_resolution(&self, notice: &GatingResolutionNotice) {
                self.0
                    .set_group("observers", AccessGroup::default())
                    .expect("observer edits access");
                self.1
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .push(notice.cause.clone());
            }
        }

        let (done, finished) = mpsc::channel();
        std::thread::spawn(move || {
            let controller =
                AccessController::new(AccessControlConfig::default()).expect("controller");
            let observer = Arc::new(EditsAccess(controller.clone(), Default::default()));
            let mut owner = owner();
            owner.register_gating_resolution_observer(observer.clone());
            let mut expiring = r3();
            expiring.approval_timeout_ms = Some(1);
            let expiring = owner
                .evaluate_gating_action(expiring)
                .pending_id
                .expect("pends");
            let pending_id = owner
                .evaluate_gating_action(r3())
                .pending_id
                .expect("pends");
            std::thread::sleep(Duration::from_millis(GATING_APPROVAL_TIMEOUT_MIN_MS + 100));

            let fence = controller.decision_fence(Some("operator@example.test"), None);
            let (result, notices) = owner.decide_gating_action_authorized(
                GatingDecideRequest {
                    pending_id,
                    approver_id: "ignored".to_string(),
                    decision: GatingDecision::Approve,
                    reason: None,
                },
                |_| {
                    Ok::<_, ()>(GatingDecider {
                        principal: "operator@example.test".to_string(),
                        held_approver_ids: fence.held_approver_ids(),
                    })
                },
            );
            drop(fence);
            assert!(matches!(result, Ok(Ok(_))));
            notices.deliver();
            let causes = observer
                .1
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .clone();
            assert!(
                !owner
                    .list_gating_pending()
                    .iter()
                    .any(|entry| entry.pending_id == expiring)
            );
            done.send(causes).expect("report");
        });
        let causes = finished
            .recv_timeout(Duration::from_secs(30))
            .expect("a fenced decision must not deadlock on observer delivery");
        assert_eq!(causes, vec!["timeout_fallback", "approval_decided"]);
    }

    /// A request with a window longer than the default one waits for its own
    /// deadline: it is still pending once the default window has passed and
    /// one millisecond before its deadline, and at the deadline it ends as a
    /// timeout, which approves nothing. The owner's clock is passed in, so
    /// no time is waited for.
    #[test]
    fn a_request_with_a_long_window_is_pending_until_its_deadline() {
        const WINDOW_MS: u64 = 30 * 60 * 1_000;

        #[derive(Default)]
        struct Notices(std::sync::Mutex<Vec<GatingResolutionNotice>>);
        impl Notices {
            fn delivered(&self) -> Vec<GatingResolutionNotice> {
                self.0
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .clone()
            }
        }
        impl GatingResolutionObserver for Notices {
            fn on_gating_resolution(&self, notice: &GatingResolutionNotice) {
                self.0
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .push(notice.clone());
            }
        }

        let mut owner = owner();
        let notices = Arc::new(Notices::default());
        owner.register_gating_resolution_observer(notices.clone());
        let mut request = r3();
        request.approval_timeout_ms = Some(WINDOW_MS);
        let pending_id = owner
            .evaluate_gating_action(request)
            .pending_id
            .expect("pends");
        let entry = owner
            .gates
            .get(&pending_id)
            .cloned()
            .expect("the owner holds the request");
        assert_eq!(entry.deadline_at_ms - entry.created_at_ms, WINDOW_MS);

        for now_ms in [
            entry.created_at_ms + GATING_APPROVAL_TIMEOUT_DEFAULT_MS + 1_000,
            entry.deadline_at_ms - 1,
        ] {
            owner.refresh_gating_timeouts_at(now_ms);
            owner.flush_gating_notices();
            assert!(
                owner.gates.get(&pending_id).is_some(),
                "the request is pending {} ms after it was made",
                now_ms - entry.created_at_ms
            );
        }
        assert!(
            notices.delivered().is_empty(),
            "nothing is settled before the deadline: {:?}",
            notices.delivered()
        );

        owner.refresh_gating_timeouts_at(entry.deadline_at_ms);
        owner.flush_gating_notices();
        assert!(!owner.gates.get(&pending_id).is_some());
        assert_eq!(
            notices.delivered(),
            vec![GatingResolutionNotice {
                pending_id: pending_id.clone(),
                action_id: entry.action_id,
                approved: false,
                next_pending_id: None,
                cause: "timeout_fallback".to_string(),
            }]
        );
        // An approval that arrives after the deadline finds no request.
        assert_eq!(
            owner.decide_gating_action(GatingDecideRequest {
                pending_id: pending_id.clone(),
                approver_id: "operator".to_string(),
                decision: GatingDecision::Approve,
                reason: None,
            }),
            Err(GatingDecideError::UnknownPendingId(pending_id))
        );
    }

    /// The owner's word on a pending id is what a listener that came late
    /// missed. While a request waits it is held; once it ended, the
    /// standing holds the notice its end delivered, for each kind of end
    /// (an approval, a rejection, an escalation with its successor, a
    /// timeout and a withdrawal); an id the owner never held is not known.
    /// The read applies no deadline and delivers nothing.
    #[test]
    fn the_standing_of_an_ended_request_is_the_notice_its_end_delivered() {
        #[derive(Default)]
        struct Notices(std::sync::Mutex<Vec<GatingResolutionNotice>>);
        impl Notices {
            fn delivered(&self) -> Vec<GatingResolutionNotice> {
                self.0
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .clone()
            }
        }
        impl GatingResolutionObserver for Notices {
            fn on_gating_resolution(&self, notice: &GatingResolutionNotice) {
                self.0
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .push(notice.clone());
            }
        }
        fn pend(owner: &mut MetaRuntimeHandle) -> String {
            owner
                .evaluate_gating_action(r3())
                .pending_id
                .expect("pends")
        }
        fn decide(pending_id: &str, decision: GatingDecision) -> GatingDecideRequest {
            GatingDecideRequest {
                pending_id: pending_id.to_string(),
                approver_id: "operator".to_string(),
                decision,
                reason: None,
            }
        }

        let mut owner = owner();
        let notices = Arc::new(Notices::default());
        owner.register_gating_resolution_observer(notices.clone());
        owner.set_gating_escalation_routes(GatingEscalationRoutes {
            default: Some("second-approver".to_string()),
            ..GatingEscalationRoutes::default()
        });
        assert_eq!(
            owner.gating_request_standing("gate-pending-v2-none-000001"),
            GatingRequestStanding::NotKnown
        );

        let approved = pend(&mut owner);
        let rejected = pend(&mut owner);
        let escalated = pend(&mut owner);
        let timed_out = pend(&mut owner);
        let withdrawn = pend(&mut owner);
        for pending_id in [&approved, &rejected, &escalated, &timed_out, &withdrawn] {
            assert_eq!(
                owner.gating_request_standing(pending_id),
                GatingRequestStanding::Held {
                    deadline_passed: false
                }
            );
        }

        owner
            .decide_gating_action(decide(&approved, GatingDecision::Approve))
            .expect("approves");
        owner
            .decide_gating_action(decide(&rejected, GatingDecision::Reject))
            .expect("rejects");
        let successor = owner
            .decide_gating_action(decide(&escalated, GatingDecision::Escalate))
            .expect("escalates")
            .next_pending_id
            .expect("an escalation names its successor");
        owner
            .withdraw_gating_action(GatingWithdrawRequest {
                pending_id: withdrawn.clone(),
                reason: None,
            })
            .expect("withdraws");
        assert_eq!(
            owner.gating_request_standing(&successor),
            GatingRequestStanding::Held {
                deadline_passed: false
            }
        );
        // A request past its deadline that no call has ended yet reads as
        // held, with its deadline passed: the read applies no deadline.
        let deadline = owner.gates.get(&timed_out).expect("held").created_at_ms;
        owner.gates.set_deadline_for_test(&timed_out, deadline);
        assert_eq!(
            owner.gating_request_standing(&timed_out),
            GatingRequestStanding::Held {
                deadline_passed: true
            }
        );
        // The next call that asks the owner applies the deadline.
        assert_eq!(
            owner
                .list_gating_pending()
                .into_iter()
                .map(|entry| entry.pending_id)
                .collect::<Vec<_>>(),
            vec![successor.clone()]
        );

        let delivered = notices.delivered();
        assert_eq!(
            delivered
                .iter()
                .map(|notice| notice.cause.as_str())
                .collect::<Vec<_>>(),
            [
                "approval_decided",
                "rejection_decided",
                "escalation_decided",
                "withdrawn",
                "timeout_fallback",
            ]
        );
        for (pending_id, notice) in [&approved, &rejected, &escalated, &withdrawn, &timed_out]
            .into_iter()
            .zip(&delivered)
        {
            assert_eq!(&notice.pending_id, pending_id);
            assert_eq!(
                owner.gating_request_standing(pending_id),
                GatingRequestStanding::Ended {
                    notice: notice.clone(),
                    // The request named no approver, so whoever approved it
                    // was eligible; no other end is an approval.
                    approval: notice
                        .approved
                        .then_some(GatingRecordedApproval::AsRequested),
                },
                "{}",
                notice.cause
            );
        }
        assert_eq!(
            delivered[2].next_pending_id.as_deref(),
            Some(successor.as_str())
        );
        assert_eq!(
            notices.delivered(),
            delivered,
            "the read delivers no notice"
        );
    }

    /// Only importing an earlier release uses the audit to reconstruct
    /// who approved and which approver the request named. Exercise each
    /// incomplete or contradictory record through the real v2 import.
    #[test]
    fn legacy_import_classifies_the_approver_from_the_available_audit() {
        let mut source = owner();
        let approved = source
            .evaluate_gating_action(r3())
            .pending_id
            .expect("pends");
        source
            .decide_gating_action(GatingDecideRequest {
                pending_id: approved.clone(),
                approver_id: "operator".to_owned(),
                decision: GatingDecision::Approve,
                reason: None,
            })
            .expect("approve");
        let mut legacy = source.gating_state_snapshot();
        legacy.as_v2_for_test();
        let approval_on_record = |snapshot: &GatingStateSnapshot| {
            let mut restored = owner();
            restored
                .restore_gating_state(snapshot.clone())
                .expect("import legacy state");
            match restored.gating_request_standing(&approved) {
                GatingRequestStanding::Ended { approval, .. } => approval,
                other => panic!("the approved request ended: {other:?}"),
            }
        };
        let created = legacy
            .audit
            .iter()
            .position(|entry| {
                entry.event_type == "pending_created"
                    && entry.pending_id.as_deref() == Some(approved.as_str())
            })
            .expect("the audit holds the row of the request's creation");
        legacy.audit[created].detail["requested_approver"] = serde_json::json!("operator");
        assert_eq!(
            approval_on_record(&legacy),
            Some(GatingRecordedApproval::AsRequested),
            "approved as the approver the request named"
        );
        legacy.audit[created].detail["requested_approver"] = serde_json::json!("second-approver");
        assert_eq!(
            approval_on_record(&legacy),
            Some(GatingRecordedApproval::NotAsRequested)
        );
        // A row of an approval that does not say who made it is nobody's
        // approval, whether the request named an approver or none.
        let decided = legacy
            .audit
            .iter()
            .position(|entry| {
                entry.event_type == "approval_decided"
                    && entry.pending_id.as_deref() == Some(approved.as_str())
            })
            .expect("the audit holds the row of the approval");
        let approver = legacy.audit[decided]
            .detail
            .as_object_mut()
            .expect("the row of an approval carries its detail")
            .remove("approver_id");
        assert_eq!(approver, Some(serde_json::json!("operator")));
        assert_eq!(
            approval_on_record(&legacy),
            Some(GatingRecordedApproval::ApproverNotOnRecord),
            "of a request that named an approver"
        );
        legacy.audit[created].detail["requested_approver"] = Value::Null;
        assert_eq!(
            approval_on_record(&legacy),
            Some(GatingRecordedApproval::ApproverNotOnRecord),
            "of a request that named none"
        );
        // An empty or blank approver id names nobody either. The host
        // door of an earlier release took one; no door takes one now.
        for blank in ["", "  "] {
            legacy.audit[decided].detail["approver_id"] = serde_json::json!(blank);
            assert_eq!(
                approval_on_record(&legacy),
                Some(GatingRecordedApproval::ApproverNotOnRecord),
                "an approver id of {blank:?}"
            );
        }
        legacy.audit.remove(created);
        assert_eq!(
            approval_on_record(&legacy),
            Some(GatingRecordedApproval::RequestNotOnRecord)
        );
    }

    /// A hand-written timeout cannot decide a request. A current owner
    /// has the decision in its ledger. A legacy import with two different
    /// ends for one request cannot safely establish either verdict.
    #[test]
    fn the_ledger_keeps_the_decision_and_a_legacy_import_refuses_competing_ends() {
        let mut owner = owner();
        let pending_id = owner
            .evaluate_gating_action(r3())
            .pending_id
            .expect("pends");
        owner
            .decide_gating_action(GatingDecideRequest {
                pending_id: pending_id.clone(),
                approver_id: "operator".to_string(),
                decision: GatingDecision::Approve,
                reason: None,
            })
            .expect("approves");
        let approved = owner
            .gating_audit
            .iter()
            .position(|entry| {
                entry.event_type == "approval_decided"
                    && entry.pending_id.as_deref() == Some(pending_id.as_str())
            })
            .expect("the audit holds the approval");
        let mut timed_out = owner.gating_audit[approved].clone();
        timed_out.audit_id = owner.mint_gating_id("audit").expect("an audit id");
        timed_out.event_type = "timeout_fallback".to_string();
        timed_out.outcome = GatingOutcome::SafeDraft;
        timed_out.detail = serde_json::json!({
            "fallback": "safe_draft",
            "reason": "approval_timeout",
            "origin": null,
        });
        let standing = owner.gating_request_standing(&pending_id);
        assert!(matches!(
            standing,
            GatingRequestStanding::Ended {
                approval: Some(GatingRecordedApproval::AsRequested),
                ..
            }
        ));
        owner.gating_audit.insert(approved, timed_out);
        assert_eq!(owner.gating_request_standing(&pending_id), standing);

        let mut snapshot = owner.gating_state_snapshot();
        let mut legacy = snapshot.clone();
        legacy.as_v2_for_test();
        assert!(matches!(
            self::owner().restore_gating_state(legacy),
            Err(GatingStateRestoreError::InvalidSnapshot(
                "duplicate legacy verdict"
            ))
        ));
        // Ordinary audit eviction cannot remove the stored approval either.
        snapshot.audit.clear();
        let mut restored = self::owner();
        restored
            .restore_gating_state(snapshot)
            .expect("restore ledger");
        assert_eq!(restored.gating_request_standing(&pending_id), standing);
    }

    /// A decision names who makes it. The host door refuses a decision
    /// under an empty or blank approver id, as the stdio door does: nothing
    /// could say whose decision it was. The refusal leaves the request
    /// pending and the audit as it was, and the same decision under an
    /// approver id is taken.
    #[test]
    fn the_host_door_refuses_a_decision_under_an_empty_approver_id() {
        let mut owner = owner();
        let pending_id = owner
            .evaluate_gating_action(r3())
            .pending_id
            .expect("pends");
        let rows_before = owner.gating_audit.len();
        for (approver_id, decision) in [
            ("", GatingDecision::Approve),
            ("  ", GatingDecision::Approve),
            ("", GatingDecision::Reject),
        ] {
            assert_eq!(
                owner.decide_gating_action(GatingDecideRequest {
                    pending_id: pending_id.clone(),
                    approver_id: approver_id.to_string(),
                    decision,
                    reason: None,
                }),
                Err(GatingDecideError::EmptyPrincipal),
                "an approver id of {approver_id:?}"
            );
            assert!(
                owner.gates.get(&pending_id).is_some(),
                "the request stays pending"
            );
            assert_eq!(
                owner.gating_audit.len(),
                rows_before,
                "a refusal records nothing"
            );
        }
        let decided = owner
            .decide_gating_action(GatingDecideRequest {
                pending_id: pending_id.clone(),
                approver_id: "operator".to_string(),
                decision: GatingDecision::Approve,
                reason: None,
            })
            .expect("a decision under an approver id is taken");
        assert_eq!(decided.approver_id, "operator");
        assert!(!owner.gates.get(&pending_id).is_some());
    }

    #[test]
    fn owner_without_an_epoch_cannot_mint() {
        let mut owner = owner();
        owner.gating_epoch = None;
        let refused = owner.evaluate_gating_action(r3());
        assert_eq!(refused.outcome, GatingOutcome::SafeDraft);
        assert_eq!(
            refused.fallback_reason.as_deref(),
            Some("gating_identity_unavailable")
        );
        assert!(owner.list_gating_pending().is_empty());
        assert!(owner.gating_audit_entries(512).is_empty());
        assert_eq!(owner.gating_sequence, 0);
    }
}

#[cfg(test)]
#[cfg(any(not(feature = "unit-split"), feature = "unit-part-1"))]
#[allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]
mod notification_disposition_tests {
    use super::*;

    fn disposition(result: &Result<DeliveryRecord, DeliverySendError>) -> &'static str {
        let mut book = Book::default();
        let entry = GatingPendingEntry {
            action_id: "action".into(),
            pending_id: "pending".into(),
            actor_id: "caller".into(),
            action: "release".into(),
            risk_tier: GatingRiskTier::R3,
            requested_approver: None,
            approval_recipient: Some("recipient".into()),
            approval_channel: None,
            approval_route_id: Some("route".into()),
            approval_delivery_id: None,
            created_at_ms: 1,
            deadline_at_ms: u64::MAX,
            rationale: None,
            origin: None,
        };
        assert!(matches!(
            book.admit(&entry, GatingRequestMob::Launch, false),
            Some(Admission::Hold { publish: true })
        ));
        assert!(book.committed_notice("action", "pending", true));
        let disposition = book.finish_notice("action", "pending", result).unwrap();
        assert!(book.finish_notice("action", "pending", result).is_none());
        assert!(book.get("pending").is_some());
        disposition
    }

    fn record(status: DeliveryStatus) -> DeliveryRecord {
        DeliveryRecord {
            receipt_contract: crate::runtime::DeliveryReceiptContract::AdapterReceiptV1,
            delivery_id: "delivery-000001".to_string(),
            route_id: "route-1".to_string(),
            mob_id: None,
            recipient: "approvals@example.com".to_string(),
            sink: "email".to_string(),
            target_module: "delivery".to_string(),
            payload: Value::Null,
            status,
            attempts: vec![crate::runtime::DeliveryAttempt {
                attempt: 1,
                status,
                backoff_ms: 0,
            }],
            first_attempt_ms: 0,
            final_attempt_ms: 0,
            idempotency_key: None,
            sink_adapter: None,
        }
    }

    #[test]
    fn dispositions_separate_acknowledged_rejected_pre_entry_and_unknown() {
        assert_eq!(
            disposition(&Ok(record(DeliveryStatus::Sent))),
            "acknowledged"
        );
        assert_eq!(
            disposition(&Ok(record(DeliveryStatus::Failed))),
            "not_delivered"
        );
        assert_eq!(
            disposition(&Ok(record(DeliveryStatus::Unconfirmed))),
            "unknown"
        );
        for pre_entry in [
            DeliverySendError::DeliveryModuleNotLoaded,
            DeliverySendError::InvalidRecipient,
            DeliverySendError::DeliveryBoundary(RuntimeBoundaryError::Mcp(
                McpBoundaryError::McpRequired {
                    module_id: "delivery".to_string(),
                    flow: "send".to_string(),
                },
            )),
        ] {
            assert_eq!(disposition(&Err(pre_entry)), "not_sent");
        }
        assert_eq!(
            disposition(&Err(DeliverySendError::DeliveryBoundary(
                RuntimeBoundaryError::Mcp(McpBoundaryError::Timeout {
                    module_id: "delivery".to_string(),
                    operation: "send".to_string(),
                    timeout_ms: 1,
                })
            ))),
            "not_sent"
        );
    }
}

#[cfg(test)]
#[cfg(any(not(feature = "unit-split"), feature = "unit-part-2"))]
#[allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]
mod withdraw_tests {
    use super::*;
    use std::sync::Mutex;

    fn owner() -> MetaRuntimeHandle {
        crate::start_meta_runtime(
            crate::MetaConfig {
                modules: vec![],
                discovery: crate::DiscoverySpec {
                    namespace: "gating-withdraw".to_string(),
                    modules: vec![],
                },
                pre_spawn: vec![],
            },
            vec![],
            Duration::from_secs(1),
        )
        .expect("runtime starts")
    }

    fn r3() -> GatingEvaluateRequest {
        GatingEvaluateRequest {
            action: "Deploy".to_string(),
            actor_id: "worker".to_string(),
            risk_tier: GatingRiskTier::R3,
            rationale: None,
            requested_approver: Some("person:owner".to_string()),
            approval_recipient: None,
            approval_channel: None,
            approval_timeout_ms: None,
            entity: None,
            topic: None,
        }
    }

    fn pend(owner: &mut MetaRuntimeHandle) -> String {
        owner
            .evaluate_gating_action(r3())
            .pending_id
            .expect("an R3 action pends")
    }

    fn withdraw(pending_id: &str, reason: Option<&str>) -> GatingWithdrawRequest {
        GatingWithdrawRequest {
            pending_id: pending_id.to_string(),
            reason: reason.map(str::to_string),
        }
    }

    fn decide(pending_id: &str, decision: GatingDecision) -> GatingDecideRequest {
        GatingDecideRequest {
            pending_id: pending_id.to_string(),
            approver_id: "person:owner".to_string(),
            decision,
            reason: None,
        }
    }

    #[derive(Default)]
    struct Notices(Mutex<Vec<(String, bool, String)>>);
    impl GatingResolutionObserver for Notices {
        fn on_gating_resolution(&self, notice: &GatingResolutionNotice) {
            self.0
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .push((
                    notice.pending_id.clone(),
                    notice.approved,
                    notice.cause.clone(),
                ));
        }
    }

    #[test]
    fn full_capacity_preserves_every_live_id_and_only_expiry_frees_a_slot() {
        let mut host = owner();
        let first = pend(&mut host);
        for _ in 1..GATING_PENDING_MAX_RETAINED {
            pend(&mut host);
        }
        let expected = host.list_gating_pending();
        let refused = host.evaluate_gating_action(r3());
        assert_eq!(refused.outcome, GatingOutcome::SafeDraft);
        assert!(refused.pending_id.is_none());
        assert_eq!(refused.fallback_reason.as_deref(), Some("pending_capacity"));
        assert_eq!(host.list_gating_pending(), expected);
        let mut restarted = owner();
        restarted
            .restore_gating_state(host.gating_state_snapshot())
            .unwrap();
        assert_eq!(restarted.list_gating_pending(), expected);
        restarted
            .gates
            .set_deadline_for_test(&first, expected[0].created_at_ms);
        let replacement = pend(&mut restarted);
        let pending = restarted.list_gating_pending();
        assert_eq!(pending.len(), GATING_PENDING_MAX_RETAINED);
        assert_eq!(pending.last().unwrap().pending_id, replacement);
        assert!(matches!(restarted.gating_request_standing(&first),
            GatingRequestStanding::Ended{notice,..} if notice.cause=="timeout_fallback"));
    }

    #[test]
    fn refused_escalation_mints_no_ids_and_the_chain_remains_actionable() {
        let mut host = owner();
        let first = pend(&mut host);
        host.set_gating_escalation_routes(GatingEscalationRoutes {
            default: Some("person:owner".to_owned()),
            ..Default::default()
        });
        let mut current = first.clone();
        let deadline = host.list_gating_pending()[0].deadline_at_ms;
        for _ in 1..64 {
            current = host
                .decide_gating_action(decide(&current, GatingDecision::Escalate))
                .unwrap()
                .next_pending_id
                .unwrap();
        }
        let before = host.gating_state_snapshot();
        assert!(matches!(
            host.decide_gating_action(decide(&current, GatingDecision::Escalate)),
            Err(GatingDecideError::EscalationLimit)
        ));
        assert_eq!(host.gating_state_snapshot(), before);
        let mut restarted = owner();
        restarted.restore_gating_state(before).unwrap();
        assert_eq!(restarted.list_gating_pending()[0].deadline_at_ms, deadline);
        assert_eq!(
            restarted
                .withdraw_gating_action(withdraw(&first, None))
                .unwrap()
                .pending_id,
            current
        );
    }

    #[test]
    fn durable_writer_and_public_snapshot_have_the_same_bytes_across_churn() {
        let mut host = owner();
        host.set_gating_escalation_routes(GatingEscalationRoutes {
            default: Some("person:owner".to_owned()),
            ..Default::default()
        });
        let mut encoder = GatingSnapshotEncoder::default();
        let mut prior = None;
        let mut check = |owner: &mut MetaRuntimeHandle| {
            let state = owner.gating_state_snapshot();
            let public = serde_json::to_string(&state).unwrap();
            for _ in 0..2 {
                let delta = owner.gating_commit_rows(prior);
                prior = owner.gating_commit_revision();
                assert_eq!(encoder.encode(delta).unwrap(), public);
            }
        };
        check(&mut host);
        let first = pend(&mut host);
        let second = pend(&mut host);
        check(&mut host);
        // Advance the cache and lose that write. A later capture must
        // include both the omitted admission and the newer escalation.
        let committed = host.gating_commit_revision();
        let _third = pend(&mut host);
        drop(host.gating_commit_rows(committed));
        let next = host
            .decide_gating_action(decide(&first, GatingDecision::Escalate))
            .unwrap()
            .next_pending_id
            .unwrap();
        check(&mut host);
        host.decide_gating_action(decide(&next, GatingDecision::Approve))
            .unwrap();
        check(&mut host);
        for i in 0..GATING_PENDING_MAX_RETAINED + 1 {
            let mut request = r3();
            request.action = format!("review {i} — 🔎 \"\\");
            let id = host.evaluate_gating_action(request).pending_id.unwrap();
            host.withdraw_gating_action(withdraw(&id, None)).unwrap();
        }
        check(&mut host);
        let snapshot = host.gating_state_snapshot();
        let mut restarted = owner();
        restarted.restore_gating_state(snapshot).unwrap();
        restarted
            .withdraw_gating_action(withdraw(&second, None))
            .unwrap();
        check(&mut restarted);
        // A fresh import must replace cached content even if a row ID survives.
        let mut updated = restarted.gating_state_snapshot();
        updated.audit[0].detail = serde_json::json!({"upgrade":"format version"});
        let mut imported = owner();
        imported.restore_gating_state(updated).unwrap();
        check(&mut imported);
    }

    #[test]
    fn originless_named_request_keeps_its_time_and_aliases_after_audit_rollover() {
        let mut host = owner();
        let mob = meerkat_mob::MobId::from("other");
        let held = host.evaluate_gating_action_of_mob(r3(), Some(&mob));
        let first = held.pending_id.unwrap();
        let created = host.list_gating_pending()[0].created_at_ms;
        host.set_gating_escalation_routes(GatingEscalationRoutes {
            default: Some("person:owner".into()),
            ..Default::default()
        });
        let mut current = first.clone();
        for _ in 0..2 {
            current = host
                .decide_gating_action(decide(&current, GatingDecision::Escalate))
                .unwrap()
                .next_pending_id
                .unwrap();
        }
        for _ in 0..2048 {
            host.evaluate_gating_action(GatingEvaluateRequest {
                risk_tier: GatingRiskTier::R0,
                ..r3()
            });
        }
        let snapshot = host.gating_state_snapshot();
        assert!(!snapshot.audit.iter().any(|r| r.action_id == held.action_id));
        let mut restored = owner();
        restored.restore_gating_state(snapshot).unwrap();
        assert!(matches!(restored.gating_binding(&held.action_id),
            Some((Some(at),GatingRequestMob::Named(other))) if at==created && other==&mob));
        assert!(
            restored
                .decide_gating_action(decide(&first, GatingDecision::Approve))
                .is_err()
        );
        assert_eq!(
            restored
                .withdraw_gating_action(withdraw(&first, None))
                .unwrap()
                .pending_id,
            current
        );
        assert!(restored.list_gating_pending().is_empty());
    }

    #[test]
    fn interrupted_notice_is_closed_once_with_the_original_audience_even_after_a_decision() {
        for dispatch in [false, true] {
            let mut host = owner();
            let action = host.mint_gating_id("action").unwrap();
            let id = host.mint_gating_id("pending").unwrap();
            let origin = member_keyed_origin(Some("second"));
            let entry = GatingPendingEntry {
                action_id: action.clone(),
                pending_id: id.clone(),
                action: "release".into(),
                actor_id: "worker".into(),
                risk_tier: GatingRiskTier::R3,
                requested_approver: None,
                approval_recipient: Some("operator".into()),
                approval_channel: Some("email".into()),
                approval_route_id: Some("route".into()),
                approval_delivery_id: None,
                created_at_ms: 1,
                deadline_at_ms: u64::MAX,
                rationale: None,
                origin: Some(origin.clone()),
            };
            assert!(matches!(
                host.gates.admit(&entry, GatingRequestMob::Launch, false),
                Some(Admission::Hold { publish: true })
            ));
            if dispatch {
                assert!(host.gates.committed_notice(&action, &id, true));
                host.withdraw_gating_action(withdraw(&id, None)).unwrap();
            }
            let original = host.gating_state_snapshot();
            let mut candidate = owner();
            candidate.freeze_gating();
            candidate.restore_gating_state(original.clone()).unwrap();
            assert_eq!(
                candidate.gating_state_snapshot().protocol,
                original.protocol
            );
            let mut restored = owner();
            restored.restore_gating_state(original).unwrap();
            assert!(!restored.gates.committed_notice(&action, &id, true));
            let mut twice = owner();
            twice
                .restore_gating_state(restored.gating_state_snapshot())
                .unwrap();
            assert_eq!(twice.list_gating_pending().len(), usize::from(!dispatch));
            let audit = twice.gating_audit_entries(20);
            let rows: Vec<_> = audit
                .iter()
                .filter(|e| e.event_type == "approval_notification")
                .collect();
            assert_eq!(rows.len(), 1);
            assert_eq!(rows[0].detail["disposition"], "unknown");
            assert_eq!(rows[0].detail["origin"], serde_json::json!(origin));
        }
    }

    #[test]
    fn a_waiting_promotion_keeps_its_proof_through_churn_and_a_consumed_one_releases_it() {
        let mut host = owner();
        let prior = pend(&mut host);
        let mut legacy = host.gating_state_snapshot();
        legacy.version = 2;
        legacy.protocol = None;
        let mut upgraded = owner();
        upgraded.restore_gating_state(legacy).unwrap();
        upgraded.reconcile_promotion_consumers(std::iter::once(prior.as_str()));
        assert!(upgraded.promotion_hops(&prior).is_some());
        upgraded
            .decide_gating_action(decide(&prior, GatingDecision::Approve))
            .unwrap();
        for _ in 0..=GATING_PENDING_MAX_RETAINED {
            let id = pend(&mut upgraded);
            upgraded
                .withdraw_gating_action(withdraw(&id, None))
                .unwrap();
        }
        let mut restarted = owner();
        restarted
            .restore_gating_state(upgraded.gating_state_snapshot())
            .unwrap();
        assert!(matches!(
            restarted.gating_request_standing(&prior),
            GatingRequestStanding::Ended {
                approval: Some(GatingRecordedApproval::AsRequested),
                ..
            }
        ));
        // Consumption reached the memory store alone before the crash.
        // A concurrent new evaluation must keep its own reservation.
        let (fresh, _) = restarted.prepare_gating_action(r3(), None, None, true, None);
        let fresh = fresh.pending_id.unwrap();
        restarted.reconcile_promotion_consumers(std::iter::empty());
        assert!(restarted.promotion_hops(&prior).is_none());
        assert!(restarted.promotion_hops(&fresh).is_some());
        let another = pend(&mut restarted);
        restarted
            .withdraw_gating_action(withdraw(&another, None))
            .unwrap();
        let mut twice = owner();
        twice
            .restore_gating_state(restarted.gating_state_snapshot())
            .unwrap();
        assert!(twice.promotion_hops(&fresh).is_some());
    }

    #[test]
    fn a_v3_verdict_cannot_be_rewritten_by_an_audit_edit_or_forged_pending_payload() {
        let mut host = owner();
        let id = pend(&mut host);
        let mut inconsistent = host.gating_state_snapshot();
        inconsistent.pending[0].deadline_at_ms += 1;
        let mut reader = owner();
        assert!(reader.restore_gating_state(inconsistent).is_err());
        let mut inconsistent = host.gating_state_snapshot();
        inconsistent.pending[0].requested_approver = Some("different".into());
        assert!(reader.restore_gating_state(inconsistent).is_err());
        let mut inconsistent = host.gating_state_snapshot();
        inconsistent.pending[0].action.push_str(" changed");
        assert!(reader.restore_gating_state(inconsistent).is_err());
        host.decide_gating_action(decide(&id, GatingDecision::Approve))
            .unwrap();
        let mut stored = host.gating_state_snapshot();
        stored.audit.clear();
        reader.restore_gating_state(stored).unwrap();
        assert!(matches!(
            reader.gating_request_standing(&id),
            GatingRequestStanding::Ended {
                approval: Some(GatingRecordedApproval::AsRequested),
                ..
            }
        ));
        assert!(
            reader
                .decide_gating_action(decide(&id, GatingDecision::Reject))
                .is_err()
        );
    }

    #[test]
    fn a_host_withdrawal_removes_the_request_with_an_audit_and_no_approver() {
        let mut owner = owner();
        let notices = Arc::new(Notices::default());
        owner.register_gating_resolution_observer(notices.clone());
        let pending_id = pend(&mut owner);

        let result = owner
            .withdraw_gating_action(withdraw(&pending_id, Some("  obsolete  ")))
            .expect("the host withdraws its own request");

        assert_eq!(result.pending_id, pending_id);
        assert_eq!(result.actor_id, "worker");
        assert_eq!(result.outcome, GatingOutcome::SafeDraft);
        assert_eq!(result.withdrawn_by, "host");
        assert_eq!(result.reason.as_deref(), Some("obsolete"));
        assert!(owner.list_gating_pending().is_empty());
        let audit = owner.gating_audit_entries(10);
        let record = audit.last().expect("audit");
        assert_eq!(record.event_type, "request_withdrawn");
        assert_eq!(record.pending_id.as_deref(), Some(pending_id.as_str()));
        assert_eq!(record.outcome, GatingOutcome::SafeDraft);
        assert_eq!(record.detail["reason"], serde_json::json!("obsolete"));
        assert_eq!(record.detail["withdrawn_by"], serde_json::json!("host"));
        assert!(record.detail.get("approver_id").is_none());
        assert!(record.detail.get("decision").is_none());
        assert_eq!(
            notices.0.lock().unwrap().clone(),
            vec![(pending_id, false, "withdrawn".to_string())]
        );
    }

    #[test]
    fn a_withdrawn_request_cannot_be_decided_and_a_decided_one_cannot_be_withdrawn() {
        let mut owner = owner();
        let first = pend(&mut owner);
        owner
            .withdraw_gating_action(withdraw(&first, None))
            .expect("withdrawn");
        assert_eq!(
            owner.decide_gating_action(decide(&first, GatingDecision::Approve)),
            Err(GatingDecideError::UnknownPendingId(first.clone()))
        );
        assert_eq!(
            owner.withdraw_gating_action(withdraw(&first, None)),
            Err(GatingWithdrawError::UnknownPendingId(first.clone()))
        );

        let second = pend(&mut owner);
        owner
            .decide_gating_action(decide(&second, GatingDecision::Reject))
            .expect("decided");
        let before = owner.gating_state_snapshot();
        assert_eq!(
            owner.withdraw_gating_action(withdraw(&second, None)),
            Err(GatingWithdrawError::UnknownPendingId(second.clone()))
        );
        assert_eq!(owner.gating_state_snapshot(), before);
        let mut terminal = |id: &str| {
            owner
                .gating_audit_entries(50)
                .into_iter()
                .filter(|entry| {
                    entry.pending_id.as_deref() == Some(id)
                        && entry.event_type != "pending_created"
                        && entry.event_type != "approval_notification"
                })
                .map(|entry| entry.event_type)
                .collect::<Vec<_>>()
        };
        assert_eq!(terminal(&first), vec!["request_withdrawn"]);
        assert_eq!(terminal(&second), vec!["rejection_decided"]);
    }

    #[test]
    fn a_timed_out_request_cannot_be_withdrawn() {
        let mut owner = owner();
        let mut expiring = r3();
        expiring.approval_timeout_ms = Some(1);
        let pending_id = owner
            .evaluate_gating_action(expiring)
            .pending_id
            .expect("pends");
        std::thread::sleep(Duration::from_millis(GATING_APPROVAL_TIMEOUT_MIN_MS + 100));

        assert_eq!(
            owner.withdraw_gating_action(withdraw(&pending_id, None)),
            Err(GatingWithdrawError::UnknownPendingId(pending_id.clone()))
        );
        let events: Vec<_> = owner
            .gating_audit_entries(50)
            .into_iter()
            .filter(|entry| entry.pending_id.as_deref() == Some(pending_id.as_str()))
            .map(|entry| entry.event_type)
            .collect();
        assert!(events.contains(&"timeout_fallback".to_string()));
        assert!(!events.contains(&"request_withdrawn".to_string()));
    }

    #[test]
    fn withdrawing_an_escalated_request_withdraws_its_live_successor() {
        let mut owner = owner();
        owner.set_gating_escalation_routes(GatingEscalationRoutes {
            default: Some("person:deputy".to_string()),
            ..GatingEscalationRoutes::default()
        });
        let original = pend(&mut owner);
        let escalated = owner
            .decide_gating_action(decide(&original, GatingDecision::Escalate))
            .expect("escalated");
        let successor = escalated.next_pending_id.expect("a successor");
        // A second hop: the successor escalates again (the default route).
        let mut second_hop = decide(&successor, GatingDecision::Escalate);
        second_hop.approver_id = "person:deputy".to_string();
        let successor_2 = owner
            .decide_gating_action(second_hop)
            .expect("escalated again")
            .next_pending_id
            .expect("a second successor");

        let result = owner
            .withdraw_gating_action(withdraw(&original, Some("obsolete")))
            .expect("the requester withdraws the request it made");

        assert_eq!(
            result.pending_id, successor_2,
            "names the id actually withdrawn"
        );
        assert!(owner.list_gating_pending().is_empty());
        let rows: Vec<_> = owner
            .gating_audit_entries(50)
            .into_iter()
            .filter(|entry| entry.event_type == "request_withdrawn")
            .collect();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].pending_id.as_deref(), Some(successor_2.as_str()));
        let mut late = decide(&successor_2, GatingDecision::Approve);
        late.approver_id = "person:deputy".to_string();
        assert_eq!(
            owner.decide_gating_action(late),
            Err(GatingDecideError::UnknownPendingId(successor_2.clone()))
        );
        // The chain is spent: the original, the middle hop and the end all answer unknown.
        for id in [&original, &successor, &successor_2] {
            assert_eq!(
                owner.withdraw_gating_action(withdraw(id, None)),
                Err(GatingWithdrawError::UnknownPendingId(id.clone()))
            );
        }
    }

    /// A mob that is forgotten leaves no request of its members pending, an
    /// escalated one included: the live successor of a request a member of
    /// the mob made is withdrawn by the host and the waiting action is told
    /// so. The request of another mob's member stays pending.
    #[test]
    fn forgetting_a_mob_withdraws_an_escalated_requests_live_successor_and_tells_its_action() {
        let mut owner = owner();
        let notices = Arc::new(Notices::default());
        owner.register_gating_resolution_observer(notices.clone());
        owner.set_gating_escalation_routes(GatingEscalationRoutes {
            default: Some("person:deputy".to_string()),
            ..GatingEscalationRoutes::default()
        });
        let a_member_of = |mob: &str| GatingOrigin {
            mob_id: Some(meerkat_mob::MobId::from(mob)),
            identity: "worker".to_string(),
            conversation_id: None,
            interaction_id: None,
        };
        let original = owner
            .evaluate_gating_action_with_origin(r3(), Some(a_member_of("second")))
            .pending_id
            .expect("an R3 action pends");
        let of_another_mob = owner
            .evaluate_gating_action_with_origin(r3(), Some(a_member_of("third")))
            .pending_id
            .expect("an R3 action pends");
        let successor = owner
            .decide_gating_action(decide(&original, GatingDecision::Escalate))
            .expect("escalated")
            .next_pending_id
            .expect("a successor");

        owner.forget_mob(&meerkat_mob::MobId::from("second"));

        let still_pending: Vec<String> = owner
            .list_gating_pending()
            .into_iter()
            .map(|entry| entry.pending_id)
            .collect();
        assert_eq!(
            still_pending,
            vec![of_another_mob],
            "the forgotten mob's escalated request no longer waits, and the other mob's does"
        );
        let withdrawn: Vec<Option<String>> = owner
            .gating_audit_entries(50)
            .into_iter()
            .filter(|entry| entry.event_type == "request_withdrawn")
            .map(|entry| entry.pending_id)
            .collect();
        assert_eq!(
            withdrawn,
            vec![Some(successor.clone())],
            "the host withdrew the live successor"
        );
        assert_eq!(
            notices.0.lock().unwrap().last().cloned(),
            Some((successor, false, "withdrawn".to_string())),
            "the waiting action is told its request was withdrawn"
        );
    }

    /// A create under an id withdraws the waiting requests with no origin
    /// that name that id: those whose audit rows name the mob. A request
    /// whose rows name another mob, one whose rows name no mob (the launch
    /// mob's), and one none of whose evaluation's rows is retained, which
    /// names no mob, still wait.
    #[test]
    fn forgetting_a_mob_withdraws_the_requests_made_for_it_with_no_origin() {
        let mut first = owner();
        let of_the_gone_mob = pend(&mut first);
        let of_another_mob = pend(&mut first);
        let of_the_launch_mob = pend(&mut first);
        let of_no_known_mob = pend(&mut first);
        let mut stored = first.gating_state_snapshot();
        let action_of = |pending_id: &str| {
            stored
                .pending
                .iter()
                .find(|entry| entry.pending_id == pending_id)
                .map(|entry| entry.action_id.clone())
                .expect("the request waits")
        };
        // As an evaluation for a mob writes its rows, and as an audit that
        // kept only its newest rows holds them.
        let named: std::collections::BTreeMap<String, &str> = [
            (action_of(&of_the_gone_mob), "second"),
            (action_of(&of_another_mob), "third"),
        ]
        .into_iter()
        .collect();
        let lost = action_of(&of_no_known_mob);
        stored.as_v2_for_test();
        stored.audit.retain(|entry| entry.action_id != lost);
        for entry in &mut stored.audit {
            if let Some(mob) = named.get(&entry.action_id) {
                entry.detail["request_mob_id"] = serde_json::json!(mob);
            }
        }
        let mut owner = owner();
        owner
            .restore_gating_state(stored)
            .expect("the stored state is restored");

        owner.forget_mob(&meerkat_mob::MobId::from("second"));

        let still_pending: Vec<String> = owner
            .list_gating_pending()
            .into_iter()
            .map(|entry| entry.pending_id)
            .collect();
        assert_eq!(
            still_pending,
            vec![of_another_mob, of_the_launch_mob, of_no_known_mob],
            "the request that names the mob no longer waits, and every other does"
        );
        let withdrawn: Vec<(Option<String>, Value)> = owner
            .gating_audit_entries(512)
            .into_iter()
            .filter(|entry| entry.event_type == "request_withdrawn")
            .map(|entry| (entry.pending_id, entry.detail["reason"].clone()))
            .collect();
        assert_eq!(
            withdrawn,
            vec![(
                Some(of_the_gone_mob),
                serde_json::json!("the mob the request was made for is gone")
            )],
            "the one withdrawal is of the request that names the mob"
        );
    }

    #[test]
    fn an_escalation_chain_that_ended_in_a_verdict_answers_unknown() {
        let mut owner = owner();
        owner.set_gating_escalation_routes(GatingEscalationRoutes {
            default: Some("person:deputy".to_string()),
            ..GatingEscalationRoutes::default()
        });
        let original = pend(&mut owner);
        let successor = owner
            .decide_gating_action(decide(&original, GatingDecision::Escalate))
            .expect("escalated")
            .next_pending_id
            .expect("a successor");
        let mut reject = decide(&successor, GatingDecision::Reject);
        reject.approver_id = "person:deputy".to_string();
        owner.decide_gating_action(reject).expect("rejected");
        let before = owner.gating_state_snapshot();

        assert_eq!(
            owner.withdraw_gating_action(withdraw(&original, None)),
            Err(GatingWithdrawError::UnknownPendingId(original.clone()))
        );
        assert_eq!(owner.gating_state_snapshot(), before);
    }

    #[test]
    fn restore_refuses_a_pending_entry_that_also_has_a_withdrawal() {
        let mut first = owner();
        let pending_id = pend(&mut first);
        let open = first.gating_state_snapshot();
        first
            .withdraw_gating_action(withdraw(&pending_id, None))
            .expect("withdrawn");
        let mut forged = first.gating_state_snapshot();
        // Put the withdrawn entry back next to its request_withdrawn row.
        forged.pending = open.pending;

        let mut second = owner();
        assert_eq!(
            second.restore_gating_state(forged),
            Err(GatingStateRestoreError::InvalidSnapshot(
                "resolved request is also pending"
            ))
        );
    }

    #[test]
    fn a_console_decision_after_a_host_withdrawal_is_refused() {
        // The console decides through decide_gating_action_attested, which
        // shares decide_gating_action_fenced with the authorized variant
        // called here; after the host withdrew the request it sees no entry
        // and is refused.
        let mut owner = owner();
        let pending_id = pend(&mut owner);
        owner
            .withdraw_gating_action(withdraw(&pending_id, None))
            .expect("withdrawn");
        let before = owner.gating_state_snapshot();
        let mut saw_entry = None;
        let (result, _notices) = owner.decide_gating_action_authorized(
            decide(&pending_id, GatingDecision::Approve),
            |entry| {
                saw_entry = Some(entry.is_some());
                Ok::<_, ()>(GatingDecider {
                    principal: "owner@example.test".to_string(),
                    held_approver_ids: ["person:owner".to_string()].into_iter().collect(),
                })
            },
        );
        assert_eq!(saw_entry, Some(false));
        assert_eq!(
            result,
            Ok(Err(GatingDecideError::UnknownPendingId(pending_id)))
        );
        assert_eq!(owner.gating_state_snapshot(), before);
    }

    /// A request the deciding surface does not show its caller is decided
    /// exactly as an id that is not pending: the authorizer is asked as for
    /// no entry, the owner answers as it answers an unknown id (also when it
    /// can mint no ids), and nothing changes. A request the surface shows
    /// is decided as before.
    #[test]
    fn a_request_not_shown_to_its_caller_is_decided_as_an_id_that_is_not_pending() {
        const NOT_PENDING: &str = "gate-pending-never-minted";
        let evidence = GatingDecisionEvidence {
            mcp_token_id: None,
            assurance: meerkat_core::ApprovalAssurance::PersonAuthenticated,
            login_scope_digest: "digest".to_string(),
        };
        let mut owner = owner();
        let pending_id = pend(&mut owner);
        let before = owner.gating_state_snapshot();
        let mut asked = Vec::new();
        let mut decide_as = |owner: &mut MetaRuntimeHandle, id: &str, shown: bool| {
            let (result, _notices) = owner.decide_gating_action_attested(
                decide(id, GatingDecision::Approve),
                &evidence,
                |_| shown,
                |entry| {
                    asked.push(entry.is_some());
                    Ok::<_, ()>(GatingDecider {
                        principal: "owner@example.test".to_string(),
                        held_approver_ids: ["person:owner".to_string()].into_iter().collect(),
                    })
                },
            );
            result
        };
        let withheld = decide_as(&mut owner, &pending_id, false);
        let absent = decide_as(&mut owner, NOT_PENDING, true);
        assert_eq!(
            withheld,
            Ok(Err(GatingDecideError::UnknownPendingId(pending_id.clone())))
        );
        assert_eq!(
            absent,
            Ok(Err(GatingDecideError::UnknownPendingId(
                NOT_PENDING.to_string()
            )))
        );
        assert_eq!(owner.gating_state_snapshot(), before, "nothing changed");

        // An owner that can mint no ids answers both the same way.
        let sequence = owner.gating_sequence;
        owner.gating_sequence = u64::MAX;
        let withheld = decide_as(&mut owner, &pending_id, false);
        let absent = decide_as(&mut owner, NOT_PENDING, true);
        assert!(
            matches!(withheld, Ok(Err(GatingDecideError::IdsUnavailable(_)))),
            "{withheld:?}"
        );
        assert_eq!(withheld, absent);
        owner.gating_sequence = sequence;

        let shown = decide_as(&mut owner, &pending_id, true);
        assert!(matches!(shown, Ok(Ok(_))), "{shown:?}");
        assert_eq!(asked, [false, false, false, false, true]);
    }

    #[test]
    fn a_withdrawal_that_cannot_mint_its_audit_changes_nothing() {
        let mut owner = owner();
        let pending_id = pend(&mut owner);
        owner.gating_sequence = u64::MAX;
        let before = owner.list_gating_pending();
        assert!(matches!(
            owner.withdraw_gating_action(withdraw(&pending_id, None)),
            Err(GatingWithdrawError::IdsUnavailable(_))
        ));
        assert_eq!(owner.list_gating_pending(), before);
    }

    #[test]
    fn a_snapshot_holding_a_withdrawal_restores() {
        let mut first = owner();
        let withdrawn = pend(&mut first);
        let open = pend(&mut first);
        first
            .withdraw_gating_action(withdraw(&withdrawn, Some("obsolete")))
            .expect("withdrawn");
        let snapshot = first.gating_state_snapshot();

        let mut second = owner();
        second
            .restore_gating_state(snapshot)
            .expect("a snapshot with a withdrawal restores");
        let pending: Vec<_> = second
            .list_gating_pending()
            .into_iter()
            .map(|entry| entry.pending_id)
            .collect();
        assert_eq!(pending, vec![open]);
        assert_eq!(
            second.decide_gating_action(decide(&withdrawn, GatingDecision::Approve)),
            Err(GatingDecideError::UnknownPendingId(withdrawn))
        );
    }

    #[test]
    fn rpc_withdraw_is_a_listed_host_method_with_typed_errors() {
        let mut owner = owner();
        let pending_id = pend(&mut owner);
        let call = |method: &str, params: Value| {
            serde_json::json!({"jsonrpc": "2.0", "id": 1, "method": method, "params": params})
                .to_string()
        };
        let rpc = |owner: &mut MetaRuntimeHandle, line: String| -> Value {
            serde_json::from_str(&crate::handle_meta_rpc_json(
                owner,
                &line,
                Duration::from_secs(1),
            ))
            .expect("response")
        };

        let capabilities = rpc(&mut owner, call("meta/capabilities", serde_json::json!({})));
        assert!(
            capabilities["result"]["methods"]
                .as_array()
                .expect("methods")
                .contains(&serde_json::json!("meta/gating/withdraw"))
        );
        let missing = rpc(
            &mut owner,
            call("meta/gating/withdraw", serde_json::json!({})),
        );
        assert_eq!(missing["error"]["code"], serde_json::json!(-32602));
        let bad_reason = rpc(
            &mut owner,
            call(
                "meta/gating/withdraw",
                serde_json::json!({"pending_id": pending_id, "reason": 7}),
            ),
        );
        assert_eq!(bad_reason["error"]["code"], serde_json::json!(-32602));

        let done = rpc(
            &mut owner,
            call(
                "meta/gating/withdraw",
                serde_json::json!({"pending_id": pending_id, "reason": "obsolete"}),
            ),
        );
        assert_eq!(done["result"]["withdrawn_by"], serde_json::json!("host"));
        assert_eq!(done["result"]["outcome"], serde_json::json!("safe_draft"));
        let again = rpc(
            &mut owner,
            call(
                "meta/gating/withdraw",
                serde_json::json!({"pending_id": pending_id}),
            ),
        );
        assert_eq!(again["error"]["code"], serde_json::json!(-32602));
        let decided = rpc(
            &mut owner,
            call(
                "meta/gating/decide",
                serde_json::json!({
                    "pending_id": pending_id, "approver_id": "person:owner", "decision": "approve",
                }),
            ),
        );
        assert_eq!(decided["error"]["code"], serde_json::json!(-32602));
    }

    fn member_keyed_origin(mob_id: Option<&str>) -> GatingOrigin {
        GatingOrigin {
            mob_id: mob_id.map(meerkat_mob::MobId::from),
            identity: "alice".to_string(),
            conversation_id: None,
            interaction_id: None,
        }
    }

    /// Two mobs of one host each have a member named `alice`, and each asks
    /// for an approval. The gating owner's requests are the host's: each
    /// keeps the member it came from, mob and identity, across the owner's
    /// stored state, and a caller who may view one alice sees her request
    /// and not the other's.
    #[test]
    fn member_keyed_gating_two_mobs_members_of_one_name_keep_their_own_requests() {
        let mut gating = owner();
        let of_launch =
            gating.evaluate_gating_action_with_origin(r3(), Some(member_keyed_origin(None)));
        let of_second = gating
            .evaluate_gating_action_with_origin(r3(), Some(member_keyed_origin(Some("second"))));
        assert_eq!(of_launch.outcome, GatingOutcome::PendingApproval);
        assert_eq!(of_second.outcome, GatingOutcome::PendingApproval);

        // The stored state keeps each origin's mob, and a restored owner
        // reads the same members.
        let snapshot = gating.gating_state_snapshot();
        let stored = serde_json::to_string(&snapshot).expect("snapshot");
        let mut restored = owner();
        restored
            .restore_gating_state(serde_json::from_str(&stored).expect("stored state"))
            .expect("restore");
        let default_mob = crate::member_key::DefaultMob::new(meerkat_mob::MobId::from("launch"));
        let pending = restored.list_gating_pending();
        let mobs = pending
            .iter()
            .map(|entry| {
                entry
                    .origin
                    .as_ref()
                    .expect("origin")
                    .mob(&default_mob)
                    .to_string()
            })
            .collect::<Vec<_>>();
        assert_eq!(mobs, ["launch", "second"]);

        // Bob may view the default mob's alice. The second mob's alice is
        // private to someone else.
        let access = crate::access::AccessController::disabled();
        access.record_agent_attributes(crate::access::AgentResourceAttributes {
            identity: "alice".to_string(),
            ..Default::default()
        });
        access.record_agent_attributes_in(
            &meerkat_mob::MobId::from("second"),
            crate::access::AgentResourceAttributes {
                identity: "alice".to_string(),
                labels: std::collections::BTreeMap::from([(
                    crate::access::PRIVATE_TO_LABEL.to_string(),
                    "person:dana".to_string(),
                )]),
                ..Default::default()
            },
        );
        let bob = access.view_for_subject(Some("bob@example.test"));
        let visible = pending
            .iter()
            .filter(|entry| {
                crate::http_console::gating_origin_agent_viewable(
                    &bob,
                    entry.origin.as_ref().expect("origin"),
                )
            })
            .map(|entry| entry.pending_id.clone())
            .collect::<Vec<_>>();
        assert_eq!(
            visible,
            [of_launch.pending_id.expect("pending")],
            "bob sees the request of the alice he may view, and not the other's"
        );
    }

    /// A gating request stored before origins named a mob has none: its
    /// member is the default mob's, never the member of that name in
    /// another mob, and the owner writes it back as it was.
    #[test]
    fn member_keyed_gating_an_origin_stored_without_a_mob_is_the_default_mobs() {
        let mut first = owner();
        first.evaluate_gating_action_with_origin(r3(), Some(member_keyed_origin(None)));
        let mut stored = serde_json::to_value(first.gating_state_snapshot()).expect("snapshot");
        let origin = &stored["pending"][0]["origin"];
        assert_eq!(
            origin,
            &serde_json::json!({ "identity": "alice" }),
            "an origin of the default mob is stored as it always was"
        );
        let mut restored = owner();
        restored
            .restore_gating_state(serde_json::from_value(stored.clone()).expect("stored state"))
            .expect("restore");
        let default_mob = crate::member_key::DefaultMob::new(meerkat_mob::MobId::from("launch"));
        let pending = restored.list_gating_pending();
        let origin = pending[0].origin.as_ref().expect("origin");
        assert_eq!(origin.mob(&default_mob), meerkat_mob::MobId::from("launch"));

        let access = crate::access::AccessController::disabled();
        access.record_agent_attributes_in(
            &meerkat_mob::MobId::from("second"),
            crate::access::AgentResourceAttributes {
                identity: "alice".to_string(),
                labels: std::collections::BTreeMap::from([(
                    crate::access::PRIVATE_TO_LABEL.to_string(),
                    "person:dana".to_string(),
                )]),
                ..Default::default()
            },
        );
        let bob = access.view_for_subject(Some("bob@example.test"));
        assert!(
            crate::http_console::gating_origin_agent_viewable(&bob, origin),
            "the stored request is the default mob's alice's, whom nothing hides"
        );

        // A blank mob names no mob: the owner refuses the state rather than
        // read it as the default mob's.
        stored["pending"][0]["origin"]["mob_id"] = serde_json::json!(" ");
        let refused =
            owner().restore_gating_state(serde_json::from_value(stored).expect("stored state"));
        assert!(refused.is_err(), "{refused:?}");
    }

    /// A blank mob (an empty id, or only white space) in an origin names no
    /// mob. The gating owner fails closed on it and never reads such an
    /// origin as the default mob's member: it refuses a stored state that
    /// holds one, in a pending request and in an audit entry alike, and a
    /// request that is evaluated with one is not recorded, neither as a
    /// pending request nor in the audit. No released version writes a blank
    /// mob, so no state a host stored meets this. The default mob is named
    /// by leaving the mob out.
    #[test]
    fn member_keyed_gating_a_blank_or_whitespace_mob_in_an_origin_is_refused_and_never_the_default_mobs()
     {
        let mut first = owner();
        first.evaluate_gating_action_with_origin(r3(), Some(member_keyed_origin(Some("second"))));
        let stored = serde_json::to_value(first.gating_state_snapshot()).expect("snapshot");
        assert_eq!(
            stored["pending"][0]["origin"]["mob_id"],
            serde_json::json!("second")
        );
        let audit_with_origin = stored["audit"]
            .as_array()
            .expect("audit")
            .iter()
            .position(|entry| entry["detail"]["origin"]["mob_id"] == serde_json::json!("second"))
            .expect("an audit entry that carries the origin");
        owner()
            .restore_gating_state(serde_json::from_value(stored.clone()).expect("stored state"))
            .expect("the state as it was stored restores");

        for blank in ["", " ", "\t"] {
            let mut in_pending = stored.clone();
            in_pending["pending"][0]["origin"]["mob_id"] = serde_json::json!(blank);
            let refused = owner()
                .restore_gating_state(serde_json::from_value(in_pending).expect("stored state"));
            assert!(
                refused.is_err(),
                "{blank:?} in a pending origin: {refused:?}"
            );

            let mut in_audit = stored.clone();
            in_audit["audit"][audit_with_origin]["detail"]["origin"]["mob_id"] =
                serde_json::json!(blank);
            let refused = owner()
                .restore_gating_state(serde_json::from_value(in_audit).expect("stored state"));
            assert!(
                refused.is_err(),
                "{blank:?} in an audit origin: {refused:?}"
            );

            let mut gating = owner();
            gating.evaluate_gating_action_with_origin(r3(), Some(member_keyed_origin(Some(blank))));
            assert!(
                gating.list_gating_pending().is_empty(),
                "{blank:?}: a request of a member of no mob is pending"
            );
            let recorded = serde_json::to_value(gating.gating_state_snapshot()).expect("snapshot");
            assert_eq!(
                recorded["audit"],
                serde_json::json!([]),
                "{blank:?}: a request of a member of no mob is in the audit"
            );
        }
    }

    /// The origin of a gating request as a release before origins named a
    /// mob reads it: three members, and no refusal of a member it does not
    /// know.
    #[derive(Debug, serde::Deserialize, serde::Serialize)]
    struct OriginBeforeOriginsNamedAMob {
        identity: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        conversation_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        interaction_id: Option<String>,
    }

    /// A release before origins named a mob reads the origin of another
    /// mob's member as the default mob's member of that name, and writes it
    /// back without the mob. Version 3 requires a reader that
    /// understands the approval ledger, including the mob binding.
    #[test]
    fn member_keyed_gating_an_earlier_build_reads_an_origin_of_another_mob_as_the_default_mobs() {
        let mut first = owner();
        first.evaluate_gating_action_with_origin(r3(), Some(member_keyed_origin(Some("second"))));
        let stored = serde_json::to_value(first.gating_state_snapshot()).expect("snapshot");
        assert_eq!(
            stored["version"],
            serde_json::json!(3),
            "an earlier build must refuse a protocol it cannot preserve"
        );
        let origin = &stored["pending"][0]["origin"];
        assert_eq!(
            origin,
            &serde_json::json!({ "mob_id": "second", "identity": "alice" }),
            "the origin of another mob's member is stored with its mob"
        );
        let earlier: OriginBeforeOriginsNamedAMob =
            serde_json::from_value(origin.clone()).expect("an earlier build reads the origin");
        assert_eq!(earlier.identity, "alice");
        assert_eq!(
            serde_json::to_value(&earlier).expect("written back"),
            serde_json::json!({ "identity": "alice" }),
            "written back as the default mob's alice"
        );
    }

    /// The state an owner left with one request pending, its deadline
    /// passed since.
    fn state_with_a_request_past_its_deadline() -> (GatingStateSnapshot, String) {
        let mut first = owner();
        let pending_id = pend(&mut first);
        let mut state = first.gating_state_snapshot();
        for entry in &mut state.pending {
            entry.deadline_at_ms = entry.created_at_ms;
        }
        state.sync_deadlines_for_test();
        (state, pending_id)
    }

    /// A frozen owner holds the state it is restored from and changes none
    /// of it. A request past its deadline stays pending in its reads, with
    /// no timeout row. An evaluation answers a safe draft and is recorded
    /// nowhere. A decision and a withdrawal are refused and leave the
    /// request pending. No observer is told anything.
    #[test]
    fn a_frozen_owner_holds_the_restored_state_and_changes_none_of_it() {
        let (state, pending_id) = state_with_a_request_past_its_deadline();
        let mut frozen = owner();
        let notices = Arc::new(Notices::default());
        frozen.register_gating_resolution_observer(notices.clone());
        frozen.freeze_gating();
        frozen
            .restore_gating_state(state.clone())
            .expect("a frozen owner restores");
        let shown = |frozen: &mut MetaRuntimeHandle| {
            (
                frozen.list_gating_pending(),
                frozen.gating_audit_after(None).entries,
                frozen.gating_audit_entries(512),
            )
        };
        let as_restored = (
            state.pending.clone(),
            state.audit.clone(),
            state.audit.clone(),
        );
        assert_eq!(shown(&mut frozen), as_restored);

        let evaluated = frozen.evaluate_gating_action(r3());
        assert_eq!(
            (
                evaluated.outcome,
                evaluated.pending_id,
                evaluated.action_id.as_str(),
                evaluated.fallback_reason.as_deref()
            ),
            (GatingOutcome::SafeDraft, None, "", Some("candidate_launch"))
        );
        assert_eq!(
            frozen.decide_gating_action(decide(&pending_id, GatingDecision::Approve)),
            Err(GatingDecideError::IdsUnavailable(
                GatingIdUnavailable::EpochUnavailable
            ))
        );
        assert_eq!(
            frozen.withdraw_gating_action(withdraw(&pending_id, None)),
            Err(GatingWithdrawError::IdsUnavailable(
                GatingIdUnavailable::EpochUnavailable
            ))
        );

        assert_eq!(shown(&mut frozen), as_restored);
        let exported = frozen.gating_state_snapshot();
        assert_eq!(
            (exported.pending, exported.audit, exported.next_sequence),
            (state.pending, state.audit, 0),
            "a frozen owner's export holds what it was restored from, and no id of its own"
        );
        assert!(
            notices.0.lock().unwrap().is_empty(),
            "a frozen owner tells no observer anything"
        );
    }

    /// Control: an owner that is not frozen resolves the same state at its
    /// restore, as before. The request is no longer pending, the audit holds
    /// its one timeout, and the observer registered by then is told.
    #[test]
    fn an_owner_that_is_not_frozen_resolves_a_restored_request_past_its_deadline() {
        let (state, pending_id) = state_with_a_request_past_its_deadline();
        let mut live = owner();
        let notices = Arc::new(Notices::default());
        live.register_gating_resolution_observer(notices.clone());
        live.restore_gating_state(state).expect("restores");
        assert!(live.list_gating_pending().is_empty());
        let timeouts = live
            .gating_audit_after(None)
            .entries
            .into_iter()
            .filter(|entry| {
                entry.event_type == "timeout_fallback"
                    && entry.pending_id.as_deref() == Some(pending_id.as_str())
            })
            .count();
        assert_eq!(timeouts, 1);
        assert_eq!(
            notices.0.lock().unwrap().clone(),
            vec![(pending_id, false, "timeout_fallback".to_string())]
        );
    }

    /// The timeout an owner applies as it restores is told to the observer
    /// that registers after the restore. A launch restores its gating state
    /// before any observer exists, so the notice of a request that timed
    /// out while no launch ran is held for the first observer, which is
    /// told with the owner's next notices.
    #[test]
    fn a_timeout_applied_at_restore_is_told_to_the_observer_that_registers_after_it() {
        let (state, pending_id) = state_with_a_request_past_its_deadline();
        let mut live = owner();
        live.restore_gating_state(state).expect("restores");
        assert!(live.list_gating_pending().is_empty());
        let notices = Arc::new(Notices::default());
        live.register_gating_resolution_observer(notices.clone());
        // The owner's next operation carries the notice it held.
        let _ = live.list_gating_pending();
        assert_eq!(
            notices.0.lock().unwrap().clone(),
            vec![(pending_id, false, "timeout_fallback".to_string())]
        );
    }
}
