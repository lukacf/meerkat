//! Rows for the register tools on the WorkGraph tool surface. The tools'
//! own rows (`register_rows.rs` beside this file) hold what a call answers;
//! these hold where the tools are offered: only on a surface whose host
//! asked for them and gave it the register's service, never under an
//! attention scope, as tools of the WorkGraph family, and beside the item
//! and the work order tools without changing either.
#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]

use std::collections::BTreeSet;

use meerkat_core::error::ToolError;
use meerkat_core::types::ToolCallView;
use meerkat_core::{AgentToolDispatcher, ToolDispatchContext};
use serde_json::{Value, json};

use super::{
    unscoped_workgraph_tools_list, work_order_tool_names, work_order_tools_list,
    work_register_tool_names, work_register_tools_list, workgraph_platform_capability_manifest,
    workgraph_tool_names, workgraph_tools_list,
};
use crate::register_rows::{Rig, StoreKind, member};
use crate::{
    AttentionDelegatedAuthority, AttentionProjectionPolicy, GoalAttentionTarget, GoalCreateRequest,
    WorkAttentionMode, WorkCompletionPolicy, WorkGraphToolSurface,
};

fn names_of(tools: &[Value]) -> Vec<String> {
    tools
        .iter()
        .map(|tool| tool["name"].as_str().expect("name").to_string())
        .collect()
}

fn register_names() -> Vec<String> {
    work_register_tool_names()
        .into_iter()
        .map(str::to_string)
        .collect()
}

fn surface_names(tools: &WorkGraphToolSurface) -> Vec<String> {
    tools
        .tools()
        .iter()
        .map(|tool| tool.name.to_string())
        .collect()
}

/// Call `name` on `tools` as a model does: raw JSON arguments in, the tool
/// result's text out.
pub(super) async fn call(
    tools: &WorkGraphToolSurface,
    name: &str,
    args: Value,
) -> Result<Value, ToolError> {
    let raw = serde_json::value::RawValue::from_string(args.to_string()).expect("raw arguments");
    let outcome = tools
        .dispatch(ToolCallView {
            id: "call",
            name,
            args: &raw,
        })
        .await?;
    assert!(!outcome.result.is_error, "an answer is no error result");
    Ok(serde_json::from_str(&outcome.result.text_content()).expect("a JSON answer"))
}

async fn error(tools: &WorkGraphToolSurface, name: &str, args: Value) -> ToolError {
    match call(tools, name, args).await {
        Err(error) => error,
        Ok(answer) => panic!("{name} was answered: {answer}"),
    }
}

/// The typed refusal beside the text of a refused call.
fn refusal_of(error: &ToolError) -> Value {
    let ToolError::ExecutionFailedWithData { data, .. } = error else {
        panic!("expected a typed refusal, got {error:?}");
    };
    data["refusal"].clone()
}

/// The family's vocabulary names the thirteen register tools, after everything
/// it named before, so a tool restriction can name each by its own name
/// whether or not a build offers it. No list a host gets without asking
/// for them holds one.
#[test]
fn the_register_tools_end_the_family_vocabulary_and_are_in_no_list_unasked() {
    let register = register_names();
    assert_eq!(register.len(), 13);
    assert_eq!(names_of(&work_register_tools_list()), register);

    let vocabulary: Vec<String> = workgraph_tool_names()
        .into_iter()
        .map(str::to_string)
        .collect();
    let earlier: Vec<String> = names_of(&workgraph_tools_list())
        .into_iter()
        .chain(names_of(&work_order_tools_list()))
        .collect();
    assert_eq!(
        work_order_tool_names().len(),
        work_order_tools_list().len(),
        "the order tools' part"
    );
    assert_eq!(
        vocabulary,
        earlier
            .iter()
            .chain(register.iter())
            .cloned()
            .collect::<Vec<_>>(),
        "the item tools, the order tools, then the register tools"
    );

    let elsewhere: Vec<String> = names_of(&workgraph_tools_list())
        .into_iter()
        .chain(names_of(&unscoped_workgraph_tools_list()))
        .chain(names_of(&work_order_tools_list()))
        .chain(
            workgraph_platform_capability_manifest(true)
                .into_iter()
                .map(|row| row.name),
        )
        .collect();
    for name in &register {
        assert!(!elsewhere.contains(name), "{name}");
    }
}

