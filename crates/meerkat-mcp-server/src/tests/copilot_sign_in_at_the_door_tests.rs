//! Rows for what a caller of the MCP server is told when the GitHub Copilot
//! account behind a session needs a new sign-in.
//!
//! The answers are read as the wire document a client receives: the
//! `error` member the `rkat-mcp` binary writes for a failed `tools/call`
//! (`code`, `message`, and `data` when the error has any).
//!
//! Two scenes:
//!
//! - **The built-in Copilot client** (`CopilotDoor`): the server's own
//!   handlers over a session service whose factory resolves a GitHub Copilot
//!   device sign-in through the product's own path (the realm's binding, the
//!   stored sign-in, the Copilot runtime's resolution and mint, the routed
//!   client). Only the Copilot runtime's HTTP transport is replaced, by
//!   scripted answers (`AgentFactory::with_scripted_copilot_answers_for_tests`,
//!   behind the facade's test-only feature `__meerkat-test-scripted-copilot`).
//!   No client is handed in.
//! - **A client that is handed in** (`AccountClient`): the server's own
//!   handlers over a client whose answer to the cause hook the rows choose.
//!   That answer is built in one place, [`account_answer`].
//!
//! No row sends a request to a provider: every refused request is answered
//! before one, and the rows read that from the transport's request count.
//!
//! Two answers were text only before these rows' fix and are typed now: a
//! plain `meerkat_resume` refused at its run's start (the live turn's error
//! reached the door as a terminal failure's text; the door now reads the
//! run's typed turn error beside it), and the provider-auth failure of a
//! build (answered as an internal error's text; it now carries its data).
#![allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use async_trait::async_trait;
use meerkat::{AgentFactory, FactoryAgentBuilder, PersistenceBundle, SessionStore};
use meerkat_client::types::LlmStream;
use meerkat_client::{LlmClient, LlmError, LlmRequest, TestClient};
use meerkat_core::Provider;
use meerkat_core::model_profile::capabilities::EffortLevel;
use meerkat_core::service::{
    CreateSessionRequest, DeferredPromptPolicy, InitialTurnPolicy, SessionBuildOptions,
};
use serde_json::{Value, json};

use super::{materialize_test_mcp_fixture, unwrap_payload};
use crate::{McpActorMaterializationMode, MeerkatMcpState, ToolCallError, handle_tools_call};

// ---------------------------------------------------------------------------
// What the caller receives
// ---------------------------------------------------------------------------

/// The `error` member of the JSON-RPC response the `rkat-mcp` binary writes
/// for a failed `tools/call` (`src/main.rs`): `code`, `message`, and `data`
/// only when the error has any.
fn wire_error(error: &ToolCallError) -> Value {
    let mut document = json!({ "code": error.code, "message": error.message });
    if let Some(data) = error.data.as_ref() {
        document["data"] = data.clone();
    }
    document
}

/// A failed `tools/call`, as the wire document its caller receives.
async fn refused_call(state: &MeerkatMcpState, tool: &str, arguments: Value) -> Value {
    match Box::pin(handle_tools_call(state, tool, &arguments)).await {
        Ok(answer) => panic!("{tool} {arguments} was served: {answer}"),
        Err(error) => wire_error(&error),
    }
}

/// The credential material of the Copilot scene: the stored sign-in's
/// token, every token the scripted exchange mints, and the credential
/// account's identifier. (The scene stores its sign-in; no device code
/// exists in it.)
const SOURCE_TOKEN: &str = "stub-source-token-do-not-print";
const MINTED_TOKENS: [&str; 3] = ["derived-one", "derived-two", "derived-three"];
const COPILOT_ACCOUNT: &str = "github_copilot_door_account";
/// The refresh token of a sign-in that renews itself.
const SOURCE_REFRESH_TOKEN: &str = "stub-refresh-token-do-not-print";

/// The credential strings `document` contains, anywhere in its text.
fn credentials_named_in(document: &Value) -> Vec<&'static str> {
    let text = document.to_string();
    std::iter::once(SOURCE_TOKEN)
        .chain(MINTED_TOKENS)
        .chain(std::iter::once(COPILOT_ACCOUNT))
        .chain(std::iter::once(SOURCE_REFRESH_TOKEN))
        .filter(|secret| text.contains(secret))
        .collect()
}

/// The whole document names no token and no account identifier.
#[track_caller]
fn assert_names_no_credential(scene: &str, document: &Value) {
    assert_eq!(
        credentials_named_in(document),
        Vec::<&str>::new(),
        "{scene}: the answer names credential material: {document}"
    );
}

/// The check above reads the whole document: a credential in any member,
/// at any depth, is found.
#[test]
fn the_credential_scan_reads_the_whole_document() {
    assert_eq!(
        credentials_named_in(&json!({
            "code": -32603,
            "message": format!("failed for account {COPILOT_ACCOUNT}"),
            "data": {"nested": [{"bearer": "derived-two"}]},
        })),
        vec!["derived-two", COPILOT_ACCOUNT]
    );
    assert_eq!(
        credentials_named_in(&json!({"code": -32603, "message": "failed"})),
        Vec::<&str>::new()
    );
}

/// The level refusal's typed data for a list that is not loaded, read by
/// its members: `(kind, reason, requested, retryable, cause)`.
fn refusal_facts(document: &Value) -> (Value, Value, Value, Value, Option<Value>) {
    let data = &document["data"];
    let refusal = &data["reasoning_effort_refusal"];
    (
        data["kind"].clone(),
        refusal["reason"].clone(),
        refusal["requested"].clone(),
        data["retryable"].clone(),
        refusal.get("cause").cloned(),
    )
}

/// The refusal that tells the caller to sign in again: invalid params, the
/// typed refusal with the cause `new_sign_in_required`, not retryable, and
/// words that say what to do.
#[track_caller]
fn assert_refused_for_a_new_sign_in(scene: &str, document: &Value) {
    assert_eq!(document["code"], -32602, "{scene}: {document}");
    assert_eq!(
        refusal_facts(document),
        (
            json!("reasoning_effort_refused"),
            json!("supported_levels_unavailable"),
            json!("high"),
            json!(false),
            Some(json!("new_sign_in_required")),
        ),
        "{scene}: {document}"
    );
    let message = document["message"].as_str().unwrap_or_default();
    assert!(
        message.ends_with("Sign in again before making a new request."),
        "{scene}: the words say to sign in again: {document}"
    );
    assert!(
        !message.contains("try again once it is"),
        "{scene}: the words do not say to try again: {document}"
    );
    assert_names_no_credential(scene, document);
}

/// The refusal without a cause, as released: invalid params, the typed
/// refusal with no `cause` member (and no `not_before`), retryable as the
/// reason alone decides, and the released words.
#[track_caller]
fn assert_refused_without_a_cause(scene: &str, document: &Value) {
    assert_eq!(document["code"], -32602, "{scene}: {document}");
    assert_eq!(
        refusal_facts(document),
        (
            json!("reasoning_effort_refused"),
            json!("supported_levels_unavailable"),
            json!("high"),
            json!(true),
            None,
        ),
        "{scene}: {document}"
    );
    assert_eq!(
        document["data"]["reasoning_effort_refusal"].get("not_before"),
        None,
        "{scene}: {document}"
    );
    let message = document["message"].as_str().unwrap_or_default();
    assert!(
        message.ends_with("the account's model list is not loaded; try again once it is"),
        "{scene}: the released words: {document}"
    );
    assert_names_no_credential(scene, document);
}

