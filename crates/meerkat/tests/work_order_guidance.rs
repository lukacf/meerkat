#![cfg(all(feature = "skills", feature = "workgraph"))]
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::large_futures
)]
//! The work order guidance, as the agent factory gives it.
//!
//! The guidance is the product's own text: the builtin skill `work-orders`.
//! The factory matches it to a build that composes the native WorkGraph
//! operations named in the text. No host, mob or caller passes the text:
//!
//! - a session the build creates reads it in its first prompt;
//! - a session the build continues, whose tools now include the order tools,
//!   is given it once, as one typed skill-context block at the head of the
//!   input of its next fresh run, and never again;
//! - a build whose tools do not include the order tools is given nothing;
//! - a build that mounts the order tools and shows the model none of the
//!   nine is given nothing either: its own tool policy leaves it none (a
//!   deny list that names them all, an allow list that names none), or the
//!   ceiling its session inherited from the session that spawned it does;
//!   one that shows any of them is given the text;
//! - a session that holds the text keeps it under a later build that shows
//!   it none of the nine, and a session that was told nothing is owed the
//!   text by the first build that shows it one.

use std::sync::Arc;

use meerkat::{AgentBuildConfig, AgentFactory};
use meerkat_client::TestClient;
use meerkat_core::skills::{SkillKey, SkillName};
use meerkat_core::{
    AgentToolDispatcher, Config, ContentBlock, Message, Provider, RealmId, Session,
    ToolCategoryOverride,
};

/// The skill key of the guidance.
fn guidance_key() -> SkillKey {
    SkillKey::builtin(SkillName::parse(meerkat::WORK_ORDER_GUIDANCE_SKILL).unwrap())
}

/// A sentence only the guidance text holds.
const GUIDANCE_SENTENCE: &str = "It applies when your tools include";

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

/// The first prompt of a session.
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

/// A session created by a build whose tools include the order tools reads
/// the guidance in its first prompt, and its build records the skill.
#[tokio::test]
async fn a_new_session_whose_tools_include_the_order_tools_reads_the_guidance_in_its_first_prompt()
{
    let temp = tempfile::tempdir().unwrap();
    let agent = factory(&temp)
        .build_agent(build(None, true), &Config::default())
        .await
        .expect("a build with the order tools");
    let prompt = first_prompt(agent.session());
    assert!(
        prompt.contains(GUIDANCE_SENTENCE),
        "the first prompt holds the guidance"
    );
    assert!(
        agent
            .session()
            .session_metadata()
            .unwrap()
            .tooling
            .active_skills
            .is_some_and(|skills| skills.contains(&guidance_key())),
        "the build records the guidance among the session's skills"
    );
}

/// A build whose WorkGraph tools hold no order tool is given no guidance:
/// neither in its first prompt nor at a run.
#[tokio::test]
async fn a_session_whose_tools_hold_no_order_tool_is_given_no_guidance() {
    let temp = tempfile::tempdir().unwrap();
    let mut agent = factory(&temp)
        .build_agent(build(None, false), &Config::default())
        .await
        .expect("a build without the order tools");
    assert!(!first_prompt(agent.session()).contains(GUIDANCE_SENTENCE));
    agent.run("one turn".to_string().into()).await.unwrap();
    assert_eq!(
        guidance_blocks_per_user_message(agent.session()),
        vec![0],
        "no guidance block reaches a session without the order tools"
    );
}

/// A session that ran before its tools included the order tools is given
/// the guidance once: the first fresh run of the build that gains them
/// carries one guidance block at the head of its input, and the next run
/// carries none. Its first prompt is not rewritten.
#[tokio::test]
async fn a_continued_session_that_gains_the_order_tools_is_given_the_guidance_once() {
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
    let prompt_before = first_prompt(before.session());
    assert!(!prompt_before.contains(GUIDANCE_SENTENCE));

    let mut after = factory
        .build_agent(build(Some(before.session().clone()), true), &config)
        .await
        .expect("the build that continues the session with the order tools");
    assert_eq!(
        first_prompt(after.session()),
        prompt_before,
        "the first prompt of a continued session is not rewritten"
    );
    assert_eq!(
        guidance_blocks_per_user_message(after.session()),
        vec![0],
        "a build gives nothing: only a fresh run start does"
    );

    after
        .run("the first run after".to_string().into())
        .await
        .unwrap();
    assert_eq!(
        guidance_blocks_per_user_message(after.session()),
        vec![0, 1],
        "the first fresh run carries the guidance once"
    );
    let given = after
        .session()
        .messages()
        .iter()
        .rev()
        .find_map(|message| match message {
            Message::User(user) => Some(user),
            _ => None,
        })
        .expect("the run's user message");
    assert!(
        matches!(
            given.content.first(),
            Some(ContentBlock::SkillContext { skill_key, text })
                if *skill_key == guidance_key() && text.contains(GUIDANCE_SENTENCE)
        ),
        "the guidance block is the head of the run's input and holds the text"
    );

    after
        .run("the second run after".to_string().into())
        .await
        .unwrap();
    assert_eq!(
        guidance_blocks_per_user_message(after.session()),
        vec![0, 1, 0],
        "the next run carries none: the guidance is given once"
    );

    // A later build that continues the session finds it given.
    let mut later = factory
        .build_agent(build(Some(after.session().clone()), true), &config)
        .await
        .expect("a later build of the same session");
    later
        .run("a run of a later build".to_string().into())
        .await
        .unwrap();
    assert_eq!(
        guidance_blocks_per_user_message(later.session()),
        vec![0, 1, 0, 0],
        "a later build does not give it again"
    );
}

// ---------------------------------------------------------------------------
// Where a session stands with the guidance: the typed state its document
// authority holds, which the factory's observation and the agent's run start
// move.
// ---------------------------------------------------------------------------

use meerkat_core::skills::{
    ResolvedSkill, SkillCollection, SkillDescriptor, SkillEngine, SkillError, SkillFilter,
    SkillRuntime,
};
use meerkat_core::{
    AgentEvent, GuidanceDeferReason, GuidanceRoad, GuidanceUnavailableReason, RuntimeBuildMode,
    SessionGuidance, SessionGuidanceStatus,
};

/// The session's record of the guidance, if a build observed it.
fn guidance_record(session: &Session) -> Option<SessionGuidance> {
    session
        .guidance_state()
        .expect("the guidance state reads")
        .and_then(|state| state.of(meerkat::WORK_ORDER_GUIDANCE_SKILL).cloned())
}

fn guidance_status(session: &Session) -> Option<SessionGuidanceStatus> {
    guidance_record(session).map(|record| record.status)
}

