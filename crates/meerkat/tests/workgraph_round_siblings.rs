#![cfg(all(feature = "workgraph", not(target_arch = "wasm32")))]
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::large_futures
)]
//! One round of tool calls in which a WorkGraph call waits for its store.
//!
//! The tool calls of one model round are polled by one task, and the time
//! recorded for a call (`tool_execution_completed.duration_ms`) runs from
//! its first poll to its answer. A call on the SQLite WorkGraph store that
//! waits, here for the file's write lock, must not hold the other calls of
//! its round: a tool that needs no store is answered while the WorkGraph
//! call still waits, and the time recorded for it is its own.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, mpsc};
use std::time::Duration;

use async_trait::async_trait;
use meerkat::{
    AgentBuildConfig, AgentError, AgentEvent, AgentFactory, AgentLlmClient, LlmStreamResult,
};
use meerkat_core::lifecycle::run_primitive::ProviderParamsOverride;
use meerkat_core::{
    AgentToolDispatcher, AssistantBlock, Config, Provider, RealmId, StopReason, ToolCallView,
    ToolCategoryOverride, ToolDef, ToolDispatchOutcome, ToolError, ToolResult, TurnUsage, Usage,
};
use serde_json::json;

/// The tool of the round that needs no store.
const BESIDE: &str = "needs_no_store";
/// The WorkGraph write of the round.
const WRITE: &str = "workgraph_create";
/// How long the row keeps the file's write lock once the round has begun.
const HOLD: Duration = Duration::from_millis(1_500);

/// A model that asks, in one round, for the tool that needs no store and
/// then for a WorkGraph write, and answers the results of the round with
/// text.
struct OneRoundOfTwoCalls {
    requests: AtomicUsize,
}

#[async_trait]
impl AgentLlmClient for OneRoundOfTwoCalls {
    async fn stream_response(
        &self,
        _messages: &[meerkat::Message],
        _tools: &[Arc<ToolDef>],
        _max_tokens: u32,
        _temperature: Option<f32>,
        _provider_params: Option<&ProviderParamsOverride>,
    ) -> Result<LlmStreamResult, AgentError> {
        let usage =
            TurnUsage::host_declared(self.provider(), self.model(), Usage::default()).into_inner();
        let call = |id: &str, name: &str, args: serde_json::Value| AssistantBlock::ToolUse {
            id: id.to_string(),
            name: name.to_string(),
            args: serde_json::value::RawValue::from_string(args.to_string()).unwrap(),
            meta: None,
        };
        Ok(if self.requests.fetch_add(1, Ordering::SeqCst) == 0 {
            LlmStreamResult::new(
                vec![
                    call("call-beside", BESIDE, json!({})),
                    call(
                        "call-write",
                        WRITE,
                        json!({ "title": "written in a round" }),
                    ),
                ],
                StopReason::ToolUse,
                usage,
            )
        } else {
            LlmStreamResult::new(
                vec![AssistantBlock::Text {
                    text: "done".to_string(),
                    meta: None,
                }],
                StopReason::EndTurn,
                usage,
            )
        })
    }

    fn provider(&self) -> Provider {
        Provider::Anthropic
    }

    fn model(&self) -> &'static str {
        "claude-sonnet-4-5"
    }
}

/// The tool beside the WorkGraph tools: it needs no store. It says when it
/// is asked and then waits for one turn of its task, as a tool does that
/// waits for anything of its own, so it is answered at the next poll of the
/// round.
struct ToolBesideTheStore {
    tools: Arc<[Arc<ToolDef>]>,
    asked: mpsc::Sender<()>,
}

#[async_trait]
impl AgentToolDispatcher for ToolBesideTheStore {
    fn tools(&self) -> Arc<[Arc<ToolDef>]> {
        Arc::clone(&self.tools)
    }

    async fn dispatch(&self, call: ToolCallView<'_>) -> Result<ToolDispatchOutcome, ToolError> {
        let _ = self.asked.send(());
        tokio::task::yield_now().await;
        Ok(ToolResult::new(call.id.to_string(), "answered".to_string(), false).into())
    }
}

