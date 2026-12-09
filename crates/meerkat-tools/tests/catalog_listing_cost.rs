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
//! surfaces already below it. For every height `h >= 3`,
//! `asks(h) - asks(h - 1) <= asks(2) - asks(1)` (the first surface is the
//! first dynamic level over the builtin tool set, which lists its external
//! side its own way, so the bound starts at the second). A composition that
//! asked a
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
    // The first surface is the first dynamic level over the builtin tool
    // set, which itself lists differently; the bound starts at the second.
    let second_step = asks[2].saturating_sub(asks[1]);
    for height in 3..asks.len() {
        let step = asks[height].saturating_sub(asks[height - 1]);
        assert!(
            step <= second_step,
            "{label}: the surface at height {height} added {step} asks, more than the second \
             surface's {second_step}; asks by height: {asks:?}"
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

/// A source whose list can be replaced and that can be told to panic at its
/// next list.
struct ChangingSource {
    exact: bool,
    names: std::sync::Mutex<Vec<String>>,
    panic_next: std::sync::atomic::AtomicBool,
}

impl ChangingSource {
    fn new(exact: bool, names: &[&str]) -> Arc<Self> {
        Arc::new(Self {
            exact,
            names: std::sync::Mutex::new(names.iter().map(|name| name.to_string()).collect()),
            panic_next: std::sync::atomic::AtomicBool::new(false),
        })
    }

    fn set(&self, names: &[&str]) {
        *self.names.lock().unwrap() = names.iter().map(|name| name.to_string()).collect();
    }

    fn panic_at_the_next_list(&self) {
        self.panic_next.store(true, Ordering::SeqCst);
    }
}

#[async_trait]
impl AgentToolDispatcher for ChangingSource {
    fn tools(&self) -> Arc<[Arc<ToolDef>]> {
        assert!(
            !self.panic_next.swap(false, Ordering::SeqCst),
            "a source fails inside its listing"
        );
        self.names
            .lock()
            .unwrap()
            .iter()
            .map(|name| {
                Arc::new(ToolDef::new(
                    name.as_str(),
                    "a changing tool",
                    object_schema(),
                ))
            })
            .collect::<Vec<_>>()
            .into()
    }

    fn tool_catalog_capabilities(&self) -> ToolCatalogCapabilities {
        ToolCatalogCapabilities {
            exact_catalog: self.exact,
            may_require_catalog_control_plane: false,
        }
    }

    fn tool_catalog(&self) -> Arc<[ToolCatalogEntry]> {
        self.tools()
            .iter()
            .map(|tool| ToolCatalogEntry::session_inline(Arc::clone(tool), true))
            .collect::<Vec<_>>()
            .into()
    }

    async fn dispatch(&self, call: ToolCallView<'_>) -> Result<ToolDispatchOutcome, ToolError> {
        Ok(ToolResult::new(call.id.to_string(), "{}".to_string(), false).into())
    }
}

fn changing_names(root: &Arc<dyn AgentToolDispatcher>) -> Vec<String> {
    root.tool_catalog()
        .iter()
        .map(|entry| entry.tool.name.to_string())
        .filter(|name| name.starts_with("x_") || name.starts_with("y_") || name.starts_with("s_"))
        .collect()
}

/// Nothing of a listing is kept after it: no reference to a source, also
/// when a source panics inside the listing, and every later listing sees
/// what each source lists then. A record that outlived its listing, or a
/// panic that left it open, would serve a source's old list to the next
/// call.
#[test]
fn nothing_of_a_listing_is_kept_after_it() {
    for exact in [false, true] {
        for shape in [
            "dynamic over dynamic",
            "dynamic over the builtins",
            "gateway over dynamic",
        ] {
            let x = ChangingSource::new(exact, &["x_one", "x_two"]);
            let y = ChangingSource::new(exact, &["y_one"]);
            let s = ChangingSource::new(true, &["s_one"]);
            let project = TempDir::new().expect("temp project root");
            let inner: Arc<dyn AgentToolDispatcher> = Arc::new(DynamicToolComposite::new(vec![
                x.clone() as Arc<dyn AgentToolDispatcher>,
                y.clone(),
            ]));
            let below: Arc<dyn AgentToolDispatcher> = match shape {
                "dynamic over the builtins" => Arc::new(
                    CompositeDispatcher::new(
                        Arc::new(MemoryTaskStore::new()),
                        &BuiltinToolConfig::default(),
                        Some(project.path().to_path_buf()),
                        None,
                        Some(Arc::clone(&inner)),
                        None,
                    )
                    .expect("composite builds"),
                ),
                _ => Arc::clone(&inner),
            };
            let root: Arc<dyn AgentToolDispatcher> = match shape {
                "gateway over dynamic" => Arc::new(
                    meerkat_core::ToolGateway::new(
                        Arc::clone(&below),
                        Some(s.clone() as Arc<dyn AgentToolDispatcher>),
                    )
                    .expect("gateway builds"),
                ),
                _ => Arc::new(DynamicToolComposite::new(vec![
                    Arc::clone(&below),
                    s.clone() as Arc<dyn AgentToolDispatcher>,
                ])),
            };
            let label = format!("exact {exact}, {shape}");
            let references = || {
                (
                    Arc::strong_count(&x),
                    Arc::strong_count(&y),
                    Arc::strong_count(&s),
                    Arc::strong_count(&inner),
                    Arc::strong_count(&below),
                )
            };
            let before = references();

            let first = changing_names(&root);
            let _ = root.tools();
            let _ = root.execution_binding_fingerprint("x_one");
            assert!(first.contains(&"x_one".to_string()), "{label}: {first:?}");
            assert_eq!(references(), before, "{label}: a listing kept a reference");

            y.panic_at_the_next_list();
            let panicked =
                std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| root.tool_catalog()))
                    .is_err();
            assert!(panicked, "{label}: the source's panic passes through");
            assert_eq!(
                references(),
                before,
                "{label}: a listing that panicked kept a reference"
            );

            let after_panic = changing_names(&root);
            x.set(&["x_three"]);
            let after_change = changing_names(&root);
            y.set(&["y_two", "y_three"]);
            let after_second_change = changing_names(&root);
            assert!(after_panic.contains(&"x_one".to_string()), "{label}");
            assert!(after_change.contains(&"x_three".to_string()), "{label}");
            assert!(!after_change.contains(&"x_one".to_string()), "{label}");
            assert!(
                after_second_change.contains(&"y_three".to_string()),
                "{label}"
            );
            assert!(
                !after_second_change.contains(&"y_one".to_string()),
                "{label}"
            );
            assert_eq!(
                references(),
                before,
                "{label}: a later listing kept a reference"
            );

            y.panic_at_the_next_list();
            let panicked = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                root.execution_binding_fingerprint("x_three").is_ok()
            }))
            .is_err();
            x.set(&["x_four"]);
            let last = changing_names(&root);
            assert!(
                panicked,
                "{label}: the fingerprint read's panic passes through"
            );
            assert!(last.contains(&"x_four".to_string()), "{label}: {last:?}");
            assert!(!last.contains(&"x_three".to_string()), "{label}: {last:?}");
            assert_eq!(
                references(),
                before,
                "{label}: the last listing kept a reference"
            );
        }
    }

    // Four threads list one composition at once: each sees whole lists, and
    // nothing is kept after them.
    let x = ChangingSource::new(false, &["x_one", "x_two"]);
    let y = ChangingSource::new(false, &["y_one"]);
    let inner: Arc<dyn AgentToolDispatcher> = Arc::new(DynamicToolComposite::new(vec![
        x.clone() as Arc<dyn AgentToolDispatcher>,
        y.clone(),
    ]));
    let root: Arc<dyn AgentToolDispatcher> = Arc::new(DynamicToolComposite::new(vec![
        Arc::clone(&inner),
        ChangingSource::new(true, &["s_one"]) as Arc<dyn AgentToolDispatcher>,
    ]));
    let before = (
        Arc::strong_count(&x),
        Arc::strong_count(&y),
        Arc::strong_count(&inner),
    );
    let threads = (0..4)
        .map(|_| {
            let root = Arc::clone(&root);
            std::thread::spawn(move || {
                (0..500)
                    .filter(|_| changing_names(&root).len() == 4)
                    .count()
            })
        })
        .collect::<Vec<_>>();
    let whole = threads
        .into_iter()
        .map(|thread| thread.join().unwrap())
        .collect::<Vec<_>>();
    assert_eq!(whole, vec![500, 500, 500, 500]);
    assert_eq!(
        (
            Arc::strong_count(&x),
            Arc::strong_count(&y),
            Arc::strong_count(&inner)
        ),
        before
    );
}

