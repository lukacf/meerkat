use std::sync::{Arc, OnceLock};

use meerkat_core::lifecycle::core_executor::{
    CoreApplyOutput, CoreExecutor, CoreExecutorBoundaryHandle, CoreExecutorError,
    CoreExecutorInterruptHandle, CoreExecutorPostStopCleanupHandle, CoreExecutorPublicationHandle,
    CoreExecutorTurnFinalizationBoundaryHandle, CoreExecutorTurnFinalizationGuard,
};
use meerkat_core::lifecycle::run_primitive::{RunPrimitive, RuntimeTurnMetadata};
use meerkat_core::service::{
    DeferredPromptPolicy, InitialTurnPolicy, StartTurnRequest, StartTurnRuntimeSemantics,
};
use meerkat_core::types::HandlingMode;
use meerkat_core::{AgentEvent, EventEnvelope};
#[cfg(test)]
use meerkat_core::{
    SurfaceSessionRecoveryContext, SurfaceSessionRecoveryOverrides, build_recovered_session,
};
use meerkat_runtime::meerkat_machine::RuntimeBindingsError;
use meerkat_runtime::{
    EnsureRuntimeExecutorAttachment, MeerkatMachine, PendingRuntimeExecutorAttachment,
    PreparedSessionMaterialization, RuntimeDriverError, RuntimeExecutorAttachmentWitness,
};
use tokio::sync::mpsc;

#[cfg(all(test, feature = "jsonl-store", not(target_arch = "wasm32")))]
use crate::JsonlStore;
#[cfg(all(test, feature = "jsonl-store", not(target_arch = "wasm32")))]
use crate::MachineSessionArchiveProtocol;
use crate::{
    CreateSessionRequest, FactoryAgentBuilder, MachineServiceTurnCommitProtocol,
    PersistentSessionService, RunResult, Session, SessionAgentBuilder, SessionError, SessionId,
    WorkGraphService,
};
#[cfg(all(test, feature = "jsonl-store", not(target_arch = "wasm32")))]
use meerkat_store::MemoryBlobStore;

const DEFAULT_RUNTIME_BACKED_ARCHIVED_HISTORY_CAPACITY: usize = 1024;

/// A runtime-backed composition that could not be built. Nothing was
/// exposed, and the runtime keeps the registrations and owner-loss
/// settlement it already had.
#[cfg(feature = "session-store")]
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum RuntimeBackedCompositionError {
    /// The factory routes R3 to human consent, and the runtime refused that
    /// consent's issuing approval owner as its owner-loss settlement.
    #[error("the factory's issuing consent owner cannot be installed on this runtime: {0}")]
    ConsentOwnerRefused(#[from] meerkat_runtime::ConsentOwnerLossInstallRefused),
}

/// Exact actor-recovery callback invoked while the prepared executor
/// attachment still owns its mutation fence. The callback may advance only
/// executor-local publication authority bound to `attachment_witness` and
/// returns the immutable publication capability for the newly minted actor.
pub type AttachedActorPublicationRefreshFn = Arc<
    dyn Fn(
            &RuntimeExecutorAttachmentWitness,
            crate::LiveSessionActorWitness,
            crate::LiveSessionActorWitnessSlot,
        ) -> Result<Arc<dyn CoreExecutorPublicationHandle>, RuntimeDriverError>
        + Send
        + Sync,
>;

/// Build a runtime-backed service WITHOUT a session-LLM reconfigure host.
///
/// Explicit-host owners only. The caller takes responsibility for installing a
/// host before any agent is built; a surface that installs none ships sessions
/// that can accept a `brain_swap` call and never realize it. Product surfaces
/// should call
/// [`build_runtime_backed_service_with_default_reconfigure_host`] instead.
///
/// RPC deliberately stays on this path because it installs its own host with
/// late-bound default-client, config, and staged-registry wiring; routing it
/// through the wrapper would install a second, shadowing host.
#[cfg(feature = "session-store")]
pub fn build_runtime_backed_service(
    builder: FactoryAgentBuilder,
    max_sessions: usize,
    persistence: crate::PersistenceBundle,
) -> Result<
    (
        PersistentSessionService<FactoryAgentBuilder>,
        Arc<MeerkatMachine>,
    ),
    RuntimeBackedCompositionError,
> {
    build_runtime_backed_service_with_capacities(
        builder,
        max_sessions,
        DEFAULT_RUNTIME_BACKED_ARCHIVED_HISTORY_CAPACITY,
        persistence,
    )
}

/// Build a runtime-backed service that already has the canonical session-LLM
/// reconfigure host installed.
///
/// This is the composition every product surface should use. The low-level
/// [`build_runtime_backed_service`] leaves the reconfigure host UNSET, and an
/// unset host is not a missing convenience — it is a session that advertises
/// `brain_swap` to the model, accepts the call, commits the request, and then
/// can never realize it, because the pre-dequeue seam has no host to read the
/// committed log through. Nothing about that failure is visible at the surface
/// that shipped it.
///
/// Installing here also fixes the ordering hazard: the host must exist before
/// any agent is built, since the first turn can stage a handoff. The blueprint
/// is captured before the builder is moved into the service, then installed
/// against the concrete service the moment it exists.
#[cfg(feature = "session-store")]
pub fn build_runtime_backed_service_with_default_reconfigure_host(
    builder: FactoryAgentBuilder,
    max_sessions: usize,
    persistence: crate::PersistenceBundle,
    config_state_path: std::path::PathBuf,
) -> Result<
    (
        Arc<PersistentSessionService<FactoryAgentBuilder>>,
        Arc<MeerkatMachine>,
    ),
    RuntimeBackedCompositionError,
> {
    build_runtime_backed_service_with_capacities_and_default_reconfigure_host(
        builder,
        max_sessions,
        DEFAULT_RUNTIME_BACKED_ARCHIVED_HISTORY_CAPACITY,
        persistence,
        config_state_path,
    )
}

/// Capacity-explicit sibling of
/// [`build_runtime_backed_service_with_default_reconfigure_host`].
#[cfg(feature = "session-store")]
pub fn build_runtime_backed_service_with_capacities_and_default_reconfigure_host(
    builder: FactoryAgentBuilder,
    active_session_capacity: usize,
    archived_history_capacity: usize,
    persistence: crate::PersistenceBundle,
    config_state_path: std::path::PathBuf,
) -> Result<
    (
        Arc<PersistentSessionService<FactoryAgentBuilder>>,
        Arc<MeerkatMachine>,
    ),
    RuntimeBackedCompositionError,
> {
    // Captured BEFORE the builder moves into the service: the blueprint needs
    // the builder's factory, config store, and late-bound client/realm slots.
    //
    // The default-client slot is seeded from the builder's own configured
    // default rather than forced empty. A host that injected a default client
    // means it for every client this runtime builds, and reconfigure is not an
    // exception — silently ignoring it here would give hosted surfaces
    // different reconfigure semantics from the explicit-host path, which is
    // exactly the kind of surface-conditional behaviour this wrapper exists to
    // remove. When no default is configured the slot stays empty and target
    // resolution goes through the provider registry as usual.
    let blueprint =
        crate::session_runtime::llm_reconfigure::SessionRuntimeLlmReconfigureHostBlueprint::new(
            &builder,
            config_state_path,
            Arc::new(std::sync::RwLock::new(builder.default_llm_client.clone())),
        );
    #[cfg(not(target_arch = "wasm32"))]
    let delivery_owner = persistence.runtime_delivery_owner();
    #[cfg(not(target_arch = "wasm32"))]
    let continuation_bindings = persistence.continuation_bindings();
    #[cfg(not(target_arch = "wasm32"))]
    let delivery_realm = persistence
        .manifest()
        .map(|manifest| manifest.realm.to_string());
    let (service, adapter) = build_runtime_backed_service_with_capacities(
        builder,
        active_session_capacity,
        archived_history_capacity,
        persistence,
    )?;
    let service = Arc::new(service);
    // Every surface built through this composition applies durable job
    // deliveries; a surface that silently does not is a defect, not a mode.
    #[cfg(not(target_arch = "wasm32"))]
    super::runtime_delivery::arm_default_runtime_delivery(
        delivery_owner,
        &service,
        &adapter,
        delivery_realm,
        continuation_bindings,
    );
    blueprint.install(
        &adapter,
        Arc::clone(&service)
            as Arc<
                dyn crate::session_runtime::llm_reconfigure::SessionRuntimeLlmReconfigureService,
            >,
    );
    Ok((service, adapter))
}

/// Runtime-backed sessions get interactive MCP auth by default: once the
/// runtime's AuthMachine flow owner exists, the factory's MCP credential
/// source becomes the native authority bound to it and to the factory's
/// provider-auth persistence. A host-supplied resolver wins; a factory
/// without persistence gets none.
///
/// Whichever credential source results serves the realm service secrets of
/// the builder's stdio servers ([`crate::RealmMcpServiceSecrets`]): the
/// realms whose own documents define them, in the provider-auth
/// persistence's credential store. A host-supplied resolver keeps every
/// answer of its own, its own service-secret custody included.
#[cfg(all(feature = "mcp", not(target_arch = "wasm32")))]
pub(crate) fn install_default_mcp_auth_resolver(
    builder: FactoryAgentBuilder,
    runtime_adapter: &Arc<MeerkatMachine>,
    realm: Option<meerkat_core::RealmId>,
) -> FactoryAgentBuilder {
    install_mcp_auth_resolver_with_custody(
        builder,
        runtime_adapter,
        realm,
        |builder, token_store| {
            Some(crate::RealmMcpServiceSecrets::from_effective_config_view(
                builder.effective_config_view(),
                token_store,
            ))
        },
    )
}

/// `install_default_mcp_auth_resolver` for a host's builder whose sessions
/// run in `storage`'s realm but whose configuration is a snapshot, without
/// the head config store and realm inheritance that let the builder name a
/// server's defining realm (such a builder's own custody answers every
/// declared service secret with
/// [`McpServiceSecretRefusal::NoOwner`](meerkat_core::auth::McpServiceSecretRefusal::NoOwner)).
///
/// The credential source is the same: a host-supplied resolver wins, else
/// the default one bound to the runtime's AuthMachine owner and the
/// factory's own provider-auth persistence, resolving `storage`'s realm's
/// MCP credentials; a factory without persistence gets none. Its service
/// secrets are those of the realm documents of `storage`, by the same
/// realm-to-document projection the realm owner's writes
/// ([`crate::set_mcp_service_secret`]) check, so a launch reads exactly the
/// value stored for the definition its realm's own document currently
/// lists, in the persistence's credential store. A realm whose own document
/// has no location (the reserved `global` realm without a user-global
/// document) serves none.
#[cfg(all(
    feature = "mcp",
    feature = "local-authorization",
    not(target_arch = "wasm32")
))]
pub fn install_default_mcp_auth_resolver_for_realm(
    builder: FactoryAgentBuilder,
    runtime_adapter: &Arc<MeerkatMachine>,
    storage: &meerkat_core::storage_layout::ResolvedStorage,
) -> FactoryAgentBuilder {
    let realm = storage.locator.realm.clone();
    let source = crate::governed_realm::stock::issuance::realm_config_source(storage);
    install_mcp_auth_resolver_with_custody(
        builder,
        runtime_adapter,
        Some(realm.clone()),
        move |_, token_store| {
            source.map(|source| {
                crate::RealmMcpServiceSecrets::from_realm_source(
                    Arc::new(source),
                    realm,
                    token_store,
                )
            })
        },
    )
}

/// The default MCP credential source and connector owner of
/// [`install_default_mcp_auth_resolver`], serving the realm service secrets
/// `custody` builds over the provider-auth persistence's credential store
/// (none when it builds none).
#[cfg(all(feature = "mcp", not(target_arch = "wasm32")))]
fn install_mcp_auth_resolver_with_custody(
    builder: FactoryAgentBuilder,
    runtime_adapter: &Arc<MeerkatMachine>,
    realm: Option<meerkat_core::RealmId>,
    custody: impl FnOnce(
        &FactoryAgentBuilder,
        Arc<dyn meerkat_core::auth::TokenStore>,
    ) -> Option<crate::RealmMcpServiceSecrets>,
) -> FactoryAgentBuilder {
    let persistence = match builder.factory().resolution_provider_auth_persistence() {
        Ok(persistence) => persistence,
        Err(error) => {
            tracing::warn!(
                error = %error,
                "provider-auth persistence unavailable; no default MCP OAuth resolver"
            );
            None
        }
    };
    let mut builder = builder;
    if !builder.factory().has_connector_oauth_authority()
        && let Some(persistence) = persistence.clone()
    {
        // The same connector owner `auth/login` connector calls use, so a
        // runtime-backed build's connector-bound servers get its credentials.
        // The connector clients are read from the realm's effective config
        // at each login and refresh, so ones configured later still apply.
        let view = builder.effective_config_view();
        let fallback_realm = realm.clone();
        let clients = crate::RealmConnectorClients::from_effective_config(move || {
            let view = view.clone();
            let fallback_realm = fallback_realm.clone();
            Box::pin(async move {
                let (config, head) = view.read().await.map_err(|error| error.to_string())?;
                Ok(head.or(fallback_realm).map(|realm| (config, realm)))
            })
        });
        match crate::HostAuthService::new(
            persistence,
            runtime_adapter.provider_auth_runtime_authority(),
        )
        .with_connector_client_source(Arc::new(clients))
        .connector_oauth_authority()
        {
            Ok(authority) => builder = builder.with_connector_oauth_authority(authority),
            Err(error) => tracing::warn!(
                error = %error,
                "connector credential owner unavailable; connector-bound MCP servers get no credential"
            ),
        }
    }
    let resolver = match builder.factory().installed_mcp_auth_resolver() {
        Some(host) => Some(host),
        None => {
            // A realm's sessions resolve only that realm's MCP credentials.
            let authority = runtime_adapter.provider_auth_runtime_authority();
            match realm {
                Some(realm) => {
                    crate::default_mcp_auth_resolver_in_realm(persistence.clone(), authority, realm)
                }
                None => crate::default_mcp_auth_resolver(persistence.clone(), authority),
            }
        }
    };
    let Some(resolver) = resolver else {
        return builder;
    };
    let resolver =
        match persistence.and_then(|persistence| custody(&builder, persistence.token_store())) {
            Some(custody) => custody.serve_for(resolver),
            None => resolver,
        };
    builder.with_mcp_auth_resolver(resolver)
}

/// The runtime-backed composition every builder above shares.
///
/// When the factory routes R3 to human consent, the approval owner that
/// issues that consent becomes the runtime's owner-loss settlement first,
/// before anything else touches the runtime. A runtime that already has a
/// registration or another settlement refuses it, and the composition fails
/// with nothing exposed and the runtime unchanged. A factory without a human
/// consent route installs nothing.
#[cfg(feature = "session-store")]
pub fn build_runtime_backed_service_with_capacities(
    mut builder: FactoryAgentBuilder,
    active_session_capacity: usize,
    archived_history_capacity: usize,
    persistence: crate::PersistenceBundle,
) -> Result<
    (
        PersistentSessionService<FactoryAgentBuilder>,
        Arc<MeerkatMachine>,
    ),
    RuntimeBackedCompositionError,
> {
    let runtime_adapter = persistence.runtime_adapter();
    // Consent owner loss: the approval owner that issues the factory's R3
    // human consent settles what a lost runtime owner left in a session's
    // scope before each registration that owes it publishes.
    if let Some(settlement) = builder.factory().consent_owner_loss_settlement() {
        runtime_adapter.install_consent_owner_loss_settlement(settlement)?;
    }
    // Every attachment of a recovered session settles the session's
    // earlier-incarnation tool processes before it serves, whichever surface
    // attaches it and whether or not an agent was built first.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    if let Some(runtime_root) = builder.factory().runtime_root.clone() {
        runtime_adapter.set_interrupted_tool_evidence_source(Arc::new(
            crate::process_custody::CustodyEvidenceSource::new(runtime_root),
        ));
    }
    #[cfg(not(target_arch = "wasm32"))]
    let default_realm_id = persistence
        .manifest()
        .map(|manifest| manifest.realm.clone());
    #[cfg(not(target_arch = "wasm32"))]
    let detached_job_store = persistence.producer_job_store();
    #[cfg(not(target_arch = "wasm32"))]
    let runtime_delivery_inbox = persistence.runtime_delivery_inbox();
    // A governed starter's job end is handed to this carrier, which commits
    // it as a retained completion in the runtime's delivery inbox. The
    // host's delivery owner admits it; a composition that arms none admits
    // none, and the end stays a notice. A carrier installed earlier on this
    // runtime is kept.
    #[cfg(not(target_arch = "wasm32"))]
    if runtime_adapter
        .install_starter_job_end_carrier(Arc::new(crate::StarterJobEndContinuationCarrier::new(
            runtime_delivery_inbox.clone(),
            &runtime_adapter,
        )))
        .is_err()
    {
        tracing::debug!("this runtime already has a starter job end carrier; keeping it");
    }
    #[cfg(all(feature = "session-store", not(target_arch = "wasm32")))]
    let event_projection = persistence.event_projection();
    let (store, runtime_store, blob_store) = persistence.into_parts();
    builder = builder.with_image_generation_machine(runtime_adapter.clone());
    #[cfg(all(feature = "mcp", not(target_arch = "wasm32")))]
    {
        builder =
            install_default_mcp_auth_resolver(builder, &runtime_adapter, default_realm_id.clone());
    }
    builder.default_session_store = Some(Arc::new(meerkat_store::StoreAdapter::new(Arc::clone(
        &store,
    ))));
    builder.default_blob_store = Some(blob_store.clone());
    #[cfg(not(target_arch = "wasm32"))]
    {
        builder.default_realm_id = default_realm_id;
        builder.default_detached_job_store = Some(detached_job_store.clone());
        // Stored unbound: FactoryAgentBuilder::build_agent binds the projector
        // to the per-session build realm, which is the same realm handed to
        // DurableShellJobRuntime. Pre-binding to the manifest realm here would
        // strand terminal delivery for sessions built under another realm
        // (mob members build under `mob.<mob_id>`).
        builder.default_shell_job_delivery_projector = Some(crate::JobOutboxProjector::new(
            detached_job_store,
            runtime_delivery_inbox,
        ));
    }
    // The service carries the machine this composition returns, so a
    // consumer asking the service for its runtime (a mob) reaches the same
    // machine the host drives and installs its reconfigure host on.
    let mut service = PersistentSessionService::new_with_capacities(
        builder,
        active_session_capacity,
        archived_history_capacity,
        store,
        runtime_store,
        blob_store,
    )
    .with_canonical_runtime_adapter(Arc::clone(&runtime_adapter));
    #[cfg(all(feature = "session-store", not(target_arch = "wasm32")))]
    if let Some((event_store, projector)) = event_projection {
        service = service.with_event_projection(event_store, projector);
    }
    Ok((service, runtime_adapter))
}

#[derive(Debug, thiserror::Error)]
pub enum SurfaceRuntimeMaterializeError {
    #[error(transparent)]
    Session(#[from] SessionError),
    #[error(transparent)]
    RuntimeBindings(#[from] RuntimeBindingsError),
    #[error(transparent)]
    RuntimeDriver(#[from] RuntimeDriverError),
    #[error("session service returned mismatched session id: expected {expected}, got {actual}")]
    SessionIdMismatch {
        expected: SessionId,
        actual: SessionId,
    },
}

pub struct RuntimeBackedInitialTurn {
    prompt: meerkat_core::types::ContentInput,
    /// Host-attached injected context moved off the eager create request; it
    /// rides into the first turn's `StartTurnRequest` exactly like `prompt`.
    injected_context: Vec<meerkat_core::types::ContentInput>,
    event_tx: Option<mpsc::Sender<EventEnvelope<AgentEvent>>>,
    turn_metadata: RuntimeTurnMetadata,
}

pub fn split_runtime_backed_eager_create_request(
    mut request: CreateSessionRequest,
) -> (CreateSessionRequest, Option<RuntimeBackedInitialTurn>) {
    if request.initial_turn != InitialTurnPolicy::RunImmediately {
        return (request, None);
    }

    // Dogma K10: `build.initial_turn_metadata` is the sole carrier of
    // initial-turn render/skill facts — there is no request-level duplicate
    // left to fold in.
    let turn_metadata = request
        .build
        .as_mut()
        .and_then(|build| build.initial_turn_metadata.take())
        .unwrap_or_default();

    let prompt = std::mem::replace(
        &mut request.prompt,
        meerkat_core::types::ContentInput::Text(String::new()),
    );
    // Injected context is a first-turn submit-work fact; it moves with the
    // prompt onto the initial turn (the deferred create carries none).
    let injected_context = std::mem::take(&mut request.injected_context);
    let event_tx = request.event_tx.take();
    request.initial_turn = InitialTurnPolicy::Defer;
    request.deferred_prompt_policy = DeferredPromptPolicy::Discard;

    (
        request,
        Some(RuntimeBackedInitialTurn {
            prompt,
            injected_context,
            event_tx,
            turn_metadata: meerkat_runtime::runtime_stamped_prompt_turn_metadata(Some(
                turn_metadata,
            )),
        }),
    )
}

fn start_turn_request_from_initial_turn(
    initial_turn: RuntimeBackedInitialTurn,
) -> StartTurnRequest {
    StartTurnRequest {
        prompt: initial_turn.prompt,
        injected_context: initial_turn.injected_context,
        system_prompt: None,
        event_tx: initial_turn.event_tx,
        runtime: StartTurnRuntimeSemantics::new(
            initial_turn
                .turn_metadata
                .handling_mode
                .unwrap_or(HandlingMode::Queue),
            None,
            Some(initial_turn.turn_metadata),
        ),
    }
}

async fn materialize_error_preserves_runtime_session<B: SessionAgentBuilder + 'static>(
    service: &Arc<PersistentSessionService<B>>,
    session_id: &SessionId,
    error: &SurfaceRuntimeMaterializeError,
) -> bool {
    match error {
        SurfaceRuntimeMaterializeError::Session(error) => {
            service
                .service_turn_error_requires_machine_terminal_receipt(session_id, error)
                .await
        }
        _ => false,
    }
}

pub async fn run_runtime_backed_initial_turn_with_machine<B: SessionAgentBuilder + 'static>(
    service: &Arc<PersistentSessionService<B>>,
    adapter: &Arc<MeerkatMachine>,
    session_id: &SessionId,
    initial_turn: RuntimeBackedInitialTurn,
) -> Result<RunResult, SurfaceRuntimeMaterializeError> {
    run_runtime_backed_initial_turn_with_machine_boundary_mode(
        service,
        adapter,
        session_id,
        initial_turn,
        false,
    )
    .await
}

async fn run_runtime_backed_initial_turn_with_machine_boundary_mode<
    B: SessionAgentBuilder + 'static,
>(
    service: &Arc<PersistentSessionService<B>>,
    adapter: &Arc<MeerkatMachine>,
    session_id: &SessionId,
    initial_turn: RuntimeBackedInitialTurn,
    turn_boundary_already_held: bool,
) -> Result<RunResult, SurfaceRuntimeMaterializeError> {
    let admission = service.reserve_runtime_turn_admission(session_id).await?;
    let request = start_turn_request_from_initial_turn(initial_turn);
    let result = if turn_boundary_already_held {
        service
            .run_machine_committed_live_turn_under_runtime_turn_boundary(
                MachineServiceTurnCommitProtocol::from_machine(adapter),
                session_id,
                request,
                admission,
            )
            .await
    } else {
        service
            .run_machine_committed_live_turn(
                MachineServiceTurnCommitProtocol::from_machine(adapter),
                session_id,
                request,
                admission,
            )
            .await
    };
    result.map_err(|(error, _admission)| SurfaceRuntimeMaterializeError::Session(error))
}

/// Roll back a prepared registration. The registration it inserted keeps
/// every input it recovered from the store exactly as the store holds it, so
/// a materialization refused before it served (a durable tail held for
/// recovery, a failed agent build) ends nothing a later start would run. If
/// the registration admitted live work (an admission, a deduplicated
/// resubmission, a recycle), the machine stops every input instead, so a
/// turn its caller saw refused never runs later. The inputs bound to a run
/// the registration marked resumable whose stop was asked end as stopped
/// either way, so that run never resumes. A direct initial turn leaves no
/// input to keep or stop.
async fn rollback_prepared_runtime_registration(
    prepared: &mut meerkat_runtime::PreparedSessionMaterialization,
) {
    let session_id = prepared.session_id().clone();
    // Never under the turn-finalization boundary B: a rollback that holds B
    // while it takes the live lifecycle lease can deadlock with a concurrent
    // raw unregister whose saga holds that lease into its B-taking surface
    // cleanup (#1814). A boundary-owning caller releases B first.
    if let Err(error) = prepared.rollback_now().await {
        tracing::warn!(
            %session_id,
            %error,
            "failed to roll back exact prepared runtime registration"
        );
    }
}

pub async fn materialize_session<F, B: SessionAgentBuilder + 'static>(
    service: &Arc<PersistentSessionService<B>>,
    adapter: &Arc<MeerkatMachine>,
    session: Session,
    request: CreateSessionRequest,
    executor_factory: F,
) -> Result<RunResult, SurfaceRuntimeMaterializeError>
where
    F: FnOnce(SessionId) -> Box<dyn CoreExecutor> + Send + 'static,
{
    let reserved_admission = service.reserve_create_session_admission().await?;
    materialize_session_with_reserved_admission(
        service,
        adapter,
        session,
        request,
        reserved_admission,
        executor_factory,
    )
    .await
}

/// Reconstruct only the session-service actor for an executor that already
/// owns its stable, non-reentrant turn-finalization boundary.
///
/// This path requires an exact committed attachment and never invokes
/// `executor_factory`, spawns a runtime loop, or owns attachment rollback.
pub async fn materialize_session_under_runtime_turn_boundary<F, B: SessionAgentBuilder + 'static>(
    service: &Arc<PersistentSessionService<B>>,
    adapter: &Arc<MeerkatMachine>,
    session: Session,
    request: CreateSessionRequest,
    executor_factory: F,
) -> Result<RunResult, SurfaceRuntimeMaterializeError>
where
    F: FnOnce(SessionId) -> Box<dyn CoreExecutor>,
{
    let reserved_admission = service.reserve_create_session_admission().await?;
    materialize_session_with_reserved_admission_under_runtime_turn_boundary(
        service,
        adapter,
        session,
        request,
        reserved_admission,
        executor_factory,
    )
    .await
}

/// Reconstruct a service actor under one captured, exact committed executor
/// attachment. Unlike [`materialize_session`], this API has no unique-attach
/// fallback: if `witness` is stale it fails before actor construction and can
/// never create a replacement executor with stale surface state.
pub async fn materialize_attached_session_actor_only<B: SessionAgentBuilder + 'static>(
    service: &Arc<PersistentSessionService<B>>,
    adapter: &Arc<MeerkatMachine>,
    witness: RuntimeExecutorAttachmentWitness,
    session: Session,
    request: CreateSessionRequest,
) -> Result<RunResult, SurfaceRuntimeMaterializeError> {
    let reserved_admission = service.reserve_create_session_admission().await?;
    materialize_attached_session_actor_only_with_reserved_admission(
        service,
        adapter,
        witness,
        session,
        request,
        reserved_admission,
    )
    .await
}

/// Prepare the real lazy actor and retain its selected controller before
/// authenticated native input admission. The existing attachment and reserved
/// capacity remain the lifecycle owners; no second agent or client is built.
///
/// Only an empty deferred create is accepted. This function cannot submit a
/// prompt, stage injected content, or start a turn. The trusted ingress owner
/// must subsequently bind the returned actual pin to its final input and
/// authenticate that association before calling native input acceptance.
///
/// This setup entry does not replace ordinary lazy creation. For an already
/// materialized actor, use the service's exact-actor pin query under its turn
/// boundary. An unsupported custom client yields a setup refusal; the
/// registered deferred actor remains managed by its existing lifecycle owner.
pub async fn materialize_attached_session_controller_with_reserved_admission<
    B: SessionAgentBuilder + 'static,
>(
    service: &Arc<PersistentSessionService<B>>,
    adapter: &Arc<MeerkatMachine>,
    witness: RuntimeExecutorAttachmentWitness,
    session: Session,
    request: CreateSessionRequest,
    reserved_admission: crate::RuntimeContextAdmissionGuard,
) -> Result<meerkat_core::ControllerModelClient, SurfaceRuntimeMaterializeError> {
    if request.initial_turn != InitialTurnPolicy::Defer
        || request.deferred_prompt_policy != DeferredPromptPolicy::Discard
        || !matches!(&request.prompt, meerkat_core::ContentInput::Text(text) if text.is_empty())
        || !request.injected_context.is_empty()
        || request
            .build
            .as_ref()
            .is_some_and(|build| build.initial_work_authorization.is_some())
    {
        return Err(SessionError::Unsupported(
            "controller setup requires an empty deferred create before input admission".to_owned(),
        )
        .into());
    }
    let session_id = session.id().clone();
    let _boundary = service
        .acquire_runtime_turn_finalization_guard(&session_id)
        .await;
    if service
        .live_session_actor_witness(&session_id)
        .await
        .is_some()
    {
        return Err(SessionError::Busy { id: session_id }.into());
    }
    materialize_attached_session_actor_only_with_admission_and_boundary_mode(
        service,
        adapter,
        witness,
        session,
        request,
        reserved_admission,
        AttachedActorMaterializationMode::under_turn_boundary(None),
    )
    .await?;
    let actor = service
        .live_session_actor_witness(&session_id)
        .await
        .ok_or_else(|| SessionError::NotFound { id: session_id })?;
    Ok(service
        .pin_controller_client_for_actor_under_runtime_turn_boundary(&actor)
        .await?)
}

/// Reserved-admission variant of [`materialize_attached_session_actor_only`].
pub async fn materialize_attached_session_actor_only_with_reserved_admission<
    B: SessionAgentBuilder + 'static,
>(
    service: &Arc<PersistentSessionService<B>>,
    adapter: &Arc<MeerkatMachine>,
    witness: RuntimeExecutorAttachmentWitness,
    session: Session,
    request: CreateSessionRequest,
    reserved_admission: crate::RuntimeContextAdmissionGuard,
) -> Result<RunResult, SurfaceRuntimeMaterializeError> {
    materialize_attached_session_actor_only_with_admission_and_boundary_mode(
        service,
        adapter,
        witness,
        session,
        request,
        reserved_admission,
        AttachedActorMaterializationMode::ordinary(),
    )
    .await
}

pub async fn materialize_session_with_reserved_admission<F, B: SessionAgentBuilder + 'static>(
    service: &Arc<PersistentSessionService<B>>,
    adapter: &Arc<MeerkatMachine>,
    session: Session,
    request: CreateSessionRequest,
    reserved_admission: crate::RuntimeContextAdmissionGuard,
    executor_factory: F,
) -> Result<RunResult, SurfaceRuntimeMaterializeError>
where
    F: FnOnce(SessionId) -> Box<dyn CoreExecutor> + Send + 'static,
{
    if let Some(witness) = adapter
        .current_executor_attachment_witness(session.id())
        .await
    {
        return materialize_attached_session_actor_only_with_admission_and_boundary_mode(
            service,
            adapter,
            witness,
            session,
            request,
            reserved_admission,
            AttachedActorMaterializationMode::ordinary(),
        )
        .await;
    }

    let (result, pending) = materialize_session_with_reserved_admission_transaction(
        service,
        adapter,
        session,
        request,
        reserved_admission,
        move |session_id, _witness, _actor_witness_slot| executor_factory(session_id),
    )
    .await?;
    pending.commit().await?;
    Ok(result)
}

