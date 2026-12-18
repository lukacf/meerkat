//! One local operator reviews an immutable proposal from a tracked turn or a completed run.
//! Meta owns expiry and settlement. A restored audit entry cannot release a file.

use super::{ContentDigest, Result, release_run};
use meerkat_mobkit::{
    GatingDecideRequest, GatingDecision, GatingDecisionResult, GatingEvaluateRequest, GatingOrigin,
    GatingOutcome, GatingPendingEntry, GatingRiskTier, GatingWithdrawRequest, UnifiedRuntime,
    identity_first::{AgentIdentity, DeliveryScope, TurnOutcome, TurnOutput, TurnTicket},
};

const OPERATOR: &str = "local-operator";

// Keep this with the reviewed bytes. Only hold constructs one, and decide consumes it.
pub(super) struct Gate {
    pending: GatingPendingEntry,
    source: Source,
}

pub(super) enum Source {
    Turn {
        scope: DeliveryScope,
        ticket: TurnTicket,
    },
    Run(release_run::Evidence),
}

impl Source {
    async fn current(&self, runtime: &UnifiedRuntime) -> bool {
        match self {
            Self::Turn { scope, ticket } => current_scope(runtime, scope.identity(), *ticket)
                .await
                .is_ok_and(|live| live == *scope),
            Self::Run(evidence) => evidence.current(runtime).await,
        }
    }
}

async fn current_scope(
    runtime: &UnifiedRuntime,
    member: &AgentIdentity,
    ticket: TurnTicket,
) -> Result<DeliveryScope> {
    let identities = runtime
        .identity_runtime()
        .ok_or("missing Meta identity runtime")?;
    match identities.turn_outcome(member, ticket) {
        TurnOutcome::Completed {
            output:
                TurnOutput::Text {
                    text,
                    truncated: false,
                },
        } if !text.is_empty() => {}
        _ => return Err("expected a complete text proposal from this member and turn".into()),
    }
    Ok(identities.capture_delivery_scope(member).await?)
}

pub(super) async fn hold(
    runtime: &UnifiedRuntime,
    member: &str,
    digest: &str,
    source: Source,
) -> Result<Gate> {
    let identity = AgentIdentity::parse(member)?;
    if member == OPERATOR {
        return Err("invalid release proposer".into());
    }
    let interaction = match &source {
        Source::Turn { scope, ticket } if scope.identity() == &identity => ticket.to_string(),
        Source::Turn { .. } => return Err("different proposer".into()),
        Source::Run(receipt) if receipt.member() == member => receipt.interaction(),
        Source::Run(_) => return Err("different workflow proposer".into()),
    };
    let action = format!(
        "publish_local_file:sha256:{}",
        ContentDigest::parse(digest)?
    );
    if !source.current(runtime).await {
        return Err("publication source changed".into());
    }
    let origin = GatingOrigin {
        mob_id: None,
        identity: member.to_owned(),
        conversation_id: None,
        interaction_id: Some(interaction),
    };
    let evaluation = runtime
        .evaluate_gating_action_with_origin(
            GatingEvaluateRequest {
                action: action.clone(),
                actor_id: member.to_owned(),
                risk_tier: GatingRiskTier::R3,
                rationale: None,
                requested_approver: Some(OPERATOR.to_owned()),
                approval_recipient: None,
                approval_channel: None,
                approval_timeout_ms: Some(10 * 60 * 1_000),
                entity: None,
                topic: None,
            },
            Some(origin.clone()),
        )
        .await;
    if evaluation.outcome != GatingOutcome::PendingApproval
        || evaluation.risk_tier != GatingRiskTier::R3
        || evaluation.fallback_reason.is_some()
        || evaluation.action != action
        || evaluation.actor_id != member
    {
        return Err("Meta did not hold this publication for R3 review".into());
    }
    let pending_id = evaluation.pending_id.ok_or("missing Meta approval ID")?;
    let pending = runtime
        .list_gating_pending()
        .await
        .into_iter()
        .find(|entry| {
            entry.pending_id == pending_id
                && entry.action_id == evaluation.action_id
                && entry.action == action
                && entry.actor_id == member
                && entry.risk_tier == GatingRiskTier::R3
                && entry.origin.as_ref() == Some(&origin)
                && entry.requested_approver.as_deref() == Some(OPERATOR)
                && entry.approval_recipient.is_none()
                && entry.approval_channel.is_none()
                && entry.approval_route_id.is_none()
                && entry.approval_delivery_id.is_none()
        })
        .ok_or("could not verify the pending Meta publication")?;
    Ok(Gate { pending, source })
}