/// A WorkGraph write that waits for the file's write lock does not hold the
/// tool beside it in its round: the time recorded for that tool does not
/// include the wait, and the write is made once the lock is free.
///
/// The WorkGraph tools are mounted as a host mounts them (a tool surface
/// over a SQLite store, under a namespace grant), the tool beside them as
/// an external tool of the build.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_workgraph_call_that_waits_does_not_hold_the_other_calls_of_its_round() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("workgraph.sqlite3");
    let store = Arc::new(meerkat::SqliteWorkGraphStore::open(&path).expect("the store opens"));
    let grant = meerkat::WorkGraphNamespaceGrant::new("dev", "default").unwrap();
    let service = |store: &Arc<meerkat::SqliteWorkGraphStore>| {
        meerkat::WorkGraphService::with_namespace_grant(store.clone(), grant.clone())
            .expect("a service under the grant")
    };
    // The store's file exists and holds its tables before the row takes
    // the lock.
    assert!(
        service(&store)
            .list(meerkat::WorkItemFilter::default())
            .await
            .expect("the first list")
            .is_empty()
    );

    // The file's write lock, held by a connection of the row's own from
    // before the run until `HOLD` after the first call of the round is
    // asked.
    let held = meerkat_sqlite::Connection::open(&path).expect("the row's own connection");
    held.execute_batch("BEGIN IMMEDIATE")
        .expect("the row takes the write lock");
    let (asked, round_began) = mpsc::channel();
    let releaser = std::thread::spawn(move || {
        round_began
            .recv_timeout(Duration::from_secs(30))
            .expect("the round began");
        std::thread::sleep(HOLD);
        held.execute_batch("ROLLBACK")
            .expect("the row gives the write lock back");
    });

    let (event_tx, mut event_rx) = tokio::sync::mpsc::channel(4096);
    let build = AgentBuildConfig {
        agent_llm_client_override: Some(Arc::new(OneRoundOfTwoCalls {
            requests: AtomicUsize::new(0),
        })),
        override_builtins: ToolCategoryOverride::Disable,
        override_workgraph: ToolCategoryOverride::Enable,
        realm_id: Some(RealmId::parse("dev").expect("a realm")),
        workgraph_namespace_grant: Some(grant.clone()),
        workgraph_tools: Some(Arc::new(meerkat::WorkGraphToolSurface::new(service(
            &store,
        )))),
        external_tools: Some(Arc::new(ToolBesideTheStore {
            tools: Arc::from([Arc::new(ToolDef::new(
                BESIDE,
                "Answers at once; reads and writes no store",
                json!({ "type": "object" }),
            ))]),
            asked,
        })),
        event_tx: Some(event_tx),
        ..AgentBuildConfig::new("claude-sonnet-4-5")
    };
    let mut agent = AgentFactory::new(temp.path().join("sessions"))
        .build_agent(build, &Config::default())
        .await
        .expect("the build");
    let result = tokio::time::timeout(
        Duration::from_secs(45),
        agent.run("make the two calls".to_string().into()),
    )
    .await
    .expect("the run ends once the lock is free")
    .expect("the run");
    releaser.join().expect("the lock was given back");
    assert_eq!(result.turns, 2, "one round of tools, then the answer");

    let mut recorded = std::collections::BTreeMap::new();
    while let Ok(event) = event_rx.try_recv() {
        if let AgentEvent::ToolExecutionCompleted {
            name,
            is_error,
            duration_ms,
            ..
        } = event
        {
            assert!(!is_error, "{name} answered an error");
            recorded.insert(name, duration_ms);
        }
    }
    let hold_ms = u64::try_from(HOLD.as_millis()).unwrap();
    let write_ms = *recorded.get(WRITE).expect("the write was recorded");
    let beside_ms = *recorded
        .get(BESIDE)
        .expect("the tool beside the write was recorded");
    assert!(
        write_ms >= hold_ms / 2,
        "the write waited for the lock: {write_ms} ms of a hold of {hold_ms} ms"
    );
    assert!(
        beside_ms < hold_ms / 2,
        "the tool beside the write was not held by it: {beside_ms} ms beside a write of \
         {write_ms} ms that waited for a lock held {hold_ms} ms"
    );

    // The write was made.
    let titles: Vec<String> = service(&store)
        .list(meerkat::WorkItemFilter::default())
        .await
        .expect("the list")
        .into_iter()
        .map(|item| item.title)
        .collect();
    assert_eq!(titles, ["written in a round"]);
}
