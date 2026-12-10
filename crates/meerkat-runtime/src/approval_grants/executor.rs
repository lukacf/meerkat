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
    ConsentProvenance, DecisionCleanup, DecisionEvidence, DecisionId, DecisionKind, DecisionPhase,
    DecisionReference, DecisionTier, StoredDecision,
};
use meerkat_core::approval::{ApprovalAssurance, ApprovalConsentDeliveryState};

use super::ApprovalGrants;
use super::body::{
    GrantChildRequest, approval_branch_principal, approval_grant_id, branch_controller_grant_id,
    decision_of_branch_controller,
};
use super::ingress::ApprovalCarriedIngress;
use super::offer::{approval_child_request, branch_controller_intent, child_terms};
use super::seams::{AccessOutcome, ApprovalBranchError, ApprovalBranchRequest};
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
/// again. A commit landed exactly when that grant exists. The
/// decision's notice admits the approved work into the branch the execution
/// opened, then tells the origin it was approved; an admission that fails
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

/// The approval a permit's provenance carries: a person's decision for the
/// rule's approver id, with the decider's assurance. `None` for anything
/// else: kinds of this track are decided by people only.
fn approval_of(
    decision: &StoredDecision,
    permit: &DecisionExecutionPermit,
    request: &GrantChildRequest,
) -> Option<GrantApproval> {
    let ConsentProvenance::Decided {
        decision_id,
        tier: DecisionTier::Human,
        approver_id,
        evidence: DecisionEvidence::Human { assurance, .. },
        ..
    } = permit.consent()
    else {
        return None;
    };
    if decision_id != &decision.decision_id {
        return None;
    }
    let assurance = match assurance {
        ApprovalAssurance::PersonAuthenticated => GrantDecisionAssurance::PersonAuthenticated,
        ApprovalAssurance::ServiceCredential => GrantDecisionAssurance::ServiceCredential,
        ApprovalAssurance::DeviceTrusted => GrantDecisionAssurance::DeviceTrusted,
    };
    let terms = &request.terms;
    Some(GrantApproval {
        decision_id: decision_id.clone(),
        approver_id: approver_id.clone(),
        tier: GrantDecisionTier::Human,
        assurance,
        request_digest: permit.request_digest().clone(),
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
    Now,
    /// Its execution may still be in flight, or its work may still run.
    NotYet,
    /// It cannot be told now: nothing is done this pass.
    Unknown,
    /// Its cleanup is settled and no controller grant of it is left: a
    /// branch its host would not retire stays listed, and nothing more is
    /// done or reported for it.
    Settled,
}

impl ApprovalGrants {
    /// The issued approval-carried grant of `decision`, when one landed.
    fn issued_approval(
        &self,
        decision: &DecisionId,
    ) -> Result<Option<GrantLineageRef>, GrantRefusal> {
        let id = approval_grant_id(decision).ok_or(GrantRefusal::Denied)?;
        self.0.grants.issued_reference(&id)
    }

    /// Undo what the execution of `decision` created outside the decision
    /// store: retire its approval branch (retiring a retired or never
    /// opened branch is done), then revoke the branch's controller grant
    /// when one was issued and is not revoked. Each step is taken once; a
    /// step that cannot be taken now is logged and left to the next pass,
    /// which finds the unrevoked controller grant or the open branch again.
    pub(crate) async fn undo(&self, decision: &DecisionId) -> Cleanup {
        self.undo_as(decision, Attempter::Pass).await.into()
    }

    /// [`Self::undo`], made by `by`, answering whether a step that was not
    /// taken may be taken later.
    async fn undo_as(&self, decision: &DecisionId, by: Attempter) -> Attempt {
        let inner = &self.0;
        match inner.branches.retire(decision).await {
            Ok(()) => {}
            Err(ApprovalBranchError::Refused(reason)) => by.note(
                decision,
                &reason,
                "the host refused to retire the approval branch; its controller grant is \
                 revoked all the same",
            ),
            Err(error) => {
                return by.left(
                    decision,
                    &error,
                    "the approval branch cannot be retired now",
                    "the next pass retires it",
                    true,
                );
            }
        }
        let Some(id) = branch_controller_grant_id(decision) else {
            tracing::error!(
                decision = %decision,
                "the decision derives no branch controller grant id"
            );
            return Attempt::NotNow;
        };
        let reference = match inner.grants.unrevoked_grants(|candidate| *candidate == id) {
            Ok(mut unrevoked) => match unrevoked.pop() {
                Some(reference) => reference,
                // Never issued, or revoked already.
                None => return Attempt::Done,
            },
            Err(refusal) => {
                return by.refused_by_the_grant_owner(
                    decision,
                    refusal,
                    "the grant owner cannot say now whether the branch controller grant is \
                     revoked",
                );
            }
        };
        let issuer = match inner.grants.retained_grant(&reference) {
            Ok(retained) => retained.issuer,
            Err(refusal) => {
                return by.refused_by_the_grant_owner(
                    decision,
                    refusal,
                    "the branch controller grant cannot be read now",
                );
            }
        };
        let Some(custody) = inner.controller_custody.upgrade() else {
            tracing::warn!(
                decision = %decision,
                "the runtime's custody is gone; the next pass revokes the branch controller grant"
            );
            return Attempt::NotNow;
        };
        match custody.revoke_controller(&inner.grants, &issuer, &reference) {
            Ok(()) => Attempt::Done,
            Err(refusal) => by.refused_by_the_grant_owner(
                decision,
                refusal,
                "the branch controller grant cannot be revoked now",
            ),
        }
    }

    /// Undo what the execution of `decision` created ([`Self::undo`]), then
    /// settle the decision's cleanup fact. A decision that owes none (its
    /// execution never opened one) is done once both steps are.
    pub(crate) async fn clean_up(&self, decision: &DecisionId) -> Cleanup {
        self.clean_up_as(decision, Attempter::Pass).await.into()
    }

    /// [`Self::clean_up`], made by `by`, answering whether a step that was
    /// not taken may be taken later. A decision that cannot be read, or is
    /// not found, when its cleanup fact is settled stays so however often
    /// it is asked.
    async fn clean_up_as(&self, decision: &DecisionId, by: Attempter) -> Attempt {
        match self.undo_as(decision, by).await {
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
        let approval = match self.issued_approval(decision_id) {
            Ok(Some(approval)) => approval,
            Ok(None) => {
                return self
                    .admission_refused(decision_id, request, "the approval grant was never issued")
                    .await;
            }
            Err(_) => return None,
        };
        // Only the branch the execution opened runs the approved work. Once
        // it ended (its work ran, or its window passed, before this notice's
        // receipt was recorded), nothing is forked, and the origin is told
        // how its request ended. A host that cannot list every open branch
        // now answers unavailable, and the notice waits for a later pass.
        match inner.branches.open_branches().await {
            Ok(open) if open.contains(decision_id) => {}
            Ok(_) => return self.branch_ended(decision_id, request).await,
            Err(_) => return None,
        }
        let Some(branch) = approval_branch_principal(grantee, decision_id) else {
            return self
                .admission_refused(
                    decision_id,
                    request,
                    "the asking agent has no branch principal",
                )
                .await;
        };
        let Some(basis) = inner.branches.grantee_basis(grantee) else {
            return self
                .admission_refused(
                    decision_id,
                    request,
                    "the asking agent can no longer be branched",
                )
                .await;
        };
        let controller = match branch_controller_grant_id(decision_id)
            .map(|id| inner.grants.issued_reference(&id))
        {
            Some(Ok(Some(controller))) => controller,
            Some(Ok(None)) | None => {
                return self
                    .admission_refused(
                        decision_id,
                        request,
                        "the branch controller grant was never issued",
                    )
                    .await;
            }
            Some(Err(_)) => return None,
        };
        let expires_at_ms = match inner.grants.retained_grant(&approval) {
            Ok(retained) => match window_end(&retained.restrictions) {
                Some(end) => end,
                None => {
                    return self
                        .admission_refused(decision_id, request, "the approval grant has no window")
                        .await;
                }
            },
            Err(GrantRefusal::Unavailable) => return None,
            Err(_) => {
                return self
                    .admission_refused(decision_id, request, "the approval grant is not retained")
                    .await;
            }
        };
        if self.now_ms().is_some_and(|now| now >= expires_at_ms) {
            return self
                .admission_refused(
                    decision_id,
                    request,
                    "the approval grant's window ended before its work was admitted",
                )
                .await;
        }
        let seat = match inner.branches.seat(decision_id).await {
            Ok(seat) => seat,
            Err(ApprovalBranchError::Unavailable(_)) => return None,
            Err(_) => {
                return self
                    .admission_refused(
                        decision_id,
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
                    .admission_refused(decision_id, request, "the approved work cannot be bound")
                    .await;
            }
        };
        let custody = match inner.branches.enroll(&bound.association) {
            Ok(custody) => custody,
            Err(ApprovalBranchError::Unavailable(_)) => return None,
            Err(_) => {
                return self
                    .admission_refused(decision_id, request, "the approved work cannot be enrolled")
                    .await;
            }
        };
        let admission = match inner
            .branches
            .admit(decision_id, bound.input, custody)
            .await
        {
            Ok(admission) => admission,
            Err(ApprovalBranchError::Unavailable(_)) => return None,
            Err(_) => {
                return self
                    .admission_refused(
                        decision_id,
                        request,
                        "the approval branch refused the approved work",
                    )
                    .await;
            }
        };
        // The origin learns its request was approved once the work is
        // admitted, never before; nothing of the work reaches it.
        inner
            .replies
            .notify_origin(&request.origin, decision_id, AccessOutcome::Approved)
            .await?;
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
            let decision_id = decision_id.clone();
            let ended = admission.ended;
            crate::tokio::spawn(async move {
                let left_ms = watcher
                    .now_ms()
                    .map_or(0, |now| expires_at_ms.saturating_sub(now));
                crate::tokio::select! {
                    () = ended => {}
                    () = crate::tokio::time::sleep(Duration::from_millis(left_ms)) => {}
                }
                // Held weakly from here on: the watcher keeps nothing of the
                // host alive while it waits to attempt the cleanup again.
                let composition = Arc::downgrade(&watcher.0);
                drop(watcher);
                Self::clean_up_until_done(composition, &decision_id).await;
            });
        }
        Some(receipt)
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
        decision: &DecisionId,
    ) -> WatchedCleanup {
        let mut pause = CLEANUP_RETRY_FIRST;
        let mut repeat = false;
        loop {
            let Some(inner) = composition.upgrade() else {
                return WatchedCleanup::RuntimeEnded;
            };
            let watcher = Self(inner);
            let attempt = watcher
                .clean_up_as(decision, Attempter::Watcher { repeat })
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
        decision_id: &DecisionId,
        request: &GrantChildRequest,
        reason: &str,
    ) -> Option<ApprovalConsentDeliveryState> {
        self.0
            .replies
            .notify_origin(&request.origin, decision_id, AccessOutcome::Refused)
            .await?;
        let _ = self.clean_up(decision_id).await;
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
        if self.clean_up(&decision.decision_id).await == Cleanup::Pending {
            return None;
        }
        self.0
            .replies
            .notify_origin(&request.origin, &decision.decision_id, outcome)
            .await
    }

    /// Whether the cleanup of `decision` is due, read from its decision
    /// (`branch_open`: whether the host lists its branch open, `None` when
    /// the host could not list its branches now; `controller_unrevoked`:
    /// whether its branch controller grant is unrevoked, `None` when the
    /// grant owner could not say now).
    fn cleanup_due(
        &self,
        decision: &DecisionId,
        branch_open: Option<bool>,
        controller_unrevoked: Option<bool>,
    ) -> Due {
        match self.0.decisions.get(decision) {
            // Undone and settled: a branch its host would not retire stays
            // listed, and nothing more is done or reported for it.
            Ok(row)
                if row.state.cleanup == DecisionCleanup::Settled
                    && controller_unrevoked == Some(false) =>
            {
                Due::Settled
            }
            Ok(row) => match row.state.phase {
                // Its execution may be in flight, or run again.
                DecisionPhase::Open | DecisionPhase::Approved => Due::NotYet,
                // Nothing runs once its branch is gone, or its window passed.
                DecisionPhase::Executed => match branch_open {
                    Some(false) => Due::Now,
                    _ => self.window_passed(decision),
                },
                DecisionPhase::Rejected
                | DecisionPhase::Expired
                | DecisionPhase::Withdrawn
                | DecisionPhase::ExecutionRefused => Due::Now,
            },
            // A decision this binary cannot read (or that is gone) is
            // cleaned up once its approval grant's window must have passed.
            Err(DecisionError::Unreadable { .. } | DecisionError::NotFound(_)) => {
                self.window_passed(decision)
            }
            Err(error) => {
                tracing::warn!(
                    decision = %decision,
                    %error,
                    "the decision cannot be read now; its cleanup waits for the next pass"
                );
                Due::Unknown
            }
        }
    }

    /// Whether the window of the approval-carried grant of `decision` has
    /// passed, read from the grant owner: with no such grant issued, no
    /// work can run in the branch, and its cleanup is due now.
    fn window_passed(&self, decision: &DecisionId) -> Due {
        let approval = match self.issued_approval(decision) {
            Ok(Some(approval)) => approval,
            Ok(None) => return Due::Now,
            Err(_) => return Due::Unknown,
        };
        match self.0.grants.retained_grant(&approval) {
            Ok(retained) => match (window_end(&retained.restrictions), self.now_ms()) {
                (_, None) => Due::Unknown,
                (Some(end), Some(now)) if now < end => Due::NotYet,
                _ => Due::Now,
            },
            Err(GrantRefusal::Unavailable) => Due::Unknown,
            Err(_) => Due::Now,
        }
    }

    /// Core's sweep of the cleanup that is due, from durable state: the
    /// unrevoked branch controller grants, read from the grant owner's
    /// resident state (restored whole from its journal: no store is read
    /// and nothing is woken), and the branches the host lists open; for
    /// each, one read of its decision. A branch whose decision may still
    /// execute, or whose work may still run within its window, is kept; for
    /// every other one the branch is retired, its controller grant revoked
    /// and its decision's cleanup fact settled. A decision whose cleanup is
    /// settled and whose controller grant is revoked is left as it is: a
    /// branch its host would not retire stays listed, and its cleanup is
    /// reported once, by the pass that settled it. Each step that cannot be
    /// taken now is left for the next pass. The loop runs it at each pass
    /// ([`DecisionExecutor::sweep`]).
    pub(crate) async fn sweep(&self) -> Vec<(DecisionId, DecisionPassOutcome)> {
        let inner = &self.0;
        let mut hits = BTreeSet::new();
        // The decisions whose branch controller grant is unrevoked, when the
        // grant owner can say now.
        let unrevoked = match inner
            .grants
            .unrevoked_grants(|id| decision_of_branch_controller(id).is_some())
        {
            Ok(grants) => Some(
                grants
                    .iter()
                    .filter_map(|grant| decision_of_branch_controller(&grant.grant_id))
                    .collect::<BTreeSet<_>>(),
            ),
            Err(refusal) => {
                tracing::warn!(
                    %refusal,
                    "the grant owner cannot list the branch controller grants now"
                );
                None
            }
        };
        if let Some(unrevoked) = &unrevoked {
            hits.extend(unrevoked.iter().cloned());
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
        for decision in hits {
            let branch_open = open.as_ref().map(|open| open.contains(&decision));
            let controller_unrevoked = unrevoked
                .as_ref()
                .map(|unrevoked| unrevoked.contains(&decision));
            let outcome = match self.cleanup_due(&decision, branch_open, controller_unrevoked) {
                Due::NotYet | Due::Settled => continue,
                Due::Unknown => DecisionPassOutcome::Deferred(DecisionDeferral::CleanupUnsettled),
                Due::Now => match self.clean_up(&decision).await {
                    Cleanup::Done => DecisionPassOutcome::CleanupSettled,
                    Cleanup::Pending => {
                        DecisionPassOutcome::Deferred(DecisionDeferral::CleanupUnsettled)
                    }
                },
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
        let Some(approval) = approval_of(decision, permit, &request) else {
            return refused("not_a_human_decision");
        };
        let decision_id = &decision.decision_id;
        // A commit that already landed under this decision is its commit.
        match self.grants.issued_approval(decision_id) {
            Ok(Some(_)) => return DecisionExecution::Committed,
            Ok(None) => {}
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
        if basis.represented_subject != parent.represented_subject {
            return refused("approval_branch_unavailable");
        }
        let Some(expires_at_ms) = window_end(derived.effective()) else {
            return refused("terms_unbounded");
        };
        let Some(intent) = branch_controller_intent(decision_id, grantee, &basis, &branch) else {
            return DecisionExecution::Released;
        };
        // The decision owes the cleanup of what follows before any of it
        // exists.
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
                decision: decision_id.clone(),
                grantee: grantee.clone(),
                branch: branch.clone(),
                expires_at_ms,
            })
            .await
        {
            Ok(()) => {}
            Err(ApprovalBranchError::Unavailable(_)) => return DecisionExecution::Released,
            Err(_) => {
                let _ = self.grants.undo(decision_id).await;
                return refused("approval_branch_unavailable");
            }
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
            Err(ChildGrantRefusal::Denied) => {
                drop(guard);
                let _ = self.grants.undo(decision_id).await;
                return refused("approval_branch_unavailable");
            }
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
            approval,
        );
        drop(guard);
        match issued {
            Ok(_) => DecisionExecution::Committed,
            Err(ApprovalChildRefusal::Unavailable) => DecisionExecution::Released,
            Err(ApprovalChildRefusal::AlreadyIssued | ApprovalChildRefusal::DecisionCarried) => {
                match self.grants.issued_approval(decision_id) {
                    Ok(Some(_)) => DecisionExecution::Committed,
                    Ok(None) => refused("decision_carried"),
                    Err(_) => DecisionExecution::Released,
                }
            }
            Err(refusal) => {
                let _ = self.grants.undo(decision_id).await;
                refused(match refusal {
                    ApprovalChildRefusal::BelowRule => "assurance_below_rule",
                    ApprovalChildRefusal::TermsDiffer => "terms_changed",
                    ApprovalChildRefusal::Unbounded => "terms_unbounded",
                    ApprovalChildRefusal::NoChildRule => "no_child_approval_rule",
                    _ => "parent_refused",
                })
            }
        }
    }

    async fn committed(
        &self,
        decision: &StoredDecision,
    ) -> Result<bool, DecisionExecutorRecordUnavailable> {
        self.grants
            .issued_approval(&decision.decision_id)
            .map(|issued| issued.is_some())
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
