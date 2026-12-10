//! Controlling-side upcall responder (design-upcalls §3/§4, DEC-U3).
//!
//! A dedicated task, spawned by the mob builder next to the actor, that
//! serves member-originated `MemberOperatorRequest` commands arriving at the
//! supervisor bridge runtime's inbox. Serving order per delivery (§3.5,
//! duplicates included):
//!
//! 1. Machine admission FIRST — `ResolveMemberOperatorAdmission` through the
//!    `MobHandle` verb (a duplicate after `RevokeHost` rejects, never
//!    replays). No authority claim rides the wire (R6).
//! 2. Actor-authorized stale-ledger prune — reclaim only rows whose full
//!    requester residency is absent from the actor's current MobMachine
//!    snapshot. Current Pending and terminal replay rows are never evicted.
//! 3. Durable request begin — atomically insert `Pending` under
//!    `(mob, requester identity, requester host, host binding generation,
//!    member session, requester generation, requester fence, request_id)`
//!    with the typed-operation digest. A terminal row replays
//!    verbatim; a different digest conflicts without execution; a recovered
//!    `Pending` becomes a stable indeterminate terminal and is NEVER
//!    re-executed.
//! 4. Recorded-authority execution — the durable capability-FACTS record
//!    (written by the spec compiler under the spawn transition witness) is
//!    read and RE-MINTED into a sealed context through the generated ladder
//!    (ADJ-15; a persisted context can never be rehydrated). Execution then
//!    re-runs the exact per-op machine admissions the local operator
//!    dispatcher runs.
//! 5. Reply — statuses are minted ONLY through the `host_reply` constructor
//!    seam (this file is bridge-classifier-listed and never names a
//!    `ResponseStatus` variant). Admitted replies stage a one-shot
//!    `DeclaredReplyEndpoint` from machine-recorded
//!    `member_peer_endpoints[identity]` (ADJ-16); rejected unknown-sender
//!    replies stay best-effort on the ingress route (documented limitation).
//!
//! O3 presence-fact discipline (T-F4): for upcall spawns the
//! `tool_access_policy_present` observation fed to the machine is the WIRE
//! fact `requested_tool_access_policy_present` — never derived from the
//! resolved policy — while the resolved policy flows into the spawn spec as
//! an explicit AllowList/DenyList. This is why spawn ops run the handle
//! admission seams directly instead of the JSON-args dispatcher path (which
//! would re-derive presence from the rebuilt args — exactly the laundering
//! the pin forbids).

use std::sync::Arc;

use meerkat_core::agent::{AgentToolDispatcher, CommsRuntime as CoreCommsRuntime};
use meerkat_core::comms::{CommsCommand, PeerId, PeerRoute, SendError};
use meerkat_core::error::ToolError;
use meerkat_core::interaction::{InteractionContent, PeerInputCandidate};
use meerkat_core::service::{MobToolAuthorityContext, MobToolCallerProvenance};
use meerkat_runtime::mob_operator_authority::{
    MobOperatorAuthorityFacts, mint_mob_operator_authority_from_facts,
};
use serde_json::json;
use tokio::sync::oneshot;

use super::bridge_protocol::{
    BridgeCommand, BridgeCommandDecodeError, BridgeMemberOperatorPayload, BridgeRejectionCause,
    BridgeReply, MemberOperatorOp, MemberOperatorOutcome, MemberOperatorReply,
    MemberOperatorSpawnSpec, SUPERVISOR_BRIDGE_INTENT, decode_bridge_command,
};
use super::handle::{MemberOperatorAdmissionRequest, MemberOperatorAdmissionVerdict};
use super::host_reply::HostBridgeReply;
use super::member_upcall::{
    TOOL_FORCE_CANCEL_MEMBER, TOOL_LIST_MEMBERS, TOOL_MEMBER_STATUS, TOOL_MOB_CANCEL_FLOW,
    TOOL_MOB_FLOW_STATUS, TOOL_MOB_LIST_FLOWS, TOOL_MOB_RUN_FLOW, TOOL_RETIRE_MEMBER,
    TOOL_SPAWN_MANY_MEMBERS, TOOL_SPAWN_MEMBER, TOOL_UNWIRE_MEMBERS, TOOL_WIRE_MEMBERS,
    UpcallToolOutcome,
};
use super::tools::{
    MobOperatorToolDispatcher, mob_error_to_tool_error, mob_spawn_many_failure_entry,
};
use super::{
    MobHandle, SpawnMemberAdmission, SpawnMemberAdmissionObservations, SpawnMemberSpec,
    SpawnToolAdmission,
};
use crate::MobError;
use crate::ids::AgentIdentity;
use crate::machines::mob_machine as mob_dsl;
use crate::store::{
    MobMemberOperatorAuthorityRecord, MobMemberOperatorRequestBegin, MobMemberOperatorRequestKey,
    MobMemberOperatorRequestRecord, MobMemberOperatorRequestState, MobMemberWorkOrderGrantRecord,
    MobRuntimeMetadataStore, MobStoreError, member_operator_op_digest,
};

// ---------------------------------------------------------------------------
// ADJ-14 — MemberOperatorRejectKind → wire cause mapping
// ---------------------------------------------------------------------------

/// The frozen wire cause vocabulary has no member-operator-specific reject;
/// the machine kind rides the reason string verbatim. `ScopeDenied` is
/// deliberately NOT used (phase-5 principal-lane vocabulary).
pub(crate) fn map_member_operator_reject_kind(
    kind: mob_dsl::MemberOperatorRejectKind,
) -> BridgeRejectionCause {
    match kind {
        mob_dsl::MemberOperatorRejectKind::UnknownIdentity
        | mob_dsl::MemberOperatorRejectKind::SenderKeyMismatch => {
            BridgeRejectionCause::SenderMismatch
        }
        mob_dsl::MemberOperatorRejectKind::StaleGeneration
        | mob_dsl::MemberOperatorRejectKind::StaleFence
        | mob_dsl::MemberOperatorRejectKind::StaleSession
        | mob_dsl::MemberOperatorRejectKind::StaleHost
        | mob_dsl::MemberOperatorRejectKind::StaleHostBindingGeneration => {
            BridgeRejectionCause::StaleFence
        }
        mob_dsl::MemberOperatorRejectKind::NoPlacement => BridgeRejectionCause::Unavailable,
        mob_dsl::MemberOperatorRejectKind::HostRevoked => BridgeRejectionCause::NotBound,
    }
}

/// Reason string carrying the machine kind name verbatim (T-16 pin).
pub(crate) fn member_operator_reject_reason(kind: mob_dsl::MemberOperatorRejectKind) -> String {
    format!("member operator admission rejected: {kind:?}")
}

// ---------------------------------------------------------------------------
// Durable request/reply protocol
// ---------------------------------------------------------------------------

// ---------------------------------------------------------------------------
// Serve pipeline (§3.5 order) over narrow seams
// ---------------------------------------------------------------------------

/// Fault classes on the execution seam. Once Pending exists, even a
/// pre-effect failure is terminalized rather than deleting the request key.
#[derive(Debug)]
pub(crate) enum UpcallExecuteError {
    /// The generated authority ladder rejected the facts re-mint.
    AuthorityRemint(String),
}

/// Narrow seams the serve pipeline runs over. Production wires the
/// `MobHandle` + metadata store ([`MobUpcallSeams`]); unit rows use spies to
/// pin admission-before-authority and durable replay semantics (T-6..T-9).
#[async_trait::async_trait]
pub(crate) trait UpcallServeSeams: Send + Sync {
    /// Machine admission (`ResolveMemberOperatorAdmission` via the actor).
    async fn admit(
        &self,
        request: &MemberOperatorAdmissionRequest,
    ) -> Result<MemberOperatorAdmissionVerdict, MobError>;

    /// Actor-authorized stale-ledger reclamation. Runs only after machine
    /// admission and before durable begin, so superseded incarnations free
    /// global capacity while current Pending/terminal replay rows survive.
    async fn prune_stale_requests(&self) -> Result<u64, MobError>;

    /// Read the durable operator-authority FACTS record for an ADMITTED
    /// identity.
    async fn load_authority_record(
        &self,
        agent_identity: &AgentIdentity,
        requester_generation: u64,
    ) -> Result<Option<MobMemberOperatorAuthorityRecord>, MobStoreError>;

    /// Atomically persist Pending before execution, or return the existing
    /// durable row for replay/conflict/recovery handling.
    async fn begin_request(
        &self,
        record: &MobMemberOperatorRequestRecord,
    ) -> Result<MobMemberOperatorRequestBegin, MobStoreError>;

    /// Immutable Pending -> Terminal CAS.
    async fn terminalize_request(
        &self,
        expected: &MobMemberOperatorRequestRecord,
        record: &MobMemberOperatorRequestRecord,
    ) -> Result<bool, MobStoreError>;

    /// Reload after a CAS race so the durable winner is the only reply sent.
    async fn load_request(
        &self,
        record: &MobMemberOperatorRequestRecord,
    ) -> Result<Option<MobMemberOperatorRequestRecord>, MobStoreError>;

    /// Re-mint sealed authority from the record and execute the op through
    /// the same per-op machine admissions the local dispatcher runs.
    async fn execute(
        &self,
        pending: &MobMemberOperatorRequestRecord,
        record: &MobMemberOperatorAuthorityRecord,
        request_id: &str,
        op: MemberOperatorOp,
    ) -> Result<UpcallToolOutcome, UpcallExecuteError>;

    /// Read the work order grant of an ADMITTED identity: the fact that its
    /// placed spawn of this generation recorded the work order tools. It is
    /// no operator authority, and the operator authority record is no work
    /// order grant.
    ///
    /// The provided answer is "no grant": seams that do not serve work
    /// orders refuse every work order request.
    async fn load_work_order_grant(
        &self,
        agent_identity: &AgentIdentity,
        requester_generation: u64,
    ) -> Result<Option<MobMemberWorkOrderGrantRecord>, MobStoreError> {
        let _ = (agent_identity, requester_generation);
        Ok(None)
    }

    /// Run one work order request as the ADMITTED requester in its seat:
    /// the mob's WorkGraph service bound to the member the machine admitted
    /// (its identity and generation from the admitted request key, never
    /// from the request's arguments), and the order tool's own handler.
    ///
    /// The provided answer refuses: seams that do not serve work orders run
    /// nothing.
    async fn execute_work_order(
        &self,
        request: &MobMemberOperatorRequestKey,
        op: MemberOperatorOp,
    ) -> UpcallToolOutcome {
        let _ = (request, op);
        UpcallToolOutcome::from_tool_error(&ToolError::execution_failed(
            "work order requests are not served here",
        ))
    }
}

fn rejected_reply(
    request_id: &str,
    cause: BridgeRejectionCause,
    reason: String,
) -> MemberOperatorReply {
    MemberOperatorReply {
        request_id: request_id.to_string(),
        outcome: MemberOperatorOutcome::Rejected { cause, reason },
    }
}

fn completed_reply(
    request_id: &str,
    outcome: &UpcallToolOutcome,
) -> Result<MemberOperatorReply, MobStoreError> {
    let result_value = serde_json::to_value(outcome).map_err(|error| {
        MobStoreError::Serialization(format!(
            "upcall outcome envelope serialization failed: {error}"
        ))
    })?;
    Ok(MemberOperatorReply {
        request_id: request_id.to_string(),
        outcome: MemberOperatorOutcome::Completed {
            result: super::bridge_protocol::WireOpaqueJson::from_value(&result_value),
        },
    })
}

/// Preserve the actor's typed mob error family across the member-upcall tool
/// envelope. The member side reconstructs `ExecutionFailedWithData`, so a
/// stale execution fence is machine-readable (`STALE_FENCE`) rather than only
/// discoverable by parsing the human message.
fn member_operator_execution_error_outcome(error: MobError) -> UpcallToolOutcome {
    let message = error.to_string();
    let tool_error = match error.wire_detail() {
        Some(detail) => match detail.detail_value() {
            Ok(details) => ToolError::execution_failed_with_data(
                message,
                json!({
                    "code": detail.code(),
                    "details": details,
                }),
            ),
            Err(_) => ToolError::execution_failed(message),
        },
        None => ToolError::execution_failed(message),
    };
    UpcallToolOutcome::from_tool_error(&tool_error)
}

async fn terminalize_or_load_winner(
    seams: &dyn UpcallServeSeams,
    pending: &MobMemberOperatorRequestRecord,
    reply: MemberOperatorReply,
) -> Result<MemberOperatorReply, MobStoreError> {
    let terminal = pending.terminal(reply.clone())?;
    if seams.terminalize_request(pending, &terminal).await? {
        return Ok(reply);
    }
    let Some(winner) = seams.load_request(pending).await? else {
        return Err(MobStoreError::CasConflict(format!(
            "member operator request '{}' disappeared during terminal persistence",
            pending.request_id
        )));
    };
    if winner.op_digest != pending.op_digest {
        return Err(MobStoreError::Internal(format!(
            "member operator request '{}' changed operation digest during terminal persistence",
            pending.request_id
        )));
    }
    winner.terminal_reply().cloned().ok_or_else(|| {
        MobStoreError::CasConflict(format!(
            "member operator request '{}' remained pending after terminal CAS loss",
            pending.request_id
        ))
    })
}

fn volatile_begin_failure_reply(request_id: &str, error: &MobStoreError) -> MemberOperatorReply {
    rejected_reply(
        request_id,
        BridgeRejectionCause::Unavailable,
        format!(
            "member operator pending begin persistence failed before execution; no effect was run and retry is safe: {error}"
        ),
    )
}

fn volatile_post_pending_persistence_failure_reply(
    request_id: &str,
    context: &str,
    error: &MobStoreError,
) -> MemberOperatorReply {
    rejected_reply(
        request_id,
        BridgeRejectionCause::Unavailable,
        format!(
            "member operator {context} persistence failed; the operation will not be re-executed: {error}"
        ),
    )
}

async fn terminalize_indeterminate(
    seams: &dyn UpcallServeSeams,
    pending: &MobMemberOperatorRequestRecord,
) -> Result<MemberOperatorReply, MobStoreError> {
    let reply = completed_reply(
        &pending.request_id,
        &UpcallToolOutcome::indeterminate(pending.op_digest.clone()),
    )?;
    terminalize_or_load_winner(seams, pending, reply).await
}

/// Serve one work order request of an ADMITTED requester (the machine
/// admission ran first, as for every delivery).
///
/// The order is: the work order grant, then the order tool. No row of the
/// member operator request ledger is read or written: a read is made again
/// when it is asked again, and a write is made exactly once by the order's
/// own input key, which the order service stores with the step it commits.
/// So a repeat of a write (the same request delivered twice, or a new
/// request with the same key after a lost reply) is answered the first
/// receipt as a replay by the order service itself.
///
/// A requester without the grant is refused here, whatever operator
/// authority its spawn recorded.
async fn serve_member_work_order_request(
    seams: &dyn UpcallServeSeams,
    payload: &BridgeMemberOperatorPayload,
    request_key: &MobMemberOperatorRequestKey,
    requester: &AgentIdentity,
) -> MemberOperatorReply {
    match seams
        .load_work_order_grant(requester, payload.requester_generation)
        .await
    {
        Ok(Some(_grant)) => {}
        Ok(None) => {
            return rejected_reply(
                &payload.request_id,
                BridgeRejectionCause::Unsupported,
                format!("member '{requester}' was given no work order tools at its placement"),
            );
        }
        Err(error) => {
            return rejected_reply(
                &payload.request_id,
                BridgeRejectionCause::Unavailable,
                format!("work order grant read failed: {error}"),
            );
        }
    }
    let outcome = seams
        .execute_work_order(request_key, payload.op.clone())
        .await;
    completed_reply(&payload.request_id, &outcome).unwrap_or_else(|error| {
        rejected_reply(
            &payload.request_id,
            BridgeRejectionCause::Internal,
            format!("work order reply serialization failed: {error}"),
        )
    })
}

