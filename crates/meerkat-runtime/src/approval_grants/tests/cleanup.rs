//! Rows of an approval branch's cleanup: the branch is retired and its
//! controller grant revoked from durable state, by Core's pass, whatever the
//! process or the custody did in between; the sweep's reading of each
//! decision phase; the origin told how an admission that failed for good,
//! or a branch that already ended, ended; a branch listing the host cannot
//! give whole; and a branch the host will not retire.

use std::sync::atomic::AtomicU32;

use meerkat_authorization::grants::GrantRefusal;
use meerkat_core::approval::ApprovalStoreError;
use meerkat_core::approval::decision::{
    DecisionExecutorClaim, DecisionKind, DecisionListFilter, DecisionPage, DecisionRow,
    DecisionSubjectKey, Sha256Digest, UnreadableDecision,
};

use super::*;
use crate::decision::DecisionDeferral;

/// The runtime's native custody, busy while `refusing`: every revoke is
/// refused as unavailable, as when some session's mutation gate or driver is
/// held at each try.
struct BusyCustody {
    refusing: AtomicBool,
    tries: AtomicU32,
}

impl BusyCustody {
    fn busy() -> Arc<Self> {
        Arc::new(Self {
            refusing: AtomicBool::new(true),
            tries: AtomicU32::new(0),
        })
    }

    fn free(&self) {
        self.refusing.store(false, Ordering::SeqCst);
    }

    fn tries(&self) -> u32 {
        self.tries.load(Ordering::SeqCst)
    }
}

impl ApprovalControllerCustody for BusyCustody {
    fn revoke_controller(
        &self,
        grants: &LocalGrantAuthority,
        issuer: &PrincipalRef,
        grant: &GrantLineageRef,
    ) -> Result<(), GrantRefusal> {
        self.tries.fetch_add(1, Ordering::SeqCst);
        if self.refusing.load(Ordering::SeqCst) {
            return Err(GrantRefusal::Unavailable);
        }
        grants.revoke(
            &meerkat_core::AdmissionGuard::none(),
            issuer,
            grant,
            &mut AnyCustody,
        )
    }
}

/// The decision store, whose read of one decision answers unavailable, a
/// row this binary cannot decode, or no row at all, when the row sets it.
#[derive(Default)]
struct DecisionRows {
    inner: InMemoryDecisionStore,
    unavailable: Mutex<Option<DecisionId>>,
    unreadable: Mutex<Option<DecisionId>>,
    missing: Mutex<Option<DecisionId>>,
}

impl DecisionRows {
    fn unavailable_for(&self, decision: &DecisionId) {
        *self.unavailable.lock().expect("unavailable") = Some(decision.clone());
    }

    fn unreadable_for(&self, decision: &DecisionId) {
        *self.unreadable.lock().expect("unreadable") = Some(decision.clone());
    }

    fn missing_for(&self, decision: &DecisionId) {
        *self.missing.lock().expect("missing") = Some(decision.clone());
    }

    fn readable(&self) {
        *self.unavailable.lock().expect("unavailable") = None;
        *self.unreadable.lock().expect("unreadable") = None;
        *self.missing.lock().expect("missing") = None;
    }
}

impl DecisionStore for DecisionRows {
    fn get(&self, decision_id: &DecisionId) -> Result<Option<DecisionRow>, ApprovalStoreError> {
        if self.unavailable.lock().expect("unavailable").as_ref() == Some(decision_id) {
            return Err(ApprovalStoreError::Contended);
        }
        if self.missing.lock().expect("missing").as_ref() == Some(decision_id) {
            return Ok(None);
        }
        if self.unreadable.lock().expect("unreadable").as_ref() == Some(decision_id) {
            return Ok(Some(DecisionRow::Unreadable(UnreadableDecision::new(
                decision_id.as_str(),
                "a row this binary cannot decode",
            ))));
        }
        self.inner.get(decision_id)
    }

    fn insert_if_absent(&self, row: &StoredDecision) -> Result<(), ApprovalStoreError> {
        self.inner.insert_if_absent(row)
    }

    fn replace_if_revision(
        &self,
        expected_revision: u64,
        row: &StoredDecision,
    ) -> Result<(), ApprovalStoreError> {
        self.inner.replace_if_revision(expected_revision, row)
    }

    fn list(
        &self,
        filter: &DecisionListFilter,
        after: Option<&str>,
        limit: usize,
    ) -> Result<DecisionPage, ApprovalStoreError> {
        self.inner.list(filter, after, limit)
    }

    fn owed(&self, after: Option<&str>, limit: usize) -> Result<DecisionPage, ApprovalStoreError> {
        self.inner.owed(after, limit)
    }

    fn due(
        &self,
        now_ms: u64,
        after: Option<&str>,
        limit: usize,
    ) -> Result<DecisionPage, ApprovalStoreError> {
        self.inner.due(now_ms, after, limit)
    }

    fn count(&self, filter: &DecisionListFilter) -> Result<u64, ApprovalStoreError> {
        self.inner.count(filter)
    }

    fn is_persistent(&self) -> bool {
        self.inner.is_persistent()
    }

    fn claim_executor_kind(
        &self,
        kind: &DecisionKind,
    ) -> Result<DecisionExecutorClaim, ApprovalStoreError> {
        self.inner.claim_executor_kind(kind)
    }
}

