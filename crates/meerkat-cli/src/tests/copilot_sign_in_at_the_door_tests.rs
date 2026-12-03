//! Rows for what a caller of `rkat run` is told when the GitHub Copilot
//! account behind a session needs a new sign-in.
//!
//! The answers are read as what a failed `rkat run --output json` gives its
//! caller, built by the command's own reporting (`exit_status`): the exit
//! status, the line on stderr, and the failure document on stdout.
//!
//! The rows run a session the way `run_agent` builds and runs one, over the
//! CLI's own runtime-backed composition: a deferred create under the
//! session's runtime bindings, whose failure becomes the command's through
//! `session_err_to_anyhow`; the CLI runtime executor; the prompt through
//! the runtime; and its completion through
//! `completion_outcome_to_cli_runtime_turn_result`. `run_agent` itself is
//! not called: it composes its own factory and takes none.
//!
//! Two scenes:
//!
//! - **The built-in Copilot client** (`CopilotCli`): the composition's
//!   factory resolves a GitHub Copilot device sign-in through the product's
//!   own path (the realm's binding, the stored sign-in, the Copilot
//!   runtime's resolution and mint, the routed client). Only the Copilot
//!   runtime's HTTP transport is replaced, by scripted answers
//!   (`AgentFactory::with_scripted_copilot_answers_for_tests`, behind the
//!   facade's test-only feature `__meerkat-test-scripted-copilot`). No
//!   client is handed in.
//! - **A client that is handed in** (`AccountClient`): the same run over a
//!   client whose answer to the cause hook the rows choose. That answer is
//!   built in one place, [`account_answer`].
//!
//! No row sends a request to a provider: every refused request is answered
//! before one, and the rows read that from the transport's request count.

use super::*;
use meerkat_client::TestClient;
use meerkat_client::types::LlmStream;
use meerkat_core::model_profile::capabilities::EffortLevel;
use serde_json::{Value, json};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

/// Bound on one step of a row: it only turns a hang into a failure.
const DEADLINE: std::time::Duration = std::time::Duration::from_mins(1);
/// The realm every row's command runs in.
const REALM: &str = "cli-sign-in-door";

// ---------------------------------------------------------------------------
// What the caller receives
// ---------------------------------------------------------------------------

