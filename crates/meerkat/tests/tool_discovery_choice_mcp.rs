#![cfg(all(unix, feature = "mcp", not(target_arch = "wasm32")))]
#![allow(clippy::unwrap_used, clippy::expect_used)]

//! A build's tool discovery choice over the tools of a real MCP server.
//!
//! A stdio MCP server, configured on the build and joined to the agent loop
//! by the real factory, lists three tools: enough for a session to leave them
//! behind the deferred tool catalog. The rows read what the model is sent
//! under each choice the host of the build can state
//! (`AgentBuildConfig::tool_discovery`, which a mob's member build sets from
//! the profile's `tools.discovery` sub-table):
//!
//! - mode `inline`: every tool of the server is in every request, no catalog
//!   control tool is mounted, and while the server is still connecting the
//!   model is told so in the same words as without the choice, by both of
//!   the notices a member without the choice is given;
//! - a pinned name: that tool is in every request while the server's other
//!   tools wait behind the catalog.
//!
//! A tool the choice keeps inline is called with no load before it. A
//! session that loaded a tool, or that ran under mode `inline`, and is then
//! built again under another choice is offered its tools by the new choice.

use std::collections::{HashMap, VecDeque};
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use meerkat::{AgentBuildConfig, AgentFactory, DynAgent, LlmDoneOutcome, LlmEvent, LlmRequest};
use meerkat_client::LlmClient;
use meerkat_core::types::SystemNoticeBlock;
use meerkat_core::{Config, Message, Provider, ToolDiscovery, ToolDiscoveryMode};
use meerkat_mcp::McpStdioLaunchProfile;
use serde_json::json;

const SERVER: &str = "desk-fixture";
const LOOKUP: &str = "desk_lookup";
const REFUND: &str = "desk_refund";
const COUNT: &str = "desk_count";
const DESK: [&str; 3] = [LOOKUP, REFUND, COUNT];
const CONTROL: [&str; 2] = ["tool_catalog_load", "tool_catalog_search"];
const PENDING: &str = "Servers connecting: desk-fixture. Tools will appear when ready.";
const DEFERRED_NOTICE: &str = "Deferred catalog changed at turn boundary:";

/// One scripted tool call: its id, the tool and its arguments.
type Call = (&'static str, &'static str, serde_json::Value);

/// A scripted model. Each response takes the next step of the script and
/// makes its tool calls; once the script is used up it answers `done`. It
/// records the tool names of every request it is sent.
#[derive(Default)]
struct ScriptedModel {
    script: Mutex<VecDeque<Vec<Call>>>,
    seen: Mutex<Vec<Vec<String>>>,
}

impl ScriptedModel {
    fn new(script: Vec<Vec<Call>>) -> Arc<Self> {
        Arc::new(Self {
            script: Mutex::new(script.into()),
            seen: Mutex::default(),
        })
    }

    /// The tool names of each request so far.
    fn requests(&self) -> Vec<Vec<String>> {
        self.seen.lock().unwrap().clone()
    }
}

#[async_trait::async_trait]
impl LlmClient for ScriptedModel {
    fn project_replay_messages(
        &self,
        messages: &[Message],
    ) -> Result<Vec<Message>, meerkat_client::LlmError> {
        Ok(messages.to_vec())
    }