const GIVEN_AT_BIRTH: SessionGuidanceStatus = SessionGuidanceStatus::Given {
    road: GuidanceRoad::Birth,
};
const GIVEN_AT_RUN_START: SessionGuidanceStatus = SessionGuidanceStatus::Given {
    road: GuidanceRoad::RunStart,
};
const AWAITING_RUN_START: SessionGuidanceStatus = SessionGuidanceStatus::Deferred {
    reason: GuidanceDeferReason::AwaitingRunStart,
};
const AWAITING_FIRST_RUN: SessionGuidanceStatus = SessionGuidanceStatus::Deferred {
    reason: GuidanceDeferReason::AwaitingFirstRun,
};

fn unavailable(reason: GuidanceUnavailableReason) -> Option<SessionGuidanceStatus> {
    Some(SessionGuidanceStatus::Unavailable { reason })
}

/// A session that ran one turn before its tools included the order tools.
async fn session_that_ran_without_the_order_tools(factory: &AgentFactory) -> Session {
    let mut before = factory
        .build_agent(build(None, false), &Config::default())
        .await
        .expect("the first build, without the order tools");
    before
        .run("a turn before".to_string().into())
        .await
        .unwrap();
    assert_eq!(guidance_record(before.session()), None);
    before.session().clone()
}

/// The registry supplies the actual rendering input. A matching key alone
/// cannot make a shortened rendering proof of full delivery.
#[tokio::test]
async fn the_delivery_proof_matches_the_complete_registered_skill() {
    use meerkat_core::skills::SkillSource;
    use meerkat_skills::renderer::render_injection_with_limit;

    let guidance = meerkat::work_order_product_guidance().expect("product guidance");
    let key = guidance.skill_key();
    let document = meerkat_skills::EmbeddedSkillSource::new()
        .load(&key)
        .await
        .expect("registered builtin");
    let full = render_injection_with_limit(&key, &document.body, usize::MAX);
    assert!(guidance.matches_rendering(&key, &full));
    let short = render_injection_with_limit(&key, &document.body, full.len() - 1);
    assert!(!guidance.matches_rendering(&key, &short));
}

/// A session born with the text reads given at birth, at the product's
/// current version and the digest of its text.
#[tokio::test]
async fn a_new_session_reads_given_at_birth_at_the_products_version_and_digest() {
    let temp = tempfile::tempdir().unwrap();
    let agent = factory(&temp)
        .build_agent(build(None, true), &Config::default())
        .await
        .unwrap();
    let record = guidance_record(agent.session()).expect("a record of the guidance");
    assert_eq!(record.status, GIVEN_AT_BIRTH);
    assert_eq!(
        record.version,
        u64::from(meerkat::WORK_ORDER_GUIDANCE_VERSION)
    );
    let current = meerkat::WORK_ORDER_GUIDANCE_VERSIONS
        .last()
        .expect("the version table has a row");
    assert_eq!(record.content_sha256, current.content_sha256);
}

/// A session whose builds never composed an order tool holds no guidance
/// state at all.
#[tokio::test]
async fn a_session_without_the_order_tools_holds_no_guidance_state() {
    let temp = tempfile::tempdir().unwrap();
    let factory = factory(&temp);
    let session = session_that_ran_without_the_order_tools(&factory).await;
    let agent = factory
        .build_agent(build(Some(session), false), &Config::default())
        .await
        .unwrap();
    assert_eq!(guidance_record(agent.session()), None);
    assert!(
        agent
            .session()
            .metadata()
            .get(meerkat_core::SESSION_GUIDANCE_STATE_KEY)
            .is_none()
    );
}

/// A session a build continues with the order tools reads deferred until its
/// first fresh run, and given at a run start after it; the run announces the
/// block as the typed skill activation it is, once.
#[tokio::test]
async fn a_continued_session_reads_deferred_until_its_first_fresh_run_and_given_after() {
    let temp = tempfile::tempdir().unwrap();
    let factory = factory(&temp);
    let session = session_that_ran_without_the_order_tools(&factory).await;
    let (tx, mut rx) = tokio::sync::mpsc::channel(1024);
    let mut after = factory
        .build_agent(
            AgentBuildConfig {
                event_tx: Some(tx),
                ..build(Some(session), true)
            },
            &Config::default(),
        )
        .await
        .unwrap();
    assert_eq!(guidance_status(after.session()), Some(AWAITING_RUN_START));

    after
        .run("the first run after".to_string().into())
        .await
        .unwrap();
    assert_eq!(guidance_status(after.session()), Some(GIVEN_AT_RUN_START));
    after
        .run("the second run after".to_string().into())
        .await
        .unwrap();
    assert_eq!(guidance_status(after.session()), Some(GIVEN_AT_RUN_START));

    let mut activations = Vec::new();
    while let Ok(event) = rx.try_recv() {
        if let AgentEvent::SkillsResolved { skills, .. } = event {
            activations.push(skills);
        }
    }
    assert_eq!(
        activations,
        vec![vec![guidance_key()]],
        "the block is announced once, as a skill activation"
    );
}

