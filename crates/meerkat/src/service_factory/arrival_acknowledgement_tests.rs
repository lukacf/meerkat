//! An ordinary (ungoverned) session acknowledges a real peer arrival through
//! the tool the factory gave it.
//!
//! Nothing between the model and the machine is a fixture. The session is
//! materialized the way a surface does it, so the factory reads the session's
//! own acknowledgement authority from the bindings its machine prepared and
//! attaches the adapter to the comms tools it mounts. The peer's message is
//! admitted by the runtime and shown by the runtime's own notice. The model
//! knows the id only from the `Delivery ID` line of that notice, and answers
//! with `acknowledge_arrival`.
//!
//! The row is the control beside the stock governed turn's refusal
//! (`a_stock_governed_turn_is_refused_an_arrival_acknowledgement` in
//! `tests/stock_governed_prompt.rs`): the same tool, called by a session's
//! own turn, where no governed work stands between the call and the
//! session's authority.

use super::*;
use async_trait::async_trait;
use futures::stream;
use meerkat_client::{LlmDoneOutcome, LlmEvent, LlmRequest};
use meerkat_core::service::{DeferredPromptPolicy, InitialTurnPolicy};
use meerkat_core::{AgentError, Message, Provider, SessionId, ToolResult};
use meerkat_runtime::identifiers::CorrelationId;
use meerkat_runtime::input::{
    InputDurability, InputHeader, InputOrigin, InputVisibility, PeerConvention, PeerInput,
};
use meerkat_runtime::store::RuntimeStore;
use meerkat_runtime::{InMemoryRuntimeStore, Input, MeerkatMachine};
use meerkat_session::PersistentSessionService;
use meerkat_store::{MemoryBlobStore, MemoryStore};
use serde_json::json;
use std::pin::Pin;
use std::sync::Mutex as StdMutex;
use std::time::Duration;
use tempfile::TempDir;

const DEADLINE: Duration = Duration::from_secs(20);

/// The model's first acknowledgement of the arrival it was shown.
const FIRST: &str = "acknowledge-1";
/// Its second acknowledgement of the same arrival, in the same turn.
const AGAIN: &str = "acknowledge-2";
/// The line of a notice that shows an arrival's id.
const SHOWN_UNDER: &str = "Delivery ID: ";

/// The id the newest notice of `messages` shows on its `Delivery ID` line,
/// read from the text a provider sends the model for that notice: the 36
/// characters after the label.
fn shown_delivery_id(messages: &[Message]) -> Option<String> {
    messages.iter().rev().find_map(|message| {
        let Message::SystemNotice(notice) = message else {
            return None;
        };
        let text = notice.model_projection_text();
        let (_, after) = text.rsplit_once(SHOWN_UNDER)?;
        after.get(..36).map(str::to_owned)
    })
}

/// The result of the tool call `call_id` in `messages`, when it is there.
fn feedback_in(messages: &[Message], call_id: &str) -> Option<ToolResult> {
    messages.iter().find_map(|message| match message {
        Message::ToolResults { results, .. } => results
            .iter()
            .find(|result| result.tool_use_id == call_id)
            .cloned(),
        _ => None,
    })
}

/// A model that acknowledges the arrival its request shows, twice, and then
/// ends its turn. It knows no id but the one a notice shows it. It records
/// every request's messages and offered tools.
#[derive(Default)]
struct AcknowledgingModel {
    requests: StdMutex<Vec<Vec<Message>>>,
    offered: StdMutex<Vec<Vec<String>>>,
}

impl AcknowledgingModel {
    fn requests(&self) -> Vec<Vec<Message>> {
        self.requests.lock().expect("requests").clone()
    }

    fn offered(&self) -> Vec<Vec<String>> {
        self.offered.lock().expect("offered").clone()
    }

    /// The result of `call_id` as the model received it.
    fn feedback(&self, call_id: &str) -> ToolResult {
        self.requests()
            .iter()
            .find_map(|messages| feedback_in(messages, call_id))
            .unwrap_or_else(|| panic!("a request carries the result of {call_id}"))
    }
}

#[async_trait]
impl LlmClient for AcknowledgingModel {
    fn project_replay_messages(
        &self,
        messages: &[Message],
    ) -> Result<Vec<Message>, meerkat_client::LlmError> {
        Ok(messages.to_vec())
    }