#[tokio::test(start_paused = true)]
async fn a_controller_grant_whose_custody_refuses_every_try_is_revoked_by_the_next_pass() {
    let custody = BusyCustody::busy();
    let fixture = Fixture::with(Terms {
        custody: Some(custody.clone()),
        ..Terms::default()
    });
    let decision = executed(&fixture).await;
    settle_the_notice(&fixture, &decision);
    // The approved work ended: the branch retires, and the runtime's custody
    // refuses every try to revoke its controller grant.
    assert_eq!(
        fixture.grants.clean_up(&decision).await,
        executor::Cleanup::Pending,
        "the revoke is left to the next pass"
    );
    assert_eq!(fixture.branches.retired(), vec![decision.clone()]);
    assert!(custody.tries() > 0, "the revoke was tried");
    assert!(
        controller_current(&fixture, &decision),
        "the busy custody revoked nothing"
    );
    assert_eq!(
        fixture.stored(&decision).state.cleanup,
        DecisionCleanup::Owed,
        "the decision still owes its cleanup"
    );
    // Once the custody frees, Core's next pass revokes it and settles the
    // decision's cleanup.
    custody.free();
    let pass = fixture.executor_loop().pass().await;
    assert!(
        pass.outcomes
            .contains(&(decision.clone(), DecisionPassOutcome::CleanupSettled)),
        "{pass:?}"
    );
    assert!(
        !controller_current(&fixture, &decision),
        "the next pass revoked the retired branch's controller grant"
    );
    assert_eq!(
        fixture.stored(&decision).state.cleanup,
        DecisionCleanup::Settled
    );
}

/// Whether the grant owner lists the branch controller grant of `decision`
/// as issued and not revoked.
fn controller_unrevoked(owner: &LocalGrantAuthority, decision: &DecisionId) -> bool {
    !owner
        .unrevoked_grants(|id| {
            super::super::body::branch_of_controller(id)
                .is_some_and(|key| key.decision == *decision)
        })
        .expect("the grant owner lists its unrevoked grants")
        .is_empty()
}

/// A watcher's attempts at the cleanup of `decision`, as the approved
/// work's watcher makes them once the work ended.
fn watching(
    fixture: &Fixture,
    decision: &DecisionId,
) -> tokio::task::JoinHandle<executor::WatchedCleanup> {
    let composition = Arc::downgrade(&fixture.grants.0);
    let target = fixture
        .grants
        .executed_target(decision)
        .expect("bound controller");
    tokio::spawn(async move { ApprovalGrants::clean_up_until_done(composition, &target).await })
}

/// How a watcher's attempts ended, within a bound far past its longest pause.
async fn watched(
    watcher: tokio::task::JoinHandle<executor::WatchedCleanup>,
) -> executor::WatchedCleanup {
    tokio::time::timeout(std::time::Duration::from_mins(10), watcher)
        .await
        .expect("the watcher's attempts end")
        .expect("the watcher does not panic")
}

/// Wait until the custody was asked to revoke `tries` times, within a bound
/// far past the watcher's longest pause.
async fn tried(custody: &BusyCustody, tries: u32) {
    tokio::time::timeout(std::time::Duration::from_mins(10), async {
        while custody.tries() < tries {
            tokio::time::sleep(std::time::Duration::from_millis(1)).await;
        }
    })
    .await
    .unwrap_or_else(|_| {
        panic!(
            "the watcher attempts the revocation {tries} times: {} made",
            custody.tries()
        )
    });
}

/// One refused attempt does not discharge a watcher's cleanup: while the
/// runtime's custody refuses the revocation, each attempt leaves the grant
/// unrevoked and the cleanup owed, and the watcher attempts again; once the
/// custody frees, its next attempt revokes the grant and settles the
/// decision's cleanup, with no pass.
#[tokio::test(start_paused = true)]
async fn a_watchers_refused_cleanup_is_attempted_again_until_it_is_done() {
    let custody = BusyCustody::busy();
    let fixture = Fixture::with(Terms {
        custody: Some(custody.clone()),
        ..Terms::default()
    });
    let decision = executed(&fixture).await;
    let watcher = watching(&fixture, &decision);
    tried(&custody, 3).await;
    assert!(
        !watcher.is_finished(),
        "a refused attempt does not end the watcher"
    );
    assert!(
        controller_unrevoked(&fixture.owner, &decision),
        "the busy custody revoked nothing"
    );
    assert_eq!(
        fixture.stored(&decision).state.cleanup,
        DecisionCleanup::Owed,
        "the decision still owes its cleanup"
    );
    let refused = custody.tries();
    custody.free();
    assert_eq!(watched(watcher).await, executor::WatchedCleanup::Done);
    assert_eq!(
        custody.tries(),
        refused + 1,
        "the first attempt after the custody freed revoked the grant"
    );
    assert!(
        !controller_unrevoked(&fixture.owner, &decision),
        "the watcher's next attempt revoked the retired branch's controller grant"
    );
    assert_eq!(
        fixture.stored(&decision).state.cleanup,
        DecisionCleanup::Settled
    );
}

/// A cleanup that is refused at every attempt is attempted at the back-off's
/// bound, not in a spin: in ten minutes the watcher makes its first attempt,
/// twelve more after pauses that double from 10 ms, and then one every 30 s.
#[tokio::test(start_paused = true)]
async fn a_persistently_refused_cleanup_is_attempted_at_the_back_offs_bound() {
    let custody = BusyCustody::busy();
    let fixture = Fixture::with(Terms {
        custody: Some(custody.clone()),
        ..Terms::default()
    });
    let decision = executed(&fixture).await;
    let watcher = watching(&fixture, &decision);
    tokio::time::sleep(std::time::Duration::from_mins(10)).await;
    assert_eq!(
        custody.tries(),
        31,
        "one attempt at once, twelve after pauses doubling from 10 ms (40.95 s in all), \
         then one every 30 s"
    );
    assert!(
        !watcher.is_finished(),
        "the watcher keeps attempting while the runtime lives"
    );
    assert!(
        controller_unrevoked(&fixture.owner, &decision),
        "the busy custody revoked nothing"
    );
}