/// Reserved-admission materialization that transfers the service-minted exact
/// actor witness slot into the executor factory before attachment commit.
///
/// Surfaces whose publication handle is retained by the machine must use this
/// form rather than resolving a live actor later by logical SessionId.
pub async fn materialize_session_with_reserved_admission_and_actor_slot<
    F,
    B: SessionAgentBuilder + 'static,
>(
    service: &Arc<PersistentSessionService<B>>,
    adapter: &Arc<MeerkatMachine>,
    session: Session,
    request: CreateSessionRequest,
    reserved_admission: crate::RuntimeContextAdmissionGuard,
    executor_factory: F,
) -> Result<RunResult, SurfaceRuntimeMaterializeError>
where
    F: FnOnce(
            SessionId,
            RuntimeExecutorAttachmentWitness,
            crate::LiveSessionActorWitnessSlot,
        ) -> Box<dyn CoreExecutor>
        + Send
        + 'static,
{
    if let Some(witness) = adapter
        .current_executor_attachment_witness(session.id())
        .await
    {
        return materialize_attached_session_actor_only_with_admission_and_boundary_mode(
            service,
            adapter,
            witness,
            session,
            request,
            reserved_admission,
            AttachedActorMaterializationMode::ordinary(),
        )
        .await;
    }

    let (result, pending) = materialize_session_with_reserved_admission_transaction(
        service,
        adapter,
        session,
        request,
        reserved_admission,
        move |session_id, witness, actor_witness_slot| {
            executor_factory(session_id, witness, actor_witness_slot)
        },
    )
    .await?;
    pending.commit().await?;
    Ok(result)
}

/// Materialize the exact service actor without choosing a surface executor.
///
/// This is the narrow seam for callers such as realtime-open that must make a
/// deferred session live before their owning surface selects and installs its
/// executor. If an exact executor attachment already exists, only its missing
/// actor is reconstructed. Otherwise the successful actor is committed as
/// unattached so a later surface-specific attachment can consume it without
/// inheriting a generic executor.
pub async fn materialize_session_actor_unattached_with_reserved_admission<
    B: SessionAgentBuilder + 'static,
>(
    service: &Arc<PersistentSessionService<B>>,
    adapter: &Arc<MeerkatMachine>,
    session: Session,
    request: CreateSessionRequest,
    reserved_admission: crate::RuntimeContextAdmissionGuard,
) -> Result<RunResult, SurfaceRuntimeMaterializeError> {
    if let Some(witness) = adapter
        .current_executor_attachment_witness(session.id())
        .await
    {
        return materialize_attached_session_actor_only_with_admission_and_boundary_mode(
            service,
            adapter,
            witness,
            session,
            request,
            reserved_admission,
            AttachedActorMaterializationMode::ordinary(),
        )
        .await;
    }
    let (result, _actor_witness_slot) =
        materialize_session_actor_unattached_with_reserved_admission_and_actor_slot(
            service,
            adapter,
            session,
            request,
            reserved_admission,
        )
        .await?;
    Ok(result)
}

/// Unattached actor materialization that returns the exact service-minted
/// witness slot to the owning surface before any later executor attachment.
///
/// This form is intentionally unique-only. A caller that already owns an
/// attachment must use the prepared actor-recovery path, which refreshes the
/// retained publication handle under that attachment's mutation fence.
pub(crate) async fn materialize_session_actor_unattached_with_reserved_admission_and_actor_slot<
    B: SessionAgentBuilder + 'static,
>(
    service: &Arc<PersistentSessionService<B>>,
    adapter: &Arc<MeerkatMachine>,
    session: Session,
    request: CreateSessionRequest,
    reserved_admission: crate::RuntimeContextAdmissionGuard,
) -> Result<(RunResult, crate::LiveSessionActorWitnessSlot), SurfaceRuntimeMaterializeError> {
    require_unattached_session_actor(adapter, session.id()).await?;
    let mut prepared = adapter
        .prepare_session_materialization(session.id().clone())
        .await
        .map_err(SurfaceRuntimeMaterializeError::RuntimeBindings)?;
    materialize_prepared_session_actor_unattached_with_actor_slot(
        service,
        adapter,
        &mut prepared,
        session,
        request,
        reserved_admission,
    )
    .await
}

/// Materialize using the caller's exact registration claim. The caller retains
/// the lease so cancellation can finish rollback before releasing its admission
/// fence. Successful publication consumes the claim, as in ordinary promotion.
pub async fn materialize_prepared_session_actor_unattached_with_actor_slot<
    B: SessionAgentBuilder + 'static,
>(
    service: &Arc<PersistentSessionService<B>>,
    adapter: &Arc<MeerkatMachine>,
    prepared: &mut PreparedSessionMaterialization,
    session: Session,
    request: CreateSessionRequest,
    reserved_admission: crate::RuntimeContextAdmissionGuard,
) -> Result<(RunResult, crate::LiveSessionActorWitnessSlot), SurfaceRuntimeMaterializeError> {
    ensure_materialized_session_id_matches(prepared.session_id(), session.id())?;
    require_unattached_session_actor(adapter, session.id()).await?;

    let (result, actor_witness_slot) =
        materialize_prepared_session_actor_transaction_with_admission(
            service,
            adapter,
            prepared,
            session,
            request,
            reserved_admission,
        )
        .await?;
    let actor_witness_is_exact = actor_witness_slot
        .witness()
        .is_some_and(|witness| witness.session_id() == &result.session_id && witness.is_live());
    if !actor_witness_is_exact {
        rollback_prepared_runtime_registration(prepared).await;
        return Err(SurfaceRuntimeMaterializeError::RuntimeDriver(
            RuntimeDriverError::ValidationFailed {
                reason: format!(
                    "unattached actor materialization for session {} did not publish matching live actor authority",
                    result.session_id
                ),
            },
        ));
    }
    prepared.commit_actor_unattached().await?;
    Ok((result, actor_witness_slot))
}

async fn require_unattached_session_actor(
    adapter: &Arc<MeerkatMachine>,
    session_id: &SessionId,
) -> Result<(), SurfaceRuntimeMaterializeError> {
    if let Some(witness) = adapter
        .current_executor_attachment_witness(session_id)
        .await
    {
        return Err(SurfaceRuntimeMaterializeError::RuntimeDriver(
            RuntimeDriverError::ValidationFailed {
                reason: format!(
                    "unattached actor materialization cannot replace committed attachment {witness:?}"
                ),
            },
        ));
    }
    Ok(())
}

/// Reserved-admission actor reconstruction for a runtime executor that already
/// owns the service's stable, non-reentrant turn-finalization boundary.
///
/// This is deliberately actor-only: returning a pending executor attachment
/// while the caller holds that boundary would allow a second loop to escape
/// the boundary or deadlock its commit. `executor_factory` is retained only for
/// source compatibility and is never invoked.
pub async fn materialize_session_with_reserved_admission_under_runtime_turn_boundary<
    F,
    B: SessionAgentBuilder + 'static,
>(
    service: &Arc<PersistentSessionService<B>>,
    adapter: &Arc<MeerkatMachine>,
    session: Session,
    request: CreateSessionRequest,
    reserved_admission: crate::RuntimeContextAdmissionGuard,
    executor_factory: F,
) -> Result<RunResult, SurfaceRuntimeMaterializeError>
where
    F: FnOnce(SessionId) -> Box<dyn CoreExecutor>,
{
    drop(executor_factory);
    let session_id = session.id().clone();
    let witness = adapter
        .current_executor_attachment_witness(&session_id)
        .await
        .ok_or_else(|| {
            SurfaceRuntimeMaterializeError::RuntimeDriver(
                RuntimeDriverError::ValidationFailed {
                    reason: format!(
                        "actor-only materialization under a runtime turn boundary requires an existing committed executor attachment for session {session_id}"
                    ),
                },
            )
        })?;
    materialize_attached_session_actor_only_with_admission_and_boundary_mode(
        service,
        adapter,
        witness,
        session,
        request,
        reserved_admission,
        AttachedActorMaterializationMode::under_turn_boundary(None),
    )
    .await
}

/// Actor-only materialization under the runtime loop's already-held turn
/// boundary, with an exact surface publication refresh performed under the
/// same prepared attachment mutation fence.
pub async fn materialize_session_with_reserved_admission_under_runtime_turn_boundary_and_publication_refresh<
    B: SessionAgentBuilder + 'static,
>(
    service: &Arc<PersistentSessionService<B>>,
    adapter: &Arc<MeerkatMachine>,
    session: Session,
    request: CreateSessionRequest,
    reserved_admission: crate::RuntimeContextAdmissionGuard,
    publication_refresh: AttachedActorPublicationRefreshFn,
) -> Result<RunResult, SurfaceRuntimeMaterializeError> {
    let session_id = session.id().clone();
    let witness = adapter
        .current_executor_attachment_witness(&session_id)
        .await
        .ok_or_else(|| {
            SurfaceRuntimeMaterializeError::RuntimeDriver(
                RuntimeDriverError::ValidationFailed {
                    reason: format!(
                        "actor-only materialization under a runtime turn boundary requires an existing committed executor attachment for session {session_id}"
                    ),
                },
            )
        })?;
    materialize_attached_session_actor_only_with_admission_and_boundary_mode(
        service,
        adapter,
        witness,
        session,
        request,
        reserved_admission,
        AttachedActorMaterializationMode::under_turn_boundary(Some(publication_refresh)),
    )
    .await
}

async fn materialize_session_with_reserved_admission_transaction<
    F,
    B: SessionAgentBuilder + 'static,
>(
    service: &Arc<PersistentSessionService<B>>,
    adapter: &Arc<MeerkatMachine>,
    session: Session,
    request: CreateSessionRequest,
    reserved_admission: crate::RuntimeContextAdmissionGuard,
    executor_factory: F,
) -> Result<(RunResult, PendingRuntimeExecutorAttachment), SurfaceRuntimeMaterializeError>
where
    F: FnOnce(
            SessionId,
            RuntimeExecutorAttachmentWitness,
            crate::LiveSessionActorWitnessSlot,
        ) -> Box<dyn CoreExecutor>
        + Send
        + 'static,
{
    let (result, mut prepared, actor_witness_slot) =
        materialize_unique_session_actor_transaction_with_admission(
            service,
            adapter,
            session,
            request,
            reserved_admission,
        )
        .await?;

    let executor_session_id = result.session_id.clone();
    let attachment = match prepared
        .ensure_executor_attachment(move |witness| {
            executor_factory(executor_session_id, witness, actor_witness_slot)
        })
        .await
    {
        Ok(EnsureRuntimeExecutorAttachment::Pending(pending)) => pending,
        Ok(EnsureRuntimeExecutorAttachment::Existing(witness)) => {
            rollback_prepared_runtime_registration(&mut prepared).await;
            return Err(SurfaceRuntimeMaterializeError::RuntimeDriver(
                RuntimeDriverError::ValidationFailed {
                    reason: format!(
                        "unique session materialization unexpectedly found committed attachment {witness:?}"
                    ),
                },
            ));
        }
        Err(error) => {
            rollback_prepared_runtime_registration(&mut prepared).await;
            return Err(SurfaceRuntimeMaterializeError::RuntimeDriver(error));
        }
    };

    Ok((result, attachment))
}

async fn materialize_unique_session_actor_transaction_with_admission<
    B: SessionAgentBuilder + 'static,
>(
    service: &Arc<PersistentSessionService<B>>,
    adapter: &Arc<MeerkatMachine>,
    session: Session,
    request: CreateSessionRequest,
    reserved_admission: crate::RuntimeContextAdmissionGuard,
) -> Result<
    (
        RunResult,
        PreparedSessionMaterialization,
        crate::LiveSessionActorWitnessSlot,
    ),
    SurfaceRuntimeMaterializeError,
> {
    let prepared_session_id = session.id().clone();
    let mut prepared = match adapter
        .prepare_session_materialization(prepared_session_id.clone())
        .await
    {
        Ok(prepared) => prepared,
        Err(error) => {
            return Err(SurfaceRuntimeMaterializeError::RuntimeBindings(error));
        }
    };
    let (result, actor_witness_slot) =
        materialize_prepared_session_actor_transaction_with_admission(
            service,
            adapter,
            &mut prepared,
            session,
            request,
            reserved_admission,
        )
        .await?;
    Ok((result, prepared, actor_witness_slot))
}

async fn materialize_prepared_session_actor_transaction_with_admission<
    B: SessionAgentBuilder + 'static,
>(
    service: &Arc<PersistentSessionService<B>>,
    adapter: &Arc<MeerkatMachine>,
    prepared: &mut PreparedSessionMaterialization,
    session: Session,
    mut request: CreateSessionRequest,
    reserved_admission: crate::RuntimeContextAdmissionGuard,
) -> Result<(RunResult, crate::LiveSessionActorWitnessSlot), SurfaceRuntimeMaterializeError> {
    let prepared_session_id = session.id().clone();
    let actor_witness_slot = crate::LiveSessionActorWitnessSlot::default();
    if let Err(error) = install_prepared_runtime_interrupt_handle_for_actor_slot(
        service,
        adapter,
        prepared.bindings(),
        actor_witness_slot.clone(),
    )
    .await
    {
        rollback_prepared_runtime_registration(prepared).await;
        return Err(SurfaceRuntimeMaterializeError::RuntimeDriver(error));
    }

    let mut build = request.build.unwrap_or_default();
    build.resume_session = Some(session);
    build.runtime_build_mode =
        meerkat_core::RuntimeBuildMode::SessionOwned(prepared.bindings_clone());
    request.build = Some(build);
    let (request, initial_turn) = split_runtime_backed_eager_create_request(request);

    let create_result = service
        .create_session_with_reserved_admission_and_actor_witness(
            request,
            reserved_admission,
            &actor_witness_slot,
        )
        .await;
    // Refused before it admitted anything: the rollback keeps every input the
    // registration recovered, so a held durable tail stays held with its
    // inputs open. The inputs bound to a run the registration marked
    // resumable whose stop was asked still end as stopped.
    let result = match create_result {
        Ok(result) => result,
        Err(error) => {
            rollback_prepared_runtime_registration(prepared).await;
            return Err(SurfaceRuntimeMaterializeError::Session(error));
        }
    };

    if let Err(error) =
        ensure_materialized_session_id_matches(&prepared_session_id, &result.session_id)
    {
        rollback_prepared_runtime_registration(prepared).await;
        return Err(error);
    }

    let result = match initial_turn {
        Some(initial_turn) => match run_runtime_backed_initial_turn_with_machine_boundary_mode(
            service,
            adapter,
            &prepared_session_id,
            initial_turn,
            false,
        )
        .await
        {
            Ok(result) => result,
            Err(error) => {
                if materialize_error_preserves_runtime_session(
                    service,
                    &prepared_session_id,
                    &error,
                )
                .await
                {
                    prepared
                        .commit_actor_unattached()
                        .await
                        .map_err(SurfaceRuntimeMaterializeError::RuntimeDriver)?;
                } else {
                    rollback_prepared_runtime_registration(prepared).await;
                }
                return Err(error);
            }
        },
        None => result,
    };

    if let Err(error) =
        ensure_materialized_session_id_matches(&prepared_session_id, &result.session_id)
    {
        rollback_prepared_runtime_registration(prepared).await;
        return Err(error);
    }

    Ok((result, actor_witness_slot))
}

struct AttachedActorMaterializationMode {
    turn_boundary_already_held: bool,
    publication_refresh: Option<AttachedActorPublicationRefreshFn>,
}

impl AttachedActorMaterializationMode {
    const fn ordinary() -> Self {
        Self {
            turn_boundary_already_held: false,
            publication_refresh: None,
        }
    }

    const fn under_turn_boundary(
        publication_refresh: Option<AttachedActorPublicationRefreshFn>,
    ) -> Self {
        Self {
            turn_boundary_already_held: true,
            publication_refresh,
        }
    }
}

async fn materialize_attached_session_actor_only_with_admission_and_boundary_mode<
    B: SessionAgentBuilder + 'static,
>(
    service: &Arc<PersistentSessionService<B>>,
    adapter: &Arc<MeerkatMachine>,
    witness: RuntimeExecutorAttachmentWitness,
    session: Session,
    mut request: CreateSessionRequest,
    reserved_admission: crate::RuntimeContextAdmissionGuard,
    mode: AttachedActorMaterializationMode,
) -> Result<RunResult, SurfaceRuntimeMaterializeError> {
    let AttachedActorMaterializationMode {
        turn_boundary_already_held,
        publication_refresh,
    } = mode;
    let expected_session_id = session.id().clone();
    if witness.session_id() != &expected_session_id {
        return Err(SurfaceRuntimeMaterializeError::RuntimeDriver(
            RuntimeDriverError::StaleAuthority {
                reason: format!(
                    "executor attachment witness for session {} cannot recover actor {}",
                    witness.session_id(),
                    expected_session_id
                ),
            },
        ));
    }

    // Canonical lifecycle lock order is service turn-finalization boundary B
    // before machine mutation fence M. Unregister releases M before acquiring
    // B for surface cleanup, so actor recovery must never hold M while waiting
    // for an ordinary service create to acquire B.
    let locally_owned_turn_boundary = if turn_boundary_already_held {
        None
    } else {
        Some(
            service
                .acquire_runtime_turn_finalization_guard(&expected_session_id)
                .await,
        )
    };
    let (session, resume_preparation) = match service
        .prepare_actor_session_seed(&request)
        .await?
    {
        meerkat_session::PreparedActorSessionSeed::FreshGenerationZero => (session, None),
        meerkat_session::PreparedActorSessionSeed::DurableCommitted { resume } => match resume {
            meerkat_session::PreparedCommittedBoundaryResume::Materializable {
                session,
                materialization:
                    meerkat_session::PreparedCommittedBoundaryResumeMaterialization::Active,
                preparation,
                ..
            } => (*session, Some(preparation)),
            meerkat_session::PreparedCommittedBoundaryResume::Materializable {
                materialization:
                    meerkat_session::PreparedCommittedBoundaryResumeMaterialization::Revivable,
                ..
            }
            | meerkat_session::PreparedCommittedBoundaryResume::Unavailable { .. } => {
                return Err(SurfaceRuntimeMaterializeError::Session(
                    meerkat_core::service::SessionError::NotFound {
                        id: expected_session_id,
                    },
                ));
            }
            meerkat_session::PreparedCommittedBoundaryResume::CommittedBoundaryUnprovable {
                ..
            } => {
                return Err(SurfaceRuntimeMaterializeError::Session(
                    meerkat_core::service::SessionError::DurableTailHeldForRecovery {
                        id: expected_session_id,
                    },
                ));
            }
            meerkat_session::PreparedCommittedBoundaryResume::AuthorityChangedDuringMaterialization {
                ..
            } => {
                return Err(SurfaceRuntimeMaterializeError::Session(
                    meerkat_core::service::SessionError::DurableEvidenceQuarantined {
                        id: expected_session_id,
                    },
                ));
            }
        },
    };
    // Actor-only recovery preserves the already-serving attachment and does
    // not normalize durable lifecycle state. A durable owner receipt therefore
    // crosses this in-memory M claim unchanged and is revalidated exactly by
    // the persistent service when actor B is inserted. The owner-proven fresh
    // generation-zero path intentionally carries no receipt.
    let mut prepared = adapter
        .prepare_attached_session_actor_recovery(&witness)
        .await?;
    let mut build = request.build.unwrap_or_default();
    build.resume_session = Some(session);
    build.runtime_build_mode =
        meerkat_core::RuntimeBuildMode::SessionOwned(prepared.bindings_clone());
    request.build = Some(build);
    let (request, initial_turn) = split_runtime_backed_eager_create_request(request);

    let actor_witness_slot = crate::LiveSessionActorWitnessSlot::default();
    let result = service
        .create_session_with_reserved_admission_and_actor_witness_under_runtime_turn_boundary(
            request,
            reserved_admission,
            resume_preparation,
            &actor_witness_slot,
        )
        .await?;
    ensure_materialized_session_id_matches(&expected_session_id, &result.session_id)?;

    let actor_witness = actor_witness_slot.witness().ok_or_else(|| {
        SurfaceRuntimeMaterializeError::RuntimeDriver(RuntimeDriverError::ValidationFailed {
            reason: format!(
                "session service did not publish exact actor authority for recovered session {expected_session_id}"
            ),
        })
    })?;
    if actor_witness.session_id() != &expected_session_id || !actor_witness.is_live() {
        return Err(SurfaceRuntimeMaterializeError::RuntimeDriver(
            RuntimeDriverError::StaleAuthority {
                reason: format!(
                    "session service published stale or mismatched actor authority for recovered session {expected_session_id}"
                ),
            },
        ));
    }
    let publication_handle = match publication_refresh {
        Some(publication_refresh) => match publication_refresh(
            prepared.witness(),
            actor_witness.clone(),
            actor_witness_slot.clone(),
        ) {
            Ok(publication_handle) => publication_handle,
            Err(error) => {
                let cleanup_error = service
                    .discard_live_session_actor_under_runtime_turn_boundary(&actor_witness)
                    .await
                    .err();
                return Err(SurfaceRuntimeMaterializeError::RuntimeDriver(
                    match cleanup_error {
                        Some(cleanup_error) => RuntimeDriverError::Internal(format!(
                            "{error}; exact recovered actor cleanup also failed: {cleanup_error}"
                        )),
                        None => error,
                    },
                ));
            }
        },
        None => persistent_runtime_publication_handle(Arc::clone(service), actor_witness.clone()),
    };

    // Actor publication is the only lifecycle fact owned by this path. The
    // exact executor already serves and must never be replaced or rolled back.
    if let Err(error) = prepared
        .replace_publication_handle_for_recovered_actor(publication_handle)
        .await
    {
        let cleanup_error = service
            .discard_live_session_actor_under_runtime_turn_boundary(&actor_witness)
            .await
            .err();
        return Err(SurfaceRuntimeMaterializeError::RuntimeDriver(
            match cleanup_error {
                Some(cleanup_error) => RuntimeDriverError::Internal(format!(
                    "{error}; exact recovered actor cleanup also failed: {cleanup_error}"
                )),
                None => error,
            },
        ));
    }
    if let Err(error) = prepared.commit_actor() {
        let cleanup_error = service
            .discard_live_session_actor_under_runtime_turn_boundary(&actor_witness)
            .await
            .err();
        return Err(SurfaceRuntimeMaterializeError::RuntimeDriver(
            match cleanup_error {
                Some(cleanup_error) => RuntimeDriverError::Internal(format!(
                    "{error}; exact recovered actor cleanup also failed: {cleanup_error}"
                )),
                None => error,
            },
        ));
    }
    drop(locally_owned_turn_boundary);

    let result = match initial_turn {
        Some(initial_turn) => {
            run_runtime_backed_initial_turn_with_machine_boundary_mode(
                service,
                adapter,
                &expected_session_id,
                initial_turn,
                turn_boundary_already_held,
            )
            .await?
        }
        None => result,
    };
    ensure_materialized_session_id_matches(&expected_session_id, &result.session_id)?;
    Ok(result)
}

pub async fn install_prepared_runtime_interrupt_handle<B: SessionAgentBuilder + 'static>(
    service: &Arc<PersistentSessionService<B>>,
    adapter: &Arc<MeerkatMachine>,
    bindings: &meerkat_core::SessionRuntimeBindings,
) -> Result<(), RuntimeDriverError> {
    let session_id = bindings.session_id();
    adapter
        .install_prepared_session_executor_handles(
            bindings,
            Arc::new(PersistentRuntimeInterruptHandle {
                service: Arc::clone(service),
                adapter: Arc::clone(adapter),
                session_id: session_id.clone(),
            }),
            persistent_runtime_post_stop_cleanup_handle(Arc::clone(service), session_id.clone()),
        )
        .await
}

/// Install prepared runtime handles whose cleanup is bound to the exact actor
/// witness later published into `actor_witness_slot` by the session service.
pub async fn install_prepared_runtime_interrupt_handle_for_actor_slot<
    B: SessionAgentBuilder + 'static,
>(
    service: &Arc<PersistentSessionService<B>>,
    adapter: &Arc<MeerkatMachine>,
    bindings: &meerkat_core::SessionRuntimeBindings,
    actor_witness_slot: crate::LiveSessionActorWitnessSlot,
) -> Result<(), RuntimeDriverError> {
    let session_id = bindings.session_id();
    adapter
        .install_prepared_session_executor_handles(
            bindings,
            Arc::new(PersistentRuntimeInterruptHandle {
                service: Arc::clone(service),
                adapter: Arc::clone(adapter),
                session_id: session_id.clone(),
            }),
            persistent_runtime_post_stop_cleanup_handle_for_actor_slot(
                Arc::clone(service),
                session_id.clone(),
                actor_witness_slot,
            ),
        )
        .await
}

#[cfg(feature = "comms")]
pub async fn configure_peer_ingress<B: SessionAgentBuilder + 'static>(
    adapter: &Arc<MeerkatMachine>,
    service: &Arc<PersistentSessionService<B>>,
    session_id: &SessionId,
    keep_alive: bool,
) -> Result<(), RuntimeDriverError> {
    let comms_rt = service.comms_runtime(session_id).await;
    adapter
        .update_peer_ingress_context(session_id, keep_alive, comms_rt)
        .await
        .map(|_spawned| ())
}

/// Construct a lower-level persistent executor without actor publication
/// authority.
///
/// This intentionally returns no terminal-publication handle until the caller
/// binds a service-minted witness or slot. Bundled materialization surfaces
/// use the actor-slot transaction instead. Embedders that need terminal
/// publication must construct [`PersistentRuntimeExecutor`] directly and bind
/// `with_publication_actor_witness` or `with_publication_actor_slot` before
/// handing it to the machine.
pub fn default_persistent_executor<B: SessionAgentBuilder + 'static>(
    service: Arc<PersistentSessionService<B>>,
    adapter: Arc<MeerkatMachine>,
    session_id: SessionId,
) -> Box<dyn CoreExecutor> {
    Box::new(PersistentRuntimeExecutor::new(service, adapter, session_id))
}

/// Compile-time guard that the runtime-backed executor + schedule-host layer
/// stay generic over the session-agent builder `B` (not re-pinned to a concrete
/// `FactoryAgentBuilder`). Embedders with a custom builder — e.g. meta's
/// callback builder that materializes/resumes sessions through their host SDK —
/// must be able to drive runtime-backed sessions and scheduled firing through
/// their own build path. If these are ever re-pinned to a concrete builder this
/// fails to compile.
#[cfg(test)]
#[allow(dead_code)]
fn assert_runtime_backed_is_builder_generic<B: SessionAgentBuilder + 'static>(
    service: Arc<PersistentSessionService<B>>,
    adapter: Arc<MeerkatMachine>,
    session_id: SessionId,
) -> Box<dyn CoreExecutor> {
    default_persistent_executor::<B>(service, adapter, session_id)
}

/// WorkGraph-enabled sibling of [`default_persistent_executor`]. It carries
/// the same explicit fail-closed publication contract.
pub fn default_persistent_executor_with_workgraph_service<B: SessionAgentBuilder + 'static>(
    service: Arc<PersistentSessionService<B>>,
    adapter: Arc<MeerkatMachine>,
    session_id: SessionId,
    workgraph_service: WorkGraphService,
) -> Box<dyn CoreExecutor> {
    Box::new(PersistentRuntimeExecutor::new_with_workgraph_service(
        service,
        adapter,
        session_id,
        workgraph_service,
    ))
}

/// A host's selection for one action. The register must be bound to the
/// participant and have a current instruction reader. The executor supplies
/// the destination session independently of the selection.
#[derive(Clone)]
pub struct WorkInstructionSelection {
    /// Register authorized to read this instruction for this participant.
    pub register: crate::WorkRegisterService,
    /// Applied operator instruction in the destination session.
    pub slot: meerkat_core::InstructionSlot,
    /// Responsibility under which the instruction was proposed.
    pub responsibility: crate::WorkResponsibilityId,
    /// Proposal recording that instruction.
    pub proposal: crate::WorkProposalId,
    /// Particular approval to verify.
    pub ruling: crate::WorkRulingId,
    /// Work item the action affects.
    pub work: crate::WorkItemId,
    /// Topic of the action.
    pub topic: crate::WorkDecisionTopic,
}

/// An action whose sole applicable ruling the model may see. The executor
/// supplies the session. The register verifies the current instruction in
/// that session and rejects ambiguity before delivering any reference.
#[derive(Clone)]
pub struct WorkInstructionAction {
    /// Participant-bound register with an authorized current reader.
    pub register: crate::WorkRegisterService,
    /// Applied operator instruction in the destination session.
    pub slot: meerkat_core::InstructionSlot,
    /// Work item the action affects.
    pub work: crate::WorkItemId,
    /// Topic of this particular action.
    pub topic: crate::WorkDecisionTopic,
}

/// An action whose ruling metadata the host may disclose to this model.
/// The bound reader is checked again on every selected input. A digest
/// cannot attest to an instruction in the destination session.
#[derive(Clone)]
pub struct WorkDecisionDigestSelection {
    /// Register bound to the participant for this session.
    pub register: crate::WorkRegisterService,
    /// Work item affected by this action.
    pub work: crate::WorkItemId,
    /// Exact topic for the lookup.
    pub topic: crate::WorkDecisionTopic,
}

enum InstructionLookup {
    Exact(WorkInstructionSelection),
    Action(WorkInstructionAction),
    Digest(WorkDecisionDigestSelection),
}

type InstructionSelector = dyn Fn(&SessionId, &meerkat_core::lifecycle::InputId) -> Option<InstructionLookup>
    + Send
    + Sync;

fn fresh_instruction_input(
    first: Option<meerkat_core::lifecycle::RunFirstDispatch>,
    primitive: &RunPrimitive,
) -> Option<&meerkat_core::lifecycle::InputId> {
    use meerkat_core::lifecycle::run_primitive::{RunApplyBoundary, RuntimeExecutionKind};
    let [input] = primitive.contributing_input_ids() else {
        return None;
    };
    if primitive.apply_boundary() != RunApplyBoundary::RunStart
        || super::WorkGraphAttentionTurnDispatch::of(first, primitive)
            != super::WorkGraphAttentionTurnDispatch::First
        || matches!(
            primitive
                .turn_metadata()
                .and_then(|metadata| metadata.execution_kind),
            Some(RuntimeExecutionKind::ResumePending)
        )
    {
        return None;
    }
    Some(input)
}

impl InstructionLookup {
    async fn attach_current(&self, session: &SessionId, request: &mut StartTurnRequest) {
        let reference = match self {
            Self::Exact(selection) => selection
                .register
                .current_operator_instruction_context(&crate::WorkInstructionContextRequest {
                    session,
                    slot: &selection.slot,
                    responsibility: &selection.responsibility,
                    proposal: &selection.proposal,
                    ruling: &selection.ruling,
                    work: &selection.work,
                    topic: &selection.topic,
                })
                .await
                .ok(),
            Self::Action(action) => action
                .register
                .current_operator_instruction_context_for_action(
                    session,
                    &action.slot,
                    &action.work,
                    &action.topic,
                )
                .await
                .ok(),
            Self::Digest(selection) => {
                let Ok(snapshot) = selection
                    .register
                    .readback_for_work_in_seat(&selection.work)
                    .await
                else {
                    return;
                };
                if snapshot
                    .operative_for_action(&selection.work, &selection.topic)
                    .next()
                    .is_none()
                {
                    return;
                }
                snapshot
                    .decision_digest_for_action(&selection.work, &selection.topic)
                    .ok()
            }
        };
        // This optional reference is informational. An unavailable or
        // unrelated citation gives the model nothing and grants nothing.
        let Some(reference) = reference else {
            return;
        };
        let contexts = &mut request
            .runtime
            .turn_metadata
            .get_or_insert_with(Default::default)
            .request_only_context;
        if !contexts.contains(&reference) {
            contexts.push(reference);
        }
    }
}

