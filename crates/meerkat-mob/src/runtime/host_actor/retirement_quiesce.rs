//! The quiesce of a placed member that its mob is retiring
//! (`BridgeCommand::QuiesceMember`).
//!
//! The mob removes a retiring member from its peers' trust before it asks
//! the member's host to release it, and a peer drops a frame from a sender
//! it no longer trusts. What the member's session owes its peers (the answer
//! for a message or a request it accepted and ends before a run finished
//! with it) must therefore leave the host while that trust still stands.
//! This command is the host's part: the mob sends it before its trust
//! cleanups, and the host
//!
//! 1. ends the work the member's session has admitted (the cancels a
//!    retirement runs before it ends a session),
//! 2. detaches the member's peer ingress, so nothing more is admitted,
//! 3. runs the cancels again, for what was admitted between the two, and
//! 4. has the runtime send what the session still owes, through the
//!    member's comms runtime, and waits until none of those sends is in
//!    flight or the retirement's one named bound for them has passed.
//!
//! It archives nothing and releases nothing: the member's residency stands
//! until `ReleaseMember`, which ends the session. Sent again for the same
//! residency it finds nothing left to end and nothing owed.

use std::sync::Arc;
use std::time::Instant;

use meerkat_contracts::wire::supervisor_bridge::{
    BridgeMemberQuiesceOutcome, BridgeMemberQuiescedResponse, BridgeQuiesceMemberPayload,
    BridgeRejectionCause, BridgeReply,
};
use meerkat_core::agent::CommsRuntime as CoreCommsRuntime;
use meerkat_core::interaction::PeerInputCandidate;
use meerkat_core::service::SessionError;
use meerkat_core::types::SessionId;

use super::MobHostActor;
use crate::runtime::host_reply::HostBridgeReply;
use crate::runtime::provisioner::{
    MEMBER_RETIRE_OWED_ANSWER_SEND_WAIT, MEMBER_RETIRE_TOTAL_TIMEOUT,
};

impl MobHostActor {
    /// Serve `QuiesceMember`: rung-0 host admission, then the residency the
    /// payload names against this host's materialized row, then the quiesce.
    pub(super) async fn serve_quiesce_member_candidate(
        &mut self,
        candidate: &PeerInputCandidate,
        payload: BridgeQuiesceMemberPayload,
    ) {
        let reply_address = payload.supervisor.address.clone();
        if !self
            .admit_host_command(
                candidate,
                &payload.mob_id,
                payload.epoch,
                payload.binding_generation,
                &reply_address,
            )
            .await
        {
            return;
        }
        match self.quiesce_retiring_member(&payload).await {
            Ok(outcome) => {
                let reply = BridgeReply::MemberQuiesced(BridgeMemberQuiescedResponse::new(
                    payload.agent_identity.clone(),
                    payload.generation,
                    outcome,
                ));
                self.send_reply(
                    candidate,
                    HostBridgeReply::completed(reply),
                    Some(reply_address.as_str()),
                )
                .await;
            }
            Err((cause, reason)) => {
                self.send_failure(candidate, cause, reason, Some(reply_address.as_str()))
                    .await;
            }
        }
    }

    /// The quiesce itself. `NotLive` where this host holds no materialized
    /// row or no live runtime for the member: nothing was admitted that could
    /// be ended here. A row of another incarnation is refused `StaleFence`.
    async fn quiesce_retiring_member(
        &self,
        payload: &BridgeQuiesceMemberPayload,
    ) -> Result<BridgeMemberQuiesceOutcome, (BridgeRejectionCause, String)> {
        let Some(materializer) = self.materializer.as_ref() else {
            return Err((
                BridgeRejectionCause::Unavailable,
                "host composed without a member substrate".to_string(),
            ));
        };
        let record = self
            .persistence
            .load(&payload.mob_id)
            .await
            .map_err(|error| {
                (
                    BridgeRejectionCause::Unavailable,
                    format!("quiesce member: binding record load failed: {error}"),
                )
            })?;
        let Some(row) = record
            .as_ref()
            .and_then(|record| record.materialized.get(&payload.agent_identity))
        else {
            return Ok(BridgeMemberQuiesceOutcome::NotLive);
        };
        if row.generation != payload.generation || row.fence_token != payload.fence_token {
            return Err((
                BridgeRejectionCause::StaleFence,
                "quiesce member rejected: another incarnation of the member is materialized"
                    .to_string(),
            ));
        }
        let session_id = SessionId::parse(&row.session_id).map_err(|error| {
            (
                BridgeRejectionCause::Internal,
                format!("quiesce member: recorded session id is invalid: {error}"),
            )
        })?;
        let Some(live) = materializer.live_runtime(&session_id).cloned() else {
            return Ok(BridgeMemberQuiesceOutcome::NotLive);
        };
        let runtime_adapter = Arc::clone(&materializer.substrate().runtime_adapter);
        let comms = Arc::clone(&live.runtime) as Arc<dyn CoreCommsRuntime>;
        let deadline = Instant::now() + MEMBER_RETIRE_TOTAL_TIMEOUT;

        let cancels_failed = |stage: &'static str, error: SessionError| {
            (
                BridgeRejectionCause::Internal,
                format!("quiesce member: the cancels {stage} failed: {error}"),
            )
        };
        materializer
            .cancel_admitted_work_before_retire_until(&session_id, deadline)
            .await
            .map_err(|error| cancels_failed("before the ingress detach", error))?;
        match runtime_adapter
            .update_peer_ingress_context(&session_id, false, None)
            .await
        {
            Ok(_)
            | Err(
                meerkat_runtime::RuntimeDriverError::NotFound { .. }
                | meerkat_runtime::RuntimeDriverError::Destroyed
                | meerkat_runtime::RuntimeDriverError::NotReady { .. },
            ) => {}
            Err(error) => {
                return Err((
                    BridgeRejectionCause::Internal,
                    format!("quiesce member: the ingress detach failed: {error}"),
                ));
            }
        }
        materializer
            .cancel_admitted_work_before_retire_until(&session_id, deadline)
            .await
            .map_err(|error| cancels_failed("after the ingress detach", error))?;

        // The detach is of the ingress only: the member's own sends still
        // leave. The peers still trust the member, so what the session owes
        // them is sent now, and waited for within the one named bound.
        let sent_and_waited = async {
            runtime_adapter
                .send_owed_peer_end_answers_before_wire_removal(&session_id, &comms)
                .await;
            runtime_adapter
                .wait_owed_peer_end_answer_sends(&session_id)
                .await;
        };
        Ok(
            match tokio::time::timeout(MEMBER_RETIRE_OWED_ANSWER_SEND_WAIT, sent_and_waited).await {
                Ok(()) => BridgeMemberQuiesceOutcome::Settled,
                Err(_) => {
                    tracing::warn!(
                        %session_id,
                        "a retiring placed member's owed peer answers were still being sent at \
                         the bound; the quiesce answers that they are outstanding"
                    );
                    BridgeMemberQuiesceOutcome::SendsOutstanding
                }
            },
        )
    }
}
