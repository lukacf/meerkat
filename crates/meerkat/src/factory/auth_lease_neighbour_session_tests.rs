//! A neighbour session's turn after another session of the same sign-in moved
//! to another credential.
//!
//! One host (one runtime-backed session service over one runtime machine)
//! serves two sessions of one ChatGPT sign-in: the real OpenAI runtime over a
//! configured ChatGPT-backend binding whose OAuth record sits in a managed
//! store, answered by a loopback Responses server. Session A then leaves that
//! credential for an Anthropic API-key binding, answered by a loopback
//! Messages server: by a model fallback after a rate limit with nothing
//! streamed, or by a live model switch. Nobody signed out and the stored
//! record is unchanged, so the neighbour session B is owed its next turn on
//! the sign-in, and a new session of the sign-in is owed its start.
//!
//! The same holds for an API-key credential: a session that runs on it as
//! its fallback, or has it as its fallback, keeps it when another session
//! leaves it. A sign-out or a removal still withdraws a credential from
//! every session, and a session leaves a credential without waiting for its
//! lifecycle.
//!
//! Each row records what the host returned under an `LN-RECORD` prefix.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex as StdMutex};

use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::response::IntoResponse;
use meerkat_core::auth::{PersistedAuthMode, PersistedTokens, TokenKey, TokenStore};
use meerkat_core::config::{ModelFallbackConfig, ModelFallbackTarget};
use meerkat_core::event::{AgentErrorClass, AgentErrorReason, AgentErrorReport};
use meerkat_core::handles::{GeneratedAuthLeaseHandle, LeaseKey};
use meerkat_core::lifecycle::run_primitive::TurnMetadataOverride;
use meerkat_core::service::{
    CreateSessionRequest, DeferredPromptPolicy, InitialTurnPolicy, SessionBuildOptions,
};
use meerkat_core::{
    AgentEvent, AuthBindingRef, AuthCredentialIdentity, BindingId, Config, ProfileId, Provider,
    RealmConfigSection, RealmId, Session, SessionId, TurnTerminalCauseKind, TurnTerminalOutcome,
};
use meerkat_providers::auth_store::{
    EphemeralTokenStore, FileTokenStore, InMemoryCoordinator, ProviderAuthPersistence,
};
use meerkat_runtime::completion::CompletionOutcome;
use meerkat_runtime::{
    Input, MeerkatMachine, PromptInput, SessionLlmReconfigureRequest, SessionServiceRuntimeExt,
};

use crate::{
    AgentFactory, FactoryAgentBuilder, PersistenceBundle, PersistentSessionService, SessionStore,
};

/// The model both sessions start on, served by the sign-in.
const LOGIN_MODEL: &str = "gpt-5.4";
/// The model session A leaves for, served by the API-key binding.
const BACKUP_MODEL: &str = "claude-sonnet-4-5";
const LOGIN_BINDING: &str = "chatgpt_login";
/// A second auth profile of the sign-in's method: a session's binding may
/// name it in place of the binding's own profile.
const LOGIN_PROFILE_OVERRIDE: &str = "chatgpt_login_other_profile";
const BACKUP_BINDING: &str = "default_anthropic";
/// A second API-key binding of the backup's provider: another credential
/// than [`BACKUP_BINDING`], for a session that leaves that one.
const SECOND_BINDING: &str = "anthropic_second";
const PROVIDER_ACCOUNT: &str = "chatgpt-provider-account";
const FIRST_SIGN_IN: &str = "sign-in-access-one";
const SECOND_SIGN_IN: &str = "sign-in-access-two";
const LOGIN_ANSWER: &str = "answered on the sign-in";
const BACKUP_ANSWER: &str = "answered on the backup";
/// A request whose text holds this is answered 429 by the sign-in's server.
const RATE_LIMITED_PROMPT: &str = "this request meets the rate limit";
/// A request whose text holds this is answered 401 by the API-key binding's
/// server: the provider refuses the key.
const REFUSED_KEY_PROMPT: &str = "this request meets a refused key";
/// What the API-key binding's server says when it refuses the key. A turn
/// error may repeat it as its detail, and nowhere else.
const REFUSED_KEY_WORDS: &str = "the provider's own words about the refused key";
/// A request whose text holds this is answered 429 by the API-key binding's
/// server: the rate limit that makes a session on that binding fall back.
/// The sign-in's server answers such a request (it holds no
/// [`RATE_LIMITED_PROMPT`]).
const BACKUP_RATE_LIMITED_PROMPT: &str = "this request meets the API key's rate limit";

/// One request as the sign-in's loopback server received it.
#[derive(Debug, Clone, PartialEq, Eq)]
struct LoginCall {
    authorization: String,
    model: String,
    rate_limited: bool,
}

#[derive(Default)]
struct Wire {
    login: StdMutex<Vec<LoginCall>>,
    backup: StdMutex<Vec<String>>,
    /// Run by the API-key binding's server when it refuses a key, before it
    /// answers: what the host records while that request is under way.
    on_refused_key: StdMutex<Option<Box<dyn Fn() + Send + Sync>>>,
}

impl Wire {
    fn login_calls(&self) -> Vec<LoginCall> {
        self.login
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    fn backup_calls(&self) -> usize {
        self.backup
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .len()
    }

    /// The requests a session that took one turn on the sign-in and then
    /// left it, and its neighbour's one turn, put on the wire.
    fn assert_after_a_left(&self, departure: Departure) {
        let calls = self.login_calls();
        let rate_limited = calls.iter().filter(|call| call.rate_limited).count();
        assert_eq!(
            (calls.len(), rate_limited, self.backup_calls()),
            match departure {
                Departure::Fallback => (3, 1, 1),
                Departure::LiveSwitch => (2, 0, 1),
            },
            "control: the requests each server received: {calls:?}"
        );
        assert!(
            calls
                .iter()
                .all(|call| call.authorization == format!("Bearer {FIRST_SIGN_IN}")),
            "control: every sign-in request carried the sign-in's token: {calls:?}"
        );
    }
}

/// The ChatGPT backend's Responses route: a 429 with nothing streamed for a
/// request that holds [`RATE_LIMITED_PROMPT`], a completed answer otherwise.
async fn login_responses(
    State(wire): State<Arc<Wire>>,
    headers: HeaderMap,
    axum::Json(body): axum::Json<serde_json::Value>,
) -> axum::response::Response {
    let rate_limited = body.to_string().contains(RATE_LIMITED_PROMPT);
    wire.login
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .push(LoginCall {
            authorization: headers
                .get("authorization")
                .and_then(|value| value.to_str().ok())
                .unwrap_or_default()
                .to_string(),
            model: body["model"].as_str().unwrap_or_default().to_string(),
            rate_limited,
        });
    if rate_limited {
        // The server's wait is stated: without it the retry policy waits its
        // 30 second floor before the fallback takes the retry.
        return (
            StatusCode::TOO_MANY_REQUESTS,
            [("retry-after", "1")],
            axum::Json(serde_json::json!({
                "error": {
                    "message": "Rate limit reached for requests",
                    "type": "requests",
                    "code": "rate_limit_exceeded",
                },
            })),
        )
            .into_response();
    }
    let event = serde_json::json!({
        "type": "response.completed",
        "response": {
            "status": "completed",
            "output": [{
                "type": "message",
                "role": "assistant",
                "content": [{"type": "output_text", "text": LOGIN_ANSWER}],
            }],
            "usage": {"input_tokens": 1, "output_tokens": 1},
        },
    });
    (
        StatusCode::OK,
        [("content-type", "text/event-stream")],
        format!("data: {event}\n\ndata: [DONE]\n\n"),
    )
        .into_response()
}

/// The Anthropic Messages route of the API-key binding: a 429 with nothing
/// streamed for a request that holds [`BACKUP_RATE_LIMITED_PROMPT`], a 401
/// for one that holds [`REFUSED_KEY_PROMPT`], a completed answer otherwise.
async fn backup_messages(
    State(wire): State<Arc<Wire>>,
    axum::Json(body): axum::Json<serde_json::Value>,
) -> axum::response::Response {
    wire.backup
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .push(body["model"].as_str().unwrap_or_default().to_string());
    if body.to_string().contains(BACKUP_RATE_LIMITED_PROMPT) {
        // The server's wait is stated, as on the sign-in's server.
        return (
            StatusCode::TOO_MANY_REQUESTS,
            [("retry-after", "1")],
            axum::Json(serde_json::json!({
                "type": "error",
                "error": {"type": "rate_limit_error", "message": "Rate limit reached"},
            })),
        )
            .into_response();
    }
    if body.to_string().contains(REFUSED_KEY_PROMPT) {
        if let Some(refused) = wire
            .on_refused_key
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .as_ref()
        {
            refused();
        }
        return (
            StatusCode::UNAUTHORIZED,
            axum::Json(serde_json::json!({
                "type": "error",
                "error": {"type": "authentication_error", "message": REFUSED_KEY_WORDS},
            })),
        )
            .into_response();
    }
    let text_delta = serde_json::json!({
        "type": "content_block_delta",
        "delta": {"type": "text_delta", "text": BACKUP_ANSWER},
    });
    let payload = [
        r#"data: {"type":"message_start","message":{"usage":{"input_tokens":1,"output_tokens":0}}}"#
            .to_string(),
        r#"data: {"type":"content_block_start","content_block":{"type":"text","text":""}}"#
            .to_string(),
        format!("data: {text_delta}"),
        r#"data: {"type":"content_block_stop"}"#.to_string(),
        r#"data: {"type":"message_delta","usage":{"output_tokens":1},"delta":{"stop_reason":"end_turn"}}"#
            .to_string(),
        r#"data: {"type":"message_stop"}"#.to_string(),
        String::new(),
    ]
    .join("\n");
    (
        StatusCode::OK,
        [("content-type", "text/event-stream")],
        payload,
    )
        .into_response()
}

/// The two loopback servers and what they received.
struct Servers {
    wire: Arc<Wire>,
    login_base: String,
    backup_base: String,
    tasks: Vec<tokio::task::JoinHandle<()>>,
}

impl Servers {
    async fn start() -> Self {
        let wire = Arc::new(Wire::default());
        let login_listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind the sign-in's loopback server");
        let login_base = format!(
            "http://{}",
            login_listener.local_addr().expect("loopback address")
        );
        let backup_listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind the backup's loopback server");
        let backup_base = format!(
            "http://{}",
            backup_listener.local_addr().expect("loopback address")
        );
        let login_app = axum::Router::new()
            .route("/responses", axum::routing::post(login_responses))
            .with_state(Arc::clone(&wire));
        let backup_app = axum::Router::new()
            .route("/v1/messages", axum::routing::post(backup_messages))
            .with_state(Arc::clone(&wire));
        let tasks = vec![
            tokio::spawn(async move {
                let _ = axum::serve(login_listener, login_app).await;
            }),
            tokio::spawn(async move {
                let _ = axum::serve(backup_listener, backup_app).await;
            }),
        ];
        Self {
            wire,
            login_base,
            backup_base,
            tasks,
        }
    }
}

impl Drop for Servers {
    fn drop(&mut self) {
        for task in &self.tasks {
            task.abort();
        }
    }
}

fn binding(realm: &str, binding: &str) -> AuthBindingRef {
    AuthBindingRef {
        realm: RealmId::parse(realm).expect("valid test realm"),
        binding: BindingId::parse(binding).expect("valid test binding"),
        profile: None,
        origin: meerkat_core::BindingOrigin::Configured,
    }
}

/// The host's config: the sign-in's ChatGPT-backend binding (a credential
/// account in the managed store) and two Anthropic API-key bindings, each on
/// its loopback server. The host configures no model fallback; a session
/// states its own.
fn host_config(realm: &str, account: &str, login_base: &str, backup_base: &str) -> Config {
    let mut section = RealmConfigSection::from_inline_api_keys(&[("anthropic", "test-backup-key")]);
    section
        .backend
        .get_mut(BACKUP_BINDING)
        .expect("the API-key backend is configured")
        .base_url = Some(backup_base.to_string());
    let second_backend = section.backend[BACKUP_BINDING].clone();
    let second_auth = section.auth[BACKUP_BINDING].clone();
    let mut second_binding = section.binding[BACKUP_BINDING].clone();
    second_binding.backend_profile = SECOND_BINDING.to_string();
    second_binding.auth_profile = SECOND_BINDING.to_string();
    second_binding.provider_default = false;
    section
        .backend
        .insert(SECOND_BINDING.to_string(), second_backend);
    section.auth.insert(SECOND_BINDING.to_string(), second_auth);
    section
        .binding
        .insert(SECOND_BINDING.to_string(), second_binding);
    section.backend.insert(
        LOGIN_BINDING.to_string(),
        meerkat_core::BackendProfileConfig {
            provider: Provider::OpenAI.as_str().to_string(),
            backend_kind: "chatgpt_backend".to_string(),
            base_url: Some(login_base.to_string()),
            options: serde_json::Value::Null,
            server: None,
        },
    );
    section.auth.insert(
        LOGIN_BINDING.to_string(),
        meerkat_core::AuthProfileConfig {
            provider: Provider::OpenAI.as_str().to_string(),
            auth_method: "managed_chatgpt_oauth".to_string(),
            source: meerkat_core::CredentialSourceSpec::ManagedStore,
            constraints: Default::default(),
            metadata_defaults: Default::default(),
        },
    );
    let login_auth = section.auth[LOGIN_BINDING].clone();
    section
        .auth
        .insert(LOGIN_PROFILE_OVERRIDE.to_string(), login_auth);
    section.binding.insert(
        LOGIN_BINDING.to_string(),
        meerkat_core::ProviderBindingConfig {
            backend_profile: LOGIN_BINDING.to_string(),
            auth_profile: LOGIN_BINDING.to_string(),
            credential_account: Some(
                meerkat_core::CredentialAccountId::parse(account).expect("valid account"),
            ),
            default_model: None,
            policy: Default::default(),
            provider_default: true,
        },
    );
    // An output budget both models serve: a fallback target that cannot
    // serve the session's budget is skipped (`OutputBudget`).
    let mut config = Config {
        max_tokens: Some(1024),
        ..Default::default()
    };
    config.realm.insert(realm.to_string(), section);
    config.retry.max_retries = 1;
    config.retry.initial_delay = std::time::Duration::ZERO;
    config.retry.max_delay = std::time::Duration::ZERO;
    config.retry.multiplier = 1.0;
    config
}

/// A session's own fallback: after one failed attempt, the Anthropic model on
/// the API-key binding, another credential than the sign-in.
fn fallback_to_the_backup(realm: &str) -> ModelFallbackConfig {
    let mut fallback = ModelFallbackConfig {
        enabled: Some(true),
        chain: vec![ModelFallbackTarget {
            model: BACKUP_MODEL.to_string(),
            provider: Some(Provider::Anthropic),
            auth_binding: Some(binding(realm, BACKUP_BINDING)),
        }],
        ..Default::default()
    };
    fallback.policy.cross_provider = true;
    fallback.policy.trigger_after_attempts = 1;
    fallback.policy.require_tool_parity = false;
    fallback
}

/// The reverse chain, for a session whose own binding is the API key: after
/// one failed attempt, the sign-in's model on the sign-in.
fn fallback_to_the_sign_in(realm: &str) -> ModelFallbackConfig {
    let mut fallback = fallback_to_the_backup(realm);
    fallback.chain = vec![ModelFallbackTarget {
        model: LOGIN_MODEL.to_string(),
        provider: Some(Provider::OpenAI),
        auth_binding: Some(binding(realm, LOGIN_BINDING)),
    }];
    fallback
}

/// What a turn returned to the host.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Turn {
    Answered(String),
    /// The runtime's outcome, as its debug form and as the JSON a surface
    /// serializes.
    Failed(String),
}

