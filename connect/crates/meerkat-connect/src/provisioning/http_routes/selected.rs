//! The standalone host only uses reviewed, explicitly selected OAuth subjects.
//! An unselected HTTP connection must never consult a stored default account.
use async_trait::async_trait;
use meerkat_auth_core::{McpOAuthError, McpServerIdentity};
use meerkat_mcp::{HttpEgressProfile, McpAuthResolver};
use std::sync::Arc;

pub(super) struct SelectedOnly(pub Arc<dyn McpAuthResolver>);

#[async_trait]
impl McpAuthResolver for SelectedOnly {
    async fn stored_bearer_token(
        &self,
        target: &McpServerIdentity,
    ) -> Result<Option<String>, McpOAuthError> {
        if target.expected_account().is_none() {
            return Ok(None);
        }
        self.0.stored_bearer_token(target).await
    }

    async fn interactive_login(
        &self,
        target: &McpServerIdentity,
        challenge: Option<&str>,
    ) -> Result<String, McpOAuthError> {
        if target.expected_account().is_none() {
            return Err(McpOAuthError::AccountSelectionRequired);
        }
        self.0.interactive_login(target, challenge).await
    }

    fn credential_realm(&self) -> Option<meerkat_core::RealmId> {
        self.0.credential_realm()
    }

    fn http_egress(&self) -> Option<HttpEgressProfile> {
        self.0.http_egress()
    }

    fn selected_account(&self, target: &McpServerIdentity) -> meerkat_core::OperationAccount {
        if target.expected_account().is_none() {
            return meerkat_core::OperationAccount::Unavailable;
        }
        self.0.selected_account(target)
    }

    fn credential_publication(
        &self,
        target: &McpServerIdentity,
    ) -> Option<meerkat_core::handles::CredentialLeasePublication> {
        target.expected_account()?;
        self.0.credential_publication(target)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct SelectedStore;
    #[async_trait]
    impl McpAuthResolver for SelectedStore {
        async fn stored_bearer_token(
            &self,
            target: &McpServerIdentity,
        ) -> Result<Option<String>, McpOAuthError> {
            assert_eq!(target.expected_account(), Some("reader"));
            Err(McpOAuthError::MissingStoredToken {
                server_name: target.server_name().to_owned(),
            })
        }
        async fn interactive_login(
            &self,
            _: &McpServerIdentity,
            _: Option<&str>,
        ) -> Result<String, McpOAuthError> {
            panic!("public lookup reached sign-in")
        }
    }

    #[tokio::test]
    async fn unselected_server_never_consults_account_store() {
        let resolver = SelectedOnly(Arc::new(SelectedStore));
        let config = meerkat_core::McpServerConfig::streamable_http(
            "docs",
            "https://example.org/mcp",
            Default::default(),
        );
        let target = McpServerIdentity::from_config(&config).unwrap();
        assert!(
            resolver
                .stored_bearer_token(&target)
                .await
                .unwrap()
                .is_none()
        );
        assert!(resolver.interactive_login(&target, None).await.is_err());
        let selected = target.with_expected_account("reader").unwrap();
        assert!(matches!(
            resolver.stored_bearer_token(&selected).await,
            Err(McpOAuthError::MissingStoredToken { .. })
        ));
    }
}
