//! Rows for what a caller of the REST server is told when the GitHub
//! Copilot account behind a session needs a new sign-in.
//!
//! The answers are read as the HTTP response a client receives from the
//! server's own router: the status and the JSON body (`error`, `code`, and
//! `details` when the error has any).
//!
//! Two scenes:
//!
//! - **The built-in Copilot client** (`CopilotDoor`): the server's state as
//!   it composes it, with the Copilot runtime's HTTP transport replaced by
//!   scripted answers (`AgentFactory::with_scripted_copilot_answers_for_tests`,
//!   behind the facade's test-only feature `__meerkat-test-scripted-copilot`).
//!   Everything else of a session's client resolution is the product's own:
//!   the realm's binding, the stored sign-in, the Copilot runtime's
//!   resolution and mint, the routed client. No client is handed in.
//! - **A client that is handed in** (`AccountClient`): the server's own
//!   routes over a client whose answer to the cause hook the rows choose.
//!   That answer is built in one place, [`account_answer`].
//!
//! No row sends a request to a provider: every refused request is answered
//! before one, and the rows read that from the transport's request count.
//!
//! One answer was text only before these rows' fix and is typed now: the
//! provider-auth failure of a build (a create, and a message or a terminal
//! peer response to a stored session) keeps its HTTP status and code and
//! carries its data as `details`.
//! Every row keeps the realm state, the user configuration and the
//! credentials under its own temporary directory.

use super::*;
use axum::body::Body;
use http_body_util::BodyExt as _;
use meerkat_client::types::LlmStream;
use meerkat_client::{LlmClient, TestClient};
use meerkat_core::model_profile::capabilities::EffortLevel;
use tower::ServiceExt as _;

/// Bound on one request: it only turns a hang into a failure.
const DEADLINE: std::time::Duration = std::time::Duration::from_mins(1);

// ---------------------------------------------------------------------------
// What the caller receives
// ---------------------------------------------------------------------------

/// One `POST` through the server's router: the status and the JSON body.
async fn post(state: &AppState, uri: &str, body: Value) -> (StatusCode, Value) {
    let response = tokio::time::timeout(
        DEADLINE,
        router(state.clone()).oneshot(
            axum::http::Request::builder()
                .method("POST")
                .uri(uri)
                .header("content-type", "application/json")
                .body(Body::from(body.to_string()))
                .unwrap(),
        ),
    )
    .await
    .unwrap_or_else(|_| panic!("POST {uri} was not answered"))
    .unwrap();
    let status = response.status();
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    let payload = serde_json::from_slice(&bytes)
        .unwrap_or_else(|_| json!(String::from_utf8_lossy(&bytes).into_owned()));
    (status, payload)
}

/// A plain message to `session_id`: it names no level and no model.
async fn post_plain_message(state: &AppState, session_id: &SessionId) -> (StatusCode, Value) {
    post(
        state,
        &format!("/sessions/{session_id}/messages"),
        json!({"session_id": session_id.to_string(), "prompt": "a turn"}),
    )
    .await
}

/// The credential material of the Copilot scene: the stored sign-in's
/// token, every token the scripted exchange mints, and the credential
/// account's identifier. (The scene stores its sign-in; no device code
/// exists in it.)
const SOURCE_TOKEN: &str = "stub-source-token-do-not-print";
const MINTED_TOKENS: [&str; 3] = ["derived-one", "derived-two", "derived-three"];
const COPILOT_ACCOUNT: &str = "github_copilot_door_account";

/// The credential strings `document` contains, anywhere in its text.
fn credentials_named_in(document: &Value) -> Vec<&'static str> {
    let text = document.to_string();
    std::iter::once(SOURCE_TOKEN)
        .chain(MINTED_TOKENS)
        .chain(std::iter::once(COPILOT_ACCOUNT))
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
            "error": format!("failed for account {COPILOT_ACCOUNT}"),
            "code": "INTERNAL_ERROR",
            "details": {"nested": [{"bearer": "derived-two"}]},
        })),
        vec!["derived-two", COPILOT_ACCOUNT]
    );
    assert_eq!(
        credentials_named_in(&json!({"error": "failed", "code": "INTERNAL_ERROR"})),
        Vec::<&str>::new()
    );
}

