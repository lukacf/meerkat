//! Skill resources declared in realm configuration (`[skills.resources]`),
//! as the MCP server serves them.
//!
//! A session run through `meerkat_run` after the realm declares a resource
//! has the two read-only skill resource tools and reads what is declared
//! under each named key. The `meerkat_config` tool adds nothing to the
//! section and widens nothing in it, in the realm's own document or in what
//! the realm composes along its parent chain: which files of the host a
//! skill resource tool reads is the host's to administer, in the document
//! or through its own writers, like the entries that launch a process. A
//! write of the tool that keeps the section, or narrows it, goes through,
//! as the removal of a launching entry does. What counts is what a skill is
//! served: a removal after which a skill reads a file it does not read now
//! is refused as well.

use super::*;

/// The source id of the fixture's skills repository.
const SOURCE: &str = "dc256086-0d2f-4f61-a307-320d4148107f";
const GUIDE: &str = "# Guide\n\nthe skill's own reference\n";
const CONVENTIONS: &str = "# Conventions\n\nread by two skills\n";
const RESOURCE_TOOLS: [&str; 2] = ["skill_list_resources", "skill_read_resource"];

/// A plugin directory: the skills `alpha` and `beta` in
/// `<plugin>/skills/<skill>/`, each with one reference of its own, and one
/// document beside them.
pub(super) struct Plugin {
    _temp: tempfile::TempDir,
    root: PathBuf,
}

impl Plugin {
    pub(super) fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap().join("plugin");
        for skill in ["alpha", "beta"] {
            let dir = root.join("skills").join(skill);
            std::fs::create_dir_all(dir.join("references")).unwrap();
            std::fs::write(
                dir.join("SKILL.md"),
                format!("---\nname: {skill}\ndescription: {skill}\n---\nBody of {skill}.\n"),
            )
            .unwrap();
            std::fs::write(dir.join("references").join("guide.md"), GUIDE).unwrap();
        }
        std::fs::create_dir_all(root.join("docs")).unwrap();
        std::fs::write(root.join("docs").join("conventions.md"), CONVENTIONS).unwrap();
        Self { _temp: temp, root }
    }

    pub(super) fn key(skill: &str) -> Value {
        json!({ "source_uuid": SOURCE, "skill_name": skill })
    }

    /// `alpha` named for its own resources, and the plugin's document
    /// declared for `alpha` and `beta`.
    fn resources(&self) -> Value {
        json!({
            "skills": [Self::key("alpha")],
            "shared_documents": [{
                "plugin_root": self.root,
                "document": "docs/conventions.md",
                "skills": [Self::key("alpha"), Self::key("beta")],
            }],
        })
    }

    /// The plugin's skills as a configured filesystem repository.
    pub(super) fn repository(&self) -> Value {
        json!({
            "name": "team",
            "source_uuid": SOURCE,
            "type": "filesystem",
            "path": self.root.join("skills"),
        })
    }

    /// The `skills` section that configures the plugin's repository and
    /// declares `resources`.
    fn skills_section(&self, resources: Value) -> Value {
        json!({
            "repositories": [self.repository()],
            "resources": resources,
        })
    }
}

/// A server whose model is `llm`, over stores of its own.
pub(super) async fn server(llm: &Arc<ToolCallScriptLlmClient>) -> MeerkatMcpState {
    let store: Arc<dyn SessionStore> = Arc::new(meerkat::MemoryStore::new());
    let runtime_store: Arc<dyn meerkat_runtime::RuntimeStore> =
        Arc::new(meerkat_runtime::InMemoryRuntimeStore::new());
    mcp_server_over(&store, &runtime_store, llm).await
}

/// The host writes `patch` into the realm's document.
pub(super) async fn host_patch(state: &MeerkatMcpState, patch: Value) {
    state
        .config_runtime
        .patch(ConfigDelta(patch), None)
        .await
        .expect("the host's write is stored");
}

/// One session run through `meerkat_run` whose model calls `tool` with
/// `arguments`: the tool names the model was offered, and the result it
/// was sent (whether the text is JSON of a call that succeeded is the
/// caller's to judge). The run states no `enable_builtins`: the server
/// builds its sessions with the builtin tools on.
async fn run_calling(
    state: &MeerkatMcpState,
    llm: &ToolCallScriptLlmClient,
    tool: &str,
    arguments: Value,
) -> (std::collections::BTreeSet<String>, String) {
    run_calling_with(state, llm, tool, arguments, None).await
}

