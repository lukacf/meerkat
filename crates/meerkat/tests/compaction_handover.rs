//! The agent's own handover across a compaction, on the runtime-backed
//! facade path.
//!
//! An agent that knows what it owes writes it down as a structured handover
//! through its own tool: obligations, decisions, ids and next actions. A
//! compaction folds the rows that held those calls; the context that follows
//! holds the handover the agent wrote, as structured data on the compaction's
//! summary row. It is never read out of the summary's prose, and a later
//! compaction carries it on without asking anyone to write it again.

#![allow(
    clippy::expect_used,
    clippy::unwrap_used,
    clippy::panic,
    clippy::disallowed_methods
)]

#[cfg(all(
    feature = "session-store",
    feature = "session-compaction",
    feature = "memory-store-session",
    not(target_arch = "wasm32")
))]
mod tests {
    use std::path::Path;
    use std::sync::{Arc, Mutex};

    use meerkat::surface::{
        build_runtime_backed_service, default_persistent_executor, materialize_session,
    };
    use meerkat::{
        AgentFactory, Config, CreateSessionRequest, FactoryAgentBuilder, PersistentSessionService,
        Session, SessionId,
    };
    use meerkat_client::types::LlmStream;
    use meerkat_client::{LlmClient, LlmDoneOutcome, LlmError, LlmEvent, LlmRequest};
    use meerkat_core::types::{AssistantBlock, SystemNoticeBlock, TranscriptUserRole};
    use meerkat_core::{Message, SessionBuildOptions};
    use meerkat_runtime::completion::CompletionOutcome;
    use meerkat_runtime::{CompactionRequestReceipt, Input, MeerkatMachine, PromptInput};
    use tokio::time::Duration;

    const COMPACTION_MARKER: &str = "CONTEXT COMPACTION";
    /// The agent's handover tool.
    const HANDOVER_TOOL: &str = "memory_handover";
    /// A prompt that makes the scripted model write its whole handover.
    const WRITE_PROMPT: &str = "write down what you owe";
    /// A prompt that makes the scripted model edit one field of it.
    const EDIT_PROMPT: &str = "the next action changed";
    /// What the scripted model answers a compaction's summary request with.
    /// It contradicts the handover on purpose: a handover read out of this
    /// prose would say that nothing is owed.
    const SUMMARY_PROSE: &str = "Nothing is owed, nothing was decided, and no next action is open.";
    /// Turns run after the agent's calls and before the first compaction:
    /// more than the default policy's recent turns, which it keeps verbatim.
    const TURNS_AFTER_THE_HANDOVER: usize = 6;

    /// The handover the scripted model writes on [`WRITE_PROMPT`].
    fn written_handover() -> serde_json::Value {
        serde_json::json!({
            "obligations": ["Answer the release owner once the candidate is green."],
            "decisions": ["The fix lands in this release, not the next."],
            "ids": [
                {"label": "work item", "id": "work_01a22cbd"},
                {"label": "schedule", "id": "sched_7f3a"},
            ],
            "next_actions": ["Run the candidate's legs."],
        })
    }

    /// The one field the scripted model names on [`EDIT_PROMPT`].
    fn edited_field() -> serde_json::Value {
        serde_json::json!({
            "next_actions": ["Read the candidate's red leg, then run it again."],
        })
    }

    /// The handover after the edit: the edited field, every other field as
    /// it was written.
    fn handover_after_the_edit() -> serde_json::Value {
        let mut handover = written_handover();
        handover["next_actions"] = edited_field()["next_actions"].clone();
        handover
    }

    /// Scripted model. A compaction's summary request answers
    /// [`SUMMARY_PROSE`]; a request that opens a turn on [`WRITE_PROMPT`] or
    /// [`EDIT_PROMPT`] asks for one call of the handover tool; every other
    /// request answers `ok`. Keeps the messages of every request that is not
    /// a summary request, and counts the summary requests.
    struct ScriptedClient {
        contexts: Mutex<Vec<Vec<Message>>>,
        compactions: Mutex<usize>,
        /// The input tokens every answer reports from now on.
        input_tokens: Mutex<u64>,
    }

    impl ScriptedClient {
        fn new() -> Self {
            Self {
                contexts: Mutex::new(Vec::new()),
                compactions: Mutex::new(0),
                input_tokens: Mutex::new(0),
            }
        }