pub struct PersistentRuntimeExecutor<B: SessionAgentBuilder> {
    instruction_selector: Option<Box<InstructionSelector>>,
    service: Arc<PersistentSessionService<B>>,
    adapter: Arc<MeerkatMachine>,
    session_id: SessionId,
    attachment_witness: Option<RuntimeExecutorAttachmentWitness>,
    workgraph_service: Option<WorkGraphService>,
    publication_actor: Option<PersistentRuntimePublicationActor>,
    /// What the runtime's loop stated of the dispatch it makes next.
    stated_first_dispatch: super::StatedRunFirstDispatch,
}

struct PersistentRuntimeBoundaryHandle<B: SessionAgentBuilder> {
    service: Arc<PersistentSessionService<B>>,
    adapter: Arc<MeerkatMachine>,
    session_id: SessionId,
}

#[async_trait::async_trait]
impl<B: SessionAgentBuilder + 'static> CoreExecutorBoundaryHandle
    for PersistentRuntimeBoundaryHandle<B>
{
    async fn cancel_after_boundary(
        &self,
        expected_run_id: &meerkat_core::RunId,
        _reason: String,
    ) -> Result<(), CoreExecutorError> {
        self.service
            .cancel_after_boundary_with_machine_authority(
                &self.session_id,
                expected_run_id,
                self.adapter.session_control_authority(),
            )
            .await
            .or_else(|error| match error {
                SessionError::NotRunning { .. } => Ok(()),
                error => Err(error),
            })
            .map_err(|error| CoreExecutorError::control_failed_runtime(error.to_string()))
    }

    async fn prepare_turn_boundary_delivery(
        &self,
        expected_run_id: &meerkat_core::RunId,
        delivery: meerkat_core::TurnBoundaryDelivery,
    ) -> Result<
        meerkat_core::lifecycle::CoreBoundaryStageOutput,
        meerkat_core::lifecycle::CoreBoundaryStageError,
    > {
        self.service
            .prepare_live_transient_turn_context_boundary(
                &self.session_id,
                expected_run_id,
                delivery,
            )
            .await
    }
}

struct PersistentRuntimeInterruptHandle<B: SessionAgentBuilder> {
    service: Arc<PersistentSessionService<B>>,
    adapter: Arc<MeerkatMachine>,
    session_id: SessionId,
}

struct PersistentRuntimePublicationHandle<B: SessionAgentBuilder> {
    service: Arc<PersistentSessionService<B>>,
    actor: PersistentRuntimePublicationActor,
}

#[derive(Clone)]
enum PersistentRuntimePublicationActor {
    Witness(crate::LiveSessionActorWitness),
    Slot {
        expected_session_id: SessionId,
        slot: crate::LiveSessionActorWitnessSlot,
    },
}

impl PersistentRuntimePublicationActor {
    /// The session of the bound actor.
    fn session_id(&self) -> &SessionId {
        match self {
            Self::Witness(witness) => witness.session_id(),
            Self::Slot {
                expected_session_id,
                ..
            } => expected_session_id,
        }
    }

    /// The bound actor's identity: the witness, or the slot's once the service
    /// published it for this session. Resolves and formats nothing.
    fn actor_identity(&self) -> Option<meerkat_core::lifecycle::CoreExecutorActorIdentity> {
        match self {
            Self::Witness(witness) => Some(witness.executor_actor_identity()),
            Self::Slot {
                expected_session_id,
                slot,
            } => slot
                .witness()
                .filter(|witness| witness.session_id() == expected_session_id)
                .map(|witness| witness.executor_actor_identity()),
        }
    }

    fn witness(&self) -> Result<crate::LiveSessionActorWitness, CoreExecutorError> {
        match self {
            Self::Witness(witness) => Ok(witness.clone()),
            Self::Slot {
                expected_session_id,
                slot,
            } => {
                let witness = slot.witness().ok_or_else(|| {
                    CoreExecutorError::control_failed_runtime(format!(
                        "terminal publication refused because the service has not published the exact actor witness for session {expected_session_id}"
                    ))
                })?;
                if witness.session_id() != expected_session_id {
                    return Err(CoreExecutorError::control_failed_runtime(format!(
                        "terminal publication actor witness for session {} was published into the slot for session {expected_session_id}",
                        witness.session_id()
                    )));
                }
                Ok(witness)
            }
        }
    }
}

struct PersistentRuntimePostStopCleanupHandle<B: SessionAgentBuilder> {
    service: Arc<PersistentSessionService<B>>,
    session_id: SessionId,
    actor_witness_slot: Option<crate::LiveSessionActorWitnessSlot>,
    prepared_actor_witness: OnceLock<Option<crate::LiveSessionActorWitness>>,
}

struct PersistentRuntimeTurnFinalizationBoundaryHandle<B: SessionAgentBuilder> {
    service: Arc<PersistentSessionService<B>>,
    session_id: SessionId,
}

/// Build the cloneable terminal-publication authority for a persistent
/// runtime-backed session.
///
/// Surface-specific executors use this handle for lifecycle paths that run
/// outside their mutable executor loop (for example, stop terminalization).
pub fn persistent_runtime_publication_handle<B: SessionAgentBuilder + 'static>(
    service: Arc<PersistentSessionService<B>>,
    actor_witness: crate::LiveSessionActorWitness,
) -> Arc<dyn CoreExecutorPublicationHandle> {
    Arc::new(PersistentRuntimePublicationHandle {
        service,
        actor: PersistentRuntimePublicationActor::Witness(actor_witness),
    })
}

/// Build terminal-publication authority for an actor-materialization
/// transaction whose exact service-minted witness has not been published yet.
///
/// Publication fails closed while the slot is empty. Once populated, every
/// callback remains bound to that one actor incarnation and never resolves a
/// replacement through the logical `SessionId`.
pub fn persistent_runtime_publication_handle_for_actor_slot<B: SessionAgentBuilder + 'static>(
    service: Arc<PersistentSessionService<B>>,
    expected_session_id: SessionId,
    actor_witness_slot: crate::LiveSessionActorWitnessSlot,
) -> Arc<dyn CoreExecutorPublicationHandle> {
    Arc::new(PersistentRuntimePublicationHandle {
        service,
        actor: PersistentRuntimePublicationActor::Slot {
            expected_session_id,
            slot: actor_witness_slot,
        },
    })
}

/// Build the cloneable service-side cleanup authority retained by the runtime
/// entry until its exact generated unregister transaction completes.
pub fn persistent_runtime_post_stop_cleanup_handle<B: SessionAgentBuilder + 'static>(
    service: Arc<PersistentSessionService<B>>,
    session_id: SessionId,
) -> Arc<dyn CoreExecutorPostStopCleanupHandle> {
    Arc::new(PersistentRuntimePostStopCleanupHandle {
        service,
        session_id,
        actor_witness_slot: None,
        prepared_actor_witness: OnceLock::new(),
    })
}

/// Build exact service-side cleanup authority for an actor-materialization
/// transaction.
///
/// The slot is populated by `PersistentSessionService` at the actor registry
/// insertion boundary.  Cleanup that runs before publication is a no-op;
/// cleanup that runs afterwards compare-and-removes only that incarnation.
pub fn persistent_runtime_post_stop_cleanup_handle_for_actor_slot<
    B: SessionAgentBuilder + 'static,
>(
    service: Arc<PersistentSessionService<B>>,
    session_id: SessionId,
    actor_witness_slot: crate::LiveSessionActorWitnessSlot,
) -> Arc<dyn CoreExecutorPostStopCleanupHandle> {
    Arc::new(PersistentRuntimePostStopCleanupHandle {
        service,
        session_id,
        actor_witness_slot: Some(actor_witness_slot),
        prepared_actor_witness: OnceLock::new(),
    })
}

/// Build the shared pre-dequeue realization handle for one runtime-backed
/// session.
///
/// Re-exported from `meerkat_runtime`, which owns the single implementation.
/// It lives there because the handle needs only the `MeerkatMachine` and the
/// session id, and because the mob provisioner must return the SAME handle
/// while depending on the runtime rather than on this crate's `session-store`
/// feature. Keeping this name here, with its `_with_host_runtime_check`
/// variant below, preserves the one helper every surface calls.
pub use meerkat_runtime::persistent_runtime_pre_dequeue_handle;

/// Build the same shared pre-dequeue realization handle with a surface's
/// lost host runtime check as its precondition.
///
/// Re-exported from `meerkat_runtime` beside the handle it builds: the one
/// implementation asks the check before it realizes anything, so a surface
/// whose sessions run on the host's runtime supplies the check instead of
/// wrapping the handle.
pub use meerkat_runtime::persistent_runtime_pre_dequeue_handle_with_host_runtime_check;

/// A surface's lost host runtime check for the shared pre-dequeue handle,
/// re-exported from `meerkat_runtime`.
pub use meerkat_runtime::PreDequeueHostRuntimeCheck;

/// Build the endpoint that records typed system notices in one session's
/// durable transcript without a turn.
///
/// The runtime calls it at the pre-dequeue position (turn-finalization
/// boundary held, actor idle), for example to record that a run interrupted
/// by an abrupt host stop was settled instead of replayed, so the model sees
/// it on the next real turn without an extra model call. Every runtime-backed
/// surface returns this one implementation.
pub fn persistent_runtime_transcript_notice_handle<B: SessionAgentBuilder + 'static>(
    service: Arc<PersistentSessionService<B>>,
    session_id: SessionId,
) -> Arc<dyn meerkat_core::lifecycle::CoreExecutorTranscriptNoticeHandle> {
    Arc::new(PersistentRuntimeTranscriptNoticeHandle {
        service,
        session_id,
    })
}

struct PersistentRuntimeTranscriptNoticeHandle<B: SessionAgentBuilder> {
    service: Arc<PersistentSessionService<B>>,
    session_id: SessionId,
}

#[async_trait::async_trait]
impl<B: SessionAgentBuilder + 'static> meerkat_core::lifecycle::CoreExecutorTranscriptNoticeHandle
    for PersistentRuntimeTranscriptNoticeHandle<B>
{
    async fn append_system_notice_under_turn_finalization_boundary(
        &self,
        record: meerkat_core::types::SystemNoticeRecord,
    ) -> Result<(), CoreExecutorError> {
        self.service
            .append_system_notice_under_runtime_turn_boundary(&self.session_id, record)
            .await
            .map(|_| ())
            .map_err(|error| CoreExecutorError::control_failed_runtime(error.to_string()))
    }
}

/// Build the stable outer mutation boundary shared by runtime-loop, direct,
/// and non-turn session writers for one SessionId.
pub fn persistent_runtime_turn_finalization_boundary_handle<B: SessionAgentBuilder + 'static>(
    service: Arc<PersistentSessionService<B>>,
    session_id: SessionId,
) -> Arc<dyn CoreExecutorTurnFinalizationBoundaryHandle> {
    Arc::new(PersistentRuntimeTurnFinalizationBoundaryHandle {
        service,
        session_id,
    })
}

#[async_trait::async_trait]
impl<B: SessionAgentBuilder + 'static> CoreExecutorTurnFinalizationBoundaryHandle
    for PersistentRuntimeTurnFinalizationBoundaryHandle<B>
{
    async fn acquire(
        &self,
    ) -> Result<Box<dyn CoreExecutorTurnFinalizationGuard>, CoreExecutorError> {
        Ok(Box::new(
            self.service
                .acquire_runtime_turn_finalization_guard(&self.session_id)
                .await,
        ))
    }
}

#[async_trait::async_trait]
impl<B: SessionAgentBuilder + 'static> CoreExecutorPostStopCleanupHandle
    for PersistentRuntimePostStopCleanupHandle<B>
{
    fn durability_reload_cleanup_capability(
        &self,
    ) -> meerkat_core::lifecycle::core_executor::CoreDurabilityReloadCleanupCapability {
        meerkat_core::lifecycle::core_executor::CoreDurabilityReloadCleanupCapability::ProcessLocalNonTerminal
    }

    async fn prepare_durability_reload_cleanup(&self) -> Result<(), CoreExecutorError> {
        let witness = match self.actor_witness_slot.as_ref() {
            Some(slot) => slot.witness(),
            None => {
                self.service
                    .live_session_actor_witness(&self.session_id)
                    .await
            }
        };
        if let Some(witness) = witness.as_ref()
            && witness.session_id() != &self.session_id
        {
            return Err(CoreExecutorError::control_failed_runtime(format!(
                "durability-reload cleanup actor witness for session {} cannot bind session {}",
                witness.session_id(),
                self.session_id
            )));
        }
        self.prepared_actor_witness.set(witness).map_err(|_| {
            CoreExecutorError::control_failed_runtime(format!(
                "durability-reload cleanup authority for session {} was prepared more than once",
                self.session_id
            ))
        })
    }

    async fn cleanup_after_durability_reload_required(&self) -> Result<(), CoreExecutorError> {
        let witness = self
            .prepared_actor_witness
            .get()
            .ok_or_else(|| {
                CoreExecutorError::control_failed_runtime(format!(
                    "reload-required cleanup for session {} was not prepared at registration",
                    self.session_id
                ))
            })?
            .as_ref()
            .ok_or_else(|| {
                CoreExecutorError::control_failed_runtime(format!(
                    "reload-required cleanup for session {} has no exact actor witness",
                    self.session_id
                ))
            })?;
        self.service
            .discard_live_session_actor_after_durability_reload_required(witness)
            .await
            .map(|_| ())
            .map_err(|error| CoreExecutorError::control_failed_runtime(error.to_string()))
    }

    async fn cleanup_after_runtime_stop_terminalized(&self) -> Result<(), CoreExecutorError> {
        if let Some(actor_witness_slot) = self.actor_witness_slot.as_ref() {
            let Some(witness) = actor_witness_slot.witness() else {
                return Ok(());
            };
            // No lease means the exact actor is already gone from the
            // registry, possibly removed by an earlier cancelled attempt whose
            // join is still retained: join that exact incarnation either way,
            // never a replacement.
            if let Some(lease) = self
                .service
                .acquire_live_session_actor_turn_boundary_lease_exact(&witness)
                .await
                .map_err(|error| CoreExecutorError::control_failed_runtime(error.to_string()))?
            {
                let discarded = self.service.discard_live_session_actor(&lease).await;
                // The actor may still need its turn boundary to drain.
                drop(lease);
                discarded.map_err(|error| {
                    CoreExecutorError::control_failed_runtime(error.to_string())
                })?;
            }
            self.service.await_removed_actor_exit_exact(&witness).await;
            return Ok(());
        }
        match self
            .service
            .discard_live_session_after_runtime_stop_terminalized(&self.session_id)
            .await
        {
            Ok(()) | Err(SessionError::NotFound { .. }) => {
                // The session actor owns its hosting claim until it exits, so
                // cleanup completes only once the removed actor has exited. A
                // closed command receiver is not exit: it may still be
                // draining a queued command.
                self.service
                    .await_removed_actor_exit(&self.session_id)
                    .await;
                Ok(())
            }
            Err(error) => Err(CoreExecutorError::control_failed_runtime(error.to_string())),
        }
    }

    async fn cleanup_after_runtime_stop_terminalized_under_turn_finalization_boundary(
        &self,
    ) -> Result<(), CoreExecutorError> {
        if let Some(actor_witness_slot) = self.actor_witness_slot.as_ref() {
            let Some(witness) = actor_witness_slot.witness() else {
                return Ok(());
            };
            return self
                .service
                .discard_live_session_actor_under_runtime_turn_boundary(&witness)
                .await
                .map(|_| ())
                .map_err(|error| CoreExecutorError::control_failed_runtime(error.to_string()));
        }
        match self
            .service
            .discard_live_session_after_runtime_stop_terminalized_under_runtime_turn_boundary(
                &self.session_id,
            )
            .await
        {
            Ok(()) | Err(SessionError::NotFound { .. }) => Ok(()),
            Err(error) => Err(CoreExecutorError::control_failed_runtime(error.to_string())),
        }
    }

    async fn await_removed_actor_exit(&self) {
        match self
            .actor_witness_slot
            .as_ref()
            .map(crate::LiveSessionActorWitnessSlot::witness)
        {
            Some(Some(witness)) => self.service.await_removed_actor_exit_exact(&witness).await,
            // No actor was ever published for this executor incarnation.
            Some(None) => {}
            None => {
                self.service
                    .await_removed_actor_exit(&self.session_id)
                    .await;
            }
        }
    }
}

#[async_trait::async_trait]
impl<B: SessionAgentBuilder + 'static> CoreExecutorPublicationHandle
    for PersistentRuntimePublicationHandle<B>
{
    async fn publish_interaction_terminals(
        &self,
        events: &[AgentEvent],
    ) -> Result<
        Vec<meerkat_core::lifecycle::core_executor::CoreInteractionTerminalPublicationReceipt>,
        CoreExecutorError,
    > {
        let witness = self.actor.witness()?;
        self.service
            .publish_interaction_terminals_exact_batch_for_actor(&witness, events)
            .await
            .map_err(CoreExecutorError::apply_failed_from_session_error)
    }

    fn actor_identity(&self) -> Option<meerkat_core::lifecycle::CoreExecutorActorIdentity> {
        self.actor.actor_identity()
    }

    /// The service's own boundary of this actor's session, the endpoint the
    /// persistent executor's runtime loop holds across each turn.
    fn turn_finalization_boundary(
        &self,
    ) -> Option<Arc<dyn CoreExecutorTurnFinalizationBoundaryHandle>> {
        Some(Arc::new(PersistentRuntimeTurnFinalizationBoundaryHandle {
            service: Arc::clone(&self.service),
            session_id: self.actor.session_id().clone(),
        }))
    }

    async fn pin_actor_controller_under_turn_boundary(
        &self,
    ) -> Result<meerkat_core::ControllerModelClient, CoreExecutorError> {
        let witness = self.actor.witness()?;
        self.service
            .pin_controller_client_for_actor_under_runtime_turn_boundary(&witness)
            .await
            .map_err(CoreExecutorError::apply_failed_from_session_error)
    }

    async fn publish_settled_run_terminal(
        &self,
        settled: &meerkat_core::lifecycle::SettledRunTerminal,
    ) -> Result<(), CoreExecutorError> {
        let witness = self.actor.witness()?;
        self.service
            .publish_settled_run_terminal_for_actor(&witness, settled)
            .await
            .map_err(CoreExecutorError::apply_failed_from_session_error)
    }
}

#[async_trait::async_trait]
impl<B: SessionAgentBuilder + 'static> CoreExecutorInterruptHandle
    for PersistentRuntimeInterruptHandle<B>
{
    async fn hard_cancel_run_if_current(
        &self,
        expected_run_id: &meerkat_core::RunId,
        _reason: String,
    ) -> Result<bool, CoreExecutorError> {
        self.service
            .interrupt_run_with_machine_authority(
                &self.session_id,
                expected_run_id,
                self.adapter.session_control_authority(),
            )
            .await
            .or_else(|error| match error {
                SessionError::NotRunning { .. } => Ok(false),
                error => Err(error),
            })
            .map_err(|error| CoreExecutorError::control_failed_runtime(error.to_string()))
    }

    /// Suspend the exact run, as a graceful requeue stop asks and a stop at a
    /// store fence gap does: the turn is dropped as a hard interrupt drops
    /// it, and the run ends suspended, its last round commit kept.
    async fn suspend_run_if_current(
        &self,
        expected_run_id: &meerkat_core::RunId,
        _reason: String,
    ) -> Result<bool, CoreExecutorError> {
        self.service
            .suspend_run_with_machine_authority(
                &self.session_id,
                expected_run_id,
                self.adapter.session_control_authority(),
            )
            .await
            .or_else(|error| match error {
                SessionError::NotRunning { .. } => Ok(false),
                error => Err(error),
            })
            .map_err(|error| CoreExecutorError::control_failed_runtime(error.to_string()))
    }
}

impl<B: SessionAgentBuilder + 'static> PersistentRuntimeExecutor<B> {
    pub fn new(
        service: Arc<PersistentSessionService<B>>,
        adapter: Arc<MeerkatMachine>,
        session_id: SessionId,
    ) -> Self {
        Self {
            service,
            adapter,
            session_id,
            attachment_witness: None,
            workgraph_service: None,
            publication_actor: None,
            instruction_selector: None,
            stated_first_dispatch: super::StatedRunFirstDispatch::default(),
        }
    }

    pub fn new_with_workgraph_service(
        service: Arc<PersistentSessionService<B>>,
        adapter: Arc<MeerkatMachine>,
        session_id: SessionId,
        workgraph_service: WorkGraphService,
    ) -> Self {
        Self {
            service,
            adapter,
            session_id,
            attachment_witness: None,
            workgraph_service: Some(workgraph_service),
            publication_actor: None,
            instruction_selector: None,
            stated_first_dispatch: super::StatedRunFirstDispatch::default(),
        }
    }

    /// Construct the bundled executor inside an exact machine attachment
    /// factory. The one-shot actor slot is service-minted by the same
    /// materialization transaction, while the attachment witness prevents a
    /// mutable executor from sampling publication authority from any later
    /// same-SessionId replacement.
    pub(crate) fn new_for_actor_slot_and_attachment(
        service: Arc<PersistentSessionService<B>>,
        adapter: Arc<MeerkatMachine>,
        attachment_witness: RuntimeExecutorAttachmentWitness,
        actor_witness_slot: crate::LiveSessionActorWitnessSlot,
        workgraph_service: Option<WorkGraphService>,
    ) -> Self {
        let session_id = attachment_witness.session_id().clone();
        Self {
            service,
            adapter,
            session_id: session_id.clone(),
            attachment_witness: Some(attachment_witness),
            workgraph_service,
            publication_actor: Some(PersistentRuntimePublicationActor::Slot {
                expected_session_id: session_id,
                slot: actor_witness_slot,
            }),
            instruction_selector: None,
            stated_first_dispatch: super::StatedRunFirstDispatch::default(),
        }
    }

    /// Select a standing instruction for a fresh, single-input content turn.
    ///
    /// The host must authorize sharing the reference with the model for
    /// this exact session and input. Return `None` for unknown inputs. Do
    /// no blocking work in the selector. The executor reads the current
    /// citation asynchronously before applying the turn. Reinstall this
    /// selector when materializing a new executor.
    ///
    /// A failed read omits the reference. A successful one is request-only
    /// for this turn, including after compaction. It carries no permission
    /// and is not refreshed mid-turn. Never use it to authorize an action.
    #[must_use]
    pub fn with_instruction_selector(
        mut self,
        select: impl Fn(
            &SessionId,
            &meerkat_core::lifecycle::InputId,
        ) -> Option<WorkInstructionSelection>
        + Send
        + Sync
        + 'static,
    ) -> Self {
        self.instruction_selector = Some(Box::new(move |session, input| {
            select(session, input).map(InstructionLookup::Exact)
        }));
        self
    }

    /// Look up one applicable ruling without preselecting decision IDs.
    ///
    /// Use the same fresh-input and disclosure requirements as
    /// [`Self::with_instruction_selector`]. Only supply an action if the
    /// model may see a verified reference for the specified work, topic
    /// and slot. If more than one ruling applies, the executor delivers
    /// none. Installing a selector replaces the previous one.
    #[must_use]
    pub fn with_instruction_action_selector(
        mut self,
        select: impl Fn(&SessionId, &meerkat_core::lifecycle::InputId) -> Option<WorkInstructionAction>
        + Send
        + Sync
        + 'static,
    ) -> Self {
        self.instruction_selector = Some(Box::new(move |session, input| {
            select(session, input).map(InstructionLookup::Action)
        }));
        self
    }

    /// Attach a bounded digest of operative rulings for one action.
    ///
    /// Use the fresh-input and model disclosure rules of
    /// [Self::with_instruction_selector]. Select only for an authorized
    /// destination and input, including after a session replacement. The
    /// host supplies a current participant binding each time. Missing access,
    /// a failed read or no applicable ruling yields no context.
    ///
    /// This replaces any installed instruction selector. It never falls
    /// back from a failed source citation. The digest is request-only,
    /// contains no source words and grants no permission.
    #[must_use]
    pub fn with_decision_digest_selector(
        mut self,
        select: impl Fn(
            &SessionId,
            &meerkat_core::lifecycle::InputId,
        ) -> Option<WorkDecisionDigestSelection>
        + Send
        + Sync
        + 'static,
    ) -> Self {
        self.instruction_selector = Some(Box::new(move |session, input| {
            select(session, input).map(InstructionLookup::Digest)
        }));
        self
    }

    /// Bind terminal publication to one exact service-minted actor witness.
    pub fn with_publication_actor_witness(
        mut self,
        actor_witness: crate::LiveSessionActorWitness,
    ) -> Result<Self, CoreExecutorError> {
        if actor_witness.session_id() != &self.session_id {
            return Err(CoreExecutorError::control_failed_runtime(format!(
                "terminal publication actor witness for session {} cannot bind executor for session {}",
                actor_witness.session_id(),
                self.session_id
            )));
        }
        self.publication_actor = Some(PersistentRuntimePublicationActor::Witness(actor_witness));
        Ok(self)
    }

    /// Bind terminal publication to the service's one-shot actor witness slot.
    /// Calls before service publication fail closed.
    #[must_use]
    pub fn with_publication_actor_slot(
        mut self,
        actor_witness_slot: crate::LiveSessionActorWitnessSlot,
    ) -> Self {
        self.publication_actor = Some(PersistentRuntimePublicationActor::Slot {
            expected_session_id: self.session_id.clone(),
            slot: actor_witness_slot,
        });
        self
    }

    /// After the actor answered `NotFound`: is the session still committed and
    /// not archived? Body-free, from the RuntimeStore's own observation
    /// (`observe_live_durable_source`), so a run that holds a provisional
    /// tail ahead of the committed snapshot cannot turn the answer into a
    /// revision conflict.
    async fn authoritative_non_archived_session_after_not_found<F>(
        &self,
        not_found: &SessionError,
        authority_failure: F,
    ) -> Result<(), CoreExecutorError>
    where
        F: Fn(String) -> CoreExecutorError,
    {
        match self
            .service
            .observe_live_durable_source(&self.session_id)
            .await
            .map_err(|error| authority_failure(error.to_string()))?
        {
            meerkat_session::LiveDurableSourceObservation::Absent => Err(
                CoreExecutorError::session_unavailable_requires_teardown(not_found.to_string()),
            ),
            meerkat_session::LiveDurableSourceObservation::Archived => Err(
                CoreExecutorError::archived_session_requires_teardown(not_found.to_string()),
            ),
            meerkat_session::LiveDurableSourceObservation::Committed { .. } => Ok(()),
            other => Err(authority_failure(format!(
                "session {} has a durable source observation this build does not know: {other:?}",
                self.session_id
            ))),
        }
    }
}

async fn validate_workgraph_attention_primitive(
    workgraph_service: Option<&WorkGraphService>,
    first_dispatch: Option<meerkat_core::lifecycle::RunFirstDispatch>,
    primitive: &RunPrimitive,
) -> Result<super::WorkGraphAttentionTurnChecked, CoreExecutorError> {
    super::validate_workgraph_attention_turn_overlay(
        workgraph_service,
        primitive
            .turn_metadata()
            .and_then(|metadata| metadata.turn_tool_overlay.as_ref()),
        super::WorkGraphAttentionTurnDispatch::of(first_dispatch, primitive),
    )
    .await
}

fn start_turn_request_from_primitive(
    primitive: &RunPrimitive,
) -> Result<meerkat_core::service::StartTurnRequest, CoreExecutorError> {
    let metadata = primitive.turn_metadata();

    Ok(meerkat_core::service::StartTurnRequest {
        injected_context: Vec::new(),
        prompt: primitive.extract_content_input(),
        system_prompt: None,
        event_tx: None,
        runtime: StartTurnRuntimeSemantics::new(HandlingMode::Queue, None, metadata.cloned())
            .with_work_authorization(
                primitive
                    .turn_metadata()
                    .and_then(|meta| meta.work_authorization.clone()),
            )
            .with_typed_turn_appends(primitive.typed_turn_appends()),
    })
}

/// A session's lost host runtime check, the precondition of its shared
/// pre-dequeue handle (the runtime's realization of committed model-routing
/// handoffs): the session service checks that the session's task did not end
/// with the host's runtime it ran on. A realization reconfigures the live
/// actor, so for a session whose host's runtime stopped it would fail, and the
/// runtime loop's cleanup would then end the queued inputs as stopped; the
/// check degrades the registration first, so the loop leaves them to the
/// session's next registration.
struct PersistentSessionHostRuntimeCheck<B: SessionAgentBuilder> {
    service: Arc<PersistentSessionService<B>>,
    session_id: SessionId,
}

#[async_trait::async_trait]
impl<B: SessionAgentBuilder + 'static> PreDequeueHostRuntimeCheck
    for PersistentSessionHostRuntimeCheck<B>
{
    async fn lost_host_runtime_refusal(&self) -> Option<String> {
        self.service
            .runtime_turn_lost_its_host_runtime(&self.session_id, None)
            .await
            .then(|| {
                format!(
                    "session '{}' lost its session task to the runtime it ran on; its queued work \
                     is left to the session's next registration",
                    self.session_id
                )
            })
    }
}

