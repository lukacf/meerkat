//! A2 decouple: the BASIC agent-memory surface (recorder `memory` tool +
//! build-time injection + Memory panel store) works on the classic mob path
//! for any member keyed on its meerkat `AgentIdentity`, WITHOUT a roster
//! provider or an `IdentityRuntime`. The identity-first path (roster present)
//! is untouched — its own suites cover it.
#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use axum::body::{Body, to_bytes};
use axum::http::{Request, StatusCode, header};
use meerkat_client::{LlmClient, LlmDoneOutcome, LlmError, LlmEvent, LlmRequest};
use meerkat_core::types::StopReason;
use meerkat_meta::memory::MemoryAuthor;
use meerkat_meta::{
    AgentMemoryConfig, AgentMemoryPerTurnInjection, AgentMemoryProvider, AgentMemorySelection,
    AuthPolicy, BigQueryNaming, ConsolePolicy, MemoryKind, MemoryScope, NewMemoryRecord,
    RuntimeDecisionInputs, RuntimeOpsPolicy, SqliteAgentMemoryStore, TrustedOidcRuntimeConfig,
    UnifiedRuntime, build_runtime_decision_state,
};
use meerkat_mob::{MobDefinition, SpawnMemberSpec};
use serde_json::{Value, json};
use tower::ServiceExt;

/// Per-test mob id counter: 0.8.23's fail-closed in-proc registration
/// means concurrently running tests must not share a supervisor route.
static NEXT_TEST_MOB_ID: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Per-call mob id: 0.8.23's fail-closed in-proc registration means
/// concurrently running tests must not share a supervisor route.
fn classic_mob_toml() -> String {
    format!(
        r#"
[mob]
id = "classic-memory-mob-{}"

[profiles.worker]
model = "gpt-5.5"
runtime_mode = "autonomous_host"
external_addressable = true

[profiles.worker.tools]
comms = true
"#,
        NEXT_TEST_MOB_ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    )
}

fn test_definition() -> MobDefinition {
    MobDefinition::from_toml(&classic_mob_toml()).expect("parse test mob definition")
}

#[test]
fn a_downstream_host_can_construct_the_steward_with_the_released_six_arguments() {
    use meerkat_meta::memory::distiller::SessionStoreTranscriptSource;
    use meerkat_meta::memory::steward::{
        FactoryStewardHandle, StewardConfig, StewardEngine, StewardProfile,
    };

    let dir = tempfile::tempdir().expect("state dir");
    let profile = StewardProfile::embedded_default();
    let handle =
        FactoryStewardHandle::new(dir.path(), meerkat::Config::default(), "fixture", &profile);
    let store = SqliteAgentMemoryStore::open(dir.path()).expect("temporary memory store");
    let transcripts = SessionStoreTranscriptSource::new(Arc::new(meerkat::MemoryStore::new()));
    let steward = StewardEngine::new(
        profile,
        StewardConfig::default(),
        Arc::new(handle),
        Arc::new(store),
        Arc::new(transcripts),
        "fixture",
    );
    assert_eq!(steward.realm(), "fixture");
}

#[tokio::test]
async fn a_legacy_provider_preserves_forget_retries_and_errors_without_reporting_a_revision()
-> Result<(), meerkat_meta::AgentMemoryError> {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use meerkat_meta::identity_first::AgentMemoryForgetResult;
    use meerkat_meta::{AgentMemoryError, AgentMemoryRecallRequest, AgentMemoryRecord};

    struct Legacy(AtomicUsize);

    #[async_trait::async_trait]
    impl AgentMemoryProvider for Legacy {
        async fn recall(
            &self,
            _: AgentMemoryRecallRequest,
        ) -> Result<Vec<AgentMemoryRecord>, AgentMemoryError> {
            Ok(Vec::new())
        }

        async fn forget_record_authored(
            &self,
            scope: &MemoryScope,
            id: &str,
            author: MemoryAuthor,
        ) -> Result<AgentMemoryForgetResult, AgentMemoryError> {
            assert_eq!(scope.realm(), "fixture");
            assert_eq!(id, "requested-revision");
            assert_eq!(author, MemoryAuthor::Application);
            match self.0.fetch_add(1, Ordering::SeqCst) {
                call @ 0..=1 => Ok(AgentMemoryForgetResult {
                    memory_id: "stable-record".into(),
                    deleted: call == 0,
                }),
                _ => Err(AgentMemoryError::Io("fixture write failed".into())),
            }
        }
    }

    let store = Legacy(AtomicUsize::new(0));
    let provider: &dyn AgentMemoryProvider = &store;
    let scope = MemoryScope::Realm {
        realm: "fixture".into(),
    };
    let forget = || {
        provider.forget_record_with_revision_authored(
            &scope,
            "requested-revision",
            MemoryAuthor::Application,
        )
    };
    for deleted in [true, false] {
        let (reply, retired) = forget().await?;
        assert_eq!(reply.memory_id, "stable-record");
        assert_eq!(reply.deleted, deleted);
        assert_eq!(retired, None);
    }
    assert!(
        matches!(forget().await, Err(AgentMemoryError::Io(message)) if message == "fixture write failed")
    );
    assert_eq!(store.0.load(Ordering::SeqCst), 3);
    Ok(())
}

// A commander-like profile that ALSO enables meerkat's built-in tool
// categories (builtins/mob/mob_tasks) — the incident-pack commander shape.
// Guards that the recorder `memory` external tool still registers when those
// categories are on (they compose, they do not suppress it). Diagnoses the
// live finding that the commander reached for `task_create` (a mob_tasks tool)
// instead of `memory`: that is tool *competition*, not a missing recorder.
/// Per-call mob id: 0.8.23's fail-closed in-proc registration means
/// concurrently running tests must not share a supervisor route.
fn commander_like_mob_toml() -> String {
    format!(
        r#"
[mob]
id = "classic-memory-mob-{}"

[profiles.worker]
model = "gpt-5.5"
runtime_mode = "autonomous_host"
external_addressable = true

[profiles.worker.tools]
builtins = true
comms = true
mob = true
mob_tasks = true
"#,
        NEXT_TEST_MOB_ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    )
}

fn commander_like_definition() -> MobDefinition {
    MobDefinition::from_toml(&commander_like_mob_toml()).expect("parse commander-like definition")
}

/// LLM stub that records every request (tool names + full JSON) so tests can
/// assert on the member's build surface: registered tools and the system
/// instructions the memory customizer injected.
#[derive(Clone, Default)]
struct CaptureClient {
    requests: Arc<std::sync::Mutex<Vec<CapturedRequest>>>,
    notify: Arc<tokio::sync::Notify>,
}

