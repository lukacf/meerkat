//! [`DurableDecisionService`]: the owner of durable decisions over a
//! [`DecisionStore`].
//!
//! The service holds no decision state. Each decision is one stored row: its
//! immutable descriptor, the state of its generated `DurableDecisionMachine`
//! and the records the service keeps beside it (presentations, the outcome
//! and its evidence, an execution refusal, the notice receipt). Every call
//! reads the row it needs, reads the host clock once (after its reads),
//! rebuilds the machine from the row (the machine's invariants refuse a torn
//! row) and applies one input. It decides only from the effects of that
//! input, and writes a changed row back with a compare-and-swap on the row's
//! revision. On a conflict it reloads the row and applies the input once
//! more; a second conflict is [`DecisionError::Conflict`].
//!
//! A row that cannot be decoded, or that is torn (its machine state, its
//! descriptor and its evidence do not agree), is unreadable for that
//! decision only: it is listed as unreadable and nothing executes it.
//!
//! A hold that opens a decision (the machine's `Held`) announces the row it
//! wrote to the owner's subscribers once the row is written
//! ([`DurableDecisionService::subscribe_openings`]); nothing else is
//! announced, and nothing reads an announcement back.

use std::fmt;
use std::sync::Arc;

use crate::tokio::sync::broadcast;

use meerkat_core::approval::consent::{ConsentEligibility, ConsentEligibilityAnswer};
use meerkat_core::approval::decision::{
    ApproverId, AttestedDecision, AttributedReview, ConsentProvenance, DECISION_PAGE_MAX,
    DECISION_PRESENTATIONS_MAX, DecisionCleanup, DecisionContractError, DecisionDescriptor,
    DecisionExecutorClaim, DecisionHoldRequest, DecisionId, DecisionKind, DecisionListFilter,
    DecisionMachineState, DecisionNotice, DecisionOperationId, DecisionOutcome, DecisionPage,
    DecisionPhase, DecisionPrincipalKey, DecisionReference, DecisionReviewVerdict, DecisionRow,
    DecisionStage, DecisionStore, PresentationAudience, PresentationRecord, Sha256Digest,
    StoredDecision, UnreadableDecision,
};
use meerkat_core::approval::{ApprovalConsentDeliveryState, ApprovalStoreError};
use serde::{Deserialize, Serialize};

use super::dsl::{
    DecisionDigest, DecisionParty, DurableDecisionCleanup, DurableDecisionEffect,
    DurableDecisionInput, DurableDecisionMachineAuthority, DurableDecisionMachineMutator,
    DurableDecisionMachineState, DurableDecisionNotice, DurableDecisionObservation,
    DurableDecisionPhase, DurableDecisionRefusal, DurableDecisionReviewVerdict,
    DurableDecisionStage,
};
use super::permit::DecisionExecutionPermit;
use super::{DecisionClock, DecisionWriteMode, SystemDecisionClock};

/// Why a decision refused an input. Each is the machine's typed refusal;
/// the input changed nothing, except [`Self::Expired`], which a touch at or
/// after the deadline answers with the expiry it recorded, and
/// [`Self::NotEligible`] from [`DurableDecisionService::authorize_execution`]
/// with no permit outstanding, which answers the end it recorded.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum DecisionRefusal {
    /// The hold's deadline is not after the hold's clock reading.
    InvalidWindow,
    /// The hold names the requester as its own reviewer.
    SelfReview,
    /// The decision is held with another binding.
    HoldConflict,
    /// The decision is no longer open: the first valid decision won.
    NotOpen,
    /// The deadline passed; the touch recorded the expiry.
    Expired,
    /// The presented digest is not the held subject digest.
    SubjectChanged,
    /// The presentation did not cover the whole held subject, none reached
    /// the deciding party, or it was shown at 0 (no reading of when).
    PresentationIncomplete,
    /// The presentation was shown to a party that does not decide now.
    WrongAudience,
    /// A human decision while the review stage is open.
    ReviewStage,
    /// A review verdict while the human stage is open.
    HumanStage,
    /// The decision carries no attested evidence.
    EvidenceRequired,
    /// The decider does not act for the approver id, or is not currently
    /// eligible. At an authorization: the host refused the party that
    /// decided, and with no permit outstanding the decision ended refused.
    NotEligible,
    /// The requester tried to decide its own request.
    SelfApproval,
    /// The verdict is not the named reviewer's.
    WrongReviewer,
    /// Only the requester or the host may withdraw.
    NotRequester,
    /// The decision is not approved.
    NotApproved,
    /// The execution names another operation or request.
    BindingMismatch,
    /// No execution permit is outstanding.
    NotAuthorized,
    /// The deadline passed while a permit is outstanding: the permit must be
    /// settled (executed, released or refused) first.
    SettlementOwed,
    /// No notice, cleanup or reply is owed, or the receipt or reply
    /// contradicts the settled one.
    NotOwed,
    /// The human decision was observed before the decision's first
    /// presentation to the approver.
    DecidedBeforePresentation,
}

impl DecisionRefusal {
    /// The refusal's stable token (`subject_changed`, ...).
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::InvalidWindow => "invalid_window",
            Self::SelfReview => "self_review",
            Self::HoldConflict => "hold_conflict",
            Self::NotOpen => "not_open",
            Self::Expired => "expired",
            Self::SubjectChanged => "subject_changed",
            Self::PresentationIncomplete => "presentation_incomplete",
            Self::WrongAudience => "wrong_audience",
            Self::ReviewStage => "review_stage",
            Self::HumanStage => "human_stage",
            Self::EvidenceRequired => "evidence_required",
            Self::NotEligible => "not_eligible",
            Self::SelfApproval => "self_approval",
            Self::WrongReviewer => "wrong_reviewer",
            Self::NotRequester => "not_requester",
            Self::NotApproved => "not_approved",
            Self::BindingMismatch => "binding_mismatch",
            Self::NotAuthorized => "not_authorized",
            Self::SettlementOwed => "settlement_owed",
            Self::NotOwed => "not_owed",
            Self::DecidedBeforePresentation => "decided_before_presentation",
        }
    }
}

impl From<DurableDecisionRefusal> for DecisionRefusal {
    fn from(refusal: DurableDecisionRefusal) -> Self {
        match refusal {
            DurableDecisionRefusal::InvalidWindow => Self::InvalidWindow,
            DurableDecisionRefusal::SelfReview => Self::SelfReview,
            DurableDecisionRefusal::HoldConflict => Self::HoldConflict,
            DurableDecisionRefusal::NotOpen => Self::NotOpen,
            DurableDecisionRefusal::Expired => Self::Expired,
            DurableDecisionRefusal::SubjectChanged => Self::SubjectChanged,
            DurableDecisionRefusal::PresentationIncomplete => Self::PresentationIncomplete,
            DurableDecisionRefusal::WrongAudience => Self::WrongAudience,
            DurableDecisionRefusal::ReviewStage => Self::ReviewStage,
            DurableDecisionRefusal::HumanStage => Self::HumanStage,
            DurableDecisionRefusal::EvidenceRequired => Self::EvidenceRequired,
            DurableDecisionRefusal::NotEligible => Self::NotEligible,
            DurableDecisionRefusal::SelfApproval => Self::SelfApproval,
            DurableDecisionRefusal::WrongReviewer => Self::WrongReviewer,
            DurableDecisionRefusal::NotRequester => Self::NotRequester,
            DurableDecisionRefusal::NotApproved => Self::NotApproved,
            DurableDecisionRefusal::BindingMismatch => Self::BindingMismatch,
            DurableDecisionRefusal::NotAuthorized => Self::NotAuthorized,
            DurableDecisionRefusal::SettlementOwed => Self::SettlementOwed,
            DurableDecisionRefusal::NotOwed => Self::NotOwed,
            DurableDecisionRefusal::DecidedBeforePresentation => Self::DecidedBeforePresentation,
        }
    }
}

/// A durable decision call failed.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum DecisionError {
    /// No decision has this id.
    #[error("decision {0} not found")]
    NotFound(DecisionId),
    /// The decision's row cannot be read: undecodable, or torn. Nothing
    /// executes it.
    #[error("decision {decision_id} is unreadable: {reason}")]
    Unreadable { decision_id: String, reason: String },
    /// The decision refused the input.
    #[error("decision {decision_id} refused the input: {}", .refusal.as_str())]
    Refused {
        decision_id: DecisionId,
        refusal: DecisionRefusal,
    },
    /// Another owner changed the decision twice while this call applied its
    /// input.
    #[error("decision {0} changed concurrently")]
    Conflict(DecisionId),
    /// The decision's write may have committed.
    #[error("the outcome of the write of decision {0} is unknown")]
    CommitUnknown(DecisionId),
    /// The owner serves a candidate launch, which writes no decision.
    #[error("a candidate launch writes no decision")]
    CandidateLaunch,
    /// The decision store cannot serve the call; nothing was written.
    #[error("the decision store is unavailable: {0}")]
    Unavailable(String),
    /// A value of the call is not valid.
    #[error("invalid decision request: {0}")]
    Invalid(#[from] DecisionContractError),
    /// A notice receipt must record an admission or a terminal failure.
    #[error("a notice receipt must be admitted or failed")]
    NotAReceipt,
    /// The host clock gave no time.
    #[error("the decision clock is unavailable")]
    Clock,
    /// The generated machine refused to resolve the input.
    #[error("decision machine failure: {0}")]
    Machine(String),
    /// The owner of the approver's eligibility cannot answer now (an owner
    /// change in progress): nothing was applied, and the call may be made
    /// again.
    #[error("the approver of decision {0} cannot be checked now")]
    Unsettled(DecisionId),
    /// Another executor holds the executor claim asked for: of the decision
    /// kind, or of the whole decision store.
    #[error("another executor holds the decision store or kind")]
    ExecutorHeld,
}

