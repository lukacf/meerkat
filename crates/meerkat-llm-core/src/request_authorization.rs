//! Mechanical forwarding of the factory-selected model and credential target.
//!
//! This projection contains no secret, policy, identity mapping or mutable work
//! context. Provider adapters add the actual endpoint, wire model and enabled
//! hosted capabilities only when they own the final request.

use std::sync::Arc;

use async_trait::async_trait;
use futures::StreamExt;
use meerkat_core::authorization::{ModelAuthorizationFacts, ModelAuthorizationUse};
use meerkat_core::{AuthCredentialIdentity, Message, ServerToolKind, SessionLlmIdentity};

use crate::provider_runtime::binding::ResolvedTextTarget;
use crate::{LlmClient, LlmError, LlmReplayProjection, LlmRequest, LlmStream, PreparedLlmRequest};

#[derive(Clone)]
pub struct ResolvedModelAuthorizationTarget {
    identity: Arc<SessionLlmIdentity>,
    backend_profile_id: Arc<str>,
    backend_kind: Arc<str>,
    credential: AuthCredentialIdentity,
    credential_requirement: meerkat_core::ControllerCredentialRequirement,
}

/// The credential requirement the actual resolved connection reports: only a
/// connection its resolver resolved to no credential material is authless.
fn resolved_credential_requirement(
    connection: &crate::provider_runtime::binding::ResolvedConnection,
) -> meerkat_core::ControllerCredentialRequirement {
    match connection.auth_lease.kind() {
        meerkat_core::auth::ResolvedAuthKind::None => {
            meerkat_core::ControllerCredentialRequirement::Authless
        }
        meerkat_core::auth::ResolvedAuthKind::InlineSecret(_)
        | meerkat_core::auth::ResolvedAuthKind::StaticHeaders(_)
        | meerkat_core::auth::ResolvedAuthKind::DynamicAuthorizer(_) => {
            meerkat_core::ControllerCredentialRequirement::Required
        }
    }
}

impl ResolvedModelAuthorizationTarget {
    pub(crate) fn from_target(target: &ResolvedTextTarget) -> Self {
        Self {
            identity: Arc::new(target.identity().clone()),
            backend_profile_id: Arc::from(target.connection().backend_profile.id.as_str()),
            backend_kind: Arc::from(target.connection().backend.as_str()),
            credential: target.connection().credential_identity.clone(),
            credential_requirement: resolved_credential_requirement(target.connection()),
        }
    }

    fn controller_model_selection(&self) -> meerkat_core::ControllerModelSelection {
        meerkat_core::ControllerModelSelection::new(
            (*self.identity).clone(),
            self.credential.clone(),
            self.backend_profile_id.to_string(),
            self.backend_kind.to_string(),
        )
        .with_credential_requirement(self.credential_requirement)
    }

    pub(crate) fn facts(
        &self,
        endpoint: &str,
        wire_model: &str,
        hosted_capabilities: Vec<ServerToolKind>,
        usage: ModelAuthorizationUse,
    ) -> ModelAuthorizationFacts {
        ModelAuthorizationFacts {
            identity: Arc::clone(&self.identity),
            wire_model: Arc::from(wire_model),
            hosted_capabilities: hosted_capabilities.into(),
            backend_profile_id: Some(Arc::clone(&self.backend_profile_id)),
            backend_kind: Arc::clone(&self.backend_kind),
            endpoint: Arc::from(endpoint),
            credential: Some(self.credential.clone()),
            usage,
            live_channel: None,
        }
    }
}

impl std::fmt::Debug for ResolvedModelAuthorizationTarget {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("ResolvedModelAuthorizationTarget([REDACTED])")
    }
}

