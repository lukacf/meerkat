//! `config/*` method handlers.

use std::sync::Arc;

use serde_json::value::RawValue;

use meerkat_core::config::{Config, ConfigDelta};
use meerkat_core::{
    ConfigEnvelope, ConfigEnvelopePolicy, ConfigRuntime, ConfigRuntimeError, ConfigSnapshot,
    ConfigStore,
};

// R3-2-4 (P1+P2): symmetric gate for live-channel propagation. See the
// helper's doc-comment for the exact field set consulted by the
// propagate body. `config/set` and `config/patch` both gate on this;
// `config/set` previously did not propagate at all (P2 under-apply),
// `config/patch` previously propagated unconditionally (P1 over-apply).
use meerkat::session_runtime::live_orchestration::{
    LiveChannelCloseFailure, LiveChannelRefreshFailure, LiveConfigPropagationReport,
    LiveHotSwapSkipReason, should_fire_live_propagation,
};
use meerkat_contracts::wire::{
    ConfigWriteResult, WireConfigWriteRefusal, WireLiveChannelCloseFailure,
    WireLiveChannelRefreshFailure, WireLiveCloseFailure, WireLiveConfigPropagationReport,
    WireLiveHotSwapSkip, WireLiveHotSwapSkipReason, WireLiveRefreshFailure, WireLiveSwapFailure,
};

use crate::error;
use crate::protocol::{RpcId, RpcResponse};
use crate::session_runtime::SessionRuntime;

/// Parameters for `config/set` / `config/patch` — canonical wire contracts
/// from `meerkat-contracts` (K20); the names match the generated RPC catalog
/// descriptors and the emitted schemas.
pub use meerkat_contracts::wire::{ConfigPatchParams, ConfigSetParams};

fn config_envelope(snapshot: ConfigSnapshot) -> ConfigEnvelope {
    ConfigEnvelope::from_snapshot(snapshot, ConfigEnvelopePolicy::Diagnostic)
}

/// Project the typed live-channel propagation report into its generated wire
/// twin so `config/set` and `config/patch` responses carry the propagation
/// outcome instead of laundering per-channel faults into `tracing::warn!`
/// while the RPC reports an unqualified success.
fn wire_live_propagation_report(
    report: &LiveConfigPropagationReport,
) -> WireLiveConfigPropagationReport {
    WireLiveConfigPropagationReport {
        clean: report.is_clean(),
        swapped: report.swapped.iter().map(ToString::to_string).collect(),
        skipped: report
            .skipped
            .iter()
            .map(|(session_id, reason)| WireLiveHotSwapSkip {
                session_id: session_id.to_string(),
                reason: match reason {
                    LiveHotSwapSkipReason::NoOpOrOverride => {
                        WireLiveHotSwapSkipReason::NoOpOrOverride
                    }
                    LiveHotSwapSkipReason::IdentityLookupFailed(error) => {
                        WireLiveHotSwapSkipReason::IdentityLookupFailed {
                            error: error.clone(),
                        }
                    }
                },
            })
            .collect(),
        swap_failed: report
            .swap_failed
            .iter()
            .map(|(session_id, error)| WireLiveSwapFailure {
                session_id: session_id.to_string(),
                error: error.clone(),
            })
            .collect(),
        refreshed: report.refreshed.iter().map(ToString::to_string).collect(),
        closed: report.closed.iter().map(ToString::to_string).collect(),
        refresh_failed: report
            .refresh_failed
            .iter()
            .map(|(session_id, failure)| WireLiveRefreshFailure {
                session_id: session_id.to_string(),
                failure: match failure {
                    LiveChannelRefreshFailure::OpenConfigBuildFailed(error) => {
                        WireLiveChannelRefreshFailure::OpenConfigBuildFailed {
                            error: error.clone(),
                        }
                    }
                    LiveChannelRefreshFailure::SnapshotVersionFailed(error) => {
                        WireLiveChannelRefreshFailure::SnapshotVersionFailed {
                            error: error.clone(),
                        }
                    }
                    LiveChannelRefreshFailure::EnqueueFailed(error) => {
                        WireLiveChannelRefreshFailure::EnqueueFailed {
                            error: error.clone(),
                        }
                    }
                    LiveChannelRefreshFailure::QueueAcceptanceRejected(error) => {
                        WireLiveChannelRefreshFailure::QueueAcceptanceRejected {
                            error: error.clone(),
                        }
                    }
                },
            })
            .collect(),
        close_failed: report
            .close_failed
            .iter()
            .map(|(session_id, failure)| WireLiveCloseFailure {
                session_id: session_id.to_string(),
                failure: match failure {
                    LiveChannelCloseFailure::SignalFailed(error) => {
                        WireLiveChannelCloseFailure::SignalFailed {
                            error: error.clone(),
                        }
                    }
                    LiveChannelCloseFailure::CloseAuthorityRejected(error) => {
                        WireLiveChannelCloseFailure::CloseAuthorityRejected {
                            error: error.clone(),
                        }
                    }
                    LiveChannelCloseFailure::CommitHandoffMissing => {
                        WireLiveChannelCloseFailure::CommitHandoffMissing
                    }
                    LiveChannelCloseFailure::HostCommitFailed(error) => {
                        WireLiveChannelCloseFailure::HostCommitFailed {
                            error: error.clone(),
                        }
                    }
                },
            })
            .collect(),
    }
}

