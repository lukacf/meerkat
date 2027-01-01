use std::sync::{Arc, Weak};

use async_trait::async_trait;
use meerkat::surface::{
    NoopScheduleMobHost, ScheduleAdmissionFence, ScheduledEventDispatch, ScheduledPromptDispatch,
    SharedScheduleTargetAdapter, SurfaceScheduleMobHost, SurfaceScheduleSessionHost,
    WakePromptDelivery, accept_scheduled_runtime_input, admit_wake_prompt, schedule_host_supported,
    schedule_runtime_correlation_id, schedule_runtime_delivery_idempotency_key,
    spawn_schedule_host, try_recover_mob_member_identity_from_session_target,
};
use meerkat::{
    AgentBuildConfig, DeliveryDispatch, IdentityTargetBinding, Occurrence,
    ScheduleDeliveryIdentity, ScheduleDomainError, Session, SessionMaterializationSpec,
    SessionTargetBinding, TargetProbeOutcome,
};
use meerkat_core::SessionId;
#[cfg(feature = "mob")]
use meerkat_mob_mcp::MobMcpScheduleHost;

use super::{SessionRuntime, SessionState};

/// Project a schedule materialization spec into the spec-derived
/// [`AgentBuildConfig`] fields.
///
/// Runtime-scoped fallbacks (realm/instance/backend inherited from the
/// runtime, config generation, default LLM client) are layered on by
/// `SessionRuntime::materialize_scheduled_session`.
fn scheduled_build_config(
    create: &SessionMaterializationSpec,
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
    // Typed pass-through: `SessionMaterializationSpec.preload_skills` is the
    // canonical `Vec<SkillKey>` carrier; an empty list normalizes to `None`
    // (metadata-only inventory), matching the facade schedule host.
    build_config.preload_skills =
        (!create.preload_skills.is_empty()).then(|| create.preload_skills.clone());
    build_config.additional_instructions = (!create.additional_instructions.is_empty())
        .then(|| create.additional_instructions.clone());
    // Schedule specs carry the realm as a plain slug string; parse it once
    // at this ingest boundary. A malformed slug fails closed.
    build_config.realm_id = create
        .realm_id
        .as_deref()
        .map(meerkat_core::RealmId::parse)
        .transpose()
        .map_err(|error| ScheduleDomainError::Internal(error.to_string()))?;
    build_config.instance_id = create.instance_id.clone();
    build_config.backend = create
        .backend
        .as_deref()
        .and_then(meerkat_core::RecoveryBackendKind::parse);
    build_config.keep_alive = create.keep_alive;
    build_config.app_context = create.app_context.clone();
    Ok(build_config)
}

struct RpcScheduleTargetAdapter {
    runtime: Weak<SessionRuntime>,
}

impl RpcScheduleTargetAdapter {
    fn new(runtime: &Arc<SessionRuntime>) -> Self {
        Self {
            runtime: Arc::downgrade(runtime),
        }
    }

    fn upgrade_runtime(&self) -> Result<Arc<SessionRuntime>, ScheduleDomainError> {
        self.runtime
            .upgrade()
            .ok_or(ScheduleDomainError::DriverStopped)
    }
}

#[async_trait]
impl SurfaceScheduleSessionHost for RpcScheduleTargetAdapter {
    /// Its prompt and event deliveries admit through
    /// `accept_scheduled_runtime_input` on the calling task.
    fn decides_existing_admission(&self) -> bool {
        true
    }

    async fn probe_session_target(
        &self,
        binding: &SessionTargetBinding,
    ) -> Result<TargetProbeOutcome, ScheduleDomainError> {
        let runtime = self.upgrade_runtime()?;
        let Some(session_id) = binding.resolved_session_id() else {
            return Ok(TargetProbeOutcome::Ready);
        };

        // The session's state says Running while its first turn is being
        // promoted and while a turn of a stored session runs (the summary's
        // activity flag, which the service takes from the session's live
        // actor). Both are busy, so an occurrence of a schedule under
        // `skip_if_running` is skipped by its policy, as it is on the hosts
        // whose probe asks the session's read.
        // Row #98: a store fault on the live session-state read is a typed
        // failure, not "session absent" -> falling through to load_persisted.
        if let Some(info) = runtime
            .session_state(session_id)
            .await
            .map_err(rpc_to_schedule)?
        {
            return Ok(if info.state == SessionState::Running {
                TargetProbeOutcome::Busy {
                    detail: Some(format!("session still running: {session_id}")),
                }
            } else {
                TargetProbeOutcome::Ready
            });
        }

        // Presence and archive state, read body-free: a session another
        // process runs holds a provisional tail from its first round commit,
        // and a body read refuses throughout it.
        match super::committed_source_archived(&runtime.service, session_id)
            .await
            .map_err(|error| rpc_to_schedule(super::session_error_to_rpc(error)))?
        {
            Some(false) => Ok(TargetProbeOutcome::Ready),
            Some(true) | None => Ok(TargetProbeOutcome::Missing {
                detail: Some(format!("session not found: {session_id}")),
            }),
        }
    }

    async fn recover_session_target_identity(
        &self,
        binding: &SessionTargetBinding,
    ) -> Result<Option<IdentityTargetBinding>, ScheduleDomainError> {
        let runtime = self.upgrade_runtime()?;
        let Some(session_id) = binding.resolved_session_id() else {
            return Ok(None);
        };
        // The owner identity is committed metadata, which a running durable
        // run's provisional tail does not change: it reads the committed
        // snapshot.
        let session = runtime
            .service
            .load_committed_session_tolerating_tail(session_id)
            .await
            .map_err(|error| rpc_to_schedule(super::session_error_to_rpc(error)))?;
        try_recover_mob_member_identity_from_session_target(binding, session.as_ref())
    }

    async fn materialize_session(
        &self,
        occurrence: &Occurrence,
        create: &SessionMaterializationSpec,
    ) -> Result<SessionId, ScheduleDomainError> {
        let runtime = self.upgrade_runtime()?;
        let session_id = occurrence.materialized_session_id();
        Box::pin(runtime.materialize_scheduled_session(&session_id, create)).await
    }

    async fn deliver_prompt(
        &self,
        session_id: &SessionId,
        occurrence: &Occurrence,
        identity: &ScheduleDeliveryIdentity,
        dispatch: ScheduledPromptDispatch,
    ) -> Result<DeliveryDispatch, ScheduleDomainError> {
        let runtime = self.upgrade_runtime()?;
        runtime
            .deliver_scheduled_prompt(session_id, occurrence, identity, dispatch)
            .await
    }

    async fn deliver_event(
        &self,
        session_id: &SessionId,
        occurrence: &Occurrence,
        identity: &ScheduleDeliveryIdentity,
        dispatch: ScheduledEventDispatch,
    ) -> Result<DeliveryDispatch, ScheduleDomainError> {
        let runtime = self.upgrade_runtime()?;
        runtime
            .deliver_scheduled_event(session_id, occurrence, identity, dispatch)
            .await
    }

