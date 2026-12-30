//! Every withdrawal is an ordinary tool call on the service the host bound.
//! Each row starts with a separate approval so the three steps can each
//! exercise the original decider, a stale version and a changed seat.

use super::*;
use crate::register_rows::chair_grant;
use crate::tools::register_surface_rows::call as dispatch;
use crate::{
    WorkDecisionAuthority, WorkDecisionDuration, WorkDecisionSubject, WorkDecisionTerms,
    WorkDecisionTopic,
};

const CASES: [(&str, &str, &str, &str); 3] = [
    ("revoke", "revoked", "revocation", "reason"),
    ("spend", "spent", "spend", "action_id"),
    ("delete", "deleted", "deletion", "reason"),
];

#[test]
fn tools_require_the_exact_ruling_and_the_detail_of_the_selected_step() {
    let tools = work_register_tools_list();
    for (step, _, _, field) in CASES {
        let name = format!("workgraph_register_{step}");
        let tool = tools.iter().find(|tool| tool["name"] == name).unwrap();
        let schema = &tool["inputSchema"];
        assert_eq!(
            schema["required"],
            json!([
                "responsibility_id",
                "expected_version",
                "input_key",
                "ruling_id",
                field
            ])
        );
        assert_eq!(
            members(&schema["properties"]),
            names([
                "responsibility_id",
                "expected_version",
                "input_key",
                "ruling_id",
                field,
                "answer"
            ])
        );
    }
}

async fn approved_once(kind: StoreKind) -> (Seated, Value) {
    let seated = Seated::on(kind).await;
    let grant = chair_grant().with_terms(WorkDecisionTerms {
        authority: WorkDecisionAuthority::DelegatedAgent {
            grant_ends_at: chrono::Utc::now() + chrono::Duration::days(1),
        },
        subject: WorkDecisionSubject::Topic(WorkDecisionTopic::new("release.cut").unwrap()),
        duration: WorkDecisionDuration::Once,
        expires_at: None,
        review_at: None,
    });
    seated.rig.host.revoke_grants();
    seated.rig.host.grant_as(
        party("chair", 5),
        &seated.plan.id,
        scope(&["release.cut", "release.scope"]),
        grant,
    );
    let proposal = committed(
        &seated.rig.as_actor("liaison", 3),
        "workgraph_register_propose",
        json!({
            "responsibility_id": seated.responsibility,
            "expected_version": seated.version,
            "scope": ["release.cut"],
            "question": "Cut build 417?",
            "input_key": "propose-417",
        }),
    )
    .await;
    let receipt = committed(
        &seated.rig.as_actor("chair", 5),
        "workgraph_register_rule",
        json!({
            "responsibility_id": seated.responsibility,
            "expected_version": proposal["responsibility_version"],
            "proposal_id": proposal["proposal_id"],
            "verdict": "approved",
            "statement": "Cut build 417 once.",
            "input_key": "approve-417",
        }),
    )
    .await;
    (seated, receipt)
}

async fn members_withdraw_only_their_own_rulings_with_live_authority(kind: StoreKind) {
    for (step, state, history, field) in CASES {
        let (seated, receipt) = approved_once(kind).await;
        let name = format!("workgraph_register_{step}");
        let chair = seated.rig.as_actor("chair", 5);
        let reviewer = seated.rig.as_actor("reviewer", 1);
        let version = receipt["responsibility_version"].as_u64().unwrap();
        let args = json!({
            "responsibility_id": seated.responsibility,
            "expected_version": version,
            "ruling_id": receipt["ruling_id"],
            (field): if step == "spend" { "cut-417" } else { "Build 417 cancelled" },
            "input_key": "manage-417",
            "answer": "full",
        });
        let steps = seated.rig.steps().await;
        for (key, value) in [
            ("actor", json!(actor("chair", 5).record())),
            ("grant", json!(chair_grant())),
            ("answer", json!("unknown")),
            (field, Value::Null),
            (field, json!(" ")),
        ] {
            let mut bad = args.clone();
            bad[key] = value;
            invalid(call(&chair, &name, bad).await);
        }
        invalid(
            call(
                &chair,
                &name,
                json!([
                    seated.responsibility,
                    version,
                    receipt["ruling_id"],
                    args[field],
                    "manage-417",
                ]),
            )
            .await,
        );
        assert_eq!(
            refused(call(&reviewer, &name, args.clone()).await),
            WorkRegisterRefusal::NotTheDecider
        );
        let mut stale = args.clone();
        stale["expected_version"] = json!(version - 1);
        assert_eq!(
            refused(call(&chair, &name, stale).await),
            WorkRegisterRefusal::StaleRegisterVersion {
                expected: version - 1,
                current: version,
            }
        );
        seated.rig.host.before_hold(|host| host.unseat("chair"));
        assert_eq!(
            refused(call(&chair, &name, args.clone()).await),
            WorkRegisterRefusal::AuthorityNotLive
        );
        assert_eq!(seated.rig.steps().await, steps);
        seated.rig.host.seat("chair", 5);
        let surface =
            crate::WorkGraphToolSurface::new(seated.rig.graph()).with_register_tools(chair.clone());
        let result = dispatch(&surface, &name, args.clone()).await.unwrap();
        assert_eq!(result["outcome"], "committed");
        assert_eq!(result["receipt"]["step"], step);
        assert_eq!(result["receipt"]["ruling_id"], receipt["ruling_id"]);
        assert!(result["readback"].get("operative").is_none());
        let ruling = &result["readback"][state][0]["ruling"];
        assert_eq!(ruling["state"], state);
        assert_eq!(ruling[history][field], args[field]);
        assert_eq!(ruling[history]["actor"], json!(actor("chair", 5).record()));

        let mut retry = args.clone();
        retry.as_object_mut().unwrap().remove("answer");
        assert_eq!(
            call(&chair, &name, retry).await.unwrap(),
            json!({"outcome": "replayed", "receipt": result["receipt"]})
        );
        let mut changed = args;
        changed[field] = json!("different");
        assert_eq!(
            call(&chair, &name, changed).await.unwrap()["outcome"],
            "conflict"
        );
        assert_eq!(seated.rig.steps().await, steps + 1);
    }
}

#[tokio::test]
async fn memory_member_withdrawals() {
    members_withdraw_only_their_own_rulings_with_live_authority(StoreKind::Memory).await;
}

#[cfg(not(target_arch = "wasm32"))]
#[tokio::test]
async fn sqlite_member_withdrawals() {
    members_withdraw_only_their_own_rulings_with_live_authority(StoreKind::Sqlite).await;
}
