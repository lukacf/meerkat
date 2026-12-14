//! A member's questions and alerts share their driver's wake with the
//! runtime's identity driver. Neither should need traffic from the other.

use std::sync::Mutex;

use meerkat_core::alert_user::AlertUserOutcome;
use meerkat_core::approval::ApprovalConsentDeliveryState;
use meerkat_core::approval::decision::{DecisionRow, DecisionStore, InMemoryDecisionStore};
use meerkat_runtime::alert_user::{AlertUserNotice, AlertUserNotices};
use meerkat_runtime::ask_user::AskUserApproverCurrent;
use meerkat_runtime::decision::{
    DecisionExecution, DecisionExecutionPermit, DecisionExecutor,
    DecisionExecutorRecordUnavailable, DecisionPassOutcome,
};

use super::*;
use crate::ask_user::alerts::hold_alert_for_tests;
use crate::ask_user::spawn_member_decisions_driver;
use crate::durable_decisions::DecisionExecutorDriver;
use crate::identity_creation::IDENTITY_DECISION_KINDS;

const TICK: Duration = Duration::from_secs(15);

/// A second driver with a real, disjoint claim. No identity change is held.
struct IdleIdentity {
    kind: DecisionKind,
    notify_on_first_sweep: Mutex<Option<RuntimeDecisions>>,
}

#[async_trait::async_trait]
impl DecisionExecutor for IdleIdentity {
    fn kind(&self) -> &DecisionKind {
        &self.kind
    }

    async fn execute(&self, _: &StoredDecision, _: &DecisionExecutionPermit) -> DecisionExecution {
        unreachable!()
    }

    async fn committed(
        &self,
        _: &StoredDecision,
    ) -> Result<bool, DecisionExecutorRecordUnavailable> {
        unreachable!()
    }

    async fn deliver_notice(&self, _: &StoredDecision) -> Option<ApprovalConsentDeliveryState> {
        unreachable!()
    }

    async fn sweep(&self) -> Vec<(DecisionId, DecisionPassOutcome)> {
        if let Some(decisions) = self.notify_on_first_sweep.lock().unwrap().take() {
            decisions.notify_work();
        }
        Vec::new()
    }
}

fn idle_identity(
    decisions: &RuntimeDecisions,
    notify_on_first_sweep: Option<RuntimeDecisions>,
) -> DecisionExecutorDriver {
    DecisionExecutorDriver::spawn(
        decisions,
        vec![Arc::new(IdleIdentity {
            kind: DecisionKind::new(IDENTITY_DECISION_KINDS[0]).unwrap(),
            notify_on_first_sweep: Mutex::new(notify_on_first_sweep),
        })],
        Arc::new(AskUserApproverCurrent),
        TICK,
    )
    .unwrap()
}

#[tokio::test(start_paused = true)]
async fn a_change_after_the_work_scan_before_parking_gets_another_pass() {
    // The sweep is after the loop's last scan of owed notices. Announce a
    // change there, before the next wait is polled. No open decision sets a
    // timer, and no other signal will follow.
    let decisions = RuntimeDecisions::unavailable().with_owner_for_test(
        DurableDecisionService::new(Arc::new(InMemoryDecisionStore::new())),
    );
    let identity = idle_identity(&decisions, Some(decisions.clone()));
    tokio::time::sleep(TICK * 3).await;
    assert_eq!(identity.passes(), 2);
    identity.shutdown().await;
}

#[derive(Default)]
struct ToldAlerts(Mutex<Vec<AlertUserNotice>>);

#[async_trait::async_trait]
impl AlertUserNotices for ToldAlerts {
    async fn deliver(&self, notice: &AlertUserNotice) -> Option<ApprovalConsentDeliveryState> {
        self.0.lock().unwrap().push(notice.clone());
        Some(ApprovalConsentDeliveryState::Admitted {
            session_id: meerkat_core::SessionId::new(),
            input_id: "alert-1".to_string(),
        })
    }
}

enum Hold {
    Question,
    Alert,
}

enum FirstWaiter {
    Identity,
    Member,
}

