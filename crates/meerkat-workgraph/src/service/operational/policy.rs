//! Host opt-ins and display-only enrichment. No projection writes a lease,
//! refreshes an item, binds an actor or changes the service's grant.

use std::collections::{BTreeMap, BTreeSet};

use chrono::{DateTime, Utc};
use meerkat_core::SessionId;

use super::{WorkOperationalPage, WorkOperationalState};
use crate::service::{FEED_BYTE_BUDGET, FEED_EVENT_BUDGET};
use crate::{
    MAX_WORK_CLAIM_LEASE_SECONDS, WorkClaim, WorkGraphError, WorkGraphEvent, WorkGraphEventFilter,
    WorkGraphEventKind, WorkGraphService, WorkItem, WorkOwnerKind,
};

fn bounded_interval(seconds: u64) -> Result<u64, WorkGraphError> {
    if (1..=MAX_WORK_CLAIM_LEASE_SECONDS).contains(&seconds) {
        Ok(seconds)
    } else {
        Err(WorkGraphError::InvalidInput(format!(
            "WorkGraph interval must be between 1 and {MAX_WORK_CLAIM_LEASE_SECONDS} seconds"
        )))
    }
}

impl WorkGraphService {
    /// Set the relative lease for a new claim that supplies neither a
    /// duration nor an absolute expiry. Explicit leases and existing claims
    /// are unchanged. Accepted work orders continue to use their own terms.
    /// Both host intervals accept 1 through MAX_WORK_CLAIM_LEASE_SECONDS.
    pub fn with_default_claim_lease_seconds(
        mut self,
        seconds: u64,
    ) -> Result<Self, WorkGraphError> {
        self.default_claim_lease_seconds = Some(bounded_interval(seconds)?);
        Ok(self)
    }

    pub fn default_claim_lease_seconds(&self) -> Option<u64> {
        self.default_claim_lease_seconds
    }

    /// Opt into reporting the elapsed interval without new retained evidence.
    /// A stale reading never expires or renews a claim.
    pub fn with_work_staleness_seconds(mut self, seconds: u64) -> Result<Self, WorkGraphError> {
        self.work_staleness_seconds = Some(bounded_interval(seconds)?);
        Ok(self)
    }

    pub fn work_staleness_seconds(&self) -> Option<u64> {
        self.work_staleness_seconds
    }

    /// Apply the validated claim intervals from the host's configuration.
    /// Absent keys leave any policy the embedding already supplied in place.
    #[must_use]
    pub fn with_operational_host_keys(
        mut self,
        keys: &meerkat_core::WorkGraphAttentionHostKeys,
    ) -> Self {
        self.default_claim_lease_seconds = keys
            .default_claim_lease_seconds()
            .or(self.default_claim_lease_seconds);
        self.work_staleness_seconds = keys.stale_after_seconds().or(self.work_staleness_seconds);
        self
    }

    /// Carry host intervals onto a newly scoped service. Within the same
    /// realm, share its host file authority even if installed after binding.
    #[must_use]
    pub fn with_operational_policy_of(mut self, host: &Self) -> Self {
        if self.default_realm_id == host.default_realm_id {
            self.order_file_authority = host.order_file_authority.clone();
        }
        self.default_claim_lease_seconds = host.default_claim_lease_seconds;
        self.work_staleness_seconds = host.work_staleness_seconds;
        self
    }

    pub(super) async fn observe_holders(&self, page: &mut WorkOperationalPage) {
        let Some(resolver) = &self.attention_realm_resolver else {
            return;
        };
        // Only connect identities that this reader has already seen as holders
        // here. Never turn a lookup of an arbitrary claim key into a directory.
        let visible = page
            .rows
            .iter()
            .filter_map(|r| r.display_holder.clone())
            .collect::<BTreeSet<_>>();
        let members = visible
            .iter()
            .filter(|key| {
                key.as_mob_agent().is_some_and(|agent| {
                    agent
                        .realm_id()
                        .as_ref()
                        .is_ok_and(|realm| realm == &page.snapshot.realm_id)
                })
            })
            .collect::<BTreeSet<_>>();
        if members.is_empty() {
            return;
        }
        let mut aliases = BTreeMap::new();
        for key in visible
            .iter()
            .filter(|key| key.kind == WorkOwnerKind::Session)
        {
            if let Ok(session) = SessionId::parse(&key.id)
                && session.to_string() == key.id
                && let Ok(Some(member)) = resolver.member_owner_key_for_session(&session).await
                && members.contains(&member)
            {
                aliases.insert(key, member);
            }
        }
        for row in &mut page.rows {
            if let Some(member) = row.display_holder.as_ref().and_then(|key| aliases.get(key)) {
                row.display_holder = Some(member.clone());
            }
        }
    }