    fn stream<'a>(&'a self, request: &'a LlmRequest) -> meerkat_llm_core::LlmStream<'a> {
        self.seen.lock().unwrap().push(
            request
                .tools
                .iter()
                .map(|tool| tool.name.to_string())
                .collect(),
        );
        let calls = self.script.lock().unwrap().pop_front().unwrap_or_default();
        let mut events = Vec::new();
        let stop_reason = if calls.is_empty() {
            events.push(LlmEvent::TextDelta {
                delta: "done".into(),
                meta: None,
            });
            meerkat_core::StopReason::EndTurn
        } else {
            for (id, name, args) in calls {
                events.push(LlmEvent::ToolCallComplete {
                    id: id.into(),
                    name: name.into(),
                    args,
                    meta: None,
                });
            }
            meerkat_core::StopReason::ToolUse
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

/// A stdio MCP server as a shell loop that lists the three desk tools. With
/// a `gate`, it answers `initialize` only once that file exists, so a row
/// decides when the server finishes connecting.
fn desk_server(gate: Option<&Path>) -> meerkat_core::McpServerConfig {
    let script = r#"while IFS= read -r line; do
  id=$(printf '%s\n' "$line" | sed -n 's/.*"id":\([0-9][0-9]*\).*/\1/p')
  case "$line" in
    *'"method":"initialize"'*)
      if [ -n "$DESK_GATE" ]; then while [ ! -e "$DESK_GATE" ]; do sleep 0.05; done; fi
      printf '{"jsonrpc":"2.0","id":%s,"result":{"protocolVersion":"2025-03-26","capabilities":{"tools":{}},"serverInfo":{"name":"desk-fixture","version":"0"}}}\n' "$id" ;;
    *'"method":"tools/list"'*) printf '{"jsonrpc":"2.0","id":%s,"result":{"tools":[{"name":"desk_lookup","description":"Look up an order by its number","inputSchema":{"type":"object"}},{"name":"desk_refund","description":"Refund an order","inputSchema":{"type":"object"}},{"name":"desk_count","description":"Count the stock of an item","inputSchema":{"type":"object"}}]}}\n' "$id" ;;
    *'"method":"tools/call"'*) printf '{"jsonrpc":"2.0","id":%s,"result":{"content":[{"type":"text","text":"ok"}]}}\n' "$id" ;;
  esac
done
"#;
    let mut env = HashMap::new();
    if let Some(gate) = gate {
        env.insert(
            "DESK_GATE".to_owned(),
            gate.to_str().expect("a UTF-8 path").to_owned(),
        );
    }
    meerkat_core::McpServerConfig::stdio(
        SERVER,
        "/bin/sh",
        vec!["-c".to_owned(), script.to_owned()],
        env,
    )
}

fn choice(mode: Option<ToolDiscoveryMode>, pinned: &[&str]) -> ToolDiscovery {
    let mut discovery = ToolDiscovery::with_mode(mode);
    discovery.inline = pinned.iter().copied().collect();
    discovery
}

/// An agent of the real factory over `server`, with `discovery` as its
/// host's choice. With `wait_for_mcp` the build ends once the server has
/// connected.
async fn agent_with(
    client: Arc<ScriptedModel>,
    discovery: ToolDiscovery,
    server: meerkat_core::McpServerConfig,
    wait_for_mcp: bool,
) -> DynAgent {
    let mut build = AgentBuildConfig::new("claude-sonnet-4-5");
    build.llm_client_override = Some(client);
    build.wait_for_mcp = wait_for_mcp;
    build.mcp_servers = vec![server];
    build.tool_discovery = discovery;
    let factory = AgentFactory::minimal()
        .session_store(Arc::new(meerkat_store::MemoryStore::new()))
        .with_mcp_stdio_launch_profile(McpStdioLaunchProfile::trusted_host());
    tokio::time::timeout(
        Duration::from_mins(1),
        factory.build_agent(build, &Config::default()),
    )
    .await
    .expect("the build ends")
    .expect("the build succeeds")
}

/// The same build on a runtime that owns the session, the server still
/// connecting when the build ends. The notice of a connecting server is
/// read from the MCP lifecycle handle of the session's runtime bindings, so
/// only a session a runtime owns is told of one. The runtime is handed back
/// with the agent, which runs on it.
async fn runtime_owned_agent_with(
    client: Arc<ScriptedModel>,
    discovery: ToolDiscovery,
    server: meerkat_core::McpServerConfig,
) -> (Arc<meerkat_runtime::MeerkatMachine>, DynAgent) {
    let runtime = Arc::new(meerkat_runtime::MeerkatMachine::ephemeral());
    let session = meerkat_core::Session::new();
    let bindings = runtime
        .prepare_bindings(session.id().clone())
        .await
        .expect("session runtime bindings");
    let mut build = AgentBuildConfig::new("claude-sonnet-4-5");
    build.llm_client_override = Some(client);
    build.mcp_servers = vec![server];
    build.tool_discovery = discovery;
    build.resume_session = Some(session);
    build.resume_session_intent = meerkat_core::SessionBuildIntent::Mint;
    build.runtime_build_mode = meerkat_core::RuntimeBuildMode::SessionOwned(bindings);
    let factory = AgentFactory::minimal()
        .session_store(Arc::new(meerkat_store::MemoryStore::new()))
        .with_mcp_stdio_launch_profile(McpStdioLaunchProfile::trusted_host());
    let agent = tokio::time::timeout(
        Duration::from_mins(1),
        factory.build_agent(build, &Config::default()),
    )
    .await
    .expect("the build ends")
    .expect("the build succeeds");
    (runtime, agent)
}

