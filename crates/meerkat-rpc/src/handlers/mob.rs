//! `mob/*` method handlers.

use serde::Deserialize;
use serde_json::Value;
use serde_json::value::RawValue;
use std::convert::TryFrom;

use super::{RpcResponseExt, parse_params};
use crate::error;
use crate::protocol::{RpcId, RpcResponse};
use crate::session_runtime::SessionRuntime;
use meerkat::surface::RequestContext;
use meerkat_contracts::wire::{WireAuthBindingRef, WireHostRef, WireMobProfile};
use meerkat_contracts::{
    ErrorCode, MobAdoptMemberIdentityDeclarationParams, MobAdoptMemberIdentityDeclarationResult,
    MobAppendSystemContextResult, MobApplyMemberToolDeclarationParams,
    MobApplyMemberToolDeclarationResult, MobCancelAllWorkResult, MobCancelWorkResult,
    MobClaimCallbackRouteParams, MobClaimCallbackRouteResult, MobConcludeObjectiveParams,
    MobConcludeObjectiveResult, MobCreateParams, MobCreateResult, MobDestroyResult,
    MobEventsResult, MobFlowCancelResult, MobFlowRunResult, MobFlowsResult, MobForceCancelResult,
    MobHelperResult, MobLifecycleResult, MobListResult, MobMemberListEntryWire,
    MobMemberToolDeclarationParams, MobMemberToolDeclarationResult, MobMembersResult,
    MobProfileDeleteResult, MobResolveIdentityConvergenceBlockParams,
    MobResolveIdentityConvergenceBlockResult, MobRespawnReceipt, MobRespawnResult,
    MobRetireMemberResult, MobRotateSupervisorResult, MobRunParams, MobRunResult,
    MobRunResultParams, MobSnapshotResult, MobSpawnManyResult, MobSpawnManyResultEntry,
    MobSpawnResult, MobStatusResult, MobUnwireResult, MobWaitMembersResult,
    MobWireMembersBatchEdge, MobWireMembersBatchParams, MobWireMembersBatchResult, MobWireResult,
    SupervisorRotationIncompleteDataWire, SupervisorRotationIncompleteDetailsWire,
    SupervisorRotationReportWire, SupervisorRotationRetryAuthority, SupervisorRotationRetryScope,
    WireMobBackendKind, WireMobMemberStatus, WireMobRespawnOutcome, WireMobRuntimeMode,
};
use meerkat_core::lifecycle::run_primitive::TurnMetadataOverride;
use meerkat_core::service::AppendSystemContextRequest;
use meerkat_core::types::ContentInput;
use meerkat_mob::{
    AgentIdentity, ApplyMemberToolDeclaration, FlowId, IdentityConvergenceResolutionId,
    IdentityConvergenceStatus, IdentityIntent, IdentityStoredObservation, MemberRespawnReceipt,
    MobBackendKind, MobError, MobId, MobMemberStatus, MobRespawnError, MobRuntimeMode, Profile,
    ResolveIdentityConvergenceBlock, RunId, SpawnMemberSpec, SpawnResult, ToolConfig,
};
use meerkat_mob_mcp::{MobAppendSystemContextError, MobMcpDestroyError, MobMcpState};
use std::collections::BTreeMap;
use std::str::FromStr;
use std::sync::Arc;

fn invalid_params(id: Option<RpcId>, message: impl Into<String>) -> RpcResponse {
    RpcResponse::error(id, error::INVALID_PARAMS, message.into())
}

/// Phase 7 (§17.4, ADJ-P7-4): the ONE wire projection every mob handler
/// renders through. `MobError::wire_detail()` (meerkat-mob owns the
/// variant→code mapping) classifies the four multi-host codes — ScopeDenied
/// (-32025, byte-identical to the phase-5 rendering), HostUnavailable
/// (-32026), StaleCursor (-32027), StaleFence (-32028) — each with its
/// typed BARE detail struct as `data`. Everything else keeps the
/// `invalid_params` string rendering byte-identical.
pub(crate) trait MobWireErrorSource: std::fmt::Display {
    fn wire_detail(&self) -> Option<meerkat_contracts::wire::WireMobErrorDetail>;
    fn wire_error_code(&self) -> Option<meerkat_contracts::ErrorCode> {
        self.wire_detail().map(|detail| detail.code())
    }
    fn structured_data(&self) -> Option<serde_json::Value> {
        None
    }
}

impl MobWireErrorSource for MobError {
    fn wire_detail(&self) -> Option<meerkat_contracts::wire::WireMobErrorDetail> {
        MobError::wire_detail(self)
    }

    fn structured_data(&self) -> Option<serde_json::Value> {
        MobError::structured_data(self)
    }

    fn wire_error_code(&self) -> Option<meerkat_contracts::ErrorCode> {
        MobError::wire_error_code(self)
    }
}

impl MobWireErrorSource for MobRespawnError {
    fn wire_detail(&self) -> Option<meerkat_contracts::wire::WireMobErrorDetail> {
        MobRespawnError::wire_detail(self)
    }

    fn structured_data(&self) -> Option<serde_json::Value> {
        MobRespawnError::structured_data(self)
    }

    fn wire_error_code(&self) -> Option<meerkat_contracts::ErrorCode> {
        MobRespawnError::wire_error_code(self)
    }
}

impl MobWireErrorSource for MobMcpDestroyError {
    fn wire_detail(&self) -> Option<meerkat_contracts::wire::WireMobErrorDetail> {
        MobMcpDestroyError::wire_detail(self)
    }

    fn wire_error_code(&self) -> Option<meerkat_contracts::ErrorCode> {
        MobMcpDestroyError::wire_error_code(self)
    }
}

impl MobWireErrorSource for MobAppendSystemContextError {
    fn wire_detail(&self) -> Option<meerkat_contracts::wire::WireMobErrorDetail> {
        MobAppendSystemContextError::wire_detail(self)
    }

    /// A mob refusal keeps its structured data (an identity entry's
    /// `identity_member`, for one), as every other mob door renders it.
    fn structured_data(&self) -> Option<serde_json::Value> {
        match self {
            MobAppendSystemContextError::Mob(error) => MobError::structured_data(error),
            MobAppendSystemContextError::Session(_) => None,
        }
    }

    fn wire_error_code(&self) -> Option<meerkat_contracts::ErrorCode> {
        MobAppendSystemContextError::wire_error_code(self)
    }
}

pub(crate) fn mob_call_error<E: MobWireErrorSource>(id: Option<RpcId>, err: &E) -> RpcResponse {
    match err.wire_detail() {
        Some(detail) => match detail.detail_value() {
            Ok(data) => RpcResponse::error_with_data(
                id,
                detail.code().jsonrpc_code(),
                err.to_string(),
                data,
            ),
            // Fail closed, mirroring the phase-5 serialize-failure posture.
            Err(serialize_error) => RpcResponse::error(
                id,
                error::INTERNAL_ERROR,
                format!("failed to serialize mob error detail: {serialize_error}"),
            ),
        },
        None => match err.structured_data() {
            Some(data) => RpcResponse::error_with_data(
                id,
                err.wire_error_code().map_or(
                    error::INVALID_PARAMS,
                    meerkat_contracts::ErrorCode::jsonrpc_code,
                ),
                err.to_string(),
                data,
            ),
            None => match err.wire_error_code() {
                Some(code) => RpcResponse::error(id, code.jsonrpc_code(), err.to_string()),
                None => invalid_params(id, err.to_string()),
            },
        },
    }
}

pub(crate) fn mob_error_response(id: Option<RpcId>, err: &MobError) -> RpcResponse {
    mob_call_error(id, err)
}

fn mob_rotate_supervisor_error(id: Option<RpcId>, err: &MobError) -> RpcResponse {
    match err {
        MobError::SupervisorRotationIncomplete {
            previous_epoch,
            attempted_epoch,
            attempted_public_peer_id,
            rotated_peer_count,
            rollback_succeeded,
            pending_authority_recorded,
            rollback_error,
            ..
        } => {
            let code = ErrorCode::SupervisorRotationIncomplete;
            let message = err.to_string();
            let details = SupervisorRotationIncompleteDetailsWire {
                kind: meerkat_contracts::SupervisorRotationIncompleteKind::SupervisorRotationIncomplete,
                previous_epoch: *previous_epoch,
                attempted_epoch: *attempted_epoch,
                attempted_public_peer_id: attempted_public_peer_id.clone(),
                rotated_peer_count: *rotated_peer_count,
                rollback_succeeded: *rollback_succeeded,
                pending_authority_recorded: *pending_authority_recorded,
                rollback_error: rollback_error.clone(),
                retry_authority: if *pending_authority_recorded {
                    SupervisorRotationRetryAuthority::PendingRotation
                } else {
                    SupervisorRotationRetryAuthority::PreRotation
                },
                retry_scope: if *pending_authority_recorded {
                    SupervisorRotationRetryScope::Durable
                } else {
                    SupervisorRotationRetryScope::PreRotation
                },
            };
            let data = SupervisorRotationIncompleteDataWire {
                code: code.to_string(),
                message: message.clone(),
                details,
            };
            match serde_json::to_value(&data) {
                Ok(data) => RpcResponse::error_with_data(id, code.jsonrpc_code(), message, data),
                Err(serialize_error) => RpcResponse::error(
                    id,
                    error::INTERNAL_ERROR,
                    format!(
                        "failed to serialize supervisor rotation incomplete error data: \
                         {serialize_error}"
                    ),
                ),
            }
        }
        _ => mob_call_error(id, err),
    }
}

fn destroy_incomplete_response(
    id: Option<RpcId>,
    report: &meerkat_mob::MobDestroyReport,
) -> RpcResponse {
    RpcResponse::error_with_data(
        id,
        error::INTERNAL_ERROR,
        MobMcpDestroyError::incomplete_message(report),
        MobMcpDestroyError::incomplete_error_data(report),
    )
}

fn mob_runtime_mode_from_wire(mode: WireMobRuntimeMode) -> MobRuntimeMode {
    match mode {
        WireMobRuntimeMode::AutonomousHost => MobRuntimeMode::AutonomousHost,
        WireMobRuntimeMode::TurnDriven => MobRuntimeMode::TurnDriven,
    }
}

fn mob_backend_kind_from_wire(kind: WireMobBackendKind) -> MobBackendKind {
    match kind {
        WireMobBackendKind::Session => MobBackendKind::Session,
        WireMobBackendKind::External => MobBackendKind::External,
    }
}

fn resume_override_field_from_wire(
    field: meerkat_contracts::WireMobResumeOverrideField,
) -> meerkat_mob::ResumeOverrideField {
    match field {
        meerkat_contracts::WireMobResumeOverrideField::Model => {
            meerkat_mob::ResumeOverrideField::Model
        }
        meerkat_contracts::WireMobResumeOverrideField::Provider => {
            meerkat_mob::ResumeOverrideField::Provider
        }
        meerkat_contracts::WireMobResumeOverrideField::ProviderParams => {
            meerkat_mob::ResumeOverrideField::ProviderParams
        }
        meerkat_contracts::WireMobResumeOverrideField::ReasoningEffort => {
            meerkat_mob::ResumeOverrideField::ReasoningEffort
        }
    }
}

fn profile_from_wire(profile: WireMobProfile) -> Result<Profile, meerkat_core::SchemaError> {
    let tools = profile.tools;
    // Wire-decode validation: the profile output schema is validated into the
    // typed `MeerkatSchema` owner here, at the boundary, instead of ferrying a
    // raw `Value` into the mob domain.
    let output_schema = profile
        .output_schema
        .map(meerkat_core::MeerkatSchema::new)
        .transpose()?;
    Ok(Profile {
        model_fallback: profile.model_fallback,
        model: profile.model,
        provider: profile.provider,
        self_hosted_server_id: profile.self_hosted_server_id,
        // Host-set: the wire profile names no auth binding, so a caller's
        // profile leaves its members on their realm's binding.
        auth_binding: None,
        image_generation_provider: profile.image_generation_provider,
        auto_compact_threshold: profile.auto_compact_threshold,
        resume_overrides: profile
            .resume_overrides
            .into_iter()
            .map(resume_override_field_from_wire)
            .collect(),
        skills: profile.skills,
        tools: ToolConfig {
            builtins: tools.builtins,
            shell: tools.shell,
            comms: tools.comms,
            memory: tools.memory,
            workgraph: tools.workgraph,
            mob: tools.mob,
            schedule: tools.schedule,
            image_generation: tools.image_generation,
            web_search: tools.web_search,
            read_only: tools.read_only,
            deny: tools.deny,
            // The wire profile states no discovery choice.
            discovery: Default::default(),
            mcp: tools.mcp,
            mcp_servers: vec![],
            rust_bundles: Vec::new(),
            bundles: Vec::new(),
            grant_gated: tools.grant_gated.into(),
            placed_work_orders: tools.placed_work_orders,
        },
        peer_description: profile.peer_description,
        external_addressable: profile.external_addressable,
        backend: profile.backend.map(mob_backend_kind_from_wire),
        runtime_mode: mob_runtime_mode_from_wire(profile.runtime_mode),
        max_inline_peer_notifications: profile.max_inline_peer_notifications,
        output_schema,
        provider_params: profile.provider_params.map(Into::into),
        durable: profile.durable,
    })
}

#[allow(clippy::result_large_err)]
fn parse_mob_id(id: Option<RpcId>, raw: &str) -> Result<MobId, RpcResponse> {
    if raw.trim().is_empty() {
        return Err(invalid_params(id, "mob_id must not be empty"));
    }
    Ok(MobId::from(raw))
}

fn spawn_result_payload(mob_id: &MobId, result: &SpawnResult) -> MobSpawnResult {
    let identity_str = result.agent_identity.to_string();
    MobSpawnResult {
        mob_id: mob_id.to_string(),
        agent_identity: identity_str.clone(),
        member_ref: meerkat_contracts::WireMemberRef::encode(mob_id.as_str(), &identity_str),
    }
}

/// Project a domain `MobMemberStatus` into its wire twin.
///
/// `MobMemberStatus` is `#[non_exhaustive]`, so a plain exhaustive match is not
/// possible without a wildcard. We map every known variant explicitly and fail
/// the wire projection on the wildcard arm: an unmapped upstream variant is a
/// genuine projection-boundary fault, and reporting it as `Unknown` (a valid
/// status the client trusts) would launder an unrepresentable domain state into
/// a fabricated valid one. Adding the variant to this match is the expected
/// response to the returned error.
fn project_member_status(status: MobMemberStatus) -> Result<WireMobMemberStatus, String> {
    match status {
        MobMemberStatus::Active => Ok(WireMobMemberStatus::Active),
        MobMemberStatus::Retiring => Ok(WireMobMemberStatus::Retiring),
        MobMemberStatus::Broken => Ok(WireMobMemberStatus::Broken),
        MobMemberStatus::Completed => Ok(WireMobMemberStatus::Completed),
        MobMemberStatus::Unknown => Ok(WireMobMemberStatus::Unknown),
        other => Err(format!(
            "MobMemberStatus variant {other:?} has no WireMobMemberStatus mapping; \
             add an explicit arm in `project_member_status`"
        )),
    }
}

fn runtime_binding_from_wire(
    binding: meerkat_contracts::WireRuntimeBinding,
) -> Result<meerkat_mob::RuntimeBinding, String> {
    match binding {
        meerkat_contracts::WireRuntimeBinding::Session => Ok(meerkat_mob::RuntimeBinding::Session),
        meerkat_contracts::WireRuntimeBinding::External {
            address,
            bootstrap_token,
            identity,
        } => {
            let resolved = identity.resolve().map_err(|err| err.to_string())?;
            Ok(meerkat_mob::RuntimeBinding::External {
                peer_id: resolved.peer_id.to_string(),
                address,
                bootstrap_token,
                pubkey: resolved.pubkey,
            })
        }
    }
}

/// Convert a mob roster entry into the public typed wire shape. Used for
/// `mob/ensure_member`'s `Existed` outcome and for typed member-list
/// responses.
fn member_list_entry_wire(
    mob_id: &MobId,
    entry: &meerkat_mob::runtime::MobMemberListEntry,
) -> Result<MobMemberListEntryWire, String> {
    let identity_str = entry.agent_identity.to_string();
    Ok(MobMemberListEntryWire {
        agent_identity: identity_str.clone(),
        member_ref: meerkat_contracts::WireMemberRef::encode(mob_id.as_str(), &identity_str),
        role: entry.role.to_string(),
        runtime_mode: match entry.runtime_mode {
            MobRuntimeMode::AutonomousHost => WireMobRuntimeMode::AutonomousHost,
            MobRuntimeMode::TurnDriven => WireMobRuntimeMode::TurnDriven,
        },
        wired_to: entry
            .wired_to
            .iter()
            .map(std::string::ToString::to_string)
            .collect(),
        labels: entry.labels.clone(),
        status: project_member_status(entry.status)?,
        error: entry.error.clone(),
        is_final: entry.is_final,
    })
}

pub async fn handle_create(
    id: Option<RpcId>,
    params: Option<&RawValue>,
    state: &Arc<MobMcpState>,
) -> RpcResponse {
    handle_create_with_member_external_tools(id, params, state, None, |_| {}).await
}

/// [`handle_create`] whose members build with `member_external_tools` (the
/// creating connection's callback tools) in place of the state's own.
/// `on_created` runs with the new mob's id once the create succeeds.
pub(crate) async fn handle_create_with_member_external_tools(
    id: Option<RpcId>,
    params: Option<&RawValue>,
    state: &Arc<MobMcpState>,
    member_external_tools: Option<meerkat_mob::ExternalToolsProvider>,
    on_created: impl FnOnce(&MobId),
) -> RpcResponse {
    let params: MobCreateParams = match parse_params(params) {
        Ok(p) => p,
        Err(resp) => return resp.with_id(id),
    };

    let definition = match meerkat_mob_mcp::decode_public_mob_definition(params.definition) {
        Ok(definition) => definition,
        Err(error) => return invalid_params(id, format!("invalid mob definition: {error}")),
    };

    // The creator's claim token: the mob keeps only its verifier, written
    // before the mob is managed, and the token is returned once, here.
    let claim_token = match meerkat_mob::MobClaimToken::mint() {
        Ok(token) => token,
        Err(minting) => {
            return RpcResponse::error(id, error::INTERNAL_ERROR, minting.to_string());
        }
    };
    let result = state
        .mob_create_definition_with_claim_verifier(
            definition,
            member_external_tools,
            claim_token.verifier(),
        )
        .await;

    match result {
        Ok(mob_id) => {
            on_created(&mob_id);
            RpcResponse::success(
                id,
                MobCreateResult {
                    mob_id: mob_id.to_string(),
                    claim_token: claim_token.expose_secret().to_owned(),
                },
            )
        }
        Err(err) => mob_call_error(id, &err),
    }
}

pub async fn handle_list(id: Option<RpcId>, state: &Arc<MobMcpState>) -> RpcResponse {
    // One inventory read: the managed mobs and, when any persisted store
    // did not restore, the quarantined ones (each id in one of them).
    match state.mob_inventory().await {
        Ok(inventory) => {
            let result: MobListResult = meerkat_mob_mcp::wire_mob_list_result(&inventory);
            RpcResponse::success(id, result)
        }
        Err(err) => mob_call_error(id, &err),
    }
}

#[derive(Debug, Deserialize)]
pub struct MobIdParams {
    pub mob_id: String,
}

pub async fn handle_status(
    id: Option<RpcId>,
    params: Option<&RawValue>,
    state: &Arc<MobMcpState>,
) -> RpcResponse {
    let params: MobIdParams = match parse_params(params) {
        Ok(p) => p,
        Err(resp) => return resp.with_id(id),
    };
    let mob_id = match parse_mob_id(id.clone(), &params.mob_id) {
        Ok(m) => m,
        Err(resp) => return resp,
    };
    match state.mob_status(&mob_id).await {
        Ok(status) => RpcResponse::success(
            id,
            // A mob whose actor has stopped answers its typed failure as the
            // error below, so a status row carries none.
            MobStatusResult {
                mob_id: mob_id.to_string(),
                status: meerkat_mob_mcp::wire_mob_lifecycle_status(status),
                failure: None,
            },
        ),
        Err(err) => mob_call_error(id, &err),
    }
}

#[derive(Debug, Deserialize)]
pub struct MobMembersParams {
    pub mob_id: String,
}

pub async fn handle_members(
    id: Option<RpcId>,
    params: Option<&RawValue>,
    state: &Arc<MobMcpState>,
) -> RpcResponse {
    let params: MobMembersParams = match parse_params(params) {
        Ok(p) => p,
        Err(resp) => return resp.with_id(id),
    };
    let mob_id = match parse_mob_id(id.clone(), &params.mob_id) {
        Ok(m) => m,
        Err(resp) => return resp,
    };
    match state.mob_list_members(&mob_id).await {
        Ok(members) => {
            let typed: Result<Vec<_>, String> = members
                .iter()
                .map(|entry| member_list_entry_wire(&mob_id, entry))
                .collect();
            match typed {
                Ok(typed) => RpcResponse::success(
                    id,
                    MobMembersResult {
                        mob_id: mob_id.to_string(),
                        members: typed,
                    },
                ),
                Err(projection_error) => {
                    RpcResponse::error(id, error::INTERNAL_ERROR, projection_error)
                }
            }
        }
        Err(err) => mob_call_error(id, &err),
    }
}

async fn member_tool_convergence(
    state: &Arc<MobMcpState>,
    mob_id: &MobId,
    identity: &AgentIdentity,
    desired_revision: u64,
) -> Result<meerkat_contracts::WireIdentityConvergenceStatus, MobError> {
    let status = match state
        .mob_identity_convergence_status(mob_id, identity)
        .await?
    {
        IdentityStoredObservation::Valid(status) => status,
        IdentityStoredObservation::Missing => IdentityConvergenceStatus {
            identity: identity.clone(),
            intent_revision: Some(desired_revision),
            active_intent_revision: None,
            lease_epoch: None,
            decision: None,
            observed_at_ms: 0,
            detail: None,
        },
        IdentityStoredObservation::Unsupported { detail, .. }
        | IdentityStoredObservation::Malformed { detail, .. } => {
            return Err(MobError::WiringError(format!(
                "identity convergence status is unavailable: {detail}"
            )));
        }
    };
    Ok(status.to_wire())
}

pub async fn handle_member_tool_declaration(
    id: Option<RpcId>,
    params: Option<&RawValue>,
    state: &Arc<MobMcpState>,
) -> RpcResponse {
    let params: MobMemberToolDeclarationParams = match parse_params(params) {
        Ok(params) => params,
        Err(error) => return error.with_id(id),
    };
    let mob_id = match parse_mob_id(id.clone(), &params.mob_id) {
        Ok(mob_id) => mob_id,
        Err(response) => return response,
    };
    let identity = AgentIdentity::from(params.agent_identity.as_str());
    let record = match state.mob_identity_intent(&mob_id, &identity).await {
        Ok(IdentityStoredObservation::Valid(record)) => record,
        Ok(IdentityStoredObservation::Missing) => {
            return invalid_params(id, "member has no durable identity intent");
        }
        Ok(IdentityStoredObservation::Unsupported { detail, .. })
        | Ok(IdentityStoredObservation::Malformed { detail, .. }) => {
            return RpcResponse::error(id, error::INTERNAL_ERROR, detail);
        }
        Err(error) => return mob_call_error(id, &error),
    };
    let declaration = match &record.intent {
        IdentityIntent::Present { member, .. } => member.material.member_tool_declaration(),
        IdentityIntent::Absent { .. } => {
            return invalid_params(id, "member desired presence is absent");
        }
    };
    let convergence =
        match member_tool_convergence(state, &mob_id, &identity, record.intent_revision).await {
            Ok(status) => status,
            Err(error) => return mob_call_error(id, &error),
        };
    RpcResponse::success(
        id,
        MobMemberToolDeclarationResult {
            mob_id: mob_id.to_string(),
            agent_identity: identity.to_string(),
            desired_intent_revision: record.intent_revision,
            declaration: declaration.to_wire(),
            convergence,
        },
    )
}

pub async fn handle_apply_member_tool_declaration(
    id: Option<RpcId>,
    params: Option<&RawValue>,
    state: &Arc<MobMcpState>,
) -> RpcResponse {
    let params: MobApplyMemberToolDeclarationParams = match parse_params(params) {
        Ok(params) => params,
        Err(error) => return error.with_id(id),
    };
    let request = match ApplyMemberToolDeclaration::try_from(params) {
        Ok(request) => request,
        Err(error) => return invalid_params(id, error.to_string()),
    };
    let mob_id = request.mob_id.clone();
    match state
        .mob_apply_member_tool_declaration(&mob_id, request)
        .await
    {
        Ok(result) => RpcResponse::success(
            id,
            MobApplyMemberToolDeclarationResult {
                commit: result.commit.to_wire(),
                convergence: result.convergence.to_wire(),
            },
        ),
        Err(error) => mob_call_error(id, &error),
    }
}

pub async fn handle_adopt_member_identity_declaration(
    id: Option<RpcId>,
    params: Option<&RawValue>,
    state: &Arc<MobMcpState>,
) -> RpcResponse {
    let params: MobAdoptMemberIdentityDeclarationParams = match parse_params(params) {
        Ok(params) => params,
        Err(error) => return error.with_id(id),
    };
    let mob_id = match parse_mob_id(id.clone(), &params.mob_id) {
        Ok(mob_id) => mob_id,
        Err(response) => return response,
    };
    let request: Result<meerkat_mob::AdoptMemberIdentityDeclaration, _> = params.try_into();
    let request = match request {
        Ok(request) => request,
        Err(error) => return invalid_params(id, error.to_string()),
    };
    match state
        .mob_adopt_member_identity_declaration(&mob_id, request)
        .await
    {
        Ok(result) => RpcResponse::success(
            id,
            MobAdoptMemberIdentityDeclarationResult {
                adoption: result.adoption.to_wire(),
                convergence: result.convergence.to_wire(),
            },
        ),
        Err(error) => mob_call_error(id, &error),
    }
}

