//! Composite dispatcher that combines multiple dispatchers into one.

#[cfg(not(target_arch = "wasm32"))]
use crate::builtin::shell::{DurableShellJobRuntime, JobManager, ShellConfig, ShellSecretSlots};
#[cfg(feature = "skills")]
use crate::builtin::skills::SkillToolSet;
use crate::builtin::store::TaskStore;
#[cfg(not(target_arch = "wasm32"))]
use crate::builtin::utility::protected_paths::ProtectedPaths;
use crate::builtin::{BuiltinTool, BuiltinToolConfig, BuiltinToolError, ToolOutput};
use async_trait::async_trait;
use meerkat_core::AgentToolDispatcher;
#[cfg(not(target_arch = "wasm32"))]
use meerkat_core::BlobStore;
use meerkat_core::ExternalToolUpdate;
#[cfg(not(target_arch = "wasm32"))]
use meerkat_core::ToolCategoryOverride;
use meerkat_core::ToolDispatchContext;
use meerkat_core::agent::{BindOutcome, DispatcherCapabilities, OpsLifecycleBindError};
use meerkat_core::error::ToolError;
use meerkat_core::ops::ToolDispatchOutcome;
use meerkat_core::ops_lifecycle::OpsLifecycleRegistry;
use meerkat_core::types::{ContentBlock, SessionId, ToolCallView, ToolDef, ToolResult};
use meerkat_core::{ToolCatalogCapabilities, ToolCatalogEntry};
use serde_json::Value;
use std::collections::HashSet;
#[cfg(not(target_arch = "wasm32"))]
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

/// Process-local identities of composite dispatchers as the registration
/// owners of their builtins.
static NEXT_BUILTIN_EXECUTION_AUTHORITY_ID: AtomicU64 = AtomicU64::new(1);

/// Error returned by the composite dispatcher.
#[derive(Debug, thiserror::Error)]
pub enum CompositeDispatcherError {
    #[error("Builtin tool error: {0}")]
    Builtin(#[from] BuiltinToolError),
    #[error("Tool collision: name '{0}' is already registered")]
    Collision(String),
    #[error("IO error: {0}")]
    Io(#[from] std::io::Error),
    #[error("Tool initialization failed for '{name}': {message}")]
    ToolInitFailed { name: String, message: String },
    /// Earlier-incarnation shell tool processes of the session could not be
    /// proven stopped; see the error for the operator action.
    #[cfg(not(target_arch = "wasm32"))]
    #[error("shell process custody: {0}")]
    ProcessCustody(#[from] crate::builtin::shell::ProcessCustodyError),
}

/// Convert a `ToolOutput::Json` success into typed tool-result content.
///
/// A bare JSON string is text content and is carried verbatim as a `Text`
/// block; every other JSON shape is preserved as a typed
/// [`ContentBlock::Structured`] payload — structured success is never
/// collapsed into serialized text. A serialization fault is propagated as a
/// typed [`ToolError`] rather than being laundered into silently-empty
/// successful output.
fn json_output_blocks(name: &str, value: &Value) -> Result<Vec<ContentBlock>, ToolError> {
    match value {
        Value::String(s) => Ok(ContentBlock::text_vec(s.clone())),
        _ => ContentBlock::structured(value)
            .map(|block| vec![block])
            .map_err(|err| ToolError::ExecutionFailed {
                message: format!("failed to serialize JSON tool output for '{name}': {err}"),
            }),
    }
}

#[cfg(not(target_arch = "wasm32"))]
struct ImageGenerationToolBinding {
    runtime: crate::builtin::image_generation::ImageGenerationToolRuntime,
    visibility: ToolCategoryOverride,
}

#[cfg(not(target_arch = "wasm32"))]
struct BrainSwapToolBinding {
    staging:
        Arc<meerkat_core::session::model_routing_handoff_staging::ModelRoutingHandoffStagingSlot>,
    models: Vec<String>,
}

#[cfg(not(target_arch = "wasm32"))]
struct WebSearchToolBinding {
    executor: Arc<dyn meerkat_llm_core::WebSearchExecutor>,
    visibility: ToolCategoryOverride,
}

#[cfg(not(target_arch = "wasm32"))]
struct BlobToolBinding {
    blob_store: Arc<dyn BlobStore>,
}

#[cfg(not(target_arch = "wasm32"))]
const IMAGE_GENERATION_TOOL_NAMES: &[&str] = crate::builtin::image_generation::TOOL_NAMES;
#[cfg(not(target_arch = "wasm32"))]
const BRAIN_SWAP_TOOL_NAMES: &[&str] = crate::builtin::BRAIN_SWAP_TOOL_NAMES;
#[cfg(not(target_arch = "wasm32"))]
const WEB_SEARCH_TOOL_NAMES: &[&str] = crate::builtin::WEB_SEARCH_TOOL_NAMES;
#[cfg(not(target_arch = "wasm32"))]
const BLOB_FILE_TOOL_NAMES: &[&str] = &["blob_save_file", "blob_load_file", "blob_inspect"];

/// A composite dispatcher that combines multiple sources of tools.
pub struct CompositeDispatcher {
    builtin_tools: Vec<Arc<dyn BuiltinTool>>,
    #[cfg(feature = "skills")]
    skill_tools: Option<SkillToolSet>,
    external: Option<Arc<dyn AgentToolDispatcher>>,
    #[cfg_attr(target_arch = "wasm32", allow(dead_code))]
    builtin_config: BuiltinToolConfig,
    #[allow(dead_code)]
    task_store: Arc<dyn TaskStore>,
    #[cfg(not(target_arch = "wasm32"))]
    project_root: Option<PathBuf>,
    #[cfg(not(target_arch = "wasm32"))]
    shell_config: Option<ShellConfig>,
    #[allow(dead_code)]
    session_id: Option<String>,
    #[cfg(not(target_arch = "wasm32"))]
    #[allow(dead_code)]
    job_manager: Option<Arc<JobManager>>,
    #[cfg(not(target_arch = "wasm32"))]
    durable_shell_runtime: Option<DurableShellJobRuntime>,
    #[cfg(not(target_arch = "wasm32"))]
    image_generation_runtime: Option<ImageGenerationToolBinding>,
    #[cfg(not(target_arch = "wasm32"))]
    brain_swap_runtime: Option<BrainSwapToolBinding>,
    #[cfg(not(target_arch = "wasm32"))]
    web_search_runtime: Option<WebSearchToolBinding>,
    #[cfg(not(target_arch = "wasm32"))]
    blob_tools: Option<BlobToolBinding>,
    /// The paths this composite's file tools never write or read: the
    /// engine's own directory under the project root, always, and what the
    /// host declared with [`Self::protect_host_paths`].
    #[cfg(not(target_arch = "wasm32"))]
    protected_paths: ProtectedPaths,
    allowed_tools: HashSet<String>,
    /// This composite's process-local identity as the registration owner of
    /// its builtins: the key of the owner witness it attaches to the plan of
    /// a builtin that declares a typed operation.
    execution_authority_id: u64,
    /// Generation of this composite's builtin registrations, advanced by
    /// every registration change, including a replacement with identical
    /// name, schema and contract. A builtin operation's plan runs only on
    /// the exact registration that resolved it. Invariant: any change to
    /// which owner wins a tool name must advance this generation.
    builtin_registration_epoch: u64,
    /// The definitions built for the tools this composite lists, kept for
    /// one registration generation ([`KeptDefinitions`]).
    kept_definitions: std::sync::Mutex<KeptDefinitions>,
}

/// The definitions a composite has built for the tools it lists.
///
/// A local tool's definition is read from the tool as it was registered:
/// its name, its documentation and its argument schema, and for the model
/// switch the model list and for the shell the job manager's bindings it
/// was built with. None of that changes while the tool stays registered,
/// so the definition is built at the first listing after a registration
/// and listed from then on.
///
/// A tool is registered, replaced or removed only through a method that
/// advances the composite's registration generation. The first listing
/// after one finds another generation here and drops everything kept, so
/// no definition built for an earlier registration is listed after it. The
/// definitions go with the composite.
#[derive(Default)]
struct KeptDefinitions {
    /// The registration generation the kept definitions were built in.
    generation: u64,
    /// By tool name: the definition of the local tool that owns the name.
    by_name: std::collections::HashMap<&'static str, Arc<ToolDef>>,
}

impl CompositeDispatcher {
    /// The definition a listing shows for the local tool `tool`, where
    /// `owner` is the local tool that owns its name
    /// ([`Self::local_tool_owner`]).
    ///
    /// The owner's definition is built once in a registration generation.
    /// Two definitions are built at every listing, as before: the image
    /// tool's, whose description states what the host's planner documents
    /// at the moment it is listed, and that of a tool that is listed under
    /// a name another tool owns, which no constructor or registration
    /// produces.
    fn listed_definition(&self, tool: &dyn BuiltinTool, owner: &dyn BuiltinTool) -> Arc<ToolDef> {
        let name = tool.name();
        #[cfg(not(target_arch = "wasm32"))]
        if IMAGE_GENERATION_TOOL_NAMES.contains(&name) {
            return Arc::new(tool.def());
        }
        if !std::ptr::addr_eq(tool, owner) {
            return Arc::new(tool.def());
        }
        let mut kept = self
            .kept_definitions
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if kept.generation != self.builtin_registration_epoch {
            kept.by_name.clear();
            kept.generation = self.builtin_registration_epoch;
        }
        Arc::clone(
            kept.by_name
                .entry(name)
                .or_insert_with(|| Arc::new(tool.def())),
        )
    }

    fn next_execution_authority_id() -> u64 {
        NEXT_BUILTIN_EXECUTION_AUTHORITY_ID.fetch_add(1, Ordering::Relaxed)
    }

    /// The key of the owner witness this composite attaches to the plans of
    /// its builtin operations.
    fn builtin_authority_key(&self) -> String {
        format!("builtin-tools:{}", self.execution_authority_id)
    }

    /// The live binding of the builtin `tool_name` as this composite's
    /// current registration owns it: its catalog binding, this composite's
    /// identity and its current registration generation.
    fn builtin_registration_fingerprint(
        &self,
        tool_name: &str,
    ) -> Result<
        meerkat_core::EphemeralToolBindingFingerprint,
        meerkat_core::ToolExecutionResolutionError,
    > {
        Ok(self
            .execution_binding_fingerprint(tool_name)?
            .with_live_authority(
                self.execution_authority_id as usize,
                self.builtin_registration_epoch,
            ))
    }

    /// The plan was resolved by this composite's current registration for
    /// exactly this call's builtin `operation`.
    fn builtin_operation_witness_matches(
        &self,
        call: ToolCallView<'_>,
        plan: &meerkat_core::ResolvedToolExecutionPlan,
        operation: meerkat_core::BuiltinToolOperation,
    ) -> bool {
        let Ok(live) = self.builtin_registration_fingerprint(call.name) else {
            return false;
        };
        plan.owner_witness(&self.builtin_authority_key())
            .is_some_and(|witness| {
                witness.owner_key() == call.name
                    && witness.binding_fingerprint() == &live
                    && witness.operation_target()
                        == Some(&meerkat_core::ToolOperationTarget::BuiltinOperation { operation })
            })
    }

    /// Remove the concrete projection of one optional builtin family before a
    /// new registration becomes its canonical owner.
    #[cfg(not(target_arch = "wasm32"))]
    fn remove_optional_builtin_family(&mut self, names: &[&str]) {
        self.builtin_tools
            .retain(|tool| !names.contains(&tool.name()));
        for name in names {
            self.allowed_tools.remove(*name);
        }
        // Every optional registration replaces its family through here: no
        // plan resolved by an earlier registration runs on a later one.
        self.builtin_registration_epoch += 1;
    }

    /// Keep optional builtins in the factory's canonical blob -> web -> image
    /// order, independent of registration or lifecycle-rebind order.
    #[cfg(not(target_arch = "wasm32"))]
    fn normalize_optional_builtin_order(&mut self) {
        self.builtin_tools.sort_by_key(|tool| {
            let name = tool.name();
            if BLOB_FILE_TOOL_NAMES.contains(&name) {
                1
            } else if WEB_SEARCH_TOOL_NAMES.contains(&name) {
                2
            } else if IMAGE_GENERATION_TOOL_NAMES.contains(&name) {
                3
            } else if BRAIN_SWAP_TOOL_NAMES.contains(&name) {
                4
            } else {
                0
            }
        });
    }

    /// Create a new composite dispatcher with builtin tools.
    ///
    /// view_image is always registered; visibility for non-image models is
    /// controlled at the factory level via `ToolScope` external filters.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn new(
        task_store: Arc<dyn TaskStore>,
        config: &BuiltinToolConfig,
        project_root: Option<PathBuf>,
        shell_config: Option<ShellConfig>,
        external: Option<Arc<dyn AgentToolDispatcher>>,
        session_id: Option<String>,
    ) -> Result<Self, CompositeDispatcherError> {
        Self::new_with_ops_lifecycle(
            task_store,
            config,
            project_root,
            shell_config,
            external,
            session_id,
            None,
        )
    }

    /// Create a new composite dispatcher with an optional session-canonical ops registry.
    #[cfg(not(target_arch = "wasm32"))]
    #[allow(clippy::too_many_arguments)]
    pub fn new_with_ops_lifecycle(
        task_store: Arc<dyn TaskStore>,
        config: &BuiltinToolConfig,
        project_root: Option<PathBuf>,
        shell_config: Option<ShellConfig>,
        external: Option<Arc<dyn AgentToolDispatcher>>,
        session_id: Option<String>,
        ops_lifecycle: Option<Arc<dyn OpsLifecycleRegistry>>,
    ) -> Result<Self, CompositeDispatcherError> {
        Self::new_with_ops_lifecycle_and_durable_shell(
            task_store,
            config,
            project_root,
            shell_config,
            external,
            session_id,
            ops_lifecycle,
            None,
        )
    }

    /// Create a composite with session-canonical operation and detached-job authority.
    ///
    /// `project_root` roots the file tools; the shell runs in
    /// `shell_config.project_root`. Pass one root for both (or leave
    /// `project_root` unset, which takes the shell's): an explicit root that
    /// differs from the shell's is not refused, and a relative path then names
    /// one file for the file tools and another for a shell command.
    #[cfg(not(target_arch = "wasm32"))]
    #[allow(clippy::too_many_arguments)]
    pub fn new_with_ops_lifecycle_and_durable_shell(
        task_store: Arc<dyn TaskStore>,
        config: &BuiltinToolConfig,
        project_root: Option<PathBuf>,
        shell_config: Option<ShellConfig>,
        external: Option<Arc<dyn AgentToolDispatcher>>,
        session_id: Option<String>,
        ops_lifecycle: Option<Arc<dyn OpsLifecycleRegistry>>,
        durable_shell_runtime: Option<DurableShellJobRuntime>,
    ) -> Result<Self, CompositeDispatcherError> {
        Self::new_with_ops_lifecycle_durable_shell_and_secret_slots(
            task_store,
            config,
            project_root,
            shell_config,
            external,
            session_id,
            ops_lifecycle,
            durable_shell_runtime,
            ShellSecretSlots::default(),
        )
    }

    /// [`Self::new_with_ops_lifecycle_and_durable_shell`] for a session whose
    /// shell commands receive named secret slots: the shell tools' one job
    /// manager carries `shell_secret_slots`, so the foreground tool and the
    /// detached jobs resolve the same slots at each launch.
    #[cfg(not(target_arch = "wasm32"))]
    #[allow(clippy::too_many_arguments)]
    pub fn new_with_ops_lifecycle_durable_shell_and_secret_slots(
        task_store: Arc<dyn TaskStore>,
        config: &BuiltinToolConfig,
        project_root: Option<PathBuf>,
        shell_config: Option<ShellConfig>,
        external: Option<Arc<dyn AgentToolDispatcher>>,
        session_id: Option<String>,
        ops_lifecycle: Option<Arc<dyn OpsLifecycleRegistry>>,
        durable_shell_runtime: Option<DurableShellJobRuntime>,
        shell_secret_slots: ShellSecretSlots,
    ) -> Result<Self, CompositeDispatcherError> {
        let mut builtin_tools: Vec<Arc<dyn BuiltinTool>> = Vec::new();
        let shell_session_id = session_id.clone();
        // The project root is a concrete authority threaded by the caller (the
        // factory seeds it from the session store parent / shell config). We must
        // never fall back to the ambient process CWD: that silently re-derives a
        // filesystem root the caller is responsible for owning, leaking
        // whichever directory the host process happens to be in into
        // apply_patch / view_image. Fail closed when no concrete root is supplied
        // (dogma row #299).
        //
        // An explicit root wins over the shell config's. The two are not
        // compared: a caller that passes an explicit root different from
        // `shell_config.project_root` roots the file tools (apply_patch,
        // view_image, the blob file tools) on the explicit one and runs the
        // shell in the other, so a relative path then names different files
        // for them. The factory passes one root for both.
        let project_root = project_root
            .or_else(|| shell_config.as_ref().map(|cfg| cfg.project_root.clone()))
            .ok_or_else(|| CompositeDispatcherError::ToolInitFailed {
                name: "apply_patch".into(),
                message: "failed to resolve project root: no project_root or shell_config supplied"
                    .to_string(),
            })?;

        // Add task tools
        use crate::builtin::tasks::{TaskCreateTool, TaskGetTool, TaskListTool, TaskUpdateTool};
        builtin_tools.push(Arc::new(TaskListTool::new(task_store.clone())));
        builtin_tools.push(Arc::new(TaskGetTool::new(task_store.clone())));
        builtin_tools.push(Arc::new(TaskCreateTool::with_session_opt(
            task_store.clone(),
            session_id.clone(),
        )));
        builtin_tools.push(Arc::new(TaskUpdateTool::with_session_opt(
            task_store.clone(),
            session_id,
        )));

        // Add utility tools
        use crate::builtin::utility::{ApplyPatchTool, DateTimeTool, NoActionTool, ViewImageTool};
        builtin_tools.push(Arc::new(DateTimeTool::new()));
        builtin_tools.push(Arc::new(NoActionTool::new()));
        builtin_tools.push(Arc::new(ApplyPatchTool::new(project_root.clone())));
        builtin_tools.push(Arc::new(ViewImageTool::new(project_root.clone())));

        // Add shell tools if enabled
        let job_manager = if let Some(ref cfg) = shell_config {
            if cfg.enabled {
                let mut manager =
                    JobManager::new(cfg.clone()).with_secret_slots(shell_secret_slots);
                if let Some(session_id) = shell_session_id
                    .as_deref()
                    .and_then(|id| meerkat_core::types::SessionId::parse(id).ok())
                {
                    manager = manager.with_owner_bridge_session_id(session_id);
                }
                if let Some(registry) = ops_lifecycle {
                    manager = manager.with_ops_registry(registry);
                }
                if let Some(runtime) = durable_shell_runtime.clone() {
                    manager = manager.with_durable_job_runtime(runtime);
                }
                // A session whose policy does not enable `monitor_start`
                // cannot start a monitor, so its manager runs no recorded one
                // again either.
                manager = manager
                    .with_monitor_tool_enabled(config.resolve().is_enabled("monitor_start", false));
                let mgr = Arc::new(manager);
                use crate::builtin::shell::{
                    MonitorStartTool, ShellJobCancelTool, ShellJobStatusTool, ShellJobsListTool,
                    ShellTool,
                };
                // Use with_job_manager to share the same JobManager between ShellTool
                // and job control tools. This ensures background jobs spawned via
                // ShellTool are visible to shell_jobs/shell_job_status/shell_job_cancel.
                builtin_tools.push(Arc::new(ShellTool::with_job_manager(
                    cfg.clone(),
                    mgr.clone(),
                )));
                builtin_tools.push(Arc::new(ShellJobStatusTool::new(mgr.clone())));
                builtin_tools.push(Arc::new(ShellJobsListTool::new(mgr.clone())));
                builtin_tools.push(Arc::new(ShellJobCancelTool::new(mgr.clone())));
                builtin_tools.push(Arc::new(MonitorStartTool::new(cfg.clone(), mgr.clone())));
                Some(mgr)
            } else {
                None
            }
        } else {
            None
        };

        let mut allowed_tools = HashSet::new();
        let resolved_policy = config.resolve();
        for tool in &builtin_tools {
            let name = tool.name().to_string();
            if resolved_policy.is_enabled(&name, tool.default_enabled()) {
                allowed_tools.insert(name);
            }
        }

        // NOTE: view_image is always kept in allowed_tools. Visibility gating
        // for non-image models is handled at the factory level via ToolScope
        // external filters, enabling hot-swap to reveal view_image later.

        Ok(Self {
            builtin_tools,
            #[cfg(feature = "skills")]
            skill_tools: None,
            external,
            builtin_config: config.clone(),
            task_store,
            project_root: Some(project_root),
            shell_config,
            session_id: shell_session_id,
            job_manager,
            durable_shell_runtime,
            image_generation_runtime: None,
            brain_swap_runtime: None,
            web_search_runtime: None,
            blob_tools: None,
            protected_paths: ProtectedPaths::default(),
            allowed_tools,
            execution_authority_id: Self::next_execution_authority_id(),
            builtin_registration_epoch: 0,
            kept_definitions: std::sync::Mutex::default(),
        })
    }

    /// Create a new composite dispatcher with builtin tools (wasm32 version, no shell).
    #[cfg(target_arch = "wasm32")]
    pub fn new_wasm(
        task_store: Arc<dyn TaskStore>,
        config: &BuiltinToolConfig,
        external: Option<Arc<dyn AgentToolDispatcher>>,
        session_id: Option<String>,
    ) -> Result<Self, CompositeDispatcherError> {
        let mut builtin_tools: Vec<Arc<dyn BuiltinTool>> = Vec::new();

        // Add task tools
        use crate::builtin::tasks::{TaskCreateTool, TaskGetTool, TaskListTool, TaskUpdateTool};
        builtin_tools.push(Arc::new(TaskListTool::new(task_store.clone())));
        builtin_tools.push(Arc::new(TaskGetTool::new(task_store.clone())));
        builtin_tools.push(Arc::new(TaskCreateTool::with_session_opt(
            task_store.clone(),
            session_id.clone(),
        )));
        builtin_tools.push(Arc::new(TaskUpdateTool::with_session_opt(
            task_store.clone(),
            session_id.clone(),
        )));

        // Add utility tools
        use crate::builtin::utility::{DateTimeTool, NoActionTool};
        builtin_tools.push(Arc::new(DateTimeTool::new()));
        builtin_tools.push(Arc::new(NoActionTool::new()));

        let mut allowed_tools = HashSet::new();
        let resolved_policy = config.resolve();
        for tool in &builtin_tools {
            let name = tool.name().to_string();
            if resolved_policy.is_enabled(&name, tool.default_enabled()) {
                allowed_tools.insert(name);
            }
        }

        Ok(Self {
            builtin_tools,
            #[cfg(feature = "skills")]
            skill_tools: None,
            external,
            builtin_config: config.clone(),
            task_store,
            session_id,
            #[cfg(not(target_arch = "wasm32"))]
            job_manager: None,
            #[cfg(not(target_arch = "wasm32"))]
            image_generation_runtime: None,
            #[cfg(not(target_arch = "wasm32"))]
            brain_swap_runtime: None,
            #[cfg(not(target_arch = "wasm32"))]
            web_search_runtime: None,
            #[cfg(not(target_arch = "wasm32"))]
            blob_tools: None,
            allowed_tools,
            execution_authority_id: Self::next_execution_authority_id(),
            builtin_registration_epoch: 0,
            kept_definitions: std::sync::Mutex::default(),
        })
    }

    /// Register skill discovery tools (browse_skills, load_skill).
    #[cfg(feature = "skills")]
    pub fn register_skill_tools(&mut self, tool_set: SkillToolSet) {
        let resolved_policy = self.builtin_config.resolve();
        for tool in tool_set.tools() {
            let name = tool.name();
            if resolved_policy.is_enabled(name, tool.default_enabled()) {
                self.allowed_tools.insert(name.to_string());
            }
        }
        self.skill_tools = Some(tool_set);
        // The allowed set and the skill owners changed: no builtin plan
        // resolved before runs after it.
        self.builtin_registration_epoch += 1;
    }

    /// A dispatcher that serves only the read-only skill resource tools,
    /// `skill_list_resources` and `skill_read_resource`, over `engine`.
    ///
    /// It carries no other builtin (no task, utility, file, shell or skill
    /// discovery tool) and no external tools, for hosts whose sessions may
    /// read skill resources and nothing else, such as the help surfaces.
    #[cfg(all(feature = "skills", not(target_arch = "wasm32")))]
    pub fn skill_resources_only(engine: Arc<meerkat_core::skills::SkillRuntime>) -> Self {
        use crate::builtin::skills::{
            SKILL_LIST_RESOURCES_TOOL_NAME, SKILL_READ_RESOURCE_TOOL_NAME,
        };
        use crate::builtin::{MemoryTaskStore, ToolMode, ToolPolicyLayer};

        let mut dispatcher = Self {
            builtin_tools: Vec::new(),
            skill_tools: None,
            external: None,
            builtin_config: BuiltinToolConfig {
                policy: ToolPolicyLayer::new()
                    .with_mode(ToolMode::AllowList)
                    .enable_tool(SKILL_LIST_RESOURCES_TOOL_NAME)
                    .enable_tool(SKILL_READ_RESOURCE_TOOL_NAME),
                ..BuiltinToolConfig::default()
            },
            task_store: Arc::new(MemoryTaskStore::new()),
            project_root: None,
            shell_config: None,
            session_id: None,
            job_manager: None,
            durable_shell_runtime: None,
            image_generation_runtime: None,
            brain_swap_runtime: None,
            web_search_runtime: None,
            blob_tools: None,
            protected_paths: ProtectedPaths::default(),
            allowed_tools: HashSet::new(),
            execution_authority_id: Self::next_execution_authority_id(),
            builtin_registration_epoch: 0,
            kept_definitions: std::sync::Mutex::default(),
        };
        dispatcher.register_skill_tools(SkillToolSet::new(engine));
        dispatcher
    }

    /// Register the session-owned assistant image generation builtin.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn register_image_generation_tool(
        &mut self,
        runtime: crate::builtin::image_generation::ImageGenerationToolRuntime,
        visibility: ToolCategoryOverride,
    ) {
        self.remove_optional_builtin_family(IMAGE_GENERATION_TOOL_NAMES);
        self.image_generation_runtime = Some(ImageGenerationToolBinding {
            runtime: runtime.clone(),
            visibility,
        });
        // Inherit means visible when the session-owned image substrate is wired.
        if !visibility.resolve(true) {
            self.normalize_optional_builtin_order();
            return;
        }
        let tool = Arc::new(crate::builtin::image_generation::GenerateImageTool::new(
            runtime,
        ));
        self.allowed_tools.insert(tool.name().to_string());
        self.builtin_tools.push(tool);
        self.normalize_optional_builtin_order();
    }

    /// Register the permanent model-switch builtin, but only when switching is
    /// actually possible.
    ///
    /// Two conditions, both necessary:
    ///
    /// * more than one DISTINCT model resolved as reachable — one model is not
    ///   a choice, and offering a switch that can only fail is worse than not
    ///   offering it;
    /// * `realization_host_ready` — the runtime can actually apply a committed
    ///   handoff. Without it the tool would durably record requests that
    ///   nothing would ever act on, which is a silent black hole rather than a
    ///   degraded mode.
    ///
    /// The binding is retained so an ops-lifecycle rebind reproduces the exact
    /// same registration decision instead of quietly dropping the tool.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn register_brain_swap_tool(
        &mut self,
        staging: Arc<
            meerkat_core::session::model_routing_handoff_staging::ModelRoutingHandoffStagingSlot,
        >,
        models: Vec<String>,
        realization_host_ready: bool,
    ) {
        self.remove_optional_builtin_family(BRAIN_SWAP_TOOL_NAMES);
        self.brain_swap_runtime = None;
        if !realization_host_ready {
            self.normalize_optional_builtin_order();
            return;
        }
        let tool = crate::builtin::brain_swap::BrainSwapTool::new(
            Arc::clone(&staging),
            models.iter().cloned(),
        );
        if tool.available_model_count() <= 1 {
            self.normalize_optional_builtin_order();
            return;
        }
        let resolved_policy = self.builtin_config.resolve();
        if resolved_policy.is_enabled(tool.name(), tool.default_enabled()) {
            self.allowed_tools.insert(tool.name().to_string());
        }
        self.builtin_tools.push(Arc::new(tool));
        self.brain_swap_runtime = Some(BrainSwapToolBinding { staging, models });
        self.normalize_optional_builtin_order();
    }

