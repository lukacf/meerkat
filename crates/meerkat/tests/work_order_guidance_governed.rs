#![cfg(all(feature = "skills", feature = "workgraph"))]
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::large_futures
)]
//! The work order guidance on a governed runtime, as the agent factory and
//! the agent give it.
//!
//! A governed runtime adds nothing to a turn of a session that already
//! exists, because nobody authorized that content. The rule has one side
//! for each kind of session:
//!
//! - a session the governed runtime CREATES is given the text: in its first
//!   prompt, or, when that prompt is pinned to the member's portable spec,
//!   once at its first fresh run, which is its birth;
//! - a session that existed before is given nothing, however the text came
//!   to be due: because its tools gained the order tools, or because a host
//!   replaced the first prompt that held the text. That holds with and
//!   without a rebuild of its agent in between.
//!
//! Every row runs its agent.

use std::sync::Arc;

use meerkat::{AgentBuildConfig, AgentFactory};
use meerkat_client::TestClient;
use meerkat_core::skills::{SkillKey, SkillName};
use meerkat_core::{
    AgentToolDispatcher, Config, ContentBlock, GuidanceRoad, GuidanceUnavailableReason, Message,
    Provider, RealmId, RuntimeBuildMode, Session, SessionGuidanceStatus, ToolCategoryOverride,
};

/// A sentence only the guidance text holds.
const GUIDANCE_SENTENCE: &str = "It applies when your tools include";

const GIVEN_AT_BIRTH: SessionGuidanceStatus = SessionGuidanceStatus::Given {
    road: GuidanceRoad::Birth,
};
const GIVEN_AT_RUN_START: SessionGuidanceStatus = SessionGuidanceStatus::Given {
    road: GuidanceRoad::RunStart,
};
const UNAVAILABLE_GOVERNED_HOST: SessionGuidanceStatus = SessionGuidanceStatus::Unavailable {
    reason: GuidanceUnavailableReason::GovernedHost,
};

fn guidance_key() -> SkillKey {
    SkillKey::builtin(SkillName::parse(meerkat::WORK_ORDER_GUIDANCE_SKILL).unwrap())
}

/// The WorkGraph tools of a build, with or without the nine order tools.
fn workgraph_tools(order_tools: bool) -> Arc<dyn AgentToolDispatcher> {
    let surface = meerkat::WorkGraphToolSurface::new(meerkat::WorkGraphService::new(Arc::new(
        meerkat::MemoryWorkGraphStore::new(),
    )));
    if order_tools {
        Arc::new(surface.with_order_tools())
    } else {
        Arc::new(surface)
    }
}

/// A build with the WorkGraph tools on, on `session` when it continues one.
fn build(session: Option<Session>, order_tools: bool) -> AgentBuildConfig {
    AgentBuildConfig {
        provider: Some(Provider::Anthropic),
        llm_client_override: Some(Arc::new(TestClient::for_provider(Provider::Anthropic))),
        override_builtins: ToolCategoryOverride::Disable,
        override_workgraph: ToolCategoryOverride::Enable,
        realm_id: Some(RealmId::parse("dev").expect("a realm")),
        workgraph_namespace_grant: Some(
            meerkat::WorkGraphNamespaceGrant::new("dev", "default").unwrap(),
        ),
        workgraph_tools: Some(workgraph_tools(order_tools)),
        resume_session: session,
        ..AgentBuildConfig::new("claude-sonnet-4-5")
    }
}

fn factory(temp: &tempfile::TempDir) -> AgentFactory {
    AgentFactory::new(temp.path().join("sessions"))
}

/// A governed host's authority for configured MCP servers: its presence on a
/// session's runtime bindings is what makes the runtime governed.
struct AllowConfigured;

impl meerkat_core::mcp_attachment::ConfiguredMcpAttachmentAuthority for AllowConfigured {
    fn authorize_configured(
        &self,
        _server: &meerkat_core::McpServerConfig,
    ) -> Result<(), meerkat_core::mcp_attachment::McpAttachmentRefusal> {
        Ok(())
    }
}

/// A build of `session`, with the order tools, on a governed runtime that
/// owns it.
async fn governed_build(session: Session) -> AgentBuildConfig {
    let runtime = meerkat_runtime::MeerkatMachine::ephemeral();
    let bindings = runtime
        .prepare_bindings(session.id().clone())
        .await
        .expect("session runtime bindings")
        .__with_configured_mcp_attachment(Arc::new(AllowConfigured));
    AgentBuildConfig {
        runtime_build_mode: RuntimeBuildMode::SessionOwned(bindings),
        ..build(Some(session), true)
    }
}

/// One content run of an agent whose session a runtime owns. The runtime
/// stamps each run with its kind before it starts it; a row that drives the
/// agent itself states the kind in its place.
async fn governed_run(agent: &mut meerkat::DynAgent, prompt: &str) {
    agent.set_runtime_execution_kind(Some(
        meerkat_core::lifecycle::RuntimeExecutionKind::ContentTurn,
    ));
    agent
        .run(prompt.to_string().into())
        .await
        .expect("a governed content run");
}

fn first_prompt(session: &Session) -> String {
    match session.messages().first() {
        Some(Message::System(system)) => system.content.clone(),
        other => panic!("a session starts with its prompt, got {other:?}"),
    }
}

