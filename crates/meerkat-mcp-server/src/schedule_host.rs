use std::collections::HashMap;
use std::sync::{Arc, Mutex as StdMutex, Weak};

use async_trait::async_trait;
#[cfg(not(feature = "mob"))]
use meerkat::surface::NoopScheduleMobHost;
use meerkat::surface::{
    ScheduleAdmissionFence, ScheduledEventDispatch, ScheduledPromptDispatch,
    SharedScheduleTargetAdapter, SurfaceScheduleMobHost, SurfaceScheduleSessionHost,
    WakePromptDelivery, accept_scheduled_runtime_input, admit_wake_prompt, schedule_host_supported,
    schedule_runtime_correlation_id, schedule_runtime_delivery_idempotency_key,
    spawn_schedule_host, try_recover_mob_member_identity_from_session_target,
};
use meerkat::{
    DeliveryDispatch, IdentityTargetBinding, Occurrence, ScheduleDeliveryIdentity,
    ScheduleDomainError, Session, SessionMaterializationSpec, SessionService, SessionTargetBinding,
    TargetProbeOutcome,
};
use meerkat_core::agent::AgentToolDispatcher;
use meerkat_core::handles::ExternalToolSurfaceHandle;
use meerkat_core::service::{
    CreateSessionRequest, DeferredPromptPolicy, InitialTurnPolicy, SessionBuildOptions,
};
use meerkat_core::types::HandlingMode;
use meerkat_core::{ContentInput, SessionId};
use meerkat_mcp::{McpRouter, McpRouterAdapter};
#[cfg(feature = "mob")]
use meerkat_mob_mcp::MobMcpScheduleHost;
use meerkat_runtime::{
    IdempotencyKey, Input, InputDurability, InputHeader, InputOrigin, InputVisibility, PromptInput,
};

use crate::{
    MeerkatMcpState, canonical_skill_keys, compose_external_tool_dispatchers, runtime_ingress,
};

fn materialized_preload_skills(
    preload_skills: &[meerkat_core::skills::SkillKey],
) -> Option<Vec<meerkat_core::skills::SkillKey>> {
    (!preload_skills.is_empty()).then(|| preload_skills.to_vec())
}

/// The gates of the stored sessions the schedule host makes live, one per
/// session: two due deliveries for one stored session make one build, and
/// the builds of different sessions do not wait for each other. An entry
/// lives while a delivery holds or waits for its gate.
type StoredSessionGates = Arc<StdMutex<HashMap<SessionId, Weak<tokio::sync::Mutex<()>>>>>;

/// Whether `error` is the ingress's typed answer that the session has to be
/// resumed before it takes an input (`kind` `session_resume_required`).
fn session_resume_required(error: &meerkat_core::service::SessionError) -> bool {
    matches!(
        error,
        meerkat_core::service::SessionError::FailedWithData { data, .. }
            if data
                .get("session_resume_required")
                .and_then(serde_json::Value::as_bool)
                == Some(true)
    )
}

/// Why the session of a due delivery is not ready for it.
enum ScheduledSessionUnready {
    /// This server does not make the stored session live, and no later pass
    /// of it mends that by itself: a help session, a mob member's session
    /// that no mob here owns, a record with no session metadata, or a
    /// session another runtime owner serves. The delivery fails as a target
    /// that could not be materialized, with the reason in words, and no
    /// input is admitted.
    NotMadeLive { detail: String },
    /// This server does not make the stored session live while its durable
    /// run is withheld from resume. The hold is a fact of the stored session
    /// that an operator lifts. A fired occurrence ends as it does for
    /// [`Self::NotMadeLive`]; a wake no occurrence fired stays owed.
    HeldFromResume { detail: String },
    /// The session cannot be readied now and may be later: the occurrence
    /// stays owed and is driven again with the same identity.
    NotNow { detail: String },
    /// Readying it failed in another way.
    Failed(ScheduleDomainError),
}

impl From<ScheduleDomainError> for ScheduledSessionUnready {
    fn from(error: ScheduleDomainError) -> Self {
        Self::Failed(error)
    }
}

impl ScheduledSessionUnready {
    /// What the fired occurrence ends as.
    fn into_delivery(
        self,
        occurrence: &Occurrence,
        identity: &ScheduleDeliveryIdentity,
        materialized_session_id: Option<SessionId>,
    ) -> Result<DeliveryDispatch, ScheduleDomainError> {
        match self {
            Self::NotMadeLive { detail } | Self::HeldFromResume { detail } => {
                Ok(meerkat::surface::immediate_delivery_failure(
                    occurrence,
                    detail,
                    meerkat::DeliveryFailureReason::TargetMaterializationFailed,
                    Some(identity.correlation_id.clone()),
                    materialized_session_id,
                ))
            }
            Self::NotNow { detail } => Err(ScheduleDomainError::DeliveryRepairDeferred { detail }),
            Self::Failed(error) => Err(error),
        }
    }

    /// What a wake no occurrence fired is answered where its session is not
    /// ready: nothing was admitted. A cause no later pass of this server
    /// mends is answered as a session this server does not deliver the wake
    /// to, with the reason in words: the wait is told, and the wake ends as
    /// undeliverable once the wait's deadline plus its fixed age has passed.
    /// A cause that can be mended is answered as not deliverable now, so
    /// the wake stays owed, is asked again under its key and does not age
    /// out: a stored session whose durable run is withheld from resume
    /// until an operator lifts the hold, and a session that cannot be
    /// readied now. Any other failure is answered as it is.
    fn into_wake_answer(self) -> Result<WakePromptDelivery, ScheduleDomainError> {
        match self {
            Self::NotMadeLive { detail } => Ok(WakePromptDelivery::never_delivered_here(detail)),
            Self::HeldFromResume { detail } | Self::NotNow { detail } => {
                Err(ScheduleDomainError::DeliveryRepairDeferred { detail })
            }
            Self::Failed(error) => Err(error),
        }
    }

    /// What the reader of a wake's work items is told where the session
    /// cannot be readied for it: this server's refusal to make the session
    /// live now, in words. It fails no wake.
    fn into_make_live_refusal(self) -> ScheduleDomainError {
        match self {
            Self::NotMadeLive { detail } | Self::HeldFromResume { detail } => {
                ScheduleDomainError::Internal(detail)
            }
            Self::NotNow { detail } => ScheduleDomainError::DeliveryRepairDeferred { detail },
            Self::Failed(error) => error,
        }
    }

    /// An untyped failure of making `session_id` live.
    fn internal(session_id: &SessionId, error: impl std::fmt::Display) -> Self {
        Self::Failed(ScheduleDomainError::Internal(format!(
            "failed to make the stored session {session_id} live for a scheduled delivery: {error}"
        )))
    }

    /// A session error of the hosting claim, the cold attach, the admission
    /// reserve or the build, by its typed class alone. An error with no
    /// typed class stays an internal failure of the delivery.
    fn from_session_error(
        session_id: &SessionId,
        error: &meerkat_core::service::SessionError,
    ) -> Self {
        use meerkat_core::service::SessionError;
        if error.is_runtime_teardown_in_progress() {
            return Self::NotNow {
                detail: format!(
                    "the runtime of session {session_id} is being torn down: the stored session is not made live for the delivery now"
                ),
            };
        }
        if error.durable_resume_hold().is_some() {
            return Self::HeldFromResume {
                detail: format!(
                    "the stored session {session_id} is not made live for a scheduled delivery: its durable run is withheld from resume: {error}"
                ),
            };
        }
        match error.primary_error() {
            SessionError::NotFound { .. } => Self::Failed(ScheduleDomainError::InvalidSchedule(
                format!("session not found: {session_id}"),
            )),
            SessionError::ServedElsewhere { .. } => Self::NotMadeLive {
                detail: format!(
                    "session {session_id} is served by another runtime owner on this realm: this server makes no second live copy of it for a scheduled delivery"
                ),
            },
            SessionError::HostingUnavailable { .. } => Self::NotNow {
                detail: format!(
                    "session {session_id} cannot be hosted now: its hosting claim is unavailable on this realm"
                ),
            },
            SessionError::Busy { .. } | SessionError::RuntimeUnavailable { .. } => Self::NotNow {
                detail: format!(
                    "session {session_id} cannot be made live for the delivery now: {error}"
                ),
            },
            _ => Self::internal(session_id, error),
        }
    }

    /// A failed step of the rebuild's own transaction
    /// ([`crate::materialize_mcp_actor_transaction_typed`]), by the typed
    /// fact the runtime gave for it, read from the variant and never from
    /// the error's text. A claim of the session that the runtime refuses as
    /// owned (another materialization holds it, as a `meerkat_resume` that
    /// is rebuilding the session does, or the claim is not vacant) and a
    /// teardown of its runtime that is still in progress leave the
    /// occurrence owed: nothing is admitted, and the schedule's rule for an
    /// occurrence whose dispatch was started and not admitted decides its
    /// next drive. The states of a refused claim are not told apart
    /// here. A hosting refusal is classed as the session error it is. A step
    /// that failed with no typed fact stays an internal failure of the
    /// delivery.
    fn from_materialization_error(
        session_id: &SessionId,
        error: crate::McpActorMaterializationError,
    ) -> Self {
        use crate::McpActorMaterializationRefusal as Refusal;
        match error.refusal {
            Some(Refusal::ClaimOwned) => Self::NotNow {
                detail: format!(
                    "the runtime's claim of session {session_id} is held by another materialization of it or is not vacant: the stored session is not made live for the delivery now"
                ),
            },
            Some(Refusal::TeardownInProgress) => Self::NotNow {
                detail: format!(
                    "the runtime of session {session_id} is being torn down: the stored session is not made live for the delivery now"
                ),
            },
            Some(Refusal::Hosting(cause)) => Self::from_session_error(session_id, &cause),
            None => Self::internal(session_id, error.tool_error.message),
        }
    }

    /// A refusal of the load every resume of this server begins with
    /// ([`crate::load_session_for_mcp_resume`]), as a due delivery ends for
    /// it. A session the store no longer holds, or holds archived, is not
    /// found, as the presence check before the load answers it.
    fn from_resume_refusal(session_id: &SessionId, refusal: crate::McpResumeRefusal) -> Self {
        use crate::McpResumeRefusal as Refusal;
        use meerkat_core::service::SessionError;
        match refusal {
            // A retryable refusal admitted nothing: the occurrence stays
            // owed and is driven again with the same identity. A final one
            // fails the delivery.
            Refusal::OwnerWake(error @ SessionError::Busy { .. }) => Self::NotNow {
                detail: format!(
                    "the member owning session {session_id} could not be woken: {error}"
                ),
            },
            Refusal::OwnerWake(error) => Self::Failed(ScheduleDomainError::Internal(format!(
                "the member owning session {session_id} could not be woken: {error}"
            ))),
            Refusal::Prepare(error) => Self::from_session_error(session_id, &error),
            Refusal::RecordUnreadable(error) | Refusal::ArchiveStateUnreadable(error) => {
                Self::Failed(meerkat::surface::schedule_session_read_error(error))
            }
            Refusal::NotStored | Refusal::Archived => Self::Failed(
                ScheduleDomainError::InvalidSchedule(format!("session not found: {session_id}")),
            ),
            Refusal::MemberOfAMobNotHostedHere(binding) => Self::NotMadeLive {
                detail: format!(
                    "session {session_id} belongs to member '{}' of mob '{}', which no mob of this server owns: a scheduled delivery does not build the member outside its mob",
                    binding.member, binding.mob_id
                ),
            },
            Refusal::HelpSession(refusal) => Self::NotMadeLive {
                detail: format!(
                    "the stored session is not made live for a scheduled delivery: {refusal}"
                ),
            },
            Refusal::NoSessionMetadata => Self::NotMadeLive {
                detail: format!(
                    "the stored session {session_id} is not made live for a scheduled delivery: its record holds no session metadata to build from"
                ),
            },
        }
    }
}

/// How many stored sessions this process made live for a due delivery, by
/// session (tests only).
#[cfg(test)]
static STORED_SESSION_BUILDS: StdMutex<Option<HashMap<SessionId, usize>>> = StdMutex::new(None);