/// A watcher's attempts end without the cleanup once the runtime's custody
/// object is dropped (that is how the end of the runtime the branch ran in
/// is read): the grant stays unrevoked and the cleanup owed, for the next
/// runtime's pass.
#[tokio::test(start_paused = true)]
async fn a_watchers_attempts_end_when_the_runtimes_custody_is_gone() {
    let custody = BusyCustody::busy();
    let fixture = Fixture::with(Terms {
        custody: Some(custody.clone()),
        ..Terms::default()
    });
    let decision = executed(&fixture).await;
    let watcher = watching(&fixture, &decision);
    tried(&custody, 2).await;
    let Fixture {
        _custody: runtime_custody,
        owner,
        decisions,
        grants: _grants,
        ..
    } = fixture;
    drop(runtime_custody);
    drop(custody);
    assert_eq!(
        watched(watcher).await,
        executor::WatchedCleanup::RuntimeEnded
    );
    assert!(
        controller_unrevoked(&owner, &decision),
        "nothing revoked the grant"
    );
    assert_eq!(
        decisions
            .get(&decision)
            .expect("the decision")
            .state
            .cleanup,
        DecisionCleanup::Owed,
        "the cleanup stays owed for the next runtime's pass"
    );
}

/// A watcher holds nothing of the host between two attempts: once the host
/// drops its composition of approval-carried grants, the watcher's attempts
/// end.
#[tokio::test(start_paused = true)]
async fn a_watcher_between_attempts_does_not_keep_its_composition_alive() {
    let custody = BusyCustody::busy();
    let fixture = Fixture::with(Terms {
        custody: Some(custody.clone()),
        ..Terms::default()
    });
    let decision = executed(&fixture).await;
    let watcher = watching(&fixture, &decision);
    tried(&custody, 2).await;
    let Fixture { grants, .. } = fixture;
    let composition = Arc::downgrade(&grants.0);
    drop(grants);
    assert!(
        composition.upgrade().is_none(),
        "between two attempts the host's is the only composition held"
    );
    assert_eq!(
        watched(watcher).await,
        executor::WatchedCleanup::RuntimeEnded
    );
}

/// The runtime's native custody answering every revoke with one refusal of
/// the grant owner, and counting the tries.
struct RefusingCustody {
    refusal: GrantRefusal,
    tries: AtomicU32,
}

impl ApprovalControllerCustody for RefusingCustody {
    fn revoke_controller(
        &self,
        _grants: &LocalGrantAuthority,
        _issuer: &PrincipalRef,
        _grant: &GrantLineageRef,
    ) -> Result<(), GrantRefusal> {
        self.tries.fetch_add(1, Ordering::SeqCst);
        Err(self.refusal)
    }
}

/// Which refusals of the grant owner a watcher attempts again: the ones
/// that may clear by themselves, and no other.
#[test]
fn only_a_grant_owners_refusal_that_may_clear_is_attempted_again() {
    for (refusal, clears) in [
        (GrantRefusal::Unavailable, true),
        (GrantRefusal::AdmissionFence, true),
        (GrantRefusal::ControllerInUse, true),
        (GrantRefusal::Denied, false),
        (GrantRefusal::Duplicate, false),
    ] {
        assert_eq!(executor::may_clear(refusal), clears, "{refusal:?}");
    }
}

/// A revocation the grant owner refuses with an answer that waiting does
/// not change ends the watcher's attempts after the first: the cleanup is
/// left to the host's pass, which attempts it as before.
#[tokio::test(start_paused = true)]
async fn a_revocation_refused_for_good_ends_the_watchers_attempts() {
    let custody = Arc::new(RefusingCustody {
        refusal: GrantRefusal::Denied,
        tries: AtomicU32::new(0),
    });
    let fixture = Fixture::with(Terms {
        custody: Some(custody.clone()),
        ..Terms::default()
    });
    let decision = executed(&fixture).await;
    settle_the_notice(&fixture, &decision);
    let watcher = watching(&fixture, &decision);
    assert_eq!(watched(watcher).await, executor::WatchedCleanup::Refused);
    tokio::time::sleep(std::time::Duration::from_mins(10)).await;
    assert_eq!(
        custody.tries.load(Ordering::SeqCst),
        1,
        "the watcher made one attempt and none after"
    );
    assert!(
        controller_unrevoked(&fixture.owner, &decision),
        "nothing revoked the grant"
    );
    assert_eq!(
        fixture.stored(&decision).state.cleanup,
        DecisionCleanup::Owed,
        "the cleanup stays owed for the host's pass"
    );
    let pass = fixture.executor_loop().pass().await;
    assert!(
        pass.outcomes.contains(&(
            decision.clone(),
            DecisionPassOutcome::Deferred(DecisionDeferral::CleanupUnsettled)
        )),
        "the pass attempts the cleanup as before: {pass:?}"
    );
    assert_eq!(custody.tries.load(Ordering::SeqCst), 2);
}

