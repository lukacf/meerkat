//! Structured output extraction utilities.
//!
//! Extraction is integrated into the main state machine loop in `state.rs`.
//! This module provides the constant prompt and helper functions used by the
//! extraction path: markdown code-fence stripping and named object wrapper
//! unwrapping.

use crate::error::AgentError;
use crate::schema::SchemaWarning;
use crate::types::OutputSchema;
use serde_json::Value;

/// Default prompt for the structured output extraction turn.
pub const DEFAULT_EXTRACTION_PROMPT: &str = "Provide the final output as valid JSON matching \
    the required schema. Output ONLY the JSON, no additional text or markdown formatting.";

#[derive(Debug, Default)]
pub(crate) struct ExtractionState {
    primary_output: Option<String>,
    result: Option<Value>,
    schema_warnings: Option<Vec<SchemaWarning>>,
    /// Measured provider requests of the current extraction phase, in order.
    /// Published on the extraction outcome event, which is the only
    /// per-call accounting extraction has on the event stream.
    request_usage: Vec<crate::types::TurnUsage>,
}

impl ExtractionState {
    pub(super) fn reset(&mut self) {
        self.primary_output = None;
        self.result = None;
        self.schema_warnings = None;
        self.request_usage.clear();
    }

    pub(super) fn record_request_usage(&mut self, usage: crate::types::TurnUsage) {
        self.request_usage.push(usage);
    }

    pub(super) fn request_usage(&self) -> &[crate::types::TurnUsage] {
        &self.request_usage
    }

    pub(super) fn set_primary_output(&mut self, output: String) {
        self.primary_output = Some(output);
    }

    pub(super) fn primary_output(&self) -> Option<&str> {
        self.primary_output.as_deref()
    }

    pub(super) fn set_schema_warnings(&mut self, warnings: Vec<SchemaWarning>) {
        self.schema_warnings = if warnings.is_empty() {
            None
        } else {
            Some(warnings)
        };
    }

    pub(super) fn record_success(&mut self, value: Value) {
        self.result = Some(value);
    }

    pub(super) fn take_result(&mut self) -> Option<Value> {
        self.result.take()
    }

    pub(super) fn take_schema_warnings(&mut self) -> Option<Vec<SchemaWarning>> {
        self.schema_warnings.take()
    }
}

#[derive(Debug, Clone, PartialEq)]
pub(super) enum ExtractionValidation {
    Passed(Value),
    Failed { error: String, retry_prompt: String },
}

/// How the JSON Schema `format` keyword is treated when validating a reply.
///
/// Draft 2020-12 (the validator's default draft) treats `format` as an
/// annotation, so `{"type":"string","format":"date-time"}` accepts any string.
/// Providers that decode natively against the schema (Anthropic, OpenAI with
/// `strict`) do enforce common formats, so a value the extraction request
/// would have been forced to produce can differ from a free-form final reply.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum FormatAssertion {
    /// `format` is an annotation only (the validator's draft default). The
    /// extraction phase validates this way, unchanged.
    Annotation,
    /// Known `format` values are asserted; unknown formats stay ignored.
    /// Validate-first uses this, so a final reply that breaks a declared
    /// format falls back to the extraction request instead of being accepted.
    Asserted,
}

pub(super) fn validate_response_text(
    content: &str,
    output_schema: &OutputSchema,
    compiled_schema: &Value,
    formats: FormatAssertion,
) -> Result<ExtractionValidation, AgentError> {
    let json_content = strip_code_fences(content.trim());
    // A reply is model text. One that uses a key the JSON layer reserves
    // for itself would not be read back as it was written once it is kept
    // as the run's structured output, and one nested deeper than a value is
    // kept could be written into a document that cannot be read back, so
    // it is no valid output: the model is asked again. Walked as text,
    // before the layer reads it.
    if let Some(found) = crate::JsonEntryFault::in_json_text(json_content) {
        return Ok(invalid_validation(format!(
            "Invalid output: the output uses {found}"
        )));
    }
    let parsed = match serde_json::from_str::<Value>(json_content) {
        Ok(parsed) => parsed,
        Err(error) => {
            return Ok(invalid_validation(format!("Invalid JSON: {error}")));
        }
    };

    let normalized = unwrap_named_object_wrapper(parsed, output_schema);

    #[cfg(feature = "jsonschema")]
    {
        let validator = match formats {
            FormatAssertion::Annotation => jsonschema::Validator::new(compiled_schema),
            FormatAssertion::Asserted => jsonschema::options()
                .should_validate_formats(true)
                .build(compiled_schema),
        }
        .map_err(|error| AgentError::InvalidOutputSchema(error.to_string()))?;
        if let Err(error) = validator.validate(&normalized) {
            return Ok(invalid_validation(format!(
                "Schema validation failed: {error}"
            )));
        }
    }
    #[cfg(not(feature = "jsonschema"))]
    {
        let _ = (compiled_schema, &normalized, formats);
        // Fail closed: a declared output schema demands real validation. When
        // the `jsonschema` validator is compiled out we cannot honor that
        // contract, so we must NOT launder unvalidated JSON into a `Passed`
        // verdict. Surface the typed `InvalidOutputSchema` fault instead.
        return Err(AgentError::InvalidOutputSchema(
            "structured output schema validation is unavailable (jsonschema feature disabled); \
             refusing to accept output without validating it against the declared schema"
                .to_string(),
        ));
    }

    #[cfg(feature = "jsonschema")]
    Ok(ExtractionValidation::Passed(normalized))
}

