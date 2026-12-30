#![allow(clippy::large_futures)]

//! Regression tests for RPC surface response shapes and method contracts.
//!
//! Deterministic (mock LLM, no API keys, no `#[ignore]`). Runs in `cargo rct`.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use futures::stream;
use meerkat::AgentFactory;
use meerkat_client::{LlmClient, LlmError};
use meerkat_contracts::ContractVersion;
use meerkat_core::{BlobStore, Config, ConfigRuntime, MemoryConfigStore, StopReason};
use meerkat_rpc::server::RpcServer;
use meerkat_rpc::session_runtime::SessionRuntime;
use meerkat_store::MemoryBlobStore;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::time::timeout;

// ---------------------------------------------------------------------------
// Mock LLM client
// ---------------------------------------------------------------------------

fn provider_for_successful_rpc_test_model(model: &str) -> meerkat_core::Provider {
    if model.starts_with("claude-") {
        meerkat_core::Provider::Anthropic
    } else if model.starts_with("gpt-") || model.starts_with("o1-") {
        meerkat_core::Provider::OpenAI
    } else if model.starts_with("gemini-") {
        meerkat_core::Provider::Gemini
    } else {
        meerkat_core::Provider::Other
    }
}

struct MockLlmClient;

#[async_trait]
impl LlmClient for MockLlmClient {
    fn project_replay_messages(
        &self,
        messages: &[meerkat_core::Message],
    ) -> Result<Vec<meerkat_core::Message>, meerkat_client::LlmError> {
        Ok(messages.to_vec())
    }

    fn stream<'a>(
        &'a self,
        request: &'a meerkat_client::LlmRequest,
    ) -> Pin<Box<dyn futures::Stream<Item = Result<meerkat_client::LlmEvent, LlmError>> + Send + 'a>>
    {
        Box::pin(stream::iter(vec![
            Ok(meerkat_client::LlmEvent::TextDelta {
                delta: "Hello from mock".to_string(),
                meta: None,
            }),
            Ok(meerkat_client::LlmEvent::UsageUpdate {
                usage: meerkat_core::TurnUsage::host_declared(
                    provider_for_successful_rpc_test_model(&request.model),
                    &request.model,
                    meerkat_core::Usage::default(),
                ),
            }),
            Ok(meerkat_client::LlmEvent::Done {
                outcome: meerkat_client::LlmDoneOutcome::success(StopReason::EndTurn),
            }),
        ]))
    }

    fn provider(&self) -> meerkat_core::Provider {
        meerkat_core::Provider::Other
    }

    async fn health_check(&self) -> Result<(), LlmError> {
        Ok(())
    }
}

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

const TIMEOUT: Duration = Duration::from_secs(5);

fn spawn_test_server() -> (
    tokio::io::DuplexStream,
    BufReader<tokio::io::DuplexStream>,
    tokio::task::JoinHandle<Result<(), meerkat_rpc::server::ServerError>>,
) {
    spawn_test_server_over(None)
}

/// The test server; with `document`, its configuration is that document
/// file (the test's own, so the test can rewrite it), and otherwise a store
/// with no document.
fn spawn_test_server_over(
    document: Option<&std::path::Path>,
) -> (
    tokio::io::DuplexStream,
    BufReader<tokio::io::DuplexStream>,
    tokio::task::JoinHandle<Result<(), meerkat_rpc::server::ServerError>>,
) {
    let (writer, reader, handle, _store) = spawn_test_server_of(document, true);
    (writer, reader, handle)
}

/// [`spawn_test_server_over`], with the server's config store. With
/// `config_runtime` false the server has no config runtime, as a host
/// that composes the server over a store of its own may: its config
/// writes go to the store as they are sent.
fn spawn_test_server_of(
    document: Option<&std::path::Path>,
    config_runtime: bool,
) -> (
    tokio::io::DuplexStream,
    BufReader<tokio::io::DuplexStream>,
    tokio::task::JoinHandle<Result<(), meerkat_rpc::server::ServerError>>,
    Arc<dyn meerkat_core::ConfigStore>,
) {
    let temp = tempfile::tempdir().unwrap();
    let factory = AgentFactory::new(temp.path().join("sessions"));
    let config = Config::default();
    let store: Arc<dyn meerkat::SessionStore> = Arc::new(meerkat::MemoryStore::new());
    let blob_store: Arc<dyn BlobStore> = Arc::new(MemoryBlobStore::new());
    let runtime = SessionRuntime::new(
        factory,
        config,
        10,
        meerkat::PersistenceBundle::new(
            store,
            Arc::new(meerkat_runtime::InMemoryRuntimeStore::new()),
            blob_store,
        )
        .expect("construct runtime authority"),
        meerkat_rpc::router::NotificationSink::noop(),
    )
    .expect("compose the RPC session runtime");
    let config_store: Arc<dyn meerkat_core::ConfigStore> = match document {
        Some(path) => Arc::new(meerkat_core::FileConfigStore::new(
            path.to_path_buf(),
            meerkat_models::canonical(),
        )),
        None => Arc::new(MemoryConfigStore::new(
            Config::default(),
            meerkat_models::canonical(),
        )),
    };
    runtime.set_default_llm_client(Some(Arc::new(MockLlmClient)));
    // A document's generation sidecar lies beside it, as a host's does: a
    // write takes the fence of each file it writes, and two unrelated
    // directories share no fence set.
    let state_path = document.map_or_else(
        || temp.path().join("config_state.json"),
        |path| path.with_file_name("config_state.json"),
    );
    if config_runtime {
        runtime.set_config_runtime(Arc::new(ConfigRuntime::new(
            Arc::clone(&config_store),
            state_path,
        )));
    }
    let runtime = Arc::new(runtime);
    let served_store = Arc::clone(&config_store);

    let (server_reader, client_writer) = tokio::io::duplex(4096);
    let (client_reader, server_writer) = tokio::io::duplex(4096);

    let server_handle = tokio::spawn(async move {
        let _temp = temp;
        let reader = BufReader::new(server_reader);
        let mut server = RpcServer::new(reader, server_writer, runtime, config_store)
            .expect("construct runtime authority");
        server.run().await
    });

    let client_reader = BufReader::new(client_reader);
    (client_writer, client_reader, server_handle, served_store)
}

async fn send_request(writer: &mut tokio::io::DuplexStream, request: &serde_json::Value) {
    let line = format!("{}\n", serde_json::to_string(request).unwrap());
    writer.write_all(line.as_bytes()).await.unwrap();
    writer.flush().await.unwrap();
}

async fn read_line_json(reader: &mut BufReader<tokio::io::DuplexStream>) -> serde_json::Value {
    let mut line = String::new();
    reader.read_line(&mut line).await.unwrap();
    assert!(!line.is_empty(), "Expected a JSONL line but got EOF");
    serde_json::from_str(&line).unwrap()
}

async fn read_response(reader: &mut BufReader<tokio::io::DuplexStream>) -> serde_json::Value {
    loop {
        let value = timeout(TIMEOUT, read_line_json(reader))
            .await
            .expect("timed out waiting for response");
        if value.get("id").is_some() {
            return value;
        }
    }
}

/// Helper: create a session and return (session_id, create_response).
async fn create_session(
    writer: &mut tokio::io::DuplexStream,
    reader: &mut BufReader<tokio::io::DuplexStream>,
    id: u64,
    prompt: &str,
) -> (String, serde_json::Value) {
    let req = serde_json::json!({
        "jsonrpc": "2.0",
        "id": id,
        "method": "session/create",
        "params": {"prompt": prompt}
    });
    send_request(writer, &req).await;
    let resp = read_response(reader).await;
    assert!(resp["error"].is_null(), "session/create failed: {resp}");
    let session_id = resp["result"]["session_id"].as_str().unwrap().to_string();
    (session_id, resp)
}

// ---------------------------------------------------------------------------
// 1. session_create_response_has_all_wire_fields
// ---------------------------------------------------------------------------

#[tokio::test]
async fn session_create_response_has_all_wire_fields() {
    let (mut writer, mut reader, handle) = spawn_test_server();

    let (_sid, resp) = create_session(&mut writer, &mut reader, 1, "Hi").await;
    let r = &resp["result"];

    // WireRunResult fields
    assert!(r["session_id"].is_string(), "session_id should be string");
    assert!(r["text"].is_string(), "text should be string");
    assert!(r["turns"].is_number(), "turns should be number");
    assert!(r["tool_calls"].is_number(), "tool_calls should be number");

    // WireUsage sub-fields
    assert!(r["usage"].is_object(), "usage should be object");
    assert!(
        r["usage"]["input_tokens"].is_number(),
        "usage.input_tokens should be number"
    );
    assert!(
        r["usage"]["output_tokens"].is_number(),
        "usage.output_tokens should be number"
    );
    assert!(
        r["usage"]["total_tokens"].is_number(),
        "usage.total_tokens should be number"
    );

    drop(writer);
    handle.await.unwrap().unwrap();
}

#[tokio::test]
async fn deferred_session_with_inline_external_tools_materializes_on_turn_start() {
    let (mut writer, mut reader, handle) = spawn_test_server();

    let init_req = serde_json::json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "initialize",
        "params": {}
    });
    send_request(&mut writer, &init_req).await;
    let init_resp = read_response(&mut reader).await;
    assert!(
        init_resp["error"].is_null(),
        "initialize failed: {init_resp}"
    );

    let create_req = serde_json::json!({
        "jsonrpc": "2.0",
        "id": 2,
        "method": "session/create",
        "params": {
            "prompt": "hello",
            "initial_turn": "deferred",
            "enable_shell": true,
            "enable_builtins": true,
            "keep_alive": false,
            "external_tools": [
                {
                    "name": "linear_graphql",
                    "description": "Execute GraphQL",
                    "input_schema": {
                        "type": "object",
                        "properties": {
                            "query": { "type": "string" },
                            "variables": { "type": "object" }
                        },
                        "required": ["query"],
                        "additionalProperties": false
                    }
                }
            ]
        }
    });
    send_request(&mut writer, &create_req).await;
    let create_resp = read_response(&mut reader).await;
    assert!(
        create_resp["error"].is_null(),
        "deferred session/create with inline external_tools failed: {create_resp}"
    );
    let session_id = create_resp["result"]["session_id"]
        .as_str()
        .expect("deferred session/create should return a session_id")
        .to_string();

    let turn_req = serde_json::json!({
        "jsonrpc": "2.0",
        "id": 3,
        "method": "turn/start",
        "params": {
            "session_id": &session_id,
            "prompt": "continue"
        }
    });
    send_request(&mut writer, &turn_req).await;
    let turn_resp = read_response(&mut reader).await;
    assert!(
        turn_resp["error"].is_null(),
        "turn/start must materialize the deferred session_id returned by session/create: {turn_resp}"
    );
    assert_eq!(
        turn_resp["result"]["session_id"].as_str(),
        Some(session_id.as_str())
    );
    let text = turn_resp["result"]["text"]
        .as_str()
        .expect("turn/start result should include text");
    assert!(
        text.contains("Hello from mock"),
        "expected mock model text from materialized first turn, got: {text}"
    );

    drop(writer);
    handle.await.unwrap().unwrap();
}

