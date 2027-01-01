//! [`GrantDecisionExecutor`]: the executor of `grant.child` decisions, and
//! the cleanup of what their executions leave outside the decision store.
//!
//! An execution opens an approval branch of the agent that asked and issues
//! the branch its controller grant before it issues the approval-carried
//! grant. Before it opens anything it opens the decision's cleanup fact
//! (`DurableDecisionService::owe_cleanup`), which stays owed until the branch
//! is retired, the controller grant revoked and the fact settled
//! (`DurableDecisionService::settle_cleanup`). Every path that ends the
//! approved work (its watcher, a refused admission, an ended decision's
//! notice) cleans up the same way; the watcher attempts its cleanup again
//! while a step cannot be taken now, and Core's pass sweeps whatever a path
//! left: it reads the unrevoked branch controller grants from the grant
//! owner and the open branches from the host, and reads each one's decision.

use std::collections::BTreeSet;
use std::sync::{Arc, Weak};
use std::time::Duration;

use async_trait::async_trait;
use meerkat_authorization::grants::{
    ApprovalChildRefusal, ChildGrantRefusal, ChildGrantValidity, GrantApproval,
    GrantDecisionAssurance, GrantDecisionTier, GrantPrincipal, GrantRefusal,
};
use meerkat_authorization_contracts::constraints::LifetimeBound;
use meerkat_authorization_contracts::derived_child::DerivedChildRestrictions;
use meerkat_authorization_contracts::work_association::GrantLineageRef;
use meerkat_core::approval::decision::{
    DecisionCleanup, DecisionEvidence, DecisionId, DecisionKind, DecisionPhase, DecisionReference,
    DecisionTier, StoredDecision,
};
use meerkat_core::approval::{ApprovalAssurance, ApprovalConsentDeliveryState};

use super::ApprovalGrants;
use super::body::{
    ApprovalBranchKey, GrantChildRequest, approval_branch_principal, approval_grant_id,
    branch_controller_grant_id, branch_of_controller,
};
use super::ingress::ApprovalCarriedIngress;
use super::offer::{
    approval_child_request, branch_controller_intent, branch_controller_request, child_terms,
};
use super::seams::{
    AccessOutcome, ApprovalBranchError, ApprovalBranchRequest, ApprovedWorkAdmission,
};
use crate::decision::{
    DecisionDeferral, DecisionError, DecisionExecution, DecisionExecutionPermit, DecisionExecutor,
    DecisionExecutorRecordUnavailable, DecisionPassOutcome, DecisionRefusal,
};

/// The executor of `grant.child` decisions (2.a.2). Register it only in the
/// runtime that holds the grant owner's single-writer custody.
///
/// It executes an approved offer at most once: the decider's provenance
/// must be a person's; the offering grant's lineage must still resolve; the
/// effective terms of now must equal the presented ones (`terms_changed`
/// otherwise); it opens the decision's cleanup, then the approval branch
/// (idempotent per decision), issues the branch's controller grant
/// (recovered on retry), then the approval-carried grant, whose id derives
/// from the decision. Both are appended under the grant log's admission
/// fence, taken without waiting: while another holder holds it, the
/// decision is released with neither issued, and a later pass executes it
/// again. Only a retained child carrying the held approval proves a commit.
/// An uncertain append leaves its permit outstanding until the grant owner
/// can answer from the journal.
/// The decision's notice admits the approved work into the branch the
/// execution opened, then tells the origin it was approved. An admission that fails
/// for good tells the origin it was refused, and a notice delivered once
/// that branch ended tells the origin how the request ended, from the
/// decision's reply fact. An ended decision that executed nothing retires
/// any branch it opened and tells the origin how it ended, with no content.
/// Each pass of the loop sweeps the cleanup that is due
/// ([`DecisionExecutor::sweep`]).
pub struct GrantDecisionExecutor {
    grants: ApprovalGrants,
}

impl GrantDecisionExecutor {
    /// The executor of `grants`' decisions.
    #[must_use]
    pub fn new(grants: ApprovalGrants) -> Self {
        Self { grants }
    }
}

impl std::fmt::Debug for GrantDecisionExecutor {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GrantDecisionExecutor")
            .finish_non_exhaustive()
    }
}

fn refused(reference: &str) -> DecisionExecution {
    match DecisionReference::new(reference) {
        Ok(reference) => DecisionExecution::Refused(reference),
        Err(_) => DecisionExecution::Released,
    }
}

/// The same evidence is available under the permit and after a restart.
/// Project it identically for issuance and receipt comparison.
pub(super) fn approval_of(
    decision: &StoredDecision,
    request: &GrantChildRequest,
) -> Option<GrantApproval> {
    let outcome = decision.outcome.as_ref()?;
    let DecisionEvidence::Human {
        assurance,
        approver_id,
        presented_digest,
        approve: true,
        ..
    } = &outcome.evidence
    else {
        return None;
    };
    if outcome.tier != DecisionTier::Human
        || approver_id != &decision.descriptor.approver_id
        || presented_digest != &decision.descriptor.subject_digest
    {
        return None;
    }
    let assurance = match assurance {
        ApprovalAssurance::PersonAuthenticated => GrantDecisionAssurance::PersonAuthenticated,
        ApprovalAssurance::ServiceCredential => GrantDecisionAssurance::ServiceCredential,
        ApprovalAssurance::DeviceTrusted => GrantDecisionAssurance::DeviceTrusted,
    };
    let terms = &request.terms;
    Some(GrantApproval {
        decision_id: decision.decision_id.clone(),
        approver_id: approver_id.clone(),
        tier: GrantDecisionTier::Human,
        assurance,
        request_digest: decision.descriptor.request_digest.clone(),
        consent_digest: Some(super::body::consent_digest(decision)?),
        requester: GrantPrincipal::new(terms.requester.clone()).ok()?,
        work: terms.work.clone(),
        operation: terms.operation.clone(),
        uses: terms.uses,
        review_before_return: terms.review_before_return.clone(),
    })
}

