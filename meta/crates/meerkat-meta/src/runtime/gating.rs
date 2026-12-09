//! Gating subsystem — policy evaluation, audit logging, and module-backed decisions.

use super::module_boundary::{
    CORE_MODULE_MCP_TIMEOUT, MEMORY_CONFLICT_READ_MCP_TOOL, call_module_mcp_tool_json,
    mcp_required_error, module_uses_mcp,
};
use super::*;

/// The event type of the audit entry gating leaves when it cannot read
/// whether a memory conflict applies. Its `detail.error` is the failed
/// read's error text.
pub(crate) const MEMORY_CONFLICT_LOOKUP_FAILED_EVENT: &str = "memory_conflict_lookup_failed";

/// The event type of the audit entry an evaluation leaves when it is
/// refused at the owner's bound of requests that wait
/// ([`GATING_PENDING_MAX_RETAINED`]).
const GATING_PENDING_LIMIT_BLOCKED_EVENT: &str = "pending_limit_blocked";

/// Why the set of requests that wait refuses an entry: it holds as many as
/// the owner keeps. It is the `fallback_reason` of the safe draft an
/// evaluation is answered there.
const GATING_PENDING_LIMIT_REASON: &str = "pending_limit_reached";

/// The set of requests that wait holds as many as the owner keeps
/// ([`GATING_PENDING_MAX_RETAINED`]), and the entry put to it is not held.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct GatingPendingLimitReached;

/// The `kind` of the delivery payload that notifies an approval route's
/// recipient of a pending request. The payload carries the request's id
/// and action text.
pub(crate) const APPROVAL_NOTIFICATION_KIND: &str = "gating_approval_request";

/// The key, in an audit row's `detail`, of the mob a request with no origin
/// was made for, where that is a mob beside the host's launch mob: the id of
/// that mob. Every row an evaluation for such a mob writes carries it, and
/// every later row of the action takes it from a retained earlier one. A
/// request made for the launch mob has no row with the key.
pub(crate) const GATING_REQUEST_MOB_KEY: &str = "request_mob_id";

/// The mob a gating request with no origin was made for, as the retained
/// audit rows of its action tell it.
#[derive(Debug, Clone, PartialEq, Eq)]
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
        "evaluated"
        | "conflict_blocked"
        | MEMORY_CONFLICT_LOOKUP_FAILED_EVENT
        | GATING_PENDING_LIMIT_BLOCKED_EVENT => true,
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

/// How an approval notification ended, for the `approval_notification`
/// audit event:
/// - `acknowledged`: the delivery owner reports it sent;
/// - `not_delivered`: the delivery owner reports another status;
/// - `not_sent`: refused before the delivery module was called;
/// - `unknown`: the module call failed, so it may or may not have gone out.
fn approval_notification_disposition(
    sent: &Result<DeliveryRecord, DeliverySendError>,
) -> &'static str {
    match sent {
        Ok(record) if record.status == "sent" => "acknowledged",
        Ok(_) => "not_delivered",
        Err(DeliverySendError::DeliveryBoundary(RuntimeBoundaryError::Mcp(
            McpBoundaryError::McpRequired { .. },
        ))) => "not_sent",
        Err(DeliverySendError::DeliveryBoundary(_)) => "unknown",
        // Every other refusal happens before the delivery module is called.
        Err(
            DeliverySendError::DeliveryModuleNotLoaded
            | DeliverySendError::InvalidRouteTarget(_)
            | DeliverySendError::InvalidRouteId
            | DeliverySendError::UnknownRouteId(_)
            | DeliverySendError::ForgedResolution
            | DeliverySendError::ResolutionOfAnotherMob { .. }
            | DeliverySendError::InvalidRecipient
            | DeliverySendError::InvalidSink
            | DeliverySendError::InvalidIdempotencyKey
            | DeliverySendError::IdempotencyPayloadMismatch
            | DeliverySendError::RateLimited { .. },
        ) => "not_sent",
    }
}

