//! Host-supplied terms of a decision grant. The register asks for the
//! complete grant again at commitment. A participant's interpretation,
//! including its proposed duration, never supplies these facts.

use chrono::{DateTime, Utc};
use meerkat_core::{PrincipalKind, PrincipalRef, approval::decision::DecisionPrincipalKey};
use serde::{Deserialize, Serialize};

use crate::{
    WorkActorRecord, WorkActorSource, WorkDecisionDuration, WorkDecisionGrant,
    WorkDecisionSubjectId, WorkDecisionTopic, WorkGrantSource, WorkGraphError, WorkOrderParty,
    WorkOwnerKey, WorkOwnerKind, WorkRegisterReadback, WorkRegisterStep, WorkRegisterStepCommit,
    WorkRuling, WorkRulingRead, WorkRulingState, WorkVerdict,
};

/// Authenticated facts at a writing host. The host keeps these private.
/// The map sees the exact route as well as the qualified local speaker.
pub struct WorkDecisionIngress {
    /// The gateway that verified this message.
    pub gateway: WorkDecisionSubjectId,
    /// The receiving mob.
    pub mob: WorkDecisionSubjectId,
    /// The channel in that gateway.
    pub channel: WorkDecisionSubjectId,
    /// The human the host authenticated at this ingress.
    pub speaker: PrincipalRef,
}

/// Explicit trust policy supplied by the writing host. No shared trust
/// domain, matching email, display name or relay implies this association.
pub trait WorkDecisionIdentityMap {
    /// Return the one qualified person the host has linked to this exact
    /// authenticated identity and route. Missing, ambiguous or withdrawn
    /// bindings return `None`. Never derive an association from model text.
    fn person_for(&self, ingress: &WorkDecisionIngress) -> Option<PrincipalRef>;
}

/// A host's qualified decision maker. An identity identifies a person
/// only. It grants neither a role nor access to a private original.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct WorkDecisionIdentity {
    principal: PrincipalRef,
}

impl WorkDecisionIdentity {
    /// Use a human already authenticated by this host, without mapping.
    pub fn from_authenticated(person: &PrincipalRef) -> Result<Self, WorkGraphError> {
        if person.kind != PrincipalKind::Human || person.validate_qualified().is_err() {
            return Err(WorkGraphError::InvalidInput(
                "a qualified human decision maker is required".into(),
            ));
        }
        Ok(Self {
            principal: person.clone(),
        })
    }

    /// Resolve an explicitly linked ingress. This is a host-only seam.
    /// The host must hold the association current through the grant commit.
    pub fn resolve(
        map: &dyn WorkDecisionIdentityMap,
        ingress: &WorkDecisionIngress,
    ) -> Result<Self, WorkGraphError> {
        Self::from_authenticated(&ingress.speaker)?;
        let person = map.person_for(ingress).ok_or_else(|| {
            WorkGraphError::InvalidInput("no unique decision identity binding".into())
        })?;
        Self::from_authenticated(&person)
    }

    /// The same stable principal key used for durable approvals.
    pub fn owner_key(&self) -> Result<WorkOwnerKey, WorkGraphError> {
        let person = Self::from_authenticated(&self.principal)?;
        let key = DecisionPrincipalKey::of(&person.principal)
            .map_err(|_| WorkGraphError::InvalidInput("invalid decision principal".into()))?;
        WorkOwnerKey::principal(key.as_str())
    }
}

/// An additional, stable subject within this responsibility's namespace.
/// Host IDs identify the enduring subject, never a session or seat token.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(
    tag = "kind",
    content = "id",
    rename_all = "snake_case",
    deny_unknown_fields
)]
#[non_exhaustive]
pub enum WorkDecisionSubject {
    /// A roster identity qualified by its mob.
    Agent(WorkDecisionSubjectId),
    /// A profile in the host's catalog.
    Profile(WorkDecisionSubjectId),
    /// A named mob.
    Mob(WorkDecisionSubjectId),
    /// A host-defined household.
    Household(WorkDecisionSubjectId),
    /// A lasting topic within the host's namespace.
    Topic(WorkDecisionTopic),
}

impl std::fmt::Display for WorkDecisionSubject {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Agent(id) => write!(f, "agent:{id}"),
            Self::Profile(id) => write!(f, "profile:{id}"),
            Self::Mob(id) => write!(f, "mob:{id}"),
            Self::Household(id) => write!(f, "household:{id}"),
            Self::Topic(id) => write!(f, "topic:{id}"),
        }
    }
}

