//! One trusted local terminal and one fresh, exclusively held session.
//! The host stops between turns for review. Core makes and executes the decision.

use super::Result;
use async_trait::async_trait;
use meerkat::governed_realm::stock::StockPrincipals;
use meerkat_connect::provisioning::Connector;
use meerkat_core::{
    Config, DecisionGovernanceConfig, SessionId, SessionRuntimeBindings,
    approval::{
        ApprovalAssurance, ApprovalConsentDeliveryState,
        consent::{
            AuthenticatedApprover, ConsentEligibility, ConsentEligibilityAnswer, ConsentIneligible,
            HostAuthenticationScope,
        },
        decision::{
            AttestedDecision, DecisionEvidence, DecisionIngress, DecisionPhase,
            DecisionPrincipalKey, DecisionReference, DecisionStage, PresentationAudience,
            PresentationRecord, StoredDecision,
        },
    },
    connection::RealmId,
    tool_grant::ToolGrantSubject,
};
use meerkat_runtime::{
    MeerkatMachine,
    decision::{
        DecisionApproverCurrentness, DecisionExecutor, DecisionExecutorLoop, DurableDecisionService,
    },
    store::SqliteRuntimeStore,
    tool_grant::{
        ToolGrantIssueBody, ToolGrantRequestHost, ToolGrantRequestNotice, ToolGrantRequestNotices,
        ToolGrantRequestOrigin, ToolGrantRequestPolicy, ToolGrantRevocation,
        ToolGrantSubjectObserver, ToolGrantSubjectPresence,
    },
};
use std::{
    io::{self, Write},
    path::Path,
    sync::Arc,
    time::UNIX_EPOCH,
};

fn now_ms() -> Result<u64> {
    Ok(UNIX_EPOCH.elapsed()?.as_millis().try_into()?)
}

// Like Core's local stdio operator, identify the OS user and attest only
// device trust. The policy snapshot lasts for this single invocation.
#[derive(Clone)]
struct Terminal {
    realm: RealmId,
    subject: ToolGrantSubject,
    requester: DecisionPrincipalKey,
    operator: AuthenticatedApprover,
    policy: DecisionGovernanceConfig,
    channel: DecisionReference,
}

impl ConsentEligibility for Terminal {
    fn check_current(&self) -> std::result::Result<(), ConsentIneligible> {
        let user =
            StockPrincipals::for_local_operator(&self.realm).map_err(|_| ConsentIneligible)?;
        if self
            .policy
            .lists(ToolGrantRequestPolicy::DEFAULT_APPROVER_ID)
            && &user.operator == self.operator.principal()
        {
            Ok(())
        } else {
            Err(ConsentIneligible)
        }
    }
}

impl DecisionApproverCurrentness for Terminal {
    fn approver_answer(&self, decision: &StoredDecision) -> ConsentEligibilityAnswer {
        let ours = matches!(
            decision.outcome.as_ref().map(|o| &o.evidence),
            Some(DecisionEvidence::Human {
                principal,
                assurance: ApprovalAssurance::DeviceTrusted,
                authentication_scope_digest: Some(scope),
                ..
            }) if principal == self.operator.principal()
                && self.operator.authentication_scope().is_some_and(|s| s.digest() == *scope)
        );
        if ours
            && decision.descriptor.approver_id.as_str()
                == ToolGrantRequestPolicy::DEFAULT_APPROVER_ID
            && self.check_current().is_ok()
        {
            ConsentEligibilityAnswer::Eligible(Arc::new(self.clone()))
        } else {
            ConsentEligibilityAnswer::Refused
        }
    }
}

#[async_trait]
impl ToolGrantSubjectObserver for Terminal {
    async fn presence(&self, subject: &ToolGrantSubject) -> ToolGrantSubjectPresence {
        if subject == &self.subject {
            ToolGrantSubjectPresence::Held {
                current_run: None,
                life: None,
            }
        } else {
            ToolGrantSubjectPresence::Unknown
        }
    }
}

#[async_trait]
impl ToolGrantRequestNotices for Terminal {
    async fn deliver(&self, _: &ToolGrantRequestNotice) -> Option<ApprovalConsentDeliveryState> {
        // The host explicitly continues the same agent. A conversational turn
        // is not durable admission of a native notification.
        None
    }
}

