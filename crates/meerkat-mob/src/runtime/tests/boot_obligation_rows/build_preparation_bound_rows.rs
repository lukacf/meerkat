//! A host's build preparation that never answers: the mob's wake bound is
//! how long a wake, a start's restore of a member and an explicit resume's
//! rebuild of one wait for the host. The call is dropped then, so the
//! member's next wake asks the host again, a retirement of the member is not
//! held behind it, a start returns, and an explicit resume leaves no task
//! behind in the mob's work. The report of a built member is awaited for the
//! same bound, so a host that never answers it leaves no task behind either.

use super::*;

/// The wake bound of the rows below, which is how long the host's answer is
/// awaited.
const HOST_ANSWER_BOUND: Duration = Duration::from_secs(3);

/// Sets its flag when it is dropped.
struct MarksDropped(Arc<std::sync::atomic::AtomicBool>);

impl Drop for MarksDropped {
    fn drop(&mut self) {
        self.0.store(true, Ordering::SeqCst);
    }
}

/// A host that never answers one build preparation: the first it is asked
/// for `member`, or the first at all when it names none. Every other one is
/// prepared. It counts the preparations asked for that member (or all of
/// them) and records that its unanswered call was dropped.
struct NeverAnswersFirstPreparation {
    member: Option<AgentIdentity>,
    entered: tokio::sync::Notify,
    asked: AtomicUsize,
    first_call_dropped: Arc<std::sync::atomic::AtomicBool>,
}

impl NeverAnswersFirstPreparation {
    fn new(member: Option<AgentIdentity>) -> Arc<Self> {
        Arc::new(Self {
            member,
            entered: tokio::sync::Notify::new(),
            asked: AtomicUsize::new(0),
            first_call_dropped: Arc::new(std::sync::atomic::AtomicBool::new(false)),
        })
    }

    /// Whether the unanswered call was dropped within `within`.
    async fn first_call_dropped_within(&self, within: Duration) -> bool {
        tokio::time::timeout(within, async {
            while !self.first_call_dropped.load(Ordering::SeqCst) {
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
        })
        .await
        .is_ok()
    }

    /// Whether the host was asked `count` preparations within `within`.
    async fn asked_within(&self, count: usize, within: Duration) -> bool {
        tokio::time::timeout(within, async {
            while self.asked.load(Ordering::SeqCst) < count {
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
        })
        .await
        .is_ok()
    }
}

#[async_trait]
impl crate::runtime::MemberBuildPreparer for NeverAnswersFirstPreparation {
    async fn prepare_member_build(
        &self,
        request: crate::runtime::MemberBuildPreparation,
    ) -> Result<crate::runtime::MemberBuildPrepared, crate::runtime::MemberBuildPreparationRefusal>
    {
        let counted = self
            .member
            .as_ref()
            .is_none_or(|member| member == &request.agent_identity);
        if counted && self.asked.fetch_add(1, Ordering::SeqCst) == 0 {
            let _dropped = MarksDropped(Arc::clone(&self.first_call_dropped));
            self.entered.notify_one();
            std::future::pending::<()>().await;
        }
        Ok(crate::runtime::MemberBuildPrepared::Prepared)
    }
}

/// The typed refusal a wake was answered with, as its stable token.
fn wake_refusal(answer: &Result<(), MobError>) -> Option<&'static str> {
    match answer {
        Err(MobError::MemberWakeRefused { refusal, .. }) => Some(refusal.as_str()),
        _ => None,
    }
}

/// A restarted mob with one member an operator's wake is waking, the wake
/// held in a build preparation its host never answers.
struct WokenIntoAnUnansweredPreparation {
    /// Keeps the mob's stores and its restarted session service.
    _mob: CrashedStoreMob,
    handle: MobHandle,
    member: AgentIdentity,
    preparer: Arc<NeverAnswersFirstPreparation>,
}

impl WokenIntoAnUnansweredPreparation {
    /// The scene, and the operator's wake that waits on the host.
    async fn new(label: &str) -> (Self, tokio::task::JoinHandle<Result<(), MobError>>) {
        let mob = CrashedStoreMob::new(label, 2).await;
        let (member, _session) = mob.sessions[1].clone();
        let preparer = NeverAnswersFirstPreparation::new(None);
        let builder = MobBuilder::for_resume(MobStorage::with_events_and_runtime_metadata(
            mob.events.clone(),
            mob.runtime_metadata.clone(),
        ))
        .with_session_service(mob.service.clone())
        .notify_orchestrator_on_resume(false)
        .with_member_build_preparer(preparer.clone())
        .with_member_wake_timeout(HOST_ANSWER_BOUND);
        let handle = tokio::time::timeout(ROW_STEP, Box::pin(builder.resume()))
            .await
            .expect("the resume answers")
            .expect("the resume succeeds");
        assert_eq!(
            phase_of(&handle, &member),
            Some(dsl::MemberMaterializationPhase::Dormant),
            "the member owes nothing at the start and stays Dormant"
        );
        assert_eq!(preparer.asked.load(Ordering::SeqCst), 0);

        let wake = {
            let handle = handle.clone();
            let member = member.clone();
            tokio::spawn(async move { handle.ensure_member_live(&member).await })
        };
        tokio::time::timeout(ROW_STEP, preparer.entered.notified())
            .await
            .expect("the wake asks the host to prepare the member's build");
        assert_eq!(
            phase_of(&handle, &member),
            Some(dsl::MemberMaterializationPhase::Waking)
        );
        (
            Self {
                _mob: mob,
                handle,
                member,
                preparer,
            },
            wake,
        )
    }