/// [`run_calling`], with the run's own `enable_builtins` when one is given.
async fn run_calling_with(
    state: &MeerkatMcpState,
    llm: &ToolCallScriptLlmClient,
    tool: &str,
    arguments: Value,
    enable_builtins: Option<bool>,
) -> (std::collections::BTreeSet<String>, String) {
    let requests_before = llm.requests().len();
    let results_before = llm.returned_tool_results().len();
    llm.arm_call(tool, arguments);
    let mut run = json!({
        "prompt": "use the skill",
        "model": "claude-sonnet-4-5",
        "provider": "anthropic",
        "enable_workgraph": false,
    });
    if let Some(enable_builtins) = enable_builtins {
        run["enable_builtins"] = json!(enable_builtins);
    }
    let run_input: MeerkatRunInput = serde_json::from_value(run).expect("run input");
    Box::pin(handle_meerkat_run(state, run_input, None, None))
        .await
        .expect("meerkat_run succeeds");
    let offered = llm
        .requests()
        .get(requests_before)
        .cloned()
        .expect("the run reaches the model");
    let result = llm
        .returned_tool_results()
        .get(results_before)
        .cloned()
        .expect("the model is sent the tool's result");
    (offered, result)
}

fn list_arguments(skill: &str) -> Value {
    Plugin::key(skill)
}

fn read_arguments(skill: &str, path: &str) -> Value {
    json!({ "source_uuid": SOURCE, "skill_name": skill, "path": path })
}

fn offered_resource_tools(offered: &std::collections::BTreeSet<String>) -> usize {
    RESOURCE_TOOLS
        .iter()
        .filter(|tool| offered.contains(**tool))
        .count()
}

/// The realm's declaration reaches a session run through `meerkat_run`
/// after it: both tools are offered, and the model lists and reads what is
/// declared under each named key. Without the declaration neither tool is
/// offered.
#[tokio::test]
async fn a_realm_declaration_of_skill_resources_is_served_to_a_session_run_after_it() {
    let plugin = Plugin::new();
    let llm = Arc::new(ToolCallScriptLlmClient::default());
    let state = server(&llm).await;

    // The repository alone: no session has either tool.
    host_patch(
        &state,
        json!({ "skills": { "repositories": plugin.skills_section(json!({}))["repositories"] } }),
    )
    .await;
    let (undeclared, _) = run_calling(
        &state,
        &llm,
        "skill_list_resources",
        list_arguments("alpha"),
    )
    .await;
    assert!(
        undeclared.contains("datetime"),
        "a run that states nothing has the builtin tools: {undeclared:?}"
    );
    assert_eq!(offered_resource_tools(&undeclared), 0, "{undeclared:?}");

    host_patch(
        &state,
        json!({ "skills": plugin.skills_section(plugin.resources()) }),
    )
    .await;
    assert_eq!(
        config_tool_get(&state).await["config"]["skills"]["resources"],
        plugin.resources(),
        "the tool's read answers the section as it is stored"
    );

    let (offered, listing) = run_calling(
        &state,
        &llm,
        "skill_list_resources",
        list_arguments("alpha"),
    )
    .await;
    let mut expected = undeclared.clone();
    expected.extend(RESOURCE_TOOLS.map(String::from));
    assert_eq!(
        offered, expected,
        "the declaration adds the two tools and nothing else"
    );
    let listing: Value = serde_json::from_str(&listing)
        .unwrap_or_else(|error| panic!("a JSON listing ({error}): {listing}"));
    assert_eq!(
        listing["artifacts"]
            .as_array()
            .expect("artifacts")
            .iter()
            .map(|artifact| artifact["path"].as_str().unwrap())
            .collect::<Vec<_>>(),
        ["references/guide.md", "shared/docs/conventions.md"]
    );
    for (skill, path, content) in [
        ("alpha", "references/guide.md", GUIDE),
        ("alpha", "shared/docs/conventions.md", CONVENTIONS),
        ("beta", "shared/docs/conventions.md", CONVENTIONS),
    ] {
        let (_, read) = run_calling(
            &state,
            &llm,
            "skill_read_resource",
            read_arguments(skill, path),
        )
        .await;
        let read: Value = serde_json::from_str(&read)
            .unwrap_or_else(|error| panic!("{skill} reads {path} ({error}): {read}"));
        assert_eq!(read["artifact"]["content"], content, "{skill} reads {path}");
    }
    // What the declaration does not name stays refused.
    let (_, refused) = run_calling(
        &state,
        &llm,
        "skill_read_resource",
        read_arguments("beta", "references/guide.md"),
    )
    .await;
    assert!(
        !refused.contains("the skill's own reference"),
        "an undeclared resource is not read: {refused}"
    );

    // The server builds its sessions with the builtin tools on. A run that
    // turns them off has neither tool, though the realm declares.
    let (bare, _) = run_calling_with(
        &state,
        &llm,
        "skill_list_resources",
        list_arguments("alpha"),
        Some(false),
    )
    .await;
    assert!(!bare.contains("datetime"), "{bare:?}");
    assert_eq!(offered_resource_tools(&bare), 0, "{bare:?}");
}