/// Give `inner`, a client the factory built outside the registry's text
/// target path (a self-hosted OpenAI-compatible server), the same selected
/// target projection as a registry-built client: `identity` exactly as
/// selected, and the actual resolved connection's backend profile, backend
/// kind and stable credential owner. An authless server keeps its resolved
/// binding as the credential owner; no account is invented. Nothing secret
/// is retained.
pub fn select_resolved_connection(
    inner: Arc<dyn LlmClient>,
    identity: SessionLlmIdentity,
    connection: &crate::provider_runtime::binding::ResolvedConnection,
) -> Arc<dyn LlmClient> {
    Arc::new(SelectedTargetClient::new(
        inner,
        ResolvedModelAuthorizationTarget {
            identity: Arc::new(identity),
            backend_profile_id: Arc::from(connection.backend_profile.id.as_str()),
            backend_kind: Arc::from(connection.backend.as_str()),
            credential: connection.credential_identity.clone(),
            credential_requirement: resolved_credential_requirement(connection),
        },
    ))
}

pub(crate) struct SelectedTargetClient {
    inner: Arc<dyn LlmClient>,
    target: Arc<ResolvedModelAuthorizationTarget>,
}

impl SelectedTargetClient {
    pub(crate) fn new(inner: Arc<dyn LlmClient>, target: ResolvedModelAuthorizationTarget) -> Self {
        Self {
            inner,
            target: Arc::new(target),
        }
    }
}

#[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
#[cfg_attr(not(target_arch = "wasm32"), async_trait)]
impl LlmClient for SelectedTargetClient {
    async fn prepare_controller_credential(&self) -> Result<(), meerkat_core::auth::AuthError> {
        self.inner.prepare_controller_credential().await
    }

    fn output_token_limit(&self) -> Option<u32> {
        self.inner.output_token_limit()
    }

    fn prompt_token_limit(&self, output_budget: u32) -> Option<u32> {
        self.inner.prompt_token_limit(output_budget)
    }

    fn controller_model_selection(&self) -> Option<meerkat_core::ControllerModelSelection> {
        Some(self.target.controller_model_selection())
    }

    /// The route of the client this wrapper selects a target for.
    fn reasoning_route(&self) -> Option<meerkat_core::ReasoningRouteObservation> {
        self.inner.reasoning_route()
    }

    fn on_reasoning_effort_unavailable(&self) -> meerkat_core::ReasoningEffortUnavailable {
        self.inner.on_reasoning_effort_unavailable()
    }

    async fn refresh_reasoning_effort_source(&self) {
        self.inner.refresh_reasoning_effort_source().await;
    }

    /// The route the wrapped client bound `projection` to.
    fn reasoning_route_of(
        &self,
        projection: &crate::LlmReplayProjection,
    ) -> Option<meerkat_core::ReasoningRouteObservation> {
        self.inner.reasoning_route_of(projection)
    }

    fn plain_model_route(
        &self,
        logical_model: &str,
    ) -> Result<crate::PlainModelRoute, meerkat_core::ControllerFactsUnavailable> {
        if logical_model != self.target.identity.model {
            return Err(meerkat_core::ControllerFactsUnavailable);
        }
        self.inner.plain_model_route(logical_model)
    }

    fn project_replay_request(
        &self,
        messages: &[Message],
    ) -> Result<LlmReplayProjection, LlmError> {
        self.inner.project_replay_request(messages)
    }

    fn project_replay_messages(&self, messages: &[Message]) -> Result<Vec<Message>, LlmError> {
        self.inner.project_replay_messages(messages)
    }

    fn request_pressure(
        &self,
        request: &LlmRequest,
    ) -> Result<Option<meerkat_core::ProviderRequestPressure>, LlmError> {
        self.inner.request_pressure(request)
    }

    fn prepared_request_pressure(
        &self,
        request: &PreparedLlmRequest,
    ) -> Result<Option<meerkat_core::ProviderRequestPressure>, LlmError> {
        self.inner.prepared_request_pressure(request)
    }

    fn authored_cache_breakpoints(
        &self,
        request: &LlmRequest,
        messages: &[Message],
    ) -> Result<Vec<meerkat_core::ProviderCacheBreakpointClaim>, LlmError> {
        self.inner.authored_cache_breakpoints(request, messages)
    }

