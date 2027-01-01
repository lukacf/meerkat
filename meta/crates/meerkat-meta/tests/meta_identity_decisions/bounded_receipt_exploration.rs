//! Eight schedules over four independent operations. The decision owner,
//! executor pass, mob actor and receipt stores perform every transition.
//! Only the cut, the decision clock, and the host's availability are inputs.

use super::*;
use meerkat_runtime::decision::{DecisionError, DecisionRefusal};

struct Clock(u64);

impl DecisionClock for Clock {
    fn now_ms(&self) -> Result<u64, DecisionClockError> {
        Ok(self.0)
    }
}

/// Drop the permit before dispatch. Optionally let a policy-authorized
/// create win the operation ID while the decision remains outstanding.
async fn cancel_before_dispatch(rig: &Rig, name: &str, winner: Option<&str>) -> StoredDecision {
    let facts = host_facts();
    let (id, _) = pending(&rig.ask_create(&facts, name, &[name]).await);
    rig.approve(&id).await;
    let row = rig.row(&id);
    drop(
        rig.owner()
            .authorize_execution(
                &row.decision_id,
                &row.descriptor.operation_id,
                &row.descriptor.request_digest,
                &rig.runtime
                    .decision_approver_currentness()
                    .approver_answer(&row),
            )
            .unwrap(),
    );
    if let Some(agent) = winner {
        let request = normalized_create(&allow_policy(), &facts, &[spec(agent)]);
        let answer = CoreChangeExecutor::new()
            .commit(ChangeCommit::new(
                &rig.mob(),
                &operation(&facts, name),
                &ChangeRequester::host(SURFACE),
                consent_of_plan(&request.plan).unwrap(),
                &request.request,
            ))
            .await
            .unwrap();
        assert_eq!(answer.outcome.token(), "done");
    }
    rig.row(&id)
}

/// Drop a live pass after the actor commits, or return a lost reply
/// through the production executor's indeterminate path.
async fn interrupt_after_commit(rig: &Rig, cancel: bool) -> StoredDecision {
    let (id, _) = pending(&rig.ask_create(&host_facts(), "landed", &["landed"]).await);
    rig.approve(&id).await;
    let mut driver = rig.executor_loop();
    if cancel {
        rig.seam.cut_after_commit.store(true, Ordering::SeqCst);
        tokio::select! {
            pass = driver.pass() => panic!("pass settled before cancellation {pass:?}"),
            () = rig.seam.cut_reached.notified() => {}
            () = tokio::time::sleep(BOUND) => panic!("no actor commit"),
        }
        rig.seam.cut_after_commit.store(false, Ordering::SeqCst);
    } else {
        rig.seam.lose_commit_reply.store(true, Ordering::SeqCst);
        assert_eq!(
            driver.pass().await.outcomes,
            [(
                rig.row(&id).decision_id,
                DecisionPassOutcome::Deferred(DecisionDeferral::RecordUnavailable)
            )]
        );
    }
    assert_eq!(rig.seam.landed(), 1);
    rig.row(&id)
}

async fn unavailable(rig: &Rig, driver: &mut DecisionExecutorLoop, why: DecisionDeferral) {
    let mob = rig.host.mob.lock().unwrap().take().unwrap();
    let pass = driver.pass().await;
    *rig.host.mob.lock().unwrap() = Some(mob);
    assert_eq!(pass.outcomes.len(), 4, "{pass:?}");
    for (_, outcome) in pass.outcomes {
        assert_eq!(outcome, DecisionPassOutcome::Deferred(why));
    }
    assert!(rig.notices.all().is_empty());
}

