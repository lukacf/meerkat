//! The decision cited by an execution stays attached to that attempt.

#![allow(clippy::unwrap_used)]

use crate::register_rows::{Rig, Seated, StoreKind, actor, refusal, scope};
use crate::{
    WorkDecisionTopic, WorkExecutionAuthority, WorkExecutionBinding, WorkExecutionBindingId,
    WorkExecutionCitation, WorkExecutionMachine, WorkExecutionTarget, WorkGraphError,
    WorkGraphEvent, WorkGraphEventKind, WorkItem, WorkItemRef, WorkRegisterInput,
    WorkRegisterRefusal, WorkRegisterService, WorkRulingId, WorkRulingState, WorkVerdict,
};

const REASON: &str = "The chair reviewed the migration schedule.";

const STORES: &[StoreKind] = &[
    StoreKind::Memory,
    #[cfg(not(target_arch = "wasm32"))]
    StoreKind::Sqlite,
];

fn attempt(item: &WorkItem) -> WorkExecutionBinding {
    let binding_id = WorkExecutionBindingId::generated();
    let target = WorkExecutionTarget::mob_flow(
        "alpha",
        "release",
        format!("sha256:{}", "a".repeat(64)),
        uuid::Uuid::now_v7().to_string(),
        WorkExecutionAuthority::TargetOwner,
        serde_json::json!({}),
    )
    .unwrap();
    let (machine_state, _) = WorkExecutionMachine::bind(&binding_id, target.run_id()).unwrap();
    WorkExecutionBinding {
        idempotency_key: binding_id.to_string(),
        binding_id,
        work_ref: WorkItemRef {
            realm_id: item.realm_id.clone(),
            namespace: item.namespace.clone(),
            item_id: item.id.clone(),
        },
        target,
        correlation_id: uuid::Uuid::now_v7().to_string(),
        supersedes: None,
        machine_state,
        created_at: chrono::Utc::now(),
    }
}

async fn decide(
    row: &mut Seated,
    verdict: WorkVerdict,
    replaces: Option<WorkRulingId>,
) -> WorkRulingId {
    let proposal = row
        .liaison(|id, version| {
            WorkRegisterInput::propose(
                id,
                version,
                scope(&["release.cut", "release.scope"]),
                "Release the plan on Friday?",
            )
        })
        .await
        .proposal_id
        .unwrap();
    row.by("chair", 5, |id, version| {
        let input = WorkRegisterInput::rule(id, version, proposal, verdict, "Friday release.")
            .with_reason(REASON);
        match replaces {
            Some(old) => input.superseding(old),
            None => input,
        }
    })
    .await
    .ruling_id
    .unwrap()
}

fn cite<'a>(
    register: &'a WorkRegisterService,
    topic: &'a WorkDecisionTopic,
    ruling: &'a WorkRulingId,
) -> WorkExecutionCitation<'a> {
    WorkExecutionCitation {
        register,
        topic,
        ruling,
    }
}

fn assert_conflict(result: Result<impl std::fmt::Debug, WorkGraphError>) {
    assert!(
        matches!(result, Err(WorkGraphError::Conflict(_))),
        "{result:?}"
    );
}

