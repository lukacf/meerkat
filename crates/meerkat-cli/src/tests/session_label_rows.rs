//! `rkat session list --label` and `rkat run --label`: the sessions earlier
//! `rkat run` processes stored are selected by the labels they were created
//! with, and a resume that names labels gives the session those.

use super::schedule_into_unbuilt_session_rows::{
    a_members_session_an_earlier_process_stored, a_scripted_model,
    a_session_an_earlier_process_stored, a_session_an_earlier_process_stored_under_labels,
};
use super::*;

type Labels = std::collections::BTreeMap<String, String>;

fn labels(pairs: &[(&str, &str)]) -> Labels {
    pairs
        .iter()
        .map(|(key, value)| ((*key).to_string(), (*value).to_string()))
        .collect()
}

/// What `rkat session list` lists under `filter` (its `--label` flags).
async fn listed(
    scope: &RuntimeScope,
    filter: &[(&str, &str)],
) -> Vec<meerkat_core::service::SessionSummary> {
    let filter = filter
        .iter()
        .map(|(key, value)| ((*key).to_string(), (*value).to_string()))
        .collect();
    sessions_listed(20, None, filter, scope)
        .await
        .expect("list the realm's sessions")
}

/// The labels `rkat session list` answers for `session_id`.
async fn listed_labels(scope: &RuntimeScope, session_id: &SessionId) -> Option<Labels> {
    listed(scope, &[])
        .await
        .into_iter()
        .find(|session| &session.session_id == session_id)
        .map(|session| session.labels)
}

/// A later rkat process resumes the stored session `session_id` under
/// `labels` (its `--label` flags), as `rkat run --resume` composes and
/// starts it, and ends.
async fn a_later_process_resumes(
    scope: &RuntimeScope,
    session_id: &SessionId,
    labels: Vec<(String, String)>,
) {
    let (manifest, persistence) = create_persistence_bundle(scope)
        .await
        .expect("the realm's persistence opens");
    let session = load_cli_resumable_session(persistence.session_store().as_ref(), session_id)
        .await
        .ok()
        .expect("the stored session loads for a resume");
    let (config, config_base_dir) = load_config(scope).await.expect("the configuration loads");
    let overrides = CliResumeOverrides {
        labels,
        ..CliResumeOverrides::none(Vec::new(), Some(a_scripted_model()))
    };
    let parts = compose_cli_resumed_session(
        session_id,
        session,
        scope,
        &config,
        &config_base_dir,
        &manifest,
        &persistence,
        overrides,
        None,
        &|_stage: &str| {},
    )
    .await
    .expect("the resume composes");
    start_cli_resumed_session(
        &parts.service,
        &parts.resume_adapter,
        scope,
        &persistence,
        parts.model,
        String::new(),
        parts.max_tokens,
        None,
        parts.build,
        parts.parsed_labels,
    )
    .await
    .expect("the resumed session starts");
    unregister_cli_runtime_session(&parts.resume_adapter, session_id)
        .await
        .expect("the resume releases its session");
}

/// A label selects the sessions that were created with it, after the runs
/// that created them have ended: the list answers each session's labels, a
/// filter on a label returns the sessions that carry it, and a filter on
/// another value returns none.
#[tokio::test]
async fn a_label_selects_the_sessions_an_earlier_run_stored_under_it() {
    let state_root = tempfile::tempdir().expect("a state root");
    let scope = test_scope(state_root.path().to_path_buf(), "cli-session-labels");
    let named = labels(&[("env", "test"), ("team", "infra")]);
    let labelled = a_session_an_earlier_process_stored_under_labels(&scope, named.clone()).await;
    let unlabelled = a_session_an_earlier_process_stored(&scope).await;

    assert_eq!(
        listed_labels(&scope, &labelled).await,
        Some(named),
        "the list answers the labels of a session whose run has ended"
    );
    assert_eq!(
        listed_labels(&scope, &unlabelled).await,
        Some(Labels::new()),
        "a session created without labels is listed without any"
    );
    for filter in [
        &[("env", "test")][..],
        &[("env", "test"), ("team", "infra")][..],
    ] {
        assert_eq!(
            listed(&scope, filter)
                .await
                .iter()
                .map(|session| &session.session_id)
                .collect::<Vec<_>>(),
            [&labelled],
            "--label {filter:?} lists the session created under it and no other"
        );
    }
    assert!(
        listed(&scope, &[("env", "prod")]).await.is_empty(),
        "--label with another value lists no session"
    );
}

