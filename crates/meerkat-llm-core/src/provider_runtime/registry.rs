//! ProviderRuntimeRegistry - maps Provider → `Arc<dyn ProviderRuntime>`.
//!
//! Also houses `ResolverEnvironment`, the explicit env-injection seam that
//! replaces direct `std::env::var` calls in the new resolution stack.

use std::collections::BTreeMap;
use std::sync::Arc;

use async_trait::async_trait;
use chrono::{DateTime, Utc};

use meerkat_core::{
    AuthError, ExternalResolverId, Provider, RealmConnectionSet, ResolvedAuthEnvelope,
    connection::AuthBindingRef, handles::GeneratedAuthLeaseHandle,
};

use crate::provider_runtime::binding::{ResolvedConnection, ValidatedBinding};
use crate::provider_runtime::catalog::ProviderRuntimeCatalog;
use crate::provider_runtime::errors::{
    ProviderAuthError, ProviderBindingError, ProviderClientError,
};
use crate::provider_runtime::runtime::{AccountModelLookup, ProviderRuntime};
use crate::{ImageGenerationExecutor, LlmClient};

// Provider runtimes live in per-provider crates. Callers (typically the
// `meerkat` facade's `default_provider_registry()`) register them via
// `with_runtime()` after constructing an empty registry. Registration is not
// a catalog extension point: every realm binding still validates through
// `ProviderRuntimeCatalog` before runtime lookup.

/// Closure that looks up an environment variable by name. Injected into
/// [`ResolverEnvironment`] so the new resolution stack never calls
/// `std::env::var` directly.
pub type EnvLookup = Arc<dyn Fn(&str) -> Option<String> + Send + Sync>;

/// Closure that returns the current time. Injected for test determinism.
pub type NowFn = Arc<dyn Fn() -> DateTime<Utc> + Send + Sync>;

/// Whether a confined process could change what the host reads at a path
/// (`true`: anything under it as well). A host that confines its agents'
/// launches supplies one, so a program of its own that it runs outside that
/// confinement (a credential command, [`meerkat_core::HostLaunchExemption`])
/// is refused when a confined process could change it.
#[cfg(not(target_arch = "wasm32"))]
pub type HostLaunchGuard = Arc<dyn Fn(&std::path::Path, bool) -> bool + Send + Sync>;

/// Explicit environment passed to provider resolvers.
///
/// `env_lookup` replaces direct `std::env::var` calls — the resolution
/// stack reads env only through this closure. Tests seed a closure that
/// returns programmed values; production wiring uses
/// [`ResolverEnvironment::with_process_env`].
///
/// `provider_auth_persistence` is consulted by OAuth-backed auth
/// methods (Claude.ai, ChatGPT, Google OAuth-personal) to find a
/// persisted access/refresh token. Absent store → OAuth paths return
/// `AuthError::InteractiveLoginRequired`.
#[derive(Clone)]
pub struct ResolverEnvironment {
    pub env_lookup: EnvLookup,
    pub external_resolvers: BTreeMap<ExternalResolverId, Arc<dyn ExternalAuthResolverHandle>>,
    pub now: NowFn,
    pub force_refresh: bool,
    pub auth_lease_handle: Option<GeneratedAuthLeaseHandle>,
    #[cfg(not(target_arch = "wasm32"))]
    provider_auth_persistence: Option<meerkat_core::auth::ProviderAuthPersistence>,
    #[cfg(not(target_arch = "wasm32"))]
    host_launch_guard: Option<HostLaunchGuard>,
    /// See [`Self::admitting_pending_account_limits`]. Native only, like the
    /// two fields above, so the struct keeps every field public on wasm32.
    #[cfg(not(target_arch = "wasm32"))]
    admits_pending_account_limits: bool,
    /// See [`Self::with_auth_failure_detail_slot`]. Native only, like the
    /// fields above.
    #[cfg(not(target_arch = "wasm32"))]
    auth_failure_detail_slot: Option<meerkat_core::AuthFailureDetailSlot>,
}

