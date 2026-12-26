use std::sync::Arc;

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
    AgentBuildConfig, DeliveryDispatch, IdentityTargetBinding, Occurrence,
    ScheduleDeliveryIdentity, ScheduleDomainError, SessionMaterializationSpec, SessionService,
    SessionTargetBinding, TargetProbeOutcome,
};
use meerkat_contracts::SkillsParams;
use meerkat_core::service::{
    CreateSessionRequest as SvcCreateSessionRequest, DeferredPromptPolicy, InitialTurnPolicy,
    SessionError,
};
use meerkat_core::{ContentInput, SessionId};
#[cfg(feature = "mob")]
use meerkat_mob_mcp::MobMcpScheduleHost;
use meerkat_runtime::{
    IdempotencyKey, Input, InputDurability, InputHeader, InputOrigin, InputVisibility, PromptInput,
};
use tokio::sync::Mutex;

use crate::{AppState, RestRuntimeExecutorContext};

fn materialized_preload_skills(
    preload_skills: &[meerkat_core::skills::SkillKey],
) -> Option<Vec<meerkat_core::skills::SkillKey>> {
    (!preload_skills.is_empty()).then(|| preload_skills.to_vec())
}

#[derive(Default)]
pub struct ScheduleHostState {
    inner: Mutex<Option<meerkat::surface::ScheduleHostHandle>>,
}

/// What the schedule host needs of its REST host. It holds no [`AppState`]:
/// the state owns this host's handle, whose drop stops the host, so a copy of
/// the state inside the host's task would keep the host alive for ever.
#[derive(Clone)]
struct RestScheduleContext {
    runtime: RestRuntimeExecutorContext,
    /// The host's per-session registration locks, shared with its HTTP doors.
    runtime_registration_locks: crate::RestRuntimeRegistrationLocks,
}

/// The per-session registration lock a delivery holds from the preparation
/// that made a stored session live until its input is admitted, as the HTTP
/// doors hold it from their preparation through their accept. The guard is
/// dropped before the lease, which evicts the lock's entry once it is the
/// last holder.
struct HeldRegistrationLock {
    _guard: tokio::sync::OwnedMutexGuard<()>,
    _lease: crate::RestRuntimeRegistrationLockLease,
}

/// Why the session of a due delivery is not ready for it.
enum ScheduledSessionUnready {
    /// This host does not make the stored session live, and no later pass
    /// of it mends that by itself: another runtime owner serves the session.
    /// The delivery fails as a target that could not be materialized, with
    /// the reason in words, and no input is admitted.
    NotMadeLive { detail: String },
    /// This host does not make the stored session live while its durable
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
    /// ready: nothing was admitted. A cause no later pass of this host
    /// mends (another runtime owner serves the session, and that owner's
    /// host delivers the wake) is answered as a session this host does not
    /// deliver the wake to, with the reason in words: the wait is told, and
    /// the wake ends as undeliverable once the wait's deadline plus its
    /// fixed age has passed, unless the owner let go of the session before.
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
    /// cannot be readied for it: this host's refusal to make the session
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

    /// A session error of the admission reserve or of the preparation, by
    /// its typed class alone. An error with no typed class (a session cap
    /// that is reached is one) stays an internal failure of the delivery.
    fn from_session_error(session_id: &SessionId, error: &SessionError) -> Self {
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
                    "session {session_id} is served by another runtime owner on this realm: this host makes no second live copy of it for a scheduled delivery"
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
            _ => Self::Failed(ScheduleDomainError::Internal(format!(
                "failed to make the stored session {session_id} live for a scheduled delivery: {error}"
            ))),
        }
    }

    /// A refusal of the preparation the HTTP doors share. A session the
    /// store no longer holds, or holds archived, is not found, as the
    /// presence check before the preparation answers it.
    fn from_attach_error(
        session_id: &SessionId,
        error: meerkat_runtime::RuntimeDriverError,
    ) -> Self {
        if matches!(
            error,
            meerkat_runtime::RuntimeDriverError::NotReady {
                state: meerkat_runtime::RuntimeState::Destroyed
                    | meerkat_runtime::RuntimeState::Retired
            }
        ) {
            return Self::Failed(ScheduleDomainError::InvalidSchedule(format!(
                "session not found: {session_id}"
            )));
        }
        Self::from_session_error(
            session_id,
            &crate::runtime_driver_error_to_session_error(error),
        )
    }
}

impl RestScheduleContext {
    fn from_state(state: &AppState) -> Self {
        Self {
            runtime: state.runtime_executor_context(),
            runtime_registration_locks: Arc::clone(&state.runtime_registration_locks),
        }
    }

    /// Ready the session of a due delivery for its input.
    ///
    /// A session with a live actor in this host is registered with this
    /// host's runtime, as before. A session this host only stores is made
    /// live first, through the one preparation the HTTP doors go through
    /// ([`crate::prepare_rest_session_runtime_executor_locked`]): the live
    /// check, the hosting claim, the cold attach, and the actor created
    /// before its executor is attached. Nothing is authored for it: the due
    /// delivery's input is admitted afterwards by the caller, and is the only
    /// thing that is. The returned lock, where one is returned, is held by
    /// the caller until that input is admitted.
    async fn ready_session_for_delivery(
        &self,
        session_id: &SessionId,
    ) -> Result<Option<HeldRegistrationLock>, ScheduledSessionUnready> {
        self.ensure_session_target_exists(session_id).await?;

        let mut live = self
            .runtime
            .session_service
            .has_live_session(session_id)
            .await
            .map_err(|error| {
                ScheduleDomainError::Internal(format!(
                    "failed to read whether session {session_id} is live: {error}"
                ))
            })?;

        // A scheduled delivery to a dormant mob member's session wakes the
        // member through its owner, as a host delivery does, instead of
        // registering this host's own executor for a session the mob owns.
        // The owner is asked whenever the session has no live actor, also
        // where this host's runtime still holds it, and, as before, whenever
        // the runtime does not hold it: a session an owner in this process
        // holds is its owner's to make live, never this host's.
        if !live
            || !self
                .runtime
                .runtime_adapter
                .contains_session(session_id)
                .await
        {
            match meerkat_core::session_owner_wake::SessionOwnerWakeRegistry::global()
                .wake(session_id)
                .await
            {
                Some(Err(error)) => {
                    // A retryable refusal (`SessionError::Busy`) admitted
                    // nothing: the occurrence stays reclaimable and is
                    // redriven with the same identity. A final one fails the
                    // delivery.
                    let detail = format!(
                        "the member owning session {session_id} could not be woken: {error}"
                    );
                    return Err(
                        if matches!(error, meerkat_core::service::SessionError::Busy { .. }) {
                            ScheduleDomainError::DeliveryRepairDeferred { detail }
                        } else {
                            ScheduleDomainError::Internal(detail)
                        }
                        .into(),
                    );
                }
                // Its owner holds the member live and ready.
                Some(Ok(meerkat_core::session_owner_wake::SessionOwnerWakeOutcome::Ready)) => {
                    live = true;
                }
                // No owner in this process holds the session (or the entry
                // was stale): it is readied as an unowned session, as the
                // session service's own cold attach reads the same answers.
                Some(Ok(_)) | None => {}
            }
        }
        if live {
            crate::ensure_rest_session_runtime_executor_over(&self.runtime, session_id)
                .await
                .map_err(|error| ScheduleDomainError::Internal(error.to_string()))?;
            return Ok(None);
        }
        self.make_stored_session_live(session_id).await.map(Some)
    }