async fn explore(cancel: bool, restart: bool, deadline: bool) {
    use DecisionPassOutcome::{SettledExecuted, SettledReleased};
    use DecisionPhase::{Executed, ExecutionRefused, Expired};

    let temp = tempfile::tempdir().unwrap();
    let mob_id = fresh_mob_id();
    let mut rig = boot(temp.path(), &mob_id).await;
    let rows = [
        interrupt_after_commit(&rig, cancel).await,
        cancel_before_dispatch(&rig, "missing", None).await,
        cancel_before_dispatch(&rig, "policy", Some("policy")).await,
        cancel_before_dispatch(&rig, "different", Some("winner")).await,
    ];
    if restart {
        rig.shutdown_for_reopen().await;
        rig = boot(temp.path(), &mob_id).await;
    }
    let now = if deadline {
        rows.iter()
            .map(|r| r.descriptor.deadline_at_ms)
            .max()
            .unwrap()
    } else {
        now_ms()
    };
    let owner = DurableDecisionService::with_clock(
        Arc::new(meerkat_store::SqliteDecisionStore::in_store_path(
            temp.path(),
        )),
        Arc::new(Clock(now)),
    );
    let mut driver = DecisionExecutorLoop::start(
        owner.clone(),
        rig.decisions.executors(),
        rig.runtime.decision_approver_currentness(),
    )
    .unwrap();

    // Cross-wire each observation with the next operation, then the
    // next request digest. Neither stale observation can consume a permit.
    for (i, row) in rows.iter().enumerate() {
        assert!(row.state.permit_issued);
        let own = &row.descriptor;
        let stale = &rows[(i + 1) % rows.len()].descriptor;
        for (op, digest) in [
            (&stale.operation_id, &own.request_digest),
            (&own.operation_id, &stale.request_digest),
        ] {
            assert!(matches!(
                owner.record_executed(&row.decision_id, op, digest),
                Err(DecisionError::Refused {
                    refusal: DecisionRefusal::BindingMismatch,
                    ..
                })
            ));
        }
    }
    unavailable(&rig, &mut driver, DecisionDeferral::RecordUnavailable).await;
    for row in &rows {
        assert_eq!(&owner.get(&row.decision_id).unwrap(), row);
    }

    let before = rig.seam.landed();
    let pass = driver.pass().await;
    let phases = if deadline {
        [Executed, Expired, Expired, Expired]
    } else {
        [Executed, Executed, ExecutionRefused, ExecutionRefused]
    };
    for ((row, expected), first) in rows.iter().zip(phases).zip([
        SettledExecuted,
        SettledReleased,
        SettledReleased,
        SettledReleased,
    ]) {
        let id = &row.decision_id;
        let settled = owner.get(id).unwrap();
        assert_eq!(settled.state.phase, expected, "{pass:?}");
        assert!(!settled.state.permit_issued);
        assert_eq!(
            pass.outcomes.iter().find(|(key, _)| key == id).unwrap().1,
            first
        );
        let receipt = rig
            .mob()
            .identity_operation(row.descriptor.operation_id.as_str())
            .await
            .unwrap();
        let exact = receipt.is_some_and(|r| {
            r.request_digest == row.descriptor.request_digest.as_str()
                && r.matches_decided_consent(&row.decided_consent().unwrap())
        });
        assert_eq!(exact, expected == Executed);
    }
    assert_eq!(rig.seam.landed() - before, usize::from(!deadline));
    assert!(rig.exists("landed") && rig.exists("policy") && rig.exists("winner"));
    assert!(!rig.exists("different"));
    assert_eq!(rig.exists("missing"), !deadline);

    unavailable(&rig, &mut driver, DecisionDeferral::NoticeUndelivered).await;
    assert_eq!(
        drive(&mut driver).await,
        vec![DecisionPassOutcome::NoticeSettled; 4]
    );
    let notices = rig.notices.all();
    assert_eq!(notices.len(), rows.len());
    for (row, phase) in rows.iter().zip(phases) {
        let notice = notices
            .iter()
            .find(|n| n.decision_id == row.decision_id.as_str())
            .unwrap();
        assert_eq!(notice.outcome.token() == "done", phase == Executed);
        assert!(
            owner
                .get(&row.decision_id)
                .unwrap()
                .notice_receipt
                .is_some()
        );
    }
    drop(driver);
    rig.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn joint_decision_and_mob_receipt_schedules() {
    for cancel in [false, true] {
        for restart in [false, true] {
            for deadline in [false, true] {
                eprintln!("cancel={cancel} restart={restart} deadline={deadline}");
                Box::pin(explore(cancel, restart, deadline)).await;
            }
        }
    }
}