pub(super) struct Grants {
    pub machine: Arc<MeerkatMachine>,
    pub bindings: SessionRuntimeBindings,
    terminal: Arc<Terminal>,
    decisions: DurableDecisionService,
}

impl Grants {
    pub(super) async fn open(root: &Path, config: &Config) -> Result<Self> {
        let realm = RealmId::parse("connect")?;
        let principals = StockPrincipals::for_local_operator(&realm)?;
        let session = SessionId::new();
        let channel = DecisionReference::new(format!("connect-terminal:{session}"))?;
        let terminal = Arc::new(Terminal {
            realm,
            subject: ToolGrantSubject::session(session.clone()),
            requester: DecisionPrincipalKey::of(&principals.executor)?,
            operator: AuthenticatedApprover::new(
                principals.operator,
                ApprovalAssurance::DeviceTrusted,
            )?
            .with_authentication_scope(HostAuthenticationScope::new(channel.as_str().to_owned())),
            policy: config
                .governance
                .as_ref()
                .map(|g| g.decisions.clone())
                .unwrap_or_default(),
            channel,
        });
        terminal.check_current()?;
        let store = SqliteRuntimeStore::new(root.join("runtime.sqlite3"))?;
        let machine = Arc::new(MeerkatMachine::persistent_without_blobs(Arc::new(store))?);
        let decisions = DurableDecisionService::new(Arc::new(
            meerkat_store::SqliteDecisionStore::in_store_path(root),
        ));
        machine.set_tool_grant_request_host(Some(ToolGrantRequestHost {
            decisions: decisions.clone(),
            policy: ToolGrantRequestPolicy::default(),
            requester: terminal.requester.clone(),
            subjects: Some(terminal.clone()),
        }));
        let bindings = machine.prepare_bindings(session).await?;
        Ok(Self {
            machine,
            bindings,
            terminal,
            decisions,
        })
    }

    pub(super) fn outstanding(&self) -> Result<usize> {
        Ok(self
            .machine
            .list_tool_grant_requests(&self.decisions, &self.terminal.subject, false)?
            .len())
    }

    pub(super) fn pending(&self, offer: &Connector) -> Result<StoredDecision> {
        let requests = self.machine.list_tool_grant_requests(
            &self.decisions,
            &self.terminal.subject,
            false,
        )?;
        // One turn can ask for several connectors. Require an unambiguous
        // decision for this exact target before checking the review terms.
        let target = offer.target();
        let mut matching = requests
            .into_iter()
            .filter(|(_, body)| body.target == target);
        let (Some((held, body)), None) = (matching.next(), matching.next()) else {
            return Err("Expected one outstanding request for this connector".into());
        };
        if held.state.phase != DecisionPhase::Open
            || held.state.stage != DecisionStage::Human
            || held.descriptor.approver_id.as_str() != ToolGrantRequestPolicy::DEFAULT_APPROVER_ID
            || held.descriptor.requester != self.terminal.requester
            || body.subject != self.terminal.subject
            || body.subject_life.is_some()
            || body.reason != Some(offer.reason())
            || body.duration_ms != offer.duration_ms
            || body.run_scope.is_some()
            || !matches!(&body.origin, ToolGrantRequestOrigin::Agent { call_id, .. } if !call_id.trim().is_empty())
        {
            return Err("The open decision does not match the reviewed connector request".into());
        }
        Ok(held)
    }

    fn current(&self, held: &StoredDecision) -> Result<StoredDecision> {
        let row = self.decisions.get(&held.decision_id)?;
        if row.descriptor != held.descriptor
            || ToolGrantIssueBody::of(&row)?.subject != self.terminal.subject
            || row.descriptor.approver_id.as_str() != ToolGrantRequestPolicy::DEFAULT_APPROVER_ID
        {
            return Err("Decision is not the held request for this session".into());
        }
        Ok(row)
    }