/// The level refusal's typed details for a list that is not loaded, read
/// by their members: `(kind, reason, requested, retryable, cause)`.
fn refusal_facts(payload: &Value) -> (Value, Value, Value, Value, Option<Value>) {
    let details = &payload["details"];
    let refusal = &details["reasoning_effort_refusal"];
    (
        details["kind"].clone(),
        refusal["reason"].clone(),
        refusal["requested"].clone(),
        details["retryable"].clone(),
        refusal.get("cause").cloned(),
    )
}

/// The refusal that tells the caller to sign in again: HTTP 400
/// `INVALID_PARAMS`, the typed refusal with the cause
/// `new_sign_in_required`, not retryable, and words that say what to do.
#[track_caller]
fn assert_refused_for_a_new_sign_in(scene: &str, answer: &(StatusCode, Value)) {
    let (status, payload) = answer;
    assert_eq!(*status, StatusCode::BAD_REQUEST, "{scene}: {payload}");
    assert_eq!(payload["code"], "INVALID_PARAMS", "{scene}: {payload}");
    assert_eq!(
        refusal_facts(payload),
        (
            json!("reasoning_effort_refused"),
            json!("supported_levels_unavailable"),
            json!("high"),
            json!(false),
            Some(json!("new_sign_in_required")),
        ),
        "{scene}: {payload}"
    );
    let text = payload["error"].as_str().unwrap_or_default();
    assert!(
        text.ends_with("Sign in again before making a new request."),
        "{scene}: the words say to sign in again: {payload}"
    );
    assert!(
        !text.contains("try again once it is"),
        "{scene}: the words do not say to try again: {payload}"
    );
    assert_names_no_credential(scene, payload);
}

/// The refusal without a cause, as released: HTTP 400 `INVALID_PARAMS`,
/// the typed refusal with no `cause` member (and no `not_before`),
/// retryable as the reason alone decides, and the released words.
#[track_caller]
fn assert_refused_without_a_cause(scene: &str, answer: &(StatusCode, Value)) {
    let (status, payload) = answer;
    assert_eq!(*status, StatusCode::BAD_REQUEST, "{scene}: {payload}");
    assert_eq!(payload["code"], "INVALID_PARAMS", "{scene}: {payload}");
    assert_eq!(
        refusal_facts(payload),
        (
            json!("reasoning_effort_refused"),
            json!("supported_levels_unavailable"),
            json!("high"),
            json!(true),
            None,
        ),
        "{scene}: {payload}"
    );
    assert_eq!(
        payload["details"]["reasoning_effort_refusal"].get("not_before"),
        None,
        "{scene}: {payload}"
    );
    let text = payload["error"].as_str().unwrap_or_default();
    assert!(
        text.ends_with("the account's model list is not loaded; try again once it is"),
        "{scene}: the released words: {payload}"
    );
    assert_names_no_credential(scene, payload);
}

/// The typed provider-auth failure in `payload`: the session error's own
/// data as `details` (`cause: "provider_auth"`). No REST request builds a
/// client inside a turn, so a turn's error is no second place for it.
fn typed_provider_auth_failure(payload: &Value) -> Option<&Value> {
    let details = payload.get("details")?;
    (details.get("cause") == Some(&json!("provider_auth"))).then_some(details)
}