#[async_trait::async_trait]
impl<B: SessionAgentBuilder + 'static> CoreExecutor for PersistentRuntimeExecutor<B> {
    fn state_first_dispatch(
        &mut self,
        run_id: &meerkat_core::lifecycle::RunId,
        first_dispatch: meerkat_core::lifecycle::RunFirstDispatch,
    ) {
        self.stated_first_dispatch.state(run_id, first_dispatch);
    }

    fn supports_work_authorization(&self) -> bool {
        true
    }
    fn boundary_handle(&self) -> Option<Arc<dyn CoreExecutorBoundaryHandle>> {
        Some(Arc::new(PersistentRuntimeBoundaryHandle {
            service: Arc::clone(&self.service),
            adapter: Arc::clone(&self.adapter),
            session_id: self.session_id.clone(),
        }))
    }

    fn interrupt_handle(&self) -> Option<Arc<dyn CoreExecutorInterruptHandle>> {
        Some(Arc::new(PersistentRuntimeInterruptHandle {
            service: Arc::clone(&self.service),
            adapter: Arc::clone(&self.adapter),
            session_id: self.session_id.clone(),
        }))
    }

    fn publication_handle(&self) -> Option<Arc<dyn CoreExecutorPublicationHandle>> {
        self.publication_actor.as_ref().map(|actor| {
            Arc::new(PersistentRuntimePublicationHandle {
                service: Arc::clone(&self.service),
                actor: actor.clone(),
            }) as Arc<dyn CoreExecutorPublicationHandle>
        })
    }

    fn machine_managed_post_stop_unregister(&self) -> bool {
        true
    }

    fn post_stop_cleanup_handle(&self) -> Option<Arc<dyn CoreExecutorPostStopCleanupHandle>> {
        Some(persistent_runtime_post_stop_cleanup_handle(
            Arc::clone(&self.service),
            self.session_id.clone(),
        ))
    }

    fn turn_finalization_boundary_handle(
        &self,
    ) -> Option<Arc<dyn CoreExecutorTurnFinalizationBoundaryHandle>> {
        Some(persistent_runtime_turn_finalization_boundary_handle(
            Arc::clone(&self.service),
            self.session_id.clone(),
        ))
    }

    /// The one shared realization handle, with the session's lost host
    /// runtime check as its precondition.
    fn pre_dequeue_handle(
        &self,
    ) -> Option<Arc<dyn meerkat_core::lifecycle::CoreExecutorPreDequeueHandle>> {
        Some(
            persistent_runtime_pre_dequeue_handle_with_host_runtime_check(
                Arc::clone(&self.adapter),
                self.session_id.clone(),
                Arc::new(PersistentSessionHostRuntimeCheck {
                    service: Arc::clone(&self.service),
                    session_id: self.session_id.clone(),
                }),
            ),
        )
    }

    fn transcript_notice_handle(
        &self,
    ) -> Option<Arc<dyn meerkat_core::lifecycle::CoreExecutorTranscriptNoticeHandle>> {
        Some(persistent_runtime_transcript_notice_handle(
            Arc::clone(&self.service),
            self.session_id.clone(),
        ))
    }

    async fn apply(
        &mut self,
        run_id: meerkat_core::lifecycle::RunId,
        primitive: RunPrimitive,
    ) -> Result<CoreApplyOutput, CoreExecutorError> {
        // What the loop stated of this dispatch is read here, before any
        // early return, so that no later apply reads it.
        let first_dispatch = self.stated_first_dispatch.take_for(&run_id);
        // A session whose task ended with the host's runtime cannot run this
        // turn: the session service degrades its registration, so the runtime
        // loop leaves the run to the session's next registration instead of
        // recording a step that fails on the lost actor as a failed run.
        if self
            .service
            .runtime_turn_lost_its_host_runtime(&self.session_id, Some(&run_id))
            .await
        {
            return Err(CoreExecutorError::apply_failed_runtime_turn(format!(
                "session {} lost its session task to the runtime it ran on; run {run_id} is \
                 left to the session's next registration",
                self.session_id
            )));
        }
        let attention_checked = validate_workgraph_attention_primitive(
            self.workgraph_service.as_ref(),
            first_dispatch,
            &primitive,
        )
        .await?;
        if let Some(reason) = primitive.peer_response_terminal_apply_intent_violation() {
            return Err(CoreExecutorError::apply_failed_primitive_rejected(
                reason.to_string(),
            ));
        }

        let boundary = primitive.apply_boundary();
        let contributing_input_ids = primitive.contributing_input_ids().to_vec();
        let mut req = start_turn_request_from_primitive(&primitive)?;
        if let Some(select) = &self.instruction_selector
            && let Some(input) = fresh_instruction_input(first_dispatch, &primitive)
            && let Some(selection) = select(&self.session_id, input)
        {
            selection.attach_current(&self.session_id, &mut req).await;
        }
        let attention_turn = super::inject_checked_workgraph_attention_turn_overlay(
            attention_checked,
            self.service.as_ref(),
            self.workgraph_service.as_ref(),
            &self.session_id,
            &mut req,
        )
        .await?;
        let applied = self
            .service
            .apply_runtime_turn(
                &self.session_id,
                run_id,
                req,
                boundary,
                contributing_input_ids,
            )
            .await;
        attention_turn
            .ended(super::WorkGraphAttentionTurnOutcome::of(&applied))
            .await;
        match applied {
            Ok(output) => Ok(output),
            Err(error @ SessionError::NotFound { .. }) => {
                match self
                    .authoritative_non_archived_session_after_not_found(
                        &error,
                        CoreExecutorError::apply_failed_runtime_turn,
                    )
                    .await
                {
                    Err(teardown) => Err(teardown),
                    Ok(()) => Err(CoreExecutorError::session_unavailable_requires_teardown(
                        error.to_string(),
                    )),
                }
            }
            Err(error) => Err(CoreExecutorError::apply_failed_from_session_error(error)),
        }
    }

    async fn checkpoint_committed_session_snapshot(
        &mut self,
        session_snapshot: Arc<Vec<u8>>,
    ) -> Result<(), CoreExecutorError> {
        self.service
            .checkpoint_committed_runtime_session_snapshot_under_runtime_turn_boundary(
                &self.session_id,
                session_snapshot,
            )
            .await
            .map_err(CoreExecutorError::apply_failed_from_session_error)?;
        #[cfg(feature = "live")]
        self.adapter.notify_committed_live_context(&self.session_id);
        Ok(())
    }

    async fn acknowledge_committed_session_boundary(
        &mut self,
        authority: &meerkat_core::CommittedSessionBoundaryAuthority,
    ) -> Result<(), CoreExecutorError> {
        self.service
            .acknowledge_committed_runtime_session_boundary_under_runtime_turn_boundary(
                &self.session_id,
                authority,
            )
            .await
            .map_err(CoreExecutorError::apply_failed_from_session_error)?;
        #[cfg(feature = "live")]
        self.adapter.notify_committed_live_context(&self.session_id);
        Ok(())
    }

    async fn reconcile_committed_compaction_projections(
        &mut self,
        intents: &[meerkat_core::CompactionProjectionIntent],
    ) -> Result<(), CoreExecutorError> {
        self.service
            .reconcile_runtime_compaction_projections(&self.session_id, intents.to_vec())
            .await
            .map_err(|error| CoreExecutorError::Internal(error.to_string()))
    }

    async fn acknowledge_compaction_finalization(
        &mut self,
        authority: &meerkat_core::CommittedSessionBoundaryAuthority,
    ) -> Result<(), CoreExecutorError> {
        self.service
            .acknowledge_runtime_compaction_finalization(&self.session_id, authority)
            .await
            .map_err(|error| CoreExecutorError::Internal(error.to_string()))
    }

    async fn abort_uncommitted_compaction_projections(&mut self) -> Result<(), CoreExecutorError> {
        self.service
            .abort_uncommitted_compaction_projections(&self.session_id)
            .await
            .map_err(|error| CoreExecutorError::Internal(error.to_string()))
    }

    async fn abort_rejected_run_projections(&mut self) -> Result<(), CoreExecutorError> {
        self.service
            .abort_rejected_runtime_run_projections(&self.session_id)
            .await
            .map_err(|error| CoreExecutorError::Internal(error.to_string()))
    }

    async fn cancel_after_boundary(&mut self, _reason: String) -> Result<(), CoreExecutorError> {
        self.service
            .cancel_current_after_boundary_with_machine_authority(
                &self.session_id,
                self.adapter.session_control_authority(),
            )
            .await
            .or_else(|error| match error {
                SessionError::NotRunning { .. } => Ok(()),
                error => Err(error),
            })
            .map_err(|error| CoreExecutorError::control_failed_runtime(error.to_string()))
    }

    async fn publish_boundary_appends_discarded(
        &mut self,
        discarded: &meerkat_core::event::BoundaryAppendsDiscarded,
    ) -> Result<(), CoreExecutorError> {
        let actor = self.publication_actor.as_ref().ok_or_else(|| {
            CoreExecutorError::control_failed_runtime(format!(
                "discard publication refused because executor for session {} has no exact service-minted actor witness",
                self.session_id
            ))
        })?;
        let witness = actor.witness()?;
        self.service
            .publish_boundary_appends_discarded_for_actor(&witness, discarded)
            .await
            .map_err(CoreExecutorError::apply_failed_from_session_error)
    }

    async fn publish_interaction_terminals(
        &mut self,
        events: &[AgentEvent],
    ) -> Result<
        Vec<meerkat_core::lifecycle::core_executor::CoreInteractionTerminalPublicationReceipt>,
        CoreExecutorError,
    > {
        if let Some(attachment_witness) = self.attachment_witness.as_ref() {
            let publication_handle = self
                .adapter
                .publication_handle_for_executor_attachment(attachment_witness)
                .await
                .map_err(|error| CoreExecutorError::control_failed_runtime(error.to_string()))?;
            return publication_handle
                .publish_interaction_terminals(events)
                .await;
        }
        let actor = self.publication_actor.clone().ok_or_else(|| {
            CoreExecutorError::control_failed_runtime(format!(
                "terminal publication refused because executor for session {} has no exact service-minted actor witness",
                self.session_id
            ))
        })?;
        PersistentRuntimePublicationHandle {
            service: Arc::clone(&self.service),
            actor,
        }
        .publish_interaction_terminals(events)
        .await
    }

    async fn stop_runtime_executor(&mut self, _reason: String) -> Result<(), CoreExecutorError> {
        Ok(())
    }

    async fn cleanup_after_runtime_stop_terminalized(&mut self) -> Result<(), CoreExecutorError> {
        let discard_result = self
            .service
            .discard_live_session_after_runtime_stop_terminalized(&self.session_id)
            .await;
        match discard_result {
            Ok(()) | Err(SessionError::NotFound { .. }) => {
                // Cleanup completes only once the removed actor has exited and
                // released its hosting claim.
                self.service
                    .await_removed_actor_exit(&self.session_id)
                    .await;
                Ok(())
            }
            Err(error) => Err(CoreExecutorError::control_failed_runtime(error.to_string())),
        }
    }
}

fn ensure_materialized_session_id_matches(
    expected: &SessionId,
    actual: &SessionId,
) -> Result<(), SurfaceRuntimeMaterializeError> {
    if actual == expected {
        return Ok(());
    }

    Err(SurfaceRuntimeMaterializeError::SessionIdMismatch {
        expected: expected.clone(),
        actual: actual.clone(),
    })
}

#[cfg(test)]
mod typed_transcript_contract_tests {
    use super::*;
    use meerkat_core::lifecycle::run_primitive::CoreRenderable;

    #[test]
    fn instruction_selector_requires_one_fresh_input() {
        use meerkat_core::lifecycle::run_primitive::{
            RunApplyBoundary, RuntimeExecutionKind, StagedRunInput,
        };
        use meerkat_core::lifecycle::{InputId, RunFirstDispatch};

        let input = InputId::new();
        let mut staged = StagedRunInput {
            boundary: RunApplyBoundary::RunStart,
            appends: vec![],
            contributing_input_ids: vec![input.clone()],
            turn_metadata: None,
        };
        let shown = Some(RunFirstDispatch::Shown);
        let selected = |first, staged: &StagedRunInput| {
            fresh_instruction_input(first, &RunPrimitive::StagedInput(staged.clone())).cloned()
        };
        assert_eq!(selected(shown, &staged), Some(input));
        assert_eq!(selected(None, &staged), None);
        assert_eq!(selected(Some(RunFirstDispatch::NotShown), &staged), None);
        for kind in [
            RuntimeExecutionKind::ResumeRun,
            RuntimeExecutionKind::ResumePending,
        ] {
            staged.turn_metadata = Some(RuntimeTurnMetadata {
                execution_kind: Some(kind),
                ..Default::default()
            });
            assert_eq!(selected(shown, &staged), None);
        }
        staged.turn_metadata = Some(RuntimeTurnMetadata {
            execution_kind: Some(RuntimeExecutionKind::ContentTurn),
            ..Default::default()
        });
        assert!(selected(shown, &staged).is_some());
        staged.boundary = RunApplyBoundary::RunCheckpoint;
        assert_eq!(selected(shown, &staged), None);
        staged.boundary = RunApplyBoundary::RunStart;
        staged.contributing_input_ids.push(InputId::new());
        assert_eq!(selected(shown, &staged), None);
        staged.contributing_input_ids.clear();
        assert_eq!(selected(shown, &staged), None);
    }

    #[test]
    fn start_turn_request_carries_typed_turn_appends() {
        let primitive = RunPrimitive::StagedInput(
            meerkat_core::lifecycle::run_primitive::StagedRunInput {
                boundary: meerkat_core::lifecycle::run_primitive::RunApplyBoundary::RunStart,
                appends: vec![meerkat_core::lifecycle::run_primitive::ConversationAppend {
                    runtime_source: None,
                    role:
                        meerkat_core::lifecycle::run_primitive::ConversationAppendRole::SystemNotice,
                    content: CoreRenderable::SystemNotice {
                        kind: meerkat_core::types::SystemNoticeKind::Comms,
                        body: Some("typed notice".to_string()),
                        blocks: Vec::new(),
                    },
                    identity: None,
                }],
                contributing_input_ids: vec![meerkat_core::lifecycle::InputId::new()],
                turn_metadata: None,
            },
        );

        let req = start_turn_request_from_primitive(&primitive).expect("request");

        assert_eq!(
            req.runtime.typed_turn_appends,
            primitive.typed_turn_appends()
        );
        assert_eq!(
            req.prompt,
            meerkat_core::types::ContentInput::Text(String::new())
        );
    }
}

#[cfg(all(test, feature = "jsonl-store", not(target_arch = "wasm32")))]
#[allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]
mod tests {
    use super::*;
    use meerkat_core::lifecycle::run_primitive::CoreRenderable;
    use meerkat_core::service::SessionService;

