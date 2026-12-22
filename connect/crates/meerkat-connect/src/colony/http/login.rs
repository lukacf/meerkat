//! Keep the host’s refusal distinct from an uncertain outcome until presentation.
//! Core owns the login result. Never forward provider text, URLs, account
//! names, credential store details or even a formatted OAuth error.
use super::{ACCOUNT_MISMATCH, ConnectorOAuthRefusal, McpOAuthError};
use meerkat_auth_core::mcp_oauth::McpOAuthNetworkStage;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Refusal {
    AccountMismatch,
    Exchange,
    Evidence,
    Scopes,
    Profile,
    Discovery,
    Storage,
    Policy,
}

impl Refusal {
    pub(crate) fn message(self) -> &'static str {
        match self {
            Self::AccountMismatch => ACCOUNT_MISMATCH,
            Self::Exchange => {
                "Sign-in failed after the browser callback. The host could not exchange the authorization code. Check the app registration and client settings."
            }
            Self::Evidence => {
                "Sign-in failed. The host could not verify the provider’s account evidence. Check the provider connection and account type."
            }
            Self::Scopes => {
                "Sign-in refused. The provider permissions did not match the reviewed access. Check the app’s requested permissions."
            }
            Self::Profile => {
                "Sign-in refused. The host could not confirm the reviewed sign-in configuration. Check the saved service and app settings."
            }
            Self::Discovery => {
                "Sign-in failed. The host could not confirm the provider’s authorization endpoints. Check the provider connection."
            }
            Self::Storage => {
                "Sign-in failed. The host could not access or save the local credential. Check the host’s credential storage."
            }
            Self::Policy => {
                "Sign-in refused by the host’s network policy. Check the allowed service endpoints."
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Failure {
    Refused(Refusal),
    Unconfirmed(&'static str),
}

pub(crate) const UNCONFIRMED: Failure =
    Failure::Unconfirmed("Sign-in unconfirmed. Check account status before retrying.");

impl Failure {
    pub(super) fn message(self) -> &'static str {
        match self {
            Self::Refused(reason) => reason.message(),
            Self::Unconfirmed(message) => message,
        }
    }
}

// Local setup and launch errors do not establish an OAuth refusal.
impl From<&'static str> for Failure {
    fn from(message: &'static str) -> Self {
        Self::Unconfirmed(message)
    }
}

pub(crate) fn completion_error(error: &McpOAuthError) -> Failure {
    use ConnectorOAuthRefusal as Verification;
    use McpOAuthError as Error;
    Failure::Refused(match error {
        Error::Verification(Verification::AccountMismatch) => Refusal::AccountMismatch,
        Error::Verification(Verification::MissingScopes) => Refusal::Scopes,
        Error::Verification(Verification::VerificationUnavailable)
        | Error::NetworkTimedOut {
            stage: McpOAuthNetworkStage::AccountEvidence,
            ..
        } => Refusal::Evidence,
        Error::TokenExchangeFailed { .. }
        | Error::NetworkTimedOut {
            stage: McpOAuthNetworkStage::TokenExchange,
            ..
        } => Refusal::Exchange,
        Error::DiscoveryFailed { .. }
        | Error::NetworkTimedOut {
            stage: McpOAuthNetworkStage::AuthorizationServerMetadata,
            ..
        } => Refusal::Discovery,
        Error::ClientProfile { .. }
        | Error::Verification(Verification::DescriptorMismatch | Verification::InvalidDescriptor) => {
            Refusal::Profile
        }
        Error::Verification(Verification::EgressRefused(_)) | Error::EgressRefused { .. } => {
            Refusal::Policy
        }
        Error::CredentialAccess { .. } | Error::TokenStore(_) | Error::CredentialSlot { .. } => {
            Refusal::Storage
        }
        // In particular, an unobserved commit can still have landed.
        _ => return UNCONFIRMED,
    })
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
                Refusal::Exchange,
            ),
            (
                Error::Verification(ConnectorOAuthRefusal::MissingScopes),
                Refusal::Scopes,
            ),
            (
                Error::Verification(ConnectorOAuthRefusal::VerificationUnavailable),
                Refusal::Evidence,
            ),
            (
                Error::Verification(ConnectorOAuthRefusal::DescriptorMismatch),
                Refusal::Profile,
            ),
            (
                Error::NetworkTimedOut {
                    server_name: private.into(),
                    stage: McpOAuthNetworkStage::AuthorizationServerMetadata,
                },
                Refusal::Discovery,
            ),
            (Error::TokenStore(private.into()), Refusal::Storage),
        ] {
            let failure = completion_error(&error);
            assert_eq!(failure, Failure::Refused(expected));
            assert!(!failure.message().contains(private));
        }
        let unsettled = Error::CommitUnsettled {
            server_name: private.into(),
        };
        assert_eq!(completion_error(&unsettled), UNCONFIRMED);
    }
}