async fn turn(agent: &mut DynAgent) {
    let result = tokio::time::timeout(
        Duration::from_mins(1),
        agent.run("prompt".to_string().into()),
    )
    .await
    .expect("the run ends")
    .expect("the run succeeds");
    assert_eq!(result.text, "done");
}

/// The names among `wanted` that `request` carries, in the order of `wanted`.
fn sent<'a>(request: &[String], wanted: &[&'a str]) -> Vec<&'a str> {
    wanted
        .iter()
        .copied()
        .filter(|name| request.iter().any(|tool| tool == name))
        .collect()
}

/// The bodies of the session's system notices that start with `prefix`.
fn notices(agent: &DynAgent, prefix: &str) -> Vec<String> {
    agent
        .session()
        .messages()
        .iter()
        .filter_map(|message| match message {
            Message::SystemNotice(notice) => notice.body.clone(),
            _ => None,
        })
        .filter(|body| body.starts_with(prefix))
        .collect()
}

/// The names the session's deferred catalog notices announce, sorted.
fn announced(agent: &DynAgent) -> Vec<String> {
    let mut names = agent
        .session()
        .messages()
        .iter()
        .filter_map(|message| match message {
            Message::SystemNotice(notice) => Some(notice),
            _ => None,
        })
        .flat_map(|notice| notice.blocks.iter())
        .filter_map(|block| match block {
            SystemNoticeBlock::ToolConfig { payload } => payload.deferred_catalog_delta.as_ref(),
            _ => None,
        })
        .flat_map(|delta| delta.added_hidden_names.iter())
        .map(ToString::to_string)
        .collect::<Vec<_>>();
    names.sort();
    names
}

fn result_of(agent: &DynAgent, id: &str) -> String {
    agent
        .session()
        .messages()
        .iter()
        .find_map(|message| match message {
            Message::ToolResults { results, .. } => {
                results.iter().find(|result| result.tool_use_id == id)
            }
            _ => None,
        })
        .expect("a tool result for the scripted call")
        .text_content()
}

/// Mode `inline` over a connected server: every tool of the server is in
/// every request, no control tool is mounted, and no deferred catalog notice
/// is written. The same server on a build that states no choice is the
/// control: its tools wait behind the catalog, whose control tools every
/// request carries.
#[tokio::test]
async fn mode_inline_sends_every_tool_of_an_mcp_server_with_every_request() {
    let client = ScriptedModel::new(Vec::new());
    let mut agent = agent_with(
        client.clone(),
        choice(Some(ToolDiscoveryMode::Inline), &[]),
        desk_server(None),
        true,
    )
    .await;
    turn(&mut agent).await;
    turn(&mut agent).await;
    let requests = client.requests();
    assert_eq!(requests.len(), 2, "one request a turn");
    for request in &requests {
        assert_eq!(
            (sent(request, &DESK), sent(request, &CONTROL)),
            (DESK.to_vec(), Vec::new()),
            "every tool of the server and no control tool: {request:?}"
        );
    }
    assert_eq!(
        notices(&agent, DEFERRED_NOTICE),
        Vec::<String>::new(),
        "nothing waits, so nothing is announced as waiting"
    );

    let client = ScriptedModel::new(Vec::new());
    let mut agent = agent_with(
        client.clone(),
        ToolDiscovery::default(),
        desk_server(None),
        true,
    )
    .await;
    turn(&mut agent).await;
    let request = &client.requests()[0];
    assert_eq!(
        (sent(request, &DESK), sent(request, &CONTROL)),
        (Vec::new(), CONTROL.to_vec()),
        "without the choice the server's tools wait: {request:?}"
    );
    assert_eq!(announced(&agent), {
        let mut names = DESK.map(str::to_string).to_vec();
        names.sort();
        names
    });
}

/// One turn of an agent whose session a runtime owns. The runtime stamps
/// each run with its kind before it starts it; a row that drives the agent
/// itself states the kind in its place.
async fn runtime_owned_turn(agent: &mut DynAgent) {
    agent.set_runtime_execution_kind(Some(
        meerkat_core::lifecycle::RuntimeExecutionKind::ContentTurn,
    ));
    turn(agent).await;
}

