//! Current deferred-catalogue limitation through the three stock fork routes.
//! A child keeps its source's dispatcher and transcript, but loads deferred
//! tools for itself. Request bytes are evidence of offerings, not cache hits.
#![cfg(not(target_arch = "wasm32"))]
#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]

mod support;

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use meerkat_client::LlmRequest;
use meerkat_core::{
    AgentToolDispatcher, ContentInput, HandlingMode, Message, ToolCallView,
    ToolCatalogCapabilities, ToolCatalogEntry, ToolDef, ToolDispatchOutcome, ToolError,
    ToolProvenance, ToolResult, ToolSourceKind,
};
use meerkat_mob::{
    AgentIdentity, BoundedResultSpec, MobDefinition, MobHandle, MobId, MobRuntimeMode, ProfileName,
    SpawnMemberSpec, WorkOrigin, WorkSpec,
};
use meerkat_mob_mcp::{AgentMobToolSurface, DetachedCompletionDelivery, MobMcpState};
use serde_json::{Value, json};
use support::{ScriptedCouncilClient, ScriptedTurn, last_user_text, role_in_request};

const LOADED: &str = "fork_catalogue_loaded_callback";
const UNLOADED: &str = "fork_catalogue_unloaded_callback";
const SOURCE_TASK: &str = "FORK_CATALOGUE-SOURCE-LOAD";
const CHILD_TASK: &str = "FORK_CATALOGUE-CHILD-PROBE";
const FORK_TASK: &str = "FORK_CATALOGUE-STOCK-FORK-OFF";
const COUNCIL_ROLE: &str = "fork_catalogue-local-participant";

struct HostTools {
    definitions: Arc<[Arc<ToolDef>]>,
    effects: AtomicUsize,
}

impl HostTools {
    fn new() -> Self {
        Self {
            definitions: [LOADED, UNLOADED]
                .into_iter()
                .map(|name| {
                    Arc::new(
                        ToolDef::new(
                            name,
                            format!("Count the requested deferred callback {name}."),
                            json!({"type":"object","properties":{},"additionalProperties":false}),
                        )
                        .with_provenance(Self::provenance()),
                    )
                })
                .collect::<Vec<_>>()
                .into(),
            effects: AtomicUsize::new(0),
        }
    }

    fn provenance() -> ToolProvenance {
        ToolProvenance {
            kind: ToolSourceKind::Callback,
            source_id: "fork_catalogue-host".into(),
            artifact: None,
        }
    }
}

#[async_trait]
impl AgentToolDispatcher for HostTools {
    fn tools(&self) -> Arc<[Arc<ToolDef>]> {
        Arc::clone(&self.definitions)
    }

    fn tool_catalog_capabilities(&self) -> ToolCatalogCapabilities {
        ToolCatalogCapabilities {
            exact_catalog: true,
            may_require_catalog_control_plane: false,
        }
    }

    fn tool_catalog(&self) -> Arc<[ToolCatalogEntry]> {
        self.definitions
            .iter()
            .map(|tool| {
                ToolCatalogEntry::session_deferred(Arc::clone(tool), true, Self::provenance())
            })
            .collect::<Vec<_>>()
            .into()
    }

    async fn dispatch(&self, call: ToolCallView<'_>) -> Result<ToolDispatchOutcome, ToolError> {
        assert_eq!(call.name, LOADED, "only the selected callback may execute");
        self.effects.fetch_add(1, Ordering::SeqCst);
        Ok(ToolResult::new(
            call.id.to_string(),
            "fork_catalogue callback executed".into(),
            false,
        )
        .into())
    }
}

#[derive(Clone, Debug)]
struct Request {
    names: Vec<String>,
    bytes: Vec<u8>,
    messages: Vec<Message>,
    effects: usize,
}

impl Request {
    fn capture(request: &LlmRequest, host: &HostTools) -> Self {
        Self {
            names: request
                .tools
                .iter()
                .map(|tool| tool.name.to_string())
                .collect(),
            bytes: serde_json::to_vec(&request.tools).unwrap(),
            messages: request.messages.clone(),
            effects: host.effects.load(Ordering::SeqCst),
        }
    }

