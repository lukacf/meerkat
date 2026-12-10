#![allow(clippy::panic)]

//! Skill builtin tool surface tests (C-T §6 #15).
//!
//! Covers the agent-facing tools exposed by
//! `meerkat-tools::builtin::skills`. Post-V4 the surface is strictly typed:
//! every identifier on the wire is `SkillKey = (SourceUuid, SkillName)`, no
//! slash-path parsing.
//!
//! Cases:
//! - browse with no filter returns every listed skill.
//! - browse with `query` narrows by substring match (case-insensitive).
//! - browse with `source_uuid` filter narrows by source.
//! - browse rejects an unparseable `source_uuid`.
//! - browse over a composite with a key remap emits the canonical skill
//!   exactly once, matching the copy load serves.
//! - load returns the skill body + key fields for a known key.
//! - load surfaces `ExecutionFailed` for a missing key.
//! - load rejects a missing `source_uuid` / `skill_name` as
//!   `InvalidArgs`.
//!
//! See `docs/wave-c-prep/test-coverage-audit.md` §6 #15.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::sync::Arc;

use indexmap::IndexMap;
use meerkat_core::skills::{
    SkillArtifact, SkillArtifactContent, SkillDescriptor, SkillDocument, SkillError, SkillFilter,
    SkillKey, SkillKeyRemap, SkillName, SkillRuntime, SkillScope, SkillSource,
    SourceIdentityLineage, SourceIdentityLineageEvent, SourceIdentityRecord,
    SourceIdentityRegistry, SourceIdentityStatus, SourceTransportKind, SourceUuid, apply_filter,
};
use meerkat_skills::source::SourceNode;
use meerkat_skills::{CompositeSkillSource, DefaultSkillEngine, InMemorySkillSource, NamedSource};
use meerkat_tools::BuiltinTool;
use meerkat_tools::builtin::skills::{
    BrowseSkillsTool, LoadSkillTool, SkillInvokeFunctionTool, SkillListResourcesTool,
    SkillReadResourceTool,
};

fn skill_doc(source: &SourceUuid, skill: &str, display: &str, body: &str) -> SkillDocument {
    SkillDocument {
        descriptor: SkillDescriptor {
            key: SkillKey {
                source_uuid: source.clone(),
                skill_name: SkillName::parse(skill).unwrap(),
            },
            name: display.to_string(),
            description: format!("description for {display}"),
            scope: SkillScope::Project,
            metadata: IndexMap::new(),
            capability_requirements: Vec::new(),
            source_name: "project".to_string(),
        },
        body: body.to_string(),
        extensions: IndexMap::new(),
    }
}

fn fixture_runtime() -> (Arc<SkillRuntime>, SourceUuid, SourceUuid) {
    let primary = SourceUuid::parse("dc256086-0d2f-4f61-a307-320d4148107f").unwrap();
    let secondary = SourceUuid::parse("fe52aa61-1111-4a22-9999-bbbbbbbbbbbb").unwrap();

    let docs = vec![
        skill_doc(&primary, "alpha", "Alpha", "# Alpha\n\nbody-alpha"),
        skill_doc(&primary, "beta", "Beta", "# Beta\n\nbody-beta"),
        skill_doc(
            &secondary,
            "gamma",
            "Gamma Helper",
            "# Gamma Helper\n\nbody-gamma",
        ),
    ];

    let source = InMemorySkillSource::new(docs);
    let registry = SourceIdentityRegistry::build(
        vec![
            SourceIdentityRecord {
                source_uuid: primary.clone(),
                display_name: "primary fixture".to_string(),
                transport_kind: SourceTransportKind::Filesystem,
                fingerprint: format!("fixture:{primary}"),
                status: SourceIdentityStatus::Active,
            },
            SourceIdentityRecord {
                source_uuid: secondary.clone(),
                display_name: "secondary fixture".to_string(),
                transport_kind: SourceTransportKind::Filesystem,
                fingerprint: format!("fixture:{secondary}"),
                status: SourceIdentityStatus::Active,
            },
        ],
        Vec::new(),
        Vec::new(),
        Vec::new(),
    )
    .unwrap();
    let engine = DefaultSkillEngine::new(source, Vec::new())
        .with_source_identity_registry(Arc::new(registry));
    let runtime = Arc::new(SkillRuntime::new(Arc::new(engine)));
    (runtime, primary, secondary)
}

fn runtime_with_unknown_source_identity() -> (Arc<SkillRuntime>, SourceUuid) {
    let unknown = SourceUuid::parse("aaaaaaaa-aaaa-4aaa-aaaa-aaaaaaaaaaaa").unwrap();
    let source = InMemorySkillSource::new(vec![skill_doc(
        &unknown,
        "orphaned",
        "Orphaned",
        "# Orphaned\n\nbody-orphaned",
    )]);
    let engine = DefaultSkillEngine::new(source, Vec::new())
        .with_source_identity_registry(Arc::new(SourceIdentityRegistry::default()));
    (Arc::new(SkillRuntime::new(Arc::new(engine))), unknown)
}

/// Composite fixture mirroring the engine remap fixture: a legacy source and
/// a canonical source both hosting `alpha`, with a source-identity remap
/// `legacy/alpha -> canonical/alpha`. Returns the runtime plus both keys.
fn remap_composite_runtime() -> (Arc<SkillRuntime>, SkillKey, SkillKey) {
    let legacy_source = SourceUuid::parse("aaaaaaaa-aaaa-4aaa-aaaa-aaaaaaaaaaaa").unwrap();
    let canonical_source = SourceUuid::parse("bbbbbbbb-bbbb-4bbb-bbbb-bbbbbbbbbbbb").unwrap();
    let legacy_key = SkillKey {
        source_uuid: legacy_source.clone(),
        skill_name: SkillName::parse("alpha").unwrap(),
    };
    let canonical_key = SkillKey {
        source_uuid: canonical_source.clone(),
        skill_name: SkillName::parse("alpha").unwrap(),
    };
    let record = |source_uuid: &SourceUuid, name: &str| SourceIdentityRecord {
        source_uuid: source_uuid.clone(),
        display_name: name.to_string(),
        transport_kind: SourceTransportKind::Filesystem,
        fingerprint: format!("fixture:{name}"),
        status: SourceIdentityStatus::Active,
    };
    let registry = Arc::new(
        SourceIdentityRegistry::build(
            vec![
                record(&legacy_source, "legacy"),
                record(&canonical_source, "canonical"),
            ],
            vec![SourceIdentityLineage {
                event_id: "legacy-to-canonical".to_string(),
                recorded_at_unix_secs: 1,
                required_from_skills: Vec::new(),
                event: SourceIdentityLineageEvent::RenameOrRelocate {
                    from: legacy_source.clone(),
                    to: canonical_source.clone(),
                },
            }],
            vec![SkillKeyRemap {
                from: legacy_key.clone(),
                to: canonical_key.clone(),
                reason: Some("test remap".to_string()),
            }],
            Vec::new(),
        )
        .unwrap(),
    );
    let composite = CompositeSkillSource::from_named_with_registry(
        vec![
            NamedSource::new(
                record(&legacy_source, "legacy"),
                SourceNode::Memory(InMemorySkillSource::new(vec![skill_doc(
                    &legacy_source,
                    "alpha",
                    "Legacy Alpha",
                    "# Legacy Alpha\n\nbody-legacy",
                )])),
            ),
            NamedSource::new(
                record(&canonical_source, "canonical"),
                SourceNode::Memory(InMemorySkillSource::new(vec![skill_doc(
                    &canonical_source,
                    "alpha",
                    "Canonical Alpha",
                    "# Canonical Alpha\n\nbody-canonical",
                )])),
            ),
        ],
        Arc::clone(&registry),
    );
    let engine =
        DefaultSkillEngine::new(composite, Vec::new()).with_source_identity_registry(registry);
    (
        Arc::new(SkillRuntime::new(Arc::new(engine))),
        legacy_key,
        canonical_key,
    )
}

struct HarnessSkillSource {
    doc: SkillDocument,
}

impl HarnessSkillSource {
    fn new(source: &SourceUuid) -> Self {
        Self {
            doc: skill_doc(source, "alpha", "Alpha", "# Alpha\n\nbody-alpha"),
        }
    }

    fn artifact(&self) -> SkillArtifact {
        SkillArtifact {
            path: "README.md".to_string(),
            mime_type: "text/markdown".to_string(),
            byte_length: 12,
        }
    }

    fn require_key(&self, key: &SkillKey) -> Result<(), SkillError> {
        if key == &self.doc.descriptor.key {
            Ok(())
        } else {
            Err(SkillError::NotFound { key: key.clone() })
        }
    }
}

impl SkillSource for HarnessSkillSource {
    async fn list(&self, filter: &SkillFilter) -> Result<Vec<SkillDescriptor>, SkillError> {
        Ok(apply_filter(
            std::slice::from_ref(&self.doc.descriptor),
            filter,
        ))
    }

    async fn load(&self, key: &SkillKey) -> Result<SkillDocument, SkillError> {
        self.require_key(key)?;
        Ok(self.doc.clone())
    }

