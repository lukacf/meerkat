#![allow(clippy::unwrap_used, clippy::expect_used)]

use super::*;
use crate::register_rows::{
    Rig, Seated, StoreKind, actor, chair_grant, committed, member, party, refusal, scope,
};
use crate::{
    MemoryWorkGraphStore, MemoryWorkRegisterStore, WorkActor, WorkOrderDesignation,
    WorkRegisterInput as Input, WorkRegisterOutcome, WorkRegisterRefusal, WorkRulingId,
};
use chrono::Duration;
use meerkat_core::TrustDomainId;
use std::sync::Arc;

fn person(domain: &str, id: &str) -> PrincipalRef {
    PrincipalRef::in_domain(
        PrincipalKind::Human,
        id,
        TrustDomainId::new(domain).unwrap(),
    )
    .unwrap()
}

fn id(value: &str) -> WorkDecisionSubjectId {
    WorkDecisionSubjectId::new(value).unwrap()
}

struct Links;

impl WorkDecisionIdentityMap for Links {
    fn person_for(&self, ingress: &WorkDecisionIngress) -> Option<PrincipalRef> {
        let route = (
            ingress.gateway.as_str(),
            ingress.mob.as_str(),
            ingress.channel.as_str(),
        );
        match route {
            ("home", "office", "console") if ingress.speaker == person("home", "a") => {}
            ("desk", "drafts", "chat") if ingress.speaker == person("desk", "b") => {}
            _ => return None,
        }
        Some(person("registry", "author"))
    }
}

#[test]
fn only_explicitly_linked_qualified_humans_share_a_decision_identity() {
    let mut ingress = WorkDecisionIngress {
        gateway: id("home"),
        mob: id("office"),
        channel: id("console"),
        speaker: person("home", "a"),
    };
    let first = WorkDecisionIdentity::resolve(&Links, &ingress).unwrap();
    ingress.gateway = id("desk");
    ingress.mob = id("drafts");
    ingress.channel = id("chat");
    assert!(WorkDecisionIdentity::resolve(&Links, &ingress).is_err());
    ingress.speaker = person("desk", "b");
    let second = WorkDecisionIdentity::resolve(&Links, &ingress).unwrap();
    assert_eq!(first, second);
    assert_eq!(first.owner_key().unwrap(), second.owner_key().unwrap());
    assert!(!serde_json::to_string(&first).unwrap().contains("desk"));
    ingress.speaker = person("foreign", "b");
    assert!(WorkDecisionIdentity::resolve(&Links, &ingress).is_err());
    ingress.speaker = PrincipalRef::new(PrincipalKind::Human, "b").unwrap();
    assert!(WorkDecisionIdentity::resolve(&Links, &ingress).is_err());
    let mut other = person("desk", "b");
    other.kind = PrincipalKind::RuntimeHost;
    assert!(WorkDecisionIdentity::from_authenticated(&other).is_err());
}

fn terms(authority: WorkDecisionAuthority) -> WorkDecisionTerms {
    WorkDecisionTerms {
        subject: WorkDecisionSubject::Agent(id("office/editor")),
        authority,
        duration: WorkDecisionDuration::Standing,
        expires_at: None,
        review_at: None,
    }
}

#[test]
fn the_host_must_supply_a_valid_decider_and_duration() {
    let now = Utc::now();
    let agent = actor("chair", 5).record();
    let author = WorkDecisionIdentity::from_authenticated(&person("office", "editor")).unwrap();
    let principal = WorkActor::host_principal(author.owner_key().unwrap())
        .unwrap()
        .record();
    let other = WorkActor::host_principal(WorkOwnerKey::principal("other").unwrap())
        .unwrap()
        .record();
    let personal = terms(WorkDecisionAuthority::Person { identity: author });
    let issued = chair_grant().with_terms(personal.clone());
    assert!(issued.authorizes_decider_at(&principal, now));
    assert!(!issued.authorizes_decider_at(&other, now));
    assert!(!issued.authorizes_decider_at(&agent, now));
    let declared = chair_grant().with_terms(terms(WorkDecisionAuthority::HostDeclaration));
    assert!(declared.authorizes_decider_at(&other, now));
    assert!(!declared.authorizes_decider_at(&agent, now));
    let invalid = WorkDecisionTerms {
        duration: WorkDecisionDuration::Unspecified,
        ..personal
    };
    assert!(
        !chair_grant()
            .with_terms(invalid)
            .authorizes_decider_at(&principal, now)
    );
    for source in [
        WorkDecisionAuthority::NonDecidingSource,
        WorkDecisionAuthority::AgentConvention,
    ] {
        let grant = chair_grant().with_terms(terms(source));
        assert!(!grant.authorizes_decider_at(&agent, now));
        assert!(!grant.authorizes_decider_at(&principal, now));
    }
    let encoded = serde_json::to_value(&issued).unwrap();
    assert_eq!(encoded["source"]["kind"], "host_declaration_with_terms");
    assert_eq!(
        serde_json::from_value::<WorkDecisionGrant>(encoded).unwrap(),
        issued
    );
    assert_eq!(
        serde_json::to_value(chair_grant()).unwrap()["source"]["kind"],
        "host_declaration"
    );
}