/// Serve one delivered `MemberOperatorRequest` (§3.5 order: machine
/// admission FIRST on every delivery, then actor-authorized stale-row prune,
/// generation-pinned durable begin, and recorded-authority execution).
pub(crate) async fn serve_member_operator_request(
    seams: &dyn UpcallServeSeams,
    payload: &BridgeMemberOperatorPayload,
    sender_peer_id: PeerId,
) -> MemberOperatorReply {
    let request_key = MobMemberOperatorRequestKey::new(
        payload.agent_identity.clone(),
        payload.requester_generation,
        payload.requester_fence_token,
        payload.requester_host_id.clone(),
        payload.requester_host_binding_generation,
        payload.requester_member_session_id.clone(),
        payload.request_id.clone(),
    );
    let requester = AgentIdentity::from(request_key.agent_identity.as_str());
    let admission_request = MemberOperatorAdmissionRequest {
        request_key: request_key.clone(),
        sender_peer_id,
    };

    let verdict = match seams.admit(&admission_request).await {
        Ok(verdict) => verdict,
        Err(error) => {
            return rejected_reply(
                &payload.request_id,
                BridgeRejectionCause::Unavailable,
                format!("member operator admission unavailable: {error}"),
            );
        }
    };
    if let MemberOperatorAdmissionVerdict::Rejected(kind) = verdict {
        return rejected_reply(
            &payload.request_id,
            map_member_operator_reject_kind(kind),
            member_operator_reject_reason(kind),
        );
    }

    // The family branch, before anything of the operator family is read: a
    // work order request stands on the work order grant and never on the
    // operator authority record, and it takes no row of the request ledger.
    if super::member_work_order_upcall::work_order_call_of_op(&payload.op).is_some() {
        return serve_member_work_order_request(seams, payload, &request_key, &requester).await;
    }

    if let Err(error) = seams.prune_stale_requests().await {
        return rejected_reply(
            &payload.request_id,
            BridgeRejectionCause::Unavailable,
            format!("member operator stale-ledger pruning failed before durable begin: {error}"),
        );
    }

    let authority_record = match seams
        .load_authority_record(&requester, payload.requester_generation)
        .await
    {
        Ok(Some(record)) => record,
        Ok(None) => {
            return rejected_reply(
                &payload.request_id,
                BridgeRejectionCause::Unavailable,
                format!(
                    "no recorded operator authority for '{requester}' \
                     (retryable: the spawn-generation record may not have landed)"
                ),
            );
        }
        Err(error) => {
            return rejected_reply(
                &payload.request_id,
                BridgeRejectionCause::Unavailable,
                format!("operator authority record read failed: {error}"),
            );
        }
    };

    let op_digest = match member_operator_op_digest(&payload.op) {
        Ok(digest) => digest,
        Err(error) => {
            return rejected_reply(
                &payload.request_id,
                BridgeRejectionCause::Internal,
                format!("member operator operation digest failed: {error}"),
            );
        }
    };
    let pending = MobMemberOperatorRequestRecord::pending(request_key, op_digest.clone());
    match seams.begin_request(&pending).await {
        Ok(MobMemberOperatorRequestBegin::Started) => {}
        Ok(MobMemberOperatorRequestBegin::Existing(existing)) => {
            if existing.op_digest != op_digest {
                let reply = completed_reply(
                    &payload.request_id,
                    &UpcallToolOutcome::request_conflict(existing.op_digest, op_digest),
                )
                .unwrap_or_else(|error| {
                    rejected_reply(
                        &payload.request_id,
                        BridgeRejectionCause::Internal,
                        format!("request-conflict reply serialization failed: {error}"),
                    )
                });
                return reply;
            }
            if let Some(reply) = existing.terminal_reply() {
                return reply.clone();
            }
            let reply = match terminalize_indeterminate(seams, &existing).await {
                Ok(reply) => reply,
                Err(error) => volatile_post_pending_persistence_failure_reply(
                    &payload.request_id,
                    "indeterminate terminal",
                    &error,
                ),
            };
            return reply;
        }
        Err(error) => {
            return volatile_begin_failure_reply(&payload.request_id, &error);
        }
    }

    let outcome = match seams
        .execute(
            &pending,
            &authority_record,
            &payload.request_id,
            payload.op.clone(),
        )
        .await
    {
        Ok(outcome) => outcome,
        Err(UpcallExecuteError::AuthorityRemint(detail)) => {
            let reply = rejected_reply(
                &payload.request_id,
                BridgeRejectionCause::Internal,
                format!("operator authority re-mint failed: {detail}"),
            );
            let reply = match terminalize_or_load_winner(seams, &pending, reply).await {
                Ok(reply) => reply,
                Err(error) => volatile_post_pending_persistence_failure_reply(
                    &payload.request_id,
                    "authority-failure terminal",
                    &error,
                ),
            };
            return reply;
        }
    };

    let reply = match completed_reply(&payload.request_id, &outcome) {
        Ok(reply) => reply,
        Err(error) => {
            let reply = match terminalize_indeterminate(seams, &pending).await {
                Ok(reply) => reply,
                Err(persistence_error) => volatile_post_pending_persistence_failure_reply(
                    &payload.request_id,
                    "serialization-failure indeterminate terminal",
                    &MobStoreError::Internal(format!(
                        "{error}; indeterminate persistence also failed: {persistence_error}"
                    )),
                ),
            };
            return reply;
        }
    };
    match terminalize_or_load_winner(seams, &pending, reply).await {
        Ok(reply) => reply,
        // Do not attempt a second CAS after an effect's success terminal
        // failed to persist. Leaving the durable row Pending is the crash
        // marker; this delivery returns non-success, and only a subsequent
        // delivery may convert the recovered Pending to indeterminate.
        Err(error) => volatile_post_pending_persistence_failure_reply(
            &payload.request_id,
            "post-effect terminal",
            &error,
        ),
    }
}

// ---------------------------------------------------------------------------
// Production seams — MobHandle + metadata store
// ---------------------------------------------------------------------------

/// What the controlling host serves a placed member's work order requests
/// with: the mob's WorkGraph service, in the mob's scope and bound to
/// nobody, and the answers the mob installs on every member service it
/// binds. Each request binds the service anew to the member the machine
/// admitted.
#[derive(Clone)]
pub(crate) struct PlacedMemberWorkOrders {
    pub(crate) service: meerkat::WorkGraphService,
    pub(crate) facts: Arc<dyn meerkat::WorkOrderHostFacts>,
}

pub(crate) struct MobUpcallSeams {
    handle: MobHandle,
    metadata_store: Arc<dyn MobRuntimeMetadataStore>,
    /// `None` where the mob has no WorkGraph service: no work order request
    /// can then be served, whatever a member's spawn recorded.
    work_orders: Option<PlacedMemberWorkOrders>,
    #[cfg(test)]
    projection_post_validation_gate: Option<ProjectionPostValidationGate>,
}

/// Deterministic test seam placed after a read-only projection has captured
/// its result and immediately before the final actor-linearized fence check.
#[cfg(test)]
#[derive(Clone)]
pub(crate) struct ProjectionPostValidationGate {
    pub(crate) projection_captured: Arc<tokio::sync::Notify>,
    pub(crate) release_validation: Arc<tokio::sync::Notify>,
}

impl MobUpcallSeams {
    pub(crate) fn new(handle: MobHandle, metadata_store: Arc<dyn MobRuntimeMetadataStore>) -> Self {
        // §15.2 lane separation (phase 5, DEC-P5E-8/12): the upcall executor
        // is the agent authority lane end-to-end — its admission is the
        // machine ladder + the SAME MobOperatorToolDispatcher agent gates,
        // never principal ControlScope grants. Binding agent_lane() here
        // keeps chokepoint (a) from consulting grants for upcall-driven
        // commands (T-LS1/T-LS3), and guards the invisible-in-v1 failure
        // where a forgotten rebind would run upcalls as Owner (T-LS4).
        let handle =
            handle.with_command_authority(crate::control_policy::CommandAuthority::agent_lane());
        Self {
            handle,
            metadata_store,
            work_orders: None,
            #[cfg(test)]
            projection_post_validation_gate: None,
        }
    }

    /// Serve work order requests with `work_orders`: the mob's WorkGraph
    /// service and the answers the mob installs on member services.
    pub(crate) fn with_placed_member_work_orders(
        mut self,
        work_orders: Option<PlacedMemberWorkOrders>,
    ) -> Self {
        self.work_orders = work_orders;
        self
    }

    #[cfg(test)]
    pub(crate) fn with_projection_post_validation_gate(
        mut self,
        gate: ProjectionPostValidationGate,
    ) -> Self {
        self.projection_post_validation_gate = Some(gate);
        self
    }

    /// Execute one non-spawn op through the SAME `MobOperatorToolDispatcher`
    /// (same entry gates, same machine-composed verdicts, same provenance
    /// recording) under the re-minted context.
    async fn execute_via_dispatcher(
        &self,
        context: MobToolAuthorityContext,
        requester: &AgentIdentity,
        flow_provision_bound: Option<&super::MemberOperatorAuthorityCeiling>,
        request_id: &str,
        op: MemberOperatorOp,
    ) -> UpcallToolOutcome {
        let requires_final_fence_validation =
            member_operator_projection_requires_final_fence_validation(&op);
        let (tool_name, args) = match dispatcher_call_payload(&op) {
            Ok(pair) => pair,
            Err(error) => return UpcallToolOutcome::from_tool_error(&error),
        };
        let raw = match serde_json::value::RawValue::from_string(args.to_string()) {
            Ok(raw) => raw,
            Err(error) => {
                return UpcallToolOutcome::from_tool_error(&ToolError::execution_failed(format!(
                    "tool '{tool_name}' args serialization failed: {error}"
                )));
            }
        };
        let call = meerkat_core::types::ToolCallView {
            id: request_id,
            name: tool_name,
            args: &raw,
        };
        // A member-initiated flow run provisions members bounded like the
        // member's own spawns. The host's member tool audience is asked
        // about the call as about the requesting member's own.
        let dispatcher = MobOperatorToolDispatcher::new(self.handle.clone(), true, context)
            .with_flow_provision_bound(flow_provision_bound.cloned())
            .with_placed_requester(requester.clone());
        let outcome = match dispatcher.dispatch(call).await {
            Ok(outcome) => UpcallToolOutcome::from_tool_result(&outcome.result),
            Err(error) => UpcallToolOutcome::from_tool_error(&error),
        };
        if requires_final_fence_validation && matches!(&outcome, UpcallToolOutcome::Ok { .. }) {
            // ListMembers/ListFlows are projection-only and MemberStatus
            // finishes with watch/runtime projections after its actor query.
            // Their response therefore needs a second actor turn: the first
            // validation may have linearized before a concurrent host-binding
            // promotion, while the projection observed state after it. This
            // check happens only for read-only operations; post-validating a
            // mutator could report stale after its effect already committed.
            #[cfg(test)]
            if let Some(gate) = &self.projection_post_validation_gate {
                gate.projection_captured.notify_one();
                gate.release_validation.notified().await;
            }
            if let Err(error) = self.handle.validate_command_authority().await {
                return member_operator_execution_error_outcome(error);
            }
        }
        outcome
    }

    async fn execute_spawn_member(
        &self,
        context: &MobToolAuthorityContext,
        requester: &AgentIdentity,
        bound: Option<&super::MemberOperatorAuthorityCeiling>,
        spec: MemberOperatorSpawnSpec,
    ) -> UpcallToolOutcome {
        match self.spawn_one(context, requester, bound, spec).await {
            Ok(value) => UpcallToolOutcome::Ok {
                content: value.to_string(),
                is_error: false,
                settlement_failures: Vec::new(),
            },
            Err(error) => UpcallToolOutcome::from_tool_error(&error),
        }
    }

    async fn execute_spawn_many(
        &self,
        context: &MobToolAuthorityContext,
        requester: &AgentIdentity,
        bound: Option<&super::MemberOperatorAuthorityCeiling>,
        specs: Vec<MemberOperatorSpawnSpec>,
    ) -> UpcallToolOutcome {
        match self.spawn_many(context, requester, bound, specs).await {
            Ok(value) => UpcallToolOutcome::Ok {
                content: value.to_string(),
                is_error: false,
                settlement_failures: Vec::new(),
            },
            Err(error) => UpcallToolOutcome::from_tool_error(&error),
        }
    }

    /// Coarse spawn-tool gate (machine-composed disjunction; the local
    /// dispatcher's `ensure_spawn_tool_scope` twin).
    async fn ensure_spawn_tool_scope(
        &self,
        context: &MobToolAuthorityContext,
        tool_name: &str,
    ) -> Result<(), ToolError> {
        let mob_id = self.handle.mob_id().as_str();
        let incarnation = self.handle.incarnation();
        let admission = self
            .handle
            .resolve_spawn_tool_admission(
                context.can_manage_mob(mob_id, incarnation),
                context.spawn_profile_scope_present(mob_id, incarnation),
            )
            .await
            .map_err(|error| {
                ToolError::execution_failed(format!(
                    "tool '{tool_name}' spawn-tool admission failed: {error}"
                ))
            })?;
        match admission {
            SpawnToolAdmission::Allowed => Ok(()),
            SpawnToolAdmission::Denied => Err(ToolError::access_denied(tool_name)),
        }
    }

    /// Per-spec machine admission with the WIRE presence facts (T-F4: the
    /// presence bit is `requested_tool_access_policy_present`, never derived
    /// from the resolved policy; args this surface structurally excludes —
    /// backend, resume aliases — stay `false`).
    async fn ensure_spawn_member_scope(
        &self,
        context: &MobToolAuthorityContext,
        tool_name: &str,
        spec: &MemberOperatorSpawnSpec,
    ) -> Result<(), ToolError> {
        let mob_id = self.handle.mob_id().as_str();
        let incarnation = self.handle.incarnation();
        let observations = SpawnMemberAdmissionObservations {
            manage_scope_present: context.can_manage_mob(mob_id, incarnation),
            profile_scope_contains: context.spawn_profile_scope_contains(
                mob_id,
                incarnation,
                &spec.profile,
            ),
            runtime_mode_present: spec.runtime_mode.is_some(),
            launch_mode_present: spec.launch_mode.is_some(),
            tool_access_policy_present: spec.requested_tool_access_policy_present,
            ..SpawnMemberAdmissionObservations::default()
        };
        let admission = self
            .handle
            .resolve_spawn_member_admission(observations)
            .await
            .map_err(|error| {
                ToolError::execution_failed(format!(
                    "tool '{tool_name}' spawn-member admission failed: {error}"
                ))
            })?;
        match admission {
            SpawnMemberAdmission::Allowed => Ok(()),
            SpawnMemberAdmission::Denied => Err(ToolError::access_denied(tool_name)),
        }
    }

    async fn spawn_one(
        &self,
        context: &MobToolAuthorityContext,
        requester: &AgentIdentity,
        bound: Option<&super::MemberOperatorAuthorityCeiling>,
        spec: MemberOperatorSpawnSpec,
    ) -> Result<serde_json::Value, ToolError> {
        let tool_name = TOOL_SPAWN_MEMBER;
        self.ensure_spawn_tool_scope(context, tool_name).await?;
        self.ensure_spawn_member_scope(context, tool_name, &spec)
            .await?;
        let mut domain_spec = self
            .domain_spawn_spec(tool_name, requester, bound, spec)?
            .with_creation_source(self.capture_creation_source(requester).await);
        self.mark_hidden_fork_source(requester, &mut domain_spec)
            .await;
        let result = self
            .handle
            .spawn_spec(domain_spec)
            .await
            .map_err(|error| mob_error_to_tool_error(tool_name, error))?;
        self.record_provenance(tool_name, context).await;
        Ok(self.spawn_result_payload(&result.agent_identity))
    }