    async fn list_artifacts(&self, key: &SkillKey) -> Result<Vec<SkillArtifact>, SkillError> {
        self.require_key(key)?;
        Ok(vec![self.artifact()])
    }

    async fn read_artifact(
        &self,
        key: &SkillKey,
        artifact_path: &str,
    ) -> Result<SkillArtifactContent, SkillError> {
        self.require_key(key)?;
        if artifact_path != "README.md" {
            return Err(SkillError::Load(
                format!("missing artifact: {artifact_path}").into(),
            ));
        }
        Ok(SkillArtifactContent {
            path: artifact_path.to_string(),
            mime_type: "text/markdown".to_string(),
            content: "artifact body".to_string(),
        })
    }

    async fn invoke_function(
        &self,
        key: &SkillKey,
        function_name: &meerkat_core::skills::SkillFunctionName,
        arguments: meerkat_core::ToolCallArguments,
    ) -> Result<meerkat_core::skills::SkillFunctionOutput, SkillError> {
        self.require_key(key)?;
        if function_name.as_str() != "echo" {
            return Err(SkillError::Load(
                format!("missing function: {function_name}").into(),
            ));
        }
        meerkat_core::skills::SkillFunctionOutput::from_serialize(
            &serde_json::json!({ "received": arguments.as_value() }),
        )
        .map_err(|err| SkillError::Load(format!("serialize echo output: {err}").into()))
    }
}

fn harness_runtime() -> (Arc<SkillRuntime>, SourceUuid) {
    let source = SourceUuid::parse("dc256086-0d2f-4f61-a307-320d4148107f").unwrap();
    let registry = SourceIdentityRegistry::build(
        vec![SourceIdentityRecord {
            source_uuid: source.clone(),
            display_name: "harness fixture".to_string(),
            transport_kind: SourceTransportKind::Filesystem,
            fingerprint: format!("fixture:{source}"),
            status: SourceIdentityStatus::Active,
        }],
        Vec::new(),
        Vec::new(),
        Vec::new(),
    )
    .unwrap();
    let engine = DefaultSkillEngine::new(HarnessSkillSource::new(&source), Vec::new())
        .with_source_identity_registry(Arc::new(registry));
    (Arc::new(SkillRuntime::new(Arc::new(engine))), source)
}

#[tokio::test]
async fn browse_no_filter_returns_all_skills() {
    let (runtime, _primary, _secondary) = fixture_runtime();
    let tool = BrowseSkillsTool::new(runtime);

    // Pre-condition: tool is named and has a definition.
    assert_eq!(tool.name(), "browse_skills");
    let def = tool.def();
    assert_eq!(def.name, "browse_skills");

    let output = tool.call(serde_json::json!({})).await.unwrap();
    let json = output.into_json().unwrap();
    let skills = json["skills"].as_array().unwrap();
    assert_eq!(skills.len(), 3, "no filter = all skills; got {json}");

    let names: Vec<&str> = skills
        .iter()
        .map(|s| s["skill_name"].as_str().unwrap())
        .collect();
    // BTreeMap ordering inside InMemorySkillSource → deterministic order.
    assert!(names.contains(&"alpha"));
    assert!(names.contains(&"beta"));
    assert!(names.contains(&"gamma"));
}

#[tokio::test]
async fn browse_query_filter_narrows_case_insensitive() {
    let (runtime, _p, _s) = fixture_runtime();
    let tool = BrowseSkillsTool::new(runtime);

    let output = tool
        .call(serde_json::json!({ "query": "HELPER" }))
        .await
        .unwrap();
    let json = output.into_json().unwrap();
    let skills = json["skills"].as_array().unwrap();
    assert_eq!(
        skills.len(),
        1,
        "only gamma's description mentions 'Helper'; got {json}"
    );
    assert_eq!(skills[0]["skill_name"].as_str().unwrap(), "gamma");
}

#[tokio::test]
async fn browse_source_uuid_filter_narrows_by_source() {
    let (runtime, _primary, secondary) = fixture_runtime();
    let tool = BrowseSkillsTool::new(runtime);

    let output = tool
        .call(serde_json::json!({ "source_uuid": secondary.to_string() }))
        .await
        .unwrap();
    let json = output.into_json().unwrap();
    let skills = json["skills"].as_array().unwrap();
    assert_eq!(skills.len(), 1, "only secondary has one skill");
    assert_eq!(skills[0]["skill_name"].as_str().unwrap(), "gamma");
    assert_eq!(
        skills[0]["source_uuid"].as_str().unwrap(),
        secondary.to_string()
    );
}

#[tokio::test]
async fn browse_rejects_unparseable_source_uuid() {
    let (runtime, _p, _s) = fixture_runtime();
    let tool = BrowseSkillsTool::new(runtime);

    let err = tool
        .call(serde_json::json!({ "source_uuid": "not-a-uuid" }))
        .await
        .unwrap_err();

    match &err {
        meerkat_tools::BuiltinToolError::ExecutionFailed(msg) => {
            assert!(
                msg.to_lowercase().contains("uuid"),
                "ExecutionFailed message must name the parse failure; got {msg:?}",
            );
        }
        other => panic!("expected ExecutionFailed for bad uuid, got {other:?}"),
    }
}

#[tokio::test]
async fn browse_surfaces_source_identity_registry_failures() {
    let (runtime, unknown) = runtime_with_unknown_source_identity();
    let tool = BrowseSkillsTool::new(runtime);

    let err = tool.call(serde_json::json!({})).await.unwrap_err();

    match &err {
        meerkat_tools::BuiltinToolError::ExecutionFailed(msg) => {
            assert!(
                msg.contains("source identity resolution failed"),
                "browse failure must name source identity resolution; got {msg:?}",
            );
            assert!(
                msg.contains(&unknown.to_string()),
                "browse failure must identify the failing source; got {msg:?}",
            );
            assert!(
                msg.contains("source unknown"),
                "browse failure must include the registry failure; got {msg:?}",
            );
        }
        other => panic!("expected ExecutionFailed for source identity failure, got {other:?}"),
    }
}

/// Browse over a composite with a key remap must emit the canonical skill
/// EXACTLY ONCE, advertising the copy `load` actually serves (the canonical
/// host), never the remapped-away duplicate.
#[tokio::test]
async fn browse_emits_remapped_canonical_skill_once_matching_load() {
    let (runtime, legacy_key, canonical_key) = remap_composite_runtime();
    let browse = BrowseSkillsTool::new(Arc::clone(&runtime));

    let output = browse.call(serde_json::json!({})).await.unwrap();
    let json = output.into_json().unwrap();
    let skills = json["skills"].as_array().unwrap();

    assert_eq!(
        skills.len(),
        1,
        "the remapped canonical skill must browse exactly once; got {json}"
    );
    let entry = &skills[0];
    assert_eq!(
        entry["source_uuid"].as_str().unwrap(),
        canonical_key.source_uuid.to_string(),
        "browse must advertise the canonical host key; got {json}"
    );
    assert_eq!(
        entry["skill_name"].as_str().unwrap(),
        canonical_key.skill_name.as_str()
    );
    assert_eq!(
        entry["name"].as_str().unwrap(),
        "Canonical Alpha",
        "browse must carry the loadable copy's display name; got {json}"
    );
    assert_eq!(
        entry["description"].as_str().unwrap(),
        "description for Canonical Alpha",
        "browse must carry the loadable copy's description; got {json}"
    );

    // Load through the remapped-away key: the runtime must serve exactly the
    // copy browse advertised.
    let load = LoadSkillTool::new(runtime);
    let loaded = load
        .call(serde_json::json!({
            "source_uuid": legacy_key.source_uuid.to_string(),
            "skill_name": legacy_key.skill_name.as_str(),
        }))
        .await
        .unwrap();
    let loaded = loaded.into_json().unwrap();

    assert_eq!(
        loaded["source_uuid"], entry["source_uuid"],
        "browse and load must agree on the served key; got browse={entry} load={loaded}"
    );
    assert_eq!(loaded["skill_name"], entry["skill_name"]);
    assert_eq!(
        loaded["name"], entry["name"],
        "browse and load must agree on the served copy; got browse={entry} load={loaded}"
    );
    assert!(
        loaded["body"].as_str().unwrap().contains("body-canonical"),
        "load must serve the canonical host body; got {loaded}"
    );
}

#[tokio::test]
async fn load_returns_body_and_key_fields_for_known_skill() {
    let (runtime, primary, _s) = fixture_runtime();
    let tool = LoadSkillTool::new(runtime);

    let output = tool
        .call(serde_json::json!({
            "source_uuid": primary.to_string(),
            "skill_name": "alpha",
        }))
        .await
        .unwrap();
    let json = output.into_json().unwrap();

    assert_eq!(json["skill_name"].as_str().unwrap(), "alpha");
    assert_eq!(json["source_uuid"].as_str().unwrap(), primary.to_string());
    let body = json["body"].as_str().unwrap();
    assert!(
        body.contains("body-alpha"),
        "rendered body must contain the source body; got {body:?}"
    );
    assert!(
        json["byte_size"].as_u64().unwrap() > 0,
        "byte_size must be nonzero for a real skill"
    );
}