/// The window end of `restrictions`, when they are bounded by a window.
fn window_end(
    restrictions: &meerkat_authorization_contracts::constraints::ExecutionRestrictions,
) -> Option<u64> {
    match restrictions.lifetime.bound() {
        LifetimeBound::Window { expires_at_ms, .. } => Some(expires_at_ms),
        _ => None,
    }
}

/// How far undoing what an execution created got.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Cleanup {
    /// Done: nothing of it is left to undo, or its fact is settled.
    Done,
    /// A step could not be taken now; the next pass takes it.
    Pending,
}

/// What one attempt at a cleanup answered, for the watcher that attempts
/// again: whether a step that was not taken may be taken later.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Attempt {
    /// Done: nothing is left to undo, or the fact is settled.
    Done,
    /// A step could not be taken now and may be taken later.
    NotNow,
    /// A step was refused with an answer that waiting does not change.
    Refused,
}

impl From<Attempt> for Cleanup {
    fn from(attempt: Attempt) -> Self {
        match attempt {
            Attempt::Done => Self::Done,
            Attempt::NotNow | Attempt::Refused => Self::Pending,
        }
    }
}

/// Whether a grant owner's refusal of a cleanup step may clear by itself:
/// the owner or the runtime's custody is in use for a moment, the grant
/// log's fence is held, or work still runs under the grant. Any other
/// refusal stands until something else changes it.
pub(super) fn may_clear(refusal: GrantRefusal) -> bool {
    match refusal {
        GrantRefusal::Unavailable
        | GrantRefusal::AdmissionFence
        | GrantRefusal::ControllerInUse => true,
        GrantRefusal::Denied | GrantRefusal::Duplicate => false,
    }
}

/// Who attempts a cleanup: it decides what the line about a step left
/// undone says, and at which level it is logged.
#[derive(Debug, Clone, Copy)]
enum Attempter {
    /// A pass, a refused admission or an ended decision's notice: a step
    /// left now is the next pass's.
    Pass,
    /// The approved work's watcher, which attempts again; `repeat` after
    /// its first attempt.
    Watcher { repeat: bool },
}

impl Attempter {
    /// One line about the cleanup of `decision`: at warn, and at debug for
    /// a watcher's repeats, so a cleanup its watcher keeps attempting is
    /// reported at warn once per decision.
    fn note(self, decision: &DecisionId, cause: &dyn std::fmt::Display, message: &str) {
        if matches!(self, Self::Watcher { repeat: true }) {
            tracing::debug!(decision = %decision, cause = %cause, "{message}");
        } else {
            tracing::warn!(decision = %decision, cause = %cause, "{message}");
        }
    }

    /// A step that was not taken (`now`), and who takes it next: the next
    /// pass (`by_pass`), or the watcher's next attempt when the answer may
    /// clear (`again`).
    fn left(
        self,
        decision: &DecisionId,
        cause: &dyn std::fmt::Display,
        now: &str,
        by_pass: &str,
        again: bool,
    ) -> Attempt {
        let next = match self {
            Self::Pass => by_pass,
            Self::Watcher { .. } if again => {
                "attempted again by the watcher; the host's pass is the backstop"
            }
            Self::Watcher { .. } => "not attempted again by the watcher; left to the host's pass",
        };
        self.note(decision, cause, &format!("{now}; {next}"));
        if again {
            Attempt::NotNow
        } else {
            Attempt::Refused
        }
    }

    /// A step the grant owner refused (`now`): the listing of the unrevoked
    /// grants, the read of the grant and the revocation all answer through
    /// here, so whether a refusal may clear ([`may_clear`]) is decided in
    /// one place for the three of them.
    fn refused_by_the_grant_owner(
        self,
        decision: &DecisionId,
        refusal: GrantRefusal,
        now: &str,
    ) -> Attempt {
        self.left(
            decision,
            &refusal,
            now,
            "the next pass revokes it",
            may_clear(refusal),
        )
    }
}

/// The pause before a watcher makes its second attempt at a cleanup.
const CLEANUP_RETRY_FIRST: Duration = Duration::from_millis(10);
/// The longest pause between two attempts of a watcher at a cleanup.
const CLEANUP_RETRY_MAX: Duration = Duration::from_secs(30);

/// How a watcher's attempts at a cleanup ended
/// ([`ApprovalGrants::clean_up_until_done`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum WatchedCleanup {
    /// The cleanup is done.
    Done,
    /// A step was refused with an answer that waiting does not change, and
    /// the watcher attempts no more. A refusal of the grant owner leaves
    /// the grant unrevoked for the host's pass. A decision that cannot be
    /// read, or is not found, when its cleanup fact is settled leaves only
    /// that fact owed: the branch is retired and the grant revoked by then,
    /// so no pass visits the decision again.
    Refused,
    /// The runtime's custody object or the composition is dropped: the
    /// runtime the branch ran in is gone, with the cleanup left to the next
    /// runtime's pass.
    RuntimeEnded,
}

/// Whether the cleanup of a decision is due now, as a sweep reads it.
enum Due {
    /// Its work is over: undo what its execution created.
    Now(CleanupTarget),
    /// Its execution may still be in flight, or its work may still run.
    NotYet,
    /// It cannot be told now: nothing is done this pass.
    Unknown,
    /// This decision has no outstanding cleanup for this branch.
    NotOwned,
}

/// A derived id locates a grant. The retained approval identifies the
/// operation that issued it. Issued ids are never reused.
enum ApprovalReceipt {
    Absent,
    OtherGrant,
    Issued(GrantLineageRef, Option<u64>),
}