/// Run turns of an agent whose session a runtime owns, a short pause apart,
/// until `ready` holds. Answers whether it came to hold.
async fn turns_until(agent: &mut DynAgent, ready: impl Fn(&DynAgent) -> bool) -> bool {
    for _ in 0..400 {
        runtime_owned_turn(agent).await;
        if ready(agent) {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    false
}

/// Mode `inline` over a server that is still connecting when the first turn
/// runs, on a runtime that owns the session. The model is told so in the
/// same words as on a build without the choice: by the notice of the
/// runtime's MCP lifecycle, and by the notice of the turn boundary, which
/// names the connecting source of the build's exact catalog. Once the server
/// has connected its tools are in the next request, with no control tool
/// before or after, and no tool is ever announced as waiting. The control
/// build mounts the control tools while the server connects and keeps the
/// server's tools behind the catalog afterwards.
#[tokio::test]
async fn mode_inline_tells_of_a_connecting_server_as_before_and_then_sends_its_tools() {
    let directory = tempfile::tempdir().expect("a directory for the gates");

    let gate = directory.path().join("inline.gate");
    let client = ScriptedModel::new(Vec::new());
    let (_runtime, mut agent) = runtime_owned_agent_with(
        client.clone(),
        choice(Some(ToolDiscoveryMode::Inline), &[]),
        desk_server(Some(&gate)),
    )
    .await;
    runtime_owned_turn(&mut agent).await;
    let first = &client.requests()[0];
    assert_eq!(
        (sent(first, &DESK), sent(first, &CONTROL)),
        (Vec::new(), Vec::new()),
        "the server has not connected, and no control tool is mounted: {first:?}"
    );
    let pending_inline = notices(&agent, "Servers connecting:");
    assert_eq!(pending_inline, vec![PENDING.to_string()]);
    std::fs::write(&gate, b"open").expect("open the gate");
    assert!(
        turns_until(&mut agent, |_| {
            client
                .requests()
                .last()
                .is_some_and(|request| sent(request, &DESK) == DESK.to_vec())
        })
        .await,
        "the connected server's tools come to be in a request: {:?}",
        client.requests().last()
    );
    assert!(
        client
            .requests()
            .iter()
            .all(|request| sent(request, &CONTROL).is_empty()),
        "no request carries a control tool: {:?}",
        client.requests()
    );
    let boundary_inline = notices(&agent, DEFERRED_NOTICE);
    assert_eq!(
        boundary_inline.len(),
        1,
        "the boundary tells once of the connecting source, and never of a tool that waits: \
         {boundary_inline:?}"
    );
    assert!(
        boundary_inline[0].contains("sources still connecting:"),
        "{boundary_inline:?}"
    );
    assert_eq!(announced(&agent), Vec::<String>::new());
    assert_eq!(
        notices(&agent, "Servers connecting:"),
        Vec::<String>::new(),
        "the notice is gone once the server has connected"
    );

    let gate = directory.path().join("control.gate");
    let client = ScriptedModel::new(Vec::new());
    let (_runtime, mut agent) = runtime_owned_agent_with(
        client.clone(),
        ToolDiscovery::default(),
        desk_server(Some(&gate)),
    )
    .await;
    runtime_owned_turn(&mut agent).await;
    let first = &client.requests()[0];
    assert_eq!(
        (sent(first, &DESK), sent(first, &CONTROL)),
        (Vec::new(), CONTROL.to_vec()),
        "without the choice a connecting server brings the control tools: {first:?}"
    );
    assert_eq!(
        notices(&agent, "Servers connecting:"),
        pending_inline,
        "the same words with and without the choice"
    );
    assert_eq!(
        notices(&agent, DEFERRED_NOTICE),
        boundary_inline,
        "the boundary's words for the connecting source, with and without the choice"
    );
    std::fs::write(&gate, b"open").expect("open the gate");
    assert!(
        turns_until(&mut agent, |agent| !announced(agent).is_empty()).await,
        "the connected server's tools come to be announced as waiting"
    );
    assert!(
        client
            .requests()
            .iter()
            .all(|request| sent(request, &DESK).is_empty()),
        "without the choice the server's tools wait: {:?}",
        client.requests()
    );
}

/// A pinned name keeps one tool of the server in every request while the
/// server's other tools wait: the requests carry the pinned tool and the
/// control tools, a search answers the two that wait, and the deferred
/// catalog notice announces those two. Mode `deferred` beside the pin
/// changes nothing here.
#[tokio::test]
async fn a_pinned_mcp_tool_is_sent_with_every_request_while_the_servers_other_tools_wait() {
    for mode in [None, Some(ToolDiscoveryMode::Deferred)] {
        let client =
            ScriptedModel::new(vec![vec![("search-all", "tool_catalog_search", json!({}))]]);
        let mut agent = agent_with(
            client.clone(),
            choice(mode, &[LOOKUP]),
            desk_server(None),
            true,
        )
        .await;
        turn(&mut agent).await;
        turn(&mut agent).await;
        let requests = client.requests();
        assert_eq!(requests.len(), 3, "{mode:?}: a tool round, its end, a turn");
        for request in &requests {
            assert_eq!(
                (sent(request, &DESK), sent(request, &CONTROL)),
                (vec![LOOKUP], CONTROL.to_vec()),
                "{mode:?}: the pinned tool and the control tools: {request:?}"
            );
        }
        let search_text = result_of(&agent, "search-all");
        let search: serde_json::Value = serde_json::from_str(&search_text).unwrap();
        let mut found = search["results"]
            .as_array()
            .unwrap()
            .iter()
            .map(|row| row["name"].as_str().unwrap().to_string())
            .collect::<Vec<_>>();
        found.sort();
        assert_eq!(
            found,
            vec![COUNT.to_string(), REFUND.to_string()],
            "{mode:?}: a search answers the tools that wait: {search_text}"
        );
        assert_eq!(
            announced(&agent),
            vec![COUNT.to_string(), REFUND.to_string()],
            "{mode:?}: the notice announces the tools that wait"
        );
    }
}

/// A build that pins every tool of the server leaves nothing behind the
/// catalog: once the server has connected, every request carries the three
/// tools and nothing is announced as waiting. The control tools stay, as
/// for any build with an MCP server: the server can still bring a tool the
/// build does not pin.
#[tokio::test]
async fn pinning_every_tool_of_an_mcp_server_leaves_nothing_behind_the_catalog() {
    let client = ScriptedModel::new(Vec::new());
    let mut agent = agent_with(client.clone(), choice(None, &DESK), desk_server(None), true).await;
    turn(&mut agent).await;
    turn(&mut agent).await;
    for request in &client.requests() {
        assert_eq!(
            (sent(request, &DESK), sent(request, &CONTROL)),
            (DESK.to_vec(), CONTROL.to_vec()),
            "every tool of the server, beside the control tools: {request:?}"
        );
    }
    assert_eq!(announced(&agent), Vec::<String>::new());
}

/// The tools a build does not pin wait by the catalog's own rule, which
/// leaves a single tool with a small definition inline: a build that pins
/// two of the server's three tools is sent the third with every request as
/// well, and nothing is announced as waiting.
#[tokio::test]
async fn pins_that_leave_one_small_tool_of_an_mcp_server_send_that_tool_too() {
    let client = ScriptedModel::new(Vec::new());
    let mut agent = agent_with(
        client.clone(),
        choice(None, &[LOOKUP, REFUND]),
        desk_server(None),
        true,
    )
    .await;
    turn(&mut agent).await;
    turn(&mut agent).await;
    for request in &client.requests() {
        assert_eq!(
            (sent(request, &DESK), sent(request, &CONTROL)),
            (DESK.to_vec(), CONTROL.to_vec()),
            "the pinned tools and the one tool left, beside the control tools: {request:?}"
        );
    }
    assert_eq!(announced(&agent), Vec::<String>::new());
}

/// The text and the error flag of the result the scripted call `id` was
/// given.
fn outcome_of(agent: &DynAgent, id: &str) -> (String, bool) {
    agent
        .session()
        .messages()
        .iter()
        .find_map(|message| match message {
            Message::ToolResults { results, .. } => {
                results.iter().find(|result| result.tool_use_id == id)
            }
            _ => None,
        })
        .map(|result| (result.text_content(), result.is_error))
        .expect("a tool result for the scripted call")
}

/// A tool the choice keeps inline is called with no load before it, and its
/// server answers the call: a pinned tool, and a tool under mode `inline`.
#[tokio::test]
async fn a_tool_the_choice_keeps_inline_is_called_without_a_load() {
    for (label, discovery, tool) in [
        ("a pinned tool", choice(None, &[LOOKUP]), LOOKUP),
        (
            "a tool under mode inline",
            choice(Some(ToolDiscoveryMode::Inline), &[]),
            REFUND,
        ),
    ] {
        let client = ScriptedModel::new(vec![vec![("call-1", tool, json!({}))]]);
        let mut agent = agent_with(client.clone(), discovery, desk_server(None), true).await;
        turn(&mut agent).await;
        let (answer, is_error) = outcome_of(&agent, "call-1");
        assert!(
            !is_error && answer.contains("ok"),
            "{label}: the call of {tool} is answered by its server, not refused: {answer}"
        );
    }
}

/// A build of the real factory over `server` on `runtime`, which owns the
/// session, with `store` as its session store. With `wait_for_mcp` the
/// build ends once the server has connected.
#[allow(clippy::too_many_arguments)]
async fn owned_build(
    runtime: &Arc<meerkat_runtime::MeerkatMachine>,
    store: &Arc<meerkat_store::MemoryStore>,
    session: meerkat_core::Session,
    intent: meerkat_core::SessionBuildIntent,
    client: Arc<ScriptedModel>,
    discovery: ToolDiscovery,
    server: meerkat_core::McpServerConfig,
    wait_for_mcp: bool,
) -> DynAgent {
    let bindings = runtime
        .prepare_bindings(session.id().clone())
        .await
        .expect("session runtime bindings");
    let mut build = AgentBuildConfig::new("claude-sonnet-4-5");
    build.llm_client_override = Some(client);
    build.wait_for_mcp = wait_for_mcp;
    build.mcp_servers = vec![server];
    build.tool_discovery = discovery;
    build.resume_session = Some(session);
    build.resume_session_intent = intent;
    build.runtime_build_mode = meerkat_core::RuntimeBuildMode::SessionOwned(bindings);
    let factory = AgentFactory::minimal()
        .session_store(store.clone())
        .with_mcp_stdio_launch_profile(McpStdioLaunchProfile::trusted_host());
    tokio::time::timeout(
        Duration::from_mins(1),
        factory.build_agent(build, &Config::default()),
    )
    .await
    .expect("the build ends")
    .expect("the build succeeds")
}

/// The session of a first build under `first`, in which the model plays
/// `script` over two turns, and the store it was built on. The agent is
/// dropped: a later build of the session is another process's.
async fn session_after(
    first: ToolDiscovery,
    script: Vec<Vec<Call>>,
) -> (
    Arc<meerkat_store::MemoryStore>,
    meerkat_core::Session,
    Vec<Vec<String>>,
) {
    let store = Arc::new(meerkat_store::MemoryStore::new());
    let runtime = Arc::new(meerkat_runtime::MeerkatMachine::ephemeral());
    let client = ScriptedModel::new(script);
    let mut agent = owned_build(
        &runtime,
        &store,
        meerkat_core::Session::new(),
        meerkat_core::SessionBuildIntent::Mint,
        client.clone(),
        first,
        desk_server(None),
        true,
    )
    .await;
    runtime_owned_turn(&mut agent).await;
    runtime_owned_turn(&mut agent).await;
    let session = agent.session().clone();
    (store, session, client.requests())
}

/// The desk tools and the control tools of the first request of `session`
/// built again under `second`, on a runtime that does not hold the
/// session's earlier registration.
async fn offered_after_a_rebuild(
    store: &Arc<meerkat_store::MemoryStore>,
    session: meerkat_core::Session,
    second: ToolDiscovery,
) -> (Vec<&'static str>, Vec<&'static str>) {
    let runtime = Arc::new(meerkat_runtime::MeerkatMachine::ephemeral());
    let client = ScriptedModel::new(Vec::new());
    let mut agent = owned_build(
        &runtime,
        store,
        session,
        meerkat_core::SessionBuildIntent::Resume,
        client.clone(),
        second,
        desk_server(None),
        true,
    )
    .await;
    runtime_owned_turn(&mut agent).await;
    let requests = client.requests();
    let last = requests.last().expect("a request of the rebuilt session");
    (sent(last, &DESK), sent(last, &CONTROL))
}

/// A session that has loaded a tool from the deferred catalog and is then
/// built again under another choice, on a runtime that does not hold its
/// earlier registration (a member whose process starts again after its
/// role's table changed). Every rebuild succeeds, and the session is
/// offered its tools by the new choice: the loaded tool stays offered, and
/// what the new choice keeps inline is offered beside it.
#[tokio::test]
async fn a_session_that_loaded_a_tool_is_built_again_under_another_choice() {
    for (label, second, desk, control) in [
        (
            "no choice",
            ToolDiscovery::default(),
            vec![REFUND],
            CONTROL.to_vec(),
        ),
        (
            "mode inline",
            choice(Some(ToolDiscoveryMode::Inline), &[]),
            DESK.to_vec(),
            Vec::new(),
        ),
        (
            "a pin of the loaded tool",
            choice(None, &[REFUND]),
            vec![REFUND],
            CONTROL.to_vec(),
        ),
        (
            "a pin of another tool",
            choice(None, &[LOOKUP]),
            vec![LOOKUP, REFUND],
            CONTROL.to_vec(),
        ),
        (
            "a pin of every tool",
            choice(None, &DESK),
            DESK.to_vec(),
            CONTROL.to_vec(),
        ),
    ] {
        let (store, session, requests) = session_after(
            ToolDiscovery::default(),
            vec![vec![(
                "load-1",
                "tool_catalog_load",
                json!({ "names": [REFUND] }),
            )]],
        )
        .await;
        assert_eq!(
            sent(requests.last().expect("a request"), &DESK),
            vec![REFUND],
            "{label}: after its load the session is offered the loaded tool and no other \
             tool of the server: {requests:?}"
        );
        assert_eq!(
            offered_after_a_rebuild(&store, session, second).await,
            (desk, control),
            "{label}: the rebuilt session's desk tools and control tools"
        );
    }
}

/// The other direction: a session that ran under mode `inline`, where it
/// called a tool with no load, and is then built again without that choice
/// on a runtime that does not hold its earlier registration. It is offered
/// its tools by the new choice: under none the server's tools wait behind
/// the catalog again, and under a pinned name that tool is sent.
#[tokio::test]
async fn a_session_that_ran_under_mode_inline_is_built_again_without_it() {
    for (label, second, desk) in [
        ("no choice", ToolDiscovery::default(), Vec::new()),
        ("a pinned name", choice(None, &[LOOKUP]), vec![LOOKUP]),
    ] {
        let (store, session, requests) = session_after(
            choice(Some(ToolDiscoveryMode::Inline), &[]),
            vec![vec![("call-1", REFUND, json!({}))]],
        )
        .await;
        assert!(
            requests.iter().all(|request| {
                sent(request, &DESK) == DESK.to_vec() && sent(request, &CONTROL).is_empty()
            }),
            "{label}: under mode inline every request carries the server's tools and no \
             control tool: {requests:?}"
        );
        assert_eq!(
            offered_after_a_rebuild(&store, session, second).await,
            (desk, CONTROL.to_vec()),
            "{label}: the rebuilt session's desk tools and control tools"
        );
    }
}

/// A pinned tool of a server that connects after the build. While the
/// server connects none of its tools is known: the request carries the
/// control tools and no tool of the server. Once it has connected, the
/// pinned tool is sent with every request and the server's other tools wait
/// behind the catalog.
#[tokio::test]
async fn a_pinned_tool_of_a_server_that_connects_after_the_build_is_sent_once_it_has() {
    let directory = tempfile::tempdir().expect("a directory for the gate");
    let gate = directory.path().join("pinned.gate");
    let client = ScriptedModel::new(Vec::new());
    let (_runtime, mut agent) = runtime_owned_agent_with(
        client.clone(),
        choice(None, &[LOOKUP]),
        desk_server(Some(&gate)),
    )
    .await;
    runtime_owned_turn(&mut agent).await;
    let first = &client.requests()[0];
    assert_eq!(
        (sent(first, &DESK), sent(first, &CONTROL)),
        (Vec::new(), CONTROL.to_vec()),
        "the server has not connected: {first:?}"
    );
    std::fs::write(&gate, b"open").expect("open the gate");
    assert!(
        turns_until(&mut agent, |_| {
            client
                .requests()
                .last()
                .is_some_and(|request| sent(request, &DESK) == vec![LOOKUP])
        })
        .await,
        "the pinned tool comes to be in a request: {:?}",
        client.requests().last()
    );
    assert!(
        client.requests().iter().all(|request| {
            sent(request, &[REFUND, COUNT]).is_empty()
                && sent(request, &CONTROL) == CONTROL.to_vec()
        }),
        "no request carries a tool that waits, and every request carries the control tools: {:?}",
        client.requests()
    );
    assert_eq!(
        announced(&agent),
        vec![COUNT.to_string(), REFUND.to_string()],
        "the server's other tools are announced as waiting"
    );
}