    async fn spawn_many(
        &self,
        context: &MobToolAuthorityContext,
        requester: &AgentIdentity,
        bound: Option<&super::MemberOperatorAuthorityCeiling>,
        specs: Vec<MemberOperatorSpawnSpec>,
    ) -> Result<serde_json::Value, ToolError> {
        let tool_name = TOOL_SPAWN_MANY_MEMBERS;
        self.ensure_spawn_tool_scope(context, tool_name).await?;
        for spec in &specs {
            self.ensure_spawn_member_scope(context, tool_name, spec)
                .await?;
        }
        let creation_source = self.capture_creation_source(requester).await;
        let mut domain_specs = specs
            .into_iter()
            .map(|spec| {
                self.domain_spawn_spec(tool_name, requester, bound, spec)
                    .map(|spec| spec.with_creation_source(creation_source.clone()))
            })
            .collect::<Result<Vec<_>, _>>()?;
        for spec in &mut domain_specs {
            self.mark_hidden_fork_source(requester, spec).await;
        }
        let results = self
            .handle
            .spawn_many(domain_specs)
            .await
            .map_err(|error| mob_error_to_tool_error(tool_name, error))?
            .into_iter()
            .map(|result| match result {
                Ok(spawn_result) => {
                    let identity = spawn_result.agent_identity.to_string();
                    json!(meerkat_contracts::MobSpawnManyResultEntry::spawned(
                        identity,
                        self.member_ref_payload(&spawn_result.agent_identity),
                    ))
                }
                Err(error) => json!(mob_spawn_many_failure_entry(&error)),
            })
            .collect::<Vec<_>>();
        self.record_provenance(tool_name, context).await;
        Ok(json!({ "results": results }))
    }

    /// Mark `spec` when its launch forks a member the host's member tool
    /// audience hides from the requesting member: the mob then answers the
    /// fork as a fork of a name it does not hold (the local dispatcher's
    /// `mark_hidden_fork_source` twin; the audience is asked about the
    /// placed member whose request this is).
    async fn mark_hidden_fork_source(&self, requester: &AgentIdentity, spec: &mut SpawnMemberSpec) {
        spec.fork_source_answered_absent = self
            .handle
            .fork_source_answered_absent(Some(requester), &spec.launch_mode)
            .await;
    }

    async fn capture_creation_source(
        &self,
        requester: &AgentIdentity,
    ) -> crate::MemberCreationSourceWitness {
        // The requester was validated by the exact generated upcall fence.
        // Its current session still has to agree with persisted source facts.
        let result = async {
            let entry = self.handle.get_member(requester).await.ok().flatten()?;
            let session_id = entry.bridge_session_id()?;
            self.handle
                .capture_member_creation_source(session_id)
                .await
                .ok()
        }
        .await;
        result.unwrap_or_else(crate::MemberCreationSourceWitness::unavailable)
    }

    /// Wire spawn spec -> domain spec. Placement defaults to the REQUESTER's
    /// machine-recorded placement (§7.3: an upcall spawn without explicit
    /// placement lands on the requesting member's host). The child carries
    /// the requester's recorded ceiling as the upper bound of its own.
    fn domain_spawn_spec(
        &self,
        tool_name: &str,
        requester: &AgentIdentity,
        bound: Option<&super::MemberOperatorAuthorityCeiling>,
        spec: MemberOperatorSpawnSpec,
    ) -> Result<SpawnMemberSpec, ToolError> {
        let placement = match spec.placement {
            Some(host) => mob_dsl::HostId(host),
            None => self.requester_placement(requester).ok_or_else(|| {
                ToolError::execution_failed(format!(
                    "tool '{tool_name}' failed: requester '{requester}' has no \
                     machine-recorded placement to default onto"
                ))
            })?,
        };
        let mut out = SpawnMemberSpec::new(spec.profile.clone(), spec.member_id.as_str())
            .with_creation_source(crate::MemberCreationSourceWitness::unavailable());
        out.initial_message = spec.initial_message;
        out.runtime_mode = spec.runtime_mode.map(domain_runtime_mode);
        if let Some(launch) = spec.launch_mode {
            out.launch_mode = domain_launch_mode(tool_name, launch)?;
        }
        if let Some(policy) = spec.resolved_tool_access_policy {
            // Explicit AllowList/DenyList, untouched — `Inherit` is
            // structurally absent on this wire (O3).
            out.tool_access_policy = Some(domain_tool_access_policy(policy));
        }
        if let Some(auto_wire) = spec.auto_wire_parent {
            out.auto_wire_parent = auto_wire;
        }
        out.placement = Some(placement);
        out.inherited_operator_authority_bound = bound.cloned();
        Ok(out)
    }

    /// The requester's machine-recorded placement (read-only watch
    /// projection of the actor-owned MobMachine state).
    fn requester_placement(&self, requester: &AgentIdentity) -> Option<mob_dsl::HostId> {
        let state = self.handle.machine_state_watch_rx.borrow();
        state
            .member_placement
            .get(&mob_dsl::AgentIdentity::from(requester.as_str()))
            .cloned()
    }

    fn member_ref_payload(&self, identity: &AgentIdentity) -> meerkat_contracts::WireMemberRef {
        meerkat_contracts::WireMemberRef::encode(self.handle.mob_id().as_str(), identity.as_str())
    }

    fn spawn_result_payload(&self, identity: &AgentIdentity) -> serde_json::Value {
        json!({
            "agent_identity": identity,
            "member_ref": self.member_ref_payload(identity),
        })
    }

    async fn record_provenance(&self, tool_name: &str, context: &MobToolAuthorityContext) {
        if let Err(error) = self
            .handle
            .record_operator_action_provenance(tool_name, context)
            .await
        {
            tracing::warn!(
                tool_name,
                mob_id = %self.handle.mob_id(),
                error = %error,
                "upcall responder: operator provenance projection append failed"
            );
        }
    }
}

#[async_trait::async_trait]
impl UpcallServeSeams for MobUpcallSeams {
    async fn admit(
        &self,
        request: &MemberOperatorAdmissionRequest,
    ) -> Result<MemberOperatorAdmissionVerdict, MobError> {
        self.handle.resolve_member_operator_admission(request).await
    }

    async fn prune_stale_requests(&self) -> Result<u64, MobError> {
        self.handle.prune_stale_member_operator_requests().await
    }

    async fn load_authority_record(
        &self,
        agent_identity: &AgentIdentity,
        requester_generation: u64,
    ) -> Result<Option<MobMemberOperatorAuthorityRecord>, MobStoreError> {
        // Read ONLY the signed, machine-admitted generation from the canonical
        // COMMITTED placed-spawn carrier.  Pending attempts are cleanup-only
        // and must never project member-operator authority; the legacy
        // per-member authority table is deliberately not consulted here.
        self.metadata_store
            .load_committed_placed_member_operator_authority(
                self.handle.mob_id(),
                agent_identity.as_str(),
                requester_generation,
            )
            .await
    }

    async fn begin_request(
        &self,
        record: &MobMemberOperatorRequestRecord,
    ) -> Result<MobMemberOperatorRequestBegin, MobStoreError> {
        self.metadata_store
            .begin_member_operator_request(self.handle.mob_id(), record)
            .await
    }

    async fn terminalize_request(
        &self,
        expected: &MobMemberOperatorRequestRecord,
        record: &MobMemberOperatorRequestRecord,
    ) -> Result<bool, MobStoreError> {
        self.metadata_store
            .compare_and_put_member_operator_request(self.handle.mob_id(), expected, record)
            .await
    }

    async fn load_request(
        &self,
        record: &MobMemberOperatorRequestRecord,
    ) -> Result<Option<MobMemberOperatorRequestRecord>, MobStoreError> {
        self.metadata_store
            .load_member_operator_request(self.handle.mob_id(), &record.key())
            .await
    }

    async fn execute(
        &self,
        pending: &MobMemberOperatorRequestRecord,
        record: &MobMemberOperatorAuthorityRecord,
        request_id: &str,
        op: MemberOperatorOp,
    ) -> Result<UpcallToolOutcome, UpcallExecuteError> {
        // ADJ-15: the record stores capability FACTS; every read re-mints a
        // sealed context through the generated ladder. Caller provenance
        // names the member; the audit invocation id is the upcall
        // request_id.
        let requester = AgentIdentity::from(pending.agent_identity.as_str());
        let fenced_handle = self.handle.clone().with_command_authority(
            crate::control_policy::CommandAuthority::remote_member_operator(
                crate::control_policy::MemberOperatorExecutionFence {
                    agent_identity: pending.agent_identity.clone(),
                    host_id: pending.host_id.clone(),
                    host_binding_generation: pending.host_binding_generation,
                    requester_member_session_id: pending.member_session_id.clone(),
                    generation: pending.generation,
                    fence_token: pending.fence_token,
                },
            ),
        );
        let fenced = Self {
            handle: fenced_handle,
            metadata_store: Arc::clone(&self.metadata_store),
            work_orders: self.work_orders.clone(),
            #[cfg(test)]
            projection_post_validation_gate: self.projection_post_validation_gate.clone(),
        };
        // Pending persistence is not execution authority. Enter the actor once
        // with the exact fenced handle before ANY operation, including the
        // projection-only list verbs that otherwise read immutable/watch
        // surfaces without sending a command. Every later mutating actor
        // command carries the same fence and revalidates again at its own turn.
        if let Err(error) = fenced.handle.validate_command_authority().await {
            return Ok(member_operator_execution_error_outcome(error));
        }
        let facts = MobOperatorAuthorityFacts {
            can_create_mobs: record.can_create_mobs,
            can_mutate_profiles: record.can_mutate_profiles,
            managed_mob_scope: record.managed_mob_scope.clone(),
            spawn_profile_scope: record.spawn_profile_scope.clone(),
        };
        let provenance = MobToolCallerProvenance::default()
            .with_mob_id(fenced.handle.mob_id().as_str())
            .with_member_id(requester.as_str());
        // The record is this mob's own: its scope binds to the incarnation
        // of the mob that holds it, never to a later mob under the same id.
        let context = mint_mob_operator_authority_from_facts(
            &facts,
            fenced.handle.mob_id().as_str(),
            fenced.handle.live_incarnation(),
            provenance,
            request_id,
        )
        .map_err(UpcallExecuteError::AuthorityRemint)?;

        // A member's own spawns are bounded by the authority recorded for
        // it: a narrowed member cannot hand a child more than it holds.
        let spawn_bound = super::MemberOperatorAuthorityCeiling::recorded_in_upcall_facts(
            &facts,
            fenced.handle.mob_id().as_str(),
        );
        Ok(match op {
            MemberOperatorOp::SpawnMember(spec) => {
                fenced
                    .execute_spawn_member(&context, &requester, spawn_bound.as_ref(), *spec)
                    .await
            }
            MemberOperatorOp::SpawnManyMembers { specs } => {
                fenced
                    .execute_spawn_many(&context, &requester, spawn_bound.as_ref(), specs)
                    .await
            }
            other => {
                fenced
                    .execute_via_dispatcher(
                        context,
                        &requester,
                        spawn_bound.as_ref(),
                        request_id,
                        other,
                    )
                    .await
            }
        })
    }

    async fn load_work_order_grant(
        &self,
        agent_identity: &AgentIdentity,
        requester_generation: u64,
    ) -> Result<Option<MobMemberWorkOrderGrantRecord>, MobStoreError> {
        // The COMMITTED placed-spawn carrier of the signed, machine-admitted
        // generation, and its work order member only: a pending attempt and
        // the operator authority of the same carrier grant nothing here.
        self.metadata_store
            .load_committed_placed_member_work_order_grant(
                self.handle.mob_id(),
                agent_identity.as_str(),
                requester_generation,
            )
            .await
    }

    async fn execute_work_order(
        &self,
        request: &MobMemberOperatorRequestKey,
        op: MemberOperatorOp,
    ) -> UpcallToolOutcome {
        let Some((tool_name, arguments)) =
            super::member_work_order_upcall::work_order_call_of_op(&op)
        else {
            return UpcallToolOutcome::from_tool_error(&ToolError::execution_failed(
                "the request is no work order request",
            ));
        };
        let Some(work_orders) = self.work_orders.as_ref() else {
            return UpcallToolOutcome::from_tool_error(&ToolError::execution_failed(format!(
                "tool '{tool_name}' cannot be served: this mob has no WorkGraph service"
            )));
        };
        // The same exact residency fence the operator family executes under:
        // the admission was one actor turn, the execution is another, and
        // the requester's residency may have moved in between.
        let fenced_handle = self.handle.clone().with_command_authority(
            crate::control_policy::CommandAuthority::remote_member_operator(
                crate::control_policy::MemberOperatorExecutionFence {
                    agent_identity: request.agent_identity.clone(),
                    host_id: request.host_id.clone(),
                    host_binding_generation: request.host_binding_generation,
                    requester_member_session_id: request.member_session_id.clone(),
                    generation: request.generation,
                    fence_token: request.fence_token,
                },
            ),
        );
        if let Err(error) = fenced_handle.validate_command_authority().await {
            return member_operator_execution_error_outcome(error);
        }
        // Who acts is the ADMITTED requester in the seat the mob placed it
        // in: its identity and generation come from the admitted request
        // key and the incarnation from this mob. No argument names any of
        // them, and the arguments below carry no realm and no namespace, so
        // the order tool acts in the service's own scope.
        let requester = AgentIdentity::from(request.agent_identity.as_str());
        let bound = match crate::work_order_host::workgraph_service_bound_to_member(
            &work_orders.service,
            self.handle.mob_id(),
            &requester,
            self.handle.incarnation(),
            crate::ids::Generation::new(request.generation),
            &work_orders.facts,
        ) {
            Ok(bound) => bound,
            Err(reason) => {
                return UpcallToolOutcome::from_tool_error(&ToolError::execution_failed(format!(
                    "tool '{tool_name}' cannot be served: {reason}"
                )));
            }
        };
        // The order tools' own handler, answered as the local surface
        // answers it: the tool's answer as text, a refusal as the tool
        // error that carries it.
        let outcome =
            match meerkat::handle_work_order_tools_call(&bound, tool_name, &arguments).await {
                Ok(answer) => UpcallToolOutcome::Ok {
                    content: answer.to_string(),
                    is_error: false,
                    settlement_failures: Vec::new(),
                },
                Err(error) => UpcallToolOutcome::from_tool_error(&error.into_tool_error()),
            };
        // A read's answer was assembled outside the actor: the requester's
        // residency is read once more before it is given. A write is never
        // judged again after its commit.
        if member_operator_projection_requires_final_fence_validation(&op)
            && matches!(&outcome, UpcallToolOutcome::Ok { .. })
        {
            // The rows hold a read here, between its answer and the second
            // look, with the seam the operator family's reads are held by.
            #[cfg(test)]
            if let Some(gate) = &self.projection_post_validation_gate {
                gate.projection_captured.notify_one();
                gate.release_validation.notified().await;
            }
            if let Err(error) = fenced_handle.validate_command_authority().await {
                return member_operator_execution_error_outcome(error);
            }
        }
        outcome
    }
}