fn answered(text: &str) -> Turn {
    Turn::Answered(text.to_string())
}

/// The model and binding a session is created on.
#[derive(Debug, Clone, Copy)]
enum Route {
    /// [`LOGIN_MODEL`] on the sign-in.
    SignIn,
    /// [`BACKUP_MODEL`] on the first API-key binding.
    Backup,
}

impl Route {
    fn model(self) -> &'static str {
        match self {
            Self::SignIn => LOGIN_MODEL,
            Self::Backup => BACKUP_MODEL,
        }
    }

    fn provider(self) -> Provider {
        match self {
            Self::SignIn => Provider::OpenAI,
            Self::Backup => Provider::Anthropic,
        }
    }

    fn binding(self) -> &'static str {
        match self {
            Self::SignIn => LOGIN_BINDING,
            Self::Backup => BACKUP_BINDING,
        }
    }
}

/// One host: the runtime-backed service and its machine over one store
/// directory, and the credential store it resolves the sign-in from.
struct Host {
    service: Arc<PersistentSessionService<FactoryAgentBuilder>>,
    adapter: Arc<MeerkatMachine>,
    owner: GeneratedAuthLeaseHandle,
    store: Arc<dyn TokenStore>,
    persistence: ProviderAuthPersistence,
    /// The root of a credential store on disk; `None` for one in memory.
    credential_root: Option<PathBuf>,
    /// The sign-in's credential.
    credential: AuthCredentialIdentity,
    /// The first API-key binding's credential.
    backup_credential: AuthCredentialIdentity,
    realm: String,
}

impl Host {
    /// Build the host of the row `label` over `directory`: a realm and a
    /// credential account of its own, since a credential account names one
    /// process-wide login lifecycle.
    fn over(
        directory: &Path,
        label: &str,
        login_base: &str,
        backup_base: &str,
        store: Arc<dyn TokenStore>,
        credential_root: Option<PathBuf>,
    ) -> Self {
        Self::over_config(
            directory,
            label,
            login_base,
            backup_base,
            store,
            credential_root,
            true,
        )
    }

    /// [`Self::over`], with a sign-in whose auth profile allows a refresh or
    /// does not (`constraints.allow_refresh`).
    fn over_config(
        directory: &Path,
        label: &str,
        login_base: &str,
        backup_base: &str,
        store: Arc<dyn TokenStore>,
        credential_root: Option<PathBuf>,
        sign_in_may_refresh: bool,
    ) -> Self {
        let realm = format!("neighbour_{label}");
        let account = format!("neighbour_{label}_sign_in");
        let mut config = host_config(&realm, &account, login_base, backup_base);
        config
            .realm
            .get_mut(&realm)
            .expect("the row's realm is configured")
            .auth
            .get_mut(LOGIN_BINDING)
            .expect("the sign-in's auth profile is configured")
            .constraints
            .allow_refresh = sign_in_may_refresh;
        let credential = config.realm[&realm].binding[LOGIN_BINDING]
            .credential_identity(&binding(&realm, LOGIN_BINDING));
        let backup_credential = config.realm[&realm].binding[BACKUP_BINDING]
            .credential_identity(&binding(&realm, BACKUP_BINDING));
        let persistence =
            ProviderAuthPersistence::new(Arc::clone(&store), Arc::new(InMemoryCoordinator::new()));
        let factory = AgentFactory::new(directory.join("factory-sessions"))
            .with_provider_auth_persistence(persistence.clone())
            .builtins(false);
        let builder = FactoryAgentBuilder::new(factory, config);
        let session_store: Arc<dyn SessionStore> =
            Arc::new(meerkat_store::JsonlStore::new(directory.join("jsonl")));
        let runtime_persistence = PersistenceBundle::new(
            session_store,
            Arc::new(
                meerkat_runtime::store::SqliteRuntimeStore::new_whole_blob(
                    directory.join("runtime.sqlite3"),
                )
                .expect("open the runtime store"),
            ),
            Arc::new(meerkat_store::MemoryBlobStore::new()),
        )
        .expect("construct runtime authority");
        let (service, adapter) =
            crate::surface::build_runtime_backed_service_with_default_reconfigure_host(
                builder,
                8,
                runtime_persistence,
                directory.join("config_state.json"),
            )
            .expect("compose the runtime-backed service");
        let owner = adapter.generated_auth_lease_handle();
        Self {
            service,
            adapter,
            owner,
            store,
            persistence,
            credential_root,
            credential,
            backup_credential,
            realm,
        }
    }

    fn lease_key(&self) -> LeaseKey {
        LeaseKey::from_credential_identity(&self.credential)
    }

    /// A sign-in: an OAuth record published to the host's lifecycle and
    /// stored, as a login does.
    async fn sign_in(&self, access_token: &str) {
        self.sign_in_with(access_token, Some(format!("{access_token}-refresh")))
            .await;
    }

    /// A sign-in whose record holds `refresh_token`: `None` for a record no
    /// refresh can be made from.
    async fn sign_in_with(&self, access_token: &str, refresh_token: Option<String>) {
        let issued = chrono::Utc::now();
        let tokens = PersistedTokens {
            auth_mode: PersistedAuthMode::ChatgptOauth,
            primary_secret: Some(access_token.to_string()),
            refresh_token,
            id_token: None,
            expires_at: Some(issued + chrono::Duration::hours(1)),
            last_refresh: Some(issued),
            scopes: Vec::new(),
            account_id: Some(PROVIDER_ACCOUNT.to_string()),
            metadata: serde_json::Value::Null,
        };
        let transition = meerkat_core::publish_token_lifecycle_acquired_for_identity(
            &self.owner,
            &self.credential,
            &tokens,
        )
        .expect("the host admits the sign-in");
        let key = TokenKey::from_credential_identity(&self.credential);
        let marked = meerkat_core::mark_tokens_lifecycle_published_for_transition(
            &key,
            &tokens,
            &transition,
        )
        .expect("the record carries the lifecycle marker");
        let guard = match &self.credential_root {
            Some(root) => meerkat_core::AdmissionGuard::try_acquire(vec![
                meerkat_core::AdmissionFence::credentials(root, key.realm())
                    .expect("a credential fence"),
            ])
            .expect("the credential fence is free"),
            None => meerkat_core::AdmissionGuard::none(),
        };
        self.store
            .save(&guard, &key, &marked)
            .await
            .expect("store the sign-in");
    }

    /// The access token of the stored sign-in record.
    async fn stored_access_token(&self) -> Option<String> {
        self.store
            .load(&TokenKey::from_credential_identity(&self.credential))
            .await
            .expect("read the credential store")
            .and_then(|tokens| tokens.primary_secret)
    }

    async fn materialize(
        &self,
        session: Session,
        fresh: bool,
        route: Route,
        fallback: bool,
    ) -> Result<(), String> {
        let auth_binding = fresh.then(|| binding(&self.realm, route.binding()));
        self.materialize_on(session, auth_binding, route, fallback)
            .await
    }

    /// Materialize `session` on `route`: a fresh one on `auth_binding`, a
    /// resumed one (`None`) on what it persisted.
    async fn materialize_on(
        &self,
        session: Session,
        auth_binding: Option<AuthBindingRef>,
        route: Route,
        fallback: bool,
    ) -> Result<(), String> {
        let fresh = auth_binding.is_some();
        let request = CreateSessionRequest {
            injected_context: Vec::new(),
            model: route.model().to_string(),
            prompt: meerkat_core::ContentInput::Text(String::new()),
            // A resumed session keeps its persisted prompt, provider and
            // binding.
            system_prompt: if fresh {
                crate::SystemPromptOverride::Set("neighbour sessions of one sign-in".to_string())
            } else {
                crate::SystemPromptOverride::Inherit
            },
            max_tokens: None,
            event_tx: None,
            initial_turn: InitialTurnPolicy::Defer,
            deferred_prompt_policy: DeferredPromptPolicy::Discard,
            build: Some(SessionBuildOptions {
                model_fallback: fallback.then(|| match route {
                    Route::SignIn => fallback_to_the_backup(&self.realm),
                    Route::Backup => fallback_to_the_sign_in(&self.realm),
                }),
                provider: fresh.then_some(route.provider()),
                realm_id: Some(RealmId::parse(&self.realm).expect("valid test realm")),
                auth_binding,
                override_image_generation: meerkat_core::ToolCategoryOverride::Disable,
                ..Default::default()
            }),
            labels: None,
        };
        Box::pin(crate::surface::materialize_session(
            &self.service,
            &self.adapter,
            session,
            request,
            {
                let service = Arc::clone(&self.service);
                let adapter = Arc::clone(&self.adapter);
                move |session_id| {
                    crate::surface::default_persistent_executor(service, adapter, session_id)
                }
            },
        ))
        .await
        .map(|_| ())
        .map_err(|error| format!("{error} [{error:?}]"))
    }

    /// Create a session on the sign-in, with the fallback to the backup when
    /// `fallback`. A refusal is returned as the host would show it.
    async fn create_session(&self, fallback: bool) -> Result<SessionId, String> {
        self.create_session_on(Route::SignIn, fallback).await
    }