/// A watcher's attempts on a decision whose read, when its cleanup fact is
/// settled, answers as `refuse` makes it: the attempts end after the first
/// (the branch retired once, the grant revoked) and the cleanup fact is
/// left as it is.
async fn settle_refused_for_good(refuse: impl FnOnce(&DecisionRows, &DecisionId)) {
    let rows = Arc::new(DecisionRows::default());
    let fixture = Fixture::with(Terms {
        store: Some(rows.clone()),
        ..Terms::default()
    });
    let decision = executed(&fixture).await;
    let watcher = watching(&fixture, &decision);
    refuse(&rows, &decision);
    assert_eq!(watched(watcher).await, executor::WatchedCleanup::Refused);
    tokio::time::sleep(std::time::Duration::from_mins(10)).await;
    assert_eq!(
        fixture.branches.retired(),
        vec![decision.clone()],
        "the watcher made one attempt and none after"
    );
    assert!(
        !controller_unrevoked(&fixture.owner, &decision),
        "that attempt revoked the retired branch's controller grant"
    );
    rows.readable();
    assert_eq!(
        fixture.stored(&decision).state.cleanup,
        DecisionCleanup::Owed,
        "the cleanup fact is left as it was"
    );
}

/// A decision that cannot be read when its cleanup fact is settled stays so
/// however often it is asked: the watcher's attempts end.
#[tokio::test(start_paused = true)]
async fn a_decision_unreadable_at_the_settle_ends_the_watchers_attempts() {
    settle_refused_for_good(DecisionRows::unreadable_for).await;
}

/// A decision that is not found when its cleanup fact is settled stays so
/// however often it is asked: the watcher's attempts end.
#[tokio::test(start_paused = true)]
async fn a_decision_not_found_at_the_settle_ends_the_watchers_attempts() {
    settle_refused_for_good(DecisionRows::missing_for).await;
}

#[tokio::test(start_paused = true)]
async fn an_owner_read_that_answers_unavailable_leaves_the_revoke_to_the_pass_after_a_restart() {
    let journal = Arc::new(UncertainJournal::default());
    let fixture = Fixture::with(Terms {
        grant_store: Some(journal.clone()),
        ..Terms::default()
    });
    let decision = executed(&fixture).await;
    settle_the_notice(&fixture, &decision);
    // An append whose outcome is unknown: the grant owner answers every read
    // unavailable until it restarts.
    journal.uncertain.store(true, Ordering::SeqCst);
    assert!(
        fixture
            .owner
            .issue_root(
                &meerkat_core::AdmissionGuard::none(),
                &agent("grant-root"),
                id("unrelated-grant"),
                owner_agent(),
                None,
                ExecutionRestrictions::unrestricted(),
            )
            .is_err()
    );
    let controller_id =
        branch_controller_grant_id(&fixture.branch_key(&decision)).expect("the derived id");
    assert!(
        fixture.owner.issued_reference(&controller_id).is_err(),
        "the owner read answers unavailable"
    );
    // No owner evidence is available to a fresh attempt. The next pass
    // will recover it from the journal once the window ends.
    assert_eq!(
        fixture.grants.clean_up(&decision).await,
        executor::Cleanup::Pending
    );
    assert!(fixture.branches.retired().is_empty());
    fixture.clock.advance(16 * MINUTE_MS);
    // The host restarts: the grant owner is restored from its journal.
    journal.uncertain.store(false, Ordering::SeqCst);
    let fixture = fixture.restarted();
    assert!(
        controller_current(&fixture, &decision),
        "nothing revoked it before the restart"
    );
    let _ = fixture.executor_loop().pass().await;
    assert!(
        !controller_current(&fixture, &decision),
        "Core's first pass after the restart revoked it"
    );
    assert_eq!(
        fixture.stored(&decision).state.cleanup,
        DecisionCleanup::Settled
    );
}

#[tokio::test]
async fn a_restart_between_the_retirement_and_the_revoke_is_revoked_by_the_next_pass() {
    let journal = Arc::new(UncertainJournal::default());
    let fixture = Fixture::with(Terms {
        grant_store: Some(journal),
        ..Terms::default()
    });
    let decision = executed(&fixture).await;
    settle_the_notice(&fixture, &decision);
    // The host retired the branch, and the process stopped before Core
    // revoked the branch's controller grant.
    fixture
        .branches
        .retire(&fixture.branch_key(&decision))
        .await
        .expect("the host retires the branch");
    let fixture = fixture.restarted();
    assert!(
        controller_current(&fixture, &decision),
        "nothing revoked it before the restart"
    );
    assert_eq!(
        fixture.stored(&decision).state.cleanup,
        DecisionCleanup::Owed
    );
    let pass = fixture.executor_loop().pass().await;
    assert!(
        pass.outcomes
            .contains(&(decision.clone(), DecisionPassOutcome::CleanupSettled)),
        "{pass:?}"
    );
    assert!(
        !controller_current(&fixture, &decision),
        "Core's first pass after the restart revoked it"
    );
    assert_eq!(
        fixture.stored(&decision).state.cleanup,
        DecisionCleanup::Settled
    );
    // Cold: the pass read the open branches and retired, and read neither
    // the asking agent nor a branch's seat.
    let calls = fixture.branches.calls();
    assert!(
        calls
            .iter()
            .all(|call| matches!(*call, "open_branches" | "retire")),
        "{calls:?}"
    );
}

