//! Only a closed set of host messages may become browser refusal receipts.
//! Core owns the login result. Never forward provider text, URLs, account
//! names, credential store details or even a formatted OAuth error.
use super::{ACCOUNT_MISMATCH, ConnectorOAuthRefusal, McpOAuthError};
use meerkat_auth_core::mcp_oauth::McpOAuthNetworkStage;

const EXCHANGE: &str = "Sign-in failed after the browser callback. The host could not exchange the authorization code. Check the app registration and client settings.";
const EVIDENCE: &str = "Sign-in failed. The host could not verify the provider’s account evidence. Check the provider connection and account type.";
const SCOPES: &str = "Sign-in refused. The provider permissions did not match the reviewed access. Check the app’s requested permissions.";
const PROFILE: &str = "Sign-in refused. The host could not confirm the reviewed sign-in configuration. Check the saved service and app settings.";
const DISCOVERY: &str = "Sign-in failed. The host could not confirm the provider’s authorization endpoints. Check the provider connection.";
const STORAGE: &str = "Sign-in failed. The host could not access or save the local credential. Check the host’s credential storage.";
const POLICY: &str =
    "Sign-in refused by the host’s network policy. Check the allowed service endpoints.";
pub(super) const UNCONFIRMED: &str = "Sign-in unconfirmed. Check account status before retrying.";

pub(crate) fn completion_error(error: &McpOAuthError) -> &'static str {
    use ConnectorOAuthRefusal as Refusal;
    use McpOAuthError as Error;
    match error {
        Error::Verification(Refusal::AccountMismatch) => ACCOUNT_MISMATCH,
        Error::Verification(Refusal::MissingScopes) => SCOPES,
        Error::Verification(Refusal::VerificationUnavailable)
        | Error::NetworkTimedOut {
            stage: McpOAuthNetworkStage::AccountEvidence,
            ..
        } => EVIDENCE,
        Error::TokenExchangeFailed { .. }
        | Error::NetworkTimedOut {
            stage: McpOAuthNetworkStage::TokenExchange,
            ..
        } => EXCHANGE,
        Error::DiscoveryFailed { .. }
        | Error::NetworkTimedOut {
            stage: McpOAuthNetworkStage::AuthorizationServerMetadata,
            ..
        } => DISCOVERY,
        Error::ClientProfile { .. }
        | Error::Verification(Refusal::DescriptorMismatch | Refusal::InvalidDescriptor) => PROFILE,
        Error::Verification(Refusal::EgressRefused(_)) | Error::EgressRefused { .. } => POLICY,
        Error::CredentialAccess { .. } | Error::TokenStore(_) | Error::CredentialSlot { .. } => {
            STORAGE
        }
        // In particular, an unobserved commit can still have landed.
        _ => UNCONFIRMED,
    }
}

pub(crate) fn confirmed_refusal(message: &str) -> bool {
    matches!(
        message,
        ACCOUNT_MISMATCH | EXCHANGE | EVIDENCE | SCOPES | PROFILE | DISCOVERY | STORAGE | POLICY
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_fixed_refusals_are_receipts_and_uncertain_commits_stay_uncertain() {
        use McpOAuthError as Error;
        let private = "private-value";
        for (error, expected) in [
            (
                Error::TokenExchangeFailed {
                    server_name: private.into(),
                    reason: private.into(),
                },
                EXCHANGE,
            ),
            (
                Error::Verification(ConnectorOAuthRefusal::MissingScopes),
                SCOPES,
            ),
            (
                Error::Verification(ConnectorOAuthRefusal::VerificationUnavailable),
                EVIDENCE,
            ),
            (
                Error::Verification(ConnectorOAuthRefusal::DescriptorMismatch),
                PROFILE,
            ),
            (
                Error::NetworkTimedOut {
                    server_name: private.into(),
                    stage: McpOAuthNetworkStage::AuthorizationServerMetadata,
                },
                DISCOVERY,
            ),
            (Error::TokenStore(private.into()), STORAGE),
        ] {
            let message = completion_error(&error);
            assert_eq!(message, expected);
            assert!(confirmed_refusal(message));
            assert!(!message.contains(private));
        }
        let unsettled = Error::CommitUnsettled {
            server_name: private.into(),
        };
        assert_eq!(completion_error(&unsettled), UNCONFIRMED);
        assert!(!confirmed_refusal(UNCONFIRMED));
        assert!(!confirmed_refusal(private));
    }
}