/// The typed provider-auth failure that asks for a new sign-in, as JSON-RPC
/// answers it (docs/api/rpc.mdx): `data` holds `cause: "provider_auth"`,
/// `kind: "user_reauth_required"`, the provider, the realm and binding the
/// session names, and the build failure's cause (six members); it carries
/// no level refusal.
#[track_caller]
fn assert_the_typed_sign_in_failure(scene: &str, document: &Value) {
    let data = &document["data"];
    assert_eq!(
        (
            data.get("cause"),
            data.get("kind"),
            data.get("provider"),
            data.get("realm_id"),
            data.get("binding_id"),
            data.get("agent_build_failure_cause"),
            data.get("reasoning_effort_refusal"),
        ),
        (
            Some(&json!("provider_auth")),
            Some(&json!("user_reauth_required")),
            Some(&json!("openai")),
            Some(&json!(COPILOT_REALM)),
            Some(&json!(COPILOT_BINDING)),
            Some(&json!("LlmIdentityUnresolvable")),
            None,
        ),
        "{scene}: the sign-in failure is typed data, not text: {document}"
    );
    assert_eq!(
        (document["code"].as_i64(), document["message"].as_str()),
        (
            Some(-32603),
            Some(
                "Agent error: provider authentication failed: provider=openai \
                 kind=user_reauth_required binding=global/copilot_openai"
            )
        ),
        "{scene}: the code and the text this failure always had here: {document}"
    );
    assert_names_no_credential(scene, document);
}

// ---------------------------------------------------------------------------
// The built-in Copilot client at the door, over scripted HTTP answers
// ---------------------------------------------------------------------------

const COPILOT_REALM: &str = "global";
const COPILOT_BINDING: &str = "copilot_openai";
const COPILOT_MODEL: &str = "gpt-5.4";

/// A clock that answers the time it was made at, every time.
fn frozen_clock() -> Arc<dyn Fn() -> chrono::DateTime<chrono::Utc> + Send + Sync> {
    let now = chrono::Utc::now();
    Arc::new(move || now)
}

/// An MCP server state whose sessions are built by a factory that resolves
/// a GitHub Copilot device sign-in through the product's own path. Only the
/// Copilot runtime's HTTP transport is replaced.
///
/// The script, in the order the scene asks for it:
/// 1. a token and a model list that states the model's levels (the first
///    sign-in: a session is built on it);
/// 2. a token whose listing is unavailable, twice (the second sign-in: the
///    account serves without a list);
/// 3. a token whose listing asks for an action on the account (the third
///    sign-in: it needs a new one);
/// 4. after that every request is answered with the account action.
struct CopilotDoor {
    _temp: tempfile::TempDir,
    state: MeerkatMcpState,
    requests: Arc<dyn Fn() -> u64 + Send + Sync>,
    token_store: Arc<dyn meerkat_core::auth::TokenStore>,
    identity: meerkat_core::AuthCredentialIdentity,
    /// The door's clock: the time it was opened at, every time.
    clock: Arc<dyn Fn() -> chrono::DateTime<chrono::Utc> + Send + Sync>,
}

impl CopilotDoor {
    async fn open() -> Self {
        // A base no request can leave the host for: nothing listens on the
        // loopback discard port.
        let token = |name: &str| {
            (
                200_u16,
                json!({
                    "token": name,
                    "expires_at": chrono::Utc::now().timestamp() + 3600,
                    "refresh_in": 1800,
                    "endpoints": {"api": "https://127.0.0.1:9"}
                }),
            )
        };
        let list = (
            200_u16,
            json!({
                "data": [{
                    "id": COPILOT_MODEL,
                    "policy": {"state": "enabled"},
                    "supported_endpoints": ["/responses"],
                    "capabilities": {"supports": {"reasoning_effort": ["low", "medium", "high"]}}
                }]
            }),
        );
        let unavailable = (503_u16, json!({"message": "temporary"}));
        let needs_an_account_action = (
            403_u16,
            json!({
                "message": "Copilot access needs an action on the account",
                "error_details": {"notification_id": "copilot_account_action"}
            }),
        );
        let mut answers = vec![
            token(MINTED_TOKENS[0]),
            list,
            token(MINTED_TOKENS[1]),
            unavailable.clone(),
            unavailable,
            token(MINTED_TOKENS[2]),
        ];
        answers.extend(std::iter::repeat_n(needs_an_account_action, 9));
        Self::open_scripted(answers).await
    }

    /// The door over `answers`: the Copilot runtime's scripted HTTP
    /// answers (status and JSON body; a null body is an empty one), in the
    /// order they are asked for.
    async fn open_scripted(answers: Vec<(u16, Value)>) -> Self {
        let account =
            meerkat_core::CredentialAccountId::parse(COPILOT_ACCOUNT).expect("valid account");
        let mut section = meerkat_core::RealmConfigSection::default();
        section.backend.insert(
            COPILOT_BINDING.into(),
            meerkat_core::BackendProfileConfig {
                provider: "openai".into(),
                backend_kind: meerkat_core::provider_matrix::OpenAiBackendKind::Copilot
                    .as_str()
                    .into(),
                base_url: None,
                options: Value::Null,
                server: None,
            },
        );
        section.auth.insert(
            COPILOT_BINDING.into(),
            meerkat_core::AuthProfileConfig {
                provider: "openai".into(),
                auth_method: meerkat_core::provider_matrix::OpenAiAuthMethod::GitHubCopilotOauth
                    .as_str()
                    .into(),
                source: meerkat_core::CredentialSourceSpec::ManagedStore,
                constraints: Default::default(),
                metadata_defaults: Default::default(),
            },
        );
        section.binding.insert(
            COPILOT_BINDING.into(),
            meerkat_core::ProviderBindingConfig {
                backend_profile: COPILOT_BINDING.into(),
                auth_profile: COPILOT_BINDING.into(),
                credential_account: Some(account.clone()),
                default_model: None,
                policy: Default::default(),
                provider_default: true,
            },
        );
        let mut config = meerkat_core::Config::default();
        config.realm.insert(COPILOT_REALM.into(), section);

        let temp = tempfile::tempdir().unwrap();
        // The sign-in is kept in the scene's own memory, never in the user's
        // credential store.
        let persistence = meerkat::TokenStoreBackend::Ephemeral
            .open_with_refresh_authority()
            .expect("the scene's credential store opens");
        let token_store = persistence.token_store();
        let clock = frozen_clock();
        let (factory, requests) = AgentFactory::new(temp.path().join("sessions"))
            .runtime_root(temp.path().join("runtime"))
            .project_root(temp.path().join("project"))
            .builtins(false)
            .shell(false)
            .with_provider_auth_persistence(persistence)
            // The account's clock stands still: its next listing is never
            // due inside a row, so a refused run asks the account nothing.
            .with_scripted_copilot_clock_for_tests(Arc::clone(&clock))
            .with_scripted_copilot_answers_for_tests(answers);
        let config_store: Arc<dyn meerkat_core::ConfigStore> = Arc::new(
            meerkat_core::MemoryConfigStore::new(config.clone(), meerkat_models::canonical()),
        );
        let builder =
            FactoryAgentBuilder::new_with_config_store(factory, config, Arc::clone(&config_store));
        let store: Arc<dyn SessionStore> = Arc::new(meerkat::MemoryStore::new());
        let (service, runtime_adapter) =
            meerkat::surface::build_runtime_backed_service_with_default_reconfigure_host(
                builder,
                10,
                PersistenceBundle::new(
                    store,
                    Arc::new(meerkat_runtime::InMemoryRuntimeStore::new()),
                    Arc::new(meerkat_store::FsBlobStore::new(temp.path().join("blobs"))),
                )
                .expect("construct runtime authority"),
                temp.path().join("config_state.json"),
            )
            .expect("compose the runtime-backed service");
        // The server's state as its test constructor composes it, with the
        // session service, its runtime and its configuration replaced by
        // the ones above: every handler of the door is the product's.
        let mut state =
            MeerkatMcpState::new_with_store(Arc::new(meerkat::MemoryStore::new())).await;
        state.service = service;
        state.runtime_adapter = runtime_adapter;
        state.config_runtime = Arc::new(meerkat_core::ConfigRuntime::new(
            config_store,
            temp.path().join("config_state.json"),
        ));
        let door = Self {
            _temp: temp,
            state,
            requests,
            token_store,
            identity: meerkat_core::AuthCredentialIdentity::Account(
                meerkat_core::CredentialAccountRef {
                    realm: meerkat_core::RealmId::parse(COPILOT_REALM).expect("valid realm"),
                    account,
                },
            ),
            clock,
        };
        door.sign_in().await;
        door
    }

