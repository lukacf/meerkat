//! H2 repro attempt: cold-restart resume AFTER a compaction rewrite.
//!
//! Compaction rewrites the transcript (summary injection + optional shrink)
//! and records a `TranscriptRewriteCommit`. Commit c5831a0f9 fixed the archive
//! path when the durable row lags across a compaction boundary; this test
//! probes the sibling cold-restart resume path: compaction happens, the host
//! dies cold, a fresh service rebuilds the runtime authority over the same
//! sqlite stores, resumes via `materialize_session`, and runs another turn.
//! Any `TranscriptContinuityViolation` / `MonotonicityViolation` /
//! `InvalidTranscriptRewrite` in the resume or post-resume persist is the bug.
//!
//! SAME-PROCESS CAVEAT: apart from
//! `failed_compaction_attempt_pressure_retry_survives_cold_restart`, which
//! runs each lifetime as its own process, every "host lifetime" in this file
//! is reconstructed inside ONE OS process and ends with `stand_down` (its
//! runtime registrations unregistered to terminal and its service shut
//! down), and several first lifetimes deliberately settle state before
//! "dying" (e.g. `wait_for_canonical_unregister_completion` joins the
//! unregister saga a killed host would abandon mid-flight).
//! Process-global state also survives each "restart": the validated
//! transcript-graph decode memo, the slim-materialization substitution memo,
//! and the byte-bound digest-accumulator memo (all honor
//! `MEERKAT_DISABLE_GRAPH_DECODE_MEMO`) can serve host 2 proofs minted by
//! host 1, so a defect confined to the true cold-start decode path (full
//! graph validation, revision-body digest checks, accumulator reseeding) can
//! pass here while failing a real restart. The in-process lifetimes cannot
//! set the kill switch (the env read is process-global; `std::env::set_var`
//! races sibling test threads).
//! TODO(evidence): port the memo-free re-exec child idiom - see
//! `cold_restart_resume_continues_persisted_history_without_process_memos`
//! in `crates/meerkat/tests/cold_restart_resume.rs` - to at least the
//! compaction-rewrite resume contract here, so the post-compaction cold
//! decode is also proven without process memos.

#![allow(clippy::expect_used, clippy::unwrap_used, clippy::disallowed_methods)]