/// A session that the release before gave the text holds that release's
/// version of it. A build of this release owes it the text this release
/// holds: the session's record moves to this build's version and digest,
/// its next fresh run carries the text once, as one guidance block at the
/// head of its input, and the run after carries none.
///
/// The record planted here is the one a build of the release before wrote:
/// the version before this one, with that version's own digest from the
/// version table, given at birth.
#[tokio::test]
async fn a_session_that_holds_the_version_before_is_given_this_version_once() {
    let temp = tempfile::tempdir().unwrap();
    let factory = factory(&temp);
    let config = Config::default();
    let mut born = factory
        .build_agent(build(None, true), &config)
        .await
        .expect("a build with the order tools");
    born.run("a turn before the upgrade".to_string().into())
        .await
        .unwrap();
    let born_session = born.session().clone();
    assert_eq!(guidance_status(&born_session), Some(GIVEN_AT_BIRTH));

    let (before, this) = match meerkat::WORK_ORDER_GUIDANCE_VERSIONS {
        [.., before, this] => (before, this),
        other => panic!("the guidance has a version before this one: {other:?}"),
    };
    // The session as a store holds it, with its record rewritten there: the
    // session's own setter refuses this key to a raw write.
    let mut stored = serde_json::to_value(&born_session).expect("the session serializes");
    let record = stored["metadata"][meerkat_core::SESSION_GUIDANCE_STATE_KEY]["guidance"]
        .as_array_mut()
        .and_then(|records| {
            records
                .iter_mut()
                .find(|record| record["guidance"] == meerkat::WORK_ORDER_GUIDANCE_SKILL)
        })
        .expect("the record of the work order guidance");
    assert_eq!(record["version"], this.version);
    record["version"] = before.version.into();
    record["content_sha256"] = before.content_sha256.into();
    let session: Session = serde_json::from_value(stored).expect("the stored session reads");
    let planted = guidance_record(&session).expect("the planted record reads");
    assert_eq!(
        (
            planted.version,
            planted.content_sha256.as_str(),
            planted.status
        ),
        (
            u64::from(before.version),
            before.content_sha256,
            GIVEN_AT_BIRTH
        ),
        "the record as the release before wrote it"
    );

    let mut upgraded = factory
        .build_agent(build(Some(session), true), &config)
        .await
        .expect("a build of this release continues the session");
    let owed = guidance_record(upgraded.session()).expect("the record");
    assert_eq!(
        (owed.version, owed.content_sha256.as_str(), owed.status),
        (
            u64::from(this.version),
            this.content_sha256,
            AWAITING_RUN_START
        ),
        "the build owes the session this release's text"
    );
    assert_eq!(
        guidance_blocks_per_user_message(upgraded.session()),
        vec![0],
        "a build gives nothing: only a fresh run start does"
    );

    upgraded
        .run("the first run after the upgrade".to_string().into())
        .await
        .unwrap();
    assert_eq!(
        guidance_blocks_per_user_message(upgraded.session()),
        vec![0, 1],
        "the first fresh run carries the text once"
    );
    let given = upgraded
        .session()
        .messages()
        .iter()
        .rev()
        .find_map(|message| match message {
            Message::User(user) => Some(user),
            _ => None,
        })
        .expect("the run's user message");
    let states_this_version = format!("Work order guidance, version {}.", this.version);
    assert!(
        matches!(
            given.content.first(),
            Some(ContentBlock::SkillContext { skill_key, text })
                if *skill_key == guidance_key()
                    && text
                        .split_whitespace()
                        .collect::<Vec<_>>()
                        .join(" ")
                        .contains(&states_this_version)
        ),
        "the block is the head of the run's input and holds this release's text"
    );
    assert_eq!(
        guidance_status(upgraded.session()),
        Some(GIVEN_AT_RUN_START)
    );

    upgraded
        .run("the second run after the upgrade".to_string().into())
        .await
        .unwrap();
    assert_eq!(
        guidance_blocks_per_user_message(upgraded.session()),
        vec![0, 1, 0],
        "the run after carries none: the text is given once"
    );
}

/// A session that was owed the text and never given it is no longer owed it
/// once a build composes no order tool; nothing reaches its runs.
#[tokio::test]
async fn a_build_that_loses_the_order_tools_owes_nothing() {
    let temp = tempfile::tempdir().unwrap();
    let factory = factory(&temp);
    let config = Config::default();
    let session = session_that_ran_without_the_order_tools(&factory).await;
    let owed = factory
        .build_agent(build(Some(session), true), &config)
        .await
        .unwrap();
    assert_eq!(guidance_status(owed.session()), Some(AWAITING_RUN_START));

    let mut without = factory
        .build_agent(build(Some(owed.session().clone()), false), &config)
        .await
        .unwrap();
    assert_eq!(
        guidance_status(without.session()),
        Some(SessionGuidanceStatus::NotApplicable)
    );
    without.run("a run".to_string().into()).await.unwrap();
    assert_eq!(
        guidance_blocks_per_user_message(without.session()),
        vec![0, 0]
    );
}

// ---------------------------------------------------------------------------
// A build that mounts the order tools and shows the model none of them. A
// mob profile's `tools.deny` reaches a build as a declared tool restriction:
// the names it denies may not run and leave the tool list the model is sent.
// A spawned session holds for life the ceiling its spawner handed it, and is
// shown no tool outside it whatever its own build allows. The text tells an
// agent how to use the order tools, so a session that is shown none of the
// nine is not given it; one that is shown any of them is.
// ---------------------------------------------------------------------------

/// `build` with a declared restriction that denies `names`, as a mob
/// profile's `tools.deny` reaches a build.
fn denying(build: AgentBuildConfig, names: &[&'static str]) -> AgentBuildConfig {
    AgentBuildConfig {
        declared_tool_restriction: Some(meerkat_core::ops::DeclaredToolRestriction {
            declared_by: "profile 'worker'".to_string(),
            enabled_families: vec!["workgraph".to_string()],
            read_only: false,
            deny: names.iter().copied().collect(),
            vocabulary: std::collections::BTreeMap::new(),
            deferred_mcp_servers: std::collections::BTreeSet::new(),
        }),
        ..build
    }
}

/// The work order tools the agent's model is shown, in catalog order.
fn shown_order_tools(agent: &meerkat::DynAgent) -> Vec<&'static str> {
    let shown = agent.visible_tool_defs();
    meerkat::work_order_tool_names()
        .into_iter()
        .filter(|name| shown.iter().any(|tool| tool.name == *name))
        .collect()
}

/// Whether the agent's model is shown the WorkGraph item tools.
fn shown_item_tools(agent: &meerkat::DynAgent) -> bool {
    agent
        .visible_tool_defs()
        .iter()
        .any(|tool| tool.name == "workgraph_get")
}

/// A new session whose build mounts the order tools and denies all nine is
/// shown none of them and is not told how to use them: not in its first
/// prompt, not at a run, and it holds no guidance state. The other WorkGraph
/// tools are shown as before.
#[tokio::test]
async fn a_new_session_that_is_shown_no_order_tool_is_given_no_guidance() {
    let temp = tempfile::tempdir().unwrap();
    let mut agent = factory(&temp)
        .build_agent(
            denying(build(None, true), &meerkat::work_order_tool_names()),
            &Config::default(),
        )
        .await
        .expect("a build that denies the nine order tools");
    assert_eq!(shown_order_tools(&agent), Vec::<&str>::new());
    assert!(shown_item_tools(&agent), "the item tools are not denied");
    assert!(
        !first_prompt(agent.session()).contains(GUIDANCE_SENTENCE),
        "the first prompt does not hold the guidance"
    );
    assert_eq!(guidance_record(agent.session()), None);
    assert!(
        agent
            .session()
            .session_metadata()
            .unwrap()
            .tooling
            .active_skills
            .is_none_or(|skills| !skills.contains(&guidance_key())),
        "the build does not record the guidance among the session's skills"
    );

    agent.run("one turn".to_string().into()).await.unwrap();
    assert_eq!(
        guidance_blocks_per_user_message(agent.session()),
        vec![0],
        "no guidance block reaches a session that is shown no order tool"
    );
    assert_eq!(guidance_record(agent.session()), None);
}

