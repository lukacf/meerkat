//! Auth error types — generic, provider-neutral.

use serde::{Deserialize, Serialize};
use thiserror::Error;

/// Top-level auth error surface.
///
/// Provider runtimes map their internal failures into these variants before
/// returning from `resolve_binding`. Callers inspect [`AuthError::kind`] for
/// stable wire classification.
#[derive(Debug, Clone, Error, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum AuthError {
    /// Credential material was requested but none was available
    /// (env lookup returned `None`, file missing, etc.).
    #[error("missing secret for auth resolution")]
    MissingSecret,
    /// Backend/auth combination is not allowed by the provider runtime.
    #[error("unsupported combination: backend={backend} auth={auth}")]
    UnsupportedCombination { backend: String, auth: String },
    /// A required metadata field (workspace id, account id, etc.) was absent.
    #[error("missing required metadata: {0}")]
    MissingRequiredMetadata(String),
    /// Workspace/account identity did not match the binding constraints.
    #[error("workspace mismatch")]
    WorkspaceMismatch,
    /// Persisted credential material is stale relative to AuthMachine lease truth.
    #[error("stale credential material")]
    StaleCredential,
    /// AuthMachine has admitted the credential only for refresh, not provider use.
    #[error("credential refresh required")]
    RefreshRequired,
    /// Credential material exists, but no AuthMachine lease currently owns it.
    #[error("auth lease absent")]
    LeaseAbsent,
    /// AuthMachine requires an explicit user reauthorization flow.
    #[error("user reauth required")]
    UserReauthRequired,
    /// Credential lease has expired.
    #[error("credential expired")]
    Expired,
    /// Refresh attempt failed (network, revoked token, etc.).
    #[error("refresh failed: {0}")]
    RefreshFailed(String),
    /// The lease cannot be refreshed in place; the caller must re-resolve the
    /// typed auth binding through the resolver. Distinct from
    /// [`AuthError::RefreshFailed`] (a refresh was attempted and failed) and
    /// [`AuthError::RefreshRequired`] (the credential needs a refresh before
    /// provider use): re-resolution discards this lease and resolves anew.
    #[error("re-resolution required: {0}")]
    ResolveRequired(String),
    /// Interactive login is needed (OAuth, managed store not populated,
    /// platform default requiring browser flow, etc.).
    #[error("interactive login required")]
    InteractiveLoginRequired,
    /// Host-owned auth resolver is not available on this surface.
    #[error("host-owned auth unavailable on this surface")]
    HostOwnedUnavailable,
    /// Low-level I/O or parsing failure during resolution.
    #[error("auth I/O failure: {0}")]
    Io(String),
    /// Catch-all for provider-specific diagnostic messages that don't map
    /// to another variant.
    #[error("auth error: {0}")]
    Other(String),
    /// The operating-system credential store reported that the user denied
    /// access to the stored credential. Not absence.
    #[error("credential access denied")]
    CredentialAccessDenied,
    /// The operating-system credential store reported that reading the
    /// stored credential needs user interaction. Not absence.
    #[error("credential access requires user interaction")]
    CredentialInteractionRequired,
    /// A lookup for this credential is already in flight; no new
    /// operating-system call was started.
    #[error("credential access pending")]
    CredentialAccessPending,
    /// The credential store cannot answer now (busy, at capacity, not
    /// observed or failed). Not absence.
    #[error("credential store unavailable: {0}")]
    CredentialStoreUnavailable(String),
    /// The credential's source (a token exchange, an identity or token
    /// endpoint) cannot answer now, or the host could not use its answer:
    /// nothing refused the credential, and a later attempt can succeed with
    /// no change to the credential. A refresh the host's own side refused
    /// (for example a token endpoint that answered with a redirect, which
    /// credential requests never follow) succeeds only once the host's
    /// configuration or the endpoint's answer changes. Not a credential fact.
    #[error("credential source unavailable: {reason}")]
    SourceUnavailable { reason: String },
}

/// The detail of a token exchange the provider refused while naming neither
/// a rate limit nor an action on the account: nothing says whether a later
/// attempt passes. The built-in Copilot backend reports it.
pub const AUTH_DETAIL_TOKEN_EXCHANGE_REFUSED: &str = "token_exchange_refused";

