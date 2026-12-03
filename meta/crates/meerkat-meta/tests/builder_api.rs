#![allow(
    clippy::expect_used,
    clippy::unwrap_used,
    clippy::panic,
    clippy::uninlined_format_args,
    clippy::redundant_clone,
    clippy::needless_raw_string_hashes,
    clippy::ignored_unit_patterns,
    clippy::useless_vec
)]
//! TDD tests for the new UnifiedRuntimeBuilder convenience API.
//!
//! Each test is written before the corresponding implementation code exists.
//! They cover: definition loading, persistent/ephemeral paths, session hooks,
//! capability flags, defaults, and backward-compat escape hatch.

use std::sync::Arc;

use async_trait::async_trait;
use base64::Engine as _;
use meerkat_client::TestClient;
use meerkat_core::service::{CreateSessionRequest, SessionError};
use meerkat_meta::{
    DiscoverySpec, MetaConfig, MobBootstrapOptions, MobBootstrapSpec, SessionHook, UnifiedRuntime,
};
use meerkat_mob::{MobDefinition, MobState, MobStorage};

/// Per-test mob id counter: 0.8.23's fail-closed in-proc registration
/// means concurrently running tests must not share a supervisor route.
static NEXT_TEST_MOB_ID: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Per-call mob id: 0.8.23's fail-closed in-proc registration means
/// concurrently running tests must not share a supervisor route.
fn minimal_mob_toml() -> String {
    format!(
        r#"
[mob]
id = "builder-test-mob-{}"

[profiles.worker]
model = "gpt-5.5"
"#,
        NEXT_TEST_MOB_ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    )
}

// ---------------------------------------------------------------------------
// Helper: build a definition from the inline TOML
// ---------------------------------------------------------------------------
fn test_definition() -> MobDefinition {
    MobDefinition::from_toml(&minimal_mob_toml()).expect("parse test mob definition")
}

// ---------------------------------------------------------------------------
// 1. Builder ephemeral (no persistent_state → auto temp dir)
// ---------------------------------------------------------------------------
#[tokio::test]
#[ignore]
async fn test_builder_ephemeral() {
    let runtime = Box::pin(
        UnifiedRuntime::builder()
            .definition(test_definition())
            .default_llm_client(Arc::new(TestClient::default()))
            .build(),
    )
    .await
    .expect("ephemeral build");

    assert_eq!(
        runtime.mob_handle().status().await.unwrap(),
        MobState::Running
    );
    runtime.mob_handle().stop().await.expect("stop");
}

// ---------------------------------------------------------------------------
// 2. Builder persistent (SQLite session/runtime state + in-memory mob storage)
// ---------------------------------------------------------------------------
#[tokio::test]
#[ignore]
async fn test_builder_persistent_default() {
    let tmp = tempfile::tempdir().expect("temp dir");
    let state_path = tmp.path().join("state");

    let runtime = Box::pin(
        UnifiedRuntime::builder()
            .definition(test_definition())
            .persistent_state(&state_path)
            .default_llm_client(Arc::new(TestClient::default()))
            .build(),
    )
    .await
    .expect("persistent build");

    assert_eq!(
        runtime.mob_handle().status().await.unwrap(),
        MobState::Running
    );

    // Verify persistent artifacts were created (M2 canonical spellings on a
    // fresh state dir). Sessions live in Core's pair on runtime.sqlite: no
    // separate sessions database is created.
    assert!(
        state_path.join("runtime.sqlite").exists(),
        "Core's session and runtime store must be created"
    );
    assert!(
        !state_path.join("sessions.sqlite3").exists(),
        "no separate sessions database may be created"
    );
    assert!(
        state_path.join("meta_console.sqlite3").exists(),
        "durable Meta console log must be created"
    );

    runtime.mob_handle().stop().await.expect("stop");
}

// ---------------------------------------------------------------------------
// 3. Builder TOML definition from path
// ---------------------------------------------------------------------------
#[tokio::test]
#[ignore]
async fn test_builder_toml_definition() {
    let tmp = tempfile::tempdir().expect("temp dir");
    let toml_path = tmp.path().join("mob.toml");
    std::fs::write(&toml_path, minimal_mob_toml()).expect("write toml");

    let runtime = Box::pin(
        UnifiedRuntime::builder()
            .definition_path(&toml_path)
            .default_llm_client(Arc::new(TestClient::default()))
            .build(),
    )
    .await
    .expect("toml definition build");

    assert_eq!(
        runtime.mob_handle().status().await.unwrap(),
        MobState::Running
    );
    runtime.mob_handle().stop().await.expect("stop");
}

