//! Exercise the production router, login, durable stores and live roster
//! together. Use the same signed callers and launch as the send routes.
#[path = "files/send.rs"]
mod send;

use super::*;
use sha2::{Digest, Sha256};

async fn boot_file_runtime(state: &Path, mob_id: &str) -> UnifiedRuntime {
    boot_with_tools(state, mob_id, r#"rust_bundles = ["shared_files"]"#).await
}

async fn boot_file_member(state: &Path, mob_id: &str) -> UnifiedRuntime {
    spawn_member(boot_file_runtime(state, mob_id).await).await
}

fn post_file(route: &str, bearer: &str) -> axum::http::request::Builder {
    Request::builder()
        .method("POST")
        .uri(format!("/console/files/v1/{route}"))
        .header(header::AUTHORIZATION, bearer)
}

async fn request(
    app: &axum::Router,
    builder: axum::http::request::Builder,
    body: Value,
) -> axum::response::Response {
    let response = app
        .clone()
        .oneshot(
            builder
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(body.to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(
        response.headers()[header::CACHE_CONTROL],
        "private, no-store"
    );
    response
}

async fn call(
    app: &axum::Router,
    bearer: &str,
    route: &str,
    body: Value,
    expected: StatusCode,
) -> Value {
    let (status, value) = json_of(request(app, post_file(route, bearer), body).await).await;
    assert_eq!(status, expected, "{route}: {value}");
    if !status.is_success() {
        assert!(
            value["code"].is_string() && value["message"].is_string(),
            "{value}"
        );
    }
    value
}

fn chunk_route(upload: &Value) -> String {
    format!(
        "chunks/{}/{}/{}",
        upload["upload_id"].as_str().unwrap(),
        upload["attempt"],
        upload["offset"]
    )
}

async fn chunk(
    app: &axum::Router,
    bearer: &str,
    upload: &Value,
    bytes: Vec<u8>,
    expected: StatusCode,
) -> Value {
    let response = app
        .clone()
        .oneshot(
            post_file(&chunk_route(upload), bearer)
                .header(header::CONTENT_TYPE, "application/octet-stream")
                .body(Body::from(bytes))
                .unwrap(),
        )
        .await
        .unwrap();
    let (status, value) = json_of(response).await;
    assert_eq!(status, expected, "{value}");
    value
}

fn begin(size: usize) -> Value {
    json!({"operation_id":uuid::Uuid::new_v4(),"filename":"model.blend","media_type":"application/octet-stream","size_bytes":size})
}

async fn experience(app: &axum::Router, bearer: &str) -> Value {
    let (status, value) = json_of(
        app.clone()
            .oneshot(
                Request::builder()
                    .uri("/console/experience")
                    .header(header::AUTHORIZATION, bearer)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{value}");
    value["files"].clone()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn login_scope_body_limits_and_read_only() {
    let state = state_dir();
    let mut runtime = boot(state.path(), &mob_id("files-auth")).await;
    runtime.set_access_controller(everyone_views_and_sends());
    let alice = person_bearer(ALICE);
    let open = runtime.build_reference_app_router(decisions(false));
    assert!(experience(&open, &alice).await.is_null());
    call(&open, &alice, "list", json!({}), StatusCode::UNAUTHORIZED).await;
    let app = runtime.build_reference_app_router(decisions(true));
    assert_eq!(
        experience(&app, &alice).await,
        json!({"available":true,"can_manage":true,"can_send":true})
    );
    call(
        &app,
        &service_bearer(),
        "list",
        json!({}),
        StatusCode::UNAUTHORIZED,
    )
    .await;
    let anonymous = Request::builder()
        .method("POST")
        .uri("/console/files/v1/list");
    assert_eq!(
        request(&app, anonymous, json!({})).await.status(),
        StatusCode::UNAUTHORIZED
    );
    let scope = caller_scope(&app, &alice).await;
    for (token, expected) in [
        (&alice, StatusCode::OK),
        (&person_bearer(BOB), StatusCode::CONFLICT),
    ] {
        let scoped = post_file("limits", token)
            .header("X-Meerkat-Expected-Caller-Scope", scope.as_str().unwrap());
        let (status, value) = json_of(request(&app, scoped, json!({})).await).await;
        assert_eq!(status, expected, "{value}");
        if status == StatusCode::CONFLICT {
            assert_eq!(value["code"], "caller_changed");
        }
    }
    for (route, params) in [
        ("list?mob_id=other", json!({})),
        ("list", json!({"owner":person(BOB)})),
        ("list", json!({"op":"limits"})),
        ("limits", json!({"mob_id":"other"})),
        ("not_an_operation", json!({})),
    ] {
        call(&app, &alice, route, params, StatusCode::BAD_REQUEST).await;
    }
    call(
        &app,
        &alice,
        "list",
        json!({"unused":"a".repeat(65536)}),
        StatusCode::PAYLOAD_TOO_LARGE,
    )
    .await;
    let mut policy = decisions(true);
    policy.console.read_only = true;
    let read_only = runtime.build_reference_app_router(policy);
    assert_eq!(
        experience(&read_only, &alice).await,
        json!({"available":true,"can_manage":false,"can_send":false})
    );
    call(&read_only, &alice, "list", json!({}), StatusCode::OK).await;
    assert_eq!(
        call(&read_only, &alice, "begin", begin(1), StatusCode::FORBIDDEN).await["code"],
        "read_only"
    );
    let upload = call(&app, &alice, "begin", begin(1), StatusCode::OK).await;
    // A valid upload cannot be addressed to another mob. The successful
    // write at the original offset below proves the refusal consumed no bytes.
    let other = format!("{}?mob_id=other", chunk_route(&upload));
    let response = app
        .clone()
        .oneshot(
            post_file(&other, &alice)
                .header(header::CONTENT_TYPE, "application/octet-stream")
                .body(Body::from(vec![2_u8]))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    chunk(&read_only, &alice, &upload, vec![0], StatusCode::FORBIDDEN).await;
    chunk(&app, &alice, &upload, vec![1], StatusCode::OK).await;
    let attempt = |u: &Value| json!({"upload_id":u["upload_id"],"attempt":u["attempt"]});
    let retry = call(&app, &alice, "restart", attempt(&upload), StatusCode::OK).await;
    assert_eq!(retry["offset"], 0);
    assert_ne!(retry["attempt"], upload["attempt"]);
    chunk(&app, &alice, &upload, vec![0], StatusCode::CONFLICT).await;
    call(&app, &alice, "cancel", attempt(&retry), StatusCode::OK).await;
    let status = call(
        &app,
        &alice,
        "status",
        json!({"upload_id":upload["upload_id"]}),
        StatusCode::OK,
    )
    .await;
    assert_eq!(status["status"], "cancelled");
    let usage = call(&app, &alice, "usage", json!({}), StatusCode::OK).await;
    assert_eq!(usage["pending_bytes"], 0);
    assert_eq!(usage["logical_bytes"], 0);
    let released = shutdown_runtime(&runtime, WAIT).await;
    drop((app, open, read_only, runtime));
    released.wait().await;
    close_mob_state(state, WAIT).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn binary_transfer_restart_and_roster_sharing() {
    let state = state_dir();
    let mob = mob_id("files-binary");
    let runtime = boot_with_member(state.path(), &mob).await;
    let app = runtime.build_reference_app_router(decisions(true));
    let alice = person_bearer(ALICE);
    let bob = person_bearer(BOB);
    let limits = call(&app, &alice, "limits", json!({}), StatusCode::OK).await;
    let max = limits["max_chunk_bytes"].as_u64().unwrap() as usize;
    let first = vec![0xff; max];
    let last = [0_u8, 1, 2, 3];
    let size = first.len() + last.len();
    let upload = call(&app, &alice, "begin", begin(size), StatusCode::OK).await;
    let refusal = chunk(
        &app,
        &alice,
        &upload,
        vec![0; max + 1],
        StatusCode::PAYLOAD_TOO_LARGE,
    )
    .await;
    assert_eq!(refusal["code"], "too_large");
    chunk(&app, &bob, &upload, vec![0], StatusCode::NOT_FOUND).await;
    let next = chunk(&app, &alice, &upload, first.clone(), StatusCode::OK).await;
    assert_eq!(next["offset"], max);
    assert_eq!(
        call(&app, &alice, "list", json!({}), StatusCode::OK).await["files"],
        json!([])
    );
    let released = shutdown_runtime(&runtime, WAIT).await;
    drop((app, runtime));
    released.wait().await;
    let mut runtime = boot(state.path(), &mob).await;
    let audience = everyone_views_and_sends();
    runtime.set_access_controller(audience.clone());
    let app = runtime.build_reference_app_router(decisions(true));
    let status = call(
        &app,
        &alice,
        "status",
        json!({"upload_id":upload["upload_id"]}),
        StatusCode::OK,
    )
    .await;
    assert_eq!(status["upload"], next);
    chunk(&app, &alice, &next, last.to_vec(), StatusCode::OK).await;
    let digest = format!(
        "{:x}",
        Sha256::new()
            .chain_update(first)
            .chain_update(last)
            .finalize()
    );
    let finalize = json!({"upload_id":upload["upload_id"],"attempt":upload["attempt"],"size_bytes":size,"sha256":digest});
    let version = call(&app, &alice, "finalize", finalize.clone(), StatusCode::OK).await;
    assert_eq!(
        version,
        call(&app, &alice, "finalize", finalize, StatusCode::OK).await
    );
    assert_eq!(version["owner"], json!(person(ALICE)));
    assert_eq!(version["sha256"], digest);
    let file = &version["file"];
    assert_eq!(
        call(&app, &bob, "list", json!({}), StatusCode::OK).await["files"],
        json!([])
    );
    call(
        &app,
        &bob,
        "stat",
        json!({"file":file}),
        StatusCode::NOT_FOUND,
    )
    .await;
    let range = json!({"file":file,"offset":max-1,"length":5});
    call(&app, &bob, "range", range.clone(), StatusCode::NOT_FOUND).await;
    let bytes = request(&app, post_file("range", &alice), range).await;
    assert_eq!(bytes.status(), StatusCode::OK);
    assert_eq!(
        bytes.headers()[header::CONTENT_TYPE],
        "application/octet-stream"
    );
    assert_eq!(
        to_bytes(bytes.into_body(), 5).await.unwrap().as_ref(),
        &[0xff, 0, 1, 2, 3]
    );
    let mut downloaded = Sha256::new();
    for (offset, length) in [(0, max), (max, last.len())] {
        let response = request(
            &app,
            post_file("range", &alice),
            json!({"file":file,"offset":offset,"length":length}),
        )
        .await;
        assert_eq!(response.status(), StatusCode::OK);
        let bytes = to_bytes(response.into_body(), length).await.unwrap();
        assert_eq!(bytes.len(), length);
        downloaded.update(bytes);
    }
    assert_eq!(format!("{:x}", downloaded.finalize()), digest);
    call(
        &app,
        &alice,
        "range",
        json!({"file":file,"offset":size,"length":1}),
        StatusCode::RANGE_NOT_SATISFIABLE,
    )
    .await;
    call(
        &app,
        &alice,
        "member",
        json!({"member":"missing"}),
        StatusCode::NOT_FOUND,
    )
    .await;
    let target = call(
        &app,
        &alice,
        "member",
        json!({"member":MEMBER}),
        StatusCode::OK,
    )
    .await;
    let share = |who: Value| json!({"file":file,"grantee":who,"operation_id":uuid::Uuid::new_v4(),"rights":["read"],"expires_at_ms":chrono::Utc::now().timestamp_millis()+60000});
    call(
        &app,
        &alice,
        "share",
        share(json!(person(BOB))),
        StatusCode::FORBIDDEN,
    )
    .await;
    // Removing either permission after lookup invalidates a cached target.
    for action in ["agent.view", "agent.send"] {
        audience
            .upsert_rule(AccessRule {
                id: "restrict".into(),
                effect: meerkat_meta::AccessEffect::Deny,
                actions: vec![action.into()],
                agents: vec![MEMBER.into()],
                ..AccessRule::default()
            })
            .unwrap();
        call(
            &app,
            &alice,
            "member",
            json!({"member":MEMBER}),
            StatusCode::NOT_FOUND,
        )
        .await;
        call(
            &app,
            &alice,
            "share",
            share(target["principal"].clone()),
            StatusCode::NOT_FOUND,
        )
        .await;
        audience.delete_rule("restrict").unwrap();
    }
    assert_eq!(
        call(&app, &alice, "grants", json!({"file":file}), StatusCode::OK).await["grants"],
        json!([])
    );
    let grant = call(
        &app,
        &alice,
        "share",
        share(target["principal"].clone()),
        StatusCode::OK,
    )
    .await;
    assert_eq!(grant["grantee"], target["principal"]);
    call(
        &app,
        &alice,
        "revoke",
        json!({"file":file,"grant_id":grant["grant_id"]}),
        StatusCode::OK,
    )
    .await;
    check_new_version(&app, &alice, file).await;
    call(&app, &alice, "delete", json!({"file":file}), StatusCode::OK).await;
    call(
        &app,
        &alice,
        "stat",
        json!({"file":file}),
        StatusCode::NOT_FOUND,
    )
    .await;
    let released = shutdown_runtime(&runtime, WAIT).await;
    drop((app, runtime));
    released.wait().await;
    close_mob_state(state, WAIT).await;
}

async fn check_new_version(app: &axum::Router, alice: &str, file: &Value) {
    let mut intent = begin(3);
    intent["expected_head"] = file.clone();
    let bytes = [41_u8, 42, 43];
    let version = upload_small(app, alice, "begin", intent, &bytes).await;
    let latest = &version["file"];
    assert_eq!(latest["artifact_id"], file["artifact_id"]);
    assert_eq!(latest["revision"], 2);
    let versions = call(app, alice, "versions", json!({"file":file}), StatusCode::OK).await;
    assert_eq!(versions["files"].as_array().unwrap().len(), 2);
    let committed = call(app, alice, "stat", json!({"file":latest}), StatusCode::OK).await;
    assert_eq!(committed["size_bytes"], 3);
    for (pin, expected) in [(file, [0xff, 0xff, 0xff]), (latest, bytes)] {
        let response = request(
            app,
            post_file("range", alice),
            json!({"file":pin,"offset":0,"length":3}),
        )
        .await;
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(
            to_bytes(response.into_body(), 3).await.unwrap().as_ref(),
            &expected
        );
    }
    let mut result = begin(2);
    result["filename"] = json!("report.bin");
    result["sources"] = json!([file]);
    let derived = upload_small(app, alice, "begin_result", result, &[11, 12]).await;
    assert_eq!(derived["sources"], json!([file]));
    assert_ne!(derived["file"]["artifact_id"], file["artifact_id"]);
    call(
        app,
        alice,
        "delete",
        json!({"file":derived["file"]}),
        StatusCode::OK,
    )
    .await;
    call(app, alice, "delete", json!({"file":latest}), StatusCode::OK).await;
}

async fn upload_small(
    app: &axum::Router,
    alice: &str,
    route: &str,
    intent: Value,
    bytes: &[u8],
) -> Value {
    let upload = call(app, alice, route, intent, StatusCode::OK).await;
    chunk(app, alice, &upload, bytes.to_vec(), StatusCode::OK).await;
    call(
        app,
        alice,
        "finalize",
        json!({
            "upload_id":upload["upload_id"],"attempt":upload["attempt"],
            "size_bytes":bytes.len(),"sha256":format!("{:x}",Sha256::digest(bytes))
        }),
        StatusCode::OK,
    )
    .await
}
