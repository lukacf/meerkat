//! Reload and turn delivery share one physical member-admission lane.

use super::*;
use crate::machines::mob_machine as mob_dsl;
use crate::runtime::handle::MemberReloadOutcome;
use tokio::sync::oneshot;

type ReloadReply = oneshot::Receiver<Result<MemberReloadOutcome, MobError>>;

async fn blocked_reload(
    mob: &IsolationMob,
    budget: Duration,
) -> (ReloadReply, oneshot::Sender<()>) {
    mob.degrade_member(0).await;
    mob.store.fail_commit(mob.session(0), false);
    let (published, release) = mob
        .adapter
        .arm_reload_required_discard_after_successor_publication_test_hook(mob.session(0).clone());
    let reply = mob
        .handle
        .enqueue_actor_command_for_test(|reply_tx| MobCommand::ReloadMemberRegistration {
            agent_identity: mob.member(0).clone(),
            deadline: Instant::now() + budget,
            reply_tx,
        })
        .await
        .expect("enqueue reload");
    tokio::time::timeout(Duration::from_secs(3), published)
        .await
        .expect("reload reaches exact successor publication")
        .expect("publication hook retained");
    (reply, release)
}

async fn wait_for_parked(mob: &IsolationMob, depth: usize) {
    wait_until(
        "same-member lane backlog",
        Duration::from_secs(2),
        || async {
            mob.handle
                .member_admission_backlog()
                .parked
                .get(mob.member(0))
                .copied()
                == Some(depth)
        },
    )
    .await;
}

async fn blocked_before_warm_claim(mob: &IsolationMob) -> (ReloadReply, oneshot::Sender<()>) {
    mob.degrade_member(0).await;
    mob.store.fail_commit(mob.session(0), false);
    let (entered, release) =
        crate::runtime::provisioner::arm_reload_before_warm_claim_for_test(mob.session(0).clone());
    let reply = mob
        .handle
        .enqueue_actor_command_for_test(|reply_tx| MobCommand::ReloadMemberRegistration {
            agent_identity: mob.member(0).clone(),
            deadline: Instant::now() + Duration::from_secs(15),
            reply_tx,
        })
        .await
        .expect("enqueue reload");
    tokio::time::timeout(Duration::from_secs(3), entered)
        .await
        .expect("cleanup settles before claim barrier")
        .expect("barrier retained");
    assert!(mob.service.actor_registry.current(mob.session(0)).is_none());
    (reply, release)
}