/// Capture both owner references before any host await. In particular,
/// an absent controller is never replaced by a later grant at its id.
#[derive(Clone)]
pub(super) struct CleanupTarget {
    key: ApprovalBranchKey,
    issuer: meerkat_core::PrincipalRef,
    controller: Option<GrantLineageRef>,
}

impl ApprovalGrants {
    /// Read the immutable issuance facts, even after expiry or revocation.
    /// GrantAuthority binds the approval's digest to the issued terms.
    fn issued_approval(
        &self,
        request: &GrantChildRequest,
        approval: &GrantApproval,
    ) -> Result<ApprovalReceipt, GrantRefusal> {
        // A replacement owner cannot establish either presence or absence
        // in the original journal. The exact parent survives revocation.
        if approval.consent_digest.is_none() || request.controller_lineage.is_empty() {
            return Err(GrantRefusal::Unavailable);
        }
        let parent = request.parent_lineage.last().ok_or(GrantRefusal::Denied)?;
        self.0.grants.retained_grant(parent)?;
        let id = approval_grant_id(&approval.decision_id).ok_or(GrantRefusal::Denied)?;
        let Some(reference) = self.0.grants.issued_reference(&id)? else {
            return Ok(ApprovalReceipt::Absent);
        };
        let retained = self.0.grants.retained_grant(&reference)?;
        if retained
            .approval
            .as_ref()
            .is_some_and(|held| held.consent_digest.is_none())
        {
            return Err(GrantRefusal::Unavailable);
        }
        let mut expected = request.parent_lineage.clone();
        expected.push(reference.clone());
        if self.0.grants.retained_lineage(&reference)? != expected
            || retained.approval.as_ref() != Some(approval)
            || retained.issuer != request.terms.issuer
            || retained.grantee != request.terms.grantee
            || retained.represented_subject != request.terms.represented_subject
        {
            return Ok(ApprovalReceipt::OtherGrant);
        }
        // The child is the operation's receipt. A missing or inconsistent
        // controller blocks admission and cleanup, never proof of issuance.
        Ok(ApprovalReceipt::Issued(
            reference,
            window_end(&retained.restrictions),
        ))
    }

    /// Check the controller against the held lineage and the same derived
    /// child restrictions as issuance, even after expiry or revocation.
    /// None means a different grant occupies our controller id.
    fn cleanup_target(
        &self,
        key: ApprovalBranchKey,
        request: &GrantChildRequest,
    ) -> Result<Option<CleanupTarget>, GrantRefusal> {
        let grants = &self.0.grants;
        let id = branch_controller_grant_id(&key).ok_or(GrantRefusal::Denied)?;
        let controller = grants.issued_reference(&id)?;
        if let Some(reference) = &controller {
            let retained = grants.retained_grant(reference)?;
            let mut expected = request.controller_lineage.clone();
            let parent = grants.retained_grant(expected.last().ok_or(GrantRefusal::Denied)?)?;
            expected.push(reference.clone());
            let derived = DerivedChildRestrictions::new(
                parent.restrictions,
                branch_controller_request(&request.terms.grantee),
            )
            .map_err(|_| GrantRefusal::Denied)?;
            if grants.retained_lineage(reference)? != expected
                || retained.approval.is_some()
                || retained.child_approval.is_some()
                || retained.issuer != request.approval_branch_of
                || retained.grantee != request.terms.grantee
                || retained.represented_subject != request.terms.represented_subject
                || &retained.restrictions != derived.effective()
            {
                return Ok(None);
            }
        }
        Ok(Some(CleanupTarget {
            key,
            issuer: request.approval_branch_of.clone(),
            controller,
        }))
    }

    #[cfg(test)]
    pub(super) fn executed_target(&self, decision: &DecisionId) -> Option<CleanupTarget> {
        let row = self.0.decisions.get(decision).ok()?;
        let request = GrantChildRequest::of(&row).ok()?;
        let approval = approval_of(&row, &request)?;
        match self.issued_approval(&request, &approval).ok()? {
            ApprovalReceipt::Issued(..) => self
                .cleanup_target(ApprovalBranchKey::of(&row)?, &request)
                .ok()?,
            _ => None,
        }
    }

    /// The crash cut after undo and before cleanup settlement.
    #[cfg(test)]
    pub(super) async fn undo(&self, decision: &DecisionId) -> Cleanup {
        let Some(target) = self.executed_target(decision) else {
            return Cleanup::Pending;
        };
        self.undo_as(&target, Attempter::Pass).await.into()
    }

    async fn undo_as(&self, target: &CleanupTarget, by: Attempter) -> Attempt {
        let inner = &self.0;
        let decision = &target.key.decision;
        let controller = if let Some(reference) = &target.controller {
            match inner
                .grants
                .unrevoked_grants(|candidate| *candidate == reference.grant_id)
            {
                Ok(unrevoked) => unrevoked.contains(reference).then_some(reference),
                Err(refusal) => {
                    return by.refused_by_the_grant_owner(
                        decision,
                        refusal,
                        "the controller's revocation cannot be read now",
                    );
                }
            }
        } else {
            None
        };
        if let Err(error) = inner.branches.retire(&target.key).await {
            return by.left(
                decision,
                &error,
                "the approval branch was not retired",
                "the next pass retires it",
                matches!(error, ApprovalBranchError::Unavailable(_)),
            );
        }
        let Some(reference) = controller else {
            return Attempt::Done;
        };
        let Some(custody) = inner.controller_custody.upgrade() else {
            tracing::warn!(
                decision = %decision,
                "the runtime's custody is gone; the next pass revokes the branch controller grant"
            );
            return Attempt::NotNow;
        };
        match custody.revoke_controller(&inner.grants, &target.issuer, reference) {
            Ok(()) => Attempt::Done,
            Err(refusal) => by.refused_by_the_grant_owner(
                decision,
                refusal,
                "the branch controller grant cannot be revoked now",
            ),
        }
    }