#[derive(Clone)]
struct CapturedRequest {
    tool_names: Vec<String>,
    request_json: String,
}

impl CaptureClient {
    fn captured(&self) -> Vec<CapturedRequest> {
        self.requests.lock().unwrap().clone()
    }

    async fn wait_for_request(&self, minimum: usize) -> Vec<CapturedRequest> {
        tokio::time::timeout(Duration::from_secs(20), async {
            loop {
                let captured = self.captured();
                if captured.len() >= minimum {
                    return captured;
                }
                self.notify.notified().await;
            }
        })
        .await
        .expect("member turn should reach the LLM client")
    }
}

impl LlmClient for CaptureClient {
    fn project_replay_messages(
        &self,
        messages: &[meerkat_core::Message],
    ) -> Result<Vec<meerkat_core::Message>, LlmError> {
        Ok(messages.to_vec())
    }

    fn stream<'a>(
        &'a self,
        request: &'a LlmRequest,
    ) -> Pin<Box<dyn futures::Stream<Item = Result<LlmEvent, LlmError>> + Send + 'a>> {
        let captured = CapturedRequest {
            tool_names: request
                .tools
                .iter()
                .map(|tool| tool.name.to_string())
                .collect(),
            request_json: serde_json::to_string(request).unwrap_or_default(),
        };
        self.requests.lock().unwrap().push(captured);
        self.notify.notify_waiters();
        Box::pin(async_stream::stream! {
            yield Ok(LlmEvent::TextDelta {
                delta: "ok".to_string(),
                meta: None,
            });
            yield Ok(LlmEvent::Done {
                outcome: LlmDoneOutcome::success(StopReason::EndTurn),
            });
        })
    }

    fn provider(&self) -> meerkat::Provider {
        meerkat::Provider::OpenAI
    }

    fn health_check<'life0, 'async_trait>(
        &'life0 self,
    ) -> Pin<Box<dyn Future<Output = Result<(), LlmError>> + Send + 'async_trait>>
    where
        'life0: 'async_trait,
        Self: 'async_trait,
    {
        Box::pin(async { Ok(()) })
    }
}

async fn seed_identity_record(
    store: &SqliteAgentMemoryStore,
    identity: &str,
    title: &str,
    body: &str,
) -> String {
    store
        .remember_authored(
            &MemoryScope::Identity {
                realm: "default".to_string(),
                identity: identity.to_string(),
            },
            NewMemoryRecord {
                kind: MemoryKind::Fact,
                title: title.to_string(),
                description: title.to_string(),
                body: body.to_string(),
                tags: vec![],
                evidence: vec![],
                verification: None,
            },
            MemoryAuthor::Operator { principal: None },
        )
        .await
        .expect("seed memory record")
        .memory_id
}

#[tokio::test]
async fn an_operator_purges_the_retired_revision_after_reopening_the_store()
-> Result<(), Box<dyn std::error::Error>> {
    use meerkat_meta::identity_first::agent_memory::AgentMemoryPurgeError;
    use meerkat_meta::memory::capabilities::MemoryPanelStore;
    use meerkat_meta::memory::records::MemoryRecordEdit;

    let dir = tempfile::tempdir()?;
    let scope = |name: &str| MemoryScope::Identity {
        realm: "default".into(),
        identity: name.into(),
    };
    let owner = scope("author");
    let sibling = scope("sibling");
    let operator = || MemoryAuthor::Operator { principal: None };
    let store = SqliteAgentMemoryStore::open(dir.path())?;
    let stable = seed_identity_record(&store, "author", "draft", "first body").await;
    let other = seed_identity_record(&store, "sibling", "control", "keep this").await;
    store
        .edit_authored(
            &owner,
            &stable,
            MemoryRecordEdit {
                body: Some("revised body".into()),
                tags: Some(vec!["edited".into()]),
                ..Default::default()
            },
            operator(),
        )
        .await?;
    let edited = store
        .read_whole(&owner, &stable)
        .await?
        .expect("active record");
    assert_eq!(edited.record_id, stable);
    let revision = edited.record.id;
    assert_ne!(revision, stable);
    assert!(matches!(
        store.purge_authored(&owner, &revision, operator()).await,
        Err(AgentMemoryPurgeError::NotTombstoned {
            status: "active",
            ..
        })
    ));

    let (forgotten, retired) = store
        .forget_record_with_revision_authored(&owner, &stable, operator())
        .await?;
    assert!(forgotten.deleted);
    assert_eq!(forgotten.memory_id, stable);
    assert_eq!(retired.as_deref(), Some(revision.as_str()));
    assert!(store.read_whole(&owner, &stable).await?.is_none());
    drop(store);

    let store = SqliteAgentMemoryStore::open(dir.path())?;
    let retired = retired.expect("SQLite identifies the revision it retired");
    assert!(
        !store
            .purge_authored(&sibling, &retired, operator())
            .await?
            .purged
    );
    let before = store
        .record_by_id("default", &retired)
        .await?
        .expect("retired row");
    assert_eq!(before.body, "revised body", "forget must not purge");
    assert_eq!(before.tags, ["edited"]);
    let receipt = store.purge_authored(&owner, &retired, operator()).await?;
    assert!(receipt.purged);
    assert_eq!(receipt.purged_ids, [retired.as_str(), stable.as_str()]);
    for id in &receipt.purged_ids {
        let row = store
            .record_by_id("default", id)
            .await?
            .expect("purge keeps the row");
        assert_eq!(row.scope, owner);
        assert!(
            row.title.is_empty()
                && row.description.is_empty()
                && row.body.is_empty()
                && row.tags.is_empty()
        );
    }
    assert!(
        !store
            .purge_authored(&owner, &retired, operator())
            .await?
            .purged
    );
    let unaffected = store
        .read_whole(&sibling, &other)
        .await?
        .expect("sibling remains active");
    assert_eq!(unaffected.record.body, "keep this");
    Ok(())
}

