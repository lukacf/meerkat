//! Exercise the same typed declarations and commit path as the gateway.
//! Task-local input keeps tests independent of the process environment.

use super::*;
use meerkat::{
    ClaimWorkItemRequest, CreateWorkItemRequest, MemoryWorkGraphStore, MemoryWorkRegisterStore,
    WorkActor, WorkAdmissionKey, WorkGraphService, WorkMemberSeat, WorkOwner, WorkRegisterError,
    WorkRegisterInput, WorkRegisterOutcome, WorkRegisterRefusal, WorkRegisterRequest,
    WorkRegisterService,
};
use serde_json::json;
use std::sync::atomic::{AtomicBool, Ordering};

const ISSUER: &str = "https://login.example";
type TestResult = Result<(), Box<dyn std::error::Error>>;

fn declaration(work: &str) -> serde_json::Value {
    json!({
        "mob_id": "team", "work_id": work, "issuer": ISSUER, "subject": "subject-7",
        "scope": ["release"], "reference": "release-1", "duration": "standing"
    })
}

#[test]
fn reject_the_entire_record_on_invalid_or_ambiguous_grants() {
    let valid = declaration("work");
    assert!(parse_declarations("[]").is_some());
    assert!(parse_declarations("not json").is_none());
    assert!(parse_declarations(&json!([valid, valid]).to_string()).is_none());
    let mut overlap = valid.clone();
    overlap["reference"] = json!("also-release");
    assert!(parse_declarations(&json!([valid, overlap]).to_string()).is_none());
    for (field, value) in [
        ("duration", json!("unspecified")),
        ("issuer", json!("")),
        ("subject", json!(" subject-7")),
        ("work_id", json!("work ")),
        ("scope", json!([])),
        ("scope", json!(["release", "budget"])),
        ("authority", json!("admin")),
        ("review_at", json!("soon")),
    ] {
        let mut invalid = declaration("other");
        invalid["reference"] = json!("other");
        invalid[field] = value;
        assert!(
            parse_declarations(&json!([valid, invalid]).to_string()).is_none(),
            "{field}"
        );
    }
}

/// A member host that cannot read its roster. None of its unknown answers
/// may turn into an affirmative Console grant or a known absent seat.
struct Members;

#[async_trait::async_trait]
impl WorkRegisterHostFacts for Members {
    async fn member_seat(&self, _: &WorkOwnerKey) -> WorkRegisterSeatAnswer {
        WorkRegisterSeatAnswer::NotKnown
    }

    async fn decision_grant(
        &self,
        _: &WorkOrderParty,
        _: &WorkItemId,
        _: &WorkDecisionScope,
    ) -> WorkDecisionGrantAnswer {
        WorkDecisionGrantAnswer::NotKnown
    }

    async fn succession(
        &self,
        _: &WorkItemId,
        _: &WorkOrderParty,
        _: &WorkOrderParty,
    ) -> WorkSuccessionAnswer {
        WorkSuccessionAnswer::NotKnown
    }

    async fn use_succession(
        &self,
        _: &WorkItemId,
        _: &WorkOrderParty,
        _: &WorkOrderParty,
        _: u64,
    ) -> WorkSuccessionUseAnswer {
        WorkSuccessionUseAnswer::NotKnown
    }

    fn commit_while_current(
        &self,
        _: &[WorkRegisterHostAnswer],
        _: &mut dyn FnMut(),
    ) -> WorkOrderHoldAnswer {
        WorkOrderHoldAnswer::CouldNotHold
    }
}