fn runtime_error_to_response(id: Option<RpcId>, err: ConfigRuntimeError) -> RpcResponse {
    match err {
        ConfigRuntimeError::GenerationConflict { expected, current } => RpcResponse::error(
            id,
            error::INVALID_PARAMS,
            format!("Generation conflict: expected {expected}, current {current}"),
        ),
        // A held or unusable admission fence: the write did not start and
        // wrote nothing; typed, never an internal error.
        refused @ ConfigRuntimeError::AdmissionInProgress => {
            RpcResponse::error(id, error::ADMISSION_IN_PROGRESS, refused.to_string())
        }
        refused @ ConfigRuntimeError::AdmissionFenceUnavailable(_) => {
            RpcResponse::error(id, error::ADMISSION_FENCE_UNAVAILABLE, refused.to_string())
        }
        // An ordinary write is not administration of a section the host
        // administers in the documents, nor of what a realm composes of it;
        // nothing was written.
        ConfigRuntimeError::Config(refused) if refused.administered_section().is_some() => {
            administration_response(id, &refused)
        }
        // The store refused the caller's candidate config: its own new or
        // changed realm MCP server holds an environment reference, or the
        // written config is invalid (for example after a concurrent edit
        // since the preview). An unreadable document or a store I/O failure
        // stays internal.
        ConfigRuntimeError::Config(
            error @ (meerkat_core::ConfigError::RealmMcpServerEnvReference(_)
            | meerkat_core::ConfigError::Validation(_)),
        ) => RpcResponse::error(
            id,
            error::INVALID_PARAMS,
            format!("Invalid config: {error}"),
        ),
        other => RpcResponse::error(id, error::INTERNAL_ERROR, other.to_string()),
    }
}

/// The typed refusal of a config write that would change, remove or restate
/// a host-administered section (the realm's governance or its confinement),
/// or change what a realm composes of one.
fn administration_response(id: Option<RpcId>, refused: &meerkat_core::ConfigError) -> RpcResponse {
    let refusal = match refused.administered_section() {
        Some(meerkat_core::AdministeredSection::Confinement) => {
            WireConfigWriteRefusal::ConfinementAdministrationRequired
        }
        _ => WireConfigWriteRefusal::GovernanceAdministrationRequired,
    };
    match serde_json::to_value(refusal) {
        Ok(data) => {
            RpcResponse::error_with_data(id, error::INVALID_PARAMS, refused.to_string(), data)
        }
        Err(serialize_error) => RpcResponse::error(
            id,
            error::INTERNAL_ERROR,
            format!("failed to serialize config refusal data: {serialize_error}"),
        ),
    }
}

