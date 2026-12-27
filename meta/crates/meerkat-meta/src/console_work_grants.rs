//! Host declarations for the Console's responsibility register.
//!
//! `META_CONSOLE_WORK_GRANTS` is a JSON array in the gateway's launch
//! environment. Each row names an exact verified issuer and subject, mob,
//! existing work item and decision scope. The process keeps one immutable
//! configuration. A restart replaces it. The request supplies none of it.
//!
//! Only the Console installs this adapter. Member tools keep their own
//! facts. A caller's item audience, participation and current Console access
//! remain independent checks.

use std::collections::BTreeSet;
use std::sync::{Arc, LazyLock, OnceLock};

use chrono::{DateTime, Utc};
use meerkat::{
    WorkDecisionAuthority, WorkDecisionDuration, WorkDecisionGrant, WorkDecisionGrantAnswer,
    WorkDecisionIdentity, WorkDecisionScope, WorkDecisionSubject, WorkDecisionTerms, WorkGrantRef,
    WorkGrantSource, WorkItemId, WorkOrderHoldAnswer, WorkOrderParty, WorkOwnerKey,
    WorkRegisterHostAnswer, WorkRegisterHostFacts, WorkRegisterSeatAnswer, WorkSuccessionAnswer,
    WorkSuccessionUseAnswer,
};
use serde::Deserialize;

use crate::runtime::AuthenticatedConsoleHuman;

const GRANTS_ENV: &str = "META_CONSOLE_WORK_GRANTS";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Declaration {
    issuer: String,
    subject: String,
    mob_id: String,
    work_id: String,
    scope: WorkDecisionScope,
    reference: WorkGrantRef,
    duration: WorkDecisionDuration,
    decision_subject: Option<WorkDecisionSubject>,
    expires_at: Option<DateTime<Utc>>,
    review_at: Option<DateTime<Utc>>,
}

/// None means the record could not be read. An absent setting is a known
/// empty record. Never answer from a partially accepted configuration.
type Declarations = Option<Arc<[Declaration]>>;

fn parse_declarations(json: &str) -> Declarations {
    let mut rows: Vec<Declaration> = serde_json::from_str(json).ok()?;
    let mut references = BTreeSet::new();
    let mut covered = BTreeSet::new();
    for row in &mut rows {
        if row.issuer.is_empty()
            || row.issuer.trim() != row.issuer
            || row.subject.is_empty()
            || row.subject.trim() != row.subject
            || row.mob_id.is_empty()
            || row.mob_id.trim() != row.mob_id
            || row.mob_id.chars().any(char::is_control)
            || WorkItemId::new(&row.work_id).ok()?.as_str() != row.work_id
            || !matches!(
                row.duration,
                WorkDecisionDuration::Once | WorkDecisionDuration::Standing
            )
            || !references.insert(&row.reference)
        {
            return None;
        }
        crate::runtime::console_human_principal(&row.issuer, &row.subject).ok()?;
        if row.decision_subject.is_none() {
            let mut topics = row.scope.topics();
            let topic = topics.next()?;
            if topics.next().is_some() {
                return None;
            }
            row.decision_subject = Some(WorkDecisionSubject::Topic(topic.clone()));
        }
        for topic in row.scope.topics() {
            if !covered.insert((&row.mob_id, &row.issuer, &row.subject, &row.work_id, topic)) {
                return None;
            }
        }
    }
    Some(rows.into())
}

static DECLARATIONS: LazyLock<Declarations> = LazyLock::new(|| {
    let rows = match std::env::var(GRANTS_ENV) {
        Ok(json) => parse_declarations(&json),
        Err(std::env::VarError::NotPresent) => return Some(Arc::from([])),
        Err(std::env::VarError::NotUnicode(_)) => None,
    };
    if rows.is_none() {
        tracing::warn!("invalid META_CONSOLE_WORK_GRANTS; Console decision grants unavailable");
    }
    rows
});

#[cfg(test)]
tokio::task_local! {
    static TEST_DECLARATIONS: Declarations;
}

#[cfg(test)]
pub(crate) async fn with_test_grants<F: Future>(json: &str, run: F) -> F::Output {
    TEST_DECLARATIONS.scope(parse_declarations(json), run).await
}

fn declarations() -> Declarations {
    #[cfg(test)]
    if let Ok(rows) = TEST_DECLARATIONS.try_with(Clone::clone) {
        return rows;
    }
    DECLARATIONS.clone()
}

struct Grant {
    work: WorkItemId,
    scope: WorkDecisionScope,
    grant: WorkDecisionGrant,
}

