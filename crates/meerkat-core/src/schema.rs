//! Meerkat-native schema abstraction and normalization.
//!
//! Provider-specific lowering lives in the adapter crates. Shared traversal visits
//! schema objects, not user data stored in an enum, default, example or constant.

use crate::Provider;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

/// Schema format versions supported by Meerkat.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SchemaFormat {
    #[default]
    MeerkatV1,
}

/// Compatibility mode for provider lowering.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SchemaCompat {
    #[default]
    Lossy,
    Strict,
}

/// Warnings emitted during schema lowering.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct SchemaWarning {
    pub provider: Provider,
    pub path: String,
    pub message: String,
}

/// Errors for schema parsing/compilation.
#[derive(Debug, thiserror::Error)]
pub enum SchemaError {
    #[error("Schema must be a JSON object at the root")]
    InvalidRoot,
    #[error("Schema contains unsupported features for {provider:?}: {warnings:?}")]
    UnsupportedFeatures {
        provider: Provider,
        warnings: Vec<SchemaWarning>,
    },
}

/// A Meerkat-native JSON schema.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct MeerkatSchema(Value);

impl MeerkatSchema {
    /// Create a new Meerkat schema with normalization.
    pub fn new(schema: Value) -> Result<Self, SchemaError> {
        if !schema.is_object() {
            return Err(SchemaError::InvalidRoot);
        }
        let mut normalized = schema;
        normalize_schema(&mut normalized);
        Ok(Self(normalized))
    }

    /// Access the underlying JSON value.
    pub fn as_value(&self) -> &Value {
        &self.0
    }
}

/// Provider-compiled schema and warnings.
///
/// `schema` is the validation schema: the agent validates the model's reply
/// against it (and retries on a violation), and it is the schema to show the
/// model. A provider adapter may send a further-lowered schema in its native
/// structured-output slot when that slot rejects some JSON Schema keywords
/// (Anthropic's `output_config.format` does); that slot schema is an adapter
/// request detail and never replaces `schema` for validation or display.
#[derive(Debug, Clone)]
pub struct CompiledSchema {
    pub schema: Value,
    pub warnings: Vec<SchemaWarning>,
}

/// The ONE infallible tool-input schema emission for a typed argument struct.
///
/// `schemars::Schema` is `#[repr(transparent)] struct Schema(Value)`;
/// `Schema::to_value` hands back the schema's own inner JSON value directly.
/// There is no serialization step to fail and therefore no fail-open path
/// that could launder a failure into a `null`/`{"type":"object"}` placeholder
/// schema. Every dispatcher/surface that advertises a tool input schema for a
/// typed struct must derive it through this helper (directly or via the
/// `meerkat-tools` re-export) — never through a fallible
/// `serde_json::to_value(schema_for!(..)).unwrap_or_else(..)` round-trip.
pub fn tool_input_schema_for<T: schemars::JsonSchema>() -> Value {
    let schema = schemars::schema_for!(T);
    let mut value = schema.to_value();

    // Some generators omit empty `properties`/`required` for `{}`.
    // Our tool schema contract expects explicit presence of both keys.
    if let Value::Object(ref mut obj) = value
        && obj.get("type").and_then(Value::as_str) == Some("object")
    {
        obj.entry("properties".to_string())
            .or_insert_with(|| Value::Object(Map::new()));
        obj.entry("required".to_string())
            .or_insert_with(|| Value::Array(Vec::new()));
    }

    value
}

/// The positions that hold subschemas in JSON Schema drafts 4 through 2020-12.
/// Unknown keywords can be application data; do not descend through them.
enum ChildSchemas {
    One,
    List,
    Named,
}

impl ChildSchemas {
    fn at(keyword: &str, value: &Value) -> Option<Self> {
        match keyword {
            "properties" | "patternProperties" | "$defs" | "definitions" | "dependentSchemas"
            | "dependencies" => Some(Self::Named),
            "allOf" | "oneOf" | "anyOf" | "prefixItems" => Some(Self::List),
            "items" if value.is_array() => Some(Self::List),
            "items"
            | "additionalItems"
            | "additionalProperties"
            | "unevaluatedProperties"
            | "unevaluatedItems"
            | "contains"
            | "propertyNames"
            | "not"
            | "if"
            | "then"
            | "else"
            | "contentSchema" => Some(Self::One),
            _ => None,
        }
    }
}