/// A store write's failure on the path without a config runtime: the
/// governance refusal and an admission fence refusal stay typed, anything
/// else is internal.
fn store_write_error_response(id: Option<RpcId>, err: meerkat_core::ConfigError) -> RpcResponse {
    match err {
        refused if refused.administered_section().is_some() => {
            administration_response(id, &refused)
        }
        refused @ meerkat_core::ConfigError::AdmissionInProgress => {
            RpcResponse::error(id, error::ADMISSION_IN_PROGRESS, refused.to_string())
        }
        refused @ meerkat_core::ConfigError::AdmissionFenceUnavailable(_) => {
            RpcResponse::error(id, error::ADMISSION_FENCE_UNAVAILABLE, refused.to_string())
        }
        other => RpcResponse::error(id, error::INTERNAL_ERROR, other.to_string()),
    }
}

/// The refusal of a write that carries the secret marker on a server with
/// no config runtime. Such a server's writes go to its store as they are
/// sent: nothing there puts the stored value back in the marker's place,
/// so the marker text would be stored as the value.
fn marker_without_runtime_response(id: Option<RpcId>) -> RpcResponse {
    RpcResponse::error(
        id,
        error::INVALID_PARAMS,
        format!(
            "this write carries the marker `{}` in place of a secret value, and this server \
             resolves no marker (it has no config runtime). Send the value itself. Nothing \
             was written.",
            meerkat_core::CONFIG_SECRET_MARKER
        ),
    )
}

fn snapshot_from_store(config: Config, config_store: &Arc<dyn ConfigStore>) -> ConfigSnapshot {
    ConfigSnapshot {
        config,
        generation: 0,
        metadata: config_store.metadata(),
    }
}

/// Map a patch-preview failure: a malformed delta is the caller's fault,
/// anything else (for example an unreadable persisted document) is internal.
fn patch_preview_error_response(id: Option<RpcId>, err: ConfigRuntimeError) -> RpcResponse {
    match err {
        ConfigRuntimeError::Config(error @ meerkat_core::config::ConfigError::Json(_)) => {
            RpcResponse::error(
                id,
                error::INVALID_PARAMS,
                format!("Failed to apply config patch preview: {error}"),
            )
        }
        other => runtime_error_to_response(id, other),
    }
}

#[allow(clippy::result_large_err)]
fn validate_config_for_runtime(
    id: Option<RpcId>,
    config: &Config,
    runtime: &SessionRuntime,
) -> Result<(), RpcResponse> {
    config
        .validate(meerkat_models::canonical())
        .map_err(|err| {
            RpcResponse::error(
                id.clone(),
                error::INVALID_PARAMS,
                format!("Invalid config: {err}"),
            )
        })?;
    // A skill resource declaration that is wrong without a look at the
    // file system is refused here; nothing was written. The refusal's data
    // names the configuration key and the reason code.
    meerkat::validate_skill_resource_declarations(config).map_err(|refused| {
        match serde_json::to_value(refused.wire()) {
            Ok(data) => RpcResponse::error_with_data(
                id.clone(),
                error::INVALID_PARAMS,
                format!("Invalid config: {refused}"),
                data,
            ),
            Err(serialize_error) => RpcResponse::error(
                id.clone(),
                error::INTERNAL_ERROR,
                format!("failed to serialize config refusal data: {serialize_error}"),
            ),
        }
    })?;
    build_registry_for_runtime(id, config, runtime).map(|_| ())
}

#[allow(clippy::result_large_err)]
fn build_registry_or_invalid_params(
    id: Option<RpcId>,
    config: &Config,
    context_root: Option<&std::path::Path>,
    user_root: Option<&std::path::Path>,
) -> Result<meerkat_core::skills::SourceIdentityRegistry, RpcResponse> {
    SessionRuntime::build_skill_identity_registry(config, context_root, user_root).map_err(|err| {
        RpcResponse::error(
            id,
            error::INVALID_PARAMS,
            format!("Invalid skills source-identity configuration: {err}"),
        )
    })
}

