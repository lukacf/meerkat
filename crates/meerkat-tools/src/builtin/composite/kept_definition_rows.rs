//! The definitions a composite lists for its own tools.
//!
//! A tool's definition is built once for a registration and listed from
//! then on, a listing shows exactly what the tool builds, and a registration
//! change builds the definitions again.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use super::*;
use crate::builtin::{MemoryTaskStore, ToolPolicyLayer};
use meerkat_core::session::model_routing_handoff_staging::ModelRoutingHandoffStagingSlot;
use serde_json::json;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicUsize, Ordering};

/// How often each row asks for each of the two listings.
const LISTINGS: usize = 8;

/// The tools a default policy leaves out, enabled for these rows.
const ENABLED_BY_POLICY: &[&str] = &[
    "shell",
    "shell_job_status",
    "shell_jobs",
    "shell_job_cancel",
    "monitor_start",
    "browse_skills",
    "load_skill",
    "skill_list_resources",
    "skill_read_resource",
    "skill_invoke_function",
];

/// Every tool the composite of these rows lists, in listing order.
const LISTED: &[&str] = &[
    "task_list",
    "task_get",
    "task_create",
    "task_update",
    "datetime",
    "no_action",
    "apply_patch",
    "view_image",
    "shell",
    "shell_job_status",
    "shell_jobs",
    "shell_job_cancel",
    "monitor_start",
    "blob_save_file",
    "blob_load_file",
    "blob_inspect",
    "web_search",
    "brain_swap",
    "browse_skills",
    "load_skill",
    "skill_list_resources",
    "skill_read_resource",
    "skill_invoke_function",
];

/// Answers every search as completed.
struct AnySearch;

#[async_trait]
impl meerkat_llm_core::WebSearchExecutor for AnySearch {
    async fn execute_web_search(
        &self,
        request: meerkat_core::web_search::WebSearchRequest,
    ) -> Result<meerkat_core::web_search::WebSearchResult, meerkat_llm_core::LlmError> {
        Ok(meerkat_core::web_search::WebSearchResult {
            status: meerkat_core::WebSearchStatus::Completed,
            query: request.query,
            provider: None,
            model: None,
            answer: None,
            evidence: Vec::new(),
            native_events: Vec::new(),
            error: None,
            checked_at: chrono::Utc::now(),
        })
    }
}

/// A builtin that counts how often its definition is built.
struct CountedDefinition(Arc<AtomicUsize>);

const COUNTED: &str = "counted_definition";

#[async_trait]
impl BuiltinTool for CountedDefinition {
    fn name(&self) -> &'static str {
        COUNTED
    }

    fn def(&self) -> ToolDef {
        self.0.fetch_add(1, Ordering::SeqCst);
        ToolDef::new(
            self.name(),
            "Counts the builds of its definition.",
            json!({"type": "object", "properties": {}, "required": []}),
        )
    }

    fn default_enabled(&self) -> bool {
        true
    }

    async fn call(&self, _args: Value) -> Result<ToolOutput, BuiltinToolError> {
        Ok(ToolOutput::Json(json!({})))
    }
}

fn models(names: &[&str]) -> Vec<String> {
    names.iter().map(|name| (*name).to_string()).collect()
}

/// A composite with every family these rows keep definitions of: the task,
/// utility, file and shell tools, the blob file tools, the web search, the
/// model switch and the skill tools. The directory roots its file tools.
struct Composite {
    _root: tempfile::TempDir,
    root: PathBuf,
    staging: Arc<ModelRoutingHandoffStagingSlot>,
    dispatcher: CompositeDispatcher,
}

fn composite() -> Composite {
    let temp = tempfile::tempdir().expect("a directory for the file tools");
    let root = temp.path().to_path_buf();
    let mut policy = ToolPolicyLayer::new();
    for name in ENABLED_BY_POLICY {
        policy = policy.enable_tool(*name);
    }
    let config = BuiltinToolConfig {
        policy,
        ..BuiltinToolConfig::default()
    };
    let shell = ShellConfig {
        enabled: true,
        ..ShellConfig::with_project_root(root.clone())
    };
    let mut dispatcher = CompositeDispatcher::new(
        Arc::new(MemoryTaskStore::new()),
        &config,
        Some(root.clone()),
        Some(shell),
        None,
        None,
    )
    .expect("composite dispatcher");
    dispatcher.register_blob_file_tools(Arc::new(meerkat_store::MemoryBlobStore::default()));
    dispatcher.register_web_search_tool(Arc::new(AnySearch), ToolCategoryOverride::Enable);
    let staging = Arc::new(ModelRoutingHandoffStagingSlot::new());
    dispatcher.register_brain_swap_tool(
        Arc::clone(&staging),
        models(&["model-one", "model-two"]),
        true,
    );
    dispatcher.register_skill_tools(super::tests::stub_skill_tool_set());
    Composite {
        _root: temp,
        root,
        staging,
        dispatcher,
    }
}