#[cfg(all(feature = "session-store", not(target_arch = "wasm32")))]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

    use meerkat::surface::{
        build_runtime_backed_service, default_persistent_executor, materialize_session,
    };
    use meerkat::{
        AgentFactory, Config, CreateSessionRequest, FactoryAgentBuilder, PersistenceBundle,
        PersistentSessionService, Session,
    };
    use meerkat_client::types::LlmStream;
    use meerkat_client::{LlmClient, LlmDoneOutcome, LlmError, LlmEvent, LlmRequest};
    use meerkat_core::session_store::{IncrementalSessionStore as _, SessionStore};
    #[cfg(all(feature = "memory-store-session", feature = "session-compaction"))]
    use meerkat_core::{
        MemoryEnumerationRequest, MemoryIndexBatch, MemoryIndexRequest, MemoryIndexScope,
        MemoryMetadata, MemorySearchScope, MemorySource, MemoryStore, MessageRange, SessionService,
    };
    use meerkat_core::{Message, SessionBuildOptions};
    use meerkat_runtime::RuntimeStore;
    use meerkat_runtime::completion::CompletionOutcome;
    use meerkat_runtime::{Input, MeerkatMachine, PromptInput};
    #[cfg(all(feature = "memory-store-session", feature = "session-compaction"))]
    use meerkat_session::event_store::EventStore;
    use tokio::time::Duration;

    fn normalized_openai_usage(request: &LlmRequest) -> LlmEvent {
        LlmEvent::UsageUpdate {
            usage: meerkat_core::TurnUsage::host_declared(
                meerkat_core::Provider::OpenAI,
                &request.model,
                meerkat_core::Usage::default(),
            ),
        }
    }

    /// Deterministic client whose compaction response actually carries the
    /// history it replaces. Normal turns still return the small `ok` response
    /// used by these persistence tests; summary calls echo prior user text so
    /// assertions can distinguish preserved semantic history from a raw
    /// retained transcript message.
    struct HistorySummarizingTestClient;

    #[async_trait::async_trait]
    impl LlmClient for HistorySummarizingTestClient {
        fn project_replay_messages(
            &self,
            messages: &[meerkat_core::Message],
        ) -> Result<Vec<meerkat_core::Message>, meerkat_client::LlmError> {
            Ok(messages.to_vec())
        }

        fn stream<'a>(&'a self, request: &'a LlmRequest) -> LlmStream<'a> {
            let last_user = request
                .messages
                .iter()
                .rev()
                .find_map(|message| match message {
                    meerkat_core::Message::User(user) => Some(user.text_content()),
                    _ => None,
                });
            let text = if last_user
                .as_deref()
                .is_some_and(|text| text.contains("CONTEXT COMPACTION"))
            {
                let summary = request
                    .messages
                    .iter()
                    .filter_map(|message| match message {
                        meerkat_core::Message::User(user)
                            if !user.text_content().contains("CONTEXT COMPACTION") =>
                        {
                            Some(user.text_content())
                        }
                        _ => None,
                    })
                    .collect::<Vec<_>>()
                    .join("\n");
                if summary.is_empty() {
                    "empty history".to_string()
                } else {
                    summary
                }
            } else {
                "ok".to_string()
            };
            let events = vec![
                LlmEvent::TextDelta {
                    delta: text,
                    meta: None,
                },
                normalized_openai_usage(request),
                LlmEvent::Done {
                    outcome: LlmDoneOutcome::success(meerkat_core::StopReason::EndTurn),
                },
            ];
            Box::pin(futures::stream::iter(events.into_iter().map(Ok)))
        }

        fn provider(&self) -> meerkat_core::Provider {
            meerkat_core::Provider::Other
        }

        async fn health_check(&self) -> Result<(), meerkat_client::LlmError> {
            Ok(())
        }
    }

    struct CompactionFailureTrackingClient {
        fail_compaction: bool,
        compaction_attempts: Arc<AtomicUsize>,
    }

    impl CompactionFailureTrackingClient {
        fn new(fail_compaction: bool, compaction_attempts: Arc<AtomicUsize>) -> Self {
            Self {
                fail_compaction,
                compaction_attempts,
            }
        }
    }

    #[async_trait::async_trait]
    impl LlmClient for CompactionFailureTrackingClient {
        fn project_replay_messages(
            &self,
            messages: &[meerkat_core::Message],
        ) -> Result<Vec<meerkat_core::Message>, LlmError> {
            Ok(messages.to_vec())
        }

        fn stream<'a>(&'a self, request: &'a LlmRequest) -> LlmStream<'a> {
            let is_compaction = request.messages.iter().rev().any(|message| {
                matches!(
                    message,
                    meerkat_core::Message::User(user)
                        if user.text_content().contains("CONTEXT COMPACTION")
                )
            });
            if is_compaction {
                self.compaction_attempts.fetch_add(1, Ordering::SeqCst);
                if self.fail_compaction {
                    return Box::pin(futures::stream::iter([Err(LlmError::IncompleteResponse {
                        message: "cold-restart compaction failure".to_string(),
                    })]));
                }
            }

            let text = if is_compaction { "summary" } else { "ok" };
            Box::pin(futures::stream::iter(
                [
                    LlmEvent::TextDelta {
                        delta: text.to_string(),
                        meta: None,
                    },
                    normalized_openai_usage(request),
                    LlmEvent::Done {
                        outcome: LlmDoneOutcome::success(meerkat_core::StopReason::EndTurn),
                    },
                ]
                .into_iter()
                .map(Ok),
            ))
        }

        fn provider(&self) -> meerkat_core::Provider {
            meerkat_core::Provider::Other
        }

        async fn health_check(&self) -> Result<(), LlmError> {
            Ok(())
        }
    }

    /// Completes the first ordinary turn, summarizes the compaction request,
    /// then asks for a host callback on the ordinary request immediately
    /// following that rewrite.
    #[cfg(all(feature = "memory-store-session", feature = "session-compaction"))]
    struct CallbackPendingAfterCompactionClient {
        ordinary_calls: AtomicUsize,
    }

    #[cfg(all(feature = "memory-store-session", feature = "session-compaction"))]
    impl CallbackPendingAfterCompactionClient {
        fn new() -> Self {
            Self {
                ordinary_calls: AtomicUsize::new(0),
            }
        }
    }

    #[cfg(all(feature = "memory-store-session", feature = "session-compaction"))]
    #[async_trait::async_trait]
    impl LlmClient for CallbackPendingAfterCompactionClient {
        fn project_replay_messages(
            &self,
            messages: &[meerkat_core::Message],
        ) -> Result<Vec<meerkat_core::Message>, LlmError> {
            Ok(messages.to_vec())
        }

        fn stream<'a>(&'a self, request: &'a LlmRequest) -> LlmStream<'a> {
            let is_compaction = request.messages.iter().rev().any(|message| {
                matches!(
                    message,
                    meerkat_core::Message::User(user)
                        if user.text_content().contains("CONTEXT COMPACTION")
                )
            });
            let events = if is_compaction {
                vec![
                    LlmEvent::TextDelta {
                        delta: "callback compaction summary".to_string(),
                        meta: None,
                    },
                    normalized_openai_usage(request),
                    LlmEvent::Done {
                        outcome: LlmDoneOutcome::success(meerkat_core::StopReason::EndTurn),
                    },
                ]
            } else if self.ordinary_calls.fetch_add(1, Ordering::SeqCst) == 0 {
                vec![
                    LlmEvent::TextDelta {
                        delta: "ok".to_string(),
                        meta: None,
                    },
                    normalized_openai_usage(request),
                    LlmEvent::Done {
                        outcome: LlmDoneOutcome::success(meerkat_core::StopReason::EndTurn),
                    },
                ]
            } else {
                vec![
                    LlmEvent::ToolCallComplete {
                        id: "toolu_compaction_callback".to_string(),
                        name: "external_callback".to_string(),
                        args: serde_json::json!({ "key": "after-compaction" }),
                        meta: None,
                    },
                    normalized_openai_usage(request),
                    LlmEvent::Done {
                        outcome: LlmDoneOutcome::success(meerkat_core::StopReason::ToolUse),
                    },
                ]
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

    #[cfg(all(feature = "memory-store-session", feature = "session-compaction"))]
    struct CallbackPendingDispatcher;

    #[cfg(all(feature = "memory-store-session", feature = "session-compaction"))]
    #[async_trait::async_trait]
    impl meerkat_core::AgentToolDispatcher for CallbackPendingDispatcher {
        fn tools(&self) -> Arc<[Arc<meerkat_core::ToolDef>]> {
            Arc::from([Arc::new(meerkat_core::ToolDef::new(
                "external_callback",
                "external callback test tool",
                serde_json::json!({
                    "type": "object",
                    "properties": {
                        "key": { "type": "string" }
                    }
                }),
            ))])
        }

        async fn dispatch(
            &self,
            call: meerkat_core::ToolCallView<'_>,
        ) -> Result<meerkat_core::ToolDispatchOutcome, meerkat_core::ToolError> {
            let args = serde_json::from_str(call.args.get()).unwrap_or_else(|_| {
                serde_json::json!({
                    "raw": call.args.get()
                })
            });
            Err(meerkat_core::ToolError::callback_pending(call.name, args))
        }
    }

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
    /// them, because its registrations' executors hold the service and the
    /// runtime.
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
        build_service_with_client(root, Arc::new(HistorySummarizingTestClient)).await
    }

    async fn build_service_with_client(
        root: &std::path::Path,
        client: Arc<dyn LlmClient>,
    ) -> (
        Arc<PersistentSessionService<FactoryAgentBuilder>>,
        Arc<MeerkatMachine>,
    ) {
        let (_manifest, persistence) = meerkat::open_realm_persistence_in(
            root,
            "restart-realm",
            Some(meerkat_store::RealmBackend::Sqlite),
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

    #[cfg(all(feature = "memory-store-session", feature = "session-compaction"))]
    fn build_callback_memory_service(
        root: &std::path::Path,
        client: Arc<dyn LlmClient>,
    ) -> (
        Arc<PersistentSessionService<FactoryAgentBuilder>>,
        Arc<MeerkatMachine>,
        Arc<meerkat_runtime::store::SqliteRuntimeStore>,
    ) {
        let sqlite_path = root.join("sessions.sqlite3");
        let session_store: Arc<dyn SessionStore> = Arc::new(
            meerkat::SqliteSessionStore::open(sqlite_path.clone()).expect("open session sqlite"),
        );
        let runtime_store = Arc::new(
            meerkat_runtime::store::SqliteRuntimeStore::new(sqlite_path)
                .expect("open runtime sqlite"),
        );
        let runtime_store_for_bundle: Arc<dyn RuntimeStore> = runtime_store.clone();
        let blob_store: Arc<dyn meerkat_core::BlobStore> =
            Arc::new(meerkat_store::FsBlobStore::new(root.join("blobs")));
        let bundle = PersistenceBundle::new(session_store, runtime_store_for_bundle, blob_store)
            .expect("construct runtime authority");

        let factory = AgentFactory::new(root.join("sessions")).memory(true);
        let mut builder = FactoryAgentBuilder::new(factory, Config::default());
        builder.default_llm_client = Some(client);
        let (service, adapter) = build_runtime_backed_service(builder, 4, bundle)
            .expect("compose the runtime-backed service");
        (Arc::new(service), adapter, runtime_store)
    }

    #[cfg(all(feature = "memory-store-session", feature = "session-compaction"))]
    fn staged_compaction_projection(
        session_id: &meerkat::SessionId,
    ) -> meerkat_core::CompactionProjectionId {
        serde_json::from_value(serde_json::json!({
            "session_id": session_id,
            "parent_revision": "pre-runtime-commit-parent",
            "revision": "pre-runtime-commit-revision",
            "commit_fingerprint": "sha256:pre-runtime-commit-crash-window",
        }))
        .expect("valid staged compaction projection fixture")
    }

    #[cfg(all(feature = "memory-store-session", feature = "session-compaction"))]
    fn staged_compaction_batch(session_id: &meerkat::SessionId, content: &str) -> MemoryIndexBatch {
        MemoryIndexBatch::single(
            MemoryIndexRequest::new(
                MemoryIndexScope::for_session(session_id.clone()),
                meerkat_core::MemoryIndexableContent::Indexable(content.to_string()),
                MemoryMetadata {
                    session_id: session_id.clone(),
                    source: MemorySource::Compaction {
                        source_range: MessageRange::single(0),
                    },
                    indexed_at: meerkat_core::time_compat::SystemTime::now(),
                },
            )
            .expect("valid staged compaction memory request"),
        )
    }

    /// A process may die after HNSW durably stages discarded history but
    /// before RuntimeStore::atomic_apply commits the transcript + outbox. On
    /// restart the authoritative outbox is empty, and runtime attachment may
    /// ask for reconciliation before any SessionTask exists. That empty
    /// authority must still reach the builder-owned canonical HNSW backend and
    /// abort the orphan instead of declaring a no-op.
    #[cfg(all(feature = "memory-store-session", feature = "session-compaction"))]
    #[tokio::test]
    async fn empty_outbox_aborts_stale_hnsw_stage_before_session_task_materialization() {
        let temp = tempfile::tempdir().expect("tempdir");
        let session_id = meerkat::SessionId::new();
        let projection = staged_compaction_projection(&session_id);
        let memory_dir = temp.path().join("sessions").join("memory");

        // Process one: persist the invisible stage, then die before the paired
        // runtime snapshot/outbox boundary.
        {
            let memory_store = meerkat_memory::HnswMemoryStore::open(&memory_dir)
                .expect("open canonical HNSW store for crash fixture");
            memory_store
                .stage_compaction_batch(
                    projection.clone(),
                    staged_compaction_batch(&session_id, "orphaned pre-commit memory"),
                )
                .await
                .expect("persist orphaned compaction stage");
        }

        // Process two: construct fresh service/runtime owners without
        // materializing the session task.
        let client: Arc<dyn LlmClient> = Arc::new(CallbackPendingAfterCompactionClient::new());
        let (service, _adapter, runtime_store) = build_callback_memory_service(temp.path(), client);
        assert!(
            !service
                .has_live_session(&session_id)
                .await
                .expect("query live session materialization"),
            "regression must reconcile before SessionTask materialization"
        );
        let runtime_id = meerkat_runtime::LogicalRuntimeId::for_session(&session_id);
        assert!(
            runtime_store
                .load_pending_compaction_projections(&runtime_id)
                .await
                .expect("load empty runtime outbox")
                .is_empty(),
            "crash-before-atomic-apply must leave no committed runtime outbox"
        );

        service
            .reconcile_runtime_compaction_projections(&session_id, Vec::new())
            .await
            .expect("builder-owned empty authority must abort the absent-session stage");
        assert!(
            !service
                .has_live_session(&session_id)
                .await
                .expect("recheck live session materialization"),
            "reconciliation must not fabricate a SessionTask"
        );

        // Reusing the exact projection id with a different payload is rejected
        // while the original stage exists. Success therefore proves the stale
        // durable row was deleted by the public reconciliation path.
        let memory_store = meerkat_memory::HnswMemoryStore::open(&memory_dir)
            .expect("reopen canonical HNSW after reconciliation");
        memory_store
            .stage_compaction_batch(
                projection.clone(),
                staged_compaction_batch(&session_id, "replacement proof payload"),
            )
            .await
            .expect("stale stage must be gone before replacement proof stage");
        memory_store
            .abort_compaction_batch(&projection)
            .await
            .expect("clean replacement proof stage");
    }

    /// Durable audit-log wrapper that fails exactly the next canonical rewrite
    /// receipt append. Ordinary run events continue to persist, so the injected
    /// fault isolates the post-runtime-commit audit projection window exercised
    /// by the recovery test below.
    #[cfg(all(feature = "memory-store-session", feature = "session-compaction"))]
    struct FailNextRewriteAuditEventStore {
        inner: meerkat_session::event_store::FileEventStore,
        fail_next_rewrite: AtomicBool,
        failed_rewrite_appends: AtomicUsize,
    }

    #[cfg(all(feature = "memory-store-session", feature = "session-compaction"))]
    impl FailNextRewriteAuditEventStore {
        fn new(root: impl Into<std::path::PathBuf>) -> Self {
            Self {
                inner: meerkat_session::event_store::FileEventStore::new(root),
                fail_next_rewrite: AtomicBool::new(false),
                failed_rewrite_appends: AtomicUsize::new(0),
            }
        }

        fn arm(&self) {
            self.fail_next_rewrite.store(true, Ordering::Release);
        }

        fn failed_rewrite_appends(&self) -> usize {
            self.failed_rewrite_appends.load(Ordering::Acquire)
        }
    }

    #[cfg(all(feature = "memory-store-session", feature = "session-compaction"))]
    #[async_trait::async_trait]
    impl meerkat_session::event_store::EventStore for FailNextRewriteAuditEventStore {
        async fn append_envelopes(
            &self,
            session_id: &meerkat::SessionId,
            envelopes: &[meerkat_core::event::EventEnvelope<meerkat_core::AgentEvent>],
        ) -> Result<u64, meerkat_session::event_store::EventStoreError> {
            self.inner.append_envelopes(session_id, envelopes).await
        }

        fn unreadable_row(
            &self,
            session_id: &meerkat::SessionId,
            envelope: &meerkat_core::event::EventEnvelope<meerkat_core::AgentEvent>,
        ) -> Option<meerkat_session::event_store::UnreadableEventRow> {
            self.inner.unreadable_row(session_id, envelope)
        }

        async fn append_transcript_rewrite_receipt_exact(
            &self,
            session_id: &meerkat::SessionId,
            receipt: &meerkat_core::TranscriptRewriteAuditReceiptBatch,
            final_assistant_text: Option<&str>,
        ) -> Result<
            meerkat_session::event_store::ExactTranscriptRewriteReceiptAppend,
            meerkat_session::event_store::EventStoreError,
        > {
            if self.fail_next_rewrite.swap(false, Ordering::AcqRel) {
                self.failed_rewrite_appends.fetch_add(1, Ordering::AcqRel);
                return Err(meerkat_session::event_store::EventStoreError::Io(
                    std::io::Error::other("injected transcript rewrite receipt append failure"),
                ));
            }
            self.inner
                .append_transcript_rewrite_receipt_exact(session_id, receipt, final_assistant_text)
                .await
        }

        async fn record_projection_halt(
            &self,
            session_id: &meerkat::SessionId,
            reason: &str,
        ) -> Result<(), meerkat_session::event_store::EventStoreError> {
            self.inner.record_projection_halt(session_id, reason).await
        }

        async fn projection_halt(
            &self,
            session_id: &meerkat::SessionId,
        ) -> Result<
            Option<meerkat_session::event_store::EventProjectionHaltMarker>,
            meerkat_session::event_store::EventStoreError,
        > {
            self.inner.projection_halt(session_id).await
        }

        async fn read_from(
            &self,
            session_id: &meerkat::SessionId,
            from_seq: u64,
        ) -> Result<
            Vec<meerkat_session::event_store::StoredEvent>,
            meerkat_session::event_store::EventStoreError,
        > {
            self.inner.read_from(session_id, from_seq).await
        }

        async fn read_page(
            &self,
            session_id: &meerkat::SessionId,
            from_seq: u64,
            limit: usize,
        ) -> Result<
            Vec<meerkat_session::event_store::StoredEvent>,
            meerkat_session::event_store::EventStoreError,
        > {
            self.inner.read_page(session_id, from_seq, limit).await
        }

        async fn last_seq(
            &self,
            session_id: &meerkat::SessionId,
        ) -> Result<u64, meerkat_session::event_store::EventStoreError> {
            self.inner.last_seq(session_id).await
        }
    }

    #[cfg(all(feature = "memory-store-session", feature = "session-compaction"))]
    fn build_rewrite_audit_failure_memory_service(
        root: &std::path::Path,
        client: Arc<dyn LlmClient>,
    ) -> (
        Arc<PersistentSessionService<FactoryAgentBuilder>>,
        Arc<MeerkatMachine>,
        Arc<meerkat_runtime::store::SqliteRuntimeStore>,
        Arc<FailNextRewriteAuditEventStore>,
    ) {
        let sqlite_path = root.join("sessions.sqlite3");
        let session_store: Arc<dyn SessionStore> = Arc::new(
            meerkat::SqliteSessionStore::open(sqlite_path.clone()).expect("open session sqlite"),
        );
        let runtime_store = Arc::new(
            meerkat_runtime::store::SqliteRuntimeStore::new_head_canonical(sqlite_path)
                .expect("open runtime sqlite"),
        );
        let runtime_store_for_bundle: Arc<dyn RuntimeStore> = runtime_store.clone();
        let blob_store: Arc<dyn meerkat_core::BlobStore> =
            Arc::new(meerkat_store::FsBlobStore::new(root.join("blobs")));
        let bundle = PersistenceBundle::new(session_store, runtime_store_for_bundle, blob_store)
            .expect("construct runtime authority");

        let factory = AgentFactory::new(root.join("sessions")).memory(true);
        let mut builder = FactoryAgentBuilder::new(factory, Config::default());
        builder.default_llm_client = Some(client);
        let (service, adapter) = build_runtime_backed_service(builder, 4, bundle)
            .expect("compose the runtime-backed service");
        let event_store = Arc::new(FailNextRewriteAuditEventStore::new(
            root.join(".rkat").join("events"),
        ));
        let service = service.with_event_projection(
            event_store.clone(),
            Arc::new(meerkat_session::projector::SessionProjector::new(
                root.join(".rkat"),
            )),
        );
        (Arc::new(service), adapter, runtime_store, event_store)
    }

    /// Whole-blob RuntimeStore fault wrapper that rejects exactly one prepared
    /// boundary commit before delegating any writes. The underlying sqlite
    /// store therefore provides an authoritative empty outbox observation for
    /// the runtime loop's post-error compaction settlement path.
    #[cfg(all(feature = "memory-store-session", feature = "session-compaction"))]
    struct FailNextAtomicApplyStore {
        inner: Arc<meerkat_runtime::store::SqliteRuntimeStore>,
        fail_next: AtomicBool,
    }

    #[cfg(all(feature = "memory-store-session", feature = "session-compaction"))]
    impl FailNextAtomicApplyStore {
        fn new(inner: Arc<meerkat_runtime::store::SqliteRuntimeStore>) -> Self {
            assert_eq!(
                RuntimeStore::session_persistence_profile(inner.as_ref()),
                meerkat_runtime::store::RuntimeSessionPersistenceProfile::WholeBlobV1,
                "FailNextAtomicApplyStore intentionally covers only the whole-blob profile"
            );
            Self {
                inner,
                fail_next: AtomicBool::new(false),
            }
        }

        fn arm(&self) {
            self.fail_next.store(true, Ordering::Release);
        }
    }

    #[cfg(all(feature = "memory-store-session", feature = "session-compaction"))]
    #[async_trait::async_trait]
    impl RuntimeStore for FailNextAtomicApplyStore {
        fn session_authority_ops(&self) -> &dyn meerkat_runtime::store::RuntimeSessionAuthorityOps {
            self.inner.session_authority_ops()
        }

        fn session_persistence_profile(
            &self,
        ) -> meerkat_runtime::store::RuntimeSessionPersistenceProfile {
            meerkat_runtime::store::RuntimeSessionPersistenceProfile::WholeBlobV1
        }

        fn session_boundary_authority_read_cost(
            &self,
        ) -> meerkat_runtime::store::RuntimeSessionAuthorityReadCost {
            self.inner.session_boundary_authority_read_cost()
        }

        async fn load_session_boundary_authority(
            &self,
            runtime_id: &meerkat_runtime::LogicalRuntimeId,
        ) -> Result<
            Option<meerkat_runtime::store::RuntimeSessionAuthority>,
            meerkat_runtime::RuntimeStoreError,
        > {
            self.inner.load_session_boundary_authority(runtime_id).await
        }

        async fn load_whole_blob_store_authority(
            &self,
            runtime_id: &meerkat_runtime::LogicalRuntimeId,
        ) -> Result<
            Option<meerkat_runtime::store::WholeBlobStoreAuthority>,
            meerkat_runtime::RuntimeStoreError,
        > {
            self.inner.load_whole_blob_store_authority(runtime_id).await
        }

        async fn load_committed_whole_blob_snapshot(
            &self,
            runtime_id: &meerkat_runtime::LogicalRuntimeId,
        ) -> Result<
            Option<meerkat_runtime::store::CommittedWholeBlobSnapshot>,
            meerkat_runtime::RuntimeStoreError,
        > {
            self.inner
                .load_committed_whole_blob_snapshot(runtime_id)
                .await
        }

        async fn commit_prepared_whole_blob_snapshot_cas(
            &self,
            runtime_id: &meerkat_runtime::LogicalRuntimeId,
            prepared: meerkat_runtime::store::PreparedWholeBlobSnapshotCas,
        ) -> Result<
            meerkat_runtime::store::WholeBlobSnapshotCasOutcome,
            meerkat_runtime::RuntimeStoreError,
        > {
            self.inner
                .commit_prepared_whole_blob_snapshot_cas(runtime_id, prepared)
                .await
        }

        async fn delete_runtime_session_catalog_entry(
            &self,
            runtime_id: &meerkat_runtime::LogicalRuntimeId,
        ) -> Result<(), meerkat_runtime::RuntimeStoreError> {
            self.inner
                .delete_runtime_session_catalog_entry(runtime_id)
                .await
        }

        async fn load_runtime_session_catalog_entry(
            &self,
            runtime_id: &meerkat_runtime::LogicalRuntimeId,
        ) -> Result<
            Option<meerkat_runtime::store::RuntimeSessionCatalogEntry>,
            meerkat_runtime::RuntimeStoreError,
        > {
            self.inner
                .load_runtime_session_catalog_entry(runtime_id)
                .await
        }

        async fn list_runtime_session_catalog_entries(
            &self,
            filter: meerkat_core::SessionFilter,
        ) -> Result<
            Vec<meerkat_runtime::store::RuntimeSessionCatalogEntry>,
            meerkat_runtime::RuntimeStoreError,
        > {
            self.inner
                .list_runtime_session_catalog_entries(filter)
                .await
        }

        async fn commit_prepared_session_boundary(
            &self,
            runtime_id: &meerkat_runtime::LogicalRuntimeId,
            request: meerkat_runtime::store::PreparedRuntimeSessionCommit,
        ) -> Result<
            meerkat_runtime::store::PreparedRuntimeSessionCommitResult,
            meerkat_runtime::RuntimeStoreError,
        > {
            if self.fail_next.swap(false, Ordering::AcqRel) {
                return Err(meerkat_runtime::RuntimeStoreError::WriteFailed(
                    "injected pre-commit prepared-boundary failure".to_string(),
                ));
            }
            self.inner
                .commit_prepared_session_boundary(runtime_id, request)
                .await
        }

        fn supports_compaction_projection_outbox(&self) -> bool {
            self.inner.supports_compaction_projection_outbox()
        }

        async fn observe_machine_lifecycle(
            &self,
            runtime_id: &meerkat_runtime::LogicalRuntimeId,
        ) -> Result<
            meerkat_runtime::store::MachineLifecycleObservation,
            meerkat_runtime::RuntimeStoreError,
        > {
            self.inner.observe_machine_lifecycle(runtime_id).await
        }

        async fn compare_and_swap_machine_lifecycle(
            &self,
            runtime_id: &meerkat_runtime::LogicalRuntimeId,
            expected: meerkat_runtime::store::MachineLifecycleExpectedVersion,
            replacement: meerkat_runtime::store::MachineLifecycleCommit,
        ) -> Result<
            meerkat_runtime::store::MachineLifecycleCasOutcome,
            meerkat_runtime::RuntimeStoreError,
        > {
            self.inner
                .compare_and_swap_machine_lifecycle(runtime_id, expected, replacement)
                .await
        }

        fn auth_authority_key(&self) -> Option<String> {
            self.inner.auth_authority_key()
        }

        async fn commit_session_snapshot(
            &self,
            runtime_id: &meerkat_runtime::LogicalRuntimeId,
            session_delta: meerkat_runtime::SerializedSessionSnapshot,
        ) -> Result<(), meerkat_runtime::RuntimeStoreError> {
            self.inner
                .commit_session_snapshot(runtime_id, session_delta)
                .await
        }

        async fn commit_prepared_whole_blob_rewrite_boundary(
            &self,
            runtime_id: &meerkat_runtime::LogicalRuntimeId,
            boundary: meerkat_runtime::store::PreparedWholeBlobRewriteStoreParts,
        ) -> Result<
            meerkat_runtime::store::WholeBlobStoreAuthority,
            meerkat_runtime::RuntimeStoreError,
        > {
            if self.fail_next.swap(false, Ordering::AcqRel) {
                return Err(meerkat_runtime::RuntimeStoreError::WriteFailed(
                    "injected prepared WholeBlob rewrite boundary failure".to_string(),
                ));
            }
            self.inner
                .commit_prepared_whole_blob_rewrite_boundary(runtime_id, boundary)
                .await
        }

        async fn atomic_apply(
            &self,
            runtime_id: &meerkat_runtime::LogicalRuntimeId,
            session_delta: Option<meerkat_runtime::SerializedSessionSnapshot>,
            receipt: meerkat_core::lifecycle::RunBoundaryReceipt,
            input_updates: Vec<meerkat_runtime::input_state::InputStatePersistenceRecord>,
            session_store_key: Option<meerkat::SessionId>,
        ) -> Result<(), meerkat_runtime::RuntimeStoreError> {
            if self.fail_next.swap(false, Ordering::AcqRel) {
                return Err(meerkat_runtime::RuntimeStoreError::WriteFailed(
                    "injected pre-commit atomic_apply failure".to_string(),
                ));
            }
            self.inner
                .atomic_apply(
                    runtime_id,
                    session_delta,
                    receipt,
                    input_updates,
                    session_store_key,
                )
                .await
        }

        async fn load_pending_compaction_projections(
            &self,
            runtime_id: &meerkat_runtime::LogicalRuntimeId,
        ) -> Result<Vec<meerkat_core::CompactionProjectionIntent>, meerkat_runtime::RuntimeStoreError>
        {
            self.inner
                .load_pending_compaction_projections(runtime_id)
                .await
        }

        async fn mark_compaction_projection_finalized(
            &self,
            runtime_id: &meerkat_runtime::LogicalRuntimeId,
            projection: &meerkat_core::CompactionProjectionId,
        ) -> Result<(), meerkat_runtime::RuntimeStoreError> {
            self.inner
                .mark_compaction_projection_finalized(runtime_id, projection)
                .await
        }

        async fn load_input_states(
            &self,
            runtime_id: &meerkat_runtime::LogicalRuntimeId,
        ) -> Result<Vec<meerkat_runtime::InputStateRow>, meerkat_runtime::RuntimeStoreError>
        {
            self.inner.load_input_states(runtime_id).await
        }

        async fn load_input_states_by_ids(
            &self,
            runtime_id: &meerkat_runtime::LogicalRuntimeId,
            input_ids: &[meerkat_core::InputId],
        ) -> Result<
            Vec<Option<meerkat_runtime::input_state::StoredInputState>>,
            meerkat_runtime::RuntimeStoreError,
        > {
            self.inner
                .load_input_states_by_ids(runtime_id, input_ids)
                .await
        }

        async fn load_pending_terminal_owner_ids_page(
            &self,
            runtime_id: &meerkat_runtime::LogicalRuntimeId,
            after: Option<&meerkat_core::InputId>,
            limit: usize,
        ) -> Result<Vec<meerkat_core::InputId>, meerkat_runtime::RuntimeStoreError> {
            self.inner
                .load_pending_terminal_owner_ids_page(runtime_id, after, limit)
                .await
        }

        async fn load_input_states_with_versions(
            &self,
            runtime_id: &meerkat_runtime::LogicalRuntimeId,
        ) -> Result<
            meerkat_runtime::store::PreparedRecoveryInputSnapshot,
            meerkat_runtime::RuntimeStoreError,
        > {
            self.inner.load_input_states_with_versions(runtime_id).await
        }

        async fn load_boundary_receipt(
            &self,
            runtime_id: &meerkat_runtime::LogicalRuntimeId,
            run_id: &meerkat_core::RunId,
            sequence: u64,
        ) -> Result<
            Option<meerkat_core::lifecycle::RunBoundaryReceipt>,
            meerkat_runtime::RuntimeStoreError,
        > {
            self.inner
                .load_boundary_receipt(runtime_id, run_id, sequence)
                .await
        }

        async fn load_session_snapshot(
            &self,
            runtime_id: &meerkat_runtime::LogicalRuntimeId,
        ) -> Result<Option<std::sync::Arc<Vec<u8>>>, meerkat_runtime::RuntimeStoreError> {
            self.inner.load_session_snapshot(runtime_id).await
        }

        async fn clear_session_snapshot(
            &self,
            runtime_id: &meerkat_runtime::LogicalRuntimeId,
        ) -> Result<(), meerkat_runtime::RuntimeStoreError> {
            self.inner.clear_session_snapshot(runtime_id).await
        }

        async fn replace_session_snapshot_if_current(
            &self,
            runtime_id: &meerkat_runtime::LogicalRuntimeId,
            expected_current: &[u8],
            replacement: Vec<u8>,
        ) -> Result<bool, meerkat_runtime::RuntimeStoreError> {
            self.inner
                .replace_session_snapshot_if_current(runtime_id, expected_current, replacement)
                .await
        }

        async fn clear_session_snapshot_if_current(
            &self,
            runtime_id: &meerkat_runtime::LogicalRuntimeId,
            expected_current: &[u8],
        ) -> Result<bool, meerkat_runtime::RuntimeStoreError> {
            self.inner
                .clear_session_snapshot_if_current(runtime_id, expected_current)
                .await
        }

        async fn is_runtime_projection_quarantined(
            &self,
            runtime_id: &meerkat_runtime::LogicalRuntimeId,
        ) -> Result<bool, meerkat_runtime::RuntimeStoreError> {
            self.inner
                .is_runtime_projection_quarantined(runtime_id)
                .await
        }

        async fn persist_input_state(
            &self,
            runtime_id: &meerkat_runtime::LogicalRuntimeId,
            state: &meerkat_runtime::input_state::InputStatePersistenceRecord,
        ) -> Result<(), meerkat_runtime::RuntimeStoreError> {
            self.inner.persist_input_state(runtime_id, state).await
        }

        async fn persist_input_states_atomically(
            &self,
            runtime_id: &meerkat_runtime::LogicalRuntimeId,
            states: &[meerkat_runtime::input_state::InputStatePersistenceRecord],
        ) -> Result<(), meerkat_runtime::RuntimeStoreError> {
            self.inner
                .persist_input_states_atomically(runtime_id, states)
                .await
        }

        async fn write_prepared_whole_blob_provisional_tail(
            &self,
            runtime_id: &meerkat_runtime::LogicalRuntimeId,
            prepared: meerkat_runtime::store::PreparedWholeBlobProvisionalTail,
        ) -> Result<
            meerkat_runtime::store::WholeBlobProvisionalTailAuthority,
            meerkat_runtime::RuntimeStoreError,
        > {
            self.inner
                .write_prepared_whole_blob_provisional_tail(runtime_id, prepared)
                .await
        }

        async fn load_whole_blob_provisional_tail(
            &self,
            runtime_id: &meerkat_runtime::LogicalRuntimeId,
        ) -> Result<
            Option<meerkat_runtime::store::CommittedWholeBlobProvisionalTail>,
            meerkat_runtime::RuntimeStoreError,
        > {
            self.inner
                .load_whole_blob_provisional_tail(runtime_id)
                .await
        }

        async fn discard_whole_blob_provisional_tail(
            &self,
            runtime_id: &meerkat_runtime::LogicalRuntimeId,
            expected: &meerkat_runtime::store::WholeBlobProvisionalTailAuthority,
        ) -> Result<bool, meerkat_runtime::RuntimeStoreError> {
            self.inner
                .discard_whole_blob_provisional_tail(runtime_id, expected)
                .await
        }

        fn input_state_batch_cas_implementation_profile(
            &self,
        ) -> meerkat_runtime::store::InputStateBatchCasImplementationProfile {
            self.inner.input_state_batch_cas_implementation_profile()
        }

        async fn compare_and_swap_input_states_atomically(
            &self,
            runtime_id: &meerkat_runtime::LogicalRuntimeId,
            expected: &[meerkat_runtime::input_state::StoredInputState],
            replacements: &[meerkat_runtime::input_state::InputStatePersistenceRecord],
        ) -> Result<
            meerkat_runtime::store::InputStateBatchCasOutcome,
            meerkat_runtime::RuntimeStoreError,
        > {
            self.inner
                .compare_and_swap_input_states_atomically(runtime_id, expected, replacements)
                .await
        }

        async fn compare_and_swap_input_states_atomically_with_fence(
            &self,
            runtime_id: &meerkat_runtime::LogicalRuntimeId,
            expected: &[meerkat_runtime::input_state::StoredInputState],
            replacements: &[meerkat_runtime::input_state::InputStatePersistenceRecord],
            write_fence: Arc<dyn meerkat_runtime::store::RuntimeStoreWriteFence>,
        ) -> Result<
            meerkat_runtime::store::FencedInputStateBatchCasOutcome,
            meerkat_runtime::RuntimeStoreError,
        > {
            self.inner
                .compare_and_swap_input_states_atomically_with_fence(
                    runtime_id,
                    expected,
                    replacements,
                    write_fence,
                )
                .await
        }

        async fn compare_and_swap_recovery_input_states_atomically(
            &self,
            runtime_id: &meerkat_runtime::LogicalRuntimeId,
            expected_revision: meerkat_runtime::store::RecoveryInputSetRevision,
            mutations: &[meerkat_runtime::store::RecoveryInputStateMutation],
        ) -> Result<
            meerkat_runtime::store::InputStateBatchCasOutcome,
            meerkat_runtime::RuntimeStoreError,
        > {
            self.inner
                .compare_and_swap_recovery_input_states_atomically(
                    runtime_id,
                    expected_revision,
                    mutations,
                )
                .await
        }

        async fn compare_and_swap_recovery_input_states_atomically_with_fence(
            &self,
            runtime_id: &meerkat_runtime::LogicalRuntimeId,
            expected_revision: meerkat_runtime::store::RecoveryInputSetRevision,
            mutations: &[meerkat_runtime::store::RecoveryInputStateMutation],
            write_fence: Arc<dyn meerkat_runtime::store::RuntimeStoreWriteFence>,
        ) -> Result<
            meerkat_runtime::store::FencedInputStateBatchCasOutcome,
            meerkat_runtime::RuntimeStoreError,
        > {
            self.inner
                .compare_and_swap_recovery_input_states_atomically_with_fence(
                    runtime_id,
                    expected_revision,
                    mutations,
                    write_fence,
                )
                .await
        }

        async fn load_input_state(
            &self,
            runtime_id: &meerkat_runtime::LogicalRuntimeId,
            input_id: &meerkat_core::InputId,
        ) -> Result<
            Option<meerkat_runtime::input_state::StoredInputState>,
            meerkat_runtime::RuntimeStoreError,
        > {
            self.inner.load_input_state(runtime_id, input_id).await
        }

        async fn load_input_state_by_idempotency_key(
            &self,
            runtime_id: &meerkat_runtime::LogicalRuntimeId,
            key: &meerkat_runtime::IdempotencyKey,
        ) -> Result<
            Option<meerkat_runtime::store::ExactInputStateObservation>,
            meerkat_runtime::RuntimeStoreError,
        > {
            self.inner
                .load_input_state_by_idempotency_key(runtime_id, key)
                .await
        }

        async fn load_machine_lifecycle_record(
            &self,
            runtime_id: &meerkat_runtime::LogicalRuntimeId,
        ) -> Result<Option<Vec<u8>>, meerkat_runtime::RuntimeStoreError> {
            self.inner.load_machine_lifecycle_record(runtime_id).await
        }

        async fn commit_machine_lifecycle(
            &self,
            runtime_id: &meerkat_runtime::LogicalRuntimeId,
            commit: meerkat_runtime::store::MachineLifecycleCommit,
            input_states: &[meerkat_runtime::input_state::InputStatePersistenceRecord],
        ) -> Result<(), meerkat_runtime::RuntimeStoreError> {
            self.inner
                .commit_machine_lifecycle(runtime_id, commit, input_states)
                .await
        }

        async fn commit_unregister_finalization(
            &self,
            runtime_id: &meerkat_runtime::LogicalRuntimeId,
            finalization: meerkat_runtime::store::UnregisterFinalizationCommit,
        ) -> Result<(), meerkat_runtime::RuntimeStoreError> {
            self.inner
                .commit_unregister_finalization(runtime_id, finalization)
                .await
        }

        async fn persist_ops_lifecycle(
            &self,
            runtime_id: &meerkat_runtime::LogicalRuntimeId,
            snapshot: &meerkat_runtime::ops_lifecycle::PersistedOpsSnapshot,
        ) -> Result<(), meerkat_runtime::RuntimeStoreError> {
            self.inner.persist_ops_lifecycle(runtime_id, snapshot).await
        }

        async fn initialize_ops_lifecycle_if_absent(
            &self,
            runtime_id: &meerkat_runtime::LogicalRuntimeId,
            candidate: &meerkat_runtime::ops_lifecycle::PersistedOpsSnapshot,
        ) -> Result<
            meerkat_runtime::ops_lifecycle::PersistedOpsSnapshot,
            meerkat_runtime::RuntimeStoreError,
        > {
            self.inner
                .initialize_ops_lifecycle_if_absent(runtime_id, candidate)
                .await
        }

        async fn load_ops_lifecycle(
            &self,
            runtime_id: &meerkat_runtime::LogicalRuntimeId,
        ) -> Result<
            Option<meerkat_runtime::ops_lifecycle::PersistedOpsSnapshot>,
            meerkat_runtime::RuntimeStoreError,
        > {
            self.inner.load_ops_lifecycle(runtime_id).await
        }

        async fn delete_ops_lifecycle(
            &self,
            runtime_id: &meerkat_runtime::LogicalRuntimeId,
        ) -> Result<(), meerkat_runtime::RuntimeStoreError> {
            self.inner.delete_ops_lifecycle(runtime_id).await
        }

        async fn list_runtimes_with_recovery_work(
            &self,
        ) -> Result<Vec<meerkat_runtime::LogicalRuntimeId>, meerkat_runtime::RuntimeStoreError>
        {
            self.inner.list_runtimes_with_recovery_work().await
        }
    }

    #[cfg(all(feature = "memory-store-session", feature = "session-compaction"))]
    fn build_atomic_apply_failure_memory_service(
        root: &std::path::Path,
        client: Arc<dyn LlmClient>,
    ) -> (
        Arc<PersistentSessionService<FactoryAgentBuilder>>,
        Arc<MeerkatMachine>,
        Arc<FailNextAtomicApplyStore>,
        Arc<meerkat_runtime::store::SqliteRuntimeStore>,
    ) {
        let sqlite_path = root.join("sessions.sqlite3");
        let session_store: Arc<dyn SessionStore> = Arc::new(
            meerkat::SqliteSessionStore::open(sqlite_path.clone()).expect("open session sqlite"),
        );
        let raw_runtime_store = Arc::new(
            meerkat_runtime::store::SqliteRuntimeStore::new(sqlite_path)
                .expect("open runtime sqlite"),
        );
        let fault_store = Arc::new(FailNextAtomicApplyStore::new(Arc::clone(
            &raw_runtime_store,
        )));
        let runtime_store: Arc<dyn RuntimeStore> = fault_store.clone();
        let blob_store: Arc<dyn meerkat_core::BlobStore> =
            Arc::new(meerkat_store::FsBlobStore::new(root.join("blobs")));
        let bundle = PersistenceBundle::new(session_store, runtime_store, blob_store)
            .expect("construct runtime authority");

        let factory = AgentFactory::new(root.join("sessions")).memory(true);
        let mut builder = FactoryAgentBuilder::new(factory, Config::default());
        builder.default_llm_client = Some(client);
        let (service, adapter) = build_runtime_backed_service(builder, 4, bundle)
            .expect("compose the runtime-backed service");
        (Arc::new(service), adapter, fault_store, raw_runtime_store)
    }

    /// Same request shape as the passing baseline, plus an aggressive
    /// auto-compaction threshold so the estimated-history-tokens trigger fires
    /// on the second pre-LLM boundary (first boundary never compacts).
    fn create_request() -> CreateSessionRequest {
        let build = SessionBuildOptions {
            auto_compact_threshold_override: std::num::NonZeroU64::new(1),
            compaction_curator_override: None,
            ..SessionBuildOptions::default()
        };
        CreateSessionRequest {
            injected_context: Vec::new(),
            model: "gpt-5.4".to_string(),
            prompt: meerkat_core::ContentInput::Text(String::new()),
            system_prompt: meerkat::SystemPromptOverride::Set(
                "cold restart resume after compaction contract".to_string(),
            ),
            max_tokens: None,
            event_tx: None,
            initial_turn: meerkat_core::service::InitialTurnPolicy::Defer,
            deferred_prompt_policy: meerkat_core::service::DeferredPromptPolicy::Discard,
            build: Some(build),
            labels: None,
        }
    }

    #[cfg(all(feature = "memory-store-session", feature = "session-compaction"))]
    fn callback_memory_request() -> CreateSessionRequest {
        let mut request = create_request();
        let build = request
            .build
            .as_mut()
            .expect("compaction request must carry build options");
        build.external_tools = Some(Arc::new(CallbackPendingDispatcher));
        build.override_builtins = meerkat_core::ToolCategoryOverride::Disable;
        build.override_memory = meerkat_core::ToolCategoryOverride::Enable;
        request
    }

    async fn materialize(
        service: &Arc<PersistentSessionService<FactoryAgentBuilder>>,
        adapter: &Arc<MeerkatMachine>,
        session: Session,
    ) {
        let service_for_executor = Arc::clone(service);
        let adapter_for_executor = Arc::clone(adapter);
        Box::pin(materialize_session(
            service,
            adapter,
            session,
            create_request(),
            move |session_id| {
                default_persistent_executor(service_for_executor, adapter_for_executor, session_id)
            },
        ))
        .await
        .expect("materialize session");
    }

    #[cfg(all(feature = "memory-store-session", feature = "session-compaction"))]
    async fn materialize_callback_memory_session(
        service: &Arc<PersistentSessionService<FactoryAgentBuilder>>,
        adapter: &Arc<MeerkatMachine>,
        session: Session,
    ) {
        let service_for_executor = Arc::clone(service);
        let adapter_for_executor = Arc::clone(adapter);
        Box::pin(materialize_session(
            service,
            adapter,
            session,
            callback_memory_request(),
            move |session_id| {
                default_persistent_executor(service_for_executor, adapter_for_executor, session_id)
            },
        ))
        .await
        .expect("materialize callback-memory session");
    }

    async fn run_prompt(
        adapter: &Arc<MeerkatMachine>,
        session_id: &meerkat::SessionId,
        prompt: &str,
    ) {
        let (_outcome, handle) = adapter
            .accept_input_with_completion(session_id, Input::Prompt(PromptInput::new(prompt, None)))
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

    fn has_compaction_summary(session: &Session) -> bool {
        session.messages().iter().any(|message| {
            matches!(
                message,
                meerkat_core::Message::User(user)
                    if user.transcript_role == meerkat_core::types::TranscriptUserRole::CompactionSummary
            )
        })
    }

    async fn assert_projection_matches_store_head(
        store: &meerkat::SqliteSessionStore,
        session: &Session,
        context: &str,
    ) {
        let head = store
            .load_head(session.id())
            .await
            .expect("load projection store head")
            .expect("projection store head must exist");
        assert_eq!(
            head.message_count,
            session.messages().len() as u64,
            "{context}: store head must bind the materialized message count"
        );
        assert_eq!(
            head.head_revision,
            session
                .transcript_content_digest()
                .expect("materialized projection transcript digest"),
            "{context}: store head must bind the materialized transcript digest"
        );
    }

    fn rewrite_commit_count(session: &Session) -> usize {
        session
            .transcript_history_state()
            .expect("transcript history state must deserialize")
            .map(|state| state.commit_count())
            .unwrap_or(0)
    }

    fn compaction_cadence(session: &Session) -> meerkat_core::compact::SessionCompactionCadence {
        serde_json::from_value(
            session
                .metadata()
                .get(meerkat_core::compact::SESSION_COMPACTION_CADENCE_KEY)
                .expect("compaction cadence metadata must be durable")
                .clone(),
        )
        .expect("compaction cadence metadata must deserialize")
    }

    /// One compaction (summary injection rewrite) before the cold restart.
    ///
    /// With `auto_compact_threshold_override = 1`, the estimated-history
    /// trigger fires at the second pre-LLM boundary (turn 2). The compacted
    /// transcript is committed and fully flushed to the runtime store, the
    /// durable row, and the event store before the host dies, so this also
    /// exercises the "row already carries the rewritten transcript" replay
    /// idempotency variant.
    #[tokio::test]
    async fn cold_restart_resume_after_compaction_rewrite() {
        let temp = tempfile::tempdir().expect("tempdir");

        // First host lifetime: create the session and run two turns; the
        // second turn triggers compaction at its pre-LLM boundary.
        let session_id = {
            let (service, adapter) = build_service(temp.path()).await;
            let session = Session::new();
            let session_id = session.id().clone();
            materialize(&service, &adapter, session).await;
            run_prompt(&adapter, &session_id, "first turn before restart").await;
            run_prompt(&adapter, &session_id, "second turn triggers compaction").await;

            let compacted = service
                .load_authoritative_session(&session_id)
                .await
                .expect("authoritative load after compaction turn")
                .expect("session should exist");
            assert!(
                has_compaction_summary(&compacted),
                "test setup failed: compaction did not run before the restart; \
                 messages: {:?}",
                user_texts(&compacted)
            );
            assert!(
                rewrite_commit_count(&compacted) >= 1,
                "test setup failed: compaction left no TranscriptRewriteCommit"
            );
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
            has_compaction_summary(&resume_source),
            "authoritative resume source must carry the compacted transcript"
        );
        assert!(
            user_texts(&resume_source)
                .iter()
                .any(|text| text.contains("second turn triggers compaction")),
            "authoritative session must carry pre-restart history"
        );

        materialize(&service, &adapter, resume_source).await;
        run_prompt(&adapter, &session_id, "third turn after restart").await;

        let final_session = service
            .load_authoritative_session(&session_id)
            .await
            .expect("authoritative load after resumed turn")
            .expect("session should still exist");
        let texts = user_texts(&final_session);
        assert!(
            texts
                .iter()
                .any(|t| t.contains("second turn triggers compaction")),
            "history from before the restart must survive: {texts:?}"
        );
        assert!(
            texts.iter().any(|t| t.contains("third turn after restart")),
            "the post-restart turn must be recorded: {texts:?}"
        );
    }

    /// Callback-pending is a committed runtime terminal, not a run failure.
    /// When it follows a durable compaction stage, the same runtime boundary
    /// must atomically carry the typed rewrite into the outbox, finalize the
    /// memory projection, clear the intent, and leave both facts recoverable
    /// after a cold reopen.
    #[cfg(all(feature = "memory-store-session", feature = "session-compaction"))]
    #[tokio::test]
    async fn callback_pending_compaction_projection_finalizes_before_cold_restart() {
        let temp = tempfile::tempdir().expect("tempdir");
        let discarded_source = "discarded callback source before compaction";

        let session_id = {
            let client: Arc<dyn LlmClient> = Arc::new(CallbackPendingAfterCompactionClient::new());
            let (service, adapter, runtime_store) =
                build_callback_memory_service(temp.path(), client);
            let session = Session::new();
            let session_id = session.id().clone();
            materialize_callback_memory_session(&service, &adapter, session).await;

            run_prompt(&adapter, &session_id, discarded_source).await;
            let callback = run_prompt_capture(
                &adapter,
                &session_id,
                "second turn compacts then requests callback",
            )
            .await;
            assert!(
                matches!(
                    &callback,
                    Ok(CompletionOutcome::CallbackPending { tool_name, .. })
                        if tool_name == "external_callback"
                ),
                "compacted turn must resolve as callback-pending: {callback:?}"
            );

            let authoritative = service
                .load_authoritative_session(&session_id)
                .await
                .expect("load authoritative callback-pending session")
                .expect("callback-pending session must exist");
            assert!(
                has_compaction_summary(&authoritative),
                "callback-pending commit must retain the typed compaction rewrite"
            );
            assert!(
                rewrite_commit_count(&authoritative) >= 1,
                "callback-pending commit must retain its TranscriptRewriteCommit"
            );
            assert!(
                authoritative
                    .compaction_projection_intents()
                    .expect("read callback-pending compaction intents")
                    .is_empty(),
                "runtime finalization must clear the session-carried projection intent"
            );

            let runtime_id = meerkat_runtime::LogicalRuntimeId::for_session(&session_id);
            assert!(
                runtime_store
                    .load_pending_compaction_projections(&runtime_id)
                    .await
                    .expect("load callback-pending projection outbox")
                    .is_empty(),
                "callback-pending completion must drain the committed runtime outbox"
            );
            let runtime_snapshot = runtime_store
                .load_session_snapshot(&runtime_id)
                .await
                .expect("load callback-pending runtime snapshot")
                .expect("callback-pending runtime snapshot must exist");
            let runtime_session: Session = serde_json::from_slice(&runtime_snapshot)
                .expect("callback-pending runtime snapshot must be a session");
            assert!(has_compaction_summary(&runtime_session));
            assert!(
                runtime_session
                    .compaction_projection_intents()
                    .expect("read runtime snapshot compaction intents")
                    .is_empty(),
                "finalization acknowledgement must clean the authoritative runtime snapshot"
            );

            let memory_store =
                meerkat_memory::HnswMemoryStore::open(temp.path().join("sessions").join("memory"))
                    .expect("reopen finalized memory store in first lifetime");
            let page = memory_store
                .enumerate_scoped(
                    &MemorySearchScope::for_session(session_id.clone()),
                    MemoryEnumerationRequest {
                        limit: 64,
                        offset: 0,
                        source_overlap: None,
                        indexed_after: None,
                    },
                )
                .await
                .expect("enumerate finalized compaction memory");
            let source_record = page
                .records
                .iter()
                .find(|record| record.content.contains(discarded_source))
                .expect("discarded source must be visible only after finalization");
            assert_eq!(source_record.metadata.session_id, session_id);
            assert!(matches!(
                &source_record.metadata.source,
                meerkat_core::MemorySource::Compaction { source_range }
                    if source_range.start() < source_range.end()
            ));
            session_id
        };

        // A new service, runtime store, agent, and HNSW handle over the same
        // files must recover the paired rewrite/index state without reviving
        // a finalized outbox intent.
        let client: Arc<dyn LlmClient> = Arc::new(CallbackPendingAfterCompactionClient::new());
        let (service, adapter, runtime_store) = build_callback_memory_service(temp.path(), client);
        let runtime_id = meerkat_runtime::LogicalRuntimeId::for_session(&session_id);
        assert!(
            runtime_store
                .load_pending_compaction_projections(&runtime_id)
                .await
                .expect("load cold-reopened projection outbox")
                .is_empty(),
            "cold reopen must not revive a finalized projection intent"
        );
        let resume_source = service
            .load_authoritative_session(&session_id)
            .await
            .expect("load callback-pending session after cold reopen")
            .expect("callback-pending session must survive cold reopen");
        assert!(has_compaction_summary(&resume_source));
        assert!(
            resume_source
                .compaction_projection_intents()
                .expect("read cold-reopened compaction intents")
                .is_empty()
        );
        materialize_callback_memory_session(&service, &adapter, resume_source).await;

        let reopened_memory =
            meerkat_memory::HnswMemoryStore::open(temp.path().join("sessions").join("memory"))
                .expect("cold reopen finalized memory store");
        let page = reopened_memory
            .enumerate_scoped(
                &MemorySearchScope::for_session(session_id),
                MemoryEnumerationRequest {
                    limit: 64,
                    offset: 0,
                    source_overlap: None,
                    indexed_after: None,
                },
            )
            .await
            .expect("enumerate memory after cold reopen");
        assert!(
            page.records
                .iter()
                .any(|record| record.content.contains(discarded_source)),
            "discarded source memory must survive a cold HNSW reopen"
        );
    }

    /// An audit-log I/O failure happens after the runtime atomically commits
    /// the compacted transcript and outbox and after HNSW publishes the staged
    /// memory. It must not quarantine that valid runtime authority. Recovery
    /// retries the pending outbox, appends the missing audit, clears the intent,
    /// and leaves exactly one visible memory record.
    #[cfg(all(feature = "memory-store-session", feature = "session-compaction"))]
    #[tokio::test]
    async fn rewrite_audit_append_failure_preserves_compaction_outbox_for_idempotent_recovery() {
        let temp = tempfile::tempdir().expect("tempdir");
        let discarded_source = "discarded source before audit append failure";

        let session_id = {
            let client: Arc<dyn LlmClient> = Arc::new(CallbackPendingAfterCompactionClient::new());
            let (service, adapter, runtime_store, event_store) =
                build_rewrite_audit_failure_memory_service(temp.path(), client);
            let session = Session::new();
            let session_id = session.id().clone();
            materialize_callback_memory_session(&service, &adapter, session).await;
            run_prompt(&adapter, &session_id, discarded_source).await;

            let projection_store =
                meerkat::SqliteSessionStore::open(temp.path().join("sessions.sqlite3"))
                    .expect("open session projection store before audit failure");
            let projection_before_failure = projection_store
                .load(&session_id)
                .await
                .expect("load session projection before audit failure")
                .expect("session projection must exist before audit failure");
            assert_projection_matches_store_head(
                &projection_store,
                &projection_before_failure,
                "before audit failure",
            )
            .await;

            event_store.arm();
            let outcome = run_prompt_capture(
                &adapter,
                &session_id,
                "second turn compacts before the rewrite audit append fails",
            )
            .await;
            assert_eq!(
                event_store.failed_rewrite_appends(),
                1,
                "test setup must fail exactly the post-commit rewrite audit append; outcome={outcome:?}"
            );
            assert!(
                !matches!(outcome, Ok(CompletionOutcome::CallbackPending { .. })),
                "a failed durable audit projection must not report clean callback completion: {outcome:?}"
            );
            let projection_after_failure = projection_store
                .load(&session_id)
                .await
                .expect("load session projection after audit failure")
                .expect("session projection must survive audit failure");
            assert_projection_matches_store_head(
                &projection_store,
                &projection_after_failure,
                "after audit failure",
            )
            .await;

            let runtime_id = meerkat_runtime::LogicalRuntimeId::for_session(&session_id);
            let pending = runtime_store
                .load_pending_compaction_projections(&runtime_id)
                .await
                .expect("load outbox after audit append failure");
            assert_eq!(
                pending.len(),
                1,
                "the committed outbox must remain pending for recovery retry"
            );
            assert!(
                !runtime_store
                    .is_runtime_projection_quarantined(&runtime_id)
                    .await
                    .expect("load runtime projection quarantine marker"),
                "audit infrastructure failure must not quarantine valid runtime authority"
            );
            assert!(has_compaction_summary(&projection_after_failure));
            assert!(
                !projection_after_failure
                    .compaction_projection_intents()
                    .expect("read head-canonical session projection")
                    .is_empty(),
                "the store-owned head must retain the projection intent until every derived compaction effect is durable"
            );

            let memory_store =
                meerkat_memory::HnswMemoryStore::open(temp.path().join("sessions").join("memory"))
                    .expect("reopen HNSW after audit append failure");
            let page = memory_store
                .enumerate_scoped(
                    &MemorySearchScope::for_session(session_id.clone()),
                    MemoryEnumerationRequest {
                        limit: 64,
                        offset: 0,
                        source_overlap: None,
                        indexed_after: None,
                    },
                )
                .await
                .expect("enumerate memory after audit append failure");
            assert_eq!(
                page.records
                    .iter()
                    .filter(|record| record.content.contains(discarded_source))
                    .count(),
                1,
                "memory is visible once while its paired runtime outbox remains retryable"
            );
            let rewrite_audits = event_store
                .read_from(&session_id, 1)
                .await
                .expect("read event log after injected failure")
                .into_iter()
                .filter(|stored| {
                    matches!(
                        stored.event,
                        meerkat_core::AgentEvent::TranscriptRewriteAuditReceiptCommitted { .. }
                    )
                })
                .count();
            assert_eq!(
                rewrite_audits, 0,
                "the injected append failure must leave the audit missing until retry"
            );

            // The failed compatibility projection stops this host and starts
            // the machine-owned unregister saga asynchronously. The
            // completion waiter above proves the run outcome, not that the
            // old host has finished detaching. Join that exact saga before
            // constructing host 2 so cold recovery cannot race a durable
            // Draining prefix from host 1.
            wait_for_canonical_unregister_completion(&adapter, &session_id).await;
            assert_eq!(
                runtime_store
                    .load_pending_compaction_projections(&runtime_id)
                    .await
                    .expect("reload outbox after host-1 unregister")
                    .len(),
                1,
                "host teardown must preserve the committed compaction outbox for cold recovery"
            );
            session_id
        };

        // New service/runtime/agent/HNSW handles model a process restart. Feed
        // it the materialized store-owned head; runtime recovery owns outbox
        // reconciliation and must converge every derived projection.
        let client: Arc<dyn LlmClient> = Arc::new(CallbackPendingAfterCompactionClient::new());
        let (service, adapter, runtime_store, event_store) =
            build_rewrite_audit_failure_memory_service(temp.path(), client);
        let runtime_id = meerkat_runtime::LogicalRuntimeId::for_session(&session_id);
        let projection_store =
            meerkat::SqliteSessionStore::open(temp.path().join("sessions.sqlite3"))
                .expect("open session projection store for checkpoint audit");
        let resume_source = projection_store
            .load(&session_id)
            .await
            .expect("load session projection for checkpoint audit")
            .expect("session projection must survive into the new process");
        assert_projection_matches_store_head(
            &projection_store,
            &resume_source,
            "cold recovery session projection",
        )
        .await;
        materialize_callback_memory_session(&service, &adapter, resume_source).await;

        tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                if runtime_store
                    .load_pending_compaction_projections(&runtime_id)
                    .await
                    .expect("poll recovering outbox")
                    .is_empty()
                {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("recovery must finalize the pending compaction outbox");

        let recovered_session = projection_store
            .load(&session_id)
            .await
            .expect("load recovered store-owned session head")
            .expect("recovered store-owned session head must remain authoritative");
        assert_projection_matches_store_head(
            &projection_store,
            &recovered_session,
            "recovered session projection",
        )
        .await;
        assert!(has_compaction_summary(&recovered_session));
        assert!(
            recovered_session
                .compaction_projection_intents()
                .expect("read recovered snapshot outbox")
                .is_empty(),
            "recovery acknowledgement must clean the runtime snapshot intent"
        );
        assert!(
            !runtime_store
                .is_runtime_projection_quarantined(&runtime_id)
                .await
                .expect("load recovered quarantine marker"),
            "successful retry must retain the runtime snapshot as authority"
        );

        let memory_store =
            meerkat_memory::HnswMemoryStore::open(temp.path().join("sessions").join("memory"))
                .expect("cold reopen recovered HNSW");
        let page = memory_store
            .enumerate_scoped(
                &MemorySearchScope::for_session(session_id.clone()),
                MemoryEnumerationRequest {
                    limit: 64,
                    offset: 0,
                    source_overlap: None,
                    indexed_after: None,
                },
            )
            .await
            .expect("enumerate memory after recovery retry");
        assert_eq!(
            page.records
                .iter()
                .filter(|record| record.content.contains(discarded_source))
                .count(),
            1,
            "idempotent recovery must not duplicate already-published memory"
        );
        let rewrite_audits = event_store
            .read_from(&session_id, 1)
            .await
            .expect("read recovered event log")
            .into_iter()
            .filter(|stored| {
                matches!(
                    stored.event,
                    meerkat_core::AgentEvent::TranscriptRewriteAuditReceiptCommitted { .. }
                )
            })
            .count();
        assert!(
            rewrite_audits >= 1,
            "recovery must append the missing rewrite audit"
        );
    }

    /// A HeadCanonical session with memory, served by one live actor, runs a
    /// compacting turn. That turn's boundary carries the compaction's
    /// projection intent, and the runtime then finalizes it in a store-owned,
    /// metadata-only head commit the live actor never prepared.
    #[cfg(all(feature = "memory-store-session", feature = "session-compaction"))]
    async fn compact_and_finalize_on_a_live_head_canonical_session(
        root: &std::path::Path,
    ) -> (
        Arc<PersistentSessionService<FactoryAgentBuilder>>,
        Arc<MeerkatMachine>,
        meerkat::SessionId,
    ) {
        let client: Arc<dyn LlmClient> = Arc::new(HistorySummarizingTestClient);
        let (service, adapter, runtime_store, _event_store) =
            build_rewrite_audit_failure_memory_service(root, client);
        let session = Session::new();
        let session_id = session.id().clone();
        materialize_callback_memory_session(&service, &adapter, session).await;
        run_prompt(&adapter, &session_id, "first turn before the compaction").await;
        run_prompt(&adapter, &session_id, "second turn compacts").await;

        let committed = service
            .load_authoritative_session(&session_id)
            .await
            .expect("load the compacted session")
            .expect("the compacted session exists");
        assert!(
            has_compaction_summary(&committed),
            "test setup failed: the second turn did not compact; messages: {:?}",
            user_texts(&committed)
        );
        assert!(
            committed
                .compaction_projection_intents()
                .expect("read the committed compaction intents")
                .is_empty(),
            "the runtime finalized the compaction's projection intent"
        );
        let runtime_id = meerkat_runtime::LogicalRuntimeId::for_session(&session_id);
        assert!(
            runtime_store
                .load_pending_compaction_projections(&runtime_id)
                .await
                .expect("load the compaction outbox")
                .is_empty(),
            "the compaction outbox is finalized"
        );
        let memory_store =
            meerkat_memory::HnswMemoryStore::open(root.join("sessions").join("memory"))
                .expect("open the compaction memory store");
        let page = memory_store
            .enumerate_scoped(
                &MemorySearchScope::for_session(session_id.clone()),
                MemoryEnumerationRequest {
                    limit: 64,
                    offset: 0,
                    source_overlap: None,
                    indexed_after: None,
                },
            )
            .await
            .expect("enumerate the compaction memory");
        assert!(
            page.records.iter().any(|record| matches!(
                &record.metadata.source,
                meerkat_core::MemorySource::Compaction { .. }
            )),
            "test setup failed: the compaction staged no memory, so it carried no projection intent"
        );
        (service, adapter, session_id)
    }

    /// The live actor serves its next turn after a compaction finalized. RED
    /// before: the runtime's metadata-only finalization commit was never
    /// adopted by the live actor, so the same actor's next turn was refused at
    /// its first checkpoint ("prepared metadata transition does not extend the
    /// observed head identity"). Unrun: written while Cargo is not run.
    #[cfg(all(feature = "memory-store-session", feature = "session-compaction"))]
    #[tokio::test]
    async fn a_live_head_canonical_actor_serves_its_next_turn_after_a_compaction_finalizes() {
        let temp = tempfile::tempdir().expect("tempdir");
        let (service, adapter, session_id) =
            compact_and_finalize_on_a_live_head_canonical_session(temp.path()).await;

        run_prompt(&adapter, &session_id, "third turn on the same live actor").await;

        let after = service
            .load_authoritative_session(&session_id)
            .await
            .expect("load the session after the third turn")
            .expect("the session exists");
        assert!(
            user_texts(&after)
                .iter()
                .any(|text| text.contains("third turn on the same live actor")),
            "the third turn committed: {:?}",
            user_texts(&after)
        );
    }

    /// A live context append right after a compaction finalized commits. RED
    /// before: the append prepared its boundary from the live actor's stale
    /// metadata baseline and was refused, which also discarded the live
    /// actor. Unrun: written while Cargo is not run.
    #[cfg(all(feature = "memory-store-session", feature = "session-compaction"))]
    #[tokio::test]
    async fn a_live_context_append_after_a_compaction_finalizes_commits() {
        use meerkat_core::service::SessionServiceControlExt as _;

        let temp = tempfile::tempdir().expect("tempdir");
        let (service, adapter, session_id) =
            compact_and_finalize_on_a_live_head_canonical_session(temp.path()).await;

        let appended = service
            .append_system_context(
                &session_id,
                meerkat_core::AppendSystemContextRequest {
                    content: meerkat_core::CoreRenderable::text(
                        "context appended after the compaction",
                    ),
                    source: Some("test:context".to_string()),
                    idempotency_key: Some("test:context:v1".to_string()),
                },
            )
            .await
            .expect("the live append commits over the finalized head");
        assert!(matches!(
            appended.status,
            meerkat_core::service::AppendSystemContextStatus::Applied
        ));
        run_prompt(&adapter, &session_id, "turn after the context append").await;
    }

    /// A restart that finds the compaction outbox still pending builds the
    /// actor from the head that carries the intent; startup recovery then
    /// finalizes it in a metadata-only head commit, and the recovered actor
    /// serves its first turn. RED before: the actor never adopted the startup
    /// finalization, so that turn was refused at its first checkpoint.
    /// Unrun: written while Cargo is not run.
    #[cfg(all(feature = "memory-store-session", feature = "session-compaction"))]
    #[tokio::test]
    async fn a_recovered_head_canonical_actor_serves_its_turn_after_startup_finalizes_the_outbox() {
        let temp = tempfile::tempdir().expect("tempdir");
        let session_id = {
            let client: Arc<dyn LlmClient> = Arc::new(HistorySummarizingTestClient);
            let (service, adapter, runtime_store, event_store) =
                build_rewrite_audit_failure_memory_service(temp.path(), client);
            let session = Session::new();
            let session_id = session.id().clone();
            materialize_callback_memory_session(&service, &adapter, session).await;
            run_prompt(&adapter, &session_id, "first turn before the compaction").await;
            // The compacting turn's rewrite audit append fails after its
            // boundary committed, so its compaction outbox stays pending into
            // the restart.
            event_store.arm();
            let outcome = run_prompt_capture(&adapter, &session_id, "second turn compacts").await;
            assert_eq!(
                event_store.failed_rewrite_appends(),
                1,
                "test setup must fail exactly the post-commit rewrite audit append; outcome={outcome:?}"
            );
            let runtime_id = meerkat_runtime::LogicalRuntimeId::for_session(&session_id);
            assert_eq!(
                runtime_store
                    .load_pending_compaction_projections(&runtime_id)
                    .await
                    .expect("load the outbox before the restart")
                    .len(),
                1,
                "the compaction outbox stays pending into the restart"
            );
            wait_for_canonical_unregister_completion(&adapter, &session_id).await;
            session_id
        };

        let client: Arc<dyn LlmClient> = Arc::new(HistorySummarizingTestClient);
        let (service, adapter, runtime_store, _event_store) =
            build_rewrite_audit_failure_memory_service(temp.path(), client);
        let runtime_id = meerkat_runtime::LogicalRuntimeId::for_session(&session_id);
        let projection_store =
            meerkat::SqliteSessionStore::open(temp.path().join("sessions.sqlite3"))
                .expect("open the session projection store after the restart");
        let resume_source = projection_store
            .load(&session_id)
            .await
            .expect("load the session after the restart")
            .expect("the session survives the restart");
        assert!(
            !resume_source
                .compaction_projection_intents()
                .expect("read the carried compaction intents")
                .is_empty(),
            "the recovered actor is built from the head that still carries the intent"
        );
        materialize_callback_memory_session(&service, &adapter, resume_source).await;
        tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                if runtime_store
                    .load_pending_compaction_projections(&runtime_id)
                    .await
                    .expect("poll the recovering outbox")
                    .is_empty()
                {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("startup recovery finalizes the pending outbox");

        run_prompt(&adapter, &session_id, "first turn of the recovered actor").await;
    }

    /// An executor that forwards every hook except the compaction
    /// finalization adoption, whose typed default refuses: an executor (or a
    /// session service wrapper) written before that hook existed.
    #[cfg(all(feature = "memory-store-session", feature = "session-compaction"))]
    struct FinalizationHookLessExecutor {
        inner: Box<dyn meerkat_core::lifecycle::CoreExecutor>,
    }

    #[cfg(all(feature = "memory-store-session", feature = "session-compaction"))]
    #[async_trait::async_trait]
    impl meerkat_core::lifecycle::CoreExecutor for FinalizationHookLessExecutor {
        fn supports_work_authorization(&self) -> bool {
            self.inner.supports_work_authorization()
        }
        fn boundary_handle(
            &self,
        ) -> Option<Arc<dyn meerkat_core::lifecycle::core_executor::CoreExecutorBoundaryHandle>>
        {
            self.inner.boundary_handle()
        }
        fn interrupt_handle(
            &self,
        ) -> Option<Arc<dyn meerkat_core::lifecycle::core_executor::CoreExecutorInterruptHandle>>
        {
            self.inner.interrupt_handle()
        }
        fn publication_handle(
            &self,
        ) -> Option<Arc<dyn meerkat_core::lifecycle::core_executor::CoreExecutorPublicationHandle>>
        {
            self.inner.publication_handle()
        }
        fn machine_managed_post_stop_unregister(&self) -> bool {
            self.inner.machine_managed_post_stop_unregister()
        }
        fn post_stop_cleanup_handle(
            &self,
        ) -> Option<
            Arc<dyn meerkat_core::lifecycle::core_executor::CoreExecutorPostStopCleanupHandle>,
        > {
            self.inner.post_stop_cleanup_handle()
        }
        fn turn_finalization_boundary_handle(
            &self,
        ) -> Option<
            Arc<
                dyn meerkat_core::lifecycle::core_executor::CoreExecutorTurnFinalizationBoundaryHandle,
            >,
        >{
            self.inner.turn_finalization_boundary_handle()
        }
        fn pre_dequeue_handle(
            &self,
        ) -> Option<Arc<dyn meerkat_core::lifecycle::core_executor::CoreExecutorPreDequeueHandle>>
        {
            self.inner.pre_dequeue_handle()
        }
        fn transcript_notice_handle(
            &self,
        ) -> Option<
            Arc<dyn meerkat_core::lifecycle::core_executor::CoreExecutorTranscriptNoticeHandle>,
        > {
            self.inner.transcript_notice_handle()
        }
        fn state_first_dispatch(
            &mut self,
            run_id: &meerkat_core::lifecycle::RunId,
            first_dispatch: meerkat_core::lifecycle::RunFirstDispatch,
        ) {
            self.inner.state_first_dispatch(run_id, first_dispatch);
        }
        async fn apply(
            &mut self,
            run_id: meerkat_core::lifecycle::RunId,
            primitive: meerkat_core::lifecycle::run_primitive::RunPrimitive,
        ) -> Result<
            meerkat_core::lifecycle::core_executor::CoreApplyOutput,
            meerkat_core::lifecycle::core_executor::CoreExecutorError,
        > {
            self.inner.apply(run_id, primitive).await
        }
        async fn checkpoint_committed_session_snapshot(
            &mut self,
            snapshot: Arc<Vec<u8>>,
        ) -> Result<(), meerkat_core::lifecycle::core_executor::CoreExecutorError> {
            self.inner
                .checkpoint_committed_session_snapshot(snapshot)
                .await
        }
        async fn acknowledge_committed_session_boundary(
            &mut self,
            authority: &meerkat_core::CommittedSessionBoundaryAuthority,
        ) -> Result<(), meerkat_core::lifecycle::core_executor::CoreExecutorError> {
            self.inner
                .acknowledge_committed_session_boundary(authority)
                .await
        }
        async fn reconcile_committed_compaction_projections(
            &mut self,
            intents: &[meerkat_core::CompactionProjectionIntent],
        ) -> Result<(), meerkat_core::lifecycle::core_executor::CoreExecutorError> {
            self.inner
                .reconcile_committed_compaction_projections(intents)
                .await
        }
        async fn abort_uncommitted_compaction_projections(
            &mut self,
        ) -> Result<(), meerkat_core::lifecycle::core_executor::CoreExecutorError> {
            self.inner.abort_uncommitted_compaction_projections().await
        }
        async fn abort_rejected_run_projections(
            &mut self,
        ) -> Result<(), meerkat_core::lifecycle::core_executor::CoreExecutorError> {
            self.inner.abort_rejected_run_projections().await
        }
        async fn publish_interaction_terminals(
            &mut self,
            events: &[meerkat_core::AgentEvent],
        ) -> Result<
            Vec<meerkat_core::lifecycle::core_executor::CoreInteractionTerminalPublicationReceipt>,
            meerkat_core::lifecycle::core_executor::CoreExecutorError,
        > {
            self.inner.publish_interaction_terminals(events).await
        }
        async fn publish_boundary_appends_discarded(
            &mut self,
            discarded: &meerkat_core::event::BoundaryAppendsDiscarded,
        ) -> Result<(), meerkat_core::lifecycle::core_executor::CoreExecutorError> {
            self.inner
                .publish_boundary_appends_discarded(discarded)
                .await
        }
        async fn cancel_after_boundary(
            &mut self,
            reason: String,
        ) -> Result<(), meerkat_core::lifecycle::core_executor::CoreExecutorError> {
            self.inner.cancel_after_boundary(reason).await
        }
        async fn stop_runtime_executor(
            &mut self,
            reason: String,
        ) -> Result<(), meerkat_core::lifecycle::core_executor::CoreExecutorError> {
            self.inner.stop_runtime_executor(reason).await
        }
        async fn cleanup_after_runtime_stop_terminalized(
            &mut self,
        ) -> Result<(), meerkat_core::lifecycle::core_executor::CoreExecutorError> {
            self.inner.cleanup_after_runtime_stop_terminalized().await
        }
    }

    /// An executor without the finalization adoption hook (its typed default
    /// refuses) leaves the live actor unadopted, and the runtime carries on:
    /// the compacting turn still completes, the session stays registered, and
    /// a later input is accepted. RED before: a refused adoption was a
    /// finalization failure, so the committed run was reported failed and the
    /// runtime executor stopped. Unrun: written while Cargo is not run.
    #[cfg(all(feature = "memory-store-session", feature = "session-compaction"))]
    #[tokio::test]
    async fn an_executor_without_the_finalization_hook_keeps_the_runtime_serving() {
        let temp = tempfile::tempdir().expect("tempdir");
        let client: Arc<dyn LlmClient> = Arc::new(HistorySummarizingTestClient);
        let (service, adapter, runtime_store, _event_store) =
            build_rewrite_audit_failure_memory_service(temp.path(), client);
        let session = Session::new();
        let session_id = session.id().clone();
        let service_for_executor = Arc::clone(&service);
        let adapter_for_executor = Arc::clone(&adapter);
        Box::pin(materialize_session(
            &service,
            &adapter,
            session,
            callback_memory_request(),
            move |session_id| -> Box<dyn meerkat_core::lifecycle::CoreExecutor> {
                Box::new(FinalizationHookLessExecutor {
                    inner: default_persistent_executor(
                        service_for_executor,
                        adapter_for_executor,
                        session_id,
                    ),
                })
            },
        ))
        .await
        .expect("materialize the session under the hook-less executor");

        run_prompt(&adapter, &session_id, "first turn before the compaction").await;
        run_prompt(&adapter, &session_id, "second turn compacts").await;

        let committed = service
            .load_authoritative_session(&session_id)
            .await
            .expect("load the compacted session")
            .expect("the compacted session exists");
        assert!(
            has_compaction_summary(&committed),
            "test setup failed: the second turn did not compact; messages: {:?}",
            user_texts(&committed)
        );
        let runtime_id = meerkat_runtime::LogicalRuntimeId::for_session(&session_id);
        assert!(
            runtime_store
                .load_pending_compaction_projections(&runtime_id)
                .await
                .expect("load the compaction outbox")
                .is_empty(),
            "the compaction outbox is finalized even though the actor was not adopted"
        );
        assert!(
            adapter.contains_session(&session_id).await,
            "the runtime keeps the session registered"
        );
        let (_outcome, handle) = adapter
            .accept_input_with_completion(
                &session_id,
                Input::Prompt(PromptInput::new("a later input", None)),
            )
            .await
            .expect("the runtime still accepts input");
        assert!(
            handle.is_some(),
            "the accepted input has a completion handle"
        );
    }

    /// On the legacy whole-blob profile, a rejected RuntimeStore atomic
    /// boundary has no committed outbox authority. The run's end-of-run save
    /// had already written the compaction rewrite and its intent into the
    /// run's provisional tail, so the live abort releases the compaction to
    /// that tail's settlement instead of deleting its invisible HNSW stage:
    /// the stage is kept, never query-visible, and with no committed
    /// authority a later reconciliation aborts it as an orphan.
    #[cfg(all(feature = "memory-store-session", feature = "session-compaction"))]
    #[tokio::test]
    async fn atomic_apply_failure_releases_a_tail_carried_compaction_stage() {
        let temp = tempfile::tempdir().expect("tempdir");
        let compaction_attempts = Arc::new(AtomicUsize::new(0));
        let client: Arc<dyn LlmClient> = Arc::new(CompactionFailureTrackingClient::new(
            false,
            Arc::clone(&compaction_attempts),
        ));
        let (service, adapter, fault_store, runtime_store) =
            build_atomic_apply_failure_memory_service(temp.path(), client);
        let session = Session::new();
        let session_id = session.id().clone();
        materialize_callback_memory_session(&service, &adapter, session).await;
        run_prompt(
            &adapter,
            &session_id,
            "source that would be projected if the boundary committed",
        )
        .await;

        let runtime_id = meerkat_runtime::LogicalRuntimeId::for_session(&session_id);
        let baseline_snapshot = runtime_store
            .load_session_snapshot(&runtime_id)
            .await
            .expect("load baseline runtime snapshot")
            .expect("first turn must commit a runtime snapshot");
        let baseline: Session =
            serde_json::from_slice(&baseline_snapshot).expect("baseline snapshot is a session");
        assert!(!has_compaction_summary(&baseline));

        fault_store.arm();
        let outcome = run_prompt_capture(
            &adapter,
            &session_id,
            "second turn stages compaction then fails atomic apply",
        )
        .await;
        assert!(
            matches!(
                outcome,
                Ok(CompletionOutcome::CompletedWithFinalizationFailure { .. }
                    | CompletionOutcome::RuntimeTerminated { .. })
                    | Err(_)
            ),
            "a rejected runtime boundary must not report success: {outcome:?}"
        );
        assert_eq!(
            compaction_attempts.load(Ordering::SeqCst),
            1,
            "test setup must reach the compaction stage before atomic_apply fails"
        );
        assert_eq!(
            runtime_store
                .load_session_snapshot(&runtime_id)
                .await
                .expect("reload runtime snapshot after rejected atomic apply"),
            Some(baseline_snapshot),
            "the rejected atomic boundary must leave the old transcript authoritative"
        );
        assert!(
            runtime_store
                .load_pending_compaction_projections(&runtime_id)
                .await
                .expect("load outbox after rejected atomic apply")
                .is_empty(),
            "a pre-commit failure must leave no runtime outbox authority"
        );

        let memory_store =
            meerkat_memory::HnswMemoryStore::open(temp.path().join("sessions").join("memory"))
                .expect("reopen HNSW memory after rejected atomic apply");
        let cleanup = memory_store
            .reconcile_compaction_stages(
                &meerkat_core::MemoryOwner::canonical_session(session_id.clone()),
                &[],
            )
            .await
            .expect("reconcile empty authority after the live release");
        assert_eq!(
            cleanup.aborted_orphans, 1,
            "the live abort keeps the tail-carried stage; with no committed authority the \
             reconciliation aborts it as the one orphan"
        );
        let page = memory_store
            .enumerate_scoped(
                &MemorySearchScope::for_session(session_id),
                MemoryEnumerationRequest {
                    limit: 64,
                    offset: 0,
                    source_overlap: None,
                    indexed_after: None,
                },
            )
            .await
            .expect("enumerate memory after rejected atomic apply");
        assert!(
            page.records.is_empty(),
            "an uncommitted compaction stage must never become query-visible"
        );
    }

    /// A failed compaction attempt is durable across restart, but an actively
    /// oversized history must retry immediately because cadence is only a cost
    /// guard and cannot veto capacity recovery. Each lifetime is its own
    /// process, so the writer really dies with its failed attempt recorded.
    #[test]
    fn failed_compaction_attempt_pressure_retry_survives_cold_restart() {
        run_process_phases(
            "tests::failed_compaction_attempt_pressure_retry_survives_cold_restart_process_child",
        );
    }

    /// Exact-filtered child entrypoint for the parent above; a no-op during
    /// the ordinary test binary run.
    #[tokio::test]
    async fn failed_compaction_attempt_pressure_retry_survives_cold_restart_process_child() {
        let Some((phase, root)) = process_child_phase() else {
            return;
        };
        let session_id_path = root.join("cross-process-session-id");
        if phase == "write" {
            let first_lifetime_attempts = Arc::new(AtomicUsize::new(0));
            let client: Arc<dyn LlmClient> = Arc::new(CompactionFailureTrackingClient::new(
                true,
                Arc::clone(&first_lifetime_attempts),
            ));
            let (service, adapter) = build_service_with_client(root.as_path(), client).await;
            let session = Session::new();
            let session_id = session.id().clone();
            materialize(&service, &adapter, session).await;
            run_prompt(&adapter, &session_id, "first turn before failed compaction").await;
            run_prompt(&adapter, &session_id, "second turn attempts compaction").await;

            assert_eq!(
                first_lifetime_attempts.load(Ordering::SeqCst),
                1,
                "the writer process must execute exactly one failed compaction attempt"
            );
            let persisted = service
                .load_authoritative_session(&session_id)
                .await
                .expect("authoritative load after failed compaction")
                .expect("session should exist");
            let cadence = compaction_cadence(&persisted);
            assert_eq!(cadence.session_boundary_index, 2);
            assert_eq!(cadence.last_compaction_boundary_index, None);
            assert_eq!(cadence.last_compaction_attempt_boundary_index, Some(1));
            // The writer process exits without archiving or retiring anything.
            std::fs::write(&session_id_path, format!("{session_id}\n"))
                .expect("record the session id for the reader process");

            return;
        }
        let session_id = meerkat::SessionId::parse(
            std::fs::read_to_string(&session_id_path)
                .expect("read the writer's session id")
                .trim(),
        )
        .expect("the writer recorded a valid session id");
        let restarted_attempts = Arc::new(AtomicUsize::new(0));
        let client: Arc<dyn LlmClient> = Arc::new(CompactionFailureTrackingClient::new(
            false,
            Arc::clone(&restarted_attempts),
        ));
        let (service, adapter) = build_service_with_client(root.as_path(), client).await;
        let resume_source = service
            .load_authoritative_session(&session_id)
            .await
            .expect("authoritative load after restart")
            .expect("session should survive restart");
        assert_eq!(
            compaction_cadence(&resume_source).last_compaction_attempt_boundary_index,
            Some(1),
            "the failed-attempt boundary must survive the cold restart"
        );

        materialize(&service, &adapter, resume_source).await;
        run_prompt(
            &adapter,
            &session_id,
            "third turn immediately after failed-attempt restart",
        )
        .await;

        assert_eq!(
            restarted_attempts.load(Ordering::SeqCst),
            1,
            "the first post-restart boundary must retry while history remains over capacity"
        );
        let persisted = service
            .load_authoritative_session(&session_id)
            .await
            .expect("authoritative load after guarded resumed turn")
            .expect("session should still exist");
        let cadence = compaction_cadence(&persisted);
        assert_eq!(cadence.session_boundary_index, 3);
        assert_eq!(cadence.last_compaction_boundary_index, Some(2));
        assert_eq!(cadence.last_compaction_attempt_boundary_index, Some(2));
    }

    /// Like `run_prompt`, but returns the outcome (or the error text) instead
    /// of asserting completion - used for the turn that dies mid-persist.
    async fn run_prompt_capture(
        adapter: &Arc<MeerkatMachine>,
        session_id: &meerkat::SessionId,
        prompt: &str,
    ) -> Result<CompletionOutcome, String> {
        let (_outcome, handle) = adapter
            .accept_input_with_completion(session_id, Input::Prompt(PromptInput::new(prompt, None)))
            .await
            .map_err(|err| format!("accept_input failed: {err}"))?;
        let handle = handle.ok_or_else(|| "missing completion handle".to_string())?;
        match tokio::time::timeout(Duration::from_secs(10), handle.wait()).await {
            Err(_) => Err("prompt timed out".to_string()),
            Ok(Err(err)) => Err(format!("completion waiter failed: {err:?}")),
            Ok(Ok(outcome)) => Ok(outcome),
        }
    }

    async fn wait_for_canonical_unregister_completion(
        adapter: &Arc<MeerkatMachine>,
        session_id: &meerkat::SessionId,
    ) {
        let expected_runtime_id = meerkat_runtime::LogicalRuntimeId::for_session(session_id);
        tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                if !adapter.contains_session(session_id).await {
                    break;
                }
                match adapter.unregister_session(session_id).await {
                    Ok(()) => {}
                    Err(meerkat_runtime::RuntimeDriverError::UnregisterInProgress {
                        runtime_id,
                    }) => {
                        assert_eq!(
                            runtime_id, expected_runtime_id,
                            "unregister coordinator reported the wrong runtime identity"
                        );
                    }
                    Err(error) => {
                        assert!(
                            !adapter.contains_session(session_id).await,
                            "unregister coordinator failed for runtime {expected_runtime_id}: {error}"
                        );
                        break;
                    }
                }
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("unregister coordinator should complete before the process boundary");
        assert!(
            !adapter.contains_session(session_id).await,
            "completed unregister must remove runtime {expected_runtime_id}"
        );
    }

    /// Build a runtime-backed service over explicit sqlite stores (no
    /// wrapper), returning the raw sqlite session store so the test can
    /// inspect the incremental head/strand representation directly.
    fn build_plain_sqlite_service(
        root: &std::path::Path,
    ) -> (
        Arc<PersistentSessionService<FactoryAgentBuilder>>,
        Arc<MeerkatMachine>,
        Arc<meerkat::SqliteSessionStore>,
    ) {
        build_plain_sqlite_service_with(
            root,
            Config::default(),
            Arc::new(HistorySummarizingTestClient),
        )
    }

    fn build_plain_sqlite_service_with(
        root: &std::path::Path,
        config: Config,
        client: Arc<dyn LlmClient>,
    ) -> (
        Arc<PersistentSessionService<FactoryAgentBuilder>>,
        Arc<MeerkatMachine>,
        Arc<meerkat::SqliteSessionStore>,
    ) {
        let sqlite_path = root.join("sessions.sqlite3");
        let raw_row_store =
            Arc::new(meerkat::SqliteSessionStore::open(sqlite_path.clone()).expect("open sqlite"));
        let session_store: Arc<dyn SessionStore> = raw_row_store.clone();
        let runtime_store: Arc<dyn meerkat_runtime::RuntimeStore> = Arc::new(
            meerkat_runtime::store::SqliteRuntimeStore::new_head_canonical(sqlite_path)
                .expect("open runtime sqlite"),
        );
        let blob_store: Arc<dyn meerkat_core::BlobStore> =
            Arc::new(meerkat_store::FsBlobStore::new(root.join("blobs")));
        let bundle = PersistenceBundle::new(session_store, runtime_store, blob_store)
            .expect("construct runtime authority");

        let factory = AgentFactory::new(root.join("sessions"));
        let mut builder = FactoryAgentBuilder::new(factory, config);
        builder.default_llm_client = Some(client);
        let (service, adapter) = build_runtime_backed_service(builder, 4, bundle)
            .expect("compose the runtime-backed service");
        (Arc::new(service), adapter, raw_row_store)
    }

    /// Asks for one `retention_probe` call on each of its first `tool_turns`
    /// ordinary requests, then answers. Every compaction request gets a short
    /// summary.
    #[cfg(feature = "session-compaction")]
    struct ToolLoopTestClient {
        tool_turns: usize,
        ordinary_calls: AtomicUsize,
    }

    #[cfg(feature = "session-compaction")]
    #[async_trait::async_trait]
    impl LlmClient for ToolLoopTestClient {
        fn project_replay_messages(
            &self,
            messages: &[meerkat_core::Message],
        ) -> Result<Vec<meerkat_core::Message>, LlmError> {
            Ok(messages.to_vec())
        }

        fn stream<'a>(&'a self, request: &'a LlmRequest) -> LlmStream<'a> {
            let is_compaction = request
                .messages
                .iter()
                .rev()
                .find_map(|message| match message {
                    meerkat_core::Message::User(user) => Some(user.text_content()),
                    _ => None,
                })
                .is_some_and(|text| text.contains("CONTEXT COMPACTION"));
            let (first, stop) = if is_compaction {
                (
                    LlmEvent::TextDelta {
                        delta: "summary".to_string(),
                        meta: None,
                    },
                    meerkat_core::StopReason::EndTurn,
                )
            } else {
                let call = self.ordinary_calls.fetch_add(1, Ordering::SeqCst);
                if call < self.tool_turns {
                    (
                        LlmEvent::ToolCallComplete {
                            id: format!("probe-{call}"),
                            name: "retention_probe".to_string(),
                            args: serde_json::json!({}),
                            meta: None,
                        },
                        meerkat_core::StopReason::ToolUse,
                    )
                } else {
                    (
                        LlmEvent::TextDelta {
                            delta: "done".to_string(),
                            meta: None,
                        },
                        meerkat_core::StopReason::EndTurn,
                    )
                }
            };
            Box::pin(futures::stream::iter(
                [
                    first,
                    normalized_openai_usage(request),
                    LlmEvent::Done {
                        outcome: LlmDoneOutcome::success(stop),
                    },
                ]
                .into_iter()
                .map(Ok),
            ))
        }

        fn provider(&self) -> meerkat_core::Provider {
            meerkat_core::Provider::Other
        }

        async fn health_check(&self) -> Result<(), LlmError> {
            Ok(())
        }
    }

    /// The one tool [`ToolLoopTestClient`] calls.
    #[cfg(feature = "session-compaction")]
    struct RetentionProbeTool;

    #[cfg(feature = "session-compaction")]
    #[async_trait::async_trait]
    impl meerkat_core::AgentToolDispatcher for RetentionProbeTool {
        fn tools(&self) -> Arc<[Arc<meerkat_core::ToolDef>]> {
            Arc::from([Arc::new(meerkat_core::ToolDef::new(
                "retention_probe",
                "returns ok",
                serde_json::json!({ "type": "object" }),
            ))])
        }

        async fn dispatch(
            &self,
            call: meerkat_core::ToolCallView<'_>,
        ) -> Result<meerkat_core::ToolDispatchOutcome, meerkat_core::ToolError> {
            Ok(meerkat_core::ToolResult::new(call.id.to_string(), "ok".to_string(), false).into())
        }
    }

    /// One run of `TOOL_TURNS` tool calls compacts before every model call
    /// after the second, and checkpoints only when it ends. Nothing comes
    /// before the run, so each compaction folds the run's own completed
    /// rounds and keeps its newest; before the second call the only round is
    /// the newest, so nothing is folded there. A HeadCanonical session keeps
    /// the rewrite bodies its durable head does not cover yet; the run must
    /// still keep, and commit, no more than the retention.
    #[cfg(feature = "session-compaction")]
    #[tokio::test]
    async fn a_long_run_commits_its_history_within_the_retention() {
        const TOOL_TURNS: usize = 6;
        const RETAINED: usize = 2;
        let temp = tempfile::tempdir().expect("tempdir");
        let mut config = Config::default();
        config.compaction.min_turns_between_compactions = 1;
        config.compaction.history_retained_rewrites = RETAINED;
        let (service, adapter, _raw_store) = build_plain_sqlite_service_with(
            temp.path(),
            config,
            Arc::new(ToolLoopTestClient {
                tool_turns: TOOL_TURNS,
                ordinary_calls: AtomicUsize::new(0),
            }),
        );
        let session = Session::new();
        let session_id = session.id().clone();
        let mut request = create_request();
        let build = request
            .build
            .as_mut()
            .expect("compaction request must carry build options");
        build.external_tools = Some(Arc::new(RetentionProbeTool));
        build.override_builtins = meerkat_core::ToolCategoryOverride::Disable;
        let service_for_executor = Arc::clone(&service);
        let adapter_for_executor = Arc::clone(&adapter);
        Box::pin(materialize_session(
            &service,
            &adapter,
            session,
            request,
            move |session_id| {
                default_persistent_executor(service_for_executor, adapter_for_executor, session_id)
            },
        ))
        .await
        .expect("materialize session");

        run_prompt(&adapter, &session_id, "start the tool loop").await;

        let committed = service
            .load_authoritative_session(&session_id)
            .await
            .expect("authoritative load after the run")
            .expect("session should exist");
        let graph = committed
            .transcript_history_state()
            .expect("graph decodes")
            .expect("the run compacted");
        assert_eq!(
            graph.commit_count(),
            TOOL_TURNS - 1,
            "one compaction rewrite before each model call after the second"
        );
        let retained = graph.commit_count() - graph.retired_count();
        assert!(
            retained <= RETAINED,
            "after {} compactions in one run the committed session keeps {retained} rewrite \
             bodies; the retention is {RETAINED}",
            graph.commit_count()
        );
    }

    /// Answers "hello" to "hi". For any other prompt it calls
    /// `retention_probe` once and answers "done" once it sees the call's
    /// result. A compaction request gets a short summary, counted.
    #[cfg(feature = "session-compaction")]
    struct AnsweredThenLargeResultClient {
        summary_requests: AtomicUsize,
        tool_calls: AtomicUsize,
    }

    #[cfg(feature = "session-compaction")]
    #[async_trait::async_trait]
    impl LlmClient for AnsweredThenLargeResultClient {
        fn project_replay_messages(
            &self,
            messages: &[meerkat_core::Message],
        ) -> Result<Vec<meerkat_core::Message>, LlmError> {
            Ok(messages.to_vec())
        }

        fn stream<'a>(&'a self, request: &'a LlmRequest) -> LlmStream<'a> {
            let last_user = request
                .messages
                .iter()
                .rev()
                .find_map(|message| match message {
                    meerkat_core::Message::User(user) => Some(user.text_content()),
                    _ => None,
                })
                .unwrap_or_default();
            let text = |text: &str| {
                (
                    LlmEvent::TextDelta {
                        delta: text.to_string(),
                        meta: None,
                    },
                    meerkat_core::StopReason::EndTurn,
                )
            };
            let sees_a_result = request
                .messages
                .iter()
                .any(|message| matches!(message, meerkat_core::Message::ToolResults { .. }));
            let (first, stop) = if last_user.contains("CONTEXT COMPACTION") {
                self.summary_requests.fetch_add(1, Ordering::SeqCst);
                text("summary")
            } else if last_user == "hi" {
                text("hello")
            } else if sees_a_result {
                text("done")
            } else {
                self.tool_calls.fetch_add(1, Ordering::SeqCst);
                (
                    LlmEvent::ToolCallComplete {
                        id: "probe-large".to_string(),
                        name: "retention_probe".to_string(),
                        args: serde_json::json!({}),
                        meta: None,
                    },
                    meerkat_core::StopReason::ToolUse,
                )
            };
            Box::pin(futures::stream::iter(
                [
                    first,
                    normalized_openai_usage(request),
                    LlmEvent::Done {
                        outcome: LlmDoneOutcome::success(stop),
                    },
                ]
                .into_iter()
                .map(Ok),
            ))
        }

        fn provider(&self) -> meerkat_core::Provider {
            meerkat_core::Provider::Other
        }

        async fn health_check(&self) -> Result<(), LlmError> {
            Ok(())
        }
    }

    /// `retention_probe`, answering with a 600 KB listing.
    #[cfg(feature = "session-compaction")]
    struct LargeResultProbeTool;

    #[cfg(feature = "session-compaction")]
    #[async_trait::async_trait]
    impl meerkat_core::AgentToolDispatcher for LargeResultProbeTool {
        fn tools(&self) -> Arc<[Arc<meerkat_core::ToolDef>]> {
            Arc::from([Arc::new(meerkat_core::ToolDef::new(
                "retention_probe",
                "returns a large listing",
                serde_json::json!({ "type": "object" }),
            ))])
        }

        async fn dispatch(
            &self,
            call: meerkat_core::ToolCallView<'_>,
        ) -> Result<meerkat_core::ToolDispatchOutcome, meerkat_core::ToolError> {
            Ok(
                meerkat_core::ToolResult::new(call.id.to_string(), "r".repeat(600_000), false)
                    .into(),
            )
        }
    }

    /// The field shape with the default compactor: one short exchange, then
    /// a run whose one tool result is 600 KB. The result pushes the history
    /// over the threshold at the run's round boundary, and the compaction
    /// folds the earlier exchange, which is complete, whole: it commits with
    /// one summary request, and the run's prompt, call and result stay
    /// verbatim, so the call runs once. Before, the default compactor kept
    /// the answered exchange's request verbatim when handed the rows before
    /// the run, the rebuild did not shrink, and the compaction failed.
    #[cfg(feature = "session-compaction")]
    #[tokio::test]
    async fn a_large_result_after_a_short_exchange_compacts_the_exchange_once() {
        let temp = tempfile::tempdir().expect("tempdir");
        let mut config = Config::default();
        config.compaction.auto_compact_threshold = 100_000;
        config.compaction.auto_compact_threshold_explicit = true;
        config.compaction.recent_turn_budget = 4;
        let client = Arc::new(AnsweredThenLargeResultClient {
            summary_requests: AtomicUsize::new(0),
            tool_calls: AtomicUsize::new(0),
        });
        let (service, adapter, _raw_store) =
            build_plain_sqlite_service_with(temp.path(), config, client.clone());
        let session = Session::new();
        let session_id = session.id().clone();
        let mut request = create_request();
        let build = request
            .build
            .as_mut()
            .expect("compaction request must carry build options");
        build.external_tools = Some(Arc::new(LargeResultProbeTool));
        build.override_builtins = meerkat_core::ToolCategoryOverride::Disable;
        let service_for_executor = Arc::clone(&service);
        let adapter_for_executor = Arc::clone(&adapter);
        Box::pin(materialize_session(
            &service,
            &adapter,
            session,
            request,
            move |session_id| {
                default_persistent_executor(service_for_executor, adapter_for_executor, session_id)
            },
        ))
        .await
        .expect("materialize session");

        run_prompt(&adapter, &session_id, "hi").await;
        run_prompt(&adapter, &session_id, "list everything").await;

        let committed = service
            .load_authoritative_session(&session_id)
            .await
            .expect("authoritative load after the run")
            .expect("session should exist");
        assert_eq!(
            client.summary_requests.load(Ordering::SeqCst),
            1,
            "one compaction"
        );
        assert_eq!(
            client.tool_calls.load(Ordering::SeqCst),
            1,
            "the call ran once"
        );
        assert!(
            has_compaction_summary(&committed),
            "the compaction committed"
        );
        let texts = user_texts(&committed);
        assert!(
            !texts.iter().any(|text| text == "hi"),
            "the answered exchange is folded whole: {texts:?}"
        );
        assert!(
            texts.iter().any(|text| text == "list everything"),
            "the run's prompt stays: {texts:?}"
        );
        assert!(
            committed.messages().iter().any(|message| matches!(
                message,
                meerkat_core::Message::ToolResults { results, .. }
                    if results[0].text_content().len() == 600_000
            )),
            "the run's result stays whole"
        );
    }

    /// Incremental-store cold-resume equality through the real sqlite store:
    /// create, turn, compact, kill, resume, turn. Pins the incremental-persistence
    /// contract end to end - the session never writes a legacy whole-blob
    /// row, the persisted head SHRINKS across the compaction, cold resume
    /// reads are head + one strand range, and the resumed transcript is
    /// byte-equal to the pre-kill authority.
    #[tokio::test]
    async fn cold_restart_resume_after_compaction_incremental_head_representation() {
        use meerkat_core::session_store::IncrementalSessionStore;

        let temp = tempfile::tempdir().expect("tempdir");

        // First host lifetime: create + enough turns that compaction not only
        // injects a summary but genuinely SHRINKS the transcript (older turns
        // discarded under the recent-turn budget).
        let (session_id, pre_kill_digest) = {
            let (service, adapter, raw_store) = build_plain_sqlite_service(temp.path());
            let session = Session::new();
            let session_id = session.id().clone();
            materialize(&service, &adapter, session).await;
            for turn in 0..6 {
                run_prompt(&adapter, &session_id, &format!("pre-restart turn {turn}")).await;
            }

            let compacted = service
                .load_authoritative_session(&session_id)
                .await
                .expect("authoritative load after compaction turn")
                .expect("session should exist");
            assert!(
                has_compaction_summary(&compacted),
                "test setup failed: compaction did not run before the restart"
            );

            // The incremental representation is canonical: a head row exists,
            // the head strand covers exactly the live transcript, and no
            // legacy whole-blob row was ever written for this session.
            let inc: Arc<dyn IncrementalSessionStore> = (raw_store.clone()
                as Arc<dyn SessionStore>)
                .as_incremental()
                .expect("sqlite store must expose the incremental capability");
            let head = inc
                .load_head(&session_id)
                .await
                .expect("load_head")
                .expect("head row must exist for an incremental session");
            assert!(head.rewrite_count >= 1, "compaction must adopt a rewrite");
            let slim = raw_store
                .load(&session_id)
                .await
                .expect("slim load")
                .expect("session persisted");
            assert_eq!(slim.messages().len() as u64, head.message_count);
            // The adopted rewrite retains a parent body LONGER than its
            // revision: the persisted head genuinely shrank.
            let rewrites = inc.load_rewrites(&session_id).await.expect("load_rewrites");
            assert!(!rewrites.is_empty());
            assert!(
                rewrites
                    .iter()
                    .any(|record| record.commit.messages_after < record.commit.messages_before),
                "at least one adopted rewrite must shrink the transcript"
            );
            // The head row carries no inline graph bytes, but the store-owned
            // edge rows must be rebound onto the loaded domain Session.
            assert_eq!(
                rewrite_commit_count(&slim) as u64,
                head.rewrite_count,
                "load must restore the exact out-of-line compact graph"
            );

            let digest =
                meerkat_core::transcript_messages_digest(compacted.messages()).expect("digest");
            // Cold stop: the host dies without archiving or retiring anything.
            (session_id, digest)
        };

        // Second host lifetime: cold resume = head + ONE strand range.
        let (service, adapter, raw_store) = build_plain_sqlite_service(temp.path());
        let inc: Arc<dyn IncrementalSessionStore> = (raw_store.clone() as Arc<dyn SessionStore>)
            .as_incremental()
            .expect("incremental capability");
        let head = inc
            .load_head(&session_id)
            .await
            .expect("load_head")
            .expect("head row survives the restart");
        let strand_rows = inc
            .load_messages(&session_id, &head.strand, 0..head.message_count)
            .await
            .expect("one strand range read");
        assert_eq!(
            meerkat_core::transcript_messages_digest(&strand_rows).expect("digest"),
            head.head_revision,
            "head + one strand range must reproduce the live transcript"
        );

        let resume_source = service
            .load_authoritative_session(&session_id)
            .await
            .expect("authoritative load after restart")
            .expect("session should survive restart");
        assert!(
            has_compaction_summary(&resume_source),
            "resume source must carry the compacted transcript"
        );

        materialize(&service, &adapter, resume_source).await;
        run_prompt(&adapter, &session_id, "third turn after restart").await;

        let final_session = service
            .load_authoritative_session(&session_id)
            .await
            .expect("authoritative load after resumed turn")
            .expect("session should still exist");
        let texts = user_texts(&final_session);
        assert!(
            texts.iter().any(|t| t.contains("third turn after restart")),
            "the post-restart turn must be recorded: {texts:?}"
        );
        // A still-oversized resumed history may compact again immediately, so
        // the pre-kill authority is either a live prefix or a digest-exact
        // prefix of a retained rewrite body. In both cases it remains
        // recoverable across the kill and the subsequent rewrite.
        let rewrites = inc.load_rewrites(&session_id).await.expect("load_rewrites");
        let live_prefix_len = digest_prefix_len(final_session.messages(), &pre_kill_digest);
        let retained_prefix_len = rewrites
            .iter()
            .map(|record| digest_prefix_len(&record.parent_body.messages, &pre_kill_digest))
            .max()
            .unwrap_or(0);
        assert!(
            live_prefix_len > 0 || retained_prefix_len > 0,
            "pre-kill transcript must be recoverable from the live head or retained rewrite bodies"
        );
        // The durable representation stays head-canonical after the resumed
        // turn: the head strand covers exactly the live transcript.
        let head = inc
            .load_head(&session_id)
            .await
            .expect("load_head")
            .expect("head row present");
        let slim = raw_store
            .load(&session_id)
            .await
            .expect("slim load")
            .expect("session persisted");
        assert_eq!(slim.messages().len() as u64, head.message_count);
    }

    /// Longest prefix of `messages` whose digest equals `expected_digest`
    /// (0 when none).
    fn digest_prefix_len(messages: &[Message], expected_digest: &str) -> usize {
        for len in (1..=messages.len()).rev() {
            if meerkat_core::transcript_messages_digest(&messages[..len])
                .map(|digest| digest == expected_digest)
                .unwrap_or(false)
            {
                return len;
            }
        }
        0
    }

    /// Multiple compactions including an actual shrink (older turns discarded
    /// under the recent-turn budget) before the cold restart, then resume and
    /// run enough turns to trigger ANOTHER compaction after the restart, so
    /// the post-restart rewrite chain must anchor onto the pre-restart chain.
    #[tokio::test]
    async fn cold_restart_resume_after_compaction_shrink_then_post_restart_compaction() {
        let temp = tempfile::tempdir().expect("tempdir");

        // First host lifetime: enough turns for two compactions; the second
        // compaction discards messages beyond the recent-turn budget (4), so
        // the transcript genuinely shrinks.
        let session_id = {
            let (service, adapter) = build_service(temp.path()).await;
            let session = Session::new();
            let session_id = session.id().clone();
            materialize(&service, &adapter, session).await;
            for turn in 0..6 {
                run_prompt(&adapter, &session_id, &format!("pre-restart turn {turn}")).await;
            }

            let compacted = service
                .load_authoritative_session(&session_id)
                .await
                .expect("authoritative load after compaction turns")
                .expect("session should exist");
            assert!(
                has_compaction_summary(&compacted),
                "test setup failed: compaction did not run before the restart"
            );
            assert!(
                rewrite_commit_count(&compacted) >= 2,
                "test setup failed: expected at least two compaction rewrite commits, got {}",
                rewrite_commit_count(&compacted)
            );
            stand_down(&service, &adapter).await;
            session_id
        };

        // Second host lifetime.
        let (service, adapter) = build_service(temp.path()).await;
        let resume_source = service
            .load_authoritative_session(&session_id)
            .await
            .expect("authoritative load after restart")
            .expect("session should survive restart");

        materialize(&service, &adapter, resume_source).await;
        // Run enough post-restart turns that the cadence guard
        // (min_turns_between_compactions = 3) expires and compaction fires
        // again on the restarted authority.
        for turn in 0..4 {
            run_prompt(&adapter, &session_id, &format!("post-restart turn {turn}")).await;
        }

        let final_session = service
            .load_authoritative_session(&session_id)
            .await
            .expect("authoritative load after resumed turns")
            .expect("session should still exist");
        let texts = user_texts(&final_session);
        assert!(
            texts.iter().any(|t| t.contains("post-restart turn 3")),
            "the post-restart turns must be recorded: {texts:?}"
        );
    }
}