fn runtime_skill_identity_roots(
    runtime: &SessionRuntime,
) -> (Option<std::path::PathBuf>, Option<std::path::PathBuf>) {
    // Roots were resolved once at bootstrap (rkat-rpc main HOME-defaults
    // the user root before installing them); no ambient re-read here.
    runtime.skill_identity_roots()
}

#[allow(clippy::result_large_err)]
fn build_registry_for_runtime(
    id: Option<RpcId>,
    config: &Config,
    runtime: &SessionRuntime,
) -> Result<meerkat_core::skills::SourceIdentityRegistry, RpcResponse> {
    let (context_root, user_root) = runtime_skill_identity_roots(runtime);
    build_registry_or_invalid_params(id, config, context_root.as_deref(), user_root.as_deref())
}

// ---------------------------------------------------------------------------
// Handlers
// ---------------------------------------------------------------------------

/// Handle `config/get`.
pub async fn handle_get(
    id: Option<RpcId>,
    config_store: &Arc<dyn ConfigStore>,
    config_runtime: Option<Arc<ConfigRuntime>>,
) -> RpcResponse {
    if let Some(runtime) = config_runtime {
        match runtime.get().await {
            Ok(snapshot) => RpcResponse::success(id, config_envelope(snapshot)),
            Err(e) => runtime_error_to_response(id, e),
        }
    } else {
        match config_store.get().await {
            Ok(config) => RpcResponse::success(
                id,
                config_envelope(snapshot_from_store(config, config_store)),
            ),
            Err(e) => RpcResponse::error(id, error::INTERNAL_ERROR, e.to_string()),
        }
    }
}

/// The params' JSON text. The config write methods read their params from
/// the text, not from a JSON value read first: a value keeps the last of a
/// repeated member, and the reader of a config body refuses one.
#[allow(clippy::result_large_err)]
fn params_text<'a>(
    id: Option<&RpcId>,
    params: Option<&'a RawValue>,
) -> Result<&'a str, RpcResponse> {
    params
        .map(RawValue::get)
        .ok_or_else(|| RpcResponse::error(id.cloned(), error::INVALID_PARAMS, "Missing params"))
}