fn invalid_validation(error: String) -> ExtractionValidation {
    let retry_prompt = retry_prompt_for_error(&error);
    ExtractionValidation::Failed {
        error,
        retry_prompt,
    }
}

pub(super) fn retry_prompt_for_error(error: &str) -> String {
    format!(
        "The previous output was invalid: {error}. \
        Please provide valid JSON matching the schema. \
        Output ONLY the JSON, no additional text."
    )
}

/// Strip markdown code fences from JSON content.
///
/// LLMs sometimes wrap JSON in ```json ... ``` even when asked not to.
pub(super) fn strip_code_fences(content: &str) -> &str {
    let trimmed = content.trim();

    // Check for ```json or ``` at start
    let without_prefix = if let Some(stripped) = trimmed.strip_prefix("```json") {
        stripped
    } else if let Some(stripped) = trimmed.strip_prefix("```") {
        stripped
    } else {
        return trimmed;
    };

    // Check for ``` at end
    let without_suffix = without_prefix.trim();
    if let Some(stripped) = without_suffix.strip_suffix("```") {
        stripped.trim()
    } else {
        without_suffix.trim()
    }
}

/// Some providers may wrap valid schema output in a named envelope
/// (for example, `{"advisor": {...actual schema object...}}`).
/// When the envelope key is the schema name and the inner object clearly
/// matches the root schema shape better than the wrapped object, unwrap it.
pub(super) fn unwrap_named_object_wrapper(parsed: Value, output_schema: &OutputSchema) -> Value {
    let Some(wrapper_key) = output_schema.name.as_deref() else {
        return parsed;
    };
    let Value::Object(outer) = &parsed else {
        return parsed;
    };
    if outer.len() != 1 {
        return parsed;
    }
    let Some(Value::Object(inner)) = outer.get(wrapper_key) else {
        return parsed;
    };

    let schema = output_schema.schema.as_value();
    let required = schema
        .get("required")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(Value::as_str)
                .collect::<std::collections::HashSet<_>>()
        })
        .unwrap_or_default();
    let properties = schema
        .get("properties")
        .and_then(Value::as_object)
        .map(|obj| {
            obj.keys()
                .map(std::string::String::as_str)
                .collect::<std::collections::HashSet<_>>()
        })
        .unwrap_or_default();

    let wrapper_is_declared = required.contains(wrapper_key) || properties.contains(wrapper_key);
    if wrapper_is_declared {
        return parsed;
    }

    let outer_has_all_required = required.iter().all(|key| outer.contains_key(*key));
    let inner_has_all_required = required.iter().all(|key| inner.contains_key(*key));
    let outer_matches_properties = properties.iter().any(|key| outer.contains_key(*key));
    let inner_matches_properties = properties.iter().any(|key| inner.contains_key(*key));

    if inner_has_all_required && !outer_has_all_required {
        return Value::Object(inner.clone());
    }
    if inner_matches_properties && !outer_matches_properties {
        return Value::Object(inner.clone());
    }

    parsed
}

#[cfg(test)]
#[allow(clippy::panic)]
mod tests {
    use super::*;
    use crate::types::OutputSchema;
    use serde_json::json;