#[cfg(test)]
fn note_stored_session_build(session_id: &SessionId) {
    *STORED_SESSION_BUILDS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .get_or_insert_with(HashMap::new)
        .entry(session_id.clone())
        .or_default() += 1;
}

/// How many times this process made the stored session `session_id` live for
/// a due delivery (tests only).
#[cfg(test)]
pub(crate) fn stored_session_builds(session_id: &SessionId) -> usize {
    STORED_SESSION_BUILDS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .as_ref()
        .and_then(|builds| builds.get(session_id).copied())
        .unwrap_or(0)
}

#[cfg(test)]
pub(crate) enum DeliveryOverlap {
    Together,
    DuringAttachmentCommit,
}

/// Two prompt deliveries for the exact session `session_id`, run at once
/// through one schedule context of `state`: each admission's runtime outcome
/// in words, or the delivery's error (tests only).
#[cfg(test)]
pub(crate) async fn deliver_two_prompts_at_once(
    state: &MeerkatMcpState,
    session_id: &SessionId,
    overlap: DeliveryOverlap,
) -> (Result<String, String>, Result<String, String>) {
    use meerkat::ScheduleTargetDelivery as _;

    let session_host: Arc<dyn SurfaceScheduleSessionHost> = Arc::new(
        McpScheduleTargetAdapter::new(McpScheduleContext::from_state(state)),
    );
    let adapter = SharedScheduleTargetAdapter::new(
        state.schedule_service.clone(),
        session_host,
        mcp_schedule_mob_host(state),
    );
    let deliver = |ordinal: u64| {
        let adapter = &adapter;
        async move {
            let occurrence = tests::exact_session_occurrence(session_id, ordinal);
            adapter
                .deliver_occurrence(
                    &occurrence,
                    &ScheduleDeliveryIdentity::for_occurrence(&occurrence),
                )
                .await
                .map(|dispatch| format!("{:?}", dispatch.receipt.runtime_outcome))
                .map_err(|error| error.to_string())
        }
    };
    if let DeliveryOverlap::Together = overlap {
        return tokio::join!(deliver(0), deliver(1));
    }

    // The first delivery owns the gate and its actor is live, but its
    // attachment is not committed. Keep it there until the second delivery
    // reaches that gate; the ordinary join does not guarantee this order.
    let commit =
        crate::hold_materialization_at(session_id, crate::MaterializationHoldPoint::BeforeCommit);
    let first = deliver(0);
    tokio::pin!(first);
    tokio::select! {
        () = commit.reached() => {}
        ended = &mut first => panic!("the first delivery ended before attachment commit: {ended:?}"),
    }
    let gate = crate::hold_materialization_at(
        session_id,
        crate::MaterializationHoldPoint::BeforeStoredSessionGate,
    );
    let later = deliver(1);
    tokio::pin!(later);
    tokio::select! {
        () = gate.reached() => {}
        ended = &mut later => panic!("the second delivery ended before reaching the stored-session gate: {ended:?}"),
    }
    gate.release();
    commit.release();
    tokio::join!(first, later)
}

/// A planned first attempt whose target is the exact session `session_id`
/// (tests only).
#[cfg(test)]
pub(crate) fn exact_session_occurrence_for_rows(
    session_id: &SessionId,
    ordinal: u64,
) -> Occurrence {
    tests::exact_session_occurrence(session_id, ordinal)
}

/// One prompt delivery of `occurrence` through a schedule context of
/// `state`: the admission's runtime outcome in words, or the delivery's
/// error (tests only).
#[cfg(test)]
pub(crate) async fn deliver_prompt_once(
    state: &MeerkatMcpState,
    occurrence: &Occurrence,
) -> Result<String, ScheduleDomainError> {
    use meerkat::ScheduleTargetDelivery as _;

    let session_host: Arc<dyn SurfaceScheduleSessionHost> = Arc::new(
        McpScheduleTargetAdapter::new(McpScheduleContext::from_state(state)),
    );
    let adapter = SharedScheduleTargetAdapter::new(
        state.schedule_service.clone(),
        session_host,
        mcp_schedule_mob_host(state),
    );
    adapter
        .deliver_occurrence(
            occurrence,
            &ScheduleDeliveryIdentity::for_occurrence(occurrence),
        )
        .await
        .map(|dispatch| format!("{:?}", dispatch.receipt.runtime_outcome))
}

/// One delivery of a wake no occurrence fired, with the prompt `prompt` under
/// the key `key`, through a schedule context of `state`: what the delivery
/// answered, in a word, and the answer's detail (tests only).
#[cfg(test)]
pub(crate) async fn deliver_wake_prompt_once(
    state: &MeerkatMcpState,
    session_id: &SessionId,
    key: &str,
    prompt: &str,
) -> (&'static str, String) {
    let session_host = McpScheduleTargetAdapter::new(McpScheduleContext::from_state(state));
    let identity = ScheduleDeliveryIdentity {
        idempotency_key: key.to_string(),
        correlation_id: uuid::Uuid::new_v5(&uuid::Uuid::NAMESPACE_OID, key.as_bytes()).to_string(),
    };
    let dispatch = ScheduledPromptDispatch {
        prompt: ContentInput::Text(prompt.to_string()),
        transient_turn_context: None,
        system_prompt: None,
        render_metadata: None,
        skill_refs: Vec::new(),
        additional_instructions: Vec::new(),
        materialized_session_id: None,
    };
    match session_host
        .deliver_wake_prompt(session_id, &identity, dispatch)
        .await
    {
        Ok(WakePromptDelivery::Admitted(outcome)) => ("admitted", format!("{outcome:?}")),
        Ok(WakePromptDelivery::NeverDeliveredHere { detail }) => ("never delivered here", detail),
        Ok(other) => ("another answer", format!("{other:?}")),
        Err(ScheduleDomainError::DeliveryRepairDeferred { detail }) => ("deferred", detail),
        Err(ScheduleDomainError::InvalidSchedule(detail)) => ("invalid schedule", detail),
        Err(ScheduleDomainError::Internal(detail)) => ("internal", detail),
        Err(other) => ("another error", other.to_string()),
    }
}

/// What a schedule context of `state` states about the session of a wake
/// before a delivery is asked, or the read's error (tests only).
#[cfg(test)]
pub(crate) async fn wake_session_standing_once(
    state: &MeerkatMcpState,
    session_id: &SessionId,
) -> Result<meerkat::surface::WakeSessionStanding, String> {
    McpScheduleTargetAdapter::new(McpScheduleContext::from_state(state))
        .wake_session_standing(session_id)
        .await
        .map_err(|error| error.to_string())
}

#[derive(Clone)]
struct McpScheduleContext {
    service: Arc<meerkat::PersistentSessionService<meerkat::FactoryAgentBuilder>>,
    runtime_adapter: Arc<meerkat_runtime::MeerkatMachine>,
    config_runtime: Arc<meerkat_core::ConfigRuntime>,
    realm_config_source: Arc<dyn meerkat_core::RealmConfigSource>,
    realm_id: meerkat_core::connection::RealmId,
    instance_id: Option<String>,
    backend: String,
    sidecars: runtime_ingress::SharedMcpSidecars,
    runtime_registration_locks: runtime_ingress::SharedMcpRuntimeRegistrationLocks,
    workgraph_service: meerkat::WorkGraphService,
    /// The state's local MCP launch boundary, retained by seeded routers.
    mcp_stdio_launch_profile: meerkat_mcp::McpStdioLaunchProfile,
    /// The state's MCP attempt guards, installed by seeded routers.
    mcp_attempt_guards: Option<meerkat_mcp::McpAttemptGuards>,
    /// The gates of the stored sessions this host makes live for a due
    /// delivery, one per session.
    stored_session_gates: StoredSessionGates,
    #[cfg(test)]
    test_llm_client_override: Option<Arc<dyn meerkat_client::LlmClient>>,
    #[cfg(test)]
    test_resume_override_mask: meerkat_core::service::ResumeOverrideMask,
}

impl McpScheduleContext {
    fn from_state(state: &MeerkatMcpState) -> Self {
        Self {
            service: Arc::clone(&state.service),
            runtime_adapter: Arc::clone(&state.runtime_adapter),
            config_runtime: Arc::clone(&state.config_runtime),
            realm_config_source: Arc::clone(&state.realm_config_source),
            realm_id: state.realm_id.clone(),
            instance_id: state.instance_id.clone(),
            backend: state.backend.clone(),
            sidecars: Arc::clone(&state.sidecars),
            runtime_registration_locks: Arc::clone(&state.runtime_registration_locks),
            workgraph_service: state.workgraph_service.clone(),
            mcp_stdio_launch_profile: state.mcp_stdio_launch_profile.clone(),
            mcp_attempt_guards: state.mcp_attempt_guards.clone(),
            stored_session_gates: Arc::new(StdMutex::new(HashMap::new())),
            #[cfg(test)]
            test_llm_client_override: None,
            #[cfg(test)]
            test_resume_override_mask: Default::default(),
        }
    }

    #[cfg(test)]
    fn with_deterministic_test_client(mut self) -> Self {
        self.test_llm_client_override = Some(Arc::new(meerkat_client::TestClient::default()));
        self
    }

    fn ingress_context(&self) -> runtime_ingress::McpRuntimeIngressContext {
        runtime_ingress::McpRuntimeIngressContext::new(
            runtime_ingress::McpRuntimeIngressResources {
                service: Arc::clone(&self.service),
                runtime_adapter: Arc::clone(&self.runtime_adapter),
                config_runtime: Arc::clone(&self.config_runtime),
                realm_id: self.realm_id.clone(),
                instance_id: self.instance_id.clone(),
                backend: self.backend.clone(),
                sidecars: Arc::clone(&self.sidecars),
                runtime_registration_locks: Arc::clone(&self.runtime_registration_locks),
                workgraph_service: self.workgraph_service.clone(),
            },
        )
    }

    async fn session_target_probe(
        &self,
        binding: &SessionTargetBinding,
    ) -> Result<TargetProbeOutcome, ScheduleDomainError> {
        let Some(session_id) = binding.resolved_session_id() else {
            return Ok(TargetProbeOutcome::Ready);
        };

        // `service.read()` is the authoritative liveness+presence check.
        // Only a typed NotFound can become scheduler Missing; other read
        // failures are authority failures and must not become lifecycle facts.
        match self.service.read(session_id).await {
            Ok(view) if view.state.is_active => Ok(TargetProbeOutcome::Busy {
                detail: Some(format!("session still running: {session_id}")),
            }),
            Ok(_) => Ok(TargetProbeOutcome::Ready),
            Err(meerkat_core::service::SessionError::NotFound { .. }) => {
                Ok(TargetProbeOutcome::Missing {
                    detail: Some(format!("session not found: {session_id}")),
                })
            }
            Err(error) => Err(ScheduleDomainError::Internal(format!(
                "failed to read session target {session_id}: {error}"
            ))),
        }
    }

    async fn ensure_session_target_exists(
        &self,
        session_id: &SessionId,
    ) -> Result<(), ScheduleDomainError> {
        self.service
            .read(session_id)
            .await
            .map(|_| ())
            .map_err(meerkat::surface::schedule_session_read_error)
    }

    /// Serialize scheduled readiness checks for this session. A delivery
    /// that rebuilds it retains the guard through input admission.
    async fn hold_stored_session_gate(
        &self,
        session_id: &SessionId,
    ) -> tokio::sync::OwnedMutexGuard<()> {
        let gate = {
            let mut gates = self
                .stored_session_gates
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            gates.retain(|_, gate| gate.strong_count() > 0);
            match gates.get(session_id).and_then(Weak::upgrade) {
                Some(gate) => gate,
                None => {
                    let gate = Arc::new(tokio::sync::Mutex::new(()));
                    gates.insert(session_id.clone(), Arc::downgrade(&gate));
                    gate
                }
            }
        };
        #[cfg(test)]
        crate::wait_at_materialization_hold(
            session_id,
            crate::MaterializationHoldPoint::BeforeStoredSessionGate,
        )
        .await;
        gate.lock_owned().await
    }

