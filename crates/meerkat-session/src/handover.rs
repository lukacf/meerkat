//! Handover tool: the agent's own structured handover across a compaction.
//!
//! A compaction replaces older turns by a summary the host has written for
//! the agent. What the agent itself must not lose (what it owes, what was
//! decided, the ids it needs, what it does next) it writes down with this
//! tool. The tool validates a call and answers with a structured receipt of
//! the fields it recorded; the compaction that folds the call carries those
//! fields on its summary row as structured data
//! ([`meerkat_core::CompactionHandover`]), and every later compaction
//! carries them on. The tool keeps no store of its own: the accepted call in
//! the session's transcript is the record until a compaction folds it.
//!
//! It lives beside the compactor because it is composed wherever a session
//! can be compacted, whether or not the session has a memory store. Its name
//! belongs to the memory family's vocabulary, so a tool selection that names
//! or denies that family's tools one by one names it there.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use async_trait::async_trait;
use meerkat_core::AgentToolDispatcher;
use meerkat_core::error::ToolError;
use meerkat_core::memory::MemorySearchScope;
use meerkat_core::types::{
    ContentBlock, ToolCallView, ToolDef, ToolProvenance, ToolResult, ToolSourceKind,
};
use meerkat_core::{
    COMPACTION_HANDOVER_TOOL_NAME, CompactionHandoverEdit, CompactionHandoverReceipt,
    MAX_HANDOVER_FIELD_BYTES, MAX_HANDOVER_FIELD_ENTRIES, MemoryOperation, ToolOperationTarget,
};
use serde_json::{Value, json};

const TOOL_NAME: &str = COMPACTION_HANDOVER_TOOL_NAME;

/// The JSON schema of a handover call.
fn input_schema() -> Value {
    let entries = |what: &str| {
        json!({
            "type": "array",
            "maxItems": MAX_HANDOVER_FIELD_ENTRIES,
            "items": {"type": "string", "minLength": 1},
            "description": what,
        })
    };
    json!({
        "type": "object",
        "properties": {
            "obligations": entries(
                "What you owe, to whom, and until when. Replaces the obligations you wrote before."
            ),
            "decisions": entries(
                "What was decided, and by whom. Replaces the decisions you wrote before."
            ),
            "ids": {
                "type": "array",
                "maxItems": MAX_HANDOVER_FIELD_ENTRIES,
                "items": {
                    "type": "object",
                    "properties": {
                        "label": {
                            "type": "string",
                            "minLength": 1,
                            "description": "What the id names, for example \"work item\"."
                        },
                        "id": {
                            "type": "string",
                            "minLength": 1,
                            "description": "The id, exactly as you were given it."
                        }
                    },
                    "required": ["label", "id"],
                    "additionalProperties": false
                },
                "description": "The ids you will need again: work items, schedules, records, \
                                files. Replaces the ids you wrote before."
            },
            "next_actions": entries(
                "What you do next, in order. Replaces the next actions you wrote before."
            )
        },
        "required": [],
        "additionalProperties": false
    })
}

/// Tool dispatcher that provides the `memory_handover` tool.
///
/// It is the owner of its plans: each carries the typed
/// [`meerkat_core::ToolOperationTarget::MemoryOperation`] write of the
/// session scope it was built for, and only a plan it resolved dispatches.
/// Governed work writes a handover only when its prepared authorization
/// carries exactly that write.
pub struct CompactionHandoverDispatcher {
    scope: MemorySearchScope,
    tool_defs: Arc<[Arc<ToolDef>]>,
    execution_authority_key: String,
}

static NEXT_HANDOVER_EXECUTION_AUTHORITY_ID: AtomicU64 = AtomicU64::new(1);