pub async fn handle_resolve_identity_convergence_block(
    id: Option<RpcId>,
    params: Option<&RawValue>,
    state: &Arc<MobMcpState>,
) -> RpcResponse {
    let params: MobResolveIdentityConvergenceBlockParams = match parse_params(params) {
        Ok(params) => params,
        Err(error) => return error.with_id(id),
    };
    let mob_id = match parse_mob_id(id.clone(), &params.mob_id) {
        Ok(mob_id) => mob_id,
        Err(response) => return response,
    };
    let request_id = match IdentityConvergenceResolutionId::new(params.request_id) {
        Ok(request_id) => request_id,
        Err(error) => return invalid_params(id, error.to_string()),
    };
    let request = ResolveIdentityConvergenceBlock {
        mob_id: mob_id.clone(),
        agent_identity: AgentIdentity::from(params.agent_identity.as_str()),
        request_id,
        expected_desired_revision: params.expected_desired_revision,
        observed_active_revision: params.observed_active_revision,
        convergence: params.convergence.into(),
    };
    match state
        .mob_resolve_identity_convergence_block(&mob_id, request)
        .await
    {
        Ok(result) => RpcResponse::success(
            id,
            MobResolveIdentityConvergenceBlockResult {
                outcome: result.outcome.to_wire(),
                convergence: result.convergence.to_wire(),
            },
        ),
        Err(error) => mob_call_error(id, &error),
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MobSpawnParams {
    pub mob_id: String,
    pub profile: String,
    pub agent_identity: String,
    #[serde(default)]
    pub initial_message: Option<ContentInput>,
    #[serde(default)]
    pub runtime_mode: Option<MobRuntimeMode>,
    #[serde(default)]
    pub backend: Option<MobBackendKind>,
    #[serde(default)]
    pub labels: Option<BTreeMap<String, String>>,
    #[serde(default)]
    pub context: Option<Value>,
    #[serde(default)]
    pub additional_instructions: Option<Vec<String>>,
    // DELETE_ME A10: the RPC mirrors every non-internal `SpawnMemberSpec`
    // field. The first pass added `binding`, `shell_env`, and
    // `auto_wire_parent`; A3 + C1 unblocked `launch_mode`; and this pass
    // adds `tool_access_policy`, `inherited_tool_filter`, and
    // `override_profile` to reach full parity with Rust-in-process spawn.
    // Internal-only profile fields stay behind the RPC boundary: override
    // profiles parse through a public wire-owned profile shape and are then
    // converted into the runtime profile type.
    /// Optional runtime binding for external-peer members (maps to
    /// SpawnMemberSpec::binding).
    #[serde(default)]
    pub binding: Option<meerkat_contracts::WireRuntimeBinding>,
    /// Per-agent environment variables injected into shell tool subprocesses
    /// (maps to SpawnMemberSpec::shell_env).
    #[serde(default)]
    pub shell_env: Option<std::collections::HashMap<String, String>>,
    /// Whether the spawned member should be auto-wired to its spawner
    /// (maps to SpawnMemberSpec::auto_wire_parent).
    #[serde(default)]
    pub auto_wire_parent: Option<bool>,
    /// How this member should be launched (fresh / resume / fork)
    /// (maps to SpawnMemberSpec::launch_mode). Defaults to `Fresh`.
    #[serde(default)]
    pub launch_mode: Option<meerkat_mob::MemberLaunchMode>,
    /// Tool access policy for the spawned member
    /// (maps to SpawnMemberSpec::tool_access_policy).
    #[serde(default)]
    pub tool_access_policy: Option<meerkat_core::ops::ToolAccessPolicy>,
    /// Legacy name-only inherited tool filter. Runtime-backed spawn rejects
    /// this field because inherited visibility now requires witnesses from
    /// agent-owned spawn tooling.
    #[serde(default)]
    pub inherited_tool_filter: Option<meerkat_core::tool_scope::ToolFilter>,
    /// Public profile override for `mob/spawn`. The handler converts this
    /// wire-owned profile into the internal profile type with runtime-owned
    /// Rust tool bundles intentionally empty.
    #[serde(default)]
    pub override_profile: Option<WireMobProfile>,
    /// Field-scoped model override applied over the current definition profile.
    #[serde(default)]
    pub model_override: Option<String>,
    /// Explicit provider binding for this member's session build.
    ///
    /// The mob runtime refuses ambient credential selection; callers
    /// that spawn live model-backed members must name the realm binding
    /// that owns auth resolution.
    #[serde(default)]
    pub auth_binding: Option<WireAuthBindingRef>,
    /// Multi-host placement (ADJ-7): the bound member host's comms
    /// `PeerId` string. `None` places on the controlling host. Admission
    /// (bound host, capabilities, portability) is machine-owned.
    #[serde(default)]
    pub placement: Option<String>,
    /// Whether the phases of the member's kickoff are told to its wired
    /// peers (maps to SpawnMemberSpec::kickoff_notices). Omitted means
    /// `wired_peers`.
    #[serde(default)]
    pub kickoff_notices: Option<meerkat_mob::KickoffNotices>,
}

pub async fn handle_spawn(
    id: Option<RpcId>,
    params: Option<&RawValue>,
    state: &Arc<MobMcpState>,
) -> RpcResponse {
    let params: MobSpawnParams = match parse_params(params) {
        Ok(p) => p,
        Err(resp) => return resp.with_id(id),
    };
    let mob_id = match parse_mob_id(id.clone(), &params.mob_id) {
        Ok(m) => m,
        Err(resp) => return resp,
    };
    if let Err(err) = meerkat::surface::validate_public_surface_metadata(
        params.labels.as_ref(),
        params.context.as_ref(),
    ) {
        return invalid_params(id, err);
    }
    let mut spec = SpawnMemberSpec::new(params.profile.as_str(), params.agent_identity.as_str());
    spec.initial_message = params.initial_message;
    spec.runtime_mode = params.runtime_mode;
    spec.backend = params.backend;
    spec.context = params.context;
    spec.labels = params.labels;
    spec.additional_instructions = params.additional_instructions;
    if let Some(binding) = params.binding {
        match runtime_binding_from_wire(binding) {
            Ok(binding) => spec.binding = Some(binding),
            Err(err) => return invalid_params(id, err),
        }
    }
    if let Some(shell_env) = params.shell_env {
        spec.shell_env = Some(shell_env);
    }
    if let Some(auto_wire_parent) = params.auto_wire_parent {
        spec.auto_wire_parent = auto_wire_parent;
    }
    if let Some(launch_mode) = params.launch_mode {
        spec.launch_mode = launch_mode;
    }
    if let Some(tool_access_policy) = params.tool_access_policy {
        spec.tool_access_policy = Some(tool_access_policy);
    }
    if let Some(placement) = params.placement {
        spec.placement = Some(meerkat_mob::machines::mob_machine::HostId::from(placement));
    }
    if let Some(kickoff_notices) = params.kickoff_notices {
        spec.kickoff_notices = kickoff_notices;
    }
    if params.inherited_tool_filter.is_some() {
        return invalid_params(
            id,
            "inherited_tool_filter is name-only and no longer accepted for runtime-backed mob spawn; use agent-owned spawn tooling so tool witnesses are captured",
        );
    }
    if let Some(override_profile) = params.override_profile {
        match profile_from_wire(override_profile) {
            Ok(profile) => spec.override_profile = Some(profile),
            Err(err) => {
                return invalid_params(id, format!("override_profile.output_schema: {err}"));
            }
        }
    }
    spec.model_override = params.model_override;
    if let Some(auth_binding) = params.auth_binding {
        // Reconstruct origin: Configured server-side (client cannot forge it).
        spec.auth_binding = Some(auth_binding.into());
    }
    match state.mob_spawn_spec(&mob_id, spec).await {
        Ok(spawn_result) => RpcResponse::success(id, spawn_result_payload(&mob_id, &spawn_result)),
        Err(err) => mob_call_error(id, &err),
    }
}

// ---------------------------------------------------------------------------
// mob/spawn_many
// ---------------------------------------------------------------------------

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MobSpawnManyParams {
    pub mob_id: String,
    pub specs: Vec<MobSpawnSpecParams>,
}

/// Per-member spec within a `mob/spawn_many` batch.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MobSpawnSpecParams {
    pub profile: String,
    pub agent_identity: String,
    #[serde(default)]
    pub initial_message: Option<ContentInput>,
    #[serde(default)]
    pub runtime_mode: Option<MobRuntimeMode>,
    #[serde(default)]
    pub backend: Option<MobBackendKind>,
    #[serde(default)]
    pub labels: Option<BTreeMap<String, String>>,
    #[serde(default)]
    pub context: Option<Value>,
    #[serde(default)]
    pub additional_instructions: Option<Vec<String>>,
    #[serde(default)]
    pub model_override: Option<String>,
    #[serde(default)]
    pub placement: Option<WireHostRef>,
    #[serde(default)]
    pub auth_binding: Option<WireAuthBindingRef>,
    /// Whether the phases of this member's kickoff are told to its wired
    /// peers (maps to SpawnMemberSpec::kickoff_notices). Omitted means
    /// `wired_peers`.
    #[serde(default)]
    pub kickoff_notices: Option<meerkat_mob::KickoffNotices>,
}

fn spawn_many_spec_from_params(params: &MobSpawnSpecParams) -> Result<SpawnMemberSpec, String> {
    meerkat::surface::validate_public_surface_metadata(
        params.labels.as_ref(),
        params.context.as_ref(),
    )?;
    let mut spec = SpawnMemberSpec::new(params.profile.as_str(), params.agent_identity.as_str());
    spec.initial_message = params.initial_message.clone();
    spec.runtime_mode = params.runtime_mode;
    spec.backend = params.backend;
    spec.context = params.context.clone();
    spec.labels = params.labels.clone();
    spec.additional_instructions = params.additional_instructions.clone();
    spec.model_override = params.model_override.clone();
    spec.placement = params
        .placement
        .clone()
        .map(|host| meerkat_mob::machines::mob_machine::HostId::from(host.0));
    spec.auth_binding = params.auth_binding.clone().map(Into::into);
    if let Some(kickoff_notices) = params.kickoff_notices {
        spec.kickoff_notices = kickoff_notices;
    }
    Ok(spec)
}

/// Handle `mob/spawn_many` — batch spawn multiple members.
pub async fn handle_spawn_many(
    id: Option<RpcId>,
    params: Option<&RawValue>,
    state: &Arc<MobMcpState>,
) -> RpcResponse {
    let params: MobSpawnManyParams = match parse_params(params) {
        Ok(p) => p,
        Err(resp) => return resp.with_id(id),
    };
    let mob_id = match parse_mob_id(id.clone(), &params.mob_id) {
        Ok(m) => m,
        Err(resp) => return resp,
    };

    let mut specs = Vec::with_capacity(params.specs.len());
    for s in &params.specs {
        match spawn_many_spec_from_params(s) {
            Ok(spec) => specs.push(spec),
            Err(err) => return invalid_params(id, err),
        }
    }

    match state.mob_spawn_many(&mob_id, specs).await {
        Ok(results) => {
            let entries: Vec<MobSpawnManyResultEntry> = results
                .into_iter()
                .map(|r| match r {
                    Ok(spawn_result) => {
                        let identity_str = spawn_result.agent_identity.to_string();
                        MobSpawnManyResultEntry::spawned(
                            identity_str.clone(),
                            WireMemberRef::encode(mob_id.as_str(), &identity_str),
                        )
                    }
                    Err(err) => MobSpawnManyResultEntry::failed_with_error_details(
                        err.cause(),
                        err.to_string(),
                        err.error().wire_error_code(),
                        err.error().structured_data(),
                    ),
                })
                .collect();
            RpcResponse::success(id, MobSpawnManyResult { results: entries })
        }
        Err(err) => mob_call_error(id, &err),
    }
}

#[derive(Debug, Deserialize)]
pub struct MobMemberParams {
    pub mob_id: String,
    pub agent_identity: String,
}

pub async fn handle_retire(
    id: Option<RpcId>,
    params: Option<&RawValue>,
    state: &Arc<MobMcpState>,
) -> RpcResponse {
    let params: MobMemberParams = match parse_params(params) {
        Ok(p) => p,
        Err(resp) => return resp.with_id(id),
    };
    let mob_id = match parse_mob_id(id.clone(), &params.mob_id) {
        Ok(m) => m,
        Err(resp) => return resp,
    };
    match state
        .mob_retire_reporting(&mob_id, AgentIdentity::from(params.agent_identity.as_str()))
        .await
    {
        Ok(reporting) => RpcResponse::success(
            id,
            MobRetireMemberResult::new(true, reporting_members_wire(reporting)),
        ),
        Err(err) => mob_call_error(id, &err),
    }
}

/// The wire form of the members a retire or a release leaves refused until
/// each is released.
fn reporting_members_wire(
    reporting: Vec<(MobId, AgentIdentity)>,
) -> Vec<meerkat_contracts::MobReportingMember> {
    reporting
        .into_iter()
        .map(|(mob_id, member)| meerkat_contracts::MobReportingMember {
            mob_id: mob_id.to_string(),
            agent_identity: member.to_string(),
        })
        .collect()
}

/// Handle `mob/release_member`: release an idle member's live session in
/// this process. The member stays seated on its session and its next
/// delivery wakes it.
pub async fn handle_release_member(
    id: Option<RpcId>,
    params: Option<&RawValue>,
    state: &Arc<MobMcpState>,
) -> RpcResponse {
    let params: meerkat_contracts::MobReleaseMemberParams = match parse_params(params) {
        Ok(p) => p,
        Err(resp) => return resp.with_id(id),
    };
    let mob_id = match parse_mob_id(id.clone(), &params.mob_id) {
        Ok(m) => m,
        Err(resp) => return resp,
    };
    let identity = AgentIdentity::from(params.agent_identity.as_str());
    match state
        .mob_release_member_expecting_wire(
            &mob_id,
            &identity,
            params.expected_session_id.as_deref(),
        )
        .await
    {
        Ok(released) => RpcResponse::success(
            id,
            released.into_wire(mob_id.to_string(), identity.to_string()),
        ),
        Err(err) => mob_call_error(id, &err),
    }
}

#[derive(Debug, Deserialize)]
pub struct MobRespawnParams {
    pub mob_id: String,
    pub agent_identity: String,
    #[serde(default)]
    pub initial_message: Option<ContentInput>,
}

pub async fn handle_respawn(
    id: Option<RpcId>,
    params: Option<&RawValue>,
    state: &Arc<MobMcpState>,
) -> RpcResponse {
    let params: MobRespawnParams = match parse_params(params) {
        Ok(p) => p,
        Err(resp) => return resp.with_id(id),
    };
    let mob_id = match parse_mob_id(id.clone(), &params.mob_id) {
        Ok(m) => m,
        Err(resp) => return resp,
    };
    match state
        .mob_respawn(
            &mob_id,
            AgentIdentity::from(params.agent_identity.as_str()),
            params.initial_message,
        )
        .await
    {
        Ok(receipt) => respawn_result_response(id, &mob_id, Ok(receipt)),
        Err(err) => respawn_result_response(id, &mob_id, Err(err)),
    }
}

fn respawn_receipt_wire(mob_id: &MobId, receipt: &MemberRespawnReceipt) -> MobRespawnReceipt {
    let identity_str = receipt.identity.to_string();
    // App-facing respawn receipt exposes only identity-native fields and the
    // server-resolved `member_ref`. Binding-era fence tokens are retired per
    // dogma #10 — callers never reason about incarnation counters. The
    // typed `status` outcome on the parent response communicates success;
    // clients that need "before vs after" observability should track their
    // own state around the call.
    MobRespawnReceipt {
        identity: identity_str.clone(),
        member_ref: meerkat_contracts::WireMemberRef::encode(mob_id.as_str(), &identity_str),
    }
}

fn respawn_result_response(
    id: Option<RpcId>,
    mob_id: &MobId,
    result: Result<MemberRespawnReceipt, MobRespawnError>,
) -> RpcResponse {
    match result {
        Ok(receipt) => RpcResponse::success(
            id,
            MobRespawnResult {
                status: WireMobRespawnOutcome::Completed,
                receipt: respawn_receipt_wire(mob_id, &receipt),
                failed_peer_ids: Vec::new(),
            },
        ),
        Err(MobRespawnError::TopologyRestoreFailed {
            receipt,
            failed_peer_ids,
        }) => RpcResponse::success(
            id,
            MobRespawnResult {
                status: WireMobRespawnOutcome::TopologyRestoreFailed,
                receipt: respawn_receipt_wire(mob_id, &receipt),
                failed_peer_ids: failed_peer_ids
                    .iter()
                    .map(std::string::ToString::to_string)
                    .collect(),
            },
        ),
        Err(err) => mob_call_error(id, &err),
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MobWireParams {
    pub mob_id: String,
    pub member: String,
    pub peer: meerkat_mob::PeerTarget,
}

pub async fn handle_wire(
    id: Option<RpcId>,
    params: Option<&RawValue>,
    state: &Arc<MobMcpState>,
) -> RpcResponse {
    let params: MobWireParams = match parse_params(params) {
        Ok(p) => p,
        Err(resp) => return resp.with_id(id),
    };
    let mob_id = match parse_mob_id(id.clone(), &params.mob_id) {
        Ok(m) => m,
        Err(resp) => return resp,
    };
    match state
        .mob_wire(
            &mob_id,
            AgentIdentity::from(params.member.as_str()),
            params.peer,
        )
        .await
    {
        Ok(()) => RpcResponse::success(id, MobWireResult { wired: true }),
        Err(err) => mob_call_error(id, &err),
    }
}

fn member_wire_edge_wire(edge: meerkat_mob::event::MemberWireEdge) -> MobWireMembersBatchEdge {
    MobWireMembersBatchEdge {
        a: edge.a.to_string(),
        b: edge.b.to_string(),
    }
}

pub async fn handle_wire_members_batch(
    id: Option<RpcId>,
    params: Option<&RawValue>,
    state: &Arc<MobMcpState>,
) -> RpcResponse {
    let params: MobWireMembersBatchParams = match parse_params(params) {
        Ok(p) => p,
        Err(resp) => return resp.with_id(id),
    };
    let mob_id = match parse_mob_id(id.clone(), &params.mob_id) {
        Ok(m) => m,
        Err(resp) => return resp,
    };
    let edges = params
        .edges
        .into_iter()
        .map(|edge| {
            (
                AgentIdentity::from(edge.a.as_str()),
                AgentIdentity::from(edge.b.as_str()),
            )
        })
        .collect::<Vec<_>>();
    let handle = match state.handle_for(&mob_id).await {
        Ok(handle) => handle,
        Err(err) => return mob_call_error(id, &err),
    };
    match handle.wire_members_batch(edges).await {
        Ok(report) => RpcResponse::success(
            id,
            MobWireMembersBatchResult {
                requested: report.requested,
                wired: report
                    .wired
                    .into_iter()
                    .map(member_wire_edge_wire)
                    .collect(),
                already_wired: report
                    .already_wired
                    .into_iter()
                    .map(member_wire_edge_wire)
                    .collect(),
            },
        ),
        Err(err) => mob_call_error(id, &err),
    }
}

pub async fn handle_unwire(
    id: Option<RpcId>,
    params: Option<&RawValue>,
    state: &Arc<MobMcpState>,
) -> RpcResponse {
    let params: MobWireParams = match parse_params(params) {
        Ok(p) => p,
        Err(resp) => return resp.with_id(id),
    };
    let mob_id = match parse_mob_id(id.clone(), &params.mob_id) {
        Ok(m) => m,
        Err(resp) => return resp,
    };
    match state
        .mob_unwire(
            &mob_id,
            AgentIdentity::from(params.member.as_str()),
            params.peer,
        )
        .await
    {
        Ok(()) => RpcResponse::success(id, MobUnwireResult { unwired: true }),
        Err(err) => mob_call_error(id, &err),
    }
}

pub use meerkat_contracts::{MobLifecycleParams, WireMobLifecycleAction};

pub async fn handle_lifecycle(
    id: Option<RpcId>,
    params: Option<&RawValue>,
    state: &Arc<MobMcpState>,
) -> RpcResponse {
    let params: MobLifecycleParams = match parse_params(params) {
        Ok(p) => p,
        Err(resp) => return resp.with_id(id),
    };
    let mob_id = match parse_mob_id(id.clone(), &params.mob_id) {
        Ok(m) => m,
        Err(resp) => return resp,
    };
    // `destroy` returns a structured `MobDestroyReport` only on complete
    // cleanup. Incomplete cleanup is a typed JSON-RPC error carrying that
    // report, which keeps `ok: true` reserved for fully completed destroy.
    let mut stop_report = None;
    let destroy_report = match params.action {
        WireMobLifecycleAction::Stop => match state.mob_stop(&mob_id).await {
            Ok(report) => {
                stop_report = match serde_json::to_value(&report) {
                    Ok(value) => Some(value),
                    Err(err) => {
                        return invalid_params(id, format!("stop report serialize: {err}"));
                    }
                };
                None
            }
            Err(err) => return mob_call_error(id, &err),
        },
        WireMobLifecycleAction::Resume => match state.mob_resume(&mob_id).await {
            Ok(()) => None,
            Err(err) => return mob_call_error(id, &err),
        },
        WireMobLifecycleAction::Complete => match state.mob_complete(&mob_id).await {
            Ok(()) => None,
            Err(err) => return mob_call_error(id, &err),
        },
        WireMobLifecycleAction::Reset => match state.mob_reset(&mob_id).await {
            Ok(()) => None,
            Err(err) => return mob_call_error(id, &err),
        },
        WireMobLifecycleAction::Destroy => match state.mob_destroy(&mob_id).await {
            Ok(report) => Some(report),
            Err(MobMcpDestroyError::Incomplete { report }) => {
                return destroy_incomplete_response(id, &report);
            }
            Err(MobMcpDestroyError::Mob(err)) => return mob_call_error(id, &err),
        },
    };
    let destroy_report = destroy_report
        .as_ref()
        .map(meerkat_contracts::WireMobDestroyReport::from);
    RpcResponse::success(
        id,
        MobLifecycleResult {
            mob_id: mob_id.to_string(),
            action: params.action,
            ok: true,
            destroy_report,
            stop_report,
        },
    )
}

#[derive(Debug, Deserialize)]
pub struct MobAppendSystemContextParams {
    pub mob_id: String,
    pub agent_identity: String,
    pub text: String,
    #[serde(default)]
    pub source: Option<String>,
    #[serde(default)]
    pub idempotency_key: Option<String>,
}

pub type MobMemberSendParams = meerkat_contracts::MobMemberSendParams;
pub type MobMemberSendResult = meerkat_contracts::MobMemberSendResult;
pub type MobIngressInteractionParams = meerkat_contracts::MobIngressInteractionParams;
pub type MobIngressInteractionResult = meerkat_contracts::MobIngressInteractionResult;

pub async fn handle_member_send(
    id: Option<RpcId>,
    params: Option<&RawValue>,
    state: &Arc<MobMcpState>,
) -> RpcResponse {
    let params: MobMemberSendParams = match parse_params(params) {
        Ok(p) => p,
        Err(resp) => return resp.with_id(id),
    };
    let mob_id = match parse_mob_id(id.clone(), &params.mob_id) {
        Ok(m) => m,
        Err(resp) => return resp,
    };
    let agent_identity = AgentIdentity::from(params.agent_identity.as_str());
    let content = match ContentInput::try_from(params.content) {
        Ok(content) => content,
        Err(error) => return invalid_params(id, error),
    };
    if let Some(key) = params.idempotency_key.as_deref() {
        // A keyed send is a member continuation, which has no render slot.
        if params.render_metadata.is_some() {
            return invalid_params(id, "render_metadata does not combine with idempotency_key");
        }
        return match state
            .mob_member_send_keyed(
                &mob_id,
                agent_identity.clone(),
                content,
                params.handling_mode.into(),
                key,
            )
            .await
        {
            Ok(continuation) => {
                let identity_str = agent_identity.to_string();
                RpcResponse::success(
                    id,
                    MobMemberSendResult {
                        mob_id: mob_id.to_string(),
                        agent_identity: identity_str.clone(),
                        member_ref: meerkat_contracts::WireMemberRef::encode(
                            mob_id.as_str(),
                            &identity_str,
                        ),
                        handling_mode: params.handling_mode,
                        continuation: Some(continuation),
                        // The continuation status names a keyed send's input.
                        admission: None,
                    },
                )
            }
            Err(err) => mob_call_error(id, &err),
        };
    }
    match state
        .mob_member_send(
            &mob_id,
            agent_identity.clone(),
            content,
            params.handling_mode.into(),
            params.render_metadata.map(Into::into),
        )
        .await
    {
        Ok(receipt) => {
            let identity_str = receipt.identity.to_string();
            RpcResponse::success(
                id,
                MobMemberSendResult {
                    mob_id: mob_id.to_string(),
                    agent_identity: identity_str.clone(),
                    member_ref: meerkat_contracts::WireMemberRef::encode(
                        mob_id.as_str(),
                        &identity_str,
                    ),
                    handling_mode: receipt.handling_mode.into(),
                    continuation: None,
                    admission: receipt
                        .admission
                        .as_ref()
                        .map(meerkat_contracts::WireMemberInputAdmission::from),
                },
            )
        }
        Err(err) => mob_call_error(id, &err),
    }
}

pub async fn handle_ingress_interaction(
    id: Option<RpcId>,
    params: Option<&RawValue>,
    state: &Arc<MobMcpState>,
) -> RpcResponse {
    let params: MobIngressInteractionParams = match parse_params(params) {
        Ok(p) => p,
        Err(resp) => return resp.with_id(id),
    };
    let mob_id = match parse_mob_id(id.clone(), &params.mob_id) {
        Ok(m) => m,
        Err(resp) => return resp,
    };
    let spec = match spawn_spec_from_wire(&params.spec) {
        Ok(spec) => spec,
        Err(err) => return invalid_params(id, err),
    };
    let content = match ContentInput::try_from(params.content) {
        Ok(content) => content,
        Err(error) => return invalid_params(id, error),
    };
    let outcome = match state
        .mob_ingress_interaction(
            &mob_id,
            spec,
            content,
            params.handling_mode.into(),
            params.render_metadata.map(Into::into),
        )
        .await
    {
        Ok(outcome) => outcome,
        Err(err) => return mob_call_error(id, &err),
    };
    let meerkat_mob_mcp::MobIngressInteractionOutcome {
        ensure_outcome,
        delivery: receipt,
        events_after_cursor,
        latest_event_cursor,
    } = outcome;
    let ensure_outcome = match ensure_outcome {
        meerkat_mob::runtime::EnsureMemberOutcome::Spawned(spawn) => {
            meerkat_contracts::MobEnsureMemberOutcomeWire::Spawned(spawn_receipt_wire(
                &mob_id, &spawn,
            ))
        }
        meerkat_mob::runtime::EnsureMemberOutcome::Existed(entry) => {
            match member_list_entry_wire(&mob_id, &entry) {
                Ok(wire) => meerkat_contracts::MobEnsureMemberOutcomeWire::Existed(wire),
                Err(projection_error) => {
                    return RpcResponse::error(id, error::INTERNAL_ERROR, projection_error);
                }
            }
        }
    };
    let identity_str = receipt.identity.to_string();
    let delivery = MobMemberSendResult {
        mob_id: mob_id.to_string(),
        agent_identity: identity_str.clone(),
        member_ref: meerkat_contracts::WireMemberRef::encode(mob_id.as_str(), &identity_str),
        handling_mode: receipt.handling_mode.into(),
        continuation: None,
        admission: receipt
            .admission
            .as_ref()
            .map(meerkat_contracts::WireMemberInputAdmission::from),
    };
    RpcResponse::success(
        id,
        MobIngressInteractionResult {
            mob_id: mob_id.to_string(),
            agent_identity: identity_str.clone(),
            member_ref: meerkat_contracts::WireMemberRef::encode(mob_id.as_str(), &identity_str),
            ensure_outcome,
            delivery,
            events_after_cursor,
            latest_event_cursor,
        },
    )
}

pub async fn handle_append_system_context(
    id: Option<RpcId>,
    params: Option<&RawValue>,
    state: &Arc<MobMcpState>,
    _runtime: &SessionRuntime,
) -> RpcResponse {
    let params: MobAppendSystemContextParams = match parse_params(params) {
        Ok(p) => p,
        Err(resp) => return resp.with_id(id),
    };
    let mob_id = match parse_mob_id(id.clone(), &params.mob_id) {
        Ok(m) => m,
        Err(resp) => return resp,
    };
    let agent_identity = AgentIdentity::from(params.agent_identity.as_str());
    match state
        .mob_append_system_context(
            &mob_id,
            &agent_identity,
            AppendSystemContextRequest {
                content: meerkat_core::lifecycle::run_primitive::CoreRenderable::text(params.text),
                source: params.source,
                idempotency_key: params.idempotency_key,
            },
        )
        .await
    {
        Ok((_bridge_session_id, result)) => RpcResponse::success(
            id,
            MobAppendSystemContextResult {
                mob_id: mob_id.to_string(),
                agent_identity: agent_identity.to_string(),
                status: result.status.into(),
            },
        ),
        Err(err) => mob_call_error(id, &err),
    }
}

// ---------------------------------------------------------------------------
// Operator instructions (host verbs; never agent tools)
// ---------------------------------------------------------------------------

/// The JSON-RPC answer of an operator-instruction failure: a typed refusal
/// carries its closed code in `data.instruction_set_code`; a mob that cannot
/// answer maps as every mob verb does.
fn operator_instruction_error_response(
    id: Option<RpcId>,
    failure: &meerkat_mob::OperatorInstructionError,
) -> RpcResponse {
    match (failure, failure.code()) {
        (meerkat_mob::OperatorInstructionError::Mob(error), _) => mob_call_error(id, error),
        (_, Some(code)) => super::instruction_set_error_response(id, code, failure.to_string()),
        (_, None) => RpcResponse::error(id, error::INTERNAL_ERROR, failure.to_string()),
    }
}

pub async fn handle_set_instruction(
    id: Option<RpcId>,
    params: Option<&RawValue>,
    state: &Arc<MobMcpState>,
) -> RpcResponse {
    let params: meerkat_contracts::MobSetInstructionParams = match parse_params(params) {
        Ok(params) => params,
        Err(response) => return response.with_id(id),
    };
    let mob_id = match parse_mob_id(id.clone(), &params.mob_id) {
        Ok(mob_id) => mob_id,
        Err(response) => return response,
    };
    let write = meerkat_mob::OperatorInstructionWrite {
        slot: params.slot(),
        revision: params.revision,
        body: params.body,
        content_sha256: params.content_sha256,
        target: meerkat_mob::OperatorInstructionTarget::from_wire(params.target),
    };
    match state.mob_set_instruction(&mob_id, write).await {
        Ok(receipt) => RpcResponse::success(id, receipt.to_wire()),
        Err(failure) => operator_instruction_error_response(id, &failure),
    }
}

pub async fn handle_revoke_instruction(
    id: Option<RpcId>,
    params: Option<&RawValue>,
    state: &Arc<MobMcpState>,
) -> RpcResponse {
    let params: meerkat_contracts::MobRevokeInstructionParams = match parse_params(params) {
        Ok(params) => params,
        Err(response) => return response.with_id(id),
    };
    let mob_id = match parse_mob_id(id.clone(), &params.mob_id) {
        Ok(mob_id) => mob_id,
        Err(response) => return response,
    };
    match state
        .mob_revoke_instruction(&mob_id, params.slot(), params.revision)
        .await
    {
        Ok(receipt) => RpcResponse::success(id, receipt.to_wire()),
        Err(failure) => operator_instruction_error_response(id, &failure),
    }
}

pub async fn handle_instruction_status(
    id: Option<RpcId>,
    params: Option<&RawValue>,
    state: &Arc<MobMcpState>,
) -> RpcResponse {
    let params: meerkat_contracts::MobInstructionStatusParams = match parse_params(params) {
        Ok(params) => params,
        Err(response) => return response.with_id(id),
    };
    let mob_id = match parse_mob_id(id.clone(), &params.mob_id) {
        Ok(mob_id) => mob_id,
        Err(response) => return response,
    };
    let query = meerkat_mob::OperatorInstructionStatusQuery {
        namespace: params.namespace,
        key: params.key,
        agent_identity: params.agent_identity.map(AgentIdentity::from),
        profile: params.profile.map(meerkat_mob::ProfileName::from),
        offset: params
            .offset
            .map_or(0, |offset| usize::try_from(offset).unwrap_or(usize::MAX)),
        limit: params
            .limit
            .map(|limit| usize::try_from(limit).unwrap_or(usize::MAX)),
    };
    match state.mob_instruction_status(&mob_id, query).await {
        Ok(page) => RpcResponse::success(id, page.to_wire()),
        Err(failure) => operator_instruction_error_response(id, &failure),
    }
}

#[derive(Debug, Deserialize)]
pub struct MobFlowsParams {
    pub mob_id: String,
}

#[derive(Debug, Deserialize)]
pub struct MobEventsParams {
    pub mob_id: String,
    #[serde(default)]
    pub after_cursor: u64,
    #[serde(default = "default_events_limit")]
    pub limit: usize,
    #[serde(default)]
    pub strict: bool,
}

const fn default_events_limit() -> usize {
    100
}

pub async fn handle_events(
    id: Option<RpcId>,
    params: Option<&RawValue>,
    state: &Arc<MobMcpState>,
) -> RpcResponse {
    let params: MobEventsParams = match parse_params(params) {
        Ok(p) => p,
        Err(resp) => return resp.with_id(id),
    };
    let mob_id = meerkat_mob::MobId::from(params.mob_id.as_str());
    let result = if params.strict {
        state
            .mob_events_strict(&mob_id, params.after_cursor, params.limit)
            .await
    } else {
        state
            .mob_events(&mob_id, params.after_cursor, params.limit)
            .await
    };
    match result {
        Ok(events) => {
            let events: Result<Vec<Value>, serde_json::Error> =
                events.iter().map(serde_json::to_value).collect();
            match events {
                Ok(events) => RpcResponse::success(id, MobEventsResult { events }),
                Err(err) => RpcResponse::error(
                    id,
                    error::INTERNAL_ERROR,
                    format!("failed to serialize mob events: {err}"),
                ),
            }
        }
        Err(err) => mob_call_error(id, &err),
    }
}

pub async fn handle_flows(
    id: Option<RpcId>,
    params: Option<&RawValue>,
    state: &Arc<MobMcpState>,
) -> RpcResponse {
    let params: MobFlowsParams = match parse_params(params) {
        Ok(p) => p,
        Err(resp) => return resp.with_id(id),
    };
    let mob_id = match parse_mob_id(id.clone(), &params.mob_id) {
        Ok(m) => m,
        Err(resp) => return resp,
    };
    match state.mob_list_flows(&mob_id).await {
        Ok(flows) => RpcResponse::success(
            id,
            MobFlowsResult {
                mob_id: mob_id.to_string(),
                flows,
            },
        ),
        Err(err) => mob_call_error(id, &err),
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MobFlowRunParams {
    pub mob_id: String,
    pub flow_id: String,
    #[serde(default)]
    pub params: Value,
}

pub async fn handle_flow_run(
    id: Option<RpcId>,
    params: Option<&RawValue>,
    state: &Arc<MobMcpState>,
) -> RpcResponse {
    let params: MobFlowRunParams = match parse_params(params) {
        Ok(p) => p,
        Err(resp) => return resp.with_id(id),
    };
    let mob_id = match parse_mob_id(id.clone(), &params.mob_id) {
        Ok(m) => m,
        Err(resp) => return resp,
    };
    match state
        .mob_run_flow(
            &mob_id,
            FlowId::from(params.flow_id.as_str()),
            params.params,
        )
        .await
    {
        Ok(run_id) => RpcResponse::success(
            id,
            MobFlowRunResult {
                run_id: run_id.to_string(),
            },
        ),
        Err(err) => mob_call_error(id, &err),
    }
}

pub async fn handle_run(
    id: Option<RpcId>,
    params: Option<&RawValue>,
    state: &Arc<MobMcpState>,
) -> RpcResponse {
    let params: MobRunParams = match parse_params(params) {
        Ok(p) => p,
        Err(resp) => return resp.with_id(id),
    };
    let mob_id = match parse_mob_id(id.clone(), &params.mob_id) {
        Ok(m) => m,
        Err(resp) => return resp,
    };
    let activation_params = match bind_prompt_param(params.params, params.prompt) {
        Ok(params) => params,
        Err(message) => return invalid_params(id, message),
    };
    let flow_id = FlowId::from(params.flow_id.as_deref().unwrap_or("main"));
    match state
        .mob_run_flow(&mob_id, flow_id, activation_params)
        .await
    {
        Ok(run_id) => RpcResponse::success(
            id,
            MobFlowRunResult {
                run_id: run_id.to_string(),
            },
        ),
        Err(err) => mob_call_error(id, &err),
    }
}

fn bind_prompt_param(params: Value, prompt: Option<String>) -> Result<Value, String> {
    let mut params = match params {
        Value::Null => serde_json::Map::new(),
        Value::Object(map) => map,
        _ => return Err("mob/run params must be an object".to_string()),
    };
    if let Some(prompt) = prompt
        && !params.contains_key("prompt")
    {
        params.insert("prompt".to_string(), Value::String(prompt));
    }
    Ok(Value::Object(params))
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MobFlowStatusParams {
    pub mob_id: String,
    pub run_id: String,
}

pub async fn handle_flow_status(
    id: Option<RpcId>,
    params: Option<&RawValue>,
    state: &Arc<MobMcpState>,
) -> RpcResponse {
    let params: MobFlowStatusParams = match parse_params(params) {
        Ok(p) => p,
        Err(resp) => return resp.with_id(id),
    };
    let mob_id = match parse_mob_id(id.clone(), &params.mob_id) {
        Ok(m) => m,
        Err(resp) => return resp,
    };
    let run_id = match RunId::from_str(&params.run_id) {
        Ok(run_id) => run_id,
        Err(err) => return invalid_params(id, format!("Invalid run_id: {err}")),
    };
    match state.mob_flow_status(&mob_id, run_id.clone()).await {
        Ok(run) => match meerkat_mob::MobRun::public_flow_status_run_value(run.as_ref()) {
            Ok(run) => {
                let execution_binding = match state
                    .workgraph_execution_binding_for_flow_run(&mob_id, &run_id)
                    .await
                {
                    Ok(binding) => match binding
                        .as_ref()
                        .map(meerkat_mob_mcp::workgraph_execution_binding_view)
                        .transpose()
                    {
                        Ok(binding) => binding,
                        Err(error) => return mob_call_error(id, &error),
                    },
                    Err(error) => return mob_call_error(id, &error),
                };
                RpcResponse::success(
                    id,
                    meerkat_contracts::MobFlowStatusResult {
                        run,
                        execution_binding,
                    },
                )
            }
            Err(err) => mob_call_error(id, &err),
        },
        Err(err) => mob_call_error(id, &err),
    }
}

pub async fn handle_run_result(
    id: Option<RpcId>,
    params: Option<&RawValue>,
    state: &Arc<MobMcpState>,
) -> RpcResponse {
    let params: MobRunResultParams = match parse_params(params) {
        Ok(p) => p,
        Err(resp) => return resp.with_id(id),
    };
    let mob_id = match parse_mob_id(id.clone(), &params.mob_id) {
        Ok(m) => m,
        Err(resp) => return resp,
    };
    let run_id = match RunId::from_str(&params.run_id) {
        Ok(run_id) => run_id,
        Err(err) => return invalid_params(id, format!("Invalid run_id: {err}")),
    };
    match state.mob_flow_status(&mob_id, run_id).await {
        Ok(run) => match meerkat_mob::MobRun::public_run_result_value(run.as_ref()) {
            Ok(run) => {
                let mut run = run;
                // Same projection the CLI attaches, so both run-result
                // surfaces report identical accounting. A collection failure
                // omits the block rather than failing the call: the run
                // result itself is already authoritative.
                //
                // Terminal runs only, matching the CLI (which collects after
                // waiting for terminality). This method is polled: collecting
                // mid-run would pay a member-status call plus a session read
                // per member on every poll, and would report totals for a run
                // that has not finished.
                if let Some(envelope) = run.as_mut()
                    && envelope.status.is_terminal()
                    && let Ok(accounting) = state.mob_run_accounting(&mob_id).await
                {
                    envelope.accounting = Some(accounting);
                }
                RpcResponse::success(id, MobRunResult { run })
            }
            Err(err) => mob_call_error(id, &err),
        },
        Err(err) => mob_call_error(id, &err),
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MobFlowCancelParams {
    pub mob_id: String,
    pub run_id: String,
}

pub async fn handle_flow_cancel(
    id: Option<RpcId>,
    params: Option<&RawValue>,
    state: &Arc<MobMcpState>,
) -> RpcResponse {
    let params: MobFlowCancelParams = match parse_params(params) {
        Ok(p) => p,
        Err(resp) => return resp.with_id(id),
    };
    let mob_id = match parse_mob_id(id.clone(), &params.mob_id) {
        Ok(m) => m,
        Err(resp) => return resp,
    };
    let run_id = match RunId::from_str(&params.run_id) {
        Ok(run_id) => run_id,
        Err(err) => return invalid_params(id, format!("Invalid run_id: {err}")),
    };
    match state.mob_cancel_flow(&mob_id, run_id).await {
        Ok(()) => RpcResponse::success(id, MobFlowCancelResult { canceled: true }),
        Err(err) => mob_call_error(id, &err),
    }
}

// ---------------------------------------------------------------------------
// mob/spawn_helper
// ---------------------------------------------------------------------------

#[derive(Debug, Deserialize)]
pub struct MobSpawnHelperParams {
    pub mob_id: String,
    pub prompt: String,
    pub result_label: String,
    pub max_text_bytes: usize,
    #[serde(default)]
    pub agent_identity: Option<String>,
    #[serde(default)]
    pub role_name: Option<String>,
    #[serde(default)]
    pub model_override: Option<String>,
    #[serde(default)]
    pub auth_binding: Option<WireAuthBindingRef>,
    #[serde(default)]
    pub runtime_mode: Option<MobRuntimeMode>,
    #[serde(default)]
    pub backend: Option<MobBackendKind>,
}

pub async fn handle_spawn_helper(
    id: Option<RpcId>,
    params: Option<&RawValue>,
    state: &Arc<MobMcpState>,
) -> RpcResponse {
    let params: MobSpawnHelperParams = match parse_params(params) {
        Ok(p) => p,
        Err(resp) => return resp.with_id(id),
    };
    let mob_id = match parse_mob_id(id.clone(), &params.mob_id) {
        Ok(m) => m,
        Err(resp) => return resp,
    };
    // #115: the surface must not mint mob-member identity. A missing
    // `agent_identity` fails closed with a typed INVALID_PARAMS rather than
    // fabricating a synthetic `helper-{uuid}` on the runtime identity path —
    // identity allocation is the mob substrate's responsibility.
    let Some(agent_identity_str) = params.agent_identity else {
        return invalid_params(
            id,
            "mob/spawn_helper requires agent_identity; the surface does not allocate member identity",
        );
    };
    let agent_identity = AgentIdentity::from(agent_identity_str);
    let mut options = meerkat_mob::HelperOptions::default();
    if let Some(role) = params.role_name {
        options.role_name = Some(meerkat_mob::ProfileName::from(role));
    }
    // Reconstruct the server-owned `origin` provenance as Configured: clients
    // name {realm, binding, profile} only and must never forge the env-default
    // discriminant that drives is_env_default() credential-resolution authority.
    options.auth_binding = params.auth_binding.map(Into::into);
    options.model_override = params.model_override;
    options.runtime_mode = params.runtime_mode;
    options.backend = params.backend;
    match state
        .mob_spawn_helper(
            &mob_id,
            agent_identity,
            params.prompt,
            options,
            params.result_label,
            params.max_text_bytes,
        )
        .await
    {
        Ok(result) => {
            let identity_str = result.helper.agent_identity.to_string();
            RpcResponse::success(
                id,
                MobHelperResult {
                    output: result.helper.output,
                    tokens_used: result.helper.tokens_used,
                    agent_identity: identity_str.clone(),
                    member_ref: meerkat_contracts::WireMemberRef::encode(
                        mob_id.as_str(),
                        &identity_str,
                    ),
                    bounded_result: result.helper.bounded_result.to_wire(),
                    session_id: result.turn.result().session_id().to_string(),
                    usage: result.turn.result().usage().clone(),
                    turns: result.turn.result().turns(),
                    tool_calls: result.turn.result().tool_calls(),
                    retirement_error: result.retirement_error,
                },
            )
        }
        Err(err) => bounded_member_run_error_response(id, err),
    }
}

/// Surface a bounded helper failure with its typed wire identity preserved.
/// Admission failures ARE mob errors and keep their stable `error_code`;
/// post-admission turn/cleanup failures have no wire-detail vocabulary yet
/// and map to a typed internal cause rather than silently flattening the
/// admission tier too.
fn bounded_member_run_error_response(
    id: Option<RpcId>,
    err: meerkat_mob::BoundedMemberRunError,
) -> RpcResponse {
    match err {
        meerkat_mob::BoundedMemberRunError::Admission(mob_error) => mob_call_error(id, &mob_error),
        other => mob_call_error(id, &MobError::Internal(other.to_string())),
    }
}

// ---------------------------------------------------------------------------
// mob/fork_helper
// ---------------------------------------------------------------------------

#[derive(Debug, Deserialize)]
pub struct MobForkHelperParams {
    pub mob_id: String,
    pub source_member_id: String,
    pub prompt: String,
    pub result_label: String,
    pub max_text_bytes: usize,
    #[serde(default)]
    pub agent_identity: Option<String>,
    #[serde(default)]
    pub role_name: Option<String>,
    #[serde(default)]
    pub model_override: Option<String>,
    #[serde(default)]
    pub auth_binding: Option<WireAuthBindingRef>,
    #[serde(default)]
    pub fork_context: Option<meerkat_mob::ForkContext>,
    #[serde(default)]
    pub runtime_mode: Option<MobRuntimeMode>,
    #[serde(default)]
    pub backend: Option<MobBackendKind>,
}

pub async fn handle_fork_helper(
    id: Option<RpcId>,
    params: Option<&RawValue>,
    state: &Arc<MobMcpState>,
) -> RpcResponse {
    let params: MobForkHelperParams = match parse_params(params) {
        Ok(p) => p,
        Err(resp) => return resp.with_id(id),
    };
    let mob_id = match parse_mob_id(id.clone(), &params.mob_id) {
        Ok(m) => m,
        Err(resp) => return resp,
    };
    let source_identity = AgentIdentity::from(params.source_member_id.as_str());
    // #115: the surface must not mint mob-member identity. A missing
    // `agent_identity` fails closed with a typed INVALID_PARAMS rather than
    // fabricating a synthetic `fork-{uuid}` on the runtime identity path.
    let Some(agent_identity_str) = params.agent_identity else {
        return invalid_params(
            id,
            "mob/fork_helper requires agent_identity; the surface does not allocate member identity",
        );
    };
    let agent_identity = AgentIdentity::from(agent_identity_str);
    let fork_context = params
        .fork_context
        .unwrap_or(meerkat_mob::ForkContext::FullHistory);
    let mut options = meerkat_mob::HelperOptions::default();
    if let Some(role) = params.role_name {
        options.role_name = Some(meerkat_mob::ProfileName::from(role));
    }
    // Reconstruct the server-owned `origin` provenance as Configured: clients
    // name {realm, binding, profile} only and must never forge the env-default
    // discriminant that drives is_env_default() credential-resolution authority.
    options.auth_binding = params.auth_binding.map(Into::into);
    options.model_override = params.model_override;
    options.runtime_mode = params.runtime_mode;
    options.backend = params.backend;
    match state
        .mob_fork_helper(
            &mob_id,
            &source_identity,
            agent_identity,
            params.prompt,
            fork_context,
            options,
            params.result_label,
            params.max_text_bytes,
        )
        .await
    {
        Ok(result) => {
            let identity_str = result.helper.agent_identity.to_string();
            RpcResponse::success(
                id,
                MobHelperResult {
                    output: result.helper.output,
                    tokens_used: result.helper.tokens_used,
                    agent_identity: identity_str.clone(),
                    member_ref: meerkat_contracts::WireMemberRef::encode(
                        mob_id.as_str(),
                        &identity_str,
                    ),
                    bounded_result: result.helper.bounded_result.to_wire(),
                    session_id: result.turn.result().session_id().to_string(),
                    usage: result.turn.result().usage().clone(),
                    turns: result.turn.result().turns(),
                    tool_calls: result.turn.result().tool_calls(),
                    retirement_error: result.retirement_error,
                },
            )
        }
        Err(err) => bounded_member_run_error_response(id, err),
    }
}

// ---------------------------------------------------------------------------
// mob/fork_member
// ---------------------------------------------------------------------------

/// Fork a member's session at a message boundary into a new member. A source
/// whose turn is in flight is refused `SESSION_BUSY` (`data.kind`
/// `fork_source_unavailable`, `cause` `running`) and nothing is seated; a
/// committed fork whose seat failed keeps its session id in the refusal's
/// data.
pub async fn handle_fork_member(
    id: Option<RpcId>,
    params: Option<&RawValue>,
    state: &Arc<MobMcpState>,
) -> RpcResponse {
    let params: meerkat_contracts::MobForkMemberParams = match parse_params(params) {
        Ok(p) => p,
        Err(resp) => return resp.with_id(id),
    };
    let mob_id = match parse_mob_id(id.clone(), &params.mob_id) {
        Ok(m) => m,
        Err(resp) => return resp,
    };
    let source_identity = AgentIdentity::from(params.source_member_id.as_str());
    match state
        .mob_fork_member(
            &mob_id,
            &source_identity,
            AgentIdentity::from(params.agent_identity.as_str()),
            params.profile.map(meerkat_mob::ProfileName::from),
            params.runtime_mode.map(mob_runtime_mode_from_wire),
            params.message_index,
        )
        .await
    {
        Ok(fork) => {
            let identity = fork.agent_identity.to_string();
            RpcResponse::success(
                id,
                meerkat_contracts::MobForkMemberResult {
                    member_ref: meerkat_contracts::WireMemberRef::encode(
                        mob_id.as_str(),
                        &identity,
                    ),
                    agent_identity: identity,
                    session_id: fork.session_id.to_string(),
                    source_session_id: fork.source_session_id.to_string(),
                    message_count: fork.message_count,
                },
            )
        }
        Err(err) => mob_call_error(id, &err),
    }
}

// ---------------------------------------------------------------------------
// mob/force_cancel
// ---------------------------------------------------------------------------

pub async fn handle_force_cancel(
    id: Option<RpcId>,
    params: Option<&RawValue>,
    state: &Arc<MobMcpState>,
) -> RpcResponse {
    let params: MobMemberParams = match parse_params(params) {
        Ok(p) => p,
        Err(resp) => return resp.with_id(id),
    };
    let mob_id = match parse_mob_id(id.clone(), &params.mob_id) {
        Ok(m) => m,
        Err(resp) => return resp,
    };
    match state
        .mob_force_cancel(&mob_id, AgentIdentity::from(params.agent_identity.as_str()))
        .await
    {
        Ok(()) => RpcResponse::success(id, MobForceCancelResult { cancelled: true }),
        Err(err) => mob_call_error(id, &err),
    }
}

// ---------------------------------------------------------------------------
// mob/destroy (Finding C3)
// ---------------------------------------------------------------------------

/// Handle `mob/destroy` — dedicated destroy endpoint that returns the
/// structured `MobDestroyReport` on complete cleanup and a typed incomplete
/// error with the report when cleanup remains retryable.
pub async fn handle_destroy(
    id: Option<RpcId>,
    params: Option<&RawValue>,
    state: &Arc<MobMcpState>,
) -> RpcResponse {
    let params: MobIdParams = match parse_params(params) {
        Ok(p) => p,
        Err(resp) => return resp.with_id(id),
    };
    let mob_id = match parse_mob_id(id.clone(), &params.mob_id) {
        Ok(m) => m,
        Err(resp) => return resp,
    };
    match state.mob_destroy(&mob_id).await {
        Ok(report) => RpcResponse::success(
            id,
            MobDestroyResult {
                mob_id: mob_id.to_string(),
                ok: true,
                destroy_report: meerkat_contracts::WireMobDestroyReport::from(&report),
            },
        ),
        Err(MobMcpDestroyError::Incomplete { report }) => destroy_incomplete_response(id, &report),
        Err(MobMcpDestroyError::Mob(err)) => mob_call_error(id, &err),
    }
}

// ---------------------------------------------------------------------------
// mob/snapshot (Finding C2)
// ---------------------------------------------------------------------------

/// Handle `mob/snapshot` — return a point-in-time aggregate of mob status +
/// member list in a single atomic call. Replaces the "subscribe to events
/// and run your own projection" pattern that meta and other consumers had
/// to fall back to when they just wanted to render current state.
pub async fn handle_snapshot(
    id: Option<RpcId>,
    params: Option<&RawValue>,
    state: &Arc<MobMcpState>,
) -> RpcResponse {
    let params: MobIdParams = match parse_params(params) {
        Ok(p) => p,
        Err(resp) => return resp.with_id(id),
    };
    let mob_id = match parse_mob_id(id.clone(), &params.mob_id) {
        Ok(m) => m,
        Err(resp) => return resp,
    };
    let status = match state.mob_status(&mob_id).await {
        Ok(status) => meerkat_mob_mcp::wire_mob_lifecycle_status(status),
        Err(err) => return mob_call_error(id, &err),
    };
    let members = match state.mob_list_members(&mob_id).await {
        Ok(members) => members,
        Err(err) => return mob_call_error(id, &err),
    };
    let members: Result<Vec<MobMemberListEntryWire>, String> = members
        .iter()
        .map(|entry| member_list_entry_wire(&mob_id, entry))
        .collect();
    match members {
        Ok(members) => RpcResponse::success(
            id,
            MobSnapshotResult {
                mob_id: mob_id.to_string(),
                status,
                members,
            },
        ),
        Err(projection_error) => RpcResponse::error(id, error::INTERNAL_ERROR, projection_error),
    }
}

// ---------------------------------------------------------------------------
// mob/rotate_supervisor (Finding C10)
// ---------------------------------------------------------------------------

/// Handle `mob/rotate_supervisor` — rotate the supervisor bridge for all
/// members of a mob, surfacing the structured rotation report so operators
/// can inspect per-member outcomes instead of getting a bare ok:true.
pub async fn handle_rotate_supervisor(
    id: Option<RpcId>,
    params: Option<&RawValue>,
    state: &Arc<MobMcpState>,
) -> RpcResponse {
    let params: MobIdParams = match parse_params(params) {
        Ok(p) => p,
        Err(resp) => return resp.with_id(id),
    };
    let mob_id = match parse_mob_id(id.clone(), &params.mob_id) {
        Ok(m) => m,
        Err(resp) => return resp,
    };
    match state.mob_rotate_supervisor(&mob_id).await {
        Ok(report) => RpcResponse::success(
            id,
            MobRotateSupervisorResult {
                mob_id: mob_id.to_string(),
                ok: true,
                report: SupervisorRotationReportWire {
                    previous_epoch: report.previous_epoch,
                    current_epoch: report.current_epoch,
                    public_peer_id: report.public_peer_id,
                },
            },
        ),
        Err(err) => mob_rotate_supervisor_error(id, &err),
    }
}

// ---------------------------------------------------------------------------
// mob/restore_retry
// ---------------------------------------------------------------------------

/// Re-attempt the restore of a quarantined persisted mob, for example after
/// its store was repaired. A re-attempt that fails answers the
/// `mob_quarantined` refusal; a mob that is not quarantined answers
/// `not_quarantined`.
pub async fn handle_restore_retry(
    id: Option<RpcId>,
    params: Option<&RawValue>,
    state: &Arc<MobMcpState>,
) -> RpcResponse {
    let params: MobIdParams = match parse_params(params) {
        Ok(p) => p,
        Err(resp) => return resp.with_id(id),
    };
    let mob_id = match parse_mob_id(id.clone(), &params.mob_id) {
        Ok(m) => m,
        Err(resp) => return resp,
    };
    match state.mob_restore_retry(&mob_id).await {
        Ok(outcome) => RpcResponse::success(
            id,
            meerkat_contracts::MobRestoreRetryResult {
                mob_id: mob_id.to_string(),
                outcome: meerkat_mob_mcp::wire_mob_restore_retry_outcome(outcome),
            },
        ),
        Err(err) => mob_call_error(id, &err),
    }
}

// ---------------------------------------------------------------------------
// mob/standing
// ---------------------------------------------------------------------------

/// Where a mob stands: `busy`, `finished`, `closed`, `stopped` or `unknown`
/// for a served mob, from one observation by its actor, or the word for why
/// it is not served. The read loads nothing and changes nothing; it never
/// answers idle. Like `mob/list` it needs the console owner. An actor that
/// does not answer within the surface's bound reads `unknown` with the
/// cause `observation_timed_out`.
pub async fn handle_standing(
    id: Option<RpcId>,
    params: Option<&RawValue>,
    state: &Arc<MobMcpState>,
) -> RpcResponse {
    let params: MobIdParams = match parse_params(params) {
        Ok(p) => p,
        Err(resp) => return resp.with_id(id),
    };
    let mob_id = match parse_mob_id(id.clone(), &params.mob_id) {
        Ok(m) => m,
        Err(resp) => return resp,
    };
    match state.mob_standing(&mob_id).await {
        Ok(standing) => RpcResponse::success(id, standing),
        Err(err) => mob_call_error(id, &err),
    }
}

// ---------------------------------------------------------------------------
// mob/claim_callback_route
// ---------------------------------------------------------------------------

/// `data` of a `mob/claim_callback_route` refused (`-32002`).
#[derive(Debug, serde::Serialize)]
struct MobCallbackRouteClaimRefusedData {
    mob_id: String,
    /// Why the claim was refused: `claim_token_mismatch` (the token is not
    /// the mob's), `not_claimable` (the mob has no claim token) or
    /// `held_by_open_connection` (another open connection holds the route).
    reason: &'static str,
}

/// A refused claim as `-32002` with its typed reason.
fn claim_callback_route_refused(
    id: Option<RpcId>,
    mob_id: &MobId,
    reason: &'static str,
    refusal: impl std::fmt::Display,
) -> RpcResponse {
    let message = format!("mob '{mob_id}': {refusal}");
    match serde_json::to_value(MobCallbackRouteClaimRefusedData {
        mob_id: mob_id.to_string(),
        reason,
    }) {
        Ok(data) => RpcResponse::error_with_data(id, error::SESSION_BUSY, message, data),
        Err(_) => RpcResponse::error(id, error::SESSION_BUSY, message),
    }
}

/// Handle `mob/claim_callback_route`: bind the mob's member callback route
/// to the calling connection's `route`, so the mob's live and future
/// members call the callback tools that connection registered, when the
/// connection presents the mob's claim token.
///
/// Needs the console owner and the mob state's admission; the host's create
/// hook is not asked, since a claim creates nothing. The token is checked
/// first: one that is not the mob's is refused (`claim_token_mismatch`),
/// and so is any token for a mob created without one (`not_claimable`). A
/// mob whose route no open connection holds (one restored after a restart,
/// or one whose connection closed) is then claimed; while another open
/// connection holds it, the claim is refused (`held_by_open_connection`).
/// Each refusal is `-32002` with its reason in `data.reason`.
pub(crate) async fn handle_claim_callback_route(
    id: Option<RpcId>,
    params: Option<&RawValue>,
    state: &Arc<MobMcpState>,
    runtime: &Arc<SessionRuntime>,
    route: Option<crate::callback_dispatcher::CallbackRoute>,
) -> RpcResponse {
    let params: MobClaimCallbackRouteParams = match parse_params(params) {
        Ok(p) => p,
        Err(resp) => return resp.with_id(id),
    };
    let mob_id = match parse_mob_id(id.clone(), &params.mob_id) {
        Ok(m) => m,
        Err(resp) => return resp,
    };
    let claim_token = match meerkat_mob::MobClaimToken::parse(&params.claim_token) {
        Ok(token) => token,
        Err(error) => return invalid_params(id, error.to_string()),
    };
    let Some(route) = route else {
        return RpcResponse::error(
            id,
            error::INVALID_REQUEST,
            "this connection has no callback route to claim",
        );
    };
    let claimed = state
        .mob_claim_member_external_tools(&mob_id, &claim_token, || {
            runtime
                .mob_callback_route_slot(&mob_id)
                .map(|slot| slot.claim(&route))
        })
        .await;
    match claimed {
        Ok(Ok(Some(Ok(())))) => RpcResponse::success(
            id,
            MobClaimCallbackRouteResult {
                mob_id: mob_id.to_string(),
            },
        ),
        Ok(Ok(Some(Err(
            refused
            @ crate::callback_dispatcher::MobCallbackRouteClaimRefused::HeldByOpenConnection,
        )))) => claim_callback_route_refused(id, &mob_id, "held_by_open_connection", refused),
        Ok(Ok(None)) => RpcResponse::error(
            id,
            error::INVALID_REQUEST,
            format!("mob '{mob_id}' has no callback route a connection can claim"),
        ),
        Ok(Err(refused @ meerkat_mob_mcp::CallbackRouteClaimTokenRefused::Mismatch)) => {
            claim_callback_route_refused(id, &mob_id, "claim_token_mismatch", refused)
        }
        Ok(Err(refused @ meerkat_mob_mcp::CallbackRouteClaimTokenRefused::NotClaimable)) => {
            claim_callback_route_refused(id, &mob_id, "not_claimable", refused)
        }
        Err(err) => mob_call_error(id, &err),
    }
}

// ---------------------------------------------------------------------------
// mob/submit_work, mob/cancel_work, mob/cancel_all_work (Finding C4)
// ---------------------------------------------------------------------------
//
// Exposes the work lane (previously Rust-only) through JSON-RPC so meta
// and other non-Rust consumers can submit / cancel work.

pub use meerkat_contracts::{
    MobCancelAllWorkParams, MobCancelWorkParams, MobSubmitWorkParams, MobSubmitWorkResult,
    WireMemberRef, WireWorkOrigin,
};

/// Resolve the `(mob_id, agent_identity)` pair carried by a `WireMemberRef`
/// against the live mob roster, returning the current `AgentRuntimeId` and
/// fence token. Replaces binding-era `{generation, fence_token}` arguments
/// from app callers — clients pass the opaque token, the server looks up the
/// current incarnation.
#[derive(Debug)]
enum ResolveMemberRefError {
    Invalid(String),
    Mob(MobError),
}

#[derive(Debug, Clone, Copy)]
enum MemberRefOperation {
    SendCommand,
    Cancel,
}

fn resolve_member_ref_error(id: Option<RpcId>, error: ResolveMemberRefError) -> RpcResponse {
    match error {
        ResolveMemberRefError::Invalid(message) => invalid_params(id, message),
        ResolveMemberRefError::Mob(error) => mob_call_error(id, &error),
    }
}

async fn resolve_member_ref(
    member_ref: &WireMemberRef,
    state: &Arc<MobMcpState>,
    operation: MemberRefOperation,
) -> Result<
    (
        MobId,
        AgentIdentity,
        meerkat_mob::AgentRuntimeId,
        meerkat_mob::FenceToken,
    ),
    ResolveMemberRefError,
> {
    let (mob_id_str, identity_str) = member_ref
        .decode()
        .map_err(|err| ResolveMemberRefError::Invalid(format!("invalid member_ref: {err}")))?;
    let mob_id = MobId::from(mob_id_str);
    let identity = AgentIdentity::from(identity_str);
    let binding = match operation {
        MemberRefOperation::SendCommand => {
            state
                .mob_member_binding_for_send_command(&mob_id, &identity)
                .await
        }
        MemberRefOperation::Cancel => {
            state
                .mob_member_binding_for_cancel(&mob_id, &identity)
                .await
        }
    };
    let (agent_runtime_id, fence_token) = binding.map_err(ResolveMemberRefError::Mob)?;
    Ok((mob_id, identity, agent_runtime_id, fence_token))
}

pub async fn handle_submit_work(
    id: Option<RpcId>,
    params: Option<&RawValue>,
    state: &Arc<MobMcpState>,
) -> RpcResponse {
    let params: MobSubmitWorkParams = match parse_params(params) {
        Ok(p) => p,
        Err(resp) => return resp.with_id(id),
    };
    let (mob_id, _identity, runtime_id, fence_token) = match resolve_member_ref(
        &params.member_ref,
        state,
        MemberRefOperation::SendCommand,
    )
    .await
    {
        Ok(resolved) => resolved,
        Err(err) => return resolve_member_ref_error(id, err),
    };
    let work_ref = match params.work_ref {
        Some(ref s) if !s.is_empty() => match meerkat_mob::WorkRef::from_str(s) {
            Ok(wr) => wr,
            Err(err) => {
                return invalid_params(id, format!("work_ref must be a valid UUID: {err}"));
            }
        },
        _ => meerkat_mob::WorkRef::new(),
    };
    let origin = match params.origin {
        WireWorkOrigin::External => meerkat_mob::WorkOrigin::External,
        WireWorkOrigin::Internal => meerkat_mob::WorkOrigin::Internal,
    };
    let content = match ContentInput::try_from(params.content) {
        Ok(c) => c,
        Err(err) => return invalid_params(id, format!("invalid content: {err}")),
    };
    let injected_context = match params
        .injected_context
        .unwrap_or_default()
        .into_iter()
        .map(ContentInput::try_from)
        .collect::<Result<Vec<_>, _>>()
    {
        Ok(entries) => entries,
        Err(err) => return invalid_params(id, format!("invalid injected_context: {err}")),
    };
    let objective_id = match params.objective_id {
        Some(raw) => match uuid::Uuid::parse_str(&raw) {
            Ok(id) => Some(meerkat_core::interaction::ObjectiveId(id)),
            Err(err) => {
                return invalid_params(id, format!("objective_id must be a valid UUID: {err}"));
            }
        },
        None => None,
    };
    let mut spec =
        meerkat_mob::WorkSpec::new(content, origin).with_injected_context(injected_context);
    if let Some(context) = params.transient_turn_context {
        spec = spec.with_transient_turn_context(context);
    }
    if let Some(objective_id) = objective_id {
        spec = spec.with_objective_id(objective_id);
    }
    match state
        .mob_submit_work(&mob_id, runtime_id.clone(), fence_token, work_ref, spec)
        .await
    {
        Ok(receipt) => {
            let identity_str = receipt.runtime_id().identity.to_string();
            let body = MobSubmitWorkResult {
                mob_id: mob_id.to_string(),
                work_ref: receipt.work_ref.to_string(),
                member_ref: WireMemberRef::encode(mob_id.as_str(), &identity_str),
                objective_id: objective_id.map(|id| id.to_string()),
            };
            RpcResponse::success(id, body)
        }
        Err(err) => mob_call_error(id, &err),
    }
}

pub async fn handle_conclude_objective(
    id: Option<RpcId>,
    params: Option<&RawValue>,
    state: &Arc<MobMcpState>,
) -> RpcResponse {
    let params: MobConcludeObjectiveParams = match parse_params(params) {
        Ok(p) => p,
        Err(resp) => return resp.with_id(id),
    };
    if params.outcome.trim().is_empty() {
        return invalid_params(id, "outcome must not be empty");
    }
    let (mob_id, identity, _, _) = match resolve_member_ref(
        &params.member_ref,
        state,
        MemberRefOperation::SendCommand,
    )
    .await
    {
        Ok(resolved) => resolved,
        Err(err) => return resolve_member_ref_error(id, err),
    };
    let objective_id = match uuid::Uuid::parse_str(&params.objective_id) {
        Ok(id) => meerkat_core::interaction::ObjectiveId(id),
        Err(err) => return invalid_params(id, format!("objective_id must be a valid UUID: {err}")),
    };
    match state
        .mob_conclude_objective(&mob_id, &identity, objective_id, params.outcome)
        .await
    {
        Ok(()) => RpcResponse::success(
            id,
            MobConcludeObjectiveResult {
                member_ref: params.member_ref,
                objective_id: objective_id.to_string(),
                concluded: true,
            },
        ),
        Err(err) => mob_call_error(id, &err),
    }
}

pub async fn handle_cancel_work(
    id: Option<RpcId>,
    params: Option<&RawValue>,
    state: &Arc<MobMcpState>,
) -> RpcResponse {
    let params: MobCancelWorkParams = match parse_params(params) {
        Ok(p) => p,
        Err(resp) => return resp.with_id(id),
    };
    let mob_id = match parse_mob_id(id.clone(), &params.mob_id) {
        Ok(m) => m,
        Err(resp) => return resp,
    };
    let work_ref = match meerkat_mob::WorkRef::from_str(&params.work_ref) {
        Ok(wr) => wr,
        Err(err) => {
            return invalid_params(id, format!("work_ref must be a valid UUID: {err}"));
        }
    };
    match state.mob_cancel_work(&mob_id, work_ref).await {
        Ok(()) => RpcResponse::success(
            id,
            MobCancelWorkResult {
                mob_id: mob_id.to_string(),
                ok: true,
            },
        ),
        Err(err) => mob_call_error(id, &err),
    }
}

pub async fn handle_cancel_all_work(
    id: Option<RpcId>,
    params: Option<&RawValue>,
    state: &Arc<MobMcpState>,
) -> RpcResponse {
    let params: MobCancelAllWorkParams = match parse_params(params) {
        Ok(p) => p,
        Err(resp) => return resp.with_id(id),
    };
    let (mob_id, _identity, runtime_id, fence_token) =
        match resolve_member_ref(&params.member_ref, state, MemberRefOperation::Cancel).await {
            Ok(resolved) => resolved,
            Err(err) => return resolve_member_ref_error(id, err),
        };
    match state
        .mob_cancel_all_work(&mob_id, runtime_id, fence_token)
        .await
    {
        Ok(()) => RpcResponse::success(
            id,
            MobCancelAllWorkResult {
                mob_id: mob_id.to_string(),
                ok: true,
            },
        ),
        Err(err) => mob_call_error(id, &err),
    }
}

// ---------------------------------------------------------------------------
// mob/member_status
// ---------------------------------------------------------------------------

pub async fn handle_member_status(
    id: Option<RpcId>,
    params: Option<&RawValue>,
    state: &Arc<MobMcpState>,
    runtime: &Arc<SessionRuntime>,
) -> RpcResponse {
    let params: MobMemberParams = match parse_params(params) {
        Ok(p) => p,
        Err(resp) => return resp.with_id(id),
    };
    let mob_id = match parse_mob_id(id.clone(), &params.mob_id) {
        Ok(m) => m,
        Err(resp) => return resp,
    };
    let agent_identity = AgentIdentity::from(params.agent_identity.as_str());
    match state.mob_member_status(&mob_id, &agent_identity).await {
        Ok(snapshot) => {
            let member_ref =
                meerkat_contracts::WireMemberRef::encode(mob_id.as_str(), agent_identity.as_str());
            match snapshot.to_member_status_result(member_ref) {
                Ok(mut result) => {
                    // A member's jobs sit under two realm tags. Its background
                    // shell jobs are recorded under its mob's realm tag (the
                    // tag its sessions are built under), which the host
                    // derives from the mob id. Its detached callback jobs are
                    // recorded under the host's own realm tag, where the host
                    // has one. The member's jobs are those of its session
                    // under either tag.
                    let mut realm_tags: Vec<String> = Vec::new();
                    if let Ok(mob_realm) = meerkat_core::mob_realm_id(mob_id.as_str()) {
                        realm_tags.push(mob_realm.as_str().to_string());
                    }
                    if let Some(host_realm) = runtime.realm_id()
                        && !realm_tags.iter().any(|tag| tag == host_realm.as_str())
                    {
                        realm_tags.push(host_realm.as_str().to_string());
                    }
                    if let Some(raw_session_id) = result.current_session_id.as_deref()
                        && !realm_tags.is_empty()
                    {
                        let session_id = match meerkat_core::SessionId::parse(raw_session_id) {
                            Ok(session_id) => session_id,
                            Err(error) => {
                                return RpcResponse::error(
                                    id,
                                    error::INTERNAL_ERROR,
                                    format!(
                                        "member status exposed an invalid current session id: {error}"
                                    ),
                                );
                            }
                        };
                        let mut jobs = Vec::new();
                        for realm_tag in &realm_tags {
                            match runtime
                                .detached_job_service()
                                .list_descriptions_for_origin(realm_tag, &session_id, 10_000)
                                .await
                            {
                                Ok(listed) => jobs.extend(listed),
                                Err(error) => {
                                    return RpcResponse::error(
                                        id,
                                        error::INTERNAL_ERROR,
                                        format!(
                                            "failed to project detached jobs for member status: {error}"
                                        ),
                                    );
                                }
                            }
                        }
                        let active = jobs
                            .iter()
                            .filter(|job| {
                                matches!(
                                    job.phase,
                                    meerkat::JobPhase::Queued
                                        | meerkat::JobPhase::Running
                                        | meerkat::JobPhase::WaitingExternal
                                        | meerkat::JobPhase::LossObserved
                                        | meerkat::JobPhase::RetryScheduled
                                )
                            })
                            .count();
                        let needs_attention = jobs
                            .iter()
                            .filter(|job| job.phase == meerkat::JobPhase::NeedsAttention)
                            .count();
                        if result.activity.is_none() {
                            let await_activity =
                                match runtime.detached_job_await_activity(&session_id).await {
                                    Ok(activity) => activity,
                                    Err(error) => {
                                        return RpcResponse::from_error(id, error);
                                    }
                                };
                            if let Some(activity) = await_activity {
                                result.activity =
                                    Some(meerkat_contracts::JobExecutionActivity {
                                        kind: meerkat_contracts::JobExecutionActivityKind::AwaitingDetached,
                                        since_ms: activity.since_ms,
                                        job_ids: activity
                                            .job_ids
                                            .into_iter()
                                            .map(|job_id| job_id.to_string())
                                            .collect(),
                                    });
                            }
                        }
                        result.detached_jobs =
                            Some(meerkat_contracts::DetachedJobsActivitySummary {
                                active: u64::try_from(active).unwrap_or(u64::MAX),
                                needs_attention: u64::try_from(needs_attention).unwrap_or(u64::MAX),
                                // Do not synthesize activity-start authority
                                // from leases or progress. The generated
                                // runtime wait composition owns this fact.
                                oldest_active_ms: None,
                            });
                    }
                    RpcResponse::success(id, result)
                }
                Err(projection_error) => RpcResponse::error(
                    id,
                    error::INTERNAL_ERROR,
                    format!("failed to project mob member status: {projection_error}"),
                ),
            }
        }
        Err(err) => mob_call_error(id, &err),
    }
}

// ---------------------------------------------------------------------------
// mob/member_inbox
// ---------------------------------------------------------------------------

/// `mob/member_inbox`: what a member was sent, read with no caller member.
/// The mob's member tool audience is asked as for any call made by no
/// member; this handler decides nothing about sight. A member the audience
/// hides and a member the mob does not hold take the same error arm with
/// the same error.
pub async fn handle_member_inbox(
    id: Option<RpcId>,
    params: Option<&RawValue>,
    state: &Arc<MobMcpState>,
) -> RpcResponse {
    let params: meerkat_contracts::MobMemberInboxParams = match parse_params(params) {
        Ok(p) => p,
        Err(resp) => return resp.with_id(id),
    };
    let mob_id = match parse_mob_id(id.clone(), &params.mob_id) {
        Ok(m) => m,
        Err(resp) => return resp,
    };
    let agent_identity = AgentIdentity::from(params.agent_identity.as_str());
    let ended_tail = params.ended_tail.map_or(
        meerkat_mob_mcp::member_inbox_wire::MEMBER_INBOX_DEFAULT_ENDED_TAIL,
        |tail| usize::try_from(tail).unwrap_or(usize::MAX),
    );
    match state
        .mob_member_inbox(&mob_id, &agent_identity, ended_tail)
        .await
    {
        Ok(read) => match meerkat_mob_mcp::member_inbox_wire::member_inbox_result(&mob_id, &read) {
            Ok(result) => RpcResponse::success(id, result),
            Err(projection_error) => RpcResponse::error(
                id,
                error::INTERNAL_ERROR,
                format!("failed to project mob member inbox: {projection_error}"),
            ),
        },
        Err(err) => mob_call_error(id, &err),
    }
}

// ---------------------------------------------------------------------------
// mob/wait_kickoff
// ---------------------------------------------------------------------------

#[derive(Debug, Deserialize)]
pub struct MobWaitKickoffParams {
    pub mob_id: String,
    #[serde(default)]
    pub member_ids: Option<Vec<String>>,
    #[serde(default)]
    pub timeout_ms: Option<u64>,
}

pub async fn handle_wait_kickoff(
    id: Option<RpcId>,
    params: Option<&RawValue>,
    state: &Arc<MobMcpState>,
) -> RpcResponse {
    let params: MobWaitKickoffParams = match parse_params(params) {
        Ok(p) => p,
        Err(resp) => return resp.with_id(id),
    };
    let mob_id = match parse_mob_id(id.clone(), &params.mob_id) {
        Ok(m) => m,
        Err(resp) => return resp,
    };

    let member_ids = params.member_ids.map(|ids| {
        ids.into_iter()
            .map(|member_id| AgentIdentity::from(member_id.as_str()))
            .collect::<Vec<_>>()
    });

    match state
        .mob_wait_kickoff(&mob_id, member_ids, params.timeout_ms)
        .await
    {
        Ok(members) => wait_members_response(id, &members),
        Err(err) => mob_call_error(id, &err),
    }
}

/// Serialize a typed kickoff/ready snapshot list into the contracts
/// `MobWaitMembersResult` wire payload, failing closed on serialization.
fn wait_members_response<T: serde::Serialize>(id: Option<RpcId>, members: &[T]) -> RpcResponse {
    let members: Result<Vec<Value>, serde_json::Error> =
        members.iter().map(serde_json::to_value).collect();
    match members {
        Ok(members) => RpcResponse::success(id, MobWaitMembersResult { members }),
        Err(err) => RpcResponse::error(
            id,
            error::INTERNAL_ERROR,
            format!("failed to serialize mob wait members result: {err}"),
        ),
    }
}

#[derive(Debug, Deserialize)]
pub struct MobWaitReadyParams {
    pub mob_id: String,
    #[serde(default)]
    pub member_ids: Option<Vec<String>>,
    #[serde(default)]
    pub timeout_ms: Option<u64>,
}

pub async fn handle_wait_ready(
    id: Option<RpcId>,
    params: Option<&RawValue>,
    state: &Arc<MobMcpState>,
) -> RpcResponse {
    let params: MobWaitReadyParams = match parse_params(params) {
        Ok(p) => p,
        Err(resp) => return resp.with_id(id),
    };
    let mob_id = match parse_mob_id(id.clone(), &params.mob_id) {
        Ok(m) => m,
        Err(resp) => return resp,
    };

    let member_ids = params.member_ids.map(|ids| {
        ids.into_iter()
            .map(|member_id| AgentIdentity::from(member_id.as_str()))
            .collect::<Vec<_>>()
    });

    match state
        .mob_wait_ready(&mob_id, member_ids, params.timeout_ms)
        .await
    {
        Ok(members) => wait_members_response(id, &members),
        Err(err) => mob_call_error(id, &err),
    }
}

// ---------------------------------------------------------------------------
// mob/profile/* — realm profile CRUD
// ---------------------------------------------------------------------------

#[derive(Debug, Deserialize)]
struct ProfileCreateParams {
    name: String,
    profile: meerkat_mob::Profile,
}

#[derive(Debug, Deserialize)]
struct ProfileNameParams {
    name: String,
}

#[derive(Debug, Deserialize)]
struct ProfileUpdateParams {
    name: String,
    profile: meerkat_mob::Profile,
    expected_revision: u64,
}

#[derive(Debug, Deserialize)]
struct ProfileDeleteParams {
    name: String,
    expected_revision: u64,
}

pub async fn handle_profile_create(
    id: Option<RpcId>,
    params: Option<&RawValue>,
    state: &Arc<MobMcpState>,
) -> RpcResponse {
    let params: ProfileCreateParams = match parse_params(params) {
        Ok(p) => p,
        Err(resp) => return resp.with_id(id),
    };
    match state
        .realm_profile_create(&params.name, &params.profile)
        .await
    {
        Ok(stored) => RpcResponse::success(id, meerkat_mob::stored_realm_profile_to_wire(&stored)),
        Err(err) => mob_call_error(id, &err),
    }
}

pub async fn handle_profile_get(
    id: Option<RpcId>,
    params: Option<&RawValue>,
    state: &Arc<MobMcpState>,
) -> RpcResponse {
    let params: ProfileNameParams = match parse_params(params) {
        Ok(p) => p,
        Err(resp) => return resp.with_id(id),
    };
    match state.realm_profile_get(&params.name).await {
        Ok(Some(stored)) => {
            RpcResponse::success(id, meerkat_mob::stored_realm_profile_to_wire(&stored))
        }
        Ok(None) => RpcResponse::success(
            id,
            meerkat_contracts::MobProfileLookupResult {
                not_found: true,
                name: params.name,
                profile: None,
                revision: None,
                created_at: None,
                updated_at: None,
            },
        ),
        Err(err) => mob_call_error(id, &err),
    }
}

pub async fn handle_profile_list(id: Option<RpcId>, state: &Arc<MobMcpState>) -> RpcResponse {
    match state.realm_profile_list().await {
        Ok(profiles) => {
            let profiles = profiles
                .iter()
                .map(meerkat_mob::stored_realm_profile_to_wire)
                .collect();
            RpcResponse::success(id, meerkat_contracts::MobProfileListResult { profiles })
        }
        Err(err) => mob_call_error(id, &err),
    }
}

pub async fn handle_profile_update(
    id: Option<RpcId>,
    params: Option<&RawValue>,
    state: &Arc<MobMcpState>,
) -> RpcResponse {
    let params: ProfileUpdateParams = match parse_params(params) {
        Ok(p) => p,
        Err(resp) => return resp.with_id(id),
    };
    match state
        .realm_profile_update(&params.name, &params.profile, params.expected_revision)
        .await
    {
        Ok(stored) => RpcResponse::success(id, meerkat_mob::stored_realm_profile_to_wire(&stored)),
        Err(err) => mob_call_error(id, &err),
    }
}

pub async fn handle_profile_delete(
    id: Option<RpcId>,
    params: Option<&RawValue>,
    state: &Arc<MobMcpState>,
) -> RpcResponse {
    let params: ProfileDeleteParams = match parse_params(params) {
        Ok(p) => p,
        Err(resp) => return resp.with_id(id),
    };
    match state
        .realm_profile_delete(&params.name, params.expected_revision)
        .await
    {
        Ok(deleted) => RpcResponse::success(
            id,
            MobProfileDeleteResult {
                name: deleted.name,
                deleted_revision: deleted.revision,
            },
        ),
        Err(err) => mob_call_error(id, &err),
    }
}

// ---------------------------------------------------------------------------
// mob/turn_start — identity-native turn routing
// ---------------------------------------------------------------------------

/// Lower a wire turn-metadata override into the canonical domain tri-state.
///
/// `Set(v)` lowers to `TurnMetadataOverride::Set(v.into())` and `Clear` to
/// `TurnMetadataOverride::Clear`; the absent case stays `None` (Inherit). This
/// is the only conversion needed because the canonical contract
/// `meerkat_contracts::MobTurnStartParams` already enforces the
/// Inherit/Set/Clear shape at the serde boundary (folding the legacy split
/// `clear_*` form and rejecting `set + clear`), so the handler no longer
/// maintains a divergent shadow twin.
fn lower_turn_metadata_override<W, D>(
    wire: Option<meerkat_contracts::wire::runtime::WireTurnMetadataOverride<W>>,
) -> Option<TurnMetadataOverride<D>>
where
    D: From<W>,
{
    wire.map(|wire| match wire {
        meerkat_contracts::wire::runtime::WireTurnMetadataOverride::Set(value) => {
            TurnMetadataOverride::Set(value.into())
        }
        meerkat_contracts::wire::runtime::WireTurnMetadataOverride::Clear => {
            TurnMetadataOverride::Clear
        }
    })
}

/// Handle `mob/turn_start` — resolve identity to session and delegate to turn/start.
pub async fn handle_mob_turn_start(
    id: Option<RpcId>,
    params: Option<&RawValue>,
    state: &Arc<MobMcpState>,
    runtime: Arc<SessionRuntime>,
    notification_sink: &crate::router::NotificationSink,
    runtime_adapter: &Arc<meerkat_runtime::MeerkatMachine>,
    request_context: Option<RequestContext>,
) -> RpcResponse {
    let mob_params: meerkat_contracts::MobTurnStartParams = match parse_params(params) {
        Ok(p) => p,
        Err(resp) => return resp.with_id(id),
    };
    // A member's build settings are fixed when it is spawned: a turn cannot
    // change them, so they are refused with the parse, before the mob is
    // resolved.
    if let Some(setting) = super::turn::first_build_setting_on_turn(
        mob_params.max_tokens.is_some(),
        mob_params.output_schema.is_some(),
        mob_params.structured_output_retries.is_some(),
    ) {
        return invalid_params(
            id,
            super::turn::build_setting_on_turn_message(
                setting,
                "a mob member's build settings are fixed when it is spawned",
            ),
        );
    }
    let mob_id = match parse_mob_id(id.clone(), &mob_params.mob_id) {
        Ok(m) => m,
        Err(resp) => return resp,
    };
    let identity = AgentIdentity::from(mob_params.agent_identity.as_str());

    // Resolve identity → bridge session ID only after the composite turn
    // verb has passed the actor-linearized SendCommand gate.
    let (runtime_mode, session_id) = match state.mob_turn_start_target(&mob_id, &identity).await {
        Ok(target) => target,
        Err(err) => return mob_call_error(id, &err),
    };
    if matches!(runtime_mode, Some(MobRuntimeMode::AutonomousHost)) {
        return invalid_params(
            id,
            format!(
                "mob/turn_start is only valid for turn_driven members; \
                 autonomous member '{identity}' is driven by mob kickoff and mob/member_send"
            ),
        );
    }
    let session_id = match session_id {
        Some(sid) => sid,
        None => {
            return invalid_params(
                id,
                format!("member '{identity}' has no active bridge session in mob '{mob_id}'"),
            );
        }
    };

    // Construct the typed `turn/start` params directly with the resolved
    // session_id and delegate to the shared typed entrypoint. The canonical
    // contract `MobTurnStartParams` already carries the Inherit/Set/Clear
    // tri-state; we lower each override into the domain `TurnMetadataOverride`
    // so any conversion stays typed rather than round-tripping through JSON.
    let prompt = match ContentInput::try_from(mob_params.prompt) {
        Ok(prompt) => prompt,
        Err(err) => return invalid_params(id, format!("invalid prompt: {err}")),
    };
    let injected_context = match mob_params
        .injected_context
        .map(|entries| {
            entries
                .into_iter()
                .map(ContentInput::try_from)
                .collect::<Result<Vec<_>, _>>()
        })
        .transpose()
    {
        Ok(entries) => entries,
        Err(err) => return invalid_params(id, format!("invalid injected_context: {err}")),
    };
    let turn_params = super::turn::StartTurnParams {
        session_id: session_id.to_string(),
        prompt,
        skill_refs: mob_params.skill_refs,
        // The canonical contract retired the legacy string `skill_references`
        // field; older clients that still send it are rejected at the contract
        // serde boundary (`deny_unknown_fields`). Nothing to thread here.
        skill_references: None,
        turn_tool_overlay: mob_params.turn_tool_overlay,
        additional_instructions: mob_params.additional_instructions,
        keep_alive: mob_params.keep_alive,
        model: mob_params.model,
        provider: mob_params.provider,
        self_hosted_server_id: mob_params.self_hosted_server_id,
        max_tokens: mob_params.max_tokens,
        system_prompt: mob_params.system_prompt,
        output_schema: mob_params.output_schema,
        structured_output_retries: mob_params.structured_output_retries,
        provider_params: lower_turn_metadata_override(mob_params.provider_params),
        reasoning_effort: lower_turn_metadata_override(mob_params.reasoning_effort),
        auth_binding: lower_turn_metadata_override(mob_params.auth_binding),
        injected_context,
        transient_turn_context: mob_params.transient_turn_context,
        session_events: mob_params.session_events,
    };

    // A member's turn answers the run result only: what its build left out
    // is on the member's event stream and in no answer of the mob surface.
    super::turn::start_turn_with_params_answering(
        id,
        turn_params,
        runtime,
        notification_sink,
        runtime_adapter,
        request_context,
        super::turn::TurnAnswerShape::MobMember,
    )
    .await
}

// ---------------------------------------------------------------------------
// Declarative roster API: mob/ensure_member, mob/reconcile,
// mob/list_members_matching.
// ---------------------------------------------------------------------------

fn spawn_spec_from_wire(
    spec_wire: &meerkat_contracts::MobMemberSpecWire,
) -> Result<SpawnMemberSpec, String> {
    spec_wire
        .validate_public_surface_metadata()
        .map_err(|err| err.to_string())?;
    let mut spec = SpawnMemberSpec::new(
        spec_wire.profile.as_str(),
        spec_wire.agent_identity.as_str(),
    );
    spec.initial_message = match spec_wire.initial_message.clone() {
        Some(wire) => Some(
            ContentInput::try_from(wire)
                .map_err(|err| format!("invalid initial_message: {err}"))?,
        ),
        None => None,
    };
    spec.runtime_mode = spec_wire.runtime_mode.map(mob_runtime_mode_from_wire);
    spec.backend = spec_wire.backend.map(mob_backend_kind_from_wire);
    spec.context = spec_wire.context.clone();
    spec.labels = spec_wire.labels.clone();
    spec.additional_instructions = spec_wire.additional_instructions.clone();
    spec.placement = spec_wire
        .placement
        .clone()
        .map(|host| meerkat_mob::machines::mob_machine::HostId::from(host.0));
    if let Some(binding) = spec_wire.binding.clone() {
        spec.binding = Some(runtime_binding_from_wire(binding)?);
    }
    if let Some(auto_wire_parent) = spec_wire.auto_wire_parent {
        spec.auto_wire_parent = auto_wire_parent;
    }
    Ok(spec)
}

fn spawn_receipt_wire(
    mob_id: &MobId,
    result: &meerkat_mob::SpawnResult,
) -> meerkat_contracts::MobSpawnReceiptWire {
    let identity_str = result.agent_identity.to_string();
    meerkat_contracts::MobSpawnReceiptWire {
        agent_identity: identity_str.clone(),
        member_ref: meerkat_contracts::WireMemberRef::encode(mob_id.as_str(), &identity_str),
    }
}

pub async fn handle_ensure_member(
    id: Option<RpcId>,
    params: Option<&RawValue>,
    state: &Arc<MobMcpState>,
) -> RpcResponse {
    let params: meerkat_contracts::MobEnsureMemberParams = match parse_params(params) {
        Ok(p) => p,
        Err(resp) => return resp.with_id(id),
    };
    let mob_id = match parse_mob_id(id.clone(), &params.mob_id) {
        Ok(m) => m,
        Err(resp) => return resp,
    };
    let spec = match spawn_spec_from_wire(&params.spec) {
        Ok(s) => s,
        Err(err) => return invalid_params(id, err),
    };
    match state.mob_ensure_member(&mob_id, spec).await {
        Ok(meerkat_mob::runtime::EnsureMemberOutcome::Spawned(spawn)) => {
            let outcome = meerkat_contracts::MobEnsureMemberOutcomeWire::Spawned(
                spawn_receipt_wire(&mob_id, &spawn),
            );
            RpcResponse::success(id, meerkat_contracts::MobEnsureMemberResult { outcome })
        }
        Ok(meerkat_mob::runtime::EnsureMemberOutcome::Existed(entry)) => {
            match member_list_entry_wire(&mob_id, &entry) {
                Ok(wire) => {
                    let outcome = meerkat_contracts::MobEnsureMemberOutcomeWire::Existed(wire);
                    RpcResponse::success(id, meerkat_contracts::MobEnsureMemberResult { outcome })
                }
                Err(projection_error) => {
                    RpcResponse::error(id, error::INTERNAL_ERROR, projection_error)
                }
            }
        }
        Err(err) => mob_call_error(id, &err),
    }
}

pub async fn handle_reconcile(
    id: Option<RpcId>,
    params: Option<&RawValue>,
    state: &Arc<MobMcpState>,
) -> RpcResponse {
    let params: meerkat_contracts::MobReconcileParams = match parse_params(params) {
        Ok(p) => p,
        Err(resp) => return resp.with_id(id),
    };
    let mob_id = match parse_mob_id(id.clone(), &params.mob_id) {
        Ok(m) => m,
        Err(resp) => return resp,
    };
    let desired: Vec<SpawnMemberSpec> = match params
        .desired
        .iter()
        .map(spawn_spec_from_wire)
        .collect::<Result<Vec<_>, _>>()
    {
        Ok(v) => v,
        Err(err) => return invalid_params(id, err),
    };
    let options = meerkat_mob::runtime::ReconcileOptions {
        retire_stale: params.options.retire_stale,
    };
    match state.mob_reconcile(&mob_id, desired, options).await {
        Ok(report) => {
            let wire_report = meerkat_contracts::MobReconcileReportWire {
                desired: report
                    .desired
                    .iter()
                    .map(std::string::ToString::to_string)
                    .collect(),
                retained: report
                    .retained
                    .iter()
                    .map(std::string::ToString::to_string)
                    .collect(),
                spawned: report
                    .spawned
                    .iter()
                    .map(|spawn| spawn_receipt_wire(&mob_id, spawn))
                    .collect(),
                retired: report
                    .retired
                    .iter()
                    .map(std::string::ToString::to_string)
                    .collect(),
                failures: report
                    .failures
                    .iter()
                    .map(|f| meerkat_contracts::MobReconcileFailureWire {
                        agent_identity: f.agent_identity.to_string(),
                        stage: match f.stage {
                            meerkat_mob::runtime::ReconcileStage::Spawn => {
                                meerkat_contracts::WireMobReconcileStage::Spawn
                            }
                            meerkat_mob::runtime::ReconcileStage::Retire => {
                                meerkat_contracts::WireMobReconcileStage::Retire
                            }
                        },
                        error: meerkat_contracts::WireMobError {
                            code: meerkat_mob::mob_error_wire_code(&f.error),
                            message: f.error.to_string(),
                        },
                    })
                    .collect(),
            };
            RpcResponse::success(
                id,
                meerkat_contracts::MobReconcileResult {
                    report: wire_report,
                },
            )
        }
        Err(err) => mob_call_error(id, &err),
    }
}

pub async fn handle_list_members_matching(
    id: Option<RpcId>,
    params: Option<&RawValue>,
    state: &Arc<MobMcpState>,
) -> RpcResponse {
    let params: meerkat_contracts::MobListMembersMatchingParams = match parse_params(params) {
        Ok(p) => p,
        Err(resp) => return resp.with_id(id),
    };
    let mob_id = match parse_mob_id(id.clone(), &params.mob_id) {
        Ok(m) => m,
        Err(resp) => return resp,
    };
    let filter = meerkat_mob::runtime::MemberFilter {
        labels: params.filter.labels,
        role: params
            .filter
            .role
            .map(|r| meerkat_mob::ProfileName::from(r.as_str())),
        status: params.filter.status.map(|s| match s {
            meerkat_contracts::WireMobMemberStatus::Active => MobMemberStatus::Active,
            meerkat_contracts::WireMobMemberStatus::Retiring => MobMemberStatus::Retiring,
            meerkat_contracts::WireMobMemberStatus::Broken => MobMemberStatus::Broken,
            meerkat_contracts::WireMobMemberStatus::Completed => MobMemberStatus::Completed,
            meerkat_contracts::WireMobMemberStatus::Unknown => MobMemberStatus::Unknown,
        }),
    };
    let entries = match state.mob_list_members_matching(&mob_id, filter).await {
        Ok(entries) => entries,
        Err(err) => return mob_call_error(id, &err),
    };
    let members: Result<Vec<Value>, String> = entries
        .iter()
        .map(|entry| {
            let wire = member_list_entry_wire(&mob_id, entry)?;
            serde_json::to_value(wire)
                .map_err(|error| format!("failed to serialize mob member list entry: {error}"))
        })
        .collect();
    match members {
        Ok(members) => RpcResponse::success(
            id,
            meerkat_contracts::MobListMembersMatchingResult { members },
        ),
        Err(projection_error) => RpcResponse::error(id, error::INTERNAL_ERROR, projection_error),
    }
}

// ─── Control-scope grants (phase 5, §17.2 SD-3) ─────────────────────────
//
// The handlers do no scope checking: grant/revoke are gated at chokepoint
// (a) under AdminGrants and `grants` self-gates in its actor arm (owner
// passes implicitly ⇒ zero v1 behavior change). Principal strings are
// validated into `meerkat_core::auth::PrincipalId` HERE, at the boundary —
// an unresolvable principal is an ordinary invalid-params error, never a
// scope denial.

pub async fn handle_grant_scopes(
    id: Option<RpcId>,
    params: Option<&RawValue>,
    state: &Arc<MobMcpState>,
) -> RpcResponse {
    let params: meerkat_contracts::MobGrantScopesParams = match parse_params(params) {
        Ok(p) => p,
        Err(resp) => return resp.with_id(id),
    };
    let mob_id = match parse_mob_id(id.clone(), &params.mob_id) {
        Ok(m) => m,
        Err(resp) => return resp,
    };
    let principal = match meerkat_core::auth::PrincipalId::new(params.principal) {
        Ok(principal) => principal,
        Err(parse_error) => return invalid_params(id, format!("invalid principal: {parse_error}")),
    };
    if params.scopes.is_empty() {
        return invalid_params(id, "scopes must not be empty");
    }
    let scopes: std::collections::BTreeSet<_> = params
        .scopes
        .into_iter()
        .map(meerkat_mob::machines::mob_machine::ControlScope::from)
        .collect();
    match state
        .mob_grant_scopes(&mob_id, principal, scopes, params.expires_at_ms)
        .await
    {
        Ok(record) => RpcResponse::success(
            id,
            meerkat_contracts::MobGrantScopesResult {
                record: record.to_wire(),
            },
        ),
        Err(err) => mob_call_error(id, &err),
    }
}

pub async fn handle_revoke_scopes(
    id: Option<RpcId>,
    params: Option<&RawValue>,
    state: &Arc<MobMcpState>,
) -> RpcResponse {
    let params: meerkat_contracts::MobRevokeScopesParams = match parse_params(params) {
        Ok(p) => p,
        Err(resp) => return resp.with_id(id),
    };
    let mob_id = match parse_mob_id(id.clone(), &params.mob_id) {
        Ok(m) => m,
        Err(resp) => return resp,
    };
    let principal = match meerkat_core::auth::PrincipalId::new(params.principal) {
        Ok(principal) => principal,
        Err(parse_error) => return invalid_params(id, format!("invalid principal: {parse_error}")),
    };
    let scopes = params.scopes.map(|scopes| {
        scopes
            .into_iter()
            .map(meerkat_mob::machines::mob_machine::ControlScope::from)
            .collect::<std::collections::BTreeSet<_>>()
    });
    match state.mob_revoke_scopes(&mob_id, principal, scopes).await {
        Ok(removed) => {
            RpcResponse::success(id, meerkat_contracts::MobRevokeScopesResult { removed })
        }
        Err(err) => mob_call_error(id, &err),
    }
}

pub async fn handle_grants(
    id: Option<RpcId>,
    params: Option<&RawValue>,
    state: &Arc<MobMcpState>,
) -> RpcResponse {
    let params: MobIdParams = match parse_params(params) {
        Ok(p) => p,
        Err(resp) => return resp.with_id(id),
    };
    let mob_id = match parse_mob_id(id.clone(), &params.mob_id) {
        Ok(m) => m,
        Err(resp) => return resp,
    };
    match state.mob_grants(&mob_id).await {
        Ok(grants) => RpcResponse::success(
            id,
            meerkat_contracts::MobGrantsResult {
                grants: grants
                    .iter()
                    .map(meerkat_mob::OperatorGrant::to_wire)
                    .collect(),
            },
        ),
        Err(err) => mob_call_error(id, &err),
    }
}

// ─── Multi-host console verbs (phase 7, §17 SD-3, DEC-P7A-1) ────────────
//
// Thin shims: parse → ONE `state.mob_*` call → render via `mob_call_error`
// (DEC-P7A-6). The handlers gate nothing — scope enforcement lives at the
// mob chokepoints (actor arms for the caller-scoped verbs; the MobMcpState
// resolver gate for the two watch-read projections), and the console
// principal is the state-level seam (ADJ-P5-10: `handle_for` rebinds every
// handed-out handle).

pub async fn handle_member_history(
    id: Option<RpcId>,
    params: Option<&RawValue>,
    state: &Arc<MobMcpState>,
) -> RpcResponse {
    let params: meerkat_contracts::wire::MobMemberHistoryParams = match parse_params(params) {
        Ok(p) => p,
        Err(resp) => return resp.with_id(id),
    };
    let mob_id = match parse_mob_id(id.clone(), &params.mob_id) {
        Ok(m) => m,
        Err(resp) => return resp,
    };
    let identity = AgentIdentity::from(params.agent_identity.as_str());
    match state
        .mob_member_history(&mob_id, identity, params.from_index, params.limit)
        .await
    {
        // The wrapper is the single envelope-assembly point (ADJ-P7-3):
        // placement + provenance arrive typed; the handler adds nothing.
        Ok(result) => RpcResponse::success(id, result),
        Err(err) => mob_call_error(id, &err),
    }
}

pub async fn handle_hosts(
    id: Option<RpcId>,
    params: Option<&RawValue>,
    state: &Arc<MobMcpState>,
) -> RpcResponse {
    let params: MobIdParams = match parse_params(params) {
        Ok(p) => p,
        Err(resp) => return resp.with_id(id),
    };
    let mob_id = match parse_mob_id(id.clone(), &params.mob_id) {
        Ok(m) => m,
        Err(resp) => return resp,
    };
    match state.mob_hosts(&mob_id).await {
        Ok(result) => RpcResponse::success(id, result),
        Err(err) => mob_call_error(id, &err),
    }
}

pub async fn handle_route_installs(
    id: Option<RpcId>,
    params: Option<&RawValue>,
    state: &Arc<MobMcpState>,
) -> RpcResponse {
    let params: MobIdParams = match parse_params(params) {
        Ok(p) => p,
        Err(resp) => return resp.with_id(id),
    };
    let mob_id = match parse_mob_id(id.clone(), &params.mob_id) {
        Ok(m) => m,
        Err(resp) => return resp,
    };
    match state.mob_route_installs(&mob_id).await {
        Ok(result) => RpcResponse::success(id, result),
        Err(err) => mob_call_error(id, &err),
    }
}

pub async fn handle_bind_host(
    id: Option<RpcId>,
    params: Option<&RawValue>,
    state: &Arc<MobMcpState>,
) -> RpcResponse {
    let params: meerkat_contracts::wire::MobBindHostParams = match parse_params(params) {
        Ok(p) => p,
        Err(resp) => return resp.with_id(id),
    };
    let mob_id = match parse_mob_id(id.clone(), &params.mob_id) {
        Ok(m) => m,
        Err(resp) => return resp,
    };
    // Descriptor → domain bind request at the boundary; an unresolvable
    // descriptor identity is an ordinary invalid-params error (WiringError
    // carries no wire classification), never a scope denial.
    let request = match meerkat_mob::HostBindRequest::from_descriptor(&params.descriptor) {
        Ok(request) => request,
        Err(err) => return mob_call_error(id, &err),
    };
    match state.mob_bind_host(&mob_id, request).await {
        Ok(report) => RpcResponse::success(
            id,
            meerkat_contracts::wire::MobBindHostResult {
                host_id: meerkat_contracts::wire::WireHostRef(report.host_id.clone()),
                capabilities: report.capabilities.to_wire(),
                authority_epoch: report.epoch,
            },
        ),
        Err(err) => mob_call_error(id, &err),
    }
}

pub async fn handle_revoke_host(
    id: Option<RpcId>,
    params: Option<&RawValue>,
    state: &Arc<MobMcpState>,
) -> RpcResponse {
    let params: meerkat_contracts::wire::MobRevokeHostParams = match parse_params(params) {
        Ok(p) => p,
        Err(resp) => return resp.with_id(id),
    };
    let mob_id = match parse_mob_id(id.clone(), &params.mob_id) {
        Ok(m) => m,
        Err(resp) => return resp,
    };
    match state.mob_revoke_host(&mob_id, &params.host_id.0).await {
        Ok(report) => RpcResponse::success(
            id,
            meerkat_contracts::wire::MobRevokeHostResult {
                host_id: meerkat_contracts::wire::WireHostRef(report.host_id.clone()),
                released_members: report
                    .released_members
                    .iter()
                    .map(ToString::to_string)
                    .collect(),
            },
        ),
        Err(err) => mob_call_error(id, &err),
    }
}

pub async fn handle_hard_cancel_member(
    id: Option<RpcId>,
    params: Option<&RawValue>,
    state: &Arc<MobMcpState>,
) -> RpcResponse {
    let params: meerkat_contracts::wire::MobHardCancelParams = match parse_params(params) {
        Ok(p) => p,
        Err(resp) => return resp.with_id(id),
    };
    let mob_id = match parse_mob_id(id.clone(), &params.mob_id) {
        Ok(m) => m,
        Err(resp) => return resp,
    };
    let identity = AgentIdentity::from(params.agent_identity.as_str());
    match state
        .mob_hard_cancel_member(&mob_id, identity, params.reason)
        .await
    {
        Ok(()) => RpcResponse::success(
            id,
            meerkat_contracts::wire::MobHardCancelResult { cancelled: true },
        ),
        Err(err) => mob_call_error(id, &err),
    }
}

/// Handle `mob/stop_member_run`: the run-fenced Stop of one member run.
pub async fn handle_stop_member_run(
    id: Option<RpcId>,
    params: Option<&RawValue>,
    state: &Arc<MobMcpState>,
) -> RpcResponse {
    let params: meerkat_contracts::MobStopMemberRunParams = match parse_params(params) {
        Ok(p) => p,
        Err(resp) => return resp.with_id(id),
    };
    let mob_id = match parse_mob_id(id.clone(), &params.mob_id) {
        Ok(m) => m,
        Err(resp) => return resp,
    };
    let run_id = match meerkat::surface::parse_wire_run_id(&params.run_id) {
        Ok(run_id) => run_id,
        Err(message) => return RpcResponse::error(id, crate::error::INVALID_PARAMS, message),
    };
    let identity = AgentIdentity::from(params.agent_identity.as_str());
    match state
        .mob_stop_member_run(&mob_id, identity, run_id, params.reason)
        .await
    {
        Ok(receipt) => RpcResponse::success(
            id,
            meerkat_contracts::MobStopMemberRunResult {
                mob_id: params.mob_id,
                agent_identity: params.agent_identity,
                receipt,
            },
        ),
        Err(err) => mob_call_error(id, &err),
    }
}

/// Handle `mob/compact_member`: ask a live member's next compaction check to
/// compact, without a respawn. A dormant member is refused, never woken.
pub async fn handle_compact_member(
    id: Option<RpcId>,
    params: Option<&RawValue>,
    state: &Arc<MobMcpState>,
) -> RpcResponse {
    let params: meerkat_contracts::MobCompactMemberParams = match parse_params(params) {
        Ok(p) => p,
        Err(resp) => return resp.with_id(id),
    };
    let mob_id = match parse_mob_id(id.clone(), &params.mob_id) {
        Ok(m) => m,
        Err(resp) => return resp,
    };
    let identity = AgentIdentity::from(params.agent_identity.as_str());
    match state.mob_compact_member(&mob_id, identity).await {
        Ok(receipt) => RpcResponse::success(
            id,
            meerkat_contracts::MobCompactMemberResult {
                mob_id: params.mob_id,
                agent_identity: params.agent_identity,
                outcome: receipt.wire_outcome(),
            },
        ),
        Err(err) => mob_call_error(id, &err),
    }
}

/// `mob/member_live_open` without an execution-identity authority: a
/// request that names an `execution_identity` refuses as a strict
/// `live/open` does on a host that composes no authority.
pub async fn handle_member_live_open(
    id: Option<RpcId>,
    params: Option<&RawValue>,
    state: &Arc<MobMcpState>,
) -> RpcResponse {
    let params: meerkat_contracts::wire::MobMemberLiveOpenParams = match parse_params(params) {
        Ok(p) => p,
        Err(resp) => return resp.with_id(id),
    };
    if params.execution_identity.is_some() {
        return member_live_execution_identity_unavailable(id);
    }
    member_live_open_stock(id, params, state).await
}

fn member_live_execution_identity_unavailable(id: Option<RpcId>) -> RpcResponse {
    RpcResponse::error(
        id,
        meerkat_contracts::ErrorCode::CapabilityUnavailable.jsonrpc_code(),
        format!(
            "mob/member_live_open execution_identity requires negotiated capability '{}'",
            meerkat_contracts::LIVE_EXECUTION_IDENTITY_V1_CAPABILITY
        ),
    )
}

async fn member_live_open_stock(
    id: Option<RpcId>,
    params: meerkat_contracts::wire::MobMemberLiveOpenParams,
    state: &Arc<MobMcpState>,
) -> RpcResponse {
    let mob_id = match parse_mob_id(id.clone(), &params.mob_id) {
        Ok(m) => m,
        Err(resp) => return resp,
    };
    let identity = AgentIdentity::from(params.agent_identity.as_str());
    match state
        .mob_member_live_open(&mob_id, identity, params.turning_mode, params.transport)
        .await
    {
        // VERBATIM pass-through (DEC-P6B-C7/C8): the result carries the
        // owning host's WS URL + single-use token — never Debug-formatted,
        // logged, or retained here.
        Ok(open) => RpcResponse::success(id, open),
        Err(err) => mob_call_error(id, &err),
    }
}

/// `mob/member_live_open` on a router composed with an execution-identity
/// authority. A request that names an `execution_identity` (for example
/// `gpt-live-1`) opens the member's channel through its mob and that
/// authority (the one behind the strict `live/open`), and this connection
/// keeps the channel's playback custody as a strict `live/open` does, so
/// its `live/webrtc/answer` completes here. The returned publication is
/// cleaned up if the response is never delivered. Any other request is the
/// stock member open.
#[cfg(all(feature = "openai-live", feature = "live-webrtc"))]
pub(crate) async fn handle_member_live_open_routed(
    id: Option<RpcId>,
    params: Option<&RawValue>,
    state: &Arc<MobMcpState>,
    runtime: &SessionRuntime,
    authority: Option<
        &Arc<dyn meerkat::experimental_gpt_live::ExperimentalLiveOpenAuthorityProvider>,
    >,
    host: &meerkat_live::LiveAdapterHost,
    playback_custodies: &super::live::ExperimentalLivePlaybackCustodies,
) -> super::live::LiveOpenHandlerResult {
    let params: meerkat_contracts::wire::MobMemberLiveOpenParams = match parse_params(params) {
        Ok(p) => p,
        Err(resp) => return resp.with_id(id).into(),
    };
    let Some(execution_identity) = params.execution_identity.clone() else {
        return member_live_open_stock(id, params, state).await.into();
    };
    let Some(authority) = authority else {
        return member_live_execution_identity_unavailable(id).into();
    };
    if params.transport != Some(meerkat_contracts::LiveOpenTransport::Webrtc) {
        return RpcResponse::error(
            id,
            error::INVALID_PARAMS,
            "mob/member_live_open execution_identity requires transport 'webrtc'",
        )
        .into();
    }
    let mob_id = match parse_mob_id(id.clone(), &params.mob_id) {
        Ok(m) => m,
        Err(resp) => return resp.into(),
    };
    let identity = AgentIdentity::from(params.agent_identity.as_str());
    let opened = match state
        .mob_member_live_open_with_execution_identity(
            &mob_id,
            identity,
            execution_identity,
            params.turning_mode,
            params.transport,
        )
        .await
    {
        Ok(opened) => opened,
        Err(err) => return mob_call_error(id, &err).into(),
    };
    let (open, session_id, pending_receipt) = opened.into_parts();
    let channel_id = meerkat_live::LiveChannelId::new(&open.channel_id);
    let published = match super::live::register_live_playback_custody(
        runtime,
        &session_id,
        &channel_id,
        &pending_receipt,
        playback_custodies,
    )
    .await
    {
        Ok(()) => serde_json::to_value(&open)
            .map_err(|error| format!("failed to serialize LiveOpenResult: {error}")),
        Err(playback_error) => Err(format!(
            "member execution-identity open playback authority registration failed: \
             {playback_error}"
        )),
    };
    match published {
        Ok(value) => super::live::LiveOpenHandlerResult {
            response: RpcResponse::success(id, value),
            experimental_publication: Some(super::live::ExperimentalLiveOpenPublication {
                session_id,
                channel_id,
                authority: Arc::clone(authority),
            }),
        },
        // Retire the channel this connection cannot publish exactly as an
        // unpublished strict `live/open` is retired.
        Err(detail) => {
            playback_custodies.lock().await.remove(&channel_id);
            let cleanup = runtime
                .cleanup_experimental_live_channel_after_publication_failure(
                    host,
                    authority.as_ref(),
                    &session_id,
                    &channel_id,
                )
                .await;
            match cleanup {
                Ok(()) => RpcResponse::error(id, error::INTERNAL_ERROR, detail),
                Err(cleanup_error) => RpcResponse::error(
                    id,
                    error::INTERNAL_ERROR,
                    format!("{detail}; cleanup failed: {cleanup_error}"),
                ),
            }
            .into()
        }
    }
}

pub async fn handle_member_live_close(
    id: Option<RpcId>,
    params: Option<&RawValue>,
    state: &Arc<MobMcpState>,
) -> RpcResponse {
    let params: meerkat_contracts::wire::MobMemberLiveChannelParams = match parse_params(params) {
        Ok(p) => p,
        Err(resp) => return resp.with_id(id),
    };
    let mob_id = match parse_mob_id(id.clone(), &params.mob_id) {
        Ok(m) => m,
        Err(resp) => return resp,
    };
    let identity = AgentIdentity::from(params.agent_identity.as_str());
    match state
        .mob_member_live_close(&mob_id, identity, params.channel_id)
        .await
    {
        Ok(status) => RpcResponse::success(id, meerkat_contracts::wire::LiveCloseResult { status }),
        Err(err) => mob_call_error(id, &err),
    }
}

pub async fn handle_member_live_status(
    id: Option<RpcId>,
    params: Option<&RawValue>,
    state: &Arc<MobMcpState>,
) -> RpcResponse {
    let params: meerkat_contracts::wire::MobMemberLiveStatusParams = match parse_params(params) {
        Ok(p) => p,
        Err(resp) => return resp.with_id(id),
    };
    let mob_id = match parse_mob_id(id.clone(), &params.mob_id) {
        Ok(m) => m,
        Err(resp) => return resp,
    };
    let identity = AgentIdentity::from(params.agent_identity.as_str());
    match state
        .mob_member_live_status(&mob_id, identity, params.channel_id)
        .await
    {
        Ok(domain) => RpcResponse::success(
            id,
            meerkat_contracts::wire::LiveStatusResult {
                channel_id: domain.channel_id,
                status: domain.status,
                provider_input_latency: None,
            },
        ),
        Err(err) => mob_call_error(id, &err),
    }
}

pub async fn handle_member_live_control(
    id: Option<RpcId>,
    params: Option<&RawValue>,
    state: &Arc<MobMcpState>,
) -> RpcResponse {
    let params: meerkat_contracts::wire::MobMemberLiveControlParams = match parse_params(params) {
        Ok(p) => p,
        Err(resp) => return resp.with_id(id),
    };
    let mob_id = match parse_mob_id(id.clone(), &params.mob_id) {
        Ok(m) => m,
        Err(resp) => return resp,
    };
    let identity = AgentIdentity::from(params.agent_identity.as_str());
    match state
        .mob_member_live_control(&mob_id, identity, params.channel_id, params.verb)
        .await
    {
        Ok(outcome) => RpcResponse::success(id, outcome),
        Err(err) => mob_call_error(id, &err),
    }
}

#[cfg(test)]
#[allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]
mod tests {
    use super::*;
    use meerkat_mob::store::InMemoryMobEventStore;
    use meerkat_mob::{
        AgentIdentity, AgentRuntimeId, FenceToken, MobBuilder, MobDefinition, MobStorage,
    };
    use std::sync::Arc;

    /// A governed runtime's refusal of an operator-instruction write answers
    /// like every other refusal: `INVALID_PARAMS` with its closed code in
    /// `data.instruction_set_code`, so a client tells it from a transient
    /// failure; a malformed instruction history is the server's fault
    /// (`INTERNAL_ERROR`).
    #[test]
    fn prepared_authorization_required_answers_invalid_params_with_its_code() {
        let response = operator_instruction_error_response(
            Some(RpcId::Num(7)),
            &meerkat_mob::OperatorInstructionError::Refused(
                meerkat_core::InstructionWriteError::PreparedAuthorizationRequired,
            ),
        );
        let refusal = response.error.expect("a typed refusal");
        assert_eq!(refusal.code, error::INVALID_PARAMS);
        assert_eq!(
            refusal.data,
            Some(serde_json::json!({
                "instruction_set_code": "prepared_authorization_required"
            }))
        );
        let malformed = super::super::instruction_set_rpc_error(
            meerkat_core::InstructionSetErrorCode::MalformedInstructionHistory,
            "malformed".to_string(),
        );
        assert_eq!(malformed.code, error::INTERNAL_ERROR);
        assert_eq!(
            malformed.data,
            Some(serde_json::json!({
                "instruction_set_code": "malformed_instruction_history"
            }))
        );
    }

    /// A spawn's override profile keeps its durable worker flag across the
    /// wire form, both ways.
    #[test]
    fn override_profile_keeps_the_durable_worker_flag_across_the_wire() {
        let durable: Profile = serde_json::from_value(serde_json::json!({
            "model": "claude-sonnet-4-5",
            "durable": true
        }))
        .expect("durable profile");
        let wire = meerkat_mob::profile_to_wire(&durable);
        assert!(wire.durable);
        assert!(profile_from_wire(wire).expect("decode").durable);

        let ordinary: Profile = serde_json::from_value(serde_json::json!({
            "model": "claude-sonnet-4-5"
        }))
        .expect("ordinary profile");
        let wire = meerkat_mob::profile_to_wire(&ordinary);
        assert!(!wire.durable);
        assert!(
            serde_json::to_value(&wire)
                .expect("encode")
                .get("durable")
                .is_none(),
            "an ordinary wire profile does not write the field"
        );
        assert!(!profile_from_wire(wire).expect("decode").durable);
    }

    /// A spawn's override profile keeps its web search choice across the
    /// wire form, both ways, and a profile that states none writes no key.
    #[test]
    fn override_profile_keeps_its_web_search_choice_across_the_wire() {
        for stated in [Some(true), Some(false), None] {
            let mut profile: Profile = serde_json::from_value(serde_json::json!({
                "model": "claude-sonnet-4-5"
            }))
            .expect("a profile");
            profile.tools.web_search = stated;
            let encoded =
                serde_json::to_value(meerkat_mob::profile_to_wire(&profile)).expect("encode");
            assert_eq!(
                encoded
                    .get("tools")
                    .and_then(|tools| tools.get("web_search"))
                    .and_then(serde_json::Value::as_bool),
                stated,
                "the wire profile writes the key only when the profile states it"
            );
            let wire: WireMobProfile = serde_json::from_value(encoded).expect("the wire reads");
            assert_eq!(
                profile_from_wire(wire).expect("decode").tools.web_search,
                stated,
                "the profile read from the wire states the same choice"
            );
        }
    }

    /// The `placed_work_orders` key of a profile's tool table as a JSON
    /// value holds it: `Some(true)` where it is set, `None` where the table
    /// has no such key.
    fn placed_work_orders_of(profile: &serde_json::Value) -> Option<bool> {
        profile["tools"]
            .get("placed_work_orders")
            .and_then(serde_json::Value::as_bool)
    }

    /// A spawn's override profile keeps `tools.placed_work_orders` across the
    /// wire form, both ways, and a profile that does not state it writes no
    /// key. The wire carries the key and no more: which placed members get
    /// the work order tools is read from the role's profile in the mob's
    /// definition, never from a spawn's own profile.
    #[test]
    fn override_profile_keeps_the_placed_work_orders_key_across_the_wire() {
        for stated in [Some(true), None] {
            let mut sent = serde_json::json!({
                "model": "claude-sonnet-4-5",
                "tools": { "comms": true }
            });
            if stated.is_some() {
                sent["tools"]["placed_work_orders"] = serde_json::json!(true);
            }
            let wire: WireMobProfile =
                serde_json::from_value(sent).expect("the wire profile takes the key");
            let profile = profile_from_wire(wire).expect("decode");
            assert_eq!(
                placed_work_orders_of(&serde_json::to_value(&profile).expect("serialize")),
                stated,
                "the profile read from the wire states what the wire stated"
            );
            assert_eq!(
                placed_work_orders_of(
                    &serde_json::to_value(meerkat_mob::profile_to_wire(&profile)).expect("encode")
                ),
                stated,
                "the wire profile writes the key only where the profile states it"
            );
        }
    }

    /// `mob/create` takes a definition whose profile states
    /// `tools.placed_work_orders`, and the mob that is created holds each
    /// profile as it was stated: the key where the definition set it, and no
    /// key where it did not.
    #[tokio::test]
    async fn mob_create_keeps_a_profiles_placed_work_orders_key() {
        let state = MobMcpState::new_in_memory();
        let raw = raw_params(serde_json::json!({
            "definition": {
                "id": "rpc-placed-work-orders",
                "profiles": {
                    "keeper": {
                        "model": "claude-sonnet-4-5",
                        "tools": { "comms": true, "placed_work_orders": true }
                    },
                    "clerk": {
                        "model": "claude-sonnet-4-5",
                        "tools": { "comms": true }
                    }
                }
            }
        }));
        let response = handle_create(Some(RpcId::Num(1)), Some(&raw), &state).await;
        assert!(
            response.error.is_none(),
            "a definition whose profile states the key is taken: {:?}",
            response.error
        );
        let handle = state
            .handle_for(&MobId::from("rpc-placed-work-orders"))
            .await
            .expect("the created mob is served");
        let held = serde_json::to_value(handle.definition()).expect("the definition serializes");
        assert_eq!(
            placed_work_orders_of(&held["profiles"]["keeper"]),
            Some(true),
            "the mob holds the key the definition stated: {}",
            held["profiles"]["keeper"]
        );
        assert_eq!(
            placed_work_orders_of(&held["profiles"]["clerk"]),
            None,
            "a profile that does not state the key holds none: {}",
            held["profiles"]["clerk"]
        );
    }

    /// A realm profile written with `tools.placed_work_orders` through
    /// `mob/profile/create` or `mob/profile/update` is answered and read back
    /// with the key, and one written without it shows no such key.
    #[tokio::test]
    async fn realm_profile_verbs_keep_and_show_the_placed_work_orders_key() {
        let state = MobMcpState::new_in_memory();
        let profile = |stated: bool| {
            let mut profile = serde_json::json!({
                "model": "claude-sonnet-4-5",
                "tools": { "comms": true }
            });
            if stated {
                profile["tools"]["placed_work_orders"] = serde_json::json!(true);
            }
            profile
        };
        let answer = |response: RpcResponse, what: &str| -> serde_json::Value {
            assert!(
                response.error.is_none(),
                "{what} was refused: {:?}",
                response.error
            );
            serde_json::from_str(response.result.expect("a result").get()).expect("the result")
        };

        for (name, stated) in [("order-taker", true), ("plain", false)] {
            let raw = raw_params(serde_json::json!({ "name": name, "profile": profile(stated) }));
            let created = answer(
                handle_profile_create(Some(RpcId::Num(1)), Some(&raw), &state).await,
                "the create",
            );
            assert_eq!(
                placed_work_orders_of(&created["profile"]),
                stated.then_some(true),
                "{name}: the create answers the profile as it was written: {created}"
            );
            let raw = raw_params(serde_json::json!({ "name": name }));
            let read = answer(
                handle_profile_get(Some(RpcId::Num(2)), Some(&raw), &state).await,
                "the read",
            );
            assert_eq!(
                placed_work_orders_of(&read["profile"]),
                stated.then_some(true),
                "{name}: the read shows the key only where it is set: {read}"
            );
        }

        // An update sets the key on a profile that had none, and takes it
        // away again.
        for (revision, stated) in [(1_u64, true), (2, false)] {
            let raw = raw_params(serde_json::json!({
                "name": "plain",
                "profile": profile(stated),
                "expected_revision": revision,
            }));
            let updated = answer(
                handle_profile_update(Some(RpcId::Num(3)), Some(&raw), &state).await,
                "the update",
            );
            assert_eq!(
                placed_work_orders_of(&updated["profile"]),
                stated.then_some(true),
                "the update answers the profile as it was written: {updated}"
            );
        }
    }

    fn rpc_destroy_test_definition(mob_id: &MobId) -> MobDefinition {
        let mut profiles = BTreeMap::new();
        profiles.insert(
            meerkat_mob::ProfileName::from("worker"),
            meerkat_mob::ProfileBinding::Inline(Box::new(Profile {
                model_fallback: None,
                model: "claude-sonnet-4-5".to_string(),
                provider: None,
                self_hosted_server_id: None,
                auth_binding: None,
                image_generation_provider: None,
                auto_compact_threshold: None,
                resume_overrides: Vec::new(),
                skills: Vec::new(),
                tools: ToolConfig::default(),
                peer_description: "worker".to_string(),
                external_addressable: false,
                backend: None,
                runtime_mode: MobRuntimeMode::TurnDriven,
                max_inline_peer_notifications: None,
                output_schema: None,
                provider_params: None,
                durable: false,
            })),
        );
        let mut definition = MobDefinition::explicit(mob_id.clone());
        definition.profiles = profiles;
        definition
    }

    async fn state_with_incomplete_destroy(mob_id: &MobId) -> Arc<MobMcpState> {
        let state = MobMcpState::new_in_memory();
        let events = Arc::new(InMemoryMobEventStore::new());
        events.fail_clear_until_allowed();
        let storage = MobStorage::with_events(events);
        let handle = MobBuilder::new(rpc_destroy_test_definition(mob_id), storage)
            .with_session_service(state.session_service())
            .allow_ephemeral_sessions(true)
            .create()
            .await
            .expect("create mob with failing clear store");
        state.mob_insert_handle(mob_id.clone(), handle).await;
        state
    }

    fn assert_destroy_incomplete_rpc_error(response: RpcResponse) {
        assert!(response.result.is_none());
        let error = response.error.expect("incomplete destroy should be error");
        assert_eq!(error.code, crate::error::INTERNAL_ERROR);
        assert!(
            error.message.contains("mob destroy incomplete"),
            "message should identify incomplete destroy: {}",
            error.message
        );
        let data = error.data.expect("typed incomplete destroy data");
        assert_eq!(
            data.get("code").and_then(serde_json::Value::as_str),
            Some("mob_destroy_incomplete")
        );
        assert_eq!(
            data.get("retryable").and_then(serde_json::Value::as_bool),
            Some(true)
        );
        let first_error = data
            .get("destroy_report")
            .and_then(|value| value.get("errors"))
            .and_then(serde_json::Value::as_array)
            .and_then(|errors| errors.first())
            .and_then(serde_json::Value::as_str)
            .expect("destroy report first error");
        assert!(
            first_error.contains("forced mob event store clear failure"),
            "unexpected destroy report error: {first_error}"
        );
    }

    #[test]
    fn destroy_incomplete_response_is_typed_error_with_report()
    -> Result<(), Box<dyn std::error::Error>> {
        let mut report = meerkat_mob::MobDestroyReport::default();
        report.errors.push("worker-1: archive failed".to_string());

        let response = destroy_incomplete_response(Some(RpcId::Num(7)), &report);

        assert_destroy_incomplete_rpc_error_with_message(response, "worker-1: archive failed");
        Ok(())
    }

    /// #115: the surface never mints mob-member identity. A `mob/spawn_helper`
    /// request without `agent_identity` fails closed with INVALID_PARAMS
    /// instead of fabricating a synthetic `helper-{uuid}`.
    #[tokio::test]
    async fn spawn_helper_without_agent_identity_fails_closed() {
        let state = MobMcpState::new_in_memory();
        let mob_id = MobId::from("rpc-helper-identity-test");
        let params = serde_json::json!({
            "mob_id": mob_id.as_str(),
            "prompt": "do the thing",
            "result_label": "helper_result",
            "max_text_bytes": 4096,
        });
        let raw = serde_json::value::RawValue::from_string(params.to_string())
            .expect("serialize spawn_helper params");

        let response = handle_spawn_helper(Some(RpcId::Num(11)), Some(&raw), &state).await;

        assert!(response.result.is_none());
        let error = response.error.expect("missing identity must be an error");
        assert_eq!(error.code, crate::error::INVALID_PARAMS);
        assert!(
            error.message.contains("requires agent_identity"),
            "message should name the missing identity: {}",
            error.message
        );
    }

    /// #115: the fork path likewise fails closed rather than minting
    /// `fork-{uuid}`.
    #[tokio::test]
    async fn fork_helper_without_agent_identity_fails_closed() {
        let state = MobMcpState::new_in_memory();
        let mob_id = MobId::from("rpc-helper-identity-test");
        let params = serde_json::json!({
            "mob_id": mob_id.as_str(),
            "source_member_id": "worker",
            "prompt": "do the thing",
            "result_label": "helper_result",
            "max_text_bytes": 4096,
        });
        let raw = serde_json::value::RawValue::from_string(params.to_string())
            .expect("serialize fork_helper params");

        let response = handle_fork_helper(Some(RpcId::Num(12)), Some(&raw), &state).await;

        assert!(response.result.is_none());
        let error = response.error.expect("missing identity must be an error");
        assert_eq!(error.code, crate::error::INVALID_PARAMS);
        assert!(
            error.message.contains("requires agent_identity"),
            "message should name the missing identity: {}",
            error.message
        );
    }

    /// `mob/spawn_helper` and `mob/fork_helper` with `runtime_mode:
    /// autonomous_host` are refused, typed, before a helper is spawned: a
    /// bounded helper's one tracked turn cannot complete through autonomous
    /// inbox delivery.
    #[tokio::test]
    async fn helpers_with_an_autonomous_runtime_mode_are_refused_before_spawning() {
        let mob_id = MobId::from("rpc-autonomous-helper");
        let state = MobMcpState::new_in_memory();
        // Mob members need comms; the shared fixture profile leaves it off.
        let mut definition = rpc_destroy_test_definition(&mob_id);
        if let Some(meerkat_mob::ProfileBinding::Inline(profile)) = definition
            .profiles
            .get_mut(&meerkat_mob::ProfileName::from("worker"))
        {
            profile.tools.comms = true;
        }
        let handle = MobBuilder::new(definition, MobStorage::in_memory())
            .with_session_service(state.session_service())
            .allow_ephemeral_sessions(true)
            .create()
            .await
            .expect("create the mob");
        state
            .mob_insert_handle(mob_id.clone(), handle.clone())
            .await;
        let mut source = meerkat_mob::SpawnMemberSpec::new("worker", AgentIdentity::from("source"));
        source.runtime_mode = Some(MobRuntimeMode::TurnDriven);
        handle
            .spawn_spec(source)
            .await
            .expect("spawn the fork source");

        let spawn = serde_json::json!({
            "mob_id": mob_id.as_str(),
            "agent_identity": "autonomous-helper",
            "prompt": "do the thing",
            "result_label": "helper_result",
            "max_text_bytes": 4096,
            "runtime_mode": "autonomous_host",
        });
        let raw = serde_json::value::RawValue::from_string(spawn.to_string())
            .expect("serialize spawn_helper params");
        let spawned = handle_spawn_helper(Some(RpcId::Num(13)), Some(&raw), &state).await;

        let fork = serde_json::json!({
            "mob_id": mob_id.as_str(),
            "source_member_id": "source",
            "agent_identity": "autonomous-fork",
            "prompt": "do the thing",
            "result_label": "helper_result",
            "max_text_bytes": 4096,
            "runtime_mode": "autonomous_host",
        });
        let raw = serde_json::value::RawValue::from_string(fork.to_string())
            .expect("serialize fork_helper params");
        let forked = handle_fork_helper(Some(RpcId::Num(14)), Some(&raw), &state).await;

        for response in [spawned, forked] {
            assert!(response.result.is_none());
            let error = response
                .error
                .expect("an autonomous helper must be refused");
            // UnsupportedForMode carries no typed wire detail: it maps to
            // INVALID_PARAMS with the error's message and no data.
            assert_eq!(error.code, crate::error::INVALID_PARAMS);
            assert!(
                error.data.is_none(),
                "unexpected error data: {:?}",
                error.data
            );
            assert!(
                error
                    .message
                    .contains("unsupported for runtime mode autonomous_host"),
                "the refusal must name the runtime mode: {}",
                error.message
            );
        }
        let spawned_helpers = handle
            .events()
            .replay_all()
            .await
            .expect("replay the mob events")
            .into_iter()
            .filter(|event| {
                matches!(
                    &event.kind,
                    meerkat_mob::event::MobEventKind::MemberSpawned(spawned)
                        if spawned.agent_identity.as_str() == "autonomous-helper"
                            || spawned.agent_identity.as_str() == "autonomous-fork"
                )
            })
            .count();
        assert_eq!(
            spawned_helpers, 0,
            "a refused autonomous helper must never be spawned"
        );
    }

    /// `mob/adopt_member_identity_declaration` on a mob whose runtime has no
    /// persistent store (the in-memory state runs every mob on an ephemeral
    /// runtime) answers the typed refusal, `CAPABILITY_UNAVAILABLE` with
    /// `data.kind` `mob_identity_adoption_requires_persistent_runtime`, and
    /// the member stays as it was.
    #[tokio::test]
    async fn adopt_member_identity_declaration_on_an_ephemeral_runtime_answers_the_typed_refusal() {
        let mob_id = MobId::from("rpc-ephemeral-adoption");
        let member = AgentIdentity::from("worker-1");
        let state = MobMcpState::new_in_memory();
        // Mob members need comms; the shared fixture profile leaves it off.
        let mut definition = rpc_destroy_test_definition(&mob_id);
        if let Some(meerkat_mob::ProfileBinding::Inline(profile)) = definition
            .profiles
            .get_mut(&meerkat_mob::ProfileName::from("worker"))
        {
            profile.tools.comms = true;
        }
        let handle = MobBuilder::new(definition, MobStorage::in_memory())
            .with_session_service(state.session_service())
            .allow_ephemeral_sessions(true)
            .create()
            .await
            .expect("create the mob");
        state
            .mob_insert_handle(mob_id.clone(), handle.clone())
            .await;
        let mut spawn = meerkat_mob::SpawnMemberSpec::new("worker", member.clone());
        spawn.runtime_mode = Some(MobRuntimeMode::TurnDriven);
        handle
            .spawn_spec(spawn)
            .await
            .expect("spawn the member to adopt");
        let attached = handle
            .get_member(&member)
            .await
            .expect("read the member")
            .expect("the member is attached");
        let session_id = attached
            .bridge_session_id()
            .cloned()
            .expect("session-backed member");
        let adoption = meerkat_mob::AdoptMemberIdentityDeclaration {
            mob_id: mob_id.clone(),
            agent_identity: member.clone(),
            request_id: meerkat_mob::IdentityAdoptionId::new("adopt-on-ephemeral-runtime")
                .expect("valid adoption id"),
            precondition: meerkat_mob::IdentityAdoptionPrecondition::ExpectedAbsent,
            declaration_scope: meerkat_mob::IdentityDeclarationScopeId::new("example")
                .expect("valid declaration scope"),
            declaration_revision: 1,
            session: meerkat_mob::DesiredSessionTarget {
                session_id: session_id.clone(),
                lineage_id: meerkat_core::SessionLineageId::for_session(&session_id),
                lineage_generation: meerkat_core::SessionGeneration::INITIAL,
                authority_policy: meerkat_mob::DesiredSessionAuthorityPolicy::RequireExisting,
            },
            member: meerkat_mob::IdentityProfileMemberDeclaration {
                profile_name: meerkat_mob::ProfileName::from("worker"),
                profile_override: None,
                model_override: None,
                external_addressable_override: None,
                context: None,
                labels: None,
                additional_instructions: None,
                system_prompt_override: None,
                tool_access_policy: None,
                auth_binding: None,
                budget_limits: None,
                runtime_mode: Some(meerkat_contracts::wire::WireMobRuntimeMode::TurnDriven),
                required_env_keys: Vec::new(),
                required_local_callback_tools: Vec::new(),
                execution: meerkat_mob::DesiredExecution::ControllingSession,
            },
            wiring_custody: meerkat_mob::identity::IdentityWiringCustody::ExternalManaged,
            owned_wiring: std::collections::BTreeSet::new(),
            convergence: meerkat_mob::IdentityConvergenceMode::Drain { max_wait_ms: 5_000 },
        };
        let params = serde_json::to_value(&adoption).expect("encode the adoption request");
        let raw = serde_json::value::RawValue::from_string(params.to_string())
            .expect("serialize adoption params");

        let response =
            handle_adopt_member_identity_declaration(Some(RpcId::Num(21)), Some(&raw), &state)
                .await;

        let error = response.error.unwrap_or_else(|| {
            panic!(
                "adoption on an ephemeral runtime was accepted: {:?}",
                response.result
            )
        });
        assert_eq!(
            error.code,
            meerkat_contracts::ErrorCode::CapabilityUnavailable.jsonrpc_code(),
            "{}",
            error.message
        );
        let data = error.data.expect("typed refusal data");
        assert_eq!(
            data.get("kind").and_then(serde_json::Value::as_str),
            Some("mob_identity_adoption_requires_persistent_runtime")
        );
        assert_eq!(
            data.get("member_id").and_then(serde_json::Value::as_str),
            Some(member.as_str())
        );
        assert_eq!(
            handle
                .get_member(&member)
                .await
                .expect("read the member after the refusal"),
            Some(attached),
            "the member stays attached as it was"
        );
        let retired = handle
            .events()
            .replay_all()
            .await
            .expect("replay the mob events")
            .into_iter()
            .any(|event| {
                matches!(
                    &event.kind,
                    meerkat_mob::event::MobEventKind::MemberRetired { agent_identity, .. }
                        if agent_identity == &member
                )
            });
        assert!(!retired, "a refused adoption retires nothing");
    }

    fn assert_destroy_incomplete_rpc_error_with_message(
        response: RpcResponse,
        expected_error: &str,
    ) {
        assert!(response.result.is_none());
        let error = response.error.expect("incomplete destroy should be error");
        assert_eq!(error.code, crate::error::INTERNAL_ERROR);
        assert!(
            error.message.contains("mob destroy incomplete"),
            "message should identify incomplete destroy: {}",
            error.message
        );
        let data = error.data.expect("typed incomplete destroy data");
        assert_eq!(
            data.get("code").and_then(serde_json::Value::as_str),
            Some("mob_destroy_incomplete")
        );
        assert_eq!(
            data.get("retryable").and_then(serde_json::Value::as_bool),
            Some(true)
        );
        let first_error = data
            .get("destroy_report")
            .and_then(|value| value.get("errors"))
            .and_then(serde_json::Value::as_array)
            .and_then(|errors| errors.first())
            .and_then(serde_json::Value::as_str)
            .expect("destroy report first error");
        assert!(
            first_error.contains(expected_error),
            "unexpected destroy report error: {first_error}"
        );
    }

    #[tokio::test]
    async fn mob_destroy_handler_surfaces_incomplete_destroy_as_typed_error() {
        let mob_id = MobId::from("rpc-partial-destroy");
        let state = state_with_incomplete_destroy(&mob_id).await;
        let params = serde_json::value::to_raw_value(&serde_json::json!({
            "mob_id": mob_id.to_string(),
        }))
        .expect("params");

        let response = handle_destroy(Some(RpcId::Num(8)), Some(params.as_ref()), &state).await;

        assert_destroy_incomplete_rpc_error(response);
    }

    #[tokio::test]
    async fn mob_lifecycle_destroy_handler_surfaces_incomplete_destroy_as_typed_error() {
        let mob_id = MobId::from("rpc-lifecycle-partial-destroy");
        let state = state_with_incomplete_destroy(&mob_id).await;
        let params = serde_json::value::to_raw_value(&serde_json::json!({
            "mob_id": mob_id.to_string(),
            "action": "destroy",
        }))
        .expect("params");

        let response = handle_lifecycle(Some(RpcId::Num(9)), Some(params.as_ref()), &state).await;

        assert_destroy_incomplete_rpc_error(response);
    }

    #[test]
    fn respawn_result_preserves_receipt_on_topology_restore_failure()
    -> Result<(), Box<dyn std::error::Error>> {
        let receipt = MemberRespawnReceipt::new(
            AgentIdentity::from("worker"),
            AgentRuntimeId::initial(AgentIdentity::from("worker")),
            FenceToken::new(3),
            FenceToken::new(4),
        );
        let mob_id = MobId::from("mob-1");
        let response = respawn_result_response(
            Some(RpcId::Num(42)),
            &mob_id,
            Err(MobRespawnError::TopologyRestoreFailed {
                receipt: receipt.clone(),
                failed_peer_ids: vec![
                    meerkat_mob::RespawnTopologyPeerId::from("peer-a"),
                    meerkat_mob::RespawnTopologyPeerId::from("peer-b"),
                ],
            }),
        );

        assert!(
            response.error.is_none(),
            "partial failure should stay in result envelope"
        );
        let Some(raw) = response.result.as_ref() else {
            panic!("result payload should exist");
        };
        let value: serde_json::Value = serde_json::from_str(raw.get())?;
        assert_eq!(value["status"], "topology_restore_failed");
        assert_eq!(value["receipt"]["identity"], receipt.identity.to_string());
        assert_eq!(
            value["failed_peer_ids"],
            serde_json::json!(["peer-a", "peer-b"])
        );
        Ok(())
    }

    #[test]
    fn rotate_supervisor_incomplete_uses_typed_retryable_error_envelope()
    -> Result<(), Box<dyn std::error::Error>> {
        let response = mob_rotate_supervisor_error(
            Some(RpcId::Num(7)),
            &MobError::SupervisorRotationIncomplete {
                previous_epoch: 1,
                attempted_epoch: 2,
                attempted_public_peer_id: "peer-next".to_string(),
                rotated_peer_count: 1,
                rollback_succeeded: false,
                pending_authority_recorded: true,
                rollback_error: Some("rollback failed".to_string()),
                reason: "remote peer rejected rotation".to_string(),
            },
        );

        let error = response.error.expect("typed error response");
        assert_eq!(
            error.code,
            ErrorCode::SupervisorRotationIncomplete.jsonrpc_code()
        );
        let data = error.data.expect("typed error data");
        assert_eq!(data["code"], "SUPERVISOR_ROTATION_INCOMPLETE");
        assert_eq!(data["details"]["kind"], "supervisor_rotation_incomplete");
        assert_eq!(data["details"]["retry_authority"], "pending_rotation");
        assert_eq!(data["details"]["retry_scope"], "durable");
        Ok(())
    }

    #[test]
    fn mob_wire_params_accept_canonical_member_and_peer_fields()
    -> Result<(), Box<dyn std::error::Error>> {
        let value = serde_json::json!({
            "mob_id": "mob-1",
            "member": "worker-a",
            "peer": { "local": "worker-b" }
        });
        let params: MobWireParams = serde_json::from_value(value)?;
        assert_eq!(
            AgentIdentity::from(params.member.as_str()),
            AgentIdentity::from("worker-a")
        );
        assert_eq!(
            params.peer,
            meerkat_mob::PeerTarget::Local(AgentIdentity::from("worker-b"))
        );
        Ok(())
    }

    #[test]
    fn mob_wire_members_batch_params_accept_only_local_edges()
    -> Result<(), Box<dyn std::error::Error>> {
        let value = serde_json::json!({
            "mob_id": "mob-1",
            "edges": [
                { "a": "worker-a", "b": "worker-b" },
                { "a": "worker-c", "b": "worker-a" }
            ]
        });
        let params: MobWireMembersBatchParams = serde_json::from_value(value)?;
        assert_eq!(params.mob_id, "mob-1");
        assert_eq!(params.edges.len(), 2);
        assert_eq!(params.edges[0].a, "worker-a");
        assert_eq!(params.edges[0].b, "worker-b");

        let external = serde_json::json!({
            "mob_id": "mob-1",
            "edges": [
                { "a": "worker-a", "b": { "external": { "name": "peer" } } }
            ]
        });
        let err = serde_json::from_value::<MobWireMembersBatchParams>(external)
            .expect_err("batch wiring is local-member only");
        assert!(
            err.to_string().contains("invalid type"),
            "unexpected error: {err}"
        );
        Ok(())
    }

    #[test]
    fn mob_create_params_reject_reserved_owner_session_id() {
        let value = serde_json::json!({
            "definition": {
                "id": "mob-1",
                "owner_session_id": "session-123",
                "profiles": {
                    "worker": { "model": "claude-sonnet-4-6" }
                }
            }
        });
        let err = serde_json::from_value::<MobCreateParams>(value)
            .expect_err("reserved owner_session_id must be rejected");
        assert!(err.to_string().contains("unknown field `owner_session_id`"));
    }

    /// DELETE_ME A10 regression: `MobSpawnParams` carries every non-internal
    /// `SpawnMemberSpec` public field so RPC spawn reaches parity with
    /// Rust-in-process spawn. The first A10 partial covered binding /
    /// shell_env / auto_wire_parent; A3+C1 unblocked launch_mode; this
    /// final pass adds tool_access_policy, inherited_tool_filter, and
    /// override_profile. This test pins each new field to round-trip
    /// through serde while override_profile stays on the public wire-owned
    /// profile shape.
    #[test]
    fn mob_spawn_params_carry_full_member_spec_surface() {
        use meerkat_core::ops::ToolAccessPolicy;
        use meerkat_core::tool_scope::ToolFilter;

        let value = serde_json::json!({
            "mob_id": "m1",
            "profile": "worker",
            "agent_identity": "w1",
            "launch_mode": { "mode": "fresh" },
            "tool_access_policy": {
                "type": "allow_list",
                "value": ["grep", "read"]
            },
            "inherited_tool_filter": { "Allow": ["grep", "read"] },
            "override_profile": {
                "model": "claude-sonnet-4-6",
                "skills": [],
                "tools": {},
                "peer_description": "",
                "external_addressable": false
            },
            "auth_binding": {
                "realm": "dev",
                "binding": "default_anthropic"
            },
        });
        let params: MobSpawnParams =
            serde_json::from_value(value).expect("spawn params with full surface deserialize");

        // launch_mode is Fresh (default shape via serde tag).
        assert!(matches!(
            params.launch_mode,
            Some(meerkat_mob::MemberLaunchMode::Fresh)
        ));

        // tool_access_policy is the AllowList variant with the two tools.
        match params.tool_access_policy {
            Some(ToolAccessPolicy::AllowList(ref tools)) => {
                assert!(tools.contains("grep"));
                assert!(tools.contains("read"));
                assert_eq!(tools.len(), 2);
            }
            other => panic!("expected AllowList, got {other:?}"),
        }

        // budget_split_policy is deleted vocabulary (multi-host O4): both the
        // handler params and the contracts wire params are
        // `deny_unknown_fields`, so a payload still carrying it is rejected.
        let with_deleted_budget_split = serde_json::json!({
            "mob_id": "m1",
            "profile": "worker",
            "agent_identity": "w1",
            "budget_split_policy": { "type": "remaining" },
        });
        serde_json::from_value::<MobSpawnParams>(with_deleted_budget_split.clone())
            .expect_err("handler MobSpawnParams must reject the deleted budget_split_policy");
        serde_json::from_value::<meerkat_contracts::MobSpawnParams>(with_deleted_budget_split)
            .expect_err("contracts MobSpawnParams must reject the deleted budget_split_policy");

        // inherited_tool_filter round-trips through serde.
        assert!(matches!(
            params.inherited_tool_filter,
            Some(ToolFilter::Allow(_))
        ));
        if let Some(ToolFilter::Allow(ref allowlist)) = params.inherited_tool_filter {
            assert!(allowlist.contains("grep"));
            assert!(allowlist.contains("read"));
        }

        // override_profile model survives the round-trip.
        let override_profile = params
            .override_profile
            .as_ref()
            .expect("override_profile round-trips through serde");
        assert_eq!(override_profile.model, "claude-sonnet-4-6");
        let auth_binding = params
            .auth_binding
            .as_ref()
            .expect("auth_binding round-trips through serde");
        assert_eq!(auth_binding.realm.as_str(), "dev");
        assert_eq!(auth_binding.binding.as_str(), "default_anthropic");

        // And all older fields that aren't set stay None so the additive
        // wire extension doesn't break prior callers.
        let minimal = serde_json::json!({
            "mob_id": "m1",
            "profile": "worker",
            "agent_identity": "w1",
        });
        let minimal_params: MobSpawnParams = serde_json::from_value(minimal)
            .expect("spawn params without optional fields deserialize");
        assert!(minimal_params.launch_mode.is_none());
        assert!(minimal_params.tool_access_policy.is_none());
        assert!(minimal_params.inherited_tool_filter.is_none());
        assert!(minimal_params.override_profile.is_none());
        assert!(minimal_params.auth_binding.is_none());
    }

    /// Generated-Artifact Theater (Dogma Rule 9) drift gate. The handler-local
    /// `MobSpawnParams` and the canonical contracts wire `MobSpawnParams`
    /// (`meerkat_contracts::MobSpawnParams`, which feeds `params.json` + SDK
    /// codegen) are serde-equivalent by construction: identical field names and
    /// identical enum reprs (domain `MobRuntimeMode`/... and
    /// their `Wire*` twins share `#[serde]` tagging). Both carry
    /// `#[serde(deny_unknown_fields)]`, so a field added to one but not the
    /// other makes one of these two deserializations fail. This pins the two
    /// representations against silent fork drift (the catalog/SDK describe the
    /// wire shape; the handler must accept the same bytes).
    #[test]
    fn mob_spawn_params_stay_serde_equivalent_to_contracts_wire() {
        let value = serde_json::json!({
            "mob_id": "m1",
            "profile": "worker",
            "agent_identity": "w1",
            "runtime_mode": "turn_driven",
            "backend": "session",
            "labels": {"team": "blue"},
            "context": {"k": "v"},
            "additional_instructions": ["be brief"],
            "shell_env": {"FOO": "bar"},
            "auto_wire_parent": true,
            "launch_mode": { "mode": "fresh" },
            "tool_access_policy": { "type": "allow_list", "value": ["grep", "read"] },
            "inherited_tool_filter": { "Allow": ["grep", "read"] },
            "override_profile": {
                "model": "claude-sonnet-4-6",
                "skills": [],
                "tools": {},
                "peer_description": "",
                "external_addressable": false
            },
            "auth_binding": { "realm": "dev", "binding": "default_anthropic" },
        });

        let handler: MobSpawnParams = serde_json::from_value(value.clone())
            .expect("handler-local MobSpawnParams must accept the full wire payload");
        let wire: meerkat_contracts::MobSpawnParams = serde_json::from_value(value)
            .expect("contracts wire MobSpawnParams must accept the identical payload");

        // Shared scalar fields agree across the two representations.
        assert_eq!(handler.mob_id, wire.mob_id);
        assert_eq!(handler.profile, wire.profile);
        assert_eq!(handler.agent_identity, wire.agent_identity);
        assert_eq!(handler.auto_wire_parent, wire.auto_wire_parent);
    }

    /// `kickoff_notices` is a member of both spawn request types in both
    /// representations: the handler's types and the contract types (which
    /// feed `params.json` and the SDKs) take its two values and refuse any
    /// other, and a contract value that does not state it writes no key.
    #[test]
    fn spawn_params_take_kickoff_notices_in_both_representations() {
        let single = |stated: Option<&str>| {
            let mut value = serde_json::json!({
                "mob_id": "m1",
                "profile": "worker",
                "agent_identity": "w1",
            });
            if let Some(stated) = stated {
                value["kickoff_notices"] = serde_json::json!(stated);
            }
            value
        };
        let spec = |stated: Option<&str>| {
            let mut value = single(stated);
            value
                .as_object_mut()
                .expect("an object")
                .remove("mob_id")
                .expect("the single request names its mob");
            value
        };

        for stated in ["wired_peers", "off"] {
            let taken = [
                serde_json::from_value::<MobSpawnParams>(single(Some(stated)))
                    .map(|_| ())
                    .map_err(|error| format!("handler MobSpawnParams: {error}")),
                serde_json::from_value::<MobSpawnSpecParams>(spec(Some(stated)))
                    .map(|_| ())
                    .map_err(|error| format!("handler MobSpawnSpecParams: {error}")),
                serde_json::from_value::<meerkat_contracts::MobSpawnParams>(single(Some(stated)))
                    .and_then(serde_json::to_value)
                    .map(|written| assert_eq!(written["kickoff_notices"], stated, "{written}"))
                    .map_err(|error| format!("contract MobSpawnParams: {error}")),
                serde_json::from_value::<meerkat_contracts::MobSpawnSpecParams>(spec(Some(stated)))
                    .and_then(serde_json::to_value)
                    .map(|written| assert_eq!(written["kickoff_notices"], stated, "{written}"))
                    .map_err(|error| format!("contract MobSpawnSpecParams: {error}")),
            ];
            let refused: Vec<&String> = taken
                .iter()
                .filter_map(|taken| taken.as_ref().err())
                .collect();
            assert!(
                refused.is_empty(),
                "kickoff_notices {stated:?} is taken by every spawn request type: {refused:?}"
            );
        }

        let other = [
            serde_json::from_value::<MobSpawnParams>(single(Some("sometimes")))
                .map(|_| ())
                .map_err(|error| error.to_string()),
            serde_json::from_value::<MobSpawnSpecParams>(spec(Some("sometimes")))
                .map(|_| ())
                .map_err(|error| error.to_string()),
            serde_json::from_value::<meerkat_contracts::MobSpawnParams>(single(Some("sometimes")))
                .map(|_| ())
                .map_err(|error| error.to_string()),
            serde_json::from_value::<meerkat_contracts::MobSpawnSpecParams>(spec(Some(
                "sometimes",
            )))
            .map(|_| ())
            .map_err(|error| error.to_string()),
        ];
        for refusal in &other {
            let refusal = refusal
                .as_ref()
                .expect_err("a value outside the two is refused");
            assert!(
                refusal.contains("unknown variant `sometimes`"),
                "the refusal names the value: {refusal}"
            );
        }

        let unstated = [
            serde_json::to_value(
                serde_json::from_value::<meerkat_contracts::MobSpawnParams>(single(None))
                    .expect("a request that states nothing is taken"),
            )
            .expect("the contract request serializes"),
            serde_json::to_value(
                serde_json::from_value::<meerkat_contracts::MobSpawnSpecParams>(spec(None))
                    .expect("a spec that states nothing is taken"),
            )
            .expect("the contract spec serializes"),
        ];
        for written in &unstated {
            assert!(
                written.get("kickoff_notices").is_none(),
                "a request that states nothing writes no key: {written}"
            );
        }
    }

    #[test]
    fn mob_run_prompt_sugar_binds_params_prompt_without_overwrite() {
        let bound = bind_prompt_param(
            serde_json::json!({
                "severity": "high"
            }),
            Some("triage this".to_string()),
        )
        .expect("object params should bind prompt");
        assert_eq!(bound["severity"], "high");
        assert_eq!(bound["prompt"], "triage this");

        let explicit = bind_prompt_param(
            serde_json::json!({
                "prompt": "caller explicit",
            }),
            Some("sugar should not overwrite".to_string()),
        )
        .expect("explicit prompt should survive");
        assert_eq!(explicit["prompt"], "caller explicit");

        let from_null =
            bind_prompt_param(Value::Null, Some("from null".to_string())).expect("null params");
        assert_eq!(from_null["prompt"], "from null");

        let err = bind_prompt_param(Value::String("bad".into()), None)
            .expect_err("non-object params should fail closed");
        assert!(err.contains("must be an object"));
    }

    #[test]
    fn mob_spawn_params_reject_internal_override_profile_tool_bundles() {
        let value = serde_json::json!({
            "mob_id": "m1",
            "profile": "worker",
            "agent_identity": "w1",
            "override_profile": {
                "model": "claude-sonnet-4-6",
                "tools": {
                    "rust_bundles": ["internal-only"]
                }
            }
        });
        let err = serde_json::from_value::<MobSpawnParams>(value)
            .expect_err("internal rust bundle fields must be rejected");
        assert!(
            err.to_string().contains("unknown field `rust_bundles`"),
            "unexpected error: {err}"
        );
    }

    #[test]
    fn mob_spawn_many_params_reject_unknown_fields() {
        let top_level = serde_json::json!({
            "mob_id": "m1",
            "specs": [],
            "unexpected": true
        });
        let err = serde_json::from_value::<MobSpawnManyParams>(top_level)
            .expect_err("spawn_many top-level contract must fail closed");
        assert!(
            err.to_string().contains("unknown field `unexpected`"),
            "unexpected error: {err}"
        );

        let nested = serde_json::json!({
            "mob_id": "m1",
            "specs": [{
                "profile": "worker",
                "agent_identity": "w1",
                "launch_mode": { "mode": "fresh" }
            }]
        });
        let err = serde_json::from_value::<MobSpawnManyParams>(nested)
            .expect_err("spawn_many nested specs must fail closed");
        assert!(
            err.to_string().contains("unknown field `launch_mode`"),
            "unexpected error: {err}"
        );
    }

    #[test]
    fn mob_turn_start_params_accept_only_known_turn_overrides() {
        let value = serde_json::json!({
            "mob_id": "m1",
            "agent_identity": "w1",
            "prompt": [{"type": "text", "text": "continue"}],
            "turn_tool_overlay": {
                "allowed_tools": ["read"],
                "blocked_tools": []
            },
            "additional_instructions": ["stay concise"],
            "keep_alive": true,
            "model": "gpt-test",
            "provider": "openai",
            "max_tokens": 128,
            "system_prompt": "system",
            "output_schema": { "type": "object" },
            "structured_output_retries": 2,
            "provider_params": { "temperature": 0.2 },
            "auth_binding": {
                "realm": "dev",
                "binding": "default_openai"
            }
        });
        let params: meerkat_contracts::MobTurnStartParams =
            serde_json::from_value(value).expect("known turn overrides deserialize");

        assert!(matches!(
            params.prompt,
            meerkat_contracts::WireContentInput::Blocks(_)
        ));
        assert_eq!(
            params
                .turn_tool_overlay
                .as_ref()
                .and_then(|overlay| overlay.allowed_tools.as_ref())
                .expect("allowed tools"),
            &vec!["read".to_string()]
        );
        assert_eq!(params.model.as_deref(), Some("gpt-test"));
        assert_eq!(params.max_tokens, Some(128));
        assert_eq!(params.structured_output_retries, Some(2));
        let Some(meerkat_contracts::wire::runtime::WireTurnMetadataOverride::Set(provider_params)) =
            params.provider_params.as_ref()
        else {
            panic!("provider_params should be a Set override");
        };
        assert_eq!(provider_params.temperature, Some(0.2));
        let Some(meerkat_contracts::wire::runtime::WireTurnMetadataOverride::Set(auth_binding)) =
            params.auth_binding.as_ref()
        else {
            panic!("auth_binding should be a Set override");
        };
        assert_eq!(auth_binding.binding.as_str(), "default_openai");

        let unknown = serde_json::json!({
            "mob_id": "m1",
            "agent_identity": "w1",
            "prompt": "continue",
            "unexpected_override": true
        });
        let err = serde_json::from_value::<meerkat_contracts::MobTurnStartParams>(unknown)
            .expect_err("unknown turn override should fail closed");
        assert!(err.to_string().contains("unknown field"));

        // The canonical contract retired the legacy string `skill_references`
        // field; older clients that still send it fail closed at the serde
        // boundary via `deny_unknown_fields`.
        let retired = serde_json::json!({
            "mob_id": "m1",
            "agent_identity": "w1",
            "prompt": "continue",
            "skill_references": ["legacy/ref"]
        });
        let err = serde_json::from_value::<meerkat_contracts::MobTurnStartParams>(retired)
            .expect_err("retired skill references should fail closed");
        assert!(
            err.to_string().contains("unknown field"),
            "unexpected error: {err}"
        );
    }

    #[test]
    fn mob_turn_start_public_overlay_rejects_dispatch_context() {
        let value = serde_json::json!({
            "mob_id": "m1",
            "agent_identity": "w1",
            "prompt": "continue",
            "turn_tool_overlay": {
                "allowed_tools": ["read"],
                "dispatch_context": {
                    "host.routing_hint": { "shard": "blue" }
                }
            }
        });

        let error = serde_json::from_value::<meerkat_contracts::MobTurnStartParams>(value)
            .expect_err("public mob RPC must reject trusted dispatch metadata");
        assert!(
            error
                .to_string()
                .contains("unknown field `dispatch_context`"),
            "unexpected public overlay error: {error}"
        );
    }

    /// `mob/turn_start` must hand `turn/start` typed [`StartTurnParams`] built
    /// directly from [`MobTurnStartParams`] + the resolved session_id — no
    /// `serde_json::Map` round-trip, no `to_value(..).unwrap_or(Null)` /
    /// `to_string().unwrap_or_default()` laundering. This exercises the same
    /// field move the handler performs and asserts the tri-state overrides and
    /// resolved session identity survive intact.
    #[test]
    fn mob_turn_start_builds_typed_start_turn_params_without_laundering() {
        let value = serde_json::json!({
            "mob_id": "m1",
            "agent_identity": "w1",
            "prompt": [{"type": "text", "text": "continue"}],
            "model": "gpt-test",
            "provider": "self_hosted",
            "self_hosted_server_id": "local-b",
            "output_schema": { "type": "object" },
            "provider_params": { "temperature": 0.2 },
            "auth_binding": {
                "realm": "dev",
                "binding": "default_openai"
            }
        });
        let mob_params: meerkat_contracts::MobTurnStartParams =
            serde_json::from_value(value).expect("known turn overrides deserialize");

        // Mirror the handler's typed field-move with a resolved session_id,
        // lowering the canonical wire tri-state overrides into the domain
        // `TurnMetadataOverride` exactly as the handler does.
        let prompt = ContentInput::try_from(mob_params.prompt).expect("prompt lowers");
        let turn_params = super::super::turn::StartTurnParams {
            session_id: "resolved-session-123".to_string(),
            prompt,
            skill_refs: mob_params.skill_refs,
            skill_references: None,
            turn_tool_overlay: mob_params.turn_tool_overlay,
            additional_instructions: mob_params.additional_instructions,
            keep_alive: mob_params.keep_alive,
            model: mob_params.model,
            provider: mob_params.provider,
            self_hosted_server_id: mob_params.self_hosted_server_id,
            max_tokens: mob_params.max_tokens,
            system_prompt: mob_params.system_prompt,
            output_schema: mob_params.output_schema,
            structured_output_retries: mob_params.structured_output_retries,
            provider_params: lower_turn_metadata_override(mob_params.provider_params),
            reasoning_effort: lower_turn_metadata_override(mob_params.reasoning_effort),
            auth_binding: lower_turn_metadata_override(mob_params.auth_binding),
            injected_context: None,
            transient_turn_context: mob_params.transient_turn_context,
            session_events: mob_params.session_events,
        };

        assert_eq!(turn_params.session_id, "resolved-session-123");
        assert!(matches!(turn_params.prompt, ContentInput::Blocks(_)));
        assert_eq!(turn_params.model.as_deref(), Some("gpt-test"));
        assert_eq!(turn_params.provider.as_deref(), Some("self_hosted"));
        assert_eq!(
            turn_params.self_hosted_server_id.as_deref(),
            Some("local-b")
        );
        // output_schema carried verbatim, not collapsed to Null.
        assert_eq!(
            turn_params.output_schema,
            Some(serde_json::json!({ "type": "object" }))
        );
        // Tri-state Set override preserved (not laundered through a JSON Map).
        let Some(TurnMetadataOverride::Set(provider_params)) = turn_params.provider_params.as_ref()
        else {
            panic!("provider_params should be a Set override");
        };
        assert_eq!(provider_params.temperature, Some(0.2));
        let Some(TurnMetadataOverride::Set(auth_binding)) = turn_params.auth_binding.as_ref()
        else {
            panic!("auth_binding should be a Set override");
        };
        assert_eq!(auth_binding.binding.as_str(), "default_openai");
        // No level named: the member session keeps its own.
        assert_eq!(turn_params.reasoning_effort, None);

        // `mob/turn_start` hands the reasoning effort tri-state to
        // `turn/start` unchanged.
        type Level = meerkat_core::model_profile::capabilities::EffortLevel;
        for (value, expected) in [
            (
                serde_json::json!("high"),
                TurnMetadataOverride::Set(Level::High),
            ),
            (
                serde_json::json!({"action": "clear"}),
                TurnMetadataOverride::Clear,
            ),
        ] {
            let mob_params: meerkat_contracts::MobTurnStartParams =
                serde_json::from_value(serde_json::json!({
                    "mob_id": "m1",
                    "agent_identity": "w1",
                    "prompt": "continue",
                    "reasoning_effort": value,
                }))
                .expect("the level tri-state deserializes");
            let lowered: Option<TurnMetadataOverride<Level>> =
                lower_turn_metadata_override(mob_params.reasoning_effort);
            assert_eq!(lowered, Some(expected));
        }
    }

    #[test]
    fn mob_spawn_surface_metadata_rejects_reserved_labels() {
        let value = serde_json::json!({
            "mob_id": "m1",
            "profile": "worker",
            "agent_identity": "w1",
            "labels": {
                "meerkat.runtime_id": "spoof"
            }
        });
        let params: MobSpawnParams = serde_json::from_value(value).unwrap();
        let result = meerkat::surface::validate_public_surface_metadata(
            params.labels.as_ref(),
            params.context.as_ref(),
        );

        assert!(result.is_err());
        assert!(result.unwrap_err().contains("meerkat.runtime_id"));
    }

    #[test]
    fn mob_member_wire_surface_metadata_rejects_reserved_app_context() {
        let spec = meerkat_contracts::MobMemberSpecWire {
            profile: "worker".into(),
            agent_identity: "w1".into(),
            initial_message: None,
            runtime_mode: None,
            backend: None,
            placement: None,
            binding: None,
            context: Some(serde_json::json!({"meerkat.runtime_id": "spoof"})),
            labels: None,
            additional_instructions: None,
            auto_wire_parent: None,
        };

        let result = spawn_spec_from_wire(&spec);
        assert!(result.is_err());
        assert!(result.unwrap_err().contains("meerkat.runtime_id"));
    }

    #[test]
    fn spawn_many_and_declarative_specs_lower_placement_to_host_id() {
        let batch: MobSpawnSpecParams = serde_json::from_value(serde_json::json!({
            "profile": "worker",
            "agent_identity": "w1",
            "placement": "host-b-peer"
        }))
        .expect("placed spawn-many params parse");
        let batch = spawn_many_spec_from_params(&batch).expect("batch spec lowers");
        assert_eq!(
            batch.placement.as_ref().map(|host| host.as_str()),
            Some("host-b-peer")
        );

        let declarative: meerkat_contracts::MobMemberSpecWire =
            serde_json::from_value(serde_json::json!({
                "profile": "worker",
                "agent_identity": "w2",
                "placement": "host-c-peer"
            }))
            .expect("placed declarative spec parses");
        let declarative = spawn_spec_from_wire(&declarative).expect("declarative spec lowers");
        assert_eq!(
            declarative.placement.as_ref().map(|host| host.as_str()),
            Some("host-c-peer")
        );
    }

    #[test]
    fn mob_create_params_reject_reserved_internal_lifecycle_flags() {
        let value = serde_json::json!({
            "definition": {
                "id": "mob-1",
                "is_implicit": true,
                "session_cleanup_policy": "destroy_on_owner_archive",
                "profiles": {
                    "worker": { "model": "claude-sonnet-4-6" }
                }
            }
        });
        let err = serde_json::from_value::<MobCreateParams>(value)
            .expect_err("reserved lifecycle fields must be rejected");
        let message = err.to_string();
        assert!(
            message.contains("unknown field `is_implicit`")
                || message.contains("unknown field `session_cleanup_policy`"),
            "unexpected error: {message}"
        );
    }

    #[test]
    fn mob_create_params_reject_internal_profile_tool_bundles() {
        let value = serde_json::json!({
            "definition": {
                "id": "mob-1",
                "profiles": {
                    "worker": {
                        "model": "claude-sonnet-4-6",
                        "tools": {
                            "rust_bundles": ["internal-only"]
                        }
                    }
                }
            }
        });
        let err = serde_json::from_value::<MobCreateParams>(value)
            .expect_err("internal rust bundle fields must be rejected");
        assert!(
            err.to_string().contains("did not match any variant")
                || err.to_string().contains("unknown field `rust_bundles`"),
            "unexpected error: {err}"
        );
    }

    #[test]
    fn mob_wire_params_reject_compatibility_shapes() {
        let value = serde_json::json!({
            "mob_id": "mob-1",
            "local": "worker-a",
            "target": { "local": "worker-b" }
        });
        let err = serde_json::from_value::<MobWireParams>(value)
            .expect_err("compatibility shape must be rejected");
        assert!(err.to_string().contains("unknown field `local`"));
    }

    #[test]
    fn mob_wire_params_reject_legacy_a_b_shape() {
        let value = serde_json::json!({
            "mob_id": "mob-1",
            "a": "worker-a",
            "b": "worker-b"
        });
        let err = serde_json::from_value::<MobWireParams>(value)
            .expect_err("legacy a/b shape must be rejected");
        assert!(err.to_string().contains("unknown field `a`"));
    }

    #[test]
    fn mob_wait_kickoff_params_accept_optional_member_ids_and_timeout()
    -> Result<(), Box<dyn std::error::Error>> {
        let value = serde_json::json!({
            "mob_id": "mob-1",
            "member_ids": ["a", "b"],
            "timeout_ms": 2500
        });
        let params: MobWaitKickoffParams = serde_json::from_value(value)?;
        assert_eq!(params.mob_id, "mob-1");
        assert_eq!(params.member_ids.unwrap_or_default(), vec!["a", "b"]);
        assert_eq!(params.timeout_ms, Some(2500));
        Ok(())
    }
    async fn grant_test_state_and_mob(
        console: meerkat_mob::MobControlPrincipal,
        mob_label: &str,
    ) -> (Arc<MobMcpState>, MobId) {
        let state = MobMcpState::new_in_memory_as(console);
        let mob_id = MobId::from(mob_label);
        let handle = MobBuilder::new(
            rpc_destroy_test_definition(&mob_id),
            MobStorage::in_memory(),
        )
        .with_session_service(state.session_service())
        .allow_ephemeral_sessions(true)
        .create()
        .await
        .expect("create grant test mob");
        state.mob_insert_handle(mob_id.clone(), handle).await;
        (state, mob_id)
    }

    /// Phase 5 §4.6: grant → grants reflects → revoke(None) removes → the
    /// grant verbs round-trip through the RPC handlers on the owner console.
    #[tokio::test]
    async fn grant_roundtrip_via_rpc_handlers() {
        let (state, mob_id) = grant_test_state_and_mob(
            meerkat_mob::MobControlPrincipal::Owner,
            "rpc-grant-roundtrip",
        )
        .await;

        let params = serde_json::json!({
            "mob_id": mob_id.as_str(),
            "principal": "viewer",
            "scopes": ["cancel", "list"],
        });
        let raw = serde_json::value::RawValue::from_string(params.to_string()).expect("params");
        let response = handle_grant_scopes(Some(RpcId::Num(1)), Some(&raw), &state).await;
        assert!(
            response.error.is_none(),
            "owner grant must succeed: {:?}",
            response.error
        );
        let result: serde_json::Value =
            serde_json::from_str(response.result.expect("grant result").get())
                .expect("grant result decodes");
        let record = result.get("record").cloned().expect("record field");
        assert_eq!(
            record.get("principal").and_then(serde_json::Value::as_str),
            Some("viewer")
        );
        assert_eq!(
            record.get("scopes").cloned(),
            Some(serde_json::json!(["list", "cancel"])),
            "scopes render as snake_case wire names in ControlScope order"
        );

        let params = serde_json::json!({ "mob_id": mob_id.as_str() });
        let raw = serde_json::value::RawValue::from_string(params.to_string()).expect("params");
        let response = handle_grants(Some(RpcId::Num(2)), Some(&raw), &state).await;
        let result: serde_json::Value =
            serde_json::from_str(response.result.expect("grants result").get())
                .expect("grants result decodes");
        let grants = result.get("grants").cloned().expect("grants field");
        assert_eq!(
            grants.as_array().map(std::vec::Vec::len),
            Some(1),
            "the recorded grant reflects in mob/grants: {grants}"
        );

        let params = serde_json::json!({
            "mob_id": mob_id.as_str(),
            "principal": "viewer",
        });
        let raw = serde_json::value::RawValue::from_string(params.to_string()).expect("params");
        let response = handle_revoke_scopes(Some(RpcId::Num(3)), Some(&raw), &state).await;
        let result: serde_json::Value =
            serde_json::from_str(response.result.expect("revoke result").get())
                .expect("revoke result decodes");
        let removed = result.get("removed").and_then(serde_json::Value::as_bool);
        assert_eq!(removed, Some(true), "revoke-all removes the record");

        // Idempotent second revoke: removed=false, not an error (ADJ-P5-3).
        let raw = serde_json::value::RawValue::from_string(
            serde_json::json!({ "mob_id": mob_id.as_str(), "principal": "viewer" }).to_string(),
        )
        .expect("params");
        let response = handle_revoke_scopes(Some(RpcId::Num(4)), Some(&raw), &state).await;
        let result: serde_json::Value =
            serde_json::from_str(response.result.expect("idempotent revoke result").get())
                .expect("idempotent revoke result decodes");
        assert_eq!(
            result.get("removed").and_then(serde_json::Value::as_bool),
            Some(false)
        );
    }

    /// Phase 5 §17.11 (RPC portion): a Named console principal denied at a
    /// mob verb renders JSON-RPC error -32025 with typed
    /// `WireScopeDeniedDetail` data — never a laundered string.
    #[tokio::test]
    async fn scope_denied_renders_minus_32025_with_typed_data() {
        let (state, mob_id) = grant_test_state_and_mob(
            meerkat_mob::MobControlPrincipal::External(
                meerkat_core::auth::PrincipalId::new("viewer").expect("valid principal"),
            ),
            "rpc-grant-denied",
        )
        .await;

        let params = serde_json::json!({
            "mob_id": mob_id.as_str(),
            "agent_identity": "nobody",
        });
        let raw = serde_json::value::RawValue::from_string(params.to_string()).expect("params");
        let response = handle_retire(Some(RpcId::Num(5)), Some(&raw), &state).await;
        assert!(response.result.is_none());
        let error = response.error.expect("scope denial is an error");
        assert_eq!(
            error.code,
            meerkat_contracts::ErrorCode::ScopeDenied.jsonrpc_code(),
            "ScopeDenied renders -32025"
        );
        let data = error.data.expect("typed WireScopeDeniedDetail data");
        let detail: meerkat_contracts::WireScopeDeniedDetail =
            serde_json::from_value(data).expect("data decodes as WireScopeDeniedDetail");
        assert_eq!(detail.required, meerkat_contracts::WireControlScope::Retire);
        assert!(
            detail.presented.is_empty(),
            "an ungranted principal presents the empty set"
        );
    }

    #[tokio::test]
    async fn composite_handlers_preserve_operation_scope_denials() {
        let (state, mob_id) = grant_test_state_and_mob(
            meerkat_mob::MobControlPrincipal::External(
                meerkat_core::auth::PrincipalId::new("composite-viewer").expect("valid principal"),
            ),
            "rpc-composite-denials",
        )
        .await;

        let raw = raw_params(serde_json::json!({
            "mob_id": mob_id.as_str(),
            "specs": [],
        }));
        assert_scope_denied(
            handle_spawn_many(Some(RpcId::Num(11)), Some(&raw), &state).await,
            meerkat_contracts::WireControlScope::SendCommand,
            &[],
            "empty spawn_many batch",
        );

        let raw = raw_params(serde_json::json!({
            "mob_id": mob_id.as_str(),
            "spec": { "profile": "worker", "agent_identity": "missing" },
        }));
        assert_scope_denied(
            handle_ensure_member(Some(RpcId::Num(12)), Some(&raw), &state).await,
            meerkat_contracts::WireControlScope::SendCommand,
            &[],
            "ensure_member before machine projection",
        );

        let raw = raw_params(serde_json::json!({
            "mob_id": mob_id.as_str(),
            "filter": {},
        }));
        assert_scope_denied(
            handle_list_members_matching(Some(RpcId::Num(13)), Some(&raw), &state).await,
            meerkat_contracts::WireControlScope::List,
            &[],
            "list_members_matching before watch read",
        );

        let raw = raw_params(serde_json::json!({
            "mob_id": mob_id.as_str(),
            "work_ref": meerkat_mob::WorkRef::new().to_string(),
        }));
        assert_scope_denied(
            handle_cancel_work(Some(RpcId::Num(14)), Some(&raw), &state).await,
            meerkat_contracts::WireControlScope::Cancel,
            &[],
            "cancel_work before unsupported result",
        );
    }

    #[tokio::test]
    async fn non_owner_mob_list_renders_typed_scope_denial() {
        let state = MobMcpState::new_in_memory_as(meerkat_mob::MobControlPrincipal::External(
            meerkat_core::auth::PrincipalId::new("viewer").expect("valid principal"),
        ));

        let response = handle_list(Some(RpcId::Num(6)), &state).await;

        assert_scope_denied(
            response,
            meerkat_contracts::WireControlScope::List,
            &[],
            "owner-only mob/list",
        );
    }

    /// `mob/list` lists a mob whose actor fail-stopped with a typed failure
    /// next to its status: the status stays the last machine phase, and the
    /// failure says the mob's actor has stopped and why.
    #[tokio::test]
    async fn mob_list_rows_carry_a_fail_stopped_mobs_failure() {
        let state = MobMcpState::new_in_memory_as(meerkat_mob::MobControlPrincipal::Owner);
        let mob_id = MobId::from("rpc-list-fail-stopped");
        meerkat_mob::fail_stop_next_actor_start_for_test(&mob_id);
        let handle = MobBuilder::new(
            rpc_destroy_test_definition(&mob_id),
            MobStorage::in_memory(),
        )
        .with_session_service(state.session_service())
        .allow_ephemeral_sessions(true)
        .create()
        .await
        .expect("create the mob");
        assert_eq!(
            handle.actor_task_watch().wait().await,
            meerkat_mob::MobActorTaskWait::Returned,
            "the actor fail-stops in its startup recovery"
        );
        let cause = match handle.status().await {
            Err(MobError::SharedLifecycleFailure(cause)) => cause,
            other => panic!("a fail-stopped actor reports why, typed: {other:?}"),
        };
        state.mob_insert_handle(mob_id.clone(), handle).await;

        let response = handle_list(Some(RpcId::Num(7)), &state).await;
        assert!(
            response.error.is_none(),
            "owner mob/list must succeed: {:?}",
            response.error
        );
        let result: serde_json::Value =
            serde_json::from_str(response.result.expect("list result").get())
                .expect("list result decodes");
        let row = result["mobs"]
            .as_array()
            .expect("mob rows")
            .iter()
            .find(|row| row["mob_id"] == mob_id.as_str())
            .expect("the fail-stopped mob is listed");
        assert!(
            row["status"] == "Creating" || row["status"] == "Running",
            "the status stays the last machine phase: {row}"
        );
        let failure = row.get("failure").unwrap_or_else(|| {
            panic!("a fail-stopped mob's row says why its actor stopped: {row}")
        });
        assert_eq!(failure["message"], cause.to_string(), "{row}");
        assert_eq!(
            failure["cause"],
            serde_json::to_value(meerkat_mob::mob_error_wire_code(&cause)).expect("cause"),
            "{row}"
        );
        assert_eq!(
            failure.get("code").cloned(),
            cause
                .wire_error_code()
                .map(|code| serde_json::to_value(code).expect("code")),
            "{row}"
        );
    }

    // ─── Phase 7 (T-A3): console verb round-trips on the owner state ────

    fn raw_params(value: serde_json::Value) -> Box<serde_json::value::RawValue> {
        serde_json::value::RawValue::from_string(value.to_string()).expect("params")
    }

    /// T-A3: `mob/hosts` on a host-less mob renders the typed empty roster
    /// and `mob/route_installs` with no outstanding obligations renders
    /// `complete: true` — both through the real handler → wrapper →
    /// handle path. (The post-bind fixture rows — bound host labelled with
    /// `durable_sessions=false`, history page-walk, hard-cancel ack — live
    /// in the e2e-fast console row, which has real host daemons.)
    #[tokio::test]
    async fn hosts_and_route_installs_roundtrip_via_rpc_handlers() {
        let (state, mob_id) = grant_test_state_and_mob(
            meerkat_mob::MobControlPrincipal::Owner,
            "rpc-console-projections",
        )
        .await;

        let raw = raw_params(serde_json::json!({ "mob_id": mob_id.as_str() }));
        let response = handle_hosts(Some(RpcId::Num(1)), Some(&raw), &state).await;
        assert!(
            response.error.is_none(),
            "owner hosts read must succeed: {:?}",
            response.error
        );
        let result: meerkat_contracts::wire::MobHostsResult =
            serde_json::from_str(response.result.expect("hosts result").get())
                .expect("hosts result decodes");
        assert!(result.hosts.is_empty(), "no hosts are tracked yet");

        let raw = raw_params(serde_json::json!({ "mob_id": mob_id.as_str() }));
        let response = handle_route_installs(Some(RpcId::Num(2)), Some(&raw), &state).await;
        assert!(
            response.error.is_none(),
            "owner route-installs read must succeed: {:?}",
            response.error
        );
        let result: meerkat_contracts::wire::MobRouteInstallsResult =
            serde_json::from_str(response.result.expect("route installs result").get())
                .expect("route installs result decodes");
        assert!(result.outstanding.is_empty());
        assert!(result.complete, "empty obligation set is complete");
    }

    /// T-A3: a bind descriptor whose identity does not resolve renders as
    /// an ordinary INVALID_PARAMS error (boundary parse failure) — never a
    /// scope denial and never a typed multi-host code.
    #[tokio::test]
    async fn bind_host_bad_descriptor_renders_invalid_params_not_scope_denied() {
        let (state, mob_id) = grant_test_state_and_mob(
            meerkat_mob::MobControlPrincipal::Owner,
            "rpc-bind-bad-descriptor",
        )
        .await;

        let raw = raw_params(serde_json::json!({
            "mob_id": mob_id.as_str(),
            "descriptor": {
                "kind": "host",
                "address": "tcp://127.0.0.1:0",
                "identity": {
                    "kind": "ed25519_public_key",
                    "public_key": "not-a-key",
                },
                "bootstrap_token": "token",
            },
        }));
        let response = handle_bind_host(Some(RpcId::Num(3)), Some(&raw), &state).await;
        assert!(response.result.is_none());
        let error = response.error.expect("bad descriptor is an error");
        assert_eq!(
            error.code,
            crate::error::INVALID_PARAMS,
            "descriptor parse failure is an ordinary invalid-params error"
        );
        assert_ne!(
            error.code,
            ErrorCode::ScopeDenied.jsonrpc_code(),
            "descriptor parse failure must not launder into ScopeDenied"
        );
    }

    /// A bind on a mob that is not running is refused with the mob's typed
    /// state refusal: an ordinary INVALID_PARAMS error whose message is the
    /// refusal's own text, with no data, and with nothing of the machine's
    /// rejection or of the request in it.
    #[tokio::test]
    async fn bind_host_on_a_stopped_mob_renders_the_typed_state_refusal() {
        let (state, mob_id) =
            grant_test_state_and_mob(meerkat_mob::MobControlPrincipal::Owner, "rpc-bind-stopped")
                .await;
        state.mob_stop(&mob_id).await.expect("stop the mob");

        let address = "tcp://127.0.0.1:1";
        let raw = raw_params(serde_json::json!({
            "mob_id": mob_id.as_str(),
            "descriptor": {
                "kind": "host",
                "address": address,
                "identity": {
                    "kind": "ed25519_public_key",
                    // The public key of RFC 8032's first Ed25519 test vector.
                    "public_key": "ed25519:11qYAYKxCrfVS/7TyWQHOg7hcvPapiMlrwIaaPcHURo=",
                },
                "bootstrap_token": "token",
            },
        }));
        let response = handle_bind_host(Some(RpcId::Num(3)), Some(&raw), &state).await;
        assert!(response.result.is_none());
        let error = response.error.expect("a stopped mob refuses the bind");
        assert_eq!(
            error.code,
            crate::error::INVALID_PARAMS,
            "the state refusal keeps the code the internal text was answered with"
        );
        assert_eq!(
            error.message, "invalid state transition: Stopped -> Running",
            "the message is the refusal's own text"
        );
        assert!(
            !error.message.contains("DSL authority") && !error.message.contains(address),
            "nothing of the machine's rejection or of the request is quoted: {}",
            error.message
        );
        assert!(error.data.is_none(), "the refusal carries no data");
    }

    // ─── Phase 7 (T-A4): scope matrix over the new methods ──────────────

    fn assert_scope_denied(
        response: RpcResponse,
        required: meerkat_contracts::WireControlScope,
        presented: &[meerkat_contracts::WireControlScope],
        context: &str,
    ) {
        assert!(response.result.is_none(), "{context}: expected an error");
        let error = response.error.expect("scope denial is an error");
        assert_eq!(
            error.code,
            ErrorCode::ScopeDenied.jsonrpc_code(),
            "{context}: ScopeDenied renders -32025"
        );
        let data = error.data.expect("typed WireScopeDeniedDetail data");
        let detail: meerkat_contracts::WireScopeDeniedDetail =
            serde_json::from_value(data).expect("data decodes as WireScopeDeniedDetail");
        assert_eq!(detail.required, required, "{context}: required scope");
        assert_eq!(detail.presented, presented, "{context}: presented set");
    }

    /// T-A4: a `ReadHistory`-only principal reads history (the gate passes;
    /// the missing member surfaces as an ordinary error, never a denial)
    /// but cannot hard-cancel — the denial carries typed
    /// `{required: Cancel, presented: [ReadHistory]}`. A `Live`-less caller
    /// is denied `Live` at open, and the two watch-read projections deny
    /// without `List` at the resolver gate (chokepoint (b)).
    #[tokio::test]
    async fn scope_matrix_over_phase7_methods() {
        // Two console states share ONE mob handle: the owner records the
        // viewer's grant; the viewer state drives the gated verbs.
        let (owner, mob_id) = grant_test_state_and_mob(
            meerkat_mob::MobControlPrincipal::Owner,
            "rpc-phase7-scope-matrix",
        )
        .await;
        let viewer = MobMcpState::new_in_memory_as(meerkat_mob::MobControlPrincipal::External(
            meerkat_core::auth::PrincipalId::new("viewer").expect("valid principal"),
        ));
        let handle = owner.handle_for(&mob_id).await.expect("owner handle");
        viewer.mob_insert_handle(mob_id.clone(), handle).await;

        let raw = raw_params(serde_json::json!({
            "mob_id": mob_id.as_str(),
            "principal": "viewer",
            "scopes": ["read_history"],
        }));
        let response = handle_grant_scopes(Some(RpcId::Num(1)), Some(&raw), &owner).await;
        assert!(
            response.error.is_none(),
            "owner grant must succeed: {:?}",
            response.error
        );

        // ReadHistory passes the gate: the missing member is an ordinary
        // invalid-params error, NOT a denial.
        let raw = raw_params(serde_json::json!({
            "mob_id": mob_id.as_str(),
            "agent_identity": "nobody",
        }));
        let response = handle_member_history(Some(RpcId::Num(2)), Some(&raw), &viewer).await;
        let error = response.error.expect("missing member is an error");
        assert_eq!(
            error.code,
            crate::error::INVALID_PARAMS,
            "granted ReadHistory reaches the member lookup: {}",
            error.message
        );

        // Cancel is not granted: hard-cancel denies with the typed detail.
        let raw = raw_params(serde_json::json!({
            "mob_id": mob_id.as_str(),
            "agent_identity": "nobody",
            "reason": "operator interrupt",
        }));
        let response = handle_hard_cancel_member(Some(RpcId::Num(3)), Some(&raw), &viewer).await;
        assert_scope_denied(
            response,
            meerkat_contracts::WireControlScope::Cancel,
            &[meerkat_contracts::WireControlScope::ReadHistory],
            "hard_cancel without Cancel",
        );

        // Live is not granted: the open denies before any member lookup.
        let raw = raw_params(serde_json::json!({
            "mob_id": mob_id.as_str(),
            "agent_identity": "nobody",
        }));
        let response = handle_member_live_open(Some(RpcId::Num(4)), Some(&raw), &viewer).await;
        assert_scope_denied(
            response,
            meerkat_contracts::WireControlScope::Live,
            &[meerkat_contracts::WireControlScope::ReadHistory],
            "member_live_open without Live",
        );

        // The watch-read projections gate at the resolver (chokepoint (b))
        // under List.
        let raw = raw_params(serde_json::json!({ "mob_id": mob_id.as_str() }));
        let response = handle_hosts(Some(RpcId::Num(5)), Some(&raw), &viewer).await;
        assert_scope_denied(
            response,
            meerkat_contracts::WireControlScope::List,
            &[meerkat_contracts::WireControlScope::ReadHistory],
            "hosts without List",
        );
        let raw = raw_params(serde_json::json!({ "mob_id": mob_id.as_str() }));
        let response = handle_route_installs(Some(RpcId::Num(6)), Some(&raw), &viewer).await;
        assert_scope_denied(
            response,
            meerkat_contracts::WireControlScope::List,
            &[meerkat_contracts::WireControlScope::ReadHistory],
            "route_installs without List",
        );
    }

    // ─── Phase 7 (T-A5): `mob_call_error` classifier rendering ──────────

    /// A create that opts into a tool bundle not offered to it is an argument
    /// error on the wire, and its message lists what the host offers.
    #[test]
    fn mob_call_error_renders_an_unoffered_bundle_as_invalid_params() {
        let err = MobError::ToolBundleNotOffered {
            profile: meerkat_mob::ProfileName::from("worker"),
            bundle: "announcements".to_string(),
            offered: vec!["offered-pair".to_string()],
        };
        let response = mob_call_error(Some(RpcId::Num(1)), &err);
        let error = response.error.expect("an unoffered bundle is an error");
        assert_eq!(error.code, error::INVALID_PARAMS);
        assert!(
            error.message.contains("'announcements'") && error.message.contains("offered-pair"),
            "{}",
            error.message
        );
    }

    /// T-A5: the four multi-host codes render their JSON-RPC codes with
    /// typed BARE detail data; everything else stays byte-identical to the
    /// phase-5 `invalid_params` rendering.
    #[test]
    fn mob_call_error_renders_classified_codes_with_typed_data() {
        use meerkat_mob::{AgentRuntimeId, FenceToken};

        // StaleCursor (-32027): watermark is the recovery fact.
        let err = MobError::StaleEventCursor {
            after_cursor: 40,
            latest_cursor: 25,
        };
        let response = mob_call_error(Some(RpcId::Num(1)), &err);
        let error = response.error.expect("stale cursor is an error");
        assert_eq!(error.code, ErrorCode::StaleCursor.jsonrpc_code());
        let data = error.data.expect("typed stale-cursor data");
        assert_eq!(data["watermark"], serde_json::json!(25));
        assert_eq!(data["requested"], serde_json::json!(40));

        // StaleFence (-32028): local checks carry the fence numbers.
        let err = MobError::StaleFenceToken {
            runtime_id: AgentRuntimeId::initial(AgentIdentity::from("worker")),
            expected: FenceToken::new(3),
            actual: FenceToken::new(2),
        };
        let response = mob_call_error(Some(RpcId::Num(2)), &err);
        let error = response.error.expect("stale fence is an error");
        assert_eq!(error.code, ErrorCode::StaleFence.jsonrpc_code());
        let data = error.data.expect("typed stale-fence data");
        assert_eq!(data["expected"], serde_json::json!(3));
        assert_eq!(data["actual"], serde_json::json!(2));

        // HostUnavailable (-32026): bridge reply-deadline expiry carries
        // the timeout.
        let err = MobError::BridgeRequestTimedOut {
            request_envelope_id: "env-1".to_string(),
            timeout_ms: 15_000,
        };
        let response = mob_call_error(Some(RpcId::Num(3)), &err);
        let error = response.error.expect("host unavailable is an error");
        assert_eq!(error.code, ErrorCode::HostUnavailable.jsonrpc_code());
        let data = error.data.expect("typed host-unavailable data");
        assert_eq!(data["timeout_ms"], serde_json::json!(15_000));

        let err = MobError::RetirementInProgress {
            session_id: meerkat_core::SessionId::new(),
            stage: "runtime_binding_unregister".to_string(),
        };
        let response = mob_call_error(Some(RpcId::Num(4)), &err);
        let error = response.error.expect("retirement in progress is an error");
        assert_eq!(error.code, ErrorCode::SessionBusy.jsonrpc_code());
        let data = error.data.expect("typed retirement retry data");
        assert_eq!(
            data["kind"],
            serde_json::json!("mob_retirement_in_progress")
        );
        assert_eq!(data["retryable"], serde_json::json!(true));
        assert_eq!(data["authority_retained"], serde_json::json!(true));

        let err = MobError::MemberRetirementInProgress {
            member_id: AgentIdentity::from("peer-worker"),
            stage: "peer_retirement_reply".to_string(),
        };
        let response = mob_call_error(Some(RpcId::Num(5)), &err);
        let error = response
            .error
            .expect("peer retirement in progress is an error");
        assert_eq!(error.code, ErrorCode::SessionBusy.jsonrpc_code());
        let data = error.data.expect("typed peer retirement retry data");
        assert_eq!(data["member_id"], serde_json::json!("peer-worker"));
        assert_eq!(data["stage"], serde_json::json!("peer_retirement_reply"));
        assert_eq!(data["retryable"], serde_json::json!(true));
        assert_eq!(data["authority_retained"], serde_json::json!(true));
    }

    /// T-A5 regression pin: an unclassified error renders byte-identical
    /// to the phase-5 `invalid_params` shape (message-only, no data).
    #[test]
    fn mob_call_error_unclassified_stays_invalid_params() {
        let err = MobError::MobNotFound(MobId::from("mob-x"));
        let response = mob_call_error(Some(RpcId::Num(4)), &err);
        let error = response.error.expect("unclassified error");
        assert_eq!(error.code, crate::error::INVALID_PARAMS);
        assert_eq!(error.message, err.to_string());
        assert!(
            error.data.is_none(),
            "unclassified errors carry no data payload"
        );
    }

    #[test]
    fn mob_call_error_preserves_provider_auth_session_data() {
        let session_error = meerkat_core::SessionError::provider_auth_failure(
            meerkat_core::service::SessionProviderAuthFailure {
                kind: meerkat_core::AuthErrorKind::InteractiveLoginRequired,
                provider: meerkat_core::Provider::OpenAI,
                realm_id: Some(meerkat_core::RealmId::parse("global").unwrap()),
                binding_id: Some(meerkat_core::BindingId::parse("openai").unwrap()),
            },
        );
        let err = MobError::SessionError(session_error);

        let response = mob_call_error(Some(RpcId::Num(5)), &err);
        let error = response.error.expect("provider auth spawn error");
        assert_eq!(error.code, crate::error::INVALID_PARAMS);
        let data = error.data.expect("typed provider auth data");
        assert_eq!(data["cause"], "provider_auth");
        assert_eq!(data["kind"], "interactive_login_required");
        assert_eq!(data["provider"], "openai");
        assert_eq!(data["realm_id"], "global");
        assert_eq!(data["binding_id"], "openai");
    }

    /// The typed refusal of a retired operation owner keeps the code the
    /// internal error it used to be was answered with (`INVALID_PARAMS`)
    /// and the published phrase in its message; only `data` is new, and it
    /// names no one.
    #[test]
    fn mob_call_error_answers_a_retired_operation_owner_with_the_old_code_and_new_data() {
        let before = MobError::Internal("operation owner is retired".to_string());
        let before = mob_call_error(Some(RpcId::Num(6)), &before)
            .error
            .expect("the internal error's answer");
        assert_eq!(before.code, crate::error::INVALID_PARAMS);
        assert!(before.data.is_none());

        let err = MobError::MemberOperationOwnerEnded;
        let error = mob_call_error(Some(RpcId::Num(7)), &err)
            .error
            .expect("the typed refusal's answer");
        assert_eq!(error.code, before.code, "the code is unchanged");
        assert_eq!(error.message, err.to_string());
        assert!(
            error.message.contains("operation owner is retired"),
            "the published phrase stays in the message: {}",
            error.message
        );
        assert_eq!(
            error.data,
            Some(serde_json::json!({
                "kind": "member_operation_owner_ended",
                "retryable": false,
            })),
            "the data is exactly the kind and that a repeat alone does not help"
        );
    }
}