/// A crash after every undo step and before the settlement leaves the
/// decision's cleanup owed. The branch is retired and its controller grant
/// revoked, so the owed fact carries no authority: no pass finds anything of
/// it to sweep or lists it as owed work, and the pass runs as before.
#[tokio::test]
async fn a_cleanup_left_owed_by_a_crash_after_the_undo_holds_nothing() {
    let journal = Arc::new(UncertainJournal::default());
    let fixture = Fixture::with(Terms {
        grant_store: Some(journal),
        ..Terms::default()
    });
    let decision = executed(&fixture).await;
    settle_the_notice(&fixture, &decision);
    // Every undo step ran, and the process stopped before the settlement.
    assert_eq!(
        fixture.grants.undo(&decision).await,
        executor::Cleanup::Done
    );
    let fixture = fixture.restarted();
    assert!(!controller_current(&fixture, &decision));
    let pass = fixture.executor_loop().pass().await;
    assert!(
        pass.outcomes.iter().all(|(id, _)| *id != decision),
        "nothing of the decision is swept: {pass:?}"
    );
    assert!(pass.read_failures.is_empty(), "{pass:?}");
    let row = fixture.stored(&decision);
    assert_eq!(row.state.phase, DecisionPhase::Executed);
    assert_eq!(
        row.state.cleanup,
        DecisionCleanup::Owed,
        "the fact stays as the crash left it"
    );
    let owed = fixture.decisions.owed(None, 10).expect("the owed page");
    assert!(
        owed.decisions.iter().all(|row| row.decision_id != decision),
        "an owed cleanup is no owed work"
    );
    assert_eq!(
        fixture.branches.calls(),
        vec!["open_branches"],
        "the sweep found no branch and no controller grant of it"
    );
}

#[tokio::test]
async fn an_unavailable_read_of_the_decision_retires_and_revokes_nothing() {
    let rows = Arc::new(DecisionRows::default());
    let fixture = Fixture::with(Terms {
        store: Some(rows.clone()),
        ..Terms::default()
    });
    let decision = executed(&fixture).await;
    settle_the_notice(&fixture, &decision);
    // The approval grant's window ended: the branch is retired as soon as
    // its decision can be read, and never on a read that answers
    // unavailable.
    fixture.clock.advance(15 * MINUTE_MS + 1);
    rows.unavailable_for(&decision);
    let _ = fixture.grants.sweep_branches().await;
    assert!(
        fixture.branches.retired().is_empty(),
        "an unavailable read retires nothing"
    );
    assert!(
        controller_current(&fixture, &decision),
        "and revokes nothing"
    );
    rows.readable();
    assert_eq!(
        fixture.stored(&decision).state.cleanup,
        DecisionCleanup::Owed,
        "and settles nothing"
    );
    let _ = fixture.grants.sweep_branches().await;
    assert_eq!(fixture.branches.retired(), vec![decision.clone()]);
    assert!(!controller_current(&fixture, &decision));
    assert_eq!(
        fixture.stored(&decision).state.cleanup,
        DecisionCleanup::Settled
    );
}

/// The decision `phase` leaves an offer of the data agent's peer work in,
/// with a branch the host holds open for it; whether a sweep retires that
/// branch.
async fn swept(phase: DecisionPhase) -> bool {
    let start = real_now_ms();
    let fixture = Fixture::with(Terms {
        offering_lifetime: Some(LifetimeRestriction::window(start, start + 20 * MINUTE_MS)),
        ..Terms::default()
    });
    let held = fixture.offer(true).expect("held");
    let decision = held.decision_id.clone();
    match phase {
        DecisionPhase::Open => {}
        DecisionPhase::Approved => {
            fixture.decide(&held, true);
        }
        DecisionPhase::Rejected => {
            fixture.decide(&held, false);
        }
        DecisionPhase::Withdrawn => {
            fixture
                .decisions
                .withdraw(&decision, &crate::decision::DecisionWithdrawer::Host)
                .expect("withdrawn");
        }
        DecisionPhase::Expired => {
            fixture.clock.advance(61 * MINUTE_MS);
        }
        DecisionPhase::ExecutionRefused => {
            fixture.decide(&held, true);
            // The offering grant is revoked after the approval: the
            // execution is refused `parent_refused`.
            fixture
                .owner
                .revoke(
                    &meerkat_core::AdmissionGuard::none(),
                    &agent("grant-root"),
                    &fixture.offering[0],
                    &mut AnyCustody,
                )
                .expect("the offering grant is revoked");
            let _ = fixture.executor_loop().pass().await;
        }
        DecisionPhase::Executed => unreachable!("the executed phase has rows of its own"),
    }
    assert_eq!(fixture.stored(&decision).state.phase, phase);
    let now = fixture.clock.now();
    fixture
        .branches
        .open(&ApprovalBranchRequest {
            key: ApprovalBranchKey::of(&fixture.stored(&decision)).unwrap_or_else(|| {
                ApprovalBranchKey {
                    decision: decision.clone(),
                    binding: Sha256Digest::of(b"unowned"),
                }
            }),
            grantee: data_agent(),
            branch: approval_branch_principal(&data_agent(), &decision).expect("branch"),
            expires_at_ms: now + 15 * MINUTE_MS,
        })
        .await
        .expect("the host holds a branch open");
    let _ = fixture.grants.sweep_branches().await;
    fixture.branches.retired().contains(&decision)
}

#[tokio::test]
async fn the_sweep_keeps_a_branch_whose_decision_may_still_execute() {
    for phase in [DecisionPhase::Open, DecisionPhase::Approved] {
        assert!(
            !swept(phase).await,
            "{phase:?}: its execution may be in flight"
        );
    }
}

#[tokio::test]
async fn the_sweep_leaves_a_branch_whose_decision_never_opened_cleanup() {
    for phase in [
        DecisionPhase::Rejected,
        DecisionPhase::Expired,
        DecisionPhase::Withdrawn,
        DecisionPhase::ExecutionRefused,
    ] {
        assert!(!swept(phase).await, "{phase:?}: no cleanup was opened");
    }
}