async fn authorized_agent_ruling(row: &mut Seated, terms: WorkDecisionTerms) -> WorkRulingId {
    row.rig.host.revoke_grants();
    row.rig.host.grant_as(
        party("chair", 5),
        &row.plan.id,
        scope(&["release.cut"]),
        chair_grant().with_terms(terms),
    );
    let proposal = row
        .liaison(|owner, version| {
            Input::propose(
                owner,
                version,
                scope(&["release.cut"]),
                "Draft this release only?",
            )
        })
        .await
        .proposal_id
        .unwrap();
    row.by("chair", 5, |owner, version| {
        Input::rule(
            owner,
            version,
            proposal,
            WorkVerdict::Approved,
            "Draft only.",
        )
    })
    .await
    .ruling_id
    .unwrap()
}

#[tokio::test]
async fn an_exact_subject_survives_reopen_and_only_one_use_can_win() {
    for kind in [StoreKind::Memory, StoreKind::Sqlite] {
        let mut row = Seated::on(kind).await;
        let end = Utc::now() + Duration::days(1);
        let mut rule = terms(WorkDecisionAuthority::DelegatedAgent { grant_ends_at: end });
        rule.duration = WorkDecisionDuration::Once;
        let ruling = authorized_agent_ruling(&mut row, rule.clone()).await;
        row.rig.reopen();
        let service = row.rig.as_actor("chair", 5);
        let owner = &row.responsibility;
        let read = service.readback(owner).await.unwrap();
        let topic = WorkDecisionTopic::new("release.cut").unwrap();
        let active = read
            .operative_for_subject(&rule.subject, &topic)
            .next()
            .unwrap();
        assert_eq!(active.ruling.id, ruling);
        assert!(active.ruling.expired_at(end));
        assert!(!active.ruling.can_spend_at(end));
        assert_eq!(
            read.operative_for_subject(&WorkDecisionSubject::Profile(id("office/editor")), &topic)
                .count(),
            0
        );
        let spend = |name| {
            row.rig.request(Input::spend(
                owner.clone(),
                row.version,
                ruling.clone(),
                name,
            ))
        };
        let a = spend("draft-A");
        let b = spend("draft-B");
        let (first, second) = tokio::join!(service.input(a.clone()), service.input(b.clone()));
        assert_ne!(first.is_ok(), second.is_ok());
        let (winner, action) = if first.is_ok() {
            (a, "draft-A")
        } else {
            (b, "draft-B")
        };
        row.rig.reopen();
        let service = row.rig.as_actor("chair", 5);
        assert!(matches!(
            service.input(winner).await.unwrap(),
            WorkRegisterOutcome::Replayed { .. }
        ));
        let read = service.readback(owner).await.unwrap();
        assert!(read.operative.is_empty());
        assert_eq!(read.spent.len(), 1);
        let spent = &read.ruling_by_id(&ruling).unwrap().ruling;
        assert_eq!(spent.spend.as_ref().unwrap().action_id, action);
        assert_eq!(spent.grant.terms(), Some(&rule));
        let retry = row.rig.request(Input::spend(
            owner.clone(),
            read.responsibility.version,
            ruling,
            "other",
        ));
        assert!(service.input(retry).await.is_err());
    }
}