/// The execution refusal an approved decision records when the approver who
/// decided is no longer current at its execution: no permit was issued.
pub const APPROVER_NOT_CURRENT_REFUSAL: &str = "approver_not_current";

/// Who withdraws a decision. More withdrawers may be added.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum DecisionWithdrawer {
    /// The decision's requester.
    Requester(DecisionPrincipalKey),
    /// The host.
    Host,
}

/// One page of decisions, and the rows of the page this binary cannot read.
/// A listing ([`DurableDecisionService::list`]) projects each decision at
/// the clock reading of the read (a decision past its deadline reads as
/// expired; the projection is not recorded); the pages of work
/// ([`DurableDecisionService::owed`], [`DurableDecisionService::due`]) answer
/// each as stored. It may gain fields.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct DecisionListing {
    pub decisions: Vec<StoredDecision>,
    pub unreadable: Vec<UnreadableDecision>,
    /// The id to read the next page after, when there may be more rows.
    pub next_after: Option<String>,
}

#[derive(Clone)]
enum Backing {
    Store(Arc<dyn DecisionStore>),
    Unavailable(String),
}

/// How many openings a subscription may fall behind before it misses some.
pub(super) const DECISION_OPENINGS_CAPACITY: usize = 256;

/// What a subscription to the decisions an owner opens reads next
/// ([`DurableDecisionService::subscribe_openings`]). More variants may be
/// added.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub enum DecisionOpening {
    /// The owner opened this decision: the row its hold wrote.
    Opened(Arc<StoredDecision>),
    /// The subscription fell behind and missed this many openings. The
    /// subscriber lists the open decisions to catch up; an `rkat-rpc`
    /// connection whose operator decides decisions catches up so, presenting
    /// each open decision it acts for and has not presented yet.
    Missed { missed: u64 },
}

/// The decisions an owner opens from the subscription on
/// ([`DurableDecisionService::subscribe_openings`]).
pub struct DecisionOpenings {
    openings: broadcast::Receiver<Arc<StoredDecision>>,
}

impl fmt::Debug for DecisionOpenings {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DecisionOpenings").finish_non_exhaustive()
    }
}

impl DecisionOpenings {
    /// The next opening, waiting for one: a decision the owner opened, or
    /// how many openings the subscription missed when it fell behind.
    /// `None` once the owner and every clone of it are gone.
    pub async fn next(&mut self) -> Option<DecisionOpening> {
        match self.openings.recv().await {
            Ok(row) => Some(DecisionOpening::Opened(row)),
            Err(broadcast::error::RecvError::Lagged(missed)) => {
                Some(DecisionOpening::Missed { missed })
            }
            Err(broadcast::error::RecvError::Closed) => None,
        }
    }
}

/// The owner of durable decisions over one [`DecisionStore`].
///
/// Opened once per persistence, beside its approval issuer, and shared by
/// every surface of that persistence. Cloning shares the store, and the
/// subscribers of the decisions the owner opens.
///
/// A SQLite store opens a connection per call that never waits for another
/// writer: a call made while another one writes (an `rkat-rpc` connection
/// recording a presentation, for one) can answer
/// [`DecisionError::Unavailable`] with nothing written, and the caller makes
/// it again.
#[derive(Clone)]
pub struct DurableDecisionService {
    backing: Backing,
    clock: Arc<dyn DecisionClock>,
    mode: DecisionWriteMode,
    /// Where the decisions this owner (and every clone of it) opens are
    /// announced.
    openings: broadcast::Sender<Arc<StoredDecision>>,
}

impl fmt::Debug for DurableDecisionService {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DurableDecisionService")
            .field("available", &matches!(self.backing, Backing::Store(_)))
            .field("persistent", &self.is_persistent())
            .field("mode", &self.mode)
            .finish_non_exhaustive()
    }
}

/// The machine's party key of an approver id.
fn approver_party(approver_id: &ApproverId) -> DecisionParty {
    DecisionParty(format!("approver:{approver_id}"))
}

/// The machine's party key of a principal.
fn principal_party(key: &DecisionPrincipalKey) -> DecisionParty {
    DecisionParty(key.as_str().to_owned())
}

/// The machine's party key of the host, as a withdrawer.
fn host_party() -> DecisionParty {
    DecisionParty("host:".to_owned())
}

fn machine_digest(digest: &Sha256Digest) -> DecisionDigest {
    DecisionDigest(digest.as_str().to_owned())
}

fn audience_party(audience: &PresentationAudience) -> DecisionParty {
    match audience {
        PresentationAudience::Approver { approver_id } => approver_party(approver_id),
        PresentationAudience::Reviewer { reviewer } => principal_party(reviewer),
    }
}

/// The generated machine's state of a stored state.
pub(super) fn machine_state(state: &DecisionMachineState) -> DurableDecisionMachineState {
    DurableDecisionMachineState {
        lifecycle_phase: match state.phase {
            DecisionPhase::Open => DurableDecisionPhase::Open,
            DecisionPhase::Approved => DurableDecisionPhase::Approved,
            DecisionPhase::Rejected => DurableDecisionPhase::Rejected,
            DecisionPhase::Expired => DurableDecisionPhase::Expired,
            DecisionPhase::Withdrawn => DurableDecisionPhase::Withdrawn,
            DecisionPhase::Executed => DurableDecisionPhase::Executed,
            DecisionPhase::ExecutionRefused => DurableDecisionPhase::ExecutionRefused,
        },
        decision_id: state.decision_id.clone(),
        deadline_at_ms: state.deadline_at_ms,
        subject_digest: DecisionDigest(state.subject_digest.clone()),
        operation_id: state.operation_id.clone(),
        request_digest: DecisionDigest(state.request_digest.clone()),
        requester: DecisionParty(state.requester.clone()),
        approver_id: DecisionParty(state.approver_id.clone()),
        reviewer: state.reviewer.clone().map(DecisionParty),
        stage: match state.stage {
            DecisionStage::Human => DurableDecisionStage::Human,
            DecisionStage::Review => DurableDecisionStage::Review,
        },
        first_presented_to_approver_at_ms: state.first_presented_to_approver_at_ms,
        presented_to_reviewer: state.presented_to_reviewer,
        evidence_digest: state.evidence_digest.clone(),
        decided_at_ms: state.decided_at_ms,
        ended_at_ms: state.ended_at_ms,
        permit_issued: state.permit_issued,
        executed_request_digest: state.executed_request_digest.clone().map(DecisionDigest),
        notice: match state.notice {
            DecisionNotice::NotRequired => DurableDecisionNotice::NotRequired,
            DecisionNotice::NotDue => DurableDecisionNotice::NotDue,
            DecisionNotice::Owed => DurableDecisionNotice::Owed,
            DecisionNotice::Delivered => DurableDecisionNotice::Delivered,
            DecisionNotice::Failed => DurableDecisionNotice::Failed,
        },
        cleanup: match state.cleanup {
            DecisionCleanup::NotOwed => DurableDecisionCleanup::NotOwed,
            DecisionCleanup::Owed => DurableDecisionCleanup::Owed,
            DecisionCleanup::Settled => DurableDecisionCleanup::Settled,
        },
        reply_digest: state.reply_digest.clone().map(DecisionDigest),
    }
}