/// An execution can be interrupted between the two owner writes that
/// open its branch and issue its controller. A grant someone else issued
/// at the controller id must survive, even when the cleanup is owed.
#[tokio::test]
async fn cleanup_after_branch_open_checks_any_controller_before_undo() {
    for other_controller in [false, true] {
        let fixture = Fixture::new();
        let held = fixture.offer(true).expect("held");
        let row = fixture.decide(&held, true);
        let decision = &row.decision_id;
        let permit = fixture
            .decisions
            .authorize_execution(
                decision,
                &row.descriptor.operation_id,
                &row.descriptor.request_digest,
                &ConsentEligibilityAnswer::Eligible(Arc::new(Eligible)),
            )
            .expect("permit");
        fixture.decisions.owe_cleanup(&permit).expect("cleanup");
        fixture
            .branches
            .open(&ApprovalBranchRequest {
                key: fixture.branch_key(decision),
                grantee: data_agent(),
                branch: approval_branch_principal(&data_agent(), decision).expect("branch"),
                expires_at_ms: fixture.clock.now() + MINUTE_MS,
            })
            .await
            .expect("open");
        drop(permit);
        if other_controller {
            fixture
                .owner
                .issue_root(
                    &AdmissionGuard::none(),
                    &agent("grant-root"),
                    branch_controller_grant_id(&fixture.branch_key(decision))
                        .expect("controller id"),
                    owner_agent(),
                    None,
                    ExecutionRestrictions::unrestricted(),
                )
                .expect("unrelated grant");
        }

        fixture.clock.advance(61 * MINUTE_MS);
        let mut driver = fixture.executor_loop();
        let settlement = driver.pass().await;
        assert!(
            settlement
                .outcomes
                .contains(&(decision.clone(), DecisionPassOutcome::SettledReleased))
        );
        let notice = driver.pass().await;
        assert!(
            notice
                .outcomes
                .contains(&(decision.clone(), DecisionPassOutcome::NoticeSettled))
        );
        let cleanup = fixture.stored(decision).state.cleanup;
        if other_controller {
            assert_eq!(cleanup, DecisionCleanup::Owed);
            assert!(fixture.branches.retired().is_empty());
            assert!(controller_unrevoked(&fixture.owner, decision));
        } else {
            assert_eq!(cleanup, DecisionCleanup::Settled);
            assert_eq!(fixture.branches.retired(), vec![decision.clone()]);
        }
    }
}

#[tokio::test]
async fn the_right_controller_principals_with_other_parent_or_restrictions_are_not_ours() {
    for wrong_parent in [true, false] {
        let fixture = Fixture::new();
        let held = fixture.offer(true).expect("held");
        let row = fixture.decide(&held, true);
        let decision = &row.decision_id;
        let permit = fixture
            .decisions
            .authorize_execution(
                decision,
                &row.descriptor.operation_id,
                &row.descriptor.request_digest,
                &ConsentEligibilityAnswer::Eligible(Arc::new(Eligible)),
            )
            .expect("permit");
        fixture.decisions.owe_cleanup(&permit).expect("cleanup");
        let branch = approval_branch_principal(&data_agent(), decision).expect("branch");
        let key = fixture.branch_key(decision);
        fixture
            .branches
            .open(&ApprovalBranchRequest {
                key: key.clone(),
                grantee: data_agent(),
                branch: branch.clone(),
                expires_at_ms: fixture.clock.now() + MINUTE_MS,
            })
            .await
            .expect("branch");
        drop(permit);
        let mut intent = branch_controller_intent(
            &key,
            &data_agent(),
            &ApprovalGranteeBasis::new(fixture.controller.clone(), None),
            &branch,
        )
        .expect("intent");
        if wrong_parent {
            let mut bounds = ExecutionRestrictions::unrestricted();
            bounds.delegation_depth = DelegationDepth::remaining(1);
            intent.parent_lineage = vec![
                fixture
                    .owner
                    .issue_root(
                        &AdmissionGuard::none(),
                        &agent("grant-root"),
                        id("other-controller-parent"),
                        data_agent(),
                        None,
                        bounds,
                    )
                    .expect("other parent"),
            ];
        } else {
            intent.requested.processors = ExecutionRestrictions::unrestricted().processors;
        }
        fixture
            .owner
            .issue_or_recover_child_under_exclusion(&AdmissionGuard::none(), &intent, || {
                Ok(ChildGrantValidity {
                    not_before_ms: 0,
                    expires_at_ms: u64::MAX,
                    deadline: Instant::now() + std::time::Duration::from_mins(1),
                })
            })
            .expect("same principals but another controller");
        fixture.clock.advance(61 * MINUTE_MS);
        let mut driver = fixture.executor_loop();
        for _ in 0..2 {
            driver.pass().await;
        }
        assert!(fixture.branches.retired().is_empty());
        assert!(controller_unrevoked(&fixture.owner, decision));
        assert_eq!(
            fixture.stored(decision).state.cleanup,
            DecisionCleanup::Owed
        );
    }
}

