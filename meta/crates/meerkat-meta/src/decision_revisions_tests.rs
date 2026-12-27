//! Exercise revision extraction across real native owner reopens.
use super::*;
use crate::identity_first::AgentMemoryProvider;
use crate::memory::{
    MemoryAuthor, MemoryKind, MemoryScope, NewMemoryRecord, SqliteAgentMemoryStore,
};
use chrono::{Duration, Utc};
use meerkat::{
    CreateScheduleRequest, HostRunnableName, HostRunnableTargetBinding, IntervalTriggerSpec,
    TargetBinding, TriggerSpec, UpdateScheduleRequest,
};
use meerkat_core::{
    ApprovalActionKind, ApprovalDecision, ApprovalOwnerRef, ApprovalPrincipalId,
    ApprovalProposedAction, ApprovalRequest, ApprovalResourceId, ApprovalResourceKind,
    ApprovalResourceRef, ApprovalRisk, ApprovalService, InstructionKey, InstructionLowering,
    InstructionNamespace, InstructionRevision, InstructionRunStart, InstructionSlot, Session,
    SessionInstructionChange, SessionInstructionWrite,
};
use meerkat_store::{FileApprovalStore, SessionStore, SqliteScheduleStore, SqliteSessionStore};
use std::error::Error;

#[tokio::test]
async fn memory_correction_keeps_the_same_record_but_a_different_revision()
-> Result<(), Box<dyn Error>> {
    let dir = tempfile::tempdir()?;
    let scope = MemoryScope::Identity {
        realm: "team".into(),
        identity: "liaison".into(),
    };
    let fact = |body: &str| NewMemoryRecord {
        kind: MemoryKind::Fact,
        title: "Release".into(),
        description: String::new(),
        body: body.into(),
        tags: Vec::new(),
        evidence: Vec::new(),
        verification: None,
    };
    let store = SqliteAgentMemoryStore::open(dir.path())?;
    let first = store
        .remember_authored(&scope, fact("Thursday"), MemoryAuthor::Application)
        .await?
        .memory_id;
    let old = store
        .read_whole(&scope, &first)
        .await?
        .ok_or("missing record")?;
    assert!(active_memory_revision("other", &old).is_none());
    let previous = active_memory_revision("team", &old).ok_or("missing revision")?;
    store
        .supersede_authored(&scope, &first, fact("Friday"), MemoryAuthor::Application)
        .await?;
    drop(store);
    let store = SqliteAgentMemoryStore::open(dir.path())?;
    let new = store
        .read_whole(&scope, &first)
        .await?
        .ok_or("missing correction")?;
    assert_eq!(new.record_id, old.record_id);
    assert_eq!(new.record.body, "Friday");
    assert_ne!(
        previous,
        active_memory_revision("team", &new).ok_or("missing corrected revision")?
    );
    Ok(())
}

#[test]
fn durable_approval_decision_changes_the_reference_after_reopen() -> Result<(), Box<dyn Error>> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("approvals.json");
    let service = ApprovalService::with_store(Arc::new(FileApprovalStore::open(&path)?))?;
    let pending = service.request(ApprovalRequest {
        requester: ApprovalPrincipalId::new("liaison")?,
        owner: ApprovalOwnerRef::Runtime,
        resource: ApprovalResourceRef {
            kind: ApprovalResourceKind::File,
            id: ApprovalResourceId::new("plan"),
        },
        proposed_action: ApprovalProposedAction {
            kind: ApprovalActionKind::FileWrite,
            summary: "private draft".into(),
            body: None,
        },
        risk: ApprovalRisk::Medium,
        request_body: None,
        allowed_decisions: [ApprovalDecision::Approve, ApprovalDecision::Deny].into(),
        expires_at: None,
        metadata: Default::default(),
        request_provenance: None,
    })?;
    let decided = service.decide(
        &pending.approval_id,
        ApprovalDecision::Deny,
        ApprovalPrincipalId::new("chair")?,
        None,
        None,
    )?;
    drop(service);
    let service = ApprovalService::with_store(Arc::new(FileApprovalStore::open(path)?))?;
    let reopened = WorkDecisionRevision::approval(&service.get(&pending.approval_id)?)?;
    assert_eq!(WorkDecisionRevision::approval(&decided)?, reopened);
    assert_ne!(WorkDecisionRevision::approval(&pending)?, reopened);
    assert!(!serde_json::to_string(&reopened)?.contains("private draft"));
    Ok(())
}