/// The answer carries the typed provider-auth failure that asks for a new
/// sign-in, all six members of it (`cause`, `kind: "user_reauth_required"`,
/// the provider, the realm and binding the session names, and the build
/// failure's cause), and no level refusal: the caller reads what to do from
/// typed members, never from the text.
#[track_caller]
fn assert_the_typed_sign_in_failure(scene: &str, answer: &(StatusCode, Value)) {
    let (status, payload) = answer;
    let failure = typed_provider_auth_failure(payload).unwrap_or_else(|| {
        panic!("{scene}: the sign-in failure is not typed data: {status} {payload}")
    });
    assert_eq!(
        failure,
        &json!({
            "cause": "provider_auth",
            "kind": "user_reauth_required",
            "provider": "openai",
            "realm_id": COPILOT_REALM,
            "binding_id": COPILOT_BINDING,
            "agent_build_failure_cause": "LlmIdentityUnresolvable",
        }),
        "{scene}: {status} {payload}"
    );
    assert_eq!(
        payload["details"].get("reasoning_effort_refusal"),
        None,
        "{scene}: a sign-in failure is not a refused level: {payload}"
    );
    assert_names_no_credential(scene, payload);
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

/// A REST server state whose sessions are built by its own factory, which
/// resolves a GitHub Copilot device sign-in through the product's own path.
/// Only the Copilot runtime's HTTP transport is replaced.
///
/// The script, in the order the scene asks for it:
/// 1. a token and a model list that states the model's levels (the first
///    sign-in: sessions are built on it);
/// 2. a token whose listing is unavailable, twice (the second sign-in: the
///    account serves without a list);
/// 3. a token whose listing asks for an action on the account (the third
///    sign-in: it needs a new one);
/// 4. after that every request is answered with the account action.
struct CopilotDoor {
    _temp: TempDir,
    state: AppState,
    requests: Arc<dyn Fn() -> u64 + Send + Sync>,
    identity: meerkat_core::AuthCredentialIdentity,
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
        let temp = TempDir::new().unwrap();
        let instance_root = temp.path().to_path_buf();
        let mut bootstrap = RuntimeBootstrap::default();
        bootstrap.realm.state_root = Some(instance_root.join("realms"));
        bootstrap.context.context_root = Some(instance_root.clone());
        bootstrap.context.user_config_root = Some(instance_root.join("user"));
        let requests_slot = Arc::new(std::sync::Mutex::new(None));
        let mut state = AppState::load_from_with_bootstrap_confinement_and_factory(
            instance_root.clone(),
            bootstrap,
            false,
            test_credential_store(&instance_root),
            None,
            {
                let requests_slot = Arc::clone(&requests_slot);
                move |factory| {
                    // The account's clock stands still: its next listing
                    // is never due inside a row, so a refused run asks the
                    // account nothing.
                    let (factory, requests) = factory
                        .with_scripted_copilot_clock_for_tests(frozen_clock())
                        .with_scripted_copilot_answers_for_tests(answers);
                    *requests_slot.lock().unwrap() = Some(requests);
                    factory
                }
            },
        )
        .await
        .expect("the server state loads");
        let requests = requests_slot
            .lock()
            .unwrap()
            .take()
            .expect("the state's factory was finished with the scripted transport");
        // The webhook routes ask for no secret, whatever the host's
        // environment holds: a row sends none.
        state.webhook_auth = crate::webhook::WebhookAuth::None;

        // The realm's Copilot device sign-in route for the OpenAI family,
        // written through the server's own config runtime.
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
        let mut config = state
            .config_runtime
            .get()
            .await
            .expect("the server's config reads")
            .config;
        config.realm.insert(COPILOT_REALM.into(), section);
        state
            .config_runtime
            .set(config, None)
            .await
            .expect("the realm's binding is written");

        let door = Self {
            _temp: temp,
            state,
            requests,
            identity: meerkat_core::AuthCredentialIdentity::Account(
                meerkat_core::CredentialAccountRef {
                    realm: meerkat_core::RealmId::parse(COPILOT_REALM).expect("valid realm"),
                    account,
                },
            ),
        };
        door.sign_in().await;
        door
    }

    /// As a login does: the sign-in is stored in the server's credential
    /// store and published to its auth lease, by the function the server's
    /// own login completion calls.
    async fn sign_in(&self) {
        let tokens = meerkat_providers::auth_store::PersistedTokens {
            auth_mode: meerkat_providers::auth_store::PersistedAuthMode::GithubCopilotOauth,
            primary_secret: Some(SOURCE_TOKEN.to_string()),
            refresh_token: None,
            id_token: None,
            expires_at: None,
            last_refresh: Some(chrono::Utc::now()),
            scopes: vec!["read:user".to_string()],
            account_id: None,
            metadata: Value::Null,
        };
        meerkat_providers::browser_login::save_tokens_and_publish_lifecycle(
            self.state.provider_auth_persistence.clone(),
            self.state.auth_lease.clone(),
            self.identity.clone(),
            tokens,
        )
        .await
        .expect("the sign-in is stored and published");
    }

    fn phase(&self) -> Option<meerkat_core::handles::AuthLeasePhase> {
        self.state
            .auth_lease
            .snapshot(&meerkat_core::handles::LeaseKey::from_credential_identity(
                &self.identity,
            ))
            .phase
    }

    /// A session built and live at `high`, with no turn run: nothing is
    /// sent to a provider.
    async fn live_session_at_high(&self) -> SessionId {
        let pre_session = Session::new();
        let session_id = pre_session.id().clone();
        let bindings = self
            .state
            .runtime_adapter
            .prepare_bindings(session_id.clone())
            .await
            .expect("runtime bindings should prepare");
        let created = self
            .state
            .session_service
            .create_session(meerkat_core::service::CreateSessionRequest {
                injected_context: Vec::new(),
                model: COPILOT_MODEL.to_string(),
                prompt: "deferred".to_string().into(),
                system_prompt: meerkat::SystemPromptOverride::Inherit,
                max_tokens: Some(self.state.max_tokens),
                event_tx: None,
                initial_turn: InitialTurnPolicy::Defer,
                deferred_prompt_policy: DeferredPromptPolicy::Discard,
                build: Some(SessionBuildOptions {
                    provider: Some(Provider::OpenAI),
                    auth_binding: Some(meerkat_core::AuthBindingRef {
                        realm: meerkat_core::RealmId::parse(COPILOT_REALM).expect("valid realm"),
                        binding: meerkat_core::BindingId::parse(COPILOT_BINDING)
                            .expect("valid binding"),
                        profile: None,
                        origin: meerkat_core::connection::BindingOrigin::Configured,
                    }),
                    provider_params: Some(
                        meerkat_core::lifecycle::run_primitive::ProviderParamsOverride {
                            reasoning_effort: Some(EffortLevel::High),
                            ..Default::default()
                        },
                    ),
                    resume_session: Some(pre_session),
                    override_image_generation: meerkat_core::ToolCategoryOverride::Disable,
                    runtime_build_mode: meerkat_core::RuntimeBuildMode::SessionOwned(bindings),
                    ..Default::default()
                }),
                labels: None,
            })
            .await
            .unwrap_or_else(|error| {
                panic!("a session builds on the account's loaded list: {error:?}")
            });
        assert_eq!(created.session_id, session_id);
        session_id
    }

    /// The session is stored and no longer live, with no runtime
    /// registration: its next message rebuilds it.
    async fn store_and_drop(&self, session_id: &SessionId) {
        self.state
            .session_service
            .discard_live_session(session_id)
            .await
            .expect("the session is stored and no longer live");
        unregister_rest_runtime_session_until_terminal_for_test(&self.state, session_id).await;
    }

    /// A `POST /sessions` at `high` on the account, as its caller sends it.
    async fn create_at_high(&self) -> (StatusCode, Value) {
        post(
            &self.state,
            "/sessions",
            json!({
                "prompt": "Reply briefly.",
                "model": COPILOT_MODEL,
                "provider": "openai",
                "auth_binding": {"realm": COPILOT_REALM, "binding": COPILOT_BINDING},
                "reasoning_effort": "high"
            }),
        )
        .await
    }
}