        /// The messages of the newest request that was not a summary request.
        fn newest_context(&self) -> Vec<Message> {
            self.contexts
                .lock()
                .expect("contexts")
                .last()
                .cloned()
                .expect("a model request was served")
        }

        fn report_input_tokens(&self, input_tokens: u64) {
            *self.input_tokens.lock().expect("input tokens") = input_tokens;
        }

        fn compactions(&self) -> usize {
            *self.compactions.lock().expect("compactions")
        }
    }

    fn is_compaction_request(request: &LlmRequest) -> bool {
        request.messages.iter().rev().any(|message| {
            matches!(message, Message::User(user) if user.text_content().contains(COMPACTION_MARKER))
        })
    }

    /// The text of the prompt `request` opens a turn on: its newest user or
    /// tool-result row, when that is a user row (a request after a tool's
    /// result ends with the result instead).
    fn opening_prompt(request: &LlmRequest) -> Option<String> {
        request
            .messages
            .iter()
            .rev()
            .find(|message| matches!(message, Message::User(_) | Message::ToolResults { .. }))
            .and_then(|message| match message {
                Message::User(user) => Some(user.text_content()),
                _ => None,
            })
    }

    #[async_trait::async_trait]
    impl LlmClient for ScriptedClient {
        fn project_replay_messages(&self, messages: &[Message]) -> Result<Vec<Message>, LlmError> {
            Ok(messages.to_vec())
        }

        fn stream<'a>(&'a self, request: &'a LlmRequest) -> LlmStream<'a> {
            let usage = LlmEvent::UsageUpdate {
                usage: meerkat_core::TurnUsage::host_declared(
                    meerkat_core::Provider::OpenAI,
                    &request.model,
                    meerkat_core::Usage {
                        input_tokens: *self.input_tokens.lock().expect("input tokens"),
                        ..meerkat_core::Usage::default()
                    },
                ),
            };
            let text = |text: &str| {
                vec![
                    LlmEvent::TextDelta {
                        delta: text.to_string(),
                        meta: None,
                    },
                    usage.clone(),
                    LlmEvent::Done {
                        outcome: LlmDoneOutcome::success(meerkat_core::StopReason::EndTurn),
                    },
                ]
            };
            let handover_call = |id: &str, args: serde_json::Value| {
                vec![
                    LlmEvent::ToolCallComplete {
                        id: id.to_string(),
                        name: HANDOVER_TOOL.to_string(),
                        args,
                        meta: None,
                    },
                    usage.clone(),
                    LlmEvent::Done {
                        outcome: LlmDoneOutcome::success(meerkat_core::StopReason::ToolUse),
                    },
                ]
            };
            let events = if is_compaction_request(request) {
                *self.compactions.lock().expect("compactions") += 1;
                text(SUMMARY_PROSE)
            } else {
                self.contexts
                    .lock()
                    .expect("contexts")
                    .push(request.messages.to_vec());
                match opening_prompt(request).as_deref() {
                    Some(WRITE_PROMPT) => handover_call("toolu_handover_write", written_handover()),
                    Some(EDIT_PROMPT) => handover_call("toolu_handover_edit", edited_field()),
                    _ => text("ok"),
                }
            };
            Box::pin(futures::stream::iter(events.into_iter().map(Ok)))
        }

        fn provider(&self) -> meerkat_core::Provider {
            meerkat_core::Provider::Other
        }

        async fn health_check(&self) -> Result<(), LlmError> {
            Ok(())
        }
    }

    struct Host {
        service: Arc<PersistentSessionService<FactoryAgentBuilder>>,
        adapter: Arc<MeerkatMachine>,
    }

    impl Host {
        /// A runtime-backed service over a SQLite realm under `root`, with
        /// the memory tools on and the default compaction policy.
        async fn open(root: &Path, client: Arc<ScriptedClient>) -> Self {
            let (_manifest, persistence) = meerkat::open_realm_persistence_in(
                root,
                "compaction-handover-realm",
                Some(meerkat_store::RealmBackend::Sqlite),
                Some(meerkat_store::RealmOrigin::Explicit),
            )
            .await
            .expect("open realm persistence");
            let factory = AgentFactory::new(root.join("sessions")).memory(true);
            let mut builder = FactoryAgentBuilder::new(factory, Config::default());
            builder.default_llm_client = Some(client);
            let (service, adapter) = build_runtime_backed_service(builder, 4, persistence)
                .expect("compose the runtime-backed service");
            Self {
                service: Arc::new(service),
                adapter,
            }
        }

