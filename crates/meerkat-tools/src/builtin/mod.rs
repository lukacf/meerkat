//! Built-in tools for Meerkat
//!
//! This module provides the [`BuiltinTool`] trait for implementing built-in tools,
//! along with the [`BuiltinToolEntry`] wrapper for tracking enabled state.
//!
//! ## Task Management Types
//!
//! The [`types`] module provides core types for task management:
//! - [`types::Task`] - A task in the system
//! - [`types::TaskId`] - UUID-based task identifier
//! - [`types::TaskStatus`] - Task lifecycle states
//! - [`types::TaskPriority`] - Task priority levels
//!
//! The [`store`] module provides the [`store::TaskStore`] trait for task persistence.
//! The [`memory_store`] module provides [`MemoryTaskStore`] for testing.
//! The [`file_store`] module provides [`FileTaskStore`] for persistent storage.

/// Tool names of the shell family. Available on every target (the family
/// itself is native-only) so a tool name a deny list declares means the same
/// thing everywhere; [`shell::ShellToolSet::tool_names`] returns it and its
/// drift test pins it to the tool definitions.
pub const SHELL_TOOL_NAMES: &[&str] = &[
    "shell",
    "shell_job_status",
    "shell_jobs",
    "shell_job_cancel",
    "monitor_start",
];

/// Tool names of the comms family (`meerkat_comms::comms_tool_defs`, as
/// [`CommsToolSurface`] composes it), available whatever the compiled
/// features; pinned by a drift test where the family is compiled.
pub const COMMS_TOOL_NAMES: &[&str] = &[
    "send_message",
    "reply_to_peer",
    "send_request",
    "send_response",
    "peers",
    "acknowledge_arrival",
    "send_status",
];

/// Tool names of the builtin utilities on every target: `datetime`, the
/// native-only `apply_patch` and `view_image`, the blob file tools, and
/// `no_action`, which ends the agent's turn with a typed declaration.
pub const UTILITY_TOOL_NAMES: &[&str] = &[
    "datetime",
    "apply_patch",
    "view_image",
    "blob_save_file",
    "blob_load_file",
    "blob_inspect",
    "no_action",
];

/// Short display text for a native task or utility tool, if known.
/// This is static definition metadata, not an indication that a session
/// offers the tool or that a caller may use it.
#[must_use]
pub fn task_or_utility_description(name: &str) -> Option<&'static str> {
    Some(match name {
        "task_list" => tasks::TaskListTool::SUMMARY,
        "task_get" => tasks::TaskGetTool::SUMMARY,
        "task_create" => tasks::TaskCreateTool::SUMMARY,
        "task_update" => tasks::TaskUpdateTool::SUMMARY,
        "datetime" => utility::DateTimeTool::SUMMARY,
        meerkat_core::NO_ACTION_TOOL_NAME => utility::NoActionTool::SUMMARY,
        #[cfg(not(target_arch = "wasm32"))]
        "apply_patch" => utility::ApplyPatchTool::SUMMARY,
        #[cfg(not(target_arch = "wasm32"))]
        "view_image" => utility::ViewImageTool::SUMMARY,
        #[cfg(not(target_arch = "wasm32"))]
        "blob_save_file" => utility::BlobSaveFileTool::SUMMARY,
        #[cfg(not(target_arch = "wasm32"))]
        "blob_load_file" => utility::BlobLoadFileTool::SUMMARY,
        #[cfg(not(target_arch = "wasm32"))]
        "blob_inspect" => utility::BlobInspectTool::SUMMARY,
        _ => return None,
    })
}

/// Tool names of the skills family, available whatever the compiled
/// features.
pub const SKILL_TOOL_NAMES: &[&str] = &[
    "browse_skills",
    "load_skill",
    "skill_list_resources",
    "skill_read_resource",
    "skill_invoke_function",
];

/// Tool names of the web search family.
pub const WEB_SEARCH_TOOL_NAMES: &[&str] = &["web_search"];

/// Tool names of the model-switch family.
pub const BRAIN_SWAP_TOOL_NAMES: &[&str] = &[brain_swap::BRAIN_SWAP_TOOL_NAME];

#[cfg(feature = "comms")]
pub mod comms;
// Staging-only, so it is wasm-safe by construction; the surfaces that cannot
// realize a handoff simply never register it.
pub mod brain_swap;
pub mod composite;
pub mod config;
#[cfg(not(target_arch = "wasm32"))]
pub mod file_store;
pub mod image_generation;
pub mod memory_store;
#[cfg(not(target_arch = "wasm32"))]
pub mod project;
#[cfg(not(target_arch = "wasm32"))]
pub mod shell;
#[cfg(feature = "skills")]
pub mod skills;
#[cfg(all(feature = "sqlite", not(target_arch = "wasm32")))]
pub mod sqlite_store;
pub mod store;
pub mod tasks;
pub mod types;
pub mod utility;
#[cfg(not(target_arch = "wasm32"))]
pub mod web_search;