/// The same composite with a builtin that counts the builds of its
/// definition.
fn counted_composite(builds: &Arc<AtomicUsize>) -> Composite {
    let mut composite = composite();
    composite
        .dispatcher
        .builtin_tools
        .push(Arc::new(CountedDefinition(Arc::clone(builds))));
    composite
        .dispatcher
        .allowed_tools
        .insert(COUNTED.to_string());
    composite
}

/// `LISTINGS` listings of each kind, all kept alive.
fn listings(
    dispatcher: &CompositeDispatcher,
) -> (Vec<Arc<[ToolCatalogEntry]>>, Vec<Arc<[Arc<ToolDef>]>>) {
    (
        (0..LISTINGS).map(|_| dispatcher.tool_catalog()).collect(),
        (0..LISTINGS).map(|_| dispatcher.tools()).collect(),
    )
}

fn names(tools: &[Arc<ToolDef>]) -> Vec<String> {
    tools.iter().map(|tool| tool.name.to_string()).collect()
}

fn as_json(tool: &ToolDef) -> String {
    serde_json::to_string(tool).expect("a tool definition as JSON")
}

/// The definition `catalog` lists under `name`.
fn listed(catalog: &[ToolCatalogEntry], name: &str) -> Arc<ToolDef> {
    catalog
        .iter()
        .find(|entry| entry.tool.name == name)
        .map(|entry| Arc::clone(&entry.tool))
        .unwrap_or_else(|| panic!("{name} is listed"))
}

/// The cost row: however often the tools are listed, a builtin's definition
/// is built once.
#[test]
fn a_builtin_definition_is_built_once_for_many_listings() {
    let builds = Arc::new(AtomicUsize::new(0));
    let composite = counted_composite(&builds);

    let held = listings(&composite.dispatcher);

    assert_eq!(
        builds.load(Ordering::SeqCst),
        1,
        "{LISTINGS} catalogue listings and {LISTINGS} tool listings build one definition"
    );
    drop(held);
}

/// The same cost for every tool of every family: all the listings hand out
/// one definition of a tool, not one of their own each.
#[test]
fn every_listing_hands_out_the_same_definition_of_a_tool() {
    let composite = composite();

    let (catalogs, lists) = listings(&composite.dispatcher);

    assert_eq!(names(&lists[0]), LISTED, "the tools these rows list");
    let mut definitions: BTreeMap<String, BTreeSet<*const ToolDef>> = BTreeMap::new();
    for tool in catalogs
        .iter()
        .flat_map(|catalog| catalog.iter().map(|entry| &entry.tool))
        .chain(lists.iter().flat_map(|list| list.iter()))
    {
        definitions
            .entry(tool.name.to_string())
            .or_default()
            .insert(Arc::as_ptr(tool));
    }
    let built_again: Vec<String> = definitions
        .iter()
        .filter(|(_, built)| built.len() != 1)
        .map(|(name, built)| format!("{name}: {}", built.len()))
        .collect();
    assert!(
        built_again.is_empty(),
        "{LISTINGS} catalogue listings and {LISTINGS} tool listings, all held, hand out one \
         definition of each tool; definitions handed out: {built_again:?}"
    );
}