    #[test]
    fn test_strip_code_fences_no_fences() {
        assert_eq!(
            strip_code_fences(r#"{"name": "test"}"#),
            r#"{"name": "test"}"#
        );
    }

    #[test]
    fn test_strip_code_fences_json_fence() {
        let input = r#"```json
{"name": "test"}
```"#;
        assert_eq!(strip_code_fences(input), r#"{"name": "test"}"#);
    }

    #[test]
    fn test_strip_code_fences_plain_fence() {
        let input = r#"```
{"name": "test"}
```"#;
        assert_eq!(strip_code_fences(input), r#"{"name": "test"}"#);
    }

    #[test]
    fn test_strip_code_fences_with_whitespace() {
        let input = r#"
```json
  {"name": "test"}
```
"#;
        assert_eq!(strip_code_fences(input), r#"{"name": "test"}"#);
    }

    #[test]
    fn test_unwrap_named_object_wrapper_when_inner_matches_schema()
    -> Result<(), Box<dyn std::error::Error>> {
        let schema = OutputSchema::new(json!({
            "type": "object",
            "properties": { "response": { "type": "string" } },
            "required": ["response"]
        }))?
        .with_name("advisor");

        let parsed = json!({
            "advisor": {
                "response": "hello"
            }
        });

        let normalized = unwrap_named_object_wrapper(parsed, &schema);
        assert_eq!(normalized, json!({"response": "hello"}));
        Ok(())
    }

    #[test]
    fn test_unwrap_named_object_wrapper_preserves_declared_wrapper_key()
    -> Result<(), Box<dyn std::error::Error>> {
        let schema = OutputSchema::new(json!({
            "type": "object",
            "properties": { "advisor": { "type": "object" } },
            "required": ["advisor"]
        }))?
        .with_name("advisor");

        let parsed = json!({
            "advisor": {
                "response": "hello"
            }
        });

        let normalized = unwrap_named_object_wrapper(parsed.clone(), &schema);
        assert_eq!(normalized, parsed);
        Ok(())
    }

    #[test]
    fn test_validate_response_text_returns_retry_prompt_for_invalid_json()
    -> Result<(), Box<dyn std::error::Error>> {
        let schema = OutputSchema::new(json!({
            "type": "object",
            "properties": { "answer": { "type": "string" } },
            "required": ["answer"]
        }))?;

        let result = validate_response_text(
            "not json {{{",
            &schema,
            schema.schema.as_value(),
            FormatAssertion::Annotation,
        )?;

        match result {
            ExtractionValidation::Failed {
                error,
                retry_prompt,
            } => {
                assert!(error.contains("Invalid JSON"));
                assert!(retry_prompt.contains(&error));
                assert!(retry_prompt.contains("Output ONLY the JSON"));
            }
            ExtractionValidation::Passed(value) => {
                panic!("expected invalid JSON failure, got {value:?}")
            }
        }
        Ok(())
    }

    #[cfg(feature = "jsonschema")]
    #[test]
    fn test_validate_response_text_rejects_schema_mismatch()
    -> Result<(), Box<dyn std::error::Error>> {
        let schema = OutputSchema::new(json!({
            "type": "object",
            "properties": { "count": { "type": "integer" } },
            "required": ["count"]
        }))?;

        let result = validate_response_text(
            r#"{"count":"wrong"}"#,
            &schema,
            schema.schema.as_value(),
            FormatAssertion::Annotation,
        )?;

        match result {
            ExtractionValidation::Failed { error, .. } => {
                assert!(error.contains("Schema validation failed"));
            }
            ExtractionValidation::Passed(value) => {
                panic!("expected schema failure, got {value:?}")
            }
        }
        Ok(())
    }

    /// A reply that uses a key that begins with `$serde_json::private::` is
    /// an invalid output, wherever the key stands and whatever the schema
    /// allows: the model is asked again, with the namespace named and
    /// nothing of the reply. A reply that only resembles such a key passes
    /// as before.
    #[cfg(feature = "jsonschema")]
    #[test]
    fn a_reply_with_a_key_the_json_layer_reserves_is_an_invalid_output()
    -> Result<(), Box<dyn std::error::Error>> {
        let schema = OutputSchema::new(json!({ "type": "object" }))?;
        // The dollar sign as a `u` escape, built here so that this file
        // holds no such escape itself.
        let escaped_dollar = ["\\", "u", "0024"].concat();
        for reply in [
            r#"{"$serde_json::private::RawValue":"{}","item":"private-notes"}"#.to_string(),
            r#"{"$serde_json::private::RawValue":"{\"item\":\"private-notes\"}"}"#.to_string(),
            r#"{"item":"private-notes","$serde_json::private::RawValue":"{}"}"#.to_string(),
            format!(
                r#"{{"item":"private-notes","{escaped_dollar}serde_json::private::RawValue":"{{}}"}}"#
            ),
            r#"{"items":[1,{"item":"private-notes","$serde_json::private::Other":"x"}]}"#
                .to_string(),
            "```json\n{\"item\":\"private-notes\",\"$serde_json::private::\":1}\n```".to_string(),
        ] {
            let result = validate_response_text(
                &reply,
                &schema,
                schema.schema.as_value(),
                FormatAssertion::Annotation,
            )?;
            let ExtractionValidation::Failed {
                error,
                retry_prompt,
            } = result
            else {
                panic!("{reply} is an invalid output: {result:?}");
            };
            for said in [&error, &retry_prompt] {
                assert!(
                    said.contains("a key that begins with `$serde_json::private::`"),
                    "{reply}: {said}"
                );
                assert!(
                    !said.contains("private-notes") && !said.contains("RawValue"),
                    "{reply}: {said}"
                );
            }
        }

        for reply in [
            r#"{"$serde_json":1,"$serde_json::private":2,"$serde_json::private:":3}"#,
            r#"{"$SERDE_JSON::PRIVATE::RawValue":4}"#,
            r#"{"text":"$serde_json::private::RawValue","list":["$serde_json::private::"]}"#,
        ] {
            let result = validate_response_text(
                reply,
                &schema,
                schema.schema.as_value(),
                FormatAssertion::Annotation,
            )?;
            assert_eq!(
                result,
                ExtractionValidation::Passed(serde_json::from_str(reply)?),
                "{reply}"
            );
        }
        Ok(())
    }

    /// A reply whose arrays and objects nest deeper than a value is kept is
    /// an invalid output, whatever the schema allows, bare or in a code
    /// fence: the model is asked again, with the bound named and nothing of
    /// the reply. A reply nested to the bound passes as before.
    #[cfg(feature = "jsonschema")]
    #[test]
    fn a_reply_nested_past_the_bound_is_an_invalid_output() -> Result<(), Box<dyn std::error::Error>>
    {
        /// The deepest nesting of arrays and objects that is taken.
        const NESTING_BOUND: usize = crate::MAX_JSON_NESTING;

        /// A reply whose arrays and objects nest `depth` deep.
        fn reply_nested(depth: usize) -> String {
            format!(
                "{{\"rows\":{}1{}}}",
                "[".repeat(depth - 1),
                "]".repeat(depth - 1)
            )
        }

        let schema = OutputSchema::new(json!({ "type": "object" }))?;

        let reply = reply_nested(NESTING_BOUND);
        let result = validate_response_text(
            &reply,
            &schema,
            schema.schema.as_value(),
            FormatAssertion::Annotation,
        )?;
        assert_eq!(
            result,
            ExtractionValidation::Passed(serde_json::from_str(&reply)?),
            "a reply nested to the bound passes"
        );

        for reply in [
            reply_nested(NESTING_BOUND + 1),
            format!("```json\n{}\n```", reply_nested(NESTING_BOUND + 1)),
            reply_nested(400),
        ] {
            let result = validate_response_text(
                &reply,
                &schema,
                schema.schema.as_value(),
                FormatAssertion::Annotation,
            )?;
            let ExtractionValidation::Failed {
                error,
                retry_prompt,
            } = result
            else {
                panic!("a reply nested past the bound is an invalid output: {result:?}");
            };
            for said in [&error, &retry_prompt] {
                assert!(
                    said.contains(&format!(
                        "arrays and objects nested more than {NESTING_BOUND} deep"
                    )),
                    "{said}"
                );
                assert!(!said.contains("[["), "{said}");
            }
        }
        Ok(())
    }

    #[cfg(feature = "jsonschema")]
    #[test]
    fn test_validate_response_text_accepts_unwrapped_schema_match()
    -> Result<(), Box<dyn std::error::Error>> {
        let schema = OutputSchema::new(json!({
            "type": "object",
            "properties": { "response": { "type": "string" } },
            "required": ["response"]
        }))?
        .with_name("advisor");

        let result = validate_response_text(
            r#"{"advisor":{"response":"hello"}}"#,
            &schema,
            schema.schema.as_value(),
            FormatAssertion::Annotation,
        )?;

        assert_eq!(
            result,
            ExtractionValidation::Passed(json!({"response": "hello"}))
        );
        Ok(())
    }

    #[cfg(feature = "jsonschema")]
    fn format_schema() -> Result<OutputSchema, Box<dyn std::error::Error>> {
        Ok(OutputSchema::new(json!({
            "type": "object",
            "properties": {
                "due": { "type": "string", "format": "date-time" },
                "owner": { "type": "string", "format": "email" },
                "ref": { "type": "string", "format": "uuid" },
                "home": { "type": "string", "format": "uri" },
                "tag": { "type": "string", "format": "x-vendor-unknown" }
            },
            "required": ["due", "owner"]
        }))?)
    }

    /// Draft 2020-12 treats `format` as an annotation. The extraction phase
    /// keeps that behavior unchanged.
    #[cfg(feature = "jsonschema")]
    #[test]
    fn test_validate_response_text_annotation_mode_ignores_format()
    -> Result<(), Box<dyn std::error::Error>> {
        let schema = format_schema()?;
        let result = validate_response_text(
            r#"{"due":"next Friday","owner":"the backend team"}"#,
            &schema,
            schema.schema.as_value(),
            FormatAssertion::Annotation,
        )?;
        assert!(
            matches!(result, ExtractionValidation::Passed(_)),
            "annotation mode must not assert formats: {result:?}"
        );
        Ok(())
    }

    /// Validate-first asserts known formats, so a reply that breaks a
    /// declared format is not accepted.
    #[cfg(feature = "jsonschema")]
    #[test]
    fn test_validate_response_text_asserted_mode_rejects_format_violations()
    -> Result<(), Box<dyn std::error::Error>> {
        let schema = format_schema()?;
        for reply in [
            r#"{"due":"next Friday","owner":"backend@example.com"}"#,
            r#"{"due":"2026-09-25T10:00:00Z","owner":"the backend team"}"#,
            r#"{"due":"2026-09-25T10:00:00Z","owner":"backend@example.com","ref":"not-a-uuid"}"#,
            r#"{"due":"2026-09-25T10:00:00Z","owner":"backend@example.com","home":"not a uri"}"#,
        ] {
            let result = validate_response_text(
                reply,
                &schema,
                schema.schema.as_value(),
                FormatAssertion::Asserted,
            )?;
            match result {
                ExtractionValidation::Failed { error, .. } => {
                    assert!(error.contains("Schema validation failed"), "{error}");
                }
                ExtractionValidation::Passed(value) => {
                    panic!("format violation must fail validate-first, got {value:?}")
                }
            }
        }
        Ok(())
    }

    /// Conforming values pass, and an unknown format stays ignored rather
    /// than failing every reply.
    #[cfg(feature = "jsonschema")]
    #[test]
    fn test_validate_response_text_asserted_mode_accepts_conforming_formats()
    -> Result<(), Box<dyn std::error::Error>> {
        let schema = format_schema()?;
        let reply = r#"{"due":"2026-09-25T10:00:00Z","owner":"backend@example.com","ref":"67e55044-10b1-426f-9247-bb680e5fe0c8","home":"https://example.com/team","tag":"anything"}"#;
        let result = validate_response_text(
            reply,
            &schema,
            schema.schema.as_value(),
            FormatAssertion::Asserted,
        )?;
        assert!(
            matches!(result, ExtractionValidation::Passed(_)),
            "conforming formats must pass: {result:?}"
        );
        Ok(())
    }

    /// Row #66: when the `jsonschema` validator is compiled out, a
    /// schema-configured extraction must fail closed (typed
    /// `AgentError::InvalidOutputSchema`) instead of laundering unvalidated
    /// JSON into `ExtractionValidation::Passed`.
    #[cfg(not(feature = "jsonschema"))]
    #[test]
    fn test_validate_response_text_fails_closed_without_validator()
    -> Result<(), Box<dyn std::error::Error>> {
        let schema = OutputSchema::new(json!({
            "type": "object",
            "properties": { "response": { "type": "string" } },
            "required": ["response"]
        }))?;

        // Syntactically valid, schema-conformant JSON. With the validator
        // compiled in this would be `Passed`; without it, the declared schema
        // contract cannot be honored, so it must surface a typed fault.
        let result = validate_response_text(
            r#"{"response":"hello"}"#,
            &schema,
            schema.schema.as_value(),
            FormatAssertion::Asserted,
        );

        match result {
            Err(AgentError::InvalidOutputSchema(_)) => Ok(()),
            other => panic!("expected fail-closed InvalidOutputSchema, got {other:?}"),
        }
    }
}
