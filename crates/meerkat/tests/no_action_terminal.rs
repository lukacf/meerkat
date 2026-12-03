//! An agent that was woken and rightly does nothing ends its turn with a
//! typed no-action terminal.
//!
//! The session is runtime-backed and built by the real factory with the
//! builtin tools on and no test dispatcher, so the tool the scripted model
//! calls is the one the product composes. Everything is read through
//! serialized public forms: the completion's run result, the run's terminal
//! event on the session's stream, the input's public status and the
//! transcript.

#![cfg(all(
    feature = "anthropic",
    feature = "memory-store",
    not(target_arch = "wasm32")
))]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use async_trait::async_trait;
use futures::StreamExt;
use meerkat::{AgentFactory, FactoryAgentBuilder};
use meerkat_core::connection::AuthCredentialIdentity;
use meerkat_core::service::{
    CreateSessionRequest, DeferredPromptPolicy, InitialTurnPolicy, SessionHistoryQuery,
    SessionServiceHistoryExt,
};
use meerkat_core::{
    Config, ControllerModelSelection, Message, Provider, SessionId, SessionLlmIdentity, StopReason,
};
use meerkat_llm_core::{
    LlmClient, LlmDoneOutcome, LlmError, LlmEvent, LlmRequest, LlmStream, PreparedLlmRequest,
};
use meerkat_runtime::SessionServiceRuntimeExt;
use meerkat_runtime::completion::CompletionOutcome;
use meerkat_runtime::input::{Input, InputOrigin, PromptInput};
use meerkat_runtime::meerkat_machine::MeerkatMachine;
use meerkat_session::EphemeralSessionService;
use serde_json::{Value, json};

const MODEL: &str = "claude-sonnet-4-5";
const ENDPOINT: &str = "https://no-action-terminal.invalid/messages";
/// The builtin an agent calls to end its turn without acting.
const NO_ACTION_TOOL: &str = "no_action";
const WAKE: &str = "A nightly check woke you. Nothing has changed since the last one.";
const ASK: &str = "What is the state of the build?";
const FALLBACK: &str = "fallback";
const PROSE: &str = "Nothing has changed, so there is nothing for me to do.";
const CREDENTIAL_PUBLICATION_WAIT: Duration = Duration::from_secs(30);
const TURN_DEADLINE: Duration = Duration::from_mins(1);

fn identity() -> SessionLlmIdentity {
    SessionLlmIdentity {
        model: MODEL.into(),
        provider: Provider::Anthropic,
        self_hosted_server_id: None,
        provider_params: None,
        auth_binding: None,
    }
}

fn credential() -> AuthCredentialIdentity {
    serde_json::from_value(json!({"realm":"no-action-terminal", "account":"scripted-controller"}))
        .expect("nonsecret identity of the scripted transport")
}

fn selection() -> ControllerModelSelection {
    ControllerModelSelection::new(
        identity(),
        credential(),
        "scripted-profile".into(),
        "scripted-transport".into(),
    )
}

fn done(reason: StopReason) -> Result<LlmEvent, LlmError> {
    Ok(LlmEvent::Done {
        outcome: LlmDoneOutcome::success(reason),
    })
}