/// A spec-pinned build, as a mob builds its members, owes a new session the
/// text at its first fresh run. Where the build shows the model none of the
/// order tools, nothing is owed: the session holds no record and its first
/// run carries no guidance block.
#[tokio::test]
async fn a_spec_pinned_new_session_that_is_shown_no_order_tool_is_owed_nothing() {
    let temp = tempfile::tempdir().unwrap();
    let mut agent = factory(&temp)
        .build_agent(
            denying(
                AgentBuildConfig {
                    host_prompt_sections: meerkat_core::service::HostPromptSections::SpecPinned,
                    ..build(None, true)
                },
                &meerkat::work_order_tool_names(),
            ),
            &Config::default(),
        )
        .await
        .expect("a spec-pinned build that denies the nine order tools");
    assert_eq!(shown_order_tools(&agent), Vec::<&str>::new());
    assert!(!first_prompt(agent.session()).contains(GUIDANCE_SENTENCE));
    assert_eq!(guidance_record(agent.session()), None);

    agent.run("the first run".to_string().into()).await.unwrap();
    assert_eq!(guidance_blocks_per_user_message(agent.session()), vec![0]);
    assert_eq!(guidance_record(agent.session()), None);
}

/// A session that ran before its host offered the order tools, continued by
/// a build that mounts them and denies all nine: the session is owed nothing,
/// a later build of it owes nothing either, and no fresh run carries a
/// guidance block.
#[tokio::test]
async fn a_continued_session_that_is_shown_no_order_tool_is_given_no_guidance() {
    let temp = tempfile::tempdir().unwrap();
    let factory = factory(&temp);
    let config = Config::default();
    let nine = meerkat::work_order_tool_names();
    let session = session_that_ran_without_the_order_tools(&factory).await;
    let mut after = factory
        .build_agent(denying(build(Some(session), true), &nine), &config)
        .await
        .expect("the build that continues the session and denies the nine");
    assert_eq!(shown_order_tools(&after), Vec::<&str>::new());
    assert_eq!(guidance_record(after.session()), None);
    after
        .run("the first run after".to_string().into())
        .await
        .unwrap();
    assert_eq!(
        guidance_blocks_per_user_message(after.session()),
        vec![0, 0],
        "the first fresh run carries no guidance block"
    );
    assert_eq!(guidance_record(after.session()), None);

    let mut later = factory
        .build_agent(
            denying(build(Some(after.session().clone()), true), &nine),
            &config,
        )
        .await
        .expect("a later build of the same session");
    assert_eq!(guidance_record(later.session()), None);
    later
        .run("a run of a later build".to_string().into())
        .await
        .unwrap();
    assert_eq!(
        guidance_blocks_per_user_message(later.session()),
        vec![0, 0, 0]
    );
}

/// A session that was owed the text and never given it is no longer owed it
/// once a build shows it none of the order tools; nothing reaches its runs.
#[tokio::test]
async fn a_build_that_shows_no_order_tool_owes_nothing() {
    let temp = tempfile::tempdir().unwrap();
    let factory = factory(&temp);
    let config = Config::default();
    let session = session_that_ran_without_the_order_tools(&factory).await;
    let owed = factory
        .build_agent(build(Some(session), true), &config)
        .await
        .unwrap();
    assert_eq!(guidance_status(owed.session()), Some(AWAITING_RUN_START));

    let mut hidden = factory
        .build_agent(
            denying(
                build(Some(owed.session().clone()), true),
                &meerkat::work_order_tool_names(),
            ),
            &config,
        )
        .await
        .unwrap();
    assert_eq!(
        guidance_status(hidden.session()),
        Some(SessionGuidanceStatus::NotApplicable)
    );
    hidden.run("a run".to_string().into()).await.unwrap();
    assert_eq!(
        guidance_blocks_per_user_message(hidden.session()),
        vec![0, 0]
    );
}

/// An allow list hides what it does not name. A build whose launch policy
/// admits the item tools by name and no order tool shows the model none of
/// the nine, and its session is given nothing.
#[tokio::test]
async fn a_session_whose_allow_list_names_no_order_tool_is_given_no_guidance() {
    let temp = tempfile::tempdir().unwrap();
    let mut agent = factory(&temp)
        .build_agent(
            AgentBuildConfig {
                tool_access_policy: Some(meerkat::ToolAccessPolicy::AllowList(
                    ["workgraph_get", "workgraph_list"].into_iter().collect(),
                )),
                ..build(None, true)
            },
            &Config::default(),
        )
        .await
        .expect("a build whose allow list names two item tools");
    assert_eq!(shown_order_tools(&agent), Vec::<&str>::new());
    assert!(shown_item_tools(&agent));
    assert!(!first_prompt(agent.session()).contains(GUIDANCE_SENTENCE));
    agent.run("one turn".to_string().into()).await.unwrap();
    assert_eq!(guidance_blocks_per_user_message(agent.session()), vec![0]);
    assert_eq!(guidance_record(agent.session()), None);
}

/// A build that denies eight of the nine still shows the model one order
/// tool, and its session is told how to use what it has: a new session in
/// its first prompt, a continued one at its first fresh run.
#[tokio::test]
async fn a_session_that_is_shown_one_order_tool_is_given_the_guidance() {
    let temp = tempfile::tempdir().unwrap();
    let factory = factory(&temp);
    let config = Config::default();
    let nine = meerkat::work_order_tool_names();
    let (shown, denied) = nine.split_last().expect("nine order tools");

    let agent = factory
        .build_agent(denying(build(None, true), denied), &config)
        .await
        .expect("a build that denies eight of the nine");
    assert_eq!(shown_order_tools(&agent), vec![*shown]);
    assert!(first_prompt(agent.session()).contains(GUIDANCE_SENTENCE));
    assert_eq!(guidance_status(agent.session()), Some(GIVEN_AT_BIRTH));

    let session = session_that_ran_without_the_order_tools(&factory).await;
    let mut after = factory
        .build_agent(denying(build(Some(session), true), denied), &config)
        .await
        .expect("the build that continues a session and denies eight");
    assert_eq!(shown_order_tools(&after), vec![*shown]);
    assert_eq!(guidance_status(after.session()), Some(AWAITING_RUN_START));
    after
        .run("the first run after".to_string().into())
        .await
        .unwrap();
    assert_eq!(
        guidance_blocks_per_user_message(after.session()),
        vec![0, 1],
        "the first fresh run carries the guidance once"
    );
    assert_eq!(guidance_status(after.session()), Some(GIVEN_AT_RUN_START));
}

/// How an inherited ceiling leaves out the nine order tools.
#[derive(Debug, Clone, Copy)]
enum CeilingWithoutTheOrderTools {
    /// An allow list of every other tool its spawner was shown: the form in
    /// which an agent's spawn hands a member its tools.
    AllowsTheRest,
    /// A deny list of the nine.
    DeniesThem,
}

