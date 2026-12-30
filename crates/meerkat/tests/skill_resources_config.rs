// The factories of these rows keep sessions in meerkat-store's in-memory store.
#![cfg(all(unix, feature = "skills", feature = "memory-store"))]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

//! Skill resources declared in realm configuration (`[skills.resources]`),
//! as a session build composes them.
//!
//! A configuration that declares a resource gives a session built from it
//! the two read-only skill resource tools, over a skill source that serves
//! exactly what is declared. A configuration that declares nothing builds
//! what it built before. The session's own tool policy applies to the two
//! tools as to any builtin.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use meerkat::{AgentBuildConfig, AgentFactory, LlmDoneOutcome, LlmEvent, LlmRequest};
use meerkat_client::LlmClient;
use meerkat_core::ops::ToolAccessPolicy;
use meerkat_core::skills::{SkillKey, SkillName, SourceUuid};
use meerkat_core::skills_config::{
    SharedSkillDocumentConfig, SkillRepoTransport, SkillRepositoryConfig, SkillResourcesConfig,
};
use meerkat_core::{Config, Message, Provider};
use serde_json::{Value, json};

const TEAM: &str = "dc256086-0d2f-4f61-a307-320d4148107f";
const GUIDE: &str = "# Guide\n\nthe skill's own reference\n";
const CONVENTIONS: &str = "# Conventions\n\nread by two skills\n";
const LIST: &str = "skill_list_resources";
const READ: &str = "skill_read_resource";

/// Makes every call of `calls` in its first answer, then ends the run.
struct ScriptedClient {
    calls: Vec<(&'static str, Value)>,
    requests: Mutex<Vec<Vec<Message>>>,
    offered: Mutex<Vec<Vec<String>>>,
}

impl ScriptedClient {
    fn new(calls: Vec<(&'static str, Value)>) -> Arc<Self> {
        Arc::new(Self {
            calls,
            requests: Mutex::new(Vec::new()),
            offered: Mutex::new(Vec::new()),
        })
    }

    /// The tool names the first request offered, sorted.
    fn offered(&self) -> Vec<String> {
        let mut offered = self
            .offered
            .lock()
            .unwrap()
            .first()
            .cloned()
            .expect("the run reaches the model");
        offered.sort();
        offered
    }

    /// The result the model received for its `index`th call: whether it is
    /// an error, and its text.
    fn result(&self, index: usize) -> (bool, String) {
        let requests = self.requests.lock().unwrap();
        assert_eq!(requests.len(), 2, "the run reaches the next model turn");
        let id = format!("call-{index}");
        requests[1]
            .iter()
            .filter_map(|message| match message {
                Message::ToolResults { results, .. } => Some(results.as_slice()),
                _ => None,
            })
            .flatten()
            .find(|result| result.tool_use_id == id)
            .map(|result| (result.is_error, result.text_content()))
            .unwrap_or_else(|| panic!("the model received a result for {id}"))
    }

    /// The JSON answer of the `index`th call, which must have succeeded.
    fn answer(&self, index: usize) -> Value {
        let (is_error, text) = self.result(index);
        assert!(!is_error, "call {index} must succeed: {text}");
        serde_json::from_str(&text).unwrap_or_else(|error| panic!("JSON answer ({error}): {text}"))
    }

    /// The error text of the `index`th call, which must have failed.
    fn refusal(&self, index: usize) -> String {
        let (is_error, text) = self.result(index);
        assert!(is_error, "call {index} must be refused: {text}");
        text
    }
}

#[async_trait::async_trait]
impl LlmClient for ScriptedClient {
    fn project_replay_messages(
        &self,
        messages: &[Message],
    ) -> Result<Vec<Message>, meerkat_client::LlmError> {
        Ok(messages.to_vec())
    }