/// The door, on an account that loses its list and then needs a new
/// sign-in, by the listing's own answers.
///
/// - While the account serves without a list (its lease admits the
///   sign-in), a level is refused with no cause, as released: a create at a
///   level, and a plain message to a live session that holds one.
/// - Once the listing asked for an action on the account (the lease
///   requires a new sign-in), a plain message to the live session is
///   refused with the cause `new_sign_in_required`, not retryable, and is
///   told to sign in again: the session's client exists and its account has
///   no list to read.
///
/// No request is sent for a refused level, and no answer names credential
/// material.
#[tokio::test]
async fn copilot_door_a_refused_level_names_the_new_sign_in_only_when_the_lease_requires_one() {
    let door = CopilotDoor::open().await;
    let session_id = door.live_session_at_high().await;
    assert_eq!(
        (door.requests)(),
        2,
        "one mint and its listing serve the build on the first sign-in"
    );

    // The second sign-in: its listing is unavailable, so the account serves
    // without a list. The create's own build makes the mint and the
    // listings.
    door.sign_in().await;
    let create = door.create_at_high().await;
    println!("REST DOOR [create, no list, lease admits] {create:?}");
    assert_eq!((door.requests)(), 5, "a mint and two failed listings");
    assert_eq!(
        door.phase(),
        Some(meerkat_core::handles::AuthLeasePhase::Valid),
        "the lease admits the sign-in"
    );
    assert_refused_without_a_cause("create, no list", &create);
    assert_eq!(
        (
            create.1["details"].get("session_id"),
            create.1["details"].get("session_created")
        ),
        (None, None),
        "the build refused the level before a session was created: {create:?}"
    );

    let message = post_plain_message(&door.state, &session_id).await;
    println!("REST DOOR [plain message, no list, lease admits] {message:?}");
    assert_refused_without_a_cause("plain message, no list", &message);
    assert_eq!((door.requests)(), 5, "no request for a refused level");

    // The third sign-in: its listing asks for an action on the account. The
    // create's own build makes the mint and the listing; its answer is the
    // sign-in failure (the row below reads it).
    door.sign_in().await;
    let _ = door.create_at_high().await;
    assert_eq!((door.requests)(), 7, "a mint and its listing");
    assert_eq!(
        door.phase(),
        Some(meerkat_core::handles::AuthLeasePhase::ReauthRequired),
        "the listing's answer marked the sign-in"
    );

    let message = post_plain_message(&door.state, &session_id).await;
    println!("REST DOOR [plain message, new sign-in required] {message:?}");
    assert_refused_for_a_new_sign_in("plain message, new sign-in required", &message);
    assert_eq!((door.requests)(), 7, "no request for a refused level");
}

