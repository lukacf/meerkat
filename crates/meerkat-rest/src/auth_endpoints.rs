//! REST endpoints for `/auth/*` + `/realms*`.
//!
//! Read-side endpoints resolve against the active `Config.realm` map.
//! Write-side endpoints (login start / complete, profile delete,
//! logout) use the shared `AppState.token_store` so persisted
//! credentials are visible to the AgentFactory's `resolve_binding`
//! path.
//!
//! OAuth state, PKCE verifier, and device-code correlation is owned
//! server-side by the runtime-scoped OAuth flow authority; complete consumes
//! terminal flow state through that authority.

use std::sync::Arc;

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::IntoResponse;

use meerkat_contracts::{
    WireAuthProfile, WireAuthProfileCleared, WireAuthProfileCreated, WireAuthProfileDetail,
    WireAuthProfilesList, WireAuthStatusDetail, WireBackendProfile, WireBindingIdentity,
    WireDeviceStart, WireLoginReady, WireLoginReadyTarget, WireLoginStart, WireLoginStartTarget,
    WireLoginTarget, WireMcpLoginReady, WireMcpLoginStart, WireMcpLoginTarget, WireOAuthProvider,
    WireProviderBinding, WireProviderLoginReady, WireProviderLoginStart, WireRealmConnectionSet,
    WireRealmList, WireRealmSummary,
};
use meerkat_core::connection::{
    BindingId, ConnectionTargetError, ProfileId, RealmId, WriteOwnerError,
};
use meerkat_core::handles::LeaseKey;
use meerkat_core::{
    AuthBindingRef, CredentialSourceSpec, Provider, RealmConnectionSet, ResolvedConnectionTarget,
};
use meerkat_providers::NormalizedAuthMethod;
use meerkat_providers::auth_oauth::{OAuthError, PkcePair, exchange_authorization_code_with_state};
use meerkat_providers::auth_store::{
    CredentialMutationError, CredentialMutationOutcome, PersistedAuthMode, PersistedTokens,
    ProviderAuthPersistence, RefreshCoordinator, TokenKey, TokenStore, TokenStoreAccess,
    credential_source_uses_persisted_store, persisted_auth_mode_is_oauth_login,
};
use meerkat_providers::oauth_flow::{
    OAuthDevicePollLease, OAuthFlowError, OAuthProviderIdentity, oauth_provider_resolution,
    validate_oauth_login_binding,
};

use crate::AppState;

async fn load_config(state: &AppState) -> Result<meerkat_core::Config, (StatusCode, String)> {
    // Auth resolution reads the COMPOSED chain config (workspace head ⊕
    // home-rooted `global`) so a binding inherited from an ancestor realm is
    // visible to reads. The strict-owner WRITE gate (resolve_write_owner) then
    // rejects persists that would target an inherited binding. Composition is
    // read-only; `config get/set` stay on the RAW head store (`config_runtime`).
    // The HEAD realm's config comes from the surface's own config_runtime
    // (authoritative — may be in-memory in tests); the source supplies only the
    // ancestor docs (the `global` tail). Composing purely from the filesystem
    // source would drop a head config held in memory.
    let head = state
        .config_runtime
        .get()
        .await
        .map(|snap| snap.config)
        .map_err(|e| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("Failed to load config: {e}"),
            )
        })?;
    meerkat_core::EffectiveConfigReader::new(std::sync::Arc::clone(&state.realm_config_source))
        .effective_config_over_head(&state.realm, head)
        .await
        .map_err(|e| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("Failed to load config: {e}"),
            )
        })
}

async fn resolve_realm(
    state: &AppState,
    realm_id: &RealmId,
) -> Result<RealmConnectionSet, (StatusCode, String)> {
    let config = load_config(state).await?;
    let section = config
        .realm
        .get(realm_id.as_str())
        .ok_or_else(|| (StatusCode::NOT_FOUND, format!("Unknown realm: {realm_id}")))?;
    RealmConnectionSet::from_config(realm_id.as_str(), section).map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("Realm config invalid: {e}"),
        )
    })
}

async fn resolve_binding_identity(
    state: &AppState,
    realm_id: &RealmId,
    binding_id: &BindingId,
    profile_id: Option<&ProfileId>,
) -> Result<
    (
        AuthBindingRef,
        meerkat_core::ProviderBinding,
        meerkat_core::AuthProfile,
    ),
    (StatusCode, String),
> {
    let realm = resolve_realm(state, realm_id).await?;
    let auth_binding = AuthBindingRef {
        realm: realm_id.clone(),
        binding: binding_id.clone(),
        profile: profile_id.cloned(),
        origin: meerkat_core::BindingOrigin::Configured,
    };
    match realm.lookup_auth_binding(&auth_binding) {
        Ok((binding, _, auth_profile)) => Ok((auth_binding, binding.clone(), auth_profile.clone())),
        Err(e) => {
            // Strict-owner write (decision 5) is owned by ONE core seam; this
            // surface only maps the typed verdict to an HTTP status.
            let config = load_config(state).await?;
            match meerkat_core::connection::resolve_write_owner(&config, realm_id, binding_id) {
                Err(inherited @ WriteOwnerError::Inherited { .. }) => {
                    Err((StatusCode::CONFLICT, inherited.to_string()))
                }

                _ => Err((
                    StatusCode::NOT_FOUND,
                    format!("Unknown auth identity {realm_id}:{binding_id}: {e}"),
                )),
            }
        }
    }
}

async fn resolve_binding_identity_for_read(
    state: &AppState,
    realm_id: &RealmId,
    binding_id: &BindingId,
    profile_id: Option<&ProfileId>,
) -> Result<
    (
        AuthBindingRef,
        meerkat_core::ProviderBinding,
        meerkat_core::AuthProfile,
    ),
    (StatusCode, String),
> {
    let config = load_config(state).await?;
    let requested = AuthBindingRef {
        realm: realm_id.clone(),
        binding: binding_id.clone(),
        profile: profile_id.cloned(),
        origin: meerkat_core::BindingOrigin::Configured,
    };
    let target = meerkat_core::resolve_explicit_auth_binding_target(&config, &requested)
        .map_err(|error| (target_error_status(&error), error.to_string()))?;
    Ok((target.auth_binding, target.binding, target.auth_profile))
}

fn target_error_status(error: &ConnectionTargetError) -> StatusCode {
    match error {
        ConnectionTargetError::UnknownRealm(_)
        | ConnectionTargetError::MissingDefaultBinding { .. }
        | ConnectionTargetError::BindingInvalid { .. } => StatusCode::NOT_FOUND,
        ConnectionTargetError::RealmConfigInvalid { .. } => StatusCode::INTERNAL_SERVER_ERROR,
        ConnectionTargetError::MissingRealm
        | ConnectionTargetError::InvalidRealmId { .. }
        | ConnectionTargetError::InvalidBindingId { .. }
        | ConnectionTargetError::ProviderMismatch { .. }
        | ConnectionTargetError::AmbiguousCredentialAccountBindings { .. }
        | ConnectionTargetError::NoCredentialAccountRoute { .. }
        | ConnectionTargetError::RealmChain(_) => StatusCode::BAD_REQUEST,
    }
}

/// Status of a strict-owner credential write refusal (decision 5). A write to
/// a binding the addressed realm only inherits conflicts with the realm
/// configuration: it must target the owning realm, which the error names
/// (409). A binding no realm on the chain defines is not found, and a chain
/// that cannot be resolved is a bad request, as for the same verdicts from
/// target resolution.
fn write_owner_error_status(error: &WriteOwnerError) -> StatusCode {
    match error {
        WriteOwnerError::Inherited { .. } => StatusCode::CONFLICT,
        WriteOwnerError::Unknown { .. } => StatusCode::NOT_FOUND,
        WriteOwnerError::Chain(_) => StatusCode::BAD_REQUEST,
    }
}

fn host_auth_service(state: &AppState) -> meerkat::HostAuthService {
    // MCP logins, status and logout address this host realm's own slot.
    meerkat::HostAuthService::new(
        state.provider_auth_persistence.clone(),
        state.runtime_adapter.provider_auth_runtime_authority(),
    )
    .with_mcp_realm(state.realm.clone())
    .with_connector_client_auth_profiles(state.connector_client_auth_profiles.iter().cloned())
    .with_realm_connector_clients(Arc::clone(&state.realm_config_source), state.realm.clone())
}

/// Resolve a requested MCP target against this host's configured MCP servers:
/// the realm's own (from its composed config) and the `mcp.toml` scopes the
/// host trusts. A client-supplied name or URL is never an authority, and
/// neither is an `mcp.toml` a confined process can write.
async fn configured_mcp_target(
    state: &AppState,
    mcp: &meerkat_contracts::WireMcpAuthTarget,
) -> Result<meerkat::McpServerIdentity, axum::response::Response> {
    let realm_config = crate::effective_config_for_state(state)
        .await
        .map_err(|error| crate::ApiError::Configuration(error.to_string()).into_response())?;
    meerkat::resolve_configured_mcp_target_in_realm_trusting(
        mcp,
        &realm_config.tools.mcp_servers,
        state.context_root.as_deref(),
        state.user_config_root.as_deref(),
        &|path| state.host_confinement.untrusted_source(path),
    )
    .await
    .map_err(host_auth_error_response)
}

/// The response for a failed credential commit (a profile's secret).
fn credential_commit_error_response(error: CredentialMutationError) -> axum::response::Response {
    host_auth_error_response(meerkat::HostAuthError::CredentialMutation(error))
}

fn host_auth_error_response(error: meerkat::HostAuthError) -> axum::response::Response {
    let status = match &error {
        meerkat::HostAuthError::Target(error) => target_error_status(error),
        meerkat::HostAuthError::WriteOwner(error) => write_owner_error_status(error),
        meerkat::HostAuthError::OAuthTarget(_)
        | meerkat::HostAuthError::BrowserFlowUnsupported(_)
        | meerkat::HostAuthError::DeviceFlowUnsupported(_) => StatusCode::BAD_REQUEST,
        meerkat::HostAuthError::OAuthFlow(
            OAuthFlowError::Missing
            | OAuthFlowError::BrowserIdentityMismatch
            | OAuthFlowError::Connector(_)
            | OAuthFlowError::ProviderMismatch { .. }
            | OAuthFlowError::RedirectUriMismatch
            | OAuthFlowError::TargetMismatch { .. }
            | OAuthFlowError::DevicePollInProgress
            | OAuthFlowError::DeviceCodeAlreadyAdmitted
            | OAuthFlowError::DeviceExpiryOutOfRange,
        ) => StatusCode::BAD_REQUEST,
        meerkat::HostAuthError::OAuthExchange(_) => StatusCode::BAD_GATEWAY,
        meerkat::HostAuthError::OAuthFlow(
            OAuthFlowError::RegistryProjectionMissing { .. }
            | OAuthFlowError::StateGenerationFailed
            | OAuthFlowError::LifecycleRejected { .. }
            | OAuthFlowError::PersistenceFailed { .. },
        )
        | meerkat::HostAuthError::CredentialMutation(_)
        | meerkat::HostAuthError::TokenStore(_)
        | meerkat::HostAuthError::Factory(_)
        | meerkat::HostAuthError::PersistenceUnavailable
        | meerkat::HostAuthError::Lifecycle(_)
        | meerkat::HostAuthError::StatusRehydrate(_) => StatusCode::INTERNAL_SERVER_ERROR,
        meerkat::HostAuthError::McpOAuth(mcp) if mcp.is_refusal() => StatusCode::BAD_REQUEST,
        meerkat::HostAuthError::McpOAuth(_) => StatusCode::INTERNAL_SERVER_ERROR,
        meerkat::HostAuthError::McpTarget(refusal) if refusal.is_refusal() => {
            StatusCode::BAD_REQUEST
        }
        meerkat::HostAuthError::McpTarget(_) => StatusCode::INTERNAL_SERVER_ERROR,
        meerkat::HostAuthError::Connector(connector) if connector.is_refusal() => {
            StatusCode::BAD_REQUEST
        }
        meerkat::HostAuthError::Connector(_) => StatusCode::INTERNAL_SERVER_ERROR,
        meerkat::HostAuthError::ConnectorTarget(_) => StatusCode::BAD_REQUEST,
    };
    let reason = error.reason();
    if error.withholds_detail() {
        // Protected diagnostics only: the public text is fixed.
        tracing::warn!(
            target: "meerkat::auth",
            error = %error,
            reason = ?reason,
            "auth failure; detail withheld from the public text"
        );
    }
    (
        status,
        Json(meerkat_contracts::WireAuthErrorBody {
            error: error.public_message(),
            reason,
            detail: error.detail(),
        }),
    )
        .into_response()
}

fn require_managed_store_source(
    binding_id: &BindingId,
    auth_profile: &meerkat_core::AuthProfile,
) -> Result<(), (StatusCode, String)> {
    if matches!(&auth_profile.source, CredentialSourceSpec::ManagedStore) {
        return Ok(());
    }
    Err((
        StatusCode::BAD_REQUEST,
        format!(
            "binding {binding_id} resolves auth profile '{}' with source '{}'; \
             POST /auth/profiles can only persist credentials for source.kind = 'managed_store'",
            auth_profile.id,
            source_kind_label(&auth_profile.source),
        ),
    ))
}

fn source_kind_label(source: &CredentialSourceSpec) -> &'static str {
    match source {
        CredentialSourceSpec::InlineSecret { .. } => "inline_secret",
        CredentialSourceSpec::ManagedStore => "managed_store",
        CredentialSourceSpec::Env { .. } => "env",
        CredentialSourceSpec::ExternalResolver { .. } => "external_resolver",
        CredentialSourceSpec::PlatformDefault => "platform_default",
        CredentialSourceSpec::Command { .. } => "command",
        CredentialSourceSpec::FileDescriptor { .. } => "file_descriptor",
    }
}

#[cfg(test)]
fn oauth_device_state_error(err: OAuthFlowError) -> (StatusCode, String) {
    match err {
        OAuthFlowError::Missing => (
            StatusCode::BAD_REQUEST,
            "oauth device code is missing or expired".to_string(),
        ),
        OAuthFlowError::RegistryProjectionMissing { .. } => (
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("oauth device registry projection failed: {err}"),
        ),
        other => (
            StatusCode::BAD_REQUEST,
            format!("oauth device state verification failed: {other}"),
        ),
    }
}

#[cfg(test)]
fn oauth_terminal_device_consume_error(err: OAuthFlowError) -> (StatusCode, String) {
    match err {
        OAuthFlowError::LifecycleRejected { .. } => (
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("oauth device terminal consume failed: {err}"),
        ),
        other => oauth_device_state_error(other),
    }
}

#[cfg(test)]
fn release_uncredentialed_terminal_oauth_lifecycle(
    auth_lease: &meerkat_core::handles::GeneratedAuthLeaseHandle,
    auth_binding: &AuthBindingRef,
) {
    release_uncredentialed_terminal_oauth_lifecycle_for_identity(
        auth_lease,
        &meerkat_core::AuthCredentialIdentity::from_auth_binding(auth_binding),
    );
}

#[cfg(test)]
fn release_uncredentialed_terminal_oauth_lifecycle_for_identity(
    auth_lease: &meerkat_core::handles::GeneratedAuthLeaseHandle,
    credential_identity: &meerkat_core::AuthCredentialIdentity,
) {
    let lease_key = meerkat_core::handles::LeaseKey::from_credential_identity(credential_identity);
    if !auth_lease.snapshot(&lease_key).credential_present {
        let _ = auth_lease.release_credential_lifecycle(&lease_key);
    }
}

#[cfg(test)]
fn consume_terminal_device_flow_for_identity(
    auth_lease: &meerkat_core::handles::GeneratedAuthLeaseHandle,
    credential_identity: &meerkat_core::AuthCredentialIdentity,
    poll_lease: OAuthDevicePollLease,
) -> Result<(), (StatusCode, String)> {
    poll_lease.consume().map(|_| ()).map_err(|err| {
        release_uncredentialed_terminal_oauth_lifecycle_for_identity(
            auth_lease,
            credential_identity,
        );
        oauth_terminal_device_consume_error(err)
    })
}

#[cfg(test)]
fn consume_terminal_device_flow(
    auth_lease: &meerkat_core::handles::GeneratedAuthLeaseHandle,
    auth_binding: &AuthBindingRef,
    poll_lease: OAuthDevicePollLease,
) -> Result<(), (StatusCode, String)> {
    poll_lease.consume().map(|_| ()).map_err(|err| {
        release_uncredentialed_terminal_oauth_lifecycle(auth_lease, auth_binding);
        oauth_terminal_device_consume_error(err)
    })
}

#[cfg(test)]
fn finish_device_flow_poll(poll_lease: OAuthDevicePollLease) -> Result<(), (StatusCode, String)> {
    poll_lease.finish().map_err(oauth_device_state_error)
}

#[cfg(test)]
fn verify_terminal_device_flow(
    poll_lease: &OAuthDevicePollLease,
) -> Result<(), (StatusCode, String)> {
    poll_lease
        .verify()
        .map(|_| ())
        .map_err(oauth_device_state_error)
}

#[cfg(test)]
struct PreparedTokenCommitSnapshot {
    key: TokenKey,
    lease_key: meerkat_core::handles::LeaseKey,
    previous: Option<PersistedTokens>,
}

#[cfg(test)]
struct TokenCommitSnapshot {
    key: TokenKey,
    lease_key: meerkat_core::handles::LeaseKey,
    previous: Option<PersistedTokens>,
    previous_lifecycle: meerkat_core::handles::AuthLeaseSnapshot,
    previous_lifecycle_restore: meerkat_core::handles::AuthLeaseRestoreSnapshot,
    lifecycle_transition: meerkat_core::handles::AuthLeaseTransition,
}

#[cfg(test)]
async fn prepare_token_commit_unlocked(
    token_store: &dyn TokenStore,
    auth_lease: &meerkat_core::handles::GeneratedAuthLeaseHandle,
    auth_binding: &AuthBindingRef,
    guard: &meerkat_core::AuthLoginLifecycleGuard,
) -> Result<PreparedTokenCommitSnapshot, (StatusCode, String)> {
    let key = TokenKey::from_auth_binding(auth_binding);
    let previous = meerkat_core::rehydrate_durable_predecessor_for_mutation(
        token_store,
        auth_lease,
        auth_binding,
        chrono::Utc::now(),
        guard,
    )
    .await
    .map_err(|error| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("durable credential predecessor rehydrate failed: {error}"),
        )
    })?;
    Ok(PreparedTokenCommitSnapshot {
        key,
        lease_key: meerkat_core::handles::LeaseKey::from_auth_binding(auth_binding),
        previous,
    })
}

/// Acquire-first token commit (the MCP OAuth shape, `meerkat-auth-core`
/// `publish_login_tokens_via_lease`): the AuthMachine lease acquisition is
/// recorded FIRST (an in-memory DSL transition, no durable I/O), the durable
/// lifecycle marker is stamped from that transition, and only then does the
/// single durable `TokenStore::save` run. No unmarked token bytes ever reach
/// the store — on a crash the durable record either carries the
/// proof-of-acquisition marker or does not exist.
#[cfg(test)]
async fn save_tokens_and_publish_lifecycle_commit_unlocked(
    token_store: &dyn TokenStore,
    auth_lease: &meerkat_core::handles::GeneratedAuthLeaseHandle,
    auth_binding: &AuthBindingRef,
    tokens: &PersistedTokens,
    guard: &meerkat_core::AuthLoginLifecycleGuard,
) -> Result<TokenCommitSnapshot, (StatusCode, String)> {
    let key = TokenKey::from_auth_binding(auth_binding);
    let lease_key = meerkat_core::handles::LeaseKey::from_auth_binding(auth_binding);
    let previous = meerkat_core::rehydrate_durable_predecessor_for_mutation(
        token_store,
        auth_lease,
        auth_binding,
        chrono::Utc::now(),
        guard,
    )
    .await
    .map_err(|error| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("durable credential predecessor rehydrate failed: {error}"),
        )
    })?;
    let previous_lifecycle_restore = auth_lease.capture_auth_lifecycle_restore_snapshot(&lease_key);
    let previous_lifecycle = previous_lifecycle_restore.snapshot().clone();
    // Acquire FIRST. A rejected acquisition mutates nothing — no token bytes
    // were persisted and the lease is unchanged — so the error propagates
    // without compensation.
    let transition =
        meerkat_core::publish_token_lifecycle_acquired(auth_lease, auth_binding, tokens).map_err(
            |e| {
                (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    format!("AuthMachine lifecycle acquire failed: {e}"),
                )
            },
        )?;
    let commit = TokenCommitSnapshot {
        key,
        lease_key,
        previous,
        previous_lifecycle,
        previous_lifecycle_restore,
        lifecycle_transition: transition,
    };
    save_marked_token_commit_unlocked(token_store, auth_lease, &commit, tokens, "").await?;
    Ok(commit)
}

/// Stamp the durable lifecycle marker from the already-acquired AuthMachine
/// transition and perform the single durable token write. If the marker
/// handoff or the durable save fails, the freshly acquired lease is rolled
/// back via [`rollback_token_commit`] (release + previous credential/lifecycle
/// restore) so no half-state survives: durable truth keeps the previous
/// credential and the lease projection matches it.
#[cfg(test)]
async fn save_marked_token_commit_unlocked(
    token_store: &dyn TokenStore,
    auth_lease: &meerkat_core::handles::GeneratedAuthLeaseHandle,
    commit: &TokenCommitSnapshot,
    tokens: &PersistedTokens,
    failure_context: &str,
) -> Result<(), (StatusCode, String)> {
    let committed_tokens = match meerkat_core::mark_tokens_lifecycle_published_for_transition(
        &commit.key,
        tokens,
        &commit.lifecycle_transition,
    ) {
        Ok(committed_tokens) => committed_tokens,
        Err(e) => {
            let message = match rollback_token_commit(token_store, auth_lease, commit).await {
                Ok(()) => format!(
                    "AuthMachine lifecycle marker handoff failed{failure_context}: {e}; acquired lease rolled back"
                ),
                Err(rollback_error) => format!(
                    "AuthMachine lifecycle marker handoff failed{failure_context}: {e}; acquired lease rollback failed: {rollback_error}"
                ),
            };
            return Err((StatusCode::INTERNAL_SERVER_ERROR, message));
        }
    };
    if let Err(e) = token_store
        .save_for(
            &meerkat_core::AdmissionGuard::none(),
            &commit.key,
            &committed_tokens,
            TokenStoreAccess::Interactive,
        )
        .await
    {
        let message = match rollback_token_commit(token_store, auth_lease, commit).await {
            Ok(()) => {
                format!("TokenStore save failed{failure_context}: {e}; acquired lease rolled back")
            }
            Err(rollback_error) => {
                format!(
                    "TokenStore save failed{failure_context}: {e}; acquired lease rollback failed: {rollback_error}"
                )
            }
        };
        return Err((StatusCode::INTERNAL_SERVER_ERROR, message));
    }
    Ok(())
}