/// The config tool adds nothing to `skills.resources` and widens nothing in
/// it: a patch and a full replace that would are refused as invalid params
/// with the typed refusal of a section the host administers, and nothing
/// is written. A write that keeps what the section grants goes through,
/// restated as it is stored or written in another order, and so does one
/// that narrows it; what the tool took away it does not put back.
#[tokio::test]
async fn the_config_tool_does_not_add_or_widen_a_skill_resource_declaration() {
    let plugin = Plugin::new();
    let llm = Arc::new(ToolCallScriptLlmClient::default());
    let state = server(&llm).await;
    let refused = |what: &str, result: Result<Value, ToolCallError>| {
        let refusal = result.expect_err(what);
        assert_eq!(refusal.code, -32602, "{what}: {}", refusal.message);
        assert_eq!(
            refusal.data,
            Some(json!({"type": "confinement_administration_required"})),
            "{what}: {}",
            refusal.message
        );
        assert!(
            refusal.message.contains("skills.resources")
                && refusal.message.contains("nothing was written"),
            "{what}: {}",
            refusal.message
        );
    };

    // Adding a declaration to a realm that has none.
    let before = config_tool_get(&state).await;
    refused(
        "a patch that adds a declaration",
        Box::pin(handle_tools_call(
            &state,
            "meerkat_config",
            &json!({
                "action": "patch",
                "patch": { "skills": plugin.skills_section(plugin.resources()) },
            }),
        ))
        .await,
    );
    let mut replaced = before["config"].clone();
    replaced["skills"]["resources"] = plugin.resources();
    refused(
        "a full replace that adds a declaration",
        Box::pin(handle_tools_call(
            &state,
            "meerkat_config",
            &json!({ "action": "set", "config": replaced }),
        ))
        .await,
    );
    assert_eq!(
        config_tool_get(&state).await,
        before,
        "a refused write commits nothing"
    );

    // The host declares; the tool does not widen the declaration.
    host_patch(
        &state,
        json!({ "skills": plugin.skills_section(plugin.resources()) }),
    )
    .await;
    let declared = config_tool_get(&state).await;
    let mut widened = plugin.resources();
    widened["skills"] = json!([Plugin::key("alpha"), Plugin::key("beta")]);
    refused(
        "a patch that names one more skill",
        Box::pin(handle_tools_call(
            &state,
            "meerkat_config",
            &json!({ "action": "patch", "patch": { "skills": { "resources": widened } } }),
        ))
        .await,
    );
    let mut moved = plugin.resources();
    moved["shared_documents"][0]["plugin_root"] = json!(plugin.root.join("skills"));
    refused(
        "a patch that moves a shared document to another plugin root",
        Box::pin(handle_tools_call(
            &state,
            "meerkat_config",
            &json!({ "action": "patch", "patch": { "skills": { "resources": moved } } }),
        ))
        .await,
    );
    let mut another = plugin.resources();
    another["shared_documents"]
        .as_array_mut()
        .expect("shared documents")
        .push(json!({
            "plugin_root": plugin.root,
            "document": "docs/glossary.md",
            "skills": [Plugin::key("alpha")],
        }));
    refused(
        "a patch that declares one more shared document",
        Box::pin(handle_tools_call(
            &state,
            "meerkat_config",
            &json!({ "action": "patch", "patch": { "skills": { "resources": another } } }),
        ))
        .await,
    );
    assert_eq!(config_tool_get(&state).await, declared);

    // Another key of the document goes through, alone and with the section
    // restated as it is stored, by a patch and by a full replace.
    Box::pin(handle_tools_call(
        &state,
        "meerkat_config",
        &json!({
            "action": "patch",
            "patch": { "max_tokens": 2048, "skills": { "resources": plugin.resources() } },
        }),
    ))
    .await
    .expect("a patch that leaves the section as it is goes through");
    let mut restated = config_tool_get(&state).await["config"].clone();
    restated["max_tokens"] = json!(4096);
    Box::pin(handle_tools_call(
        &state,
        "meerkat_config",
        &json!({ "action": "set", "config": restated }),
    ))
    .await
    .expect("a full replace that restates the section goes through");
    let after = config_tool_get(&state).await;
    assert_eq!(after["config"]["max_tokens"], 4096);
    assert_eq!(
        after["config"]["skills"]["resources"],
        plugin.resources(),
        "the host's declaration is as it was"
    );

    // The same grants written in another order are no wider.
    let mut reordered = plugin.resources();
    reordered["shared_documents"][0]["skills"] = json!([Plugin::key("beta"), Plugin::key("alpha")]);
    Box::pin(handle_tools_call(
        &state,
        "meerkat_config",
        &json!({ "action": "patch", "patch": { "skills": { "resources": reordered } } }),
    ))
    .await
    .expect("a patch that grants the same in another order goes through");

    // Narrowing goes through, as the removal of a launching entry does:
    // the shared document is taken away, and `alpha` keeps its own
    // resources.
    let narrowed = json!({ "skills": [Plugin::key("alpha")], "shared_documents": [] });
    Box::pin(handle_tools_call(
        &state,
        "meerkat_config",
        &json!({ "action": "patch", "patch": { "skills": { "resources": narrowed } } }),
    ))
    .await
    .expect("a patch that takes a declaration away goes through");
    let narrowed_envelope = config_tool_get(&state).await;
    assert_eq!(
        narrowed_envelope["config"]["skills"]["resources"], narrowed,
        "the section is stored as narrowed"
    );

    // What the tool took away it does not put back: that is a widening.
    refused(
        "a patch that puts the removed declaration back",
        Box::pin(handle_tools_call(
            &state,
            "meerkat_config",
            &json!({
                "action": "patch",
                "patch": { "skills": { "resources": plugin.resources() } },
            }),
        ))
        .await,
    );
    assert_eq!(config_tool_get(&state).await, narrowed_envelope);

    // Narrowing to nothing: the section is no longer answered.
    Box::pin(handle_tools_call(
        &state,
        "meerkat_config",
        &json!({
            "action": "patch",
            "patch": { "skills": { "resources": { "skills": [], "shared_documents": [] } } },
        }),
    ))
    .await
    .expect("a patch that takes every declaration away goes through");
    assert!(
        config_tool_get(&state).await["config"]["skills"]
            .get("resources")
            .is_none(),
        "a section that declares nothing is not answered"
    );
}