    /// Create a session on `route`, with its fallback when `fallback`: a
    /// session on the sign-in falls back to the backup, one on the API-key
    /// binding to the sign-in.
    async fn create_session_on(&self, route: Route, fallback: bool) -> Result<SessionId, String> {
        let session = Session::new();
        let session_id = session.id().clone();
        self.materialize(session, true, route, fallback)
            .await
            .map(|()| session_id)
    }

    /// Create a session on the sign-in whose binding names `profile` as the
    /// auth profile to use in place of the binding's own.
    async fn create_session_with_profile(&self, profile: &str) -> Result<SessionId, String> {
        let session = Session::new();
        let session_id = session.id().clone();
        let mut auth_binding = binding(&self.realm, LOGIN_BINDING);
        auth_binding.profile = Some(ProfileId::parse(profile).expect("valid test profile"));
        self.materialize_on(session, Some(auth_binding), Route::SignIn, false)
            .await
            .map(|()| session_id)
    }

    /// Attach the persisted session `session_id` again, as a host does for a
    /// session it finds in its store.
    async fn resume_session(&self, session_id: &SessionId) -> Result<(), String> {
        let session = self
            .service
            .load_authoritative_session(session_id)
            .await
            .expect("load the persisted session")
            .expect("the session stays durable");
        self.materialize(session, false, Route::SignIn, false).await
    }

    /// Switch `session` live to `model` of `provider` on the binding
    /// `binding_name`.
    async fn switch(
        &self,
        session: &SessionId,
        model: &str,
        provider: Provider,
        binding_name: &str,
    ) -> Result<(), String> {
        self.adapter
            .reconfigure_session_llm_identity(
                session,
                SessionLlmReconfigureRequest {
                    model: Some(model.to_string()),
                    provider: Some(provider.as_str().to_string()),
                    self_hosted_server_id: None,
                    provider_params: None,
                    auth_binding: Some(TurnMetadataOverride::Set(binding(
                        &self.realm,
                        binding_name,
                    ))),
                    reasoning_effort: None,
                },
            )
            .await
            .map(|_| ())
            .map_err(|error| format!("{error} [{error:?}]"))
    }

    /// Withdraw `credential` as a sign-out and an auth profile removal do:
    /// the one coordinated clear of its stored record and its lifecycle.
    async fn withdraw(&self, credential: &AuthCredentialIdentity) -> Result<(), String> {
        meerkat_core::clear_tokens_and_publish_lifecycle_released_coordinated_for_identity(
            self.persistence.clone(),
            self.owner.clone(),
            credential.clone(),
        )
        .await
        .map_err(|error| format!("{error} [{error:?}]"))
    }

    /// One turn of `session`, and what the host got back.
    async fn turn(&self, session: &SessionId, prompt: &str) -> Turn {
        match self.turn_outcome(session, prompt).await {
            Ok(CompletionOutcome::Completed(run)) => Turn::Answered(run.text.clone()),
            Ok(other) => Turn::Failed(format!(
                "{other:?} | as JSON: {}",
                serde_json::to_string(&other).expect("the outcome serializes")
            )),
            Err(refusal) => Turn::Failed(refusal),
        }
    }

    /// One turn of `session`, and the runtime's own outcome: what a Rust
    /// embedder reads. `Err` when the runtime did not accept the input.
    async fn turn_outcome(
        &self,
        session: &SessionId,
        prompt: &str,
    ) -> Result<CompletionOutcome, String> {
        let completion = match self
            .adapter
            .accept_input_with_completion(session, Input::Prompt(PromptInput::new(prompt, None)))
            .await
        {
            Ok((_, completion)) => completion.expect("a completion handle"),
            Err(error) => return Err(format!("not accepted: {error} [{error:?}]")),
        };
        Ok(
            tokio::time::timeout(std::time::Duration::from_mins(1), completion.wait())
                .await
                .expect("the turn settles in time")
                .expect("the completion resolves"),
        )
    }

    /// Collect the error report of every failed run of `session` from now on.
    async fn watch_run_failed(&self, session: &SessionId) -> Arc<StdMutex<Vec<AgentErrorReport>>> {
        use futures::StreamExt as _;

        let seen = Arc::new(StdMutex::new(Vec::new()));
        let mut events = self
            .service
            .subscribe_session_events(session)
            .await
            .expect("subscribe to the session's events");
        let sink = Arc::clone(&seen);
        tokio::spawn(async move {
            while let Some(event) = events.next().await {
                if let AgentEvent::RunFailed { error_report, .. } = event.payload {
                    sink.lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner)
                        .push(error_report);
                }
            }
        });
        seen
    }

    /// Collect the model fallback events of `session` from now on, each in
    /// its debug form.
    async fn watch_model_fallback(&self, session: &SessionId) -> Arc<StdMutex<Vec<String>>> {
        use futures::StreamExt as _;

        let seen = Arc::new(StdMutex::new(Vec::new()));
        let mut events = self
            .service
            .subscribe_session_events(session)
            .await
            .expect("subscribe to the session's events");
        let sink = Arc::clone(&seen);
        tokio::spawn(async move {
            while let Some(event) = events.next().await {
                let text = format!("{:?}", event.payload);
                if text.starts_with("ModelFallback") {
                    sink.lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner)
                        .push(text.chars().take(1200).collect());
                }
            }
        });
        seen
    }

    /// The live model and binding of `session`.
    async fn live_route(&self, session: &SessionId) -> (String, Option<AuthBindingRef>) {
        let identity = self
            .service
            .live_session_llm_identity(session)
            .await
            .expect("read the live identity");
        (identity.model, identity.auth_binding)
    }

    /// The host's status read of the sign-in: the call a status surface makes
    /// for a store-backed credential with no live lease. Returns what it
    /// answered, without the record.
    async fn status_read(&self) -> String {
        match meerkat_core::observe_marked_tokens_for_status_for_identity(
            self.store.as_ref(),
            &self.owner,
            &self.credential,
            PersistedAuthMode::ChatgptOauth,
            chrono::Utc::now(),
        )
        .await
        {
            Ok(meerkat_core::CredentialStatusRead::Answered(Some(_))) => {
                "answered with the stored record".to_string()
            }
            Ok(meerkat_core::CredentialStatusRead::Answered(None)) => {
                "answered with no record".to_string()
            }
            Ok(meerkat_core::CredentialStatusRead::OwnerBusy) => "owner busy".to_string(),
            Ok(_) => "unanswered".to_string(),
            Err(error) => format!("refused: {error}"),
        }
    }

    fn record_lease(&self, moment: &str) {
        let snapshot = self.owner.snapshot(&self.lease_key());
        eprintln!(
            "LN-RECORD: the sign-in's lease {moment}: phase={:?} credential_present={} generation={}",
            snapshot.phase, snapshot.credential_present, snapshot.generation
        );
    }

    fn record_backup_lease(&self, moment: &str) {
        let snapshot = self
            .owner
            .snapshot(&LeaseKey::from_credential_identity(&self.backup_credential));
        eprintln!(
            "LN-RECORD: the API-key binding's lease {moment}: phase={:?} credential_present={} generation={}",
            snapshot.phase, snapshot.credential_present, snapshot.generation
        );
    }

    /// A rate-limited turn of `session` (named `who` in the record), and the
    /// model fallback events it emitted.
    async fn rate_limited_turn(&self, session: &SessionId, who: &str) -> (Turn, Vec<String>) {
        self.rate_limited_turn_with(session, who, RATE_LIMITED_PROMPT)
            .await
    }

    /// A turn of `session` whose `prompt` meets the rate limit of the
    /// session's route, and the model fallback events it emitted.
    async fn rate_limited_turn_with(
        &self,
        session: &SessionId,
        who: &str,
        prompt: &str,
    ) -> (Turn, Vec<String>) {
        let watched = self.watch_model_fallback(session).await;
        let turn = self.turn(session, prompt).await;
        // The session's events reach the watcher on a task of its own: wait
        // for the fallback's decision (a skip or a commit), not for a fixed
        // time. A turn that decided no fallback ends the wait at its bound.
        let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(5);
        let events = loop {
            let events = watched
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .clone();
            let decided = events.iter().any(|event| {
                event.starts_with("ModelFallbackSkipped")
                    || event.starts_with("ModelFallbackCommitted")
            });
            if decided || tokio::time::Instant::now() >= deadline {
                break events;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        };
        for event in &events {
            eprintln!("LN-RECORD: {who}'s model fallback event: {event}");
        }
        (turn, events)
    }
}

/// How session A leaves the sign-in's credential.
#[derive(Debug, Clone, Copy)]
enum Departure {
    /// A rate limit with nothing streamed, then its fallback.
    Fallback,
    /// A live model switch onto the API-key binding.
    LiveSwitch,
}

/// Sign in, start sessions A and B on the sign-in, let each take a first
/// turn, then let A leave for the backup credential and answer there.
/// Returns B. Every step is a control the rows require, whatever the host
/// does afterwards.
async fn a_leaves_the_sign_in(host: &Host, departure: Departure) -> SessionId {
    host.sign_in(FIRST_SIGN_IN).await;
    let a = host
        .create_session(true)
        .await
        .expect("session A starts on the sign-in");
    let b = host
        .create_session(false)
        .await
        .expect("session B starts on the sign-in");

    assert_eq!(
        host.turn(&a, "A's first turn").await,
        answered(LOGIN_ANSWER),
        "control: A answers on the sign-in"
    );
    assert_eq!(
        host.turn(&b, "B's first turn").await,
        answered(LOGIN_ANSWER),
        "control: B answers on the sign-in"
    );
    host.record_lease("before A leaves");

    match departure {
        Departure::Fallback => {
            let (turn, events) = host.rate_limited_turn(&a, "A").await;
            assert_eq!(
                turn,
                answered(BACKUP_ANSWER),
                "control: A's rate-limited turn is answered by its fallback; \
                 its model fallback events: {events:?}"
            );
        }
        Departure::LiveSwitch => {
            host.switch(&a, BACKUP_MODEL, Provider::Anthropic, BACKUP_BINDING)
                .await
                .expect("control: A switches to the backup model and binding");
            assert_eq!(
                host.turn(&a, "A's first turn after the switch").await,
                answered(BACKUP_ANSWER),
                "control: A answers on the backup after the switch"
            );
        }
    }
    assert_eq!(
        host.live_route(&a).await,
        (
            BACKUP_MODEL.to_string(),
            Some(binding(&host.realm, BACKUP_BINDING))
        ),
        "control: A is on the backup credential"
    );
    assert_eq!(
        host.live_route(&b).await,
        (
            LOGIN_MODEL.to_string(),
            Some(binding(&host.realm, LOGIN_BINDING))
        ),
        "control: B is still routed to the sign-in"
    );
    assert_eq!(
        host.stored_access_token().await.as_deref(),
        Some(FIRST_SIGN_IN),
        "control: the stored sign-in is unchanged"
    );
    host.record_lease(&format!("after A left ({departure:?})"));
    b
}

/// One host process's stage: its loopback servers, its store directory and
/// its credential store in memory.
struct Stage {
    servers: Servers,
    temp: tempfile::TempDir,
    store: Arc<dyn TokenStore>,
    label: &'static str,
}

impl Stage {
    async fn new(label: &'static str) -> Self {
        Self {
            servers: Servers::start().await,
            temp: tempfile::tempdir().expect("tempdir"),
            store: Arc::new(EphemeralTokenStore::new()),
            label,
        }
    }

    /// A host over the stage's store directory and credential store.
    fn host(&self) -> Host {
        Host::over(
            self.temp.path(),
            self.label,
            &self.servers.login_base,
            &self.servers.backup_base,
            Arc::clone(&self.store),
            None,
        )
    }

    /// The stage's host, with a sign-in that may not refresh: its auth
    /// profile states `allow_refresh = false`.
    fn host_whose_sign_in_may_not_refresh(&self) -> Host {
        Host::over_config(
            self.temp.path(),
            self.label,
            &self.servers.login_base,
            &self.servers.backup_base,
            Arc::clone(&self.store),
            None,
            false,
        )
    }

    fn login_requests(&self) -> usize {
        self.servers.wire.login_calls().len()
    }
}

/// The stage, its host and session B after A left the sign-in.
async fn neighbours_after_a_left(
    label: &'static str,
    departure: Departure,
) -> (Stage, Host, SessionId) {
    let stage = Stage::new(label).await;
    let host = stage.host();
    let b = a_leaves_the_sign_in(&host, departure).await;
    stage.servers.wire.assert_after_a_left(departure);
    (stage, host, b)
}