#[cfg(test)]
async fn save_tokens_and_publish_lifecycle(
    persistence: ProviderAuthPersistence,
    auth_lease: meerkat_core::handles::GeneratedAuthLeaseHandle,
    auth_binding: AuthBindingRef,
    tokens: PersistedTokens,
) -> Result<(), (StatusCode, String)> {
    let key = TokenKey::from_auth_binding(&auth_binding);
    let token_store = persistence.token_store();
    let refresh_coordinator = persistence.refresh_coordinator();
    let mutation_store = Arc::clone(&token_store);
    let outcome = refresh_coordinator
        .with_exclusive_mutation(
            key,
            Box::new(move |_fence| {
                Box::pin(async move {
                    let lease_key =
                        meerkat_core::handles::LeaseKey::from_auth_binding(&auth_binding);
                    let _guard = meerkat_core::acquire_auth_login_lifecycle_guard(&lease_key).await;
                    let commit = save_tokens_and_publish_lifecycle_commit_unlocked(
                        mutation_store.as_ref(),
                        &auth_lease,
                        &auth_binding,
                        &tokens,
                        &_guard,
                    )
                    .await
                    .map_err(|(_, message)| CredentialMutationError::Operation(message))?;
                    let committed = meerkat_core::mark_tokens_lifecycle_published_for_transition(
                        &commit.key,
                        &tokens,
                        &commit.lifecycle_transition,
                    )
                    .map_err(|error| CredentialMutationError::AuthLifecycle(error.to_string()))?;
                    Ok(CredentialMutationOutcome::Persisted(committed))
                })
            }),
        )
        .await
        .map_err(|error| (StatusCode::INTERNAL_SERVER_ERROR, error.to_string()))?;
    match outcome {
        CredentialMutationOutcome::Persisted(_) => Ok(()),
        CredentialMutationOutcome::Cleared => Err((
            StatusCode::INTERNAL_SERVER_ERROR,
            "credential save transaction returned cleared outcome".to_string(),
        )),
    }
}

/// Release the lease acquired by an acquire-first token commit and restore the
/// previous credential + lifecycle. With acquire-first ordering the durable
/// store still holds the previous bytes when this runs (the failed step is the
/// marker handoff or the single marked save), so the durable writes here
/// re-assert the previous record and re-stamp its marker from the restored
/// transition so the durable marker stays aligned with the restored lease
/// generation. The lease release always runs first: even if the durable
/// restore fails, no freshly acquired lease survives a failed commit.
#[cfg(test)]
async fn rollback_token_commit(
    token_store: &dyn TokenStore,
    auth_lease: &meerkat_core::handles::GeneratedAuthLeaseHandle,
    commit: &TokenCommitSnapshot,
) -> Result<(), String> {
    match &commit.previous {
        Some(previous) => match commit.previous_lifecycle.phase {
            Some(phase) if phase != meerkat_core::handles::AuthLeasePhase::Released => {
                auth_lease
                    .release_credential_lifecycle(&commit.lease_key)
                    .map_err(|e| format!("AuthMachine lifecycle rollback release failed: {e}"))?;
                token_store
                    .save_for(
                        &meerkat_core::AdmissionGuard::none(),
                        &commit.key,
                        previous,
                        TokenStoreAccess::Interactive,
                    )
                    .await
                    .map_err(|e| format!("TokenStore rollback save failed: {e}"))?;
                let restored_transition = meerkat_core::restore_token_lifecycle_snapshot(
                    auth_lease,
                    &commit.previous_lifecycle_restore,
                )
                .map_err(|e| format!("AuthMachine lifecycle rollback failed: {e}"))?;
                if let Some(restored_transition) = restored_transition {
                    let restored_previous =
                        meerkat_core::mark_tokens_lifecycle_published_for_transition(
                            &commit.key,
                            previous,
                            &restored_transition,
                        )
                        .map_err(|e| format!("AuthMachine rollback marker handoff failed: {e}"))?;
                    token_store
                        .save_for(
                            &meerkat_core::AdmissionGuard::none(),
                            &commit.key,
                            &restored_previous,
                            TokenStoreAccess::Interactive,
                        )
                        .await
                        .map_err(|e| format!("TokenStore rollback marker save failed: {e}"))?;
                }
            }
            _ => {
                auth_lease
                    .release_credential_lifecycle(&commit.lease_key)
                    .map_err(|e| format!("AuthMachine lifecycle rollback release failed: {e}"))?;
                token_store
                    .save_for(
                        &meerkat_core::AdmissionGuard::none(),
                        &commit.key,
                        previous,
                        TokenStoreAccess::Interactive,
                    )
                    .await
                    .map_err(|e| format!("TokenStore rollback save failed: {e}"))?;
            }
        },
        None => {
            auth_lease
                .release_credential_lifecycle(&commit.lease_key)
                .map_err(|e| format!("AuthMachine lifecycle rollback release failed: {e}"))?;
            token_store
                .clear_for(
                    &meerkat_core::AdmissionGuard::none(),
                    &commit.key,
                    TokenStoreAccess::Interactive,
                )
                .await
                .map_err(|e| format!("TokenStore rollback clear failed: {e}"))?;
        }
    }
    Ok(())
}

#[cfg(test)]
async fn save_prepared_tokens_after_terminal_consume_unlocked(
    token_store: &dyn TokenStore,
    auth_lease: &meerkat_core::handles::GeneratedAuthLeaseHandle,
    auth_binding: &AuthBindingRef,
    tokens: &PersistedTokens,
    prepared: PreparedTokenCommitSnapshot,
) -> Result<(), (StatusCode, String)> {
    let previous_lifecycle_restore =
        auth_lease.capture_auth_lifecycle_restore_snapshot(&prepared.lease_key);
    let previous_lifecycle = previous_lifecycle_restore.snapshot().clone();
    let transition =
        meerkat_core::publish_token_lifecycle_acquired(auth_lease, auth_binding, tokens).map_err(
            |e| {
                (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    format!("AuthMachine lifecycle acquire failed after OAuth consume: {e}"),
                )
            },
        )?;
    let commit = TokenCommitSnapshot {
        key: prepared.key,
        lease_key: prepared.lease_key,
        previous: prepared.previous,
        previous_lifecycle,
        previous_lifecycle_restore,
        lifecycle_transition: transition,
    };
    save_marked_token_commit_unlocked(
        token_store,
        auth_lease,
        &commit,
        tokens,
        " after OAuth consume",
    )
    .await
}

#[cfg(test)]
async fn save_tokens_and_consume_device_flow_unlocked(
    token_store: &dyn TokenStore,
    auth_lease: &meerkat_core::handles::GeneratedAuthLeaseHandle,
    auth_binding: &AuthBindingRef,
    tokens: &PersistedTokens,
    poll_lease: OAuthDevicePollLease,
    guard: &meerkat_core::AuthLoginLifecycleGuard,
) -> Result<(), (StatusCode, String)> {
    if !poll_lease.terminal_flow_state_is_authmachine_owned() {
        return Err((
            StatusCode::INTERNAL_SERVER_ERROR,
            "consume_oauth_device_flow requires an AuthMachine-owned OAuth device poll lease"
                .to_string(),
        ));
    }
    verify_terminal_device_flow(&poll_lease)?;
    let prepared =
        prepare_token_commit_unlocked(token_store, auth_lease, auth_binding, guard).await?;
    consume_terminal_device_flow(auth_lease, auth_binding, poll_lease)?;
    save_prepared_tokens_after_terminal_consume_unlocked(
        token_store,
        auth_lease,
        auth_binding,
        tokens,
        prepared,
    )
    .await?;
    Ok(())
}

#[cfg(test)]
async fn save_tokens_and_consume_device_flow(
    persistence: ProviderAuthPersistence,
    auth_lease: meerkat_core::handles::GeneratedAuthLeaseHandle,
    auth_binding: AuthBindingRef,
    tokens: PersistedTokens,
    poll_lease: OAuthDevicePollLease,
) -> Result<(), (StatusCode, String)> {
    let key = TokenKey::from_auth_binding(&auth_binding);
    let token_store = persistence.token_store();
    let refresh_coordinator = persistence.refresh_coordinator();
    let load_key = key.clone();
    let outcome = refresh_coordinator
        .with_exclusive_mutation(
            key,
            Box::new(move |_fence| {
                Box::pin(async move {
                    let lease_key =
                        meerkat_core::handles::LeaseKey::from_auth_binding(&auth_binding);
                    let _guard = meerkat_core::acquire_auth_login_lifecycle_guard(&lease_key).await;
                    save_tokens_and_consume_device_flow_unlocked(
                        token_store.as_ref(),
                        &auth_lease,
                        &auth_binding,
                        &tokens,
                        poll_lease,
                        &_guard,
                    )
                    .await
                    .map_err(|(_, message)| CredentialMutationError::Operation(message))?;
                    let committed = token_store
                        .load_for(&load_key, TokenStoreAccess::Interactive)
                        .await
                        .map_err(CredentialMutationError::from_token_store)?
                        .ok_or_else(|| {
                            CredentialMutationError::TokenStore(
                                "successful device login left no persisted credential".to_string(),
                            )
                        })?;
                    Ok(CredentialMutationOutcome::Persisted(committed))
                })
            }),
        )
        .await
        .map_err(|error| (StatusCode::INTERNAL_SERVER_ERROR, error.to_string()))?;
    match outcome {
        CredentialMutationOutcome::Persisted(_) => Ok(()),
        CredentialMutationOutcome::Cleared => Err((
            StatusCode::INTERNAL_SERVER_ERROR,
            "device-login transaction returned cleared outcome".to_string(),
        )),
    }
}

#[cfg(test)]
struct BrowserFlowConsume<'a> {
    authority: &'a dyn meerkat_providers::oauth_flow::OAuthFlowAuthority,
    state: &'a str,
    provider: meerkat_providers::oauth_flow::OAuthProviderIdentity,
    redirect_uri: &'a str,
}

#[cfg(test)]
struct OwnedBrowserFlowConsume {
    authority: Arc<dyn meerkat_providers::oauth_flow::OAuthFlowAuthority>,
    state: String,
    provider: meerkat_providers::oauth_flow::OAuthProviderIdentity,
    redirect_uri: String,
}

#[cfg(test)]
async fn save_tokens_and_consume_browser_flow_unlocked(
    token_store: &dyn TokenStore,
    auth_lease: &meerkat_core::handles::GeneratedAuthLeaseHandle,
    auth_binding: &AuthBindingRef,
    tokens: &PersistedTokens,
    flow: BrowserFlowConsume<'_>,
    guard: &meerkat_core::AuthLoginLifecycleGuard,
) -> Result<(), (StatusCode, String)> {
    if !flow.authority.terminal_flow_state_is_authmachine_owned() {
        return Err((
            StatusCode::INTERNAL_SERVER_ERROR,
            "consume_oauth_browser_flow requires an AuthMachine-owned OAuth flow authority"
                .to_string(),
        ));
    }
    let prepared =
        prepare_token_commit_unlocked(token_store, auth_lease, auth_binding, guard).await?;
    flow.authority
        .consume(
            flow.state,
            &meerkat_core::AuthCredentialIdentity::from_auth_binding(auth_binding),
            meerkat_providers::oauth_flow::OAuthBrowserFlowCompletion::from(flow.provider),
            flow.redirect_uri,
        )
        .map_err(|err| {
            release_uncredentialed_terminal_oauth_lifecycle(auth_lease, auth_binding);
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("oauth state terminal consume failed: {err}"),
            )
        })?;
    save_prepared_tokens_after_terminal_consume_unlocked(
        token_store,
        auth_lease,
        auth_binding,
        tokens,
        prepared,
    )
    .await?;
    Ok(())
}

#[cfg(test)]
async fn save_tokens_and_consume_browser_flow(
    persistence: ProviderAuthPersistence,
    auth_lease: meerkat_core::handles::GeneratedAuthLeaseHandle,
    auth_binding: AuthBindingRef,
    tokens: PersistedTokens,
    flow: OwnedBrowserFlowConsume,
) -> Result<(), (StatusCode, String)> {
    let key = TokenKey::from_auth_binding(&auth_binding);
    let token_store = persistence.token_store();
    let refresh_coordinator = persistence.refresh_coordinator();
    let load_key = key.clone();
    let outcome = refresh_coordinator
        .with_exclusive_mutation(
            key,
            Box::new(move |_fence| {
                Box::pin(async move {
                    let lease_key =
                        meerkat_core::handles::LeaseKey::from_auth_binding(&auth_binding);
                    let _guard = meerkat_core::acquire_auth_login_lifecycle_guard(&lease_key).await;
                    save_tokens_and_consume_browser_flow_unlocked(
                        token_store.as_ref(),
                        &auth_lease,
                        &auth_binding,
                        &tokens,
                        BrowserFlowConsume {
                            authority: flow.authority.as_ref(),
                            state: &flow.state,
                            provider: flow.provider,
                            redirect_uri: &flow.redirect_uri,
                        },
                        &_guard,
                    )
                    .await
                    .map_err(|(_, message)| CredentialMutationError::Operation(message))?;
                    let committed = token_store
                        .load_for(&load_key, TokenStoreAccess::Interactive)
                        .await
                        .map_err(CredentialMutationError::from_token_store)?
                        .ok_or_else(|| {
                            CredentialMutationError::TokenStore(
                                "successful browser login left no persisted credential".to_string(),
                            )
                        })?;
                    Ok(CredentialMutationOutcome::Persisted(committed))
                })
            }),
        )
        .await
        .map_err(|error| (StatusCode::INTERNAL_SERVER_ERROR, error.to_string()))?;
    match outcome {
        CredentialMutationOutcome::Persisted(_) => Ok(()),
        CredentialMutationOutcome::Cleared => Err((
            StatusCode::INTERNAL_SERVER_ERROR,
            "browser-login transaction returned cleared outcome".to_string(),
        )),
    }
}

#[cfg(test)]
async fn clear_tokens_and_publish_lifecycle(
    persistence: ProviderAuthPersistence,
    auth_lease: meerkat_core::handles::GeneratedAuthLeaseHandle,
    auth_binding: AuthBindingRef,
) -> Result<(), (StatusCode, String)> {
    meerkat_core::clear_tokens_and_publish_lifecycle_released_coordinated(
        persistence,
        auth_lease,
        auth_binding,
    )
    .await
    .map_err(|error| (StatusCode::INTERNAL_SERVER_ERROR, error.to_string()))
}

// --- Realm endpoints -------------------------------------------------

pub async fn list_realms(State(state): State<AppState>) -> impl IntoResponse {
    match load_config(&state).await {
        Ok(config) => {
            let realms: Vec<WireRealmSummary> = config
                .realm
                .iter()
                .map(|(realm_id, section)| WireRealmSummary {
                    realm_id: realm_id.clone(),
                    default_binding: section.default_binding.clone(),
                    backend_count: section.backend.len(),
                    auth_profile_count: section.auth.len(),
                    binding_count: section.binding.len(),
                })
                .collect();
            (StatusCode::OK, Json(WireRealmList { realms })).into_response()
        }
        Err((status, msg)) => (status, Json(serde_json::json!({ "error": msg }))).into_response(),
    }
}

pub async fn get_realm(
    State(state): State<AppState>,
    Path(realm_id): Path<RealmId>,
) -> impl IntoResponse {
    match resolve_realm(&state, &realm_id).await {
        Ok(realm) => {
            let wire = WireRealmConnectionSet::from(&realm);
            (StatusCode::OK, Json(wire)).into_response()
        }
        Err((status, msg)) => (status, Json(serde_json::json!({ "error": msg }))).into_response(),
    }
}

// --- Auth profile endpoints ------------------------------------------

#[derive(serde::Deserialize)]
pub struct RealmQuery {
    pub realm_id: RealmId,
    #[serde(default)]
    pub profile_id: Option<ProfileId>,
}

pub async fn list_auth_profiles(
    State(state): State<AppState>,
    Query(query): Query<RealmQuery>,
) -> impl IntoResponse {
    match resolve_realm(&state, &query.realm_id).await {
        Ok(realm) => {
            let profiles: Vec<WireAuthProfile> = realm
                .auth_profiles
                .values()
                .map(WireAuthProfile::from)
                .collect();
            let backends: Vec<WireBackendProfile> = realm
                .backends
                .values()
                .map(WireBackendProfile::from)
                .collect();
            let bindings: Vec<WireProviderBinding> = realm
                .bindings
                .values()
                .map(WireProviderBinding::from)
                .collect();
            (
                StatusCode::OK,
                Json(WireAuthProfilesList {
                    realm_id: realm.realm_id.to_string(),
                    auth_profiles: profiles,
                    backend_profiles: backends,
                    bindings,
                }),
            )
                .into_response()
        }
        Err((status, msg)) => (status, Json(serde_json::json!({ "error": msg }))).into_response(),
    }
}

/// K20: canonical wire contract for `POST /auth/profiles`.
pub use meerkat_contracts::wire::RestAuthProfileCreateRequest as CreateAuthProfileBody;

/// Create an auth credential entry by writing the secret into the
/// TokenStore under the binding-scoped `AuthBindingRef`. The resolved
/// auth profile must declare `source.kind = "managed_store"`; otherwise
/// the provider runtime would read a different credential source.
pub async fn create_auth_profile(
    State(state): State<AppState>,
    Json(body): Json<CreateAuthProfileBody>,
) -> impl IntoResponse {
    let (auth_binding, binding, auth_profile) = match resolve_binding_identity(
        &state,
        &body.realm_id,
        &body.binding_id,
        body.profile_id.as_ref(),
    )
    .await
    {
        Ok(v) => v,
        Err((status, msg)) => {
            return (status, Json(serde_json::json!({ "error": msg }))).into_response();
        }
    };
    // Compare typed providers (parse the request string once at the boundary),
    // not text round-tripped through `as_str()`. The sibling `complete_login`
    // already compares typed `Provider` values.
    if meerkat_core::Provider::parse_strict(&body.provider) != Some(auth_profile.provider) {
        return (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({
                "error": format!(
                    "binding {} resolves provider '{}' not '{}'",
                    body.binding_id,
                    auth_profile.provider.as_str(),
                    body.provider,
                ),
            })),
        )
            .into_response();
    }
    if body.auth_method != auth_profile.auth_method {
        return (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({
                "error": format!(
                    "binding {} resolves auth_method '{}' not '{}'",
                    body.binding_id,
                    auth_profile.auth_method,
                    body.auth_method,
                ),
            })),
        )
            .into_response();
    }
    if let Err((status, msg)) = require_managed_store_source(&body.binding_id, &auth_profile) {
        return (status, Json(serde_json::json!({ "error": msg }))).into_response();
    }
    // The persisted-mode mapping + "direct-secret only at create surfaces"
    // predicate are owned by the typed enum (canonical table + createability),
    // not a hand-maintained literal allowlist. OAuth-login-lifecycle modes and
    // authorizer-backed methods (no persisted secret) are rejected here.
    let auth_mode = match NormalizedAuthMethod::from_auth_profile(&auth_profile)
        .and_then(NormalizedAuthMethod::persisted_auth_mode)
    {
        Some(mode) if meerkat_core::persisted_auth_mode_is_directly_creatable(mode) => mode,
        _ => {
            return (
                StatusCode::BAD_REQUEST,
                Json(serde_json::json!({
                    "error": format!(
                        "auth_method '{}' cannot be created via the REST endpoint. \
                         OAuth methods use /auth/login/start + /auth/login/complete; \
                         managed_store and external_resolver are configured via TOML.",
                        auth_profile.auth_method,
                    ),
                })),
            )
                .into_response();
        }
    };
    let tokens = PersistedTokens {
        auth_mode,
        primary_secret: Some(body.secret),
        refresh_token: None,
        id_token: None,
        expires_at: None,
        last_refresh: Some(chrono::Utc::now()),
        scopes: Vec::new(),
        account_id: None,
        metadata: serde_json::Value::Null,
    };
    if let Err(error) = meerkat_providers::browser_login::save_tokens_and_publish_lifecycle(
        state.provider_auth_persistence.clone(),
        state.auth_lease.clone(),
        binding.credential_identity(&auth_binding),
        tokens.clone(),
    )
    .await
    {
        return credential_commit_error_response(error);
    }
    tracing::info!(
        target: "meerkat::auth::audit",
        binding_key = ?auth_binding,
        action = "create_profile",
        provider = %auth_profile.provider.as_str(),
        auth_method = %auth_profile.auth_method,
        "binding-scoped auth credentials stored via REST"
    );
    (
        StatusCode::CREATED,
        Json(WireAuthProfileCreated {
            identity: WireBindingIdentity::from(&auth_binding),
            profile_id: auth_profile.id.clone(),
            provider: auth_profile.provider.as_str().to_string(),
            auth_method: auth_profile.auth_method.clone(),
            stored: true,
        }),
    )
        .into_response()
}

pub async fn get_auth_profile(
    State(state): State<AppState>,
    Path(binding_id): Path<BindingId>,
    Query(query): Query<RealmQuery>,
) -> impl IntoResponse {
    match resolve_binding_identity(
        &state,
        &query.realm_id,
        &binding_id,
        query.profile_id.as_ref(),
    )
    .await
    {
        Ok((auth_binding, binding, auth_profile)) => (
            StatusCode::OK,
            Json(WireAuthProfileDetail {
                auth_binding: auth_binding.into(),
                binding_id: binding.id.clone(),
                profile_id: auth_profile.id.clone(),
                auth_profile: WireAuthProfile::from(&auth_profile),
            }),
        )
            .into_response(),
        Err((status, msg)) => (status, Json(serde_json::json!({ "error": msg }))).into_response(),
    }
}

pub async fn delete_auth_profile(
    State(state): State<AppState>,
    Path(binding_id): Path<BindingId>,
    Query(query): Query<RealmQuery>,
) -> impl IntoResponse {
    let (auth_binding, binding, auth_profile) = match resolve_binding_identity(
        &state,
        &query.realm_id,
        &binding_id,
        query.profile_id.as_ref(),
    )
    .await
    {
        Ok(v) => v,
        Err((status, msg)) => {
            return (status, Json(serde_json::json!({ "error": msg }))).into_response();
        }
    };
    if let Err(error) =
        meerkat_core::clear_tokens_and_publish_lifecycle_released_coordinated_for_identity(
            state.provider_auth_persistence.clone(),
            state.auth_lease.clone(),
            binding.credential_identity(&auth_binding),
        )
        .await
    {
        return (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({ "error": error.to_string() })),
        )
            .into_response();
    }
    tracing::info!(
        target: "meerkat::auth::audit",
        binding_key = ?auth_binding,
        action = "delete_profile",
        "binding-scoped auth credentials deleted via REST"
    );
    (
        StatusCode::NO_CONTENT,
        Json(WireAuthProfileCleared {
            identity: WireBindingIdentity::from(&auth_binding),
            profile_id: auth_profile.id.clone(),
            cleared: true,
        }),
    )
        .into_response()
}

/// K20: canonical wire contract for `POST /auth/bindings/{binding_id}/test`.
pub use meerkat_contracts::wire::RestAuthBindingTestRequest as TestBindingBody;