/// One scripted answer of the model.
#[derive(Clone)]
enum Answer {
    /// One tool call and nothing else.
    Tool { name: &'static str, args: Value },
    /// Prose and nothing else.
    Text(&'static str),
    /// Prose and one tool call in the same reply.
    TextAndTool {
        text: &'static str,
        name: &'static str,
        args: Value,
    },
    /// Nothing at all: the reply ends without text and without a call.
    Nothing,
}

/// Answers in order; past the end it repeats the last answer. Counts the
/// requests it was asked.
struct ScriptedModel {
    answers: Vec<Answer>,
    requests: AtomicUsize,
}

impl ScriptedModel {
    fn new(answers: Vec<Answer>) -> Arc<Self> {
        Arc::new(Self {
            answers,
            requests: AtomicUsize::new(0),
        })
    }

    fn asked(&self) -> usize {
        self.requests.load(Ordering::Relaxed)
    }

    fn script(&self) -> LlmStream<'_> {
        let index = self.requests.fetch_add(1, Ordering::Relaxed);
        let answer = self
            .answers
            .get(index)
            .or_else(|| self.answers.last())
            .expect("the script holds an answer")
            .clone();
        match answer {
            Answer::Tool { name, args } => Box::pin(futures::stream::iter([
                Ok(LlmEvent::ToolCallComplete {
                    id: format!("call-{index}"),
                    name: name.into(),
                    args,
                    meta: None,
                }),
                done(StopReason::ToolUse),
            ])),
            Answer::Text(text) => Box::pin(futures::stream::iter([
                Ok(LlmEvent::TextDelta {
                    delta: text.into(),
                    meta: None,
                }),
                done(StopReason::EndTurn),
            ])),
            Answer::TextAndTool { text, name, args } => Box::pin(futures::stream::iter([
                Ok(LlmEvent::TextDelta {
                    delta: text.into(),
                    meta: None,
                }),
                Ok(LlmEvent::ToolCallComplete {
                    id: format!("call-{index}"),
                    name: name.into(),
                    args,
                    meta: None,
                }),
                done(StopReason::ToolUse),
            ])),
            Answer::Nothing => Box::pin(futures::stream::iter([done(StopReason::EndTurn)])),
        }
    }
}

#[async_trait]
impl LlmClient for ScriptedModel {
    fn plain_model_route(
        &self,
        logical_model: &str,
    ) -> Result<meerkat_llm_core::PlainModelRoute, meerkat_core::ControllerFactsUnavailable> {
        if logical_model != MODEL {
            return Err(meerkat_core::ControllerFactsUnavailable);
        }
        meerkat_llm_core::PlainModelRoute::new(ENDPOINT, MODEL)
    }

    fn controller_model_selection(&self) -> Option<ControllerModelSelection> {
        Some(selection())
    }

    fn project_replay_messages(&self, messages: &[Message]) -> Result<Vec<Message>, LlmError> {
        Ok(messages.to_vec())
    }

    fn stream<'a>(&'a self, _: &'a LlmRequest) -> LlmStream<'a> {
        self.script()
    }

    fn stream_prepared<'a>(&'a self, _: &'a PreparedLlmRequest) -> LlmStream<'a> {
        self.script()
    }

    fn provider(&self) -> Provider {
        Provider::Anthropic
    }