impl ResolverEnvironment {
    /// Testing default — env lookup always returns None, no external
    /// resolvers, `now` returns the current UTC time.
    pub fn testing() -> Self {
        Self {
            env_lookup: Arc::new(|_| None),
            external_resolvers: BTreeMap::new(),
            now: Arc::new(Utc::now),
            force_refresh: false,
            auth_lease_handle: None,
            #[cfg(not(target_arch = "wasm32"))]
            provider_auth_persistence: None,
            #[cfg(not(target_arch = "wasm32"))]
            host_launch_guard: None,
            #[cfg(not(target_arch = "wasm32"))]
            admits_pending_account_limits: false,
            #[cfg(not(target_arch = "wasm32"))]
            auth_failure_detail_slot: None,
        }
    }

    /// Wraps `std::env::var` in a closure so the new stack never reads env
    /// directly.
    pub fn with_process_env() -> Self {
        Self {
            env_lookup: Arc::new(|key| std::env::var(key).ok()),
            external_resolvers: BTreeMap::new(),
            now: Arc::new(Utc::now),
            force_refresh: false,
            auth_lease_handle: None,
            #[cfg(not(target_arch = "wasm32"))]
            provider_auth_persistence: None,
            #[cfg(not(target_arch = "wasm32"))]
            host_launch_guard: None,
            #[cfg(not(target_arch = "wasm32"))]
            admits_pending_account_limits: false,
            #[cfg(not(target_arch = "wasm32"))]
            auth_failure_detail_slot: None,
        }
    }

    /// Attach the complete provider-auth persistence capability.
    ///
    /// Provider resolution cannot receive a token vault without the matching
    /// refresh-mutation authority. Ephemeral/test callers must explicitly pair
    /// their store with an in-memory coordinator before using this seam.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn with_provider_auth_persistence(
        mut self,
        persistence: meerkat_core::auth::ProviderAuthPersistence,
    ) -> Self {
        self.provider_auth_persistence = Some(persistence);
        self
    }

    /// Read the complete persistence capability attached to this environment.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn provider_auth_persistence(
        &self,
    ) -> Option<&meerkat_core::auth::ProviderAuthPersistence> {
        self.provider_auth_persistence.as_ref()
    }

    /// Refuse a credential command a confined process could change: its
    /// program, or its working directory (see [`HostLaunchGuard`]).
    #[cfg(not(target_arch = "wasm32"))]
    #[must_use]
    pub fn with_host_launch_guard(mut self, guard: HostLaunchGuard) -> Self {
        self.host_launch_guard = Some(guard);
        self
    }

    /// The host's guard for programs it runs outside its confinement, when
    /// it confines its agents' launches.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn host_launch_guard(&self) -> Option<&HostLaunchGuard> {
        self.host_launch_guard.as_ref()
    }

    /// Register an external auth resolver under a handle name.
    pub fn with_external_resolver(
        mut self,
        handle: impl Into<ExternalResolverId>,
        resolver: Arc<dyn ExternalAuthResolverHandle>,
    ) -> Self {
        self.external_resolvers.insert(handle.into(), resolver);
        self
    }

    /// Attach the session-owned auth lease handle so dynamic cloud
    /// authorizers can publish observed token freshness into AuthMachine
    /// truth after a lazy token exchange.
    pub fn with_auth_lease_handle(mut self, handle: GeneratedAuthLeaseHandle) -> Self {
        self.auth_lease_handle = Some(handle);
        self
    }

    /// Force provider runtimes to take their refresh path even when persisted
    /// credentials are still fresh.
    pub fn with_force_refresh(mut self, force_refresh: bool) -> Self {
        self.force_refresh = force_refresh;
        self
    }

    /// Seed a custom env lookup closure (for tests).
    pub fn with_env_lookup<F>(mut self, lookup: F) -> Self
    where
        F: Fn(&str) -> Option<String> + Send + Sync + 'static,
    {
        self.env_lookup = Arc::new(lookup);
        self
    }

    /// Let this resolution succeed while a temporary outage keeps the
    /// provider from obtaining the account's derived credential, and with it
    /// the account's stated limits (its model list and output limits); the
    /// first request then obtains it. Set this only for a build that reads
    /// none of those limits, for example one whose output budget is fixed
    /// before resolution. Off by default: a resolution fails during such an
    /// outage.
    ///
    /// On wasm32 it changes nothing: the environment is returned as it is,
    /// and [`Self::admits_pending_account_limits`] is always false. No
    /// provider that reads it is built for wasm32.
    #[must_use]
    pub fn admitting_pending_account_limits(self) -> Self {
        #[cfg(not(target_arch = "wasm32"))]
        {
            let mut env = self;
            env.admits_pending_account_limits = true;
            env
        }
        #[cfg(target_arch = "wasm32")]
        self
    }

    /// Whether this resolution may succeed while the account's stated limits
    /// are pending (see [`Self::admitting_pending_account_limits`]). Always
    /// false on wasm32.
    pub fn admits_pending_account_limits(&self) -> bool {
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.admits_pending_account_limits
        }
        #[cfg(target_arch = "wasm32")]
        {
            false
        }
    }
}