pub async fn test_auth_binding(
    State(state): State<AppState>,
    Path(binding_id): Path<BindingId>,
    Json(body): Json<TestBindingBody>,
) -> impl IntoResponse {
    match resolve_realm(&state, &body.realm_id).await {
        Ok(realm) => {
            // A credential command a confined process could change is
            // refused here as in the host's sessions.
            let env = meerkat_providers::ResolverEnvironment::with_process_env()
                .with_provider_auth_persistence(state.provider_auth_persistence.clone())
                .with_auth_lease_handle(state.auth_lease.clone());
            let env = match state.host_confinement.launch_guard() {
                Some(guard) => env.with_host_launch_guard(guard),
                None => env,
            };
            let auth_binding = AuthBindingRef {
                realm: body.realm_id.clone(),
                binding: binding_id.clone(),
                profile: body.profile_id.clone(),
                origin: meerkat_core::BindingOrigin::Configured,
            };
            match state
                .provider_registry
                .resolve(&realm, &auth_binding, &env)
                .await
            {
                Ok(conn) => {
                    // Validation surface: a successful resolution is sufficient
                    // proof the binding is usable. Do NOT publish/acquire the
                    // lease here — `test` is read-only and must not advance
                    // AuthMachine lease freshness. Lease acquisition is owned by
                    // the real credential write paths (login/save), not by a
                    // dry-run validation probe.
                    let (auth_binding, binding, auth_profile) = match resolve_binding_identity(
                        &state,
                        &body.realm_id,
                        &binding_id,
                        body.profile_id.as_ref(),
                    )
                    .await
                    {
                        Ok(v) => v,
                        Err((status, msg)) => {
                            return (status, Json(serde_json::json!({ "error": msg })))
                                .into_response();
                        }
                    };
                    (
                        StatusCode::OK,
                        Json(serde_json::json!({
                            "state": "valid",
                            "auth_binding": &auth_binding,
                            "binding_id": &binding.id,
                            "profile_id": &auth_profile.id,
                            "provider": conn.provider.as_str(),
                            "backend_profile_id": &conn.backend_profile.id,
                            "has_credential": conn.resolved_secret().is_some()
                                || conn.resolved_authorizer().is_some(),
                        })),
                    )
                        .into_response()
                }
                Err(e) => (
                    StatusCode::UNPROCESSABLE_ENTITY,
                    Json(serde_json::json!({
                        "state": "error",
                        "error": format!("Binding resolution failed: {e}"),
                    })),
                )
                    .into_response(),
            }
        }
        Err((status, msg)) => (status, Json(serde_json::json!({ "error": msg }))).into_response(),
    }
}

// --- OAuth login flow -----------------------------------------------
//
// The server owns the state -> PKCE verifier correlation. The client receives
// only the authorize URL and state, then posts the provider code with that state.

/// Parse the wire identity triple into the typed owners at handler ingress
/// (fail-closed; the wire params are the shared contracts shapes).
fn parse_auth_identity_triple(
    realm_id: &str,
    binding_id: &str,
    profile_id: Option<&str>,
) -> Result<(RealmId, BindingId, Option<ProfileId>), String> {
    let realm_id = RealmId::parse(realm_id).map_err(|e| format!("invalid realm_id: {e}"))?;
    let binding_id =
        BindingId::parse(binding_id).map_err(|e| format!("invalid binding_id: {e}"))?;
    let profile_id = profile_id
        .map(|p| ProfileId::parse(p).map_err(|e| format!("invalid profile_id: {e}")))
        .transpose()?;
    Ok((realm_id, binding_id, profile_id))
}

/// K20: canonical wire contract for `POST /auth/login/start` (shared with
/// the RPC `auth/login/start` method).
pub use meerkat_contracts::wire::LoginStartParams as LoginStartBody;

fn bad_request(message: impl std::fmt::Display) -> axum::response::Response {
    (
        StatusCode::BAD_REQUEST,
        Json(serde_json::json!({ "error": message.to_string() })),
    )
        .into_response()
}

pub async fn start_login(
    State(state): State<AppState>,
    Json(body): Json<LoginStartBody>,
) -> impl IntoResponse {
    let provider_target = match body.target {
        WireLoginTarget::Provider(target) => target,
        WireLoginTarget::Mcp(WireMcpLoginTarget { mcp }) => {
            let target = match configured_mcp_target(&state, &mcp).await {
                Ok(target) => target,
                Err(response) => return response,
            };
            return match host_auth_service(&state)
                .mcp_login_start(&target, &body.redirect_uri, None)
                .await
            {
                Ok(started) => (
                    StatusCode::OK,
                    Json(WireLoginStart {
                        authorize_url: started.authorize_url,
                        state: started.state,
                        redirect_uri: started.redirect_uri,
                        // REST serves loopback logins only.
                        host_attempt_handle: None,
                        target: WireLoginStartTarget::Mcp(WireMcpLoginStart {
                            mcp,
                            disposition: meerkat::mcp_login_disposition_to_wire(
                                started.disposition,
                            ),
                            attempt_ref: None,
                        }),
                    }),
                )
                    .into_response(),
                Err(error) => host_auth_error_response(error),
            };
        }
        WireLoginTarget::Connector(meerkat_contracts::WireConnectorLoginTarget { connector }) => {
            let started = match meerkat::connector_target_from_wire(&connector) {
                Ok(target) => {
                    host_auth_service(&state)
                        .connector_login_start(&target, &body.redirect_uri)
                        .await
                }
                Err(error) => Err(error),
            };
            return match started {
                Ok(started) => (
                    StatusCode::OK,
                    Json(WireLoginStart {
                        authorize_url: started.authorize_url,
                        state: started.state,
                        redirect_uri: started.redirect_uri,
                        host_attempt_handle: None,
                        target: WireLoginStartTarget::Connector(
                            meerkat_contracts::WireConnectorSlotTarget {
                                connector: connector.slot,
                            },
                        ),
                    }),
                )
                    .into_response(),
                Err(error) => host_auth_error_response(error),
            };
        }
    };
    let (realm_id, binding_id, profile_id) = match parse_auth_identity_triple(
        &provider_target.realm_id,
        &provider_target.binding_id,
        provider_target.profile_id.as_deref(),
    ) {
        Ok(v) => v,
        Err(e) => return bad_request(e),
    };
    let target = meerkat::HostAuthTarget {
        provider: provider_target.provider.identity(),
        realm_id,
        binding_id,
        profile_id,
    };
    let config = match load_config(&state).await {
        Ok(config) => config,
        Err((status, message)) => {
            return (status, Json(serde_json::json!({ "error": message }))).into_response();
        }
    };
    match host_auth_service(&state)
        .login_start(&config, &target, body.redirect_uri)
        .await
    {
        Ok(started) => (
            StatusCode::OK,
            Json(WireLoginStart {
                authorize_url: started.authorize_url,
                state: started.state,
                redirect_uri: started.redirect_uri,
                host_attempt_handle: None,
                target: WireLoginStartTarget::Provider(WireProviderLoginStart {
                    provider: provider_target.provider,
                }),
            }),
        )
            .into_response(),
        Err(error) => host_auth_error_response(error),
    }
}

/// K20: canonical wire contract for `POST /auth/login/complete`.
pub use meerkat_contracts::wire::LoginCompleteParams as LoginCompleteBody;

pub async fn complete_login(
    State(state): State<AppState>,
    Json(body): Json<LoginCompleteBody>,
) -> impl IntoResponse {
    // REST serves loopback logins only: a registered-callback completion
    // field is refused, never ignored.
    if body.host_attempt_handle.is_some() || body.iss.is_some() {
        return (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({
                "error": "host_attempt_handle and iss are accepted only over RPC auth/login/complete"
            })),
        )
            .into_response();
    }
    let provider_target = match body.target {
        WireLoginTarget::Provider(target) => target,
        WireLoginTarget::Mcp(WireMcpLoginTarget { mcp }) => {
            let target = match configured_mcp_target(&state, &mcp).await {
                Ok(target) => target,
                Err(response) => return response,
            };
            return match host_auth_service(&state)
                .mcp_login_complete(
                    &target,
                    meerkat::McpOAuthCallback {
                        redirect_uri: body.redirect_uri,
                        state: body.state,
                        code: body.code,
                    },
                )
                .await
            {
                Ok(completed) => {
                    tracing::info!(
                        target: "meerkat::auth::audit",
                        mcp_server = %mcp.server_name,
                        action = "login_mcp_oauth_complete",
                        has_refresh_token = %completed.has_refresh_token,
                        account_verification = ?completed.account_verification,
                        "MCP OAuth login completed via REST"
                    );
                    // Wake the exact operation awaiting this target in this
                    // server's sessions; it retries at its next boundary.
                    #[cfg(feature = "mcp")]
                    crate::mcp_credential_landed(&state, &completed.target).await;
                    (
                        StatusCode::OK,
                        Json(WireLoginReady {
                            state: None,
                            target: WireLoginReadyTarget::Mcp(WireMcpLoginReady {
                                mcp,
                                account_id: completed.account_id,
                                account_verification: meerkat::mcp_account_verification_to_wire(
                                    Some(completed.account_verification),
                                ),
                            }),
                            expires_at: completed.expires_at.map(|expires| expires.to_rfc3339()),
                            has_refresh_token: completed.has_refresh_token,
                            scopes: completed.scopes,
                        }),
                    )
                        .into_response()
                }
                Err(error) => host_auth_error_response(error),
            };
        }
        WireLoginTarget::Connector(meerkat_contracts::WireConnectorLoginTarget { connector }) => {
            let completed = match meerkat::connector_target_from_wire(&connector) {
                Ok(target) => {
                    host_auth_service(&state)
                        .connector_login_complete(
                            &target,
                            meerkat::ConnectorOAuthCallback {
                                redirect_uri: body.redirect_uri,
                                state: body.state,
                                code: body.code,
                                host_attempt_handle: None,
                            },
                        )
                        .await
                }
                Err(error) => Err(error),
            };
            return match completed {
                Ok(completed) => {
                    tracing::info!(
                        target: "meerkat::auth::audit",
                        connector_realm = %connector.slot.realm_id,
                        connector_slot = %connector.slot.slot_id,
                        action = "login_connector_oauth_complete",
                        has_refresh_token = %completed.has_refresh_token,
                        "connector OAuth login completed via REST"
                    );
                    (
                        StatusCode::OK,
                        Json(meerkat::connector_ready_to_wire(&completed)),
                    )
                        .into_response()
                }
                Err(error) => host_auth_error_response(error),
            };
        }
    };
    let (realm_id, binding_id, profile_id) = match parse_auth_identity_triple(
        &provider_target.realm_id,
        &provider_target.binding_id,
        provider_target.profile_id.as_deref(),
    ) {
        Ok(v) => v,
        Err(e) => return bad_request(e),
    };
    let target = meerkat::HostAuthTarget {
        provider: provider_target.provider.identity(),
        realm_id,
        binding_id,
        profile_id,
    };
    let config = match load_config(&state).await {
        Ok(config) => config,
        Err((status, message)) => {
            return (status, Json(serde_json::json!({ "error": message }))).into_response();
        }
    };
    match host_auth_service(&state)
        .login_complete(&config, &target, body.redirect_uri, body.state, &body.code)
        .await
    {
        Ok(completed) => {
            tracing::info!(
                target: "meerkat::auth::audit",
                binding_key = ?completed.auth_binding,
                action = "login_oauth_complete",
                provider = %provider_target.provider,
                has_refresh_token = %completed.has_refresh_token,
                "OAuth login completed via REST"
            );
            (
                StatusCode::OK,
                Json(WireLoginReady {
                    state: None,
                    target: WireLoginReadyTarget::Provider(WireProviderLoginReady {
                        identity: WireBindingIdentity::from(&completed.auth_binding),
                        profile_id: completed.profile_id,
                        provider: provider_target.provider,
                    }),
                    expires_at: completed.expires_at.map(|expires| expires.to_rfc3339()),
                    has_refresh_token: completed.has_refresh_token,
                    scopes: completed.scopes,
                }),
            )
                .into_response()
        }
        Err(error) => host_auth_error_response(error),
    }
}

/// Canonical wire contract for `POST /auth/login/cancel` (shared with the
/// RPC `auth/login/cancel` method).
pub use meerkat_contracts::wire::LoginCancelParams as LoginCancelBody;

/// Retire the pending attempt admitted under `state` for a configured MCP
/// server or a connector slot, or the MCP attempt named by its non-secret
/// `attempt_ref`. Local only; an unknown state or reference is refused.
pub async fn cancel_login(
    State(state): State<AppState>,
    Json(body): Json<LoginCancelBody>,
) -> impl IntoResponse {
    use meerkat_contracts::WireLoginCancelledTarget;
    let cancelled = match body {
        LoginCancelBody::Mcp(body) => {
            let target = match configured_mcp_target(&state, &body.mcp).await {
                Ok(target) => target,
                Err(response) => return response,
            };
            host_auth_service(&state)
                .mcp_login_cancel_by_state(&target, &body.state)
                .map(|()| WireLoginCancelledTarget::Mcp(WireMcpLoginTarget { mcp: body.mcp }))
        }
        LoginCancelBody::McpAttempt(body) => {
            let target = match meerkat::resolve_configured_mcp_target_in_realm_trusting(
                &body.mcp,
                &[],
                state.context_root.as_deref(),
                state.user_config_root.as_deref(),
                &|path| state.host_confinement.untrusted_source(path),
            )
            .await
            {
                Ok(target) => target,
                Err(error) => return host_auth_error_response(error),
            };
            host_auth_service(&state)
                .mcp_login_cancel_by_attempt_ref(&target, &body.attempt_ref)
                .map(|()| WireLoginCancelledTarget::Mcp(WireMcpLoginTarget { mcp: body.mcp }))
        }
        LoginCancelBody::Connector(body) => meerkat::connector_slot_from_wire(&body.connector)
            .and_then(|slot| host_auth_service(&state).connector_login_cancel(&slot, &body.state))
            .map(|()| {
                WireLoginCancelledTarget::Connector(meerkat_contracts::WireConnectorSlotTarget {
                    connector: body.connector,
                })
            }),
    };
    match cancelled {
        Ok(target) => (
            StatusCode::OK,
            Json(meerkat_contracts::WireLoginCancelled {
                target,
                cancelled: true,
            }),
        )
            .into_response(),
        Err(error) => host_auth_error_response(error),
    }
}

/// K20: canonical wire contract for `POST /auth/login/device/start`.
pub use meerkat_contracts::wire::DeviceStartParams as DeviceStartBody;

pub async fn start_device_login(
    State(state): State<AppState>,
    Json(body): Json<DeviceStartBody>,
) -> impl IntoResponse {
    let (realm_id, binding_id, profile_id) = match parse_auth_identity_triple(
        &body.realm_id,
        &body.binding_id,
        body.profile_id.as_deref(),
    ) {
        Ok(v) => v,
        Err(e) => {
            return (
                StatusCode::BAD_REQUEST,
                Json(serde_json::json!({ "error": e })),
            )
                .into_response();
        }
    };
    let target = meerkat::HostAuthTarget {
        provider: body.provider.identity(),
        realm_id,
        binding_id,
        profile_id,
    };
    let config = match load_config(&state).await {
        Ok(config) => config,
        Err((status, message)) => {
            return (status, Json(serde_json::json!({ "error": message }))).into_response();
        }
    };
    match host_auth_service(&state)
        .device_start(&config, &target)
        .await
    {
        Ok(device) => (
            StatusCode::OK,
            Json(WireDeviceStart {
                device_code: device.device_code,
                user_code: device.user_code,
                verification_uri: device.verification_uri,
                verification_uri_complete: device.verification_uri_complete,
                expires_in: device.expires_in,
                interval: device.interval,
                provider: body.provider,
            }),
        )
            .into_response(),
        Err(error) => host_auth_error_response(error),
    }
}

/// K20: canonical wire contract for `POST /auth/login/device/complete`.
pub use meerkat_contracts::wire::DeviceCompleteParams as DeviceCompleteBody;

/// Device-code flow completion leg. Single-poll semantics — the caller
/// runs the outer retry loop using the `interval` returned from
/// `POST /auth/login/device/start`. Returns:
///   * `{ "state": "pending" }`     (202)
///   * `{ "state": "slow_down" }`   (429)
///   * `{ "state": "access_denied" }` / `{ "state": "expired" }` (400)
///   * `{ "state": "ready", realm_id, binding_id, ... }` (200, tokens
///     persisted to TokenStore under the resolved `AuthBindingRef`).
pub async fn complete_device_login(
    State(state): State<AppState>,
    Json(body): Json<DeviceCompleteBody>,
) -> impl IntoResponse {
    let (realm_id, binding_id, profile_id) = match parse_auth_identity_triple(
        &body.realm_id,
        &body.binding_id,
        body.profile_id.as_deref(),
    ) {
        Ok(v) => v,
        Err(e) => {
            return (
                StatusCode::BAD_REQUEST,
                Json(serde_json::json!({ "error": e })),
            )
                .into_response();
        }
    };
    let target = meerkat::HostAuthTarget {
        provider: body.provider.identity(),
        realm_id,
        binding_id,
        profile_id,
    };
    let config = match load_config(&state).await {
        Ok(config) => config,
        Err((status, message)) => {
            return (status, Json(serde_json::json!({ "error": message }))).into_response();
        }
    };
    match host_auth_service(&state)
        .device_poll(&config, &target, &body.device_code)
        .await
    {
        Ok(meerkat::HostAuthDevicePoll::Pending) => (
            StatusCode::ACCEPTED,
            Json(serde_json::json!({ "state": "pending" })),
        )
            .into_response(),
        Ok(meerkat::HostAuthDevicePoll::SlowDown) => (
            StatusCode::TOO_MANY_REQUESTS,
            Json(serde_json::json!({ "state": "slow_down" })),
        )
            .into_response(),
        Ok(meerkat::HostAuthDevicePoll::AccessDenied) => (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "state": "access_denied" })),
        )
            .into_response(),
        Ok(meerkat::HostAuthDevicePoll::Expired) => (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "state": "expired" })),
        )
            .into_response(),
        Ok(meerkat::HostAuthDevicePoll::Ready(completed)) => {
            tracing::info!(
                target: "meerkat::auth::audit",
                binding_key = ?completed.auth_binding,
                action = "login_device_complete",
                provider = %body.provider,
                has_refresh_token = %completed.has_refresh_token,
                "OAuth device-flow login completed via REST"
            );
            (
                StatusCode::OK,
                Json(WireLoginReady {
                    state: Some("ready".to_string()),
                    target: WireLoginReadyTarget::Provider(WireProviderLoginReady {
                        identity: WireBindingIdentity::from(&completed.auth_binding),
                        profile_id: completed.profile_id,
                        provider: body.provider,
                    }),
                    expires_at: completed.expires_at.map(|expires| expires.to_rfc3339()),
                    has_refresh_token: completed.has_refresh_token,
                    scopes: completed.scopes,
                }),
            )
                .into_response()
        }
        Err(error) => host_auth_error_response(error),
    }
}

pub async fn get_auth_status(
    State(state): State<AppState>,
    Path(binding_id): Path<BindingId>,
    Query(query): Query<RealmQuery>,
) -> impl IntoResponse {
    let (auth_binding, binding, auth_profile) = match resolve_binding_identity_for_read(
        &state,
        &query.realm_id,
        &binding_id,
        query.profile_id.as_ref(),
    )
    .await
    {
        Ok(v) => v,
        Err((status, msg)) => {
            return (status, Json(serde_json::json!({ "error": msg }))).into_response();
        }
    };
    let credential_identity = binding.credential_identity(&auth_binding);
    let lease_key = LeaseKey::from_credential_identity(&credential_identity);
    let now = chrono::Utc::now();
    if let Err(err) = state.auth_lease.observe_credential_freshness(
        &lease_key,
        now.timestamp().max(0) as u64,
        meerkat_core::handles::AUTH_LEASE_TTL_REFRESH_WINDOW_SECS,
    ) {
        return (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({
                "error": format!("AuthMachine freshness observation failed: {err}")
            })),
        )
            .into_response();
    }
    let mut snapshot = state.auth_lease.snapshot(&lease_key);
    let expected_mode = NormalizedAuthMethod::from_auth_profile(&auth_profile)
        .and_then(NormalizedAuthMethod::persisted_auth_mode);
    let source_uses_store = credential_source_uses_persisted_store(&auth_profile.source);
    let oauth_mode = expected_mode
        .map(persisted_auth_mode_is_oauth_login)
        .unwrap_or(false);
    let phase = meerkat_core::AuthStatusPhase::from_lease_snapshot(now, &snapshot);
    let mut stored = None;
    let mut credential_observation = None;
    if source_uses_store {
        // Status never waits behind credential work and never starts an
        // operating-system credential read. A store fault is a real error,
        // not absent credentials, and an unanswered read is reported as such.
        let read = if phase.is_no_live_lease() {
            match expected_mode {
                Some(expected_mode) => {
                    match meerkat_core::observe_marked_tokens_for_status_for_identity(
                        state.token_store().as_ref(),
                        &state.auth_lease,
                        &credential_identity,
                        expected_mode,
                        now,
                    )
                    .await
                    {
                        Ok(read) => {
                            snapshot = state.auth_lease.snapshot(&lease_key);
                            Some(read)
                        }
                        Err(err) => {
                            return (
                                StatusCode::INTERNAL_SERVER_ERROR,
                                Json(serde_json::json!({
                                    "error": format!("TokenStore rehydration failed: {err}")
                                })),
                            )
                                .into_response();
                        }
                    }
                }
                None => None,
            }
        } else {
            match state
                .token_store()
                .observe_status(&TokenKey::from_credential_identity(&credential_identity))
                .await
            {
                Ok(observation) => Some(meerkat_core::CredentialStatusRead::from_observation(
                    observation,
                )),
                Err(err) => {
                    return (
                        StatusCode::INTERNAL_SERVER_ERROR,
                        Json(serde_json::json!({
                            "error": format!("TokenStore load failed: {err}")
                        })),
                    )
                        .into_response();
                }
            }
        };
        if let Some(read) = read {
            credential_observation = read.observation();
            stored = read.into_tokens();
        }
    }
    if stored
        .as_ref()
        .is_some_and(|tokens| Some(tokens.auth_mode) != expected_mode)
    {
        stored = None;
    }
    let oauth_source_rejected = expected_mode
        .map(|mode| persisted_auth_mode_is_oauth_login(mode) && !source_uses_store)
        .unwrap_or(false);
    let token_matches_binding = if source_uses_store {
        match stored.as_ref() {
            Some(tokens) => Some(tokens.auth_mode) == expected_mode,
            None => !oauth_mode,
        }
    } else {
        true
    };
    let marker_projection_snapshot;
    let (projection_tokens, projection_snapshot) = if token_matches_binding {
        marker_projection_snapshot = stored.as_ref().filter(|_| oauth_mode).and_then(|tokens| {
            meerkat_core::oauth_status_projection_snapshot_from_newer_marker(&snapshot, tokens)
        });
        (
            if source_uses_store && !oauth_source_rejected {
                stored.as_ref()
            } else {
                None
            },
            marker_projection_snapshot.as_ref().unwrap_or(&snapshot),
        )
    } else {
        (None, &snapshot)
    };
    let projection =
        meerkat_core::project_published_auth_status(now, projection_tokens, projection_snapshot);
    let tokens = projection.tokens;
    (
        StatusCode::OK,
        Json(WireAuthStatusDetail {
            identity: WireBindingIdentity::from(&auth_binding),
            profile_id: auth_profile.id.clone(),
            provider: auth_profile.provider.as_str().to_string(),
            auth_method: auth_profile.auth_method.clone(),
            state: projection.phase,
            expires_at: projection.expires_at.map(|e| e.to_rfc3339()),
            last_refresh_at: tokens.and_then(|t| t.last_refresh.map(|e| e.to_rfc3339())),
            account_id: tokens.and_then(|t| t.account_id.clone()),
            has_refresh_token: tokens.map(|t| t.refresh_token.is_some()).unwrap_or(false),
            credential_observation,
        }),
    )
        .into_response()
}

