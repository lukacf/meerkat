//! [`ToolGrantService`]: scoped tool grants over a [`RuntimeStore`].
//!
//! The service holds no grant state. Each grant is one stored row: its
//! immutable descriptor and the state of its generated
//! `ToolGrantLifecycleMachine`. Every grant, revoke, list, audit read, timer
//! fire, model-request boundary, gated dispatch and run end reads the rows it
//! needs, reads the host clock once (after its reads), rebuilds each machine
//! from its row and applies one input. It decides only from the effects of
//! that input: `UseAdmitted` admits, `UseRefused` refuses, and an `Expired`,
//! `Revoked` or `RunEnded` effect is a lifecycle change it writes back with a
//! compare-and-swap, in one store write with the change's audit row. On a
//! conflict it reloads the row and applies the input once more; a second
//! conflict is [`ToolGrantServiceError::Conflict`].
//!
//! A grant may be scoped to one run of its subject session: it then admits
//! uses of that run only, and ends with it ([`ToolGrantService::end_run`],
//! or the first use of a later run).
//!
//! A grant a person approved through a `tool_grant.issue` decision is
//! issued under the id its decision derives, with the decision as its
//! issuer ([`ToolGrantService::issued_for`]; see [`super::request`]).

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, RwLock as StdRwLock};
use std::time::Duration;

use meerkat_core::RunId;
use meerkat_core::approval::decision::{Sha256Digest, StoredDecision};
use meerkat_core::tool_grant::{
    GatedToolView, ToolGrantCall, ToolGrantDispatch, ToolGrantDispatchRefusal, ToolGrantId,
    ToolGrantIssuer, ToolGrantRecord, ToolGrantRefusal, ToolGrantSubject, ToolGrantSubjectKey,
    ToolGrantTarget,
};
use meerkat_core::types::ToolNameSet;
use serde::{Deserialize, Serialize};

use super::audit::{
    ToolGrantAuditEvent, ToolGrantAuditPage, ToolGrantAuditRecord, ToolGrantAuditRow,
    ToolGrantExpiryDriver, ToolGrantRefusalKind, UnreadableToolGrantAuditRow,
};
use super::dsl::{
    ToolGrantEndReason, ToolGrantLifecycleEffect, ToolGrantLifecycleInput,
    ToolGrantLifecycleMachineAuthority, ToolGrantLifecycleMachineMutator,
    ToolGrantLifecycleMachineState, ToolGrantPhase, ToolGrantRunId, ToolGrantUseRefusal,
};
use super::request::{ToolGrantIssueBody, ToolGrantRequestHost};
use super::{HostToolGrantClock, ToolGrantClock, ToolGrantPolicy};
use crate::handles::HandleDslAuthority;
use crate::meerkat_machine::dsl as mm_dsl;
use crate::store::{QuarantinedToolGrant, RuntimeStore, RuntimeStoreError};

/// A grant's status, as its stored row records it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolGrantStatus {
    /// Issued, and not yet observed at or after its deadline.
    Active,
    /// Observed at or after its deadline. Terminal.
    Expired,
    /// Revoked before its deadline. Terminal.
    Revoked,
    /// The run it was scoped to ended before its deadline. Terminal. A
    /// binary older than this status reads such a row as unreadable: it
    /// opens nothing there.
    RunEnded,
}

/// One grant's durable row: its immutable descriptor and the state of its
/// generated `ToolGrantLifecycleMachine`.
///
/// A grant read through the service is settled at the clock reading of
/// that read: a row past its deadline reads as expired.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StoredToolGrant {
    pub record: ToolGrantRecord,
    /// The exact held request for an approved issue. Older grants lack
    /// this evidence and remain readable for their own lifecycle.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) approval_request_digest: Option<Sha256Digest>,
    pub status: ToolGrantStatus,
    /// The host clock reading the grant was issued at, in UNIX ms.
    pub issued_at_ms: u64,
    /// The grant's fixed deadline, in UNIX ms. It never moves.
    pub expires_at_ms: u64,
    /// The host clock reading the grant was observed to end at, in UNIX ms;
    /// set exactly when it ended.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ended_at_ms: Option<u64>,
    /// The run a run-scoped grant was issued for: it admits uses of that run
    /// only, and ends with it. Absent for a grant bounded by its window
    /// only, whose row a binary older than run scopes still reads.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_scope: Option<RunId>,
    /// Whether the grant ended with its subject (`Revoked` with the machine's
    /// end reason `SubjectEnded`): the identity it was issued to ended. Such a
    /// grant explains no refusal. Written only when true.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub subject_ended: bool,
}

/// The machine's key of a run.
fn run_key(run_id: &RunId) -> ToolGrantRunId {
    ToolGrantRunId(run_id.to_string())
}

impl StoredToolGrant {
    /// Whether this grant was issued for the exact request in `decision`.
    /// The decision ID selects a grant. Its digest also binds the terms
    /// absent from that ID, including the life of a member identity.
    /// This proves issuance only, even after the grant ends.
    ///
    /// # Errors
    /// The decision or grant cannot be verified, including a grant written
    /// before approval request digests were retained. This is not absence.
    pub fn issued_for(&self, decision: &StoredDecision) -> Result<bool, ToolGrantServiceError> {
        if self.record.grant_id != ToolGrantId::approved(&decision.decision_id)
            || !matches!(&self.record.issuer, ToolGrantIssuer::Approval { approval_id }
                if approval_id == decision.decision_id.as_str())
        {
            return Ok(false);
        }
        let unverified = |detail| ToolGrantServiceError::ApprovalBinding {
            grant_id: self.record.grant_id.to_string(),
            detail,
        };
        let body =
            ToolGrantIssueBody::of(decision).map_err(|error| unverified(error.to_string()))?;
        let digest = self
            .approval_request_digest
            .as_ref()
            .ok_or_else(|| unverified("no retained request digest".into()))?;
        if digest != &decision.descriptor.request_digest {
            return Ok(false);
        }
        if self.record.subject != body.subject
            || self.record.target != body.target
            || self.record.reason != body.reason
            || self.run_scope != body.run_scope
            || self.expires_at_ms != self.issued_at_ms.saturating_add(body.duration_ms)
        {
            return Err(unverified(
                "stored terms disagree with the approved request".into(),
            ));
        }
        self.authority()?;
        Ok(true)
    }

    fn encode(&self) -> Result<Vec<u8>, ToolGrantServiceError> {
        serde_json::to_vec(self).map_err(|error| ToolGrantServiceError::CorruptRow {
            grant_id: self.record.grant_id.to_string(),
            detail: error.to_string(),
        })
    }

    fn decode(grant_id: &str, bytes: &[u8]) -> Result<Self, ToolGrantServiceError> {
        let row: Self =
            serde_json::from_slice(bytes).map_err(|error| ToolGrantServiceError::CorruptRow {
                grant_id: grant_id.to_string(),
                detail: error.to_string(),
            })?;
        if row.record.grant_id.to_string() != grant_id {
            return Err(ToolGrantServiceError::CorruptRow {
                grant_id: grant_id.to_string(),
                detail: format!("the row names the grant {}", row.record.grant_id),
            });
        }
        Ok(row)
    }