/// The stored state of a generated machine state. A held decision is never
/// unheld.
fn stored_state(
    state: &DurableDecisionMachineState,
) -> Result<DecisionMachineState, DecisionError> {
    let phase = match state.lifecycle_phase {
        DurableDecisionPhase::Unheld => {
            return Err(DecisionError::Machine(
                "an unheld decision has no state to store".to_owned(),
            ));
        }
        DurableDecisionPhase::Open => DecisionPhase::Open,
        DurableDecisionPhase::Approved => DecisionPhase::Approved,
        DurableDecisionPhase::Rejected => DecisionPhase::Rejected,
        DurableDecisionPhase::Expired => DecisionPhase::Expired,
        DurableDecisionPhase::Withdrawn => DecisionPhase::Withdrawn,
        DurableDecisionPhase::Executed => DecisionPhase::Executed,
        DurableDecisionPhase::ExecutionRefused => DecisionPhase::ExecutionRefused,
    };
    Ok(DecisionMachineState {
        phase,
        decision_id: state.decision_id.clone(),
        deadline_at_ms: state.deadline_at_ms,
        subject_digest: state.subject_digest.0.clone(),
        operation_id: state.operation_id.clone(),
        request_digest: state.request_digest.0.clone(),
        requester: state.requester.0.clone(),
        approver_id: state.approver_id.0.clone(),
        reviewer: state.reviewer.as_ref().map(|reviewer| reviewer.0.clone()),
        stage: match state.stage {
            DurableDecisionStage::Human => DecisionStage::Human,
            DurableDecisionStage::Review => DecisionStage::Review,
        },
        first_presented_to_approver_at_ms: state.first_presented_to_approver_at_ms,
        presented_to_reviewer: state.presented_to_reviewer,
        evidence_digest: state.evidence_digest.clone(),
        decided_at_ms: state.decided_at_ms,
        ended_at_ms: state.ended_at_ms,
        permit_issued: state.permit_issued,
        executed_request_digest: state
            .executed_request_digest
            .as_ref()
            .map(|digest| digest.0.clone()),
        notice: match state.notice {
            DurableDecisionNotice::NotRequired => DecisionNotice::NotRequired,
            DurableDecisionNotice::NotDue => DecisionNotice::NotDue,
            DurableDecisionNotice::Owed => DecisionNotice::Owed,
            DurableDecisionNotice::Delivered => DecisionNotice::Delivered,
            DurableDecisionNotice::Failed => DecisionNotice::Failed,
        },
        cleanup: match state.cleanup {
            DurableDecisionCleanup::NotOwed => DecisionCleanup::NotOwed,
            DurableDecisionCleanup::Owed => DecisionCleanup::Owed,
            DurableDecisionCleanup::Settled => DecisionCleanup::Settled,
        },
        reply_digest: state.reply_digest.as_ref().map(|digest| digest.0.clone()),
    })
}

/// A row read and checked, with its machine rebuilt.
struct LoadedDecision {
    row: StoredDecision,
    authority: DurableDecisionMachineAuthority,
}

/// Check `row`, stored under `stored_under`, and rebuild its machine. A row
/// whose descriptor, machine state and evidence do not agree is torn.
fn check_row(stored_under: &str, row: StoredDecision) -> Result<LoadedDecision, DecisionError> {
    let torn = |reason: String| DecisionError::Unreadable {
        decision_id: stored_under.to_owned(),
        reason,
    };
    if row.decision_id.as_str() != stored_under {
        return Err(torn(format!(
            "the row names the decision {}",
            row.decision_id
        )));
    }
    let descriptor = &row.descriptor;
    if descriptor.decision_id() != row.decision_id {
        return Err(torn(
            "the descriptor's kind and subject key derive another id".to_owned(),
        ));
    }
    if descriptor.rendering.subject_digest() != descriptor.subject_digest {
        return Err(torn(
            "the subject digest is not the rendering's digest".to_owned(),
        ));
    }
    let state = &row.state;
    let reviewer = descriptor.reviewer.as_ref().map(principal_party);
    let binding = [
        (state.decision_id == row.decision_id.as_str(), "decision id"),
        (
            state.deadline_at_ms == descriptor.deadline_at_ms,
            "deadline",
        ),
        (
            state.subject_digest == descriptor.subject_digest.as_str(),
            "subject digest",
        ),
        (
            state.operation_id == descriptor.operation_id.as_str(),
            "operation id",
        ),
        (
            state.request_digest == descriptor.request_digest.as_str(),
            "request digest",
        ),
        (
            state.requester == descriptor.requester.as_str(),
            "requester",
        ),
        (
            state.approver_id == approver_party(&descriptor.approver_id).0,
            "approver id",
        ),
        (
            state.reviewer.as_deref() == reviewer.as_ref().map(|party| party.0.as_str()),
            "reviewer",
        ),
    ];
    if let Some((_, field)) = binding.iter().find(|(agrees, _)| !agrees) {
        return Err(torn(format!(
            "the machine state's {field} is not the descriptor's"
        )));
    }
    match (&state.evidence_digest, &row.outcome) {
        (None, None) => {}
        (Some(evidence_digest), Some(outcome)) => {
            let computed = outcome
                .evidence
                .digest()
                .map_err(|error| torn(error.to_string()))?;
            if computed.as_str() != evidence_digest || outcome.tier != outcome.evidence.tier() {
                return Err(torn(
                    "the stored evidence is not the evidence the decision binds".to_owned(),
                ));
            }
        }
        _ => {
            return Err(torn(
                "the outcome and the machine's evidence digest disagree".to_owned(),
            ));
        }
    }
    let authority = DurableDecisionMachineAuthority::recover_from_state(machine_state(state))
        .map_err(|error| torn(error.to_string()))?;
    Ok(LoadedDecision { row, authority })
}

/// Apply `input` to a fork of the loaded machine: the effects, and the
/// stored state the machine left.
fn transition(
    loaded: &LoadedDecision,
    input: DurableDecisionInput,
) -> Result<(Vec<DurableDecisionEffect>, DecisionMachineState), DecisionError> {
    let mut authority = loaded.authority.fork();
    let effects = DurableDecisionMachineMutator::apply(&mut authority, input)
        .map_err(|error| {
            DecisionError::Machine(format!("decision {}: {error}", loaded.row.decision_id))
        })?
        .into_effects();
    Ok((effects, stored_state(authority.state())?))
}

/// The generated step for one executor pass. Reading the plan never changes
/// the stored row. The service still checks the binding and revision when the
/// executor brings back the result of that step.
pub(super) enum ExecutorStep {
    InspectReceipt,
    SeekAuthorization,
    DeliverNotice,
    Idle,
}

pub(super) fn executor_step(row: &StoredDecision) -> Result<ExecutorStep, DecisionError> {
    let id = row.decision_id.as_str();
    let loaded = check_row(id, row.clone())?;
    let (effects, state) = transition(&loaded, DurableDecisionInput::PlanExecutor {})?;
    if state != row.state {
        return Err(DecisionError::Machine(format!(
            "decision {id}: planning changed the row"
        )));
    }
    match effects.as_slice() {
        [DurableDecisionEffect::InspectReceipt { decision_id }] if decision_id == id => {
            Ok(ExecutorStep::InspectReceipt)
        }
        [DurableDecisionEffect::SeekAuthorization { decision_id }] if decision_id == id => {
            Ok(ExecutorStep::SeekAuthorization)
        }
        [DurableDecisionEffect::DeliverNotice { decision_id }] if decision_id == id => {
            Ok(ExecutorStep::DeliverNotice)
        }
        [DurableDecisionEffect::ExecutorIdle { decision_id }] if decision_id == id => {
            Ok(ExecutorStep::Idle)
        }
        _ => Err(DecisionError::Machine(format!(
            "decision {id}: invalid executor plan"
        ))),
    }
}

/// A projection of the generated settlement effects. A pending observation
/// has no successor row and therefore cannot consume a revision.
pub(super) enum Settlement {
    Committed,
    Released,
    Refused,
    Pending,
}

/// The machine's refusal among `effects`, if any.
fn refusal_of(effects: &[DurableDecisionEffect]) -> Option<DecisionRefusal> {
    effects.iter().find_map(|effect| match effect {
        DurableDecisionEffect::Refused { reason, .. } => Some(DecisionRefusal::from(*reason)),
        _ => None,
    })
}

/// The row after `loaded` with the machine state `state` and the record
/// changes `change`, at the next revision; `None` when nothing changed.
fn successor(
    loaded: &LoadedDecision,
    state: DecisionMachineState,
    change: impl FnOnce(&mut StoredDecision),
) -> Option<StoredDecision> {
    let mut next = loaded.row.clone();
    next.state = state;
    change(&mut next);
    if next == loaded.row {
        return None;
    }
    next.revision = loaded.row.revision.saturating_add(1);
    Some(next)
}

/// Keep `presentation` as the latest one of its audience.
fn keep_presentation(row: &mut StoredDecision, presentation: PresentationRecord) {
    row.presentations
        .retain(|kept| kept.audience != presentation.audience);
    row.presentations.push(presentation);
    let excess = row
        .presentations
        .len()
        .saturating_sub(DECISION_PRESENTATIONS_MAX);
    if excess > 0 {
        row.presentations = row.presentations.split_off(excess);
    }
}

/// The owner's error for an executor claim the store refused.
fn executor_claim_error(error: ApprovalStoreError) -> DecisionError {
    match error {
        ApprovalStoreError::Contended => DecisionError::ExecutorHeld,
        other => DecisionError::Unavailable(other.to_string()),
    }
}

/// How a call answers once its row is settled.
enum Answer {
    /// With the decision as it stands.
    Row,
    /// With the machine's refusal (after recording what the input changed).
    Refused(DecisionRefusal),
}

/// One input applied to a loaded row: the row to write, and the answer.
struct Step {
    next: Option<StoredDecision>,
    answer: Answer,
}

impl Step {
    /// The step of `effects` and the row `next` they leave.
    fn of(effects: &[DurableDecisionEffect], next: Option<StoredDecision>) -> Self {
        Self {
            next,
            answer: refusal_of(effects).map_or(Answer::Row, Answer::Refused),
        }
    }
}

fn read_error(error: ApprovalStoreError) -> DecisionError {
    DecisionError::Unavailable(error.to_string())
}