/// An exact source whose owner states its tools' execution contracts: one
/// tool that runs detached only, one that owns its deadline.
struct StatingSource {
    catalog: Arc<[ToolCatalogEntry]>,
}

fn detached_only_contract() -> meerkat_core::ToolExecutionContract {
    let detached = meerkat_core::DetachedToolExecutionPolicy::new(
        meerkat_core::RunnerIdentity::new("test.stated", "v1").unwrap(),
        meerkat_core::RestartClass::NonResumable,
        meerkat_core::IdempotencyScope::ToolCall,
        std::time::Duration::from_secs(10),
    )
    .unwrap();
    meerkat_core::ToolExecutionContract::new(
        std::collections::BTreeSet::from([meerkat_core::ToolExecutionMode::Detached]),
        meerkat_core::ToolExecutionMode::Detached,
        None,
        Some(detached),
    )
    .unwrap()
}

fn tool_owned_deadline_contract() -> meerkat_core::ToolExecutionContract {
    meerkat_core::ToolExecutionContract::default().with_tool_owned_deadline()
}

impl StatingSource {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            catalog: Arc::from([
                ToolCatalogEntry::session_inline(
                    Arc::new(ToolDef::new(
                        "stated_detached",
                        "a detached tool",
                        object_schema(),
                    )),
                    true,
                )
                .with_execution_contract(detached_only_contract()),
                ToolCatalogEntry::session_inline(
                    Arc::new(ToolDef::new(
                        "stated_deadline",
                        "a tool that owns its deadline",
                        object_schema(),
                    )),
                    true,
                )
                .with_execution_contract(tool_owned_deadline_contract()),
            ]),
        })
    }
}