/// What the door answers where no client exists yet on an account that
/// needs a new sign-in, by scene: a create (its session's build resolves
/// the binding), a message to a stored session that is not live (the
/// server rebuilds it), plain and with a level, and a terminal peer
/// response to such a session (the one webhook route that wakes its
/// session: the attach rebuilds it). Each fails at the client's build,
/// before a level is judged.
///
/// The witnesses are the walk's, not a row's: the requests the account was
/// sent and the lease's phase. No request is sent on a marked sign-in.
async fn answers_without_a_client() -> [(&'static str, (StatusCode, Value)); 4] {
    let door = CopilotDoor::open().await;
    let holds_high = door.live_session_at_high().await;
    let named_level = door.live_session_at_high().await;
    let woken = door.live_session_at_high().await;
    assert_eq!(
        (door.requests)(),
        2,
        "one mint and its listing serve every build on the first sign-in"
    );
    for session_id in [&holds_high, &named_level, &woken] {
        door.store_and_drop(session_id).await;
    }

    // The account loses its list (the second sign-in's listing is
    // unavailable) and then needs a new sign-in (the third sign-in's
    // listing asks for an action on the account).
    door.sign_in().await;
    let _ = door.create_at_high().await;
    assert_eq!((door.requests)(), 5, "a mint and two failed listings");
    door.sign_in().await;

    let create = door.create_at_high().await;
    println!("REST DOOR [create, new sign-in required] {create:?}");
    assert_eq!((door.requests)(), 7, "a mint and its listing");
    assert_eq!(
        door.phase(),
        Some(meerkat_core::handles::AuthLeasePhase::ReauthRequired),
        "the listing's answer marked the sign-in"
    );

    let plain = post_plain_message(&door.state, &holds_high).await;
    println!("REST DOOR [stored session, plain message, new sign-in required] {plain:?}");
    let with_a_level = post(
        &door.state,
        &format!("/sessions/{named_level}/messages"),
        json!({
            "session_id": named_level.to_string(),
            "prompt": "a turn at another level",
            "reasoning_effort": "low"
        }),
    )
    .await;
    println!(
        "REST DOOR [stored session, message names a level, new sign-in required] \
         {with_a_level:?}"
    );
    let peer_response = post(
        &door.state,
        &format!("/sessions/{woken}/peer-response-terminal"),
        json!({
            "peer_id": "00000000-0000-4000-8000-000000000161",
            "request_id": "00000000-0000-4000-8000-000000000162",
            "status": "completed",
            "result": {"answer": "done"}
        }),
    )
    .await;
    println!(
        "REST DOOR [stored session, terminal peer response, new sign-in required] \
         {peer_response:?}"
    );
    assert_eq!((door.requests)(), 7, "no request on a marked sign-in");

    [
        ("create, new sign-in required", create),
        ("stored session, plain message, new sign-in required", plain),
        (
            "stored session, message names a level, new sign-in required",
            with_a_level,
        ),
        (
            "stored session, terminal peer response, new sign-in required",
            peer_response,
        ),
    ]
}

/// No answer of a build without a client names credential material: not
/// the stored sign-in's token, not a token the exchange minted, not the
/// credential account's identifier. Each is an error answer, and none is
/// the refused-level answer (the typed members are the row below).
#[tokio::test]
async fn copilot_door_no_answer_of_a_build_without_a_client_names_credential_material() {
    for (scene, (status, payload)) in answers_without_a_client().await {
        assert!(
            status.is_client_error() || status.is_server_error(),
            "{scene}: {status} {payload}"
        );
        assert_ne!(
            payload["details"]["kind"], "reasoning_effort_refused",
            "{scene}: a sign-in failure is not a refused level: {payload}"
        );
        assert_names_no_credential(scene, &payload);
    }
}

/// Where no client exists yet on an account that needs a new sign-in, the
/// door answers the typed provider-auth failure as `details`
/// (`cause: "provider_auth"`, `kind: "user_reauth_required"`, the provider,
/// the realm, the binding and the build failure's cause: six members), as
/// JSON-RPC answers it, never the failure as
/// text only. Each path keeps the HTTP status, the code and the text it
/// always answered this failure with:
/// - a create: HTTP 500 `AGENT_ERROR`;
/// - a plain message to a stored session (the attach rebuilds it): HTTP
///   500 `INTERNAL_ERROR`;
/// - a message that names a level to a stored session (the rebuild): HTTP
///   500 `INTERNAL_ERROR`;
/// - a terminal peer response to a stored session
///   (`/peer-response-terminal`, whose attach rebuilds it as the plain
///   message's does): HTTP 500 `INTERNAL_ERROR`.
///
/// Before the fix all four were answered with that text only, the kind
/// inside the text and no `details`.
#[tokio::test]
async fn copilot_door_a_build_without_a_client_answers_the_typed_sign_in_failure() {
    // The failure's own sentence, and each path's released code and text.
    const FAILURE: &str = "provider authentication failed: provider=openai \
                           kind=user_reauth_required binding=global/copilot_openai";
    let released = [
        ("AGENT_ERROR", FAILURE.to_string()),
        (
            "INTERNAL_ERROR",
            format!("failed to attach REST runtime executor: Internal error: {FAILURE}"),
        ),
        (
            "INTERNAL_ERROR",
            format!("Failed to rebuild session: {FAILURE}"),
        ),
        (
            "INTERNAL_ERROR",
            format!("failed to attach REST runtime executor: Internal error: {FAILURE}"),
        ),
    ];
    for ((scene, answer), (code, text)) in
        answers_without_a_client().await.into_iter().zip(released)
    {
        assert_the_typed_sign_in_failure(scene, &answer);
        assert_eq!(
            (
                answer.0,
                answer.1["code"].as_str(),
                answer.1["error"].as_str()
            ),
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Some(code),
                Some(text.as_str())
            ),
            "{scene}: the status, the code and the text this path always answered: \
             {answer:?}"
        );
    }
}