    /// As a device login does: the sign-in is published to the door's auth
    /// lease and stored, marked with that publication.
    async fn sign_in(&self) {
        let tokens = meerkat_core::auth::PersistedTokens {
            auth_mode: meerkat_core::auth::PersistedAuthMode::GithubCopilotOauth,
            primary_secret: Some(SOURCE_TOKEN.to_string()),
            refresh_token: None,
            id_token: None,
            expires_at: None,
            last_refresh: Some(chrono::Utc::now()),
            scopes: vec!["read:user".to_string()],
            account_id: None,
            metadata: Value::Null,
        };
        let transition = meerkat_core::publish_token_lifecycle_acquired_for_identity(
            &self.state.runtime_adapter.generated_auth_lease_handle(),
            &self.identity,
            &tokens,
        )
        .expect("the sign-in is published to the lease");
        let key = meerkat_core::auth::TokenKey::from_credential_identity(&self.identity);
        let marked = meerkat_core::mark_tokens_lifecycle_published_for_transition(
            &key,
            &tokens,
            &transition,
        )
        .expect("the stored sign-in carries its publication");
        self.token_store
            .save(&meerkat_core::AdmissionGuard::none(), &key, &marked)
            .await
            .expect("the sign-in is stored");
    }

    /// A later sign-in on the account that is due for its own refresh at
    /// once: it holds a refresh token, and by the door's clock its GitHub
    /// token expires inside the refresh window. Published to the door's
    /// auth lease and stored, marked with that publication, as a login
    /// does.
    async fn sign_in_due_for_refresh(&self) {
        let tokens = meerkat_core::auth::PersistedTokens {
            auth_mode: meerkat_core::auth::PersistedAuthMode::GithubCopilotOauth,
            primary_secret: Some(SOURCE_TOKEN.to_string()),
            refresh_token: Some(SOURCE_REFRESH_TOKEN.to_string()),
            id_token: None,
            expires_at: Some((self.clock)() + chrono::Duration::seconds(30)),
            last_refresh: Some(chrono::Utc::now()),
            scopes: vec!["read:user".to_string()],
            account_id: None,
            metadata: Value::Null,
        };
        let transition = meerkat_core::publish_token_lifecycle_acquired_for_identity(
            &self.state.runtime_adapter.generated_auth_lease_handle(),
            &self.identity,
            &tokens,
        )
        .expect("the later sign-in is published to the lease");
        let key = meerkat_core::auth::TokenKey::from_credential_identity(&self.identity);
        let marked = meerkat_core::mark_tokens_lifecycle_published_for_transition(
            &key,
            &tokens,
            &transition,
        )
        .expect("the stored sign-in carries its publication");
        self.token_store
            .save(&meerkat_core::AdmissionGuard::none(), &key, &marked)
            .await
            .expect("the later sign-in is stored");
    }

    fn phase(&self) -> Option<meerkat_core::handles::AuthLeasePhase> {
        self.state
            .runtime_adapter
            .generated_auth_lease_handle()
            .snapshot(&meerkat_core::handles::LeaseKey::from_credential_identity(
                &self.identity,
            ))
            .phase
    }

    fn binding() -> meerkat_core::AuthBindingRef {
        meerkat_core::AuthBindingRef {
            realm: meerkat_core::RealmId::parse(COPILOT_REALM).expect("valid realm"),
            binding: meerkat_core::BindingId::parse(COPILOT_BINDING).expect("valid binding"),
            profile: None,
            origin: meerkat_core::connection::BindingOrigin::Configured,
        }
    }

    /// A session built and live at `high` on the first sign-in, with no
    /// turn run: nothing is sent to a provider.
    async fn live_session_at_high(&self) -> meerkat::SessionId {
        self.live_session(Some(EffortLevel::High)).await
    }

    /// A session built and live on the first sign-in at `level` (none: the
    /// session names no level), with no turn run: nothing is sent to a
    /// provider.
    async fn live_session(&self, level: Option<EffortLevel>) -> meerkat::SessionId {
        let session = meerkat::Session::new();
        let session_id = session.id().clone();
        materialize_test_mcp_fixture(
            &self.state,
            &session_id,
            McpActorMaterializationMode::Fresh,
            move |bindings| {
                let router = Arc::new(meerkat_mcp::McpRouterAdapter::new(
                    meerkat_mcp::McpRouter::new_with_surface_handle_and_stdio_profile(
                        Arc::clone(bindings.external_tool_surface()),
                        meerkat_mcp::McpStdioLaunchProfile::trusted_host(),
                    ),
                ));
                let router_tools: Arc<dyn meerkat::AgentToolDispatcher> = router.clone();
                let request = CreateSessionRequest {
                    injected_context: Vec::new(),
                    model: COPILOT_MODEL.to_string(),
                    prompt: "deferred".to_string().into(),
                    system_prompt: meerkat::SystemPromptOverride::Inherit,
                    max_tokens: Some(128),
                    event_tx: None,
                    initial_turn: InitialTurnPolicy::Defer,
                    deferred_prompt_policy: DeferredPromptPolicy::Discard,
                    build: Some(SessionBuildOptions {
                        provider: Some(Provider::OpenAI),
                        auth_binding: Some(Self::binding()),
                        provider_params: level.map(|level| {
                            meerkat_core::lifecycle::run_primitive::ProviderParamsOverride {
                                reasoning_effort: Some(level),
                                ..Default::default()
                            }
                        }),
                        resume_session: Some(session),
                        external_tools: Some(router_tools),
                        override_image_generation: meerkat_core::ToolCategoryOverride::Disable,
                        runtime_build_mode: meerkat_core::RuntimeBuildMode::SessionOwned(bindings),
                        ..Default::default()
                    }),
                    labels: None,
                };
                (request, router)
            },
        )
        .await;
        assert_eq!(
            (self.requests)(),
            2,
            "one mint and its listing serve the build on the first sign-in"
        );
        session_id
    }

    /// A `meerkat_run` at `high` on the account, as its caller sends it.
    fn run_at_high() -> Value {
        json!({
            "prompt": "Reply briefly.",
            "model": COPILOT_MODEL,
            "provider": "openai",
            "auth_binding": {"realm": COPILOT_REALM, "binding": COPILOT_BINDING},
            "reasoning_effort": "high",
            "enable_builtins": false
        })
    }
}

/// What the door answered on one walk of the Copilot scene.
struct DoorAnswers {
    /// A `meerkat_run` at a level while the account serves without a list
    /// and its lease admits the sign-in.
    run_without_a_list: Value,
    /// A plain `meerkat_resume` of the live session that holds a level, in
    /// that same state.
    plain_resume_without_a_list: Value,
    /// A `meerkat_run` at a level whose build meets the listing that asks
    /// for an action on the account: no client exists for it.
    run_that_needs_a_new_sign_in: Value,
    /// A plain `meerkat_resume` of the live session once the lease requires
    /// a new sign-in: the session's client exists, its account has no list.
    plain_resume_that_needs_a_new_sign_in: Value,
    /// A `meerkat_resume` of the live session that names another level in
    /// that state: the server rebuilds the session, and no client exists
    /// for the rebuild.
    level_resume_that_needs_a_new_sign_in: Value,
}

