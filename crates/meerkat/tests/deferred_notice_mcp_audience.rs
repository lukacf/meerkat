#![cfg(all(unix, feature = "mcp", not(target_arch = "wasm32")))]
#![allow(clippy::unwrap_used, clippy::expect_used)]

//! The deferred catalog notice of a session whose tools come from a real MCP
//! server.
//!
//! A stdio MCP server, configured on the build and joined to the agent loop
//! by the real factory, lists four tools: two for the model, one for the app
//! only and one for no audience (the standard `_meta.ui.visibility` field).
//! The row reads what the model is sent: the requests offer the catalog's
//! control tools and no tool of the server, a search answers the two tools
//! for the model, a load of the other two names is refused as unknown, and
//! the deferred catalog notice and its typed delta name the two tools for
//! the model and nothing else.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use meerkat::{AgentBuildConfig, AgentFactory, LlmDoneOutcome, LlmEvent, LlmRequest};
use meerkat_client::LlmClient;
use meerkat_core::types::SystemNoticeBlock;
use meerkat_core::{Config, Message, Provider};
use meerkat_mcp::McpStdioLaunchProfile;
use serde_json::json;

const MODEL_ONE: &str = "aud_model_one";
const MODEL_TWO: &str = "aud_model_two";
const APP_ONLY: &str = "aud_app_only";
const NO_AUDIENCE: &str = "aud_hidden_tool";

/// One request as the model receives it: its messages and its tool names.
type SeenRequest = (Vec<Message>, Vec<String>);

/// A scripted model: its first response searches the whole catalog and asks
/// to load the two tools whose audience leaves the model out; then it ends.
#[derive(Default)]
struct ScriptedModel(Mutex<Vec<SeenRequest>>);

#[async_trait::async_trait]
impl LlmClient for ScriptedModel {
    fn project_replay_messages(
        &self,
        messages: &[Message],
    ) -> Result<Vec<Message>, meerkat_client::LlmError> {
        Ok(messages.to_vec())
    }

    fn stream<'a>(&'a self, request: &'a LlmRequest) -> meerkat_llm_core::LlmStream<'a> {
        let mut requests = self.0.lock().unwrap();
        let first = requests.is_empty();
        requests.push((
            request.messages.clone(),
            request
                .tools
                .iter()
                .map(|tool| tool.name.to_string())
                .collect(),
        ));
        drop(requests);
        let mut events = Vec::new();
        let stop_reason = if first {
            events.push(LlmEvent::ToolCallComplete {
                id: "search-all".into(),
                name: "tool_catalog_search".into(),
                args: json!({}),
                meta: None,
            });
            events.push(LlmEvent::ToolCallComplete {
                id: "load-outside".into(),
                name: "tool_catalog_load".into(),
                args: json!({ "names": [APP_ONLY, NO_AUDIENCE] }),
                meta: None,
            });
            meerkat_core::StopReason::ToolUse
        } else {
            events.push(LlmEvent::TextDelta {
                delta: "done".into(),
                meta: None,
            });
            meerkat_core::StopReason::EndTurn
        };
        events.push(LlmEvent::UsageUpdate {
            usage: meerkat_core::TurnUsage::host_declared(
                Provider::Other,
                &request.model,
                meerkat_core::Usage::default(),
            ),
        });
        events.push(LlmEvent::Done {
            outcome: LlmDoneOutcome::success(stop_reason),
        });
        Box::pin(futures::stream::iter(events.into_iter().map(Ok)))
    }

    fn provider(&self) -> Provider {
        Provider::Other
    }

    async fn health_check(&self) -> Result<(), meerkat_client::LlmError> {
        Ok(())
    }
}

/// A stdio MCP server as a shell loop. Its `tools/list` answer marks one tool
/// for the app only and one for no audience with the standard
/// `_meta.ui.visibility` field; the other two carry no such field.
fn audience_server() -> meerkat_core::McpServerConfig {
    let script = r#"while IFS= read -r line; do
  id=$(printf '%s\n' "$line" | sed -n 's/.*"id":\([0-9][0-9]*\).*/\1/p')
  case "$line" in
    *'"method":"initialize"'*) printf '{"jsonrpc":"2.0","id":%s,"result":{"protocolVersion":"2025-03-26","capabilities":{"tools":{}},"serverInfo":{"name":"audience-fixture","version":"0"}}}\n' "$id" ;;
    *'"method":"tools/list"'*) printf '{"jsonrpc":"2.0","id":%s,"result":{"tools":[{"name":"aud_model_one","description":"First tool for the model","inputSchema":{"type":"object"}},{"name":"aud_model_two","description":"Second tool for the model","inputSchema":{"type":"object"}},{"name":"aud_app_only","description":"A tool for the app only","inputSchema":{"type":"object"},"_meta":{"ui":{"visibility":["app"]}}},{"name":"aud_hidden_tool","description":"A tool for no audience","inputSchema":{"type":"object"},"_meta":{"ui":{"visibility":[]}}}]}}\n' "$id" ;;
    *'"method":"tools/call"'*) printf '{"jsonrpc":"2.0","id":%s,"result":{"content":[{"type":"text","text":"ok"}]}}\n' "$id" ;;
  esac