/// ROW 1. Session A falls back to a model on another credential after a rate
/// limit. Session B, on the same sign-in in the same host, takes its next
/// turn.
#[tokio::test]
async fn a_neighbour_sessions_turn_succeeds_after_another_sessions_cross_credential_fallback() {
    let (stage, host, b) = neighbours_after_a_left("fallback", Departure::Fallback).await;
    let sent_before = stage.login_requests();

    let turn = host.turn(&b, "B's second turn").await;
    eprintln!("LN-RECORD: B's turn after A's fallback returned: {turn:?}");
    eprintln!(
        "LN-RECORD: requests B's turn sent to the sign-in's server: {}",
        stage.login_requests() - sent_before
    );
    host.record_lease("after B's turn");
    assert_eq!(
        turn,
        answered(LOGIN_ANSWER),
        "B's sign-in was not withdrawn and its stored record is unchanged"
    );
}

/// ROW 2. After A's fallback, B takes three more turns and nothing else
/// happens in between: no sign-in, no restart.
#[tokio::test]
async fn a_neighbour_sessions_later_turns_succeed_without_a_new_sign_in() {
    let (_stage, host, b) = neighbours_after_a_left("later_turns", Departure::Fallback).await;

    let mut turns = Vec::new();
    for prompt in ["B's second turn", "B's third turn", "B's fourth turn"] {
        let turn = host.turn(&b, prompt).await;
        eprintln!("LN-RECORD: {prompt} with nothing done in between returned: {turn:?}");
        turns.push(turn);
    }
    host.record_lease("after B's three turns");
    assert_eq!(
        turns,
        vec![answered(LOGIN_ANSWER); 3],
        "each of B's turns is owed an answer on the unchanged sign-in"
    );
}

/// ROW 2, second half. After A's fallback and one more turn of B, the user
/// signs in again (a later record is published and stored); B then takes a
/// turn.
#[tokio::test]
async fn a_neighbour_sessions_turn_succeeds_after_a_new_sign_in() {
    let (stage, host, b) = neighbours_after_a_left("new_sign_in", Departure::Fallback).await;

    let before = host.turn(&b, "B's second turn").await;
    eprintln!("LN-RECORD: B's turn before the new sign-in returned: {before:?}");
    // A later publication than the first sign-in's, to the millisecond.
    tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    host.sign_in(SECOND_SIGN_IN).await;
    host.record_lease("after the new sign-in");

    let after = host.turn(&b, "B's turn after the new sign-in").await;
    eprintln!("LN-RECORD: B's turn after the new sign-in returned: {after:?}");
    let last = stage.servers.wire.login_calls().last().cloned();
    eprintln!("LN-RECORD: the last request the sign-in's server received: {last:?}");
    assert_eq!(after, answered(LOGIN_ANSWER));
    assert_eq!(
        last.map(|call| call.authorization),
        Some(format!("Bearer {SECOND_SIGN_IN}")),
        "B's turn is sent with the new sign-in's token"
    );
}

/// After A's fallback, a new session of the same sign-in starts in the same
/// host and takes a turn.
#[tokio::test]
async fn a_new_session_of_the_sign_in_starts_after_another_sessions_fallback() {
    let (_stage, host, _b) = neighbours_after_a_left("new_session", Departure::Fallback).await;

    let created = host.create_session(false).await;
    eprintln!("LN-RECORD: a new session of the sign-in after A's fallback: {created:?}");
    let session = created.expect("the unchanged sign-in serves a new session");
    let turn = host.turn(&session, "the new session's first turn").await;
    eprintln!("LN-RECORD: the new session's first turn returned: {turn:?}");
    assert_eq!(turn, answered(LOGIN_ANSWER));
}

/// ROW 3. Session A is switched live to a model on another credential.
/// Session B, on the same sign-in in the same host, takes its next turn.
#[tokio::test]
async fn a_neighbour_sessions_turn_succeeds_after_another_sessions_live_switch_to_another_credential()
 {
    let (stage, host, b) = neighbours_after_a_left("live_switch", Departure::LiveSwitch).await;
    let sent_before = stage.login_requests();

    let turn = host.turn(&b, "B's second turn").await;
    eprintln!("LN-RECORD: B's turn after A's live switch returned: {turn:?}");
    eprintln!(
        "LN-RECORD: requests B's turn sent to the sign-in's server: {}",
        stage.login_requests() - sent_before
    );
    host.record_lease("after B's turn");
    assert_eq!(
        turn,
        answered(LOGIN_ANSWER),
        "B's sign-in was not withdrawn and its stored record is unchanged"
    );
}

/// ROW 4, inside one process. After A's fallback the host's service and
/// machine are dropped and built again over the same store directory, in
/// the same process; B is attached again from the store and takes a turn.
#[tokio::test]
async fn a_neighbour_sessions_turn_succeeds_after_the_runtime_is_rebuilt_in_the_same_process() {
    let (stage, host, b) = neighbours_after_a_left("rebuilt_runtime", Departure::Fallback).await;
    // Rebuilding the host requires terminal teardown of B's exact current
    // registration. The bounded unregister may return UnregisterInProgress
    // while its independently owned teardown is still running.
    host.adapter
        .unregister_current_session_registration_until_terminal(&b)
        .await
        .expect("tear down B's runtime attachment");
    assert!(
        !host.adapter.contains_session(&b).await,
        "B's runtime attachment must be gone before rebuilding the host"
    );
    drop(host);

    let rebuilt = stage.host();
    rebuilt.record_lease("in the rebuilt runtime, before B is attached");
    let resumed = rebuilt.resume_session(&b).await;
    eprintln!("LN-RECORD: attaching B in the rebuilt runtime: {resumed:?}");
    resumed.expect("the unchanged sign-in serves B's session again");
    let turn = rebuilt.turn(&b, "B's turn in the rebuilt runtime").await;
    eprintln!("LN-RECORD: B's turn in the rebuilt runtime returned: {turn:?}");
    rebuilt.record_lease("in the rebuilt runtime, after B's turn");
    assert_eq!(turn, answered(LOGIN_ANSWER));
}

/// A host with a sign-in, a session on the sign-in whose fallback is the
/// API-key binding, and session Y on that API-key binding. Both controls
/// are asserted. Returns the session with the fallback and Y.
async fn a_fallback_user_and_a_session_on_the_api_key(host: &Host) -> (SessionId, SessionId) {
    host.sign_in(FIRST_SIGN_IN).await;
    let with_fallback = host
        .create_session(true)
        .await
        .expect("the session with the fallback starts on the sign-in");
    let y = host
        .create_session_on(Route::Backup, false)
        .await
        .expect("session Y starts on the API-key binding");
    assert_eq!(
        host.turn(&y, "Y's first turn").await,
        answered(BACKUP_ANSWER),
        "control: Y answers on the API-key binding"
    );
    (with_fallback, y)
}

/// Session Y leaves the API-key binding for the second API-key binding, by a
/// live switch, and answers there.
async fn y_leaves_the_api_key(host: &Host, y: &SessionId) {
    host.record_backup_lease("before Y leaves");
    host.switch(y, BACKUP_MODEL, Provider::Anthropic, SECOND_BINDING)
        .await
        .expect("control: Y switches to the second API-key binding");
    assert_eq!(
        host.turn(y, "Y's turn after the switch").await,
        answered(BACKUP_ANSWER),
        "control: Y answers on the second API-key binding"
    );
    assert_eq!(
        host.live_route(y).await,
        (
            BACKUP_MODEL.to_string(),
            Some(binding(&host.realm, SECOND_BINDING))
        ),
        "control: Y is on the second API-key binding"
    );
    host.record_backup_lease("after Y left");
}

/// Session X runs on its fallback, the API-key binding. Session Y, on that
/// binding in the same host, leaves it for another credential. X takes its
/// next turns.
#[tokio::test]
async fn a_session_on_its_fallback_keeps_its_turns_after_another_session_leaves_that_credential() {
    let stage = Stage::new("running_on_fallback").await;
    let host = stage.host();
    let (x, y) = a_fallback_user_and_a_session_on_the_api_key(&host).await;
    let (fell_back, events) = host.rate_limited_turn(&x, "X").await;
    assert_eq!(
        fell_back,
        answered(BACKUP_ANSWER),
        "control: X's rate-limited turn is answered by its fallback; \
         its model fallback events: {events:?}"
    );
    assert_eq!(
        host.live_route(&x).await,
        (
            BACKUP_MODEL.to_string(),
            Some(binding(&host.realm, BACKUP_BINDING))
        ),
        "control: X runs on the API-key binding"
    );
    y_leaves_the_api_key(&host, &y).await;

    let mut turns = Vec::new();
    for prompt in ["X's next turn", "X's turn after that"] {
        let turn = host.turn(&x, prompt).await;
        eprintln!("LN-RECORD: {prompt}, after Y left X's credential, returned: {turn:?}");
        turns.push(turn);
    }
    host.record_backup_lease("after X's turns");
    assert_eq!(
        turns,
        vec![answered(BACKUP_ANSWER); 2],
        "nobody removed the API-key credential X runs on"
    );
}

/// Session Z is on the sign-in and has the API-key binding as its fallback.
/// Session Y, on that binding in the same host, leaves it for another
/// credential. Z's own model then answers a rate limit with nothing
/// streamed.
#[tokio::test]
async fn a_sessions_fallback_happens_after_another_session_left_the_fallbacks_credential() {
    let stage = Stage::new("owed_fallback").await;
    let host = stage.host();
    let (z, y) = a_fallback_user_and_a_session_on_the_api_key(&host).await;
    assert_eq!(
        host.turn(&z, "Z's first turn").await,
        answered(LOGIN_ANSWER),
        "control: Z answers on the sign-in"
    );
    y_leaves_the_api_key(&host, &y).await;

    let (turn, events) = host.rate_limited_turn(&z, "Z").await;
    eprintln!(
        "LN-RECORD: Z's rate-limited turn, after Y left its fallback's credential, returned: {turn:?}"
    );
    assert_eq!(
        turn,
        answered(BACKUP_ANSWER),
        "nobody removed the API-key credential Z falls back to; \
         its model fallback events: {events:?}"
    );
}

/// A sign-out withdraws the sign-in from every session of the host: two
/// running sessions lose their next turn and a new one is refused.
#[tokio::test]
async fn a_sign_out_withdraws_the_sign_in_from_every_session() {
    let stage = Stage::new("sign_out").await;
    let host = stage.host();
    host.sign_in(FIRST_SIGN_IN).await;
    let b = host.create_session(false).await.expect("session B starts");
    let c = host.create_session(false).await.expect("session C starts");
    for (session, name) in [(&b, "B"), (&c, "C")] {
        assert_eq!(
            host.turn(session, "a first turn").await,
            answered(LOGIN_ANSWER),
            "control: {name} answers on the sign-in"
        );
    }

    host.withdraw(&host.credential)
        .await
        .expect("the sign-out succeeds");
    host.record_lease("after the sign-out");
    assert_eq!(host.stored_access_token().await, None);
    for (session, name) in [(&b, "B"), (&c, "C")] {
        let turn = host.turn(session, "a turn after the sign-out").await;
        eprintln!("LN-RECORD: {name}'s turn after the sign-out returned: {turn:?}");
        assert!(
            matches!(&turn, Turn::Failed(text) if text.contains("auth lease absent")),
            "{name} must not be served by a signed-out credential: {turn:?}"
        );
    }
    let created = host.create_session(false).await;
    eprintln!("LN-RECORD: a new session after the sign-out: {created:?}");
    assert!(
        created.is_err(),
        "a signed-out credential serves no new session"
    );
}

/// After session A left the sign-in by its fallback, a sign-out still
/// withdraws the sign-in from every session: B loses its next turn and a new
/// session is refused.
#[tokio::test]
async fn a_sign_out_after_another_sessions_fallback_withdraws_the_sign_in_from_every_session() {
    let (_stage, host, b) = neighbours_after_a_left("sign_out_later", Departure::Fallback).await;

    let signed_out = host.withdraw(&host.credential).await;
    eprintln!("LN-RECORD: the sign-out after A's fallback: {signed_out:?}");
    signed_out.expect("the sign-out succeeds");
    host.record_lease("after the sign-out");
    assert_eq!(host.stored_access_token().await, None);
    let turn = host.turn(&b, "B's turn after the sign-out").await;
    eprintln!("LN-RECORD: B's turn after the sign-out returned: {turn:?}");
    assert!(
        matches!(&turn, Turn::Failed(text) if text.contains("auth lease absent")),
        "B must not be served by a signed-out credential: {turn:?}"
    );
    let created = host.create_session(false).await;
    eprintln!("LN-RECORD: a new session after the sign-out: {created:?}");
    assert!(
        created.is_err(),
        "a signed-out credential serves no new session"
    );
}

