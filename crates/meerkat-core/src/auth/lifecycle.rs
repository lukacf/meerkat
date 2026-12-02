//! Auth lifecycle publication helpers.
//!
//! TokenStore owns credential material. AuthMachine owns lifecycle state.
//! Surfaces that write or clear credentials use these helpers so the public
//! status path observes the machine-owned lease instead of deriving phase from
//! persisted token bytes.

use chrono::{DateTime, Utc};
use thiserror::Error;

#[cfg(not(target_arch = "wasm32"))]
use std::{
    collections::HashMap,
    sync::{Arc, OnceLock, Weak},
};

use super::status::AuthStatusPhase;
#[cfg(not(target_arch = "wasm32"))]
use super::token_store::{
    CredentialMutationError, CredentialMutationOutcome, ProviderAuthPersistence, TokenStore,
    TokenStoreAccess, TokenStoreObservation,
};
use super::token_store::{PersistedAuthMode, PersistedTokens, TokenKey, TokenStoreError};
use crate::connection::{AuthBindingRef, AuthCredentialIdentity};
use crate::generated::auth_lease_durable_lifecycle_marker as durable_marker;
use crate::handles::{
    AuthLeasePhase, AuthLeaseRestoreSnapshot, AuthLeaseSnapshot, AuthLeaseTransition,
    DslTransitionError, GeneratedAuthLeaseHandle, LeaseKey,
};

#[cfg(not(target_arch = "wasm32"))]
type LoginLifecycleLockMap = parking_lot::Mutex<HashMap<LeaseKey, Weak<LeaseLifecycleOwner>>>;

/// One lease's lifecycle exclusion and the guard that currently holds it, so
/// admitted credential work can keep that same exclusion until it settles.
#[cfg(not(target_arch = "wasm32"))]
struct LeaseLifecycleOwner {
    lock: Arc<tokio::sync::Mutex<()>>,
    held: parking_lot::Mutex<Weak<HeldLeaseLifecycle>>,
    /// Operating-system credential operations still physically running that
    /// retain the held exclusion.
    physical: std::sync::atomic::AtomicUsize,
    /// Wakes unattended waiters when such an operation starts.
    physical_started: tokio::sync::Notify,
}

/// A held lifecycle exclusion. The lease is released only when its guard and
/// every retention of it are gone.
#[cfg(not(target_arch = "wasm32"))]
struct HeldLeaseLifecycle {
    _guard: tokio::sync::OwnedMutexGuard<()>,
    owner: Arc<LeaseLifecycleOwner>,
}

#[cfg(not(target_arch = "wasm32"))]
static LOGIN_LIFECYCLE_LOCKS: OnceLock<LoginLifecycleLockMap> = OnceLock::new();

#[cfg(not(target_arch = "wasm32"))]
fn login_lifecycle_locks() -> &'static LoginLifecycleLockMap {
    LOGIN_LIFECYCLE_LOCKS.get_or_init(|| parking_lot::Mutex::new(HashMap::new()))
}

/// Process-local guard that serializes credential commit, terminal OAuth
/// consume, and compensating rollback for one auth binding.
#[cfg(not(target_arch = "wasm32"))]
pub struct AuthLoginLifecycleGuard {
    lease_key: LeaseKey,
    _held: Arc<HeldLeaseLifecycle>,
}

#[cfg(not(target_arch = "wasm32"))]
impl AuthLoginLifecycleGuard {
    /// The normalized lease actually excluded by this guard. The guard cannot
    /// be reconstructed from this data and is not transferable to another key.
    pub fn lease_key(&self) -> &LeaseKey {
        &self.lease_key
    }
}

/// A retention of a held lifecycle exclusion by an operating-system
/// credential operation that is physically running. The operation keeps it
/// until it settles, so the exclusion outlives a cancelled caller or a
/// dropped runtime in a running host. It grants no other authority.
#[cfg(not(target_arch = "wasm32"))]
pub struct AuthLoginLifecycleRetention {
    held: Arc<HeldLeaseLifecycle>,
}

