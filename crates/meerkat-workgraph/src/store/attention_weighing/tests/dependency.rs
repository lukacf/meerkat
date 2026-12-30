//! The release of a dependency is a store event, not a write of the target.
use super::*;
use crate::{
    CloseWorkItemRequest, LinkWorkItemsRequest, WorkEdgeKind, WorkGraphEventFilter,
    WorkGraphEventKind, WorkStatus,
};

async fn blocker(kept: &Kept, item: &WorkItem) -> WorkItem {
    // A binding on the blocker makes the close append another event after
    // Closed. The later attention stop must not become the evidence.
    let (source, _) = kept.goal("blocker with attention", None).await;
    kept.service()
        .link(LinkWorkItemsRequest {
            realm_id: None,
            namespace: None,
            kind: WorkEdgeKind::Blocks,
            from_id: source.id.clone(),
            to_id: item.id.clone(),
        })
        .await
        .expect("link");
    kept.item(&source).await
}

async fn close(service: &WorkGraphService, source: WorkItem) {
    service
        .close(CloseWorkItemRequest {
            realm_id: None,
            namespace: None,
            id: source.id,
            expected_revision: source.revision,
            status: WorkStatus::Completed,
        })
        .await
        .expect("close");
}

async fn pursued(kept: &Kept) -> (WorkItem, WorkAttentionBinding) {
    let target = GoalAttentionTarget::Owner {
        owner_key: bound_member("pursuer"),
    };
    let goal = kept
        .service()
        .as_the_target_of(&target)
        .create_goal(goal_request("pursued", WorkAttentionMode::Pursue, target))
        .await
        .expect("goal");
    (goal.item, goal.attention)
}

#[tokio::test]
async fn final_external_close_keeps_its_own_sequence_even_when_paused() {
    for kept in Kept::both().await {
        let (item, binding) = pursued(&kept).await;
        let first = blocker(&kept, &item).await;
        let last = blocker(&kept, &item).await;
        kept.service()
            .pause_attention(AttentionPauseRequest {
                binding_id: binding.binding_id.clone(),
                realm_id: None,
                namespace: None,
                expected_revision: binding.machine_state.revision,
                until: None,
            })
            .await
            .expect("pause");
        let writer = kept
            .service()
            .for_caller(bound_member("writer"))
            .await
            .expect("writer");
        let before = kept.row(&binding).await;
        close(&writer, first).await;
        assert_eq!(kept.row(&binding).await.row_revision, before.row_revision);
        close(&writer, last.clone()).await;
        let events = kept
            .service()
            .events(WorkGraphEventFilter::default())
            .await
            .expect("events");
        let seq = events
            .iter()
            .find(|event| {
                event.kind == WorkGraphEventKind::Closed && event.item_id.as_ref() == Some(&last.id)
            })
            .and_then(|event| event.seq)
            .expect("close sequence");
        assert!(seq > 0);
        assert!(events.last().and_then(|event| event.seq) > Some(seq));
        let kept = kept.reopened();
        let after = kept.row(&binding).await;
        let mut expected = before.weighing;
        expected.dependency.latest = u64::try_from(seq).expect("positive");
        assert_eq!(after.weighing, expected, "{}", kept.name());
        assert_eq!(after.row_revision, before.row_revision + 1);
        assert_eq!(kept.item(&item).await.revision, item.revision);
    }
}

#[tokio::test]
async fn self_unknown_and_unresolved_session_cannot_create_a_dependency_mark() {
    for kept in Kept::both().await {
        let same = kept
            .service()
            .for_caller(bound_member("pursuer"))
            .await
            .expect("same");
        let other = kept
            .service()
            .for_caller(bound_member("writer"))
            .await
            .expect("other");
        let ambiguous = kept
            .service()
            .for_caller(WorkOwnerKey::mob_agent("mob", "pursuer").expect("member"))
            .await
            .expect("ambiguous");
        let unbound = kept
            .service()
            .for_session_caller(&meerkat_core::SessionId::new())
            .await
            .expect("session");
        let goal = pursued(&kept).await;
        for (service, (item, binding)) in [
            (&same, goal.clone()),
            (&ambiguous, goal.clone()),
            (&unbound, goal.clone()),
            (kept.service(), goal),
            (&other, kept.goal("session", None).await),
        ] {
            let source = blocker(&kept, &item).await;
            let before = kept.row(&binding).await;
            close(service, source).await;
            assert_eq!(kept.row(&binding).await.row_revision, before.row_revision);
        }
    }
}

