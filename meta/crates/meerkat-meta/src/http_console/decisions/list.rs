//! Keyset pagination over authorized, local rulings. A cursor contains
//! only the two ids of the last row the caller was actually given.

use super::*;
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use meerkat::{
    WorkDecisionAuthority, WorkDecisionDuration, WorkDecisionGrant, WorkDecisionScope,
    WorkGrantSource, WorkResponsibility, WorkRuling,
};
use sha2::{Digest, Sha256};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Search {
    query: Option<String>,
    state: Option<String>,
    limit: Option<usize>,
    cursor: Option<String>,
}

type Position = (WorkResponsibilityId, WorkRulingId);

fn position(cursor: &str) -> Result<Position, JsonRpcError> {
    let bad = || invalid("invalid decision cursor");
    if cursor.len() > 2048 {
        return Err(bad());
    }
    let bytes = URL_SAFE_NO_PAD.decode(cursor).map_err(|_| bad())?;
    serde_json::from_slice(&bytes).map_err(|_| bad())
}

fn origin(ruling: &WorkRuling) -> &'static str {
    match ruling.grant.terms().map(|terms| &terms.authority) {
        Some(WorkDecisionAuthority::Person { .. }) => "person",
        Some(WorkDecisionAuthority::HostDeclaration) => "host_declaration",
        Some(WorkDecisionAuthority::DelegatedAgent { .. }) => "delegated_agent",
        Some(WorkDecisionAuthority::AgentConvention) => "agent_convention",
        None => match ruling.grant.source {
            WorkGrantSource::HostDeclaration { .. } => "host_declaration",
            WorkGrantSource::Principal { .. } => "principal_grant",
            _ => "unknown",
        },
        _ => "unknown",
    }
}

fn matches_query(value: &Value, query: &str) -> bool {
    match value {
        Value::String(text) => text.to_lowercase().contains(query),
        Value::Array(values) => values.iter().any(|v| matches_query(v, query)),
        Value::Object(fields) => fields.values().any(|v| matches_query(v, query)),
        _ => false,
    }
}

fn row(
    owner: &WorkResponsibility,
    ruling: &WorkRuling,
    question: &str,
    state: &str,
    can_change: bool,
) -> Value {
    let operative = state == "operative" && can_change;
    let terms = ruling.grant.terms();
    let mut value = json!({
        "id": ruling.id,
        "responsibility": owner.id,
        "version": owner.version,
        "work": owner.work,
        "proposal": ruling.proposal,
        "question": question,
        "statement": ruling.statement,
        "verdict": ruling.verdict.as_str(),
        "reason": ruling.reason,
        "state": state,
        "decider": ruling.decider.party.canonical(),
        "origin": origin(ruling),
        "ruled_at": ruling.ruled_at,
        "scope": ruling.scope,
        "affects": ruling.affects,
        "exceptions": ruling.exceptions,
        "subject": terms.map(|terms| terms.subject.to_string()),
        "duration": terms.and_then(|terms| match terms.duration {
            WorkDecisionDuration::Once | WorkDecisionDuration::Standing => Some(terms.duration.as_str()),
            _ => None,
        }),
        "expires_at": terms.and_then(meerkat::WorkDecisionTerms::deadline),
        "review_at": terms.and_then(|terms| terms.review_at),
        "supersedes": ruling.supersedes,
        "superseded_by": ruling.superseded_by,
        "revoked_by": ruling.revocation.as_ref().map(|r| r.actor.party.canonical()),
        "revoked_at": ruling.revocation.as_ref().map(|r| r.at),
        "revocation_reason": ruling.revocation.as_ref().map(|r| &r.reason),
        "deleted_by": ruling.deletion.as_ref().map(|d| d.actor.party.canonical()),
        "deleted_at": ruling.deletion.as_ref().map(|d| d.at),
        "deletion_reason": ruling.deletion.as_ref().map(|d| &d.reason),
        "spent_by": ruling.spend.as_ref().map(|s| s.actor.party.canonical()),
        "spent_at": ruling.spend.as_ref().map(|s| s.at),
        "spent_action_id": ruling.spend.as_ref().map(|s| &s.action_id),
        "can_create": can_change,
        "can_update": operative,
        "can_revoke": operative,
        "can_spend": operative
            && ruling.verdict == meerkat::WorkVerdict::Approved
            && ruling.exceptions.is_empty()
            && terms.is_some_and(|terms| terms.duration == WorkDecisionDuration::Once),
        "can_delete": can_change && state != "deleted",
    });
    if let Some(fields) = value.as_object_mut() {
        fields.retain(|_, value| !value.is_null());
    }
    value
}