/// Non-spawn op → (tool name, dispatcher args). Total over the closed wire
/// enum; the two spawn variants are routed by the caller and fail typed if
/// they ever reach here (no panic in library code).
fn dispatcher_call_payload(
    op: &MemberOperatorOp,
) -> Result<(&'static str, serde_json::Value), ToolError> {
    match op {
        MemberOperatorOp::SpawnMember(_) | MemberOperatorOp::SpawnManyMembers { .. } => {
            Err(ToolError::execution_failed(
                "spawn ops are served on the wire-facts admission path, not the JSON dispatcher path",
            ))
        }
        MemberOperatorOp::RetireMember { member_id } => {
            Ok((TOOL_RETIRE_MEMBER, json!({ "member_id": member_id })))
        }
        MemberOperatorOp::ForceCancelMember { member_id } => {
            Ok((TOOL_FORCE_CANCEL_MEMBER, json!({ "member_id": member_id })))
        }
        MemberOperatorOp::MemberStatus { member_id } => {
            Ok((TOOL_MEMBER_STATUS, json!({ "member_id": member_id })))
        }
        MemberOperatorOp::WireMembers {
            member_id,
            peer_member_id,
        } => Ok((
            TOOL_WIRE_MEMBERS,
            json!({ "member_id": member_id, "peer_member_id": peer_member_id }),
        )),
        MemberOperatorOp::UnwireMembers {
            member_id,
            peer_member_id,
        } => Ok((
            TOOL_UNWIRE_MEMBERS,
            json!({ "member_id": member_id, "peer_member_id": peer_member_id }),
        )),
        MemberOperatorOp::ListMembers => Ok((TOOL_LIST_MEMBERS, json!({}))),
        MemberOperatorOp::MobListFlows => Ok((TOOL_MOB_LIST_FLOWS, json!({}))),
        MemberOperatorOp::MobRunFlow { flow_id, params } => {
            let mut args = json!({ "flow_id": flow_id });
            if let Some(params) = params {
                let value = params.to_value().map_err(|error| {
                    ToolError::invalid_arguments(
                        TOOL_MOB_RUN_FLOW,
                        format!("flow params envelope is not valid JSON: {error}"),
                    )
                })?;
                args["params"] = value;
            }
            Ok((TOOL_MOB_RUN_FLOW, args))
        }
        MemberOperatorOp::MobFlowStatus { run_id } => {
            Ok((TOOL_MOB_FLOW_STATUS, json!({ "run_id": run_id })))
        }
        MemberOperatorOp::MobCancelFlow { run_id } => {
            Ok((TOOL_MOB_CANCEL_FLOW, json!({ "run_id": run_id })))
        }
        MemberOperatorOp::WorkOrderPending { .. }
        | MemberOperatorOp::WorkOrderGet { .. }
        | MemberOperatorOp::WorkOrderAccept { .. }
        | MemberOperatorOp::WorkOrderDecline { .. } => Err(ToolError::execution_failed(
            "work order requests are served by the order tools on the work order grant, not by the operator dispatcher",
        )),
    }
}

/// Operations whose successful response is assembled outside one actor turn.
///
/// The match is deliberately exhaustive: a future member-operator verb must
/// choose explicitly whether it needs a final fence check. Actor-routed reads
/// such as `MobFlowStatus` already have a linearization point at the routed
/// command; mutators must never be post-validated because an effect followed
/// by a stale error would make the durable terminal outcome ambiguous.
fn member_operator_projection_requires_final_fence_validation(op: &MemberOperatorOp) -> bool {
    match op {
        MemberOperatorOp::MemberStatus { .. }
        | MemberOperatorOp::ListMembers
        | MemberOperatorOp::MobListFlows
        // The two work order reads answer from the order store, outside
        // the actor.
        | MemberOperatorOp::WorkOrderPending { .. }
        | MemberOperatorOp::WorkOrderGet { .. } => true,
        MemberOperatorOp::SpawnMember(_)
        | MemberOperatorOp::SpawnManyMembers { .. }
        | MemberOperatorOp::RetireMember { .. }
        | MemberOperatorOp::ForceCancelMember { .. }
        | MemberOperatorOp::WireMembers { .. }
        | MemberOperatorOp::UnwireMembers { .. }
        | MemberOperatorOp::MobRunFlow { .. }
        | MemberOperatorOp::MobFlowStatus { .. }
        | MemberOperatorOp::MobCancelFlow { .. }
        // The two work order writes commit in the order store: a stale
        // answer after the commit would make the outcome ambiguous.
        | MemberOperatorOp::WorkOrderAccept { .. }
        | MemberOperatorOp::WorkOrderDecline { .. } => false,
    }
}

fn domain_runtime_mode(mode: meerkat_contracts::wire::WireMobRuntimeMode) -> crate::MobRuntimeMode {
    match mode {
        meerkat_contracts::wire::WireMobRuntimeMode::AutonomousHost => {
            crate::MobRuntimeMode::AutonomousHost
        }
        meerkat_contracts::wire::WireMobRuntimeMode::TurnDriven => {
            crate::MobRuntimeMode::TurnDriven
        }
    }
}

fn domain_launch_mode(
    tool_name: &str,
    mode: meerkat_contracts::wire::WireMemberLaunchMode,
) -> Result<crate::launch::MemberLaunchMode, ToolError> {
    use meerkat_contracts::wire::{WireForkContext, WireMemberLaunchMode};
    Ok(match mode {
        WireMemberLaunchMode::Fresh => crate::launch::MemberLaunchMode::Fresh,
        WireMemberLaunchMode::Resume { bridge_session_id } => {
            let session_id =
                meerkat_core::types::SessionId::parse(&bridge_session_id).map_err(|error| {
                    ToolError::invalid_arguments(
                        tool_name,
                        format!("invalid resume bridge session id: {error}"),
                    )
                })?;
            crate::launch::MemberLaunchMode::Resume {
                bridge_session_id: session_id,
                resume_from_role: None,
            }
        }
        WireMemberLaunchMode::Fork {
            source_member_id,
            fork_context,
        } => crate::launch::MemberLaunchMode::Fork {
            source_member_id: AgentIdentity::from(source_member_id.as_str()),
            fork_context: match fork_context {
                WireForkContext::FullHistory => crate::launch::ForkContext::FullHistory,
                WireForkContext::LastMessages { count } => {
                    crate::launch::ForkContext::LastMessages { count }
                }
            },
        },
    })
}

fn domain_tool_access_policy(
    policy: meerkat_contracts::wire::WireResolvedToolAccessPolicy,
) -> meerkat_core::ops::ToolAccessPolicy {
    use meerkat_contracts::wire::WireResolvedToolAccessPolicy;
    match policy {
        WireResolvedToolAccessPolicy::AllowList(names) => {
            meerkat_core::ops::ToolAccessPolicy::AllowList(names.into_iter().collect())
        }
        WireResolvedToolAccessPolicy::DenyList(names) => {
            meerkat_core::ops::ToolAccessPolicy::DenyList(names.into_iter().collect())
        }
        WireResolvedToolAccessPolicy::ReadOnly => meerkat_core::ops::ToolAccessPolicy::ReadOnly,
        WireResolvedToolAccessPolicy::Constraints(constraints) => {
            meerkat_core::ops::ToolAccessPolicy::Constraints(
                constraints
                    .into_iter()
                    .map(|constraint| match constraint {
                        meerkat_contracts::wire::WireToolAccessConstraint::AllowNames(names) => {
                            meerkat_core::ops::ToolAccessConstraint::AllowNames(
                                names.into_iter().collect(),
                            )
                        }
                        meerkat_contracts::wire::WireToolAccessConstraint::DenyNames(names) => {
                            meerkat_core::ops::ToolAccessConstraint::DenyNames(
                                names.into_iter().collect(),
                            )
                        }
                        meerkat_contracts::wire::WireToolAccessConstraint::ReadOnly => {
                            meerkat_core::ops::ToolAccessConstraint::ReadOnly
                        }
                    })
                    .collect(),
            )
        }
    }
}

// ---------------------------------------------------------------------------
// Responder task (§4, DEC-U3)
// ---------------------------------------------------------------------------

/// Handle to the spawned responder task; aborts on drop, or shut down
/// explicitly at mob shutdown/destroy.
pub(crate) struct MobUpcallResponderHandle {
    shutdown_tx: Option<oneshot::Sender<()>>,
    join: tokio::task::JoinHandle<()>,
}

impl MobUpcallResponderHandle {
    pub(crate) async fn shutdown(mut self) {
        if let Some(tx) = self.shutdown_tx.take() {
            let _ = tx.send(());
        }
        if tokio::time::timeout(std::time::Duration::from_secs(2), &mut self.join)
            .await
            .is_err()
        {
            self.join.abort();
            let _ = (&mut self.join).await;
        }
    }
}

impl Drop for MobUpcallResponderHandle {
    fn drop(&mut self) {
        // Dropping the sender completes the responder's shutdown branch;
        // abort is the backstop for a task parked mid-serve.
        self.join.abort();
    }
}

/// Spawn the upcall responder next to the mob actor (builder wiring).
/// `work_orders` is what work order requests are served with; `None` where
/// the mob has no WorkGraph service.
pub(crate) fn spawn_upcall_responder(
    handle: MobHandle,
    metadata_store: Arc<dyn MobRuntimeMetadataStore>,
    work_orders: Option<PlacedMemberWorkOrders>,
) -> MobUpcallResponderHandle {
    let (shutdown_tx, shutdown_rx) = oneshot::channel();
    let join = tokio::spawn(run_upcall_responder(
        handle,
        metadata_store,
        work_orders,
        shutdown_rx,
    ));
    MobUpcallResponderHandle {
        shutdown_tx: Some(shutdown_tx),
        join,
    }
}

async fn supervisor_runtime_is_still_published(
    bridge: &super::supervisor_bridge::MobSupervisorBridge,
    observed: &Arc<dyn CoreCommsRuntime>,
) -> bool {
    let published = bridge.runtime_core().await;
    Arc::ptr_eq(observed, &published)
}

/// Shared-intake serve loop (§4): drain the supervisor bridge inbox, serve
/// bridge-intent requests serially in arrival order, and hand EVERYTHING
/// else to the bridge's shared buffer with a wake — neither this loop nor an
/// in-flight `wait_for_response` can starve the other.
async fn run_upcall_responder(
    handle: MobHandle,
    metadata_store: Arc<dyn MobRuntimeMetadataStore>,
    work_orders: Option<PlacedMemberWorkOrders>,
    mut shutdown_rx: oneshot::Receiver<()>,
) {
    let seams = MobUpcallSeams::new(handle.clone(), metadata_store)
        .with_placed_member_work_orders(work_orders);
    loop {
        // Re-resolve per iteration: supervisor rotation swaps the bridge
        // runtime (buffered upcalls die with the rotation; members re-send
        // dedup-safe).
        let bridge = Arc::clone(&handle.supervisor_bridge);
        let runtime = bridge.runtime_core().await;
        let inbox_notify = runtime.inbox_notify();
        let intake_notify = bridge.intake_notify();
        // Arm both wakeups BEFORE draining so a candidate that lands between
        // drain and select still wakes this loop. Both notifies fire with
        // `notify_waiters()`, which only wakes registered listeners — a
        // `Notified` future registers on `enable()` (or first poll), not on
        // creation, so pinning alone is not arming.
        let inbox_notified = inbox_notify.notified();
        let intake_notified = intake_notify.notified();
        tokio::pin!(inbox_notified);
        tokio::pin!(intake_notified);
        inbox_notified.as_mut().enable();
        intake_notified.as_mut().enable();

        // Rotation can publish and fire `intake_notify.notify_waiters()` in
        // the narrow resolve→enable window above. That notification has no
        // stored permit, so re-read after BOTH futures are armed. If the
        // runtime changed, loop immediately and bind the responder to the new
        // inbox instead of parking forever on the retired one.
        if !supervisor_runtime_is_still_published(&bridge, &runtime).await {
            continue;
        }

        let mut requests = bridge.take_buffered_upcall_requests().await;
        let drained = match runtime.handoff_volatile_peer_input_candidates().await {
            Ok(candidates) => candidates,
            Err(error) => {
                tracing::error!(%error, "upcall responder stopped with FIFO head retained");
                return;
            }
        };
        let mut foreign = Vec::new();
        for candidate in drained {
            if matches!(
                candidate.interaction.content,
                InteractionContent::Request { .. }
            ) {
                requests.push(candidate);
            } else {
                foreign.push(candidate);
            }
        }
        if !foreign.is_empty() {
            // Responses/lifecycle events belong to `wait_for_response`; the
            // buffer push fires the shared intake wake.
            bridge.buffer_foreign_candidates(foreign).await;
        }

        let served_any = !requests.is_empty();
        for candidate in requests {
            serve_candidate(&seams, &handle, &runtime, &candidate).await;
        }

        match shutdown_rx.try_recv() {
            Ok(()) | Err(oneshot::error::TryRecvError::Closed) => break,
            Err(oneshot::error::TryRecvError::Empty) => {}
        }
        if served_any {
            continue;
        }
        tokio::select! {
            _ = &mut shutdown_rx => break,
            () = &mut inbox_notified => {}
            () = &mut intake_notified => {}
        }
    }
}

/// Serve one drained Request candidate (record → decode → admission-first
/// pipeline → reply through the host_reply seam).
async fn serve_candidate(
    seams: &MobUpcallSeams,
    handle: &MobHandle,
    runtime: &Arc<dyn CoreCommsRuntime>,
    candidate: &PeerInputCandidate,
) {
    let InteractionContent::Request { intent, params, .. } = &candidate.interaction.content else {
        runtime.mark_interaction_complete(&candidate.interaction.id);
        return;
    };
    if intent != SUPERVISOR_BRIDGE_INTENT {
        send_failure(
            runtime,
            candidate,
            BridgeRejectionCause::Unsupported,
            format!("unsupported intent '{intent}' on the mob supervisor inbox"),
        )
        .await;
        return;
    }
    // A peer wake ask is read before the bridge decode: it is not a bridge
    // command. One the mob admits records itself as this signer's inbound
    // request and ends here without an answer; every other one goes on, is
    // recorded below like any request, and is rejected as one this inbox
    // cannot decode.
    if serve_peer_wake_ask(handle, runtime, candidate, params).await {
        return;
    }
    // Record the inbound request under complete request/response authority
    // BEFORE any decode or side effect (host responder boundary discipline).
    if !record_inbound_request(runtime, candidate) {
        return;
    }
    let command = match decode_bridge_command(params.clone()) {
        Ok(command) => command,
        Err(error) => {
            let (cause, reason) = undecodable_command_rejection(&error);
            send_failure(runtime, candidate, cause, reason).await;
            return;
        }
    };
    let BridgeCommand::MemberOperatorRequest(payload) = command else {
        send_failure(
            runtime,
            candidate,
            BridgeRejectionCause::Unsupported,
            "the mob supervisor inbox serves only member-originated operator requests",
        )
        .await;
        return;
    };
    // No authenticated sender ⇒ no admission fact can be constructed
    // (fail-closed observation assembly).
    let Some(sender_peer_id) = candidate.ingress.canonical_peer_id else {
        send_failure(
            runtime,
            candidate,
            BridgeRejectionCause::SenderMismatch,
            "unauthenticated sender: no canonical peer identity admitted at ingress",
        )
        .await;
        return;
    };

    let reply = serve_member_operator_request(seams, &payload, sender_peer_id).await;
    // ADJ-16: stage a one-shot reply endpoint from machine-recorded member
    // endpoint facts so the reply routes without a trust edge. Rejected
    // UNKNOWN senders have no machine endpoint and stay best-effort on the
    // ingress route (§15.6 mirror).
    stage_member_reply_endpoint(handle, runtime, candidate, &payload.agent_identity).await;
    let host_reply = match &reply.outcome {
        MemberOperatorOutcome::Completed { .. } => {
            HostBridgeReply::completed(BridgeReply::MemberOperatorReply(reply))
        }
        MemberOperatorOutcome::Rejected { .. } => {
            HostBridgeReply::failed(BridgeReply::MemberOperatorReply(reply))
        }
    };
    send_reply(runtime, candidate, host_reply).await;
}