/// For each user message of the transcript, in order, how many guidance
/// blocks it holds.
fn guidance_blocks_per_user_message(session: &Session) -> Vec<usize> {
    let key = guidance_key();
    session
        .messages()
        .iter()
        .filter_map(|message| match message {
            Message::User(user) => Some(
                user.content
                    .iter()
                    .filter(|block| {
                        matches!(block, ContentBlock::SkillContext { skill_key, .. } if *skill_key == key)
                    })
                    .count(),
            ),
            _ => None,
        })
        .collect()
}

fn guidance_status(session: &Session) -> Option<SessionGuidanceStatus> {
    session
        .guidance_state()
        .expect("the guidance state reads")
        .and_then(|state| {
            state
                .of(meerkat::WORK_ORDER_GUIDANCE_SKILL)
                .map(|record| record.status)
        })
}

/// A host's replacement of the session's first prompt.
fn replace_the_first_prompt(session: &mut Session) {
    session
        .update_system_prompt(meerkat_core::SystemPromptUpdateRequest {
            key: meerkat_core::types::SystemPromptKey::new("primary").expect("a prompt key"),
            expected_version: None,
            target_message_index: Some(0),
            content: "The host's own prompt.".to_string(),
            actor: Some("host".to_string()),
            expected_parent_revision: None,
        })
        .expect("the host replaces the first prompt");
}

/// A session a governed runtime creates with a first prompt pinned to the
/// member's portable spec: the prompt does not hold the text, and the
/// session's first fresh run, which is its birth, gives it once as one
/// block. The run after it carries none.
#[tokio::test]
async fn a_governed_runtimes_new_spec_pinned_session_is_given_the_text_once_at_its_first_run() {
    let temp = tempfile::tempdir().unwrap();
    let mut agent = factory(&temp)
        .build_agent(
            AgentBuildConfig {
                host_prompt_sections: meerkat_core::service::HostPromptSections::SpecPinned,
                ..governed_build(Session::new()).await
            },
            &Config::default(),
        )
        .await
        .expect("a governed spec-pinned build of a new session");
    assert!(!first_prompt(agent.session()).contains(GUIDANCE_SENTENCE));

    governed_run(&mut agent, "the first run").await;
    assert_eq!(
        guidance_blocks_per_user_message(agent.session()),
        vec![1],
        "the first fresh run of a session the runtime created gives the text"
    );
    assert_eq!(guidance_status(agent.session()), Some(GIVEN_AT_RUN_START));

    governed_run(&mut agent, "the second run").await;
    assert_eq!(
        guidance_blocks_per_user_message(agent.session()),
        vec![1, 0],
        "once"
    );
}

/// A session that ran before its tools included the order tools, continued
/// on a governed runtime: its run carries no block and it reads unavailable,
/// governed host.
#[tokio::test]
async fn a_governed_runtime_gives_a_session_that_existed_before_nothing() {
    let temp = tempfile::tempdir().unwrap();
    let factory = factory(&temp);
    let config = Config::default();
    let mut before = factory
        .build_agent(build(None, false), &config)
        .await
        .expect("the first build, without the order tools");
    before
        .run("a turn before".to_string().into())
        .await
        .unwrap();

    let mut governed = factory
        .build_agent(governed_build(before.session().clone()).await, &config)
        .await
        .expect("a governed build of the existing session");
    governed_run(&mut governed, "a governed run").await;
    assert_eq!(
        guidance_blocks_per_user_message(governed.session()),
        vec![0, 0],
        "no run of the existing session carries the text"
    );
    assert_eq!(
        guidance_status(governed.session()),
        Some(UNAVAILABLE_GOVERNED_HOST)
    );
}

/// A session a governed runtime created with the text in its first prompt,
/// whose host then replaces that prompt: the text went with the prompt, and
/// the session, which now exists, is given nothing. It reads unavailable,
/// governed host, after its next fresh run, whether or not its agent was
/// rebuilt after the replacement.
#[tokio::test]
async fn a_governed_runtime_gives_nothing_after_a_host_replaces_the_first_prompt() {
    let temp = tempfile::tempdir().unwrap();
    let factory = factory(&temp);
    let config = Config::default();

    for rebuild in [false, true] {
        let mut agent = factory
            .build_agent(governed_build(Session::new()).await, &config)
            .await
            .expect("a governed build of a new session");
        assert!(first_prompt(agent.session()).contains(GUIDANCE_SENTENCE));
        assert_eq!(guidance_status(agent.session()), Some(GIVEN_AT_BIRTH));
        governed_run(&mut agent, "a first run").await;

        replace_the_first_prompt(agent.session_mut());
        if rebuild {
            agent = factory
                .build_agent(governed_build(agent.session().clone()).await, &config)
                .await
                .expect("a governed rebuild after the replacement");
        }
        governed_run(&mut agent, "a run after the replacement").await;
        assert_eq!(
            guidance_blocks_per_user_message(agent.session()),
            vec![0, 0],
            "rebuild {rebuild}: no run carries the text"
        );
        assert_eq!(
            guidance_status(agent.session()),
            Some(UNAVAILABLE_GOVERNED_HOST),
            "rebuild {rebuild}"
        );
    }
}
