use super::*;
use crate::register_rows::{REALM, chair_grant, party};
use crate::{
    WorkDecisionAuthority, WorkDecisionDuration, WorkDecisionRevision, WorkDecisionRevisionReader,
    WorkDecisionSubject, WorkDecisionTerms, WorkOrderHoldAnswer, WorkRegisterCommitHold,
    WorkRevisionCitation, WorkRevisionObservation, WorkRevisionPurpose, WorkRevisionRequest,
};
use chrono::{Duration, Utc};
use meerkat_core::{
    ApprovalActionKind, ApprovalDecision, ApprovalId, ApprovalOwnerRef, ApprovalPrincipalId,
    ApprovalProposedAction, ApprovalRecord, ApprovalResourceId, ApprovalResourceKind,
    ApprovalResourceRef, ApprovalRisk, ApprovalStatus, InstructionKey, InstructionLowering,
    InstructionNamespace, InstructionRevision, InstructionRunStart, InstructionSlot,
    MemoryMetadata, MemoryRecord, MemorySource, MessageRange, Session, SessionInstructionChange,
    SessionInstructionWrite,
};
use std::sync::Arc;

const PRIVATE: &str = "A private original that never belongs in the register index.";

struct DomainHold(bool);
impl WorkRegisterCommitHold for DomainHold {
    fn commit_while_current(&self, commit: &mut dyn FnMut()) -> WorkOrderHoldAnswer {
        if !self.0 {
            return WorkOrderHoldAnswer::NotCurrent;
        }
        commit();
        WorkOrderHoldAnswer::Held
    }
}

struct Records {
    revisions: Vec<(WorkDecisionRevision, WorkDecisionRevision)>,
    edited: bool,
    disclose: bool,
    held: bool,
    subject: WorkDecisionSubject,
    fires: std::sync::atomic::AtomicUsize,
}

fn topic() -> WorkDecisionTopic {
    WorkDecisionTopic::new("release.cut").unwrap()
}

#[async_trait::async_trait]
impl WorkDecisionRevisionReader for Records {
    async fn observe(&self, request: WorkRevisionRequest<'_>) -> Option<WorkRevisionObservation> {
        if !self.disclose
            || request.realm_id != REALM
            || request.reader != &actor("liaison", 3).record()
        {
            return None;
        }
        if request.purpose == WorkRevisionPurpose::ScheduleFire {
            self.fires.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        }
        let (old, edited) = self
            .revisions
            .iter()
            .find(|(old, _)| old == &request.citation.revision)?;
        Some(WorkRevisionObservation {
            topic: topic(),
            subject: self.subject.clone(),
            current: Some(if self.edited { edited } else { old }.clone()),
            hold: Some(Arc::new(DomainHold(self.held))),
        })
    }
}

fn revisions() -> Vec<(WorkDecisionRevision, WorkDecisionRevision)> {
    let mut session = Session::new();
    let mut approval = ApprovalRecord {
        approval_id: ApprovalId::new(),
        status: ApprovalStatus::Pending,
        requester: ApprovalPrincipalId::new("author").unwrap(),
        owner: ApprovalOwnerRef::Runtime,
        resource: ApprovalResourceRef {
            kind: ApprovalResourceKind::File,
            id: ApprovalResourceId::new("plan"),
        },
        proposed_action: ApprovalProposedAction {
            kind: ApprovalActionKind::FileWrite,
            summary: PRIVATE.into(),
            body: None,
        },
        risk: ApprovalRisk::Medium,
        request_body: None,
        allowed_decisions: [ApprovalDecision::Approve].into(),
        expires_at: None,
        created_at: Utc::now(),
        updated_at: Utc::now(),
        metadata: Default::default(),
        request_provenance: None,
        decision: None,
        consent: None,
    };
    let before = WorkDecisionRevision::approval(&approval).unwrap();
    // Even a same-timestamp edit must differ.
    approval.status = ApprovalStatus::Cancelled;
    let after = WorkDecisionRevision::approval(&approval).unwrap();
    let mut memory = MemoryRecord {
        content: PRIVATE.into(),
        metadata: MemoryMetadata {
            session_id: session.id().clone(),
            source: MemorySource::Compaction {
                source_range: MessageRange::single(0),
            },
            indexed_at: std::time::SystemTime::now(),
        },
    };
    let first = WorkDecisionRevision::session_memory(&memory).unwrap();
    memory.content.push('!');
    let second = WorkDecisionRevision::session_memory(&memory).unwrap();
    let slot = InstructionSlot {
        namespace: InstructionNamespace::new("release").unwrap(),
        key: InstructionKey::new("notes").unwrap(),
    };
    let mut edit = |revision| {
        session
            .set_session_instruction(SessionInstructionWrite {
                slot: slot.clone(),
                revision: InstructionRevision::new(revision).unwrap(),
                change: SessionInstructionChange::Activate {
                    body: PRIVATE.into(),
                    content_sha256: None,
                },
            })
            .unwrap();
        assert!(WorkDecisionRevision::instruction(&session, &slot).is_none());
        session
            .apply_run_start_instructions(
                InstructionRunStart::FreshRun,
                InstructionLowering::MidConversation,
                None,
            )
            .unwrap();
        WorkDecisionRevision::instruction(&session, &slot).unwrap()
    };
    let schedule_id = uuid::Uuid::now_v7();
    let schedule = |revision| WorkDecisionRevision::Schedule {
        schedule_id,
        revision,
    };
    vec![
        (before, after),
        (first, second),
        (edit(1), edit(2)),
        (schedule(1), schedule(2)),
    ]
}