    async fn health_check(&self) -> Result<(), LlmError> {
        Ok(())
    }
}

/// A wake as a host delivers one: a prompt of the `System` origin, the
/// origin a schedule's and a host's wake delivery stamp on theirs. It is not
/// an operator prompt, so the turn it starts is offered `no_action`.
fn wake_prompt() -> PromptInput {
    let mut wake = PromptInput::new(WAKE, None);
    wake.header.source = InputOrigin::System;
    wake
}

/// The factory a host uses for an agent with the builtin tools and no shell.
fn factory(root: &Path) -> AgentFactory {
    AgentFactory::new(root.join("sessions"))
        .session_store(Arc::new(meerkat_store::MemoryStore::new()))
        .runtime_root(root.join("runtime"))
        .project_root(root)
        .builtins(true)
        .shell(false)
}

struct Fixture {
    machine: Arc<MeerkatMachine>,
    service: Arc<EphemeralSessionService<FactoryAgentBuilder>>,
    session: SessionId,
    model: Arc<ScriptedModel>,
    root: tempfile::TempDir,
}

/// What one woken turn left behind, as a caller reads it.
struct Reading {
    /// The completion as its serialized public form.
    completion: Value,
    /// The run's terminal event on the session's stream, serialized.
    run_completed_event: Option<Value>,
    /// The input's public status, serialized.
    input_status: Value,
    /// The transcript rows of the session by kind, in order.
    transcript: Vec<&'static str>,
    /// How many requests the model was asked.
    model_requests: usize,
    /// What the session has on record for its last run, as the service
    /// answers it: `{"reason": word}`, or null when nothing is on record.
    recorded: Value,
}

impl Fixture {
    async fn new(answers: Vec<Answer>) -> Self {
        let root = tempfile::tempdir().expect("a directory for the session");
        let machine = Arc::new(MeerkatMachine::ephemeral());
        let model = ScriptedModel::new(answers);
        let mut config = Config::default();
        config.agent.max_turns = Some(4);
        let mut builder = FactoryAgentBuilder::new(factory(root.path()), config);
        builder.default_llm_client = Some(model.clone());
        let service = Arc::new(EphemeralSessionService::new(builder, 2));
        let created = meerkat::surface::materialize_ephemeral_runtime_session(
            &service,
            &machine,
            CreateSessionRequest {
                model: MODEL.into(),
                prompt: "".into(),
                injected_context: Vec::new(),
                system_prompt: meerkat_core::config::SystemPromptOverride::Inherit,
                max_tokens: None,
                event_tx: None,
                initial_turn: InitialTurnPolicy::Defer,
                deferred_prompt_policy: DeferredPromptPolicy::Discard,
                build: None,
                labels: None,
            },
            false,
        )
        .await
        .expect("the session is created");
        let session = created.session_id;
        let actor = service
            .live_session_actor_witness(&session)
            .await
            .expect("the session's actor");
        let pin = service
            .pin_controller_client_for_actor(&actor)
            .await
            .expect("the controller's client");
        let owner = machine.generated_auth_lease_handle();
        meerkat_core::publish_token_lifecycle_acquired_for_identity_within(
            &owner,
            pin.selection().credential(),
            &meerkat_core::auth::PersistedTokens::api_key("synthetic-no-action-credential"),
            tokio::time::Instant::now() + CREDENTIAL_PUBLICATION_WAIT,
        )
        .await
        .expect("the scripted transport's credential is published");
        Self {
            machine,
            service,
            session,
            model,
            root,
        }
    }

    /// Admit one wake as a prompt, wait for its turn to end and read what it
    /// left.
    async fn woken_turn(&self) -> Reading {
        self.turn_of(wake_prompt()).await
    }

    /// Admit one prompt a caller sent (an operator prompt), wait for its
    /// turn to end and read what it left.
    async fn asked_turn(&self) -> Reading {
        self.turn_of(PromptInput::new(ASK, None)).await
    }

    /// Admit `prompt`, wait for its turn to end and read what it left.
    async fn turn_of(&self, prompt: PromptInput) -> Reading {
        let mut events = self
            .service
            .subscribe_session_events(&self.session)
            .await
            .expect("the session's event stream");
        let input = Input::Prompt(prompt);
        let input_id = input.id().clone();
        let (accepted, completion) = self
            .machine
            .accept_input_with_completion(&self.session, input)
            .await
            .expect("the wake is admitted");
        assert!(accepted.is_accepted(), "the wake is accepted");
        let outcome: CompletionOutcome = completion
            .expect("a completion handle")
            .wait()
            .await
            .expect("the turn ends");
        let completion = serde_json::to_value(&outcome).expect("the completion serializes");

        let mut run_completed_event = None;
        while let Ok(Some(envelope)) =
            tokio::time::timeout(Duration::from_secs(2), events.next()).await
        {
            let event = serde_json::to_value(&envelope.payload).expect("the event serializes");
            if event["type"] == "run_completed" {
                run_completed_event = Some(event);
                break;
            }
            if event["type"] == "run_failed" {
                break;
            }
        }

        let stored = self
            .machine
            .input_state(&self.session, &input_id)
            .await
            .expect("the runtime reads the input's state")
            .expect("the session holds the input");
        let input_status = serde_json::to_value(
            meerkat::surface::wire_input_state(stored).expect("the public form of the state"),
        )
        .expect("the status serializes");

        let history = self
            .service
            .read_history(
                &self.session,
                SessionHistoryQuery {
                    offset: 0,
                    limit: None,
                },
            )
            .await
            .expect("the transcript is read");
        let transcript = history
            .messages
            .iter()
            .filter_map(|message| match message {
                Message::User(_) => Some("user"),
                Message::BlockAssistant(_) => Some("assistant"),
                Message::ToolResults { .. } => Some("tool_results"),
                Message::System(_) | Message::SystemNotice(_) => None,
            })
            .collect();

        Reading {
            completion,
            run_completed_event,
            input_status,
            transcript,
            model_requests: self.model.asked(),
            recorded: self.recorded().await,
        }
    }