    /// Make a session this host only stores live for a due delivery, as the
    /// wakeful webhook door makes one live for its input: the session's turn
    /// admission is reserved and registered, and the shared preparation runs
    /// under the per-session registration lock. The admission is registered
    /// under an id of its own: the preparation takes it for the cold attach
    /// within this call, and what it did not take (another door made the
    /// session live first) is dropped before this returns, so no apply looks
    /// it up.
    async fn make_stored_session_live(
        &self,
        session_id: &SessionId,
    ) -> Result<HeldRegistrationLock, ScheduledSessionUnready> {
        let admission = self
            .runtime
            .session_service
            .reserve_runtime_turn_admission(session_id)
            .await
            .map_err(|error| ScheduledSessionUnready::from_session_error(session_id, &error))?;
        let attach_id = meerkat_core::lifecycle::InputId::new();
        crate::insert_rest_runtime_pre_admission(
            &self.runtime.runtime_pre_admissions,
            session_id.clone(),
            attach_id.clone(),
            admission,
        )
        .await
        .map_err(|error| ScheduledSessionUnready::from_session_error(session_id, &error))?;
        // A delivery whose future is dropped while the admission is
        // registered (the host is stopped while this waits for the
        // registration lock) leaves no registered admission behind: the
        // guard the HTTP doors arm for theirs releases it.
        let registration = crate::RestRuntimePreAdmissionRegistration::new(
            Arc::clone(&self.runtime.runtime_pre_admissions),
            session_id.clone(),
            attach_id.clone(),
        );

        let lease = crate::rest_runtime_registration_lock_over(
            &self.runtime_registration_locks,
            session_id,
        );
        let guard = Arc::clone(&lease.lock).lock_owned().await;
        let held = HeldRegistrationLock {
            _guard: guard,
            _lease: lease,
        };
        let runtime_was_registered = self
            .runtime
            .runtime_adapter
            .contains_session(session_id)
            .await;
        let prepared = crate::prepare_rest_session_runtime_executor_over_locked(
            &self.runtime,
            session_id,
            &attach_id,
        )
        .await;
        crate::discard_rest_runtime_pre_admission(
            &self.runtime.runtime_pre_admissions,
            session_id,
            &attach_id,
        )
        .await;
        registration.disarm();
        let Err(error) = prepared else {
            return Ok(held);
        };
        // A refused preparation leaves no registration of its own behind, as
        // at the HTTP doors.
        if let Err(cleanup) = crate::unregister_rest_runtime_if_new_idle_over_locked(
            &self.runtime,
            session_id,
            runtime_was_registered,
        )
        .await
        {
            return Err(ScheduleDomainError::Internal(format!(
                "failed to make the stored session {session_id} live for a scheduled delivery: {error}; additionally failed to unregister its newly prepared runtime: {cleanup}"
            ))
            .into());
        }
        Err(match error {
            crate::RestAttachError::Runtime(error) => {
                ScheduledSessionUnready::from_attach_error(session_id, error)
            }
            crate::RestAttachError::Restore(error) => {
                ScheduledSessionUnready::from_session_error(session_id, &error)
            }
        })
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
        match self.runtime.session_service.read(session_id).await {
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
        match self.runtime.session_service.read(session_id).await {
            Ok(_) => Ok(()),
            Err(meerkat_core::service::SessionError::NotFound { .. }) => Err(
                ScheduleDomainError::InvalidSchedule(format!("session not found: {session_id}")),
            ),
            Err(error) => Err(ScheduleDomainError::Internal(format!(
                "failed to read session target {session_id}: {error}"
            ))),
        }
    }

    async fn materialize_scheduled_session(
        &self,
        occurrence: &Occurrence,
        create: &SessionMaterializationSpec,
    ) -> Result<SessionId, ScheduleDomainError> {
        let session_id = occurrence.materialized_session_id();
        match self.runtime.session_service.read(&session_id).await {
            Ok(_) => return Ok(session_id),
            Err(meerkat_core::service::SessionError::NotFound { .. }) => {}
            Err(error) => {
                return Err(ScheduleDomainError::Internal(format!(
                    "failed to inspect materialized session {session_id}: {error}"
                )));
            }
        }
        // Body-free: a session another owner runs, or one whose run left a
        // provisional tail, still answers presence and archive state.
        match crate::committed_source_archived(&self.runtime.session_service, &session_id)
            .await
            .map_err(|error| ScheduleDomainError::Internal(error.to_string()))?
        {
            Some(true) => {
                return Err(ScheduleDomainError::InvalidSchedule(format!(
                    "materialized session is archived: {session_id}"
                )));
            }
            Some(false) => return Ok(session_id),
            None => {}
        }

        let create_admission = self
            .runtime
            .session_service
            .reserve_create_session_admission()
            .await
            .map_err(|error| ScheduleDomainError::Internal(error.to_string()))?;
        let prepared = meerkat::surface::prepare_surface_session_with_id(
            &self.runtime.runtime_adapter,
            session_id,
        )
        .await
        .map_err(ScheduleDomainError::Internal)?;
        let session_id = prepared.session_id;
        let pre_session = prepared.session;
        let runtime_bindings = prepared.bindings;

        let mut build_config = scheduled_session_build_config(
            create,
            pre_session,
            runtime_bindings,
            &self.runtime.realm,
            self.runtime.instance_id.as_ref(),
            &self.runtime.backend,
        )?;
        build_config.config_generation = self
            .runtime
            .config_runtime
            .get()
            .await
            .ok()
            .map(|snapshot| snapshot.generation)
            .or(create.config_generation);
        if build_config.llm_client_override.is_none()
            && let Some(default_llm_client) = self.runtime.llm_client_override.clone()
        {
            build_config.llm_client_override = Some(default_llm_client);
        }

        let create_req = SvcCreateSessionRequest {
            injected_context: Vec::new(),
            model: build_config.model.clone(),
            prompt: ContentInput::Text(String::new()),
            system_prompt: build_config.system_prompt.clone(),
            max_tokens: build_config.max_tokens,
            event_tx: None,
            initial_turn: InitialTurnPolicy::Defer,
            deferred_prompt_policy: DeferredPromptPolicy::Discard,
            build: Some(build_config.to_session_build_options()),
            labels: Some(create.labels.clone()),
        };
        let result = match self
            .runtime
            .session_service
            .create_session_with_reserved_admission(create_req, create_admission)
            .await
        {
            Ok(result) => result,
            Err(error) => {
                // Compensation joins the teardown until terminal; the plain
                // unregister's caller grace would report a saga still
                // completing as a failed cleanup.
                let cleanup_result = self
                    .runtime
                    .runtime_adapter
                    .unregister_current_session_registration_until_terminal(&session_id)
                    .await;
                return Err(ScheduleDomainError::Internal(match cleanup_result {
                    Ok(_) => error.to_string(),
                    Err(cleanup_error) => format!(
                        "{error}; additionally failed to unregister prepared runtime session: {cleanup_error}"
                    ),
                }));
            }
        };
        if let Err(error) = update_peer_ingress_context(self, &result.session_id).await {
            if let Err(archive_error) = self
                .runtime
                .session_service
                .archive_with_machine_protocol(
                    &result.session_id,
                    meerkat::MachineSessionArchiveProtocol::from_machine(
                        self.runtime.runtime_adapter.as_ref(),
                    ),
                )
                .await
            {
                return Err(ScheduleDomainError::Internal(format!(
                    "schedule create peer ingress update failed ({error}); machine archive cleanup failed: {archive_error}"
                )));
            }
            if let Err(cleanup_error) = self
                .runtime
                .runtime_adapter
                .unregister_current_session_registration_until_terminal(&result.session_id)
                .await
            {
                return Err(ScheduleDomainError::Internal(format!(
                    "{error}; additionally failed to unregister archived runtime session: {cleanup_error}"
                )));
            }
            return Err(error);
        }
        Ok(result.session_id)
    }
}

struct RestScheduleTargetAdapter {
    context: RestScheduleContext,
}

impl RestScheduleTargetAdapter {
    fn new(context: RestScheduleContext) -> Self {
        Self { context }
    }
}

fn scheduled_materialization_preload_skills(
    create: &SessionMaterializationSpec,
) -> Option<Vec<meerkat_core::skills::SkillKey>> {
    (!create.preload_skills.is_empty()).then(|| create.preload_skills.clone())
}

#[async_trait]
impl SurfaceScheduleSessionHost for RestScheduleTargetAdapter {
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
    /// One committed session is never delivered a wake by this host: a help
    /// session it holds only as a stored record. Its help tools exist only
    /// in the live session that ran it, so the host does not rebuild it from
    /// storage, and the standing states that from the pair of facts that
    /// refusal reads: the committed record carries the help marker and this
    /// process holds no live session for it.
    async fn wake_session_standing(
        &self,
        session_id: &SessionId,
    ) -> Result<meerkat::surface::WakeSessionStanding, ScheduleDomainError> {
        let service = &self.context.runtime.session_service;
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
        Ok(
            match committed
                .as_ref()
                .and_then(|session| meerkat::help::HelpSessionNotResumable::check(session).err())
            {
                Some(refusal) => meerkat::surface::WakeSessionStanding::NeverDeliveredHere {
                    detail: refusal.to_string(),
                },
                None => standing,
            },
        )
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
            .runtime
            .session_service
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
        // Layer A owns the materialize->bind crash window: derive the exact
        // session id from the occurrence and let the context create-or-reuse it.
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
        deliver_scheduled_prompt(&self.context, session_id, occurrence, identity, dispatch).await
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
    /// occurrence fired: the session is readied as for a scheduled prompt
    /// and the prompt is admitted under the wake's own key. A wake delivered
    /// again under that key finds the first admission and admits nothing.
    async fn deliver_wake_prompt(
        &self,
        session_id: &SessionId,
        identity: &ScheduleDeliveryIdentity,
        dispatch: ScheduledPromptDispatch,
    ) -> Result<WakePromptDelivery, ScheduleDomainError> {
        // Readied exactly as a scheduled prompt's session is, and the lock
        // of a session that was made live is held until the input below is
        // admitted.
        let _registration = match self.context.ready_session_for_delivery(session_id).await {
            Ok(held) => held,
            Err(unready) => return unready.into_wake_answer(),
        };
        update_peer_ingress_context(&self.context, session_id).await?;
        admit_wake_prompt(identity, dispatch, |input| {
            self.context
                .runtime
                .runtime_adapter
                .accept_input_with_completion(session_id, input)
        })
        .await
        .map(WakePromptDelivery::admitted)
    }

    /// The session a wake's work item is read for is readied by the step
    /// this host's own delivery runs
    /// ([`RestScheduleContext::ready_session_for_delivery`]): a session the
    /// host only stores is made live, with nothing authored for it. The
    /// registration lock that step returns is let go here; the delivery
    /// that follows finds the session live. A session that cannot be
    /// readied is this host's refusal: the item answers as unavailable,
    /// and the delivery answers for itself.
    async fn make_wake_target_live(
        &self,
        session_id: &SessionId,
    ) -> Result<(), ScheduleDomainError> {
        match self.context.ready_session_for_delivery(session_id).await {
            Ok(_registration) => Ok(()),
            Err(unready) => Err(unready.into_make_live_refusal()),
        }
    }
}

impl AppState {
    pub async fn ensure_schedule_host_started(&self) -> Result<(), ScheduleDomainError> {
        if !schedule_host_supported(self.schedule_service.store().kind()) {
            return Ok(());
        }

        let mut slot = self.schedule_host.inner.lock().await;
        if slot.as_ref().is_some_and(|handle| handle.is_running()) {
            return Ok(());
        }
        let stale_handle = slot.take();

        let session_host: Arc<dyn SurfaceScheduleSessionHost> = Arc::new(
            RestScheduleTargetAdapter::new(RestScheduleContext::from_state(self)),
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
        drop(slot);
        if let Some(stale_handle) = stale_handle {
            stale_handle.shutdown().await;
        }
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
            rest_schedule_mob_host(self),
        )
        .with_wake_reader(meerkat::surface::workgraph_schedule_wake_reader(
            self.workgraph_service.clone(),
            Arc::clone(&self.session_service),
        ))
    }