#[tokio::test]
async fn schedule_redefinition_changes_the_occurrence_reference() -> Result<(), Box<dyn Error>> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("schedules.db");
    let service = ScheduleService::new(Arc::new(SqliteScheduleStore::open(&path)?));
    let trigger = |every_seconds| {
        TriggerSpec::Interval(IntervalTriggerSpec {
            start_at_utc: Utc::now() + Duration::hours(1),
            every_seconds,
            end_at_utc: None,
        })
    };
    let schedule = service
        .create(CreateScheduleRequest {
            name: None,
            description: None,
            trigger: trigger(3600),
            target: TargetBinding::host_runnable(HostRunnableTargetBinding {
                runnable: HostRunnableName::parse("nightly-report")?,
                params: None,
            }),
            misfire_policy: Default::default(),
            overlap_policy: Default::default(),
            missing_target_policy: Default::default(),
            labels: Default::default(),
            planning_horizon_days: None,
            planning_horizon_occurrences: None,
        })
        .await?;
    let revised = service
        .update(
            &schedule.schedule_id,
            UpdateScheduleRequest {
                trigger: Some(trigger(7200)),
                expected_revision: Some(schedule.revision),
                ..Default::default()
            },
        )
        .await?;
    drop(service);
    let service = ScheduleService::new(Arc::new(SqliteScheduleStore::open(path)?));
    let current = active_schedule_revision(&service.get(&schedule.schedule_id).await?)
        .ok_or("missing revision")?;
    assert_ne!(Some(&current), active_schedule_revision(&schedule).as_ref());
    assert_eq!(Some(current), active_schedule_revision(&revised));
    assert!(active_schedule_revision(&service.pause(&schedule.schedule_id).await?).is_none());
    Ok(())
}

#[tokio::test]
async fn session_revision_requires_the_applied_generation_after_reopen()
-> Result<(), Box<dyn Error>> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("sessions.db");
    let store = SqliteSessionStore::open(&path)?;
    let mut session = Session::new();
    let slot = InstructionSlot {
        namespace: InstructionNamespace::new("release").map_err(|e| e.to_string())?,
        key: InstructionKey::new("notes").map_err(|e| e.to_string())?,
    };
    let write = |revision, body: &str| -> Result<_, Box<dyn Error>> {
        Ok(SessionInstructionWrite {
            slot: slot.clone(),
            revision: InstructionRevision::new(revision).map_err(|e| e.to_string())?,
            change: SessionInstructionChange::Activate {
                body: body.into(),
                content_sha256: None,
            },
        })
    };
    session.set_session_instruction(write(1, "Thursday")?)?;
    session.apply_run_start_instructions(
        InstructionRunStart::FreshRun,
        InstructionLowering::MidConversation,
        None,
    )?;
    let first = WorkDecisionRevision::instruction(&session, &slot).ok_or("not applied")?;
    session.set_session_instruction(write(2, "Friday")?)?;
    store.save(&session).await?;
    drop(store);
    let store = SqliteSessionStore::open(path)?;
    let mut loaded = store.load(session.id()).await?.ok_or("missing session")?;
    assert!(WorkDecisionRevision::instruction(&loaded, &slot).is_none());
    loaded.apply_run_start_instructions(
        InstructionRunStart::FreshRun,
        InstructionLowering::MidConversation,
        None,
    )?;
    assert_ne!(
        first,
        WorkDecisionRevision::instruction(&loaded, &slot).ok_or("missing correction")?
    );
    Ok(())
}