    fn receipt(&self) -> Value {
        json!({
            "names": self.names,
            "serialized_tools": String::from_utf8(self.bytes.clone()).unwrap(),
            "tool_bytes": self.bytes.len(),
            "messages": self.messages,
            "callback_effects": self.effects,
        })
    }
}

#[derive(Default)]
struct Trace {
    source: Vec<Request>,
    child: Vec<Request>,
    stock_fork: Vec<Request>,
}

fn result<'a>(messages: &'a [Message], id: &str) -> Option<&'a ToolResult> {
    messages
        .iter()
        .filter_map(|message| match message {
            Message::ToolResults { results, .. } => Some(results),
            _ => None,
        })
        .flatten()
        .find(|result| result.tool_use_id == id)
}

fn call(id: &str, name: &str, args: Value) -> ScriptedTurn {
    ScriptedTurn::ToolCall {
        id: id.to_string(),
        name: name.to_string(),
        args,
    }
}

fn script(
    trace: Arc<Mutex<Trace>>,
    host: Arc<HostTools>,
) -> impl Fn(&LlmRequest) -> ScriptedTurn + Send + Sync {
    move |request| {
        let user = last_user_text(request);
        let child =
            user.contains(CHILD_TASK) || role_in_request(request).as_deref() == Some(COUNCIL_ROLE);
        if child {
            trace
                .lock()
                .unwrap()
                .child
                .push(Request::capture(request, &host));
            if result(&request.messages, "fork_catalogue-child-before").is_none() {
                return call("fork_catalogue-child-before", LOADED, json!({}));
            }
            if result(&request.messages, "fork_catalogue-child-load").is_none() {
                return call(
                    "fork_catalogue-child-load",
                    "tool_catalog_load",
                    json!({"names":[LOADED]}),
                );
            }
            if result(&request.messages, "fork_catalogue-child-after").is_none() {
                return call("fork_catalogue-child-after", LOADED, json!({}));
            }
            return ScriptedTurn::Text("fork_catalogue child finished".into());
        }
        if user.contains(FORK_TASK) {
            trace
                .lock()
                .unwrap()
                .stock_fork
                .push(Request::capture(request, &host));
            if result(&request.messages, "fork_catalogue-stock-fork").is_none() {
                return call(
                    "fork_catalogue-stock-fork",
                    "fork_off",
                    json!({
                        "member_id":"fork_catalogue-child", "task":CHILD_TASK,
                        "result_label":"fork_catalogue-fork", "max_text_bytes":4096,
                    }),
                );
            }
            return ScriptedTurn::Text("fork_catalogue source fork finished".into());
        }
        assert!(
            user.contains(SOURCE_TASK),
            "unexpected model request: {user}"
        );
        trace
            .lock()
            .unwrap()
            .source
            .push(Request::capture(request, &host));
        if result(&request.messages, "fork_catalogue-source-load").is_none() {
            call(
                "fork_catalogue-source-load",
                "tool_catalog_load",
                json!({"names":[LOADED]}),
            )
        } else {
            ScriptedTurn::Text("fork_catalogue source loaded".into())
        }
    }
}

struct Scene {
    state: Arc<MobMcpState>,
    handle: MobHandle,
    mob_id: MobId,
    host: Arc<HostTools>,
    trace: Arc<Mutex<Trace>>,
    source_prefix: Vec<Message>,
    _temp: tempfile::TempDir,
}