/// What a provider-authentication failure adds to its kind: a bounded name
/// a provider runtime states from a typed fact it holds, never the
/// provider's own words.
///
/// It rides beside the released error and failure types, never inside them:
/// a provider runtime states it into the resolution's
/// [`AuthFailureDetailSlot`], and a session error carries it in its
/// provider-auth data as the member `detail`
/// ([`crate::service::SessionError::provider_auth_failure_with_detail`],
/// [`crate::service::SessionError::provider_auth_failure_detail`]).
///
/// What the failure tells the caller to do ([`Self::what_to_do`]) matches
/// it without a wildcard, so a detail added here does not compile until its
/// words are decided. On the wire the detail is its name, an open string
/// ([`AUTH_DETAIL_TOKEN_EXCHANGE_REFUSED`]). A name this build does not
/// know reads as no detail ([`Self::from_name`]): the failure keeps its
/// kind, which decides everything a host does, and says nothing more.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum AuthFailureDetail {
    /// The token exchange was refused, and the answer named neither a rate
    /// limit nor an action on the account. The failure keeps its kind (it
    /// may pass by itself); when it keeps being refused a person signs in
    /// again or checks the account's access.
    TokenExchangeRefused,
}

impl AuthFailureDetail {
    /// The detail a wire name states, when this build knows the name.
    pub fn from_name(name: &str) -> Option<Self> {
        match name {
            AUTH_DETAIL_TOKEN_EXCHANGE_REFUSED => Some(Self::TokenExchangeRefused),
            _ => None,
        }
    }

    /// The detail's wire name.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::TokenExchangeRefused => AUTH_DETAIL_TOKEN_EXCHANGE_REFUSED,
        }
    }

    /// What the detail tells the caller to do, as one sentence.
    pub const fn what_to_do(self) -> &'static str {
        match self {
            // Both directions, because the provider stated neither.
            Self::TokenExchangeRefused => {
                "The provider refused the account's token exchange and named neither a rate \
                 limit nor an action on the account: try again, and if it is refused again, \
                 sign in again or check the account's access."
            }
        }
    }
}

impl std::fmt::Display for AuthFailureDetail {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Where a provider runtime states what its failure adds to the kind
/// ([`AuthFailureDetail`]), for one resolution.
///
/// The error types a resolution fails with are released and closed, so the
/// detail does not ride in them. The caller that wants it makes a slot,
/// hands it to the resolution, and takes what was stated once the resolution
/// has failed. A slot is shared by its clones. Nothing is stated for a
/// failure whose kind says it all, and a resolution that succeeds leaves
/// whatever an earlier attempt stated for its caller to clear.
#[derive(Debug, Clone, Default)]
pub struct AuthFailureDetailSlot(std::sync::Arc<std::sync::Mutex<Option<AuthFailureDetail>>>);

impl AuthFailureDetailSlot {
    /// An empty slot.
    pub fn new() -> Self {
        Self::default()
    }

    /// State the detail of the failure this resolution is about to return.
    /// A later statement replaces an earlier one.
    pub fn state(&self, detail: AuthFailureDetail) {
        *self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(detail);
    }

    /// Take what was stated, leaving the slot empty.
    pub fn take(&self) -> Option<AuthFailureDetail> {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take()
    }
}

impl AuthError {
    /// Return the stable discriminant kind for wire classification.
    pub fn kind(&self) -> AuthErrorKind {
        match self {
            Self::MissingSecret => AuthErrorKind::MissingSecret,
            Self::UnsupportedCombination { .. } => AuthErrorKind::UnsupportedCombination,
            Self::MissingRequiredMetadata(_) => AuthErrorKind::MissingRequiredMetadata,
            Self::WorkspaceMismatch => AuthErrorKind::WorkspaceMismatch,
            Self::StaleCredential => AuthErrorKind::StaleCredential,
            Self::RefreshRequired => AuthErrorKind::RefreshRequired,
            Self::LeaseAbsent => AuthErrorKind::LeaseAbsent,
            Self::UserReauthRequired => AuthErrorKind::UserReauthRequired,
            Self::Expired => AuthErrorKind::Expired,
            Self::RefreshFailed(_) => AuthErrorKind::RefreshFailed,
            Self::ResolveRequired(_) => AuthErrorKind::ResolveRequired,
            Self::InteractiveLoginRequired => AuthErrorKind::InteractiveLoginRequired,
            Self::HostOwnedUnavailable => AuthErrorKind::HostOwnedUnavailable,
            Self::Io(_) => AuthErrorKind::Io,
            Self::Other(_) => AuthErrorKind::Other,
            Self::CredentialAccessDenied => AuthErrorKind::CredentialAccessDenied,
            Self::CredentialInteractionRequired => AuthErrorKind::CredentialInteractionRequired,
            Self::CredentialAccessPending => AuthErrorKind::CredentialAccessPending,
            Self::CredentialStoreUnavailable(_) => AuthErrorKind::CredentialStoreUnavailable,
            Self::SourceUnavailable { .. } => AuthErrorKind::SourceUnavailable,
        }
    }
}

/// Stable discriminant for [`AuthError`]. Used in serialized error summaries
/// and for SDK-facing wire codes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum AuthErrorKind {
    MissingSecret,
    UnsupportedCombination,
    MissingRequiredMetadata,
    WorkspaceMismatch,
    StaleCredential,
    RefreshRequired,
    LeaseAbsent,
    UserReauthRequired,
    Expired,
    RefreshFailed,
    ResolveRequired,
    InteractiveLoginRequired,
    HostOwnedUnavailable,
    Io,
    Other,
    CredentialAccessDenied,
    CredentialInteractionRequired,
    CredentialAccessPending,
    CredentialStoreUnavailable,
    SourceUnavailable,
}