/// What a failed `rkat run --output json` gives its caller, as `main`
/// reports it (`exit_status::report_failure`): the exit status, the line on
/// stderr, and the failure document on stdout.
fn failed_command(error: &anyhow::Error) -> Value {
    json!({
        "exit_status": exit_status::failure_exit_status(error),
        "stderr": format!("Error: {error}"),
        "stdout": exit_status::failure_document(error),
    })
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

/// The whole output names no token and no account identifier.
#[track_caller]
fn assert_names_no_credential(scene: &str, output: &Value) {
    assert_eq!(
        credentials_named_in(output),
        Vec::<&str>::new(),
        "{scene}: the output names credential material: {output}"
    );
}

/// The check above reads the whole output: a credential in any member, at
/// any depth, is found.
#[test]
fn the_credential_scan_reads_the_whole_output() {
    assert_eq!(
        credentials_named_in(&json!({
            "exit_status": 1,
            "stderr": format!("Error: failed for account {COPILOT_ACCOUNT}"),
            "stdout": {"error": {"details": {"nested": [{"bearer": "derived-two"}]}}},
        })),
        vec!["derived-two", COPILOT_ACCOUNT]
    );
    assert_eq!(
        credentials_named_in(&json!({"exit_status": 1, "stderr": "Error: failed"})),
        Vec::<&str>::new()
    );
}

/// The level refusal's typed details for a list that is not loaded, read
/// by their members: `(kind, reason, requested, retryable, cause)`.
fn refusal_facts(output: &Value) -> (Value, Value, Value, Value, Option<Value>) {
    let details = &output["stdout"]["error"]["details"];
    let refusal = &details["reasoning_effort_refusal"];
    (
        details["kind"].clone(),
        refusal["reason"].clone(),
        refusal["requested"].clone(),
        details["retryable"].clone(),
        refusal.get("cause").cloned(),
    )
}

/// The refusal that tells the caller to sign in again: exit status 2, an
/// `INVALID_PARAMS` document with the typed refusal and the cause
/// `new_sign_in_required`, not retryable, and words (the same on stderr and
/// in the document) that say what to do.
#[track_caller]
fn assert_refused_for_a_new_sign_in(scene: &str, output: &Value) {
    assert_eq!(output["exit_status"], 2, "{scene}: {output}");
    assert_eq!(
        output["stdout"]["error"]["code"], "INVALID_PARAMS",
        "{scene}: {output}"
    );
    assert_eq!(
        refusal_facts(output),
        (
            json!("reasoning_effort_refused"),
            json!("supported_levels_unavailable"),
            json!("high"),
            json!(false),
            Some(json!("new_sign_in_required")),
        ),
        "{scene}: {output}"
    );
    for text in [&output["stderr"], &output["stdout"]["error"]["message"]] {
        let text = text.as_str().unwrap_or_default();
        assert!(
            text.ends_with("Sign in again before making a new request."),
            "{scene}: the words say to sign in again: {output}"
        );
        assert!(
            !text.contains("try again once it is"),
            "{scene}: the words do not say to try again: {output}"
        );
    }
    assert_names_no_credential(scene, output);
}

/// The refusal without a cause, as released: exit status 2, an
/// `INVALID_PARAMS` document with the typed refusal and no `cause` member
/// (and no `not_before`), retryable as the reason alone decides, and the
/// released words.
#[track_caller]
fn assert_refused_without_a_cause(scene: &str, output: &Value) {
    assert_eq!(output["exit_status"], 2, "{scene}: {output}");
    assert_eq!(
        output["stdout"]["error"]["code"], "INVALID_PARAMS",
        "{scene}: {output}"
    );
    assert_eq!(
        refusal_facts(output),
        (
            json!("reasoning_effort_refused"),
            json!("supported_levels_unavailable"),
            json!("high"),
            json!(true),
            None,
        ),
        "{scene}: {output}"
    );
    assert_eq!(
        output["stdout"]["error"]["details"]["reasoning_effort_refusal"].get("not_before"),
        None,
        "{scene}: {output}"
    );
    for text in [&output["stderr"], &output["stdout"]["error"]["message"]] {
        assert!(
            text.as_str()
                .unwrap_or_default()
                .ends_with("the account's model list is not loaded; try again once it is"),
            "{scene}: the released words: {output}"
        );
    }
    assert_names_no_credential(scene, output);
}

/// The typed provider-auth failure in `output`'s failure document: the
/// session error's own data as `details` (`cause: "provider_auth"`). A
/// failed turn's document has no such data (see
/// `copilot_cli_a_build_without_a_client_prints_the_typed_sign_in_failure`).
fn typed_provider_auth_failure(output: &Value) -> Option<&Value> {
    let details = output.pointer("/stdout/error/details")?;
    (details.get("cause") == Some(&json!("provider_auth"))).then_some(details)
}

/// The output carries the typed provider-auth failure that asks for a new
/// sign-in (`kind: "user_reauth_required"`, the provider, and the realm and
/// binding the session names), exits 1, and carries no level refusal: the
/// caller reads what to do from typed members, never from the text.
#[track_caller]
fn assert_the_typed_sign_in_failure(scene: &str, output: &Value) {
    let failure = typed_provider_auth_failure(output)
        .unwrap_or_else(|| panic!("{scene}: the sign-in failure is not typed data: {output}"));
    assert_eq!(
        (
            failure.get("kind"),
            failure.get("provider"),
            failure.get("realm_id"),
            failure.get("binding_id"),
        ),
        (
            Some(&json!("user_reauth_required")),
            Some(&json!("openai")),
            Some(&json!(COPILOT_REALM)),
            Some(&json!(COPILOT_BINDING)),
        ),
        "{scene}: {output}"
    );
    assert_eq!(output["exit_status"], 1, "{scene}: {output}");
    assert_eq!(
        output.pointer("/stdout/error/details/reasoning_effort_refusal"),
        None,
        "{scene}: a sign-in failure is not a refused level: {output}"
    );
    assert_names_no_credential(scene, output);
}

// ---------------------------------------------------------------------------
// `rkat run`, as `run_agent` builds and runs a session
// ---------------------------------------------------------------------------

/// The CLI's runtime-backed composition over `factory` and `config`, as
/// `rkat run` composes it over its realm's stores.
struct CliRun {
    service: Arc<meerkat::PersistentSessionService<FactoryAgentBuilder>>,
    runtime_adapter: Arc<meerkat_runtime::MeerkatMachine>,
}

impl CliRun {
    fn compose(temp: &tempfile::TempDir, factory: AgentFactory, config: Config) -> Self {
        let store = sqlite_session_store(temp);
        let persistence = PersistenceBundle::new(
            Arc::clone(&store),
            Arc::new(meerkat_runtime::InMemoryRuntimeStore::new()),
            Arc::new(meerkat_store::MemoryBlobStore::default()),
        )
        .expect("construct runtime authority");
        let (service, runtime_adapter) = build_cli_runtime_backed_service_with_defaults(
            factory.session_store(store).builtins(false).shell(false),
            config,
            persistence,
            temp.path().join("config_state.json"),
            None,
            None,
            None,
        )
        .expect("compose the CLI runtime-backed service");
        Self {
            service,
            runtime_adapter,
        }
    }

    /// The command's build: a deferred create under the session's own
    /// runtime bindings, then the CLI runtime executor. A failed build is
    /// the command's failure, through `session_err_to_anyhow`.
    async fn build(&self, model: &str, build: SessionBuildOptions) -> anyhow::Result<SessionId> {
        let session = Session::new();
        let session_id = session.id().clone();
        let bindings = self
            .runtime_adapter
            .prepare_bindings(session_id.clone())
            .await
            .expect("prepare the session's runtime bindings");
        self.service
            .create_session(CreateSessionRequest {
                injected_context: Vec::new(),
                model: model.to_string(),
                prompt: "Reply briefly.".to_string().into(),
                system_prompt: meerkat::SystemPromptOverride::Inherit,
                max_tokens: Some(32),
                event_tx: None,
                initial_turn: meerkat_core::service::InitialTurnPolicy::Defer,
                deferred_prompt_policy: DeferredPromptPolicy::Discard,
                build: Some(SessionBuildOptions {
                    resume_session: Some(session),
                    resume_session_intent: meerkat_core::SessionBuildIntent::Mint,
                    runtime_build_mode: meerkat_core::RuntimeBuildMode::SessionOwned(bindings),
                    override_image_generation: meerkat_core::ToolCategoryOverride::Disable,
                    ..build
                }),
                labels: None,
            })
            .await
            .map_err(session_err_to_anyhow)?;
        let publication_actor_witness = self
            .service
            .live_session_actor_witness(&session_id)
            .await
            .expect("the created session has a live actor");
        let executor = Box::new(CliRuntimeExecutor {
            stated_first_dispatch: meerkat::surface::StatedRunFirstDispatch::default(),
            service: Arc::clone(&self.service) as Arc<dyn meerkat_core::service::SessionService>,
            persistent_service: Some(Arc::clone(&self.service)),
            publication_actor_witness: Some(publication_actor_witness),
            session_id: session_id.clone(),
            runtime_adapter: Arc::clone(&self.runtime_adapter),
            workgraph_service: None,
            event_tx: None,
        });
        self.runtime_adapter
            .register_session_with_executor(session_id.clone(), executor)
            .await
            .expect("the CLI runtime executor registers");
        Ok(session_id)
    }

    /// The command's turn: the prompt through the runtime, and its
    /// completion as the command's result.
    async fn turn(&self, session_id: &SessionId) -> anyhow::Result<CliRuntimeTurnResult> {
        let completion = admit_cli_prompt(
            &self.runtime_adapter,
            session_id,
            "Reply briefly.",
            "the command's prompt",
        )
        .await;
        let outcome = tokio::time::timeout(DEADLINE, completion.wait())
            .await
            .expect("the prompt's completion arrives")
            .expect("the completion waiter answers");
        completion_outcome_to_cli_runtime_turn_result(
            outcome,
            session_id,
            &meerkat_core::connection::RealmId::parse(REALM).expect("valid realm"),
            true,
        )
    }

    /// The failure of a command that must not succeed.
    #[track_caller]
    fn failure<T>(scene: &str, result: anyhow::Result<T>) -> Value {
        match result {
            Ok(_) => panic!("{scene}: the command succeeded"),
            Err(error) => failed_command(&error),
        }
    }
}

// ---------------------------------------------------------------------------
// The built-in Copilot client behind the command, over scripted HTTP answers
// ---------------------------------------------------------------------------

const COPILOT_REALM: &str = "global";
const COPILOT_BINDING: &str = "copilot_openai";
const COPILOT_MODEL: &str = "gpt-5.4";

/// A clock that answers the time it was made at, every time.
fn frozen_clock() -> Arc<dyn Fn() -> chrono::DateTime<chrono::Utc> + Send + Sync> {
    let now = chrono::Utc::now();
    Arc::new(move || now)
}

/// The CLI composition over a factory that resolves a GitHub Copilot device
/// sign-in through the product's own path. Only the Copilot runtime's HTTP
/// transport is replaced.
///
/// The script, in the order the scene asks for it:
/// 1. a token and a model list that states the model's levels (the first
///    sign-in: a session is built on it);
/// 2. a token whose listing is unavailable, twice (the second sign-in: the
///    account serves without a list);
/// 3. a token whose listing asks for an action on the account (the third
///    sign-in: it needs a new one);
/// 4. after that every request is answered with the account action.
struct CopilotCli {
    _temp: tempfile::TempDir,
    run: CliRun,
    requests: Arc<dyn Fn() -> u64 + Send + Sync>,
    token_store: Arc<dyn meerkat_core::auth::TokenStore>,
    identity: meerkat_core::AuthCredentialIdentity,
}

impl CopilotCli {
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

    /// The composition over `answers`: the Copilot runtime's scripted HTTP
    /// answers (status and JSON body), in the order they are asked for.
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
        let mut config = Config::default();
        config.realm.insert(COPILOT_REALM.into(), section);

        let temp = tempfile::tempdir().expect("tempdir");
        // The sign-in is kept in the scene's own memory, never in the user's
        // credential store.
        let persistence = meerkat::TokenStoreBackend::Ephemeral
            .open_with_refresh_authority()
            .expect("the scene's credential store opens");
        let token_store = persistence.token_store();
        let (factory, requests) = AgentFactory::new(temp.path().join("sessions"))
            .with_provider_auth_persistence(persistence)
            // The account's clock stands still: its next listing is never
            // due inside a row, so a refused run asks the account nothing.
            .with_scripted_copilot_clock_for_tests(frozen_clock())
            .with_scripted_copilot_answers_for_tests(answers);
        let run = CliRun::compose(&temp, factory, config);
        let scene = Self {
            _temp: temp,
            run,
            requests,
            token_store,
            identity: meerkat_core::AuthCredentialIdentity::Account(
                meerkat_core::CredentialAccountRef {
                    realm: meerkat_core::RealmId::parse(COPILOT_REALM).expect("valid realm"),
                    account,
                },
            ),
        };
        scene.sign_in().await;
        scene
    }

    /// As a device login does: the sign-in is published to the
    /// composition's auth lease and stored, marked with that publication.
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
            &self.run.runtime_adapter.generated_auth_lease_handle(),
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

    fn phase(&self) -> Option<meerkat_core::handles::AuthLeasePhase> {
        self.run
            .runtime_adapter
            .generated_auth_lease_handle()
            .snapshot(&meerkat_core::handles::LeaseKey::from_credential_identity(
                &self.identity,
            ))
            .phase
    }

    /// The command's build at `high` on the account
    /// (`rkat run --reasoning-effort high` with the realm's Copilot
    /// binding).
    async fn build_at_high(&self) -> anyhow::Result<SessionId> {
        self.run
            .build(
                COPILOT_MODEL,
                SessionBuildOptions {
                    provider: Some(meerkat_core::Provider::OpenAI),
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
                    ..SessionBuildOptions::default()
                },
            )
            .await
    }
}