    /// Whether the host's first call was dropped within `within`.
    async fn first_call_dropped_within(&self, within: Duration) -> bool {
        self.preparer.first_call_dropped_within(within).await
    }

    /// The member's published phase once it is `phase`, or what it is when
    /// the row's step ends.
    async fn phase_settling_at(
        &self,
        phase: dsl::MemberMaterializationPhase,
    ) -> Option<dsl::MemberMaterializationPhase> {
        phase_settling_at(&self.handle, &self.member, phase).await
    }
}

/// `member`'s published phase once it is `phase`, or what it is when the
/// row's step ends.
async fn phase_settling_at(
    handle: &MobHandle,
    member: &AgentIdentity,
    phase: dsl::MemberMaterializationPhase,
) -> Option<dsl::MemberMaterializationPhase> {
    let key = dsl::AgentIdentity::from_domain(member);
    let mut published = handle.machine_state_watch_rx.clone();
    let _ = tokio::time::timeout(
        ROW_STEP,
        published.wait_for(|state| state.member_materialization.get(&key) == Some(&phase)),
    )
    .await;
    phase_of(handle, member)
}

/// What the machine owes `member` at its boot, if anything.
fn owed_of(handle: &MobHandle, member: &AgentIdentity) -> Option<dsl::MemberBootObligationCause> {
    handle
        .machine_state_watch_rx
        .borrow()
        .member_boot_obligation_owed
        .get(&dsl::AgentIdentity::from_domain(member))
        .copied()
}

/// What is read of a member whose host never answered the build preparation
/// of its first wake, and of the wake that follows.
#[derive(Debug, PartialEq, Eq)]
struct AskedAgainByTheNextWake {
    /// The first wake ended with a refusal its caller may retry.
    first_wake_refused_for_a_retry: bool,
    phase_after_the_first_wake: Option<dsl::MemberMaterializationPhase>,
    /// The host's unanswered call was dropped.
    first_call_dropped: bool,
    /// The refusal the next wake was answered with, if any.
    next_wake_refusal: Option<&'static str>,
    next_wake_answered_live: bool,
    /// How many build preparations the host was asked for.
    asked: usize,
    phase_at_the_end: Option<dsl::MemberMaterializationPhase>,
}

/// A host never answers the build preparation of a member's wake. The mob's
/// wake bound ends the wake (the member is Dormant again, its caller refused
/// for a retry), and the host's call is dropped at that bound with nothing
/// built. The member's next wake is started, asks the host a second time,
/// and the member is live.
///
/// RED without the bound on the host's call: the first wake's restore step
/// waits on the host for good, so the next wake is held behind it, asks the
/// host nothing and ends at its own wake bound (`wake_timed_out`).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_member_whose_host_never_answered_a_build_preparation_is_asked_again_by_its_next_wake() {
    let (scene, wake) =
        WokenIntoAnUnansweredPreparation::new("boot-rows-unanswered-preparation-next-wake").await;
    let WokenIntoAnUnansweredPreparation {
        handle,
        member,
        preparer,
        ..
    } = &scene;