impl Ledger {
    /// A precondition on the full host declaration, independent of item
    /// revisions. Claiming a work item does not change the reviewed terms.
    fn grant_revision(
        &self,
        work: &WorkItemId,
        scope: &WorkDecisionScope,
        grant: &WorkDecisionGrant,
    ) -> Result<String, JsonRpcError> {
        let digest =
            serde_json::to_vec(&(self.runtime.handle().mob_id().as_str(), work, scope, grant))
                .map_err(|_| internal())?;
        Ok(format!("{:x}", Sha256::digest(digest)))
    }

    pub(super) fn require_grant_revision(
        &self,
        work: &WorkItemId,
        scope: &WorkDecisionScope,
    ) -> Result<(), JsonRpcError> {
        let Some(expected) = self.expected_grant.as_deref() else {
            return Ok(());
        };
        // Each declared topic belongs to at most one grant for this
        // work and person. Check the entire grant, even for a subset.
        let (_, covered, grant) = self
            .facts
            .unexpired_grants()
            .find(|(item, covered, _)| *item == work && covered.covers(scope))
            .ok_or_else(denied)?;
        if self.grant_revision(work, covered, grant)? != expected {
            return Err(refused(
                "grant_changed",
                "The decision grant changed. Review the current terms.",
            ));
        }
        Ok(())
    }

    async fn eligible_grants(&self) -> Result<Vec<Value>, JsonRpcError> {
        let mut grants = Vec::new();
        if !self.can_manage {
            return Ok(grants);
        }
        for (work, scope, grant) in self.facts.unexpired_grants() {
            let Some(item) = self.visible_item(work).await? else {
                continue;
            };
            let read = self
                .authorized_readback(self.register.readback_for_work(work).await)
                .await?;
            let terms = grant.terms().ok_or_else(internal)?;
            let now = chrono::Utc::now();
            if terms.deadline().is_some_and(|end| end <= now) {
                continue;
            }
            let claim = match item
                .claim
                .as_ref()
                .filter(|claim| claim.lease_expires_at.is_none_or(|end| now < end))
            {
                Some(claim) if Some(&claim.owner.key) == self.actor.owner_key() => "held_by_you",
                None if item.terminal_at.is_none() => "available",
                _ => "unavailable",
            };
            let mut result = json!({
                "work":work, "revision":item.revision, "title":item.title, "scope":scope,
                "subject":terms.subject.to_string(), "claim":claim,
                "grant_revision":self.grant_revision(work, scope, grant)?,
                "duration":terms.duration.as_str(),
                "expires_at":terms.deadline(), "review_at":terms.review_at,
                "responsibility":read.as_ref().map(|r| &r.responsibility.id),
                "responsibility_version":read.as_ref().map(|r| r.responsibility.version),
            });
            if let Some(fields) = result.as_object_mut() {
                fields.retain(|_, value| !value.is_null());
            }
            grants.push(result);
        }
        Ok(grants)
    }

    pub(super) async fn can_change_ruling(
        &self,
        owner: &WorkResponsibility,
        ruling: &WorkRuling,
    ) -> bool {
        if !self.can_manage
            || ruling.decider != self.actor.record()
            || !owner.is_decider(self.actor.party())
            || !owner
                .decider
                .as_ref()
                .is_some_and(|b| b.scope.covers(&ruling.scope))
        {
            return false;
        }
        let WorkDecisionGrantAnswer::Granted(grant) = self
            .facts
            .decision_grant(self.actor.party(), &owner.work, &ruling.scope)
            .await
        else {
            return false;
        };
        ruling.grant.terms().is_none_or(|prior| {
            grant
                .terms()
                .is_some_and(|current| current.subject == prior.subject)
        })
    }