#[tokio::test]
async fn an_execution_keeps_its_exact_decision_across_replacement_and_reopen() {
    for &kind in STORES {
        let mut row = Seated::on(kind).await;
        let original = decide(&mut row, WorkVerdict::Approved, None).await;
        let cut = WorkDecisionTopic::new("release.cut").unwrap();
        let other = WorkDecisionTopic::new("release.scope").unwrap();
        let binding = attempt(&row.plan);
        let revision = row.plan.revision;
        {
            let bridge = row.rig.graph().execution_bridge();
            let register = row.rig.as_actor("liaison", 3);
            let citation = cite(&register, &cut, &original);
            assert_conflict(bridge.check_execution_citation(&binding, citation).await);
            let bound = bridge
                .bind_execution_citing(binding.clone(), revision, citation)
                .await
                .unwrap();
            assert_eq!(bound.binding, binding);
            let event = row
                .rig
                .graph
                .execution_bind_event(&binding)
                .await
                .unwrap()
                .unwrap();
            assert!(!event.payload.to_string().contains(REASON));
            bridge
                .check_execution_citation(&binding, citation)
                .await
                .unwrap();
            // Both topics are covered. Only one was cited at bind time.
            assert_conflict(
                bridge
                    .bind_execution_citing(
                        binding.clone(),
                        revision,
                        cite(&register, &other, &original),
                    )
                    .await,
            );
            assert_conflict(
                bridge
                    .check_execution_citation(&binding, cite(&register, &other, &original))
                    .await,
            );
            bridge
                .bind_execution(binding.clone(), revision)
                .await
                .unwrap();
        }
        let replacement = decide(&mut row, WorkVerdict::Approved, Some(original.clone())).await;
        row.rig.reopen();
        let bridge = row.rig.graph().execution_bridge();
        let register = row.rig.as_actor("liaison", 3);
        let citation = cite(&register, &cut, &original);
        let history = register
            .execution_decision(&binding.binding_id)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(history.binding, binding);
        assert_eq!(history.topic, cut);
        assert_eq!(history.ruling.ruling.id, original);
        assert_eq!(history.ruling.ruling.decider, actor("chair", 5).record());
        assert_eq!(history.ruling.ruling.reason.as_deref(), Some(REASON));
        assert_eq!(history.ruling.ruling.state, WorkRulingState::Superseded);
        assert_eq!(
            history.ruling.ruling.superseded_by.as_ref(),
            Some(&replacement)
        );
        bridge
            .check_execution_citation(&binding, citation)
            .await
            .unwrap();
        let replay = bridge
            .bind_execution_citing(binding.clone(), revision, citation)
            .await
            .unwrap();
        assert_eq!(replay.binding, binding);
        assert_conflict(
            bridge
                .bind_execution_citing(
                    binding.clone(),
                    revision,
                    cite(&register, &cut, &replacement),
                )
                .await,
        );
        let mut altered = binding.clone();
        altered.idempotency_key = "different-attempt".into();
        assert_conflict(bridge.check_execution_citation(&altered, citation).await);
        row.rig.host.unseat("liaison");
        assert!(
            register
                .execution_decision(&binding.binding_id)
                .await
                .is_err()
        );
        assert_conflict(bridge.check_execution_citation(&binding, citation).await);
        assert_conflict(
            bridge
                .bind_execution_citing(binding, revision, citation)
                .await,
        );
    }
}

#[tokio::test]
async fn review_execution_action_keeps_the_cited_approval_when_a_rejection_now_stands() {
    for &kind in STORES {
        let mut row = Seated::on(kind).await;
        let approved = decide(&mut row, WorkVerdict::Approved, None).await;
        let cut = WorkDecisionTopic::new("release.cut").unwrap();
        let binding = attempt(&row.plan);
        let id = &binding.binding_id;
        {
            let register = row.rig.as_actor("liaison", 3);
            row.rig
                .graph()
                .execution_bridge()
                .bind_execution_citing(
                    binding.clone(),
                    row.plan.revision,
                    cite(&register, &cut, &approved),
                )
                .await
                .unwrap();
            let initial = register.review_execution_action(id, &cut).await.unwrap();
            assert_eq!(initial.operative, [initial.cited.unwrap().ruling]);
        }

        let rejected = decide(&mut row, WorkVerdict::Rejected, Some(approved.clone())).await;
        row.rig.reopen();
        let register = row.rig.as_actor("liaison", 3);
        let review = register.review_execution_action(id, &cut).await.unwrap();
        assert_eq!(review.binding, binding);
        assert_eq!(review.topic, cut);
        let cited = review.cited.as_ref().unwrap();
        assert_eq!(cited.binding, binding);
        assert_eq!(cited.topic, cut);
        assert_eq!(cited.ruling.ruling.id, approved);
        assert_eq!(cited.ruling.ruling.verdict, WorkVerdict::Approved);
        assert_eq!(cited.ruling.ruling.state, WorkRulingState::Superseded);
        assert_eq!(cited.ruling.ruling.superseded_by.as_ref(), Some(&rejected));
        assert_eq!(review.operative.len(), 1);
        let current = &review.operative[0].ruling;
        assert_eq!(current.id, rejected);
        assert_eq!(current.verdict, WorkVerdict::Rejected);
        assert_eq!(current.state, WorkRulingState::Operative);
        assert_eq!(current.supersedes.as_ref(), Some(&approved));

        // Changing the next action filters only the current rulings.
        let publish = WorkDecisionTopic::new("release.publish").unwrap();
        let next = register
            .review_execution_action(id, &publish)
            .await
            .unwrap();
        assert_eq!(next.binding, binding);
        assert_eq!(next.topic, publish);
        assert_eq!(next.cited, review.cited);
        assert!(next.operative.is_empty());

        row.rig.host.unseat("liaison");
        assert_eq!(
            refusal(register.review_execution_action(id, &publish).await),
            WorkRegisterRefusal::ResponsibilityNotFound
        );
    }
}