impl CompactionHandoverDispatcher {
    /// The names of the tools this dispatcher provides.
    pub fn tool_names() -> &'static [&'static str] {
        &[TOOL_NAME]
    }

    /// Create a handover dispatcher for the memory owner `scope` names.
    pub fn new(scope: MemorySearchScope) -> Self {
        let tool_def = Arc::new(ToolDef {
            audience: Default::default(),
            name: TOOL_NAME.into(),
            description: format!(
                "Write down what your next context must hold: what you owe (`obligations`), \
                 what was decided (`decisions`), the ids you will need again (`ids`), and what \
                 you do next (`next_actions`). When older turns are compacted away, the summary \
                 of them is written for you and can miss these; this handover is your own and \
                 is carried over exactly, as structured data, after every compaction. A call \
                 replaces the fields it names and keeps the others; pass an empty list to clear \
                 a field. Keep it current: write it when you take on or settle an obligation, \
                 when a decision is made, when you are given an id you will need again, and \
                 when your next action changes. Each field holds at most \
                 {MAX_HANDOVER_FIELD_ENTRIES} entries and {MAX_HANDOVER_FIELD_BYTES} bytes."
            ),
            input_schema: input_schema(),
            provenance: Some(ToolProvenance {
                kind: ToolSourceKind::Memory,
                source_id: "memory".into(),
                artifact: None,
            }),
        });

        Self {
            scope,
            tool_defs: Arc::from(vec![tool_def]),
            execution_authority_key: format!(
                "memory-handover:{}",
                NEXT_HANDOVER_EXECUTION_AUTHORITY_ID.fetch_add(1, Ordering::Relaxed)
            ),
        }
    }

    /// Create a dispatcher scoped to the canonical memory owner for a session.
    pub fn for_session(session_id: meerkat_core::types::SessionId) -> Self {
        Self::new(MemorySearchScope::for_session(session_id))
    }

    /// The typed operation this dispatcher runs: a write of exactly the
    /// scope it was built for.
    fn operation_target(&self) -> ToolOperationTarget {
        ToolOperationTarget::MemoryOperation {
            scope: self.scope.scope_ref(),
            operation: MemoryOperation::Write,
        }
    }
}

#[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
#[cfg_attr(not(target_arch = "wasm32"), async_trait)]
impl AgentToolDispatcher for CompactionHandoverDispatcher {
    fn tools(&self) -> Arc<[Arc<ToolDef>]> {
        Arc::clone(&self.tool_defs)
    }

    /// Its catalog is exactly its one tool, so a gateway that holds it stays
    /// exact and a session that can be compacted keeps its deferred tool
    /// catalog.
    fn tool_catalog_capabilities(&self) -> meerkat_core::ToolCatalogCapabilities {
        meerkat_core::ToolCatalogCapabilities {
            exact_catalog: true,
            may_require_catalog_control_plane: false,
        }
    }

    fn live_bridge_effect_kind(&self, tool_name: &str) -> meerkat_core::LiveBridgeEffectKind {
        if tool_name == TOOL_NAME {
            meerkat_core::LiveBridgeEffectKind::DurableMemoryMutation
        } else {
            meerkat_core::LiveBridgeEffectKind::ExternalIo
        }
    }

    /// The plan carries this owner's witness with the typed write of the
    /// scope it was built for.
    fn resolve_execution_plan(
        &self,
        call: ToolCallView<'_>,
        _dispatch_context: &meerkat_core::ToolDispatchContext,
        resolution_context: &meerkat_core::ToolExecutionResolutionContext,
    ) -> Result<meerkat_core::ResolvedToolExecutionPlan, meerkat_core::ToolExecutionResolutionError>
    {
        if call.name != TOOL_NAME {
            return Err(meerkat_core::ToolExecutionResolutionError::NotFound {
                tool_name: call.name.to_string(),
            });
        }
        let witness = meerkat_core::ToolExecutionOwnerWitness::new(
            self.execution_authority_key.clone(),
            call.name,
            self.execution_binding_fingerprint(call.name)?,
        )?
        .with_operation_target(self.operation_target());
        meerkat_core::ToolExecutionContract::default()
            .resolve_default(resolution_context.deadlines().clone())?
            .with_owner_witness(witness)
    }