#[tokio::test]
async fn a_downstream_steward_applies_its_write_limit_to_real_memory_records() {
    use std::collections::VecDeque;
    use std::sync::Mutex;

    use meerkat_meta::memory::distiller::SessionStoreTranscriptSource;
    use meerkat_meta::memory::steward::{
        DreamOutcome, StewardClientHandle, StewardConfig, StewardEngine, StewardError,
        StewardProfile, StewardWriteScopes,
    };

    struct Replies(Mutex<VecDeque<Value>>);
    #[async_trait::async_trait]
    impl StewardClientHandle for Replies {
        async fn client(&self) -> Result<Arc<dyn LlmClient>, StewardError> {
            let reply = self
                .0
                .lock()
                .unwrap()
                .pop_front()
                .expect("unexpected steward call");
            Ok(Arc::new(meerkat_client::TestClient::new(vec![
                LlmEvent::TextDelta {
                    delta: reply.to_string(),
                    meta: None,
                },
                LlmEvent::Done {
                    outcome: LlmDoneOutcome::success(StopReason::EndTurn),
                },
            ])))
        }

        fn invalidate(&self) {
            panic!("the scripted client needs no credentials");
        }
    }

    let mob = MemoryScope::Mob {
        realm: "default".into(),
        mob: "team".into(),
    };
    for (limit, team_allowed, cross_allowed) in [
        (StewardWriteScopes::All, true, true),
        (StewardWriteScopes::Identity, false, true),
        (StewardWriteScopes::OwnIdentity, false, false),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(SqliteAgentMemoryStore::open(dir.path()).unwrap());
        let source =
            seed_identity_record(&store, "identity:worker", "Source", "Initial observation").await;
        let create = |scope: Value, title: &str, sources: &[&str]| {
            json!({"op": "create", "kind": "fact", "title": title, "body": title,
                "scope": scope, "derived_from": sources})
        };
        let replies = Arc::new(Replies(Mutex::new(VecDeque::from([
            json!({"requests": []}),
            json!({
                "ops": [
                    create(json!({"kind": "mob", "key": "team"}), "Team note", &[]),
                    create(json!({"kind": "identity", "key": "identity:worker"}), "Worker note", &[&source]),
                    create(json!({"kind": "identity", "key": "identity:colleague"}), "Colleague note", &[&source])
                ],
                "proposal_verdicts": [], "quarantine_verdicts": [], "open_loop_escalations": [],
                "contradictions": [], "working_set": []
            }),
        ]))));
        let steward = Arc::new(
            StewardEngine::new(
                StewardProfile::embedded_default(),
                StewardConfig {
                    enabled: true,
                    min_signals: 1,
                    ..Default::default()
                },
                replies.clone(),
                store.clone(),
                Arc::new(SessionStoreTranscriptSource::new(Arc::new(
                    meerkat::MemoryStore::new(),
                ))),
                "default",
            )
            .with_write_scopes(limit),
        );
        steward.note_session_completed();
        let outcome = steward.dream_now().await;
        let DreamOutcome::Completed(run) = outcome else {
            panic!("{limit:?}: {outcome:?}");
        };
        assert!(replies.0.lock().unwrap().is_empty());
        assert_eq!(
            run.ops_committed,
            1 + usize::from(team_allowed) + usize::from(cross_allowed),
            "{limit:?}: {:?}",
            run.skips
        );
        let shared = store
            .manifest(std::slice::from_ref(&mob), meerkat_meta::ManifestTier::Full)
            .await
            .unwrap();
        assert!(
            shared
                .iter()
                .map(|row| row.title.as_str())
                .eq(team_allowed.then_some("Team note")),
            "{limit:?}"
        );
        let mut personal = identity_titles(&store, "default", "identity:worker").await;
        personal.sort();
        assert_eq!(personal, ["Source", "Worker note"], "{limit:?}");
        let colleague = identity_titles(&store, "default", "identity:colleague").await;
        assert!(
            colleague
                .iter()
                .map(String::as_str)
                .eq(cross_allowed.then_some("Colleague note")),
            "{limit:?}"
        );
        assert_eq!(
            run.skips
                .iter()
                .any(|s| s.contains("create op targets mob scope") && s.contains("write_scopes")),
            !team_allowed,
            "{limit:?}: {:?}",
            run.skips
        );
        assert_eq!(
            run.skips
                .iter()
                .any(|s| s.contains("own_identity") && s.contains(&source)),
            !cross_allowed,
            "{limit:?}: {:?}",
            run.skips
        );
    }
}

async fn build_classic_runtime(
    store: SqliteAgentMemoryStore,
    config: AgentMemoryConfig,
    client: CaptureClient,
) -> UnifiedRuntime {
    Box::pin(
        UnifiedRuntime::builder()
            .definition(test_definition())
            .agent_memory(Arc::new(store), config)
            .default_llm_client(Arc::new(client))
            .build(),
    )
    .await
    .expect("classic runtime with agent memory and NO roster must build")
}

// ---------------------------------------------------------------------------
// Build succeeds without a roster; no IdentityRuntime is constructed; the
// panel store is auto-wired.
// ---------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread")]
async fn classic_agent_memory_builds_without_roster_and_without_identity_runtime() {
    let memory_dir = tempfile::tempdir().expect("memory dir");
    let store = SqliteAgentMemoryStore::open(memory_dir.path()).expect("sqlite store");

    let runtime = build_classic_runtime(
        store,
        AgentMemoryConfig::default(),
        CaptureClient::default(),
    )
    .await;

    assert!(
        runtime.identity_runtime().is_none(),
        "classic memory must not construct an IdentityRuntime"
    );
    assert!(
        runtime.identity_first_context().is_none(),
        "classic memory must not construct an identity-first context"
    );
    assert!(
        runtime.memory_panel_store().is_some(),
        "bundled sqlite provider must auto-wire the Memory panel store"
    );
    runtime.mob_handle().stop().await.expect("stop");
}

// ---------------------------------------------------------------------------
// Member builds get the recorder tool + the build-time memory injection.
// ---------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread")]
async fn classic_member_build_registers_recorder_and_injects_memory() {
    let memory_dir = tempfile::tempdir().expect("memory dir");
    let store = SqliteAgentMemoryStore::open(memory_dir.path()).expect("sqlite store");
    seed_identity_record(
        &store,
        "helper",
        "Deploy window",
        "Deploys are frozen on Fridays.",
    )
    .await;

    let client = CaptureClient::default();
    let runtime = build_classic_runtime(
        store,
        AgentMemoryConfig {
            selection: AgentMemorySelection::Always,
            ..AgentMemoryConfig::default()
        },
        client.clone(),
    )
    .await;

    runtime
        .spawn_many(vec![SpawnMemberSpec::from_wire(
            "worker".to_string(),
            "helper".to_string(),
            None,
            None,
            None,
        )])
        .await
        .expect("spawn member on the classic path");
    meerkat_meta::send_message_on_mob(&runtime.mob_handle(), "helper", "hello".to_string())
        .await
        .expect("send message");

    let captured = client.wait_for_request(1).await;
    let first = &captured[0];
    assert!(
        first.tool_names.iter().any(|name| name == "memory"),
        "recorder tool must be registered on the member build: {:?}",
        first.tool_names
    );
    assert!(
        first
            .request_json
            .contains("Deploys are frozen on Fridays."),
        "build-time injection must carry the seeded record body"
    );
    assert!(
        first.request_json.contains("Memory recorder protocol"),
        "recorder protocol instructions must be injected"
    );
    runtime.mob_handle().stop().await.expect("stop");
}