    fn prepared_cache_breakpoints(
        &self,
        request: &PreparedLlmRequest,
        messages: &[Message],
    ) -> Result<Vec<meerkat_core::ProviderCacheBreakpointClaim>, LlmError> {
        self.inner.prepared_cache_breakpoints(request, messages)
    }

    fn stream<'a>(&'a self, request: &'a LlmRequest) -> LlmStream<'a> {
        self.inner.stream(request)
    }

    fn counts_model_requests(&self, request: &PreparedLlmRequest) -> bool {
        self.inner.counts_model_requests(request)
    }

    fn stream_prepared<'a>(&'a self, request: &'a PreparedLlmRequest) -> LlmStream<'a> {
        if request.authorization().is_none() {
            return self.inner.stream_prepared(request);
        }
        Box::pin(async_stream::try_stream! {
            if request.request().model != self.target.identity.model {
                Err(LlmError::operation_refused(
                    meerkat_core::authorization::OperationRefusalKind::MalformedFacts,
                ))?;
            }
            // The request body is Arc-owned: retaining the target does not
            // duplicate the transcript or expose mutable request data.
            let bound = request.clone().with_authorization_target(Arc::clone(&self.target));
            let mut stream = self.inner.stream_prepared(&bound);
            while let Some(event) = stream.next().await {
                yield event?;
            }
        })
    }

    fn provider(&self) -> meerkat_core::Provider {
        self.inner.provider()
    }

    async fn health_check(&self) -> Result<(), LlmError> {
        self.inner.health_check().await
    }