pub async fn logout(
    State(state): State<AppState>,
    Path(binding_id): Path<BindingId>,
    Query(query): Query<RealmQuery>,
) -> impl IntoResponse {
    let (auth_binding, binding, auth_profile) = match resolve_binding_identity(
        &state,
        &query.realm_id,
        &binding_id,
        query.profile_id.as_ref(),
    )
    .await
    {
        Ok(v) => v,
        Err((status, msg)) => {
            return (status, Json(serde_json::json!({ "error": msg }))).into_response();
        }
    };
    if let Err(error) =
        meerkat_core::clear_tokens_and_publish_lifecycle_released_coordinated_for_identity(
            state.provider_auth_persistence.clone(),
            state.auth_lease.clone(),
            binding.credential_identity(&auth_binding),
        )
        .await
    {
        return (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({ "error": error.to_string() })),
        )
            .into_response();
    }
    tracing::info!(
        target: "meerkat::auth::audit",
        binding_key = ?auth_binding,
        action = "logout",
        "binding-scoped auth credentials logged out via REST"
    );
    (
        StatusCode::OK,
        Json(WireAuthProfileCleared {
            identity: WireBindingIdentity::from(&auth_binding),
            profile_id: auth_profile.id.clone(),
            cleared: true,
        }),
    )
        .into_response()
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use axum::body::to_bytes;
    use meerkat_core::handles::{AuthLeaseHandle, AuthLeasePhase, AuthLeaseTransition, LeaseKey};
    use meerkat_providers::auth_store::{EphemeralTokenStore, FileTokenStore, InMemoryCoordinator};
    use meerkat_runtime::RuntimeAuthLeaseHandle;
    use meerkat_runtime::handles::RuntimeOAuthFlowHandle;

    fn test_refresh_coordinator() -> Arc<dyn RefreshCoordinator> {
        Arc::new(InMemoryCoordinator::new())
    }

    fn managed_auth_binding() -> AuthBindingRef {
        AuthBindingRef {
            realm: RealmId::parse("rest-test").unwrap(),
            binding: BindingId::parse("managed").unwrap(),
            profile: None,
            origin: meerkat_core::connection::BindingOrigin::Configured,
        }
    }

    fn openai_auth_binding() -> AuthBindingRef {
        AuthBindingRef {
            realm: RealmId::parse("dev").unwrap(),
            binding: BindingId::parse("default_openai").unwrap(),
            profile: None,
            origin: meerkat_core::connection::BindingOrigin::Configured,
        }
    }

    fn google_auth_binding() -> AuthBindingRef {
        AuthBindingRef {
            realm: RealmId::parse("dev").unwrap(),
            binding: BindingId::parse("default_google").unwrap(),
            profile: None,
            origin: meerkat_core::connection::BindingOrigin::Configured,
        }
    }

    /// The login lifecycle guard is process-wide per lease key. A test that
    /// takes it (a login, a token commit, a rollback) or reads status with
    /// no live lease uses a realm of its own: under `cargo test`, another
    /// test on the same key would block it, or make its status read find the
    /// owner busy.
    fn openai_auth_binding_in(realm: &str) -> AuthBindingRef {
        AuthBindingRef {
            realm: RealmId::parse(realm).unwrap(),
            binding: BindingId::parse("default_openai").unwrap(),
            profile: None,
            origin: meerkat_core::connection::BindingOrigin::Configured,
        }
    }

    /// [`managed_auth_binding`] in a realm of its own (see
    /// [`openai_auth_binding_in`]).
    fn managed_auth_binding_in(realm: &str) -> AuthBindingRef {
        AuthBindingRef {
            realm: RealmId::parse(realm).unwrap(),
            binding: BindingId::parse("managed").unwrap(),
            profile: None,
            origin: meerkat_core::connection::BindingOrigin::Configured,
        }
    }

    /// `config` with its `dev` realm moved to `realm` (see
    /// [`openai_auth_binding_in`]).
    fn in_own_realm(mut config: meerkat_core::Config, realm: &str) -> meerkat_core::Config {
        let section = config.realm.remove("dev").unwrap();
        config.realm.insert(realm.into(), section);
        config
    }

    #[tokio::test]
    async fn every_auth_error_reason_is_carried_in_the_rest_body() {
        use meerkat::test_fixtures::auth_errors::{
            INTERNAL_DETAIL_CANARY, all_reasons, reason_examples,
        };
        let examples = reason_examples();
        for reason in all_reasons() {
            assert!(
                examples.iter().any(|(_, expected)| *expected == reason),
                "{reason:?} has an example"
            );
        }
        for (error, expected) in examples {
            let display = error.to_string();
            let response = host_auth_error_response(error);
            let status = response.status();
            let body = axum::body::to_bytes(response.into_body(), usize::MAX)
                .await
                .unwrap();
            let body: serde_json::Value = serde_json::from_slice(&body).unwrap();
            assert_eq!(
                body["reason"],
                serde_json::to_value(expected).unwrap(),
                "{display}"
            );
            assert!(
                !body["error"]
                    .as_str()
                    .unwrap()
                    .contains(INTERNAL_DETAIL_CANARY)
            );
            if expected == meerkat_contracts::WireAuthErrorReason::Infrastructure {
                assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
                assert_eq!(body["error"], "auth infrastructure failure");
            }
        }
    }

    /// A failed profile-secret commit answers 500 with a typed reason and a
    /// fixed text, never the store's own text: commit_unsettled when the
    /// outcome is unknown, infrastructure otherwise.
    #[tokio::test]
    async fn credential_commit_errors_carry_a_typed_reason_body() {
        const DETAIL: &str = "private-store-detail-canary-1045";
        for (failure, reason) in [
            (
                CredentialMutationError::RollbackFailed(DETAIL.into()),
                "commit_unsettled",
            ),
            (CredentialMutationError::Cancelled, "commit_unsettled"),
            (
                CredentialMutationError::Operation(DETAIL.into()),
                "infrastructure",
            ),
        ] {
            let response = credential_commit_error_response(failure);
            assert_eq!(response.status(), StatusCode::INTERNAL_SERVER_ERROR);
            let body = axum::body::to_bytes(response.into_body(), usize::MAX)
                .await
                .unwrap();
            let body: serde_json::Value = serde_json::from_slice(&body).unwrap();
            assert_eq!(body["reason"], reason, "{body}");
            assert!(!body["error"].as_str().unwrap().contains(DETAIL), "{body}");
        }
    }

    #[test]
    fn connector_errors_map_refusals_to_400_and_failures_to_500() {
        use meerkat::{ConnectorLoginError, HostAuthError};
        use meerkat_core::auth::token_store::CredentialSlotRefusal;
        let status = |error: HostAuthError| host_auth_error_response(error).status();
        for failure in [
            OAuthFlowError::PersistenceFailed {
                operation: "admit_oauth_browser_flow",
                detail: "disk".into(),
            },
            OAuthFlowError::LifecycleRejected {
                operation: "admit_oauth_browser_flow",
                detail: "rejected".into(),
            },
            OAuthFlowError::StateGenerationFailed,
            OAuthFlowError::RegistryProjectionMissing {
                operation: "verify",
            },
        ] {
            assert_eq!(
                status(HostAuthError::Connector(ConnectorLoginError::Flow(failure))),
                StatusCode::INTERNAL_SERVER_ERROR
            );
        }
        for refusal in [
            ConnectorLoginError::Flow(OAuthFlowError::Missing),
            ConnectorLoginError::Slot(CredentialSlotRefusal::Occupied),
            ConnectorLoginError::Verification(
                meerkat_providers::connector_oauth::ConnectorOAuthRefusal::AccountMismatch,
            ),
        ] {
            assert_eq!(
                status(HostAuthError::Connector(refusal)),
                StatusCode::BAD_REQUEST
            );
        }
    }

    fn generated_auth_transition_for_test(
        lease_key: &LeaseKey,
        expires_at: u64,
    ) -> AuthLeaseTransition {
        let handle = RuntimeAuthLeaseHandle::new();
        handle.acquire_lease(lease_key, expires_at).unwrap()
    }

    fn generated_auth_lease_handle_for_test(
        handle: Arc<RuntimeAuthLeaseHandle>,
    ) -> meerkat_core::handles::GeneratedAuthLeaseHandle {
        meerkat_runtime::protocol_auth_lease_lifecycle_publication::generated_auth_lease_handle(
            handle,
        )
        .expect("test AuthLeaseHandle must be certified by generated AuthMachine authority")
    }

    fn mark_tokens_lifecycle_published_for_test(
        tokens: &PersistedTokens,
        auth_binding: &AuthBindingRef,
    ) -> PersistedTokens {
        let key = TokenKey::from_auth_binding(auth_binding);
        let lease_key = LeaseKey::from_auth_binding(auth_binding);
        let transition = generated_auth_transition_for_test(
            &lease_key,
            meerkat_core::persisted_token_expires_at_epoch_secs(tokens),
        );
        meerkat_core::mark_tokens_lifecycle_published_for_transition(&key, tokens, &transition)
            .expect("runtime AuthMachine transition marks fixture tokens")
    }

    fn api_key_tokens() -> PersistedTokens {
        api_key_tokens_with_secret("sk-test")
    }

    /// Test state persists credentials under its own root: a fresh file store
    /// opened there reads back what the state saved, so no test reads or
    /// writes the user's credential store.
    #[tokio::test]
    async fn test_app_state_persists_credentials_under_its_own_root() {
        let temp = tempfile::tempdir().unwrap();
        let state = AppState::load_from(temp.path().to_path_buf())
            .await
            .unwrap();
        let key = TokenKey::from_auth_binding(&openai_auth_binding());
        let tokens = api_key_tokens_with_secret("sk-isolated");
        // The state's store is a persisted file store under the test root: a
        // write outside its coordinator takes the key's credential fence.
        let fence = meerkat_core::AdmissionGuard::try_acquire(vec![
            meerkat_core::AdmissionFence::credentials(
                &temp.path().join("credentials"),
                key.realm(),
            )
            .unwrap(),
        ])
        .unwrap();
        state
            .token_store()
            .save(&fence, &key, &tokens)
            .await
            .unwrap();
        drop(fence);

        let under_root = meerkat_providers::auth_store::TokenStoreBackend::File {
            root: temp.path().join("credentials"),
        }
        .open_with_refresh_authority()
        .unwrap();
        let reread = under_root
            .token_store()
            .load(&key)
            .await
            .unwrap()
            .expect("the credential lives under the test root");
        assert_eq!(reread.primary_secret.as_deref(), Some("sk-isolated"));
    }

    fn api_key_tokens_with_secret(secret: &str) -> PersistedTokens {
        PersistedTokens {
            auth_mode: PersistedAuthMode::ApiKey,
            primary_secret: Some(secret.to_string()),
            refresh_token: None,
            id_token: None,
            expires_at: None,
            last_refresh: Some(chrono::Utc::now()),
            scopes: Vec::new(),
            account_id: None,
            metadata: serde_json::Value::Null,
        }
    }

    fn chatgpt_oauth_tokens_with_secret(secret: &str) -> PersistedTokens {
        PersistedTokens {
            auth_mode: PersistedAuthMode::ChatgptOauth,
            primary_secret: Some(secret.to_string()),
            refresh_token: Some(format!("{secret}-refresh")),
            id_token: None,
            expires_at: Some(chrono::Utc::now() + chrono::Duration::hours(1)),
            last_refresh: Some(chrono::Utc::now()),
            scopes: Vec::new(),
            account_id: Some("acct-1".into()),
            metadata: serde_json::Value::Null,
        }
    }

    struct RejectDeviceConsumeLifecycle;

    impl meerkat_providers::oauth_flow::OAuthDevicePollLifecycle for RejectDeviceConsumeLifecycle {
        fn device_flow_state_is_authmachine_owned(&self) -> bool {
            true
        }

        fn finish_device_poll(
            &self,
            _target: &meerkat_core::AuthCredentialIdentity,
            _device_code: &str,
        ) -> Result<(), OAuthFlowError> {
            Ok(())
        }

        fn consume_device_flow(
            &self,
            _target: &meerkat_core::AuthCredentialIdentity,
            _device_code: &str,
            _provider: meerkat_providers::oauth_flow::OAuthProviderIdentity,
        ) -> Result<(), OAuthFlowError> {
            Err(OAuthFlowError::LifecycleRejected {
                operation: "consume_oauth_device_flow",
                detail: "test rejection".to_string(),
            })
        }

        fn expire_device_flow(
            &self,
            _target: &meerkat_core::AuthCredentialIdentity,
            _device_code: &str,
        ) -> Result<(), OAuthFlowError> {
            Ok(())
        }
    }

    struct RejectBrowserConsumeAuthority;

    impl meerkat_providers::oauth_flow::OAuthFlowAuthority for RejectBrowserConsumeAuthority {
        fn terminal_flow_state_is_authmachine_owned(&self) -> bool {
            true
        }

        fn start(
            &self,
            _target: meerkat_core::AuthCredentialIdentity,
            _provider: meerkat_providers::oauth_flow::OAuthBrowserFlowIdentity,
            _redirect_uri: String,
            _pkce_verifier: String,
        ) -> Result<String, OAuthFlowError> {
            unreachable!("browser consume rollback test only consumes")
        }

        fn verify(
            &self,
            _state: &str,
            _target: &meerkat_core::AuthCredentialIdentity,
            _provider: meerkat_providers::oauth_flow::OAuthBrowserFlowIdentity,
            _redirect_uri: &str,
        ) -> Result<meerkat_providers::oauth_flow::OAuthFlowRecord, OAuthFlowError> {
            unreachable!("browser consume rollback test only consumes")
        }

        fn consume(
            &self,
            _state: &str,
            _target: &meerkat_core::AuthCredentialIdentity,
            _provider: meerkat_providers::oauth_flow::OAuthBrowserFlowCompletion,
            _redirect_uri: &str,
        ) -> Result<meerkat_providers::oauth_flow::OAuthFlowRecord, OAuthFlowError> {
            Err(OAuthFlowError::LifecycleRejected {
                operation: "consume_oauth_browser_flow",
                detail: "test rejection".to_string(),
            })
        }

        fn expire(
            &self,
            _state: &str,
            _target: &meerkat_core::AuthCredentialIdentity,
            _provider: meerkat_providers::oauth_flow::OAuthBrowserFlowIdentity,
            _redirect_uri: &str,
        ) -> Result<(), meerkat_providers::oauth_flow::OAuthFlowError> {
            unreachable!("test authority never retires browser flows")
        }

        fn admit_device_code(
            &self,
            _target: meerkat_core::AuthCredentialIdentity,
            _provider: meerkat_providers::oauth_flow::OAuthProviderIdentity,
            _device_code: String,
            _expires_in: std::time::Duration,
        ) -> Result<(), OAuthFlowError> {
            unreachable!("browser consume rollback test only consumes")
        }

        fn verify_device_code(
            &self,
            _device_code: &str,
            _target: &meerkat_core::AuthCredentialIdentity,
            _provider: meerkat_providers::oauth_flow::OAuthProviderIdentity,
        ) -> Result<meerkat_providers::oauth_flow::OAuthDeviceFlowRecord, OAuthFlowError> {
            unreachable!("browser consume rollback test only consumes")
        }

        fn begin_device_code_poll(
            &self,
            _device_code: &str,
            _target: &meerkat_core::AuthCredentialIdentity,
            _provider: meerkat_providers::oauth_flow::OAuthProviderIdentity,
        ) -> Result<OAuthDevicePollLease, OAuthFlowError> {
            unreachable!("browser consume rollback test only consumes")
        }
    }

    struct LoadFailingTokenStore;

    #[async_trait::async_trait]
    impl TokenStore for LoadFailingTokenStore {
        async fn load(
            &self,
            _key: &TokenKey,
        ) -> Result<Option<PersistedTokens>, meerkat_providers::auth_store::TokenStoreError>
        {
            Err(meerkat_providers::auth_store::TokenStoreError::Serde(
                "malformed token fixture".into(),
            ))
        }

        async fn save(
            &self,
            _fence: &meerkat_core::AdmissionGuard,
            _key: &TokenKey,
            _tokens: &PersistedTokens,
        ) -> Result<(), meerkat_providers::auth_store::TokenStoreError> {
            Ok(())
        }

        async fn clear(
            &self,
            _fence: &meerkat_core::AdmissionGuard,
            _key: &TokenKey,
        ) -> Result<(), meerkat_providers::auth_store::TokenStoreError> {
            Ok(())
        }

        async fn list(
            &self,
        ) -> Result<Vec<TokenKey>, meerkat_providers::auth_store::TokenStoreError> {
            Ok(Vec::new())
        }

        fn backend_name(&self) -> &'static str {
            "load_failing"
        }

        /// The same fault answers a status observation.
        async fn observe_status(
            &self,
            _key: &TokenKey,
        ) -> Result<
            meerkat_providers::auth_store::TokenStoreObservation,
            meerkat_providers::auth_store::TokenStoreError,
        > {
            Err(meerkat_providers::auth_store::TokenStoreError::Serde(
                "malformed token fixture".into(),
            ))
        }
    }

    struct SaveCountingTokenStore {
        inner: EphemeralTokenStore,
        save_count: std::sync::atomic::AtomicUsize,
    }

    impl SaveCountingTokenStore {
        fn new() -> Self {
            Self {
                inner: EphemeralTokenStore::new(),
                save_count: std::sync::atomic::AtomicUsize::new(0),
            }
        }

        fn save_count(&self) -> usize {
            self.save_count.load(std::sync::atomic::Ordering::SeqCst)
        }
    }

    #[async_trait::async_trait]
    impl TokenStore for SaveCountingTokenStore {
        async fn load(
            &self,
            key: &TokenKey,
        ) -> Result<Option<PersistedTokens>, meerkat_providers::auth_store::TokenStoreError>
        {
            self.inner.load(key).await
        }

        async fn save(
            &self,
            fence: &meerkat_core::AdmissionGuard,
            key: &TokenKey,
            tokens: &PersistedTokens,
        ) -> Result<(), meerkat_providers::auth_store::TokenStoreError> {
            self.save_count
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            self.inner.save(fence, key, tokens).await
        }

        async fn clear(
            &self,
            fence: &meerkat_core::AdmissionGuard,
            key: &TokenKey,
        ) -> Result<(), meerkat_providers::auth_store::TokenStoreError> {
            self.inner.clear(fence, key).await
        }

        async fn list(
            &self,
        ) -> Result<Vec<TokenKey>, meerkat_providers::auth_store::TokenStoreError> {
            self.inner.list().await
        }

        fn backend_name(&self) -> &'static str {
            "save_counting"
        }
    }

    /// Store whose durable save always fails while load/clear succeed —
    /// exercises the acquire-first crash shape (lease acquired, durable
    /// commit refused).
    struct SaveFailingTokenStore;

    #[async_trait::async_trait]
    impl TokenStore for SaveFailingTokenStore {
        async fn load(
            &self,
            _key: &TokenKey,
        ) -> Result<Option<PersistedTokens>, meerkat_providers::auth_store::TokenStoreError>
        {
            Ok(None)
        }

        async fn save(
            &self,
            _fence: &meerkat_core::AdmissionGuard,
            _key: &TokenKey,
            _tokens: &PersistedTokens,
        ) -> Result<(), meerkat_providers::auth_store::TokenStoreError> {
            Err(meerkat_providers::auth_store::TokenStoreError::Io(
                "durable save refused".into(),
            ))
        }

        async fn clear(
            &self,
            _fence: &meerkat_core::AdmissionGuard,
            _key: &TokenKey,
        ) -> Result<(), meerkat_providers::auth_store::TokenStoreError> {
            Ok(())
        }

        async fn list(
            &self,
        ) -> Result<Vec<TokenKey>, meerkat_providers::auth_store::TokenStoreError> {
            Ok(Vec::new())
        }

        fn backend_name(&self) -> &'static str {
            "save_failing"
        }
    }

    fn config_with_openai_managed_store_binding() -> meerkat_core::Config {
        let mut config = meerkat_core::Config::default();
        let mut section = meerkat_core::RealmConfigSection::default();
        section.backend.insert(
            "openai_backend".into(),
            meerkat_core::BackendProfileConfig {
                provider: "openai".into(),
                backend_kind: "openai_api".into(),
                base_url: None,
                options: serde_json::json!({}),
                server: None,
            },
        );
        section.auth.insert(
            "openai_managed".into(),
            meerkat_core::AuthProfileConfig {
                provider: "openai".into(),
                auth_method: "api_key".into(),
                source: CredentialSourceSpec::ManagedStore,
                constraints: Default::default(),
                metadata_defaults: Default::default(),
            },
        );
        section.binding.insert(
            "default_openai".into(),
            meerkat_core::ProviderBindingConfig {
                backend_profile: "openai_backend".into(),
                auth_profile: "openai_managed".into(),
                credential_account: None,
                default_model: None,
                policy: Default::default(),
                provider_default: false,
            },
        );
        section.default_binding = Some("default_openai".into());
        config.realm.insert("dev".into(), section);
        config
    }

    fn config_with_openai_oauth_binding(source: CredentialSourceSpec) -> meerkat_core::Config {
        let mut config = meerkat_core::Config::default();
        let mut section = meerkat_core::RealmConfigSection::default();
        section.backend.insert(
            "chatgpt_backend".into(),
            meerkat_core::BackendProfileConfig {
                provider: "openai".into(),
                backend_kind: "chatgpt_backend".into(),
                base_url: None,
                options: serde_json::json!({}),
                server: None,
            },
        );
        section.auth.insert(
            "openai_oauth".into(),
            meerkat_core::AuthProfileConfig {
                provider: "openai".into(),
                auth_method: "managed_chatgpt_oauth".into(),
                source,
                constraints: Default::default(),
                metadata_defaults: Default::default(),
            },
        );
        section.binding.insert(
            "default_openai".into(),
            meerkat_core::ProviderBindingConfig {
                backend_profile: "chatgpt_backend".into(),
                auth_profile: "openai_oauth".into(),
                credential_account: None,
                default_model: None,
                policy: Default::default(),
                provider_default: false,
            },
        );
        section.default_binding = Some("default_openai".into());
        config.realm.insert("dev".into(), section);
        config
    }

    fn config_with_openai_oauth_wrong_backend_binding() -> meerkat_core::Config {
        let mut config = config_with_openai_oauth_binding(CredentialSourceSpec::ManagedStore);
        config
            .realm
            .get_mut("dev")
            .unwrap()
            .backend
            .get_mut("chatgpt_backend")
            .unwrap()
            .backend_kind = "openai_api".into();
        config
    }

    fn config_with_openai_external_authorizer_binding() -> meerkat_core::Config {
        let mut config = meerkat_core::Config::default();
        let mut section = meerkat_core::RealmConfigSection::default();
        section.backend.insert(
            "openai_backend".into(),
            meerkat_core::BackendProfileConfig {
                provider: "openai".into(),
                backend_kind: "openai_api".into(),
                base_url: None,
                options: serde_json::json!({}),
                server: None,
            },
        );
        section.auth.insert(
            "openai_external".into(),
            meerkat_core::AuthProfileConfig {
                provider: "openai".into(),
                auth_method: "external_authorizer".into(),
                source: CredentialSourceSpec::ExternalResolver {
                    handle: "external-openai".into(),
                },
                constraints: Default::default(),
                metadata_defaults: Default::default(),
            },
        );
        section.binding.insert(
            "default_openai".into(),
            meerkat_core::ProviderBindingConfig {
                backend_profile: "openai_backend".into(),
                auth_profile: "openai_external".into(),
                credential_account: None,
                default_model: None,
                policy: Default::default(),
                provider_default: false,
            },
        );
        section.default_binding = Some("default_openai".into());
        config.realm.insert("dev".into(), section);
        config
    }

    fn config_with_google_api_key_binding() -> meerkat_core::Config {
        let mut config = meerkat_core::Config::default();
        let mut section = meerkat_core::RealmConfigSection::default();
        section.backend.insert(
            "google_backend".into(),
            meerkat_core::BackendProfileConfig {
                provider: "gemini".into(),
                backend_kind: "google_genai".into(),
                base_url: None,
                options: serde_json::json!({}),
                server: None,
            },
        );
        section.auth.insert(
            "google_api_key".into(),
            meerkat_core::AuthProfileConfig {
                provider: "gemini".into(),
                auth_method: "api_key".into(),
                source: CredentialSourceSpec::ManagedStore,
                constraints: Default::default(),
                metadata_defaults: Default::default(),
            },
        );
        section.binding.insert(
            "default_google".into(),
            meerkat_core::ProviderBindingConfig {
                backend_profile: "google_backend".into(),
                auth_profile: "google_api_key".into(),
                credential_account: None,
                default_model: None,
                policy: Default::default(),
                provider_default: false,
            },
        );
        section.default_binding = Some("default_google".into());
        config.realm.insert("dev".into(), section);
        config
    }

    fn config_with_google_oauth_wrong_backend_binding() -> meerkat_core::Config {
        let mut config = config_with_google_api_key_binding();
        config
            .realm
            .get_mut("dev")
            .unwrap()
            .auth
            .get_mut("google_api_key")
            .unwrap()
            .auth_method = "google_oauth".into();
        config
    }

    async fn auth_status_detail(response: impl IntoResponse) -> WireAuthStatusDetail {
        let response = response.into_response();
        assert_eq!(response.status(), StatusCode::OK);
        let body = to_bytes(response.into_body(), usize::MAX).await.unwrap();
        serde_json::from_slice(&body).unwrap()
    }

    fn install_ephemeral_auth_state(state: &mut AppState) {
        // Retain the installed owner: REST status and session runtimes must
        // observe the same AuthMachine even with isolated token storage.
        state.auth_lease = state.runtime_adapter.generated_auth_lease_handle();
        state.provider_auth_persistence = ProviderAuthPersistence::new(
            Arc::new(EphemeralTokenStore::new()),
            Arc::new(InMemoryCoordinator::new()),
        );
    }

    #[tokio::test]
    async fn rest_test_auth_binding_is_read_only_and_does_not_advance_lease() {
        use meerkat_providers::{
            ProviderAuthError, ProviderClientError, ProviderRuntime, ProviderRuntimeRegistry,
            ResolvedConnection, ResolverEnvironment, StaticLease, ValidatedBinding,
        };

        struct ResolvingOpenAiRuntime {
            expires_at: chrono::DateTime<chrono::Utc>,
            saw_auth_lease_handle: Arc<std::sync::atomic::AtomicBool>,
            saw_refresh_coordinator: Arc<std::sync::atomic::AtomicBool>,
            expected_refresh_coordinator:
                Arc<dyn meerkat_providers::auth_store::RefreshCoordinator>,
        }

        #[async_trait::async_trait]
        impl ProviderRuntime for ResolvingOpenAiRuntime {
            fn provider_id(&self) -> Provider {
                Provider::OpenAI
            }

            async fn resolve_binding(
                &self,
                binding: &ValidatedBinding,
                env: &ResolverEnvironment,
            ) -> Result<ResolvedConnection, ProviderAuthError> {
                self.saw_auth_lease_handle.store(
                    env.auth_lease_handle.is_some(),
                    std::sync::atomic::Ordering::SeqCst,
                );
                self.saw_refresh_coordinator.store(
                    env.provider_auth_persistence()
                        .map(ProviderAuthPersistence::refresh_coordinator)
                        .is_some_and(|actual| {
                            Arc::ptr_eq(&actual, &self.expected_refresh_coordinator)
                        }),
                    std::sync::atomic::Ordering::SeqCst,
                );
                Ok(ResolvedConnection {
                    provider: Provider::OpenAI,
                    backend: binding.backend(),
                    backend_profile: Arc::clone(binding.backend_profile()),
                    credential_identity: binding.credential_identity().clone(),
                    auth_lease: Arc::new(StaticLease::inline_secret(
                        "sk-rest-test".to_string(),
                        meerkat_core::AuthMetadata::default(),
                        Some(self.expires_at),
                        "test",
                    )),
                })
            }

            fn build_client(
                &self,
                _connection: ResolvedConnection,
            ) -> Result<Arc<dyn meerkat_client::LlmClient>, ProviderClientError> {
                Err(ProviderClientError::MissingFeature("test"))
            }
        }

        let temp = tempfile::tempdir().unwrap();
        let mut state = AppState::load_from(temp.path().to_path_buf())
            .await
            .unwrap();
        install_ephemeral_auth_state(&mut state);
        state
            .config_runtime
            .set(config_with_openai_managed_store_binding(), None)
            .await
            .unwrap();
        let expires_at = chrono::Utc::now() + chrono::Duration::hours(2);
        let saw_auth_lease_handle = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let saw_refresh_coordinator = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let expected_refresh_coordinator = state.provider_auth_persistence.refresh_coordinator();
        state.provider_registry = Arc::new(ProviderRuntimeRegistry::empty().with_runtime(
            Arc::new(ResolvingOpenAiRuntime {
                expires_at,
                saw_auth_lease_handle: Arc::clone(&saw_auth_lease_handle),
                saw_refresh_coordinator: Arc::clone(&saw_refresh_coordinator),
                expected_refresh_coordinator,
            }),
        ));

        let response = test_auth_binding(
            State(state.clone()),
            Path(BindingId::parse("default_openai").unwrap()),
            Json(TestBindingBody {
                realm_id: RealmId::parse("dev").unwrap(),
                profile_id: None,
            }),
        )
        .await
        .into_response();

        assert_eq!(response.status(), StatusCode::OK);
        assert!(
            saw_auth_lease_handle.load(std::sync::atomic::Ordering::SeqCst),
            "auth test resolution must receive the AuthMachine authority handle"
        );
        assert!(
            saw_refresh_coordinator.load(std::sync::atomic::Ordering::SeqCst),
            "auth test resolution must receive backend-derived refresh authority"
        );
        let auth_binding = AuthBindingRef {
            realm: RealmId::parse("dev").unwrap(),
            binding: BindingId::parse("default_openai").unwrap(),
            profile: None,
            origin: meerkat_core::connection::BindingOrigin::Configured,
        };
        // `test` is a validation probe, not a credential write: a successful
        // resolution must NOT advance AuthMachine lease freshness. The lease
        // must remain untouched (no phase, no credential, no expiry) so the
        // validation surface cannot launder lease truth.
        let snapshot = state
            .auth_lease
            .snapshot(&LeaseKey::from_auth_binding(&auth_binding));
        assert_eq!(
            snapshot.phase, None,
            "test surface must not transition the AuthMachine lease into any phase"
        );
        assert!(
            !snapshot.credential_present,
            "test surface must not mark the lease credential as present"
        );
        assert_eq!(
            snapshot.expires_at, None,
            "test surface must not stamp lease freshness/expiry"
        );
    }

    #[tokio::test]
    async fn rest_login_start_is_isolated_between_runtime_authorities() {
        let realm = "rest-login-isolated";
        let temp = tempfile::tempdir().unwrap();
        let unrelated_temp = tempfile::tempdir().unwrap();
        let state = AppState::load_from(temp.path().to_path_buf())
            .await
            .unwrap();
        let unrelated_state = AppState::load_from(unrelated_temp.path().to_path_buf())
            .await
            .unwrap();
        state
            .config_runtime
            .set(
                in_own_realm(
                    config_with_openai_oauth_binding(CredentialSourceSpec::ManagedStore),
                    realm,
                ),
                None,
            )
            .await
            .unwrap();
        unrelated_state
            .config_runtime
            .set(
                in_own_realm(
                    config_with_openai_oauth_binding(CredentialSourceSpec::ManagedStore),
                    realm,
                ),
                None,
            )
            .await
            .unwrap();
        let redirect_uri = "http://127.0.0.1:0/callback";

        let response = start_login(
            State(state.clone()),
            Json(LoginStartBody {
                target: WireLoginTarget::Provider(meerkat_contracts::WireProviderLoginTarget {
                    provider: WireOAuthProvider::OpenAi,
                    realm_id: realm.to_string(),
                    binding_id: "default_openai".to_string(),
                    profile_id: None,
                }),
                redirect_uri: redirect_uri.to_string(),
            }),
        )
        .await
        .into_response();

        assert_eq!(response.status(), StatusCode::OK);
        let body = to_bytes(response.into_body(), usize::MAX).await.unwrap();
        let result: serde_json::Value = serde_json::from_slice(&body).unwrap();
        let state_token = result["state"].as_str().expect("state");
        // A state another runtime admitted is an attempt this runtime does
        // not hold: attempt_missing, never an authority fault.
        let foreign = unrelated_state
            .oauth_flow_authority()
            .consume(
                state_token,
                &credential_identity(&openai_auth_binding_in(realm)),
                meerkat_providers::oauth_flow::OAuthBrowserFlowCompletion::from(
                    meerkat_providers::oauth_flow::OAuthProviderIdentity::OpenAiChatGpt,
                ),
                redirect_uri,
            )
            .expect_err("an unrelated runtime holds no attempt with this state");
        assert_eq!(foreign, OAuthFlowError::Missing);
        let flow = state
            .oauth_flow_authority()
            .consume(
                state_token,
                &credential_identity(&openai_auth_binding_in(realm)),
                meerkat_providers::oauth_flow::OAuthBrowserFlowCompletion::from(
                    meerkat_providers::oauth_flow::OAuthProviderIdentity::OpenAiChatGpt,
                ),
                redirect_uri,
            )
            .expect("starting runtime owns the flow");
        assert!(!flow.pkce_verifier.is_empty());
    }

    /// REST serves loopback logins only: a registered-callback field on a
    /// completion is refused before any lookup, for every target kind, and
    /// never ignored.
    #[tokio::test]
    async fn rest_login_complete_refuses_registered_callback_fields() {
        let temp = tempfile::tempdir().unwrap();
        let state = AppState::load_from(temp.path().to_path_buf())
            .await
            .unwrap();
        let targets = [
            WireLoginTarget::Provider(meerkat_contracts::WireProviderLoginTarget {
                provider: WireOAuthProvider::OpenAi,
                realm_id: "rest-registered-fields".to_string(),
                binding_id: "default_openai".to_string(),
                profile_id: None,
            }),
            WireLoginTarget::Mcp(WireMcpLoginTarget {
                mcp: meerkat_contracts::WireMcpAuthTarget {
                    server_name: "hosted".to_string(),
                    server_url: "https://mcp.example.invalid/mcp".to_string(),
                    oauth_account: None,
                    oauth_account_selection: None,
                },
            }),
        ];
        for target in targets {
            for (handle, iss) in [
                (Some("handle".to_string()), None),
                (None, Some("https://idp.example.invalid".to_string())),
            ] {
                let response = complete_login(
                    State(state.clone()),
                    Json(LoginCompleteBody {
                        target: target.clone(),
                        code: "code".to_string(),
                        state: "st-never-admitted".to_string(),
                        redirect_uri: "https://host.example.invalid/mcp/oauth/callback".to_string(),
                        host_attempt_handle: handle,
                        iss,
                    }),
                )
                .await
                .into_response();
                let (status, body) = rest_json(response).await;
                assert_eq!(status, StatusCode::BAD_REQUEST);
                assert!(
                    body["error"]
                        .as_str()
                        .is_some_and(|error| error.contains("only over RPC")),
                    "{body}"
                );
            }
        }
    }

    #[tokio::test]
    async fn rest_login_complete_with_an_unknown_state_is_attempt_missing() {
        let realm = "rest-login-unknown-state";
        let temp = tempfile::tempdir().unwrap();
        let state = AppState::load_from(temp.path().to_path_buf())
            .await
            .unwrap();
        state
            .config_runtime
            .set(
                in_own_realm(
                    config_with_openai_oauth_binding(CredentialSourceSpec::ManagedStore),
                    realm,
                ),
                None,
            )
            .await
            .unwrap();
        let redirect_uri = "http://127.0.0.1:0/callback";
        let target = || {
            WireLoginTarget::Provider(meerkat_contracts::WireProviderLoginTarget {
                provider: WireOAuthProvider::OpenAi,
                realm_id: realm.to_string(),
                binding_id: "default_openai".to_string(),
                profile_id: None,
            })
        };
        let started = start_login(
            State(state.clone()),
            Json(LoginStartBody {
                target: target(),
                redirect_uri: redirect_uri.to_string(),
            }),
        )
        .await
        .into_response();
        assert_eq!(started.status(), StatusCode::OK);

        // A wrong, expired or already-used callback state is the caller's
        // missing attempt: 400 attempt_missing, not a 500 infrastructure failure.
        let response = complete_login(
            State(state),
            Json(LoginCompleteBody {
                target: target(),
                code: "provider-code".to_string(),
                state: "st-never-admitted".to_string(),
                redirect_uri: redirect_uri.to_string(),
                host_attempt_handle: None,
                iss: None,
            }),
        )
        .await
        .into_response();
        let (status, body) = rest_json(response).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(body["reason"], "attempt_missing");
        assert_eq!(body["error"], "oauth state is missing or expired");
    }

    #[tokio::test]
    async fn rest_login_start_records_flow_on_runtime_authority() {
        let realm = "rest-login-records-flow";
        let temp = tempfile::tempdir().unwrap();
        let state = AppState::load_from(temp.path().to_path_buf())
            .await
            .unwrap();
        state
            .config_runtime
            .set(
                in_own_realm(
                    config_with_openai_oauth_binding(CredentialSourceSpec::ManagedStore),
                    realm,
                ),
                None,
            )
            .await
            .unwrap();
        let redirect_uri = "http://127.0.0.1:0/callback";

        let response = start_login(
            State(state.clone()),
            Json(LoginStartBody {
                target: WireLoginTarget::Provider(meerkat_contracts::WireProviderLoginTarget {
                    provider: WireOAuthProvider::OpenAi,
                    realm_id: realm.to_string(),
                    binding_id: "default_openai".to_string(),
                    profile_id: None,
                }),
                redirect_uri: redirect_uri.to_string(),
            }),
        )
        .await
        .into_response();

        assert_eq!(response.status(), StatusCode::OK);
        let body = to_bytes(response.into_body(), usize::MAX).await.unwrap();
        let result: serde_json::Value = serde_json::from_slice(&body).unwrap();
        let state_token = result["state"].as_str().expect("state");
        let flow = state
            .runtime_adapter
            .oauth_flow_authority()
            .consume(
                state_token,
                &credential_identity(&openai_auth_binding_in(realm)),
                meerkat_providers::oauth_flow::OAuthBrowserFlowCompletion::from(
                    meerkat_providers::oauth_flow::OAuthProviderIdentity::OpenAiChatGpt,
                ),
                redirect_uri,
            )
            .expect("runtime AuthMachine authority owns the REST login flow");
        assert!(!flow.pkce_verifier.is_empty());
    }

    #[tokio::test]
    async fn rest_login_start_rejects_same_provider_non_oauth_target_before_state_admission() {
        let temp = tempfile::tempdir().unwrap();
        let state = AppState::load_from(temp.path().to_path_buf())
            .await
            .unwrap();
        state
            .config_runtime
            .set(config_with_openai_managed_store_binding(), None)
            .await
            .unwrap();

        let response = start_login(
            State(state.clone()),
            Json(LoginStartBody {
                target: WireLoginTarget::Provider(meerkat_contracts::WireProviderLoginTarget {
                    provider: WireOAuthProvider::OpenAi,
                    realm_id: "dev".to_string(),
                    binding_id: "default_openai".to_string(),
                    profile_id: None,
                }),
                redirect_uri: "http://127.0.0.1:0/callback".to_string(),
            }),
        )
        .await
        .into_response();

        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
        let body = to_bytes(response.into_body(), usize::MAX).await.unwrap();
        let error: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert!(
            error["error"]
                .as_str()
                .unwrap()
                .contains("auth_method 'api_key'")
        );
        let snapshot = state
            .auth_lease
            .snapshot(&LeaseKey::from_auth_binding(&openai_auth_binding()));
        assert_eq!(snapshot.phase, None);
    }

    #[tokio::test]
    async fn rest_login_start_rejects_oauth_method_with_external_source_before_state_admission() {
        let temp = tempfile::tempdir().unwrap();
        let state = AppState::load_from(temp.path().to_path_buf())
            .await
            .unwrap();
        state
            .config_runtime
            .set(
                config_with_openai_oauth_binding(CredentialSourceSpec::ExternalResolver {
                    handle: "external-chatgpt".into(),
                }),
                None,
            )
            .await
            .unwrap();

        let response = start_login(
            State(state.clone()),
            Json(LoginStartBody {
                target: WireLoginTarget::Provider(meerkat_contracts::WireProviderLoginTarget {
                    provider: WireOAuthProvider::OpenAi,
                    realm_id: "dev".to_string(),
                    binding_id: "default_openai".to_string(),
                    profile_id: None,
                }),
                redirect_uri: "http://127.0.0.1:0/callback".to_string(),
            }),
        )
        .await
        .into_response();

        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
        let body = to_bytes(response.into_body(), usize::MAX).await.unwrap();
        let error: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert!(
            error["error"]
                .as_str()
                .unwrap()
                .contains("source 'external_resolver'")
        );
        let snapshot = state
            .auth_lease
            .snapshot(&LeaseKey::from_auth_binding(&openai_auth_binding()));
        assert_eq!(snapshot.phase, None);
    }

    #[tokio::test]
    async fn rest_login_start_rejects_oauth_method_with_wrong_backend_before_state_admission() {
        let temp = tempfile::tempdir().unwrap();
        let state = AppState::load_from(temp.path().to_path_buf())
            .await
            .unwrap();
        state
            .config_runtime
            .set(config_with_openai_oauth_wrong_backend_binding(), None)
            .await
            .unwrap();

        let response = start_login(
            State(state.clone()),
            Json(LoginStartBody {
                target: WireLoginTarget::Provider(meerkat_contracts::WireProviderLoginTarget {
                    provider: WireOAuthProvider::OpenAi,
                    realm_id: "dev".to_string(),
                    binding_id: "default_openai".to_string(),
                    profile_id: None,
                }),
                redirect_uri: "http://127.0.0.1:0/callback".to_string(),
            }),
        )
        .await
        .into_response();

        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
        let body = to_bytes(response.into_body(), usize::MAX).await.unwrap();
        let error: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert!(
            error["error"]
                .as_str()
                .unwrap()
                .contains("backend_kind 'openai_api'")
        );
        let snapshot = state
            .auth_lease
            .snapshot(&LeaseKey::from_auth_binding(&openai_auth_binding()));
        assert_eq!(snapshot.phase, None);
    }

    #[tokio::test]
    async fn rest_device_start_rejects_same_provider_non_oauth_target_before_state_admission() {
        let temp = tempfile::tempdir().unwrap();
        let state = AppState::load_from(temp.path().to_path_buf())
            .await
            .unwrap();
        state
            .config_runtime
            .set(config_with_google_api_key_binding(), None)
            .await
            .unwrap();

        let response = start_device_login(
            State(state.clone()),
            Json(DeviceStartBody {
                provider: WireOAuthProvider::Google,
                realm_id: "dev".to_string(),
                binding_id: "default_google".to_string(),
                profile_id: None,
            }),
        )
        .await
        .into_response();

        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
        let body = to_bytes(response.into_body(), usize::MAX).await.unwrap();
        let error: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert!(
            error["error"]
                .as_str()
                .unwrap()
                .contains("auth_method 'api_key'")
        );
        let snapshot = state
            .auth_lease
            .snapshot(&LeaseKey::from_auth_binding(&google_auth_binding()));
        assert_eq!(snapshot.phase, None);
    }

    #[tokio::test]
    async fn rest_device_start_rejects_oauth_method_with_wrong_backend_before_state_admission() {
        let temp = tempfile::tempdir().unwrap();
        let state = AppState::load_from(temp.path().to_path_buf())
            .await
            .unwrap();
        state
            .config_runtime
            .set(config_with_google_oauth_wrong_backend_binding(), None)
            .await
            .unwrap();

        let response = start_device_login(
            State(state.clone()),
            Json(DeviceStartBody {
                provider: WireOAuthProvider::Google,
                realm_id: "dev".to_string(),
                binding_id: "default_google".to_string(),
                profile_id: None,
            }),
        )
        .await
        .into_response();

        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
        let body = to_bytes(response.into_body(), usize::MAX).await.unwrap();
        let error: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert!(
            error["error"]
                .as_str()
                .unwrap()
                .contains("backend_kind 'google_genai'")
        );
        let snapshot = state
            .auth_lease
            .snapshot(&LeaseKey::from_auth_binding(&google_auth_binding()));
        assert_eq!(snapshot.phase, None);
    }

    #[tokio::test]
    async fn rest_login_complete_rejects_same_provider_non_oauth_target_before_state_lookup() {
        let temp = tempfile::tempdir().unwrap();
        let state = AppState::load_from(temp.path().to_path_buf())
            .await
            .unwrap();
        state
            .config_runtime
            .set(config_with_openai_managed_store_binding(), None)
            .await
            .unwrap();

        let response = complete_login(
            State(state),
            Json(LoginCompleteBody {
                target: WireLoginTarget::Provider(meerkat_contracts::WireProviderLoginTarget {
                    provider: WireOAuthProvider::OpenAi,
                    realm_id: "dev".to_string(),
                    binding_id: "default_openai".to_string(),
                    profile_id: None,
                }),
                code: "provider-code".to_string(),
                state: "missing-state".to_string(),
                redirect_uri: "http://127.0.0.1:0/callback".to_string(),
                host_attempt_handle: None,
                iss: None,
            }),
        )
        .await
        .into_response();

        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
        let body = to_bytes(response.into_body(), usize::MAX).await.unwrap();
        let error: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert!(
            error["error"]
                .as_str()
                .unwrap()
                .contains("auth_method 'api_key'")
        );
    }

    #[derive(Clone, Default)]
    struct CanaryLogBuffer(Arc<std::sync::Mutex<Vec<u8>>>);

    impl std::io::Write for CanaryLogBuffer {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(bytes);
            Ok(bytes.len())
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    async fn rest_json(response: axum::response::Response) -> (StatusCode, serde_json::Value) {
        let status = response.status();
        let body = to_bytes(response.into_body(), usize::MAX).await.unwrap();
        (status, serde_json::from_slice(&body).unwrap())
    }

    /// REST entry point of the MCP OAuth canary (ADR-001 secret-canary requirement):
    /// login, a failed completion and a cancel over `/auth/login/*`, with
    /// every `tracing` event and `log` record captured. Responses are the
    /// host channel; logs must hold none of the attempts' secrets.
    #[tokio::test]
    async fn mcp_oauth_rest_entry_points_keep_secrets_out_of_logs() {
        use meerkat::test_fixtures::mcp_oauth::{
            ISSUED_SECRET_CANARIES, McpOAuthFixture, SUBJECT, follow_authorize_url,
        };
        use tracing_subscriber::util::SubscriberInitExt;

        fn capture_probe() {
            tracing::trace!("REST OAuth log capture is active");
        }

        let logs = CanaryLogBuffer::default();
        let subscriber = |writer: CanaryLogBuffer| {
            tracing_subscriber::fmt()
                .with_max_level(tracing::Level::TRACE)
                .with_ansi(false)
                .with_writer(move || writer.clone())
                .finish()
        };
        // Keep a second dispatch of this concrete subscriber alive when
        // another test thread registers a callsite without a subscriber.
        let _callsite_anchor = tracing::Dispatch::new(subscriber(CanaryLogBuffer::default()));
        let _capture = subscriber(logs.clone()).set_default();
        std::thread::spawn(capture_probe)
            .join()
            .expect("the unsubscribed thread registered the capture probe");
        capture_probe();
        assert_eq!(
            String::from_utf8(logs.0.lock().unwrap().clone())
                .unwrap()
                .matches("REST OAuth log capture is active")
                .count(),
            1,
            "the capture sees its own event after unsubscribed callsite registration"
        );

        let fixture = McpOAuthFixture::spawn().await.unwrap();
        let temp = tempfile::tempdir().unwrap();
        let mut state = AppState::load_from(temp.path().to_path_buf())
            .await
            .unwrap();
        let project = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(project.path().join(".rkat")).unwrap();
        std::fs::write(
            project.path().join(".rkat/mcp.toml"),
            format!(
                "[[servers]]\nname = \"canary\"\nurl = \"{}\"\noauth_account = \"{SUBJECT}\"\n",
                fixture.mcp_url()
            ),
        )
        .unwrap();
        state.context_root = Some(project.path().to_path_buf());
        let mcp = meerkat_contracts::WireMcpAuthTarget {
            server_name: "canary".to_string(),
            server_url: fixture.mcp_url(),
            oauth_account: Some(SUBJECT.to_string()),
            oauth_account_selection: None,
        };
        // REST's host auth service serves the state's realm, so the login
        // attempt is keyed by the realm-scoped target.
        let target = meerkat::McpServerIdentity::from_server_config("canary", fixture.mcp_url())
            .with_expected_account(SUBJECT)
            .unwrap()
            .in_realm(state.realm.clone());
        let identity: meerkat_core::AuthCredentialIdentity =
            target.auth_binding_ref().unwrap().into();
        let mut canaries: Vec<String> = ISSUED_SECRET_CANARIES
            .iter()
            .map(|canary| (*canary).to_owned())
            .collect();
        let admit = |start: &serde_json::Value| {
            let url = start["authorize_url"].as_str().unwrap().to_owned();
            let attempt_state = start["state"].as_str().unwrap().to_owned();
            let challenge = url
                .split("code_challenge=")
                .nth(1)
                .and_then(|rest| rest.split('&').next())
                .unwrap()
                .to_owned();
            let verifier = state
                .runtime_adapter
                .provider_auth_runtime_authority()
                .oauth_flow_authority()
                .admitted_connector_browser_attempt(&attempt_state, &identity)
                .unwrap()
                .expect("admitted")
                .pkce_verifier;
            let secrets = vec![url.clone(), attempt_state.clone(), challenge, verifier];
            (url, attempt_state, secrets)
        };

        // Cancel path.
        let (status, start) = rest_json(
            start_login(
                State(state.clone()),
                Json(LoginStartBody {
                    target: WireLoginTarget::Mcp(WireMcpLoginTarget { mcp: mcp.clone() }),
                    redirect_uri: "http://127.0.0.1:1/mcp/oauth/callback".to_string(),
                }),
            )
            .await
            .into_response(),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{start}");
        let (_, attempt_state, secrets) = admit(&start);
        canaries.extend(secrets);
        let (status, cancelled) = rest_json(
            cancel_login(
                State(state.clone()),
                Json(LoginCancelBody::Mcp(
                    meerkat_contracts::wire::McpLoginCancelParams {
                        mcp: mcp.clone(),
                        state: attempt_state,
                    },
                )),
            )
            .await
            .into_response(),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(cancelled["cancelled"], true);

        // Cancel by the attempt's non-secret reference; a forged one is refused.
        let (status, start) = rest_json(
            start_login(
                State(state.clone()),
                Json(LoginStartBody {
                    target: WireLoginTarget::Mcp(WireMcpLoginTarget { mcp: mcp.clone() }),
                    redirect_uri: "http://127.0.0.1:1/mcp/oauth/callback".to_string(),
                }),
            )
            .await
            .into_response(),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{start}");
        let (_, attempt_state, secrets) = admit(&start);
        canaries.extend(secrets);
        let cancel_by_ref = |attempt_ref: String| {
            cancel_login(
                State(state.clone()),
                Json(LoginCancelBody::McpAttempt(
                    meerkat_contracts::wire::McpLoginCancelAttemptParams {
                        mcp: mcp.clone(),
                        attempt_ref,
                    },
                )),
            )
        };
        let (status, _) = rest_json(
            cancel_by_ref("oauth-action:0000".to_string())
                .await
                .into_response(),
        )
        .await;
        assert_ne!(status, StatusCode::OK, "a forged reference is refused");
        let attempt_ref =
            meerkat_providers::connector_oauth::OAuthBrowserActionRef::project(&attempt_state);
        let (status, cancelled) = rest_json(
            cancel_by_ref(attempt_ref.as_str().to_owned())
                .await
                .into_response(),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{cancelled}");
        assert_eq!(cancelled["cancelled"], true);

        // Error path, then success, both through the host's loopback.
        for fail in [true, false] {
            let binding = meerkat_providers::auth_oauth::bind_loopback_callback(
                meerkat::MCP_OAUTH_CALLBACK_PATH,
            )
            .await
            .unwrap();
            let (status, start) = rest_json(
                start_login(
                    State(state.clone()),
                    Json(LoginStartBody {
                        target: WireLoginTarget::Mcp(WireMcpLoginTarget { mcp: mcp.clone() }),
                        redirect_uri: binding.redirect_url.clone(),
                    }),
                )
                .await
                .into_response(),
            )
            .await;
            assert_eq!(status, StatusCode::OK, "{start}");
            let (url, attempt_state, secrets) = admit(&start);
            canaries.extend(secrets);
            let callback = binding.expect_state(attempt_state);
            follow_authorize_url(&url).await.unwrap();
            let outcome = callback
                .wait(meerkat::MCP_INTERACTIVE_LOGIN_TIMEOUT)
                .await
                .unwrap();
            fixture.fail_token_exchange(fail);
            let (status, completed) = rest_json(
                complete_login(
                    State(state.clone()),
                    Json(LoginCompleteBody {
                        target: WireLoginTarget::Mcp(WireMcpLoginTarget { mcp: mcp.clone() }),
                        code: outcome.code,
                        state: outcome.state,
                        redirect_uri: start["redirect_uri"].as_str().unwrap().to_string(),
                        host_attempt_handle: None,
                        iss: None,
                    }),
                )
                .await
                .into_response(),
            )
            .await;
            if fail {
                assert_ne!(status, StatusCode::OK);
                let rendered = completed.to_string();
                assert!(
                    canaries
                        .iter()
                        .all(|canary| !rendered.contains(canary.as_str())),
                    "a REST error leaked an OAuth secret canary"
                );
            } else {
                assert_eq!(status, StatusCode::OK, "{completed}");
                assert_eq!(
                    completed["account_id"], SUBJECT,
                    "positive control: the login landed"
                );
            }
        }

        let captured = String::from_utf8(logs.0.lock().unwrap().clone()).unwrap();
        assert!(
            captured.contains("MCP OAuth login completed via REST"),
            "positive control: tracing events are captured"
        );
        assert!(
            captured.contains("reqwest"),
            "positive control: log-crate records are captured through the bridge"
        );
        for canary in &canaries {
            assert!(
                !captured.contains(canary.as_str()),
                "REST logs leaked an OAuth secret canary"
            );
        }
    }

    #[tokio::test]
    async fn rest_mcp_login_refuses_unconfigured_or_mismatched_targets_without_network() {
        let temp = tempfile::tempdir().unwrap();
        let mut state = AppState::load_from(temp.path().to_path_buf())
            .await
            .unwrap();
        let project = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(project.path().join(".rkat")).unwrap();
        std::fs::write(
            project.path().join(".rkat/mcp.toml"),
            "[[servers]]\nname = \"glean\"\nurl = \"https://glean.example/mcp\"\noauth_account = \"subject-7\"\n",
        )
        .unwrap();
        state.context_root = Some(project.path().to_path_buf());

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let recorder_url = format!("http://{}/mcp", listener.local_addr().unwrap());
        let hits = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let counter = Arc::clone(&hits);
        tokio::spawn(async move {
            while let Ok((_stream, _)) = listener.accept().await {
                counter.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            }
        });

        for (name, expected) in [("unknown", "is not configured"), ("glean", "different URL")] {
            let mcp = meerkat_contracts::WireMcpAuthTarget {
                server_name: name.to_string(),
                server_url: recorder_url.clone(),
                oauth_account: Some("subject-7".to_string()),
                oauth_account_selection: None,
            };
            let start = start_login(
                State(state.clone()),
                Json(LoginStartBody {
                    target: WireLoginTarget::Mcp(WireMcpLoginTarget { mcp: mcp.clone() }),
                    redirect_uri: "http://127.0.0.1:1/mcp/oauth/callback".to_string(),
                }),
            )
            .await
            .into_response();
            let complete = complete_login(
                State(state.clone()),
                Json(LoginCompleteBody {
                    target: WireLoginTarget::Mcp(WireMcpLoginTarget { mcp }),
                    code: "code".to_string(),
                    state: "state".to_string(),
                    redirect_uri: "http://127.0.0.1:1/mcp/oauth/callback".to_string(),
                    host_attempt_handle: None,
                    iss: None,
                }),
            )
            .await
            .into_response();
            for response in [start, complete] {
                assert_eq!(response.status(), StatusCode::BAD_REQUEST);
                let body = to_bytes(response.into_body(), usize::MAX).await.unwrap();
                let error: serde_json::Value = serde_json::from_slice(&body).unwrap();
                assert!(
                    error["error"].as_str().unwrap().contains(expected),
                    "expected `{expected}`, got {error}"
                );
            }
        }
        tokio::task::yield_now().await;
        assert_eq!(
            hits.load(std::sync::atomic::Ordering::SeqCst),
            0,
            "a refused target must cause no discovery, registration or exchange"
        );
    }

    #[tokio::test]
    async fn rest_login_complete_rejects_oauth_method_with_wrong_backend_before_state_lookup() {
        let temp = tempfile::tempdir().unwrap();
        let state = AppState::load_from(temp.path().to_path_buf())
            .await
            .unwrap();
        state
            .config_runtime
            .set(config_with_openai_oauth_wrong_backend_binding(), None)
            .await
            .unwrap();

        let response = complete_login(
            State(state),
            Json(LoginCompleteBody {
                target: WireLoginTarget::Provider(meerkat_contracts::WireProviderLoginTarget {
                    provider: WireOAuthProvider::OpenAi,
                    realm_id: "dev".to_string(),
                    binding_id: "default_openai".to_string(),
                    profile_id: None,
                }),
                code: "provider-code".to_string(),
                state: "missing-state".to_string(),
                redirect_uri: "http://127.0.0.1:0/callback".to_string(),
                host_attempt_handle: None,
                iss: None,
            }),
        )
        .await
        .into_response();

        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
        let body = to_bytes(response.into_body(), usize::MAX).await.unwrap();
        let error: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert!(
            error["error"]
                .as_str()
                .unwrap()
                .contains("backend_kind 'openai_api'")
        );
    }

    #[tokio::test]
    async fn rest_device_complete_rejects_same_provider_non_oauth_target_before_state_lookup() {
        let temp = tempfile::tempdir().unwrap();
        let state = AppState::load_from(temp.path().to_path_buf())
            .await
            .unwrap();
        state
            .config_runtime
            .set(config_with_google_api_key_binding(), None)
            .await
            .unwrap();

        let response = complete_device_login(
            State(state),
            Json(DeviceCompleteBody {
                provider: WireOAuthProvider::Google,
                device_code: "missing-device-code".to_string(),
                realm_id: "dev".to_string(),
                binding_id: "default_google".to_string(),
                profile_id: None,
            }),
        )
        .await
        .into_response();

        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
        let body = to_bytes(response.into_body(), usize::MAX).await.unwrap();
        let error: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert!(
            error["error"]
                .as_str()
                .unwrap()
                .contains("auth_method 'api_key'")
        );
    }

    #[tokio::test]
    async fn rest_device_complete_rejects_oauth_method_with_wrong_backend_before_state_lookup() {
        let temp = tempfile::tempdir().unwrap();
        let state = AppState::load_from(temp.path().to_path_buf())
            .await
            .unwrap();
        state
            .config_runtime
            .set(config_with_google_oauth_wrong_backend_binding(), None)
            .await
            .unwrap();

        let response = complete_device_login(
            State(state),
            Json(DeviceCompleteBody {
                provider: WireOAuthProvider::Google,
                device_code: "missing-device-code".to_string(),
                realm_id: "dev".to_string(),
                binding_id: "default_google".to_string(),
                profile_id: None,
            }),
        )
        .await
        .into_response();

        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
        let body = to_bytes(response.into_body(), usize::MAX).await.unwrap();
        let error: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert!(
            error["error"]
                .as_str()
                .unwrap()
                .contains("backend_kind 'google_genai'")
        );
    }

    #[tokio::test]
    async fn rest_device_completion_poll_drop_releases_runtime_authority() {
        let temp = tempfile::tempdir().unwrap();
        let state = AppState::load_from(temp.path().to_path_buf())
            .await
            .unwrap();
        state
            .oauth_flow_authority()
            .admit_device_code(
                credential_identity(&managed_auth_binding()),
                meerkat_providers::oauth_flow::OAuthProviderIdentity::GoogleCodeAssist,
                "device-code".to_string(),
                std::time::Duration::from_mins(10),
            )
            .expect("device code admitted");

        let poll = state
            .oauth_flow_authority()
            .begin_device_code_poll(
                "device-code",
                &credential_identity(&managed_auth_binding()),
                meerkat_providers::oauth_flow::OAuthProviderIdentity::GoogleCodeAssist,
            )
            .expect("device completion poll begins");
        assert!(matches!(
            state.oauth_flow_authority().begin_device_code_poll(
                "device-code",
                &credential_identity(&managed_auth_binding()),
                meerkat_providers::oauth_flow::OAuthProviderIdentity::GoogleCodeAssist,
            ),
            Err(OAuthFlowError::LifecycleRejected {
                operation: "begin_oauth_device_poll",
                ..
            })
        ));

        drop(poll);

        state
            .oauth_flow_authority()
            .begin_device_code_poll(
                "device-code",
                &credential_identity(&managed_auth_binding()),
                meerkat_providers::oauth_flow::OAuthProviderIdentity::GoogleCodeAssist,
            )
            .expect("dropped REST completion poll releases runtime authority");
    }

    #[tokio::test]
    async fn rest_device_completion_poll_abort_releases_runtime_authority() {
        let temp = tempfile::tempdir().unwrap();
        let state = AppState::load_from(temp.path().to_path_buf())
            .await
            .unwrap();
        state
            .oauth_flow_authority()
            .admit_device_code(
                credential_identity(&managed_auth_binding()),
                meerkat_providers::oauth_flow::OAuthProviderIdentity::GoogleCodeAssist,
                "device-code".to_string(),
                std::time::Duration::from_mins(10),
            )
            .expect("device code admitted");

        let authority = state.oauth_flow_authority();
        let (begun_tx, begun_rx) = tokio::sync::oneshot::channel();
        let task = tokio::spawn(async move {
            let _poll = authority
                .begin_device_code_poll(
                    "device-code",
                    &credential_identity(&managed_auth_binding()),
                    meerkat_providers::oauth_flow::OAuthProviderIdentity::GoogleCodeAssist,
                )
                .expect("device completion poll begins");
            begun_tx.send(()).expect("signal poll start");
            std::future::pending::<()>().await;
        });
        begun_rx.await.expect("poll lease was acquired");
        assert!(matches!(
            state.oauth_flow_authority().begin_device_code_poll(
                "device-code",
                &credential_identity(&managed_auth_binding()),
                meerkat_providers::oauth_flow::OAuthProviderIdentity::GoogleCodeAssist,
            ),
            Err(OAuthFlowError::LifecycleRejected {
                operation: "begin_oauth_device_poll",
                ..
            })
        ));

        task.abort();
        let _ = task.await;

        state
            .oauth_flow_authority()
            .begin_device_code_poll(
                "device-code",
                &credential_identity(&managed_auth_binding()),
                meerkat_providers::oauth_flow::OAuthProviderIdentity::GoogleCodeAssist,
            )
            .expect("aborted REST completion poll releases runtime authority");
    }

    #[tokio::test]
    async fn rest_token_write_helpers_publish_auth_machine_lifecycle() {
        let store = Arc::new(EphemeralTokenStore::new());
        let auth_lease =
            generated_auth_lease_handle_for_test(Arc::new(RuntimeAuthLeaseHandle::new()));
        let auth_binding = managed_auth_binding_in("rest-token-write-helpers");
        let key = TokenKey::from_auth_binding(&auth_binding);
        let tokens = api_key_tokens();

        save_tokens_and_publish_lifecycle(
            ProviderAuthPersistence::new(store.clone(), test_refresh_coordinator()),
            auth_lease.clone(),
            auth_binding.clone(),
            tokens,
        )
        .await
        .unwrap();

        assert!(store.load(&key).await.unwrap().is_some());
        let snapshot = auth_lease.snapshot(&LeaseKey::from_auth_binding(&auth_binding));
        assert_eq!(snapshot.phase, Some(AuthLeasePhase::Valid));

        clear_tokens_and_publish_lifecycle(
            ProviderAuthPersistence::new(store.clone(), test_refresh_coordinator()),
            auth_lease.clone(),
            auth_binding.clone(),
        )
        .await
        .unwrap();

        assert!(store.load(&key).await.unwrap().is_none());
        let snapshot = auth_lease.snapshot(&LeaseKey::from_auth_binding(&auth_binding));
        assert_eq!(snapshot.phase, None);
        assert_eq!(snapshot.expires_at, None);
    }

    #[tokio::test]
    async fn rest_token_commit_is_single_marked_save() {
        // Acquire-first vault property: exactly one durable write, and that
        // write already carries the lifecycle marker. No unmarked token bytes
        // ever reach the store.
        let store = Arc::new(SaveCountingTokenStore::new());
        let auth_lease =
            generated_auth_lease_handle_for_test(Arc::new(RuntimeAuthLeaseHandle::new()));
        let auth_binding = managed_auth_binding_in("rest-token-single-save");
        let key = TokenKey::from_auth_binding(&auth_binding);

        save_tokens_and_publish_lifecycle(
            ProviderAuthPersistence::new(store.clone(), test_refresh_coordinator()),
            auth_lease.clone(),
            auth_binding.clone(),
            api_key_tokens(),
        )
        .await
        .unwrap();

        assert_eq!(
            store.save_count(),
            1,
            "acquire-first commit must persist the credential in a single marked save"
        );
        let stored = store.load(&key).await.unwrap().unwrap();
        assert!(
            meerkat_core::tokens_lifecycle_published(&stored),
            "the only durable write must already carry the proof-of-acquisition marker"
        );
        let snapshot = auth_lease.snapshot(&LeaseKey::from_auth_binding(&auth_binding));
        assert_eq!(snapshot.phase, Some(AuthLeasePhase::Valid));
    }

    #[tokio::test]
    async fn rest_save_failure_after_acquire_releases_lease() {
        // Acquire-first crash shape: the AuthMachine lease acquisition
        // succeeds, the durable save fails, the surface returns the error and
        // the acquired lease is rolled back — no half-state survives.
        let store = Arc::new(SaveFailingTokenStore);
        let auth_lease =
            generated_auth_lease_handle_for_test(Arc::new(RuntimeAuthLeaseHandle::new()));
        let auth_binding = managed_auth_binding_in("rest-save-failure-release");

        let err = save_tokens_and_publish_lifecycle(
            ProviderAuthPersistence::new(store, test_refresh_coordinator()),
            auth_lease.clone(),
            auth_binding.clone(),
            api_key_tokens(),
        )
        .await
        .unwrap_err();

        assert_eq!(err.0, StatusCode::INTERNAL_SERVER_ERROR);
        assert!(err.1.contains("TokenStore save failed"), "{}", err.1);
        assert!(err.1.contains("acquired lease rolled back"), "{}", err.1);
        let snapshot = auth_lease.snapshot(&LeaseKey::from_auth_binding(&auth_binding));
        assert_eq!(
            snapshot.phase, None,
            "save failure after acquire must release the freshly acquired lease"
        );
        assert!(!snapshot.credential_present);
    }

    #[tokio::test]
    async fn rest_orphan_unmarked_token_is_rejected_on_rehydration() {
        // Orphan-token recovery: a token persisted WITHOUT the durable
        // lifecycle marker (the on-disk shape an interrupted save-then-acquire
        // commit used to leave behind) is dead data — restart rehydration
        // refuses to restore a lease from it.
        let store = Arc::new(EphemeralTokenStore::new());
        let auth_lease =
            generated_auth_lease_handle_for_test(Arc::new(RuntimeAuthLeaseHandle::new()));
        let auth_binding = managed_auth_binding_in("rest-orphan-unmarked");
        let key = TokenKey::from_auth_binding(&auth_binding);
        let orphan = chatgpt_oauth_tokens_with_secret("orphan-access");
        assert!(!meerkat_core::tokens_lifecycle_published(&orphan));
        store
            .save(&meerkat_core::AdmissionGuard::none(), &key, &orphan)
            .await
            .unwrap();

        let restored = meerkat_core::rehydrate_marked_tokens_for_status(
            store.as_ref(),
            &auth_lease,
            &auth_binding,
            PersistedAuthMode::ChatgptOauth,
            chrono::Utc::now(),
        )
        .await
        .unwrap();

        assert!(
            restored.is_none(),
            "unmarked durable tokens must be rejected on rehydration"
        );
        let snapshot = auth_lease.snapshot(&LeaseKey::from_auth_binding(&auth_binding));
        assert_eq!(snapshot.phase, None);
        assert!(!snapshot.credential_present);
    }

    #[tokio::test]
    async fn rest_ready_device_consume_failure_does_not_commit_token() {
        let store = Arc::new(EphemeralTokenStore::new());
        let auth_lease =
            generated_auth_lease_handle_for_test(Arc::new(RuntimeAuthLeaseHandle::new()));
        let auth_binding = managed_auth_binding_in("rest-ready-device-consume");
        let key = TokenKey::from_auth_binding(&auth_binding);
        let registry = meerkat_providers::oauth_flow::OAuthFlowRegistry::new(
            std::time::Duration::from_mins(10),
        );
        registry
            .admit_device_code(
                credential_identity(&auth_binding),
                meerkat_providers::oauth_flow::OAuthProviderIdentity::GoogleCodeAssist,
                "device-code".to_string(),
                std::time::Duration::from_mins(10),
            )
            .expect("device code admitted");
        let poll_lease = registry
            .begin_device_code_poll(
                "device-code",
                &credential_identity(&auth_binding),
                meerkat_providers::oauth_flow::OAuthProviderIdentity::GoogleCodeAssist,
            )
            .expect("device poll lease begins")
            .with_lifecycle(Arc::new(RejectDeviceConsumeLifecycle));

        let err = save_tokens_and_consume_device_flow(
            ProviderAuthPersistence::new(store.clone(), test_refresh_coordinator()),
            auth_lease.clone(),
            auth_binding.clone(),
            api_key_tokens(),
            poll_lease,
        )
        .await
        .unwrap_err();

        assert_eq!(err.0, StatusCode::INTERNAL_SERVER_ERROR);
        assert!(err.1.contains("consume_oauth_device_flow"));
        assert!(store.load(&key).await.unwrap().is_none());
        let snapshot = auth_lease.snapshot(&LeaseKey::from_auth_binding(&auth_binding));
        assert_eq!(snapshot.phase, None);
    }

    #[tokio::test]
    async fn rest_browser_consume_failure_does_not_commit_token() {
        let temp = tempfile::tempdir().unwrap();
        let store = Arc::new(FileTokenStore::new(temp.path().join("tokens")));
        let auth_lease =
            generated_auth_lease_handle_for_test(Arc::new(RuntimeAuthLeaseHandle::new()));
        let auth_binding = managed_auth_binding_in("rest-browser-consume-commit");
        let key = TokenKey::from_auth_binding(&auth_binding);
        let authority: Arc<dyn meerkat_providers::oauth_flow::OAuthFlowAuthority> =
            Arc::new(RejectBrowserConsumeAuthority);

        let err = save_tokens_and_consume_browser_flow(
            ProviderAuthPersistence::new(store.clone(), test_refresh_coordinator()),
            auth_lease.clone(),
            auth_binding.clone(),
            api_key_tokens(),
            OwnedBrowserFlowConsume {
                authority,
                state: "browser-state".to_string(),
                provider: meerkat_providers::oauth_flow::OAuthProviderIdentity::OpenAiChatGpt,
                redirect_uri: "http://127.0.0.1/callback".to_string(),
            },
        )
        .await
        .unwrap_err();

        assert_eq!(err.0, StatusCode::INTERNAL_SERVER_ERROR);
        assert!(err.1.contains("consume_oauth_browser_flow"));
        assert!(store.load(&key).await.unwrap().is_none());
        let snapshot = auth_lease.snapshot(&LeaseKey::from_auth_binding(&auth_binding));
        assert_eq!(snapshot.phase, None);
    }

    #[tokio::test]
    async fn rest_browser_consume_failure_does_not_save_before_durable_claim() {
        let store = Arc::new(SaveCountingTokenStore::new());
        let auth_lease =
            generated_auth_lease_handle_for_test(Arc::new(RuntimeAuthLeaseHandle::new()));
        let auth_binding = managed_auth_binding_in("rest-browser-consume-claim");

        let err = save_tokens_and_consume_browser_flow(
            ProviderAuthPersistence::new(store.clone(), test_refresh_coordinator()),
            auth_lease.clone(),
            auth_binding.clone(),
            api_key_tokens(),
            OwnedBrowserFlowConsume {
                authority: Arc::new(RejectBrowserConsumeAuthority),
                state: "browser-state".to_string(),
                provider: meerkat_providers::oauth_flow::OAuthProviderIdentity::OpenAiChatGpt,
                redirect_uri: "http://127.0.0.1/callback".to_string(),
            },
        )
        .await
        .unwrap_err();

        assert_eq!(err.0, StatusCode::INTERNAL_SERVER_ERROR);
        assert!(err.1.contains("consume_oauth_browser_flow"));
        assert_eq!(
            store.save_count(),
            0,
            "token material must not be saved before winning the durable OAuth consume claim"
        );
        let snapshot = auth_lease.snapshot(&LeaseKey::from_auth_binding(&auth_binding));
        assert_eq!(snapshot.phase, None);
    }

    #[tokio::test]
    async fn rest_raw_registry_browser_success_cannot_commit_tokens() {
        let store = Arc::new(EphemeralTokenStore::new());
        let auth_lease =
            generated_auth_lease_handle_for_test(Arc::new(RuntimeAuthLeaseHandle::new()));
        let auth_binding = managed_auth_binding_in("rest-raw-registry-browser");
        let key = TokenKey::from_auth_binding(&auth_binding);
        let redirect_uri = "http://127.0.0.1/callback";
        let registry = Arc::new(meerkat_providers::oauth_flow::OAuthFlowRegistry::new(
            std::time::Duration::from_mins(10),
        ));
        let state = registry
            .start(
                credential_identity(&auth_binding),
                meerkat_providers::oauth_flow::OAuthBrowserFlowIdentity::from(
                    meerkat_providers::oauth_flow::OAuthProviderIdentity::OpenAiChatGpt,
                ),
                redirect_uri.to_string(),
                "registry-only-verifier".to_string(),
            )
            .expect("raw registry admits browser flow");

        let err = save_tokens_and_consume_browser_flow(
            ProviderAuthPersistence::new(store.clone(), test_refresh_coordinator()),
            auth_lease.clone(),
            auth_binding.clone(),
            api_key_tokens(),
            OwnedBrowserFlowConsume {
                authority: registry.clone(),
                state: state.clone(),
                provider: meerkat_providers::oauth_flow::OAuthProviderIdentity::OpenAiChatGpt,
                redirect_uri: redirect_uri.to_string(),
            },
        )
        .await
        .unwrap_err();

        assert_eq!(err.0, StatusCode::INTERNAL_SERVER_ERROR);
        assert!(err.1.contains("AuthMachine-owned OAuth flow authority"));
        assert!(store.load(&key).await.unwrap().is_none());
        assert_eq!(
            auth_lease
                .snapshot(&LeaseKey::from_auth_binding(&auth_binding))
                .phase,
            None
        );
        registry
            .verify(
                &state,
                &credential_identity(&auth_binding),
                meerkat_providers::oauth_flow::OAuthBrowserFlowIdentity::from(
                    meerkat_providers::oauth_flow::OAuthProviderIdentity::OpenAiChatGpt,
                ),
                redirect_uri,
            )
            .expect("raw registry success path is inert and remains unconsumed");
    }

    #[tokio::test]
    async fn rest_raw_registry_device_success_cannot_commit_tokens() {
        let store = Arc::new(EphemeralTokenStore::new());
        let auth_lease =
            generated_auth_lease_handle_for_test(Arc::new(RuntimeAuthLeaseHandle::new()));
        let auth_binding = managed_auth_binding_in("rest-raw-registry-device");
        let key = TokenKey::from_auth_binding(&auth_binding);
        let registry = meerkat_providers::oauth_flow::OAuthFlowRegistry::new(
            std::time::Duration::from_mins(10),
        );
        registry
            .admit_device_code(
                credential_identity(&auth_binding),
                meerkat_providers::oauth_flow::OAuthProviderIdentity::GoogleCodeAssist,
                "registry-only-device-code".to_string(),
                std::time::Duration::from_mins(10),
            )
            .expect("raw registry admits device flow");
        let poll_lease = registry
            .begin_device_code_poll(
                "registry-only-device-code",
                &credential_identity(&auth_binding),
                meerkat_providers::oauth_flow::OAuthProviderIdentity::GoogleCodeAssist,
            )
            .expect("raw registry begins device poll");

        let err = save_tokens_and_consume_device_flow(
            ProviderAuthPersistence::new(store.clone(), test_refresh_coordinator()),
            auth_lease.clone(),
            auth_binding.clone(),
            api_key_tokens(),
            poll_lease,
        )
        .await
        .unwrap_err();

        assert_eq!(err.0, StatusCode::INTERNAL_SERVER_ERROR);
        assert!(err.1.contains("AuthMachine-owned OAuth device poll lease"));
        assert!(store.load(&key).await.unwrap().is_none());
        assert_eq!(
            auth_lease
                .snapshot(&LeaseKey::from_auth_binding(&auth_binding))
                .phase,
            None
        );
        registry
            .verify_device_code(
                "registry-only-device-code",
                &credential_identity(&auth_binding),
                meerkat_providers::oauth_flow::OAuthProviderIdentity::GoogleCodeAssist,
            )
            .expect("raw registry device success path is inert and remains unconsumed");
    }

    #[tokio::test]
    async fn rest_browser_consume_failure_does_not_reauthorize_stale_previous_tokens() {
        let store = Arc::new(EphemeralTokenStore::new());
        let auth_lease =
            generated_auth_lease_handle_for_test(Arc::new(RuntimeAuthLeaseHandle::new()));
        let auth_binding = managed_auth_binding_in("rest-browser-stale-previous");
        let key = TokenKey::from_auth_binding(&auth_binding);
        let stale = api_key_tokens_with_secret("sk-stale");
        store
            .save(&meerkat_core::AdmissionGuard::none(), &key, &stale)
            .await
            .unwrap();

        let err = save_tokens_and_consume_browser_flow(
            ProviderAuthPersistence::new(store.clone(), test_refresh_coordinator()),
            auth_lease.clone(),
            auth_binding.clone(),
            api_key_tokens_with_secret("sk-new"),
            OwnedBrowserFlowConsume {
                authority: Arc::new(RejectBrowserConsumeAuthority),
                state: "browser-state".to_string(),
                provider: meerkat_providers::oauth_flow::OAuthProviderIdentity::OpenAiChatGpt,
                redirect_uri: "http://127.0.0.1/callback".to_string(),
            },
        )
        .await
        .unwrap_err();

        assert_eq!(err.0, StatusCode::INTERNAL_SERVER_ERROR);
        assert!(err.1.contains("consume_oauth_browser_flow"));
        let stored = store.load(&key).await.unwrap().unwrap();
        assert_eq!(stored.primary_secret.as_deref(), Some("sk-stale"));
        let snapshot = auth_lease.snapshot(&LeaseKey::from_auth_binding(&auth_binding));
        assert_eq!(snapshot.phase, None);
        let projection = meerkat_core::project_published_auth_status(
            chrono::Utc::now(),
            Some(&stored),
            &snapshot,
        );
        assert_eq!(
            projection.phase,
            meerkat_core::AuthStatusPhase::MissingCredential
        );
        assert!(projection.tokens.is_none());
    }

    #[tokio::test]
    async fn rest_stale_previous_rollback_preserves_newer_oauth_flow() {
        let store = Arc::new(EphemeralTokenStore::new());
        let raw_auth_lease = Arc::new(RuntimeAuthLeaseHandle::new());
        let auth_lease = generated_auth_lease_handle_for_test(Arc::clone(&raw_auth_lease));
        let authority = RuntimeOAuthFlowHandle::new_with_auth_lease(
            std::time::Duration::from_mins(10),
            Arc::clone(&raw_auth_lease),
        );
        let auth_binding = managed_auth_binding_in("rest-stale-previous-rollback");
        let key = TokenKey::from_auth_binding(&auth_binding);
        let redirect_uri = "http://127.0.0.1/callback";
        store
            .save(
                &meerkat_core::AdmissionGuard::none(),
                &key,
                &api_key_tokens_with_secret("sk-stale"),
            )
            .await
            .unwrap();
        let mut failed_tokens = api_key_tokens_with_secret("sk-new");
        failed_tokens.expires_at =
            Some(chrono::DateTime::from_timestamp(1_800_000_000, 0).unwrap());
        let commit = save_tokens_and_publish_lifecycle_commit_unlocked(
            store.as_ref(),
            &auth_lease,
            &auth_binding,
            &failed_tokens,
            &meerkat_core::acquire_auth_login_lifecycle_guard(
                &meerkat_core::handles::LeaseKey::from_auth_binding(&auth_binding),
            )
            .await,
        )
        .await
        .unwrap();
        let state = meerkat_providers::oauth_flow::OAuthFlowAuthority::start(
            &authority,
            credential_identity(&auth_binding),
            meerkat_providers::oauth_flow::OAuthBrowserFlowIdentity::from(
                meerkat_providers::oauth_flow::OAuthProviderIdentity::OpenAiChatGpt,
            ),
            redirect_uri.to_string(),
            "new-verifier".to_string(),
        )
        .expect("newer OAuth flow admitted after rollback snapshot");

        rollback_token_commit(store.as_ref(), &auth_lease, &commit)
            .await
            .expect("rollback clears credential lifecycle without clobbering OAuth flow");

        let stored = store.load(&key).await.unwrap().unwrap();
        assert_eq!(stored.primary_secret.as_deref(), Some("sk-stale"));
        let record = meerkat_providers::oauth_flow::OAuthFlowAuthority::verify(
            &authority,
            &state,
            &credential_identity(&auth_binding),
            meerkat_providers::oauth_flow::OAuthBrowserFlowIdentity::from(
                meerkat_providers::oauth_flow::OAuthProviderIdentity::OpenAiChatGpt,
            ),
            redirect_uri,
        )
        .expect("newer OAuth flow remains authoritative");
        assert_eq!(record.pkce_verifier, "new-verifier");
        let snapshot = auth_lease.snapshot(&LeaseKey::from_auth_binding(&auth_binding));
        assert_eq!(snapshot.phase, Some(AuthLeasePhase::ReauthRequired));
        assert_eq!(snapshot.expires_at, None);
        let projection = meerkat_core::project_published_auth_status(
            chrono::Utc::now(),
            Some(&stored),
            &snapshot,
        );
        assert_eq!(
            projection.phase,
            meerkat_core::AuthStatusPhase::MissingCredential
        );
        assert!(projection.tokens.is_none());
    }

    #[tokio::test]
    async fn rest_oauth_only_previous_rollback_does_not_reauthorize_stale_tokens() {
        let store = EphemeralTokenStore::new();
        let raw_auth_lease = Arc::new(RuntimeAuthLeaseHandle::new());
        let auth_lease = generated_auth_lease_handle_for_test(Arc::clone(&raw_auth_lease));
        let authority = RuntimeOAuthFlowHandle::new_with_auth_lease(
            std::time::Duration::from_mins(10),
            Arc::clone(&raw_auth_lease),
        );
        let auth_binding = managed_auth_binding_in("rest-oauth-only-rollback");
        let key = TokenKey::from_auth_binding(&auth_binding);
        let lease_key = LeaseKey::from_auth_binding(&auth_binding);
        let redirect_uri = "http://127.0.0.1/callback";
        store
            .save(
                &meerkat_core::AdmissionGuard::none(),
                &key,
                &api_key_tokens_with_secret("sk-stale"),
            )
            .await
            .unwrap();
        let state = meerkat_providers::oauth_flow::OAuthFlowAuthority::start(
            &authority,
            credential_identity(&auth_binding),
            meerkat_providers::oauth_flow::OAuthBrowserFlowIdentity::from(
                meerkat_providers::oauth_flow::OAuthProviderIdentity::OpenAiChatGpt,
            ),
            redirect_uri.to_string(),
            "existing-flow-verifier".to_string(),
        )
        .expect("existing OAuth flow admitted before rollback snapshot");
        let previous_snapshot = auth_lease.snapshot(&lease_key);
        assert_eq!(
            previous_snapshot.phase,
            Some(AuthLeasePhase::ReauthRequired)
        );
        assert!(!previous_snapshot.credential_present);

        let mut failed_tokens = api_key_tokens_with_secret("sk-new");
        failed_tokens.expires_at =
            Some(chrono::DateTime::from_timestamp(1_800_000_000, 0).unwrap());
        let commit = save_tokens_and_publish_lifecycle_commit_unlocked(
            &store,
            &auth_lease,
            &auth_binding,
            &failed_tokens,
            &meerkat_core::acquire_auth_login_lifecycle_guard(
                &meerkat_core::handles::LeaseKey::from_auth_binding(&auth_binding),
            )
            .await,
        )
        .await
        .unwrap();

        rollback_token_commit(&store, &auth_lease, &commit)
            .await
            .expect("rollback restores token bytes without restoring credential authority");

        let stored = store.load(&key).await.unwrap().unwrap();
        assert_eq!(stored.primary_secret.as_deref(), Some("sk-stale"));
        let record = meerkat_providers::oauth_flow::OAuthFlowAuthority::verify(
            &authority,
            &state,
            &credential_identity(&auth_binding),
            meerkat_providers::oauth_flow::OAuthBrowserFlowIdentity::from(
                meerkat_providers::oauth_flow::OAuthProviderIdentity::OpenAiChatGpt,
            ),
            redirect_uri,
        )
        .expect("existing OAuth flow remains authoritative");
        assert_eq!(record.pkce_verifier, "existing-flow-verifier");
        let snapshot = auth_lease.snapshot(&lease_key);
        assert_eq!(snapshot.phase, Some(AuthLeasePhase::ReauthRequired));
        assert!(!snapshot.credential_present);
        let projection = meerkat_core::project_published_auth_status(
            chrono::Utc::now(),
            Some(&stored),
            &snapshot,
        );
        assert_eq!(
            projection.phase,
            meerkat_core::AuthStatusPhase::MissingCredential
        );
        assert!(projection.tokens.is_none());
    }

    #[tokio::test]
    async fn rest_real_device_consume_failure_releases_credential_lifecycle() {
        let store = Arc::new(EphemeralTokenStore::new());
        let raw_auth_lease = Arc::new(RuntimeAuthLeaseHandle::new());
        let auth_lease = generated_auth_lease_handle_for_test(Arc::clone(&raw_auth_lease));
        let authority = RuntimeOAuthFlowHandle::new_with_auth_lease(
            std::time::Duration::from_mins(10),
            Arc::clone(&raw_auth_lease),
        );
        let auth_binding = managed_auth_binding_in("rest-real-device-consume");
        let key = TokenKey::from_auth_binding(&auth_binding);
        meerkat_providers::oauth_flow::OAuthFlowAuthority::admit_device_code(
            &authority,
            credential_identity(&auth_binding),
            meerkat_providers::oauth_flow::OAuthProviderIdentity::GoogleCodeAssist,
            "device-code".to_string(),
            std::time::Duration::from_mins(10),
        )
        .expect("device flow admitted by runtime authority");
        let poll_lease = meerkat_providers::oauth_flow::OAuthFlowAuthority::begin_device_code_poll(
            &authority,
            "device-code",
            &credential_identity(&auth_binding),
            meerkat_providers::oauth_flow::OAuthProviderIdentity::GoogleCodeAssist,
        )
        .expect("device poll lease begins through runtime authority");
        meerkat_providers::oauth_flow::OAuthDevicePollLifecycle::expire_device_flow(
            raw_auth_lease.as_ref(),
            &credential_identity(&auth_binding),
            "device-code",
        )
        .expect("test removes the AuthMachine flow membership");

        let err = save_tokens_and_consume_device_flow(
            ProviderAuthPersistence::new(store.clone(), test_refresh_coordinator()),
            auth_lease.clone(),
            auth_binding.clone(),
            api_key_tokens(),
            poll_lease,
        )
        .await
        .unwrap_err();

        assert_eq!(err.0, StatusCode::INTERNAL_SERVER_ERROR);
        assert!(err.1.contains("consume_oauth_device_flow"));
        assert!(store.load(&key).await.unwrap().is_none());
        let snapshot = auth_lease.snapshot(&LeaseKey::from_auth_binding(&auth_binding));
        assert_eq!(snapshot.phase, None);
    }

    #[tokio::test]
    async fn rest_real_browser_missing_consume_releases_credential_lifecycle() {
        let store = Arc::new(EphemeralTokenStore::new());
        let raw_auth_lease = Arc::new(RuntimeAuthLeaseHandle::new());
        let auth_lease = generated_auth_lease_handle_for_test(Arc::clone(&raw_auth_lease));
        let authority = Arc::new(RuntimeOAuthFlowHandle::new_with_auth_lease(
            std::time::Duration::from_mins(10),
            Arc::clone(&raw_auth_lease),
        ));
        let auth_binding = managed_auth_binding_in("rest-real-browser-missing");
        let key = TokenKey::from_auth_binding(&auth_binding);
        let redirect_uri = "http://127.0.0.1/callback";
        let state = meerkat_providers::oauth_flow::OAuthFlowAuthority::start(
            authority.as_ref(),
            credential_identity(&auth_binding),
            meerkat_providers::oauth_flow::OAuthBrowserFlowIdentity::from(
                meerkat_providers::oauth_flow::OAuthProviderIdentity::OpenAiChatGpt,
            ),
            redirect_uri.to_string(),
            "verifier".to_string(),
        )
        .expect("browser flow admitted by runtime authority");
        meerkat_providers::oauth_flow::OAuthFlowAuthority::verify(
            authority.as_ref(),
            &state,
            &credential_identity(&auth_binding),
            meerkat_providers::oauth_flow::OAuthBrowserFlowIdentity::from(
                meerkat_providers::oauth_flow::OAuthProviderIdentity::OpenAiChatGpt,
            ),
            redirect_uri,
        )
        .expect("browser flow verifies through runtime authority");
        meerkat_providers::oauth_flow::OAuthFlowAuthority::consume(
            authority.as_ref(),
            &state,
            &credential_identity(&auth_binding),
            meerkat_providers::oauth_flow::OAuthBrowserFlowCompletion::from(
                meerkat_providers::oauth_flow::OAuthProviderIdentity::OpenAiChatGpt,
            ),
            redirect_uri,
        )
        .expect("test pre-consumes the browser flow");

        let err = save_tokens_and_consume_browser_flow(
            ProviderAuthPersistence::new(store.clone(), test_refresh_coordinator()),
            auth_lease.clone(),
            auth_binding.clone(),
            api_key_tokens(),
            OwnedBrowserFlowConsume {
                authority,
                state: state.clone(),
                provider: meerkat_providers::oauth_flow::OAuthProviderIdentity::OpenAiChatGpt,
                redirect_uri: redirect_uri.to_string(),
            },
        )
        .await
        .unwrap_err();

        assert_eq!(err.0, StatusCode::INTERNAL_SERVER_ERROR);
        assert!(err.1.contains("oauth state terminal consume failed"));
        assert!(err.1.contains("oauth state is missing or expired"));
        assert!(store.load(&key).await.unwrap().is_none());
        let snapshot = auth_lease.snapshot(&LeaseKey::from_auth_binding(&auth_binding));
        assert_eq!(snapshot.phase, None);
    }

    #[tokio::test]
    async fn rest_terminal_consume_failure_preserves_other_browser_flow() {
        let store = Arc::new(EphemeralTokenStore::new());
        let raw_auth_lease = Arc::new(RuntimeAuthLeaseHandle::new());
        let auth_lease = generated_auth_lease_handle_for_test(Arc::clone(&raw_auth_lease));
        let authority = Arc::new(RuntimeOAuthFlowHandle::new_with_auth_lease(
            std::time::Duration::from_mins(10),
            Arc::clone(&raw_auth_lease),
        ));
        let auth_binding = managed_auth_binding_in("rest-terminal-consume");
        let key = TokenKey::from_auth_binding(&auth_binding);
        let redirect_uri = "http://127.0.0.1/callback";
        let old_state = meerkat_providers::oauth_flow::OAuthFlowAuthority::start(
            authority.as_ref(),
            credential_identity(&auth_binding),
            meerkat_providers::oauth_flow::OAuthBrowserFlowIdentity::from(
                meerkat_providers::oauth_flow::OAuthProviderIdentity::OpenAiChatGpt,
            ),
            redirect_uri.to_string(),
            "old-verifier".to_string(),
        )
        .expect("old browser flow admitted");
        let new_state = meerkat_providers::oauth_flow::OAuthFlowAuthority::start(
            authority.as_ref(),
            credential_identity(&auth_binding),
            meerkat_providers::oauth_flow::OAuthBrowserFlowIdentity::from(
                meerkat_providers::oauth_flow::OAuthProviderIdentity::OpenAiChatGpt,
            ),
            redirect_uri.to_string(),
            "new-verifier".to_string(),
        )
        .expect("new browser flow admitted");
        let rejecting: Arc<dyn meerkat_providers::oauth_flow::OAuthFlowAuthority> =
            Arc::new(RejectBrowserConsumeAuthority);

        let err = save_tokens_and_consume_browser_flow(
            ProviderAuthPersistence::new(store.clone(), test_refresh_coordinator()),
            auth_lease.clone(),
            auth_binding.clone(),
            api_key_tokens(),
            OwnedBrowserFlowConsume {
                authority: rejecting,
                state: old_state.clone(),
                provider: meerkat_providers::oauth_flow::OAuthProviderIdentity::OpenAiChatGpt,
                redirect_uri: redirect_uri.to_string(),
            },
        )
        .await
        .unwrap_err();

        assert_eq!(err.0, StatusCode::INTERNAL_SERVER_ERROR);
        assert!(err.1.contains("consume_oauth_browser_flow"));
        assert!(store.load(&key).await.unwrap().is_none());
        let snapshot = auth_lease.snapshot(&LeaseKey::from_auth_binding(&auth_binding));
        assert_eq!(snapshot.phase, Some(AuthLeasePhase::ReauthRequired));
        let record = meerkat_providers::oauth_flow::OAuthFlowAuthority::verify(
            authority.as_ref(),
            &new_state,
            &credential_identity(&auth_binding),
            meerkat_providers::oauth_flow::OAuthBrowserFlowIdentity::from(
                meerkat_providers::oauth_flow::OAuthProviderIdentity::OpenAiChatGpt,
            ),
            redirect_uri,
        )
        .expect("rollback preserves other admitted browser flow");
        assert_eq!(record.pkce_verifier, "new-verifier");
        let snapshot = auth_lease.snapshot(&LeaseKey::from_auth_binding(&auth_binding));
        assert_eq!(snapshot.phase, Some(AuthLeasePhase::ReauthRequired));
    }

    #[tokio::test]
    async fn rest_auth_status_hides_stale_token_without_auth_machine_lifecycle() {
        let realm = "rest-status-stale-token";
        let temp = tempfile::tempdir().unwrap();
        let mut state = AppState::load_from(temp.path().to_path_buf())
            .await
            .unwrap();
        install_ephemeral_auth_state(&mut state);
        state
            .config_runtime
            .set(
                in_own_realm(config_with_openai_managed_store_binding(), realm),
                None,
            )
            .await
            .unwrap();
        let auth_binding = AuthBindingRef {
            realm: RealmId::parse(realm).unwrap(),
            binding: BindingId::parse("default_openai").unwrap(),
            profile: None,
            origin: meerkat_core::connection::BindingOrigin::Configured,
        };
        state
            .token_store()
            .save(
                &meerkat_core::AdmissionGuard::none(),
                &TokenKey::from_auth_binding(&auth_binding),
                &PersistedTokens {
                    auth_mode: PersistedAuthMode::ApiKey,
                    primary_secret: Some("sk-stale".into()),
                    refresh_token: Some("refresh-stale".into()),
                    id_token: None,
                    expires_at: Some(chrono::DateTime::from_timestamp(1_800_000_000, 0).unwrap()),
                    last_refresh: Some(chrono::DateTime::from_timestamp(1_700_000_000, 0).unwrap()),
                    scopes: Vec::new(),
                    account_id: Some("acct-stale".into()),
                    metadata: serde_json::Value::Null,
                },
            )
            .await
            .unwrap();

        let detail = auth_status_detail(
            get_auth_status(
                State(state),
                Path(BindingId::parse("default_openai").unwrap()),
                Query(RealmQuery {
                    realm_id: RealmId::parse(realm).unwrap(),
                    profile_id: None,
                }),
            )
            .await,
        )
        .await;

        assert_eq!(
            detail.credential_observation, None,
            "the status read was answered, not refused with the owner busy"
        );
        assert_eq!(
            detail.state,
            meerkat_core::AuthStatusPhase::MissingCredential
        );
        assert_eq!(detail.expires_at, None);
        assert_eq!(detail.last_refresh_at, None);
        assert_eq!(detail.account_id, None);
        assert!(!detail.has_refresh_token);
    }

    #[tokio::test]
    async fn rest_auth_status_rehydrates_marked_oauth_token_after_restart() {
        let realm = "rest-status-rehydrate";
        let temp = tempfile::tempdir().unwrap();
        let mut state = AppState::load_from(temp.path().to_path_buf())
            .await
            .unwrap();
        install_ephemeral_auth_state(&mut state);
        state
            .config_runtime
            .set(
                in_own_realm(
                    config_with_openai_oauth_binding(CredentialSourceSpec::ManagedStore),
                    realm,
                ),
                None,
            )
            .await
            .unwrap();
        let auth_binding = openai_auth_binding_in(realm);
        let lease_key = LeaseKey::from_auth_binding(&auth_binding);
        let tokens = chatgpt_oauth_tokens_with_secret("fresh-chatgpt-access");
        state
            .token_store()
            .save(
                &meerkat_core::AdmissionGuard::none(),
                &TokenKey::from_auth_binding(&auth_binding),
                &mark_tokens_lifecycle_published_for_test(&tokens, &auth_binding),
            )
            .await
            .unwrap();

        let detail = auth_status_detail(
            get_auth_status(
                State(state.clone()),
                Path(BindingId::parse("default_openai").unwrap()),
                Query(RealmQuery {
                    realm_id: RealmId::parse(realm).unwrap(),
                    profile_id: None,
                }),
            )
            .await,
        )
        .await;

        assert_eq!(
            detail.credential_observation, None,
            "the status read was answered, not refused with the owner busy"
        );
        assert_eq!(detail.state, meerkat_core::AuthStatusPhase::Valid);
        assert!(detail.expires_at.is_some());
        assert_eq!(detail.account_id.as_deref(), Some("acct-1"));
        assert!(detail.has_refresh_token);
        let snapshot = state.auth_lease.snapshot(&lease_key);
        assert_eq!(snapshot.phase, Some(AuthLeasePhase::Valid));
        assert!(snapshot.credential_present);
    }

    #[tokio::test]
    async fn rest_auth_status_reports_lease_phase_when_token_is_missing() {
        let temp = tempfile::tempdir().unwrap();
        let mut state = AppState::load_from(temp.path().to_path_buf())
            .await
            .unwrap();
        install_ephemeral_auth_state(&mut state);
        state
            .config_runtime
            .set(config_with_openai_managed_store_binding(), None)
            .await
            .unwrap();
        let auth_binding = AuthBindingRef {
            realm: RealmId::parse("dev").unwrap(),
            binding: BindingId::parse("default_openai").unwrap(),
            profile: None,
            origin: meerkat_core::connection::BindingOrigin::Configured,
        };
        let lease_key = LeaseKey::from_auth_binding(&auth_binding);
        let now = chrono::Utc::now().timestamp() as u64;
        let bindings = state
            .runtime_adapter
            .prepare_bindings(meerkat_core::SessionId::new())
            .await
            .unwrap();
        bindings
            .auth_lease()
            .acquire_lease(&lease_key, now + 3600)
            .unwrap();

        let detail = auth_status_detail(
            get_auth_status(
                State(state),
                Path(BindingId::parse("default_openai").unwrap()),
                Query(RealmQuery {
                    realm_id: RealmId::parse("dev").unwrap(),
                    profile_id: None,
                }),
            )
            .await,
        )
        .await;

        assert_eq!(detail.state, meerkat_core::AuthStatusPhase::Valid);
        assert!(detail.expires_at.is_some());
        assert!(!detail.has_refresh_token);
    }

    #[tokio::test]
    async fn rest_auth_status_hides_wrong_mode_token_without_hiding_lifecycle() {
        let temp = tempfile::tempdir().unwrap();
        let mut state = AppState::load_from(temp.path().to_path_buf())
            .await
            .unwrap();
        install_ephemeral_auth_state(&mut state);
        state
            .config_runtime
            .set(
                config_with_openai_oauth_binding(CredentialSourceSpec::ManagedStore),
                None,
            )
            .await
            .unwrap();
        let auth_binding = openai_auth_binding();
        let lease_key = LeaseKey::from_auth_binding(&auth_binding);
        let now = chrono::Utc::now().timestamp() as u64;
        state
            .token_store()
            .save(
                &meerkat_core::AdmissionGuard::none(),
                &TokenKey::from_auth_binding(&auth_binding),
                &PersistedTokens::api_key("sk-stale-api-key"),
            )
            .await
            .unwrap();
        let bindings = state
            .runtime_adapter
            .prepare_bindings(meerkat_core::SessionId::new())
            .await
            .unwrap();
        bindings
            .auth_lease()
            .acquire_lease(&lease_key, now + 3600)
            .unwrap();

        let detail = auth_status_detail(
            get_auth_status(
                State(state),
                Path(BindingId::parse("default_openai").unwrap()),
                Query(RealmQuery {
                    realm_id: RealmId::parse("dev").unwrap(),
                    profile_id: None,
                }),
            )
            .await,
        )
        .await;

        assert_eq!(detail.state, meerkat_core::AuthStatusPhase::Valid);
        assert!(detail.expires_at.is_some());
        assert_eq!(detail.last_refresh_at, None);
        assert_eq!(detail.account_id, None);
        assert!(!detail.has_refresh_token);
    }

    #[tokio::test]
    async fn rest_auth_status_hides_wrong_source_oauth_token_without_hiding_lifecycle() {
        let temp = tempfile::tempdir().unwrap();
        let mut state = AppState::load_from(temp.path().to_path_buf())
            .await
            .unwrap();
        install_ephemeral_auth_state(&mut state);
        state
            .config_runtime
            .set(
                config_with_openai_oauth_binding(CredentialSourceSpec::ExternalResolver {
                    handle: "external-chatgpt".into(),
                }),
                None,
            )
            .await
            .unwrap();
        let auth_binding = openai_auth_binding();
        let lease_key = LeaseKey::from_auth_binding(&auth_binding);
        let now = chrono::Utc::now().timestamp() as u64;
        state
            .token_store()
            .save(
                &meerkat_core::AdmissionGuard::none(),
                &TokenKey::from_auth_binding(&auth_binding),
                &PersistedTokens {
                    auth_mode: PersistedAuthMode::ChatgptOauth,
                    primary_secret: Some("fresh-chatgpt-access".into()),
                    refresh_token: Some("rt".into()),
                    id_token: None,
                    expires_at: Some(chrono::Utc::now() + chrono::Duration::hours(1)),
                    last_refresh: Some(chrono::Utc::now()),
                    scopes: Vec::new(),
                    account_id: Some("acct-stale".into()),
                    metadata: serde_json::Value::Null,
                },
            )
            .await
            .unwrap();
        let bindings = state
            .runtime_adapter
            .prepare_bindings(meerkat_core::SessionId::new())
            .await
            .unwrap();
        bindings
            .auth_lease()
            .acquire_lease(&lease_key, now + 3600)
            .unwrap();

        let detail = auth_status_detail(
            get_auth_status(
                State(state),
                Path(BindingId::parse("default_openai").unwrap()),
                Query(RealmQuery {
                    realm_id: RealmId::parse("dev").unwrap(),
                    profile_id: None,
                }),
            )
            .await,
        )
        .await;

        assert_eq!(detail.state, meerkat_core::AuthStatusPhase::Valid);
        assert!(detail.expires_at.is_some());
        assert_eq!(detail.last_refresh_at, None);
        assert_eq!(detail.account_id, None);
        assert!(!detail.has_refresh_token);
    }

    #[tokio::test]
    async fn rest_auth_status_ignores_stale_token_for_non_persisted_source_without_hiding_lifecycle()
     {
        let temp = tempfile::tempdir().unwrap();
        let mut state = AppState::load_from(temp.path().to_path_buf())
            .await
            .unwrap();
        install_ephemeral_auth_state(&mut state);
        state
            .config_runtime
            .set(config_with_openai_external_authorizer_binding(), None)
            .await
            .unwrap();
        let auth_binding = openai_auth_binding();
        let lease_key = LeaseKey::from_auth_binding(&auth_binding);
        let now = chrono::Utc::now().timestamp() as u64;
        state
            .token_store()
            .save(
                &meerkat_core::AdmissionGuard::none(),
                &TokenKey::from_auth_binding(&auth_binding),
                &PersistedTokens {
                    auth_mode: PersistedAuthMode::ApiKey,
                    primary_secret: Some("sk-stale".into()),
                    refresh_token: Some("refresh-stale".into()),
                    id_token: None,
                    expires_at: Some(chrono::Utc::now() + chrono::Duration::hours(1)),
                    last_refresh: Some(chrono::Utc::now()),
                    scopes: Vec::new(),
                    account_id: Some("acct-stale".into()),
                    metadata: serde_json::Value::Null,
                },
            )
            .await
            .unwrap();
        let bindings = state
            .runtime_adapter
            .prepare_bindings(meerkat_core::SessionId::new())
            .await
            .unwrap();
        bindings
            .auth_lease()
            .acquire_lease(&lease_key, now + 3600)
            .unwrap();

        let detail = auth_status_detail(
            get_auth_status(
                State(state),
                Path(BindingId::parse("default_openai").unwrap()),
                Query(RealmQuery {
                    realm_id: RealmId::parse("dev").unwrap(),
                    profile_id: None,
                }),
            )
            .await,
        )
        .await;

        assert_eq!(detail.state, meerkat_core::AuthStatusPhase::Valid);
        assert!(detail.expires_at.is_some());
        assert_eq!(detail.last_refresh_at, None);
        assert_eq!(detail.account_id, None);
        assert!(!detail.has_refresh_token);
    }

    /// A store whose plain reads (an interactive mutation reads through them)
    /// park until released, counting every read and every status observation.
    struct ParkedReadTokenStore {
        inner: meerkat_providers::auth_store::EphemeralTokenStore,
        reads: std::sync::atomic::AtomicUsize,
        observations: std::sync::atomic::AtomicUsize,
        entered: tokio::sync::Notify,
        release: tokio::sync::Semaphore,
    }

    impl ParkedReadTokenStore {
        fn new() -> Self {
            Self {
                inner: meerkat_providers::auth_store::EphemeralTokenStore::new(),
                reads: std::sync::atomic::AtomicUsize::new(0),
                observations: std::sync::atomic::AtomicUsize::new(0),
                entered: tokio::sync::Notify::new(),
                release: tokio::sync::Semaphore::new(0),
            }
        }
    }

    #[async_trait::async_trait]
    impl meerkat_providers::auth_store::TokenStore for ParkedReadTokenStore {
        async fn load(
            &self,
            key: &meerkat_providers::auth_store::TokenKey,
        ) -> Result<
            Option<meerkat_providers::auth_store::PersistedTokens>,
            meerkat_providers::auth_store::TokenStoreError,
        > {
            self.reads.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            self.entered.notify_one();
            let _permit = self.release.acquire().await;
            self.inner.load(key).await
        }

        async fn save(
            &self,
            fence: &meerkat_core::AdmissionGuard,
            key: &meerkat_providers::auth_store::TokenKey,
            tokens: &meerkat_providers::auth_store::PersistedTokens,
        ) -> Result<(), meerkat_providers::auth_store::TokenStoreError> {
            self.inner.save(fence, key, tokens).await
        }

        async fn clear(
            &self,
            fence: &meerkat_core::AdmissionGuard,
            key: &meerkat_providers::auth_store::TokenKey,
        ) -> Result<(), meerkat_providers::auth_store::TokenStoreError> {
            self.inner.clear(fence, key).await
        }

        async fn list(
            &self,
        ) -> Result<
            Vec<meerkat_providers::auth_store::TokenKey>,
            meerkat_providers::auth_store::TokenStoreError,
        > {
            self.inner.list().await
        }

        fn backend_name(&self) -> &'static str {
            "parked_read"
        }

        async fn observe_status(
            &self,
            key: &meerkat_providers::auth_store::TokenKey,
        ) -> Result<
            meerkat_providers::auth_store::TokenStoreObservation,
            meerkat_providers::auth_store::TokenStoreError,
        > {
            self.observations
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            self.inner.observe_status(key).await
        }
    }

    /// T1 at the public REST status entry: an interactive save holds the
    /// actual lifecycle guard while its durable read is in flight. Status
    /// answers at once that the owner is busy, and reads nothing.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn rest_auth_status_with_the_owner_busy_answers_at_once_without_reading() {
        let temp = tempfile::tempdir().unwrap();
        let mut state = AppState::load_from(temp.path().to_path_buf())
            .await
            .unwrap();
        install_ephemeral_auth_state(&mut state);
        let store = Arc::new(ParkedReadTokenStore::new());
        state.provider_auth_persistence =
            ProviderAuthPersistence::new(store.clone(), Arc::new(InMemoryCoordinator::new()));
        // Its own realm: the lifecycle owner registry is process wide.
        let mut config = config_with_openai_managed_store_binding();
        let section = config.realm.remove("dev").unwrap();
        config.realm.insert("t1-rest".into(), section);
        state.config_runtime.set(config, None).await.unwrap();
        let auth_binding = AuthBindingRef {
            realm: RealmId::parse("t1-rest").unwrap(),
            binding: BindingId::parse("default_openai").unwrap(),
            profile: None,
            origin: meerkat_core::connection::BindingOrigin::Configured,
        };
        let save = save_tokens_and_publish_lifecycle(
            state.provider_auth_persistence.clone(),
            state.auth_lease.clone(),
            auth_binding,
            api_key_tokens(),
        );
        tokio::pin!(save);
        tokio::select! {
            _ = &mut save => panic!("the save cannot finish while its read is parked"),
            () = store.entered.notified() => {}
        }

        let response = tokio::time::timeout(
            std::time::Duration::from_secs(2),
            get_auth_status(
                State(state.clone()),
                Path(BindingId::parse("default_openai").unwrap()),
                Query(RealmQuery {
                    realm_id: RealmId::parse("t1-rest").unwrap(),
                    profile_id: None,
                }),
            ),
        )
        .await
        .expect("status answers at once, without waiting for the interactive save");

        let detail = auth_status_detail(response).await;
        assert_eq!(
            detail.credential_observation,
            Some(meerkat_core::CredentialObservation::OwnerBusy)
        );
        assert_eq!(
            store.observations.load(std::sync::atomic::Ordering::SeqCst),
            0,
            "status read nothing"
        );
        assert_eq!(
            store.reads.load(std::sync::atomic::Ordering::SeqCst),
            1,
            "only the interactive save read the store"
        );
        store.release.add_permits(1);
        assert!(save.await.is_ok(), "the interactive save completes");
    }

    #[tokio::test]
    async fn rest_auth_status_fails_closed_when_token_load_fails() {
        let temp = tempfile::tempdir().unwrap();
        let mut state = AppState::load_from(temp.path().to_path_buf())
            .await
            .unwrap();
        install_ephemeral_auth_state(&mut state);
        state.provider_auth_persistence = ProviderAuthPersistence::new(
            Arc::new(LoadFailingTokenStore),
            Arc::new(InMemoryCoordinator::new()),
        );
        state
            .config_runtime
            .set(config_with_openai_managed_store_binding(), None)
            .await
            .unwrap();
        let auth_binding = AuthBindingRef {
            realm: RealmId::parse("dev").unwrap(),
            binding: BindingId::parse("default_openai").unwrap(),
            profile: None,
            origin: meerkat_core::connection::BindingOrigin::Configured,
        };
        let lease_key = LeaseKey::from_auth_binding(&auth_binding);
        let now = chrono::Utc::now().timestamp() as u64;
        let bindings = state
            .runtime_adapter
            .prepare_bindings(meerkat_core::SessionId::new())
            .await
            .unwrap();
        bindings
            .auth_lease()
            .acquire_lease(&lease_key, now + 3600)
            .unwrap();

        let response = get_auth_status(
            State(state),
            Path(BindingId::parse("default_openai").unwrap()),
            Query(RealmQuery {
                realm_id: RealmId::parse("dev").unwrap(),
                profile_id: None,
            }),
        )
        .await
        .into_response();

        // A token-store load fault is auth truth the surface cannot vouch
        // for: it must propagate as a typed failure, never be laundered into
        // a lease-phase success.
        assert_eq!(response.status(), StatusCode::INTERNAL_SERVER_ERROR);
        let body = to_bytes(response.into_body(), usize::MAX).await.unwrap();
        let body = String::from_utf8(body.to_vec()).unwrap();
        assert!(
            body.contains("TokenStore load failed"),
            "error body must carry the token-store fault, got: {body}"
        );
    }

    #[tokio::test]
    async fn rest_auth_status_observes_session_runtime_binding_lifecycle() {
        let temp = tempfile::tempdir().unwrap();
        let mut state = AppState::load_from(temp.path().to_path_buf())
            .await
            .unwrap();
        install_ephemeral_auth_state(&mut state);
        state
            .config_runtime
            .set(config_with_openai_managed_store_binding(), None)
            .await
            .unwrap();
        let auth_binding = AuthBindingRef {
            realm: RealmId::parse("dev").unwrap(),
            binding: BindingId::parse("default_openai").unwrap(),
            profile: None,
            origin: meerkat_core::connection::BindingOrigin::Configured,
        };
        let lease_key = LeaseKey::from_auth_binding(&auth_binding);
        let now = chrono::Utc::now().timestamp() as u64;
        let query = || RealmQuery {
            realm_id: RealmId::parse("dev").unwrap(),
            profile_id: None,
        };
        let binding_id = || BindingId::parse("default_openai").unwrap();
        state
            .token_store()
            .save(
                &meerkat_core::AdmissionGuard::none(),
                &TokenKey::from_auth_binding(&auth_binding),
                &PersistedTokens::api_key("sk-live"),
            )
            .await
            .unwrap();

        let bindings = state
            .runtime_adapter
            .prepare_bindings(meerkat_core::SessionId::new())
            .await
            .unwrap();
        bindings
            .auth_lease()
            .acquire_lease(&lease_key, now + 3600)
            .unwrap();
        let detail = auth_status_detail(
            get_auth_status(State(state.clone()), Path(binding_id()), Query(query())).await,
        )
        .await;
        assert_eq!(detail.state, meerkat_core::AuthStatusPhase::Valid);

        let bindings = state
            .runtime_adapter
            .prepare_bindings(meerkat_core::SessionId::new())
            .await
            .unwrap();
        bindings.auth_lease().begin_refresh(&lease_key).unwrap();
        let detail = auth_status_detail(
            get_auth_status(State(state.clone()), Path(binding_id()), Query(query())).await,
        )
        .await;
        assert_eq!(detail.state, meerkat_core::AuthStatusPhase::Expiring);

        bindings
            .auth_lease()
            .complete_refresh(&lease_key, now + 7200, now)
            .unwrap();
        bindings
            .auth_lease()
            .mark_reauth_required(&lease_key)
            .unwrap();
        let detail = auth_status_detail(
            get_auth_status(State(state), Path(binding_id()), Query(query())).await,
        )
        .await;
        assert_eq!(detail.state, meerkat_core::AuthStatusPhase::ReauthRequired);
    }

    #[test]
    fn login_complete_body_requires_explicit_identity() {
        let err = serde_json::from_value::<LoginCompleteBody>(serde_json::json!({
            "provider": "anthropic",
            "code": "code",
            "state": "state",
            "redirect_uri": "http://127.0.0.1:0/callback"
        }))
        .unwrap_err();

        assert!(err.to_string().contains("realm_id"));
    }

    #[test]
    fn device_complete_body_requires_explicit_identity() {
        let err = serde_json::from_value::<DeviceCompleteBody>(serde_json::json!({
            "provider": "anthropic",
            "device_code": "device-code"
        }))
        .unwrap_err();

        assert!(err.to_string().contains("realm_id"));
    }
}
#[cfg(test)]
fn credential_identity(binding: &AuthBindingRef) -> meerkat_core::AuthCredentialIdentity {
    meerkat_core::AuthCredentialIdentity::from_auth_binding(binding)
}