/// The command, on an account that loses its list and then needs a new
/// sign-in, by the listing's own answers.
///
/// - While the account serves without a list (its lease admits the
///   sign-in), a level is refused with no cause, as released: the build of
///   a run at a level, and the turn of a session that was built while the
///   list was loaded.
/// - Once the listing asked for an action on the account (the lease
///   requires a new sign-in), the turn of the session that was built is
///   refused with the cause `new_sign_in_required`, not retryable, and is
///   told to sign in again: the session's client exists and its account has
///   no list to read.
///
/// No request is sent for a refused level, and no output names credential
/// material.
#[tokio::test]
async fn copilot_cli_a_refused_level_names_the_new_sign_in_only_when_the_lease_requires_one() {
    let scene = CopilotCli::open().await;
    let session_id = scene
        .build_at_high()
        .await
        .unwrap_or_else(|error| panic!("a session builds on the account's loaded list: {error:?}"));
    assert_eq!(
        (scene.requests)(),
        2,
        "one mint and its listing serve the build on the first sign-in"
    );

    // The second sign-in: its listing is unavailable, so the account serves
    // without a list. The run's own build makes the mint and the listings.
    scene.sign_in().await;
    let build = CliRun::failure("build, no list", scene.build_at_high().await);
    println!("CLI [build, no list, lease admits] {build}");
    assert_eq!((scene.requests)(), 5, "a mint and two failed listings");
    assert_eq!(
        scene.phase(),
        Some(meerkat_core::handles::AuthLeasePhase::Valid),
        "the lease admits the sign-in"
    );
    assert_refused_without_a_cause("build, no list", &build);

    let turn = CliRun::failure("turn, no list", scene.run.turn(&session_id).await);
    println!("CLI [turn, no list, lease admits] {turn}");
    assert_refused_without_a_cause("turn, no list", &turn);
    assert_eq!((scene.requests)(), 5, "no request for a refused level");

    // The third sign-in: its listing asks for an action on the account. The
    // run's own build makes the mint and the listing; its failure is the
    // sign-in failure (the row below reads it).
    scene.sign_in().await;
    let _ = CliRun::failure("build, new sign-in required", scene.build_at_high().await);
    assert_eq!((scene.requests)(), 7, "a mint and its listing");
    assert_eq!(
        scene.phase(),
        Some(meerkat_core::handles::AuthLeasePhase::ReauthRequired),
        "the listing's answer marked the sign-in"
    );

    let turn = CliRun::failure(
        "turn, new sign-in required",
        scene.run.turn(&session_id).await,
    );
    println!("CLI [turn, new sign-in required] {turn}");
    assert_refused_for_a_new_sign_in("turn, new sign-in required", &turn);
    assert_eq!((scene.requests)(), 7, "no request for a refused level");
}