fn write_error(decision_id: &DecisionId, error: ApprovalStoreError) -> DecisionError {
    match error {
        ApprovalStoreError::NotCommitted(reason) => DecisionError::Unavailable(reason),
        ApprovalStoreError::Contended => {
            DecisionError::Unavailable("the decision store is held by another owner".to_owned())
        }
        ApprovalStoreError::Conflict => DecisionError::Conflict(decision_id.clone()),
        ApprovalStoreError::CommitUnknown(_) => DecisionError::CommitUnknown(decision_id.clone()),
    }
}

fn unreadable(row: UnreadableDecision) -> DecisionError {
    DecisionError::Unreadable {
        decision_id: row.decision_id,
        reason: row.reason,
    }
}

/// Each row of `page` as stored, checked: a torn row is listed unreadable.
/// Nothing is projected, so the listing shows exactly what the rows record.
fn stored_listing(page: DecisionPage) -> DecisionListing {
    let mut listing = DecisionListing {
        next_after: page.next_after,
        ..DecisionListing::default()
    };
    for row in page.rows {
        match row {
            DecisionRow::Unreadable(row) => listing.unreadable.push(row),
            DecisionRow::Readable(row) => {
                let stored_under = row.decision_id.as_str().to_owned();
                match check_row(&stored_under, *row) {
                    Ok(loaded) => listing.decisions.push(loaded.row),
                    Err(error) => listing
                        .unreadable
                        .push(UnreadableDecision::new(stored_under, error.to_string())),
                }
            }
        }
    }
    listing
}

/// The hold input of `descriptor`.
fn hold_input(
    decision_id: &DecisionId,
    descriptor: &DecisionDescriptor,
    now_ms: u64,
    notice_routable: bool,
) -> DurableDecisionInput {
    DurableDecisionInput::Hold {
        decision_id: decision_id.as_str().to_owned(),
        now_ms,
        deadline_at_ms: descriptor.deadline_at_ms,
        subject_digest: machine_digest(&descriptor.subject_digest),
        operation_id: descriptor.operation_id.as_str().to_owned(),
        request_digest: machine_digest(&descriptor.request_digest),
        requester: principal_party(&descriptor.requester),
        approver_id: approver_party(&descriptor.approver_id),
        reviewer: descriptor.reviewer.as_ref().map(principal_party),
        notice_routable,
    }
}

/// The permit the machine issued: the `ExecutionAuthorized` effect among
/// `effects` names the decision, its binding and its deadline, and `row`
/// (the row the authorization left) carries the consent it decided. With no
/// such effect for this decision, no permit is issued: only the machine's
/// authorization mints one, never the absence of a refusal.
pub(super) fn issued_permit(
    row: &StoredDecision,
    effects: &[DurableDecisionEffect],
) -> Result<DecisionExecutionPermit, DecisionError> {
    let machine =
        |what: &str| DecisionError::Machine(format!("decision {}: {what}", row.decision_id));
    let [
        DurableDecisionEffect::ExecutionAuthorized {
            decision_id,
            operation_id,
            request_digest,
            deadline_at_ms,
        },
    ] = effects
    else {
        return Err(machine("expected exactly one execution authorization"));
    };
    let binding = &row.descriptor;
    if decision_id != row.decision_id.as_str()
        || operation_id != binding.operation_id.as_str()
        || request_digest != &machine_digest(&binding.request_digest)
        || *deadline_at_ms != binding.deadline_at_ms
        || !row.state.permit_issued
    {
        return Err(machine("authorization disagrees with its stored permit"));
    }
    let consent: ConsentProvenance = row
        .decided_consent()
        .ok_or_else(|| machine("the authorized decision has no outcome"))?;
    Ok(DecisionExecutionPermit::new(
        row.decision_id.clone(),
        binding.operation_id.clone(),
        binding.request_digest.clone(),
        *deadline_at_ms,
        consent,
    ))
}

impl DurableDecisionService {
    /// The owner of the decisions in `store`, on the host's wall clock.
    /// Opening reads nothing.
    #[must_use]
    pub fn new(store: Arc<dyn DecisionStore>) -> Self {
        Self::with_clock(store, Arc::new(SystemDecisionClock))
    }

    /// The owner of the decisions in `store`, on `clock`.
    #[must_use]
    pub fn with_clock(store: Arc<dyn DecisionStore>, clock: Arc<dyn DecisionClock>) -> Self {
        Self {
            backing: Backing::Store(store),
            clock,
            mode: DecisionWriteMode::Admitted,
            openings: broadcast::channel(DECISION_OPENINGS_CAPACITY).0,
        }
    }

    /// An owner that refuses every call as [`DecisionError::Unavailable`]
    /// with `reason`: the owner of a persistence with no durable decision
    /// store.
    #[must_use]
    pub fn unavailable(reason: impl Into<String>) -> Self {
        Self {
            backing: Backing::Unavailable(reason.into()),
            clock: Arc::new(SystemDecisionClock),
            mode: DecisionWriteMode::Admitted,
            openings: broadcast::channel(DECISION_OPENINGS_CAPACITY).0,
        }
    }

    /// This owner narrowed to a candidate launch: it reads, and refuses
    /// every write as [`DecisionError::CandidateLaunch`]. There is no way
    /// back: the narrowed owner cannot be widened.
    #[must_use]
    pub fn for_candidate_launch(&self) -> Self {
        Self {
            mode: DecisionWriteMode::CandidateLaunch,
            ..self.clone()
        }
    }

    #[must_use]
    pub fn write_mode(&self) -> DecisionWriteMode {
        self.mode
    }

    /// Whether this owner has a decision store. The owner of a persistence
    /// with none ([`Self::unavailable`], an ephemeral host's) refuses every
    /// call as [`DecisionError::Unavailable`].
    #[must_use]
    pub fn is_available(&self) -> bool {
        matches!(self.backing, Backing::Store(_))
    }

    /// Whether decisions survive a restart.
    #[must_use]
    pub fn is_persistent(&self) -> bool {
        match &self.backing {
            Backing::Store(store) => store.is_persistent(),
            Backing::Unavailable(_) => false,
        }
    }

    fn store(&self) -> Result<&Arc<dyn DecisionStore>, DecisionError> {
        match &self.backing {
            Backing::Store(store) => Ok(store),
            Backing::Unavailable(reason) => Err(DecisionError::Unavailable(reason.clone())),
        }
    }

    fn require_writes(&self) -> Result<(), DecisionError> {
        match self.mode {
            DecisionWriteMode::Admitted => Ok(()),
            DecisionWriteMode::CandidateLaunch => Err(DecisionError::CandidateLaunch),
        }
    }

    fn now_ms(&self) -> Result<u64, DecisionError> {
        self.clock.now_ms().map_err(|_| DecisionError::Clock)
    }

    fn load(&self, decision_id: &DecisionId) -> Result<LoadedDecision, DecisionError> {
        match self.store()?.get(decision_id).map_err(read_error)? {
            None => Err(DecisionError::NotFound(decision_id.clone())),
            Some(DecisionRow::Unreadable(row)) => Err(unreadable(row)),
            Some(DecisionRow::Readable(row)) => check_row(decision_id.as_str(), *row),
        }
    }

    /// Load the row, apply `step` at the clock reading after the read, and
    /// write the row it leaves with a compare-and-swap on the revision. On a
    /// conflict reload once and apply `step` again. Answers with the row as
    /// it stands after the call, and the step's answer.
    fn commit(
        &self,
        decision_id: &DecisionId,
        mut step: impl FnMut(&LoadedDecision, u64) -> Result<Step, DecisionError>,
    ) -> Result<(StoredDecision, Answer), DecisionError> {
        self.require_writes()?;
        let store = self.store()?;
        let mut reloaded = false;
        loop {
            let loaded = self.load(decision_id)?;
            let now_ms = self.now_ms()?;
            let Step { next, answer } = step(&loaded, now_ms)?;
            let Some(next) = next else {
                return Ok((loaded.row, answer));
            };
            match store.replace_if_revision(loaded.row.revision, &next) {
                Ok(()) => return Ok((next, answer)),
                Err(ApprovalStoreError::Conflict) if !reloaded => reloaded = true,
                Err(error) => return Err(write_error(decision_id, error)),
            }
        }
    }

    /// [`Self::commit`], answering with the row, or with the machine's
    /// refusal.
    fn commit_row(
        &self,
        decision_id: &DecisionId,
        step: impl FnMut(&LoadedDecision, u64) -> Result<Step, DecisionError>,
    ) -> Result<StoredDecision, DecisionError> {
        match self.commit(decision_id, step)? {
            (row, Answer::Row) => Ok(row),
            (_, Answer::Refused(refusal)) => Err(DecisionError::Refused {
                decision_id: decision_id.clone(),
                refusal,
            }),
        }
    }