    let first = tokio::time::timeout(ROW_STEP, wake)
        .await
        .expect("the wake answers at the mob's wake bound")
        .expect("the wake's task ends");
    // The wake bound and the bound on the host's call are the same length
    // and the wake's started first, so the wake normally ends as timed out;
    // a call dropped first ends it as a restore that could not proceed now.
    let first_wake_refused_for_a_retry = matches!(
        wake_refusal(&first),
        Some("wake_timed_out" | "resume_gate_unavailable")
    );
    let phase_after_the_first_wake = scene
        .phase_settling_at(dsl::MemberMaterializationPhase::Dormant)
        .await;
    let first_call_dropped = scene.first_call_dropped_within(HOST_ANSWER_BOUND * 2).await;

    let next = tokio::time::timeout(ROW_STEP, handle.ensure_member_live(member))
        .await
        .expect("the next wake answers");
    let phase_at_the_end = match &next {
        Ok(()) => {
            scene
                .phase_settling_at(dsl::MemberMaterializationPhase::Live)
                .await
        }
        Err(_) => phase_of(handle, member),
    };
    eprintln!("the first wake answered {first:?}; the next wake answered {next:?}");

    let read = AskedAgainByTheNextWake {
        first_wake_refused_for_a_retry,
        phase_after_the_first_wake,
        first_call_dropped,
        next_wake_refusal: wake_refusal(&next),
        next_wake_answered_live: next.is_ok(),
        asked: preparer.asked.load(Ordering::SeqCst),
        phase_at_the_end,
    };
    eprintln!("{read:#?}");
    assert_eq!(
        read,
        AskedAgainByTheNextWake {
            first_wake_refused_for_a_retry: true,
            phase_after_the_first_wake: Some(dsl::MemberMaterializationPhase::Dormant),
            first_call_dropped: true,
            next_wake_refusal: None,
            next_wake_answered_live: true,
            asked: 2,
            phase_at_the_end: Some(dsl::MemberMaterializationPhase::Live),
        }
    );
}

/// What is read of a member retired while its wake waits on a build
/// preparation its host never answers.
#[derive(Debug, PartialEq, Eq)]
struct RetiredBesideAnUnansweredPreparation {
    /// The refusal the retirement's start answered the wake with.
    wake_refusal: Option<&'static str>,
    /// The host's unanswered call was dropped.
    first_call_dropped: bool,
    /// The retirement ended with the member retired.
    retired: bool,
}