// ---------------------------------------------------------------------------
// 2. session_read_response_has_all_wire_fields
// ---------------------------------------------------------------------------

#[tokio::test]
async fn session_read_response_has_all_wire_fields() {
    let (mut writer, mut reader, handle) = spawn_test_server();

    let (sid, _) = create_session(&mut writer, &mut reader, 1, "Hi").await;

    let read_req = serde_json::json!({
        "jsonrpc": "2.0",
        "id": 2,
        "method": "session/read",
        "params": {"session_id": sid}
    });
    send_request(&mut writer, &read_req).await;
    let resp = read_response(&mut reader).await;
    assert!(resp["error"].is_null(), "session/read failed: {resp}");

    let r = &resp["result"];
    // WireSessionInfo fields
    assert!(r["session_id"].is_string(), "session_id should be string");
    assert!(r["created_at"].is_number(), "created_at should be number");
    assert!(r["updated_at"].is_number(), "updated_at should be number");
    assert!(
        r["message_count"].is_number(),
        "message_count should be number"
    );
    assert!(r["is_active"].is_boolean(), "is_active should be boolean");
    // last_assistant_text may be null or string; verify presence
    assert!(
        r.get("last_assistant_text").is_some(),
        "last_assistant_text should be present"
    );

    drop(writer);
    handle.await.unwrap().unwrap();
}

// ---------------------------------------------------------------------------
// 3. session_list_response_shape
// ---------------------------------------------------------------------------

#[tokio::test]
async fn session_list_response_shape() {
    let (mut writer, mut reader, handle) = spawn_test_server();

    let (_sid1, _) = create_session(&mut writer, &mut reader, 1, "First").await;
    let (_sid2, _) = create_session(&mut writer, &mut reader, 2, "Second").await;

    let list_req = serde_json::json!({
        "jsonrpc": "2.0",
        "id": 3,
        "method": "session/list"
    });
    send_request(&mut writer, &list_req).await;
    let resp = read_response(&mut reader).await;
    assert!(resp["error"].is_null(), "session/list failed: {resp}");

    let sessions = resp["result"]["sessions"]
        .as_array()
        .expect("sessions should be array");
    assert!(sessions.len() >= 2, "Expected at least 2 sessions");

    for s in sessions {
        assert!(s["session_id"].is_string(), "session_id should be string");
        assert!(s["created_at"].is_number(), "created_at should be number");
        assert!(s["updated_at"].is_number(), "updated_at should be number");
        assert!(
            s["message_count"].is_number(),
            "message_count should be number"
        );
        assert!(s["is_active"].is_boolean(), "is_active should be boolean");
    }

    drop(writer);
    handle.await.unwrap().unwrap();
}

// ---------------------------------------------------------------------------
// 4. full_lifecycle_create_turn_read_archive_verify
// ---------------------------------------------------------------------------

#[tokio::test]
async fn full_lifecycle_create_turn_read_archive_verify() {
    let (mut writer, mut reader, handle) = spawn_test_server();

    // Create
    let (sid, _) = create_session(&mut writer, &mut reader, 1, "Hello").await;

    // Turn
    let turn_req = serde_json::json!({
        "jsonrpc": "2.0",
        "id": 2,
        "method": "turn/start",
        "params": {"session_id": &sid, "prompt": "Follow up"}
    });
    send_request(&mut writer, &turn_req).await;
    let turn_resp = read_response(&mut reader).await;
    assert!(
        turn_resp["error"].is_null(),
        "turn/start failed: {turn_resp}"
    );

    // Read — message_count should be > 0
    let read_req = serde_json::json!({
        "jsonrpc": "2.0",
        "id": 3,
        "method": "session/read",
        "params": {"session_id": &sid}
    });
    send_request(&mut writer, &read_req).await;
    let read_resp = read_response(&mut reader).await;
    assert!(
        read_resp["error"].is_null(),
        "session/read failed: {read_resp}"
    );
    let msg_count = read_resp["result"]["message_count"].as_u64().unwrap();
    assert!(msg_count > 0, "message_count should be > 0 after turns");

    // Archive
    let archive_req = serde_json::json!({
        "jsonrpc": "2.0",
        "id": 4,
        "method": "session/archive",
        "params": {"session_id": &sid}
    });
    send_request(&mut writer, &archive_req).await;
    let archive_resp = read_response(&mut reader).await;
    assert!(
        archive_resp["error"].is_null(),
        "session/archive failed: {archive_resp}"
    );
    assert_eq!(archive_resp["result"]["archived"], true);

    // List — should not contain the archived session
    let list_req = serde_json::json!({
        "jsonrpc": "2.0",
        "id": 5,
        "method": "session/list"
    });
    send_request(&mut writer, &list_req).await;
    let list_resp = read_response(&mut reader).await;
    assert!(
        list_resp["error"].is_null(),
        "session/list failed: {list_resp}"
    );
    let sessions = list_resp["result"]["sessions"].as_array().unwrap();
    let ids: Vec<&str> = sessions
        .iter()
        .filter_map(|s| s["session_id"].as_str())
        .collect();
    assert!(
        !ids.contains(&sid.as_str()),
        "Archived session should not appear in list"
    );

    // Read after archive — may return error (session not found) or
    // return the session with is_active=false, depending on the runtime.
    let read_req2 = serde_json::json!({
        "jsonrpc": "2.0",
        "id": 6,
        "method": "session/read",
        "params": {"session_id": &sid}
    });
    send_request(&mut writer, &read_req2).await;
    let read_resp2 = read_response(&mut reader).await;
    if read_resp2["error"].is_null() {
        // Ephemeral service: session still readable but inactive
        assert_eq!(
            read_resp2["result"]["is_active"], false,
            "Archived session should be marked inactive"
        );
    } else {
        // Persistent service: session removed entirely
        assert!(read_resp2["error"].is_object());
    }

    drop(writer);
    handle.await.unwrap().unwrap();
}

// ---------------------------------------------------------------------------
// 5. session_labels_roundtrip
// ---------------------------------------------------------------------------

#[tokio::test]
async fn session_labels_roundtrip() {
    let (mut writer, mut reader, handle) = spawn_test_server();

    let req = serde_json::json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "session/create",
        "params": {
            "prompt": "Hello",
            "labels": {"env": "test", "team": "backend"}
        }
    });
    send_request(&mut writer, &req).await;
    let create_resp = read_response(&mut reader).await;
    assert!(
        create_resp["error"].is_null(),
        "session/create with labels failed: {create_resp}"
    );
    let sid = create_resp["result"]["session_id"]
        .as_str()
        .unwrap()
        .to_string();

    // Read back and verify labels
    let read_req = serde_json::json!({
        "jsonrpc": "2.0",
        "id": 2,
        "method": "session/read",
        "params": {"session_id": &sid}
    });
    send_request(&mut writer, &read_req).await;
    let read_resp = read_response(&mut reader).await;
    assert!(
        read_resp["error"].is_null(),
        "session/read failed: {read_resp}"
    );
    let labels = &read_resp["result"]["labels"];
    assert_eq!(labels["env"], "test");
    assert_eq!(labels["team"], "backend");

    drop(writer);
    handle.await.unwrap().unwrap();
}

// ---------------------------------------------------------------------------
// 5b. the labels a session was created with, in the session list
// ---------------------------------------------------------------------------

/// The entry `session/list` answers for the session `sid`, or `None` when
/// the list leaves the session out. `filter`, when given, is the list's
/// `labels` parameter.
async fn listed_session(
    writer: &mut tokio::io::DuplexStream,
    reader: &mut BufReader<tokio::io::DuplexStream>,
    id: u64,
    sid: &str,
    filter: Option<serde_json::Value>,
) -> Option<serde_json::Value> {
    let mut params = serde_json::Map::new();
    if let Some(filter) = filter {
        params.insert("labels".to_string(), filter);
    }
    let req = serde_json::json!({
        "jsonrpc": "2.0",
        "id": id,
        "method": "session/list",
        "params": params,
    });
    send_request(writer, &req).await;
    let resp = read_response(reader).await;
    assert!(resp["error"].is_null(), "session/list failed: {resp}");
    resp["result"]["sessions"]
        .as_array()
        .expect("sessions should be array")
        .iter()
        .find(|session| session["session_id"] == sid)
        .cloned()
}

/// Create a session with `labels` and run its first turn; answers its id.
async fn create_labelled_session(
    writer: &mut tokio::io::DuplexStream,
    reader: &mut BufReader<tokio::io::DuplexStream>,
    id: u64,
    labels: &serde_json::Value,
) -> String {
    let req = serde_json::json!({
        "jsonrpc": "2.0",
        "id": id,
        "method": "session/create",
        "params": {"prompt": "Hello", "labels": labels}
    });
    send_request(writer, &req).await;
    let resp = read_response(reader).await;
    assert!(
        resp["error"].is_null(),
        "session/create with labels failed: {resp}"
    );
    resp["result"]["session_id"].as_str().unwrap().to_string()
}

// A session keeps the labels it was created with in the session list. The
// list shows them while the session waits for its first turn, and it shows
// them once that turn has run and the session is read from the store.
#[tokio::test]
async fn a_sessions_labels_are_in_the_list_before_and_after_its_first_turn() {
    let (mut writer, mut reader, handle) = spawn_test_server();
    let labels = serde_json::json!({"env": "test", "team": "backend"});

    let init_req = serde_json::json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "initialize",
        "params": {}
    });
    send_request(&mut writer, &init_req).await;
    let init_resp = read_response(&mut reader).await;
    assert!(
        init_resp["error"].is_null(),
        "initialize failed: {init_resp}"
    );

    let create_req = serde_json::json!({
        "jsonrpc": "2.0",
        "id": 2,
        "method": "session/create",
        "params": {"prompt": "Hello", "initial_turn": "deferred", "labels": &labels}
    });
    send_request(&mut writer, &create_req).await;
    let create_resp = read_response(&mut reader).await;
    assert!(
        create_resp["error"].is_null(),
        "deferred session/create with labels failed: {create_resp}"
    );
    let sid = create_resp["result"]["session_id"]
        .as_str()
        .unwrap()
        .to_string();

    let before = listed_session(&mut writer, &mut reader, 3, &sid, None)
        .await
        .expect("a session that waits for its first turn is listed");
    assert_eq!(before["labels"], labels, "before the first turn: {before}");

    let turn_req = serde_json::json!({
        "jsonrpc": "2.0",
        "id": 4,
        "method": "turn/start",
        "params": {"session_id": &sid, "prompt": "continue"}
    });
    send_request(&mut writer, &turn_req).await;
    let turn_resp = read_response(&mut reader).await;
    assert!(
        turn_resp["error"].is_null(),
        "turn/start failed: {turn_resp}"
    );

    let after = listed_session(&mut writer, &mut reader, 5, &sid, None)
        .await
        .expect("a session that has run is listed");
    assert_eq!(after["labels"], labels, "after the first turn: {after}");

    drop(writer);
    handle.await.unwrap().unwrap();
}

