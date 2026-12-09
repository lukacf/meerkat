#![cfg(all(feature = "skills", not(target_arch = "wasm32")))]
#![allow(clippy::unwrap_used, clippy::expect_used)]

//! What a build's tool discovery choice leaves as it is: a build whose tool
//! sources report an exact catalog keeps one under every choice.
//!
//! The host of a build states how its tools are offered
//! (`AgentBuildConfig::tool_discovery`): nothing, pinned names, or mode
//! `inline`. More than the deferred catalog reads whether a build's catalog
//! is exact, and each of those readers answers differently for a catalog
//! that is not. The rows read three of them through the real factory, each
//! under no choice (the control), a pinned name and mode `inline`:
//!
//! - the live bridge's policy check, which refuses a member that is offered
//!   a tool whose execution contract is not Fast-only;
//! - the refusal of a call of a tool the catalog holds and that cannot be
//!   called now, which is `access_denied` and not `tool_not_found`;
//! - the catalog view a host reads, which shows the exact catalog and a
//!   source that is still connecting.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use meerkat::{AgentBuildConfig, AgentFactory, DynAgent, LlmDoneOutcome, LlmEvent, LlmRequest};
use meerkat_client::LlmClient;
use meerkat_core::types::ToolDef;
use meerkat_core::{
    AgentToolDispatcher, Config, Message, Provider, ToolCatalogCapabilities, ToolCatalogEntry,
    ToolDiscovery, ToolDiscoveryMode,
};
use serde_json::json;

const CONTROL: [&str; 2] = ["tool_catalog_load", "tool_catalog_search"];
const READY: &str = "desk_lookup";
const ASLEEP: &str = "desk_refund";
const SLOW_SOURCE: &str = "slow-desk";

/// One scripted tool call: its id, the tool and its arguments.
type Call = (&'static str, &'static str, serde_json::Value);

/// A scripted model. Each response takes the next step of the script and
/// makes its tool calls; once the script is used up it answers `done`.
#[derive(Default)]
struct ScriptedModel {
    script: Mutex<VecDeque<Vec<Call>>>,
}