    /// What the session's service answers for the session's record:
    /// `{"reason": word}`, or null when nothing is on record.
    async fn recorded(&self) -> Value {
        meerkat_core::service::SessionService::read_no_action_record(
            self.service.as_ref(),
            &self.session,
        )
        .await
        .expect("the service reads the session's record")
        .map_or(
            Value::Null,
            |record| json!({ "reason": record.declaration.reason.as_str() }),
        )
    }

    async fn close(self) {
        self.machine
            .retire_runtime(&self.session)
            .await
            .expect("the runtime retires");
        self.service
            .try_shutdown()
            .await
            .expect("the service shuts down");
    }
}

impl Fixture {
    /// Admit one tracked flow step, as the host that runs a member's loop
    /// admits a directed step, wait for its turn to end and collect the
    /// interaction terminals the session publishes for it, as its sender
    /// reads them. Returns the completion, serialized, and every
    /// `interaction_complete` and `interaction_failed` event of the step.
    async fn tracked_step_turn(&self) -> (Value, Vec<Value>, Value) {
        let mut events = self
            .service
            .subscribe_session_events(&self.session)
            .await
            .expect("the session's event stream");
        let interaction = uuid::Uuid::new_v4().to_string();
        let input = meerkat_runtime::mob_adapter::create_tracked_flow_step_input(
            "nightly-check",
            meerkat_core::types::ContentInput::Text(WAKE.to_string()),
            "nightly",
            None,
            &interaction,
        )
        .expect("a tracked step input");
        let input_id = input.id().clone();
        let (accepted, completion) = self
            .machine
            .accept_input_with_completion(&self.session, input)
            .await
            .expect("the step is admitted");
        assert!(accepted.is_accepted(), "the step is accepted");
        let waited = tokio::time::timeout(
            Duration::from_secs(20),
            completion.expect("a completion handle").wait(),
        )
        .await;
        let outcome: CompletionOutcome = match waited {
            Ok(outcome) => outcome.expect("the turn ends"),
            Err(_) => {
                let stored = self
                    .machine
                    .input_state(&self.session, &input_id)
                    .await
                    .expect("the runtime reads the input's state")
                    .expect("the session holds the input");
                let status = serde_json::to_value(
                    meerkat::surface::wire_input_state(stored)
                        .expect("the public form of the state"),
                )
                .expect("the status serializes");
                panic!(
                    "the step's turn did not end; the model was asked {} time(s); the input's \
                     status: {status}",
                    self.model.asked(),
                );
            }
        };
        let completion = serde_json::to_value(&outcome).expect("the completion serializes");

        // The step's terminal is published after the run's own terminal.
        // Read until it arrives, then whatever else is already there: a
        // second publication would follow at once.
        let mut terminals = Vec::new();
        let mut wait = Duration::from_secs(10);
        while let Ok(Some(envelope)) = tokio::time::timeout(wait, events.next()).await {
            let event = serde_json::to_value(&envelope.payload).expect("the event serializes");
            if (event["type"] == "interaction_complete" || event["type"] == "interaction_failed")
                && event["interaction_id"] == json!(interaction)
            {
                terminals.push(event);
                wait = Duration::from_secs(1);
            }
        }
        (completion, terminals, self.recorded().await)
    }
}

fn declares(reason: &'static str) -> Answer {
    Answer::Tool {
        name: NO_ACTION_TOOL,
        args: json!({ "reason": reason }),
    }
}

/// The agent's only answer is the declaration. The turn ends there: the
/// model is not asked again, the run completes, and the session's record,
/// read through its service, carries the declared reason as typed data.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_declared_no_action_ends_the_turn_with_its_typed_reason() {
    tokio::time::timeout(TURN_DEADLINE, async {
        let fixture = Fixture::new(vec![declares("nothing_to_do"), Answer::Text(FALLBACK)]).await;
        let reading = fixture.woken_turn().await;

        assert_eq!(
            (reading.recorded["reason"].clone(), reading.model_requests),
            (json!("nothing_to_do"), 1),
            "the session has no declaration on record: {}; the model was asked {} time(s); \
             the completion reads {}",
            reading.recorded,
            reading.model_requests,
            reading.completion["completion_type"],
        );
        assert_eq!(
            reading.completion["completion_type"],
            json!("completed"),
            "a declared no-action is a completion, not a failure"
        );
        let event = reading
            .run_completed_event
            .expect("the session's stream holds the run's terminal event");
        assert!(
            event.get("no_action").is_none() && reading.completion.get("no_action").is_none(),
            "the run's result and terminal event are those of any completed run: {event}"
        );
        assert_eq!(
            (
                reading.input_status["current_state"].clone(),
                reading.input_status["terminal_outcome"].clone()
            ),
            (json!("consumed"), json!("completed")),
            "the wake was consumed by a completed run"
        );
        assert_eq!(
            reading.transcript,
            ["user", "assistant", "tool_results"],
            "the transcript ends with the declaration and its result"
        );
        fixture.close().await;
    })
    .await
    .expect("the turn ends in time");
}