async fn peer_progresses(mob: &IsolationMob) {
    mob.probe(Duration::from_secs(1))
        .await
        .expect("reload must not block the actor");
    tokio::time::timeout(
        Duration::from_secs(2),
        internal_turn_task(&mob.handle, mob.member(1), "peer progresses".to_string()),
    )
    .await
    .expect("peer completes while reload is blocked")
    .expect("peer task")
    .expect("peer receipt");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn reload_waits_behind_an_existing_same_member_admission() {
    let mob = create_isolation_mob(2).await;
    mob.store.park_admissions(mob.session(0));
    let delivery = internal_turn_task(&mob.handle, mob.member(0), "before reload".to_string());
    wait_until(
        "first admission enters store",
        Duration::from_secs(2),
        || async { mob.store.parked_admission_arrivals(mob.session(0)) == 1 },
    )
    .await;
    let mut reply = mob
        .handle
        .enqueue_actor_command_for_test(|reply_tx| MobCommand::ReloadMemberRegistration {
            agent_identity: mob.member(0).clone(),
            deadline: Instant::now() + Duration::from_secs(15),
            reply_tx,
        })
        .await
        .expect("enqueue reload behind admission");
    wait_for_parked(&mob, 1).await;
    peer_progresses(&mob).await;
    assert!(matches!(
        reply.try_recv(),
        Err(oneshot::error::TryRecvError::Empty)
    ));
    mob.store.release_admissions();
    tokio::time::timeout(Duration::from_secs(5), delivery)
        .await
        .expect("first admission completes")
        .expect("delivery task")
        .expect("delivery receipt");
    let outcome = tokio::time::timeout(Duration::from_secs(5), reply)
        .await
        .expect("queued reload completes")
        .expect("reload reply")
        .expect("healthy reload succeeds");
    assert_eq!(outcome.disposition, MemberReloadDisposition::NotDegraded);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn blocked_reload_serializes_delivery_and_reload_without_delaying_peers() {
    let mob = create_isolation_mob(2).await;
    let (reply, release) = blocked_reload(&mob, Duration::from_secs(15)).await;
    let predecessor_actor = mob
        .service
        .actor_registry
        .current(mob.session(0))
        .expect("runtime-only cleanup retains the predecessor actor");
    let cold_successor = mob
        .adapter
        .current_session_registration_witness(mob.session(0))
        .await
        .expect("exact cold successor");
    let delivery = internal_turn_task(&mob.handle, mob.member(0), "after reload".to_string());
    wait_for_parked(&mob, 1).await;
    let second_reload = mob
        .handle
        .enqueue_actor_command_for_test(|reply_tx| MobCommand::ReloadMemberRegistration {
            agent_identity: mob.member(0).clone(),
            deadline: Instant::now() + Duration::from_secs(15),
            reply_tx,
        })
        .await
        .expect("enqueue second reload");
    wait_for_parked(&mob, 2).await;
    peer_progresses(&mob).await;
    assert!(!delivery.is_finished(), "delivery cannot overtake reload");
    release.send(()).expect("release owned discard");
    let outcome = tokio::time::timeout(Duration::from_secs(5), reply)
        .await
        .expect("reload settles")
        .expect("reload reply")
        .expect("reload succeeds");
    assert_eq!(outcome.disposition, MemberReloadDisposition::Discarded);
    tokio::time::timeout(Duration::from_secs(5), delivery)
        .await
        .expect("parked delivery finishes")
        .expect("delivery task")
        .expect("delivery receipt");
    let again = tokio::time::timeout(Duration::from_secs(5), second_reload)
        .await
        .expect("second reload settles")
        .expect("second reply")
        .expect("second reload succeeds");
    assert_eq!(again.disposition, MemberReloadDisposition::NotDegraded);
    assert_eq!(
        mob.adapter
            .current_session_registration_witness(mob.session(0))
            .await,
        Some(cold_successor),
        "executor publication and queued work retain the exact recovered registration"
    );
    // The failed boundary left its input durable but unfinished; reload
    // replays it before admitting the newly queued turn.
    assert_eq!(
        mob.executed_prompts(0).await,
        ["degrade me", "degrade me", "after reload"]
    );
    let restored_actor = mob
        .service
        .actor_registry
        .current(mob.session(0))
        .expect("restoration publishes a live actor");
    assert_ne!(predecessor_actor, restored_actor);
    assert!(
        mob.adapter
            .current_executor_attachment_witness(mob.session(0))
            .await
            .is_some(),
        "successful restoration requires a published executor, not only an actor"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn reload_timeout_keeps_lane_until_late_owned_settlement() {
    let mob = create_isolation_mob(2).await;
    let (reply, release) = blocked_reload(&mob, Duration::from_secs(2)).await;
    let delivery = internal_turn_task(&mob.handle, mob.member(0), "after timeout".to_string());
    wait_for_parked(&mob, 1).await;
    let error = tokio::time::timeout(Duration::from_secs(3), reply)
        .await
        .expect("bounded observation answers before effect settlement")
        .expect("reload reply channel")
        .expect_err("reload observation times out");
    assert!(matches!(
        error,
        MobError::MemberReloadTimedOut {
            stage: "durability_reload_discard",
            ..
        }
    ));
    peer_progresses(&mob).await;
    assert!(!delivery.is_finished(), "timeout is not lane settlement");
    wait_for_parked(&mob, 1).await;
    release.send(()).expect("release late effect");
    tokio::time::timeout(Duration::from_secs(5), delivery)
        .await
        .expect("late settlement releases queued delivery")
        .expect("delivery task")
        .expect("delivery succeeds after late revival");
    assert_eq!(
        mob.executed_prompts(0).await,
        ["degrade me", "degrade me", "after timeout"]
    );
    assert!(
        mob.adapter
            .current_executor_attachment_witness(mob.session(0))
            .await
            .is_some(),
        "the observer timeout must not cancel executor re-materialization"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn dropped_reload_caller_keeps_custody_and_queued_abandoned_reload_is_skipped() {
    let mob = create_isolation_mob(2).await;
    let (reply, release) = blocked_reload(&mob, Duration::from_secs(15)).await;
    drop(reply);
    let abandoned = mob
        .handle
        .enqueue_actor_command_for_test(|reply_tx| MobCommand::ReloadMemberRegistration {
            agent_identity: mob.member(0).clone(),
            deadline: Instant::now() + Duration::from_secs(15),
            reply_tx,
        })
        .await
        .expect("enqueue abandoned reload");
    wait_for_parked(&mob, 1).await;
    drop(abandoned);
    let delivery = internal_turn_task(&mob.handle, mob.member(0), "after caller drop".to_string());
    wait_for_parked(&mob, 2).await;
    peer_progresses(&mob).await;
    assert!(!delivery.is_finished(), "caller drop is not cancellation");
    release.send(()).expect("release still-owned reload");
    tokio::time::timeout(Duration::from_secs(5), delivery)
        .await
        .expect("lane skips abandoned queued reload")
        .expect("delivery task")
        .expect("delivery receipt");
    assert_eq!(
        mob.executed_prompts(0).await,
        ["degrade me", "degrade me", "after caller drop"]
    );
    assert_eq!(
        mob.handle
            .member_admission_backlog()
            .reload_invocations
            .get(mob.member(0)),
        Some(&1),
        "the abandoned queued reload must not invoke even a healthy no-op"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn retry_recovers_after_sidecar_cleanup_before_successor_publication_fails() {
    let mob = create_isolation_mob(2).await;
    mob.degrade_member(0).await;
    mob.store.fail_commit(mob.session(0), false);
    let registration = mob
        .adapter
        .current_session_registration_witness(mob.session(0))
        .await
        .expect("degraded registration");
    let actor = mob
        .service
        .actor_registry
        .current(mob.session(0))
        .expect("predecessor actor");
    mob.store
        .fail_ops_load
        .lock()
        .expect("failure switch")
        .insert(LogicalRuntimeId::for_session(mob.session(0)));
    let failure = tokio::time::timeout(
        Duration::from_secs(5),
        mob.handle.reload_member_registration(mob.member(0)),
    )
    .await
    .expect("failed cold preparation settles")
    .expect_err("cold recovery read fails after cleanup");
    assert!(
        failure
            .to_string()
            .contains("injected cold recovery ops read"),
        "{failure}"
    );
    assert_eq!(mob.store.failed_ops_loads.load(Ordering::Relaxed), 1);
    assert_eq!(
        mob.adapter
            .current_session_registration_witness(mob.session(0))
            .await,
        Some(registration),
        "failed cold preparation keeps the exact degraded registration"
    );
    assert!(
        mob.adapter
            .current_executor_attachment_witness(mob.session(0))
            .await
            .is_none(),
        "the predecessor executor and sidecar cleanup preceded the failing read"
    );
    assert_eq!(
        mob.service.actor_registry.current(mob.session(0)),
        Some(actor.clone())
    );
    mob.store
        .fail_ops_load
        .lock()
        .expect("failure switch")
        .clear();
    let recovered = tokio::time::timeout(
        Duration::from_secs(5),
        mob.handle.reload_member_registration(mob.member(0)),
    )
    .await
    .expect("retry settles")
    .expect("retained exact custody repairs the registration");
    assert_eq!(recovered.disposition, MemberReloadDisposition::Discarded);
    assert_ne!(
        mob.service.actor_registry.current(mob.session(0)),
        Some(actor)
    );
    assert!(
        mob.adapter
            .current_executor_attachment_witness(mob.session(0))
            .await
            .is_some()
    );
    tokio::time::timeout(
        Duration::from_secs(5),
        internal_turn_task(
            &mob.handle,
            mob.member(0),
            "after recovery retry".to_string(),
        ),
    )
    .await
    .expect("delivery after retry")
    .expect("delivery task")
    .expect("restored executor accepts delivery");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn late_reload_receipt_cannot_touch_a_successor_registration() {
    let mob = create_isolation_mob(2).await;
    let (reply, release) = blocked_reload(&mob, Duration::from_secs(15)).await;
    let cold = mob
        .adapter
        .current_session_registration_witness(mob.session(0))
        .await
        .expect("cold registration");
    mob.adapter
        .unregister_session_registration_until_terminal_if_current(&cold)
        .await
        .expect("remove exact cold registration");
    mob.adapter
        .register_session(mob.session(0).clone())
        .await
        .expect("publish independent successor");
    let successor = mob
        .adapter
        .current_session_registration_witness(mob.session(0))
        .await
        .expect("independent successor witness");
    assert_ne!(cold, successor);
    let actor_before_stale_completion = mob.service.actor_registry.current(mob.session(0));
    let stale_preparation = mob
        .adapter
        .prepare_local_session_materialization_for_registration(cold.clone())
        .await;
    assert!(
        stale_preparation.is_err(),
        "a stale reload cannot claim the replacement"
    );
    release
        .send(())
        .expect("allow stale reload receipt to arrive");
    let outcome = tokio::time::timeout(Duration::from_secs(5), reply)
        .await
        .expect("stale reload settles")
        .expect("reload reply")
        .expect("stale reload is an inert outcome");
    assert_eq!(outcome.disposition, MemberReloadDisposition::NotCurrent);
    assert_eq!(
        mob.adapter
            .current_session_registration_witness(mob.session(0))
            .await,
        Some(successor),
        "late reload cannot adopt or retire an independently published successor"
    );
    assert_eq!(
        mob.service.actor_registry.current(mob.session(0)),
        actor_before_stale_completion
    );
    peer_progresses(&mob).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn busy_exact_successor_preserves_reload_custody_until_claim_settles() {
    let mob = create_isolation_mob(2).await;
    let (reply, release) = blocked_reload(&mob, Duration::from_secs(15)).await;
    let cold = mob
        .adapter
        .current_session_registration_witness(mob.session(0))
        .await
        .expect("exact cold successor");
    let actor = mob
        .service
        .actor_registry
        .current(mob.session(0))
        .expect("predecessor actor");
    let mut competing = mob
        .adapter
        .prepare_local_session_materialization_for_registration(cold.clone())
        .await
        .expect("legitimate owner reserves the cold registration");
    release.send(()).expect("release old reload completion");
    let result = tokio::time::timeout(Duration::from_secs(5), reply)
        .await
        .expect("busy reload answers")
        .expect("reply channel");
    assert!(matches!(result, Err(MobError::MemberReloadRefused { .. })));
    assert_eq!(
        mob.service.actor_registry.current(mob.session(0)),
        Some(actor.clone())
    );
    assert!(competing.owns_current_materialization_claim().await);
    competing
        .rollback_now()
        .await
        .expect("settle competing claim");
    let outcome = tokio::time::timeout(
        Duration::from_secs(5),
        mob.handle.reload_member_registration(mob.member(0)),
    )
    .await
    .expect("retry finishes")
    .expect("retained successor custody repairs");
    assert_eq!(outcome.disposition, MemberReloadDisposition::Discarded);
    assert_ne!(
        mob.service.actor_registry.current(mob.session(0)),
        Some(actor)
    );
    assert!(
        mob.adapter
            .current_executor_attachment_witness(mob.session(0))
            .await
            .is_some()
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn exact_actor_cleanup_failure_retries_the_published_successor() {
    let mob = create_isolation_mob(2).await;
    let (reply, release) = blocked_reload(&mob, Duration::from_secs(15)).await;
    let cold = mob
        .adapter
        .current_session_registration_witness(mob.session(0))
        .await
        .expect("cold successor");
    mob.service
        .discard_actor_failures_remaining
        .store(1, Ordering::Relaxed);
    release.send(()).expect("release first cleanup attempt");
    let result = tokio::time::timeout(Duration::from_secs(5), reply)
        .await
        .expect("cleanup failure answers")
        .expect("reply channel");
    assert!(result.is_err());
    let outcome = tokio::time::timeout(
        Duration::from_secs(5),
        mob.handle.reload_member_registration(mob.member(0)),
    )
    .await
    .expect("retry finishes")
    .expect("retry reuses exact successor");
    assert_eq!(outcome.disposition, MemberReloadDisposition::Discarded);
    assert_eq!(
        mob.adapter
            .current_session_registration_witness(mob.session(0))
            .await,
        Some(cold)
    );
    assert!(
        mob.adapter
            .current_executor_attachment_witness(mob.session(0))
            .await
            .is_some()
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn retirement_can_cancel_an_admitted_turn_while_completion_is_waiting() {
    let mob = create_isolation_mob(1).await;
    mob.service.set_start_turn_delay_ms(600_000);
    let baseline = mob.service.start_turn_call_count();
    let completion = internal_turn_task(&mob.handle, mob.member(0), "hold active".to_string());
    wait_until(
        "runtime owns the admitted active turn",
        Duration::from_secs(3),
        || async { mob.service.start_turn_call_count() > baseline },
    )
    .await;
    assert!(!completion.is_finished());
    tokio::time::timeout(
        Duration::from_secs(8),
        mob.handle.retire(mob.member(0).clone()),
    )
    .await
    .expect("retirement is not gated by the admitted turn's completion waiter")
    .expect("retirement cancels the active run");
    let result = tokio::time::timeout(Duration::from_secs(3), completion)
        .await
        .expect("cancelled completion settles")
        .expect("completion task");
    assert!(
        result.is_err(),
        "retirement cannot report a cancelled turn as completed"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn respawn_can_replace_an_admitted_turn_without_waiting_for_execution() {
    let mob = create_isolation_mob(1).await;
    mob.service.set_start_turn_delay_ms(600_000);
    let baseline = mob.service.start_turn_call_count();
    let completion = internal_turn_task(&mob.handle, mob.member(0), "hold for respawn".to_string());
    wait_until(
        "active turn is owned by runtime",
        Duration::from_secs(3),
        || async { mob.service.start_turn_call_count() > baseline },
    )
    .await;
    assert!(!completion.is_finished());
    tokio::time::timeout(
        Duration::from_secs(8),
        mob.handle.respawn(mob.member(0).clone(), None),
    )
    .await
    .expect("respawn is not fenced by terminal observation")
    .expect("respawn replaces the active run");
    assert!(
        tokio::time::timeout(Duration::from_secs(3), completion)
            .await
            .expect("old completion settles")
            .expect("completion task")
            .is_err()
    );
    let status = mob
        .handle
        .member_status(mob.member(0))
        .await
        .expect("successor status");
    assert_ne!(status.current_session_id.as_ref(), Some(mob.session(0)));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn competing_warm_claim_is_retryable_without_broken_or_repeated_cleanup() {
    let mob = create_isolation_mob(1).await;
    let (reply, release) = blocked_before_warm_claim(&mob).await;
    let cold = mob
        .adapter
        .current_session_registration_witness(mob.session(0))
        .await
        .expect("cold successor awaiting restoration");
    let mut competing = mob
        .adapter
        .prepare_local_session_materialization_for_registration(cold.clone())
        .await
        .expect("temporary competing claim");
    release.send(()).expect("allow warm claim");
    let result = tokio::time::timeout(Duration::from_secs(5), reply)
        .await
        .expect("busy claim answers")
        .expect("reply");
    assert!(matches!(result, Err(MobError::MemberReloadRefused { .. })));
    assert_ne!(
        mob.handle
            .member_status(mob.member(0))
            .await
            .expect("member status")
            .status,
        crate::runtime::handle::MobMemberStatus::Broken
    );
    assert!(competing.owns_current_materialization_claim().await);
    competing
        .rollback_now()
        .await
        .expect("release temporary claim");
    // Cleanup already succeeded. A repeated cleanup would now fail, proving
    // that retry resumes restoration rather than replaying cleanup/rebinding.
    mob.service
        .discard_actor_failures_remaining
        .store(1, Ordering::Relaxed);
    let restored = tokio::time::timeout(
        Duration::from_secs(5),
        mob.handle.reload_member_registration(mob.member(0)),
    )
    .await
    .expect("retry restores")
    .expect("retry succeeds");
    assert_eq!(restored.disposition, MemberReloadDisposition::Discarded);
    assert_eq!(
        mob.service
            .discard_actor_failures_remaining
            .load(Ordering::Relaxed),
        1
    );
    mob.service
        .discard_actor_failures_remaining
        .store(0, Ordering::Relaxed);
    assert_eq!(
        mob.adapter
            .current_session_registration_witness(mob.session(0))
            .await,
        Some(cold)
    );
    assert!(mob.service.actor_registry.current(mob.session(0)).is_some());
    assert!(
        mob.adapter
            .current_executor_attachment_witness(mob.session(0))
            .await
            .is_some()
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn replaced_before_warm_claim_is_inert_and_never_marks_member_broken() {
    let mob = create_isolation_mob(1).await;
    let (reply, release) = blocked_before_warm_claim(&mob).await;
    let cold = mob
        .adapter
        .current_session_registration_witness(mob.session(0))
        .await
        .expect("old cold successor");
    mob.adapter
        .unregister_session_registration_until_terminal_if_current(&cold)
        .await
        .expect("replace exact cold registration");
    mob.adapter
        .register_session(mob.session(0).clone())
        .await
        .expect("register successor");
    let successor = mob
        .adapter
        .current_session_registration_witness(mob.session(0))
        .await;
    let creates = mob.service.session_counter.load(Ordering::Relaxed);
    release.send(()).expect("release stale claim attempt");
    let result = tokio::time::timeout(Duration::from_secs(5), reply)
        .await
        .expect("stale claim answers")
        .expect("reply")
        .expect("inert outcome");
    assert_eq!(result.disposition, MemberReloadDisposition::NotCurrent);
    assert_eq!(
        mob.adapter
            .current_session_registration_witness(mob.session(0))
            .await,
        successor
    );
    assert_eq!(mob.service.session_counter.load(Ordering::Relaxed), creates);
    assert!(mob.service.actor_registry.current(mob.session(0)).is_none());
    assert_ne!(
        mob.handle
            .member_status(mob.member(0))
            .await
            .expect("member status")
            .status,
        crate::runtime::handle::MobMemberStatus::Broken
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn standalone_handoff_waits_for_real_session_command_admission() {
    use crate::runtime::provisioner::{MobProvisioner, SessionBackend};
    let service = Arc::new(meerkat_session::EphemeralSessionService::new(
        PersistentMockBuilder,
        4,
    ));
    let created = SessionService::create_session(
        service.as_ref(),
        CreateSessionRequest {
            injected_context: Vec::new(),
            model: "mock-model".to_string(),
            prompt: ContentInput::from("create"),
            system_prompt: meerkat_core::SystemPromptOverride::Inherit,
            max_tokens: None,
            event_tx: None,
            initial_turn: meerkat_core::service::InitialTurnPolicy::Defer,
            deferred_prompt_policy: meerkat_core::service::DeferredPromptPolicy::Discard,
            build: None,
            labels: None,
        },
    )
    .await
    .expect("create actual standalone service actor");
    let session_id = created.session_id;
    let boundary = service
        .acquire_runtime_turn_finalization_guard(&session_id)
        .await;
    let backend = Arc::new(SessionBackend::new(service.clone(), None, None));
    let (completion_tx, mut completion_rx) = oneshot::channel();
    let admission = tokio::spawn({
        let session_id = session_id.clone();
        async move {
            backend
                .admit_tracked_turn(
                    &MemberRef::from_bridge_session_id(session_id),
                    StartTurnRequest {
                        injected_context: Vec::new(),
                        prompt: ContentInput::from("admit after boundary"),
                        system_prompt: None,
                        event_tx: None,
                        runtime: Default::default(),
                    },
                    completion_tx,
                    None,
                )
                .await
        }
    });
    wait_until(
        "canonical session claim reserved before B",
        Duration::from_secs(3),
        || async {
            SessionService::read(service.as_ref(), &session_id)
                .await
                .is_ok_and(|view| view.state.is_active)
        },
    )
    .await;
    assert!(
        !admission.is_finished(),
        "task scheduling and claim reservation are not command handoff"
    );
    assert!(matches!(
        completion_rx.try_recv(),
        Err(oneshot::error::TryRecvError::Empty)
    ));
    drop(boundary);
    tokio::time::timeout(Duration::from_secs(3), admission)
        .await
        .expect("real admission acknowledged")
        .expect("admission task")
        .expect("admission");
    let completion = tokio::time::timeout(Duration::from_secs(3), completion_rx)
        .await
        .expect("terminal result follows")
        .expect("completion channel")
        .expect("completion");
    assert_eq!(completion.session_id, session_id);
}

#[tokio::test]
async fn standalone_service_without_admission_contract_is_rejected_not_scheduled_success() {
    use crate::runtime::provisioner::{MobProvisioner, SessionBackend};
    let backend = SessionBackend::new(
        Arc::new(InactiveReadSessionService::new(Arc::new(
            MockSessionService::new(),
        ))),
        None,
        None,
    );
    let (completion_tx, _completion_rx) = oneshot::channel();
    let result = backend
        .admit_tracked_turn(
            &MemberRef::from_bridge_session_id(SessionId::new()),
            StartTurnRequest {
                injected_context: Vec::new(),
                prompt: ContentInput::from("no fake admission"),
                system_prompt: None,
                event_tx: None,
                runtime: Default::default(),
            },
            completion_tx,
            None,
        )
        .await;
    assert!(matches!(
        result,
        Err(MobError::SessionError(SessionError::Unsupported(_)))
    ));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn queued_reload_and_predecessor_settle_before_topology_acquires_graph_fence() {
    let mut definition = turn_driven_definition();
    definition.wiring.role_wiring = vec![RoleWiringRule {
        a: ProfileName::from("worker"),
        b: ProfileName::from("worker"),
    }];
    let mob = reconstructed_isolation_mob_with_definition(2, definition).await;
    let construction = mob
        .service
        .park_session_creation(mob.session(0).clone())
        .await;
    let release_construction = ReleaseConstructionGate(Arc::clone(&construction));
    let resume = tokio::spawn({
        let handle = mob.handle.clone();
        async move { handle.resume().await }
    });
    wait_until(
        "constructor zero holds resume before topology",
        Duration::from_secs(5),
        || async { construction.boundary_calls.load(Ordering::Acquire) > 0 },
    )
    .await;
    wait_until(
        "member one construction settled",
        Duration::from_secs(5),
        || async {
            mob.service
                .sessions
                .read()
                .await
                .contains_key(mob.session(1))
                && !mob
                    .handle
                    .machine_state_watch_rx
                    .borrow()
                    .explicit_resume_member_work
                    .contains_key(&mob_dsl::AgentIdentity::from_domain(mob.member(1)))
        },
    )
    .await;
    let comms = mob
        .service
        .sessions
        .read()
        .await
        .get(mob.session(1))
        .cloned()
        .expect("peer comms");
    let topology_gate = Arc::new(TestRuntimeControlBarrier::new());
    let release_topology = ReleaseConstructionGate(Arc::clone(&topology_gate));
    mob.service.park_live_session_lookups(mob.session(1)).await;
    let lookups = mob
        .service
        .live_session_admission_lookups
        .load(Ordering::Acquire);
    let predecessor =
        internal_turn_task(&mob.handle, mob.member(1), "late predecessor".to_string());
    wait_until(
        "predecessor is paused before runtime admission",
        Duration::from_secs(3),
        || async {
            mob.service
                .live_session_admission_lookups
                .load(Ordering::Acquire)
                > lookups
        },
    )
    .await;
    let reload = mob
        .handle
        .enqueue_actor_command_for_test(|reply_tx| MobCommand::ReloadMemberRegistration {
            agent_identity: mob.member(1).clone(),
            deadline: Instant::now() + Duration::from_secs(30),
            reply_tx,
        })
        .await
        .expect("queue reload before topology starts");
    wait_until(
        "reload parked behind predecessor",
        Duration::from_secs(3),
        || async {
            mob.handle
                .member_admission_backlog()
                .parked
                .get(mob.member(1))
                == Some(&1)
        },
    )
    .await;
    drop(release_construction);
    wait_until(
        "resume readiness settled behind prior admission",
        Duration::from_secs(5),
        || async {
            mob.handle
                .machine_state_watch_rx
                .borrow()
                .explicit_resume_readiness_settled
        },
    )
    .await;
    assert!(
        !mob.handle
            .machine_state_watch_rx
            .borrow()
            .explicit_resume_topology_pending
    );
    // Gate topology's own trust wiring only. Member 1's comms drain may
    // still be re-hydrating the supervisor's response route from its startup
    // (a supervisor-publish trust mutation) after readiness settles; that is
    // not topology (see
    // `resume_readiness_settles_while_a_drain_startup_supervisor_publish_is_withheld`).
    comms.park_trust_mutations_from(
        Arc::clone(&topology_gate),
        [meerkat_core::comms::GeneratedCommsTrustAuthoritySourceKind::MobMachineMemberTrustWiring],
    );
    mob.probe(Duration::from_secs(1))
        .await
        .expect("query progresses while topology waits");
    assert_eq!(
        topology_gate.boundary_calls.load(Ordering::Acquire),
        0,
        "topology_pending={}, backlog={:?}",
        mob.handle
            .machine_state_watch_rx
            .borrow()
            .explicit_resume_topology_pending,
        mob.handle.member_admission_backlog(),
    );
    assert!(
        !mob.handle
            .member_admission_backlog()
            .reload_invocations
            .contains_key(mob.member(1))
    );
    assert!(!resume.is_finished());
    mob.service.release_live_session_lookups().await;
    let outcome = tokio::time::timeout(Duration::from_secs(5), reload)
        .await
        .expect("queued reload settles before graph mutation")
        .expect("reply")
        .expect("reload");
    assert_eq!(outcome.disposition, MemberReloadDisposition::NotDegraded);
    assert_eq!(
        mob.handle
            .member_admission_backlog()
            .reload_invocations
            .get(mob.member(1)),
        Some(&1)
    );
    wait_until(
        "graph starts after the prior lane releases custody",
        Duration::from_secs(5),
        || async { topology_gate.boundary_calls.load(Ordering::Acquire) > 0 },
    )
    .await;
    drop(release_topology);
    tokio::time::timeout(Duration::from_secs(10), resume)
        .await
        .expect("resume settles")
        .expect("resume task")
        .expect("resume succeeds");
    tokio::time::timeout(Duration::from_secs(5), predecessor)
        .await
        .expect("predecessor completes")
        .expect("task")
        .expect("delivery");
}

/// Member readiness binds the member's comms drain (`ensure_mob_comms_drain`:
/// "Bind (or re-bind) the member's mob comms drain onto its runtime session.
/// Idempotent"); it does not wait for the drain's startup, which re-hydrates
/// the supervisor's response route into the comms runtime with a
/// supervisor-publish trust mutation. Supervisor bridge commands ensure that
/// route on demand before replying, so nothing that acts on readiness depends
/// on the startup hydration. This pins the ordering: readiness settles while
/// member one's drain-startup supervisor publish is withheld. It is why the
/// topology-ordering test above gates only topology's own trust source.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn resume_readiness_settles_while_a_drain_startup_supervisor_publish_is_withheld() {
    use meerkat_core::comms::GeneratedCommsTrustAuthoritySourceKind as TrustSource;
    let mut definition = turn_driven_definition();
    definition.wiring.role_wiring = vec![RoleWiringRule {
        a: ProfileName::from("worker"),
        b: ProfileName::from("worker"),
    }];
    let mob = reconstructed_isolation_mob_with_definition(2, definition).await;
    let construction = mob
        .service
        .park_session_creation(mob.session(0).clone())
        .await;
    let release_construction = ReleaseConstructionGate(Arc::clone(&construction));
    let resume = tokio::spawn({
        let handle = mob.handle.clone();
        async move { handle.resume().await }
    });
    wait_until(
        "constructor zero holds resume before readiness",
        Duration::from_secs(5),
        || async { construction.boundary_calls.load(Ordering::Acquire) > 0 },
    )
    .await;
    wait_until(
        "member one construction settled",
        Duration::from_secs(5),
        || async {
            mob.service
                .sessions
                .read()
                .await
                .contains_key(mob.session(1))
                && !mob
                    .handle
                    .machine_state_watch_rx
                    .borrow()
                    .explicit_resume_member_work
                    .contains_key(&mob_dsl::AgentIdentity::from_domain(mob.member(1)))
        },
    )
    .await;
    let comms = mob
        .service
        .sessions
        .read()
        .await
        .get(mob.session(1))
        .cloned()
        .expect("peer comms");
    // Readiness has not started (member zero's construction is held), so
    // member one's drain startup has not published yet: withhold it.
    let publish = Arc::new(TestRuntimeControlBarrier::new());
    let release_publish = ReleaseConstructionGate(Arc::clone(&publish));
    comms.park_trust_mutations_from(
        Arc::clone(&publish),
        [TrustSource::MeerkatMachineSupervisorPublish],
    );

    drop(release_construction);
    tokio::time::timeout(Duration::from_secs(5), publish.boundary_entered.notified())
        .await
        .expect("member one's comms drain starts and its supervisor publish is withheld");
    let mut state = mob.handle.machine_state_watch_rx.clone();
    tokio::time::timeout(
        Duration::from_secs(5),
        state.wait_for(|state| state.explicit_resume_readiness_settled),
    )
    .await
    .expect("readiness settles while the drain-startup publish is withheld")
    .expect("machine state watch");
    assert_eq!(
        publish.boundary_calls.load(Ordering::Acquire),
        1,
        "the supervisor publish is still withheld when readiness settles"
    );

    // Negative control: an all-source gate (what the topology-ordering test
    // installed before #1748) parks and counts this non-topology publish, so
    // it read a late drain-startup publish as topology; topology's own source
    // does not include it.
    let all_sources = TrustMutationGate {
        barrier: Arc::clone(&publish),
        sources: None,
    };
    let topology_only = TrustMutationGate {
        barrier: Arc::clone(&publish),
        sources: Some(vec![TrustSource::MobMachineMemberTrustWiring]),
    };
    assert!(all_sources.parks(TrustSource::MeerkatMachineSupervisorPublish));
    assert!(!topology_only.parks(TrustSource::MeerkatMachineSupervisorPublish));

    drop(release_publish);
    tokio::time::timeout(Duration::from_secs(10), resume)
        .await
        .expect("resume settles once the publish is released")
        .expect("resume task")
        .expect("resume succeeds");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn unconsumed_transferred_claim_rolls_back_before_reply_or_lane_settlement() {
    let mob = create_isolation_mob(2).await;
    mob.degrade_member(0).await;
    mob.store.fail_commit(mob.session(0), false);
    let (cleanup_entered, release_cleanup) =
        crate::runtime::provisioner::arm_reload_unused_claim_cleanup_for_test(
            mob.session(0).clone(),
        );
    let mut reply = mob
        .handle
        .enqueue_actor_command_for_test(|reply_tx| MobCommand::ReloadMemberRegistration {
            agent_identity: mob.member(0).clone(),
            deadline: Instant::now() + Duration::from_secs(15),
            reply_tx,
        })
        .await
        .expect("enqueue reload");
    tokio::time::timeout(Duration::from_secs(5), cleanup_entered)
        .await
        .expect("early provisioning failure reaches exact unused-claim cleanup")
        .expect("cleanup pause retained");
    let registration = mob
        .adapter
        .current_session_registration_witness(mob.session(0))
        .await
        .expect("cold registration still present");
    assert!(
        !mob.adapter
            .registration_is_current_without_runtime_owner(&registration)
            .await,
        "unconsumed Prepared remains the actual claim owner during cleanup"
    );
    assert!(matches!(
        reply.try_recv(),
        Err(oneshot::error::TryRecvError::Empty)
    ));
    assert!(
        !mob.handle
            .member_admission_backlog()
            .settled_reload_invocations
            .contains_key(mob.member(0)),
        "cleanup observation is not ticket settlement"
    );
    peer_progresses(&mob).await;
    release_cleanup.send(()).expect("release exact rollback");
    let result = tokio::time::timeout(Duration::from_secs(5), reply)
        .await
        .expect("reply after actual rollback")
        .expect("reply channel");
    assert!(
        result.is_err(),
        "the real early provisioning failure must still surface"
    );
    assert!(
        mob.adapter
            .registration_is_current_without_runtime_owner(&registration)
            .await,
        "reply requires the unused claim's actual rollback"
    );
    wait_until(
        "reload ticket settles after rollback",
        Duration::from_secs(3),
        || async {
            mob.handle
                .member_admission_backlog()
                .settled_reload_invocations
                .get(mob.member(0))
                == Some(&1)
        },
    )
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn blocked_warm_constructor_keeps_query_and_peer_turn_progress() {
    let mob = create_isolation_mob(2).await;
    mob.degrade_member(0).await;
    mob.store.fail_commit(mob.session(0), false);
    let construction = mob
        .service
        .park_session_creation(mob.session(0).clone())
        .await;
    let release = ReleaseConstructionGate(Arc::clone(&construction));
    let reload = mob
        .handle
        .enqueue_actor_command_for_test(|reply_tx| MobCommand::ReloadMemberRegistration {
            agent_identity: mob.member(0).clone(),
            deadline: Instant::now() + Duration::from_secs(15),
            reply_tx,
        })
        .await
        .expect("enqueue reload");
    wait_until(
        "warm constructor owns the exact claim off actor",
        Duration::from_secs(5),
        || async { construction.boundary_calls.load(Ordering::Acquire) > 0 },
    )
    .await;
    let delivery = internal_turn_task(
        &mob.handle,
        mob.member(0),
        "after warm constructor".to_string(),
    );
    wait_for_parked(&mob, 1).await;
    peer_progresses(&mob).await;
    assert!(!delivery.is_finished());
    drop(release);
    let result = tokio::time::timeout(Duration::from_secs(5), reload)
        .await
        .expect("reload completes")
        .expect("reply")
        .expect("reload");
    assert_eq!(result.disposition, MemberReloadDisposition::Discarded);
    tokio::time::timeout(Duration::from_secs(5), delivery)
        .await
        .expect("queued delivery completes")
        .expect("task")
        .expect("delivery");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn readiness_failure_rolls_the_reload_back_and_leaves_the_member_dormant() {
    let mob = create_isolation_mob(2).await;
    mob.handle
        .wire(mob.member(0).clone(), mob.member(1).clone())
        .await
        .expect("wire peers");
    mob.degrade_member(0).await;
    mob.store.fail_commit(mob.session(0), false);
    let (entered, release) = crate::runtime::actor::reload_revival::pause_before_readiness_for_test(
        mob.session(0).clone(),
    );
    let reload = mob
        .handle
        .enqueue_actor_command_for_test(|reply_tx| MobCommand::ReloadMemberRegistration {
            agent_identity: mob.member(0).clone(),
            deadline: Instant::now() + Duration::from_secs(15),
            reply_tx,
        })
        .await
        .expect("enqueue reload");
    tokio::time::timeout(Duration::from_secs(5), entered)
        .await
        .expect("construction published before readiness")
        .expect("barrier");
    let actor = mob
        .service
        .actor_registry
        .current(mob.session(0))
        .expect("published actor");
    let attachment = mob
        .adapter
        .current_executor_attachment_witness(mob.session(0))
        .await
        .expect("published executor");
    mob.service.set_missing_comms_runtime(mob.session(0)).await;
    release
        .send(())
        .expect("let readiness observe unavailable comms");
    assert!(
        tokio::time::timeout(Duration::from_secs(5), reload)
            .await
            .expect("readiness failure answers")
            .expect("reply")
            .is_err()
    );
    // A reload whose readiness fails is retryable: the member is not Broken.
    // A failure names what recorded it Broken (MobMachine's restore failure).
    let status = mob
        .handle
        .member_status(mob.member(0))
        .await
        .expect("member status");
    assert_ne!(
        status.status,
        crate::runtime::handle::MobMemberStatus::Broken,
        "a reload whose readiness failed left the member Broken: {:?}",
        status.error
    );
    // The provision the reload committed on its Bound verdict is
    // rolled back with its attempt. Nothing MobMachine does not hold stays
    // live: the member is Dormant until its next delivery wakes it through
    // the cold recipe.
    assert_ne!(
        mob.service.actor_registry.current(mob.session(0)),
        Some(actor)
    );
    assert_ne!(
        mob.adapter
            .current_executor_attachment_witness(mob.session(0))
            .await,
        Some(attachment)
    );
    assert_eq!(
        mob.handle
            .machine_state_watch_rx
            .borrow()
            .member_materialization
            .get(&mob_dsl::AgentIdentity::from_domain(mob.member(0)))
            .copied(),
        Some(mob_dsl::MemberMaterializationPhase::Dormant)
    );
    peer_progresses(&mob).await;
}

/// A durability reload of an unwired turn-driven member whose runtime has
/// no comms binds no comms drain, as its spawn bound none and as its wake
/// would (one drain rule for every readiness path), so the reload repairs
/// the registration instead of failing its readiness. A wired member still
/// requires its drain: see
/// `readiness_failure_rolls_the_reload_back_and_leaves_the_member_dormant`.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_reload_of_an_unwired_member_without_comms_repairs_its_registration() {
    let mob = create_isolation_mob(1).await;
    mob.service.set_missing_comms_runtime(mob.session(0)).await;
    mob.degrade_member(0).await;
    mob.store.fail_commit(mob.session(0), false);
    let reloaded = tokio::time::timeout(
        Duration::from_secs(5),
        mob.handle.reload_member_registration(mob.member(0)),
    )
    .await
    .expect("the reload settles")
    .expect("the reload repairs the registration without a comms drain");
    assert_eq!(reloaded.disposition, MemberReloadDisposition::Discarded);
    assert_eq!(
        mob.handle
            .machine_state_watch_rx
            .borrow()
            .member_materialization
            .get(&mob_dsl::AgentIdentity::from_domain(mob.member(0)))
            .copied(),
        Some(mob_dsl::MemberMaterializationPhase::Live)
    );
}

/// A Stop during a warm reload's held construction is admitted at once: the
/// reload's steps are wake steps, which a Stop does not wait for. It lands
/// while the construction is parked and the actor keeps answering queries.
/// Once the construction is released, the reload's late step fails its
/// attempt fence (the Stop closed the attempt) and rolls its provision back:
/// the reload answers NotCurrent or its typed error, the member is Dormant,
/// and no live actor of its session is left.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_stop_lands_during_a_held_warm_construction_without_blocking_query_progress() {
    let mob = create_isolation_mob(2).await;
    mob.degrade_member(0).await;
    mob.store.fail_commit(mob.session(0), false);
    let construction = mob
        .service
        .park_session_creation(mob.session(0).clone())
        .await;
    let release = ReleaseConstructionGate(Arc::clone(&construction));
    let reload = mob
        .handle
        .enqueue_actor_command_for_test(|reply_tx| MobCommand::ReloadMemberRegistration {
            agent_identity: mob.member(0).clone(),
            deadline: Instant::now() + Duration::from_secs(15),
            reply_tx,
        })
        .await
        .expect("enqueue reload");
    wait_until(
        "warm constructor owns its claim",
        Duration::from_secs(5),
        || async { construction.boundary_calls.load(Ordering::Acquire) > 0 },
    )
    .await;
    peer_progresses(&mob).await;
    let stop = mob
        .handle
        .enqueue_actor_command_for_test(|reply_tx| MobCommand::Stop {
            leave_runs_running: false,
            reply_tx,
        })
        .await
        .expect("enqueue Stop");
    mob.probe(Duration::from_secs(1))
        .await
        .expect("the actor answers queries while the construction is held");
    tokio::time::timeout(Duration::from_secs(10), stop)
        .await
        .expect("the Stop lands while the warm construction is still parked")
        .expect("Stop reply")
        .expect("Stop");
    assert_eq!(
        mob.handle.status().await.expect("mob status"),
        MobState::Stopped
    );
    mob.probe(Duration::from_secs(1))
        .await
        .expect("the actor answers queries after the Stop");

    drop(release);
    let answered = tokio::time::timeout(Duration::from_secs(10), reload)
        .await
        .expect("the reload answers once its construction is released")
        .expect("reload reply");
    if let Ok(outcome) = &answered {
        assert_eq!(
            outcome.disposition,
            MemberReloadDisposition::NotCurrent,
            "a reload the Stop preempted is not current"
        );
    }
    wait_until(
        "the preempted reload's provision is rolled back",
        Duration::from_secs(5),
        || async { mob.service.actor_registry.current(mob.session(0)).is_none() },
    )
    .await;
    assert_eq!(
        mob.handle
            .machine_state_watch_rx
            .borrow()
            .member_materialization
            .get(&mob_dsl::AgentIdentity::from_domain(mob.member(0)))
            .copied(),
        Some(mob_dsl::MemberMaterializationPhase::Dormant),
        "the Stop left the reloaded member dormant"
    );
    mob.probe(Duration::from_secs(1))
        .await
        .expect("the actor answers queries after the rollback");
}

/// The 2026-09-22 production wedge on the reload path: the member's committed
/// WholeBlob document is refused by the audited-endpoint guard, so the cold
/// reload's resume verdict fails with meerkat's typed
/// `SessionError::WholeBlobAuditedEndpointDivergence`. The verdict must reach
/// the `reload_member_registration` caller typed (`durable_resume_hold()` and
/// the structured `durable_resume_hold` token), never laundered into a
/// `MemberRestoreFailed { reason }` string, so a host can park the member with
/// the sanctioned repair commands instead of retrying a reload that can never
/// read the document. A registration for the session is retained, the member
/// is Broken in the roster, and every later refusal minted from the recorded
/// restore failure carries the same typed hold.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn reload_carries_the_audited_endpoint_divergence_typed() {
    let mob = create_isolation_mob(2).await;
    mob.degrade_member(0).await;
    mob.store.fail_commit(mob.session(0), false);
    let registration = mob
        .adapter
        .current_session_registration_witness(mob.session(0))
        .await
        .expect("degraded registration");
    mob.service
        .set_resume_verdict_divergence(mob.session(0))
        .await;

    let failure = tokio::time::timeout(
        Duration::from_secs(5),
        mob.handle.reload_member_registration(mob.member(0)),
    )
    .await
    .expect("a refused document settles the reload")
    .expect_err("a refused document cannot be reloaded");
    assert_eq!(
        failure.durable_resume_hold(),
        Some(meerkat_core::service::DurableResumeHold::AuditedEndpointDivergence),
        "the typed hold must survive the reload path: {failure:?}"
    );
    assert!(
        matches!(
            failure,
            MobError::SessionError(SessionError::WholeBlobAuditedEndpointDivergence { ref id })
                if id == mob.session(0)
        ),
        "the reload must return meerkat's typed refusal itself, got {failure:?}"
    );
    let data = failure
        .structured_data()
        .expect("the typed refusal projects structured data");
    assert_eq!(
        SessionError::durable_resume_hold_from_data(&data),
        Some(meerkat_core::service::DurableResumeHold::AuditedEndpointDivergence),
        "{data}"
    );
    let retained = mob
        .adapter
        .current_session_registration_witness(mob.session(0))
        .await
        .expect("a refused document leaves a registration for the session in place");
    assert_eq!(
        retained.session_id(),
        registration.session_id(),
        "the retained registration belongs to the same durable session"
    );

    // The machine recorded the revival failure: the member is Broken in the
    // roster, and every later refusal minted from that record carries the
    // same typed hold (not only the first reply), so a host that asks again
    // still classifies "needs the sanctioned repair" typed.
    assert_eq!(
        mob.handle
            .member_status(mob.member(0))
            .await
            .expect("member status")
            .status,
        crate::runtime::handle::MobMemberStatus::Broken
    );
    let again = tokio::time::timeout(
        Duration::from_secs(5),
        mob.handle.reload_member_registration(mob.member(0)),
    )
    .await
    .expect("a Broken member answers")
    .expect_err("a Broken member refuses the registration reload");
    assert!(
        matches!(
            again,
            MobError::MemberRestoreFailed {
                hold: Some(meerkat_core::service::DurableResumeHold::AuditedEndpointDivergence),
                ref session_id,
                ..
            } if session_id.as_ref() == Some(mob.session(0))
        ),
        "the Broken refusal must carry the typed hold, got {again:?}"
    );
    assert_eq!(
        again.durable_resume_hold(),
        Some(meerkat_core::service::DurableResumeHold::AuditedEndpointDivergence)
    );
    let data = again
        .structured_data()
        .expect("a held restore failure projects structured data");
    assert_eq!(
        SessionError::durable_resume_hold_from_data(&data),
        Some(meerkat_core::service::DurableResumeHold::AuditedEndpointDivergence),
        "{data}"
    );
    // Reviving a Broken member after the operator's repair is the host's
    // retire + resume path (Meta's `reload_member` on a held identity); the
    // registration reload stays refused typed until then.
}

/// A Broken member refuses a WebRTC live open exactly as it refuses a
/// WebSocket one: the member checks run before the member's live host sees
/// the requested transport, so the member WebRTC route opens nothing on a
/// member whose restore failed.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_broken_member_refuses_a_webrtc_live_open_as_it_refuses_a_websocket_one() {
    let mob = create_isolation_mob(2).await;
    mob.degrade_member(0).await;
    mob.store.fail_commit(mob.session(0), false);
    mob.service
        .set_resume_verdict_divergence(mob.session(0))
        .await;
    tokio::time::timeout(
        Duration::from_secs(5),
        mob.handle.reload_member_registration(mob.member(0)),
    )
    .await
    .expect("a refused document settles the reload")
    .expect_err("a refused document cannot be reloaded");
    assert_eq!(
        mob.handle
            .member_status(mob.member(0))
            .await
            .expect("member status")
            .status,
        crate::runtime::handle::MobMemberStatus::Broken
    );

    let open = |transport| {
        mob.handle.member_live_open(
            crate::control_policy::MobControlPrincipal::Owner,
            mob.member(0).clone(),
            None,
            Some(transport),
        )
    };
    let websocket = open(crate::runtime::bridge_protocol::LiveOpenTransport::Websocket)
        .await
        .expect_err("a Broken member refuses a WebSocket live open");
    let webrtc = open(crate::runtime::bridge_protocol::LiveOpenTransport::Webrtc)
        .await
        .expect_err("a Broken member refuses a WebRTC live open");
    assert_eq!(
        webrtc.durable_resume_hold(),
        Some(meerkat_core::service::DurableResumeHold::AuditedEndpointDivergence),
        "the WebRTC open is refused by the member's recorded restore failure: {webrtc:?}"
    );
    assert_eq!(
        std::mem::discriminant(&webrtc),
        std::mem::discriminant(&websocket),
        "{webrtc:?} vs {websocket:?}"
    );
    assert_eq!(webrtc.to_string(), websocket.to_string());
    assert_eq!(webrtc.wire_error_code(), websocket.wire_error_code());
}

/// #1248 (production): a staged run whose consumer never begins
/// executing trips the execution-start bound, the runtime loop begins
/// unregister and hands its executor off, and the watcher-owned unregister
/// fails once in post-stop service cleanup. The failure is retained with
/// generated Draining truth and no owner retries it, so the member keeps a
/// durability-ready registration with no committed executor attachment and
/// every dispatch fails. Reload must treat that as repairable, not as
/// `NotDegraded`: complete the pending unregister, discard the stale
/// materialization, and re-attach the SAME session.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn reload_reattaches_a_registration_stranded_by_the_execution_start_bound_teardown() {
    let mob = create_isolation_mob(2).await;
    let session = mob.session(0).clone();
    let stranded_registration = mob
        .adapter
        .current_session_registration_witness(&session)
        .await
        .expect("spawned member has a runtime registration");

    // The consumer never begins its turn (the mock never applies the
    // primitive), and the bound is armed short for this session only.
    mob.service.set_start_turn_delay_ms(600_000);
    mob.adapter
        .set_run_execution_start_bound_for_test(&session, Some(Duration::from_millis(300)));
    // The teardown's first exact actor discard fails, so the watcher-owned
    // unregister cannot complete.
    mob.service.fail_next_exact_actor_discard();
    mob.send(0, "never begins")
        .await
        .expect("the stuck turn is admitted before the bound fires");
    wait_until(
        "the bound teardown's unregister failed and was retained with no owner",
        Duration::from_secs(10),
        || async {
            matches!(
                mob.adapter.session_attachment_state(&session).await,
                meerkat_runtime::RuntimeSessionAttachmentState::Detached {
                    unregister: meerkat_runtime::RuntimeDetachedUnregister::Failed(_),
                    ..
                }
            )
        },
    )
    .await;
    mob.adapter
        .set_run_execution_start_bound_for_test(&session, None);
    mob.service.set_start_turn_delay_ms(0);

    // The production shape, as one typed fact: the registration stays
    // current and durability-ready but is detached, and dispatch refuses
    // typed from that same fact instead of reading durability alone.
    match mob.adapter.session_attachment_state(&session).await {
        meerkat_runtime::RuntimeSessionAttachmentState::Detached { registration, .. } => {
            assert_eq!(
                registration, stranded_registration,
                "the stranded registration stays current"
            );
        }
        other => panic!("expected a detached registration, got {other:?}"),
    }
    assert!(mob.adapter.is_durability_ready(&session).await);
    let stranded = mob
        .send(0, "dispatch while stranded")
        .await
        .expect_err("a detached registration cannot serve");
    assert!(
        matches!(
            stranded,
            MobError::MemberRuntimeDetached {
                ref session_id,
                detachment: crate::MemberRuntimeDetachment::UnregisterFailed,
            } if session_id == &session
        ),
        "dispatch must refuse typed on the detached registration, got {stranded:?}"
    );

    let outcome = tokio::time::timeout(
        Duration::from_secs(15),
        mob.handle.reload_member_registration(mob.member(0)),
    )
    .await
    .expect("reload settles")
    .expect("reload re-attaches the stranded member");
    assert_eq!(outcome.disposition, MemberReloadDisposition::Reattached);
    assert_eq!(outcome.session_id, session, "reload keeps the SAME session");
    assert!(
        matches!(
            mob.adapter.session_attachment_state(&session).await,
            meerkat_runtime::RuntimeSessionAttachmentState::Attached(_)
        ),
        "reload must publish a committed executor attachment"
    );
    assert_ne!(
        mob.adapter
            .current_session_registration_witness(&session)
            .await
            .as_ref(),
        Some(&stranded_registration),
        "the stranded registration was replaced by completing its unregister, not adopted"
    );

    mob.send(0, "after reattach")
        .await
        .expect("dispatch succeeds after the reload");
    wait_until(
        "the re-attached member runs its next turn",
        Duration::from_secs(5),
        || async {
            mob.executed_prompts(0)
                .await
                .iter()
                .any(|prompt| prompt == "after reattach")
        },
    )
    .await;

    let again = tokio::time::timeout(
        Duration::from_secs(5),
        mob.handle.reload_member_registration(mob.member(0)),
    )
    .await
    .expect("second reload settles")
    .expect("second reload succeeds");
    assert_eq!(
        again.disposition,
        MemberReloadDisposition::NotDegraded,
        "a re-attached member is healthy"
    );
    let healthy = tokio::time::timeout(
        Duration::from_secs(5),
        mob.handle.reload_member_registration(mob.member(1)),
    )
    .await
    .expect("healthy reload settles")
    .expect("healthy reload succeeds");
    assert_eq!(
        healthy.disposition,
        MemberReloadDisposition::NotDegraded,
        "a member with a committed attachment is a no-op"
    );
}

/// A member whose session has no registration on this runtime keeps the
/// `NotCurrent` answer: reload never invents a registration to replace.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn reload_reports_not_current_for_a_member_absent_from_the_runtime() {
    let mob = create_isolation_mob(1).await;
    mob.adapter
        .unregister_session(mob.session(0))
        .await
        .expect("unregister the member's runtime registration");
    assert!(!mob.adapter.contains_session(mob.session(0)).await);
    let outcome = tokio::time::timeout(
        Duration::from_secs(5),
        mob.handle.reload_member_registration(mob.member(0)),
    )
    .await
    .expect("reload settles")
    .expect("reload of an absent registration is an inert outcome");
    assert_eq!(outcome.disposition, MemberReloadDisposition::NotCurrent);
    assert_eq!(&outcome.session_id, mob.session(0));
}

/// A warm reload whose attempt a stop closes after its
/// Bound verdict committed the provision gets a stale Ready verdict, and the
/// provision is rolled back: no materialization outlives the attempt that
/// made it, the member is Dormant, and the mob stops normally (no
/// fail-stop).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_stale_ready_verdict_after_bound_rolls_the_reload_back() {
    let mob = create_isolation_mob(2).await;
    mob.degrade_member(0).await;
    mob.store.fail_commit(mob.session(0), false);
    let (entered, release) = crate::runtime::actor::reload_revival::pause_before_readiness_for_test(
        mob.session(0).clone(),
    );
    let reload = mob
        .handle
        .enqueue_actor_command_for_test(|reply_tx| MobCommand::ReloadMemberRegistration {
            agent_identity: mob.member(0).clone(),
            deadline: Instant::now() + Duration::from_secs(15),
            reply_tx,
        })
        .await
        .expect("enqueue reload");
    tokio::time::timeout(Duration::from_secs(5), entered)
        .await
        .expect("the reload committed its Bound verdict and reached readiness")
        .expect("barrier");
    // The stop closes the reload's open attempt (Waking -> Dormant) while
    // its readiness is held.
    let stop = {
        let handle = mob.handle.clone();
        tokio::spawn(async move { handle.stop().await })
    };
    wait_until(
        "the stop closed the reload's attempt",
        Duration::from_secs(5),
        || async {
            mob.handle
                .machine_state_watch_rx
                .borrow()
                .member_materialization
                .get(&mob_dsl::AgentIdentity::from_domain(mob.member(0)))
                == Some(&mob_dsl::MemberMaterializationPhase::Dormant)
        },
    )
    .await;
    release.send(()).expect("let readiness run");
    let answered = tokio::time::timeout(Duration::from_secs(10), reload)
        .await
        .expect("the reload answers")
        .expect("reply");
    if let Ok(outcome) = &answered {
        assert_eq!(outcome.disposition, MemberReloadDisposition::NotCurrent);
    }
    tokio::time::timeout(Duration::from_secs(10), stop)
        .await
        .expect("the stop completes")
        .expect("stop task")
        .expect("the mob stops, never fail-stops");
    assert!(
        mob.service.actor_registry.current(mob.session(0)).is_none(),
        "the provision the stale attempt committed must be rolled back"
    );
    assert_eq!(
        mob.handle
            .machine_state_watch_rx
            .borrow()
            .member_materialization
            .get(&mob_dsl::AgentIdentity::from_domain(mob.member(0)))
            .copied(),
        Some(mob_dsl::MemberMaterializationPhase::Dormant)
    );
}

/// A reload of a member built in this process (the warm recipe) whose
/// rebuild the session builder refuses with structured data: the restore
/// failure the reload answers keeps that data, and so does the refusal Core
/// mints from the member's record afterwards.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_reload_whose_rebuild_fails_with_structured_data_keeps_it() {
    let mob = create_isolation_mob(2).await;
    mob.degrade_member(0).await;
    mob.store.fail_commit(mob.session(0), false);
    mob.service
        .set_create_session_failure_error(mob.session(0), host_build_refusal)
        .await;
    let expected = host_build_refusal().structured_data();
    assert!(expected.is_some(), "the refusal carries structured data");
    let failure = tokio::time::timeout(
        Duration::from_secs(5),
        mob.handle.reload_member_registration(mob.member(0)),
    )
    .await
    .expect("a refused rebuild settles the reload")
    .expect_err("a refused rebuild cannot be reloaded");
    assert!(
        matches!(failure, MobError::MemberRestoreFailed { .. }),
        "the reload answers the member's restore failure: {failure:?}"
    );
    assert_eq!(
        restore_failure_cause_data(&failure),
        expected,
        "the reload's answer keeps the builder's data"
    );
    let refused = match mob.handle.member(mob.member(0)).await {
        Err(error) => error,
        Ok(_) => panic!("Core mints no member handle for a Broken member"),
    };
    assert_eq!(
        restore_failure_cause_data(&refused),
        expected,
        "the refusal minted from the member's record keeps it"
    );
}

/// A member seated under another member's session, both at work, and then
/// the seating member's registration stranded: its turn never begins within
/// the execution-start bound, the bound's teardown begins the unregister,
/// and the unregister's exact actor discard fails once, so the registration
/// stays current with no executor attachment (as in
/// `reload_reattaches_a_registration_stranded_by_the_execution_start_bound_teardown`).
struct ReportingSessions {
    mob: IsolationMob,
    owner_session: SessionId,
    stranded_registration: meerkat_runtime::RuntimeSessionRegistrationWitness,
    reporter: AgentIdentity,
    reporter_session: SessionId,
}

impl ReportingSessions {
    async fn seated() -> Self {
        let mut definition = turn_driven_definition();
        definition.id = MobId::from(format!(
            "reporter-recovery-{}",
            uuid::Uuid::new_v4().simple()
        ));
        let mob = create_isolation_mob_with_definition(1, definition).await;
        let owner_session = mob.session(0).clone();
        let reporter = AgentIdentity::from("reporter");
        let mut spec = SpawnMemberSpec::new("worker", reporter.as_str());
        spec.runtime_mode = Some(crate::MobRuntimeMode::TurnDriven);
        mob.handle
            .spawn_spec_with_generated_owner_context(spec, owner_session.clone())
            .await
            .expect("the member spawn tools' path seats the reporter under the owner's session");
        let reporter_session = mob
            .handle
            .resolve_bridge_session_id(&reporter)
            .await
            .expect("the reporter is session-backed");
        let pair = Self {
            stranded_registration: mob
                .adapter
                .current_session_registration_witness(&owner_session)
                .await
                .expect("the owner has a runtime registration"),
            mob,
            owner_session,
            reporter,
            reporter_session,
        };
        let first = pair
            .send_reporter("before the owner is stranded")
            .await
            .expect("the reporter works under its owner's session");
        pair.wait_for_reporter_prompt("before the owner is stranded")
            .await;
        pair.wait_for_reporter_run_end(&first).await;
        assert_eq!(
            pair.reporting().await,
            vec![pair.reporter.clone()],
            "the reporter's work reports to the owner's session"
        );

        pair
    }

    async fn stranded() -> Self {
        let pair = Self::seated().await;
        strand_registration(&pair.mob, pair.mob.member(0), &pair.owner_session).await;
        pair
    }

    async fn send_reporter(&self, text: &str) -> Result<MemberDeliveryReceipt, MobError> {
        self.mob
            .handle
            .member(&self.reporter)
            .await?
            .send(text.to_string(), HandlingMode::Queue)
            .await
    }

    /// Wait until the run of `delivery` has ended: its input's receipt is
    /// resolved, which the runtime answers only once the run's boundary is
    /// committed. The fixture returns after this point, so a store fault a
    /// row arms for the reporter's session meets the row's own delivery and
    /// no commit of the fixture's run: a fault armed while that commit was
    /// still with the store failed it, and the row's delivery was refused.
    async fn wait_for_reporter_run_end(&self, delivery: &MemberDeliveryReceipt) {
        let input = delivery
            .admission
            .as_ref()
            .expect("the reporter's delivery was admitted");
        let end = tokio::time::timeout(
            Duration::from_secs(10),
            self.mob
                .adapter
                .wait_input_terminal_receipt(&self.reporter_session, &input.input_id),
        )
        .await
        .expect("the reporter's run ends")
        .expect("read the reporter's terminal receipt");
        assert!(
            matches!(
                end,
                Some(meerkat_runtime::terminal_status::InputTerminalReceiptWait::Resolved(_))
            ),
            "the reporter's run ended: {end:?}"
        );
    }

    async fn reporter_prompts(&self) -> Vec<String> {
        self.mob
            .service
            .start_turn_prompts
            .read()
            .await
            .iter()
            .filter(|(session, _)| session == &self.reporter_session)
            .map(|(_, prompt)| prompt.clone())
            .collect()
    }

    async fn wait_for_reporter_prompt(&self, text: &str) {
        wait_until(
            &format!("the reporter ran the turn of '{text}'"),
            Duration::from_secs(5),
            || async {
                self.reporter_prompts()
                    .await
                    .iter()
                    .any(|prompt| prompt == text)
            },
        )
        .await;
    }

    /// The members whose dispatched work reports to the owner's session.
    async fn reporting(&self) -> Vec<AgentIdentity> {
        self.mob
            .handle
            .members_reporting_to_session(&self.owner_session)
            .await
    }

    /// Whether the owner stands on a registration other than the stranded
    /// one.
    async fn owner_on_a_new_registration(&self) -> bool {
        self.mob
            .adapter
            .current_session_registration_witness(&self.owner_session)
            .await
            .is_some_and(|current| current != self.stranded_registration)
    }

    /// Send the owner and then the reporter work after `act`, print what was
    /// read, and assert that both are served and that the reporter's work
    /// reports to its owner's session.
    async fn assert_served_after(&self, act: &str, answered: &str) {
        let owner_sent = self.mob.send(0, "the owner after the act").await;
        let owner_answer = match &owner_sent {
            Ok(_) => "admitted".to_string(),
            Err(error) => format!("refused ({error})"),
        };
        let current = self
            .mob
            .adapter
            .current_session_registration_witness(&self.owner_session)
            .await
            .expect("current owner registration");
        let registry = self
            .mob
            .adapter
            .ops_lifecycle_registry_if_current_registration(&current)
            .await
            .expect("the new registration's registry");
        use meerkat_core::ops_lifecycle::{OperationSource, OpsLifecycleRegistry};
        let progress = || {
            registry
                .list_operations()
                .expect("read operations")
                .into_iter()
                .filter(|op| {
                    op.operation_source
                        == Some(OperationSource::session_child(
                            self.reporter_session.clone(),
                        ))
                })
                .map(|op| u64::from(op.progress_count))
                .sum::<u64>()
        };
        let before = progress();
        let sent = self.send_reporter("the reporter after the act").await;
        let answer = match &sent {
            Ok(_) => "admitted".to_string(),
            Err(error) => format!("refused ({error})"),
        };
        let reporting = self.reporting().await;
        let new_registration = self.owner_on_a_new_registration().await;
        println!(
            "REPORTER ROW {act} | the act: {answered} | the owner on a new registration: {new_registration} | work to the owner after it: {owner_answer} | work to the reporter after it: {answer} | reporting to the owner's session: {reporting:?}"
        );
        assert!(
            new_registration,
            "the owner stands on a new registration after {act}"
        );
        assert!(
            owner_sent.is_ok(),
            "the owner is served after {act}: {owner_answer}"
        );
        assert!(
            sent.is_ok(),
            "the reporter's owner is still seated, so a send to the reporter after {act} is admitted: it was {answer}"
        );
        assert!(
            progress() > before,
            "the new registry received the reporter's dispatch progress"
        );
        self.wait_for_reporter_prompt("the reporter after the act")
            .await;
        assert_eq!(
            reporting,
            vec![self.reporter.clone()],
            "the reporter's work reports to its owner's session again"
        );
    }
}

/// The seating member's reload completes the stranded registration's
/// unregister and re-attaches the SAME session: the seating member is still
/// seated, on a new registration, and the member it seated is served.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_member_seated_under_a_reloaded_members_session_is_served_after_the_reload() {
    let pair = ReportingSessions::stranded().await;
    let outcome = tokio::time::timeout(
        Duration::from_secs(15),
        pair.mob
            .handle
            .reload_member_registration(pair.mob.member(0)),
    )
    .await
    .expect("reload settles")
    .expect("reload re-attaches the stranded owner");
    assert_eq!(outcome.disposition, MemberReloadDisposition::Reattached);
    assert_eq!(
        outcome.session_id, pair.owner_session,
        "reload keeps the SAME session"
    );
    pair.assert_served_after("the owner's reload", &format!("{:?}", outcome.disposition))
        .await;
}

/// A stop and a resume of the mob in one process, with the seating member's
/// registration stranded before the stop: the resume releases that
/// registration and builds the seating member again on the SAME session,
/// and the member it seated is served.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_member_seated_under_a_stranded_members_session_is_served_after_a_stop_and_a_resume() {
    let pair = ReportingSessions::stranded().await;
    let stopped = tokio::time::timeout(Duration::from_secs(30), pair.mob.handle.stop())
        .await
        .expect("the stop settles");
    let resumed = tokio::time::timeout(Duration::from_secs(30), pair.mob.handle.resume())
        .await
        .expect("the resume settles");
    let answered = format!(
        "stop {}, resume {}",
        match &stopped {
            Ok(_) => "ok".to_string(),
            Err(error) => format!("error ({error})"),
        },
        match &resumed {
            Ok(()) => "ok".to_string(),
            Err(error) => format!("error ({error})"),
        }
    );
    assert!(
        stopped.is_ok() && resumed.is_ok(),
        "the stop and the resume answer: {answered}"
    );
    assert_eq!(
        pair.mob
            .handle
            .resolve_bridge_session_id(pair.mob.member(0))
            .await
            .as_ref(),
        Some(&pair.owner_session),
        "the seating member stays seated on its session across the stop and the resume"
    );
    pair.assert_served_after("the stop and the resume", &answered)
        .await;
}

async fn assert_reporter_refused_after_owner_end(pair: &ReportingSessions, what: &str) {
    let sent = pair.send_reporter("after a real end").await;
    assert!(
        matches!(sent, Err(MobError::MemberOperationOwnerEnded)),
        "{what}: expected the ended-owner refusal, got {sent:?}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn host_release_of_owner_preserves_ended_owner_refusal() {
    let pair = ReportingSessions::seated().await;
    pair.mob
        .handle
        .release_member(pair.mob.member(0))
        .await
        .expect("release the owner");
    assert_reporter_refused_after_owner_end(&pair, "host release").await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn retire_of_owner_preserves_ended_owner_refusal() {
    let pair = ReportingSessions::seated().await;
    pair.mob
        .handle
        .retire(pair.mob.member(0).clone())
        .await
        .expect("retire the owner");
    assert_reporter_refused_after_owner_end(&pair, "retire").await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn runtime_close_of_owner_preserves_ended_owner_refusal() {
    let pair = ReportingSessions::seated().await;
    pair.mob
        .adapter
        .unregister_session(&pair.owner_session)
        .await
        .expect("close the owner's registration");
    assert_reporter_refused_after_owner_end(&pair, "runtime close").await;
}

async fn strand_registration(mob: &IsolationMob, identity: &AgentIdentity, session: &SessionId) {
    mob.service.set_start_turn_delay_ms(600_000);
    mob.adapter
        .set_run_execution_start_bound_for_test(session, Some(Duration::from_millis(300)));
    mob.service.fail_next_exact_actor_discard();
    mob.handle
        .member(identity)
        .await
        .expect("the owner is seated")
        .send("never begins".to_string(), HandlingMode::Queue)
        .await
        .expect("the stuck turn is admitted before the bound fires");
    wait_until(
        "the bound teardown's unregister failed and was retained with no owner",
        Duration::from_secs(10),
        || async {
            matches!(
                mob.adapter.session_attachment_state(session).await,
                meerkat_runtime::RuntimeSessionAttachmentState::Detached {
                    unregister: meerkat_runtime::RuntimeDetachedUnregister::Failed(_),
                    ..
                }
            )
        },
    )
    .await;
    mob.adapter
        .set_run_execution_start_bound_for_test(session, None);
    mob.service.set_start_turn_delay_ms(0);
}

fn reporter_progress(
    registry: &dyn meerkat_core::ops_lifecycle::OpsLifecycleRegistry,
    child: &SessionId,
) -> u64 {
    use meerkat_core::ops_lifecycle::{OperationKind, OperationSource};
    registry
        .list_operations()
        .expect("read child operations")
        .into_iter()
        .filter(|op| {
            op.kind == OperationKind::MobMemberChild
                && op.operation_source == Some(OperationSource::session_child(child.clone()))
        })
        .map(|op| u64::from(op.progress_count))
        .sum()
}

/// The owner's bind is not its serving commit. A failed serving commit
/// leaves the reporter waiting, without admitting a turn or updating the
/// failed registry; only a published replacement may receive its progress.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn reporter_stays_pending_if_the_owners_attachment_commit_fails() {
    use crate::runtime::provisioner::provision_finish_test_hooks::{
        self as hooks, ProvisionFinishFault,
    };
    let pair = ReportingSessions::stranded().await;
    let mut hold = hooks::hold_before_bind(&pair.owner_session);
    hooks::fail(
        &pair.owner_session,
        ProvisionFinishFault::AtAttachmentCommit,
    );
    let reload = {
        let handle = pair.mob.handle.clone();
        let owner = pair.mob.member(0).clone();
        tokio::spawn(async move { handle.reload_member_registration(&owner).await })
    };
    tokio::time::timeout(
        Duration::from_secs(15),
        hold.entered.wait_for(|entered| *entered),
    )
    .await
    .expect("candidate reaches bind")
    .expect("bind hold remains active");
    let candidate = pair
        .mob
        .adapter
        .current_session_registration_witness(&pair.owner_session)
        .await
        .expect("candidate registration");
    assert_ne!(candidate, pair.stranded_registration);
    let failed = pair
        .mob
        .adapter
        .ops_lifecycle_registry_if_current_registration(&candidate)
        .await
        .expect("candidate registry");
    hold.release.send_replace(true);
    let result = tokio::time::timeout(Duration::from_secs(15), reload)
        .await
        .expect("failed reload settles")
        .expect("reload task joins");
    assert!(
        !hooks::armed(
            &pair.owner_session,
            ProvisionFinishFault::AtAttachmentCommit
        ),
        "the real attachment commit callback reached its failure"
    );
    assert!(
        result.is_err(),
        "attachment commit was rejected: {result:?}"
    );
    let failed_count = reporter_progress(failed.as_ref(), &pair.reporter_session);
    let prompts = pair.reporter_prompts().await;
    let denied = pair.send_reporter("before replacement publication").await;
    println!("FAILED PUBLICATION | reload: {result:?} | reporter: {denied:?}");
    assert!(
        matches!(denied, Err(MobError::LifecycleOperationPending { .. })),
        "an unpublished owner cannot serve its reporter: {denied:?}"
    );
    assert_eq!(
        pair.reporter_prompts().await,
        prompts,
        "no turn was started"
    );
    assert_eq!(
        reporter_progress(failed.as_ref(), &pair.reporter_session),
        failed_count
    );

    // Reload reports the registration, not member health. With the failed
    // registration gone it answers NotCurrent without publishing a successor.
    let retry = pair
        .mob
        .handle
        .reload_member_registration(pair.mob.member(0))
        .await
        .expect("an absent registration has a typed reload disposition");
    assert_eq!(retry.disposition, MemberReloadDisposition::NotCurrent);
    assert_eq!(retry.session_id, pair.owner_session);
    // The host explicitly repairs this member on the same session. This is
    // a new incarnation, not an automatic retry of the failed attachment.
    let repair = pair
        .mob
        .handle
        .respawn_member(
            pair.mob.member(0).clone(),
            crate::runtime::MemberRespawn::new().with_wake(true),
        )
        .await
        .expect("explicit same-session repair");
    assert!(
        repair.wake_error().is_none(),
        "repaired owner failed to wake: {:?}",
        repair.wake_error()
    );
    assert_eq!(
        pair.mob
            .handle
            .resolve_bridge_session_id(pair.mob.member(0))
            .await
            .as_ref(),
        Some(&pair.owner_session),
        "the repaired owner keeps its session"
    );
    let serving = pair
        .mob
        .adapter
        .current_session_registration_witness(&pair.owner_session)
        .await
        .expect("serving owner");
    assert_ne!(
        serving, candidate,
        "retry did not adopt the failed registration"
    );
    let serving_registry = pair
        .mob
        .adapter
        .ops_lifecycle_registry_if_current_registration(&serving)
        .await
        .expect("serving registry");
    let before = reporter_progress(serving_registry.as_ref(), &pair.reporter_session);
    pair.send_reporter("after replacement publication")
        .await
        .expect("reporter served after retry");
    pair.wait_for_reporter_prompt("after replacement publication")
        .await;
    assert!(reporter_progress(serving_registry.as_ref(), &pair.reporter_session) > before);
    assert_eq!(
        reporter_progress(failed.as_ref(), &pair.reporter_session),
        failed_count
    );
}

/// The middle member has two distinct registries: its own reports go to
/// the root, while the leaf reports to the middle member's local registry.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn nested_reporter_uses_the_reloaded_middle_members_published_registry() {
    let pair = ReportingSessions::seated().await;
    let leaf = AgentIdentity::from("leaf");
    let mut spec = SpawnMemberSpec::new("worker", leaf.as_str());
    spec.runtime_mode = Some(crate::MobRuntimeMode::TurnDriven);
    pair.mob
        .handle
        .spawn_spec_with_generated_owner_context(spec, pair.reporter_session.clone())
        .await
        .expect("B seats C");
    let leaf_session = pair
        .mob
        .handle
        .resolve_bridge_session_id(&leaf)
        .await
        .expect("C session");
    let leaf_send = async |text: &str| {
        pair.mob
            .handle
            .member(&leaf)
            .await?
            .send(text.to_string(), HandlingMode::Queue)
            .await
    };
    let root = pair
        .mob
        .adapter
        .ops_lifecycle_registry_if_current_registration(&pair.stranded_registration)
        .await
        .expect("A registry");
    let middle_before = pair
        .mob
        .adapter
        .current_session_registration_witness(&pair.reporter_session)
        .await
        .expect("B registration");
    let old = pair
        .mob
        .adapter
        .ops_lifecycle_registry_if_current_registration(&middle_before)
        .await
        .expect("B registry");
    let initial = reporter_progress(old.as_ref(), &leaf_session);
    let first = leaf_send("C before B reload")
        .await
        .expect("C reports under B before reload");
    let input = first.admission.expect("C's first input was admitted");
    let end = tokio::time::timeout(
        Duration::from_secs(10),
        pair.mob
            .adapter
            .wait_input_terminal_receipt(&leaf_session, &input.input_id),
    )
    .await
    .expect("C's first turn finishes before the shared start delay is armed")
    .expect("read C's terminal receipt");
    assert!(matches!(
        end,
        Some(meerkat_runtime::terminal_status::InputTerminalReceiptWait::Resolved(_))
    ));
    assert!(
        pair.mob
            .service
            .start_turn_prompts
            .read()
            .await
            .iter()
            .any(|(s, p)| s == &leaf_session && p == "C before B reload"),
        "C's first prompt ran"
    );
    assert!(reporter_progress(old.as_ref(), &leaf_session) > initial);
    strand_registration(&pair.mob, &pair.reporter, &pair.reporter_session).await;
    let outcome = tokio::time::timeout(
        Duration::from_secs(15),
        pair.mob.handle.reload_member_registration(&pair.reporter),
    )
    .await
    .expect("reload of B settles")
    .expect("B reloads");
    assert_eq!(outcome.disposition, MemberReloadDisposition::Reattached);
    let middle_after = pair
        .mob
        .adapter
        .current_session_registration_witness(&pair.reporter_session)
        .await
        .expect("B successor");
    assert_ne!(middle_after, middle_before);
    let successor = pair
        .mob
        .adapter
        .ops_lifecycle_registry_if_current_registration(&middle_after)
        .await
        .expect("published B registry");
    let upstream = reporter_progress(root.as_ref(), &pair.reporter_session);
    pair.send_reporter("B after B reload")
        .await
        .expect("B works after reload");
    assert!(
        reporter_progress(root.as_ref(), &pair.reporter_session) > upstream,
        "B still reports to A"
    );
    let before = reporter_progress(successor.as_ref(), &leaf_session);
    let old_before = reporter_progress(old.as_ref(), &leaf_session);
    let sent = leaf_send("C after B reload").await;
    let after = reporter_progress(successor.as_ref(), &leaf_session);
    println!(
        "NESTED PUBLICATION | B -> A advanced | C dispatch: {sent:?} | C progress in B successor: {before} -> {after}"
    );
    sent.expect("C is served on B's published registration");
    assert!(after > before, "B's serving registry received C's dispatch");
    assert_eq!(reporter_progress(old.as_ref(), &leaf_session), old_before);
    wait_until("C's turn ran", Duration::from_secs(5), || async {
        pair.mob
            .service
            .start_turn_prompts
            .read()
            .await
            .iter()
            .any(|(s, p)| s == &leaf_session && p == "C after B reload")
    })
    .await;
}

/// Degrade the member `pair` seats under its owner's session: one commit of
/// the seated member's own session fails, its registration asks for a
/// reload, and the store takes that session's commits again.
async fn degrade_the_seated_member(pair: &ReportingSessions) {
    pair.mob.store.fail_commit(&pair.reporter_session, true);
    pair.send_reporter("degrade the seated member")
        .await
        .expect("the delivery before the degradation is admitted");
    wait_until(
        "the seated member's registration asks for a reload",
        Duration::from_secs(10),
        || async {
            pair.mob
                .adapter
                .durability_reload_required(&pair.reporter_session)
                .await
                .is_some()
        },
    )
    .await;
    pair.mob.store.fail_commit(&pair.reporter_session, false);
}

/// The registry of the session the member of `pair` is seated under.
async fn owner_registry(
    pair: &ReportingSessions,
) -> Arc<dyn meerkat_core::ops_lifecycle::OpsLifecycleRegistry> {
    pair.mob
        .adapter
        .ops_lifecycle_registry_if_current_registration(&pair.stranded_registration)
        .await
        .expect("the owner's registry")
        as Arc<dyn meerkat_core::ops_lifecycle::OpsLifecycleRegistry>
}

/// The seated member's own operations in `registry`, the registry of the
/// session it is seated under: each one's id, its status and whether it has
/// ended.
fn seated_member_operations(
    registry: &dyn meerkat_core::ops_lifecycle::OpsLifecycleRegistry,
    child: &SessionId,
) -> Vec<(
    meerkat_core::ops_lifecycle::OperationId,
    meerkat_core::ops_lifecycle::OperationStatus,
    bool,
)> {
    use meerkat_core::ops_lifecycle::{OperationKind, OperationSource};
    registry
        .list_operations()
        .expect("read the seated member's operations")
        .into_iter()
        .filter(|op| {
            op.kind == OperationKind::MobMemberChild
                && op.operation_source == Some(OperationSource::session_child(child.clone()))
        })
        .map(|op| (op.id, op.status, op.terminal))
        .collect()
}

/// The one operation the seated member of `pair` stands on in its owner's
/// registry, running.
fn the_standing_operation(
    owner: &dyn meerkat_core::ops_lifecycle::OpsLifecycleRegistry,
    pair: &ReportingSessions,
) -> meerkat_core::ops_lifecycle::OperationId {
    let operations = seated_member_operations(owner, &pair.reporter_session);
    let [(id, status, ended)] = operations.as_slice() else {
        panic!("the seated member stands on one operation in its owner's registry: {operations:?}");
    };
    assert!(
        *status == meerkat_core::ops_lifecycle::OperationStatus::Running && !*ended,
        "the seated member's operation is running: {operations:?}"
    );
    id.clone()
}

/// The retired seated member of `pair` left nothing open: it is not in the
/// roster, its operation `standing` has ended in its owner's registry, no
/// binding of its session is left, and the member that seated it is served.
async fn assert_the_seated_member_is_retired(
    pair: &ReportingSessions,
    owner: &dyn meerkat_core::ops_lifecycle::OpsLifecycleRegistry,
    standing: &meerkat_core::ops_lifecycle::OperationId,
) {
    wait_until(
        "the retired member left the roster",
        Duration::from_secs(10),
        || async { matches!(pair.mob.handle.get_member(&pair.reporter).await, Ok(None)) },
    )
    .await;
    let operations = seated_member_operations(owner, &pair.reporter_session);
    assert!(
        matches!(operations.as_slice(), [(id, _, true)] if id == standing),
        "the retirement ended the member's own operation in its owner's registry, and no other \
         stands there: {operations:?}"
    );
    assert!(
        !pair
            .mob
            .handle
            .session_ops_adapter
            .has_session_binding_for_test(&pair.reporter_session),
        "no binding of the retired member's session is left"
    );
    pair.mob
        .send(0, "the owner after the retirement")
        .await
        .expect("the member that seated it is served after the retirement");
}

/// A member seated under another member's session is degraded by a failed
/// commit of its own session, and the store takes commits again. Its reload
/// answers, its registration no longer asks for one, and it is served on
/// the SAME session, its work reporting to the session it is seated under.
/// The operation it stands on in that session's registry is the same one
/// before and after, and still running.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_degraded_member_seated_under_another_members_session_is_reloaded_and_served() {
    let pair = ReportingSessions::seated().await;
    let owner = owner_registry(&pair).await;
    let standing = the_standing_operation(owner.as_ref(), &pair);
    degrade_the_seated_member(&pair).await;

    let reloaded = tokio::time::timeout(
        Duration::from_secs(15),
        pair.mob.handle.reload_member_registration(&pair.reporter),
    )
    .await
    .expect("the reload settles");
    let outcome = match reloaded {
        Ok(outcome) => outcome,
        Err(error) => panic!(
            "the reload of a degraded member seated under another member's session answered \
             {error:?}"
        ),
    };
    assert_eq!(outcome.disposition, MemberReloadDisposition::Discarded);
    assert_eq!(
        outcome.session_id, pair.reporter_session,
        "the reload keeps the SAME session"
    );
    assert!(
        pair.mob
            .adapter
            .durability_reload_required(&pair.reporter_session)
            .await
            .is_none(),
        "the reloaded registration asks for no reload"
    );
    assert_eq!(
        the_standing_operation(owner.as_ref(), &pair),
        standing,
        "the reload left the member's operation in its owner's registry as it was"
    );

    let reported = reporter_progress(owner.as_ref(), &pair.reporter_session);
    pair.send_reporter("the seated member after its reload")
        .await
        .expect("a delivery to the reloaded member is admitted");
    pair.wait_for_reporter_prompt("the seated member after its reload")
        .await;
    assert!(
        reporter_progress(owner.as_ref(), &pair.reporter_session) > reported,
        "the reloaded member's work reports to the registry of the session it is seated under"
    );
    assert_eq!(
        pair.reporting().await,
        vec![pair.reporter.clone()],
        "the reloaded member still reports to its owner's session"
    );
    assert_eq!(
        the_standing_operation(owner.as_ref(), &pair),
        standing,
        "the reloaded member works on the operation it stood on before"
    );
}

/// A member seated under another member's session is degraded by a failed
/// commit of its own session, and the store takes commits again. Its
/// retirement answers, it leaves the roster, its operation ends in the
/// registry of the session it was seated under, no binding of its session
/// is left, and the member that seated it is still served.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_degraded_member_seated_under_another_members_session_is_retired() {
    let pair = ReportingSessions::seated().await;
    let owner = owner_registry(&pair).await;
    let standing = the_standing_operation(owner.as_ref(), &pair);
    degrade_the_seated_member(&pair).await;

    let retired = tokio::time::timeout(
        Duration::from_secs(30),
        pair.mob.handle.retire(pair.reporter.clone()),
    )
    .await
    .expect("the retirement settles");
    if let Err(error) = retired {
        panic!(
            "the retirement of a degraded member seated under another member's session \
             answered {error:?}"
        );
    }
    assert_the_seated_member_is_retired(&pair, owner.as_ref(), &standing).await;
}

/// The retirement of a degraded seated member discards the degraded
/// registration while it quiesces the member's runtime. Its turn boundary
/// then meets the registration that replaced it, which has no runtime owner,
/// reads the member's binding there and asks for no reload: here a reload
/// asked for at the boundary would be refused, and the retirement answers,
/// leaves nothing open and leaves that refusal waiting.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_degraded_member_seated_under_another_members_session_retires_with_no_boundary_reload() {
    use crate::runtime::provisioner::disposal_reload_test_hooks as disposal;
    let pair = ReportingSessions::seated().await;
    let owner = owner_registry(&pair).await;
    let standing = the_standing_operation(owner.as_ref(), &pair);
    degrade_the_seated_member(&pair).await;
    disposal::refuse_next_boundary_reload(&pair.reporter_session);

    let retired = tokio::time::timeout(
        Duration::from_secs(30),
        pair.mob.handle.retire(pair.reporter.clone()),
    )
    .await
    .expect("the retirement settles");
    if let Err(error) = retired {
        panic!(
            "the retirement of a degraded member seated under another member's session, with a \
             reload at its turn boundary refused, answered {error:?}"
        );
    }
    assert!(
        disposal::boundary_reload_refusal_is_armed(&pair.reporter_session),
        "the retirement asked for no reload at its turn boundary: the refusal is still waiting"
    );
    assert_the_seated_member_is_retired(&pair, owner.as_ref(), &standing).await;
}