    /// Register the optional Meerkat-owned web-search fallback builtin.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn register_web_search_tool(
        &mut self,
        executor: Arc<dyn meerkat_llm_core::WebSearchExecutor>,
        visibility: ToolCategoryOverride,
    ) {
        self.remove_optional_builtin_family(WEB_SEARCH_TOOL_NAMES);
        self.web_search_runtime = Some(WebSearchToolBinding {
            executor: Arc::clone(&executor),
            visibility,
        });
        // Inherit is intentionally off. Models with native web search use
        // provider-native tools; callers explicitly enable this fallback for
        // models such as realtime live models.
        if !visibility.resolve(false) {
            self.normalize_optional_builtin_order();
            return;
        }
        let tool = Arc::new(crate::builtin::web_search::WebSearchTool::new(Arc::clone(
            &executor,
        )));
        self.allowed_tools.insert(tool.name().to_string());
        self.builtin_tools.push(tool);
        self.normalize_optional_builtin_order();
    }

    /// Declare the paths the host keeps its own state and inputs in, so
    /// this composite's in-process file tools never write them
    /// (`apply_patch`, `blob_save_file`) or read them (`blob_load_file`,
    /// `view_image`): a realm state root, config
    /// documents, MCP, hook and skill sources, a credential store. A
    /// declared path that lies strictly inside the project root is refused
    /// with everything under it, and a declared file with its side files
    /// (its write-ahead log, locks and backups beside it);
    /// one that contains or equals the project
    /// root is not applied, and a path that is not absolute is ignored.
    /// The engine's own directory, `.rkat` at the project root or in any
    /// directory under it, is refused without any declaration. Each call
    /// replaces the declared paths.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn protect_host_paths(&mut self, paths: impl IntoIterator<Item = PathBuf>) {
        self.set_protected_paths(ProtectedPaths::with_host_paths(paths));
    }

    /// Rebuild this composite's file tools with `protected`.
    #[cfg(not(target_arch = "wasm32"))]
    fn set_protected_paths(&mut self, protected: ProtectedPaths) {
        use crate::builtin::utility::{ApplyPatchTool, ViewImageTool};
        self.protected_paths = protected;
        if let Some(project_root) = self.project_root.clone() {
            for tool in &mut self.builtin_tools {
                if tool.name() == "apply_patch" {
                    *tool = Arc::new(
                        ApplyPatchTool::new(project_root.clone())
                            .protecting(self.protected_paths.clone()),
                    );
                } else if tool.name() == "view_image" {
                    *tool = Arc::new(
                        ViewImageTool::new(project_root.clone())
                            .protecting(self.protected_paths.clone()),
                    );
                }
            }
            // A replaced registration: no plan resolved before it runs on it.
            self.builtin_registration_epoch += 1;
        }
        if let Some(blob_store) = self
            .blob_tools
            .as_ref()
            .map(|binding| Arc::clone(&binding.blob_store))
        {
            self.register_blob_file_tools(blob_store);
        }
    }

    /// Register blob file bridge builtins backed by the session blob store.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn register_blob_file_tools(&mut self, blob_store: Arc<dyn BlobStore>) {
        self.remove_optional_builtin_family(BLOB_FILE_TOOL_NAMES);
        self.blob_tools = Some(BlobToolBinding {
            blob_store: Arc::clone(&blob_store),
        });
        let Some(project_root) = self.project_root.clone() else {
            return;
        };
        use crate::builtin::utility::{BlobInspectTool, BlobLoadFileTool, BlobSaveFileTool};
        let tools: [Arc<dyn BuiltinTool>; 3] = [
            Arc::new(
                BlobSaveFileTool::new(project_root.clone(), Arc::clone(&blob_store))
                    .protecting(self.protected_paths.clone()),
            ),
            Arc::new(
                BlobLoadFileTool::new(project_root, Arc::clone(&blob_store))
                    .protecting(self.protected_paths.clone()),
            ),
            Arc::new(BlobInspectTool::new(Arc::clone(&blob_store))),
        ];
        let resolved_policy = self.builtin_config.resolve();
        for tool in tools {
            let name = tool.name().to_string();
            if resolved_policy.is_enabled(&name, tool.default_enabled()) {
                self.allowed_tools.insert(name);
            }
            self.builtin_tools.push(tool);
        }
        self.normalize_optional_builtin_order();
    }

    /// Get usage instructions for all enabled tools.
    pub fn usage_instructions(&self) -> String {
        let mut out = String::from("# Available Tools\n\n");
        for tool in &self.builtin_tools {
            if matches!(
                self.local_tool_owner(tool.name()),
                Some(ResolvedToolOwner::Builtin(_))
            ) {
                use std::fmt::Write;
                let _ = write!(out, "## {}\n{}\n\n", tool.name(), tool.def().description);
            }
        }
        if let Some(ref ext) = self.external {
            let advertised = Self::external_advertised_names(ext.as_ref());
            let mut wrote_external_header = false;
            for tool in ext
                .tools()
                .iter()
                .filter(|tool| tool.audience.allows_model())
            {
                if self.local_tool_owner(&tool.name).is_some()
                    || advertised
                        .as_ref()
                        .is_some_and(|names| !names.contains(tool.name.as_str()))
                {
                    continue;
                }
                if !wrote_external_header {
                    out.push_str(
                        "## External tools\nProvided by integrated runtimes/services.\n\n",
                    );
                    wrote_external_header = true;
                }
                {
                    use std::fmt::Write;
                    let _ = write!(out, "## {}\n{}\n\n", tool.name, tool.description);
                }
            }
        }
        out
    }

    /// Single owner of the tool-name precedence decision.
    ///
    /// Every surface that answers "who owns tool name X?" — advertisement
    /// ([`AgentToolDispatcher::tools`], [`AgentToolDispatcher::tool_catalog`],
    /// [`Self::usage_instructions`]) and execution
    /// ([`AgentToolDispatcher::dispatch_with_context`]) — derives the winner
    /// from this one function, so the advertised contract and the dispatch
    /// behavior can never disagree.
    ///
    /// Precedence: policy-allowed builtin > policy-allowed skill tool >
    /// external. A builtin/skill tool that exists but is policy-disabled does
    /// NOT shadow a colliding external tool: the external tool both advertises
    /// and dispatches. Only when no other source claims the name does the
    /// disabled local tool resolve to [`ResolvedToolOwner::PolicyDenied`]
    /// (a 403-shaped fault, distinct from 404).
    fn resolve_tool_owner(&self, name: &str) -> ResolvedToolOwner<'_> {
        if let Some(owner) = self.local_tool_owner(name) {
            return owner;
        }
        if let Some(ref ext) = self.external {
            let advertised = if ext.tool_catalog_capabilities().exact_catalog {
                ext.tool_catalog()
                    .iter()
                    .any(|entry| entry.tool.name == name)
            } else {
                ext.tools().iter().any(|tool| tool.name == name)
            };
            if advertised {
                return ResolvedToolOwner::External;
            }
        }
        let local_exists = self.builtin_tools.iter().any(|tool| tool.name() == name);
        #[cfg(feature = "skills")]
        let local_exists = local_exists
            || self
                .skill_tools
                .as_ref()
                .is_some_and(|set| set.tools().into_iter().any(|tool| tool.name() == name));
        if local_exists {
            ResolvedToolOwner::PolicyDenied
        } else {
            ResolvedToolOwner::NotFound
        }
    }

    /// The policy-allowed builtin or skill tool that wins `name` ahead of
    /// the external side: the first two steps of [`Self::resolve_tool_owner`],
    /// which asks nothing of the external side. A listing that already holds
    /// the external side's names decides each of them with this, so it lists
    /// the external side once, not once per name.
    fn local_tool_owner(&self, name: &str) -> Option<ResolvedToolOwner<'_>> {
        if !self.allowed_tools.contains(name) {
            return None;
        }
        if let Some(tool) = self.builtin_tools.iter().find(|tool| tool.name() == name) {
            return Some(ResolvedToolOwner::Builtin(tool.as_ref()));
        }
        #[cfg(feature = "skills")]
        if let Some(tool) = self
            .skill_tools
            .as_ref()
            .and_then(|set| set.tools().into_iter().find(|tool| tool.name() == name))
        {
            return Some(ResolvedToolOwner::Skill(tool));
        }
        None
    }

    /// The names the external side advertises, read the way
    /// [`Self::resolve_tool_owner`] reads them: its catalog when it states an
    /// exact one, its list otherwise. `None` when the list is that reading.
    fn external_advertised_names(ext: &dyn AgentToolDispatcher) -> Option<HashSet<String>> {
        ext.tool_catalog_capabilities().exact_catalog.then(|| {
            ext.tool_catalog()
                .iter()
                .map(|entry| entry.tool.name.to_string())
                .collect()
        })
    }

    /// Execute a locally-owned (builtin or skill) tool and convert its output
    /// into a [`ToolDispatchOutcome`]. Shared by the builtin and skill dispatch
    /// arms so the output-conversion policy has exactly one implementation.
    async fn call_local_tool(
        &self,
        tool: &dyn BuiltinTool,
        call: ToolCallView<'_>,
        args: Value,
        context: &ToolDispatchContext,
    ) -> Result<ToolDispatchOutcome, ToolError> {
        let output = tool
            .call_with_context(call, args, context)
            .await
            .map_err(|e| match e {
                BuiltinToolError::InvalidArgs(msg) => ToolError::InvalidArguments {
                    name: call.name.into(),
                    reason: msg,
                },
                BuiltinToolError::ExecutionFailed(msg) => {
                    ToolError::ExecutionFailed { message: msg }
                }
                BuiltinToolError::OperationObservationUnavailable => {
                    ToolError::OperationObservationUnavailable
                }
                BuiltinToolError::OperationAuthorizationUnavailable => {
                    ToolError::OperationAuthorizationUnavailable
                }
                BuiltinToolError::OperationRefused { refusal } => {
                    ToolError::AuthorizationRefused { refusal }
                }
                BuiltinToolError::TaskError(te) => ToolError::ExecutionFailed { message: te },
                BuiltinToolError::ConfinementRefused { refusal } => {
                    ToolError::ConfinementRefused { refusal }
                }
                BuiltinToolError::EntryRefused(error) => *error,
            })?;
        let async_ops = tool.async_ops_for_output(&output);
        let no_action = tool.no_action_declaration_for_output(&output);
        let outcome = match output {
            ToolOutput::Json(value) => {
                let content = json_output_blocks(call.name, &value)?;
                ToolDispatchOutcome::new(
                    ToolResult::with_blocks(call.id.to_string(), content, false),
                    async_ops,
                    vec![],
                )
            }
            ToolOutput::JsonWithEffects {
                value,
                session_effects,
            } => {
                let content = json_output_blocks(call.name, &value)?;
                ToolDispatchOutcome::new(
                    ToolResult::with_blocks(call.id.to_string(), content, false),
                    async_ops,
                    session_effects,
                )
            }
            ToolOutput::Blocks(blocks) => ToolDispatchOutcome::new(
                ToolResult::with_blocks(call.id.to_string(), blocks, false),
                async_ops,
                vec![],
            ),
            ToolOutput::JsonRenderedAsText { text, .. } => ToolDispatchOutcome::new(
                ToolResult::with_blocks(call.id.to_string(), ContentBlock::text_vec(text), false),
                async_ops,
                vec![],
            ),
        };
        // A declaration of no action rides typed on the outcome, beside the
        // tool's answer: the turn's owner records it or refuses it.
        Ok(match no_action {
            Some(reason) => outcome.with_no_action_declaration(reason),
            None => outcome,
        })
    }

    /// Return the shared shell job manager when shell tools are enabled.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn shell_job_manager(&self) -> Option<Arc<JobManager>> {
        self.job_manager.clone()
    }
}

