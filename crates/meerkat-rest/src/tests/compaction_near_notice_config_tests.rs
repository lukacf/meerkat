//! The near-compaction switch through the configuration routes
//! (`[compaction] near_notice`).
//!
//! `PATCH /config` takes the key, answers it as it is stored, and
//! `GET /config` hands it back. A realm that states nothing holds no such
//! key.
//!
//! The row drives the router in process, composed as the binary composes
//! it, over a realm document on disk.

use super::allowed_origins_tests::{load_rest_state, send};
use super::*;
use axum::body::Body;
use axum::http::{Request, header};

/// The JSON answer of a request that must succeed.
async fn ok(state: &AppState, request: Request<Body>) -> Value {
    let answer = send(state, request).await;
    assert_eq!(answer.status, StatusCode::OK, "{}", answer.body);
    serde_json::from_str(&answer.body).expect("a JSON answer")
}

async fn get_config(state: &AppState) -> Value {
    ok(
        state,
        Request::builder()
            .method("GET")
            .uri("/config")
            .body(Body::empty())
            .unwrap(),
    )
    .await
}

async fn patch_config(state: &AppState, patch: &Value) -> Value {
    ok(
        state,
        Request::builder()
            .method("PATCH")
            .uri("/config")
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(patch.to_string()))
            .unwrap(),
    )
    .await
}

#[tokio::test]
async fn patch_config_takes_the_near_compaction_switch_and_get_config_hands_it_back() {
    let temp = TempDir::new().unwrap();
    let state = load_rest_state(&temp, "")
        .await
        .expect("the server state loads");

    let unstated = get_config(&state).await;
    assert_eq!(
        unstated["config"]["compaction"].get("near_notice"),
        None,
        "a realm that states nothing holds no switch: {}",
        unstated["config"]["compaction"]
    );

    for stated in [false, true] {
        let written =
            patch_config(&state, &json!({ "compaction": { "near_notice": stated } })).await;
        assert_eq!(
            written["config"]["compaction"]["near_notice"],
            json!(stated),
            "the write answers the switch as it is stored: {}",
            written["config"]["compaction"]
        );
        assert_eq!(
            get_config(&state).await["config"]["compaction"]["near_notice"],
            json!(stated),
            "a read hands the switch back"
        );
    }
}