/// The provider rules the item and the order tools' schemas keep, kept by
/// these: an object root with no combinator, no array without items, no
/// object without properties; and no choice of shapes anywhere, so no
/// provider client has to lower one.
#[test]
fn register_tool_schemas_are_provider_safe() {
    fn walk(path: &str, schema: &Value) {
        match schema {
            Value::Object(map) => {
                for combinator in ["not", "oneOf", "anyOf", "allOf", "if", "const"] {
                    assert!(
                        !map.contains_key(combinator),
                        "{path} carries `{combinator}`"
                    );
                }
                let kind = map.get("type").and_then(Value::as_str);
                assert!(
                    kind != Some("array") || map.contains_key("items"),
                    "{path} is an array without items"
                );
                assert!(
                    kind != Some("object") || map.contains_key("properties"),
                    "{path} is an object without properties"
                );
                for (key, value) in map {
                    walk(&format!("{path}.{key}"), value);
                }
            }
            Value::Array(items) => {
                for (index, value) in items.iter().enumerate() {
                    walk(&format!("{path}[{index}]"), value);
                }
            }
            _ => {}
        }
    }
    for tool in work_register_tools_list() {
        let name = tool["name"].as_str().expect("name");
        assert_eq!(tool["inputSchema"]["type"], "object", "{name}");
        walk(name, &tool["inputSchema"]);
    }
}

/// Every schema keyword a register tool uses is one the item tools or the
/// order tools use already, in schemas the provider clients lower today.
/// A register schema brings no keyword of its own for a client to meet
/// first on a surface that mounts these tools.
#[test]
fn register_tool_schemas_use_no_keyword_of_their_own() {
    fn keywords(schema: &Value, into: &mut BTreeSet<String>) {
        let Value::Object(map) = schema else {
            return;
        };
        for (key, value) in map {
            into.insert(key.clone());
            match key.as_str() {
                "properties" => {
                    for property in value.as_object().expect("properties").values() {
                        keywords(property, into);
                    }
                }
                "items" => keywords(value, into),
                _ => {}
            }
        }
    }
    let mut known = BTreeSet::new();
    for tool in workgraph_tools_list()
        .iter()
        .chain(work_order_tools_list().iter())
    {
        keywords(&tool["inputSchema"], &mut known);
    }
    for tool in work_register_tools_list() {
        let mut used = BTreeSet::new();
        keywords(&tool["inputSchema"], &mut used);
        let own: Vec<&String> = used.difference(&known).collect();
        assert!(own.is_empty(), "{}: {own:?}", tool["name"]);
    }
}

/// A surface whose host did not ask for the register tools lists none and
/// serves none, whatever register exists for its graph. Asked, it lists the
/// item tools and then the thirteen, each a tool of the WorkGraph family, and
/// serves both.
async fn a_surface_the_host_did_not_ask_the_register_tools_of_has_none(kind: StoreKind) {
    let rig = Rig::on(kind);
    let plan = rig.held_item(&member("liaison"), "release plan").await;
    let register = register_names();

    let without = WorkGraphToolSurface::new(rig.graph());
    assert!(!without.offers_register_tools());
    let listed = surface_names(&without);
    let catalog: Vec<String> = without
        .tool_catalog()
        .iter()
        .map(|entry| entry.tool.name.to_string())
        .collect();
    for name in &register {
        assert!(!listed.contains(name), "{name} listed");
        assert!(!catalog.contains(name), "{name}");
        let refused = error(
            &without,
            name,
            json!({ "work_id": plan.id.as_str(), "input_key": "open-1" }),
        )
        .await;
        assert!(
            matches!(&refused, ToolError::NotFound { name: missing } if missing == name),
            "{name}: {refused:?}"
        );
    }
    assert_eq!(rig.steps().await, 0);

    let with =
        WorkGraphToolSurface::new(rig.graph()).with_register_tools(rig.as_actor("liaison", 3));
    assert!(with.offers_register_tools());
    assert!(!with.offers_order_tools());
    let mut expected = listed.clone();
    expected.extend(register.iter().cloned());
    assert_eq!(surface_names(&with), expected);
    assert_eq!(with.tool_catalog().len(), expected.len());
    for tool in with.tools().iter() {
        let provenance = tool.provenance.as_ref().expect("provenance");
        assert_eq!(
            provenance.kind,
            meerkat_core::types::ToolSourceKind::WorkGraph,
            "{}",
            tool.name
        );
    }

    // A register tool acts as the party the host bound on the service it
    // gave the surface, and an item tool is served as before.
    let opened = call(
        &with,
        "workgraph_register_open",
        json!({ "work_id": plan.id.as_str(), "input_key": "open-1" }),
    )
    .await
    .unwrap();
    assert_eq!(opened["outcome"], "committed", "{opened}");
    assert_eq!(opened["receipt"]["step"], "open");
    assert_eq!(rig.steps().await, 1);
    let created = call(
        &with,
        "workgraph_create",
        json!({ "title": "an item", "answer": "full" }),
    )
    .await
    .unwrap();
    assert_eq!(created["item"]["title"], "an item");

    // Asked again, the tools are listed once and the later service is the
    // one that answers.
    let again = with.with_register_tools(rig.as_actor("outsider", 2));
    assert_eq!(surface_names(&again), expected, "asked twice, listed once");
    let read = error(
        &again,
        "workgraph_register_read",
        json!({ "work_id": plan.id.as_str() }),
    )
    .await;
    assert_eq!(
        refusal_of(&read),
        json!({ "code": "responsibility_not_found" })
    );
}

