//! The agent's own handover across a compaction, on the runtime-backed
//! facade path.
//!
//! An agent that knows what it owes writes it down as a structured handover
//! through its own tool: obligations, decisions, ids and next actions. A
//! compaction folds the rows that held those calls; the context that follows
//! holds the handover the agent wrote, as structured data on the compaction's
//! summary row. It is never read out of the summary's prose, and a later
//! compaction carries it on without asking anyone to write it again.
//!
//! The last rows are about the search tool beside it: what a compaction
//! discards is indexed with the offset it had and the compaction's time,
//! and after two compactions a search names each message by that pair; and
//! a session with a memory store keeps its deferred tool catalog.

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
    use meerkat_core::types::{
        AssistantBlock, MemoryIndexableContent, SystemNoticeBlock, TranscriptUserRole,
    };
    use meerkat_core::{Message, SessionBuildOptions};
    use meerkat_runtime::completion::CompletionOutcome;
    use meerkat_runtime::{CompactionRequestReceipt, Input, MeerkatMachine, PromptInput};
    use tokio::time::Duration;

    const COMPACTION_MARKER: &str = "CONTEXT COMPACTION";
    /// The agent's handover tool.
    const HANDOVER_TOOL: &str = "memory_handover";
    /// A prompt that makes the scripted model write its whole handover.
    const WRITE_PROMPT: &str = "write down what you owe";
    /// The search tool, and the prompt that makes the scripted model call it
    /// with the word that follows.
    const SEARCH_TOOL: &str = "memory_search";
    const SEARCH_PROMPT: &str = "search your memory for: ";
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
    /// [`EDIT_PROMPT`] asks for one call of the handover tool, and one on
    /// [`SEARCH_PROMPT`] for one call of the search tool; a request that
    /// opens a fact turn of the search row answers that turn's reply, and
    /// every other request answers `ok`. Keeps the messages of every request
    /// that is not a summary request, and counts the summary requests.
    struct ScriptedClient {
        contexts: Mutex<Vec<Vec<Message>>>,
        /// The names of the tools each request that was not a summary
        /// request offered.
        offered: Mutex<Vec<Vec<String>>>,
        compactions: Mutex<usize>,
        /// The input tokens every answer reports from now on.
        input_tokens: Mutex<u64>,
    }

    impl ScriptedClient {
        fn new() -> Self {
            Self {
                contexts: Mutex::new(Vec::new()),
                offered: Mutex::new(Vec::new()),
                compactions: Mutex::new(0),
                input_tokens: Mutex::new(0),
            }
        }

        /// The names of the tools the newest request that was not a summary
        /// request offered.
        fn newest_offered(&self) -> Vec<String> {
            self.offered
                .lock()
                .expect("offered")
                .last()
                .cloned()
                .expect("a model request was served")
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
            let tool_call = |id: &str, name: &str, args: serde_json::Value| {
                vec![
                    LlmEvent::ToolCallComplete {
                        id: id.to_string(),
                        name: name.to_string(),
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
                    .push(request.messages.clone());
                self.offered.lock().expect("offered").push(
                    request
                        .tools
                        .iter()
                        .map(|tool| tool.name.to_string())
                        .collect(),
                );
                let prompt = opening_prompt(request);
                let search_word = prompt
                    .as_deref()
                    .and_then(|prompt| prompt.strip_prefix(SEARCH_PROMPT));
                let fact_reply = prompt.as_deref().and_then(reply_to_fact_prompt);
                match (prompt.as_deref(), search_word, fact_reply) {
                    (Some(WRITE_PROMPT), _, _) => {
                        tool_call("toolu_handover_write", HANDOVER_TOOL, written_handover())
                    }
                    (Some(EDIT_PROMPT), _, _) => {
                        tool_call("toolu_handover_edit", HANDOVER_TOOL, edited_field())
                    }
                    (_, Some(word), _) => tool_call(
                        &format!("toolu_search_{word}"),
                        SEARCH_TOOL,
                        serde_json::json!({"query": word, "limit": 20}),
                    ),
                    (_, _, Some(reply)) => text(&reply),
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
            Self::open_with(root, client, Config::default()).await
        }

        /// [`Self::open`] over a realm whose configuration is `config`.
        async fn open_with(root: &Path, client: Arc<ScriptedClient>, config: Config) -> Self {
            let (_manifest, persistence) = meerkat::open_realm_persistence_in(
                root,
                "compaction-handover-realm",
                Some(meerkat_store::RealmBackend::Sqlite),
                Some(meerkat_store::RealmOrigin::Explicit),
            )
            .await
            .expect("open realm persistence");
            let factory = AgentFactory::new(root.join("sessions")).memory(true);
            let mut builder = FactoryAgentBuilder::new(factory, config);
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
            self.create_built(threshold, None, None).await
        }

        /// A session with the compaction trigger of [`Self::create_with`]
        /// and, when given, a host's own tools beside the built-in ones and
        /// a filter on the tools the model is offered.
        async fn create_built(
            &self,
            threshold: Option<u64>,
            external_tools: Option<Arc<dyn meerkat_core::AgentToolDispatcher>>,
            initial_tool_filter: Option<meerkat_core::ToolFilter>,
        ) -> SessionId {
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
                    external_tools,
                    initial_tool_filter,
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

    /// A session that is not offered the handover tool is told nothing when
    /// its context nears a compaction: a notice would name a tool the model
    /// cannot call. The turns are those of the row above up to the turn that
    /// is told there; here the session's tool filter hides the one tool, and
    /// the list the model is offered shows that it is not there while the
    /// session's other tools are. The session then compacts as before: a
    /// summary row with no handover on it.
    #[tokio::test]
    async fn a_session_without_the_handover_tool_is_not_told_to_write_one() {
        let temp = tempfile::tempdir().expect("tempdir");
        let client = Arc::new(ScriptedClient::new());
        let host = Host::open(temp.path(), Arc::clone(&client)).await;
        let hidden = meerkat_core::ToolFilter::Deny([HANDOVER_TOOL].into_iter().collect());
        let id = host
            .create_built(Some(TRIGGER_TOKENS), None, Some(hidden))
            .await;

        host.run_prompt(&id, "first turn").await;
        host.run_prompt(&id, "second turn").await;
        client.report_input_tokens(NEAR_TOKENS);
        host.run_prompt(&id, "third turn").await;
        host.run_prompt(&id, "fourth turn").await;

        let offered = client.newest_offered();
        assert!(
            !offered.iter().any(|name| name == HANDOVER_TOOL),
            "the session is offered the handover tool: {offered:?}"
        );
        assert!(
            offered.iter().any(|name| name == SEARCH_TOOL),
            "the filter hid more than the handover tool: {offered:?}"
        );
        assert_eq!(
            near_notices(&client.newest_context()),
            Vec::<serde_json::Value>::new(),
            "a session without the handover tool is told to write a handover"
        );
        assert_eq!(client.compactions(), 0, "being close compacts nothing");

        // It compacts as a session did before the tool existed: one
        // compaction, its summary row, and no handover on that row.
        host.compact_then_run(&id, "fifth turn").await;
        assert_eq!(client.compactions(), 1, "the session compacts");
        let stored = host.stored_messages(&id).await;
        assert!(
            stored.iter().any(|message| matches!(
                message,
                Message::User(user)
                    if user.transcript_role == TranscriptUserRole::CompactionSummary
            )),
            "the compaction left its summary row"
        );
        assert_eq!(
            handovers_held(&stored),
            Vec::<serde_json::Value>::new(),
            "a session without the tool has no handover to carry"
        );
        host.stand_down().await;
    }

    /// A realm's configuration as its host writes it: a document whose
    /// `[compaction]` section states whether a session is told that a
    /// compaction is near, and nothing else.
    fn realm_that_states_the_near_notice(told: bool) -> Config {
        serde_json::from_value(serde_json::json!({
            "compaction": { "near_notice": told },
        }))
        .expect("the realm's configuration document is read")
    }

    /// The turns of the near-compaction row up to the turn that is told
    /// there: two turns far from the trigger, then two whose answers report a
    /// context close to it.
    async fn run_up_to_the_turn_that_is_told(host: &Host, client: &ScriptedClient) -> SessionId {
        let id = host.create_with(Some(TRIGGER_TOKENS)).await;
        host.run_prompt(&id, "first turn").await;
        host.run_prompt(&id, "second turn").await;
        client.report_input_tokens(NEAR_TOKENS);
        host.run_prompt(&id, "third turn").await;
        host.run_prompt(&id, "fourth turn").await;
        id
    }

    /// A host that switches the near-compaction notice off in its realm's
    /// configuration, because it asks for the handover itself: its sessions
    /// are told nothing when their context nears a compaction, before a
    /// compaction and after one, while the handover tool is still offered,
    /// a handover the agent then writes and edits is recorded, and each
    /// compaction carries exactly that handover on its summary row. Every
    /// unmet fact is reported, so one run shows all of them.
    #[tokio::test]
    async fn a_realm_that_switches_the_near_notice_off_is_told_nothing_and_keeps_its_handover() {
        let temp = tempfile::tempdir().expect("tempdir");
        let client = Arc::new(ScriptedClient::new());
        let host = Host::open_with(
            temp.path(),
            Arc::clone(&client),
            realm_that_states_the_near_notice(false),
        )
        .await;
        let id = run_up_to_the_turn_that_is_told(&host, &client).await;
        let mut unmet: Vec<String> = Vec::new();

        // The turn that is told under the default is told nothing here.
        let told = near_notices(&client.newest_context());
        if !told.is_empty() {
            unmet.push(format!(
                "the turn whose context nears the trigger is told although the realm switches \
                 the notice off: {told:?}"
            ));
        }
        // The tool the notice names is still there to be called.
        let offered = client.newest_offered();
        if !offered.iter().any(|name| name == HANDOVER_TOOL) {
            unmet.push(format!(
                "the session is no longer offered the handover tool: {offered:?}"
            ));
        }
        assert_eq!(client.compactions(), 0, "being close compacts nothing");

        // The host asks for the handover in its own words, and the agent
        // writes it and edits one field of it.
        host.run_prompt(&id, WRITE_PROMPT).await;
        host.run_prompt(&id, EDIT_PROMPT).await;
        for turn in 1..=TURNS_AFTER_THE_HANDOVER {
            host.run_prompt(&id, &format!("later turn {turn}")).await;
        }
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
        assert_eq!(
            client.compactions(),
            0,
            "setup: nothing compacted before the host asked for it"
        );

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
            // A compaction ends the cycle, and the context is close again:
            // under the default the next turn is told again.
            host.run_prompt(&id, &format!("a turn close again after compaction {round}"))
                .await;
            for (place, messages) in [
                ("the next context", client.newest_context()),
                ("the stored session", host.stored_messages(&id).await),
            ] {
                let told = near_notices(&messages);
                if !told.is_empty() {
                    unmet.push(format!(
                        "after compaction {round}, {place} holds a notice although the realm \
                         switches it off: {told:?}"
                    ));
                }
            }
        }

        assert!(unmet.is_empty(), "{unmet:#?}");
        host.stand_down().await;
    }

    /// A realm that states the notice on is told exactly as a realm that
    /// states nothing: the turn whose context nears the trigger holds one
    /// notice that names the handover tool.
    #[tokio::test]
    async fn a_realm_that_states_the_near_notice_on_is_told_as_one_that_states_nothing() {
        let temp = tempfile::tempdir().expect("tempdir");
        let client = Arc::new(ScriptedClient::new());
        let host = Host::open_with(
            temp.path(),
            Arc::clone(&client),
            realm_that_states_the_near_notice(true),
        )
        .await;
        let _id = run_up_to_the_turn_that_is_told(&host, &client).await;

        let told = near_notices(&client.newest_context());
        assert_eq!(
            told.len(),
            1,
            "the turn whose context nears the trigger holds one notice: {told:?}"
        );
        assert_eq!(
            told[0]["handover_tool"], HANDOVER_TOOL,
            "the notice names the handover tool"
        );
        assert!(
            client
                .newest_offered()
                .iter()
                .any(|name| name == HANDOVER_TOOL),
            "the session is offered the handover tool"
        );
        assert_eq!(client.compactions(), 0, "being close compacts nothing");
        host.stand_down().await;
    }

    /// The turns of the search row: the word of each turn's prompt and the
    /// word of the model's reply to it. No word is in two messages. The first
    /// list's turns run before the first compaction, the second list's
    /// between the two.
    const TURNS_BEFORE_THE_FIRST: [(&str, &str); 8] = [
        ("amber", "anvil"),
        ("basalt", "bellows"),
        ("cobalt", "chisel"),
        ("dahlia", "dowel"),
        ("ember", "easel"),
        ("fjord", "flange"),
        ("garnet", "gasket"),
        ("heron", "hinge"),
    ];
    const TURNS_BEFORE_THE_SECOND: [(&str, &str); 8] = [
        ("kelp", "kiln"),
        ("lotus", "lathe"),
        ("marble", "mallet"),
        ("nectar", "nozzle"),
        ("onyx", "oarlock"),
        ("pearl", "pulley"),
        ("quartz", "quoin"),
        ("russet", "ratchet"),
    ];

    /// The prompt of the turn about `word`.
    fn fact_prompt(word: &str) -> String {
        format!("the {word} fact")
    }

    /// The model's reply that holds `word`.
    fn fact_reply(word: &str) -> String {
        format!("the {word} reply")
    }

    /// What the scripted model answers `prompt` with when it opens a fact
    /// turn of the search row.
    fn reply_to_fact_prompt(prompt: &str) -> Option<String> {
        TURNS_BEFORE_THE_FIRST
            .into_iter()
            .chain(TURNS_BEFORE_THE_SECOND)
            .find(|(word, _)| fact_prompt(word) == prompt)
            .map(|(_, reply)| fact_reply(reply))
    }

    /// Every message of the search row's fact turns: its word and its text,
    /// prompts and replies alike.
    fn fact_messages() -> Vec<(&'static str, String)> {
        TURNS_BEFORE_THE_FIRST
            .into_iter()
            .chain(TURNS_BEFORE_THE_SECOND)
            .flat_map(|(word, reply)| [(word, fact_prompt(word)), (reply, fact_reply(reply))])
            .collect()
    }

    /// The offset of the row whose indexed text is exactly `text` in
    /// `messages`.
    fn offset_of_text(messages: &[Message], text: &str) -> Option<u64> {
        messages
            .iter()
            .position(|message| {
                matches!(
                    message.indexable_content(),
                    MemoryIndexableContent::Indexable(indexed) if indexed == text
                )
            })
            .and_then(|offset| u64::try_from(offset).ok())
    }

    /// What names the message a search result was indexed from: its source
    /// range and the index time the tool answers beside it, where it answers
    /// one.
    type SourceHandle = ((u64, u64), Option<String>);

    /// What the search tool answered the search for `word` in `messages`:
    /// the source handle of each result whose content holds the word, or
    /// what went wrong.
    fn handles_answered(messages: &[Message], word: &str) -> Result<Vec<SourceHandle>, String> {
        let call = format!("toolu_search_{word}");
        let result = messages
            .iter()
            .filter_map(|message| match message {
                Message::ToolResults { results, .. } => Some(results),
                _ => None,
            })
            .flatten()
            .find(|result| result.tool_use_id == call)
            .ok_or_else(|| format!("no result of the search for `{word}` is stored"))?;
        if result.is_error {
            return Err(format!(
                "the search for `{word}` answered an error: {}",
                result.text_content()
            ));
        }
        let answered: Vec<serde_json::Value> = serde_json::from_str(&result.text_content())
            .map_err(|error| format!("the search for `{word}` answered no list: {error}"))?;
        answered
            .iter()
            .filter(|entry| {
                entry["content"]
                    .as_str()
                    .is_some_and(|content| content.contains(word))
            })
            .map(|entry| {
                let range = &entry["source_range"];
                let indexed_at = entry["indexed_at"].as_str().map(str::to_string);
                match (range["start"].as_u64(), range["end"].as_u64()) {
                    (Some(start), Some(end)) => Ok(((start, end), indexed_at)),
                    _ => Err(format!(
                        "the result for `{word}` holds no source range: {entry}"
                    )),
                }
            })
            .collect()
    }

    /// What a compaction discards is indexed with the offset it had in the
    /// transcript it was discarded from, and with the time of that
    /// compaction. The offset alone names no message once a second
    /// compaction ran: a transcript after a compaction starts one row later
    /// (its summary), so a prompt of the first cycle and a reply of the
    /// second sit at one offset. After two compactions a search for every
    /// discarded message, prompt or reply, finds it, answers the offset it
    /// had and an index time, the messages one compaction discarded share
    /// one index time and the two compactions have two, and no two messages
    /// are answered with the same pair of range and time. Every unmet fact
    /// is reported, so one run shows all of them.
    #[tokio::test]
    async fn a_search_after_two_compactions_names_each_message_by_its_range_and_index_time() {
        let temp = tempfile::tempdir().expect("tempdir");
        let client = Arc::new(ScriptedClient::new());
        let host = Host::open(temp.path(), Arc::clone(&client)).await;
        let id = host.create().await;

        // Each cycle's turns, then a compaction. A message a compaction
        // discarded is one the transcript held before it and not after it;
        // its offset is the one it had before.
        let mut discarded: Vec<(&str, usize, u64)> = Vec::new();
        for (round, turns) in [
            (1_usize, TURNS_BEFORE_THE_FIRST),
            (2_usize, TURNS_BEFORE_THE_SECOND),
        ] {
            for (word, _) in turns {
                host.run_prompt(&id, &fact_prompt(word)).await;
            }
            let before = host.stored_messages(&id).await;
            host.compact_then_run(&id, &format!("the turn after compaction {round}"))
                .await;
            assert_eq!(
                client.compactions(),
                round,
                "compaction {round} ran before the turn's first model request"
            );
            let after = host.stored_messages(&id).await;
            for (word, text) in fact_messages() {
                if let (Some(offset), None) = (
                    offset_of_text(&before, &text),
                    offset_of_text(&after, &text),
                ) {
                    discarded.push((word, round, offset));
                }
            }
        }
        for round in [1_usize, 2] {
            assert!(
                discarded.iter().any(|(_, by, _)| *by == round),
                "setup: compaction {round} discarded a message of a fact turn: {discarded:?}"
            );
        }

        let mut unmet: Vec<String> = Vec::new();
        let mut answered: Vec<(&str, usize, SourceHandle)> = Vec::new();
        for (word, round, offset) in &discarded {
            host.run_prompt(&id, &format!("{SEARCH_PROMPT}{word}"))
                .await;
            let stored = host.stored_messages(&id).await;
            match handles_answered(&stored, word) {
                Err(refusal) => unmet.push(refusal),
                Ok(handles) => match handles.as_slice() {
                    [(range, indexed_at)] => {
                        if *range != (*offset, offset + 1) {
                            unmet.push(format!(
                                "`{word}` was row {offset} of the transcript compaction {round} \
                                 discarded it from, and the search answers the range {range:?}"
                            ));
                        }
                        if indexed_at.is_none() {
                            unmet.push(format!(
                                "the result for `{word}` (discarded by compaction {round}) \
                                 holds no index time beside its range {range:?}"
                            ));
                        }
                        answered.push((*word, *round, (*range, indexed_at.clone())));
                    }
                    other => unmet.push(format!(
                        "the search for `{word}` answers {} results that hold it: {other:?}",
                        other.len()
                    )),
                },
            }
        }
        assert_eq!(client.compactions(), 2, "a search compacts nothing");

        // The ranges alone do meet: the pair has something to tell apart.
        let ranges_of = |by: usize| -> std::collections::BTreeSet<(u64, u64)> {
            answered
                .iter()
                .filter(|(_, round, _)| *round == by)
                .map(|(_, _, (range, _))| *range)
                .collect()
        };
        if ranges_of(1).is_disjoint(&ranges_of(2)) {
            unmet.push(format!(
                "no message of one compaction is answered with the range of a message of the \
                 other, so the index time had nothing to tell apart: {answered:?}"
            ));
        }

        // The index time is the time of the compaction: every message one
        // compaction discarded is answered with one time, and the two
        // compactions with two. The store keeps that time as the system
        // clock gave it, to the nanosecond, and the row's two compactions
        // are eight model turns apart: one time for both is a fault of the
        // index, not a tie of the clock.
        let times_of = |by: usize| -> std::collections::BTreeSet<String> {
            answered
                .iter()
                .filter(|(_, round, _)| *round == by)
                .filter_map(|(_, _, (_, indexed_at))| indexed_at.clone())
                .collect()
        };
        for round in [1_usize, 2] {
            let times = times_of(round);
            if times.len() != 1 {
                unmet.push(format!(
                    "the messages compaction {round} discarded are answered with {} index \
                     times, not one: {times:?}",
                    times.len()
                ));
            }
        }
        if !times_of(1).is_disjoint(&times_of(2)) {
            unmet.push(format!(
                "the two compactions are answered with one index time: {:?}",
                times_of(1)
            ));
        }

        // One answered pair of range and index time, one message.
        let mut by_handle: std::collections::BTreeMap<SourceHandle, Vec<String>> =
            std::collections::BTreeMap::new();
        for (word, round, handle) in &answered {
            by_handle
                .entry(handle.clone())
                .or_default()
                .push(format!("`{word}` (discarded by compaction {round})"));
        }
        for ((range, indexed_at), messages) in by_handle {
            if messages.len() > 1 {
                unmet.push(format!(
                    "the range {range:?} with the index time {indexed_at:?} is answered for {}: \
                     one pair, {} messages",
                    messages.join(" and for "),
                    messages.len()
                ));
            }
        }

        assert!(unmet.is_empty(), "{unmet:#?}");
        host.stand_down().await;
    }

    /// The tool catalog's control tools: what a model searches and loads a
    /// deferred tool with.
    const CATALOG_CONTROL_TOOLS: [&str; 2] = ["tool_catalog_search", "tool_catalog_load"];
    /// Two tools of a host that stay behind the tool catalog until the model
    /// loads them.
    const HOSTS_DEFERRED_TOOLS: [&str; 2] = ["ledger_lookup", "ledger_audit"];

    /// A host's own tools, each deferred: the dispatcher's catalog is exact
    /// and lists every tool as one the model loads through the catalog.
    struct HostsDeferredTools {
        tools: Arc<[Arc<meerkat_core::ToolDef>]>,
        catalog: Arc<[meerkat_core::ToolCatalogEntry]>,
    }

    impl HostsDeferredTools {
        fn new() -> Self {
            let provenance = || meerkat_core::types::ToolProvenance {
                kind: meerkat_core::types::ToolSourceKind::Callback,
                source_id: "host".into(),
                artifact: None,
            };
            let tools: Vec<Arc<meerkat_core::ToolDef>> = HOSTS_DEFERRED_TOOLS
                .into_iter()
                .map(|name| {
                    Arc::new(meerkat_core::ToolDef {
                        audience: Default::default(),
                        name: name.into(),
                        description: format!("The host's tool {name}."),
                        input_schema: serde_json::json!({"type": "object"}),
                        provenance: Some(provenance()),
                    })
                })
                .collect();
            let catalog: Vec<meerkat_core::ToolCatalogEntry> = tools
                .iter()
                .map(|tool| {
                    meerkat_core::ToolCatalogEntry::session_deferred(
                        Arc::clone(tool),
                        true,
                        provenance(),
                    )
                })
                .collect();
            Self {
                tools: tools.into(),
                catalog: catalog.into(),
            }
        }
    }

    #[async_trait::async_trait]
    impl meerkat_core::AgentToolDispatcher for HostsDeferredTools {
        fn tools(&self) -> Arc<[Arc<meerkat_core::ToolDef>]> {
            Arc::clone(&self.tools)
        }

        fn tool_catalog_capabilities(&self) -> meerkat_core::ToolCatalogCapabilities {
            meerkat_core::ToolCatalogCapabilities {
                exact_catalog: true,
                may_require_catalog_control_plane: false,
            }
        }

        fn tool_catalog(&self) -> Arc<[meerkat_core::ToolCatalogEntry]> {
            Arc::clone(&self.catalog)
        }

        async fn dispatch(
            &self,
            call: meerkat_core::ToolCallView<'_>,
        ) -> Result<meerkat_core::ToolDispatchOutcome, meerkat_core::ToolError> {
            Ok(meerkat_core::ToolResult::new(call.id.to_string(), "ok".to_string(), false).into())
        }
    }

    /// A session with a memory store keeps its deferred tool catalog. A host
    /// gives the session tools that stay behind the catalog; the session
    /// also has the search tool (it has a memory store) and the handover
    /// tool (it can be compacted). The model's first request is offered the
    /// catalog's two control tools and neither deferred tool: the built-in
    /// memory tools take the catalog from no session.
    #[tokio::test]
    async fn a_session_with_a_memory_store_keeps_its_deferred_tool_catalog() {
        let temp = tempfile::tempdir().expect("tempdir");
        let client = Arc::new(ScriptedClient::new());
        let host = Host::open(temp.path(), Arc::clone(&client)).await;
        let id = host
            .create_built(None, Some(Arc::new(HostsDeferredTools::new())), None)
            .await;

        host.run_prompt(&id, "say what tools you have").await;
        let offered = client.newest_offered();
        for built_in in [SEARCH_TOOL, HANDOVER_TOOL] {
            assert!(
                offered.iter().any(|name| name == built_in),
                "setup: the session has `{built_in}`: {offered:?}"
            );
        }

        let mut unmet: Vec<String> = Vec::new();
        for control in CATALOG_CONTROL_TOOLS {
            if !offered.iter().any(|name| name == control) {
                unmet.push(format!(
                    "the session has deferred tools and is not offered `{control}`"
                ));
            }
        }
        for deferred in HOSTS_DEFERRED_TOOLS {
            if offered.iter().any(|name| name == deferred) {
                unmet.push(format!(
                    "`{deferred}` is a deferred tool and is offered before the model loaded it"
                ));
            }
        }
        assert!(unmet.is_empty(), "{unmet:#?}\noffered: {offered:?}");
        host.stand_down().await;
    }
}