    pub async fn shutdown_schedule_host(&self) {
        let mut slot = self.schedule_host.inner.lock().await;
        let Some(handle) = slot.take() else {
            return;
        };
        drop(slot);
        handle.shutdown().await;
    }

    fn schedule_owner_id(&self) -> String {
        let instance = self.instance_id.as_deref().unwrap_or("rest");
        format!("rest-scheduler:{}:{instance}", self.realm)
    }
}

fn rest_schedule_mob_host(state: &AppState) -> Arc<dyn SurfaceScheduleMobHost> {
    #[cfg(feature = "mob")]
    {
        Arc::new(MobMcpScheduleHost::new(Arc::clone(&state.mob_state)))
    }

    #[cfg(not(feature = "mob"))]
    {
        let _ = state;
        Arc::new(NoopScheduleMobHost::new(
            "scheduled mob targets require the mob feature on the REST host",
        ))
    }
}

async fn deliver_scheduled_prompt(
    context: &RestScheduleContext,
    session_id: &SessionId,
    occurrence: &Occurrence,
    identity: &ScheduleDeliveryIdentity,
    dispatch: ScheduledPromptDispatch,
) -> Result<DeliveryDispatch, ScheduleDomainError> {
    // Held, where the delivery made a stored session live, until the input
    // below is admitted.
    let _registration = match context.ready_session_for_delivery(session_id).await {
        Ok(held) => held,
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
            context.runtime.runtime_adapter.as_ref(),
            session_id,
            occurrence,
            &identity.idempotency_key,
        )
        .await?,
    ));
    prompt_input.header.correlation_id = Some(schedule_runtime_correlation_id(identity)?);

    accept_scheduled_runtime_input(
        context.runtime.runtime_adapter.as_ref(),
        session_id,
        occurrence,
        identity,
        Input::Prompt(prompt_input),
        dispatch.materialized_session_id,
        ScheduleAdmissionFence::Unfenced,
        |input| {
            context
                .runtime
                .runtime_adapter
                .accept_input_with_completion(session_id, input)
        },
    )
    .await
}

