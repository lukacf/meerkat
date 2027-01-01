//! A model only a GitHub Copilot account defines builds from the account's
//! model list.
//!
//! The model is in no catalog row and no `[models.<id>]` entry. The build
//! names a route of the account; the account's model list states the model,
//! the protocol it is served on and its limits. The build registers the
//! model for itself from that statement and runs on the account's route of
//! that protocol's provider family, never on another credential. A model
//! the account does not offer is refused typed.
//!
//! The provider layer is a credential-free fake `ProviderRuntime` per
//! provider in an otherwise empty `ProviderRuntimeRegistry` (as in
//! `resume_provider_override_binding_tests`): binding selection, catalog
//! validation and the factory's build are real, and the account's model list
//! is the fake runtime's answer to `ProviderRuntime::account_model`.

use std::sync::{Arc, Mutex as StdMutex};

use async_trait::async_trait;
use meerkat_client::{LlmClient, LlmDoneOutcome, LlmError, LlmEvent, LlmRequest};
use meerkat_core::config::CustomModelConfig;
use meerkat_core::{
    AuthBindingRef, BindingId, Config, Provider, RealmId, SessionLlmIdentity, StopReason,
    ToolCategoryOverride,
};
use meerkat_llm_core::provider_runtime::{
    AccountModelLookup, AccountModelRefusal, ProviderAuthError, ProviderClientError,
    ProviderRuntime, ProviderRuntimeRegistry, ResolvedConnection, ResolvedTextTarget,
    ResolverEnvironment, StaticLease, ValidatedBinding,
};

use crate::{AgentBuildConfig, AgentFactory, BuildAgentError, DynAgent};

/// A model the catalog does not know, which the account offers.
const ACCOUNT_MODEL: &str = "account-model-1";
const OPENAI_ROUTE: &str = "copilot_openai";
const ANTHROPIC_ROUTE: &str = "copilot_anthropic";
const PROMPT: &str = "hello from the account";

/// The account's two routes, as explicit device sign-in tables on the shared
/// `github_copilot` account.
const ACCOUNT_ROUTES: &str = r#"
[realm.global.backend.copilot_openai]
provider = "openai"
backend_kind = "copilot"

[realm.global.auth.copilot_openai]
provider = "openai"
auth_method = "github_copilot_oauth"
source = { kind = "managed_store" }

[realm.global.binding.copilot_openai]
backend_profile = "copilot_openai"
auth_profile = "copilot_openai"
credential_account = "github_copilot"

[realm.global.backend.copilot_anthropic]
provider = "anthropic"
backend_kind = "copilot"

[realm.global.auth.copilot_anthropic]
provider = "anthropic"
auth_method = "github_copilot_oauth"
source = { kind = "managed_store" }

[realm.global.binding.copilot_anthropic]
backend_profile = "copilot_anthropic"
auth_profile = "copilot_anthropic"
credential_account = "github_copilot"
"#;

/// The account configured once, in `[realm.global.copilot]`.
const ACCOUNT_SECTION: &str = r#"
[realm.global.copilot]
source = { kind = "env", env = "COPILOT_GITHUB_TOKEN" }
"#;

/// Only the account's Anthropic route, as explicit device sign-in tables on
/// the shared `github_copilot` account: the account has no OpenAI route.
const ANTHROPIC_ROUTE_ONLY: &str = r#"
[realm.global.backend.copilot_anthropic]
provider = "anthropic"
backend_kind = "copilot"

[realm.global.auth.copilot_anthropic]
provider = "anthropic"
auth_method = "github_copilot_oauth"
source = { kind = "managed_store" }

[realm.global.binding.copilot_anthropic]
backend_profile = "copilot_anthropic"
auth_profile = "copilot_anthropic"
credential_account = "github_copilot"
"#;

fn route(binding: &str) -> AuthBindingRef {
    AuthBindingRef {
        realm: RealmId::global(),
        binding: BindingId::parse(binding).expect("valid binding"),
        profile: None,
        origin: meerkat_core::BindingOrigin::Configured,
    }
}

fn github_copilot_credential() -> meerkat_core::AuthCredentialIdentity {
    meerkat_core::AuthCredentialIdentity::Account(meerkat_core::CredentialAccountRef {
        realm: RealmId::global(),
        account: meerkat_core::CredentialAccountId::parse("github_copilot").expect("valid account"),
    })
}

/// The account's statement of [`ACCOUNT_MODEL`]: served on the protocol of
/// `provider`, with its own limits.
fn account_definition(provider: Provider) -> CustomModelConfig {
    CustomModelConfig {
        provider,
        display_name: Some("Account Model".to_string()),
        context_window: Some(256_000),
        max_input_tokens: Some(192_000),
        max_output_tokens: Some(64_000),
        vision: Some(false),
        web_search: None,
        call_timeout_secs: None,
    }
}

fn answer_for(provider: Provider) -> String {
    format!("answered by {}", provider.as_str())
}

/// What the fake provider layer observed, in order.
#[derive(Default)]
struct ProviderLog {
    /// Every binding a provider runtime resolved.
    resolved: StdMutex<Vec<(Provider, AuthBindingRef)>>,
    /// Every account model question: the runtime asked and the model.
    asked: StdMutex<Vec<(Provider, String)>>,
    /// Every provider call: the provider that served it and its model.
    served: StdMutex<Vec<(Provider, String)>>,
    /// Every provider call's request, as the client received it.
    requests: StdMutex<Vec<LlmRequest>>,
}