// A list filtered by a label returns the sessions that carry it, a session
// that has run among them, and leaves out a session with another value and
// a session without labels.
#[tokio::test]
async fn a_session_list_filtered_by_a_label_returns_a_session_that_has_run() {
    let (mut writer, mut reader, handle) = spawn_test_server();
    let wanted = create_labelled_session(
        &mut writer,
        &mut reader,
        1,
        &serde_json::json!({"env": "test", "team": "backend"}),
    )
    .await;
    let other = create_labelled_session(
        &mut writer,
        &mut reader,
        2,
        &serde_json::json!({"env": "production"}),
    )
    .await;
    let (unlabelled, _) = create_session(&mut writer, &mut reader, 3, "Hello").await;

    let filter = serde_json::json!({"env": "test"});
    assert!(
        listed_session(&mut writer, &mut reader, 4, &wanted, Some(filter.clone()))
            .await
            .is_some(),
        "the list filtered by a label holds the session that carries it"
    );
    for (id, left_out) in [(5, &other), (6, &unlabelled)] {
        assert!(
            listed_session(&mut writer, &mut reader, id, left_out, Some(filter.clone()))
                .await
                .is_none(),
            "the list filtered by a label leaves out a session without it"
        );
    }

    drop(writer);
    handle.await.unwrap().unwrap();
}

/// The realm the restart rows open.
const LABELS_REALM: &str = "session-labels";

/// The test server over a SQLite realm in `root`, with its runtime, so that
/// a row can stop it and open the realm again as a restarted process does.
async fn spawn_sqlite_test_server(
    root: &std::path::Path,
) -> (
    tokio::io::DuplexStream,
    BufReader<tokio::io::DuplexStream>,
    tokio::task::JoinHandle<Result<(), meerkat_rpc::server::ServerError>>,
    Arc<SessionRuntime>,
) {
    let (_manifest, bundle) = meerkat::open_realm_persistence_in(
        root,
        LABELS_REALM,
        Some(meerkat_store::RealmBackend::Sqlite),
        None,
    )
    .await
    .expect("open the SQLite realm");
    let runtime = SessionRuntime::new(
        AgentFactory::new(root.join("sessions")),
        Config::default(),
        10,
        bundle,
        meerkat_rpc::router::NotificationSink::noop(),
    )
    .expect("compose the RPC session runtime");
    runtime.set_realm_context(
        Some(meerkat_core::connection::RealmId::parse(LABELS_REALM).expect("realm id")),
        None,
        None,
    );
    runtime.set_default_llm_client(Some(Arc::new(MockLlmClient)));
    let runtime = Arc::new(runtime);
    let config_store: Arc<dyn meerkat_core::ConfigStore> = Arc::new(MemoryConfigStore::new(
        Config::default(),
        meerkat_models::canonical(),
    ));

    let (server_reader, client_writer) = tokio::io::duplex(4096);
    let (client_reader, server_writer) = tokio::io::duplex(4096);
    let served = Arc::clone(&runtime);
    let server_handle = tokio::spawn(async move {
        let reader = BufReader::new(server_reader);
        let mut server = RpcServer::new(reader, server_writer, served, config_store)
            .expect("construct runtime authority");
        server.run().await
    });
    (
        client_writer,
        BufReader::new(client_reader),
        server_handle,
        runtime,
    )
}

// The labels are stored with the session, not kept by the process that
// created it. Over a SQLite realm a session is created with labels and runs
// its first turn; the server stops and a new one opens the same realm. The
// list answers the labels there, a list filtered by one of them holds the
// session, and `session/read` answers them, before the session runs again
// and after it.
#[tokio::test]
async fn a_sessions_labels_are_in_the_list_and_in_its_read_after_a_restart() {
    let root = tempfile::tempdir().unwrap();
    let labels = serde_json::json!({"env": "test", "team": "backend"});

    let (mut writer, mut reader, handle, runtime) = spawn_sqlite_test_server(root.path()).await;
    let sid = create_labelled_session(&mut writer, &mut reader, 1, &labels).await;
    drop(writer);
    handle.await.unwrap().unwrap();
    runtime.shutdown().await;
    drop(runtime);

    let (mut writer, mut reader, handle, runtime) = spawn_sqlite_test_server(root.path()).await;
    let listed = listed_session(&mut writer, &mut reader, 1, &sid, None)
        .await
        .expect("the stored session is listed after the restart");
    assert_eq!(
        listed["labels"], labels,
        "the list after a restart: {listed}"
    );
    assert!(
        listed_session(
            &mut writer,
            &mut reader,
            2,
            &sid,
            Some(serde_json::json!({"team": "backend"}))
        )
        .await
        .is_some(),
        "the list filtered by a label holds the stored session"
    );
    let read_req = serde_json::json!({
        "jsonrpc": "2.0",
        "id": 3,
        "method": "session/read",
        "params": {"session_id": &sid}
    });
    send_request(&mut writer, &read_req).await;
    let read_resp = read_response(&mut reader).await;
    assert!(
        read_resp["error"].is_null(),
        "session/read failed: {read_resp}"
    );
    assert_eq!(
        read_resp["result"]["labels"], labels,
        "session/read after a restart: {read_resp}"
    );

    // The session runs again in the new process: what answers for it then
    // is its live state, and that carries the stored labels too.
    let turn_req = serde_json::json!({
        "jsonrpc": "2.0",
        "id": 4,
        "method": "turn/start",
        "params": {"session_id": &sid, "prompt": "continue"}
    });
    send_request(&mut writer, &turn_req).await;
    let turn_resp = read_response(&mut reader).await;
    assert!(
        turn_resp["error"].is_null(),
        "turn/start after a restart failed: {turn_resp}"
    );
    let read_req = serde_json::json!({
        "jsonrpc": "2.0",
        "id": 5,
        "method": "session/read",
        "params": {"session_id": &sid}
    });
    send_request(&mut writer, &read_req).await;
    let read_resp = read_response(&mut reader).await;
    assert!(
        read_resp["error"].is_null(),
        "session/read failed: {read_resp}"
    );
    assert_eq!(
        read_resp["result"]["labels"], labels,
        "session/read after the resumed session ran: {read_resp}"
    );
    let listed = listed_session(&mut writer, &mut reader, 6, &sid, None)
        .await
        .expect("the resumed session is listed");
    assert_eq!(
        listed["labels"], labels,
        "the list after the resumed session ran: {listed}"
    );

    drop(writer);
    handle.await.unwrap().unwrap();
    runtime.shutdown().await;
}

// ---------------------------------------------------------------------------
// 6. inject_context_via_rpc
// ---------------------------------------------------------------------------

#[tokio::test]
async fn inject_context_via_rpc() {
    let (mut writer, mut reader, handle) = spawn_test_server();

    let (sid, _) = create_session(&mut writer, &mut reader, 1, "Hello").await;

    // Inject system context
    let inject_req = serde_json::json!({
        "jsonrpc": "2.0",
        "id": 2,
        "method": "session/inject_context",
        "params": {
            "session_id": &sid,
            "content": { "type": "text", "text": "Important context for the agent" },
            "source": "test"
        }
    });
    send_request(&mut writer, &inject_req).await;
    let inject_resp = read_response(&mut reader).await;
    assert!(
        inject_resp["error"].is_null(),
        "session/inject_context failed: {inject_resp}"
    );
    assert!(
        inject_resp["result"]["status"].is_string(),
        "inject_context result should have status field"
    );

    // Follow-up turn should succeed
    let turn_req = serde_json::json!({
        "jsonrpc": "2.0",
        "id": 3,
        "method": "turn/start",
        "params": {"session_id": &sid, "prompt": "Proceed"}
    });
    send_request(&mut writer, &turn_req).await;
    let turn_resp = read_response(&mut reader).await;
    assert!(
        turn_resp["error"].is_null(),
        "turn/start after inject_context failed: {turn_resp}"
    );

    drop(writer);
    handle.await.unwrap().unwrap();
}

// ---------------------------------------------------------------------------
// 7. stream_open_close_roundtrip
// ---------------------------------------------------------------------------

#[tokio::test]
async fn stream_open_close_roundtrip() {
    let (mut writer, mut reader, handle) = spawn_test_server();

    let (sid, _) = create_session(&mut writer, &mut reader, 1, "Hello").await;

    // stream_open
    let open_req = serde_json::json!({
        "jsonrpc": "2.0",
        "id": 2,
        "method": "session/stream_open",
        "params": {"session_id": &sid}
    });
    send_request(&mut writer, &open_req).await;
    let open_resp = read_response(&mut reader).await;
    assert!(
        open_resp["error"].is_null(),
        "session/stream_open failed: {open_resp}"
    );
    let stream_id = open_resp["result"]["stream_id"]
        .as_str()
        .expect("stream_id should be a string");
    assert!(!stream_id.is_empty(), "stream_id should not be empty");
    assert_eq!(open_resp["result"]["opened"], true);

    // stream_close
    let close_req = serde_json::json!({
        "jsonrpc": "2.0",
        "id": 3,
        "method": "session/stream_close",
        "params": {"stream_id": stream_id}
    });
    send_request(&mut writer, &close_req).await;
    let close_resp = read_response(&mut reader).await;
    assert!(
        close_resp["error"].is_null(),
        "session/stream_close failed: {close_resp}"
    );
    assert_eq!(close_resp["result"]["closed"], true);
    assert_eq!(close_resp["result"]["already_closed"], false);

    drop(writer);
    handle.await.unwrap().unwrap();
}

// ---------------------------------------------------------------------------
// 8. turn_start_nonexistent_session_returns_error
// ---------------------------------------------------------------------------

#[tokio::test]
async fn turn_start_nonexistent_session_returns_error() {
    let (mut writer, mut reader, handle) = spawn_test_server();

    let fake_id = "00000000-0000-0000-0000-000000000099";
    let req = serde_json::json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "turn/start",
        "params": {"session_id": fake_id, "prompt": "This should fail"}
    });
    send_request(&mut writer, &req).await;
    let resp = read_response(&mut reader).await;
    assert!(
        resp["error"].is_object(),
        "turn/start on nonexistent session should return error: {resp}"
    );

    drop(writer);
    handle.await.unwrap().unwrap();
}