/// How the host establishes the decision maker's authority. A grant
/// issuer and a quoted speaker can both differ from the decision maker.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
#[non_exhaustive]
pub enum WorkDecisionAuthority {
    /// A person acting through the host's authenticated principal.
    Person {
        /// The canonical person the host authenticated.
        identity: WorkDecisionIdentity,
    },
    /// A standing operator or host declaration, without personal attribution.
    HostDeclaration,
    /// A seated agent acting on a time-limited delegation.
    DelegatedAgent {
        /// Exclusive end of the delegation.
        grant_ends_at: DateTime<Utc>,
    },
    /// An agent's provisional convention. A finite deadline is mandatory.
    AgentConvention,
    /// Evidence only. This cannot establish a right to rule.
    NonDecidingSource,
}

/// Host-owned, operative terms. The earliest deadline ends applicability.
/// Ratification requires a fresh ruling with its own held grant.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct WorkDecisionTerms {
    /// Origin of decision authority.
    pub authority: WorkDecisionAuthority,
    /// The durable subject in addition to the affected work and topics.
    pub subject: WorkDecisionSubject,
    /// The host must choose once or standing.
    pub duration: WorkDecisionDuration,
    /// Exclusive end of applicability.
    pub expires_at: Option<DateTime<Utc>>,
    /// A review becomes mandatory at this instant.
    pub review_at: Option<DateTime<Utc>>,
}

impl WorkDecisionTerms {
    /// Only finite agent terms can restrict a declaration pinned to a mob
    /// member. This check is independent of time so historical records
    /// remain readable after their deadlines.
    pub(crate) fn validate_member_terms(&self) -> Result<(), WorkGraphError> {
        if matches!(
            self.authority,
            WorkDecisionAuthority::DelegatedAgent { .. } | WorkDecisionAuthority::AgentConvention
        ) && self.duration != WorkDecisionDuration::Unspecified
            && self.deadline().is_some()
        {
            Ok(())
        } else {
            Err(WorkGraphError::InvalidInput(
                "a member grant requires a delegation or convention with a deadline and once or standing duration".into(),
            ))
        }
    }

    /// The earliest applicable exclusive deadline.
    pub fn deadline(&self) -> Option<DateTime<Utc>> {
        let delegation = match self.authority {
            WorkDecisionAuthority::DelegatedAgent { grant_ends_at } => Some(grant_ends_at),
            _ => None,
        };
        [delegation, self.expires_at, self.review_at]
            .into_iter()
            .flatten()
            .min()
    }
}

impl WorkDecisionGrant {
    /// Attach the issuing host's terms. Their wire tag is mandatory so a
    /// reader that does not recognize them cannot treat the grant as broad.
    #[must_use]
    pub fn with_terms(mut self, terms: WorkDecisionTerms) -> Self {
        use WorkGrantSource::{
            HostDeclaration, HostDeclarationWithTerms, Principal, PrincipalWithTerms,
        };
        let terms = Box::new(terms);
        self.source = match self.source {
            HostDeclaration { reference } | HostDeclarationWithTerms { reference, .. } => {
                HostDeclarationWithTerms { reference, terms }
            }
            Principal { key } | PrincipalWithTerms { key, .. } => PrincipalWithTerms { key, terms },
        };
        self
    }

    /// The terms held across this grant's commit. Earlier, unqualified
    /// grants carry no stable subject, duration or human attestation.
    pub fn terms(&self) -> Option<&WorkDecisionTerms> {
        match &self.source {
            WorkGrantSource::HostDeclarationWithTerms { terms, .. }
            | WorkGrantSource::PrincipalWithTerms { terms, .. } => Some(terms),
            WorkGrantSource::HostDeclaration { .. } | WorkGrantSource::Principal { .. } => None,
        }
    }

    pub(crate) fn authorizes_party_at(&self, party: &WorkOrderParty, now: DateTime<Utc>) -> bool {
        let Some(terms) = self.terms() else {
            return true;
        };
        if terms.duration == WorkDecisionDuration::Unspecified
            || terms.deadline().is_some_and(|end| now >= end)
        {
            return false;
        }
        let Some(owner) = party.owner_key() else {
            return false;
        };
        let agent = owner.kind == WorkOwnerKind::Agent && party.seat().is_some();
        match &terms.authority {
            WorkDecisionAuthority::Person { identity } => {
                identity.owner_key().as_ref().is_ok_and(|key| key == owner)
            }
            WorkDecisionAuthority::HostDeclaration => {
                owner.kind == WorkOwnerKind::Principal
                    && matches!(
                        self.source,
                        WorkGrantSource::HostDeclarationWithTerms { .. }
                    )
            }
            WorkDecisionAuthority::DelegatedAgent { .. }
            | WorkDecisionAuthority::AgentConvention => {
                agent && terms.validate_member_terms().is_ok()
            }
            WorkDecisionAuthority::NonDecidingSource => false,
        }
    }