fn validate_gating_snapshot(snapshot: &GatingStateSnapshot) -> Result<(), GatingStateRestoreError> {
    use GatingStateRestoreError::InvalidSnapshot;
    let legacy = match snapshot.version {
        1 => true,
        2 => false,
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
    let valid_id = |value: &str, prefix: &str| match parse_gating_id(value, prefix) {
        Some(GatingIdForm::Legacy(sequence)) => !legacy || sequence < snapshot.next_sequence,
        Some(GatingIdForm::Epoch { epoch, sequence }) => {
            !legacy
                && (snapshot.owner_epoch.as_deref() != Some(epoch)
                    || sequence < snapshot.next_sequence)
        }
        None => false,
    };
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
            version: 2,
            owner_epoch: self.gating_epoch.clone(),
            next_sequence: self.gating_sequence,
            pending: self
                .gating_pending_order
                .iter()
                .filter_map(|id| self.gating_pending.get(id).cloned())
                .collect(),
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
        if self.gating_sequence != 0
            || !self.gating_pending.is_empty()
            || !self.gating_pending_order.is_empty()
            || !self.gating_audit.is_empty()
        {
            return Err(GatingStateRestoreError::RuntimeNotPristine);
        }
        validate_gating_snapshot(&snapshot)?;
        self.gating_pending_order = snapshot
            .pending
            .iter()
            .map(|entry| entry.pending_id.clone())
            .collect();
        self.gating_pending = snapshot
            .pending
            .into_iter()
            .map(|entry| (entry.pending_id.clone(), entry))
            .collect();
        self.gating_audit = snapshot.audit;
        self.refresh_gating_timeouts();
        self.flush_gating_notices();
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
    /// Mint the next gate identity of `kind` (`action`, `pending` or `audit`)
    /// under this owner's epoch. Exhaustion fails; it never wraps or repeats.
    fn mint_gating_id(&mut self, kind: &str) -> Result<String, GatingIdUnavailable> {
        let epoch = self
            .gating_epoch
            .as_deref()
            .ok_or(GatingIdUnavailable::EpochUnavailable)?;
        let sequence = self.gating_sequence;
        let next = sequence
            .checked_add(1)
            .ok_or(GatingIdUnavailable::SequenceExhausted)?;
        let id = format!("gate-{kind}-{GATING_ID_FORMAT}-{epoch}-{sequence:06}");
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
        // A row of a request made for a mob names that mob as a retained
        // earlier row of its action does: every row of such an action
        // tells its mob while one row of it is retained.
        if entry.detail.get(GATING_REQUEST_MOB_KEY).is_none()
            && let Some(mob_id) = self
                .gating_audit
                .iter()
                .rev()
                .filter(|earlier| earlier.action_id == entry.action_id)
                .find_map(|earlier| {
                    earlier
                        .detail
                        .get(GATING_REQUEST_MOB_KEY)
                        .and_then(Value::as_str)
                })
                .map(str::to_string)
        {
            name_gating_request_mob(&mut entry.detail, &mob_id);
        }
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
        let expired = self
            .gating_pending
            .iter()
            .filter(|(_, entry)| now_ms >= entry.deadline_at_ms)
            .map(|(pending_id, _)| pending_id.clone())
            .collect::<Vec<_>>();
        for pending_id in expired {
            // Without an audit identity the expiry cannot be recorded, so the
            // entry stays pending; deciding it is refused the same way.
            let audit_id = match self.mint_gating_id("audit") {
                Ok(audit_id) => audit_id,
                Err(unavailable) => {
                    tracing::warn!(%pending_id, %unavailable, "gating timeout not recorded");
                    return;
                }
            };
            if let Some(expired_entry) = self.gating_pending.remove(&pending_id) {
                self.gating_pending_order
                    .retain(|candidate| candidate != &pending_id);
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
    }
    /// Whether the set of requests that wait holds as many as the owner
    /// keeps.
    fn gating_pending_at_limit(&self) -> bool {
        self.gating_pending.len() >= GATING_PENDING_MAX_RETAINED
    }

    /// Hold `entry` among the requests that wait, behind those that wait
    /// already.
    ///
    /// The owner keeps at most [`GATING_PENDING_MAX_RETAINED`] of them, and
    /// a request that waits is somebody's open decision: none is ended to
    /// make room for another. An entry that would take the set past its
    /// bound is refused here and the set stays as it was. An evaluation
    /// answers the bound before it comes here, and the successor of an
    /// escalation takes the place its request left, so neither is refused:
    /// the refusal is for whatever else would grow the set, and it is said
    /// in the log.
    fn upsert_gating_pending_entry(
        &mut self,
        entry: GatingPendingEntry,
    ) -> Result<(), GatingPendingLimitReached> {
        let pending_id = entry.pending_id.clone();
        if !self.gating_pending.contains_key(&pending_id) && self.gating_pending_at_limit() {
            tracing::warn!(
                %pending_id,
                action_id = %entry.action_id,
                limit = GATING_PENDING_MAX_RETAINED,
                reason = GATING_PENDING_LIMIT_REASON,
                "gating request not held: as many requests wait as the owner keeps"
            );
            return Err(GatingPendingLimitReached);
        }
        self.gating_pending.insert(pending_id.clone(), entry);
        self.gating_pending_order
            .retain(|candidate| candidate != &pending_id);
        self.gating_pending_order.push(pending_id);
        Ok(())
    }

    /// Answer an evaluation the owner does not take because as many
    /// requests wait as it keeps: one audit row, and a safe draft with the
    /// reason and no pending entry. Nothing that waits is touched.
    fn refuse_gating_request_at_pending_limit(
        &mut self,
        action_id: String,
        action: String,
        actor_id: String,
        risk_tier: GatingRiskTier,
        origin: Option<&GatingOrigin>,
    ) -> Result<GatingEvaluateResult, GatingIdUnavailable> {
        self.append_gating_audit(GatingAuditEntry {
            audit_id: String::new(),
            timestamp_ms: 0,
            event_type: GATING_PENDING_LIMIT_BLOCKED_EVENT.to_string(),
            action_id: action_id.clone(),
            pending_id: None,
            actor_id: actor_id.clone(),
            risk_tier: risk_tier.clone(),
            outcome: GatingOutcome::SafeDraft,
            detail: serde_json::json!({
                "policy": "pending_limit_v0_1",
                "reason": GATING_PENDING_LIMIT_REASON,
                "limit": GATING_PENDING_MAX_RETAINED,
                "action": action,
                "origin": origin,
            }),
        })?;
        Ok(GatingEvaluateResult {
            action_id,
            action,
            actor_id,
            risk_tier,
            outcome: GatingOutcome::SafeDraft,
            pending_id: None,
            fallback_reason: Some(GATING_PENDING_LIMIT_REASON.to_string()),
        })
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
        let action = request.action.trim().to_string();
        let actor_id = request.actor_id.trim().to_string();
        let risk_tier = request.risk_tier.clone();
        if self.gating_frozen {
            // A frozen owner records no evaluation, so it gives none, and
            // says why: the launch does not speak for its composition.
            return GatingEvaluateResult {
                action_id: String::new(),
                action,
                actor_id,
                risk_tier,
                outcome: GatingOutcome::SafeDraft,
                pending_id: None,
                fallback_reason: Some(GATING_FROZEN_FALLBACK_REASON.to_string()),
            };
        }
        let result = self
            .evaluate_gating_action_minting(request, origin)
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
            for entry in &mut self.gating_audit {
                if entry.action_id == result.action_id {
                    name_gating_request_mob(&mut entry.detail, mob_id.as_str());
                }
            }
        }
        self.flush_gating_notices();
        result
    }

    /// Evaluation body. It checks up front that every identity it can mint is
    /// available, so a refusal never leaves a partial pending entry, audit
    /// record or approval notification behind.
    fn evaluate_gating_action_minting(
        &mut self,
        request: GatingEvaluateRequest,
        origin: Option<GatingOrigin>,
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
            let conflict = match self
                .gating_memory_conflict_for_reference(entity.as_deref(), topic.as_deref())
            {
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

        // The owner keeps a bounded set of requests that wait and ends none
        // of them to make room for another. At the bound the request is
        // refused, after conflict policy had its say, and before an
        // identity is minted for the pending entry or its notice is routed.
        if matches!(request.risk_tier, GatingRiskTier::R3) && self.gating_pending_at_limit() {
            return self.refuse_gating_request_at_pending_limit(
                action_id,
                action,
                actor_id,
                risk_tier,
                origin.as_ref(),
            );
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
                        match self.resolve_routing(RoutingResolveRequest {
                            // An approval's notice is a delivery of the mob
                            // its action came from: it is resolved over that
                            // mob's routes (the default mob's when the
                            // origin names no mob, or there is no origin).
                            mob_id: origin.as_ref().and_then(|origin| origin.mob_id.clone()),
                            recipient: recipient.clone(),
                            channel: Some(channel.clone()),
                            retry_max: None,
                            backoff_ms: None,
                            rate_limit_per_minute: None,
                        }) {
                            Ok(resolved) => resolution = Some(resolved),
                            Err(err) => {
                                approval_notification_error = Some(format!("routing:{err:?}"));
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
                if self
                    .upsert_gating_pending_entry(pending_entry.clone())
                    .is_err()
                {
                    // The bound was answered above, so the set has room and
                    // this is not met. Were it met, the answer is the same.
                    return self.refuse_gating_request_at_pending_limit(
                        action_id,
                        action,
                        actor_id,
                        risk_tier,
                        pending_entry.origin.as_ref(),
                    );
                }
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
                // Publish after the commit. The outcome is recorded as its own
                // audit event and never changes the committed gate: no
                // retry, no restore, no renewed deadline. A pre-entry routing
                // or module failure is reported on the same event stream.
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
                if let Some(resolution) = resolution {
                    let route_id = resolution.route_id.clone();
                    let sent = self.send_delivery(DeliverySendRequest {
                        // The notice is sent and recorded for the mob its
                        // resolution was made for: the mob of the action's
                        // origin.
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
                    });
                    let disposition = approval_notification_disposition(&sent);
                    let (delivery_id, error) = match &sent {
                        Ok(record) if record.status == "sent" => {
                            (Some(record.delivery_id.clone()), None)
                        }
                        Ok(record) => (
                            Some(record.delivery_id.clone()),
                            Some(format!(
                                "delivery_status:{}:{}",
                                record.status, record.delivery_id
                            )),
                        ),
                        Err(err) => (None, Some(format!("delivery:{err:?}"))),
                    };
                    if disposition == "acknowledged"
                        && let Some(entry) = self.gating_pending.get_mut(&pending_id)
                        && entry.action_id == action_id
                    {
                        entry.approval_delivery_id.clone_from(&delivery_id);
                    }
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
                            "disposition": disposition,
                            "approval_route_id": route_id,
                            "approval_delivery_id": delivery_id,
                            "approval_notification_error": error,
                            "origin": pending_entry.origin,
                        }),
                    })?;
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
        self.gating_pending_order
            .iter()
            .filter_map(|pending_id| self.gating_pending.get(pending_id).cloned())
            .collect()
    }

    /// How this owner stands on the request `pending_id`: pending, ended
    /// (with the notice its end delivered, rebuilt from the audit row of
    /// that end), or not known. A request ends once: its end is the first
    /// row of an end the audit holds for it, and a later row that tells
    /// another end of it changes nothing. For an approval the standing
    /// also says what the audit shows of who made it, against the approver
    /// the row of the request's creation names. A plain read: it applies no
    /// deadline and delivers no notice, so a request past its deadline that
    /// no call has ended yet reads as held, with its deadline passed, and
    /// its end is told to the observers registered when a later call
    /// applies it.
    pub(crate) fn gating_request_standing(&self, pending_id: &str) -> GatingRequestStanding {
        if let Some(held) = self.gating_pending.get(pending_id) {
            return GatingRequestStanding::Held {
                deadline_passed: gating_time_ms() >= held.deadline_at_ms,
            };
        }
        // The rows of the request, in the order they were recorded.
        let rows_of_the_request = || {
            self.gating_audit
                .iter()
                .filter(|entry| entry.pending_id.as_deref() == Some(pending_id))
        };
        // The first row of an end is the request's end, by the order of the
        // rows and not by their times: the row of a decision is stamped by
        // a later read of the clock than the one its deadline was judged
        // by, so a true approval can carry a time just past the deadline.
        let end = rows_of_the_request().find_map(|entry| {
            // The cause each end names in the notice it delivers.
            let (approved, cause) = match entry.event_type.as_str() {
                "approval_decided" => (true, "approval_decided"),
                "rejection_decided" => (false, "rejection_decided"),
                "escalation_decided" => (false, "escalation_decided"),
                "timeout_fallback" => (false, "timeout_fallback"),
                "request_withdrawn" => (false, "withdrawn"),
                _ => return None,
            };
            Some((entry, approved, cause))
        });
        let Some((end, approved, cause)) = end else {
            return GatingRequestStanding::NotKnown;
        };
        let approval = approved.then(|| {
            let Some(created) =
                rows_of_the_request().find(|entry| entry.event_type == "pending_created")
            else {
                return GatingRecordedApproval::RequestNotOnRecord;
            };
            let named = created
                .detail
                .get("requested_approver")
                .and_then(Value::as_str);
            // The owner records the approver of each decision. A row that
            // names none, or an empty or blank one (an earlier release's
            // host door took a decision under an empty approver id), is
            // not read as anybody's approval.
            match end
                .detail
                .get("approver_id")
                .and_then(Value::as_str)
                .filter(|approved_as| !approved_as.trim().is_empty())
            {
                None => GatingRecordedApproval::ApproverNotOnRecord,
                Some(approved_as) if named.is_none_or(|named| named == approved_as) => {
                    GatingRecordedApproval::AsRequested
                }
                Some(_) => GatingRecordedApproval::NotAsRequested,
            }
        });
        GatingRequestStanding::Ended {
            notice: GatingResolutionNotice {
                pending_id: pending_id.to_string(),
                action_id: end.action_id.clone(),
                approved,
                next_pending_id: end
                    .detail
                    .get("next_pending_id")
                    .and_then(Value::as_str)
                    .map(ToString::to_string),
                cause: cause.to_string(),
            },
            approval,
        }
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
        let pending = self.gating_pending.get(request.pending_id.trim()).cloned();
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
        let notices = std::mem::take(&mut self.gating_notice_queue);
        let observers = self.gating_resolution_observers.observers();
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
            .gating_pending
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

        // Commit: the entry leaves the pending set together with its
        // decision audit and any escalation successor.
        self.gating_pending.remove(&pending_id);
        self.gating_pending_order
            .retain(|candidate| candidate != &pending_id);

        let mut next_pending_id = None;
        // Why an escalation's successor is not held, where the set of
        // requests that wait refused it.
        let mut successor_refused = None;
        let (outcome, event_type) = match decision {
            GatingDecision::Approve => (GatingOutcome::Allowed, "approval_decided"),
            GatingDecision::Reject => (GatingOutcome::SafeDraft, "rejection_decided"),
            GatingDecision::Escalate => {
                let successor_pending_id = self
                    .mint_gating_id("pending")
                    .map_err(GatingDecideError::IdsUnavailable)?;
                let successor_entry = GatingPendingEntry {
                    pending_id: successor_pending_id.clone(),
                    action_id: pending_entry.action_id.clone(),
                    action: pending_entry.action.clone(),
                    actor_id: pending_entry.actor_id.clone(),
                    risk_tier: pending_entry.risk_tier.clone(),
                    requested_approver: escalation_successor,
                    approval_recipient: pending_entry.approval_recipient.clone(),
                    approval_channel: pending_entry.approval_channel.clone(),
                    approval_route_id: None,
                    approval_delivery_id: None,
                    created_at_ms: now_ms,
                    deadline_at_ms: pending_entry.deadline_at_ms,
                    rationale: pending_entry.rationale.clone(),
                    origin: pending_entry.origin.clone(),
                };
                // The request left the set above and its successor takes
                // the place it left, so the set holds it. Were the set to
                // refuse it all the same, the escalation ends its request
                // with no successor: nothing is approved, and no other
                // request is ended to make room. (A refusal of the decision
                // would need a name `GatingDecideError` does not have.)
                match self.upsert_gating_pending_entry(successor_entry.clone()) {
                    Ok(()) => {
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
                    Err(GatingPendingLimitReached) => {
                        successor_refused = Some(GATING_PENDING_LIMIT_REASON);
                        (GatingOutcome::SafeDraft, "escalation_decided")
                    }
                }
            }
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
        if let Some(why) = successor_refused {
            detail["successor_refused"] = serde_json::json!(why);
        }
        match evidence {
            Some(evidence) => {
                detail["deciding_assurance"] = serde_json::json!(evidence.assurance);
                detail["login_scope_digest"] = serde_json::json!(evidence.login_scope_digest);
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

    /// The live end of an escalation chain from `pending_id`: the id itself
    /// while it is pending, else the successor its `escalation_decided` audit
    /// recorded, hop by hop. `None` when the chain ends in a verdict, a
    /// timeout, a withdrawal, or an id the retained audit does not know.
    fn live_successor(&self, pending_id: &str) -> Option<String> {
        let mut current = pending_id.to_string();
        // Each hop mints a new id, so a chain is at most as long as the audit.
        for _ in 0..=self.gating_audit.len() {
            if self.gating_pending.contains_key(&current) {
                return Some(current);
            }
            let next = self.gating_audit.iter().rev().find_map(|entry| {
                (entry.event_type == "escalation_decided"
                    && entry.pending_id.as_deref() == Some(current.as_str()))
                .then(|| {
                    entry
                        .detail
                        .get("next_pending_id")
                        .and_then(serde_json::Value::as_str)
                        .map(ToString::to_string)
                })
                .flatten()
            })?;
            current = next;
        }
        None
    }

    fn withdraw_gating_action_as_host(
        &mut self,
        request: GatingWithdrawRequest,
    ) -> Result<GatingWithdrawResult, GatingWithdrawError> {
        let now_ms = gating_time_ms();
        self.refresh_gating_timeouts_at(now_ms);
        // Every check runs before anything is taken: a refusal leaves the
        // entry, its order, the ids and the audit exactly as they were.
        self.gating_ids_available(1)
            .map_err(GatingWithdrawError::IdsUnavailable)?;
        let requested_id = request.pending_id.trim().to_string();
        let pending_id = self
            .live_successor(&requested_id)
            .ok_or_else(|| GatingWithdrawError::UnknownPendingId(requested_id.clone()))?;
        let entry = self
            .gating_pending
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
        self.gating_pending.remove(&pending_id);
        self.gating_pending_order
            .retain(|candidate| candidate != &pending_id);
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
        self.refresh_gating_timeouts();
        let of_the_mob = self
            .gating_pending_order
            .iter()
            .filter_map(|pending_id| {
                let entry = self.gating_pending.get(pending_id)?;
                let reason = match entry.origin.as_ref() {
                    Some(origin) => (origin.mob_id.as_ref() == Some(mob_id))
                        .then_some("the mob of the request's origin is gone"),
                    None => {
                        match GatingRequestMob::of_action(&self.gating_audit, &entry.action_id) {
                            GatingRequestMob::Named(named) => (&named == mob_id)
                                .then_some("the mob the request was made for is gone"),
                            GatingRequestMob::NotKnown | GatingRequestMob::Launch => None,
                        }
                    }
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
            .gating_pending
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
                owner.gating_pending.contains_key(&pending_id),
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
        assert!(!owner.gating_pending.contains_key(&pending_id));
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
        let entry = owner
            .gating_pending
            .get_mut(&timed_out)
            .expect("the owner holds the request");
        entry.deadline_at_ms = entry.created_at_ms;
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

        // What the audit shows of who approved, against the approver the
        // row of the request's creation names. The owner refuses a decision
        // made as another approver, so the rows are changed by hand here.
        let approval_on_record =
            |owner: &MetaRuntimeHandle| match owner.gating_request_standing(&approved) {
                GatingRequestStanding::Ended { approval, .. } => approval,
                other => panic!("the approved request ended: {other:?}"),
            };
        let created = owner
            .gating_audit
            .iter()
            .position(|entry| {
                entry.event_type == "pending_created"
                    && entry.pending_id.as_deref() == Some(approved.as_str())
            })
            .expect("the audit holds the row of the request's creation");
        owner.gating_audit[created].detail["requested_approver"] = serde_json::json!("operator");
        assert_eq!(
            approval_on_record(&owner),
            Some(GatingRecordedApproval::AsRequested),
            "approved as the approver the request named"
        );
        owner.gating_audit[created].detail["requested_approver"] =
            serde_json::json!("second-approver");
        assert_eq!(
            approval_on_record(&owner),
            Some(GatingRecordedApproval::NotAsRequested)
        );
        // A row of an approval that does not say who made it is nobody's
        // approval, whether the request named an approver or none.
        let decided = owner
            .gating_audit
            .iter()
            .position(|entry| {
                entry.event_type == "approval_decided"
                    && entry.pending_id.as_deref() == Some(approved.as_str())
            })
            .expect("the audit holds the row of the approval");
        let approver = owner.gating_audit[decided]
            .detail
            .as_object_mut()
            .expect("the row of an approval carries its detail")
            .remove("approver_id");
        assert_eq!(approver, Some(serde_json::json!("operator")));
        assert_eq!(
            approval_on_record(&owner),
            Some(GatingRecordedApproval::ApproverNotOnRecord),
            "of a request that named an approver"
        );
        owner.gating_audit[created].detail["requested_approver"] = Value::Null;
        assert_eq!(
            approval_on_record(&owner),
            Some(GatingRecordedApproval::ApproverNotOnRecord),
            "of a request that named none"
        );
        // An empty or blank approver id names nobody either. The host
        // door of an earlier release took one; no door takes one now.
        for blank in ["", "  "] {
            owner.gating_audit[decided].detail["approver_id"] = serde_json::json!(blank);
            assert_eq!(
                approval_on_record(&owner),
                Some(GatingRecordedApproval::ApproverNotOnRecord),
                "an approver id of {blank:?}"
            );
        }
        owner.gating_audit.remove(created);
        assert_eq!(
            approval_on_record(&owner),
            Some(GatingRecordedApproval::RequestNotOnRecord)
        );
    }

    /// A request ends once, and its first end is its end. The owner
    /// refuses a decision or a withdrawal of a request that has ended, so
    /// its audit holds one end of each request; an audit that holds a
    /// second (written by hand here) is read by the first. An approval the
    /// audit holds after a timeout of the same request is no approval of
    /// it: the standing is the timeout.
    #[test]
    fn the_standing_of_a_request_is_its_first_end() {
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
        let action_id = timed_out.action_id.clone();
        owner.gating_audit.insert(approved, timed_out);

        let standing = owner.gating_request_standing(&pending_id);
        assert_eq!(
            standing,
            GatingRequestStanding::Ended {
                notice: GatingResolutionNotice {
                    pending_id,
                    action_id,
                    approved: false,
                    next_pending_id: None,
                    cause: "timeout_fallback".to_string(),
                },
                approval: None,
            },
            "the timeout, which the audit holds first, is the request's end"
        );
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
                owner.gating_pending.contains_key(&pending_id),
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
        assert!(!owner.gating_pending.contains_key(&pending_id));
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

    fn record(status: &str) -> DeliveryRecord {
        DeliveryRecord {
            delivery_id: "delivery-000001".to_string(),
            route_id: "route-1".to_string(),
            mob_id: None,
            recipient: "approvals@example.com".to_string(),
            sink: "email".to_string(),
            target_module: "delivery".to_string(),
            payload: Value::Null,
            status: status.to_string(),
            attempts: Vec::new(),
            first_attempt_ms: 0,
            final_attempt_ms: 0,
            idempotency_key: None,
            sink_adapter: None,
        }
    }

    #[test]
    fn dispositions_separate_acknowledged_rejected_pre_entry_and_unknown() {
        assert_eq!(
            approval_notification_disposition(&Ok(record("sent"))),
            "acknowledged"
        );
        assert_eq!(
            approval_notification_disposition(&Ok(record("failed"))),
            "not_delivered"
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
            assert_eq!(
                approval_notification_disposition(&Err(pre_entry)),
                "not_sent"
            );
        }
        assert_eq!(
            approval_notification_disposition(&Err(DeliverySendError::DeliveryBoundary(
                RuntimeBoundaryError::Mcp(McpBoundaryError::Timeout {
                    module_id: "delivery".to_string(),
                    operation: "send".to_string(),
                    timeout_ms: 1,
                })
            ))),
            "unknown"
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
    /// back without the mob. The stored state keeps its version, so such a
    /// release restores it instead of refusing it: the upgrade notes say
    /// what to do before going back to one.
    #[test]
    fn member_keyed_gating_an_earlier_build_reads_an_origin_of_another_mob_as_the_default_mobs() {
        let mut first = owner();
        first.evaluate_gating_action_with_origin(r3(), Some(member_keyed_origin(Some("second"))));
        let stored = serde_json::to_value(first.gating_state_snapshot()).expect("snapshot");
        assert_eq!(
            stored["version"],
            serde_json::json!(2),
            "the state keeps the version an earlier build restores"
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
}

#[cfg(test)]
#[cfg(any(not(feature = "unit-split"), feature = "unit-part-2"))]
#[allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]
mod pending_limit_tests {
    //! The owner's bound on the requests that wait for a decision
    //! (`GATING_PENDING_MAX_RETAINED`). A request that waits is somebody's
    //! open decision: at the bound a new request is refused, and no request
    //! that waits is ended for it.

    use super::*;
    use std::sync::Mutex;

    /// Longer than any row takes: the requests that fill the owner do not
    /// time out while a row runs.
    const HALF_AN_HOUR_MS: u64 = 30 * 60 * 1_000;

    fn owner() -> MetaRuntimeHandle {
        crate::start_meta_runtime(
            crate::MetaConfig {
                modules: vec![],
                discovery: crate::DiscoverySpec {
                    namespace: "gating-pending-limit".to_string(),
                    modules: vec![],
                },
                pre_spawn: vec![],
            },
            vec![],
            Duration::from_secs(1),
        )
        .expect("runtime starts")
    }

    fn r3(action: &str) -> GatingEvaluateRequest {
        GatingEvaluateRequest {
            action: action.to_string(),
            actor_id: "worker".to_string(),
            risk_tier: GatingRiskTier::R3,
            rationale: None,
            requested_approver: Some("person:owner".to_string()),
            approval_recipient: None,
            approval_channel: None,
            approval_timeout_ms: Some(HALF_AN_HOUR_MS),
            entity: None,
            topic: None,
        }
    }

    /// Ask for `count` approvals: the ids of the requests, the oldest first.
    fn pend(owner: &mut MetaRuntimeHandle, count: usize) -> Vec<String> {
        (0..count)
            .map(|n| {
                owner
                    .evaluate_gating_action(r3(&format!("Deploy {n}")))
                    .pending_id
                    .expect("an R3 action pends below the bound")
            })
            .collect()
    }

    /// The ids of the requests that wait, the oldest first.
    fn waiting(owner: &mut MetaRuntimeHandle) -> Vec<String> {
        owner
            .list_gating_pending()
            .into_iter()
            .map(|entry| entry.pending_id)
            .collect()
    }

    fn decide(pending_id: &str, decision: GatingDecision) -> GatingDecideRequest {
        GatingDecideRequest {
            pending_id: pending_id.to_string(),
            approver_id: "person:owner".to_string(),
            decision,
            reason: None,
        }
    }

    /// Where an escalation goes: every request to one deputy.
    fn to_a_deputy() -> GatingEscalationRoutes {
        GatingEscalationRoutes {
            default: Some("person:deputy".to_string()),
            ..GatingEscalationRoutes::default()
        }
    }

    /// A request nobody asked through the owner's doors, as a row puts one
    /// to the set of requests that wait by hand: a copy of the oldest
    /// request under an id of its own.
    fn by_hand(owner: &mut MetaRuntimeHandle, pending_id: &str) -> GatingPendingEntry {
        let mut entry = owner
            .list_gating_pending()
            .into_iter()
            .next()
            .expect("a request waits");
        entry.pending_id = pending_id.to_string();
        entry
    }

    /// The ids of the requests an observer was told the end of.
    #[derive(Default)]
    struct Told(Mutex<Vec<String>>);
    impl Told {
        fn of(&self) -> Vec<String> {
            self.0
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .clone()
        }
    }
    impl GatingResolutionObserver for Told {
        fn on_gating_resolution(&self, notice: &GatingResolutionNotice) {
            self.0
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .push(notice.pending_id.clone());
        }
    }

    /// At the bound a new request is not taken. It is answered a safe draft
    /// with a reason of its own and no pending id, the refusal is one row of
    /// the audit, and every request that waited still waits. Nobody is told
    /// of an end, because nothing ended.
    #[test]
    fn a_request_past_the_bound_is_refused_and_recorded_and_ends_no_request_that_waits() {
        let mut owner = owner();
        let told = Arc::new(Told::default());
        owner.register_gating_resolution_observer(told.clone());
        let held = pend(&mut owner, GATING_PENDING_MAX_RETAINED);

        let refused = owner.evaluate_gating_action(r3("One too many"));

        assert_eq!(
            waiting(&mut owner),
            held,
            "every request that waited still waits, in its order"
        );
        assert_eq!(refused.outcome, GatingOutcome::SafeDraft);
        assert_eq!(
            refused.pending_id, None,
            "no request is made past the bound"
        );
        assert_eq!(
            refused.fallback_reason.as_deref(),
            Some("pending_limit_reached")
        );
        let rows: Vec<_> = owner
            .gating_audit_entries(GATING_AUDIT_MAX_RETAINED)
            .into_iter()
            .filter(|entry| entry.action_id == refused.action_id)
            .collect();
        assert_eq!(rows.len(), 1, "the refusal is one row: {rows:?}");
        let row = &rows[0];
        assert_eq!(row.event_type, "pending_limit_blocked");
        assert_eq!(row.pending_id, None);
        assert_eq!(row.actor_id, "worker");
        assert_eq!(row.outcome, GatingOutcome::SafeDraft);
        assert_eq!(
            row.detail["reason"],
            serde_json::json!("pending_limit_reached")
        );
        assert_eq!(
            row.detail["limit"],
            serde_json::json!(GATING_PENDING_MAX_RETAINED)
        );
        assert_eq!(row.detail["action"], serde_json::json!("One too many"));
        assert!(
            gating_row_is_an_evaluations(row),
            "the row is its evaluation's own"
        );
        assert_eq!(
            told.of(),
            Vec::<String>::new(),
            "nothing ended, so nobody is told"
        );
    }

    /// A request that waits at the bound is decided as any other, also after
    /// a newcomer was refused: the oldest of them and the newest.
    #[test]
    fn a_request_that_waits_at_the_bound_is_still_decided() {
        let mut owner = owner();
        let held = pend(&mut owner, GATING_PENDING_MAX_RETAINED);
        let _ = owner.evaluate_gating_action(r3("One too many"));

        for pending_id in [&held[0], &held[held.len() - 1]] {
            let decided = owner
                .decide_gating_action(decide(pending_id, GatingDecision::Approve))
                .expect("a request that waits is decided");
            assert_eq!(decided.outcome, GatingOutcome::Allowed, "{pending_id}");
        }
        assert_eq!(
            waiting(&mut owner),
            held[1..held.len() - 1],
            "the others wait as before"
        );
    }

    /// An escalation at the bound gets its successor. The decision takes its
    /// own request out before the successor goes in, so the owner holds as
    /// many requests after it as before, and no other request leaves.
    #[test]
    fn an_escalation_at_the_bound_gets_its_successor_and_ends_no_other_request() {
        let mut owner = owner();
        owner.set_gating_escalation_routes(to_a_deputy());
        let held = pend(&mut owner, GATING_PENDING_MAX_RETAINED);

        let successor = owner
            .decide_gating_action(decide(&held[0], GatingDecision::Escalate))
            .expect("escalated")
            .next_pending_id
            .expect("a successor");

        let mut expected = held[1..].to_vec();
        expected.push(successor);
        let waits = waiting(&mut owner);
        assert_eq!(
            waits, expected,
            "the successor waits behind every request that waited"
        );
        assert_eq!(
            waits.len(),
            GATING_PENDING_MAX_RETAINED,
            "as many requests wait after the escalation as before it"
        );
    }

    /// The bound counts the requests that wait. Once one of them is decided
    /// the next request is taken, and the one after it is refused again. A
    /// deadline makes room the same way: an evaluation applies the deadlines
    /// before it counts.
    #[test]
    fn a_request_is_taken_again_once_one_that_waited_is_decided_or_times_out() {
        let mut owner = owner();
        let held = pend(&mut owner, GATING_PENDING_MAX_RETAINED);
        assert_eq!(
            owner.evaluate_gating_action(r3("At the bound")).pending_id,
            None,
            "the owner is at its bound"
        );

        // A decision makes room for one request.
        owner
            .decide_gating_action(decide(&held[0], GatingDecision::Reject))
            .expect("decided");
        // The request that takes the room has the shortest window.
        let mut expiring = r3("Expires");
        expiring.approval_timeout_ms = Some(1);
        let short = owner
            .evaluate_gating_action(expiring)
            .pending_id
            .expect("a decision makes room for one request");

        // Its deadline makes room for one request again. Every other
        // request has a window of half an hour.
        std::thread::sleep(Duration::from_millis(GATING_APPROVAL_TIMEOUT_MIN_MS + 100));
        let after_the_deadline = owner.evaluate_gating_action(r3("After a deadline"));
        assert!(
            after_the_deadline.pending_id.is_some(),
            "a deadline makes room for one request: {after_the_deadline:?}"
        );
        let ends_of_the_short_one: Vec<_> = owner
            .gating_audit_entries(GATING_AUDIT_MAX_RETAINED)
            .into_iter()
            .filter(|entry| entry.pending_id.as_deref() == Some(short.as_str()))
            .map(|entry| entry.event_type)
            .collect();
        assert!(
            ends_of_the_short_one.contains(&"timeout_fallback".to_string()),
            "{ends_of_the_short_one:?}"
        );
        assert_eq!(
            owner
                .evaluate_gating_action(r3("At the bound again"))
                .pending_id,
            None,
            "the owner is at its bound again"
        );
        assert_eq!(waiting(&mut owner).len(), GATING_PENDING_MAX_RETAINED);
    }

    /// The set of requests that wait refuses what would take it past its
    /// bound, whoever puts it there: an entry put to it at the bound, past
    /// the evaluation that answers the bound first, is not held, and no
    /// request that waited leaves for it.
    #[test]
    fn the_set_of_requests_that_wait_refuses_an_entry_past_its_bound() {
        let mut owner = owner();
        let held = pend(&mut owner, GATING_PENDING_MAX_RETAINED);
        let newcomer = by_hand(&mut owner, "gate-pending-by-hand");

        let _ = owner.upsert_gating_pending_entry(newcomer);

        assert_eq!(
            waiting(&mut owner),
            held,
            "every request that waited still waits, and the newcomer does not"
        );
    }

    /// A set that holds more than its bound cannot come about: the set
    /// refuses what would take it there. This row builds one by hand, behind
    /// the set's door, to pin what an escalation does where the set has no
    /// place for its successor: the escalated request ends with no
    /// successor and a safe draft, the audit says why, and no other request
    /// leaves to make room.
    #[test]
    fn an_escalation_the_set_has_no_place_for_ends_its_own_request_and_no_other() {
        let mut owner = owner();
        owner.set_gating_escalation_routes(to_a_deputy());
        let told = Arc::new(Told::default());
        owner.register_gating_resolution_observer(told.clone());
        let held = pend(&mut owner, GATING_PENDING_MAX_RETAINED);
        let extra = by_hand(&mut owner, "gate-pending-by-hand");
        owner
            .gating_pending
            .insert(extra.pending_id.clone(), extra.clone());
        owner.gating_pending_order.push(extra.pending_id.clone());

        let decided = owner
            .decide_gating_action(decide(&held[0], GatingDecision::Escalate))
            .expect("the escalation is decided");

        let mut expected = held[1..].to_vec();
        expected.push(extra.pending_id);
        assert_eq!(
            waiting(&mut owner),
            expected,
            "the escalated request left, no other request did, and no successor is held"
        );
        assert_eq!(decided.next_pending_id, None);
        assert_eq!(decided.outcome, GatingOutcome::SafeDraft);
        let audit = owner.gating_audit_entries(GATING_AUDIT_MAX_RETAINED);
        let row = audit
            .iter()
            .find(|entry| {
                entry.event_type == "escalation_decided"
                    && entry.pending_id.as_deref() == Some(held[0].as_str())
            })
            .expect("the row of the escalation");
        assert_eq!(row.outcome, GatingOutcome::SafeDraft);
        assert_eq!(row.detail["next_pending_id"], serde_json::Value::Null);
        assert_eq!(
            row.detail["successor_refused"],
            serde_json::json!("pending_limit_reached")
        );
        assert_eq!(
            told.of(),
            vec![held[0].clone()],
            "one end is told: the escalated request's"
        );
    }

    /// The bound is on growth. An entry under an id that already waits is
    /// that request restated, not another one: at the bound it is taken,
    /// it replaces what was held under the id, and as many requests wait
    /// as before.
    #[test]
    fn an_entry_under_an_id_that_waits_is_taken_at_the_bound() {
        let mut owner = owner();
        let held = pend(&mut owner, GATING_PENDING_MAX_RETAINED);
        let mut restated = by_hand(&mut owner, &held[0]);
        restated.action = "Deploy 0, restated".to_string();

        let _ = owner.upsert_gating_pending_entry(restated);

        let waits = owner.list_gating_pending();
        let mut ids: Vec<String> = waits.iter().map(|entry| entry.pending_id.clone()).collect();
        ids.sort();
        let mut expected = held.clone();
        expected.sort();
        assert_eq!(ids, expected, "the same requests wait, and as many");
        let under_the_id = waits
            .iter()
            .find(|entry| entry.pending_id == held[0])
            .expect("the request still waits");
        assert_eq!(
            under_the_id.action, "Deploy 0, restated",
            "the entry replaced what was held under its id"
        );
    }
}