    pub(super) async fn list(&self, params: &Value) -> Result<Value, JsonRpcError> {
        let search = Search::deserialize(params).map_err(invalid)?;
        let access = self.person.access.as_ref().ok_or_else(denied)?.controller();
        let revision = access.snapshot().1;
        let limit = search.limit.unwrap_or(50);
        if !(1..=100).contains(&limit) {
            return Err(invalid("limit must be between 1 and 100"));
        }
        if !matches!(
            search.state.as_deref(),
            None | Some("operative" | "superseded" | "expired" | "spent" | "revoked" | "deleted")
        ) {
            return Err(invalid("unknown decision state"));
        }
        let query = search
            .query
            .as_deref()
            .unwrap_or_default()
            .trim()
            .to_lowercase();
        let cursor = search.cursor.as_deref().map(position).transpose()?;
        let mut after = cursor.as_ref().map(|(id, _)| id.clone());
        let mut last = None;
        let mut decisions = Vec::with_capacity(limit);
        // A page may end within a responsibility. Re-read that one through
        // the same authorization path, even when the cursor was forged.
        let mut resume = after.clone();
        const PAGE_SIZE: usize = 64;
        let realm = self.graph.default_realm_id();
        let namespace = self.graph.default_namespace();
        let more = 'scan: loop {
            // Discovery can discard history-only owners. The register
            // still checks visibility and expiry for every candidate.
            let mut ids = if search.state.as_deref() == Some("operative") {
                self.store
                    .operative_candidate_page(realm, namespace, after.as_ref(), PAGE_SIZE)
                    .await
            } else {
                self.store
                    .responsibility_page(realm, namespace, after.as_ref(), PAGE_SIZE)
                    .await
            }
            .map_err(|_| internal())?;
            let end = ids.len() < PAGE_SIZE;
            after = ids.last().cloned();
            if let Some(first) = resume.take() {
                ids.insert(0, first);
            }
            for id in ids {
                let Some(read) = self.visible_readback(&id).await? else {
                    continue;
                };
                let owner = &read.responsibility;
                let mut local: Vec<_> = read
                    .operative
                    .iter()
                    .chain(&read.superseded)
                    .chain(&read.revoked)
                    .chain(&read.spent)
                    .chain(&read.deleted)
                    .map(|entry| (entry, entry.ruling.state.as_str()))
                    .chain(read.lapsed.iter().map(|entry| (entry, "expired")))
                    .filter(|(entry, state)| {
                        entry.inherited_from.is_none()
                            && entry.ruling.responsibility == id
                            && cursor.as_ref().is_none_or(|(owner, ruling)| {
                                *owner != id || entry.ruling.id > *ruling
                            })
                            && search
                                .state
                                .as_deref()
                                .is_none_or(|filter| filter == *state)
                    })
                    .collect();
                local.sort_unstable_by_key(|(entry, _)| &entry.ruling.id);
                for (entry, state) in local {
                    let ruling = &entry.ruling;
                    let Some(proposal) = read
                        .decision_trace_by_id(&ruling.id)
                        .and_then(|trace| trace.proposal)
                    else {
                        return Err(internal());
                    };
                    if !self.visible_decider(ruling)? {
                        continue;
                    }
                    let change = self.can_change_ruling(owner, ruling).await;
                    let result = row(owner, ruling, &proposal.question, state, change);
                    if !query
                        .split_whitespace()
                        .all(|term| matches_query(&result, term))
                    {
                        continue;
                    }
                    if decisions.len() == limit {
                        break 'scan true;
                    }
                    last = Some((id.clone(), ruling.id.clone()));
                    decisions.push(result);
                }
            }
            if end {
                break false;
            }
        };
        let next_cursor = if more {
            let bytes = serde_json::to_vec(&last.ok_or_else(internal)?).map_err(|_| internal())?;
            Some(URL_SAFE_NO_PAD.encode(bytes))
        } else {
            None
        };
        let grants = self.eligible_grants().await?;
        self.require_current()?;
        // A rewritten policy can also hide a member named by an earlier
        // row while leaving the WorkGraph view action intact.
        if access.snapshot().1 != revision {
            return Err(denied());
        }
        let writes = !grants.is_empty()
            && can_change(&self.runtime, &self.person, self.can_manage)
            && self
                .person
                .access
                .as_ref()
                .is_some_and(|view| view.refreshed().allows(ACTION_WORKGRAPH_MANAGE));
        if !writes {
            for decision in &mut decisions {
                decision["can_create"] = json!(false);
                decision["can_update"] = json!(false);
                decision["can_revoke"] = json!(false);
                decision["can_spend"] = json!(false);
                decision["can_delete"] = json!(false);
            }
        }
        let mut response =
            json!({"decisions": decisions, "next_cursor": next_cursor, "can_create": writes});
        if writes {
            response["grants"] = Value::Array(grants);
        }
        Ok(response)
    }

    fn visible_decider(&self, ruling: &WorkRuling) -> Result<bool, JsonRpcError> {
        let Some(member) = ruling
            .decider
            .party
            .owner_key()
            .and_then(meerkat::WorkOwnerKey::as_mob_agent)
        else {
            return Ok(true);
        };
        let view = self.person.access.as_ref().ok_or_else(denied)?.refreshed();
        Ok(member.mob_id == self.runtime.handle().mob_id().as_str()
            && view.knows_agent(member.agent_identity)
            && view.can_view_agent(member.agent_identity))
    }
}
