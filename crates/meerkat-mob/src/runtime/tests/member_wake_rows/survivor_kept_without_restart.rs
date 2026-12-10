//! A member whose seating member is retired, kept without a restart.
//!
//! A member seated through `MobHandle::spawn_spec_with_generated_owner_context`
//! (the function the member spawn tools end in) reports each dispatch to the
//! operation registry of the session that seated it. When that session's
//! registration ends, the dispatch doors refuse (`operation owner is
//! retired`), and they go on refusing until the member's own session is built
//! again: the member then owns its own work.
//!
//! The row pins the route a host that holds the handle has for that, with no
//! restart: it releases the member, and the member's next dispatch wakes it
//! on the same session, with the work it did before, as its own operation
//! owner. Nothing is moved at the seating member's retirement, and nobody
//! else gains the member's work.
//!
//! Read in the row, beside the route:
//! - the control scope the release asks: a principal that holds no scope is
//!   refused with the typed denial naming `Retire`, and nothing is released;
//!   the owner principal releases;
//! - the lifecycle route: the member is Live, then Dormant with no live
//!   session actor and no build, then Live after exactly one build that its
//!   next dispatch caused, on the same seat (generation, fence, runtime id).
//!
//! A host that speaks only a surface that does not carry the release has no
//! such verb; this row says nothing about it.

use super::*;

fn bounded() -> BoundedResultSpec {
    BoundedResultSpec::new("survivor-route", 256).expect("bounded spec")
}

/// One tracked dispatch to `member` through
/// `MobHandle::start_work_for_identity_bounded`: the text the caller's wait
/// received, or the door's refusal.
async fn tracked_dispatch(
    handle: &MobHandle,
    member: &AgentIdentity,
    text: &str,
) -> Result<String, MobError> {
    let turn = tokio::time::timeout(
        WAIT,
        handle.start_work_for_identity_bounded(
            member.clone(),
            WorkSpec::new(ContentInput::Text(text.to_string()), WorkOrigin::Internal),
            HandlingMode::Queue,
            bounded(),
        ),
    )
    .await
    .expect("the door answers in time")?;
    let result = tokio::time::timeout(WAIT, turn.wait_bounded(bounded()))
        .await
        .expect("the caller's wait ends in time");
    match result {
        Ok(result) => Ok(result.result().result().text().to_string()),
        Err(error) => panic!(
            "an admitted tracked turn must return its result: {:?}",
            error.failure()
        ),
    }
}