    /// The generated machine, rebuilt from this row. The machine's
    /// invariants refuse a torn row.
    fn authority(&self) -> Result<ToolGrantLifecycleMachineAuthority, ToolGrantServiceError> {
        let (lifecycle_phase, end_reason) = match (self.status, self.subject_ended) {
            (ToolGrantStatus::Active, false) => (ToolGrantPhase::Active, None),
            (ToolGrantStatus::Expired, false) => {
                (ToolGrantPhase::Expired, Some(ToolGrantEndReason::Deadline))
            }
            (ToolGrantStatus::Revoked, false) => {
                (ToolGrantPhase::Revoked, Some(ToolGrantEndReason::Revoked))
            }
            (ToolGrantStatus::RunEnded, false) => {
                (ToolGrantPhase::RunEnded, Some(ToolGrantEndReason::RunEnded))
            }
            (ToolGrantStatus::Revoked, true) => (
                ToolGrantPhase::Revoked,
                Some(ToolGrantEndReason::SubjectEnded),
            ),
            (status, true) => {
                return Err(ToolGrantServiceError::CorruptRow {
                    grant_id: self.record.grant_id.to_string(),
                    detail: format!("a {status:?} grant cannot have ended with its subject"),
                });
            }
        };
        ToolGrantLifecycleMachineAuthority::recover_from_state(ToolGrantLifecycleMachineState {
            lifecycle_phase,
            grant_id: self.record.grant_id.to_string(),
            issued_at_ms: self.issued_at_ms,
            expires_at_ms: self.expires_at_ms,
            ended_at_ms: self.ended_at_ms,
            end_reason,
            run_scope: self.run_scope.as_ref().map(run_key),
        })
        .map_err(|error| ToolGrantServiceError::CorruptRow {
            grant_id: self.record.grant_id.to_string(),
            detail: error.to_string(),
        })
    }

    /// The row that stores `record` with the machine `state` a transition
    /// left: the durable projection of the generated state.
    fn projected(
        record: ToolGrantRecord,
        approval_request_digest: Option<Sha256Digest>,
        state: &ToolGrantLifecycleMachineState,
    ) -> Result<Self, ToolGrantServiceError> {
        let status = match state.lifecycle_phase {
            ToolGrantPhase::Active => ToolGrantStatus::Active,
            ToolGrantPhase::Expired => ToolGrantStatus::Expired,
            ToolGrantPhase::Revoked => ToolGrantStatus::Revoked,
            ToolGrantPhase::RunEnded => ToolGrantStatus::RunEnded,
            ToolGrantPhase::Unissued => {
                return Err(ToolGrantServiceError::Machine {
                    detail: format!("grant {} has no issued state to store", record.grant_id),
                });
            }
        };
        let run_scope = match &state.run_scope {
            None => None,
            Some(run) => Some(
                uuid::Uuid::parse_str(&run.0)
                    .map(RunId::from_uuid)
                    .map_err(|error| ToolGrantServiceError::Machine {
                        detail: format!(
                            "grant {} names the run {:?}, which is not a run id: {error}",
                            record.grant_id, run.0
                        ),
                    })?,
            ),
        };
        Ok(Self {
            record,
            approval_request_digest,
            status,
            issued_at_ms: state.issued_at_ms,
            expires_at_ms: state.expires_at_ms,
            ended_at_ms: state.ended_at_ms,
            run_scope,
            subject_ended: state.end_reason == Some(ToolGrantEndReason::SubjectEnded),
        })
    }
}

/// How long a grant lasts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolGrantWindow {
    /// From the issuing clock reading, for this long.
    For(Duration),
    /// Until this absolute deadline, in UNIX ms.
    Until { expires_at_ms: u64 },
}

/// A request to issue one grant.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolGrantRequest {
    /// Who the grant applies to.
    pub subject: ToolGrantSubject,
    /// What it opens. It opens only the names a build gated.
    pub target: ToolGrantTarget,
    /// Who issued it.
    pub issuer: ToolGrantIssuer,
    /// Why, for the audit.
    pub reason: Option<String>,
    /// How long it lasts; at most the policy's maximum lifetime.
    pub window: ToolGrantWindow,
    /// The run of its subject session it is scoped to, if any: it then
    /// admits uses of that run only, and ends with it. The window still
    /// applies.
    pub run_scope: Option<RunId>,
}

/// Who revoked a grant, and why, for the audit.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ToolGrantRevocation {
    pub actor: Option<String>,
    pub reason: Option<String>,
}

/// A revoke's answer: the grant as it now stands, and whether this revoke
/// ended it. Revoking a grant that already ended changes nothing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RevokedToolGrant {
    pub grant: StoredToolGrant,
    pub changed: bool,
}

/// Why a grant operation failed.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum ToolGrantServiceError {
    /// The window is past, empty, or longer than the maximum lifetime.
    #[error(
        "the grant window ending at {expires_at_ms} ms is past, empty or longer than the \
         maximum lifetime of {max_lifetime_ms} ms (now {now_ms} ms)"
    )]
    InvalidWindow {
        now_ms: u64,
        expires_at_ms: u64,
        max_lifetime_ms: u64,
    },
    /// The target names no tool.
    #[error("a tool grant must name at least one tool")]
    EmptyTarget,
    /// No grant has this id.
    #[error("tool grant {grant_id} was not found")]
    NotFound { grant_id: String },
    /// Another writer changed the grant twice while this one wrote.
    #[error("tool grant {grant_id} changed under a concurrent writer")]
    Conflict { grant_id: String },
    /// The host clock gave no representable time.
    #[error("the tool grant clock is unavailable")]
    Clock,
    /// A stored row does not decode, or its machine refused it.
    #[error("tool grant {grant_id} is unreadable: {detail}")]
    CorruptRow { grant_id: String, detail: String },
    /// The row cannot establish whether this exact approval issued it.
    #[error("cannot confirm the approval of tool grant {grant_id}: {detail}")]
    ApprovalBinding { grant_id: String, detail: String },
    /// The generated machine refused an input the service must not send.
    #[error("tool grant machine refused an input: {detail}")]
    Machine { detail: String },
    /// The store failed.
    #[error(transparent)]
    Store(#[from] RuntimeStoreError),
}

/// AdmitOtherRun can *end* the grant. Only the session owner can establish
/// that a caller's id belongs to a current turn, even for a window grant.
/// A host call outside any run supplies no evidence of a run change.
fn check_run(
    authority: Option<&HandleDslAuthority>,
    run: Option<&RunId>,
    dispatch: bool,
) -> Result<(), ToolGrantServiceError> {
    let Some(run) = run else {
        return Ok(());
    };
    let owner = authority.ok_or_else(|| ToolGrantServiceError::Machine {
        detail: "no session authority for a run-bound tool grant use".into(),
    })?;
    // Intra-machine guard, no effect to route through CompositionDispatcher.
    owner
        .apply_input(
            mm_dsl::MeerkatMachineInput::CheckToolGrantRun {
                run_id: mm_dsl::RunId::from_domain(run),
                dispatch,
            },
            "ToolGrantService::check_run",
        )
        .map_err(|error| ToolGrantServiceError::Machine {
            detail: error.to_string(),
        })
}

/// One stored row as read: its id, its exact bytes (the CAS expectation)
/// and the decoded row.
#[derive(Clone)]
struct ReadRow {
    grant_id: String,
    bytes: Vec<u8>,
    row: StoredToolGrant,
}

/// What a lifecycle change's audit row records beyond its effect.
#[derive(Clone, Copy)]
enum AuditContext<'a> {
    /// An expiry, or the end of a run, observed by this driver.
    Observed(ToolGrantExpiryDriver),
    /// A revoke: a `Revoked` effect records it, and an `Expired` effect
    /// records the expiry the revoke observed.
    Revocation(&'a ToolGrantRevocation),
}

/// One input applied to a row's rebuilt machine: the transition's effects,
/// and the row after it when an effect records a lifecycle change.
struct Applied {
    effects: Vec<ToolGrantLifecycleEffect>,
    next: Option<StoredToolGrant>,
}