/// Handle `config/set`.
pub async fn handle_set(
    id: Option<RpcId>,
    params: Option<&RawValue>,
    runtime: &Arc<SessionRuntime>,
    config_store: &Arc<dyn ConfigStore>,
    config_runtime: Option<Arc<ConfigRuntime>>,
) -> RpcResponse {
    let text = match params_text(id.as_ref(), params) {
        Ok(text) => text,
        Err(response) => return response,
    };

    // A full replace writes the typed configuration, which cannot state the
    // two keys of the WorkGraph attention ledger and would drop them
    // without a word. Judged on the payload as sent, wrapped or direct,
    // before it is typed: a payload that names either, on or off, is
    // refused, and a payload that names neither keeps what the document
    // states. A text that is no JSON value names nothing here and is
    // refused by the typed reader below.
    if let Ok(value) = serde_json::from_str::<serde_json::Value>(text)
        && let Some(key) = [value.get("config"), Some(&value)]
            .into_iter()
            .flatten()
            .find_map(meerkat_core::WorkGraphAttentionHostKeys::named_in_json)
    {
        return RpcResponse::error(
            id,
            error::INVALID_PARAMS,
            meerkat_core::WorkGraphAttentionHostKeys::full_replace_refusal(key),
        );
    }

    let (config, expected_generation) = match serde_json::from_str::<ConfigSetParams>(text) {
        Ok(ConfigSetParams::Wrapped {
            config,
            expected_generation,
        }) => (config, expected_generation),
        Ok(ConfigSetParams::Direct(config)) => (config, None),
        Err(e) => {
            return RpcResponse::error(
                id,
                error::INVALID_PARAMS,
                format!("Failed to parse config payload: {e}"),
            );
        }
    };

    // The document the write would commit: a marker the request carries in
    // place of a stored secret value is the stored value here, so the
    // checks below and the registry see what the write stores. The request
    // is committed as it was sent: the write resolves it again under its
    // own custody.
    let resolved = match &config_runtime {
        Some(config_runtime) => match config_runtime.set_preview(&config).await {
            Ok(resolved) => resolved,
            Err(e) => return runtime_error_to_response(id, e),
        },
        None => config.clone(),
    };

    if let Err(response) = validate_config_for_runtime(id.clone(), &resolved, runtime) {
        return response;
    }

    let registry = match build_registry_for_runtime(id.clone(), &resolved, runtime) {
        Ok(registry) => registry,
        Err(response) => return response,
    };

    if let Some(config_runtime) = config_runtime {
        // R3-2-4 (P2): capture prior config BEFORE commit so the
        // post-commit propagate decision can compare prior vs. new on
        // the exact field set the orchestrator consults. See
        // `should_fire_live_propagation` for the field set.
        let prior = match config_runtime.get().await {
            Ok(snapshot) => snapshot.config,
            Err(e) => return runtime_error_to_response(id, e),
        };
        match config_runtime.set(config, expected_generation).await {
            Ok(snapshot) => {
                let committed_registry =
                    match build_registry_for_runtime(id.clone(), &snapshot.config, runtime) {
                        Ok(registry) => registry,
                        Err(response) => {
                            let message = response
                                .error
                                .as_ref()
                                .map(|error| error.message.clone())
                                .unwrap_or_else(|| {
                                    "Committed config has invalid source-identity registry"
                                        .to_string()
                                });
                            return RpcResponse::error(id, error::INTERNAL_ERROR, message);
                        }
                    };
                runtime.set_skill_identity_registry_for_generation(
                    snapshot.generation,
                    committed_registry,
                );
                // R3-2-4 (P2): fan out to live channels iff a
                // propagate-affecting field actually changed. Previously
                // `config/set` skipped propagation entirely, so a `set`
                // that legitimately swapped `agent.model` left active
                // live sessions stale until the SDK reconnected. See
                // the helper for the exact field set.
                //
                // K17: the typed propagation report is carried in the wire
                // result (`live_propagation`), not reduced to tracing — a
                // non-clean fan-out is visible to the caller.
                let live_propagation = if should_fire_live_propagation(&prior, &snapshot.config) {
                    let report = runtime.propagate_config_to_live_channels().await;
                    Some(wire_live_propagation_report(&report))
                } else {
                    None
                };
                RpcResponse::success(
                    id,
                    ConfigWriteResult {
                        envelope: config_envelope(snapshot),
                        live_propagation,
                    },
                )
            }
            Err(e) => runtime_error_to_response(id, e),
        }
    } else {
        if expected_generation.is_some() {
            return RpcResponse::error(
                id,
                error::INVALID_PARAMS,
                "expected_generation requires config runtime".to_string(),
            );
        }
        match serde_json::to_value(&config) {
            Ok(document) if meerkat_core::config_secrets::holds_secret_marker(&document) => {
                return marker_without_runtime_response(id);
            }
            Ok(_) => {}
            Err(e) => return RpcResponse::error(id, error::INTERNAL_ERROR, e.to_string()),
        }
        // R3-2-4 (P2): capture prior config BEFORE commit. Same gate
        // as the runtime branch above.
        let prior = match config_store.get().await {
            Ok(prior) => prior,
            Err(e) => return RpcResponse::error(id, error::INTERNAL_ERROR, e.to_string()),
        };
        match config_store.set(config.clone()).await {
            Ok(()) => {
                runtime.set_skill_identity_registry(registry);
                let live_propagation = if should_fire_live_propagation(&prior, &config) {
                    let report = runtime.propagate_config_to_live_channels().await;
                    Some(wire_live_propagation_report(&report))
                } else {
                    None
                };
                RpcResponse::success(
                    id,
                    ConfigWriteResult {
                        envelope: config_envelope(snapshot_from_store(config, config_store)),
                        live_propagation,
                    },
                )
            }
            Err(e) => store_write_error_response(id, e),
        }
    }
}