/// `session` with an inherited ceiling that leaves out the nine order tools
/// in its stored tool visibility state, as a spawned session holds for life
/// the ceiling its spawner handed it. The ceiling's witnesses are the
/// provenance of the tools it names, read from a build that shows them all.
async fn under_a_ceiling_without_the_order_tools(
    factory: &AgentFactory,
    session: &Session,
    ceiling: CeilingWithoutTheOrderTools,
) -> Session {
    let nine = meerkat::work_order_tool_names();
    let reference = factory
        .build_agent(build(None, true), &Config::default())
        .await
        .expect("a build that shows the order tools");
    let reference_tools = reference.visible_tool_defs();
    let named = reference_tools
        .iter()
        .filter(|tool| {
            let order_tool = nine.iter().any(|name| tool.name == *name);
            match ceiling {
                CeilingWithoutTheOrderTools::DeniesThem => order_tool,
                CeilingWithoutTheOrderTools::AllowsTheRest => !order_tool,
            }
        })
        .collect::<Vec<_>>();
    match ceiling {
        CeilingWithoutTheOrderTools::DeniesThem => assert_eq!(named.len(), nine.len()),
        CeilingWithoutTheOrderTools::AllowsTheRest => assert!(!named.is_empty()),
    }
    let names = named
        .iter()
        .map(|tool| tool.name.clone())
        .collect::<meerkat_core::ToolNameSet>();
    let witnesses = named
        .iter()
        .map(|tool| {
            (
                tool.name.clone(),
                meerkat_core::ToolVisibilityWitness {
                    last_seen_provenance: tool.provenance.clone(),
                },
            )
        })
        .collect::<std::collections::BTreeMap<meerkat_core::ToolName, _>>();

    let mut value = serde_json::to_value(session).unwrap();
    let metadata = value
        .get_mut("metadata")
        .and_then(|metadata| metadata.as_object_mut())
        .expect("a session serializes its metadata map");
    let mut state: meerkat_core::SessionToolVisibilityState = metadata
        .get(meerkat_core::SESSION_TOOL_VISIBILITY_STATE_KEY)
        .map(|stored| serde_json::from_value(stored.clone()).unwrap())
        .unwrap_or_default();
    state.inherited_base_filter = match ceiling {
        CeilingWithoutTheOrderTools::DeniesThem => meerkat_core::ToolFilter::Deny(names),
        CeilingWithoutTheOrderTools::AllowsTheRest => meerkat_core::ToolFilter::Allow(names),
    };
    state.filter_witnesses.extend(witnesses);
    metadata.insert(
        meerkat_core::SESSION_TOOL_VISIBILITY_STATE_KEY.to_string(),
        serde_json::to_value(&state).unwrap(),
    );
    serde_json::from_value(value).unwrap()
}

/// A session whose inherited ceiling leaves out the nine order tools is shown
/// none of them on a build that mounts them and restricts nothing itself. It
/// is not told how to use them: it holds no record, its next fresh run
/// carries no guidance block, and a later build of it owes nothing either.
#[tokio::test]
async fn a_continued_session_whose_inherited_ceiling_shows_no_order_tool_is_given_no_guidance() {
    let temp = tempfile::tempdir().unwrap();
    let factory = factory(&temp);
    let config = Config::default();
    for ceiling in [
        CeilingWithoutTheOrderTools::AllowsTheRest,
        CeilingWithoutTheOrderTools::DeniesThem,
    ] {
        let ran = session_that_ran_without_the_order_tools(&factory).await;
        let session = under_a_ceiling_without_the_order_tools(&factory, &ran, ceiling).await;

        let mut after = factory
            .build_agent(build(Some(session), true), &config)
            .await
            .expect("the build that continues the session under its ceiling");
        assert_eq!(shown_order_tools(&after), Vec::<&str>::new(), "{ceiling:?}");
        assert!(
            shown_item_tools(&after),
            "the ceiling leaves the item tools ({ceiling:?})"
        );
        assert_eq!(guidance_record(after.session()), None, "{ceiling:?}");
        after
            .run("the first run after".to_string().into())
            .await
            .unwrap();
        assert_eq!(
            guidance_blocks_per_user_message(after.session()),
            vec![0, 0],
            "the first fresh run carries no guidance block ({ceiling:?})"
        );
        assert_eq!(guidance_record(after.session()), None, "{ceiling:?}");
        assert_eq!(shown_order_tools(&after), Vec::<&str>::new(), "{ceiling:?}");

        let later = factory
            .build_agent(build(Some(after.session().clone()), true), &config)
            .await
            .expect("a later build of the same session");
        assert_eq!(shown_order_tools(&later), Vec::<&str>::new(), "{ceiling:?}");
        assert_eq!(guidance_record(later.session()), None, "{ceiling:?}");
    }
}

/// A new session that is handed such a ceiling by the build that creates it,
/// as a spawned member is handed its spawner's, is shown none of the order
/// tools and is not told how to use them: not in its first prompt, not at
/// its first run, and it holds no record. The same holds where its first
/// prompt is pinned to the member's spec, as a mob builds its members.
#[tokio::test]
async fn a_new_session_handed_a_ceiling_that_shows_no_order_tool_is_given_no_guidance() {
    let temp = tempfile::tempdir().unwrap();
    let factory = factory(&temp);
    let config = Config::default();
    let ran = session_that_ran_without_the_order_tools(&factory).await;
    for ceiling in [
        CeilingWithoutTheOrderTools::AllowsTheRest,
        CeilingWithoutTheOrderTools::DeniesThem,
    ] {
        let holder = under_a_ceiling_without_the_order_tools(&factory, &ran, ceiling).await;
        let meerkat_core::InheritedVisibilityEvidence::Ceiling(handoff) =
            meerkat_core::InheritedVisibilityEvidence::from_committed_session(&holder)
                .expect("the stored ceiling reads")
        else {
            panic!("the session holds an inherited ceiling");
        };

        for host_prompt_sections in [
            meerkat_core::service::HostPromptSections::Full,
            meerkat_core::service::HostPromptSections::SpecPinned,
        ] {
            let case = format!("{ceiling:?}, {host_prompt_sections:?}");
            let mut agent = factory
                .build_agent(
                    AgentBuildConfig {
                        host_prompt_sections,
                        initial_tool_visibility_state: Some(handoff.clone()),
                        ..build(None, true)
                    },
                    &config,
                )
                .await
                .expect("a build that creates a session under a handed ceiling");
            assert_eq!(shown_order_tools(&agent), Vec::<&str>::new(), "{case}");
            assert!(
                shown_item_tools(&agent),
                "the ceiling leaves the item tools ({case})"
            );
            assert!(
                !first_prompt(agent.session()).contains(GUIDANCE_SENTENCE),
                "{case}"
            );
            assert_eq!(guidance_record(agent.session()), None, "{case}");
            agent.run("a first run".to_string().into()).await.unwrap();
            assert_eq!(
                guidance_blocks_per_user_message(agent.session()),
                vec![0],
                "{case}"
            );
            assert_eq!(guidance_record(agent.session()), None, "{case}");
        }
    }
}