/// The command, where no client exists yet on an account that needs a new
/// sign-in: the session's build resolves the binding and fails there,
/// before a level is judged. The command exits 1 with the typed
/// provider-auth failure (`cause: "provider_auth"`,
/// `kind: "user_reauth_required"`) as its document's details, never the
/// failure as text only.
///
/// A turn that fails for the same failure (a reconfiguration inside a run
/// that must build a client) is NOT typed in the command's document: the
/// turn error the shared executor boundary gives the build's failure holds
/// the failure's sentence in its detail and no typed reason, as the
/// released turn error does, and the document prints that error. This half
/// reads the command's own completion mapping over that turn error; no
/// turn was run for it.
#[tokio::test]
async fn copilot_cli_a_build_without_a_client_prints_the_typed_sign_in_failure() {
    let scene = CopilotCli::open().await;
    // The first sign-in resolves; the account then loses its list and
    // needs a new sign-in, as above.
    scene
        .build_at_high()
        .await
        .unwrap_or_else(|error| panic!("a session builds on the account's loaded list: {error:?}"));
    scene.sign_in().await;
    let _ = CliRun::failure("build, no list", scene.build_at_high().await);
    assert_eq!((scene.requests)(), 5, "a mint and two failed listings");
    scene.sign_in().await;

    let failed_build = match scene.build_at_high().await {
        Ok(session_id) => panic!("a build on a marked account succeeded: {session_id}"),
        Err(error) => error,
    };
    let build = failed_command(&failed_build);
    println!("CLI [build, new sign-in required] {build}");
    assert_eq!((scene.requests)(), 7, "a mint and its listing");
    assert_eq!(
        scene.phase(),
        Some(meerkat_core::handles::AuthLeasePhase::ReauthRequired),
        "the listing's answer marked the sign-in"
    );
    assert_the_typed_sign_in_failure("build, new sign-in required", &build);

    // The same failure as a failed turn: the released turn error, with the
    // failure's sentence and no typed data.
    let session_error = failed_build
        .chain()
        .find_map(|cause| cause.downcast_ref::<meerkat_core::SessionError>())
        .expect("the command's failure keeps the session error as its typed owner");
    let failure = session_error
        .provider_auth_failure_data()
        .expect("the session error is the typed provider-auth failure");
    let sentence = failure.public_message();
    let cause =
        meerkat_core::lifecycle::core_executor::CoreExecutorError::apply_failed_from_session_error(
            meerkat_core::SessionError::provider_auth_failure(failure),
        )
        .apply_failure_cause();
    let mut turn_error = meerkat_core::TurnErrorMetadata::runtime_apply_failure(cause.message());
    turn_error.reason = cause.reason().cloned();
    let failed_turn = completion_outcome_to_cli_runtime_turn_result(
        meerkat_runtime::completion::CompletionOutcome::AbandonedWithError {
            reason: cause.message().to_string(),
            error: turn_error,
        },
        &SessionId::new(),
        &meerkat_core::connection::RealmId::parse(REALM).expect("valid realm"),
        false,
    );
    let turn = CliRun::failure("turn, new sign-in required", failed_turn);
    println!("CLI [failed turn, new sign-in required] {turn}");
    let printed_error = turn
        .pointer("/stdout/error/details/error")
        .unwrap_or_else(|| panic!("the failed turn's document prints its turn error: {turn}"));
    assert!(
        printed_error
            .get("detail")
            .and_then(Value::as_str)
            .is_some_and(|detail| detail.contains(&sentence)),
        "the turn error holds the failure's sentence: {turn}"
    );
    assert_eq!(
        (
            printed_error.get("reason"),
            printed_error.get("provider_auth")
        ),
        (None, None),
        "the turn error carries no typed reason and no typed failure: {turn}"
    );
    assert!(
        typed_provider_auth_failure(&turn).is_none(),
        "a failed turn's document is not typed for the sign-in failure: {turn}"
    );
}

