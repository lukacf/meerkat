//! Check an account-backed read against the provider's current tool list.
//! This inspects the existing listing without making a tool call or granting access.

use super::PublicReadArguments;
use meerkat_core::ToolDef;
use serde_json::Value;
use std::sync::Arc;

// Check the provider's raw operation for one account-backed read. Its name alone
// cannot show that a member can see it or that the approved call still fits.
// Keep provider text and schema diagnostics out of the operator response.
pub(super) fn matches_operation(
    tools: &[Arc<ToolDef>],
    operation: &str,
    args: &PublicReadArguments,
) -> bool {
    matches_arguments(tools, operation, &serde_json::json!(args))
}

/// Validate a host-generated call (including opaque pagination selectors)
/// against a single, bounded listing. This does not authorize a call.
pub fn matches_arguments(tools: &[Arc<ToolDef>], operation: &str, args: &Value) -> bool {
    let mut matches = tools.iter().filter(|tool| tool.name.as_str() == operation);
    let Some(tool) = matches.next() else {
        return false;
    };
    if matches.next().is_some() || !tool.audience.allows_model() || !tool.input_schema.is_object() {
        return false;
    }
    let schema = &tool.input_schema;
    let mut remaining = 8192;
    serde_json::to_vec(schema).is_ok_and(|bytes| bytes.len() <= 64 * 1024)
        && bounded_schema(schema, schema, SchemaPart::Rule, 0, &mut remaining)
        && jsonschema::validator_for(schema).is_ok_and(|validator| validator.is_valid(args))
}

#[derive(Clone, Copy)]
enum SchemaPart {
    Rule,
    NamedRules,
    Literal,
}

// Provider schemas may be graphs. A small document can refer to itself
// or expand exponentially. Check the total traversal, including repeated
// local references, before giving it to the validator. Accept only literal
// JSON pointers in this document, with no nested resource or anchor scopes.
fn bounded_schema(
    root: &Value,
    node: &Value,
    part: SchemaPart,
    depth: usize,
    remaining: &mut usize,
) -> bool {
    use SchemaPart::{Literal, NamedRules, Rule};

    if depth > 32 || *remaining == 0 {
        return false;
    }
    *remaining -= 1;
    let mut visit = |child, position| bounded_schema(root, child, position, depth + 1, remaining);
    match node {
        Value::Array(items) => items.iter().all(|item| visit(item, part)),
        Value::Object(fields) => fields
            .iter()
            .all(|(key, value)| match (part, key.as_str()) {
                // Examples and defaults can contain ordinary fields named id
                // or $ref. A pointer into one is checked afresh as a rule.
                (Literal, _) | (Rule, "examples" | "example" | "default" | "enum" | "const") => {
                    visit(value, Literal)
                }
                (
                    Rule,
                    "properties" | "patternProperties" | "$defs" | "definitions" | "dependencies"
                    | "dependentSchemas",
                ) => visit(value, NamedRules),
                (Rule, "$ref") => value
                    .as_str()
                    .and_then(|reference| reference.strip_prefix('#'))
                    .filter(|path| path.starts_with('/') && !path.contains('%'))
                    .and_then(|path| root.pointer(path))
                    .is_some_and(|target| visit(target, Rule)),
                (
                    Rule,
                    "$recursiveRef" | "$dynamicRef" | "$anchor" | "$dynamicAnchor"
                    | "$recursiveAnchor",
                ) => false,
                (Rule, "$id" | "id") if depth > 0 && value.is_string() => false,
                _ => visit(value, Rule),
            }),
        _ => true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn account_startup_checks_the_actual_reviewed_call_against_the_live_tool() {
        use meerkat_core::ToolAudience;

        let operation = "slack_read_channel";
        let arguments = serde_json::from_value(json!({"channel_id":"C12","limit":100})).unwrap();
        let definition = ToolDef::new(
            operation,
            "Channel history",
            json!({
                "type":"object", "required":["channel_id", "limit"],
                "properties":{"channel_id":{"type":"string"}, "limit":{"type":"integer","maximum":100}}
            }),
        );
        let check = |tools: Vec<ToolDef>| {
            let tools: Vec<_> = tools.into_iter().map(Arc::new).collect();
            matches_operation(&tools, operation, &arguments)
        };
        let unrelated = ToolDef::new("different", "", json!({}));
        assert!(check(vec![unrelated.clone(), definition.clone()]));
        assert!(!check(vec![unrelated]));
        assert!(!check(vec![definition.clone(), definition.clone()]));
        assert!(!check(vec![
            definition.clone().with_audience(ToolAudience::App)
        ]));
        let mut reduced = definition.clone();
        reduced.input_schema["properties"]["limit"]["maximum"] = json!(50);
        assert!(!check(vec![reduced]));
        for schema in [
            json!({"required":["workspace"]}),
            json!({"properties":{"channel_id":{"type":"integer"}}}),
            json!({"type":"invalid"}),
            json!({"$ref":"https://example.invalid/external.json"}),
            json!({"$defs":{"loop":{"$ref":"#/$defs/loop"}},"$ref":"#/$defs/loop"}),
            json!({"$defs":{"child":{"$dynamicRef":"#child"}}}),
            json!({"$ref":"#"}),
            json!({"$ref":"#/%24defs/count"}),
            json!({"$ref":"#/$defs/missing"}),
            Value::Null,
        ] {
            assert!(!check(vec![ToolDef::new(operation, "", schema)]));
        }
    }

    #[test]
    fn startup_bounds_local_schema_expansion_and_checks_referenced_fields() {
        let check = |schema: Value| {
            let tool = ToolDef::new("read", "", schema);
            let args = serde_json::from_value(json!({"limit":40})).unwrap();
            matches_operation(&[Arc::new(tool)], "read", &args)
        };
        let mut schema = json!({
            "properties":{"limit":{"$ref":"#/$defs/count"}},
            "$defs":{"count":{"type":"integer","maximum":40}}
        });
        assert!(check(schema.clone()));
        schema["$defs"]["count"]["maximum"] = json!(39);
        assert!(!check(schema));

        assert!(check(json!({
            "default":{"id":"C12"}, "examples":[{"id":"C12","$ref":"ordinary text"}],
            "properties":{"default":{"type":"string"}}
        })));
        assert!(!check(json!({"properties":{"default":{"$ref":"#"}}})));
        assert!(!check(
            json!({"examples":[{"$ref":"#"}],"$ref":"#/examples/0"})
        ));

        // The physical schema fits and the depth stays under ten.
        // Following every branch would exceed the total work budget.
        let repeated = json!({
            "$defs":{"group":{"allOf":vec![json!({});100]}},
            "allOf":vec![json!({"$ref":"#/$defs/group"});100]
        });
        assert!(!check(repeated));

        let padding = 64 * 1024
            - serde_json::to_vec(&json!({"description":""}))
                .unwrap()
                .len();
        assert!(check(json!({"description":"x".repeat(padding)})));
        assert!(!check(json!({"description":"x".repeat(padding + 1)})));
    }
}