// Re-export core types for convenience
#[cfg(feature = "comms")]
pub use comms::{CommsToolSurface, RuntimeArrivalAcknowledger};
pub use composite::{CompositeDispatcher, CompositeDispatcherError};
pub use config::{
    BuiltinToolConfig, EnforcedToolPolicy, ResolvedToolPolicy, ToolMode, ToolPolicyLayer,
};
#[cfg(not(target_arch = "wasm32"))]
pub use file_store::FileTaskStore;
pub use memory_store::MemoryTaskStore;
#[cfg(not(target_arch = "wasm32"))]
pub use project::{ensure_rkat_dir, ensure_rkat_dir_async, find_project_root};
#[cfg(all(feature = "sqlite", not(target_arch = "wasm32")))]
pub use sqlite_store::{SqliteTaskStore, TOOLS_TASKS_DOMAIN};
pub use store::TaskStore;

use async_trait::async_trait;
use meerkat_core::ops::AsyncOpRef;
use meerkat_core::types::ContentBlock;
use meerkat_core::{ToolCallView, ToolDef};
use serde_json::Value;
use std::sync::Arc;

/// Output type for builtin tools, supporting text and multimodal content.
#[derive(Debug, Clone)]
pub enum ToolOutput {
    /// JSON value (existing behavior). Serialized to text for ToolResult.
    Json(serde_json::Value),
    /// JSON value plus session effects to apply at the canonical turn owner.
    JsonWithEffects {
        value: serde_json::Value,
        session_effects: Vec<meerkat_core::ops::SessionEffect>,
    },
    /// Multimodal content blocks (e.g., images from view_image).
    Blocks(Vec<ContentBlock>),
    /// A typed JSON value for Rust callers ([`ToolOutput::into_json`]) that the
    /// model and transcript see as the compact `text` rendering instead of the
    /// serialized JSON. Use it when the JSON envelope would cost the model
    /// more tokens than the information it carries (shell results).
    JsonRenderedAsText {
        value: serde_json::Value,
        text: String,
    },
}

impl ToolOutput {
    /// Try to extract the inner JSON value.
    ///
    /// Returns `None` if this is a `Blocks` variant.
    pub fn into_json(self) -> Option<serde_json::Value> {
        match self {
            Self::Json(v)
            | Self::JsonWithEffects { value: v, .. }
            | Self::JsonRenderedAsText { value: v, .. } => Some(v),
            Self::Blocks(_) => None,
        }
    }
}

/// Trait for implementing built-in tools
///
/// Built-in tools are tools that are bundled with the Meerkat agent harness
/// rather than being provided by external MCP servers.
#[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
#[cfg_attr(not(target_arch = "wasm32"), async_trait)]
pub trait BuiltinTool: Send + Sync {
    /// Returns the unique name of this tool
    fn name(&self) -> &'static str;

    /// Returns the tool definition for the LLM.
    ///
    /// The definition must not change while the tool stays registered: the
    /// composite that lists the tool builds it once for a registration and
    /// lists that one from then on. A tool whose definition reads anything
    /// that can change while it is registered must be left out of the
    /// composite's kept definitions by name, as the image generation tool
    /// is, so that it is built at every listing.
    fn def(&self) -> ToolDef;

    /// Returns whether this tool is enabled by default
    fn default_enabled(&self) -> bool;

    /// Declared world-mutation semantics for this built-in.
    ///
    /// The default is [`meerkat_core::ToolMutationClass::Unknown`], so a new
    /// built-in is never silently admitted by a read-only launch. Only tools
    /// that provably cannot change state outside the session transcript
    /// declare [`meerkat_core::ToolMutationClass::ReadOnly`].
    fn mutation_class(&self) -> meerkat_core::ToolMutationClass {
        meerkat_core::ToolMutationClass::Unknown
    }

    /// Internal execution declaration for this built-in tool.
    ///
    /// Provider-facing [`ToolDef`] remains unchanged; the composite attaches
    /// this declaration only to its internal catalog entry.
    fn execution_contract(&self) -> meerkat_core::ToolExecutionContract {
        meerkat_core::ToolExecutionContract::default()
    }