    /// Hold one operation for a decision, or answer the decision that
    /// already holds exactly this binding.
    ///
    /// The decision's id derives from the kind and subject key; a hold of
    /// the same subject with another binding (or another deadline, approver,
    /// reviewer or notice route) is refused as
    /// [`DecisionRefusal::HoldConflict`]. A replay answers the decision as a
    /// read ([`Self::get`]) does: as it stands, with the expiry its deadline
    /// shows recorded. The subject digest is computed from the rendering.
    /// The first hold creates the store's file; nothing before it does. A
    /// requester that can be told the decision's end (`notice_routable`) is
    /// owed one notice when the decision ends. A hold that opens the decision
    /// announces the row it wrote to the owner's subscribers
    /// ([`Self::subscribe_openings`]) once the row is written; a replay, a
    /// refused hold and a hold whose row another owner wrote first announce
    /// nothing.
    ///
    /// # Errors
    /// [`DecisionError::Refused`] with `InvalidWindow`, `SelfReview` or
    /// `HoldConflict`; [`DecisionError::Invalid`] for a subject digest other
    /// than the rendering's; [`DecisionError::CandidateLaunch`]; store, clock
    /// and unreadable-row failures.
    pub fn hold(
        &self,
        request: DecisionHoldRequest,
        notice_routable: bool,
    ) -> Result<StoredDecision, DecisionError> {
        self.require_writes()?;
        let store = self.store()?;
        let decision_id = DecisionId::derive(&request.kind, &request.subject_key);
        let mut raced = false;
        loop {
            let existing = store.get(&decision_id).map_err(read_error)?;
            let now_ms = self.now_ms()?;
            let descriptor = DecisionDescriptor::seal(request.clone(), now_ms)?;
            let input = hold_input(&decision_id, &descriptor, now_ms, notice_routable);
            match existing {
                Some(DecisionRow::Unreadable(row)) => return Err(unreadable(row)),
                Some(DecisionRow::Readable(row)) => {
                    let loaded = check_row(decision_id.as_str(), *row)?;
                    let (effects, _) = transition(&loaded, input)?;
                    return match refusal_of(&effects) {
                        Some(refusal) => Err(DecisionError::Refused {
                            decision_id,
                            refusal,
                        }),
                        // The machine replays a hold whatever the clock
                        // reads; the answer observes the deadline as a read
                        // does, so a replay past it answers the expiry.
                        None => self.get(&decision_id),
                    };
                }
                None => {
                    let mut authority = DurableDecisionMachineAuthority::new();
                    let effects = DurableDecisionMachineMutator::apply(&mut authority, input)
                        .map_err(|error| {
                            DecisionError::Machine(format!("decision {decision_id}: {error}"))
                        })?
                        .into_effects();
                    if let Some(refusal) = refusal_of(&effects) {
                        return Err(DecisionError::Refused {
                            decision_id,
                            refusal,
                        });
                    }
                    let opened = effects.iter().any(|effect| {
                        matches!(
                            effect,
                            DurableDecisionEffect::Held { decision_id: held, .. }
                                if held.as_str() == decision_id.as_str()
                        )
                    });
                    let row = StoredDecision::held(descriptor, stored_state(authority.state())?);
                    match store.insert_if_absent(&row) {
                        Ok(()) => {
                            // Nobody may be subscribed: the row is copied
                            // for subscribers only, and an announcement
                            // nobody receives is dropped.
                            if opened && self.openings.receiver_count() > 0 {
                                let _ = self.openings.send(Arc::new(row.clone()));
                            }
                            return Ok(row);
                        }
                        // Another owner held it first: answer this hold as a
                        // replay of, or a conflict with, that row.
                        Err(ApprovalStoreError::Conflict) if !raced => raced = true,
                        Err(error) => return Err(write_error(&decision_id, error)),
                    }
                }
            }
        }
    }

    /// Subscribe to the decisions this owner opens from now on: each hold
    /// that opens a decision (the machine's `Held`) announces the row it
    /// wrote, once the row is written ([`DecisionOpening::Opened`]). Every
    /// clone of the owner announces to the same subscribers. A replay or a
    /// refused hold announces nothing, a candidate launch opens nothing, and
    /// a decision another process holds in the same store is not announced:
    /// a subscriber lists the open decisions when it starts, and when it
    /// reads [`DecisionOpening::Missed`]. A decision held in its review stage
    /// is announced when it opens, in that stage; its later escalation to the
    /// human stage is not announced.
    #[must_use]
    pub fn subscribe_openings(&self) -> DecisionOpenings {
        DecisionOpenings {
            openings: self.openings.subscribe(),
        }
    }

    /// Record a presentation of the decision's rendering. Only a complete
    /// presentation of the held subject to the party that decides now (the
    /// approver id in the human stage, the reviewer in the review stage)
    /// counts: one that showed every canonical part, or a summary whose link
    /// to the full presentation served the whole, unchanged rendering
    /// ([`PresentationRecord::linked`]); the decision's machine decides it
    /// from the parts shown and the digest the link served. It is kept as
    /// that audience's latest. The decision's machine
    /// keeps, from the presentation's own time (`at_ms`), when a
    /// presentation first reached the approver: a human decision observed
    /// before that is refused. A presentation to the approver at 0 is no
    /// reading of when it was shown, and is refused as
    /// `PresentationIncomplete`.
    ///
    /// # Errors
    /// [`DecisionError::Refused`] with `SubjectChanged`,
    /// `PresentationIncomplete`, `WrongAudience`, `NotOpen` or `Expired` (a
    /// presentation at or after the deadline records the expiry);
    /// [`DecisionError::CandidateLaunch`]; store, clock and unreadable-row
    /// failures.
    pub fn present(
        &self,
        decision_id: &DecisionId,
        presentation: &PresentationRecord,
    ) -> Result<StoredDecision, DecisionError> {
        self.commit_row(decision_id, |loaded, now_ms| {
            let input = DurableDecisionInput::Present {
                audience: audience_party(&presentation.audience),
                digest: machine_digest(&presentation.subject_digest),
                complete: presentation.shows_every_part_of(&loaded.row.descriptor.rendering),
                link_served_digest: presentation
                    .link
                    .as_ref()
                    .map(|link| machine_digest(&link.served_digest)),
                presented_at_ms: presentation.at_ms,
                now_ms,
            };
            let (effects, state) = transition(loaded, input)?;
            let presented = effects
                .iter()
                .any(|effect| matches!(effect, DurableDecisionEffect::Presented { .. }));
            let next = successor(loaded, state, |row| {
                if presented {
                    keep_presentation(row, presentation.clone());
                }
            });
            Ok(Step::of(&effects, next))
        })
    }

    /// Decide an open decision in its human stage with one attested human
    /// decision. The decider's eligibility to act for the approver id is
    /// checked when the decision commits; the first valid decision wins. The
    /// decision's machine orders it by the time its ingress observed it
    /// ([`AttestedDecision::observed_at_ms`]): observed before the
    /// decision's first presentation to the approver (recorded, or the one
    /// the decision carries), it is refused; observed in the same
    /// millisecond or later, it may decide. A decision carrying a
    /// presentation at 0 is refused as `PresentationIncomplete`. The machine
    /// counts the presentation a decision carries only when it is a
    /// complete presentation of the held subject to the approver (every
    /// canonical part shown, or a summary whose link served the held
    /// subject's rendering); any other counts as none. The decided row
    /// keeps the carried presentation only when the machine counted it.
    ///
    /// # Errors
    /// [`DecisionError::Refused`] with `EvidenceRequired`, `SubjectChanged`,
    /// `NotEligible`, `SelfApproval`, `PresentationIncomplete`,
    /// `DecidedBeforePresentation`, `ReviewStage`, `NotOpen` or `Expired`;
    /// [`DecisionError::CandidateLaunch`]; store, clock and unreadable-row
    /// failures.
    pub fn decide(
        &self,
        decision_id: &DecisionId,
        decision: &AttestedDecision,
        eligibility: &dyn ConsentEligibility,
    ) -> Result<StoredDecision, DecisionError> {
        let evidence = decision.evidence();
        let evidence_digest = evidence.digest()?;
        self.commit_row(decision_id, |loaded, now_ms| {
            let rendering = &loaded.row.descriptor.rendering;
            let carried = decision.presentation();
            let input = DurableDecisionInput::Decide {
                approve: decision.approves(),
                approver_id: approver_party(decision.approver_id()),
                decider: principal_party(decision.decider()),
                digest: machine_digest(decision.presented_digest()),
                evidence_digest: Some(evidence_digest.as_str().to_owned()),
                eligible: eligibility.check_current().is_ok(),
                carried_presentation_at_ms: carried.map(|presentation| presentation.at_ms),
                carried_audience: carried
                    .map(|presentation| audience_party(&presentation.audience)),
                carried_digest: carried
                    .map(|presentation| machine_digest(&presentation.subject_digest)),
                carried_complete: carried
                    .is_some_and(|presentation| presentation.shows_every_part_of(rendering)),
                carried_link_served_digest: carried
                    .and_then(|presentation| presentation.link.as_ref())
                    .map(|link| machine_digest(&link.served_digest)),
                observed_at_ms: decision.observed_at_ms(),
                now_ms,
            };
            let (effects, state) = transition(loaded, input)?;
            let decided = effects.iter().any(|effect| {
                matches!(
                    effect,
                    DurableDecisionEffect::Approved { .. } | DurableDecisionEffect::Rejected { .. }
                )
            });
            // The machine's verdict on the carried presentation: kept only
            // when the decision counted it.
            let carried_counted = effects.iter().any(|effect| {
                matches!(
                    effect,
                    DurableDecisionEffect::Approved {
                        carried_presentation_counted: true,
                        ..
                    } | DurableDecisionEffect::Rejected {
                        carried_presentation_counted: true,
                        ..
                    }
                )
            });
            let next = successor(loaded, state, |row| {
                if decided {
                    row.outcome = Some(DecisionOutcome::of(evidence.clone()));
                    if let Some(presentation) = carried.filter(|_| carried_counted) {
                        keep_presentation(row, presentation.clone());
                    }
                }
            });
            Ok(Step::of(&effects, next))
        })
    }