fn apply(
    row: &StoredToolGrant,
    input: ToolGrantLifecycleInput,
) -> Result<Applied, ToolGrantServiceError> {
    let mut authority = row.authority()?;
    let effects = ToolGrantLifecycleMachineMutator::apply(&mut authority, input)
        .map_err(|error| ToolGrantServiceError::Machine {
            detail: format!("grant {}: {error}", row.record.grant_id),
        })?
        .into_effects();
    let changed = effects.iter().any(|effect| {
        matches!(
            effect,
            ToolGrantLifecycleEffect::Expired { .. }
                | ToolGrantLifecycleEffect::Revoked { .. }
                | ToolGrantLifecycleEffect::RunEnded { .. }
        )
    });
    let next = if changed {
        Some(StoredToolGrant::projected(
            row.record.clone(),
            row.approval_request_digest.clone(),
            authority.state(),
        )?)
    } else {
        None
    };
    Ok(Applied { effects, next })
}

/// The audit rows that record the lifecycle changes among `effects`.
fn lifecycle_audit_rows(
    row: &StoredToolGrant,
    effects: &[ToolGrantLifecycleEffect],
    context: AuditContext<'_>,
) -> Result<Vec<Vec<u8>>, ToolGrantServiceError> {
    let grant_id = row.record.grant_id.clone();
    let mut rows = Vec::new();
    for effect in effects {
        let audit = match effect {
            ToolGrantLifecycleEffect::Expired {
                expires_at_ms,
                observed_at_ms,
                ..
            } => ToolGrantAuditRow {
                at_ms: *observed_at_ms,
                event: ToolGrantAuditEvent::Expired {
                    grant_id: grant_id.clone(),
                    expires_at_ms: *expires_at_ms,
                    observed_at_ms: *observed_at_ms,
                    driver: match context {
                        AuditContext::Observed(driver) => driver,
                        AuditContext::Revocation(_) => ToolGrantExpiryDriver::Revoke,
                    },
                },
            },
            ToolGrantLifecycleEffect::Revoked { observed_at_ms, .. } => {
                let (actor, reason) = match context {
                    AuditContext::Revocation(revocation) => {
                        (revocation.actor.clone(), revocation.reason.clone())
                    }
                    AuditContext::Observed(_) => (None, None),
                };
                ToolGrantAuditRow {
                    at_ms: *observed_at_ms,
                    event: ToolGrantAuditEvent::Revoked {
                        grant_id: grant_id.clone(),
                        observed_at_ms: *observed_at_ms,
                        actor,
                        reason,
                    },
                }
            }
            ToolGrantLifecycleEffect::RunEnded { observed_at_ms, .. } => {
                // The machine ends only a run-scoped grant with its run.
                let Some(run_id) = row.run_scope.clone() else {
                    return Err(ToolGrantServiceError::Machine {
                        detail: format!("grant {grant_id} ended with a run it was not scoped to"),
                    });
                };
                ToolGrantAuditRow {
                    at_ms: *observed_at_ms,
                    event: ToolGrantAuditEvent::RunEnded {
                        grant_id: grant_id.clone(),
                        run_id,
                        observed_at_ms: *observed_at_ms,
                        driver: match context {
                            AuditContext::Observed(driver) => driver,
                            AuditContext::Revocation(_) => ToolGrantExpiryDriver::Revoke,
                        },
                    },
                }
            }
            _ => continue,
        };
        rows.push(
            audit
                .encode()
                .map_err(|error| ToolGrantServiceError::CorruptRow {
                    grant_id: grant_id.to_string(),
                    detail: error.to_string(),
                })?,
        );
    }
    Ok(rows)
}

/// What one grant's `AdmitUse` decided for a call, from its effects: `Ok`
/// for `UseAdmitted`, the refusal for `UseRefused`. A grant scoped to a run
/// that is not the call's (another run, which ended the grant, or no run)
/// covers nothing there: the call needs a grant.
fn use_verdict(
    row: &StoredToolGrant,
    effects: &[ToolGrantLifecycleEffect],
) -> Result<Result<(), ToolGrantRefusal>, ToolGrantServiceError> {
    for effect in effects {
        match effect {
            ToolGrantLifecycleEffect::UseAdmitted { .. } => return Ok(Ok(())),
            ToolGrantLifecycleEffect::UseRefused {
                reason: ToolGrantUseRefusal::Expired,
                ..
            } => {
                return Ok(Err(ToolGrantRefusal::Expired {
                    grant_id: row.record.grant_id.clone(),
                    expires_at_ms: row.expires_at_ms,
                }));
            }
            ToolGrantLifecycleEffect::UseRefused {
                reason: ToolGrantUseRefusal::Revoked,
                ..
            } => {
                return Ok(Err(ToolGrantRefusal::Revoked {
                    grant_id: row.record.grant_id.clone(),
                }));
            }
            // A grant that ended with its run, a run-scoped grant asked
            // outside its run, and a grant that ended with its subject
            // explain nothing: no live grant covers the name here, and a
            // later life of the subject needs a grant of its own.
            ToolGrantLifecycleEffect::UseRefused {
                reason:
                    ToolGrantUseRefusal::RunEnded
                    | ToolGrantUseRefusal::OutsideRun
                    | ToolGrantUseRefusal::SubjectEnded,
                ..
            } => return Ok(Err(ToolGrantRefusal::Required)),
            _ => {}
        }
    }
    Err(ToolGrantServiceError::Machine {
        detail: format!(
            "grant {} answered a use with neither admission nor refusal",
            row.record.grant_id
        ),
    })
}

/// Which refusal explains a refused call when several grants cover its
/// name: an expired grant, then a revoked one, then an unavailable read;
/// with none of them the call needs a grant. A grant that ended with its
/// subject explains nothing (it answers `Required`).
fn refusal_rank(refusal: &ToolGrantRefusal) -> u8 {
    match refusal {
        ToolGrantRefusal::Expired { .. } => 3,
        ToolGrantRefusal::Revoked { .. } => 2,
        ToolGrantRefusal::Unavailable { .. } => 1,
        ToolGrantRefusal::Required => 0,
    }
}

fn unavailable(error: &ToolGrantServiceError) -> ToolGrantRefusal {
    ToolGrantRefusal::Unavailable {
        detail: error.to_string(),
    }
}

/// The row a list reports for a grant whose scope the store quarantined:
/// its subject and target are unknown, so every subject's list reports it,
/// among the rows that admit nothing.
fn quarantined_row(grant: &QuarantinedToolGrant) -> UnreadableToolGrant {
    UnreadableToolGrant {
        grant_id: grant
            .grant_id
            .clone()
            .unwrap_or_else(|| grant.refusal.scope.clone()),
        detail: format!(
            "the store quarantined the grant's scope, so its subject and target are unknown: {}",
            grant.refusal
        ),
    }
}

/// The refusal of a call no known live grant admits while the store holds
/// grants it quarantined: their targets are unknown, so any of them may
/// have admitted it. Ranked as an unavailable read, below an expired or a
/// revoked covering grant.
fn quarantined_refusal(quarantined: &[QuarantinedToolGrant]) -> ToolGrantRefusal {
    let grants: Vec<String> = quarantined
        .iter()
        .map(|grant| {
            let id = grant.grant_id.as_deref().unwrap_or(&grant.refusal.scope);
            format!("{id}: {}", grant.refusal)
        })
        .collect();
    ToolGrantRefusal::Unavailable {
        detail: format!(
            "tool grants the store quarantined may cover this call, and their rows cannot be \
             read until each scope is repaired in the store and the realm is reopened ({})",
            grants.join("; ")
        ),
    }
}

/// A served session's model-request boundary, adjudicated.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct BoundaryAdjudication {
    /// The gated names a live grant opens now.
    pub(crate) open: ToolNameSet,
    /// Per subject, the earliest deadline of the grants of it that opened
    /// them: when the subject's deadline driver looks again.
    pub(crate) next_deadlines: BTreeMap<ToolGrantSubjectKey, u64>,
}

/// A subject's grants, settled at one clock reading.
pub(crate) struct SettledGrants {
    pub(crate) grants: Vec<StoredToolGrant>,
    /// The rows of the subject this binary cannot read.
    pub(crate) unreadable: Vec<UnreadableToolGrant>,
    /// The earliest deadline of the grants still live at the reading: when
    /// the deadline driver looks again. An ended grant arms nothing.
    pub(crate) next_deadline_ms: Option<u64>,
}