#[tokio::test(start_paused = true)]
async fn a_missing_clock_neither_admits_work_nor_ends_the_watchers_window() {
    let fixture = Fixture::new();
    let decision = executed(&fixture).await;
    let row = fixture.stored(&decision);
    fixture.clock.unavailable.store(true, Ordering::SeqCst);
    assert!(
        fixture
            .grants
            .executor()
            .deliver_notice(&row)
            .await
            .is_none()
    );
    assert!(!fixture.branches.calls().contains(&"seat"));
    let expires = fixture.clock.now() + MINUTE_MS;
    let grants = fixture.grants.clone();
    let watcher = tokio::spawn(async move { grants.wait_for_window_end(expires).await });
    tokio::task::yield_now().await;
    tokio::time::advance(std::time::Duration::from_secs(2)).await;
    assert!(!watcher.is_finished());
    fixture.clock.unavailable.store(false, Ordering::SeqCst);
    tokio::time::advance(std::time::Duration::from_secs(2)).await;
    tokio::task::yield_now().await;
    assert!(!watcher.is_finished());
    fixture.clock.advance(2 * MINUTE_MS);
    tokio::time::timeout(std::time::Duration::from_mins(2), watcher)
        .await
        .expect("the watcher observes expiry")
        .expect("watcher");
    assert!(fixture.branches.retired().is_empty());
    assert!(controller_current(&fixture, &decision));
}

#[tokio::test]
async fn an_unreadable_decision_defers_cleanup_even_after_its_window_passes() {
    let rows = Arc::new(DecisionRows::default());
    let fixture = Fixture::with(Terms {
        store: Some(rows.clone()),
        ..Terms::default()
    });
    let decision = executed(&fixture).await;
    settle_the_notice(&fixture, &decision);
    rows.unreadable_for(&decision);
    // Within the approval grant's window its work may still run: kept.
    let _ = fixture.grants.sweep_branches().await;
    assert!(fixture.branches.retired().is_empty());
    assert!(controller_current(&fixture, &decision));
    fixture.clock.advance(15 * MINUTE_MS + 1);
    assert_eq!(
        fixture.grants.sweep().await,
        vec![(
            decision.clone(),
            DecisionPassOutcome::Deferred(DecisionDeferral::CleanupUnsettled),
        )]
    );
    assert!(fixture.branches.retired().is_empty());
    assert!(controller_current(&fixture, &decision));
    rows.readable();
    assert_eq!(fixture.grants.sweep_branches().await, 1);
    assert_eq!(fixture.branches.retired(), vec![decision.clone()]);
    assert!(!controller_current(&fixture, &decision));
}

#[tokio::test]
async fn an_admission_that_fails_for_good_tells_the_origin_refused_and_never_approved() {
    let fixture = Fixture::new();
    fixture.branches.seat_refused.store(true, Ordering::SeqCst);
    let decision = executed(&fixture).await;
    let pass = fixture.executor_loop().pass().await;
    assert!(
        pass.outcomes
            .contains(&(decision.clone(), DecisionPassOutcome::NoticeSettled)),
        "{pass:?}"
    );
    assert_eq!(
        *fixture.route.notices.lock().expect("notices"),
        vec![(decision.clone(), AccessOutcome::Refused)],
        "the origin learns that no answer is coming, and is never told it was approved"
    );
    assert!(
        !controller_current(&fixture, &decision),
        "the branch's controller grant is revoked"
    );
    assert_eq!(
        fixture.stored(&decision).state.cleanup,
        DecisionCleanup::Settled
    );
}

/// The Executed notice of a decision whose branch already ended never
/// settles silently: the origin is told how its request ended, from the
/// decision's own reply fact and with no content (approved when the work
/// settled a reply for the requester, refused when it settled none, so no
/// answer is coming), and the notice settles with the origin's receipt.
/// While the origin cannot be told, the notice stays owed.
#[tokio::test]
async fn a_notice_whose_branch_already_ended_tells_the_origin_how_it_ended() {
    // The origin cannot be told until the approval grant's window passed,
    // and the sweep retired the branch first. No reply was settled.
    let fixture = Fixture::new();
    let decision = executed(&fixture).await;
    fixture.route.notices_down.store(true, Ordering::SeqCst);
    fixture.clock.advance(15 * MINUTE_MS + 1);
    let mut executor_loop = fixture.executor_loop();
    let pass = executor_loop.pass().await;
    assert!(
        pass.outcomes
            .contains(&(decision.clone(), DecisionPassOutcome::CleanupSettled)),
        "the sweep retired the branch once its window passed: {pass:?}"
    );
    assert_eq!(fixture.branches.retired(), vec![decision.clone()]);
    let pass = executor_loop.pass().await;
    assert!(
        pass.outcomes.contains(&(
            decision.clone(),
            DecisionPassOutcome::Deferred(DecisionDeferral::NoticeUndelivered)
        )),
        "the notice of an ended branch stays owed while its origin cannot be told: {pass:?}"
    );
    assert_eq!(fixture.stored(&decision).notice_receipt, None);
    fixture.route.notices_down.store(false, Ordering::SeqCst);
    let pass = executor_loop.pass().await;
    assert!(
        pass.outcomes
            .contains(&(decision.clone(), DecisionPassOutcome::NoticeSettled)),
        "{pass:?}"
    );
    assert_eq!(
        fixture.route.notices(),
        vec![(decision.clone(), AccessOutcome::Refused)],
        "the work settled no reply: no answer is coming"
    );
    assert_eq!(
        fixture.stored(&decision).notice_receipt,
        Some(ApprovalConsentDeliveryState::Failed {
            reason: "origin told: refused".into()
        }),
        "the notice settled with the origin's receipt"
    );

    // The approved work ran, replied and ended, and its branch retired,
    // before the notice's receipt was recorded: the notice is delivered
    // again.
    let fixture = Fixture::new();
    let decision = executed(&fixture).await;
    fixture
        .decisions
        .settle_reply(&decision, &Sha256Digest::of(b"revenue by region"))
        .expect("the approved work's reply is settled");
    fixture
        .branches
        .retire(&fixture.branch_key(&decision))
        .await
        .expect("its branch retired");
    let pass = fixture.executor_loop().pass().await;
    assert!(
        pass.outcomes
            .contains(&(decision.clone(), DecisionPassOutcome::NoticeSettled)),
        "{pass:?}"
    );
    assert_eq!(
        fixture.route.notices(),
        vec![(decision.clone(), AccessOutcome::Approved)],
        "the work settled its reply for the requester"
    );
    assert_eq!(
        fixture.stored(&decision).notice_receipt,
        Some(ApprovalConsentDeliveryState::Failed {
            reason: "origin told: approved".into()
        })
    );
}