    fn compile_schema(
        &self,
        schema: &meerkat_core::OutputSchema,
    ) -> Result<meerkat_core::schema::CompiledSchema, meerkat_core::schema::SchemaError> {
        self.inner.compile_schema(schema)
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
#[allow(clippy::unwrap_used)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::*;
    use meerkat_core::authorization::{
        OperationRefusalKind, OperationRefused, PreparedAuthorizationBinding,
        PreparedOperationAuthorization, WorkAuthorization, WorkAuthorizationContext,
    };

    struct RefusingPolicy;
    impl WorkAuthorization for RefusingPolicy {
        fn prepare(
            &self,
            _: &PreparedAuthorizationBinding,
        ) -> Result<
            Arc<dyn PreparedOperationAuthorization>,
            meerkat_core::OperationAuthorizationError,
        > {
            Err(OperationRefused::new(OperationRefusalKind::Denied).into())
        }
    }
    struct LegacyClient(AtomicUsize);
    #[async_trait]
    impl LlmClient for LegacyClient {
        fn stream<'a>(&'a self, _: &'a LlmRequest) -> LlmStream<'a> {
            self.0.fetch_add(1, Ordering::SeqCst);
            Box::pin(futures::stream::empty())
        }
        fn provider(&self) -> meerkat_core::Provider {
            meerkat_core::Provider::Other
        }
        async fn health_check(&self) -> Result<(), LlmError> {
            Ok(())
        }
    }
    fn prepared(authorized: bool) -> PreparedLlmRequest {
        let request = PreparedLlmRequest::from_projection(
            LlmRequest::new("fixture", Vec::new()),
            LlmReplayProjection::new(Vec::new()),
        );
        if !authorized {
            return request;
        }
        request.with_authorization(Some(meerkat_core::LlmRequestAuthorization::new(
            WorkAuthorizationContext::new(
                Arc::new(RefusingPolicy),
                meerkat_core::exact_operation::OperationExecutionScope::Domain,
            ),
            meerkat_core::OperationId::new(),
            ModelAuthorizationUse::Inference,
        )))
    }

    #[tokio::test]
    async fn unsupported_client_refuses_companion_without_invoking_raw_send() {
        let client = LegacyClient(AtomicUsize::new(0));
        let request = prepared(true);
        let events = client.stream_prepared(&request).collect::<Vec<_>>().await;
        assert!(matches!(
            events.as_slice(),
            [Err(LlmError::OperationRefused { .. })]
        ));
        assert_eq!(client.0.load(Ordering::SeqCst), 0);
        let trusted = prepared(false);
        assert!(
            client
                .stream_prepared(&trusted)
                .collect::<Vec<_>>()
                .await
                .is_empty()
        );
        assert_eq!(client.0.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn plain_route_default_is_unsupported_without_invoking_legacy_client() {
        let client = LegacyClient(AtomicUsize::new(0));
        assert!(client.plain_model_route("fixture").is_err());
        assert_eq!(client.0.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn lowering_retains_companion_and_cannot_invent_selected_target() {
        let request = prepared(true);
        let mut changed = request.request().clone();
        changed.model = "different".to_owned();
        let lowered = request.with_lowered_request(changed);
        assert!(lowered.authorization().is_some());
        assert!(matches!(
            lowered.prepare_model_authorization(
                "https://example.invalid/messages",
                "different",
                Vec::new()
            ),
            Err(LlmError::OperationRefused { .. })
        ));
    }

    #[test]
    fn refusal_roundtrip_is_nonretryable_redacted_and_preserves_agent_class() {
        let error = LlmError::operation_refused(OperationRefusalKind::Denied);
        assert!(!error.is_retryable());
        assert_eq!(
            error.to_string(),
            "operation unavailable under current authorization"
        );
        assert!(!format!("{error:?}").contains("Denied"));
        let wire = serde_json::to_vec(&error).unwrap();
        let decoded: LlmError = serde_json::from_slice(&wire).unwrap();
        assert!(
            matches!(decoded.into_agent_error("fixture"), meerkat_core::AgentError::OperationRefused { refusal }
            if refusal.kind() == OperationRefusalKind::Denied)
        );
    }

    /// A client whose account states its limits: its prompt limit is a
    /// 64_000-token window less the request's output budget.
    struct AccountLimitedClient;
    #[async_trait]
    impl LlmClient for AccountLimitedClient {
        fn output_token_limit(&self) -> Option<u32> {
            Some(16_000)
        }
        fn prompt_token_limit(&self, output_budget: u32) -> Option<u32> {
            Some(64_000 - output_budget)
        }
        fn stream<'a>(&'a self, _: &'a LlmRequest) -> LlmStream<'a> {
            Box::pin(futures::stream::empty())
        }
        fn provider(&self) -> meerkat_core::Provider {
            meerkat_core::Provider::OpenAI
        }
        async fn health_check(&self) -> Result<(), LlmError> {
            Ok(())
        }
    }

    /// The selected-target wrapper states the account limits of the client
    /// it wraps: the factory reads them through it (the prompt limit bounds
    /// the session's compaction threshold, the output limit its default
    /// output budget).
    #[test]
    fn the_selected_target_wrapper_states_its_clients_account_limits() {
        let client = SelectedTargetClient::new(
            Arc::new(AccountLimitedClient),
            ResolvedModelAuthorizationTarget {
                identity: Arc::new(SessionLlmIdentity {
                    model: "fixture".to_owned(),
                    provider: meerkat_core::Provider::OpenAI,
                    self_hosted_server_id: None,
                    provider_params: None,
                    auth_binding: None,
                }),
                backend_profile_id: Arc::from("profile"),
                backend_kind: Arc::from("backend"),
                credential: AuthCredentialIdentity::from_auth_binding(
                    &meerkat_core::AuthBindingRef {
                        realm: meerkat_core::RealmId::parse("dev").unwrap(),
                        binding: meerkat_core::BindingId::parse("fixture").unwrap(),
                        profile: None,
                        origin: meerkat_core::BindingOrigin::Configured,
                    },
                ),
                credential_requirement: meerkat_core::ControllerCredentialRequirement::Required,
            },
        );
        assert_eq!(
            client.prompt_token_limit(4_000),
            Some(60_000),
            "the output budget reaches the wrapped client"
        );
        assert_eq!(client.output_token_limit(), Some(16_000));
    }

    /// A client that reports the route it was given, or none.
    struct RouteReportingClient(
        Option<meerkat_core::ReasoningRouteObservation>,
        Arc<std::sync::atomic::AtomicUsize>,
        chrono::DateTime<chrono::Utc>,
        Arc<std::sync::atomic::AtomicUsize>,
    );
    #[async_trait]
    impl LlmClient for RouteReportingClient {
        fn on_reasoning_effort_unavailable(&self) -> meerkat_core::ReasoningEffortUnavailable {
            self.1.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            let mut facts = meerkat_core::ReasoningEffortUnavailable::default();
            facts.cause = Some(meerkat_core::ReasoningEffortCause::from_name(
                "fixture_unavailable",
            ));
            facts.not_before = Some(self.2);
            facts
        }

        async fn refresh_reasoning_effort_source(&self) {
            self.3.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        }

        fn reasoning_route(&self) -> Option<meerkat_core::ReasoningRouteObservation> {
            self.0.clone()
        }
        fn stream<'a>(&'a self, _: &'a LlmRequest) -> LlmStream<'a> {
            Box::pin(futures::stream::empty())
        }
        fn provider(&self) -> meerkat_core::Provider {
            meerkat_core::Provider::SelfHosted
        }
        async fn health_check(&self) -> Result<(), LlmError> {
            Ok(())
        }
    }

    /// The selected-target wrapper reports the route of the client it wraps
    /// (the factory puts it around every registry-built and self-hosted
    /// client), and none when that client reports none. A wrapper never
    /// hides the route its client serves.
    #[test]
    fn the_selected_target_wrapper_reports_its_clients_route() -> Result<(), chrono::ParseError> {
        use meerkat_core::model_profile::capabilities::EffortLevel;
        use meerkat_core::provider_matrix::SelfHostedBackendKind;

        let not_before = "2020-01-02T03:04:05Z".parse::<chrono::DateTime<chrono::Utc>>()?;
        let wrapped = |route: Option<meerkat_core::ReasoningRouteObservation>,
                       calls: Arc<std::sync::atomic::AtomicUsize>,
                       refreshes: Arc<std::sync::atomic::AtomicUsize>| {
            SelectedTargetClient::new(
                Arc::new(RouteReportingClient(route, calls, not_before, refreshes)),
                ResolvedModelAuthorizationTarget {
                    identity: Arc::new(SessionLlmIdentity {
                        model: "fixture".to_owned(),
                        provider: meerkat_core::Provider::SelfHosted,
                        self_hosted_server_id: Some("local".to_owned()),
                        provider_params: None,
                        auth_binding: None,
                    }),
                    backend_profile_id: Arc::from("profile"),
                    backend_kind: Arc::from("backend"),
                    credential: AuthCredentialIdentity::from_auth_binding(
                        &meerkat_core::AuthBindingRef {
                            realm: meerkat_core::RealmId::parse("dev").unwrap(),
                            binding: meerkat_core::BindingId::parse("fixture").unwrap(),
                            profile: None,
                            origin: meerkat_core::BindingOrigin::Configured,
                        },
                    ),
                    credential_requirement: meerkat_core::ControllerCredentialRequirement::Required,
                },
            )
        };
        let reported = meerkat_core::ReasoningRouteObservation {
            backend: meerkat_core::ReasoningBackend::SelfHosted(
                SelfHostedBackendKind::OpenAiCompatible,
            ),
            api: meerkat_core::ModelApi::ChatCompletions,
            account: meerkat_core::AccountLevelStatement::NotApplicable,
            operator_levels: Some(vec![EffortLevel::Low, EffortLevel::High]),
        };
        for route in [Some(reported), None] {
            let calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
            let refreshes = Arc::new(std::sync::atomic::AtomicUsize::new(0));
            let client = wrapped(route.clone(), Arc::clone(&calls), Arc::clone(&refreshes));
            assert_eq!(client.reasoning_route(), route);
            assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 0);
            for expected in 1..=2 {
                let facts = client.on_reasoning_effort_unavailable();
                assert_eq!(
                    facts
                        .cause
                        .as_ref()
                        .map(meerkat_core::ReasoningEffortCause::as_str),
                    Some("fixture_unavailable")
                );
                assert_eq!(facts.not_before, Some(not_before));
                assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), expected);
            }
            // Asked to bring the level source up to date, the wrapper asks
            // the client it wraps, once each time.
            for expected in 1..=2 {
                futures::executor::block_on(client.refresh_reasoning_effort_source());
                assert_eq!(
                    refreshes.load(std::sync::atomic::Ordering::SeqCst),
                    expected
                );
            }
        }
        Ok(())
    }

    /// A client whose route of a projection is not the route it reports
    /// without one: a wrapper that answers for a projection with its
    /// client's request-free route is told apart from one that asks its
    /// client about the projection.
    struct ProjectionRouteClient {
        now: meerkat_core::ReasoningRouteObservation,
        of_projection: meerkat_core::ReasoningRouteObservation,
    }
    #[async_trait]
    impl LlmClient for ProjectionRouteClient {
        fn reasoning_route(&self) -> Option<meerkat_core::ReasoningRouteObservation> {
            Some(self.now.clone())
        }
        fn reasoning_route_of(
            &self,
            _projection: &crate::LlmReplayProjection,
        ) -> Option<meerkat_core::ReasoningRouteObservation> {
            Some(self.of_projection.clone())
        }
        fn stream<'a>(&'a self, _: &'a LlmRequest) -> LlmStream<'a> {
            Box::pin(futures::stream::empty())
        }
        fn provider(&self) -> meerkat_core::Provider {
            meerkat_core::Provider::SelfHosted
        }
        async fn health_check(&self) -> Result<(), LlmError> {
            Ok(())
        }
    }

    /// The selected-target wrapper answers for a projection with what the
    /// client it wraps says about that projection, not with the route the
    /// client reports without one: a client whose route can change between
    /// two requests tells the two apart, and the wrapper must not hide it.
    #[test]
    fn the_selected_target_wrapper_reports_its_clients_route_of_a_projection() {
        use meerkat_core::model_profile::capabilities::EffortLevel;
        use meerkat_core::provider_matrix::SelfHostedBackendKind;

        let route = |api, levels: &[EffortLevel]| meerkat_core::ReasoningRouteObservation {
            backend: meerkat_core::ReasoningBackend::SelfHosted(
                SelfHostedBackendKind::OpenAiCompatible,
            ),
            api,
            account: meerkat_core::AccountLevelStatement::NotApplicable,
            operator_levels: Some(levels.to_vec()),
        };
        let now = route(meerkat_core::ModelApi::Responses, &[EffortLevel::Low]);
        let of_projection = route(
            meerkat_core::ModelApi::ChatCompletions,
            &[EffortLevel::Low, EffortLevel::High],
        );
        let client = SelectedTargetClient::new(
            Arc::new(ProjectionRouteClient {
                now: now.clone(),
                of_projection: of_projection.clone(),
            }),
            ResolvedModelAuthorizationTarget {
                identity: Arc::new(SessionLlmIdentity {
                    model: "fixture".to_owned(),
                    provider: meerkat_core::Provider::SelfHosted,
                    self_hosted_server_id: Some("local".to_owned()),
                    provider_params: None,
                    auth_binding: None,
                }),
                backend_profile_id: Arc::from("profile"),
                backend_kind: Arc::from("backend"),
                credential: AuthCredentialIdentity::from_auth_binding(
                    &meerkat_core::AuthBindingRef {
                        realm: meerkat_core::RealmId::parse("dev").unwrap(),
                        binding: meerkat_core::BindingId::parse("fixture").unwrap(),
                        profile: None,
                        origin: meerkat_core::BindingOrigin::Configured,
                    },
                ),
                credential_requirement: meerkat_core::ControllerCredentialRequirement::Required,
            },
        );
        let projection = crate::LlmReplayProjection::new(Vec::new());
        assert_eq!(
            client.reasoning_route_of(&projection),
            Some(of_projection),
            "the wrapped client's answer for the projection"
        );
        assert_eq!(client.reasoning_route(), Some(now));
    }
}