/// Handle `config/patch`.
pub async fn handle_patch(
    id: Option<RpcId>,
    params: Option<&RawValue>,
    runtime: &Arc<SessionRuntime>,
    config_store: &Arc<dyn ConfigStore>,
    config_runtime: Option<Arc<ConfigRuntime>>,
) -> RpcResponse {
    let text = match params_text(id.as_ref(), params) {
        Ok(text) => text,
        Err(response) => return response,
    };
    // The params are a merge patch (the direct form) or
    // `{patch, expected_generation}` (the wrapped form), read by their form:
    // params with a top-level `patch` member are the wrapped form alone, and
    // are never taken whole as a direct patch when that form does not read.
    // A patch that is no patch of a config document is refused here, for
    // every store.
    let mut body = serde_json::Deserializer::from_str(text);
    let read = meerkat_contracts::wire::read_config_patch_body(&mut body)
        .and_then(|read| body.end().map(|()| read));
    let (patch, expected_generation) = match read {
        Ok(read) => read,
        Err(error) => {
            return RpcResponse::error(
                id,
                error::INVALID_PARAMS,
                format!("Failed to parse config patch: {error}"),
            );
        }
    };

    if let Some(config_runtime) = config_runtime {
        let current = match config_runtime.get().await {
            Ok(snapshot) => snapshot.config,
            Err(e) => return runtime_error_to_response(id, e),
        };
        // RFC-7386 merge semantics have a single owner, meerkat-core: the
        // preview is exactly what the store's patch commits.
        let preview = match config_runtime
            .patch_preview(&ConfigDelta(patch.clone()))
            .await
        {
            Ok(config) => config,
            Err(err) => return patch_preview_error_response(id, err),
        };
        if let Err(response) = validate_config_for_runtime(id.clone(), &preview, runtime) {
            return response;
        }

        match config_runtime
            .patch(ConfigDelta(patch), expected_generation)
            .await
        {
            Ok(snapshot) => {
                let committed_registry =
                    match build_registry_for_runtime(id.clone(), &snapshot.config, runtime) {
                        Ok(registry) => registry,
                        Err(response) => {
                            let message = response
                                .error
                                .as_ref()
                                .map(|error| error.message.clone())
                                .unwrap_or_else(|| {
                                    "Committed config has invalid source-identity registry"
                                        .to_string()
                                });
                            return RpcResponse::error(id, error::INTERNAL_ERROR, message);
                        }
                    };
                runtime.set_skill_identity_registry_for_generation(
                    snapshot.generation,
                    committed_registry,
                );
                // P1#5: a committed config patch may change the resolved
                // model/provider for sessions that already have an active
                // live channel. Propagate a `Refresh` (or `Close` if the
                // new resolution is no longer realtime-capable) command to
                // every active live channel so adapters re-seed against
                // canonical state. No-op when no live host is attached.
                //
                // R3-2-4 (P1): only fire when a propagate-affecting
                // field actually changed. Previously this fired on
                // every patch — combined with the simplified G5 rule
                // (skip iff `current_session_model == new_global_model`),
                // an unrelated tools/skills patch could retarget or
                // close live sessions whose model differed from global.
                // See `should_fire_live_propagation` for the exact
                // field set.
                //
                // K17: the typed propagation report is carried in the wire
                // result (`live_propagation`), not reduced to tracing.
                let live_propagation = if should_fire_live_propagation(&current, &snapshot.config) {
                    let report = runtime.propagate_config_to_live_channels().await;
                    Some(wire_live_propagation_report(&report))
                } else {
                    None
                };
                RpcResponse::success(
                    id,
                    ConfigWriteResult {
                        envelope: config_envelope(snapshot),
                        live_propagation,
                    },
                )
            }
            Err(e) => runtime_error_to_response(id, e),
        }
    } else {
        if expected_generation.is_some() {
            return RpcResponse::error(
                id,
                error::INVALID_PARAMS,
                "expected_generation requires config runtime".to_string(),
            );
        }
        if meerkat_core::config_secrets::holds_secret_marker(&patch) {
            return marker_without_runtime_response(id);
        }
        let current = match config_store.get().await {
            Ok(config) => config,
            Err(e) => return RpcResponse::error(id, error::INTERNAL_ERROR, e.to_string()),
        };
        let preview = match config_store
            .patch_preview(&ConfigDelta(patch.clone()))
            .await
        {
            Ok((config, _)) => config,
            Err(err) => return patch_preview_error_response(id, ConfigRuntimeError::Config(err)),
        };
        if let Err(response) = validate_config_for_runtime(id.clone(), &preview, runtime) {
            return response;
        }
        let registry = match build_registry_for_runtime(id.clone(), &preview, runtime) {
            Ok(registry) => registry,
            Err(response) => return response,
        };
        match config_store.patch(ConfigDelta(patch)).await {
            Ok(config) => {
                runtime.set_skill_identity_registry(registry);
                // P1#5: propagate to live channels. See doc-comment above.
                //
                // R3-2-4 (P1): gate on prior-vs-new diff. See
                // `should_fire_live_propagation` for the field set.
                //
                // K17: the typed propagation report is carried in the wire
                // result (`live_propagation`), not reduced to tracing.
                let live_propagation = if should_fire_live_propagation(&current, &config) {
                    let report = runtime.propagate_config_to_live_channels().await;
                    Some(wire_live_propagation_report(&report))
                } else {
                    None
                };
                RpcResponse::success(
                    id,
                    ConfigWriteResult {
                        envelope: config_envelope(snapshot_from_store(config, config_store)),
                        live_propagation,
                    },
                )
            }
            Err(e) => store_write_error_response(id, e),
        }
    }
}