// ---------------------------------------------------------------------------
// A model the account does not serve
// ---------------------------------------------------------------------------

/// The one model the account of the next row lists. The command's model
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

/// A run that names a catalog model the account's list does not hold is
/// the caller's choice of model: the command exits 2, and its failure
/// document says `INVALID_PARAMS` with the typed refusal whole as
/// `details` (`kind: "account_model_refused"`, not retryable, the reason
/// `not_offered`, the model, the route's provider and binding, and the ids
/// the account offers as the list states them). A caller reads it from
/// typed members, never from the text.
///
/// The session is not built: the account was asked for one token and one
/// listing and nothing else. Neither the line on stderr nor the document
/// names credential material: the text names the binding.
#[tokio::test]
async fn copilot_cli_a_run_for_a_model_the_account_does_not_serve_is_the_callers_input() {
    let scene = CopilotCli::open_scripted(an_account_that_lists_another_model()).await;
    let output = CliRun::failure(
        "run, a model the account does not serve",
        scene
            .run
            .build(
                COPILOT_MODEL,
                SessionBuildOptions {
                    provider: Some(meerkat_core::Provider::OpenAI),
                    auth_binding: Some(meerkat_core::AuthBindingRef {
                        realm: meerkat_core::RealmId::parse(COPILOT_REALM).expect("valid realm"),
                        binding: meerkat_core::BindingId::parse(COPILOT_BINDING)
                            .expect("valid binding"),
                        profile: None,
                        origin: meerkat_core::connection::BindingOrigin::Configured,
                    }),
                    ..SessionBuildOptions::default()
                },
            )
            .await,
    );
    println!("CLI [run, a model the account does not serve] {output}");
    assert_eq!(
        (
            output["exit_status"].as_i64(),
            output.pointer("/stdout/error/code").and_then(Value::as_str),
        ),
        (Some(2), Some("INVALID_PARAMS")),
        "{output}"
    );
    assert_eq!(
        output.pointer("/stdout/error/details"),
        Some(&json!({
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
        })),
        "{output}"
    );
    assert_eq!(
        (scene.requests)(),
        2,
        "one mint and its listing: nothing was built and nothing else was asked"
    );
    assert_names_no_credential("run, a model the account does not serve", &output);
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
            inner: TestClient::for_provider(meerkat_core::Provider::Anthropic),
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

    fn provider(&self) -> meerkat_core::Provider {
        meerkat_core::Provider::Anthropic
    }

    async fn health_check(&self) -> Result<(), LlmError> {
        Ok(())
    }
}