impl Scene {
    async fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let host = Arc::new(HostTools::new());
        let trace = Arc::new(Mutex::new(Trace::default()));
        let client = Arc::new(ScriptedCouncilClient::new(script(
            Arc::clone(&trace),
            Arc::clone(&host),
        )));
        let external: Arc<dyn AgentToolDispatcher> = host.clone();
        let state = support::agent_mob_tools_state(temp.path(), client, |state| {
            state.with_external_tools_provider(Some(Arc::new(move || Some(Arc::clone(&external)))))
        });
        state.set_detached_completion_delivery(DetachedCompletionDelivery::Unavailable);
        let mob_id = MobId::from(format!("fork_catalogue-{}", uuid::Uuid::new_v4().simple()));
        let definition = MobDefinition::from_toml(&format!(
            r#"
[mob]
id = "{mob_id}"
[profiles.worker]
model = "claude-haiku-4-5-20251001"
runtime_mode = "turn_driven"
external_addressable = true
[profiles.worker.tools]
comms = true
mob = true
[profiles.worker.tools.discovery]
mode = "deferred"
"#
        ))
        .unwrap();
        state.mob_create_definition(definition).await.unwrap();
        state
            .mob_spawn(
                &mob_id,
                ProfileName::from("worker"),
                AgentIdentity::from("source"),
                Some(MobRuntimeMode::TurnDriven),
                None,
                None,
            )
            .await
            .unwrap();
        let handle = state.handle_for(&mob_id).await.unwrap();
        run(&handle, "source", SOURCE_TASK).await;
        let source_id = handle
            .resolve_bridge_session_id(&AgentIdentity::from("source"))
            .await
            .unwrap();
        let source = state
            .session_service()
            .load_persisted_session(&source_id)
            .await
            .unwrap()
            .unwrap();
        let visibility = source.tool_visibility_state().unwrap().unwrap();
        assert!(visibility.active_requested_deferred_names.contains(LOADED));
        assert!(
            !visibility
                .active_requested_deferred_names
                .contains(UNLOADED)
        );
        let source_prefix = source.messages().to_vec();
        {
            let captured = trace.lock().unwrap();
            assert_eq!(captured.source.len(), 2);
            let initial = &captured.source[0];
            assert!(
                !initial
                    .names
                    .iter()
                    .any(|name| name == LOADED || name == UNLOADED)
            );
            for name in [
                "fork_off",
                "council",
                "tool_catalog_search",
                "tool_catalog_load",
            ] {
                assert!(
                    initial.names.iter().any(|offered| offered == name),
                    "stock source lacks {name}: {:?}",
                    initial.names
                );
            }
            let loaded = &captured.source[1];
            assert!(loaded.names.iter().any(|name| name == LOADED));
            assert!(!loaded.names.iter().any(|name| name == UNLOADED));
            assert!(
                !result(&loaded.messages, "fork_catalogue-source-load")
                    .unwrap()
                    .is_error
            );
        }
        Self {
            state,
            handle,
            mob_id,
            host,
            trace,
            source_prefix,
            _temp: temp,
        }
    }

    fn assert_child(&self, route: &str) {
        let trace = self.trace.lock().unwrap();
        assert_eq!(
            trace.child.len(),
            4,
            "one child performs refusal, load, call, completion"
        );
        let first = &trace.child[0];
        assert!(
            !first
                .names
                .iter()
                .any(|name| name == LOADED || name == UNLOADED)
        );
        assert_eq!(first.effects, 0);
        let refused = result(&trace.child[1].messages, "fork_catalogue-child-before").unwrap();
        assert!(refused.is_error, "the unrequested child call is refused");
        assert!(
            refused.text_content().contains("access_denied"),
            "{refused:?}"
        );
        assert_eq!(
            trace.child[1].effects, 0,
            "the refused call has no host effect"
        );
        let load = result(&trace.child[2].messages, "fork_catalogue-child-load").unwrap();
        assert!(!load.is_error, "child load succeeds: {load:?}");
        assert!(trace.child[2].names.iter().any(|name| name == LOADED));
        assert!(!trace.child[2].names.iter().any(|name| name == UNLOADED));
        assert_eq!(trace.child[2].effects, 0);
        let called = result(&trace.child[3].messages, "fork_catalogue-child-after").unwrap();
        assert!(
            !called.is_error,
            "the loaded child tool executes: {called:?}"
        );
        assert_eq!(trace.child[3].effects, 1);
        assert_eq!(self.host.effects.load(Ordering::SeqCst), 1);
        let offered: Vec<Value> = serde_json::from_slice(&trace.child[2].bytes).unwrap();
        let loaded_definition = offered.iter().find(|tool| tool["name"] == LOADED).unwrap();
        assert_eq!(
            loaded_definition,
            &serde_json::to_value(self.host.definitions[0].as_ref()).unwrap()
        );
        assert_ne!(
            first.bytes, trace.source[1].bytes,
            "loaded selection changes the first request tools block"
        );
        assert!(first.messages.len() >= self.source_prefix.len());
        assert_eq!(
            serde_json::to_value(&first.messages[..self.source_prefix.len()]).unwrap(),
            serde_json::to_value(&self.source_prefix).unwrap(),
            "the pre-fork committed transcript is retained verbatim"
        );
        eprintln!(
            "FORK_CATALOGUE_TRACE {}",
            json!({
                "route":route, "source_prefix_messages":self.source_prefix.len(),
                "source_requests":trace.source.iter().map(Request::receipt).collect::<Vec<_>>(),
                "child_requests":trace.child.iter().map(Request::receipt).collect::<Vec<_>>(),
                "stock_fork_requests":trace.stock_fork.iter().map(Request::receipt).collect::<Vec<_>>(),
                "provider_cache_hit_claim":false,
            })
        );
    }

    async fn finish(self) {
        drop(self.handle);
        let mobs: Vec<_> = self
            .state
            .mob_handles_snapshot()
            .await
            .unwrap()
            .into_iter()
            .map(|(mob, _)| mob)
            .collect();
        for mob in mobs {
            self.state.mob_destroy(&mob).await.unwrap();
        }
    }
}