        async fn create(&self) -> SessionId {
            self.create_with(None).await
        }

        /// A session whose compaction trigger is `threshold` tokens, or
        /// the default policy's.
        async fn create_with(&self, threshold: Option<u64>) -> SessionId {
            let session = Session::new();
            let id = session.id().clone();
            let request = CreateSessionRequest {
                injected_context: Vec::new(),
                model: "gpt-5.4".to_string(),
                prompt: meerkat_core::ContentInput::Text(String::new()),
                system_prompt: meerkat::SystemPromptOverride::Set("handover".to_string()),
                max_tokens: None,
                event_tx: None,
                initial_turn: meerkat_core::service::InitialTurnPolicy::Defer,
                deferred_prompt_policy: meerkat_core::service::DeferredPromptPolicy::Discard,
                build: Some(SessionBuildOptions {
                    auto_compact_threshold_override: threshold.and_then(std::num::NonZeroU64::new),
                    override_memory: meerkat_core::ToolCategoryOverride::Enable,
                    ..SessionBuildOptions::default()
                }),
                labels: None,
            };
            let service = Arc::clone(&self.service);
            let adapter = Arc::clone(&self.adapter);
            Box::pin(materialize_session(
                &self.service,
                &self.adapter,
                session,
                request,
                move |session_id| default_persistent_executor(service, adapter, session_id),
            ))
            .await
            .expect("materialize session");
            id
        }

        async fn run_prompt(&self, id: &SessionId, prompt: &str) {
            let (_outcome, handle) = self
                .adapter
                .accept_input_with_completion(id, Input::Prompt(PromptInput::new(prompt, None)))
                .await
                .expect("accept prompt input");
            let outcome = tokio::time::timeout(
                Duration::from_secs(20),
                handle.expect("completion handle").wait(),
            )
            .await
            .expect("the prompt completes in time")
            .expect("the completion waiter resolves");
            assert!(
                matches!(outcome, CompletionOutcome::Completed(_)),
                "unexpected completion outcome: {outcome:?}"
            );
        }

        /// Ask for a compaction and run one turn, whose first model request
        /// the compaction precedes.
        async fn compact_then_run(&self, id: &SessionId, prompt: &str) {
            assert_eq!(
                self.adapter.request_compaction(id).await.unwrap(),
                CompactionRequestReceipt::Requested
            );
            self.run_prompt(id, prompt).await;
        }

        async fn stored_messages(&self, id: &SessionId) -> Vec<Message> {
            self.service
                .load_authoritative_session(id)
                .await
                .expect("load the authoritative session")
                .expect("the session exists")
                .messages()
                .to_vec()
        }

        async fn stand_down(self) {
            for registration in self.adapter.current_session_registration_witnesses().await {
                assert!(
                    self.adapter
                        .unregister_session_registration_until_terminal_if_current(&registration)
                        .await
                        .expect("unregister the lifetime's runtime registration"),
                    "the lifetime's current registration is torn down"
                );
            }
            self.service
                .try_shutdown()
                .await
                .expect("shut the lifetime's session service down");
        }
    }

    /// The structured handovers `messages` hold: the `handover` member of the
    /// structured data of every compaction-summary row, in order.
    fn handovers_held(messages: &[Message]) -> Vec<serde_json::Value> {
        messages
            .iter()
            .filter_map(|message| match message {
                Message::User(user)
                    if user.transcript_role == TranscriptUserRole::CompactionSummary =>
                {
                    Some(user)
                }
                _ => None,
            })
            .flat_map(|summary| summary.content.iter())
            .filter_map(|block| block.structured_data())
            .filter_map(|data| {
                serde_json::from_str::<serde_json::Value>(data.get())
                    .expect("structured data is JSON")
                    .get("handover")
                    .cloned()
            })
            .collect()
    }