const ACCOUNT_CLIENT_MODEL: &str = "claude-opus-4-8";

/// The command's build at `high` on `client`.
async fn build_at_high_on(run: &CliRun, client: &Arc<AccountClient>) -> anyhow::Result<SessionId> {
    let client: Arc<dyn LlmClient> = Arc::clone(client) as Arc<dyn LlmClient>;
    run.build(
        ACCOUNT_CLIENT_MODEL,
        SessionBuildOptions {
            provider: Some(meerkat_core::Provider::Anthropic),
            provider_params: Some(
                meerkat_core::lifecycle::run_primitive::ProviderParamsOverride {
                    reasoning_effort: Some(EffortLevel::High),
                    ..Default::default()
                },
            ),
            llm_client_override: Some(meerkat::encode_llm_client_override_for_service(client)),
            ..SessionBuildOptions::default()
        },
    )
    .await
}

/// A run refused for its level answers what the session's client says when
/// it is asked, at both of the command's checkpoints: the build (the
/// account's list is not loaded), and the turn of a session that was built
/// while the list was loaded. A client that names the new sign-in gives the
/// cause, `retryable: false` and the words that say to sign in again; a
/// client that names nothing gives the released output exactly. Either way
/// the command exits 2, and the turn's output is the build's.
#[tokio::test]
async fn a_run_refused_for_its_level_prints_the_clients_cause() {
    for needs_a_new_sign_in in [true, false] {
        let scene = if needs_a_new_sign_in {
            "the client names the new sign-in"
        } else {
            "the client names no cause"
        };
        let temp = tempfile::tempdir().expect("tempdir");
        let run = CliRun::compose(
            &temp,
            AgentFactory::new(temp.path().join("sessions")),
            Config::default(),
        );

        // At the build.
        let client = AccountClient::new(false, account_answer(needs_a_new_sign_in));
        let at_build = CliRun::failure(scene, build_at_high_on(&run, &client).await);
        println!("CLI [handed-in client, build, {scene}] {at_build}");
        assert!(
            client.asks.load(Ordering::SeqCst) >= 1,
            "{scene}: the build's client was asked"
        );
        assert_eq!(
            client.requests.load(Ordering::SeqCst),
            0,
            "{scene}: no provider request for a refused level"
        );

        // At the turn of a session that was built while the list was loaded.
        let client = AccountClient::new(true, account_answer(needs_a_new_sign_in));
        let session_id = build_at_high_on(&run, &client)
            .await
            .unwrap_or_else(|error| {
                panic!("{scene}: a build at a level the list states succeeds: {error:?}")
            });
        client.list_loaded.store(false, Ordering::SeqCst);
        let at_turn = CliRun::failure(scene, run.turn(&session_id).await);
        println!("CLI [handed-in client, turn, {scene}] {at_turn}");
        assert!(
            client.asks.load(Ordering::SeqCst) >= 1,
            "{scene}: the session's client was asked"
        );
        assert_eq!(
            client.requests.load(Ordering::SeqCst),
            0,
            "{scene}: no provider request for a refused level"
        );

        for (checkpoint, output) in [("build", &at_build), ("turn", &at_turn)] {
            let scene = format!("{scene}, at the {checkpoint}");
            if needs_a_new_sign_in {
                assert_refused_for_a_new_sign_in(&scene, output);
            } else {
                assert_refused_without_a_cause(&scene, output);
                // The released output, whole: the details a 0.9.19 caller
                // reads.
                assert_eq!(
                    output["stdout"]["error"]["details"],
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
        }
        assert_eq!(
            at_turn, at_build,
            "{scene}: a refusal inside the turn has the build's output"
        );
    }
}