/// A refusal of the register's service goes out of the surface as the
/// service gave it: its text, and its typed form beside the text. What a
/// tool refuses before the service is asked is an untyped failure.
async fn a_refusal_leaves_the_surface_with_its_typed_form(kind: StoreKind) {
    let rig = Rig::on(kind);
    let plan = rig.held_item(&member("liaison"), "release plan").await;
    let liaison =
        WorkGraphToolSurface::new(rig.graph()).with_register_tools(rig.as_actor("liaison", 3));
    let opened = call(
        &liaison,
        "workgraph_register_open",
        json!({ "work_id": plan.id.as_str(), "input_key": "open-1" }),
    )
    .await
    .unwrap();
    let id = opened["receipt"]["responsibility_id"].clone();
    let steps = rig.steps().await;

    let exists = error(
        &liaison,
        "workgraph_register_open",
        json!({ "work_id": plan.id.as_str(), "input_key": "open-2" }),
    )
    .await;
    assert_eq!(
        refusal_of(&exists),
        json!({ "code": "responsibility_exists" })
    );
    assert!(
        exists.to_string().contains("(code responsibility_exists)"),
        "{exists}"
    );
    let stale = error(
        &liaison,
        "workgraph_register_propose",
        json!({
            "responsibility_id": id,
            "expected_version": 7,
            "scope": ["release.cut"],
            "question": "Cut on Friday?",
            "input_key": "propose-1",
        }),
    )
    .await;
    assert_eq!(
        refusal_of(&stale),
        json!({ "code": "stale_register_version", "expected": 7, "current": 1 })
    );

    // A party that takes no part learns nothing, and a service bound to
    // nobody answers as the service does.
    let outsider =
        WorkGraphToolSurface::new(rig.graph()).with_register_tools(rig.as_actor("outsider", 2));
    assert_eq!(
        refusal_of(
            &error(
                &outsider,
                "workgraph_register_read",
                json!({ "responsibility_id": id })
            )
            .await
        ),
        json!({ "code": "responsibility_not_found" })
    );
    let unbound = WorkGraphToolSurface::new(rig.graph()).with_register_tools(rig.unbound());
    assert_eq!(
        refusal_of(
            &error(
                &unbound,
                "workgraph_register_read",
                json!({ "responsibility_id": id })
            )
            .await
        ),
        json!({ "code": "actor_required" })
    );

    // An argument that names the acting party is refused before the
    // service is asked: an untyped failure.
    let named = error(
        &liaison,
        "workgraph_register_open",
        json!({ "work_id": plan.id.as_str(), "input_key": "open-3", "actor": "liaison" }),
    )
    .await;
    let ToolError::ExecutionFailed { message } = &named else {
        panic!("expected an untyped tool failure, got {named:?}");
    };
    assert!(message.contains("unknown field"), "{message}");
    assert_eq!(rig.steps().await, steps);
}

