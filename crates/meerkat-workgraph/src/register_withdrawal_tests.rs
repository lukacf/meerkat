//! Exercise the register's public inputs through the same execution bridge
//! that resolves historical citations. Every row runs on both stores.

use super::*;
use crate::register_rows::{REALM, chair_grant, committed, party};
use crate::{
    WorkDecisionAuthority, WorkDecisionDuration, WorkDecisionSubject, WorkDecisionTerms,
    WorkRegisterOutcome, WorkRegisterRequest, WorkRegisterStep,
};

#[tokio::test]
async fn revoke_then_delete_preserves_the_original_citation_and_its_audit_trail() {
    for &kind in STORES {
        let mut row = Seated::on(kind).await;
        let first = decide(&mut row, WorkVerdict::Approved, None).await;
        let ruling = decide(&mut row, WorkVerdict::Approved, Some(first.clone())).await;
        let topic = WorkDecisionTopic::new("release.cut").unwrap();
        let binding = attempt(&row.plan);
        let original = {
            let register = row.rig.as_actor("liaison", 3);
            row.rig
                .graph()
                .execution_bridge()
                .bind_execution_citing(
                    binding.clone(),
                    row.plan.revision,
                    cite(&register, &topic, &ruling),
                )
                .await
                .unwrap();
            let snapshot = register.readback(&row.responsibility).await.unwrap();
            snapshot.ruling_by_id(&ruling).unwrap().ruling.clone()
        };
        let reason = "The new date conflicts with the freeze.";
        let request = row.rig.request(WorkRegisterInput::revoke(
            row.responsibility.clone(),
            row.version,
            ruling.clone(),
            reason,
        ));
        let receipt = committed(row.rig.as_actor("chair", 5).input(request.clone()).await);
        assert_eq!(receipt.step, WorkRegisterStep::Revoke);
        assert_eq!(receipt.responsibility_version, row.version + 1);
        assert_eq!(receipt.ruling_id.as_ref(), Some(&ruling));
        assert_eq!(receipt.proposal_id.as_ref(), Some(&original.proposal));
        row.version = receipt.responsibility_version;
        for deleted in [false, true] {
            if deleted {
                let deletion = row
                    .by("chair", 5, |id, v| {
                        WorkRegisterInput::delete(id, v, ruling.clone(), "Archive old decisions")
                    })
                    .await;
                assert_eq!(deletion.step, WorkRegisterStep::Delete);
            }
            row.rig.reopen();
            let register = row.rig.as_actor("liaison", 3);
            let snapshot = register.readback(&row.responsibility).await.unwrap();
            assert!(
                snapshot
                    .operative_for_action(&row.plan.id, &topic)
                    .next()
                    .is_none()
            );
            assert_eq!(
                snapshot.ruling_by_id(&first).unwrap().ruling.state,
                WorkRulingState::Superseded
            );
            let history = register
                .execution_decision(&binding.binding_id)
                .await
                .unwrap()
                .unwrap();
            let mut record = history.ruling.ruling;
            assert_eq!(record, snapshot.ruling_by_id(&ruling).unwrap().ruling);
            assert_eq!(
                record.state,
                if deleted {
                    WorkRulingState::Deleted
                } else {
                    WorkRulingState::Revoked
                }
            );
            assert_eq!(
                record.deletion.take().map(|d| d.reason),
                deleted.then(|| "Archive old decisions".into())
            );
            let revoked = record.revocation.take().unwrap();
            assert_eq!(revoked.actor, actor("chair", 5).record());
            assert_eq!(revoked.grant, chair_grant());
            assert_eq!(revoked.reason, reason);
            assert_eq!(revoked.at, receipt.at);
            assert_eq!(
                revoked.responsibility_version,
                receipt.responsibility_version
            );
            record.state = WorkRulingState::Operative;
            assert_eq!(record, original);
            assert_conflict(
                row.rig
                    .graph()
                    .execution_bridge()
                    .bind_execution_citing(
                        attempt(&row.plan),
                        row.plan.revision,
                        cite(&register, &topic, &ruling),
                    )
                    .await,
            );
            let chair = row.rig.as_actor("chair", 5);
            let steps = row.rig.steps().await;
            assert_eq!(
                chair.input(request.clone()).await.unwrap(),
                WorkRegisterOutcome::Replayed {
                    receipt: receipt.clone()
                }
            );
            let conflicting = WorkRegisterRequest::new(
                request.key.clone(),
                WorkRegisterInput::revoke(
                    row.responsibility.clone(),
                    receipt.responsibility_version - 1,
                    ruling.clone(),
                    "Another reason",
                ),
            );
            assert!(matches!(
                chair.input(conflicting).await.unwrap(),
                WorkRegisterOutcome::Conflict { .. }
            ));
            assert_eq!(steps, row.rig.steps().await);
            let second = WorkRegisterInput::revoke(
                row.responsibility.clone(),
                row.version,
                ruling.clone(),
                reason,
            );
            assert_eq!(
                row.refused("chair", 5, second).await,
                WorkRegisterRefusal::RulingNotOperative
            );
        }
        let events = row
            .rig
            .register
            .register_events(REALM, &row.plan.namespace)
            .await
            .unwrap();
        for (event, step) in events
            .iter()
            .rev()
            .zip([WorkRegisterStep::Delete, WorkRegisterStep::Revoke])
        {
            assert_eq!(event.step, step);
            assert_eq!(event.actor, actor("chair", 5).record());
            assert_eq!(event.ruling_id.as_ref(), Some(&ruling));
            assert_eq!(event.proposal_id.as_ref(), Some(&original.proposal));
        }
        let again =
            WorkRegisterInput::delete(row.responsibility.clone(), row.version, ruling, "Again");
        assert_eq!(
            row.refused("chair", 5, again).await,
            WorkRegisterRefusal::RulingNotOperative
        );
    }
}