#[tokio::test]
async fn load_missing_skill_surfaces_execution_failure() {
    let (runtime, primary, _s) = fixture_runtime();
    let tool = LoadSkillTool::new(runtime);

    let err = tool
        .call(serde_json::json!({
            "source_uuid": primary.to_string(),
            "skill_name": "ghost",
        }))
        .await
        .unwrap_err();

    match &err {
        meerkat_tools::BuiltinToolError::ExecutionFailed(_) => {}
        other => panic!("load of unknown skill must return ExecutionFailed; got {other:?}"),
    }
}

#[tokio::test]
async fn load_missing_required_args_returns_invalid_args() {
    let (runtime, _p, _s) = fixture_runtime();
    let tool = LoadSkillTool::new(runtime);

    let err = tool.call(serde_json::json!({})).await.unwrap_err();
    match &err {
        meerkat_tools::BuiltinToolError::InvalidArgs(msg) => {
            assert!(
                msg.contains("source_uuid"),
                "InvalidArgs must name the missing field; got {msg:?}"
            );
        }
        other => panic!("expected InvalidArgs for empty payload; got {other:?}"),
    }

    let err = tool
        .call(serde_json::json!({ "source_uuid": "dc256086-0d2f-4f61-a307-320d4148107f" }))
        .await
        .unwrap_err();
    match &err {
        meerkat_tools::BuiltinToolError::InvalidArgs(msg) => {
            assert!(
                msg.contains("skill_name"),
                "InvalidArgs must name the missing skill_name; got {msg:?}"
            );
        }
        other => panic!("expected InvalidArgs for missing skill_name; got {other:?}"),
    }
}

#[tokio::test]
async fn browse_output_always_carries_typed_key_fields() {
    let (runtime, _p, _s) = fixture_runtime();
    let tool = BrowseSkillsTool::new(runtime);

    let output = tool.call(serde_json::json!({})).await.unwrap();
    let json = output.into_json().unwrap();
    let skills = json["skills"].as_array().unwrap();

    // Each result must have typed key fields on every row — no legacy
    // slash path, no bare `id`. This is the V4 wire discipline check.
    for entry in skills {
        let obj = entry.as_object().expect("skill rows are objects");
        assert!(
            obj.contains_key("source_uuid"),
            "each row must carry source_uuid; got {entry}",
        );
        assert!(
            obj.contains_key("skill_name"),
            "each row must carry skill_name; got {entry}",
        );
        // Parse both halves to confirm they're typed-safe.
        SourceUuid::parse(obj["source_uuid"].as_str().unwrap()).unwrap();
        SkillName::parse(obj["skill_name"].as_str().unwrap()).unwrap();
    }
}

#[tokio::test]
async fn list_resources_returns_artifact_metadata_for_known_skill() {
    let (runtime, source) = harness_runtime();
    let tool = SkillListResourcesTool::new(runtime);

    let output = tool
        .call(serde_json::json!({
            "source_uuid": source.to_string(),
            "skill_name": "alpha",
        }))
        .await
        .unwrap();
    let json = output.into_json().unwrap();
    let artifacts = json["artifacts"].as_array().unwrap();

    assert_eq!(artifacts.len(), 1);
    assert_eq!(artifacts[0]["path"].as_str().unwrap(), "README.md");
    assert_eq!(artifacts[0]["mime_type"].as_str().unwrap(), "text/markdown");
}

#[tokio::test]
async fn read_resource_returns_artifact_content_for_known_path() {
    let (runtime, source) = harness_runtime();
    let tool = SkillReadResourceTool::new(runtime);

    let output = tool
        .call(serde_json::json!({
            "source_uuid": source.to_string(),
            "skill_name": "alpha",
            "path": "README.md",
        }))
        .await
        .unwrap();
    let json = output.into_json().unwrap();

    assert_eq!(json["artifact"]["path"].as_str().unwrap(), "README.md");
    assert_eq!(
        json["artifact"]["content"].as_str().unwrap(),
        "artifact body"
    );
}

#[tokio::test]
async fn read_resource_missing_path_returns_invalid_args() {
    let (runtime, source) = harness_runtime();
    let tool = SkillReadResourceTool::new(runtime);

    let err = tool
        .call(serde_json::json!({
            "source_uuid": source.to_string(),
            "skill_name": "alpha",
        }))
        .await
        .unwrap_err();

    match &err {
        meerkat_tools::BuiltinToolError::InvalidArgs(msg) => {
            assert!(
                msg.contains("path"),
                "InvalidArgs must name the missing path; got {msg:?}"
            );
        }
        other => panic!("expected InvalidArgs for missing path; got {other:?}"),
    }
}

#[tokio::test]
async fn invoke_function_passes_typed_key_and_default_arguments() {
    let (runtime, source) = harness_runtime();
    let tool = SkillInvokeFunctionTool::new(runtime);

    let output = tool
        .call(serde_json::json!({
            "source_uuid": source.to_string(),
            "skill_name": "alpha",
            "function_name": "echo",
        }))
        .await
        .unwrap();
    let json = output.into_json().unwrap();

    assert_eq!(json["function_name"].as_str().unwrap(), "echo");
    // Default arguments are the canonical empty object — the typed
    // `ToolCallArguments` ingress never fabricates `null` arguments.
    assert_eq!(
        json["output"]["received"],
        serde_json::json!({}),
        "default arguments must be the empty object, got {json}"
    );
}

/// K1 regression: non-object `arguments` are rejected fail-closed at the tool
/// ingress (typed `ToolCallArguments` parse), never ferried to the engine.
#[tokio::test]
async fn invoke_function_rejects_non_object_arguments() {
    let (runtime, source) = harness_runtime();
    let tool = SkillInvokeFunctionTool::new(runtime);

    let err = tool
        .call(serde_json::json!({
            "source_uuid": source.to_string(),
            "skill_name": "alpha",
            "function_name": "echo",
            "arguments": "not-an-object",
        }))
        .await
        .unwrap_err();
    match &err {
        meerkat_tools::BuiltinToolError::InvalidArgs(msg) => {
            assert!(
                msg.contains("object"),
                "rejection must name the object-shape contract; got {msg:?}"
            );
        }
        other => panic!("expected InvalidArgs for non-object arguments; got {other:?}"),
    }
}

/// K1 regression: degenerate function identity is rejected at ingress by the
/// typed `SkillFunctionName` parse.
#[tokio::test]
async fn invoke_function_rejects_empty_function_name() {
    let (runtime, source) = harness_runtime();
    let tool = SkillInvokeFunctionTool::new(runtime);

    let err = tool
        .call(serde_json::json!({
            "source_uuid": source.to_string(),
            "skill_name": "alpha",
            "function_name": "  ",
        }))
        .await
        .unwrap_err();
    assert!(
        matches!(err, meerkat_tools::BuiltinToolError::InvalidArgs(_)),
        "whitespace function_name must fail typed at ingress; got {err:?}"
    );
}

#[tokio::test]
async fn invoke_function_preserves_structured_arguments() {
    let (runtime, source) = harness_runtime();
    let tool = SkillInvokeFunctionTool::new(runtime);

    let output = tool
        .call(serde_json::json!({
            "source_uuid": source.to_string(),
            "skill_name": "alpha",
            "function_name": "echo",
            "arguments": { "subject": "typed" },
        }))
        .await
        .unwrap();
    let json = output.into_json().unwrap();

    assert_eq!(
        json["output"]["received"]["subject"].as_str().unwrap(),
        "typed"
    );
}

// ---------------------------------------------------------------------------
// `skill_list_resources` and the "not found" answer.
//
// The `SkillSource::list_artifacts` default answers `SkillError::NotFound`
// for every key, so that answer alone does not say the skill is missing. The
// tool must not report a skill the skill listing shows as not found, must
// keep an empty listing a success, and must not reveal a skill the listing
// hides.
// ---------------------------------------------------------------------------

/// Whether `browse_skills`, filtered to the key's source, shows `key`: the
/// skill listing a caller of the skill tools sees.
async fn browse_shows(runtime: &Arc<SkillRuntime>, key: &SkillKey) -> bool {
    let json = BrowseSkillsTool::new(Arc::clone(runtime))
        .call(serde_json::json!({ "source_uuid": key.source_uuid.to_string() }))
        .await
        .unwrap()
        .into_json()
        .unwrap();
    let source_uuid = key.source_uuid.to_string();
    json["skills"].as_array().unwrap().iter().any(|skill| {
        skill["source_uuid"].as_str() == Some(source_uuid.as_str())
            && skill["skill_name"].as_str() == Some(key.skill_name.as_str())
    })
}