    #[cfg(test)]
    pub(super) async fn clean_up(&self, decision: &DecisionId) -> Cleanup {
        let Some(target) = self.executed_target(decision) else {
            return Cleanup::Pending;
        };
        self.clean_up_as(&target, Attempter::Pass).await.into()
    }

    /// Settle only after both owner operations succeeded.
    async fn clean_up_as(&self, target: &CleanupTarget, by: Attempter) -> Attempt {
        let decision = &target.key.decision;
        match self.undo_as(target, by).await {
            Attempt::Done => {}
            left => return left,
        }
        match self.0.decisions.settle_cleanup(decision) {
            Ok(_)
            | Err(DecisionError::Refused {
                refusal: DecisionRefusal::NotOwed,
                ..
            }) => Attempt::Done,
            Err(error) => {
                let again = !matches!(
                    error,
                    DecisionError::Unreadable { .. } | DecisionError::NotFound(_)
                );
                by.left(
                    decision,
                    &error,
                    "the cleanup fact cannot be settled now",
                    "it settles when the decision is next cleaned up",
                    again,
                )
            }
        }
    }

    /// The approved work of the executed decision `decision`, in the branch
    /// its execution opened: seat, bind, enroll and admit it, then tell its
    /// origin it was approved, and watch it, so the branch is cleaned up
    /// when the work ends or the grant's window does. A redelivered notice
    /// admits nothing new: the admission is idempotent per decision (the
    /// approved work's input carries the decision's work id as its
    /// idempotency key), and a branch that already ended is never opened
    /// again: the origin is told how the request ended
    /// ([`Self::branch_ended`]). `None` to be asked again at a later pass.
    async fn admit_approved_work(
        &self,
        decision: &StoredDecision,
        request: &GrantChildRequest,
    ) -> Option<ApprovalConsentDeliveryState> {
        let inner = &self.0;
        let decision_id = &decision.decision_id;
        let grantee = &request.approval_branch_of;
        let expected = approval_of(decision, request)?;
        if decision.state.cleanup == DecisionCleanup::Settled {
            return self.branch_ended(decision_id, request).await;
        }
        let receipt = self.issued_approval(request, &expected).ok()?;
        let (approval, expires_at_ms) = match receipt {
            ApprovalReceipt::Issued(reference, Some(end))
                if decision.state.cleanup == DecisionCleanup::Owed =>
            {
                (reference, end)
            }
            _ => {
                // An older executor could have recorded an execution solely
                // by id. Do not admit work or retire someone else's branch.
                inner
                    .replies
                    .notify_origin(&request.origin, decision_id, AccessOutcome::Refused)
                    .await?;
                return Some(ApprovalConsentDeliveryState::Failed {
                    reason: "the held work has no matching approval branch".into(),
                });
            }
        };
        let target = self
            .cleanup_target(ApprovalBranchKey::of(decision)?, request)
            .ok()??;
        let controller = target.controller.clone()?;
        // Only the branch the execution opened runs the approved work. Once
        // it ended (its work ran, or its window passed, before this notice's
        // receipt was recorded), nothing is forked, and the origin is told
        // how its request ended. A host that cannot list every open branch
        // now answers unavailable, and the notice waits for a later pass.
        match inner.branches.open_branches().await {
            Ok(open) if open.contains(&target.key) => {}
            Ok(_) => return self.branch_ended(decision_id, request).await,
            Err(_) => return None,
        }
        // A retry after admission only owes the origin's notification.
        // A changed grantee or unavailable seat cannot undo accepted work.
        if let Some(admission) = inner.branches.admission(&target.key).await.ok()? {
            return self
                .notify_admitted(target, request, admission, expires_at_ms)
                .await;
        }
        let Some(branch) = approval_branch_principal(grantee, decision_id) else {
            return self
                .admission_refused(&target, request, "the asking agent has no branch principal")
                .await;
        };
        let Some(basis) = inner.branches.grantee_basis(grantee) else {
            return self
                .admission_refused(
                    &target,
                    request,
                    "the asking agent can no longer be branched",
                )
                .await;
        };
        if basis.controller_grant_lineage != request.controller_lineage
            || basis.represented_subject != request.terms.represented_subject
        {
            return self
                .admission_refused(&target, request, "the controller authority changed")
                .await;
        }
        if self.now_ms()? >= expires_at_ms {
            return self
                .admission_refused(
                    &target,
                    request,
                    "the approval grant's window ended before its work was admitted",
                )
                .await;
        }
        let seat = match inner.branches.seat(&target.key).await {
            Ok(seat) => seat,
            Err(ApprovalBranchError::Unavailable(_)) => return None,
            Err(_) => {
                return self
                    .admission_refused(
                        &target,
                        request,
                        "the approval branch cannot run the approved work",
                    )
                    .await;
            }
        };
        let mut approval_lineage = request.parent_lineage.clone();
        approval_lineage.push(approval);
        let mut controller_lineage = basis.controller_grant_lineage.clone();
        controller_lineage.push(controller);
        let bound = match ApprovalCarriedIngress::bind(
            decision_id,
            request,
            &branch,
            approval_lineage,
            controller_lineage,
            seat,
            &inner.decision_ingress,
        ) {
            Ok(bound) => bound,
            Err(error) => {
                tracing::error!(decision = %decision_id, %error, "approved work cannot be bound");
                return self
                    .admission_refused(&target, request, "the approved work cannot be bound")
                    .await;
            }
        };
        let custody = match inner.branches.enroll(&bound.association) {
            Ok(custody) => custody,
            Err(ApprovalBranchError::Unavailable(_)) => return None,
            Err(_) => {
                return self
                    .admission_refused(&target, request, "the approved work cannot be enrolled")
                    .await;
            }
        };
        // Seating may have awaited a different runtime. Re-observe the
        // window immediately before crossing the admission boundary.
        if self.now_ms()? >= expires_at_ms {
            return self
                .admission_refused(
                    &target,
                    request,
                    "the approval window ended while seating the branch",
                )
                .await;
        }
        let admission = match inner
            .branches
            .admit(&target.key, bound.input, custody)
            .await
        {
            Ok(admission) => admission,
            Err(ApprovalBranchError::Unavailable(_)) => return None,
            Err(_) => {
                return self
                    .admission_refused(
                        &target,
                        request,
                        "the approval branch refused the approved work",
                    )
                    .await;
            }
        };
        self.notify_admitted(target, request, admission, expires_at_ms)
            .await
    }