/// The winner of a tool-name precedence decision, resolved exclusively by
/// [`CompositeDispatcher::resolve_tool_owner`]. Advertisement and dispatch
/// both consume this single derivation; neither re-derives precedence locally.
enum ResolvedToolOwner<'a> {
    /// A policy-allowed builtin tool owns the name.
    Builtin(&'a dyn BuiltinTool),
    /// A policy-allowed skill tool owns the name.
    #[cfg(feature = "skills")]
    Skill(&'a dyn BuiltinTool),
    /// The external dispatcher advertises and owns the name.
    External,
    /// A local (builtin/skill) tool exists under this name but is
    /// policy-disabled, and no other source claims the name: the call is
    /// denied, not missing.
    PolicyDenied,
    /// No source claims the name.
    NotFound,
}

#[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
#[cfg_attr(not(target_arch = "wasm32"), async_trait)]
impl AgentToolDispatcher for CompositeDispatcher {
    async fn resolve_tool_application(
        &self,
        source_tool: &str,
        request: &meerkat_core::ToolApplicationRequest,
        invocation: &serde_json::Value,
        context: &ToolDispatchContext,
    ) -> Result<meerkat_core::tool_application::ToolApplicationResolution, ToolError> {
        match self.resolve_tool_owner(source_tool) {
            ResolvedToolOwner::External => {
                let external = self
                    .external
                    .as_ref()
                    .ok_or_else(|| ToolError::not_found(source_tool))?;
                if external.tool_catalog_capabilities().exact_catalog {
                    let catalog = external.tool_catalog();
                    let entry = catalog
                        .iter()
                        .find(|entry| entry.tool.name == source_tool)
                        .ok_or_else(|| ToolError::not_found(source_tool))?;
                    if let Some(reason) = entry.callability.unavailable_reason() {
                        return Err(ToolError::unavailable(source_tool, reason));
                    }
                }
                let resolution = external
                    .resolve_tool_application(source_tool, request, invocation, context)
                    .await?;
                // The external source may only select a target still owned by
                // this external surface. Builtin and skill precedence is fixed
                // for this dispatcher and must not capture an app action.
                if let meerkat_core::tool_application::ToolApplicationResolution::Call {
                    name, ..
                } = &resolution
                    && !matches!(self.resolve_tool_owner(name), ResolvedToolOwner::External)
                {
                    return Err(ToolError::access_denied(name));
                }
                Ok(resolution)
            }
            ResolvedToolOwner::NotFound => Err(ToolError::not_found(source_tool)),
            _ => Err(ToolError::access_denied(source_tool)),
        }
    }

    fn tools(&self) -> Arc<[Arc<ToolDef>]> {
        let mut tools = Vec::new();

        // Each source advertises exactly the names it wins per the single
        // precedence owner (`resolve_tool_owner`, whose local steps are
        // `local_tool_owner`), so advertisement can never disagree with
        // dispatch about who handles a colliding name.
        for tool in &self.builtin_tools {
            if let Some(ResolvedToolOwner::Builtin(owner)) = self.local_tool_owner(tool.name()) {
                tools.push(self.listed_definition(tool.as_ref(), owner));
            }
        }

        #[cfg(feature = "skills")]
        if let Some(ref skill) = self.skill_tools {
            for tool in skill.tools() {
                if let Some(ResolvedToolOwner::Skill(owner)) = self.local_tool_owner(tool.name()) {
                    tools.push(self.listed_definition(tool, owner));
                }
            }
        }

        if let Some(ref ext) = self.external {
            // Intra-source dedup only; precedence against local tools is
            // owned by `resolve_tool_owner`. The external side is listed
            // once here, and each of its names is decided against that one
            // listing: it wins unless a local tool does.
            let advertised = Self::external_advertised_names(ext.as_ref());
            let mut seen_external = HashSet::new();
            for tool in ext.tools().iter() {
                if seen_external.insert(tool.name.to_string())
                    && self.local_tool_owner(&tool.name).is_none()
                    && advertised
                        .as_ref()
                        .is_none_or(|names| names.contains(tool.name.as_str()))
                {
                    tools.push(Arc::clone(tool));
                }
            }
        }

        tools.into()
    }

    /// Forward the precedence winner's own declaration.
    ///
    /// The same `resolve_tool_owner` derivation that decides advertisement and
    /// dispatch decides which declaration counts, so a policy-disabled local
    /// tool can never lend its read-only class to a colliding external tool.
    /// External dispatchers declare for themselves and default to `Unknown`.
    fn tool_mutation_class(&self, tool_name: &str) -> meerkat_core::ToolMutationClass {
        match self.resolve_tool_owner(tool_name) {
            ResolvedToolOwner::Builtin(tool) => tool.mutation_class(),
            #[cfg(feature = "skills")]
            ResolvedToolOwner::Skill(tool) => tool.mutation_class(),
            ResolvedToolOwner::External => self
                .external
                .as_ref()
                .map(|external| external.tool_mutation_class(tool_name))
                .unwrap_or_default(),
            ResolvedToolOwner::PolicyDenied | ResolvedToolOwner::NotFound => {
                meerkat_core::ToolMutationClass::Unknown
            }
        }
    }

    fn live_bridge_effect_kind(&self, tool_name: &str) -> meerkat_core::LiveBridgeEffectKind {
        match self.resolve_tool_owner(tool_name) {
            ResolvedToolOwner::External => self
                .external
                .as_ref()
                .map(|external| external.live_bridge_effect_kind(tool_name))
                .unwrap_or(meerkat_core::LiveBridgeEffectKind::ExternalIo),
            _ => meerkat_core::LiveBridgeEffectKind::ExternalIo,
        }
    }

    /// Built-ins declare for themselves; skills cannot carry review to a
    /// physical entry; external dispatchers declare for their own tools.
    fn review_entry_support(
        &self,
        tool_name: &str,
    ) -> meerkat_core::approval::review::ReviewEntrySupport {
        match self.resolve_tool_owner(tool_name) {
            ResolvedToolOwner::Builtin(tool) => tool.review_entry_support(),
            ResolvedToolOwner::External => self
                .external
                .as_ref()
                .map(|external| external.review_entry_support(tool_name))
                .unwrap_or_default(),
            _ => meerkat_core::approval::review::ReviewEntrySupport::Unsupported,
        }
    }

    fn tool_catalog_capabilities(&self) -> ToolCatalogCapabilities {
        ToolCatalogCapabilities {
            exact_catalog: self
                .external
                .as_ref()
                .is_none_or(|dispatcher| dispatcher.tool_catalog_capabilities().exact_catalog),
            may_require_catalog_control_plane: self.external.as_ref().is_some_and(|dispatcher| {
                dispatcher
                    .tool_catalog_capabilities()
                    .may_require_catalog_control_plane
            }),
        }
    }

    fn pending_catalog_sources(&self) -> Arc<[String]> {
        self.external
            .as_ref()
            .map(|dispatcher| dispatcher.pending_catalog_sources())
            .unwrap_or_else(|| Arc::from([]))
    }

    fn tool_catalog(&self) -> Arc<[ToolCatalogEntry]> {
        let mut catalog = Vec::new();

        // Each source contributes exactly the names it wins per the single
        // precedence owner (`resolve_tool_owner`, whose local steps are
        // `local_tool_owner`).
        for tool in &self.builtin_tools {
            if let Some(ResolvedToolOwner::Builtin(owner)) = self.local_tool_owner(tool.name()) {
                catalog.push(
                    ToolCatalogEntry::session_inline(
                        self.listed_definition(tool.as_ref(), owner),
                        true,
                    )
                    .with_execution_contract(tool.execution_contract()),
                );
            }
        }

        #[cfg(feature = "skills")]
        if let Some(ref skill) = self.skill_tools {
            for tool in skill.tools() {
                if let Some(ResolvedToolOwner::Skill(owner)) = self.local_tool_owner(tool.name()) {
                    catalog.push(
                        ToolCatalogEntry::session_inline(self.listed_definition(tool, owner), true)
                            .with_execution_contract(tool.execution_contract()),
                    );
                }
            }
        }

        if let Some(ref ext) = self.external {
            // Intra-source dedup only; precedence against local tools is
            // owned by `resolve_tool_owner`. The external side is listed
            // once, the way `resolve_tool_owner` reads it, so every name of
            // that listing is one it advertises: it wins unless a local tool
            // does.
            let mut seen_external = HashSet::new();
            if ext.tool_catalog_capabilities().exact_catalog {
                for entry in ext.tool_catalog().iter() {
                    if seen_external.insert(entry.tool.name.to_string())
                        && self.local_tool_owner(&entry.tool.name).is_none()
                    {
                        catalog.push(entry.clone());
                    }
                }
            } else {
                // An external side that is not exact is listed from its
                // `tools()`; each tool keeps the execution contract its own
                // catalog entry of that name states (the default where it
                // states none), and nothing else of that entry: the rule the
                // composing gateways apply to such a child.
                let stated = ext.tool_catalog();
                let mut contracts: std::collections::HashMap<
                    &str,
                    &meerkat_core::ToolExecutionContract,
                > = std::collections::HashMap::new();
                for entry in stated.iter() {
                    contracts
                        .entry(entry.tool.name.as_str())
                        .or_insert(&entry.execution);
                }
                for tool in ext.tools().iter() {
                    if seen_external.insert(tool.name.to_string())
                        && self.local_tool_owner(&tool.name).is_none()
                    {
                        let entry = ToolCatalogEntry::session_inline(Arc::clone(tool), true);
                        catalog.push(match contracts.get(tool.name.as_str()) {
                            Some(contract) => entry.with_execution_contract((*contract).clone()),
                            None => entry,
                        });
                    }
                }
            }
        }

        catalog.into()
    }

    fn execution_binding_fingerprint(
        &self,
        tool_name: &str,
    ) -> Result<
        meerkat_core::EphemeralToolBindingFingerprint,
        meerkat_core::ToolExecutionResolutionError,
    > {
        let catalog = self.tool_catalog();
        let entry = catalog
            .iter()
            .find(|entry| entry.tool.name == tool_name)
            .ok_or_else(|| meerkat_core::ToolExecutionResolutionError::NotFound {
                tool_name: tool_name.to_string(),
            })?;
        let fingerprint = meerkat_core::ephemeral_tool_catalog_binding_fingerprint(entry)
            .with_live_authority(0, 0);
        match self.resolve_tool_owner(tool_name) {
            ResolvedToolOwner::External => {
                let external = self.external.as_ref().ok_or_else(|| {
                    meerkat_core::ToolExecutionResolutionError::NotFound {
                        tool_name: tool_name.to_string(),
                    }
                })?;
                Ok(
                    fingerprint
                        .with_dependency(&external.execution_binding_fingerprint(tool_name)?),
                )
            }
            ResolvedToolOwner::Builtin(_) => Ok(fingerprint),
            #[cfg(feature = "skills")]
            ResolvedToolOwner::Skill(_) => Ok(fingerprint),
            ResolvedToolOwner::PolicyDenied => {
                Err(meerkat_core::ToolExecutionResolutionError::AccessDenied {
                    tool_name: tool_name.to_string(),
                })
            }
            ResolvedToolOwner::NotFound => {
                Err(meerkat_core::ToolExecutionResolutionError::NotFound {
                    tool_name: tool_name.to_string(),
                })
            }
        }
    }

    fn resolve_execution_plan(
        &self,
        call: ToolCallView<'_>,
        dispatch_context: &ToolDispatchContext,
        resolution_context: &meerkat_core::ToolExecutionResolutionContext,
    ) -> Result<meerkat_core::ResolvedToolExecutionPlan, meerkat_core::ToolExecutionResolutionError>
    {
        match self.resolve_tool_owner(call.name) {
            ResolvedToolOwner::Builtin(tool) => {
                let plan = tool.resolve_execution_plan(call, resolution_context)?;
                let Some(operation) = tool.builtin_operation() else {
                    return Ok(plan);
                };
                // The typed operation the builtin itself declares, stated
                // and revalidated at dispatch only by this registration:
                // operation policy classifies it from this target, never
                // from the tool's name.
                plan.with_owner_witness(
                    meerkat_core::ToolExecutionOwnerWitness::new(
                        self.builtin_authority_key(),
                        call.name,
                        self.builtin_registration_fingerprint(call.name)?,
                    )?
                    .with_operation_target(
                        meerkat_core::ToolOperationTarget::BuiltinOperation { operation },
                    ),
                )
            }
            #[cfg(feature = "skills")]
            ResolvedToolOwner::Skill(tool) => tool.resolve_execution_plan(call, resolution_context),
            ResolvedToolOwner::External => self
                .external
                .as_ref()
                .ok_or_else(|| meerkat_core::ToolExecutionResolutionError::NotFound {
                    tool_name: call.name.to_string(),
                })?
                .resolve_execution_plan(call, dispatch_context, resolution_context),
            ResolvedToolOwner::PolicyDenied => {
                Err(meerkat_core::ToolExecutionResolutionError::AccessDenied {
                    tool_name: call.name.to_string(),
                })
            }
            ResolvedToolOwner::NotFound => {
                Err(meerkat_core::ToolExecutionResolutionError::NotFound {
                    tool_name: call.name.to_string(),
                })
            }
        }
    }

    async fn dispatch(&self, call: ToolCallView<'_>) -> Result<ToolDispatchOutcome, ToolError> {
        self.dispatch_with_context(call, &ToolDispatchContext::default())
            .await
    }

    async fn dispatch_with_context(
        &self,
        call: ToolCallView<'_>,
        context: &ToolDispatchContext,
    ) -> Result<ToolDispatchOutcome, ToolError> {
        let args: Value =
            serde_json::from_str(call.args.get()).map_err(|e| ToolError::InvalidArguments {
                name: call.name.into(),
                reason: e.to_string(),
            })?;
        // Dispatch consumes the same winner derivation advertisement uses
        // (`resolve_tool_owner`): an advertised tool always dispatches to the
        // advertised owner, and a policy-disabled local tool never shadows a
        // colliding external tool. Wave B (V7): a local tool that exists but
        // is policy-disabled — with no other owner for the name — is denied,
        // not missing, so surfaces can distinguish 403 from 404.
        match self.resolve_tool_owner(call.name) {
            ResolvedToolOwner::Builtin(tool) => {
                self.call_local_tool(tool, call, args, context).await
            }
            #[cfg(feature = "skills")]
            ResolvedToolOwner::Skill(tool) => self.call_local_tool(tool, call, args, context).await,
            ResolvedToolOwner::External => {
                let Some(ext) = self.external.as_ref() else {
                    // `External` is only resolved when an external dispatcher
                    // exists; fail closed rather than fabricate a result.
                    return Err(ToolError::NotFound {
                        name: call.name.into(),
                    });
                };
                if ext.tool_catalog_capabilities().exact_catalog {
                    let catalog = ext.tool_catalog();
                    if let Some(entry) = catalog.iter().find(|entry| entry.tool.name == call.name)
                        && let Some(reason) = entry.callability.unavailable_reason()
                    {
                        return Err(ToolError::unavailable(call.name, reason));
                    }
                }
                ext.dispatch_with_context(call, context).await
            }
            ResolvedToolOwner::PolicyDenied => Err(ToolError::AccessDenied {
                name: call.name.into(),
            }),
            ResolvedToolOwner::NotFound => Err(ToolError::NotFound {
                name: call.name.into(),
            }),
        }
    }

    async fn dispatch_resolved_with_context(
        &self,
        call: ToolCallView<'_>,
        context: &ToolDispatchContext,
        plan: &meerkat_core::ResolvedToolExecutionPlan,
    ) -> Result<ToolDispatchOutcome, ToolError> {
        let args: Value =
            serde_json::from_str(call.args.get()).map_err(|e| ToolError::InvalidArguments {
                name: call.name.into(),
                reason: e.to_string(),
            })?;
        let owner = self.resolve_tool_owner(call.name);
        // A builtin operation's plan runs only on the exact registration
        // that resolved it, and a plan carrying this composite's builtin
        // witness only on that builtin, whatever owns the name now: another
        // composite, another owner key, a replaced or disabled registration,
        // or the name's next owner is an owner change.
        let owner_changed = match &owner {
            ResolvedToolOwner::Builtin(tool) => match tool.builtin_operation() {
                Some(operation) => !self.builtin_operation_witness_matches(call, plan, operation),
                None => plan.owner_witness(&self.builtin_authority_key()).is_some(),
            },
            _ => plan.owner_witness(&self.builtin_authority_key()).is_some(),
        };
        if owner_changed {
            return Err(ToolError::unavailable(
                call.name,
                meerkat_core::ToolUnavailableReason::ExecutionOwnerChanged,
            ));
        }
        match owner {
            ResolvedToolOwner::Builtin(tool) => {
                if !tool
                    .execution_contract()
                    .supported_modes()
                    .contains(&plan.mode())
                {
                    return Err(ToolError::unavailable(
                        call.name,
                        meerkat_core::ToolUnavailableReason::ExecutionModeOwnerUnavailable,
                    ));
                }
                self.call_local_tool(tool, call, args, context).await
            }
            #[cfg(feature = "skills")]
            ResolvedToolOwner::Skill(tool) => {
                if plan.mode() != meerkat_core::ToolExecutionMode::Fast {
                    return Err(ToolError::unavailable(
                        call.name,
                        meerkat_core::ToolUnavailableReason::ExecutionModeOwnerUnavailable,
                    ));
                }
                self.call_local_tool(tool, call, args, context).await
            }
            ResolvedToolOwner::External => {
                let Some(external) = self.external.as_ref() else {
                    return Err(ToolError::NotFound {
                        name: call.name.into(),
                    });
                };
                if external.tool_catalog_capabilities().exact_catalog {
                    let catalog = external.tool_catalog();
                    if let Some(entry) = catalog.iter().find(|entry| entry.tool.name == call.name)
                        && let Some(reason) = entry.callability.unavailable_reason()
                    {
                        return Err(ToolError::unavailable(call.name, reason));
                    }
                }
                external
                    .dispatch_resolved_with_context(call, context, plan)
                    .await
            }
            ResolvedToolOwner::PolicyDenied => Err(ToolError::AccessDenied {
                name: call.name.into(),
            }),
            ResolvedToolOwner::NotFound => Err(ToolError::NotFound {
                name: call.name.into(),
            }),
        }
    }

    async fn poll_external_updates(&self) -> ExternalToolUpdate {
        #[allow(unused_mut)]
        let mut update = if let Some(ref ext) = self.external {
            ext.poll_external_updates().await
        } else {
            ExternalToolUpdate::default()
        };

        #[cfg(not(target_arch = "wasm32"))]
        if let Some(ref mgr) = self.job_manager {
            // A job this session's host lost is found here, so that a run
            // that calls no shell job tool is told of it: its end goes on
            // the completion feed, which this boundary reads next.
            mgr.recover_at_model_call_boundary().await;
            // Cleanup marker only. Agent-visible completion publication comes
            // from the canonical completion feed, not external update polling.
            let _ = mgr.drain_completed().await;
        }

        update
    }

    fn external_tool_surface_snapshot(&self) -> Option<meerkat_core::ExternalToolSurfaceSnapshot> {
        self.external
            .as_ref()
            .and_then(|dispatcher| dispatcher.external_tool_surface_snapshot())
    }

    fn capabilities(&self) -> DispatcherCapabilities {
        let mut ops_lifecycle = false;
        #[cfg(not(target_arch = "wasm32"))]
        if self.job_manager.is_some() {
            ops_lifecycle = true;
        }
        if !ops_lifecycle {
            ops_lifecycle = self
                .external
                .as_ref()
                .is_some_and(|ext| ext.capabilities().ops_lifecycle);
        }
        let mut caps = DispatcherCapabilities { ops_lifecycle };
        if let Some(ext) = self.external.as_ref() {
            let ext_caps = ext.capabilities();
            caps.ops_lifecycle |= ext_caps.ops_lifecycle;
        }
        caps
    }

    fn bind_ops_lifecycle(
        self: Arc<Self>,
        registry: Arc<dyn OpsLifecycleRegistry>,
        owner_bridge_session_id: SessionId,
    ) -> Result<BindOutcome, OpsLifecycleBindError> {
        let mut owned =
            Arc::try_unwrap(self).map_err(|_| OpsLifecycleBindError::SharedOwnership)?;
        #[allow(clippy::redundant_clone)]
        // clone needed on non-wasm32 where owner_bridge_session_id is reused
        let rebound_external = match owned.external.take() {
            // An external dispatcher that needs the binding but is still
            // shared cannot be rebound. Leaving it unbound would silently drop
            // its owner session and registry, so the bind is rejected.
            Some(external)
                if external.capabilities().ops_lifecycle && Arc::strong_count(&external) != 1 =>
            {
                return Err(OpsLifecycleBindError::SharedOwnership);
            }
            Some(external) if external.capabilities().ops_lifecycle => Some(
                external
                    .bind_ops_lifecycle(Arc::clone(&registry), owner_bridge_session_id.clone())?
                    .into_dispatcher(),
            ),
            other => other,
        };

        #[cfg(not(target_arch = "wasm32"))]
        {
            if owned.job_manager.is_none()
                && rebound_external.is_none()
                && owned.image_generation_runtime.is_none()
                && owned.brain_swap_runtime.is_none()
                && owned.web_search_runtime.is_none()
                && owned.blob_tools.is_none()
            {
                return Err(OpsLifecycleBindError::Unsupported);
            }

            // The rebuilt shell job manager resolves the same named secret
            // slots: they live on the manager, the one carrier, so the
            // rebuild reads them there.
            let shell_secret_slots = owned
                .job_manager
                .as_ref()
                .map(|manager| manager.secret_slots().clone())
                .unwrap_or_default();
            #[cfg_attr(not(feature = "skills"), allow(unused_mut))]
            let mut rebound =
                CompositeDispatcher::new_with_ops_lifecycle_durable_shell_and_secret_slots(
                    Arc::clone(&owned.task_store),
                    &owned.builtin_config,
                    owned.project_root.clone(),
                    owned.shell_config.clone(),
                    rebound_external,
                    Some(owner_bridge_session_id.to_string()),
                    Some(registry),
                    owned.durable_shell_runtime.clone(),
                    shell_secret_slots,
                )
                .map_err(|_| OpsLifecycleBindError::Unsupported)?;

            // The rebuilt shell job manager must keep the durable process
            // custody the host bound to the original one; otherwise shell
            // processes would run outside custody after the rebind.
            #[cfg(any(target_os = "linux", target_os = "macos"))]
            if let (Some(custody), Some(rebound_manager)) = (
                owned
                    .job_manager
                    .as_ref()
                    .and_then(|manager| manager.bound_process_custody()),
                rebound.job_manager.as_ref(),
            ) && rebound_manager.bind_process_custody(custody).is_err()
            {
                return Err(OpsLifecycleBindError::Unsupported);
            }

            // The rebuilt file tools keep the paths the host declared.
            rebound.set_protected_paths(owned.protected_paths.clone());

            #[cfg(feature = "skills")]
            if let Some(skill_tools) = owned.skill_tools.take() {
                rebound.register_skill_tools(skill_tools);
            }
            if let Some(binding) = owned.image_generation_runtime.take() {
                rebound.register_image_generation_tool(binding.runtime, binding.visibility);
            }
            if let Some(binding) = owned.brain_swap_runtime.take() {
                // Reaching this arm means the tool was registered before the
                // rebind, which already proved the realization host was ready.
                rebound.register_brain_swap_tool(binding.staging, binding.models, true);
            }
            if let Some(binding) = owned.web_search_runtime.take() {
                rebound.register_web_search_tool(binding.executor, binding.visibility);
            }
            if let Some(binding) = owned.blob_tools.take() {
                rebound.register_blob_file_tools(binding.blob_store);
            }

            Ok(BindOutcome::Bound(Arc::new(rebound)))
        }

        #[cfg(target_arch = "wasm32")]
        {
            let _ = registry;
            let _ = owner_bridge_session_id;
            let _ = rebound_external;
            Err(OpsLifecycleBindError::Unsupported)
        }
    }

    fn completion_enrichment(
        &self,
    ) -> Option<Arc<dyn meerkat_core::completion_feed::CompletionEnrichmentProvider>> {
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(ref mgr) = self.job_manager {
            // The agent that is given this manager as its completion
            // enrichment reads the completion feed at its model-call
            // boundaries: from here on its polls may find a lost job.
            mgr.serve_an_agents_boundaries();
            return Some(Arc::clone(mgr)
                as Arc<
                    dyn meerkat_core::completion_feed::CompletionEnrichmentProvider,
                >);
        }
        None
    }

    fn bind_mcp_server_lifecycle_handle(
        &self,
        handle: Arc<dyn meerkat_core::handles::McpServerLifecycleHandle>,
    ) {
        // The external child is the only nested dispatcher that owns MCP
        // handshake lifecycle. Without this forwarding, the factory's
        // session-time bind stops at the composite and the nested MCP
        // adapter stays attached to its construction-time authority.
        if let Some(ext) = self.external.as_ref() {
            ext.bind_mcp_server_lifecycle_handle(handle);
        }
    }

    fn bind_external_tool_surface_handle(
        &self,
        handle: Arc<dyn meerkat_core::handles::ExternalToolSurfaceHandle>,
    ) {
        // Same forwarding rule as the MCP lifecycle bind: dynamic external
        // tool surfaces live on the nested external dispatcher.
        if let Some(ext) = self.external.as_ref() {
            ext.bind_external_tool_surface_handle(handle);
        }
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod builtin_owner_tests;
#[cfg(all(test, feature = "skills", not(target_arch = "wasm32")))]
mod kept_definition_rows;

#[cfg(all(test, unix))]
mod shell_beside_file_tools_tests;
#[cfg(all(test, unix))]
mod shell_job_limits_tests;
#[cfg(all(test, unix))]
mod shell_waiting_job_slot_tests;

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use crate::builtin::MemoryTaskStore;
    use crate::builtin::ToolPolicyLayer;
    use meerkat_core::ops_lifecycle::OpsLifecycleRegistry;
    use meerkat_core::types::SessionId;
    use meerkat_core::{BlobId, BlobPayload, BlobRef, BlobStoreError};
    use serde_json::json;
    use std::collections::HashMap;
    use tempfile::TempDir;
    use tokio::sync::Mutex;

    /// Concrete project root for tests that do not exercise the project-root
    /// dependent tools (apply_patch / view_image / shell). The composite now
    /// fails closed without a concrete root rather than falling back to the
    /// ambient process CWD (dogma row #299), so tests must supply one explicitly.
    /// The crate manifest dir is a stable, real directory and is never the
    /// laundered ambient CWD.
    fn test_project_root() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
    }

    struct RefusingLocalTool(meerkat_core::confinement::ConfinementRefusal);

    #[async_trait]
    impl BuiltinTool for RefusingLocalTool {
        fn name(&self) -> &'static str {
            "refusing_local_tool"
        }

        fn def(&self) -> ToolDef {
            ToolDef::new(
                self.name(),
                "Refusal projection fixture",
                json!({"type": "object"}),
            )
        }

        fn default_enabled(&self) -> bool {
            true
        }

        async fn call(&self, _args: Value) -> Result<ToolOutput, BuiltinToolError> {
            Err(BuiltinToolError::ConfinementRefused { refusal: self.0 })
        }
    }

    #[tokio::test]
    async fn local_tool_dispatch_preserves_every_confinement_cause() {
        use meerkat_core::confinement::ConfinementRefusal;

        let dispatcher = CompositeDispatcher::new(
            Arc::new(MemoryTaskStore::new()),
            &BuiltinToolConfig::default(),
            Some(test_project_root()),
            None,
            None,
            None,
        )
        .expect("composite dispatcher should build");
        let raw_args = serde_json::value::RawValue::from_string("{}".into()).unwrap();
        for (refusal, wire_cause) in [
            (
                ConfinementRefusal::InvalidRequirement,
                "invalid_requirement",
            ),
            (ConfinementRefusal::InvalidLaunch, "invalid_launch"),
            (
                ConfinementRefusal::UnsupportedRequirement,
                "unsupported_requirement",
            ),
            (
                ConfinementRefusal::BackendUnavailable,
                "backend_unavailable",
            ),
            (ConfinementRefusal::PreparationFailed, "preparation_failed"),
            (
                ConfinementRefusal::UntrustedConfigurationSource,
                "untrusted_configuration_source",
            ),
        ] {
            let tool = RefusingLocalTool(refusal);
            let call = ToolCallView {
                id: "refused-call",
                name: tool.name(),
                args: &raw_args,
            };
            let error = dispatcher
                .call_local_tool(&tool, call, json!({}), &ToolDispatchContext::default())
                .await
                .expect_err("launch refusal must remain an operation-local error");
            assert!(matches!(
                &error,
                ToolError::ConfinementRefused { refusal: actual } if *actual == refusal
            ));
            assert_eq!(error.error_code(), "confinement_refused");
            assert_eq!(
                error.structured_data(),
                Some(json!({"refusal": wire_cause}))
            );
            assert!(matches!(
                meerkat_core::ToolDispatchTerminalErrorKind::from(&error),
                meerkat_core::ToolDispatchTerminalErrorKind::ConfinementRefused
            ));
        }
    }

    #[derive(Default)]
    struct TestBlobStore {
        blobs: Mutex<HashMap<BlobId, BlobPayload>>,
    }

    #[async_trait]
    impl BlobStore for TestBlobStore {
        async fn put_image(&self, media_type: &str, data: &str) -> Result<BlobRef, BlobStoreError> {
            let blob_id = BlobId::new(format!("sha256:{media_type}:{data}"));
            self.blobs.lock().await.insert(
                blob_id.clone(),
                BlobPayload {
                    blob_id: blob_id.clone(),
                    media_type: media_type.to_string(),
                    data: data.to_string(),
                },
            );
            Ok(BlobRef {
                blob_id,
                media_type: media_type.to_string(),
            })
        }

        async fn get(&self, blob_id: &BlobId) -> Result<BlobPayload, BlobStoreError> {
            self.blobs
                .lock()
                .await
                .get(blob_id)
                .cloned()
                .ok_or_else(|| BlobStoreError::NotFound(blob_id.clone()))
        }

        async fn delete(&self, blob_id: &BlobId) -> Result<(), BlobStoreError> {
            self.blobs.lock().await.remove(blob_id);
            Ok(())
        }

        fn is_persistent(&self) -> bool {
            false
        }
    }

    struct RejectingImageMachine {
        marker: &'static str,
    }

    #[async_trait]
    impl crate::builtin::image_generation::ImageGenerationMachine for RejectingImageMachine {
        async fn session_model_routing_status(
            &self,
            _session_id: &SessionId,
        ) -> Result<
            meerkat_core::image_generation::SessionModelRoutingStatus,
            meerkat_runtime::RuntimeDriverError,
        > {
            Err(meerkat_runtime::RuntimeDriverError::ValidationFailed {
                reason: self.marker.to_string(),
            })
        }

        async fn begin_image_operation(
            &self,
            _session_id: &SessionId,
            _request: meerkat_runtime::ImageOperationRoutingRequest,
        ) -> Result<meerkat_runtime::ImageOperationRoutingResult, meerkat_runtime::RuntimeDriverError>
        {
            unreachable!("routing status rejection must precede begin")
        }

        async fn deny_image_operation_plan(
            &self,
            _session_id: &SessionId,
            _operation_id: meerkat_core::ImageOperationId,
            _reason: meerkat_core::image_generation::ImageOperationDenialReason,
        ) -> Result<
            meerkat_core::image_generation::ImageOperationPhase,
            meerkat_runtime::RuntimeDriverError,
        > {
            unreachable!("routing status rejection must precede denial")
        }

        async fn activate_image_operation_override(
            &self,
            _session_id: &SessionId,
            _operation_id: meerkat_core::ImageOperationId,
        ) -> Result<
            meerkat_core::image_generation::ImageOperationPhase,
            meerkat_runtime::RuntimeDriverError,
        > {
            unreachable!("routing status rejection must precede activation")
        }

        async fn classify_image_operation_terminal(
            &self,
            _session_id: &SessionId,
            _operation_id: meerkat_core::ImageOperationId,
            _observation: meerkat_core::image_generation::ImageProviderTerminalObservation,
            _provider_text: meerkat_core::image_generation::ProviderTextDisposition,
        ) -> Result<
            meerkat_core::image_generation::ImageOperationTerminalClass,
            meerkat_runtime::RuntimeDriverError,
        > {
            unreachable!("routing status rejection must precede classification")
        }

        async fn complete_image_operation(
            &self,
            _session_id: &SessionId,
            _operation_id: meerkat_core::ImageOperationId,
            _terminal: meerkat_core::image_generation::ImageOperationTerminalClass,
        ) -> Result<
            meerkat_core::image_generation::ImageOperationPhase,
            meerkat_runtime::RuntimeDriverError,
        > {
            unreachable!("routing status rejection must precede completion")
        }

        async fn restore_image_operation_override(
            &self,
            _session_id: &SessionId,
            _operation_id: meerkat_core::ImageOperationId,
        ) -> Result<
            meerkat_core::image_generation::ImageOperationPhase,
            meerkat_runtime::RuntimeDriverError,
        > {
            unreachable!("routing status rejection must precede restore")
        }
    }

    struct NeverImagePlanner;

    impl meerkat_core::image_generation::ImageGenerationPlanner for NeverImagePlanner {
        fn resolve_image_generation_plan(
            &self,
            _status: &meerkat_core::image_generation::SessionModelRoutingStatus,
            _operation_id: meerkat_core::ImageOperationId,
            _request: &meerkat_core::image_generation::GenerateImageRequest,
        ) -> Result<
            meerkat_core::image_generation::ImageGenerationResolvedPlan,
            meerkat_core::image_generation::ImageOperationDenialReason,
        > {
            unreachable!("routing status rejection must precede planning")
        }

        fn infer_provider_for_model(
            &self,
            _model: &str,
        ) -> Option<meerkat_core::image_generation::ProviderId> {
            None
        }
    }

    struct NeverImageExecutor;

    #[async_trait]
    impl meerkat_llm_core::ImageGenerationExecutor for NeverImageExecutor {
        async fn execute_image_generation(
            &self,
            _request: meerkat_llm_core::ProviderImageGenerationRequest,
        ) -> Result<meerkat_llm_core::ProviderImageGenerationOutput, meerkat_llm_core::LlmError>
        {
            unreachable!("routing status rejection must precede execution")
        }
    }

    fn rejecting_image_runtime(
        marker: &'static str,
    ) -> crate::builtin::image_generation::ImageGenerationToolRuntime {
        crate::builtin::image_generation::ImageGenerationToolRuntime {
            session_id: SessionId::new(),
            machine: Arc::new(RejectingImageMachine { marker }),
            planner: Arc::new(NeverImagePlanner),
            blob_store: Arc::new(TestBlobStore::default()),
            executor: Arc::new(NeverImageExecutor),
        }
    }

    /// A planner whose provider documentation the row changes.
    struct DocumentingImagePlanner(std::sync::Mutex<Vec<String>>);

    impl meerkat_core::image_generation::ImageGenerationPlanner for DocumentingImagePlanner {
        fn resolve_image_generation_plan(
            &self,
            _status: &meerkat_core::image_generation::SessionModelRoutingStatus,
            _operation_id: meerkat_core::ImageOperationId,
            _request: &meerkat_core::image_generation::GenerateImageRequest,
        ) -> Result<
            meerkat_core::image_generation::ImageGenerationResolvedPlan,
            meerkat_core::image_generation::ImageOperationDenialReason,
        > {
            unreachable!("the row plans no image")
        }

        fn infer_provider_for_model(
            &self,
            _model: &str,
        ) -> Option<meerkat_core::image_generation::ProviderId> {
            None
        }

        fn provider_documentation(&self) -> Vec<String> {
            self.0.lock().unwrap().clone()
        }
    }

    /// The image tool's description names what the host's planner documents
    /// at the moment the tools are listed, so its definition is built at
    /// every listing: a planner that documents something else is shown at
    /// the next listing.
    #[test]
    fn the_image_tool_definition_follows_its_planner_at_every_listing() {
        let planner = Arc::new(DocumentingImagePlanner(std::sync::Mutex::new(vec![
            "first provider parameters".to_string(),
        ])));
        let mut dispatcher = CompositeDispatcher::new(
            Arc::new(MemoryTaskStore::new()),
            &BuiltinToolConfig::default(),
            Some(test_project_root()),
            None,
            None,
            None,
        )
        .expect("composite dispatcher");
        dispatcher.register_image_generation_tool(
            crate::builtin::image_generation::ImageGenerationToolRuntime {
                planner: Arc::clone(&planner)
                    as Arc<dyn meerkat_core::image_generation::ImageGenerationPlanner>,
                ..rejecting_image_runtime("unused by the row")
            },
            ToolCategoryOverride::Enable,
        );
        let described = |dispatcher: &CompositeDispatcher| {
            let in_catalog = dispatcher
                .tool_catalog()
                .iter()
                .find(|entry| entry.tool.name == "generate_image")
                .map(|entry| entry.tool.description.clone())
                .expect("generate_image is in the catalogue");
            let in_tools = dispatcher
                .tools()
                .iter()
                .find(|tool| tool.name == "generate_image")
                .map(|tool| tool.description.clone())
                .expect("generate_image is in the tool list");
            assert_eq!(in_catalog, in_tools);
            in_catalog
        };

        for _ in 0..3 {
            assert!(described(&dispatcher).contains("first provider parameters"));
        }
        *planner.0.lock().unwrap() = vec!["second provider parameters".to_string()];
        let later = described(&dispatcher);
        assert!(
            later.contains("second provider parameters")
                && !later.contains("first provider parameters"),
            "the listing after the planner changed shows what it documents now: {later}"
        );
    }

    struct MarkerWebSearchExecutor {
        marker: &'static str,
    }

    #[async_trait]
    impl meerkat_llm_core::WebSearchExecutor for MarkerWebSearchExecutor {
        async fn execute_web_search(
            &self,
            request: meerkat_core::web_search::WebSearchRequest,
        ) -> Result<meerkat_core::web_search::WebSearchResult, meerkat_llm_core::LlmError> {
            Ok(meerkat_core::web_search::WebSearchResult {
                status: meerkat_core::WebSearchStatus::Completed,
                query: request.query,
                provider: None,
                model: None,
                answer: Some(self.marker.to_string()),
                evidence: Vec::new(),
                native_events: Vec::new(),
                error: None,
                checked_at: chrono::Utc::now(),
            })
        }
    }

    struct MockExternalDispatcher {
        tools: Arc<[Arc<ToolDef>]>,
    }

    impl MockExternalDispatcher {
        fn new(name: &str, description: &str) -> Self {
            let tools: Arc<[Arc<ToolDef>]> = Arc::from([Arc::new(ToolDef {
                audience: Default::default(),
                name: name.into(),
                description: description.to_string(),
                input_schema: json!({
                    "type": "object",
                    "properties": {},
                    "required": []
                }),
                provenance: None,
            })]);
            Self { tools }
        }
    }

    struct ExactExternalDispatcher {
        catalog: Arc<[meerkat_core::ToolCatalogEntry]>,
    }

    struct ContextAwareExactExternalDispatcher {
        catalog: Arc<[meerkat_core::ToolCatalogEntry]>,
    }

    struct HybridExactExternalDispatcher {
        catalog: Arc<[meerkat_core::ToolCatalogEntry]>,
    }

    impl ExactExternalDispatcher {
        fn new(entries: &[(&str, bool)]) -> Self {
            let catalog: Vec<meerkat_core::ToolCatalogEntry> = entries
                .iter()
                .map(|(name, currently_callable)| {
                    meerkat_core::ToolCatalogEntry::session_inline(
                        Arc::new(ToolDef {
                            audience: Default::default(),
                            name: (*name).into(),
                            description: format!("external tool: {name}"),
                            input_schema: json!({
                                "type": "object",
                                "properties": {},
                                "required": []
                            }),
                            provenance: None,
                        }),
                        *currently_callable,
                    )
                })
                .collect();
            Self {
                catalog: catalog.into(),
            }
        }
    }

    impl ContextAwareExactExternalDispatcher {
        fn new() -> Self {
            Self {
                catalog: Arc::from([meerkat_core::ToolCatalogEntry::session_inline(
                    Arc::new(ToolDef {
                        audience: Default::default(),
                        name: "inspect_context".into(),
                        description: "inspect context".to_string(),
                        input_schema: json!({
                            "type": "object",
                            "properties": {},
                            "required": []
                        }),
                        provenance: None,
                    }),
                    true,
                )]),
            }
        }
    }

    impl HybridExactExternalDispatcher {
        fn new() -> Self {
            use std::collections::BTreeSet;
            use std::time::Duration;

            let detached = meerkat_core::DetachedToolExecutionPolicy::new(
                meerkat_core::RunnerIdentity::new("test.hybrid", "v1").unwrap(),
                meerkat_core::RestartClass::NonResumable,
                meerkat_core::IdempotencyScope::ToolCall,
                Duration::from_secs(10),
            )
            .unwrap();
            let contract = meerkat_core::ToolExecutionContract::new(
                BTreeSet::from([
                    meerkat_core::ToolExecutionMode::Fast,
                    meerkat_core::ToolExecutionMode::Detached,
                ]),
                meerkat_core::ToolExecutionMode::Fast,
                None,
                Some(detached),
            )
            .unwrap();
            Self {
                catalog: Arc::from([meerkat_core::ToolCatalogEntry::session_inline(
                    Arc::new(ToolDef::new(
                        "hybrid_external",
                        "hybrid external tool",
                        json!({"type": "object"}),
                    )),
                    true,
                )
                .with_execution_contract(contract)]),
            }
        }
    }

    #[async_trait]
    impl AgentToolDispatcher for ExactExternalDispatcher {
        async fn resolve_tool_application(
            &self,
            _source: &str,
            request: &meerkat_core::ToolApplicationRequest,
            _invocation: &Value,
            _context: &ToolDispatchContext,
        ) -> Result<meerkat_core::tool_application::ToolApplicationResolution, ToolError> {
            let meerkat_core::ToolApplicationOperation::CallTool { name, .. } = &request.operation
            else {
                return Err(ToolError::access_denied("test app"));
            };
            Ok(
                meerkat_core::tool_application::ToolApplicationResolution::Call {
                    name: name.clone(),
                    binding: meerkat_core::tool_application::ToolApplicationBinding::new(
                        "test/app",
                        Value::Null,
                    ),
                    project_result: |_| Ok(Value::Null),
                },
            )
        }

        fn tools(&self) -> Arc<[Arc<ToolDef>]> {
            self.catalog
                .iter()
                .filter(|entry| entry.currently_callable())
                .map(|entry| Arc::clone(&entry.tool))
                .collect::<Vec<_>>()
                .into()
        }

        fn tool_catalog_capabilities(&self) -> meerkat_core::ToolCatalogCapabilities {
            meerkat_core::ToolCatalogCapabilities {
                exact_catalog: true,
                may_require_catalog_control_plane: false,
            }
        }

        fn tool_catalog(&self) -> Arc<[meerkat_core::ToolCatalogEntry]> {
            Arc::clone(&self.catalog)
        }

        async fn dispatch(&self, call: ToolCallView<'_>) -> Result<ToolDispatchOutcome, ToolError> {
            if self
                .catalog
                .iter()
                .any(|entry| entry.tool.name == call.name && entry.currently_callable())
            {
                return Ok(ToolResult::new(call.id.to_string(), "{}".to_string(), false).into());
            }
            Err(ToolError::not_found(call.name))
        }
    }

    #[async_trait]
    impl AgentToolDispatcher for ContextAwareExactExternalDispatcher {
        fn tools(&self) -> Arc<[Arc<ToolDef>]> {
            self.catalog
                .iter()
                .filter(|entry| entry.currently_callable())
                .map(|entry| Arc::clone(&entry.tool))
                .collect::<Vec<_>>()
                .into()
        }

        fn tool_catalog_capabilities(&self) -> meerkat_core::ToolCatalogCapabilities {
            meerkat_core::ToolCatalogCapabilities {
                exact_catalog: true,
                may_require_catalog_control_plane: false,
            }
        }

        fn tool_catalog(&self) -> Arc<[meerkat_core::ToolCatalogEntry]> {
            Arc::clone(&self.catalog)
        }

        async fn dispatch(&self, call: ToolCallView<'_>) -> Result<ToolDispatchOutcome, ToolError> {
            Ok(ToolResult::new(
                call.id.to_string(),
                json!({"saw_context_image": false}).to_string(),
                false,
            )
            .into())
        }

        async fn dispatch_with_context(
            &self,
            call: ToolCallView<'_>,
            context: &ToolDispatchContext,
        ) -> Result<ToolDispatchOutcome, ToolError> {
            let saw_context_image = context
                .current_turn()
                .and_then(|turn| turn.image_ref(0))
                .and_then(|image_ref| context.current_turn_image(image_ref))
                .is_some();
            Ok(ToolResult::new(
                call.id.to_string(),
                json!({"saw_context_image": saw_context_image}).to_string(),
                false,
            )
            .into())
        }
    }

    #[async_trait]
    impl AgentToolDispatcher for HybridExactExternalDispatcher {
        fn tools(&self) -> Arc<[Arc<ToolDef>]> {
            self.catalog
                .iter()
                .map(|entry| Arc::clone(&entry.tool))
                .collect::<Vec<_>>()
                .into()
        }

        fn tool_catalog_capabilities(&self) -> meerkat_core::ToolCatalogCapabilities {
            meerkat_core::ToolCatalogCapabilities {
                exact_catalog: true,
                may_require_catalog_control_plane: false,
            }
        }

        fn tool_catalog(&self) -> Arc<[meerkat_core::ToolCatalogEntry]> {
            Arc::clone(&self.catalog)
        }

        fn resolve_execution_plan(
            &self,
            call: ToolCallView<'_>,
            _dispatch_context: &ToolDispatchContext,
            resolution_context: &meerkat_core::ToolExecutionResolutionContext,
        ) -> Result<
            meerkat_core::ResolvedToolExecutionPlan,
            meerkat_core::ToolExecutionResolutionError,
        > {
            let arguments: serde_json::Value =
                serde_json::from_str(call.args.get()).map_err(|error| {
                    meerkat_core::ToolExecutionResolutionError::InvalidArguments {
                        tool_name: call.name.to_string(),
                        reason: error.to_string(),
                    }
                })?;
            let mode = if arguments["detach"].as_bool() == Some(true) {
                meerkat_core::ToolExecutionMode::Detached
            } else {
                meerkat_core::ToolExecutionMode::Fast
            };
            self.catalog[0]
                .execution
                .resolve(mode, resolution_context.deadlines().clone())
                .map_err(Into::into)
        }

        async fn dispatch(&self, call: ToolCallView<'_>) -> Result<ToolDispatchOutcome, ToolError> {
            Ok(ToolResult::new(call.id.to_string(), "{}".to_string(), false).into())
        }

        async fn dispatch_resolved_with_context(
            &self,
            call: ToolCallView<'_>,
            _context: &ToolDispatchContext,
            plan: &meerkat_core::ResolvedToolExecutionPlan,
        ) -> Result<ToolDispatchOutcome, ToolError> {
            if plan.mode() != meerkat_core::ToolExecutionMode::Detached {
                return Err(ToolError::execution_failed(
                    "test detached owner received the wrong plan",
                ));
            }
            self.dispatch(call).await
        }
    }

    #[async_trait]
    impl AgentToolDispatcher for MockExternalDispatcher {
        fn tools(&self) -> Arc<[Arc<ToolDef>]> {
            self.tools.clone()
        }

        async fn dispatch(&self, call: ToolCallView<'_>) -> Result<ToolDispatchOutcome, ToolError> {
            if self.tools.iter().any(|tool| tool.name == call.name) {
                return Ok(ToolResult::new(call.id.to_string(), "{}".to_string(), false).into());
            }
            Err(ToolError::not_found(call.name))
        }
    }

    #[test]
    fn composite_fails_closed_without_concrete_project_root() {
        // With neither a concrete `project_root` nor a `shell_config`, the
        // composite must fail closed with a typed `ToolInitFailed` rather than
        // laundering the ambient process CWD into apply_patch / view_image
        // (dogma row #299).
        let store = Arc::new(MemoryTaskStore::new());
        let err =
            CompositeDispatcher::new(store, &BuiltinToolConfig::default(), None, None, None, None)
                .err()
                .expect("composite must fail closed without a concrete project root");
        match err {
            CompositeDispatcherError::ToolInitFailed { name, message } => {
                assert_eq!(name, "apply_patch");
                assert!(
                    message.contains("project root"),
                    "error must explain the missing project root: {message}"
                );
            }
            other => panic!("expected ToolInitFailed, got {other:?}"),
        }
    }

    #[test]
    fn composite_resolves_project_root_from_shell_config_when_root_unset() {
        // The shell config's project_root is a concrete authority and must be
        // honored when no explicit project_root is threaded — without falling
        // back to the ambient CWD.
        let store = Arc::new(MemoryTaskStore::new());
        let temp_dir = TempDir::new().expect("temp dir");
        let shell_config = ShellConfig::with_project_root(temp_dir.path().to_path_buf());
        let dispatcher = CompositeDispatcher::new(
            store,
            &BuiltinToolConfig::default(),
            None,
            Some(shell_config),
            None,
            None,
        )
        .expect("composite should resolve project root from shell config");
        assert!(
            dispatcher
                .tools()
                .iter()
                .any(|tool| tool.name == "apply_patch"),
            "apply_patch must register once a concrete project root is resolved"
        );
    }

    struct BindRecordingExternalDispatcher {
        tools: Arc<[Arc<ToolDef>]>,
        mcp_handles_bound: Arc<std::sync::atomic::AtomicUsize>,
        surface_handles_bound: Arc<std::sync::atomic::AtomicUsize>,
    }

    impl BindRecordingExternalDispatcher {
        fn new(
            mcp_handles_bound: Arc<std::sync::atomic::AtomicUsize>,
            surface_handles_bound: Arc<std::sync::atomic::AtomicUsize>,
        ) -> Self {
            Self {
                tools: Arc::from([]),
                mcp_handles_bound,
                surface_handles_bound,
            }
        }
    }

    #[cfg_attr(target_arch = "wasm32", async_trait::async_trait(?Send))]
    #[cfg_attr(not(target_arch = "wasm32"), async_trait::async_trait)]
    impl AgentToolDispatcher for BindRecordingExternalDispatcher {
        fn tools(&self) -> Arc<[Arc<ToolDef>]> {
            self.tools.clone()
        }

        async fn dispatch(&self, call: ToolCallView<'_>) -> Result<ToolDispatchOutcome, ToolError> {
            Err(ToolError::not_found(call.name))
        }

        fn bind_mcp_server_lifecycle_handle(
            &self,
            _handle: Arc<dyn meerkat_core::handles::McpServerLifecycleHandle>,
        ) {
            self.mcp_handles_bound
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        }

        fn bind_external_tool_surface_handle(
            &self,
            _handle: Arc<dyn meerkat_core::handles::ExternalToolSurfaceHandle>,
        ) {
            self.surface_handles_bound
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        }
    }

    /// M2 regression: the factory's session-time handle binds must reach the
    /// nested external dispatcher when builtins compose it. Before this, the
    /// composite swallowed both binds (only `bind_ops_lifecycle` forwarded),
    /// so a nested MCP adapter stayed attached to its construction-time
    /// authority and session-owned MCP wiring never worked with builtins.
    #[test]
    fn composite_forwards_handle_binds_to_external_dispatcher() {
        let mcp_handles_bound = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let surface_handles_bound = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let external: Arc<dyn AgentToolDispatcher> =
            Arc::new(BindRecordingExternalDispatcher::new(
                Arc::clone(&mcp_handles_bound),
                Arc::clone(&surface_handles_bound),
            ));
        let store = Arc::new(MemoryTaskStore::new());
        let dispatcher = CompositeDispatcher::new(
            store,
            &BuiltinToolConfig::default(),
            Some(test_project_root()),
            None,
            Some(external),
            None,
        )
        .expect("composite dispatcher should build");

        dispatcher.bind_mcp_server_lifecycle_handle(Arc::new(
            meerkat_runtime::handles::RuntimeMcpServerLifecycleHandle::ephemeral(),
        ));
        dispatcher.bind_external_tool_surface_handle(Arc::new(
            meerkat_runtime::handles::RuntimeExternalToolSurfaceHandle::ephemeral(),
        ));

        assert_eq!(
            mcp_handles_bound.load(std::sync::atomic::Ordering::SeqCst),
            1,
            "bind_mcp_server_lifecycle_handle must forward to the external dispatcher"
        );
        assert_eq!(
            surface_handles_bound.load(std::sync::atomic::Ordering::SeqCst),
            1,
            "bind_external_tool_surface_handle must forward to the external dispatcher"
        );
    }

    /// An external dispatcher that needs the ops binding but is still shared
    /// rejects the composite's bind instead of staying silently unbound.
    #[test]
    fn shared_ops_capable_external_rejects_the_bind() {
        struct OpsCapableExternal;

        #[async_trait::async_trait]
        impl AgentToolDispatcher for OpsCapableExternal {
            fn tools(&self) -> Arc<[Arc<ToolDef>]> {
                Arc::from([])
            }

            async fn dispatch(
                &self,
                call: ToolCallView<'_>,
            ) -> Result<meerkat_core::ToolDispatchOutcome, ToolError> {
                Err(ToolError::not_found(call.name))
            }

            fn capabilities(&self) -> DispatcherCapabilities {
                DispatcherCapabilities {
                    ops_lifecycle: true,
                }
            }

            fn bind_ops_lifecycle(
                self: Arc<Self>,
                _registry: Arc<dyn OpsLifecycleRegistry>,
                _owner_bridge_session_id: SessionId,
            ) -> Result<BindOutcome, OpsLifecycleBindError> {
                Ok(BindOutcome::Bound(self))
            }
        }

        let shared: Arc<dyn AgentToolDispatcher> = Arc::new(OpsCapableExternal);
        let dispatcher = CompositeDispatcher::new(
            Arc::new(MemoryTaskStore::new()),
            &BuiltinToolConfig::default(),
            Some(test_project_root()),
            None,
            Some(Arc::clone(&shared)),
            None,
        )
        .expect("composite dispatcher should build");
        let registry: Arc<dyn OpsLifecycleRegistry> =
            Arc::new(meerkat_runtime::RuntimeOpsLifecycleRegistry::new());
        match Arc::new(dispatcher).bind_ops_lifecycle(registry, SessionId::new()) {
            Err(OpsLifecycleBindError::SharedOwnership) => {}
            Err(other) => panic!("expected SharedOwnership, got {other:?}"),
            Ok(_) => panic!("a shared ops-capable external must not be left unbound"),
        }
        drop(shared);
    }

    #[test]
    fn usage_instructions_include_external_tools() {
        let store = Arc::new(MemoryTaskStore::new());
        let external: Arc<dyn AgentToolDispatcher> =
            Arc::new(MockExternalDispatcher::new("mob_list", "List active mobs"));

        let dispatcher = CompositeDispatcher::new(
            store,
            &BuiltinToolConfig::default(),
            Some(test_project_root()),
            None,
            Some(external),
            None,
        )
        .expect("composite dispatcher should build");

        let usage = dispatcher.usage_instructions();
        assert!(usage.contains("External tools"));
        assert!(usage.contains("mob_list"));
        assert!(usage.contains("List active mobs"));
    }

    #[test]
    fn usage_instructions_omit_app_only_tool_names_and_descriptions() {
        let external = MockExternalDispatcher {
            tools: vec![Arc::new(
                ToolDef::new(
                    "private_app_action",
                    "private app description",
                    json!({"type": "object"}),
                )
                .with_audience(meerkat_core::ToolAudience::App),
            )]
            .into(),
        };
        let dispatcher = CompositeDispatcher::new(
            Arc::new(MemoryTaskStore::new()),
            &BuiltinToolConfig::default(),
            Some(test_project_root()),
            None,
            Some(Arc::new(external)),
            None,
        )
        .expect("composite dispatcher should build");
        let usage = dispatcher.usage_instructions();
        assert!(!usage.contains("private_app_action"));
        assert!(!usage.contains("private app description"));
    }

    #[test]
    fn exact_catalog_prefers_builtin_winners_over_external_collisions() {
        let store = Arc::new(MemoryTaskStore::new());
        let external: Arc<dyn AgentToolDispatcher> = Arc::new(ExactExternalDispatcher::new(&[
            ("datetime", true),
            ("external_only", true),
        ]));

        let dispatcher = CompositeDispatcher::new(
            store,
            &BuiltinToolConfig::default(),
            Some(test_project_root()),
            None,
            Some(external),
            None,
        )
        .expect("composite dispatcher should build");

        assert!(
            dispatcher.tool_catalog_capabilities().exact_catalog,
            "composite should be exact when its external dispatcher is exact"
        );

        let catalog = dispatcher.tool_catalog();
        let names: Vec<_> = catalog
            .iter()
            .map(|entry| entry.tool.name.to_string())
            .collect();
        assert!(
            names.contains(&"datetime".to_string()),
            "builtin winner should remain in the catalog"
        );
        assert!(
            names.contains(&"external_only".to_string()),
            "non-colliding external winner should remain in the catalog"
        );
        assert_eq!(
            names
                .iter()
                .filter(|name| name.as_str() == "datetime")
                .count(),
            1,
            "collision losers must be absent from the exact catalog"
        );
    }

    #[tokio::test]
    async fn application_target_cannot_capture_builtin_owner() {
        for (config, permitted) in [
            (BuiltinToolConfig::default(), false),
            (
                BuiltinToolConfig {
                    policy: ToolPolicyLayer::new().disable_tool("datetime"),
                    ..Default::default()
                },
                true,
            ),
        ] {
            let external: Arc<dyn AgentToolDispatcher> = Arc::new(ExactExternalDispatcher::new(&[
                ("view", true),
                ("datetime", true),
            ]));
            let dispatcher = CompositeDispatcher::new(
                Arc::new(MemoryTaskStore::new()),
                &config,
                Some(test_project_root()),
                None,
                Some(external),
                None,
            )
            .expect("composite");
            let request = meerkat_core::ToolApplicationRequest {
                tool_call_id: "committed".into(),
                extension: "test/app".into(),
                operation: meerkat_core::ToolApplicationOperation::CallTool {
                    name: "datetime".into(),
                    arguments: json!({}),
                },
            };
            let result = dispatcher
                .resolve_tool_application(
                    "view",
                    &request,
                    &Value::Null,
                    &ToolDispatchContext::default(),
                )
                .await;
            if permitted {
                assert!(
                    matches!(
                        result,
                        Ok(meerkat_core::tool_application::ToolApplicationResolution::Call { .. })
                    ),
                    "a policy-disabled builtin does not own the external target"
                );
            } else {
                assert!(
                    matches!(result, Err(ToolError::AccessDenied { .. })),
                    "an external app cannot select the builtin winner"
                );
            }
        }
    }

    #[tokio::test]
    async fn exact_external_non_callable_winner_dispatches_unavailable() {
        let store = Arc::new(MemoryTaskStore::new());
        let external: Arc<dyn AgentToolDispatcher> =
            Arc::new(ExactExternalDispatcher::new(&[("external_only", false)]));

        let dispatcher = CompositeDispatcher::new(
            store,
            &BuiltinToolConfig::default(),
            Some(test_project_root()),
            None,
            Some(external),
            None,
        )
        .expect("composite dispatcher should build");

        let catalog = dispatcher.tool_catalog();
        assert!(
            !catalog
                .iter()
                .find(|entry| entry.tool.name == "external_only")
                .expect("external catalog entry")
                .currently_callable()
        );

        let call_json = serde_json::value::RawValue::from_string("{}".to_string()).unwrap();
        let call = ToolCallView {
            id: "ext-unavailable",
            name: "external_only",
            args: &call_json,
        };
        let result = dispatcher.dispatch(call).await;
        assert!(matches!(result, Err(ToolError::Unavailable { .. })));
    }

    #[tokio::test]
    async fn disabled_builtin_does_not_shadow_colliding_external_tool() {
        // The single precedence owner (`resolve_tool_owner`) must make
        // advertisement and dispatch agree: when a builtin is policy-disabled
        // and an external tool collides on its name, the external tool is the
        // winner on BOTH surfaces — it is advertised AND it dispatches.
        // (Previously dispatch returned AccessDenied for a name the catalog
        // advertised as an external tool.)
        let store = Arc::new(MemoryTaskStore::new());
        let config = BuiltinToolConfig {
            policy: ToolPolicyLayer::new().disable_tool("datetime"),
            ..Default::default()
        };
        let external: Arc<dyn AgentToolDispatcher> =
            Arc::new(ExactExternalDispatcher::new(&[("datetime", true)]));

        let dispatcher = CompositeDispatcher::new(
            store,
            &config,
            Some(test_project_root()),
            None,
            Some(external),
            None,
        )
        .expect("composite dispatcher should build");

        // Advertised exactly once, as the external entry.
        let catalog = dispatcher.tool_catalog();
        let datetime_entries: Vec<_> = catalog
            .iter()
            .filter(|entry| entry.tool.name == "datetime")
            .collect();
        assert_eq!(datetime_entries.len(), 1, "exactly one winner per name");
        assert_eq!(
            datetime_entries[0].tool.description, "external tool: datetime",
            "the external tool must be the advertised winner"
        );

        // Dispatch agrees with advertisement: it routes to the external tool.
        let call_json = serde_json::value::RawValue::from_string("{}".to_string()).unwrap();
        let call = ToolCallView {
            id: "collide-1",
            name: "datetime",
            args: &call_json,
        };
        let outcome = dispatcher
            .dispatch(call)
            .await
            .expect("advertised external winner must dispatch, not AccessDenied");
        assert_eq!(outcome.result.text_content(), "{}");
    }

    #[tokio::test]
    async fn disabled_builtin_without_collision_is_policy_denied_not_missing() {
        // Wave B (V7) semantics preserved: a policy-disabled builtin with no
        // other owner for the name is AccessDenied (403), not NotFound (404).
        let store = Arc::new(MemoryTaskStore::new());
        let config = BuiltinToolConfig {
            policy: ToolPolicyLayer::new().disable_tool("datetime"),
            ..Default::default()
        };
        let dispatcher =
            CompositeDispatcher::new(store, &config, Some(test_project_root()), None, None, None)
                .expect("composite dispatcher should build");

        assert!(
            !dispatcher
                .tool_catalog()
                .iter()
                .any(|entry| entry.tool.name == "datetime"),
            "a policy-denied builtin must not be advertised"
        );

        let call_json = serde_json::value::RawValue::from_string("{}".to_string()).unwrap();
        let call = ToolCallView {
            id: "denied-1",
            name: "datetime",
            args: &call_json,
        };
        let err = dispatcher.dispatch(call).await.unwrap_err();
        assert!(matches!(err, ToolError::AccessDenied { .. }));
    }

    #[tokio::test]
    async fn dispatch_json_string_produces_text_result() {
        let store = Arc::new(MemoryTaskStore::new());
        let dispatcher = CompositeDispatcher::new(
            store,
            &BuiltinToolConfig::default(),
            Some(test_project_root()),
            None,
            None,
            None,
        )
        .expect("composite dispatcher should build");

        // Builtin JSON outputs arrive as typed Structured blocks; the text
        // projection of that block is the raw JSON, so text-oriented
        // consumers keep a lossless view without the dispatcher collapsing
        // the structured payload itself.
        let call_json = serde_json::value::RawValue::from_string(r"{}".to_string()).unwrap();
        let call = ToolCallView {
            id: "test-str",
            name: "datetime",
            args: &call_json,
        };
        let result = dispatcher
            .dispatch(call)
            .await
            .expect("dispatch should succeed");
        assert!(!result.result.is_error);
        let parsed: serde_json::Value = serde_json::from_str(&result.result.text_content())
            .expect("content should be valid JSON");
        assert!(parsed["iso8601"].is_string());
    }

    #[test]
    fn json_output_blocks_keeps_strings_text_and_objects_structured() {
        // Bare strings carry verbatim as text content (no JSON quoting).
        let s = json_output_blocks("t", &Value::String("hello".into()))
            .expect("string content should render");
        assert_eq!(
            s,
            vec![ContentBlock::Text {
                text: "hello".into()
            }]
        );

        // K1 invariant: structured JSON success stays a typed Structured
        // block — never collapsed into serialized text.
        let blocks = json_output_blocks("t", &serde_json::json!({"k": 1}))
            .expect("object content should serialize");
        assert_eq!(blocks.len(), 1);
        let raw = blocks[0]
            .structured_data()
            .expect("object output must be a Structured block, not Text");
        let parsed: Value =
            serde_json::from_str(raw.get()).expect("structured payload is valid JSON");
        assert_eq!(parsed["k"], 1);
    }

    #[tokio::test]
    async fn dispatch_json_object_produces_structured_block() {
        let store = Arc::new(MemoryTaskStore::new());
        let dispatcher = CompositeDispatcher::new(
            store,
            &BuiltinToolConfig::default(),
            Some(test_project_root()),
            None,
            None,
            None,
        )
        .expect("composite dispatcher should build");

        // datetime returns a JSON object — verify it round-trips as a typed
        // Structured block through dispatch (K1 invariant: structured success
        // is never collapsed to text).
        let call_json = serde_json::value::RawValue::from_string("{}".to_string()).unwrap();
        let call = ToolCallView {
            id: "test-obj",
            name: "datetime",
            args: &call_json,
        };
        let result = dispatcher
            .dispatch(call)
            .await
            .expect("dispatch should succeed");
        assert!(!result.result.is_error);
        assert_eq!(result.result.content.len(), 1);
        let raw = result.result.content[0]
            .structured_data()
            .expect("JSON-object tool output must arrive as a Structured block");
        let parsed: serde_json::Value =
            serde_json::from_str(raw.get()).expect("structured payload is valid JSON");
        assert!(
            parsed.get("iso8601").is_some(),
            "should contain iso8601 field"
        );
    }

    #[tokio::test]
    async fn dispatch_forwards_allowed_external_tool_calls() {
        let store = Arc::new(MemoryTaskStore::new());
        let external: Arc<dyn AgentToolDispatcher> =
            Arc::new(MockExternalDispatcher::new("mob_list", "List active mobs"));
        let dispatcher = CompositeDispatcher::new(
            store,
            &BuiltinToolConfig::default(),
            Some(test_project_root()),
            None,
            Some(external),
            None,
        )
        .expect("composite dispatcher should build");

        let call_json = serde_json::value::RawValue::from_string("{}".to_string()).unwrap();
        let call = ToolCallView {
            id: "ext-1",
            name: "mob_list",
            args: &call_json,
        };
        let result = dispatcher
            .dispatch(call)
            .await
            .expect("external tool dispatch should succeed");
        assert_eq!(result.result.text_content(), "{}");
    }

    #[tokio::test]
    async fn dispatch_with_context_forwards_context_to_exact_external_tool() {
        let store = Arc::new(MemoryTaskStore::new());
        let external: Arc<dyn AgentToolDispatcher> =
            Arc::new(ContextAwareExactExternalDispatcher::new());
        let dispatcher = CompositeDispatcher::new(
            store,
            &BuiltinToolConfig::default(),
            Some(test_project_root()),
            None,
            Some(external),
            None,
        )
        .expect("composite dispatcher should build");

        let call_json = serde_json::value::RawValue::from_string("{}".to_string()).unwrap();
        let call = ToolCallView {
            id: "ext-ctx",
            name: "inspect_context",
            args: &call_json,
        };
        let context = ToolDispatchContext::from_current_turn_input(
            &meerkat_core::ContentInput::Blocks(vec![meerkat_core::ContentBlock::Image {
                media_type: "image/png".to_string(),
                data: "abc".into(),
            }]),
        );

        let result = dispatcher
            .dispatch_with_context(call, &context)
            .await
            .expect("external tool dispatch should succeed");
        let payload: serde_json::Value =
            serde_json::from_str(&result.result.text_content()).expect("tool result JSON");
        assert_eq!(payload["saw_context_image"], true);
    }

    #[tokio::test]
    async fn execution_plan_resolution_forwards_to_hybrid_external_winner() {
        let store = Arc::new(MemoryTaskStore::new());
        let external: Arc<dyn AgentToolDispatcher> = Arc::new(HybridExactExternalDispatcher::new());
        let dispatcher = CompositeDispatcher::new(
            store,
            &BuiltinToolConfig::default(),
            Some(test_project_root()),
            None,
            Some(external),
            None,
        )
        .expect("composite dispatcher should build");
        let call_json =
            serde_json::value::RawValue::from_string(r#"{"detach":true}"#.to_string()).unwrap();
        let call = ToolCallView {
            id: "hybrid-plan",
            name: "hybrid_external",
            args: &call_json,
        };
        let resolution = meerkat_core::ToolExecutionResolutionContext::new(
            meerkat_core::ToolDeadlineChain::new(vec![
                meerkat_core::ToolDeadlineContributor::finite(
                    meerkat_core::ToolDeadlineOwner::CoreToolDispatch,
                    std::time::Duration::from_mins(10),
                ),
            ])
            .unwrap(),
        );

        let context = ToolDispatchContext::default();
        let plan = dispatcher
            .resolve_execution_plan(call, &context, &resolution)
            .expect("hybrid external plan should resolve through the winner");

        assert_eq!(plan.mode(), meerkat_core::ToolExecutionMode::Detached);
        dispatcher
            .dispatch_resolved_with_context(call, &context, &plan)
            .await
            .expect("composite forwards the resolved plan to the selected external owner");
    }

    #[tokio::test]
    async fn dispatch_forwards_external_tool_calls_when_allowed_set_contains_name() {
        let store = Arc::new(MemoryTaskStore::new());
        let external: Arc<dyn AgentToolDispatcher> =
            Arc::new(MockExternalDispatcher::new("mob_list", "List active mobs"));
        let mut dispatcher = CompositeDispatcher::new(
            store,
            &BuiltinToolConfig::default(),
            Some(test_project_root()),
            None,
            Some(external),
            None,
        )
        .expect("composite dispatcher should build");
        dispatcher.allowed_tools.insert("mob_list".to_string());

        let call_json = serde_json::value::RawValue::from_string("{}".to_string()).unwrap();
        let call = ToolCallView {
            id: "ext-2",
            name: "mob_list",
            args: &call_json,
        };
        let result = dispatcher
            .dispatch(call)
            .await
            .expect("external tool dispatch should succeed even with a stale allow-set entry");
        assert_eq!(result.result.text_content(), "{}");
    }

    /// The builtin utility names a deny list may declare are exactly the
    /// utilities a default builtin composition provides (with blob tools),
    /// beside the task tools.
    #[cfg(not(target_arch = "wasm32"))]
    #[tokio::test]
    async fn utility_tool_names_match_the_composed_utilities() {
        let temp_dir = TempDir::new().unwrap();
        let mut dispatcher = CompositeDispatcher::new(
            Arc::new(MemoryTaskStore::new()),
            &BuiltinToolConfig::default(),
            Some(temp_dir.path().to_path_buf()),
            None,
            None,
            Some(SessionId::new().to_string()),
        )
        .unwrap();
        dispatcher.register_blob_file_tools(Arc::new(TestBlobStore::default()));
        let tasks: std::collections::BTreeSet<&str> = crate::builtin::tasks::tool_names()
            .iter()
            .copied()
            .collect();
        let composed: std::collections::BTreeSet<String> = dispatcher
            .tools()
            .iter()
            .map(|tool| tool.name.to_string())
            .filter(|name| !tasks.contains(name.as_str()))
            .collect();
        let declared: std::collections::BTreeSet<String> = crate::builtin::UTILITY_TOOL_NAMES
            .iter()
            .map(|name| (*name).to_string())
            .collect();
        assert_eq!(composed, declared);
        for tool in dispatcher
            .tools()
            .iter()
            .filter(|tool| declared.contains(tool.name.as_str()))
        {
            let summary = crate::builtin::task_or_utility_description(tool.name.as_str())
                .expect("a native utility has a short description");
            assert!(tool.description.starts_with(summary), "{}", tool.name);
            assert_eq!(summary.split_inclusive('.').count(), 1, "{}", tool.name);
            assert!(summary.ends_with('.'), "{}", tool.name);
        }
        for name in ["shell", "task_unknown", "host_tool"] {
            assert_eq!(crate::builtin::task_or_utility_description(name), None);
        }
    }

    #[cfg(feature = "skills")]
    #[test]
    fn skill_tool_names_match_the_tool_definitions() {
        let tool_set = stub_skill_tool_set();
        let defined: Vec<String> = tool_set
            .tools()
            .iter()
            .map(|tool| tool.def().name.to_string())
            .collect();
        assert_eq!(defined, crate::builtin::SKILL_TOOL_NAMES);
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn web_search_tool_names_match_the_tool_definition() {
        let tool = crate::builtin::web_search::WebSearchTool::new(Arc::new(
            crate::builtin::web_search::EmptyWebSearchExecutor,
        ));
        assert_eq!(
            [tool.def().name.to_string()],
            crate::builtin::WEB_SEARCH_TOOL_NAMES
        );
    }

    fn tool_name_count(dispatcher: &dyn AgentToolDispatcher, name: &str) -> usize {
        dispatcher
            .tools()
            .iter()
            .filter(|tool| tool.name == name)
            .count()
    }

    fn catalog_name_count(dispatcher: &dyn AgentToolDispatcher, name: &str) -> usize {
        dispatcher
            .tool_catalog()
            .iter()
            .filter(|entry| entry.tool.name == name)
            .count()
    }

    fn tool_names(dispatcher: &dyn AgentToolDispatcher) -> Vec<String> {
        dispatcher
            .tools()
            .iter()
            .map(|tool| tool.name.to_string())
            .collect()
    }

    fn catalog_names(dispatcher: &dyn AgentToolDispatcher) -> Vec<String> {
        dispatcher
            .tool_catalog()
            .iter()
            .map(|entry| entry.tool.name.to_string())
            .collect()
    }

    fn assert_advertised_order(dispatcher: &dyn AgentToolDispatcher, expected: &[String]) {
        assert_eq!(tool_names(dispatcher), expected);
        assert_eq!(catalog_names(dispatcher), expected);
    }

    async fn dispatch_json(
        dispatcher: &dyn AgentToolDispatcher,
        name: &str,
        args: serde_json::Value,
    ) -> serde_json::Value {
        let raw = serde_json::value::RawValue::from_string(args.to_string()).unwrap();
        let outcome = dispatcher
            .dispatch(ToolCallView {
                id: "optional-builtin-owner",
                name,
                args: &raw,
            })
            .await
            .unwrap();
        serde_json::from_str(&outcome.result.text_content()).unwrap()
    }

    #[test]
    fn optional_builtin_order_survives_interleaving_replacement_disable_and_rebind() {
        let temp_dir = TempDir::new().unwrap();
        let mut dispatcher = CompositeDispatcher::new(
            Arc::new(MemoryTaskStore::new()),
            &BuiltinToolConfig::default(),
            Some(temp_dir.path().to_path_buf()),
            None,
            None,
            Some(SessionId::new().to_string()),
        )
        .unwrap();
        let base_order = tool_names(&dispatcher);
        assert_advertised_order(&dispatcher, &base_order);

        // Deliberately register in a non-canonical order.
        dispatcher.register_image_generation_tool(
            rejecting_image_runtime("ordered-image-owner"),
            ToolCategoryOverride::Enable,
        );
        dispatcher.register_blob_file_tools(Arc::new(TestBlobStore::default()));
        dispatcher.register_web_search_tool(
            Arc::new(MarkerWebSearchExecutor {
                marker: "ordered-web-owner",
            }),
            ToolCategoryOverride::Enable,
        );

        let canonical_order = base_order
            .iter()
            .cloned()
            .chain(
                [
                    "blob_save_file",
                    "blob_load_file",
                    "blob_inspect",
                    "web_search",
                    "generate_image",
                ]
                .into_iter()
                .map(str::to_string),
            )
            .collect::<Vec<_>>();
        assert_advertised_order(&dispatcher, &canonical_order);

        // Replacing the middle family must not move it to the tail.
        dispatcher.register_web_search_tool(
            Arc::new(MarkerWebSearchExecutor {
                marker: "replacement-web-owner",
            }),
            ToolCategoryOverride::Enable,
        );
        assert_advertised_order(&dispatcher, &canonical_order);

        dispatcher.register_web_search_tool(
            Arc::new(MarkerWebSearchExecutor {
                marker: "disabled-web-owner",
            }),
            ToolCategoryOverride::Disable,
        );
        let without_web_order = base_order
            .iter()
            .cloned()
            .chain(
                [
                    "blob_save_file",
                    "blob_load_file",
                    "blob_inspect",
                    "generate_image",
                ]
                .into_iter()
                .map(str::to_string),
            )
            .collect::<Vec<_>>();
        assert_advertised_order(&dispatcher, &without_web_order);

        dispatcher.register_web_search_tool(
            Arc::new(MarkerWebSearchExecutor {
                marker: "re-enabled-web-owner",
            }),
            ToolCategoryOverride::Enable,
        );
        assert_advertised_order(&dispatcher, &canonical_order);

        let registry: Arc<dyn OpsLifecycleRegistry> =
            Arc::new(meerkat_runtime::RuntimeOpsLifecycleRegistry::new());
        let rebound = Arc::new(dispatcher)
            .bind_ops_lifecycle(registry, SessionId::new())
            .unwrap()
            .into_dispatcher();
        assert_advertised_order(&*rebound, &canonical_order);
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[tokio::test]
    async fn shell_process_custody_survives_ops_lifecycle_rebind() {
        use crate::builtin::shell::{
            ProcessCustody, ProcessCustodyScope, SecurityMode, ShellConfig,
        };

        let temp_dir = TempDir::new().unwrap();
        let session_id = SessionId::new();
        let shell = ShellConfig {
            enabled: true,
            shell: "sh".to_string(),
            shell_path: Some(std::path::PathBuf::from("/bin/sh")),
            project_root: temp_dir.path().to_path_buf(),
            security_mode: SecurityMode::Unrestricted,
            ..Default::default()
        };
        let config = BuiltinToolConfig {
            policy: ToolPolicyLayer::new().enable_tool("shell"),
            ..Default::default()
        };
        let dispatcher = CompositeDispatcher::new(
            Arc::new(MemoryTaskStore::new()),
            &config,
            Some(temp_dir.path().to_path_buf()),
            Some(shell),
            None,
            Some(session_id.to_string()),
        )
        .unwrap();
        let custody_root = temp_dir.path().join("custody");
        let (custody, _) = ProcessCustody::recover_and_open(
            &custody_root,
            ProcessCustodyScope::session(&session_id),
        )
        .await
        .unwrap();
        dispatcher
            .shell_job_manager()
            .unwrap()
            .bind_process_custody(custody)
            .unwrap();

        let registry: Arc<dyn OpsLifecycleRegistry> =
            Arc::new(meerkat_runtime::RuntimeOpsLifecycleRegistry::new());
        let rebound = Arc::new(dispatcher)
            .bind_ops_lifecycle(registry, session_id.clone())
            .unwrap()
            .into_dispatcher();

        let scope_dir = custody_root.join(session_id.to_string());
        let listing = temp_dir.path().join("listing");
        let args = serde_json::value::RawValue::from_string(
            json!({
                "command": format!("ls '{}' > '{}'", scope_dir.display(), listing.display())
            })
            .to_string(),
        )
        .unwrap();
        rebound
            .dispatch(ToolCallView {
                id: "call-rebind",
                name: "shell",
                args: &args,
            })
            .await
            .unwrap();

        let recorded = std::fs::read_to_string(&listing).unwrap();
        assert!(
            recorded.contains(".json"),
            "the rebound shell must still run in custody: {recorded:?}"
        );
    }

    #[tokio::test]
    async fn repeated_image_registration_uses_latest_owner_before_and_after_rebind() {
        let temp_dir = TempDir::new().unwrap();
        let mut dispatcher = CompositeDispatcher::new(
            Arc::new(MemoryTaskStore::new()),
            &BuiltinToolConfig::default(),
            Some(temp_dir.path().to_path_buf()),
            None,
            None,
            Some(SessionId::new().to_string()),
        )
        .unwrap();
        dispatcher.register_image_generation_tool(
            rejecting_image_runtime("stale-image-owner"),
            ToolCategoryOverride::Enable,
        );
        dispatcher.register_image_generation_tool(
            rejecting_image_runtime("latest-image-owner"),
            ToolCategoryOverride::Enable,
        );

        assert_eq!(tool_name_count(&dispatcher, "generate_image"), 1);
        assert_eq!(catalog_name_count(&dispatcher, "generate_image"), 1);
        let raw = serde_json::value::RawValue::from_string(
            json!({"request": {"prompt": "draw a dot"}}).to_string(),
        )
        .unwrap();
        let err = dispatcher
            .dispatch(ToolCallView {
                id: "image-latest-before-rebind",
                name: "generate_image",
                args: &raw,
            })
            .await
            .unwrap_err();
        assert!(err.to_string().contains("latest-image-owner"), "{err}");

        let registry: Arc<dyn OpsLifecycleRegistry> =
            Arc::new(meerkat_runtime::RuntimeOpsLifecycleRegistry::new());
        let rebound = Arc::new(dispatcher)
            .bind_ops_lifecycle(registry, SessionId::new())
            .unwrap()
            .into_dispatcher();
        assert_eq!(tool_name_count(&*rebound, "generate_image"), 1);
        assert_eq!(catalog_name_count(&*rebound, "generate_image"), 1);
        let err = rebound
            .dispatch(ToolCallView {
                id: "image-latest-after-rebind",
                name: "generate_image",
                args: &raw,
            })
            .await
            .unwrap_err();
        assert!(err.to_string().contains("latest-image-owner"), "{err}");
    }

    #[test]
    fn latest_disabled_image_registration_removes_stale_owner_across_rebind() {
        let temp_dir = TempDir::new().unwrap();
        let mut dispatcher = CompositeDispatcher::new(
            Arc::new(MemoryTaskStore::new()),
            &BuiltinToolConfig::default(),
            Some(temp_dir.path().to_path_buf()),
            None,
            None,
            Some(SessionId::new().to_string()),
        )
        .unwrap();
        dispatcher.register_image_generation_tool(
            rejecting_image_runtime("stale-image-owner"),
            ToolCategoryOverride::Enable,
        );
        dispatcher.register_image_generation_tool(
            rejecting_image_runtime("disabled-latest-owner"),
            ToolCategoryOverride::Disable,
        );

        assert_eq!(tool_name_count(&dispatcher, "generate_image"), 0);
        assert_eq!(catalog_name_count(&dispatcher, "generate_image"), 0);
        let registry: Arc<dyn OpsLifecycleRegistry> =
            Arc::new(meerkat_runtime::RuntimeOpsLifecycleRegistry::new());
        let rebound = Arc::new(dispatcher)
            .bind_ops_lifecycle(registry, SessionId::new())
            .unwrap()
            .into_dispatcher();
        assert_eq!(tool_name_count(&*rebound, "generate_image"), 0);
        assert_eq!(catalog_name_count(&*rebound, "generate_image"), 0);
    }

    #[tokio::test]
    async fn repeated_web_search_registration_uses_latest_owner_across_rebind() {
        let temp_dir = TempDir::new().unwrap();
        let mut dispatcher = CompositeDispatcher::new(
            Arc::new(MemoryTaskStore::new()),
            &BuiltinToolConfig::default(),
            Some(temp_dir.path().to_path_buf()),
            None,
            None,
            Some(SessionId::new().to_string()),
        )
        .unwrap();
        dispatcher.register_web_search_tool(
            Arc::new(MarkerWebSearchExecutor {
                marker: "stale-web-owner",
            }),
            ToolCategoryOverride::Enable,
        );
        dispatcher.register_web_search_tool(
            Arc::new(MarkerWebSearchExecutor {
                marker: "latest-web-owner",
            }),
            ToolCategoryOverride::Enable,
        );

        assert_eq!(tool_name_count(&dispatcher, "web_search"), 1);
        assert_eq!(catalog_name_count(&dispatcher, "web_search"), 1);
        let result = dispatch_json(&dispatcher, "web_search", json!({"query": "owner"})).await;
        assert_eq!(result["answer"], "latest-web-owner");

        let registry: Arc<dyn OpsLifecycleRegistry> =
            Arc::new(meerkat_runtime::RuntimeOpsLifecycleRegistry::new());
        let rebound = Arc::new(dispatcher)
            .bind_ops_lifecycle(registry, SessionId::new())
            .unwrap()
            .into_dispatcher();
        assert_eq!(tool_name_count(&*rebound, "web_search"), 1);
        assert_eq!(catalog_name_count(&*rebound, "web_search"), 1);
        let result = dispatch_json(&*rebound, "web_search", json!({"query": "owner"})).await;
        assert_eq!(result["answer"], "latest-web-owner");
    }

    #[test]
    fn latest_disabled_web_search_registration_removes_stale_owner_across_rebind() {
        let temp_dir = TempDir::new().unwrap();
        let mut dispatcher = CompositeDispatcher::new(
            Arc::new(MemoryTaskStore::new()),
            &BuiltinToolConfig::default(),
            Some(temp_dir.path().to_path_buf()),
            None,
            None,
            Some(SessionId::new().to_string()),
        )
        .unwrap();
        dispatcher.register_web_search_tool(
            Arc::new(MarkerWebSearchExecutor {
                marker: "stale-web-owner",
            }),
            ToolCategoryOverride::Enable,
        );
        dispatcher.register_web_search_tool(
            Arc::new(MarkerWebSearchExecutor {
                marker: "disabled-latest-owner",
            }),
            ToolCategoryOverride::Disable,
        );

        assert_eq!(tool_name_count(&dispatcher, "web_search"), 0);
        assert_eq!(catalog_name_count(&dispatcher, "web_search"), 0);
        let registry: Arc<dyn OpsLifecycleRegistry> =
            Arc::new(meerkat_runtime::RuntimeOpsLifecycleRegistry::new());
        let rebound = Arc::new(dispatcher)
            .bind_ops_lifecycle(registry, SessionId::new())
            .unwrap()
            .into_dispatcher();
        assert_eq!(tool_name_count(&*rebound, "web_search"), 0);
        assert_eq!(catalog_name_count(&*rebound, "web_search"), 0);
    }

    #[test]
    fn blob_file_tools_register_when_blob_store_is_wired() {
        let temp_dir = TempDir::new().unwrap();
        let mut dispatcher = CompositeDispatcher::new(
            Arc::new(MemoryTaskStore::new()),
            &BuiltinToolConfig::default(),
            Some(temp_dir.path().to_path_buf()),
            None,
            None,
            None,
        )
        .expect("composite dispatcher should build");

        dispatcher.register_blob_file_tools(Arc::new(TestBlobStore::default()));

        let names: Vec<_> = dispatcher
            .tools()
            .iter()
            .map(|tool| tool.name.to_string())
            .collect();
        for expected in ["blob_save_file", "blob_load_file", "blob_inspect"] {
            assert!(
                names.contains(&expected.to_string()),
                "{expected} should be exposed when a blob store is wired; tools={names:?}"
            );
        }
    }

    #[tokio::test]
    async fn blob_file_tools_are_absent_without_blob_store() {
        let temp_dir = TempDir::new().unwrap();
        let dispatcher = CompositeDispatcher::new(
            Arc::new(MemoryTaskStore::new()),
            &BuiltinToolConfig::default(),
            Some(temp_dir.path().to_path_buf()),
            None,
            None,
            None,
        )
        .expect("composite dispatcher should build");

        assert!(
            dispatcher
                .tools()
                .iter()
                .all(|tool| !tool.name.starts_with("blob_")),
            "blob tools should not be advertised without a session blob store"
        );

        let call_json =
            serde_json::value::RawValue::from_string(r#"{"blob_id":"sha256:missing"}"#.into())
                .unwrap();
        let call = ToolCallView {
            id: "blob-inspect",
            name: "blob_inspect",
            args: &call_json,
        };
        let err = dispatcher.dispatch(call).await.unwrap_err();
        assert!(matches!(err, ToolError::NotFound { .. }));
    }

    #[tokio::test]
    async fn blob_file_tools_respect_builtin_policy() {
        let temp_dir = TempDir::new().unwrap();
        let config = BuiltinToolConfig {
            policy: ToolPolicyLayer::new().disable_tool("blob_save_file"),
            ..Default::default()
        };
        let mut dispatcher = CompositeDispatcher::new(
            Arc::new(MemoryTaskStore::new()),
            &config,
            Some(temp_dir.path().to_path_buf()),
            None,
            None,
            None,
        )
        .expect("composite dispatcher should build");

        let store: Arc<dyn BlobStore> = Arc::new(TestBlobStore::default());
        let blob_ref = store.put_image("image/png", "iVBORw0KGgo=").await.unwrap();
        dispatcher.register_blob_file_tools(store);

        assert!(
            dispatcher
                .tools()
                .iter()
                .all(|tool| tool.name != "blob_save_file"),
            "disabled blob_save_file must not be advertised"
        );
        assert!(
            dispatcher
                .tools()
                .iter()
                .any(|tool| tool.name == "blob_inspect"),
            "other blob tools should remain available"
        );

        let call_json = serde_json::value::RawValue::from_string(
            serde_json::json!({
                "blob_id": blob_ref.blob_id.as_str(),
                "path": "out.png",
            })
            .to_string(),
        )
        .unwrap();
        let call = ToolCallView {
            id: "blob-save",
            name: "blob_save_file",
            args: &call_json,
        };
        let err = dispatcher.dispatch(call).await.unwrap_err();
        assert!(matches!(err, ToolError::AccessDenied { .. }));
    }

    #[tokio::test]
    async fn blob_file_tools_survive_ops_lifecycle_rebind() {
        let temp_dir = TempDir::new().unwrap();
        let store: Arc<dyn BlobStore> = Arc::new(TestBlobStore::default());
        let mut dispatcher = CompositeDispatcher::new(
            Arc::new(MemoryTaskStore::new()),
            &BuiltinToolConfig::default(),
            Some(temp_dir.path().to_path_buf()),
            None,
            None,
            Some(SessionId::new().to_string()),
        )
        .expect("composite dispatcher should build");
        dispatcher.register_blob_file_tools(store);

        let registry: Arc<dyn OpsLifecycleRegistry> =
            Arc::new(meerkat_runtime::RuntimeOpsLifecycleRegistry::new());
        let rebound = Arc::new(dispatcher)
            .bind_ops_lifecycle(registry, SessionId::new())
            .expect("ops lifecycle binding should preserve blob tools")
            .into_dispatcher();

        let names: Vec<_> = rebound
            .tools()
            .iter()
            .map(|tool| tool.name.to_string())
            .collect();
        for expected in ["blob_save_file", "blob_load_file", "blob_inspect"] {
            assert!(
                names.contains(&expected.to_string()),
                "{expected} should survive ops lifecycle rebinding; tools={names:?}"
            );
        }
    }

    /// One `apply_patch` add of `path` through the dispatcher.
    async fn add_file_through(
        dispatcher: &dyn AgentToolDispatcher,
        path: &str,
    ) -> Result<meerkat_core::ToolDispatchOutcome, ToolError> {
        let args = serde_json::json!({
            "patch": format!("*** Begin Patch\n*** Add File: {path}\n+content\n*** End Patch")
        });
        let call_json = serde_json::value::RawValue::from_string(args.to_string()).unwrap();
        dispatcher
            .dispatch(ToolCallView {
                id: "protected-path",
                name: "apply_patch",
                args: &call_json,
            })
            .await
    }

    fn assert_protected_path_refusal(
        result: &Result<meerkat_core::ToolDispatchOutcome, ToolError>,
        case: &str,
    ) {
        assert!(
            matches!(
                result,
                Err(ToolError::InvalidArguments { name, reason })
                    if name == "apply_patch" && reason.contains("engine's own directory")
            ),
            "{case}: expected the typed refusal, got {result:?}"
        );
    }

    /// The composite's file tools refuse the engine's own directory with no
    /// declaration, and the paths a host declares, whether the blob tools
    /// were registered before or after the declaration. The refusal is the
    /// typed invalid-arguments tool error.
    #[tokio::test]
    async fn file_tools_refuse_the_engine_directory_and_declared_host_paths() {
        let temp_dir = TempDir::new().unwrap();
        let root = temp_dir.path().canonicalize().unwrap();
        let mut dispatcher = CompositeDispatcher::new(
            Arc::new(MemoryTaskStore::new()),
            &BuiltinToolConfig::default(),
            Some(root.clone()),
            None,
            None,
            None,
        )
        .expect("composite dispatcher should build");

        let result = add_file_through(&dispatcher, ".rkat/mcp.toml").await;
        assert_protected_path_refusal(&result, "no declaration: .rkat");
        add_file_through(&dispatcher, "state/realm/notes.txt")
            .await
            .expect("an undeclared directory is the project's own");

        let store: Arc<dyn BlobStore> = Arc::new(TestBlobStore::default());
        let blob = store.put_image("image/png", "aGVsbG8=").await.unwrap();
        dispatcher.register_blob_file_tools(Arc::clone(&store));
        dispatcher.protect_host_paths([root.join("state")]);

        let result = add_file_through(&dispatcher, "state/realm/config.toml").await;
        assert_protected_path_refusal(&result, "declared state root");
        let result = add_file_through(&dispatcher, ".rkat/mcp.toml").await;
        assert_protected_path_refusal(&result, "declared paths keep the .rkat rule");
        let save = |path: &'static str| {
            let args = serde_json::json!({"blob_id": blob.blob_id.as_str(), "path": path});
            serde_json::value::RawValue::from_string(args.to_string()).unwrap()
        };
        let call_json = save("state/realm/runtime.sqlite3");
        let result = dispatcher
            .dispatch(ToolCallView {
                id: "protected-save",
                name: "blob_save_file",
                args: &call_json,
            })
            .await;
        assert!(
            matches!(
                &result,
                Err(ToolError::InvalidArguments { name, reason })
                    if name == "blob_save_file" && reason.contains("engine's own directory")
            ),
            "blob tools registered before the declaration: {result:?}"
        );
        assert!(!root.join("state/realm/config.toml").exists());
        assert!(!root.join("state/realm/runtime.sqlite3").exists());

        // Registered after the declaration.
        dispatcher.register_blob_file_tools(store);
        let call_json = save("state/realm/jobs.sqlite3");
        let result = dispatcher
            .dispatch(ToolCallView {
                id: "protected-save-2",
                name: "blob_save_file",
                args: &call_json,
            })
            .await;
        assert!(
            matches!(&result, Err(ToolError::InvalidArguments { .. })),
            "blob tools registered after the declaration: {result:?}"
        );
        add_file_through(&dispatcher, "src/lib.rs")
            .await
            .expect("an ordinary project file is written");
    }

    /// A composite rebuilt for its session's ops lifecycle keeps the paths
    /// the host declared: its new file tools refuse them as the old ones did.
    #[tokio::test]
    async fn declared_host_paths_survive_ops_lifecycle_rebind() {
        let temp_dir = TempDir::new().unwrap();
        let root = temp_dir.path().canonicalize().unwrap();
        let store: Arc<dyn BlobStore> = Arc::new(TestBlobStore::default());
        let mut dispatcher = CompositeDispatcher::new(
            Arc::new(MemoryTaskStore::new()),
            &BuiltinToolConfig::default(),
            Some(root.clone()),
            None,
            None,
            Some(SessionId::new().to_string()),
        )
        .expect("composite dispatcher should build");
        dispatcher.register_blob_file_tools(store);
        dispatcher.protect_host_paths([root.join("state")]);

        let registry: Arc<dyn OpsLifecycleRegistry> =
            Arc::new(meerkat_runtime::RuntimeOpsLifecycleRegistry::new());
        let rebound = Arc::new(dispatcher)
            .bind_ops_lifecycle(registry, SessionId::new())
            .expect("ops lifecycle binding should rebuild the composite")
            .into_dispatcher();

        let result = add_file_through(rebound.as_ref(), "state/realm/config.toml").await;
        assert_protected_path_refusal(&result, "declared state root after the rebind");
        let result = add_file_through(rebound.as_ref(), ".rkat/mcp.toml").await;
        assert_protected_path_refusal(&result, ".rkat after the rebind");
        assert!(!root.join("state").exists());
        add_file_through(rebound.as_ref(), "src/lib.rs")
            .await
            .expect("an ordinary project file is written");
    }

    /// The leading bytes of a PNG file, enough for the image view.
    const PNG_HEAD: &[u8] = &[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 1, 2, 3];

    /// Write `bytes` at `relative` under `root`, creating its directories.
    fn write_project_file(root: &std::path::Path, relative: &str, bytes: &[u8]) {
        let path = root.join(relative);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, bytes).unwrap();
    }

    /// One call of a reading tool (`view_image`, `blob_load_file`) on `path`
    /// through the dispatcher.
    async fn read_through(
        dispatcher: &dyn AgentToolDispatcher,
        tool: &'static str,
        path: &str,
    ) -> Result<meerkat_core::ToolDispatchOutcome, ToolError> {
        // `blob_load_file` is given its media type, so a call does not stop
        // at the file's extension: the path alone decides.
        let args = if tool == "blob_load_file" {
            serde_json::json!({ "path": path, "media_type": "text/plain" })
        } else {
            serde_json::json!({ "path": path })
        };
        let call_json = serde_json::value::RawValue::from_string(args.to_string()).unwrap();
        dispatcher
            .dispatch(ToolCallView {
                id: "protected-read",
                name: tool,
                args: &call_json,
            })
            .await
    }

    fn assert_protected_read_refusal(
        result: &Result<meerkat_core::ToolDispatchOutcome, ToolError>,
        tool: &str,
        case: &str,
    ) {
        assert!(
            matches!(
                result,
                Err(ToolError::InvalidArguments { name, reason })
                    if name == tool
                        && reason.contains("engine's own directory")
                        && reason.contains("do not read there")
            ),
            "{tool} on {case}: expected the typed refusal, got {result:?}"
        );
    }

    /// The composite's reading tools refuse the engine's own directory with
    /// no declaration, and the paths a host declares, also through a
    /// symbolic link in the project, whether the blob tools were registered
    /// before or after the declaration. A file beside them is read. The
    /// refusal is the typed invalid-arguments tool error.
    #[tokio::test]
    async fn reading_tools_refuse_the_engine_directory_and_declared_host_paths() {
        let temp_dir = TempDir::new().unwrap();
        let root = temp_dir.path().canonicalize().unwrap();
        write_project_file(&root, ".rkat/logo.png", PNG_HEAD);
        write_project_file(&root, "state/realm/chart.png", PNG_HEAD);
        write_project_file(&root, "state/realm/config.toml", b"kept");
        write_project_file(&root, "src/logo.png", PNG_HEAD);
        write_project_file(&root, "notes.txt", b"note");
        let mut dispatcher = CompositeDispatcher::new(
            Arc::new(MemoryTaskStore::new()),
            &BuiltinToolConfig::default(),
            Some(root.clone()),
            None,
            None,
            None,
        )
        .expect("composite dispatcher should build");
        let store: Arc<dyn BlobStore> = Arc::new(TestBlobStore::default());
        dispatcher.register_blob_file_tools(Arc::clone(&store));

        for tool in ["view_image", "blob_load_file"] {
            let result = read_through(&dispatcher, tool, ".rkat/logo.png").await;
            assert_protected_read_refusal(&result, tool, "no declaration: .rkat");
        }
        read_through(&dispatcher, "view_image", "state/realm/chart.png")
            .await
            .expect("an undeclared directory is the project's own");
        read_through(&dispatcher, "blob_load_file", "state/realm/chart.png")
            .await
            .expect("an undeclared directory is the project's own");

        dispatcher.protect_host_paths([root.join("state")]);

        let result = read_through(&dispatcher, "view_image", "state/realm/chart.png").await;
        assert_protected_read_refusal(&result, "view_image", "declared state root");
        for path in ["state/realm/config.toml", "state/realm/chart.png"] {
            let result = read_through(&dispatcher, "blob_load_file", path).await;
            assert_protected_read_refusal(&result, "blob_load_file", path);
        }
        for tool in ["view_image", "blob_load_file"] {
            let result = read_through(&dispatcher, tool, ".rkat/logo.png").await;
            assert_protected_read_refusal(&result, tool, "declared paths keep the .rkat rule");
        }

        #[cfg(unix)]
        {
            use std::os::unix::fs::symlink;
            symlink(root.join("state"), root.join("alias")).unwrap();
            symlink("state/realm/chart.png", root.join("linked.png")).unwrap();
            for tool in ["view_image", "blob_load_file"] {
                for path in ["alias/realm/chart.png", "linked.png"] {
                    let result = read_through(&dispatcher, tool, path).await;
                    assert_protected_read_refusal(&result, tool, path);
                }
            }
        }

        // Registered after the declaration.
        dispatcher.register_blob_file_tools(store);
        let result = read_through(&dispatcher, "blob_load_file", "state/realm/config.toml").await;
        assert_protected_read_refusal(
            &result,
            "blob_load_file",
            "blob tools registered after the declaration",
        );

        read_through(&dispatcher, "view_image", "src/logo.png")
            .await
            .expect("an ordinary project image is viewed");
        read_through(&dispatcher, "blob_load_file", "notes.txt")
            .await
            .expect("an ordinary project file is loaded");
    }

    /// A host whose tools are rooted inside its own state root keeps its
    /// realm documents from the reading tools as from the writing ones: the
    /// state root contains the project root, so it is not applied as a
    /// whole, and the documents declared one by one are refused while the
    /// other files there are read.
    #[tokio::test]
    async fn reading_tools_keep_the_realm_documents_when_the_declaration_contains_the_root() {
        let temp_dir = TempDir::new().unwrap();
        let base = temp_dir.path().canonicalize().unwrap();
        let state_root = base.join("realms");
        let realm = state_root.join("realm-1");
        write_project_file(&realm, "config.toml", b"kept");
        write_project_file(&realm, "authorization/grant-owner.jsonl", b"kept");
        write_project_file(&realm, "authorization/seal.png", PNG_HEAD);
        write_project_file(&realm, "notes.txt", b"note");
        write_project_file(&realm, "chart.png", PNG_HEAD);
        let mut dispatcher = CompositeDispatcher::new(
            Arc::new(MemoryTaskStore::new()),
            &BuiltinToolConfig::default(),
            Some(realm.clone()),
            None,
            None,
            None,
        )
        .expect("composite dispatcher should build");
        let store: Arc<dyn BlobStore> = Arc::new(TestBlobStore::default());
        dispatcher.register_blob_file_tools(store);
        dispatcher.protect_host_paths([
            state_root,
            realm.join("config.toml"),
            realm.join("authorization"),
        ]);

        for path in ["config.toml", "authorization/grant-owner.jsonl"] {
            let result = read_through(&dispatcher, "blob_load_file", path).await;
            assert_protected_read_refusal(&result, "blob_load_file", path);
        }
        let result = read_through(&dispatcher, "view_image", "authorization/seal.png").await;
        assert_protected_read_refusal(&result, "view_image", "authorization/seal.png");

        read_through(&dispatcher, "blob_load_file", "notes.txt")
            .await
            .expect("the state root as a whole is not applied");
        read_through(&dispatcher, "view_image", "chart.png")
            .await
            .expect("the state root as a whole is not applied");
    }

    /// A composite rebuilt for its session's ops lifecycle keeps the paths
    /// the host declared for its reading tools too.
    #[tokio::test]
    async fn reading_tools_keep_declared_host_paths_after_ops_lifecycle_rebind() {
        let temp_dir = TempDir::new().unwrap();
        let root = temp_dir.path().canonicalize().unwrap();
        write_project_file(&root, ".rkat/logo.png", PNG_HEAD);
        write_project_file(&root, "state/realm/chart.png", PNG_HEAD);
        write_project_file(&root, "state/realm/config.toml", b"kept");
        write_project_file(&root, "src/logo.png", PNG_HEAD);
        let store: Arc<dyn BlobStore> = Arc::new(TestBlobStore::default());
        let mut dispatcher = CompositeDispatcher::new(
            Arc::new(MemoryTaskStore::new()),
            &BuiltinToolConfig::default(),
            Some(root.clone()),
            None,
            None,
            Some(SessionId::new().to_string()),
        )
        .expect("composite dispatcher should build");
        dispatcher.register_blob_file_tools(store);
        dispatcher.protect_host_paths([root.join("state")]);

        let registry: Arc<dyn OpsLifecycleRegistry> =
            Arc::new(meerkat_runtime::RuntimeOpsLifecycleRegistry::new());
        let rebound = Arc::new(dispatcher)
            .bind_ops_lifecycle(registry, SessionId::new())
            .expect("ops lifecycle binding should rebuild the composite")
            .into_dispatcher();

        let result = read_through(rebound.as_ref(), "view_image", "state/realm/chart.png").await;
        assert_protected_read_refusal(
            &result,
            "view_image",
            "declared state root after the rebind",
        );
        let result = read_through(
            rebound.as_ref(),
            "blob_load_file",
            "state/realm/config.toml",
        )
        .await;
        assert_protected_read_refusal(
            &result,
            "blob_load_file",
            "declared state root after the rebind",
        );
        for tool in ["view_image", "blob_load_file"] {
            let result = read_through(rebound.as_ref(), tool, ".rkat/logo.png").await;
            assert_protected_read_refusal(&result, tool, ".rkat after the rebind");
        }
        read_through(rebound.as_ref(), "view_image", "src/logo.png")
            .await
            .expect("an ordinary project image is viewed");
    }

    /// The composite's file tools refuse the side files of a declared file
    /// (an entry beside it whose name is its name followed by `-` or `.`)
    /// as they refuse the file, for writes and for reads, and a refused
    /// target is left as it was. A name that only begins alike is the
    /// project's own.
    #[tokio::test]
    async fn file_tools_refuse_the_side_files_of_a_declared_file() {
        let temp_dir = TempDir::new().unwrap();
        let base = temp_dir.path().canonicalize().unwrap();
        let state_root = base.join("realms");
        let realm = state_root.join("realm-1");
        write_project_file(&realm, "store.sqlite3-wal", b"kept\n");
        write_project_file(&realm, "charts.db.png", PNG_HEAD);
        write_project_file(&realm, "store.md", b"note");
        let mut dispatcher = CompositeDispatcher::new(
            Arc::new(MemoryTaskStore::new()),
            &BuiltinToolConfig::default(),
            Some(realm.clone()),
            None,
            None,
            None,
        )
        .expect("composite dispatcher should build");
        let store: Arc<dyn BlobStore> = Arc::new(TestBlobStore::default());
        let blob = store.put_image("image/png", "aGVsbG8=").await.unwrap();
        dispatcher.register_blob_file_tools(Arc::clone(&store));
        dispatcher.protect_host_paths([
            state_root,
            realm.join("store.sqlite3"),
            realm.join("charts.db"),
        ]);

        // Writes: a new side file, an existing one, and a save onto one.
        let result = add_file_through(&dispatcher, "store.sqlite3.pre-1-1700000000").await;
        assert_protected_path_refusal(&result, "a new side file");
        let update = serde_json::json!({
            "patch": "*** Begin Patch\n*** Update File: store.sqlite3-wal\n@@\n-kept\n+changed\n*** End Patch"
        });
        let call_json = serde_json::value::RawValue::from_string(update.to_string()).unwrap();
        let result = dispatcher
            .dispatch(ToolCallView {
                id: "protected-update",
                name: "apply_patch",
                args: &call_json,
            })
            .await;
        assert_protected_path_refusal(&result, "an existing side file");
        let save = serde_json::json!({
            "blob_id": blob.blob_id.as_str(),
            "path": "store.sqlite3-shm",
        });
        let call_json = serde_json::value::RawValue::from_string(save.to_string()).unwrap();
        let result = dispatcher
            .dispatch(ToolCallView {
                id: "protected-save",
                name: "blob_save_file",
                args: &call_json,
            })
            .await;
        assert!(
            matches!(
                &result,
                Err(ToolError::InvalidArguments { name, reason })
                    if name == "blob_save_file" && reason.contains("engine's own directory")
            ),
            "a save onto a side file: {result:?}"
        );

        // Reads.
        let result = read_through(&dispatcher, "blob_load_file", "store.sqlite3-wal").await;
        assert_protected_read_refusal(&result, "blob_load_file", "store.sqlite3-wal");
        let result = read_through(&dispatcher, "view_image", "charts.db.png").await;
        assert_protected_read_refusal(&result, "view_image", "charts.db.png");

        // Nothing was written and the existing side file is as it was.
        assert!(!realm.join("store.sqlite3.pre-1-1700000000").exists());
        assert!(!realm.join("store.sqlite3-shm").exists());
        assert_eq!(
            std::fs::read(realm.join("store.sqlite3-wal")).unwrap(),
            b"kept\n"
        );

        add_file_through(&dispatcher, "store.sqlite3x")
            .await
            .expect("a name that only begins alike is written");
        read_through(&dispatcher, "blob_load_file", "store.md")
            .await
            .expect("a name that only begins alike is loaded");
    }

    #[tokio::test]
    async fn repeated_blob_registration_uses_latest_owner_before_and_after_rebind() {
        let temp_dir = TempDir::new().unwrap();
        let shared_id = BlobId::new("blob-shared-owner-test");
        let stale_store = Arc::new(TestBlobStore::default());
        stale_store.blobs.lock().await.insert(
            shared_id.clone(),
            BlobPayload {
                blob_id: shared_id.clone(),
                media_type: "application/x-stale-owner".to_string(),
                data: "YQ==".to_string(),
            },
        );
        let latest_store = Arc::new(TestBlobStore::default());
        latest_store.blobs.lock().await.insert(
            shared_id.clone(),
            BlobPayload {
                blob_id: shared_id.clone(),
                media_type: "application/x-latest-owner".to_string(),
                data: "YmJi".to_string(),
            },
        );
        let mut dispatcher = CompositeDispatcher::new(
            Arc::new(MemoryTaskStore::new()),
            &BuiltinToolConfig::default(),
            Some(temp_dir.path().to_path_buf()),
            None,
            None,
            Some(SessionId::new().to_string()),
        )
        .unwrap();
        dispatcher.register_blob_file_tools(stale_store);
        dispatcher.register_blob_file_tools(latest_store);

        for name in BLOB_FILE_TOOL_NAMES {
            assert_eq!(tool_name_count(&dispatcher, name), 1, "{name}");
            assert_eq!(catalog_name_count(&dispatcher, name), 1, "{name}");
        }
        let result = dispatch_json(
            &dispatcher,
            "blob_inspect",
            json!({"blob_id": shared_id.as_str()}),
        )
        .await;
        assert_eq!(result["media_type"], "application/x-latest-owner");
        assert_eq!(result["size_bytes"], 3);

        let registry: Arc<dyn OpsLifecycleRegistry> =
            Arc::new(meerkat_runtime::RuntimeOpsLifecycleRegistry::new());
        let rebound = Arc::new(dispatcher)
            .bind_ops_lifecycle(registry, SessionId::new())
            .unwrap()
            .into_dispatcher();
        for name in BLOB_FILE_TOOL_NAMES {
            assert_eq!(tool_name_count(&*rebound, name), 1, "{name}");
            assert_eq!(catalog_name_count(&*rebound, name), 1, "{name}");
        }
        let result = dispatch_json(
            &*rebound,
            "blob_inspect",
            json!({"blob_id": shared_id.as_str()}),
        )
        .await;
        assert_eq!(result["media_type"], "application/x-latest-owner");
        assert_eq!(result["size_bytes"], 3);
    }

    #[test]
    fn supports_ops_lifecycle_binding_when_shell_tools_present() {
        let temp_dir = TempDir::new().unwrap();
        let store = Arc::new(MemoryTaskStore::new());
        let shell_config = ShellConfig::with_project_root(temp_dir.path().to_path_buf());
        let mut config = BuiltinToolConfig::default();
        config.policy.enable.insert("shell".to_string());
        config.policy.enable.insert("shell_job_cancel".to_string());
        let dispatcher = CompositeDispatcher::new(
            store,
            &config,
            None,
            Some(shell_config),
            None,
            Some(SessionId::new().to_string()),
        )
        .expect("composite dispatcher should build");

        assert!(
            dispatcher.capabilities().ops_lifecycle,
            "shell-enabled composite dispatcher should support ops lifecycle binding"
        );
        assert!(
            !dispatcher
                .shell_job_manager()
                .expect("shell manager")
                .exports_canonical_async_ops(),
            "shell manager should start unbound before canonical registry binding"
        );
    }

    #[tokio::test]
    async fn ops_binding_alone_does_not_enable_volatile_background_shell() {
        let temp_dir = TempDir::new().unwrap();
        let store = Arc::new(MemoryTaskStore::new());
        let shell_config = ShellConfig::with_project_root(temp_dir.path().to_path_buf());
        let mut config = BuiltinToolConfig::default();
        config.policy.enable.insert("shell".to_string());
        config.policy.enable.insert("shell_job_cancel".to_string());
        let dispatcher = Arc::new(
            CompositeDispatcher::new(
                store,
                &config,
                None,
                Some(shell_config),
                None,
                Some(SessionId::new().to_string()),
            )
            .expect("composite dispatcher should build"),
        );

        let registry: Arc<dyn OpsLifecycleRegistry> =
            Arc::new(meerkat_runtime::RuntimeOpsLifecycleRegistry::new());
        let rebound = dispatcher
            .bind_ops_lifecycle(Arc::clone(&registry), SessionId::new())
            .expect("ops lifecycle binding should succeed")
            .into_dispatcher();

        let call_json = serde_json::value::RawValue::from_string(
            r#"{"command":"sleep 60","background":true}"#.to_string(),
        )
        .unwrap();
        let call = ToolCallView {
            id: "shell-bg",
            name: "shell",
            args: &call_json,
        };
        let error = rebound
            .dispatch(call)
            .await
            .expect_err("operation binding without durable stores must fail closed");
        assert!(error.to_string().contains("durable storage binding"));
    }

    #[tokio::test]
    async fn existing_datetime_tool_returns_json_output() {
        use crate::builtin::BuiltinTool;
        use crate::builtin::utility::DateTimeTool;

        let tool = DateTimeTool::new();
        let output = tool.call(json!({})).await.expect("call should succeed");

        // Verify it returns ToolOutput::Json
        let value = output.into_json().expect("should be Json variant");
        assert!(value.get("iso8601").is_some());
        assert!(value.get("unix_timestamp").is_some());
    }

    #[test]
    fn view_image_always_in_base_tool_set() {
        // view_image is always registered. Visibility gating is handled at the
        // factory/ToolScope level via external filters.
        let store = Arc::new(MemoryTaskStore::new());
        let dispatcher = CompositeDispatcher::new(
            store,
            &BuiltinToolConfig::default(),
            Some(test_project_root()),
            None,
            None,
            None,
        )
        .expect("composite dispatcher should build");

        let tools = dispatcher.tools();
        let tool_names: Vec<String> = tools.iter().map(|t| t.name.to_string()).collect();
        assert!(
            tool_names.contains(&"view_image".to_string()),
            "view_image should always be in base tool set, but found: {tool_names:?}"
        );
    }

    #[test]
    #[allow(clippy::panic)]
    fn builtin_tools_have_correct_provenance() {
        use meerkat_core::types::ToolSourceKind;

        let store: Arc<dyn crate::builtin::TaskStore> = Arc::new(MemoryTaskStore::new());

        let dispatcher = CompositeDispatcher::new(
            store,
            &BuiltinToolConfig::default(),
            Some(test_project_root()),
            None,
            None,
            None,
        )
        .unwrap();

        let tools = dispatcher.tools();
        assert!(!tools.is_empty(), "should have at least one builtin tool");
        for tool in tools.iter() {
            let prov = tool
                .provenance
                .as_ref()
                .unwrap_or_else(|| panic!("tool '{}' is missing provenance", tool.name));

            match tool.name.as_str() {
                "shell" | "shell_job_status" | "shell_job_cancel" | "shell_jobs" => {
                    assert_eq!(
                        prov.kind,
                        ToolSourceKind::Shell,
                        "tool '{}' should have Shell provenance",
                        tool.name
                    );
                }
                _ => {
                    assert_eq!(
                        prov.kind,
                        ToolSourceKind::Builtin,
                        "tool '{}' should have Builtin provenance",
                        tool.name
                    );
                }
            }
        }
    }

    // Minimal SkillEngine test double. The skill tool registration path only
    // reads each tool's `name()` / `default_enabled()`, so the engine methods
    // below are never invoked; they exist only to satisfy the trait bound.
    #[cfg(feature = "skills")]
    fn stub_skill_key() -> meerkat_core::skills::SkillKey {
        meerkat_core::skills::SkillKey::new(
            meerkat_core::skills::SourceUuid::from_uuid(uuid::Uuid::nil()),
            meerkat_core::skills::SkillName::parse("stub").unwrap(),
        )
    }

    #[cfg(feature = "skills")]
    struct StubSkillEngine;

    #[cfg(feature = "skills")]
    impl meerkat_core::skills::SkillEngine for StubSkillEngine {
        async fn inventory_section(&self) -> Result<String, meerkat_core::skills::SkillError> {
            Ok(String::new())
        }

        async fn resolve_and_render(
            &self,
            _keys: &[meerkat_core::skills::SkillKey],
        ) -> Result<Vec<meerkat_core::skills::ResolvedSkill>, meerkat_core::skills::SkillError>
        {
            Ok(Vec::new())
        }

        async fn collections(
            &self,
        ) -> Result<Vec<meerkat_core::skills::SkillCollection>, meerkat_core::skills::SkillError>
        {
            Ok(Vec::new())
        }

        async fn list_skills(
            &self,
            _filter: &meerkat_core::skills::SkillFilter,
        ) -> Result<Vec<meerkat_core::skills::SkillDescriptor>, meerkat_core::skills::SkillError>
        {
            Ok(Vec::new())
        }

        async fn quarantined_diagnostics(
            &self,
        ) -> Result<
            Vec<meerkat_core::skills::SkillQuarantineDiagnostic>,
            meerkat_core::skills::SkillError,
        > {
            Ok(Vec::new())
        }

        async fn health_snapshot(
            &self,
        ) -> Result<meerkat_core::skills::SourceHealthSnapshot, meerkat_core::skills::SkillError>
        {
            Err(meerkat_core::skills::SkillError::NotFound {
                key: stub_skill_key(),
            })
        }

        async fn list_artifacts(
            &self,
            _key: &meerkat_core::skills::SkillKey,
        ) -> Result<Vec<meerkat_core::skills::SkillArtifact>, meerkat_core::skills::SkillError>
        {
            Ok(Vec::new())
        }

        async fn read_artifact(
            &self,
            key: &meerkat_core::skills::SkillKey,
            _artifact_path: &str,
        ) -> Result<meerkat_core::skills::SkillArtifactContent, meerkat_core::skills::SkillError>
        {
            Err(meerkat_core::skills::SkillError::NotFound { key: key.clone() })
        }

        async fn invoke_function(
            &self,
            key: &meerkat_core::skills::SkillKey,
            _function_name: &meerkat_core::skills::SkillFunctionName,
            _arguments: meerkat_core::ToolCallArguments,
        ) -> Result<meerkat_core::skills::SkillFunctionOutput, meerkat_core::skills::SkillError>
        {
            Err(meerkat_core::skills::SkillError::NotFound { key: key.clone() })
        }
    }

    #[cfg(feature = "skills")]
    pub(super) fn stub_skill_tool_set() -> SkillToolSet {
        let runtime = Arc::new(meerkat_core::skills::SkillRuntime::new(Arc::new(
            StubSkillEngine,
        )));
        SkillToolSet::new(runtime)
    }

    #[cfg(feature = "skills")]
    #[test]
    fn register_skill_tools_respects_default_disabled_policy() {
        // Dogma row #318: skill builtins are default_enabled() == false and must NOT
        // appear in the catalog under the default (AllowAll) policy.
        let store: Arc<dyn crate::builtin::TaskStore> = Arc::new(MemoryTaskStore::new());
        let mut dispatcher = CompositeDispatcher::new(
            store,
            &BuiltinToolConfig::default(),
            Some(test_project_root()),
            None,
            None,
            None,
        )
        .unwrap();

        dispatcher.register_skill_tools(stub_skill_tool_set());

        let names: Vec<String> = dispatcher
            .tools()
            .iter()
            .map(|tool| tool.name.to_string())
            .collect();
        assert!(
            !names.contains(&"browse_skills".to_string()),
            "browse_skills must stay disabled by default: {names:?}"
        );
        assert!(
            !names.contains(&"load_skill".to_string()),
            "load_skill must stay disabled by default: {names:?}"
        );
    }

    #[cfg(feature = "skills")]
    #[test]
    fn register_skill_tools_honors_explicit_enable() {
        // With explicit policy enable, the skill tools must appear in the catalog.
        let store: Arc<dyn crate::builtin::TaskStore> = Arc::new(MemoryTaskStore::new());
        let config = BuiltinToolConfig {
            policy: ToolPolicyLayer::new()
                .enable_tool("browse_skills")
                .enable_tool("load_skill"),
            ..BuiltinToolConfig::default()
        };
        let mut dispatcher =
            CompositeDispatcher::new(store, &config, Some(test_project_root()), None, None, None)
                .unwrap();

        dispatcher.register_skill_tools(stub_skill_tool_set());

        let names: Vec<String> = dispatcher
            .tools()
            .iter()
            .map(|tool| tool.name.to_string())
            .collect();
        assert!(
            names.contains(&"browse_skills".to_string()),
            "explicitly enabled browse_skills must appear: {names:?}"
        );
        assert!(
            names.contains(&"load_skill".to_string()),
            "explicitly enabled load_skill must appear: {names:?}"
        );
    }

    #[cfg(feature = "skills")]
    #[test]
    fn skill_resources_only_serves_exactly_the_read_only_resource_tools() {
        let runtime = Arc::new(meerkat_core::skills::SkillRuntime::new(Arc::new(
            StubSkillEngine,
        )));
        let dispatcher = CompositeDispatcher::skill_resources_only(runtime);

        let mut names: Vec<String> = dispatcher
            .tools()
            .iter()
            .map(|tool| tool.name.to_string())
            .collect();
        names.sort();
        assert_eq!(names, ["skill_list_resources", "skill_read_resource"]);
        for name in &names {
            assert_eq!(
                dispatcher.tool_mutation_class(name),
                meerkat_core::ToolMutationClass::ReadOnly,
                "{name} must be read-only"
            );
        }
    }

    #[tokio::test]
    #[cfg(not(target_arch = "wasm32"))]
    async fn observation_infrastructure_web_search_retains_type_through_dispatcher() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        struct ObservationUnavailableSearch(Arc<AtomicUsize>);
        #[async_trait]
        impl meerkat_llm_core::WebSearchExecutor for ObservationUnavailableSearch {
            async fn execute_web_search(
                &self,
                _request: meerkat_core::web_search::WebSearchRequest,
            ) -> Result<meerkat_core::web_search::WebSearchResult, meerkat_llm_core::LlmError>
            {
                self.0.fetch_add(1, Ordering::SeqCst);
                Err(meerkat_llm_core::LlmError::OperationObservationUnavailable)
            }
        }

        let root = TempDir::new().unwrap();
        let mut dispatcher = CompositeDispatcher::new(
            Arc::new(MemoryTaskStore::new()),
            &BuiltinToolConfig::default(),
            Some(root.path().to_path_buf()),
            None,
            None,
            Some(SessionId::new().to_string()),
        )
        .unwrap();
        let attempts = Arc::new(AtomicUsize::new(0));
        dispatcher.register_web_search_tool(
            Arc::new(ObservationUnavailableSearch(Arc::clone(&attempts))),
            ToolCategoryOverride::Enable,
        );
        let args = serde_json::value::RawValue::from_string(
            json!({"query": "fixed test query"}).to_string(),
        )
        .unwrap();
        let result = dispatcher
            .dispatch(ToolCallView {
                id: "observation-failure",
                name: "web_search",
                args: &args,
            })
            .await;
        assert_eq!(attempts.load(Ordering::SeqCst), 1, "no search retry");

        // The same actual tool family still routes a healthy independent call.
        // This rules out disabled-tool or malformed-argument false positives.
        dispatcher.register_web_search_tool(
            Arc::new(MarkerWebSearchExecutor {
                marker: "healthy search",
            }),
            ToolCategoryOverride::Enable,
        );
        let healthy = dispatch_json(&dispatcher, "web_search", json!({"query": "healthy"})).await;
        assert_eq!(healthy["answer"], "healthy search");
        let error = result.expect_err("the failing search must not become a tool result");
        assert_eq!(
            error.primary_error(),
            &ToolError::OperationObservationUnavailable,
            "stringifying into ExecutionFailed would re-enable ordinary model feedback"
        );
        assert_eq!(error.error_code(), "operation_observation_unavailable");
        assert_eq!(error.settlement_failures().count(), 0);
    }

    #[tokio::test]
    #[cfg(not(target_arch = "wasm32"))]
    async fn refused_helper_search_is_an_authorization_refusal_and_siblings_continue() {
        struct RefusedHelper;
        #[async_trait]
        impl meerkat_llm_core::WebSearchExecutor for RefusedHelper {
            async fn execute_web_search(
                &self,
                _request: meerkat_core::web_search::WebSearchRequest,
            ) -> Result<meerkat_core::web_search::WebSearchResult, meerkat_llm_core::LlmError>
            {
                Err(meerkat_llm_core::LlmError::operation_refused(
                    meerkat_core::authorization::OperationRefusalKind::Denied,
                ))
            }
        }

        let root = TempDir::new().unwrap();
        let mut dispatcher = CompositeDispatcher::new(
            Arc::new(MemoryTaskStore::new()),
            &BuiltinToolConfig::default(),
            Some(root.path().to_path_buf()),
            None,
            None,
            Some(SessionId::new().to_string()),
        )
        .unwrap();
        dispatcher.register_web_search_tool(Arc::new(RefusedHelper), ToolCategoryOverride::Enable);
        let args = serde_json::value::RawValue::from_string(
            json!({"query": "fixed test query"}).to_string(),
        )
        .unwrap();
        let error = dispatcher
            .dispatch(ToolCallView {
                id: "refused-helper",
                name: "web_search",
                args: &args,
            })
            .await
            .expect_err("a refused helper operation is not a search result");
        assert_eq!(
            error.primary_error(),
            &ToolError::AuthorizationRefused {
                refusal: meerkat_core::authorization::OperationRefused::new(
                    meerkat_core::authorization::OperationRefusalKind::Denied,
                ),
            },
            "stringifying into ExecutionFailed would hide the typed refusal"
        );
        assert_eq!(error.error_code(), "operation_refused");

        dispatcher.register_web_search_tool(
            Arc::new(MarkerWebSearchExecutor {
                marker: "sibling search",
            }),
            ToolCategoryOverride::Enable,
        );
        let sibling = dispatch_json(&dispatcher, "web_search", json!({"query": "sibling"})).await;
        assert_eq!(sibling["answer"], "sibling search");
    }
}