/// Row A: a skill the listing shows, held by a source that answers the
/// `list_artifacts` default (the in-memory source inherits it).
#[tokio::test]
async fn list_resources_of_a_listed_skill_with_no_resource_listing_does_not_say_not_found() {
    let (runtime, primary, _secondary) = fixture_runtime();
    let key = SkillKey {
        source_uuid: primary.clone(),
        skill_name: SkillName::parse("alpha").unwrap(),
    };

    // The skill listing shows the key.
    assert!(browse_shows(&runtime, &key).await);

    let err = SkillListResourcesTool::new(runtime)
        .call(serde_json::json!({
            "source_uuid": primary.to_string(),
            "skill_name": "alpha",
        }))
        .await
        .unwrap_err();
    // An error, not an empty listing: the call above did not succeed.
    let meerkat_tools::BuiltinToolError::ExecutionFailed(message) = &err else {
        panic!("a listed skill without a resource listing is an execution failure; got {err:?}");
    };

    let not_found = SkillError::NotFound { key: key.clone() }.to_string();
    assert!(
        !message.contains(&not_found),
        "a listed skill must not be reported as not found; got: {message}"
    );
    assert!(
        message.contains(&format!("The skill {key} is listed")),
        "the diagnostic names the key and says it is listed; got: {message}"
    );
    assert!(
        message.contains("no source returned a resource listing for it"),
        "the diagnostic says no source returned a resource listing; got: {message}"
    );
    assert!(
        message.contains("This is not an empty listing"),
        "the diagnostic says this is not an empty listing; got: {message}"
    );
    assert!(
        message.contains("If load_skill is available, call it with this key to use the skill."),
        "the diagnostic suggests one conditional next step; got: {message}"
    );
    // It states the two observations only: no source is named (the fixture's
    // source name is "project").
    assert!(
        !message.contains("project"),
        "the diagnostic names no source; got: {message}"
    );
}

/// A runtime whose one skill requires a capability the engine does not have,
/// so the skill listing hides it.
fn hidden_skill_runtime() -> (Arc<SkillRuntime>, SkillKey) {
    let source = SourceUuid::parse("dc256086-0d2f-4f61-a307-320d4148107f").unwrap();
    let mut doc = skill_doc(&source, "gated", "Gated", "# Gated\n\nbody-gated");
    doc.descriptor.capability_requirements =
        vec![meerkat_core::skills::CapabilityId::parse("shell").unwrap()];
    let key = doc.descriptor.key.clone();
    let registry = SourceIdentityRegistry::build(
        vec![SourceIdentityRecord {
            source_uuid: source.clone(),
            display_name: "gated fixture".to_string(),
            transport_kind: SourceTransportKind::Filesystem,
            fingerprint: format!("fixture:{source}"),
            status: SourceIdentityStatus::Active,
        }],
        Vec::new(),
        Vec::new(),
        Vec::new(),
    )
    .unwrap();
    // No capability is available to this engine.
    let engine = DefaultSkillEngine::new(InMemorySkillSource::new(vec![doc]), Vec::new())
        .with_source_identity_registry(Arc::new(registry));
    (Arc::new(SkillRuntime::new(Arc::new(engine))), key)
}

/// Row E: a skill the skill listing hides from this caller stays not found,
/// byte for byte, although a source holds it: the diagnostic of row A must
/// never reveal it.
#[tokio::test]
async fn list_resources_of_a_skill_the_listing_hides_stays_not_found() {
    let (runtime, key) = hidden_skill_runtime();

    // The skill listing does not show the key.
    assert!(!browse_shows(&runtime, &key).await);

    let err = SkillListResourcesTool::new(runtime)
        .call(serde_json::json!({
            "source_uuid": key.source_uuid.to_string(),
            "skill_name": key.skill_name.as_str(),
        }))
        .await
        .unwrap_err();
    let meerkat_tools::BuiltinToolError::ExecutionFailed(message) = &err else {
        panic!("a hidden skill is an execution failure; got {err:?}");
    };
    assert_eq!(message, &SkillError::NotFound { key }.to_string());
}

/// A source that holds one skill and whose listing fails. It inherits the
/// `list_artifacts` default.
struct FailingListSource {
    doc: SkillDocument,
}

impl SkillSource for FailingListSource {
    async fn list(&self, _filter: &SkillFilter) -> Result<Vec<SkillDescriptor>, SkillError> {
        Err(SkillError::Load(
            "fixture: the listing cannot be read".into(),
        ))
    }

    async fn load(&self, key: &SkillKey) -> Result<SkillDocument, SkillError> {
        if key == &self.doc.descriptor.key {
            Ok(self.doc.clone())
        } else {
            Err(SkillError::NotFound { key: key.clone() })
        }
    }
}

/// Row F: when the skill listing itself cannot be read, the answer stays not
/// found, byte for byte: a fact that could not be read is not taken as
/// "listed", even for a key the source holds.
#[tokio::test]
async fn list_resources_stays_not_found_when_the_skill_listing_fails() {
    let source = SourceUuid::parse("dc256086-0d2f-4f61-a307-320d4148107f").unwrap();
    let doc = skill_doc(&source, "alpha", "Alpha", "# Alpha\n\nbody-alpha");
    let key = doc.descriptor.key.clone();
    let registry = SourceIdentityRegistry::build(
        vec![SourceIdentityRecord {
            source_uuid: source.clone(),
            display_name: "failing listing fixture".to_string(),
            transport_kind: SourceTransportKind::Filesystem,
            fingerprint: format!("fixture:{source}"),
            status: SourceIdentityStatus::Active,
        }],
        Vec::new(),
        Vec::new(),
        Vec::new(),
    )
    .unwrap();
    let engine = DefaultSkillEngine::new(FailingListSource { doc }, Vec::new())
        .with_source_identity_registry(Arc::new(registry));
    let runtime = Arc::new(SkillRuntime::new(Arc::new(engine)));

    // The skill listing fails, for the engine and for `browse_skills`.
    let filter = SkillFilter {
        source_uuid: Some(source.clone()),
        ..SkillFilter::default()
    };
    assert!(runtime.list_all_with_provenance(&filter).await.is_err());
    assert!(
        BrowseSkillsTool::new(Arc::clone(&runtime))
            .call(serde_json::json!({ "source_uuid": source.to_string() }))
            .await
            .is_err()
    );
    // The resource listing itself answers the typed not found.
    assert!(matches!(
        runtime.list_artifacts(&key).await,
        Err(SkillError::NotFound { .. })
    ));

    let err = SkillListResourcesTool::new(runtime)
        .call(serde_json::json!({
            "source_uuid": key.source_uuid.to_string(),
            "skill_name": key.skill_name.as_str(),
        }))
        .await
        .unwrap_err();
    let meerkat_tools::BuiltinToolError::ExecutionFailed(message) = &err else {
        panic!("a failed skill listing is an execution failure; got {err:?}");
    };
    assert_eq!(message, &SkillError::NotFound { key }.to_string());
}

/// Row B: a key no source holds stays not found, typed at the runtime and in
/// the tool's text.
#[tokio::test]
async fn list_resources_of_a_missing_key_stays_not_found() {
    let (runtime, primary, _secondary) = fixture_runtime();
    let key = SkillKey {
        source_uuid: primary.clone(),
        skill_name: SkillName::parse("ghost").unwrap(),
    };

    match runtime.list_artifacts(&key).await {
        Err(SkillError::NotFound { key: missing }) => assert_eq!(missing, key),
        other => panic!("a missing key is SkillError::NotFound; got {other:?}"),
    }

    let err = SkillListResourcesTool::new(runtime)
        .call(serde_json::json!({
            "source_uuid": primary.to_string(),
            "skill_name": "ghost",
        }))
        .await
        .unwrap_err();
    let meerkat_tools::BuiltinToolError::ExecutionFailed(message) = &err else {
        panic!("a missing key is an execution failure; got {err:?}");
    };
    assert_eq!(message, &SkillError::NotFound { key }.to_string());
}

/// The embedded skill row C's later source serves. Registered in this test
/// binary only; no other case here reads the embedded source.
const LATER_SOURCE_SKILL: &str = "listed-by-a-later-source";
const LATER_SOURCE_REFERENCE: &str = "# Guide\n\nserved by the embedded source";

inventory::submit! {
    meerkat_skills::SkillRegistration {
        id: LATER_SOURCE_SKILL,
        name: "Listed By A Later Source",
        description: "fixture: an embedded skill with one reference document",
        scope: SkillScope::Builtin,
        requires_capabilities: &[],
        body: "# Listed By A Later Source\n\nbody-embedded",
        extensions: &[("references/guide.md", LATER_SOURCE_REFERENCE)],
    }
}

/// A composite whose first source holds the skill and inherits the
/// `list_artifacts` default, and whose later source (embedded) holds the same
/// key and lists its artifacts.
fn first_cannot_list_later_can_composite()
-> (CompositeSkillSource, Arc<SourceIdentityRegistry>, SkillKey) {
    let builtin = SourceUuid::builtin();
    let key = SkillKey::builtin(SkillName::parse(LATER_SOURCE_SKILL).unwrap());
    let record = |name: &str, transport_kind: SourceTransportKind| SourceIdentityRecord {
        source_uuid: builtin.clone(),
        display_name: name.to_string(),
        transport_kind,
        fingerprint: format!("fixture:{name}"),
        status: SourceIdentityStatus::Active,
    };
    let registry = Arc::new(
        SourceIdentityRegistry::build(
            vec![record("later-can-list", SourceTransportKind::Embedded)],
            Vec::new(),
            Vec::new(),
            Vec::new(),
        )
        .unwrap(),
    );
    let composite = CompositeSkillSource::from_named_with_registry(
        vec![
            NamedSource::new(
                record("first-cannot-list", SourceTransportKind::Filesystem),
                SourceNode::Memory(InMemorySkillSource::new(vec![skill_doc(
                    &builtin,
                    LATER_SOURCE_SKILL,
                    "First Copy",
                    "# First Copy\n\nbody-first",
                )])),
            ),
            NamedSource::new(
                record("later-can-list", SourceTransportKind::Embedded),
                SourceNode::Embedded(meerkat_skills::EmbeddedSkillSource::new()),
            ),
        ],
        Arc::clone(&registry),
    );
    (composite, registry, key)
}