/// One walk of the scene: a session is built and live at `high` on the
/// first sign-in; the account then loses its list (the second sign-in's
/// listing is unavailable) and then needs a new sign-in (the third
/// sign-in's listing asks for an action on the account), by the listing's
/// own answers. The door is asked in each state.
///
/// The witnesses are the walk's, not a row's: the requests the account was
/// sent and the lease's phase. No request is sent for a refused level or on
/// a marked sign-in.
async fn walk_the_account() -> DoorAnswers {
    let door = CopilotDoor::open().await;
    let session_id = door.live_session_at_high().await;
    let plain_resume = || json!({"session_id": session_id.to_string(), "prompt": "a turn"});

    // The second sign-in: its listing is unavailable, so the account serves
    // without a list. The run's own build makes the mint and the listings.
    door.sign_in().await;
    let run_without_a_list =
        refused_call(&door.state, "meerkat_run", CopilotDoor::run_at_high()).await;
    println!("MCP DOOR [run, no list, lease admits] {run_without_a_list}");
    assert_eq!((door.requests)(), 5, "a mint and two failed listings");
    assert_eq!(
        door.phase(),
        Some(meerkat_core::handles::AuthLeasePhase::Valid),
        "the lease admits the sign-in"
    );
    let plain_resume_without_a_list =
        refused_call(&door.state, "meerkat_resume", plain_resume()).await;
    println!("MCP DOOR [plain resume, no list, lease admits] {plain_resume_without_a_list}");
    assert_eq!((door.requests)(), 5, "no request for a refused level");

    // The third sign-in: its listing asks for an action on the account. The
    // run's own build makes the mint and the listing.
    door.sign_in().await;
    let run_that_needs_a_new_sign_in =
        refused_call(&door.state, "meerkat_run", CopilotDoor::run_at_high()).await;
    println!("MCP DOOR [run, new sign-in required] {run_that_needs_a_new_sign_in}");
    assert_eq!((door.requests)(), 7, "a mint and its listing");
    assert_eq!(
        door.phase(),
        Some(meerkat_core::handles::AuthLeasePhase::ReauthRequired),
        "the listing's answer marked the sign-in"
    );
    let plain_resume_that_needs_a_new_sign_in =
        refused_call(&door.state, "meerkat_resume", plain_resume()).await;
    println!(
        "MCP DOOR [plain resume, new sign-in required] {plain_resume_that_needs_a_new_sign_in}"
    );
    let level_resume_that_needs_a_new_sign_in = refused_call(
        &door.state,
        "meerkat_resume",
        json!({
            "session_id": session_id.to_string(),
            "prompt": "a turn at another level",
            "reasoning_effort": "low"
        }),
    )
    .await;
    println!(
        "MCP DOOR [resume names a level, new sign-in required] \
         {level_resume_that_needs_a_new_sign_in}"
    );
    assert_eq!(
        (door.requests)(),
        7,
        "no request for a refused level, and none on a marked sign-in"
    );

    DoorAnswers {
        run_without_a_list,
        plain_resume_without_a_list,
        run_that_needs_a_new_sign_in,
        plain_resume_that_needs_a_new_sign_in,
        level_resume_that_needs_a_new_sign_in,
    }
}

/// A `meerkat_run` at a level, while the account serves without a list and
/// its lease admits the sign-in, keeps the released answer: the typed
/// refusal with no cause, `retryable` true and the released words, and it
/// names no created session.
#[tokio::test]
async fn copilot_door_a_run_refused_without_a_list_keeps_the_released_answer() {
    let run = walk_the_account().await.run_without_a_list;
    assert_refused_without_a_cause("run, no list", &run);
    assert_eq!(
        (
            run["data"].get("session_id"),
            run["data"].get("session_created")
        ),
        (None, None),
        "the build refused the level before a session was created: {run}"
    );
}

/// No answer of the walk names credential material: not the stored
/// sign-in's token, not a token the exchange minted, not the credential
/// account's identifier. And the words of a refused turn follow the cause:
/// a list that is not loaded says to try again, and a sign-in that must be
/// renewed says to sign in again and does not say to try again. (The words
/// are for people; the typed members are the two rows below.)
#[tokio::test]
async fn copilot_door_no_answer_names_credential_material_and_the_words_follow_the_cause() {
    let answers = walk_the_account().await;
    for (scene, document) in [
        ("run, no list", &answers.run_without_a_list),
        (
            "plain resume, no list",
            &answers.plain_resume_without_a_list,
        ),
        (
            "run, new sign-in required",
            &answers.run_that_needs_a_new_sign_in,
        ),
        (
            "plain resume, new sign-in required",
            &answers.plain_resume_that_needs_a_new_sign_in,
        ),
        (
            "resume names a level, new sign-in required",
            &answers.level_resume_that_needs_a_new_sign_in,
        ),
    ] {
        assert_names_no_credential(scene, document);
    }
    let words = |document: &Value| document["message"].as_str().unwrap_or_default().to_string();
    let without_a_list = words(&answers.plain_resume_without_a_list);
    assert!(
        without_a_list.ends_with("the account's model list is not loaded; try again once it is"),
        "{without_a_list}"
    );
    let needs_a_new_sign_in = words(&answers.plain_resume_that_needs_a_new_sign_in);
    assert!(
        needs_a_new_sign_in.ends_with("Sign in again before making a new request.")
            && !needs_a_new_sign_in.contains("try again once it is"),
        "{needs_a_new_sign_in}"
    );
}

/// A plain `meerkat_resume` of a live session that holds a level, refused
/// at its run's start, answers the typed refusal, as a `meerkat_run` at a
/// level answers it: with no cause while the lease admits the sign-in (the
/// released data), and with the cause `new_sign_in_required`, `retryable`
/// false, once the lease requires a new sign-in.
///
/// Before the fix the door answered both with the internal error code and
/// text only (`-32603`, `"Agent error: agent error: Terminal failure: Failed
/// (FatalFailure): agent error: reasoning effort ..."`, no data): the
/// session service hands a live turn's failed run on as a terminal failure
/// whose message is the refusal's text. The door now reads the run's typed
/// turn error beside that error
/// (`run_machine_committed_live_turn_reporting_terminal`).
#[tokio::test]
async fn copilot_door_a_resume_refused_at_a_held_level_names_the_new_sign_in_only_when_the_lease_requires_one()
 {
    let answers = walk_the_account().await;
    assert_refused_without_a_cause(
        "plain resume, no list",
        &answers.plain_resume_without_a_list,
    );
    assert_refused_for_a_new_sign_in(
        "plain resume, new sign-in required",
        &answers.plain_resume_that_needs_a_new_sign_in,
    );
}

/// Where no client exists yet on an account that needs a new sign-in, the
/// door answers the typed provider-auth failure (`cause: "provider_auth"`,
/// `kind: "user_reauth_required"`, the provider, the realm and the
/// binding), as JSON-RPC answers it: a `meerkat_run` (its session's build
/// resolves the binding) and a `meerkat_resume` that names a level on a
/// live session (the server rebuilds the session for it). Both fail at the
/// client's build, before a level is judged. The code is the one this
/// failure always had here (`-32603`).
///
/// Before the fix the door answered both with that code and text only
/// (`"Agent error: provider authentication failed: provider=openai
/// kind=user_reauth_required binding=global/copilot_openai"`, no data).
#[tokio::test]
async fn copilot_door_a_build_without_a_client_answers_the_typed_sign_in_failure() {
    let answers = walk_the_account().await;
    assert_the_typed_sign_in_failure(
        "run, new sign-in required",
        &answers.run_that_needs_a_new_sign_in,
    );
    assert_the_typed_sign_in_failure(
        "resume names a level, new sign-in required",
        &answers.level_resume_that_needs_a_new_sign_in,
    );
}

