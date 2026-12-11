//! The reason of a turn that ended because its credential needs a new
//! sign-in.

use crate::error::{AgentError, LlmFailureReason};
use crate::event::AgentErrorReason;
use crate::handles::{
    CredentialUseDisposition, CredentialUseIntent, DslTransitionError, GeneratedAuthLeaseHandle,
    LeaseKey,
};
use crate::service::SessionProviderAuthFailure;
use crate::{AuthBindingRef, AuthCredentialIdentity, AuthErrorKind, Provider};

/// Whether `error` is the failure a refused credential explains: an LLM
/// failure whose reason is the authentication error. Only such a failure is
/// asked about the session's sign-in. Every other failure keeps its own
/// reason whatever the lease says: a rate limit, a timeout or a refused
/// request on a session whose sign-in also needs a new one did not fail on
/// the sign-in.
pub(super) fn failed_on_authentication(error: &AgentError) -> bool {
    matches!(
        error.primary_error(),
        AgentError::Llm {
            reason: LlmFailureReason::AuthError,
            ..
        }
    )
}

/// The released reason `auth_reauth_required` for a turn that failed on a
/// refused credential, when the AuthMachine's own verdict on the session's
/// credential is that a new sign-in is required.
///
/// The verdict is the machine's read-only credential-use classification of
/// the lease as it stands: nothing is refreshed, read from a source or sent,
/// and the lease is not changed. `None` leaves the turn the reason of its
/// LLM failure: the agent holds no lease handle or no credential identity,
/// the session records no binding, the verdict is another one, or the
/// machine cannot give one. A cause is never inferred.
pub(super) fn required_sign_in_reason(
    authority: Option<&GeneratedAuthLeaseHandle>,
    identity: Option<&AuthCredentialIdentity>,
    binding: Option<&AuthBindingRef>,
    provider: Provider,
) -> Option<AgentErrorReason> {
    let (authority, identity, binding) = (authority?, identity?, binding?);
    let key = LeaseKey::from_credential_identity(identity);
    requires_new_sign_in(
        &authority
            .as_handle()
            .resolve_credential_use_admission(&key, CredentialUseIntent::UseCredential),
    )
    .then(|| new_sign_in_reason(binding, provider))
}

/// Whether the machine's credential-use verdict says that a new sign-in is
/// required. Every verdict is decided here by name, with no catch-all arm,
/// so a verdict added to the machine does not compile until it is decided
/// too. A verdict the machine could not give requires nothing.
fn requires_new_sign_in(verdict: &Result<CredentialUseDisposition, DslTransitionError>) -> bool {
    match verdict {
        Ok(CredentialUseDisposition::ReauthRequired) => true,
        // The credential may be used, or a refresh settles it: no person
        // has to act.
        Ok(
            CredentialUseDisposition::Authorized
            | CredentialUseDisposition::RefreshRequired
            | CredentialUseDisposition::RefreshDisallowed
            | CredentialUseDisposition::AlreadyRefreshing,
        ) => false,
        // No lease: nothing says a sign-in is required.
        Ok(CredentialUseDisposition::LeaseAbsent) => false,
        Err(_) => false,
    }
}

