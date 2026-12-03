//! A host's build preparation that never answers: the mob's wake bound is
//! how long a wake waits for the host. The call is dropped then, so the
//! member's next wake asks the host again and a retirement of the member is
//! not held behind it.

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

/// A host whose first build preparation never answers; every later one is
/// prepared. It counts every preparation asked and records that its first
/// call was dropped.
struct NeverAnswersFirstPreparation {
    entered: tokio::sync::Notify,
    asked: AtomicUsize,
    first_call_dropped: Arc<std::sync::atomic::AtomicBool>,
}

#[async_trait]
impl crate::runtime::MemberBuildPreparer for NeverAnswersFirstPreparation {
    async fn prepare_member_build(
        &self,
        _request: crate::runtime::MemberBuildPreparation,
    ) -> Result<crate::runtime::MemberBuildPrepared, crate::runtime::MemberBuildPreparationRefusal>
    {
        if self.asked.fetch_add(1, Ordering::SeqCst) == 0 {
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
        let preparer = Arc::new(NeverAnswersFirstPreparation {
            entered: tokio::sync::Notify::new(),
            asked: AtomicUsize::new(0),
            first_call_dropped: Arc::new(std::sync::atomic::AtomicBool::new(false)),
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
        tokio::time::timeout(within, async {
            while !self.preparer.first_call_dropped.load(Ordering::SeqCst) {
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
        })
        .await
        .is_ok()
    }

    /// The member's published phase once it is `phase`, or what it is when
    /// the row's step ends.
    async fn phase_settling_at(
        &self,
        phase: dsl::MemberMaterializationPhase,
    ) -> Option<dsl::MemberMaterializationPhase> {
        let key = dsl::AgentIdentity::from_domain(&self.member);
        let mut published = self.handle.machine_state_watch_rx.clone();
        let _ = tokio::time::timeout(
            ROW_STEP,
            published.wait_for(|state| state.member_materialization.get(&key) == Some(&phase)),
        )
        .await;
        phase_of(&self.handle, &self.member)
    }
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