/// Row C: a source that holds the skill and returns no resource listing does
/// not stop a later source that holds it and returns one.
#[tokio::test]
async fn list_resources_reaches_a_later_source_that_can_list_past_one_that_cannot() {
    let (composite, registry, key) = first_cannot_list_later_can_composite();
    let expected = SkillArtifact {
        path: "references/guide.md".to_string(),
        mime_type: "text/markdown".to_string(),
        byte_length: LATER_SOURCE_REFERENCE.len(),
    };

    // The first source holds the skill (it serves the load) and has no
    // resource listing of its own.
    let loaded = composite.load(&key).await.unwrap();
    assert_eq!(loaded.descriptor.source_name, "first-cannot-list");
    let first_alone = InMemorySkillSource::new(vec![skill_doc(
        &SourceUuid::builtin(),
        LATER_SOURCE_SKILL,
        "First Copy",
        "# First Copy\n\nbody-first",
    )]);
    assert!(first_alone.load(&key).await.is_ok());
    assert!(first_alone.list_artifacts(&key).await.is_err());

    // The composite answers with the later source's artifacts.
    assert_eq!(
        composite.list_artifacts(&key).await.unwrap(),
        vec![expected.clone()]
    );

    // And so does the tool over the engine.
    let engine =
        DefaultSkillEngine::new(composite, Vec::new()).with_source_identity_registry(registry);
    let runtime = Arc::new(SkillRuntime::new(Arc::new(engine)));
    let json = SkillListResourcesTool::new(runtime)
        .call(serde_json::json!({
            "source_uuid": key.source_uuid.to_string(),
            "skill_name": key.skill_name.as_str(),
        }))
        .await
        .unwrap()
        .into_json()
        .unwrap();
    assert_eq!(
        json["artifacts"],
        serde_json::to_value(vec![expected]).unwrap()
    );
}

/// The embedded skill of row D: its source lists artifacts and it has none.
/// Registered in this test binary only.
const NO_RESOURCES_SKILL: &str = "listing-source-no-resources";

inventory::submit! {
    meerkat_skills::SkillRegistration {
        id: NO_RESOURCES_SKILL,
        name: "Listing Source No Resources",
        description: "fixture: an embedded skill without a reference document",
        scope: SkillScope::Builtin,
        requires_capabilities: &[],
        body: "# Listing Source No Resources\n\nbody-embedded",
        extensions: &[],
    }
}

/// Row D: a source that lists artifacts and has none for an existing skill
/// answers a successful empty list: not an error, and not the diagnostic of
/// row A.
#[tokio::test]
async fn list_resources_of_an_existing_skill_with_no_resources_is_an_empty_success() {
    let key = SkillKey::builtin(SkillName::parse(NO_RESOURCES_SKILL).unwrap());
    // The engine's default registry holds the builtin source.
    let engine = DefaultSkillEngine::new(meerkat_skills::EmbeddedSkillSource::new(), Vec::new());
    let runtime = Arc::new(SkillRuntime::new(Arc::new(engine)));
    let args = serde_json::json!({
        "source_uuid": key.source_uuid.to_string(),
        "skill_name": key.skill_name.as_str(),
    });

    // The skill exists: the same key loads.
    let loaded = LoadSkillTool::new(Arc::clone(&runtime))
        .call(args.clone())
        .await
        .unwrap()
        .into_json()
        .unwrap();
    assert_eq!(loaded["skill_name"].as_str().unwrap(), NO_RESOURCES_SKILL);

    assert_eq!(
        runtime.list_artifacts(&key).await.unwrap(),
        Vec::<SkillArtifact>::new()
    );

    let json = SkillListResourcesTool::new(runtime)
        .call(args)
        .await
        .unwrap()
        .into_json()
        .unwrap();
    assert_eq!(json["artifacts"], serde_json::json!([]));
    assert_eq!(json["skill_name"].as_str().unwrap(), NO_RESOURCES_SKILL);
}

// ---------------------------------------------------------------------------
// The resource tools over an installed filesystem skill.
// ---------------------------------------------------------------------------

/// The source id of the filesystem fixture.
const FILESYSTEM_SOURCE: &str = "7a1c0f8e-5b2d-4c3a-9e6f-1d2b3c4d5e6f";

/// The one Markdown file of the fixture skill's `references` directory.
const FILESYSTEM_GUIDE: &str = "# Guide\n\nserved from the skill's own directory\n";

/// Writes an installed filesystem skill: `<root>/<skill>/SKILL.md`.
fn write_filesystem_skill(root: &std::path::Path, skill: &str) {
    let dir = root.join(skill);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("SKILL.md"),
        format!("---\nname: {skill}\ndescription: {skill} description\n---\n# {skill}\n"),
    )
    .unwrap();
}

/// Writes one file into the `references` directory of an installed skill.
fn write_filesystem_reference(root: &std::path::Path, skill: &str, name: &str, content: &str) {
    let dir = root.join(skill).join("references");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join(name), content).unwrap();
}

fn filesystem_key(skill: &str) -> SkillKey {
    SkillKey {
        source_uuid: SourceUuid::parse(FILESYSTEM_SOURCE).unwrap(),
        skill_name: SkillName::parse(skill).unwrap(),
    }
}

/// A filesystem source over `root` as a host builds it without naming any
/// skill for resources.
fn filesystem_source(root: &std::path::Path) -> meerkat_skills::FilesystemSkillSource {
    meerkat_skills::FilesystemSkillSource::new_with_identity(
        root.to_path_buf(),
        SkillScope::Project,
        SourceUuid::parse(FILESYSTEM_SOURCE).unwrap(),
        Default::default(),
    )
}

/// A runtime over the composite the resolver builds: the embedded source
/// first, then `filesystem`.
fn embedded_then_filesystem_runtime(
    filesystem: meerkat_skills::FilesystemSkillSource,
) -> Arc<SkillRuntime> {
    embedded_then_filesystem_runtime_with(filesystem, Vec::new())
}

/// The same composite, for the session `session` describes.
fn embedded_then_filesystem_runtime_with(
    filesystem: meerkat_skills::FilesystemSkillSource,
    session: Vec<meerkat_core::skills::CapabilityId>,
) -> Arc<SkillRuntime> {
    let record = |source_uuid: SourceUuid, name: &str, transport_kind: SourceTransportKind| {
        SourceIdentityRecord {
            source_uuid,
            display_name: name.to_string(),
            transport_kind,
            fingerprint: format!("fixture:{name}"),
            status: SourceIdentityStatus::Active,
        }
    };
    let embedded = record(
        SourceUuid::builtin(),
        "embedded",
        SourceTransportKind::Embedded,
    );
    let installed = record(
        SourceUuid::parse(FILESYSTEM_SOURCE).unwrap(),
        "installed",
        SourceTransportKind::Filesystem,
    );
    let registry = Arc::new(
        SourceIdentityRegistry::build(
            vec![embedded.clone(), installed.clone()],
            Vec::new(),
            Vec::new(),
            Vec::new(),
        )
        .unwrap(),
    );
    let composite = CompositeSkillSource::from_named_with_registry(
        vec![
            NamedSource::new(
                embedded,
                SourceNode::Embedded(meerkat_skills::EmbeddedSkillSource::new()),
            ),
            NamedSource::new(installed, SourceNode::Filesystem(filesystem)),
        ],
        Arc::clone(&registry),
    );
    let engine =
        DefaultSkillEngine::new(composite, session).with_source_identity_registry(registry);
    Arc::new(SkillRuntime::new(Arc::new(engine)))
}

fn key_args(key: &SkillKey) -> serde_json::Value {
    serde_json::json!({
        "source_uuid": key.source_uuid.to_string(),
        "skill_name": key.skill_name.as_str(),
    })
}

fn read_args(key: &SkillKey, path: &str) -> serde_json::Value {
    serde_json::json!({
        "source_uuid": key.source_uuid.to_string(),
        "skill_name": key.skill_name.as_str(),
        "path": path,
    })
}

/// The text of a resource tool's execution failure.
fn execution_failure(
    result: Result<meerkat_tools::builtin::ToolOutput, meerkat_tools::BuiltinToolError>,
) -> String {
    match result {
        Err(meerkat_tools::BuiltinToolError::ExecutionFailed(message)) => message,
        other => panic!("expected an execution failure; got {other:?}"),
    }
}