/// A member is retired while its wake waits on a build preparation its host
/// never answers. The retirement's start closes the wake, and its own steps
/// run once the wake's restore step has returned: the host's call is dropped
/// at the mob's wake bound, so the step returns and the member retires.
///
/// RED without the bound on the host's call: the restore step never
/// returns, and the retirement waits behind it for good. Its caller is
/// answered that it is in progress, and it never settles.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_member_retired_beside_a_build_preparation_its_host_never_answers_retires() {
    let (scene, wake) =
        WokenIntoAnUnansweredPreparation::new("boot-rows-unanswered-preparation-retire").await;
    let WokenIntoAnUnansweredPreparation { handle, member, .. } = &scene;

    let retire = {
        let handle = handle.clone();
        let member = member.clone();
        tokio::spawn(async move { handle.retire(member).await })
    };
    let woken = tokio::time::timeout(ROW_STEP, wake)
        .await
        .expect("the wake's callers are answered at the retirement's start")
        .expect("the wake's task ends");
    // The retire answers within its own budget: retired, or still in
    // progress (or not yet admitted), in which case the mob owns it and it
    // settles on its own.
    let answered = tokio::time::timeout(ROW_STEP, retire)
        .await
        .expect("the retire answers within its budget")
        .expect("the retire's task ends");
    let retired = match &answered {
        Ok(()) => true,
        Err(
            MobError::MemberRetirementInProgress { .. }
            | MobError::MemberRetirementAdmissionPending { .. },
        ) => {
            let mut settlement = handle
                .retirement_settlement(member)
                .expect("the owned retirement publishes its settlement");
            let settled = tokio::time::timeout(HOST_ANSWER_BOUND * 2, settlement.settled()).await;
            matches!(
                settled,
                Ok(Some(crate::runtime::RetirementSettlement::Retired))
            )
        }
        Err(_) => false,
    };
    eprintln!("the wake answered {woken:?}; the retire answered {answered:?}");

    let read = RetiredBesideAnUnansweredPreparation {
        wake_refusal: wake_refusal(&woken),
        first_call_dropped: scene.first_call_dropped_within(HOST_ANSWER_BOUND).await,
        retired,
    };
    eprintln!("{read:#?}");
    assert_eq!(
        read,
        RetiredBesideAnUnansweredPreparation {
            wake_refusal: Some("member_retiring"),
            first_call_dropped: true,
            retired: true,
        }
    );
}

/// How long the start row waits for the start before it calls it hung.
const START_HANG_GUARD: Duration = Duration::from_secs(20);

/// What is read of a member that owes boot work, whose host never answered
/// the build preparation of the start's restore of it.
#[derive(Debug, PartialEq, Eq)]
struct StartedBesideAnUnansweredPreparation {
    phase_after_the_start: Option<dsl::MemberMaterializationPhase>,
    /// The machine still owes the member its boot work after the start.
    owed_after_the_start: bool,
    /// How many build preparations the host was asked for by the start.
    asked_by_the_start: usize,
    /// The host's unanswered call was dropped.
    first_call_dropped: bool,
    /// The owed retry asked the host a second time.
    asked_again_by_the_retry: bool,
    /// The member's runtime ran the turn it owed.
    owed_turn_ran: bool,
    phase_at_the_end: Option<dsl::MemberMaterializationPhase>,
}