    fn stream<'a>(
        &'a self,
        request: &'a LlmRequest,
    ) -> Pin<Box<dyn futures::Stream<Item = Result<LlmEvent, meerkat_client::LlmError>> + Send + 'a>>
    {
        self.offered.lock().expect("offered").push(
            request
                .tools
                .iter()
                .map(|tool| tool.name.to_string())
                .collect(),
        );
        self.requests
            .lock()
            .expect("requests")
            .push(request.messages.clone());
        let usage = meerkat_core::TurnUsage::host_declared(
            Provider::Anthropic,
            &request.model,
            Default::default(),
        );
        let call = |id: &str, delivery_id: String| {
            vec![
                Ok(LlmEvent::ToolCallComplete {
                    id: id.into(),
                    name: "acknowledge_arrival".into(),
                    args: json!({ "delivery_id": delivery_id }),
                    meta: None,
                }),
                Ok(LlmEvent::UsageUpdate {
                    usage: usage.clone(),
                }),
                Ok(LlmEvent::Done {
                    outcome: LlmDoneOutcome::success(meerkat_core::StopReason::ToolUse),
                }),
            ]
        };
        let text = |text: &str| {
            vec![
                Ok(LlmEvent::TextDelta {
                    delta: text.into(),
                    meta: None,
                }),
                Ok(LlmEvent::UsageUpdate {
                    usage: usage.clone(),
                }),
                Ok(LlmEvent::Done {
                    outcome: LlmDoneOutcome::success(meerkat_core::StopReason::EndTurn),
                }),
            ]
        };
        let messages = &request.messages;
        let events = match shown_delivery_id(messages) {
            _ if feedback_in(messages, AGAIN).is_some() => text("acknowledged"),
            Some(shown) if feedback_in(messages, FIRST).is_some() => call(AGAIN, shown),
            Some(shown) => call(FIRST, shown),
            None => text("no arrival was shown"),
        };
        Box::pin(stream::iter(events))
    }

    fn provider(&self) -> Provider {
        Provider::Anthropic
    }

    async fn health_check(&self) -> Result<(), meerkat_client::LlmError> {
        Ok(())
    }
}

/// The ordinary factory build with only the model client overridden: the
/// tools are the ones the factory composes.
struct FactoryToolsBuilder {
    factory: AgentFactory,
    client: Arc<AcknowledgingModel>,
}

#[async_trait]
impl SessionAgentBuilder for FactoryToolsBuilder {
    type Agent = FactoryAgent;

    fn session_comms_identity_root(&self) -> meerkat_core::SessionCommsIdentityRoot {
        self.factory.session_comms_identity_root()
    }

    async fn build_agent(
        &self,
        request: &CreateSessionRequest,
        event_tx: mpsc::Sender<AgentEvent>,
    ) -> Result<FactoryAgent, SessionError> {
        let mut config = AgentBuildConfig::from_create_session_request(request, event_tx);
        config.llm_client_override = Some(self.client.clone());
        let session_context = match request
            .build
            .as_ref()
            .map(|build| &build.runtime_build_mode)
        {
            Some(meerkat_core::RuntimeBuildMode::SessionOwned(bindings)) => {
                Some(Arc::clone(bindings.session_context()))
            }
            _ => None,
        };
        let factory = self.factory.clone();
        let agent = meerkat_runtime::stack_relief::relieve_caller_stack(move || async move {
            factory.build_agent(config, &Config::default()).await
        })
        .await
        .map_err(|error| SessionError::Agent(AgentError::InternalError(error.to_string())))?;
        Ok(FactoryAgent {
            agent,
            session_context,
            pending_head_canonical_boundary: None,
            acknowledged_head_canonical_boundary: None,
        })
    }
}

/// A message from a canonical peer whose envelope carried `envelope`, as the
/// comms bridge admits one: the envelope id is the input's correlation id,
/// and the input's own id is another.
fn peer_message(envelope: uuid::Uuid) -> Input {
    let sender = meerkat_core::comms::PeerId::new().to_string();
    Input::Peer(PeerInput {
        directed_interaction_id: None,
        objective_id: None,
        system_prompts: Vec::new(),
        injected_context: Vec::new(),
        sender_taint: None,
        header: InputHeader {
            ingress_context: None,
            retained_resume: None,
            authority_association: None,
            id: meerkat_core::lifecycle::InputId::new(),
            timestamp: chrono::Utc::now(),
            source: InputOrigin::Peer {
                peer_id: sender,
                display_identity: Some("analyst".into()),
                runtime_id: None,
            },
            durability: InputDurability::Durable,
            visibility: InputVisibility::default(),
            idempotency_key: None,
            supersession_key: None,
            correlation_id: Some(CorrelationId::from_uuid(envelope)),
            requester: None,
        },
        convention: Some(PeerConvention::Message),
        content: "the nightly review is ready".into(),
        payload: None,
        handling_mode: None,
        in_reply_to: None,
    })
}