    /// Whether the ingress takes an input for `session_id` now: yes, or no
    /// because this process holds no live actor of the session, which the
    /// ingress answers with its typed `session_resume_required`. Every other
    /// failure is the delivery's internal failure, as before: also that
    /// typed answer for a session whose actor is live here (its actor, its
    /// runtime attachment and its MCP sidecar are not one incarnation),
    /// which a delivery does not replace.
    async fn session_takes_input(
        &self,
        ingress: &runtime_ingress::McpRuntimeIngressContext,
        session_id: &SessionId,
    ) -> Result<bool, ScheduleDomainError> {
        let error = match ingress.ensure_session(session_id).await {
            Ok(_) => return Ok(true),
            Err(error) => error,
        };
        if !session_resume_required(&error) {
            return Err(ScheduleDomainError::Internal(error.to_string()));
        }
        match self.service.has_live_session(session_id).await {
            Ok(false) => Ok(false),
            Ok(true) => Err(ScheduleDomainError::Internal(error.to_string())),
            Err(liveness) => Err(meerkat::surface::schedule_session_read_error(liveness)),
        }
    }

    /// Ready the session of a due delivery for its input.
    ///
    /// Check readiness under the session's gate: another delivery may have
    /// created the actor without committing its MCP attachment or admitting
    /// its input. An already-ready session needs no guard during admission.
    /// A delivery that rebuilds a stored session runs no turn of its own;
    /// its caller holds the returned guard through admission of the due input.
    async fn ready_session_for_delivery(
        &self,
        session_id: &SessionId,
    ) -> Result<Option<tokio::sync::OwnedMutexGuard<()>>, ScheduledSessionUnready> {
        self.ensure_session_target_exists(session_id).await?;
        let gate = self.hold_stored_session_gate(session_id).await;
        let ingress = self.ingress_context();
        if self.session_takes_input(&ingress, session_id).await? {
            return Ok(None);
        }
        self.make_stored_session_live(&ingress, session_id).await?;
        Ok(Some(gate))
    }

    /// Make a session this server only stores live for a due delivery, by
    /// the composition `meerkat_resume` rebuilds a session with: the same
    /// load and refusals ([`crate::load_session_for_mcp_resume`]), the same
    /// plan ([`crate::mcp_resume_plan`]) from the stored record and a resume
    /// that names nothing, inside the same transaction
    /// ([`crate::materialize_mcp_actor_transaction_typed`], mode `Resume`),
    /// whose refused steps are classed by their typed fact. The first turn
    /// is deferred: the caller admits the due input.
    async fn make_stored_session_live(
        &self,
        ingress: &runtime_ingress::McpRuntimeIngressContext,
        session_id: &SessionId,
    ) -> Result<(), ScheduledSessionUnready> {
        let record = crate::load_session_for_mcp_resume(&self.service, session_id)
            .await
            .map_err(|refusal| ScheduledSessionUnready::from_resume_refusal(session_id, refusal))?;
        // The load asks the owner of a dormant mob member's session to wake
        // it. A session its owner made live is its owner's: it is not
        // rebuilt here.
        if self.session_takes_input(ingress, session_id).await? {
            return Ok(());
        }
        #[cfg(test)]
        crate::wait_at_materialization_hold(
            session_id,
            crate::MaterializationHoldPoint::FireBeforeRebuild,
        )
        .await;
        let (session, stored_metadata) = record
            .for_rebuild()
            .map_err(|refusal| ScheduledSessionUnready::from_resume_refusal(session_id, refusal))?;

        // What `meerkat_resume` resolves from its input and the stored
        // record, for an input that names nothing: every setting is the
        // stored one. A refusal here carries no typed class.
        let input = crate::resume_input_naming_nothing(session_id);
        let untyped = |error: crate::ToolCallError| {
            ScheduledSessionUnready::internal(session_id, error.message)
        };
        let provider_params = crate::resume_build_provider_params(&input).map_err(untyped)?;
        let (keep_alive, keep_alive_named) =
            crate::resume_keep_alive(&input, &stored_metadata).map_err(untyped)?;
        let llm_binding = meerkat_core::session_recovery::resolve_resume_llm_binding(
            stored_metadata.provider,
            stored_metadata.self_hosted_server_id.clone(),
            None,
            None,
        )
        .map_err(|error| ScheduledSessionUnready::internal(session_id, error))?;
        let config_generation = self
            .config_runtime
            .get()
            .await
            .ok()
            .map(|snapshot| snapshot.generation);

        let admission = self
            .service
            .reserve_runtime_turn_admission(session_id)
            .await
            .map_err(|error| ScheduledSessionUnready::from_session_error(session_id, &error))?;
        let plan_inputs = crate::McpResumePlanInputs {
            host: crate::McpResumeHost {
                realm_id: &self.realm_id,
                instance_id: self.instance_id.as_ref(),
                backend: &self.backend,
                mcp_stdio_launch_profile: &self.mcp_stdio_launch_profile,
                mcp_attempt_guards: self.mcp_attempt_guards.as_ref(),
            },
            session_id,
            session: &session,
            stored_metadata: &stored_metadata,
            input: &input,
            prompt: "",
            model: &stored_metadata.model,
            max_tokens: Some(stored_metadata.max_tokens),
            keep_alive,
            keep_alive_named: keep_alive_named.is_some(),
            llm_binding: &llm_binding,
            output_schema: None,
            provider_params: provider_params.as_ref(),
            skill_references: None,
            config_generation,
            callback_tools: crate::McpResumeCallbackTools::Keep,
            event_tx: None,
            initial_turn: InitialTurnPolicy::Defer,
        };
        let plan_inputs = &plan_inputs;
        let materialization = crate::materialize_mcp_actor_transaction_typed(
            &self.service,
            &self.runtime_adapter,
            ingress,
            session_id,
            crate::McpActorMaterializationMode::Resume,
            Some(admission),
            |resume_bindings, exact_config| async move {
                crate::mcp_resume_plan(plan_inputs, resume_bindings, exact_config)
            },
        )
        .await
        .map_err(|error| ScheduledSessionUnready::from_materialization_error(session_id, error))?;
        materialization
            .result
            .map_err(|error| ScheduledSessionUnready::from_session_error(session_id, &error))?;
        #[cfg(test)]
        note_stored_session_build(session_id);
        Ok(())
    }

