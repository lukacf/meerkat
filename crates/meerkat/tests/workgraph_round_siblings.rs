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

/// How many responses the model of the second row makes.
const RESPONSES: usize = 100;

/// The id of the call at `position` in the response numbered `response`.
fn call_id(response: usize, position: usize) -> String {
    format!("call-{response}-{position}")
}

/// A model whose every response holds, in this order, a call of the tool
/// that needs no store and two pairs of WorkGraph writes in which the second
/// names the revision the first leaves: two updates of one item, and a
/// claim and an update of another. After `RESPONSES` of them it answers
/// with text.
struct ResponsesOfDependentWrites {
    requests: AtomicUsize,
    /// The item every response updates twice, and its revision before the
    /// first response.
    updated_twice: (serde_json::Value, u64),
    /// For each response, the item it claims and then updates, and that
    /// item's revision.
    claimed_then_updated: Vec<(serde_json::Value, u64)>,
    /// What a claim adds to an item's revision.
    a_claim_adds: u64,
}

#[async_trait]
impl AgentLlmClient for ResponsesOfDependentWrites {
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
        let response = self.requests.fetch_add(1, Ordering::SeqCst);
        let Some((claimed, before_its_claim)) = self.claimed_then_updated.get(response) else {
            return Ok(LlmStreamResult::new(
                vec![AssistantBlock::Text {
                    text: "done".to_string(),
                    meta: None,
                }],
                StopReason::EndTurn,
                usage,
            ));
        };
        let (updated, before_the_first_response) = &self.updated_twice;
        let revision = before_the_first_response + 2 * u64::try_from(response).unwrap();
        let call = |position: usize, name: &str, args: serde_json::Value| AssistantBlock::ToolUse {
            id: call_id(response, position),
            name: name.to_string(),
            args: serde_json::value::RawValue::from_string(args.to_string()).unwrap(),
            meta: None,
        };
        Ok(LlmStreamResult::new(
            vec![
                call(0, BESIDE, json!({})),
                call(
                    1,
                    "workgraph_update",
                    json!({
                        "id": updated,
                        "expected_revision": revision,
                        "title": format!("first of response {response}"),
                    }),
                ),
                call(
                    2,
                    "workgraph_update",
                    json!({
                        "id": updated,
                        "expected_revision": revision + 1,
                        "title": format!("second of response {response}"),
                    }),
                ),
                call(
                    3,
                    "workgraph_claim",
                    json!({
                        "id": claimed,
                        "expected_revision": before_its_claim,
                        "owner": { "key": { "kind": "label", "id": "a-worker" } },
                    }),
                ),
                call(
                    4,
                    "workgraph_update",
                    json!({
                        "id": claimed,
                        "expected_revision": before_its_claim + self.a_claim_adds,
                        "title": format!("claimed in response {response}"),
                    }),
                ),
            ],
            StopReason::ToolUse,
            usage,
        ))
    }

    fn provider(&self) -> Provider {
        Provider::Anthropic
    }

    fn model(&self) -> &'static str {
        "claude-sonnet-4-5"
    }
}