impl Default for ResolverEnvironment {
    fn default() -> Self {
        Self::testing()
    }
}

impl ResolverEnvironment {
    /// Hand this resolution a slot for what its failure adds to the kind
    /// ([`meerkat_core::AuthFailureDetail`]). The error a resolution fails
    /// with is a released, closed type and carries no such detail; a
    /// provider runtime that holds one states it here
    /// ([`Self::state_auth_failure_detail`]) and the caller takes it from
    /// its own clone of the slot once the resolution has failed.
    ///
    /// On wasm32 it changes nothing: the environment is returned as it is
    /// and nothing is ever stated. No provider that states a detail is built
    /// for wasm32.
    #[must_use]
    pub fn with_auth_failure_detail_slot(self, slot: meerkat_core::AuthFailureDetailSlot) -> Self {
        #[cfg(not(target_arch = "wasm32"))]
        {
            let mut env = self;
            env.auth_failure_detail_slot = Some(slot);
            env
        }
        #[cfg(target_arch = "wasm32")]
        {
            let _ = slot;
            self
        }
    }

    /// State what the failure this resolution is about to return adds to its
    /// kind. Without a slot nobody asked, and nothing is kept.
    pub fn state_auth_failure_detail(&self, detail: meerkat_core::AuthFailureDetail) {
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(slot) = &self.auth_failure_detail_slot {
            slot.state(detail);
        }
        #[cfg(target_arch = "wasm32")]
        {
            let _ = detail;
        }
    }
}

/// Minimal Phase-2 external-auth handle. Just `resolve` — refresh/status
/// surfaces land later.
#[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
#[cfg_attr(not(target_arch = "wasm32"), async_trait)]
pub trait ExternalAuthResolverHandle: Send + Sync {
    async fn resolve(&self, binding: &ValidatedBinding) -> Result<ResolvedAuthEnvelope, AuthError>;
}

/// Registry mapping Provider → runtime implementation.
pub struct ProviderRuntimeRegistry {
    runtimes: BTreeMap<Provider, Arc<dyn ProviderRuntime>>,
}

impl ProviderRuntimeRegistry {
    /// Empty registry — no runtimes registered.
    pub fn empty() -> Self {
        Self {
            runtimes: BTreeMap::new(),
        }
    }

    /// Install a runtime for a catalog-supported provider, replacing any
    /// previously registered runtime for that provider.
    ///
    /// Custom runtimes can replace credential resolution and client
    /// construction for an existing provider identity, but they cannot add
    /// backend/auth matrix edges. Unsupported provider identities are ignored
    /// here so direct `with_runtime()` calls cannot become a parallel catalog.
    pub fn with_runtime(mut self, runtime: Arc<dyn ProviderRuntime>) -> Self {
        let provider = runtime.provider_id();
        if ProviderRuntimeCatalog::is_supported_provider(provider) {
            self.runtimes.insert(provider, runtime);
        }
        self
    }

    pub fn get(&self, provider: Provider) -> Option<&Arc<dyn ProviderRuntime>> {
        self.runtimes.get(&provider)
    }

    /// Resolve a binding from a realm connection set through the matching
    /// provider runtime. Validates through `ProviderRuntimeCatalog`, then
    /// dispatches `resolve_binding` on the runtime registered for the
    /// validated provider.
    pub async fn resolve(
        &self,
        realm: &RealmConnectionSet,
        auth_binding: &AuthBindingRef,
        env: &ResolverEnvironment,
    ) -> Result<ResolvedConnection, ProviderAuthError> {
        let (binding, backend, auth) = realm
            .lookup_auth_binding(auth_binding)
            .map_err(|e| ProviderAuthError::SourceResolutionFailed(e.to_string()))?;
        if auth_binding.realm != realm.realm_id {
            return Err(ProviderAuthError::SourceResolutionFailed(format!(
                "auth_binding realm '{}' does not match resolved realm '{}'",
                auth_binding.realm, realm.realm_id
            )));
        }
        let validated = ProviderRuntimeCatalog::validate_binding_with_credential_identity(
            auth_binding,
            binding.credential_identity(auth_binding),
            backend,
            auth,
            &binding.policy,
        )
        .map_err(ProviderAuthError::Binding)?;
        let runtime = self
            .runtimes
            .get(&validated.provider())
            .ok_or(ProviderAuthError::NoRuntimeRegistered(validated.provider()))?;
        runtime.resolve_binding(&validated, env).await
    }