/// A write of the tool that leaves the realm's own section alone and
/// changes what the realm composes of it is refused as well: a parent edge
/// to a realm whose document declares skill resources would bring them
/// into force. The realm document keeps its bytes. An edge to a realm that
/// declares nothing commits.
#[tokio::test]
async fn the_config_tool_does_not_change_the_skill_resources_a_realm_composes() {
    let temp = tempfile::tempdir().unwrap();
    let team_text = "[realm.team]\n";
    let library_text = format!(
        "[realm.library]\n\n[skills.resources]\nskills = [{{ source_uuid = \"{SOURCE}\", \
         skill_name = \"alpha\" }}]\n"
    );
    let plain_text = "[realm.plain]\n\nmax_tokens = 512\n";
    let (state, team_document) = config_state_over_realm_documents(
        &temp,
        &[
            ("library", library_text.as_str()),
            ("plain", plain_text),
            ("team", team_text),
        ],
        "team",
    )
    .await;
    let before = config_tool_get(&state).await;

    let refusal = Box::pin(handle_tools_call(
        &state,
        "meerkat_config",
        &json!({"action": "patch", "patch": {"realm": {"team": {"parent": "library"}}}}),
    ))
    .await
    .expect_err("a parent edge that brings a declaration into force is refused");
    assert_eq!(refusal.code, -32602, "{}", refusal.message);
    assert_eq!(
        refusal.data,
        Some(json!({"type": "confinement_administration_required"})),
        "{}",
        refusal.message
    );
    assert!(
        refusal.message.contains("skills.resources")
            && refusal.message.contains("nothing was written"),
        "{}",
        refusal.message
    );
    assert_eq!(
        std::fs::read_to_string(&team_document).unwrap(),
        team_text,
        "the realm document keeps its bytes"
    );
    assert_eq!(config_tool_get(&state).await, before);

    Box::pin(handle_tools_call(
        &state,
        "meerkat_config",
        &json!({"action": "patch", "patch": {"realm": {"team": {"parent": "plain"}}}}),
    ))
    .await
    .expect("a parent edge to a realm that declares nothing commits");
    let committed = std::fs::read_to_string(&team_document).unwrap();
    assert!(committed.contains("parent = \"plain\""), "{committed}");
}