/// A session that holds the text keeps it when a later build shows it none
/// of the order tools. Nothing is taken out of its first prompt or its
/// history, its record stays as given, and nothing is given a second time.
#[tokio::test]
async fn a_session_that_holds_the_text_keeps_it_when_a_build_shows_no_order_tool() {
    let temp = tempfile::tempdir().unwrap();
    let factory = factory(&temp);
    let config = Config::default();
    let nine = meerkat::work_order_tool_names();

    // Given at birth: the text is in the first prompt.
    let mut born = factory
        .build_agent(build(None, true), &config)
        .await
        .unwrap();
    born.run("a first run".to_string().into()).await.unwrap();
    let prompt_before = first_prompt(born.session());
    assert!(prompt_before.contains(GUIDANCE_SENTENCE));
    assert_eq!(guidance_status(born.session()), Some(GIVEN_AT_BIRTH));
    let mut hidden = factory
        .build_agent(
            denying(build(Some(born.session().clone()), true), &nine),
            &config,
        )
        .await
        .expect("a build that continues the session and denies the nine");
    assert_eq!(shown_order_tools(&hidden), Vec::<&str>::new());
    assert_eq!(
        first_prompt(hidden.session()),
        prompt_before,
        "the first prompt is not rewritten"
    );
    assert_eq!(guidance_status(hidden.session()), Some(GIVEN_AT_BIRTH));
    hidden
        .run("a run under the deny".to_string().into())
        .await
        .unwrap();
    assert_eq!(first_prompt(hidden.session()), prompt_before);
    assert_eq!(
        guidance_blocks_per_user_message(hidden.session()),
        vec![0, 0]
    );
    assert_eq!(guidance_status(hidden.session()), Some(GIVEN_AT_BIRTH));

    // Given at a run start: the text is one block of the history.
    let session = session_that_ran_without_the_order_tools(&factory).await;
    let mut given = factory
        .build_agent(build(Some(session), true), &config)
        .await
        .unwrap();
    given
        .run("the giving run".to_string().into())
        .await
        .unwrap();
    assert_eq!(
        guidance_blocks_per_user_message(given.session()),
        vec![0, 1]
    );
    assert_eq!(guidance_status(given.session()), Some(GIVEN_AT_RUN_START));
    let mut hidden = factory
        .build_agent(
            denying(build(Some(given.session().clone()), true), &nine),
            &config,
        )
        .await
        .expect("a build that continues the session and denies the nine");
    assert_eq!(shown_order_tools(&hidden), Vec::<&str>::new());
    assert_eq!(guidance_status(hidden.session()), Some(GIVEN_AT_RUN_START));
    hidden
        .run("a run under the deny".to_string().into())
        .await
        .unwrap();
    assert_eq!(
        guidance_blocks_per_user_message(hidden.session()),
        vec![0, 1, 0],
        "the block stays where it was given and no second one is added"
    );
    assert_eq!(guidance_status(hidden.session()), Some(GIVEN_AT_RUN_START));
}

/// A session that was told nothing while its build showed it none of the
/// order tools is owed the text by the first build that shows them, and is
/// given it once at its next fresh run: from no record, and from
/// `not_applicable`.
#[tokio::test]
async fn a_session_whose_later_build_shows_the_order_tools_is_given_the_guidance_then() {
    let temp = tempfile::tempdir().unwrap();
    let factory = factory(&temp);
    let config = Config::default();
    let nine = meerkat::work_order_tool_names();

    // Created under the deny: no record.
    let mut hidden = factory
        .build_agent(denying(build(None, true), &nine), &config)
        .await
        .unwrap();
    hidden
        .run("a run under the deny".to_string().into())
        .await
        .unwrap();
    assert_eq!(guidance_record(hidden.session()), None);
    let mut shown = factory
        .build_agent(build(Some(hidden.session().clone()), true), &config)
        .await
        .expect("a build that continues the session without the deny");
    assert_eq!(shown_order_tools(&shown), nine);
    assert_eq!(guidance_status(shown.session()), Some(AWAITING_RUN_START));
    shown
        .run("the first run after".to_string().into())
        .await
        .unwrap();
    assert_eq!(
        guidance_blocks_per_user_message(shown.session()),
        vec![0, 1]
    );
    assert_eq!(guidance_status(shown.session()), Some(GIVEN_AT_RUN_START));

    // Owed, then not applicable under the deny, then shown again.
    let session = session_that_ran_without_the_order_tools(&factory).await;
    let owed = factory
        .build_agent(build(Some(session), true), &config)
        .await
        .unwrap();
    let not_applicable = factory
        .build_agent(
            denying(build(Some(owed.session().clone()), true), &nine),
            &config,
        )
        .await
        .unwrap();
    assert_eq!(
        guidance_status(not_applicable.session()),
        Some(SessionGuidanceStatus::NotApplicable)
    );
    let mut shown = factory
        .build_agent(build(Some(not_applicable.session().clone()), true), &config)
        .await
        .expect("a build that continues the session without the deny");
    assert_eq!(shown_order_tools(&shown), nine);
    assert_eq!(guidance_status(shown.session()), Some(AWAITING_RUN_START));
    shown
        .run("the first run after".to_string().into())
        .await
        .unwrap();
    assert_eq!(
        guidance_blocks_per_user_message(shown.session()),
        vec![0, 1]
    );
    assert_eq!(guidance_status(shown.session()), Some(GIVEN_AT_RUN_START));
}

/// On a governed runtime that lift tells the session nothing. A session
/// created while its build denied the nine existed before the text was due,
/// so the build that shows it the tools reads unavailable, governed host; on
/// a runtime that is not governed the same build owes the text.
#[tokio::test]
async fn a_governed_runtime_tells_a_session_nothing_when_its_deny_is_lifted() {
    let temp = tempfile::tempdir().unwrap();
    let factory = factory(&temp);
    let config = Config::default();
    let nine = meerkat::work_order_tool_names();
    for governed in [true, false] {
        let created = factory
            .build_agent(
                denying(session_owned_build(Session::new(), governed).await, &nine),
                &config,
            )
            .await
            .expect("a build that creates the session under the deny");
        assert_eq!(shown_order_tools(&created), Vec::<&str>::new());
        assert!(!first_prompt(created.session()).contains(GUIDANCE_SENTENCE));
        assert_eq!(guidance_record(created.session()), None);

        let lifted = factory
            .build_agent(
                session_owned_build(created.session().clone(), governed).await,
                &config,
            )
            .await
            .expect("a build that continues the session without the deny");
        assert_eq!(shown_order_tools(&lifted), nine);
        assert_eq!(
            guidance_status(lifted.session()),
            if governed {
                unavailable(GuidanceUnavailableReason::GovernedHost)
            } else {
                Some(AWAITING_RUN_START)
            },
            "governed: {governed}"
        );
    }
}
#[tokio::test]
async fn a_spec_pinned_new_session_keeps_its_prompt_and_is_given_the_text_at_its_first_run() {
    let temp = tempfile::tempdir().unwrap();
    let mut agent = factory(&temp)
        .build_agent(
            AgentBuildConfig {
                host_prompt_sections: meerkat_core::service::HostPromptSections::SpecPinned,
                ..build(None, true)
            },
            &Config::default(),
        )
        .await
        .unwrap();
    assert!(!first_prompt(agent.session()).contains(GUIDANCE_SENTENCE));
    assert_eq!(guidance_status(agent.session()), Some(AWAITING_FIRST_RUN));

    agent.run("the first run".to_string().into()).await.unwrap();
    assert_eq!(guidance_blocks_per_user_message(agent.session()), vec![1]);
    assert_eq!(guidance_status(agent.session()), Some(GIVEN_AT_RUN_START));
}

