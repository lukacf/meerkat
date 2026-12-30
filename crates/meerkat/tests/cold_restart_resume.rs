//! Cold-restart resume contract.
//!
//! A host process that dies without archiving must be able to resume its
//! sessions after restart: rebuild the runtime authority over the same durable
//! stores, materialize the persisted session, and continue turns with history
//! intact. The first full-session persist after resume must be accepted by the
//! append-only save guard — the resume projection is not allowed to diverge
//! from the persisted session-store transcript.
//!
//! SAME-PROCESS CAVEAT: most "host lifetimes" below are reconstructed inside
//! one OS process, and a lifetime ends with `stand_down`: its runtime
//! registrations are unregistered to terminal and its service shuts down, so
//! the next lifetime may host the sessions. That is a graceful teardown which
//! may settle state a killed host never would; a test whose subject is what a
//! crash leaves behind runs its lifetimes as separate processes instead. Process-global state also survives those "restarts":
//! the validated transcript-graph decode memo, the slim-materialization
//! substitution memo, and the byte-bound digest-accumulator memo (all honor
//! the `MEERKAT_DISABLE_GRAPH_DECODE_MEMO` kill switch) can serve host 2
//! proofs that host 1 minted in the same process. A defect confined to the
//! true cold-start decode path (full graph validation, revision-body digest
//! checks, accumulator reseeding) can therefore pass these tests while
//! failing a real restart. The base contract is separately proven across two
//! child processes by
//! `cold_restart_resume_continues_persisted_history_across_processes`: one
//! process writes and exits, then a fresh process reopens, reads, and
//! continues the session with all process memos absent.

#![allow(
    clippy::expect_used,
    clippy::unwrap_used,
    clippy::panic,
    clippy::disallowed_methods
)]

#[cfg(all(feature = "session-store", not(target_arch = "wasm32")))]
mod tests {
    use std::sync::Arc;

    use meerkat::surface::{
        build_runtime_backed_service, default_persistent_executor, materialize_session,
    };
    use meerkat::{
        AgentFactory, Config, CreateSessionRequest, FactoryAgentBuilder, PersistentSessionService,
        Session,
    };
    use meerkat_client::TestClient;
    use meerkat_core::SessionBuildOptions;
    use meerkat_core::service::SessionServiceControlExt;
    use meerkat_runtime::completion::CompletionOutcome;
    use meerkat_runtime::{Input, MeerkatMachine, PromptInput};
    use tokio::time::Duration;

