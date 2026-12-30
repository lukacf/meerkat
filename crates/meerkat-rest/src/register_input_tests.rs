//! One HTTP listener. Only requests authenticated by the test host have
//! the participant binding, even when a connection is reused.

use super::{AppState, authorize_work_register_input, router};
use axum::{
    extract::Request,
    http::StatusCode,
    middleware::{Next, from_fn},
};
use meerkat::{
    WorkDecisionGrantAnswer, WorkDecisionScope, WorkItemId, WorkOrderHoldAnswer, WorkOrderParty,
    WorkOwnerKey, WorkRegisterHostAnswer, WorkRegisterHostFacts, WorkRegisterSeatAnswer,
    WorkRegisterService, WorkSuccessionAnswer, WorkSuccessionUseAnswer,
};
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};

#[derive(Default)]
enum Login {
    #[default]
    Expired,
    Current,
}

#[derive(Default)]
struct Host {
    // Keep the login locked across the write to prevent revocation races.
    login: Mutex<Login>,
}

#[async_trait::async_trait]
impl WorkRegisterHostFacts for Host {
    async fn member_seat(&self, _: &WorkOwnerKey) -> WorkRegisterSeatAnswer {
        WorkRegisterSeatAnswer::NotSeated
    }

    async fn decision_grant(
        &self,
        _: &WorkOrderParty,
        _: &WorkItemId,
        _: &WorkDecisionScope,
    ) -> WorkDecisionGrantAnswer {
        WorkDecisionGrantAnswer::NotGranted
    }

    async fn succession(
        &self,
        _: &WorkItemId,
        _: &WorkOrderParty,
        _: &WorkOrderParty,
    ) -> WorkSuccessionAnswer {
        WorkSuccessionAnswer::DoesNotSucceed
    }

    async fn use_succession(
        &self,
        _: &WorkItemId,
        _: &WorkOrderParty,
        _: &WorkOrderParty,
        _: u64,
    ) -> WorkSuccessionUseAnswer {
        WorkSuccessionUseAnswer::NotServed
    }

    fn commit_while_current(
        &self,
        answers: &[WorkRegisterHostAnswer],
        commit: &mut dyn FnMut(),
    ) -> WorkOrderHoldAnswer {
        assert!(answers.is_empty(), "this host grants no seats or decisions");
        let login = self.login.lock().unwrap();
        if matches!(*login, Login::Expired) {
            return WorkOrderHoldAnswer::NotCurrent;
        }
        commit();
        WorkOrderHoldAnswer::Held
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn register_input_rest_requires_per_request_authority_and_a_current_commit_fence() {
    let temp = tempfile::tempdir().unwrap();
    let state = AppState::load_from(temp.path().to_path_buf())
        .await
        .unwrap();
    let store = Arc::new(meerkat::MemoryWorkGraphStore::new());
    let graph = meerkat::WorkGraphService::with_scope(
        store.clone(),
        "realm-a",
        meerkat::WorkNamespace::default(),
    );
    let item = graph
        .create(meerkat::CreateWorkItemRequest {
            title: "Release notes".into(),
            ..Default::default()
        })
        .await
        .unwrap();
    let key = WorkOwnerKey::principal("editor").unwrap();
    let work = graph
        .claim(meerkat::ClaimWorkItemRequest {
            id: item.id,
            realm_id: None,
            namespace: None,
            expected_revision: item.revision,
            owner: meerkat::WorkOwner::new(key.clone()),
            lease_seconds: None,
            lease_expires_at: None,
        })
        .await
        .unwrap()
        .id;
    let host = Arc::new(Host::default());
    let service = WorkRegisterService::new(
        graph,
        Arc::new(meerkat::MemoryWorkRegisterStore::beside(store)),
    )
    .bound_to(meerkat::WorkActor::host_principal(key).unwrap())
    .with_host_facts(host.clone());

    // Even a server-wide service with a bound actor grants no writes.
    let app = router(state)
        .layer(axum::Extension(service.clone()))
        .layer(from_fn(move |mut request: Request, next: Next| {
            if request
                .headers()
                .get("authorization")
                .is_some_and(|v| v == "Bearer test-writer")
            {
                authorize_work_register_input(&mut request, service.clone());
            }
            async move { next.run(request).await }
        }));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!(
        "http://{}/workgraph/register/input",
        listener.local_addr().unwrap()
    );
    let task = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    let call = async |writer: bool, params: &Value, status: StatusCode| {
        let request = client.post(&url).json(params);
        let request = if writer {
            request.bearer_auth("test-writer")
        } else {
            request
        };
        let response = request.send().await.unwrap();
        let actual = response.status();
        let body: Value = response.json().await.unwrap();
        assert_eq!(actual, status, "{body}");
        body
    };
    let open = json!({"input_key":"first", "input":{"step":"open", "work_id":work}});
    assert_eq!(
        call(false, &open, StatusCode::FORBIDDEN).await["code"],
        "actor_required"
    );
    assert_eq!(
        call(true, &open, StatusCode::FORBIDDEN).await["code"],
        "authority_not_live"
    );
    *host.login.lock().unwrap() = Login::Current;
    let mut spoof = open.clone();
    spoof["actor"] = json!("another-editor");
    call(true, &spoof, StatusCode::BAD_REQUEST).await;
    let first = call(true, &open, StatusCode::OK).await;
    assert_eq!(first["outcome"], "committed");
    assert_eq!(
        call(false, &open, StatusCode::FORBIDDEN).await["code"],
        "actor_required"
    );
    let replay = call(true, &open, StatusCode::OK).await;
    assert_eq!(replay["outcome"], "replayed");
    assert_eq!(first["receipt"], replay["receipt"]);
    let mut propose = json!({"input_key":"second", "input":{
        "step":"propose", "responsibility_id": first["receipt"]["responsibility_id"],
        "expected_version": 123, "scope":["release.cut"], "question":"Publish?"
    }});
    let stale = call(true, &propose, StatusCode::CONFLICT).await;
    assert_eq!(stale["code"], "stale_register_version");
    assert_eq!(
        stale["details"]["work_register_refusal"]["current"],
        first["receipt"]["responsibility_version"]
    );
    propose["input"]["expected_version"] = first["receipt"]["responsibility_version"].clone();
    assert_eq!(
        call(true, &propose, StatusCode::OK).await["outcome"],
        "committed"
    );
    task.abort();
}