/// A prefix can include a caller's byte-limited skill block but end before
/// the run that first received the complete guidance. The full fork and the
/// prefix must not inherit the same delivery fact.
#[tokio::test]
async fn a_fork_that_keeps_only_a_shorter_rendering_is_owed_the_guidance() {
    let temp = tempfile::tempdir().unwrap();
    let factory = factory(&temp);
    let config = Config::default();
    let mut before = factory
        .build_agent(build(None, false), &config)
        .await
        .unwrap();
    before
        .run(meerkat_core::ContentInput::Blocks(vec![
            ContentBlock::SkillContext {
                skill_key: guidance_key(),
                text: "[truncated]".into(),
            },
            ContentBlock::Text {
                text: "before order tools".into(),
            },
        ]))
        .await
        .unwrap();
    let prefix = before.session().messages().len();
    assert_eq!(guidance_blocks_per_user_message(before.session()), vec![1]);
    assert!(guidance_record(before.session()).is_none());

    let mut after = factory
        .build_agent(build(Some(before.session().clone()), true), &config)
        .await
        .unwrap();
    after.run("giving turn".to_owned().into()).await.unwrap();
    assert_eq!(guidance_status(after.session()), Some(GIVEN_AT_RUN_START));
    assert_eq!(
        guidance_blocks_per_user_message(after.session()),
        vec![1, 1]
    );
    let restored: Session =
        serde_json::from_slice(&serde_json::to_vec(after.session()).unwrap()).unwrap();
    assert_eq!(guidance_status(&restored.fork()), Some(GIVEN_AT_RUN_START));
    assert_eq!(
        guidance_status(&restored.fork_at(prefix)),
        Some(AWAITING_FIRST_RUN)
    );
}

/// A fork that carried the text is a session its first build continues.
/// The session service commits the source's session metadata onto a fork
/// before the fork is built, and the factory refuses a resumed session
/// without it, so no build creates a session that already holds the text.
/// The fork's first build keeps the record as given and the fork's first
/// run carries no second text, with a pinned first prompt too.
#[tokio::test]
async fn a_fork_that_carried_the_text_is_given_nothing_again_by_its_first_build_and_run() {
    let temp = tempfile::tempdir().unwrap();
    let factory = factory(&temp);
    let config = Config::default();
    let pinned = |session: Option<Session>| AgentBuildConfig {
        host_prompt_sections: meerkat_core::service::HostPromptSections::SpecPinned,
        ..build(session, true)
    };
    let mut source = factory.build_agent(pinned(None), &config).await.unwrap();
    source
        .run("the giving run".to_string().into())
        .await
        .unwrap();
    assert_eq!(guidance_blocks_per_user_message(source.session()), vec![1]);

    let bare = source.session().fork();
    assert_eq!(guidance_status(&bare), Some(GIVEN_AT_RUN_START));
    let refused = factory
        .build_agent(pinned(Some(bare.clone())), &config)
        .await
        .err()
        .expect("a fork without its source's session metadata is not built");
    assert!(
        refused
            .to_string()
            .contains("missing durable session metadata"),
        "the refusal names the missing session metadata: {refused}"
    );

    let mut fork = bare;
    fork.set_session_metadata(
        source
            .session()
            .session_metadata()
            .expect("the source's session metadata"),
    )
    .expect("the fork takes its source's session metadata");
    let mut forked = factory
        .build_agent(pinned(Some(fork)), &config)
        .await
        .expect("the fork's first build");
    assert_eq!(
        guidance_status(forked.session()),
        Some(GIVEN_AT_RUN_START),
        "the fork's first build continues a session and keeps what it holds"
    );
    forked
        .run("the fork's first run".to_string().into())
        .await
        .unwrap();
    assert_eq!(
        guidance_blocks_per_user_message(forked.session()),
        vec![1, 0],
        "the fork is given no second text"
    );
    assert_eq!(guidance_status(forked.session()), Some(GIVEN_AT_RUN_START));
}

/// A skill engine that holds no skill.
struct EmptySkillEngine;

// The mock mirrors the `SkillEngine` trait's `-> impl Future + Send` method
// shapes verbatim.
#[allow(clippy::manual_async_fn)]
impl SkillEngine for EmptySkillEngine {
    fn inventory_section(
        &self,
    ) -> impl std::future::Future<Output = Result<String, SkillError>> + Send {
        async move { Ok(String::new()) }
    }

    fn resolve_and_render(
        &self,
        keys: &[SkillKey],
    ) -> impl std::future::Future<Output = Result<Vec<ResolvedSkill>, SkillError>> + Send {
        let missing = keys.first().cloned().unwrap_or_else(guidance_key);
        async move { Err(SkillError::NotFound { key: missing }) }
    }

    fn collections(
        &self,
    ) -> impl std::future::Future<Output = Result<Vec<SkillCollection>, SkillError>> + Send {
        async move { Ok(Vec::new()) }
    }

    fn list_skills(
        &self,
        _filter: &SkillFilter,
    ) -> impl std::future::Future<Output = Result<Vec<SkillDescriptor>, SkillError>> + Send {
        async move { Ok(Vec::new()) }
    }

    fn quarantined_diagnostics(
        &self,
    ) -> impl std::future::Future<
        Output = Result<Vec<meerkat_core::skills::SkillQuarantineDiagnostic>, SkillError>,
    > + Send {
        async move { Ok(Vec::new()) }
    }

    fn health_snapshot(
        &self,
    ) -> impl std::future::Future<
        Output = Result<meerkat_core::skills::SourceHealthSnapshot, SkillError>,
    > + Send {
        async move { Ok(meerkat_core::skills::SourceHealthSnapshot::default()) }
    }

    fn list_artifacts(
        &self,
        key: &SkillKey,
    ) -> impl std::future::Future<
        Output = Result<Vec<meerkat_core::skills::SkillArtifact>, SkillError>,
    > + Send {
        let missing = key.clone();
        async move { Err(SkillError::NotFound { key: missing }) }
    }