#[tokio::test]
async fn review_execution_action_does_not_infer_a_citation_from_a_current_approval() {
    for &kind in STORES {
        let mut row = Seated::on(kind).await;
        let approved = decide(&mut row, WorkVerdict::Approved, None).await;
        let binding = attempt(&row.plan);
        row.rig
            .graph()
            .execution_bridge()
            .bind_execution(binding.clone(), row.plan.revision)
            .await
            .unwrap();
        row.rig.reopen();
        let register = row.rig.as_actor("liaison", 3);
        let cut = WorkDecisionTopic::new("release.cut").unwrap();
        let review = register
            .review_execution_action(&binding.binding_id, &cut)
            .await
            .unwrap();
        assert_eq!(review.binding, binding);
        assert_eq!(review.topic, cut);
        assert_eq!(review.cited, None);
        assert_eq!(review.operative.len(), 1);
        assert_eq!(review.operative[0].ruling.id, approved);
        assert_eq!(review.operative[0].ruling.verdict, WorkVerdict::Approved);
    }
}

#[tokio::test]
async fn only_an_operative_approval_for_this_work_and_topic_can_be_cited_at_bind() {
    for &kind in STORES {
        let mut row = Seated::on(kind).await;
        let old = decide(&mut row, WorkVerdict::Approved, None).await;
        let approved = decide(&mut row, WorkVerdict::Approved, Some(old.clone())).await;
        let rejected = decide(&mut row, WorkVerdict::Rejected, None).await;
        let cut = WorkDecisionTopic::new("release.cut").unwrap();
        let prefix = WorkDecisionTopic::new("release").unwrap();
        let bridge = row.rig.graph().execution_bridge();
        let register = row.rig.as_actor("liaison", 3);
        let binding = attempt(&row.plan);
        let revision = row.plan.revision;
        for (topic, ruling) in [
            (&cut, &old),
            (&cut, &rejected),
            (&prefix, &approved),
            (&cut, &WorkRulingId::generated()),
        ] {
            assert_conflict(
                bridge
                    .bind_execution_citing(
                        binding.clone(),
                        revision,
                        cite(&register, topic, ruling),
                    )
                    .await,
            );
        }
        let worker = row.rig.as_actor("worker", 4);
        assert_conflict(
            bridge
                .bind_execution_citing(
                    attempt(&row.migration),
                    row.migration.revision,
                    cite(&worker, &cut, &approved),
                )
                .await,
        );
        assert!(
            bridge
                .find_execution_binding(None, None, binding.binding_id.clone())
                .await
                .unwrap()
                .is_none()
        );
        // An ordinary bind cannot acquire a decision on replay.
        bridge
            .bind_execution(binding.clone(), revision)
            .await
            .unwrap();
        let citation = cite(&register, &cut, &approved);
        assert_conflict(
            bridge
                .bind_execution_citing(binding.clone(), revision, citation)
                .await,
        );
        assert_conflict(bridge.check_execution_citation(&binding, citation).await);
        assert!(
            register
                .execution_decision(&binding.binding_id)
                .await
                .unwrap()
                .is_none()
        );
    }
}