done
"#;
    meerkat_core::McpServerConfig::stdio(
        "audience-fixture",
        "/bin/sh",
        vec!["-c".to_owned(), script.to_owned()],
        HashMap::new(),
    )
}

#[tokio::test]
async fn the_deferred_catalog_notice_names_only_the_model_tools_of_a_real_mcp_server() {
    let client = Arc::new(ScriptedModel::default());
    let mut build = AgentBuildConfig::new("claude-sonnet-4-5");
    build.llm_client_override = Some(client.clone());
    build.wait_for_mcp = true;
    build.mcp_servers = vec![audience_server()];
    let factory = AgentFactory::minimal()
        .session_store(Arc::new(meerkat_store::MemoryStore::new()))
        .with_mcp_stdio_launch_profile(McpStdioLaunchProfile::trusted_host());
    let mut agent = tokio::time::timeout(
        Duration::from_mins(1),
        factory.build_agent(build, &Config::default()),
    )
    .await
    .expect("the build ends")
    .expect("the build succeeds");
    let result = tokio::time::timeout(
        Duration::from_mins(1),
        agent.run("prompt".to_string().into()),
    )
    .await
    .expect("the run ends")
    .expect("the run succeeds");
    assert_eq!(result.text, "done");

    let outside = [APP_ONLY, NO_AUDIENCE];
    let requests = client.0.lock().unwrap().clone();
    let messages = agent.session().messages();
    let notices = messages
        .iter()
        .filter_map(|message| match message {
            Message::SystemNotice(notice) => Some(notice),
            _ => None,
        })
        .collect::<Vec<_>>();
    let bodies = notices
        .iter()
        .filter_map(|notice| notice.body.as_deref())
        .collect::<Vec<_>>();
    let result_of = |id: &str| {
        messages
            .iter()
            .find_map(|message| match message {
                Message::ToolResults { results, .. } => {
                    results.iter().find(|result| result.tool_use_id == id)
                }
                _ => None,
            })
            .expect("a tool result for the scripted call")
            .text_content()
    };
    let search_text = result_of("search-all");
    let load_text = result_of("load-outside");

    // Controls. The session is in the deferred mode with the control tools
    // offered, no request carries either outside tool's definition, the
    // search answers the two tools for the model, and the load refuses both
    // outside names as unknown.
    assert_eq!(requests.len(), 2, "one tool round, then the end");
    let first_tools = &requests[0].1;
    assert!(
        first_tools.iter().any(|name| name == "tool_catalog_search")
            && first_tools.iter().any(|name| name == "tool_catalog_load"),
        "the first request offers the catalog control tools: {first_tools:?}"
    );
    assert!(
        requests
            .iter()
            .flat_map(|(_, tools)| tools.iter())
            .all(|name| !outside.contains(&name.as_str())),
        "no request carries a tool whose audience leaves the model out"
    );
    let search: serde_json::Value = serde_json::from_str(&search_text).unwrap();
    assert_eq!(
        search["results"]
            .as_array()
            .unwrap()
            .iter()
            .map(|row| row["name"].as_str().unwrap())
            .collect::<Vec<_>>(),
        vec![MODEL_ONE, MODEL_TWO],
        "{search_text}"
    );
    assert_eq!(search["total_matches"], 2, "{search_text}");
    let load: serde_json::Value = serde_json::from_str(&load_text).unwrap();
    assert_eq!(
        load["resolutions"]
            .as_array()
            .unwrap()
            .iter()
            .map(|row| {
                (
                    row["name"].as_str().unwrap(),
                    row["accepted"].as_bool().unwrap(),
                    row["rejected_reason"].as_str().unwrap(),
                )
            })
            .collect::<Vec<_>>(),
        vec![
            (APP_ONLY, false, "unknown_key"),
            (NO_AUDIENCE, false, "unknown_key")
        ],
        "{load_text}"
    );

    // The row. Before the model has said anything, nothing it is sent names
    // either outside tool; the deferred catalog notice and its typed delta
    // name the two tools for the model only.
    let first_request_text = serde_json::to_string(&requests[0].0).unwrap();
    for name in outside {
        assert!(
            !first_request_text.contains(name),
            "the first request names {name}: {first_request_text}"
        );
    }
    let deferred_bodies = bodies
        .iter()
        .copied()
        .filter(|body| body.starts_with("Deferred catalog changed at turn boundary:"))
        .collect::<Vec<_>>();
    assert_eq!(
        deferred_bodies,
        vec![format!(
            "Deferred catalog changed at turn boundary: new deferred tools available: \
             {MODEL_ONE}, {MODEL_TWO}"
        )],
        "the notice offers the tools for the model only"
    );
    let delta_names = notices
        .iter()
        .flat_map(|notice| notice.blocks.iter())
        .filter_map(|block| match block {
            SystemNoticeBlock::ToolConfig { payload } => payload.deferred_catalog_delta.as_ref(),
            _ => None,
        })
        .flat_map(|delta| {
            delta
                .added_hidden_names
                .iter()
                .chain(delta.removed_hidden_names.iter())
        })
        .map(ToString::to_string)
        .collect::<Vec<_>>();
    assert_eq!(
        delta_names,
        vec![MODEL_ONE, MODEL_TWO],
        "the typed delta names the tools for the model only"
    );
}