/// A host that cannot list every open branch now without waking a member or
/// a mob answers unavailable, never a partial list: the notice of an
/// executed decision is then left for a later pass, and nothing is told,
/// admitted, retired or revoked on that answer.
#[tokio::test]
async fn a_branch_listing_the_host_cannot_give_whole_defers_the_notice() {
    let fixture = Fixture::new();
    let decision = executed(&fixture).await;
    fixture.branches.calls.lock().expect("calls").clear();
    fixture
        .branches
        .listing_unavailable
        .store(true, Ordering::SeqCst);
    let pass = fixture.executor_loop().pass().await;
    assert!(
        pass.outcomes.contains(&(
            decision.clone(),
            DecisionPassOutcome::Deferred(DecisionDeferral::NoticeUndelivered)
        )),
        "a listing the host cannot give whole defers the notice: {pass:?}"
    );
    assert_eq!(
        fixture.stored(&decision).notice_receipt,
        None,
        "the notice stays owed"
    );
    assert!(
        fixture.route.notices().is_empty(),
        "the origin is told nothing on that answer"
    );
    let calls = fixture.branches.calls();
    assert!(
        !calls.contains(&"seat"),
        "nothing is admitted on that answer: {calls:?}"
    );
    assert!(
        fixture.branches.retired().is_empty(),
        "nothing is retired on that answer"
    );
    assert!(controller_current(&fixture, &decision), "nor revoked");
}

/// A refusal is not a retirement receipt. The controller stays with the
/// running branch and every pass still sees the outstanding obligation.
#[tokio::test]
async fn retirement_refused_keeps_cleanup_owed_until_the_host_retires_the_branch() {
    let fixture = Fixture::new();
    let decision = executed(&fixture).await;
    settle_the_notice(&fixture, &decision);
    fixture
        .branches
        .retire_refused
        .store(true, Ordering::SeqCst);
    assert_eq!(
        watched(watching(&fixture, &decision)).await,
        executor::WatchedCleanup::Refused
    );
    fixture.clock.advance(15 * MINUTE_MS + 1);
    let mut driver = fixture.executor_loop();
    for _ in 0..2 {
        let pass = driver.pass().await;
        assert!(
            pass.outcomes.contains(&(
                decision.clone(),
                DecisionPassOutcome::Deferred(DecisionDeferral::CleanupUnsettled)
            )),
            "{pass:?}"
        );
        assert!(fixture.branches.retired().is_empty());
        assert!(controller_current(&fixture, &decision));
        assert_eq!(
            fixture.stored(&decision).state.cleanup,
            DecisionCleanup::Owed
        );
    }
    fixture
        .branches
        .retire_refused
        .store(false, Ordering::SeqCst);
    let pass = driver.pass().await;
    assert!(
        pass.outcomes
            .contains(&(decision.clone(), DecisionPassOutcome::CleanupSettled))
    );
    assert!(!controller_current(&fixture, &decision));
    assert_eq!(
        fixture.stored(&decision).state.cleanup,
        DecisionCleanup::Settled
    );
}

/// Without a readable decision the branch id alone establishes no
/// ownership, even if the grant owner has no approval-carried child.
#[tokio::test]
async fn missing_cleanup_evidence_cannot_retire_a_listed_branch() {
    let rows = Arc::new(DecisionRows::default());
    let fixture = Fixture::with(Terms {
        store: Some(rows.clone()),
        ..Terms::default()
    });
    let open = |decision: &DecisionId| ApprovalBranchRequest {
        key: ApprovalBranchKey {
            decision: decision.clone(),
            binding: meerkat_core::approval::decision::Sha256Digest::of(b"missing owner"),
        },
        grantee: data_agent(),
        branch: approval_branch_principal(&data_agent(), decision).expect("branch"),
        expires_at_ms: fixture.clock.now() + 15 * MINUTE_MS,
    };
    // An offer held and never executed, whose row this binary cannot read.
    let held = fixture.offer(true).expect("held");
    fixture
        .branches
        .open(&open(&held.decision_id))
        .await
        .expect("the host holds a branch open");
    rows.unreadable_for(&held.decision_id);
    let _ = fixture.grants.sweep_branches().await;
    assert!(fixture.branches.retired().is_empty());
    // A decision that is gone.
    let gone = DecisionId::derive(
        &DecisionKind::new(GRANT_CHILD_KIND).expect("kind"),
        &DecisionSubjectKey::new("a-decision-never-held").expect("subject key"),
    );
    fixture
        .branches
        .open(&open(&gone))
        .await
        .expect("the host holds a branch open");
    let _ = fixture.grants.sweep_branches().await;
    assert!(fixture.branches.retired().is_empty());
}