fn grant_standing(row: &Seated, subject: &WorkDecisionSubject) {
    row.rig.host.revoke_grants();
    row.rig.host.grant_as(
        party("chair", 5),
        &row.plan.id,
        scope(&["release.cut", "release.scope"]),
        chair_grant().with_terms(WorkDecisionTerms {
            authority: WorkDecisionAuthority::DelegatedAgent {
                grant_ends_at: Utc::now() + Duration::days(1),
            },
            subject: subject.clone(),
            duration: WorkDecisionDuration::Standing,
            expires_at: None,
            review_at: None,
        }),
    );
}

#[tokio::test]
async fn revision_bindings_reopen_recheck_each_owner_and_never_follow_replacement() {
    for &kind in STORES {
        let mut row = Seated::on(kind).await;
        let subject = WorkDecisionSubject::Topic(topic());
        grant_standing(&row, &subject);
        let ruling = decide(&mut row, WorkVerdict::Approved, None).await;
        let mut host = Records {
            revisions: revisions(),
            edited: false,
            disclose: true,
            held: false,
            subject: subject.clone(),
            fires: Default::default(),
        };
        let id = row.responsibility.clone();
        let citations: Vec<_> = host
            .revisions
            .iter()
            .map(|(revision, edited)| {
                assert_ne!(revision, edited);
                WorkRevisionCitation {
                    responsibility: id.clone(),
                    ruling: ruling.clone(),
                    topic: topic(),
                    subject: subject.clone(),
                    revision: revision.clone(),
                }
            })
            .collect();
        let mut saved = Vec::new();
        {
            let register = row.rig.as_actor("liaison", 3);
            assert!(
                register
                    .bind_revision(citations[0].clone(), &host)
                    .await
                    .is_err()
            );
            assert!(
                register
                    .bindings_for_ruling(&id, &ruling, &host)
                    .await
                    .unwrap()
                    .is_empty()
            );
            host.held = true;
            // Seat loss after the service read still prevents the insert.
            row.rig.host.before_hold(|host| host.unseat("liaison"));
            assert!(
                register
                    .bind_revision(citations[0].clone(), &host)
                    .await
                    .is_err()
            );
            row.rig.host.seat("liaison", 3);
            assert!(
                register
                    .bindings_for_ruling(&id, &ruling, &host)
                    .await
                    .unwrap()
                    .is_empty()
            );
            for citation in &citations {
                let first = register
                    .bind_revision(citation.clone(), &host)
                    .await
                    .unwrap();
                assert_eq!(
                    first,
                    register
                        .bind_revision(citation.clone(), &host)
                        .await
                        .unwrap()
                );
                let json = serde_json::to_string(&first).unwrap();
                assert!(!json.contains(PRIVATE) && !json.contains(REASON));
                saved.push(first);
            }
        }
        row.rig.reopen();
        {
            let register = row.rig.as_actor("liaison", 3);
            assert_eq!(
                register
                    .bindings_for_ruling(&id, &ruling, &host)
                    .await
                    .unwrap()
                    .len(),
                saved.len()
            );
            for (citation, original) in citations.iter().zip(&saved) {
                let read = register.check_revision(citation, &host).await.unwrap();
                assert_eq!(&read.binding, original);
            }
            assert_eq!(host.fires.load(std::sync::atomic::Ordering::SeqCst), 0);
            for citation in &citations {
                if let WorkDecisionRevision::Schedule {
                    schedule_id,
                    revision,
                } = citation.revision
                {
                    register
                        .check_schedule_fire(schedule_id, revision, &host)
                        .await
                        .unwrap();
                    assert!(
                        register
                            .check_schedule_fire(schedule_id, revision + 1, &host)
                            .await
                            .is_err()
                    );
                }
            }
            assert_eq!(host.fires.load(std::sync::atomic::Ordering::SeqCst), 1);
            host.edited = true;
            for citation in &citations {
                assert!(register.check_revision(citation, &host).await.is_err());
                let read = register
                    .binding_for_revision(&citation.revision, &host)
                    .await
                    .unwrap();
                assert!(read.ruling_operative && !read.revision_current);
            }
            host.edited = false;
            host.disclose = false;
            assert!(
                register
                    .bindings_for_ruling(&id, &ruling, &host)
                    .await
                    .unwrap()
                    .is_empty()
            );
            assert!(
                register
                    .binding_for_revision(&citations[0].revision, &host)
                    .await
                    .is_err()
            );
            host.disclose = true;
            host.subject = WorkDecisionSubject::Topic(WorkDecisionTopic::new("another").unwrap());
            assert!(register.check_revision(&citations[0], &host).await.is_err());
            host.subject = subject;
        }
        // An independently operative rejection makes a schedule fire
        // ambiguous. Reading the exact historical citation still works.
        decide(&mut row, WorkVerdict::Rejected, None).await;
        {
            let register = row.rig.as_actor("liaison", 3);
            for citation in &citations {
                if let WorkDecisionRevision::Schedule {
                    schedule_id,
                    revision,
                } = citation.revision
                {
                    assert!(
                        register
                            .check_schedule_fire(schedule_id, revision, &host)
                            .await
                            .is_err()
                    );
                    let review = register.check_revision(citation, &host).await.unwrap();
                    assert!(!review.sole_standing_approval);
                }
            }
        }
        let next = decide(&mut row, WorkVerdict::Approved, Some(ruling.clone())).await;
        row.rig.reopen();
        let register = row.rig.as_actor("liaison", 3);
        for (citation, original) in citations.iter().zip(&saved) {
            assert!(register.check_revision(citation, &host).await.is_err());
            let read = register
                .binding_for_revision(&citation.revision, &host)
                .await
                .unwrap();
            assert!(read.revision_current && !read.ruling_operative);
            assert_eq!(read.ruling_state, WorkRulingState::Superseded);
            if let WorkDecisionRevision::Schedule {
                schedule_id,
                revision,
            } = citation.revision
            {
                assert!(
                    register
                        .check_schedule_fire(schedule_id, revision, &host)
                        .await
                        .is_err()
                );
            }
            assert_eq!(&read.binding, original);
            let mut relabeled = citation.clone();
            relabeled.ruling = next.clone();
            assert!(register.bind_revision(relabeled, &host).await.is_err());
        }
        assert!(
            register
                .bindings_for_ruling(&id, &next, &host)
                .await
                .unwrap()
                .is_empty()
        );
        row.rig.host.unseat("liaison");
        assert!(
            register
                .bindings_for_ruling(&id, &ruling, &host)
                .await
                .is_err()
        );
        assert!(
            register
                .binding_for_revision(&citations[0].revision, &host)
                .await
                .is_err()
        );
    }
}