#[cfg(test)]
mod live_propagation_wire_tests {
    use super::*;

    /// K17 regression: a non-clean live propagation report must surface its
    /// per-channel faults typed in the wire projection — the previous handler
    /// reduced the typed report to `tracing::warn!` and returned an
    /// unqualified RPC success.
    #[test]
    fn non_clean_propagation_report_carries_typed_faults_on_the_wire() {
        let session = meerkat_core::SessionId::new();
        let mut report = LiveConfigPropagationReport::default();
        report.swapped.push(session.clone());
        report.refresh_failed.push((
            session.clone(),
            LiveChannelRefreshFailure::EnqueueFailed("channel gone".to_string()),
        ));
        report.close_failed.push((
            session.clone(),
            LiveChannelCloseFailure::CommitHandoffMissing,
        ));

        let wire = wire_live_propagation_report(&report);
        assert!(!wire.clean);
        assert_eq!(wire.swapped, vec![session.to_string()]);
        assert_eq!(wire.refresh_failed.len(), 1);
        assert_eq!(wire.refresh_failed[0].session_id, session.to_string());
        assert_eq!(
            wire.refresh_failed[0].failure,
            WireLiveChannelRefreshFailure::EnqueueFailed {
                error: "channel gone".to_string()
            }
        );
        assert_eq!(
            wire.close_failed[0].failure,
            WireLiveChannelCloseFailure::CommitHandoffMissing
        );

        // A clean report projects clean and omits fault lists.
        let clean = wire_live_propagation_report(&LiveConfigPropagationReport::default());
        assert!(clean.clean);
        assert!(clean.refresh_failed.is_empty());
        assert!(clean.close_failed.is_empty());
        assert!(clean.swap_failed.is_empty());
    }
}