/// A prompt a caller sent is answered: an agent that declares no action in
/// its turn is refused, typed, and asked again, so the run's text is the
/// agent's prose and the session keeps no record. The same agent's next
/// turn, which a wake starts, ends by the same declaration.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_callers_prompt_does_not_end_by_a_declaration_and_a_wake_still_may() {
    tokio::time::timeout(TURN_DEADLINE, async {
        let fixture = Fixture::new(vec![
            declares("nothing_to_do"),
            Answer::Text(PROSE),
            declares("nothing_to_do"),
            Answer::Text(FALLBACK),
        ])
        .await;
        let asked = fixture.asked_turn().await;

        assert_eq!(
            (
                asked.completion["completion_type"].clone(),
                asked.completion["text"].clone(),
                asked.model_requests
            ),
            (json!("completed"), json!(PROSE), 2),
            "the caller is answered in prose after one refused declaration: {}",
            asked.completion,
        );
        assert!(
            asked.recorded.is_null(),
            "a refused declaration leaves nothing on record: {}",
            asked.recorded
        );
        assert_eq!(
            asked.transcript,
            ["user", "assistant", "tool_results", "assistant"],
            "the declaration, its refusal and the answer"
        );

        let woken = fixture.woken_turn().await;
        assert_eq!(
            (woken.recorded["reason"].clone(), woken.model_requests),
            (json!("nothing_to_do"), 3),
            "the woken turn ends by its declaration: {}",
            woken.completion,
        );
        fixture.close().await;
    })
    .await
    .expect("the turns end in time");
}

/// Control: an agent that answers in prose completes as before, and neither
/// its run result nor its terminal event says it declared anything.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_turn_that_answers_in_prose_declares_nothing() {
    tokio::time::timeout(TURN_DEADLINE, async {
        let fixture = Fixture::new(vec![Answer::Text(PROSE)]).await;
        let reading = fixture.woken_turn().await;

        assert_eq!(reading.completion["completion_type"], json!("completed"));
        assert_eq!(reading.completion["text"], json!(PROSE));
        assert!(
            reading.recorded.is_null(),
            "a prose answer declares nothing: {}",
            reading.completion
        );
        let event = reading
            .run_completed_event
            .expect("the session's stream holds the run's terminal event");
        assert!(
            event.get("no_action").is_none(),
            "the terminal event of a prose answer declares nothing: {event}"
        );
        assert_eq!(reading.model_requests, 1);
        assert_eq!(reading.transcript, ["user", "assistant"]);
        fixture.close().await;
    })
    .await
    .expect("the turn ends in time");
}