impl Grant {
    fn within_term(&self, now: DateTime<Utc>) -> bool {
        self.grant
            .terms()
            .is_some_and(|terms| terms.deadline().is_none_or(|end| now < end))
    }
}

/// A request can only exercise grants of the person it authenticated.
/// The principal in the terms and the party checked at commit are derived
/// from that same verified login, never from its email or display name.
struct PersonGrants {
    party: WorkOrderParty,
    rows: Vec<Grant>,
}

impl PersonGrants {
    fn for_human(mob_id: &str, human: &AuthenticatedConsoleHuman) -> Option<Self> {
        let identity = WorkDecisionIdentity::from_authenticated(&human.principal().ok()?).ok()?;
        let party = WorkOrderParty::local(identity.owner_key().ok()?).ok()?;
        let mut rows = Vec::new();
        for row in declarations()?.iter().filter(|row| {
            row.mob_id == mob_id && row.issuer == human.issuer() && row.subject == human.subject()
        }) {
            let source = WorkGrantSource::host_declaration(row.reference.as_str()).ok()?;
            let terms = WorkDecisionTerms {
                authority: WorkDecisionAuthority::Person {
                    identity: identity.clone(),
                },
                subject: row.decision_subject.clone()?,
                duration: row.duration,
                expires_at: row.expires_at,
                review_at: row.review_at,
            };
            rows.push(Grant {
                work: WorkItemId::new(&row.work_id).ok()?,
                scope: row.scope.clone(),
                grant: WorkDecisionGrant::new(row.reference.clone(), source).with_terms(terms),
            });
        }
        Some(Self { party, rows })
    }

    fn covering(
        &self,
        party: &WorkOrderParty,
        work: &WorkItemId,
        scope: &WorkDecisionScope,
        now: DateTime<Utc>,
    ) -> Option<&WorkDecisionGrant> {
        if party != &self.party {
            return None;
        }
        self.rows
            .iter()
            .find(|row| row.work == *work && row.scope.covers(scope) && row.within_term(now))
            .map(|row| &row.grant)
    }
}

/// Keep the paired store for a Console even without member register
/// tools only when the host supplied a valid, nonempty declaration.
pub(crate) fn configured() -> bool {
    declarations().is_some_and(|rows| !rows.is_empty())
}

/// Capability hint only. A particular decision still needs a grant for
/// its exact work and all its topics, still valid at commit time.
pub(crate) fn has_grant(mob_id: &str, human: &AuthenticatedConsoleHuman) -> bool {
    let now = Utc::now();
    PersonGrants::for_human(mob_id, human)
        .is_some_and(|grants| grants.rows.iter().any(|row| row.within_term(now)))
}

/// Only a work item named in a current declaration may be claimed through
/// the Console decision route. The route checks its access policy separately.
pub(crate) fn can_claim(
    person: &crate::http_console::ConsoleApprovalDecider,
    mob_id: &str,
    work: &WorkItemId,
) -> bool {
    person.still_current()
        && PersonGrants::for_human(mob_id, &person.human).is_some_and(|grants| {
            let now = Utc::now();
            grants
                .rows
                .iter()
                .any(|row| &row.work == work && row.within_term(now))
        })
}

/// The route holds the current Console authorization while invoking its
/// callback once. On a refusal the callback must not run.
pub(crate) type DecisionFence = Arc<dyn Fn(&mut dyn FnMut()) -> WorkOrderHoldAnswer + Send + Sync>;

pub(crate) fn facts(
    members: Arc<dyn WorkRegisterHostFacts>,
    mob_id: &str,
    human: &AuthenticatedConsoleHuman,
    fence: DecisionFence,
) -> Arc<ConsoleFacts> {
    Arc::new(ConsoleFacts {
        members,
        grants: PersonGrants::for_human(mob_id, human),
        fence,
        required: OnceLock::new(),
    })
}

pub(crate) struct ConsoleFacts {
    members: Arc<dyn WorkRegisterHostFacts>,
    grants: Option<PersonGrants>,
    fence: DecisionFence,
    required: OnceLock<(WorkItemId, WorkDecisionScope)>,
}

impl ConsoleFacts {
    /// The same immutable, person- and mob-bound record used at commit.
    /// A grant alone never permits disclosure of a work item.
    pub(crate) fn unexpired_grants(
        &self,
    ) -> impl Iterator<Item = (&WorkItemId, &WorkDecisionScope, &WorkDecisionGrant)> {
        self.grants
            .iter()
            .flat_map(|grants| &grants.rows)
            .filter(|row| row.within_term(Utc::now()))
            .map(|row| (&row.work, &row.scope, &row.grant))
    }