/// A delivery that never admitted anything must leave the old cause
/// pending, without manufacturing an ordinary write of the dependent.
#[tokio::test]
async fn withdrawn_dependency_turn_waits_for_the_new_blocker() {
    for kept in Kept::both().await {
        let (item, binding) = pursued(&kept).await;
        let writer = kept
            .service()
            .for_caller(bound_member("writer"))
            .await
            .expect("writer");
        let first = blocker(&kept, &item).await;
        close(&writer, first).await;
        let kept = kept.reopened();
        assert_eq!(
            kept.decide(&binding, &item, 0).await,
            AttentionTurnStartDecision::Started { starts: 1 }
        );
        let second = blocker(&kept, &item).await;
        kept.withdraw(&binding, item.revision, 0).await;
        let kept = kept.reopened();
        assert_eq!(
            kept.decide(&binding, &item, 1).await,
            AttentionTurnStartDecision::UpToDate
        );
        let writer = kept
            .service()
            .for_caller(bound_member("writer"))
            .await
            .expect("writer");
        close(&writer, second).await;
        assert_eq!(
            kept.decide(&binding, &item, 1).await,
            AttentionTurnStartDecision::Started { starts: 2 }
        );
        let completed = kept
            .complete(&binding, item.revision, 1, item.revision)
            .await;
        assert_eq!(completed.dependency.covered, completed.dependency.latest);
        assert_eq!(
            kept.decide(&binding, &item, 2).await,
            AttentionTurnStartDecision::UpToDate
        );
    }
}

/// An exact no-staging receipt is a withdrawal. A staged request with
/// unknown effects stays closed even if another dependency later clears.
#[tokio::test]
async fn dependency_retry_requires_proof_that_nothing_was_staged() {
    for kept in Kept::both().await {
        let (item, binding) = pursued(&kept).await;
        let writer = kept
            .service()
            .for_caller(bound_member("writer"))
            .await
            .expect("writer");
        close(&writer, blocker(&kept, &item).await).await;
        assert_eq!(
            kept.decide(&binding, &item, 0).await,
            AttentionTurnStartDecision::Started { starts: 1 }
        );
        let second = blocker(&kept, &item).await;
        let restored = kept
            .end(
                &binding,
                &AttentionTurnEnd {
                    stage_attempts: 0,
                    ..incomplete_end(item.revision, 0)
                },
            )
            .await;
        assert!(restored.dependency.pending());
        assert_eq!(restored.dependency.started, 0);
        let kept = kept.reopened();
        assert_eq!(
            kept.decide(&binding, &item, 1).await,
            AttentionTurnStartDecision::UpToDate
        );
        let writer = kept
            .service()
            .for_caller(bound_member("writer"))
            .await
            .expect("writer");
        close(&writer, second).await;
        assert_eq!(
            kept.decide(&binding, &item, 1).await,
            AttentionTurnStartDecision::Started { starts: 2 }
        );
        kept.end(&binding, &incomplete_end(item.revision, 1)).await;
        close(&writer, blocker(&kept, &item).await).await;
        let kept = kept.reopened();
        assert_eq!(
            kept.decide(&binding, &item, 2).await,
            AttentionTurnStartDecision::EndedIncomplete
        );
    }
}

/// A release-only start can overlap the target's other work. Withdrawal
/// must consume only the uninterrupted chain proved by the store. A later
/// external write still owes a turn even when the target writes again.
#[tokio::test]
async fn unadmitted_dependency_restores_only_contiguous_own_writes() {
    for never_staged in [false, true] {
        for interrupted in [false, true] {
            for kept in Kept::both().await {
                let (item, binding) = pursued(&kept).await;
                let writer = kept
                    .service()
                    .for_caller(bound_member("writer"))
                    .await
                    .expect("writer");
                let pursuer = kept
                    .service()
                    .for_caller(bound_member("pursuer"))
                    .await
                    .expect("pursuer");
                close(&writer, blocker(&kept, &item).await).await;
                assert_eq!(
                    kept.decide(&binding, &item, 0).await,
                    AttentionTurnStartDecision::Started { starts: 1 }
                );
                let own = pursuer
                    .update(rename_request(&item))
                    .await
                    .expect("own write");
                let own = pursuer
                    .update(rename_request(&own))
                    .await
                    .expect("second own write");
                let current = if interrupted {
                    let other = writer
                        .update(rename_request(&own))
                        .await
                        .expect("external write");
                    pursuer
                        .update(rename_request(&other))
                        .await
                        .expect("later own write")
                } else {
                    own.clone()
                };
                let _blocker = blocker(&kept, &current).await;
                let kept = kept.reopened();
                assert_eq!(
                    kept.row(&binding)
                        .await
                        .weighing
                        .own_writes_through_item_revision,
                    own.revision
                );
                let restored = if never_staged {
                    kept.end(
                        &binding,
                        &AttentionTurnEnd {
                            stage_attempts: 0,
                            ..incomplete_end(item.revision, 0)
                        },
                    )
                    .await
                } else {
                    kept.withdraw(&binding, item.revision, 0).await
                };
                assert!(restored.dependency.pending());
                assert_eq!(restored.weighed_item_revision, own.revision);
                let kept = kept.reopened();
                assert_eq!(
                    kept.decide(&binding, &current, 1).await,
                    if interrupted {
                        AttentionTurnStartDecision::Started { starts: 2 }
                    } else {
                        AttentionTurnStartDecision::UpToDate
                    },
                    "{} never_staged={never_staged} interrupted={interrupted}",
                    kept.name()
                );
            }
        }
    }
}