    pub(super) fn present(&self, held: &StoredDecision) -> Result<()> {
        self.terminal.check_current()?;
        let row = self.current(held)?;
        if row.state.phase != DecisionPhase::Open {
            return Err("The grant request is no longer open".into());
        }
        let rendering = &row.descriptor.rendering;
        // Quote the complete canonical rendering, escaping terminal controls.
        let mut screen = io::stderr().lock();
        writeln!(
            screen,
            "Grant request {}\n{:?}",
            row.decision_id,
            rendering.as_str()
        )?;
        screen.flush()?;
        self.decisions.present(
            &row.decision_id,
            &PresentationRecord::complete(
                PresentationAudience::Approver {
                    approver_id: row.descriptor.approver_id.clone(),
                },
                rendering,
                None,
                self.terminal.channel.clone(),
                DecisionReference::new(format!("review:{}", row.decision_id))?,
                now_ms()?,
            ),
        )?;
        Ok(())
    }

    pub(super) async fn decide(&self, held: &StoredDecision, approve: bool) -> Result<()> {
        let observed = now_ms()?;
        let row = self.current(held)?;
        if !row.presentations.iter().any(|p| {
            p.channel_ref == self.terminal.channel && p.is_complete_for(&row.descriptor.rendering)
        }) {
            return Err("Review the complete request on this terminal before deciding".into());
        }
        if self
            .machine
            .session_registration_witness_for_bindings(&self.bindings)
            .await
            .is_none()
        {
            return Err("The requesting session is no longer registered".into());
        }
        let decision = AttestedDecision::new(
            self.terminal.operator.clone(),
            DecisionIngress::new("connect-terminal")?,
            DecisionReference::new(format!("answer:{}", row.decision_id))?,
            observed,
            row.descriptor.approver_id.clone(),
            row.descriptor.rendering.subject_digest(),
            approve,
        )?;
        self.decisions
            .decide(&row.decision_id, &decision, self.terminal.as_ref())?;
        if approve {
            let executor: Arc<dyn DecisionExecutor> = Arc::new(
                self.machine
                    .tool_grant_issue_executor(self.terminal.clone(), self.terminal.clone())?,
            );
            let mut executors = DecisionExecutorLoop::start(
                self.decisions.clone(),
                [executor],
                self.terminal.clone(),
            )?;
            executors.pass().await;
        }
        let expected = if approve {
            DecisionPhase::Executed
        } else {
            DecisionPhase::Rejected
        };
        if self.current(held)?.state.phase != expected {
            return Err("The grant decision did not reach the expected phase".into());
        }
        Ok(())
    }