async fn run(handle: &MobHandle, member: &str, task: &str) {
    let spec = BoundedResultSpec::new("fork_catalogue", 4096).unwrap();
    let work = handle
        .start_work_for_identity_bounded(
            AgentIdentity::from(member),
            WorkSpec::new(ContentInput::Text(task.into()), WorkOrigin::Internal),
            HandlingMode::Queue,
            spec.clone(),
        )
        .await
        .unwrap();
    tokio::time::timeout(Duration::from_mins(1), work.wait_bounded(spec))
        .await
        .unwrap()
        .unwrap();
}

#[tokio::test]
async fn stock_fork_off_child_loads_its_own_deferred_callback() {
    let scene = Scene::new().await;
    run(&scene.handle, "source", FORK_TASK).await;
    {
        let trace = scene.trace.lock().unwrap();
        assert_eq!(trace.stock_fork.len(), 2);
        let answer = result(&trace.stock_fork[1].messages, "fork_catalogue-stock-fork").unwrap();
        assert!(
            !answer.is_error,
            "actual stock fork_off succeeded: {answer:?}"
        );
    }
    scene.assert_child("stock fork_off from source model turn");
    scene.finish().await;
}

#[tokio::test]
async fn stock_fork_member_child_loads_its_own_deferred_callback() {
    let scene = Scene::new().await;
    let child = scene
        .handle
        .fork_member(
            &AgentIdentity::from("source"),
            SpawnMemberSpec::new("worker", AgentIdentity::from("fork_catalogue-child")),
            None,
        )
        .await
        .unwrap();
    assert_eq!(
        child.agent_identity,
        AgentIdentity::from("fork_catalogue-child")
    );
    run(&scene.handle, "fork_catalogue-child", CHILD_TASK).await;
    scene.assert_child("public MobHandle::fork_member then child turn");
    scene.finish().await;
}

#[tokio::test]
async fn stock_local_council_child_loads_its_own_deferred_callback() {
    let scene = Scene::new().await;
    let session = scene
        .handle
        .resolve_bridge_session_id(&AgentIdentity::from("source"))
        .await
        .unwrap();
    let authority =
        meerkat_runtime::mob_operator_authority::create_only_mob_operator_authority().unwrap();
    let authority = meerkat_runtime::mob_operator_authority::grant_manage_mob(
        &authority,
        scene.mob_id.as_str(),
        scene.handle.live_incarnation(),
    )
    .unwrap();
    let surface: Arc<dyn AgentToolDispatcher> = Arc::new(AgentMobToolSurface::new(
        Arc::clone(&scene.state),
        None,
        authority,
        "claude-haiku-4-5-20251001".into(),
        session.clone(),
        None,
        None,
        None,
    ));
    let surface = surface
        .bind_ops_lifecycle(
            Arc::new(meerkat_runtime::ops_lifecycle::RuntimeOpsLifecycleRegistry::new()),
            session,
        )
        .unwrap()
        .into_dispatcher();
    let args = serde_json::value::RawValue::from_string(json!({
        "topic":CHILD_TASK,
        "participants":[{"mob_id":scene.mob_id.as_str(),"member_id":"source","role":COUNCIL_ROLE}],
        "max_rounds":1,"max_exchanges":1,"timeout_seconds":60,
        "merge":{"policy":"selected_exchanges","participant":0,"exchange_sequences":[0]},
    }).to_string()).unwrap();
    let answer = surface
        .dispatch(ToolCallView {
            id: "fork_catalogue-council",
            name: "council",
            args: &args,
        })
        .await
        .unwrap();
    assert!(
        !answer.result.is_error,
        "actual stock council succeeded: {:?}",
        answer.result
    );
    scene.assert_child("stock council dispatcher with one local participant");
    scene.finish().await;
}