// ---------------------------------------------------------------------------
// 4. Capability flags — shell(false) propagates
// ---------------------------------------------------------------------------
#[tokio::test]
#[ignore]
async fn test_builder_capability_flags() {
    // This test verifies that the builder accepts capability flag methods
    // and that the runtime bootstraps successfully with modified flags.
    let runtime = Box::pin(
        UnifiedRuntime::builder()
            .definition(test_definition())
            .default_llm_client(Arc::new(TestClient::default()))
            .shell(false)
            .build(),
    )
    .await
    .expect("build with shell disabled");

    assert_eq!(
        runtime.mob_handle().status().await.unwrap(),
        MobState::Running
    );
    runtime.mob_handle().stop().await.expect("stop");
}

// ---------------------------------------------------------------------------
// 5. Session hook — before_create mutates request
// ---------------------------------------------------------------------------
#[tokio::test]
#[ignore]
async fn test_builder_session_hook_before_create() {
    struct LabelInjector;
    #[async_trait]
    impl SessionHook for LabelInjector {
        async fn before_create(&self, req: &mut CreateSessionRequest) -> Result<(), SessionError> {
            let labels = req.labels.get_or_insert_with(Default::default);
            labels.insert("injected".to_string(), "true".to_string());
            Ok(())
        }
    }

    let runtime = Box::pin(
        UnifiedRuntime::builder()
            .definition(test_definition())
            .default_llm_client(Arc::new(TestClient::default()))
            .session_hook(Arc::new(LabelInjector))
            .build(),
    )
    .await
    .expect("build with session hook");

    assert_eq!(
        runtime.mob_handle().status().await.unwrap(),
        MobState::Running
    );
    runtime.mob_handle().stop().await.expect("stop");
}

// ---------------------------------------------------------------------------
// 6. Backward-compat — .mob_spec() escape hatch still works
// ---------------------------------------------------------------------------
#[tokio::test]
#[ignore]
async fn test_builder_mob_spec_escape_hatch() {
    let tmp = tempfile::tempdir().expect("temp dir");
    let session_path = tmp.path().join("sessions");
    std::fs::create_dir_all(&session_path).expect("session path");

    let factory = meerkat::AgentFactory::new(&session_path).comms(true);
    let session_service = Arc::new(meerkat::build_ephemeral_service(
        factory,
        meerkat::Config::default(),
        16,
    ));

    let spec = MobBootstrapSpec::new(test_definition(), MobStorage::in_memory(), session_service)
        .with_options(MobBootstrapOptions {
            allow_ephemeral_sessions: true,
            notify_orchestrator_on_resume: true,
            default_llm_client: Some(Arc::new(TestClient::default())),
        });

    let runtime = Box::pin(
        UnifiedRuntime::builder()
            .mob_spec(spec)
            .module_config(MetaConfig {
                modules: Vec::new(),
                discovery: DiscoverySpec {
                    namespace: String::new(),
                    modules: Vec::new(),
                },
                pre_spawn: Vec::new(),
            })
            .timeout(std::time::Duration::from_secs(30))
            .build(),
    )
    .await
    .expect("escape hatch build");

    assert_eq!(
        runtime.mob_handle().status().await.unwrap(),
        MobState::Running
    );
    runtime.mob_handle().stop().await.expect("stop");
}

// ---------------------------------------------------------------------------
// 7. Builder defaults — module_config and timeout are defaulted
// ---------------------------------------------------------------------------
#[tokio::test]
#[ignore]
async fn test_builder_defaults() {
    // When using the new .definition() path, module_config and timeout
    // must be defaulted (no longer required fields).
    let runtime = Box::pin(
        UnifiedRuntime::builder()
            .definition(test_definition())
            .default_llm_client(Arc::new(TestClient::default()))
            .build(),
    )
    .await
    .expect("build with defaults");

    assert_eq!(
        runtime.mob_handle().status().await.unwrap(),
        MobState::Running
    );
    runtime.mob_handle().stop().await.expect("stop");
}