#[cfg(not(target_arch = "wasm32"))]
impl Drop for AuthLoginLifecycleRetention {
    fn drop(&mut self) {
        self.held
            .owner
            .physical
            .fetch_sub(1, std::sync::atomic::Ordering::AcqRel);
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl std::fmt::Debug for AuthLoginLifecycleRetention {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("AuthLoginLifecycleRetention")
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn auth_login_lifecycle_owner(lease_key: &LeaseKey) -> Arc<LeaseLifecycleOwner> {
    let mut owners = login_lifecycle_locks().lock();
    owners.retain(|_, owner| owner.strong_count() > 0);
    if let Some(owner) = owners.get(lease_key).and_then(Weak::upgrade) {
        owner
    } else {
        let owner = Arc::new(LeaseLifecycleOwner {
            lock: Arc::new(tokio::sync::Mutex::new(())),
            held: parking_lot::Mutex::new(Weak::new()),
            physical: std::sync::atomic::AtomicUsize::new(0),
            physical_started: tokio::sync::Notify::new(),
        });
        owners.insert(lease_key.clone(), Arc::downgrade(&owner));
        owner
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn hold_lease_lifecycle(
    owner: Arc<LeaseLifecycleOwner>,
    guard: tokio::sync::OwnedMutexGuard<()>,
) -> Arc<HeldLeaseLifecycle> {
    let held = Arc::new(HeldLeaseLifecycle {
        _guard: guard,
        owner: Arc::clone(&owner),
    });
    *owner.held.lock() = Arc::downgrade(&held);
    held
}

#[cfg(not(target_arch = "wasm32"))]
pub async fn acquire_auth_login_lifecycle_guard(lease_key: &LeaseKey) -> AuthLoginLifecycleGuard {
    let owner = auth_login_lifecycle_owner(lease_key);
    let guard = Arc::clone(&owner.lock).lock_owned().await;
    AuthLoginLifecycleGuard {
        lease_key: lease_key.clone(),
        _held: hold_lease_lifecycle(owner, guard),
    }
}

/// Retain the lifecycle exclusion that is held for `lease_key` right now, for
/// an operating-system credential operation that is about to run, or `None`
/// when nobody holds it. The operation keeps the exclusion until it settles;
/// unattended waiters learn at once that it is physically held.
#[cfg(not(target_arch = "wasm32"))]
pub fn retain_auth_login_lifecycle_exclusion(
    lease_key: &LeaseKey,
) -> Option<AuthLoginLifecycleRetention> {
    let owner = login_lifecycle_locks()
        .lock()
        .get(lease_key)
        .and_then(Weak::upgrade)?;
    let held = owner.held.lock().upgrade()?;
    owner
        .physical
        .fetch_add(1, std::sync::atomic::Ordering::AcqRel);
    owner.physical_started.notify_waiters();
    Some(AuthLoginLifecycleRetention { held })
}

/// Acquire the lease guard for unattended credential work (provider setup,
/// request preparation). If the lease's exclusion is retained by an
/// operating-system credential operation that is still physically running,
/// return `None` at once instead of waiting behind it; ordinary contention is
/// waited out as before.
#[cfg(not(target_arch = "wasm32"))]
pub async fn acquire_auth_login_lifecycle_guard_for_unattended(
    lease_key: &LeaseKey,
) -> Option<AuthLoginLifecycleGuard> {
    let owner = auth_login_lifecycle_owner(lease_key);
    loop {
        let started = owner.physical_started.notified();
        tokio::pin!(started);
        started.as_mut().enable();
        if owner.physical.load(std::sync::atomic::Ordering::Acquire) > 0 {
            return None;
        }
        tokio::select! {
            guard = Arc::clone(&owner.lock).lock_owned() => {
                return Some(AuthLoginLifecycleGuard {
                    lease_key: lease_key.clone(),
                    _held: hold_lease_lifecycle(Arc::clone(&owner), guard),
                });
            }
            () = &mut started => {}
        }
    }
}

/// Attempt the same process-local lease ownership without waiting for its
/// current owner. Uses the existing short registry lock, then try-locks the
/// exact lease. `None` means busy, not denied, absent or safe to use unguarded.
/// This performs no credential I/O, readiness check, or lifecycle mutation.
/// Callers already holding native custody must not fall back to awaiting the
/// lease while retaining those locks.
#[cfg(not(target_arch = "wasm32"))]
pub fn try_acquire_auth_login_lifecycle_guard(
    lease_key: &LeaseKey,
) -> Option<AuthLoginLifecycleGuard> {
    let owner = auth_login_lifecycle_owner(lease_key);
    let guard = Arc::clone(&owner.lock).try_lock_owned().ok()?;
    Some(AuthLoginLifecycleGuard {
        lease_key: lease_key.clone(),
        _held: hold_lease_lifecycle(owner, guard),
    })
}

pub fn persisted_token_expires_at_epoch_secs(tokens: &PersistedTokens) -> u64 {
    tokens
        .expires_at
        .map(|ts| ts.timestamp().max(0) as u64)
        .unwrap_or(u64::MAX)
}

pub fn persisted_auth_mode_uses_oauth_login_lifecycle(mode: PersistedAuthMode) -> bool {
    match mode {
        PersistedAuthMode::ChatgptOauth
        | PersistedAuthMode::ExternalTokens
        | PersistedAuthMode::ClaudeAiOauth
        | PersistedAuthMode::OauthToApiKey
        | PersistedAuthMode::GoogleOauth
        | PersistedAuthMode::GithubCopilotOauth
        | PersistedAuthMode::McpOauth
        | PersistedAuthMode::ConnectorOauth => true,
        PersistedAuthMode::ApiKey
        | PersistedAuthMode::StaticBearer
        | PersistedAuthMode::Adc
        | PersistedAuthMode::ComputeAdc
        | PersistedAuthMode::Bedrock
        | PersistedAuthMode::Vertex
        | PersistedAuthMode::Foundry
        | PersistedAuthMode::ExternalAuthorizer
        | PersistedAuthMode::ConnectorClientSecret
        | PersistedAuthMode::McpAttachmentIdentityKey
        | PersistedAuthMode::McpServiceSecret
        | PersistedAuthMode::McpOauthClient
        | PersistedAuthMode::Command => false,
    }
}

/// Whether a credential of this mode can be created directly by writing a
/// secret at the `auth/profile/create` surfaces (RPC/REST). Direct-secret
/// modes (api key / static bearer) are creatable; OAuth-login-lifecycle modes
/// must use the `auth/login/start` + `auth/login/complete` flow instead.
///
/// Single owner of the "direct-secret only at create surfaces" predicate over
/// the typed [`PersistedAuthMode`].
pub fn persisted_auth_mode_is_directly_creatable(mode: PersistedAuthMode) -> bool {
    // A connector client secret, an MCP service secret and an MCP OAuth
    // client are server or client configuration owned by their own writers,
    // not credentials either surface may create.
    mode != PersistedAuthMode::ConnectorClientSecret
        && mode != PersistedAuthMode::McpAttachmentIdentityKey
        && mode != PersistedAuthMode::McpServiceSecret
        && mode != PersistedAuthMode::McpOauthClient
        && !persisted_auth_mode_uses_oauth_login_lifecycle(mode)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TokenLifecyclePublication {
    pub phase: Option<AuthLeasePhase>,
    pub generation: Option<u64>,
    pub expires_at: u64,
    pub credential_published_at_millis: Option<u64>,
}

#[derive(Debug, Error)]
pub enum TokenLifecycleMarkerError {
    /// The key holds client configuration (a connector client secret), which
    /// has no credential lifecycle.
    #[error("token key `{token_key}` is not a credential key")]
    NotACredentialKey { token_key: String },
    #[error(
        "AuthMachine lifecycle transition belongs to `{transition_key}`, not token key `{token_key}`"
    )]
    LeaseKeyMismatch {
        token_key: String,
        transition_key: String,
    },
    #[error(
        "AuthMachine lifecycle transition expires_at {transition_expires_at} does not match token expires_at {token_expires_at}"
    )]
    ExpiresAtMismatch {
        token_expires_at: u64,
        transition_expires_at: u64,
    },
    #[error("AuthMachine lifecycle transition did not carry a credential publication time")]
    CredentialPublicationTimeMissing,
}

fn mark_tokens_lifecycle_published_inner(
    key: &TokenKey,
    tokens: &PersistedTokens,
    phase: AuthLeasePhase,
    generation: u64,
    credential_published_at_millis: u64,
) -> PersistedTokens {
    let mut marked = tokens.clone();
    marked.metadata = durable_marker::metadata_with_marker(
        &marked.metadata,
        durable_marker::DurableAuthLifecycleMarker {
            token_key: key.clone(),
            phase,
            expires_at: persisted_token_expires_at_epoch_secs(tokens),
            generation,
            credential_published_at_millis,
        },
    );
    marked
}

#[cfg(test)]
fn mark_tokens_lifecycle_published(key: &TokenKey, tokens: &PersistedTokens) -> PersistedTokens {
    mark_tokens_lifecycle_published_inner(key, tokens, AuthLeasePhase::Valid, 1, 1)
}

pub fn mark_tokens_lifecycle_published_for_transition(
    key: &TokenKey,
    tokens: &PersistedTokens,
    transition: &AuthLeaseTransition,
) -> Result<PersistedTokens, TokenLifecycleMarkerError> {
    let Some(identity) = key.credential_identity() else {
        return Err(TokenLifecycleMarkerError::NotACredentialKey {
            token_key: key.to_string(),
        });
    };
    let token_lease_key = LeaseKey::from_credential_identity(identity);
    if transition.lease_key() != &token_lease_key {
        return Err(TokenLifecycleMarkerError::LeaseKeyMismatch {
            token_key: token_lease_key.to_string(),
            transition_key: transition.lease_key().to_string(),
        });
    }
    let token_expires_at = persisted_token_expires_at_epoch_secs(tokens);
    if transition.expires_at() != token_expires_at {
        return Err(TokenLifecycleMarkerError::ExpiresAtMismatch {
            token_expires_at,
            transition_expires_at: transition.expires_at(),
        });
    }
    let credential_published_at_millis = transition
        .credential_published_at_millis()
        .ok_or(TokenLifecycleMarkerError::CredentialPublicationTimeMissing)?;
    // The marker names the publication with the generation the lease records
    // for it: a publication the lease adopted (or restored after passing it)
    // keeps the generation its record was published with.
    Ok(mark_tokens_lifecycle_published_inner(
        key,
        tokens,
        transition.phase(),
        transition.marker_generation(),
        credential_published_at_millis,
    ))
}

pub fn tokens_lifecycle_published(tokens: &PersistedTokens) -> bool {
    durable_marker::metadata_has_valid_marker(&tokens.metadata)
}

pub fn tokens_lifecycle_published_generation(tokens: &PersistedTokens) -> Option<u64> {
    tokens_lifecycle_publication(tokens).and_then(|publication| publication.generation)
}

pub fn tokens_lifecycle_publication(tokens: &PersistedTokens) -> Option<TokenLifecyclePublication> {
    tokens_lifecycle_publication_inner(tokens, false)
}

pub fn tokens_lifecycle_publication_with_explicit_expiry(
    tokens: &PersistedTokens,
) -> Option<TokenLifecyclePublication> {
    tokens_lifecycle_publication_inner(tokens, true)
}

fn tokens_lifecycle_publication_inner(
    tokens: &PersistedTokens,
    _require_explicit_expiry: bool,
) -> Option<TokenLifecyclePublication> {
    let marker = durable_marker::read_marker_from_metadata(&tokens.metadata)?;
    Some(TokenLifecyclePublication {
        phase: Some(marker.phase),
        generation: Some(marker.generation),
        expires_at: marker.expires_at,
        credential_published_at_millis: Some(marker.credential_published_at_millis),
    })
}

pub fn tokens_lifecycle_published_credential_time(tokens: &PersistedTokens) -> Option<u64> {
    durable_marker::read_marker_from_metadata(&tokens.metadata)
        .map(|marker| marker.credential_published_at_millis)
}

/// Record a credential acquisition in the AuthMachine lease (an in-memory DSL
/// transition; no durable I/O).
///
/// Acquire-first ordering contract (shared by the MCP OAuth login and the
/// REST/CLI/RPC token-commit surfaces): call this BEFORE any durable
/// `TokenStore::save`, stamp the durable lifecycle marker from the returned
/// transition via [`mark_tokens_lifecycle_published_for_transition`], and
/// persist the credential in that single marked write. The marker is the
/// durable proof-of-acquisition; an unmarked persisted token is dead data and
/// is rejected by `restore_marked_token_lifecycle` /
/// [`rehydrate_marked_tokens_for_status`] and the resolver admission gate. A
/// rejected acquisition mutates nothing, so the caller propagates the error
/// without compensation; if the durable save fails AFTER acquisition, the
/// caller must roll the acquired lease back so no half-state survives.
pub fn publish_token_lifecycle_acquired(
    handle: &GeneratedAuthLeaseHandle,
    auth_binding: &AuthBindingRef,
    tokens: &PersistedTokens,
) -> Result<AuthLeaseTransition, DslTransitionError> {
    publish_token_lifecycle_acquired_for_identity(
        handle,
        &AuthCredentialIdentity::from_auth_binding(auth_binding),
        tokens,
    )
}

pub fn publish_token_lifecycle_acquired_for_identity(
    handle: &GeneratedAuthLeaseHandle,
    credential_identity: &AuthCredentialIdentity,
    tokens: &PersistedTokens,
) -> Result<AuthLeaseTransition, DslTransitionError> {
    let lease_key = LeaseKey::from_credential_identity(credential_identity);
    handle.acquire_lease_for_credential_publication(
        &lease_key,
        persisted_token_expires_at_epoch_secs(tokens),
    )
}

#[cfg(not(target_arch = "wasm32"))]
const CONTROLLER_CUSTODY_BUSY_FIRST_BACKOFF: std::time::Duration =
    std::time::Duration::from_millis(10);
#[cfg(not(target_arch = "wasm32"))]
const CONTROLLER_CUSTODY_BUSY_MAX_BACKOFF: std::time::Duration =
    std::time::Duration::from_millis(200);
/// How long a coordinated clear retries busy native controller custody for
/// its lease release: the budget a login commit's lifecycle publication has
/// (`meerkat-auth-core`), so a logout waits out the same momentary contention
/// a login does. It bounds only the release attempts, not the coordinator's
/// admission or the durable clear.
#[cfg(not(target_arch = "wasm32"))]
const CREDENTIAL_RELEASE_RETRY_BUDGET: std::time::Duration = std::time::Duration::from_secs(2);

/// Outcome of a credential publication bounded by a caller deadline.
#[cfg(not(target_arch = "wasm32"))]
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum BoundedLifecyclePublicationError {
    /// The publication was refused for a reason that is never retried.
    #[error("{0}")]
    Refused(DslTransitionError),
    /// The caller's deadline passed while native controller custody was busy.
    /// `last_busy` is the last typed Busy refusal; `None` means the deadline
    /// had already passed and no publication was attempted.
    #[error("credential publication deadline passed while controller custody was busy{}", last_busy.as_ref().map(|busy| format!(": {busy}")).unwrap_or_default())]
    DeadlineExceeded {
        last_busy: Option<DslTransitionError>,
    },
}

/// [`publish_token_lifecycle_acquired_for_identity`] retried while native
/// controller custody is busy, until the caller's monotonic `deadline`.
///
/// Each attempt is one complete publication: native custody is acquired and
/// its current references are checked again, and a refusal has released all
/// of it before this caller waits. Only the typed
/// [`ControllerReadinessFailure::Busy`](crate::authorization::ControllerReadinessFailure::Busy)
/// refusal is retried. The deadline is checked before every attempt, so an
/// expired deadline starts no publication; each wait is clipped to it.
#[cfg(not(target_arch = "wasm32"))]
pub async fn publish_token_lifecycle_acquired_for_identity_within(
    handle: &GeneratedAuthLeaseHandle,
    credential_identity: &AuthCredentialIdentity,
    tokens: &PersistedTokens,
    deadline: tokio::time::Instant,
) -> Result<AuthLeaseTransition, BoundedLifecyclePublicationError> {
    retry_busy_controller_custody(deadline, || {
        publish_token_lifecycle_acquired_for_identity(handle, credential_identity, tokens)
    })
    .await
}

#[cfg(not(target_arch = "wasm32"))]
async fn retry_busy_controller_custody<T>(
    deadline: tokio::time::Instant,
    mut attempt: impl FnMut() -> Result<T, DslTransitionError>,
) -> Result<T, BoundedLifecyclePublicationError> {
    let mut backoff = CONTROLLER_CUSTODY_BUSY_FIRST_BACKOFF;
    let mut last_busy = None;
    loop {
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        if remaining.is_zero() {
            return Err(BoundedLifecyclePublicationError::DeadlineExceeded { last_busy });
        }
        match attempt() {
            Err(error)
                if error.controller_readiness_refusal()
                    == Some(crate::authorization::ControllerReadinessFailure::Busy) =>
            {
                last_busy = Some(error);
            }
            result => return result.map_err(BoundedLifecyclePublicationError::Refused),
        }
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        tokio::time::sleep(backoff.min(remaining)).await;
        backoff = (backoff * 2).min(CONTROLLER_CUSTODY_BUSY_MAX_BACKOFF);
    }
}

pub fn publish_token_lifecycle_released(
    handle: &GeneratedAuthLeaseHandle,
    auth_binding: &AuthBindingRef,
) -> Result<(), DslTransitionError> {
    publish_token_lifecycle_released_for_identity(
        handle,
        &AuthCredentialIdentity::from_auth_binding(auth_binding),
    )
}

pub fn publish_token_lifecycle_released_for_identity(
    handle: &GeneratedAuthLeaseHandle,
    credential_identity: &AuthCredentialIdentity,
) -> Result<(), DslTransitionError> {
    let lease_key = LeaseKey::from_credential_identity(credential_identity);
    handle.release_lease(&lease_key)
}

#[derive(Debug, Error)]
pub enum TokenLifecycleClearError {
    #[error("credential mutation guard belongs to another lease")]
    LeaseGuardMismatch,
    #[error("AuthMachine lifecycle release failed: {0}")]
    AuthMachineRelease(DslTransitionError),
    #[error("TokenStore clear failed: {0}")]
    TokenStoreClear(TokenStoreError),
    /// The durable clear failed AND rolling the staged lease release back to
    /// the pre-clear snapshot was rejected. Both typed faults are carried;
    /// durable truth still holds the credential, so the next status rehydrate
    /// restores the lease projection from the durable lifecycle marker.
    #[error("TokenStore clear failed ({clear}); staged lease release rollback failed ({restore})")]
    StagedReleaseRestore {
        clear: TokenStoreError,
        restore: DslTransitionError,
    },
}

// Coordinator-private mutation. Its caller owns task completion and the
// normalized lease guard through physical clear and compensating restoration;
// `admission` is the coordinator's credential-fence guard for the clear.
#[cfg(not(target_arch = "wasm32"))]
async fn clear_tokens_and_publish_lifecycle_released_under_guard(
    admission: &crate::realm_admission::AdmissionGuard,
    store: &dyn TokenStore,
    handle: &GeneratedAuthLeaseHandle,
    credential_identity: &AuthCredentialIdentity,
    guard: &AuthLoginLifecycleGuard,
) -> Result<(), TokenLifecycleClearError> {
    if guard.lease_key() != &LeaseKey::from_credential_identity(credential_identity) {
        return Err(TokenLifecycleClearError::LeaseGuardMismatch);
    }
    let key = TokenKey::from_credential_identity(credential_identity);
    let lease_key = LeaseKey::from_credential_identity(credential_identity);

    // Stage: release the lease BEFORE the durable commit, capturing the
    // pre-stage snapshot for rollback if the commit fails. Native controller
    // custody answers a typed Busy at once instead of waiting, and a refused
    // attempt changed nothing, so exactly that refusal is retried within the
    // budget, as a login publication is. Each attempt captures its snapshot
    // right before it releases.
    let stage = || {
        let staged = handle.capture_auth_lifecycle_restore_snapshot(&lease_key);
        handle
            .release_lease_with_guard(&lease_key, guard)
            .map(|()| staged)
    };
    let deadline = tokio::time::Instant::now() + CREDENTIAL_RELEASE_RETRY_BUDGET;
    let staged = match retry_busy_controller_custody(deadline, &stage).await {
        Ok(staged) => staged,
        Err(
            BoundedLifecyclePublicationError::Refused(error)
            | BoundedLifecyclePublicationError::DeadlineExceeded {
                last_busy: Some(error),
            },
        ) => return Err(TokenLifecycleClearError::AuthMachineRelease(error)),
        // The deadline passed before any attempt: make the one attempt an
        // unbounded release makes, so no refusal is invented.
        Err(BoundedLifecyclePublicationError::DeadlineExceeded { last_busy: None }) => {
            stage().map_err(TokenLifecycleClearError::AuthMachineRelease)?
        }
    };

    // Commit: one durable mutation destroys the credential and its lifecycle
    // marker together.
    if let Err(clear_err) = store
        .clear_for(admission, &key, TokenStoreAccess::Interactive)
        .await
    {
        // Pre-commit rollback: durable truth still holds the credential, so
        // restoring the staged release keeps the lease projection aligned.
        if let Err(restore_err) = restore_token_lifecycle_snapshot(handle, &staged) {
            return Err(TokenLifecycleClearError::StagedReleaseRestore {
                clear: clear_err,
                restore: restore_err,
            });
        }
        return Err(TokenLifecycleClearError::TokenStoreClear(clear_err));
    }
    Ok(())
}

/// The former borrowed clear helpers are deliberately unavailable: dropping
/// a borrowed mutation future could abandon its compensation.
/// ```compile_fail
/// use meerkat_core::clear_tokens_and_publish_lifecycle_released;
/// ```
/// ```compile_fail
/// use meerkat_core::clear_tokens_and_publish_lifecycle_released_for_identity;
/// ```
/// Clear one persisted credential inside the backend-derived mutation
/// authority shared with refresh and login.
///
/// The complete lifecycle stage, durable clear, and any rollback remain inside
/// the coordinator transaction. A concurrent refresh can therefore run either
/// before this operation or after it observes the cleared store, but can never
/// commit stale bytes after a successful logout/profile deletion.
/// A release veto precedes durable clear. Native controller custody that is
/// busy for a moment is waited out for at most two seconds, the budget a login
/// publication has; every other veto returns at once. Failed clear restores
/// the captured predecessor; restoration failure remains combined with the
/// clear failure.
/// Cancellation of this caller does not cancel the coordinator-owned operation.
/// Status readers share the lease guard and cannot restore the predecessor
/// while deletion or compensation is in progress.
#[cfg(not(target_arch = "wasm32"))]
pub async fn clear_tokens_and_publish_lifecycle_released_coordinated(
    persistence: ProviderAuthPersistence,
    handle: GeneratedAuthLeaseHandle,
    auth_binding: AuthBindingRef,
) -> Result<(), CredentialMutationError> {
    clear_tokens_and_publish_lifecycle_released_coordinated_for_identity(
        persistence,
        handle,
        AuthCredentialIdentity::from_auth_binding(&auth_binding),
    )
    .await
}

#[cfg(not(target_arch = "wasm32"))]
pub async fn clear_tokens_and_publish_lifecycle_released_coordinated_for_identity(
    persistence: ProviderAuthPersistence,
    handle: GeneratedAuthLeaseHandle,
    credential_identity: AuthCredentialIdentity,
) -> Result<(), CredentialMutationError> {
    clear_tokens_and_publish_lifecycle_released_coordinated_with_mode(
        persistence,
        handle,
        credential_identity,
        None,
    )
    .await
}

/// Clear only a credential of the expected mode. The mode check, lifecycle
/// stage, durable clear and compensation share one coordinator transaction and
/// lease guard, so a replacement cannot enter between validation and removal.
#[cfg(not(target_arch = "wasm32"))]
pub async fn clear_tokens_and_publish_lifecycle_released_coordinated_for_mode(
    persistence: ProviderAuthPersistence,
    handle: GeneratedAuthLeaseHandle,
    credential_identity: AuthCredentialIdentity,
    expected_mode: PersistedAuthMode,
) -> Result<(), CredentialMutationError> {
    clear_tokens_and_publish_lifecycle_released_coordinated_with_mode(
        persistence,
        handle,
        credential_identity,
        Some(expected_mode),
    )
    .await
}

#[cfg(not(target_arch = "wasm32"))]
async fn clear_tokens_and_publish_lifecycle_released_coordinated_with_mode(
    persistence: ProviderAuthPersistence,
    handle: GeneratedAuthLeaseHandle,
    credential_identity: AuthCredentialIdentity,
    expected_mode: Option<PersistedAuthMode>,
) -> Result<(), CredentialMutationError> {
    let key = TokenKey::from_credential_identity(&credential_identity);
    let store = persistence.token_store();
    let refresh_coordinator = persistence.refresh_coordinator();
    let outcome = refresh_coordinator
        .with_exclusive_mutation(
            key,
            Box::new(move |admission| {
                Box::pin(async move {
                    let lease_key = LeaseKey::from_credential_identity(&credential_identity);
                    let guard = acquire_auth_login_lifecycle_guard(&lease_key).await;
                    if let Some(expected_mode) = expected_mode {
                        let key = TokenKey::from_credential_identity(&credential_identity);
                        if let Some(tokens) = store
                            .load_for(&key, TokenStoreAccess::Interactive)
                            .await
                            .map_err(CredentialMutationError::from_token_store)?
                            && tokens.auth_mode != expected_mode
                        {
                            return Err(CredentialMutationError::SlotRefused(
                                super::token_store::CredentialSlotRefusal::ModeMismatch,
                            ));
                        }
                    }
                    rehydrate_durable_predecessor_for_mutation_for_identity(
                        store.as_ref(),
                        &handle,
                        &credential_identity,
                        Utc::now(),
                        &guard,
                    )
                    .await
                    .map_err(|error| {
                        CredentialMutationError::AuthLifecycle(error.to_string())
                    })?;
                    clear_tokens_and_publish_lifecycle_released_under_guard(
                        &admission,
                        store.as_ref(),
                        &handle,
                        &credential_identity,
                        &guard,
                    )
                    .await
                    .map_err(|error| match error {
                        TokenLifecycleClearError::LeaseGuardMismatch => CredentialMutationError::AuthLifecycle("credential mutation guard belongs to another lease".into()),
                        TokenLifecycleClearError::TokenStoreClear(error) => {
                            CredentialMutationError::TokenStore(error.to_string())
                        }
                        TokenLifecycleClearError::AuthMachineRelease(error) => {
                            CredentialMutationError::AuthLifecycle(error.to_string())
                        }
                        TokenLifecycleClearError::StagedReleaseRestore { clear, restore } => {
                            CredentialMutationError::AuthLifecycle(format!(
                                "TokenStore clear failed ({clear}); staged lifecycle rollback failed ({restore})"
                            ))
                        }
                    })?;
                    Ok(CredentialMutationOutcome::Cleared)
                })
            }),
        )
        .await?;
    match outcome {
        CredentialMutationOutcome::Cleared => Ok(()),
        CredentialMutationOutcome::Persisted(_) => Err(CredentialMutationError::Operation(
            "credential clear transaction returned persisted-token outcome".to_string(),
        )),
    }
}

/// Restore an AuthMachine lease projection from a previously captured
/// snapshot.
///
/// Callers that need to compensate a token write after a later step fails can
/// use this with the token snapshot captured before the write. If the previous
/// snapshot had no credential-backed active phase, this helper is a no-op; it
/// must not recreate credential authority from token bytes alone.
pub fn restore_token_lifecycle_snapshot(
    handle: &GeneratedAuthLeaseHandle,
    captured: &AuthLeaseRestoreSnapshot,
) -> Result<Option<AuthLeaseTransition>, DslTransitionError> {
    let snapshot = captured.snapshot();
    if !snapshot.credential_present {
        return Ok(None);
    }
    let Some(phase) = snapshot.phase else {
        return Ok(None);
    };
    if phase == AuthLeasePhase::Released {
        return Ok(None);
    }

    handle.restore_auth_lifecycle_snapshot(captured)
}

pub fn lease_snapshot_expires_at_datetime(snapshot: &AuthLeaseSnapshot) -> Option<DateTime<Utc>> {
    snapshot
        .expires_at
        .and_then(|secs| i64::try_from(secs).ok())
        .and_then(|secs| DateTime::<Utc>::from_timestamp(secs, 0))
}

#[derive(Debug)]
pub struct PublishedAuthStatus<'a> {
    pub phase: AuthStatusPhase,
    pub expires_at: Option<DateTime<Utc>>,
    pub tokens: Option<&'a PersistedTokens>,
}

#[cfg(not(target_arch = "wasm32"))]
#[derive(Debug, Error)]
pub enum AuthStatusRehydrateError {
    #[error("credential lifecycle guard belongs to another lease")]
    LeaseGuardMismatch,
    #[error("token store error: {0}")]
    TokenStore(#[from] TokenStoreError),
    #[error("AuthMachine lifecycle acquire failed: {0}")]
    LifecycleAcquire(DslTransitionError),
    #[error("AuthMachine lifecycle restore failed: {0}")]
    LifecycleRestore(DslTransitionError),
    #[error("AuthMachine lifecycle rollback failed after token marker save failure: {0}")]
    LifecycleRollback(DslTransitionError),
    #[error("TokenStore lifecycle marker save failed: {0}")]
    MarkerSave(TokenStoreError),
}

/// The publication `tokens` carries for this credential: its durable marker
/// names this token key and its expiry is the stored one. `None` for a
/// record without such a marker.
#[cfg(not(target_arch = "wasm32"))]
fn marked_publication_for_identity(
    tokens: &PersistedTokens,
    key: &TokenKey,
) -> Option<durable_marker::AuthLeaseDurableRestorePublication> {
    durable_marker::restore_publication_from_metadata(&tokens.metadata, key).filter(|publication| {
        publication.expires_at() == persisted_token_expires_at_epoch_secs(tokens)
    })
}

/// Restore the lease from `tokens` whatever the lease holds. The one
/// unconditional restore: the predecessor read of an exclusive credential
/// mutation uses it under the credential's coordinator lock, before the
/// replacement or clear it precedes, and a status read uses it for a lease
/// that does not require a new sign-in over a held credential.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn restore_marked_token_lifecycle_for_identity(
    auth_lease: &GeneratedAuthLeaseHandle,
    credential_identity: &AuthCredentialIdentity,
    tokens: &PersistedTokens,
) -> Result<Option<PersistedTokens>, AuthStatusRehydrateError> {
    let key = TokenKey::from_credential_identity(credential_identity);
    let Some(publication) = marked_publication_for_identity(tokens, &key) else {
        return Ok(None);
    };
    let lease_key = LeaseKey::from_credential_identity(credential_identity);
    auth_lease
        .restore_published_credential_lifecycle(&lease_key, &publication)
        .map_err(AuthStatusRehydrateError::LifecycleRestore)?;
    Ok(Some(tokens.clone()))
}

/// Take `tokens`, a stored record of this credential that the lease did not
/// publish itself, over the credential the lease holds, when the AuthMachine
/// says so ([`crate::handles::AuthLeaseHandle::take_stored_publication`]):
/// a lease that requires a new sign-in takes a record published strictly
/// after the credential it holds. Answers whether the record was taken.
///
/// The record is offered only when it is this credential's own, valid and
/// newer than the lease's publication by its durable marker (the marker
/// relation refuses a record that names another token key, or whose marker
/// expiry is not the stored one). The verdict and the restore run as one
/// step over the lease, on this record: the store is not read again.
///
/// The marker relation is read here, before the lease's registry lock is
/// taken. That is sound: what it reads of the lease (that it holds a
/// credential, and that the record is newer than its publication) the
/// AuthMachine decides again under the lock, as the Take verdict's own
/// guard, so a lease that changed in between answers Keep and nothing is
/// restored; and what it reads of the record (its marker names this token
/// key, which the handle checks once more before it takes the lock, and
/// its marker's expiry is the stored one) does not depend on the lease.
#[cfg(not(target_arch = "wasm32"))]
pub fn take_marked_tokens_over_refused_credential_for_identity(
    auth_lease: &GeneratedAuthLeaseHandle,
    credential_identity: &AuthCredentialIdentity,
    tokens: &PersistedTokens,
) -> Result<bool, AuthStatusRehydrateError> {
    let key = TokenKey::from_credential_identity(credential_identity);
    let lease_key = LeaseKey::from_credential_identity(credential_identity);
    let snapshot = auth_lease.snapshot(&lease_key);
    if !snapshot.credential_present
        || durable_marker::marker_relation_for_tokens_and_snapshot(tokens, &snapshot, &key)
            != durable_marker::AuthLeaseDurableMarkerRelation::TokenNewer
    {
        return Ok(false);
    }
    let Some(publication) =
        durable_marker::restore_publication_from_metadata(&tokens.metadata, &key)
    else {
        return Ok(false);
    };
    auth_lease
        .take_stored_publication(&lease_key, &publication)
        .map(|verdict| verdict == crate::handles::StoredPublicationAdoption::Take)
        .map_err(AuthStatusRehydrateError::LifecycleRestore)
}

#[cfg(not(target_arch = "wasm32"))]
pub async fn rehydrate_marked_tokens_for_status(
    token_store: &dyn TokenStore,
    auth_lease: &GeneratedAuthLeaseHandle,
    auth_binding: &AuthBindingRef,
    expected_mode: PersistedAuthMode,
    now: DateTime<Utc>,
) -> Result<Option<PersistedTokens>, AuthStatusRehydrateError> {
    rehydrate_marked_tokens_for_status_for_identity(
        token_store,
        auth_lease,
        &AuthCredentialIdentity::from_auth_binding(auth_binding),
        expected_mode,
        now,
    )
    .await
}

#[cfg(not(target_arch = "wasm32"))]
pub async fn rehydrate_marked_tokens_for_status_for_identity(
    token_store: &dyn TokenStore,
    auth_lease: &GeneratedAuthLeaseHandle,
    credential_identity: &AuthCredentialIdentity,
    expected_mode: PersistedAuthMode,
    now: DateTime<Utc>,
) -> Result<Option<PersistedTokens>, AuthStatusRehydrateError> {
    let lease_key = LeaseKey::from_credential_identity(credential_identity);
    let guard = acquire_auth_login_lifecycle_guard(&lease_key).await;
    rehydrate_marked_tokens_for_status_for_identity_with_guard(
        token_store,
        auth_lease,
        credential_identity,
        expected_mode,
        now,
        &guard,
    )
    .await
}

/// Rehydrate while the caller already owns this exact normalized lease.
/// Does not reacquire the mutex. Rejects the wrong guard before loading bytes
/// or touching AuthMachine. The caller retains the guard across the mutation.
#[cfg(not(target_arch = "wasm32"))]
pub async fn rehydrate_marked_tokens_for_status_with_guard(
    token_store: &dyn TokenStore,
    auth_lease: &GeneratedAuthLeaseHandle,
    auth_binding: &AuthBindingRef,
    expected_mode: PersistedAuthMode,
    now: DateTime<Utc>,
    guard: &AuthLoginLifecycleGuard,
) -> Result<Option<PersistedTokens>, AuthStatusRehydrateError> {
    rehydrate_marked_tokens_for_status_for_identity_with_guard(
        token_store,
        auth_lease,
        &AuthCredentialIdentity::from_auth_binding(auth_binding),
        expected_mode,
        now,
        guard,
    )
    .await
}

/// Identity form of the already-owned status operation.
#[cfg(not(target_arch = "wasm32"))]
pub async fn rehydrate_marked_tokens_for_status_for_identity_with_guard(
    token_store: &dyn TokenStore,
    auth_lease: &GeneratedAuthLeaseHandle,
    credential_identity: &AuthCredentialIdentity,
    expected_mode: PersistedAuthMode,
    now: DateTime<Utc>,
    guard: &AuthLoginLifecycleGuard,
) -> Result<Option<PersistedTokens>, AuthStatusRehydrateError> {
    if guard.lease_key() != &LeaseKey::from_credential_identity(credential_identity) {
        return Err(AuthStatusRehydrateError::LeaseGuardMismatch);
    }
    let key = TokenKey::from_credential_identity(credential_identity);
    let tokens = token_store
        .load_for(&key, TokenStoreAccess::Unattended)
        .await?;
    apply_marked_tokens_status_rehydration(
        tokens,
        auth_lease,
        credential_identity,
        expected_mode,
        now,
        guard,
    )
}

/// What a non-blocking public status read learned about one credential.
#[cfg(not(target_arch = "wasm32"))]
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum CredentialStatusRead {
    /// The store answered. `None` is proven absence.
    Answered(Option<PersistedTokens>),
    /// The credential's lifecycle owner is busy with credential work. Nothing
    /// was read or restored, and nothing waited.
    OwnerBusy,
    /// The store did not answer without operating-system interaction. This is
    /// never absence.
    Unanswered(TokenStoreObservation),
}

#[cfg(not(target_arch = "wasm32"))]
impl CredentialStatusRead {
    /// A status read from a store observation, with no lease restoration
    /// (the caller already has a live lease).
    pub fn from_observation(observation: TokenStoreObservation) -> Self {
        match observation {
            TokenStoreObservation::Present(tokens) => Self::Answered(Some(*tokens)),
            TokenStoreObservation::Missing => Self::Answered(None),
            observation => Self::Unanswered(observation),
        }
    }