    /// Decide an open decision in its review stage with its reviewer's
    /// attributed verdict: allow approves, deny rejects, and escalate hands
    /// the decision to the human approver, still open.
    ///
    /// # Errors
    /// [`DecisionError::Refused`] with `WrongReviewer`, `EvidenceRequired`,
    /// `SubjectChanged`, `PresentationIncomplete`, `HumanStage`, `NotOpen`
    /// or `Expired`; [`DecisionError::CandidateLaunch`]; store, clock and
    /// unreadable-row failures.
    pub fn review(
        &self,
        decision_id: &DecisionId,
        review: &AttributedReview,
    ) -> Result<StoredDecision, DecisionError> {
        let evidence = review.evidence();
        let evidence_digest = evidence.digest()?;
        self.commit_row(decision_id, |loaded, now_ms| {
            let input = DurableDecisionInput::Review {
                verdict: match review.verdict() {
                    DecisionReviewVerdict::Allow => DurableDecisionReviewVerdict::Allow,
                    DecisionReviewVerdict::Deny => DurableDecisionReviewVerdict::Deny,
                    DecisionReviewVerdict::Escalate => DurableDecisionReviewVerdict::Escalate,
                },
                reviewer: principal_party(review.reviewer_key()),
                digest: machine_digest(review.presented_digest()),
                evidence_digest: Some(evidence_digest.as_str().to_owned()),
                now_ms,
            };
            let (effects, state) = transition(loaded, input)?;
            let decided = effects.iter().any(|effect| {
                matches!(
                    effect,
                    DurableDecisionEffect::Approved { .. } | DurableDecisionEffect::Rejected { .. }
                )
            });
            let next = successor(loaded, state, |row| {
                if decided {
                    row.outcome = Some(DecisionOutcome::of(evidence.clone()));
                }
            });
            Ok(Step::of(&effects, next))
        })
    }

    /// Withdraw an open decision, by its requester or the host.
    ///
    /// # Errors
    /// [`DecisionError::Refused`] with `NotRequester`, `NotOpen` or
    /// `Expired`; [`DecisionError::CandidateLaunch`]; store, clock and
    /// unreadable-row failures.
    pub fn withdraw(
        &self,
        decision_id: &DecisionId,
        withdrawer: &DecisionWithdrawer,
    ) -> Result<StoredDecision, DecisionError> {
        self.commit_row(decision_id, |loaded, now_ms| {
            let input = DurableDecisionInput::Withdraw {
                withdrawer: match withdrawer {
                    DecisionWithdrawer::Requester(requester) => principal_party(requester),
                    DecisionWithdrawer::Host => host_party(),
                },
                by_host: matches!(withdrawer, DecisionWithdrawer::Host),
                now_ms,
            };
            let (effects, state) = transition(loaded, input)?;
            Ok(Step::of(&effects, successor(loaded, state, |_| {})))
        })
    }

    /// Read one decision, settled at the clock reading of the read: a
    /// decision past its deadline (an approved one with no permit
    /// outstanding included) reads as expired. An admitted owner records the
    /// expiry; a candidate answers it without recording it.
    ///
    /// # Errors
    /// [`DecisionError::NotFound`], [`DecisionError::Unreadable`], store and
    /// clock failures.
    pub fn get(&self, decision_id: &DecisionId) -> Result<StoredDecision, DecisionError> {
        let observe = |loaded: &LoadedDecision, now_ms: u64| -> Result<Step, DecisionError> {
            let (effects, state) = transition(loaded, DurableDecisionInput::Expire { now_ms })?;
            Ok(Step::of(&effects, successor(loaded, state, |_| {})))
        };
        match self.mode {
            DecisionWriteMode::Admitted => self.commit_row(decision_id, observe),
            DecisionWriteMode::CandidateLaunch => {
                let loaded = self.load(decision_id)?;
                let now_ms = self.now_ms()?;
                let revision = loaded.row.revision;
                let mut row = observe(&loaded, now_ms)?.next.unwrap_or(loaded.row);
                row.revision = revision;
                Ok(row)
            }
        }
    }

    /// One page of the decisions that match `filter`, after `after`.
    ///
    /// # Errors
    /// Store and clock failures.
    pub fn list(
        &self,
        filter: &DecisionListFilter,
        after: Option<&str>,
        limit: usize,
    ) -> Result<DecisionListing, DecisionError> {
        let page = self
            .store()?
            .list(filter, after, limit.min(DECISION_PAGE_MAX))
            .map_err(read_error)?;
        self.project(page)
    }

    /// One page of the decisions that owe work, after `after`, as stored:
    /// approved decisions to execute (or settle), and ended ones owing their
    /// notice. The page is the store's index page; nothing else is read, and
    /// nothing is projected: it lists the obligations the rows record, the
    /// ones [`Self::settle_notice`] and the execution calls act on. An
    /// approved decision past its deadline with no permit outstanding is
    /// listed as approved until its expiry is recorded (by [`Self::get`],
    /// the deadline driver, or the refusal of its next authorization), and
    /// its notice is owed from then on.
    ///
    /// # Errors
    /// Store failures.
    pub fn owed(
        &self,
        after: Option<&str>,
        limit: usize,
    ) -> Result<DecisionListing, DecisionError> {
        let page = self
            .store()?
            .owed(after, limit.min(DECISION_PAGE_MAX))
            .map_err(read_error)?;
        Ok(stored_listing(page))
    }

    /// One page of the decisions due an expiry observation at the clock
    /// reading of the read, after `after`, as stored: open decisions, and
    /// approved ones with no permit outstanding, at or past their deadline. A
    /// deadline driver [`Self::get`]s each to record its expiry. An approved
    /// decision whose permit is outstanding waits for its settlement; it is
    /// owed ([`Self::owed`]), not due.
    ///
    /// # Errors
    /// Store and clock failures.
    pub fn due(&self, after: Option<&str>, limit: usize) -> Result<DecisionListing, DecisionError> {
        let store = self.store()?;
        let now_ms = self.now_ms()?;
        let page = store
            .due(now_ms, after, limit.min(DECISION_PAGE_MAX))
            .map_err(read_error)?;
        Ok(stored_listing(page))
    }

    /// How many decisions match `filter`.
    ///
    /// # Errors
    /// Store failures.
    pub fn count(&self, filter: &DecisionListFilter) -> Result<u64, DecisionError> {
        self.store()?.count(filter).map_err(read_error)
    }

    /// Each row of `page`, projected at the clock reading after the read.
    fn project(&self, page: DecisionPage) -> Result<DecisionListing, DecisionError> {
        let now_ms = self.now_ms()?;
        let mut listing = DecisionListing {
            next_after: page.next_after,
            ..DecisionListing::default()
        };
        for row in page.rows {
            let row = match row {
                DecisionRow::Unreadable(row) => {
                    listing.unreadable.push(row);
                    continue;
                }
                DecisionRow::Readable(row) => row,
            };
            let stored_under = row.decision_id.as_str().to_owned();
            let projected = check_row(&stored_under, *row).and_then(|loaded| {
                let (_, state) = transition(&loaded, DurableDecisionInput::Expire { now_ms })?;
                let mut row = loaded.row;
                row.state = state;
                Ok(row)
            });
            match projected {
                Ok(row) => listing.decisions.push(row),
                Err(error) => listing
                    .unreadable
                    .push(UnreadableDecision::new(stored_under, error.to_string())),
            }
        }
        Ok(listing)
    }