// ---------------------------------------------------------------------------
// Reconcile-spawned members ALSO get the recorder tool. The incident-command
// pack (and every roster-less console example) populates its roster via
// `reconcile`, not `spawn_many`; this guards that the customizer fires on the
// reconcile spawn path too (regression: the panel stayed empty because the
// memory tool never reached reconcile-spawned members).
// ---------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread")]
async fn classic_reconcile_spawned_member_registers_recorder() {
    use meerkat_mob::runtime::reconcile::ReconcileOptions;

    let memory_dir = tempfile::tempdir().expect("memory dir");
    let store = SqliteAgentMemoryStore::open(memory_dir.path()).expect("sqlite store");
    seed_identity_record(
        &store,
        "helper",
        "Deploy window",
        "Deploys are frozen on Fridays.",
    )
    .await;

    let client = CaptureClient::default();
    let runtime = build_classic_runtime(
        store,
        AgentMemoryConfig {
            selection: AgentMemorySelection::Always,
            ..AgentMemoryConfig::default()
        },
        client.clone(),
    )
    .await;

    runtime
        .mob_handle()
        .reconcile(
            vec![SpawnMemberSpec::from_wire(
                "worker".to_string(),
                "helper".to_string(),
                None,
                None,
                None,
            )],
            ReconcileOptions { retire_stale: true },
        )
        .await
        .expect("reconcile roster on the classic path");
    meerkat_meta::send_message_on_mob(&runtime.mob_handle(), "helper", "hello".to_string())
        .await
        .expect("send message");

    let captured = client.wait_for_request(1).await;
    let first = &captured[0];
    assert!(
        first.tool_names.iter().any(|name| name == "memory"),
        "recorder tool must be registered on the reconcile-spawned member: {:?}",
        first.tool_names
    );
    assert!(
        first
            .request_json
            .contains("Deploys are frozen on Fridays."),
        "build-time injection must carry the seeded record body on reconcile"
    );
    runtime.mob_handle().stop().await.expect("stop");
}

// ---------------------------------------------------------------------------
// The recorder `memory` tool survives on a member whose profile also enables
// meerkat's built-in tool categories (builtins/mob/mob_tasks) — the incident
// commander shape. Diagnoses the live finding that the commander called
// `task_create` (a mob_tasks tool) when asked to "remember": the recorder is
// present, so that is tool *competition* in the model's selection, not a
// missing/suppressed recorder.
// ---------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread")]
async fn classic_recorder_survives_alongside_mob_tool_categories() {
    use meerkat_mob::runtime::reconcile::ReconcileOptions;

    let memory_dir = tempfile::tempdir().expect("memory dir");
    let store = SqliteAgentMemoryStore::open(memory_dir.path()).expect("sqlite store");

    let client = CaptureClient::default();
    let runtime = Box::pin(
        UnifiedRuntime::builder()
            .definition(commander_like_definition())
            .agent_memory(Arc::new(store), AgentMemoryConfig::default())
            .default_llm_client(Arc::new(client.clone()))
            .build(),
    )
    .await
    .expect("commander-like classic runtime with agent memory must build");

    runtime
        .mob_handle()
        .reconcile(
            vec![SpawnMemberSpec::from_wire(
                "worker".to_string(),
                "helper".to_string(),
                None,
                None,
                None,
            )],
            ReconcileOptions { retire_stale: true },
        )
        .await
        .expect("reconcile commander-like member");
    meerkat_meta::send_message_on_mob(&runtime.mob_handle(), "helper", "hello".to_string())
        .await
        .expect("send message");

    let captured = client.wait_for_request(1).await;
    let first = &captured[0];
    // Both tools are present in the same (large) surface: the recorder is NOT
    // suppressed by the mob categories — the live "commander used task_create
    // to remember" behavior is model mis-selection among the competing tools,
    // not a missing recorder. Guarding both documents that root cause.
    assert!(
        first.tool_names.iter().any(|name| name == "memory"),
        "recorder `memory` tool must register even when builtins/mob/mob_tasks are enabled: {:?}",
        first.tool_names
    );
    assert!(
        first.tool_names.iter().any(|name| name == "task_create"),
        "the mob_tasks `task_create` tool must also be present (it is what the recorder competes \
         with for \"remember\" instructions): {:?}",
        first.tool_names
    );
    runtime.mob_handle().stop().await.expect("stop");
}

// ---------------------------------------------------------------------------
// A spawn customizer the host set on its MobBootstrapSpec keeps running when
// the builder turns classic agent memory on: the host's customizer runs
// first, then the memory customizer.
// ---------------------------------------------------------------------------

/// Labels every member spawn the way a host spawn customizer may.
struct HostLabelCustomizer;