#[tokio::test]
async fn withdrawals_require_current_version_original_seat_and_live_held_grant() {
    for &kind in STORES {
        let mut row = Seated::on(kind).await;
        let ruling = decide(&mut row, WorkVerdict::Approved, None).await;
        let id = row.responsibility.clone();
        let v = row.version;
        let revoke =
            |v, reason: &str| WorkRegisterInput::revoke(id.clone(), v, ruling.clone(), reason);
        let input = revoke(v, "Schedule changed");
        for invalid in [
            revoke(v, " \t\n"),
            WorkRegisterInput::delete(id.clone(), v, ruling.clone(), ""),
            WorkRegisterInput::spend(id.clone(), v, ruling.clone(), " invalid "),
        ] {
            assert!(matches!(
                invalid.validate(),
                Err(WorkGraphError::InvalidInput(_))
            ));
        }
        let asks = row.rig.host.grant_asks();
        assert_eq!(
            row.refused("reviewer", 1, input.clone()).await,
            WorkRegisterRefusal::NotTheDecider
        );
        assert_eq!(
            row.refused("outsider", 2, input.clone()).await,
            WorkRegisterRefusal::ResponsibilityNotFound
        );
        assert_eq!(
            row.refused("chair", 5, revoke(v - 1, "Stale")).await,
            WorkRegisterRefusal::StaleRegisterVersion {
                expected: v - 1,
                current: v
            }
        );
        let spend = WorkRegisterInput::spend(id.clone(), v, ruling.clone(), "job-1");
        assert_eq!(
            row.refused("chair", 5, spend).await,
            WorkRegisterRefusal::RulingNotOperative
        );
        assert_eq!(row.rig.host.grant_asks(), asks);
        row.rig.host.before_hold(|host| host.seat("chair", 6));
        assert_eq!(
            row.refused("chair", 5, input.clone()).await,
            WorkRegisterRefusal::AuthorityNotLive
        );
        assert_eq!(
            row.refused("chair", 6, input.clone()).await,
            WorkRegisterRefusal::ResponsibilityNotFound
        );
        row.rig.host.seat("chair", 5);
        row.rig.host.before_hold(|host| host.revoke_grants());
        assert_eq!(
            row.refused("chair", 5, input.clone()).await,
            WorkRegisterRefusal::AuthorityNotLive
        );
        assert_eq!(
            row.refused("chair", 5, input).await,
            WorkRegisterRefusal::AuthorityNotLive
        );
        row.rig.host.grant(
            party("reviewer", 1),
            &row.plan.id,
            scope(&["release.cut", "release.scope"]),
        );
        row.liaison(|id, version| {
            WorkRegisterInput::bind_decider(
                id,
                version,
                crate::register_rows::to("reviewer"),
                scope(&["release.cut", "release.scope"]),
            )
        })
        .await;
        let delete =
            WorkRegisterInput::delete(id.clone(), row.version, ruling.clone(), "Switched deciders");
        assert_eq!(
            row.refused("reviewer", 1, delete).await,
            WorkRegisterRefusal::NotTheDecider
        );
    }
}

