//! Restart re-linking of detached councils.
//!
//! A detached council's outcome is delivered to its convener by a
//! process-local task. These tests drop that task (the "restart"), rebuild the
//! state over the same durable stores, and check that the convener still gets
//! the council's outcome exactly once: the real sealed result when the council
//! finished before the restart, or a typed `coordinator_interrupted` outcome
//! once the dead coordinator's claim lease has expired.
#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]

mod support;

use std::time::Duration;

use meerkat_mob::AgentIdentity;
use meerkat_mob::ProfileName;
use meerkat_mob::temporary_council::{TemporaryCouncilDurability, TemporaryCouncilJobBinding};
use meerkat_mob::{MobError, MobId};
use meerkat_mob_mcp::MobMcpState;
use meerkat_mob_mcp::council_relink::CouncilRelinkAction;
use meerkat_mob_mcp::temporary_council::{
    MergeBackPolicy, TemporaryCouncilBounds, TemporaryCouncilParticipantSpec,
    TemporaryCouncilRequest,
};
use support::{
    CouncilFixture, MobBackedOwnerHost, ScriptedTurn, SeenRequests, council_definition, identity,
};

async fn member_session(fixture: &CouncilFixture, member: &str) -> meerkat_core::SessionId {
    fixture
        .state
        .handle_for(&fixture.source_mob_id())
        .await
        .expect("handle")
        .resolve_bridge_session_id(&AgentIdentity::from(member))
        .await
        .expect("member session")
}

/// Whether `message` is the durable completion record of council job
/// `job_id`.
fn is_completion_record(message: &meerkat_core::Message, job_id: &str) -> bool {
    match message {
        meerkat_core::Message::SystemNotice(notice) => notice.blocks.iter().any(|block| {
            matches!(
                block,
                meerkat_core::types::SystemNoticeBlock::BackgroundJob {
                    job_id: recorded,
                    display_name: Some(tool),
                    persisted: true,
                    ..
                } if recorded == job_id && tool == "council"
            )
        }),
        _ => false,
    }
}