impl meerkat_mob::SpawnMemberCustomizer for HostLabelCustomizer {
    fn customize_spawn(
        &self,
        _ctx: &meerkat_mob::SpawnCustomizationContext,
        spec: &mut SpawnMemberSpec,
    ) -> Result<(), meerkat_mob::MobError> {
        spec.labels
            .get_or_insert_with(std::collections::BTreeMap::new)
            .insert("host_customizer".to_string(), "ran".to_string());
        Ok(())
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn classic_memory_keeps_the_spawn_customizer_a_bootstrap_spec_carries() {
    let memory_dir = tempfile::tempdir().expect("memory dir");
    let store = SqliteAgentMemoryStore::open(memory_dir.path()).expect("sqlite store");
    let session_dir = tempfile::tempdir().expect("session dir");
    let client = CaptureClient::default();
    let spec = meerkat_meta::MobBootstrapSpec::ephemeral(
        test_definition(),
        meerkat_mob::MobStorage::in_memory(),
        session_dir.path().to_path_buf(),
        4,
        None,
    )
    .expect("ephemeral bootstrap spec")
    .with_options(meerkat_meta::MobBootstrapOptions {
        allow_ephemeral_sessions: true,
        notify_orchestrator_on_resume: true,
        default_llm_client: Some(Arc::new(client.clone())),
    })
    .with_spawn_member_customizer(Arc::new(HostLabelCustomizer));
    let runtime = Box::pin(
        UnifiedRuntime::builder()
            .mob_spec(spec)
            .module_config(meerkat_meta::MetaConfig {
                modules: Vec::new(),
                discovery: meerkat_meta::DiscoverySpec {
                    namespace: "classic-memory-host-customizer".to_string(),
                    modules: Vec::new(),
                },
                pre_spawn: Vec::new(),
            })
            .timeout(Duration::from_secs(5))
            .agent_memory(Arc::new(store), AgentMemoryConfig::default())
            .build(),
    )
    .await
    .expect("classic runtime with a host spawn customizer and agent memory must build");

    runtime
        .spawn_many(vec![SpawnMemberSpec::from_wire(
            "worker".to_string(),
            "helper".to_string(),
            None,
            None,
            None,
        )])
        .await
        .expect("spawn member on the classic path");
    let labels = runtime
        .mob_handle()
        .list_members()
        .await
        .into_iter()
        .find(|member| member.agent_identity.as_str() == "helper")
        .expect("the spawned member is listed")
        .labels;
    meerkat_meta::send_message_on_mob(&runtime.mob_handle(), "helper", "hello".to_string())
        .await
        .expect("send message");
    let captured = client.wait_for_request(1).await;
    runtime.mob_handle().stop().await.expect("stop");

    assert_eq!(
        labels.get("host_customizer").map(String::as_str),
        Some("ran"),
        "the host's spawn customizer ran on the member: {labels:?}"
    );
    assert!(
        captured[0].tool_names.iter().any(|name| name == "memory"),
        "the memory recorder tool is registered on the member: {:?}",
        captured[0].tool_names
    );
}

// ---------------------------------------------------------------------------
// Per-turn ambient injection is Off/no-op on the classic path: even the
// explicit `budgeted` opt-in must not prepend memory into delivered turns
// (there is no classic send-path hook yet — documented follow-up).
// ---------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread")]
async fn classic_per_turn_injection_is_a_noop_even_when_budgeted() {
    let memory_dir = tempfile::tempdir().expect("memory dir");
    let store = SqliteAgentMemoryStore::open(memory_dir.path()).expect("sqlite store");
    seed_identity_record(
        &store,
        "helper",
        "Deploy window",
        "Deploys are frozen on Fridays.",
    )
    .await;

    let client = CaptureClient::default();
    let runtime = build_classic_runtime(
        store,
        AgentMemoryConfig {
            per_turn_injection: AgentMemoryPerTurnInjection::Budgeted,
            ..AgentMemoryConfig::default()
        },
        client.clone(),
    )
    .await;

    runtime
        .spawn_many(vec![SpawnMemberSpec::from_wire(
            "worker".to_string(),
            "helper".to_string(),
            None,
            None,
            None,
        )])
        .await
        .expect("spawn member");
    meerkat_meta::send_message_on_mob(&runtime.mob_handle(), "helper", "what changed?".to_string())
        .await
        .expect("send message");

    let captured = client.wait_for_request(1).await;
    let latest = captured.last().expect("delivered turn");
    assert!(
        !latest.request_json.contains("<meta_memory_observation"),
        "per-turn memory envelope must not appear in classic-path turns"
    );
    runtime.mob_handle().stop().await.expect("stop");
}

// ---------------------------------------------------------------------------
// The console Memory panel RPC is serviceable on the classic path (the
// builder auto-wires the panel store; experience.memory follows from it).
// ---------------------------------------------------------------------------

fn decision_state() -> meerkat_meta::RuntimeDecisionState {
    build_runtime_decision_state(RuntimeDecisionInputs {
        bigquery: BigQueryNaming {
            dataset: "classic_memory_dataset".to_string(),
            table: "classic_memory_table".to_string(),
        },
        trusted_meta_toml: r#"
[[modules]]
id = "router"
command = "router-bin"
args = []
restart_policy = "always"
"#
        .to_string(),
        auth: AuthPolicy {
            default_provider: meerkat_meta::AuthProvider::GoogleOAuth,
            email_allowlist: vec!["root@example.test".to_string()],
        },
        trusted_oidc: TrustedOidcRuntimeConfig {
            discovery_json:
                r#"{"issuer":"https://trusted.meta.local","jwks_uri":"https://trusted.meta.local/.well-known/jwks.json"}"#
                    .to_string(),
            jwks_json: r#"{"keys":[{"kid":"kid-current","kty":"oct","alg":"HS256","k":"cGhhc2U3LXRydXN0ZWQtY3VycmVudC1zZWNyZXQ"}]}"#
                .to_string(),
            audience: "meerkat-console".to_string(),
            require_verified_email: false,
            shared_account_tokens: false,
        },
        console: ConsolePolicy {
            require_app_auth: false,
            ..ConsolePolicy::default()
        },
        ops: RuntimeOpsPolicy::default(),
        release_metadata_json: include_str!("../assets/release-targets.json").to_string(),
    })
    .expect("decision state builds")
}

async fn rpc(app: &axum::Router, method: &str, params: Value) -> Value {
    let payload = json!({
        "jsonrpc": "2.0",
        "id": "test",
        "method": method,
        "params": params,
    });
    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/console/rpc")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(payload.to_string()))
                .expect("rpc request"),
        )
        .await
        .expect("rpc response");
    assert_eq!(response.status(), StatusCode::OK);
    let body = to_bytes(response.into_body(), 1024 * 1024)
        .await
        .expect("rpc body");
    serde_json::from_slice(&body).expect("rpc json")
}

#[tokio::test(flavor = "multi_thread")]
async fn classic_memory_panel_records_rpc_is_serviceable() {
    let memory_dir = tempfile::tempdir().expect("memory dir");
    let store = SqliteAgentMemoryStore::open(memory_dir.path()).expect("sqlite store");
    seed_identity_record(&store, "helper", "Panel fact", "Visible from the panel.").await;

    let runtime = build_classic_runtime(
        store,
        AgentMemoryConfig::default(),
        CaptureClient::default(),
    )
    .await;
    let app = runtime.build_reference_app_router(decision_state());

    let records = rpc(&app, "meta/memory/panel/records", json!({})).await;
    assert_eq!(records["error"], Value::Null, "{records:#?}");
    let rows = records["result"]["records"].as_array().expect("records");
    assert!(
        rows.iter().any(|row| row["title"] == json!("Panel fact")),
        "seeded record must be readable through the panel RPC: {rows:#?}"
    );

    // experience.memory affordance follows the wired panel store.
    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .method("GET")
                .uri("/console/experience")
                .body(Body::empty())
                .expect("experience request"),
        )
        .await
        .expect("experience response");
    assert_eq!(response.status(), StatusCode::OK);
    let body = to_bytes(response.into_body(), 1024 * 1024)
        .await
        .expect("experience body");
    let experience: Value = serde_json::from_slice(&body).expect("experience json");
    assert_eq!(
        experience["memory"]["available"],
        json!(true),
        "experience.memory must be available on the classic path: {experience:#?}"
    );
    runtime.mob_handle().stop().await.expect("stop");
}