/// Serve a peer wake ask ([`meerkat_core::comms::PeerWakeAsk`]): a sender in
/// another process found nothing listening at a member's address and asks
/// the mob to make the member ready. Answers whether the ask ends here.
///
/// The ask's signer is the key of the envelope's signature, never a value
/// from the ask's text. That key is a verified fact only because this inbox
/// is the supervisor runtime's: every constructor of a control endpoint
/// builds its listener with peer auth required, so an envelope whose
/// signature its `from` key did not make never reaches this queue. An
/// open-auth listener stamps the claimed key instead; this function must
/// not serve such an inbox.
///
/// MobMachine decides whether one of the member's external peer edges names
/// that signer ([`MobHandle::resolve_peer_wake_admission`]). An ask it
/// admits is served once: it is recorded as an inbound request of its
/// signer on this runtime's peer interaction authority
/// ([`claim_served_wake_ask`]), sent no answer, and the member is woken off
/// the responder's loop, so the member-originated requests behind it do not
/// wait for a member's build. The same ask handed over again finds its id
/// held and wakes nobody.
///
/// Everything else is not served here and is `false`: params that are not
/// an ask, an ask without a signer, one for a peer no member is, one from a
/// signer no edge names, and an admitted ask that finds the mob's
/// admission closed (nothing is claimed for it: its id stays unspent, and
/// its sender may ask again). The caller then treats the request exactly as
/// before the ask existed and rejects it as a bridge request it cannot
/// decode, with a cause and a text that come from the request's bytes alone
/// ([`undecodable_command_rejection`]), so such a sender cannot tell a
/// dormant member from no member by the answer. Nothing on that path loads
/// a member, opens a store or logs a member's name.
async fn serve_peer_wake_ask(
    handle: &MobHandle,
    runtime: &Arc<dyn CoreCommsRuntime>,
    candidate: &PeerInputCandidate,
    params: &serde_json::Value,
) -> bool {
    let Ok(meerkat_core::comms::PeerWakeAsk::PeerWake { recipient, .. }) =
        serde_json::from_value::<meerkat_core::comms::PeerWakeAsk>(params.clone())
    else {
        return false;
    };
    let Some(signer) = candidate
        .ingress
        .signing_pubkey
        .map(|pubkey| meerkat_core::comms::PeerId::from_ed25519_pubkey(&pubkey))
    else {
        return false;
    };
    let Some(member) = handle
        .resolve_peer_wake_admission(&recipient, &signer)
        .await
    else {
        return false;
    };
    // The guard first, then the claim, then the hand-over: see
    // [`wake_for_claimed_ask`].
    let claimed = wake_for_claimed_ask(handle, member, || {
        let served_first = claim_served_wake_ask(runtime, candidate, signer);
        runtime.mark_interaction_complete(&candidate.interaction.id);
        served_first
    });
    match claimed {
        ClaimedAsk::Wake(wake) => {
            tokio::spawn(wake);
            true
        }
        ClaimedAsk::ServedBefore => true,
        ClaimedAsk::AdmissionClosed => false,
    }
}

/// The wake of a claimed peer wake ask, as the responder hands it to a
/// task of its own.
pub(super) type ClaimedAskWake = std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send>>;

/// What became of an admitted peer wake ask ([`wake_for_claimed_ask`]).
pub(super) enum ClaimedAsk {
    /// The ask was claimed now: the member's wake, for a task of the
    /// responder's own.
    Wake(ClaimedAskWake),
    /// The ask was served before (its id was held): nobody is woken.
    ServedBefore,
    /// The mob's admission is closed. Nothing was claimed, the ask's id is
    /// unspent and nobody is woken: the ask is not served here.
    AdmissionClosed,
}

/// Take a work guard of the mob for the wake of `member`, read whether the
/// mob's admission is closed, then claim the admitted ask through `claim`,
/// and answer the wake as the future the responder hands to a task of its
/// own ([`ClaimedAsk::Wake`]). [`ClaimedAsk::ServedBefore`] when `claim`
/// answers that the ask was served before: nobody is woken and the guard
/// is settled. [`ClaimedAsk::AdmissionClosed`] when admission is closed:
/// `claim` is not called, so the ask's id is unspent, and the guard is
/// settled.
///
/// The order is the point. The claim spends the ask's id, and until the
/// wake's command is in the actor's queue (after the session lookup and the
/// live session probe) no task set or table of the actor holds the wake.
/// The guard is taken before the claim, on the responder's side, and moved
/// into the future: from before the id is spent to the wake's end the idle
/// scan counts the wake as guarded work, polled or not, so the mob's
/// standing does not read idle between an ask's admission and its wake.
/// The wake's end, whatever its answer, settles the guard.
///
/// The read of the closed admission comes after the take and before the
/// claim, under the lock a close is decided under. An idle close and a
/// last-owner close count the open guards under that same lock, so of an
/// ask and such a close one sees the other: the close finds the guard and
/// closes nothing, or the ask finds the close and claims nothing. No ask
/// is claimed and then refused by a mob that closed idle under it. A close
/// that does not ask whether the mob is idle (a shutdown, a destroy, an
/// unconditional close) can still close after the claim; the wake's
/// command is then refused with the close's reason.
pub(super) fn wake_for_claimed_ask(
    handle: &MobHandle,
    member: AgentIdentity,
    claim: impl FnOnce() -> bool,
) -> ClaimedAsk {
    let work_guard = handle.work_guards.take("peer_wake_ask_wake");
    // The guard is counted from here. An idle close or a last-owner close
    // decided after this line counts it and closes nothing; one decided
    // before it shows here, read under the lock it was decided under. So
    // an ask is claimed only on a mob that no such close closes under it.
    if handle.ownership.closed_and_leases().0.is_some() {
        work_guard.settle();
        return ClaimedAsk::AdmissionClosed;
    }
    if !claim() {
        work_guard.settle();
        return ClaimedAsk::ServedBefore;
    }
    let handle = handle.clone();
    ClaimedAsk::Wake(Box::pin(work_guard.settled_after(async move {
        if let Err(error) = handle.wake_member_for_peer_delivery(&member).await {
            tracing::debug!(%member, %error, "a peer wake ask did not make its member ready");
        }
    })))
}

/// Record an admitted peer wake ask as an inbound request of `signer` on the
/// runtime's peer interaction authority, under the ask's own interaction
/// id. `true` when this is the first time the id is recorded.
///
/// The record is never answered, so it stands for as long as the runtime
/// does: the same ask handed over again, by anyone, is refused by the
/// record's own guard (an id is recorded once) and is `false`. That
/// retention is the replay protection. An ask on a runtime without that
/// authority is `false` too: an ask that cannot be recorded is not served.
fn claim_served_wake_ask(
    runtime: &Arc<dyn CoreCommsRuntime>,
    candidate: &PeerInputCandidate,
    signer: meerkat_core::comms::PeerId,
) -> bool {
    let Some(authority) = runtime.peer_request_response_authority_handle() else {
        return false;
    };
    authority
        .request_received(
            meerkat_core::PeerCorrelationId::from_uuid(candidate.interaction.id.0),
            candidate.interaction.handling_mode,
            signer,
        )
        .is_ok()
}

/// The rejection of a bridge request whose params did not decode as a
/// command: its cause and its text. Both come from the decode error, which
/// comes from the params alone.
fn undecodable_command_rejection(
    error: &BridgeCommandDecodeError,
) -> (BridgeRejectionCause, String) {
    let cause = match error {
        BridgeCommandDecodeError::UnsupportedProtocolVersion(_) => {
            BridgeRejectionCause::UnsupportedProtocolVersion
        }
        BridgeCommandDecodeError::Invalid(_) => BridgeRejectionCause::Unsupported,
    };
    (cause, format!("invalid bridge command: {error}"))
}

/// Record the inbound request on the generated peer-interaction authority.
/// `false` means the candidate must not be decoded or served: it was
/// completed, or another requester's outstanding request holds its id
/// (host_actor twin).
fn record_inbound_request(
    runtime: &Arc<dyn CoreCommsRuntime>,
    candidate: &PeerInputCandidate,
) -> bool {
    let Some(handle) = runtime.peer_request_response_authority_handle() else {
        tracing::warn!(
            interaction_id = %candidate.interaction.id,
            "upcall responder: rejected bridge request without complete peer request authority"
        );
        runtime.mark_interaction_complete(&candidate.interaction.id);
        return false;
    };
    let corr_id = meerkat_core::PeerCorrelationId::from_uuid(candidate.interaction.id.0);
    // Only an outstanding request's own requester may send its id again.
    // Any other bridge request under an id that is held on this side is
    // dropped before decode or dispatch, and the holder's interaction stays
    // open. A classification the machine could not make holds nothing
    // open: the request is rejected and its interaction completed.
    match handle.resolve_inbound_id_claim(candidate) {
        Ok(meerkat_core::InboundIdClaim::Unclaimed) => {}
        Ok(meerkat_core::InboundIdClaim::ClaimedBySender) => return true,
        Ok(_) => {
            tracing::warn!(
                corr_id = %corr_id,
                sender = ?candidate.from_peer_id(),
                "upcall responder: dropped a bridge request under an interaction id that another outstanding interaction holds"
            );
            return false;
        }
        Err(error) => {
            tracing::warn!(
                %error,
                corr_id = %corr_id,
                "upcall responder: the holder of a bridge request's interaction id could not be classified; the request is rejected"
            );
            runtime.mark_interaction_complete(&candidate.interaction.id);
            return false;
        }
    }
    if let Err(error) = handle.request_received_from_ingress(candidate) {
        tracing::warn!(
            error = %error,
            corr_id = %corr_id,
            "upcall responder: PeerInteractionHandle::request_received rejected bridge command"
        );
        runtime.mark_interaction_complete(&candidate.interaction.id);
        return false;
    }
    true
}

/// ADJ-16: prefer a correlation-bound endpoint declared inside the signed
/// Request, then fall back to a one-shot `DeclaredReplyEndpoint` from the
/// machine-recorded `member_peer_endpoints[identity]` (both address and signing key are
/// machine truth installed from the materialization ack; for an ADMITTED
/// upcall the recorded key IS the verified envelope signer — the
/// `member_peer_ids` guard matched it). `Unsupported` means the runtime has
/// no staging capability (in-proc resolves via the ingress route) and is
/// skipped; the concrete override already skips already-routable peers.
async fn stage_member_reply_endpoint(
    handle: &MobHandle,
    runtime: &Arc<dyn CoreCommsRuntime>,
    candidate: &PeerInputCandidate,
    agent_identity: &str,
) {
    if let (Some(endpoint), Some(sender_peer_id), Some(signing_pubkey)) = (
        candidate.ingress.declared_reply_endpoint.clone(),
        candidate.ingress.canonical_peer_id,
        candidate.ingress.signing_pubkey,
    ) {
        match runtime
            .stage_correlated_reply_endpoint(
                sender_peer_id,
                candidate.interaction.id,
                signing_pubkey,
                endpoint,
            )
            .await
        {
            Ok(()) => return,
            Err(SendError::Unsupported(_)) => {}
            Err(error) => {
                tracing::warn!(
                    agent_identity,
                    interaction_id = %candidate.interaction.id,
                    error = %error,
                    "upcall responder: authenticated correlated reply endpoint staging failed"
                );
                return;
            }
        }
    }

    let endpoint = {
        let state = handle.machine_state_watch_rx.borrow();
        state
            .member_peer_endpoints
            .get(&mob_dsl::AgentIdentity::from(agent_identity))
            .cloned()
    };
    let Some(endpoint) = endpoint else {
        return;
    };
    let signing_key = endpoint.signing_key.0;
    let dest = PeerId::from_ed25519_pubkey(&signing_key);
    match runtime
        .stage_declared_reply_endpoint(dest, signing_key, endpoint.address.0.clone())
        .await
    {
        Ok(()) | Err(SendError::Unsupported(_)) => {}
        Err(error) => {
            tracing::warn!(
                agent_identity,
                error = %error,
                "upcall responder: reply endpoint staging failed; reply falls back to the ingress route"
            );
        }
    }
}

async fn send_failure(
    runtime: &Arc<dyn CoreCommsRuntime>,
    candidate: &PeerInputCandidate,
    cause: BridgeRejectionCause,
    reason: impl Into<String>,
) {
    send_reply(runtime, candidate, HostBridgeReply::rejected(cause, reason)).await;
}

/// Send one reply on the supervisor bridge runtime. Status construction and
/// the serialization-failure downgrade live in the host_reply constructor
/// seam (DEC-P3F-5) — this file never names a status.
async fn send_reply(
    runtime: &Arc<dyn CoreCommsRuntime>,
    candidate: &PeerInputCandidate,
    reply: HostBridgeReply,
) {
    let (status, result) = reply.into_wire(candidate.interaction.id);
    let Some(to) = resolve_response_route(runtime, candidate).await else {
        tracing::warn!(
            interaction_id = %candidate.interaction.id,
            "upcall responder: failed to resolve reply peer route"
        );
        runtime.mark_interaction_complete(&candidate.interaction.id);
        return;
    };
    if let Err(error) = runtime
        .send(CommsCommand::PeerResponse {
            to,
            in_reply_to: candidate.interaction.id,
            status,
            result,
            blocks: None,
            content_taint: None,
            handling_mode: None,
            objective_id: candidate.interaction.objective_id,
        })
        .await
    {
        if let Some(sender_peer_id) = candidate.ingress.canonical_peer_id
            && candidate.ingress.declared_reply_endpoint.is_some()
            && let Err(cleanup_error) = runtime
                .unstage_correlated_reply_endpoint(sender_peer_id, candidate.interaction.id)
                .await
            && !matches!(cleanup_error, SendError::Unsupported(_))
        {
            tracing::warn!(
                interaction_id = %candidate.interaction.id,
                error = %cleanup_error,
                "upcall responder: failed to clear correlated reply endpoint after response failure"
            );
        }
        tracing::warn!(
            interaction_id = %candidate.interaction.id,
            error = %error,
            "upcall responder: failed to send member operator reply"
        );
    }
    runtime.mark_interaction_complete(&candidate.interaction.id);
}

async fn resolve_response_route(
    runtime: &Arc<dyn CoreCommsRuntime>,
    candidate: &PeerInputCandidate,
) -> Option<PeerRoute> {
    if let Some(sender_route) = candidate.ingress.route.clone() {
        if let Some(route) = resolve_peer_route(runtime, sender_route.peer_id).await {
            return Some(route);
        }
        return Some(sender_route);
    }
    if let Some(sender_peer_id) = candidate.ingress.canonical_peer_id {
        return resolve_peer_route(runtime, sender_peer_id)
            .await
            .or_else(|| Some(PeerRoute::new(sender_peer_id)));
    }
    None
}