    pub(super) async fn observe_progress(&self, page: &mut WorkOperationalPage) {
        let snapshot = &page.snapshot;
        let mut wanted = BTreeMap::new();
        for (item, row) in snapshot.items.iter().zip(&mut page.rows) {
            let claim = item.claim.as_ref();
            if row.state == WorkOperationalState::Terminal
                || (claim.is_none() && row.state != WorkOperationalState::Ready)
            {
                continue;
            }
            if let Some(position) = latest_retained_evidence(item) {
                wanted.insert(&item.id, (item, claim, position, row));
            } else if let Some(claim) = claim {
                row.stale = elapsed(
                    row,
                    self.work_staleness_seconds,
                    claim.claimed_at,
                    snapshot.captured_at,
                );
            }
        }
        if wanted.is_empty() {
            return;
        }
        // The ordinary feed's access rules judge both historical and current
        // visibility. Keep the read bounded in sequences and stored bytes.
        // A missing position (including a gap or a cut) stays unknown.
        let (Some(mark), Some(source)) = (snapshot.event_high_water_mark, self.store.attributed())
        else {
            return;
        };
        let filter = WorkGraphEventFilter {
            realm_id: Some(snapshot.realm_id.clone()),
            namespace: snapshot.namespace.clone(),
            after_seq: Some(mark.saturating_sub(FEED_EVENT_BUDGET as i64).max(0)),
            limit: Some(FEED_EVENT_BUDGET),
            ..Default::default()
        };
        let Ok(read) = source
            .read_public_event_records_for_reader(filter, FEED_BYTE_BUDGET, self.reader_grant())
            .await
        else {
            return;
        };
        for record in read.records.iter().rev() {
            let event = &record.event;
            let Some(id) = &event.item_id else { continue };
            let Some(&(item, claim, position, _)) = wanted.get(id) else {
                continue;
            };
            if !matches!(
                event.kind,
                WorkGraphEventKind::Claimed | WorkGraphEventKind::EvidenceAdded
            ) || event.realm_id != item.realm_id
                || event.namespace != item.namespace
                || event.seq.is_none_or(|seq| seq <= 0 || seq > mark)
                || event.at > snapshot.captured_at
                || claim.is_some_and(|claim| event.at < claim.claimed_at)
                || !matches_claim_and_evidence(event, item, claim, position)
            {
                continue;
            }
            if let Some((_, _, _, row)) = wanted.remove(id) {
                // The claim already carried that evidence, or the named
                // position is exactly what this evidence event appended.
                if event.kind == WorkGraphEventKind::EvidenceAdded {
                    row.last_progress_at = Some(event.at);
                }
                if let Some(claim) = claim {
                    row.stale = elapsed(
                        row,
                        self.work_staleness_seconds,
                        row.last_progress_at.unwrap_or(claim.claimed_at),
                        snapshot.captured_at,
                    );
                }
            }
        }
    }
}

// An evidence addition is progress on the item, never proof of who was
// working. A withdrawal, a withdrawn contribution or a repeated id cannot
// keep a claim fresh. A new contribution after withdrawal stands again.
fn latest_retained_evidence(item: &WorkItem) -> Option<usize> {
    let mut withdrawn = BTreeSet::new();
    let mut first = BTreeMap::new();
    for (position, evidence) in item.evidence_refs.iter().enumerate().rev() {
        if evidence.withdraws.is_empty() {
            if !evidence.id.trim().is_empty() && !withdrawn.contains(&evidence.id) {
                first.insert(&evidence.id, position);
            }
        } else {
            withdrawn.extend(evidence.withdraws.iter());
        }
    }
    first.into_values().max()
}

fn matches_claim_and_evidence(
    event: &WorkGraphEvent,
    item: &WorkItem,
    claim: Option<&WorkClaim>,
    position: usize,
) -> bool {
    let Some(value) = event.payload.get("item") else {
        return false;
    };
    let Some(evidence) = value
        .get("evidence_refs")
        .and_then(serde_json::Value::as_array)
    else {
        return false;
    };
    value.get("id").and_then(serde_json::Value::as_str) == Some(item.id.as_str())
        && value
            .get("revision")
            .and_then(serde_json::Value::as_u64)
            .is_some_and(|revision| revision <= item.revision)
        // Unclaimed ready items keep their own visible progress, even
        // across release. A new claim starts a separate staleness clock.
        && match claim {
            None => event.kind == WorkGraphEventKind::EvidenceAdded,
            Some(current) => value.get("claim").is_some_and(|value| {
                serde_json::from_value::<WorkClaim>(value.clone()).is_ok_and(|recorded| {
                    // An expiry observation is provenance, not a new lease.
                    recorded.owner == current.owner
                        && recorded.claimed_at == current.claimed_at
                        && recorded.lease_expires_at == current.lease_expires_at
                })
            }),
        }
        && (event.kind == WorkGraphEventKind::Claimed || evidence.len() == position + 1)
        && evidence.get(position).is_some_and(|e| {
            serde_json::from_value::<crate::WorkEvidenceRef>(e.clone())
                .as_ref()
                .ok()
                == item.evidence_refs.get(position)
        })
}

fn elapsed(
    row: &super::WorkOperationalRow,
    seconds: Option<u64>,
    baseline: DateTime<Utc>,
    now: DateTime<Utc>,
) -> Option<bool> {
    if !row.waiting_on.is_empty() {
        return None;
    }
    let idle = now.signed_duration_since(baseline).to_std().ok()?;
    Some(idle.as_secs() >= seconds?)
}
