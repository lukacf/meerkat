//! A runtime's declared console log retention.
//!
//! A runtime keeps every frame of its console log unless its host declares
//! a retention, with the builder or on the built runtime. The declaration
//! is refused over a console log store that cannot remove frames by age,
//! and the console the runtime builds declares what the runtime was given.
#![allow(clippy::expect_used)]

use std::sync::Arc;

use meerkat_client::TestClient;
use meerkat_mob::MobDefinition;

use crate::console_aggregator::{
    AppendOutcome, ConsoleCursor, ConsoleFrame, ConsoleFrameSourceKind, ConsoleFrameStatus,
    ConsoleLogResult, ConsoleLogRetention, ConsoleLogStore, ConsoleTimelinePage,
    ConsoleTimelineQuery, ConsoleTimelineWindowPage, ConsoleTimelineWindowQuery,
    InMemoryConsoleLogStore, NewConsoleFrame,
};
use crate::unified_runtime::{UnifiedRuntime, UnifiedRuntimeBuilder};

fn hour() -> ConsoleLogRetention {
    ConsoleLogRetention::from_millis(ConsoleLogRetention::MIN_RETENTION_MS)
        .expect("one hour is the shortest retention")
}

fn builder(mob: &str) -> UnifiedRuntimeBuilder {
    let definition = MobDefinition::from_toml(&format!(
        r#"
[mob]
id = "{mob}"
[profiles.worker]
model = "gpt-5.5"
"#
    ))
    .expect("definition");
    UnifiedRuntimeBuilder::default()
        .definition(definition)
        .default_llm_client(Arc::new(TestClient::default()))
}

/// Build the runtime's console, as a host does when it serves it.
fn build_console(runtime: &UnifiedRuntime) {
    let decisions = crate::runtime::RuntimeDecisionState::local_console(
        crate::ConsolePolicy {
            require_app_auth: false,
            ..Default::default()
        },
        None,
    );
    drop(runtime.build_console_json_router(decisions));
}

/// A console log store over the in-memory one that keeps the provided forms
/// of the two retention methods: it cannot remove frames by age.
#[derive(Default)]
struct KeepsTheProvidedForms(InMemoryConsoleLogStore);

#[async_trait::async_trait]
impl ConsoleLogStore for KeepsTheProvidedForms {
    async fn append_if_absent(&self, frame: NewConsoleFrame) -> ConsoleLogResult<AppendOutcome> {
        self.0.append_if_absent(frame).await
    }

    async fn update_frame_status(
        &self,
        frame_id: &str,
        status: ConsoleFrameStatus,
    ) -> ConsoleLogResult<Option<ConsoleFrame>> {
        self.0.update_frame_status(frame_id, status).await
    }

    async fn query_frames(
        &self,
        query: ConsoleTimelineQuery,
    ) -> ConsoleLogResult<ConsoleTimelinePage> {
        self.0.query_frames(query).await
    }

    async fn query_windowed_frames(
        &self,
        query: ConsoleTimelineWindowQuery,
    ) -> ConsoleLogResult<ConsoleTimelineWindowPage> {
        self.0.query_windowed_frames(query).await
    }

    async fn frame_by_dedupe_key(
        &self,
        dedupe_key: &str,
    ) -> ConsoleLogResult<Option<ConsoleFrame>> {
        self.0.frame_by_dedupe_key(dedupe_key).await
    }

    async fn latest_cursor(&self) -> ConsoleLogResult<Option<ConsoleCursor>> {
        self.0.latest_cursor().await
    }

    async fn clear_frames(&self) -> ConsoleLogResult<()> {
        self.0.clear_frames().await
    }

    async fn record_source_watermark(
        &self,
        runtime_key: &str,
        source_kind: ConsoleFrameSourceKind,
        source_cursor: &str,
    ) -> ConsoleLogResult<()> {
        self.0
            .record_source_watermark(runtime_key, source_kind, source_cursor)
            .await
    }

    async fn source_watermark(
        &self,
        runtime_key: &str,
        source_kind: ConsoleFrameSourceKind,
    ) -> ConsoleLogResult<Option<String>> {
        self.0.source_watermark(runtime_key, source_kind).await
    }
}

/// A runtime built with no retention declares none, and the console it
/// builds declares none: the log keeps every frame, as before the option.
#[tokio::test]
async fn a_runtime_that_declares_no_retention_declares_none_on_its_console() {
    let runtime = builder("console-log-retention-none")
        .build()
        .await
        .expect("runtime");
    assert_eq!(runtime.console_log_retention(), None);
    build_console(&runtime);
    let console = runtime.console_projection.get().expect("the console");
    assert_eq!(console.log_retention(), None);
    runtime.shutdown().await;
}

/// A runtime built with a retention holds it, and the console it builds
/// declares it.
#[tokio::test]
async fn a_runtime_built_with_a_retention_declares_it_on_its_console() {
    let runtime = builder("console-log-retention-built")
        .with_console_log_retention(hour())
        .build()
        .await
        .expect("runtime");
    assert_eq!(runtime.console_log_retention(), Some(hour()));
    build_console(&runtime);
    let console = runtime.console_projection.get().expect("the console");
    assert_eq!(console.log_retention(), Some(hour()));
    runtime.shutdown().await;
}

/// A retention set on a built runtime reaches the console, whether the
/// console is built before the declaration or after it.
#[tokio::test]
async fn a_retention_set_on_a_built_runtime_reaches_its_console() {
    let mut runtime = builder("console-log-retention-set")
        .build()
        .await
        .expect("runtime");
    build_console(&runtime);
    runtime
        .set_console_log_retention(hour())
        .expect("the bundled store removes frames by age");
    assert_eq!(runtime.console_log_retention(), Some(hour()));
    let console = runtime.console_projection.get().expect("the console");
    assert_eq!(console.log_retention(), Some(hour()));

    // A console built over a store set afterwards declares it too.
    runtime.set_console_log_store(Arc::new(InMemoryConsoleLogStore::new()));
    assert!(runtime.console_projection.get().is_none());
    build_console(&runtime);
    let console = runtime.console_projection.get().expect("the next console");
    assert_eq!(console.log_retention(), Some(hour()));
    runtime.shutdown().await;
}

/// A retention is refused over a console log store that cannot remove
/// frames by age: by the build, and on a built runtime, which then holds
/// no retention. A host never runs with a retention that removes nothing.
#[tokio::test]
async fn a_retention_over_a_store_that_cannot_remove_frames_by_age_is_refused() {
    let refused = builder("console-log-retention-refused")
        .with_console_log_store(Arc::new(KeepsTheProvidedForms::default()))
        .with_console_log_retention(hour())
        .build()
        .await;
    assert!(
        refused
            .as_ref()
            .is_err_and(|error| error.to_string().contains("with_console_log_retention()")),
        "the build is refused, and the refusal names the option: {:?}",
        refused.as_ref().err()
    );

    let mut runtime = builder("console-log-retention-refused-later")
        .build()
        .await
        .expect("runtime");
    runtime.set_console_log_store(Arc::new(KeepsTheProvidedForms::default()));
    let refused = runtime.set_console_log_retention(hour());
    assert!(refused.is_err(), "the declaration is refused: {refused:?}");
    assert_eq!(runtime.console_log_retention(), None);
    build_console(&runtime);
    let console = runtime.console_projection.get().expect("the console");
    assert_eq!(console.log_retention(), None);
    runtime.shutdown().await;
}