    /// A resolved plan runs only when this owner resolved it for exactly the
    /// scope it was built for and its current binding.
    async fn dispatch_resolved_with_context(
        &self,
        call: ToolCallView<'_>,
        context: &meerkat_core::ToolDispatchContext,
        plan: &meerkat_core::ResolvedToolExecutionPlan,
    ) -> Result<meerkat_core::ops::ToolDispatchOutcome, ToolError> {
        if call.name != TOOL_NAME {
            return Err(ToolError::NotFound {
                name: call.name.into(),
            });
        }
        if plan.mode() != meerkat_core::ToolExecutionMode::Fast {
            return Err(ToolError::unavailable(
                call.name,
                meerkat_core::ToolUnavailableReason::ExecutionModeOwnerUnavailable,
            ));
        }
        let binding = self
            .execution_binding_fingerprint(call.name)
            .map_err(ToolError::from)?;
        let target = self.operation_target();
        let resolved_here = plan
            .owner_witness(&self.execution_authority_key)
            .is_some_and(|witness| {
                witness.owner_key() == call.name
                    && witness.binding_fingerprint() == &binding
                    && witness.operation_target() == Some(&target)
            });
        if !resolved_here {
            return Err(ToolError::unavailable(
                call.name,
                meerkat_core::ToolUnavailableReason::ExecutionOwnerChanged,
            ));
        }
        self.dispatch_with_context(call, context).await
    }

    /// For governed work, the handover is recorded only when the dispatch
    /// was authorized for exactly the write of the scope this dispatcher was
    /// built for. Ungoverned dispatch needs no authorization.
    async fn dispatch_with_context(
        &self,
        call: ToolCallView<'_>,
        context: &meerkat_core::ToolDispatchContext,
    ) -> Result<meerkat_core::ops::ToolDispatchOutcome, ToolError> {
        if call.name != TOOL_NAME {
            return Err(ToolError::NotFound {
                name: call.name.into(),
            });
        }
        context.require_authorized_operation_target(call, || Ok(self.operation_target()))?;
        self.dispatch(call).await
    }