/// The WorkGraph calls of one response are made in the response's order,
/// through the agent loop: a write that names the revision the write before
/// it leaves is admitted, in each of a hundred responses. The first response
/// is made while the row keeps the file's write lock: its WorkGraph calls
/// wait, the first for the lock and each other one for the call before it,
/// and the tool beside them is answered meanwhile.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_workgraph_calls_of_one_response_are_made_in_its_order() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("workgraph.sqlite3");
    let store = Arc::new(meerkat::SqliteWorkGraphStore::open(&path).expect("the store opens"));
    let grant = meerkat::WorkGraphNamespaceGrant::new("dev", "default").unwrap();
    let service = meerkat::WorkGraphService::with_namespace_grant(store.clone(), grant.clone())
        .expect("a service under the grant");
    let titled = |title: String| meerkat::CreateWorkItemRequest {
        title,
        ..Default::default()
    };
    let id_of =
        |item: &meerkat::WorkItem| serde_json::to_value(&item.id).expect("an item id as JSON");

    // What a claim adds to an item's revision, read from a claim made
    // alone on an item made the same way.
    let alone = service
        .create(titled("claimed alone".to_string()))
        .await
        .expect("an item");
    let claim_alone: meerkat::ClaimWorkItemRequest = serde_json::from_value(json!({
        "id": alone.id,
        "expected_revision": alone.revision,
        "owner": { "key": { "kind": "label", "id": "a-worker" } },
    }))
    .expect("a claim request");
    let a_claim_adds = service
        .claim(claim_alone)
        .await
        .expect("the claim made alone")
        .revision
        - alone.revision;

    let updated_twice = service
        .create(titled("to be updated twice in every response".to_string()))
        .await
        .expect("an item");
    let mut claimed_then_updated = Vec::new();
    for response in 0..RESPONSES {
        claimed_then_updated.push(
            service
                .create(titled(format!("to be claimed in response {response}")))
                .await
                .expect("an item"),
        );
    }

    // The file's write lock, held by a connection of the row's own from
    // before the run until `HOLD` after the first call of the first
    // response is asked.
    let held = meerkat_sqlite::Connection::open(&path).expect("the row's own connection");
    held.execute_batch("BEGIN IMMEDIATE")
        .expect("the row takes the write lock");
    let (asked, first_response_began) = mpsc::channel();
    let releaser = std::thread::spawn(move || {
        first_response_began
            .recv_timeout(Duration::from_secs(30))
            .expect("the first response began");
        std::thread::sleep(HOLD);
        held.execute_batch("ROLLBACK")
            .expect("the row gives the write lock back");
    });

    // The events are read while the run goes on: a hundred responses send
    // more of them than the channel holds.
    let (event_tx, mut event_rx) = tokio::sync::mpsc::channel(4096);
    let (run_ended, mut the_run_ended) = tokio::sync::oneshot::channel::<()>();
    let events = tokio::spawn(async move {
        let mut events = Vec::new();
        loop {
            tokio::select! {
                event = event_rx.recv() => match event {
                    Some(event) => events.push(event),
                    None => break,
                },
                _ = &mut the_run_ended => {
                    while let Ok(event) = event_rx.try_recv() {
                        events.push(event);
                    }
                    break;
                }
            }
        }
        events
    });

    let mut config = Config::default();
    config.agent.max_turns = Some(u32::try_from(RESPONSES).unwrap() + 20);
    let build = AgentBuildConfig {
        agent_llm_client_override: Some(Arc::new(ResponsesOfDependentWrites {
            requests: AtomicUsize::new(0),
            updated_twice: (id_of(&updated_twice), updated_twice.revision),
            claimed_then_updated: claimed_then_updated
                .iter()
                .map(|item| (id_of(item), item.revision))
                .collect(),
            a_claim_adds,
        })),
        override_builtins: ToolCategoryOverride::Disable,
        override_workgraph: ToolCategoryOverride::Enable,
        realm_id: Some(RealmId::parse("dev").expect("a realm")),
        workgraph_namespace_grant: Some(grant),
        workgraph_tools: Some(Arc::new(meerkat::WorkGraphToolSurface::new(
            service.clone(),
        ))),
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
        .build_agent(build, &config)
        .await
        .expect("the build");
    let result = tokio::time::timeout(
        Duration::from_secs(120),
        agent.run("make the calls".to_string().into()),
    )
    .await
    .expect("the run ends")
    .expect("the run");
    releaser.join().expect("the lock was given back");
    let _ = run_ended.send(());
    let events = events.await.expect("the events of the run");
    assert_eq!(
        result.turns,
        u32::try_from(RESPONSES).unwrap() + 1,
        "a hundred responses of tool calls, then the answer"
    );

    // No call of any response was refused.
    let mut completed = std::collections::BTreeMap::new();
    for event in events {
        if let AgentEvent::ToolExecutionCompleted {
            id,
            name,
            is_error,
            duration_ms,
        } = event
        {
            assert!(!is_error, "{name} ({id}) answered an error");
            completed.insert(id, duration_ms);
        }
    }
    assert_eq!(
        completed.len(),
        5 * RESPONSES,
        "every call of every response was made"
    );

    // The first response was made under the row's lock: the tool beside
    // the WorkGraph calls was answered while they waited.
    let hold_ms = u64::try_from(HOLD.as_millis()).unwrap();
    let took = |position: usize| {
        *completed
            .get(&call_id(0, position))
            .expect("a call of the first response")
    };
    assert!(
        took(0) < hold_ms / 2,
        "the tool beside the WorkGraph calls was not held by them: {} ms",
        took(0)
    );
    for position in 1..5 {
        assert!(
            took(position) >= hold_ms / 2,
            "call {position} of the first response waited, for the lock or for the call \
             before it: {} ms of a hold of {hold_ms} ms",
            took(position)
        );
    }

    // What the calls wrote, in their order.
    let after = service
        .get(None, None, updated_twice.id.clone())
        .await
        .expect("the item updated twice in every response");
    assert_eq!(
        after.revision,
        updated_twice.revision + 2 * u64::try_from(RESPONSES).unwrap()
    );
    assert_eq!(after.title, format!("second of response {}", RESPONSES - 1));
    for (response, item) in claimed_then_updated.iter().enumerate() {
        let after = service
            .get(None, None, item.id.clone())
            .await
            .expect("an item claimed and updated in one response");
        assert!(after.claim.is_some(), "the claim of response {response}");
        assert_eq!(after.title, format!("claimed in response {response}"));
    }
}