async fn deliver_scheduled_event(
    context: &RestScheduleContext,
    session_id: &SessionId,
    occurrence: &Occurrence,
    identity: &ScheduleDeliveryIdentity,
    dispatch: ScheduledEventDispatch,
) -> Result<DeliveryDispatch, ScheduleDomainError> {
    // Held, where the delivery made a stored session live, until the input
    // below is admitted.
    let _registration = match context.ready_session_for_delivery(session_id).await {
        Ok(held) => held,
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
                    context.runtime.runtime_adapter.as_ref(),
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
        handling_mode: meerkat_core::types::HandlingMode::Queue,
        render_metadata: dispatch.render_metadata,
    });
    // The wake's typed facts, as a scheduled prompt's turn gets them.
    let turn_context = meerkat::surface::scheduled_turn_context(occurrence)?;
    accept_scheduled_runtime_input(
        context.runtime.runtime_adapter.as_ref(),
        session_id,
        occurrence,
        identity,
        input,
        dispatch.materialized_session_id,
        ScheduleAdmissionFence::Unfenced,
        |input| {
            context
                .runtime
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

#[cfg(feature = "comms")]
async fn update_peer_ingress_context(
    context: &RestScheduleContext,
    session_id: &SessionId,
) -> Result<(), ScheduleDomainError> {
    // The keep-alive is committed metadata, read from the committed snapshot
    // while the session's durable run holds a provisional tail.
    let session = context
        .runtime
        .session_service
        .load_committed_session_tolerating_tail(session_id)
        .await
        .map_err(|error| ScheduleDomainError::Internal(error.to_string()))?
        .ok_or_else(|| {
            ScheduleDomainError::InvalidSchedule(format!("session not found: {session_id}"))
        })?;
    let keep_alive = session
        .restored_metadata()
        .map_err(|error| ScheduleDomainError::Internal(error.to_string()))?
        .ok_or_else(|| {
            ScheduleDomainError::Internal(format!(
                "session {session_id} is missing session metadata"
            ))
        })?
        .keep_alive;
    let comms_rt = context
        .runtime
        .session_service
        .comms_runtime(session_id)
        .await;
    context
        .runtime
        .runtime_adapter
        .update_peer_ingress_context(session_id, keep_alive, comms_rt)
        .await
        .map_err(|error| ScheduleDomainError::Internal(error.to_string()))?;
    Ok(())
}

#[cfg(not(feature = "comms"))]
async fn update_peer_ingress_context(
    _context: &RestScheduleContext,
    _session_id: &SessionId,
) -> Result<(), ScheduleDomainError> {
    Ok(())
}

/// The build of a scheduled session the REST schedule host materializes.
/// `pre_session` carries the occurrence's id for a session minted under it.
fn scheduled_session_build_config(
    create: &SessionMaterializationSpec,
    pre_session: meerkat_core::Session,
    runtime_bindings: meerkat_core::SessionRuntimeBindings,
    default_realm: &meerkat_core::RealmId,
    default_instance_id: Option<&String>,
    default_backend: &str,
) -> Result<AgentBuildConfig, ScheduleDomainError> {
    let mut build_config = AgentBuildConfig::new(create.model.clone());
    build_config.provider = create.provider;
    build_config.max_tokens = create.max_tokens;
    build_config.system_prompt = match create.system_prompt.clone() {
        Some(prompt) => meerkat::SystemPromptOverride::Set(prompt),
        None => meerkat::SystemPromptOverride::Inherit,
    };
    build_config.output_schema = create.output_schema.clone();
    build_config.structured_output_retries = create.structured_output_retries;
    build_config.provider_params = create.provider_params.clone();
    build_config.comms_name = create.comms_name.clone();
    build_config.peer_meta = create.peer_meta.clone();
    build_config.preload_skills = materialized_preload_skills(&create.preload_skills);
    build_config.additional_instructions = (!create.additional_instructions.is_empty())
        .then(|| create.additional_instructions.clone());
    // Schedule specs carry the realm as a plain slug string; parse it once
    // at this ingest boundary, falling back to the runtime's typed realm.
    build_config.realm_id = create
        .realm_id
        .as_deref()
        .map(meerkat_core::RealmId::parse)
        .transpose()
        .map_err(|error| ScheduleDomainError::Internal(error.to_string()))?
        .or_else(|| Some(default_realm.clone()));
    build_config.instance_id = create
        .instance_id
        .clone()
        .or_else(|| default_instance_id.cloned());
    build_config.backend = create
        .backend
        .as_deref()
        .and_then(meerkat_core::RecoveryBackendKind::parse)
        .or_else(|| meerkat_core::RecoveryBackendKind::parse(default_backend));
    build_config.keep_alive = create.keep_alive;
    build_config.app_context = create.app_context.clone();
    // The occurrence has no durable session yet (checked above): the build
    // mints one under its deterministic id.
    build_config.resume_session = Some(pre_session);
    build_config.resume_session_intent = meerkat_core::SessionBuildIntent::Mint;
    build_config.runtime_build_mode =
        meerkat_core::RuntimeBuildMode::SessionOwned(runtime_bindings);
    Ok(build_config)
}

#[cfg(test)]
mod tests {
    use super::*;
    use meerkat_core::skills::{SkillKey, SkillName, SourceUuid};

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

    /// What a wake no occurrence fired is answered for a session that is
    /// not ready, by the typed fact of the session error that says why.
    ///
    /// A stored session whose durable run is withheld from resume is
    /// answered as the deferral: the hold is a fact of the stored session
    /// that an operator lifts, so the wake stays owed and is asked again,
    /// and it does not end at the wait's deadline plus its fixed age. A
    /// session another runtime owner serves is answered as one this host
    /// does not deliver the wake to: that owner's host delivers it, and no
    /// later pass of this host changes that. A runtime that is being torn
    /// down and a session that is busy are the deferral; a session the store
    /// does not hold is not found.
    #[test]
    fn a_wake_for_a_session_that_is_not_ready_is_answered_by_its_cause() {
        let session_id = SessionId::new();
        let said = |error: SessionError| match ScheduledSessionUnready::from_session_error(
            &session_id,
            &error,
        )
        .into_wake_answer()
        {
            Ok(WakePromptDelivery::NeverDeliveredHere { .. }) => "never delivered here",
            Ok(_) => "another answer",
            Err(ScheduleDomainError::DeliveryRepairDeferred { .. }) => "deferred",
            Err(ScheduleDomainError::InvalidSchedule(_)) => "invalid schedule",
            Err(_) => "another error",
        };
        assert_eq!(
            [
                said(SessionError::DurableTailHeldForRecovery {
                    id: session_id.clone(),
                }),
                said(SessionError::DurableTailRecoveryRefused {
                    id: session_id.clone(),
                }),
                said(SessionError::DurableEvidenceQuarantined {
                    id: session_id.clone(),
                }),
                said(SessionError::ServedElsewhere {
                    id: session_id.clone(),
                }),
                said(SessionError::runtime_teardown_in_progress(
                    "runtime stop is still in progress",
                    "runtime-of-the-row",
                    "stop",
                )),
                said(SessionError::Busy {
                    id: session_id.clone(),
                }),
                said(SessionError::NotFound {
                    id: session_id.clone(),
                }),
            ],
            [
                "deferred",
                "deferred",
                "deferred",
                "never delivered here",
                "deferred",
                "deferred",
                "invalid schedule",
            ],
            "a durable run held for recovery, one whose recovery was refused, quarantined \
             evidence, another runtime owner, a teardown in progress, a busy session, a \
             session the store does not hold"
        );
    }

    /// #1225: the REST schedule host materializes an occurrence that has no
    /// durable session yet, so its build is a mint under the occurrence id,
    /// typed as one, never a resume.
    #[tokio::test]
    async fn scheduled_session_build_mints_the_occurrence_session() {
        let machine = meerkat_runtime::MeerkatMachine::ephemeral();
        let session_id = SessionId::new();
        let bindings = machine
            .prepare_bindings(session_id.clone())
            .await
            .expect("prepare runtime bindings");
        let build = scheduled_session_build_config(
            &SessionMaterializationSpec {
                model: "claude-sonnet-4-6".to_string(),
                system_prompt: None,
                max_tokens: None,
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
            },
            meerkat_core::Session::with_id(session_id.clone()),
            bindings,
            &meerkat_core::RealmId::parse("rest-schedule").expect("realm id"),
            None,
            "sqlite",
        )
        .expect("valid spec")
        .to_session_build_options();
        assert_eq!(
            build.session_build_intent(),
            meerkat_core::SessionBuildIntent::Mint
        );
        assert_eq!(
            build.resume_session.map(|session| session.id().clone()),
            Some(session_id)
        );
    }

    /// The REST schedule host builds a scheduled session in its own realm
    /// when the create spec names none, and in the named realm when the
    /// spec names one. Its own realm is the realm its schedule service
    /// states (`the_schedule_service_stands_in_the_realm_this_host_was_loaded_for`),
    /// and a spec that names another realm is refused before this build.
    #[tokio::test]
    async fn scheduled_session_build_names_the_hosts_realm_for_a_spec_that_names_none() {
        let machine = meerkat_runtime::MeerkatMachine::ephemeral();
        let own = meerkat_core::RealmId::parse("rest-schedule").expect("realm id");
        for named in [None, Some("rest-schedule")] {
            let session_id = SessionId::new();
            let bindings = machine
                .prepare_bindings(session_id.clone())
                .await
                .expect("prepare runtime bindings");
            let build = scheduled_session_build_config(
                &SessionMaterializationSpec {
                    model: "claude-sonnet-4-6".to_string(),
                    system_prompt: None,
                    max_tokens: None,
                    provider: None,
                    output_schema: None,
                    structured_output_retries: None,
                    provider_params: None,
                    comms_name: None,
                    peer_meta: None,
                    labels: Default::default(),
                    preload_skills: Vec::new(),
                    additional_instructions: Vec::new(),
                    realm_id: named.map(str::to_string),
                    instance_id: None,
                    backend: None,
                    config_generation: None,
                    keep_alive: false,
                    app_context: None,
                },
                meerkat_core::Session::with_id(session_id),
                bindings,
                &own,
                None,
                "sqlite",
            )
            .expect("valid spec");
            assert_eq!(
                build.realm_id,
                Some(own.clone()),
                "a spec that names {named:?} is built in the host's realm"
            );
        }
    }

    #[test]
    fn materialized_preload_skills_leaves_empty_preload_unset() {
        let preload_skills: Vec<SkillKey> = Vec::new();

        assert_eq!(materialized_preload_skills(&preload_skills), None);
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

    /// The REST server's schedule host reads the work item a wake refers to
    /// as the wake's target: a session that is live in the server is
    /// handed the item as its own `workgraph_get` answers it, through the
    /// adapter the server composes and the server's own session host.
    #[tokio::test]
    async fn the_rest_host_hands_a_live_session_the_work_item_its_wake_refers_to() {
        use meerkat::ScheduleTargetDelivery as _;
        let temp = tempfile::tempdir().expect("tempdir");
        let mut state = AppState::load_from(temp.path().to_path_buf())
            .await
            .expect("load the REST state");
        state.llm_client_override = Some(Arc::new(meerkat_client::TestClient::default()));
        let pre_session = meerkat_core::Session::new();
        let session_id = pre_session.id().clone();
        let bindings = state
            .runtime_adapter
            .prepare_bindings(session_id.clone())
            .await
            .expect("runtime bindings should prepare");
        state
            .session_service
            .create_session(SvcCreateSessionRequest {
                injected_context: Vec::new(),
                model: "gpt-5.4".to_string(),
                prompt: ContentInput::Text(String::new()),
                system_prompt: meerkat::SystemPromptOverride::Inherit,
                max_tokens: Some(state.max_tokens),
                event_tx: None,
                initial_turn: InitialTurnPolicy::Defer,
                deferred_prompt_policy: DeferredPromptPolicy::Discard,
                build: Some(meerkat_core::service::SessionBuildOptions {
                    resume_session: Some(pre_session),
                    llm_client_override: state
                        .llm_client_override
                        .clone()
                        .map(meerkat::encode_llm_client_override_for_service),
                    runtime_build_mode: meerkat_core::RuntimeBuildMode::SessionOwned(bindings),
                    override_workgraph: meerkat_core::ToolCategoryOverride::Enable,
                    ..Default::default()
                }),
                labels: None,
            })
            .await
            .expect("a live session with the WorkGraph tools is created");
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
                    name: Some("rest-wake-reads-the-item".to_string()),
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
                    planning_horizon_occurrences: Some(1),
                },
                &meerkat::ScheduleDefinitionOptions::default()
                    .with_read_at_wake(vec![meerkat::ScheduleWakeReference::work_item(id)]),
            )
            .await
            .expect("schedule create");
        let occurrence = state
            .schedule_service
            .list_occurrences(&schedule.schedule_id)
            .await
            .expect("list occurrences")
            .into_iter()
            .next()
            .expect("the create planned an occurrence");

        let contexts = Arc::new(std::sync::Mutex::new(Vec::new()));
        let adapter = state.schedule_target_adapter(Arc::new(KeepingWakeContexts {
            host: RestScheduleTargetAdapter::new(RestScheduleContext::from_state(&state)),
            contexts: Arc::clone(&contexts),
        }));
        let identity = ScheduleDeliveryIdentity::for_occurrence(&occurrence);
        let dispatch = adapter
            .deliver_occurrence(&occurrence, &identity)
            .await
            .expect("the wake is delivered to the live session");
        dispatch.completion.await.expect("delivery completion");
        let context = contexts.lock().expect("contexts lock")[0]
            .clone()
            .expect("a fired occurrence carries the host's context for the turn");
        assert!(
            context.contains(r#""outcome":"current""#),
            "the item was read for the live session: {context}"
        );
        assert!(
            context.ends_with(&own_read),
            "the turn is handed the item as the session's own read answers it: {context}"
        );
    }

    /// A runtime of the session that is still being torn down leaves the
    /// occurrence owed, and the deferral's detail says what is true now: it
    /// names the session and promises no later delivery. Whether the fire is
    /// delivered after the teardown is the schedule's misfire rule's to
    /// decide, not this host's.
    #[test]
    fn a_teardown_in_progress_defers_the_fire_and_promises_no_later_delivery() {
        let session_id = SessionId::new();
        let error = SessionError::runtime_teardown_in_progress(
            "runtime stop is still in progress",
            "runtime-of-the-row",
            "stop",
        );
        let detail = match ScheduledSessionUnready::from_session_error(&session_id, &error) {
            ScheduledSessionUnready::NotNow { detail } => Some(detail),
            _ => None,
        }
        .expect("a teardown in progress is not now");
        assert!(
            detail.contains(&session_id.to_string()),
            "the detail names the session: {detail}"
        );
        assert!(
            detail.ends_with("the stored session is not made live for the delivery now"),
            "the detail says what is true now: {detail}"
        );
        assert!(
            !detail.contains("once"),
            "the detail promises no later delivery: {detail}"
        );
    }

    /// A scheduled fire into a session whose durable run holds after a round
    /// commit reads the session's committed metadata (its owner identity and
    /// its keep-alive), not the run's provisional tail. The WholeBlob twin is
    /// the oracle.
    async fn rest_schedule_fire_into_a_running_session(head_canonical: bool) {
        use crate::tests::committed_reads_tests::{RestHeldRun, mid_run};

        let held = RestHeldRun::start(head_canonical).await;
        let adapter = RestScheduleTargetAdapter::new(RestScheduleContext::from_state(&held.state));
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
        let ingress = mid_run(update_peer_ingress_context(
            &adapter.context,
            &held.session_id,
        ))
        .await;
        assert!(
            ingress.is_ok(),
            "the peer ingress reads the committed keep-alive: {ingress:?}"
        );
        held.release_and_complete().await;
    }

    #[tokio::test]
    async fn rest_schedule_fire_into_a_running_session_head_canonical() {
        rest_schedule_fire_into_a_running_session(true).await;
    }

    #[tokio::test]
    async fn rest_schedule_fire_into_a_running_session_whole_blob() {
        rest_schedule_fire_into_a_running_session(false).await;
    }

    use crate::tests::committed_reads_tests::{DEADLINE, ScriptedModel, Step, continue_turn};

    /// The prompt the stored-session rows schedule first.
    const STORED_SESSION_PROMPT: &str = "the scheduled prompt of the stored session row";

    /// The realm every host of a stored-session row names. The test loader's
    /// default selection is a realm of its own for every load, which a second
    /// load would not find again.
    const STORED_SESSION_REALM: &str = "rest-schedule-stored-session";

    /// A host over `root` on [`STORED_SESSION_REALM`], whose sessions answer
    /// from `script`.
    async fn stored_session_host(
        root: &std::path::Path,
        script: impl IntoIterator<Item = Step>,
    ) -> AppState {
        let mut bootstrap = meerkat_core::RuntimeBootstrap::default();
        bootstrap.realm.selection = meerkat_core::RealmSelection::Explicit {
            realm_id: STORED_SESSION_REALM.to_string(),
        };
        bootstrap.realm.backend_hint = Some("sqlite".to_string());
        bootstrap.realm.state_root = Some(root.join("realms"));
        bootstrap.context.context_root = Some(root.to_path_buf());
        bootstrap.context.user_config_root = Some(root.join("user"));
        let mut state = AppState::load_from_with_bootstrap(
            root.to_path_buf(),
            bootstrap,
            false,
            crate::test_credential_store(root),
        )
        .await
        .expect("load a host over the row's directory");
        state.llm_client_override = Some(ScriptedModel::new(script));
        state
    }

    /// A session an earlier host created and stored: created through
    /// `POST /sessions` with one completed turn, after which that host is
    /// stopped and dropped.
    async fn session_stored_by_an_earlier_host(root: &std::path::Path) -> SessionId {
        session_an_earlier_host_stored_from(root, serde_json::json!({ "prompt": "first" })).await
    }

    /// [`session_stored_by_an_earlier_host`] for a create request of the
    /// row's own.
    async fn session_an_earlier_host_stored_from(
        root: &std::path::Path,
        create: serde_json::Value,
    ) -> SessionId {
        use axum::body::Body;
        use http_body_util::BodyExt;
        use tower::ServiceExt;

        let first = stored_session_host(root, [Step::Text("first answer")]).await;
        let response = tokio::time::timeout(
            DEADLINE,
            crate::router(first.clone()).oneshot(
                axum::http::Request::builder()
                    .method("POST")
                    .uri("/sessions")
                    .header("content-type", "application/json")
                    .body(Body::from(create.to_string()))
                    .expect("a create request"),
            ),
        )
        .await
        .expect("the create route answers")
        .expect("the create route serves");
        let status = response.status();
        let body = response
            .into_body()
            .collect()
            .await
            .expect("the create answer's body")
            .to_bytes();
        let created: serde_json::Value =
            serde_json::from_slice(&body).expect("the create answer is JSON");
        assert_eq!(status, axum::http::StatusCode::OK, "{created}");
        assert_eq!(created["text"], "first answer", "{created}");
        let session_id = SessionId::parse(
            created["session_id"]
                .as_str()
                .expect("the created session's id"),
        )
        .expect("a session id");
        first.shutdown_schedule_host().await;
        crate::unregister_runtime_sessions_for_shutdown(&first).await;
        drop(first);
        session_id
    }

    /// `state` holds `session_id` as a stored record only: no live actor and
    /// no runtime registration.
    async fn assert_stored_only(state: &AppState, session_id: &SessionId) {
        assert!(
            !state
                .session_service
                .has_live_session(session_id)
                .await
                .expect("read the session's liveness"),
            "the host holds the session as a stored record only"
        );
        assert!(
            !state.runtime_adapter.contains_session(session_id).await,
            "the host has no runtime registration for the stored session"
        );
    }

    /// How many messages of the committed transcript of `id` carry `text`.
    async fn committed_messages_carrying(state: &AppState, id: &SessionId, text: &str) -> usize {
        let session = state
            .session_service
            .load_committed_session_tolerating_tail(id)
            .await
            .expect("read the committed session")
            .expect("the session is committed");
        session
            .messages()
            .iter()
            .filter(|message| {
                serde_json::to_string(message)
                    .expect("a transcript message serializes")
                    .contains(text)
            })
            .count()
    }

    /// Fire one `exact_session` schedule for `session_id` that is due now,
    /// through the schedule tool call, and return its occurrence once it has
    /// ended.
    async fn fire_into_session(
        state: &AppState,
        name: &str,
        session_id: &SessionId,
        action: serde_json::Value,
    ) -> Occurrence {
        let schedule_id = schedule_due_fire(state, name, session_id, action).await;
        tokio::time::timeout(DEADLINE, async {
            loop {
                let occurrences = state
                    .schedule_service
                    .list_occurrences(&schedule_id)
                    .await
                    .expect("list the schedule's occurrences");
                if let Some(occurrence) = occurrences.into_iter().find(|occurrence| {
                    matches!(
                        occurrence.phase,
                        meerkat::OccurrencePhase::Completed
                            | meerkat::OccurrencePhase::Skipped
                            | meerkat::OccurrencePhase::Misfired
                            | meerkat::OccurrencePhase::Superseded
                            | meerkat::OccurrencePhase::DeliveryFailed
                    )
                }) {
                    return occurrence;
                }
                tokio::time::sleep(std::time::Duration::from_millis(25)).await;
            }
        })
        .await
        .expect("the due occurrence ends")
    }

    /// Create one `exact_session` schedule for `session_id` that is due now,
    /// through the schedule tool call, which starts the schedule host.
    async fn schedule_due_fire(
        state: &AppState,
        name: &str,
        session_id: &SessionId,
        action: serde_json::Value,
    ) -> meerkat::ScheduleId {
        let axum::Json(scheduled) = crate::schedule_call(
            axum::extract::State(state.clone()),
            axum::Json(meerkat_contracts::wire::ScheduleToolCallParams {
                name: "meerkat_schedule_create".into(),
                arguments: serde_json::json!({
                    "name": name,
                    "trigger": {
                        "type": "once",
                        "due_at_utc": (chrono::Utc::now() - chrono::Duration::seconds(1)).to_rfc3339(),
                    },
                    "target": {
                        "target_kind": "session",
                        "type": "exact_session",
                        "session_id": session_id,
                        "action": action
                    },
                    "planning_horizon_days": 1,
                    "planning_horizon_occurrences": 1
                }),
            }),
        )
        .await
        .expect("the schedule is created");
        meerkat::ScheduleId::parse(
            scheduled["schedule_id"]
                .as_str()
                .expect("the created schedule's id"),
        )
        .expect("a schedule id")
    }

    fn prompt_action(prompt: &str) -> serde_json::Value {
        serde_json::json!({ "type": "prompt", "prompt": prompt })
    }

    /// The fire was delivered: its occurrence completed.
    fn assert_delivered(occurrence: &Occurrence) {
        assert_eq!(
            occurrence.phase,
            meerkat::OccurrencePhase::Completed,
            "the fire into the stored session is delivered: failure class {:?}, runtime outcome {:?}, failure detail {:?}",
            occurrence.failure_class,
            occurrence.runtime_outcome,
            occurrence.failure_detail
        );
    }

    async fn stop_host(state: &AppState) {
        state.shutdown_schedule_host().await;
        crate::unregister_runtime_sessions_for_shutdown(state).await;
    }

    /// A schedule's fire reaches a session this host only stores. The session
    /// is created and completes one turn through `POST /sessions`; the host is
    /// stopped and loaded again over the same directory, so the second host
    /// holds the session as a stored record with no live actor and no runtime
    /// registration. A due `exact_session` prompt schedule then fires: the
    /// occurrence completes, and the stored transcript holds the scheduled
    /// prompt once next to the model's answer to it.
    #[tokio::test]
    async fn a_schedule_fire_reaches_a_session_the_host_only_stores() {
        let temp = tempfile::TempDir::new().expect("tempdir");
        let session_id = session_stored_by_an_earlier_host(temp.path()).await;
        let second = stored_session_host(temp.path(), [Step::Text("scheduled answer")]).await;
        assert_stored_only(&second, &session_id).await;
        assert_eq!(
            committed_messages_carrying(&second, &session_id, STORED_SESSION_PROMPT).await,
            0,
            "the stored transcript does not hold the scheduled prompt before the fire"
        );

        let ended = fire_into_session(
            &second,
            "stored-session-fire",
            &session_id,
            prompt_action(STORED_SESSION_PROMPT),
        )
        .await;
        assert_delivered(&ended);
        assert_eq!(
            committed_messages_carrying(&second, &session_id, STORED_SESSION_PROMPT).await,
            1,
            "the stored transcript holds the scheduled prompt once"
        );
        assert_eq!(
            committed_messages_carrying(&second, &session_id, "scheduled answer").await,
            1,
            "the stored transcript holds the model's answer to the scheduled prompt once"
        );
        stop_host(&second).await;
    }

    /// A wake that refers to a work item reads it for a session this host
    /// only stores: the host makes the session live by the step its own
    /// delivery runs, and the turn is handed the item as that session's own
    /// `workgraph_get` answers it. The session is created with the
    /// WorkGraph tools through `POST /sessions`; the host is stopped and
    /// loaded again, so the second host holds a stored record only.
    #[tokio::test]
    async fn a_wake_reads_its_work_item_for_a_session_the_host_only_stores() {
        use meerkat::ScheduleTargetDelivery as _;

        let temp = tempfile::TempDir::new().expect("tempdir");
        let session_id = session_an_earlier_host_stored_from(
            temp.path(),
            serde_json::json!({ "prompt": "first", "enable_workgraph": true }),
        )
        .await;
        let second = stored_session_host(temp.path(), [Step::Text("scheduled answer")]).await;
        assert_stored_only(&second, &session_id).await;

        let created = meerkat::handle_unscoped_workgraph_tools_call(
            &second.workgraph_service,
            "workgraph_create",
            &serde_json::json!({ "title": "the item a stored session's wake refers to" }),
        )
        .await
        .expect("the item is created");
        let id = created["item"]["id"].as_str().expect("the item's id");
        let own_read = meerkat::handle_unscoped_workgraph_tools_call(
            &second.workgraph_service,
            "workgraph_get",
            &serde_json::json!({ "id": id }),
        )
        .await
        .expect("the item is read")
        .to_string();

        let schedule = second
            .schedule_service
            .create_with_options(
                meerkat::CreateScheduleRequest {
                    name: Some("rest-stored-session-wake-reads-the-item".to_string()),
                    description: None,
                    trigger: meerkat::TriggerSpec::Interval(meerkat::IntervalTriggerSpec {
                        start_at_utc: chrono::Utc::now(),
                        every_seconds: 60,
                        end_at_utc: None,
                    }),
                    target: meerkat::TargetBinding::session(SessionTargetBinding::ExactSession {
                        session_id: session_id.clone(),
                        action: meerkat::ScheduledSessionAction::Prompt {
                            prompt: ContentInput::Text(STORED_SESSION_PROMPT.to_string()),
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
                    planning_horizon_occurrences: Some(1),
                },
                &meerkat::ScheduleDefinitionOptions::default()
                    .with_read_at_wake(vec![meerkat::ScheduleWakeReference::work_item(id)]),
            )
            .await
            .expect("schedule create");
        let occurrence = second
            .schedule_service
            .list_occurrences(&schedule.schedule_id)
            .await
            .expect("list occurrences")
            .into_iter()
            .next()
            .expect("the create planned an occurrence");

        let contexts = Arc::new(std::sync::Mutex::new(Vec::new()));
        let adapter = second.schedule_target_adapter(Arc::new(KeepingWakeContexts {
            host: RestScheduleTargetAdapter::new(RestScheduleContext::from_state(&second)),
            contexts: Arc::clone(&contexts),
        }));
        let identity = ScheduleDeliveryIdentity::for_occurrence(&occurrence);
        let dispatch =
            tokio::time::timeout(DEADLINE, adapter.deliver_occurrence(&occurrence, &identity))
                .await
                .expect("the delivery answers")
                .expect("the wake is delivered to the stored session");
        tokio::time::timeout(DEADLINE, dispatch.completion)
            .await
            .expect("the delivery completes")
            .expect("delivery completion");
        let context = contexts.lock().expect("contexts lock")[0]
            .clone()
            .expect("a fired occurrence carries the host's context for the turn");
        assert!(
            context.contains(r#""outcome":"current""#),
            "the item was read for the session the host made live: {context}"
        );
        assert!(
            context.ends_with(&own_read),
            "the turn is handed the item as the session's own read answers it: {context}"
        );
        assert_eq!(
            committed_messages_carrying(&second, &session_id, STORED_SESSION_PROMPT).await,
            1,
            "the stored transcript holds the scheduled prompt once"
        );
        stop_host(&second).await;
    }

    /// The session a first fire made live takes a second fire as the live
    /// session it now is: the actor the first fire created is still the live
    /// one after the second, and the transcript holds each scheduled prompt
    /// and each answer once.
    #[tokio::test]
    async fn a_second_fire_reaches_the_session_the_first_fire_made_live() {
        const LATER_PROMPT: &str = "a later prompt for the session the fire made live";

        let temp = tempfile::TempDir::new().expect("tempdir");
        let session_id = session_stored_by_an_earlier_host(temp.path()).await;
        let second = stored_session_host(
            temp.path(),
            [
                Step::Text("answer to the first fire"),
                Step::Text("answer to the later fire"),
            ],
        )
        .await;
        assert_stored_only(&second, &session_id).await;

        let first_fire = fire_into_session(
            &second,
            "stored-session-first-fire",
            &session_id,
            prompt_action(STORED_SESSION_PROMPT),
        )
        .await;
        assert_delivered(&first_fire);
        let actor = second
            .session_service
            .live_session_actor_witness(&session_id)
            .await
            .expect("the first fire made the stored session live");

        let second_fire = fire_into_session(
            &second,
            "stored-session-second-fire",
            &session_id,
            prompt_action(LATER_PROMPT),
        )
        .await;
        assert_delivered(&second_fire);
        assert!(
            actor.is_live(),
            "the actor the first fire created is the live one after the second: nothing replaced it"
        );
        for (text, what) in [
            (STORED_SESSION_PROMPT, "the first scheduled prompt"),
            (LATER_PROMPT, "the later scheduled prompt"),
            ("answer to the first fire", "the answer to the first prompt"),
            ("answer to the later fire", "the answer to the later prompt"),
        ] {
            assert_eq!(
                committed_messages_carrying(&second, &session_id, text).await,
                1,
                "the stored transcript holds {what} once"
            );
        }
        stop_host(&second).await;
    }

    /// The event form of a delivery reaches a session this host only stores,
    /// through the same preparation: the occurrence completes and the session
    /// is live in this host afterwards.
    #[tokio::test]
    async fn a_scheduled_event_reaches_a_session_the_host_only_stores() {
        const EVENT_MARK: &str = "the scheduled event of the stored session row";

        let temp = tempfile::TempDir::new().expect("tempdir");
        let session_id = session_stored_by_an_earlier_host(temp.path()).await;
        let second = stored_session_host(temp.path(), [Step::Text("event answer")]).await;
        assert_stored_only(&second, &session_id).await;

        let ended = fire_into_session(
            &second,
            "stored-session-event",
            &session_id,
            serde_json::json!({
                "type": "event",
                "event_type": "stored_session_row",
                "payload": { "mark": EVENT_MARK }
            }),
        )
        .await;
        assert_delivered(&ended);
        assert!(
            second
                .session_service
                .has_live_session(&session_id)
                .await
                .expect("read the session's liveness"),
            "the scheduled event made the stored session live in this host"
        );
        assert_eq!(
            committed_messages_carrying(&second, &session_id, EVENT_MARK).await,
            1,
            "the stored transcript holds the scheduled event once"
        );
        stop_host(&second).await;
    }

    /// A session another host of the realm serves is not made live a second
    /// time for a scheduled delivery. One host makes the stored session live
    /// through its own continue door and keeps serving it; a second host over
    /// the same realm then fires a due schedule for that session. The fire
    /// fails as a target that could not be materialized, the second host
    /// holds no live actor, no runtime registration and no reserved admission
    /// for the session, and the transcript does not hold the scheduled prompt.
    #[tokio::test]
    async fn a_schedule_fire_for_a_session_another_host_serves_admits_nothing() {
        let temp = tempfile::TempDir::new().expect("tempdir");
        let session_id = session_stored_by_an_earlier_host(temp.path()).await;
        let serving = stored_session_host(temp.path(), [Step::Text("served answer")]).await;
        let served = continue_turn(&serving, &session_id, "second")
            .await
            .expect("the serving host makes the stored session live through its continue door");
        assert_eq!(served.text, "served answer");

        let other = stored_session_host(temp.path(), [Step::Text("never asked")]).await;
        assert_stored_only(&other, &session_id).await;
        let ended = fire_into_session(
            &other,
            "served-elsewhere-fire",
            &session_id,
            prompt_action(STORED_SESSION_PROMPT),
        )
        .await;
        assert_eq!(
            (ended.phase, ended.failure_class),
            (
                meerkat::OccurrencePhase::DeliveryFailed,
                Some(meerkat::OccurrenceFailureClass::TargetMaterializationFailed)
            ),
            "a session another host serves is a target this host does not materialize: runtime outcome {:?}, failure detail {:?}",
            ended.runtime_outcome,
            ended.failure_detail
        );
        let detail = ended.failure_detail.as_deref().unwrap_or_default();
        assert!(
            detail.contains("is served by another runtime owner on this realm"),
            "the occurrence says why in words: {detail}"
        );
        assert_stored_only(&other, &session_id).await;
        assert!(
            other
                .runtime_pre_admissions
                .lock()
                .await
                .get(&session_id)
                .is_none(),
            "the refused fire leaves no reserved admission behind"
        );
        assert_eq!(
            committed_messages_carrying(&serving, &session_id, STORED_SESSION_PROMPT).await,
            0,
            "the session the other host serves was not given the scheduled prompt"
        );
        stop_host(&other).await;
        stop_host(&serving).await;
    }

    /// A schedule host that is stopped while a delivery waits to make a
    /// stored session live leaves no reserved admission registered for the
    /// session. The row holds the session's registration lock, so the
    /// delivery registers the session's reserved turn admission and then
    /// waits for the lock; the host is stopped, which drops the delivery
    /// where it stands.
    #[tokio::test]
    async fn a_stopped_schedule_host_leaves_no_reserved_admission_registered() {
        let temp = tempfile::TempDir::new().expect("tempdir");
        let session_id = session_stored_by_an_earlier_host(temp.path()).await;
        let second = stored_session_host(temp.path(), [Step::Text("never asked")]).await;
        assert_stored_only(&second, &session_id).await;

        let lease = crate::rest_runtime_registration_lock(&second, &session_id);
        let held = lease.mutex().lock().await;
        schedule_due_fire(
            &second,
            "stopped-host-fire",
            &session_id,
            prompt_action(STORED_SESSION_PROMPT),
        )
        .await;
        tokio::time::timeout(DEADLINE, async {
            while !second
                .runtime_pre_admissions
                .lock()
                .await
                .contains_key(&session_id)
            {
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("the delivery registers the session's reserved admission and waits for the lock");

        tokio::time::timeout(DEADLINE, second.shutdown_schedule_host())
            .await
            .expect("the schedule host stops while its delivery waits");
        let released = tokio::time::timeout(std::time::Duration::from_secs(10), async {
            while second
                .runtime_pre_admissions
                .lock()
                .await
                .contains_key(&session_id)
            {
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
        })
        .await;
        assert!(
            released.is_ok(),
            "the stopped host's delivery leaves no reserved admission registered for the session"
        );
        drop(held);
        drop(lease);
        assert_stored_only(&second, &session_id).await;
        crate::unregister_runtime_sessions_for_shutdown(&second).await;
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
#[path = "schedule_host_wait_rows.rs"]
mod wait_rows;