/// The mob-child operations `registry` holds for the member on `session`.
fn member_operations(
    registry: &Arc<dyn meerkat_core::ops_lifecycle::OpsLifecycleRegistry>,
    session: &SessionId,
) -> Vec<meerkat_core::ops_lifecycle::OperationLifecycleSnapshot> {
    use meerkat_core::ops_lifecycle::{OperationKind, OperationSource};

    let source = OperationSource::session_child(session.clone());
    registry
        .list_operations()
        .expect("list the registry's operations")
        .into_iter()
        .filter(|operation| {
            operation.kind == OperationKind::MobMemberChild
                && operation.operation_source.as_ref() == Some(&source)
        })
        .collect()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_survivor_released_by_the_host_is_woken_by_its_next_dispatch_as_its_own_owner() {
    use crate::control_policy::{CommandAuthority, ControlScope, MobControlPrincipal};
    use meerkat_core::ops_lifecycle::OperationStatus;

    let fixture = WakeFixture::new("survivor-route").await;

    // A member seats the survivor: the survivor's operation is in the
    // seating member's registry.
    let seating = fixture.spawn("seating").await;
    let seating_session = fixture.session(&seating).await;
    let owner_registry = fixture
        .handle
        .generated_ops_owner_context_for_test(seating_session.clone())
        .await
        .expect("the seating member's operation registry")
        .ops_registry;
    let survivor = AgentIdentity::from(format!("survivor-{}", Uuid::new_v4().simple()));
    let mut spec = SpawnMemberSpec::new("worker", survivor.clone());
    spec.continuity_intent = SpawnContinuityIntent::DurableIdentity {
        continuity_key: survivor.to_string(),
    };
    tokio::time::timeout(
        WAIT,
        fixture
            .handle
            .spawn_spec_with_generated_owner_context(spec, seating_session.clone()),
    )
    .await
    .expect("the spawn answers")
    .expect("the member spawn tools' path seats the survivor under the seating member's session");
    fixture
        .wait_residency(&survivor, Some(mob_dsl::MemberMaterializationPhase::Live))
        .await;
    fixture.wait_binding_landed(&survivor).await;
    let session = fixture.session(&survivor).await;
    let seat = fixture.entry(&survivor).await;
    let seated = member_operations(&owner_registry, &session);
    assert!(
        matches!(
            seated.as_slice(),
            [operation] if !operation.terminal && operation.owner_session_id == seating_session
        ),
        "staging: the survivor's one operation is live in the seating member's registry: {seated:?}"
    );

    // Work before the retirement: the caller receives its result.
    let before = token("survivor-before");
    let first = tracked_dispatch(&fixture.handle, &survivor, &before)
        .await
        .expect("a tracked turn is admitted while the seating member is live");
    assert_eq!(
        fixture.client.requests_mentioning(&before),
        1,
        "the survivor ran the turn"
    );
    let reported_to_the_owner = member_operations(&owner_registry, &session)
        .iter()
        .map(|operation| operation.progress_count)
        .sum::<u32>();

    // The seating member is retired. Nothing moves: the survivor keeps its
    // seat, its operation in the retired registry is terminated, and the
    // door refuses.
    tokio::time::timeout(WAIT, fixture.handle.retire(seating.clone()))
        .await
        .expect("the retire answers")
        .expect("the seating member retires");
    assert_eq!(
        format!("{:?}", owner_registry.owner_admission()),
        "Ok(Retired)",
        "staging: the seating member's registration has ended"
    );
    let refused_text = token("survivor-refused");
    let refused = tracked_dispatch(&fixture.handle, &survivor, &refused_text)
        .await
        .expect_err("a tracked turn is refused after the seating member's retirement");
    assert!(
        refused.to_string().contains("operation owner is retired"),
        "the refusal says that the operation's owner is retired: {refused:?}"
    );
    assert_eq!(
        fixture.residency(&survivor),
        Some(mob_dsl::MemberMaterializationPhase::Live),
        "the survivor stays seated and live"
    );

    // The control scope the release asks.
    let unscoped = fixture
        .handle
        .clone()
        .with_command_authority(CommandAuthority::principal(MobControlPrincipal::Unresolved));
    let denied = tokio::time::timeout(WAIT, unscoped.release_member(&survivor))
        .await
        .expect("the release answers")
        .expect_err("a principal that holds no scope releases no member");
    assert!(
        matches!(
            &denied,
            MobError::ScopeDenied(denial)
                if denial.required == ControlScope::Retire && denial.presented.is_empty()
        ),
        "the release asks the Retire scope: {denied:?}"
    );
    assert_eq!(
        fixture.residency(&survivor),
        Some(mob_dsl::MemberMaterializationPhase::Live),
        "a denied release releases nothing"
    );
    let host = fixture
        .handle
        .clone()
        .with_command_authority(CommandAuthority::principal(MobControlPrincipal::Owner));

    // The host releases the survivor: Dormant, no live session actor, no
    // build, the same seat on the same session.
    // The release is the one from the operation owner that ended: a
    // resting release would leave the survivor refused.
    let builds_before = fixture.preparer.prepared_count();
    tokio::time::timeout(WAIT, host.release_member_from_operation_owner(&survivor))
        .await
        .expect("the release answers")
        .expect("the host releases the quiescent survivor");
    fixture
        .wait_residency(
            &survivor,
            Some(mob_dsl::MemberMaterializationPhase::Dormant),
        )
        .await;
    assert!(
        !MobSessionService::live_session_actor_registered(&*fixture.service, &session)
            .await
            .unwrap_or(false),
        "a released survivor keeps no live session actor"
    );
    let released = fixture.entry(&survivor).await;
    assert_eq!(released.generation, seat.generation);
    assert_eq!(released.fence_token, seat.fence_token);
    assert_eq!(fixture.session(&survivor).await, session);
    assert_eq!(
        fixture.preparer.prepared_count(),
        builds_before,
        "a release builds nothing"
    );

    // Its next dispatch wakes it and is admitted; the caller receives the
    // result.
    let after = token("survivor-after");
    let second = tracked_dispatch(&host, &survivor, &after)
        .await
        .expect("the dispatch wakes the released survivor and is admitted");
    assert_eq!(
        fixture.residency(&survivor),
        Some(mob_dsl::MemberMaterializationPhase::Live)
    );
    assert_eq!(
        fixture.preparer.prepared_count(),
        builds_before + 1,
        "one wake, one build"
    );
    let woken = fixture.entry(&survivor).await;
    assert_eq!(woken.generation, seat.generation);
    assert_eq!(woken.fence_token, seat.fence_token);
    assert_eq!(woken.agent_runtime_id, seat.agent_runtime_id);
    assert_eq!(
        fixture.session(&survivor).await,
        session,
        "the wake restores the same session"
    );

    // The surviving work: the turn after the wake ran with the turn before
    // the retirement in its history, and the refused dispatch never reached
    // the survivor.
    assert_eq!(
        fixture
            .client
            .requests_mentioning_all(&[before.as_str(), after.as_str()]),
        1,
        "the woken survivor's turn runs with its history"
    );
    assert_eq!(
        fixture.client.requests_mentioning(&refused_text),
        0,
        "the refused dispatch reached no model request"
    );
    let transcript = fixture.transcript(&session).await;
    assert!(
        transcript.contains(&before) && transcript.contains(&after),
        "the survivor's transcript holds the work before and after"
    );

    // Its own owner: one live operation in its own registry, owned by its
    // own session, which received the dispatch's report. The ended owner's
    // registry gained nothing.
    let own_registry = fixture
        .handle
        .generated_ops_owner_context_for_test(session.clone())
        .await
        .expect("the survivor's own operation registry")
        .ops_registry;
    let own = member_operations(&own_registry, &session);
    assert!(
        matches!(
            own.as_slice(),
            [operation]
                if !operation.terminal
                    && operation.owner_session_id == session
                    && operation.progress_count >= 1
        ),
        "the woken survivor owns its one live operation, which took the dispatch's report: {own:?}"
    );
    let ended = member_operations(&owner_registry, &session);
    assert!(
        matches!(
            ended.as_slice(),
            [operation] if operation.terminal && operation.status == OperationStatus::Terminated
        ),
        "the ended owner's registry holds the survivor's one terminated operation: {ended:?}"
    );
    assert_eq!(
        ended
            .iter()
            .map(|operation| operation.progress_count)
            .sum::<u32>(),
        reported_to_the_owner,
        "the ended owner's registry took no further report"
    );

    println!(
        "ROUTE PIN | release asks: {} (an unresolved principal is denied; the owner principal releases) | \
         route: Live, Dormant (no live session actor, no build), Live (one build, by the dispatch) | \
         same session: true | same seat: generation, fence and runtime id | \
         before the retirement the caller received {first:?}; after the release it received {second:?} | \
         owner after the wake: the survivor's own session",
        ControlScope::Retire.name()
    );
    fixture.finish().await;
}