    /// Observe a binding's credential readiness through the matching
    /// provider runtime, with the same catalog validation as
    /// [`Self::resolve`] and without materializing, refreshing, or persisting
    /// the credential.
    pub async fn observe_credential_readiness(
        &self,
        realm: &RealmConnectionSet,
        auth_binding: &AuthBindingRef,
        env: &ResolverEnvironment,
    ) -> Result<crate::provider_runtime::runtime::CredentialReadiness, ProviderAuthError> {
        let (binding, backend, auth) = realm
            .lookup_auth_binding(auth_binding)
            .map_err(|e| ProviderAuthError::SourceResolutionFailed(e.to_string()))?;
        if auth_binding.realm != realm.realm_id {
            return Err(ProviderAuthError::SourceResolutionFailed(format!(
                "auth_binding realm '{}' does not match resolved realm '{}'",
                auth_binding.realm, realm.realm_id
            )));
        }
        let validated = ProviderRuntimeCatalog::validate_binding_with_credential_identity(
            auth_binding,
            binding.credential_identity(auth_binding),
            backend,
            auth,
            &binding.policy,
        )
        .map_err(ProviderAuthError::Binding)?;
        let runtime = self
            .runtimes
            .get(&validated.provider())
            .ok_or(ProviderAuthError::NoRuntimeRegistered(validated.provider()))?;
        runtime.observe_credential_readiness(&validated, env).await
    }

    /// What the account behind `connection` states about `model`, through
    /// the runtime of the connection's provider
    /// ([`ProviderRuntime::account_model`]):
    /// [`AccountModelLookup::NotReported`] when no runtime is registered for
    /// it.
    pub fn account_model(
        &self,
        connection: &ResolvedConnection,
        model: &str,
    ) -> AccountModelLookup {
        self.runtimes
            .get(&connection.provider)
            .map_or(AccountModelLookup::NotReported, |runtime| {
                runtime.account_model(connection, model)
            })
    }

    /// Build a client from a resolved connection through the matching
    /// provider runtime.
    pub fn build_client(
        &self,
        connection: ResolvedConnection,
    ) -> Result<Arc<dyn LlmClient>, ProviderClientError> {
        let runtime =
            self.runtimes
                .get(&connection.provider)
                .ok_or(ProviderClientError::MissingFeature(
                    "runtime-not-registered",
                ))?;
        runtime.build_client(connection)
    }

    pub fn build_text_client(
        &self,
        target: crate::provider_runtime::binding::ResolvedTextTarget,
    ) -> Result<Arc<dyn LlmClient>, ProviderClientError> {
        let runtime = self.runtimes.get(&target.identity().provider).ok_or(
            ProviderClientError::MissingFeature("runtime-not-registered"),
        )?;
        let authorization_target =
            crate::request_authorization::ResolvedModelAuthorizationTarget::from_target(&target);
        let client = runtime.build_text_client(target)?;
        Ok(Arc::new(
            crate::request_authorization::SelectedTargetClient::new(client, authorization_target),
        ))
    }

    /// Build a realtime-capable text client through the owning provider
    /// runtime. The registry keeps realtime transport construction behind the
    /// same provider/auth seam as ordinary clients.
    pub fn build_realtime_text_client(
        &self,
        connection: ResolvedConnection,
    ) -> Result<Arc<dyn LlmClient>, ProviderClientError> {
        let runtime =
            self.runtimes
                .get(&connection.provider)
                .ok_or(ProviderClientError::MissingFeature(
                    "runtime-not-registered",
                ))?;
        runtime.build_realtime_text_client(connection)
    }