async fn check_pending(runtime: &UnifiedRuntime, gate: &Gate) -> Result<()> {
    if !runtime.list_gating_pending().await.contains(&gate.pending) {
        return Err("Meta no longer holds the reviewed publication".into());
    }
    Ok(())
}

pub(super) async fn withdraw(runtime: &UnifiedRuntime, gate: Gate) -> Result<()> {
    check_pending(runtime, &gate).await?;
    let pending = gate.pending;
    let result = runtime
        .withdraw_gating_action(GatingWithdrawRequest {
            pending_id: pending.pending_id.clone(),
            reason: Some("Publication review cancelled by the host".into()),
        })
        .await?;
    if result.pending_id != pending.pending_id
        || result.action_id != pending.action_id
        || result.actor_id != pending.actor_id
        || result.outcome != GatingOutcome::SafeDraft
    {
        return Err("unexpected Meta publication withdrawal".into());
    }
    if !runtime.persist_gating_state().await {
        return Err("could not confirm durable publication withdrawal".into());
    }
    Ok(())
}

pub(super) async fn decide(runtime: &UnifiedRuntime, gate: Gate, approve: bool) -> Result<()> {
    check_pending(runtime, &gate).await?;
    if !gate.source.current(runtime).await {
        withdraw(runtime, gate).await?;
        return Err("publication withdrawn because the member scope or proposal changed".into());
    }

    let pending = gate.pending;
    let result = runtime
        .decide_gating_action(GatingDecideRequest {
            pending_id: pending.pending_id.clone(),
            approver_id: OPERATOR.to_owned(),
            decision: if approve {
                GatingDecision::Approve
            } else {
                GatingDecision::Reject
            },
            reason: None,
        })
        .await?;
    if !settled(&result, &pending.pending_id, &pending.action_id, approve) {
        return Err("unexpected Meta publication decision".into());
    }
    if !runtime.persist_gating_state().await {
        return Err(
            "could not confirm durable publication decision, discarding publication".into(),
        );
    }
    // The gating owner and member lifecycle have separate locks.
    if approve && !gate.source.current(runtime).await {
        return Err("publication source changed at approval, discarding publication".into());
    }
    Ok(())
}

fn settled(result: &GatingDecisionResult, pending: &str, action: &str, approve: bool) -> bool {
    result.pending_id == pending
        && result.action_id == action
        && result.approver_id == OPERATOR
        && result.next_pending_id.is_none()
        && matches!(
            (approve, &result.decision, &result.outcome),
            (true, GatingDecision::Approve, GatingOutcome::Allowed)
                | (false, GatingDecision::Reject, GatingOutcome::SafeDraft)
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_exact_requested_terminal_decision_settles() {
        let mut result = GatingDecisionResult {
            pending_id: "pending".into(),
            action_id: "action".into(),
            approver_id: OPERATOR.into(),
            decision: GatingDecision::Approve,
            outcome: GatingOutcome::Allowed,
            decided_at_ms: 1,
            reason: None,
            next_pending_id: None,
        };
        assert!(settled(&result, "pending", "action", true));
        assert!(!settled(&result, "pending", "action", false));
        assert!(!settled(&result, "other", "action", true));
        assert!(!settled(&result, "pending", "other", true));
        result.next_pending_id = Some("successor".into());
        assert!(!settled(&result, "pending", "action", true));
        result.next_pending_id = None;
        result.outcome = GatingOutcome::SafeDraft;
        assert!(!settled(&result, "pending", "action", true));
        result.decision = GatingDecision::Reject;
        assert!(settled(&result, "pending", "action", false));
        result.approver_id = "member".into();
        assert!(!settled(&result, "pending", "action", false));
    }
}