    async fn materialize_scheduled_session(
        &self,
        occurrence: &Occurrence,
        create: &SessionMaterializationSpec,
    ) -> Result<SessionId, ScheduleDomainError> {
        // Layer A: derive the materialized SessionId deterministically from the
        // occurrence identity (NOT attempt_count) so a redrive of the same
        // occurrence reuses the existing exact attachment instead of minting a
        // second actor if a prior attempt died inside the materialize->bind
        // window.
        let session = Session::with_id(occurrence.materialized_session_id());
        let session_id = session.id().clone();
        let ingress = self.ingress_context();
        // A redrive can meet its session running: the reuse reads the
        // committed snapshot, which the run's provisional tail does not change.
        let authoritative_session = self
            .service
            .load_committed_session_tolerating_tail(&session_id)
            .await
            .map_err(|error| ScheduleDomainError::Internal(error.to_string()))?;
        let preexisting_authoritative = authoritative_session.is_some();
        let session = authoritative_session.clone().unwrap_or(session);
        let authoritative_archived =
            if let Some(authoritative_session) = authoritative_session.as_ref() {
                self.service
                    .session_archived_by_authority(&session_id, authoritative_session)
                    .await
                    .map_err(|error| ScheduleDomainError::Internal(error.to_string()))?
            } else {
                false
            };
        if authoritative_archived {
            return Err(ScheduleDomainError::InvalidSchedule(format!(
                "materialized session is archived: {session_id}"
            )));
        }
        if preexisting_authoritative {
            session
                .validate_for_resume()
                .map_err(|error| ScheduleDomainError::Internal(error.to_string()))?;
        }
        let existing_router = ingress.logical_router(&session_id).await;
        if preexisting_authoritative {
            if existing_router.is_some() {
                match ingress.ensure_session(&session_id).await {
                    Ok(_) => {
                        update_peer_ingress_context(self, &session_id).await?;
                        return Ok(session_id);
                    }
                    Err(meerkat_core::service::SessionError::FailedWithData { data, .. })
                        if data
                            .get("session_resume_required")
                            .and_then(serde_json::Value::as_bool)
                            == Some(true) =>
                    {
                        // Durable scheduling is a trusted autonomous owner.
                        // It may wake the persisted target, but only through
                        // the same exact resume seam as `meerkat_resume`.
                    }
                    Err(error) => {
                        return Err(ScheduleDomainError::Internal(format!(
                            "failed to inspect scheduled session {session_id}: {error}"
                        )));
                    }
                }
            }
        } else if existing_router.is_some()
            || ingress
                .current_attachment_witness(&session_id)
                .await
                .is_some()
            || self
                .runtime_adapter
                .current_executor_attachment_witness(&session_id)
                .await
                .is_some()
        {
            return Err(ScheduleDomainError::Internal(format!(
                "new scheduled materialization {session_id} found orphaned process-local runtime state; explicit meerkat_resume or exact cleanup is required"
            )));
        }

        // Schedule specs carry the realm as a plain slug string; validate it
        // before opening the prepared-materialization transaction.
        let realm_id = create
            .realm_id
            .as_deref()
            .map(meerkat_core::connection::RealmId::parse)
            .transpose()
            .map_err(|error| ScheduleDomainError::Internal(error.to_string()))?
            .or_else(|| Some(self.realm_id.clone()));

        let create_admission = self
            .service
            .reserve_create_session_admission()
            .await
            .map_err(|error| ScheduleDomainError::Internal(error.to_string()))?;
        let mode = if preexisting_authoritative {
            crate::McpActorMaterializationMode::Resume
        } else {
            crate::McpActorMaterializationMode::Fresh
        };
        let seeded_session = session_id.clone();
        let materialization = crate::materialize_mcp_actor_transaction(
            &self.service,
            &self.runtime_adapter,
            &ingress,
            &session_id,
            mode,
            Some(create_admission),
            |runtime_bindings, exact_config| async move {
                let mcp_adapter = match exact_config.router.clone() {
                    Some(adapter) => adapter,
                    None => self
                        .seed_realm_mcp_adapter(
                            Arc::clone(runtime_bindings.external_tool_surface()),
                            runtime_bindings.configured_mcp_attachment().cloned(),
                            &seeded_session,
                        )
                        .await
                        .map_err(|error| crate::ToolCallError::internal(error.to_string()))?,
                };
                let mcp_tools: Arc<dyn AgentToolDispatcher> = mcp_adapter.clone();
                let external_tools =
                    compose_external_tool_dispatchers(exact_config.callback_tools, Some(mcp_tools))
                        .map_err(crate::ToolCallError::internal)?;

                let current_generation = self
                    .config_runtime
                    .get()
                    .await
                    .ok()
                    .map(|snapshot| snapshot.generation)
                    .or(create.config_generation);
                let build = SessionBuildOptions {
                    model_fallback: None,
                    custom_models: std::collections::BTreeMap::new(),
                    image_generation_provider: None,
                    auto_compact_threshold_override: None,
                    compaction_curator_override: None,
                    provider: create.provider,
                    override_comms: Default::default(),
                    self_hosted_server_id: None,
                    output_schema: create.output_schema.clone(),
                    structured_output_retries: create.structured_output_retries,
                    hooks_override: Default::default(),
                    comms_name: create.comms_name.clone(),
                    peer_meta: create.peer_meta.clone(),
                    resume_session: Some(session),
                    // A durable record this occurrence already materialized is
                    // continued; otherwise the occurrence's id is minted.
                    resume_session_intent: if preexisting_authoritative {
                        meerkat_core::SessionBuildIntent::Resume
                    } else {
                        meerkat_core::SessionBuildIntent::Mint
                    },
                    budget_limits: None,
                    provider_params: create.provider_params.clone(),
                    call_timeout_override: meerkat_core::CallTimeoutOverride::Inherit,
                    external_tools,
                    // The session service decides hosting when it creates the actor.
                    hosting: meerkat_core::session_hosting::SessionHostingIntent::default(),
                    mcp_servers: Vec::new(),
                    refused_mcp_servers: Vec::new(),
                    recoverable_tool_defs: None,
                    llm_client_override: {
                        #[cfg(test)]
                        {
                            self.test_llm_client_override
                                .clone()
                                .map(meerkat::encode_llm_client_override_for_service)
                        }
                        #[cfg(not(test))]
                        {
                            None
                        }
                    },
                    mcp_auth_resolver_override: None,
                    session_comms_runtime_override: None,
                    prepared_controller: None,
                    host_prompt_sections: Default::default(),
                    agent_llm_client_decorator: None,
                    override_builtins: meerkat_core::ToolCategoryOverride::Inherit,
                    override_shell: meerkat_core::ToolCategoryOverride::Inherit,
                    override_memory: meerkat_core::ToolCategoryOverride::Inherit,
                    override_schedule: meerkat_core::ToolCategoryOverride::Inherit,
                    override_workgraph: meerkat_core::ToolCategoryOverride::Inherit,
                    override_mob: meerkat_core::ToolCategoryOverride::Inherit,
                    override_image_generation: meerkat_core::ToolCategoryOverride::Inherit,
                    override_web_search: meerkat_core::ToolCategoryOverride::Inherit,
                    schedule_tools: None,
                    workgraph_tools: None,
                    workgraph_namespace_grant: None,
                    host_tools: None,
                    mob_tool_authority_context: None,
                    preload_skills: materialized_preload_skills(&create.preload_skills),
                    realm_id,
                    instance_id: create
                        .instance_id
                        .clone()
                        .or_else(|| self.instance_id.clone()),
                    backend: create
                        .backend
                        .as_deref()
                        .and_then(meerkat_core::RecoveryBackendKind::parse)
                        .or_else(|| meerkat_core::RecoveryBackendKind::parse(&self.backend)),
                    config_generation: current_generation,
                    auth_binding: None,
                    mob_member_binding: None,
                    mob_incarnation: None,
                    keep_alive: create.keep_alive,
                    checkpointer: None,
                    silent_comms_intents: Vec::new(),
                    max_inline_peer_notifications: None,
                    app_context: create.app_context.clone(),
                    fork_source: None,
                    prompt_context_fork_source: None,
                    additional_instructions: (!create.additional_instructions.is_empty())
                        .then(|| create.additional_instructions.clone()),
                    initial_metadata_entries: std::collections::BTreeMap::new(),
                    initial_tool_filter: None,
                    initial_tool_visibility_state: None,
                    tool_access_policy: None,
                    declared_tool_restriction: None,
                    // No tool discovery choice: the build does what it did before.
                    tool_discovery: Default::default(),
                    tool_dispatch_admission: None,
                    application_tool_policy: meerkat_core::ApplicationToolPolicyBinding::Unmanaged,
                    tool_consequence_policy_registry: None,
                    shell_env: None,
                    shell_timeout_secs: None,
                    resume_override_mask: {
                        #[cfg(test)]
                        {
                            self.test_resume_override_mask
                        }
                        #[cfg(not(test))]
                        {
                            Default::default()
                        }
                    },
                    blob_store_override: None,
                    mob_tools: None,
                    runtime_build_mode: meerkat_core::RuntimeBuildMode::SessionOwned(
                        runtime_bindings,
                    ),
                    initial_turn_metadata: None,
                    initial_work_authorization: None,
                    grant_gated_tools: None,
                    grant_gated_tools_where_mounted: None,
                };
                let request = CreateSessionRequest {
                    injected_context: Vec::new(),
                    model: create.model.clone(),
                    prompt: ContentInput::Text(String::new()),
                    system_prompt: match create.system_prompt.clone() {
                        Some(prompt) => meerkat::SystemPromptOverride::Set(prompt),
                        None => meerkat::SystemPromptOverride::Inherit,
                    },
                    max_tokens: create.max_tokens,
                    event_tx: None,
                    initial_turn: InitialTurnPolicy::Defer,
                    deferred_prompt_policy: DeferredPromptPolicy::Discard,
                    build: Some(build),
                    labels: Some(create.labels.clone()),
                };
                Ok(crate::McpActorMaterializationPlan {
                    request,
                    callback_config: runtime_ingress::McpCallbackConfig::Preserve,
                    router_to_publish: exact_config
                        .router
                        .is_none()
                        .then(|| Arc::clone(&mcp_adapter)),
                })
            },
        )
        .await
        .map_err(|error| ScheduleDomainError::Internal(error.message))?;

        if materialization.committed {
            update_peer_ingress_context(self, &session_id).await?;
        }
        materialization.result.map_err(|error| {
            ScheduleDomainError::Internal(format!(
                "scheduled materialization failed for {session_id}: {error}"
            ))
        })?;
        Ok(session_id)
    }
    async fn seed_realm_mcp_adapter(
        &self,
        external_tool_surface: Arc<dyn ExternalToolSurfaceHandle>,
        configured_authority: Option<
            Arc<dyn meerkat_core::mcp_attachment::ConfiguredMcpAttachmentAuthority>,
        >,
        session_id: &SessionId,
    ) -> Result<Arc<McpRouterAdapter>, ScheduleDomainError> {
        // Scheduled sessions launch local stdio servers inside the host's
        // own launch boundary, as interactive sessions do, and begin the
        // host's attempt guards when given.
        let adapter = Arc::new(McpRouterAdapter::new(crate::guarded_router(
            McpRouter::new_with_surface_handle_and_stdio_profile(
                external_tool_surface,
                self.mcp_stdio_launch_profile.clone(),
            ),
            self.mcp_attempt_guards.as_ref(),
            session_id,
            // A scheduled session is never a mob member here.
            None,
        )));
        let server_configs = scheduled_realm_mcp_servers(
            &self.config_runtime,
            &self.realm_config_source,
            &self.realm_id,
        )
        .await?;

        // On a governed runtime each configured server carries the installed
        // host's authority to its connection's physical entry, before any
        // spawn or request; a refused one is not connected.
        for config in &server_configs {
            match &configured_authority {
                Some(authority) => adapter
                    .stage_add_governed(
                        config.clone(),
                        meerkat_mcp::ConfiguredMcpEntry::new(Arc::clone(authority), config.clone()),
                    )
                    .await
                    .map_err(ScheduleDomainError::Internal)?,
                None => adapter
                    .stage_add(config.clone())
                    .await
                    .map_err(ScheduleDomainError::Internal)?,
            }
        }
        if !server_configs.is_empty() {
            adapter
                .apply_staged()
                .await
                .map_err(ScheduleDomainError::Internal)?;
        }

        Ok(adapter)
    }
}

/// The router schedule seeding builds for `state` over `external_tool_surface`
/// with no configured-attachment authority (tests only).
#[cfg(test)]
pub(crate) async fn seed_realm_mcp_adapter_for_test(
    state: &MeerkatMcpState,
    external_tool_surface: Arc<dyn ExternalToolSurfaceHandle>,
) -> Result<Arc<McpRouterAdapter>, ScheduleDomainError> {
    McpScheduleContext::from_state(state)
        .seed_realm_mcp_adapter(external_tool_surface, None, &SessionId::new())
        .await
}

/// The MCP servers a scheduled session in `realm_id` is seeded with: the
/// realm's own servers, composed along its parent chain over the head
/// document. This surface seeds no session from `mcp.toml`, so no file roots
/// are read. A config that cannot be read or composed fails the
/// materialization; it never seeds a silently empty set.
async fn scheduled_realm_mcp_servers(
    config_runtime: &meerkat_core::ConfigRuntime,
    realm_config_source: &Arc<dyn meerkat_core::RealmConfigSource>,
    realm_id: &meerkat_core::connection::RealmId,
) -> Result<Vec<meerkat_core::McpServerConfig>, ScheduleDomainError> {
    let head = config_runtime
        .get()
        .await
        .map_err(|error| ScheduleDomainError::Internal(format!("read realm config: {error}")))?
        .config;
    let effective = meerkat_core::EffectiveConfigReader::new(Arc::clone(realm_config_source))
        .effective_config_over_head(realm_id, head)
        .await
        .map_err(|error| ScheduleDomainError::Internal(format!("compose realm config: {error}")))?;
    let servers = meerkat_core::McpConfig::effective_servers_from_roots(
        &effective.tools.mcp_servers,
        None,
        None,
    )
    .await
    .map_err(|error| ScheduleDomainError::Internal(error.to_string()))?;
    Ok(servers
        .into_iter()
        .map(|configured| configured.server)
        .collect())
}

struct McpScheduleTargetAdapter {
    context: McpScheduleContext,
}

impl McpScheduleTargetAdapter {
    fn new(context: McpScheduleContext) -> Self {
        Self { context }
    }
}

fn scheduled_materialization_preload_skills(
    create: &SessionMaterializationSpec,
) -> Option<Vec<meerkat_core::skills::SkillKey>> {
    (!create.preload_skills.is_empty()).then(|| create.preload_skills.clone())
}

#[async_trait]
impl SurfaceScheduleSessionHost for McpScheduleTargetAdapter {
    /// Its prompt and event deliveries admit through
    /// `accept_scheduled_runtime_input` on the calling task.
    fn decides_existing_admission(&self) -> bool {
        true
    }

    async fn probe_session_target(
        &self,
        binding: &SessionTargetBinding,
    ) -> Result<TargetProbeOutcome, ScheduleDomainError> {
        self.context.session_target_probe(binding).await
    }

    /// The session service's own observation of the session's durable
    /// source: a committed archive says the session is durably gone, so its
    /// wake ends; a committed session is present; any other session gets no
    /// such fact and is probed.
    ///
    /// Two committed sessions are never delivered a wake by this host, each
    /// held only as a stored record that no resume of this server builds
    /// from, and the standing states each from the committed record alone,
    /// with this process holding no live session for it. Nothing is loaded
    /// for a resume, woken or built for the statement. A help session: its
    /// help tools exist only in the live session that ran it, and the record
    /// carries the help marker. A record with no session metadata: a resume
    /// has no settings to build it from.
    async fn wake_session_standing(
        &self,
        session_id: &SessionId,
    ) -> Result<meerkat::surface::WakeSessionStanding, ScheduleDomainError> {
        let service = &self.context.service;
        let standing =
            meerkat::surface::observed_wake_session_standing(service, session_id).await?;
        if !matches!(standing, meerkat::surface::WakeSessionStanding::Present) {
            return Ok(standing);
        }
        let live = service
            .has_live_session(session_id)
            .await
            .map_err(|error| ScheduleDomainError::Internal(error.to_string()))?;
        if live {
            return Ok(standing);
        }
        let committed = service
            .load_committed_session_tolerating_tail(session_id)
            .await
            .map_err(|error| ScheduleDomainError::Internal(error.to_string()))?;
        let Some(committed) = committed else {
            return Ok(standing);
        };
        if let Err(refusal) = meerkat::help::HelpSessionNotResumable::check(&committed) {
            return Ok(meerkat::surface::WakeSessionStanding::NeverDeliveredHere {
                detail: refusal.to_string(),
            });
        }
        if committed
            .restored_metadata()
            .map_err(|error| ScheduleDomainError::Internal(error.to_string()))?
            .is_none()
        {
            return Ok(meerkat::surface::WakeSessionStanding::NeverDeliveredHere {
                detail: format!(
                    "the stored session {session_id} is not made live for a wake: its record holds no session metadata to build from"
                ),
            });
        }
        Ok(standing)
    }

    async fn recover_session_target_identity(
        &self,
        binding: &SessionTargetBinding,
    ) -> Result<Option<IdentityTargetBinding>, ScheduleDomainError> {
        let Some(session_id) = binding.resolved_session_id() else {
            return Ok(None);
        };
        // The owner identity is committed metadata, which a running durable
        // run's provisional tail does not change.
        let session = self
            .context
            .service
            .load_committed_session_tolerating_tail(session_id)
            .await
            .map_err(|error| ScheduleDomainError::Internal(error.to_string()))?;
        try_recover_mob_member_identity_from_session_target(binding, session.as_ref())
    }

