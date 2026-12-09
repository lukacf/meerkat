//! How often one tool call asks a tool source for its list, by the number of
//! tool surfaces composed above it.
//!
//! The shape is the one an agent build composes: the builtin composite holds
//! the external tool sources, and every surface the build adds above it (comms,
//! scheduler, work graph, memory, handover, host tools) is a dynamic composite
//! of everything below and one sibling of its own. The counting source builds
//! its list anew at every ask, as a host dispatcher may, and counts the asks.
//!
//! Additive bound: the asks that one more surface adds do not grow with the
//! surfaces already below it. For every height `h >= 2`,
//! `asks(h) - asks(h - 1) <= asks(1) - asks(0)`. A composition that asked a
//! source that is not exact twice per level (once for its catalog, once for
//! its list) doubled the asks with every surface, and fails it.

#![allow(clippy::panic, clippy::unwrap_used, clippy::expect_used)]

use async_trait::async_trait;
use meerkat_core::error::ToolError;
use meerkat_core::ops::ToolDispatchOutcome;
use meerkat_core::types::{ToolCallView, ToolDef, ToolResult};
use meerkat_core::{
    AgentToolDispatcher, DynamicToolComposite, ToolCatalogCapabilities, ToolCatalogEntry,
    ToolDeadlineChain, ToolDeadlineContributor, ToolDeadlineOwner, ToolDispatchContext,
    ToolExecutionResolutionContext,
};
use meerkat_tools::builtin::{BuiltinToolConfig, CompositeDispatcher, MemoryTaskStore};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use tempfile::TempDir;

const SURFACES_ABOVE: usize = 6;

fn object_schema() -> serde_json::Value {
    serde_json::json!({"type": "object", "properties": {}, "required": []})
}

/// A tool source that builds its list anew at every ask and counts the asks.
struct CountingSource {
    prefix: &'static str,
    width: usize,
    exact: bool,
    asks: Arc<AtomicUsize>,
}

impl CountingSource {
    fn definitions(&self) -> Vec<Arc<ToolDef>> {
        self.asks.fetch_add(1, Ordering::SeqCst);
        (0..self.width)
            .map(|index| {
                Arc::new(ToolDef::new(
                    format!("{}_{index:02}", self.prefix),
                    "a counted tool",
                    object_schema(),
                ))
            })
            .collect()
    }
}

#[async_trait]
impl AgentToolDispatcher for CountingSource {
    fn tools(&self) -> Arc<[Arc<ToolDef>]> {
        self.definitions().into()
    }

    fn tool_catalog_capabilities(&self) -> ToolCatalogCapabilities {
        ToolCatalogCapabilities {
            exact_catalog: self.exact,
            may_require_catalog_control_plane: false,
        }
    }

    fn tool_catalog(&self) -> Arc<[ToolCatalogEntry]> {
        self.definitions()
            .into_iter()
            .map(|tool| ToolCatalogEntry::session_inline(tool, true))
            .collect::<Vec<_>>()
            .into()
    }

    async fn dispatch(&self, call: ToolCallView<'_>) -> Result<ToolDispatchOutcome, ToolError> {
        Ok(ToolResult::new(call.id.to_string(), "{}".to_string(), false).into())
    }
}

/// A surface's own tools: exact, fixed, never counted.
struct ExactSibling {
    catalog: Arc<[ToolCatalogEntry]>,
}

impl ExactSibling {
    fn new(prefix: &str, width: usize) -> Self {
        Self {
            catalog: (0..width)
                .map(|index| {
                    ToolCatalogEntry::session_inline(
                        Arc::new(ToolDef::new(
                            format!("{prefix}_{index}"),
                            "a sibling tool",
                            object_schema(),
                        )),
                        true,
                    )
                })
                .collect::<Vec<_>>()
                .into(),
        }
    }
}

#[async_trait]
impl AgentToolDispatcher for ExactSibling {
    fn tools(&self) -> Arc<[Arc<ToolDef>]> {
        self.catalog
            .iter()
            .map(|entry| Arc::clone(&entry.tool))
            .collect::<Vec<_>>()
            .into()
    }