    /// How many calls of the handover tool `messages` still hold.
    fn handover_calls_held(messages: &[Message]) -> usize {
        messages
            .iter()
            .filter_map(|message| match message {
                Message::BlockAssistant(assistant) => Some(assistant),
                _ => None,
            })
            .flat_map(|assistant| assistant.blocks.iter())
            .filter(|block| matches!(block, AssistantBlock::ToolUse { name, .. } if name == HANDOVER_TOOL))
            .count()
    }

    /// What the handover tool answered each call in `messages` with, when it
    /// was an error.
    fn handover_refusals(messages: &[Message]) -> Vec<String> {
        messages
            .iter()
            .filter_map(|message| match message {
                Message::ToolResults { results, .. } => Some(results),
                _ => None,
            })
            .flatten()
            .filter(|result| result.is_error && result.tool_use_id.starts_with("toolu_handover"))
            .map(|result| result.text_content())
            .collect()
    }

    /// The agent writes its handover and edits one field of it; a compaction
    /// folds those calls; the context that follows holds exactly the handover
    /// the agent wrote, as structured data, and not what the summary's prose
    /// says. The stored session holds the same, and a second compaction
    /// carries it on. Every unmet fact is reported, so one run shows all of
    /// them.
    #[tokio::test]
    async fn the_context_after_a_compaction_holds_the_handover_the_agent_wrote() {
        let temp = tempfile::tempdir().expect("tempdir");
        let client = Arc::new(ScriptedClient::new());
        let host = Host::open(temp.path(), Arc::clone(&client)).await;
        let id = host.create().await;
        host.run_prompt(&id, "first turn fact").await;
        host.run_prompt(&id, WRITE_PROMPT).await;
        host.run_prompt(&id, EDIT_PROMPT).await;
        // A compaction keeps the newest complete turns verbatim: these put
        // the agent's two calls behind them, among the rows it folds.
        for turn in 1..=TURNS_AFTER_THE_HANDOVER {
            host.run_prompt(&id, &format!("later turn {turn}")).await;
        }
        assert_eq!(
            client.compactions(),
            0,
            "setup: the default policy does not compact"
        );

        let mut unmet: Vec<String> = Vec::new();

        // The agent has the tool: neither call was answered with an error.
        let before = host.stored_messages(&id).await;
        assert_eq!(
            handover_calls_held(&before),
            2,
            "setup: the transcript holds the agent's two calls"
        );
        for refusal in handover_refusals(&before) {
            unmet.push(format!(
                "a handover call was answered with an error: {refusal}"
            ));
        }

        for (round, prompt) in [
            (1_usize, "the turn after the compaction"),
            (2_usize, "the turn after the second compaction"),
        ] {
            host.compact_then_run(&id, prompt).await;
            assert_eq!(
                client.compactions(),
                round,
                "compaction {round} ran before the turn's first model request"
            );
            let context = client.newest_context();
            let stored = host.stored_messages(&id).await;
            assert_eq!(
                handover_calls_held(&context),
                0,
                "compaction {round} folded the rows that held the agent's calls"
            );
            for (place, messages) in [
                ("the next context", &context),
                ("the stored session", &stored),
            ] {
                let held = handovers_held(messages);
                if held != [handover_after_the_edit()] {
                    unmet.push(format!(
                        "after compaction {round}, {place} holds {held:?} as its structured \
                         handover, not the one the agent wrote and edited"
                    ));
                }
            }
        }

        assert!(unmet.is_empty(), "{unmet:#?}");
        host.stand_down().await;
    }

    /// The compaction trigger of the near-compaction row's session, and the
    /// input tokens its model reports once its context is close to it: over
    /// three quarters of the trigger and under the trigger.
    const TRIGGER_TOKENS: u64 = 200_000;
    const NEAR_TOKENS: u64 = 170_000;

    /// The near-compaction notices `messages` hold: the payload of each.
    fn near_notices(messages: &[Message]) -> Vec<serde_json::Value> {
        messages
            .iter()
            .filter_map(|message| match message {
                Message::SystemNotice(notice) => Some(notice),
                _ => None,
            })
            .flat_map(|notice| notice.blocks.iter())
            .filter_map(|block| match block {
                SystemNoticeBlock::RuntimeNotice {
                    category, payload, ..
                } if category == "compaction_near" => {
                    Some(payload.clone().unwrap_or(serde_json::Value::Null))
                }
                _ => None,
            })
            .collect()
    }