/// What a realm composes may be narrowed through the tool as its own
/// section may: a parent edge moved from a realm that declares skill
/// resources to one that declares none takes the declaration out of force,
/// and commits.
#[tokio::test]
async fn the_config_tool_may_narrow_the_skill_resources_a_realm_composes() {
    let temp = tempfile::tempdir().unwrap();
    let team_text = "[realm.team]\nparent = \"library\"\n";
    let library_text = format!(
        "[realm.library]\n\n[skills.resources]\nskills = [{{ source_uuid = \"{SOURCE}\", \
         skill_name = \"alpha\" }}]\n"
    );
    let plain_text = "[realm.plain]\n\nmax_tokens = 512\n";
    let (state, team_document) = config_state_over_realm_documents(
        &temp,
        &[
            ("library", library_text.as_str()),
            ("plain", plain_text),
            ("team", team_text),
        ],
        "team",
    )
    .await;

    Box::pin(handle_tools_call(
        &state,
        "meerkat_config",
        &json!({"action": "patch", "patch": {"realm": {"team": {"parent": "plain"}}}}),
    ))
    .await
    .expect("a parent edge that takes a declaration out of force commits");
    let committed = std::fs::read_to_string(&team_document).unwrap();
    assert!(committed.contains("parent = \"plain\""), "{committed}");

    // The edge back would bring the declaration into force again.
    let refusal = Box::pin(handle_tools_call(
        &state,
        "meerkat_config",
        &json!({"action": "patch", "patch": {"realm": {"team": {"parent": "library"}}}}),
    ))
    .await
    .expect_err("the edge back to the declaring realm is refused");
    assert_eq!(refusal.code, -32602, "{}", refusal.message);
    assert_eq!(
        refusal.data,
        Some(json!({"type": "confinement_administration_required"})),
        "{}",
        refusal.message
    );
    assert_eq!(std::fs::read_to_string(&team_document).unwrap(), committed);
}