    /// Build a provider-neutral realtime session factory through the owning
    /// provider runtime. Keeps realtime socket credential minting behind the
    /// same provider/auth seam as ordinary clients: the runtime applies its
    /// backend/auth realtime gating and constructs the concrete adapter, so
    /// callers never extract credential material from the connection.
    pub fn build_realtime_session_factory(
        &self,
        target: crate::provider_runtime::binding::ResolvedRealtimeTarget,
    ) -> Result<Arc<dyn crate::realtime_session::RealtimeSessionFactory>, ProviderClientError> {
        let runtime = self.runtimes.get(&target.identity().provider).ok_or(
            ProviderClientError::MissingFeature("runtime-not-registered"),
        )?;
        runtime.build_realtime_session_factory(target)
    }

    /// Build the optional image-generation executor owned by the same
    /// provider runtime and resolved connection.
    pub fn build_image_generation_executor(
        &self,
        connection: ResolvedConnection,
    ) -> Result<Option<Arc<dyn ImageGenerationExecutor>>, ProviderClientError> {
        let runtime =
            self.runtimes
                .get(&connection.provider)
                .ok_or(ProviderClientError::MissingFeature(
                    "runtime-not-registered",
                ))?;
        runtime.build_image_generation_executor(connection)
    }

    pub fn image_generation_profiles(
        &self,
    ) -> Vec<Arc<dyn meerkat_core::ImageGenerationProviderProfile>> {
        self.runtimes
            .values()
            .filter_map(|runtime| runtime.image_generation_profile())
            .collect()
    }
}

/// Also expose `ProviderBindingError` so callers can map validate failures
/// alongside the other registry errors.
pub use crate::provider_runtime::errors::ProviderBindingError as RegistryBindingError;

