//! Prove the workspace and user for Slack's user-only MCP OAuth flow.
//! Core validates the observation against the admitted account and scopes.
use super::{ISSUER, SCOPE, SlackApp as App, SlackRegistration};
use async_trait::async_trait;
use meerkat::{McpOAuthAccountStrategy, McpOAuthCeremonyContext, McpServerIdentity};
use meerkat_auth_core::{
    auth_oauth::OAuthTokenResult,
    connector_oauth::{
        ConnectorAccountObservation, ConnectorOAuthDescriptor, ConnectorOAuthParameters,
        ConnectorOAuthRefusal as Refusal,
    },
    connector_protocol::parse_slack_auth_test,
};
use std::{
    sync::{Arc, OnceLock},
    time::Duration,
};

const STRATEGY: &str = "slack-mcp-user-v1";

pub(super) struct Strategy<T> {
    registration: Arc<OnceLock<SlackRegistration<T>>>,
    ordinary: Arc<dyn McpOAuthAccountStrategy>,
}

impl<T> Strategy<T> {
    pub(super) fn new(
        registration: Arc<OnceLock<SlackRegistration<T>>>,
        ordinary: Arc<dyn McpOAuthAccountStrategy>,
    ) -> Self {
        Self {
            registration,
            ordinary,
        }
    }

    fn app(&self) -> Result<&App, Refusal> {
        self.registration
            .get()
            .map(|record| record.profile.as_ref())
            .ok_or(Refusal::DescriptorMismatch)
    }

    fn subject(&self, body: &[u8]) -> Result<String, Refusal> {
        let app = self.app()?;
        let proof = parse_slack_auth_test(body)?;
        if proof
            .app_id
            .as_ref()
            .is_some_and(|id| id != &app.registration.app_id)
        {
            return Err(Refusal::AccountMismatch);
        }
        Ok(format!("{}:{}", proof.team_id, proof.user_id))
    }
}

#[async_trait]
impl<T: Send + Sync> McpOAuthAccountStrategy for Strategy<T> {
    async fn preflight(&self, issuer: &str) -> Result<(), Refusal> {
        if issuer == ISSUER {
            self.app().map(|_| ())
        } else {
            self.ordinary.preflight(issuer).await
        }
    }

    fn descriptor(
        &self,
        target: &McpServerIdentity,
        context: &McpOAuthCeremonyContext<'_>,
    ) -> Result<ConnectorOAuthDescriptor, Refusal> {
        if context.issuer != ISSUER && target.server_url() != super::ENDPOINT {
            return self.ordinary.descriptor(target, context);
        }
        let app = self.app()?;
        if !app.matches(target)
            || context.issuer != ISSUER
            || context.resource != ISSUER
            || context.client != app.registration.client_id
            || context.redirect_uri != app.redirect()
            || context.account.known() != target.expected_account()
        {
            return Err(Refusal::DescriptorMismatch);
        }
        ConnectorOAuthParameters {
            issuer: context.issuer.into(),
            resource: context.resource.into(),
            client: context.client.into(),
            redirect_uri: context.redirect_uri.into(),
            scopes: [SCOPE.to_owned()].into(),
            expected_account: context.account.clone(),
            strategy_id: STRATEGY.into(),
            client_auth_profile: None,
            protocol: None,
        }
        .try_into()
    }