/// What `skill_list_resources` answers for a listed skill for which no
/// source returned a resource listing.
fn listed_without_listing(key: &SkillKey) -> String {
    format!(
        "The skill {key} is listed, but no source returned a resource listing for it. \
         This is not an empty listing. If load_skill is available, call it with this key to \
         use the skill."
    )
}

/// Default off, filesystem skill: a host that names no skill for resources
/// gets the answers of before, byte for byte, although the skill's directory
/// holds Markdown: the listed-skill error for the listing, not found for the
/// read.
#[tokio::test]
async fn resource_tools_default_off_answer_a_filesystem_skill_as_before() {
    let tmp = tempfile::tempdir().unwrap();
    write_filesystem_skill(tmp.path(), "alpha");
    write_filesystem_reference(tmp.path(), "alpha", "guide.md", FILESYSTEM_GUIDE);
    let runtime = embedded_then_filesystem_runtime(filesystem_source(tmp.path()));
    let key = filesystem_key("alpha");

    let listing = SkillListResourcesTool::new(Arc::clone(&runtime))
        .call(key_args(&key))
        .await;
    assert_eq!(execution_failure(listing), listed_without_listing(&key));

    let read = SkillReadResourceTool::new(runtime)
        .call(read_args(&key, "references/guide.md"))
        .await;
    assert_eq!(
        execution_failure(read),
        SkillError::NotFound { key }.to_string()
    );
}

/// Default off, embedded skill: beside a filesystem source that serves no
/// resources, the embedded skills answer what they register, byte for byte.
#[tokio::test]
async fn resource_tools_default_off_answer_an_embedded_skill_as_before() {
    let tmp = tempfile::tempdir().unwrap();
    write_filesystem_skill(tmp.path(), "alpha");
    write_filesystem_reference(tmp.path(), "alpha", "guide.md", FILESYSTEM_GUIDE);
    let runtime = embedded_then_filesystem_runtime(filesystem_source(tmp.path()));
    assert_embedded_skills_answer_as_registered(&runtime).await;
}

/// The two embedded fixture skills answer exactly what they register: one
/// reference document listed and read, and an empty listing.
async fn assert_embedded_skills_answer_as_registered(runtime: &Arc<SkillRuntime>) {
    let with_reference = SkillKey::builtin(SkillName::parse(LATER_SOURCE_SKILL).unwrap());
    let listing = SkillListResourcesTool::new(Arc::clone(runtime))
        .call(key_args(&with_reference))
        .await
        .unwrap()
        .into_json()
        .unwrap();
    assert_eq!(
        listing,
        serde_json::json!({
            "source_uuid": SourceUuid::builtin().to_string(),
            "skill_name": LATER_SOURCE_SKILL,
            "artifacts": [{
                "path": "references/guide.md",
                "mime_type": "text/markdown",
                "byte_length": LATER_SOURCE_REFERENCE.len(),
            }],
        })
    );
    let read = SkillReadResourceTool::new(Arc::clone(runtime))
        .call(read_args(&with_reference, "references/guide.md"))
        .await
        .unwrap()
        .into_json()
        .unwrap();
    assert_eq!(
        read,
        serde_json::json!({
            "source_uuid": SourceUuid::builtin().to_string(),
            "skill_name": LATER_SOURCE_SKILL,
            "artifact": {
                "path": "references/guide.md",
                "mime_type": "text/markdown",
                "content": LATER_SOURCE_REFERENCE,
            },
        })
    );

    let without = SkillKey::builtin(SkillName::parse(NO_RESOURCES_SKILL).unwrap());
    let empty = SkillListResourcesTool::new(Arc::clone(runtime))
        .call(key_args(&without))
        .await
        .unwrap()
        .into_json()
        .unwrap();
    assert_eq!(
        empty,
        serde_json::json!({
            "source_uuid": SourceUuid::builtin().to_string(),
            "skill_name": NO_RESOURCES_SKILL,
            "artifacts": [],
        })
    );
}

/// The fixture source with `skills` named by the host for resources.
fn opted_in_filesystem_source(
    root: &std::path::Path,
    skills: &[&str],
) -> meerkat_skills::FilesystemSkillSource {
    let names = skills.iter().map(|skill| SkillName::parse(skill).unwrap());
    filesystem_source(root).with_skill_resources(names)
}

/// Authorized scope: for the skill the host named, both tools serve the
/// Markdown of its own `references` directory; a path that is not a listed
/// one is refused; the installed skill beside it that the host did not name
/// answers as a source without resources does; the embedded skills are
/// unchanged.
#[tokio::test]
async fn resource_tools_serve_the_authorized_filesystem_skills_own_markdown() {
    let tmp = tempfile::tempdir().unwrap();
    write_filesystem_skill(tmp.path(), "alpha");
    write_filesystem_reference(tmp.path(), "alpha", "guide.md", FILESYSTEM_GUIDE);
    write_filesystem_skill(tmp.path(), "beta");
    write_filesystem_reference(tmp.path(), "beta", "secret.md", "# Secret\n");
    let runtime =
        embedded_then_filesystem_runtime(opted_in_filesystem_source(tmp.path(), &["alpha"]));
    let key = filesystem_key("alpha");

    let listing = SkillListResourcesTool::new(Arc::clone(&runtime))
        .call(key_args(&key))
        .await
        .unwrap()
        .into_json()
        .unwrap();
    assert_eq!(
        listing,
        serde_json::json!({
            "source_uuid": FILESYSTEM_SOURCE,
            "skill_name": "alpha",
            "artifacts": [{
                "path": "references/guide.md",
                "mime_type": "text/markdown",
                "byte_length": FILESYSTEM_GUIDE.len(),
            }],
        })
    );
    let read = SkillReadResourceTool::new(Arc::clone(&runtime))
        .call(read_args(&key, "references/guide.md"))
        .await
        .unwrap()
        .into_json()
        .unwrap();
    assert_eq!(
        read,
        serde_json::json!({
            "source_uuid": FILESYSTEM_SOURCE,
            "skill_name": "alpha",
            "artifact": {
                "path": "references/guide.md",
                "mime_type": "text/markdown",
                "content": FILESYSTEM_GUIDE,
            },
        })
    );

    // Another skill's file is not reachable through the named skill.
    let outside = "../beta/references/secret.md";
    let refused = SkillReadResourceTool::new(Arc::clone(&runtime))
        .call(read_args(&key, outside))
        .await;
    assert_eq!(
        execution_failure(refused),
        SkillError::Load(format!("skill {key} has no resource '{outside}'").into()).to_string()
    );

    // The installed skill the host did not name: as without the opt-in.
    let unnamed = filesystem_key("beta");
    let listing = SkillListResourcesTool::new(Arc::clone(&runtime))
        .call(key_args(&unnamed))
        .await;
    assert_eq!(execution_failure(listing), listed_without_listing(&unnamed));
    let read = SkillReadResourceTool::new(Arc::clone(&runtime))
        .call(read_args(&unnamed, "references/secret.md"))
        .await;
    assert_eq!(
        execution_failure(read),
        SkillError::NotFound { key: unnamed }.to_string()
    );

    assert_embedded_skills_answer_as_registered(&runtime).await;
}

/// Empty versus absent: a named skill without Markdown answers a successful
/// empty listing; an installed skill with no resource listing answers the
/// listed-skill error; a skill that is not installed answers not found,
/// named by the host or not.
#[tokio::test]
async fn resource_tools_keep_empty_and_absent_apart_for_filesystem_skills() {
    let tmp = tempfile::tempdir().unwrap();
    write_filesystem_skill(tmp.path(), "empty");
    write_filesystem_skill(tmp.path(), "unnamed");
    write_filesystem_reference(tmp.path(), "unnamed", "guide.md", FILESYSTEM_GUIDE);
    let runtime = embedded_then_filesystem_runtime(opted_in_filesystem_source(
        tmp.path(),
        &["empty", "ghost"],
    ));

    // Named, installed, no Markdown: an empty listing, a success.
    let empty = filesystem_key("empty");
    let listing = SkillListResourcesTool::new(Arc::clone(&runtime))
        .call(key_args(&empty))
        .await
        .unwrap()
        .into_json()
        .unwrap();
    assert_eq!(
        listing,
        serde_json::json!({
            "source_uuid": FILESYSTEM_SOURCE,
            "skill_name": "empty",
            "artifacts": [],
        })
    );

    // Installed, no resource listing: listed, and an error that is not an
    // empty listing.
    let unnamed = filesystem_key("unnamed");
    let listing = SkillListResourcesTool::new(Arc::clone(&runtime))
        .call(key_args(&unnamed))
        .await;
    assert_eq!(execution_failure(listing), listed_without_listing(&unnamed));

    // Not installed: not found, whether the host named it or not.
    for skill in ["ghost", "nowhere"] {
        let missing = filesystem_key(skill);
        let listing = SkillListResourcesTool::new(Arc::clone(&runtime))
            .call(key_args(&missing))
            .await;
        assert_eq!(
            execution_failure(listing),
            SkillError::NotFound { key: missing }.to_string(),
            "listing of {skill}"
        );
    }
}