/// What a listing shows does not change: at the first listing and at every
/// later one, each entry is the entry built from the tool's own definition,
/// field for field, and the definition serializes to the same bytes.
#[test]
fn a_listing_shows_each_definition_as_its_tool_builds_it() {
    let composite = composite();
    let dispatcher = &composite.dispatcher;
    let mut local: Vec<&dyn BuiltinTool> =
        dispatcher.builtin_tools.iter().map(Arc::as_ref).collect();
    local.extend(
        dispatcher
            .skill_tools
            .as_ref()
            .expect("the skill tools are registered")
            .tools(),
    );
    assert_eq!(
        local.iter().map(|tool| tool.name()).collect::<Vec<_>>(),
        LISTED,
        "every local tool is listed"
    );

    for listing in 1..=3 {
        let built: Vec<ToolCatalogEntry> = local
            .iter()
            .map(|tool| {
                ToolCatalogEntry::session_inline(Arc::new(tool.def()), true)
                    .with_execution_contract(tool.execution_contract())
            })
            .collect();
        let catalog = dispatcher.tool_catalog();
        let tools = dispatcher.tools();
        assert_eq!(catalog.len(), built.len(), "listing {listing}");
        for (shown, built) in catalog.iter().zip(&built) {
            let name = &built.tool.name;
            assert_eq!(shown.tool.name, built.tool.name, "listing {listing}");
            assert_eq!(
                shown.tool.description, built.tool.description,
                "listing {listing}: the description of {name}"
            );
            assert_eq!(
                shown.tool.input_schema, built.tool.input_schema,
                "listing {listing}: the schema of {name}"
            );
            assert_eq!(
                shown.tool.provenance, built.tool.provenance,
                "listing {listing}: the provenance of {name}"
            );
            assert_eq!(
                shown.tool.audience, built.tool.audience,
                "listing {listing}: the audience of {name}"
            );
            assert_eq!(
                as_json(&shown.tool),
                as_json(&built.tool),
                "listing {listing}: {name} as JSON"
            );
            assert_eq!(
                format!("{shown:?}"),
                format!("{built:?}"),
                "listing {listing}: the whole catalogue entry of {name}"
            );
        }
        assert_eq!(tools.len(), built.len(), "listing {listing}");
        for (shown, built) in tools.iter().zip(&built) {
            assert_eq!(
                as_json(shown),
                as_json(&built.tool),
                "listing {listing}: {} in the tool list",
                built.tool.name
            );
        }
    }
}

/// The model switch names the models the session can reach in its schema:
/// registered again with another list, it is listed with that list.
#[test]
fn a_changed_model_list_shows_in_the_model_switch_definition() {
    let mut composite = composite();
    let name = BRAIN_SWAP_TOOL_NAMES[0];
    let offered = |dispatcher: &CompositeDispatcher| {
        let from_catalog = listed(&dispatcher.tool_catalog(), name);
        let from_tools = dispatcher
            .tools()
            .iter()
            .find(|tool| tool.name == name)
            .cloned()
            .expect("the model switch is listed");
        assert_eq!(as_json(&from_catalog), as_json(&from_tools));
        from_catalog.input_schema["properties"]["target_model"]["enum"].clone()
    };

    for _ in 0..LISTINGS {
        assert_eq!(
            offered(&composite.dispatcher),
            json!(["model-one", "model-two"])
        );
    }
    composite.dispatcher.register_brain_swap_tool(
        Arc::clone(&composite.staging),
        models(&["model-one", "model-three", "model-two"]),
        true,
    );
    for _ in 0..LISTINGS {
        assert_eq!(
            offered(&composite.dispatcher),
            json!(["model-one", "model-three", "model-two"]),
            "the definition of the registration that is listed now"
        );
    }
}

/// A builtin that is registered under a name twice, each registration with
/// a description of its own. No constructor or registration method does
/// this.
struct TwiceRegistered(&'static str);

const TWICE: &str = "twice_registered";

#[async_trait]
impl BuiltinTool for TwiceRegistered {
    fn name(&self) -> &'static str {
        TWICE
    }

    fn def(&self) -> ToolDef {
        ToolDef::new(
            self.name(),
            self.0,
            json!({"type": "object", "properties": {}, "required": []}),
        )
    }

    fn default_enabled(&self) -> bool {
        true
    }

    async fn call(&self, _args: Value) -> Result<ToolOutput, BuiltinToolError> {
        Ok(ToolOutput::Json(json!({})))
    }
}

/// Two tools under one name are both listed, each with its own definition,
/// as they were: only the tool that owns a name is listed with a kept
/// definition.
#[test]
fn a_second_tool_of_a_name_is_listed_with_its_own_definition() {
    let registrations = ["The first registration.", "The second registration."];
    let mut composite = composite();
    for description in registrations {
        composite
            .dispatcher
            .builtin_tools
            .push(Arc::new(TwiceRegistered(description)));
    }
    composite.dispatcher.allowed_tools.insert(TWICE.to_string());

    for listing in 1..=3 {
        let in_catalog: Vec<String> = composite
            .dispatcher
            .tool_catalog()
            .iter()
            .filter(|entry| entry.tool.name == TWICE)
            .map(|entry| entry.tool.description.clone())
            .collect();
        let in_tools: Vec<String> = composite
            .dispatcher
            .tools()
            .iter()
            .filter(|tool| tool.name == TWICE)
            .map(|tool| tool.description.clone())
            .collect();
        assert_eq!(in_catalog, registrations, "catalogue listing {listing}");
        assert_eq!(in_tools, registrations, "tool listing {listing}");
    }
}