/// A surface scoped to an attention projection offers no register tool,
/// asked or not, and a turn that carries a projection is refused each: an
/// attention's authority names item operations and no register step.
async fn an_attention_scope_offers_and_serves_no_register_tool(kind: StoreKind) {
    let rig = Rig::on(kind);
    let service = rig.graph();
    let register = register_names();
    let session_id =
        meerkat_core::SessionId::parse("019e63c2-0000-7000-8000-0000000000d1").expect("session id");
    let goal = service
        .create_goal(GoalCreateRequest {
            failed_child_join_policy: Default::default(),
            cancelled_child_join_policy: Default::default(),
            priority: Default::default(),
            labels: Default::default(),
            due_at: None,
            not_before: None,
            snoozed_until: None,
            external_refs: Vec::new(),
            evidence_refs: Vec::new(),
            status: None,
            realm_id: None,
            namespace: None,
            title: "Coordinate".to_string(),
            description: None,
            completion_policy: WorkCompletionPolicy::SelfAttest,
            target: GoalAttentionTarget::Session { session_id },
            mode: WorkAttentionMode::Coordinate,
            delegated_authority: AttentionDelegatedAuthority::AddEvidence,
            projection_policy: AttentionProjectionPolicy::default(),
        })
        .await
        .expect("create goal");
    let projection = service
        .attention_projection(crate::AttentionProjectionRequest {
            binding_id: goal.attention.binding_id,
            realm_id: None,
            namespace: None,
        })
        .await
        .expect("projection")
        .projection;

    let scoped =
        WorkGraphToolSurface::with_attention_projection(service.clone(), projection.clone())
            .with_register_tools(rig.as_actor("liaison", 3));
    assert!(!scoped.offers_register_tools());
    for name in &register {
        assert!(!surface_names(&scoped).contains(name), "{name}");
        assert!(matches!(
            error(&scoped, name, json!({})).await,
            ToolError::NotFound { .. }
        ));
    }

    let overlay =
        WorkGraphToolSurface::turn_overlay_for_attention_projection(&projection).expect("overlay");
    let allowed = overlay.allowed_tools.clone().expect("an allow list");
    for name in &register {
        assert!(!allowed.iter().any(|tool| tool.as_str() == name), "{name}");
    }
    let context = ToolDispatchContext::default().with_turn_metadata(overlay.dispatch_context);
    let broad = WorkGraphToolSurface::new(service).with_register_tools(rig.as_actor("liaison", 3));
    let raw = serde_json::value::RawValue::from_string(json!({}).to_string()).expect("raw");
    for name in &register {
        let refused = broad
            .dispatch_with_context(
                ToolCallView {
                    id: "call",
                    name,
                    args: &raw,
                },
                &context,
            )
            .await
            .expect_err("a register tool under an attention scope");
        assert!(
            matches!(refused, ToolError::AccessDenied { .. }),
            "{name}: {refused:?}"
        );
    }
    assert_eq!(rig.steps().await, 0);
}

/// The register tools and the work order tools are asked of a surface each
/// on its own. A surface with both lists the item tools and then each part
/// in the order it was asked, and a call reaches the service of its own
/// part.
async fn the_register_tools_stand_beside_the_order_tools(kind: StoreKind) {
    let rig = Rig::on(kind);
    let plan = rig.held_item(&member("liaison"), "release plan").await;
    let items = surface_names(&WorkGraphToolSurface::new(rig.graph()));
    let orders = names_of(&work_order_tools_list());
    let register = register_names();
    let joined = |parts: [&Vec<String>; 3]| -> Vec<String> {
        parts.into_iter().flatten().cloned().collect()
    };

    let orders_first = WorkGraphToolSurface::new(rig.graph())
        .with_order_tools()
        .with_register_tools(rig.as_actor("liaison", 3));
    assert_eq!(
        surface_names(&orders_first),
        joined([&items, &orders, &register])
    );
    let register_first = WorkGraphToolSurface::new(rig.graph())
        .with_register_tools(rig.as_actor("liaison", 3))
        .with_order_tools();
    assert_eq!(
        surface_names(&register_first),
        joined([&items, &register, &orders])
    );

    for surface in [&orders_first, &register_first] {
        assert!(surface.offers_order_tools() && surface.offers_register_tools());
        // The graph's service is bound to nobody here, so the order service
        // answers its own refusal; the register's service is bound.
        let order = error(surface, "workgraph_order_pending", json!({})).await;
        assert_eq!(refusal_of(&order)["code"], "actor_required");
        let read = error(
            surface,
            "workgraph_register_read",
            json!({ "work_id": plan.id.as_str() }),
        )
        .await;
        assert_eq!(
            refusal_of(&read),
            json!({ "code": "responsibility_not_found" })
        );
    }
    let opened = call(
        &register_first,
        "workgraph_register_open",
        json!({ "work_id": plan.id.as_str(), "input_key": "open-1" }),
    )
    .await
    .unwrap();
    assert_eq!(opened["outcome"], "committed", "{opened}");
    let read = call(
        &orders_first,
        "workgraph_register_read",
        json!({ "work_id": plan.id.as_str() }),
    )
    .await
    .unwrap();
    assert_eq!(read["reader_role"], "responsible");
}

/// Run every listed row on the Memory stores and on the SQLite store.
macro_rules! register_surface_rows {
    ($($row:ident),* $(,)?) => {
        mod on_memory {
            $(
                #[tokio::test]
                async fn $row() {
                    super::$row(super::StoreKind::Memory).await;
                }
            )*
        }

        #[cfg(not(target_arch = "wasm32"))]
        mod on_sqlite {
            $(
                #[tokio::test]
                async fn $row() {
                    super::$row(super::StoreKind::Sqlite).await;
                }
            )*
        }
    };
}

register_surface_rows!(
    a_surface_the_host_did_not_ask_the_register_tools_of_has_none,
    a_refusal_leaves_the_surface_with_its_typed_form,
    an_attention_scope_offers_and_serves_no_register_tool,
    the_register_tools_stand_beside_the_order_tools,
);