    /// Open and propose carry no native grant answer. Pin this request's
    /// exact work and scope before its first write, then hold that same
    /// requirement across every step, including these intermediate writes.
    /// Rechecking is allowed. Switching the target in place is not.
    pub(crate) fn require_for_commit(
        &self,
        party: &WorkOrderParty,
        work: &WorkItemId,
        scope: &WorkDecisionScope,
    ) -> bool {
        let Some(grants) = &self.grants else {
            return false;
        };
        if grants.covering(party, work, scope, Utc::now()).is_none() {
            return false;
        }
        let (pinned_work, pinned_scope) =
            self.required.get_or_init(|| (work.clone(), scope.clone()));
        pinned_work == work && pinned_scope == scope
    }

    fn holds_requirement(&self, now: DateTime<Utc>, has_native_answers: bool) -> bool {
        let Some((work, scope)) = self.required.get() else {
            return has_native_answers;
        };
        self.grants
            .as_ref()
            .is_some_and(|grants| grants.covering(&grants.party, work, scope, now).is_some())
    }
}

#[cfg_attr(target_arch = "wasm32", async_trait::async_trait(?Send))]
#[cfg_attr(not(target_arch = "wasm32"), async_trait::async_trait)]
impl WorkRegisterHostFacts for ConsoleFacts {
    async fn member_seat(&self, key: &WorkOwnerKey) -> WorkRegisterSeatAnswer {
        self.members.member_seat(key).await
    }

    async fn decision_grant(
        &self,
        party: &WorkOrderParty,
        work: &WorkItemId,
        scope: &WorkDecisionScope,
    ) -> WorkDecisionGrantAnswer {
        if party.seat().is_some() {
            return self.members.decision_grant(party, work, scope).await;
        }
        let Some(grants) = &self.grants else {
            return WorkDecisionGrantAnswer::NotKnown;
        };
        match grants.covering(party, work, scope, Utc::now()) {
            Some(grant) => WorkDecisionGrantAnswer::Granted(grant.clone()),
            None => WorkDecisionGrantAnswer::NotGranted,
        }
    }

    async fn succession(
        &self,
        work: &WorkItemId,
        earlier: &WorkOrderParty,
        later: &WorkOrderParty,
    ) -> WorkSuccessionAnswer {
        self.members.succession(work, earlier, later).await
    }

    async fn use_succession(
        &self,
        work: &WorkItemId,
        earlier: &WorkOrderParty,
        later: &WorkOrderParty,
        generation: u64,
    ) -> WorkSuccessionUseAnswer {
        self.members
            .use_succession(work, earlier, later, generation)
            .await
    }

    fn commit_while_current(
        &self,
        answers: &[WorkRegisterHostAnswer],
        commit: &mut dyn FnMut(),
    ) -> WorkOrderHoldAnswer {
        // A principal's own grant is the only answer we supply. Keep
        // seat, member grant and succession answers together under the
        // mob's original hold. Check deadlines after acquiring both holds.
        let mut members = Vec::new();
        let mut principal = Vec::new();
        for answer in answers {
            match answer {
                WorkRegisterHostAnswer::Grant {
                    party,
                    work,
                    scope,
                    grant,
                    ..
                } if party.seat().is_none() => principal.push((party, work, scope, grant)),
                _ => members.push(answer.clone()),
            }
        }
        let mut result = WorkOrderHoldAnswer::CouldNotHold;
        let fence = (self.fence)(&mut || {
            let mut run = || {
                let now = Utc::now();
                if !self.holds_requirement(now, !answers.is_empty()) {
                    result = WorkOrderHoldAnswer::NotCurrent;
                    return;
                }
                for &(party, work, scope, grant) in &principal {
                    let Some(grants) = &self.grants else {
                        return;
                    };
                    if grants.covering(party, work, scope, now) != Some(grant) {
                        result = WorkOrderHoldAnswer::NotCurrent;
                        return;
                    }
                }
                commit();
                result = WorkOrderHoldAnswer::Held;
            };
            if members.is_empty() {
                run();
            } else {
                let held = self.members.commit_while_current(&members, &mut run);
                if held != WorkOrderHoldAnswer::Held {
                    result = held;
                }
            }
        });
        if fence == WorkOrderHoldAnswer::Held {
            result
        } else {
            fence
        }
    }
}

#[cfg(test)]
mod tests;