/// Every registration change builds the definitions again, once: nothing
/// built for an earlier registration is listed after it.
#[test]
fn a_registration_change_builds_the_definitions_again_once() {
    let builds = Arc::new(AtomicUsize::new(0));
    let mut composite = counted_composite(&builds);
    let staging = Arc::clone(&composite.staging);
    let protected = composite.root.join("kept-by-the-host");
    type Change = Box<dyn Fn(&mut CompositeDispatcher)>;
    let changes: Vec<(&str, Change)> = vec![
        (
            "the web search is registered again",
            Box::new(|dispatcher| {
                dispatcher
                    .register_web_search_tool(Arc::new(AnySearch), ToolCategoryOverride::Enable);
            }),
        ),
        (
            "the blob file tools are registered again",
            Box::new(|dispatcher| {
                dispatcher
                    .register_blob_file_tools(Arc::new(meerkat_store::MemoryBlobStore::default()));
            }),
        ),
        (
            "the model switch is registered again",
            Box::new(move |dispatcher| {
                dispatcher.register_brain_swap_tool(
                    Arc::clone(&staging),
                    models(&["model-one", "model-two"]),
                    true,
                );
            }),
        ),
        (
            "the skill tools are registered again",
            Box::new(|dispatcher| {
                dispatcher.register_skill_tools(super::tests::stub_skill_tool_set());
            }),
        ),
        (
            "the host declares its paths",
            Box::new(move |dispatcher| {
                dispatcher.protect_host_paths([protected.clone()]);
            }),
        ),
    ];

    drop(listings(&composite.dispatcher));
    assert_eq!(
        builds.load(Ordering::SeqCst),
        1,
        "listed {LISTINGS} times each way before any change"
    );
    for (changed, (what, change)) in changes.iter().enumerate() {
        let before = composite.dispatcher.tool_catalog();
        change(&mut composite.dispatcher);
        let (catalogs, _lists) = listings(&composite.dispatcher);
        assert_eq!(
            builds.load(Ordering::SeqCst),
            changed + 2,
            "{what}: the definitions are built again, once"
        );
        for name in LISTED {
            let earlier = listed(&before, name);
            let later = listed(&catalogs[0], name);
            assert!(
                !Arc::ptr_eq(&earlier, &later),
                "{what}: {name} is listed with a definition built after the change"
            );
            assert_eq!(as_json(&earlier), as_json(&later), "{what}: {name}");
        }
    }
}

/// A host that declares its paths replaces the file tools, a registration
/// change of its own. On a composite with blob file tools the declaration
/// registers those again, and that advances the generation as well; this
/// composite has none, so nothing else advances it: the generation still
/// advances and the definitions are built again, once.
#[test]
fn declared_host_paths_alone_advance_the_registration_generation() {
    let temp = tempfile::tempdir().expect("a directory for the file tools");
    let root = temp.path().to_path_buf();
    let builds = Arc::new(AtomicUsize::new(0));
    let mut dispatcher = CompositeDispatcher::new(
        Arc::new(MemoryTaskStore::new()),
        &BuiltinToolConfig::default(),
        Some(root.clone()),
        None,
        None,
        None,
    )
    .expect("composite dispatcher");
    dispatcher
        .builtin_tools
        .push(Arc::new(CountedDefinition(Arc::clone(&builds))));
    dispatcher.allowed_tools.insert(COUNTED.to_string());
    assert!(
        dispatcher.blob_tools.is_none(),
        "the composite of this row has no blob file tools"
    );

    drop(listings(&dispatcher));
    assert_eq!(
        builds.load(Ordering::SeqCst),
        1,
        "listed {LISTINGS} times each way before the declaration"
    );
    let before = dispatcher.tool_catalog();
    let generation = dispatcher.builtin_registration_epoch;

    dispatcher.protect_host_paths([root.join("kept-by-the-host")]);

    assert!(
        dispatcher.builtin_registration_epoch > generation,
        "the declaration replaces the file tools: the registration generation advances"
    );
    drop(listings(&dispatcher));
    assert_eq!(
        builds.load(Ordering::SeqCst),
        2,
        "the definitions are built again, once"
    );
    let after = dispatcher.tool_catalog();
    for name in ["apply_patch", "view_image", COUNTED] {
        let earlier = listed(&before, name);
        let later = listed(&after, name);
        assert!(
            !Arc::ptr_eq(&earlier, &later),
            "{name} is listed with a definition built after the declaration"
        );
        assert_eq!(as_json(&earlier), as_json(&later), "{name}");
    }
}

