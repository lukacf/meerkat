//! What `PUT /config` does with a body, by the form the body has.
//!
//! The body is a config (the direct form) or `{config, expected_generation}`
//! (the wrapped form). A body with a top-level `config` member is the wrapped
//! form and nothing else: when it does not type, the request is refused with
//! the JSON body's own answer (`422`, naming the member) and nothing is
//! written. It is never read as a direct config, which would ignore the
//! `config` member and write every default over the stored config.
//!
//! The rows drive the router in process, composed as the binary composes it.
//! Every row keeps the realm state, the user configuration and the
//! credentials under its own temporary directory.

use super::allowed_origins_tests::{Answer, REALM, load_rest_state, send};
use super::*;
use axum::body::Body;
use axum::http::{Request, header};

/// The stored config states a port that is not the default one, so a write
/// of defaults over it shows.
const STORED_REST_KEYS: &str = "port = 8099";

fn put_config(body: &impl std::fmt::Display) -> Request<Body> {
    Request::builder()
        .method("PUT")
        .uri("/config")
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(body.to_string()))
        .unwrap()
}

/// What is stored: the realm document's bytes and the envelope `GET /config`
/// answers (the config and its generation).
async fn stored(temp: &TempDir, state: &AppState) -> (String, Value) {
    let document = temp.path().join("realms").join(REALM).join("config.toml");
    let bytes = tokio::fs::read_to_string(&document)
        .await
        .expect("the realm document reads");
    let read = send(
        state,
        Request::builder()
            .method("GET")
            .uri("/config")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(read.status, StatusCode::OK, "{}", read.body);
    let envelope: Value = serde_json::from_str(&read.body).expect("a JSON envelope");
    (bytes, envelope)
}

/// The stored config with another output-token limit: a full config that
/// types and differs from the stored one.
fn restated(envelope: &Value, max_tokens: u32) -> Value {
    let mut config = envelope["config"].clone();
    config["max_tokens"] = json!(max_tokens);
    config
}

/// The refusal of a body that does not type: the JSON body's own answer,
/// naming the member, and nothing written.
async fn assert_refused_and_nothing_written(
    temp: &TempDir,
    state: &AppState,
    body: &impl std::fmt::Display,
    member: &str,
) {
    let before = stored(temp, state).await;
    assert_eq!(
        before.1["config"]["rest"]["port"], 8099,
        "the stored config is not the default one, so a write of defaults shows"
    );
    let answer: Answer = send(state, put_config(body)).await;
    let after = stored(temp, state).await;
    assert_eq!(
        after.1["generation"], before.1["generation"],
        "{body}: the generation does not move: {} {}",
        answer.status, answer.body
    );
    assert_eq!(
        after, before,
        "{body}: nothing is written: {} {}",
        answer.status, answer.body
    );
    assert_eq!(
        answer.status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "{body}: {}",
        answer.body
    );
    assert!(
        answer.body.contains(member),
        "{body}: the answer names `{member}`: {}",
        answer.body
    );
}

/// A wrapped body whose config holds a member of the wrong type, or is no
/// config at all, is refused and writes nothing.
#[tokio::test]
async fn a_wrapped_body_whose_config_does_not_type_is_refused_and_writes_nothing() {
    let temp = TempDir::new().unwrap();
    let state = load_rest_state(&temp, STORED_REST_KEYS)
        .await
        .expect("the state loads");

    for (body, member) in [
        (
            json!({"config": {"max_tokens": "many"}}),
            "config.max_tokens",
        ),
        (
            json!({"config": {"rest": {"port": "eighty"}}}),
            "config.rest",
        ),
        (json!({"config": "not a config"}), "config"),
        (json!({"config": null}), "config"),
    ] {
        assert_refused_and_nothing_written(&temp, &state, &body, member).await;
    }
}

/// A wrapped body whose config types and whose `expected_generation` does
/// not is refused and writes nothing: the generation is the only concurrency
/// information the body has, and it is not dropped.
#[tokio::test]
async fn a_wrapped_body_whose_expected_generation_does_not_type_is_refused_and_writes_nothing() {
    let temp = TempDir::new().unwrap();
    let state = load_rest_state(&temp, STORED_REST_KEYS)
        .await
        .expect("the state loads");
    let (_, envelope) = stored(&temp, &state).await;
    let config = restated(&envelope, 4321);
    let generation = envelope["generation"].as_u64().expect("a generation");

    for expected_generation in [
        json!(generation.to_string()),
        json!(-1),
        json!(1.5),
        json!([generation]),
    ] {
        let body = json!({"config": config, "expected_generation": expected_generation});
        assert_refused_and_nothing_written(&temp, &state, &body, "expected_generation").await;
    }
}

/// The released behavior of a wrapped body that types: it is written at the
/// generation it expects, and without one it is written as it is.
#[tokio::test]
async fn a_wrapped_body_that_types_is_written() {
    let temp = TempDir::new().unwrap();
    let state = load_rest_state(&temp, STORED_REST_KEYS)
        .await
        .expect("the state loads");
    let (_, envelope) = stored(&temp, &state).await;
    let generation = envelope["generation"].as_u64().expect("a generation");

    let body = json!({"config": restated(&envelope, 4321), "expected_generation": generation});
    let answer = send(&state, put_config(&body)).await;
    assert_eq!(answer.status, StatusCode::OK, "{}", answer.body);
    let (_, written) = stored(&temp, &state).await;
    assert_eq!(written["config"]["max_tokens"], 4321);
    assert_eq!(written["generation"], generation + 1);

    let body = json!({"config": restated(&written, 4322)});
    let answer = send(&state, put_config(&body)).await;
    assert_eq!(answer.status, StatusCode::OK, "{}", answer.body);
    let (_, written) = stored(&temp, &state).await;
    assert_eq!(written["config"]["max_tokens"], 4322);
    assert_eq!(written["generation"], generation + 2);
}

/// The released behavior of a direct body that types: the config is written
/// as it is.
#[tokio::test]
async fn a_direct_body_that_types_is_written() {
    let temp = TempDir::new().unwrap();
    let state = load_rest_state(&temp, STORED_REST_KEYS)
        .await
        .expect("the state loads");
    let (_, envelope) = stored(&temp, &state).await;
    let generation = envelope["generation"].as_u64().expect("a generation");

    let answer = send(&state, put_config(&restated(&envelope, 4321))).await;
    assert_eq!(answer.status, StatusCode::OK, "{}", answer.body);
    let (_, written) = stored(&temp, &state).await;
    assert_eq!(written["config"]["max_tokens"], 4321);
    assert_eq!(written["config"]["rest"]["port"], 8099);
    assert_eq!(written["generation"], generation + 1);
}

/// A config is a JSON object. A body, or the `config` member of a wrapped
/// body, that is a JSON array is refused and writes nothing: it is never
/// read by position, which reads an empty array as a config of defaults.
#[tokio::test]
async fn a_body_or_a_config_member_that_is_an_array_is_refused_and_writes_nothing() {
    let temp = TempDir::new().unwrap();
    let state = load_rest_state(&temp, STORED_REST_KEYS)
        .await
        .expect("the state loads");
    let (_, envelope) = stored(&temp, &state).await;
    let generation = envelope["generation"].clone();

    for (body, names) in [
        (json!([]), "sequence"),
        (json!([{"model": "by position"}]), "sequence"),
        (json!({"config": []}), "config"),
        (
            json!({"config": [], "expected_generation": generation}),
            "config",
        ),
    ] {
        assert_refused_and_nothing_written(&temp, &state, &body, names).await;
    }
}

/// A top-level member that the typed config does not hold is refused and
/// writes nothing, in a direct body and in the `config` member of a wrapped
/// body: it is not skipped, which writes the default of the section the
/// caller meant. An `expected_generation` beside a direct config is such a
/// member.
#[tokio::test]
async fn a_top_level_member_the_config_does_not_hold_is_refused_and_writes_nothing() {
    let temp = TempDir::new().unwrap();
    let state = load_rest_state(&temp, STORED_REST_KEYS)
        .await
        .expect("the state loads");
    let (_, envelope) = stored(&temp, &state).await;
    let generation = envelope["generation"].clone();
    let with_member = |member: &str, value: Value| {
        let mut config = restated(&envelope, 4321);
        config[member] = value;
        config
    };

    for (body, member) in [
        (with_member("agnt", json!({"model": "misspelled"})), "agnt"),
        (
            with_member("expected_generation", generation.clone()),
            "expected_generation",
        ),
        (
            json!({"config": with_member("agnt", json!({"model": "misspelled"}))}),
            "config.agnt",
        ),
        (
            json!({
                "config": with_member("generation", generation.clone()),
                "expected_generation": generation
            }),
            "config.generation",
        ),
    ] {
        assert_refused_and_nothing_written(&temp, &state, &body, member).await;
    }
}

/// A body that names a member twice is refused and writes nothing, in the
/// direct form, in the wrapper and inside the wrapped config. JSON gives a
/// repeated member name no meaning: a reader that keeps the last one lets a
/// second `expected_generation` take the generation check away and a second
/// `config` replace the first.
#[tokio::test]
async fn a_body_that_names_a_member_twice_is_refused_and_writes_nothing() {
    let temp = TempDir::new().unwrap();
    let state = load_rest_state(&temp, STORED_REST_KEYS)
        .await
        .expect("the state loads");
    let (_, envelope) = stored(&temp, &state).await;
    let generation = envelope["generation"].as_u64().expect("a generation");
    let first = restated(&envelope, 4321);
    let second = restated(&envelope, 4322);

    for (body, member) in [
        (
            r#"{"max_tokens": 4321, "max_tokens": 4322}"#.to_string(),
            "max_tokens",
        ),
        (
            format!(r#"{{"config": {first}, "config": {second}}}"#),
            "config",
        ),
        (
            format!(
                r#"{{"config": {first}, "expected_generation": {}, "expected_generation": null}}"#,
                generation + 7
            ),
            "expected_generation",
        ),
        (
            r#"{"config": {"max_tokens": 4321, "max_tokens": 4322}}"#.to_string(),
            "max_tokens",
        ),
        // A repeated key inside a section that is a free-form map.
        (
            r#"{"config": {"realm": {"team": {}, "team": {"parent": "base"}}}}"#.to_string(),
            "team",
        ),
    ] {
        assert_refused_and_nothing_written(&temp, &state, &body, "duplicate field").await;
        assert_refused_and_nothing_written(&temp, &state, &body, member).await;
    }
}

/// Two limits that stand. A wrapped body's other top-level members are
/// ignored, so a read envelope sent back is written with no generation
/// check: its `generation` member is not `expected_generation`. And only the
/// top level of a config is checked for members it does not hold: a
/// misspelled key inside a section is skipped and the section's key is
/// written as its default.
#[tokio::test]
async fn a_read_envelope_sent_back_and_a_misspelled_key_inside_a_section_are_written() {
    let temp = TempDir::new().unwrap();
    let state = load_rest_state(&temp, STORED_REST_KEYS)
        .await
        .expect("the state loads");
    let (_, envelope) = stored(&temp, &state).await;
    let generation = envelope["generation"].as_u64().expect("a generation");

    let mut sent_back = envelope.clone();
    sent_back["config"]["max_tokens"] = json!(4321);
    sent_back["generation"] = json!(generation + 40);
    let answer = send(&state, put_config(&sent_back)).await;
    assert_eq!(answer.status, StatusCode::OK, "{}", answer.body);
    let (_, written) = stored(&temp, &state).await;
    assert_eq!(written["config"]["max_tokens"], 4321);
    assert_eq!(written["generation"], generation + 1);

    let mut misspelled = restated(&written, 4322);
    misspelled["retry"] = json!({"max_retrys": 9});
    let answer = send(&state, put_config(&json!({"config": misspelled}))).await;
    assert_eq!(answer.status, StatusCode::OK, "{}", answer.body);
    let (_, written) = stored(&temp, &state).await;
    assert_eq!(written["config"]["max_tokens"], 4322);
    assert_eq!(
        written["config"]["retry"]["max_retries"], 3,
        "the section's key is written as its default"
    );
    assert_eq!(written["generation"], generation + 2);
}