#[tokio::test]
async fn one_time_spend_is_keyed_and_cannot_be_repeated_or_undone() {
    for &kind in STORES {
        let mut row = Seated::on(kind).await;
        let end = chrono::Utc::now() + chrono::Duration::days(1);
        let grant = chair_grant().with_terms(WorkDecisionTerms {
            authority: WorkDecisionAuthority::DelegatedAgent { grant_ends_at: end },
            subject: WorkDecisionSubject::Topic(WorkDecisionTopic::new("release.cut").unwrap()),
            duration: WorkDecisionDuration::Once,
            expires_at: None,
            review_at: None,
        });
        row.rig.host.revoke_grants();
        row.rig.host.grant_as(
            party("chair", 5),
            &row.plan.id,
            scope(&["release.cut", "release.scope"]),
            grant,
        );
        let ruling = decide(&mut row, WorkVerdict::Approved, None).await;
        let spend = |version, action: &str| {
            WorkRegisterInput::spend(row.responsibility.clone(), version, ruling.clone(), action)
        };
        let first = row.rig.request(spend(row.version, "job-1"));
        let second = row.rig.request(spend(row.version, "job-2"));
        let chair = row.rig.as_actor("chair", 5);
        let steps = row.rig.steps().await;
        let (left, right) = tokio::join!(chair.input(first.clone()), chair.input(second.clone()));
        let (request, action, winner, loser) = if left.is_ok() {
            (first, "job-1", left, right)
        } else {
            (second, "job-2", right, left)
        };
        let receipt = committed(winner);
        assert_eq!(receipt.step, WorkRegisterStep::Spend);
        assert_eq!(
            refusal(loser),
            WorkRegisterRefusal::StaleRegisterVersion {
                expected: row.version,
                current: row.version + 1,
            }
        );
        assert_eq!(row.rig.steps().await, steps + 1);
        row.rig.reopen();
        let chair = row.rig.as_actor("chair", 5);
        assert_eq!(
            chair.input(request).await.unwrap(),
            WorkRegisterOutcome::Replayed {
                receipt: receipt.clone()
            }
        );
        let snapshot = chair.readback(&row.responsibility).await.unwrap();
        assert!(snapshot.operative.is_empty());
        let used = &snapshot.ruling_by_id(&ruling).unwrap().ruling;
        assert_eq!(used.state, WorkRulingState::Spent);
        assert_eq!(used.spend.as_ref().unwrap().action_id, action);
        assert_eq!(
            row.refused("chair", 5, spend(receipt.responsibility_version, "job-3"))
                .await,
            WorkRegisterRefusal::RulingNotOperative
        );
    }
}