    async fn materialize_session(
        &self,
        occurrence: &Occurrence,
        create: &SessionMaterializationSpec,
    ) -> Result<SessionId, ScheduleDomainError> {
        self.context
            .materialize_scheduled_session(occurrence, create)
            .await
    }

    async fn deliver_prompt(
        &self,
        session_id: &SessionId,
        occurrence: &Occurrence,
        identity: &ScheduleDeliveryIdentity,
        dispatch: ScheduledPromptDispatch,
    ) -> Result<DeliveryDispatch, ScheduleDomainError> {
        Box::pin(deliver_scheduled_prompt(
            &self.context,
            session_id,
            occurrence,
            identity,
            dispatch,
        ))
        .await
    }

    async fn deliver_event(
        &self,
        session_id: &SessionId,
        occurrence: &Occurrence,
        identity: &ScheduleDeliveryIdentity,
        dispatch: ScheduledEventDispatch,
    ) -> Result<DeliveryDispatch, ScheduleDomainError> {
        deliver_scheduled_event(&self.context, session_id, occurrence, identity, dispatch).await
    }

    /// The same session delivery as [`Self::deliver_prompt`], for a wake no
    /// occurrence fired: the session is readied by the step a scheduled
    /// prompt readies it by (a session this server only stores is made live
    /// once, under the session's gate, which is held until the wake's input
    /// is admitted) and the prompt is admitted under the wake's own key. A
    /// wake delivered again under that key finds the first admission and
    /// admits nothing. A session that is not ready is answered by its
    /// cause: one no later pass of this server mends as a session it does
    /// not deliver the wake to, one that can be mended as not deliverable
    /// now.
    async fn deliver_wake_prompt(
        &self,
        session_id: &SessionId,
        identity: &ScheduleDeliveryIdentity,
        dispatch: ScheduledPromptDispatch,
    ) -> Result<WakePromptDelivery, ScheduleDomainError> {
        let context = &self.context;
        // If this delivery rebuilt the session, keep its guard
        // until the input below is admitted.
        let _gate = match context.ready_session_for_delivery(session_id).await {
            Ok(gate) => gate,
            Err(unready) => return unready.into_wake_answer(),
        };
        update_peer_ingress_context(context, session_id).await?;
        admit_wake_prompt(identity, dispatch, |input| {
            context
                .runtime_adapter
                .accept_input_with_completion(session_id, input)
        })
        .await
        .map(WakePromptDelivery::admitted)
    }

    /// The session a wake's work item is read for is readied by the step
    /// this server's own delivery runs
    /// ([`McpScheduleContext::ready_session_for_delivery`]): a session the
    /// server only stores is made live, with nothing authored for it. The
    /// gate that step returns is let go here; the delivery that follows
    /// finds the session live and takes its own. A session that cannot be
    /// readied is this server's refusal: the item answers as unavailable,
    /// and the delivery answers for itself.
    async fn make_wake_target_live(
        &self,
        session_id: &SessionId,
    ) -> Result<(), ScheduleDomainError> {
        match self.context.ready_session_for_delivery(session_id).await {
            Ok(_gate) => Ok(()),
            Err(unready) => Err(unready.into_make_live_refusal()),
        }
    }
}

impl MeerkatMcpState {
    pub(crate) fn start_schedule_host(&self) -> Result<(), ScheduleDomainError> {
        if !schedule_host_supported(self.schedule_service.store().kind()) {
            return Ok(());
        }

        let mut slot = self
            .schedule_host
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if slot.as_ref().is_some_and(|handle| handle.is_running()) {
            return Ok(());
        }
        let stale_handle = slot.take();

        let session_host: Arc<dyn SurfaceScheduleSessionHost> = Arc::new(
            McpScheduleTargetAdapter::new(McpScheduleContext::from_state(self)),
        );
        // The host serves the waits of the store its agents' WorkGraph
        // tools write to: while it runs, it lends that store its timer.
        let shared_adapter = Arc::new(
            self.schedule_target_adapter(session_host)
                .with_workgraph_waits(Arc::clone(self.workgraph_service.store())),
        );
        *slot = Some(spawn_schedule_host(
            self.schedule_service.clone(),
            shared_adapter,
            self.schedule_owner_id(),
        ));
        drop(stale_handle);
        Ok(())
    }

    /// The delivery adapter of this server's schedule host over
    /// `session_host`, with the server's mob host and the stock reader of
    /// what a wake refers to: a work item is read through the WorkGraph
    /// service the server's sessions' own tools read, as the wake's target.
    fn schedule_target_adapter(
        &self,
        session_host: Arc<dyn SurfaceScheduleSessionHost>,
    ) -> SharedScheduleTargetAdapter {
        SharedScheduleTargetAdapter::new(
            self.schedule_service.clone(),
            session_host,
            mcp_schedule_mob_host(self),
        )
        .with_wake_reader(meerkat::surface::workgraph_schedule_wake_reader(
            self.workgraph_service.clone(),
            Arc::clone(&self.service),
        ))
    }

    fn schedule_owner_id(&self) -> String {
        let instance = self.instance_id.as_deref().unwrap_or("mcp");
        format!("mcp-scheduler:{}:{instance}", self.realm_id)
    }
}

fn mcp_schedule_mob_host(state: &MeerkatMcpState) -> Arc<dyn SurfaceScheduleMobHost> {
    #[cfg(feature = "mob")]
    {
        Arc::new(MobMcpScheduleHost::new(Arc::clone(&state.mob_state)))
    }

    #[cfg(not(feature = "mob"))]
    {
        let _ = state;
        Arc::new(NoopScheduleMobHost::new(
            "scheduled mob targets require the mob feature on the MCP host",
        ))
    }
}

impl Drop for MeerkatMcpState {
    fn drop(&mut self) {
        if let Ok(mut slot) = self.schedule_host.lock()
            && let Some(handle) = slot.take()
            && let Ok(runtime) = tokio::runtime::Handle::try_current()
        {
            runtime.spawn(async move {
                handle.shutdown().await;
            });
        }
    }
}

async fn deliver_scheduled_prompt(
    context: &McpScheduleContext,
    session_id: &SessionId,
    occurrence: &Occurrence,
    identity: &ScheduleDeliveryIdentity,
    dispatch: ScheduledPromptDispatch,
) -> Result<DeliveryDispatch, ScheduleDomainError> {
    // If this delivery rebuilt the session, keep its guard
    // until the input below is admitted.
    let _gate = match context.ready_session_for_delivery(session_id).await {
        Ok(gate) => gate,
        Err(unready) => {
            return unready.into_delivery(occurrence, identity, dispatch.materialized_session_id);
        }
    };
    update_peer_ingress_context(context, session_id).await?;

    let turn_metadata = meerkat_core::lifecycle::run_primitive::RuntimeTurnMetadata {
        work_authorization: None,
        handling_mode: None,
        keep_alive: None,
        skill_references: (!dispatch.skill_refs.is_empty()).then(|| {
            dispatch
                .skill_refs
                .iter()
                .map(|skill_ref| skill_ref.key().clone())
                .collect()
        }),
        turn_tool_overlay: None,
        additional_instructions: (!dispatch.additional_instructions.is_empty()).then(|| {
            dispatch
                .additional_instructions
                .iter()
                .map(
                    |body| meerkat_core::lifecycle::run_primitive::TurnInstruction {
                        kind: meerkat_core::lifecycle::run_primitive::TurnInstructionKind::Host,
                        body: body.clone(),
                    },
                )
                .collect()
        }),
        system_prompts: dispatch.system_prompt.into_iter().collect(),
        transient_turn_context: dispatch.transient_turn_context,
        transient_turn_context_appends: Vec::new(),
        request_only_context: Vec::new(),
        model: None,
        provider: None,
        self_hosted_server_id: None,
        provider_params: None,
        render_metadata: dispatch.render_metadata.clone(),
        execution_kind: None,
        peer_response_terminal_apply_intent: None,
        directed_interaction_ids: Vec::new(),
        auth_binding: None,
        transcript_identity: Default::default(),
        request_reasoning: None,
        request_reasoning_disposition: None,
        reasoning_effort: None,
    };
    let mut prompt_input = PromptInput::from_content_input(dispatch.prompt, Some(turn_metadata));
    prompt_input.header.source = InputOrigin::System;
    prompt_input.header.idempotency_key = Some(IdempotencyKey::new(
        schedule_runtime_delivery_idempotency_key(
            context.runtime_adapter.as_ref(),
            session_id,
            occurrence,
            &identity.idempotency_key,
        )
        .await?,
    ));
    prompt_input.header.correlation_id = Some(schedule_runtime_correlation_id(identity)?);

    accept_scheduled_runtime_input(
        context.runtime_adapter.as_ref(),
        session_id,
        occurrence,
        identity,
        Input::Prompt(prompt_input),
        dispatch.materialized_session_id,
        ScheduleAdmissionFence::Unfenced,
        |input| {
            context
                .runtime_adapter
                .accept_input_with_completion(session_id, input)
        },
    )
    .await
}

async fn deliver_scheduled_event(
    context: &McpScheduleContext,
    session_id: &SessionId,
    occurrence: &Occurrence,
    identity: &ScheduleDeliveryIdentity,
    dispatch: ScheduledEventDispatch,
) -> Result<DeliveryDispatch, ScheduleDomainError> {
    // If this delivery rebuilt the session, keep its guard
    // until the input below is admitted.
    let _gate = match context.ready_session_for_delivery(session_id).await {
        Ok(gate) => gate,
        Err(unready) => {
            return unready.into_delivery(occurrence, identity, dispatch.materialized_session_id);
        }
    };
    update_peer_ingress_context(context, session_id).await?;

    let input = Input::ExternalEvent(meerkat_runtime::ExternalEventInput {
        objective_id: None,
        header: InputHeader {
            ingress_context: None,
            retained_resume: None,
            authority_association: None,
            id: meerkat_core::lifecycle::InputId::new(),
            timestamp: chrono::Utc::now(),
            source: InputOrigin::External {
                source_name: format!("schedule:{}", occurrence.schedule_id),
            },
            durability: InputDurability::Durable,
            visibility: InputVisibility::default(),
            idempotency_key: Some(IdempotencyKey::new(
                schedule_runtime_delivery_idempotency_key(
                    context.runtime_adapter.as_ref(),
                    session_id,
                    occurrence,
                    &identity.idempotency_key,
                )
                .await?,
            )),
            supersession_key: None,
            correlation_id: Some(schedule_runtime_correlation_id(identity)?),
            requester: None,
        },
        event_type: dispatch.event_type,
        payload: dispatch.payload,
        blocks: None,
        handling_mode: HandlingMode::Queue,
        render_metadata: dispatch.render_metadata,
    });
    // The wake's typed facts, as a scheduled prompt's turn gets them.
    let turn_context = meerkat::surface::scheduled_turn_context(occurrence)?;
    accept_scheduled_runtime_input(
        context.runtime_adapter.as_ref(),
        session_id,
        occurrence,
        identity,
        input,
        dispatch.materialized_session_id,
        ScheduleAdmissionFence::Unfenced,
        |input| {
            context
                .runtime_adapter
                .accept_queued_external_event_with_turn_context(
                    session_id,
                    input,
                    turn_context.clone(),
                )
        },
    )
    .await
}