impl ProviderLog {
    fn resolved(&self) -> Vec<(Provider, AuthBindingRef)> {
        self.resolved
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    fn asked(&self) -> Vec<(Provider, String)> {
        self.asked
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    fn served(&self) -> Vec<(Provider, String)> {
        self.served
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    fn requests(&self) -> Vec<LlmRequest> {
        self.requests
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    fn clear(&self) {
        self.requests
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clear();
        self.resolved
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clear();
        self.asked
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clear();
        self.served
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clear();
    }
}

/// Answers every request with one text turn naming its provider.
struct ScriptedClient {
    provider: Provider,
    log: Arc<ProviderLog>,
}

#[async_trait]
impl LlmClient for ScriptedClient {
    fn project_replay_messages(
        &self,
        messages: &[meerkat_core::Message],
    ) -> Result<Vec<meerkat_core::Message>, LlmError> {
        Ok(messages.to_vec())
    }

    fn stream<'a>(
        &'a self,
        request: &'a LlmRequest,
    ) -> std::pin::Pin<Box<dyn futures::Stream<Item = Result<LlmEvent, LlmError>> + Send + 'a>>
    {
        self.log
            .served
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push((self.provider, request.model.clone()));
        self.log
            .requests
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push(request.clone());
        Box::pin(futures::stream::iter(vec![
            Ok(LlmEvent::TextDelta {
                delta: answer_for(self.provider),
                meta: None,
            }),
            Ok(LlmEvent::UsageUpdate {
                usage: meerkat_core::TurnUsage::host_declared(
                    self.provider,
                    &request.model,
                    meerkat_core::Usage::default(),
                ),
            }),
            Ok(LlmEvent::Done {
                outcome: LlmDoneOutcome::success(StopReason::EndTurn),
            }),
        ]))
    }

    fn provider(&self) -> Provider {
        self.provider
    }

    async fn health_check(&self) -> Result<(), LlmError> {
        Ok(())
    }
}

/// Credential-free provider runtime of one provider family whose accounts
/// state their models: `offered` holds the account's statement of each model
/// it offers, by the id the account lists it under.
struct AccountRuntime {
    provider: Provider,
    log: Arc<ProviderLog>,
    offered: Vec<(String, CustomModelConfig)>,
}

#[async_trait]
impl ProviderRuntime for AccountRuntime {
    fn provider_id(&self) -> Provider {
        self.provider
    }

    async fn resolve_binding(
        &self,
        binding: &ValidatedBinding,
        _env: &ResolverEnvironment,
    ) -> Result<ResolvedConnection, ProviderAuthError> {
        self.log
            .resolved
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push((self.provider, binding.auth_binding_ref().clone()));
        Ok(ResolvedConnection {
            provider: self.provider,
            backend: binding.backend(),
            backend_profile: Arc::clone(binding.backend_profile()),
            credential_identity: binding.credential_identity().clone(),
            auth_lease: Arc::new(StaticLease::inline_secret(
                "unused-test-key".to_string(),
                meerkat_core::AuthMetadata::default(),
                None,
                format!("account-model-test:{:?}", self.provider),
            )),
        })
    }

    fn account_model(&self, connection: &ResolvedConnection, model: &str) -> AccountModelLookup {
        self.log
            .asked
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push((self.provider, model.to_string()));
        match self.offered.iter().find(|(offered, _)| offered == model) {
            Some((_, definition)) => AccountModelLookup::Offered(definition.clone()),
            None => AccountModelLookup::Refused(AccountModelRefusal::NotOffered {
                credential: connection.credential_identity.clone(),
                model: model.to_string(),
                available: Vec::new(),
            }),
        }
    }

    fn build_client(
        &self,
        _connection: ResolvedConnection,
    ) -> Result<Arc<dyn LlmClient>, ProviderClientError> {
        Ok(Arc::new(ScriptedClient {
            provider: self.provider,
            log: Arc::clone(&self.log),
        }))
    }

    fn build_text_client(
        &self,
        _target: ResolvedTextTarget,
    ) -> Result<Arc<dyn LlmClient>, ProviderClientError> {
        Ok(Arc::new(ScriptedClient {
            provider: self.provider,
            log: Arc::clone(&self.log),
        }))
    }
}

struct Harness {
    _temp: tempfile::TempDir,
    log: Arc<ProviderLog>,
    factory: AgentFactory,
    config: Config,
}

impl Harness {
    /// A factory over the account's routes, whose account offers
    /// [`ACCOUNT_MODEL`] as `offered` states it.
    fn new(routes: &str, offered: Option<CustomModelConfig>) -> Self {
        Self::offering(
            routes,
            offered
                .map(|definition| (ACCOUNT_MODEL.to_string(), definition))
                .into_iter()
                .collect(),
        )
    }

    /// A factory over the account's routes, whose account offers each model
    /// of `offered` as stated, under the id it is listed with.
    fn offering(routes: &str, offered: Vec<(String, CustomModelConfig)>) -> Self {
        let temp = tempfile::tempdir().expect("tempdir");
        let log = Arc::new(ProviderLog::default());
        let mut factory = AgentFactory::new(temp.path().join("sessions"))
            .without_provider_auth_persistence()
            .builtins(false);
        let mut registry = ProviderRuntimeRegistry::empty();
        for provider in [Provider::OpenAI, Provider::Anthropic, Provider::Gemini] {
            registry = registry.with_runtime(Arc::new(AccountRuntime {
                provider,
                log: Arc::clone(&log),
                offered: offered.clone(),
            }));
        }
        factory.provider_registry = Arc::new(registry);
        Self {
            _temp: temp,
            log,
            factory,
            config: toml::from_str(routes).expect("the account's routes"),
        }
    }

    /// A build of `model` on the account route `binding`, with the provider
    /// a create-session resolution gives it (the named route's).
    fn build_config(&self, model: &str, provider: Provider, binding: &str) -> AgentBuildConfig {
        let mut build = AgentBuildConfig::new(model);
        build.provider = Some(provider);
        build.auth_binding = Some(route(binding));
        build.override_image_generation = ToolCategoryOverride::Disable;
        build
    }

    async fn build(
        &self,
        model: &str,
        provider: Provider,
        binding: &str,
    ) -> Result<DynAgent, BuildAgentError> {
        self.factory
            .build_agent(self.build_config(model, provider, binding), &self.config)
            .await
    }
}

fn durable_identity(agent: &DynAgent) -> SessionLlmIdentity {
    agent
        .session()
        .session_metadata()
        .expect("the session persists its metadata")
        .llm_identity()
}

/// A model only the account defines builds from the account's statement of
/// it, on the account's route of the protocol the account serves it on: the
/// build named the account's Anthropic route, the account serves the model
/// on the OpenAI protocol, and the session runs on the account's OpenAI
/// route. No route outside the account resolves.
#[tokio::test]
async fn a_model_only_the_account_defines_builds_on_the_route_its_protocol_needs() {
    let harness = Harness::new(ACCOUNT_ROUTES, Some(account_definition(Provider::OpenAI)));
    let mut agent = harness
        .build(ACCOUNT_MODEL, Provider::Anthropic, ANTHROPIC_ROUTE)
        .await
        .unwrap_or_else(|error| panic!("a model the account defines builds: {error}"));
    let reply = agent
        .run(PROMPT.to_string().into())
        .await
        .expect("the turn runs on the account");
    assert_eq!(reply.text, answer_for(Provider::OpenAI));
    assert_eq!(
        harness.log.served(),
        vec![(Provider::OpenAI, ACCOUNT_MODEL.to_string())],
        "the OpenAI protocol serves the account model"
    );
    let identity = durable_identity(&agent);
    assert_eq!(
        (
            identity.provider,
            identity.model.as_str(),
            &identity.auth_binding
        ),
        (Provider::OpenAI, ACCOUNT_MODEL, &Some(route(OPENAI_ROUTE))),
        "the session runs on the account's route of the model's protocol"
    );
    let resolved = harness.log.resolved();
    assert!(
        !resolved.is_empty()
            && resolved
                .iter()
                .all(|(_, binding)| *binding == route(ANTHROPIC_ROUTE)
                    || *binding == route(OPENAI_ROUTE)),
        "only the account's routes resolve: {resolved:?}"
    );
}

/// The same with the account configured once (`[realm.global.copilot]`):
/// the account's routes come from the section, and the build moves from the
/// named route to the one of the model's protocol.
#[tokio::test]
async fn a_model_only_the_account_defines_builds_on_a_configured_once_account() {
    let harness = Harness::new(
        ACCOUNT_SECTION,
        Some(account_definition(Provider::Anthropic)),
    );
    let mut agent = harness
        .build(ACCOUNT_MODEL, Provider::OpenAI, OPENAI_ROUTE)
        .await
        .unwrap_or_else(|error| panic!("a model the account defines builds: {error}"));
    let reply = agent
        .run(PROMPT.to_string().into())
        .await
        .expect("the turn runs on the account");
    assert_eq!(reply.text, answer_for(Provider::Anthropic));
    let identity = durable_identity(&agent);
    assert_eq!(
        (identity.provider, &identity.auth_binding),
        (Provider::Anthropic, &Some(route(ANTHROPIC_ROUTE)))
    );
}

/// A model the account does not offer is refused with the account's typed
/// refusal, before any client is built, and no other route or credential
/// is tried in its place.
#[tokio::test]
async fn a_model_the_account_does_not_offer_is_refused_typed_without_another_credential() {
    let harness = Harness::new(ACCOUNT_ROUTES, None);
    match harness
        .build(ACCOUNT_MODEL, Provider::OpenAI, OPENAI_ROUTE)
        .await
    {
        Err(BuildAgentError::LlmClient(meerkat_client::FactoryError::AccountModel(refusal))) => {
            match *refusal {
                AccountModelRefusal::NotOffered {
                    credential, model, ..
                } => {
                    assert_eq!(model, ACCOUNT_MODEL);
                    assert_eq!(credential, github_copilot_credential());
                }
                other => panic!("expected the account's NotOffered refusal, got {other}"),
            }
        }
        Err(other) => panic!("expected the account's typed refusal, got {other}"),
        Ok(_) => panic!("a model the account does not offer must not build"),
    }
    assert_eq!(
        harness.log.resolved(),
        vec![(Provider::OpenAI, route(OPENAI_ROUTE))],
        "only the named account route resolves; no other credential is tried"
    );
    assert!(harness.log.served().is_empty(), "nothing is sent");
}

/// An account with no route of the protocol it serves the model on refuses
/// the build typed, naming that protocol's provider and the account: the
/// account's only route is its Anthropic one, and it serves the model on the
/// OpenAI protocol. The named route resolves and the account is asked once;
/// no other route or credential is tried in place of the missing one, and
/// nothing is sent.
#[tokio::test]
async fn an_account_with_no_route_of_the_models_protocol_refuses_typed() {
    let harness = Harness::new(
        ANTHROPIC_ROUTE_ONLY,
        Some(account_definition(Provider::OpenAI)),
    );
    let expected = meerkat_core::ConnectionTargetError::NoCredentialAccountRoute {
        provider: Provider::OpenAI,
        account: meerkat_core::CredentialAccountRef {
            realm: RealmId::global(),
            account: meerkat_core::CredentialAccountId::parse("github_copilot")
                .expect("valid account"),
        },
    };
    match harness
        .build(ACCOUNT_MODEL, Provider::Anthropic, ANTHROPIC_ROUTE)
        .await
    {
        Err(BuildAgentError::LlmClient(meerkat_client::FactoryError::ConnectionTarget(source))) => {
            assert_eq!(source, expected);
        }
        Err(other) => panic!("expected the typed NoCredentialAccountRoute refusal, got {other}"),
        Ok(_) => panic!("an account with no route of the model's protocol must not build"),
    }
    assert_eq!(
        harness.log.resolved(),
        vec![(Provider::Anthropic, route(ANTHROPIC_ROUTE))],
        "only the named account route resolves; no other credential is tried"
    );
    assert_eq!(
        harness.log.asked(),
        vec![(Provider::Anthropic, ACCOUNT_MODEL.to_string())],
        "the account is asked once, on the named route"
    );
    assert!(harness.log.served().is_empty(), "nothing is sent");
}

/// A model the registry defines is never asked about while its route
/// builds its client: the catalog keeps owning it, as before. The account
/// is asked about such a model only after its route did not build the
/// client (the rows on a route that does not build, below).
#[tokio::test]
async fn a_registered_model_never_asks_the_account() {
    let harness = Harness::new(ACCOUNT_ROUTES, Some(account_definition(Provider::OpenAI)));
    let catalog_model =
        meerkat_models::default_model(Provider::OpenAI).expect("an OpenAI catalog model");
    let mut agent = harness
        .build(catalog_model, Provider::OpenAI, OPENAI_ROUTE)
        .await
        .unwrap_or_else(|error| panic!("a catalog model builds on the account route: {error}"));
    agent
        .run(PROMPT.to_string().into())
        .await
        .expect("the turn runs");
    assert!(
        harness.log.asked().is_empty(),
        "a registered model never asks the account: {:?}",
        harness.log.asked()
    );
}

/// A resumed session on a model only the account defines reads the
/// account's model list again (nothing about the model is persisted) and
/// keeps its route.
#[tokio::test]
async fn a_resumed_session_on_an_account_model_reads_the_account_again() {
    let harness = Harness::new(ACCOUNT_ROUTES, Some(account_definition(Provider::OpenAI)));
    let mut agent = harness
        .build(ACCOUNT_MODEL, Provider::OpenAI, OPENAI_ROUTE)
        .await
        .unwrap_or_else(|error| panic!("a model the account defines builds: {error}"));
    agent
        .run(PROMPT.to_string().into())
        .await
        .expect("the first turn runs");
    let durable = agent.session().clone();
    drop(agent);
    harness.log.clear();

    let mut resume = AgentBuildConfig::new(ACCOUNT_MODEL);
    resume.override_image_generation = ToolCategoryOverride::Disable;
    resume.resume_session = Some(durable);
    let mut resumed = harness
        .factory
        .build_agent(resume, &harness.config)
        .await
        .unwrap_or_else(|error| panic!("the account model session resumes: {error}"));
    let reply = resumed
        .run(PROMPT.to_string().into())
        .await
        .expect("the resumed turn runs");
    assert_eq!(reply.text, answer_for(Provider::OpenAI));
    assert_eq!(
        harness.log.asked(),
        vec![(Provider::OpenAI, ACCOUNT_MODEL.to_string())],
        "the resume asks the account again"
    );
    let identity = durable_identity(&resumed);
    assert_eq!(
        (identity.provider, &identity.auth_binding),
        (Provider::OpenAI, &Some(route(OPENAI_ROUTE)))
    );
}

/// A create-session request naming any route of a configured-once account
/// is served on the account's route of the model's provider: the route
/// names the account, not a protocol. A request that names its provider
/// keeps the strict binding check.
#[test]
fn a_route_of_a_copilot_account_serves_a_catalog_model_on_its_provider_route() {
    let config: Config = toml::from_str(ACCOUNT_SECTION).expect("the account section");
    let anthropic_model =
        meerkat_models::default_model(Provider::Anthropic).expect("an Anthropic catalog model");
    let resolution = crate::resolve_create_session_model(
        &config,
        crate::CreateSessionModelResolutionRequest {
            model: Some(anthropic_model.to_string()),
            provider: None,
            auth_binding: Some(route(OPENAI_ROUTE)),
        },
    )
    .unwrap_or_else(|error| panic!("the account serves the catalog model: {error}"));
    assert_eq!(resolution.provider, Provider::Anthropic);
    assert_eq!(resolution.auth_binding, Some(route(ANTHROPIC_ROUTE)));

    let strict = crate::resolve_create_session_model(
        &config,
        crate::CreateSessionModelResolutionRequest {
            model: Some(anthropic_model.to_string()),
            provider: Some(Provider::OpenAI),
            auth_binding: Some(route(OPENAI_ROUTE)),
        },
    );
    assert!(
        strict.is_err(),
        "a named provider keeps the strict check: {strict:?}"
    );
}

/// The routes of a configured-once account keep their account as their
/// credential identity outside a build too: a fallback target moves to the
/// account's route of its provider, its request policy names the same
/// account, and the Copilot routes keep provider-native tools off.
#[test]
fn configured_once_copilot_routes_keep_their_account_through_a_fallback() {
    let mut config: Config = toml::from_str(ACCOUNT_SECTION).expect("the account section");
    config.model_fallback.enabled = Some(true);
    config.model_fallback.policy.cross_provider = true;
    config.model_fallback.policy.trigger_after_attempts = 1;
    config.model_fallback.policy.require_tool_parity = false;
    config.model_fallback.chain = vec![meerkat_core::config::ModelFallbackTarget {
        model: meerkat_models::default_model(Provider::Anthropic)
            .expect("Anthropic default")
            .to_string(),
        provider: Some(Provider::Anthropic),
        auth_binding: None,
    }];
    let factory = AgentFactory::minimal();
    let current = SessionLlmIdentity {
        model: meerkat_models::default_model(Provider::OpenAI)
            .expect("OpenAI default")
            .to_string(),
        provider: Provider::OpenAI,
        self_hosted_server_id: None,
        provider_params: None,
        auth_binding: Some(route(OPENAI_ROUTE)),
    };
    let current_credential = AgentFactory::credential_identity_for_llm_identity(&config, &current)
        .expect("current credential");
    assert_eq!(current_credential, Some(github_copilot_credential()));

    let registry = config
        .model_registry(meerkat_models::canonical())
        .expect("registry");
    let (candidates, skipped) = factory
        .model_fallback_identities(&config, &registry, &current)
        .expect("fallback identities");
    assert!(skipped.is_empty(), "{skipped:?}");
    assert_eq!(candidates.len(), 1);
    assert_eq!(candidates[0].auth_binding, Some(route(ANTHROPIC_ROUTE)));

    let fallback_policy = factory
        .request_policy_for_llm_identity(&config, &candidates[0], ToolCategoryOverride::Inherit)
        .expect("fallback policy");
    assert_eq!(fallback_policy.credential_identity, current_credential);
    assert_eq!(
        fallback_policy.provider_native_tools,
        meerkat_core::ProviderNativeToolPolicy::DisableAll
    );
}

/// A session created on a zero-config Copilot route resumes on that route.
/// Its durable identity names the route (provider, model and binding),
/// never a credential identity, so nothing durable differs from a session
/// created before account routes resolved through their account. The
/// rebuilt session's credential identity is the route's account: the
/// identity its connection and the account's AuthMachine lease have always
/// used (it was the binding's own before, a key no lease of the route
/// carried).
#[tokio::test]
async fn a_zero_config_session_resumes_on_its_route_with_its_account_identity() {
    let harness = Harness::new("", Some(account_definition(Provider::OpenAI)));
    let catalog_model =
        meerkat_models::default_model(Provider::OpenAI).expect("an OpenAI catalog model");
    let mut agent = harness
        .build(catalog_model, Provider::OpenAI, OPENAI_ROUTE)
        .await
        .unwrap_or_else(|error| panic!("a catalog model builds on a zero-config route: {error}"));
    agent
        .run(PROMPT.to_string().into())
        .await
        .expect("the first turn runs");
    let created = durable_identity(&agent);
    assert_eq!(
        (created.provider, &created.auth_binding),
        (Provider::OpenAI, &Some(route(OPENAI_ROUTE))),
        "the durable identity names the zero-config route"
    );
    let durable = agent.session().clone();
    drop(agent);
    harness.log.clear();

    let mut resume = AgentBuildConfig::new(catalog_model);
    resume.override_image_generation = ToolCategoryOverride::Disable;
    resume.resume_session = Some(durable);
    let mut resumed = harness
        .factory
        .build_agent(resume, &harness.config)
        .await
        .unwrap_or_else(|error| panic!("the zero-config session resumes: {error}"));
    resumed
        .run(PROMPT.to_string().into())
        .await
        .expect("the resumed turn runs");
    let identity = durable_identity(&resumed);
    assert_eq!(
        (identity.provider, &identity.model, &identity.auth_binding),
        (created.provider, &created.model, &created.auth_binding),
        "the resumed session keeps its route"
    );
    assert_eq!(
        harness.log.resolved(),
        vec![(Provider::OpenAI, route(OPENAI_ROUTE))],
        "the resume resolves the session's own route"
    );
    assert_eq!(
        AgentFactory::credential_identity_for_llm_identity(&harness.config, &identity)
            .expect("the credential identity"),
        Some(github_copilot_credential()),
        "the session's credential identity is the route's account"
    );
}

/// Create-session account affinity never leaves its credential account. An
/// account whose routes are of one provider (every account but a Copilot
/// one: its contract is that provider's own auth method) has no route for
/// another provider, so a model of another provider keeps the strict
/// mismatch.
#[test]
fn a_non_copilot_credential_account_keeps_the_strict_mismatch() {
    let config: Config = toml::from_str(
        r#"
[realm.global.backend.openai_key]
provider = "openai"
backend_kind = "openai_api"

[realm.global.auth.openai_key]
provider = "openai"
auth_method = "api_key"
source = { kind = "env", env = "OPENAI_API_KEY" }

[realm.global.binding.openai_key]
backend_profile = "openai_key"
auth_profile = "openai_key"
credential_account = "team_key"
"#,
    )
    .expect("an API key route on a credential account");
    let anthropic_model =
        meerkat_models::default_model(Provider::Anthropic).expect("an Anthropic catalog model");
    let error = crate::resolve_create_session_model(
        &config,
        crate::CreateSessionModelResolutionRequest {
            model: Some(anthropic_model.to_string()),
            provider: None,
            auth_binding: Some(route("openai_key")),
        },
    )
    .expect_err("a model of another provider than the account's routes is refused");
    assert!(
        matches!(
            &error,
            crate::CreateSessionModelResolutionError::ProviderModelMismatch(_)
        ),
        "{error}"
    );
}

// ---------------------------------------------------------------------------
// The account's spelling of a catalog model
//
// A GitHub Copilot account lists Claude models that carry a minor version
// with a dot (`claude-opus-5.5`); the catalog writes them with a hyphen
// (`claude-opus-5-5`). A request that names the account's spelling on a
// Copilot route runs as the catalog row: the session's model is the catalog
// id, so every catalog-keyed decision (profile, limits, thinking, request
// shaping, replay) is the row's. The route writes the account's id on the
// wire (pinned in `meerkat-copilot` and the provider crates).
// ---------------------------------------------------------------------------

/// The catalog ids with a minor version and the ids a Copilot account lists
/// them under.
const CATALOG_AND_ACCOUNT_IDS: [(&str, &str); 3] = [
    ("claude-opus-5-5", "claude-opus-5.5"),
    ("claude-opus-5-6", "claude-opus-5.6"),
    ("claude-fable-5-2", "claude-fable-5.2"),
];

/// An account that offers `account_id` on the protocol of `provider`.
fn account_offering(account_id: &str, provider: Provider) -> Harness {
    Harness::offering(
        ACCOUNT_ROUTES,
        vec![(account_id.to_string(), account_definition(provider))],
    )
}

/// The one request a single turn of `agent` sends.
async fn single_turn_request(harness: &Harness, agent: &mut DynAgent) -> LlmRequest {
    harness.log.clear();
    agent
        .run(PROMPT.to_string().into())
        .await
        .expect("the turn runs on the account");
    let mut requests = harness.log.requests();
    assert_eq!(requests.len(), 1, "one turn sends one request");
    requests.remove(0)
}

/// `request` as a value two runs can be compared by: everything it carries
/// except each message's creation time, which is the run's own clock.
fn without_message_times(request: &LlmRequest) -> serde_json::Value {
    let mut value = serde_json::to_value(request).expect("request serializes");
    let messages = value["messages"]
        .as_array_mut()
        .expect("a request carries its messages");
    assert!(!messages.is_empty());
    for message in messages {
        message
            .as_object_mut()
            .expect("a message is an object")
            .remove("created_at");
    }
    value
}

/// The account's spelling of a catalog model builds the session the catalog
/// id builds: the request the provider client receives is equal in every
/// field (model, output budget, provider parameters, messages), the
/// session's durable model is the catalog id, and the catalog row's profile
/// applies (thinking supported, its output limit, a parameter schema).
#[tokio::test]
async fn the_accounts_spelling_of_a_catalog_model_builds_the_catalog_row() {
    for (catalog_id, account_id) in CATALOG_AND_ACCOUNT_IDS {
        let harness = account_offering(account_id, Provider::Anthropic);
        let registry = harness
            .config
            .model_registry(meerkat_models::canonical())
            .expect("registry");
        let row = registry
            .profile_witness_for_provider(Provider::Anthropic, catalog_id)
            .unwrap_or_else(|| panic!("{catalog_id} is a catalog row"));
        assert!(row.profile().supports_thinking, "{catalog_id}");
        assert_ne!(
            row.profile().params_schema,
            serde_json::json!({}),
            "{catalog_id}"
        );
        assert!(
            registry.entry(account_id).is_none(),
            "the registry does not define {account_id}"
        );

        let mut by_catalog_id = harness
            .build(catalog_id, Provider::Anthropic, ANTHROPIC_ROUTE)
            .await
            .unwrap_or_else(|error| panic!("{catalog_id} builds: {error}"));
        let catalog_request = single_turn_request(&harness, &mut by_catalog_id).await;
        assert_eq!(catalog_request.model, catalog_id);
        assert_eq!(
            Some(catalog_request.max_tokens),
            row.max_output_tokens(),
            "{catalog_id}: the catalog row's output limit is the default budget"
        );
        assert!(
            harness.log.asked().is_empty(),
            "a catalog id never asks the account"
        );

        let mut by_account_id = harness
            .build(account_id, Provider::Anthropic, ANTHROPIC_ROUTE)
            .await
            .unwrap_or_else(|error| panic!("{account_id} builds: {error}"));
        assert_eq!(
            harness.log.asked(),
            vec![(Provider::Anthropic, account_id.to_string())],
            "the account is asked once about the id the registry does not define"
        );
        let account_request = single_turn_request(&harness, &mut by_account_id).await;
        assert_eq!(
            without_message_times(&account_request),
            without_message_times(&catalog_request),
            "{account_id} sends the request {catalog_id} sends"
        );

        let identity = durable_identity(&by_account_id);
        assert_eq!(
            (
                identity.provider,
                identity.model.as_str(),
                &identity.auth_binding
            ),
            (
                Provider::Anthropic,
                catalog_id,
                &Some(route(ANTHROPIC_ROUTE))
            ),
            "the session's durable model is the catalog id"
        );
    }
}

/// A user thinking budget on a catalog row that accepts adaptive thinking
/// only is refused when the agent is built, with the row's own text, for the
/// account's spelling as for the catalog id. Nothing is sent.
#[tokio::test]
async fn a_thinking_budget_on_an_adaptive_only_row_is_refused_for_the_accounts_spelling() {
    const CATALOG_ID: &str = "claude-opus-4-8";
    const ACCOUNT_ID: &str = "claude-opus-4.8";
    let harness = account_offering(ACCOUNT_ID, Provider::Anthropic);
    let refusal = |model: &'static str| {
        let mut build = harness.build_config(model, Provider::Anthropic, ANTHROPIC_ROUTE);
        build.provider_params = Some(
            meerkat_core::lifecycle::run_primitive::ProviderParamsOverride {
                thinking_budget_tokens: Some(2048),
                ..Default::default()
            },
        );
        let factory = &harness.factory;
        let config = &harness.config;
        async move {
            match factory.build_agent(build, config).await {
                Err(BuildAgentError::Config(message)) => message,
                Err(other) => panic!("{model}: expected the row's refusal, got {other}"),
                Ok(_) => {
                    panic!("{model}: a thinking budget on an adaptive-only row must not build")
                }
            }
        }
    };
    let by_catalog_id = refusal(CATALOG_ID).await;
    assert_eq!(
        by_catalog_id,
        "Anthropic model 'claude-opus-4-8' does not accept a thinking budget \
         (thinking_budget_tokens); accepted thinking types: [adaptive, disabled]"
    );
    assert_eq!(refusal(ACCOUNT_ID).await, by_catalog_id);
    assert!(harness.log.served().is_empty(), "nothing is sent");
}

/// A session that stored the account's spelling as its model (it was created
/// while that id was a model only the account defined) still resumes, and
/// from then on runs as the catalog row under the catalog id.
#[tokio::test]
async fn a_resumed_session_that_stored_the_accounts_spelling_runs_the_catalog_row() {
    let (catalog_id, account_id) = CATALOG_AND_ACCOUNT_IDS[0];
    let harness = account_offering(account_id, Provider::Anthropic);
    // The stored id: the build defines the model itself, so the registry
    // owns it and the session records the id as written.
    let mut stored = harness.build_config(account_id, Provider::Anthropic, ANTHROPIC_ROUTE);
    stored.custom_models.insert(
        account_id.to_string(),
        account_definition(Provider::Anthropic),
    );
    let mut agent = harness
        .factory
        .build_agent(stored, &harness.config)
        .await
        .unwrap_or_else(|error| panic!("the stored spelling builds: {error}"));
    agent
        .run(PROMPT.to_string().into())
        .await
        .expect("the first turn runs");
    assert_eq!(durable_identity(&agent).model, account_id);
    let durable = agent.session().clone();
    drop(agent);

    let mut resume = AgentBuildConfig::new(account_id);
    resume.override_image_generation = ToolCategoryOverride::Disable;
    resume.resume_session = Some(durable);
    let mut resumed = harness
        .factory
        .build_agent(resume, &harness.config)
        .await
        .unwrap_or_else(|error| panic!("the session resumes: {error}"));
    let request = single_turn_request(&harness, &mut resumed).await;
    assert_eq!(request.model, catalog_id);
    let identity = durable_identity(&resumed);
    assert_eq!(
        (
            identity.provider,
            identity.model.as_str(),
            &identity.auth_binding
        ),
        (
            Provider::Anthropic,
            catalog_id,
            &Some(route(ANTHROPIC_ROUTE))
        ),
        "the resumed session runs as the catalog row"
    );
}

/// The match stays inside the provider family the account serves the model
/// on: an id the account serves on another protocol than the catalog row's
/// provider keeps the account's own definition.
#[tokio::test]
async fn the_accounts_spelling_on_another_protocol_keeps_the_accounts_definition() {
    let (_, account_id) = CATALOG_AND_ACCOUNT_IDS[0];
    let harness = account_offering(account_id, Provider::OpenAI);
    let mut agent = harness
        .build(account_id, Provider::Anthropic, ANTHROPIC_ROUTE)
        .await
        .unwrap_or_else(|error| panic!("a model the account defines builds: {error}"));
    let request = single_turn_request(&harness, &mut agent).await;
    assert_eq!(request.model, account_id);
    let identity = durable_identity(&agent);
    assert_eq!(
        (
            identity.provider,
            identity.model.as_str(),
            &identity.auth_binding
        ),
        (Provider::OpenAI, account_id, &Some(route(OPENAI_ROUTE)))
    );
}

/// Outside a GitHub Copilot route nothing changes: an Anthropic API key
/// route does not accept the dotted spelling, and no account is asked.
#[tokio::test]
async fn a_route_outside_copilot_does_not_accept_the_accounts_spelling() {
    let (_, account_id) = CATALOG_AND_ACCOUNT_IDS[0];
    let harness = Harness::offering(
        r#"
[realm.global.backend.anthropic_key]
provider = "anthropic"
backend_kind = "anthropic_api"

[realm.global.auth.anthropic_key]
provider = "anthropic"
auth_method = "api_key"
source = { kind = "env", env = "ANTHROPIC_API_KEY" }

[realm.global.binding.anthropic_key]
backend_profile = "anthropic_key"
auth_profile = "anthropic_key"
"#,
        vec![(
            account_id.to_string(),
            account_definition(Provider::Anthropic),
        )],
    );
    match harness
        .build(account_id, Provider::Anthropic, "anthropic_key")
        .await
    {
        Err(BuildAgentError::Config(message)) => assert_eq!(
            message,
            format!("model 'anthropic:{account_id}' is absent from the effective model registry")
        ),
        Err(other) => panic!("expected the unknown-model refusal, got {other}"),
        Ok(_) => panic!("a route outside Copilot must not accept {account_id}"),
    }
    assert!(harness.log.asked().is_empty(), "no account is asked");
    assert!(harness.log.served().is_empty(), "nothing is sent");
}

/// A Copilot Anthropic route with no model named runs the catalog default,
/// whether its binding carries the default the device sign-in writes or (the
/// token routes) none. That default carries a minor version, so the account
/// lists it with a dot.
#[test]
fn a_copilot_anthropic_route_with_no_model_named_runs_the_catalog_default() {
    let catalog_default =
        meerkat_models::default_model(Provider::Anthropic).expect("an Anthropic catalog model");
    assert_eq!(catalog_default, "claude-opus-5-6");
    let device_sign_in = ACCOUNT_ROUTES.replace(
        "[realm.global.binding.copilot_anthropic]\n",
        &format!(
            "[realm.global.binding.copilot_anthropic]\ndefault_model = \"{catalog_default}\"\n"
        ),
    );
    assert_ne!(device_sign_in, ACCOUNT_ROUTES);
    for (label, routes) in [
        ("device sign-in", device_sign_in.as_str()),
        ("token routes", ACCOUNT_SECTION),
    ] {
        let config: Config = toml::from_str(routes).expect("the account's routes");
        let resolution = crate::resolve_create_session_model(
            &config,
            crate::CreateSessionModelResolutionRequest {
                model: None,
                provider: None,
                auth_binding: Some(route(ANTHROPIC_ROUTE)),
            },
        )
        .unwrap_or_else(|error| panic!("{label}: the route resolves a model: {error}"));
        assert_eq!(
            (
                resolution.model.as_str(),
                resolution.provider,
                &resolution.auth_binding
            ),
            (
                catalog_default,
                Provider::Anthropic,
                &Some(route(ANTHROPIC_ROUTE))
            ),
            "{label}"
        );
    }
}

// ---------------------------------------------------------------------------
// What a provider runtime adds to the kind of a failed resolution
// ---------------------------------------------------------------------------

/// A provider runtime of one provider family whose every resolution fails.
/// The OpenAI family's fails as an exchange the provider refused without a
/// reason: the released source-unavailable error, and the detail stated into
/// the resolution's slot. Every other family's fails for another reason and
/// states nothing.
struct FailingRuntime {
    provider: Provider,
    /// When set, a resolution waits here until as many resolutions are
    /// inside as the barrier counts, so builds made at once overlap.
    together: Option<Arc<tokio::sync::Barrier>>,
    /// How many resolutions this runtime was asked for.
    resolutions: Arc<std::sync::atomic::AtomicUsize>,
}

const REFUSED_EXCHANGE_REASON: &str = "the exchange answered 403";

#[async_trait]
impl ProviderRuntime for FailingRuntime {
    fn provider_id(&self) -> Provider {
        self.provider
    }

    async fn resolve_binding(
        &self,
        _binding: &ValidatedBinding,
        env: &ResolverEnvironment,
    ) -> Result<ResolvedConnection, ProviderAuthError> {
        self.resolutions
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        if let Some(together) = &self.together {
            together.wait().await;
        }
        match self.provider {
            Provider::OpenAI => {
                env.state_auth_failure_detail(
                    meerkat_core::AuthFailureDetail::TokenExchangeRefused,
                );
                Err(ProviderAuthError::Auth(
                    meerkat_core::AuthError::SourceUnavailable {
                        reason: REFUSED_EXCHANGE_REASON.to_string(),
                    },
                ))
            }
            _ => Err(ProviderAuthError::Auth(
                meerkat_core::AuthError::UserReauthRequired,
            )),
        }
    }

    fn build_client(
        &self,
        _connection: ResolvedConnection,
    ) -> Result<Arc<dyn LlmClient>, ProviderClientError> {
        Err(ProviderClientError::NoCredentialMaterial)
    }
}

/// A factory over the account's routes whose provider runtimes all fail
/// ([`FailingRuntime`]).
fn failing_factory(
    together: Option<Arc<tokio::sync::Barrier>>,
) -> (tempfile::TempDir, AgentFactory, Config) {
    let temp = tempfile::tempdir().expect("tempdir");
    let mut factory = AgentFactory::new(temp.path().join("sessions"))
        .without_provider_auth_persistence()
        .builtins(false);
    let mut registry = ProviderRuntimeRegistry::empty();
    for provider in [Provider::OpenAI, Provider::Anthropic] {
        registry = registry.with_runtime(Arc::new(FailingRuntime {
            provider,
            together: together.clone(),
            resolutions: Arc::default(),
        }));
    }
    factory.provider_registry = Arc::new(registry);
    (
        temp,
        factory,
        toml::from_str(ACCOUNT_ROUTES).expect("the account's routes"),
    )
}

/// A build on the account's route of `provider`.
fn failing_build(provider: Provider) -> AgentBuildConfig {
    let (model, binding) = match provider {
        Provider::OpenAI => ("gpt-5.5", OPENAI_ROUTE),
        _ => ("claude-sonnet-4-5", ANTHROPIC_ROUTE),
    };
    let mut build = AgentBuildConfig::new(model);
    build.provider = Some(provider);
    build.auth_binding = Some(route(binding));
    build.override_image_generation = ToolCategoryOverride::Disable;
    build
}

/// The build failed as the exchange the provider refused without a reason:
/// the released error, whose every member is its reason.
fn failed_as_refused_exchange(result: &Result<DynAgent, BuildAgentError>) -> bool {
    matches!(
        result,
        Err(BuildAgentError::LlmClient(meerkat_client::FactoryError::ProviderAuth(
            ProviderAuthError::Auth(meerkat_core::AuthError::SourceUnavailable { reason }),
        ))) if reason == REFUSED_EXCHANGE_REASON
    )
}

/// The build failed for the other reason, a sign-in that requires a new
/// sign-in.
fn failed_for_another_reason(result: &Result<DynAgent, BuildAgentError>) -> bool {
    matches!(
        result,
        Err(BuildAgentError::LlmClient(
            meerkat_client::FactoryError::ProviderAuth(ProviderAuthError::Auth(
                meerkat_core::AuthError::UserReauthRequired
            ),)
        ))
    )
}

#[tokio::test]
async fn service_build_failure_keeps_the_inferred_provider_and_requested_binding() {
    use meerkat_core::service::{CreateSessionRequest, DeferredPromptPolicy, InitialTurnPolicy};
    use meerkat_session::SessionAgentBuilder as _;

    let (_temp, factory, config) = failing_factory(None);
    let builder = crate::FactoryAgentBuilder::new(factory, config);
    let mut build = failing_build(Provider::OpenAI);
    build.provider = None;
    let request = CreateSessionRequest {
        model: build.model.clone(),
        prompt: PROMPT.to_string().into(),
        injected_context: Vec::new(),
        system_prompt: meerkat_core::config::SystemPromptOverride::Inherit,
        max_tokens: None,
        event_tx: None,
        initial_turn: InitialTurnPolicy::Defer,
        deferred_prompt_policy: DeferredPromptPolicy::Discard,
        build: Some(build.to_session_build_options()),
        labels: None,
    };
    let (events, _receiver) = tokio::sync::mpsc::channel(8);
    let Err(error) = builder.build_agent(&request, events).await else {
        panic!("the provider refused this exchange");
    };
    assert_eq!(
        error.provider_auth_failure_data(),
        Some(meerkat_core::service::SessionProviderAuthFailure {
            kind: meerkat_core::AuthErrorKind::SourceUnavailable,
            provider: Provider::OpenAI,
            realm_id: Some(RealmId::global()),
            binding_id: Some(route(OPENAI_ROUTE).binding),
        })
    );
    assert_eq!(
        error.provider_auth_failure_detail(),
        Some(meerkat_core::AuthFailureDetail::TokenExchangeRefused)
    );
}

/// Two builds at once, each on its own clone of the factory with its own
/// slot, both inside their resolutions at the same time: the one whose
/// exchange was refused reads its detail, the one that failed for another
/// reason reads none, and neither reads the other's.
#[tokio::test]
async fn two_builds_at_once_each_read_their_own_auth_failure_detail() {
    let (_temp, factory, config) = failing_factory(Some(Arc::new(tokio::sync::Barrier::new(2))));
    let refused_slot = meerkat_core::AuthFailureDetailSlot::new();
    let other_slot = meerkat_core::AuthFailureDetailSlot::new();
    let refused_build = factory
        .clone()
        .with_auth_failure_detail_slot(refused_slot.clone());
    let other_build = factory
        .clone()
        .with_auth_failure_detail_slot(other_slot.clone());

    let (refused, other) = tokio::time::timeout(std::time::Duration::from_secs(30), async {
        tokio::join!(
            refused_build.build_agent(failing_build(Provider::OpenAI), &config),
            other_build.build_agent(failing_build(Provider::Anthropic), &config),
        )
    })
    .await
    .expect("both builds reach their resolutions and fail there");

    assert!(failed_as_refused_exchange(&refused), "{:?}", refused.err());
    assert!(failed_for_another_reason(&other), "{:?}", other.err());
    assert_eq!(
        refused_slot.take(),
        Some(meerkat_core::AuthFailureDetail::TokenExchangeRefused),
        "the refused build reads its own detail"
    );
    assert_eq!(
        other_slot.take(),
        None,
        "the build that failed for another reason reads none"
    );
}

/// A failure that states nothing leaves its build's slot empty, and a detail
/// stated for an earlier build is never read by a later one: not from a
/// fresh slot, which the earlier build never saw, and not from the SAME
/// slot handed to a second build, which is emptied before each resolution.
#[tokio::test]
async fn a_later_build_never_reads_an_earlier_builds_auth_failure_detail() {
    let (_temp, factory, config) = failing_factory(None);

    let earlier = meerkat_core::AuthFailureDetailSlot::new();
    let refused = factory
        .clone()
        .with_auth_failure_detail_slot(earlier.clone())
        .build_agent(failing_build(Provider::OpenAI), &config)
        .await;
    assert!(failed_as_refused_exchange(&refused), "{:?}", refused.err());

    // The earlier slot is not taken yet. A later build with a fresh slot
    // fails for another reason and reads nothing.
    let later = meerkat_core::AuthFailureDetailSlot::new();
    let other = factory
        .clone()
        .with_auth_failure_detail_slot(later.clone())
        .build_agent(failing_build(Provider::Anthropic), &config)
        .await;
    assert!(failed_for_another_reason(&other), "{:?}", other.err());
    assert_eq!(later.take(), None, "a fresh slot holds no earlier detail");
    assert_eq!(
        earlier.take(),
        Some(meerkat_core::AuthFailureDetail::TokenExchangeRefused),
        "the earlier build's detail stayed in its own slot"
    );

    // One slot over two builds: the first states a detail nobody takes, the
    // second fails for another reason. What the slot holds then belongs to
    // the second failure, which stated nothing.
    let reused = meerkat_core::AuthFailureDetailSlot::new();
    let both = factory
        .clone()
        .with_auth_failure_detail_slot(reused.clone());
    let refused = both
        .build_agent(failing_build(Provider::OpenAI), &config)
        .await;
    assert!(failed_as_refused_exchange(&refused), "{:?}", refused.err());
    let other = both
        .build_agent(failing_build(Provider::Anthropic), &config)
        .await;
    assert!(failed_for_another_reason(&other), "{:?}", other.err());
    assert_eq!(
        reused.take(),
        None,
        "a detail stated for an earlier failure is not read for a later one"
    );
}

/// A factory that was handed no slot (a host's own, a caller written for the
/// released API) builds exactly as before: the provider runtime's statement
/// goes nowhere, and the build fails with the released error and nothing
/// else.
#[tokio::test]
async fn a_build_without_a_slot_fails_with_the_released_error_and_no_detail() {
    let (_temp, factory, config) = failing_factory(None);
    let refused = factory
        .build_agent(failing_build(Provider::OpenAI), &config)
        .await;
    assert!(failed_as_refused_exchange(&refused), "{:?}", refused.err());
    let other = factory
        .build_agent(failing_build(Provider::Anthropic), &config)
        .await;
    assert!(failed_for_another_reason(&other), "{:?}", other.err());

    // The resolver environment of the released API states into nothing.
    ResolverEnvironment::testing()
        .state_auth_failure_detail(meerkat_core::AuthFailureDetail::TokenExchangeRefused);
}

/// The identity a live session would change to on the account's route of
/// `provider`.
fn failing_identity(provider: Provider) -> SessionLlmIdentity {
    let (model, binding) = match provider {
        Provider::OpenAI => ("gpt-5.5", OPENAI_ROUTE),
        _ => ("claude-sonnet-4-5", ANTHROPIC_ROUTE),
    };
    SessionLlmIdentity {
        model: model.to_string(),
        provider,
        self_hosted_server_id: None,
        provider_params: None,
        auth_binding: Some(route(binding)),
    }
}

/// The client build failed as the exchange the provider refused without a
/// reason: the released error, whose every member is its reason.
fn client_failed_as_refused_exchange(
    result: &Result<super::LlmClientForIdentity, meerkat_client::FactoryError>,
) -> bool {
    matches!(
        result,
        Err(meerkat_client::FactoryError::ProviderAuth(
            ProviderAuthError::Auth(meerkat_core::AuthError::SourceUnavailable { reason }),
        )) if reason == REFUSED_EXCHANGE_REASON
    )
}

/// The client build failed for the other reason, a sign-in that requires a
/// new sign-in.
fn client_failed_for_another_reason(
    result: &Result<super::LlmClientForIdentity, meerkat_client::FactoryError>,
) -> bool {
    matches!(
        result,
        Err(meerkat_client::FactoryError::ProviderAuth(
            ProviderAuthError::Auth(meerkat_core::AuthError::UserReauthRequired),
        ))
    )
}

/// The client build a live session makes when its model or route is changed
/// (the factory's client build for an identity, on a clone that holds the
/// change's own slot): a refused exchange fails with the released error and
/// its detail is in that slot; a failure for another reason leaves a fresh
/// slot empty and the first one untouched; and the same build without a slot
/// fails with the released error and nothing else.
#[tokio::test]
async fn a_client_build_for_an_identity_reads_its_own_auth_failure_detail() {
    let (_temp, factory, config) = failing_factory(None);

    let refused_slot = meerkat_core::AuthFailureDetailSlot::new();
    let refused = factory
        .clone()
        .with_auth_failure_detail_slot(refused_slot.clone())
        .build_llm_client_with_selection_for_identity_in_realm(
            &config,
            &failing_identity(Provider::OpenAI),
            None,
            None,
        )
        .await;
    assert!(
        client_failed_as_refused_exchange(&refused),
        "{:?}",
        refused.err()
    );

    let other_slot = meerkat_core::AuthFailureDetailSlot::new();
    let other = factory
        .clone()
        .with_auth_failure_detail_slot(other_slot.clone())
        .build_llm_client_with_selection_for_identity_in_realm(
            &config,
            &failing_identity(Provider::Anthropic),
            None,
            None,
        )
        .await;
    assert!(
        client_failed_for_another_reason(&other),
        "{:?}",
        other.err()
    );
    assert_eq!(
        other_slot.take(),
        None,
        "the client build that failed for another reason reads none"
    );
    assert_eq!(
        refused_slot.take(),
        Some(meerkat_core::AuthFailureDetail::TokenExchangeRefused),
        "the refused client build reads its own detail"
    );

    // No slot: the released error, as a caller written for the released API
    // sees it.
    let unslotted = factory
        .build_llm_client_with_selection_for_identity_in_realm(
            &config,
            &failing_identity(Provider::OpenAI),
            None,
            None,
        )
        .await;
    assert!(
        client_failed_as_refused_exchange(&unslotted),
        "{:?}",
        unslotted.err()
    );
}

/// A resolution a build goes on without states into no slot.
///
/// A session on the account's Anthropic route builds. The same build asks
/// for the realm's OpenAI binding for its image tool; that exchange is
/// refused without a reason, and the build goes on without the tool. The
/// build resolved, so its slot is empty: what the refused binding would have
/// stated is there for no later failure of the build to read.
#[tokio::test]
async fn a_resolution_a_build_goes_on_without_states_into_no_slot() {
    let temp = tempfile::tempdir().expect("tempdir");
    let image_resolutions = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let mut factory = AgentFactory::new(temp.path().join("sessions"))
        .without_provider_auth_persistence()
        .builtins(false);
    factory.provider_registry = Arc::new(
        ProviderRuntimeRegistry::empty()
            .with_runtime(Arc::new(AccountRuntime {
                provider: Provider::Anthropic,
                log: Arc::new(ProviderLog::default()),
                offered: Vec::new(),
            }))
            .with_runtime(Arc::new(FailingRuntime {
                provider: Provider::OpenAI,
                together: None,
                resolutions: Arc::clone(&image_resolutions),
            })),
    );
    let config: Config = toml::from_str(ACCOUNT_ROUTES).expect("the account's routes");

    let slot = meerkat_core::AuthFailureDetailSlot::new();
    let mut build = AgentBuildConfig::new("claude-sonnet-4-5");
    build.provider = Some(Provider::Anthropic);
    build.auth_binding = Some(route(ANTHROPIC_ROUTE));
    let built = factory
        .clone()
        .with_auth_failure_detail_slot(slot.clone())
        .build_agent(build, &config)
        .await;
    assert!(built.is_ok(), "{:?}", built.err());
    assert_eq!(
        image_resolutions.load(std::sync::atomic::Ordering::SeqCst),
        1,
        "the build asked for the image tool's binding once and went on without it"
    );
    assert_eq!(
        slot.take(),
        None,
        "a build that resolved leaves its slot empty"
    );
}

/// A self-hosted server with one model, on a binding of its own.
#[cfg(feature = "openai")]
const SELF_HOSTED_ROUTE: &str = r#"
[self_hosted.servers.box]
base_url = "http://127.0.0.1:9/v1"

[self_hosted.models.box-model]
server = "box"
remote_model = "remote"

[realm.global.backend.box]
provider = "self_hosted"
backend_kind = "self_hosted"
server = "box"

[realm.global.auth.box]
provider = "self_hosted"
auth_method = "none"
source = { kind = "platform_default" }

[realm.global.binding.box]
backend_profile = "box"
auth_profile = "box"
"#;

/// A resolution whose failure is returned reads only what was stated for
/// it, on the self-hosted path as in the two candidate loops.
///
/// A slot still holds what an earlier failure stated. The client build of a
/// self-hosted identity is handed that slot; its resolution fails for
/// another reason and states nothing. The slot is empty afterwards: the
/// earlier failure's detail is not read for this one.
#[cfg(feature = "openai")]
#[tokio::test]
async fn a_self_hosted_client_build_never_reads_what_an_earlier_failure_stated() {
    let temp = tempfile::tempdir().expect("tempdir");
    let resolutions = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let mut factory = AgentFactory::new(temp.path().join("sessions"))
        .without_provider_auth_persistence()
        .builtins(false);
    factory.provider_registry = Arc::new(ProviderRuntimeRegistry::empty().with_runtime(Arc::new(
        FailingRuntime {
            provider: Provider::SelfHosted,
            together: None,
            resolutions: Arc::clone(&resolutions),
        },
    )));
    let config: Config = toml::from_str(SELF_HOSTED_ROUTE).expect("the self-hosted route");
    let identity = SessionLlmIdentity {
        model: "box-model".to_string(),
        provider: Provider::SelfHosted,
        self_hosted_server_id: Some("box".to_string()),
        provider_params: None,
        auth_binding: Some(route("box")),
    };

    let slot = meerkat_core::AuthFailureDetailSlot::new();
    slot.state(meerkat_core::AuthFailureDetail::TokenExchangeRefused);
    let failed = factory
        .clone()
        .with_auth_failure_detail_slot(slot.clone())
        .build_llm_client_with_selection_for_identity_in_realm(&config, &identity, None, None)
        .await;
    assert!(
        client_failed_for_another_reason(&failed),
        "{:?}",
        failed.err()
    );
    assert_eq!(
        resolutions.load(std::sync::atomic::Ordering::SeqCst),
        1,
        "the self-hosted binding was asked for once"
    );
    assert_eq!(
        slot.take(),
        None,
        "what an earlier failure stated is not read for this one"
    );
}

/// What the account behind a route whose text client does not build says
/// about the model when it is asked.
#[derive(Clone)]
enum AccountSays {
    /// It does not offer the model, and offers these ids.
    NotOffered(Vec<String>),
    /// Its model list is not loaded.
    ListNotLoaded,
    /// It offers the model (the route refused for another reason).
    Offered,
}

/// The text of the client error a route gives when it cannot serve a model.
const ROUTE_REFUSAL: &str = "Copilot account does not expose /responses for openai model";

/// A provider runtime whose route resolves and whose text client does not
/// build, as a Copilot route's does for a model the account's list does not
/// serve; the account's model list answers as `says`.
struct RefusingRouteRuntime {
    log: Arc<ProviderLog>,
    says: AccountSays,
}

#[async_trait]
impl ProviderRuntime for RefusingRouteRuntime {
    fn provider_id(&self) -> Provider {
        Provider::OpenAI
    }

    async fn resolve_binding(
        &self,
        binding: &ValidatedBinding,
        _env: &ResolverEnvironment,
    ) -> Result<ResolvedConnection, ProviderAuthError> {
        self.log
            .resolved
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push((Provider::OpenAI, binding.auth_binding_ref().clone()));
        Ok(ResolvedConnection {
            provider: Provider::OpenAI,
            backend: binding.backend(),
            backend_profile: Arc::clone(binding.backend_profile()),
            credential_identity: binding.credential_identity().clone(),
            auth_lease: Arc::new(StaticLease::inline_secret(
                "unused-test-key".to_string(),
                meerkat_core::AuthMetadata::default(),
                None,
                "account-model-test:refusing-route".to_string(),
            )),
        })
    }

    fn account_model(&self, connection: &ResolvedConnection, model: &str) -> AccountModelLookup {
        self.log
            .asked
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push((Provider::OpenAI, model.to_string()));
        match &self.says {
            AccountSays::NotOffered(available) => {
                AccountModelLookup::Refused(AccountModelRefusal::NotOffered {
                    credential: connection.credential_identity.clone(),
                    model: model.to_string(),
                    available: available.clone(),
                })
            }
            AccountSays::ListNotLoaded => {
                AccountModelLookup::Refused(AccountModelRefusal::ModelsUnavailable {
                    credential: connection.credential_identity.clone(),
                    model: model.to_string(),
                })
            }
            AccountSays::Offered => {
                AccountModelLookup::Offered(account_definition(Provider::OpenAI))
            }
        }
    }

    fn build_client(
        &self,
        _connection: ResolvedConnection,
    ) -> Result<Arc<dyn LlmClient>, ProviderClientError> {
        Err(ProviderClientError::ClientInit(ROUTE_REFUSAL.to_string()))
    }

    fn build_text_client(
        &self,
        target: ResolvedTextTarget,
    ) -> Result<Arc<dyn LlmClient>, ProviderClientError> {
        Err(ProviderClientError::ClientInit(format!(
            "{ROUTE_REFUSAL} '{}'",
            target.identity().model
        )))
    }
}

/// A build of the OpenAI catalog default on the account's OpenAI route,
/// whose text client does not build, with the account answering as `says`.
async fn build_on_a_refusing_route(
    says: AccountSays,
) -> (
    &'static str,
    Arc<ProviderLog>,
    Result<DynAgent, BuildAgentError>,
) {
    let temp = tempfile::tempdir().expect("tempdir");
    let log = Arc::new(ProviderLog::default());
    let mut factory = AgentFactory::new(temp.path().join("sessions"))
        .without_provider_auth_persistence()
        .builtins(false);
    factory.provider_registry = Arc::new(ProviderRuntimeRegistry::empty().with_runtime(Arc::new(
        RefusingRouteRuntime {
            log: Arc::clone(&log),
            says,
        },
    )));
    let config: Config = toml::from_str(ACCOUNT_ROUTES).expect("the account's routes");
    let catalog_model =
        meerkat_models::default_model(Provider::OpenAI).expect("an OpenAI catalog model");
    let mut build = AgentBuildConfig::new(catalog_model);
    build.provider = Some(Provider::OpenAI);
    build.auth_binding = Some(route(OPENAI_ROUTE));
    build.override_image_generation = ToolCategoryOverride::Disable;
    let built = factory.build_agent(build, &config).await;
    (catalog_model, log, built)
}

/// A catalog model the account does not serve: the route refuses its
/// client, the account is then asked, and the build fails with the
/// account's typed refusal, which names the ids it offers. The account is
/// asked about that model only, and no other credential is tried.
#[tokio::test]
async fn a_catalog_model_the_account_does_not_serve_is_refused_with_the_accounts_statement() {
    let offered = vec!["gpt-5.5".to_string(), "gpt-5.6-luna".to_string()];
    let (catalog_model, log, built) =
        build_on_a_refusing_route(AccountSays::NotOffered(offered.clone())).await;
    match built {
        Err(BuildAgentError::LlmClient(meerkat_client::FactoryError::AccountModel(refusal))) => {
            match *refusal {
                AccountModelRefusal::NotOffered {
                    credential,
                    model,
                    available,
                } => {
                    assert_eq!(model, catalog_model);
                    assert_eq!(credential, github_copilot_credential());
                    assert_eq!(available, offered);
                }
                other => panic!("expected the account's NotOffered refusal, got {other}"),
            }
        }
        Err(other) => panic!("expected the account's typed refusal, got {other}"),
        Ok(_) => panic!("a model the account does not serve must not build"),
    }
    let asked = log.asked();
    assert!(
        !asked.is_empty(),
        "the account is asked once its route refused"
    );
    assert!(
        asked
            .iter()
            .all(|(provider, model)| *provider == Provider::OpenAI && model == catalog_model),
        "the account is asked about the build's model only: {asked:?}"
    );
    assert!(
        log.resolved()
            .iter()
            .all(|(provider, binding)| *provider == Provider::OpenAI
                && *binding == route(OPENAI_ROUTE)),
        "only the named account route resolves: {:?}",
        log.resolved()
    );
    assert!(log.served().is_empty(), "nothing is sent");
}

/// A route that does not build its client while the account states nothing
/// that refuses the model (its list is not loaded, or it offers the model)
/// keeps the client error: nothing is read from the error's text.
#[tokio::test]
async fn a_route_that_does_not_build_keeps_its_client_error_when_the_account_does_not_refuse() {
    for says in [AccountSays::ListNotLoaded, AccountSays::Offered] {
        let (catalog_model, _log, built) = build_on_a_refusing_route(says).await;
        match built {
            Err(BuildAgentError::LlmClient(meerkat_client::FactoryError::ClientBuild(
                ProviderClientError::ClientInit(said),
            ))) => {
                assert_eq!(said, format!("{ROUTE_REFUSAL} '{catalog_model}'"));
            }
            Err(other) => panic!("expected the route's client error, got {other}"),
            Ok(_) => panic!("a route that does not build its client must not build"),
        }
    }
}