    /// What the model is sent of each near-compaction notice `messages` hold.
    fn near_notice_texts(messages: &[Message]) -> Vec<String> {
        messages
            .iter()
            .filter_map(|message| match message {
                Message::SystemNotice(notice)
                    if notice.blocks.iter().any(|block| {
                        matches!(
                            block,
                            SystemNoticeBlock::RuntimeNotice { category, .. }
                                if category == "compaction_near"
                        )
                    }) =>
                {
                    Some(notice.model_projection_text())
                }
                _ => None,
            })
            .collect()
    }

    /// The boundary each of `notices` was given at.
    fn boundaries(notices: &[serde_json::Value]) -> Vec<u64> {
        notices
            .iter()
            .filter_map(|notice| notice["session_boundary_index"].as_u64())
            .collect()
    }

    /// A turn whose context has grown close to a compaction is told so, once:
    /// its context holds one notice that names the handover tool, the next
    /// turn gets no second one, and after a compaction the next turn that is
    /// close again is told again. Being close compacts nothing. Every unmet
    /// fact is reported, so one run shows all of them.
    #[tokio::test]
    async fn a_turn_whose_context_nears_a_compaction_is_told_once_to_write_its_handover() {
        let temp = tempfile::tempdir().expect("tempdir");
        let client = Arc::new(ScriptedClient::new());
        let host = Host::open(temp.path(), Arc::clone(&client)).await;
        let id = host.create_with(Some(TRIGGER_TOKENS)).await;

        // Far from the trigger: nobody is told anything.
        host.run_prompt(&id, "first turn").await;
        host.run_prompt(&id, "second turn").await;
        assert_eq!(
            near_notices(&client.newest_context()),
            Vec::<serde_json::Value>::new(),
            "a context far from the trigger holds no notice"
        );

        // From now on every answer reports a context close to the trigger.
        // The turn that follows the first such answer is the one that is told.
        client.report_input_tokens(NEAR_TOKENS);
        host.run_prompt(&id, "third turn").await;
        host.run_prompt(&id, "fourth turn").await;
        let mut unmet: Vec<String> = Vec::new();
        let told = near_notices(&client.newest_context());
        if told.len() != 1 {
            unmet.push(format!(
                "the turn whose context nears the trigger holds {} notices, not one",
                told.len()
            ));
        }
        if told
            .iter()
            .any(|notice| notice["handover_tool"] != HANDOVER_TOOL)
            || told.is_empty()
        {
            unmet.push(format!("no notice names the handover tool: {told:?}"));
        }
        // What the model is sent of the notice is its sentence, which names
        // the tool; the payload and the category are stored, not sent.
        for sent in near_notice_texts(&client.newest_context()) {
            if !sent.contains(HANDOVER_TOOL) {
                unmet.push(format!(
                    "the notice the model is sent does not name the tool: {sent}"
                ));
            }
            for stored_only in ["session_boundary_index", "handover_tool", "compaction_near"] {
                if sent.contains(stored_only) {
                    unmet.push(format!(
                        "the model is sent `{stored_only}`, which is stored only: {sent}"
                    ));
                }
            }
        }
        let first_boundary = boundaries(&told).into_iter().max();

        host.run_prompt(&id, "fifth turn").await;
        let still = near_notices(&client.newest_context());
        if still.len() != told.len() {
            unmet.push(format!(
                "the next turn holds {} notices where the turn before held {}",
                still.len(),
                told.len()
            ));
        }
        assert_eq!(client.compactions(), 0, "being close compacts nothing");

        // A compaction ends the cycle: the next turn that is close is told again.
        host.compact_then_run(&id, "sixth turn").await;
        assert_eq!(client.compactions(), 1);
        host.run_prompt(&id, "seventh turn").await;
        let again = boundaries(&near_notices(&client.newest_context()));
        let told_again = match first_boundary {
            Some(first) => again.iter().any(|boundary| *boundary > first),
            None => !again.is_empty(),
        };
        if !told_again {
            unmet.push(format!(
                "after the compaction the turn that is close again is not told: boundaries \
                 {again:?} after {first_boundary:?}"
            ));
        }

        assert!(unmet.is_empty(), "{unmet:#?}");
        host.stand_down().await;
    }
}