/// A member owes boot work across a restart (a background operation
/// completion its runtime owes), so the start restores it, and its host
/// never answers the build preparation of that restore. The start waits for
/// the host for the mob's wake bound and then drops the call: it returns
/// with the mob running, the member Dormant and still owed its boot work.
/// The owed retry wakes the member, asks the host again, and the member's
/// runtime delivers the completion as a turn.
///
/// RED without the bound on the host's call: the start waits on the host for
/// good and never returns; the row's hang guard ends it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_start_whose_host_never_answers_a_boot_members_build_preparation_returns_and_retries() {
    let mob = CrashedStoreMob::new("boot-rows-unanswered-preparation-start", 2).await;
    let (owed_member, owed) = mob.sessions[1].clone();
    mob.store
        .persist_ops_lifecycle(
            &LogicalRuntimeId::for_session(&owed),
            &undelivered_completion(&owed),
        )
        .await
        .expect("the completion is durable");
    let preparer = NeverAnswersFirstPreparation::new(None);
    let builder = MobBuilder::for_resume(MobStorage::with_events_and_runtime_metadata(
        mob.events.clone(),
        mob.runtime_metadata.clone(),
    ))
    .with_session_service(mob.service.clone())
    .notify_orchestrator_on_resume(false)
    .with_member_build_preparer(preparer.clone())
    .with_member_wake_retry_backoff(HOST_ANSWER_BOUND, HOST_ANSWER_BOUND)
    .with_member_wake_timeout(HOST_ANSWER_BOUND);

    let handle = tokio::time::timeout(START_HANG_GUARD, Box::pin(builder.resume()))
        .await
        .expect(
            "the start returns: a host that never answers a boot member's build preparation \
             does not hold it",
        )
        .expect("the start succeeds");
    assert_eq!(
        handle.status().await.expect("the mob's phase"),
        MobState::Running
    );
    let phase_after_the_start = phase_of(&handle, &owed_member);
    let owed_cause_after_the_start = owed_of(&handle, &owed_member);
    let asked_by_the_start = preparer.asked.load(Ordering::SeqCst);
    let first_call_dropped = preparer.first_call_dropped.load(Ordering::SeqCst);

    let asked_again_by_the_retry = preparer.asked_within(2, ROW_STEP).await;
    let owed_turn_ran = tokio::time::timeout(ROW_STEP, async {
        while !mob.service.has_started_turn_for(&owed).await {
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    })
    .await
    .is_ok();
    let phase_at_the_end =
        phase_settling_at(&handle, &owed_member, dsl::MemberMaterializationPhase::Live).await;
    eprintln!("owed after the start: {owed_cause_after_the_start:?}");

    let read = StartedBesideAnUnansweredPreparation {
        phase_after_the_start,
        owed_after_the_start: owed_cause_after_the_start.is_some(),
        asked_by_the_start,
        first_call_dropped,
        asked_again_by_the_retry,
        owed_turn_ran,
        phase_at_the_end,
    };
    eprintln!("{read:#?}");
    assert_eq!(
        read,
        StartedBesideAnUnansweredPreparation {
            phase_after_the_start: Some(dsl::MemberMaterializationPhase::Dormant),
            owed_after_the_start: true,
            asked_by_the_start: 1,
            first_call_dropped: true,
            asked_again_by_the_retry: true,
            owed_turn_ran: true,
            phase_at_the_end: Some(dsl::MemberMaterializationPhase::Live),
        }
    );
}

/// What is read of an explicit resume of a stopped mob whose host never
/// answers the build preparation of one member it rebuilds.
#[derive(Debug, PartialEq, Eq)]
struct LiftedBesideAnUnansweredPreparation {
    /// The explicit resume answered Ok, with the mob running.
    lift_answered_running: bool,
    /// Every other member is live after the explicit resume.
    others_live: bool,
    /// The host's unanswered call was dropped.
    first_call_dropped: bool,
    /// The owed retry asked the host for the member a second time.
    asked_again_by_the_retry: bool,
    phase_at_the_end: Option<dsl::MemberMaterializationPhase>,
    /// The tasks the mob counts as its work once the member is live.
    work_tasks_at_the_end: usize,
}