    async fn observe_account(
        &self,
        descriptor: &ConnectorOAuthDescriptor,
        tokens: &OAuthTokenResult,
    ) -> Result<ConnectorAccountObservation, Refusal> {
        let facts = descriptor.parameters();
        if facts.issuer != ISSUER && facts.strategy_id != STRATEGY {
            return self.ordinary.observe_account(descriptor, tokens).await;
        }
        let app = self.app()?;
        if facts.issuer != ISSUER
            || facts.resource != ISSUER
            || facts.strategy_id != STRATEGY
            || facts.client != app.registration.client_id
            || facts.redirect_uri != app.redirect()
            || facts.expected_account.known() != Some(app.registration.account.as_str())
            || facts.client_auth_profile.is_none()
        {
            return Err(Refusal::DescriptorMismatch);
        }
        let granted_scopes = descriptor.granted_scopes_from_response(tokens);
        if granted_scopes != [SCOPE.to_owned()].into() || facts.scopes != granted_scopes {
            return Err(Refusal::MissingScopes);
        }
        // No provider-selected address or redirects. Only the Slack authority
        // observes this user token, never an MCP tool, agent or terminal.
        let unavailable = |_| Refusal::VerificationUnavailable;
        let client = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .https_only(true)
            .timeout(Duration::from_secs(10))
            .build()
            .map_err(unavailable)?;
        let mut response = client
            .post("https://slack.com/api/auth.test")
            .bearer_auth(&tokens.access_token)
            .send()
            .await
            .map_err(unavailable)?;
        if !response.status().is_success() {
            return Err(Refusal::VerificationUnavailable);
        }
        if let Some(scopes) = response.headers().get("x-oauth-scopes")
            && scopes.as_bytes() != SCOPE.as_bytes()
        {
            return Err(Refusal::MissingScopes);
        }
        let mut body = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(unavailable)? {
            if body.len() + chunk.len() > 64 * 1024 {
                return Err(Refusal::VerificationUnavailable);
            }
            body.extend_from_slice(&chunk);
        }
        Ok(ConnectorAccountObservation {
            account: self.subject(&body)?,
            granted_scopes,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::super::Registration;
    use super::*;
    use meerkat_auth_core::connector_oauth::AccountSelection;

    fn app() -> Arc<App> {
        Arc::new(App {
            registration: Registration {
                app_id: "ATEAM".into(),
                client_id: "123.456".into(),
                account: "T1:U1".into(),
                callback_port: 3118,
            },
        })
    }

    fn strategy() -> Strategy<()> {
        Strategy::new(
            Arc::new(OnceLock::from(SlackRegistration::from(app()))),
            Arc::new(meerkat::OidcUserInfoAccountStrategy::new()),
        )
    }

    #[tokio::test]
    async fn a_strategy_bound_before_review_rejects_slack_until_the_single_registration() {
        let slot = Arc::new(OnceLock::new());
        let strategy = App::deferred_account_strategy(
            slot.clone(),
            Arc::new(meerkat::OidcUserInfoAccountStrategy::new()),
        );
        let reviewed = app();
        let offer = reviewed.offer("C1", 5).unwrap();
        let target = offer.selected_read().unwrap().identity();
        let expected = AccountSelection::Known("T1:U1".into());
        let redirect = reviewed.redirect();
        let context = McpOAuthCeremonyContext {
            issuer: ISSUER,
            resource: ISSUER,
            client: "123.456",
            redirect_uri: &redirect,
            account: &expected,
        };
        assert!(strategy.preflight(ISSUER).await.is_err());
        assert!(strategy.descriptor(target, &context).is_err());
        let other = McpServerIdentity::from_server_config("other", "https://other.example/mcp");
        let ordinary = strategy
            .descriptor(
                &other,
                &McpOAuthCeremonyContext {
                    issuer: "https://other.example",
                    resource: "https://other.example/mcp",
                    ..context
                },
            )
            .unwrap();
        assert!(ordinary.parameters().scopes.contains("openid"));
        assert!(slot.set(SlackRegistration::from(reviewed)).is_ok());
        strategy.preflight(ISSUER).await.unwrap();
        assert!(slot.set(SlackRegistration::from(app())).is_err());
        let descriptor = strategy.descriptor(target, &context).unwrap();
        assert_eq!(descriptor.parameters().strategy_id, STRATEGY);
        assert_eq!(descriptor.parameters().scopes, [SCOPE.to_owned()].into());
    }

    #[test]
    fn slack_is_bound_to_the_registered_issuer_resource_client_redirect_and_user() {
        let strategy = strategy();
        let offer = strategy.app().unwrap().offer("C1", 5).unwrap();
        let target = offer.selected_read().unwrap().identity();
        let expected = AccountSelection::Known("T1:U1".into());
        let redirect = strategy.app().unwrap().redirect();
        let context = McpOAuthCeremonyContext {
            issuer: ISSUER,
            resource: ISSUER,
            client: "123.456",
            redirect_uri: &redirect,
            account: &expected,
        };
        let descriptor = strategy.descriptor(target, &context).unwrap();
        assert_eq!(descriptor.parameters().scopes, [SCOPE.to_owned()].into());
        assert_eq!(descriptor.parameters().strategy_id, STRATEGY);
        let other = AccountSelection::Known("T2:U1".into());
        for changed in [
            McpOAuthCeremonyContext {
                issuer: "https://other.example",
                ..context
            },
            McpOAuthCeremonyContext {
                resource: "https://other.example",
                ..context
            },
            McpOAuthCeremonyContext {
                client: "789.012",
                ..context
            },
            McpOAuthCeremonyContext {
                redirect_uri: "http://127.0.0.1:4567/",
                ..context
            },
            McpOAuthCeremonyContext {
                account: &other,
                ..context
            },
        ] {
            assert!(strategy.descriptor(target, &changed).is_err());
        }
        let different =
            McpServerIdentity::from_server_config("elsewhere", "https://other.example/mcp");
        assert!(strategy.descriptor(&different, &context).is_err());
        let ordinary = strategy
            .descriptor(
                &different,
                &McpOAuthCeremonyContext {
                    issuer: "https://other.example",
                    resource: "https://other.example/mcp",
                    ..context
                },
            )
            .unwrap();
        assert!(ordinary.parameters().scopes.contains("openid"));
        assert!(!ordinary.parameters().scopes.contains(SCOPE));
    }

    #[test]
    fn core_checks_the_observed_pair_and_the_provider_must_prove_a_user() {
        let strategy = strategy();
        let offer = strategy.app().unwrap().offer("C1", 5).unwrap();
        let target = offer.selected_read().unwrap().identity();
        let descriptor = strategy
            .descriptor(
                target,
                &McpOAuthCeremonyContext {
                    issuer: ISSUER,
                    resource: ISSUER,
                    client: "123.456",
                    redirect_uri: &strategy.app().unwrap().redirect(),
                    account: &AccountSelection::Known("T1:U1".into()),
                },
            )
            .unwrap();
        let exchanged = OAuthTokenResult {
            access_token: "synthetic".into(),
            refresh_token: None,
            id_token: None,
            expires_in_secs: None,
            scope: Some(SCOPE.into()),
        };
        for (user, team, expected) in [("U1", "T1", true), ("U1", "T2", false), ("U2", "T1", false)]
        {
            let body = serde_json::to_vec(&serde_json::json!({
                "ok":true, "app_id":"ATEAM","team_id":team,"user_id":user
            }))
            .unwrap();
            let observation = ConnectorAccountObservation {
                account: strategy.subject(&body).unwrap(),
                granted_scopes: descriptor.granted_scopes_from_response(&exchanged),
            };
            assert_eq!(
                descriptor.verify_account(observation, &exchanged).is_ok(),
                expected
            );
        }
        for bad in [
            r#"{"ok":false}"#,
            r#"{"ok":true,"team_id":"T1","user_id":"U1","app_id":"AOTHER"}"#,
            r#"{"ok":true,"team_id":"T1","user_id":"U1","bot_id":"B123"}"#,
            r#"{"ok":true,"team_id":"T1","user_id":"U1","is_enterprise_install":true}"#,
        ] {
            assert!(strategy.subject(bad.as_bytes()).is_err());
        }
    }
}