/// The stock fork route crosses the builtin definition cache without sharing
/// either session's loaded-name selection. The original three route fixtures
/// deliberately leave builtins off; this row keeps their helpers unchanged.
#[tokio::test]
async fn stock_fork_off_keeps_cached_builtin_definitions_and_session_loads_separate() {
    let temp = tempfile::tempdir().unwrap();
    let host = Arc::new(HostTools::new());
    let trace = Arc::new(Mutex::new(Trace::default()));
    let route_script = script(Arc::clone(&trace), Arc::clone(&host));
    let client = Arc::new(ScriptedCouncilClient::new(move |request| {
        let mut turn = route_script(request);
        if let ScriptedTurn::ToolCall { id, args, .. } = &mut turn
            && id.as_str() == "fork_catalogue-child-load"
        {
            // UNLOADED is selected only by the child. The parent's next
            // request must still omit it after the child has finished.
            *args = json!({"names":[LOADED, UNLOADED]});
        }
        turn
    }));
    let external: Arc<dyn AgentToolDispatcher> = host.clone();
    let state = support::agent_mob_tools_state(temp.path(), client, |state| {
        state.with_external_tools_provider(Some(Arc::new(move || Some(Arc::clone(&external)))))
    });
    state.set_detached_completion_delivery(DetachedCompletionDelivery::Unavailable);
    let mob_id = MobId::from(format!(
        "fork_catalogue-cache-{}",
        uuid::Uuid::new_v4().simple()
    ));
    let definition = MobDefinition::from_toml(&format!(
        r#"
[mob]
id = "{mob_id}"
[profiles.worker]
model = "claude-haiku-4-5-20251001"
runtime_mode = "turn_driven"
external_addressable = true
[profiles.worker.tools]
builtins = true
comms = true
mob = true
[profiles.worker.tools.discovery]
mode = "deferred"
"#
    ))
    .unwrap();
    state.mob_create_definition(definition).await.unwrap();
    state
        .mob_spawn(
            &mob_id,
            ProfileName::from("worker"),
            AgentIdentity::from("source"),
            Some(MobRuntimeMode::TurnDriven),
            None,
            None,
        )
        .await
        .unwrap();
    let handle = state.handle_for(&mob_id).await.unwrap();
    run(&handle, "source", SOURCE_TASK).await;
    let source_id = handle
        .resolve_bridge_session_id(&AgentIdentity::from("source"))
        .await
        .unwrap();
    let source = state
        .session_service()
        .load_persisted_session(&source_id)
        .await
        .unwrap()
        .unwrap();
    let visibility = source.tool_visibility_state().unwrap().unwrap();
    assert!(visibility.active_requested_deferred_names.contains(LOADED));
    assert!(
        !visibility
            .active_requested_deferred_names
            .contains(UNLOADED)
    );
    let source_prefix = source.messages().to_vec();

    run(&handle, "source", FORK_TASK).await;
    {
        let captured = trace.lock().unwrap();
        assert_eq!(captured.source.len(), 2);
        assert_eq!(captured.stock_fork.len(), 2);
        assert_eq!(captured.child.len(), 4);
        let initial = &captured.source[0];
        let loaded_source = &captured.source[1];
        let first_child = &captured.child[0];
        let loaded_child = &captured.child[2];
        let returned_source = &captured.stock_fork[1];
        for name in ["datetime", "task_list", "fork_off", "council"] {
            assert!(
                initial.names.iter().any(|offered| offered == name),
                "the source must mount real cached builtins and stock mob tools: {name}"
            );
            assert!(first_child.names.iter().any(|offered| offered == name));
        }
        assert!(
            !initial
                .names
                .iter()
                .any(|name| name == LOADED || name == UNLOADED)
        );
        assert!(loaded_source.names.iter().any(|name| name == LOADED));
        assert!(!loaded_source.names.iter().any(|name| name == UNLOADED));
        assert!(
            !first_child
                .names
                .iter()
                .any(|name| name == LOADED || name == UNLOADED)
        );
        let refused = result(&captured.child[1].messages, "fork_catalogue-child-before").unwrap();
        assert!(refused.is_error && refused.text_content().contains("access_denied"));
        assert_eq!(first_child.effects, 0);
        assert_eq!(
            captured.child[1].effects, 0,
            "the refused call never entered the host"
        );
        assert!(
            !result(&loaded_child.messages, "fork_catalogue-child-load")
                .unwrap()
                .is_error
        );
        assert!(loaded_child.names.iter().any(|name| name == LOADED));
        assert!(loaded_child.names.iter().any(|name| name == UNLOADED));
        assert_eq!(loaded_child.effects, 0);
        assert!(
            !result(&captured.child[3].messages, "fork_catalogue-child-after")
                .unwrap()
                .is_error
        );
        assert_eq!(captured.child[3].effects, 1);
        assert_eq!(host.effects.load(Ordering::SeqCst), 1);
        assert!(
            !result(&returned_source.messages, "fork_catalogue-stock-fork")
                .unwrap()
                .is_error
        );
        assert!(returned_source.names.iter().any(|name| name == LOADED));
        assert!(
            !returned_source.names.iter().any(|name| name == UNLOADED),
            "the child-only loaded name must not enter the parent's next request"
        );

        // Preserve the order and complete serialized definitions of every
        // tool except the two callbacks whose selection deliberately differs.
        // In particular, datetime/task_list above witness the real Composite
        // builtin cache, unlike the custom HostTools callback definitions.
        let without_callbacks = |request: &Request| {
            let mut definitions: Vec<ToolDef> = serde_json::from_slice(&request.bytes).unwrap();
            definitions.retain(|tool| tool.name != LOADED && tool.name != UNLOADED);
            serde_json::to_vec(&definitions).unwrap()
        };
        let stable_definitions = without_callbacks(initial);
        assert_eq!(stable_definitions, initial.bytes);
        for request in captured
            .source
            .iter()
            .chain(&captured.stock_fork)
            .chain(&captured.child)
        {
            assert_eq!(
                without_callbacks(request),
                stable_definitions,
                "builtin and other unselected tool definitions keep their exact order and bytes"
            );
        }
        assert_eq!(returned_source.bytes, loaded_source.bytes);
        assert_ne!(loaded_child.bytes, loaded_source.bytes);
        assert!(first_child.messages.len() >= source_prefix.len());
        assert_eq!(
            serde_json::to_value(&first_child.messages[..source_prefix.len()]).unwrap(),
            serde_json::to_value(&source_prefix).unwrap(),
            "the committed source transcript prefix is retained"
        );
        eprintln!(
            "FORK_CATALOGUE_CACHE_TRACE {}",
            json!({
                "route":"stock fork_off with real builtins",
                "source_prefix_messages":source_prefix.len(),
                "stable_definition_bytes":stable_definitions.len(),
                "stable_definition_names":initial.names,
                "source_requests":captured.source.iter().map(Request::receipt).collect::<Vec<_>>(),
                "child_requests":captured.child.iter().map(Request::receipt).collect::<Vec<_>>(),
                "stock_fork_requests":captured.stock_fork.iter().map(Request::receipt).collect::<Vec<_>>(),
                "provider_cache_hit_claim":false,
            })
        );
    }
    let source_after = state
        .session_service()
        .load_persisted_session(&source_id)
        .await
        .unwrap()
        .unwrap();
    let visibility_after = source_after.tool_visibility_state().unwrap().unwrap();
    assert!(
        visibility_after
            .active_requested_deferred_names
            .contains(LOADED)
    );
    assert!(
        !visibility_after
            .active_requested_deferred_names
            .contains(UNLOADED)
    );
    Scene {
        state,
        handle,
        mob_id,
        host,
        trace,
        source_prefix,
        _temp: temp,
    }
    .finish()
    .await;
}