/// A build while the provider refuses the account's token exchange without
/// naming a reason (HTTP 403, an empty body, no header: neither a rate
/// limit nor an action on the account). No level is judged: `meerkat_run`
/// answers the typed provider-auth failure with its kind unchanged
/// (`source_unavailable`, which clears on its own) and one more member,
/// `detail: "token_exchange_refused"`, and its text ends with what to do in
/// both directions. The code is the one a build's provider-auth failure
/// always had here. Nobody is told that they must sign in: the sign-in
/// stays valid.
#[tokio::test]
async fn copilot_door_a_run_during_an_unexplained_exchange_refusal_carries_its_detail() {
    let door =
        CopilotDoor::open_scripted(std::iter::repeat_n((403_u16, Value::Null), 4).collect()).await;
    let scene = "run, the exchange refused without a reason";
    let document = refused_call(&door.state, "meerkat_run", CopilotDoor::run_at_high()).await;
    let data = &document["data"];
    assert_eq!(
        (
            data.get("cause"),
            data.get("kind"),
            data.get("detail"),
            data.get("provider"),
            data.get("realm_id"),
            data.get("binding_id"),
            data.get("agent_build_failure_cause"),
            data.get("reasoning_effort_refusal"),
        ),
        (
            Some(&json!("provider_auth")),
            Some(&json!("source_unavailable")),
            Some(&json!("token_exchange_refused")),
            Some(&json!("openai")),
            Some(&json!(COPILOT_REALM)),
            Some(&json!(COPILOT_BINDING)),
            Some(&json!("LlmIdentityUnresolvable")),
            None,
        ),
        "{scene}: the failure is typed data with its detail: {document}"
    );
    assert_eq!(
        data.as_object().map(serde_json::Map::len),
        Some(7),
        "{scene}: the six members and the detail, nothing more: {document}"
    );
    assert_eq!(
        (document["code"].as_i64(), document["message"].as_str()),
        (
            Some(-32603),
            Some(
                "Agent error: provider authentication failed: provider=openai \
                 kind=source_unavailable binding=global/copilot_openai \
                 detail=token_exchange_refused. The provider refused the account's token \
                 exchange and named neither a rate limit nor an action on the account: try \
                 again, and if it is refused again, sign in again or check the account's access."
            )
        ),
        "{scene}: the code a build's provider-auth failure has here, and its text: {document}"
    );
    assert_names_no_credential(scene, &document);
    assert_eq!((door.requests)(), 1, "{scene}: the build's one exchange");
    assert_eq!(
        door.phase(),
        Some(meerkat_core::handles::AuthLeasePhase::Valid),
        "{scene}: the sign-in stays valid"
    );
}

/// A live turn's typed answer follows the typed reason of its run's turn
/// error, wherever in the turn the failure arose
/// (`failed_live_turn_tool_error`). `error` is the turn's error as the
/// session service hands it on: a terminal failure whose message is the
/// failure's text.
///
/// - A refused level answers the typed refusal a build answers, with its
///   cause and its own `retryable`.
/// - A turn error with another reason, or none, has no typed answer: the
///   turn is answered from its error alone, as before. A turn whose build
///   provider authentication prevented is one of these: its turn error
///   holds the failure's sentence and no typed reason, so this projection
///   answers it as text (the builds this server answers before a turn stay
///   typed; those are the rows above).
#[test]
fn a_failed_live_turns_typed_reason_decides_its_answer() {
    use meerkat_core::event::AgentErrorReason;
    use meerkat_core::{TurnErrorMetadata, TurnTerminalCauseKind, TurnTerminalOutcome};

    let terminal_failure = |text: &str| {
        crate::SessionError::Agent(meerkat::AgentError::TerminalFailure {
            outcome: TurnTerminalOutcome::Failed,
            cause_kind: TurnTerminalCauseKind::FatalFailure,
            message: text.to_string(),
        })
    };
    let turn_error = |reason: Option<AgentErrorReason>| {
        let mut turn_error = TurnErrorMetadata::terminal(
            TurnTerminalCauseKind::FatalFailure,
            TurnTerminalOutcome::Failed,
            "the run failed",
        );
        turn_error.reason = reason;
        turn_error
    };

    // A refused level.
    let refusal = json!({
        "requested": "high", "provider": "openai", "model": COPILOT_MODEL,
        "route": {"backend": "copilot", "api": "responses"},
        "reason": "supported_levels_unavailable", "supported": null, "facts": null,
        "cause": "new_sign_in_required",
    });
    let typed: meerkat_core::ReasoningEffortRefusal =
        serde_json::from_value(refusal.clone()).expect("a refusal document reads");
    let answer = crate::failed_live_turn_tool_error(
        &terminal_failure("agent error: the refusal's sentence"),
        &turn_error(Some(AgentErrorReason::ReasoningEffortRefused {
            refusal: Box::new(typed),
        })),
    )
    .expect("a refused level has a typed answer");
    let document = wire_error(&answer);
    assert_eq!(document["code"], -32602, "{document}");
    assert_eq!(
        document["data"],
        json!({
            "kind": "reasoning_effort_refused",
            "retryable": false,
            "reasoning_effort_refusal": refusal,
        }),
        "{document}"
    );

    // Any other reason, and none. The turn error of a build that provider
    // authentication prevented is the last: the sentence, no typed reason.
    let error = terminal_failure("agent error: the client could not be built");
    for reason in [
        None,
        Some(AgentErrorReason::ToolGrantGateRefused {
            refusal: meerkat_core::tool_grant::GrantGateRefusal::NoGrantService,
        }),
    ] {
        assert!(
            crate::failed_live_turn_tool_error(&error, &turn_error(reason.clone())).is_none(),
            "{reason:?}"
        );
    }
    let sign_in_failure = meerkat_core::SessionError::provider_auth_failure(
        meerkat_core::service::SessionProviderAuthFailure {
            kind: meerkat_core::AuthErrorKind::UserReauthRequired,
            provider: Provider::OpenAI,
            realm_id: Some(meerkat_core::RealmId::parse(COPILOT_REALM).expect("valid realm")),
            binding_id: Some(
                meerkat_core::BindingId::parse(COPILOT_BINDING).expect("valid binding"),
            ),
        },
    );
    let cause =
        meerkat_core::lifecycle::CoreApplyFailureCause::from_session_error(&sign_in_failure);
    assert_eq!(cause.reason(), None);
    assert!(
        crate::failed_live_turn_tool_error(
            &error,
            &TurnErrorMetadata::runtime_apply_failure(cause.message())
        )
        .is_none(),
        "a provider-auth build failure's turn error has no typed answer here"
    );
}