    /// Retire the whole session even if a failed attachment or uncertain
    /// decision left the caller without a usable receipt.
    pub(super) async fn close(&self) -> Result<()> {
        self.machine.set_tool_grant_request_host(None);
        self.machine
            .end_tool_grants_of(
                &self.terminal.subject,
                ToolGrantRevocation {
                    actor: Some(self.terminal.operator.principal().id.as_str().to_owned()),
                    reason: Some("Local Connect session ending".to_owned()),
                },
            )
            .await?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use meerkat_connect::provisioning::{ContentDigest, DeclaredEffect, Id};
    use meerkat_core::{
        RunId,
        approval::decision::DecisionNotice,
        tool_grant::{ToolGrantAgentRequest, ToolGrantId},
    };
    use meerkat_runtime::tool_grant::{
        StoredToolGrant, ToolGrantClock, ToolGrantClockError, ToolGrantStatus,
    };
    use std::time::Duration;

    fn offer(name: &str) -> Connector {
        Connector {
            manifest: ContentDigest::of_bytes(b"reviewed"),
            server: Id::new("launch").unwrap(),
            operation: Id::new(name).unwrap(),
            tool: format!("launch_{name}"),
            effect: DeclaredEffect::Read,
            description: "Read a launch update".into(),
            duration_ms: 600_000,
        }
    }

    async fn ask(grants: &Grants, connector: &Connector) {
        grants
            .bindings
            .tool_grants()
            .unwrap()
            .request_grant(ToolGrantAgentRequest {
                target: &connector.target(),
                duration: Duration::from_millis(connector.duration_ms),
                reason: Some(&connector.reason()),
                run_id: &RunId::new(),
                call_id: "call-1",
            })
            .await
            .unwrap();
    }

    struct FixedClock(u64);

    impl ToolGrantClock for FixedClock {
        fn now_ms(&self) -> std::result::Result<u64, ToolGrantClockError> {
            Ok(self.0)
        }
    }

    async fn listed(grants: &Grants) -> Result<Vec<StoredToolGrant>> {
        let list = grants
            .machine
            .list_tool_grants(&grants.terminal.subject, None)
            .await?;
        assert!(list.unreadable.is_empty());
        Ok(list.grants)
    }

    async fn only_grant(grants: &Grants) -> Result<StoredToolGrant> {
        let [row]: [StoredToolGrant; 1] = listed(grants)
            .await?
            .try_into()
            .map_err(|_| "Expected exactly one grant")?;
        Ok(row)
    }

    async fn first_grant(grants: &Grants) -> Result<(Connector, StoredDecision, StoredToolGrant)> {
        let mut read = offer("today");
        // Advance the grant clock within the decision executor's real-time lease.
        read.duration_ms = 100;
        grants
            .machine
            .set_tool_grant_clock(Arc::new(FixedClock(now_ms()?)));
        ask(grants, &read).await;
        let held = grants.pending(&read)?;
        grants.present(&held)?;
        grants.decide(&held, true).await?;
        assert_eq!(grants.outstanding()?, 0);
        let row = only_grant(grants).await?;
        assert_eq!(
            row.record.grant_id,
            ToolGrantId::approved(&held.decision_id)
        );
        assert_eq!(row.status, ToolGrantStatus::Active);
        Ok((read, held, row))
    }

    async fn expire(grants: &Grants, active: &StoredToolGrant) -> Result<StoredToolGrant> {
        grants
            .machine
            .set_tool_grant_clock(Arc::new(FixedClock(active.expires_at_ms)));
        let row = only_grant(grants).await?;
        assert_eq!(row.record, active.record);
        assert_eq!(row.status, ToolGrantStatus::Expired);
        assert_eq!(row.ended_at_ms, Some(active.expires_at_ms));
        Ok(row)
    }

    async fn deny_fresh_request(
        grants: &Grants,
        read: &Connector,
        previous: &StoredDecision,
    ) -> Result<StoredDecision> {
        ask(grants, read).await;
        let next = grants.pending(read)?;
        assert_ne!(next.decision_id, previous.decision_id);
        assert_eq!(grants.outstanding()?, 1);
        grants.present(&next)?;
        grants.decide(&next, false).await?;
        assert_eq!(grants.current(&next)?.state.phase, DecisionPhase::Rejected);
        assert_eq!(grants.outstanding()?, 0);
        Ok(next)
    }

    #[tokio::test]
    async fn denying_new_requests_preserves_the_active_then_expired_grant() -> Result<()> {
        let root = tempfile::tempdir()?;
        let grants = Grants::open(root.path(), &Config::default()).await?;
        let (read, original, active) = first_grant(&grants).await?;
        let denied = deny_fresh_request(&grants, &read, &original).await?;
        assert_eq!(only_grant(&grants).await?, active);
        let expired = expire(&grants, &active).await?;
        deny_fresh_request(&grants, &read, &denied).await?;
        assert_eq!(only_grant(&grants).await?, expired);
        assert_eq!(
            grants.current(&original)?.state.phase,
            DecisionPhase::Executed
        );
        grants.close().await
    }

    #[tokio::test]
    async fn reapproval_after_expiry_requires_fresh_review_and_a_new_grant() -> Result<()> {
        let root = tempfile::tempdir()?;
        let grants = Grants::open(root.path(), &Config::default()).await?;
        let (read, original, active) = first_grant(&grants).await?;
        let expired = expire(&grants, &active).await?;
        ask(&grants, &read).await;
        let next = grants.pending(&read)?;
        assert_ne!(next.decision_id, original.decision_id);
        assert!(grants.decide(&next, true).await.is_err());
        assert_eq!(grants.current(&next)?.state.phase, DecisionPhase::Open);
        assert_eq!(only_grant(&grants).await?, expired);
        grants.present(&next)?;
        grants.decide(&next, true).await?;
        assert_eq!(grants.current(&next)?.state.phase, DecisionPhase::Executed);
        assert_eq!(grants.outstanding()?, 0);
        let rows = listed(&grants).await?;
        assert_eq!(rows.len(), 2);
        assert!(rows.contains(&expired));
        let issued = rows
            .iter()
            .find(|row| row.record.grant_id == ToolGrantId::approved(&next.decision_id))
            .ok_or("Missing fresh grant for the new decision")?;
        assert_ne!(issued.record.grant_id, expired.record.grant_id);
        assert_eq!(issued.record.subject, grants.terminal.subject);
        assert_eq!(issued.record.target, read.target());
        assert_eq!(issued.status, ToolGrantStatus::Active);
        assert_eq!(issued.issued_at_ms, expired.expires_at_ms);
        assert_eq!(issued.expires_at_ms, issued.issued_at_ms + read.duration_ms);
        grants.close().await
    }

    #[tokio::test]
    async fn the_presented_request_executes_once_and_revokes() -> Result<()> {
        let root = tempfile::tempdir()?;
        let grants = Grants::open(root.path(), &Config::default()).await?;
        let read = offer("today");
        ask(&grants, &read).await;
        let mut other = read.clone();
        other.manifest = ContentDigest::of_bytes(b"replacement");
        assert!(grants.pending(&other).is_err());
        let held = grants.pending(&read)?;
        assert!(grants.decide(&held, true).await.is_err());
        grants.present(&held)?;
        grants.decide(&held, true).await?;
        assert!(grants.decide(&held, true).await.is_err());
        let row = grants.current(&held)?;
        assert_eq!(row.state.phase, DecisionPhase::Executed);
        assert_eq!(row.state.notice, DecisionNotice::Owed);
        assert!(row.notice_receipt.is_none());
        let second = offer("tomorrow");
        ask(&grants, &second).await;
        let next = grants.pending(&second)?;
        grants.present(&next)?;
        grants.decide(&next, true).await?;
        grants.close().await?;
        grants.close().await?;
        let list = grants
            .machine
            .list_tool_grants(&grants.terminal.subject, None)
            .await?;
        assert_eq!(list.grants.len(), 2);
        assert!(
            list.grants
                .iter()
                .all(|g| g.status == ToolGrantStatus::Revoked)
        );
        Ok(())
    }

    #[tokio::test]
    async fn requests_for_other_connectors_are_independent() -> Result<()> {
        let root = tempfile::tempdir()?;
        let grants = Grants::open(root.path(), &Config::default()).await?;
        let read = offer("today");
        let mut second = offer("calendar");
        second.server = Id::new("calendar").unwrap();
        ask(&grants, &read).await;
        ask(&grants, &second).await;
        let held = grants.pending(&read)?;
        let waiting = grants.pending(&second)?;
        assert_ne!(held.decision_id, waiting.decision_id);
        grants.present(&held)?;
        grants.decide(&held, false).await?;
        assert_eq!(grants.current(&held)?.state.phase, DecisionPhase::Rejected);
        assert!(
            grants
                .machine
                .list_tool_grants(&grants.terminal.subject, None)
                .await?
                .grants
                .is_empty()
        );
        assert_eq!(grants.pending(&second)?.decision_id, waiting.decision_id);
        assert!(grants.pending(&read).is_err());
        grants.present(&waiting)?;
        grants.decide(&waiting, true).await?;
        grants.close().await?;
        Ok(())
    }

    #[tokio::test]
    async fn a_second_request_for_the_same_target_prevents_selection() -> Result<()> {
        let root = tempfile::tempdir()?;
        let grants = Grants::open(root.path(), &Config::default()).await?;
        let read = offer("today");
        ask(&grants, &read).await;
        grants.machine.request_tool_grant(
            &grants.decisions,
            &ToolGrantRequestPolicy::default(),
            meerkat_runtime::tool_grant::ToolGrantIssueRequest {
                subject: grants.terminal.subject.clone(),
                target: read.target(),
                duration: Duration::from_millis(read.duration_ms),
                run_scope: None,
                reason: Some(read.reason()),
                origin: ToolGrantRequestOrigin::Host {
                    request_id: "operator-request".into(),
                },
                requester: grants.terminal.requester.clone(),
                subject_life: None,
            },
        )?;
        assert!(grants.pending(&read).is_err());
        Ok(())
    }

    #[tokio::test]
    async fn explicit_empty_role_list_disables_the_operator() -> Result<()> {
        let root = tempfile::tempdir()?;
        let mut config = Config::default();
        config
            .governance
            .get_or_insert_with(Default::default)
            .decisions
            .operator_approver_ids
            .clear();
        assert!(Grants::open(root.path(), &config).await.is_err());
        Ok(())
    }
}