#[tokio::test]
async fn an_empty_unreadable_or_expired_record_cannot_authorize_a_write() -> TestResult {
    let human = AuthenticatedConsoleHuman::for_test(ISSUER, "subject-7");
    let identity = WorkDecisionIdentity::from_authenticated(&human.principal()?)?;
    let party = WorkOrderParty::local(identity.owner_key()?)?;
    let scope = serde_json::from_value(json!(["release"]))?;
    let work = WorkItemId::new("work")?;
    let mut expired = declaration("work");
    expired["expires_at"] = json!("2000-01-01T00:00:00Z");
    for (config, answer) in [
        (String::from("[]"), WorkDecisionGrantAnswer::NotGranted),
        (String::from("malformed"), WorkDecisionGrantAnswer::NotKnown),
        (
            json!([expired]).to_string(),
            WorkDecisionGrantAnswer::NotGranted,
        ),
    ] {
        with_test_grants(&config, async {
            assert!(!has_grant("team", &human));
            let adapter = facts(
                Arc::new(Members),
                "team",
                &human,
                Arc::new(|commit| {
                    commit();
                    WorkOrderHoldAnswer::Held
                }),
            );
            assert_eq!(adapter.decision_grant(&party, &work, &scope).await, answer);
            assert!(!adapter.require_for_commit(&party, &work, &scope));
            let mut committed = false;
            assert_eq!(
                adapter.commit_while_current(&[], &mut || committed = true),
                WorkOrderHoldAnswer::NotCurrent
            );
            assert!(!committed);
        })
        .await;
    }
    Ok(())
}

#[tokio::test]
async fn exact_issuer_subject_mob_work_and_scope_with_exclusive_deadlines() -> TestResult {
    let mut row = declaration("work");
    row["decision_subject"] = json!({"kind":"profile", "id":"reviewer"});
    row["scope"] = json!(["release", "budget"]);
    row["duration"] = json!("once");
    row["expires_at"] = json!("2099-02-01T00:00:00Z");
    row["review_at"] = json!("2099-01-01T00:00:00Z");
    let human = AuthenticatedConsoleHuman::for_test(ISSUER, "subject-7");
    with_test_grants(&json!([row]).to_string(), async {
        assert!(has_grant("team", &human));
        assert!(!has_grant("other", &human));
        for other in [
            AuthenticatedConsoleHuman::for_test("https://other.example", "subject-7"),
            AuthenticatedConsoleHuman::for_test(ISSUER, "subject-8"),
        ] {
            assert!(!has_grant("team", &other));
        }
        let grants = PersonGrants::for_human("team", &human).ok_or("missing declarations")?;
        let work = WorkItemId::new("work")?;
        let scope = serde_json::from_value(json!(["release"]))?;
        let deadline: DateTime<Utc> = "2099-01-01T00:00:00Z".parse()?;
        let before = deadline - chrono::Duration::seconds(1);
        let grant = grants
            .covering(&grants.party, &work, &scope, before)
            .ok_or("no grant")?;
        let terms = grant.terms().ok_or("no terms")?;
        assert_eq!(terms.duration, WorkDecisionDuration::Once);
        assert_eq!(terms.subject.to_string(), "profile:reviewer");
        assert_eq!(
            terms.authority,
            WorkDecisionAuthority::Person {
                identity: WorkDecisionIdentity::from_authenticated(&human.principal()?)?
            }
        );
        assert!(
            grants
                .covering(&grants.party, &work, &scope, deadline)
                .is_none()
        );
        let adapter = facts(
            Arc::new(Members),
            "team",
            &human,
            Arc::new(|_| WorkOrderHoldAnswer::NotCurrent),
        );
        assert!(!adapter.holds_requirement(before, false));
        assert!(adapter.require_for_commit(&grants.party, &work, &scope));
        assert!(adapter.require_for_commit(&grants.party, &work, &scope));
        let other_scope = serde_json::from_value(json!(["budget"]))?;
        assert!(!adapter.require_for_commit(&grants.party, &work, &other_scope));
        assert!(adapter.holds_requirement(before, false));
        assert!(!adapter.holds_requirement(deadline, false));
        let label = WorkOrderParty::local(WorkOwnerKey::principal("subject-7")?)?;
        assert_eq!(
            adapter.decision_grant(&label, &work, &scope).await,
            WorkDecisionGrantAnswer::NotGranted
        );
        assert_eq!(
            adapter
                .decision_grant(&grants.party, &WorkItemId::new("other")?, &scope)
                .await,
            WorkDecisionGrantAnswer::NotGranted
        );
        let wider = serde_json::from_value(json!(["release", "extra"]))?;
        assert_eq!(
            adapter.decision_grant(&grants.party, &work, &wider).await,
            WorkDecisionGrantAnswer::NotGranted
        );
        let key = WorkOwnerKey::mob_agent("team", "subject-7")?;
        assert_eq!(
            adapter.member_seat(&key).await,
            WorkRegisterSeatAnswer::NotKnown
        );
        let seat = WorkMemberSeat::new(meerkat_core::service::MobIncarnationId::mint(), 7);
        let member = WorkOrderParty::mob_member(key, seat)?;
        assert_eq!(
            adapter.decision_grant(&member, &work, &scope).await,
            WorkDecisionGrantAnswer::NotKnown
        );
        TestResult::Ok(())
    })
    .await
}