async fn resolve_peer_route(
    runtime: &Arc<dyn CoreCommsRuntime>,
    peer_id: PeerId,
) -> Option<PeerRoute> {
    let peers = runtime.peers().await;
    peers
        .iter()
        .find(|entry| entry.peer_id == peer_id)
        .map(|entry| PeerRoute::with_display_name(entry.peer_id, entry.name.clone()))
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    /// A bridge request under the id of another requester's outstanding
    /// request is dropped before decode or dispatch, without completing that
    /// request's interaction; the recorded requester's redelivery is served.
    #[test]
    fn upcall_bridge_request_under_another_requesters_outstanding_id_is_dropped() {
        use crate::runtime::bridge_request_claim_test_support::{
            ClaimRecordingRuntime, bridge_request_from, registered_peer_handle,
        };
        use meerkat_core::handles::PeerInteractionHandle as _;

        let handle = registered_peer_handle();
        let id = meerkat_core::interaction::InteractionId(uuid::Uuid::new_v4());
        let corr_id = meerkat_core::PeerCorrelationId::from_uuid(id.0);
        let requester = meerkat_core::comms::PeerId::from_ed25519_pubkey(&[3u8; 32]);
        let bystander = meerkat_core::comms::PeerId::from_ed25519_pubkey(&[4u8; 32]);
        handle
            .request_received(corr_id, meerkat_core::types::HandlingMode::Queue, requester)
            .expect("the outstanding request is recorded");
        let recording = Arc::new(ClaimRecordingRuntime::new(handle.clone()));
        let runtime: Arc<dyn meerkat_core::agent::CommsRuntime> = recording.clone();

        assert!(
            !record_inbound_request(&runtime, &bridge_request_from(bystander, id)),
            "another peer's bridge request under the outstanding id is not served"
        );
        assert_eq!(
            recording.completed(),
            0,
            "the outstanding request's interaction is not completed"
        );
        assert!(
            record_inbound_request(&runtime, &bridge_request_from(requester, id)),
            "the recorded requester's redelivery is served"
        );
        assert_eq!(
            handle
                .resolve_response_addressee(corr_id, requester)
                .expect("the machine judges the addressee"),
            meerkat_core::PeerResponseAddresseeVerdict::Requester,
            "the outstanding request keeps its requester"
        );
    }

    /// An admitted wake ask is recorded once under its own id: the first
    /// hand-over claims it, and the same ask handed over again, by its
    /// signer or by another sender, claims nothing. No interaction is
    /// completed by the claim.
    #[test]
    fn a_served_wake_ask_is_claimed_once() {
        use crate::runtime::bridge_request_claim_test_support::{
            ClaimRecordingRuntime, bridge_request_from, registered_peer_handle,
        };

        let recording = Arc::new(ClaimRecordingRuntime::new(registered_peer_handle()));
        let runtime: Arc<dyn meerkat_core::agent::CommsRuntime> = recording.clone();
        let id = meerkat_core::interaction::InteractionId(uuid::Uuid::new_v4());
        let signer = meerkat_core::comms::PeerId::from_ed25519_pubkey(&[3u8; 32]);
        let another = meerkat_core::comms::PeerId::from_ed25519_pubkey(&[4u8; 32]);

        assert!(
            claim_served_wake_ask(&runtime, &bridge_request_from(signer, id), signer),
            "the first hand-over of an admitted ask claims its id"
        );
        assert!(
            !claim_served_wake_ask(&runtime, &bridge_request_from(signer, id), signer),
            "the same ask handed over again by its signer claims nothing"
        );
        assert!(
            !claim_served_wake_ask(&runtime, &bridge_request_from(another, id), another),
            "the same id handed over by another sender claims nothing"
        );
        assert!(
            claim_served_wake_ask(
                &runtime,
                &bridge_request_from(
                    signer,
                    meerkat_core::interaction::InteractionId(uuid::Uuid::new_v4())
                ),
                signer
            ),
            "a new ask of the same signer claims its own id"
        );
        assert_eq!(recording.completed(), 0, "a claim completes no interaction");
    }

    /// The rejection of an ask this inbox does not serve comes from the
    /// ask's form alone: two asks that name different members and different
    /// envelopes are rejected with the same cause and the same text, the
    /// rejection of a bridge request that does not decode as a command.
    #[test]
    fn an_unserved_wake_ask_is_rejected_by_its_form_alone() {
        let rejection = |key: u8| {
            let ask = serde_json::to_value(meerkat_core::comms::PeerWakeAsk::PeerWake {
                recipient: meerkat_core::comms::PeerId::from_ed25519_pubkey(&[key; 32]),
                envelope_id: uuid::Uuid::new_v4(),
            })
            .expect("the ask serializes");
            let error = decode_bridge_command(ask).expect_err("an ask is no bridge command");
            undecodable_command_rejection(&error)
        };
        let (cause, text) = rejection(5);
        assert_eq!(cause, BridgeRejectionCause::Unsupported);
        assert_eq!(
            (cause, text),
            rejection(6),
            "the rejection names nothing of the ask but its form"
        );
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[tokio::test]
    async fn rotation_between_runtime_resolution_and_notify_enable_forces_reresolve() {
        let current = crate::store::SupervisorAuthorityRecord::generate(
            super::super::bridge_protocol::SUPERVISOR_BRIDGE_PROTOCOL_VERSION,
        );
        let bridge = Arc::new(
            super::super::supervisor_bridge::MobSupervisorBridge::new(
                &crate::MobId::from(format!("upcall-runtime-reresolve-{}", uuid::Uuid::new_v4())),
                current.clone(),
                None,
            )
            .await
            .expect("supervisor bridge should build"),
        );
        let observed = bridge.runtime_core().await;
        let intake_notify = bridge.intake_notify();
        // Model the exact lost-wake window: the responder resolved the old
        // runtime and captured the shared Notify, but has not constructed and
        // enabled its Notified future.

        let mut replacement = crate::store::SupervisorAuthorityRecord::generate(
            super::super::bridge_protocol::SUPERVISOR_BRIDGE_PROTOCOL_VERSION,
        );
        replacement.epoch = current.epoch + 1;
        bridge
            .rotate(replacement)
            .await
            .expect("rotation should publish replacement runtime");
        let mut intake_notified = std::pin::pin!(intake_notify.notified());
        intake_notified.as_mut().enable();
        assert!(
            tokio::time::timeout(
                meerkat_core::time_compat::Duration::from_millis(20),
                intake_notified.as_mut(),
            )
            .await
            .is_err(),
            "notify_waiters before enable deliberately demonstrates the lost notification"
        );
        assert!(
            !supervisor_runtime_is_still_published(&bridge, &observed).await,
            "post-enable generation check must force the responder to resolve the replacement inbox"
        );
        bridge.shutdown().await;
    }

    fn payload(
        identity: &str,
        request_id: &str,
        op: MemberOperatorOp,
    ) -> BridgeMemberOperatorPayload {
        BridgeMemberOperatorPayload {
            agent_identity: identity.to_string(),
            requester_generation: 1,
            requester_fence_token: 1,
            requester_host_id: "host-a".to_string(),
            requester_host_binding_generation: 1,
            requester_member_session_id: "member-session-a".to_string(),
            request_id: request_id.to_string(),
            op,
            protocol_version: super::super::bridge_protocol::BridgeProtocolVersion::V4,
        }
    }

    fn sender() -> PeerId {
        PeerId::from_ed25519_pubkey(&[3u8; 32])
    }

    fn record() -> MobMemberOperatorAuthorityRecord {
        MobMemberOperatorAuthorityRecord {
            agent_identity: "b2".to_string(),
            generation: 1,
            can_run_adaptive_packs: false,
            can_create_mobs: false,
            can_mutate_profiles: false,
            managed_mob_scope: std::collections::BTreeSet::new(),
            spawn_profile_scope: std::collections::BTreeMap::new(),
        }
    }

    /// Spy seams: scripted admission verdicts, counted store loads, counted
    /// executions.
    struct SpySeams {
        verdicts: std::sync::Mutex<Vec<MemberOperatorAdmissionVerdict>>,
        prunes: AtomicUsize,
        prune_failures: AtomicUsize,
        store_loads: AtomicUsize,
        executions: AtomicUsize,
        begin_failures: AtomicUsize,
        terminalize_failures: AtomicUsize,
        record: Option<MobMemberOperatorAuthorityRecord>,
        ledger: crate::store::InMemoryMobRuntimeMetadataStore,
        mob_id: crate::ids::MobId,
        execution_gate: Option<Arc<ExecutionGate>>,
        work_order_grant: WorkOrderGrantScript,
        work_order_grant_loads: AtomicUsize,
        work_order_executions: AtomicUsize,
    }

    /// What the spy answers for the work order grant of an admitted member.
    enum WorkOrderGrantScript {
        /// The member's placed spawn recorded no work order tools.
        Absent,
        /// It recorded them, at this generation.
        Granted(u64),
        /// The record cannot be read.
        Unreadable,
    }

    struct ExecutionGate {
        entered: tokio::sync::Notify,
        release: tokio::sync::Notify,
    }

    impl SpySeams {
        fn new(
            verdicts: Vec<MemberOperatorAdmissionVerdict>,
            record: Option<MobMemberOperatorAuthorityRecord>,
        ) -> Self {
            Self {
                verdicts: std::sync::Mutex::new(verdicts),
                prunes: AtomicUsize::new(0),
                prune_failures: AtomicUsize::new(0),
                store_loads: AtomicUsize::new(0),
                executions: AtomicUsize::new(0),
                begin_failures: AtomicUsize::new(0),
                terminalize_failures: AtomicUsize::new(0),
                record,
                ledger: crate::store::InMemoryMobRuntimeMetadataStore::new(),
                mob_id: crate::ids::MobId::from("upcall-spy"),
                execution_gate: None,
                work_order_grant: WorkOrderGrantScript::Absent,
                work_order_grant_loads: AtomicUsize::new(0),
                work_order_executions: AtomicUsize::new(0),
            }
        }

        fn with_work_order_grant(mut self, script: WorkOrderGrantScript) -> Self {
            self.work_order_grant = script;
            self
        }

        fn with_execution_gate(mut self, execution_gate: Arc<ExecutionGate>) -> Self {
            self.execution_gate = Some(execution_gate);
            self
        }

        fn with_begin_failures(self, failures: usize) -> Self {
            self.begin_failures.store(failures, Ordering::SeqCst);
            self
        }

        fn with_prune_failures(self, failures: usize) -> Self {
            self.prune_failures.store(failures, Ordering::SeqCst);
            self
        }

        fn with_terminalize_failures(self, failures: usize) -> Self {
            self.terminalize_failures.store(failures, Ordering::SeqCst);
            self
        }

        fn take_failure(counter: &AtomicUsize) -> bool {
            counter
                .fetch_update(Ordering::SeqCst, Ordering::SeqCst, |remaining| {
                    remaining.checked_sub(1)
                })
                .is_ok()
        }
    }

    #[async_trait::async_trait]
    impl UpcallServeSeams for SpySeams {
        async fn admit(
            &self,
            _request: &MemberOperatorAdmissionRequest,
        ) -> Result<MemberOperatorAdmissionVerdict, MobError> {
            let mut verdicts = self.verdicts.lock().unwrap();
            if verdicts.is_empty() {
                Ok(MemberOperatorAdmissionVerdict::Admitted)
            } else {
                Ok(verdicts.remove(0))
            }
        }

        async fn prune_stale_requests(&self) -> Result<u64, MobError> {
            self.prunes.fetch_add(1, Ordering::SeqCst);
            if Self::take_failure(&self.prune_failures) {
                return Err(MobError::Internal(
                    "forced stale-ledger prune failure".to_string(),
                ));
            }
            Ok(0)
        }

        async fn load_authority_record(
            &self,
            _agent_identity: &AgentIdentity,
            requester_generation: u64,
        ) -> Result<Option<MobMemberOperatorAuthorityRecord>, MobStoreError> {
            self.store_loads.fetch_add(1, Ordering::SeqCst);
            Ok(self
                .record
                .clone()
                .filter(|record| record.generation == requester_generation))
        }

        async fn begin_request(
            &self,
            record: &MobMemberOperatorRequestRecord,
        ) -> Result<MobMemberOperatorRequestBegin, MobStoreError> {
            if Self::take_failure(&self.begin_failures) {
                return Err(MobStoreError::Internal(
                    "forced Pending begin persistence failure".to_string(),
                ));
            }
            self.ledger
                .begin_member_operator_request(&self.mob_id, record)
                .await
        }

        async fn terminalize_request(
            &self,
            expected: &MobMemberOperatorRequestRecord,
            record: &MobMemberOperatorRequestRecord,
        ) -> Result<bool, MobStoreError> {
            if Self::take_failure(&self.terminalize_failures) {
                return Err(MobStoreError::Internal(
                    "forced terminal persistence failure".to_string(),
                ));
            }
            self.ledger
                .compare_and_put_member_operator_request(&self.mob_id, expected, record)
                .await
        }

        async fn load_request(
            &self,
            record: &MobMemberOperatorRequestRecord,
        ) -> Result<Option<MobMemberOperatorRequestRecord>, MobStoreError> {
            self.ledger
                .load_member_operator_request(&self.mob_id, &record.key())
                .await
        }

        async fn execute(
            &self,
            _pending: &MobMemberOperatorRequestRecord,
            _record: &MobMemberOperatorAuthorityRecord,
            _request_id: &str,
            _op: MemberOperatorOp,
        ) -> Result<UpcallToolOutcome, UpcallExecuteError> {
            if let Some(gate) = &self.execution_gate {
                gate.entered.notify_one();
                gate.release.notified().await;
            }
            self.executions.fetch_add(1, Ordering::SeqCst);
            Ok(UpcallToolOutcome::Ok {
                content: "{\"ok\":true}".to_string(),
                is_error: false,
                settlement_failures: Vec::new(),
            })
        }

        async fn load_work_order_grant(
            &self,
            agent_identity: &AgentIdentity,
            requester_generation: u64,
        ) -> Result<Option<MobMemberWorkOrderGrantRecord>, MobStoreError> {
            self.work_order_grant_loads.fetch_add(1, Ordering::SeqCst);
            match self.work_order_grant {
                WorkOrderGrantScript::Absent => Ok(None),
                WorkOrderGrantScript::Granted(generation) => Ok((generation
                    == requester_generation)
                    .then(|| MobMemberWorkOrderGrantRecord {
                        agent_identity: agent_identity.to_string(),
                        generation,
                    })),
                WorkOrderGrantScript::Unreadable => Err(MobStoreError::Internal(
                    "forced work order grant read failure".to_string(),
                )),
            }
        }

        async fn execute_work_order(
            &self,
            _request: &MobMemberOperatorRequestKey,
            _op: MemberOperatorOp,
        ) -> UpcallToolOutcome {
            self.work_order_executions.fetch_add(1, Ordering::SeqCst);
            UpcallToolOutcome::Ok {
                content: "{\"outcome\":\"committed\"}".to_string(),
                is_error: false,
                settlement_failures: Vec::new(),
            }
        }
    }

    fn decode_tool_outcome(reply: &MemberOperatorReply) -> UpcallToolOutcome {
        let MemberOperatorOutcome::Completed { result } = &reply.outcome else {
            panic!(
                "expected completed upcall envelope, got {:?}",
                reply.outcome
            );
        };
        serde_json::from_value(result.to_value().expect("opaque result JSON"))
            .expect("typed upcall tool outcome")
    }

    /// T-7 (ADJ-14): reject mapping table; reason carries the machine kind.
    #[test]
    fn reject_kind_maps_to_wire_causes() {
        use mob_dsl::MemberOperatorRejectKind as K;
        assert_eq!(
            map_member_operator_reject_kind(K::UnknownIdentity),
            BridgeRejectionCause::SenderMismatch
        );
        assert_eq!(
            map_member_operator_reject_kind(K::SenderKeyMismatch),
            BridgeRejectionCause::SenderMismatch
        );
        assert_eq!(
            map_member_operator_reject_kind(K::NoPlacement),
            BridgeRejectionCause::Unavailable
        );
        assert_eq!(
            map_member_operator_reject_kind(K::HostRevoked),
            BridgeRejectionCause::NotBound
        );
        assert_eq!(
            map_member_operator_reject_kind(K::StaleGeneration),
            BridgeRejectionCause::StaleFence
        );
        assert_eq!(
            map_member_operator_reject_kind(K::StaleFence),
            BridgeRejectionCause::StaleFence
        );
        assert_eq!(
            map_member_operator_reject_kind(K::StaleSession),
            BridgeRejectionCause::StaleFence
        );
        assert_eq!(
            map_member_operator_reject_kind(K::StaleHost),
            BridgeRejectionCause::StaleFence
        );
        assert_eq!(
            map_member_operator_reject_kind(K::StaleHostBindingGeneration),
            BridgeRejectionCause::StaleFence
        );
        assert!(member_operator_reject_reason(K::UnknownIdentity).contains("UnknownIdentity"));
        assert!(member_operator_reject_reason(K::HostRevoked).contains("HostRevoked"));
    }

    #[test]
    fn only_non_actor_linearized_projections_require_final_fence_validation() {
        assert!(member_operator_projection_requires_final_fence_validation(
            &MemberOperatorOp::ListMembers,
        ));
        assert!(member_operator_projection_requires_final_fence_validation(
            &MemberOperatorOp::MobListFlows,
        ));
        assert!(member_operator_projection_requires_final_fence_validation(
            &MemberOperatorOp::MemberStatus {
                member_id: "worker".to_string(),
            },
        ));

        assert!(!member_operator_projection_requires_final_fence_validation(
            &MemberOperatorOp::MobFlowStatus {
                run_id: "00000000-0000-0000-0000-000000000000".to_string(),
            },
        ));
        assert!(!member_operator_projection_requires_final_fence_validation(
            &MemberOperatorOp::RetireMember {
                member_id: "worker".to_string(),
            },
        ));

        // The four work order requests. The two reads answer from the order
        // store, outside the actor, so the requester's residency is read
        // once more before the answer is given. The two writes commit in
        // the order store and are never judged again after their commit.
        let (mut reads, mut writes) = (0, 0);
        for op in work_order_ops() {
            let looked_at_again = member_operator_projection_requires_final_fence_validation(&op);
            match &op {
                MemberOperatorOp::WorkOrderPending { .. }
                | MemberOperatorOp::WorkOrderGet { .. } => {
                    assert!(looked_at_again, "a read is looked at again: {op:?}");
                    reads += 1;
                }
                MemberOperatorOp::WorkOrderAccept { .. }
                | MemberOperatorOp::WorkOrderDecline { .. } => {
                    assert!(!looked_at_again, "a write is never judged again: {op:?}");
                    writes += 1;
                }
                other => panic!("no work order request: {other:?}"),
            }
        }
        assert_eq!(
            (reads, writes),
            (2, 2),
            "both reads and both writes were judged"
        );
    }

    /// T-6: a machine-rejected admission never reads the authority store and
    /// never constructs a dispatcher (execution count zero).
    #[tokio::test]
    async fn rejected_admission_never_touches_authority_or_execution() {
        let seams = SpySeams::new(
            vec![MemberOperatorAdmissionVerdict::Rejected(
                mob_dsl::MemberOperatorRejectKind::UnknownIdentity,
            )],
            Some(record()),
        );
        let reply = serve_member_operator_request(
            &seams,
            &payload("ghost", "req-1", MemberOperatorOp::ListMembers),
            sender(),
        )
        .await;
        match reply.outcome {
            MemberOperatorOutcome::Rejected { cause, reason } => {
                assert_eq!(cause, BridgeRejectionCause::SenderMismatch);
                assert!(reason.contains("UnknownIdentity"));
            }
            other => panic!("expected Rejected, got {other:?}"),
        }
        assert_eq!(
            seams.store_loads.load(Ordering::SeqCst),
            0,
            "zero store loads"
        );
        assert_eq!(seams.prunes.load(Ordering::SeqCst), 0, "zero prunes");
        assert_eq!(
            seams.executions.load(Ordering::SeqCst),
            0,
            "zero executions"
        );
        assert!(
            seams
                .ledger
                .list_member_operator_requests(&seams.mob_id)
                .await
                .expect("list request ledger")
                .is_empty(),
            "rejected deliveries never touch the durable ledger"
        );
    }

    #[tokio::test]
    async fn admitted_prune_failure_stops_before_authority_load_or_durable_begin() {
        let seams = SpySeams::new(vec![], Some(record())).with_prune_failures(1);
        let reply = serve_member_operator_request(
            &seams,
            &payload("b2", "req-prune-failure", MemberOperatorOp::ListMembers),
            sender(),
        )
        .await;
        assert!(matches!(
            reply.outcome,
            MemberOperatorOutcome::Rejected {
                cause: BridgeRejectionCause::Unavailable,
                ..
            }
        ));
        assert_eq!(seams.prunes.load(Ordering::SeqCst), 1);
        assert_eq!(seams.store_loads.load(Ordering::SeqCst), 0);
        assert_eq!(seams.executions.load(Ordering::SeqCst), 0);
        assert!(
            seams
                .ledger
                .list_member_operator_requests(&seams.mob_id)
                .await
                .expect("list ledger after prune failure")
                .is_empty(),
            "a prune failure must happen before durable Pending insertion"
        );
    }

    /// T-8: a durable terminal reply replays verbatim (one execution). A
    /// duplicate is STILL machine-admitted first — after RevokeHost the
    /// recorded reply is NOT replayed.
    #[tokio::test]
    async fn durable_terminal_replays_and_admission_stays_first() {
        let seams = SpySeams::new(vec![], Some(record()));
        let request = payload("b2", "req-1", MemberOperatorOp::ListMembers);

        let first_reply = serve_member_operator_request(&seams, &request, sender()).await;
        assert_eq!(seams.executions.load(Ordering::SeqCst), 1);

        let second_reply = serve_member_operator_request(&seams, &request, sender()).await;
        assert_eq!(
            serde_json::to_string(&first_reply).unwrap(),
            serde_json::to_string(&second_reply).unwrap(),
            "recorded reply replays verbatim"
        );
        assert_eq!(
            seams.executions.load(Ordering::SeqCst),
            1,
            "exactly one execution"
        );

        // Duplicate after RevokeHost: admission runs FIRST and rejects.
        seams.verdicts.lock().expect("verdict script").push(
            MemberOperatorAdmissionVerdict::Rejected(
                mob_dsl::MemberOperatorRejectKind::HostRevoked,
            ),
        );
        let third_reply = serve_member_operator_request(&seams, &request, sender()).await;
        match third_reply.outcome {
            MemberOperatorOutcome::Rejected { cause, .. } => {
                assert_eq!(
                    cause,
                    BridgeRejectionCause::NotBound,
                    "HostRevoked → NotBound"
                );
            }
            other => panic!("a post-revoke duplicate must reject, got {other:?}"),
        }
    }

    /// T-9: missing authority record for an ADMITTED identity ⇒ Rejected
    /// Unavailable, no execution, no ledger row (retry may proceed after the
    /// generation-pinned authority record lands).
    #[tokio::test]
    async fn missing_authority_record_rejects_unavailable_without_request_record() {
        let seams = SpySeams::new(vec![], None);
        let request = payload("b2", "req-1", MemberOperatorOp::ListMembers);

        let reply = serve_member_operator_request(&seams, &request, sender()).await;
        match reply.outcome {
            MemberOperatorOutcome::Rejected { cause, .. } => {
                assert_eq!(cause, BridgeRejectionCause::Unavailable);
            }
            other => panic!("expected Rejected, got {other:?}"),
        }
        assert_eq!(seams.executions.load(Ordering::SeqCst), 0);
        assert!(
            seams
                .ledger
                .list_member_operator_requests(&seams.mob_id)
                .await
                .expect("list request ledger")
                .is_empty(),
            "no Pending row exists before the authority record is available"
        );
    }

    /// One request of each of the four work order kinds, in its wire form.
    fn work_order_ops() -> Vec<MemberOperatorOp> {
        [
            json!({"op": "work_order_pending"}),
            json!({"op": "work_order_get", "order_id": "order_0001"}),
            json!({
                "op": "work_order_accept",
                "order_id": "order_0001",
                "expected_version": 1,
                "input_key": "accept-1",
            }),
            json!({
                "op": "work_order_decline",
                "order_id": "order_0001",
                "expected_version": 1,
                "reason": {"note": "no capacity"},
                "input_key": "decline-1",
            }),
        ]
        .into_iter()
        .map(|op| serde_json::from_value(op).expect("a work order request decodes"))
        .collect()
    }

    async fn ledger_is_empty(seams: &SpySeams) -> bool {
        seams
            .ledger
            .list_member_operator_requests(&seams.mob_id)
            .await
            .expect("list request ledger")
            .is_empty()
    }

    /// A work order request stands on the work order grant alone. A member
    /// whose placed spawn recorded operator authority and no work order
    /// tools is refused each of the four requests, by its name, and nothing
    /// of the operator family is read or written for it: no prune, no
    /// authority record, no ledger row, no execution.
    #[tokio::test]
    async fn a_work_order_request_without_the_grant_is_refused_and_reads_no_operator_authority() {
        let seams = SpySeams::new(vec![], Some(record()));
        for (index, op) in work_order_ops().into_iter().enumerate() {
            let reply = serve_member_operator_request(
                &seams,
                &payload("b2", &format!("req-{index}"), op),
                sender(),
            )
            .await;
            let MemberOperatorOutcome::Rejected { cause, reason } = &reply.outcome else {
                panic!(
                    "a member without the grant is refused, got {:?}",
                    reply.outcome
                );
            };
            assert_eq!(*cause, BridgeRejectionCause::Unsupported, "{reason}");
            assert!(
                reason.contains("'b2'"),
                "the refusal names the member: {reason}"
            );
        }
        assert_eq!(seams.work_order_grant_loads.load(Ordering::SeqCst), 4);
        assert_eq!(seams.work_order_executions.load(Ordering::SeqCst), 0);
        assert_eq!(
            seams.store_loads.load(Ordering::SeqCst),
            0,
            "the operator authority record is not read for a work order request"
        );
        assert_eq!(seams.prunes.load(Ordering::SeqCst), 0, "zero prunes");
        assert_eq!(seams.executions.load(Ordering::SeqCst), 0);
        assert!(ledger_is_empty(&seams).await);
    }

    /// The other direction: the work order grant is no operator authority.
    /// A member that holds the grant and no operator authority record is
    /// refused an operator request as before, and the grant is not read for
    /// it.
    #[tokio::test]
    async fn the_work_order_grant_gives_no_operator_authority() {
        let seams =
            SpySeams::new(vec![], None).with_work_order_grant(WorkOrderGrantScript::Granted(1));
        let reply = serve_member_operator_request(
            &seams,
            &payload("b2", "req-1", MemberOperatorOp::ListMembers),
            sender(),
        )
        .await;
        assert!(
            matches!(
                reply.outcome,
                MemberOperatorOutcome::Rejected {
                    cause: BridgeRejectionCause::Unavailable,
                    ..
                }
            ),
            "an operator request without the operator authority record: {:?}",
            reply.outcome
        );
        assert_eq!(seams.work_order_grant_loads.load(Ordering::SeqCst), 0);
        assert_eq!(seams.work_order_executions.load(Ordering::SeqCst), 0);
        assert_eq!(seams.executions.load(Ordering::SeqCst), 0);
        assert!(ledger_is_empty(&seams).await);
    }

    /// A granted work order request runs the order tool and spends nothing
    /// of the operator request ledger: no prune, no row, and so no replay
    /// from the ledger. The same request delivered twice reaches the order
    /// tool twice; what makes a write happen once is the order's own input
    /// key, which the order service stores with the step it commits.
    #[tokio::test]
    async fn a_granted_work_order_request_runs_the_order_tool_and_takes_no_ledger_row() {
        let seams =
            SpySeams::new(vec![], None).with_work_order_grant(WorkOrderGrantScript::Granted(1));
        for (index, op) in work_order_ops().into_iter().enumerate() {
            let request = payload("b2", &format!("req-{index}"), op);
            for _delivery in 0..2 {
                let reply = serve_member_operator_request(&seams, &request, sender()).await;
                assert_eq!(reply.request_id, request.request_id);
                let UpcallToolOutcome::Ok {
                    content, is_error, ..
                } = decode_tool_outcome(&reply)
                else {
                    panic!("the order tool's answer is carried as it is");
                };
                assert_eq!(content, "{\"outcome\":\"committed\"}");
                assert!(!is_error);
            }
        }
        assert_eq!(seams.work_order_executions.load(Ordering::SeqCst), 8);
        assert_eq!(
            seams.work_order_grant_loads.load(Ordering::SeqCst),
            8,
            "the grant is read at every delivery"
        );
        assert_eq!(seams.prunes.load(Ordering::SeqCst), 0, "zero prunes");
        assert_eq!(seams.store_loads.load(Ordering::SeqCst), 0);
        assert_eq!(seams.executions.load(Ordering::SeqCst), 0);
        assert!(
            ledger_is_empty(&seams).await,
            "a work order request takes no row of the operator request ledger"
        );
    }

    /// A grant recorded for another generation of the member is no grant
    /// for the generation that asks.
    #[tokio::test]
    async fn a_work_order_grant_of_another_generation_grants_nothing() {
        let seams =
            SpySeams::new(vec![], None).with_work_order_grant(WorkOrderGrantScript::Granted(2));
        for op in work_order_ops() {
            let reply =
                serve_member_operator_request(&seams, &payload("b2", "req-1", op), sender()).await;
            assert!(
                matches!(
                    reply.outcome,
                    MemberOperatorOutcome::Rejected {
                        cause: BridgeRejectionCause::Unsupported,
                        ..
                    }
                ),
                "{:?}",
                reply.outcome
            );
        }
        assert_eq!(seams.work_order_executions.load(Ordering::SeqCst), 0);
    }

    /// The machine's admission comes first for a work order request as for
    /// every delivery: a request it rejects reads no grant and runs nothing,
    /// for a member that holds the grant, and is answered the admission's
    /// own cause and text.
    #[tokio::test]
    async fn a_rejected_admission_reads_no_work_order_grant() {
        use mob_dsl::MemberOperatorRejectKind as K;
        let kinds = [
            K::UnknownIdentity,
            K::SenderKeyMismatch,
            K::NoPlacement,
            K::HostRevoked,
            K::StaleGeneration,
            K::StaleFence,
            K::StaleSession,
            K::StaleHost,
            K::StaleHostBindingGeneration,
        ];
        let seams = SpySeams::new(
            kinds
                .iter()
                .map(|kind| MemberOperatorAdmissionVerdict::Rejected(*kind))
                .collect(),
            Some(record()),
        )
        .with_work_order_grant(WorkOrderGrantScript::Granted(1));
        let ops = work_order_ops();
        for (index, kind) in kinds.into_iter().enumerate() {
            let reply = serve_member_operator_request(
                &seams,
                &payload(
                    "b2",
                    &format!("req-{index}"),
                    ops[index % ops.len()].clone(),
                ),
                sender(),
            )
            .await;
            let MemberOperatorOutcome::Rejected { cause, reason } = &reply.outcome else {
                panic!("{kind:?}: expected a rejection, got {:?}", reply.outcome);
            };
            assert_eq!(*cause, map_member_operator_reject_kind(kind), "{kind:?}");
            assert_eq!(*reason, member_operator_reject_reason(kind), "{kind:?}");
        }
        assert_eq!(seams.work_order_grant_loads.load(Ordering::SeqCst), 0);
        assert_eq!(seams.work_order_executions.load(Ordering::SeqCst), 0);
        assert_eq!(seams.store_loads.load(Ordering::SeqCst), 0);
        assert!(ledger_is_empty(&seams).await);
    }

    /// A grant that cannot be read is no grant and no refusal for good: the
    /// request is answered as unavailable, and nothing ran.
    #[tokio::test]
    async fn an_unreadable_work_order_grant_is_unavailable_and_runs_nothing() {
        let seams = SpySeams::new(vec![], Some(record()))
            .with_work_order_grant(WorkOrderGrantScript::Unreadable);
        for op in work_order_ops() {
            let reply =
                serve_member_operator_request(&seams, &payload("b2", "req-1", op), sender()).await;
            let MemberOperatorOutcome::Rejected { cause, reason } = &reply.outcome else {
                panic!("expected a rejection, got {:?}", reply.outcome);
            };
            assert_eq!(*cause, BridgeRejectionCause::Unavailable, "{reason}");
        }
        assert_eq!(seams.work_order_executions.load(Ordering::SeqCst), 0);
        assert!(ledger_is_empty(&seams).await);
    }

    /// Seams that serve no work orders (the provided answers) refuse every
    /// work order request and run nothing.
    #[tokio::test]
    async fn seams_that_serve_no_work_orders_refuse_them() {
        struct OperatorOnly(SpySeams);

        #[async_trait::async_trait]
        impl UpcallServeSeams for OperatorOnly {
            async fn admit(
                &self,
                request: &MemberOperatorAdmissionRequest,
            ) -> Result<MemberOperatorAdmissionVerdict, MobError> {
                self.0.admit(request).await
            }

            async fn prune_stale_requests(&self) -> Result<u64, MobError> {
                self.0.prune_stale_requests().await
            }

            async fn load_authority_record(
                &self,
                agent_identity: &AgentIdentity,
                requester_generation: u64,
            ) -> Result<Option<MobMemberOperatorAuthorityRecord>, MobStoreError> {
                self.0
                    .load_authority_record(agent_identity, requester_generation)
                    .await
            }

            async fn begin_request(
                &self,
                record: &MobMemberOperatorRequestRecord,
            ) -> Result<MobMemberOperatorRequestBegin, MobStoreError> {
                self.0.begin_request(record).await
            }

            async fn terminalize_request(
                &self,
                expected: &MobMemberOperatorRequestRecord,
                record: &MobMemberOperatorRequestRecord,
            ) -> Result<bool, MobStoreError> {
                self.0.terminalize_request(expected, record).await
            }

            async fn load_request(
                &self,
                record: &MobMemberOperatorRequestRecord,
            ) -> Result<Option<MobMemberOperatorRequestRecord>, MobStoreError> {
                self.0.load_request(record).await
            }

            async fn execute(
                &self,
                pending: &MobMemberOperatorRequestRecord,
                record: &MobMemberOperatorAuthorityRecord,
                request_id: &str,
                op: MemberOperatorOp,
            ) -> Result<UpcallToolOutcome, UpcallExecuteError> {
                self.0.execute(pending, record, request_id, op).await
            }
        }

        let seams = OperatorOnly(SpySeams::new(vec![], Some(record())));
        for op in work_order_ops() {
            let reply =
                serve_member_operator_request(&seams, &payload("b2", "req-1", op), sender()).await;
            assert!(
                matches!(
                    reply.outcome,
                    MemberOperatorOutcome::Rejected {
                        cause: BridgeRejectionCause::Unsupported,
                        ..
                    }
                ),
                "{:?}",
                reply.outcome
            );
        }
        assert_eq!(seams.0.executions.load(Ordering::SeqCst), 0);
        assert!(ledger_is_empty(&seams.0).await);
    }

    /// A failure to persist the initial Pending precedes every effect. The
    /// caller receives an explicitly retryable rejection, the ledger remains
    /// empty, and a later retry may become the sole executor.
    #[tokio::test]
    async fn pending_begin_failure_runs_no_effect_and_retry_may_execute() {
        let seams = SpySeams::new(vec![], Some(record())).with_begin_failures(1);
        let request = payload("b2", "req-begin-failure", MemberOperatorOp::ListMembers);

        let failed = serve_member_operator_request(&seams, &request, sender()).await;
        let MemberOperatorOutcome::Rejected { cause, reason } = failed.outcome else {
            panic!("Pending begin failure must reject non-success");
        };
        assert_eq!(cause, BridgeRejectionCause::Unavailable);
        assert!(reason.contains("no effect was run and retry is safe"));
        assert_eq!(seams.executions.load(Ordering::SeqCst), 0);
        assert!(
            seams
                .ledger
                .list_member_operator_requests(&seams.mob_id)
                .await
                .expect("list request ledger")
                .is_empty()
        );

        let retried = serve_member_operator_request(&seams, &request, sender()).await;
        assert!(matches!(
            retried.outcome,
            MemberOperatorOutcome::Completed { .. }
        ));
        assert_eq!(seams.executions.load(Ordering::SeqCst), 1);
    }

    /// T-10 (ADJ-15): the facts-path re-mint produces sealed generated
    /// authority with the member provenance and the request_id audit stamp;
    /// no stored-context rehydration exists on this path.
    #[test]
    fn facts_remint_produces_sealed_generated_authority() {
        let mut managed = std::collections::BTreeSet::new();
        managed.insert("mob-a".to_string());
        let mut spawn_scope = std::collections::BTreeMap::new();
        let mut profiles = std::collections::BTreeSet::new();
        profiles.insert("worker".to_string());
        spawn_scope.insert("mob-a".to_string(), profiles);
        let facts = MobOperatorAuthorityFacts {
            can_create_mobs: false,
            can_mutate_profiles: false,
            managed_mob_scope: managed,
            spawn_profile_scope: spawn_scope,
        };
        let provenance = MobToolCallerProvenance::default()
            .with_mob_id("mob-a")
            .with_member_id("b2");
        let live = crate::tests::fresh_live_incarnation();
        let incarnation = live.incarnation();
        let context =
            mint_mob_operator_authority_from_facts(&facts, "mob-a", live, provenance, "req-1")
                .expect("facts re-mint through the generated ladder");
        assert!(
            context.is_generated_authority_context(),
            "sealed generated context"
        );
        assert!(context.can_manage_mob("mob-a", incarnation));
        assert!(context.spawn_profile_scope_contains("mob-a", incarnation, "worker"));
        assert!(!context.can_manage_mob("mob-other", incarnation));
        // The record binds to the holder's live incarnation only: a later
        // mob under the same id is not in scope.
        let later = meerkat_core::service::MobIncarnationId::mint();
        assert!(!context.can_manage_mob("mob-a", later));
        assert!(!context.spawn_profile_scope_present("mob-a", later));
    }

    /// A recovered Pending for every high-risk mutator terminalizes
    /// indeterminate and never calls the executor. This models a crash after
    /// the effect but before terminal reply persistence; replay is stable.
    #[tokio::test]
    async fn recovered_pending_never_reexecutes_spawn_spawn_many_or_run_flow() {
        let seams = SpySeams::new(vec![], Some(record()));
        let spawn_spec = |member_id: &str| MemberOperatorSpawnSpec {
            profile: "worker".to_string(),
            member_id: member_id.to_string(),
            initial_message: None,
            runtime_mode: None,
            launch_mode: None,
            auto_wire_parent: None,
            placement: None,
            requested_tool_access_policy_present: false,
            resolved_tool_access_policy: None,
        };
        let cases = vec![
            MemberOperatorOp::SpawnMember(Box::new(spawn_spec("b21"))),
            MemberOperatorOp::SpawnManyMembers {
                specs: vec![spawn_spec("b22"), spawn_spec("b23")],
            },
            MemberOperatorOp::MobRunFlow {
                flow_id: "release".to_string(),
                params: None,
            },
        ];

        for (index, op) in cases.into_iter().enumerate() {
            let request_id = format!("req-crash-{index}");
            let digest = member_operator_op_digest(&op).expect("operation digest");
            let pending = MobMemberOperatorRequestRecord::pending(
                MobMemberOperatorRequestKey::new(
                    "b2",
                    record().generation,
                    1,
                    "host-a",
                    1,
                    "member-session-a",
                    request_id.clone(),
                ),
                digest,
            );
            assert!(matches!(
                seams.begin_request(&pending).await.expect("seed Pending"),
                MobMemberOperatorRequestBegin::Started
            ));

            let request = payload("b2", &request_id, op);
            let first = serve_member_operator_request(&seams, &request, sender()).await;
            let UpcallToolOutcome::DurabilityFailure(failure) = decode_tool_outcome(&first) else {
                panic!("recovered Pending must return a durability failure");
            };
            assert_eq!(
                failure.failure_kind,
                super::super::member_upcall::UpcallDurabilityFailureKind::Indeterminate
            );
            assert_eq!(
                seams.executions.load(Ordering::SeqCst),
                0,
                "recovered Pending may never execute {request_id}"
            );

            let second = serve_member_operator_request(&seams, &request, sender()).await;
            assert_eq!(first, second, "indeterminate terminal replays verbatim");
        }
    }

    /// A same-key delivery racing an already executing owner can only
    /// terminalize the durable Pending as indeterminate. The original owner
    /// must observe that terminal CAS winner and may never publish its later
    /// success over it; the effect executor still runs at most once.
    #[tokio::test]
    async fn concurrent_same_key_pending_has_one_executor_and_one_terminal_winner() {
        let gate = Arc::new(ExecutionGate {
            entered: tokio::sync::Notify::new(),
            release: tokio::sync::Notify::new(),
        });
        let seams =
            Arc::new(SpySeams::new(vec![], Some(record())).with_execution_gate(Arc::clone(&gate)));
        let request = payload("b2", "req-concurrent", MemberOperatorOp::ListMembers);

        let first = tokio::spawn({
            let seams = Arc::clone(&seams);
            let request = request.clone();
            async move { serve_member_operator_request(seams.as_ref(), &request, sender()).await }
        });
        gate.entered.notified().await;

        let duplicate = serve_member_operator_request(seams.as_ref(), &request, sender()).await;
        let UpcallToolOutcome::DurabilityFailure(failure) = decode_tool_outcome(&duplicate) else {
            panic!("a concurrent Pending duplicate must become indeterminate");
        };
        assert_eq!(
            failure.failure_kind,
            super::super::member_upcall::UpcallDurabilityFailureKind::Indeterminate
        );

        gate.release.notify_one();
        let original = first.await.expect("original serving task");
        assert_eq!(
            original, duplicate,
            "the executing owner must return the durable terminal CAS winner"
        );
        assert_eq!(
            seams.executions.load(Ordering::SeqCst),
            1,
            "the request effect has exactly one executor"
        );

        let replay = serve_member_operator_request(seams.as_ref(), &request, sender()).await;
        assert_eq!(replay, duplicate, "the winning terminal remains immutable");
        assert_eq!(seams.executions.load(Ordering::SeqCst), 1);
    }

    /// Once an effect has run, terminal persistence failure must never leak a
    /// success. The durable row remains Pending; the next delivery converts
    /// it to one stable indeterminate terminal without re-executing.
    #[tokio::test]
    async fn post_effect_store_failure_leaves_pending_then_stable_indeterminate() {
        let seams = SpySeams::new(vec![], Some(record())).with_terminalize_failures(1);
        let request = payload(
            "b2",
            "req-post-effect-store-failure",
            MemberOperatorOp::ListMembers,
        );

        let first = serve_member_operator_request(&seams, &request, sender()).await;
        assert!(
            matches!(
                first.outcome,
                MemberOperatorOutcome::Rejected {
                    cause: BridgeRejectionCause::Unavailable,
                    ..
                }
            ),
            "unpersisted terminal may never be reported as Completed"
        );
        assert_eq!(seams.executions.load(Ordering::SeqCst), 1);
        let rows = seams
            .ledger
            .list_member_operator_requests(&seams.mob_id)
            .await
            .expect("list durable Pending");
        assert_eq!(rows.len(), 1);
        assert!(matches!(
            rows[0].state,
            MobMemberOperatorRequestState::Pending
        ));

        let recovered = serve_member_operator_request(&seams, &request, sender()).await;
        let UpcallToolOutcome::DurabilityFailure(failure) = decode_tool_outcome(&recovered) else {
            panic!("recovered Pending must become indeterminate");
        };
        assert_eq!(
            failure.failure_kind,
            super::super::member_upcall::UpcallDurabilityFailureKind::Indeterminate
        );
        assert_eq!(seams.executions.load(Ordering::SeqCst), 1);

        let replay = serve_member_operator_request(&seams, &request, sender()).await;
        assert_eq!(replay, recovered, "indeterminate terminal is immutable");
        assert_eq!(seams.executions.load(Ordering::SeqCst), 1);
    }

    /// Fence is part of the durable key, not merely an admission field. A
    /// reused request id under a same-generation refence cannot replay or
    /// conflict with the prior fence's terminal.
    #[tokio::test]
    async fn request_id_is_scoped_by_generation_and_fence() {
        let seams = SpySeams::new(vec![], Some(record()));
        let first = payload("b2", "req-refenced", MemberOperatorOp::ListMembers);
        let _first_reply = serve_member_operator_request(&seams, &first, sender()).await;

        let mut refenced = payload("b2", "req-refenced", MemberOperatorOp::MobListFlows);
        refenced.requester_fence_token = 2;
        let _second_reply = serve_member_operator_request(&seams, &refenced, sender()).await;

        assert_eq!(seams.executions.load(Ordering::SeqCst), 2);
        let rows = seams
            .ledger
            .list_member_operator_requests(&seams.mob_id)
            .await
            .expect("list request rows");
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].fence_token, 1);
        assert_eq!(rows[1].fence_token, 2);
        assert_ne!(rows[0].op_digest, rows[1].op_digest);
    }

    /// One request key can never name two operations. The conflict does not
    /// overwrite the first terminal row, and neither the conflict nor a later
    /// original replay executes again.
    #[tokio::test]
    async fn conflicting_operation_digest_never_executes_or_overwrites_original() {
        let seams = SpySeams::new(vec![], Some(record()));
        let original = payload("b2", "req-conflict", MemberOperatorOp::ListMembers);
        let first = serve_member_operator_request(&seams, &original, sender()).await;
        assert_eq!(seams.executions.load(Ordering::SeqCst), 1);

        let conflicting = payload("b2", "req-conflict", MemberOperatorOp::MobListFlows);
        let conflict_reply = serve_member_operator_request(&seams, &conflicting, sender()).await;
        let UpcallToolOutcome::DurabilityFailure(failure) = decode_tool_outcome(&conflict_reply)
        else {
            panic!("digest conflict must return a durability failure");
        };
        assert_eq!(
            failure.failure_kind,
            super::super::member_upcall::UpcallDurabilityFailureKind::RequestConflict
        );
        assert_eq!(seams.executions.load(Ordering::SeqCst), 1);

        let replayed = serve_member_operator_request(&seams, &original, sender()).await;
        assert_eq!(
            first, replayed,
            "conflict must not replace original terminal"
        );
        assert_eq!(seams.executions.load(Ordering::SeqCst), 1);
    }

    /// Durable terminals are retained beyond the former 1,024-entry cache
    /// bound. Replaying the oldest request remains a no-execution hit.
    #[tokio::test]
    async fn durable_request_ledger_retains_more_than_1024_terminals() {
        const REQUESTS: usize = crate::store::MEMBER_OPERATOR_REQUEST_MAX_PER_INCARNATION + 1;
        let seams = SpySeams::new(vec![], Some(record()));
        let mut oldest = None;
        for index in 0..REQUESTS {
            let mut request = payload(
                "b2",
                &format!("req-retained-{index:04}"),
                MemberOperatorOp::ListMembers,
            );
            if index == crate::store::MEMBER_OPERATOR_REQUEST_MAX_PER_INCARNATION {
                // The durable ledger is globally wider than the former cache,
                // while each exact identity/generation/fence incarnation
                // retains its independent fail-closed storage quota.
                request.requester_fence_token = 2;
            }
            let reply = serve_member_operator_request(&seams, &request, sender()).await;
            if index == 0 {
                oldest = Some(reply);
            }
        }
        assert_eq!(seams.executions.load(Ordering::SeqCst), REQUESTS);
        assert_eq!(
            seams
                .ledger
                .list_member_operator_requests(&seams.mob_id)
                .await
                .expect("list retained requests")
                .len(),
            REQUESTS,
            "no capacity eviction"
        );

        let oldest_request = payload("b2", "req-retained-0000", MemberOperatorOp::ListMembers);
        let replayed = serve_member_operator_request(&seams, &oldest_request, sender()).await;
        assert_eq!(oldest.expect("oldest reply"), replayed);
        assert_eq!(seams.executions.load(Ordering::SeqCst), REQUESTS);
    }
}
