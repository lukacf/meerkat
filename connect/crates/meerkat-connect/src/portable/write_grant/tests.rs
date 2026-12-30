use super::*;
use crate::portable::PortableTeam;
use meerkat_runtime::tool_grant::{ToolGrantClock, ToolGrantClockError, ToolGrantRequest};
use serde_json::{Value, json};

#[test]
fn only_the_declared_writer_has_a_dormant_gate_and_no_session_write() {
    let mut doc: Value = serde_json::from_slice(include_bytes!(
        "../../../tests/fixtures/portable/studio.json"
    ))
    .unwrap();
    doc["schema_version"] = json!(3);
    doc["requirements"]["needs"] = json!([]);
    doc["requirements"]["may_request"][0]["operation"] = json!("issues.create");
    let team = PortableTeam::parse("daily-arcade", &serde_json::to_vec(&doc).unwrap()).unwrap();
    let prepared = team.prepare_meta(None).unwrap();
    let requests = &prepared.write_requests;
    let request = &requests[0];
    let server = public_server(request);
    for (name, profile) in &prepared.definition.profiles {
        let tools = &profile.as_inline().unwrap().tools;
        assert!(tools.read_only && tools.mcp_servers.is_empty());
        assert_eq!(
            tools.grant_gated.mcp_servers.contains(&server),
            name.as_str() == "producer"
        );
        if name.as_str() == "producer" {
            assert!(tools.deny.iter().any(|s| s == REQUEST_TOOL_GRANT_TOOL));
        }
    }
    let mut route = WriteDestination {
        project: Id::new("daily-arcade").unwrap(),
        member: request.member.clone(),
        operation: request.operation.clone(),
        resource: request.resource.clone(),
        purpose: request.purpose.clone(),
        server: Id::new(server).unwrap(),
        tool: alias(request),
        raw_operation: Id::new("createIssue").unwrap(),
        url: "https://example.org/mcp".into(),
        account: None,
    };
    assert!(declared("daily-arcade", &route, requests));
    assert!(!declared("another", &route, requests));
    assert!(!declared("daily-arcade", &route, &[]));
    for key in [
        "member",
        "operation",
        "resource",
        "purpose",
        "server",
        "tool",
    ] {
        let mut value = serde_json::to_value(&route).unwrap();
        value[key] = json!("changed");
        let changed = serde_json::from_value(value).unwrap();
        assert!(!declared("daily-arcade", &changed, requests), "{key}");
    }
    route.tool = "connect_write_other".into();
    assert!(!declared("daily-arcade", &route, requests));
    route.tool = alias(request);
    route.account = Some("account".into());
    assert!(!declared("daily-arcade", &route, requests));
}

const SERVER: &str = "account";
const ALIAS: &str = "connect_write_example";
fn call() -> ToolGrantCall<'static> {
    ToolGrantCall {
        name: ALIAS,
        server: Some(SERVER),
        call_id: "reviewed",
        run_id: None,
    }
}

async fn issue(owner: &MeerkatMachine, subject: &ToolGrantSubject) -> StoredToolGrant {
    owner
        .grant_tool(
            ToolGrantRequest {
                subject: subject.clone(),
                target: target(SERVER, ALIAS),
                issuer: ToolGrantIssuer::Operator {
                    caller: None,
                    decision_ref: None,
                },
                reason: None,
                window: ToolGrantWindow::For(Duration::from_secs(10)),
                run_scope: None,
            },
            None,
        )
        .await
        .unwrap()
}

#[tokio::test]
async fn exact_core_grant_is_spent_once_even_with_another_covering_grant() {
    let owner = MeerkatMachine::ephemeral();
    let session = SessionId::new();
    let subject = ToolGrantSubject::session(session.clone());
    let row = issue(&owner, &subject).await;
    let other = issue(&owner, &subject).await;
    let (a, b) = tokio::join!(
        spend(&owner, &session, &subject, &row, call(), true),
        spend(&owner, &session, &subject, &row, call(), true)
    );
    assert_ne!(a.is_ok(), b.is_ok());
    assert!(
        spend(&owner, &session, &subject, &row, call(), true)
            .await
            .is_err()
    );
    assert_eq!(
        owner.tool_grant(&row.record.grant_id).await.unwrap().status,
        ToolGrantStatus::Revoked
    );
    assert_eq!(
        owner
            .tool_grant(&other.record.grant_id)
            .await
            .unwrap()
            .status,
        ToolGrantStatus::Active
    );
    let wrong = ToolGrantCall {
        name: "read",
        ..call()
    };
    assert!(
        spend(&owner, &session, &subject, &other, wrong, true)
            .await
            .is_err()
    );
}

#[tokio::test]
async fn expiry_at_the_claim_or_a_stale_member_refuses_dispatch() {
    struct Clock(u64);
    impl ToolGrantClock for Clock {
        fn now_ms(&self) -> Result<u64, ToolGrantClockError> {
            Ok(self.0)
        }
    }
    let owner = MeerkatMachine::ephemeral();
    let session = SessionId::new();
    let subject = ToolGrantSubject::session(session.clone());
    owner.set_tool_grant_clock(Arc::new(Clock(100)));
    let stale = issue(&owner, &subject).await;
    assert!(
        spend(&owner, &session, &subject, &stale, call(), false)
            .await
            .is_err()
    );
    let expired = issue(&owner, &subject).await;
    owner.set_tool_grant_clock(Arc::new(Clock(expired.expires_at_ms)));
    // The second grant can admit the call, but cannot replace the expired row.
    let _other = issue(&owner, &subject).await;
    assert!(
        spend(&owner, &session, &subject, &expired, call(), true)
            .await
            .is_err()
    );
    assert_eq!(
        owner
            .tool_grant(&expired.record.grant_id)
            .await
            .unwrap()
            .status,
        ToolGrantStatus::Expired
    );
}