    /// Authorize the execution of an approved decision's held request: the
    /// binding must be the held one, the clock before the deadline, and the
    /// approver who decided still current. The decision records the permit
    /// as outstanding, and from then on waits for its settlement instead of
    /// expiring. Every retry must first settle its old permit, including
    /// before the deadline. The permit is minted from the
    /// machine's authorization alone: its binding and deadline are the ones
    /// the machine's `ExecutionAuthorized` effect names.
    ///
    /// `approver` is the host's answer, now, for the party that decided: the
    /// human who acted for the approver id, or the reviewer whose verdict
    /// allowed it (that it was not revoked and policy does not forbid it
    /// since). Only a refusal says it is no longer current: it gets no
    /// permit, and with no permit outstanding the decision ends
    /// `execution_refused` (recording [`APPROVER_NOT_CURRENT_REFUSAL`]) and
    /// owes its notice; with one outstanding, the owner settles it first. An
    /// unsettled answer applies nothing, and neither does evidence an owner
    /// change made stale since the answer (related or not), checked when the
    /// authorization commits: the call may be made again with a fresh
    /// answer. A decision with no settled answer expires at its deadline as
    /// any other does.
    ///
    /// For a kind a [`DecisionExecutorLoop`](super::DecisionExecutorLoop)
    /// executes, only that loop calls this: its settle-first takes a permit
    /// outstanding when it reads it for one nothing holds.
    ///
    /// # Errors
    /// [`DecisionError::Refused`] with `BindingMismatch`, `NotApproved`,
    /// `NotEligible` (the answer refused the party that decided: the decision
    /// ended refused), `SettlementOwed` (a permit is outstanding and no new
    /// one may be issued) or `Expired` (at or after the deadline, with none: the expiry
    /// is recorded); [`DecisionError::Unsettled`] for an unsettled answer,
    /// evidence no longer current when the authorization commits, or an
    /// answer of a kind this version does not know (nothing is applied);
    /// [`DecisionError::CandidateLaunch`]; store, clock and unreadable-row
    /// failures.
    pub fn authorize_execution(
        &self,
        decision_id: &DecisionId,
        operation_id: &DecisionOperationId,
        request_digest: &Sha256Digest,
        approver: &ConsentEligibilityAnswer,
    ) -> Result<DecisionExecutionPermit, DecisionError> {
        self.require_writes()?;
        if matches!(approver, ConsentEligibilityAnswer::Unsettled) {
            return Err(DecisionError::Unsettled(decision_id.clone()));
        }
        let approver_not_current = DecisionReference::new(APPROVER_NOT_CURRENT_REFUSAL)?;
        let mut authorization = Vec::new();
        let row = self.commit_row(decision_id, |loaded, now_ms| {
            // Only a refusal says the party is no longer current. Evidence an
            // owner change made stale since the answer, or an answer of a
            // kind this version does not know, says nothing about it.
            let approver_current = match approver {
                ConsentEligibilityAnswer::Eligible(evidence)
                    if evidence.check_current().is_ok() =>
                {
                    true
                }
                ConsentEligibilityAnswer::Refused => false,
                _ => return Err(DecisionError::Unsettled(decision_id.clone())),
            };
            let input = DurableDecisionInput::AuthorizeExecution {
                operation_id: operation_id.as_str().to_owned(),
                request_digest: machine_digest(request_digest),
                approver_current,
                now_ms,
            };
            let (effects, state) = transition(loaded, input)?;
            let ended = effects
                .iter()
                .any(|effect| matches!(effect, DurableDecisionEffect::ExecutionRefused { .. }));
            // An authorization ends a decision only for a party that is no
            // longer current (`NotEligible`); an end for another cause has no
            // refusal to record here, and fails closed.
            let execution_refusal = match (ended, refusal_of(&effects)) {
                (false, _) => None,
                (true, Some(DecisionRefusal::NotEligible)) => Some(approver_not_current.clone()),
                (true, _) => {
                    return Err(DecisionError::Machine(format!(
                        "decision {decision_id}: an authorization ended it for another cause"
                    )));
                }
            };
            let next = successor(loaded, state, |row| {
                if let Some(refusal) = execution_refusal {
                    row.execution_refusal = Some(refusal);
                }
            });
            let step = Step::of(&effects, next);
            authorization = effects;
            Ok(step)
        })?;
        issued_permit(&row, &authorization)
    }

    /// Claim the executor role of the decisions of `kind` in this owner's
    /// store ([`DecisionStore::claim_executor_kind`]): at most one executor
    /// of a kind of a store is live at a time, in this process or any
    /// other, and the role ends when the claim drops or its process ends.
    /// Executors of different kinds of one store run side by side. A
    /// candidate launch claims none.
    ///
    /// # Errors
    /// [`DecisionError::ExecutorHeld`] while another executor holds the
    /// kind, or the whole store; [`DecisionError::CandidateLaunch`]; other
    /// store failures as [`DecisionError::Unavailable`].
    pub fn claim_executor_kind(
        &self,
        kind: &DecisionKind,
    ) -> Result<DecisionExecutorClaim, DecisionError> {
        self.require_writes()?;
        self.store()?
            .claim_executor_kind(kind)
            .map_err(executor_claim_error)
    }