    fn read_artifact(
        &self,
        key: &SkillKey,
        _artifact_path: &str,
    ) -> impl std::future::Future<
        Output = Result<meerkat_core::skills::SkillArtifactContent, SkillError>,
    > + Send {
        let missing = key.clone();
        async move { Err(SkillError::NotFound { key: missing }) }
    }

    fn invoke_function(
        &self,
        key: &SkillKey,
        _function_name: &meerkat_core::skills::SkillFunctionName,
        _arguments: meerkat_core::event::ToolCallArguments,
    ) -> impl std::future::Future<
        Output = Result<meerkat_core::skills::SkillFunctionOutput, SkillError>,
    > + Send {
        let missing = key.clone();
        async move { Err(SkillError::NotFound { key: missing }) }
    }
}

/// A text the build's skill engine does not hold fails neither the build nor
/// a run: a new session is built without it and owed it, its first run goes
/// on without a block, and the session then reads unavailable, unresolved.
#[tokio::test]
async fn a_text_that_does_not_resolve_fails_no_build_and_no_run() {
    let temp = tempfile::tempdir().unwrap();
    let mut agent = factory(&temp)
        .build_agent(
            AgentBuildConfig {
                skill_engine_override: Some(Arc::new(SkillRuntime::new(Arc::new(
                    EmptySkillEngine,
                )))),
                ..build(None, true)
            },
            &Config::default(),
        )
        .await
        .expect("a build whose engine does not hold the text");
    assert!(!first_prompt(agent.session()).contains(GUIDANCE_SENTENCE));
    assert_eq!(guidance_status(agent.session()), Some(AWAITING_FIRST_RUN));

    agent
        .run("a run".to_string().into())
        .await
        .expect("the run goes on without the text");
    assert_eq!(guidance_blocks_per_user_message(agent.session()), vec![0]);
    assert_eq!(
        guidance_status(agent.session()),
        unavailable(GuidanceUnavailableReason::Unresolved)
    );
}

/// A byte-limited rendering, even one explicitly preloaded by key, is not
/// evidence that the member received the version's complete guidance.
#[tokio::test]
async fn a_truncated_preload_never_acknowledges_the_full_guidance() {
    let temp = tempfile::tempdir().unwrap();
    let mut config = Config::default();
    config.skills.max_injection_bytes = 128;
    for explicit in [false, true] {
        let mut agent = factory(&temp)
            .build_agent(
                AgentBuildConfig {
                    preload_skills: explicit.then(|| vec![guidance_key()]),
                    ..build(None, true)
                },
                &config,
            )
            .await
            .unwrap();
        assert_eq!(guidance_status(agent.session()), Some(AWAITING_FIRST_RUN));
        agent.run("first run".to_string().into()).await.unwrap();
        assert_eq!(guidance_blocks_per_user_message(agent.session()), vec![0]);
        assert_eq!(
            guidance_status(agent.session()),
            unavailable(GuidanceUnavailableReason::Unresolved)
        );
    }
}

#[tokio::test]
async fn a_continued_session_does_not_acknowledge_a_truncated_rendering() {
    let temp = tempfile::tempdir().unwrap();
    let factory = factory(&temp);
    let session = session_that_ran_without_the_order_tools(&factory).await;
    let mut config = Config::default();
    config.skills.max_injection_bytes = 128;
    let mut agent = factory
        .build_agent(build(Some(session), true), &config)
        .await
        .unwrap();
    assert_eq!(guidance_status(agent.session()), Some(AWAITING_RUN_START));
    agent.run("fresh run".to_string().into()).await.unwrap();
    assert_eq!(
        guidance_blocks_per_user_message(agent.session()),
        vec![0, 0]
    );
    assert_eq!(
        guidance_status(agent.session()),
        unavailable(GuidanceUnavailableReason::Unresolved)
    );
}

/// A build with skills off has no engine to resolve the text: its session
/// reads unavailable with that reason, and its runs go on.
#[tokio::test]
async fn a_build_with_skills_off_reads_skills_unavailable() {
    let temp = tempfile::tempdir().unwrap();
    let mut config = Config::default();
    config.skills.enabled = false;
    let mut agent = factory(&temp)
        .build_agent(build(None, true), &config)
        .await
        .expect("a build with skills off");
    assert!(!first_prompt(agent.session()).contains(GUIDANCE_SENTENCE));
    assert_eq!(
        guidance_status(agent.session()),
        unavailable(GuidanceUnavailableReason::SkillsUnavailable)
    );
    agent.run("a run".to_string().into()).await.unwrap();
    assert_eq!(guidance_blocks_per_user_message(agent.session()), vec![0]);
    assert_eq!(
        guidance_status(agent.session()),
        unavailable(GuidanceUnavailableReason::SkillsUnavailable)
    );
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

/// A build of `session` on a runtime that owns it, governed or not.
async fn session_owned_build(session: Session, governed: bool) -> AgentBuildConfig {
    let runtime = meerkat_runtime::MeerkatMachine::ephemeral();
    let mut bindings = runtime
        .prepare_bindings(session.id().clone())
        .await
        .expect("session runtime bindings");
    if governed {
        bindings = bindings.__with_configured_mcp_attachment(Arc::new(AllowConfigured));
    }
    AgentBuildConfig {
        runtime_build_mode: RuntimeBuildMode::SessionOwned(bindings),
        ..build(Some(session), true)
    }
}

/// A governed runtime adds nothing to a turn of a session that already
/// exists: the session reads unavailable, governed host, and holds no block.
/// The same session on a runtime that is not governed is owed the text, and
/// a session a governed runtime creates is born with it.
#[tokio::test]
async fn a_governed_runtimes_existing_session_reads_unavailable_governed_host() {
    let temp = tempfile::tempdir().unwrap();
    let factory = factory(&temp);
    let config = Config::default();
    let existing = session_that_ran_without_the_order_tools(&factory).await;

    let governed = factory
        .build_agent(session_owned_build(existing.clone(), true).await, &config)
        .await
        .expect("a governed build of the existing session");
    assert_eq!(
        guidance_status(governed.session()),
        unavailable(GuidanceUnavailableReason::GovernedHost)
    );
    assert_eq!(
        guidance_blocks_per_user_message(governed.session()),
        vec![0]
    );

    let ungoverned = factory
        .build_agent(session_owned_build(existing, false).await, &config)
        .await
        .expect("a build of the existing session on a runtime that is not governed");
    assert_eq!(
        guidance_status(ungoverned.session()),
        Some(AWAITING_RUN_START)
    );

    let born = factory
        .build_agent(session_owned_build(Session::new(), true).await, &config)
        .await
        .expect("a governed build of a new session");
    assert!(first_prompt(born.session()).contains(GUIDANCE_SENTENCE));
    assert_eq!(guidance_status(born.session()), Some(GIVEN_AT_BIRTH));
}