/// An explicit resume of a stopped mob rebuilds its members, and the host
/// never answers the build preparation of one of them. The mob's wake bound
/// ends that member's part (Dormant, its owed retry armed) and the explicit
/// resume answers Ok with every other member live. The host's call is
/// dropped at the same bound, so the task that prepared the member's rebuild
/// ends: once the owed retry has asked the host again and the member is
/// live, the mob counts no task as its work.
///
/// RED without the bound on the host's call: the task that awaits the host
/// stays in the mob's work for good, so the mob counts one work task and
/// never stands idle.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_explicit_resume_whose_host_never_answers_a_members_build_preparation_leaves_no_work() {
    let mob = CrashedStoreMob::with_stop("boot-rows-unanswered-preparation-lift", 3, true).await;
    let (unanswered, _session) = mob.sessions[1].clone();
    let preparer = NeverAnswersFirstPreparation::new(Some(unanswered.clone()));
    let builder = MobBuilder::for_resume(MobStorage::with_events_and_runtime_metadata(
        mob.events.clone(),
        mob.runtime_metadata.clone(),
    ))
    .with_session_service(mob.service.clone())
    .notify_orchestrator_on_resume(false)
    .with_member_restore_policy(crate::runtime::MemberRestorePolicy::Eager)
    .with_member_build_preparer(preparer.clone())
    .with_member_wake_retry_backoff(Duration::from_secs(1), Duration::from_secs(1))
    .with_member_wake_timeout(HOST_ANSWER_BOUND);
    let handle = tokio::time::timeout(ROW_STEP, Box::pin(builder.resume()))
        .await
        .expect("the reconstruction answers")
        .expect("the reconstruction succeeds");
    assert_eq!(
        handle.status().await.expect("the mob's phase"),
        MobState::Stopped
    );
    assert_eq!(preparer.asked.load(Ordering::SeqCst), 0);

    let lifted = tokio::time::timeout(ROW_STEP, handle.resume())
        .await
        .expect("the explicit resume answers at the mob's wake bound");
    let lift_answered_running =
        lifted.is_ok() && handle.status().await.expect("the mob's phase") == MobState::Running;
    let others_live = mob
        .sessions
        .iter()
        .filter(|(identity, _)| identity != &unanswered)
        .all(|(identity, _)| {
            phase_of(&handle, identity) == Some(dsl::MemberMaterializationPhase::Live)
        });
    let first_call_dropped = preparer
        .first_call_dropped_within(HOST_ANSWER_BOUND * 2)
        .await;

    let asked_again_by_the_retry = preparer.asked_within(2, ROW_STEP).await;
    let phase_at_the_end =
        phase_settling_at(&handle, &unanswered, dsl::MemberMaterializationPhase::Live).await;
    // The mob's own count of its work, read until it is none or the row's
    // bound for it ends: an owed retry's timer counts while it is armed.
    let mut work_tasks_at_the_end = usize::MAX;
    let _ = tokio::time::timeout(HOST_ANSWER_BOUND * 3, async {
        loop {
            let observed = handle.observe_idle().await.expect("the mob is observed");
            work_tasks_at_the_end = observed.accounted.work_tasks;
            if work_tasks_at_the_end == 0 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    })
    .await;
    eprintln!("the explicit resume answered {lifted:?}");

    let read = LiftedBesideAnUnansweredPreparation {
        lift_answered_running,
        others_live,
        first_call_dropped,
        asked_again_by_the_retry,
        phase_at_the_end,
        work_tasks_at_the_end,
    };
    eprintln!("{read:#?}");
    assert_eq!(
        read,
        LiftedBesideAnUnansweredPreparation {
            lift_answered_running: true,
            others_live: true,
            first_call_dropped: true,
            asked_again_by_the_retry: true,
            phase_at_the_end: Some(dsl::MemberMaterializationPhase::Live),
            work_tasks_at_the_end: 0,
        }
    );
}

/// A host that prepares every build and never answers the report of a built
/// member. It counts the reports it was handed and records that the first
/// was dropped.
struct NeverAnswersTheBuiltReport {
    entered: tokio::sync::Notify,
    reported: AtomicUsize,
    report_dropped: Arc<std::sync::atomic::AtomicBool>,
}

#[async_trait]
impl crate::runtime::MemberBuildPreparer for NeverAnswersTheBuiltReport {
    async fn prepare_member_build(
        &self,
        _request: crate::runtime::MemberBuildPreparation,
    ) -> Result<crate::runtime::MemberBuildPrepared, crate::runtime::MemberBuildPreparationRefusal>
    {
        Ok(crate::runtime::MemberBuildPrepared::Prepared)
    }