/// A removed credential is withdrawn from the session that runs on it as its
/// fallback: its next turn is held, with the text a caller reads for a
/// session whose fallback's credential is unavailable.
#[tokio::test]
async fn a_removed_credential_is_withdrawn_from_a_session_that_runs_on_it_as_its_fallback() {
    let stage = Stage::new("removed_under_fallback").await;
    let host = stage.host();
    host.sign_in(FIRST_SIGN_IN).await;
    let x = host.create_session(true).await.expect("session X starts");
    let (fell_back, events) = host.rate_limited_turn(&x, "X").await;
    assert_eq!(
        fell_back,
        answered(BACKUP_ANSWER),
        "control: X's rate-limited turn is answered by its fallback; \
         its model fallback events: {events:?}"
    );

    host.withdraw(&host.backup_credential)
        .await
        .expect("the removal succeeds");
    host.record_backup_lease("after the removal");
    let sent_before = stage.servers.wire.backup_calls();
    let turn = host.turn(&x, "X's turn after the removal").await;
    eprintln!("LN-RECORD: X's turn after its fallback's credential was removed returned: {turn:?}");
    assert!(
        matches!(
            &turn,
            Turn::Failed(text)
                if text.contains("fallback-origin session requires explicit model reconfiguration")
                    && text.contains("AuthUnavailable")
        ),
        "X must not be served by a removed credential: {turn:?}"
    );
    assert_held_on_the_fallback_target("its credential was removed", &turn);
    assert_eq!(
        stage.servers.wire.backup_calls(),
        sent_before,
        "the held turn reached no request"
    );
}

/// A removed credential is withdrawn from the session that has it as its
/// fallback: when its own model fails, the removed credential is skipped as
/// unavailable and the turn fails on its own model.
#[tokio::test]
async fn a_removed_credential_is_not_fallen_back_to() {
    let stage = Stage::new("removed_fallback_target").await;
    let host = stage.host();
    host.sign_in(FIRST_SIGN_IN).await;
    let z = host.create_session(true).await.expect("session Z starts");
    assert_eq!(
        host.turn(&z, "Z's first turn").await,
        answered(LOGIN_ANSWER),
        "control: Z answers on the sign-in"
    );

    host.withdraw(&host.backup_credential)
        .await
        .expect("the removal succeeds");
    host.record_backup_lease("after the removal");
    let (turn, events) = host.rate_limited_turn(&z, "Z").await;
    eprintln!(
        "LN-RECORD: Z's rate-limited turn after its fallback's credential was removed returned: {turn:?}"
    );
    assert!(
        matches!(&turn, Turn::Failed(text) if text.contains("Rate limited")),
        "Z's turn fails on its own model: {turn:?}"
    );
    assert!(
        events
            .iter()
            .any(|event| event.starts_with("ModelFallbackSkipped")
                && event.contains("AuthUnavailable")),
        "Z's fallback to the removed credential is skipped as unavailable: {events:?}"
    );
}

/// The turn error of a failed turn, from the JSON a surface serializes.
fn failed_turn_error(turn: &Turn) -> serde_json::Value {
    let Turn::Failed(text) = turn else {
        panic!("the turn fails: {turn:?}");
    };
    let (_, json) = text
        .split_once(" | as JSON: ")
        .unwrap_or_else(|| panic!("the turn was accepted and its outcome serializes: {text}"));
    let outcome: serde_json::Value = serde_json::from_str(json).expect("the outcome is JSON");
    outcome["error"].clone()
}

/// The provider refuses the sign-in while a session lives on it: the
/// sign-in's lease requires a new sign-in, as a refused refresh leaves it.
/// The session's next turn sends nothing and ends with the reason that names
/// the binding to sign in to. The failure's kind stays the LLM failure, and
/// the reason holds what a refused build's public payload holds for the same
/// binding: its realm and name, the provider and the kind, and nothing else.
#[tokio::test]
async fn a_turn_whose_sign_in_requires_a_new_one_names_the_binding() {
    let stage = Stage::new("new_sign_in_required").await;
    let host = stage.host();
    host.sign_in(FIRST_SIGN_IN).await;
    let session = host
        .create_session(false)
        .await
        .expect("the session starts on the sign-in");
    assert_eq!(
        host.turn(&session, "a first turn").await,
        answered(LOGIN_ANSWER),
        "control: the session answers on the sign-in"
    );
    let sent_before = stage.login_requests();

    host.owner
        .mark_reauth_required(&host.lease_key())
        .expect("the lease takes the provider's refusal");
    host.record_lease("after the provider refused the sign-in");
    let turn = host.turn(&session, "a turn after the refusal").await;
    eprintln!("LN-RECORD: the turn after the sign-in was refused returned: {turn:?}");
    let error = failed_turn_error(&turn);
    assert_eq!(
        stage.login_requests(),
        sent_before,
        "control: nothing is sent with a refused sign-in"
    );
    assert_eq!(
        error["kind"], "llm_failure",
        "the failure's kind stays: {error}"
    );
    assert_eq!(
        error["reason"],
        serde_json::json!({
            "reason_type": "auth_reauth_required",
            "binding_key": format!("{}/{LOGIN_BINDING}", host.realm),
            "message": format!(
                "provider authentication failed: provider=openai kind=user_reauth_required \
                 binding={}/{LOGIN_BINDING}",
                host.realm
            ),
        }),
        "the turn names the binding that needs a new sign-in, in typed facts only: {error}"
    );
    assert_eq!(
        error["retryable"], false,
        "a new sign-in is needed, not another attempt: {error}"
    );
}