/// A resume that names labels gives the session those in place of the whole
/// set it had: a label the resume does not name is gone.
#[tokio::test]
async fn a_resume_that_names_labels_replaces_the_sessions_labels() {
    let state_root = tempfile::tempdir().expect("a state root");
    let scope = test_scope(
        state_root.path().to_path_buf(),
        "cli-session-labels-replaced",
    );
    let session_id = a_session_an_earlier_process_stored_under_labels(
        &scope,
        labels(&[("env", "test"), ("team", "infra")]),
    )
    .await;

    a_later_process_resumes(
        &scope,
        &session_id,
        vec![("env".to_string(), "prod".to_string())],
    )
    .await;

    assert_eq!(
        listed_labels(&scope, &session_id).await,
        Some(labels(&[("env", "prod")])),
        "the resume's labels are the session's whole set"
    );
    assert!(
        listed(&scope, &[("team", "infra")]).await.is_empty(),
        "a label the resume did not name no longer selects the session"
    );
}

/// A resume that names no labels leaves the session's labels as they are.
#[tokio::test]
async fn a_resume_that_names_no_labels_keeps_the_sessions_labels() {
    let state_root = tempfile::tempdir().expect("a state root");
    let scope = test_scope(state_root.path().to_path_buf(), "cli-session-labels-kept");
    let named = labels(&[("env", "test"), ("team", "infra")]);
    let session_id = a_session_an_earlier_process_stored_under_labels(&scope, named.clone()).await;

    a_later_process_resumes(&scope, &session_id, Vec::new()).await;

    assert_eq!(
        listed_labels(&scope, &session_id).await,
        Some(named),
        "a resume without labels keeps the labels the session was created with"
    );
    assert_eq!(
        listed(&scope, &[("team", "infra")])
            .await
            .iter()
            .map(|session| &session.session_id)
            .collect::<Vec<_>>(),
        [&session_id],
        "and a label filter still selects it"
    );
}

/// `rkat run --resume <session_id>` with `labels` as its `--label` flags,
/// run as the command runs it, on a scripted model. Answers what the command
/// returns.
async fn the_resume_command(
    scope: &RuntimeScope,
    session_id: &SessionId,
    labels: Vec<(String, String)>,
) -> anyhow::Result<()> {
    Box::pin(resume_session_with_llm_override(
        &session_id.to_string(),
        "Go on.",
        None,
        None,
        None,
        None,
        None,
        HookRunOverrides::default(),
        Vec::new(),
        Vec::new(),
        Vec::new(),
        labels,
        Vec::new(),
        None,
        None,
        None,
        CliOutputSelection {
            format: CliOutputFormat::Text,
            open_in_browser: false,
            html_template: None,
            html_template_file: None,
        },
        Vec::new(),
        None,
        false,
        false,
        false,
        true,
        StdinMode::Off,
        LineFormat::Text,
        None,
        scope,
        Some(a_scripted_model()),
        false,
        false,
        CliMcpAuthMode::Stored,
        None,
        false,
        false,
        CommsOverrides::default(),
        None,
    ))
    .await
}

/// The labels a resume names cannot take the place of a mob member's
/// `mob_id` and `agent_identity`, because a resume does not reach a
/// member's stored session: `rkat run --resume` with `--label` given refuses
/// a session that was built as a mob member, before anything is composed,
/// and the list answers the member's labels as before.
#[tokio::test]
async fn a_resume_with_labels_does_not_reach_a_members_stored_session() {
    let state_root = tempfile::tempdir().expect("a state root");
    let scope = test_scope(state_root.path().to_path_buf(), "cli-session-labels-member");
    let members = labels(&[("mob_id", "alpha"), ("agent_identity", "planner")]);
    let session_id = a_members_session_an_earlier_process_stored(
        &scope,
        members.clone(),
        meerkat_core::MobMemberBinding {
            mob_id: "alpha".to_string(),
            role: "planners".to_string(),
            member: "planner".to_string(),
        },
    )
    .await;

    let refusal = the_resume_command(
        &scope,
        &session_id,
        vec![("env".to_string(), "prod".to_string())],
    )
    .await
    .expect_err("a resume of a member's session is refused");
    let refusal = format!("{refusal:#}");
    assert!(
        refusal.contains("belongs to member 'planner' of mob 'alpha'"),
        "the refusal names the member and its mob: {refusal}"
    );

    assert_eq!(
        listed_labels(&scope, &session_id).await,
        Some(members),
        "the member's stored labels are the ones its build wrote"
    );
    assert!(
        listed(&scope, &[("env", "prod")]).await.is_empty(),
        "and the label the refused resume named selects no session"
    );
}