    async fn notify_admitted(
        &self,
        target: CleanupTarget,
        request: &GrantChildRequest,
        admission: ApprovedWorkAdmission,
        expires_at_ms: u64,
    ) -> Option<ApprovalConsentDeliveryState> {
        let inner = &self.0;
        let decision_id = target.key.decision.clone();
        let receipt = ApprovalConsentDeliveryState::Admitted {
            session_id: admission.session_id,
            input_id: admission.input_id,
        };
        // One watcher per decision in this process: a redelivered notice
        // admits nothing new and watches nothing twice.
        let watching = inner
            .watched
            .lock()
            .is_ok_and(|mut watched| watched.insert(decision_id.clone()));
        if watching {
            let watcher = self.clone();
            let ended = admission.ended;
            crate::tokio::spawn(async move {
                crate::tokio::select! {
                    () = ended => {}
                    () = watcher.wait_for_window_end(expires_at_ms) => {}
                }
                // Held weakly from here on: the watcher keeps nothing of the
                // host alive while it waits to attempt the cleanup again.
                let composition = Arc::downgrade(&watcher.0);
                drop(watcher);
                Self::clean_up_until_done(composition, &target).await;
            });
        }
        // Losing the notification must not lose the run's end observer.
        inner
            .replies
            .notify_origin(&request.origin, &decision_id, AccessOutcome::Approved)
            .await?;
        Some(receipt)
    }

    /// A timer is a wake-up, never evidence that a grant expired.
    pub(super) async fn wait_for_window_end(&self, expires_at_ms: u64) {
        loop {
            let pause = match self.now_ms() {
                Some(now) if now >= expires_at_ms => return,
                Some(now) => Duration::from_millis(expires_at_ms - now),
                None => Duration::from_secs(1),
            };
            crate::tokio::time::sleep(pause).await;
        }
    }

    /// The watcher's cleanup of `decision`, attempted until it is done: one
    /// attempt does not discharge it. While an attempt answers that a step
    /// could not be taken now (the grant owner's state or the runtime's
    /// custody was held for a moment, the grant log's fence is held, work
    /// still runs under the branch's controller grant, the host cannot
    /// retire the branch now, the cleanup fact cannot be written now), it
    /// is made again after a pause, which doubles from
    /// [`CLEANUP_RETRY_FIRST`] up to [`CLEANUP_RETRY_MAX`]: one attempt at
    /// most every 30 s for as long as the runtime's custody lives. Nothing
    /// is held across a pause, the composition included. Every step of the
    /// cleanup is idempotent, so a pass that cleans the decision up first
    /// makes the next attempt answer done; the pass stays the backstop.
    ///
    /// The attempts end before the cleanup is complete in three cases.
    /// The grant owner refuses the listing, the read of the grant or the
    /// revocation with an answer that waiting does not change
    /// ([`may_clear`]): the grant stays unrevoked, and the host's pass
    /// finds it and attempts the cleanup, as before the watcher attempted
    /// again. Or the decision cannot be read, or is not found, when its
    /// cleanup fact is settled: by then the same attempt has retired the
    /// branch and revoked the grant, so the sweep (which finds a decision
    /// through an unrevoked controller grant or an open branch) visits it
    /// no more, and only its cleanup fact stays owed, on a row that cannot
    /// be read or is gone. Or the runtime's custody object, or this
    /// composition, is dropped: that is how the end of the runtime the
    /// branch ran in is read, so a runtime that is shut down while its
    /// custody object is still held is attempted until that object goes,
    /// and the next runtime's pass sweeps what is left.
    ///
    /// A step left undone is logged at warn by the first attempt and at
    /// debug by the later ones.
    pub(super) async fn clean_up_until_done(
        composition: Weak<super::Inner>,
        target: &CleanupTarget,
    ) -> WatchedCleanup {
        let decision = &target.key.decision;
        let mut pause = CLEANUP_RETRY_FIRST;
        let mut repeat = false;
        loop {
            let Some(inner) = composition.upgrade() else {
                return WatchedCleanup::RuntimeEnded;
            };
            let watcher = Self(inner);
            let attempt = watcher
                .clean_up_as(target, Attempter::Watcher { repeat })
                .await;
            let end = match attempt {
                Attempt::Done => Some(WatchedCleanup::Done),
                Attempt::Refused => Some(WatchedCleanup::Refused),
                Attempt::NotNow if watcher.0.controller_custody.upgrade().is_none() => {
                    Some(WatchedCleanup::RuntimeEnded)
                }
                Attempt::NotNow => None,
            };
            if let Some(end) = end {
                if let Ok(mut watched) = watcher.0.watched.lock() {
                    watched.remove(decision);
                }
                return end;
            }
            drop(watcher);
            crate::tokio::time::sleep(pause).await;
            pause = pause.saturating_mul(2).min(CLEANUP_RETRY_MAX);
            repeat = true;
        }
    }

    /// The approved work of `decision_id` cannot be admitted for good: tell
    /// its origin the request was refused (no answer is coming), undo what
    /// the execution created (a step left now is the next pass's), and
    /// settle the notice failed.
    async fn admission_refused(
        &self,
        target: &CleanupTarget,
        request: &GrantChildRequest,
        reason: &str,
    ) -> Option<ApprovalConsentDeliveryState> {
        self.0
            .replies
            .notify_origin(
                &request.origin,
                &target.key.decision,
                AccessOutcome::Refused,
            )
            .await?;
        let _ = self.clean_up_as(target, Attempter::Pass).await;
        Some(ApprovalConsentDeliveryState::Failed {
            reason: reason.to_owned(),
        })
    }