#[tokio::test]
async fn console_fence_holds_native_open_and_binding_and_refusals_write_no_keys() -> TestResult {
    let human = AuthenticatedConsoleHuman::for_test(ISSUER, "subject-7");
    let owner = WorkDecisionIdentity::from_authenticated(&human.principal()?)?.owner_key()?;
    let actor = WorkActor::host_principal(owner.clone())?;
    let store = Arc::new(MemoryWorkGraphStore::new());
    let register = Arc::new(MemoryWorkRegisterStore::beside(store.clone()));
    let graph = WorkGraphService::new(store);
    let item = graph
        .create(CreateWorkItemRequest {
            title: "Candidate".into(),
            ..Default::default()
        })
        .await?;
    graph
        .claim(ClaimWorkItemRequest {
            id: item.id.clone(),
            realm_id: None,
            namespace: None,
            expected_revision: item.revision,
            owner: WorkOwner::new(owner),
            lease_seconds: None,
            lease_expires_at: None,
        })
        .await?;
    let allowed = Arc::new(AtomicBool::new(false));
    let current = Arc::clone(&allowed);
    let fence: DecisionFence = Arc::new(move |commit| {
        if !current.load(Ordering::SeqCst) {
            return WorkOrderHoldAnswer::NotCurrent;
        }
        commit();
        WorkOrderHoldAnswer::Held
    });
    let config = json!([declaration(item.id.as_str())]).to_string();
    let adapter = with_test_grants(&config, async {
        facts(Arc::new(Members), "team", &human, fence)
    })
    .await;
    let scope = serde_json::from_value(json!(["release"]))?;
    assert!(adapter.require_for_commit(actor.party(), &item.id, &scope));
    let designation = actor.party().designation();
    let service = WorkRegisterService::new(graph, register)
        .bound_to(actor)
        .with_host_facts(adapter)
        .with_commit_fence();
    let open = WorkRegisterRequest::new(
        WorkAdmissionKey::new("open")?,
        WorkRegisterInput::open(item.id.clone()),
    );
    assert!(matches!(
        service.input(open.clone()).await,
        Err(WorkRegisterError::Refused(
            WorkRegisterRefusal::AuthorityNotLive
        ))
    ));
    allowed.store(true, Ordering::SeqCst);
    let opened = service.input(open).await?;
    assert!(matches!(opened, WorkRegisterOutcome::Committed { .. }));
    let receipt = opened.receipt().ok_or("missing open receipt")?;
    let bind = WorkRegisterRequest::new(
        WorkAdmissionKey::new("bind")?,
        WorkRegisterInput::bind_decider(
            receipt.responsibility_id.clone(),
            receipt.responsibility_version,
            designation,
            scope,
        ),
    );
    allowed.store(false, Ordering::SeqCst);
    assert!(matches!(
        service.input(bind.clone()).await,
        Err(WorkRegisterError::Refused(
            WorkRegisterRefusal::AuthorityNotLive
        ))
    ));
    assert!(
        service
            .readback_for_work(&item.id)
            .await?
            .responsibility
            .decider
            .is_none()
    );
    allowed.store(true, Ordering::SeqCst);
    assert!(matches!(
        service.input(bind).await?,
        WorkRegisterOutcome::Committed { .. }
    ));
    let row = service.readback_for_work(&item.id).await?;
    let binding = row.responsibility.decider.ok_or("missing binding")?;
    assert_eq!(binding.grant.reference.as_str(), "release-1");
    assert_eq!(
        binding
            .grant
            .terms()
            .ok_or("missing terms")?
            .subject
            .to_string(),
        "topic:release"
    );
    Ok(())
}