    #[cfg(all(
        feature = "openai",
        feature = "openai-realtime",
        not(target_arch = "wasm32")
    ))]
    use std::collections::VecDeque;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

    #[cfg(all(
        feature = "openai",
        feature = "openai-realtime",
        not(target_arch = "wasm32")
    ))]
    use async_trait::async_trait;
    use meerkat_client::{LlmClient, LlmDoneOutcome, LlmEvent, LlmRequest, TestClient};
    use meerkat_core::SessionBuildOptions;
    use meerkat_core::lifecycle::run_primitive::RuntimeTurnMetadata;
    use meerkat_llm_core::{LlmError, LlmStream};
    #[cfg(all(
        feature = "openai",
        feature = "openai-realtime",
        not(target_arch = "wasm32")
    ))]
    use meerkat_openai::live::{
        OpenAiLiveCallTarget, OpenAiLiveClientEvent, OpenAiLiveServerEvent, OpenAiLiveSession,
        OpenAiLiveSessionFactory,
    };
    use meerkat_runtime::SessionServiceRuntimeExt;
    use meerkat_runtime::completion::CompletionOutcome;
    #[cfg(all(
        feature = "openai",
        feature = "openai-realtime",
        not(target_arch = "wasm32")
    ))]
    use meerkat_runtime::{
        HydratedSessionLlmState, ResolvedSessionLlmReconfigure, SessionLlmCapabilitySurface,
        SessionLlmCapabilitySurfaceStatus, SessionLlmReconfigureHost, SessionLlmReconfigureRequest,
    };
    use meerkat_runtime::{Input, PromptInput, RuntimeState};
    use tempfile::TempDir;
    #[cfg(all(
        feature = "openai",
        feature = "openai-realtime",
        not(target_arch = "wasm32")
    ))]
    use tokio::sync::Mutex;
    use tokio::sync::Notify;
    use tokio::time::Duration;

    #[cfg(feature = "comms")]
    use crate::CommsRuntime;
    use crate::{PersistenceBundle, SessionStore, SessionStoreError};

    #[test]
    fn terminal_publication_actor_slot_fails_closed_before_service_publication() {
        let session_id = SessionId::new();
        let actor = PersistentRuntimePublicationActor::Slot {
            expected_session_id: session_id.clone(),
            slot: crate::LiveSessionActorWitnessSlot::default(),
        };

        let error = actor
            .witness()
            .expect_err("an empty service witness slot must not resolve by SessionId");
        assert!(
            error.to_string().contains(&session_id.to_string()),
            "fail-closed error must identify the logical session without resolving it"
        );
    }

    #[test]
    fn run_primitive_carries_runtime_metadata_into_start_turn_request() {
        let skill = meerkat_core::skills::SkillKey::builtin(
            meerkat_core::skills::SkillName::parse("runtime-metadata").expect("valid skill"),
        );
        let metadata = RuntimeTurnMetadata {
            execution_kind: Some(meerkat_core::lifecycle::RuntimeExecutionKind::ResumePending),
            model: Some(meerkat_core::lifecycle::run_primitive::ModelId::new(
                "model-from-runtime",
            )),
            handling_mode: Some(meerkat_core::types::HandlingMode::Steer),
            render_metadata: Some(meerkat_core::types::RenderMetadata {
                class: meerkat_core::types::RenderClass::FlowStep,
                salience: meerkat_core::types::RenderSalience::Important,
            }),
            skill_references: Some(vec![skill]),
            turn_tool_overlay: Some(meerkat_core::service::TurnToolOverlay {
                tool_choice_plan: Vec::new(),
                allowed_tools: Some(vec!["runtime_tool".into()]),
                blocked_tools: None,
                dispatch_context: Default::default(),
            }),
            ..Default::default()
        };
        let primitive =
            RunPrimitive::StagedInput(meerkat_core::lifecycle::run_primitive::StagedRunInput {
                boundary: meerkat_core::lifecycle::run_primitive::RunApplyBoundary::RunStart,
                appends: vec![meerkat_core::lifecycle::run_primitive::ConversationAppend {
                    runtime_source: None,
                    role: meerkat_core::lifecycle::run_primitive::ConversationAppendRole::User,
                    content: CoreRenderable::Text {
                        text: "hello".to_string(),
                    },
                    identity: None,
                }],
                contributing_input_ids: vec![meerkat_core::lifecycle::InputId::new()],
                turn_metadata: Some(metadata.clone()),
            });

        let req = start_turn_request_from_primitive(&primitive)
            .expect("metadata should be carried, not rejected");

        assert_eq!(
            req.runtime.handling_mode,
            meerkat_core::types::HandlingMode::Queue
        );
        assert_eq!(req.runtime.turn_tool_overlay, None);
        assert_eq!(
            req.runtime.typed_turn_appends,
            primitive.typed_turn_appends()
        );
        assert_eq!(req.runtime.turn_metadata, Some(metadata));
        assert_eq!(
            req.runtime
                .turn_metadata
                .as_ref()
                .and_then(|metadata| metadata.execution_kind),
            Some(meerkat_core::lifecycle::RuntimeExecutionKind::ResumePending)
        );
    }

    fn make_request(build: SessionBuildOptions) -> CreateSessionRequest {
        CreateSessionRequest {
            injected_context: Vec::new(),
            model: "gpt-5.4".to_string(),
            prompt: meerkat_core::ContentInput::Text(String::new()),
            system_prompt: crate::SystemPromptOverride::Set(
                "surface runtime regression".to_string(),
            ),
            max_tokens: None,
            event_tx: None,
            initial_turn: meerkat_core::service::InitialTurnPolicy::Defer,
            deferred_prompt_policy: meerkat_core::service::DeferredPromptPolicy::Discard,
            build: Some(build),
            labels: None,
        }
    }

    fn runtime_output_session_snapshot(output: &CoreApplyOutput) -> Session {
        serde_json::from_slice(
            output
                .whole_blob_bytes()
                .expect("runtime output snapshot should encode")
                .expect("runtime output should carry a machine-owned session snapshot"),
        )
        .expect("runtime session snapshot should deserialize")
    }

    async fn build_default_persistence(
        session_dir: PathBuf,
    ) -> Result<PersistenceBundle, SessionStoreError> {
        let jsonl_store = Arc::new(JsonlStore::new(session_dir));
        jsonl_store
            .init()
            .await
            .map_err(|error| SessionStoreError::Internal(error.to_string()))?;
        Ok(PersistenceBundle::new(
            jsonl_store as Arc<dyn SessionStore>,
            Arc::new(meerkat_runtime::InMemoryRuntimeStore::new())
                as Arc<dyn meerkat_runtime::RuntimeStore>,
            Arc::new(MemoryBlobStore::new()),
        )
        .expect("construct runtime authority"))
    }

    async fn build_test_service(
        temp: &TempDir,
    ) -> (
        Arc<PersistentSessionService<FactoryAgentBuilder>>,
        Arc<MeerkatMachine>,
    ) {
        build_test_service_with_runtime(temp, None).await
    }

    async fn build_test_service_with_llm(
        temp: &TempDir,
        llm_client: Arc<dyn LlmClient>,
    ) -> (
        Arc<PersistentSessionService<FactoryAgentBuilder>>,
        Arc<MeerkatMachine>,
    ) {
        let persistence = build_default_persistence(temp.path().join("sessions"))
            .await
            .expect("build default persistence");
        let factory = crate::AgentFactory::new(temp.path().join("sessions"));
        let mut builder = FactoryAgentBuilder::new(factory, crate::Config::default());
        builder.default_llm_client = Some(llm_client);
        let (service, runtime_adapter) = build_runtime_backed_service(builder, 4, persistence)
            .expect("compose the runtime-backed service");
        (Arc::new(service), runtime_adapter)
    }

    async fn build_test_service_with_capacity(
        temp: &TempDir,
        active_session_capacity: usize,
    ) -> (
        Arc<PersistentSessionService<FactoryAgentBuilder>>,
        Arc<MeerkatMachine>,
    ) {
        let persistence = build_default_persistence(temp.path().join("sessions"))
            .await
            .expect("build default persistence");
        let factory = crate::AgentFactory::new(temp.path().join("sessions"));
        let mut builder = FactoryAgentBuilder::new(factory, crate::Config::default());
        builder.default_llm_client = Some(Arc::new(TestClient::for_provider(
            meerkat_core::Provider::OpenAI,
        )));
        let (service, runtime_adapter) =
            build_runtime_backed_service(builder, active_session_capacity, persistence)
                .expect("compose the runtime-backed service");
        (Arc::new(service), runtime_adapter)
    }

    async fn build_test_service_with_runtime(
        temp: &TempDir,
        #[cfg(feature = "comms")] shared_runtime: Option<Arc<CommsRuntime>>,
        #[cfg(not(feature = "comms"))] _shared_runtime: Option<()>,
    ) -> (
        Arc<PersistentSessionService<FactoryAgentBuilder>>,
        Arc<MeerkatMachine>,
    ) {
        let persistence = build_default_persistence(temp.path().join("sessions"))
            .await
            .expect("build default persistence");

        #[cfg(feature = "comms")]
        let factory = if let Some(shared_runtime) = shared_runtime {
            crate::AgentFactory::new(temp.path().join("sessions"))
                .with_comms_runtime(shared_runtime)
        } else {
            crate::AgentFactory::new(temp.path().join("sessions"))
        };
        #[cfg(not(feature = "comms"))]
        let factory = crate::AgentFactory::new(temp.path().join("sessions"));

        let mut builder = FactoryAgentBuilder::new(factory, crate::Config::default());
        builder.default_llm_client = Some(Arc::new(TestClient::for_provider(
            meerkat_core::Provider::OpenAI,
        )));
        let (service, runtime_adapter) = build_runtime_backed_service(builder, 4, persistence)
            .expect("compose the runtime-backed service");
        (Arc::new(service), runtime_adapter)
    }

    // This fixture supplies selected-client data only. Native authentication
    // and grant admission are deliberately not exercised by actor setup.
    struct ControllerSetupClient {
        inner: TestClient,
        selection: Option<meerkat_core::ControllerModelSelection>,
        calls: Arc<AtomicUsize>,
    }

    #[async_trait::async_trait]
    impl LlmClient for ControllerSetupClient {
        fn controller_model_selection(&self) -> Option<meerkat_core::ControllerModelSelection> {
            self.selection.clone()
        }

        fn reasoning_route(&self) -> Option<meerkat_core::ReasoningRouteObservation> {
            self.inner.reasoning_route()
        }

        fn project_replay_messages(
            &self,
            messages: &[meerkat_core::Message],
        ) -> Result<Vec<meerkat_core::Message>, LlmError> {
            self.inner.project_replay_messages(messages)
        }

        fn stream<'a>(&'a self, request: &'a LlmRequest) -> LlmStream<'a> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            self.inner.stream(request)
        }

        fn provider(&self) -> meerkat_core::Provider {
            meerkat_core::Provider::OpenAI
        }

        async fn health_check(&self) -> Result<(), LlmError> {
            Ok(())
        }
    }

    type CapturedControllerClient =
        Arc<std::sync::Mutex<Option<Arc<dyn meerkat_core::AgentLlmClient>>>>;

    async fn build_controller_setup_service(
        temp: &TempDir,
        supported: bool,
        calls: Arc<AtomicUsize>,
        constructions: Arc<AtomicUsize>,
        captured: CapturedControllerClient,
    ) -> (
        Arc<PersistentSessionService<FactoryAgentBuilder>>,
        Arc<MeerkatMachine>,
    ) {
        let persistence = build_default_persistence(temp.path().join("sessions"))
            .await
            .expect("build default persistence");
        let mut config = crate::Config::default();
        config.model_fallback.enabled = Some(false);
        let mut builder = FactoryAgentBuilder::new(
            crate::AgentFactory::new(temp.path().join("sessions")),
            config,
        );
        builder.default_llm_client = Some(Arc::new(ControllerSetupClient {
            inner: TestClient::for_provider(meerkat_core::Provider::OpenAI),
            selection: supported.then(|| {
                meerkat_core::ControllerModelSelection::new(
                    meerkat_core::SessionLlmIdentity {
                        model: "gpt-5.4".to_owned(),
                        provider: meerkat_core::Provider::OpenAI,
                        self_hosted_server_id: None,
                        provider_params: None,
                        auth_binding: None,
                    },
                    meerkat_core::AuthCredentialIdentity::Binding(meerkat_core::AuthBindingRef {
                        realm: meerkat_core::RealmId::parse("controller-fixture").expect("realm"),
                        binding: meerkat_core::BindingId::parse("fixture-only").expect("binding"),
                        profile: None,
                        origin: meerkat_core::BindingOrigin::Configured,
                    }),
                    "fixture-only".to_owned(),
                    "openai".to_owned(),
                )
            }),
            calls,
        }));
        *builder
            .default_agent_llm_client_decorator
            .write()
            .expect("decorator lock") = Some(Arc::new(move |client| {
            constructions.fetch_add(1, Ordering::SeqCst);
            *captured.lock().expect("capture lock") = Some(Arc::clone(&client));
            client
        }));
        let (service, adapter) = build_runtime_backed_service(builder, 4, persistence)
            .expect("compose the runtime-backed service");
        (Arc::new(service), adapter)
    }

    async fn attach_empty_controller_runtime(
        service: &Arc<PersistentSessionService<FactoryAgentBuilder>>,
        adapter: &Arc<MeerkatMachine>,
        session_id: &SessionId,
    ) -> RuntimeExecutorAttachmentWitness {
        adapter
            .prepare_bindings(session_id.clone())
            .await
            .expect("prepare canonical runtime bindings before attaching lazy fixture executor");
        adapter
            .ensure_session_with_executor(
                session_id.clone(),
                default_persistent_executor(
                    Arc::clone(service),
                    Arc::clone(adapter),
                    session_id.clone(),
                ),
            )
            .await
            .expect("attach existing native executor before lazy actor setup");
        adapter
            .current_executor_attachment_witness(session_id)
            .await
            .expect("attachment")
    }

    #[tokio::test]
    async fn lazy_controller_setup_builds_once_and_pins_the_actual_actor_before_input() {
        let temp = tempfile::tempdir().expect("tempdir");
        let calls = Arc::new(AtomicUsize::new(0));
        let constructions = Arc::new(AtomicUsize::new(0));
        let captured = CapturedControllerClient::default();
        let (service, adapter) = build_controller_setup_service(
            &temp,
            true,
            Arc::clone(&calls),
            Arc::clone(&constructions),
            Arc::clone(&captured),
        )
        .await;
        let session = Session::new();
        let session_id = session.id().clone();
        let attachment = attach_empty_controller_runtime(&service, &adapter, &session_id).await;
        let admission = service
            .reserve_create_session_admission()
            .await
            .expect("capacity");
        let controller = Box::pin(
            materialize_attached_session_controller_with_reserved_admission(
                &service,
                &adapter,
                attachment.clone(),
                session,
                make_request(SessionBuildOptions::default()),
                admission,
            ),
        )
        .await
        .expect("prepare actual lazy actor controller");
        assert_eq!(constructions.load(Ordering::SeqCst), 1);
        assert_eq!(
            calls.load(Ordering::SeqCst),
            0,
            "setup must not call the model"
        );
        assert!(Arc::ptr_eq(
            controller.client(),
            captured.lock().expect("capture").as_ref().expect("client")
        ));
        let lease = service
            .acquire_live_session_actor_turn_boundary_lease(&session_id)
            .await
            .expect("actor lease");
        let again = service
            .pin_controller_client_for_actor(&lease)
            .await
            .expect("same actor pin");
        assert!(Arc::ptr_eq(controller.client(), again.client()));
        drop(lease);
        assert_eq!(
            adapter
                .current_executor_attachment_witness(&session_id)
                .await,
            Some(attachment)
        );
        let durable = service
            .load_authoritative_session(&session_id)
            .await
            .expect("load")
            .expect("session");
        assert!(!durable.messages().iter().any(|message| matches!(
            message,
            meerkat_core::Message::User(_) | meerkat_core::Message::BlockAssistant(_)
        )));
        expect_prompt_completion(&adapter, &session_id, "first admitted legacy fixture input")
            .await;
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        assert_eq!(constructions.load(Ordering::SeqCst), 1);
        expect_unregister_completion(&adapter, &session_id).await;
    }

    #[tokio::test]
    async fn lazy_controller_setup_refuses_work_before_building_or_publishing_it() {
        let temp = tempfile::tempdir().expect("tempdir");
        let calls = Arc::new(AtomicUsize::new(0));
        let constructions = Arc::new(AtomicUsize::new(0));
        let (service, adapter) = build_controller_setup_service(
            &temp,
            true,
            Arc::clone(&calls),
            Arc::clone(&constructions),
            CapturedControllerClient::default(),
        )
        .await;
        let session = Session::new();
        let session_id = session.id().clone();
        let attachment = attach_empty_controller_runtime(&service, &adapter, &session_id).await;
        for case in 0..4 {
            let mut request = make_request(SessionBuildOptions::default());
            match case {
                0 => request.initial_turn = InitialTurnPolicy::RunImmediately,
                1 => request.deferred_prompt_policy = DeferredPromptPolicy::Stage,
                2 => request.prompt = "must not be published".to_owned().into(),
                _ => request
                    .injected_context
                    .push("must not be staged".to_owned().into()),
            }
            let admission = service
                .reserve_create_session_admission()
                .await
                .expect("capacity");
            let error = Box::pin(
                materialize_attached_session_controller_with_reserved_admission(
                    &service,
                    &adapter,
                    attachment.clone(),
                    session.clone(),
                    request,
                    admission,
                ),
            )
            .await
            .expect_err("nonempty or eager setup must refuse");
            assert!(matches!(
                error,
                SurfaceRuntimeMaterializeError::Session(SessionError::Unsupported(_))
            ));
        }
        assert_eq!(constructions.load(Ordering::SeqCst), 0);
        assert_eq!(calls.load(Ordering::SeqCst), 0);
        assert!(
            service
                .live_session_actor_witness(&session_id)
                .await
                .is_none()
        );
        expect_unregister_completion(&adapter, &session_id).await;
    }

    #[tokio::test]
    async fn lazy_controller_setup_custom_client_refusal_does_not_start_or_destroy_actor() {
        let temp = tempfile::tempdir().expect("tempdir");
        let calls = Arc::new(AtomicUsize::new(0));
        let constructions = Arc::new(AtomicUsize::new(0));
        let (service, adapter) = build_controller_setup_service(
            &temp,
            false,
            Arc::clone(&calls),
            Arc::clone(&constructions),
            CapturedControllerClient::default(),
        )
        .await;
        let session = Session::new();
        let session_id = session.id().clone();
        let attachment = attach_empty_controller_runtime(&service, &adapter, &session_id).await;
        let admission = service
            .reserve_create_session_admission()
            .await
            .expect("capacity");
        let error = Box::pin(
            materialize_attached_session_controller_with_reserved_admission(
                &service,
                &adapter,
                attachment,
                session,
                make_request(SessionBuildOptions::default()),
                admission,
            ),
        )
        .await
        .expect_err("custom client cannot silently fabricate a pin");
        assert!(matches!(
            error,
            SurfaceRuntimeMaterializeError::Session(SessionError::Agent(
                meerkat_core::AgentError::OperationRefused { .. }
            ))
        ));
        assert_eq!(constructions.load(Ordering::SeqCst), 1);
        assert_eq!(calls.load(Ordering::SeqCst), 0);
        assert!(
            service
                .live_session_actor_witness(&session_id)
                .await
                .is_some()
        );
        expect_prompt_completion(
            &adapter,
            &session_id,
            "ordinary ungoverned path is unchanged",
        )
        .await;
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        expect_unregister_completion(&adapter, &session_id).await;
    }

    struct BlockingClient {
        started: Arc<AtomicBool>,
        release: Arc<Notify>,
    }

    #[async_trait::async_trait]
    impl LlmClient for BlockingClient {
        fn project_replay_messages(
            &self,
            messages: &[meerkat_core::Message],
        ) -> Result<Vec<meerkat_core::Message>, meerkat_client::LlmError> {
            Ok(messages.to_vec())
        }

        fn stream<'a>(&'a self, request: &'a LlmRequest) -> LlmStream<'a> {
            let started = Arc::clone(&self.started);
            let release = Arc::clone(&self.release);
            let model = request.model.clone();
            let usage = futures::stream::once(async move {
                started.store(true, Ordering::SeqCst);
                release.notified().await;
                Ok(LlmEvent::UsageUpdate {
                    usage: meerkat_core::TurnUsage::host_declared(
                        meerkat_core::Provider::OpenAI,
                        &model,
                        meerkat_core::Usage::default(),
                    ),
                })
            });
            let done: Result<LlmEvent, LlmError> = Ok(LlmEvent::Done {
                outcome: LlmDoneOutcome::success(meerkat_core::StopReason::EndTurn),
            });
            Box::pin(futures::StreamExt::chain(
                usage,
                futures::stream::iter([done]),
            ))
        }

        fn provider(&self) -> meerkat_core::Provider {
            meerkat_core::Provider::OpenAI
        }

        async fn health_check(&self) -> Result<(), meerkat_client::LlmError> {
            Ok(())
        }
    }

    struct OneToolThenOkClient {
        calls: AtomicUsize,
    }

    #[async_trait::async_trait]
    impl LlmClient for OneToolThenOkClient {
        fn project_replay_messages(
            &self,
            messages: &[meerkat_core::Message],
        ) -> Result<Vec<meerkat_core::Message>, LlmError> {
            Ok(messages.to_vec())
        }

        fn stream<'a>(&'a self, request: &'a LlmRequest) -> LlmStream<'a> {
            let call_index = self.calls.fetch_add(1, Ordering::SeqCst);
            let usage = || LlmEvent::UsageUpdate {
                usage: meerkat_core::TurnUsage::host_declared(
                    meerkat_core::Provider::OpenAI,
                    &request.model,
                    meerkat_core::Usage::default(),
                ),
            };
            let events = if call_index == 0 {
                vec![
                    LlmEvent::ToolCallComplete {
                        id: "toolu_blocking".to_string(),
                        name: "blocking_tool".to_string(),
                        args: serde_json::json!({}),
                        meta: None,
                    },
                    usage(),
                    LlmEvent::Done {
                        outcome: LlmDoneOutcome::success(meerkat_core::StopReason::ToolUse),
                    },
                ]
            } else {
                vec![
                    LlmEvent::TextDelta {
                        delta: "ok".to_string(),
                        meta: None,
                    },
                    usage(),
                    LlmEvent::Done {
                        outcome: LlmDoneOutcome::success(meerkat_core::StopReason::EndTurn),
                    },
                ]
            };
            Box::pin(futures::stream::iter(events.into_iter().map(Ok)))
        }

        fn provider(&self) -> meerkat_core::Provider {
            meerkat_core::Provider::OpenAI
        }

        async fn health_check(&self) -> Result<(), LlmError> {
            Ok(())
        }
    }

    struct BlockingToolDispatcher {
        started: Arc<Notify>,
        release: Arc<Notify>,
    }

    #[async_trait::async_trait]
    impl meerkat_core::AgentToolDispatcher for BlockingToolDispatcher {
        fn tools(&self) -> Arc<[Arc<meerkat_core::ToolDef>]> {
            Arc::from([Arc::new(meerkat_core::ToolDef::new(
                "blocking_tool",
                "blocks until the test releases it",
                serde_json::json!({ "type": "object", "properties": {} }),
            ))])
        }

        async fn dispatch(
            &self,
            call: meerkat_core::ToolCallView<'_>,
        ) -> Result<meerkat_core::ToolDispatchOutcome, meerkat_core::ToolError> {
            self.started.notify_waiters();
            self.release.notified().await;
            Ok(meerkat_core::ToolDispatchOutcome::sync_result(
                meerkat_core::ToolResult::new(call.id.to_string(), "released".to_string(), false),
            ))
        }
    }

    struct TerminalLlmFailureClient;

    #[async_trait::async_trait]
    impl LlmClient for TerminalLlmFailureClient {
        fn project_replay_messages(
            &self,
            messages: &[meerkat_core::Message],
        ) -> Result<Vec<meerkat_core::Message>, meerkat_client::LlmError> {
            Ok(messages.to_vec())
        }

        fn stream<'a>(&'a self, _request: &'a LlmRequest) -> LlmStream<'a> {
            Box::pin(futures::stream::once(async {
                Err(LlmError::AuthenticationFailed {
                    message: "provider auth denied".to_string(),
                })
            }))
        }

        fn provider(&self) -> meerkat_core::Provider {
            meerkat_core::Provider::OpenAI
        }

        async fn health_check(&self) -> Result<(), LlmError> {
            Ok(())
        }
    }

    struct CallbackPendingDispatcher;

    #[async_trait::async_trait]
    impl meerkat_core::AgentToolDispatcher for CallbackPendingDispatcher {
        fn tools(&self) -> Arc<[Arc<meerkat_core::ToolDef>]> {
            Arc::from([Arc::new(meerkat_core::ToolDef::new(
                "external_callback",
                "external callback test tool",
                serde_json::json!({
                    "type": "object",
                    "properties": {
                        "key": { "type": "string" }
                    }
                }),
            ))])
        }

        async fn dispatch(
            &self,
            call: meerkat_core::ToolCallView<'_>,
        ) -> Result<meerkat_core::ToolDispatchOutcome, meerkat_core::ToolError> {
            let args = serde_json::from_str(call.args.get()).unwrap_or_else(|_| {
                serde_json::json!({
                    "raw": call.args.get()
                })
            });
            Err(meerkat_core::ToolError::callback_pending(call.name, args))
        }
    }

    #[tokio::test]
    async fn build_runtime_backed_service_installs_realm_event_projection() {
        let temp = tempfile::tempdir().expect("tempdir");
        let (_manifest, persistence) = crate::open_realm_persistence_in(
            temp.path(),
            "surface-realm",
            Some(meerkat_store::RealmBackend::Sqlite),
            Some(meerkat_store::RealmOrigin::Explicit),
        )
        .await
        .expect("open realm persistence");

        let factory = crate::AgentFactory::new(temp.path().join("sessions"));
        let mut builder = FactoryAgentBuilder::new(factory, crate::Config::default());
        builder.default_llm_client = Some(Arc::new(TestClient::default()));

        let (service, _runtime_adapter) = build_runtime_backed_service(builder, 4, persistence)
            .expect("compose the runtime-backed service");

        assert!(
            service.has_event_projection(),
            "runtime-backed service must install the realm event projection bridge"
        );
    }

    struct NoReviewer;

    #[async_trait::async_trait]
    impl meerkat_core::approval::review::OperationReviewer for NoReviewer {
        async fn review(
            &self,
            _candidate: &meerkat_core::approval::review::ReviewCandidate<'_>,
        ) -> Result<
            meerkat_core::approval::review::ReviewVerdict,
            meerkat_core::approval::review::ReviewerFailure,
        > {
            Err(meerkat_core::approval::review::ReviewerFailure::Unavailable)
        }
    }

    struct NoConsentRoute;

    impl meerkat_core::approval::consent::HumanConsentRoute for NoConsentRoute {
        fn present(
            &self,
            _candidate: &meerkat_core::approval::consent::ConsentPresentationCandidate<'_>,
        ) -> Result<
            meerkat_core::approval::consent::ConsentPresentation,
            meerkat_core::approval::consent::ConsentRouteUnavailable,
        > {
            Err(meerkat_core::approval::consent::ConsentRouteUnavailable)
        }

        fn eligibility(
            &self,
            _approver: &meerkat_core::approval::consent::AuthenticatedApprover,
            _approval: &meerkat_core::ApprovalRecord,
        ) -> Result<
            Arc<dyn meerkat_core::approval::consent::ConsentEligibility>,
            meerkat_core::approval::consent::ConsentIneligible,
        > {
            Err(meerkat_core::approval::consent::ConsentIneligible)
        }

        fn notice(&self, _notice: meerkat_core::approval::consent::ConsentNotice) {}
    }

    /// Operation review through `approvals`, with R3 routed to human
    /// consent when `routed`.
    fn operation_review(
        approvals: meerkat_core::ApprovalService,
        routed: bool,
    ) -> Arc<meerkat_core::approval::review::BoundOperationReview> {
        let review = meerkat_core::approval::review::BoundOperationReview::new(
            Arc::new(NoReviewer),
            approvals,
            Duration::from_secs(30),
        );
        Arc::new(if routed {
            review.with_human_consent(Arc::new(NoConsentRoute), Duration::from_mins(1))
        } else {
            review
        })
    }

    /// The runtime of a runtime-backed composition over a sqlite realm under
    /// `temp`, whose factory carries `review`.
    /// The persistence of a sqlite realm under `temp`.
    async fn consent_realm_persistence(temp: &TempDir) -> crate::PersistenceBundle {
        let (_manifest, persistence) = crate::open_realm_persistence_in(
            temp.path(),
            "consent-realm",
            Some(meerkat_store::RealmBackend::Sqlite),
            Some(meerkat_store::RealmOrigin::Explicit),
        )
        .await
        .expect("open realm persistence");
        persistence
    }

    /// The runtime of a runtime-backed composition over `persistence`, whose
    /// factory carries `review`.
    fn compose_with_review(
        temp: &TempDir,
        persistence: crate::PersistenceBundle,
        review: Arc<meerkat_core::approval::review::BoundOperationReview>,
    ) -> Result<Arc<MeerkatMachine>, RuntimeBackedCompositionError> {
        let factory =
            crate::AgentFactory::new(temp.path().join("sessions")).with_operation_review(review);
        let mut builder = FactoryAgentBuilder::new(factory, crate::Config::default());
        builder.default_llm_client = Some(Arc::new(TestClient::default()));
        build_runtime_backed_service(builder, 4, persistence)
            .map(|(_service, runtime_adapter)| runtime_adapter)
    }

    /// The runtime of a runtime-backed composition over a fresh sqlite realm
    /// under `temp`, whose factory carries `review`.
    async fn runtime_composed_with(
        temp: &TempDir,
        review: Arc<meerkat_core::approval::review::BoundOperationReview>,
    ) -> Arc<MeerkatMachine> {
        compose_with_review(temp, consent_realm_persistence(temp).await, review)
            .expect("compose the runtime-backed service")
    }

    /// Consent owner loss (3): the runtime-backed composition installs the
    /// approval owner that issues the factory's R3 human consent as its
    /// runtime's owner-loss settlement, and it is that very owner: while it
    /// is unavailable, a registration whose claim lineage owes a settlement
    /// is refused and nothing is published; while it is available, the
    /// registration settles and records its settlement. Without a human
    /// consent route nothing is installed, and nothing is recorded as
    /// settled.
    #[tokio::test]
    async fn build_runtime_backed_service_installs_the_issuing_consent_owner() {
        let temp = tempfile::tempdir().expect("tempdir");
        let adapter = runtime_composed_with(
            &temp,
            operation_review(
                meerkat_core::ApprovalService::unavailable("the issuing consent owner is down"),
                true,
            ),
        )
        .await;
        assert!(adapter.has_consent_owner_loss_settlement());
        let session_id = SessionId::new();
        let refused = adapter
            .register_session(session_id.clone())
            .await
            .expect_err("an unavailable issuing owner settles nothing");
        assert!(
            matches!(
                &refused,
                meerkat_runtime::RuntimeControlPlaneError::ConsentOwnerLossUnsettled {
                    session_id: refused_id,
                } if refused_id == &session_id
            ),
            "{refused:?}"
        );
        assert!(!adapter.contains_session(&session_id).await);

        let temp = tempfile::tempdir().expect("tempdir");
        let adapter = runtime_composed_with(
            &temp,
            operation_review(meerkat_core::ApprovalService::new(), true),
        )
        .await;
        let session_id = SessionId::new();
        adapter
            .register_session(session_id.clone())
            .await
            .expect("the issuing owner settles and the registration publishes");
        assert!(
            adapter
                .session_owner_loss_proof(&session_id)
                .await
                .is_some(),
            "the settlement is recorded"
        );

        let temp = tempfile::tempdir().expect("tempdir");
        let adapter = runtime_composed_with(
            &temp,
            operation_review(meerkat_core::ApprovalService::new(), false),
        )
        .await;
        assert!(!adapter.has_consent_owner_loss_settlement());
        let session_id = SessionId::new();
        adapter
            .register_session(session_id.clone())
            .await
            .expect("registers without a consent owner");
        assert!(
            adapter
                .session_owner_loss_proof(&session_id)
                .await
                .is_none(),
            "nothing is recorded as settled"
        );
    }

    /// Consent owner loss (3): over a shared persistence whose runtime
    /// already registered a session, a composition whose factory routes R3
    /// to human consent fails with the runtime's typed refusal before any
    /// service is exposed, and the runtime keeps that registration and stays
    /// without an issuing owner.
    #[tokio::test]
    async fn a_pre_registered_shared_runtime_fails_a_consent_composition() {
        let temp = tempfile::tempdir().expect("tempdir");
        let persistence = consent_realm_persistence(&temp).await;
        let shared = persistence.runtime_adapter();
        let registered = SessionId::new();
        shared
            .register_session(registered.clone())
            .await
            .expect("registered before the composition");

        assert_eq!(
            compose_with_review(
                &temp,
                persistence.clone(),
                operation_review(meerkat_core::ApprovalService::new(), true),
            )
            .err(),
            Some(RuntimeBackedCompositionError::ConsentOwnerRefused(
                meerkat_runtime::ConsentOwnerLossInstallRefused::SessionsRegistered
            )),
            "the composition fails instead of serving"
        );
        assert!(
            shared.contains_session(&registered).await,
            "the existing registration stays"
        );
        assert!(
            !shared.has_consent_owner_loss_settlement(),
            "no issuing owner was installed"
        );
    }

    /// Consent owner loss (3): over a shared persistence whose runtime
    /// already installed one issuing consent owner, a composition with a
    /// different issuing owner fails with the runtime's typed refusal before
    /// any service is exposed; the first owner stays installed and still
    /// settles the next registration.
    #[tokio::test]
    async fn a_conflicting_issuing_consent_owner_fails_the_composition() {
        let temp = tempfile::tempdir().expect("tempdir");
        let persistence = consent_realm_persistence(&temp).await;
        let first = compose_with_review(
            &temp,
            persistence.clone(),
            operation_review(meerkat_core::ApprovalService::new(), true),
        )
        .expect("the first issuing owner is installed");

        assert_eq!(
            compose_with_review(
                &temp,
                persistence.clone(),
                operation_review(
                    meerkat_core::ApprovalService::unavailable("a different issuing owner"),
                    true,
                ),
            )
            .err(),
            Some(RuntimeBackedCompositionError::ConsentOwnerRefused(
                meerkat_runtime::ConsentOwnerLossInstallRefused::AlreadyInstalled
            )),
            "the composition fails instead of replacing the issuing owner"
        );
        let session_id = SessionId::new();
        first
            .register_session(session_id.clone())
            .await
            .expect("the first issuing owner still settles");
        assert!(
            first.session_owner_loss_proof(&session_id).await.is_some(),
            "the first issuing owner recorded the settlement"
        );
    }

    /// The executor contract for the runtime-backed (persistent) executor: a
    /// boundary cancel the runtime loop applies while no run is active is a
    /// no-op, so the session keeps serving input.
    #[tokio::test]
    async fn persistent_runtime_executor_idle_boundary_cancel_conformance() {
        let temp = tempfile::tempdir().expect("tempdir");
        let calls = Arc::new(AtomicUsize::new(0));
        let constructions = Arc::new(AtomicUsize::new(0));
        let captured = CapturedControllerClient::default();
        let (service, adapter) = build_controller_setup_service(
            &temp,
            true,
            Arc::clone(&calls),
            Arc::clone(&constructions),
            Arc::clone(&captured),
        )
        .await;
        let session = Session::new();
        let session_id = session.id().clone();
        let attachment = attach_empty_controller_runtime(&service, &adapter, &session_id).await;
        let admission = service
            .reserve_create_session_admission()
            .await
            .expect("capacity");
        Box::pin(
            materialize_attached_session_controller_with_reserved_admission(
                &service,
                &adapter,
                attachment,
                session,
                make_request(SessionBuildOptions::default()),
                admission,
            ),
        )
        .await
        .expect("materialize the session's actor");
        meerkat_runtime::assert_idle_boundary_cancel_keeps_the_session_serving(
            &adapter,
            &session_id,
        )
        .await;
        expect_unregister_completion(&adapter, &session_id).await;
    }

    async fn expect_prompt_completion(
        adapter: &Arc<MeerkatMachine>,
        session_id: &SessionId,
        prompt: &str,
    ) {
        let (_outcome, handle) = adapter
            .accept_input_with_completion(session_id, Input::Prompt(PromptInput::new(prompt, None)))
            .await
            .expect("accept prompt input");
        let handle = handle.expect("completion handle");
        let outcome = tokio::time::timeout(Duration::from_secs(2), handle.wait())
            .await
            .expect("prompt should complete")
            .expect("completion waiter should resolve");
        assert!(
            matches!(outcome, CompletionOutcome::Completed(ref run) if run.text == "ok"),
            "unexpected completion outcome: {outcome:?}"
        );
    }

    async fn expect_unregister_completion(adapter: &MeerkatMachine, session_id: &SessionId) {
        let expected_runtime_id = meerkat_runtime::LogicalRuntimeId::for_session(session_id);
        tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                match adapter.unregister_session(session_id).await {
                    Ok(()) => break,
                    Err(RuntimeDriverError::UnregisterInProgress { runtime_id }) => {
                        assert_eq!(
                            &runtime_id, &expected_runtime_id,
                            "unregister coordinator reported the wrong runtime identity"
                        );
                    }
                    Err(error) => panic!(
                        "unregister coordinator failed for runtime {expected_runtime_id}: {error}"
                    ),
                }
            }
        })
        .await
        .expect("unregister coordinator should complete within the test deadline");
        assert!(
            !adapter.contains_session(session_id).await,
            "completed unregister must remove runtime {expected_runtime_id}"
        );
    }

    #[tokio::test]
    async fn materialize_session_unregisters_prepared_runtime_on_create_failure() {
        let temp = tempfile::tempdir().expect("tempdir");
        let (service, adapter) = build_test_service(&temp).await;
        let session = Session::new();
        let session_id = session.id().clone();

        let error = Box::pin(materialize_session(
            &service,
            &adapter,
            session,
            make_request(SessionBuildOptions {
                max_inline_peer_notifications: Some(-2),
                ..Default::default()
            }),
            {
                let service = Arc::clone(&service);
                let adapter = Arc::clone(&adapter);
                move |session_id| default_persistent_executor(service, adapter, session_id)
            },
        ))
        .await
        .expect_err("invalid build settings must fail");

        assert!(
            error
                .to_string()
                .contains("max_inline_peer_notifications=-2 is invalid"),
            "unexpected error: {error}"
        );

        let result = adapter
            .accept_input_with_completion(
                &session_id,
                Input::Prompt(PromptInput::new("must stay unregistered", None)),
            )
            .await;
        match result {
            Err(RuntimeDriverError::NotReady {
                state: RuntimeState::Destroyed,
            }) => {}
            Err(error) => panic!("unexpected runtime error after failed materialization: {error}"),
            Ok(_) => panic!("failed materialization must unregister prepared runtime session"),
        }
    }

    #[tokio::test]
    async fn materialize_session_create_failure_preserves_existing_runtime_registration() {
        let temp = tempfile::tempdir().expect("tempdir");
        let (service, adapter) = build_test_service(&temp).await;
        let session = Session::new();
        let session_id = session.id().clone();
        adapter
            .prepare_bindings(session_id.clone())
            .await
            .expect("prepare existing runtime registration");

        let error = Box::pin(materialize_session(
            &service,
            &adapter,
            session,
            make_request(SessionBuildOptions {
                max_inline_peer_notifications: Some(-2),
                ..Default::default()
            }),
            {
                let service = Arc::clone(&service);
                let adapter = Arc::clone(&adapter);
                move |session_id| default_persistent_executor(service, adapter, session_id)
            },
        ))
        .await
        .expect_err("invalid build settings must fail");

        assert!(
            error
                .to_string()
                .contains("max_inline_peer_notifications=-2 is invalid"),
            "unexpected error: {error}"
        );
        assert!(
            adapter.contains_session(&session_id).await,
            "failed materialization must not unregister pre-existing runtime registration"
        );
        expect_unregister_completion(&adapter, &session_id).await;
    }

    #[tokio::test]
    async fn materialize_session_capacity_full_rejects_before_prepare_bindings() {
        let temp = tempfile::tempdir().expect("tempdir");
        let (service, adapter) = build_test_service_with_capacity(&temp, 1).await;

        let existing = service
            .create_session(make_request(SessionBuildOptions::default()))
            .await
            .expect("fill active admission capacity");
        let candidate = Session::new();
        let candidate_id = candidate.id().clone();

        let error = Box::pin(materialize_session(
            &service,
            &adapter,
            candidate,
            make_request(SessionBuildOptions::default()),
            {
                let service = Arc::clone(&service);
                let adapter = Arc::clone(&adapter);
                move |session_id| default_persistent_executor(service, adapter, session_id)
            },
        ))
        .await
        .expect_err("capacity-full materialization should fail before runtime prepare");

        assert!(
            error.to_string().contains("Max sessions"),
            "unexpected materialization error: {error}"
        );
        assert!(
            !adapter.contains_session(&candidate_id).await,
            "capacity-full materialization must not prepare runtime bindings"
        );

        service
            .discard_live_session(&existing.session_id)
            .await
            .expect("cleanup capacity filler");
        expect_unregister_completion(&adapter, &existing.session_id).await;
    }

    #[tokio::test]
    async fn materialize_session_attaches_executor_and_runs_prompt() {
        let temp = tempfile::tempdir().expect("tempdir");
        let (service, adapter) = build_test_service(&temp).await;

        let result = Box::pin(materialize_session(
            &service,
            &adapter,
            Session::new(),
            make_request(SessionBuildOptions::default()),
            {
                let service = Arc::clone(&service);
                let adapter = Arc::clone(&adapter);
                move |session_id| default_persistent_executor(service, adapter, session_id)
            },
        ))
        .await
        .expect("create session with shared default executor");

        expect_prompt_completion(
            &adapter,
            &result.session_id,
            "shared default executor prompt",
        )
        .await;
        expect_unregister_completion(&adapter, &result.session_id).await;
    }

    /// This executor hands a turn's metadata to the session service and
    /// applies no per-turn LLM reconfigure. A turn whose metadata names a
    /// reasoning effort level the session is not at is refused there, not
    /// run without the level: the caller is answered with the refusal,
    /// nothing is sent to the provider, and the session keeps serving.
    ///
    /// The durable terminal reason of the refused input is the retry cap
    /// today, not the refusal. The refusal comes before the run starts, and
    /// the machine replays a refused start like any failed start: the input
    /// is refused again on each replay and ends `Abandoned` with
    /// `MaxAttemptsExhausted`. It is terminal within a bounded wait, never
    /// left queued. `assert_refused_start_terminal` holds that expectation
    /// alone: it is the one assertion to change once a refused start ends on
    /// its first attempt with the refusal as its durable reason.
    ///
    /// A turn that names the state the session is already at goes on, and
    /// with a level on the session it fails inside the run with the typed
    /// refusal of a level no source states for the route, its input
    /// consumed. The session is built at the level while the test client
    /// reports a route that accepts it (a build refuses a level no source
    /// states); the client reports no route from then on.
    #[tokio::test]
    async fn turn_reasoning_effort_not_applied_is_refused_and_ends_at_the_retry_cap_today() {
        use meerkat_core::lifecycle::run_primitive::{
            ProviderParamsOverride, RuntimeTurnMetadata, TurnMetadataOverride,
        };
        use meerkat_core::model_profile::capabilities::EffortLevel;

        const NOT_APPLIED: &str =
            "the turn's reasoning_effort was not applied to the session before the turn";
        const UNRESOLVED: &str = "no source states the levels this route accepts";

        /// Reports its inner client's route until `reports_route` is turned
        /// off, then no route: no source states the levels it accepts.
        struct RouteSwitchClient {
            inner: ControllerSetupClient,
            reports_route: Arc<AtomicBool>,
        }

        #[async_trait::async_trait]
        impl LlmClient for RouteSwitchClient {
            fn reasoning_route(&self) -> Option<meerkat_core::ReasoningRouteObservation> {
                if self.reports_route.load(Ordering::SeqCst) {
                    self.inner.reasoning_route()
                } else {
                    None
                }
            }

            fn project_replay_messages(
                &self,
                messages: &[meerkat_core::Message],
            ) -> Result<Vec<meerkat_core::Message>, LlmError> {
                self.inner.project_replay_messages(messages)
            }

            fn stream<'a>(&'a self, request: &'a LlmRequest) -> LlmStream<'a> {
                self.inner.stream(request)
            }

            fn provider(&self) -> meerkat_core::Provider {
                self.inner.provider()
            }

            async fn health_check(&self) -> Result<(), LlmError> {
                Ok(())
            }
        }

        let temp = tempfile::tempdir().expect("tempdir");
        let provider_requests = Arc::new(AtomicUsize::new(0));
        let reports_route = Arc::new(AtomicBool::new(true));
        // The client reports the family's direct route, whose catalog row
        // accepts `high` for this model: a session created at `high` passes
        // the build's level check and reaches the turn-level rules below.
        let (service, adapter) = build_test_service_with_llm(
            &temp,
            Arc::new(RouteSwitchClient {
                inner: ControllerSetupClient {
                    inner: TestClient::for_provider(meerkat_core::Provider::OpenAI)
                        .with_reasoning_route(
                            meerkat_core::direct_route_observation(meerkat_core::Provider::OpenAI)
                                .expect("the family has a direct route"),
                        ),
                    selection: None,
                    calls: Arc::clone(&provider_requests),
                },
                reports_route: Arc::clone(&reports_route),
            }),
        )
        .await;
        let materialize = |build: SessionBuildOptions| {
            let service = Arc::clone(&service);
            let adapter = Arc::clone(&adapter);
            async move {
                Box::pin(materialize_session(
                    &service,
                    &adapter,
                    Session::new(),
                    make_request(build),
                    {
                        let service = Arc::clone(&service);
                        let adapter = Arc::clone(&adapter);
                        move |session_id| default_persistent_executor(service, adapter, session_id)
                    },
                ))
                .await
                .expect("materialize session")
                .session_id
            }
        };
        let turn = |session_id: SessionId, level: Option<TurnMetadataOverride<EffortLevel>>| {
            let adapter = Arc::clone(&adapter);
            async move {
                let metadata = level.map(|level| RuntimeTurnMetadata {
                    reasoning_effort: Some(level),
                    ..Default::default()
                });
                let (accepted, handle) = adapter
                    .accept_input_with_completion(
                        &session_id,
                        Input::Prompt(PromptInput::new("hello", metadata)),
                    )
                    .await
                    .expect("accept prompt input");
                let outcome = tokio::time::timeout(
                    Duration::from_secs(10),
                    handle.expect("completion handle").wait(),
                )
                .await
                .expect("the input settles")
                .expect("completion waiter should resolve");
                // The caller is answered on the first attempt; the machine
                // may still be replaying a refused start. Wait (bounded) for
                // the input to leave the active set, then read its terminal.
                let mut active = Vec::new();
                for _ in 0..400 {
                    active = meerkat_runtime::SessionServiceRuntimeExt::list_active_inputs(
                        adapter.as_ref(),
                        &session_id,
                    )
                    .await
                    .expect("list active inputs");
                    if active.is_empty() {
                        break;
                    }
                    tokio::time::sleep(Duration::from_millis(25)).await;
                }
                assert!(
                    active.is_empty(),
                    "the input is terminal, not left pending: {active:?}"
                );
                let meerkat_runtime::AcceptOutcome::Accepted { input_id, .. } = accepted else {
                    panic!("the prompt input is accepted: {accepted:?}");
                };
                let terminal = meerkat_runtime::SessionServiceRuntimeExt::input_state(
                    adapter.as_ref(),
                    &session_id,
                    &input_id,
                )
                .await
                .expect("read the input's state")
                .expect("the input's state is kept")
                .seed
                .terminal_outcome
                .expect("the input has a terminal outcome");
                (outcome, terminal)
            }
        };
        type Settled = (CompletionOutcome, meerkat_runtime::InputTerminalOutcome);
        // The durable terminal of an input whose start was refused. Today:
        // replayed, then abandoned at the retry cap.
        let assert_refused_start_terminal = |terminal: &meerkat_runtime::InputTerminalOutcome| {
            assert!(
                matches!(
                    terminal,
                    meerkat_runtime::InputTerminalOutcome::Abandoned {
                        reason: meerkat_runtime::InputAbandonReason::MaxAttemptsExhausted { .. }
                    }
                ),
                "a refused start ends abandoned at the retry cap today: {terminal:?}"
            );
        };
        // Refused by the session service before the run: the caller is
        // answered with the refusal.
        let refused_before_the_run = |(outcome, terminal): &Settled| {
            assert!(
                matches!(
                    outcome,
                    CompletionOutcome::AbandonedWithError { reason, error }
                        if reason.contains(NOT_APPLIED)
                            && error.terminal
                            && error.outcome == Some(meerkat_core::TurnTerminalOutcome::Failed)
                ),
                "expected the not-applied refusal: {outcome:?}"
            );
            assert_refused_start_terminal(terminal);
        };
        // Refused inside the run when its level is resolved for the route:
        // the run failed through the turn authority and consumed its input.
        let refused_inside_the_run = |(outcome, terminal): &Settled| {
            assert!(
                matches!(
                    outcome,
                    CompletionOutcome::AbandonedWithError { reason, error }
                        if reason.contains(UNRESOLVED) && error.terminal
                ),
                "expected the refusal of a level no source states: {outcome:?}"
            );
            assert_eq!(terminal, &meerkat_runtime::InputTerminalOutcome::Consumed);
        };
        let completed = |(outcome, terminal): &Settled| {
            assert!(
                matches!(outcome, CompletionOutcome::Completed(run) if run.text == "ok"),
                "unexpected completion outcome: {outcome:?}"
            );
            assert_eq!(terminal, &meerkat_runtime::InputTerminalOutcome::Consumed);
        };

        // A session with no level.
        let plain = materialize(SessionBuildOptions::default()).await;
        let settled = turn(
            plain.clone(),
            Some(TurnMetadataOverride::Set(EffortLevel::High)),
        )
        .await;
        refused_before_the_run(&settled);
        assert_eq!(provider_requests.load(Ordering::SeqCst), 0);
        // The session keeps serving, and no level was stored on it.
        completed(&turn(plain.clone(), None).await);
        assert_eq!(provider_requests.load(Ordering::SeqCst), 1);
        // Clearing a level the session does not have names the state it is
        // at: the turn runs.
        completed(&turn(plain.clone(), Some(TurnMetadataOverride::Clear)).await);
        assert_eq!(provider_requests.load(Ordering::SeqCst), 2);

        // A session created at `high`.
        let at_high = materialize(SessionBuildOptions {
            provider_params: Some(ProviderParamsOverride {
                reasoning_effort: Some(EffortLevel::High),
                ..Default::default()
            }),
            ..Default::default()
        })
        .await;
        // From here on the client reports no route: no source states the
        // levels the session's route accepts.
        reports_route.store(false, Ordering::SeqCst);
        // The turn names the state the session is at: it goes on, to the
        // refusal of a level no source states for the route.
        let settled = turn(
            at_high.clone(),
            Some(TurnMetadataOverride::Set(EffortLevel::High)),
        )
        .await;
        refused_inside_the_run(&settled);
        // Another level, or a clear, was not applied: refused here.
        let settled = turn(
            at_high.clone(),
            Some(TurnMetadataOverride::Set(EffortLevel::Low)),
        )
        .await;
        refused_before_the_run(&settled);
        let settled = turn(at_high.clone(), Some(TurnMetadataOverride::Clear)).await;
        refused_before_the_run(&settled);
        assert_eq!(
            provider_requests.load(Ordering::SeqCst),
            2,
            "no refused turn reached the provider"
        );

        expect_unregister_completion(&adapter, &plain).await;
        expect_unregister_completion(&adapter, &at_high).await;
    }

    #[tokio::test]
    async fn persistent_cleanup_capability_discards_live_actor_without_terminalizing_runtime() {
        let temp = tempfile::tempdir().expect("tempdir");
        let (service, adapter) = build_test_service(&temp).await;
        let result = Box::pin(materialize_session(
            &service,
            &adapter,
            Session::new(),
            make_request(SessionBuildOptions::default()),
            {
                let service = Arc::clone(&service);
                let adapter = Arc::clone(&adapter);
                move |session_id| default_persistent_executor(service, adapter, session_id)
            },
        ))
        .await
        .expect("materialize runtime-backed cleanup fixture");
        let runtime_state_before = adapter
            .runtime_state(&result.session_id)
            .await
            .expect("runtime state before degraded cleanup");
        let cleanup = persistent_runtime_post_stop_cleanup_handle(
            Arc::clone(&service),
            result.session_id.clone(),
        );
        assert_eq!(
            cleanup.durability_reload_cleanup_capability(),
            meerkat_core::lifecycle::core_executor::CoreDurabilityReloadCleanupCapability::ProcessLocalNonTerminal
        );
        cleanup
            .prepare_durability_reload_cleanup()
            .await
            .expect("bind exact runtime-backed cleanup witness");

        cleanup
            .cleanup_after_durability_reload_required()
            .await
            .expect("degraded cleanup discards process-local actor");

        assert!(
            service
                .live_session_actor_witness(&result.session_id)
                .await
                .is_none(),
            "degraded cleanup must remove the live actor"
        );
        assert_eq!(
            adapter
                .runtime_state(&result.session_id)
                .await
                .expect("runtime state after degraded cleanup"),
            runtime_state_before,
            "degraded cleanup must not publish a terminal runtime lifecycle"
        );
        adapter
            .unregister_session(&result.session_id)
            .await
            .expect("cleanup runtime registration");
    }

    #[tokio::test]
    async fn stale_persistent_cleanup_handle_cannot_discard_replacement_actor() {
        let temp = tempfile::tempdir().expect("tempdir");
        let (service, _adapter) = build_test_service(&temp).await;
        let first = service
            .create_session(make_request(SessionBuildOptions::default()))
            .await
            .expect("materialize actor A");
        let session_id = first.session_id;
        let actor_a = service
            .live_session_actor_witness(&session_id)
            .await
            .expect("actor A witness");
        let cleanup =
            persistent_runtime_post_stop_cleanup_handle(Arc::clone(&service), session_id.clone());
        cleanup
            .prepare_durability_reload_cleanup()
            .await
            .expect("bind cleanup to actor A");
        service
            .discard_live_session_actor_after_durability_reload_required(&actor_a)
            .await
            .expect("remove actor A");

        let durable = service
            .load_authoritative_session(&session_id)
            .await
            .expect("load durable actor snapshot")
            .expect("durable actor snapshot exists");
        let recovered = build_recovered_session(
            durable,
            &SurfaceSessionRecoveryOverrides::default(),
            SurfaceSessionRecoveryContext::default(),
        )
        .expect("build actor B recovery request")
        .into_deferred_create_request();
        let actor_b = service
            .create_session(recovered)
            .await
            .expect("materialize same-ID actor B");
        assert_eq!(actor_b.session_id, session_id);
        let actor_b_witness = service
            .live_session_actor_witness(&session_id)
            .await
            .expect("actor B witness");
        assert_ne!(actor_a, actor_b_witness);
        let boundary = service
            .acquire_runtime_turn_finalization_guard(&session_id)
            .await;
        assert!(
            matches!(
                service
                    .pin_controller_client_for_actor_under_runtime_turn_boundary(&actor_a)
                    .await,
                Err(SessionError::NotFound { .. })
            ),
            "a stale actor query must not return the replacement actor's client"
        );
        drop(boundary);

        let error = cleanup
            .cleanup_after_durability_reload_required()
            .await
            .expect_err("stale cleanup must reject replacement actor B");
        assert!(error.to_string().contains("replacement live actor"));
        assert_eq!(
            service.live_session_actor_witness(&session_id).await,
            Some(actor_b_witness),
            "stale actor-A cleanup must not remove actor B"
        );
        service
            .discard_live_session(&session_id)
            .await
            .expect("clean actor B fixture");
    }

    /// A session of the shipped runtime-backed service whose executor stop
    /// the store could not record. The stop answers the reload refusal and
    /// the registration requires a reload. That reload is taken: it replaces
    /// the registration, removes the session actor the discarded registration
    /// served, and the session is materialized again and runs a prompt in the
    /// same process.
    #[tokio::test]
    async fn a_session_whose_stop_record_failed_is_reloaded_and_serves_again() {
        let temp = tempfile::tempdir().expect("tempdir");
        let jsonl_store = Arc::new(JsonlStore::new(temp.path().join("sessions")));
        jsonl_store
            .init()
            .await
            .expect("initialize the session projection");
        let runtime_store = Arc::new(meerkat_runtime::InMemoryRuntimeStore::new());
        let persistence = PersistenceBundle::new(
            jsonl_store as Arc<dyn SessionStore>,
            Arc::clone(&runtime_store) as Arc<dyn meerkat_runtime::RuntimeStore>,
            Arc::new(MemoryBlobStore::new()),
        )
        .expect("construct runtime authority");
        let factory = crate::AgentFactory::new(temp.path().join("sessions"));
        let mut builder = FactoryAgentBuilder::new(factory, crate::Config::default());
        builder.default_llm_client = Some(Arc::new(TestClient::for_provider(
            meerkat_core::Provider::OpenAI,
        )));
        let (service, adapter) = build_runtime_backed_service(builder, 4, persistence)
            .expect("compose the runtime-backed service");
        let service = Arc::new(service);

        let initial = Box::pin(materialize_session(
            &service,
            &adapter,
            Session::new(),
            make_request(SessionBuildOptions::default()),
            {
                let service = Arc::clone(&service);
                let adapter = Arc::clone(&adapter);
                move |session_id| default_persistent_executor(service, adapter, session_id)
            },
        ))
        .await
        .expect("materialize the runtime-backed session");
        let session_id = initial.session_id;
        expect_prompt_completion(&adapter, &session_id, "a prompt before the stop").await;
        let registration = adapter
            .current_session_registration_witness(&session_id)
            .await
            .expect("the session is registered");

        runtime_store.fail_next_machine_lifecycle_commit();
        let stopped = tokio::time::timeout(
            Duration::from_secs(30),
            adapter.stop_runtime_executor(&session_id, "a stop whose record the store fails"),
        )
        .await
        .expect("the stop answers");
        assert!(
            matches!(
                stopped,
                Err(RuntimeDriverError::RecoveryRepairBlocked { .. })
            ),
            "premise: a stop whose record fails answers the reload refusal, not {stopped:?}"
        );
        assert!(
            adapter
                .durability_reload_required(&session_id)
                .await
                .is_some(),
            "premise: the failed record leaves the registration requiring a reload"
        );

        let reloaded = tokio::time::timeout(
            Duration::from_secs(30),
            adapter.recover_or_discard_reload_required_registration_if_current(&registration),
        )
        .await
        .expect("the reload answers");
        assert!(
            matches!(
                reloaded,
                Ok(meerkat_runtime::ReloadRequiredRegistrationDisposition::Discarded)
            ),
            "the reload the failed stop asks for is taken: {reloaded:?}"
        );
        assert!(
            adapter
                .durability_reload_required(&session_id)
                .await
                .is_none(),
            "the registration the reload put in place requires no reload"
        );
        assert!(
            service
                .live_session_actor_witness(&session_id)
                .await
                .is_none(),
            "the reload removed the session actor the discarded registration served"
        );

        let persisted = service
            .load_authoritative_session(&session_id)
            .await
            .expect("load authoritative session")
            .expect("authoritative session should exist");
        let recovered = build_recovered_session(
            persisted.clone(),
            &SurfaceSessionRecoveryOverrides::default(),
            SurfaceSessionRecoveryContext::default(),
        )
        .expect("build recovered actor request");
        let again = Box::pin(materialize_session(
            &service,
            &adapter,
            persisted,
            recovered.into_deferred_create_request(),
            {
                let service = Arc::clone(&service);
                let adapter = Arc::clone(&adapter);
                move |session_id| default_persistent_executor(service, adapter, session_id)
            },
        ))
        .await
        .expect("the session materializes again after the reload");
        assert_eq!(again.session_id, session_id);
        expect_prompt_completion(&adapter, &session_id, "a prompt after the reload").await;
        expect_unregister_completion(&adapter, &session_id).await;
    }

    #[tokio::test]
    async fn materialize_session_reconstructs_actor_without_replacing_existing_attachment() {
        let temp = tempfile::tempdir().expect("tempdir");
        let (service, adapter) = build_test_service(&temp).await;
        let initial = Box::pin(materialize_session(
            &service,
            &adapter,
            Session::new(),
            make_request(SessionBuildOptions::default()),
            {
                let service = Arc::clone(&service);
                let adapter = Arc::clone(&adapter);
                move |session_id| default_persistent_executor(service, adapter, session_id)
            },
        ))
        .await
        .expect("materialize initial runtime-backed session");
        let session_id = initial.session_id;
        let original_witness = adapter
            .current_executor_attachment_witness(&session_id)
            .await
            .expect("initial materialization should commit an exact attachment");
        let persisted = service
            .load_authoritative_session(&session_id)
            .await
            .expect("load authoritative session")
            .expect("authoritative session should exist");
        let recovered = build_recovered_session(
            persisted.clone(),
            &SurfaceSessionRecoveryOverrides::default(),
            SurfaceSessionRecoveryContext::default(),
        )
        .expect("build recovered actor request");

        let turn_boundary = service
            .acquire_runtime_turn_finalization_guard(&session_id)
            .await;
        service
            .discard_live_session_under_runtime_turn_boundary(&session_id)
            .await
            .expect("discard only the live actor");
        assert_eq!(
            adapter
                .current_executor_attachment_witness(&session_id)
                .await
                .as_ref(),
            Some(&original_witness),
            "actor discard must leave the exact executor attachment serving"
        );
        drop(turn_boundary);

        let executor_factory_calls = Arc::new(AtomicUsize::new(0));
        let service_for_factory = Arc::clone(&service);
        let adapter_for_factory = Arc::clone(&adapter);
        let calls_for_factory = Arc::clone(&executor_factory_calls);
        let result = Box::pin(materialize_session(
            &service,
            &adapter,
            persisted,
            recovered.into_deferred_create_request(),
            move |session_id| {
                calls_for_factory.fetch_add(1, Ordering::SeqCst);
                default_persistent_executor(service_for_factory, adapter_for_factory, session_id)
            },
        ))
        .await
        .expect("reconstruct actor against the existing attachment");

        assert_eq!(result.session_id, session_id);
        assert_eq!(
            executor_factory_calls.load(Ordering::SeqCst),
            0,
            "existing-attachment materialization must not construct a replacement executor"
        );
        assert_eq!(
            adapter
                .current_executor_attachment_witness(&session_id)
                .await
                .as_ref(),
            Some(&original_witness),
            "actor reconstruction must preserve exact attachment identity"
        );
        expect_prompt_completion(&adapter, &session_id, "reconstructed actor prompt").await;
        expect_unregister_completion(&adapter, &session_id).await;
    }

    /// #1813: on a store that hosts sessions with OS-locked claims, the
    /// existing attachment's registration holds the session's claim, so the
    /// actor-only reconstruction's durable resume preparation joins that
    /// claim rather than refusing its own runtime owner. The attachment keeps
    /// the claim: another runtime owner is still refused afterwards.
    #[tokio::test]
    async fn materialize_session_reconstructs_actor_joining_its_attachments_hosting_claim() {
        let temp = tempfile::tempdir().expect("tempdir");
        let jsonl_store = Arc::new(JsonlStore::new(temp.path().join("sessions")));
        jsonl_store
            .init()
            .await
            .expect("initialize the session projection");
        let runtime_store: Arc<dyn meerkat_runtime::RuntimeStore> = Arc::new(
            meerkat_runtime::SqliteRuntimeStore::new(temp.path().join("runtime.sqlite3"))
                .expect("open the runtime store")
                .with_hosting_paths(meerkat_core::session_hosting::HostingPaths {
                    hosting_lock_dir: temp.path().join("hosting"),
                    cold_delivery_lock: temp.path().join("cold-delivery.lock"),
                    database: None,
                }),
        );
        let capability = runtime_store.hosting_capability();
        assert!(
            capability.is_cross_process(),
            "the store must host sessions with OS-locked claims: {capability:?}"
        );
        let persistence = PersistenceBundle::new(
            jsonl_store as Arc<dyn SessionStore>,
            runtime_store,
            Arc::new(MemoryBlobStore::new()),
        )
        .expect("construct runtime authority");
        let factory = crate::AgentFactory::new(temp.path().join("sessions"));
        let mut builder = FactoryAgentBuilder::new(factory, crate::Config::default());
        builder.default_llm_client = Some(Arc::new(TestClient::for_provider(
            meerkat_core::Provider::OpenAI,
        )));
        let (service, adapter) = build_runtime_backed_service(builder, 4, persistence)
            .expect("compose the runtime-backed service");
        let service = Arc::new(service);

        let initial = Box::pin(materialize_session(
            &service,
            &adapter,
            Session::new(),
            make_request(SessionBuildOptions::default()),
            {
                let service = Arc::clone(&service);
                let adapter = Arc::clone(&adapter);
                move |session_id| default_persistent_executor(service, adapter, session_id)
            },
        ))
        .await
        .expect("materialize the initial runtime-backed session");
        let session_id = initial.session_id;
        let original_witness = adapter
            .current_executor_attachment_witness(&session_id)
            .await
            .expect("initial materialization should commit an exact attachment");
        let persisted = service
            .load_authoritative_session(&session_id)
            .await
            .expect("load authoritative session")
            .expect("authoritative session should exist");
        let recovered = build_recovered_session(
            persisted.clone(),
            &SurfaceSessionRecoveryOverrides::default(),
            SurfaceSessionRecoveryContext::default(),
        )
        .expect("build recovered actor request");

        let turn_boundary = service
            .acquire_runtime_turn_finalization_guard(&session_id)
            .await;
        service
            .discard_live_session_under_runtime_turn_boundary(&session_id)
            .await
            .expect("discard only the live actor");
        drop(turn_boundary);

        let result = Box::pin(materialize_session(
            &service,
            &adapter,
            persisted,
            recovered.into_deferred_create_request(),
            {
                let service = Arc::clone(&service);
                let adapter = Arc::clone(&adapter);
                move |session_id| default_persistent_executor(service, adapter, session_id)
            },
        ))
        .await
        .expect("the reconstruction joins its attachment's hosting claim");
        assert_eq!(result.session_id, session_id);
        assert_eq!(
            adapter
                .current_executor_attachment_witness(&session_id)
                .await
                .as_ref(),
            Some(&original_witness),
            "actor reconstruction must preserve exact attachment identity"
        );
        assert!(
            matches!(
                meerkat_core::session_hosting::SessionHostingAuthority::new(
                    capability,
                    meerkat_core::session_hosting::HostingOwner::mint(),
                )
                .grant(&session_id),
                Err(meerkat_core::session_hosting::HostingRefused::ServedElsewhere(_))
            ),
            "the attachment keeps the session's hosting claim"
        );
        expect_prompt_completion(&adapter, &session_id, "reconstructed actor prompt").await;
        expect_unregister_completion(&adapter, &session_id).await;
    }

    #[tokio::test]
    async fn materialize_under_runtime_turn_boundary_is_actor_only() {
        let temp = tempfile::tempdir().expect("tempdir");
        let (service, adapter) = build_test_service(&temp).await;
        let initial = Box::pin(materialize_session(
            &service,
            &adapter,
            Session::new(),
            make_request(SessionBuildOptions::default()),
            {
                let service = Arc::clone(&service);
                let adapter = Arc::clone(&adapter);
                move |session_id| default_persistent_executor(service, adapter, session_id)
            },
        ))
        .await
        .expect("materialize initial runtime-backed session");
        let session_id = initial.session_id;
        let original_witness = adapter
            .current_executor_attachment_witness(&session_id)
            .await
            .expect("initial materialization should commit an exact attachment");
        let persisted = service
            .load_authoritative_session(&session_id)
            .await
            .expect("load authoritative session")
            .expect("authoritative session should exist");
        let recovered = build_recovered_session(
            persisted.clone(),
            &SurfaceSessionRecoveryOverrides::default(),
            SurfaceSessionRecoveryContext::default(),
        )
        .expect("build recovered actor request");
        let executor_factory_calls = Arc::new(AtomicUsize::new(0));

        let turn_boundary = service
            .acquire_runtime_turn_finalization_guard(&session_id)
            .await;
        service
            .discard_live_session_under_runtime_turn_boundary(&session_id)
            .await
            .expect("discard only the live actor");
        let calls_for_factory = Arc::clone(&executor_factory_calls);
        let result = Box::pin(materialize_session_under_runtime_turn_boundary(
            &service,
            &adapter,
            persisted,
            recovered.into_deferred_create_request(),
            move |_session_id| {
                calls_for_factory.fetch_add(1, Ordering::SeqCst);
                panic!("actor-only materialization must not invoke the executor factory")
            },
        ))
        .await
        .expect("reconstruct actor inside the existing executor boundary");

        assert_eq!(result.session_id, session_id);
        assert_eq!(
            executor_factory_calls.load(Ordering::SeqCst),
            0,
            "under-boundary recovery must remain actor-only"
        );
        assert_eq!(
            adapter
                .current_executor_attachment_witness(&session_id)
                .await
                .as_ref(),
            Some(&original_witness),
            "under-boundary actor recovery must preserve exact attachment identity"
        );
        drop(turn_boundary);

        expect_prompt_completion(&adapter, &session_id, "under-boundary actor recovery").await;
        expect_unregister_completion(&adapter, &session_id).await;
    }

    #[tokio::test]
    async fn materialize_session_stamps_eager_initial_turn_execution_kind() {
        let temp = tempfile::tempdir().expect("tempdir");
        let (service, adapter) = build_test_service(&temp).await;

        let mut request = make_request(SessionBuildOptions::default());
        request.initial_turn = meerkat_core::service::InitialTurnPolicy::RunImmediately;
        let result = Box::pin(materialize_session(
            &service,
            &adapter,
            Session::new(),
            request,
            {
                let service = Arc::clone(&service);
                let adapter = Arc::clone(&adapter);
                move |session_id| default_persistent_executor(service, adapter, session_id)
            },
        ))
        .await
        .expect("runtime-backed eager create should receive stamped metadata");

        assert_eq!(result.text, "ok");
        expect_unregister_completion(&adapter, &result.session_id).await;
    }

    #[tokio::test]
    async fn materialize_session_atomically_commits_failed_initial_turn() {
        let temp = tempfile::tempdir().expect("tempdir");
        let (service, adapter) =
            build_test_service_with_llm(&temp, Arc::new(TerminalLlmFailureClient)).await;
        let session = Session::new();
        let session_id = session.id().clone();
        let mut request = make_request(SessionBuildOptions::default());
        request.initial_turn = meerkat_core::service::InitialTurnPolicy::RunImmediately;
        request.prompt = "persist this failed initial turn".to_string().into();

        let error = Box::pin(materialize_session(&service, &adapter, session, request, {
            let service = Arc::clone(&service);
            let adapter = Arc::clone(&adapter);
            move |session_id| default_persistent_executor(service, adapter, session_id)
        }))
        .await
        .expect_err("fatal initial turn should preserve its typed public failure");

        assert!(
            matches!(
                &error,
                SurfaceRuntimeMaterializeError::Session(SessionError::Agent(
                    meerkat_core::AgentError::TerminalFailure {
                        cause_kind: meerkat_core::TurnTerminalCauseKind::LlmFailure,
                        ..
                    }
                ))
            ),
            "unexpected failed initial-turn surface error: {error}"
        );
        assert_eq!(
            adapter.runtime_state(&session_id).await.unwrap(),
            RuntimeState::Attached,
            "failed service turn must close the machine-owned run"
        );

        let runtime_snapshot = service
            .runtime_store()
            .load_session_snapshot(&meerkat_runtime::LogicalRuntimeId::for_session(&session_id))
            .await
            .expect("runtime snapshot read should succeed")
            .expect("failed turn transcript must commit with lifecycle authority");
        let committed: Session = serde_json::from_slice(&runtime_snapshot)
            .expect("failed runtime snapshot should deserialize");
        assert!(committed.messages().iter().any(|message| {
            format!("{message:?}").contains("persist this failed initial turn")
        }));

        expect_unregister_completion(&adapter, &session_id).await;
        let recovered = service
            .load_authoritative_session(&session_id)
            .await
            .expect("authoritative recovery read should succeed")
            .expect("failed transcript must survive live-session teardown");
        assert_eq!(recovered.messages(), committed.messages());
    }

    #[tokio::test]
    async fn materialize_session_commits_callback_pending_initial_turn_before_returning_error() {
        let temp = tempfile::tempdir().expect("tempdir");
        let llm = TestClient::new(vec![
            LlmEvent::ToolCallComplete {
                id: "toolu_callback".to_string(),
                name: "external_callback".to_string(),
                args: serde_json::json!({ "key": "alpha" }),
                meta: None,
            },
            LlmEvent::UsageUpdate {
                usage: meerkat_core::TurnUsage::host_declared(
                    meerkat_core::Provider::OpenAI,
                    "gpt-5.4",
                    meerkat_core::Usage::default(),
                ),
            },
            LlmEvent::Done {
                outcome: LlmDoneOutcome::success(meerkat_core::StopReason::ToolUse),
            },
        ]);
        let (service, adapter) = build_test_service_with_llm(&temp, Arc::new(llm)).await;
        let session = Session::new();
        let session_id = session.id().clone();
        let mut build = SessionBuildOptions {
            external_tools: Some(Arc::new(CallbackPendingDispatcher)),
            ..Default::default()
        };
        build.override_builtins = meerkat_core::ToolCategoryOverride::Disable;
        let mut request = make_request(build);
        request.initial_turn = meerkat_core::service::InitialTurnPolicy::RunImmediately;
        request.prompt = "call the external callback".to_string().into();

        let error = Box::pin(materialize_session(&service, &adapter, session, request, {
            let service = Arc::clone(&service);
            let adapter = Arc::clone(&adapter);
            move |session_id| default_persistent_executor(service, adapter, session_id)
        }))
        .await
        .expect_err("callback-pending initial turn should surface as a resumable error");

        assert!(
            matches!(
                error,
                SurfaceRuntimeMaterializeError::Session(SessionError::Agent(
                    meerkat_core::AgentError::CallbackPending { .. }
                ))
            ),
            "unexpected materialize error: {error}"
        );
        assert_eq!(
            adapter.runtime_state(&session_id).await.unwrap(),
            RuntimeState::Attached,
            "callback-pending service turn must close the machine-owned run"
        );
        let authoritative = service
            .load_authoritative_session(&session_id)
            .await
            .expect("authoritative load should succeed")
            .expect("callback-pending service turn should leave durable session truth");
        assert!(
            authoritative.messages().len() >= 2,
            "callback-pending service turn should persist the user/tool-call boundary"
        );

        expect_unregister_completion(&adapter, &session_id).await;
    }

    #[tokio::test]
    async fn materialize_session_stamps_existing_eager_initial_turn_metadata() {
        let temp = tempfile::tempdir().expect("tempdir");
        let (service, adapter) = build_test_service(&temp).await;

        let mut request = make_request(SessionBuildOptions {
            initial_turn_metadata: Some(RuntimeTurnMetadata {
                handling_mode: Some(HandlingMode::Queue),
                ..Default::default()
            }),
            ..Default::default()
        });
        request.initial_turn = meerkat_core::service::InitialTurnPolicy::RunImmediately;
        let result = Box::pin(materialize_session(
            &service,
            &adapter,
            Session::new(),
            request,
            {
                let service = Arc::clone(&service);
                let adapter = Arc::clone(&adapter);
                move |session_id| default_persistent_executor(service, adapter, session_id)
            },
        ))
        .await
        .expect("runtime-backed eager create should stamp supplied metadata");

        assert_eq!(result.text, "ok");
        expect_unregister_completion(&adapter, &result.session_id).await;
    }

    #[tokio::test]
    async fn materialize_session_hard_cancel_reaches_eager_first_turn_before_executor_attach() {
        let temp = tempfile::tempdir().expect("tempdir");
        let persistence = build_default_persistence(temp.path().join("sessions"))
            .await
            .expect("build default persistence");
        let started = Arc::new(AtomicBool::new(false));
        let release = Arc::new(Notify::new());
        let factory = crate::AgentFactory::new(temp.path().join("sessions"));
        let mut builder = FactoryAgentBuilder::new(factory, crate::Config::default());
        builder.default_llm_client = Some(Arc::new(BlockingClient {
            started: Arc::clone(&started),
            release: Arc::clone(&release),
        }));
        let (service, adapter) = build_runtime_backed_service(builder, 4, persistence)
            .expect("compose the runtime-backed service");
        let service = Arc::new(service);
        let session = Session::new();
        let session_id = session.id().clone();
        let mut request = make_request(SessionBuildOptions::default());
        request.initial_turn = meerkat_core::service::InitialTurnPolicy::RunImmediately;
        request.prompt = "blocking initial turn".to_string().into();

        let materialize_task = {
            let service = Arc::clone(&service);
            let adapter = Arc::clone(&adapter);
            let session_id_for_executor = session_id.clone();
            tokio::spawn(async move {
                Box::pin(materialize_session(&service, &adapter, session, request, {
                    let service = Arc::clone(&service);
                    let adapter = Arc::clone(&adapter);
                    move |_session_id| {
                        default_persistent_executor(
                            Arc::clone(&service),
                            Arc::clone(&adapter),
                            session_id_for_executor,
                        )
                    }
                }))
                .await
            })
        };

        tokio::time::timeout(Duration::from_secs(10), async {
            while !started.load(Ordering::SeqCst) {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("initial service-owned turn should start");

        adapter
            .hard_cancel_current_run(&session_id, "test eager materialization interrupt")
            .await
            .expect("hard cancel must reach the service-owned first turn before executor attach");

        let error = tokio::time::timeout(Duration::from_secs(10), materialize_task)
            .await
            .expect("materialization should finish after interrupt")
            .expect("materialization task should not panic")
            .expect_err("interrupted eager first turn should fail materialization");
        assert!(
            error.to_string().to_lowercase().contains("cancel"),
            "unexpected materialization error: {error}"
        );

        release.notify_waiters();
        expect_unregister_completion(&adapter, &session_id).await;
    }

    #[tokio::test]
    async fn direct_runtime_owned_eager_create_is_removed() {
        let temp = tempfile::tempdir().expect("tempdir");
        let (service, adapter) = build_test_service(&temp).await;
        let session = Session::new();
        let session_id = session.id().clone();
        let bindings = adapter
            .prepare_bindings(session_id.clone())
            .await
            .expect("prepare runtime bindings");

        let mut request = make_request(SessionBuildOptions {
            resume_session: Some(session),
            runtime_build_mode: meerkat_core::RuntimeBuildMode::SessionOwned(bindings),
            ..Default::default()
        });
        request.initial_turn = meerkat_core::service::InitialTurnPolicy::RunImmediately;
        request.prompt = "needs runtime stamp".to_string().into();

        let error = service
            .create_session(request)
            .await
            .expect_err("runtime-backed eager create must be removed");

        assert!(
            error.to_string().contains(
                "runtime-backed eager create_session must route through the MeerkatMachine service-turn commit protocol"
            ),
            "unexpected error: {error}"
        );
        expect_unregister_completion(&adapter, &session_id).await;
    }

    #[test]
    fn ensure_materialized_session_id_matches_reports_mismatch() {
        let expected = SessionId::new();
        let actual = SessionId::new();

        let error = ensure_materialized_session_id_matches(&expected, &actual)
            .expect_err("mismatched session ids must error");

        assert!(matches!(
            error,
            SurfaceRuntimeMaterializeError::SessionIdMismatch {
                expected: ref actual_expected,
                actual: ref actual_actual,
            } if *actual_expected == expected && *actual_actual == actual
        ));
    }

    #[tokio::test]
    async fn persistent_runtime_executor_stop_request_does_not_unregister_before_terminalization() {
        let temp = tempfile::tempdir().expect("tempdir");
        let (service, adapter) = build_test_service(&temp).await;
        let result = Box::pin(materialize_session(
            &service,
            &adapter,
            Session::new(),
            make_request(SessionBuildOptions::default()),
            {
                let service = Arc::clone(&service);
                let adapter = Arc::clone(&adapter);
                move |session_id| default_persistent_executor(service, adapter, session_id)
            },
        ))
        .await
        .expect("materialize session");

        let mut executor = PersistentRuntimeExecutor::new(
            Arc::clone(&service),
            Arc::clone(&adapter),
            result.session_id.clone(),
        );
        executor
            .stop_runtime_executor("test stop".to_string())
            .await
            .expect("stop runtime executor");

        assert!(
            adapter.contains_session(&result.session_id).await,
            "executor stop request must not unregister before machine-owned terminalization commits"
        );
    }

    #[tokio::test]
    async fn persistent_runtime_executor_interrupt_noops_without_active_run() {
        let temp = tempfile::tempdir().expect("tempdir");
        let (service, adapter) = build_test_service(&temp).await;
        let result = Box::pin(materialize_session(
            &service,
            &adapter,
            Session::new(),
            make_request(SessionBuildOptions::default()),
            {
                let service = Arc::clone(&service);
                let adapter = Arc::clone(&adapter);
                move |session_id| default_persistent_executor(service, adapter, session_id)
            },
        ))
        .await
        .expect("materialize session");

        let executor = PersistentRuntimeExecutor::new(
            Arc::clone(&service),
            Arc::clone(&adapter),
            result.session_id.clone(),
        );
        executor
            .interrupt_handle()
            .expect("interrupt handle")
            .hard_cancel_run_if_current(&meerkat_core::RunId::new(), "test cancel".to_string())
            .await
            .expect("interrupt without an active run is a no-op");

        expect_unregister_completion(&adapter, &result.session_id).await;
    }

    #[tokio::test]
    async fn persistent_runtime_executor_cancel_after_boundary_noops_without_active_run() {
        let temp = tempfile::tempdir().expect("tempdir");
        let (service, adapter) = build_test_service(&temp).await;
        let result = Box::pin(materialize_session(
            &service,
            &adapter,
            Session::new(),
            make_request(SessionBuildOptions::default()),
            {
                let service = Arc::clone(&service);
                let adapter = Arc::clone(&adapter);
                move |session_id| default_persistent_executor(service, adapter, session_id)
            },
        ))
        .await
        .expect("materialize session");

        let mut executor = PersistentRuntimeExecutor::new(
            Arc::clone(&service),
            Arc::clone(&adapter),
            result.session_id.clone(),
        );
        executor
            .cancel_after_boundary("test boundary cancel".to_string())
            .await
            .expect("boundary cancel without an active run is an executor-local no-op");

        expect_unregister_completion(&adapter, &result.session_id).await;
    }

    #[tokio::test]
    async fn persistent_runtime_executor_preserves_typed_terminal_failure_cause() {
        use futures::StreamExt;
        use meerkat_core::event::AgentEvent;
        use meerkat_core::lifecycle::InputId;
        use meerkat_core::lifecycle::RunId;
        use meerkat_core::lifecycle::core_executor::CoreApplyTerminal;
        use meerkat_core::lifecycle::run_primitive::{
            ConversationAppend, ConversationAppendRole, RunApplyBoundary, RuntimeExecutionKind,
            RuntimeTurnMetadata, StagedRunInput,
        };

        let temp = tempfile::tempdir().expect("tempdir");
        let (service, adapter) =
            build_test_service_with_llm(&temp, Arc::new(TerminalLlmFailureClient)).await;
        let result = Box::pin(materialize_session(
            &service,
            &adapter,
            Session::new(),
            make_request(SessionBuildOptions::default()),
            {
                let service = Arc::clone(&service);
                let adapter = Arc::clone(&adapter);
                move |session_id| default_persistent_executor(service, adapter, session_id)
            },
        ))
        .await
        .expect("materialize session");
        let mut events = service
            .subscribe_session_events(&result.session_id)
            .await
            .expect("subscribe_session_events");

        let mut executor = PersistentRuntimeExecutor::new(
            Arc::clone(&service),
            Arc::clone(&adapter),
            result.session_id.clone(),
        );
        let output = executor
            .apply(
                RunId::new(),
                RunPrimitive::StagedInput(StagedRunInput {
                    boundary: RunApplyBoundary::RunStart,
                    appends: vec![ConversationAppend {
                        runtime_source: None,
                        role: ConversationAppendRole::User,
                        content: CoreRenderable::Text {
                            text: "trigger terminal LLM failure".to_string(),
                        },
                        identity: None,
                    }],
                    contributing_input_ids: vec![InputId::new()],
                    turn_metadata: Some(RuntimeTurnMetadata {
                        execution_kind: Some(RuntimeExecutionKind::ContentTurn),
                        ..Default::default()
                    }),
                }),
            )
            .await
            .expect("terminal LLM failure should return the failed-but-applied carrier");

        assert_eq!(output.receipt.boundary, RunApplyBoundary::RunStart);
        assert!(
            output
                .whole_blob_bytes()
                .expect("failed-but-applied snapshot should encode")
                .is_some(),
            "failed-but-applied carrier must preserve the mutated session snapshot"
        );
        match output.terminal {
            Some(CoreApplyTerminal::MachineTerminalFailure { error }) => {
                assert!(error.terminal);
                assert_eq!(
                    error.outcome,
                    Some(meerkat_core::TurnTerminalOutcome::Failed)
                );
                assert_eq!(error.kind, meerkat_core::TurnTerminalCauseKind::LlmFailure);
                assert!(
                    error
                        .detail
                        .as_deref()
                        .is_some_and(|detail| detail.contains("provider auth denied")),
                    "machine-terminal carrier must preserve the concrete LLM failure detail"
                );
            }
            other => panic!("expected typed machine-terminal carrier, got {other:?}"),
        }

        let failed = tokio::time::timeout(std::time::Duration::from_secs(2), async {
            loop {
                let event = events.next().await.expect("run_failed event should exist");
                if matches!(event.payload, AgentEvent::RunFailed { .. }) {
                    break event.payload;
                }
            }
        })
        .await
        .expect("run_failed timeout");

        match failed {
            AgentEvent::RunFailed {
                error_report: report,
                ..
            } => {
                assert_eq!(report.class, meerkat_core::event::AgentErrorClass::Llm);
                assert_eq!(
                    report.reason,
                    Some(meerkat_core::event::AgentErrorReason::TurnTerminalCause {
                        outcome: meerkat_core::TurnTerminalOutcome::Failed,
                        cause_kind: meerkat_core::TurnTerminalCauseKind::LlmFailure,
                    })
                );
            }
            other => panic!("expected run_failed with typed report, got {other:?}"),
        }

        expect_unregister_completion(&adapter, &result.session_id).await;
    }

    #[cfg(feature = "comms")]
    #[tokio::test]
    async fn configure_peer_ingress_uses_service_comms_runtime() {
        let temp = tempfile::tempdir().expect("tempdir");
        let shared_runtime = Arc::new(
            CommsRuntime::inproc_only("surface-peer-ingress").expect("create inproc comms runtime"),
        );
        let (service, adapter) = build_test_service_with_runtime(&temp, Some(shared_runtime)).await;
        let result = Box::pin(materialize_session(
            &service,
            &adapter,
            Session::new(),
            make_request(SessionBuildOptions {
                comms_name: Some("surface-peer-ingress-session".to_string()),
                keep_alive: true,
                ..Default::default()
            }),
            {
                let service = Arc::clone(&service);
                let adapter = Arc::clone(&adapter);
                move |session_id| default_persistent_executor(service, adapter, session_id)
            },
        ))
        .await
        .expect("materialize session");

        configure_peer_ingress(&adapter, &service, &result.session_id, true)
            .await
            .expect("configure peer ingress");
        expect_prompt_completion(&adapter, &result.session_id, "peer ingress prompt").await;
        expect_unregister_completion(&adapter, &result.session_id).await;
    }

    #[cfg(feature = "comms")]
    #[tokio::test]
    async fn configure_peer_ingress_preserves_keep_alive_flag() {
        let temp = tempfile::tempdir().expect("tempdir");
        let shared_runtime = Arc::new(
            CommsRuntime::inproc_only("surface-keep-alive").expect("create inproc comms runtime"),
        );
        let (service, adapter) = build_test_service_with_runtime(&temp, Some(shared_runtime)).await;
        let result = Box::pin(materialize_session(
            &service,
            &adapter,
            Session::new(),
            make_request(SessionBuildOptions {
                comms_name: Some("surface-keep-alive-session".to_string()),
                keep_alive: true,
                ..Default::default()
            }),
            {
                let service = Arc::clone(&service);
                let adapter = Arc::clone(&adapter);
                move |session_id| default_persistent_executor(service, adapter, session_id)
            },
        ))
        .await
        .expect("materialize session");

        configure_peer_ingress(&adapter, &service, &result.session_id, false)
            .await
            .expect("configure peer ingress");
        let persisted = service
            .export_live_session(&result.session_id)
            .await
            .expect("export live session");
        assert!(
            persisted
                .session_metadata()
                .is_some_and(|metadata| metadata.keep_alive),
            "explicit peer ingress configuration must not mutate persisted keep_alive metadata"
        );

        expect_unregister_completion(&adapter, &result.session_id).await;
    }

    #[tokio::test]
    async fn persistent_runtime_executor_archived_normal_turn_requests_post_handoff_teardown() {
        use meerkat_core::lifecycle::run_primitive::{
            ConversationAppend, ConversationAppendRole, RunApplyBoundary, RuntimeExecutionKind,
            RuntimeTurnMetadata, StagedRunInput,
        };
        use meerkat_core::lifecycle::{InputId, RunId};

        let temp = tempfile::tempdir().expect("tempdir");
        let (service, adapter) = build_test_service(&temp).await;
        let result = Box::pin(materialize_session(
            &service,
            &adapter,
            Session::new(),
            make_request(SessionBuildOptions::default()),
            {
                let service = Arc::clone(&service);
                let adapter = Arc::clone(&adapter);
                move |session_id| default_persistent_executor(service, adapter, session_id)
            },
        ))
        .await
        .expect("materialize session");
        service
            .archive_with_machine_protocol(
                &result.session_id,
                MachineSessionArchiveProtocol::from_machine(adapter.as_ref()),
            )
            .await
            .expect("archive session through machine authority");

        let mut executor = PersistentRuntimeExecutor::new(
            Arc::clone(&service),
            Arc::clone(&adapter),
            result.session_id.clone(),
        );
        let rejected = executor
            .apply(
                RunId::new(),
                RunPrimitive::StagedInput(StagedRunInput {
                    boundary: RunApplyBoundary::RunStart,
                    appends: vec![ConversationAppend {
                        runtime_source: None,
                        role: ConversationAppendRole::User,
                        content: CoreRenderable::Text {
                            text: "normal turn after archive".to_string(),
                        },
                        identity: None,
                    }],
                    contributing_input_ids: vec![InputId::new()],
                    turn_metadata: Some(RuntimeTurnMetadata {
                        execution_kind: Some(RuntimeExecutionKind::ContentTurn),
                        ..Default::default()
                    }),
                }),
            )
            .await;

        assert!(matches!(
            rejected,
            Err(CoreExecutorError::TeardownRequired {
                reason: meerkat_core::lifecycle::core_executor::CoreExecutorTeardownReason::ArchivedSession,
                ..
            })
        ));
        assert!(
            adapter.contains_session(&result.session_id).await,
            "archived normal-turn apply must retain runtime authority until exact executor handoff"
        );
    }

    #[tokio::test]
    async fn persistent_runtime_executor_missing_normal_turn_requests_unavailable_teardown() {
        use meerkat_core::lifecycle::run_primitive::{
            ConversationAppend, ConversationAppendRole, RunApplyBoundary, RuntimeExecutionKind,
            RuntimeTurnMetadata, StagedRunInput,
        };
        use meerkat_core::lifecycle::{InputId, RunId};

        let temp = tempfile::tempdir().expect("tempdir");
        let (service, adapter) = build_test_service(&temp).await;
        let session_id = SessionId::new();
        adapter
            .register_session(session_id.clone())
            .await
            .expect("register prepared-only runtime authority");
        let mut executor = PersistentRuntimeExecutor::new(
            Arc::clone(&service),
            Arc::clone(&adapter),
            session_id.clone(),
        );
        let rejected = executor
            .apply(
                RunId::new(),
                RunPrimitive::StagedInput(StagedRunInput {
                    boundary: RunApplyBoundary::RunStart,
                    appends: vec![ConversationAppend {
                        runtime_source: None,
                        role: ConversationAppendRole::User,
                        content: CoreRenderable::Text {
                            text: "normal turn for missing session".to_string(),
                        },
                        identity: None,
                    }],
                    contributing_input_ids: vec![InputId::new()],
                    turn_metadata: Some(RuntimeTurnMetadata {
                        execution_kind: Some(RuntimeExecutionKind::ContentTurn),
                        ..Default::default()
                    }),
                }),
            )
            .await;

        assert!(matches!(
            rejected,
            Err(CoreExecutorError::TeardownRequired {
                reason: meerkat_core::lifecycle::core_executor::CoreExecutorTeardownReason::SessionUnavailable,
                ..
            })
        ));
        assert!(
            adapter.contains_session(&session_id).await,
            "missing normal-turn apply must retain prepared registration until exact executor handoff"
        );
    }

    #[tokio::test]
    async fn persistent_runtime_executor_runs_terminal_peer_response_context_and_run() {
        use meerkat_core::lifecycle::InputId;
        use meerkat_core::lifecycle::RunId;
        use meerkat_core::lifecycle::core_executor::CoreApplyTerminal;
        use meerkat_core::lifecycle::run_primitive::{
            ConversationAppend, ConversationAppendRole, PeerResponseTerminalApplyIntent,
            RuntimeExecutionKind, RuntimeTurnMetadata, StagedRunInput,
        };

        let temp = tempfile::tempdir().expect("tempdir");
        let (service, adapter) = build_test_service(&temp).await;
        let result = Box::pin(materialize_session(
            &service,
            &adapter,
            Session::new(),
            make_request(SessionBuildOptions::default()),
            {
                let service = Arc::clone(&service);
                let adapter = Arc::clone(&adapter);
                move |session_id| default_persistent_executor(service, adapter, session_id)
            },
        ))
        .await
        .expect("materialize session");

        let mut executor = PersistentRuntimeExecutor::new(
            Arc::clone(&service),
            Arc::clone(&adapter),
            result.session_id.clone(),
        );
        let output = executor
            .apply(
                RunId::new(),
                RunPrimitive::StagedInput(StagedRunInput {
                    boundary: meerkat_core::lifecycle::run_primitive::RunApplyBoundary::RunStart,
                    appends: vec![ConversationAppend {
                        runtime_source: None,
                        role: ConversationAppendRole::SystemNotice,
                        content: CoreRenderable::Text {
                            text: "Peer terminal response from analyst-rt\nRequest ID: req-456\nStatus: completed\ndone".to_string(),
                        },
                        identity: None,
                    }],
                    contributing_input_ids: vec![InputId::new()],
                    turn_metadata: Some(RuntimeTurnMetadata {
                        execution_kind: Some(RuntimeExecutionKind::ContentTurn),
                        peer_response_terminal_apply_intent: Some(
                            PeerResponseTerminalApplyIntent::AppendContentAndRun,
                        ),
                        ..Default::default()
                    }),
                }),
            )
            .await
            .expect("terminal peer response should run requester reaction turn");

        match output.terminal.as_ref() {
            Some(CoreApplyTerminal::RunResult(run_result)) => {
                assert_eq!(run_result.text, "ok");
                assert_eq!(run_result.session_id, result.session_id);
            }
            other => panic!("expected terminal peer response run result, got {other:?}"),
        }

        expect_unregister_completion(&adapter, &result.session_id).await;
    }

    #[tokio::test]
    async fn persistent_runtime_executor_rejects_malformed_terminal_peer_response_intent() {
        use meerkat_core::lifecycle::InputId;
        use meerkat_core::lifecycle::RunId;
        use meerkat_core::lifecycle::run_primitive::{
            ConversationAppend, ConversationAppendRole, PeerResponseTerminalApplyIntent,
            RunApplyBoundary, RuntimeExecutionKind, RuntimeTurnMetadata, StagedRunInput,
        };

        let temp = tempfile::tempdir().expect("tempdir");
        let (service, adapter) = build_test_service(&temp).await;
        let result = Box::pin(materialize_session(
            &service,
            &adapter,
            Session::new(),
            make_request(SessionBuildOptions::default()),
            {
                let service = Arc::clone(&service);
                let adapter = Arc::clone(&adapter);
                move |session_id| default_persistent_executor(service, adapter, session_id)
            },
        ))
        .await
        .expect("materialize session");

        let mut executor = PersistentRuntimeExecutor::new(
            Arc::clone(&service),
            Arc::clone(&adapter),
            result.session_id.clone(),
        );
        let error = executor
            .apply(
                RunId::new(),
                RunPrimitive::StagedInput(StagedRunInput {
                    boundary: RunApplyBoundary::Immediate,
                    appends: vec![ConversationAppend {
                        runtime_source: None,
                        role: ConversationAppendRole::SystemNotice,
                        content: CoreRenderable::Text {
                            text: "Peer terminal response from analyst-rt\nRequest ID: req-invalid\nStatus: completed\ninvalid".to_string(),
                        },
                        identity: None,
                    }],
                    contributing_input_ids: vec![InputId::new()],
                    turn_metadata: Some(RuntimeTurnMetadata {
                        execution_kind: Some(RuntimeExecutionKind::ContentTurn),
                        peer_response_terminal_apply_intent: Some(
                            PeerResponseTerminalApplyIntent::AppendContentAndRun,
                        ),
                        ..Default::default()
                    }),
                }),
            )
            .await
            .expect_err("malformed terminal peer-response intent must be rejected");

        match error {
            CoreExecutorError::ApplyFailed { cause } => assert!(
                cause.message().contains("requires RunStart boundary"),
                "unexpected rejection reason: {cause}"
            ),
            other => panic!("expected ApplyFailed, got {other:?}"),
        }

        expect_unregister_completion(&adapter, &result.session_id).await;
    }

    #[cfg(all(
        feature = "openai",
        feature = "openai-realtime",
        not(target_arch = "wasm32")
    ))]
    struct FakeOpenAiLiveSession {
        events: VecDeque<OpenAiLiveServerEvent>,
        close_gate: Option<Arc<Notify>>,
        sent_events: Arc<Mutex<Vec<OpenAiLiveClientEvent>>>,
    }

    #[cfg(all(
        feature = "openai",
        feature = "openai-realtime",
        not(target_arch = "wasm32")
    ))]
    #[async_trait]
    impl OpenAiLiveSession for FakeOpenAiLiveSession {
        async fn send_raw(&mut self, event: OpenAiLiveClientEvent) -> Result<(), LlmError> {
            self.sent_events.lock().await.push(event);
            Ok(())
        }

        async fn next_event(&mut self) -> Result<Option<OpenAiLiveServerEvent>, LlmError> {
            if let Some(event) = self.events.pop_front() {
                return Ok(Some(event));
            }
            if let Some(gate) = self.close_gate.take() {
                gate.notified().await;
            }
            Ok(None)
        }
    }

    #[cfg(all(
        feature = "openai",
        feature = "openai-realtime",
        not(target_arch = "wasm32")
    ))]
    struct FakeOpenAiLiveFactory {
        sessions: Mutex<VecDeque<Result<Box<dyn OpenAiLiveSession>, LlmError>>>,
    }

    #[cfg(all(
        feature = "openai",
        feature = "openai-realtime",
        not(target_arch = "wasm32")
    ))]
    #[async_trait]
    impl OpenAiLiveSessionFactory for FakeOpenAiLiveFactory {
        async fn open_session(
            &self,
            _open_config: &meerkat_client::realtime_session::RealtimeSessionOpenConfig,
        ) -> Result<Box<dyn OpenAiLiveSession>, LlmError> {
            self.sessions
                .lock()
                .await
                .pop_front()
                .expect("fake openai live factory should have a queued session")
        }

        async fn attach_to_call(
            &self,
            _target: &OpenAiLiveCallTarget,
        ) -> Result<Box<dyn OpenAiLiveSession>, LlmError> {
            self.sessions
                .lock()
                .await
                .pop_front()
                .expect("fake openai live factory should have a queued session")
        }
    }

    #[cfg(all(
        feature = "openai",
        feature = "openai-realtime",
        not(target_arch = "wasm32")
    ))]
    struct RuntimeBackedRealtimeAttachmentToolDispatchHost {
        service: Arc<PersistentSessionService<FactoryAgentBuilder>>,
    }

    #[cfg(all(
        feature = "openai",
        feature = "openai-realtime",
        not(target_arch = "wasm32")
    ))]
    struct RuntimeBackedRealtimeTestReconfigureHost {
        identity: meerkat_core::SessionLlmIdentity,
        capability_surface: SessionLlmCapabilitySurface,
    }

    #[cfg(all(
        feature = "openai",
        feature = "openai-realtime",
        not(target_arch = "wasm32")
    ))]
    #[async_trait]
    impl SessionLlmReconfigureHost for RuntimeBackedRealtimeTestReconfigureHost {
        async fn hydrate_session_llm_state(
            &self,
            _session_id: &SessionId,
        ) -> Result<HydratedSessionLlmState, RuntimeDriverError> {
            Ok(HydratedSessionLlmState {
                current_identity: self.identity.clone(),
                current_visibility_state: Default::default(),
                current_capability_surface: Some(self.capability_surface.clone()),
                capability_surface_status: SessionLlmCapabilitySurfaceStatus::Resolved,
                base_tool_names: Default::default(),
            })
        }

        async fn resolve_target_session_llm_identity(
            &self,
            _request: &SessionLlmReconfigureRequest,
            _current_identity: &meerkat_core::SessionLlmIdentity,
        ) -> Result<ResolvedSessionLlmReconfigure, RuntimeDriverError> {
            Ok(ResolvedSessionLlmReconfigure {
                target_identity: self.identity.clone(),
                target_capability_surface: self.capability_surface.clone(),
            })
        }

        async fn apply_live_session_llm_identity(
            &self,
            _session_id: &SessionId,
            _identity: &meerkat_core::SessionLlmIdentity,
            _capability_surface: Option<&meerkat_runtime::SessionLlmCapabilitySurface>,
        ) -> Result<(), RuntimeDriverError> {
            Ok(())
        }

        async fn apply_live_session_tool_visibility_state(
            &self,
            _session_id: &SessionId,
            _visibility_state: Option<meerkat_core::SessionToolVisibilityState>,
        ) -> Result<(), RuntimeDriverError> {
            Ok(())
        }

        async fn persist_live_session(
            &self,
            _session_id: &SessionId,
        ) -> Result<(), RuntimeDriverError> {
            Ok(())
        }

        async fn discard_live_session(
            &self,
            _session_id: &SessionId,
        ) -> Result<(), RuntimeDriverError> {
            Ok(())
        }
    }
    mod actor_exit_control {
        use super::*;
        use meerkat_core::SessionLlmIdentity;
        use meerkat_core::lifecycle::core_executor::*;
        use meerkat_core::service::TurnToolOverlay;
        use meerkat_session::ephemeral::{
            ObservedSessionTailKind, SessionTranscriptAuthoritySnapshot,
        };
        use meerkat_session::{SessionAgent, SessionSnapshot};
        use std::future::{Future, poll_fn};
        use std::task::Poll;
        use std::time::SystemTime;
        use tokio::sync::Semaphore;

        const DRAIN_TIMEOUT: Duration = Duration::from_secs(10);

        // Adapt the session crate's DrainProbeAgent to own the exact durable
        // Session. These gates control scheduling only; the production actor
        // task and runtime continue to own hosting and lifecycle authority.
        struct DrainHooks {
            entered_control: Notify,
            release_control: Semaphore,
            dropped: AtomicUsize,
            runs: AtomicUsize,
        }

        struct DrainBuilder(Arc<DrainHooks>);

        struct DrainAgent {
            session: Session,
            identity: SessionLlmIdentity,
            hooks: Arc<DrainHooks>,
            transient: meerkat_core::TransientTurnContextStateHandle,
        }

        impl Drop for DrainAgent {
            fn drop(&mut self) {
                self.hooks.dropped.fetch_add(1, Ordering::SeqCst);
            }
        }

        #[async_trait::async_trait]
        impl SessionAgentBuilder for DrainBuilder {
            type Agent = DrainAgent;

            fn session_comms_identity_root(&self) -> meerkat_core::SessionCommsIdentityRoot {
                meerkat_core::SessionCommsIdentityRoot::NotKept
            }

            async fn build_agent(
                &self,
                req: &CreateSessionRequest,
                _event_tx: mpsc::Sender<AgentEvent>,
            ) -> Result<DrainAgent, SessionError> {
                let session = req
                    .build
                    .as_ref()
                    .and_then(|build| build.resume_session.clone())
                    .ok_or_else(|| {
                        SessionError::Unsupported(
                            "drain fixture requires the materialization owner's Session".into(),
                        )
                    })?;
                Ok(DrainAgent {
                    session,
                    identity: SessionLlmIdentity {
                        model: req.model.clone(),
                        provider: meerkat_core::Provider::OpenAI,
                        self_hosted_server_id: None,
                        provider_params: None,
                        auth_binding: None,
                    },
                    hooks: Arc::clone(&self.0),
                    transient: meerkat_core::TransientTurnContextStateHandle::new(),
                })
            }
        }

        #[async_trait::async_trait]
        impl SessionAgent for DrainAgent {
            async fn run_with_events(
                &mut self,
                _prompt: meerkat_core::ContentInput,
                _event_tx: mpsc::Sender<AgentEvent>,
            ) -> Result<RunResult, meerkat_core::AgentError> {
                self.hooks.runs.fetch_add(1, Ordering::SeqCst);
                Err(meerkat_core::AgentError::ConfigError(
                    "the actor-exit fixture must not start a model turn".into(),
                ))
            }

            async fn abort_uncommitted_compaction_projections(
                &mut self,
            ) -> Result<(), meerkat_core::AgentError> {
                self.hooks.entered_control.notify_one();
                self.hooks
                    .release_control
                    .acquire()
                    .await
                    .expect("control gate remains open")
                    .forget();
                Ok(())
            }

            fn set_skill_references(&mut self, _refs: Option<Vec<meerkat_core::skills::SkillKey>>) {
            }
            fn set_turn_tool_overlay(
                &mut self,
                _overlay: Option<TurnToolOverlay>,
            ) -> Result<(), meerkat_core::AgentError> {
                Ok(())
            }
            fn hot_swap_llm_identity(
                &mut self,
                _client: Arc<dyn meerkat_core::AgentLlmClient>,
                identity: SessionLlmIdentity,
                _policy: meerkat_core::SessionLlmRequestPolicy,
            ) -> Result<(), meerkat_core::AgentError> {
                self.identity = identity;
                Ok(())
            }
            fn cancel(&mut self) {}
            fn session_id(&self) -> SessionId {
                self.session.id().clone()
            }
            fn snapshot(&self) -> SessionSnapshot {
                SessionSnapshot {
                    created_at: SystemTime::now(),
                    updated_at: SystemTime::now(),
                    message_count: self.session.messages().len(),
                    total_tokens: 0,
                    usage: Default::default(),
                    last_assistant_text: None,
                }
            }
            fn session_clone(&self) -> Result<Session, meerkat_core::AgentError> {
                Ok(self.session.clone())
            }
            fn session_transcript_authority(
                &self,
            ) -> Result<SessionTranscriptAuthoritySnapshot, meerkat_core::AgentError> {
                SessionTranscriptAuthoritySnapshot::from_session(&self.session)
            }
            fn observed_session_tail(&self) -> ObservedSessionTailKind {
                meerkat_core::pending_continuation::observe_session_tail(self.session.messages())
            }
            fn durable_llm_identity(&self) -> Option<SessionLlmIdentity> {
                Some(self.identity.clone())
            }
            fn transient_turn_context_state(
                &self,
            ) -> meerkat_core::TransientTurnContextStateHandle {
                self.transient.clone()
            }
            fn sync_session_from_durable_snapshot(
                &mut self,
                session: Session,
            ) -> Result<(), meerkat_core::AgentError> {
                self.session = session;
                Ok(())
            }
        }

        struct CleanupProbe {
            inner: Arc<dyn CoreExecutorPostStopCleanupHandle>,
            observed: mpsc::UnboundedSender<bool>,
            inspect_drain: Semaphore,
            finish: Semaphore,
            claimed: AtomicBool,
        }

        impl CleanupProbe {
            async fn observe<F>(&self, future: F) -> Result<(), CoreExecutorError>
            where
                F: Future<Output = Result<(), CoreExecutorError>> + Send,
            {
                if self.claimed.swap(true, Ordering::SeqCst) {
                    return future.await;
                }
                tokio::pin!(future);
                // Deliberately poll the REAL cleanup, reporting whether it
                // returned. The probe's own gate is never an exit oracle.
                // Only this intentional poll bypasses cooperative-budget yield;
                // the cleanup future and task remain normally scheduled.
                let mut result = match poll_fn(|cx| {
                    Poll::Ready(
                        std::pin::pin!(tokio::task::unconstrained(future.as_mut())).poll(cx),
                    )
                })
                .await
                {
                    Poll::Ready(result) => Some(result),
                    Poll::Pending => None,
                };
                let _ = self.observed.send(result.is_some());
                self.inspect_drain
                    .acquire()
                    .await
                    .expect("inspection gate remains open")
                    .forget();
                if result.is_none() {
                    result = match poll_fn(|cx| {
                        Poll::Ready(
                            std::pin::pin!(tokio::task::unconstrained(future.as_mut())).poll(cx),
                        )
                    })
                    .await
                    {
                        Poll::Ready(result) => Some(result),
                        Poll::Pending => None,
                    };
                }
                let _ = self.observed.send(result.is_some());
                self.finish
                    .acquire()
                    .await
                    .expect("cleanup gate remains open")
                    .forget();
                match result {
                    Some(result) => result,
                    None => future.await,
                }
            }
        }

        #[async_trait::async_trait]
        impl CoreExecutorPostStopCleanupHandle for CleanupProbe {
            fn durability_reload_cleanup_capability(
                &self,
            ) -> CoreDurabilityReloadCleanupCapability {
                self.inner.durability_reload_cleanup_capability()
            }
            async fn prepare_durability_reload_cleanup(&self) -> Result<(), CoreExecutorError> {
                self.inner.prepare_durability_reload_cleanup().await
            }
            async fn cleanup_after_durability_reload_required(
                &self,
            ) -> Result<(), CoreExecutorError> {
                self.inner.cleanup_after_durability_reload_required().await
            }
            async fn cleanup_after_runtime_stop_terminalized(
                &self,
            ) -> Result<(), CoreExecutorError> {
                self.observe(self.inner.cleanup_after_runtime_stop_terminalized())
                    .await
            }
            async fn cleanup_after_runtime_stop_terminalized_under_turn_finalization_boundary(
                &self,
            ) -> Result<(), CoreExecutorError> {
                self.observe(
                    self.inner
                        .cleanup_after_runtime_stop_terminalized_under_turn_finalization_boundary(),
                )
                .await
            }
        }

        // Forward the existing executor contract unchanged except for observing
        // its real cloneable cleanup callback. No fixture decides terminality.
        struct ObservedExecutor {
            inner: Box<dyn CoreExecutor>,
            cleanup: Arc<CleanupProbe>,
        }

        #[async_trait::async_trait]
        impl CoreExecutor for ObservedExecutor {
            fn supports_work_authorization(&self) -> bool {
                self.inner.supports_work_authorization()
            }
            fn boundary_handle(&self) -> Option<Arc<dyn CoreExecutorBoundaryHandle>> {
                self.inner.boundary_handle()
            }
            fn interrupt_handle(&self) -> Option<Arc<dyn CoreExecutorInterruptHandle>> {
                self.inner.interrupt_handle()
            }
            fn publication_handle(&self) -> Option<Arc<dyn CoreExecutorPublicationHandle>> {
                self.inner.publication_handle()
            }
            fn machine_managed_post_stop_unregister(&self) -> bool {
                self.inner.machine_managed_post_stop_unregister()
            }
            fn post_stop_cleanup_handle(
                &self,
            ) -> Option<Arc<dyn CoreExecutorPostStopCleanupHandle>> {
                Some(self.cleanup.clone())
            }
            fn turn_finalization_boundary_handle(
                &self,
            ) -> Option<Arc<dyn CoreExecutorTurnFinalizationBoundaryHandle>> {
                self.inner.turn_finalization_boundary_handle()
            }
            fn pre_dequeue_handle(&self) -> Option<Arc<dyn CoreExecutorPreDequeueHandle>> {
                self.inner.pre_dequeue_handle()
            }
            fn transcript_notice_handle(
                &self,
            ) -> Option<Arc<dyn CoreExecutorTranscriptNoticeHandle>> {
                self.inner.transcript_notice_handle()
            }
            fn state_first_dispatch(
                &mut self,
                run_id: &meerkat_core::lifecycle::RunId,
                first_dispatch: meerkat_core::lifecycle::RunFirstDispatch,
            ) {
                self.inner.state_first_dispatch(run_id, first_dispatch);
            }
            async fn apply(
                &mut self,
                run_id: meerkat_core::lifecycle::RunId,
                primitive: RunPrimitive,
            ) -> Result<CoreApplyOutput, CoreExecutorError> {
                self.inner.apply(run_id, primitive).await
            }
            async fn checkpoint_committed_session_snapshot(
                &mut self,
                snapshot: Arc<Vec<u8>>,
            ) -> Result<(), CoreExecutorError> {
                self.inner
                    .checkpoint_committed_session_snapshot(snapshot)
                    .await
            }
            async fn acknowledge_committed_session_boundary(
                &mut self,
                authority: &CommittedSessionBoundaryAuthority,
            ) -> Result<(), CoreExecutorError> {
                self.inner
                    .acknowledge_committed_session_boundary(authority)
                    .await
            }
            async fn reconcile_committed_compaction_projections(
                &mut self,
                intents: &[meerkat_core::CompactionProjectionIntent],
            ) -> Result<(), CoreExecutorError> {
                self.inner
                    .reconcile_committed_compaction_projections(intents)
                    .await
            }
            async fn acknowledge_compaction_finalization(
                &mut self,
                authority: &CommittedSessionBoundaryAuthority,
            ) -> Result<(), CoreExecutorError> {
                self.inner
                    .acknowledge_compaction_finalization(authority)
                    .await
            }
            async fn abort_uncommitted_compaction_projections(
                &mut self,
            ) -> Result<(), CoreExecutorError> {
                self.inner.abort_uncommitted_compaction_projections().await
            }
            async fn abort_rejected_run_projections(&mut self) -> Result<(), CoreExecutorError> {
                self.inner.abort_rejected_run_projections().await
            }
            async fn publish_interaction_terminals(
                &mut self,
                events: &[AgentEvent],
            ) -> Result<Vec<CoreInteractionTerminalPublicationReceipt>, CoreExecutorError>
            {
                self.inner.publish_interaction_terminals(events).await
            }
            async fn publish_boundary_appends_discarded(
                &mut self,
                discarded: &meerkat_core::event::BoundaryAppendsDiscarded,
            ) -> Result<(), CoreExecutorError> {
                self.inner
                    .publish_boundary_appends_discarded(discarded)
                    .await
            }
            async fn cancel_after_boundary(
                &mut self,
                reason: String,
            ) -> Result<(), CoreExecutorError> {
                self.inner.cancel_after_boundary(reason).await
            }
            async fn stop_runtime_executor(
                &mut self,
                reason: String,
            ) -> Result<(), CoreExecutorError> {
                self.inner.stop_runtime_executor(reason).await
            }
            async fn cleanup_after_runtime_stop_terminalized(
                &mut self,
            ) -> Result<(), CoreExecutorError> {
                self.inner.cleanup_after_runtime_stop_terminalized().await
            }
        }

        struct ReleaseGatesOnDrop {
            actor: Arc<DrainHooks>,
            cleanup: Option<Arc<CleanupProbe>>,
        }

        impl Drop for ReleaseGatesOnDrop {
            fn drop(&mut self) {
                self.actor.release_control.add_permits(2);
                if let Some(cleanup) = self.cleanup.as_ref() {
                    cleanup.inspect_drain.add_permits(1);
                    cleanup.finish.add_permits(1);
                }
            }
        }

        #[tokio::test]
        async fn external_unregister_waits_for_actor_exit_after_command_receiver_closes() {
            let temp = tempfile::tempdir().expect("tempdir");
            let paths = meerkat_core::session_hosting::HostingPaths {
                hosting_lock_dir: temp.path().join("hosting"),
                cold_delivery_lock: temp.path().join("cold-delivery.lock"),
                database: None,
            };
            let database = temp.path().join("runtime.sqlite3");
            let runtime_store: Arc<dyn meerkat_runtime::RuntimeStore> = Arc::new(
                meerkat_runtime::SqliteRuntimeStore::new(&database)
                    .expect("open runtime store")
                    .with_hosting_paths(paths.clone()),
            );
            assert!(runtime_store.hosting_capability().is_cross_process());
            let store = Arc::new(JsonlStore::new(temp.path().join("sessions")));
            store.init().await.expect("initialize session projection");
            let blobs: Arc<dyn meerkat_core::BlobStore> = Arc::new(MemoryBlobStore::new());
            let adapter = Arc::new(
                MeerkatMachine::persistent(runtime_store.clone(), blobs.clone())
                    .expect("runtime owner"),
            );
            let hooks = Arc::new(DrainHooks {
                entered_control: Notify::new(),
                release_control: Semaphore::new(0),
                dropped: AtomicUsize::new(0),
                runs: AtomicUsize::new(0),
            });
            let service = Arc::new(
                PersistentSessionService::new(
                    DrainBuilder(hooks.clone()),
                    1,
                    store.clone(),
                    runtime_store,
                    blobs.clone(),
                )
                .with_canonical_runtime_adapter(adapter.clone()),
            );
            let retained_message =
                meerkat_core::types::Message::System(meerkat_core::types::SystemMessage::new(
                    "Retain this exact no-turn transcript across actor exit.",
                ));
            let mut session = Session::new();
            session.push(retained_message.clone());
            let session_id = session.id().clone();
            let (observed_tx, mut observed_rx) = mpsc::unbounded_channel();
            let cleanup = Arc::new(CleanupProbe {
                inner: persistent_runtime_post_stop_cleanup_handle(
                    service.clone(),
                    session_id.clone(),
                ),
                observed: observed_tx,
                inspect_drain: Semaphore::new(0),
                finish: Semaphore::new(0),
                claimed: AtomicBool::new(false),
            });
            let _release_on_failure = ReleaseGatesOnDrop {
                actor: hooks.clone(),
                cleanup: Some(cleanup.clone()),
            };
            materialize_session(
                &service,
                &adapter,
                session,
                make_request(SessionBuildOptions::default()),
                {
                    let service = service.clone();
                    let adapter = adapter.clone();
                    let cleanup = cleanup.clone();
                    move |id| {
                        Box::new(ObservedExecutor {
                            inner: default_persistent_executor(service, adapter, id),
                            cleanup,
                        }) as Box<dyn CoreExecutor>
                    }
                },
            )
            .await
            .expect("materialize durable no-turn actor");
            let durable_before = service
                .load_authoritative_session(&session_id)
                .await
                .expect("read initial durable session")
                .expect("durable session exists");

            let first = service.abort_uncommitted_compaction_projections(&session_id);
            tokio::pin!(first);
            assert!(futures::poll!(tokio::task::unconstrained(first.as_mut())).is_pending());
            tokio::time::timeout(DRAIN_TIMEOUT, hooks.entered_control.notified())
                .await
                .expect("actor entered abort 1");
            // One poll sends the second command through the public service
            // before awaiting its reply. The actor is still held in abort 1.
            let second = service.abort_uncommitted_compaction_projections(&session_id);
            tokio::pin!(second);
            assert!(futures::poll!(tokio::task::unconstrained(second.as_mut())).is_pending());
            let unregister = tokio::spawn({
                let adapter = adapter.clone();
                let id = session_id.clone();
                async move {
                    adapter
                        .unregister_current_session_registration_until_terminal(&id)
                        .await
                }
            });
            let returned_before_drain = tokio::time::timeout(DRAIN_TIMEOUT, observed_rx.recv())
                .await
                .expect("real external cleanup was polled")
                .expect("first cleanup observation");
            let removed_before_release = service
                .live_session_actor_witness(&session_id)
                .await
                .is_none();
            hooks.release_control.add_permits(1);
            tokio::time::timeout(DRAIN_TIMEOUT, first.as_mut())
                .await
                .expect("abort 1 reply")
                .expect("abort 1 succeeds");
            tokio::time::timeout(DRAIN_TIMEOUT, hooks.entered_control.notified())
                .await
                .expect("queued abort 2 entered the shutdown drain");
            // Shutdown has removed the actor and the drain closes its receiver
            // before awaiting abort 2. Force a new poll here: merely not having
            // scheduled a cleanup task cannot make this negative check pass.
            cleanup.inspect_drain.add_permits(1);
            let returned_while_draining = tokio::time::timeout(DRAIN_TIMEOUT, observed_rx.recv())
                .await
                .expect("cleanup polled during abort 2")
                .expect("second cleanup observation");
            let dropped_while_draining = hooks.dropped.load(Ordering::SeqCst);
            let fresh_store: Arc<dyn meerkat_runtime::RuntimeStore> = Arc::new(
                meerkat_runtime::SqliteRuntimeStore::new(&database)
                    .expect("reopen runtime store")
                    .with_hosting_paths(paths),
            );
            let fresh_adapter = Arc::new(
                MeerkatMachine::persistent(fresh_store.clone(), blobs.clone())
                    .expect("fresh runtime owner"),
            );
            let fresh_service = Arc::new(
                PersistentSessionService::new(
                    DrainBuilder(hooks.clone()),
                    1,
                    store,
                    fresh_store,
                    blobs,
                )
                .with_canonical_runtime_adapter(fresh_adapter.clone()),
            );
            let early_admission = fresh_adapter
                .ensure_session_with_executor(
                    session_id.clone(),
                    default_persistent_executor(
                        fresh_service.clone(),
                        fresh_adapter.clone(),
                        session_id.clone(),
                    ),
                )
                .await;

            // Release all gates and join before assertions about the old
            // implementation. Even an expected RED must not strand its actor.
            hooks.release_control.add_permits(1);
            cleanup.finish.add_permits(1);
            tokio::time::timeout(DRAIN_TIMEOUT, second.as_mut())
                .await
                .expect("abort 2 reply")
                .expect("abort 2 succeeds");
            let unregistered = tokio::time::timeout(DRAIN_TIMEOUT, unregister)
                .await
                .expect("external unregister completes")
                .expect("unregister task joins")
                .expect("unregister succeeds");
            let durable_after = fresh_service
                .load_authoritative_session(&session_id)
                .await
                .expect("read retained session after exit")
                .expect("session remains durable");
            let reconstructed = materialize_session(
                &fresh_service,
                &fresh_adapter,
                durable_after.clone(),
                make_request(SessionBuildOptions::default()),
                {
                    let service = fresh_service.clone();
                    let adapter = fresh_adapter.clone();
                    move |id| default_persistent_executor(service, adapter, id)
                },
            )
            .await;
            let fresh_actor_is_live = fresh_service
                .live_session_actor_witness(&session_id)
                .await
                .is_some_and(|actor| actor.session_id() == &session_id && actor.is_live());
            fresh_adapter
                .unregister_current_session_registration_until_terminal(&session_id)
                .await
                .expect("cleanup reconstructed actor");

            assert!(
                removed_before_release,
                "external cleanup must reach actual actor discard before the first control is released"
            );
            assert!(
                !returned_before_drain,
                "cleanup returned while the original actor was still inside abort 1"
            );
            assert!(
                !returned_while_draining,
                "a closed command receiver is not actor exit: abort 2 still owns the actor and its hosting claim"
            );
            assert_eq!(dropped_while_draining, 0, "the held actor has not exited");
            assert!(
                matches!(&early_admission, Err(RuntimeDriverError::ServedElsewhere { session_id: refused }) if refused == &session_id),
                "fresh hosting must refuse while the exact predecessor actor remains alive: {:?}",
                early_admission.as_ref().err(),
            );
            assert!(unregistered);
            assert_eq!(
                reconstructed
                    .expect("fresh reconstruction succeeds after exact cleanup")
                    .session_id,
                session_id
            );
            assert!(
                fresh_actor_is_live,
                "fresh reconstruction publishes a live same-session actor"
            );
            assert_eq!(
                hooks.runs.load(Ordering::SeqCst),
                0,
                "neither no-turn materialization starts a model turn"
            );
            assert_eq!(
                durable_before.messages(),
                std::slice::from_ref(&retained_message),
                "the durable baseline contains the exact nonempty seeded transcript"
            );
            assert_eq!(
                serde_json::to_value(durable_before.messages()).expect("original messages"),
                serde_json::to_value(durable_after.messages()).expect("retained messages")
            );
        }

        #[tokio::test]
        async fn cancelled_actor_slot_cleanup_retry_waits_for_exit_and_preserves_replacement() {
            let temp = tempfile::tempdir().expect("tempdir");
            let paths = meerkat_core::session_hosting::HostingPaths {
                hosting_lock_dir: temp.path().join("hosting"),
                cold_delivery_lock: temp.path().join("cold-delivery.lock"),
                database: None,
            };
            let runtime_store: Arc<dyn meerkat_runtime::RuntimeStore> = Arc::new(
                meerkat_runtime::SqliteRuntimeStore::new(temp.path().join("runtime.sqlite3"))
                    .expect("open runtime store")
                    .with_hosting_paths(paths),
            );
            assert!(runtime_store.hosting_capability().is_cross_process());
            let store = Arc::new(JsonlStore::new(temp.path().join("sessions")));
            store.init().await.expect("initialize session projection");
            let blobs: Arc<dyn meerkat_core::BlobStore> = Arc::new(MemoryBlobStore::new());
            let adapter = Arc::new(
                MeerkatMachine::persistent(runtime_store.clone(), blobs.clone())
                    .expect("runtime owner"),
            );
            let hooks = Arc::new(DrainHooks {
                entered_control: Notify::new(),
                release_control: Semaphore::new(0),
                dropped: AtomicUsize::new(0),
                runs: AtomicUsize::new(0),
            });
            let service = Arc::new(
                PersistentSessionService::new(
                    DrainBuilder(hooks.clone()),
                    1,
                    store,
                    runtime_store,
                    blobs,
                )
                .with_canonical_runtime_adapter(adapter.clone()),
            );
            let _release_on_failure = ReleaseGatesOnDrop {
                actor: hooks.clone(),
                cleanup: None,
            };
            let mut session = Session::new();
            session.push(meerkat_core::types::Message::System(
                meerkat_core::types::SystemMessage::new("Retain the actor-slot retry transcript."),
            ));
            let session_id = session.id().clone();
            let (slot_tx, slot_rx) = tokio::sync::oneshot::channel();
            let reserved_admission = service
                .reserve_create_session_admission()
                .await
                .expect("reserve actor A admission");
            materialize_session_with_reserved_admission_and_actor_slot(
                &service,
                &adapter,
                session,
                make_request(SessionBuildOptions::default()),
                reserved_admission,
                {
                    let service = service.clone();
                    let adapter = adapter.clone();
                    move |id, _attachment, actor_slot| {
                        // Retain the actual slot from materialization. The
                        // service alone publishes its actor witness.
                        assert!(slot_tx.send(actor_slot).is_ok());
                        default_persistent_executor(service, adapter, id)
                    }
                },
            )
            .await
            .expect("materialize durable no-turn actor A");
            let actor_slot = slot_rx.await.expect("retain the service actor slot");
            let actor_a = actor_slot.witness().expect("service published actor A");
            assert_eq!(
                service.live_session_actor_witness(&session_id).await,
                Some(actor_a.clone())
            );
            let cleanup = persistent_runtime_post_stop_cleanup_handle_for_actor_slot(
                service.clone(),
                session_id.clone(),
                actor_slot,
            );
            let durable_before = service
                .load_authoritative_session(&session_id)
                .await
                .expect("read actor A durable session")
                .expect("durable session exists");

            let first = service.abort_uncommitted_compaction_projections(&session_id);
            tokio::pin!(first);
            assert!(futures::poll!(tokio::task::unconstrained(first.as_mut())).is_pending());
            tokio::time::timeout(DRAIN_TIMEOUT, hooks.entered_control.notified())
                .await
                .expect("actor entered abort 1");
            let second = service.abort_uncommitted_compaction_projections(&session_id);
            tokio::pin!(second);
            assert!(futures::poll!(tokio::task::unconstrained(second.as_mut())).is_pending());

            let mut cancelled = Box::pin(cleanup.cleanup_after_runtime_stop_terminalized());
            assert!(futures::poll!(tokio::task::unconstrained(cancelled.as_mut())).is_pending());
            let removed_before_cancel = service
                .live_session_actor_witness(&session_id)
                .await
                .is_none();
            let dropped_before_cancel = hooks.dropped.load(Ordering::SeqCst);
            // Drop the owned future, not just a Pin<&mut _>. The actor has
            // been removed, but its retained task join must survive this drop.
            drop(cancelled);

            let mut retry = Box::pin(cleanup.cleanup_after_runtime_stop_terminalized());
            let mut retry_result = match futures::poll!(tokio::task::unconstrained(retry.as_mut()))
            {
                Poll::Ready(result) => Some(result),
                Poll::Pending => None,
            };
            let returned_before_drain = retry_result.is_some();
            hooks.release_control.add_permits(1);
            tokio::time::timeout(DRAIN_TIMEOUT, first.as_mut())
                .await
                .expect("abort 1 reply")
                .expect("abort 1 succeeds");
            tokio::time::timeout(DRAIN_TIMEOUT, hooks.entered_control.notified())
                .await
                .expect("queued abort 2 entered the shutdown drain");
            if retry_result.is_none() {
                retry_result = match futures::poll!(tokio::task::unconstrained(retry.as_mut())) {
                    Poll::Ready(result) => Some(result),
                    Poll::Pending => None,
                };
            }
            let returned_while_draining = retry_result.is_some();
            let dropped_while_draining = hooks.dropped.load(Ordering::SeqCst);

            // Release both commands and consume the real join before making
            // RED assertions or admitting a same-ID replacement.
            hooks.release_control.add_permits(1);
            tokio::time::timeout(DRAIN_TIMEOUT, second.as_mut())
                .await
                .expect("abort 2 reply")
                .expect("abort 2 succeeds");
            let retry_result = match retry_result {
                Some(result) => result,
                None => tokio::time::timeout(DRAIN_TIMEOUT, retry.as_mut())
                    .await
                    .expect("retry completes after actor A exits"),
            };
            drop(retry);
            tokio::time::timeout(DRAIN_TIMEOUT, service.await_removed_actor_exit(&session_id))
                .await
                .expect("collect actor A even when the retry incorrectly returned early");
            let dropped_after_exit = hooks.dropped.load(Ordering::SeqCst);
            let durable_after = service
                .load_authoritative_session(&session_id)
                .await
                .expect("read retained session after actor A exit")
                .expect("session remains durable");
            // The cleanup above was invoked directly, so actor A's runtime
            // registration is still current. Retire it so actor B is a fresh
            // same-ID materialization, not a resume of A's registration.
            assert!(
                adapter
                    .unregister_current_session_registration_until_terminal(&session_id)
                    .await
                    .expect("retire actor A's runtime registration")
            );
            materialize_session(
                &service,
                &adapter,
                durable_after.clone(),
                make_request(SessionBuildOptions::default()),
                {
                    let service = service.clone();
                    let adapter = adapter.clone();
                    move |id| default_persistent_executor(service, adapter, id)
                },
            )
            .await
            .expect("materialize same-ID actor B after actor A exited");
            let actor_b = service
                .live_session_actor_witness(&session_id)
                .await
                .expect("service published actor B");
            let stale_result = tokio::time::timeout(
                DRAIN_TIMEOUT,
                cleanup.cleanup_after_runtime_stop_terminalized(),
            )
            .await
            .expect("stale actor A cleanup must not wait for live actor B");
            let actor_after_stale_cleanup = service.live_session_actor_witness(&session_id).await;
            let actor_b_is_live = actor_b.is_live();
            adapter
                .unregister_current_session_registration_until_terminal(&session_id)
                .await
                .expect("clean actor B runtime registration");

            retry_result.expect("actor A cleanup retry succeeds");
            stale_result.expect("stale actor A cleanup is an idempotent no-op");
            assert!(removed_before_cancel, "cancel after actual actor A removal");
            assert_eq!(dropped_before_cancel, 0, "actor A still owns its task");
            assert!(
                !returned_before_drain,
                "an absent exact actor slot does not mean its retained task has exited"
            );
            assert!(
                !returned_while_draining,
                "retry must still wait while actor A drains its queued second command"
            );
            assert_eq!(dropped_while_draining, 0);
            assert_eq!(dropped_after_exit, 1);
            assert_ne!(actor_a, actor_b);
            assert_eq!(actor_b.session_id(), &session_id);
            assert_eq!(actor_after_stale_cleanup, Some(actor_b));
            assert!(actor_b_is_live, "stale actor A cleanup leaves actor B live");
            assert_eq!(hooks.runs.load(Ordering::SeqCst), 0);
            assert_eq!(
                serde_json::to_value(durable_before.messages()).expect("original messages"),
                serde_json::to_value(durable_after.messages()).expect("retained messages")
            );
        }
    }
}