    /// Resolve a call-specific execution plan before invoking the tool.
    ///
    /// Static tools inherit the declared default. Hybrid built-ins may inspect
    /// typed arguments here, but the selected mode must remain within
    /// [`Self::execution_contract`].
    fn resolve_execution_plan(
        &self,
        _call: ToolCallView<'_>,
        resolution_context: &meerkat_core::ToolExecutionResolutionContext,
    ) -> Result<meerkat_core::ResolvedToolExecutionPlan, meerkat_core::ToolExecutionResolutionError>
    {
        self.execution_contract()
            .resolve_default(resolution_context.deadlines().clone())
            .map_err(Into::into)
    }

    /// Execute the tool with the given arguments
    ///
    /// # Arguments
    /// * `args` - JSON value containing the tool arguments
    ///
    /// # Returns
    /// * `Ok(ToolOutput)` - The tool's result (JSON or multimodal blocks)
    /// * `Err(BuiltinToolError)` - If execution failed
    async fn call(&self, args: Value) -> Result<ToolOutput, BuiltinToolError>;

    /// Execute with the exact admitted call identity and turn context.
    ///
    /// Detached built-ins use this seam for stable tool-call idempotency.
    /// Ordinary built-ins inherit the context-free implementation.
    async fn call_with_context(
        &self,
        _call: ToolCallView<'_>,
        args: Value,
        _context: &meerkat_core::ToolDispatchContext,
    ) -> Result<ToolOutput, BuiltinToolError> {
        self.call(args).await
    }

    /// Whether this tool carries operation review to its physical entry: its
    /// `call_with_context` calls `context.enter_reviewed_effect` exactly once,
    /// after its own argument and preparation work, immediately before the
    /// effect, and maps a refusal to [`BuiltinToolError::EntryRefused`]. The
    /// default is fail-closed: a required review settles as local unavailable
    /// feedback.
    fn review_entry_support(&self) -> meerkat_core::approval::review::ReviewEntrySupport {
        meerkat_core::approval::review::ReviewEntrySupport::Unsupported
    }

    /// The typed builtin operation this tool implementation declares, if
    /// any. Its registration owner (the composite dispatcher) states it as
    /// the call's [`meerkat_core::ToolOperationTarget::BuiltinOperation`]
    /// and revalidates it at dispatch. The default declares none: the tool's
    /// plans carry no target, whatever the tool is named.
    fn builtin_operation(&self) -> Option<meerkat_core::BuiltinToolOperation> {
        None
    }

    /// Async operation IDs started by this tool call, if any.
    ///
    /// Default is none. Tools that start background or delegated work should
    /// override this so the turn machine can own the exact `WaitingForOps`
    /// wait-set for the current turn.
    ///
    /// Returns typed [`AsyncOpRef`] values with explicit wait policies:
    /// - `AsyncOpRef::barrier(id)` — blocks the turn boundary until resolved
    /// - `AsyncOpRef::detached(id)` — runs independently, does not block
    fn async_ops_for_output(&self, _output: &ToolOutput) -> Vec<AsyncOpRef> {
        Vec::new()
    }

    /// The declaration that the agent takes no action, when this call's
    /// output states one.
    ///
    /// Default is none: only the declaring tool states a declaration. Its
    /// registration owner (the composite dispatcher) attaches it to the
    /// dispatch's outcome
    /// ([`meerkat_core::ToolDispatchOutcome::with_no_action_declaration`]),
    /// and the turn's owner records it or answers the call with a typed
    /// refusal.
    fn no_action_declaration_for_output(
        &self,
        _output: &ToolOutput,
    ) -> Option<meerkat_core::KnownNoActionReason> {
        None
    }
}

/// The single native entry step of a built-in leaf, spent once immediately
/// before the tool's first effect (after its own argument and preparation
/// work). It owns a [`meerkat_core::ReviewedEntryTicket`], so it can move into
/// a worker. Context-free calls carry none and enter trivially.
pub(crate) struct LeafEntry(LeafEntryKind);

enum LeafEntryKind {
    /// Not yet entered, or a context-free call.
    Open,
    Ticket(meerkat_core::ReviewedEntryTicket),
    /// Entered: custody of the effect is held until this entry is dropped,
    /// so the review `Used` projection follows the effect, not the dispatch.
    /// Held only for its drop, never read.
    Entered(#[allow(dead_code)] meerkat_core::ReviewedEntryCustody),
    /// Test-only refusal standing in for a refused native entry.
    #[cfg(test)]
    Refuse(meerkat_core::ToolError),
}

impl LeafEntry {
    pub(crate) fn none() -> Self {
        Self(LeafEntryKind::Open)
    }