#[tokio::test]
async fn a_persons_decision_cannot_be_replaced_by_an_agent_or_weaker_grant() {
    let rig = Rig::on(StoreKind::Memory);
    let plan = rig.held_item(&member("liaison"), "review plan").await;
    let liaison = rig.as_actor("liaison", 3);
    let opened = committed(
        liaison
            .input(rig.request(Input::open(plan.id.clone())))
            .await,
    );
    let owner = opened.responsibility_id;
    let author = WorkDecisionIdentity::from_authenticated(&person("registry", "author")).unwrap();
    let key = author.owner_key().unwrap();
    let human = WorkActor::host_principal(key.clone()).unwrap();
    let issued =
        chair_grant().with_terms(terms(WorkDecisionAuthority::Person { identity: author }));
    let scope = scope(&["release.cut"]);
    rig.host
        .grant_as(human.party().clone(), &plan.id, scope.clone(), issued);
    let bound = committed(
        liaison
            .input(rig.request(Input::bind_decider(
                owner.clone(),
                opened.responsibility_version,
                WorkOrderDesignation::local(key),
                scope.clone(),
            )))
            .await,
    );
    let propose = |version| {
        rig.request(Input::propose(
            owner.clone(),
            version,
            scope.clone(),
            "Draft?",
        ))
    };
    let question = committed(liaison.input(propose(bound.responsibility_version)).await);
    let service = rig.unbound().bound_to(human.clone());
    let decision = committed(
        service
            .input(rig.request(Input::rule(
                owner.clone(),
                question.responsibility_version,
                question.proposal_id.unwrap(),
                WorkVerdict::Approved,
                "Draft only.",
            )))
            .await,
    );
    let prior = decision.ruling_id.unwrap();
    let replacement = committed(
        liaison
            .input(propose(decision.responsibility_version))
            .await,
    );
    let changed = Input::rule(
        owner.clone(),
        replacement.responsibility_version,
        replacement.proposal_id.unwrap(),
        WorkVerdict::Approved,
        "Send it.",
    )
    .superseding(prior.clone());
    assert_eq!(
        refusal(liaison.input(rig.request(changed.clone())).await),
        WorkRegisterRefusal::NotTheDecider
    );
    rig.host.revoke_grants();
    rig.host.grant(human.party().clone(), &plan.id, scope);
    assert_eq!(
        refusal(service.input(rig.request(changed)).await),
        WorkRegisterRefusal::AuthorityNotLive
    );
    let read = service.readback(&owner).await.unwrap();
    assert_eq!(read.operative[0].ruling.id, prior);
    let agent = actor("chair", 5).record();
    assert!(!chair_grant().covers_prior(&agent, &read.operative[0].ruling));
}

#[tokio::test]
async fn a_provisional_convention_lapses_at_review_without_rewriting_history() {
    let mut rig = Rig::on(StoreKind::Memory);
    let clock = Arc::new(MemoryWorkGraphStore::new());
    rig.register = Arc::new(MemoryWorkRegisterStore::beside(clock.clone()));
    rig.graph = clock.clone();
    let plan = rig.held_item(&member("liaison"), "convention").await;
    let liaison = rig.as_actor("liaison", 3);
    let opened = committed(
        liaison
            .input(rig.request(Input::open(plan.id.clone())))
            .await,
    );
    let owner = opened.responsibility_id;
    let mut rule = terms(WorkDecisionAuthority::AgentConvention);
    let review = Utc::now() + Duration::hours(1);
    rule.review_at = Some(review);
    rule.expires_at = Some(review + Duration::days(1));
    let scope = scope(&["release.cut"]);
    rig.host.grant_as(
        party("chair", 5),
        &plan.id,
        scope.clone(),
        chair_grant().with_terms(rule),
    );
    let bound = committed(
        liaison
            .input(rig.request(Input::bind_decider(
                owner.clone(),
                opened.responsibility_version,
                crate::register_rows::to("chair"),
                scope.clone(),
            )))
            .await,
    );
    let question = committed(
        liaison
            .input(rig.request(Input::propose(
                owner.clone(),
                bound.responsibility_version,
                scope,
                "Keep drafts local?",
            )))
            .await,
    );
    let chair = rig.as_actor("chair", 5);
    let decision = committed(
        chair
            .input(rig.request(Input::rule(
                owner.clone(),
                question.responsibility_version,
                question.proposal_id.unwrap(),
                WorkVerdict::Approved,
                "Draft only.",
            )))
            .await,
    );
    let prior = decision.ruling_id.unwrap();
    let active = liaison.readback(&owner).await.unwrap();
    assert_eq!(active.operative.len(), 1);
    assert!(active.operative[0].ruling.expired_at(review));
    clock.advance_time(Duration::hours(2));
    // Discovery sees the stored state. Only the actor-bound readback
    // below applies the effective deadline at the register's clock.
    assert_eq!(
        rig.register
            .operative_candidate_page(&plan.realm_id, &plan.namespace, None, 1)
            .await
            .unwrap(),
        std::slice::from_ref(&owner)
    );
    let read = liaison.readback(&owner).await.unwrap();
    assert!(read.operative.is_empty());
    assert_eq!(read.lapsed, active.operative);
    assert!(!active.decision_trace_by_id(&prior).unwrap().lapsed);
    let trace = read.decision_trace_by_id(&prior).unwrap();
    assert!(trace.lapsed);
    assert_eq!(serde_json::to_value(trace).unwrap()["lapsed"], true);
    assert_eq!(read.ruling_by_id(&prior), active.ruling_by_id(&prior));
}