struct InstructionOwner {
    slot: InstructionSlot,
    path: std::path::PathBuf,
}

impl InstructionOwner {
    fn save(&self, session: &mut Session, revision: u64, words: &str) -> WorkDecisionRevision {
        session
            .set_session_instruction(SessionInstructionWrite {
                slot: self.slot.clone(),
                revision: InstructionRevision::new(revision).unwrap(),
                change: SessionInstructionChange::Activate {
                    body: words.into(),
                    content_sha256: None,
                },
            })
            .unwrap();
        session
            .apply_run_start_instructions(
                InstructionRunStart::FreshRun,
                InstructionLowering::MidConversation,
                None,
            )
            .unwrap();
        std::fs::write(&self.path, serde_json::to_vec(session).unwrap()).unwrap();
        WorkDecisionRevision::instruction(session, &self.slot).unwrap()
    }
}

#[async_trait::async_trait]
impl WorkDecisionRevisionReader for InstructionOwner {
    async fn observe(&self, request: WorkRevisionRequest<'_>) -> Option<WorkRevisionObservation> {
        if request.reader != &actor("liaison", 3).record() || request.realm_id != REALM {
            return None;
        }
        let bytes = tokio::fs::read(&self.path).await.ok()?;
        let saved = Session::from_persisted_bytes(&bytes).ok()?;
        let WorkDecisionRevision::Instruction {
            session, applied, ..
        } = &request.citation.revision
        else {
            return None;
        };
        if session != saved.id() || applied.slot() != self.slot {
            return None;
        }
        Some(WorkRevisionObservation {
            topic: topic(),
            subject: WorkDecisionSubject::Topic(topic()),
            current: WorkDecisionRevision::instruction(&saved, &self.slot),
            hold: Some(Arc::new(DomainHold(true))),
        })
    }
}