#[cfg(all(test, feature = "mcp", not(target_arch = "wasm32")))]
#[allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]
mod default_mcp_auth_tests {
    use super::*;
    use meerkat_core::Config;

    struct HostResolver;

    #[async_trait::async_trait]
    impl meerkat_mcp::McpAuthResolver for HostResolver {
        async fn stored_bearer_token(
            &self,
            _target: &meerkat_providers::mcp_oauth::McpServerIdentity,
        ) -> Result<Option<String>, meerkat_providers::mcp_oauth::McpOAuthError> {
            Ok(Some("host-token".to_owned()))
        }

        async fn interactive_login(
            &self,
            target: &meerkat_providers::mcp_oauth::McpServerIdentity,
            _www_authenticate: Option<&str>,
        ) -> Result<String, meerkat_providers::mcp_oauth::McpOAuthError> {
            Err(
                meerkat_providers::mcp_oauth::McpOAuthError::HumanAuthorizationRequired {
                    server_name: target.server_name().to_owned(),
                },
            )
        }

        fn credential_realm(&self) -> Option<meerkat_core::RealmId> {
            meerkat_core::RealmId::parse("host-realm").ok()
        }

        async fn stdio_service_secrets(
            &self,
            _server: &meerkat_core::McpServerConfig,
        ) -> Result<
            meerkat_core::auth::McpServiceSecretValues,
            meerkat_core::auth::McpServiceSecretRefusal,
        > {
            Err(meerkat_core::auth::McpServiceSecretRefusal::NotStored {
                env: "HOST_ONLY".to_owned(),
            })
        }
    }