// ---------------------------------------------------------------------------
// 9. session_read_after_archive_returns_error
// ---------------------------------------------------------------------------

#[tokio::test]
async fn session_read_after_archive_returns_error() {
    let (mut writer, mut reader, handle) = spawn_test_server();

    let (sid, _) = create_session(&mut writer, &mut reader, 1, "Hi").await;

    // Archive
    let archive_req = serde_json::json!({
        "jsonrpc": "2.0",
        "id": 2,
        "method": "session/archive",
        "params": {"session_id": &sid}
    });
    send_request(&mut writer, &archive_req).await;
    let archive_resp = read_response(&mut reader).await;
    assert!(
        archive_resp["error"].is_null(),
        "session/archive failed: {archive_resp}"
    );

    // Read after archive — ephemeral runtime keeps session readable (is_active=false)
    // while persistent runtime returns SESSION_NOT_FOUND.
    let read_req = serde_json::json!({
        "jsonrpc": "2.0",
        "id": 3,
        "method": "session/read",
        "params": {"session_id": &sid}
    });
    send_request(&mut writer, &read_req).await;
    let read_resp = read_response(&mut reader).await;
    if read_resp["error"].is_null() {
        assert_eq!(
            read_resp["result"]["is_active"], false,
            "Archived session should be marked inactive: {read_resp}"
        );
    } else {
        assert_eq!(
            read_resp["error"]["code"], -32001,
            "Expected SESSION_NOT_FOUND error code"
        );
    }

    drop(writer);
    handle.await.unwrap().unwrap();
}

// ---------------------------------------------------------------------------
// 10. turn_interrupt_idle_is_noop
// ---------------------------------------------------------------------------

#[tokio::test]
async fn turn_interrupt_idle_is_noop() {
    let (mut writer, mut reader, handle) = spawn_test_server();

    let (sid, _) = create_session(&mut writer, &mut reader, 1, "Hi").await;

    // Interrupt on idle session — the runtime maps NotRunning to Ok(())
    let interrupt_req = serde_json::json!({
        "jsonrpc": "2.0",
        "id": 2,
        "method": "turn/interrupt",
        "params": {"session_id": &sid}
    });
    send_request(&mut writer, &interrupt_req).await;
    let resp = read_response(&mut reader).await;
    // Interrupt on idle is a no-op success, not an error
    assert!(
        resp["error"].is_null(),
        "turn/interrupt on idle session should succeed (no-op): {resp}"
    );
    assert_eq!(resp["result"]["interrupted"], true);

    drop(writer);
    handle.await.unwrap().unwrap();
}

// ---------------------------------------------------------------------------
// 11. config_get_set_patch_roundtrip
// ---------------------------------------------------------------------------

#[tokio::test]
async fn config_get_set_patch_roundtrip() {
    let (mut writer, mut reader, handle) = spawn_test_server();

    // config/get — baseline
    let get_req = serde_json::json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "config/get"
    });
    send_request(&mut writer, &get_req).await;
    let get_resp = read_response(&mut reader).await;
    assert!(get_resp["error"].is_null(), "config/get failed: {get_resp}");
    let initial_max_tokens = get_resp["result"]["config"]["max_tokens"]
        .as_u64()
        .unwrap_or(8192); // optional: absent when unset (None)

    // config/set — replace entire config with a different max_tokens
    let new_max_tokens = initial_max_tokens + 500;
    let mut set_config = get_resp["result"]["config"].clone();
    set_config["max_tokens"] = serde_json::json!(new_max_tokens);
    let set_req = serde_json::json!({
        "jsonrpc": "2.0",
        "id": 2,
        "method": "config/set",
        "params": {"config": set_config}
    });
    send_request(&mut writer, &set_req).await;
    let set_resp = read_response(&mut reader).await;
    assert!(set_resp["error"].is_null(), "config/set failed: {set_resp}");
    assert_eq!(
        set_resp["result"]["config"]["max_tokens"], new_max_tokens,
        "config/set should reflect new max_tokens"
    );

    // config/get — verify set took effect
    let get_req2 = serde_json::json!({
        "jsonrpc": "2.0",
        "id": 3,
        "method": "config/get"
    });
    send_request(&mut writer, &get_req2).await;
    let get_resp2 = read_response(&mut reader).await;
    assert_eq!(
        get_resp2["result"]["config"]["max_tokens"], new_max_tokens,
        "config/get after set should match"
    );

    // config/patch — increment max_tokens again
    let patched_max_tokens = new_max_tokens + 100;
    let patch_req = serde_json::json!({
        "jsonrpc": "2.0",
        "id": 4,
        "method": "config/patch",
        "params": {"max_tokens": patched_max_tokens}
    });
    send_request(&mut writer, &patch_req).await;
    let patch_resp = read_response(&mut reader).await;
    assert!(
        patch_resp["error"].is_null(),
        "config/patch failed: {patch_resp}"
    );
    assert_eq!(
        patch_resp["result"]["config"]["max_tokens"], patched_max_tokens,
        "config/patch should reflect patched max_tokens"
    );

    // config/get — verify both set and patch are reflected
    let get_req3 = serde_json::json!({
        "jsonrpc": "2.0",
        "id": 5,
        "method": "config/get"
    });
    send_request(&mut writer, &get_req3).await;
    let get_resp3 = read_response(&mut reader).await;
    assert_eq!(
        get_resp3["result"]["config"]["max_tokens"], patched_max_tokens,
        "config/get after patch should match"
    );

    drop(writer);
    handle.await.unwrap().unwrap();
}

// ---------------------------------------------------------------------------
// 11b. config_writes_refuse_the_secret_marker_where_no_value_is_stored
// ---------------------------------------------------------------------------

/// A write that carries the text a configuration answer shows in place of a
/// stored secret value, where the document holds no value it can stand for,
/// is refused as invalid params that name the text, and nothing is written:
/// by `config/set` and by `config/patch`.
#[tokio::test]
async fn config_writes_refuse_the_secret_marker_where_no_value_is_stored() {
    const MARKER: &str = "<redacted>";
    let (mut writer, mut reader, handle) = spawn_test_server();
    let get_req = serde_json::json!({"jsonrpc": "2.0", "id": 1, "method": "config/get"});
    send_request(&mut writer, &get_req).await;
    let initial = read_response(&mut reader).await;
    assert!(initial["error"].is_null(), "config/get failed: {initial}");

    let added = serde_json::json!([{
        "name": "added",
        "url": "http://synthetic.invalid/mcp",
        "headers": {"X-Synthetic": MARKER},
    }]);
    let mut with_marker = initial["result"]["config"].clone();
    with_marker["tools"]["mcp_servers"] = added.clone();
    for (id, method, params) in [
        (2, "config/set", serde_json::json!({"config": with_marker})),
        (
            3,
            "config/patch",
            serde_json::json!({"tools": {"mcp_servers": added}}),
        ),
    ] {
        let request =
            serde_json::json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params});
        send_request(&mut writer, &request).await;
        let response = read_response(&mut reader).await;
        assert_eq!(
            response["error"]["code"], -32602,
            "{method} with the marker where nothing is stored: {response}"
        );
        assert!(
            response["error"]["message"]
                .as_str()
                .is_some_and(|message| message.contains(MARKER)),
            "{method}: {response}"
        );
    }

    let get_req = serde_json::json!({"jsonrpc": "2.0", "id": 4, "method": "config/get"});
    send_request(&mut writer, &get_req).await;
    let after = read_response(&mut reader).await;
    assert_eq!(
        after["result"]["generation"],
        initial["result"]["generation"]
    );
    assert_eq!(
        after["result"]["config"]["tools"]["mcp_servers"],
        serde_json::json!([])
    );

    drop(writer);
    handle.await.unwrap().unwrap();
}

// ---------------------------------------------------------------------------
// 11c. config_patch_refused_for_a_document_that_does_not_load_shows_no_stored_value
// ---------------------------------------------------------------------------

/// The refusal of a `config/patch` whose document would no longer load
/// names what is wrong and where, and holds no value of the stored document:
/// not the line of the document the error sits on (here an auth profile's
/// source, stored on one line with its value). Invalid params; the
/// generation is as before. And a `config/get` of a stored document that
/// itself no longer parses answers an error of the same form.
#[tokio::test]
async fn config_patch_refused_for_a_document_that_does_not_load_shows_no_stored_value() {
    let stored = ["synthetic", "stored", "value"].join(" ");
    let document = format!(
        "[realm.team.auth.inline]\nprovider = \"openai\"\nauth_method = \"api_key\"\n\
         source = {{ kind = \"inline_secret\", secret = \"{stored}\" }}\n"
    );
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("config.toml");
    std::fs::write(&path, &document).unwrap();
    let (mut writer, mut reader, handle) = spawn_test_server_over(Some(&path));
    let get_req = serde_json::json!({"jsonrpc": "2.0", "id": 1, "method": "config/get"});
    send_request(&mut writer, &get_req).await;
    let initial = read_response(&mut reader).await;
    assert!(initial["error"].is_null(), "config/get failed: {initial}");

    let patch_req = serde_json::json!({
        "jsonrpc": "2.0",
        "id": 2,
        "method": "config/patch",
        "params": {"realm": {"team": {"auth": {"inline": {"source": {"kind": "no_such_kind"}}}}}},
    });
    send_request(&mut writer, &patch_req).await;
    let refused = read_response(&mut reader).await;
    assert_eq!(refused["error"]["code"], -32602);
    let message = refused["error"]["message"].as_str().unwrap_or_default();
    assert!(
        !refused.to_string().contains(&stored),
        "the refusal holds a stored value"
    );
    assert!(message.contains("line"), "{message}");

    let get_req = serde_json::json!({"jsonrpc": "2.0", "id": 3, "method": "config/get"});
    send_request(&mut writer, &get_req).await;
    let after = read_response(&mut reader).await;
    assert_eq!(
        after["result"]["generation"],
        initial["result"]["generation"]
    );

    // The stored document itself no longer parses (the inline table is not
    // closed): a read answers an error that says where and holds no value.
    std::fs::write(&path, document.replace(" }\n", "\n")).unwrap();
    let get_req = serde_json::json!({"jsonrpc": "2.0", "id": 4, "method": "config/get"});
    send_request(&mut writer, &get_req).await;
    let broken = read_response(&mut reader).await;
    let message = broken["error"]["message"].as_str().unwrap_or_default();
    assert!(
        !broken["error"].is_null(),
        "a document that does not parse is not answered: {broken}"
    );
    assert!(
        !broken.to_string().contains(&stored),
        "the error holds a stored value"
    );
    assert!(
        message.contains("line ") && message.contains("column "),
        "{message}"
    );

    drop(writer);
    handle.await.unwrap().unwrap();
}