#[async_trait]
impl AgentToolDispatcher for StatingSource {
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

/// A tool under the builtin tool set keeps the execution contract its owner
/// states, whether or not the builtin tool set's external side also holds a
/// source that does not declare its catalog exact: it is listed with that
/// contract at the root, and a call of the detached tool resolves detached
/// and passes the root's plan check. The contract is the one the owner's
/// own catalog entry of that name states, and nothing else of that entry.
#[test]
fn a_tool_under_the_builtins_keeps_its_owners_contract_beside_a_source_that_is_not_exact() {
    let mut failures = Vec::new();
    for beside_one_not_exact in [false, true] {
        for surfaces_above in [0, 1] {
            let stated = StatingSource::new();
            let external: Arc<dyn AgentToolDispatcher> = if beside_one_not_exact {
                Arc::new(DynamicToolComposite::new(vec![
                    stated as Arc<dyn AgentToolDispatcher>,
                    ChangingSource::new(false, &["x_one"]),
                ]))
            } else {
                stated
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
                    Arc::new(ExactSibling::new(&format!("surface{level}"), 1)),
                ]));
            }
            let label = format!(
                "beside a source that is not exact {beside_one_not_exact}, {surfaces_above} above"
            );
            let catalog = root.tool_catalog();
            for (name, stated_contract) in [
                ("stated_detached", detached_only_contract()),
                ("stated_deadline", tool_owned_deadline_contract()),
            ] {
                match catalog.iter().find(|entry| entry.tool.name == name) {
                    Some(entry) if entry.execution == stated_contract => {}
                    Some(entry) => failures.push(format!(
                        "{label}: {name} is listed with {:?}, its owner states {stated_contract:?}",
                        entry.execution
                    )),
                    None => failures.push(format!("{label}: {name} is not listed")),
                }
            }
            let args = serde_json::value::RawValue::from_string("{}".to_string()).unwrap();
            let call = ToolCallView {
                id: "stated-call",
                name: "stated_detached",
                args: &args,
            };
            let context = ToolDispatchContext::default();
            let resolution = resolution();
            match meerkat_core::resolve_tool_execution_plan_fenced(
                &root,
                call,
                &context,
                &resolution,
            ) {
                Ok(plan) => {
                    if plan.mode() != meerkat_core::ToolExecutionMode::Detached {
                        failures.push(format!("{label}: resolved {:?}", plan.mode()));
                    }
                    if let Err(error) =
                        root.validate_resolved_execution_plan(call, &resolution, &plan)
                    {
                        failures.push(format!("{label}: the plan check refused: {error}"));
                    }
                }
                Err(error) => failures.push(format!("{label}: resolution refused: {error}")),
            }
        }
    }
    assert!(failures.is_empty(), "{failures:#?}");
}