/// A stored grant row this binary cannot read: written by a newer binary, or
/// damaged. It admits nothing and blocks nothing: every other grant of its
/// subject is adjudicated as before, a list reports it, and a revoke of it
/// is refused with [`ToolGrantServiceError::CorruptRow`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnreadableToolGrant {
    /// The grant id the row is stored under.
    pub grant_id: String,
    /// Why the row could not be read.
    pub detail: String,
}

/// A subject's grants as a list answers them: every readable grant, settled
/// at one clock reading, and every row this binary cannot read.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ToolGrantListing {
    pub grants: Vec<StoredToolGrant>,
    pub unreadable: Vec<UnreadableToolGrant>,
}

/// The rows filed under some subjects: the readable ones, and the ones this
/// binary cannot read, and the grants the store quarantined, whose subject
/// is unknown.
struct SubjectRows {
    readable: Vec<ReadRow>,
    unreadable: Vec<UnreadableToolGrant>,
    quarantined: Vec<QuarantinedToolGrant>,
}

impl SubjectRows {
    /// Log the rows this binary cannot read and the grants the store
    /// quarantined: they admit nothing.
    fn warn_unreadable(&self, adjudication: &'static str) {
        for row in &self.unreadable {
            tracing::warn!(
                grant_id = %row.grant_id,
                detail = %row.detail,
                adjudication,
                "an unreadable tool grant row admits nothing"
            );
        }
        for grant in &self.quarantined {
            tracing::warn!(
                grant_id = ?grant.grant_id,
                refusal = %grant.refusal,
                adjudication,
                "a tool grant whose scope the store quarantined admits nothing"
            );
        }
    }
}

/// Scoped tool grants over a [`RuntimeStore`]. See the module docs.
pub struct ToolGrantService {
    store: Arc<dyn RuntimeStore>,
    clock: StdRwLock<Arc<dyn ToolGrantClock>>,
    policy: StdRwLock<ToolGrantPolicy>,
    /// What the runtime takes its agents' grant requests with, while it
    /// takes them.
    request_host: StdRwLock<Option<ToolGrantRequestHost>>,
}

impl std::fmt::Debug for ToolGrantService {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ToolGrantService")
            .field("policy", &self.policy())
            .finish_non_exhaustive()
    }
}

impl ToolGrantService {
    /// The grant service over `store`, on the host clock and the default
    /// policy, taking no grant requests.
    #[must_use]
    pub fn new(store: Arc<dyn RuntimeStore>) -> Self {
        Self {
            store,
            clock: StdRwLock::new(Arc::new(HostToolGrantClock)),
            policy: StdRwLock::new(ToolGrantPolicy::default()),
            request_host: StdRwLock::new(None),
        }
    }

    /// Take the agents' grant requests through `host` (`None`: take none).
    pub fn set_request_host(&self, host: Option<ToolGrantRequestHost>) {
        *self
            .request_host
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = host;
    }