/// One turn of a session of an ungoverned runtime-backed service that a
/// peer's message starts: the session is materialized as a surface does it,
/// with `build` as its build options, its tools are the factory's own, and
/// the model acknowledges the arrival its notice shows. Answers the model
/// (what it was offered, shown and told) and the envelope id the peer sent
/// the message under.
async fn arrival_turn(
    build: Option<meerkat_core::service::SessionBuildOptions>,
) -> (Arc<AcknowledgingModel>, uuid::Uuid) {
    let root = TempDir::new().expect("temp");
    let sessions: Arc<dyn meerkat_store::SessionStore> = Arc::new(MemoryStore::new());
    let runtime_store: Arc<dyn RuntimeStore> = Arc::new(InMemoryRuntimeStore::new());
    let blobs: Arc<dyn meerkat_core::BlobStore> = Arc::new(MemoryBlobStore::new());
    let machine = Arc::new(
        MeerkatMachine::persistent(runtime_store.clone(), blobs.clone())
            .expect("canonical machine"),
    );
    let client = Arc::new(AcknowledgingModel::default());
    let comms = Arc::new(
        meerkat_comms::CommsRuntime::inproc_only(&format!("acknowledging-{}", SessionId::new()))
            .expect("an in-process comms runtime"),
    );
    let builder = FactoryToolsBuilder {
        factory: AgentFactory::new(root.path().join("sessions"))
            .session_store(sessions.clone())
            .builtins(false)
            .with_comms_runtime(comms),
        client: client.clone(),
    };
    let service = Arc::new(
        PersistentSessionService::new(builder, 4, sessions, runtime_store, blobs)
            .with_canonical_runtime_adapter(machine.clone()),
    );
    let request = CreateSessionRequest {
        model: "claude-sonnet-4-5".into(),
        prompt: "unused".into(),
        injected_context: Vec::new(),
        system_prompt: meerkat_core::SystemPromptOverride::Inherit,
        max_tokens: None,
        event_tx: None,
        initial_turn: InitialTurnPolicy::Defer,
        deferred_prompt_policy: DeferredPromptPolicy::Discard,
        build,
        labels: None,
    };
    let created = Box::pin(crate::surface::materialize_session(
        &service,
        &machine,
        meerkat_core::Session::new(),
        request,
        {
            let service = service.clone();
            let machine = machine.clone();
            move |id| crate::surface::default_persistent_executor(service, machine, id)
        },
    ))
    .await
    .expect("materialize the session and its executor");
    let id = created.session_id;

    // A peer's message arrives. Its envelope id is not its input id.
    let envelope = uuid::Uuid::new_v4();
    let message = peer_message(envelope);
    assert_ne!(
        message.id().0,
        envelope,
        "the arrival's input id is not the id its sender's envelope carried"
    );
    let (accepted, completion) = machine
        .accept_input_with_completion(&id, message)
        .await
        .expect("the runtime admits the peer's message");
    assert!(
        accepted.is_accepted(),
        "the peer's message is admitted: {accepted:?}"
    );
    let outcome = tokio::time::timeout(DEADLINE, completion.expect("a completion").wait())
        .await
        .expect("the arrival's run ends");
    assert!(outcome.is_ok(), "the arrival's run completes: {outcome:?}");
    (client, envelope)
}

/// The agent-side comms tools, by name.
const COMMS_TOOLS: [&str; 6] = [
    "send_message",
    "reply_to_peer",
    "send_request",
    "send_response",
    "peers",
    "acknowledge_arrival",
];

/// The five comms tools of the release before `acknowledge_arrival`: what a
/// deny list written for that release names.
const RELEASED_FIVE: [&str; 5] = [
    "send_message",
    "reply_to_peer",
    "send_request",
    "send_response",
    "peers",
];

/// Build options of a member whose configuration denies `denied` by name, as
/// a mob profile's `tools.deny` does.
fn denying(denied: &[&str]) -> meerkat_core::service::SessionBuildOptions {
    meerkat_core::service::SessionBuildOptions {
        declared_tool_restriction: Some(meerkat_core::ops::DeclaredToolRestriction {
            declared_by: "the member's profile".to_string(),
            enabled_families: vec!["comms".to_string()],
            read_only: false,
            deny: denied.iter().copied().collect(),
            vocabulary: std::collections::BTreeMap::new(),
            deferred_mcp_servers: std::collections::BTreeSet::new(),
        }),
        ..Default::default()
    }
}

/// The comms tools among the tools the model was offered in its first
/// request, in the order of [`COMMS_TOOLS`].
fn offered_comms_tools(client: &AcknowledgingModel) -> Vec<&'static str> {
    let offered = client.offered();
    COMMS_TOOLS
        .into_iter()
        .filter(|name| offered[0].iter().any(|offered| offered == name))
        .collect()
}