    /// The branch the execution of `decision_id` opened ended before its
    /// notice's receipt was recorded (its work ran and the receipt was lost,
    /// or its window passed while the origin could not be told): nothing is
    /// forked again, and the origin is told how its request ended, from the
    /// decision's own reply fact, with no content. A settled reply is the
    /// answer the approved work gave the requester, so the origin learns the
    /// request was approved; with none, no answer is coming, and it learns
    /// the request was refused. The notice settles with the origin's
    /// receipt, and stays owed while the origin cannot be told.
    async fn branch_ended(
        &self,
        decision_id: &DecisionId,
        request: &GrantChildRequest,
    ) -> Option<ApprovalConsentDeliveryState> {
        let replied = match self.0.decisions.get(decision_id) {
            Ok(decision) => decision.state.reply_digest.is_some(),
            Err(error) => {
                tracing::warn!(
                    decision = %decision_id,
                    %error,
                    "the decision cannot be read now; its notice waits for a later pass"
                );
                return None;
            }
        };
        let outcome = if replied {
            AccessOutcome::Approved
        } else {
            AccessOutcome::Refused
        };
        tracing::info!(
            decision = %decision_id,
            outcome = outcome.as_str(),
            "the approval branch already ended: its origin is told how the request ended"
        );
        self.0
            .replies
            .notify_origin(&request.origin, decision_id, outcome)
            .await
    }

    /// Tell the origin of an ended decision that executed nothing how it
    /// ended, once what its execution created is undone: its notice settles
    /// after its cleanup, so a cleanup left now is asked for again with the
    /// notice.
    async fn notify_ended(
        &self,
        decision: &StoredDecision,
        request: &GrantChildRequest,
        outcome: AccessOutcome,
    ) -> Option<ApprovalConsentDeliveryState> {
        let branch_open = if decision.state.cleanup == DecisionCleanup::Owed {
            let key = ApprovalBranchKey::of(decision)?;
            Some(self.0.branches.open_branches().await.ok()?.contains(&key))
        } else {
            None
        };
        match self.cleanup_due(decision, branch_open) {
            Due::NotOwned => {}
            Due::Now(target) => {
                if self.clean_up_as(&target, Attempter::Pass).await != Attempt::Done {
                    return None;
                }
            }
            Due::NotYet | Due::Unknown => return None,
        }
        self.0
            .replies
            .notify_origin(&request.origin, &decision.decision_id, outcome)
            .await
    }

    /// The decision id is shared across stores holding the same subject.
    /// A listing only locates work. This decision must owe a
    /// cleanup and the grant journal must agree before either the sweep or
    /// an ended notice can undo anything.
    fn cleanup_due(&self, row: &StoredDecision, branch_open: Option<bool>) -> Due {
        if row.state.cleanup != DecisionCleanup::Owed {
            return Due::NotOwned;
        }
        if matches!(
            row.state.phase,
            DecisionPhase::Open | DecisionPhase::Approved
        ) {
            return Due::NotYet;
        }
        let Ok(request) = GrantChildRequest::of(row) else {
            return Due::Unknown;
        };
        let Some(approval) = approval_of(row, &request) else {
            return Due::Unknown;
        };
        match self.issued_approval(&request, &approval) {
            Err(_) => Due::Unknown,
            Ok(ApprovalReceipt::Absent | ApprovalReceipt::OtherGrant) => {
                if row.state.phase == DecisionPhase::Executed {
                    return Due::Unknown;
                }
                let Some(key) = ApprovalBranchKey::of(row) else {
                    return Due::Unknown;
                };
                match self.cleanup_target(key, &request) {
                    Ok(Some(target))
                        if target.controller.is_some() || branch_open == Some(true) =>
                    {
                        Due::Now(target)
                    }
                    Ok(_) => Due::NotOwned,
                    Err(_) => Due::Unknown,
                }
            }
            Ok(ApprovalReceipt::Issued(_, end)) => {
                let Some(key) = ApprovalBranchKey::of(row) else {
                    return Due::Unknown;
                };
                let Ok(Some(target)) = self.cleanup_target(key, &request) else {
                    return Due::Unknown;
                };
                if target.controller.is_none() {
                    return Due::Unknown;
                }
                if row.state.phase != DecisionPhase::Executed {
                    return Due::NotOwned;
                }
                if branch_open == Some(false) {
                    return Due::Now(target);
                }
                match (end, self.now_ms()) {
                    (Some(end), Some(now)) if now < end => Due::NotYet,
                    (Some(_), Some(_)) => Due::Now(target),
                    _ => Due::Unknown,
                }
            }
        }
    }