#[tokio::test]
async fn opt_in_commit_fence_checks_the_participant_seat_before_read_and_during_commit() {
    use crate::register_rows::{member, seat};

    for &kind in STORES {
        let row = Seated::on(kind).await;
        let before = row.rig.host.holds();
        let service = row.rig.as_actor("liaison", 3).with_commit_fence();
        let request = row.rig.request(WorkRegisterInput::propose(
            row.responsibility.clone(),
            row.version,
            scope(&["release.cut"]),
            "Proceed?",
        ));
        row.rig.host.before_hold(|host| host.unseat("liaison"));
        assert_eq!(
            refusal(service.input(request.clone()).await),
            WorkRegisterRefusal::AuthorityNotLive
        );
        assert_eq!(
            row.rig.host.last_held(),
            vec![crate::WorkRegisterHostAnswer::Seat {
                key: member("liaison"),
                seat: seat(3),
            }]
        );
        assert_eq!(
            refusal(service.input(request.clone()).await),
            WorkRegisterRefusal::ResponsibilityNotFound
        );
        assert_eq!(row.rig.host.holds(), before + 1);
        row.rig.host.seat("liaison", 3);
        committed(service.input(request).await);
        assert_eq!(row.rig.host.holds(), before + 2);
    }
}

#[tokio::test]
async fn delete_competes_with_revoke_at_one_version_and_never_reopens_a_proposal() {
    for &kind in STORES {
        let mut row = Seated::on(kind).await;
        let ruling = decide(&mut row, WorkVerdict::Approved, None).await;
        let version = row.version;
        let owner = &row.responsibility;
        let chair = row.rig.as_actor("chair", 5);
        let steps = row.rig.steps().await;
        let delete = row.rig.request(WorkRegisterInput::delete(
            owner.clone(),
            version,
            ruling.clone(),
            "Supplied by mistake",
        ));
        let revoke = row.rig.request(WorkRegisterInput::revoke(
            owner.clone(),
            version,
            ruling.clone(),
            "Cancelled",
        ));
        let (left, right) = tokio::join!(chair.input(delete), chair.input(revoke));
        let (winner, loser) = if left.is_ok() {
            (left, right)
        } else {
            (right, left)
        };
        let receipt = committed(winner);
        assert_eq!(
            refusal(loser),
            WorkRegisterRefusal::StaleRegisterVersion {
                expected: version,
                current: version + 1,
            }
        );
        assert_eq!(row.rig.steps().await, steps + 1);
        row.rig.reopen();
        let snapshot = row.rig.as_actor("chair", 5).readback(owner).await.unwrap();
        assert!(snapshot.operative.is_empty());
        let record = &snapshot.ruling_by_id(&ruling).unwrap().ruling;
        assert_eq!(
            record.deletion.is_some(),
            receipt.step == WorkRegisterStep::Delete
        );
        assert_eq!(
            record.revocation.is_some(),
            receipt.step == WorkRegisterStep::Revoke
        );
        let rerule = WorkRegisterInput::rule(
            owner.clone(),
            version + 1,
            record.proposal.clone(),
            WorkVerdict::Approved,
            "Reopen",
        );
        assert_eq!(
            row.refused("chair", 5, rerule).await,
            WorkRegisterRefusal::ProposalNotOpen
        );
        let proposal = row
            .liaison(|id, _| {
                WorkRegisterInput::propose(
                    id,
                    version + 1,
                    scope(&["release.cut", "release.scope"]),
                    "Reinstate?",
                )
            })
            .await
            .proposal_id
            .unwrap();
        let replacement = WorkRegisterInput::rule(
            row.responsibility.clone(),
            row.version,
            proposal,
            WorkVerdict::Approved,
            "Reinstate",
        )
        .superseding(ruling);
        assert_eq!(
            row.refused("chair", 5, replacement).await,
            WorkRegisterRefusal::RulingNotOperative
        );
    }
}