/// Every reason of the closed set is carried as the agent declared it, and
/// what the declaring reply said is the run's text.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn every_closed_reason_is_carried_as_declared() {
    tokio::time::timeout(TURN_DEADLINE, async {
        for reason in [
            "nothing_to_do",
            "already_done",
            "not_addressed_to_me",
            "waiting_on_another",
            "superseded",
        ] {
            let fixture = Fixture::new(vec![
                Answer::TextAndTool {
                    text: PROSE,
                    name: NO_ACTION_TOOL,
                    args: json!({ "reason": reason }),
                },
                Answer::Text(FALLBACK),
            ])
            .await;
            let reading = fixture.woken_turn().await;
            assert_eq!(
                reading.recorded,
                json!({ "reason": reason }),
                "the declared reason {reason} is on the run result: {}",
                reading.completion
            );
            assert_eq!(
                reading.completion["text"],
                json!(PROSE),
                "the run's text is what the declaring reply said"
            );
            assert_eq!(reading.completion["tool_calls"], json!(1));
            assert_eq!(reading.model_requests, 1, "the model is not asked again");
            fixture.close().await;
        }
    })
    .await
    .expect("the turns end in time");
}

/// The reason is what the agent declared, not a finding that nothing
/// happened. A turn that wrote a file and then declared no action carries
/// the declaration, the file stays written, and the run's tool-call count
/// says what else ran.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_declaration_after_a_tool_that_wrote_is_recorded_as_declared() {
    tokio::time::timeout(TURN_DEADLINE, async {
        let fixture = Fixture::new(vec![
            Answer::Tool {
                name: "apply_patch",
                args: json!({
                    "patch": "*** Begin Patch\n*** Add File: note.txt\n+written before the declaration\n*** End Patch"
                }),
            },
            declares("already_done"),
            Answer::Text(FALLBACK),
        ])
        .await;
        let reading = fixture.woken_turn().await;

        assert_eq!(
            reading.recorded,
            json!({ "reason": "already_done" }),
            "the declaration stands after another tool call: {}",
            reading.completion
        );
        assert_eq!(
            std::fs::read_to_string(fixture.root.path().join("note.txt"))
                .expect("the earlier tool call wrote its file"),
            "written before the declaration\n",
            "the declaration undoes nothing"
        );
        assert_eq!(
            reading.completion["tool_calls"],
            json!(2),
            "the run's tool-call count says what else ran"
        );
        assert_eq!(reading.model_requests, 2, "one request per round, none after");
        assert_eq!(
            reading.transcript,
            ["user", "assistant", "tool_results", "assistant", "tool_results"]
        );
        fixture.close().await;
    })
    .await
    .expect("the turn ends in time");
}

/// A word outside the closed set declares nothing: the call is answered
/// with an error, the turn goes on, and the run completes as an ordinary
/// completion.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_reason_outside_the_closed_set_declares_nothing_and_the_turn_goes_on() {
    tokio::time::timeout(TURN_DEADLINE, async {
        let fixture = Fixture::new(vec![
            Answer::Tool {
                name: NO_ACTION_TOOL,
                args: json!({ "reason": "did_nothing" }),
            },
            Answer::Text(FALLBACK),
        ])
        .await;
        let reading = fixture.woken_turn().await;

        assert_eq!(reading.completion["completion_type"], json!("completed"));
        assert!(
            reading.recorded.is_null(),
            "an unknown word declares nothing: {}",
            reading.completion
        );
        assert_eq!(reading.completion["text"], json!(FALLBACK));
        assert_eq!(
            reading.model_requests, 2,
            "the turn went on after the refusal"
        );
        assert_eq!(
            reading.transcript,
            ["user", "assistant", "tool_results", "assistant"]
        );
        fixture.close().await;
    })
    .await
    .expect("the turn ends in time");
}

