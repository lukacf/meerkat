//! A preloaded skill that does not resolve (`preload_skills`).
//!
//! `POST /sessions` with a preloaded skill that does not resolve creates the
//! session with the skills that do and runs its first turn. The answer names
//! the skill that was left out in one member beside the run result,
//! `skill_resolution_failures`; an answer with nothing left out has no such
//! member, and a later turn's answer does not repeat the report.
//!
//! The rows drive the router in process, composed as the binary composes
//! it, over a realm document on disk.

use super::skill_resources_config_tests::{
    Plugin, RecordingCallScript, json_request, ok, rest_state,
};
use super::*;

/// The realm configures the plugin's skills as a repository: `alpha` and
/// `beta` resolve there, and no other name does.
async fn state_with_the_plugins_skills(temp: &TempDir, plugin: &Plugin) -> AppState {
    let llm = Arc::new(RecordingCallScript::default());
    let state = rest_state(temp, &llm).await;
    ok(
        &state,
        json_request(
            "PATCH",
            "/config",
            &json!({ "skills": { "repositories": [plugin.repository()] } }),
        ),
    )
    .await;
    state
}

/// What an answer says of a skill the build left out because the
/// repository has no such skill.
fn skill_left_out(skill: &str) -> Value {
    json!({
        "skill_key": Plugin::key(skill),
        "reason": { "reason_type": "not_found", "key": Plugin::key(skill) },
    })
}

async fn create(state: &AppState, preload_skills: &[&str]) -> Value {
    let preload_skills: Vec<Value> = preload_skills
        .iter()
        .map(|skill| Plugin::key(skill))
        .collect();
    ok(
        state,
        json_request(
            "POST",
            "/sessions",
            &json!({ "prompt": "hello", "preload_skills": preload_skills }),
        ),
    )
    .await
}

/// The create's answer names the preloaded skill that was left out, beside
/// the result of the run that went on without it. The next turn's answer
/// says nothing of it.
#[tokio::test]
async fn a_create_names_the_preloaded_skill_it_left_out_in_its_answer() {
    let plugin = Plugin::new();
    let temp = TempDir::new().unwrap();
    let state = state_with_the_plugins_skills(&temp, &plugin).await;

    let created = create(&state, &["alpha", "gamma"]).await;
    assert_eq!(created["text"], "ok", "the run went on: {created}");
    assert_eq!(
        created["skill_resolution_failures"],
        json!([skill_left_out("gamma")]),
        "the answer names the skill that was left out: {created}"
    );

    let session = created["session_id"].as_str().expect("session id");
    let next = ok(
        &state,
        json_request(
            "POST",
            &format!("/sessions/{session}/messages"),
            &json!({ "session_id": session, "prompt": "again" }),
        ),
    )
    .await;
    assert_eq!(next["text"], "ok");
    assert!(
        next.get("skill_resolution_failures").is_none(),
        "a later turn's answer does not repeat the build's report: {next}"
    );
}

/// A create whose preloaded skills all resolve answers the run result with
/// no such member.
#[tokio::test]
async fn a_create_that_left_no_skill_out_answers_no_such_member() {
    let plugin = Plugin::new();
    let temp = TempDir::new().unwrap();
    let state = state_with_the_plugins_skills(&temp, &plugin).await;

    let created = create(&state, &["alpha"]).await;
    assert_eq!(created["text"], "ok");
    assert!(
        created.get("skill_resolution_failures").is_none(),
        "{created}"
    );
}