    /// The tokens the store answered with, if it answered with any.
    pub fn tokens(&self) -> Option<&PersistedTokens> {
        match self {
            Self::Answered(tokens) => tokens.as_ref(),
            Self::OwnerBusy | Self::Unanswered(_) => None,
        }
    }

    /// The answered tokens, consuming the read.
    pub fn into_tokens(self) -> Option<PersistedTokens> {
        match self {
            Self::Answered(tokens) => tokens,
            Self::OwnerBusy | Self::Unanswered(_) => None,
        }
    }

    /// What this read could not observe, or `None` when the store answered.
    pub fn observation(&self) -> Option<super::status::CredentialObservation> {
        use super::status::CredentialObservation;
        match self {
            Self::Answered(_) => None,
            Self::OwnerBusy => Some(CredentialObservation::OwnerBusy),
            Self::Unanswered(observation) => Some(match observation {
                TokenStoreObservation::Pending => CredentialObservation::Pending,
                TokenStoreObservation::Denied => CredentialObservation::Denied,
                TokenStoreObservation::InteractionRequired => {
                    CredentialObservation::InteractionRequired
                }
                TokenStoreObservation::Unavailable => CredentialObservation::Unavailable,
                TokenStoreObservation::NotObserved
                | TokenStoreObservation::Present(_)
                | TokenStoreObservation::Missing => CredentialObservation::NotObserved,
            }),
        }
    }
}

/// Public status read for a credential with no live lease.
///
/// It never waits for the credential's lifecycle owner and never starts an
/// operating-system credential read. A busy owner is [`CredentialStatusRead::OwnerBusy`]
/// with no load and no restore. Only a store answer restores or releases the
/// lease, exactly as [`rehydrate_marked_tokens_for_status_for_identity`] does.
#[cfg(not(target_arch = "wasm32"))]
pub async fn observe_marked_tokens_for_status_for_identity(
    token_store: &dyn TokenStore,
    auth_lease: &GeneratedAuthLeaseHandle,
    credential_identity: &AuthCredentialIdentity,
    expected_mode: PersistedAuthMode,
    now: DateTime<Utc>,
) -> Result<CredentialStatusRead, AuthStatusRehydrateError> {
    let lease_key = LeaseKey::from_credential_identity(credential_identity);
    let Some(guard) = try_acquire_auth_login_lifecycle_guard(&lease_key) else {
        return Ok(CredentialStatusRead::OwnerBusy);
    };
    let key = TokenKey::from_credential_identity(credential_identity);
    let tokens = match token_store.observe_status(&key).await? {
        TokenStoreObservation::Present(tokens) => Some(*tokens),
        TokenStoreObservation::Missing => None,
        observation => return Ok(CredentialStatusRead::Unanswered(observation)),
    };
    apply_marked_tokens_status_rehydration(
        tokens,
        auth_lease,
        credential_identity,
        expected_mode,
        now,
        &guard,
    )
    .map(CredentialStatusRead::Answered)
}

/// Rehydrate from tokens the caller already read under this exact lease
/// guard, without reading the store again.
#[cfg(not(target_arch = "wasm32"))]
pub fn rehydrate_loaded_marked_tokens_with_guard(
    tokens: Option<PersistedTokens>,
    auth_lease: &GeneratedAuthLeaseHandle,
    credential_identity: &AuthCredentialIdentity,
    expected_mode: PersistedAuthMode,
    now: DateTime<Utc>,
    guard: &AuthLoginLifecycleGuard,
) -> Result<Option<PersistedTokens>, AuthStatusRehydrateError> {
    if guard.lease_key() != &LeaseKey::from_credential_identity(credential_identity) {
        return Err(AuthStatusRehydrateError::LeaseGuardMismatch);
    }
    apply_marked_tokens_status_rehydration(
        tokens,
        auth_lease,
        credential_identity,
        expected_mode,
        now,
        guard,
    )
}

/// Apply one answered status read under the exact lease guard.
#[cfg(not(target_arch = "wasm32"))]
fn apply_marked_tokens_status_rehydration(
    tokens: Option<PersistedTokens>,
    auth_lease: &GeneratedAuthLeaseHandle,
    credential_identity: &AuthCredentialIdentity,
    expected_mode: PersistedAuthMode,
    now: DateTime<Utc>,
    guard: &AuthLoginLifecycleGuard,
) -> Result<Option<PersistedTokens>, AuthStatusRehydrateError> {
    let key = TokenKey::from_credential_identity(credential_identity);
    let Some(tokens) = tokens else {
        // Durable truth holds no credential for this binding. The in-process
        // lease is a projection of durable truth: a credential-bearing lease
        // that outlived its durable record (e.g. a clear whose release
        // transition was rejected) is released here so public status cannot
        // keep projecting a credential the store no longer holds.
        let lease_key = LeaseKey::from_credential_identity(credential_identity);
        let captured = auth_lease.capture_auth_lifecycle_restore_snapshot(&lease_key);
        let snapshot = captured.snapshot();
        let lease_is_live = snapshot.credential_present
            && snapshot
                .phase
                .is_some_and(|phase| phase != AuthLeasePhase::Released);
        if lease_is_live {
            auth_lease
                .release_lease_with_guard(&lease_key, guard)
                .map_err(AuthStatusRehydrateError::LifecycleRestore)?;
        }
        return Ok(None);
    };
    if tokens.auth_mode != expected_mode {
        return Ok(None);
    }
    // A matching durable publication does not supersede a live Refreshing or
    // ReauthRequired phase. A lease that requires a new sign-in over the
    // credential it holds keeps that verdict on a status read as it does on
    // a use: the record is offered to the AuthMachine's take, which restores
    // it only when it was published after that credential (a later sign-in),
    // so a status read never gives a refused lease an older publication or
    // the refused one again. Every other nonmatching restoration keeps its
    // existing rules.
    let lease_key = LeaseKey::from_credential_identity(credential_identity);
    let snapshot = auth_lease.snapshot(&lease_key);
    let restored =
        if durable_marker::marker_relation_for_tokens_and_snapshot(&tokens, &snapshot, &key)
            == durable_marker::AuthLeaseDurableMarkerRelation::Matches
        {
            Some(tokens)
        } else if snapshot.credential_present
            && snapshot.phase == Some(AuthLeasePhase::ReauthRequired)
        {
            // The read still answers a valid marked record it did not take:
            // the lease's phase, not the record, says a new sign-in is needed.
            if marked_publication_for_identity(&tokens, &key).is_none() {
                None
            } else {
                take_marked_tokens_over_refused_credential_for_identity(
                    auth_lease,
                    credential_identity,
                    &tokens,
                )?;
                Some(tokens)
            }
        } else {
            restore_marked_token_lifecycle_for_identity(auth_lease, credential_identity, &tokens)?
        };
    if restored.is_some() {
        let lease_key = LeaseKey::from_credential_identity(credential_identity);
        auth_lease
            .observe_credential_freshness(
                &lease_key,
                now.timestamp().max(0) as u64,
                crate::handles::AUTH_LEASE_TTL_REFRESH_WINDOW_SECS,
            )
            .map_err(AuthStatusRehydrateError::LifecycleRestore)?;
    }
    Ok(restored)
}

/// Align the process-local AuthMachine projection with the exact durable
/// predecessor loaded inside an exclusive credential-mutation transaction.
///
/// A different process may have refreshed credential A into B before this
/// process acquires the coordinator lock. Login/profile replacement must
/// capture rollback state from B's durable lifecycle marker, not from the
/// caller's stale pre-lock projection of A. Missing, structurally malformed,
/// or invalidly-marked bytes are dead credentials: they release any stale
/// local lease before the explicit replacement/clear mutation proceeds.
/// Callers must retain the supplied exact lease guard through the complete
/// write or clear and compensation, not only this predecessor read. This
/// recovery is intentionally mutation-only; read/status paths continue to
/// surface malformed durable storage as a fault.
#[cfg(not(target_arch = "wasm32"))]
pub async fn rehydrate_durable_predecessor_for_mutation(
    token_store: &dyn TokenStore,
    auth_lease: &GeneratedAuthLeaseHandle,
    auth_binding: &AuthBindingRef,
    now: DateTime<Utc>,
    guard: &AuthLoginLifecycleGuard,
) -> Result<Option<PersistedTokens>, AuthStatusRehydrateError> {
    rehydrate_durable_predecessor_for_mutation_for_identity(
        token_store,
        auth_lease,
        &AuthCredentialIdentity::from_auth_binding(auth_binding),
        now,
        guard,
    )
    .await
}

/// The predecessor read of an explicit credential mutation (login, profile
/// replacement, logout): an interactive access.
#[cfg(not(target_arch = "wasm32"))]
pub async fn rehydrate_durable_predecessor_for_mutation_for_identity(
    token_store: &dyn TokenStore,
    auth_lease: &GeneratedAuthLeaseHandle,
    credential_identity: &AuthCredentialIdentity,
    now: DateTime<Utc>,
    guard: &AuthLoginLifecycleGuard,
) -> Result<Option<PersistedTokens>, AuthStatusRehydrateError> {
    rehydrate_durable_predecessor_for_mutation_with_access(
        token_store,
        auth_lease,
        credential_identity,
        now,
        guard,
        TokenStoreAccess::Interactive,
    )
    .await
}

/// The predecessor read of a credential mutation, for a stated access: an
/// unattended refresh normalization reads with `Unattended`.
#[cfg(not(target_arch = "wasm32"))]
pub async fn rehydrate_durable_predecessor_for_mutation_with_access(
    token_store: &dyn TokenStore,
    auth_lease: &GeneratedAuthLeaseHandle,
    credential_identity: &AuthCredentialIdentity,
    now: DateTime<Utc>,
    guard: &AuthLoginLifecycleGuard,
    access: TokenStoreAccess,
) -> Result<Option<PersistedTokens>, AuthStatusRehydrateError> {
    if guard.lease_key() != &LeaseKey::from_credential_identity(credential_identity) {
        return Err(AuthStatusRehydrateError::LeaseGuardMismatch);
    }
    let key = TokenKey::from_credential_identity(credential_identity);
    let tokens = match token_store.load_for(&key, access).await {
        Ok(tokens) => tokens,
        Err(TokenStoreError::Serde(_)) => None,
        Err(error) => return Err(AuthStatusRehydrateError::TokenStore(error)),
    };
    let lease_key = LeaseKey::from_credential_identity(credential_identity);
    let restored = match tokens.as_ref() {
        Some(tokens) => {
            restore_marked_token_lifecycle_for_identity(auth_lease, credential_identity, tokens)?
        }
        None => None,
    };
    if restored.is_some() {
        auth_lease
            .observe_credential_freshness(
                &lease_key,
                now.timestamp().max(0) as u64,
                crate::handles::AUTH_LEASE_TTL_REFRESH_WINDOW_SECS,
            )
            .map_err(AuthStatusRehydrateError::LifecycleRestore)?;
    } else {
        let snapshot = auth_lease.snapshot(&lease_key);
        if snapshot.credential_present
            && snapshot
                .phase
                .is_some_and(|phase| phase != AuthLeasePhase::Released)
        {
            auth_lease
                .release_lease_with_guard(&lease_key, guard)
                .map_err(AuthStatusRehydrateError::LifecycleRestore)?;
        }
    }
    Ok(tokens)
}

pub fn project_published_auth_status<'a>(
    now: DateTime<Utc>,
    stored: Option<&'a PersistedTokens>,
    snapshot: &AuthLeaseSnapshot,
) -> PublishedAuthStatus<'a> {
    let phase = AuthStatusPhase::from_lease_snapshot(now, snapshot);
    if phase.is_no_live_lease() {
        return PublishedAuthStatus {
            phase,
            expires_at: None,
            tokens: None,
        };
    }
    PublishedAuthStatus {
        phase,
        expires_at: lease_snapshot_expires_at_datetime(snapshot)
            .or_else(|| stored.and_then(|tokens| tokens.expires_at)),
        tokens: stored,
    }
}