// ---------------------------------------------------------------------------
// 11d. config_answers_show_a_marker_and_writes_resolve_it
// ---------------------------------------------------------------------------

/// The answers that return the configuration document (`config/get`, and
/// the results of `config/patch` and `config/set`) show a marker in place
/// of each stored secret value. A `config/set` of the shown document keeps
/// the stored values; the marker text is never stored. A stored inline
/// secret stays with the route it was stored for: a `config/patch` of the
/// address of the backend its binding uses is refused unless the same
/// patch states the secret.
#[tokio::test]
async fn config_answers_show_a_marker_and_writes_resolve_it() {
    const MARKER: &str = "<redacted>";
    const HEADER: &str = "/tools/mcp_servers/0/headers/X-Synthetic";
    const SECRET: &str = "/realm/team/auth/main/source/secret";
    const OTHER: &str = "http://other.synthetic.invalid/v1";
    let value = |n: u8| format!("synthetic stored value {n:02}");
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("config.toml");
    std::fs::write(
        &path,
        format!(
            "[[tools.mcp_servers]]\nname = \"remote\"\nurl = \"http://synthetic.invalid/mcp\"\n\
             headers = {{ X-Synthetic = \"{}\" }}\n\n\
             [realm.team.backend.main]\nprovider = \"openai\"\nbackend_kind = \"openai_api\"\n\
             base_url = \"http://synthetic.invalid/v1\"\n\n\
             [realm.team.auth.main]\nprovider = \"openai\"\nauth_method = \"api_key\"\n\
             source = {{ kind = \"inline_secret\", secret = \"{}\" }}\n\n\
             [realm.team.binding.main]\nbackend_profile = \"main\"\nauth_profile = \"main\"\n",
            value(1),
            value(2)
        ),
    )
    .unwrap();
    let (mut writer, mut reader, handle) = spawn_test_server_over(Some(&path));
    let mut id = 0;
    let mut call = |method: &str, params: serde_json::Value| {
        id += 1;
        serde_json::json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params})
    };

    // The answers show the marker; the stored document keeps its values.
    send_request(&mut writer, &call("config/get", serde_json::json!({}))).await;
    let got = read_response(&mut reader).await;
    assert!(got["error"].is_null(), "config/get failed: {got}");
    let mut restated = got["result"]["config"].clone();
    *restated.pointer_mut(HEADER).unwrap() = serde_json::json!(value(1));
    *restated.pointer_mut(SECRET).unwrap() = serde_json::json!(value(2));
    send_request(
        &mut writer,
        &call("config/patch", serde_json::json!({"max_tokens": 2048})),
    )
    .await;
    let patched = read_response(&mut reader).await;
    send_request(
        &mut writer,
        &call("config/set", serde_json::json!({"config": restated})),
    )
    .await;
    let set = read_response(&mut reader).await;
    for (what, answer) in [
        ("config/get", &got),
        ("config/patch", &patched),
        ("config/set", &set),
    ] {
        assert!(answer["error"].is_null(), "{what} failed: {answer}");
        assert!(
            !answer.to_string().contains("synthetic stored value"),
            "the answer to {what} holds a stored value"
        );
        for place in [HEADER, SECRET] {
            assert_eq!(
                answer["result"]["config"].pointer(place),
                Some(&serde_json::json!(MARKER)),
                "the answer to {what} at {place}"
            );
        }
    }

    // A set of the shown document keeps the stored values.
    let mut shown = got["result"]["config"].clone();
    *shown.pointer_mut(HEADER).unwrap() = serde_json::json!(MARKER);
    *shown.pointer_mut(SECRET).unwrap() = serde_json::json!(MARKER);
    shown["max_tokens"] = serde_json::json!(4096);
    send_request(
        &mut writer,
        &call("config/set", serde_json::json!({"config": shown})),
    )
    .await;
    let reset = read_response(&mut reader).await;
    assert!(reset["error"].is_null(), "config/set failed: {reset}");
    let stored = std::fs::read_to_string(&path).unwrap();
    assert!(stored.contains(&value(1)) && stored.contains(&value(2)));
    assert!(!stored.contains(MARKER), "the marker text is never stored");

    // The address of the backend the secret's binding uses.
    let moved = serde_json::json!({"realm": {"team": {"backend": {"main": {"base_url": OTHER}}}}});
    send_request(&mut writer, &call("config/patch", moved)).await;
    let refused = read_response(&mut reader).await;
    assert_eq!(refused["error"]["code"], -32602, "{refused}");
    let message = refused["error"]["message"].as_str().unwrap_or_default();
    assert!(
        message.contains("the auth profile `main`") && message.contains("again in the same write"),
        "{message}"
    );
    assert!(std::fs::read_to_string(&path).unwrap().contains(&value(2)));
    let stated = serde_json::json!({"realm": {"team": {
        "backend": {"main": {"base_url": OTHER}},
        "auth": {"main": {"source": {"secret": "a secret the writer states"}}},
    }}});
    send_request(&mut writer, &call("config/patch", stated)).await;
    let moved_with_it = read_response(&mut reader).await;
    assert!(
        moved_with_it["error"].is_null(),
        "config/patch failed: {moved_with_it}"
    );
    let stored = std::fs::read_to_string(&path).unwrap();
    assert!(stored.contains("a secret the writer states") && stored.contains(OTHER));

    drop(writer);
    handle.await.unwrap().unwrap();
}

// ---------------------------------------------------------------------------
// 11e. config_patch_that_makes_a_profile_an_inline_secret_must_state_it
// ---------------------------------------------------------------------------

/// A `config/patch` that makes an auth profile an inline secret states the
/// secret itself: a `secret` key that an earlier form of the profile left in
/// the document is not taken up. So two patches that never state the secret
/// (another kind for the profile's source with another address, then the
/// inline kind again) do not put the stored value in force at that address;
/// the second commits when it states a secret.
#[tokio::test]
async fn config_patch_that_makes_a_profile_an_inline_secret_must_state_it() {
    const OTHER: &str = "http://other.synthetic.invalid/v1";
    const KIND: &str = "/result/config/realm/team/auth/main/source/kind";
    let stored = ["synthetic", "stored", "value"].join(" ");
    let stated = "a secret the writer states";
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("config.toml");
    std::fs::write(
        &path,
        format!(
            "[realm.team.backend.main]\nprovider = \"openai\"\nbackend_kind = \"openai_api\"\n\
             base_url = \"http://synthetic.invalid/v1\"\n\n\
             [realm.team.auth.main]\nprovider = \"openai\"\nauth_method = \"api_key\"\n\
             source = {{ kind = \"inline_secret\", secret = \"{stored}\" }}\n\n\
             [realm.team.binding.main]\nbackend_profile = \"main\"\nauth_profile = \"main\"\n"
        ),
    )
    .unwrap();
    let (mut writer, mut reader, handle) = spawn_test_server_over(Some(&path));
    let mut id = 0;
    let mut call = |method: &str, params: serde_json::Value| {
        id += 1;
        serde_json::json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params})
    };

    let first = serde_json::json!({"realm": {"team": {
        "auth": {"main": {"source": {"kind": "env", "env": "MEERKAT_RPC_ROW_VALUE"}}},
        "backend": {"main": {"base_url": OTHER}},
    }}});
    send_request(&mut writer, &call("config/patch", first)).await;
    let committed = read_response(&mut reader).await;
    assert!(
        committed["error"].is_null(),
        "config/patch failed: {committed}"
    );

    let inline_again = serde_json::json!({"realm": {"team": {
        "auth": {"main": {"source": {"kind": "inline_secret"}}},
    }}});
    send_request(&mut writer, &call("config/patch", inline_again.clone())).await;
    let refused = read_response(&mut reader).await;
    assert_eq!(refused["error"]["code"], -32602, "{refused}");
    let message = refused["error"]["message"].as_str().unwrap_or_default();
    assert!(
        message.contains("the auth profile `main`")
            && message.contains("does not state the secret"),
        "{message}"
    );
    assert!(
        !refused.to_string().contains(&stored),
        "the refusal holds a stored value"
    );
    send_request(&mut writer, &call("config/get", serde_json::json!({}))).await;
    let got = read_response(&mut reader).await;
    assert_eq!(
        got.pointer(KIND),
        Some(&serde_json::json!("env")),
        "the profile is as the first patch left it"
    );

    let mut with_secret = inline_again;
    with_secret["realm"]["team"]["auth"]["main"]["source"]["secret"] = serde_json::json!(stated);
    send_request(&mut writer, &call("config/patch", with_secret)).await;
    let restated = read_response(&mut reader).await;
    assert!(
        restated["error"].is_null(),
        "config/patch failed: {restated}"
    );
    let document = std::fs::read_to_string(&path).unwrap();
    assert!(document.contains(stated) && document.contains(OTHER));

    drop(writer);
    handle.await.unwrap().unwrap();
}

// ---------------------------------------------------------------------------
// 11f. config_writes_with_no_config_runtime_refuse_the_secret_marker
// ---------------------------------------------------------------------------

/// A server with no config runtime writes its configuration to the store as
/// it is sent: nothing there puts a stored value back in place of the
/// marker. So a `config/set` and a `config/patch` that carry the marker are
/// refused as invalid params and the store keeps its value; the same writes
/// with a value commit.
#[tokio::test]
async fn config_writes_with_no_config_runtime_refuse_the_secret_marker() {
    const MARKER: &str = "<redacted>";
    const SECRET: &str = "/realm/team/auth/main/source/secret";
    let value = |n: u8| format!("synthetic stored value {n:02}");
    let (mut writer, mut reader, handle, store) = spawn_test_server_of(None, false);
    let stored_secret = || {
        let store = Arc::clone(&store);
        async move {
            serde_json::to_value(store.get().await.unwrap())
                .unwrap()
                .pointer(SECRET)
                .cloned()
        }
    };
    let mut id = 0;
    let mut call = |method: &str, params: serde_json::Value| {
        id += 1;
        serde_json::json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params})
    };

    // A write with a value commits, and the answer shows the marker.
    send_request(&mut writer, &call("config/get", serde_json::json!({}))).await;
    let initial = read_response(&mut reader).await;
    assert!(initial["error"].is_null(), "config/get failed: {initial}");
    let mut document = initial["result"]["config"].clone();
    document["realm"] = serde_json::json!({"team": {
        "backend": {"main": {"provider": "openai", "backend_kind": "openai_api",
            "base_url": "http://synthetic.invalid/v1"}},
        "auth": {"main": {"provider": "openai", "auth_method": "api_key",
            "source": {"kind": "inline_secret", "secret": value(1)}}},
        "binding": {"main": {"backend_profile": "main", "auth_profile": "main"}},
    }});
    send_request(
        &mut writer,
        &call("config/set", serde_json::json!({"config": document})),
    )
    .await;
    let set = read_response(&mut reader).await;
    assert!(set["error"].is_null(), "config/set failed: {set}");
    let shown = set["result"]["config"].clone();
    assert_eq!(shown.pointer(SECRET), Some(&serde_json::json!(MARKER)));
    assert_eq!(stored_secret().await, Some(serde_json::json!(value(1))));

    // The marker, in a set of the shown document and in a patch.
    let marker_patch = serde_json::json!({"realm": {"team": {
        "auth": {"main": {"source": {"secret": MARKER}}},
    }}});
    for (method, params) in [
        ("config/set", serde_json::json!({"config": shown})),
        ("config/patch", marker_patch),
    ] {
        send_request(&mut writer, &call(method, params)).await;
        let refused = read_response(&mut reader).await;
        assert_eq!(refused["error"]["code"], -32602, "{method}: {refused}");
        let message = refused["error"]["message"].as_str().unwrap_or_default();
        assert!(
            message.contains(MARKER) && message.contains("Nothing was written"),
            "{method}: {message}"
        );
        assert_eq!(
            stored_secret().await,
            Some(serde_json::json!(value(1))),
            "{method}: the store keeps its value"
        );
    }

    // A patch with a value commits.
    let value_patch = serde_json::json!({"realm": {"team": {
        "auth": {"main": {"source": {"secret": value(2)}}},
    }}});
    send_request(&mut writer, &call("config/patch", value_patch)).await;
    let patched = read_response(&mut reader).await;
    assert!(patched["error"].is_null(), "config/patch failed: {patched}");
    assert_eq!(stored_secret().await, Some(serde_json::json!(value(2))));

    drop(writer);
    handle.await.unwrap().unwrap();
}

