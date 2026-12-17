//! The portable declaration can be shared. Its session bindings cannot.
#![cfg(not(target_arch = "wasm32"))]

use async_trait::async_trait;
use meerkat_core::{
    SessionId, ToolCallView, ToolDef, ToolDispatchContext, ToolError, service::SessionBuildOptions,
};
use meerkat_toolkit::embedded::{
    EmbeddedConnect, PlanError, PreparedRead, ReadIntent, ReadPlan, ReadRequirement, ReadResolver,
    RegistrationError,
};
use serde_json::{Value, json};
use std::sync::Arc;

const PROJECT: &str = "launch-brief";
const MEMBER: &str = "researcher:main";

fn example() -> Value {
    serde_json::from_slice(include_bytes!("data/launch-brief.json")).unwrap()
}

fn parse(doc: &Value) -> Result<ReadPlan, PlanError> {
    ReadPlan::parse(PROJECT, &serde_json::to_vec(doc).unwrap())
}

struct Binding(Option<u64>);

#[async_trait]
impl PreparedRead for Binding {
    fn definition(&self) -> ToolDef {
        ToolDef::new("history", "Read messages", json!({"type":"object"}))
    }

    fn current_revision(&self) -> Option<u64> {
        self.0
    }

    fn permits(&self, _: &ToolDispatchContext) -> bool {
        panic!("building a plan must not submit a proposal")
    }

    async fn read(
        &self,
        _: u64,
        _: ToolCallView<'_>,
        _: &ToolDispatchContext,
    ) -> Result<Value, ToolError> {
        panic!("building a plan must not perform a read")
    }
}

struct Host {
    session: SessionId,
    revision: Option<u64>,
}

impl ReadResolver for Host {
    fn required(&self, intent: ReadIntent<'_>) -> Option<Arc<dyn PreparedRead>> {
        assert_eq!(intent.session, &self.session);
        assert_eq!(intent.member.as_str(), MEMBER);
        assert_eq!(intent.access.operation.as_str(), "messages.history");
        Some(Arc::new(Binding(self.revision)))
    }

    fn operator_reviewed(&self, _: ReadIntent<'_>) -> Option<Arc<dyn PreparedRead>> {
        panic!("do not resolve another member's requests")
    }
}

#[test]
fn preflight_preserves_exact_scopes_in_member_operation_resource_order() {
    let mut doc = example();
    let mut second = doc["needs"][0].clone();
    second["resource"] = json!("archive");
    let mut editor = doc["needs"][0].clone();
    editor["member"] = json!("editor:1");
    editor["purpose"] = json!("editing");
    doc["needs"]
        .as_array_mut()
        .unwrap()
        .extend([second, editor]);
    let plan = parse(&doc).unwrap();
    let mut scopes = plan.requirements().unwrap();
    let needs = &doc["needs"];
    for expected in [&needs[2], &doc["may_request"][0], &needs[1], &needs[0]] {
        let row: ReadRequirement<'_> = scopes.next().unwrap();
        assert_eq!(row.project.as_str(), PROJECT);
        assert_eq!(row.member.as_str(), expected["member"]);
        assert_eq!(row.access.operation.as_str(), expected["operation"]);
        assert_eq!(row.access.resource.as_str(), expected["resource"]);
        assert_eq!(row.purpose.as_str(), expected["purpose"]);
        assert_eq!(row.operator_reviewed, expected["review"] == "operator");
    }
    assert!(scopes.next().is_none());
}

#[test]
fn preflight_rejects_a_later_write_before_exposing_any_reads() {
    for bucket in ["needs", "may_request"] {
        let mut doc = example();
        doc[bucket][0]["member"] = json!("writer:1");
        doc[bucket][0]["effect"] = json!("write");
        let plan = parse(&doc).unwrap();
        let write = plan
            .connector_needs()
            .find(|row| row.member.as_str() == "writer:1")
            .unwrap();
        assert_eq!(write.effect, &toolkit_package::DeclaredEffect::Write);
        assert_eq!(write.optional, bucket == "may_request");
        assert!(matches!(
            plan.requirements(),
            Err(PlanError::UnsupportedOperation)
        ));
    }
}