    /// Open branches and unrevoked controllers locate potential cleanup
    /// work. A missing or unreadable decision cannot authorize its cleanup.
    /// Once its owner can answer, a later pass tries again.
    pub(crate) async fn sweep(&self) -> Vec<(DecisionId, DecisionPassOutcome)> {
        let inner = &self.0;
        let mut hits = BTreeSet::new();
        match inner
            .grants
            .unrevoked_grants(|id| branch_of_controller(id).is_some())
        {
            Ok(grants) => hits.extend(
                grants
                    .iter()
                    .filter_map(|grant| branch_of_controller(&grant.grant_id)),
            ),
            Err(refusal) => {
                tracing::warn!(
                    %refusal,
                    "the grant owner cannot list the branch controller grants now"
                );
            }
        }
        let open = match inner.branches.open_branches().await {
            Ok(open) => Some(open.into_iter().collect::<BTreeSet<_>>()),
            Err(error) => {
                tracing::warn!(%error, "the host cannot list its approval branches now");
                None
            }
        };
        if let Some(open) = &open {
            hits.extend(open.iter().cloned());
        }
        let mut outcomes = Vec::new();
        for key in hits {
            let decision = key.decision.clone();
            let branch_open = open.as_ref().map(|open| open.contains(&key));
            let due = match inner.decisions.get(&decision) {
                Ok(row) => match ApprovalBranchKey::of(&row) {
                    Some(expected) if expected == key => self.cleanup_due(&row, branch_open),
                    Some(_) => continue,
                    None => Due::Unknown,
                },
                Err(error) => {
                    tracing::warn!(%decision, %error, "the decision cannot be read for cleanup");
                    Due::Unknown
                }
            };
            let outcome = match due {
                Due::NotYet | Due::NotOwned => continue,
                Due::Unknown => DecisionPassOutcome::Deferred(DecisionDeferral::CleanupUnsettled),
                Due::Now(target) => {
                    match Cleanup::from(self.clean_up_as(&target, Attempter::Pass).await) {
                        Cleanup::Done => DecisionPassOutcome::CleanupSettled,
                        Cleanup::Pending => {
                            DecisionPassOutcome::Deferred(DecisionDeferral::CleanupUnsettled)
                        }
                    }
                }
            };
            outcomes.push((decision, outcome));
        }
        outcomes
    }

    /// Run Core's sweep now, the one the loop's pass runs through
    /// [`DecisionExecutor::sweep`], and answer how many decisions it cleaned
    /// up. A host may call it, for example at start; the loop needs no host
    /// to call it.
    pub async fn sweep_branches(&self) -> usize {
        self.sweep()
            .await
            .iter()
            .filter(|(_, outcome)| *outcome == DecisionPassOutcome::CleanupSettled)
            .count()
    }
}

#[async_trait]
impl DecisionExecutor for GrantDecisionExecutor {
    fn kind(&self) -> &DecisionKind {
        &self.grants.0.kind
    }