// ---------------------------------------------------------------------------
// 8b. Per-slot WorkGraph store injection (0.8.16 item 5)
// ---------------------------------------------------------------------------
/// Item 5 is "a durable WorkGraph store injectable INDEPENDENTLY of continuity,
/// schedule, lease, console and blob". The seam
/// (`attach_workgraph_tools_with_store`) existed before this test and was
/// exercised directly by a unit test - but it was unreachable from
/// `UnifiedRuntimeBuilder`, so no caller could actually use it. A unit test
/// over the seam cannot fail on that; only a builder-level test can.
///
/// The assertion is deliberately NEGATIVE. "the field is populated" is a
/// measurement of the present, not a property of the mechanism: it stays true
/// if the value is later dropped on the floor. The absence of
/// `workgraph.sqlite3` is positive proof that the local-SQLite fallback did
/// NOT run, which is the thing injection has to accomplish.
#[tokio::test]
async fn builder_workgraph_store_injection_suppresses_the_local_sqlite_fallback() {
    let tmp = tempfile::tempdir().expect("temp dir");
    let state_path = tmp.path().join("state");
    std::fs::create_dir_all(&state_path).expect("create state dir");

    let injected: Arc<dyn meerkat::WorkGraphStore> = Arc::new(meerkat::MemoryWorkGraphStore::new());

    let runtime = Box::pin(
        UnifiedRuntime::builder()
            .definition(test_definition())
            .persistent_state(&state_path)
            .workgraph_store(Arc::clone(&injected))
            .default_llm_client(Arc::new(TestClient::default()))
            .build(),
    )
    .await
    .expect("persistent build with an injected workgraph store");

    // Positive control for the assertion below: the builder demonstrably ran
    // its persistent composition in this directory, so an absent
    // workgraph.sqlite3 means "suppressed", not "nothing happened here".
    assert!(
        state_path.join("runtime.sqlite").exists(),
        "persistent composition must have run in the state dir"
    );
    assert!(
        !state_path.join("workgraph.sqlite3").exists(),
        "an injected workgraph store must suppress the local SQLite fallback; \
         the file's presence means the injected store was dropped and the \
         runtime's own store was opened instead"
    );

    runtime.mob_handle().stop().await.expect("stop");
}