    pub(crate) fn authorizes_decider_at(
        &self,
        actor: &WorkActorRecord,
        now: DateTime<Utc>,
    ) -> bool {
        self.authorizes_party_at(&actor.party, now)
            && self.terms().is_none_or(|terms| match &terms.authority {
                WorkDecisionAuthority::Person { .. } | WorkDecisionAuthority::HostDeclaration => {
                    actor.source == WorkActorSource::HostPrincipal
                }
                WorkDecisionAuthority::DelegatedAgent { .. }
                | WorkDecisionAuthority::AgentConvention => {
                    actor.source == WorkActorSource::MobMember
                }
                WorkDecisionAuthority::NonDecidingSource => false,
            })
    }

    /// Compare the proposed scope of replacement with the authority that
    /// issued the earlier ruling. A different human requires an explicit
    /// host policy. This register never arbitrates their disagreement.
    pub(crate) fn covers_prior(&self, actor: &WorkActorRecord, prior: &WorkRuling) -> bool {
        if prior.decider.source == WorkActorSource::HostPrincipal && prior.decider != *actor {
            return false;
        }
        let Some(previous) = prior.grant.terms() else {
            return true;
        };
        let Some(next) = self.terms() else {
            return false;
        };
        if next.subject != previous.subject {
            return false;
        }
        use WorkDecisionAuthority::{
            AgentConvention, DelegatedAgent, HostDeclaration, NonDecidingSource, Person,
        };
        match (&previous.authority, &next.authority) {
            (Person { identity: a }, Person { identity: b }) => a == b,
            (Person { .. }, _) | (_, NonDecidingSource) => false,
            (HostDeclaration, _) => matches!(next.authority, Person { .. } | HostDeclaration),
            (DelegatedAgent { .. }, AgentConvention) => false,
            _ => true,
        }
    }
}

impl WorkRuling {
    /// Whether this ruling reached a deadline, including the end of any
    /// delegation. The host uses its register clock for current reads.
    pub fn expired_at(&self, now: DateTime<Utc>) -> bool {
        self.grant
            .terms()
            .and_then(WorkDecisionTerms::deadline)
            .is_some_and(|end| now >= end)
    }

    /// A fresh spend also needs the original decision maker's current
    /// grant, version and host hold. No interpretation can make it one-use.
    pub(crate) fn can_spend_at(&self, now: DateTime<Utc>) -> bool {
        self.state == WorkRulingState::Operative
            && self.verdict == WorkVerdict::Approved
            && self.exceptions.is_empty()
            && self
                .grant
                .terms()
                .is_some_and(|t| t.duration == WorkDecisionDuration::Once)
            && self.grant.authorizes_decider_at(&self.decider, now)
    }
}

impl WorkRegisterReadback {
    /// Exact, enduring subject and topic within this authorized snapshot.
    /// Return every matching decision, including rejections. No access to
    /// another responsibility is implied by sharing a subject.
    pub fn operative_for_subject(
        &self,
        subject: &WorkDecisionSubject,
        topic: &WorkDecisionTopic,
    ) -> impl Iterator<Item = &WorkRulingRead> {
        self.operative.iter().filter(move |row| {
            row.ruling
                .grant
                .terms()
                .is_some_and(|terms| &terms.subject == subject)
                && row.ruling.scope.topics().any(|value| value == topic)
        })
    }
}

impl WorkRegisterStepCommit {
    /// Recheck deadlines inside the write boundary, after acquiring the
    /// host hold. An expired grant recorded by a previous step remains
    /// audit data. Only spending also relies on the original approval.
    pub fn within_decision_term(&self, now: DateTime<Utc>) -> bool {
        match self.receipt.step {
            WorkRegisterStep::BindDecider => self
                .responsibility
                .decider
                .as_ref()
                .is_some_and(|d| d.grant.authorizes_party_at(&d.party, now)),
            WorkRegisterStep::Rule => self
                .rulings
                .iter()
                .filter(|r| r.state == WorkRulingState::Operative)
                .all(|r| r.grant.authorizes_decider_at(&r.decider, now)),
            WorkRegisterStep::Spend => self.rulings.iter().all(|r| {
                !r.expired_at(now)
                    && r.spend
                        .as_ref()
                        .is_some_and(|spend| spend.grant.authorizes_decider_at(&spend.actor, now))
            }),
            WorkRegisterStep::Revoke => self.rulings.iter().all(|r| {
                r.revocation.as_ref().is_some_and(|revocation| {
                    revocation
                        .grant
                        .authorizes_decider_at(&revocation.actor, now)
                })
            }),
            WorkRegisterStep::Delete => self.rulings.iter().all(|r| {
                r.deletion.as_ref().is_some_and(|deletion| {
                    deletion.grant.authorizes_decider_at(&deletion.actor, now)
                })
            }),
            _ => true,
        }
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
#[path = "decision_terms_tests.rs"]
mod tests;