/// The reason for `binding`, the session's own route binding: its realm and
/// its name as `<realm>/<binding>`, and the public message of a build that
/// provider authentication prevented for the same binding
/// ([`SessionProviderAuthFailure::public_message`]). It names neither the
/// binding's profile nor the credential account behind the binding, and it
/// holds none of the provider's or the authorizer's own words.
pub(super) fn new_sign_in_reason(binding: &AuthBindingRef, provider: Provider) -> AgentErrorReason {
    let refused_build = SessionProviderAuthFailure {
        kind: AuthErrorKind::UserReauthRequired,
        provider,
        realm_id: Some(binding.realm.clone()),
        binding_id: Some(binding.binding.clone()),
    };
    AgentErrorReason::AuthReauthRequired {
        binding_key: format!("{}/{}", binding.realm, binding.binding),
        message: refused_build.public_message(),
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;
    use crate::{
        BindingId, BindingOrigin, CredentialAccountId, CredentialAccountRef, ProfileId, RealmId,
    };

    fn binding(profile: Option<&str>) -> AuthBindingRef {
        AuthBindingRef {
            realm: RealmId::parse("team").expect("a valid realm"),
            binding: BindingId::parse("sign_in").expect("a valid binding"),
            profile: profile.map(|profile| ProfileId::parse(profile).expect("a valid profile")),
            origin: BindingOrigin::Configured,
        }
    }

    #[test]
    fn the_sign_in_required_reason_names_the_binding_as_a_refused_build_does() {
        let reason = new_sign_in_reason(&binding(None), Provider::OpenAI);
        assert_eq!(
            reason,
            AgentErrorReason::AuthReauthRequired {
                binding_key: "team/sign_in".to_string(),
                message: "provider authentication failed: provider=openai \
                          kind=user_reauth_required binding=team/sign_in"
                    .to_string(),
            }
        );
    }

    #[test]
    fn the_sign_in_required_reason_leaves_out_a_bindings_profile() {
        assert_eq!(
            new_sign_in_reason(&binding(Some("other_profile")), Provider::Anthropic),
            new_sign_in_reason(&binding(None), Provider::Anthropic),
        );
        let rendered = format!(
            "{:?}",
            new_sign_in_reason(&binding(Some("other_profile")), Provider::Anthropic)
        );
        assert!(!rendered.contains("other_profile"), "{rendered}");
    }

    #[test]
    fn only_the_reauth_verdict_gives_the_sign_in_required_reason() {
        let refused = || {
            Err(DslTransitionError::no_matching(
                "AuthLeaseHandle::resolve_credential_use_admission",
                "no authority",
            ))
        };
        assert!(requires_new_sign_in(&Ok(
            CredentialUseDisposition::ReauthRequired
        )));
        for verdict in [
            Ok(CredentialUseDisposition::Authorized),
            Ok(CredentialUseDisposition::RefreshRequired),
            Ok(CredentialUseDisposition::RefreshDisallowed),
            Ok(CredentialUseDisposition::AlreadyRefreshing),
            Ok(CredentialUseDisposition::LeaseAbsent),
            refused(),
        ] {
            assert!(!requires_new_sign_in(&verdict), "{verdict:?}");
        }
    }

    /// Only an LLM failure whose reason is the authentication error is a
    /// failure on authentication. Every reason is decided here by name, with
    /// no catch-all arm, so a reason added to the enum does not compile until
    /// it is decided too.
    #[test]
    fn only_the_authentication_failure_is_asked_about_the_sign_in() {
        use crate::error::{LlmProviderError, LlmProviderErrorKind};

        fn expected(reason: &LlmFailureReason) -> bool {
            match reason {
                LlmFailureReason::AuthError => true,
                LlmFailureReason::RateLimited { .. }
                | LlmFailureReason::ContextExceeded { .. }
                | LlmFailureReason::InvalidModel(_)
                | LlmFailureReason::ProviderError(_)
                | LlmFailureReason::NetworkTimeout { .. }
                | LlmFailureReason::CallTimeout { .. }
                | LlmFailureReason::StreamStalled { .. } => false,
            }
        }

        let reasons = [
            LlmFailureReason::AuthError,
            LlmFailureReason::RateLimited { retry_after: None },
            LlmFailureReason::ContextExceeded {
                max: 1,
                requested: 2,
            },
            LlmFailureReason::InvalidModel("a-model".to_string()),
            LlmFailureReason::ProviderError(LlmProviderError::non_retryable(
                LlmProviderErrorKind::InvalidRequest,
                serde_json::json!({"message": "a refused request"}),
            )),
            LlmFailureReason::ProviderError(LlmProviderError::retryable(
                LlmProviderErrorKind::ServerOverloaded,
                serde_json::json!({"message": "an overloaded provider"}),
            )),
            LlmFailureReason::NetworkTimeout { duration_ms: 1 },
            LlmFailureReason::CallTimeout { duration_ms: 1 },
            LlmFailureReason::StreamStalled { inactivity_ms: 1 },
        ];
        let mut on_authentication = 0;
        for reason in reasons {
            let error = AgentError::Llm {
                provider: "openai",
                reason: reason.clone(),
                message: "a failed request".to_string(),
            };
            assert_eq!(
                failed_on_authentication(&error),
                expected(&reason),
                "{reason:?}"
            );
            on_authentication += usize::from(failed_on_authentication(&error));
        }
        assert_eq!(on_authentication, 1, "the authentication error alone");
        assert!(
            !failed_on_authentication(&AgentError::StoreError("not an LLM failure".to_string())),
            "a failure that is no LLM failure is not one on authentication"
        );
    }

    /// Without a lease handle the sign-in required reason is never given,
    /// whatever the session names.
    #[test]
    fn the_sign_in_required_reason_needs_a_lease_handle() {
        let binding = binding(None);
        let account = AuthCredentialIdentity::Account(CredentialAccountRef {
            realm: binding.realm.clone(),
            account: CredentialAccountId::parse("shared_account").expect("a valid account"),
        });
        for identity in [AuthCredentialIdentity::from_auth_binding(&binding), account] {
            assert_eq!(
                required_sign_in_reason(None, Some(&identity), Some(&binding), Provider::OpenAI),
                None
            );
        }
    }
}