/// Copy a schema keyword value, transforming only its immediate subschemas.
/// The callback's depth is relative to the containing schema object: one JSON
/// level for `items: {...}`, two for a named property or a list member. This
/// lets bounded transforms keep their existing JSON nesting limit. Literal
/// data, field names, and malformed non-schema children are copied verbatim.
pub fn map_schema_keyword_value(
    keyword: &str,
    value: &Value,
    mut map: impl FnMut(&Value, usize) -> Value,
) -> Value {
    let mut child = |value: &Value, depth| {
        if value.is_object() || value.is_boolean() {
            map(value, depth)
        } else {
            value.clone()
        }
    };
    match (ChildSchemas::at(keyword, value), value) {
        (Some(ChildSchemas::One), value) => child(value, 1),
        (Some(ChildSchemas::List), Value::Array(items)) => {
            Value::Array(items.iter().map(|item| child(item, 2)).collect())
        }
        (Some(ChildSchemas::Named), Value::Object(fields)) => Value::Object(
            fields
                .iter()
                .map(|(name, value)| (name.clone(), child(value, 2)))
                .collect(),
        ),
        _ => value.clone(),
    }
}

/// Whether any schema object satisfies `predicate`. Short-circuits without
/// allocating JSON pointers, for readers that only need a yes/no answer.
pub fn any_schema_object(value: &Value, predicate: impl Fn(&Map<String, Value>) -> bool) -> bool {
    fn walk(value: &Value, predicate: &impl Fn(&Map<String, Value>) -> bool) -> bool {
        let Value::Object(obj) = value else {
            return false;
        };
        predicate(obj)
            || obj
                .iter()
                .any(|(key, child)| match (ChildSchemas::at(key, child), child) {
                    (Some(ChildSchemas::One), value) => walk(value, predicate),
                    (Some(ChildSchemas::List), Value::Array(items)) => {
                        items.iter().any(|item| walk(item, predicate))
                    }
                    (Some(ChildSchemas::Named), Value::Object(fields)) => {
                        fields.values().any(|field| walk(field, predicate))
                    }
                    _ => false,
                })
    }
    walk(value, &predicate)
}

/// Visit schema objects in pre-order, including the root. A literal in `const`,
/// `enum`, `examples` or `default`, or a map of field names, is not a schema.
/// Boolean schemas have no object keywords to visit. A visitor's edits to the
/// current object take effect before the walk descends into its subschemas.
pub fn visit_schema_objects_mut(value: &mut Value, mut visit: impl FnMut(&mut Map<String, Value>)) {
    fn walk(value: &mut Value, visit: &mut impl FnMut(&mut Map<String, Value>)) {
        let Value::Object(obj) = value else { return };
        visit(obj);
        for (key, child) in obj {
            match (ChildSchemas::at(key, child), child) {
                (Some(ChildSchemas::One), child) => walk(child, visit),
                (Some(ChildSchemas::List), Value::Array(items)) => {
                    for item in items {
                        walk(item, visit);
                    }
                }
                (Some(ChildSchemas::Named), Value::Object(fields)) => {
                    for field in fields.values_mut() {
                        walk(field, visit);
                    }
                }
                _ => {}
            }
        }
    }
    walk(value, &mut visit);
}

/// Visit the same schema objects as [`visit_schema_objects_mut`], paired with
/// their RFC 6901 JSON Pointers. The root pointer is the empty string.
pub fn visit_schema_objects(value: &Value, mut visit: impl FnMut(&str, &Map<String, Value>)) {
    fn push_token(pointer: &mut String, token: &str) {
        pointer.push('/');
        for c in token.chars() {
            match c {
                '/' => pointer.push_str("~1"),
                '~' => pointer.push_str("~0"),
                c => pointer.push(c),
            }
        }
    }
    fn walk(
        value: &Value,
        pointer: &mut String,
        visit: &mut impl FnMut(&str, &Map<String, Value>),
    ) {
        let Value::Object(obj) = value else { return };
        visit(pointer, obj);
        let base = pointer.len();
        for (key, child) in obj {
            let Some(layout) = ChildSchemas::at(key, child) else {
                continue;
            };
            push_token(pointer, key);
            let field = pointer.len();
            match (layout, child) {
                (ChildSchemas::One, child) => walk(child, pointer, visit),
                (ChildSchemas::List, Value::Array(items)) => {
                    for (index, item) in items.iter().enumerate() {
                        push_token(pointer, &index.to_string());
                        walk(item, pointer, visit);
                        pointer.truncate(field);
                    }
                }
                (ChildSchemas::Named, Value::Object(fields)) => {
                    for (name, child) in fields {
                        push_token(pointer, name);
                        walk(child, pointer, visit);
                        pointer.truncate(field);
                    }
                }
                _ => {}
            }
            pointer.truncate(base);
        }
    }
    walk(value, &mut String::new(), &mut visit);
}