    fn secret_server() -> meerkat_core::McpServerConfig {
        let mut server = meerkat_core::McpServerConfig::stdio(
            "search",
            "search-server",
            Vec::new(),
            std::collections::HashMap::new(),
        );
        if let meerkat_core::mcp_config::McpTransportConfig::Stdio(stdio) = &mut server.transport {
            stdio.secret_env.insert("SEARCH_API_KEY".to_owned());
        }
        server
    }

    fn http_identity() -> meerkat_providers::mcp_oauth::McpServerIdentity {
        meerkat_providers::mcp_oauth::McpServerIdentity::from_config(
            &meerkat_core::McpServerConfig::streamable_http(
                "remote",
                "https://mcp.example.com/mcp",
                std::collections::HashMap::new(),
            ),
        )
        .expect("identity")
    }

    fn persistence() -> meerkat_providers::auth_store::ProviderAuthPersistence {
        meerkat_providers::auth_store::ProviderAuthPersistence::new(
            Arc::new(meerkat_providers::auth_store::EphemeralTokenStore::new()),
            Arc::new(meerkat_providers::auth_store::InMemoryCoordinator::new()),
        )
    }

    #[test]
    fn runtime_backed_builds_install_the_default_mcp_auth_resolver() {
        let temp = tempfile::tempdir().unwrap();
        let runtime = Arc::new(MeerkatMachine::ephemeral());
        let factory = crate::AgentFactory::new(temp.path().join("sessions"))
            .with_provider_auth_persistence(persistence());
        let builder = install_default_mcp_auth_resolver(
            FactoryAgentBuilder::new(factory, Config::default()),
            &runtime,
            None,
        );
        assert!(
            builder.factory().has_mcp_auth_resolver(),
            "a runtime-backed host with provider-auth persistence gets interactive MCP auth"
        );
    }