    fn tool_catalog_capabilities(&self) -> ToolCatalogCapabilities {
        ToolCatalogCapabilities {
            exact_catalog: true,
            may_require_catalog_control_plane: false,
        }
    }

    fn tool_catalog(&self) -> Arc<[ToolCatalogEntry]> {
        Arc::clone(&self.catalog)
    }

    async fn dispatch(&self, call: ToolCallView<'_>) -> Result<ToolDispatchOutcome, ToolError> {
        Ok(ToolResult::new(call.id.to_string(), "{}".to_string(), false).into())
    }
}

/// Where the counting source sits inside the builtin composite.
#[derive(Clone, Copy, Debug)]
enum Form {
    /// A dynamic composite of the sources that were there and the counted one.
    BesideOthers,
    /// The counted source alone.
    Alone,
}

struct Stack {
    root: Arc<dyn AgentToolDispatcher>,
    asks: Arc<AtomicUsize>,
    _project: TempDir,
}

fn stack(form: Form, exact: bool, surfaces_above: usize) -> Stack {
    let asks = Arc::new(AtomicUsize::new(0));
    let counted: Arc<dyn AgentToolDispatcher> = Arc::new(CountingSource {
        prefix: "counted",
        width: 25,
        exact,
        asks: Arc::clone(&asks),
    });
    let external = match form {
        Form::BesideOthers => Arc::new(DynamicToolComposite::new(vec![
            Arc::new(ExactSibling::new("present", 3)) as Arc<dyn AgentToolDispatcher>,
            counted,
        ])) as Arc<dyn AgentToolDispatcher>,
        Form::Alone => counted,
    };
    let project = TempDir::new().expect("temp project root");
    let mut root: Arc<dyn AgentToolDispatcher> = Arc::new(
        CompositeDispatcher::new(
            Arc::new(MemoryTaskStore::new()),
            &BuiltinToolConfig::default(),
            Some(project.path().to_path_buf()),
            None,
            Some(external),
            None,
        )
        .expect("composite builds"),
    );
    for level in 0..surfaces_above {
        root = Arc::new(DynamicToolComposite::new(vec![
            root,
            Arc::new(ExactSibling::new(&format!("surface{level}"), 3)),
        ]));
    }
    Stack {
        root,
        asks,
        _project: project,
    }
}

fn resolution() -> ToolExecutionResolutionContext {
    ToolExecutionResolutionContext::new(
        ToolDeadlineChain::new(vec![ToolDeadlineContributor::finite(
            ToolDeadlineOwner::CoreToolDispatch,
            std::time::Duration::from_mins(10),
        )])
        .unwrap(),
    )
}

/// The source's asks for one call, as the agent loop makes it: the fenced
/// plan resolution, the plan's validation and the fenced dispatch. Asks made
/// while the stack is built are not counted.
async fn asks_for_one_call(form: Form, exact: bool, surfaces_above: usize, name: &str) -> usize {
    let stack = stack(form, exact, surfaces_above);
    let args = serde_json::value::RawValue::from_string("{}".to_string()).unwrap();
    let call = ToolCallView {
        id: "counted-call",
        name,
        args: &args,
    };
    let context = ToolDispatchContext::default();
    let resolution = resolution();
    stack.asks.store(0, Ordering::SeqCst);
    let plan =
        meerkat_core::resolve_tool_execution_plan_fenced(&stack.root, call, &context, &resolution)
            .unwrap_or_else(|error| panic!("{name} resolves under {surfaces_above}: {error:?}"));
    stack
        .root
        .validate_resolved_execution_plan(call, &resolution, &plan)
        .unwrap_or_else(|error| panic!("{name} validates under {surfaces_above}: {error:?}"));
    let outcome =
        meerkat_core::dispatch_tool_execution_plan_fenced(&stack.root, call, &context, &plan)
            .await
            .unwrap_or_else(|error| panic!("{name} dispatches under {surfaces_above}: {error:?}"));
    assert!(!outcome.result.is_error, "{name} succeeds: {outcome:?}");
    stack.asks.load(Ordering::SeqCst)
}