    fn stream<'a>(&'a self, request: &'a LlmRequest) -> meerkat_llm_core::LlmStream<'a> {
        let first = {
            let mut requests = self.requests.lock().unwrap();
            let first = requests.is_empty();
            requests.push(request.messages.clone());
            first
        };
        self.offered.lock().unwrap().push(
            request
                .tools
                .iter()
                .map(|tool| tool.name.to_string())
                .collect(),
        );
        let (mut events, stop_reason) = if first && !self.calls.is_empty() {
            (
                self.calls
                    .iter()
                    .enumerate()
                    .map(|(index, (name, args))| LlmEvent::ToolCallComplete {
                        id: format!("call-{index}"),
                        name: (*name).into(),
                        args: args.clone(),
                        meta: None,
                    })
                    .collect::<Vec<_>>(),
                meerkat_core::StopReason::ToolUse,
            )
        } else {
            (
                vec![LlmEvent::TextDelta {
                    delta: "done".into(),
                    meta: None,
                }],
                meerkat_core::StopReason::EndTurn,
            )
        };
        events.push(LlmEvent::UsageUpdate {
            usage: meerkat_core::TurnUsage::host_declared(
                Provider::Other,
                &request.model,
                meerkat_core::Usage::default(),
            ),
        });
        events.push(LlmEvent::Done {
            outcome: LlmDoneOutcome::success(stop_reason),
        });
        Box::pin(futures::stream::iter(events.into_iter().map(Ok)))
    }

    fn provider(&self) -> Provider {
        Provider::Other
    }

    async fn health_check(&self) -> Result<(), meerkat_client::LlmError> {
        Ok(())
    }
}

/// A plugin directory: its skills `alpha` and `beta` in
/// `<plugin>/skills/<skill>/`, each with one reference of its own, and one
/// document beside them.
struct Plugin {
    _temp: tempfile::TempDir,
    root: PathBuf,
}

impl Plugin {
    fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let plugin = Self { _temp: temp, root };
        for skill in ["alpha", "beta"] {
            let dir = plugin.skills().join(skill);
            std::fs::create_dir_all(dir.join("references")).unwrap();
            std::fs::write(
                dir.join("SKILL.md"),
                format!("---\nname: {skill}\ndescription: {skill}\n---\nBody of {skill}.\n"),
            )
            .unwrap();
            std::fs::write(dir.join("references").join("guide.md"), GUIDE).unwrap();
        }
        std::fs::create_dir_all(plugin.plugin_root().join("docs")).unwrap();
        std::fs::write(
            plugin.plugin_root().join("docs").join("conventions.md"),
            CONVENTIONS,
        )
        .unwrap();
        plugin
    }

    fn plugin_root(&self) -> PathBuf {
        self.root.join("plugin")
    }

    fn skills(&self) -> PathBuf {
        self.plugin_root().join("skills")
    }

    /// A realm configuration whose one skills repository is the plugin's,
    /// with `resources` declared.
    fn config(&self, resources: SkillResourcesConfig) -> Config {
        let mut config = Config::default();
        config.skills.repositories = vec![SkillRepositoryConfig {
            name: "team".to_string(),
            source_uuid: SourceUuid::parse(TEAM).unwrap(),
            transport: SkillRepoTransport::Filesystem {
                path: self.skills().display().to_string(),
            },
        }];
        config.skills.resources = resources;
        config
    }

    /// `alpha` named for its own resources, and the plugin's document
    /// declared for `alpha` and `beta`.
    fn declared(&self) -> Config {
        self.config(SkillResourcesConfig::new(
            [key("alpha")],
            [SharedSkillDocumentConfig::new(
                self.plugin_root().display().to_string(),
                "docs/conventions.md",
                [key("alpha"), key("beta")],
            )],
        ))
    }