/// Writes an installed filesystem skill with one more line of front matter.
fn write_filesystem_skill_with(root: &std::path::Path, skill: &str, front_matter_line: &str) {
    let dir = root.join(skill);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("SKILL.md"),
        format!(
            "---\nname: {skill}\ndescription: {skill} description\n\
             {front_matter_line}\n---\n# {skill}\n"
        ),
    )
    .unwrap();
}

/// Authorized scope: resources are served only for a skill the session may
/// load. A skill the host named and the session may not load answers from
/// both tools as a skill that is not found, although the source alone would
/// serve it; with the same files, a session that may load it is served.
#[tokio::test]
async fn resource_tools_refuse_a_named_skill_the_session_may_not_load() {
    let tmp = tempfile::tempdir().unwrap();
    write_filesystem_skill_with(tmp.path(), "omega", "requires_capabilities: [shell]");
    write_filesystem_reference(tmp.path(), "omega", "guide.md", FILESYSTEM_GUIDE);
    let key = filesystem_key("omega");
    let guide = SkillArtifact {
        path: "references/guide.md".to_string(),
        mime_type: "text/markdown".to_string(),
        byte_length: FILESYSTEM_GUIDE.len(),
    };

    // The source alone holds the skill and, named by the host, its resource.
    let source = opted_in_filesystem_source(tmp.path(), &["omega"]);
    assert_eq!(source.load(&key).await.unwrap().descriptor.key, key);
    assert_eq!(
        source.list_artifacts(&key).await.unwrap(),
        vec![guide.clone()]
    );

    // A session that may not load the skill: its listing does not show it,
    // and both tools answer that it is not found.
    let runtime =
        embedded_then_filesystem_runtime(opted_in_filesystem_source(tmp.path(), &["omega"]));
    assert!(!browse_shows(&runtime, &key).await);
    let not_found = SkillError::NotFound { key: key.clone() }.to_string();
    let listing = SkillListResourcesTool::new(Arc::clone(&runtime))
        .call(key_args(&key))
        .await;
    assert_eq!(execution_failure(listing), not_found);
    let read = SkillReadResourceTool::new(runtime)
        .call(read_args(&key, "references/guide.md"))
        .await;
    assert_eq!(execution_failure(read), not_found);

    // A session that may load it: listed, and served.
    let runtime = embedded_then_filesystem_runtime_with(
        opted_in_filesystem_source(tmp.path(), &["omega"]),
        vec![meerkat_core::skills::CapabilityId::parse("shell").unwrap()],
    );
    assert!(browse_shows(&runtime, &key).await);
    let listing = SkillListResourcesTool::new(Arc::clone(&runtime))
        .call(key_args(&key))
        .await
        .unwrap()
        .into_json()
        .unwrap();
    assert_eq!(
        listing["artifacts"],
        serde_json::to_value(vec![guide]).unwrap()
    );
    let read = SkillReadResourceTool::new(runtime)
        .call(read_args(&key, "references/guide.md"))
        .await
        .unwrap()
        .into_json()
        .unwrap();
    assert_eq!(
        read["artifact"]["content"].as_str().unwrap(),
        FILESYSTEM_GUIDE
    );
}
// ---------------------------------------------------------------------------
// A shared document of a plugin, through the resource tools.
// ---------------------------------------------------------------------------

/// The shared document of the plugin fixture.
const SHARED_DOCUMENT: &str = "# Conventions\n\nread by two skills of one plugin\n";

/// The name the shared document is listed and read under.
const SHARED_DOCUMENT_PATH: &str = "shared/docs/conventions.md";

/// The source id of a second filesystem source in one composite.
const OTHER_FILESYSTEM_SOURCE: &str = "9b2d1e7f-6c3a-4d5b-8e9f-2a3b4c5d6e7f";

/// Writes a plugin under `tmp`: `<plugin>/skills/<skill>/SKILL.md` for each
/// skill, and the shared document at `<plugin>/docs/conventions.md`. Returns
/// the plugin root.
fn write_plugin(tmp: &std::path::Path, skills: &[&str]) -> std::path::PathBuf {
    let plugin = tmp.canonicalize().unwrap().join("plugin");
    std::fs::create_dir_all(plugin.join("skills")).unwrap();
    for skill in skills {
        write_filesystem_skill(&plugin.join("skills"), skill);
    }
    std::fs::create_dir_all(plugin.join("docs")).unwrap();
    std::fs::write(plugin.join("docs/conventions.md"), SHARED_DOCUMENT).unwrap();
    plugin
}

/// The host's declaration of `document` of the plugin at `root` for
/// `skills`.
fn shared_document(
    root: &std::path::Path,
    document: &str,
    skills: &[&str],
) -> meerkat_skills::SharedSkillDocument {
    let names = skills.iter().map(|skill| SkillName::parse(skill).unwrap());
    meerkat_skills::SharedSkillDocument::new(root, document, names).unwrap()
}

/// The plugin's skill source as a host builds it with the shared document
/// declared for `skills`.
fn plugin_source(
    plugin: &std::path::Path,
    skills: &[&str],
) -> meerkat_skills::FilesystemSkillSource {
    filesystem_source(&plugin.join("skills"))
        .with_shared_document(shared_document(plugin, "docs/conventions.md", skills))
        .unwrap()
}

/// A runtime over the embedded source and then each filesystem source,
/// under its source id, in the order given.
fn embedded_then_filesystem_sources_runtime(
    filesystems: Vec<(&str, meerkat_skills::FilesystemSkillSource)>,
) -> Arc<SkillRuntime> {
    let record = |source_uuid: SourceUuid, name: &str, transport_kind: SourceTransportKind| {
        SourceIdentityRecord {
            source_uuid,
            display_name: name.to_string(),
            transport_kind,
            fingerprint: format!("fixture:{name}"),
            status: SourceIdentityStatus::Active,
        }
    };
    let embedded = record(
        SourceUuid::builtin(),
        "embedded",
        SourceTransportKind::Embedded,
    );
    let mut records = vec![embedded.clone()];
    let mut sources = vec![NamedSource::new(
        embedded,
        SourceNode::Embedded(meerkat_skills::EmbeddedSkillSource::new()),
    )];
    for (source_uuid, filesystem) in filesystems {
        let installed = record(
            SourceUuid::parse(source_uuid).unwrap(),
            source_uuid,
            SourceTransportKind::Filesystem,
        );
        records.push(installed.clone());
        sources.push(NamedSource::new(
            installed,
            SourceNode::Filesystem(filesystem),
        ));
    }
    let registry = Arc::new(
        SourceIdentityRegistry::build(records, Vec::new(), Vec::new(), Vec::new()).unwrap(),
    );
    let composite = CompositeSkillSource::from_named_with_registry(sources, Arc::clone(&registry));
    let engine =
        DefaultSkillEngine::new(composite, Vec::new()).with_source_identity_registry(registry);
    Arc::new(SkillRuntime::new(Arc::new(engine)))
}

/// What both resource tools answer for the shared document under `key`: the
/// listing and the read, each as its JSON or its failure text.
async fn shared_document_answers(
    runtime: &Arc<SkillRuntime>,
    key: &SkillKey,
) -> [Result<serde_json::Value, String>; 2] {
    let listing = SkillListResourcesTool::new(Arc::clone(runtime))
        .call(key_args(key))
        .await;
    let read = SkillReadResourceTool::new(Arc::clone(runtime))
        .call(read_args(key, SHARED_DOCUMENT_PATH))
        .await;
    [listing, read].map(|answer| match answer {
        Ok(output) => Ok(output.into_json().unwrap()),
        Err(meerkat_tools::BuiltinToolError::ExecutionFailed(message)) => Err(message),
        Err(other) => panic!("expected an answer or an execution failure; got {other:?}"),
    })
}

/// What both tools answer for a skill the host named for the shared
/// document, in a session that may load the skill.
fn shared_document_served(skill: &str) -> [Result<serde_json::Value, String>; 2] {
    [
        Ok(serde_json::json!({
            "source_uuid": FILESYSTEM_SOURCE,
            "skill_name": skill,
            "artifacts": [{
                "path": SHARED_DOCUMENT_PATH,
                "mime_type": "text/markdown",
                "byte_length": SHARED_DOCUMENT.len(),
            }],
        })),
        Ok(serde_json::json!({
            "source_uuid": FILESYSTEM_SOURCE,
            "skill_name": skill,
            "artifact": {
                "path": SHARED_DOCUMENT_PATH,
                "mime_type": "text/markdown",
                "content": SHARED_DOCUMENT,
            },
        })),
    ]
}