/// A live turn that ends because its credential needs a new sign-in has a
/// typed answer: the code and the message such a failed turn always had
/// here (the internal error, -32603, as a build that provider
/// authentication prevented keeps them), and the turn error as the data's
/// `error`, as JSON-RPC answers a failed turn, whose reason names the
/// binding. A host reads which binding to sign in to from the data and
/// never from the text. The unit auth reason of a refused credential the
/// host still holds as usable has no typed answer, as before.
#[test]
fn a_failed_live_turn_that_needs_a_new_sign_in_answers_its_turn_error() {
    use meerkat_core::event::AgentErrorReason;
    use meerkat_core::{TurnErrorMetadata, TurnTerminalCauseKind, TurnTerminalOutcome};

    let error = crate::SessionError::Agent(meerkat::AgentError::TerminalFailure {
        outcome: TurnTerminalOutcome::Failed,
        cause_kind: TurnTerminalCauseKind::LlmFailure,
        message: "LLM failure terminal turn: the failure's sentence".to_string(),
    });
    let mut turn_error = TurnErrorMetadata::terminal(
        TurnTerminalCauseKind::LlmFailure,
        TurnTerminalOutcome::Failed,
        "the failure's sentence",
    );
    turn_error.provider = Some("openai".to_string());
    turn_error.retryable = Some(false);
    turn_error.reason = Some(AgentErrorReason::AuthReauthRequired {
        binding_key: format!("{COPILOT_REALM}/{COPILOT_BINDING}"),
        message: format!(
            "provider authentication failed: provider=openai kind=user_reauth_required \
             binding={COPILOT_REALM}/{COPILOT_BINDING}"
        ),
    });

    let answer = crate::failed_live_turn_tool_error(&error, &turn_error)
        .expect("a turn that needs a new sign-in has a typed answer");
    let document = wire_error(&answer);
    assert_eq!(
        document["code"], -32603,
        "the code such a failed turn always had here: {document}"
    );
    assert_eq!(
        document["message"],
        format!("Agent error: {error}"),
        "the message such a failed turn always had here: {document}"
    );
    assert_eq!(
        document["data"],
        json!({ "error": turn_error }),
        "the turn error, as JSON-RPC answers a failed turn: {document}"
    );
    assert_eq!(
        document["data"]["error"]["reason"]["binding_key"],
        format!("{COPILOT_REALM}/{COPILOT_BINDING}"),
        "{document}"
    );
    assert_names_no_credential("a turn that needs a new sign-in", &document);

    turn_error.reason = Some(AgentErrorReason::LlmAuthError);
    assert!(
        crate::failed_live_turn_tool_error(&error, &turn_error).is_none(),
        "the unit auth reason is answered from the turn's error alone, as before"
    );
}

/// A required sign-in reads alike wherever it is met. A live turn's error
/// for a session's own binding and the one for its model fallback target
/// get the same typed answer: the two differ in the binding they name and
/// its provider, nowhere else. A turn held on a fallback target that has no
/// usable credential has no typed answer here: it is answered from the
/// turn's error alone, as before.
#[test]
fn a_required_sign_in_reads_alike_for_an_own_binding_and_a_fallback_target() {
    use meerkat_core::event::AgentErrorReason;
    use meerkat_core::{TurnErrorMetadata, TurnTerminalCauseKind, TurnTerminalOutcome};

    let answer_for = |provider: &str, binding: &str| {
        let sentence =
            format!("LLM error ({provider}): Authentication failed: user reauth required");
        let error = crate::SessionError::Agent(meerkat::AgentError::TerminalFailure {
            outcome: TurnTerminalOutcome::Failed,
            cause_kind: TurnTerminalCauseKind::LlmFailure,
            message: format!("LLM failure terminal turn: {sentence}"),
        });
        let mut turn_error = TurnErrorMetadata::terminal(
            TurnTerminalCauseKind::LlmFailure,
            TurnTerminalOutcome::Failed,
            sentence,
        );
        turn_error.provider = Some(provider.to_string());
        turn_error.retryable = Some(false);
        turn_error.reason = Some(AgentErrorReason::AuthReauthRequired {
            binding_key: format!("{COPILOT_REALM}/{binding}"),
            message: format!(
                "provider authentication failed: provider={provider} \
                 kind=user_reauth_required binding={COPILOT_REALM}/{binding}"
            ),
        });
        let answer = crate::failed_live_turn_tool_error(&error, &turn_error)
            .expect("a turn that needs a new sign-in has a typed answer");
        wire_error(&answer)
    };
    let own = answer_for("openai", "own_sign_in");
    let target = answer_for("anthropic", "fallback_key");
    assert_eq!(
        target["code"], -32603,
        "the code such a failed turn always had here: {target}"
    );
    assert_eq!(
        target["data"]["error"]["reason"]["binding_key"],
        format!("{COPILOT_REALM}/fallback_key"),
        "the target's answer names the target's binding: {target}"
    );
    let renamed: Value = serde_json::from_str(
        &target
            .to_string()
            .replace("fallback_key", "own_sign_in")
            .replace("anthropic", "openai"),
    )
    .expect("the renamed answer is JSON");
    assert_eq!(
        renamed, own,
        "the two answers differ in the binding and its provider only"
    );
    assert_names_no_credential("a fallback target that needs a new sign-in", &target);

    let held_error = crate::SessionError::Agent(meerkat::AgentError::TerminalFailure {
        outcome: TurnTerminalOutcome::Failed,
        cause_kind: TurnTerminalCauseKind::FatalFailure,
        message: "fatal turn failure".to_string(),
    });
    let mut held = TurnErrorMetadata::terminal(
        TurnTerminalCauseKind::FatalFailure,
        TurnTerminalOutcome::Failed,
        "fallback-origin session requires explicit model reconfiguration",
    );
    held.provider = Some("anthropic".to_string());
    held.model = Some("claude-sonnet-4-5".to_string());
    held.retryable = Some(false);
    held.reason = Some(AgentErrorReason::ModelFallbackResumeHeld {
        provider: Provider::Anthropic,
        model: "claude-sonnet-4-5".to_string(),
        reason: meerkat_core::model_fallback::ModelFallbackSkipReason::AuthUnavailable,
    });
    assert!(
        crate::failed_live_turn_tool_error(&held_error, &held).is_none(),
        "a held fallback target is answered from the turn's error alone, as before"
    );
}

/// At the door: a live session on the account, and then the provider
/// refuses the sign-in (the account's lease requires a new one). A plain
/// `meerkat_resume` asks the account nothing and answers the typed turn
/// error: the code and the text such a failed turn always had here, and as
/// data the LLM failure kind and the reason that names the binding to sign
/// in to, in the words a refused build's payload has for that binding. The
/// answer names no token and no account.
#[tokio::test]
async fn copilot_door_a_live_turn_on_a_refused_sign_in_names_the_binding() {
    let door = CopilotDoor::open().await;
    let session_id = door.live_session(None).await;
    door.state
        .runtime_adapter
        .generated_auth_lease_handle()
        .mark_reauth_required(&meerkat_core::handles::LeaseKey::from_credential_identity(
            &door.identity,
        ))
        .expect("the lease takes the provider's refusal");

    let answer = refused_call(
        &door.state,
        "meerkat_resume",
        json!({"session_id": session_id.to_string(), "prompt": "a turn"}),
    )
    .await;
    println!("MCP DOOR [live turn, new sign-in required] {answer}");
    assert_eq!(
        (door.requests)(),
        2,
        "control: nothing is asked of the account on a marked sign-in"
    );
    assert_eq!(
        answer["code"], -32603,
        "the code such a failed turn always had here: {answer}"
    );
    assert!(
        answer["message"]
            .as_str()
            .is_some_and(|message| message.starts_with("Agent error: ")),
        "the text such a failed turn always had here: {answer}"
    );
    assert_eq!(
        answer["data"]["error"]["kind"], "llm_failure",
        "the turn error is the answer's data: {answer}"
    );
    assert_eq!(
        answer["data"]["error"]["reason"],
        json!({
            "reason_type": "auth_reauth_required",
            "binding_key": format!("{COPILOT_REALM}/{COPILOT_BINDING}"),
            "message": format!(
                "provider authentication failed: provider=openai kind=user_reauth_required \
                 binding={COPILOT_REALM}/{COPILOT_BINDING}"
            ),
        }),
        "the turn names the binding that needs a new sign-in: {answer}"
    );
    assert_names_no_credential("a live turn on a refused sign-in", &answer);
}