// ---------------------------------------------------------------------------
// 11g. an_auth_profile_override_cannot_name_another_bindings_inline_secret
// ---------------------------------------------------------------------------

/// A request that names a binding and overrides its auth profile cannot
/// name a profile that holds an inline secret, unless it is the binding's
/// own: the secret goes only where a binding that names its profile sends
/// it. `auth/status/get` resolves such a request and refuses it as invalid
/// params; the binding's own inline profile and an override to a profile
/// with no secret in the document are not refused that way.
#[tokio::test]
async fn an_auth_profile_override_cannot_name_another_bindings_inline_secret() {
    const REFUSAL: &str = "cannot take auth profile 'inline' as an override";
    let stored = ["synthetic", "stored", "value"].join(" ");
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("config.toml");
    std::fs::write(
        &path,
        format!(
            "[realm.team.backend.vendor]\nprovider = \"openai\"\nbackend_kind = \"openai_api\"\n\n\
             [realm.team.backend.elsewhere]\nprovider = \"openai\"\nbackend_kind = \"openai_api\"\n\
             base_url = \"http://other.synthetic.invalid/v1\"\n\n\
             [realm.team.auth.inline]\nprovider = \"openai\"\nauth_method = \"api_key\"\n\
             source = {{ kind = \"inline_secret\", secret = \"{stored}\" }}\n\n\
             [realm.team.auth.plain]\nprovider = \"openai\"\nauth_method = \"api_key\"\n\
             source = {{ kind = \"env\", env = \"MEERKAT_RPC_ROW_VALUE\" }}\n\n\
             [realm.team.auth.spare]\nprovider = \"openai\"\nauth_method = \"api_key\"\n\
             source = {{ kind = \"env\", env = \"MEERKAT_RPC_ROW_SPARE\" }}\n\n\
             [realm.team.binding.main]\nbackend_profile = \"vendor\"\nauth_profile = \"inline\"\n\n\
             [realm.team.binding.free]\nbackend_profile = \"elsewhere\"\nauth_profile = \"plain\"\n"
        ),
    )
    .unwrap();
    let (mut writer, mut reader, handle) = spawn_test_server_over(Some(&path));
    let mut id = 0;
    let mut status = |binding: &str, profile: &str| {
        id += 1;
        serde_json::json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": "auth/status/get",
            "params": {"realm_id": "team", "binding_id": binding, "profile_id": profile},
        })
    };

    send_request(&mut writer, &status("free", "inline")).await;
    let refused = read_response(&mut reader).await;
    assert_eq!(refused["error"]["code"], -32602, "{refused}");
    let message = refused["error"]["message"].as_str().unwrap_or_default();
    assert!(
        message.contains(REFUSAL) && message.contains("inline secret"),
        "{message}"
    );
    assert!(
        !refused.to_string().contains(&stored),
        "the refusal holds a stored value"
    );

    for (binding, profile) in [("main", "inline"), ("free", "spare")] {
        send_request(&mut writer, &status(binding, profile)).await;
        let answer = read_response(&mut reader).await;
        assert!(
            !answer.to_string().contains("as an override"),
            "{binding} with {profile} is refused as an override: {answer}"
        );
        assert!(!answer.to_string().contains(&stored));
    }

    drop(writer);
    handle.await.unwrap().unwrap();
}

// ---------------------------------------------------------------------------
// 12. capabilities_get_has_sessions
// ---------------------------------------------------------------------------

#[tokio::test]
async fn capabilities_get_has_sessions() {
    let (mut writer, mut reader, handle) = spawn_test_server();

    let req = serde_json::json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "capabilities/get"
    });
    send_request(&mut writer, &req).await;
    let resp = read_response(&mut reader).await;
    assert!(resp["error"].is_null(), "capabilities/get failed: {resp}");

    let capabilities = resp["result"]["capabilities"]
        .as_array()
        .expect("capabilities should be array");
    let ids: Vec<&str> = capabilities
        .iter()
        .filter_map(|c| c["id"].as_str())
        .collect();
    assert!(
        ids.contains(&"sessions"),
        "capabilities should include 'sessions', got: {ids:?}"
    );

    drop(writer);
    handle.await.unwrap().unwrap();
}

// ---------------------------------------------------------------------------
// 13. skills_list_returns_array
// ---------------------------------------------------------------------------

#[tokio::test]
async fn skills_list_returns_array() {
    let (mut writer, mut reader, handle) = spawn_test_server();

    let req = serde_json::json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "skills/list"
    });
    send_request(&mut writer, &req).await;
    let resp = read_response(&mut reader).await;
    // skills/list may return an error if skills runtime is not configured,
    // but the result (if present) should have a skills array.
    if resp["error"].is_null() {
        assert!(
            resp["result"]["skills"].is_array(),
            "skills/list result.skills should be array: {resp}"
        );
    } else {
        // Skills not enabled is acceptable in this test environment.
        assert!(
            resp["error"]["message"]
                .as_str()
                .unwrap_or("")
                .contains("skills"),
            "Error should mention skills: {resp}"
        );
    }

    drop(writer);
    handle.await.unwrap().unwrap();
}

// ---------------------------------------------------------------------------
// 14. initialize_methods_list_complete
// ---------------------------------------------------------------------------

#[tokio::test]
async fn initialize_methods_list_complete() {
    let (mut writer, mut reader, handle) = spawn_test_server();

    let req = serde_json::json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "initialize",
        "params": {}
    });
    send_request(&mut writer, &req).await;
    let resp = read_response(&mut reader).await;
    assert!(resp["error"].is_null(), "initialize failed: {resp}");
    let expected_version = ContractVersion::CURRENT.to_string();

    assert_eq!(
        resp["result"]["contract_version"].as_str(),
        Some(expected_version.as_str()),
        "initialize must report the current contract version"
    );

    let methods = resp["result"]["methods"]
        .as_array()
        .expect("methods should be array");
    let method_names: Vec<&str> = methods.iter().filter_map(|m| m.as_str()).collect();

    // Core methods that must always be present
    let expected_core = [
        "initialize",
        "initialized",
        "session/create",
        "session/list",
        "session/read",
        "session/history",
        "session/archive",
        "session/external_event",
        "session/peer_response_terminal",
        "session/inject_context",
        "session/stream_open",
        "session/stream_close",
        "turn/start",
        "turn/interrupt",
        "config/get",
        "config/set",
        "config/patch",
        "capabilities/get",
        "models/catalog",
    ];
    for method in &expected_core {
        assert!(
            method_names.contains(method),
            "Missing method '{method}' in initialize response. Got: {method_names:?}"
        );
    }

    // `skills/list` is advertised only when a skill runtime is bound.
    // `spawn_test_server` builds `RpcServer::new` with `skill_runtime: None`,
    // so the surface must NOT advertise it (advertise == deliver, row #321).
    assert!(
        !method_names.contains(&"skills/list"),
        "skills/list must be absent when no skill runtime is bound. Got: {method_names:?}"
    );

    #[cfg(feature = "mob")]
    {
        let expected_mob = [
            "mob/create",
            "mob/list",
            "mob/status",
            "mob/lifecycle",
            "mob/spawn",
            "mob/spawn_many",
            "mob/retire",
            "mob/release_member",
            "mob/respawn",
            "mob/wire",
            "mob/unwire",
            "mob/members",
            "mob/events",
            "mob/member_send",
            "mob/ingress_interaction",
            "mob/append_system_context",
            "mob/flows",
            "mob/flow_run",
            "mob/flow_status",
            "mob/flow_cancel",
            "mob/spawn_helper",
            "mob/fork_helper",
            "mob/force_cancel",
            "mob/member_status",
            "mob/snapshot",
            "mob/destroy",
            "mob/rotate_supervisor",
            "mob/restore_retry",
            "mob/standing",
            "mob/claim_callback_route",
            "mob/submit_work",
            "mob/cancel_work",
            "mob/cancel_all_work",
            "mob/stream_open",
            "mob/stream_close",
        ];
        for method in &expected_mob {
            assert!(
                method_names.contains(method),
                "Missing mob method '{method}' in initialize response. Got: {method_names:?}"
            );
        }
    }

    drop(writer);
    handle.await.unwrap().unwrap();
}

#[tokio::test]
async fn notification_catalog_lists_live_stream_notifications() {
    let notifications = meerkat_contracts::rpc_notification_names(
        meerkat_contracts::RpcMethodCatalogOptions::documented_surface(),
    );

    for expected in [
        "initialized",
        "session/event",
        "session/stream_event",
        "session/stream_end",
        "mob/stream_event",
        "mob/stream_end",
    ] {
        assert!(
            notifications.iter().any(|name| name == expected),
            "notification catalog missing {expected}"
        );
    }
}

// ---------------------------------------------------------------------------
// 15. mob_create_status_list_lifecycle (feature-gated)
// ---------------------------------------------------------------------------