/// Each skill the host named reads the one shared document under its own
/// key through both tools; the document's location relative to the skill is
/// no resource; the skill of the same plugin that the host did not name
/// answers as a source without resources does; the embedded skills are
/// unchanged.
#[tokio::test]
async fn resource_tools_serve_a_shared_document_under_each_named_skills_own_key() {
    let tmp = tempfile::tempdir().unwrap();
    let plugin = write_plugin(tmp.path(), &["alpha", "beta", "gamma"]);
    let runtime = embedded_then_filesystem_runtime(plugin_source(&plugin, &["alpha", "beta"]));

    for skill in ["alpha", "beta"] {
        let key = filesystem_key(skill);
        assert_eq!(
            shared_document_answers(&runtime, &key).await,
            shared_document_served(skill),
            "answers for {skill}"
        );

        // The document by its location relative to the skill.
        let relative = "../../docs/conventions.md";
        let refused = SkillReadResourceTool::new(Arc::clone(&runtime))
            .call(read_args(&key, relative))
            .await;
        assert_eq!(
            execution_failure(refused),
            SkillError::Load(format!("skill {key} has no resource '{relative}'").into())
                .to_string()
        );
    }

    // The skill of the same plugin the host did not name: as without a
    // declaration.
    let unnamed = filesystem_key("gamma");
    assert_eq!(
        shared_document_answers(&runtime, &unnamed).await,
        [
            Err(listed_without_listing(&unnamed)),
            Err(SkillError::NotFound {
                key: unnamed.clone()
            }
            .to_string()),
        ]
    );

    assert_embedded_skills_answer_as_registered(&runtime).await;
}

/// Default off through the tools: with the same files and no declaration,
/// both skills answer what a filesystem skill answered before, byte for
/// byte.
#[tokio::test]
async fn resource_tools_answer_a_plugin_without_a_declaration_as_before() {
    let tmp = tempfile::tempdir().unwrap();
    let plugin = write_plugin(tmp.path(), &["alpha", "beta"]);
    let runtime = embedded_then_filesystem_runtime(filesystem_source(&plugin.join("skills")));

    for skill in ["alpha", "beta"] {
        let key = filesystem_key(skill);
        assert_eq!(
            shared_document_answers(&runtime, &key).await,
            [
                Err(listed_without_listing(&key)),
                Err(SkillError::NotFound { key: key.clone() }.to_string()),
            ],
            "answers for {skill}"
        );
    }
    assert_embedded_skills_answer_as_registered(&runtime).await;
}

/// A shared document is served only for a skill the session may load. A
/// skill the host named and the session may not load answers from both
/// tools as a skill that is not found; with the same files and the same
/// declaration, a session that may load it is served.
#[tokio::test]
async fn resource_tools_refuse_a_shared_document_for_a_named_skill_the_session_may_not_load() {
    let tmp = tempfile::tempdir().unwrap();
    let plugin = write_plugin(tmp.path(), &[]);
    write_filesystem_skill_with(
        &plugin.join("skills"),
        "omega",
        "requires_capabilities: [shell]",
    );
    let key = filesystem_key("omega");

    let runtime = embedded_then_filesystem_runtime(plugin_source(&plugin, &["omega"]));
    assert!(!browse_shows(&runtime, &key).await);
    let not_found = SkillError::NotFound { key: key.clone() }.to_string();
    assert_eq!(
        shared_document_answers(&runtime, &key).await,
        [Err(not_found.clone()), Err(not_found)]
    );

    let runtime = embedded_then_filesystem_runtime_with(
        plugin_source(&plugin, &["omega"]),
        vec![meerkat_core::skills::CapabilityId::parse("shell").unwrap()],
    );
    assert!(browse_shows(&runtime, &key).await);
    assert_eq!(
        shared_document_answers(&runtime, &key).await,
        shared_document_served("omega")
    );
}

/// A declared document that is not served costs nothing else. Beside one
/// missing document and one whose plugin root does not open, the skill's
/// own resources and its other shared document are served, the other named
/// skill is served, a skill of the same name in another source of the host
/// is still listed and gets nothing of this source's declaration, and the
/// embedded skills answer as they register.
#[tokio::test]
async fn resource_tools_lose_nothing_else_to_a_shared_document_that_is_not_served() {
    let tmp = tempfile::tempdir().unwrap();
    let plugin = write_plugin(tmp.path(), &["alpha", "beta"]);
    write_filesystem_reference(
        &plugin.join("skills"),
        "alpha",
        "guide.md",
        FILESYSTEM_GUIDE,
    );
    let nowhere = tmp.path().canonicalize().unwrap().join("nowhere");
    let declaring = plugin_source(&plugin, &["alpha", "beta"])
        .with_skill_resources([SkillName::parse("alpha").unwrap()])
        .with_shared_document(shared_document(&plugin, "docs/missing.md", &["alpha"]))
        .unwrap()
        .with_shared_document(shared_document(
            &nowhere,
            "docs/gone.md",
            &["alpha", "beta"],
        ))
        .unwrap();
    // Another repository of the host, with a skill of the same name.
    let other = tempfile::tempdir().unwrap();
    let other_plugin = write_plugin(other.path(), &["alpha"]);
    let undeclared = meerkat_skills::FilesystemSkillSource::new_with_identity(
        other_plugin.join("skills"),
        SkillScope::Project,
        SourceUuid::parse(OTHER_FILESYSTEM_SOURCE).unwrap(),
        Default::default(),
    );
    let runtime = embedded_then_filesystem_sources_runtime(vec![
        (FILESYSTEM_SOURCE, declaring),
        (OTHER_FILESYSTEM_SOURCE, undeclared),
    ]);
    let artifact = |path: &str, content: &str| {
        serde_json::json!({
            "path": path,
            "mime_type": "text/markdown",
            "byte_length": content.len(),
        })
    };

    // The skill with two documents that are not served: the rest is.
    let alpha = filesystem_key("alpha");
    let listing = SkillListResourcesTool::new(Arc::clone(&runtime))
        .call(key_args(&alpha))
        .await
        .unwrap()
        .into_json()
        .unwrap();
    assert_eq!(
        listing["artifacts"],
        serde_json::json!([
            artifact("references/guide.md", FILESYSTEM_GUIDE),
            artifact(SHARED_DOCUMENT_PATH, SHARED_DOCUMENT),
        ])
    );
    for (path, content) in [
        ("references/guide.md", FILESYSTEM_GUIDE),
        (SHARED_DOCUMENT_PATH, SHARED_DOCUMENT),
    ] {
        let read = SkillReadResourceTool::new(Arc::clone(&runtime))
            .call(read_args(&alpha, path))
            .await
            .unwrap()
            .into_json()
            .unwrap();
        assert_eq!(read["artifact"]["content"].as_str().unwrap(), content);
    }
    let missing = SkillReadResourceTool::new(Arc::clone(&runtime))
        .call(read_args(&alpha, "shared/docs/missing.md"))
        .await;
    assert_eq!(
        execution_failure(missing),
        SkillError::Load(
            format!(
                "shared document 'shared/docs/missing.md' of skill {alpha} is not served: it \
                 does not exist"
            )
            .into()
        )
        .to_string()
    );
    let gone = execution_failure(
        SkillReadResourceTool::new(Arc::clone(&runtime))
            .call(read_args(&alpha, "shared/docs/gone.md"))
            .await,
    );
    assert!(
        gone.starts_with(&format!(
            "skill loading failed: shared document 'shared/docs/gone.md' of skill {alpha} is \
             not served: the plugin root cannot be opened: "
        )),
        "{gone}"
    );

    // The other named skill of the plugin.
    assert_eq!(
        shared_document_answers(&runtime, &filesystem_key("beta")).await,
        shared_document_served("beta")
    );

    // The skill of the same name in the other repository: listed, and
    // served nothing of this source's declaration.
    let same_name = SkillKey {
        source_uuid: SourceUuid::parse(OTHER_FILESYSTEM_SOURCE).unwrap(),
        skill_name: SkillName::parse("alpha").unwrap(),
    };
    assert!(browse_shows(&runtime, &same_name).await);
    assert_eq!(
        shared_document_answers(&runtime, &same_name).await,
        [
            Err(listed_without_listing(&same_name)),
            Err(SkillError::NotFound {
                key: same_name.clone()
            }
            .to_string()),
        ]
    );

    assert_embedded_skills_answer_as_registered(&runtime).await;
}

/// Nothing about the grant is kept with a session. Every agent build makes
/// its skill engine anew over the host's source, on a resumed, rebuilt or
/// forked session as on a new one, so engines built over the same
/// declaration answer the same, whichever is asked first and however often.
#[tokio::test]
async fn resource_tools_answer_a_shared_document_the_same_from_every_engine_over_the_declaration() {
    let tmp = tempfile::tempdir().unwrap();
    let plugin = write_plugin(tmp.path(), &["alpha", "beta"]);
    let build = || embedded_then_filesystem_runtime(plugin_source(&plugin, &["alpha"]));
    let named = filesystem_key("alpha");
    let unnamed = filesystem_key("beta");
    let refused = [
        Err(listed_without_listing(&unnamed)),
        Err(SkillError::NotFound {
            key: unnamed.clone(),
        }
        .to_string()),
    ];

    let first = build();
    assert_eq!(
        shared_document_answers(&first, &named).await,
        shared_document_served("alpha")
    );
    assert_eq!(shared_document_answers(&first, &unnamed).await, refused);

    // A later build, asked in the other order, and the first one again.
    let later = build();
    assert_eq!(shared_document_answers(&later, &unnamed).await, refused);
    for runtime in [&later, &first, &later] {
        assert_eq!(
            shared_document_answers(runtime, &named).await,
            shared_document_served("alpha")
        );
        assert_eq!(shared_document_answers(runtime, &unnamed).await, refused);
    }
}
