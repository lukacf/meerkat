//! The near-compaction switch through the `meerkat_config` tool
//! (`[compaction] near_notice`).
//!
//! The tool's `patch` takes the key and its `get` hands it back. A realm
//! that states nothing holds no such key. The key names no program,
//! argument, environment or working directory of a launch, so the tool's
//! launch refusal passes it over.

use super::*;

/// A server over stores of its own.
async fn server() -> MeerkatMcpState {
    let llm = Arc::new(ToolCallScriptLlmClient::default());
    let store: Arc<dyn SessionStore> = Arc::new(meerkat::MemoryStore::new());
    let runtime_store: Arc<dyn meerkat_runtime::RuntimeStore> =
        Arc::new(meerkat_runtime::InMemoryRuntimeStore::new());
    mcp_server_over(&store, &runtime_store, &llm).await
}

#[tokio::test]
async fn the_config_tool_takes_the_near_compaction_switch_and_hands_it_back() {
    let state = server().await;

    let unstated = config_tool_get(&state).await;
    assert_eq!(
        unstated["config"]["compaction"].get("near_notice"),
        None,
        "a realm that states nothing holds no switch: {}",
        unstated["config"]["compaction"]
    );

    for stated in [false, true] {
        Box::pin(handle_tools_call(
            &state,
            "meerkat_config",
            &json!({
                "action": "patch",
                "patch": { "compaction": { "near_notice": stated } },
            }),
        ))
        .await
        .expect("the tool takes the switch");
        let read = config_tool_get(&state).await;
        assert_eq!(
            read["config"]["compaction"]["near_notice"],
            json!(stated),
            "a read hands the switch back: {}",
            read["config"]["compaction"]
        );
    }
}