#[cfg(feature = "mob")]
#[tokio::test]
async fn mob_create_status_list_lifecycle() {
    let (mut writer, mut reader, handle) = spawn_test_server();

    let create_req = serde_json::json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "mob/create",
        "params": {
            "definition": {
                "id": "test_mob",
                "profiles": {
                    "worker": {
                        "model": "claude-sonnet-4-6",
                        "tools": { "comms": true }
                    }
                }
            }
        }
    });
    send_request(&mut writer, &create_req).await;
    let create_resp = read_response(&mut reader).await;
    assert!(
        create_resp["error"].is_null(),
        "mob/create failed: {create_resp}"
    );
    let mob_id = create_resp["result"]["mob_id"]
        .as_str()
        .expect("mob_id should be string")
        .to_string();
    assert!(!mob_id.is_empty(), "mob_id should not be empty");

    // mob/status
    let status_req = serde_json::json!({
        "jsonrpc": "2.0",
        "id": 2,
        "method": "mob/status",
        "params": {"mob_id": &mob_id}
    });
    send_request(&mut writer, &status_req).await;
    let status_resp = read_response(&mut reader).await;
    assert!(
        status_resp["error"].is_null(),
        "mob/status failed: {status_resp}"
    );
    assert_eq!(status_resp["result"]["mob_id"], mob_id);
    assert!(
        status_resp["result"]["status"].is_string(),
        "status should be a string"
    );

    // mob/list
    let list_req = serde_json::json!({
        "jsonrpc": "2.0",
        "id": 3,
        "method": "mob/list"
    });
    send_request(&mut writer, &list_req).await;
    let list_resp = read_response(&mut reader).await;
    assert!(list_resp["error"].is_null(), "mob/list failed: {list_resp}");
    let mobs = list_resp["result"]["mobs"]
        .as_array()
        .expect("mobs should be array");
    let mob_ids: Vec<&str> = mobs.iter().filter_map(|m| m["mob_id"].as_str()).collect();
    assert!(
        mob_ids.contains(&mob_id.as_str()),
        "Created mob should appear in list"
    );

    // mob/lifecycle (stop)
    let lifecycle_req = serde_json::json!({
        "jsonrpc": "2.0",
        "id": 4,
        "method": "mob/lifecycle",
        "params": {"mob_id": &mob_id, "action": "stop"}
    });
    send_request(&mut writer, &lifecycle_req).await;
    let lifecycle_resp = read_response(&mut reader).await;
    assert!(
        lifecycle_resp["error"].is_null(),
        "mob/lifecycle(stop) failed: {lifecycle_resp}"
    );
    assert_eq!(lifecycle_resp["result"]["ok"], true);
    assert_eq!(lifecycle_resp["result"]["action"], "stop");
    assert_eq!(lifecycle_resp["result"]["mob_id"], mob_id);

    // mob/snapshot (DELETE_ME C2): point-in-time aggregate of mob status +
    // member list so consumers don't have to compose mob/status + mob/members
    // manually (or subscribe to events and run their own projection).
    let snapshot_req = serde_json::json!({
        "jsonrpc": "2.0",
        "id": 41,
        "method": "mob/snapshot",
        "params": {"mob_id": &mob_id}
    });
    send_request(&mut writer, &snapshot_req).await;
    let snapshot_resp = read_response(&mut reader).await;
    assert!(
        snapshot_resp["error"].is_null(),
        "mob/snapshot must succeed for an existing mob: {snapshot_resp}",
    );
    assert_eq!(snapshot_resp["result"]["mob_id"], mob_id);
    assert!(
        snapshot_resp["result"]["status"].is_string(),
        "mob/snapshot must carry a status string: {snapshot_resp}",
    );
    assert!(
        snapshot_resp["result"]["members"].is_array(),
        "mob/snapshot must carry a members array: {snapshot_resp}",
    );

    // mob/rotate_supervisor must exist (DELETE_ME C10) and project the
    // SupervisorRotationReport on success, or return a typed error when the
    // mob has no supervisor to rotate. For a freshly created mob with no
    // members there are no supervisor bridges to rotate; the handler should
    // either report success with an empty rotation summary or return a
    // specific MobError — both are acceptable and both indicate the RPC
    // surface is wired end-to-end. Either way, the response MUST NOT be
    // "method not found".
    let rotate_req = serde_json::json!({
        "jsonrpc": "2.0",
        "id": 42,
        "method": "mob/rotate_supervisor",
        "params": {"mob_id": &mob_id}
    });
    send_request(&mut writer, &rotate_req).await;
    let rotate_resp = read_response(&mut reader).await;
    let is_success = rotate_resp["error"].is_null();
    let is_method_specific_failure = rotate_resp
        .get("error")
        .and_then(|e| e["code"].as_i64())
        .map(|c| c != -32601) // JSON-RPC "Method not found"
        .unwrap_or(false);
    assert!(
        is_success || is_method_specific_failure,
        "mob/rotate_supervisor must be a registered method; got: {rotate_resp}",
    );

    // mob/lifecycle destroy must surface the structured MobDestroyReport
    // (Finding A1 regression: previously the report was dropped on the
    // floor and the RPC client saw only `ok: true` even when partial
    // cleanup errors had occurred).
    let destroy_req = serde_json::json!({
        "jsonrpc": "2.0",
        "id": 5,
        "method": "mob/lifecycle",
        "params": {"mob_id": &mob_id, "action": "destroy"}
    });
    send_request(&mut writer, &destroy_req).await;
    let destroy_resp = read_response(&mut reader).await;
    assert!(
        destroy_resp["error"].is_null(),
        "mob/lifecycle(destroy) failed: {destroy_resp}"
    );
    assert_eq!(destroy_resp["result"]["ok"], true);
    assert_eq!(destroy_resp["result"]["action"], "destroy");
    assert_eq!(destroy_resp["result"]["mob_id"], mob_id);
    // destroy_report is always present on a destroy success even when
    // cleanup is clean (all structured fields will be defaults), so
    // clients can distinguish a destroy response from a stop/reset one
    // and can always introspect force_destroyed_members, errors, etc.
    let destroy_report = &destroy_resp["result"]["destroy_report"];
    assert!(
        destroy_report.is_object(),
        "destroy response must carry a `destroy_report` object: {destroy_resp}",
    );
    // serde's #[serde(default, skip_serializing_if = "Vec::is_empty")]
    // means an empty clean destroy projects as `{}` — the presence of the
    // object is what matters; fields only appear on non-default values.
    // force_destroyed_members / orphaned_remote_members are omitted when
    // empty, so we only assert the object exists, not that a specific
    // field is present.

    drop(writer);
    handle.await.unwrap().unwrap();
}

// ---------------------------------------------------------------------------
// 15b. mob_destroy_rpc_surfaces_report (DELETE_ME C3)
// ---------------------------------------------------------------------------

/// Dedicated `mob/destroy` RPC must exist and project the structured
/// `MobDestroyReport` onto the response body without forcing callers to
/// pass `action: "destroy"` through the generic `mob/lifecycle` endpoint.
/// Finding C3 — explicit endpoint with predictable shape.
#[cfg(feature = "mob")]
#[tokio::test]
async fn mob_destroy_rpc_surfaces_report() {
    let (mut writer, mut reader, handle) = spawn_test_server();

    // Create a minimal mob so we have something to destroy.
    let create_req = serde_json::json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "mob/create",
        "params": {
            "definition": {
                "id": "destroy_target_mob",
                "profiles": {
                    "worker": {
                        "model": "claude-sonnet-4-6",
                        "tools": { "comms": true }
                    }
                }
            }
        }
    });
    send_request(&mut writer, &create_req).await;
    let create_resp = read_response(&mut reader).await;
    assert!(
        create_resp["error"].is_null(),
        "mob/create failed: {create_resp}"
    );
    let mob_id = create_resp["result"]["mob_id"]
        .as_str()
        .expect("mob_id should be string")
        .to_string();

    // Call the explicit mob/destroy endpoint. Result must carry mob_id,
    // ok: true, and a destroy_report object even when destroy is clean.
    let destroy_req = serde_json::json!({
        "jsonrpc": "2.0",
        "id": 2,
        "method": "mob/destroy",
        "params": {"mob_id": &mob_id}
    });
    send_request(&mut writer, &destroy_req).await;
    let destroy_resp = read_response(&mut reader).await;
    assert!(
        destroy_resp["error"].is_null(),
        "mob/destroy failed: {destroy_resp}"
    );
    assert_eq!(destroy_resp["result"]["ok"], true);
    assert_eq!(destroy_resp["result"]["mob_id"], mob_id);
    assert!(
        destroy_resp["result"]["destroy_report"].is_object(),
        "mob/destroy must surface a destroy_report object: {destroy_resp}",
    );

    // After destroy the mob must be gone from mob/list.
    let list_req = serde_json::json!({
        "jsonrpc": "2.0",
        "id": 3,
        "method": "mob/list"
    });
    send_request(&mut writer, &list_req).await;
    let list_resp = read_response(&mut reader).await;
    let mobs = list_resp["result"]["mobs"]
        .as_array()
        .expect("mobs should be array");
    let mob_ids: Vec<&str> = mobs.iter().filter_map(|m| m["mob_id"].as_str()).collect();
    assert!(
        !mob_ids.contains(&mob_id.as_str()),
        "mob must not appear in mob/list after mob/destroy: {list_resp}",
    );

    drop(writer);
    handle.await.unwrap().unwrap();
}

// ---------------------------------------------------------------------------
// 15c. mob_work_lane_rpcs_are_registered_and_validate_params (DELETE_ME C4)
// ---------------------------------------------------------------------------

/// The work-lane RPCs (`mob/submit_work`, `mob/cancel_work`,
/// `mob/cancel_all_work`) must be registered on the router AND must
/// surface typed error responses for invalid params instead of
/// `-32601 Method not found` or silently accepting bad input. Finding
/// C4 — work lane was Rust-only; exposing it through RPC means the
/// input-validation boundary has to be real.
#[cfg(feature = "mob")]
#[tokio::test]
async fn mob_work_lane_rpcs_validate_params() {
    let (mut writer, mut reader, handle) = spawn_test_server();

    // mob/submit_work with no mob_id should fail parse_params.
    let bad_submit = serde_json::json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "mob/submit_work",
        "params": {}
    });
    send_request(&mut writer, &bad_submit).await;
    let resp = read_response(&mut reader).await;
    let err_code = resp.get("error").and_then(|e| e["code"].as_i64());
    assert!(
        err_code.is_some() && err_code.unwrap() != -32601,
        "mob/submit_work must be registered and reject empty params with a params error (not method-not-found): {resp}",
    );

    // mob/cancel_work with non-UUID work_ref must return invalid_params
    // (typed-UUID parse boundary exists on the handler).
    let bad_cancel = serde_json::json!({
        "jsonrpc": "2.0",
        "id": 2,
        "method": "mob/cancel_work",
        "params": {
            "mob_id": "some-mob",
            "work_ref": "not-a-uuid"
        }
    });
    send_request(&mut writer, &bad_cancel).await;
    let resp = read_response(&mut reader).await;
    let err_code = resp.get("error").and_then(|e| e["code"].as_i64());
    let err_msg = resp
        .get("error")
        .and_then(|e| e["message"].as_str())
        .unwrap_or("");
    assert!(
        err_code.is_some() && err_code.unwrap() != -32601,
        "mob/cancel_work must be registered and validate UUID shape: {resp}",
    );
    assert!(
        err_msg.to_lowercase().contains("uuid") || err_msg.to_lowercase().contains("work_ref"),
        "mob/cancel_work error must mention the UUID/work_ref validation: {err_msg}",
    );

    // mob/cancel_all_work with missing params fails validation too.
    let bad_cancel_all = serde_json::json!({
        "jsonrpc": "2.0",
        "id": 3,
        "method": "mob/cancel_all_work",
        "params": { "mob_id": "some-mob" }
    });
    send_request(&mut writer, &bad_cancel_all).await;
    let resp = read_response(&mut reader).await;
    let err_code = resp.get("error").and_then(|e| e["code"].as_i64());
    assert!(
        err_code.is_some() && err_code.unwrap() != -32601,
        "mob/cancel_all_work must be registered and reject incomplete params: {resp}",
    );

    drop(writer);
    handle.await.unwrap().unwrap();
}