/// Wait until job `job_id`'s completion record is in `session`: delivery
/// admits it as the convener's next turn input, which commits with that
/// turn.
///
/// The deadline is a pure hang guard. A re-link after a restore delivers
/// through the detached recovery sweep, whose retry of a convener whose
/// revival is still pending is paced by a capped backoff over at most 16
/// passes (about 56 s of pauses, #1406), so the guard must exceed that
/// production budget: a 30 s guard failed a slow but successful delivery
/// under load.
async fn await_completion_records(
    fixture: &CouncilFixture,
    session: &meerkat_core::SessionId,
    job_id: &str,
) -> Vec<String> {
    let deadline = tokio::time::Instant::now() + Duration::from_mins(2);
    loop {
        let records = completion_records(fixture, session, job_id).await;
        if !records.is_empty() {
            return records;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "the completion record never landed"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

/// The completion records of job `job_id` in `session`, as text.
async fn completion_records(
    fixture: &CouncilFixture,
    session: &meerkat_core::SessionId,
    job_id: &str,
) -> Vec<String> {
    let persisted = <meerkat_session::PersistentSessionService<meerkat::FactoryAgentBuilder> as meerkat_mob::MobSessionService>::load_persisted_session(
        fixture.service.as_ref(),
        session,
    )
    .await
    .expect("load convener session")
    .expect("convener session exists");
    persisted
        .messages()
        .iter()
        .filter(|message| is_completion_record(message, job_id))
        .map(|message| format!("{message:?}"))
        .collect()
}

/// Whether council job `job_id`'s outcome is committed for `owner`: a
/// member's commit and a plain session's are kept under different owners.
async fn committed_for(
    state: &meerkat_mob_mcp::MobMcpState,
    owner: &meerkat::ContinuationOwner,
    job_id: &str,
) -> bool {
    let key = meerkat::ContinuationKey::new(format!("council:{job_id}")).expect("key");
    !matches!(
        state
            .continuation_service()
            .expect("the state binds its continuation service")
            .continuation_status(owner, &key)
            .await
            .expect("the continuation's status"),
        meerkat::ContinuationStatus::NotCommitted
    )
}

fn one_participant_request(fixture: &CouncilFixture, id: &str) -> TemporaryCouncilRequest {
    TemporaryCouncilRequest::new(
        fixture.council_id(id),
        council_definition("template-is-replaced"),
        vec![TemporaryCouncilParticipantSpec::new(
            0,
            "analyst",
            fixture.source_mob_id(),
            identity("researcher"),
            identity("analyst"),
            ProfileName::from("participant"),
        )],
        "Should we ship the migration this week?",
        TemporaryCouncilBounds::relative(Duration::from_mins(4), 1, 4096),
        MergeBackPolicy::NoMerge,
    )
}

#[tokio::test(flavor = "multi_thread")]
async fn a_council_seal_survives_a_failed_cleanup_write_or_lost_acknowledgement() {
    use std::sync::{Arc, OnceLock};
    use support::{CouncilCommitFault, OneShotFailingCouncilStore};

    for fault in [
        CouncilCommitFault::BeforeCleanup,
        CouncilCommitFault::LostCleanupAck,
        CouncilCommitFault::LostSealAck,
    ] {
        let injected = OnceLock::new();
        let fixture = CouncilFixture::new_with(
            |_| ScriptedTurn::Text("SEALED-POSITION".into()),
            |state, root| {
                let path = MobMcpState::persistent_forked_participant_store_path(root);
                let inner = meerkat_mob::store::SqliteTemporaryCouncilStore::open(path)
                    .expect("open the council store");
                let store = Arc::new(OneShotFailingCouncilStore::with_fault(
                    Arc::new(inner),
                    fault,
                ));
                let _ = injected.set(store.clone());
                state.with_temporary_council_store(store)
            },
        );
        fixture.seed_source_mob(&["convener", "researcher"]).await;
        let owner = member_session(&fixture, "convener").await;
        let job_id = "cleanup-write-job";
        let request = one_participant_request(&fixture, "cleanup-write");
        let id = request.council_id.clone();
        let council = fixture.state.temporary_council();
        let outcome = council
            .run_detached(
                request.clone(),
                TemporaryCouncilJobBinding::new(job_id, owner.clone()),
            )
            .await
            .expect("the committed seal survives");
        assert!(
            injected.get().expect("fault installed").fired(),
            "{fault:?}"
        );
        assert!(!outcome.replayed);
        assert_eq!(
            outcome.result.exit_reason,
            meerkat_mob::temporary_council::TemporaryCouncilExitReason::Completed
        );
        let record = council.load(&id).await.unwrap().unwrap();
        assert!(record.recovery_verdict().unwrap().result_sealed);
        assert_eq!(record.result.as_ref(), Some(&outcome.result));
        if matches!(fault, CouncilCommitFault::LostCleanupAck) {
            assert_eq!(record.cleanup.as_ref(), Some(&outcome.cleanup));
        } else {
            assert!(record.cleanup.is_none());
            assert!(record.is_unfinished());
            assert!(!outcome.cleanup.settled());
            assert_eq!(outcome.cleanup.attempts, 0);
        }
        let replay = council.run(request).await.expect("same request replays");
        assert!(replay.replayed);
        assert_eq!(replay.result, outcome.result);
        assert_eq!(replay.cleanup, outcome.cleanup);

        // A digest of the caller's error payload says nothing about the
        // stored seal. Only the owner may supply the terminal for delivery.
        let mut candidate = record;
        let failed = serde_json::json!({"error": "cleanup write failed"});
        candidate.detached_job.as_mut().unwrap().terminal = Some(
            meerkat_mob::temporary_council::TemporaryCouncilJobTerminal {
                status: meerkat_core::event::BackgroundJobTerminalStatus::Failed,
                result_digest: meerkat_mob::detached_outcome_digest(&failed),
                outcome: failed,
            },
        );
        let report =
            meerkat_mob_mcp::council_relink::relink_council(&fixture.state, candidate).await;
        assert_eq!(report.action, CouncilRelinkAction::Delivered);
        let delivered = await_completion_records(&fixture, &owner, job_id).await;
        assert_eq!(delivered.len(), 1);
        assert!(delivered[0].contains("SEALED-POSITION"));
        let terminal = council
            .load(&id)
            .await
            .unwrap()
            .unwrap()
            .detached_job
            .unwrap()
            .terminal
            .unwrap();
        assert_eq!(
            terminal.status,
            meerkat_core::event::BackgroundJobTerminalStatus::Completed
        );
        assert_eq!(
            terminal.outcome["result"],
            serde_json::json!(outcome.result)
        );
        assert_eq!(
            terminal.result_digest,
            meerkat_mob::detached_outcome_digest(&terminal.outcome)
        );

        // Recovering the cleanup later must leave the delivered digest alone.
        fixture
            .state
            .set_temporary_council_clock_offset(chrono::Duration::hours(1));
        council.recover_unfinished().await.expect("retry cleanup");
        let recovered = council.load(&id).await.unwrap().unwrap();
        assert!(recovered.cleanup.is_some());
        assert_eq!(recovered.result.as_ref(), Some(&outcome.result));
        assert_eq!(recovered.detached_job.unwrap().terminal, Some(terminal));
    }
}

/// The council finished before the restart, but the process died before its
/// outcome reached the convener. The re-link delivers the council's REAL
/// result once, and a later re-link records nothing more.
#[tokio::test(flavor = "multi_thread")]
async fn relink_delivers_a_council_sealed_before_the_restart_exactly_once() {
    let fixture = CouncilFixture::new(|_| ScriptedTurn::Text("RELINKED-POSITION".to_string()));
    fixture.seed_source_mob(&["convener", "researcher"]).await;
    let owner = member_session(&fixture, "convener").await;
    let job_id = "council-job-sealed";

    // No delivery task: the council runs to its sealed result and nobody
    // records it, as if the process had died right after.
    let outcome = fixture
        .state
        .temporary_council()
        .run_detached(
            one_participant_request(&fixture, "relink-sealed"),
            TemporaryCouncilJobBinding::new(job_id, owner.clone()),
        )
        .await
        .expect("the council runs");
    assert_eq!(
        outcome.result.exit_reason,
        meerkat_mob::temporary_council::TemporaryCouncilExitReason::Completed
    );
    assert!(
        completion_records(&fixture, &owner, job_id)
            .await
            .is_empty()
    );
    let store = fixture.state.temporary_council_store_for_tests();
    let record = store
        .load(&fixture.council_id("relink-sealed"))
        .await
        .unwrap()
        .unwrap();
    // A stale scanner cannot substitute a different job or recipient for
    // this seal. Neither attempt may spend the real binding before restart.
    let other = member_session(&fixture, "researcher").await;
    for (candidate_id, candidate_owner) in [("another-job", &owner), (job_id, &other)] {
        let mut candidate = record.clone();
        let job = candidate.detached_job.as_mut().unwrap();
        job.job_id = candidate_id.to_string();
        job.owner_session_id = candidate_owner.clone();
        let report =
            meerkat_mob_mcp::council_relink::relink_council(&fixture.state, candidate).await;
        assert!(matches!(report.action, CouncilRelinkAction::Failed(_)));
        assert!(
            completion_records(&fixture, candidate_owner, candidate_id)
                .await
                .is_empty()
        );
        assert_eq!(
            store
                .load(&record.council_id)
                .await
                .unwrap()
                .unwrap()
                .detached_job,
            record.detached_job
        );
    }
    let binding = record.detached_job.expect("the job is bound durably");
    assert_eq!(binding.job_id, job_id);
    assert_eq!(binding.owner_session_id, owner);
    assert!(binding.settled_at.is_none());

    // The process dies: its mobs stop holding their routes.
    fixture.shut_down_predecessor().await;
    tokio::time::sleep(Duration::from_millis(5)).await;
    let restarted = fixture.restart_state();
    let reports = restarted.relink_detached_councils().await;
    let report = reports
        .iter()
        .find(|report| report.council_id == fixture.council_id("relink-sealed"))
        .expect("the council is visited");
    assert_eq!(report.job_id, job_id);
    assert_eq!(report.action, CouncilRelinkAction::Delivered);

    let delivered = await_completion_records(&fixture, &owner, job_id).await;
    assert_eq!(delivered.len(), 1, "the re-link delivers exactly once");
    assert!(
        delivered[0].contains("RELINKED-POSITION") && delivered[0].contains("completed"),
        "the council's real result is delivered: {}",
        delivered[0]
    );

    // The binding is marked delivered, so a later re-link skips it.
    let record = store
        .load(&fixture.council_id("relink-sealed"))
        .await
        .unwrap()
        .unwrap();
    assert!(
        record
            .detached_job
            .as_ref()
            .is_some_and(|job| job.settled_at.is_some()),
        "a delivered job is marked durably"
    );
    assert!(restarted.relink_detached_councils().await.is_empty());
    assert_eq!(completion_records(&fixture, &owner, job_id).await.len(), 1);
    fixture.teardown().await;
}

/// A detached council that seated nobody because the host could not create
/// its temporary mob, for a mob the council did not name, says why and not
/// which mob that is: in the outcome it answers, in the durable record a
/// later delivery reads, and in the outcome delivered after a restart.
#[tokio::test(flavor = "multi_thread")]
async fn relink_delivers_no_id_of_a_mob_the_council_did_not_name() {
    const WHY: &str = "the creator of this mob cannot be recorded";
    let fixture = CouncilFixture::new(|_| ScriptedTurn::Text("UNUSED-POSITION".to_string()));
    // The host holds one mob it cannot restore, which no call names.
    let unnamed = format!("kept-elsewhere-{}", fixture.scope);
    let mob_root =
        MobMcpState::persistent_forked_participant_store_path(&fixture.root.join("state"))
            .parent()
            .expect("the per-mob database directory")
            .to_path_buf();
    tokio::fs::create_dir_all(&mob_root)
        .await
        .expect("create the mob store root");
    tokio::fs::write(
        mob_root.join(format!("mob--{unnamed}.db")),
        b"not a sqlite database",
    )
    .await
    .expect("write an undecodable mob store");
    fixture.seed_source_mob(&["convener", "researcher"]).await;
    assert!(
        matches!(
            fixture
                .state
                .mob_status(&MobId::from(unnamed.as_str()))
                .await,
            Err(MobError::MobQuarantined { .. })
        ),
        "the host holds the mob as quarantined"
    );
    let owner = member_session(&fixture, "convener").await;
    let job_id = "council-job-unnamed-mob";

    let outcome = fixture
        .state
        .temporary_council()
        .run_detached(
            one_participant_request(&fixture, "relink-unnamed"),
            TemporaryCouncilJobBinding::new(job_id, owner.clone()),
        )
        .await
        .expect("a council that seats nobody answers its outcome");
    let answered = serde_json::to_string(&outcome.result).expect("the result as JSON");
    assert!(
        answered.contains("participant_seating_failed") && answered.contains(WHY),
        "the outcome says why nobody was seated: {answered}"
    );
    let mut told = Vec::new();
    if answered.contains(&unnamed) {
        told.push(format!("the outcome the council answers: {answered}"));
    }

    // The durable record, which every later delivery reads.
    let store = fixture.state.temporary_council_store_for_tests();
    let record = store
        .load(&fixture.council_id("relink-unnamed"))
        .await
        .unwrap()
        .unwrap();
    let recorded = serde_json::to_string(&record).expect("the record as JSON");
    assert!(recorded.contains(WHY), "the record says why: {recorded}");
    if recorded.contains(&unnamed) {
        told.push(format!("the durable record: {recorded}"));
    }

    // The process dies before the outcome reached the convener; the
    // re-link delivers the recorded outcome.
    fixture.shut_down_predecessor().await;
    tokio::time::sleep(Duration::from_millis(5)).await;
    let restarted = fixture.restart_state();
    let reports = restarted.relink_detached_councils().await;
    let report = reports
        .iter()
        .find(|report| report.council_id == fixture.council_id("relink-unnamed"))
        .expect("the council is visited");
    assert_eq!(report.action, CouncilRelinkAction::Delivered);
    let delivered = await_completion_records(&fixture, &owner, job_id).await;
    assert_eq!(delivered.len(), 1, "the re-link delivers exactly once");
    assert!(
        delivered[0].contains("participant_seating_failed") && delivered[0].contains(WHY),
        "the delivered outcome says why nobody was seated: {}",
        delivered[0]
    );
    if delivered[0].contains(&unnamed) {
        told.push(format!(
            "the outcome delivered after the restart: {}",
            delivered[0]
        ));
    }
    let record = store
        .load(&fixture.council_id("relink-unnamed"))
        .await
        .unwrap()
        .unwrap();
    let recorded = serde_json::to_string(&record).expect("the record as JSON");
    if recorded.contains(&unnamed) {
        told.push(format!("the durable record after the delivery: {recorded}"));
    }
    assert!(
        told.is_empty(),
        "a council's outcome names no mob the council did not name:\n{}",
        told.join("\n")
    );
    fixture.teardown().await;
}

/// Write the record of a council whose coordinator died before sealing:
/// created by the previous process, bound to the convener's detached job,
/// with the dead coordinator's claim lease running for another ten minutes.
async fn write_interrupted_council(
    store: &std::sync::Arc<dyn meerkat_mob::store::TemporaryCouncilStore>,
    council_id: &meerkat_mob::temporary_council::TemporaryCouncilId,
    job_id: &str,
    owner: &meerkat_core::SessionId,
) -> chrono::DateTime<chrono::Utc> {
    use meerkat_mob::machines::temporary_council_lifecycle::{
        TemporaryCouncilLifecycleInput, TemporaryCouncilLifecycleMachineAuthority,
        TemporaryCouncilLifecycleMachineMutator,
    };
    use meerkat_mob::store::TemporaryCouncilRecord;

    let fingerprint = format!("tcf1:sha256:{council_id}");
    let mut authority = TemporaryCouncilLifecycleMachineAuthority::new();
    TemporaryCouncilLifecycleMachineMutator::apply(
        &mut authority,
        TemporaryCouncilLifecycleInput::Open {
            request_fingerprint: fingerprint.clone(),
        },
    )
    .expect("open the council record");
    TemporaryCouncilLifecycleMachineMutator::apply(
        &mut authority,
        TemporaryCouncilLifecycleInput::Claim {
            claim_id: "coordinator-of-the-dead-process".to_string(),
            lease_expired: false,
        },
    )
    .expect("the previous process's coordinator claims it");
    let created = chrono::Utc::now() - chrono::Duration::seconds(5);
    let lease = chrono::Utc::now() + chrono::Duration::seconds(600);
    store
        .insert_new(&TemporaryCouncilRecord {
            council_id: council_id.clone(),
            request_fingerprint: fingerprint,
            temporary_mob_id: council_id.temporary_mob_id(),
            temporary_mob_custody: Some(
                meerkat_mob::temporary_council::TemporaryCouncilMobCustody::NotCreated,
            ),
            deadline: created + chrono::Duration::seconds(600),
            machine_state: authority.state().clone(),
            durability: TemporaryCouncilDurability::Durable,
            claim_lease_expires_at: lease,
            participants: Vec::new(),
            exchanges: Vec::new(),
            result: None,
            cleanup: None,
            detached_job: Some(TemporaryCouncilJobBinding::new(job_id, owner.clone())),
            convener: None,
            revision: 0,
            created_at: created,
            updated_at: created,
        })
        .await
        .expect("write the crashed council record");
    lease
}

/// Wait until the council's detached job is settled and return its record.
async fn await_settled(
    store: &std::sync::Arc<dyn meerkat_mob::store::TemporaryCouncilStore>,
    council_id: &meerkat_mob::temporary_council::TemporaryCouncilId,
) -> meerkat_mob::store::TemporaryCouncilRecord {
    for _ in 0..600 {
        let record = store.load(council_id).await.unwrap().unwrap();
        if record
            .detached_job
            .as_ref()
            .is_some_and(|job| job.settled_at.is_some())
        {
            return record;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("the council's detached job was never settled");
}

/// The process died mid-council and the host restarted INSIDE the dead
/// coordinator's claim lease (the common case). Restoration alone arms the
/// sweep: its first pass must skip the held record (reported, not silent),
/// and the sweep retries once the lease expires. Councils are never
/// re-executed, so the retry seals a typed `coordinator_interrupted` outcome
/// and the re-link delivers it to the convener once.
#[tokio::test(flavor = "multi_thread")]
async fn restart_inside_the_lease_retries_and_delivers_the_interrupted_council() {
    let fixture = CouncilFixture::new(|_| ScriptedTurn::Text("unused".to_string()));
    fixture.seed_source_mob(&["convener"]).await;
    let owner = member_session(&fixture, "convener").await;
    let job_id = "council-job-interrupted";
    // Quiesce this process's mob actors before another process opens the
    // same durable stores; a real restart would have destroyed them.
    if let Ok(handle) = fixture.state.handle_for(&fixture.source_mob_id()).await {
        handle.shutdown().await.expect("quiesce the source mob");
    }

    let restarted = fixture.restart_state();
    let store = restarted.temporary_council_store_for_tests();
    let council_id = fixture.council_id("relink-interrupted");
    let lease = write_interrupted_council(&store, &council_id, job_id, &owner).await;

    // Any ordinary mob verb restores the state; no re-link verb is called.
    let _ = restarted.mob_handles_snapshot().await;
    // The dead coordinator still holds the lease: nothing is sealed or
    // delivered yet.
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(
        completion_records(&fixture, &owner, job_id)
            .await
            .is_empty()
    );
    assert!(
        store
            .load(&council_id)
            .await
            .unwrap()
            .unwrap()
            .result
            .is_none()
    );
    // A sweep reports the held record with the lease it waits for.
    let sweep = restarted
        .temporary_council()
        .sweep_unfinished()
        .await
        .expect("sweep");
    assert!(sweep.recovered.is_empty());
    let held = sweep
        .held
        .iter()
        .find(|held| held.council_id == council_id)
        .expect("the held record is reported");
    assert_eq!(held.claim_lease_expires_at, lease);

    // The lease expires: the sweep's follow-up pass takes over.
    restarted.set_temporary_council_clock_offset(chrono::Duration::seconds(700));
    let record = await_settled(&store, &council_id).await;
    assert_eq!(
        record.result.expect("sealed").exit_reason,
        meerkat_mob::temporary_council::TemporaryCouncilExitReason::CoordinatorInterrupted
    );
    let delivered = await_completion_records(&fixture, &owner, job_id).await;
    assert_eq!(delivered.len(), 1);
    assert!(
        delivered[0].contains("coordinator_interrupted"),
        "the typed interrupted outcome is delivered: {}",
        delivered[0]
    );

    // Running it again records nothing more.
    assert!(restarted.relink_detached_councils().await.is_empty());
    assert_eq!(completion_records(&fixture, &owner, job_id).await.len(), 1);
    fixture.teardown().await;
}

/// A host built like Meta: no persistent root, a durable council store it
/// supplies itself, `into_shared`, and mobs restored by inserting their
/// handles. That alone runs the council sweep after restore, including the
/// retry after a held lease and the detached-council re-link.
#[tokio::test(flavor = "multi_thread")]
async fn a_meta_style_host_recovers_and_relinks_councils_after_restore() {
    let fixture = CouncilFixture::new(|_| ScriptedTurn::Text("unused".to_string()));
    fixture.seed_source_mob(&["convener"]).await;
    let owner = member_session(&fixture, "convener").await;
    let job_id = "council-job-meta";
    let handle = fixture
        .state
        .handle_for(&fixture.source_mob_id())
        .await
        .expect("source mob handle");

    let council_store: std::sync::Arc<dyn meerkat_mob::store::TemporaryCouncilStore> =
        std::sync::Arc::new(
            meerkat_mob::store::SqliteTemporaryCouncilStore::open(
                meerkat_mob_mcp::MobMcpState::persistent_forked_participant_store_path(
                    &fixture.root.join("state"),
                ),
            )
            .expect("open the durable council store"),
        );
    let council_id = fixture.council_id("relink-meta");
    write_interrupted_council(&council_store, &council_id, job_id, &owner).await;

    // The restarted host: no persistent root, only the durable council store.
    let restarted = meerkat_mob_mcp::MobMcpState::new(
        fixture.service.clone(),
        meerkat_mob::MobControlPrincipal::Owner,
    )
    .expect("construct runtime authority")
    .with_temporary_council_store(council_store.clone())
    .into_shared();
    fixture.bind_continuations(&restarted);
    restarted
        .mob_insert_handle(fixture.source_mob_id(), handle)
        .await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(
        council_store
            .load(&council_id)
            .await
            .unwrap()
            .unwrap()
            .result
            .is_none(),
        "the dead coordinator's lease still holds the record"
    );

    restarted.set_temporary_council_clock_offset(chrono::Duration::seconds(700));
    let record = await_settled(&council_store, &council_id).await;
    assert_eq!(
        record.result.expect("sealed").exit_reason,
        meerkat_mob::temporary_council::TemporaryCouncilExitReason::CoordinatorInterrupted
    );
    let delivered = await_completion_records(&fixture, &owner, job_id).await;
    assert_eq!(delivered.len(), 1);
    assert!(delivered[0].contains("coordinator_interrupted"));
    fixture.teardown().await;
}

/// The same host serving a launch that does not speak for the composition
/// of its mob storage (`MobMcpState::set_composition_authority`): told so
/// before its first verb, it schedules no council sweep. The record a dead
/// coordinator left stays unsealed although its lease has lapsed, nothing is
/// delivered to the convener, and the authority is said once.
/// [`a_meta_style_host_recovers_and_relinks_councils_after_restore`] is the
/// same host for a launch that speaks.
#[tokio::test(flavor = "multi_thread")]
async fn a_host_that_does_not_speak_for_its_composition_recovers_no_council() {
    let fixture = CouncilFixture::new(|_| ScriptedTurn::Text("unused".to_string()));
    fixture.seed_source_mob(&["convener"]).await;
    let owner = member_session(&fixture, "convener").await;
    let job_id = "council-job-not-spoken-for";
    let handle = fixture
        .state
        .handle_for(&fixture.source_mob_id())
        .await
        .expect("source mob handle");

    let council_store: std::sync::Arc<dyn meerkat_mob::store::TemporaryCouncilStore> =
        std::sync::Arc::new(
            meerkat_mob::store::SqliteTemporaryCouncilStore::open(
                meerkat_mob_mcp::MobMcpState::persistent_forked_participant_store_path(
                    &fixture.root.join("state"),
                ),
            )
            .expect("open the durable council store"),
        );
    let council_id = fixture.council_id("relink-not-spoken-for");
    write_interrupted_council(&council_store, &council_id, job_id, &owner).await;

    let restarted = meerkat_mob_mcp::MobMcpState::new(
        fixture.service.clone(),
        meerkat_mob::MobControlPrincipal::Owner,
    )
    .expect("construct runtime authority")
    .with_temporary_council_store(council_store.clone())
    .into_shared();
    restarted
        .set_composition_authority(meerkat_mob::MobCompositionAuthority::NonAuthoritative)
        .expect("the authority is said once");
    assert!(
        restarted
            .set_composition_authority(meerkat_mob::MobCompositionAuthority::Authoritative)
            .is_err(),
        "and only once"
    );
    fixture.bind_continuations(&restarted);
    // The dead coordinator's lease has lapsed for this state before its
    // first verb: a sweep, were one scheduled, would seal the council at its
    // first pass.
    restarted.set_temporary_council_clock_offset(chrono::Duration::seconds(700));
    restarted
        .mob_insert_handle(fixture.source_mob_id(), handle)
        .await;
    tokio::time::sleep(Duration::from_secs(2)).await;

    assert!(
        council_store
            .load(&council_id)
            .await
            .unwrap()
            .unwrap()
            .result
            .is_none(),
        "a state that does not speak for its composition seals no council"
    );
    assert!(
        completion_records(&fixture, &owner, job_id)
            .await
            .is_empty(),
        "and delivers no outcome"
    );
    fixture.teardown().await;
}

/// A convener whose session no longer exists can never receive the outcome.
/// The re-link reports it as typed OwnerGone and settles the job, so later
/// restarts skip it instead of retrying forever.
#[tokio::test(flavor = "multi_thread")]
async fn relink_settles_a_council_whose_convener_is_gone() {
    let fixture = CouncilFixture::new(|_| ScriptedTurn::Text("position".to_string()));
    fixture.seed_source_mob(&["researcher"]).await;
    let job_id = "council-job-orphaned";
    fixture
        .state
        .temporary_council()
        .run_detached(
            one_participant_request(&fixture, "relink-orphaned"),
            TemporaryCouncilJobBinding::new(job_id, meerkat_core::SessionId::new()),
        )
        .await
        .expect("the council runs");

    tokio::time::sleep(Duration::from_millis(5)).await;
    let restarted = fixture.restart_state();
    let reports = restarted.relink_detached_councils().await;
    let report = reports
        .iter()
        .find(|report| report.council_id == fixture.council_id("relink-orphaned"))
        .expect("the council is visited");
    assert_eq!(report.action, CouncilRelinkAction::OwnerGone);
    let record = restarted
        .temporary_council_store_for_tests()
        .load(&fixture.council_id("relink-orphaned"))
        .await
        .unwrap()
        .unwrap();
    assert!(
        record
            .detached_job
            .is_some_and(|job| job.settled_at.is_some()),
        "an undeliverable job is settled"
    );
    assert!(restarted.relink_detached_councils().await.is_empty());
    fixture.teardown().await;
}

/// A Meta-style host restores the convener's mob stopped, inserts its
/// handle, and activates it later. The convener is not live and cannot be
/// revived while its mob is stopped: the re-link commits and submits the
/// sealed outcome durably, settling the job, and the host's delivery owner
/// applies it once the mob runs, exactly once (lifecycle review: the single
/// attempt failed and was never retried).
#[tokio::test(flavor = "multi_thread")]
async fn a_council_relink_on_a_stopped_mob_delivers_once_the_mob_runs() {
    let fixture =
        CouncilFixture::new_runtime_backed(|_| ScriptedTurn::Text("RELINKED-POSITION".to_string()));
    fixture.seed_source_mob(&["convener", "researcher"]).await;
    let owner = member_session(&fixture, "convener").await;
    let job_id = "council-job-stopped-mob";
    let council_id = fixture.council_id("relink-stopped-mob");
    fixture
        .state
        .temporary_council()
        .run_detached(
            one_participant_request(&fixture, "relink-stopped-mob"),
            TemporaryCouncilJobBinding::new(job_id, owner.clone()),
        )
        .await
        .expect("the council runs");
    let handle = fixture
        .state
        .handle_for(&fixture.source_mob_id())
        .await
        .expect("source mob handle");
    // The "restart": the mob comes back stopped and the convener is not live.
    handle.stop().await.expect("stop the mob");
    let runtime = fixture.runtime_adapter.clone().expect("runtime-backed");
    runtime
        .unregister_session(&owner)
        .await
        .expect("the convener is not live after the restart");
    let council_store: std::sync::Arc<dyn meerkat_mob::store::TemporaryCouncilStore> =
        std::sync::Arc::new(
            meerkat_mob::store::SqliteTemporaryCouncilStore::open(fixture.realm_custody_path())
                .expect("open the durable council store"),
        );
    tokio::time::sleep(Duration::from_millis(5)).await;
    let restarted = meerkat_mob_mcp::MobMcpState::new_with_runtime_adapter(
        fixture.service.clone(),
        Some(std::sync::Arc::clone(&runtime)),
        meerkat_mob::MobControlPrincipal::Owner,
    )
    .expect("construct runtime authority")
    .with_temporary_council_store(council_store.clone())
    .into_shared();
    fixture.bind_continuations(&restarted);
    restarted
        .mob_insert_handle(fixture.source_mob_id(), handle.clone())
        .await;

    let reports = restarted.relink_detached_councils().await;
    let report = reports
        .iter()
        .find(|report| report.council_id == council_id)
        .expect("the council is visited");
    assert_eq!(report.action, CouncilRelinkAction::Delivered);
    await_settled(&council_store, &council_id).await;
    assert!(restarted.relink_detached_councils().await.is_empty());
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(
        completion_records(&fixture, &owner, job_id)
            .await
            .is_empty()
    );

    // The host activates the mob: the delivery owner applies it now.
    handle.resume().await.expect("activate the mob");
    let delivered = await_completion_records(&fixture, &owner, job_id).await;
    assert!(
        delivered[0].contains("RELINKED-POSITION"),
        "the council's real result is delivered: {}",
        delivered[0]
    );
    assert_eq!(
        completion_records(&fixture, &owner, job_id).await.len(),
        1,
        "delivered exactly once"
    );
    fixture.teardown().await;
}

/// The restored host's sweep can run its first pass before the host has
/// registered the convener's mob (Meta inserts restored handles after
/// constructing the state). That pass cannot resolve the convener, so the
/// sweep waits for the managed-mob set to change instead of ending: once the
/// handle is inserted and the mob runs, the outcome is delivered once.
/// (Fails-old: the pass reported the delivery failed, the sweep ended with
/// nothing to wait on, and the outcome was never delivered; 1 in 11 full-lane
/// runs under load. Under heavier load it also caught the delivery being
/// admitted while the resume re-attached the convener's executor and then
/// never run; meerkat-runtime pins that with
/// `input_admitted_before_a_pending_attachment_regates_wakes_at_commit`.)
#[tokio::test(flavor = "multi_thread")]
async fn a_relink_sweep_that_runs_before_the_convener_mob_is_registered_delivers_once_it_is() {
    let fixture = CouncilFixture::new_runtime_backed(|_| {
        ScriptedTurn::Text("LATE-HANDLE-POSITION".to_string())
    });
    fixture.seed_source_mob(&["convener", "researcher"]).await;
    let owner = member_session(&fixture, "convener").await;
    let job_id = "council-job-late-handle";
    let council_id = fixture.council_id("relink-late-handle");
    fixture
        .state
        .temporary_council()
        .run_detached(
            one_participant_request(&fixture, "relink-late-handle"),
            TemporaryCouncilJobBinding::new(job_id, owner.clone()),
        )
        .await
        .expect("the council runs");
    let handle = fixture
        .state
        .handle_for(&fixture.source_mob_id())
        .await
        .expect("source mob handle");
    handle.stop().await.expect("stop the mob");
    let runtime = fixture.runtime_adapter.clone().expect("runtime-backed");
    runtime
        .unregister_session(&owner)
        .await
        .expect("the convener is not live after the restart");
    let council_store: std::sync::Arc<dyn meerkat_mob::store::TemporaryCouncilStore> =
        std::sync::Arc::new(
            meerkat_mob::store::SqliteTemporaryCouncilStore::open(fixture.realm_custody_path())
                .expect("open the durable council store"),
        );
    tokio::time::sleep(Duration::from_millis(5)).await;
    let restarted = meerkat_mob_mcp::MobMcpState::new_with_runtime_adapter(
        fixture.service.clone(),
        Some(std::sync::Arc::clone(&runtime)),
        meerkat_mob::MobControlPrincipal::Owner,
    )
    .expect("construct runtime authority")
    .with_temporary_council_store(council_store.clone())
    .into_shared();
    fixture.bind_continuations(&restarted);
    let mut sweep_passes = restarted.temporary_council_sweep_passes();

    // A verb before the host registers its mobs starts the sweep; its first
    // pass cannot resolve the convener. Hang guard only.
    assert!(
        restarted
            .handle_for(&fixture.source_mob_id())
            .await
            .is_err(),
        "the convener's mob is not registered yet"
    );
    tokio::time::timeout(
        Duration::from_mins(1),
        sweep_passes.wait_for(|passes| *passes >= 1),
    )
    .await
    .expect("the sweep finishes its first pass")
    .expect("sweep pass signal");
    assert!(
        completion_records(&fixture, &owner, job_id)
            .await
            .is_empty()
    );

    // The host registers the mob, then activates it: the sweep delivers.
    restarted
        .mob_insert_handle(fixture.source_mob_id(), handle.clone())
        .await;
    handle.resume().await.expect("activate the mob");
    let delivered = await_completion_records(&fixture, &owner, job_id).await;
    assert!(
        delivered[0].contains("LATE-HANDLE-POSITION"),
        "the council's real result is delivered: {}",
        delivered[0]
    );
    await_settled(&council_store, &council_id).await;
    assert_eq!(
        completion_records(&fixture, &owner, job_id).await.len(),
        1,
        "delivered exactly once"
    );
    fixture.teardown().await;
}

/// A detached council whose convener is a plain session (a top-level RPC,
/// REST or CLI session): the restarted host manages no mob that seats it,
/// and the session is not live at restart.
struct PlainConvenerCouncil {
    fixture: CouncilFixture,
    seen: SeenRequests,
    handle: meerkat_mob::MobHandle,
    runtime: std::sync::Arc<meerkat_runtime::MeerkatMachine>,
    owner: meerkat_core::SessionId,
    job_id: String,
    council_id: meerkat_mob::temporary_council::TemporaryCouncilId,
    store: std::sync::Arc<dyn meerkat_mob::store::TemporaryCouncilStore>,
}

impl PlainConvenerCouncil {
    async fn after_restart(tag: &str) -> Self {
        let seen = SeenRequests::default();
        let fixture = CouncilFixture::new_runtime_backed({
            let seen = seen.clone();
            move |request| {
                seen.record(request);
                ScriptedTurn::Text("RELINKED-POSITION".to_string())
            }
        });
        fixture.seed_source_mob(&["convener", "researcher"]).await;
        let owner = member_session(&fixture, "convener").await;
        let job_id = format!("council-job-plain-{tag}");
        let label = format!("relink-plain-{tag}");
        fixture
            .state
            .temporary_council()
            .run_detached(
                one_participant_request(&fixture, &label),
                TemporaryCouncilJobBinding::new(job_id.clone(), owner.clone()),
            )
            .await
            .expect("the council runs");
        let handle = fixture
            .state
            .handle_for(&fixture.source_mob_id())
            .await
            .expect("source mob handle");
        let runtime = fixture.runtime_adapter.clone().expect("runtime-backed");
        runtime
            .unregister_session(&owner)
            .await
            .expect("the convener is not live after the restart");
        let store: std::sync::Arc<dyn meerkat_mob::store::TemporaryCouncilStore> =
            std::sync::Arc::new(
                meerkat_mob::store::SqliteTemporaryCouncilStore::open(fixture.realm_custody_path())
                    .expect("open the durable council store"),
            );
        tokio::time::sleep(Duration::from_millis(5)).await;
        let council_id = fixture.council_id(&label);
        Self {
            fixture,
            seen,
            handle,
            runtime,
            owner,
            job_id,
            council_id,
            store,
        }
    }

    /// The restarted host: the durable council store and no mobs, so the
    /// convener is a plain session to it.
    fn restarted_state(&self) -> std::sync::Arc<meerkat_mob_mcp::MobMcpState> {
        let state = std::sync::Arc::new(
            meerkat_mob_mcp::MobMcpState::new_with_runtime_adapter(
                self.fixture.service.clone(),
                Some(std::sync::Arc::clone(&self.runtime)),
                meerkat_mob::MobControlPrincipal::Owner,
            )
            .expect("construct runtime authority")
            .with_temporary_council_store(self.store.clone()),
        );
        self.fixture.bind_continuations(&state);
        state
    }

    fn marker(&self) -> String {
        format!("Background council job {} finished (", self.job_id)
    }

    async fn relink_action(
        &self,
        state: &std::sync::Arc<meerkat_mob_mcp::MobMcpState>,
    ) -> Option<CouncilRelinkAction> {
        state
            .relink_detached_councils()
            .await
            .into_iter()
            .find(|report| report.council_id == self.council_id)
            .map(|report| report.action)
    }

    async fn settled(&self) -> bool {
        self.store
            .load(&self.council_id)
            .await
            .unwrap()
            .unwrap()
            .detached_job
            .is_some_and(|job| job.settled_at.is_some())
    }

    /// Wait until the convener's woken turn has run, then give a duplicate
    /// time to show.
    async fn await_one_wake(&self) {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
        while self.seen.turns_that_saw(&self.marker()) == 0 {
            assert!(
                tokio::time::Instant::now() < deadline,
                "the convener was never woken"
            );
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
        assert_eq!(
            self.seen.turns_that_saw(&self.marker()),
            1,
            "the convener is woken for one turn"
        );
    }
}

/// A plain-session convener that is not live at restart is made live by the
/// host's owner hook: the council's sealed result is recorded once, wakes the
/// convener once, and the job is settled.
#[tokio::test(flavor = "multi_thread")]
async fn relink_revives_a_plain_session_convener_through_the_host_hook() {
    let council = PlainConvenerCouncil::after_restart("hooked").await;
    let host = MobBackedOwnerHost::new(council.handle.clone(), "convener");
    let restarted = council.restarted_state();
    restarted.set_detached_owner_host(Some(host.clone()));

    assert_eq!(
        council.relink_action(&restarted).await,
        Some(CouncilRelinkAction::Delivered)
    );
    let delivered =
        await_completion_records(&council.fixture, &council.owner, &council.job_id).await;
    assert!(
        delivered[0].contains("RELINKED-POSITION"),
        "the council's real result is delivered: {}",
        delivered[0]
    );
    council.await_one_wake().await;
    assert_eq!(
        completion_records(&council.fixture, &council.owner, &council.job_id)
            .await
            .len(),
        1,
        "recorded exactly once"
    );
    assert_eq!(host.calls(), 1, "the hook made the convener live once");
    assert!(council.settled().await, "the delivered job is settled");
    council.fixture.teardown().await;
}

/// The same convener on a host without an owner hook: the re-link commits
/// and submits the outcome durably and settles the job, but nothing can make
/// the convener live, so nothing is recorded and it is not woken. The owed
/// outcome is applied, once, when the convener's session is attached again,
/// with no re-link of its own.
#[tokio::test(flavor = "multi_thread")]
async fn without_a_host_hook_a_plain_session_convener_is_delivered_on_attach() {
    let council = PlainConvenerCouncil::after_restart("unhooked").await;
    let restarted = council.restarted_state();

    assert_eq!(
        council.relink_action(&restarted).await,
        Some(CouncilRelinkAction::Delivered),
        "submitted durably"
    );
    assert!(
        council.settled().await,
        "a durable submission settles the job"
    );
    assert!(
        committed_for(
            &restarted,
            &meerkat::ContinuationOwner::Session {
                session_id: council.owner.clone(),
            },
            &council.job_id,
        )
        .await,
        "a convener whose stored binding names no mob of this host is a plain session to it: \
         the outcome is committed for the session"
    );
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(
        completion_records(&council.fixture, &council.owner, &council.job_id)
            .await
            .is_empty(),
        "nothing is recorded"
    );
    assert_eq!(council.seen.turns_that_saw(&council.marker()), 0, "no wake");

    // The convener's session is attached again: the outcome is applied once.
    council
        .handle
        .ensure_member_live(&meerkat_mob::AgentIdentity::from("convener"))
        .await
        .expect("attach the convener's session");
    await_completion_records(&council.fixture, &council.owner, &council.job_id).await;
    council.await_one_wake().await;
    assert_eq!(
        completion_records(&council.fixture, &council.owner, &council.job_id)
            .await
            .len(),
        1
    );
    council.fixture.teardown().await;
}

/// A council outcome owed to a member of the host's default mob when the
/// process died is delivered after the restart, as that member's: the
/// recovery sweep starts at the first verb, finds the convener's stored
/// binding naming a mob that is not loaded, and leaves the outcome owed
/// instead of committing it to the convener's session as a plain session.
/// The launch's serve loads the mob, the sweep runs again, and the outcome
/// is committed for the member and lands once. (The sweep that re-drives
/// an owed outcome takes the set's census before it resolves the convener:
/// `relink_delivers_a_council_sealed_before_the_restart_exactly_once` asks
/// it of a restarted set that no verb has touched.)
#[tokio::test(flavor = "multi_thread")]
async fn a_council_outcome_owed_to_a_default_mob_member_is_delivered_after_the_launchs_serve() {
    let launch = meerkat_mob::MobId::from(format!(
        "relink-launch-{}",
        &uuid::Uuid::new_v4().simple().to_string()[..12]
    ));
    let declare = |state: meerkat_mob_mcp::MobMcpState,
                   state_root: &std::path::Path,
                   launch: &meerkat_mob::MobId| {
        state
            .with_default_mob(meerkat_mob_mcp::DefaultMobDeclaration::persistent(
                launch.clone(),
                state_root
                    .parent()
                    .expect("the fixture root")
                    .join("launch.sqlite3"),
            ))
            .expect("the default mob is declared once")
    };
    let fixture = {
        let launch = launch.clone();
        CouncilFixture::new_with(
            |_| ScriptedTurn::Text("DEFAULT-MOB-POSITION".to_string()),
            move |state, state_root| declare(state, state_root, &launch),
        )
    };
    fixture
        .state
        .serve_default_mob(council_definition(launch.as_str()))
        .await
        .expect("the launch creates its default mob");
    for member in ["convener", "researcher"] {
        fixture
            .state
            .mob_spawn(
                &launch,
                ProfileName::from("participant"),
                identity(member),
                Some(meerkat_mob::MobRuntimeMode::TurnDriven),
                Some(meerkat_mob::MobBackendKind::Session),
                None,
            )
            .await
            .unwrap_or_else(|error| panic!("spawn default mob member {member}: {error}"));
    }
    let owner = fixture
        .state
        .handle_for(&launch)
        .await
        .expect("the default mob")
        .resolve_bridge_session_id(&AgentIdentity::from("convener"))
        .await
        .expect("the convener's session");
    let job_id = "council-job-default-mob";
    fixture
        .state
        .temporary_council()
        .run_detached(
            TemporaryCouncilRequest::new(
                fixture.council_id("relink-default-mob"),
                council_definition("template-is-replaced"),
                vec![TemporaryCouncilParticipantSpec::new(
                    0,
                    "analyst",
                    launch.clone(),
                    identity("researcher"),
                    identity("analyst"),
                    ProfileName::from("participant"),
                )],
                "Should we ship the migration this week?",
                TemporaryCouncilBounds::relative(Duration::from_mins(4), 1, 4096),
                MergeBackPolicy::NoMerge,
            ),
            TemporaryCouncilJobBinding::new(job_id, owner.clone()),
        )
        .await
        .expect("the council runs");
    assert!(
        completion_records(&fixture, &owner, job_id)
            .await
            .is_empty()
    );
    fixture.shut_down_predecessor().await;
    tokio::time::sleep(Duration::from_millis(5)).await;

    let restarted =
        fixture.restart_state_with(|state, state_root| declare(state, state_root, &launch));
    // The first verb takes the census and starts the recovery sweep. Its
    // convener is a member of the default mob, which awaits its launch's
    // serve: nothing reaches the member before that.
    restarted
        .mob_inventory()
        .await
        .expect("the first verb of the restarted set");
    // Many mobs are registered before the launch serves (child mobs, host
    // builds): more than the sweep has passes. None of them is the mob the
    // outcome waits for, so none uses a pass up.
    for index in 0..18 {
        restarted
            .mob_create_definition(council_definition(&format!("{launch}-extra-{index}")))
            .await
            .expect("a further mob is created before the launch's serve");
    }
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(
        completion_records(&fixture, &owner, job_id)
            .await
            .is_empty(),
        "nothing is delivered to a member of the default mob before the launch's serve"
    );
    let as_member = meerkat::ContinuationOwner::Member {
        mob_id: launch.to_string(),
        identity: "convener".to_string(),
    };
    let as_session = meerkat::ContinuationOwner::Session {
        session_id: owner.clone(),
    };
    assert!(
        !committed_for(&restarted, &as_member, job_id).await
            && !committed_for(&restarted, &as_session, job_id).await,
        "the outcome stays owed while the convener's mob awaits its serve: it is not committed \
         to the convener's session as a plain session"
    );
    restarted
        .serve_default_mob(council_definition(launch.as_str()))
        .await
        .expect("the launch serves its default mob");
    let delivered = await_completion_records(&fixture, &owner, job_id).await;
    assert_eq!(delivered.len(), 1, "the sweep delivers exactly once");
    assert!(
        delivered[0].contains("DEFAULT-MOB-POSITION"),
        "the council's real result is delivered: {}",
        delivered[0]
    );
    assert!(
        committed_for(&restarted, &as_member, job_id).await
            && !committed_for(&restarted, &as_session, job_id).await,
        "the outcome is committed for the member, bound to its mob, and never for its session \
         as a plain session"
    );
    for (_, handle) in restarted.mob_handles_snapshot().await.unwrap_or_default() {
        let _ = handle.shutdown().await;
    }
    fixture.teardown().await;
}

/// A council outcome owed to a member of a mob that is known and not loaded
/// (an on-demand set after a restart) is the member's: the re-link does not
/// commit it to the convener's session as a plain session. The delivery is
/// demand for the convener's mob, so the re-link loads it, as a live
/// delivery does, and commits the outcome for the member; it lands once.
#[tokio::test(flavor = "multi_thread")]
async fn a_council_outcome_owed_to_a_member_of_a_dormant_mob_loads_its_mob() {
    let fixture = CouncilFixture::new(|_| ScriptedTurn::Text("DORMANT-MOB-POSITION".to_string()));
    fixture.seed_source_mob(&["convener", "researcher"]).await;
    let owner = member_session(&fixture, "convener").await;
    let job_id = "council-job-dormant-mob";
    fixture
        .state
        .temporary_council()
        .run_detached(
            one_participant_request(&fixture, "relink-dormant-mob"),
            TemporaryCouncilJobBinding::new(job_id, owner.clone()),
        )
        .await
        .expect("the council runs");
    fixture.shut_down_predecessor().await;
    tokio::time::sleep(Duration::from_millis(5)).await;

    let restarted = fixture.restart_state_on_demand();
    assert_eq!(
        restarted
            .mob_inventory()
            .await
            .expect("the inventory")
            .dormant,
        vec![fixture.source_mob_id()],
        "the convener's mob is known and not loaded after the restart"
    );
    let reports = restarted.relink_detached_councils().await;
    let report = reports
        .iter()
        .find(|report| report.council_id == fixture.council_id("relink-dormant-mob"))
        .expect("the council is visited");
    assert_eq!(report.action, CouncilRelinkAction::Delivered);
    let as_member = meerkat::ContinuationOwner::Member {
        mob_id: fixture.source_mob_id().to_string(),
        identity: "convener".to_string(),
    };
    let as_session = meerkat::ContinuationOwner::Session {
        session_id: owner.clone(),
    };
    assert!(
        committed_for(&restarted, &as_member, job_id).await
            && !committed_for(&restarted, &as_session, job_id).await,
        "the outcome is committed for the member, not for its session as a plain session"
    );
    assert!(
        restarted
            .mob_inventory()
            .await
            .expect("the inventory")
            .dormant
            .is_empty(),
        "the delivery loaded the convener's mob"
    );
    let delivered = await_completion_records(&fixture, &owner, job_id).await;
    assert_eq!(delivered.len(), 1, "the outcome lands exactly once");
    assert!(
        delivered[0].contains("DORMANT-MOB-POSITION"),
        "the council's real result is delivered: {}",
        delivered[0]
    );
    for (_, handle) in restarted.mob_handles_snapshot().await.unwrap_or_default() {
        let _ = handle.shutdown().await;
    }
    fixture.teardown().await;
}