    fn factory(&self, builtins: bool) -> AgentFactory {
        let state = self.root.join("state");
        AgentFactory::new(state.join("sessions"))
            .session_store(Arc::new(meerkat_store::MemoryStore::new()))
            .runtime_root(state.join("runtime"))
            .project_root(state)
            .builtins(builtins)
            .shell(false)
    }
}

fn key(skill: &str) -> SkillKey {
    SkillKey::new(
        SourceUuid::parse(TEAM).unwrap(),
        SkillName::parse(skill).unwrap(),
    )
}

fn list_call(skill: &str) -> (&'static str, Value) {
    (LIST, json!({ "source_uuid": TEAM, "skill_name": skill }))
}

fn read_call(skill: &str, path: &str) -> (&'static str, Value) {
    (
        READ,
        json!({ "source_uuid": TEAM, "skill_name": skill, "path": path }),
    )
}

/// One session built from `config` and run once with `client` as its model.
async fn run(factory: AgentFactory, config: &Config, client: &Arc<ScriptedClient>) {
    run_with(factory, config, client, |_| {}).await;
}

async fn run_with(
    factory: AgentFactory,
    config: &Config,
    client: &Arc<ScriptedClient>,
    configure: impl FnOnce(&mut AgentBuildConfig),
) {
    let mut build = AgentBuildConfig::new("claude-sonnet-4-5");
    build.llm_client_override = Some(client.clone());
    configure(&mut build);
    let mut agent = factory.build_agent(build, config).await.unwrap();
    agent.run("use the skill".to_string().into()).await.unwrap();
}

fn artifact_paths(listing: &Value) -> Vec<&str> {
    listing["artifacts"]
        .as_array()
        .expect("a listing holds artifacts")
        .iter()
        .map(|artifact| artifact["path"].as_str().unwrap())
        .collect()
}

/// A realm that declares no resource builds what it built before: neither
/// tool is offered, whatever Markdown lies in the skills directory, and a
/// call of one is not answered by a skill source.
#[tokio::test]
async fn a_realm_that_declares_no_resource_composes_neither_tool() {
    let plugin = Plugin::new();
    let config = plugin.config(SkillResourcesConfig::default());
    for builtins in [true, false] {
        let client = ScriptedClient::new(vec![list_call("alpha")]);
        run(plugin.factory(builtins), &config, &client).await;
        let offered = client.offered();
        assert!(
            !offered.iter().any(|tool| tool == LIST || tool == READ),
            "builtins {builtins}: {offered:?}"
        );
        client.refusal(0);
    }
}

/// A declared resource adds exactly the two tools to the session's tools,
/// and the model lists and reads what is declared under each named key.
#[tokio::test]
async fn a_declared_resource_composes_both_tools_and_the_model_reads_what_is_declared() {
    let plugin = Plugin::new();
    let undeclared = ScriptedClient::new(Vec::new());
    run(
        plugin.factory(true),
        &plugin.config(SkillResourcesConfig::default()),
        &undeclared,
    )
    .await;

    let client = ScriptedClient::new(vec![
        list_call("alpha"),
        read_call("alpha", "references/guide.md"),
        read_call("alpha", "shared/docs/conventions.md"),
        list_call("beta"),
        read_call("beta", "shared/docs/conventions.md"),
    ]);
    run(plugin.factory(true), &plugin.declared(), &client).await;

    let mut expected = undeclared.offered();
    expected.extend([LIST.to_string(), READ.to_string()]);
    expected.sort();
    assert_eq!(
        client.offered(),
        expected,
        "the declaration adds the two tools and nothing else"
    );

    let alpha = client.answer(0);
    assert_eq!(alpha["source_uuid"], TEAM);
    assert_eq!(alpha["skill_name"], "alpha");
    assert_eq!(
        artifact_paths(&alpha),
        ["references/guide.md", "shared/docs/conventions.md"]
    );
    assert_eq!(client.answer(1)["artifact"]["content"], GUIDE);
    assert_eq!(client.answer(2)["artifact"]["content"], CONVENTIONS);
    assert_eq!(
        artifact_paths(&client.answer(3)),
        ["shared/docs/conventions.md"]
    );
    assert_eq!(client.answer(4)["artifact"]["content"], CONVENTIONS);
}

/// What the declaration does not name stays refused for the session: the
/// own Markdown of a skill named only in a shared document, a document
/// beside the declared one, and a key of another source.
#[tokio::test]
async fn what_the_declaration_does_not_name_is_refused_to_the_model() {
    let plugin = Plugin::new();
    std::fs::write(
        plugin.plugin_root().join("docs").join("undeclared.md"),
        "# Undeclared\n",
    )
    .unwrap();
    let client = ScriptedClient::new(vec![
        read_call("beta", "references/guide.md"),
        read_call("alpha", "shared/docs/undeclared.md"),
        read_call("alpha", "../beta/references/guide.md"),
        (
            READ,
            json!({
                "source_uuid": "e8df561d-d38f-4242-af55-3a6efb34c950",
                "skill_name": "alpha",
                "path": "references/guide.md",
            }),
        ),
        // The declared read, so that the refusals above are refusals of a
        // session that has the tools.
        read_call("alpha", "references/guide.md"),
    ]);
    run(plugin.factory(true), &plugin.declared(), &client).await;

    for refused in 0..4 {
        let text = client.refusal(refused);
        assert!(
            !text.contains("the skill's own reference") && !text.contains("# Undeclared"),
            "call {refused} returns no content: {text}"
        );
    }
    assert_eq!(client.answer(4)["artifact"]["content"], GUIDE);
}

/// The two tools are composed where a build composes the skill tool set.
/// A build without the builtin tools has neither, declared or not: the
/// host's switch and a build's own disable win over the declaration.
#[tokio::test]
async fn a_build_without_the_builtin_tools_composes_neither_tool() {
    let plugin = Plugin::new();
    let undeclared = ScriptedClient::new(Vec::new());
    run(
        plugin.factory(false),
        &plugin.config(SkillResourcesConfig::default()),
        &undeclared,
    )
    .await;
    let without = undeclared.offered();
    assert!(
        !without.iter().any(|tool| tool == "datetime"),
        "the build has no builtin tool: {without:?}"
    );

    let off = ScriptedClient::new(vec![list_call("alpha")]);
    run(plugin.factory(false), &plugin.declared(), &off).await;
    assert_eq!(
        off.offered(),
        without,
        "a host that leaves the builtin tools off composes nothing for a declaration"
    );
    off.refusal(0);

    let disabled = ScriptedClient::new(vec![list_call("alpha")]);
    run_with(
        plugin.factory(true),
        &plugin.declared(),
        &disabled,
        |build| {
            build.override_builtins = meerkat_core::ToolCategoryOverride::Disable;
        },
    )
    .await;
    assert_eq!(
        disabled.offered(),
        without,
        "a build that disables the builtin tools composes nothing for a declaration"
    );
    disabled.refusal(0);
}

/// Where the two tools are composed they also answer for the embedded
/// skills, whose Markdown references the embedded source serves to every
/// caller of the tools (the help session reads them the same way). No
/// declaration names an embedded skill, and none is needed for it.
#[tokio::test]
async fn the_composed_tools_also_serve_the_references_of_the_embedded_skills() {
    let plugin = Plugin::new();
    let embedded = json!({
        "source_uuid": SourceUuid::builtin().to_string(),
        "skill_name": meerkat::help::MEERKAT_PLATFORM_SKILL_NAME,
    });
    let client = ScriptedClient::new(vec![(LIST, embedded)]);
    run(plugin.factory(true), &plugin.declared(), &client).await;

    let listing = client.answer(0);
    let paths = artifact_paths(&listing);
    assert!(
        !paths.is_empty()
            && paths
                .iter()
                .all(|path| path.starts_with("references/") && path.ends_with(".md")),
        "{paths:?}"
    );
}

/// The session's own tool policy applies to the two tools as to any
/// builtin: a deny list takes a named one away, an allow list that does
/// not name them takes both, and read-only intent keeps both, which only
/// read.
#[tokio::test]
async fn the_sessions_tool_policy_applies_to_the_composed_tools() {
    let plugin = Plugin::new();
    let config = plugin.declared();
    let calls = || {
        vec![
            list_call("alpha"),
            read_call("alpha", "references/guide.md"),
        ]
    };

    let denied = ScriptedClient::new(calls());
    run_with(plugin.factory(true), &config, &denied, |build| {
        build.tool_access_policy = Some(ToolAccessPolicy::DenyList([READ].into_iter().collect()));
    })
    .await;
    let offered = denied.offered();
    assert!(
        offered.iter().any(|tool| tool == LIST) && !offered.iter().any(|tool| tool == READ),
        "{offered:?}"
    );
    assert_eq!(
        artifact_paths(&denied.answer(0)),
        ["references/guide.md", "shared/docs/conventions.md"]
    );
    assert!(!denied.refusal(1).contains("the skill's own reference"));

    let allowed = ScriptedClient::new(calls());
    run_with(plugin.factory(true), &config, &allowed, |build| {
        build.tool_access_policy = Some(ToolAccessPolicy::AllowList(
            ["datetime"].into_iter().collect(),
        ));
    })
    .await;
    let offered = allowed.offered();
    assert!(
        offered.iter().any(|tool| tool == "datetime")
            && !offered.iter().any(|tool| tool == LIST || tool == READ),
        "{offered:?}"
    );
    allowed.refusal(0);
    allowed.refusal(1);

    let read_only = ScriptedClient::new(calls());
    run_with(plugin.factory(true), &config, &read_only, |build| {
        build.tool_access_policy = Some(ToolAccessPolicy::ReadOnly);
    })
    .await;
    let offered = read_only.offered();
    assert!(
        offered.iter().any(|tool| tool == LIST) && offered.iter().any(|tool| tool == READ),
        "{offered:?}"
    );
    assert_eq!(read_only.answer(1)["artifact"]["content"], GUIDE);
}

/// The tools are composed by the configuration alone: a declaration whose
/// key names no filesystem source still composes them, and they answer for
/// that key as for a skill that is not found. What the declaration does
/// not name is refused as before.
#[tokio::test]
async fn a_declaration_that_finds_no_source_still_composes_the_tools() {
    let plugin = Plugin::new();
    let absent = "e8df561d-d38f-4242-af55-3a6efb34c950";
    let config = plugin.config(SkillResourcesConfig::new(
        [SkillKey::new(
            SourceUuid::parse(absent).unwrap(),
            SkillName::parse("alpha").unwrap(),
        )],
        [],
    ));
    let client = ScriptedClient::new(vec![
        (
            LIST,
            json!({ "source_uuid": absent, "skill_name": "alpha" }),
        ),
        list_call("alpha"),
    ]);
    run(plugin.factory(true), &config, &client).await;

    let offered = client.offered();
    assert!(
        offered.iter().any(|tool| tool == LIST) && offered.iter().any(|tool| tool == READ),
        "{offered:?}"
    );
    let not_found = client.refusal(0);
    assert!(not_found.contains("not found"), "{not_found}");
    client.refusal(1);
}

/// The browser runtime profile builds no filesystem skill source, so it
/// serves no skill resource: a configuration that declares one meets the
/// refusal a configured repository meets, for the skill runtime and for a
/// session build. A configuration that declares nothing builds as before.
#[tokio::test]
async fn the_browser_profile_refuses_a_configuration_that_declares_a_skill_resource() {
    let runtime_skills = |error: meerkat::BuildAgentError| {
        matches!(
            error,
            meerkat::BuildAgentError::RuntimeProfile(refusal)
                if refusal.data.capability
                    == meerkat_capabilities::RuntimeProfileCapability::RuntimeSkills
        )
    };
    let mut declared = Config::default();
    declared.skills.resources = SkillResourcesConfig::new([key("alpha")], []);
    let factory = AgentFactory::minimal().with_browser_runtime_profile();

    let refused = match factory.build_skill_runtime(&declared).await {
        Ok(_) => panic!("the browser profile built a skill runtime for a declared resource"),
        Err(error) => error,
    };
    assert!(runtime_skills(refused), "the skill runtime is refused");

    let client = ScriptedClient::new(Vec::new());
    let mut build = AgentBuildConfig::new("claude-sonnet-4-5");
    build.llm_client_override = Some(client.clone());
    let refused = match factory.build_agent(build, &declared).await {
        Ok(_) => panic!("the browser profile built a session for a declared resource"),
        Err(error) => error,
    };
    assert!(runtime_skills(refused), "the session build is refused");

    factory
        .build_skill_runtime(&Config::default())
        .await
        .expect("a configuration that declares nothing builds the embedded runtime");
}

/// Nothing of a declaration is kept with a session: a session built again
/// from a configuration that no longer declares it has neither tool.
#[tokio::test]
async fn a_build_after_the_declaration_is_taken_away_has_neither_tool() {
    let plugin = Plugin::new();
    let factory = plugin.factory(true);

    let declared = ScriptedClient::new(vec![list_call("alpha")]);
    run(factory.clone(), &plugin.declared(), &declared).await;
    assert!(declared.offered().iter().any(|tool| tool == LIST));

    let withdrawn = ScriptedClient::new(vec![list_call("alpha")]);
    run(
        factory,
        &plugin.config(SkillResourcesConfig::default()),
        &withdrawn,
    )
    .await;
    assert!(
        !withdrawn
            .offered()
            .iter()
            .any(|tool| tool == LIST || tool == READ),
        "{:?}",
        withdrawn.offered()
    );
    withdrawn.refusal(0);
}