/// An ungoverned session takes a peer's message, reads its id from the
/// notice, and acknowledges it with the tool the factory attached: the first
/// call answers `arrival_acknowledged` with the recorded time, and a second
/// call in the same turn answers `arrival_already_acknowledged` with that
/// same time, so the first call's record stands on the session's machine.
#[tokio::test]
async fn an_ungoverned_session_acknowledges_a_peer_arrival_by_the_id_its_notice_shows() {
    let (client, envelope) = arrival_turn(None).await;

    // The session was offered the tool, and was shown the envelope's id.
    let offered = client.offered();
    assert!(
        offered[0].iter().any(|name| name == "acknowledge_arrival"),
        "the session is offered the tool: {:?}",
        offered[0]
    );
    let requests = client.requests();
    assert_eq!(
        shown_delivery_id(&requests[0]),
        Some(envelope.to_string()),
        "the notice shows the arrival under its sender's envelope id"
    );

    // The first call records the acknowledgement.
    let first = client.feedback(FIRST);
    println!(
        "what the agent reads for an ungoverned acknowledge_arrival: {}",
        first.text_content()
    );
    assert!(!first.is_error, "{}", first.text_content());
    let first: serde_json::Value =
        serde_json::from_str(&first.text_content()).expect("the first answer is JSON");
    assert_eq!(first["kind"], "arrival_acknowledged", "{first}");
    assert_eq!(first["delivery_id"], envelope.to_string(), "{first}");
    assert!(first["acknowledged_at"].is_string(), "{first}");

    // The second call in the same turn finds that record.
    let again = client.feedback(AGAIN);
    println!(
        "what the agent reads for the same acknowledgement again: {}",
        again.text_content()
    );
    assert!(!again.is_error, "{}", again.text_content());
    let again: serde_json::Value =
        serde_json::from_str(&again.text_content()).expect("the second answer is JSON");
    assert_eq!(again["kind"], "arrival_already_acknowledged", "{again}");
    assert_eq!(
        again["acknowledged_at"], first["acknowledged_at"],
        "the second call reads the first call's record: {again}"
    );
    assert_eq!(
        requests.len(),
        3,
        "the turn asked the model three times: two calls and its answer"
    );
}

/// A deny list names single tools. A member whose configuration denies the
/// five comms tools of the earlier release by name, as a configuration
/// written for that release does, is offered none of those five and is still
/// offered `acknowledge_arrival` where its host attached the session's
/// acknowledgement authority: the list does not name it. The tool then works
/// as it does for any member: it records the acknowledgement in the member's
/// own session and sends nothing.
#[tokio::test]
async fn a_member_denied_the_five_released_comms_tools_is_still_offered_the_acknowledgement() {
    let (client, envelope) = arrival_turn(Some(denying(&RELEASED_FIVE))).await;

    assert_eq!(
        offered_comms_tools(&client),
        ["acknowledge_arrival"],
        "of the comms tools the member is offered exactly the one its deny list does not name"
    );
    let first = client.feedback(FIRST);
    println!(
        "what a member denied the five released comms tools reads for acknowledge_arrival: {}",
        first.text_content()
    );
    assert!(!first.is_error, "{}", first.text_content());
    let first: serde_json::Value =
        serde_json::from_str(&first.text_content()).expect("the answer is JSON");
    assert_eq!(first["kind"], "arrival_acknowledged", "{first}");
    assert_eq!(first["delivery_id"], envelope.to_string(), "{first}");
}

/// The contrast: a deny list that names `acknowledge_arrival` too denies it
/// like any other tool. The member is offered no comms tool, and a call of
/// the tool is refused before the session's authority is asked: nothing is
/// acknowledged.
#[tokio::test]
async fn a_deny_list_that_names_the_acknowledgement_denies_it() {
    let (client, _envelope) = arrival_turn(Some(denying(&COMMS_TOOLS))).await;

    assert_eq!(
        offered_comms_tools(&client),
        [""; 0],
        "a member whose deny list names every comms tool is offered none"
    );
    let refused = client.feedback(FIRST);
    println!(
        "what a member whose deny list names acknowledge_arrival reads for it: {}",
        refused.text_content()
    );
    assert!(refused.is_error, "{}", refused.text_content());
    assert!(
        refused
            .text_content()
            .contains(r#""error":"access_denied""#)
            && !refused.text_content().contains("arrival_acknowledged"),
        "the call is refused as denied and nothing is acknowledged: {}",
        refused.text_content()
    );
}