#[test]
fn a_shared_plan_resolves_only_one_member_and_rebinds_each_session() {
    let mut doc = example();
    doc["may_request"][0]["member"] = json!("editor:1");
    doc["may_request"][0]["effect"] = json!("write");
    let plan = parse(&doc).unwrap();
    assert!(matches!(
        plan.validate_reads(),
        Err(PlanError::UnsupportedOperation)
    ));
    parse(&example()).unwrap().validate_reads().unwrap();
    assert_eq!(plan.members().collect::<Vec<_>>(), ["editor:1", MEMBER]);
    for revision in [Some(1), Some(7), None] {
        let host = Host {
            session: SessionId::new(),
            revision,
        };
        let bind = |member| plan.for_member(host.session.clone(), member, &host);
        assert!(bind("researcher:2").unwrap().is_none());
        assert!(matches!(
            bind("editor:1"),
            Err(PlanError::UnsupportedOperation)
        ));
        let result = bind(MEMBER);
        if let Some(expected) = revision {
            let mut build = SessionBuildOptions::default();
            result.unwrap().unwrap().install(&mut build).unwrap();
            assert!(build.grant_gated_tools.is_none());
            let leaf = build.host_tools.unwrap();
            assert_eq!(leaf.tools().len(), 1);
            assert_eq!(leaf.execution_binding_epoch("history"), expected);
        } else {
            assert!(matches!(
                result,
                Err(PlanError::Registration(RegistrationError::UnavailableRead))
            ));
        }
    }
}

#[test]
fn validate_the_whole_document_before_resolving_the_first_member() {
    let host = Host {
        session: SessionId::new(),
        revision: None,
    };
    for (field, value) in [
        ("role", json!("agent_frontend")),
        ("member", json!("editor:01")),
        ("member", json!("editor:")),
        ("member", json!("Editor:main")),
        ("member", json!(format!("editor:{}", "a".repeat(21)))),
        ("operation", json!("documents..read")),
        ("operation", json!("documents")),
        ("operation", json!("documents.2read")),
        ("resource", json!("project/documents")),
        ("purpose", json!("a".repeat(81))),
        ("effect", json!("unknown")),
        ("effect", json!({"read":null})),
    ] {
        let mut doc = example();
        doc["may_request"][0]["member"] = json!("editor:1");
        doc["may_request"][0][field] = value;
        let result = EmbeddedConnect::from_requirements(
            host.session.clone(),
            PROJECT,
            MEMBER,
            &serde_json::to_vec(&doc).unwrap(),
            &host,
        );
        assert!(
            matches!(result, Err(PlanError::InvalidDeclaration)),
            "{field}"
        );
    }
}

#[test]
fn project_and_rows_require_the_forge_v1_json_shape() {
    for project in ["a", "a_b", "A-team", &"a".repeat(41)] {
        let mut doc = example();
        doc["project"] = json!(project);
        assert!(ReadPlan::parse(project, &serde_json::to_vec(&doc).unwrap()).is_err());
    }
    assert!(parse(&json!([1, PROJECT, [], []])).is_err());
    let mut doc = example();
    doc["needs"][0] = json!([
        MEMBER,
        "service_connector",
        "messages.history",
        "launch-channel",
        "weekly-summary",
        "read"
    ]);
    assert!(parse(&doc).is_err());
}

#[test]
fn scope_uniqueness_is_per_member_but_effect_consistency_is_global() {
    let mut doc = example();
    let mut request = doc["needs"][0].clone();
    request["review"] = json!("operator");
    doc["may_request"][0] = request;
    assert!(parse(&doc).is_err());
    doc["may_request"][0]["member"] = json!("researcher:2");
    assert!(parse(&doc).is_ok());
    doc["may_request"][0]["resource"] = json!("second-channel");
    doc["may_request"][0]["effect"] = json!("destructive");
    assert!(parse(&doc).is_err());
}

#[test]
fn each_member_has_separate_limits_for_needs_and_requests() {
    let mut doc = example();
    for bucket in ["needs", "may_request"] {
        let template = &doc[bucket][0];
        let rows = (0..128)
            .map(|i| {
                let mut row = template.clone();
                row["resource"] = json!(format!("channel-{i}"));
                row
            })
            .collect();
        doc[bucket] = Value::Array(rows);
    }
    assert!(parse(&doc).is_ok());
    for bucket in ["needs", "may_request"] {
        let mut extra = doc[bucket][0].clone();
        extra["resource"] = json!("another");
        let mut more = doc.clone();
        more[bucket].as_array_mut().unwrap().push(extra);
        assert!(parse(&more).is_err());
        more[bucket][128]["member"] = json!("editor:main");
        assert!(parse(&more).is_ok());
    }
}