/// `mob/reconcile` on a stopped or completed mob is refused as a spawn there
/// is, with the mob's state in the answer, and not answered from an earlier
/// reconcile.
#[cfg(feature = "mob")]
#[tokio::test]
async fn mob_reconcile_on_a_mob_that_does_not_run_is_refused() {
    let (mut writer, mut reader, handle) = spawn_test_server();

    send_request(
        &mut writer,
        &serde_json::json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "mob/create",
            "params": {
                "definition": {
                    "id": "reconcile_stopped",
                    "profiles": {
                        "worker": {
                            "model": "claude-sonnet-4-6",
                            "tools": { "comms": true }
                        }
                    }
                }
            }
        }),
    )
    .await;
    let created = read_response(&mut reader).await;
    assert!(created["error"].is_null(), "mob/create failed: {created}");
    let mob_id = created["result"]["mob_id"]
        .as_str()
        .expect("mob_id should be string")
        .to_string();

    send_request(
        &mut writer,
        &serde_json::json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "mob/lifecycle",
            "params": {"mob_id": &mob_id, "action": "stop"}
        }),
    )
    .await;
    let stopped = read_response(&mut reader).await;
    assert!(
        stopped["error"].is_null(),
        "mob/lifecycle(stop) failed: {stopped}"
    );

    send_request(
        &mut writer,
        &serde_json::json!({
            "jsonrpc": "2.0",
            "id": 3,
            "method": "mob/reconcile",
            "params": {
                "mob_id": &mob_id,
                "desired": [],
                "options": {"retire_stale": true}
            }
        }),
    )
    .await;
    let refused = read_response(&mut reader).await;
    assert!(
        refused["result"].is_null(),
        "a reconcile on a stopped mob must not answer a report: {refused}"
    );
    assert_eq!(
        refused["error"]["code"].as_i64(),
        Some(-32602),
        "the refusal's code: {refused}"
    );
    assert_eq!(
        refused["error"]["message"].as_str(),
        Some("invalid state transition: Stopped -> Running"),
        "the refusal names the mob's state: {refused}"
    );

    // What a caller does instead: resume, and the reconcile is taken. Then a
    // completed mob refuses it the same way a stopped one did.
    for (id, action) in [(4, "resume"), (5, "reconcile"), (6, "complete")] {
        let request = if action == "reconcile" {
            serde_json::json!({
                "jsonrpc": "2.0",
                "id": id,
                "method": "mob/reconcile",
                "params": {"mob_id": &mob_id, "desired": []}
            })
        } else {
            serde_json::json!({
                "jsonrpc": "2.0",
                "id": id,
                "method": "mob/lifecycle",
                "params": {"mob_id": &mob_id, "action": action}
            })
        };
        send_request(&mut writer, &request).await;
        let moved = read_response(&mut reader).await;
        assert!(
            moved["error"].is_null() && !moved["result"].is_null(),
            "{action} on the resumed mob is taken: {moved}"
        );
    }
    send_request(
        &mut writer,
        &serde_json::json!({
            "jsonrpc": "2.0",
            "id": 7,
            "method": "mob/reconcile",
            "params": {"mob_id": &mob_id, "desired": []}
        }),
    )
    .await;
    let refused = read_response(&mut reader).await;
    assert!(
        refused["result"].is_null(),
        "a reconcile on a completed mob must not answer a report: {refused}"
    );
    assert_eq!(refused["error"]["code"].as_i64(), Some(-32602), "{refused}");
    assert_eq!(
        refused["error"]["message"].as_str(),
        Some("invalid state transition: Completed -> Running"),
        "{refused}"
    );

    drop(writer);
    handle.await.unwrap().unwrap();
}

// ---------------------------------------------------------------------------
// 16. mob_create_rejects_missing_definition (feature-gated)
// ---------------------------------------------------------------------------

#[cfg(feature = "mob")]
#[tokio::test]
async fn mob_create_rejects_missing_definition() {
    let (mut writer, mut reader, handle) = spawn_test_server();

    // Sending an empty params object — definition field is required at the
    // serde level, so parse_params should fail and return an error response.
    let req = serde_json::json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "mob/create",
        "params": {}
    });
    send_request(&mut writer, &req).await;
    let resp = read_response(&mut reader).await;
    assert!(
        !resp["error"].is_null(),
        "mob/create without definition must return an error, got: {resp}"
    );

    drop(writer);
    handle.await.unwrap().unwrap();
}

// ---------------------------------------------------------------------------
// 17. mob_create_rejects_invalid_definition (feature-gated)
// ---------------------------------------------------------------------------

#[cfg(feature = "mob")]
#[tokio::test]
async fn mob_create_rejects_invalid_definition() {
    let (mut writer, mut reader, handle) = spawn_test_server();

    // A definition with no profiles fails validate_definition() with
    // DiagnosticCode::EmptyProfiles before the mob is created.
    let req = serde_json::json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "mob/create",
        "params": {
            "definition": {
                "id": "bad_mob",
                "profiles": {}
            }
        }
    });
    send_request(&mut writer, &req).await;
    let resp = read_response(&mut reader).await;
    assert!(
        !resp["error"].is_null(),
        "mob/create with empty profiles must return an error, got: {resp}"
    );

    drop(writer);
    handle.await.unwrap().unwrap();
}

/// `mob/create` makes no ordinary mob under an id of the form temporary
/// councils own: invalid params, as for any invalid definition, naming the
/// reserved identifier. The same definition under an ordinary id is created.
#[cfg(feature = "mob")]
#[tokio::test]
async fn mob_create_rejects_an_id_of_the_council_form() {
    let (mut writer, mut reader, handle) = spawn_test_server();

    let create = |id: u64, mob_id: &str| {
        serde_json::json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": "mob/create",
            "params": {
                "definition": {
                    "id": mob_id,
                    "profiles": {
                        "worker": { "model": "claude-sonnet-4-5" }
                    }
                }
            }
        })
    };
    send_request(&mut writer, &create(1, "council--from-a-client")).await;
    let resp = read_response(&mut reader).await;
    assert_eq!(
        resp["error"]["code"], -32602,
        "mob/create under the council form must be refused as invalid params, got: {resp}"
    );
    let message = resp["error"]["message"].as_str().unwrap_or_default();
    assert!(
        message.contains("reserved_system_identifier")
            && message.contains("council--from-a-client"),
        "the refusal names the reserved id: {resp}"
    );

    // Control: one hyphen is an ordinary id.
    send_request(&mut writer, &create(2, "council-from-a-client")).await;
    let resp = read_response(&mut reader).await;
    assert!(
        resp["error"].is_null(),
        "mob/create under an ordinary id succeeds, got: {resp}"
    );

    drop(writer);
    handle.await.unwrap().unwrap();
}

#[cfg(feature = "mob")]
#[tokio::test]
async fn mob_create_rejects_reserved_internal_fields() {
    let (mut writer, mut reader, handle) = spawn_test_server();

    let req = serde_json::json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "mob/create",
        "params": {
            "definition": {
                "id": "reserved-mob",
                "owner_session_id": "session-123",
                "is_implicit": true,
                "profiles": {
                    "worker": {
                        "model": "claude-sonnet-4-6"
                    }
                }
            }
        }
    });
    send_request(&mut writer, &req).await;
    let resp = read_response(&mut reader).await;
    assert!(
        !resp["error"].is_null(),
        "mob/create with reserved internal fields must return an error, got: {resp}"
    );

    drop(writer);
    handle.await.unwrap().unwrap();
}

/// `mob/create` carries a definition and nothing else: a key that claims a
/// temporary council or a convener, beside the definition or inside it, is
/// refused as invalid parameters, and nothing is created. The same
/// definition without such a key creates its mob.
#[cfg(feature = "mob")]
#[tokio::test]
async fn mob_create_refuses_a_claimed_council_or_convener() {
    let (mut writer, mut reader, handle) = spawn_test_server();
    let definition = |id: &str| {
        serde_json::json!({
            "id": id,
            "profiles": {
                "worker": {
                    "model": "claude-sonnet-4-6",
                    "tools": { "comms": true }
                }
            }
        })
    };
    let claim = serde_json::json!({
        "council_id": "claimed-council",
        "convener_session_id": "019a0000-0000-7000-8000-000000000001",
    });

    let mut request_id = 0;
    for key in ["council", "convener", "convener_session_id"] {
        let mut beside = serde_json::json!({ "definition": definition("claimed_mob") });
        beside[key] = claim.clone();
        let mut inside = definition("claimed_mob");
        inside[key] = claim.clone();
        for params in [beside, serde_json::json!({ "definition": inside })] {
            request_id += 1;
            let req = serde_json::json!({
                "jsonrpc": "2.0",
                "id": request_id,
                "method": "mob/create",
                "params": params,
            });
            send_request(&mut writer, &req).await;
            let resp = read_response(&mut reader).await;
            assert_eq!(
                resp["error"]["code"], -32602,
                "mob/create with a claimed '{key}' is invalid parameters, got: {resp}"
            );
        }
    }

    let create = serde_json::json!({
        "jsonrpc": "2.0",
        "id": request_id + 1,
        "method": "mob/create",
        "params": { "definition": definition("claimed_mob") },
    });
    send_request(&mut writer, &create).await;
    let resp = read_response(&mut reader).await;
    assert_eq!(
        resp["result"]["mob_id"], "claimed_mob",
        "no refused request took the id, and the plain definition creates its mob: {resp}"
    );

    drop(writer);
    handle.await.unwrap().unwrap();
}