fn normalize_schema(value: &mut Value) {
    visit_schema_objects_mut(value, |obj| {
        let is_object_type = match obj.get("type") {
            Some(Value::String(t)) => t == "object",
            Some(Value::Array(types)) => types.iter().any(|t| t.as_str() == Some("object")),
            _ => obj.contains_key("properties") || obj.contains_key("required"),
        };
        if is_object_type {
            obj.entry("properties".to_string())
                .or_insert_with(|| Value::Object(Map::new()));
            obj.entry("required".to_string())
                .or_insert_with(|| Value::Array(Vec::new()));
        }
    });
}

#[cfg(test)]
mod tests {
    use super::MeerkatSchema;
    use serde_json::json;

    #[test]
    fn test_normalize_adds_properties_and_required() -> Result<(), Box<dyn std::error::Error>> {
        let schema = json!({"type": "object"});
        let schema = MeerkatSchema::new(schema)?;
        assert!(schema.as_value().get("properties").is_some());
        assert!(schema.as_value().get("required").is_some());
        Ok(())
    }

    #[test]
    fn test_invalid_root_rejected() {
        assert!(MeerkatSchema::new(json!("string")).is_err());
        assert!(MeerkatSchema::new(json!(42)).is_err());
    }

    #[test]
    fn test_normalize_recurses_nested_objects() -> Result<(), Box<dyn std::error::Error>> {
        let schema = json!({
            "type": "object",
            "properties": {
                "profile": {
                    "type": "object",
                    "properties": {
                        "city": {"type": "string"}
                    }
                },
                "items": {
                    "type": "array",
                    "items": {
                        "type": "object"
                    }
                },
                "variant": {
                    "anyOf": [
                        {"type": "object"},
                        {"type": "string"}
                    ]
                }
            }
        });

        let schema = MeerkatSchema::new(schema)?;
        let root = schema.as_value();

        assert!(root.get("required").is_some());
        assert!(root["properties"]["profile"].get("required").is_some());
        assert!(
            root["properties"]["items"]["items"]
                .get("properties")
                .is_some()
        );
        assert!(
            root["properties"]["variant"]["anyOf"][0]
                .get("required")
                .is_some()
        );
        Ok(())
    }

    #[test]
    fn both_visitors_walk_the_same_schema_positions() {
        let mut schema = json!({
            "properties": {"a/b~c": {"items": [{}, {"not": {}}]}},
            "dependencies": {"by_schema": {}, "by_name": ["other"]},
            "additionalProperties": false,
            "const": {"properties": {"not_a_schema": {}}}
        });
        let mut pointers = Vec::new();
        super::visit_schema_objects(&schema, |path, _| pointers.push(path.to_owned()));
        pointers.sort();
        assert_eq!(
            pointers,
            [
                "",
                "/dependencies/by_schema",
                "/properties/a~1b~0c",
                "/properties/a~1b~0c/items/0",
                "/properties/a~1b~0c/items/1",
                "/properties/a~1b~0c/items/1/not"
            ]
        );
        let mut visited = 0;
        super::visit_schema_objects_mut(&mut schema, |obj| {
            visited += 1;
            obj.insert("title".into(), json!("visited"));
        });
        assert_eq!(visited, pointers.len());
        for path in pointers {
            assert_eq!(
                schema.pointer(&path).and_then(|v| v.get("title")),
                Some(&json!("visited"))
            );
        }
        assert_eq!(schema["const"], json!({"properties": {"not_a_schema": {}}}));
    }

    #[test]
    fn normalization_visits_schemas_not_property_names_or_literal_data()
    -> Result<(), super::SchemaError> {
        let literal = json!({"type": "object", "required": ["a"]});
        let schema = MeerkatSchema::new(json!({
            "type": "object",
            "properties": {"required": {"const": literal, "examples": [literal]}},
            "$defs": {"properties": {"type": "object"}},
            "prefixItems": [{"type": "object"}],
            "default": literal
        }))?;
        let value = schema.as_value();
        assert_eq!(
            value["properties"],
            json!({"required": {"const": literal, "examples": [literal]}})
        );
        assert_eq!(value["default"], literal);
        let object = json!({"type": "object", "properties": {}, "required": []});
        assert_eq!(value["$defs"], json!({"properties": object}));
        assert_eq!(value["prefixItems"], json!([object]));
        Ok(())
    }

    #[test]
    fn test_normalize_preserves_existing_object_shape() -> Result<(), Box<dyn std::error::Error>> {
        let schema = json!({
            "type": "object",
            "properties": {
                "name": {"type": "string"}
            },
            "required": ["name"]
        });

        let schema = MeerkatSchema::new(schema)?;
        let root = schema.as_value();

        assert_eq!(root["required"], json!(["name"]));
        assert_eq!(root["properties"]["name"]["type"], "string");
        Ok(())
    }
}