/// A library runtime states what its host says about the WorkGraph
/// attention weighing ledger through its builder, and reads what its start
/// came to from the runtime.
///
/// Given no statement it is not opted in. Given the opt-in and a witness
/// directory outside its state directory, its start takes the ledger. Given
/// the opt-in and no witness directory it does not start.
///
/// The statement goes with every WorkGraph service the runtime builds, and
/// the store answers what it keeps: an injected store that keeps no
/// attention ledger and the memory store of a runtime with no state
/// directory answer `not_taken`; an injected SQLite store takes the ledger
/// with the witness the host named, and without one the runtime does not
/// start, as over its own store.
#[tokio::test]
async fn builder_states_the_attention_ledger_keys_and_the_runtime_reads_what_it_obeys() {
    use meerkat_meta::workgraph_wiring::WorkGraphAttentionLedgerStart as Start;

    let tmp = tempfile::tempdir().expect("temp dir");
    let witness = tmp.path().join("witness");
    std::fs::create_dir_all(&witness).expect("the witness directory");
    let opted_in = meerkat::WorkGraphAttentionHostKeys::from_toml_str(&format!(
        "[tools]\nworkgraph_attention_ledger_enabled = true\n\
         workgraph_attention_continuity_witness_dir = \"{}\"\n",
        witness.display()
    ))
    .expect("the keys of a document");
    let without_a_witness = meerkat::WorkGraphAttentionHostKeys::from_toml_str(
        "[tools]\nworkgraph_attention_ledger_enabled = true\n",
    )
    .expect("the keys of a document");
    let state = |name: &str| {
        let state_path = tmp.path().join(name);
        std::fs::create_dir_all(&state_path).expect("create state dir");
        state_path
    };

    // No statement: not opted in.
    let silent = Box::pin(
        UnifiedRuntime::builder()
            .definition(test_definition())
            .persistent_state(state("silent"))
            .default_llm_client(Arc::new(TestClient::default()))
            .build(),
    )
    .await
    .expect("a runtime that states nothing builds");
    assert_eq!(
        silent.workgraph_attention_ledger_start(),
        Some(Start::NotOptedIn)
    );
    silent.mob_handle().stop().await.expect("stop");

    // The opt-in and a witness: the start takes the ledger.
    let stated = Box::pin(
        UnifiedRuntime::builder()
            .definition(test_definition())
            .persistent_state(state("stated"))
            .workgraph_attention_host_keys(opted_in.clone())
            .default_llm_client(Arc::new(TestClient::default()))
            .build(),
    )
    .await
    .expect("an opted-in runtime with its witness builds");
    assert_eq!(
        stated.workgraph_attention_ledger_start(),
        Some(Start::Taken),
        "the builder's statement reached the runtime's start step"
    );
    assert_eq!(
        stated
            .workgraph_service()
            .expect("the WorkGraph service")
            .attention_ledger_opt_in(),
        meerkat::AttentionLedgerOptIn::OptedIn
    );
    stated.mob_handle().stop().await.expect("stop");

    // The opt-in and no witness: the runtime does not start.
    let refused = Box::pin(
        UnifiedRuntime::builder()
            .definition(test_definition())
            .persistent_state(state("no-witness"))
            .workgraph_attention_host_keys(without_a_witness.clone())
            .default_llm_client(Arc::new(TestClient::default()))
            .build(),
    )
    .await;
    let Err(refused) = refused else {
        panic!("an opted-in runtime that names no witness directory must not start");
    };
    assert!(
        refused
            .to_string()
            .contains("was given no continuity witness"),
        "{refused}"
    );

    // The statement goes with every WorkGraph service the runtime builds,
    // and the store answers what it keeps. An injected store that keeps no
    // attention ledger: the opted-in start is not taken.
    let injected: Arc<dyn meerkat::WorkGraphStore> = Arc::new(meerkat::MemoryWorkGraphStore::new());
    let over_injected = Box::pin(
        UnifiedRuntime::builder()
            .definition(test_definition())
            .persistent_state(state("injected"))
            .workgraph_store(injected)
            .workgraph_attention_host_keys(opted_in)
            .default_llm_client(Arc::new(TestClient::default()))
            .build(),
    )
    .await
    .expect("a runtime over an injected store builds");
    assert_eq!(
        over_injected.workgraph_attention_ledger_start(),
        Some(Start::NotTaken),
        "an injected store that keeps no attention ledger does not take the opt-in"
    );
    over_injected.mob_handle().stop().await.expect("stop");

    // A runtime with no state directory: its memory store keeps no ledger.
    let ephemeral = Box::pin(
        UnifiedRuntime::builder()
            .definition(test_definition())
            .workgraph_attention_host_keys(without_a_witness.clone())
            .default_llm_client(Arc::new(TestClient::default()))
            .build(),
    )
    .await
    .expect("an opted-in ephemeral runtime builds");
    assert_eq!(
        ephemeral.workgraph_attention_ledger_start(),
        Some(Start::NotTaken),
        "an ephemeral runtime's memory store does not take the opt-in"
    );
    ephemeral.mob_handle().stop().await.expect("stop");

    // An injected store that keeps a ledger (a SQLite store the embedder
    // opened) is a ledger host like the runtime's own store: with the
    // witness the host named it takes the ledger.
    let open_sqlite = |name: &str| -> Arc<dyn meerkat::WorkGraphStore> {
        let stores = tmp.path().join(name);
        std::fs::create_dir_all(&stores).expect("the injected store's directory");
        Arc::new(
            meerkat::SqliteWorkGraphStore::open(stores.join("workgraph.sqlite3"))
                .expect("open the injected SQLite store"),
        )
    };
    let second_witness = tmp.path().join("second-witness");
    std::fs::create_dir_all(&second_witness).expect("the second witness directory");
    let opted_in_again = meerkat::WorkGraphAttentionHostKeys::from_toml_str(&format!(
        "[tools]\nworkgraph_attention_ledger_enabled = true\n\
         workgraph_attention_continuity_witness_dir = \"{}\"\n",
        second_witness.display()
    ))
    .expect("the keys of a document");
    let over_sqlite = Box::pin(
        UnifiedRuntime::builder()
            .definition(test_definition())
            .persistent_state(state("injected-sqlite"))
            .workgraph_store(open_sqlite("stores-with-witness"))
            .workgraph_attention_host_keys(opted_in_again)
            .default_llm_client(Arc::new(TestClient::default()))
            .build(),
    )
    .await
    .expect("an opted-in runtime over an injected SQLite store with its witness builds");
    assert_eq!(
        over_sqlite.workgraph_attention_ledger_start(),
        Some(Start::Taken),
        "an injected store that keeps a ledger takes it with the witness held"
    );
    over_sqlite.mob_handle().stop().await.expect("stop");

    // The same kind of store with no witness named: the runtime does not
    // start, for the true reason.
    let refused = Box::pin(
        UnifiedRuntime::builder()
            .definition(test_definition())
            .persistent_state(state("injected-sqlite-no-witness"))
            .workgraph_store(open_sqlite("stores-without-witness"))
            .workgraph_attention_host_keys(without_a_witness)
            .default_llm_client(Arc::new(TestClient::default()))
            .build(),
    )
    .await;
    let Err(refused) = refused else {
        panic!("an opted-in runtime over an injected SQLite store with no witness must not start");
    };
    assert!(
        refused
            .to_string()
            .contains("was given no continuity witness"),
        "{refused}"
    );

    // A runtime with no state directory over such a store, for a host that
    // did name a witness directory: the witness has no place there, the
    // runtime does not start, and its error says why beside the store's
    // refusal.
    let third_witness = tmp.path().join("third-witness");
    std::fs::create_dir_all(&third_witness).expect("the third witness directory");
    let named_a_witness = meerkat::WorkGraphAttentionHostKeys::from_toml_str(&format!(
        "[tools]\nworkgraph_attention_ledger_enabled = true\n\
         workgraph_attention_continuity_witness_dir = \"{}\"\n",
        third_witness.display()
    ))
    .expect("the keys of a document");
    let refused = Box::pin(
        UnifiedRuntime::builder()
            .definition(test_definition())
            .workgraph_store(open_sqlite("stores-without-state-directory"))
            .workgraph_attention_host_keys(named_a_witness)
            .default_llm_client(Arc::new(TestClient::default()))
            .build(),
    )
    .await;
    let Err(refused) = refused else {
        panic!("an opted-in runtime with no state directory over a SQLite store must not start");
    };
    let said = refused.to_string();
    assert!(
        said.contains("was given no continuity witness")
            && said.contains("has no state directory")
            && said.contains(&third_witness.display().to_string()),
        "{said}"
    );
    assert!(
        std::fs::read_dir(&third_witness)
            .expect("the third witness directory")
            .next()
            .is_none(),
        "the directory that had no place is not touched"
    );
}