// Control experiment: turn reaches LLM without memory configured.
#[tokio::test(flavor = "multi_thread")]
async fn control_member_turn_reaches_llm_without_memory() {
    let client = CaptureClient::default();
    let runtime = Box::pin(
        UnifiedRuntime::builder()
            .definition(test_definition())
            .default_llm_client(Arc::new(client.clone()))
            .build(),
    )
    .await
    .expect("classic runtime without memory");
    runtime
        .spawn_many(vec![SpawnMemberSpec::from_wire(
            "worker".to_string(),
            "helper".to_string(),
            None,
            None,
            None,
        )])
        .await
        .expect("spawn member");
    meerkat_meta::send_message_on_mob(&runtime.mob_handle(), "helper", "hello".to_string())
        .await
        .expect("send message");
    client.wait_for_request(1).await;
    runtime.mob_handle().stop().await.expect("stop");
}

// ---------------------------------------------------------------------------
// Gate: genuinely-invalid combinations still error.
// ---------------------------------------------------------------------------

async fn build_err(builder: meerkat_meta::UnifiedRuntimeBuilder) -> String {
    match Box::pin(builder.build()).await {
        Ok(_) => panic!("build should have failed"),
        Err(err) => err.to_string(),
    }
}

/// The full-stack builder path (production deployment shape): store + firewall +
/// judgment engines assembled from `UnifiedRuntimeBuilder` alone — no
/// gateway. Asserts the panel store registers (proving the SQLite stack, not
/// the markdown fallback, is live) and that the recorder-facing provider
/// writes into it.
#[tokio::test(flavor = "multi_thread")]
async fn builder_full_memory_stack_installs_engines_and_panel() {
    let dir = tempfile::tempdir().expect("state dir");
    let engines = meerkat_meta::memory_wiring::MemoryEnginesConfig {
        // A downstream host can still supply every released field in a literal.
        steward: meerkat_meta::memory::steward::StewardConfig {
            enabled: true,
            cadence: "*/6h".to_string(),
            model: None,
            per_mob: false,
            runs_per_day: 4,
            min_signals: 1,
            max_output_tokens: None,
        },
        distiller: meerkat_meta::memory::distiller::DistillerConfig {
            enabled: true,
            ..Default::default()
        },
    };
    let runtime = UnifiedRuntime::builder()
        .definition(test_definition())
        .persistent_state(dir.path().join("state"))
        .persistent_agent_memory_stack(AgentMemoryConfig::default(), engines)
        .steward_write_scopes(meerkat_meta::memory::StewardWriteScopes::Identity)
        .build()
        .await
        .expect("build full memory stack");

    let store = runtime
        .memory_panel_store()
        .expect("panel store registered by the builder stack path");
    // The provider is the same bundled store: a write through it is visible
    // via the panel handle (recorder-path smoke).
    store
        .remember_authored(
            &meerkat_meta::memory::records::MemoryScope::Identity {
                realm: "default".to_string(),
                identity: "worker:one".to_string(),
            },
            meerkat_meta::memory::records::NewMemoryRecord {
                kind: meerkat_meta::memory::records::MemoryKind::Fact,
                title: "builder stack fact".to_string(),
                description: String::new(),
                body: "written through the builder-assembled stack".to_string(),
                tags: Vec::new(),
                evidence: Vec::new(),
                verification: None,
            },
            meerkat_meta::memory::records::MemoryAuthor::Operator { principal: None },
        )
        .await
        .expect("write through the stack store");
    runtime.shutdown().await;

    // Requires persistent_state, loudly.
    let err = build_err(
        UnifiedRuntime::builder()
            .definition(test_definition())
            .persistent_agent_memory_stack(
                AgentMemoryConfig::default(),
                meerkat_meta::memory_wiring::MemoryEnginesConfig::default(),
            ),
    )
    .await;
    assert!(err.contains("requires persistent_state"), "{err}");
}

/// A host gives each memory stage its deployment guidance through the
/// public doors. The options are made with their setters, since their
/// types take no literal outside the crate; they reach the engines of a
/// stack assembled with `attach_memory_engines_with_options`, each stage
/// its own; and the runtime builder takes them beside the write limit. A
/// text over the bound is refused where the guidance is made, with the
/// bound named.
#[tokio::test(flavor = "multi_thread")]
async fn a_host_gives_the_memory_stages_their_guidance_through_the_public_doors() {
    use meerkat_meta::memory::events::{MemoryEventSink, MemoryTimelineEvent};
    use meerkat_meta::memory::{MAX_STAGE_GUIDANCE_BYTES, StageGuidanceError, StewardWriteScopes};
    use meerkat_meta::memory_wiring::{
        MemoryEnginesConfig, MemoryEnginesOptions, MemoryStackSeams,
        attach_memory_engines_with_options,
    };
    use meerkat_meta::{DistillerOptions, StageGuidance, StewardOptions};

    struct NoEvents;
    impl MemoryEventSink for NoEvents {
        fn emit(&self, _event: MemoryTimelineEvent) {}
    }

    assert_eq!(
        StageGuidance::new(&"x".repeat(MAX_STAGE_GUIDANCE_BYTES + 1)),
        Err(StageGuidanceError::TooLarge {
            bytes: MAX_STAGE_GUIDANCE_BYTES + 1,
            max_bytes: MAX_STAGE_GUIDANCE_BYTES,
        })
    );
    let for_distiller =
        StageGuidance::new("Delivery dates belong in the order system.").expect("guidance");
    let for_steward =
        StageGuidance::new("Keep supplier contacts; drop meeting notes.").expect("guidance");
    let options = MemoryEnginesOptions::default()
        .with_distiller(DistillerOptions::default().with_guidance(for_distiller.clone()))
        .with_steward(StewardOptions::default().with_guidance(for_steward.clone()));
    assert_eq!(options.distiller.guidance.as_ref(), Some(&for_distiller));
    assert_eq!(options.steward.guidance.as_ref(), Some(&for_steward));

    let dir = tempfile::tempdir().expect("state dir");
    let engines = MemoryEnginesConfig {
        distiller: meerkat_meta::memory::distiller::DistillerConfig {
            enabled: true,
            ..Default::default()
        },
        steward: meerkat_meta::memory::steward::StewardConfig {
            enabled: true,
            ..Default::default()
        },
    };
    let state = dir.path().join("stack");
    let provider: Arc<dyn AgentMemoryProvider> =
        Arc::new(SqliteAgentMemoryStore::open(state.join("agent-memory")).expect("memory store"));
    let stack = attach_memory_engines_with_options(
        provider,
        &AgentMemoryConfig::default(),
        &engines,
        MemoryStackSeams {
            persistent_state: Some(state),
            transcript_store: Some(Arc::new(meerkat::MemoryStore::new())),
            event_sink: Some(Arc::new(NoEvents)),
            ..Default::default()
        },
        None,
        StewardWriteScopes::All,
        options.clone(),
    )
    .expect("the stack assembles");
    assert_eq!(
        stack
            .distiller
            .as_ref()
            .and_then(|engine| engine.guidance()),
        Some(&for_distiller)
    );
    assert_eq!(
        stack.steward.as_ref().and_then(|engine| engine.guidance()),
        Some(&for_steward)
    );

    let runtime = UnifiedRuntime::builder()
        .definition(test_definition())
        .persistent_state(dir.path().join("state"))
        .persistent_agent_memory_stack(AgentMemoryConfig::default(), engines)
        .steward_write_scopes(StewardWriteScopes::Identity)
        .memory_engines_options(options)
        .build()
        .await
        .expect("build with the engines' options");
    runtime.shutdown().await;
}