async fn update_peer_ingress_context(
    _context: &McpScheduleContext,
    _session_id: &SessionId,
) -> Result<(), ScheduleDomainError> {
    #[cfg(feature = "comms")]
    {
        // The keep-alive is committed metadata, read from the committed
        // snapshot while the session's durable run holds a provisional tail.
        let session = _context
            .service
            .load_committed_session_tolerating_tail(_session_id)
            .await
            .map_err(meerkat::surface::schedule_session_read_error)?
            .ok_or_else(|| {
                ScheduleDomainError::InvalidSchedule(format!("session not found: {_session_id}"))
            })?;
        let keep_alive = session
            .restored_metadata()
            .map_err(|error| ScheduleDomainError::Internal(error.to_string()))?
            .ok_or_else(|| {
                ScheduleDomainError::Internal(format!(
                    "session {_session_id} is missing session metadata"
                ))
            })?
            .keep_alive;
        _context
            .ingress_context()
            .configure_peer_ingress_exact(_session_id, keep_alive)
            .await
            .map_err(|error| {
                ScheduleDomainError::Internal(format!(
                    "failed to update exact peer ingress for {_session_id}: {error}"
                ))
            })?;
    }
    #[cfg(not(feature = "comms"))]
    let _ = (_context, _session_id);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use meerkat_core::skills::{SkillKey, SkillName, SourceUuid};

    fn sample_occurrence() -> Occurrence {
        let schedule = meerkat::Schedule::new(meerkat::CreateScheduleRequest {
            name: Some("mcp-schedule-sidecar-test".to_string()),
            description: None,
            trigger: meerkat::TriggerSpec::Once {
                due_at_utc: chrono::Utc::now(),
            },
            target: meerkat::TargetBinding::session(SessionTargetBinding::ExactSession {
                session_id: SessionId::new(),
                action: meerkat::ScheduledSessionAction::Prompt {
                    prompt: ContentInput::Text("scheduled".to_string()),
                    system_prompt: None,
                    render_metadata: None,
                    skill_refs: Vec::new(),
                    additional_instructions: Vec::new(),
                },
            }),
            misfire_policy: meerkat::MisfirePolicy::Skip,
            overlap_policy: meerkat::OverlapPolicy::SkipIfRunning,
            missing_target_policy: meerkat::MissingTargetPolicy::Skip,
            labels: Default::default(),
            planning_horizon_days: None,
            planning_horizon_occurrences: None,
        })
        .expect("schedule fixture should be valid");
        Occurrence::planned_from_schedule(
            &schedule,
            meerkat::OccurrenceOrdinal(0),
            chrono::Utc::now(),
        )
        .expect("occurrence fixture should be valid")
    }

    #[test]
    fn scheduled_resume_defers_unreadable_storage_and_keeps_archived_terminal() {
        use crate::McpResumeRefusal;
        use meerkat_core::service::SessionError;
        let occurrence = sample_occurrence();
        let identity = ScheduleDeliveryIdentity::for_occurrence(&occurrence);
        let session_id = SessionId::new();
        let delivery = |refusal| {
            ScheduledSessionUnready::from_resume_refusal(&session_id, refusal).into_delivery(
                &occurrence,
                &identity,
                None,
            )
        };
        let offline = || {
            SessionError::Store(Box::new(meerkat_runtime::RuntimeStoreError::Unavailable(
                "offline".into(),
            )))
        };
        for refusal in [
            McpResumeRefusal::RecordUnreadable(offline()),
            McpResumeRefusal::ArchiveStateUnreadable(offline()),
        ] {
            assert!(matches!(
                delivery(refusal),
                Err(ScheduleDomainError::DeliveryRepairDeferred { .. })
            ));
        }
        assert!(matches!(
            delivery(McpResumeRefusal::Archived),
            Err(ScheduleDomainError::InvalidSchedule(_))
        ));
    }

    fn materialization_spec(model: &str) -> SessionMaterializationSpec {
        SessionMaterializationSpec {
            model: model.to_string(),
            system_prompt: None,
            max_tokens: Some(128),
            provider: None,
            output_schema: None,
            structured_output_retries: None,
            provider_params: None,
            comms_name: None,
            peer_meta: None,
            labels: Default::default(),
            preload_skills: Vec::new(),
            additional_instructions: Vec::new(),
            realm_id: None,
            instance_id: None,
            backend: None,
            config_generation: None,
            keep_alive: false,
            app_context: None,
        }
    }

    fn fixture_skill_key(name: &str) -> SkillKey {
        let skill_name = SkillName::parse(name).expect("fixture skill name should be valid");
        SkillKey::new(SourceUuid::builtin(), skill_name)
    }

    #[test]
    fn materialized_preload_skills_preserves_typed_skill_keys() {
        let key = fixture_skill_key("email");

        assert_eq!(
            materialized_preload_skills(std::slice::from_ref(&key)),
            Some(vec![key])
        );
    }

    #[test]
    fn materialized_preload_skills_leaves_empty_preload_unset() {
        let preload_skills: Vec<SkillKey> = Vec::new();

        assert_eq!(materialized_preload_skills(&preload_skills), None);
    }

    /// What a wake no occurrence fired is answered for a session that is
    /// not ready, by the typed fact that says why. A stored session whose
    /// durable run is withheld from resume is answered as the deferral: an
    /// operator lifts the hold, so the wake stays owed, is asked again and
    /// does not age out. A session another runtime owner serves and a
    /// record with no session metadata are answered as a session this
    /// server does not deliver the wake to: no later pass of it mends
    /// either. A teardown in progress and a busy session are the deferral;
    /// a session the store does not hold is not found.
    #[test]
    fn a_wake_for_a_session_that_is_not_ready_is_answered_by_its_cause() {
        use meerkat_core::service::SessionError;

        let session_id = SessionId::new();
        let said = |unready: ScheduledSessionUnready| match unready.into_wake_answer() {
            Ok(WakePromptDelivery::NeverDeliveredHere { .. }) => "never delivered here",
            Ok(_) => "another answer",
            Err(ScheduleDomainError::DeliveryRepairDeferred { .. }) => "deferred",
            Err(ScheduleDomainError::InvalidSchedule(_)) => "invalid schedule",
            Err(_) => "another error",
        };
        let of_the_error =
            |error: SessionError| ScheduledSessionUnready::from_session_error(&session_id, &error);
        let of_the_load = |refusal: crate::McpResumeRefusal| {
            ScheduledSessionUnready::from_resume_refusal(&session_id, refusal)
        };
        assert_eq!(
            [
                said(of_the_error(SessionError::DurableTailHeldForRecovery {
                    id: session_id.clone(),
                })),
                said(of_the_error(SessionError::DurableTailRecoveryRefused {
                    id: session_id.clone(),
                })),
                said(of_the_error(SessionError::DurableEvidenceQuarantined {
                    id: session_id.clone(),
                })),
                said(of_the_load(crate::McpResumeRefusal::Prepare(
                    SessionError::DurableTailHeldForRecovery {
                        id: session_id.clone(),
                    },
                ))),
                said(of_the_error(SessionError::ServedElsewhere {
                    id: session_id.clone(),
                })),
                said(of_the_load(crate::McpResumeRefusal::NoSessionMetadata)),
                said(of_the_error(SessionError::runtime_teardown_in_progress(
                    "runtime stop is still in progress",
                    "runtime-of-the-row",
                    "stop",
                ))),
                said(of_the_error(SessionError::Busy {
                    id: session_id.clone(),
                })),
                said(of_the_load(crate::McpResumeRefusal::NotStored)),
            ],
            [
                "deferred",
                "deferred",
                "deferred",
                "deferred",
                "never delivered here",
                "never delivered here",
                "deferred",
                "deferred",
                "invalid schedule",
            ],
            "a durable run held for recovery, one whose recovery was refused, quarantined \
             evidence, a hold met by the resume's load, another runtime owner, a record with \
             no session metadata, a teardown in progress, a busy session, a session the store \
             does not hold"
        );
    }

    /// A planned first attempt (ordinal `ordinal`) whose target is the exact
    /// session `session_id`.
    pub(super) fn exact_session_occurrence(session_id: &SessionId, ordinal: u64) -> Occurrence {
        let schedule = meerkat::Schedule::new(meerkat::CreateScheduleRequest {
            name: Some("mcp-existing-admission".to_string()),
            description: None,
            trigger: meerkat::TriggerSpec::Interval(meerkat::IntervalTriggerSpec {
                start_at_utc: chrono::Utc::now(),
                every_seconds: 60,
                end_at_utc: None,
            }),
            target: meerkat::TargetBinding::session(SessionTargetBinding::ExactSession {
                session_id: session_id.clone(),
                action: meerkat::ScheduledSessionAction::Prompt {
                    prompt: ContentInput::Text("scheduled".to_string()),
                    system_prompt: None,
                    render_metadata: None,
                    skill_refs: Vec::new(),
                    additional_instructions: Vec::new(),
                },
            }),
            misfire_policy: meerkat::MisfirePolicy::Skip,
            overlap_policy: meerkat::OverlapPolicy::SkipIfRunning,
            missing_target_policy: meerkat::MissingTargetPolicy::MarkMisfired,
            labels: Default::default(),
            planning_horizon_days: None,
            planning_horizon_occurrences: None,
        })
        .expect("schedule fixture should be valid");
        let mut occurrence = Occurrence::planned_from_schedule(
            &schedule,
            meerkat::OccurrenceOrdinal(ordinal),
            chrono::Utc::now(),
        )
        .expect("occurrence fixture should be valid");
        occurrence.attempt_count = 1;
        occurrence
    }

    /// The runtime's durable admission under the occurrence's runtime key.
    async fn durable_admission(
        runtime_adapter: &meerkat_runtime::MeerkatMachine,
        session_id: &SessionId,
        occurrence: &Occurrence,
    ) -> Option<meerkat_core::lifecycle::InputId> {
        use meerkat_runtime::SessionServiceRuntimeExt as _;
        let identity = ScheduleDeliveryIdentity::for_occurrence(occurrence);
        let key = schedule_runtime_delivery_idempotency_key(
            runtime_adapter,
            session_id,
            occurrence,
            &identity.idempotency_key,
        )
        .await
        .expect("the runtime key");
        runtime_adapter
            .durable_input_state_by_idempotency_key(session_id, &key)
            .await
            .expect("the durable index read")
            .map(|stored| stored.state.input_id)
    }

    /// Through the MCP server's schedule host, a redelivery only finds an
    /// earlier admission: an unproven late one the runtime never admitted
    /// answers not admitted and writes nothing under its key; an admitted
    /// one replays the earlier input (deduplicated, the same input); an
    /// admitted one the runtime does not know ends delivery_failed with
    /// nothing admitted. The adapter's scope witness stops a debug build if
    /// the host admits without reading the redelivery scope.
    #[tokio::test]
    async fn the_mcp_host_redelivers_only_an_existing_admission() {
        use meerkat::{ExistingDelivery, ExistingDeliveryAnswer, ScheduleTargetDelivery as _};
        let store: Arc<dyn meerkat::SessionStore> = Arc::new(meerkat::MemoryStore::new());
        let state = MeerkatMcpState::new_with_store(store).await;
        let context = McpScheduleContext::from_state(&state).with_deterministic_test_client();
        let runtime_adapter = Arc::clone(&context.runtime_adapter);
        let session_id = context
            .materialize_scheduled_session(
                &sample_occurrence(),
                &materialization_spec("mock-scheduled-materialization"),
            )
            .await
            .expect("scheduled materialization");
        let host = McpScheduleTargetAdapter::new(context);
        assert!(host.decides_existing_admission());
        let adapter = SharedScheduleTargetAdapter::new(
            state.schedule_service.clone(),
            Arc::new(host),
            Arc::new(meerkat::surface::NoopScheduleMobHost::new(
                "mob targets unused here",
            )),
        );

        let late = exact_session_occurrence(&session_id, 0);
        let answer = adapter
            .deliver_existing_occurrence(
                &late,
                &ScheduleDeliveryIdentity::for_occurrence(&late),
                ExistingDelivery::UnprovenLate,
            )
            .await
            .expect("the unproven late redelivery answers");
        assert!(
            matches!(answer, ExistingDeliveryAnswer::NotAdmittedPastDeadline),
            "{answer:?}"
        );
        assert_eq!(
            durable_admission(&runtime_adapter, &session_id, &late).await,
            None,
            "nothing is admitted under the late occurrence's key"
        );

        let first = exact_session_occurrence(&session_id, 1);
        let first_identity = ScheduleDeliveryIdentity::for_occurrence(&first);
        let dispatch = adapter
            .deliver_occurrence(&first, &first_identity)
            .await
            .expect("the ordinary delivery admits the input");
        assert_eq!(
            format!("{:?}", dispatch.receipt.runtime_outcome),
            "Some(AdmissionAccepted)"
        );
        let admitted = durable_admission(&runtime_adapter, &session_id, &first)
            .await
            .expect("the ordinary delivery's input is indexed under its key");
        let answer = adapter
            .deliver_existing_occurrence(&first, &first_identity, ExistingDelivery::Admitted)
            .await
            .expect("the admitted redelivery answers");
        assert!(
            matches!(answer, ExistingDeliveryAnswer::Dispatch(_)),
            "an admitted redelivery answers with a dispatch: {answer:?}"
        );
        let ExistingDeliveryAnswer::Dispatch(replay) = answer else {
            return;
        };
        assert_eq!(
            format!("{:?}", replay.receipt.runtime_outcome),
            "Some(AdmissionDeduplicated)",
            "the redelivery replays the earlier input"
        );
        assert_eq!(
            durable_admission(&runtime_adapter, &session_id, &first).await,
            Some(admitted),
            "the key still names the earlier input"
        );

        let gone = exact_session_occurrence(&session_id, 2);
        let answer = adapter
            .deliver_existing_occurrence(
                &gone,
                &ScheduleDeliveryIdentity::for_occurrence(&gone),
                ExistingDelivery::Admitted,
            )
            .await
            .expect("the admitted redelivery answers");
        assert!(
            matches!(answer, ExistingDeliveryAnswer::Dispatch(_)),
            "an admitted redelivery answers with a dispatch: {answer:?}"
        );
        let ExistingDeliveryAnswer::Dispatch(failed) = answer else {
            return;
        };
        let terminal = failed.completion.await.expect("the failure terminal");
        assert_eq!(terminal.phase, meerkat::OccurrencePhase::DeliveryFailed);
        assert!(
            terminal
                .detail
                .as_deref()
                .is_some_and(|detail| detail.contains("no longer known to the runtime")),
            "{:?}",
            terminal.detail
        );
        assert_eq!(
            durable_admission(&runtime_adapter, &session_id, &gone).await,
            None,
            "nothing is admitted for an input the runtime does not know"
        );
    }

    /// A session host that keeps the request-only context of each
    /// scheduled prompt it is handed and lets the host it wraps do
    /// everything else, the delivery included.
    struct KeepingWakeContexts<H> {
        host: H,
        contexts: Arc<std::sync::Mutex<Vec<Option<String>>>>,
    }

    #[async_trait]
    impl<H: SurfaceScheduleSessionHost> SurfaceScheduleSessionHost for KeepingWakeContexts<H> {
        async fn probe_session_target(
            &self,
            binding: &SessionTargetBinding,
        ) -> Result<TargetProbeOutcome, ScheduleDomainError> {
            self.host.probe_session_target(binding).await
        }

        async fn probe_identity_target(
            &self,
            binding: &IdentityTargetBinding,
        ) -> Result<TargetProbeOutcome, ScheduleDomainError> {
            self.host.probe_identity_target(binding).await
        }

        async fn resolve_identity_target(
            &self,
            binding: &IdentityTargetBinding,
        ) -> Result<Option<SessionId>, ScheduleDomainError> {
            self.host.resolve_identity_target(binding).await
        }

        async fn recover_session_target_identity(
            &self,
            binding: &SessionTargetBinding,
        ) -> Result<Option<IdentityTargetBinding>, ScheduleDomainError> {
            self.host.recover_session_target_identity(binding).await
        }

        async fn materialize_session(
            &self,
            occurrence: &Occurrence,
            create: &SessionMaterializationSpec,
        ) -> Result<SessionId, ScheduleDomainError> {
            self.host.materialize_session(occurrence, create).await
        }

        fn decides_existing_admission(&self) -> bool {
            self.host.decides_existing_admission()
        }

        async fn deliver_prompt(
            &self,
            session_id: &SessionId,
            occurrence: &Occurrence,
            identity: &ScheduleDeliveryIdentity,
            dispatch: ScheduledPromptDispatch,
        ) -> Result<DeliveryDispatch, ScheduleDomainError> {
            self.contexts.lock().expect("contexts lock").push(
                dispatch
                    .transient_turn_context
                    .as_ref()
                    .map(|context| context.as_str().to_string()),
            );
            self.host
                .deliver_prompt(session_id, occurrence, identity, dispatch)
                .await
        }

        async fn deliver_event(
            &self,
            session_id: &SessionId,
            occurrence: &Occurrence,
            identity: &ScheduleDeliveryIdentity,
            dispatch: ScheduledEventDispatch,
        ) -> Result<DeliveryDispatch, ScheduleDomainError> {
            self.host
                .deliver_event(session_id, occurrence, identity, dispatch)
                .await
        }

        async fn deliver_wake_prompt(
            &self,
            session_id: &SessionId,
            identity: &ScheduleDeliveryIdentity,
            dispatch: ScheduledPromptDispatch,
        ) -> Result<meerkat::surface::WakePromptDelivery, ScheduleDomainError> {
            self.host
                .deliver_wake_prompt(session_id, identity, dispatch)
                .await
        }

        async fn make_wake_target_live(
            &self,
            session_id: &SessionId,
        ) -> Result<(), ScheduleDomainError> {
            self.host.make_wake_target_live(session_id).await
        }
    }

    /// The MCP server's schedule host reads the work item a wake refers to
    /// as the wake's target. A session that is live in the server is
    /// handed the item as its own `workgraph_get` answers it, through the
    /// adapter the server composes and the server's own session host. A
    /// session the server only stores is made live by the step the
    /// server's own delivery runs, and is handed the item the same way.
    #[tokio::test]
    async fn the_mcp_host_reads_a_work_item_for_a_live_target_and_for_a_stored_one() {
        use meerkat::ScheduleTargetDelivery as _;
        let store: Arc<dyn meerkat::SessionStore> = Arc::new(meerkat::MemoryStore::new());
        let runtime_store: Arc<dyn meerkat_runtime::RuntimeStore> =
            Arc::new(meerkat_runtime::InMemoryRuntimeStore::new());
        // The server holds a model of its own: the stored arm below
        // rebuilds the session from its record and binds that model.
        let state = MeerkatMcpState::new_with_store_options_and_llm(
            store,
            runtime_store,
            None,
            Some(Arc::new(meerkat_client::TestClient::default()) as Arc<dyn meerkat::LlmClient>),
        )
        .await;
        let context = McpScheduleContext::from_state(&state).with_deterministic_test_client();
        let service = Arc::clone(&context.service);
        let session_id = context
            .materialize_scheduled_session(
                &sample_occurrence(),
                &materialization_spec("claude-sonnet-4-5"),
            )
            .await
            .expect("scheduled materialization");
        let created = meerkat::handle_unscoped_workgraph_tools_call(
            &state.workgraph_service,
            "workgraph_create",
            &serde_json::json!({ "title": "the item a wake refers to" }),
        )
        .await
        .expect("the item is created");
        let id = created["item"]["id"].as_str().expect("the item's id");
        let own_read = meerkat::handle_unscoped_workgraph_tools_call(
            &state.workgraph_service,
            "workgraph_get",
            &serde_json::json!({ "id": id }),
        )
        .await
        .expect("the item is read")
        .to_string();

        let schedule = state
            .schedule_service
            .create_with_options(
                meerkat::CreateScheduleRequest {
                    name: Some("mcp-wake-reads-the-item".to_string()),
                    description: None,
                    trigger: meerkat::TriggerSpec::Interval(meerkat::IntervalTriggerSpec {
                        start_at_utc: chrono::Utc::now(),
                        every_seconds: 60,
                        end_at_utc: None,
                    }),
                    target: meerkat::TargetBinding::session(SessionTargetBinding::ExactSession {
                        session_id: session_id.clone(),
                        action: meerkat::ScheduledSessionAction::Prompt {
                            prompt: ContentInput::Text("look at the item".to_string()),
                            system_prompt: None,
                            render_metadata: None,
                            skill_refs: Vec::new(),
                            additional_instructions: Vec::new(),
                        },
                    }),
                    misfire_policy: meerkat::MisfirePolicy::Skip,
                    overlap_policy: meerkat::OverlapPolicy::AllowConcurrent,
                    missing_target_policy: meerkat::MissingTargetPolicy::Skip,
                    labels: Default::default(),
                    planning_horizon_days: Some(1),
                    planning_horizon_occurrences: Some(2),
                },
                &meerkat::ScheduleDefinitionOptions::default()
                    .with_read_at_wake(vec![meerkat::ScheduleWakeReference::work_item(id)]),
            )
            .await
            .expect("schedule create");
        let mut occurrences = state
            .schedule_service
            .list_occurrences(&schedule.schedule_id)
            .await
            .expect("list occurrences");
        occurrences.sort_by_key(|occurrence| occurrence.due_at_utc);
        assert_eq!(occurrences.len(), 2, "the create planned two occurrences");

        let contexts = Arc::new(std::sync::Mutex::new(Vec::new()));
        let adapter = state.schedule_target_adapter(Arc::new(KeepingWakeContexts {
            host: McpScheduleTargetAdapter::new(context),
            contexts: Arc::clone(&contexts),
        }));

        let identity = ScheduleDeliveryIdentity::for_occurrence(&occurrences[0]);
        let dispatch = adapter
            .deliver_occurrence(&occurrences[0], &identity)
            .await
            .expect("the wake is delivered to the live session");
        dispatch.completion.await.expect("delivery completion");
        let live = contexts.lock().expect("contexts lock")[0]
            .clone()
            .expect("a fired occurrence carries the host's context for the turn");
        assert!(
            live.contains(r#""outcome":"current""#),
            "the item was read for the live session: {live}"
        );
        assert!(
            live.ends_with(&own_read),
            "the turn is handed the item as the session's own read answers it: {live}"
        );

        service
            .discard_live_session(&session_id)
            .await
            .expect("the session is stored and no longer live");
        assert!(
            !service
                .has_live_session(&session_id)
                .await
                .expect("read the session's liveness"),
            "the server holds the session as a stored record only"
        );
        // The server's session host makes the stored session live for the
        // read, by the step its delivery runs. While the runtime of the
        // actor the row discarded is still being torn down that step
        // refuses for now, as it does for a delivery: the row asks again
        // until the session is taken.
        let host = McpScheduleTargetAdapter::new(McpScheduleContext::from_state(&state));
        tokio::time::timeout(std::time::Duration::from_secs(30), async {
            while host.make_wake_target_live(&session_id).await.is_err() {
                tokio::time::sleep(std::time::Duration::from_millis(25)).await;
            }
        })
        .await
        .expect("the stored session is made live for the read");
        assert!(
            service
                .has_live_session(&session_id)
                .await
                .expect("read the session's liveness"),
            "the session host made the stored session live"
        );
        let identity = ScheduleDeliveryIdentity::for_occurrence(&occurrences[1]);
        let dispatch = adapter
            .deliver_occurrence(&occurrences[1], &identity)
            .await
            .expect("the wake is delivered to the session the server only stored");
        dispatch.completion.await.expect("delivery completion");
        let stored = contexts.lock().expect("contexts lock")[1]
            .clone()
            .expect("a fired occurrence carries the host's context for the turn");
        assert!(
            stored.contains(r#""outcome":"current""#),
            "the item was read for the stored session the server made live: {stored}"
        );
        assert!(
            stored.ends_with(&own_read),
            "the turn is handed the item as the session's own read answers it: {stored}"
        );
    }

    /// A rebuild whose claim of the session the runtime refuses because a
    /// teardown of the session's runtime is still in progress leaves the
    /// due delivery owed: the fact is read from the variant of the
    /// runtime's bindings error, the tool error keeps the words this step
    /// has always answered, and the occurrence ends as the typed deferral,
    /// as it does for a claim another materialization holds. A refused
    /// preparation that carries no typed fact stays an internal failure of
    /// the delivery, whatever its text says.
    #[test]
    fn a_claim_refused_for_a_teardown_in_progress_leaves_the_delivery_owed() {
        let session_id = SessionId::new();
        let occurrence = sample_occurrence();
        let identity = ScheduleDeliveryIdentity::for_occurrence(&occurrence);
        let teardown_text =
            format!("Unregister teardown is still in progress for runtime rt:session:{session_id}");

        let typed = crate::materialization_claim_refusal(
            &session_id,
            meerkat_runtime::RuntimeBindingsError::TeardownInProgress(
                session_id.clone(),
                meerkat_core::service::SessionError::runtime_teardown_in_progress(
                    teardown_text.clone(),
                    format!("rt:session:{session_id}"),
                    "unregister",
                ),
            ),
        );
        assert!(
            matches!(
                typed.refusal,
                Some(crate::McpActorMaterializationRefusal::TeardownInProgress)
            ),
            "the teardown in progress is read from the variant: {:?}",
            typed.refusal
        );
        assert_eq!(
            typed.tool_error.message,
            format!(
                "failed to prepare exact actor materialization for {session_id}: failed to prepare runtime bindings for session {session_id}: {teardown_text}"
            ),
            "the tool error keeps its words"
        );
        let owed = ScheduledSessionUnready::from_materialization_error(&session_id, typed)
            .into_delivery(&occurrence, &identity, None)
            .map(|_| ());
        assert!(
            matches!(
                owed,
                Err(ScheduleDomainError::DeliveryRepairDeferred { .. })
            ),
            "the occurrence stays owed: {owed:?}"
        );

        // The same words with no typed fact: nothing is read from text.
        let untyped = crate::materialization_claim_refusal(
            &session_id,
            meerkat_runtime::RuntimeBindingsError::PrepareFailed(session_id.clone(), teardown_text),
        );
        assert!(
            untyped.refusal.is_none(),
            "a text-only preparation failure carries no typed fact: {:?}",
            untyped.refusal
        );
        let failed = ScheduledSessionUnready::from_materialization_error(&session_id, untyped)
            .into_delivery(&occurrence, &identity, None)
            .map(|_| ());
        assert!(
            matches!(failed, Err(ScheduleDomainError::Internal(_))),
            "a refusal with no typed fact is an internal failure of the delivery: {failed:?}"
        );
    }

    #[tokio::test]
    async fn scheduled_actor_missing_redrive_uses_shared_resume_seam() {
        let store: Arc<dyn meerkat::SessionStore> = Arc::new(meerkat::MemoryStore::new());
        let state = MeerkatMcpState::new_with_store(store).await;
        let context = McpScheduleContext::from_state(&state).with_deterministic_test_client();
        let occurrence = sample_occurrence();
        let create = materialization_spec("mock-scheduled-materialization");

        let first = context
            .materialize_scheduled_session(&occurrence, &create)
            .await
            .expect("first scheduled materialization should succeed");
        let ingress = context.ingress_context();
        let first_router = ingress
            .logical_router(&first)
            .await
            .expect("first materialization publishes a logical router");
        let first_witness = ingress
            .current_attachment_witness(&first)
            .await
            .expect("first materialization publishes an exact attachment");
        assert_eq!(
            context
                .materialize_scheduled_session(&occurrence, &create)
                .await
                .expect("live exact redrive should reuse its existing incarnation"),
            first,
        );
        context
            .service
            .discard_live_session(&first)
            .await
            .expect("open actor-missing exact-sidecar redrive window");

        let redriven = context
            .materialize_scheduled_session(&occurrence, &create)
            .await
            .expect("durable scheduling may wake its target through the shared resume seam");
        assert_eq!(redriven, first);
        assert!(Arc::ptr_eq(
            &first_router,
            &ingress
                .logical_router(&first)
                .await
                .expect("autonomous resume preserves logical config"),
        ));
        let replacement_witness = ingress
            .current_attachment_witness(&first)
            .await
            .expect("autonomous resume publishes an exact replacement attachment");
        assert_ne!(
            replacement_witness, first_witness,
            "redrive must mint a new exact incarnation rather than reuse stale attachment A"
        );
        assert!(
            context
                .service
                .has_live_session(&first)
                .await
                .expect("live actor lookup"),
            "the shared resume seam reconstructs the missing actor"
        );
    }

    #[tokio::test]
    async fn cold_scheduled_redrive_recovers_and_preserves_authoritative_transcript() {
        let store: Arc<dyn meerkat::SessionStore> = Arc::new(meerkat::MemoryStore::new());
        let state = MeerkatMcpState::new_with_store(store).await;
        let context = McpScheduleContext::from_state(&state).with_deterministic_test_client();
        let occurrence = sample_occurrence();
        let create = materialization_spec("mock-scheduled-materialization");
        let session_id = context
            .materialize_scheduled_session(&occurrence, &create)
            .await
            .expect("first scheduled materialization should succeed");
        let ingress = context.ingress_context();
        context
            .service
            .append_external_user_content(
                &session_id,
                ContentInput::Text("durable redrive marker".to_string()),
            )
            .await
            .expect("non-LLM marker append should persist");
        let before = context
            .service
            .load_authoritative_session(&session_id)
            .await
            .expect("load authoritative transcript before redrive")
            .expect("scheduled session remains authoritative")
            .messages()
            .to_vec();
        assert!(
            !before.is_empty(),
            "marker prompt must persist transcript state"
        );

        ingress
            .clear_session(&session_id)
            .await
            .expect("open cold redrive window");
        let redriven = context
            .materialize_scheduled_session(&occurrence, &create)
            .await
            .expect("durable scheduling may reconstruct a cold target through shared resume");
        assert_eq!(redriven, session_id);
        let after = context
            .service
            .load_authoritative_session(&session_id)
            .await
            .expect("load authoritative transcript after redrive")
            .expect("redriven session remains authoritative")
            .messages()
            .to_vec();
        assert_eq!(before, after, "cold redrive must preserve transcript state");
        assert!(ingress.logical_router(&session_id).await.is_some());
        assert!(
            ingress
                .current_attachment_witness(&session_id)
                .await
                .is_some()
        );
    }

    /// A scheduled session in a child realm is seeded with the server its
    /// parent realm installed (the composed chain, not the head document
    /// alone), and an unreadable chain fails instead of seeding nothing.
    #[tokio::test]
    async fn scheduled_realm_mcp_servers_compose_the_realm_chain() {
        use meerkat_core::connection::RealmId;

        let temp = tempfile::tempdir().expect("temp dir");
        let source = Arc::new(meerkat_store::FilesystemRealmConfigSource::new(
            temp.path().join("realms"),
            temp.path().join("home/.rkat/config.toml"),
            meerkat_models::canonical(),
        ));
        let parent = RealmId::parse("parent").expect("realm id");
        let child = RealmId::parse("child").expect("realm id");
        let child_doc = source.config_doc_path(&child);
        for (path, content) in [
            (
                source.config_doc_path(&parent),
                "[realm.parent]\n\n[[tools.mcp_servers]]\nname = \"installed\"\ncommand = \"sentinel\"\n",
            ),
            (child_doc.clone(), "[realm.child]\nparent = \"parent\"\n"),
        ] {
            tokio::fs::create_dir_all(path.parent().expect("realm dir"))
                .await
                .expect("create realm dir");
            tokio::fs::write(&path, content)
                .await
                .expect("write realm doc");
        }
        let runtime = meerkat_core::ConfigRuntime::new(
            Arc::new(meerkat_core::FileConfigStore::new(
                child_doc.clone(),
                meerkat_models::canonical(),
            )),
            temp.path().join("config_state.json"),
        );
        let realm_source: Arc<dyn meerkat_core::RealmConfigSource> = source.clone();

        let servers = scheduled_realm_mcp_servers(&runtime, &realm_source, &child)
            .await
            .expect("compose the child realm's servers");
        assert_eq!(
            servers
                .iter()
                .map(|server| server.name.as_str())
                .collect::<Vec<_>>(),
            vec!["installed"]
        );

        // Composition walks only up the chain: a server the child installs
        // is the child's, and the parent never sees it.
        tokio::fs::write(
            &child_doc,
            "[realm.child]\nparent = \"parent\"\n\n\
             [[tools.mcp_servers]]\nname = \"child-only\"\ncommand = \"child-tool\"\n",
        )
        .await
        .expect("write child doc");
        let child_servers = scheduled_realm_mcp_servers(&runtime, &realm_source, &child)
            .await
            .expect("compose the child realm's servers");
        assert_eq!(
            child_servers
                .iter()
                .map(|server| server.name.as_str())
                .collect::<Vec<_>>(),
            vec!["installed", "child-only"]
        );
        let parent_runtime = meerkat_core::ConfigRuntime::new(
            Arc::new(meerkat_core::FileConfigStore::new(
                source.config_doc_path(&parent),
                meerkat_models::canonical(),
            )),
            temp.path().join("parent_config_state.json"),
        );
        let parent_servers = scheduled_realm_mcp_servers(&parent_runtime, &realm_source, &parent)
            .await
            .expect("compose the parent realm's servers");
        assert_eq!(
            parent_servers
                .iter()
                .map(|server| server.name.as_str())
                .collect::<Vec<_>>(),
            vec!["installed"],
            "the parent never sees its child's servers"
        );

        tokio::fs::write(source.config_doc_path(&parent), "[tools\n")
            .await
            .expect("break the parent doc");
        assert!(
            scheduled_realm_mcp_servers(&runtime, &realm_source, &child)
                .await
                .is_err(),
            "an unreadable chain must fail, not seed an empty set"
        );
    }

    /// A scheduled fire into a session whose durable run holds after a round
    /// commit reads the session's committed document, not the run's
    /// provisional tail: its owner identity at once, and its body for the
    /// materialized-session reuse and its keep-alive, which wait for the
    /// run's turn boundary (the live actor's lease). The WholeBlob twin is the
    /// oracle.
    async fn mcp_schedule_fire_into_a_running_session(head_canonical: bool) {
        use crate::tests::committed_reads_tests::{McpHeldRun, mid_run};

        let occurrence = sample_occurrence();
        let held =
            McpHeldRun::start_with_id(head_canonical, occurrence.materialized_session_id()).await;
        let context = McpScheduleContext::from_state(&held.state);
        let adapter = McpScheduleTargetAdapter::new(context.clone());
        let binding = SessionTargetBinding::ResumableSession {
            session_id: held.session_id.clone(),
            action: meerkat::ScheduledSessionAction::Prompt {
                prompt: ContentInput::Text("scheduled".to_string()),
                system_prompt: None,
                render_metadata: None,
                skill_refs: Vec::new(),
                additional_instructions: Vec::new(),
            },
        };
        let probe = mid_run(adapter.probe_session_target(&binding)).await;
        assert!(
            matches!(probe, Ok(TargetProbeOutcome::Busy { .. })),
            "the running session probes busy: {probe:?}"
        );
        let identity = mid_run(adapter.recover_session_target_identity(&binding)).await;
        assert!(
            matches!(identity, Ok(None)),
            "an ordinary session's owner identity reads from its committed metadata: {identity:?}"
        );
        let session_id = held.session_id.clone();
        let ((materialized, ingress), answered_mid_run) = held
            .across(async move {
                let materialized = context
                    .materialize_scheduled_session(&occurrence, &materialization_spec("mock-model"))
                    .await;
                let ingress = update_peer_ingress_context(&context, &session_id).await;
                (materialized, ingress)
            })
            .await;
        assert!(
            !answered_mid_run,
            "the reuse waits for the running run's turn boundary: {materialized:?}"
        );
        assert_eq!(
            materialized.as_ref().ok(),
            Some(&held.session_id),
            "the occurrence reuses its running session: {materialized:?}"
        );
        assert!(
            ingress.is_ok(),
            "the peer ingress reads the committed keep-alive: {ingress:?}"
        );
        held.completes().await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn mcp_schedule_fire_into_a_running_session_head_canonical() {
        mcp_schedule_fire_into_a_running_session(true).await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn mcp_schedule_fire_into_a_running_session_whole_blob() {
        mcp_schedule_fire_into_a_running_session(false).await;
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
#[path = "schedule_host_wait_rows.rs"]
mod wait_rows;