/// What the refusing token endpoint of the next row says beside its code.
const REFRESH_REFUSAL_WORDS: &str = "the endpoint's own words about the refused grant";

/// The script of an account whose sign-in refresh is refused: one token and
/// its listing for the build, then the answer to the sign-in's own refresh
/// grant, a refusal with the OAuth code `code` and the status
/// `refusal_status`.
fn an_account_whose_refresh_is_refused(code: &str, refusal_status: u16) -> Vec<(u16, Value)> {
    vec![
        (
            200,
            json!({
                "token": MINTED_TOKENS[0],
                "expires_at": chrono::Utc::now().timestamp() + 3600,
                "refresh_in": 1800,
                "endpoints": {"api": "https://127.0.0.1:9"}
            }),
        ),
        (
            200,
            json!({
                "data": [{
                    "id": COPILOT_MODEL,
                    "policy": {"state": "enabled"},
                    "supported_endpoints": ["/responses"],
                    "capabilities": {"supports": {"reasoning_effort": ["low", "medium", "high"]}}
                }]
            }),
        ),
        (
            refusal_status,
            json!({
                "error": code,
                "error_description": REFRESH_REFUSAL_WORDS,
            }),
        ),
    ]
}

/// At the door, the refusal arrives inside the turn: a live session on the
/// account, a sign-in that is due for its own refresh, and a refresh grant
/// the endpoint refuses. That same `meerkat_resume` answers the typed turn
/// error whose reason names the binding to sign in to. The answer holds
/// none of the endpoint's words and names no credential. It is so for a
/// refusal the endpoint answers with an error status and for one it answers
/// with a success status: the second case also pins that the scripted
/// answer to the grant is read as the request reads it.
#[tokio::test]
async fn copilot_door_a_turn_whose_refresh_is_refused_names_the_binding_in_that_turn() {
    a_turn_whose_refresh_is_refused_names_the_binding("invalid_grant").await;
}

/// The same holds for the token endpoint's refusal of the refresh token
/// itself (`bad_refresh_token`), under either status: the turn that met it
/// names the binding to sign in to.
#[tokio::test]
async fn copilot_door_a_turn_whose_refresh_token_is_refused_names_the_binding_in_that_turn() {
    a_turn_whose_refresh_is_refused_names_the_binding("bad_refresh_token").await;
}

/// A live session's turn whose sign-in refresh the endpoint refuses with the
/// OAuth code `code`, once under an error status and once under a success
/// status.
async fn a_turn_whose_refresh_is_refused_names_the_binding(code: &'static str) {
    for (status, refusal_status) in [("an error status", 400), ("a success status", 200)] {
        let case = format!("{code} under {status}");
        let door =
            CopilotDoor::open_scripted(an_account_whose_refresh_is_refused(code, refusal_status))
                .await;
        let session_id = door.live_session(None).await;
        door.sign_in_due_for_refresh().await;

        let answer = refused_call(
            &door.state,
            "meerkat_resume",
            json!({"session_id": session_id.to_string(), "prompt": "a turn"}),
        )
        .await;
        println!("MCP DOOR [live turn, refresh refused in the turn with {case}] {answer}");
        assert_eq!(
            (door.requests)(),
            3,
            "{case}, control: the turn asked for the sign-in's refresh once, and for nothing \
             else"
        );
        assert_eq!(
            door.phase(),
            Some(meerkat_core::handles::AuthLeasePhase::ReauthRequired),
            "{case}: the refused refresh leaves the lease requiring a new sign-in"
        );
        assert_eq!(
            answer["code"], -32603,
            "{case}: the code such a failed turn always had here: {answer}"
        );
        assert!(
            answer["message"]
                .as_str()
                .is_some_and(|message| message.starts_with("Agent error: ")),
            "{case}: the text such a failed turn always had here: {answer}"
        );
        assert_eq!(
            answer["data"]["error"]["kind"], "llm_failure",
            "{case}: the turn error is the answer's data: {answer}"
        );
        assert_eq!(
            answer["data"]["error"]["reason"],
            json!({
                "reason_type": "auth_reauth_required",
                "binding_key": format!("{COPILOT_REALM}/{COPILOT_BINDING}"),
                "message": format!(
                    "provider authentication failed: provider=openai \
                     kind=user_reauth_required binding={COPILOT_REALM}/{COPILOT_BINDING}"
                ),
            }),
            "{case}: the turn that met the refusal names the binding itself: {answer}"
        );
        assert!(
            !answer.to_string().contains(REFRESH_REFUSAL_WORDS),
            "{case}: the endpoint's words do not reach the answer: {answer}"
        );
        assert_names_no_credential("a live turn whose refresh is refused", &answer);
    }
}

// ---------------------------------------------------------------------------
// A model the account does not serve
// ---------------------------------------------------------------------------

/// The one model the account of the next row lists. The door's model
/// ([`COPILOT_MODEL`]) is a catalog model its list does not hold.
const COPILOT_OTHER_MODEL: &str = "gpt-5.5";

/// The script of an account whose list holds another model only: one
/// token and its listing.
fn an_account_that_lists_another_model() -> Vec<(u16, Value)> {
    vec![
        (
            200,
            json!({
                "token": MINTED_TOKENS[0],
                "expires_at": chrono::Utc::now().timestamp() + 3600,
                "refresh_in": 1800,
                "endpoints": {"api": "https://127.0.0.1:9"}
            }),
        ),
        (
            200,
            json!({
                "data": [{
                    "id": COPILOT_OTHER_MODEL,
                    "policy": {"state": "enabled"},
                    "supported_endpoints": ["/responses"],
                    "capabilities": {"supports": {"reasoning_effort": ["low", "medium", "high"]}}
                }]
            }),
        ),
    ]
}

/// A `meerkat_run` that names a catalog model the account's list does not
/// hold is the caller's choice of model: the tool error has the invalid
/// params code (-32602), and its `data` is the typed refusal whole
/// (`kind: "account_model_refused"`, not retryable, the reason
/// `not_offered`, the model, the route's provider and binding, and the ids
/// the account offers as the list states them). A host reads it from typed
/// members, never from the text.
///
/// The session is not built: the account was asked for one token and one
/// listing and nothing else. The answer names no credential material.
#[tokio::test]
async fn copilot_door_a_run_for_a_model_the_account_does_not_serve_is_the_callers_input() {
    let door = CopilotDoor::open_scripted(an_account_that_lists_another_model()).await;
    let document = refused_call(
        &door.state,
        "meerkat_run",
        json!({
            "prompt": "Reply briefly.",
            "model": COPILOT_MODEL,
            "provider": "openai",
            "auth_binding": {"realm": COPILOT_REALM, "binding": COPILOT_BINDING},
            "enable_builtins": false
        }),
    )
    .await;
    println!("MCP DOOR [run, a model the account does not serve] {document}");
    assert_eq!(document["code"], -32602, "{document}");
    assert_eq!(
        document["data"],
        json!({
            "kind": "account_model_refused",
            "retryable": false,
            "account_model_refusal": {
                "reason": "not_offered",
                "provider": "openai",
                "model": COPILOT_MODEL,
                "available": [COPILOT_OTHER_MODEL],
                "realm_id": COPILOT_REALM,
                "binding_id": COPILOT_BINDING
            },
            "agent_build_failure_cause": "LlmIdentityUnresolvable"
        }),
        "{document}"
    );
    assert_eq!(
        (door.requests)(),
        2,
        "one mint and its listing: nothing was built and nothing else was asked"
    );
    assert_names_no_credential("run, a model the account does not serve", &document);
}

// ---------------------------------------------------------------------------
// A client that is handed in
// ---------------------------------------------------------------------------