/// What counts is what a skill is served, not how many declarations a
/// document holds. Of two shared documents that give one skill one listed
/// name for two files, the later one is not served; a write that removes
/// the earlier one would bring the later one into force, so the skill
/// would read a file it does not read now. That removal is refused, in the
/// realm's own document and in what the realm composes; removing the one
/// that is not served goes through.
#[tokio::test]
async fn the_config_tool_refuses_a_removal_that_brings_a_declaration_into_force() {
    let shared = |plugin_root: &str| {
        json!({
            "plugin_root": plugin_root,
            "document": "docs/conventions.md",
            "skills": [Plugin::key("alpha")],
        })
    };
    let shared_toml = |plugin_root: &str| {
        format!(
            "[[skills.resources.shared_documents]]\nplugin_root = \"{plugin_root}\"\ndocument = \
             \"docs/conventions.md\"\nskills = [{{ source_uuid = \"{SOURCE}\", skill_name = \
             \"alpha\" }}]\n"
        )
    };
    let refused = |what: &str, result: Result<Value, ToolCallError>| {
        let refusal = result.expect_err(what);
        assert_eq!(refusal.code, -32602, "{what}: {}", refusal.message);
        assert_eq!(
            refusal.data,
            Some(json!({"type": "confinement_administration_required"})),
            "{what}: {}",
            refusal.message
        );
        assert!(
            refusal.message.contains("skills.resources")
                && refusal.message.contains("nothing was written"),
            "{what}: {}",
            refusal.message
        );
    };

    // The realm's own document, written by hand, holds both: the one under
    // `/opt/first` is served, the one under `/opt/second` is not.
    let temp = tempfile::tempdir().unwrap();
    let team_text = format!(
        "[realm.team]\n\n{}\n{}",
        shared_toml("/opt/first"),
        shared_toml("/opt/second")
    );
    let (state, team_document) =
        config_state_over_realm_documents(&temp, &[("team", team_text.as_str())], "team").await;
    let before = config_tool_get(&state).await;

    // While the document holds a declaration the source refuses, a write
    // of another key is refused with the typed data of that declaration.
    let wrong = Box::pin(handle_tools_call(
        &state,
        "meerkat_config",
        &json!({"action": "patch", "patch": {"max_tokens": 2048}}),
    ))
    .await
    .expect_err("a document that holds a refused declaration takes no other write");
    assert_eq!(wrong.code, -32602, "{}", wrong.message);
    assert_eq!(
        wrong.data,
        Some(json!({
            "type": "skill_resource_declaration_refused",
            "key": "skills.resources.shared_documents[1]",
            "reason": "listing_name_taken",
        })),
        "{}",
        wrong.message
    );

    refused(
        "a patch that removes the served declaration",
        Box::pin(handle_tools_call(
            &state,
            "meerkat_config",
            &json!({
                "action": "patch",
                "patch": {"skills": {"resources": {"shared_documents": [shared("/opt/second")]}}},
            }),
        ))
        .await,
    );
    assert_eq!(
        std::fs::read_to_string(&team_document).unwrap(),
        team_text,
        "the realm document keeps its bytes"
    );
    assert_eq!(config_tool_get(&state).await, before);

    Box::pin(handle_tools_call(
        &state,
        "meerkat_config",
        &json!({
            "action": "patch",
            "patch": {"skills": {"resources": {"shared_documents": [shared("/opt/first")]}}},
        }),
    ))
    .await
    .expect("a patch that removes the declaration that is not served goes through");

    // The same through the chain: the parent's declaration is served, the
    // realm's own is not, and an edge away from the parent would bring the
    // realm's own into force.
    let temp = tempfile::tempdir().unwrap();
    let library_text = format!("[realm.library]\n\n{}", shared_toml("/opt/first"));
    let team_text = format!(
        "[realm.team]\nparent = \"library\"\n\n{}",
        shared_toml("/opt/second")
    );
    let plain_text = "[realm.plain]\n\nmax_tokens = 512\n";
    let (state, team_document) = config_state_over_realm_documents(
        &temp,
        &[
            ("library", library_text.as_str()),
            ("plain", plain_text),
            ("team", team_text.as_str()),
        ],
        "team",
    )
    .await;
    let before = config_tool_get(&state).await;
    refused(
        "a parent edge away from the realm whose declaration is served",
        Box::pin(handle_tools_call(
            &state,
            "meerkat_config",
            &json!({"action": "patch", "patch": {"realm": {"team": {"parent": "plain"}}}}),
        ))
        .await,
    );
    assert_eq!(
        std::fs::read_to_string(&team_document).unwrap(),
        team_text,
        "the realm document keeps its bytes"
    );
    assert_eq!(config_tool_get(&state).await, before);
}