async fn after_idle(hold: Hold, first: FirstWaiter) {
    let mob = "idle";
    let state_dir = tempfile::tempdir().unwrap();
    let store = Arc::new(meerkat_store::SqliteDecisionStore::in_store_path(
        state_dir.path(),
    ));
    let clock = Arc::new(RowClock(AtomicU64::new(now_seconds() * 1000)));
    let decisions = decisions_in(state_dir.path(), mob, true).with_owner_for_test(
        DurableDecisionService::with_clock(store.clone(), clock.clone()),
    );
    let doors = ConsoleScheduleDoorSlot::default();
    doors.install(Arc::new(NoSends {
        a_person_decides: true,
    }));
    let slot = AskUserSlot::default();
    slot.fill(
        AskUserSurface::new(decisions.clone(), doors.served(), mob).with_clock(clock.clone()),
    );
    let questions = Arc::new(Told::default());
    let alerts = Arc::new(ToldAlerts::default());
    let member = spawn_member_decisions_driver(
        &decisions,
        questions.clone(),
        alerts.clone(),
        TICK,
        slot.held_signal().unwrap(),
    )
    .unwrap();

    // Start the lazy driver with a real hold. With Tokio time paused, a
    // sleep shorter than the tick lets runnable tasks finish and park.
    let host = MemberAskUserHost::new(slot, mob.to_owned(), ASKER.to_owned());
    let warm = ask(&host, "first", 60).await.request_id.unwrap();
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert!(member.passes().is_some_and(|count| count > 0));

    // Park identity either while the first question still has a tick
    // (before the member parks again), or after that question has ended.
    let identity = matches!(first, FirstWaiter::Identity).then(|| idle_identity(&decisions, None));
    tokio::time::sleep(Duration::from_secs(1)).await;
    clock.0.fetch_add(61_000, Ordering::SeqCst);
    tokio::time::sleep(TICK * 2).await;
    let first_notice = questions.all();
    assert_eq!(first_notice.len(), 1);
    assert_eq!(first_notice[0].decision_id.as_str(), warm);
    let identity = identity.unwrap_or_else(|| idle_identity(&decisions, None));
    tokio::time::sleep(Duration::from_secs(1)).await;
    let passes = || (identity.passes(), member.passes());
    let idle = passes();
    assert_eq!(identity.passes(), 1);
    tokio::time::sleep(TICK * 3).await;
    assert_eq!(passes(), idle, "neither driver polls while idle");

    let id = match hold {
        Hold::Question => {
            DecisionId::new(ask(&host, "next", 60).await.request_id.unwrap()).unwrap()
        }
        Hold::Alert => {
            hold_alert_for_tests(&decisions, mob, ASKER, "The build failed.", "next")
                .unwrap()
                .decision_id
        }
    };
    // Read the store directly. The service's get can itself expire a row.
    let raw = || match store.get(&id).unwrap().unwrap() {
        DecisionRow::Readable(row) => row,
        DecisionRow::Unreadable(error) => panic!("{error:?}"),
    };
    tokio::time::sleep(Duration::from_secs(1)).await;
    let open = raw();
    assert_eq!(open.state.phase, DecisionPhase::Open);
    assert!(open.notice_receipt.is_none());
    clock
        .0
        .store(open.descriptor.deadline_at_ms + 1, Ordering::SeqCst);
    tokio::time::sleep(TICK * 2).await;
    let row = raw();
    assert_eq!(row.state.phase, DecisionPhase::Expired);
    assert!(matches!(
        row.notice_receipt,
        Some(ApprovalConsentDeliveryState::Admitted { .. })
    ));

    let settled = passes();
    tokio::time::sleep(TICK * 3).await;
    assert_eq!(passes(), settled, "both drivers return to quiet");
    member.shutdown().await;
    identity.shutdown().await;
    let questions = questions.all();
    let alerts = alerts.0.lock().unwrap();
    match hold {
        Hold::Question => {
            assert_eq!(questions.len(), 2);
            assert!(alerts.is_empty());
            assert_eq!(questions[1].decision_id, id);
            assert_eq!(questions[1].result.request_id.as_deref(), Some(id.as_str()));
            assert_eq!(questions[1].asker, ASKER);
            assert_eq!(questions[1].result.outcome, AskUserOutcome::TimedOut);
        }
        Hold::Alert => {
            assert_eq!(questions.len(), 1);
            assert_eq!(alerts.len(), 1);
            assert_eq!(alerts[0].decision_id, id);
            assert_eq!(alerts[0].result.alert_id(), Some(id.as_str()));
            assert_eq!(alerts[0].asker, ASKER);
            assert_eq!(alerts[0].result.outcome(), AlertUserOutcome::TimedOut);
        }
    }
}

#[tokio::test(start_paused = true)]
async fn a_question_expires_when_identity_waited_first() {
    after_idle(Hold::Question, FirstWaiter::Identity).await;
}

#[tokio::test(start_paused = true)]
async fn an_alert_expires_when_identity_waited_first() {
    after_idle(Hold::Alert, FirstWaiter::Identity).await;
}

#[tokio::test(start_paused = true)]
async fn a_question_expires_when_the_member_waited_first() {
    after_idle(Hold::Question, FirstWaiter::Member).await;
}

#[tokio::test(start_paused = true)]
async fn an_alert_expires_when_the_member_waited_first() {
    after_idle(Hold::Alert, FirstWaiter::Member).await;
}