pub fn oauth_status_projection_snapshot_from_newer_marker(
    snapshot: &AuthLeaseSnapshot,
    tokens: &PersistedTokens,
) -> Option<AuthLeaseSnapshot> {
    let _ = (snapshot, tokens);
    None
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    use crate::auth::PersistedAuthMode;
    use crate::handles::AuthLeasePhase;

    #[test]
    fn a_connector_client_secret_is_neither_a_lifecycle_nor_a_creatable_credential() {
        assert!(!persisted_auth_mode_uses_oauth_login_lifecycle(
            PersistedAuthMode::ConnectorClientSecret
        ));
        assert!(!persisted_auth_mode_is_directly_creatable(
            PersistedAuthMode::ConnectorClientSecret
        ));
        assert!(!persisted_auth_mode_uses_oauth_login_lifecycle(
            PersistedAuthMode::McpServiceSecret
        ));
        assert!(!persisted_auth_mode_is_directly_creatable(
            PersistedAuthMode::McpServiceSecret
        ));
        assert!(!persisted_auth_mode_uses_oauth_login_lifecycle(
            PersistedAuthMode::McpOauthClient
        ));
        assert!(!persisted_auth_mode_is_directly_creatable(
            PersistedAuthMode::McpOauthClient
        ));
        assert!(persisted_auth_mode_is_directly_creatable(
            PersistedAuthMode::ApiKey
        ));
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn busy() -> DslTransitionError {
        DslTransitionError::controller_readiness_refused(
            "NativeControllerCredentialRelease::Busy",
            crate::authorization::ControllerReadinessFailure::Busy,
            "custody busy",
        )
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[tokio::test(start_paused = true)]
    async fn busy_controller_custody_is_retried_until_it_publishes() {
        let mut attempts = 0;
        let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(2);
        retry_busy_controller_custody(deadline, || {
            attempts += 1;
            if attempts == 1 { Err(busy()) } else { Ok(()) }
        })
        .await
        .expect("second attempt publishes");
        assert_eq!(attempts, 2);
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[tokio::test(start_paused = true)]
    async fn only_typed_busy_controller_custody_is_retried() {
        use crate::authorization::ControllerReadinessFailure;
        for refusal in [
            DslTransitionError::controller_readiness_refused(
                "NativeControllerCredentialRelease::AuthorityUnavailable",
                ControllerReadinessFailure::AuthorityUnavailable,
                "unavailable",
            ),
            DslTransitionError::controller_readiness_refused(
                "NativeControllerCredentialRelease::UnsupportedScope",
                ControllerReadinessFailure::UnsupportedScope,
                "unsupported",
            ),
            DslTransitionError::no_matching("NativeControllerCredentialRelease::InUse", "in use"),
            // Busy text without the typed cause is not retry authority.
            DslTransitionError::no_matching("NativeControllerCredentialRelease::Busy", "busy"),
            DslTransitionError::guard_rejected("AuthLeaseHandle::acquire_lease", "guard"),
        ] {
            let mut attempts = 0;
            let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(2);
            let error = retry_busy_controller_custody(deadline, || -> Result<(), _> {
                attempts += 1;
                Err(refusal.clone())
            })
            .await
            .expect_err("refusal is returned");
            assert_eq!(error, BoundedLifecyclePublicationError::Refused(refusal));
            assert_eq!(attempts, 1);
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[tokio::test(start_paused = true)]
    async fn busy_past_the_deadline_keeps_the_last_busy_and_makes_no_late_attempt() {
        let started = tokio::time::Instant::now();
        let deadline = started + std::time::Duration::from_millis(500);
        let mut attempted_at = Vec::new();
        let error = retry_busy_controller_custody(deadline, || -> Result<(), _> {
            attempted_at.push(tokio::time::Instant::now());
            Err(busy())
        })
        .await
        .expect_err("busy past the deadline");
        assert_eq!(
            error,
            BoundedLifecyclePublicationError::DeadlineExceeded {
                last_busy: Some(busy())
            }
        );
        assert_eq!(tokio::time::Instant::now(), deadline, "waits are clipped");
        assert!(
            attempted_at.iter().all(|at| *at < deadline),
            "no late attempt"
        );
        assert!((2..=10).contains(&attempted_at.len()), "{attempted_at:?}");
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[tokio::test(start_paused = true)]
    async fn an_expired_deadline_starts_no_publication() {
        let deadline = tokio::time::Instant::now();
        let mut attempts = 0;
        let error = retry_busy_controller_custody(deadline, || -> Result<(), _> {
            attempts += 1;
            Ok(())
        })
        .await
        .expect_err("expired deadline");
        assert_eq!(
            error,
            BoundedLifecyclePublicationError::DeadlineExceeded { last_busy: None }
        );
        assert_eq!(attempts, 0);
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[tokio::test]
    async fn try_lifecycle_guard_shares_async_owner_and_releases_to_waiter() {
        let key = LeaseKey::new(
            crate::RealmId::parse("try-guard-test").unwrap(),
            crate::BindingId::parse("shared-async").unwrap(),
            None,
        );
        let held = acquire_auth_login_lifecycle_guard(&key).await;
        assert!(
            try_acquire_auth_login_lifecycle_guard(&key).is_none(),
            "a try path cannot create a second owner while async acquisition holds the lease"
        );
        drop(held);
        let held = try_acquire_auth_login_lifecycle_guard(&key).expect("released lease");
        assert_eq!(held.lease_key(), &key);
        let mut waiting = Box::pin(acquire_auth_login_lifecycle_guard(&key));
        let pending = std::future::poll_fn(|cx| {
            std::task::Poll::Ready(std::future::Future::poll(waiting.as_mut(), cx).is_pending())
        })
        .await;
        assert!(
            pending,
            "async acquisition must wait behind the same actual try-owned lease"
        );
        assert!(try_acquire_auth_login_lifecycle_guard(&key).is_none());
        drop(held);
        let acquired = tokio::time::timeout(std::time::Duration::from_secs(2), waiting)
            .await
            .expect("waiter completes after actual release");
        assert_eq!(acquired.lease_key(), &key);
        drop(acquired);
        assert!(
            try_acquire_auth_login_lifecycle_guard(&key).is_some(),
            "a failed attempt must leave no retained lease ownership"
        );
    }

    /// Unattended acquisition waits out ordinary contention, but answers at
    /// once, without the lease, while an operating-system credential call
    /// retains the held exclusion (including one that starts while it
    /// waits). The retention keeps the lease held after its guard is gone.
    #[cfg(not(target_arch = "wasm32"))]
    #[tokio::test]
    async fn unattended_acquisition_never_waits_behind_a_retained_exclusion() {
        let key = LeaseKey::new(
            crate::RealmId::parse("unattended-guard-test").unwrap(),
            crate::BindingId::parse("retained").unwrap(),
            None,
        );
        assert!(
            retain_auth_login_lifecycle_exclusion(&key).is_none(),
            "nothing to retain while nobody holds the lease"
        );
        let held = acquire_auth_login_lifecycle_guard(&key).await;
        let mut waiting = Box::pin(acquire_auth_login_lifecycle_guard_for_unattended(&key));
        let pending = std::future::poll_fn(|cx| {
            std::task::Poll::Ready(std::future::Future::poll(waiting.as_mut(), cx).is_pending())
        })
        .await;
        assert!(pending, "ordinary contention is waited out");
        let retention = retain_auth_login_lifecycle_exclusion(&key).expect("the lease is held");
        let answered = tokio::time::timeout(std::time::Duration::from_secs(2), waiting)
            .await
            .expect("the waiter answers at once when a call starts retaining the lease");
        assert!(
            answered.is_none(),
            "no guard while a call retains the lease"
        );
        drop(held);
        assert!(
            try_acquire_auth_login_lifecycle_guard(&key).is_none(),
            "the retention keeps the lease held after its guard is gone"
        );
        assert!(
            acquire_auth_login_lifecycle_guard_for_unattended(&key)
                .await
                .is_none(),
            "a later unattended caller answers at once too"
        );
        drop(retention);
        let acquired = tokio::time::timeout(
            std::time::Duration::from_secs(2),
            acquire_auth_login_lifecycle_guard_for_unattended(&key),
        )
        .await
        .expect("the lease is free once the call settles")
        .expect("an unattended caller acquires a free lease");
        assert_eq!(acquired.lease_key(), &key);
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn try_lifecycle_guard_is_available_without_runtime_and_keeps_identities_separate() {
        let realm = crate::RealmId::parse("try-guard-test").unwrap();
        let account = AuthCredentialIdentity::Account(crate::CredentialAccountRef {
            realm: realm.clone(),
            account: crate::CredentialAccountId::parse("same-text").unwrap(),
        });
        let account_key = LeaseKey::from_credential_identity(&account);
        let binding_key = LeaseKey::new(realm, crate::BindingId::parse("same-text").unwrap(), None);
        let account_guard = try_acquire_auth_login_lifecycle_guard(&account_key).expect("account");
        assert!(
            try_acquire_auth_login_lifecycle_guard(&LeaseKey::from_credential_identity(&account))
                .is_none()
        );
        let binding_guard =
            try_acquire_auth_login_lifecycle_guard(&binding_key).expect("distinct binding");
        assert_eq!(account_guard.lease_key(), &account_key);
        assert_eq!(binding_guard.lease_key(), &binding_key);
        drop(account_guard);
        assert!(try_acquire_auth_login_lifecycle_guard(&account_key).is_some());
        assert!(try_acquire_auth_login_lifecycle_guard(&binding_key).is_none());
    }

    fn oauth_tokens_with_metadata(metadata: serde_json::Value) -> PersistedTokens {
        PersistedTokens {
            auth_mode: PersistedAuthMode::ChatgptOauth,
            primary_secret: Some("access".into()),
            refresh_token: Some("refresh".into()),
            id_token: None,
            expires_at: None,
            last_refresh: None,
            scopes: Vec::new(),
            account_id: None,
            metadata,
        }
    }

    fn marker_test_key() -> TokenKey {
        TokenKey::parse("dev", "default_openai").unwrap()
    }

    #[test]
    fn direct_secret_modes_are_creatable_oauth_login_modes_are_not() {
        // Direct-secret persisted modes are creatable at the auth/profile/create
        // surfaces; OAuth-login-lifecycle modes are not.
        for mode in [PersistedAuthMode::ApiKey, PersistedAuthMode::StaticBearer] {
            assert!(
                persisted_auth_mode_is_directly_creatable(mode),
                "{mode:?} must be directly creatable"
            );
        }
        for mode in [
            PersistedAuthMode::ChatgptOauth,
            PersistedAuthMode::ExternalTokens,
            PersistedAuthMode::ClaudeAiOauth,
            PersistedAuthMode::OauthToApiKey,
            PersistedAuthMode::GoogleOauth,
            PersistedAuthMode::GithubCopilotOauth,
            PersistedAuthMode::McpOauth,
            PersistedAuthMode::ConnectorOauth,
        ] {
            assert!(
                !persisted_auth_mode_is_directly_creatable(mode),
                "{mode:?} (oauth-login lifecycle) must NOT be directly creatable"
            );
        }
    }

    #[test]
    fn lifecycle_marker_is_added_to_managed_store_tokens() {
        let key = marker_test_key();
        let api_key = PersistedTokens::api_key("sk-test");
        let marked_api_key = mark_tokens_lifecycle_published(&key, &api_key);
        assert!(tokens_lifecycle_published(&marked_api_key));

        let oauth = oauth_tokens_with_metadata(serde_json::Value::Null);
        let marked = mark_tokens_lifecycle_published(&key, &oauth);
        assert!(tokens_lifecycle_published(&marked));
        assert!(!tokens_lifecycle_published(&oauth));
    }

    #[test]
    fn lifecycle_marker_preserves_existing_object_metadata() {
        let key = marker_test_key();
        let oauth = oauth_tokens_with_metadata(serde_json::json!({
            "provider": "openai",
        }));

        let marked = mark_tokens_lifecycle_published(&key, &oauth);

        assert!(tokens_lifecycle_published(&marked));
        assert_eq!(marked.metadata["provider"], "openai");
    }

    #[test]
    fn unmarked_orphan_tokens_are_dead_data_for_lifecycle_restore() {
        // Vault property: a persisted token WITHOUT the durable lifecycle
        // marker (the on-disk shape an interrupted save-then-acquire commit
        // used to leave behind) carries no proof-of-acquisition. Every
        // restore/rehydration entry point must treat it as dead data.
        let key = marker_test_key();
        let orphan = oauth_tokens_with_metadata(serde_json::Value::Null);

        assert!(!tokens_lifecycle_published(&orphan));
        assert!(tokens_lifecycle_publication(&orphan).is_none());
        assert!(
            durable_marker::restore_publication_from_metadata(&orphan.metadata, &key).is_none()
        );

        // Arbitrary non-marker metadata is equally dead.
        let decorated = oauth_tokens_with_metadata(serde_json::json!({
            "provider": "openai",
            "source": "legacy-import",
        }));
        assert!(!tokens_lifecycle_published(&decorated));
        assert!(
            durable_marker::restore_publication_from_metadata(&decorated.metadata, &key).is_none()
        );
    }

    #[test]
    fn lifecycle_marker_restore_is_bound_to_token_identity() {
        let key = marker_test_key();
        let wrong_key = TokenKey::parse("dev", "other_openai").unwrap();
        let oauth = oauth_tokens_with_metadata(serde_json::Value::Null);
        let marked = mark_tokens_lifecycle_published(&key, &oauth);

        assert!(
            durable_marker::restore_publication_from_metadata(&marked.metadata, &key).is_some()
        );
        assert!(
            durable_marker::restore_publication_from_metadata(&marked.metadata, &wrong_key)
                .is_none()
        );
    }

    #[test]
    fn account_lifecycle_marker_round_trips_without_route_binding() {
        let key = TokenKey::from_credential_identity(&AuthCredentialIdentity::Account(
            crate::CredentialAccountRef {
                realm: crate::RealmId::global(),
                account: crate::CredentialAccountId::parse("github_copilot").unwrap(),
            },
        ));
        let marked = mark_tokens_lifecycle_published(
            &key,
            &oauth_tokens_with_metadata(serde_json::Value::Null),
        );
        assert_eq!(
            marked.metadata["meerkat_auth_lifecycle"]["credential_kind"],
            "account"
        );
        assert_eq!(
            marked.metadata["meerkat_auth_lifecycle"]["account"],
            "github_copilot"
        );
        assert!(
            durable_marker::restore_publication_from_metadata(&marked.metadata, &key).is_some()
        );
        assert!(
            durable_marker::restore_publication_from_metadata(
                &marked.metadata,
                &TokenKey::parse("global", "copilot_openai").unwrap(),
            )
            .is_none()
        );
    }

    #[test]
    fn version_four_binding_marker_remains_readable() {
        let key = marker_test_key();
        let tokens = oauth_tokens_with_metadata(serde_json::json!({
            "meerkat_auth_lifecycle": {
                "published": true,
                "version": 4,
                "authority": "auth_machine",
                "protocol": "auth_lease_lifecycle_publication",
                "realm": "dev",
                "binding": "default_openai",
                "profile": null,
                "phase": "valid",
                "generation": 7,
                "expires_at": u64::MAX,
                "credential_published_at_millis": 1
            }
        }));
        assert!(
            durable_marker::restore_publication_from_metadata(&tokens.metadata, &key).is_some()
        );
    }

    #[test]
    fn lifecycle_marker_relation_is_bound_to_token_identity() {
        let key = marker_test_key();
        let wrong_key = TokenKey::parse("dev", "other_openai").unwrap();
        let oauth = oauth_tokens_with_metadata(serde_json::Value::Null);
        let marked = mark_tokens_lifecycle_published(&key, &oauth);
        let snapshot = AuthLeaseSnapshot {
            phase: Some(AuthLeasePhase::Valid),
            expires_at: Some(u64::MAX),
            credential_present: true,
            generation: 1,
            credential_published_at_millis: Some(1),
            adopted_marker_generation: None,
            released_publication_at_millis: None,
        };

        assert!(durable_marker::marker_payload_valid_for_tokens(
            &marked, &key
        ));
        assert!(!durable_marker::marker_payload_valid_for_tokens(
            &marked, &wrong_key
        ));
        assert_eq!(
            durable_marker::marker_relation_for_tokens_and_snapshot(&marked, &snapshot, &key),
            durable_marker::AuthLeaseDurableMarkerRelation::Matches
        );
        assert_eq!(
            durable_marker::marker_relation_for_tokens_and_snapshot(&marked, &snapshot, &wrong_key),
            durable_marker::AuthLeaseDurableMarkerRelation::Invalid
        );
    }

    #[test]
    fn lifecycle_marker_rejects_wrong_schema_version() {
        let oauth = oauth_tokens_with_metadata(serde_json::json!({
            "meerkat_auth_lifecycle": {
                "published": true,
                "version": 2,
                "authority": "auth_machine",
                "protocol": "auth_lease_lifecycle_publication",
                "phase": "valid",
                "generation": 1,
                "expires_at": u64::MAX,
                "credential_published_at_millis": 1,
            }
        }));

        assert!(!tokens_lifecycle_published(&oauth));
        assert!(tokens_lifecycle_publication(&oauth).is_none());
    }

    #[test]
    fn published_status_projects_lease_phase_without_token_material() {
        let now = Utc::now();
        let snapshot = AuthLeaseSnapshot {
            phase: Some(AuthLeasePhase::Valid),
            expires_at: Some((now + chrono::Duration::hours(1)).timestamp() as u64),
            credential_present: true,
            generation: 1,
            credential_published_at_millis: None,
            adopted_marker_generation: None,
            released_publication_at_millis: None,
        };

        let status = project_published_auth_status(now, None, &snapshot);

        assert_eq!(status.phase, AuthStatusPhase::Valid);
        assert!(status.expires_at.is_some());
        assert!(status.tokens.is_none());
    }
}