// Top-level resolve expects certain error variants — ensure they compile.
#[allow(dead_code)]
fn _compile_proof_of_error_wiring() -> ProviderBindingError {
    ProviderBindingError::UnsupportedCombination {
        backend: "x".into(),
        auth: "y".into(),
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use meerkat_core::{
        AuthProfile, BackendProfile, BindingId, BindingPolicy, CredentialSourceSpec,
        ProviderBinding, RealmId,
    };
    use std::collections::BTreeMap;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[test]
    fn testing_env_has_none_lookup() {
        let env = ResolverEnvironment::testing();
        assert!((env.env_lookup)("ANYTHING").is_none());
    }

    #[test]
    fn custom_env_lookup() {
        let env = ResolverEnvironment::testing().with_env_lookup(|k| {
            if k == "OPENAI_API_KEY" {
                Some("sk-fake".into())
            } else {
                None
            }
        });
        assert_eq!(
            (env.env_lookup)("OPENAI_API_KEY").as_deref(),
            Some("sk-fake")
        );
        assert!((env.env_lookup)("OTHER").is_none());
    }

    fn auth_binding() -> AuthBindingRef {
        AuthBindingRef {
            realm: RealmId::parse("dev").unwrap(),
            binding: BindingId::parse("default").unwrap(),
            profile: None,
            origin: meerkat_core::connection::BindingOrigin::Configured,
        }
    }

    fn realm(provider: Provider, backend_kind: &str, auth_method: &str) -> RealmConnectionSet {
        let mut backends = BTreeMap::new();
        backends.insert(
            "backend".to_string(),
            BackendProfile {
                id: "backend".into(),
                provider,
                backend_kind: backend_kind.into(),
                base_url: None,
                options: serde_json::Value::Null,
                server: None,
            },
        );
        let mut auth_profiles = BTreeMap::new();
        auth_profiles.insert(
            "auth".to_string(),
            AuthProfile {
                id: "auth".into(),
                provider,
                auth_method: auth_method.into(),
                source: CredentialSourceSpec::InlineSecret {
                    secret: "secret".into(),
                },
                constraints: Default::default(),
                metadata_defaults: Default::default(),
            },
        );
        let mut bindings = BTreeMap::new();
        bindings.insert(
            "default".to_string(),
            ProviderBinding {
                id: "default".into(),
                backend_profile: "backend".into(),
                auth_profile: "auth".into(),
                credential_account: None,
                default_model: None,
                policy: BindingPolicy::default(),
                provider_default: false,
            },
        );

        RealmConnectionSet {
            realm_id: RealmId::parse("dev").unwrap(),
            backends,
            auth_profiles,
            bindings,
            default_binding: Some("default".into()),
        }
    }

    struct RecordingOpenAiRuntime {
        resolve_calls: Arc<AtomicUsize>,
    }

    #[async_trait::async_trait]
    impl ProviderRuntime for RecordingOpenAiRuntime {
        fn provider_id(&self) -> Provider {
            Provider::OpenAI
        }

        async fn resolve_binding(
            &self,
            _binding: &ValidatedBinding,
            _env: &ResolverEnvironment,
        ) -> Result<ResolvedConnection, ProviderAuthError> {
            self.resolve_calls.fetch_add(1, Ordering::SeqCst);
            Err(ProviderAuthError::SourceResolutionFailed(
                "runtime should not resolve invalid catalog binding".into(),
            ))
        }

        fn build_client(
            &self,
            _connection: ResolvedConnection,
        ) -> Result<Arc<dyn LlmClient>, ProviderClientError> {
            Err(ProviderClientError::MissingFeature("test"))
        }
    }

    struct OtherRuntime {
        resolve_calls: Arc<AtomicUsize>,
    }

    #[async_trait::async_trait]
    impl ProviderRuntime for OtherRuntime {
        fn provider_id(&self) -> Provider {
            Provider::Other
        }

        async fn resolve_binding(
            &self,
            _binding: &ValidatedBinding,
            _env: &ResolverEnvironment,
        ) -> Result<ResolvedConnection, ProviderAuthError> {
            self.resolve_calls.fetch_add(1, Ordering::SeqCst);
            Err(ProviderAuthError::SourceResolutionFailed(
                "uncataloged runtime should not resolve".into(),
            ))
        }

        fn build_client(
            &self,
            _connection: ResolvedConnection,
        ) -> Result<Arc<dyn LlmClient>, ProviderClientError> {
            Err(ProviderClientError::MissingFeature("test"))
        }
    }

    #[tokio::test]
    async fn unknown_backend_fails_before_runtime_lookup() {
        let err = ProviderRuntimeRegistry::empty()
            .resolve(
                &realm(Provider::OpenAI, "bogus_backend", "api_key"),
                &auth_binding(),
                &ResolverEnvironment::testing(),
            )
            .await
            .unwrap_err();

        assert!(matches!(
            err,
            ProviderAuthError::Binding(ProviderBindingError::UnknownBackendKind(_))
        ));
    }

    #[tokio::test]
    async fn unknown_auth_fails_before_runtime_lookup() {
        let err = ProviderRuntimeRegistry::empty()
            .resolve(
                &realm(Provider::OpenAI, "openai_api", "bogus_auth"),
                &auth_binding(),
                &ResolverEnvironment::testing(),
            )
            .await
            .unwrap_err();

        assert!(matches!(
            err,
            ProviderAuthError::Binding(ProviderBindingError::UnknownAuthMethod(_))
        ));
    }

    #[tokio::test]
    async fn incompatible_binding_fails_before_runtime_dispatch() {
        let resolve_calls = Arc::new(AtomicUsize::new(0));
        let registry =
            ProviderRuntimeRegistry::empty().with_runtime(Arc::new(RecordingOpenAiRuntime {
                resolve_calls: Arc::clone(&resolve_calls),
            }));

        let err = registry
            .resolve(
                &realm(Provider::OpenAI, "openai_api", "managed_chatgpt_oauth"),
                &auth_binding(),
                &ResolverEnvironment::testing(),
            )
            .await
            .unwrap_err();

        assert!(matches!(
            err,
            ProviderAuthError::Binding(ProviderBindingError::UnsupportedCombination { .. })
        ));
        assert_eq!(resolve_calls.load(Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn uncataloged_provider_runtime_is_not_a_catalog_extension() {
        let resolve_calls = Arc::new(AtomicUsize::new(0));
        let registry = ProviderRuntimeRegistry::empty().with_runtime(Arc::new(OtherRuntime {
            resolve_calls: Arc::clone(&resolve_calls),
        }));

        assert!(registry.get(Provider::Other).is_none());

        let err = registry
            .resolve(
                &realm(Provider::Other, "other_api", "api_key"),
                &auth_binding(),
                &ResolverEnvironment::testing(),
            )
            .await
            .unwrap_err();

        assert!(matches!(
            err,
            ProviderAuthError::Binding(ProviderBindingError::UnknownBackendKind(_))
        ));
        assert_eq!(resolve_calls.load(Ordering::SeqCst), 0);
    }
}