    /// What the agents' grant requests are held with, while the runtime
    /// takes them.
    #[must_use]
    pub fn request_host(&self) -> Option<ToolGrantRequestHost> {
        self.request_host
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    /// Read `clock` instead of the host clock.
    pub fn set_clock(&self, clock: Arc<dyn ToolGrantClock>) {
        *self
            .clock
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = clock;
    }

    /// Issue grants under `policy`.
    pub fn set_policy(&self, policy: ToolGrantPolicy) {
        *self
            .policy
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = policy;
    }

    /// The policy grants are issued under.
    #[must_use]
    pub fn policy(&self) -> ToolGrantPolicy {
        *self
            .policy
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// One clock reading, in UNIX ms.
    pub(crate) fn now_ms(&self) -> Result<u64, ToolGrantServiceError> {
        self.clock
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .now_ms()
            .map_err(|_| ToolGrantServiceError::Clock)
    }

    /// Issue one grant.
    ///
    /// The service writes the grant row and consults no mob roster: for a
    /// mob member identity subject, issue the grant through
    /// `meerkat_mob::MobHandle::grant_member_tool`, which decides it against
    /// the mob's live roster as it commits.
    ///
    /// # Errors
    /// [`ToolGrantServiceError::InvalidWindow`] for a window that is past,
    /// empty or longer than the policy's maximum lifetime,
    /// [`ToolGrantServiceError::EmptyTarget`] for a target with no name, and
    /// store and clock failures.
    pub async fn grant(
        &self,
        request: ToolGrantRequest,
    ) -> Result<StoredToolGrant, ToolGrantServiceError> {
        if request.target.is_empty() || request.target.names().any(|name| name.as_str().is_empty())
        {
            return Err(ToolGrantServiceError::EmptyTarget);
        }
        let now_ms = self.now_ms()?;
        self.issue(request, ToolGrantId::mint(), None, now_ms).await
    }

    /// The grant issued for this exact request, as it stands. Another
    /// request with the same decision ID is not a matching issuance.
    ///
    /// # Errors
    /// Store failures and [unverifiable approvals](StoredToolGrant::issued_for).
    pub async fn issued_for(
        &self,
        decision: &StoredDecision,
    ) -> Result<Option<StoredToolGrant>, ToolGrantServiceError> {
        let grant_id = ToolGrantId::approved(&decision.decision_id).to_string();
        let Some(bytes) = self.store.load_tool_grant(&grant_id).await? else {
            return Ok(None);
        };
        let row = StoredToolGrant::decode(&grant_id, &bytes)?;
        Ok(row.issued_for(decision)?.then_some(row))
    }

    /// Issue the grant the approved `tool_grant.issue` decision `decision`
    /// holds (`body`), at the clock reading `now_ms`: under the id the
    /// decision derives, issuer [`ToolGrantIssuer::Approval`] with the
    /// decision's id, for `[now_ms, now_ms + duration)`, scoped as the
    /// request asked. The grant the decision already issued is answered as it
    /// stands, so a replayed execution meets it.
    ///
    /// # Errors
    /// As [`Self::grant`]; [`ToolGrantServiceError::Conflict`] when another
    /// grant holds the id the decision derives.
    pub(super) async fn issue_approved_at(
        &self,
        decision: &StoredDecision,
        body: &ToolGrantIssueBody,
        now_ms: u64,
    ) -> Result<StoredToolGrant, ToolGrantServiceError> {
        if body.target.names().next().is_none()
            || body.target.names().any(|name| name.as_str().is_empty())
        {
            return Err(ToolGrantServiceError::EmptyTarget);
        }
        let decision_id = &decision.decision_id;
        let grant_id = ToolGrantId::approved(decision_id);
        let request = ToolGrantRequest {
            subject: body.subject.clone(),
            target: body.target.clone(),
            issuer: ToolGrantIssuer::Approval {
                approval_id: decision_id.to_string(),
            },
            reason: body.reason.clone(),
            window: ToolGrantWindow::For(Duration::from_millis(body.duration_ms)),
            run_scope: body.run_scope.clone(),
        };
        match self
            .issue(
                request,
                grant_id.clone(),
                Some(decision.descriptor.request_digest.clone()),
                now_ms,
            )
            .await
        {
            Err(ToolGrantServiceError::Conflict { .. }) => {
                self.issued_for(decision)
                    .await?
                    .ok_or(ToolGrantServiceError::Conflict {
                        grant_id: grant_id.to_string(),
                    })
            }
            issued => issued,
        }
    }

    /// Issue `request` as the grant `grant_id`, at the clock reading
    /// `now_ms`: the machine's `Issue`, then one store write of the row and
    /// its `granted` audit row. A row already stored under the id is a
    /// [`ToolGrantServiceError::Conflict`].
    async fn issue(
        &self,
        request: ToolGrantRequest,
        grant_id: ToolGrantId,
        approval_request_digest: Option<Sha256Digest>,
        now_ms: u64,
    ) -> Result<StoredToolGrant, ToolGrantServiceError> {
        let expires_at_ms = match request.window {
            ToolGrantWindow::For(lifetime) => {
                now_ms.saturating_add(u64::try_from(lifetime.as_millis()).unwrap_or(u64::MAX))
            }
            ToolGrantWindow::Until { expires_at_ms } => expires_at_ms,
        };
        let max_lifetime_ms = self.policy().max_lifetime_ms();
        let mut authority = ToolGrantLifecycleMachineAuthority::new();
        let effects = ToolGrantLifecycleMachineMutator::apply(
            &mut authority,
            ToolGrantLifecycleInput::Issue {
                grant_id: grant_id.to_string(),
                now_ms,
                expires_at_ms,
                max_lifetime_ms,
                run_scope: request.run_scope.as_ref().map(run_key),
            },
        )
        .map_err(|error| ToolGrantServiceError::Machine {
            detail: error.to_string(),
        })?
        .into_effects();
        let mut issued = false;
        for effect in &effects {
            match effect {
                ToolGrantLifecycleEffect::Issued { .. } => issued = true,
                ToolGrantLifecycleEffect::IssueRefused { .. } => {
                    return Err(ToolGrantServiceError::InvalidWindow {
                        now_ms,
                        expires_at_ms,
                        max_lifetime_ms,
                    });
                }
                _ => {}
            }
        }
        if !issued {
            return Err(ToolGrantServiceError::Machine {
                detail: format!("grant {grant_id} was neither issued nor refused"),
            });
        }
        let record = ToolGrantRecord {
            grant_id: grant_id.clone(),
            subject: request.subject,
            target: request.target,
            issuer: request.issuer,
            reason: request.reason,
        };
        let row = StoredToolGrant::projected(record, approval_request_digest, authority.state())?;
        let granted = ToolGrantAuditRow {
            at_ms: now_ms,
            event: ToolGrantAuditEvent::Granted {
                grant_id: grant_id.clone(),
                target: row.record.target.clone(),
                issuer: row.record.issuer.clone(),
                reason: row.record.reason.clone(),
                expires_at_ms: row.expires_at_ms,
                run_scope: row.run_scope.clone(),
            },
        }
        .encode()
        .map_err(|error| ToolGrantServiceError::CorruptRow {
            grant_id: grant_id.to_string(),
            detail: error.to_string(),
        })?;
        let subject_key = row.record.subject.key();
        let inserted = self
            .store
            .put_tool_grant_if_absent(
                &grant_id.to_string(),
                subject_key.as_str(),
                &row.encode()?,
                &[granted],
            )
            .await?;
        if !inserted {
            return Err(ToolGrantServiceError::Conflict {
                grant_id: grant_id.to_string(),
            });
        }
        Ok(row)
    }

    /// Revoke one grant. A revoke at or after the deadline records the
    /// expiry the grant reached instead, and a grant that already ended is
    /// answered as it stands. The answer says whether this revoke changed
    /// the grant: its input's effects ended it (`Revoked`, or `Expired` for a
    /// revoke at or after the deadline).
    ///
    /// # Errors
    /// [`ToolGrantServiceError::NotFound`], [`ToolGrantServiceError::CorruptRow`]
    /// for a row this binary cannot read, and store and clock failures.
    pub async fn revoke(
        &self,
        grant_id: &ToolGrantId,
        revocation: ToolGrantRevocation,
    ) -> Result<RevokedToolGrant, ToolGrantServiceError> {
        let store = self.store.as_ref();
        let read = load_row(store, &grant_id.to_string()).await?;
        let now_ms = self.now_ms()?;
        let (grant, effects) = apply_and_commit(
            store,
            read,
            &|| ToolGrantLifecycleInput::Revoke { now_ms },
            AuditContext::Revocation(&revocation),
        )
        .await?;
        let changed = effects.iter().any(|effect| {
            matches!(
                effect,
                ToolGrantLifecycleEffect::Revoked { .. } | ToolGrantLifecycleEffect::Expired { .. }
            )
        });
        Ok(RevokedToolGrant { grant, changed })
    }

    /// End every live grant of `subject` with it: its owner ended the subject
    /// (a mob member identity whose identity ended, or a session that
    /// identity held). Each grant ends through the machine's
    /// `EndWithSubject`: revoked, its end reason `SubjectEnded`, so it
    /// explains no later refusal; a grant at or after its deadline records
    /// the expiry it reached instead, and a grant that already ended is left
    /// as it stands. A row this binary cannot read admits nothing and is left
    /// as it is, logged. A store without the grant domain holds no grant, so
    /// there it ends none. Answers how many grants this call ended.
    ///
    /// # Errors
    /// Store, clock and conflict failures; a grant the call did not reach
    /// stays live, so the caller retries the whole end.
    pub async fn revoke_subject(
        &self,
        subject: &ToolGrantSubjectKey,
        revocation: ToolGrantRevocation,
    ) -> Result<usize, ToolGrantServiceError> {
        let store = self.store.as_ref();
        let rows = match subject_rows(store, std::slice::from_ref(subject)).await {
            Ok(rows) => rows,
            Err(ToolGrantServiceError::Store(RuntimeStoreError::Unsupported(_))) => return Ok(0),
            Err(error) => return Err(error),
        };
        rows.warn_unreadable("revoke_subject");
        let mut ended = 0;
        for read in rows.readable {
            if read.row.status != ToolGrantStatus::Active {
                continue;
            }
            let now_ms = self.now_ms()?;
            let effects = match apply_and_commit(
                store,
                read,
                &|| ToolGrantLifecycleInput::EndWithSubject { now_ms },
                AuditContext::Revocation(&revocation),
            )
            .await
            {
                Ok((_, effects)) => effects,
                // A row whose machine refuses to rebuild admits nothing.
                Err(ToolGrantServiceError::CorruptRow { grant_id, detail }) => {
                    tracing::warn!(
                        %grant_id,
                        %detail,
                        adjudication = "revoke_subject",
                        "an unreadable tool grant row admits nothing"
                    );
                    continue;
                }
                Err(error) => return Err(error),
            };
            if effects.iter().any(|effect| {
                matches!(
                    effect,
                    ToolGrantLifecycleEffect::Revoked { .. }
                        | ToolGrantLifecycleEffect::Expired { .. }
                )
            }) {
                ended += 1;
            }
        }
        Ok(ended)
    }

    /// One grant as its row stands, read without settling it.
    ///
    /// # Errors
    /// [`ToolGrantServiceError::NotFound`], [`ToolGrantServiceError::CorruptRow`]
    /// for a row this binary cannot read, and store failures.
    pub async fn load(
        &self,
        grant_id: &ToolGrantId,
    ) -> Result<StoredToolGrant, ToolGrantServiceError> {
        Ok(load_row(self.store.as_ref(), &grant_id.to_string())
            .await?
            .row)
    }

    /// Every grant of `subject`, each due one settled as expired first, and
    /// every row of the subject this binary cannot read, with every grant
    /// whose scope the store quarantined (its subject is unknown, so every
    /// subject's list reports it there).
    ///
    /// # Errors
    /// Store and clock failures.
    pub async fn list(
        &self,
        subject: &ToolGrantSubject,
    ) -> Result<ToolGrantListing, ToolGrantServiceError> {
        let settled = self
            .settle(&subject.key(), ToolGrantExpiryDriver::Read)
            .await?;
        Ok(ToolGrantListing {
            grants: settled.grants,
            unreadable: settled.unreadable,
        })
    }

    /// At most `limit` of `subject`'s audit rows, after `after` when given,
    /// in sequence order. Each due grant of the subject is settled as
    /// expired first, so the log records its expiry. A row this binary
    /// cannot read (written by a newer binary, or damaged) is reported in
    /// the page's `unreadable` and logged, and the rest of the page is
    /// served.
    ///
    /// # Errors
    /// Store and clock failures.
    pub async fn audit(
        &self,
        subject: &ToolGrantSubject,
        after: Option<u64>,
        limit: usize,
    ) -> Result<ToolGrantAuditPage, ToolGrantServiceError> {
        let key = subject.key();
        self.settle(&key, ToolGrantExpiryDriver::Read).await?;
        let mut page = ToolGrantAuditPage::default();
        for (sequence, bytes) in self
            .store
            .read_tool_grant_audit(key.as_str(), after, limit)
            .await?
        {
            match ToolGrantAuditRow::decode(&bytes) {
                Ok(row) => page.rows.push(ToolGrantAuditRecord { sequence, row }),
                Err(error) => {
                    tracing::warn!(
                        subject = %key,
                        sequence,
                        %error,
                        "an unreadable tool grant audit row is reported, not served"
                    );
                    page.unreadable.push(UnreadableToolGrantAuditRow {
                        sequence,
                        detail: error.to_string(),
                    });
                }
            }
        }
        Ok(page)
    }

    /// Settle `subject_key`'s due grants as expired, observed by `driver`,
    /// and answer every readable grant with the next deadline of the grants
    /// still live. A grant is live when its own `AdmitUse` at the reading
    /// (of its own run, for a run-scoped grant) admits: an ended grant arms
    /// no deadline.
    pub(crate) async fn settle(
        &self,
        subject_key: &ToolGrantSubjectKey,
        driver: ToolGrantExpiryDriver,
    ) -> Result<SettledGrants, ToolGrantServiceError> {
        let store = self.store.as_ref();
        let rows = subject_rows(store, std::slice::from_ref(subject_key)).await?;
        rows.warn_unreadable("settle");
        let now_ms = self.now_ms()?;
        let mut grants = Vec::with_capacity(rows.readable.len());
        let mut unreadable = rows.unreadable;
        unreadable.extend(rows.quarantined.iter().map(quarantined_row));
        let mut next_deadline_ms: Option<u64> = None;
        for read in rows.readable {
            let (row, _) = match apply_and_commit(
                store,
                read,
                &|| ToolGrantLifecycleInput::Expire { now_ms },
                AuditContext::Observed(driver),
            )
            .await
            {
                Ok(applied) => applied,
                // A row whose machine refuses to rebuild is reported, not
                // settled.
                Err(ToolGrantServiceError::CorruptRow { grant_id, detail }) => {
                    tracing::warn!(
                        %grant_id,
                        %detail,
                        adjudication = "settle",
                        "an unreadable tool grant row admits nothing"
                    );
                    unreadable.push(UnreadableToolGrant { grant_id, detail });
                    continue;
                }
                Err(error) => return Err(error),
            };
            let own_use = ToolGrantLifecycleInput::AdmitUse {
                now_ms,
                run_id: row.run_scope.as_ref().map(run_key),
            };
            let live = matches!(
                apply(&row, own_use).and_then(|applied| use_verdict(&row, &applied.effects)),
                Ok(Ok(()))
            );
            if live {
                next_deadline_ms = Some(
                    next_deadline_ms.map_or(row.expires_at_ms, |next| next.min(row.expires_at_ms)),
                );
            }
            grants.push(row);
        }
        Ok(SettledGrants {
            grants,
            unreadable,
            next_deadline_ms,
        })
    }

    /// Keep issuance excluded while an exact, installed server is staged
    /// for removal. Settle expiry first through the normal machine and audit
    /// path, then require a terminal state for every matching row at the
    /// fenced cut. A new or run-scoped active grant is a refusal too.
    pub(crate) async fn hold_ungranted_mcp_server(
        &self,
        subjects: &[ToolGrantSubjectKey],
        server: &str,
        exposed: &BTreeSet<meerkat_core::types::ToolName>,
    ) -> Result<Box<dyn Send>, meerkat_core::mcp_attachment::McpAttachmentRefusal> {
        use meerkat_core::mcp_attachment::McpAttachmentRefusal::{Denied, Unavailable};
        let mut keys = Vec::new();
        for subject in subjects {
            self.settle(subject, ToolGrantExpiryDriver::Read)
                .await
                .map_err(|_| Unavailable)?;
            keys.push(subject.as_str().to_owned());
        }
        let cut = self
            .store
            .fence_tool_grants(&keys)
            .await
            .map_err(|_| Unavailable)?;
        if keys.is_empty() || !self.store.quarantined_tool_grants().is_empty() {
            return Err(Unavailable);
        }
        for key in keys {
            for (id, bytes) in cut.rows.get(&key).ok_or(Unavailable)? {
                let row = StoredToolGrant::decode(id, bytes).map_err(|_| Unavailable)?;
                if row.record.subject.key().as_str() != key {
                    return Err(Unavailable);
                }
                let authority = row.authority().map_err(|_| Unavailable)?;
                // A server grant still names the server when its subset
                // happens not to be routed. Tool and family grants follow
                // the exposed name, as at dispatch, even across sources.
                let target = &row.record.target;
                if authority.state().lifecycle_phase == ToolGrantPhase::Active
                    && (target.mcp_server() == Some(server)
                        || exposed
                            .iter()
                            .any(|name| target.covers(name.as_str(), Some(server))))
                {
                    return Err(Denied);
                }
            }
        }
        Ok(cut.guard)
    }

    /// A model-request boundary of the run `run_id`: the gated names of
    /// `view` a live grant of `subjects` opens at this moment (a name or
    /// family target's gated names, and a server target's gated names its
    /// server provides now). A grant the boundary finds past its deadline is
    /// settled as expired, and a grant scoped to an earlier run is settled as
    /// ended with it; a row this binary cannot read opens nothing.
    ///
    /// # Errors
    /// `Unavailable` when the grants cannot be read or settled: the gate
    /// stays closed.
    pub(super) async fn adjudicate_boundary(
        &self,
        subjects: &[ToolGrantSubjectKey],
        view: &GatedToolView,
        run_id: Option<&RunId>,
        authority: Option<&HandleDslAuthority>,
    ) -> Result<BoundaryAdjudication, ToolGrantRefusal> {
        let store = self.store.as_ref();
        let rows = subject_rows(store, subjects)
            .await
            .map_err(|error| unavailable(&error))?;
        rows.warn_unreadable("boundary");
        let now_ms = self.now_ms().map_err(|error| unavailable(&error))?;
        let check = || check_run(authority, run_id, false);
        let mut adjudication = BoundaryAdjudication::default();
        for read in rows.readable {
            let covered = view.covered_by(&read.row.record.target);
            if covered.is_empty() {
                continue;
            }
            let (row, effects) = match apply_and_commit_checked(
                store,
                read,
                &|| {
                    check()?;
                    Ok(ToolGrantLifecycleInput::AdmitUse {
                        now_ms,
                        run_id: run_id.map(run_key),
                    })
                },
                AuditContext::Observed(ToolGrantExpiryDriver::Boundary),
            )
            .await
            {
                Ok(applied) => applied,
                // A row whose machine refuses to rebuild opens nothing.
                Err(ToolGrantServiceError::CorruptRow { grant_id, detail }) => {
                    tracing::warn!(
                        %grant_id,
                        %detail,
                        adjudication = "boundary",
                        "an unreadable tool grant row admits nothing"
                    );
                    continue;
                }
                Err(error) => return Err(unavailable(&error)),
            };
            if use_verdict(&row, &effects)
                .map_err(|error| unavailable(&error))?
                .is_ok()
            {
                for name in covered {
                    adjudication.open.insert(name);
                }
                adjudication
                    .next_deadlines
                    .entry(row.record.subject.key())
                    .and_modify(|next| *next = (*next).min(row.expires_at_ms))
                    .or_insert(row.expires_at_ms);
            }
        }
        check().map_err(|error| unavailable(&error))?;
        Ok(adjudication)
    }

    #[cfg(test)]
    pub(crate) async fn admit_call(
        &self,
        subjects: &[ToolGrantSubjectKey],
        call: ToolGrantCall<'_>,
    ) -> Result<(), ToolGrantRefusal> {
        self.admit_dispatch(subjects, ToolGrantDispatch::single(call), None)
            .await
            .map_err(|error| error.refusal)
    }

    /// The admission point for the whole dispatch. Every target needs a
    /// covering generated UseAdmitted from the same rows, run and clock.
    /// Only refusal can await after that clock reading.
    pub(super) async fn admit_dispatch(
        &self,
        subjects: &[ToolGrantSubjectKey],
        dispatch: ToolGrantDispatch<'_>,
        authority: Option<&HandleDslAuthority>,
    ) -> Result<(), ToolGrantDispatchRefusal> {
        let store = self.store.as_ref();
        let rows = read_subject_rows(store, subjects, GrantRead::Dispatch).await;
        let now = self.now_ms();
        let at_ms = now.as_ref().copied().unwrap_or_default();
        let check = || check_run(authority, dispatch.first().run_id, true);
        // The run may have been cancelled or replaced during the store
        // reads. No success path awaits after this witness.
        let (rows, now_ms) = match rows.and_then(|rows| {
            let now = now?;
            check()?;
            Ok((rows, now))
        }) {
            Ok(observation) => observation,
            Err(error) => {
                let refusal = unavailable(&error);
                let call = dispatch.first();
                self.record_refusal(subjects.first(), call, &refusal, at_ms)
                    .await;
                return Err(call.refused(refusal));
            }
        };
        rows.warn_unreadable("dispatch");
        let run_id = dispatch.first().run_id.map(run_key);
        let call_use = || ToolGrantLifecycleInput::AdmitUse {
            now_ms,
            run_id: run_id.clone(),
        };
        'targets: for call in dispatch.targets() {
            let mut observed_ends = Vec::new();
            let mut refusal = if rows.quarantined.is_empty() {
                ToolGrantRefusal::Required
            } else {
                quarantined_refusal(&rows.quarantined)
            };
            let mut refusal_subject = subjects.first().cloned();
            for read in &rows.readable {
                if !read.row.record.target.covers(call.name, call.server) {
                    continue;
                }
                let verdict = apply(&read.row, call_use()).and_then(|applied| {
                    use_verdict(&read.row, &applied.effects)
                        .map(|verdict| (verdict, applied.next.is_some()))
                });
                let (found, observed_end) = match verdict {
                    Ok((Ok(()), _)) => continue 'targets,
                    Ok((Err(found), observed_end)) => (found, observed_end),
                    Err(error) => (unavailable(&error), false),
                };
                if refusal_rank(&found) > refusal_rank(&refusal) {
                    refusal = found;
                    refusal_subject = Some(read.row.record.subject.key());
                }
                if observed_end {
                    observed_ends.push(read);
                }
            }
            // The first uncovered requirement explains the entire refusal.
            // Settle its observed lifecycle effects and audit this call once.
            for read in observed_ends {
                if let Err(error) = apply_and_commit_checked(
                    store,
                    read.clone(),
                    &|| {
                        check()?;
                        Ok(call_use())
                    },
                    AuditContext::Observed(ToolGrantExpiryDriver::Dispatch),
                )
                .await
                {
                    tracing::warn!(
                        grant_id = %read.grant_id,
                        %error,
                        "a gated dispatch could not record the end of a tool grant"
                    );
                }
            }
            self.record_refusal(refusal_subject.as_ref(), call, &refusal, now_ms)
                .await;
            return Err(call.refused(refusal));
        }
        Ok(())
    }

    /// The run `run_id` of the subjects' session ended, as `driver` observed
    /// it: end every grant of `subjects` scoped to that run. A grant bounded
    /// by its window only, a grant of another run and an ended grant are
    /// left as they are; a grant whose deadline already passed records its
    /// expiry instead. A row this binary cannot read is logged and left.
    ///
    /// # Errors
    /// Store and clock failures, and a row another writer kept changing.
    pub async fn end_run(
        &self,
        subjects: &[ToolGrantSubjectKey],
        run_id: &RunId,
        driver: ToolGrantExpiryDriver,
    ) -> Result<(), ToolGrantServiceError> {
        let clock = Arc::clone(
            &*self
                .clock
                .read()
                .unwrap_or_else(std::sync::PoisonError::into_inner),
        );
        end_run_over(
            self.store.as_ref(),
            clock.as_ref(),
            subjects,
            run_id,
            driver,
        )
        .await
    }

    /// Which of the MCP servers `servers` a live server grant of `subjects`
    /// covers at this moment, with or without a `tools` subset: a build
    /// attaches a gated server only while one does. Each covering grant is
    /// adjudicated as a boundary does (`AdmitUse`), outside any run: a build
    /// belongs to no run, so a grant scoped to a run covers no server here
    /// (its use outside its run is refused, and the grant stays as it is).
    /// One found past its deadline is settled as expired by the build. A row
    /// this binary cannot read covers nothing.
    ///
    /// # Errors
    /// `Unavailable` when the grants cannot be read or settled: the build
    /// attaches no gated server.
    pub(crate) async fn granted_servers(
        &self,
        subjects: &[ToolGrantSubjectKey],
        servers: &BTreeSet<String>,
    ) -> Result<BTreeSet<String>, ToolGrantRefusal> {
        let mut granted = BTreeSet::new();
        if servers.is_empty() {
            return Ok(granted);
        }
        let store = self.store.as_ref();
        let rows = subject_rows(store, subjects)
            .await
            .map_err(|error| unavailable(&error))?;
        rows.warn_unreadable("build");
        let now_ms = self.now_ms().map_err(|error| unavailable(&error))?;
        for read in rows.readable {
            let Some(server) = read
                .row
                .record
                .target
                .mcp_server()
                .filter(|server| servers.contains(*server) && !granted.contains(*server))
                .map(str::to_owned)
            else {
                continue;
            };
            let (row, effects) = match apply_and_commit(
                store,
                read,
                &|| ToolGrantLifecycleInput::AdmitUse {
                    now_ms,
                    run_id: None,
                },
                AuditContext::Observed(ToolGrantExpiryDriver::Build),
            )
            .await
            {
                Ok(applied) => applied,
                // A row whose machine refuses to rebuild covers nothing.
                Err(ToolGrantServiceError::CorruptRow { grant_id, detail }) => {
                    tracing::warn!(
                        %grant_id,
                        %detail,
                        adjudication = "build",
                        "an unreadable tool grant row admits nothing"
                    );
                    continue;
                }
                Err(error) => return Err(unavailable(&error)),
            };
            if use_verdict(&row, &effects)
                .map_err(|error| unavailable(&error))?
                .is_ok()
            {
                granted.insert(server);
            }
        }
        Ok(granted)
    }

    /// Append a `refused` row for `call` to `subject`'s log. Best effort.
    async fn record_refusal(
        &self,
        subject: Option<&ToolGrantSubjectKey>,
        call: ToolGrantCall<'_>,
        refusal: &ToolGrantRefusal,
        at_ms: u64,
    ) {
        let Some(subject) = subject else {
            return;
        };
        let grant_id = match refusal {
            ToolGrantRefusal::Expired { grant_id, .. } | ToolGrantRefusal::Revoked { grant_id } => {
                Some(grant_id.clone())
            }
            _ => None,
        };
        let row = ToolGrantAuditRow {
            at_ms,
            event: ToolGrantAuditEvent::Refused {
                tool: meerkat_core::types::ToolName::from(call.name),
                reason: ToolGrantRefusalKind::of(refusal),
                grant_id,
                call_id: call.call_id.to_string(),
                run_id: call.run_id.map(ToString::to_string),
            },
        };
        let appended = match row.encode() {
            Ok(bytes) => self
                .store
                .append_tool_grant_audit(subject.as_str(), &[bytes])
                .await
                .map_err(|error| error.to_string()),
            Err(error) => Err(error.to_string()),
        };
        if let Err(error) = appended {
            tracing::warn!(
                tool = call.name,
                %error,
                "a refused gated call's audit row could not be appended"
            );
        }
    }
}

/// End every grant of `subjects` in `store` scoped to the run `run_id`, at
/// one reading of `clock` taken after the rows are read; see
/// [`ToolGrantService::end_run`]. Durable-tail recovery calls it over the
/// store it recovers, for the run it closed.
pub(crate) async fn end_run_over(
    store: &dyn RuntimeStore,
    clock: &dyn ToolGrantClock,
    subjects: &[ToolGrantSubjectKey],
    run_id: &RunId,
    driver: ToolGrantExpiryDriver,
) -> Result<(), ToolGrantServiceError> {
    let rows = subject_rows(store, subjects).await?;
    rows.warn_unreadable("run end");
    let now_ms = clock.now_ms().map_err(|_| ToolGrantServiceError::Clock)?;
    let run_id = run_key(run_id);
    for read in rows.readable {
        match apply_and_commit(
            store,
            read,
            &|| ToolGrantLifecycleInput::EndRun {
                run_id: run_id.clone(),
                now_ms,
            },
            AuditContext::Observed(driver),
        )
        .await
        {
            Ok(_) => {}
            // A row whose machine refuses to rebuild ends nothing; it admits
            // nothing either.
            Err(ToolGrantServiceError::CorruptRow { grant_id, detail }) => {
                tracing::warn!(
                    %grant_id,
                    %detail,
                    adjudication = "run end",
                    "an unreadable tool grant row admits nothing"
                );
            }
            Err(error) => return Err(error),
        }
    }
    Ok(())
}

/// End the run-scoped grants of the run `run_id` of `session_id`, which
/// durable-tail recovery closed in `store` (it committed the run's tail as
/// interrupted or completed), at the host clock. Best effort: a failure is
/// logged, and the grants then admit no use of a later run either, whose
/// first use ends them.
pub(crate) async fn end_recovered_run(
    store: &dyn RuntimeStore,
    session_id: &meerkat_core::types::SessionId,
    run_id: &RunId,
) {
    let subject = ToolGrantSubject::session(session_id.clone()).key();
    if let Err(error) = end_run_over(
        store,
        &HostToolGrantClock,
        std::slice::from_ref(&subject),
        run_id,
        ToolGrantExpiryDriver::Recovery,
    )
    .await
    {
        // A store without tool grants has none to end.
        if matches!(
            error,
            ToolGrantServiceError::Store(RuntimeStoreError::Unsupported(_))
        ) {
            return;
        }
        tracing::warn!(
            %session_id,
            %run_id,
            %error,
            "recovery could not end the run-scoped tool grants of the run it closed"
        );
    }
}

async fn load_row(
    store: &dyn RuntimeStore,
    grant_id: &str,
) -> Result<ReadRow, ToolGrantServiceError> {
    let bytes =
        store
            .load_tool_grant(grant_id)
            .await?
            .ok_or_else(|| ToolGrantServiceError::NotFound {
                grant_id: grant_id.to_string(),
            })?;
    let row = StoredToolGrant::decode(grant_id, &bytes)?;
    Ok(ReadRow {
        grant_id: grant_id.to_string(),
        bytes,
        row,
    })
}

/// Every row filed under `subjects`: the readable ones, and the ones this
/// binary cannot decode, which admit nothing and block nothing; and the
/// grants the store quarantined, whose subject is unknown, so that every
/// subject's read carries them.
async fn subject_rows(
    store: &dyn RuntimeStore,
    subjects: &[ToolGrantSubjectKey],
) -> Result<SubjectRows, ToolGrantServiceError> {
    read_subject_rows(store, subjects, GrantRead::PerSubject).await
}

enum GrantRead {
    PerSubject,
    Dispatch,
}

async fn read_subject_rows(
    store: &dyn RuntimeStore,
    subjects: &[ToolGrantSubjectKey],
    mode: GrantRead,
) -> Result<SubjectRows, ToolGrantServiceError> {
    let mut rows = SubjectRows {
        readable: Vec::new(),
        unreadable: Vec::new(),
        quarantined: Vec::new(),
    };
    // A subject listing is atomic. For a member plus its session, bracket
    // the last listing with equal full-row versions of every earlier one.
    // Grant IDs are never reused or removed, and lifecycle changes are
    // irreversible, so equality proves they coexisted at the last read.
    let mut observations = Vec::with_capacity(subjects.len());
    for subject in subjects {
        observations.push((subject, store.list_tool_grants(subject.as_str()).await?));
    }
    if matches!(mode, GrantRead::Dispatch)
        && let Some((_, earlier)) = observations.split_last()
    {
        for (subject, before) in earlier {
            if store.list_tool_grants(subject.as_str()).await? != *before {
                return Err(RuntimeStoreError::ReadFailed(
                    "tool grants changed during joint dispatch observation".into(),
                )
                .into());
            }
        }
    }
    for (_subject, observation) in observations {
        for (grant_id, bytes) in observation {
            match StoredToolGrant::decode(&grant_id, &bytes) {
                Ok(row) => rows.readable.push(ReadRow {
                    grant_id,
                    bytes,
                    row,
                }),
                Err(error) => rows.unreadable.push(UnreadableToolGrant {
                    grant_id,
                    detail: error.to_string(),
                }),
            }
        }
    }
    rows.quarantined = store.quarantined_tool_grants();
    Ok(rows)
}

/// Apply one input to a row's rebuilt machine and commit what its effects
/// record: the row after an `Expired`, `Revoked` or `RunEnded` effect, with
/// that effect's audit row, in one store write. A CAS conflict (another
/// writer changed the row first) reloads the row and applies the input once
/// more; a second conflict is [`ToolGrantServiceError::Conflict`].
///
/// Returns the row as it now stands and the effects of the input as last
/// applied.
async fn apply_and_commit(
    store: &dyn RuntimeStore,
    read: ReadRow,
    input: &(dyn Fn() -> ToolGrantLifecycleInput + Send + Sync),
    context: AuditContext<'_>,
) -> Result<(StoredToolGrant, Vec<ToolGrantLifecycleEffect>), ToolGrantServiceError> {
    apply_and_commit_checked(store, read, &|| Ok(input()), context).await
}

/// Re-establish the session witness for each attempt, including after a
/// conflicting writer forced us to await a new grant row.
async fn apply_and_commit_checked(
    store: &dyn RuntimeStore,
    mut read: ReadRow,
    input: &(dyn Fn() -> Result<ToolGrantLifecycleInput, ToolGrantServiceError> + Send + Sync),
    context: AuditContext<'_>,
) -> Result<(StoredToolGrant, Vec<ToolGrantLifecycleEffect>), ToolGrantServiceError> {
    for attempt in 0..2 {
        let applied = apply(&read.row, input()?)?;
        let Some(next) = applied.next else {
            return Ok((read.row, applied.effects));
        };
        let audit = lifecycle_audit_rows(&read.row, &applied.effects, context)?;
        let subject_key = read.row.record.subject.key();
        if store
            .compare_and_put_tool_grant(
                &read.grant_id,
                subject_key.as_str(),
                &read.bytes,
                &next.encode()?,
                &audit,
            )
            .await?
        {
            return Ok((next, applied.effects));
        }
        if attempt == 0 {
            read = load_row(store, &read.grant_id).await?;
        }
    }
    Err(ToolGrantServiceError::Conflict {
        grant_id: read.grant_id,
    })
}
