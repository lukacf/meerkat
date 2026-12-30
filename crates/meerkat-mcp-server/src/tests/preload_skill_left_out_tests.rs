//! A preloaded skill that does not resolve (`preload_skills`).
//!
//! `meerkat_run` with a preloaded skill that does not resolve creates the
//! session with the skills that do and runs its first turn. A call that
//! did not stream its events is told which skill was left out in its
//! answer, in the member `skill_resolution_failures`; a call that streamed
//! them reads the `skill_resolution_failed` event and is not told a second
//! time. `meerkat_resume` answers the same way for the rebuild a resume
//! asks for when it names `preload_skills`.

use super::skill_resources_config_tests::{Plugin, host_patch, server};
use super::*;

/// A server whose realm configures the plugin's skills as a repository:
/// `alpha` and `beta` resolve there, and no other name does.
async fn server_with_the_plugins_skills(plugin: &Plugin) -> MeerkatMcpState {
    let llm = Arc::new(ToolCallScriptLlmClient::default());
    let state = server(&llm).await;
    host_patch(
        &state,
        json!({ "skills": { "repositories": [plugin.repository()] } }),
    )
    .await;
    state
}

/// What an answer or an event says of a skill the build left out because
/// the repository has no such skill.
fn skill_left_out(skill: &str) -> Value {
    json!({
        "skill_key": Plugin::key(skill),
        "reason": { "reason_type": "not_found", "key": Plugin::key(skill) },
    })
}

fn keys(skills: &[&str]) -> Vec<Value> {
    skills.iter().map(|skill| Plugin::key(skill)).collect()
}

/// The answer of `meerkat_run` with `preload_skills`.
async fn run(
    state: &MeerkatMcpState,
    preload_skills: &[&str],
    stream: bool,
    notifier: Option<EventNotifier>,
) -> Value {
    let input: MeerkatRunInput = serde_json::from_value(json!({
        "prompt": "hello",
        "model": "claude-sonnet-4-5",
        "provider": "anthropic",
        "enable_workgraph": false,
        "preload_skills": keys(preload_skills),
        "stream": stream,
    }))
    .expect("run input");
    unwrap_payload(
        Box::pin(handle_meerkat_run(state, input, notifier, None))
            .await
            .expect("meerkat_run succeeds"),
    )
}

/// The answer of `meerkat_resume` of `session`, with `preload_skills` when
/// the resume names them.
async fn resume(
    state: &MeerkatMcpState,
    session: &Value,
    preload_skills: Option<&[&str]>,
) -> Value {
    let mut input = json!({ "session_id": session, "prompt": "again" });
    if let Some(preload_skills) = preload_skills {
        input["preload_skills"] = json!(keys(preload_skills));
    }
    let input: MeerkatResumeInput = serde_json::from_value(input).expect("resume input");
    unwrap_payload(
        Box::pin(handle_meerkat_resume(state, input, None, None))
            .await
            .expect("meerkat_resume succeeds"),
    )
}

/// A run that did not stream its events is told in its answer which
/// preloaded skill was left out, beside the result of the run that went on
/// without it. A resume of the session answers nothing of it.
#[tokio::test]
async fn a_run_that_streamed_no_events_names_the_preloaded_skill_it_left_out() {
    let plugin = Plugin::new();
    let state = server_with_the_plugins_skills(&plugin).await;

    let answer = run(&state, &["alpha", "gamma"], false, None).await;
    assert_eq!(
        answer["content"][0]["text"], "ok",
        "the run went on: {answer}"
    );
    assert_eq!(
        answer["skill_resolution_failures"],
        json!([skill_left_out("gamma")]),
        "the answer names the skill that was left out: {answer}"
    );

    let resumed = resume(&state, &answer["session_id"], None).await;
    assert_eq!(resumed["content"][0]["text"], "ok");
    assert!(
        resumed.get("skill_resolution_failures").is_none(),
        "a later turn's answer does not repeat the build's report: {resumed}"
    );
}

/// A resume that names `preload_skills` rebuilds the session with them, and
/// its answer names the one that rebuild left out.
#[tokio::test]
async fn a_resume_names_the_preloaded_skill_its_rebuild_left_out() {
    let plugin = Plugin::new();
    let state = server_with_the_plugins_skills(&plugin).await;
    let answer = run(&state, &["alpha"], false, None).await;
    assert!(
        answer.get("skill_resolution_failures").is_none(),
        "{answer}"
    );

    let resumed = resume(&state, &answer["session_id"], Some(&["beta", "gamma"])).await;
    assert_eq!(
        resumed["content"][0]["text"], "ok",
        "the run went on: {resumed}"
    );
    assert_eq!(
        resumed["skill_resolution_failures"],
        json!([skill_left_out("gamma")]),
        "the resume's answer names the skill its rebuild left out: {resumed}"
    );
}

/// A run that streams its events reads the same report from them: the
/// `skill_resolution_failed` event reaches the client before the run's own
/// events, once, and the answer does not say it a second time.
#[tokio::test]
async fn a_run_that_streamed_its_events_reads_the_skill_left_out_from_them() {
    let plugin = Plugin::new();
    let state = server_with_the_plugins_skills(&plugin).await;
    let streamed = Arc::new(std::sync::Mutex::new(Vec::<AgentEvent>::new()));
    let sink = Arc::clone(&streamed);
    let notifier: EventNotifier = Arc::new(move |_session, envelope| {
        sink.lock()
            .expect("streamed events lock")
            .push(envelope.payload.clone());
    });

    let answer = run(&state, &["alpha", "gamma"], true, Some(notifier)).await;
    assert_eq!(answer["content"][0]["text"], "ok");
    assert!(
        answer.get("skill_resolution_failures").is_none(),
        "the events say it; the answer does not say it again: {answer}"
    );

    // The forwarder delivers on a task of its own.
    let events = tokio::time::timeout(std::time::Duration::from_secs(10), async {
        loop {
            let events = streamed.lock().expect("streamed events lock").clone();
            if events
                .iter()
                .any(|event| matches!(event, AgentEvent::RunCompleted { .. }))
            {
                return events;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the run's events reach the client");
    let reports: Vec<Value> = events
        .iter()
        .filter_map(|event| match event {
            AgentEvent::SkillResolutionFailed { skill_key, reason } => {
                Some(json!({ "skill_key": skill_key, "reason": reason }))
            }
            _ => None,
        })
        .collect();
    assert_eq!(reports, [skill_left_out("gamma")]);
    assert!(
        matches!(
            events.first(),
            Some(AgentEvent::SkillResolutionFailed { .. })
        ),
        "the report precedes the run's own events: {:?}",
        events
            .iter()
            .map(meerkat_core::event::agent_event_type)
            .collect::<Vec<_>>()
    );
}

/// A run whose preloaded skills all resolve answers no such member.
#[tokio::test]
async fn a_run_that_left_no_skill_out_answers_no_such_member() {
    let plugin = Plugin::new();
    let state = server_with_the_plugins_skills(&plugin).await;

    let answer = run(&state, &["alpha"], false, None).await;
    assert_eq!(answer["content"][0]["text"], "ok");
    assert!(
        answer.get("skill_resolution_failures").is_none(),
        "{answer}"
    );
}