    /// Run `child_test` (an exact test name in this binary) as a "write"
    /// process and then a "read" process over one temporary realm root. Each
    /// is a real process, so the writer's exit is a true host death: its
    /// hosting claims, file locks and process-global memos are all gone.
    fn run_process_phases(child_test: &str) {
        let executable = std::env::current_exe().expect("test binary path");
        let temp = tempfile::tempdir().expect("cross-process realm tempdir");
        for phase in ["write", "read"] {
            let output = std::process::Command::new(&executable)
                .arg("--exact")
                .arg(child_test)
                .arg("--nocapture")
                .env("MEERKAT_COLD_RESTART_PHASE", phase)
                .env("MEERKAT_COLD_RESTART_ROOT", temp.path())
                .env("MEERKAT_DISABLE_GRAPH_DECODE_MEMO", "1")
                .output()
                .map_err(|error| (phase, error))
                .expect("spawn cold-restart child process");
            assert!(
                output.status.success(),
                "cold-restart {phase} process failed: {}\nstdout:\n{}\nstderr:\n{}",
                output.status,
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr),
            );
        }
    }

    /// The phase and realm root of a process child, or `None` in the
    /// ordinary test binary run.
    fn process_child_phase() -> Option<(String, std::path::PathBuf)> {
        let phase = std::env::var("MEERKAT_COLD_RESTART_PHASE").ok()?;
        let root = std::env::var_os("MEERKAT_COLD_RESTART_ROOT")
            .map(std::path::PathBuf::from)
            .expect("process child requires MEERKAT_COLD_RESTART_ROOT");
        Some((phase, root))
    }

    /// End an in-process host lifetime the way a same-process successor
    /// requires: every runtime registration is unregistered to terminal (which
    /// joins its session actor) and the service shuts down, so the lifetime's
    /// session hosting claims are released. A dropped in-process host keeps
    /// them (its registrations' executors hold the service and the runtime),
    /// so a successor would be refused; a killed process releases them, which
    /// the cross-process tests cover.
    async fn stand_down(
        service: &Arc<PersistentSessionService<FactoryAgentBuilder>>,
        adapter: &Arc<MeerkatMachine>,
    ) {
        for registration in adapter.current_session_registration_witnesses().await {
            assert!(
                adapter
                    .unregister_session_registration_until_terminal_if_current(&registration)
                    .await
                    .expect("unregister the lifetime's runtime registration"),
                "the lifetime's current registration is torn down"
            );
        }
        service
            .try_shutdown()
            .await
            .expect("shut the lifetime's session service down");
    }

    async fn build_service(
        root: &std::path::Path,
    ) -> (
        Arc<PersistentSessionService<FactoryAgentBuilder>>,
        Arc<MeerkatMachine>,
    ) {
        build_service_with_backend(root, meerkat_store::RealmBackend::Sqlite).await
    }

    async fn build_service_with_backend(
        root: &std::path::Path,
        backend: meerkat_store::RealmBackend,
    ) -> (
        Arc<PersistentSessionService<FactoryAgentBuilder>>,
        Arc<MeerkatMachine>,
    ) {
        build_service_with_client(
            root,
            backend,
            Arc::new(TestClient::for_provider(meerkat_core::Provider::OpenAI)),
        )
        .await
    }

    async fn build_service_with_client(
        root: &std::path::Path,
        backend: meerkat_store::RealmBackend,
        client: Arc<dyn meerkat_client::LlmClient>,
    ) -> (
        Arc<PersistentSessionService<FactoryAgentBuilder>>,
        Arc<MeerkatMachine>,
    ) {
        let (_manifest, persistence) = meerkat::open_realm_persistence_in(
            root,
            "restart-realm",
            Some(backend),
            Some(meerkat_store::RealmOrigin::Explicit),
        )
        .await
        .expect("open realm persistence");
        let factory = AgentFactory::new(root.join("sessions"));
        let mut builder = FactoryAgentBuilder::new(factory, Config::default());
        builder.default_llm_client = Some(client);
        let (service, adapter) = build_runtime_backed_service(builder, 4, persistence)
            .expect("compose the runtime-backed service");
        (Arc::new(service), adapter)
    }

    fn create_request() -> CreateSessionRequest {
        create_request_with_prompt("cold restart resume contract")
    }

    fn create_request_with_prompt(system_prompt: &str) -> CreateSessionRequest {
        CreateSessionRequest {
            injected_context: Vec::new(),
            model: "gpt-5.4".to_string(),
            prompt: meerkat_core::ContentInput::Text(String::new()),
            system_prompt: meerkat::SystemPromptOverride::Set(system_prompt.to_string()),
            max_tokens: None,
            event_tx: None,
            initial_turn: meerkat_core::service::InitialTurnPolicy::Defer,
            deferred_prompt_policy: meerkat_core::service::DeferredPromptPolicy::Discard,
            build: Some(SessionBuildOptions::default()),
            labels: None,
        }
    }

    async fn materialize(
        service: &Arc<PersistentSessionService<FactoryAgentBuilder>>,
        adapter: &Arc<MeerkatMachine>,
        session: Session,
    ) {
        materialize_with_prompt(service, adapter, session, "cold restart resume contract").await;
    }

    async fn materialize_with_prompt(
        service: &Arc<PersistentSessionService<FactoryAgentBuilder>>,
        adapter: &Arc<MeerkatMachine>,
        session: Session,
        system_prompt: &str,
    ) {
        let service_for_executor = Arc::clone(service);
        let adapter_for_executor = Arc::clone(adapter);
        Box::pin(materialize_session(
            service,
            adapter,
            session,
            create_request_with_prompt(system_prompt),
            move |session_id| {
                default_persistent_executor(service_for_executor, adapter_for_executor, session_id)
            },
        ))
        .await
        .expect("materialize session");
    }

    async fn run_prompt(
        adapter: &Arc<MeerkatMachine>,
        session_id: &meerkat::SessionId,
        prompt: &str,
    ) {
        run_prompt_input(adapter, session_id, PromptInput::new(prompt, None)).await;
    }

    async fn run_prompt_input(
        adapter: &Arc<MeerkatMachine>,
        session_id: &meerkat::SessionId,
        prompt: PromptInput,
    ) {
        let (_outcome, handle) = adapter
            .accept_input_with_completion(session_id, Input::Prompt(prompt))
            .await
            .expect("accept prompt input");
        let handle = handle.expect("completion handle");
        let outcome = tokio::time::timeout(Duration::from_secs(10), handle.wait())
            .await
            .expect("prompt should complete in time")
            .expect("completion waiter should resolve");
        assert!(
            matches!(outcome, CompletionOutcome::Completed(_)),
            "unexpected completion outcome: {outcome:?}"
        );
    }

    fn user_texts(session: &Session) -> Vec<String> {
        session
            .messages()
            .iter()
            .filter_map(|message| match message {
                meerkat_core::Message::User(user) => Some(user.text_content()),
                _ => None,
            })
            .collect()
    }

    mod instruction_citation {
        use super::{
            FactoryAgentBuilder, PersistentSessionService, Session, build_service, materialize,
            run_prompt, stand_down,
        };
        use meerkat::WorkInstructionValidity;
        use meerkat_core::service::SessionServiceInstructionExt;
        use meerkat_core::{
            InstructionActiveRef, InstructionContentDigest, InstructionEffect, InstructionKey,
            InstructionNamespace, InstructionRevision, InstructionSlot,
            InstructionWriteDisposition, SessionId, SessionInstructionChange,
            SessionInstructionWrite,
        };
        use meerkat_workgraph::{
            ClaimWorkItemRequest, CreateWorkItemRequest, SqliteWorkGraphStore, WorkActor,
            WorkAdmissionKey, WorkDecisionGrant, WorkDecisionGrantAnswer, WorkDecisionScope,
            WorkDecisionTopic, WorkGrantRef, WorkGrantSource, WorkGraphService,
            WorkInstructionCitation, WorkInstructionCitationError as CitationError,
            WorkInstructionContextRequest, WorkInstructionOrigin, WorkInstructionOriginRequest,
            WorkInstructionSource, WorkInstructionSpeaker, WorkItemId, WorkNamespace,
            WorkOrderHoldAnswer, WorkOrderParty, WorkOwner, WorkOwnerKey, WorkParticipantRole,
            WorkProposalId, WorkRegisterHostAnswer, WorkRegisterHostFacts, WorkRegisterInput,
            WorkRegisterOutcome, WorkRegisterReceipt, WorkRegisterRequest, WorkRegisterSeatAnswer,
            WorkRegisterService, WorkResponsibilityId, WorkRulingId, WorkSuccessionAnswer,
            WorkSuccessionUseAnswer, WorkVerdict,
        };
        use std::sync::{Arc, Mutex};

        // Keep the position of every injected row, including duplicates and
        // any reference that leaks into the compactor's summary request.
        #[cfg(feature = "session-compaction")]
        struct RequestObserver {
            client: super::TestClient,
            rows: Mutex<Vec<Option<String>>>,
        }

        #[cfg(feature = "session-compaction")]
        #[async_trait::async_trait]
        impl meerkat_client::LlmClient for RequestObserver {
            fn provider(&self) -> meerkat_core::Provider {
                self.client.provider()
            }

            async fn health_check(&self) -> Result<(), meerkat_client::LlmError> {
                self.client.health_check().await
            }

            fn project_replay_messages(
                &self,
                messages: &[meerkat_core::Message],
            ) -> Result<Vec<meerkat_core::Message>, meerkat_client::LlmError> {
                self.client.project_replay_messages(messages)
            }

            fn stream<'a>(
                &'a self,
                request: &'a meerkat_client::LlmRequest,
            ) -> meerkat_client::types::LlmStream<'a> {
                self.rows
                    .lock()
                    .unwrap()
                    .extend(request.messages.iter().map(|message| match message {
                        meerkat_core::Message::User(user)
                            if user.transcript_role
                                == meerkat_core::types::TranscriptUserRole::InjectedContext =>
                        {
                            Some(user.text_content())
                        }
                        _ => None,
                    }));
                self.client.stream(request)
            }
        }

        type Service = PersistentSessionService<FactoryAgentBuilder>;
        const WORDS: &str = "  Preserve the release notes.\nCheck café labels.  ";

        fn slot() -> InstructionSlot {
            InstructionSlot {
                namespace: InstructionNamespace::new("release").unwrap(),
                key: InstructionKey::new("notes").unwrap(),
            }
        }

        fn original_message(
            id: &SessionId,
            speaker: WorkOwnerKey,
            message_id: &str,
        ) -> WorkInstructionOrigin {
            WorkInstructionOrigin {
                session_id: id.clone(),
                instruction: InstructionActiveRef {
                    namespace: slot().namespace,
                    key: slot().key,
                    revision: InstructionRevision::new(1).unwrap(),
                    content_sha256: InstructionContentDigest::for_body(WORDS),
                    body_bytes: WORDS.len() as u64,
                },
                speaker,
                channel: "private-release-inbox".into(),
                message_id: message_id.into(),
                message_revision: "edit-2".into(),
                authored_at: "2026-09-11T13:28:05.127Z".parse().unwrap(),
                words: WORDS.into(),
            }
        }

        async fn record(
            service: &Arc<Service>,
            id: &SessionId,
            revision: u64,
            words: Option<&str>,
        ) {
            let change = match words {
                Some(body) => SessionInstructionChange::Activate {
                    body: body.to_owned(),
                    content_sha256: None,
                },
                None => SessionInstructionChange::Revoke,
            };
            let receipt = service
                .clone()
                .set_session_instruction(
                    id,
                    SessionInstructionWrite {
                        slot: slot(),
                        revision: InstructionRevision::new(revision).unwrap(),
                        change,
                    },
                )
                .await
                .expect("commit the session-owned target");
            assert_eq!(receipt.disposition, InstructionWriteDisposition::Recorded);
        }

        const REALM: &str = "restart-realm";
        const PARAPHRASE: &str = "Keep the wording and verify the labels.";

        fn scope() -> WorkDecisionScope {
            WorkDecisionScope::new([WorkDecisionTopic::new("release.cut").unwrap()]).unwrap()
        }

        // The same synthetic release-chair declaration used in the register rows.
        // Only one party, item and scope stand on it. The chair can be a
        // host principal or one specific seated member.
        struct Chair {
            left: std::sync::atomic::AtomicBool,
            party: WorkOrderParty,
            item: WorkItemId,
        }

        #[async_trait::async_trait]
        impl WorkRegisterHostFacts for Chair {
            async fn member_seat(&self, key: &WorkOwnerKey) -> WorkRegisterSeatAnswer {
                if self.left.load(std::sync::atomic::Ordering::Relaxed) {
                    return WorkRegisterSeatAnswer::NotSeated;
                }
                match self.party.seat() {
                    Some(seat) if self.party.owner_key() == Some(key) => {
                        WorkRegisterSeatAnswer::Seated(seat)
                    }
                    _ => WorkRegisterSeatAnswer::NotSeated,
                }
            }

            async fn decision_grant(
                &self,
                party: &WorkOrderParty,
                item: &WorkItemId,
                requested: &WorkDecisionScope,
            ) -> WorkDecisionGrantAnswer {
                if party != &self.party || item != &self.item || requested != &scope() {
                    return WorkDecisionGrantAnswer::NotGranted;
                }
                WorkDecisionGrantAnswer::Granted(WorkDecisionGrant::new(
                    WorkGrantRef::new("grant-release-chair").unwrap(),
                    WorkGrantSource::host_declaration("mob-definition/alpha").unwrap(),
                ))
            }

            async fn succession(
                &self,
                _: &WorkItemId,
                _: &WorkOrderParty,
                _: &WorkOrderParty,
            ) -> WorkSuccessionAnswer {
                WorkSuccessionAnswer::DoesNotSucceed
            }

            async fn use_succession(
                &self,
                _: &WorkItemId,
                _: &WorkOrderParty,
                _: &WorkOrderParty,
                _: u64,
            ) -> WorkSuccessionUseAnswer {
                WorkSuccessionUseAnswer::NotServed
            }

            fn commit_while_current(
                &self,
                _: &[WorkRegisterHostAnswer],
                commit: &mut dyn FnMut(),
            ) -> WorkOrderHoldAnswer {
                // The fixture's one declaration is immutable for the whole test.
                commit();
                WorkOrderHoldAnswer::Held
            }
        }

        // The host keeps its permissions and optional original message outside
        // the session and register. It serializes its writes and reads.
        #[derive(Clone)]
        struct Owner {
            session: SessionId,
            responsibility: WorkResponsibilityId,
            share: Option<WorkOwnerKey>,
            read: Option<(WorkOwnerKey, WorkProposalId)>,
            message: Option<WorkInstructionOrigin>,
            validity: WorkInstructionValidity,
        }

        // The archive authorizes one reader and proposal independently of
        // the current session. It cannot supply a live citation.
        struct Archive<'a> {
            reader: &'a WorkOwnerKey,
            responsibility: &'a WorkResponsibilityId,
            proposal: &'a WorkProposalId,
            message: Option<&'a WorkInstructionOrigin>,
        }

        impl meerkat::WorkInstructionHistory for Archive<'_> {
            fn original_for_history(
                &self,
                principal: &WorkOwnerKey,
                realm: &str,
                namespace: &WorkNamespace,
                responsibility: &WorkResponsibilityId,
                proposal: &WorkProposalId,
            ) -> Option<WorkInstructionOrigin> {
                if principal != self.reader
                    || realm != REALM
                    || namespace != &WorkNamespace::default()
                    || responsibility != self.responsibility
                    || proposal != self.proposal
                {
                    return None;
                }
                self.message.cloned()
            }
        }

        struct Current {
            owner: Owner,
            document: Session,
        }

        impl WorkInstructionSource for Current {
            fn for_proposal(
                &self,
                principal: &WorkOwnerKey,
                realm: &str,
                namespace: &WorkNamespace,
                responsibility: &WorkResponsibilityId,
                requested: &WorkDecisionScope,
                source: &InstructionSlot,
            ) -> Option<&Session> {
                (self.owner.share.as_ref() == Some(principal)
                    && requested == &scope()
                    && realm == REALM
                    && namespace == &WorkNamespace::default()
                    && responsibility == &self.owner.responsibility
                    && source == &slot())
                    .then_some(&self.document)
            }

            fn for_citation(
                &self,
                principal: &WorkOwnerKey,
                realm: &str,
                namespace: &WorkNamespace,
                responsibility: &WorkResponsibilityId,
                proposal: &WorkProposalId,
                source: &InstructionSlot,
            ) -> Option<&Session> {
                let (reader, allowed) = self.owner.read.as_ref()?;
                (principal == reader
                    && proposal == allowed
                    && realm == REALM
                    && namespace == &WorkNamespace::default()
                    && responsibility == &self.owner.responsibility
                    && source == &slot())
                    .then_some(&self.document)
            }

            fn original_message(
                &self,
                request: &WorkInstructionOriginRequest<'_>,
            ) -> Option<WorkInstructionOrigin> {
                let message = self.owner.message.as_ref()?;
                let allowed =
                    match request.proposal {
                        Some(proposal) => self.owner.read.as_ref().is_some_and(|(reader, id)| {
                            reader == request.principal && id == proposal
                        }),
                        None => self.owner.share.as_ref() == Some(request.principal),
                    };
                (allowed
                    && request.realm_id == REALM
                    && request.namespace == &WorkNamespace::default()
                    && request.responsibility == &self.owner.responsibility
                    && request.session_id == &message.session_id
                    && request.instruction == &message.instruction)
                    .then(|| message.clone())
            }

            fn citation_validity(
                &self,
                request: &WorkInstructionOriginRequest<'_>,
            ) -> WorkInstructionValidity {
                // This host sets an external deadline or withdrawal only
                // for the exact revision whose original it still holds.
                if self.owner.validity != WorkInstructionValidity::Current {
                    assert!(request.proposal.is_some());
                    assert!(self.original_message(request).is_some());
                }
                self.owner.validity
            }
        }

        // A service that remains bound across calls must reopen the
        // committed session every time, even if its read policy is fixed.
        struct SourceReader {
            owner: Mutex<Owner>,
            service: Arc<Service>,
        }

        #[async_trait::async_trait]
        impl meerkat_workgraph::WorkInstructionReader for SourceReader {
            async fn open(
                &self,
                principal: &WorkOwnerKey,
                realm: &str,
                namespace: &WorkNamespace,
                responsibility: &WorkResponsibilityId,
                proposal: &WorkProposalId,
                source: &InstructionSlot,
            ) -> Option<Arc<dyn WorkInstructionSource + Send>> {
                let owner = self.owner.lock().unwrap().clone();
                let current = owner.current(&self.service).await;
                current.for_citation(
                    principal,
                    realm,
                    namespace,
                    responsibility,
                    proposal,
                    source,
                )?;
                Some(Arc::new(current))
            }
        }

        impl Owner {
            // Use the same verified committed document read as instruction status.
            // Never retain it across calls, or assemble one from status fields.
            async fn current(&self, service: &Service) -> Current {
                let document = service
                    .load_committed_session_tolerating_tail(&self.session)
                    .await
                    .expect("verified committed read")
                    .expect("the host's session");
                assert_eq!(document.id(), &self.session);
                Current {
                    owner: self.clone(),
                    document,
                }
            }

            async fn propose(
                &self,
                service: &Service,
                writer: &WorkRegisterService,
                version: u64,
                key: &str,
            ) -> Result<WorkRegisterOutcome, CitationError> {
                writer
                    .propose_operator_instruction(
                        WorkAdmissionKey::new(key).unwrap(),
                        self.responsibility.clone(),
                        version,
                        scope(),
                        &self.current(service).await,
                        &slot(),
                    )
                    .await
            }

            async fn cite(
                &self,
                service: &Service,
                reader: &WorkRegisterService,
                proposal: &WorkProposalId,
            ) -> Result<WorkInstructionCitation, CitationError> {
                reader
                    .cite_operator_instruction(
                        &self.current(service).await,
                        &slot(),
                        &self.responsibility,
                        proposal,
                    )
                    .await
            }

            async fn check_context(
                &self,
                service: &Service,
                reader: &WorkRegisterService,
                proposal: &WorkProposalId,
                ruling: &WorkRulingId,
                work: &WorkItemId,
            ) -> Result<meerkat_core::lifecycle::TurnRequestContext, CitationError> {
                let scope = scope();
                let context = reader
                    .operator_instruction_context(
                        &self.current(service).await,
                        &WorkInstructionContextRequest {
                            session: &self.session,
                            slot: &slot(),
                            responsibility: &self.responsibility,
                            proposal,
                            ruling,
                            work,
                            topic: scope.topics().next().unwrap(),
                        },
                    )
                    .await?;
                let metadata: serde_json::Value = serde_json::from_str(context.as_str()).unwrap();
                assert_eq!(metadata["ruling_id"], serde_json::json!(ruling));
                assert_eq!(metadata["original_speaker"], "unavailable");
                assert_eq!(metadata["grants_permission"], false);
                // The request carries a reference. Source words and the
                // reviewer's interpretation stay behind the citation read.
                for line in WORDS.lines().chain([PARAPHRASE]) {
                    assert!(!context.as_str().contains(line.trim()));
                }
                if let Some(message) = &self.message {
                    for private in [
                        &message.speaker.id,
                        &message.channel,
                        &message.message_id,
                        &message.message_revision,
                    ] {
                        assert!(!context.as_str().contains(private));
                    }
                }
                Ok(context)
            }
        }

        fn committed(outcome: WorkRegisterOutcome) -> WorkRegisterReceipt {
            let WorkRegisterOutcome::Committed { receipt, .. } = outcome else {
                panic!("expected a new register step, got {outcome:?}");
            };
            receipt
        }

        async fn submit(
            actor: &WorkRegisterService,
            key: &str,
            input: WorkRegisterInput,
        ) -> WorkRegisterReceipt {
            committed(
                actor
                    .input(WorkRegisterRequest::new(
                        WorkAdmissionKey::new(key).unwrap(),
                        input,
                    ))
                    .await
                    .unwrap(),
            )
        }

        fn open_register(root: &std::path::Path) -> (WorkGraphService, WorkRegisterService) {
            let path = meerkat_store::realm_paths_in(root, REALM)
                .root
                .join("workgraph.sqlite3");
            let store = Arc::new(SqliteWorkGraphStore::open(path).unwrap());
            let graph =
                WorkGraphService::with_scope(store.clone(), REALM, WorkNamespace::default());
            let register = WorkRegisterService::new(graph.clone(), store);
            (graph, register)
        }

        async fn open_responsibility(
            graph: &WorkGraphService,
            register: WorkRegisterService,
            proposer: &WorkActor,
            reader: &WorkActor,
            chair: &WorkActor,
        ) -> (WorkRegisterService, WorkRegisterReceipt) {
            let item = graph
                .create(CreateWorkItemRequest {
                    title: "Release notes".to_owned(),
                    ..Default::default()
                })
                .await
                .unwrap();
            let held = graph
                .claim(ClaimWorkItemRequest {
                    id: item.id,
                    expected_revision: item.revision,
                    owner: WorkOwner::new(proposer.owner_key().unwrap().clone()),
                    namespace: None,
                    realm_id: None,
                    lease_seconds: None,
                    lease_expires_at: None,
                })
                .await
                .unwrap();
            let register = register.with_host_facts(Arc::new(Chair {
                left: false.into(),
                party: chair.party().clone(),
                item: held.id.clone(),
            }));
            let writer = register.clone().bound_to(proposer.clone());
            let opened = submit(&writer, "open", WorkRegisterInput::open(held.id)).await;
            let id = opened.responsibility_id;
            let named = submit(
                &writer,
                "consult",
                WorkRegisterInput::name(
                    id.clone(),
                    opened.responsibility_version,
                    reader.party().designation(),
                    WorkParticipantRole::Consulted,
                ),
            )
            .await;
            let bound = submit(
                &writer,
                "bind",
                WorkRegisterInput::bind_decider(
                    id,
                    named.responsibility_version,
                    chair.party().designation(),
                    scope(),
                ),
            )
            .await;
            (register, bound)
        }

        async fn approve(
            chair: &WorkRegisterService,
            key: &str,
            version: &WorkRegisterReceipt,
            proposal: &WorkProposalId,
        ) -> WorkRegisterReceipt {
            submit(
                chair,
                key,
                WorkRegisterInput::rule(
                    version.responsibility_id.clone(),
                    version.responsibility_version,
                    proposal.clone(),
                    WorkVerdict::Approved,
                    PARAPHRASE,
                ),
            )
            .await
        }

        /// Two people independently send identical words. Even the applied
        /// slot and revision match. A fresh host must keep each source paired
        /// with its own decision after an agent supersedes the first ruling.
        #[test]
        fn instruction_origins_survive_replacement_across_processes() {
            super::run_process_phases(
                "tests::instruction_citation::instruction_origins_process_child",
            );
        }

        #[tokio::test]
        async fn instruction_origins_process_child() {
            use meerkat_workgraph::{
                WorkDecisionCertainty, WorkDecisionDuration, WorkDecisionInterpretation,
                WorkDecisionStrength, WorkMemberSeat,
            };
            let Some((phase, root)) = super::process_child_phase() else {
                return;
            };
            let ids = root.join("instruction-source-ids");
            let (service, machine) = build_service(&root).await;
            let (graph, register) = open_register(&root);
            let principal = |name: &str| {
                WorkActor::host_principal(WorkOwnerKey::principal(name).unwrap()).unwrap()
            };
            let proposer = principal("release-office");
            let reader = principal("proofreader");
            let chair = WorkActor::mob_member(
                WorkOwnerKey::mob_agent("alpha", "chair").unwrap(),
                WorkMemberSeat::new("0190a7c8-1111-4222-8333-444455556666".parse().unwrap(), 5),
            )
            .unwrap();
            let source = |session: &SessionId, name: &str| {
                original_message(session, WorkOwnerKey::principal(name).unwrap(), name)
            };
            let interpretation = WorkDecisionInterpretation {
                quote: "Check café labels.".into(),
                strength: WorkDecisionStrength::Request,
                certainty: WorkDecisionCertainty::Medium,
                duration: WorkDecisionDuration::Once,
                context: "Reviewing this release.".into(),
            };
            if phase == "write" {
                let (register, mut receipt) =
                    open_responsibility(&graph, register, &proposer, &reader, &chair).await;
                let writer = register.clone().bound_to(proposer.clone());
                let decider = register.bound_to(chair);
                let mut sources = Vec::new();
                for (author, reason) in
                    [("editor", "First review."), ("publisher", "Final review.")]
                {
                    let session = Session::new();
                    let id = session.id().clone();
                    materialize(&service, &machine, session).await;
                    let owner = Owner {
                        session: id.clone(),
                        responsibility: receipt.responsibility_id.clone(),
                        share: proposer.owner_key().cloned(),
                        read: None,
                        message: Some(source(&id, author)),
                        validity: WorkInstructionValidity::Current,
                    };
                    record(&service, &id, 1, Some(WORDS)).await;
                    run_prompt(&machine, &id, "Review the release.").await;
                    let proposed = committed(
                        owner
                            .propose(&service, &writer, receipt.responsibility_version, author)
                            .await
                            .unwrap(),
                    );
                    let proposal = proposed.proposal_id.unwrap();
                    let answered = submit(
                        &decider,
                        &format!("answer-{author}"),
                        WorkRegisterInput::answer(
                            owner.responsibility.clone(),
                            proposed.responsibility_version,
                            proposal.clone(),
                            PARAPHRASE,
                        )
                        .with_interpretation(interpretation.clone()),
                    )
                    .await;
                    let mut rule = WorkRegisterInput::rule(
                        owner.responsibility,
                        answered.responsibility_version,
                        proposal.clone(),
                        WorkVerdict::Approved,
                        PARAPHRASE,
                    )
                    .with_reason(reason);
                    if let Some(previous) = receipt.ruling_id {
                        rule = rule.superseding(previous);
                    }
                    receipt = submit(&decider, &format!("rule-{author}"), rule).await;
                    sources.push((id, proposal, receipt.ruling_id.clone().unwrap()));
                }
                // Only opaque IDs cross processes. No document, register
                // snapshot, or host authority is carried into the new host.
                std::fs::write(
                    ids,
                    serde_json::to_vec(&(receipt.responsibility_id, sources)).unwrap(),
                )
                .unwrap();
                return;
            }
            assert_eq!(phase, "read");
            type Ids = (SessionId, WorkProposalId, WorkRulingId);
            let (responsibility, [(old, first, prior), (session, proposal, ruling)]): (
                WorkResponsibilityId,
                [Ids; 2],
            ) = serde_json::from_slice(&std::fs::read(ids).unwrap()).unwrap();
            assert_ne!(old, session);
            let reviewer = register.bound_to(reader.clone());
            let history = reviewer.readback(&responsibility).await.unwrap();
            let trace = history.decision_trace_by_id(&prior).unwrap();
            assert_eq!(trace.decision.ruling.superseded_by.as_ref(), Some(&ruling));
            assert_eq!(
                trace.decision.ruling.reason.as_deref(),
                Some("First review.")
            );
            assert_eq!(trace.proposal.unwrap().id, first);
            let first_message = source(&old, "editor");
            let archive = Archive {
                reader: reader.owner_key().unwrap(),
                responsibility: &responsibility,
                proposal: &first,
                message: Some(&first_message),
            };
            assert_eq!(
                reviewer
                    .historical_instruction_origin(&archive, &responsibility, &first)
                    .await
                    .unwrap(),
                first_message
            );
            let mut owner = Owner {
                session: old,
                responsibility: responsibility.clone(),
                share: None,
                read: Some((reader.owner_key().unwrap().clone(), first.clone())),
                message: Some(first_message.clone()),
                validity: WorkInstructionValidity::Current,
            };
            assert!(matches!(
                owner.cite(&service, &reviewer, &first).await,
                Err(CitationError::NotApproved)
            ));

            // Neither the real prior session nor the old speaker on the
            // correct session can vouch for the second proposal.
            owner.read = Some((reader.owner_key().unwrap().clone(), proposal.clone()));
            let current = source(&session, "publisher");
            owner.message = Some(WorkInstructionOrigin {
                session_id: owner.session.clone(),
                ..current.clone()
            });
            assert!(matches!(
                owner.cite(&service, &reviewer, &proposal).await,
                Err(CitationError::Unrelated)
            ));
            owner.session = session;
            owner.message = Some(WorkInstructionOrigin {
                speaker: first_message.speaker,
                ..current.clone()
            });
            assert!(matches!(
                owner.cite(&service, &reviewer, &proposal).await,
                Err(CitationError::Unrelated)
            ));

            // Resume and persist another turn before the positive read.
            // The historical proof must come from the reopened register,
            // even if the runtime has just rebuilt the session.
            let recovered = service
                .load_authoritative_session(&owner.session)
                .await
                .unwrap()
                .unwrap();
            materialize(&service, &machine, recovered).await;
            run_prompt(&machine, &owner.session, "Continue after restart.").await;
            owner.message = Some(current.clone());
            let (citation, origin) = reviewer
                .cite_operator_instruction_with_origin(
                    &owner.current(&service).await,
                    &slot(),
                    &responsibility,
                    &proposal,
                )
                .await
                .unwrap();
            assert_eq!(origin.as_ref(), Some(&current));
            assert_eq!(citation.words(), WORDS);
            assert_eq!(citation.proposed_by(), &proposer.record());
            assert_eq!(
                citation.original_speaker(),
                WorkInstructionSpeaker::Unavailable
            );
            let [answer] = citation.answers() else {
                panic!("one attributed reading")
            };
            assert_eq!(answer.by, chair.record());
            assert_eq!(answer.interpretation.as_ref(), Some(&interpretation));
            let approval = citation.approval();
            assert_eq!(approval.id, ruling);
            assert_eq!(approval.supersedes.as_ref(), Some(&prior));
            assert_eq!(approval.decider, chair.record());
            assert_eq!(approval.reason.as_deref(), Some("Final review."));
            assert_eq!(approval.scope, scope());
            assert_eq!(approval.affects, [history.responsibility.work]);
            assert_eq!(
                approval.grant,
                WorkDecisionGrant::new(
                    WorkGrantRef::new("grant-release-chair").unwrap(),
                    WorkGrantSource::host_declaration("mob-definition/alpha").unwrap(),
                )
            );
            stand_down(&service, &machine).await;
            #[cfg(feature = "session-compaction")]
            Box::pin(check_replacement_digest(
                &root,
                &chair,
                &owner.session,
                &approval.affects[0],
                &ruling,
            ))
            .await;
        }

        // The original source stays with its session. The same participant in
        // a new session can still find the ruling through the reopened register.
        #[cfg(feature = "session-compaction")]
        async fn check_replacement_digest(
            root: &std::path::Path,
            chair: &WorkActor,
            original: &SessionId,
            work: &WorkItemId,
            ruling: &WorkRulingId,
        ) {
            use meerkat::surface::{PersistentRuntimeExecutor, WorkDecisionDigestSelection};
            use meerkat_core::{TranscriptRewriteSemantic, lifecycle::InputId};
            let observer = Arc::new(RequestObserver {
                client: super::TestClient::for_provider(meerkat_core::Provider::OpenAI),
                rows: Mutex::default(),
            });
            let (service, machine) = super::build_service_with_client(
                root,
                meerkat_store::RealmBackend::Sqlite,
                observer.clone(),
            )
            .await;
            let session = Session::new();
            let id = session.id().clone();
            assert_ne!(&id, original);
            let (_, register) = open_register(root);
            let register = register.bound_to(chair.clone());
            let host = Arc::new(Chair {
                left: false.into(),
                party: chair.party().clone(),
                item: work.clone(),
            });
            let seated = register.with_host_facts(host.clone());
            let selected = Arc::new(Mutex::new(None::<(InputId, WorkDecisionDigestSelection)>));
            let next = selected.clone();
            let sessions = service.clone();
            let runtime = machine.clone();
            Box::pin(super::materialize_session(
                &service,
                &machine,
                session,
                super::create_request(),
                move |session_id| {
                    let executor =
                        PersistentRuntimeExecutor::new(sessions, runtime, session_id.clone());
                    Box::new(
                        executor.with_decision_digest_selector(move |destination, input| {
                            let (expected, selection) = next.lock().unwrap().take()?;
                            assert_eq!(destination, &session_id);
                            assert_eq!(input, &expected);
                            Some(selection)
                        }),
                    )
                },
            ))
            .await
            .unwrap();
            let select = |reader: WorkRegisterService, topic: &str| {
                observer.rows.lock().unwrap().clear();
                let input = super::PromptInput::new("Check the release decision.", None);
                *selected.lock().unwrap() = Some((
                    input.header.id.clone(),
                    WorkDecisionDigestSelection {
                        register: reader,
                        work: work.clone(),
                        topic: WorkDecisionTopic::new(topic).unwrap(),
                    },
                ));
                input
            };
            let observed = || {
                assert!(selected.lock().unwrap().is_none());
                let rows = observer.rows.lock().unwrap();
                assert!(!rows.is_empty());
                rows.iter()
                    .flatten()
                    .filter(|s| s.contains("workgraph_register_snapshot"))
                    .cloned()
                    .collect::<Vec<_>>()
            };
            for compact in [false, true] {
                if compact {
                    assert_eq!(
                        machine.request_compaction(&id).await.unwrap(),
                        meerkat_runtime::CompactionRequestReceipt::Requested,
                    );
                }
                super::run_prompt_input(&machine, &id, select(seated.clone(), "release.cut")).await;
                let rows = observed();
                let [digest] = rows.as_slice() else {
                    panic!("expected one request-only digest, got {rows:?}")
                };
                assert_eq!(
                    observer.rows.lock().unwrap().last().unwrap().as_ref(),
                    Some(digest)
                );
                assert!(digest.len() <= 2048);
                let json: serde_json::Value = serde_json::from_str(digest).unwrap();
                assert_eq!(json["matched"], 1);
                assert_eq!(json["operative"][0]["ruling_id"], serde_json::json!(ruling));
                assert_eq!(
                    json["operative"][0]["decider"],
                    serde_json::json!(chair.record())
                );
                assert_eq!(json["original_speaker"], "unavailable");
                assert_eq!(json["grants_permission"], false);
                for private in ["Check café", PARAPHRASE, "Final review.", "publisher"] {
                    assert!(!digest.contains(private));
                }
                let document = service
                    .load_committed_session_tolerating_tail(&id)
                    .await
                    .unwrap()
                    .unwrap();
                assert!(
                    !super::user_texts(&document)
                        .iter()
                        .any(|t| t.contains("workgraph_register_snapshot"))
                );
                if compact {
                    let history = document.transcript_history_state().unwrap().unwrap();
                    assert!(history.commits().any(|commit| commit.selection.semantic()
                        == TranscriptRewriteSemantic::Compaction));
                }
            }
            // The same binding and action must not reuse a previous digest
            // once the host reports that the member has left its seat.
            host.left.store(true, std::sync::atomic::Ordering::Relaxed);
            super::run_prompt_input(&machine, &id, select(seated.clone(), "release.cut")).await;
            assert!(observed().is_empty());
            host.left.store(false, std::sync::atomic::Ordering::Relaxed);
            super::run_prompt_input(&machine, &id, select(seated, "release.other")).await;
            assert!(observed().is_empty());
            stand_down(&service, &machine).await;
        }

        #[tokio::test]
        async fn operator_instruction_citation_requires_current_committed_session() {
            check_restart(None, false).await;
        }

        #[tokio::test]
        async fn operator_instruction_citation_requires_current_committed_session_with_origin() {
            check_restart(
                Some(WorkOwnerKey::principal("release-author").unwrap()),
                false,
            )
            .await;
        }

        #[cfg(feature = "session-compaction")]
        #[tokio::test]
        async fn operator_instruction_citation_requires_current_committed_session_by_action() {
            check_restart(
                Some(WorkOwnerKey::principal("release-author").unwrap()),
                true,
            )
            .await;
        }

        async fn check_restart(author: Option<WorkOwnerKey>, by_action: bool) {
            #[cfg(not(feature = "session-compaction"))]
            let _ = by_action;
            let temp = tempfile::tempdir().unwrap();
            let principal = |name: &str| {
                WorkActor::host_principal(WorkOwnerKey::principal(name).unwrap()).unwrap()
            };
            let proposer = principal("release-office");
            let reader = principal("proofreader");
            let chair = principal("chair");
            let (mut owner, proposal, ruling) = {
                #[cfg(feature = "session-compaction")]
                let observer = Arc::new(RequestObserver {
                    client: super::TestClient::for_provider(meerkat_core::Provider::OpenAI),
                    rows: Mutex::default(),
                });
                #[cfg(feature = "session-compaction")]
                let (service, machine) = super::build_service_with_client(
                    temp.path(),
                    meerkat_store::RealmBackend::Sqlite,
                    observer.clone(),
                )
                .await;
                #[cfg(not(feature = "session-compaction"))]
                let (service, machine) = build_service(temp.path()).await;
                let session = Session::new();
                let id = session.id().clone();
                #[cfg(not(feature = "session-compaction"))]
                materialize(&service, &machine, session).await;
                #[cfg(feature = "session-compaction")]
                let selected = {
                    use meerkat::surface::{PersistentRuntimeExecutor, WorkInstructionSelection};
                    use meerkat_core::lifecycle::InputId;

                    let selected =
                        Arc::new(Mutex::new(None::<(InputId, WorkInstructionSelection)>));
                    let next = selected.clone();
                    let sessions = service.clone();
                    let runtime = machine.clone();
                    Box::pin(super::materialize_session(
                        &service,
                        &machine,
                        session,
                        super::create_request(),
                        move |session_id| {
                            let executor = PersistentRuntimeExecutor::new(
                                sessions,
                                runtime,
                                session_id.clone(),
                            );
                            let select =
                                move |destination: &meerkat::SessionId, input: &InputId| {
                                    let (expected, selection) = next.lock().unwrap().take()?;
                                    assert_eq!(destination, &session_id);
                                    assert_eq!(input, &expected);
                                    Some(selection)
                                };
                            if by_action {
                                Box::new(executor.with_instruction_action_selector(
                                    move |session, input| {
                                        let action = select(session, input)?;
                                        Some(meerkat::surface::WorkInstructionAction {
                                            register: action.register,
                                            slot: action.slot,
                                            work: action.work,
                                            topic: action.topic,
                                        })
                                    },
                                ))
                            } else {
                                Box::new(executor.with_instruction_selector(select))
                            }
                        },
                    ))
                    .await
                    .expect("materialize with the host's instruction selector");
                    selected
                };
                // The host binds its authenticated message at the original
                // write, before the session has a transcript to compact.
                let message =
                    author.map(|speaker| original_message(&id, speaker, "release-notes-417"));
                record(&service, &id, 1, Some(WORDS)).await;
                let pending = service.read_session_instructions(&id).await.unwrap();
                assert!(pending.effective.is_empty());
                run_prompt(&machine, &id, "Review the release.").await;

                let (graph, register) = open_register(temp.path());
                let (register, bound) =
                    open_responsibility(&graph, register, &proposer, &reader, &chair).await;
                let writer = register.clone().bound_to(proposer.clone());
                let reviewer = register.clone().bound_to(reader.clone());
                let mut owner = Owner {
                    session: id,
                    responsibility: bound.responsibility_id,
                    share: None,
                    read: None,
                    message,
                    validity: WorkInstructionValidity::Current,
                };
                let version = bound.responsibility_version;
                // Register participation alone does not authorize sharing. The same
                // key and version must still commit after the owner allows it.
                assert!(matches!(
                    owner.propose(&service, &writer, version, "source").await,
                    Err(CitationError::Unavailable)
                ));
                owner.share = proposer.owner_key().cloned();
                let proposed = committed(
                    owner
                        .propose(&service, &writer, version, "source")
                        .await
                        .unwrap(),
                );
                let proposal = proposed.proposal_id.unwrap();
                let answered = submit(
                    &reviewer,
                    "answer",
                    WorkRegisterInput::answer(
                        owner.responsibility.clone(),
                        proposed.responsibility_version,
                        proposal.clone(),
                        PARAPHRASE,
                    ),
                )
                .await;
                owner.read = Some((reader.owner_key().unwrap().clone(), proposal.clone()));
                assert!(matches!(
                    owner.cite(&service, &reviewer, &proposal).await,
                    Err(CitationError::NotApproved)
                ));
                let ruled = approve(
                    &register.bound_to(chair.clone()),
                    "rule",
                    &answered,
                    &proposal,
                )
                .await;

                #[cfg(feature = "session-compaction")]
                {
                    use meerkat_core::types::TranscriptUserRole;
                    use meerkat_core::{Message, TranscriptRewriteSemantic};
                    use meerkat_runtime::CompactionRequestReceipt;

                    let has_summary = |session: &Session| {
                        session.messages().iter().any(|message| {
                            matches!(message, Message::User(user)
                                if user.transcript_role == TranscriptUserRole::CompactionSummary)
                        })
                    };
                    let before = owner.cite(&service, &reviewer, &proposal).await.unwrap();
                    let context = owner
                        .check_context(
                            &service,
                            &reviewer,
                            &proposal,
                            ruled.ruling_id.as_ref().unwrap(),
                            &before.approval().affects[0],
                        )
                        .await
                        .unwrap();
                    assert!(!has_summary(&owner.current(&service).await.document));
                    assert_eq!(
                        machine.request_compaction(&owner.session).await.unwrap(),
                        CompactionRequestReceipt::Requested
                    );
                    let host = Arc::new(SourceReader {
                        owner: Mutex::new(owner.clone()),
                        service: service.clone(),
                    });
                    let selection = meerkat::surface::WorkInstructionSelection {
                        register: reviewer.clone().with_instruction_reader(host.clone()),
                        slot: slot(),
                        responsibility: owner.responsibility.clone(),
                        proposal: proposal.clone(),
                        ruling: ruled.ruling_id.clone().unwrap(),
                        work: before.approval().affects[0].clone(),
                        topic: WorkDecisionTopic::new("release.cut").unwrap(),
                    };
                    let select = |prompt: &str| {
                        let input = super::PromptInput::new(prompt, None);
                        *selected.lock().unwrap() =
                            Some((input.header.id.clone(), selection.clone()));
                        input
                    };
                    let input = select("Continue the review.");
                    super::run_prompt_input(&machine, &owner.session, input).await;
                    assert!(selected.lock().unwrap().is_none());
                    {
                        let rows = observer.rows.lock().unwrap();
                        assert_eq!(rows.last().unwrap().as_deref(), Some(context.as_str()));
                        assert_eq!(
                            rows.iter()
                                .flatten()
                                .filter(|t| t.as_str() == context.as_str())
                                .count(),
                            1
                        );
                    }

                    // A request alone is not proof that the live session compacted.
                    let compacted = owner.current(&service).await.document;
                    assert!(has_summary(&compacted));
                    assert!(
                        !super::user_texts(&compacted)
                            .iter()
                            .any(|text| text.contains(context.as_str()))
                    );
                    let history = compacted.transcript_history_state().unwrap().unwrap();
                    assert!(history.commits().any(|commit| {
                        commit.selection.semantic() == TranscriptRewriteSemantic::Compaction
                    }));
                    let after = owner.cite(&service, &reviewer, &proposal).await.unwrap();
                    assert_eq!(after, before);
                    assert_eq!(after.instruction().revision.get(), 1);
                    assert_eq!(after.words(), WORDS);
                    assert_eq!(Some(&after.approval().id), ruled.ruling_id.as_ref());
                    let refreshed = owner
                        .check_context(
                            &service,
                            &reviewer,
                            &proposal,
                            &after.approval().id,
                            &after.approval().affects[0],
                        )
                        .await
                        .unwrap();
                    assert_eq!(refreshed, context);
                    owner.read = None;
                    assert!(matches!(
                        owner.cite(&service, &reviewer, &proposal).await,
                        Err(CitationError::Unavailable)
                    ));
                    // The host still selects this ruling for a new input, but
                    // its reader can no longer disclose the instruction.
                    host.owner.lock().unwrap().read = None;
                    observer.rows.lock().unwrap().clear();
                    let input = select("Review again.");
                    super::run_prompt_input(&machine, &owner.session, input).await;
                    assert!(selected.lock().unwrap().is_none());
                    let rows = observer.rows.lock().unwrap();
                    assert!(!rows.is_empty());
                    assert!(
                        !rows
                            .iter()
                            .flatten()
                            .any(|row| row.contains(context.as_str()))
                    );
                }
                stand_down(&service, &machine).await;
                (owner, proposal, ruled.ruling_id.unwrap())
            };

            // No service, document or register handle crosses the restart. The
            // reader must obtain a current source even for an operative ruling.
            let (service, machine) = build_service(temp.path()).await;
            let (_, register) = open_register(temp.path());
            let reviewer = register.clone().bound_to(reader.clone());
            let writer = register.clone().bound_to(proposer.clone());
            let applied = service
                .read_session_instructions(&owner.session)
                .await
                .unwrap();
            let entry = applied.effective.slot(&slot()).unwrap();
            assert_eq!(entry.body(), Some(WORDS));
            let before = reviewer.readback(&owner.responsibility).await.unwrap();
            owner.read = None;
            assert!(matches!(
                owner.cite(&service, &reviewer, &proposal).await,
                Err(CitationError::Unavailable)
            ));
            owner.read = Some((reader.owner_key().unwrap().clone(), proposal.clone()));
            let citation = owner.cite(&service, &reviewer, &proposal).await.unwrap();
            assert_eq!(citation.session_id(), &owner.session);
            assert_eq!(citation.instruction().revision, entry.revision());
            assert_eq!(
                Some(&citation.instruction().content_sha256),
                entry.content_sha256()
            );
            assert_eq!(citation.words(), WORDS);
            assert_eq!(
                citation.original_speaker(),
                WorkInstructionSpeaker::Unavailable
            );
            assert_eq!(citation.proposed_by(), &proposer.record());
            assert_eq!(citation.answers()[0].by, reader.record());
            assert_eq!(citation.answers()[0].text, PARAPHRASE);
            assert_eq!(citation.approval().id, ruling);
            assert_eq!(citation.approval().decider, chair.record());
            assert_eq!(citation.approval().statement, PARAPHRASE);
            assert_eq!(citation.approval().verdict, WorkVerdict::Approved);
            let work = &before.responsibility.work;
            let context = owner
                .check_context(&service, &reviewer, &proposal, &ruling, work)
                .await
                .unwrap();

            // Neither permission implies the other, and a past read buys no future read.
            let version = before.responsibility.version;
            assert!(matches!(
                owner.propose(&service, &reviewer, version, "reader").await,
                Err(CitationError::Unavailable)
            ));
            assert!(matches!(
                owner.cite(&service, &writer, &proposal).await,
                Err(CitationError::Unavailable)
            ));
            let allowed = owner.read.take();
            assert!(matches!(
                owner.cite(&service, &reviewer, &proposal).await,
                Err(CitationError::Unavailable)
            ));
            assert_eq!(
                reviewer.readback(&owner.responsibility).await.unwrap(),
                before
            );
            owner.read = allowed;
            assert_eq!(
                owner.cite(&service, &reviewer, &proposal).await.unwrap(),
                citation
            );

            let request = WorkInstructionContextRequest {
                session: &owner.session,
                slot: &slot(),
                responsibility: &owner.responsibility,
                proposal: &proposal,
                ruling: &ruling,
                work,
                topic: &WorkDecisionTopic::new("release.cut").unwrap(),
            };
            assert!(matches!(
                reviewer
                    .current_operator_instruction_context(&request)
                    .await,
                Err(CitationError::Unavailable)
            ));
            assert!(matches!(
                reviewer
                    .cite_current_operator_instruction_with_origin(
                        &slot(),
                        &owner.responsibility,
                        &proposal
                    )
                    .await,
                Err(CitationError::Unavailable)
            ));
            let host = Arc::new(SourceReader {
                owner: Mutex::new(owner.clone()),
                service: service.clone(),
            });
            let bound_reader = reviewer.clone().with_instruction_reader(host.clone());
            let (fresh, original) = bound_reader
                .cite_current_operator_instruction_with_origin(
                    &slot(),
                    &owner.responsibility,
                    &proposal,
                )
                .await
                .unwrap();
            assert_eq!(fresh, citation);
            assert_eq!(original, owner.message);
            assert_eq!(
                bound_reader
                    .cite_current_operator_instruction(&slot(), &owner.responsibility, &proposal)
                    .await
                    .unwrap(),
                citation,
            );
            assert_eq!(
                bound_reader
                    .current_operator_instruction_context(&request)
                    .await
                    .unwrap(),
                context
            );
            assert!(matches!(
                bound_reader
                    .current_operator_instruction_context(&WorkInstructionContextRequest {
                        session: &SessionId::new(),
                        ..request
                    })
                    .await,
                Err(CitationError::Unrelated)
            ));

            // Neither the session nor the approval changed. An earlier
            // successful citation must not outlive the host's evidence.
            if let Some(mut changed) = original {
                // The same reader must recheck the host on each request,
                // even with unchanged words, applied revision and approval.
                host.owner.lock().unwrap().validity =
                    WorkInstructionValidity::Until("2000-01-01T00:00:00Z".parse().unwrap());
                assert!(matches!(
                    bound_reader
                        .current_operator_instruction_context(&request)
                        .await,
                    Err(CitationError::Expired)
                ));
                host.owner.lock().unwrap().validity = WorkInstructionValidity::Withdrawn;
                assert!(matches!(
                    bound_reader
                        .current_operator_instruction_context(&request)
                        .await,
                    Err(CitationError::Withdrawn)
                ));
                let retained = host.owner.lock().unwrap().message.clone();
                let archive = Archive {
                    reader: reader.owner_key().unwrap(),
                    responsibility: &owner.responsibility,
                    proposal: &proposal,
                    message: retained.as_ref(),
                };
                assert_eq!(
                    reviewer
                        .historical_instruction_origin(&archive, &owner.responsibility, &proposal)
                        .await
                        .unwrap(),
                    changed
                );
                host.owner.lock().unwrap().validity = WorkInstructionValidity::Current;
                assert_eq!(
                    bound_reader
                        .current_operator_instruction_context(&request)
                        .await
                        .unwrap(),
                    context
                );

                changed.message_revision = "edit-3".into();
                for evidence in [Some(changed), None] {
                    host.owner.lock().unwrap().message = evidence;
                    assert!(matches!(
                        bound_reader
                            .cite_current_operator_instruction_with_origin(
                                &slot(),
                                &owner.responsibility,
                                &proposal
                            )
                            .await,
                        Err(CitationError::Unrelated)
                    ));
                }
                host.owner.lock().unwrap().message = owner.message.clone();
            }
            drop(host);
            // The dormant write invalidates the citation before the next run.
            // Applying the exact paraphrase in both answer and ruling cannot
            // transfer the original approval to the changed instruction.
            record(&service, &owner.session, 2, Some(PARAPHRASE)).await;
            assert!(matches!(
                bound_reader
                    .current_operator_instruction_context(&request)
                    .await,
                Err(CitationError::Unavailable)
            ));
            assert!(matches!(
                owner
                    .check_context(&service, &reviewer, &proposal, &ruling, work)
                    .await,
                Err(CitationError::Unavailable)
            ));
            assert!(matches!(
                bound_reader
                    .cite_current_operator_instruction(&slot(), &owner.responsibility, &proposal)
                    .await,
                Err(CitationError::Unavailable)
            ));
            drop(bound_reader);
            assert!(matches!(
                owner.cite(&service, &reviewer, &proposal).await,
                Err(CitationError::Unavailable)
            ));
            let resume = service
                .load_authoritative_session(&owner.session)
                .await
                .unwrap()
                .unwrap();
            materialize(&service, &machine, resume).await;
            run_prompt(&machine, &owner.session, "Review the change.").await;
            assert!(matches!(
                owner.cite(&service, &reviewer, &proposal).await,
                Err(CitationError::Unrelated)
            ));

            let revised = committed(
                owner
                    .propose(&service, &writer, version, "revision")
                    .await
                    .unwrap(),
            );
            let replacement = revised.proposal_id.as_ref().unwrap();
            assert_ne!(replacement, &proposal);
            owner.read = Some((reader.owner_key().unwrap().clone(), replacement.clone()));
            // The original ruling still stands, but only for its own proposal.
            let pending = reviewer.readback(&owner.responsibility).await.unwrap();
            assert!(
                pending
                    .operative
                    .iter()
                    .any(|row| { row.ruling.id == ruling && row.ruling.proposal == proposal })
            );
            assert!(matches!(
                owner.cite(&service, &reviewer, replacement).await,
                Err(CitationError::NotApproved)
            ));
            let decider = register
                .with_host_facts(Arc::new(Chair {
                    left: false.into(),
                    party: chair.party().clone(),
                    item: before.responsibility.work,
                }))
                .bound_to(chair);
            let second = approve(&decider, "second-rule", &revised, replacement).await;
            let cited = owner.cite(&service, &reviewer, replacement).await.unwrap();
            assert_eq!(cited.words(), PARAPHRASE);
            assert_ne!(cited.approval().id, ruling);
            assert_eq!(Some(&cited.approval().id), second.ruling_id.as_ref());
            assert_eq!(&cited.approval().proposal, replacement);

            // Approving an agent's paraphrase cannot transfer the old
            // message's author to a new instruction in the same slot.
            let (_, origin) = reviewer
                .cite_operator_instruction_with_origin(
                    &owner.current(&service).await,
                    &slot(),
                    &owner.responsibility,
                    replacement,
                )
                .await
                .unwrap();
            assert!(origin.is_none());

            // The target revokes the source before the next run applies the change.
            record(&service, &owner.session, 3, None).await;
            let withdrawal = service
                .read_session_instructions(&owner.session)
                .await
                .unwrap();
            let target = withdrawal.target.as_ref().unwrap().slot(&slot()).unwrap();
            assert_eq!(target.revision.get(), 3);
            assert_eq!(target.effect, InstructionEffect::Absent);
            let effective = withdrawal.effective.slot(&slot()).unwrap();
            assert_eq!(effective.revision().get(), 2);
            assert_eq!(effective.body(), Some(PARAPHRASE));
            assert!(matches!(
                owner.cite(&service, &reviewer, replacement).await,
                Err(CitationError::Unavailable)
            ));
            run_prompt(&machine, &owner.session, "Review after withdrawal.").await;
            let revoked = service
                .read_session_instructions(&owner.session)
                .await
                .unwrap();
            let effective = revoked.effective.slot(&slot()).unwrap();
            assert_eq!(effective.revision().get(), 3);
            assert_eq!(effective.effect(), InstructionEffect::Absent);
            assert_eq!(effective.body(), None);
            assert!(matches!(
                owner.cite(&service, &reviewer, replacement).await,
                Err(CitationError::Unavailable)
            ));
            if let Some(message) = &owner.message {
                let responsibility = &owner.responsibility;
                let mut archive = Archive {
                    reader: reader.owner_key().unwrap(),
                    responsibility,
                    proposal: &proposal,
                    message: Some(message),
                };
                let history = reviewer
                    .historical_instruction_origin(&archive, responsibility, &proposal)
                    .await
                    .unwrap();
                assert_eq!(&history, message);
                assert_eq!(history.words, WORDS);
                assert_eq!(history.instruction.revision.get(), 1);
                // Even the proposer needs the archive's permission.
                assert!(matches!(
                    writer
                        .historical_instruction_origin(&archive, responsibility, &proposal)
                        .await,
                    Err(CitationError::Unavailable)
                ));

                let mut edited = message.clone();
                edited.message_revision = "edit-3".into();
                archive.message = Some(&edited);
                assert!(matches!(
                    reviewer
                        .historical_instruction_origin(&archive, responsibility, &proposal)
                        .await,
                    Err(CitationError::Unrelated)
                ));
                archive.message = None;
                assert!(matches!(
                    reviewer
                        .historical_instruction_origin(&archive, responsibility, &proposal)
                        .await,
                    Err(CitationError::Unavailable)
                ));

                // The replacement was admitted without an origin. Matching
                // its words and revision later cannot add an author.
                let later = WorkInstructionOrigin {
                    instruction: cited.instruction().clone(),
                    words: cited.words().into(),
                    ..message.clone()
                };
                archive.proposal = replacement;
                archive.message = Some(&later);
                assert!(matches!(
                    reviewer
                        .historical_instruction_origin(&archive, responsibility, replacement)
                        .await,
                    Err(CitationError::Unrelated)
                ));

                // Allow the live source read too. Withdrawal still defeats it.
                owner.read = Some((reader.owner_key().unwrap().clone(), proposal.clone()));
                assert!(matches!(
                    owner.cite(&service, &reviewer, &proposal).await,
                    Err(CitationError::Unavailable)
                ));
            }
            stand_down(&service, &machine).await;
        }
    }

    /// Exact physical authority regression: changing persisted message bytes
    /// without advancing the store-issued head token must fail closed.
    ///
    /// Older releases normalized selected bookkeeping fields before comparing
    /// authority. With the 0.8.10 compatibility floor removed, a row carrying
    /// different bytes under the old token is corruption, even when the
    /// visible conversation text happens to be unchanged.
    #[tokio::test]
    async fn cold_restart_resume_refuses_rebookkept_persisted_row() {
        let temp = tempfile::tempdir().expect("tempdir");

        let session_id = {
            let (_manifest, persistence) = meerkat::open_realm_persistence_in(
                temp.path(),
                "restart-realm",
                Some(meerkat_store::RealmBackend::Sqlite),
                Some(meerkat_store::RealmOrigin::Explicit),
            )
            .await
            .expect("open realm persistence");
            let store = persistence.session_store();
            let factory = AgentFactory::new(temp.path().join("sessions"));
            let mut builder = FactoryAgentBuilder::new(factory, Config::default());
            builder.default_llm_client = Some(Arc::new(TestClient::for_provider(
                meerkat_core::Provider::OpenAI,
            )));
            let (service, adapter) = build_runtime_backed_service(builder, 4, persistence)
                .expect("compose the runtime-backed service");
            let (service, adapter) = (Arc::new(service), adapter);

            let session = Session::new();
            let session_id = session.id().clone();
            materialize(&service, &adapter, session).await;
            run_prompt(&adapter, &session_id, "first turn before restart").await;

            // Re-stamp the persisted row's construction bookkeeping while the
            // runtime-store snapshot keeps the original stamps: the same
            // conversation, divergent bookkeeping.
            let row = store
                .load(&session_id)
                .await
                .expect("load persisted row")
                .expect("row present");
            let mut value = serde_json::to_value(&row).expect("serialize row");
            let messages = value
                .get_mut("messages")
                .and_then(|messages| messages.as_array_mut())
                .expect("row carries a messages array");
            let mut restamped = 0usize;
            for message in messages.iter_mut() {
                let object = message.as_object_mut().expect("message object");
                if object.contains_key("created_at") {
                    object.insert(
                        "created_at".to_string(),
                        serde_json::json!("2001-01-01T00:00:00Z"),
                    );
                    restamped += 1;
                }
                if object.get("role").and_then(|role| role.as_str()) == Some("block_assistant") {
                    object.insert(
                        "identity".to_string(),
                        serde_json::json!({
                            "run_id": "01890a5d-ac96-774b-bcce-b302099a8057"
                        }),
                    );
                }
            }
            assert!(restamped > 0, "expected messages to re-stamp");
            let rebookkept: Session =
                serde_json::from_value(value).expect("re-stamped row deserializes");
            store
                .save_authoritative_projection(&rebookkept)
                .await
                .expect("write re-stamped projection row");
            session_id
        };

        let (service, _adapter) = build_service(temp.path()).await;
        let error = service
            .load_authoritative_session(&session_id)
            .await
            .expect_err("changed physical bytes under the old token must fail closed");
        assert!(
            format!("{error:?}").contains("TranscriptRevisionConflict"),
            "unexpected exact-authority error: {error}"
        );
    }

    /// Upstream report (0.7.14/0.7.21): every cold restart of a runtime-backed
    /// session lost the transcript when the host supplied another explicit
    /// per-request system message on resume.
    ///
    /// During the first lifetime the runtime records system context (comms
    /// roster, host context) beside the persisted ordered transcript. The
    /// resume build used to blind-replace `messages[0]` with the
    /// re-assembled base prompt. Every existing row must survive the resume.
    /// An explicit resume prompt equal to the newest prompt row appends
    /// nothing: here that row is the first System row, since the roster row
    /// carries an append identity and is no prompt row. A changed prompt
    /// appends one row at the resume boundary
    /// (`cold_restart_resume_survives_changed_explicit_prompt`).
    #[tokio::test]
    async fn cold_restart_resume_survives_runtime_context_appended_prompt() {
        let temp = tempfile::tempdir().expect("tempdir");

        // First host lifetime: create with an explicit prompt, run a turn,
        // append runtime system context, run another turn so the appended
        // prompt is committed to both stores.
        let (session_id, system_rows_before_restart) = {
            let (service, adapter) = build_service(temp.path()).await;
            let session = Session::new();
            let session_id = session.id().clone();
            materialize(&service, &adapter, session).await;
            run_prompt(&adapter, &session_id, "first turn before restart").await;

            let append = meerkat_core::AppendSystemContextRequest {
                content: meerkat_core::CoreRenderable::text("peer roster: lead-1, w-1"),
                source: Some("comms:roster".to_string()),
                idempotency_key: Some("comms:roster:v1".to_string()),
            };
            service
                .append_system_context(&session_id, append)
                .await
                .expect("append ordinary System message");
            run_prompt(&adapter, &session_id, "turn after context append").await;
            let persisted = service
                .load_authoritative_session(&session_id)
                .await
                .expect("load pre-restart authority")
                .expect("pre-restart session exists");
            let systems = persisted
                .messages()
                .iter()
                .filter_map(|message| match message {
                    meerkat_core::Message::System(system) => Some(system.content.clone()),
                    _ => None,
                })
                .collect::<Vec<_>>();
            stand_down(&service, &adapter).await;
            (session_id, systems)
        };

        // Second host lifetime: resume with the SAME explicit prompt. It is
        // already the newest prompt row, so the resume appends no System row
        // and keeps every existing one.
        let (service, adapter) = build_service(temp.path()).await;
        let resume_source = service
            .load_authoritative_session(&session_id)
            .await
            .expect("authoritative load after restart")
            .expect("session should survive restart");
        materialize(&service, &adapter, resume_source).await;
        let system_rows_after_materialize = service
            .load_authoritative_session(&session_id)
            .await
            .expect("authoritative load after the resume")
            .expect("session should survive the resume")
            .messages()
            .iter()
            .filter_map(|message| match message {
                meerkat_core::Message::System(system) => Some(system.content.clone()),
                _ => None,
            })
            .collect::<Vec<_>>();
        assert_eq!(
            system_rows_after_materialize, system_rows_before_restart,
            "a resume whose explicit prompt is the newest prompt row appends no System row"
        );
        run_prompt(&adapter, &session_id, "second turn after restart").await;

        let final_session = service
            .load_authoritative_session(&session_id)
            .await
            .expect("authoritative load after resumed turn")
            .expect("session should still exist");
        let texts = user_texts(&final_session);
        assert!(
            texts
                .iter()
                .any(|t| t.contains("first turn before restart")),
            "history from before the restart must survive: {texts:?}"
        );
        assert!(
            texts
                .iter()
                .any(|t| t.contains("second turn after restart")),
            "the post-restart turn must be recorded: {texts:?}"
        );
        let projected = final_session
            .messages_for_model_boundary()
            .expect("the transcript projects for the model");
        let system_rows_after_resume = final_session
            .messages()
            .iter()
            .filter_map(|message| match message {
                meerkat_core::Message::System(system) => Some(system.content.clone()),
                _ => None,
            })
            .collect::<Vec<_>>();
        assert_eq!(
            system_rows_after_resume, system_rows_before_restart,
            "the resumed turn keeps every preexisting System row in exact order and adds none"
        );
        assert!(
            projected.iter().any(|message| {
                matches!(
                    message,
                    meerkat_core::Message::System(system)
                        if system.content.contains("peer roster: lead-1, w-1")
                )
            }),
            "interleaved ordinary System history must survive the resume: {projected:?}"
        );
    }

    /// Companion to the ordered-System regression: an explicit changed prompt
    /// on resume is a new ordinary System message at that exact boundary.
    #[tokio::test]
    async fn cold_restart_resume_survives_changed_explicit_prompt() {
        let temp = tempfile::tempdir().expect("tempdir");

        let session_id = {
            let (service, adapter) = build_service(temp.path()).await;
            let session = Session::new();
            let session_id = session.id().clone();
            materialize(&service, &adapter, session).await;
            run_prompt(&adapter, &session_id, "first turn before restart").await;

            let append = meerkat_core::AppendSystemContextRequest {
                content: meerkat_core::CoreRenderable::text("peer roster: lead-1, w-1"),
                source: Some("comms:roster".to_string()),
                idempotency_key: Some("comms:roster:v1".to_string()),
            };
            service
                .append_system_context(&session_id, append)
                .await
                .expect("append ordinary System message");
            run_prompt(&adapter, &session_id, "turn after context append").await;
            stand_down(&service, &adapter).await;
            session_id
        };

        // Second host lifetime: the caller explicitly supplies changed
        // instructions while resuming. Existing history remains byte-for-byte
        // and the new System message is appended at the resume boundary.
        let (service, adapter) = build_service(temp.path()).await;
        let resume_source = service
            .load_authoritative_session(&session_id)
            .await
            .expect("authoritative load after restart")
            .expect("session should survive restart");
        let system_row_count_before_resume = resume_source
            .messages()
            .iter()
            .filter(|message| matches!(message, meerkat_core::Message::System(_)))
            .count();
        let mut request = create_request();
        request.system_prompt =
            meerkat::SystemPromptOverride::Set("cold restart resume contract v2".to_string());
        let service_for_executor = Arc::clone(&service);
        let adapter_for_executor = Arc::clone(&adapter);
        Box::pin(materialize_session(
            &service,
            &adapter,
            resume_source,
            request,
            move |session_id| {
                default_persistent_executor(service_for_executor, adapter_for_executor, session_id)
            },
        ))
        .await
        .expect("materialize session with changed prompt");
        let after_materialize = service
            .load_authoritative_session(&session_id)
            .await
            .expect("authoritative load after changed-config resume")
            .expect("session should survive changed-config resume");
        assert_eq!(
            after_materialize
                .messages()
                .iter()
                .filter(|message| matches!(message, meerkat_core::Message::System(_)))
                .count(),
            system_row_count_before_resume + 1,
            "explicit changed resume instructions must append exactly one System row"
        );
        assert!(matches!(
            after_materialize.messages().last(),
            Some(meerkat_core::Message::System(system))
                if system.content.contains("cold restart resume contract v2")
        ));
        run_prompt(&adapter, &session_id, "second turn after restart").await;

        let final_session = service
            .load_authoritative_session(&session_id)
            .await
            .expect("authoritative load after resumed turn")
            .expect("session should still exist");
        let texts = user_texts(&final_session);
        assert!(
            texts
                .iter()
                .any(|t| t.contains("first turn before restart")),
            "history from before the restart must survive: {texts:?}"
        );
        assert!(
            texts
                .iter()
                .any(|t| t.contains("second turn after restart")),
            "the post-restart turn must be recorded: {texts:?}"
        );
        let system_prompt = final_session
            .messages()
            .iter()
            .rev()
            .find_map(|message| match message {
                meerkat_core::Message::System(system) => Some(system.content.clone()),
                _ => None,
            })
            .expect("expected ordered system message");
        assert!(
            system_prompt.contains("cold restart resume contract v2"),
            "the explicit resume System append must be applied: {system_prompt}"
        );
        let projected = final_session
            .messages_for_model_boundary()
            .expect("the transcript projects for the model");
        assert!(
            projected.iter().any(|message| {
                matches!(
                    message,
                    meerkat_core::Message::System(system)
                        if system.content.contains("peer roster: lead-1, w-1")
                )
            }),
            "interleaved ordinary System history must survive as a distinct durable message: {projected:?}"
        );
    }

    /// Seed an accepted-but-unconsumed queued input directly into the runtime
    /// store, exactly as the driver persists one that was admitted but never
    /// consumed before the host died (mirrors the REST persist_input_state
    /// seeding shape). Returns the seeded input id.
    async fn seed_accepted_unconsumed_input(
        runtime_store: &Arc<dyn meerkat_runtime::RuntimeStore>,
        session_id: &meerkat::SessionId,
        prompt: &str,
    ) -> meerkat_core::InputId {
        let persisted_input = Input::Prompt(PromptInput::new(
            prompt,
            Some(
                meerkat_core::lifecycle::run_primitive::RuntimeTurnMetadata {
                    execution_kind: Some(
                        meerkat_core::lifecycle::RuntimeExecutionKind::ContentTurn,
                    ),
                    ..Default::default()
                },
            ),
        ));
        let input_id = persisted_input.header().id.clone();
        let policy = meerkat_runtime::DefaultPolicyTable::resolve(&persisted_input, true);
        let mut input_state = meerkat_runtime::InputState::new_accepted(input_id.clone());
        input_state.runtime_semantics = Some(
            meerkat_runtime::ingress_types::RuntimeInputSemantics::try_from_generated_admission(
                &persisted_input,
                true,
            )
            .expect("generated admission semantics"),
        );
        input_state.policy = Some(meerkat_runtime::PolicySnapshot {
            version: policy.policy_version,
            decision: policy,
        });
        input_state.persisted_input = Some(persisted_input);
        let mut seed = meerkat_runtime::input_state::InputStateSeed::new_accepted();
        seed.recovery_lane = Some(meerkat_core::types::HandlingMode::Queue);
        let bundle = meerkat_runtime::input_state::StoredInputState {
            state: input_state,
            seed,
        };
        let record = {
            let mut driver = meerkat_runtime::EphemeralRuntimeDriver::new(
                meerkat_runtime::identifiers::LogicalRuntimeId::new(format!(
                    "cold-restart-persistence-record-{session_id}"
                )),
            );
            driver
                .recover_input_state_persistence_record(bundle)
                .expect("test input-state seed should pass generated recovery authority")
        };
        runtime_store
            .persist_input_state(
                &meerkat_runtime::identifiers::LogicalRuntimeId::for_session(session_id),
                &record,
            )
            .await
            .expect("persist accepted-but-unconsumed input state");
        input_id
    }

    /// JSONL-realm parity with the sqlite cold-restart contract: the realm's
    /// sqlite runtime companion (`runtime.sqlite3`) must recover queued-input
    /// bookkeeping, run-boundary receipts, and the runtime session snapshot
    /// across a simulated host restart, and resumed turns must continue the
    /// persisted history.
    #[cfg(feature = "jsonl-store")]
    #[test]
    fn cold_restart_resume_jsonl_realm_recovers_runtime_authority() {
        // Each host lifetime is its own process: the writer really dies, so
        // the accepted input is left exactly as a crash leaves it.
        run_process_phases(
            "tests::cold_restart_resume_jsonl_realm_recovers_runtime_authority_process_child",
        );
    }

    /// Exact-filtered child entrypoint for the JSONL-realm parent above; a
    /// no-op during the ordinary test binary run.
    #[cfg(feature = "jsonl-store")]
    #[tokio::test]
    async fn cold_restart_resume_jsonl_realm_recovers_runtime_authority_process_child() {
        let Some((phase, root)) = process_child_phase() else {
            return;
        };
        let ids_path = root.join("cross-process-ids");
        if phase == "write" {
            let (service, adapter) =
                build_service_with_backend(root.as_path(), meerkat_store::RealmBackend::Jsonl)
                    .await;
            let session = Session::new();
            let session_id = session.id().clone();
            materialize(&service, &adapter, session).await;
            run_prompt(&adapter, &session_id, "first turn before restart").await;
            let queued_input_id = seed_accepted_unconsumed_input(
                &service.runtime_store(),
                &session_id,
                "queued prompt accepted before the crash",
            )
            .await;
            // The writer process exits without archiving or retiring
            // anything, leaving the accepted input unconsumed.
            std::fs::write(
                &ids_path,
                serde_json::to_vec(&(session_id, queued_input_id)).expect("encode ids"),
            )
            .expect("record the ids for the reader process");
            return;
        }
        let (session_id, queued_input_id): (meerkat::SessionId, meerkat_core::InputId) =
            serde_json::from_slice(&std::fs::read(&ids_path).expect("read the writer's ids"))
                .expect("decode the writer's ids");
        let realm_paths = meerkat_store::realm_paths_in(root.as_path(), "restart-realm");
        assert!(
            realm_paths.runtime_sqlite_path.exists(),
            "jsonl realms must persist runtime authority in the sqlite runtime companion"
        );

        // Second host lifetime: fresh service + runtime authority over the
        // same durable stores.
        let (service, adapter) =
            build_service_with_backend(root.as_path(), meerkat_store::RealmBackend::Jsonl).await;
        let runtime_store = service.runtime_store();
        let runtime_id = meerkat_runtime::identifiers::LogicalRuntimeId::for_session(&session_id);
        let recovered_inputs = runtime_store
            .load_input_states_strict(&runtime_id)
            .await
            .expect("input states must load from the reopened runtime companion");
        assert!(
            !recovered_inputs.is_empty(),
            "the first lifetime's run inputs must survive the jsonl-realm restart"
        );
        let (recovered_run_id, recovered_sequence) = recovered_inputs
            .iter()
            .find_map(|stored| {
                stored
                    .seed
                    .last_run_id
                    .clone()
                    .zip(stored.seed.last_boundary_sequence)
            })
            .expect("restart must recover a consumed input with its run-boundary bookkeeping");
        let receipt = runtime_store
            .load_boundary_receipt(&runtime_id, &recovered_run_id, recovered_sequence)
            .await
            .expect("boundary receipt must load from the reopened runtime companion")
            .expect("the first lifetime's run-boundary receipt must survive the restart");
        assert_eq!(
            receipt.run_id, recovered_run_id,
            "recovered receipt must belong to the consumed input's run"
        );

        // The input accepted (but never consumed) before the crash must
        // survive recovery: still tracked, still unconsumed, and still
        // carrying its persisted prompt payload for replay.
        let queued = recovered_inputs
            .iter()
            .find(|stored| stored.state.input_id == queued_input_id)
            .expect("the accepted-but-unconsumed input must survive the jsonl-realm restart");
        assert_eq!(
            queued.seed.phase,
            meerkat_runtime::InputLifecycleState::Queued,
            "the accepted input must recover in the recovery authority's re-processable queued phase, not a fabricated terminal"
        );
        assert!(
            queued.seed.last_run_id.is_none() && queued.seed.terminal_outcome.is_none(),
            "the queued input must not recover with consumed-run bookkeeping"
        );
        match queued
            .state
            .persisted_input
            .as_ref()
            .expect("the queued input must recover its persisted payload")
        {
            Input::Prompt(prompt) => assert_eq!(
                prompt.content.text_content(),
                "queued prompt accepted before the crash",
                "the queued input's prompt payload must survive the restart"
            ),
            other => panic!("expected the queued prompt input to survive, got {other:?}"),
        }

        let resume_source = service
            .load_authoritative_session(&session_id)
            .await
            .expect("authoritative load after restart")
            .expect("session should survive restart");
        assert!(
            user_texts(&resume_source)
                .iter()
                .any(|text| text.contains("first turn before restart")),
            "authoritative session must carry pre-restart history"
        );

        materialize(&service, &adapter, resume_source).await;
        run_prompt(&adapter, &session_id, "second turn after restart").await;

        let final_session = service
            .load_authoritative_session(&session_id)
            .await
            .expect("authoritative load after resumed turn")
            .expect("session should still exist");
        let texts = user_texts(&final_session);
        assert!(
            texts
                .iter()
                .any(|t| t.contains("first turn before restart")),
            "history from before the restart must survive: {texts:?}"
        );
        assert!(
            texts
                .iter()
                .any(|t| t.contains("second turn after restart")),
            "the post-restart turn must be recorded: {texts:?}"
        );
    }

    #[tokio::test]
    async fn cold_restart_resume_continues_persisted_history() {
        assert_cold_restart_continues_persisted_history().await;
    }

    /// True process-boundary probe. Process 1 creates the durable realm,
    /// completes a turn, records only the opaque session id, and exits.
    /// Process 2 starts afterward, reopens the realm, loads that session, and
    /// completes another turn. The parent never opens the stores, so no
    /// process-global memo or retained SQLite handle can bridge the boundary.
    #[test]
    fn cold_restart_resume_continues_persisted_history_across_processes() {
        const CHILD_TEST: &str =
            "tests::cold_restart_resume_continues_persisted_history_process_child";
        let executable = std::env::current_exe().expect("test binary path");
        let temp = tempfile::tempdir().expect("cross-process realm tempdir");

        for phase in ["write", "read"] {
            let output = std::process::Command::new(&executable)
                .arg("--exact")
                .arg(CHILD_TEST)
                .arg("--nocapture")
                .env("MEERKAT_COLD_RESTART_PHASE", phase)
                .env("MEERKAT_COLD_RESTART_ROOT", temp.path())
                .env("MEERKAT_DISABLE_GRAPH_DECODE_MEMO", "1")
                .output()
                .map_err(|error| (phase, error))
                .expect("spawn cold-restart child process");
            assert!(
                output.status.success(),
                "cold-restart {phase} process failed: {}\nstdout:\n{}\nstderr:\n{}",
                output.status,
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr),
            );
        }
    }

    /// Exact-filtered child entrypoint for the process-boundary parent above.
    /// Without an explicit phase this is a no-op during the ordinary test
    /// binary run.
    #[tokio::test]
    async fn cold_restart_resume_continues_persisted_history_process_child() {
        let Some(phase) = std::env::var_os("MEERKAT_COLD_RESTART_PHASE") else {
            return;
        };
        let root = std::env::var_os("MEERKAT_COLD_RESTART_ROOT")
            .map(std::path::PathBuf::from)
            .expect("process child requires MEERKAT_COLD_RESTART_ROOT");
        let session_id_path = root.join("cross-process-session-id");

        match phase.to_str().expect("utf8 cold-restart phase") {
            "write" => {
                let (service, adapter) = build_service(&root).await;
                let session = Session::new();
                let session_id = session.id().clone();
                materialize(&service, &adapter, session).await;
                run_prompt(&adapter, &session_id, "first turn before restart").await;
                let persisted = service
                    .load_authoritative_session(&session_id)
                    .await
                    .expect("authoritative load before writer exit")
                    .expect("writer session should be durable");
                assert!(
                    user_texts(&persisted)
                        .iter()
                        .any(|text| text.contains("first turn before restart")),
                    "writer must prove the pre-restart turn durable before exiting"
                );
                std::fs::write(&session_id_path, format!("{session_id}\n"))
                    .expect("persist opaque session id for the reader process");
            }
            "read" => {
                let raw_session_id =
                    std::fs::read_to_string(&session_id_path).expect("read writer session id");
                let session_id = meerkat::SessionId::parse(raw_session_id.trim())
                    .expect("writer persisted a valid session id");
                let (service, adapter) = build_service(&root).await;
                let resume_source = service
                    .load_authoritative_session(&session_id)
                    .await
                    .expect("authoritative load in reader process")
                    .expect("session should survive writer process exit");
                assert!(
                    user_texts(&resume_source)
                        .iter()
                        .any(|text| text.contains("first turn before restart")),
                    "reader must recover the writer process's history"
                );

                materialize(&service, &adapter, resume_source).await;
                run_prompt(&adapter, &session_id, "second turn after restart").await;
                let final_session = service
                    .load_authoritative_session(&session_id)
                    .await
                    .expect("authoritative load after reader turn")
                    .expect("session should remain durable in reader process");
                let texts = user_texts(&final_session);
                assert!(
                    texts
                        .iter()
                        .any(|text| text.contains("first turn before restart")),
                    "writer history must remain after reader continuation: {texts:?}"
                );
                assert!(
                    texts
                        .iter()
                        .any(|text| text.contains("second turn after restart")),
                    "reader turn must be durable: {texts:?}"
                );
            }
            other => panic!("unknown MEERKAT_COLD_RESTART_PHASE {other:?}"),
        }
    }

    async fn assert_cold_restart_continues_persisted_history() {
        let temp = tempfile::tempdir().expect("tempdir");

        // First host lifetime: create the session and run one turn.
        let session_id = {
            let (service, adapter) = build_service(temp.path()).await;
            let session = Session::new();
            let session_id = session.id().clone();
            materialize(&service, &adapter, session).await;
            run_prompt(&adapter, &session_id, "first turn before restart").await;
            // The host stops without archiving or retiring anything.
            stand_down(&service, &adapter).await;
            session_id
        };

        // Second host lifetime: fresh service + runtime authority over the
        // same durable stores.
        let (service, adapter) = build_service(temp.path()).await;
        let resume_source = service
            .load_authoritative_session(&session_id)
            .await
            .expect("authoritative load after restart")
            .expect("session should survive restart");
        assert!(
            user_texts(&resume_source)
                .iter()
                .any(|text| text.contains("first turn before restart")),
            "authoritative session must carry pre-restart history"
        );

        materialize(&service, &adapter, resume_source).await;
        run_prompt(&adapter, &session_id, "second turn after restart").await;

        let final_session = service
            .load_authoritative_session(&session_id)
            .await
            .expect("authoritative load after resumed turn")
            .expect("session should still exist");
        let texts = user_texts(&final_session);
        assert!(
            texts
                .iter()
                .any(|t| t.contains("first turn before restart")),
            "history from before the restart must survive: {texts:?}"
        );
        assert!(
            texts
                .iter()
                .any(|t| t.contains("second turn after restart")),
            "the post-restart turn must be recorded: {texts:?}"
        );
    }

    /// Chained resume-time system-prompt changes with NO turn in between must
    /// remain ordinary exact appends and must not strand the session.
    #[tokio::test]
    async fn cold_restart_resume_survives_chained_promptless_refresh_boots() {
        let temp = tempfile::tempdir().expect("tempdir");

        // Lifetime 0: create the session and run turns, then cold-stop.
        let session_id = {
            let (service, adapter) = build_service(temp.path()).await;
            let session = Session::new();
            let session_id = session.id().clone();
            materialize_with_prompt(&service, &adapter, session, "member prompt roster v1").await;
            run_prompt(&adapter, &session_id, "the codeword is birch seventeen").await;
            stand_down(&service, &adapter).await;
            session_id
        };

        // Lifetimes 1..=3: each boot resumes with a changed system prompt
        // (appending one ordered System) and dies before any turn runs.
        for roster in ["roster v2", "roster v3", "roster v4"] {
            let (service, adapter) = build_service(temp.path()).await;
            let resume_source = service
                .load_authoritative_session(&session_id)
                .await
                .expect("authoritative load on refresh-only boot")
                .expect("session should survive refresh-only boots");
            materialize_with_prompt(
                &service,
                &adapter,
                resume_source,
                &format!("member prompt {roster}"),
            )
            .await;
            // The host stops with no turn and no archive.
            stand_down(&service, &adapter).await;
        }

        // Final lifetime: another drifted resume, and this time a turn runs.
        // The turn's completed-boundary commit must accept the transcript as
        // a continuation of the persisted head.
        let (service, adapter) = build_service(temp.path()).await;
        let resume_source = service
            .load_authoritative_session(&session_id)
            .await
            .expect("authoritative load on final boot")
            .expect("session should survive to the final boot");
        materialize_with_prompt(&service, &adapter, resume_source, "member prompt roster v5").await;
        run_prompt(&adapter, &session_id, "what was the codeword?").await;

        let final_session = service
            .load_authoritative_session(&session_id)
            .await
            .expect("authoritative load after resumed turn")
            .expect("session should still exist after the resumed turn");
        let texts = user_texts(&final_session);
        assert!(
            texts
                .iter()
                .any(|t| t.contains("the codeword is birch seventeen")),
            "history from before the refresh-only boots must survive: {texts:?}"
        );
        assert!(
            texts.iter().any(|t| t.contains("what was the codeword?")),
            "the resumed turn must be persisted: {texts:?}"
        );
        let ordered_prompts = final_session
            .messages()
            .iter()
            .filter_map(|message| match message {
                meerkat_core::Message::System(system)
                    if system.content.starts_with("member prompt roster") =>
                {
                    Some(system.content.as_str())
                }
                _ => None,
            })
            .collect::<Vec<_>>();
        assert_eq!(
            ordered_prompts,
            vec![
                "member prompt roster v1",
                "member prompt roster v2",
                "member prompt roster v3",
                "member prompt roster v4",
                "member prompt roster v5",
            ],
            "each genuine prompt change must append once in order"
        );
    }
}