/// A Rust embedder reads the same reason as typed data where it reads a
/// failed turn: the runtime's outcome carries the turn error. The reason's
/// message is the public message of a refused build's payload for the same
/// binding. The failed run's event keeps what it carries for every LLM
/// failure: the machine's cause, and no LLM reason.
#[tokio::test]
async fn a_rust_embedder_reads_the_required_sign_in_from_the_turn_error() {
    let stage = Stage::new("new_sign_in_typed").await;
    let host = stage.host();
    host.sign_in(FIRST_SIGN_IN).await;
    let session = host
        .create_session(false)
        .await
        .expect("the session starts on the sign-in");
    assert_eq!(
        host.turn(&session, "a first turn").await,
        answered(LOGIN_ANSWER),
        "control: the session answers on the sign-in"
    );
    let failed_runs = host.watch_run_failed(&session).await;

    host.owner
        .mark_reauth_required(&host.lease_key())
        .expect("the lease takes the provider's refusal");
    let outcome = host
        .turn_outcome(&session, "a turn after the refusal")
        .await
        .expect("the runtime accepts the input");
    eprintln!("LN-RECORD: the typed outcome after the sign-in was refused: {outcome:?}");
    let CompletionOutcome::AbandonedWithError { error, .. } = &outcome else {
        panic!("the turn fails with its turn error: {outcome:?}");
    };
    assert_eq!(
        error.kind,
        TurnTerminalCauseKind::LlmFailure,
        "the failure's kind stays"
    );
    assert_eq!(error.retryable, Some(false));
    let refused_build = meerkat_core::service::SessionProviderAuthFailure {
        kind: meerkat_core::AuthErrorKind::UserReauthRequired,
        provider: Provider::OpenAI,
        realm_id: Some(RealmId::parse(&host.realm).expect("valid test realm")),
        binding_id: Some(BindingId::parse(LOGIN_BINDING).expect("valid test binding")),
    };
    assert_eq!(
        error.reason,
        Some(AgentErrorReason::AuthReauthRequired {
            binding_key: format!("{}/{LOGIN_BINDING}", host.realm),
            message: refused_build.public_message(),
        }),
        "the turn error names the binding as a refused build's public payload does"
    );

    // The session's events reach the watcher on a task of its own.
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(5);
    let reports = loop {
        let reports = failed_runs
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        if !reports.is_empty() || tokio::time::Instant::now() >= deadline {
            break reports;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    };
    eprintln!("LN-RECORD: the failed run's event report: {reports:?}");
    let [report] = reports.as_slice() else {
        panic!("the turn's run fails once: {reports:?}");
    };
    assert_eq!(report.class, AgentErrorClass::Llm);
    assert_eq!(
        report.reason,
        Some(AgentErrorReason::TurnTerminalCause {
            outcome: TurnTerminalOutcome::Failed,
            cause_kind: TurnTerminalCauseKind::LlmFailure,
        }),
        "the event names the machine's cause, as for every LLM failure"
    );
}

/// The session's binding names another auth profile than the binding's own.
/// The reason names the binding alone, its realm and its name, as a refused
/// build's public payload does: neither the profile nor the credential
/// account the binding signs in with.
#[tokio::test]
async fn a_turn_on_a_binding_with_a_profile_names_the_binding_alone() {
    let stage = Stage::new("new_sign_in_profile").await;
    let host = stage.host();
    host.sign_in(FIRST_SIGN_IN).await;
    let session = host
        .create_session_with_profile(LOGIN_PROFILE_OVERRIDE)
        .await
        .expect("the session starts on the sign-in with the profile");
    assert_eq!(
        host.turn(&session, "a first turn").await,
        answered(LOGIN_ANSWER),
        "control: the session answers on the sign-in"
    );
    let (_, live_binding) = host.live_route(&session).await;
    assert_eq!(
        live_binding
            .as_ref()
            .and_then(|binding| binding.profile.as_ref())
            .map(ProfileId::as_str),
        Some(LOGIN_PROFILE_OVERRIDE),
        "control: the session's binding names the profile: {live_binding:?}"
    );

    host.owner
        .mark_reauth_required(&host.lease_key())
        .expect("the lease takes the provider's refusal");
    let turn = host.turn(&session, "a turn after the refusal").await;
    eprintln!(
        "LN-RECORD: the profiled session's turn after the sign-in was refused returned: {turn:?}"
    );
    let error = failed_turn_error(&turn);
    assert_eq!(
        error["reason"],
        serde_json::json!({
            "reason_type": "auth_reauth_required",
            "binding_key": format!("{}/{LOGIN_BINDING}", host.realm),
            "message": format!(
                "provider authentication failed: provider=openai kind=user_reauth_required \
                 binding={}/{LOGIN_BINDING}",
                host.realm
            ),
        }),
        "the reason names the binding alone: {error}"
    );
    let reason = error["reason"].to_string();
    assert!(
        !reason.contains(LOGIN_PROFILE_OVERRIDE),
        "the profile is not named: {reason}"
    );
    assert!(
        !reason.contains(&format!("{}_sign_in", host.realm)),
        "the credential account is not named: {reason}"
    );
}

/// A session with a fallback chain whose own sign-in requires a new one. A
/// fallback target is chosen only for a failure the loop may retry, and a
/// refused credential is not one: the fallback policy's trigger list names
/// an authentication failure, but the turn ends before the policy is asked.
/// So the backup is not asked and the session stays on the route it had
/// (two controls, which hold without the change too), and the turn ends on
/// the session's own binding and names it.
#[tokio::test]
async fn a_session_with_a_chain_names_its_own_refused_sign_in_and_does_not_fall_back() {
    let stage = Stage::new("new_sign_in_chain").await;
    let host = stage.host();
    host.sign_in(FIRST_SIGN_IN).await;
    let session = host
        .create_session(true)
        .await
        .expect("the session starts on the sign-in with its fallback");
    assert_eq!(
        host.turn(&session, "a first turn").await,
        answered(LOGIN_ANSWER),
        "control: the session answers on the sign-in"
    );

    host.owner
        .mark_reauth_required(&host.lease_key())
        .expect("the lease takes the provider's refusal");
    let turn = host.turn(&session, "a turn after the refusal").await;
    eprintln!("LN-RECORD: the turn of the session with a chain returned: {turn:?}");
    let error = failed_turn_error(&turn);
    assert_eq!(
        stage.servers.wire.backup_calls(),
        0,
        "control: the chain is not consulted for a refused credential"
    );
    assert_eq!(
        host.live_route(&session).await,
        (
            LOGIN_MODEL.to_string(),
            Some(binding(&host.realm, LOGIN_BINDING))
        ),
        "control: the session stays on its own route"
    );
    assert_eq!(
        error["reason"],
        serde_json::json!({
            "reason_type": "auth_reauth_required",
            "binding_key": format!("{}/{LOGIN_BINDING}", host.realm),
            "message": format!(
                "provider authentication failed: provider=openai kind=user_reauth_required \
                 binding={}/{LOGIN_BINDING}",
                host.realm
            ),
        }),
        "the turn names the session's own binding: {error}"
    );
}

/// A session that runs on its fallback target fails on that target's
/// credential. The reason is read for the credential the failing request
/// ran on and names that binding, never the binding the session started on.
///
/// While the first binding's sign-in requires a new one and the target's
/// credential stands, a key the provider refuses keeps the auth reason.
/// When the host records, while the target's request is under way, that the
/// target's credential requires a new sign-in, the reason names the target's
/// binding. (The record is written by hand here, by the server as it refuses
/// the key: a static key does not reach that state by itself, a sign-in
/// whose refresh is refused inside the request does.)
#[tokio::test]
async fn a_turn_on_a_fallback_target_names_the_targets_binding_never_the_first_one() {
    let stage = Stage::new("new_sign_in_target").await;
    let host = stage.host();
    host.sign_in(FIRST_SIGN_IN).await;
    let session = host
        .create_session(true)
        .await
        .expect("the session starts on the sign-in with its fallback");
    let (fell_back, events) = host.rate_limited_turn(&session, "the session").await;
    assert_eq!(
        fell_back,
        answered(BACKUP_ANSWER),
        "control: the rate-limited turn is answered by the fallback; \
         its model fallback events: {events:?}"
    );
    assert_eq!(
        host.live_route(&session).await,
        (
            BACKUP_MODEL.to_string(),
            Some(binding(&host.realm, BACKUP_BINDING))
        ),
        "control: the session runs on the API-key binding"
    );

    host.owner
        .mark_reauth_required(&host.lease_key())
        .expect("the first binding's lease takes the provider's refusal");
    let turn = host.turn(&session, REFUSED_KEY_PROMPT).await;
    eprintln!("LN-RECORD: the target's turn while the first sign-in is refused returned: {turn:?}");
    let error = failed_turn_error(&turn);
    assert_eq!(
        error["reason"],
        serde_json::json!({"reason_type": "llm_auth_error"}),
        "control: the target's credential requires no new sign-in, whatever the first \
         binding's does: {error}"
    );

    let target_lease = LeaseKey::from_credential_identity(&host.backup_credential);
    let owner = host.owner.clone();
    *stage
        .servers
        .wire
        .on_refused_key
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(Box::new(move || {
        // The row reads the lease afterwards: a mark the lease refused
        // shows there.
        let _ = owner.mark_reauth_required(&target_lease);
    }));
    let sent_before = stage.servers.wire.backup_calls();
    let turn = host.turn(&session, REFUSED_KEY_PROMPT).await;
    eprintln!(
        "LN-RECORD: the target's turn whose credential is refused inside the request \
         returned: {turn:?}"
    );
    host.record_backup_lease("after the refusal inside the request");
    assert_eq!(
        stage.servers.wire.backup_calls(),
        sent_before + 1,
        "control: the request was sent on the target's credential"
    );
    assert_eq!(
        host.owner
            .snapshot(&LeaseKey::from_credential_identity(&host.backup_credential))
            .phase,
        Some(meerkat_core::handles::AuthLeasePhase::ReauthRequired),
        "control: the host recorded the refusal while the request was under way"
    );
    let error = failed_turn_error(&turn);
    assert_eq!(
        error["kind"], "llm_failure",
        "the failure's kind stays: {error}"
    );
    assert_eq!(
        error["reason"],
        serde_json::json!({
            "reason_type": "auth_reauth_required",
            "binding_key": format!("{}/{BACKUP_BINDING}", host.realm),
            "message": format!(
                "provider authentication failed: provider=anthropic kind=user_reauth_required \
                 binding={}/{BACKUP_BINDING}",
                host.realm
            ),
        }),
        "the reason names the binding whose credential failed: {error}"
    );
}

/// The turn error of a turn that ended because the credential of `binding`,
/// served by `provider`, requires a new sign-in: what a request refused for
/// that cause answers. The detail is the failed request's own text, and no
/// model is named.
fn sign_in_required_error(realm: &str, provider: &str, binding: &str) -> serde_json::Value {
    serde_json::json!({
        "kind": "llm_failure",
        "terminal": true,
        "outcome": "failed",
        "detail": format!(
            "Terminal failure: Failed (LlmFailure): LLM failure terminal turn: LLM error \
             ({provider}): Authentication failed: user reauth required"
        ),
        "provider": provider,
        "retryable": false,
        "reason": {
            "reason_type": "auth_reauth_required",
            "binding_key": format!("{realm}/{binding}"),
            "message": format!(
                "provider authentication failed: provider={provider} kind=user_reauth_required \
                 binding={realm}/{binding}"
            ),
        },
    })
}

/// The report of the one failed run of a watched session, once the session's
/// events have reached the watcher (they arrive on a task of their own).
async fn the_one_failed_run(
    failed_runs: &Arc<StdMutex<Vec<AgentErrorReport>>>,
) -> AgentErrorReport {
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(5);
    let reports = loop {
        let reports = failed_runs
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        if !reports.is_empty() || tokio::time::Instant::now() >= deadline {
            break reports;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    };
    let [report] = reports.as_slice() else {
        panic!("the turn's run fails once: {reports:?}");
    };
    report.clone()
}

/// A turn that starts on a fallback target whose credential already requires
/// a new sign-in sends nothing and answers what a request refused for that
/// cause answers: the LLM failure whose reason names the target's binding,
/// the one to sign in to. The failed run's event names the LLM failure's
/// cause, as for every such failure. (The lease is marked by hand: a static
/// key does not reach that state by itself.)
#[tokio::test]
async fn a_turn_that_starts_on_a_refused_fallback_target_names_the_targets_binding() {
    let stage = Stage::new("held_target").await;
    let host = stage.host();
    host.sign_in(FIRST_SIGN_IN).await;
    let session = host
        .create_session(true)
        .await
        .expect("the session starts on the sign-in with its fallback");
    let (fell_back, events) = host.rate_limited_turn(&session, "the session").await;
    assert_eq!(
        fell_back,
        answered(BACKUP_ANSWER),
        "control: the rate-limited turn is answered by the fallback; \
         its model fallback events: {events:?}"
    );

    host.owner
        .mark_reauth_required(&LeaseKey::from_credential_identity(&host.backup_credential))
        .expect("the target's lease is marked");
    host.record_backup_lease("after it was marked");
    let failed_runs = host.watch_run_failed(&session).await;
    let sent_before = stage.servers.wire.backup_calls();
    let refused = host.turn(&session, "a later turn on the target").await;
    eprintln!("LN-RECORD: the turn that starts on the refused target returned: {refused:?}");
    let error = failed_turn_error(&refused);
    assert_eq!(
        stage.servers.wire.backup_calls(),
        sent_before,
        "control: a turn that starts on a refused fallback target sends nothing"
    );
    assert_eq!(
        host.live_route(&session).await,
        (
            BACKUP_MODEL.to_string(),
            Some(binding(&host.realm, BACKUP_BINDING))
        ),
        "control: the session stays on its fallback target"
    );
    assert_eq!(
        error,
        sign_in_required_error(&host.realm, "anthropic", BACKUP_BINDING),
        "the turn names the target's binding, as a request refused for that cause does"
    );
    let report = the_one_failed_run(&failed_runs).await;
    eprintln!("LN-RECORD: the failed run's event report on the refused target: {report:?}");
    assert_eq!(
        (report.class, report.reason),
        (
            AgentErrorClass::Llm,
            Some(AgentErrorReason::TurnTerminalCause {
                outcome: TurnTerminalOutcome::Failed,
                cause_kind: TurnTerminalCauseKind::LlmFailure,
            }),
        ),
        "the failed run's event names the LLM failure's cause"
    );
}

/// The run of a turn that starts on a refused fallback target counts no
/// model request. The count is not on any wire: a Rust embedder reads it
/// from its own agent's counted run. Here the embedder's agent takes the
/// session as the host stored it, on its fallback target, over a runtime of
/// its own; the target's lease is marked after the agent is built (a build
/// on a refused credential is refused before any turn).
#[tokio::test]
async fn a_turn_that_starts_on_a_refused_fallback_target_counts_no_model_request() {
    let stage = Stage::new("held_target_count").await;
    let host = stage.host();
    host.sign_in(FIRST_SIGN_IN).await;
    let session_id = host
        .create_session(true)
        .await
        .expect("the session starts on the sign-in with its fallback");
    let (fell_back, events) = host.rate_limited_turn(&session_id, "the session").await;
    assert_eq!(
        fell_back,
        answered(BACKUP_ANSWER),
        "control: the rate-limited turn is answered by the fallback; \
         its model fallback events: {events:?}"
    );
    let session = host
        .service
        .load_authoritative_session(&session_id)
        .await
        .expect("load the persisted session")
        .expect("the session stays durable");

    let runtime = MeerkatMachine::ephemeral();
    let bindings = runtime
        .prepare_bindings(session.id().clone())
        .await
        .expect("session runtime bindings");
    let factory = AgentFactory::new(stage.temp.path().join("embedder-sessions"))
        .with_provider_auth_persistence(host.persistence.clone())
        .builtins(false);
    let config = host_config(
        &host.realm,
        &format!("neighbour_{}_sign_in", stage.label),
        &stage.servers.login_base,
        &stage.servers.backup_base,
    );
    let mut build = crate::AgentBuildConfig::new(BACKUP_MODEL);
    build.provider = Some(Provider::Anthropic);
    build.realm_id = Some(RealmId::parse(&host.realm).expect("valid test realm"));
    build.auth_binding = Some(binding(&host.realm, BACKUP_BINDING));
    build.resume_session = Some(session);
    build.runtime_build_mode = meerkat_core::RuntimeBuildMode::SessionOwned(bindings);
    build.override_builtins = meerkat_core::ToolCategoryOverride::Disable;
    build.override_image_generation = meerkat_core::ToolCategoryOverride::Disable;
    let mut agent = factory
        .build_agent(build, &config)
        .await
        .expect("the embedder's agent on the fallback target");
    agent.set_runtime_execution_kind(Some(
        meerkat_core::lifecycle::RuntimeExecutionKind::ContentTurn,
    ));

    runtime
        .generated_auth_lease_handle()
        .mark_reauth_required(&LeaseKey::from_credential_identity(&host.backup_credential))
        .expect("the target's lease is marked in the embedder's runtime");
    let sent_before = stage.servers.wire.backup_calls();
    let failure = match agent
        .run_counted(meerkat_core::ContentInput::Text(
            "a turn on the refused target".into(),
        ))
        .await
    {
        Ok(counted) => panic!(
            "a turn on a refused fallback target must not answer: {:?}",
            counted.result.text
        ),
        Err(failure) => failure,
    };
    eprintln!(
        "LN-RECORD: the embedder's counted run on the refused target returned: \
         count={:?} requests={} error={:?}",
        failure.model_request_count,
        failure.model_requests.len(),
        failure.error
    );
    assert_eq!(
        stage.servers.wire.backup_calls(),
        sent_before,
        "control: nothing reached the target's server"
    );
    assert_eq!(
        (failure.model_request_count, failure.model_requests.len()),
        (Some(0), 0),
        "the run counts no model request"
    );
    assert!(
        matches!(
            failure.error.as_ref(),
            meerkat_core::error::AgentError::TerminalFailure {
                outcome: TurnTerminalOutcome::Failed,
                cause_kind: TurnTerminalCauseKind::LlmFailure,
                ..
            }
        ),
        "the run ends as a request refused for a required sign-in does: {:?}",
        failure.error
    );
}

/// The same fact reads alike wherever it is met. A session whose own binding
/// requires a new sign-in and a session whose fallback target's binding does
/// answer the same turn error, and the two differ in the binding they name
/// and its provider, nowhere else: the binding key says where to sign in.
/// Neither turn sends anything.
#[tokio::test]
async fn a_required_sign_in_reads_alike_on_an_own_binding_and_on_a_fallback_target() {
    let stage = Stage::new("sign_in_pair").await;
    let host = stage.host();
    host.sign_in(FIRST_SIGN_IN).await;
    let own = host
        .create_session(false)
        .await
        .expect("the first session starts on the sign-in");
    let on_target = host
        .create_session(true)
        .await
        .expect("the second session starts on the sign-in with its fallback");
    assert_eq!(
        host.turn(&own, "a first turn").await,
        answered(LOGIN_ANSWER),
        "control: the first session answers on the sign-in"
    );
    let (fell_back, events) = host
        .rate_limited_turn(&on_target, "the second session")
        .await;
    assert_eq!(
        fell_back,
        answered(BACKUP_ANSWER),
        "control: the second session's rate-limited turn is answered by the fallback; \
         its model fallback events: {events:?}"
    );

    host.owner
        .mark_reauth_required(&host.lease_key())
        .expect("the sign-in's lease is marked");
    host.owner
        .mark_reauth_required(&LeaseKey::from_credential_identity(&host.backup_credential))
        .expect("the target's lease is marked");
    let login_before = stage.login_requests();
    let backup_before = stage.servers.wire.backup_calls();
    let own_turn = host.turn(&own, "a turn on the own binding").await;
    let target_turn = host.turn(&on_target, "a turn on the fallback target").await;
    eprintln!("LN-RECORD: the own binding's turn returned: {own_turn:?}");
    eprintln!("LN-RECORD: the fallback target's turn returned: {target_turn:?}");
    assert_eq!(
        (stage.login_requests(), stage.servers.wire.backup_calls()),
        (login_before, backup_before),
        "control: neither turn sends anything"
    );
    let own_error = failed_turn_error(&own_turn);
    let target_error = failed_turn_error(&target_turn);
    assert_eq!(
        own_error,
        sign_in_required_error(&host.realm, "openai", LOGIN_BINDING),
        "control: the own binding's answer"
    );
    // The target's answer with its binding and provider replaced by the own
    // binding's: the binding's name first, since it holds the provider's.
    let renamed: serde_json::Value = serde_json::from_str(
        &target_error
            .to_string()
            .replace(BACKUP_BINDING, LOGIN_BINDING)
            .replace("anthropic", "openai"),
    )
    .expect("the renamed answer is JSON");
    assert_eq!(
        renamed, own_error,
        "the fallback target's answer differs from the own binding's in the binding and \
         its provider only: {target_error}"
    );
}

/// A turn that was held on the session's fallback target: the kind and the
/// reason a held fallback target always had.
#[track_caller]
fn assert_held_on_the_fallback_target(case: &str, turn: &Turn) {
    let error = failed_turn_error(turn);
    assert_eq!(
        (&error["kind"], &error["reason"]),
        (
            &serde_json::json!("fatal_failure"),
            &serde_json::json!({
                "reason_type": "model_fallback_resume_held",
                "provider": "anthropic",
                "model": BACKUP_MODEL,
                "reason": "auth_unavailable",
            }),
        ),
        "{case}: the turn is held on the fallback target: {error}"
    );
}

/// A session on its fallback target is served while a refresh of the
/// target's credential is pending (due, or under way), as a session on its
/// own binding is: the request goes on and its own credential resolution
/// decides. (The lease is moved by hand: a static key does not reach these
/// states by itself.)
#[tokio::test]
async fn a_fallback_target_is_served_while_a_refresh_of_its_credential_is_pending() {
    let stage = Stage::new("held_pending_refresh").await;
    let host = stage.host();
    host.sign_in(FIRST_SIGN_IN).await;
    let session = host
        .create_session(true)
        .await
        .expect("the session starts on the sign-in with its fallback");
    let (fell_back, events) = host.rate_limited_turn(&session, "the session").await;
    assert_eq!(
        fell_back,
        answered(BACKUP_ANSWER),
        "control: the rate-limited turn is answered by the fallback; \
         its model fallback events: {events:?}"
    );
    let target = LeaseKey::from_credential_identity(&host.backup_credential);
    let lease = host.owner.as_handle();
    let sent_before = stage.servers.wire.backup_calls();

    lease
        .mark_expiring(&target)
        .expect("the target's refresh is due");
    let due = host.turn(&session, "a turn while the refresh is due").await;
    eprintln!("LN-RECORD: the turn while the target's refresh is due returned: {due:?}");
    host.record_backup_lease("after the turn while the refresh was due");
    assert_eq!(
        due,
        answered(BACKUP_ANSWER),
        "a session on its fallback target is served while the refresh is due"
    );

    lease
        .begin_refresh(&target)
        .expect("the target's refresh begins");
    let under_way = host
        .turn(&session, "a turn while the refresh is under way")
        .await;
    eprintln!(
        "LN-RECORD: the turn while the target's refresh is under way returned: {under_way:?}"
    );
    host.record_backup_lease("after the turn while the refresh was under way");
    assert_eq!(
        under_way,
        answered(BACKUP_ANSWER),
        "a session on its fallback target is served while the refresh is under way"
    );
    assert_eq!(
        stage.servers.wire.backup_calls(),
        sent_before + 2,
        "both turns reached the target's server"
    );
}

/// A session whose fallback target requires a new sign-in has two ways on:
/// the sign-in, or an explicit model change. The change takes the session to
/// the route it names, and it answers there (two controls, which hold
/// without the change of this row's subject too). The refused turn before
/// it named the target's binding.
#[tokio::test]
async fn an_explicit_model_change_leaves_a_refused_fallback_target() {
    let stage = Stage::new("held_then_changed").await;
    let host = stage.host();
    host.sign_in(FIRST_SIGN_IN).await;
    let session = host
        .create_session(true)
        .await
        .expect("the session starts on the sign-in with its fallback");
    let (fell_back, events) = host.rate_limited_turn(&session, "the session").await;
    assert_eq!(
        fell_back,
        answered(BACKUP_ANSWER),
        "control: the rate-limited turn is answered by the fallback; \
         its model fallback events: {events:?}"
    );
    host.owner
        .mark_reauth_required(&LeaseKey::from_credential_identity(&host.backup_credential))
        .expect("the target's lease is marked");
    let refused = host.turn(&session, "a turn on the refused target").await;
    eprintln!("LN-RECORD: the turn on the refused target returned: {refused:?}");

    host.switch(&session, BACKUP_MODEL, Provider::Anthropic, SECOND_BINDING)
        .await
        .expect("the session's model is set explicitly");
    let turn = host
        .turn(&session, "a turn after the explicit change")
        .await;
    eprintln!("LN-RECORD: the turn after the explicit model change returned: {turn:?}");
    assert_eq!(
        turn,
        answered(BACKUP_ANSWER),
        "the session answers on the route it was set to"
    );
    assert_eq!(
        host.live_route(&session).await,
        (
            BACKUP_MODEL.to_string(),
            Some(binding(&host.realm, SECOND_BINDING))
        ),
        "control: the session left the refused target"
    );
    assert_eq!(
        failed_turn_error(&refused),
        sign_in_required_error(&host.realm, "anthropic", BACKUP_BINDING),
        "the refused turn named the target's binding"
    );
}

/// Control. The hold is the fallback target's alone: a session whose own
/// binding is that credential is served while a refresh of it is pending.
/// (The lease is moved by hand, as above.)
#[tokio::test]
async fn a_session_on_its_own_binding_is_served_while_a_refresh_of_its_credential_is_pending() {
    let stage = Stage::new("own_pending_refresh").await;
    let host = stage.host();
    let session = host
        .create_session_on(Route::Backup, false)
        .await
        .expect("the session starts on the API-key binding");
    assert_eq!(
        host.turn(&session, "a first turn").await,
        answered(BACKUP_ANSWER),
        "control: the session answers on the API-key binding"
    );
    let own = LeaseKey::from_credential_identity(&host.backup_credential);
    let lease = host.owner.as_handle();

    lease.mark_expiring(&own).expect("the refresh is due");
    assert_eq!(
        host.turn(&session, "a turn while the refresh is due").await,
        answered(BACKUP_ANSWER),
        "a session on its own binding is served while the refresh is due"
    );
    lease.begin_refresh(&own).expect("the refresh begins");
    assert_eq!(
        host.turn(&session, "a turn while the refresh is under way")
            .await,
        answered(BACKUP_ANSWER),
        "a session on its own binding is served while the refresh is under way"
    );
}

/// A fallback target whose binding may not refresh. A turn that starts on
/// such a target while its credential is due for a refresh is admitted, and
/// the request's own credential resolution ends it before anything is sent,
/// exactly as it ends the turn of a session whose own binding that is: an
/// LLM failure with the unit auth reason and the resolver's words. The
/// answer names no binding on either session, since no new sign-in is
/// required. (The lease is moved by hand. The sign-in's auth profile states
/// that it may not refresh, and its stored record holds no refresh token:
/// no refresh can start in this row.)
#[tokio::test]
async fn a_fallback_target_that_may_not_refresh_ends_the_turn_at_its_request() {
    let stage = Stage::new("target_may_not_refresh").await;
    let host = stage.host_whose_sign_in_may_not_refresh();
    host.sign_in_with(FIRST_SIGN_IN, None).await;
    let own = host
        .create_session(false)
        .await
        .expect("the first session starts on the sign-in");
    assert_eq!(
        host.turn(&own, "a first turn").await,
        answered(LOGIN_ANSWER),
        "control: the first session answers on the sign-in"
    );
    let on_target = host
        .create_session_on(Route::Backup, true)
        .await
        .expect("the second session starts on the API-key binding with its fallback");
    let (fell_back, events) = host
        .rate_limited_turn_with(&on_target, "the second session", BACKUP_RATE_LIMITED_PROMPT)
        .await;
    assert_eq!(
        fell_back,
        answered(LOGIN_ANSWER),
        "control: the second session's rate-limited turn is answered by its fallback, the \
         sign-in; its model fallback events: {events:?}"
    );
    assert_eq!(
        host.live_route(&on_target).await,
        (
            LOGIN_MODEL.to_string(),
            Some(binding(&host.realm, LOGIN_BINDING))
        ),
        "control: the second session is on its fallback target, the sign-in"
    );

    host.owner
        .as_handle()
        .mark_expiring(&host.lease_key())
        .expect("the sign-in's refresh is due");
    host.record_lease("after its refresh became due");
    let sent_before = stage.login_requests();
    let own_turn = host.turn(&own, "a turn on the own binding").await;
    host.record_lease("after the own binding's turn");
    let target_turn = host.turn(&on_target, "a turn on the fallback target").await;
    host.record_lease("after the fallback target's turn");
    eprintln!("LN-RECORD: the own binding's turn returned: {own_turn:?}");
    eprintln!("LN-RECORD: the fallback target's turn returned: {target_turn:?}");
    assert_eq!(
        stage.login_requests(),
        sent_before,
        "control: neither turn sends anything"
    );
    let own_error = failed_turn_error(&own_turn);
    let target_error = failed_turn_error(&target_turn);
    assert_eq!(
        (&own_error["kind"], &own_error["reason"]),
        (
            &serde_json::json!("llm_failure"),
            &serde_json::json!({"reason_type": "llm_auth_error"}),
        ),
        "control: the own binding's turn ends as an LLM failure with the unit auth reason: \
         {own_error}"
    );
    assert!(
        own_error["detail"].as_str().is_some_and(
            |detail| detail.ends_with("Authentication failed: credential refresh required")
        ),
        "control: its detail is the resolver's words: {own_error}"
    );
    assert_eq!(
        target_error, own_error,
        "the fallback target's turn answers what the own binding's turn answers"
    );
    assert!(
        !target_error.to_string().contains("binding"),
        "the answer names no binding: {target_error}"
    );
    assert_eq!(
        host.live_route(&on_target).await,
        (
            LOGIN_MODEL.to_string(),
            Some(binding(&host.realm, LOGIN_BINDING))
        ),
        "control: the second session stays on its fallback target"
    );
}

/// Control. A new sign-in on the binding heals the session that was
/// refused: its next turn is answered with the new sign-in, and nothing of
/// the refusal stays with the session.
#[tokio::test]
async fn a_new_sign_in_heals_the_session_whose_turn_was_refused() {
    let stage = Stage::new("new_sign_in_heals").await;
    let host = stage.host();
    host.sign_in(FIRST_SIGN_IN).await;
    let session = host
        .create_session(false)
        .await
        .expect("the session starts on the sign-in");
    assert_eq!(
        host.turn(&session, "a first turn").await,
        answered(LOGIN_ANSWER),
        "control: the session answers on the sign-in"
    );

    host.owner
        .mark_reauth_required(&host.lease_key())
        .expect("the lease takes the provider's refusal");
    let refused = host.turn(&session, "a turn after the refusal").await;
    assert_eq!(
        failed_turn_error(&refused)["kind"],
        "llm_failure",
        "control: the turn fails on the refused sign-in: {refused:?}"
    );

    // A later publication than the first sign-in's, to the millisecond.
    tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    host.sign_in(SECOND_SIGN_IN).await;
    host.record_lease("after the new sign-in");
    let healed = host.turn(&session, "a turn after the new sign-in").await;
    eprintln!("LN-RECORD: the same session's turn after a new sign-in returned: {healed:?}");
    assert_eq!(
        healed,
        answered(LOGIN_ANSWER),
        "the same session answers again on the new sign-in, and a completed turn carries no error"
    );
    let last = stage.servers.wire.login_calls().last().cloned();
    assert_eq!(
        last.map(|call| call.authorization),
        Some(format!("Bearer {SECOND_SIGN_IN}")),
        "the healed turn is sent with the new sign-in's token"
    );
}

/// Control. A provider that refuses a key the host still holds as usable is
/// not a required new sign-in: the turn keeps the auth reason it had, and
/// the provider's words stay in the detail.
#[tokio::test]
async fn a_turn_whose_key_the_provider_refuses_keeps_the_auth_reason() {
    let stage = Stage::new("refused_key").await;
    let host = stage.host();
    let session = host
        .create_session_on(Route::Backup, false)
        .await
        .expect("the session starts on the API-key binding");
    assert_eq!(
        host.turn(&session, "a first turn").await,
        answered(BACKUP_ANSWER),
        "control: the session answers on the API-key binding"
    );

    let turn = host.turn(&session, REFUSED_KEY_PROMPT).await;
    eprintln!("LN-RECORD: the turn whose key the provider refused returned: {turn:?}");
    host.record_backup_lease("after the provider refused the key");
    let error = failed_turn_error(&turn);
    assert_eq!(error["kind"], "llm_failure", "{error}");
    assert_eq!(
        error["reason"],
        serde_json::json!({"reason_type": "llm_auth_error"}),
        "the machine does not require a new sign-in for this credential: {error}"
    );
    assert!(
        error["detail"]
            .as_str()
            .is_some_and(|detail| detail.contains(REFUSED_KEY_WORDS)),
        "control: the provider's words are the turn's detail: {error}"
    );
}

/// A sign-out clears a sign-in that no session uses any more: its only
/// session left it for another credential before.
#[tokio::test]
async fn a_sign_out_clears_a_sign_in_no_session_uses_any_more() {
    let stage = Stage::new("sign_out_unused").await;
    let host = stage.host();
    host.sign_in(FIRST_SIGN_IN).await;
    let a = host.create_session(false).await.expect("session A starts");
    assert_eq!(
        host.turn(&a, "A's first turn").await,
        answered(LOGIN_ANSWER),
        "control: A answers on the sign-in"
    );
    host.switch(&a, BACKUP_MODEL, Provider::Anthropic, BACKUP_BINDING)
        .await
        .expect("control: A switches to the backup model and binding");
    assert_eq!(
        host.turn(&a, "A's first turn after the switch").await,
        answered(BACKUP_ANSWER),
        "control: A answers on the backup after the switch"
    );
    host.record_lease("after its only session left");

    let signed_out = host.withdraw(&host.credential).await;
    eprintln!("LN-RECORD: the sign-out of the unused sign-in: {signed_out:?}");
    signed_out.expect("the sign-out succeeds");
    host.record_lease("after the sign-out");
    assert_eq!(host.stored_access_token().await, None);
    assert!(
        !host.owner.snapshot(&host.lease_key()).credential_present,
        "the signed-out credential's lease is withdrawn"
    );
    let created = host.create_session(false).await;
    eprintln!("LN-RECORD: a new session after the sign-out: {created:?}");
    assert!(
        created.is_err(),
        "a signed-out credential serves no new session"
    );
}

/// A status read of the sign-in, B's next turn and a new session of the
/// sign-in, after the sign-in's lease came to read absent while its record
/// stayed stored.
async fn a_status_read_then_the_sign_ins_sessions(host: &Host, b: &SessionId) {
    assert_eq!(
        host.stored_access_token().await.as_deref(),
        Some(FIRST_SIGN_IN),
        "control: the sign-in's record is stored"
    );
    host.record_lease("before the status read");
    let read = host.status_read().await;
    eprintln!("LN-RECORD: the status read of the sign-in: {read}");
    host.record_lease("after the status read");

    let turn = host.turn(b, "B's turn after the status read").await;
    eprintln!("LN-RECORD: B's turn after the status read returned: {turn:?}");
    let created = host.create_session(false).await;
    eprintln!("LN-RECORD: a new session of the sign-in after the status read: {created:?}");
    assert_eq!(
        turn,
        answered(LOGIN_ANSWER),
        "the status read restores the stored sign-in for a running session"
    );
    created.expect("the status read restores the stored sign-in for a new session");
}

/// After session A left the sign-in by its fallback, the host reads the
/// sign-in's status; B then takes its next turn and a new session starts.
#[tokio::test]
async fn a_status_read_after_another_sessions_fallback_serves_the_sign_ins_sessions() {
    let (_stage, host, b) = neighbours_after_a_left("status_read_later", Departure::Fallback).await;
    a_status_read_then_the_sign_ins_sessions(&host, &b).await;
}

/// A status read restores a sign-in whose lease is released while its record
/// stays stored (the state a credential is left in when its release was not
/// followed by the removal of its record): B then takes its next turn and a
/// new session starts.
#[tokio::test]
async fn a_status_read_restores_a_released_sign_in_whose_record_is_stored() {
    let stage = Stage::new("status_read").await;
    let host = stage.host();
    host.sign_in(FIRST_SIGN_IN).await;
    let b = host.create_session(false).await.expect("session B starts");
    assert_eq!(
        host.turn(&b, "B's first turn").await,
        answered(LOGIN_ANSWER),
        "control: B answers on the sign-in"
    );
    meerkat_core::publish_token_lifecycle_released_for_identity(&host.owner, &host.credential)
        .expect("release the sign-in's lease, leaving its record stored");
    let turn = host.turn(&b, "B's turn after the release").await;
    assert!(
        matches!(&turn, Turn::Failed(text) if text.contains("auth lease absent")),
        "control: a released lease serves no turn: {turn:?}"
    );
    a_status_read_then_the_sign_ins_sessions(&host, &b).await;
}

/// A session is switched live away from the sign-in while another task of
/// the host holds the sign-in's credential lifecycle (as a status read, a
/// sign-in or another session's authorization does for a moment).
#[tokio::test]
async fn a_live_switch_succeeds_while_another_task_holds_the_sign_ins_lifecycle() {
    let stage = Stage::new("busy_lifecycle").await;
    let host = stage.host();
    host.sign_in(FIRST_SIGN_IN).await;
    let a = host.create_session(false).await.expect("session A starts");
    assert_eq!(
        host.turn(&a, "A's first turn").await,
        answered(LOGIN_ANSWER),
        "control: A answers on the sign-in"
    );

    let held = meerkat_core::acquire_auth_login_lifecycle_guard(&host.lease_key()).await;
    let switched = tokio::time::timeout(
        std::time::Duration::from_secs(30),
        host.switch(&a, BACKUP_MODEL, Provider::Anthropic, BACKUP_BINDING),
    )
    .await;
    drop(held);
    eprintln!("LN-RECORD: A's live switch while the sign-in's lifecycle was held: {switched:?}");
    switched
        .expect("the switch does not wait for the sign-in's lifecycle")
        .expect("the switch leaves the sign-in without asking for its lifecycle");
    assert_eq!(
        host.turn(&a, "A's first turn after the switch").await,
        answered(BACKUP_ANSWER)
    );
    host.record_lease("after A's switch");
}

const RESTART_PHASE_ENV: &str = "MEERKAT_TEST_NEIGHBOUR_RESTART_PHASE";
const RESTART_DIR_ENV: &str = "MEERKAT_TEST_NEIGHBOUR_RESTART_DIR";
const RESTART_LOGIN_BASE_ENV: &str = "MEERKAT_TEST_NEIGHBOUR_RESTART_LOGIN_BASE";
const RESTART_BACKUP_BASE_ENV: &str = "MEERKAT_TEST_NEIGHBOUR_RESTART_BACKUP_BASE";
const RESTART_HOST_PROCESS: &str =
    "factory::auth_lease_neighbour_session_tests::restart_row_host_process";
const RESTART_SESSION_FILE: &str = "session-b";
const RESTART_TURN_FILE: &str = "turn-after-restart";

/// Run one host process of the restart row over `directory` and return what
/// it recorded.
#[allow(clippy::disallowed_methods)] // the test re-runs its own binary
async fn run_host_process(phase: &str, directory: &Path, servers: &Servers) -> Vec<String> {
    let output = tokio::time::timeout(
        std::time::Duration::from_mins(2),
        tokio::process::Command::new(std::env::current_exe().expect("this test binary"))
            .args(["--exact", RESTART_HOST_PROCESS, "--ignored", "--nocapture"])
            .env(RESTART_PHASE_ENV, phase)
            .env(RESTART_DIR_ENV, directory)
            .env(RESTART_LOGIN_BASE_ENV, &servers.login_base)
            .env(RESTART_BACKUP_BASE_ENV, &servers.backup_base)
            .kill_on_drop(true)
            .output(),
    )
    .await
    .expect("the host process ends in time")
    .expect("start the host process");
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stdout.contains("running 1 test") && output.status.success(),
        "host process ({phase}) failed: stdout={stdout}; stderr={stderr}"
    );
    stderr
        .lines()
        .filter(|line| line.contains("LN-RECORD"))
        .map(str::to_string)
        .collect()
}

/// ROW 4, across processes. One host process signs in, serves A and B, and
/// ends after A's fallback. A second host process is started over the same
/// store directory (runtime store, session store, credential files), attaches
/// B from the store and gives it a turn.
#[tokio::test]
async fn a_neighbour_sessions_turn_succeeds_after_the_host_process_restarts() {
    let servers = Servers::start().await;
    let temp = tempfile::tempdir().expect("tempdir");

    for line in run_host_process("before", temp.path(), &servers).await {
        eprintln!("first process: {line}");
    }
    servers.wire.assert_after_a_left(Departure::Fallback);
    let sent_before = servers.wire.login_calls().len();

    for line in run_host_process("after", temp.path(), &servers).await {
        eprintln!("second process: {line}");
    }
    let turn = std::fs::read_to_string(temp.path().join(RESTART_TURN_FILE))
        .expect("the second process recorded B's turn");
    eprintln!("LN-RECORD: B's turn in the restarted host process returned: {turn}");
    let sent = servers.wire.login_calls();
    eprintln!(
        "LN-RECORD: requests the restarted process sent to the sign-in's server: {:?}",
        &sent[sent_before..]
    );
    assert_eq!(turn, format!("{:?}", answered(LOGIN_ANSWER)));
}

/// One host process of the restart row. Only
/// [`a_neighbour_sessions_turn_succeeds_after_the_host_process_restarts`]
/// starts it.
#[tokio::test]
#[ignore = "subprocess entrypoint: one host process of the restart row"]
async fn restart_row_host_process() {
    let phase = std::env::var(RESTART_PHASE_ENV).expect("only the restart row starts this process");
    let directory = PathBuf::from(std::env::var(RESTART_DIR_ENV).expect("the store directory"));
    let login_base = std::env::var(RESTART_LOGIN_BASE_ENV).expect("the sign-in's server");
    let backup_base = std::env::var(RESTART_BACKUP_BASE_ENV).expect("the backup's server");
    let credential_root = directory.join("credentials");
    let host = Host::over(
        &directory,
        "process_restart",
        &login_base,
        &backup_base,
        Arc::new(FileTokenStore::new(&credential_root)),
        Some(credential_root),
    );
    match phase.as_str() {
        "before" => {
            let b = a_leaves_the_sign_in(&host, Departure::Fallback).await;
            std::fs::write(directory.join(RESTART_SESSION_FILE), b.to_string())
                .expect("record B's session id");
        }
        "after" => {
            let b = SessionId::parse(
                &std::fs::read_to_string(directory.join(RESTART_SESSION_FILE))
                    .expect("B's session id from the first process"),
            )
            .expect("a session id");
            assert_eq!(
                host.stored_access_token().await.as_deref(),
                Some(FIRST_SIGN_IN),
                "control: the first process's sign-in is in the credential files"
            );
            host.record_lease("in the new process, before B is attached");
            let resumed = host.resume_session(&b).await;
            eprintln!("LN-RECORD: attaching B in the new process: {resumed:?}");
            let turn = match resumed {
                Ok(()) => host.turn(&b, "B's turn in the new process").await,
                Err(refusal) => Turn::Failed(format!("B was not attached: {refusal}")),
            };
            host.record_lease("in the new process, after B's turn");
            std::fs::write(directory.join(RESTART_TURN_FILE), format!("{turn:?}"))
                .expect("record B's turn");
        }
        other => panic!("unknown phase {other}"),
    }
}