/// A full replace through the tool may state the section as declaring
/// nothing, both lists empty: it is read as no declaration and is not
/// answered as a member the configuration does not hold. The stored
/// configuration still answers no `resources` member, and a full replace
/// that leaves the member out goes through as before.
#[tokio::test]
async fn a_full_replace_through_the_config_tool_may_state_an_empty_skill_resources_section() {
    let llm = Arc::new(ToolCallScriptLlmClient::default());
    let state = server(&llm).await;
    let before = config_tool_get(&state).await;
    assert!(
        before["config"]["skills"].get("resources").is_none(),
        "a configuration that declares nothing answers no resources member"
    );

    let mut stated = before["config"].clone();
    stated["skills"]["resources"] = json!({ "skills": [], "shared_documents": [] });
    stated["max_tokens"] = json!(1024);
    Box::pin(handle_tools_call(
        &state,
        "meerkat_config",
        &json!({ "action": "set", "config": stated }),
    ))
    .await
    .expect("a full replace that states an empty section goes through");
    let after = config_tool_get(&state).await;
    assert_eq!(after["config"]["max_tokens"], 1024);
    assert!(after["config"]["skills"].get("resources").is_none());

    let mut unstated = after["config"].clone();
    unstated["max_tokens"] = json!(2048);
    Box::pin(handle_tools_call(
        &state,
        "meerkat_config",
        &json!({ "action": "set", "config": unstated }),
    ))
    .await
    .expect("a full replace that leaves the member out goes through");
    assert_eq!(config_tool_get(&state).await["config"]["max_tokens"], 2048);
}

/// A source id no skill resource declaration of these rows names.
const OTHER_SOURCE: &str = "a93d587d-8f44-438f-8189-6e8cf549f6e7";

/// A `skills.repositories` entry with a filesystem transport.
fn filesystem_repository(name: &str, source: &str, path: &std::path::Path) -> Value {
    json!({ "name": name, "source_uuid": source, "type": "filesystem", "path": path })
}

/// The refusal of a write that would move the repository of a source id a
/// declaration names: invalid params with the typed refusal of a section
/// the host administers, naming the repositories.
fn assert_repository_refusal(what: &str, result: Result<Value, ToolCallError>) {
    let refusal = result.expect_err(what);
    assert_eq!(refusal.code, -32602, "{what}: {}", refusal.message);
    assert_eq!(
        refusal.data,
        Some(json!({"type": "confinement_administration_required"})),
        "{what}: {}",
        refusal.message
    );
    assert!(
        refusal.message.contains("skills.repositories")
            && refusal.message.contains("nothing was written"),
        "{what}: {}",
        refusal.message
    );
}