/// Every file named `name` under `root`.
fn files_named(root: &std::path::Path, name: &str, found: &mut Vec<std::path::PathBuf>) {
    let Ok(entries) = std::fs::read_dir(root) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            files_named(&path, name, found);
        } else if path.file_name().is_some_and(|file| file == name) {
            found.push(path);
        }
    }
}

/// The library builder runs the bundled agent memory store's first start's
/// step before it returns the runtime. A store that holds notes under the
/// name of a member private to a person and under a shared member's name,
/// and no marker of the step (as an earlier release leaves it), is opened
/// by a build over the same state: when the build returns, the private
/// member's name's notes are set aside and the shared member's are as they
/// were.
#[tokio::test(flavor = "multi_thread")]
async fn a_builder_start_sets_notes_aside_before_it_returns_the_runtime() {
    let dir = tempfile::tempdir().expect("state dir");
    let state = dir.path().join("state");
    let definition = test_definition();
    let build = |definition: MobDefinition| {
        let state = state.clone();
        async move {
            Box::pin(
                UnifiedRuntime::builder()
                    .definition(definition)
                    .persistent_state(state)
                    .persistent_agent_memory_stack(
                        AgentMemoryConfig::default(),
                        meerkat_meta::memory_wiring::MemoryEnginesConfig::default(),
                    )
                    .default_llm_client(Arc::new(CaptureClient::default()))
                    .build(),
            )
            .await
            .expect("build over the bundled agent memory store")
        }
    };

    let runtime = build(definition.clone()).await;
    for (name, labels) in [
        (
            "ledger",
            std::collections::BTreeMap::from([(
                "console.private_to".to_string(),
                "console-caller:v1:aa".to_string(),
            )]),
        ),
        ("helper", std::collections::BTreeMap::new()),
    ] {
        Box::pin(
            runtime.mob_handle().spawn_spec(
                SpawnMemberSpec::new("worker", meerkat_mob::AgentIdentity::from(name))
                    .with_labels(labels),
            ),
        )
        .await
        .expect("seat a member");
    }
    let store = runtime
        .memory_panel_store()
        .expect("panel store registered by the builder stack path");
    for (name, title, body) in [
        ("ledger", "Ledger fact", "LEDGER-KEPT"),
        ("helper", "Helper fact", "HELPER-KEPT"),
    ] {
        store
            .remember_authored(
                &MemoryScope::Identity {
                    realm: "default".to_string(),
                    identity: name.to_string(),
                },
                NewMemoryRecord {
                    kind: MemoryKind::Fact,
                    title: title.to_string(),
                    description: String::new(),
                    body: body.to_string(),
                    tags: vec![],
                    evidence: vec![],
                    verification: None,
                },
                MemoryAuthor::Agent {
                    identity: name.to_string(),
                },
            )
            .await
            .expect("store a note");
    }
    drop(store);
    runtime.shutdown().await;
    drop(runtime);

    // As an earlier release leaves the store: without the step's marker.
    let mut realm_files = Vec::new();
    files_named(&state, "default.sqlite3", &mut realm_files);
    assert_eq!(
        realm_files.len(),
        1,
        "one memory realm file: {realm_files:?}"
    );
    let db = rusqlite::Connection::open(&realm_files[0]).expect("the realm's store file");
    let removed = db
        .execute(
            "DELETE FROM audit WHERE stage_token LIKE 'set-aside-first-start/%'",
            [],
        )
        .expect("remove the marker");
    assert_eq!(
        removed, 1,
        "the first build ran the step and left its marker"
    );
    drop(db);

    let runtime = build(definition).await;
    let store = runtime
        .memory_panel_store()
        .expect("panel store registered by the builder stack path");
    let page = store
        .records_page("default", None, None, None, 16, None)
        .await
        .expect("the store's records");
    let mut notes: Vec<(String, &str, String)> = page
        .records
        .into_iter()
        .map(|record| {
            (
                record.scope.key().to_string(),
                record.status.kind_str(),
                record.body,
            )
        })
        .collect();
    notes.sort();
    assert_eq!(
        notes,
        [
            ("helper".to_string(), "active", "HELPER-KEPT".to_string()),
            (
                "set-aside/ledger".to_string(),
                "tombstoned",
                "LEDGER-KEPT".to_string()
            ),
        ],
        "the build returned with the private member's name's notes set aside"
    );
    drop(store);
    runtime.shutdown().await;
}

#[tokio::test]
async fn gate_still_rejects_invalid_memory_combinations() {
    // Identity-first inputs (a custom AgentCustomizer) still require the
    // roster even when memory is configured.
    struct NoopCustomizer;
    #[async_trait::async_trait]
    impl meerkat_meta::identity_first::contracts::AgentCustomizer for NoopCustomizer {
        async fn customize_build(
            &self,
            _context: &meerkat_meta::identity_first::AgentBuildContext,
            _spec: &meerkat_meta::identity_first::DurableAgentSpec,
            _draft: &mut meerkat_meta::identity_first::AgentBuildDraft,
        ) -> Result<(), meerkat_meta::identity_first::CustomizerError> {
            Ok(())
        }
    }
    let memory_dir2 = tempfile::tempdir().expect("memory dir");
    let store2 = SqliteAgentMemoryStore::open(memory_dir2.path()).expect("sqlite store");
    let err = build_err(
        UnifiedRuntime::builder()
            .definition(test_definition())
            .agent_customizer(Arc::new(NoopCustomizer))
            .agent_memory(Arc::new(store2), AgentMemoryConfig::default()),
    )
    .await;
    assert!(err.contains("roster_provider"), "{err}");
}