/// The builtins whose definition is read from constants and from what the
/// tool was built with: the composite builds it once for a registration.
const BUILT_ONCE: &[&str] = &[
    "ApplyPatchTool",
    "BlobInspectTool",
    "BlobLoadFileTool",
    "BlobSaveFileTool",
    "BrainSwapTool",
    "BrowseSkillsTool",
    "DateTimeTool",
    "LoadSkillTool",
    "MonitorStartTool",
    "NoActionTool",
    "ShellJobCancelTool",
    "ShellJobStatusTool",
    "ShellJobsListTool",
    "ShellTool",
    "SkillInvokeFunctionTool",
    "SkillListResourcesTool",
    "SkillReadResourceTool",
    "TaskCreateTool",
    "TaskGetTool",
    "TaskListTool",
    "TaskUpdateTool",
    "ViewImageTool",
    "WebSearchTool",
];

/// The builtins whose definition reads something that changes while the
/// tool is registered: the composite builds it at every listing, and leaves
/// the tool out of its kept definitions by name
/// (`the_image_tool_definition_follows_its_planner_at_every_listing`).
const BUILT_AT_EVERY_LISTING: &[&str] = &["GenerateImageTool"];

/// The tools tests of this crate define for themselves.
const OF_A_TEST: &[&str] = &[
    "CountedDefinition",
    "Lookalike",
    "RefusingLocalTool",
    "TwiceRegistered",
];

/// The self type of every `BuiltinTool` implementation in the sources under
/// `dir`: what follows `BuiltinTool for` on a line that opens an `impl`.
fn builtin_implementors(dir: &std::path::Path, implementors: &mut BTreeSet<String>) {
    for entry in std::fs::read_dir(dir).expect("a source directory is listed") {
        let path = entry.expect("a directory entry is read").path();
        if path.is_dir() {
            builtin_implementors(&path, implementors);
            continue;
        }
        if path.extension().is_none_or(|extension| extension != "rs") {
            continue;
        }
        let source = std::fs::read_to_string(&path).expect("a source file is read");
        for line in source.lines() {
            let line = line.trim_start();
            if !line.starts_with("impl") {
                continue;
            }
            if let Some((_, implementor)) = line.split_once("BuiltinTool for ") {
                implementors.insert(implementor.trim_end_matches('{').trim().to_string());
            }
        }
    }
}

/// A builtin's definition is built once for a registration, so it must not
/// change while the tool stays registered. Whether it can is not something
/// a listing can see: this row makes every implementation of `BuiltinTool`
/// in the crate say so, in one of the three lists above. A new builtin is
/// in none of them and fails here until it is read and listed.
#[test]
fn every_builtin_says_how_its_definition_is_listed() {
    // This crate's directory is read when the test runs: cargo, nextest
    // (also from an archive) and the Bazel test rule set CARGO_MANIFEST_DIR
    // for the test process, so an archived test binary never carries the
    // builder's path.
    let sources = PathBuf::from(
        std::env::var_os("CARGO_MANIFEST_DIR")
            .expect("CARGO_MANIFEST_DIR is set for test processes"),
    )
    .join("src");
    let mut implementors = BTreeSet::new();
    builtin_implementors(&sources, &mut implementors);
    let listed_here: Vec<&str> = BUILT_ONCE
        .iter()
        .chain(BUILT_AT_EVERY_LISTING)
        .chain(OF_A_TEST)
        .copied()
        .collect();
    let classified: BTreeSet<String> = listed_here.iter().map(|name| (*name).to_string()).collect();
    assert_eq!(
        classified.len(),
        listed_here.len(),
        "a type is in one of the three lists, once"
    );

    let unclassified: Vec<&String> = implementors.difference(&classified).collect();
    assert!(
        unclassified.is_empty(),
        "these implementations of BuiltinTool are in none of the three lists: {unclassified:?}. \
         Read the tool's `def`: one that reads only constants and what the tool was built with \
         goes into BUILT_ONCE; one that reads anything that changes while the tool is \
         registered must be left out of the composite's kept definitions by name, as the image \
         tool is, and goes into BUILT_AT_EVERY_LISTING; a test's own tool goes into OF_A_TEST"
    );
    let gone: Vec<&String> = classified.difference(&implementors).collect();
    assert!(
        gone.is_empty(),
        "these types are listed and implement BuiltinTool nowhere in the crate: {gone:?}"
    );
}