    #[tokio::test]
    async fn a_host_supplied_mcp_auth_resolver_wins() {
        let temp = tempfile::tempdir().unwrap();
        let runtime = Arc::new(MeerkatMachine::ephemeral());
        let host: Arc<dyn meerkat_mcp::McpAuthResolver> = Arc::new(HostResolver);
        let factory = crate::AgentFactory::new(temp.path().join("sessions"))
            .with_provider_auth_persistence(persistence())
            .mcp_auth_resolver(Arc::clone(&host));
        let builder = install_default_mcp_auth_resolver(
            FactoryAgentBuilder::new(factory, Config::default()),
            &runtime,
            None,
        );
        let installed = builder
            .factory()
            .mcp_auth_resolver_for_test()
            .expect("resolver kept");
        // Realm service-secret custody is added over the host's resolver,
        // which keeps every answer of its own.
        assert_eq!(
            installed
                .stored_bearer_token(&http_identity())
                .await
                .expect("host credential"),
            Some("host-token".to_owned())
        );
        assert_eq!(installed.credential_realm(), host.credential_realm());
        assert_eq!(
            installed.stdio_service_secrets(&secret_server()).await,
            Err(meerkat_core::auth::McpServiceSecretRefusal::NotStored {
                env: "HOST_ONLY".to_owned()
            }),
            "the host's own service-secret answer stands"
        );
    }

    #[tokio::test]
    async fn the_default_resolver_serves_realm_service_secret_custody() {
        let temp = tempfile::tempdir().unwrap();
        let runtime = Arc::new(MeerkatMachine::ephemeral());
        let factory = crate::AgentFactory::new(temp.path().join("sessions"))
            .with_provider_auth_persistence(persistence());
        let builder = install_default_mcp_auth_resolver(
            FactoryAgentBuilder::new(factory, Config::default()),
            &runtime,
            None,
        );
        let installed = builder
            .factory()
            .mcp_auth_resolver_for_test()
            .expect("default resolver");
        // The default credential source has custody: without a realm
        // document defining the server it refuses as ownerless, never as
        // a source without custody, and never from the host environment.
        assert_eq!(
            installed.stdio_service_secrets(&secret_server()).await,
            Err(meerkat_core::auth::McpServiceSecretRefusal::NoOwner)
        );
    }

    #[test]
    fn no_provider_auth_persistence_means_no_default_resolver() {
        let temp = tempfile::tempdir().unwrap();
        let runtime = Arc::new(MeerkatMachine::ephemeral());
        let factory = crate::AgentFactory::new(temp.path().join("sessions"))
            .without_provider_auth_persistence();
        let builder = install_default_mcp_auth_resolver(
            FactoryAgentBuilder::new(factory, Config::default()),
            &runtime,
            None,
        );
        assert!(!builder.factory().has_mcp_auth_resolver());
    }

    /// The `team` realm's storage under `root`, as its owner's writes
    /// resolve it.
    #[cfg(feature = "local-authorization")]
    fn realm_storage(root: &std::path::Path) -> meerkat_core::storage_layout::ResolvedStorage {
        meerkat_core::storage_layout::ResolvedStorage {
            layout: meerkat_core::storage_layout::StorageLayout::with_injected_roots(
                root.to_path_buf(),
                None,
                None,
                root.to_path_buf(),
            ),
            locator: meerkat_core::RealmLocator {
                state_root: root.to_path_buf(),
                realm: meerkat_core::RealmId::parse("team").expect("realm id"),
            },
            root_choice: meerkat_core::RealmRootChoice::Explicit,
        }
    }

    /// A snapshot builder (no head config store, no realm inheritance) names
    /// no server's defining realm from its own configuration. The realm
    /// variant serves the value the realm's owner stored for the definition
    /// the realm's own document lists, and nothing for any other definition.
    #[cfg(feature = "local-authorization")]
    #[tokio::test]
    async fn a_snapshot_builder_serves_the_service_secret_its_realm_stored() {
        const VALUE: &str = "sk-stored-for-the-reviewed-definition";
        let temp = tempfile::tempdir().unwrap();
        let storage = realm_storage(&temp.path().join("state"));
        let document = crate::governed_realm::stock::issuance::realm_config_source(&storage)
            .expect("projection")
            .config_doc_path(&storage.locator.realm);
        let config = meerkat_core::ConfigRuntime::new(
            Arc::new(meerkat_core::FileConfigStore::new(
                document.clone(),
                meerkat_models::canonical(),
            )),
            document.with_file_name("config_state.json"),
        );
        let server = secret_server();
        meerkat_core::McpRealmPersistTarget::new(&config)
            .add(server.clone(), None)
            .await
            .expect("installed in the realm's own document");
        let persistence = persistence();
        crate::set_mcp_service_secret(&storage, &persistence, &server, "SEARCH_API_KEY", VALUE)
            .await
            .expect("stored for the current installation");

        let runtime = Arc::new(MeerkatMachine::ephemeral());
        let snapshot = || {
            FactoryAgentBuilder::new(
                crate::AgentFactory::new(temp.path().join("sessions"))
                    .with_provider_auth_persistence(persistence.clone()),
                Config::default(),
            )
        };
        let builder = install_default_mcp_auth_resolver_for_realm(snapshot(), &runtime, &storage);
        let installed = builder
            .factory()
            .mcp_auth_resolver_for_test()
            .expect("default resolver");
        assert_eq!(
            installed
                .stdio_service_secrets(&server)
                .await
                .expect("the stored value")
                .into_env()
                .collect::<Vec<_>>(),
            vec![("SEARCH_API_KEY".to_owned(), VALUE.to_owned())]
        );

        // A definition the realm's own document does not list has no owner,
        // and a changed one under the listed name is not the current one.
        let mut unlisted = secret_server();
        unlisted.name = "unlisted".to_owned();
        assert_eq!(
            installed.stdio_service_secrets(&unlisted).await,
            Err(meerkat_core::auth::McpServiceSecretRefusal::NoOwner)
        );
        let mut changed = secret_server();
        if let meerkat_core::mcp_config::McpTransportConfig::Stdio(stdio) = &mut changed.transport {
            stdio.args.push("--changed".to_owned());
        }
        assert_eq!(
            installed.stdio_service_secrets(&changed).await,
            Err(meerkat_core::auth::McpServiceSecretRefusal::DefinitionChanged)
        );

        // Control: the same snapshot builder's own custody finds no owner
        // for the stored definition.
        let effective = install_default_mcp_auth_resolver(
            snapshot(),
            &runtime,
            Some(storage.locator.realm.clone()),
        );
        assert_eq!(
            effective
                .factory()
                .mcp_auth_resolver_for_test()
                .expect("default resolver")
                .stdio_service_secrets(&server)
                .await,
            Err(meerkat_core::auth::McpServiceSecretRefusal::NoOwner)
        );
    }
}