    /// Bind the entry to the exact binding-owned call of this dispatch.
    pub(crate) fn for_call(
        context: &meerkat_core::ToolDispatchContext,
        call: ToolCallView<'_>,
    ) -> Result<Self, BuiltinToolError> {
        context
            .reviewed_entry_ticket(call, None)
            .map(|ticket| Self(LeafEntryKind::Ticket(ticket)))
            .map_err(|error| BuiltinToolError::EntryRefused(Box::new(error)))
    }

    #[cfg(test)]
    pub(crate) fn refusing(error: meerkat_core::ToolError) -> Self {
        Self(LeafEntryKind::Refuse(error))
    }

    /// Enter before the first effect. Later calls for the same invocation are
    /// no-ops: the effect has already begun under this single entry. Keep
    /// the entry alive for the effect body; it holds the effect custody.
    pub(crate) fn enter(&mut self) -> Result<(), BuiltinToolError> {
        match std::mem::replace(&mut self.0, LeafEntryKind::Open) {
            LeafEntryKind::Open => Ok(()),
            entered @ LeafEntryKind::Entered(_) => {
                self.0 = entered;
                Ok(())
            }
            LeafEntryKind::Ticket(ticket) => {
                let custody = ticket
                    .enter()
                    .map_err(|error| BuiltinToolError::EntryRefused(Box::new(error)))?;
                self.0 = LeafEntryKind::Entered(custody);
                Ok(())
            }
            #[cfg(test)]
            LeafEntryKind::Refuse(error) => {
                self.0 = LeafEntryKind::Refuse(error.clone());
                Err(BuiltinToolError::EntryRefused(Box::new(error)))
            }
        }
    }
}

/// A registry entry for a built-in tool with its enabled state
#[derive(Clone)]
pub struct BuiltinToolEntry {
    /// The tool implementation
    pub tool: Arc<dyn BuiltinTool>,
    /// Whether the tool is currently enabled
    pub enabled: bool,
}

impl BuiltinToolEntry {
    /// Create a new entry with the tool's default enabled state
    pub fn new(tool: Arc<dyn BuiltinTool>) -> Self {
        let enabled = tool.default_enabled();
        Self { tool, enabled }
    }

    /// Create a new entry with a specific enabled state
    pub fn with_enabled(tool: Arc<dyn BuiltinTool>, enabled: bool) -> Self {
        Self { tool, enabled }
    }
}

/// Errors that can occur during built-in tool execution
#[derive(Debug, thiserror::Error)]
pub enum BuiltinToolError {
    /// Invalid arguments were provided to the tool
    #[error("Invalid arguments: {0}")]
    InvalidArgs(String),

    /// The tool execution failed
    #[error("Execution failed: {0}")]
    ExecutionFailed(String),

    /// Required operation observation could not be recorded.
    #[error("operation observation unavailable")]
    OperationObservationUnavailable,
    #[error("operation authorization unavailable")]
    OperationAuthorizationUnavailable,
    /// The tool's own governed operation was refused by its authorization
    /// owner. Kept typed so the dispatcher reports an ordinary refusal result.
    #[error("{refusal}")]
    OperationRefused {
        refusal: meerkat_core::authorization::OperationRefused,
    },

    /// An async task error occurred
    #[error("Task error: {0}")]
    TaskError(String),

    /// The native entry step immediately before the tool's effect refused it
    /// (current authorization or required operation review). The typed tool
    /// error is carried unchanged; the effect did not run.
    #[error(transparent)]
    EntryRefused(Box<meerkat_core::ToolError>),

    /// Mechanical requirements refused this launch before target code entered.
    #[error("{refusal}")]
    ConfinementRefused {
        refusal: meerkat_core::confinement::ConfinementRefusal,
    },
}

impl From<meerkat_core::confinement::ConfinementRefusal> for BuiltinToolError {
    fn from(refusal: meerkat_core::confinement::ConfinementRefusal) -> Self {
        Self::ConfinementRefused { refusal }
    }
}

impl BuiltinToolError {
    /// Create an InvalidArgs error from a message
    pub fn invalid_args(msg: impl Into<String>) -> Self {
        Self::InvalidArgs(msg.into())
    }

    /// Create an ExecutionFailed error from a message
    pub fn execution_failed(msg: impl Into<String>) -> Self {
        Self::ExecutionFailed(msg.into())
    }

    /// Create a TaskError from a message
    pub fn task_error(msg: impl Into<String>) -> Self {
        Self::TaskError(msg.into())
    }
}