/// What the account's client answers when it is asked about a level it
/// cannot check ([`LlmClient::on_reasoning_effort_unavailable`]). The one
/// place these rows build that answer.
fn account_answer(needs_a_new_sign_in: bool) -> meerkat_core::ReasoningEffortUnavailable {
    let mut held = meerkat_core::ReasoningEffortUnavailable::default();
    if needs_a_new_sign_in {
        held.cause = Some(meerkat_core::ReasoningEffortCause::NewSignInRequired);
    }
    held
}

/// A client on a Copilot account route. While its list is loaded the
/// account states the model's levels; once it is lost the list is not
/// loaded, and the client answers the cause hook with `held`. It counts how
/// often it is asked and how many requests it serves.
struct AccountClient {
    list_loaded: AtomicBool,
    held: meerkat_core::ReasoningEffortUnavailable,
    asks: AtomicUsize,
    requests: AtomicUsize,
    inner: TestClient,
}

impl AccountClient {
    fn new(list_loaded: bool, held: meerkat_core::ReasoningEffortUnavailable) -> Arc<Self> {
        Arc::new(Self {
            list_loaded: AtomicBool::new(list_loaded),
            held,
            asks: AtomicUsize::new(0),
            requests: AtomicUsize::new(0),
            inner: TestClient::for_provider(Provider::Anthropic),
        })
    }
}

#[async_trait]
impl LlmClient for AccountClient {
    fn reasoning_route(&self) -> Option<meerkat_core::ReasoningRouteObservation> {
        Some(meerkat_core::ReasoningRouteObservation {
            backend: meerkat_core::ReasoningBackend::Anthropic(
                meerkat_core::provider_matrix::AnthropicBackendKind::Copilot,
            ),
            api: meerkat_core::ModelApi::Messages,
            account: if self.list_loaded.load(Ordering::SeqCst) {
                meerkat_core::AccountLevelStatement::Stated(vec![
                    EffortLevel::Low,
                    EffortLevel::Medium,
                    EffortLevel::High,
                ])
            } else {
                meerkat_core::AccountLevelStatement::ListUnavailable
            },
            operator_levels: None,
        })
    }

    fn on_reasoning_effort_unavailable(&self) -> meerkat_core::ReasoningEffortUnavailable {
        self.asks.fetch_add(1, Ordering::SeqCst);
        self.held.clone()
    }

    fn project_replay_messages(
        &self,
        messages: &[meerkat_core::Message],
    ) -> Result<Vec<meerkat_core::Message>, LlmError> {
        Ok(messages.to_vec())
    }

    fn stream<'a>(&'a self, request: &'a LlmRequest) -> LlmStream<'a> {
        self.requests.fetch_add(1, Ordering::SeqCst);
        self.inner.stream(request)
    }

    fn provider(&self) -> Provider {
        Provider::Anthropic
    }

    async fn health_check(&self) -> Result<(), LlmError> {
        Ok(())
    }
}

const ACCOUNT_CLIENT_MODEL: &str = "claude-opus-4-8";

async fn state_on(client: Arc<AccountClient>) -> MeerkatMcpState {
    MeerkatMcpState::new_with_store_options_and_llm(
        Arc::new(meerkat::MemoryStore::new()),
        Arc::new(meerkat_runtime::InMemoryRuntimeStore::new()),
        None,
        Some(client),
    )
    .await
}

fn run_at_high_on_the_account_client() -> Value {
    json!({
        "prompt": "Reply briefly.",
        "model": ACCOUNT_CLIENT_MODEL,
        "reasoning_effort": "high",
        "enable_builtins": false
    })
}

/// A plain `meerkat_resume` of a live session that holds a level, on an
/// account whose list was lost after the session was built: the turn is
/// refused before a provider request, with what the session's client
/// answers when it is asked. A client that names the new sign-in gives the
/// cause, `retryable: false` and the words that say to sign in again; a
/// client that names nothing gives the released data exactly.
#[tokio::test]
async fn a_resume_refused_at_a_held_level_answers_the_clients_cause() {
    for needs_a_new_sign_in in [true, false] {
        let scene = if needs_a_new_sign_in {
            "the client names the new sign-in"
        } else {
            "the client names no cause"
        };
        let client = AccountClient::new(true, account_answer(needs_a_new_sign_in));
        let state = state_on(Arc::clone(&client)).await;
        let created = unwrap_payload(
            Box::pin(handle_tools_call(
                &state,
                "meerkat_run",
                &run_at_high_on_the_account_client(),
            ))
            .await
            .unwrap_or_else(|error| {
                panic!("{scene}: a run at a level the list states is served: {error:?}")
            }),
        );
        let session_id = created["session_id"]
            .as_str()
            .expect("the run names its session")
            .to_string();
        assert_eq!(
            (
                client.requests.load(Ordering::SeqCst),
                client.asks.load(Ordering::SeqCst)
            ),
            (1, 0),
            "{scene}: the first turn ran, and nothing was refused"
        );

        client.list_loaded.store(false, Ordering::SeqCst);
        let document = refused_call(
            &state,
            "meerkat_resume",
            json!({"session_id": session_id, "prompt": "a turn"}),
        )
        .await;
        println!("MCP DOOR [handed-in client, resume, {scene}] {document}");
        if needs_a_new_sign_in {
            assert_refused_for_a_new_sign_in(scene, &document);
        } else {
            assert_refused_without_a_cause(scene, &document);
            // The released answer, whole: the data a 0.9.19 caller reads.
            assert_eq!(
                document["data"],
                json!({
                    "kind": "reasoning_effort_refused",
                    "retryable": true,
                    "reasoning_effort_refusal": {
                        "requested": "high",
                        "provider": "anthropic",
                        "model": ACCOUNT_CLIENT_MODEL,
                        "route": {"backend": "copilot", "api": "messages"},
                        "reason": "supported_levels_unavailable",
                        "supported": null,
                        "facts": null,
                    },
                }),
                "{scene}"
            );
        }
        // The witness: the cause is the answer of the session's client,
        // asked for this refusal, and no request was sent for the turn.
        assert!(
            client.asks.load(Ordering::SeqCst) >= 1,
            "{scene}: the session's client was asked"
        );
        assert_eq!(
            client.requests.load(Ordering::SeqCst),
            1,
            "{scene}: no provider request for a refused level"
        );
    }
}

/// A `meerkat_run` at a level on an account whose list is not loaded is
/// refused by the session's build with what the client answers when it is
/// asked, and names no created session.
#[tokio::test]
async fn a_run_refused_for_its_level_answers_the_clients_cause() {
    for needs_a_new_sign_in in [true, false] {
        let scene = if needs_a_new_sign_in {
            "the client names the new sign-in"
        } else {
            "the client names no cause"
        };
        let client = AccountClient::new(false, account_answer(needs_a_new_sign_in));
        let state = state_on(Arc::clone(&client)).await;
        let document =
            refused_call(&state, "meerkat_run", run_at_high_on_the_account_client()).await;
        println!("MCP DOOR [handed-in client, run, {scene}] {document}");
        if needs_a_new_sign_in {
            assert_refused_for_a_new_sign_in(scene, &document);
        } else {
            assert_refused_without_a_cause(scene, &document);
        }
        assert_eq!(
            (
                document["data"].get("session_id"),
                document["data"].get("session_created")
            ),
            (None, None),
            "{scene}: the build refused the level before a session was created: {document}"
        );
        assert!(
            client.asks.load(Ordering::SeqCst) >= 1,
            "{scene}: the build's client was asked"
        );
        assert_eq!(
            client.requests.load(Ordering::SeqCst),
            0,
            "{scene}: no provider request for a refused level"
        );
    }
}