/// A create at a level while the provider refuses the account's token
/// exchange without naming a reason (HTTP 403, an empty body, no header:
/// neither a rate limit nor an action on the account). The level cannot be
/// checked, and the create is answered with the level refusal's own data:
/// HTTP 400 `INVALID_PARAMS`, the cause
/// `token_exchange_refused`, retryable, and words that end with what to do
/// in both directions. Nobody is told that they must sign in: the sign-in
/// stays valid. (The MCP server answers the same call with the typed
/// provider-auth failure and `detail: "token_exchange_refused"`; its row is
/// in that crate.)
#[tokio::test]
async fn copilot_door_a_create_at_a_level_during_an_unexplained_exchange_refusal_says_what_to_do() {
    let door =
        CopilotDoor::open_scripted(std::iter::repeat_n((403_u16, Value::Null), 4).collect()).await;
    let answer = door.create_at_high().await;
    let (status, payload) = &answer;
    let scene = "create at a level, the exchange refused without a reason";
    assert_eq!(*status, StatusCode::BAD_REQUEST, "{scene}: {payload}");
    assert_eq!(payload["code"], "INVALID_PARAMS", "{scene}: {payload}");
    assert_eq!(
        refusal_facts(payload),
        (
            json!("reasoning_effort_refused"),
            json!("supported_levels_unavailable"),
            json!("high"),
            json!(true),
            Some(json!("token_exchange_refused")),
        ),
        "{scene}: {payload}"
    );
    let text = payload["error"].as_str().unwrap_or_default();
    assert!(
        text.ends_with(
            "The provider refused the account's token exchange and named neither a rate \
             limit nor an action on the account: try again, and if it is refused again, sign \
             in again or check the account's access."
        ),
        "{scene}: the words say what to do in both directions: {payload}"
    );
    assert_eq!(
        typed_provider_auth_failure(payload),
        None,
        "{scene}: the level refusal, not a build's provider-auth failure: {payload}"
    );
    assert_names_no_credential(scene, payload);
    assert_eq!(
        door.phase(),
        Some(meerkat_core::handles::AuthLeasePhase::Valid),
        "{scene}: the sign-in stays valid"
    );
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

/// A create that names a catalog model the account's list does not hold is
/// the caller's choice of model: HTTP 400 `INVALID_PARAMS`, and `details`
/// is the typed refusal whole (`kind: "account_model_refused"`, not
/// retryable, the reason `not_offered`, the model, the route's provider and
/// binding, and the ids the account offers as the list states them). The
/// caller reads it from typed members, never from the text.
///
/// The session is not built: the account was asked for one token and one
/// listing and nothing else. The answer names no credential material.
#[tokio::test]
async fn copilot_door_a_create_for_a_model_the_account_does_not_serve_is_the_callers_input() {
    let door = CopilotDoor::open_scripted(an_account_that_lists_another_model()).await;
    let answer = post(
        &door.state,
        "/sessions",
        json!({
            "prompt": "Reply briefly.",
            "model": COPILOT_MODEL,
            "provider": "openai",
            "auth_binding": {"realm": COPILOT_REALM, "binding": COPILOT_BINDING}
        }),
    )
    .await;
    println!("REST DOOR [create, a model the account does not serve] {answer:?}");
    let (status, payload) = &answer;
    assert_eq!(
        (*status, payload["code"].as_str()),
        (StatusCode::BAD_REQUEST, Some("INVALID_PARAMS")),
        "{payload}"
    );
    assert_eq!(
        payload["details"],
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
        "{payload}"
    );
    assert_eq!(
        (door.requests)(),
        2,
        "one mint and its listing: nothing was built and nothing else was asked"
    );
    assert_names_no_credential("create, a model the account does not serve", payload);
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
            account: if self.list_loaded.load(AtomicOrdering::SeqCst) {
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
        self.asks.fetch_add(1, AtomicOrdering::SeqCst);
        self.held.clone()
    }

    fn project_replay_messages(
        &self,
        messages: &[meerkat_core::Message],
    ) -> Result<Vec<meerkat_core::Message>, LlmError> {
        Ok(messages.to_vec())
    }

    fn stream<'a>(&'a self, request: &'a LlmRequest) -> LlmStream<'a> {
        self.requests.fetch_add(1, AtomicOrdering::SeqCst);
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

async fn state_on(temp: &TempDir, client: Arc<AccountClient>) -> AppState {
    let mut state = AppState::load_from(temp.path().to_path_buf())
        .await
        .expect("the server state loads");
    state.llm_client_override = Some(client);
    state
}

async fn create_at_high_on_the_account_client(state: &AppState) -> (StatusCode, Value) {
    post(
        state,
        "/sessions",
        json!({
            "prompt": "Reply briefly.",
            "model": ACCOUNT_CLIENT_MODEL,
            "reasoning_effort": "high"
        }),
    )
    .await
}

/// A plain message to a live session that holds a level, on an account
/// whose list was lost after the session was built: the turn is refused
/// before a provider request, with what the session's client answers when
/// it is asked. A client that names the new sign-in gives the cause,
/// `retryable: false` and the words that say to sign in again; a client
/// that names nothing gives the released answer exactly.
#[tokio::test]
async fn a_message_refused_at_a_held_level_answers_the_clients_cause() {
    for needs_a_new_sign_in in [true, false] {
        let scene = if needs_a_new_sign_in {
            "the client names the new sign-in"
        } else {
            "the client names no cause"
        };
        let temp = TempDir::new().unwrap();
        let client = AccountClient::new(true, account_answer(needs_a_new_sign_in));
        let state = state_on(&temp, Arc::clone(&client)).await;
        let (status, created) = create_at_high_on_the_account_client(&state).await;
        assert_eq!(
            status,
            StatusCode::OK,
            "{scene}: a create at a level the list states is served: {created}"
        );
        let session_id = SessionId::parse(
            created["session_id"]
                .as_str()
                .expect("the create names its session"),
        )
        .expect("a session id");
        assert_eq!(
            (
                client.requests.load(AtomicOrdering::SeqCst),
                client.asks.load(AtomicOrdering::SeqCst)
            ),
            (1, 0),
            "{scene}: the first turn ran, and nothing was refused"
        );

        client.list_loaded.store(false, AtomicOrdering::SeqCst);
        let answer = post_plain_message(&state, &session_id).await;
        println!("REST DOOR [handed-in client, message, {scene}] {answer:?}");
        if needs_a_new_sign_in {
            assert_refused_for_a_new_sign_in(scene, &answer);
        } else {
            assert_refused_without_a_cause(scene, &answer);
            // The released answer, whole: the details a 0.9.19 caller reads.
            assert_eq!(
                answer.1["details"],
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
            client.asks.load(AtomicOrdering::SeqCst) >= 1,
            "{scene}: the session's client was asked"
        );
        assert_eq!(
            client.requests.load(AtomicOrdering::SeqCst),
            1,
            "{scene}: no provider request for a refused level"
        );
    }
}