    /// The session service's own observation of the session's durable
    /// source: a committed archive says the session is durably gone, so its
    /// wake ends; a committed session is present; any other session gets no
    /// such fact and is probed.
    ///
    /// One committed session is never delivered a wake by this runtime: a
    /// help session it holds only as a stored record. Its help tools exist
    /// only in the live session that ran it, so the runtime does not rebuild
    /// it from storage (`SessionRuntime::validate_cold_resume`), and a
    /// wake admitted for it would be an input that ends without a turn. The
    /// standing states that from the same read: the session is neither live
    /// nor staged here and its stored record carries the help marker.
    async fn wake_session_standing(
        &self,
        session_id: &SessionId,
    ) -> Result<meerkat::surface::WakeSessionStanding, ScheduleDomainError> {
        let runtime = self.upgrade_runtime()?;
        let standing =
            meerkat::surface::observed_wake_session_standing(&runtime.service, session_id).await?;
        if !matches!(standing, meerkat::surface::WakeSessionStanding::Present) {
            return Ok(standing);
        }
        let stored = runtime
            .stored_session_not_live_here(session_id)
            .await
            .map_err(|error| ScheduleDomainError::Internal(error.message))?;
        Ok(
            match stored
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

    async fn deliver_wake_prompt(
        &self,
        session_id: &SessionId,
        identity: &ScheduleDeliveryIdentity,
        dispatch: ScheduledPromptDispatch,
    ) -> Result<WakePromptDelivery, ScheduleDomainError> {
        let runtime = self.upgrade_runtime()?;
        runtime
            .deliver_wake_prompt(session_id, identity, dispatch)
            .await
    }
}

impl SessionRuntime {
    pub async fn ensure_schedule_host_started(self: &Arc<Self>) -> Result<(), ScheduleDomainError> {
        if !schedule_host_supported(self.schedule_service.store().kind()) {
            return Ok(());
        }

        let mut slot = self.schedule_host.lock().await;
        // A runtime whose shutdown began has stopped its firing host for
        // good: a firing would admit work into a runtime that is stopping.
        // Read under the slot, so an arming that waited on the shutdown's
        // stop of the host does not start another one after it.
        if self.runtime_registration_fence.is_closing() {
            return Ok(());
        }
        if slot.as_ref().is_some_and(|handle| handle.is_running()) {
            return Ok(());
        }
        let stale_handle = slot.take();

        let session_host: Arc<dyn SurfaceScheduleSessionHost> =
            Arc::new(RpcScheduleTargetAdapter::new(self));
        // The host serves the waits of the store its agents' WorkGraph
        // tools write to: while it runs, it lends that store its timer.
        let shared_adapter = Arc::new(
            self.schedule_target_adapter(session_host)
                .with_workgraph_waits(self.workgraph_store()),
        );
        *slot = Some(spawn_schedule_host(
            self.schedule_service(),
            shared_adapter,
            self.schedule_owner_id(),
        ));
        drop(slot);
        if let Some(stale_handle) = stale_handle {
            stale_handle.shutdown().await;
        }
        Ok(())
    }

    /// The delivery adapter of this runtime's schedule host over
    /// `session_host`, with the runtime's mob host and the stock reader of
    /// what a wake refers to: a work item is read through the WorkGraph
    /// service the runtime's sessions' own tools read, as the wake's
    /// target. A runtime with no realm identity has no WorkGraph scope and
    /// attaches no reader.
    fn schedule_target_adapter(
        self: &Arc<Self>,
        session_host: Arc<dyn SurfaceScheduleSessionHost>,
    ) -> SharedScheduleTargetAdapter {
        let adapter = SharedScheduleTargetAdapter::new(
            self.schedule_service(),
            session_host,
            rpc_schedule_mob_host(self),
        );
        match self.workgraph_service() {
            Ok(workgraph) => {
                adapter.with_wake_reader(meerkat::surface::workgraph_schedule_wake_reader(
                    workgraph,
                    self.persistent_service(),
                ))
            }
            Err(_) => adapter,
        }
    }

    /// Arm the schedule firing host as soon as this runtime can execute
    /// agent work.
    ///
    /// The agent-facing `meerkat_schedule_*` tools installed at construction
    /// bind to THIS runtime's schedule service — so a schedule authored
    /// through them must have an in-process firing authority regardless of
    /// whether the embedder wired the RPC router (which arms eagerly at
    /// startup). Without this, a `SessionRuntime` embedded without the router
    /// hands agents a schedule store nothing drives: `meerkat_schedule_create`
    /// returns an id, the planner mints occurrences, and nothing ever claims
    /// them (field, 0.7.23: agent-authored schedules stranded pending 12h+
    /// past due while the embedder's own host drove a different store).
    ///
    /// Idempotent. The handle slot is the singular liveness authority: a
    /// finished supervisor is replaced on the next arming call rather than
    /// hidden behind a process-lifetime latch.
    pub(super) async fn arm_schedule_host_for_agent_tools(self: &Arc<Self>) {
        match self.ensure_schedule_host_started().await {
            Ok(()) => {}
            Err(error) => {
                tracing::warn!(
                    %error,
                    "failed to arm the schedule firing host; agent-authored schedules \
                     will not fire until it starts"
                );
            }
        }
    }

    pub(super) async fn shutdown_schedule_host(&self) {
        let mut slot = self.schedule_host.lock().await;
        let Some(handle) = slot.take() else {
            return;
        };
        drop(slot);
        handle.shutdown().await;
    }

    pub(super) async fn materialize_scheduled_session(
        self: &Arc<Self>,
        session_id: &SessionId,
        create: &SessionMaterializationSpec,
    ) -> Result<SessionId, ScheduleDomainError> {
        // Create-or-reuse is keyed solely by the occurrence-derived session
        // identity. A crash after materialization but before the schedule bind
        // must reopen this exact actor, never mint a second orphan.
        if self
            .session_state(session_id)
            .await
            .map_err(rpc_to_schedule)?
            .is_some()
        {
            return Ok(session_id.clone());
        }
        // Presence and archive state, read body-free: the session may be
        // running in another process, its provisional tail ahead of the
        // committed snapshot.
        match super::committed_source_archived(&self.service, session_id)
            .await
            .map_err(|error| rpc_to_schedule(super::session_error_to_rpc(error)))?
        {
            Some(true) => {
                return Err(ScheduleDomainError::InvalidSchedule(format!(
                    "materialized session is archived: {session_id}"
                )));
            }
            Some(false) => return Ok(session_id.clone()),
            None => {}
        }

        let mut build_config = scheduled_build_config(create)?;
        // Runtime-scoped fallbacks for facts the spec leaves unset.
        build_config.realm_id = build_config.realm_id.or_else(|| self.inner.realm_id());
        build_config.instance_id = build_config
            .instance_id
            .or_else(|| self.inner.instance_id());
        build_config.backend = build_config.backend.or_else(|| {
            self.inner
                .backend()
                .as_deref()
                .and_then(meerkat_core::RecoveryBackendKind::parse)
        });
        build_config.config_generation = if let Some(runtime) = self.config_runtime() {
            runtime.get().await.ok().map(|snapshot| snapshot.generation)
        } else {
            create.config_generation
        };
        if build_config.llm_client_override.is_none()
            && let Some(default_llm_client) = self.default_llm_client()
        {
            build_config.llm_client_override = Some(default_llm_client);
        }

        self.create_session_from_seed(
            Session::with_id(session_id.clone()),
            build_config,
            Some(create.labels.clone()),
            None,
            Vec::new(),
            true,
        )
        .await
        .map_err(|error| ScheduleDomainError::Internal(error.message))
    }

    /// Ready a session for a delivery of the schedule host: its runtime
    /// executor is attached, and its peer ingress is kept as it was.
    async fn ready_session_for_scheduled_delivery(
        self: &Arc<Self>,
        session_id: &SessionId,
    ) -> Result<(), ScheduleDomainError> {
        self.ready_session_for_scheduled_delivery_typed(session_id)
            .await
            .map_err(ScheduledSessionUnready::into_error)
    }

    /// The one body of [`Self::ready_session_for_scheduled_delivery`], with
    /// the hosting claim's refusal of a session another runtime owner serves
    /// kept typed for the wake's answer.
    async fn ready_session_for_scheduled_delivery_typed(
        self: &Arc<Self>,
        session_id: &SessionId,
    ) -> Result<(), ScheduledSessionUnready> {
        self.ensure_runtime_executor_typed(session_id)
            .await
            .map_err(ScheduledSessionUnready::from_executor)?;

        let comms_rt = self.service.comms_runtime(session_id).await;
        #[cfg(feature = "comms")]
        let peer_ingress_enabled = {
            let keep_alive = self
                .staged_or_persisted_keep_alive(session_id)
                .await
                .map_err(ScheduledSessionUnready::from_executor)?;
            self.preserve_existing_peer_ingress(session_id, keep_alive)
                .await
                .map_err(rpc_to_schedule)?
        };
        #[cfg(not(feature = "comms"))]
        let peer_ingress_enabled = false;
        if comms_rt.is_some() || peer_ingress_enabled {
            self.runtime_adapter
                .update_peer_ingress_context(session_id, peer_ingress_enabled, comms_rt)
                .await
                .map_err(|error| ScheduleDomainError::Internal(error.to_string()))?;
        }
        Ok(())
    }

    /// The same session delivery as [`Self::deliver_scheduled_prompt`], for
    /// a wake no occurrence fired: the session is readied as for a scheduled
    /// prompt and the prompt is admitted under the wake's own key. A wake
    /// delivered again under that key finds the first admission and admits
    /// nothing.
    ///
    /// A session another runtime owner serves is answered as one this host
    /// does not deliver the wake to, from the hosting claim's typed refusal:
    /// that owner's host delivers the wake, and no later pass of this host
    /// mends it. Every other refusal of the readying is answered as the
    /// error it is, so the wake stays owed and is asked again; a stored
    /// session whose durable run is withheld from resume is among them.
    async fn deliver_wake_prompt(
        self: &Arc<Self>,
        session_id: &SessionId,
        identity: &ScheduleDeliveryIdentity,
        dispatch: ScheduledPromptDispatch,
    ) -> Result<WakePromptDelivery, ScheduleDomainError> {
        if let Err(unready) = self
            .ready_session_for_scheduled_delivery_typed(session_id)
            .await
        {
            return unready.into_wake_answer(session_id);
        }
        admit_wake_prompt(identity, dispatch, |input| {
            self.runtime_adapter
                .accept_input_with_completion(session_id, input)
        })
        .await
        .map(WakePromptDelivery::admitted)
    }

    async fn deliver_scheduled_prompt(
        self: &Arc<Self>,
        session_id: &SessionId,
        occurrence: &Occurrence,
        identity: &ScheduleDeliveryIdentity,
        dispatch: ScheduledPromptDispatch,
    ) -> Result<DeliveryDispatch, ScheduleDomainError> {
        self.ready_session_for_scheduled_delivery(session_id)
            .await?;

        let turn_metadata = Some(
            meerkat_core::lifecycle::run_primitive::RuntimeTurnMetadata {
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
                additional_instructions: (!dispatch.additional_instructions.is_empty()).then(
                    || {
                        dispatch
                            .additional_instructions
                            .iter()
                            .map(|body| {
                                meerkat_core::lifecycle::run_primitive::TurnInstruction {
                                    kind: meerkat_core::lifecycle::run_primitive::TurnInstructionKind::Host,
                                    body: body.clone(),
                                }
                            })
                            .collect()
                    },
                ),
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
            },
        );
        let mut prompt_input =
            meerkat_runtime::PromptInput::from_content_input(dispatch.prompt, turn_metadata);
        prompt_input.header.source = meerkat_runtime::InputOrigin::System;
        prompt_input.header.idempotency_key = Some(meerkat_runtime::IdempotencyKey::new(
            schedule_runtime_delivery_idempotency_key(
                self.runtime_adapter.as_ref(),
                session_id,
                occurrence,
                &identity.idempotency_key,
            )
            .await?,
        ));
        prompt_input.header.correlation_id = Some(schedule_runtime_correlation_id(identity)?);

        accept_scheduled_runtime_input(
            self.runtime_adapter.as_ref(),
            session_id,
            occurrence,
            identity,
            meerkat_runtime::Input::Prompt(prompt_input),
            dispatch.materialized_session_id,
            ScheduleAdmissionFence::Unfenced,
            |input| {
                self.runtime_adapter
                    .accept_input_with_completion(session_id, input)
            },
        )
        .await
    }

    async fn deliver_scheduled_event(
        self: &Arc<Self>,
        session_id: &SessionId,
        occurrence: &Occurrence,
        identity: &ScheduleDeliveryIdentity,
        dispatch: ScheduledEventDispatch,
    ) -> Result<DeliveryDispatch, ScheduleDomainError> {
        self.ready_session_for_scheduled_delivery(session_id)
            .await?;

        let input = meerkat_runtime::Input::ExternalEvent(meerkat_runtime::ExternalEventInput {
            objective_id: None,
            header: meerkat_runtime::input::InputHeader {
                ingress_context: None,
                retained_resume: None,
                authority_association: None,
                id: meerkat_core::lifecycle::InputId::new(),
                timestamp: chrono::Utc::now(),
                source: meerkat_runtime::InputOrigin::External {
                    source_name: format!("schedule:{}", occurrence.schedule_id),
                },
                durability: meerkat_runtime::input::InputDurability::Durable,
                visibility: meerkat_runtime::input::InputVisibility::default(),
                idempotency_key: Some(meerkat_runtime::IdempotencyKey::new(
                    schedule_runtime_delivery_idempotency_key(
                        self.runtime_adapter.as_ref(),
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
            self.runtime_adapter.as_ref(),
            session_id,
            occurrence,
            identity,
            input,
            dispatch.materialized_session_id,
            ScheduleAdmissionFence::Unfenced,
            |input| {
                self.runtime_adapter
                    .accept_queued_external_event_with_turn_context(
                        session_id,
                        input,
                        turn_context.clone(),
                    )
            },
        )
        .await
    }

    fn schedule_owner_id(&self) -> String {
        let realm_owned = self.inner.realm_id();
        let realm = realm_owned.as_ref().map(|r| r.as_str()).unwrap_or("realm");
        let instance_owned = self.inner.instance_id();
        let instance = instance_owned.as_deref().unwrap_or("rpc");
        format!("rpc-scheduler:{realm}:{instance}")
    }
}

fn rpc_to_schedule(error: crate::protocol::RpcError) -> ScheduleDomainError {
    ScheduleDomainError::Internal(error.message)
}

/// Why a session is not ready for a delivery of the schedule host.
enum ScheduledSessionUnready {
    /// Another runtime owner serves the session: the hosting claim's typed
    /// refusal, kept as the session error it is.
    ServedElsewhere(Box<meerkat_core::service::SessionError>),
    /// Readying it failed in another way.
    Failed(ScheduleDomainError),
}

impl From<ScheduleDomainError> for ScheduledSessionUnready {
    fn from(error: ScheduleDomainError) -> Self {
        Self::Failed(error)
    }
}

impl ScheduledSessionUnready {
    /// A refusal of the executor's readying, by the typed class of the
    /// session error where it is one, never by an error's text.
    fn from_executor(unready: super::RuntimeExecutorUnready) -> Self {
        match unready {
            super::RuntimeExecutorUnready::SessionRead(error) => {
                Self::Failed(meerkat::surface::schedule_session_read_error(*error))
            }
            super::RuntimeExecutorUnready::ColdAttach(error)
                if matches!(
                    error.primary_error(),
                    meerkat_core::service::SessionError::ServedElsewhere { .. }
                ) =>
            {
                Self::ServedElsewhere(error)
            }
            other => Self::Failed(rpc_to_schedule(other.into_rpc())),
        }
    }

    /// What a delivery of a fired occurrence is answered: the error the
    /// readying's RPC answer carries, as before.
    fn into_error(self) -> ScheduleDomainError {
        match self {
            Self::ServedElsewhere(error) => rpc_to_schedule(super::session_error_to_rpc(*error)),
            Self::Failed(error) => error,
        }
    }

    /// What a wake no occurrence fired is answered: a session another
    /// runtime owner serves as one this host does not deliver the wake to,
    /// any other refusal as the error it is.
    fn into_wake_answer(
        self,
        session_id: &SessionId,
    ) -> Result<WakePromptDelivery, ScheduleDomainError> {
        match self {
            Self::ServedElsewhere(_) => Ok(WakePromptDelivery::never_delivered_here(format!(
                "session {session_id} is served by another runtime owner on this realm: this host makes no second live copy of it for a wake"
            ))),
            Self::Failed(error) => Err(error),
        }
    }
}

/// What a scheduled mob target hears while the RPC host has no mob state.
#[cfg(feature = "mob")]
const MOB_STATE_UNAVAILABLE: &str = "mob state unavailable on RPC host";

/// The RPC host's scheduled mob targets, served by the runtime's current mob
/// state, resolved once per operation and held only for that operation.
///
/// The schedule service keeps this host for its create-time identity probe
/// for as long as any clone of the service lives, and the session builder's
/// schedule tools hold such a clone. Holding the mob state itself here would
/// keep the state alive past shutdown, and with it the session service, the
/// runtime machine and this runtime. Like the session host, it holds the
/// runtime weakly and reports a gone runtime as a stopped driver; a live
/// runtime without a mob state answers as the unavailable host does.
#[cfg(feature = "mob")]
struct RpcScheduleMobHost {
    runtime: Weak<SessionRuntime>,
}

#[cfg(feature = "mob")]
impl RpcScheduleMobHost {
    fn current(&self) -> Result<Box<dyn SurfaceScheduleMobHost>, ScheduleDomainError> {
        let runtime = self
            .runtime
            .upgrade()
            .ok_or(ScheduleDomainError::DriverStopped)?;
        Ok(match runtime.mob_state() {
            Some(state) => Box::new(MobMcpScheduleHost::new(state)),
            None => Box::new(NoopScheduleMobHost::new(MOB_STATE_UNAVAILABLE)),
        })
    }
}

#[cfg(feature = "mob")]
#[async_trait]
impl SurfaceScheduleMobHost for RpcScheduleMobHost {
    async fn probe_mob_target(
        &self,
        binding: &meerkat::MobTargetBinding,
    ) -> Result<TargetProbeOutcome, ScheduleDomainError> {
        let host = self.current()?;
        host.probe_mob_target(binding).await
    }

    async fn deliver_mob_target(
        &self,
        occurrence: &Occurrence,
        identity: &ScheduleDeliveryIdentity,
        binding: &meerkat::MobTargetBinding,
    ) -> Result<DeliveryDispatch, ScheduleDomainError> {
        let host = self.current()?;
        host.deliver_mob_target(occurrence, identity, binding).await
    }

    async fn probe_identity_target(
        &self,
        binding: &IdentityTargetBinding,
    ) -> Result<Option<TargetProbeOutcome>, ScheduleDomainError> {
        let host = self.current()?;
        host.probe_identity_target(binding).await
    }

    async fn resolve_identity_target(
        &self,
        binding: &IdentityTargetBinding,
    ) -> Result<Option<SessionId>, ScheduleDomainError> {
        let host = self.current()?;
        host.resolve_identity_target(binding).await
    }

    async fn deliver_identity_target(
        &self,
        occurrence: &Occurrence,
        identity: &ScheduleDeliveryIdentity,
        binding: &IdentityTargetBinding,
    ) -> Result<Option<DeliveryDispatch>, ScheduleDomainError> {
        let host = self.current()?;
        host.deliver_identity_target(occurrence, identity, binding)
            .await
    }

    /// A wake outside a fired occurrence goes to the current mob host: it
    /// owns the member's lane, and the trait's default would own no
    /// identity.
    async fn deliver_identity_wake(
        &self,
        schedule_id: &meerkat::ScheduleId,
        identity: &ScheduleDeliveryIdentity,
        binding: &IdentityTargetBinding,
    ) -> Result<Option<meerkat::surface::IdentityWakeDelivery>, ScheduleDomainError> {
        let host = self.current()?;
        host.deliver_identity_wake(schedule_id, identity, binding)
            .await
    }

    /// The wake goes to the current mob host with the occurrence: a host
    /// that carries a member's wake is handed it here, where the trait's
    /// default would make this wrapper's own released deliveries.
    async fn deliver_owned_occurrence_with_wake(
        &self,
        occurrence: &Occurrence,
        identity: &ScheduleDeliveryIdentity,
        wake: &meerkat::surface::ScheduledWake<'_>,
    ) -> Result<Option<DeliveryDispatch>, ScheduleDomainError> {
        let host = self.current()?;
        host.deliver_owned_occurrence_with_wake(occurrence, identity, wake)
            .await
    }

    /// A redelivery is the current mob host's to decide: its existing-only
    /// answer reads the mob's durable external-delivery record, where the
    /// trait default answers an unproven late one not admitted unread. A
    /// gone runtime cannot show whether the earlier attempt was admitted,
    /// so the occurrence stays reclaimable.
    async fn deliver_existing_mob_target(
        &self,
        occurrence: &Occurrence,
        identity: &ScheduleDeliveryIdentity,
        binding: &meerkat::MobTargetBinding,
        existing: meerkat::ExistingDelivery,
    ) -> Result<meerkat::ExistingDeliveryAnswer, ScheduleDomainError> {
        let host = self.current().map_err(redelivery_mob_host_unavailable)?;
        host.deliver_existing_mob_target(occurrence, identity, binding, existing)
            .await
    }

    async fn deliver_existing_identity_target(
        &self,
        occurrence: &Occurrence,
        identity: &ScheduleDeliveryIdentity,
        binding: &IdentityTargetBinding,
        existing: meerkat::ExistingDelivery,
    ) -> Result<Option<meerkat::ExistingDeliveryAnswer>, ScheduleDomainError> {
        let host = self.current().map_err(redelivery_mob_host_unavailable)?;
        host.deliver_existing_identity_target(occurrence, identity, binding, existing)
            .await
    }

    /// Whether a member's mob is held is the current mob host's to state.
    /// A gone runtime cannot say.
    async fn identity_holding(
        &self,
        binding: &IdentityTargetBinding,
    ) -> meerkat::surface::MobIdentityHolding {
        match self.current() {
            Ok(host) => host.identity_holding(binding).await,
            Err(_) => meerkat::surface::MobIdentityHolding::CannotSay,
        }
    }

    /// Which member of a mob a name names is the current mob state's to
    /// say. A live runtime that holds no mob state now (the state is being
    /// composed, or the runtime is shutting down) cannot read any mob's
    /// membership now, and that is no statement about the name: the answer
    /// of a host that has no mobs, that no member is named, would let a
    /// wake end that a member is still owed. A gone runtime cannot say.
    async fn member_named(&self, mob_id: &str, name: &str) -> meerkat::surface::MobMemberNamed {
        use meerkat::surface::MobMemberNamed;
        let Some(runtime) = self.runtime.upgrade() else {
            return MobMemberNamed::CannotSay;
        };
        match runtime.mob_state() {
            Some(state) => {
                MobMcpScheduleHost::new(state)
                    .member_named(mob_id, name)
                    .await
            }
            None => MobMemberNamed::NotNow,
        }
    }
}

/// The schedule error of a redelivery whose mob host is gone.
#[cfg(feature = "mob")]
fn redelivery_mob_host_unavailable(error: ScheduleDomainError) -> ScheduleDomainError {
    ScheduleDomainError::DeliveryRepairDeferred {
        detail: format!("mob host is unavailable for a redelivery: {error}"),
    }
}

fn rpc_schedule_mob_host(runtime: &Arc<SessionRuntime>) -> Arc<dyn SurfaceScheduleMobHost> {
    #[cfg(feature = "mob")]
    {
        Arc::new(RpcScheduleMobHost {
            runtime: Arc::downgrade(runtime),
        })
    }

    #[cfg(not(feature = "mob"))]
    {
        let _ = runtime;
        Arc::new(NoopScheduleMobHost::new(
            "scheduled mob targets require the mob feature on the RPC host",
        ))
    }
}

#[cfg(test)]
#[allow(clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use meerkat_core::skills::{SkillKey, SkillName, SourceUuid};

    fn fixture_skill_key(name: &str) -> SkillKey {
        let skill_name = match SkillName::parse(name) {
            Ok(skill_name) => skill_name,
            Err(err) => unreachable!("static skill fixture is invalid: {err}"),
        };
        SkillKey::new(SourceUuid::builtin(), skill_name)
    }

    #[test]
    fn scheduled_executor_defers_unavailable_session_read_before_rpc_conversion() {
        use crate::session_runtime::RuntimeExecutorUnready;
        use meerkat_core::service::SessionError;
        let offline = || {
            SessionError::Store(Box::new(meerkat_runtime::RuntimeStoreError::Unavailable(
                "offline".into(),
            )))
        };
        let read = RuntimeExecutorUnready::session_read(offline());
        assert!(matches!(
            ScheduledSessionUnready::from_executor(read).into_error(),
            ScheduleDomainError::DeliveryRepairDeferred { .. }
        ));
        // Ordinary RPC calls retain their transport error.
        let before = crate::session_runtime::session_error_to_rpc(offline());
        let after = RuntimeExecutorUnready::session_read(offline()).into_rpc();
        assert_eq!(
            (before.code, before.message, before.data),
            (after.code, after.message, after.data)
        );
    }

    fn materialization_spec() -> SessionMaterializationSpec {
        SessionMaterializationSpec {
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
        }
    }

    #[test]
    fn scheduled_build_config_forwards_preload_skill_keys() {
        // Delivery pin for the typed pass-through: scheduled-session preload
        // skills reach the build config instead of being discarded.
        let key = fixture_skill_key("email");
        let mut create = materialization_spec();
        create.preload_skills = vec![key.clone()];

        let build = scheduled_build_config(&create).expect("valid spec");

        assert_eq!(build.preload_skills, Some(vec![key]));
    }

    #[test]
    fn scheduled_build_config_empty_preload_skills_normalizes_to_none() {
        let build = scheduled_build_config(&materialization_spec()).expect("valid spec");
        assert_eq!(build.preload_skills, None);
    }

    #[test]
    fn scheduled_build_config_uses_only_materialization_system_prompt() {
        let mut create = materialization_spec();
        create.system_prompt = Some("spec prompt".to_string());
        let build = scheduled_build_config(&create).expect("valid spec");
        assert_eq!(
            build.system_prompt,
            meerkat::SystemPromptOverride::Set("spec prompt".to_string())
        );

        let build = scheduled_build_config(&materialization_spec()).expect("valid spec");
        assert!(build.system_prompt.is_inherit());
    }

    /// The schedule service keeps its schedule host's mob host (through the
    /// create-time identity probe) for as long as anything holds the service,
    /// and the mob state holds the service through its own session service.
    /// A runtime that armed its schedule host with a mob state, then shut
    /// down and was dropped, releases that mob state and its machine (and so
    /// the machine's execution custody), so the realm can be reopened in the
    /// same process.
    #[cfg(feature = "mob")]
    #[tokio::test]
    async fn shutdown_releases_the_mob_state_its_schedule_host_targets() {
        let temp = tempfile::tempdir().expect("tempdir");
        let (_, bundle) = meerkat::open_realm_persistence_in(
            temp.path(),
            "schedule-mob-host",
            Some(meerkat_store::RealmBackend::Sqlite),
            None,
        )
        .await
        .expect("realm persistence");
        let machine = bundle.runtime_adapter();
        let config_store: Arc<dyn meerkat_core::ConfigStore> =
            Arc::new(meerkat_core::MemoryConfigStore::new(
                meerkat_core::Config::default(),
                meerkat_models::canonical(),
            ));
        let runtime = Arc::new(
            SessionRuntime::new_with_config_store(
                meerkat::AgentFactory::new(temp.path().join("sessions")),
                meerkat_core::Config::default(),
                Arc::clone(&config_store),
                1,
                bundle,
                crate::router::NotificationSink::noop(),
            )
            .expect("compose the RPC session runtime"),
        );
        let mob_state =
            crate::router::compose_rpc_mob_state(&runtime, &config_store, None).expect("mob state");
        let released = Arc::downgrade(&mob_state);
        runtime.set_mob_state(mob_state);
        runtime
            .ensure_schedule_host_started()
            .await
            .expect("schedule host");

        runtime.try_shutdown().await.expect("shutdown");
        drop(runtime);

        assert_eq!(released.strong_count(), 0, "the mob state is released");
        assert_eq!(
            Arc::strong_count(&machine),
            1,
            "only this test still holds the machine"
        );
    }

    /// One occurrence of a schedule firing `target`.
    #[cfg(feature = "mob")]
    fn scheduled_occurrence(target: meerkat::TargetBinding) -> Occurrence {
        let schedule = meerkat::Schedule::new(meerkat::CreateScheduleRequest {
            name: Some("rpc-mob-redelivery".to_string()),
            description: None,
            trigger: meerkat::TriggerSpec::Interval(meerkat::IntervalTriggerSpec {
                start_at_utc: chrono::Utc::now(),
                every_seconds: 60,
                end_at_utc: None,
            }),
            target,
            misfire_policy: meerkat::MisfirePolicy::Skip,
            overlap_policy: meerkat::OverlapPolicy::SkipIfRunning,
            missing_target_policy: meerkat::MissingTargetPolicy::Skip,
            labels: Default::default(),
            planning_horizon_days: None,
            planning_horizon_occurrences: None,
        })
        .expect("a mob schedule");
        Occurrence::planned_from_schedule(
            &schedule,
            meerkat::OccurrenceOrdinal(0),
            chrono::Utc::now(),
        )
        .expect("the occurrence plans")
    }

    /// The durable external-delivery record a first attempt leaves in mob
    /// `ops`: its Begin under the occurrence's stable identity, then its
    /// completed terminal.
    #[cfg(feature = "mob")]
    async fn record_completed_ops_delivery(
        mob_state: &meerkat_mob_mcp::MobMcpState,
        identity: &ScheduleDeliveryIdentity,
        target_kind: meerkat_mob::MobExternalDeliveryTargetKind,
        canonical_action: &str,
    ) {
        let intent = meerkat_mob::MobExternalDeliveryIntent::new(
            meerkat_mob::MobId::from("ops"),
            meerkat_mob::MobExternalDeliveryIdentity::new(
                identity.idempotency_key.clone(),
                identity.correlation_id.clone(),
            )
            .expect("the occurrence's delivery identity"),
            target_kind,
            canonical_action.as_bytes(),
        )
        .expect("the first attempt's intent");
        assert_eq!(
            mob_state
                .mob_begin_external_delivery(&intent)
                .await
                .expect("the first attempt's Begin"),
            meerkat_mob::MobExternalDeliveryBeginOutcome::Begun
        );
        mob_state
            .mob_complete_external_delivery(
                &intent,
                &meerkat_mob::MobExternalDeliveryTerminal::Completed,
            )
            .await
            .expect("the first attempt's terminal");
    }

    /// A session host for the wake row: the mob host delivers its
    /// occurrence, so nothing reaches this one.
    #[cfg(feature = "mob")]
    struct NoSessionDeliveries;

    #[cfg(feature = "mob")]
    #[async_trait::async_trait]
    impl meerkat::surface::SurfaceScheduleSessionHost for NoSessionDeliveries {
        async fn probe_session_target(
            &self,
            _binding: &meerkat::SessionTargetBinding,
        ) -> Result<meerkat::TargetProbeOutcome, meerkat::ScheduleDomainError> {
            Ok(meerkat::TargetProbeOutcome::Ready)
        }

        async fn materialize_session(
            &self,
            _occurrence: &meerkat::Occurrence,
            _create: &meerkat::SessionMaterializationSpec,
        ) -> Result<meerkat_core::types::SessionId, meerkat::ScheduleDomainError> {
            Err(meerkat::ScheduleDomainError::Internal(
                "the wake row materializes no session".to_string(),
            ))
        }

        async fn deliver_prompt(
            &self,
            _session_id: &meerkat_core::types::SessionId,
            _occurrence: &meerkat::Occurrence,
            _identity: &meerkat::ScheduleDeliveryIdentity,
            _dispatch: meerkat::surface::ScheduledPromptDispatch,
        ) -> Result<meerkat::DeliveryDispatch, meerkat::ScheduleDomainError> {
            Err(meerkat::ScheduleDomainError::Internal(
                "the wake row delivers to no session".to_string(),
            ))
        }

        async fn deliver_event(
            &self,
            _session_id: &meerkat_core::types::SessionId,
            _occurrence: &meerkat::Occurrence,
            _identity: &meerkat::ScheduleDeliveryIdentity,
            _dispatch: meerkat::surface::ScheduledEventDispatch,
        ) -> Result<meerkat::DeliveryDispatch, meerkat::ScheduleDomainError> {
            Err(meerkat::ScheduleDomainError::Internal(
                "the wake row delivers to no session".to_string(),
            ))
        }
    }

    /// The wake reader of the wake row: it answers one text for every work
    /// item and records as which session it was asked.
    #[cfg(feature = "mob")]
    struct RecordingWakeReader {
        asked_as: Arc<std::sync::Mutex<Vec<meerkat_core::types::SessionId>>>,
    }

    #[cfg(feature = "mob")]
    #[async_trait::async_trait]
    impl meerkat::ScheduleWakeReader for RecordingWakeReader {
        async fn read_work_item(
            &self,
            target: &meerkat_core::types::SessionId,
            _id: &str,
        ) -> meerkat::ScheduleWakeRead {
            self.asked_as
                .lock()
                .expect("asked lock")
                .push(target.clone());
            meerkat::ScheduleWakeRead::Current {
                text: "status: as the member reads it".to_string(),
            }
        }
    }

    /// Seat member `deploy-monitor` in a new mob `ops-wake` of an in-memory
    /// mob state, create a schedule that sends to it and reads a work item
    /// at its wake, and deliver the schedule's first occurrence through an
    /// adapter over `mob_host`. Answers the member's session and the
    /// sessions the wake's reader was asked as.
    #[cfg(feature = "mob")]
    async fn deliver_a_members_wake_through(
        mob_state: &Arc<meerkat_mob_mcp::MobMcpState>,
        mob_host: Arc<dyn SurfaceScheduleMobHost>,
    ) -> (
        meerkat_core::types::SessionId,
        Vec<meerkat_core::types::SessionId>,
    ) {
        let member = meerkat_mob::AgentIdentity::from("deploy-monitor");
        let mob_id = meerkat_mob::MobId::from("ops-wake");
        mob_state
            .mob_spawn(
                &mob_id,
                meerkat_mob::ProfileName::from("worker"),
                member.clone(),
                Some(meerkat_mob::MobRuntimeMode::TurnDriven),
                None,
                None,
            )
            .await
            .expect("the member is seated");
        let member_session = mob_state
            .mob_resolve_bridge_session_id(&mob_id, &member)
            .await
            .expect("the member's session is read")
            .expect("the member has a session");
        let store =
            Arc::new(meerkat::MemoryScheduleStore::new()) as Arc<dyn meerkat::ScheduleStore>;
        let service = meerkat::ScheduleService::new(store);
        let asked_as = Arc::new(std::sync::Mutex::new(Vec::new()));
        let adapter = meerkat::surface::SharedScheduleTargetAdapter::new(
            service.clone(),
            Arc::new(NoSessionDeliveries),
            mob_host,
        )
        .with_wake_reader(Arc::new(RecordingWakeReader {
            asked_as: Arc::clone(&asked_as),
        }));
        let schedule = service
            .create_with_options(
                meerkat::CreateScheduleRequest {
                    name: Some("member-wake".to_string()),
                    description: None,
                    trigger: meerkat::TriggerSpec::Interval(meerkat::IntervalTriggerSpec {
                        start_at_utc: chrono::Utc::now(),
                        every_seconds: 60,
                        end_at_utc: None,
                    }),
                    target: meerkat::TargetBinding::Mob(Box::new(
                        meerkat::MobTargetBinding::Member {
                            mob_id: "ops-wake".to_string(),
                            member_id: "deploy-monitor".to_string(),
                            action: meerkat::ScheduledMobAction::Send {
                                content: "Check deploy state.".to_string().into(),
                                render_metadata: None,
                            },
                        },
                    )),
                    misfire_policy: meerkat::MisfirePolicy::Skip,
                    overlap_policy: meerkat::OverlapPolicy::AllowConcurrent,
                    missing_target_policy: meerkat::MissingTargetPolicy::Skip,
                    labels: Default::default(),
                    planning_horizon_days: Some(1),
                    planning_horizon_occurrences: Some(1),
                },
                &meerkat::ScheduleDefinitionOptions::default()
                    .with_read_at_wake(vec![meerkat::ScheduleWakeReference::work_item("item-1")]),
            )
            .await
            .expect("schedule create");
        let occurrence = service
            .list_occurrences(&schedule.schedule_id)
            .await
            .expect("list occurrences")
            .into_iter()
            .next()
            .expect("the create planned an occurrence");
        let identity = meerkat::ScheduleDeliveryIdentity::for_occurrence(&occurrence);
        let dispatch =
            meerkat::ScheduleTargetDelivery::deliver_occurrence(&adapter, &occurrence, &identity)
                .await
                .expect("delivery dispatch");
        let terminal = dispatch.completion.await.expect("delivery completion");
        assert_eq!(
            terminal.phase,
            meerkat::OccurrencePhase::Completed,
            "the member takes the wake: {terminal:?}"
        );
        let asked = asked_as.lock().expect("asked lock").clone();
        (member_session, asked)
    }

    /// The RPC host's mob host hands a scheduled wake on to the mob host it
    /// wraps: a member's wake is composed for that member, so the
    /// schedule's work item is read once, as the member's current session.
    /// The trait's default the wrapper fell back to made the wrapper's own
    /// released delivery, and nothing was read for the wake.
    #[cfg(feature = "mob")]
    #[tokio::test]
    async fn a_members_scheduled_wake_reaches_the_mob_host_through_the_rpc_mob_host() {
        let temp = tempfile::tempdir().expect("tempdir");
        let (_, bundle) = meerkat::open_realm_persistence_in(
            temp.path(),
            "schedule-member-wake",
            Some(meerkat_store::RealmBackend::Sqlite),
            None,
        )
        .await
        .expect("realm persistence");
        let config_store: Arc<dyn meerkat_core::ConfigStore> =
            Arc::new(meerkat_core::MemoryConfigStore::new(
                meerkat_core::Config::default(),
                meerkat_models::canonical(),
            ));
        let runtime = Arc::new(
            SessionRuntime::new_with_config_store(
                meerkat::AgentFactory::new(temp.path().join("sessions")),
                meerkat_core::Config::default(),
                config_store,
                1,
                bundle,
                crate::router::NotificationSink::noop(),
            )
            .expect("compose the RPC session runtime"),
        );
        let mob_state = meerkat_mob_mcp::MobMcpState::new_in_memory();
        let definition: meerkat_mob::MobDefinition = serde_json::from_value(serde_json::json!({
            "id": "ops-wake",
            "profiles": {
                "worker": {
                    "model": "gpt-5.4",
                    "external_addressable": true,
                    "tools": { "comms": true }
                }
            }
        }))
        .expect("test mob definition should decode");
        mob_state
            .mob_create_definition(definition)
            .await
            .expect("the mob is created");
        runtime.set_mob_state(Arc::clone(&mob_state));

        let (member_session, asked_as) =
            deliver_a_members_wake_through(&mob_state, rpc_schedule_mob_host(&runtime)).await;

        assert_eq!(
            asked_as,
            vec![member_session],
            "the wake reached the mob host: its item is read once, as the member"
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

    /// The RPC runtime's schedule host reads the work item a wake refers to
    /// as the wake's target: a session that is live in the runtime is
    /// handed the item as its own `workgraph_get` answers it, through the
    /// adapter the runtime composes and the runtime's own session host.
    #[tokio::test(flavor = "multi_thread")]
    async fn the_rpc_host_hands_a_live_session_the_work_item_its_wake_refers_to() {
        use meerkat::ScheduleTargetDelivery as _;
        let temp = tempfile::tempdir().expect("tempdir");
        let (_, bundle) = meerkat::open_realm_persistence_in(
            temp.path(),
            "schedule-wake-read",
            Some(meerkat_store::RealmBackend::Sqlite),
            None,
        )
        .await
        .expect("realm persistence");
        let config_store: Arc<dyn meerkat_core::ConfigStore> =
            Arc::new(meerkat_core::MemoryConfigStore::new(
                meerkat_core::Config::default(),
                meerkat_models::canonical(),
            ));
        let runtime = Arc::new(
            SessionRuntime::new_with_config_store(
                meerkat::AgentFactory::new(temp.path().join("sessions")).workgraph(true),
                meerkat_core::Config::default(),
                config_store,
                4,
                bundle,
                crate::router::NotificationSink::noop(),
            )
            .expect("compose the RPC session runtime"),
        );
        runtime.set_realm_context(
            Some(meerkat_core::connection::RealmId::parse("schedule-wake-read").expect("realm id")),
            None,
            Some("sqlite".to_string()),
        );
        runtime.set_default_llm_client(Some(Arc::new(meerkat_client::TestClient::default())));
        let session_id = runtime
            .create_or_resume_session_without_turn(
                AgentBuildConfig::new("gpt-5.4"),
                None,
                None,
                Default::default(),
            )
            .await
            .expect("an idle session is materialized live");
        let workgraph = runtime
            .workgraph_service()
            .expect("the runtime's WorkGraph");
        let created = meerkat::handle_unscoped_workgraph_tools_call(
            &workgraph,
            "workgraph_create",
            &serde_json::json!({ "title": "the item a wake refers to" }),
        )
        .await
        .expect("the item is created");
        let id = created["item"]["id"].as_str().expect("the item's id");
        let own_read = meerkat::handle_unscoped_workgraph_tools_call(
            &workgraph,
            "workgraph_get",
            &serde_json::json!({ "id": id }),
        )
        .await
        .expect("the item is read")
        .to_string();

        let schedule_service = runtime.schedule_service();
        let schedule = schedule_service
            .create_with_options(
                meerkat::CreateScheduleRequest {
                    name: Some("rpc-wake-reads-the-item".to_string()),
                    description: None,
                    trigger: meerkat::TriggerSpec::Interval(meerkat::IntervalTriggerSpec {
                        start_at_utc: chrono::Utc::now(),
                        every_seconds: 60,
                        end_at_utc: None,
                    }),
                    target: meerkat::TargetBinding::session(SessionTargetBinding::ExactSession {
                        session_id: session_id.clone(),
                        action: meerkat::ScheduledSessionAction::Prompt {
                            prompt: meerkat_core::ContentInput::Text(
                                "look at the item".to_string(),
                            ),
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
        let occurrence = schedule_service
            .list_occurrences(&schedule.schedule_id)
            .await
            .expect("list occurrences")
            .into_iter()
            .next()
            .expect("the create planned an occurrence");

        let contexts = Arc::new(std::sync::Mutex::new(Vec::new()));
        let adapter = runtime.schedule_target_adapter(Arc::new(KeepingWakeContexts {
            host: RpcScheduleTargetAdapter::new(&runtime),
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

    /// The RPC host's mob host forwards a redelivery to the mob host it
    /// wraps, so a late one reads the mob's durable external-delivery
    /// record: a mob target and a mob member's identity whose first attempt
    /// mob `ops` recorded answer from that record (the mob has no member, so
    /// only the record can complete them). The trait defaults the wrapper
    /// fell back to answered both not admitted without the read.
    #[cfg(feature = "mob")]
    #[tokio::test]
    async fn late_redeliveries_read_the_mob_record_through_the_rpc_mob_host() {
        let temp = tempfile::tempdir().expect("tempdir");
        let (_, bundle) = meerkat::open_realm_persistence_in(
            temp.path(),
            "schedule-mob-redelivery",
            Some(meerkat_store::RealmBackend::Sqlite),
            None,
        )
        .await
        .expect("realm persistence");
        let config_store: Arc<dyn meerkat_core::ConfigStore> =
            Arc::new(meerkat_core::MemoryConfigStore::new(
                meerkat_core::Config::default(),
                meerkat_models::canonical(),
            ));
        let runtime = Arc::new(
            SessionRuntime::new_with_config_store(
                meerkat::AgentFactory::new(temp.path().join("sessions")),
                meerkat_core::Config::default(),
                config_store,
                1,
                bundle,
                crate::router::NotificationSink::noop(),
            )
            .expect("compose the RPC session runtime"),
        );
        let mob_state = meerkat_mob_mcp::MobMcpState::new_in_memory();
        let definition: meerkat_mob::MobDefinition = serde_json::from_value(serde_json::json!({
            "id": "ops",
            "profiles": {
                "worker": {
                    "model": "gpt-5.4",
                    "external_addressable": true,
                    "tools": { "comms": true }
                }
            }
        }))
        .expect("test mob definition should decode");
        mob_state
            .mob_create_definition(definition)
            .await
            .expect("the mob that recorded the first attempts");
        runtime.set_mob_state(Arc::clone(&mob_state));
        let host = rpc_schedule_mob_host(&runtime);

        let mob_target = meerkat::MobTargetBinding::Member {
            mob_id: "ops".to_string(),
            member_id: "deploy-monitor".to_string(),
            action: meerkat::ScheduledMobAction::Send {
                content: "Check deploy state.".to_string().into(),
                render_metadata: None,
            },
        };
        let occurrence =
            scheduled_occurrence(meerkat::TargetBinding::Mob(Box::new(mob_target.clone())));
        let identity = ScheduleDeliveryIdentity::for_occurrence(&occurrence);
        record_completed_ops_delivery(
            &mob_state,
            &identity,
            meerkat_mob::MobExternalDeliveryTargetKind::MemberSend,
            &mob_target.stable_key().expect("stable mob target key"),
        )
        .await;
        let answer = host
            .deliver_existing_mob_target(
                &occurrence,
                &identity,
                &mob_target,
                meerkat::ExistingDelivery::UnprovenLate,
            )
            .await
            .expect("the mob host's record read answers");
        let meerkat::ExistingDeliveryAnswer::Dispatch(dispatch) = answer else {
            panic!("a recorded mob delivery replays from its record");
        };
        assert_eq!(
            dispatch.receipt.stage,
            meerkat::DeliveryReceiptStage::DispatchAccepted
        );
        assert_eq!(
            dispatch.completion.await.expect("replay completion").phase,
            meerkat::OccurrencePhase::Completed
        );

        let identity_target = IdentityTargetBinding::resumable(
            meerkat::surface::mob_member_schedule_identity(&meerkat_core::MobMemberBinding {
                mob_id: "ops".to_string(),
                role: "worker".to_string(),
                member: "deploy-monitor".to_string(),
            }),
            meerkat::ScheduledSessionAction::Prompt {
                prompt: "Check deploy state.".to_string().into(),
                system_prompt: None,
                render_metadata: None,
                skill_refs: Vec::new(),
                additional_instructions: Vec::new(),
            },
        );
        let occurrence = scheduled_occurrence(meerkat::TargetBinding::Identity(Box::new(
            identity_target.clone(),
        )));
        let identity = ScheduleDeliveryIdentity::for_occurrence(&occurrence);
        record_completed_ops_delivery(
            &mob_state,
            &identity,
            meerkat_mob::MobExternalDeliveryTargetKind::MemberSend,
            &identity_target
                .stable_key()
                .expect("stable identity target key"),
        )
        .await;
        let answer = host
            .deliver_existing_identity_target(
                &occurrence,
                &identity,
                &identity_target,
                meerkat::ExistingDelivery::UnprovenLate,
            )
            .await
            .expect("the mob host's record read answers")
            .expect("the mob host owns a mob member's identity");
        let meerkat::ExistingDeliveryAnswer::Dispatch(dispatch) = answer else {
            panic!("a recorded identity delivery replays from its record");
        };
        assert_eq!(
            dispatch.receipt.stage,
            meerkat::DeliveryReceiptStage::DispatchAccepted
        );
        assert_eq!(
            dispatch.completion.await.expect("replay completion").phase,
            meerkat::OccurrencePhase::Completed
        );

        runtime.try_shutdown().await.expect("shutdown");
    }

    /// The RPC host's mob host passes the question whether it holds a
    /// member's mob on to the mob host it wraps: a mob of its mob state is
    /// held, and a mob that state never held is not held here. Without a
    /// mob state it cannot say, as the trait's default answers.
    #[cfg(feature = "mob")]
    #[tokio::test]
    async fn the_rpc_mob_host_passes_on_whether_a_members_mob_is_held() {
        use meerkat::surface::MobIdentityHolding;

        let temp = tempfile::tempdir().expect("tempdir");
        let (_, bundle) = meerkat::open_realm_persistence_in(
            temp.path(),
            "schedule-mob-holding",
            Some(meerkat_store::RealmBackend::Sqlite),
            None,
        )
        .await
        .expect("realm persistence");
        let config_store: Arc<dyn meerkat_core::ConfigStore> =
            Arc::new(meerkat_core::MemoryConfigStore::new(
                meerkat_core::Config::default(),
                meerkat_models::canonical(),
            ));
        let runtime = Arc::new(
            SessionRuntime::new_with_config_store(
                meerkat::AgentFactory::new(temp.path().join("sessions")),
                meerkat_core::Config::default(),
                config_store,
                1,
                bundle,
                crate::router::NotificationSink::noop(),
            )
            .expect("compose the RPC session runtime"),
        );
        let host = rpc_schedule_mob_host(&runtime);
        let member_of = |mob_id: &str| {
            IdentityTargetBinding::resumable(
                meerkat::surface::mob_member_schedule_identity(&meerkat_core::MobMemberBinding {
                    mob_id: mob_id.to_string(),
                    role: "worker".to_string(),
                    member: "deploy-monitor".to_string(),
                }),
                meerkat::ScheduledSessionAction::Prompt {
                    prompt: "Your wait ended.".to_string().into(),
                    system_prompt: None,
                    render_metadata: None,
                    skill_refs: Vec::new(),
                    additional_instructions: Vec::new(),
                },
            )
        };
        assert_eq!(
            host.identity_holding(&member_of("ops-rpc-held")).await,
            MobIdentityHolding::CannotSay,
            "a runtime with no mob state cannot say"
        );

        let mob_state = meerkat_mob_mcp::MobMcpState::new_in_memory();
        // Supervisor names are shared across concurrently running tests.
        let definition: meerkat_mob::MobDefinition = serde_json::from_value(serde_json::json!({
            "id": "ops-rpc-held",
            "profiles": {
                "worker": {
                    "model": "gpt-5.4",
                    "external_addressable": true,
                    "tools": { "comms": true }
                }
            }
        }))
        .expect("test mob definition should decode");
        mob_state
            .mob_create_definition(definition)
            .await
            .expect("the mob the runtime's mob state holds");
        runtime.set_mob_state(Arc::clone(&mob_state));
        assert_eq!(
            host.identity_holding(&member_of("ops-rpc-held")).await,
            MobIdentityHolding::HeldHere,
            "the mob state's answer for a mob it holds is passed on"
        );
        assert_eq!(
            host.identity_holding(&member_of("never-made")).await,
            MobIdentityHolding::NotHeldHere,
            "and so is its answer for a mob it never held"
        );

        runtime.try_shutdown().await.expect("shutdown");
    }

    /// The RPC host's mob host passes the question which member of a mob a
    /// name names on to the mob host it wraps, so a holder named by its name
    /// is woken on this host: a member of a mob of its mob state is named by
    /// its name, and a name that mob holds nothing for names no member.
    /// Without a mob state (the runtime is not composed yet, or is shutting
    /// down) no mob's membership can be read now: the wrapper answers that,
    /// and not that no member is named, which would let a wake end that a
    /// member is still owed. A runtime that is gone states no fact.
    #[cfg(feature = "mob")]
    #[tokio::test]
    async fn the_rpc_mob_host_passes_on_which_member_a_name_names() {
        use meerkat::surface::MobMemberNamed;

        let temp = tempfile::tempdir().expect("tempdir");
        let (_, bundle) = meerkat::open_realm_persistence_in(
            temp.path(),
            "schedule-mob-naming",
            Some(meerkat_store::RealmBackend::Sqlite),
            None,
        )
        .await
        .expect("realm persistence");
        let config_store: Arc<dyn meerkat_core::ConfigStore> =
            Arc::new(meerkat_core::MemoryConfigStore::new(
                meerkat_core::Config::default(),
                meerkat_models::canonical(),
            ));
        let runtime = Arc::new(
            SessionRuntime::new_with_config_store(
                meerkat::AgentFactory::new(temp.path().join("sessions")),
                meerkat_core::Config::default(),
                config_store,
                1,
                bundle,
                crate::router::NotificationSink::noop(),
            )
            .expect("compose the RPC session runtime"),
        );
        let host = rpc_schedule_mob_host(&runtime);
        assert_eq!(
            host.member_named("ops-naming", "deploy-monitor").await,
            MobMemberNamed::NotNow,
            "a runtime with no mob state cannot read a mob's members now"
        );

        let mob_state = meerkat_mob_mcp::MobMcpState::new_in_memory();
        let definition: meerkat_mob::MobDefinition = serde_json::from_value(serde_json::json!({
            "id": "ops-naming",
            "profiles": {
                "worker": {
                    "model": "gpt-5.4",
                    "external_addressable": true,
                    "tools": { "comms": true }
                }
            }
        }))
        .expect("test mob definition should decode");
        let mob_id = mob_state
            .mob_create_definition(definition)
            .await
            .expect("the mob the runtime's mob state holds");
        mob_state
            .mob_spawn(
                &mob_id,
                meerkat_mob::ProfileName::from("worker"),
                meerkat_mob::AgentIdentity::from("deploy-monitor"),
                Some(meerkat_mob::MobRuntimeMode::TurnDriven),
                None,
                None,
            )
            .await
            .expect("the member is seated");
        runtime.set_mob_state(Arc::clone(&mob_state));
        assert_eq!(
            host.member_named("ops-naming", "deploy-monitor").await,
            MobMemberNamed::Member {
                member_id: "deploy-monitor".to_string()
            },
            "the mob state's answer for a member of a mob it holds is passed on"
        );
        assert_eq!(
            host.member_named("ops-naming", "nobody-of-that-name").await,
            MobMemberNamed::NoMember,
            "and so is its answer for a name the mob holds nothing for"
        );
        assert_eq!(
            host.member_named("never-made", "deploy-monitor").await,
            MobMemberNamed::CannotSay,
            "and for a mob it never held, which is not its to speak of"
        );

        runtime.try_shutdown().await.expect("shutdown");
        drop(runtime);
        assert_eq!(
            host.member_named("ops-naming", "deploy-monitor").await,
            MobMemberNamed::CannotSay,
            "a runtime that is gone states no fact"
        );
    }

    /// A scheduled fire into a session that another runtime over the same
    /// SQLite realm is running, its durable run held after a round commit:
    /// the probe and the materialized-session reuse read presence and archive
    /// state, and the owner identity reads committed metadata. Each read the
    /// committed body before, which refuses while the run's provisional tail
    /// stands.
    #[tokio::test(flavor = "multi_thread")]
    async fn rpc_schedule_fire_into_a_session_running_elsewhere() {
        use super::super::committed_reads_tests::{HeldRun, mid_run, sqlite_runtime};

        let held = HeldRun::start(true).await;
        let reader = sqlite_runtime(held.root.path()).await;
        let adapter = RpcScheduleTargetAdapter::new(&reader);
        let binding = SessionTargetBinding::ResumableSession {
            session_id: held.session_id.clone(),
            action: meerkat::ScheduledSessionAction::Prompt {
                prompt: meerkat_core::ContentInput::Text("scheduled".to_string()),
                system_prompt: None,
                render_metadata: None,
                skill_refs: Vec::new(),
                additional_instructions: Vec::new(),
            },
        };
        let probe = mid_run(adapter.probe_session_target(&binding)).await;
        assert!(
            matches!(probe, Ok(TargetProbeOutcome::Ready)),
            "the session running elsewhere probes present: {probe:?}"
        );
        let identity = mid_run(adapter.recover_session_target_identity(&binding)).await;
        assert!(
            matches!(identity, Ok(None)),
            "an ordinary session's owner identity reads from its committed metadata: {identity:?}"
        );
        let materialized = mid_run(
            reader.materialize_scheduled_session(&held.session_id, &materialization_spec()),
        )
        .await;
        assert_eq!(
            materialized.as_ref().ok(),
            Some(&held.session_id),
            "the occurrence reuses the running session: {materialized:?}"
        );
        let (result, _held) = held.release_and_finish().await;
        assert_eq!(result.expect("the held run completes").text, "held answer");
    }

    /// A scheduled fire into a session that this runtime is running, its run
    /// held after a round commit: the probe answers Busy while the run
    /// holds, since the session's state says Running there, and Ready once
    /// the run has ended.
    #[tokio::test(flavor = "multi_thread")]
    async fn rpc_schedule_fire_into_a_session_in_a_run_of_this_runtime_probes_busy() {
        use super::super::committed_reads_tests::{HeldRun, mid_run};

        let held = HeldRun::start(true).await;
        let adapter = RpcScheduleTargetAdapter::new(&held.runtime);
        let binding = SessionTargetBinding::ResumableSession {
            session_id: held.session_id.clone(),
            action: meerkat::ScheduledSessionAction::Prompt {
                prompt: meerkat_core::ContentInput::Text("scheduled".to_string()),
                system_prompt: None,
                render_metadata: None,
                skill_refs: Vec::new(),
                additional_instructions: Vec::new(),
            },
        };
        let probe = mid_run(adapter.probe_session_target(&binding)).await;
        assert!(
            matches!(probe, Ok(TargetProbeOutcome::Busy { .. })),
            "the session in a run of this runtime probes busy: {probe:?}"
        );
        let (result, held) = held.release_and_finish().await;
        assert_eq!(result.expect("the held run completes").text, "held answer");
        let probe = adapter.probe_session_target(&binding).await;
        assert!(
            matches!(probe, Ok(TargetProbeOutcome::Ready)),
            "and after its run: {probe:?}"
        );
        drop(held);
    }

    /// A scheduled fire into a session whose first turn is being promoted:
    /// the probe answers Busy while the promotion is held before it
    /// dispatches the first turn, where the staged session is marked
    /// promoting.
    /// A staged session that no turn has touched probes Ready, and so does
    /// the session once its first turn has ended.
    #[tokio::test]
    async fn rpc_schedule_fire_into_a_session_being_promoted_probes_busy() {
        let temp = tempfile::tempdir().expect("tempdir");
        let (_, bundle) = meerkat::open_realm_persistence_in(
            temp.path(),
            "schedule-promoting-session",
            Some(meerkat_store::RealmBackend::Sqlite),
            None,
        )
        .await
        .expect("realm persistence");
        let runtime = Arc::new(
            SessionRuntime::new(
                meerkat::AgentFactory::new(temp.path().join("sessions")),
                meerkat_core::Config::default(),
                1,
                bundle,
                crate::router::NotificationSink::noop(),
            )
            .expect("compose the RPC session runtime"),
        );
        let mut build = meerkat::AgentBuildConfig::new("claude-sonnet-4-5");
        build.llm_client_override = Some(Arc::new(EndsEveryTurn));
        let staged = runtime
            .create_session(build, None, None, Vec::new())
            .await
            .expect("the session is created");
        let host = RpcScheduleTargetAdapter::new(&runtime);
        let binding = SessionTargetBinding::ResumableSession {
            session_id: staged.clone(),
            action: meerkat::ScheduledSessionAction::Prompt {
                prompt: meerkat_core::ContentInput::Text("scheduled".to_string()),
                system_prompt: None,
                render_metadata: None,
                skill_refs: Vec::new(),
                additional_instructions: Vec::new(),
            },
        };
        let probe = host.probe_session_target(&binding).await;
        assert!(
            matches!(probe, Ok(TargetProbeOutcome::Ready)),
            "a staged session that no turn has touched: {probe:?}"
        );

        // The promotion's own pause: after the staged session is marked
        // promoting, before its first turn is dispatched. (The pause before
        // the promotion holds the turn while the session is not yet
        // promoting, and the probe answers Ready there.)
        let hook = Arc::new(super::super::PendingPromotionPreTurnHook::default());
        *runtime
            .pending_promotion_pre_turn_hook
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(Arc::clone(&hook));
        let pause = super::super::PrePromotionPause {
            slot: Arc::clone(&runtime.pending_promotion_pre_turn_hook),
            hook,
        };
        let (event_tx, _event_rx) = tokio::sync::mpsc::channel(100);
        let first_turn = {
            let runtime = Arc::clone(&runtime);
            let staged = staged.clone();
            tokio::spawn(async move {
                runtime
                    .start_turn_via_runtime(
                        &staged,
                        "Hello.".to_string().into(),
                        Vec::new(),
                        event_tx,
                        None,
                        None,
                        None,
                        None,
                    )
                    .await
            })
        };
        tokio::time::timeout(std::time::Duration::from_secs(30), pause.reached())
            .await
            .expect("the first turn reaches the pause inside its promotion");
        assert!(
            runtime
                .staged_sessions
                .project_info(&staged)
                .await
                .is_some_and(|info| info.is_promoting),
            "the staged session is marked promoting at the pause"
        );
        let probe = host.probe_session_target(&binding).await;
        assert!(
            matches!(probe, Ok(TargetProbeOutcome::Busy { .. })),
            "a session being promoted: {probe:?}"
        );

        pause.release();
        first_turn
            .await
            .expect("the first turn's task")
            .expect("the first turn ends");
        let probe = host.probe_session_target(&binding).await;
        assert!(
            matches!(probe, Ok(TargetProbeOutcome::Ready)),
            "and once its first turn has ended: {probe:?}"
        );
    }

    /// The prompt a schedule sends to `session_id`.
    fn scheduled_prompt_to(session_id: &SessionId) -> SessionTargetBinding {
        SessionTargetBinding::ResumableSession {
            session_id: session_id.clone(),
            action: meerkat::ScheduledSessionAction::Prompt {
                prompt: meerkat_core::ContentInput::Text("scheduled".to_string()),
                system_prompt: None,
                render_metadata: None,
                skill_refs: Vec::new(),
                additional_instructions: Vec::new(),
            },
        }
    }

    /// A session whose turn THIS runtime is running probes busy. The session
    /// has completed one turn, so it is no staged session, and its second
    /// turn holds after a round commit. The control is the read the other
    /// stock hosts' probes ask (`SessionService::read`): it says that the
    /// session is running.
    #[tokio::test(flavor = "multi_thread")]
    async fn rpc_schedule_probe_of_a_session_this_runtime_runs_is_busy() {
        use super::super::committed_reads_tests::{HeldRun, mid_run};
        use meerkat_core::service::SessionService as _;

        let held = HeldRun::start(true).await;
        let view = mid_run(held.runtime.service.read(&held.session_id))
            .await
            .expect("the session reads while its run holds");
        assert!(
            view.state.is_active,
            "control: the session's read says that its turn is running"
        );
        let adapter = RpcScheduleTargetAdapter::new(&held.runtime);
        let probe =
            mid_run(adapter.probe_session_target(&scheduled_prompt_to(&held.session_id))).await;
        assert!(
            matches!(probe, Ok(TargetProbeOutcome::Busy { .. })),
            "a session in a turn of this runtime probes busy: {probe:?}"
        );
        let (result, _held) = held.release_and_finish().await;
        assert_eq!(result.expect("the held run completes").text, "held answer");
    }

    /// A schedule with `overlap_policy` fires while THIS runtime runs a turn
    /// of its target session: the phase and the failure class of its
    /// occurrence after one tick of the schedule's driver, read while the
    /// turn still holds.
    async fn occurrence_fired_into_a_held_run(
        overlap_policy: meerkat::OverlapPolicy,
    ) -> (
        meerkat::OccurrencePhase,
        Option<meerkat::OccurrenceFailureClass>,
    ) {
        use super::super::committed_reads_tests::{HeldRun, mid_run};

        let held = HeldRun::start(true).await;
        let store =
            Arc::new(meerkat::MemoryScheduleStore::new()) as Arc<dyn meerkat::ScheduleStore>;
        let service = meerkat::ScheduleService::new(Arc::clone(&store));
        let session_host: Arc<dyn SurfaceScheduleSessionHost> =
            Arc::new(RpcScheduleTargetAdapter::new(&held.runtime));
        let mob_host: Arc<dyn SurfaceScheduleMobHost> =
            Arc::new(NoopScheduleMobHost::new("this row has no mob state"));
        let adapter = Arc::new(SharedScheduleTargetAdapter::new(
            service.clone(),
            session_host,
            mob_host,
        ));
        let schedule = service
            .create(meerkat::CreateScheduleRequest {
                name: Some("fires-while-running".to_string()),
                description: None,
                trigger: meerkat::TriggerSpec::Interval(meerkat::IntervalTriggerSpec {
                    start_at_utc: chrono::Utc::now(),
                    every_seconds: 3600,
                    end_at_utc: None,
                }),
                target: meerkat::TargetBinding::session(scheduled_prompt_to(&held.session_id)),
                misfire_policy: meerkat::MisfirePolicy::Skip,
                overlap_policy,
                missing_target_policy: meerkat::MissingTargetPolicy::Skip,
                labels: Default::default(),
                planning_horizon_days: Some(1),
                planning_horizon_occurrences: Some(1),
            })
            .await
            .expect("schedule create");
        let probe: Arc<dyn meerkat::ScheduleTargetProbe> = adapter.clone();
        let delivery: Arc<dyn meerkat::ScheduleTargetDelivery> = adapter;
        let driver = meerkat::ScheduleDriver::new(
            service.clone(),
            store,
            probe,
            delivery,
            "rpc-overlap-policy-row",
            meerkat::ScheduleDriverConfig::default(),
        );
        mid_run(driver.tick_once())
            .await
            .expect("the driver's tick");
        let occurrence = mid_run(service.list_occurrences(&schedule.schedule_id))
            .await
            .expect("list occurrences")
            .into_iter()
            .next()
            .expect("the create planned an occurrence");
        let (result, _held) = held.release_and_finish().await;
        let _answer = result.expect("the held run completes");
        (occurrence.phase, occurrence.failure_class)
    }

    /// A schedule under `skip_if_running` fires while THIS runtime runs a
    /// turn of its target session: the occurrence is skipped as its policy
    /// says, with the target-busy class, and nothing is delivered.
    #[tokio::test(flavor = "multi_thread")]
    async fn rpc_schedule_under_skip_if_running_skips_a_session_this_runtime_runs() {
        assert_eq!(
            occurrence_fired_into_a_held_run(meerkat::OverlapPolicy::SkipIfRunning).await,
            (
                meerkat::OccurrencePhase::Skipped,
                Some(meerkat::OccurrenceFailureClass::TargetBusy)
            ),
            "the occurrence of a schedule under skip_if_running is skipped while its session runs"
        );
    }

    /// The control: under `allow_concurrent` the occurrence is delivered
    /// while the turn runs, as it was, and waits for its own turn.
    #[tokio::test(flavor = "multi_thread")]
    async fn rpc_schedule_under_allow_concurrent_delivers_to_a_session_this_runtime_runs() {
        assert_eq!(
            occurrence_fired_into_a_held_run(meerkat::OverlapPolicy::AllowConcurrent).await,
            (meerkat::OccurrencePhase::AwaitingCompletion, None),
            "the occurrence of a schedule under allow_concurrent is delivered while its session runs"
        );
    }

    /// A keep-alive session that waits for its next input probes ready: its
    /// turn has ended, and waiting is no turn.
    #[tokio::test]
    async fn rpc_schedule_probe_of_a_keep_alive_session_between_turns_is_ready() {
        let temp = tempfile::tempdir().expect("tempdir");
        let (_, bundle) = meerkat::open_realm_persistence_in(
            temp.path(),
            "schedule-keep-alive-session",
            Some(meerkat_store::RealmBackend::Sqlite),
            None,
        )
        .await
        .expect("realm persistence");
        let runtime = Arc::new(
            SessionRuntime::new(
                meerkat::AgentFactory::new(temp.path().join("sessions")),
                meerkat_core::Config::default(),
                1,
                bundle,
                crate::router::NotificationSink::noop(),
            )
            .expect("compose the RPC session runtime"),
        );
        let mut build = meerkat::AgentBuildConfig::new("claude-sonnet-4-5");
        build.llm_client_override = Some(Arc::new(EndsEveryTurn));
        build.keep_alive = true;
        build.comms_name = Some("keep-alive-probe".to_string());
        let session_id = runtime
            .create_session(build, None, None, Vec::new())
            .await
            .expect("the keep-alive session is created");
        let (event_tx, _event_rx) = tokio::sync::mpsc::channel(100);
        runtime
            .start_turn_via_runtime(
                &session_id,
                "Hello.".to_string().into(),
                Vec::new(),
                event_tx,
                None,
                None,
                None,
                None,
            )
            .await
            .expect("the session's turn ends");

        let host = RpcScheduleTargetAdapter::new(&runtime);
        let probe = host
            .probe_session_target(&scheduled_prompt_to(&session_id))
            .await;
        assert!(
            matches!(probe, Ok(TargetProbeOutcome::Ready)),
            "a keep-alive session between turns probes ready: {probe:?}"
        );
    }

    /// A model that ends every turn at once.
    struct EndsEveryTurn;

    #[async_trait::async_trait]
    impl meerkat_client::LlmClient for EndsEveryTurn {
        fn project_replay_messages(
            &self,
            messages: &[meerkat_core::Message],
        ) -> Result<Vec<meerkat_core::Message>, meerkat_client::LlmError> {
            Ok(messages.to_vec())
        }

        fn stream<'a>(
            &'a self,
            request: &'a meerkat_client::LlmRequest,
        ) -> std::pin::Pin<
            Box<
                dyn futures::Stream<
                        Item = Result<meerkat_client::LlmEvent, meerkat_client::LlmError>,
                    > + Send
                    + 'a,
            >,
        > {
            Box::pin(futures::stream::iter(vec![
                Ok(meerkat_client::LlmEvent::TextDelta {
                    delta: "noted".into(),
                    meta: None,
                }),
                Ok(meerkat_client::LlmEvent::UsageUpdate {
                    usage: meerkat_core::TurnUsage::host_declared(
                        meerkat_core::Provider::Anthropic,
                        &request.model,
                        meerkat_core::Usage::default(),
                    ),
                }),
                Ok(meerkat_client::LlmEvent::Done {
                    outcome: meerkat_client::LlmDoneOutcome::success(
                        meerkat_core::StopReason::EndTurn,
                    ),
                }),
            ]))
        }

        fn provider(&self) -> meerkat_core::Provider {
            meerkat_core::Provider::Other
        }

        async fn health_check(&self) -> Result<(), meerkat_client::LlmError> {
            Ok(())
        }
    }

    /// A member's session that was archived. As a schedule's session target
    /// it is gone: the RPC host's probe answers that it is missing. Its
    /// stored record still says whose member's session it was: asked with a
    /// resumable session target, the RPC host answers the member, as it did
    /// before the archive.
    #[tokio::test]
    async fn the_rpc_host_says_whose_members_session_an_archived_session_was() {
        let temp = tempfile::tempdir().expect("tempdir");
        let (_, bundle) = meerkat::open_realm_persistence_in(
            temp.path(),
            "schedule-archived-member-session",
            Some(meerkat_store::RealmBackend::Sqlite),
            None,
        )
        .await
        .expect("realm persistence");
        let runtime = Arc::new(
            SessionRuntime::new(
                meerkat::AgentFactory::new(temp.path().join("sessions")),
                meerkat_core::Config::default(),
                1,
                bundle,
                crate::router::NotificationSink::noop(),
            )
            .expect("compose the RPC session runtime"),
        );
        let mut build = meerkat::AgentBuildConfig::new("claude-sonnet-4-5");
        build.llm_client_override = Some(Arc::new(EndsEveryTurn));
        build.mob_member_binding = Some(meerkat_core::MobMemberBinding {
            mob_id: "crew".to_string(),
            role: "worker".to_string(),
            member: "scout".to_string(),
        });
        let members = runtime
            .create_session(build, None, None, Vec::new())
            .await
            .expect("the member's session is created");
        // One turn commits the session with its record.
        let (event_tx, _event_rx) = tokio::sync::mpsc::channel(100);
        runtime
            .start_turn_via_runtime(
                &members,
                "Hello.".to_string().into(),
                Vec::new(),
                event_tx,
                None,
                None,
                None,
                None,
            )
            .await
            .expect("the session's turn ends");

        let host = RpcScheduleTargetAdapter::new(&runtime);
        let resumable = SessionTargetBinding::ResumableSession {
            session_id: members.clone(),
            action: meerkat::ScheduledSessionAction::Prompt {
                prompt: meerkat_core::ContentInput::Text("a wake".to_string()),
                system_prompt: None,
                render_metadata: None,
                skill_refs: Vec::new(),
                additional_instructions: Vec::new(),
            },
        };
        let whose = |recovered: Option<IdentityTargetBinding>| {
            recovered
                .as_ref()
                .and_then(|identity| {
                    meerkat::surface::parse_mob_member_schedule_identity(identity.identity())
                })
                .map(|member| (member.mob_id, member.member))
        };
        let the_member = Some(("crew".to_string(), "scout".to_string()));

        let probe = host.probe_session_target(&resumable).await;
        assert!(
            matches!(probe, Ok(TargetProbeOutcome::Ready)),
            "before its archive the session is there: {probe:?}"
        );
        assert_eq!(
            whose(
                host.recover_session_target_identity(&resumable)
                    .await
                    .expect("the record of the member's session is read")
            ),
            the_member,
            "before its archive the record names the member"
        );

        runtime
            .archive_session(&members)
            .await
            .expect("the member's session is archived");

        let probe = host.probe_session_target(&resumable).await;
        assert!(
            matches!(probe, Ok(TargetProbeOutcome::Missing { .. })),
            "an archived session is missing as a session target: {probe:?}"
        );
        assert_eq!(
            whose(
                host.recover_session_target_identity(&resumable)
                    .await
                    .expect("the record of an archived session is read")
            ),
            the_member,
            "the record of an archived session still names the member"
        );

        runtime.try_shutdown().await.expect("shutdown");
    }

    /// On the RPC host, the schedule tools a mob member holds judge its
    /// schedule write as its own message to the member the target names:
    /// refused for a member it is not wired to, with the very answer a name
    /// no member holds gets, and accepted once the two are wired. The
    /// host's own write on the schedule service is not judged.
    #[cfg(feature = "mob")]
    #[tokio::test]
    async fn a_mob_members_schedule_write_is_judged_by_the_mobs_wiring_on_the_rpc_host() {
        use meerkat_core::AgentToolDispatcher as _;

        let temp = tempfile::tempdir().expect("tempdir");
        let (_, bundle) = meerkat::open_realm_persistence_in(
            temp.path(),
            "schedule-member-write",
            Some(meerkat_store::RealmBackend::Sqlite),
            None,
        )
        .await
        .expect("realm persistence");
        let config_store: Arc<dyn meerkat_core::ConfigStore> =
            Arc::new(meerkat_core::MemoryConfigStore::new(
                meerkat_core::Config::default(),
                meerkat_models::canonical(),
            ));
        let runtime = Arc::new(
            SessionRuntime::new_with_config_store(
                meerkat::AgentFactory::new(temp.path().join("sessions")),
                meerkat_core::Config::default(),
                config_store,
                1,
                bundle,
                crate::router::NotificationSink::noop(),
            )
            .expect("compose the RPC session runtime"),
        );
        let mob_state = meerkat_mob_mcp::MobMcpState::new_in_memory();
        let definition: meerkat_mob::MobDefinition = serde_json::from_value(serde_json::json!({
            "id": "ops-rpc-write",
            "profiles": {
                "worker": {
                    "model": "gpt-5.4",
                    "external_addressable": true,
                    "tools": { "comms": true, "schedule": true }
                }
            }
        }))
        .expect("test mob definition should decode");
        let mob_id = mob_state
            .mob_create_definition(definition)
            .await
            .expect("the mob is created");
        for member in ["anna", "boris"] {
            mob_state
                .mob_spawn(
                    &mob_id,
                    meerkat_mob::ProfileName::from("worker"),
                    meerkat_mob::AgentIdentity::from(member),
                    Some(meerkat_mob::MobRuntimeMode::TurnDriven),
                    None,
                    None,
                )
                .await
                .expect("the member is seated");
        }
        let anna = mob_state
            .mob_resolve_bridge_session_id(&mob_id, &meerkat_mob::AgentIdentity::from("anna"))
            .await
            .expect("anna's session is read")
            .expect("anna has a session");
        runtime.set_mob_state(Arc::clone(&mob_state));

        // The tools the RPC host installs for its sessions, over its own
        // schedule service.
        let tools = meerkat::ScheduleToolDispatcher::new(runtime.schedule_service());
        let turn_of_anna =
            meerkat_core::ToolDispatchContext::default().with_runtime_identity(anna, None);
        let create_for = |member: &str| {
            serde_json::value::RawValue::from_string(
                serde_json::json!({
                    "name": "a note",
                    "trigger": {
                        "type": "once",
                        "due_at_utc": (chrono::Utc::now() + chrono::Duration::days(1)).to_rfc3339(),
                    },
                    "target": {
                        "target_kind": "mob",
                        "type": "member",
                        "mob_id": "ops-rpc-write",
                        "member_id": member,
                        "action": { "type": "send", "content": "A scheduled note." },
                    },
                })
                .to_string(),
            )
            .expect("create arguments")
        };
        let mut refusals = Vec::new();
        for member in ["boris", "nobody"] {
            let args = create_for(member);
            let answer = tools
                .dispatch_with_context(
                    meerkat_core::types::ToolCallView {
                        id: "member-write",
                        name: "meerkat_schedule_create",
                        args: &args,
                    },
                    &turn_of_anna,
                )
                .await;
            assert!(
                matches!(
                    &answer,
                    Err(meerkat_core::ToolError::PolicyDenied { denial })
                        if denial.code == meerkat::SCHEDULE_TARGET_NOT_A_PEER
                ),
                "anna's schedule for {member} is refused as a target that is not a peer: \
                 {answer:?}"
            );
            refusals.push(format!("{:?}", answer.err()));
        }
        assert_eq!(
            refusals[0], refusals[1],
            "a member out of reach answers as a name no member holds does"
        );
        assert!(
            runtime
                .schedule_service()
                .list()
                .await
                .expect("the schedules are read")
                .is_empty(),
            "nothing is stored"
        );

        mob_state
            .mob_wire(
                &mob_id,
                meerkat_mob::AgentIdentity::from("anna"),
                meerkat_mob::PeerTarget::Local(meerkat_mob::AgentIdentity::from("boris")),
            )
            .await
            .expect("anna and boris are wired");
        let args = create_for("boris");
        let wired = tools
            .dispatch_with_context(
                meerkat_core::types::ToolCallView {
                    id: "member-write",
                    name: "meerkat_schedule_create",
                    args: &args,
                },
                &turn_of_anna,
            )
            .await;
        assert!(
            wired.is_ok(),
            "anna's schedule for a member she can message stands: {wired:?}"
        );
        let hosts = tools
            .dispatch(meerkat_core::types::ToolCallView {
                id: "host-write",
                name: "meerkat_schedule_create",
                args: &create_for("nobody"),
            })
            .await;
        assert!(
            hosts.is_ok(),
            "a schedule tool call of no session's turn is the host's own: {hosts:?}"
        );
    }

    /// The RPC host reads from its own configuration whether its agents'
    /// schedules may create sessions, and hands it to the schedule service
    /// its tools write through: off by default, on with
    /// `[tools] agent_schedules_may_create_sessions = true`.
    #[tokio::test]
    async fn the_rpc_host_reads_its_allowance_for_schedules_that_create_sessions() {
        for allowed in [false, true] {
            let temp = tempfile::tempdir().expect("tempdir");
            let (_, bundle) = meerkat::open_realm_persistence_in(
                temp.path(),
                "schedule-session-creation-allowance",
                Some(meerkat_store::RealmBackend::Sqlite),
                None,
            )
            .await
            .expect("realm persistence");
            let mut config = meerkat_core::Config::default();
            assert!(
                !config.tools.agent_schedules_may_create_sessions,
                "off by default"
            );
            config.tools.agent_schedules_may_create_sessions = allowed;
            let config_store: Arc<dyn meerkat_core::ConfigStore> = Arc::new(
                meerkat_core::MemoryConfigStore::new(config.clone(), meerkat_models::canonical()),
            );
            let runtime = SessionRuntime::new_with_config_store(
                meerkat::AgentFactory::new(temp.path().join("sessions")),
                config,
                config_store,
                1,
                bundle,
                crate::router::NotificationSink::noop(),
            )
            .expect("compose the RPC session runtime");
            assert_eq!(
                runtime.schedule_service().agent_session_creation_allowed(),
                allowed,
                "the host's configuration decides"
            );
        }
    }

    /// On the RPC host a mob member's schedule whose target is a session
    /// created on demand is refused, by a create and by an update of one the
    /// host wrote, and nothing is written for it; the host's own call writes
    /// one as before. Its schedule that spawns or forks a helper in its own
    /// mob is refused the same way: it holds no mob tools. Its schedule for
    /// a member of a mob the host does not hold is refused with the answer
    /// a name no member holds gets.
    #[cfg(feature = "mob")]
    #[tokio::test]
    async fn a_mob_members_schedule_that_creates_a_session_is_refused_on_the_rpc_host() {
        use meerkat_core::AgentToolDispatcher as _;

        let temp = tempfile::tempdir().expect("tempdir");
        let (_, bundle) = meerkat::open_realm_persistence_in(
            temp.path(),
            "schedule-member-session-creation",
            Some(meerkat_store::RealmBackend::Sqlite),
            None,
        )
        .await
        .expect("realm persistence");
        let config_store: Arc<dyn meerkat_core::ConfigStore> =
            Arc::new(meerkat_core::MemoryConfigStore::new(
                meerkat_core::Config::default(),
                meerkat_models::canonical(),
            ));
        let runtime = Arc::new(
            SessionRuntime::new_with_config_store(
                meerkat::AgentFactory::new(temp.path().join("sessions")),
                meerkat_core::Config::default(),
                config_store,
                1,
                bundle,
                crate::router::NotificationSink::noop(),
            )
            .expect("compose the RPC session runtime"),
        );
        let mob_state = meerkat_mob_mcp::MobMcpState::new_in_memory();
        let definition: meerkat_mob::MobDefinition = serde_json::from_value(serde_json::json!({
            "id": "ops-rpc-create",
            "profiles": {
                "worker": {
                    "model": "gpt-5.4",
                    "external_addressable": true,
                    "tools": { "comms": true, "schedule": true }
                }
            }
        }))
        .expect("test mob definition should decode");
        let mob_id = mob_state
            .mob_create_definition(definition)
            .await
            .expect("the mob is created");
        mob_state
            .mob_spawn(
                &mob_id,
                meerkat_mob::ProfileName::from("worker"),
                meerkat_mob::AgentIdentity::from("anna"),
                Some(meerkat_mob::MobRuntimeMode::TurnDriven),
                None,
                None,
            )
            .await
            .expect("the member is seated");
        let anna = mob_state
            .mob_resolve_bridge_session_id(&mob_id, &meerkat_mob::AgentIdentity::from("anna"))
            .await
            .expect("anna's session is read")
            .expect("anna has a session");
        runtime.set_mob_state(Arc::clone(&mob_state));

        let tools = meerkat::ScheduleToolDispatcher::new(runtime.schedule_service());
        let turn_of_anna =
            meerkat_core::ToolDispatchContext::default().with_runtime_identity(anna, None);
        let call = |name: &'static str, args: serde_json::Value| {
            let raw =
                serde_json::value::RawValue::from_string(args.to_string()).expect("tool arguments");
            (name, raw)
        };
        let due = (chrono::Utc::now() + chrono::Duration::days(1)).to_rfc3339();
        let fresh = serde_json::json!({
            "name": "a fresh session",
            "trigger": { "type": "once", "due_at_utc": due },
            "target": {
                "target_kind": "session",
                "type": "materialize_on_demand_session",
                "create": { "model": "gpt-5.4" },
                "action": { "type": "prompt", "prompt": "Run the report." },
            },
        });
        let refused_session_creation =
            |answer: &Result<meerkat_core::ToolDispatchOutcome, meerkat_core::ToolError>| {
                matches!(
                    answer,
                    Err(meerkat_core::ToolError::PolicyDenied { denial })
                        if denial.code == "schedule_session_creation_not_allowed"
                )
            };

        let (name, args) = call("meerkat_schedule_create", fresh.clone());
        let created = tools
            .dispatch_with_context(
                meerkat_core::types::ToolCallView {
                    id: "member-write",
                    name,
                    args: &args,
                },
                &turn_of_anna,
            )
            .await;
        assert!(
            refused_session_creation(&created),
            "anna's schedule that creates a session is refused: {created:?}"
        );
        assert!(
            runtime
                .schedule_service()
                .list()
                .await
                .expect("the schedules are read")
                .is_empty(),
            "nothing is stored"
        );

        // Her schedule for a helper in her own mob: her profile holds the
        // schedule tools and not the mob tools, and no call made here states
        // otherwise.
        for kind in ["spawn_helper", "fork_helper"] {
            let mut target = serde_json::json!({
                "target_kind": "mob",
                "type": kind,
                "mob_id": "ops-rpc-create",
                "member_id": "helper-1",
                "prompt": "Do the scheduled work.",
            });
            if kind == "fork_helper" {
                target["source_member_id"] = serde_json::json!("anna");
            }
            let (name, args) = call(
                "meerkat_schedule_create",
                serde_json::json!({
                    "name": "a helper",
                    "trigger": { "type": "once", "due_at_utc": due },
                    "target": target,
                }),
            );
            let created = tools
                .dispatch_with_context(
                    meerkat_core::types::ToolCallView {
                        id: "member-write",
                        name,
                        args: &args,
                    },
                    &turn_of_anna,
                )
                .await;
            assert!(
                refused_session_creation(&created),
                "anna's schedule that creates a helper ({kind}) is refused: {created:?}"
            );
        }
        assert!(
            runtime
                .schedule_service()
                .list()
                .await
                .expect("the schedules are read")
                .is_empty(),
            "nothing is stored for a helper"
        );

        let (name, args) = call("meerkat_schedule_create", fresh);
        let hosts = tools
            .dispatch(meerkat_core::types::ToolCallView {
                id: "host-write",
                name,
                args: &args,
            })
            .await
            .expect("the host's own call writes one");
        let hosts: serde_json::Value =
            serde_json::from_str(&hosts.result.text_content()).expect("the created schedule");
        let stored = runtime
            .schedule_service()
            .list()
            .await
            .expect("the schedules are read");
        assert_eq!(stored.len(), 1);
        let (name, args) = call(
            "meerkat_schedule_update",
            serde_json::json!({ "schedule_id": hosts["schedule_id"], "name": "renamed" }),
        );
        let updated = tools
            .dispatch_with_context(
                meerkat_core::types::ToolCallView {
                    id: "member-write",
                    name,
                    args: &args,
                },
                &turn_of_anna,
            )
            .await;
        assert!(
            refused_session_creation(&updated),
            "anna's update of a schedule that creates a session is refused: {updated:?}"
        );
        assert_eq!(
            runtime
                .schedule_service()
                .list()
                .await
                .expect("the schedules are read"),
            stored,
            "the schedule is as it was"
        );

        // A member of a mob this host does not hold.
        let mut refusals = Vec::new();
        for (mob, member) in [("ops-rpc-create", "nobody"), ("no-such-mob", "carl")] {
            let (name, args) = call(
                "meerkat_schedule_create",
                serde_json::json!({
                    "name": "a note",
                    "trigger": { "type": "once", "due_at_utc": due },
                    "target": {
                        "target_kind": "mob",
                        "type": "member",
                        "mob_id": mob,
                        "member_id": member,
                        "action": { "type": "send", "content": "A scheduled note." },
                    },
                }),
            );
            let answer = tools
                .dispatch_with_context(
                    meerkat_core::types::ToolCallView {
                        id: "member-write",
                        name,
                        args: &args,
                    },
                    &turn_of_anna,
                )
                .await;
            assert!(
                matches!(
                    &answer,
                    Err(meerkat_core::ToolError::PolicyDenied { denial })
                        if denial.code == meerkat::SCHEDULE_TARGET_NOT_A_PEER
                ),
                "anna's schedule for {member} of {mob} is refused: {answer:?}"
            );
            refusals.push(format!("{:?}", answer.err()));
        }
        assert_eq!(
            refusals[0], refusals[1],
            "a mob the host does not hold answers as a name no member holds does"
        );
    }

    /// A model whose first request calls `meerkat_schedule_create` for a
    /// schedule whose target is `target`, and whose later requests answer
    /// text. It keeps the last message of each later request: what its tool
    /// call was answered.
    struct SessionSchedulingLlmClient {
        target: serde_json::Value,
        calls: std::sync::atomic::AtomicUsize,
        answers: std::sync::Mutex<Vec<String>>,
    }

    #[async_trait::async_trait]
    impl meerkat_client::LlmClient for SessionSchedulingLlmClient {
        fn project_replay_messages(
            &self,
            messages: &[meerkat_core::Message],
        ) -> Result<Vec<meerkat_core::Message>, meerkat_client::LlmError> {
            Ok(messages.to_vec())
        }

        fn stream<'a>(
            &'a self,
            request: &'a meerkat_client::LlmRequest,
        ) -> std::pin::Pin<
            Box<
                dyn futures::Stream<
                        Item = Result<meerkat_client::LlmEvent, meerkat_client::LlmError>,
                    > + Send
                    + 'a,
            >,
        > {
            let usage = || {
                Ok(meerkat_client::LlmEvent::UsageUpdate {
                    usage: meerkat_core::TurnUsage::host_declared(
                        meerkat_core::Provider::Anthropic,
                        &request.model,
                        meerkat_core::Usage::default(),
                    ),
                })
            };
            let first = self.calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst) == 0;
            if !first {
                self.answers
                    .lock()
                    .expect("the answers lock")
                    .push(format!("{:?}", request.messages.last()));
            }
            let events = if first {
                vec![
                    Ok(meerkat_client::LlmEvent::ToolCallComplete {
                        id: "make-a-fresh-session-schedule".into(),
                        name: "meerkat_schedule_create".into(),
                        args: serde_json::json!({
                            "name": "a fresh session",
                            "trigger": {
                                "type": "once",
                                "due_at_utc":
                                    (chrono::Utc::now() + chrono::Duration::days(1)).to_rfc3339(),
                            },
                            "target": self.target.clone(),
                        }),
                        meta: None,
                    }),
                    usage(),
                    Ok(meerkat_client::LlmEvent::Done {
                        outcome: meerkat_client::LlmDoneOutcome::success(
                            meerkat_core::StopReason::ToolUse,
                        ),
                    }),
                ]
            } else {
                vec![
                    Ok(meerkat_client::LlmEvent::TextDelta {
                        delta: "done".into(),
                        meta: None,
                    }),
                    usage(),
                    Ok(meerkat_client::LlmEvent::Done {
                        outcome: meerkat_client::LlmDoneOutcome::success(
                            meerkat_core::StopReason::EndTurn,
                        ),
                    }),
                ]
            };
            Box::pin(futures::stream::iter(events))
        }

        fn provider(&self) -> meerkat_core::Provider {
            meerkat_core::Provider::Other
        }

        async fn health_check(&self) -> Result<(), meerkat_client::LlmError> {
            Ok(())
        }
    }

    /// On the RPC host with the factory `rkat-rpc` builds (the built-in
    /// tools, the shell, the schedule tools and memory on), through the
    /// runtime a `session/create` and a
    /// `turn/start` reach: a session created with nothing said is built as
    /// the host builds one, and its model's schedule that creates a session
    /// is stored as before. A session created with the shell off, or with
    /// the built-in tools off (what `enable_shell: false` and
    /// `enable_builtins: false` on `session/create` set), is under a
    /// restriction the created session would not be under: its schedule is
    /// refused and nothing is stored. The host's own `schedule/list` shows
    /// the stored one with its on-demand target, and `schedule/delete` ends
    /// it.
    #[tokio::test]
    async fn a_session_created_without_the_shell_schedules_no_session_on_the_rpc_host() {
        use meerkat_core::ToolCategoryOverride::{Disable, Inherit};

        for (case, builtins, shell, stored) in [
            ("a session created with nothing said", Inherit, Inherit, 1),
            ("a session created with the shell off", Inherit, Disable, 0),
            (
                "a session created with the built-in tools off",
                Disable,
                Inherit,
                0,
            ),
        ] {
            let temp = tempfile::tempdir().expect("tempdir");
            let (_, bundle) = meerkat::open_realm_persistence_in(
                temp.path(),
                "schedule-session-creation-door",
                Some(meerkat_store::RealmBackend::Sqlite),
                None,
            )
            .await
            .expect("realm persistence");
            let runtime = Arc::new(
                SessionRuntime::new(
                    meerkat::AgentFactory::new(temp.path().join("sessions"))
                        .builtins(true)
                        .shell(true)
                        .schedule(true)
                        .memory(true),
                    meerkat_core::Config::default(),
                    1,
                    bundle,
                    crate::router::NotificationSink::noop(),
                )
                .expect("compose the RPC session runtime"),
            );
            let scripted = Arc::new(SessionSchedulingLlmClient {
                target: serde_json::json!({
                    "target_kind": "session",
                    "type": "materialize_on_demand_session",
                    "create": { "model": "claude-sonnet-4-5" },
                    "action": { "type": "prompt", "prompt": "Run the report." }
                }),
                calls: std::sync::atomic::AtomicUsize::new(0),
                answers: std::sync::Mutex::new(Vec::new()),
            });
            let client: Arc<dyn meerkat_client::LlmClient> = scripted.clone();
            runtime.set_default_llm_client(Some(Arc::clone(&client)));
            let mut build = meerkat::AgentBuildConfig::new("claude-sonnet-4-5");
            build.llm_client_override = Some(client);
            build.override_builtins = builtins;
            build.override_shell = shell;
            let id = runtime
                .create_session(build, None, None, Vec::new())
                .await
                .expect("the session is created");
            let (event_tx, _event_rx) = tokio::sync::mpsc::channel(100);
            runtime
                .start_turn_via_runtime(
                    &id,
                    "Schedule the report.".to_string().into(),
                    Vec::new(),
                    event_tx,
                    None,
                    None,
                    None,
                    None,
                )
                .await
                .expect("the session's turn ends");
            let schedules = runtime
                .schedule_service()
                .list()
                .await
                .expect("the schedules are read");
            let answers = scripted.answers.lock().expect("the answers lock").clone();
            assert_eq!(
                schedules.len(),
                stored,
                "{case}: {schedules:?}; the tool call was answered {answers:?}"
            );
            assert_eq!(
                answers
                    .first()
                    .is_some_and(|answer| answer.contains("schedule_session_creation_not_allowed")),
                stored == 0,
                "{case}: a writer is refused by the rule and by nothing else: {answers:?}"
            );

            if stored == 1 {
                // The host's own door: what an operator lists and deletes.
                let listed = crate::handlers::schedule::handle_list(
                    Some(crate::protocol::RpcId::Num(1)),
                    None,
                    Arc::clone(&runtime),
                )
                .await;
                let listed: serde_json::Value = serde_json::from_str(
                    listed.result.as_ref().expect("schedule/list answers").get(),
                )
                .expect("the listing is JSON");
                let row = &listed["schedules"][0];
                assert_eq!(
                    row["target"]["type"], "materialize_on_demand_session",
                    "the field an operator looks for: {listed}"
                );
                let params = serde_json::value::RawValue::from_string(
                    serde_json::json!({ "schedule_id": row["schedule_id"] }).to_string(),
                )
                .expect("delete params");
                let deleted = crate::handlers::schedule::handle_delete(
                    Some(crate::protocol::RpcId::Num(2)),
                    Some(params.as_ref()),
                    Arc::clone(&runtime),
                )
                .await;
                assert!(deleted.error.is_none(), "schedule/delete: {deleted:?}");
                assert!(
                    runtime
                        .schedule_service()
                        .list()
                        .await
                        .expect("the schedules are read")
                        .is_empty(),
                    "the deleted schedule is listed no more"
                );
            }
            runtime.try_shutdown().await.expect("the runtime stops");
        }
    }

    /// On the RPC host with the factory `rkat-rpc` builds, through the
    /// runtime a `session/create` and a `turn/start` reach: a session no
    /// member holds, created with nothing said, is built as the host builds
    /// one, and its model's schedule into another session of the host by
    /// id is stored as before. A session created with the shell off (what
    /// `enable_shell: false` on `session/create` sets) is not built so: its
    /// schedule into another session is refused with the code of a schedule
    /// that creates a session and nothing is stored, while its schedule
    /// into its own session is stored as before.
    #[tokio::test]
    async fn a_session_created_without_the_shell_schedules_into_no_other_session_on_the_rpc_host() {
        use meerkat_core::ToolCategoryOverride::{Disable, Inherit};

        for (case, shell, into_another, stored) in [
            (
                "a session created with nothing said, into another session",
                Inherit,
                true,
                1,
            ),
            (
                "a session created with the shell off, into another session",
                Disable,
                true,
                0,
            ),
            (
                "a session created with the shell off, into its own session",
                Disable,
                false,
                1,
            ),
        ] {
            let temp = tempfile::tempdir().expect("tempdir");
            let (_, bundle) = meerkat::open_realm_persistence_in(
                temp.path(),
                "schedule-other-session-door",
                Some(meerkat_store::RealmBackend::Sqlite),
                None,
            )
            .await
            .expect("realm persistence");
            let runtime = Arc::new(
                SessionRuntime::new(
                    meerkat::AgentFactory::new(temp.path().join("sessions"))
                        .builtins(true)
                        .shell(true)
                        .schedule(true)
                        .memory(true),
                    meerkat_core::Config::default(),
                    2,
                    bundle,
                    crate::router::NotificationSink::noop(),
                )
                .expect("compose the RPC session runtime"),
            );
            let scripted_client = |target: serde_json::Value| {
                Arc::new(SessionSchedulingLlmClient {
                    target,
                    calls: std::sync::atomic::AtomicUsize::new(0),
                    answers: std::sync::Mutex::new(Vec::new()),
                })
            };
            let idle: Arc<dyn meerkat_client::LlmClient> = scripted_client(serde_json::Value::Null);
            runtime.set_default_llm_client(Some(Arc::clone(&idle)));
            let mut others_build = meerkat::AgentBuildConfig::new("claude-sonnet-4-5");
            others_build.llm_client_override = Some(idle);
            let other = runtime
                .create_session(others_build, None, None, Vec::new())
                .await
                .expect("the other session is created");

            let action = serde_json::json!({ "type": "prompt", "prompt": "Run the report." });
            let scripted = scripted_client(if into_another {
                serde_json::json!({
                    "target_kind": "session",
                    "type": "resumable_session",
                    "session_id": other.to_string(),
                    "action": action,
                })
            } else {
                serde_json::json!({
                    "target_kind": "session",
                    "type": "current_session",
                    "action": action,
                })
            });
            let client: Arc<dyn meerkat_client::LlmClient> = scripted.clone();
            let mut build = meerkat::AgentBuildConfig::new("claude-sonnet-4-5");
            build.llm_client_override = Some(client);
            build.override_shell = shell;
            let id = runtime
                .create_session(build, None, None, Vec::new())
                .await
                .expect("the session is created");
            let (event_tx, _event_rx) = tokio::sync::mpsc::channel(100);
            runtime
                .start_turn_via_runtime(
                    &id,
                    "Schedule the report.".to_string().into(),
                    Vec::new(),
                    event_tx,
                    None,
                    None,
                    None,
                    None,
                )
                .await
                .expect("the session's turn ends");
            let schedules = runtime
                .schedule_service()
                .list()
                .await
                .expect("the schedules are read");
            let answers = scripted.answers.lock().expect("the answers lock").clone();
            assert_eq!(
                schedules.len(),
                stored,
                "{case}: {schedules:?}; the tool call was answered {answers:?}"
            );
            assert_eq!(
                answers
                    .first()
                    .is_some_and(|answer| answer.contains("schedule_session_creation_not_allowed")),
                stored == 0,
                "{case}: a writer is refused by the rule and by nothing else: {answers:?}"
            );
            if let Some(schedule) = schedules.first() {
                let aimed_at = if into_another { &other } else { &id };
                assert!(
                    serde_json::to_string(&schedule.target)
                        .expect("the target encodes")
                        .contains(&aimed_at.to_string()),
                    "{case}: the stored schedule names the session: {:?}",
                    schedule.target
                );
            }
            runtime.try_shutdown().await.expect("the runtime stops");
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
#[path = "schedule_host_wait_rows.rs"]
mod wait_rows;