// ---------------------------------------------------------------------------
// A console side chat's memory stays its own: its `memory` writes land in the
// side chat's own identity scope, never in the scope of the agent it was
// forked from, whose per-spawn tools it inherits.
// ---------------------------------------------------------------------------

/// The one definition of the normalized-provider-accounting contract every
/// Meta LLM double must satisfy.
#[path = "support/llm_usage.rs"]
mod llm_usage;

/// Turn-driven workers whose sessions persist, as a durable fork needs.
fn side_chat_memory_definition() -> MobDefinition {
    MobDefinition::from_toml(&format!(
        r#"
[mob]
id = "classic-memory-side-chat-{}"

[profiles.worker]
model = "gpt-5.5"
runtime_mode = "turn_driven"
external_addressable = true

[profiles.worker.tools]
comms = true
"#,
        NEXT_TEST_MOB_ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    ))
    .expect("parse side chat memory definition")
}

const REMEMBER_ASK: &str = "Please remember the code word.";
const SIDE_NOTE_TITLE: &str = "Side chat note";

/// LLM stub: a turn whose newest message asks it to remember calls the
/// `memory` tool once; every other request is answered in text.
#[derive(Clone, Default)]
struct RememberingClient;

impl LlmClient for RememberingClient {
    fn project_replay_messages(
        &self,
        messages: &[meerkat_core::Message],
    ) -> Result<Vec<meerkat_core::Message>, LlmError> {
        Ok(messages.to_vec())
    }

    fn stream<'a>(
        &'a self,
        request: &'a LlmRequest,
    ) -> Pin<Box<dyn futures::Stream<Item = Result<LlmEvent, LlmError>> + Send + 'a>> {
        let asks = request
            .messages
            .last()
            .and_then(|message| serde_json::to_string(message).ok())
            .is_some_and(|message| message.contains(REMEMBER_ASK));
        let provider = LlmClient::provider(self);
        let [tool_usage, tool_done] =
            llm_usage::usage_then_done(request, provider, StopReason::ToolUse);
        let [text_usage, text_done] =
            llm_usage::usage_then_done(request, provider, StopReason::EndTurn);
        Box::pin(async_stream::stream! {
            if asks {
                yield Ok(LlmEvent::ToolCallComplete {
                    id: "side-chat-memory-call".to_string(),
                    name: "memory".to_string(),
                    args: json!({
                        "action": "remember",
                        "kind": "fact",
                        "title": SIDE_NOTE_TITLE,
                        "description": "a note made in a side chat",
                        "body": "The code word is heron.",
                        "tags": [],
                    }),
                    meta: None,
                });
                yield Ok(tool_usage);
                yield Ok(tool_done);
            } else {
                yield Ok(LlmEvent::TextDelta { delta: "noted".to_string(), meta: None });
                yield Ok(text_usage);
                yield Ok(text_done);
            }
        })
    }

    fn provider(&self) -> meerkat::Provider {
        meerkat::Provider::OpenAI
    }

    fn health_check<'life0, 'async_trait>(
        &'life0 self,
    ) -> Pin<Box<dyn Future<Output = Result<(), LlmError>> + Send + 'async_trait>>
    where
        'life0: 'async_trait,
        Self: 'async_trait,
    {
        Box::pin(async { Ok(()) })
    }
}

/// The titles of the records `identity`'s scope holds in `realm`.
async fn identity_titles(
    store: &SqliteAgentMemoryStore,
    realm: &str,
    identity: &str,
) -> Vec<String> {
    store
        .manifest(
            &[MemoryScope::Identity {
                realm: realm.to_string(),
                identity: identity.to_string(),
            }],
            meerkat_meta::ManifestTier::Full,
        )
        .await
        .expect("manifest")
        .into_iter()
        .map(|record| record.title)
        .collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn side_chat_memory_writes_never_reach_the_source_identity() {
    let memory_dir = tempfile::tempdir().expect("memory dir");
    let state_dir = tempfile::tempdir().expect("state dir");
    let store = SqliteAgentMemoryStore::open(memory_dir.path()).expect("sqlite store");
    let config = AgentMemoryConfig::default();
    let realm = config.realm.clone();
    let runtime = Box::pin(
        UnifiedRuntime::builder()
            .definition(side_chat_memory_definition())
            .persistent_state(state_dir.path())
            .agent_memory(Arc::new(store.clone()), config)
            .default_llm_client(Arc::new(RememberingClient))
            .build(),
    )
    .await
    .expect("classic runtime with agent memory and persistent sessions");

    runtime
        .spawn_many(vec![SpawnMemberSpec::from_wire(
            "worker".to_string(),
            "alpha".to_string(),
            None,
            None,
            None,
        )])
        .await
        .expect("spawn the source");
    let source = runtime
        .mob_handle()
        .member(&meerkat_mob::AgentIdentity::from("alpha"))
        .await
        .expect("the source's handle");
    source
        .start_turn(
            meerkat_core::types::ContentInput::Text("hello".to_string()),
            meerkat_core::types::HandlingMode::Queue,
            meerkat_mob::MemberTurnOptions::new(),
            None,
        )
        .await
        .expect("the source's turn starts")
        .wait()
        .await
        .expect("the source's turn completes");

    let app = runtime.build_reference_app_router(decision_state());
    let mut forked = Value::Null;
    for _ in 0..50 {
        forked = rpc(
            &app,
            "meta/fork_member",
            json!({ "source_member_id": "alpha", "agent_identity": "alpha-side" }),
        )
        .await;
        let busy = forked["error"]["data"]["cause"] == json!("running");
        if !busy {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(
        forked["error"].is_null(),
        "the side chat is forked: {forked:#}"
    );

    let side_chat = runtime
        .mob_handle()
        .member(&meerkat_mob::AgentIdentity::from("alpha-side"))
        .await
        .expect("the side chat's handle");
    side_chat
        .start_turn(
            meerkat_core::types::ContentInput::Text(REMEMBER_ASK.to_string()),
            meerkat_core::types::HandlingMode::Queue,
            meerkat_mob::MemberTurnOptions::new(),
            None,
        )
        .await
        .expect("the side chat's turn starts")
        .wait()
        .await
        .expect("the side chat's turn completes");

    assert!(
        !identity_titles(&store, &realm, "alpha")
            .await
            .contains(&SIDE_NOTE_TITLE.to_string()),
        "a side chat's memory write never reaches the agent it was forked from"
    );
    assert!(
        identity_titles(&store, &realm, "alpha-side")
            .await
            .contains(&SIDE_NOTE_TITLE.to_string()),
        "a side chat's memory write lands in its own scope"
    );
    runtime.mob_handle().stop().await.expect("stop");
}
