//! The tool an agent calls to end its turn without acting.
//!
//! A woken agent that looked at what woke it and rightly decided to do
//! nothing calls this tool with a reason from a closed set. The call ends the
//! turn: no further model request follows, and the run completes carrying the
//! declared reason as typed data. The reason travels as the tool's typed
//! arguments and as a typed session effect; nothing is read from the agent's
//! prose.

use crate::builtin::{BuiltinTool, BuiltinToolError, ToolOutput};
use async_trait::async_trait;
use meerkat_core::types::{ToolProvenance, ToolSourceKind};
use meerkat_core::{KnownNoActionReason, NO_ACTION_TOOL_NAME, SessionEffect, ToolDef};
use serde::Deserialize;
use serde_json::{Value, json};

/// The arguments of the `no_action` tool: one reason, and nothing else. The
/// word is checked against the reasons this build knows after it is decoded,
/// so a word it does not know is refused with the list, not with a decoder's
/// error.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct NoActionArgs {
    reason: String,
}

/// The reasons this build's tool accepts, as the agent is told them.
fn known_words() -> String {
    KnownNoActionReason::ALL
        .into_iter()
        .map(KnownNoActionReason::as_str)
        .collect::<Vec<_>>()
        .join(", ")
}

/// Ends the agent's turn with a typed declaration that it takes no action.
#[derive(Debug, Clone, Default)]
pub struct NoActionTool;

impl NoActionTool {
    pub fn new() -> Self {
        Self
    }
}

#[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
#[cfg_attr(not(target_arch = "wasm32"), async_trait)]
impl BuiltinTool for NoActionTool {
    fn name(&self) -> &'static str {
        NO_ACTION_TOOL_NAME
    }

    fn def(&self) -> ToolDef {
        let reasons: Vec<&'static str> = KnownNoActionReason::ALL
            .into_iter()
            .map(KnownNoActionReason::as_str)
            .collect();
        ToolDef {
            audience: Default::default(),
            name: NO_ACTION_TOOL_NAME.into(),
            description:
                "End this turn without acting. Call it when you have looked at what woke you \
                          and the right thing is to do nothing. Give the reason: nothing_to_do (it \
                          needs nothing done), already_done (it has been done already), \
                          not_addressed_to_me (it is not for you), waiting_on_another (it waits on \
                          someone or something else first), superseded (something newer replaced \
                          it). The call ends the turn at once: you are not asked again, so say \
                          anything you want on record in the same reply. The reason is recorded as \
                          what you declared, whatever else you did in this turn."
                    .into(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "reason": {
                        "type": "string",
                        "enum": reasons,
                        "description": "Why you take no action."
                    }
                },
                "required": ["reason"],
                "additionalProperties": false
            }),
            provenance: Some(ToolProvenance {
                kind: ToolSourceKind::Builtin,
                source_id: "builtin".into(),
                artifact: None,
            }),
        }
    }

    fn default_enabled(&self) -> bool {
        true // Utility tools enabled by default
    }

    /// A declaration about the turn: no state outside the session changes.
    fn mutation_class(&self) -> meerkat_core::ToolMutationClass {
        meerkat_core::ToolMutationClass::ReadOnly
    }

    async fn call(&self, args: Value) -> Result<ToolOutput, BuiltinToolError> {
        let NoActionArgs { reason } = serde_json::from_value(args).map_err(|error| {
            BuiltinToolError::invalid_args(format!(
                "`reason` must be one of {}: {error}",
                known_words()
            ))
        })?;
        let Some(reason) = KnownNoActionReason::from_word(&reason) else {
            return Err(BuiltinToolError::invalid_args(format!(
                "`{reason}` is not a reason this tool knows; `reason` must be one of {}",
                known_words()
            )));
        };
        // The answer stands only if the turn owner records the declaration:
        // where it cannot (the turn is suspended, the run owes an answer in
        // a required form, the call is in no round of a turn), the owner
        // replaces this answer with a typed refusal.
        Ok(ToolOutput::JsonWithEffects {
            value: json!({
                "declared": "no_action",
                "reason": reason.as_str(),
                "turn": "ends"
            }),
            session_effects: vec![SessionEffect::DeclareNoAction { reason }],
        })
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn every_reason_is_declared_as_one_typed_effect() {
        for reason in KnownNoActionReason::ALL {
            let output = NoActionTool::new()
                .call(json!({ "reason": reason.as_str() }))
                .await
                .unwrap();
            let ToolOutput::JsonWithEffects {
                value,
                session_effects,
            } = output
            else {
                panic!("the declaration is a typed effect");
            };
            assert_eq!(value["reason"], json!(reason.as_str()));
            assert_eq!(
                session_effects,
                vec![SessionEffect::DeclareNoAction { reason }]
            );
        }
    }

    #[tokio::test]
    async fn a_word_outside_the_closed_set_is_refused_and_declares_nothing() {
        for args in [
            json!({ "reason": "did_nothing" }),
            json!({}),
            json!({ "reason": "nothing_to_do", "note": "free text" }),
            json!({ "reason": 1 }),
        ] {
            let refused = NoActionTool::new().call(args.clone()).await;
            assert!(
                matches!(refused, Err(BuiltinToolError::InvalidArgs(_))),
                "{args} must be refused as invalid arguments: {refused:?}"
            );
        }
    }

    #[test]
    fn the_schema_lists_exactly_the_closed_reasons() {
        let def = NoActionTool::new().def();
        assert_eq!(def.name.as_str(), "no_action");
        let listed: Vec<String> = def.input_schema["properties"]["reason"]["enum"]
            .as_array()
            .unwrap()
            .iter()
            .map(|word| word.as_str().unwrap().to_string())
            .collect();
        let expected: Vec<String> = KnownNoActionReason::ALL
            .into_iter()
            .map(|reason| reason.as_str().to_string())
            .collect();
        assert_eq!(listed, expected);
    }
}