#[tokio::test]
async fn test_builder_custom_blob_store_serves_binary_blobs() {
    let blob_store: Arc<dyn meerkat_core::BlobStore> =
        Arc::new(meerkat_store::MemoryBlobStore::new());
    let runtime = Box::pin(
        UnifiedRuntime::builder()
            .definition(test_definition())
            .blob_store(blob_store.clone())
            .default_llm_client(Arc::new(TestClient::default()))
            .build(),
    )
    .await
    .expect("ephemeral build with custom blob store");

    let binary_store = runtime
        .binary_blob_store()
        .expect("builder-created runtime must expose binary blob serving store");
    let blob_ref = binary_store
        .put_bytes("image/png", bytes::Bytes::from_static(b"tiny-png"))
        .await
        .expect("binary put");
    let served = binary_store
        .get_bytes(&blob_ref.blob_id)
        .await
        .expect("binary get");
    assert_eq!(served.data.as_ref(), b"tiny-png");

    let stored = blob_store.get(&blob_ref.blob_id).await.expect("blob get");
    assert_eq!(stored.media_type, "image/png");
    assert_eq!(
        base64::engine::general_purpose::STANDARD
            .decode(stored.data.as_bytes())
            .expect("stored blob base64")
            .as_slice(),
        b"tiny-png"
    );

    runtime.mob_handle().stop().await.expect("stop");
}