    async fn execute(
        &self,
        decision: &StoredDecision,
        permit: &DecisionExecutionPermit,
    ) -> DecisionExecution {
        let inner = &self.grants.0;
        let Ok(request) = GrantChildRequest::of(decision) else {
            return refused("malformed_request");
        };
        let Some(approval) = approval_of(decision, &request) else {
            return refused("not_a_human_decision");
        };
        let descriptor = &decision.descriptor;
        let decision_id = &decision.decision_id;
        if !permit.binds(&descriptor.operation_id, &descriptor.request_digest)
            || decision.decided_consent().as_ref() != Some(permit.consent())
        {
            return DecisionExecution::Released;
        }
        match self.grants.issued_approval(&request, &approval) {
            Ok(ApprovalReceipt::Issued(..)) => return DecisionExecution::Committed,
            Ok(ApprovalReceipt::OtherGrant) => return refused("decision_carried"),
            Ok(ApprovalReceipt::Absent) => {}
            Err(GrantRefusal::Denied) => return refused("parent_refused"),
            Err(_) => return DecisionExecution::Released,
        }
        let grantee = &request.approval_branch_of;
        let terms = &request.terms;
        let Some(parent_ref) = request.parent_lineage.last() else {
            return refused("malformed_request");
        };
        let parent = match inner.grants.retained_grant(parent_ref) {
            Ok(parent) => parent,
            Err(GrantRefusal::Unavailable) => return DecisionExecution::Released,
            Err(_) => return refused("parent_refused"),
        };
        // The offering grant must still resolve before anything is opened
        // or issued.
        match inner.grants.resolve_lineage(
            &request.parent_lineage,
            &terms.issuer,
            parent.represented_subject.as_ref(),
        ) {
            Ok(_) => {}
            Err(GrantRefusal::Unavailable) => return DecisionExecution::Released,
            Err(_) => return refused("parent_refused"),
        }
        // The effective terms of now must be the presented ones.
        let Some(now_ms) = self.grants.now_ms() else {
            return DecisionExecution::Released;
        };
        let requested = approval_child_request(now_ms, request.duration_ms);
        let Ok(derived) =
            DerivedChildRestrictions::new(parent.restrictions.clone(), requested.clone())
        else {
            return refused("parent_refused");
        };
        let now_terms = child_terms(
            &parent_ref.grant_id,
            &parent,
            &terms.issuer,
            &terms.grantee,
            derived.effective(),
            &request.operation,
            terms.uses,
            &terms.requester,
            &terms.work,
        );
        if now_terms.as_ref() != Some(terms) {
            return refused("terms_changed");
        }
        // The branch, for the one subject the offering grant acts for.
        let Some(branch) = approval_branch_principal(grantee, decision_id) else {
            return refused("approval_branch_unavailable");
        };
        if branch != terms.grantee {
            return refused("malformed_request");
        }
        let Some(basis) = inner.branches.grantee_basis(grantee) else {
            return refused("approval_branch_unavailable");
        };
        if basis.represented_subject != parent.represented_subject
            || basis.controller_grant_lineage != request.controller_lineage
        {
            return refused("approval_branch_unavailable");
        }
        let Some(expires_at_ms) = window_end(derived.effective()) else {
            return refused("terms_unbounded");
        };
        let Some(key) = ApprovalBranchKey::of(decision) else {
            return DecisionExecution::Released;
        };
        let Some(intent) = branch_controller_intent(&key, grantee, &basis, &branch) else {
            return DecisionExecution::Released;
        };
        // The decision owes the cleanup of what follows before any of it
        // exists. On refusal the pass sweeps after settlement, with the
        // same ownership checks as a restart. Never undo by id here.
        if let Err(error) = inner.decisions.owe_cleanup(permit) {
            tracing::warn!(
                decision = %decision_id,
                %error,
                "the cleanup fact cannot be opened now; the execution is tried again"
            );
            return DecisionExecution::Released;
        }
        match inner
            .branches
            .open(&ApprovalBranchRequest {
                key,
                grantee: grantee.clone(),
                branch: branch.clone(),
                expires_at_ms,
            })
            .await
        {
            Ok(()) => {}
            Err(ApprovalBranchError::Unavailable(_)) => return DecisionExecution::Released,
            Err(_) => return refused("approval_branch_unavailable"),
        }
        // The branch's controller grant: a child of the grantee's own,
        // recovered on retry.
        let validity = ChildGrantValidity {
            not_before_ms: 0,
            expires_at_ms: permit.deadline_at_ms(),
            deadline: meerkat_core::time_compat::Instant::now()
                + Duration::from_millis(permit.deadline_at_ms().saturating_sub(now_ms)),
        };
        // It and the approval-carried grant are appended under one hold of
        // the grant log's admission fence, taken without waiting: while an
        // admission (or another fenced write) holds it, or it cannot be
        // taken, the decision is released before anything is issued, and a
        // later pass executes it again. The hold ends before any cleanup,
        // whose revocation takes the fence itself.
        let guard = match meerkat_core::AdmissionGuard::try_acquire(inner.grants.admission_fences())
        {
            Ok(guard) => guard,
            Err(meerkat_core::AdmissionRefusal::InProgress) => {
                tracing::info!(
                    decision = %decision_id,
                    "an admission or another fenced write holds the grant log's fence; the \
                     execution is tried again"
                );
                return DecisionExecution::Released;
            }
            Err(meerkat_core::AdmissionRefusal::Unavailable(unavailable)) => {
                tracing::warn!(
                    decision = %decision_id,
                    %unavailable,
                    "the grant log's fence cannot be taken now; the execution is tried again"
                );
                return DecisionExecution::Released;
            }
        };
        match inner
            .grants
            .issue_or_recover_child_under_exclusion(&guard, &intent, || Ok(validity))
        {
            Ok(_) => {}
            Err(ChildGrantRefusal::Denied) => return refused("approval_branch_unavailable"),
            Err(_) => return DecisionExecution::Released,
        }
        // The approval-carried grant, before the permit's deadline.
        let Some(id) = approval_grant_id(decision_id) else {
            return DecisionExecution::Released;
        };
        if !self
            .grants
            .now_ms()
            .is_some_and(|now| permit.admits_commit_at(now))
        {
            return DecisionExecution::Released;
        }
        let issued = inner.grants.issue_approval_child(
            &guard,
            &terms.issuer,
            parent_ref,
            id,
            terms.grantee.clone(),
            requested,
            approval.clone(),
            permit.deadline_at_ms(),
        );
        drop(guard);
        match issued {
            Ok(_) => DecisionExecution::Committed,
            // Unavailable includes both a refused write and an uncertain
            // append. The latter ends custody, so the read cannot answer
            // until the next owner restores the journal.
            Err(
                reason @ (ApprovalChildRefusal::Unavailable
                | ApprovalChildRefusal::AlreadyIssued
                | ApprovalChildRefusal::DecisionCarried),
            ) => match self.grants.issued_approval(&request, &approval) {
                Ok(ApprovalReceipt::Issued(..)) => DecisionExecution::Committed,
                Ok(ApprovalReceipt::Absent) if reason == ApprovalChildRefusal::Unavailable => {
                    DecisionExecution::Released
                }
                Ok(ApprovalReceipt::Absent | ApprovalReceipt::OtherGrant) => {
                    refused("decision_carried")
                }
                Err(_) => DecisionExecution::Indeterminate,
            },
            Err(ApprovalChildRefusal::DeadlineReached) => DecisionExecution::Released,
            Err(refusal) => refused(match refusal {
                ApprovalChildRefusal::BelowRule => "assurance_below_rule",
                ApprovalChildRefusal::TermsDiffer => "terms_changed",
                ApprovalChildRefusal::Unbounded => "terms_unbounded",
                ApprovalChildRefusal::NoChildRule => "no_child_approval_rule",
                _ => "parent_refused",
            }),
        }
    }

    async fn committed(
        &self,
        decision: &StoredDecision,
    ) -> Result<bool, DecisionExecutorRecordUnavailable> {
        let request = GrantChildRequest::of(decision)
            .map_err(|error| DecisionExecutorRecordUnavailable(error.to_string()))?;
        let approval = approval_of(decision, &request).ok_or_else(|| {
            DecisionExecutorRecordUnavailable("the held approval cannot be read".into())
        })?;
        self.grants
            .issued_approval(&request, &approval)
            .map(|receipt| matches!(receipt, ApprovalReceipt::Issued(..)))
            .map_err(|refusal| DecisionExecutorRecordUnavailable(refusal.to_string()))
    }

    async fn deliver_notice(
        &self,
        decision: &StoredDecision,
    ) -> Option<ApprovalConsentDeliveryState> {
        let Ok(request) = GrantChildRequest::of(decision) else {
            return Some(ApprovalConsentDeliveryState::Failed {
                reason: "not a readable grant.child request".to_owned(),
            });
        };
        let outcome = match decision.state.phase {
            DecisionPhase::Executed => {
                return self.grants.admit_approved_work(decision, &request).await;
            }
            DecisionPhase::Rejected => AccessOutcome::Declined,
            DecisionPhase::Expired => AccessOutcome::Expired,
            DecisionPhase::Withdrawn => AccessOutcome::Withdrawn,
            DecisionPhase::ExecutionRefused => AccessOutcome::Refused,
            DecisionPhase::Open | DecisionPhase::Approved => return None,
        };
        self.grants.notify_ended(decision, &request, outcome).await
    }

    async fn sweep(&self) -> Vec<(DecisionId, DecisionPassOutcome)> {
        self.grants.sweep().await
    }
}