fn assert_additive(label: &str, asks: &[usize]) {
    let first_step = asks[1].saturating_sub(asks[0]);
    for height in 2..asks.len() {
        let step = asks[height].saturating_sub(asks[height - 1]);
        assert!(
            step <= first_step,
            "{label}: the surface at height {height} added {step} asks, more than the first \
             surface's {first_step}; asks by height: {asks:?}"
        );
    }
}

async fn heights(form: Form, exact: bool, name: &str) -> Vec<usize> {
    let mut asks = Vec::with_capacity(SURFACES_ABOVE + 1);
    for surfaces_above in 0..=SURFACES_ABOVE {
        asks.push(asks_for_one_call(form, exact, surfaces_above, name).await);
    }
    asks
}

/// Every form and name is measured and printed before any is judged.
async fn assert_additive_for_every_form(exact: bool) {
    let mut measured = Vec::new();
    for form in [Form::BesideOthers, Form::Alone] {
        for name in ["datetime", "counted_07"] {
            let asks = heights(form, exact, name).await;
            let label = format!("exact {exact}, {form:?}, {name}");
            eprintln!("{label}: {asks:?}");
            measured.push((label, asks));
        }
    }
    for (label, asks) in &measured {
        assert_additive(label, asks);
    }
}

#[tokio::test]
async fn one_call_asks_grow_by_addition_above_a_source_that_is_not_exact() {
    assert_additive_for_every_form(false).await;
}

#[tokio::test]
async fn one_call_asks_grow_by_addition_above_an_exact_source() {
    assert_additive_for_every_form(true).await;
}

/// The builtin composite's catalog and list each ask its external side a
/// number of times that does not depend on how many tools that side lists.
#[test]
fn the_builtin_composite_lists_its_external_side_a_bounded_number_of_times() {
    let mut measured = Vec::new();
    for exact in [false, true] {
        let mut by_width = Vec::new();
        for width in [5, 25] {
            let asks = Arc::new(AtomicUsize::new(0));
            let project = TempDir::new().expect("temp project root");
            let composite = CompositeDispatcher::new(
                Arc::new(MemoryTaskStore::new()),
                &BuiltinToolConfig::default(),
                Some(project.path().to_path_buf()),
                None,
                Some(Arc::new(CountingSource {
                    prefix: "counted",
                    width,
                    exact,
                    asks: Arc::clone(&asks),
                })),
                None,
            )
            .expect("composite builds");
            asks.store(0, Ordering::SeqCst);
            let catalog = composite.tool_catalog();
            let catalog_asks = asks.swap(0, Ordering::SeqCst);
            let tools = composite.tools();
            let list_asks = asks.swap(0, Ordering::SeqCst);
            let instructions = composite.usage_instructions();
            let instruction_asks = asks.load(Ordering::SeqCst);
            assert_eq!(
                catalog
                    .iter()
                    .filter(|entry| entry.tool.name.as_str().starts_with("counted_"))
                    .count(),
                width
            );
            assert_eq!(
                tools
                    .iter()
                    .filter(|tool| tool.name.as_str().starts_with("counted_"))
                    .count(),
                width
            );
            assert!(instructions.contains("counted_00"));
            eprintln!(
                "exact {exact}, width {width}: catalog {catalog_asks}, list {list_asks}, \
                 instructions {instruction_asks}"
            );
            by_width.push((width, catalog_asks, list_asks, instruction_asks));
        }
        measured.push((exact, by_width));
    }
    for (exact, by_width) in &measured {
        for (width, catalog_asks, list_asks, instruction_asks) in by_width {
            for (what, count) in [
                ("catalog", catalog_asks),
                ("list", list_asks),
                ("instructions", instruction_asks),
            ] {
                assert!(
                    *count <= 2,
                    "exact {exact}, width {width}: one {what} asked the external side {count} times"
                );
            }
        }
        assert_eq!(
            (by_width[0].1, by_width[0].2, by_width[0].3),
            (by_width[1].1, by_width[1].2, by_width[1].3),
            "exact {exact}: the asks must not depend on the external side's width"
        );
    }
}