#[tokio::test]
async fn revision_bindings_member_reads_the_saved_correction_then_withdrawal_stops_current_use() {
    let dir = tempfile::tempdir().unwrap();
    let owner = InstructionOwner {
        path: dir.path().join("session.json"),
        slot: InstructionSlot {
            namespace: InstructionNamespace::new("release").unwrap(),
            key: InstructionKey::new("notes").unwrap(),
        },
    };
    let mut row = Seated::on(StoreKind::Sqlite).await;
    let subject = WorkDecisionSubject::Topic(topic());
    grant_standing(&row, &subject);
    let mut session = Session::new();
    let previous = owner.save(&mut session, 1, "Release on Thursday.");
    let corrected = owner.save(&mut session, 2, "Correction: release on Friday.");
    let ruling = decide(&mut row, WorkVerdict::Approved, None).await;
    let citation = WorkRevisionCitation {
        responsibility: row.responsibility.clone(),
        ruling: ruling.clone(),
        subject,
        topic: topic(),
        revision: corrected.clone(),
    };
    let saved = {
        let register = row.rig.as_actor("liaison", 3);
        let mut stale = citation.clone();
        stale.revision = previous;
        assert!(register.bind_revision(stale, &owner).await.is_err());
        register
            .bind_revision(citation.clone(), &owner)
            .await
            .unwrap()
    };
    row.rig.reopen();
    {
        let register = row.rig.as_actor("liaison", 3);
        let current = register.check_revision(&citation, &owner).await.unwrap();
        assert_eq!(current.binding, saved);
        assert!(current.sole_standing_approval);
        let read = register.readback(&citation.responsibility).await.unwrap();
        assert_eq!(
            read.ruling_by_id(&current.binding.citation.ruling)
                .unwrap()
                .ruling
                .statement,
            "Friday release."
        );
        // A second participant has register access, but no owner disclosure.
        let reviewer = row.rig.as_actor("reviewer", 1);
        reviewer.readback(&citation.responsibility).await.unwrap();
        assert!(
            reviewer
                .binding_for_revision(&corrected, &owner)
                .await
                .is_err()
        );
    }
    row.by("chair", 5, |id, version| {
        WorkRegisterInput::revoke(id, version, ruling, "Release freeze.")
    })
    .await;
    row.rig.reopen();
    let register = row.rig.as_actor("liaison", 3);
    assert!(register.check_revision(&citation, &owner).await.is_err());
    let history = register
        .binding_for_revision(&corrected, &owner)
        .await
        .unwrap();
    assert_eq!(history.binding, saved);
    assert!(history.revision_current && !history.ruling_operative);
    assert_eq!(history.ruling_state, WorkRulingState::Revoked);
}