    async fn member_built(&self, _report: crate::runtime::MemberBuildReport) {
        self.reported.fetch_add(1, Ordering::SeqCst);
        let _dropped = MarksDropped(Arc::clone(&self.report_dropped));
        self.entered.notify_one();
        std::future::pending::<()>().await;
    }
}

/// What is read of a member woken beside a host that never answers the
/// report of its build.
#[derive(Debug, PartialEq, Eq)]
struct BuiltBesideAnUnansweredReport {
    /// The wake answered with the member live.
    wake_answered_live: bool,
    /// How many reports the host was handed.
    reported: usize,
    /// The host's unanswered report was dropped.
    report_dropped: bool,
    phase_at_the_end: Option<dsl::MemberMaterializationPhase>,
    /// The tasks the mob counts as its work at the end.
    work_tasks_at_the_end: usize,
}

/// A member is woken and built, and its host never answers the report of
/// that build. The member stands built: its wake answers live whatever the
/// host does with the report. The report is awaited for the mob's wake bound
/// and then dropped, so the task that made it ends and the mob counts no
/// task as its work.
///
/// RED without the bound on the report: the task that awaits the host stays
/// in the mob's work for good, so the mob counts one work task and never
/// stands idle.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_host_that_never_answers_the_report_of_a_built_member_leaves_no_work() {
    let mob = CrashedStoreMob::new("boot-rows-unanswered-built-report", 2).await;
    let (member, _session) = mob.sessions[1].clone();
    let preparer = Arc::new(NeverAnswersTheBuiltReport {
        entered: tokio::sync::Notify::new(),
        reported: AtomicUsize::new(0),
        report_dropped: Arc::new(std::sync::atomic::AtomicBool::new(false)),
    });
    let builder = MobBuilder::for_resume(MobStorage::with_events_and_runtime_metadata(
        mob.events.clone(),
        mob.runtime_metadata.clone(),
    ))
    .with_session_service(mob.service.clone())
    .notify_orchestrator_on_resume(false)
    .with_member_build_preparer(preparer.clone())
    .with_member_wake_timeout(HOST_ANSWER_BOUND);
    let handle = tokio::time::timeout(ROW_STEP, Box::pin(builder.resume()))
        .await
        .expect("the resume answers")
        .expect("the resume succeeds");
    assert_eq!(preparer.reported.load(Ordering::SeqCst), 0);

    let woken = tokio::time::timeout(ROW_STEP, handle.ensure_member_live(&member))
        .await
        .expect("the wake answers whatever the host does with the report");
    tokio::time::timeout(ROW_STEP, preparer.entered.notified())
        .await
        .expect("the built member is reported to its host");

    // The mob's own count of its work, read until it is none or the row's
    // bound for it ends.
    let mut work_tasks_at_the_end = usize::MAX;
    let _ = tokio::time::timeout(HOST_ANSWER_BOUND * 3, async {
        loop {
            let observed = handle.observe_idle().await.expect("the mob is observed");
            work_tasks_at_the_end = observed.accounted.work_tasks;
            if work_tasks_at_the_end == 0 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    })
    .await;
    eprintln!("the wake answered {woken:?}");

    let read = BuiltBesideAnUnansweredReport {
        wake_answered_live: woken.is_ok(),
        reported: preparer.reported.load(Ordering::SeqCst),
        report_dropped: preparer.report_dropped.load(Ordering::SeqCst),
        phase_at_the_end: phase_of(&handle, &member),
        work_tasks_at_the_end,
    };
    eprintln!("{read:#?}");
    assert_eq!(
        read,
        BuiltBesideAnUnansweredReport {
            wake_answered_live: true,
            reported: 1,
            report_dropped: true,
            phase_at_the_end: Some(dsl::MemberMaterializationPhase::Live),
            work_tasks_at_the_end: 0,
        }
    );
}
