//! Real Console sender, durable replay and actual structured user input.
use super::*;

const CAPTION: &str = "Summarize only this revision";

async fn committed_pins(runtime: &UnifiedRuntime, target: &str, expected: &Value) {
    let member = runtime
        .mob_handle()
        .get_member(&meerkat_mob::AgentIdentity::from(target))
        .await
        .unwrap()
        .unwrap();
    let session = member.bridge_session_id().unwrap().to_string();
    tokio::time::timeout(WAIT, async {
        loop {
            let rows = runtime
                .mob_runtime()
                .read_session_history(&session, 0, None)
                .await
                .unwrap()
                .messages
                .into_iter()
                .filter_map(|message| match message {
                    Message::User(user) if user.text_content().contains(CAPTION) => Some(user),
                    _ => None,
                })
                .collect::<Vec<_>>();
            if !rows.is_empty() {
                assert_eq!(rows.len(), 1);
                assert_eq!(
                    rows[0].identity.requester,
                    Some(TurnRequester::direct(person(ALICE)))
                );
                assert_eq!(serde_json::to_value(&rows[0].content).unwrap(), *expected);
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("committed typed message with original caption");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn required_files_are_queued_once_with_current_grants_and_never_as_content_bytes() {
    let state = state_dir();
    let mob = mob_id("file-message");
    let mut runtime = boot_file_member(state.path(), &mob).await;
    runtime.set_access_controller(everyone_views_and_sends());
    let app = runtime.build_reference_app_router(decisions(true));
    let alice = person_bearer(ALICE);
    let original = upload_private(&app, &alice).await;
    let file = &original["file"];
    let request = json!({"member":MEMBER,"message":CAPTION,"files":[file],"operation_id":uuid::Uuid::new_v4()});
    for field in ["files", "attachments"] {
        let mut misplaced = json!({"identity":MEMBER,"content":CAPTION,"origin":"console","idempotency_key":uuid::Uuid::new_v4()});
        misplaced[field] = json!([file]);
        let answer = rpc(&app, &alice, "meta/console/send", misplaced.clone()).await;
        assert_eq!(answer["error"]["code"], -32602, "{answer}");
        let (status, _) = json_of(
            app.clone()
                .oneshot(
                    Request::builder()
                        .method("POST")
                        .uri("/console/send")
                        .header(header::CONTENT_TYPE, "application/json")
                        .header(header::AUTHORIZATION, &alice)
                        .body(Body::from(misplaced.to_string()))
                        .unwrap(),
                )
                .await
                .unwrap(),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
    }
    let mut forged = request.clone();
    forged["sender"] = json!(person(ALICE));
    call(&app, &alice, "send", forged, StatusCode::BAD_REQUEST).await;
    let mut malformed = request.clone();
    malformed["files"][0]["filename"] = json!("laundered metadata");
    call(&app, &alice, "send", malformed, StatusCode::BAD_REQUEST).await;
    for values in [json!([]), json!([file, file]), json!(vec![file; 17])] {
        let mut invalid = request.clone();
        invalid["files"] = values;
        call(&app, &alice, "send", invalid, StatusCode::BAD_REQUEST).await;
    }
    call(&app, &alice, "send", request.clone(), StatusCode::FORBIDDEN).await;
    assert!(user_inputs(&app, &alice).await.is_empty());
    let target = call(
        &app,
        &alice,
        "member",
        json!({"member":MEMBER}),
        StatusCode::OK,
    )
    .await;
    let grant = share_read(&app, &alice, file, &target["principal"]).await;
    let mut request = request;
    request["expected_member"] = json!(person(BOB));
    call(&app, &alice, "send", request.clone(), StatusCode::CONFLICT).await;
    request["expected_member"] = target["principal"].clone();
    // The recipient can now read. A second person who knows the pin still cannot send.
    call(
        &app,
        &person_bearer(BOB),
        "send",
        request.clone(),
        StatusCode::FORBIDDEN,
    )
    .await;
    let mut absent = request.clone();
    let mut missing = file.clone();
    missing["revision"] = json!(99);
    absent["files"] = json!([file, missing]);
    call(&app, &alice, "send", absent, StatusCode::FORBIDDEN).await;
    assert!(user_inputs(&app, &alice).await.is_empty());
    let first = call(&app, &alice, "send", request.clone(), StatusCode::OK).await;
    assert!(first["interaction_id"].is_string(), "{first}");
    let expected =
        json!([{"type":"text","text":CAPTION},{"type":"structured","data":{"files":[file]}}]);
    committed_pins(&runtime, MEMBER, &expected).await;
    let replay = call(&app, &alice, "send", request.clone(), StatusCode::OK).await;
    assert_eq!(replay["interaction_id"], first["interaction_id"]);
    let mut changed = request.clone();
    changed["message"] = json!("different action");
    call(&app, &alice, "send", changed, StatusCode::CONFLICT).await;
    let inputs = user_inputs(&app, &alice).await;
    assert_eq!(inputs.len(), 1);
    assert_eq!(inputs[0]["payload"]["content"], expected);
    assert!(!inputs[0].to_string().contains("PRIVATE-DATA"));
    assert!(!inputs[0].to_string().contains("model.blend"));
    let released = shutdown_runtime(&runtime, WAIT).await;
    drop((app, runtime));
    released.wait().await;
    let mut runtime = boot_file_runtime(state.path(), &mob).await;
    runtime.set_access_controller(everyone_views_and_sends());
    let app = runtime.build_reference_app_router(decisions(true));
    let again = call(&app, &alice, "send", request.clone(), StatusCode::OK).await;
    assert_eq!(again["interaction_id"], first["interaction_id"]);
    committed_pins(&runtime, MEMBER, &expected).await;
    call(
        &app,
        &alice,
        "revoke",
        json!({"file":file,"grant_id":grant["grant_id"]}),
        StatusCode::OK,
    )
    .await;
    call(&app, &alice, "send", request.clone(), StatusCode::FORBIDDEN).await;
    let mut fresh = request;
    fresh["operation_id"] = json!(uuid::Uuid::new_v4());
    call(&app, &alice, "send", fresh, StatusCode::FORBIDDEN).await;
    assert_eq!(user_inputs(&app, &alice).await.len(), 1);
    let released = shutdown_runtime(&runtime, WAIT).await;
    drop((app, runtime));
    released.wait().await;
    close_mob_state(state, WAIT).await;
}

async fn upload_private(app: &axum::Router, alice: &str) -> Value {
    let bytes = b"PRIVATE-DATA-DO-NOT-RENDER";
    let upload = call(app, alice, "begin", begin(bytes.len()), StatusCode::OK).await;
    chunk(app, alice, &upload, bytes.to_vec(), StatusCode::OK).await;
    let finalize = json!({
        "upload_id":upload["upload_id"],
        "attempt":upload["attempt"],
        "size_bytes":bytes.len(),
        "sha256":format!("{:x}",Sha256::digest(bytes))
    });
    call(app, alice, "finalize", finalize, StatusCode::OK).await
}

async fn share_read(app: &axum::Router, alice: &str, file: &Value, grantee: &Value) -> Value {
    let grant = json!({
        "file":file, "grantee":grantee,
        "operation_id":uuid::Uuid::new_v4(),
        "rights":["read"],
        "expires_at_ms":chrono::Utc::now().timestamp_millis()+120000
    });
    call(app, alice, "share", grant, StatusCode::OK).await
}

/// A colon-bearing public identity is distinct from the member id that
/// owns its grant. The identity-first lane must check the encoded seat.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn identity_first_message_uses_the_resolved_member_grant() {
    let state = state_dir();
    let identity = "personal:alice";
    let runtime = identity_member(state.path(), identity, true).await;
    let app = runtime.build_reference_app_router(decisions(true));
    let alice = person_bearer(ALICE);
    let original = upload_private(&app, &alice).await;
    let file = &original["file"];
    let target = call(
        &app,
        &alice,
        "member",
        json!({"member":identity}),
        StatusCode::OK,
    )
    .await;
    let principal = &target["principal"];
    let member = principal["id"].as_str().unwrap();
    assert_ne!(identity, member);
    let request = json!({
        "member":identity, "expected_member":principal,
        "message":CAPTION, "files":[file],
        "operation_id":uuid::Uuid::new_v4()
    });
    call(&app, &alice, "send", request.clone(), StatusCode::FORBIDDEN).await;
    share_read(&app, &alice, file, principal).await;
    let first = call(&app, &alice, "send", request.clone(), StatusCode::OK).await;
    assert_eq!(first["identity"], identity);
    let expected =
        json!([{"type":"text","text":CAPTION},{"type":"structured","data":{"files":[file]}}]);
    committed_pins(&runtime, member, &expected).await;
    let replay = call(&app, &alice, "send", request, StatusCode::OK).await;
    assert_eq!(first["interaction_id"], replay["interaction_id"]);
    let released = shutdown_runtime(&runtime, WAIT).await;
    drop((app, runtime));
    released.wait().await;
    close_mob_state(state, WAIT).await;
}

/// A grant alone cannot make an agent able to act on a required file.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn missing_file_consumer_refuses_the_whole_handoff_before_dispatch() {
    let state = state_dir();
    let runtime = boot_with_member(state.path(), &mob_id("plain-agent")).await;
    let app = runtime.build_reference_app_router(decisions(true));
    let alice = person_bearer(ALICE);
    let file = upload_private(&app, &alice).await["file"].clone();
    let target = call(
        &app,
        &alice,
        "member",
        json!({"member":MEMBER}),
        StatusCode::OK,
    )
    .await;
    share_read(&app, &alice, &file, &target["principal"]).await;
    let request = json!({
        "member":MEMBER, "message":CAPTION,
        "files":[file],"operation_id":uuid::Uuid::new_v4()
    });
    let refusal = call(
        &app,
        &alice,
        "send",
        request,
        StatusCode::UNPROCESSABLE_ENTITY,
    )
    .await;
    assert_eq!(refusal["code"], "unsupported");
    assert!(user_inputs(&app, &alice).await.is_empty());
    let released = shutdown_runtime(&runtime, WAIT).await;
    drop((app, runtime));
    released.wait().await;
    close_mob_state(state, WAIT).await;
}

async fn identity_member(state: &Path, identity: &str, comms: bool) -> UnifiedRuntime {
    use meerkat_meta::identity_first::{
        AgentAddressability, AgentIdentity, DurableAgentSpec, MutableRosterProvider,
    };
    let definition = MobDefinition::from_toml(&format!(
        r#"
[mob]
id = "{}"
[profiles.personal]
model = "gpt-5.5"
external_addressable = true
runtime_mode = "turn_driven"
[profiles.personal.tools]
comms = {comms}
rust_bundles = ["shared_files"]
"#,
        mob_id("identity-files")
    ))
    .unwrap();
    let spec = DurableAgentSpec {
        identity: AgentIdentity::parse(identity).unwrap(),
        profile: meerkat_mob::ProfileName::from("personal"),
        addressability: AgentAddressability::Addressable,
        display_name: None,
        labels: Default::default(),
        context: None,
        additional_instructions: Vec::new(),
        initial_message: None,
        runtime_mode_override: Some(meerkat_mob::MobRuntimeMode::TurnDriven),
        backend: None,
        binding: None,
        placement: None,
    };
    let runtime = Box::pin(
        UnifiedRuntimeBuilder::default()
            .definition(definition)
            .persistent_state(state)
            .continuity_from_state_dir(state)
            .await
            .unwrap()
            .roster_provider(Arc::new(MutableRosterProvider::new(vec![spec])))
            .identity_runtime_instance_id("identity-file-message")
            .comms(true)
            .default_llm_client(Arc::new(TestClient::default()))
            .build(),
    )
    .await
    .unwrap();
    assert!(runtime.identity_runtime().is_some());
    runtime
}

/// Core refuses to materialize this profile. Both the first failure and
/// a retry against the broken member must stop before message reservation.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn failed_member_startup_is_actionable_before_dispatch_and_on_retry() {
    let state = state_dir();
    let identity = "personal:alice";
    let runtime = identity_member(state.path(), identity, false).await;
    let app = runtime.build_reference_app_router(decisions(true));
    let alice = person_bearer(ALICE);
    let original = upload_private(&app, &alice).await;
    let file = &original["file"];
    let target = call(
        &app,
        &alice,
        "member",
        json!({"member":identity}),
        StatusCode::OK,
    )
    .await;
    let principal = &target["principal"];
    share_read(&app, &alice, file, principal).await;
    let request = json!({
        "member":identity, "expected_member":principal,
        "message":CAPTION, "files":[file], "operation_id":uuid::Uuid::new_v4()
    });
    for _ in 0..2 {
        let refusal = call(
            &app,
            &alice,
            "send",
            request.clone(),
            StatusCode::UNPROCESSABLE_ENTITY,
        )
        .await;
        assert_eq!(refusal["code"], "unsupported");
        let message = refusal["message"].as_str().unwrap();
        assert!(message.contains("comms = true"));
        assert!(!message.contains("wiring error"));
        assert!(!message.contains(principal["id"].as_str().unwrap()));
    }
    let page = rpc(
        &app,
        &alice,
        "meta/console/query_timeline",
        json!({"identity":identity}),
    )
    .await;
    assert!(
        page["result"]["frames"]
            .as_array()
            .unwrap()
            .iter()
            .all(|frame| frame["kind"] != "user_input")
    );
    let released = shutdown_runtime(&runtime, WAIT).await;
    drop((app, runtime));
    released.wait().await;
    close_mob_state(state, WAIT).await;
}