/// Control: a reply with no text and no call is still a failed turn, not a
/// silent way to do nothing.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_turn_that_says_nothing_still_fails() {
    tokio::time::timeout(TURN_DEADLINE, async {
        let fixture = Fixture::new(vec![Answer::Nothing]).await;
        let reading = fixture.woken_turn().await;

        assert_ne!(
            reading.completion["completion_type"],
            json!("completed"),
            "an empty reply does not complete the turn: {}",
            reading.completion
        );
        assert!(reading.recorded.is_null());
        assert!(reading.run_completed_event.is_none());
        fixture.close().await;
    })
    .await
    .expect("the turn ends in time");
}

/// A turn that a tracked step started declares no action: the step's
/// interaction terminal is published once, it is the completion of any
/// step, and the session's record carries the declared reason.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_tracked_step_that_declares_publishes_one_completion_its_sender_reads() {
    tokio::time::timeout(TURN_DEADLINE, async {
        let fixture = Fixture::new(vec![
            declares("not_addressed_to_me"),
            Answer::Text(FALLBACK),
        ])
        .await;
        let (completion, terminals, recorded) = fixture.tracked_step_turn().await;

        assert_eq!(completion["completion_type"], json!("completed"));
        assert_eq!(recorded["reason"], json!("not_addressed_to_me"));
        assert_eq!(
            terminals.len(),
            1,
            "the step's terminal is published once: {terminals:?}"
        );
        let terminal = &terminals[0];
        assert_eq!(
            terminal["type"],
            json!("interaction_complete"),
            "a declared step completes: {terminal}"
        );
        assert!(
            terminal.get("no_action").is_none(),
            "the step's terminal is the terminal of any completed step: {terminal}"
        );
        assert_eq!(fixture.model.asked(), 1, "the model is not asked again");
        fixture.close().await;
    })
    .await
    .expect("the turn ends in time");
}

/// The same with a declaring reply that also says something: the terminal's
/// result is that text.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_tracked_step_that_declares_with_text_publishes_the_text_and_the_reason() {
    tokio::time::timeout(TURN_DEADLINE, async {
        let fixture = Fixture::new(vec![
            Answer::TextAndTool {
                text: PROSE,
                name: NO_ACTION_TOOL,
                args: json!({ "reason": "already_done" }),
            },
            Answer::Text(FALLBACK),
        ])
        .await;
        let (completion, terminals, recorded) = fixture.tracked_step_turn().await;

        assert_eq!(completion["completion_type"], json!("completed"));
        assert_eq!(
            terminals.len(),
            1,
            "the step's terminal is published once: {terminals:?}"
        );
        let terminal = &terminals[0];
        assert_eq!(terminal["type"], json!("interaction_complete"));
        assert_eq!(terminal["result"], json!(PROSE));
        assert_eq!(recorded["reason"], json!("already_done"));
        fixture.close().await;
    })
    .await
    .expect("the turn ends in time");
}

/// Control: a tracked step whose turn answers in prose publishes one
/// completion and leaves nothing on record.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_tracked_step_that_answers_in_prose_publishes_one_completion_without_the_member() {
    tokio::time::timeout(TURN_DEADLINE, async {
        let fixture = Fixture::new(vec![Answer::Text(PROSE)]).await;
        let (completion, terminals, recorded) = fixture.tracked_step_turn().await;

        assert_eq!(completion["completion_type"], json!("completed"));
        assert_eq!(
            terminals.len(),
            1,
            "the step's terminal is published once: {terminals:?}"
        );
        let terminal = &terminals[0];
        assert_eq!(terminal["type"], json!("interaction_complete"));
        assert_eq!(terminal["result"], json!(PROSE));
        assert!(
            recorded.is_null(),
            "a turn that declared nothing leaves nothing on record: {recorded}"
        );
        fixture.close().await;
    })
    .await
    .expect("the turn ends in time");
}
