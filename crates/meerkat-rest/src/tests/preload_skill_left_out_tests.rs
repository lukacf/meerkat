//! A preloaded skill that does not resolve (`preload_skills`).
//!
//! `POST /sessions` with a preloaded skill that does not resolve creates the
//! session with the skills that do and runs its first turn. The answer names
//! the skill that was left out in one member beside the run result,
//! `skill_resolution_failures`; an answer with nothing left out has no such
//! member, and a later turn's answer does not repeat the report. The events
//! of the create's own turn, which `GET /sessions/{id}/events` reads, name
//! the skill once.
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

/// The skills that the events of the turns run so far say were left out, as
/// a reader of `GET /sessions/{id}/events` gets them. Takes every event the
/// receiver holds.
fn skills_left_out_among(turn_events: &mut broadcast::Receiver<SessionEvent>) -> Vec<Value> {
    let mut left_out = Vec::new();
    loop {
        match turn_events.try_recv() {
            Ok(event) => {
                if let AgentEvent::SkillResolutionFailed { skill_key, .. } = event.event.payload {
                    left_out.push(serde_json::to_value(skill_key).expect("a skill key is JSON"));
                }
            }
            Err(broadcast::error::TryRecvError::Lagged(_)) => {}
            Err(_) => return left_out,
        }
    }
}

/// The create's answer names the preloaded skill that was left out, beside
/// the result of the run that went on without it, and the events of the
/// create's own turn name it once. The next turn's answer says nothing of
/// it, and neither do that turn's events.
#[tokio::test]
async fn a_create_names_the_preloaded_skill_it_left_out_in_its_answer() {
    let plugin = Plugin::new();
    let temp = TempDir::new().unwrap();
    let state = state_with_the_plugins_skills(&temp, &plugin).await;
    let mut turn_events = state.event_tx.subscribe();

    let created = create(&state, &["alpha", "gamma"]).await;
    assert_eq!(created["text"], "ok", "the run went on: {created}");
    assert_eq!(
        created["skill_resolution_failures"],
        json!([skill_left_out("gamma")]),
        "the answer names the skill that was left out: {created}"
    );
    assert_eq!(
        skills_left_out_among(&mut turn_events),
        vec![Plugin::key("gamma")],
        "the events of the create's turn name the skill once"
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
    assert_eq!(
        skills_left_out_among(&mut turn_events),
        Vec::<Value>::new(),
        "a later turn's events do not repeat the build's report"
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