/// A declaration follows its source id, so the directory that id's skills
/// are read from is the host's to choose as well. The config tool does not
/// add, change or repoint the filesystem repository of a source id that a
/// declaration in force names. It may take that repository away, after
/// which the declaration serves nothing, and it may add and change a
/// repository no declaration names.
#[tokio::test]
async fn the_config_tool_does_not_move_the_repository_a_declaration_names() {
    let plugin = Plugin::new();
    let llm = Arc::new(ToolCallScriptLlmClient::default());
    let state = server(&llm).await;
    let declared_repository = || filesystem_repository("team", SOURCE, &plugin.root.join("skills"));
    let patch_repositories = |repositories: Value| json!({ "action": "patch", "patch": { "skills": { "repositories": repositories } } });

    // The host configures the repository and declares resources for two of
    // its skills.
    host_patch(
        &state,
        json!({ "skills": plugin.skills_section(plugin.resources()) }),
    )
    .await;
    let declared = config_tool_get(&state).await;
    assert_eq!(
        declared["config"]["skills"]["repositories"],
        json!([declared_repository()]),
        "the repository is stored as the host wrote it"
    );

    // Pointing the repository at another directory, by a patch and by a
    // full replace, and renaming it.
    assert_repository_refusal(
        "a patch that points the repository at another directory",
        Box::pin(handle_tools_call(
            &state,
            "meerkat_config",
            &patch_repositories(json!([filesystem_repository(
                "team",
                SOURCE,
                &plugin.root.join("docs")
            )])),
        ))
        .await,
    );
    let mut replaced = declared["config"].clone();
    replaced["skills"]["repositories"][0]["path"] = json!(plugin.root.join("docs"));
    assert_repository_refusal(
        "a full replace that points the repository at another directory",
        Box::pin(handle_tools_call(
            &state,
            "meerkat_config",
            &json!({ "action": "set", "config": replaced }),
        ))
        .await,
    );
    assert_repository_refusal(
        "a patch that changes the repository's entry",
        Box::pin(handle_tools_call(
            &state,
            "meerkat_config",
            &patch_repositories(json!([filesystem_repository(
                "renamed",
                SOURCE,
                &plugin.root.join("skills")
            )])),
        ))
        .await,
    );
    assert_eq!(
        config_tool_get(&state).await,
        declared,
        "a refused write commits nothing"
    );

    // A repository no declaration names is the tool's to add and to change.
    Box::pin(handle_tools_call(
        &state,
        "meerkat_config",
        &patch_repositories(json!([
            declared_repository(),
            filesystem_repository("other", OTHER_SOURCE, &plugin.root.join("docs")),
        ])),
    ))
    .await
    .expect("a repository no declaration names is added");
    Box::pin(handle_tools_call(
        &state,
        "meerkat_config",
        &patch_repositories(json!([
            declared_repository(),
            filesystem_repository("other", OTHER_SOURCE, &plugin.root),
        ])),
    ))
    .await
    .expect("a repository no declaration names is pointed elsewhere");

    // Taking the declared repository away serves less, and goes through.
    let other_only = json!([filesystem_repository("other", OTHER_SOURCE, &plugin.root)]);
    Box::pin(handle_tools_call(
        &state,
        "meerkat_config",
        &patch_repositories(other_only.clone()),
    ))
    .await
    .expect("the repository a declaration names is taken away");
    let without = config_tool_get(&state).await;
    assert_eq!(without["config"]["skills"]["repositories"], other_only);
    assert_eq!(
        without["config"]["skills"]["resources"],
        plugin.resources(),
        "the declaration is as the host wrote it"
    );

    // A repository of the declared source id added again is the tool
    // choosing where the declared skills are read from.
    assert_repository_refusal(
        "a patch that adds a repository of the declared source id",
        Box::pin(handle_tools_call(
            &state,
            "meerkat_config",
            &patch_repositories(json!([
                filesystem_repository("other", OTHER_SOURCE, &plugin.root),
                filesystem_repository("team", SOURCE, &plugin.root.join("docs")),
            ])),
        ))
        .await,
    );
    assert_eq!(config_tool_get(&state).await, without);
}

/// The same through the chain: a realm that composes a parent's declaration
/// is not given, through the tool, a repository of the source id the
/// declaration names, and the realm document keeps its bytes. A repository
/// of a source id no declaration names commits.
#[tokio::test]
async fn the_config_tool_does_not_add_the_repository_a_composed_declaration_names() {
    let temp = tempfile::tempdir().unwrap();
    let team_text = "[realm.team]\nparent = \"library\"\n";
    let library_text = format!(
        "[realm.library]\n\n[skills.resources]\nskills = [{{ source_uuid = \"{SOURCE}\", \
         skill_name = \"alpha\" }}]\n"
    );
    let (state, team_document) = config_state_over_realm_documents(
        &temp,
        &[("library", library_text.as_str()), ("team", team_text)],
        "team",
    )
    .await;
    let before = config_tool_get(&state).await;
    let skills = temp.path().join("skills");
    let patch_repositories = |repositories: Value| json!({ "action": "patch", "patch": { "skills": { "repositories": repositories } } });

    assert_repository_refusal(
        "a repository of the source id a composed declaration names",
        Box::pin(handle_tools_call(
            &state,
            "meerkat_config",
            &patch_repositories(json!([filesystem_repository("team", SOURCE, &skills)])),
        ))
        .await,
    );
    assert_eq!(
        std::fs::read_to_string(&team_document).unwrap(),
        team_text,
        "the realm document keeps its bytes"
    );
    assert_eq!(config_tool_get(&state).await, before);

    Box::pin(handle_tools_call(
        &state,
        "meerkat_config",
        &patch_repositories(json!([filesystem_repository(
            "other",
            OTHER_SOURCE,
            &skills
        )])),
    ))
    .await
    .expect("a repository of a source id no declaration names commits");
    let committed = std::fs::read_to_string(&team_document).unwrap();
    assert!(committed.contains(OTHER_SOURCE), "{committed}");
}