impl AuthErrorKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::MissingSecret => "missing_secret",
            Self::UnsupportedCombination => "unsupported_combination",
            Self::MissingRequiredMetadata => "missing_required_metadata",
            Self::WorkspaceMismatch => "workspace_mismatch",
            Self::StaleCredential => "stale_credential",
            Self::RefreshRequired => "refresh_required",
            Self::LeaseAbsent => "lease_absent",
            Self::UserReauthRequired => "user_reauth_required",
            Self::Expired => "expired",
            Self::RefreshFailed => "refresh_failed",
            Self::ResolveRequired => "resolve_required",
            Self::InteractiveLoginRequired => "interactive_login_required",
            Self::HostOwnedUnavailable => "host_owned_unavailable",
            Self::Io => "io",
            Self::Other => "other",
            Self::CredentialAccessDenied => "credential_access_denied",
            Self::CredentialInteractionRequired => "credential_interaction_required",
            Self::CredentialAccessPending => "credential_access_pending",
            Self::CredentialStoreUnavailable => "credential_store_unavailable",
            Self::SourceUnavailable => "source_unavailable",
        }
    }

    /// Whether a failure of this kind clears with no change to the
    /// credential: the credential's source cannot answer now
    /// ([`Self::SourceUnavailable`]; a refresh the host's own side refused
    /// clears only once the host's configuration or the endpoint's answer
    /// changes), the operating-system credential store cannot answer now
    /// ([`Self::CredentialStoreUnavailable`]), or a lookup of the credential
    /// is already in flight ([`Self::CredentialAccessPending`]). A build that
    /// fails for such a cause is worth trying again later.
    #[must_use]
    pub const fn clears_on_its_own(self) -> bool {
        matches!(
            self,
            Self::SourceUnavailable
                | Self::CredentialStoreUnavailable
                | Self::CredentialAccessPending
        )
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn kind_maps_each_variant() {
        assert_eq!(
            AuthError::MissingSecret.kind(),
            AuthErrorKind::MissingSecret
        );
        assert_eq!(
            AuthError::WorkspaceMismatch.kind(),
            AuthErrorKind::WorkspaceMismatch
        );
        assert_eq!(
            AuthError::StaleCredential.kind(),
            AuthErrorKind::StaleCredential
        );
        assert_eq!(
            AuthError::RefreshRequired.kind(),
            AuthErrorKind::RefreshRequired
        );
        assert_eq!(AuthError::LeaseAbsent.kind(), AuthErrorKind::LeaseAbsent);
        assert_eq!(
            AuthError::UserReauthRequired.kind(),
            AuthErrorKind::UserReauthRequired
        );
        assert_eq!(AuthError::Expired.kind(), AuthErrorKind::Expired);
        assert_eq!(
            AuthError::RefreshFailed("x".into()).kind(),
            AuthErrorKind::RefreshFailed,
        );
        assert_eq!(
            AuthError::ResolveRequired("x".into()).kind(),
            AuthErrorKind::ResolveRequired,
        );
        assert_eq!(
            AuthError::InteractiveLoginRequired.kind(),
            AuthErrorKind::InteractiveLoginRequired,
        );
    }

    #[test]
    fn display_is_stable_nonempty() {
        for err in [
            AuthError::MissingSecret,
            AuthError::UnsupportedCombination {
                backend: "b".into(),
                auth: "a".into(),
            },
            AuthError::MissingRequiredMetadata("workspace_id".into()),
            AuthError::WorkspaceMismatch,
            AuthError::StaleCredential,
            AuthError::RefreshRequired,
            AuthError::LeaseAbsent,
            AuthError::UserReauthRequired,
            AuthError::Expired,
            AuthError::RefreshFailed("timeout".into()),
            AuthError::ResolveRequired("re-resolve binding".into()),
            AuthError::InteractiveLoginRequired,
            AuthError::HostOwnedUnavailable,
            AuthError::Io("file missing".into()),
            AuthError::Other("x".into()),
        ] {
            assert!(!err.to_string().is_empty(), "{err:?}");
        }
    }

    #[test]
    fn error_kind_serde_roundtrip() {
        let k = AuthErrorKind::MissingSecret;
        let s = serde_json::to_string(&k).unwrap();
        assert_eq!(s, "\"missing_secret\"");
        let back: AuthErrorKind = serde_json::from_str(&s).unwrap();
        assert_eq!(back, k);
    }

    /// An unavailable credential source keeps its kind and reason through
    /// the wire form, and its kind is the wire token `source_unavailable`.
    #[test]
    fn a_source_unavailable_error_keeps_its_kind_and_reason() {
        let error = AuthError::SourceUnavailable {
            reason: "token exchange answered 503".into(),
        };
        assert_eq!(error.kind(), AuthErrorKind::SourceUnavailable);
        assert_eq!(error.kind().as_str(), "source_unavailable");
        let wire = serde_json::to_value(&error).unwrap();
        assert_eq!(
            wire,
            serde_json::json!({"kind": "source_unavailable", "reason": "token exchange answered 503"})
        );
        let back: AuthError = serde_json::from_value(wire).unwrap();
        assert_eq!(back, error);
    }

    /// The error's wire form is the released one: a kind and a reason, and
    /// no other member. A form that carries a member this type does not
    /// have (a `detail` an unreleased build wrote) still reads, as its kind
    /// and reason. The detail's own names read by name, and a name this
    /// build does not know is no detail.
    #[test]
    fn a_source_unavailable_error_has_the_released_wire_form_and_a_detail_is_a_name() {
        let error = AuthError::SourceUnavailable {
            reason: "token endpoint answered 403".into(),
        };
        let wire = serde_json::to_value(&error).unwrap();
        assert_eq!(
            wire,
            serde_json::json!({
                "kind": "source_unavailable",
                "reason": "token endpoint answered 403",
            })
        );
        let with_member: AuthError = serde_json::from_value(serde_json::json!({
            "kind": "source_unavailable",
            "reason": "token endpoint answered 403",
            "detail": "token_exchange_refused",
        }))
        .unwrap();
        assert_eq!(with_member, error);

        assert_eq!(AuthFailureDetail::from_name("a_later_detail"), None);
        assert_eq!(
            AuthFailureDetail::from_name(AUTH_DETAIL_TOKEN_EXCHANGE_REFUSED),
            Some(AuthFailureDetail::TokenExchangeRefused)
        );
        assert_eq!(
            AuthFailureDetail::TokenExchangeRefused.to_string(),
            AUTH_DETAIL_TOKEN_EXCHANGE_REFUSED
        );
        assert!(
            AuthFailureDetail::TokenExchangeRefused
                .what_to_do()
                .contains("sign in again")
        );
    }

    /// A slot holds what the resolution stated last, is shared by its
    /// clones, and is empty once taken.
    #[test]
    fn a_detail_slot_gives_what_was_stated_once() {
        let slot = AuthFailureDetailSlot::new();
        assert_eq!(slot.take(), None, "nothing stated");
        let handed_down = slot.clone();
        handed_down.state(AuthFailureDetail::TokenExchangeRefused);
        assert_eq!(
            slot.take(),
            Some(AuthFailureDetail::TokenExchangeRefused),
            "the caller's clone reads what the resolution's clone stated"
        );
        assert_eq!(slot.take(), None, "taken once");
        assert_eq!(handed_down.take(), None);
    }

    /// Exactly the kinds whose cause passes without any change to the
    /// credential clear on their own.
    #[test]
    fn only_the_transient_kinds_clear_on_their_own() {
        let clearing = [
            AuthErrorKind::SourceUnavailable,
            AuthErrorKind::CredentialStoreUnavailable,
            AuthErrorKind::CredentialAccessPending,
        ];
        for kind in [
            AuthErrorKind::MissingSecret,
            AuthErrorKind::UnsupportedCombination,
            AuthErrorKind::MissingRequiredMetadata,
            AuthErrorKind::WorkspaceMismatch,
            AuthErrorKind::StaleCredential,
            AuthErrorKind::RefreshRequired,
            AuthErrorKind::LeaseAbsent,
            AuthErrorKind::UserReauthRequired,
            AuthErrorKind::Expired,
            AuthErrorKind::RefreshFailed,
            AuthErrorKind::ResolveRequired,
            AuthErrorKind::InteractiveLoginRequired,
            AuthErrorKind::HostOwnedUnavailable,
            AuthErrorKind::Io,
            AuthErrorKind::Other,
            AuthErrorKind::CredentialAccessDenied,
            AuthErrorKind::CredentialInteractionRequired,
            AuthErrorKind::CredentialAccessPending,
            AuthErrorKind::CredentialStoreUnavailable,
            AuthErrorKind::SourceUnavailable,
        ] {
            assert_eq!(
                kind.clears_on_its_own(),
                clearing.contains(&kind),
                "{}",
                kind.as_str()
            );
        }
    }
}