    /// Claim the executor role of this owner's whole store
    /// ([`DecisionStore::claim_executor`]), as an executor of 0.9.10 does:
    /// no executor of any kind of the store runs beside it, in this process
    /// or any other, and the role ends when the claim drops or its process
    /// ends. A candidate launch claims none.
    ///
    /// # Errors
    /// [`DecisionError::ExecutorHeld`] while another executor holds the
    /// store or one of its kinds; [`DecisionError::CandidateLaunch`]; other
    /// store failures as [`DecisionError::Unavailable`].
    #[deprecated(
        since = "0.9.11",
        note = "an executor claims each decision kind it executes with `claim_executor_kind`"
    )]
    #[allow(deprecated)]
    pub fn claim_executor(&self) -> Result<DecisionExecutorClaim, DecisionError> {
        self.require_writes()?;
        self.store()?.claim_executor().map_err(executor_claim_error)
    }

    /// Settle `permit`, under which no commit was made (a retryable refusal
    /// of the attempt): the decision stays approved, or, at or after its
    /// deadline, records its expiry. The call consumes the permit, so a
    /// released permit can never be committed under.
    ///
    /// Never after a commit: once a commit landed under the permit, its only
    /// settlement is [`Self::record_executed`]. One executor per decision
    /// settles its own permit (see the obligations on
    /// [`DecisionExecutionPermit`]).
    ///
    /// # Errors
    /// [`DecisionError::Refused`] with `NotAuthorized` or `NotApproved`;
    /// [`DecisionError::CandidateLaunch`]; store, clock and unreadable-row
    /// failures. A failed call may leave the permit outstanding: the
    /// executor settles it with [`Self::release_after_restart`] once its own
    /// record shows no commit.
    pub fn release_execution(
        &self,
        permit: DecisionExecutionPermit,
    ) -> Result<StoredDecision, DecisionError> {
        let (decision, operation, digest) = permit.into_binding();
        self.release_after_restart(&decision, &operation, &digest)
    }

    /// Settle the outstanding permit of `decision_id` that the executor no
    /// longer holds (after a restart, or after a settlement call that
    /// failed), as [`Self::release_execution`] does.
    ///
    /// Only for recovery and retry: while the executor holds the permit, it
    /// settles with [`Self::release_execution`] (or [`Self::close_refused`]).
    /// The caller asserts that no live executor holds a permit object for
    /// this decision (one executor per decision). Concurrent settlement clears
    /// that holder's permit, and a commit it then makes is orphaned. For a
    /// kind a [`DecisionExecutorLoop`](super::DecisionExecutorLoop)
    /// executes, only that loop calls this.
    ///
    /// Settle first: before anything else for the decision, the executor
    /// supplies the operation and digest from its own record only when no
    /// commit landed under the permit; a landed commit is recorded with
    /// [`Self::record_executed`].
    ///
    /// # Errors
    /// As [`Self::release_execution`].
    pub fn release_after_restart(
        &self,
        decision_id: &DecisionId,
        operation_id: &DecisionOperationId,
        request_digest: &Sha256Digest,
    ) -> Result<StoredDecision, DecisionError> {
        self.observe_execution(
            decision_id,
            operation_id,
            request_digest,
            super::DecisionExecution::Released,
        )
        .map(|(row, _)| row)
    }

    /// Inline and recovered executions report the same facts. The generated
    /// transition owns settlement, including an unreadable receipt. Every
    /// caller supplies the observed binding. Reading it back from the target
    /// instead would let a receipt for another request settle this one.
    fn observe_execution(
        &self,
        decision_id: &DecisionId,
        operation: &DecisionOperationId,
        digest: &Sha256Digest,
        observation: super::DecisionExecution,
    ) -> Result<(StoredDecision, Settlement), DecisionError> {
        use super::DecisionExecution;
        use DurableDecisionEffect as Effect;
        let fact = match &observation {
            DecisionExecution::Committed => DurableDecisionObservation::Committed,
            DecisionExecution::Indeterminate => DurableDecisionObservation::Unavailable,
            DecisionExecution::Released => DurableDecisionObservation::Absent,
            DecisionExecution::Refused(_) => DurableDecisionObservation::Refused,
        };
        let mut settlement = None;
        let row = self.commit_row(decision_id, |loaded, now_ms| {
            let (effects, state) = transition(
                loaded,
                DurableDecisionInput::ObserveExecution {
                    observation: fact,
                    operation_id: operation.as_str().to_owned(),
                    request_digest: machine_digest(digest),
                    now_ms,
                },
            )?;
            let invalid = || {
                DecisionError::Machine(format!("decision {decision_id}: invalid receipt effects"))
            };
            let id = decision_id.as_str();
            let mut refusal = None;
            settlement = match effects.as_slice() {
                [
                    Effect::Executed {
                        decision_id,
                        operation_id,
                        request_digest,
                        ..
                    },
                ] if decision_id == id
                    && operation_id == operation.as_str()
                    && request_digest == &machine_digest(digest) =>
                {
                    Some(Settlement::Committed)
                }
                [Effect::ExecutionReplayed { decision_id }] if decision_id == id => {
                    Some(Settlement::Committed)
                }
                [Effect::ExecutionReleased { decision_id }] if decision_id == id => {
                    Some(Settlement::Released)
                }
                [
                    Effect::ExecutionReleased { decision_id },
                    Effect::Expired {
                        decision_id: expired,
                        ..
                    },
                ] if decision_id == id && expired == id => Some(Settlement::Released),
                [Effect::ExecutionRefused { decision_id, .. }] if decision_id == id => {
                    let DecisionExecution::Refused(reference) = &observation else {
                        return Err(invalid());
                    };
                    refusal = Some(reference.clone());
                    Some(Settlement::Refused)
                }
                [Effect::ReceiptPending { decision_id }]
                    if decision_id == id && state == loaded.row.state =>
                {
                    Some(Settlement::Pending)
                }
                _ if refusal_of(&effects).is_some() => None,
                _ => return Err(invalid()),
            };
            let next = successor(loaded, state, |row| {
                if let Some(reference) = refusal {
                    row.execution_refusal = Some(reference);
                }
            });
            Ok(Step::of(&effects, next))
        })?;
        settlement.map(|result| (row, result)).ok_or_else(|| {
            DecisionError::Machine(format!("decision {decision_id}: no settlement effect"))
        })
    }

    pub(super) fn settle_observation(
        &self,
        row: &StoredDecision,
        observation: super::DecisionExecution,
    ) -> Result<(StoredDecision, Settlement), DecisionError> {
        self.observe_execution(
            &row.decision_id,
            &row.descriptor.operation_id,
            &row.descriptor.request_digest,
            observation,
        )
    }

    /// Settle a commit of the held request under the outstanding permit:
    /// the decision is executed. Accepted at any time, the deadline
    /// included; the same settlement again changes nothing, so an owner's
    /// normal path and its settlement after a crash are one call. It is the
    /// only settlement of a permit a commit landed under.
    ///
    /// # Errors
    /// [`DecisionError::Refused`] with `BindingMismatch`, `NotAuthorized` or
    /// `NotApproved`; [`DecisionError::CandidateLaunch`]; store, clock and
    /// unreadable-row failures.
    pub fn record_executed(
        &self,
        decision_id: &DecisionId,
        operation_id: &DecisionOperationId,
        request_digest: &Sha256Digest,
    ) -> Result<StoredDecision, DecisionError> {
        self.observe_execution(
            decision_id,
            operation_id,
            request_digest,
            super::DecisionExecution::Committed,
        )
        .map(|(row, _)| row)
    }

    /// Close the approved decision of `permit` on the owner's typed
    /// permanent refusal of the held request, under which no commit was
    /// made: the decision ends refused and owes its notice. The call
    /// consumes the permit. At or after the deadline with no permit
    /// outstanding, the approval has lapsed: the expiry is recorded instead.
    ///
    /// Never after a commit: once a commit landed under the permit, its only
    /// settlement is [`Self::record_executed`]. One executor per decision
    /// settles its own permit (see the obligations on
    /// [`DecisionExecutionPermit`]). A permanent refusal found before any
    /// authorization authorizes first ([`Self::authorize_execution`]), then
    /// calls `close_refused` with that permit.
    ///
    /// # Errors
    /// [`DecisionError::Refused`] with `NotApproved` or `Expired`;
    /// [`DecisionError::CandidateLaunch`]; store, clock and unreadable-row
    /// failures. A failed call may leave the permit outstanding: the
    /// executor settles it with [`Self::close_refused_after_restart`] once
    /// its own record shows no commit.
    pub fn close_refused(
        &self,
        permit: DecisionExecutionPermit,
        refusal: &DecisionReference,
    ) -> Result<StoredDecision, DecisionError> {
        let (decision, operation, digest) = permit.into_binding();
        self.close_refused_after_restart(&decision, &operation, &digest, refusal)
    }

    /// Close the approved decision `decision_id` on the owner's permanent
    /// refusal when the executor no longer holds its permit (after a
    /// restart, or after a settlement call that failed), as
    /// [`Self::close_refused`] does.
    ///
    /// Only for recovery and retry: while the executor holds the permit, it
    /// settles with [`Self::close_refused`] (or [`Self::release_execution`]).
    /// The caller asserts that no live executor holds a permit object for
    /// this decision (one executor per decision). Concurrent settlement clears
    /// that holder's permit, and a commit it then makes is orphaned. For a
    /// kind a [`DecisionExecutorLoop`](super::DecisionExecutorLoop)
    /// executes, only that loop calls this.
    ///
    /// Settle first: before anything else for the decision, the executor
    /// supplies the operation and digest from its own record only when no
    /// commit landed; a landed commit is recorded with
    /// [`Self::record_executed`].
    ///
    /// # Errors
    /// As [`Self::close_refused`].
    pub fn close_refused_after_restart(
        &self,
        decision_id: &DecisionId,
        operation_id: &DecisionOperationId,
        request_digest: &Sha256Digest,
        refusal: &DecisionReference,
    ) -> Result<StoredDecision, DecisionError> {
        self.observe_execution(
            decision_id,
            operation_id,
            request_digest,
            super::DecisionExecution::Refused(refusal.clone()),
        )
        .map(|(row, _)| row)
    }

    /// Settle the owed requester notice of an ended decision with its
    /// delivery receipt: admitted, or failed terminally. The same receipt
    /// again changes nothing. A notice is owed once the decision's end is
    /// recorded, as [`Self::owed`] lists it: a decision whose deadline passed
    /// owes its notice after its expiry is recorded ([`Self::get`] or the
    /// deadline driver), not when a listing only projects it.
    ///
    /// # Errors
    /// [`DecisionError::NotAReceipt`] for an owed state;
    /// [`DecisionError::Refused`] with `NotOwed`;
    /// [`DecisionError::CandidateLaunch`]; store, clock and unreadable-row
    /// failures.
    pub fn settle_notice(
        &self,
        decision_id: &DecisionId,
        receipt: &ApprovalConsentDeliveryState,
    ) -> Result<StoredDecision, DecisionError> {
        let delivered = match receipt {
            ApprovalConsentDeliveryState::Admitted { .. } => true,
            ApprovalConsentDeliveryState::Failed { .. } => false,
            ApprovalConsentDeliveryState::Owed => return Err(DecisionError::NotAReceipt),
        };
        self.commit_row(decision_id, |loaded, _now_ms| {
            let (effects, state) =
                transition(loaded, DurableDecisionInput::SettleNotice { delivered })?;
            let settled = state.notice != loaded.row.state.notice;
            let next = successor(loaded, state, |row| {
                if settled {
                    row.notice_receipt = Some(receipt.clone());
                }
            });
            Ok(Step::of(&effects, next))
        })
    }

    /// Open the cleanup of the approved decision of `permit`, which the
    /// caller holds: its execution is about to create work outside the
    /// store that must be undone once the decision's work is over. Call it
    /// before creating any of it. Opening it again changes nothing. The
    /// cleanup is owed across a release, a refusal or an expiry, until
    /// [`Self::settle_cleanup`].
    ///
    /// # Errors
    /// [`DecisionError::Refused`] with `NotAuthorized` (no permit is
    /// outstanding) or `NotApproved`; [`DecisionError::CandidateLaunch`];
    /// store, clock and unreadable-row failures.
    pub fn owe_cleanup(
        &self,
        permit: &DecisionExecutionPermit,
    ) -> Result<StoredDecision, DecisionError> {
        self.commit_row(permit.decision_id(), |loaded, _now_ms| {
            let (effects, state) = transition(loaded, DurableDecisionInput::OweCleanup {})?;
            Ok(Step::of(&effects, successor(loaded, state, |_| {})))
        })
    }

    /// Settle the cleanup an ended decision owes: its owner undid what its
    /// execution created. The same settlement again changes nothing.
    ///
    /// # Errors
    /// [`DecisionError::Refused`] with `NotOwed` (none is owed, or the
    /// decision has not ended); [`DecisionError::CandidateLaunch`]; store,
    /// clock and unreadable-row failures.
    pub fn settle_cleanup(
        &self,
        decision_id: &DecisionId,
    ) -> Result<StoredDecision, DecisionError> {
        self.commit_row(decision_id, |loaded, _now_ms| {
            let (effects, state) = transition(loaded, DurableDecisionInput::SettleCleanup {})?;
            Ok(Step::of(&effects, successor(loaded, state, |_| {})))
        })
    }

    /// Settle the one reply of an executed decision's work, by the digest of
    /// its exact text, before it is delivered: the first settles it, the
    /// same one again changes nothing, and another is refused.
    ///
    /// # Errors
    /// [`DecisionError::Refused`] with `NotOwed` (another reply is settled,
    /// or the decision is not executed); [`DecisionError::CandidateLaunch`];
    /// store, clock and unreadable-row failures.
    pub fn settle_reply(
        &self,
        decision_id: &DecisionId,
        reply_digest: &Sha256Digest,
    ) -> Result<StoredDecision, DecisionError> {
        self.commit_row(decision_id, |loaded, _now_ms| {
            let input = DurableDecisionInput::SettleReply {
                digest: machine_digest(reply_digest),
            };
            let (effects, state) = transition(loaded, input)?;
            Ok(Step::of(&effects, successor(loaded, state, |_| {})))
        })
    }
}