#[tokio::test]
async fn a_register_on_another_store_cannot_supply_a_decision_even_for_the_same_item() {
    for &kind in STORES {
        let mut row = Seated::on(kind).await;
        let approved = decide(&mut row, WorkVerdict::Approved, None).await;
        let cut = WorkDecisionTopic::new("release.cut").unwrap();
        let register = row.rig.as_actor("liaison", 3);
        let other = Rig::on(kind);
        let item = &row.plan;
        let event = WorkGraphEvent::item(
            item.realm_id.clone(),
            item.namespace.clone(),
            item.id.clone(),
            WorkGraphEventKind::Created,
            item.created_at,
            serde_json::json!({"item": item}),
        );
        other.graph.insert_item(item.clone(), event).await.unwrap();
        let bridge = other.graph().execution_bridge();
        let binding = attempt(item);
        assert_conflict(
            bridge
                .bind_execution_citing(
                    binding.clone(),
                    item.revision,
                    cite(&register, &cut, &approved),
                )
                .await,
        );
        bridge.bind_execution(binding, item.revision).await.unwrap();
    }
}

#[path = "register_withdrawal_tests.rs"]
mod register_withdrawal_tests;

#[cfg(not(target_arch = "wasm32"))]
#[path = "revision_bindings_tests.rs"]
mod revision_bindings_tests;

#[tokio::test]
async fn participant_audit_pages_follow_local_versions_and_recheck_access() {
    for &kind in STORES {
        let mut row = Seated::on(kind).await;
        let ruling = decide(&mut row, WorkVerdict::Approved, None).await;
        let revoke = row
            .by("chair", 5, |id, v| {
                WorkRegisterInput::revoke(id, v, ruling.clone(), "The migration needs testing")
            })
            .await;
        row.rig.reopen();
        let id = &row.responsibility;
        let reader = row.rig.as_actor("liaison", 3);
        for bad_limit in [0, 257] {
            assert!(reader.audit_page(id, 0, bad_limit).await.is_err());
        }
        assert!(reader.audit_page(id, u64::MAX, 1).await.is_err());
        let mut cursor = 0;
        let mut events = Vec::new();
        loop {
            let page = reader.audit_page(id, cursor, 2).await.unwrap();
            assert_eq!(page.current_version, revoke.responsibility_version);
            assert_eq!(page.responsibility, *id);
            assert!(page.events.len() <= 2);
            for event in &page.events {
                cursor += 1;
                assert_eq!(event.version, cursor);
            }
            events.extend(page.events);
            let Some(next) = page.next_after_version else {
                break;
            };
            assert_eq!(cursor, next);
        }
        assert_eq!(cursor, row.version);
        assert!(
            reader
                .audit_page(id, cursor, 1)
                .await
                .unwrap()
                .events
                .is_empty()
        );
        let last = events.last().unwrap();
        assert_eq!(last.actor, actor("chair", 5).record());
        assert_eq!(last.step, crate::WorkRegisterStep::Revoke);
        let record = last.ruling.as_ref().unwrap();
        assert_eq!(record.id, ruling);
        assert_eq!(record.reason.as_deref(), Some(REASON));
        assert_eq!(record.grant, crate::register_rows::chair_grant());
        assert_eq!(
            record.revocation.as_ref().unwrap().reason,
            "The migration needs testing"
        );
        let json = serde_json::to_value(&events).unwrap();
        assert!(
            json.as_array()
                .unwrap()
                .iter()
                .all(|e| e.get("seq").is_none())
        );
        let child = &reader.readback(id).await.unwrap().delegated[0].responsibility;
        let worker = row.rig.as_actor("worker", 4);
        assert!(
            worker
                .audit_page(child, 0, 3)
                .await
                .unwrap()
                .events
                .is_empty()
        );
        assert!(
            row.rig
                .as_actor("outsider", 2)
                .audit_page(id, 0, 1)
                .await
                .is_err()
        );
        row.rig.host.unseat("liaison");
        assert!(reader.audit_page(id, cursor - 1, 1).await.is_err());
    }
}