impl ScriptedModel {
    fn new(script: Vec<Vec<Call>>) -> Arc<Self> {
        Arc::new(Self {
            script: Mutex::new(script.into()),
        })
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

/// A host's tools with an exact catalog: its entries as given, and the
/// sources it says are still connecting. Only an entry that can be called
/// now is listed as a tool.
struct HostCatalog {
    entries: Vec<ToolCatalogEntry>,
    pending: Vec<String>,
}

#[async_trait::async_trait]
impl AgentToolDispatcher for HostCatalog {
    fn tools(&self) -> Arc<[Arc<ToolDef>]> {
        self.entries
            .iter()
            .filter(|entry| entry.currently_callable())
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
        self.entries.clone().into()
    }

    fn pending_catalog_sources(&self) -> Arc<[String]> {
        self.pending.clone().into()
    }

    async fn dispatch(
        &self,
        call: meerkat_core::ToolCallView<'_>,
    ) -> Result<meerkat_core::ops::ToolDispatchOutcome, meerkat_core::error::ToolError> {
        Ok(
            meerkat_core::types::ToolResult::new(call.id.to_string(), "{}".to_string(), false)
                .into(),
        )
    }
}

fn tool(name: &str, description: &str) -> Arc<ToolDef> {
    Arc::new(ToolDef::new(name, description, json!({ "type": "object" })))
}

fn choice(mode: Option<ToolDiscoveryMode>, pinned: &[&str]) -> ToolDiscovery {
    let mut discovery = ToolDiscovery::with_mode(mode);
    discovery.inline = pinned.iter().copied().collect();
    discovery
}

/// The three choices a row is read under: none (the control), a pin of
/// `pinned`, and mode `inline`.
fn choices(pinned: &str) -> [(&'static str, ToolDiscovery); 3] {
    [
        ("no choice", ToolDiscovery::default()),
        ("a pinned name", choice(None, &[pinned])),
        ("mode inline", choice(Some(ToolDiscoveryMode::Inline), &[])),
    ]
}

/// An agent of the real factory over `host` as its external tools, with
/// `discovery` as its host's choice and a model that plays `script`.
async fn agent_over(
    host: HostCatalog,
    discovery: ToolDiscovery,
    script: Vec<Vec<Call>>,
) -> DynAgent {
    let mut build = AgentBuildConfig::new("claude-sonnet-4-5");
    build.llm_client_override = Some(ScriptedModel::new(script));
    build.external_tools = Some(Arc::new(host));
    build.tool_discovery = discovery;
    let factory =
        AgentFactory::minimal().session_store(Arc::new(meerkat_store::MemoryStore::new()));
    tokio::time::timeout(
        Duration::from_mins(1),
        factory.build_agent(build, &Config::default()),
    )
    .await
    .expect("the build ends")
    .expect("the build succeeds")
}

/// The live bridge's policy check refuses a member that is offered a tool
/// whose execution contract is not Fast-only. It reads the contracts from
/// the member's catalog, and only from an exact one, so a choice that made
/// the catalog read as not exact would admit the member. The host's one
/// tool here is streaming only: the member is refused under every choice.
#[tokio::test]
async fn a_streaming_only_tool_is_refused_on_the_live_bridge_under_every_choice() {
    const STREAMING: &str = "desk_follow";
    for (label, discovery) in choices(STREAMING) {
        let streaming = meerkat_core::StreamingToolExecutionPolicy::new(
            Duration::from_secs(1),
            Duration::from_secs(5),
        )
        .expect("a streaming policy");
        let contract = meerkat_core::ToolExecutionContract::new(
            std::collections::BTreeSet::from([meerkat_core::ToolExecutionMode::Streaming]),
            meerkat_core::ToolExecutionMode::Streaming,
            Some(streaming),
            None,
        )
        .expect("a streaming-only contract");
        let host = HostCatalog {
            entries: vec![
                ToolCatalogEntry::session_inline(
                    tool(STREAMING, "Follow an order as it moves"),
                    true,
                )
                .with_execution_contract(contract),
            ],
            pending: Vec::new(),
        };
        let agent = agent_over(host, discovery, Vec::new()).await;
        let visible = agent
            .tool_scope()
            .visible_tool_names()
            .expect("the visible tools");
        assert!(
            visible.iter().any(|name| name.as_str() == STREAMING),
            "{label}: the member is offered the streaming tool: {visible:?}"
        );
        let refusal = agent
            .validate_noncommitting_live_bridge_policy()
            .expect_err(&format!(
                "{label}: a member with a streaming-only tool is refused on the live bridge"
            ));
        assert!(
            refusal
                .to_string()
                .contains("supports only tools with a Fast-only execution contract"),
            "{label}: {refusal}"
        );
    }
}

/// A call of a tool that the member's catalog holds and that cannot be
/// called now is refused as `access_denied`: the tool is there, and not for
/// this call. A dispatcher without an exact catalog is asked for its tool
/// list instead, which does not hold such a tool, and the same call is
/// answered `tool_not_found`. The refusal is the same under every choice.
#[tokio::test]
async fn a_catalogued_tool_that_cannot_be_called_now_is_access_denied_under_every_choice() {
    for (label, discovery) in choices(READY) {
        let host = HostCatalog {
            entries: vec![
                ToolCatalogEntry::session_inline(tool(READY, "Look up an order"), true),
                ToolCatalogEntry::session_inline(tool(ASLEEP, "Refund an order"), false),
            ],
            pending: Vec::new(),
        };
        let mut agent = agent_over(
            host,
            discovery,
            vec![vec![("call-asleep", ASLEEP, json!({}))]],
        )
        .await;
        let result = tokio::time::timeout(
            Duration::from_mins(1),
            agent.run("prompt".to_string().into()),
        )
        .await
        .expect("the run ends")
        .expect("the run succeeds");
        assert_eq!(
            result.text, "done",
            "{label}: the run goes on after the refusal"
        );
        let refused = agent
            .session()
            .messages()
            .iter()
            .find_map(|message| match message {
                Message::ToolResults { results, .. } => results
                    .iter()
                    .find(|result| result.tool_use_id == "call-asleep"),
                _ => None,
            })
            .expect("a tool result for the scripted call");
        assert!(refused.is_error, "{label}: the call is refused");
        let payload: serde_json::Value =
            serde_json::from_str(&refused.text_content()).expect("a typed refusal");
        assert_eq!(
            payload["error"], "access_denied",
            "{label}: the refusal of a catalogued tool that cannot be called now: {payload}"
        );
    }
}

/// The catalog view a host reads of a member whose tool source is still
/// connecting shows an exact catalog and names the source, under every
/// choice. Under mode `inline` no catalog control tool is in that catalog:
/// the source's tools are sent once it has connected, and nothing is to be
/// searched for or loaded.
#[tokio::test]
async fn the_catalog_view_shows_the_exact_catalog_and_a_connecting_source_under_every_choice() {
    for (label, discovery) in choices(READY) {
        let keeps_everything_inline = discovery.keeps_every_tool_inline();
        let host = HostCatalog {
            entries: vec![ToolCatalogEntry::session_inline(
                tool(READY, "Look up an order"),
                true,
            )],
            pending: vec![SLOW_SOURCE.to_string()],
        };
        let agent = agent_over(host, discovery, Vec::new()).await;
        let view = agent.tool_catalog_view().expect("the catalog view");
        assert!(view.exact_catalog, "{label}: the catalog is exact");
        assert_eq!(
            view.pending_sources,
            vec![SLOW_SOURCE.to_string()],
            "{label}: the connecting source is shown"
        );
        let control = view
            .entries
            .iter()
            .filter(|entry| CONTROL.contains(&entry.name.as_str()))
            .count();
        assert_eq!(
            control,
            if keeps_everything_inline {
                0
            } else {
                CONTROL.len()
            },
            "{label}: the control tools in the catalog"
        );
    }
}