    async fn dispatch(
        &self,
        call: ToolCallView<'_>,
    ) -> Result<meerkat_core::ops::ToolDispatchOutcome, ToolError> {
        if call.name != TOOL_NAME {
            return Err(ToolError::NotFound {
                name: call.name.into(),
            });
        }
        let invalid = |reason: String| ToolError::InvalidArguments {
            name: TOOL_NAME.into(),
            reason,
        };
        let recorded: CompactionHandoverEdit =
            serde_json::from_str(call.args.get()).map_err(|error| invalid(error.to_string()))?;
        recorded
            .validate()
            .map_err(|error| invalid(error.to_string()))?;
        // The receipt is the typed record of the call: the compaction that
        // folds it reads these fields, as validated here, and nothing else.
        let block =
            ContentBlock::structured(&CompactionHandoverReceipt { recorded }).map_err(|error| {
                ToolError::ExecutionFailedWithData {
                    message: format!("failed to encode the handover receipt: {error}"),
                    data: json!({ "code": "handover_receipt_encoding" }),
                }
            })?;
        Ok(meerkat_core::ops::ToolDispatchOutcome::from(
            ToolResult::with_blocks(call.id.to_string(), vec![block], false),
        ))
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use meerkat_core::types::SessionId;
    use serde_json::value::RawValue;

    async fn dispatch(args: Value) -> Result<meerkat_core::ops::ToolDispatchOutcome, ToolError> {
        let dispatcher = CompactionHandoverDispatcher::for_session(SessionId::new());
        let raw = RawValue::from_string(args.to_string()).unwrap();
        dispatcher
            .dispatch(ToolCallView {
                id: "call-1",
                name: TOOL_NAME,
                args: &raw,
            })
            .await
    }

    #[test]
    fn tool_names_match_the_tool_definitions() {
        let dispatcher = CompactionHandoverDispatcher::for_session(SessionId::new());
        let defined: Vec<String> = dispatcher
            .tools()
            .iter()
            .map(|tool| tool.name.to_string())
            .collect();
        assert_eq!(defined, CompactionHandoverDispatcher::tool_names());
        let schema = &dispatcher.tools()[0].input_schema;
        assert_eq!(schema["type"], "object");
        for field in ["obligations", "decisions", "ids", "next_actions"] {
            assert!(schema["properties"][field].is_object(), "{field}");
        }
        assert_eq!(schema["required"], json!([]));
    }

    /// The dispatcher's catalog is exactly its one tool, and it says so. A
    /// gateway is exact only while every dispatcher it holds is, and a
    /// session whose tools are not an exact catalog has no deferred tool
    /// catalog (no `tool_catalog_search`, no `tool_catalog_load`). The
    /// handover tool is composed into every session that can be compacted,
    /// so it must not take the catalog from one.
    #[test]
    fn the_handover_dispatcher_keeps_a_gateway_that_holds_it_exact() {
        let dispatcher = CompactionHandoverDispatcher::for_session(SessionId::new());
        let capabilities = dispatcher.tool_catalog_capabilities();
        assert!(
            capabilities.exact_catalog,
            "the dispatcher's catalog is its one tool"
        );
        assert!(!capabilities.may_require_catalog_control_plane);
        let catalog = dispatcher.tool_catalog();
        assert_eq!(
            catalog
                .iter()
                .map(|entry| entry.tool.name.to_string())
                .collect::<Vec<_>>(),
            CompactionHandoverDispatcher::tool_names()
        );

        let gateway = meerkat_core::ToolGatewayBuilder::new()
            .add_dispatcher(Arc::new(dispatcher))
            .build()
            .unwrap();
        assert!(
            gateway.tool_catalog_capabilities().exact_catalog,
            "a gateway that holds only exact dispatchers and the handover tool is exact"
        );
    }

    #[tokio::test]
    async fn an_accepted_call_answers_the_fields_it_recorded_as_structured_data() {
        let outcome = dispatch(json!({
            "obligations": ["Answer the release owner."],
            "ids": [{"label": "work item", "id": "work_1"}],
        }))
        .await
        .unwrap();
        assert!(!outcome.result.is_error);
        let receipt: CompactionHandoverReceipt = outcome
            .result
            .content
            .iter()
            .find_map(ContentBlock::structured_data)
            .map(|data| serde_json::from_str(data.get()).unwrap())
            .expect("the receipt is structured data");
        assert_eq!(
            receipt.recorded.named_fields(),
            ["obligations", "ids"],
            "the receipt holds the named fields and no other"
        );
        assert_eq!(
            receipt.recorded.obligations,
            Some(vec!["Answer the release owner.".to_string()])
        );
    }

    #[tokio::test]
    async fn a_call_that_names_no_field_or_an_unknown_one_or_too_much_is_refused() {
        let too_many: Vec<String> = (0..=MAX_HANDOVER_FIELD_ENTRIES)
            .map(|entry| format!("entry {entry}"))
            .collect();
        for args in [
            json!({}),
            json!({"obligation": ["a field of another name"]}),
            json!({"decisions": [""]}),
            json!({"next_actions": too_many}),
            json!({"obligations": ["x".repeat(MAX_HANDOVER_FIELD_BYTES + 1)]}),
            json!({"ids": [{"label": "work item"}]}),
            // An id is a label and an id: the tool takes no other member of
            // one, though a stored handover may hold one a later version
            // wrote.
            json!({"ids": [{"label": "work item", "id": "work_1", "url": "https://example.test"}]}),
        ] {
            let refused = dispatch(args.clone()).await;
            assert!(
                matches!(refused, Err(ToolError::InvalidArguments { .. })),
                "{args}: {refused:?}"
            );
        }
    }
}
