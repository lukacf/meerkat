//! A run whose cursor names an input a restart discards beside one it
//! keeps continues on the input it keeps.
//!
//! A restart discards an ephemeral input (a peer's response progress, for
//! one) and keeps a durable one. The store never holds an ephemeral input
//! as bound to its run, and a cursor names an input only from a round
//! commit that lists it, so the content of the discarded input already
//! stands in the run's committed rounds. A run whose cursor names such an
//! input beside a durable one that is still bound to the run therefore goes
//! on without it:
//!
//! - the registration observes the run as continuable, marks it resumable,
//!   keeps the durable input bound, discards the ephemeral one and records
//!   that discard on its live authority (the store holds no row of the
//!   input afterwards);
//! - the recovery drive that is given the registration's runtime owner
//!   reads the record and continues the run, with a cursor that names the
//!   kept input alone, and the loop resumes the run with that input.
//!
//! The record is live only. A drive that is not given the owner reads the
//! stored cursor as naming an input that is not bound and commits the run
//! as interrupted, as every drive did before.
//!
//! The tail is stood by the rig, as in the neighbouring restart rows: the
//! scripted runner commits no session document, and it has no session
//! service, so a row calls the session's tail recovery itself where a start
//! calls it.

use super::ephemeral_input_row_never_bound::{
    active_run, dispatches, ephemeral_response_progress, standing_tail_run, stored_row,
};
use super::*;

use meerkat_core::lifecycle::RuntimeExecutionKind;

/// An input's phase and the run it is bound to.
type Seed = (InputLifecycleState, Option<RunId>);

/// How a recovery drive answered: its outcome, and for a continued run the
/// inputs the handed tail's cursor names.
fn drive_answer(
    outcome: &crate::recovery::DurableTailRecoveryOutcome,
) -> (String, Option<Vec<InputId>>) {
    match outcome {
        crate::recovery::DurableTailRecoveryOutcome::Committed { disposition, .. } => {
            (format!("committed {disposition:?}"), None)
        }
        crate::recovery::DurableTailRecoveryOutcome::AlreadyAligned { .. } => {
            ("already aligned".to_string(), None)
        }
        crate::recovery::DurableTailRecoveryOutcome::Held => ("held".to_string(), None),
        crate::recovery::DurableTailRecoveryOutcome::Refused => ("refused".to_string(), None),
        crate::recovery::DurableTailRecoveryOutcome::Continue { candidate, .. } => (
            "continue".to_string(),
            candidate
                .try_run_cursor()
                .expect("the continued tail's cursor reads")
                .map(|cursor| cursor.bound_input_ids),
        ),
    }
}

/// A run that started with a waiting response progress and a durable peer
/// steer, killed at a committed round: the crashed rig's store, its session,
/// the run, the progress and the steer.
struct MixedRunAtACommittedRound {
    session_id: SessionId,
    run: RunId,
    progress: InputId,
    steer: InputId,
}

async fn a_mixed_run_killed_at_a_committed_round(
    store: &Arc<dyn crate::store::RuntimeStore>,
) -> MixedRunAtACommittedRound {
    let crashed = DurableSteerRig::persistent(Arc::clone(store)).await;
    let session_id = crashed.session_id.clone();

    // The progress wakes nothing; the steer starts one run with both.
    let progress = ephemeral_response_progress();
    let progress_id = progress.id().clone();
    crashed.admit(progress).await;
    let steer = peer_steer("a word from the peer");
    let steer_id = steer.id().clone();
    crashed.admit(steer).await;
    crashed.wait_for_apply_calls(1).await;
    let run = active_run(&crashed);
    assert_eq!(
        crashed.script.primitives(),
        vec![vec![progress_id.clone(), steer_id.clone()]],
        "one run starts with the waiting progress and the steer"
    );
    // The run's round commit: its provisional tail, whose cursor names both
    // inputs.
    super::next_request_recovery::observed_today::stand_continuable_run_tail(
        store,
        &session_id,
        &run,
        &[progress_id.clone(), steer_id.clone()],
    )
    .await;
    assert_eq!(
        (
            stored_row(store, &session_id, &progress_id)
                .await
                .map(|stored| (stored.seed.phase, stored.seed.last_run_id)),
            stored_row(store, &session_id, &steer_id)
                .await
                .map(|stored| (stored.seed.phase, stored.seed.last_run_id)),
        ),
        (
            Some((InputLifecycleState::Queued, None)),
            Some((InputLifecycleState::Staged, Some(run.clone()))),
        ),
        "the store holds the progress as its queued admission row and the steer bound to the run"
    );
    // The first runtime is never driven again, as when its process dies with
    // the run open.
    std::mem::forget(crashed);
    MixedRunAtACommittedRound {
        session_id,
        run,
        progress: progress_id,
        steer: steer_id,
    }
}

/// What the next process holds of the killed run after its registration and
/// the recovery drive it is given.
#[derive(Debug, PartialEq, Eq)]
struct AfterTheRegistration {
    /// The run the registration keeps marked as resumable, if any.
    resumable_run: Option<RunId>,
    /// The inputs of the stored cursor the registration recorded as
    /// discarded.
    recorded_as_discarded: Vec<InputId>,
    /// Whether the store still holds the progress input's row.
    progress_row_in_the_store: bool,
    /// What the store holds for the steer.
    steer_stored: Option<Seed>,
    /// What the same-process read answers from the store alone, and what it
    /// answers when it is given the registration's owner: whether the run's
    /// tail continues, and the inputs its cursor then names.
    open_run_from_the_store_alone: Option<Vec<InputId>>,
    open_run_under_the_owner: Option<Vec<InputId>>,
}

async fn after_the_registration(
    store: &Arc<dyn crate::store::RuntimeStore>,
    next: &MeerkatMachine,
    killed: &MixedRunAtACommittedRound,
) -> AfterTheRegistration {
    let cursor_inputs = |continuation: Option<crate::recovery::OpenRunContinuation>| {
        continuation.and_then(|continuation| {
            continuation
                .candidate
                .try_run_cursor()
                .expect("the tail's cursor reads")
                .map(|cursor| cursor.bound_input_ids)
        })
    };
    let mut recorded_as_discarded = next
        .recovery_discarded_cursor_inputs(&killed.session_id)
        .await
        .into_iter()
        .collect::<Vec<_>>();
    recorded_as_discarded.sort_by_key(ToString::to_string);
    AfterTheRegistration {
        resumable_run: next.resumable_run_id(&killed.session_id).await,
        recorded_as_discarded,
        progress_row_in_the_store: stored_row(store, &killed.session_id, &killed.progress)
            .await
            .is_some(),
        steer_stored: stored_row(store, &killed.session_id, &killed.steer)
            .await
            .map(|stored| (stored.seed.phase, stored.seed.last_run_id)),
        open_run_from_the_store_alone: cursor_inputs(
            crate::recovery::observe_open_run_continuation(store.as_ref(), &killed.session_id)
                .await
                .expect("the same-process read answers"),
        ),
        open_run_under_the_owner: cursor_inputs(
            crate::recovery::observe_open_run_continuation_under_owner(
                store.as_ref(),
                &killed.session_id,
                next,
            )
            .await
            .expect("the same-process read answers under the owner"),
        ),
    }
}

/// The registration's facts for a mixed run, whichever drive follows.
fn the_run_is_kept_for_its_durable_input(
    killed: &MixedRunAtACommittedRound,
) -> AfterTheRegistration {
    AfterTheRegistration {
        resumable_run: Some(killed.run.clone()),
        recorded_as_discarded: vec![killed.progress.clone()],
        progress_row_in_the_store: false,
        steer_stored: Some((InputLifecycleState::Staged, Some(killed.run.clone()))),
        open_run_from_the_store_alone: None,
        open_run_under_the_owner: Some(vec![killed.steer.clone()]),
    }
}

/// The next process registers the session: it marks the run resumable,
/// keeps the steer bound, discards the progress and records that discard.
/// The drive it is given, under the session's hosting claim, continues the
/// run with a cursor that names the steer alone; the loop resumes the run
/// with the steer, and the steer ends consumed by it.
async fn a_run_cut_holding_a_discarded_input_beside_a_durable_steer_continues_on_the_steer(
    store: Arc<dyn crate::store::RuntimeStore>,
) {
    let killed = a_mixed_run_killed_at_a_committed_round(&store).await;
    let session_id = killed.session_id.clone();

    let next = Arc::new(
        MeerkatMachine::persistent_without_blobs(Arc::clone(&store)).expect("persistent machine"),
    );
    let _bindings = next
        .prepare_bindings(session_id.clone())
        .await
        .expect("prepare generated runtime bindings");
    assert_eq!(
        after_the_registration(&store, &next, &killed).await,
        the_run_is_kept_for_its_durable_input(&killed),
        "the registration marks the run resumable, keeps the steer bound, discards the progress \
         and records that discard; the same-process read continues the run only when it is \
         given the registration's owner"
    );

    // The start's tail recovery, as a host's session service calls it:
    // under the session's hosting claim, with the runtime owner.
    let claim = next
        .hosting_authority()
        .grant(&session_id)
        .expect("this owner hosts the session");
    let (outcome, _) = crate::recovery::recover_durable_tail_under_hosting_claim(
        store.as_ref(),
        &session_id,
        &next,
        &claim,
        crate::recovery::DurableTailDriveRole::Host,
    )
    .await
    .expect("the start's tail recovery answers");
    assert_eq!(
        (
            drive_answer(&outcome),
            standing_tail_run(&store, &session_id).await,
        ),
        (
            ("continue".to_string(), Some(vec![killed.steer.clone()])),
            Some(killed.run.clone()),
        ),
        "the drive continues the run: the tail it hands over names the steer alone, and nothing \
         is written"
    );

    // The loop resumes the run with the steer.
    let rig =
        DurableSteerRig::with_adapter_for_session(Arc::clone(&next), session_id.clone()).await;
    rig.wait_for_apply_calls(1).await;
    assert_eq!(
        (dispatches(&rig), active_run(&rig)),
        (
            vec![(
                Some(RuntimeExecutionKind::ResumeRun),
                vec![killed.steer.clone()]
            )],
            killed.run.clone(),
        ),
        "the executor is asked for the same run, as a resumed run, with the steer alone"
    );
    // The run is current now and its mark is gone, and it has committed no
    // round of its own: the stored cursor still names the progress. The
    // record outlives the mark, so the store-owned drive given the owner
    // still reads the run as the open run it is and commits nothing.
    let (while_current, _) =
        crate::recovery::recover_durable_tail_retaining_committed_whole_blob_under_owner(
            store.as_ref(),
            &session_id,
            &next,
        )
        .await
        .expect("the store-owned tail recovery answers while the run is current");
    assert_eq!(
        (
            next.resumable_run_id(&session_id).await,
            drive_answer(&while_current),
            standing_tail_run(&store, &session_id).await,
        ),
        (
            None,
            ("continue".to_string(), Some(vec![killed.steer.clone()])),
            Some(killed.run.clone()),
        ),
        "while the continued run is current and before its own round commit, the store-owned \
         drive given the owner commits nothing"
    );
    // The scripted runner commits no session document, so the hand-stood
    // tail leaves the store before the run's terminal.
    super::waits_across_a_restart::discard_the_stood_tail_of(&store, &session_id).await;
    rig.script.step(RunnerStep::Finish);
    rig.wait_for_phase(&killed.steer, InputLifecycleState::Consumed)
        .await;
    assert_eq!(
        (
            dispatches(&rig).len(),
            rig.adapter.resumable_run_id(&session_id).await,
            rig.stored(&killed.progress).await.is_some(),
        ),
        (1, None, false),
        "the steer is consumed by the one resumed dispatch, no run stays marked, and the \
         progress is not in the driver"
    );
}

#[tokio::test]
async fn a_run_cut_holding_a_discarded_input_beside_a_durable_steer_continues_on_the_steer_in_memory()
 {
    a_run_cut_holding_a_discarded_input_beside_a_durable_steer_continues_on_the_steer(Arc::new(
        crate::store::InMemoryRuntimeStore::new(),
    ))
    .await;
}

#[cfg(feature = "sqlite-store")]
#[tokio::test]
async fn a_run_cut_holding_a_discarded_input_beside_a_durable_steer_continues_on_the_steer_on_sqlite()
 {
    let directory = tempfile::tempdir().unwrap();
    a_run_cut_holding_a_discarded_input_beside_a_durable_steer_continues_on_the_steer(Arc::new(
        crate::store::SqliteRuntimeStore::new(directory.path().join("runtime.sqlite")).unwrap(),
    ))
    .await;
}

/// The same registration, followed by a drive that is not given its owner
/// (the store-owned drive): the record is live only, so that drive reads the
/// stored cursor as naming an input that is not bound and commits the run
/// as interrupted. The steer ends consumed with that commit, as before. A
/// session service with a runtime owner never drives this way: every drive
/// it runs is given the owner, because a commit under the registration's
/// mark would leave the run marked over a closed tail.
#[tokio::test]
async fn a_drive_without_the_registrations_owner_commits_the_mixed_run_as_interrupted() {
    let store: Arc<dyn crate::store::RuntimeStore> =
        Arc::new(crate::store::InMemoryRuntimeStore::new());
    let killed = a_mixed_run_killed_at_a_committed_round(&store).await;
    let session_id = killed.session_id.clone();

    let next = Arc::new(
        MeerkatMachine::persistent_without_blobs(Arc::clone(&store)).expect("persistent machine"),
    );
    let _bindings = next
        .prepare_bindings(session_id.clone())
        .await
        .expect("prepare generated runtime bindings");
    assert_eq!(
        after_the_registration(&store, &next, &killed).await,
        the_run_is_kept_for_its_durable_input(&killed),
        "the registration is the same"
    );

    let outcome = crate::recovery::recover_durable_tail(store.as_ref(), &session_id)
        .await
        .expect("the store-owned tail recovery answers");
    assert_eq!(
        (
            drive_answer(&outcome),
            standing_tail_run(&store, &session_id).await,
            stored_row(&store, &session_id, &killed.steer)
                .await
                .map(|stored| (stored.seed.phase, stored.seed.terminal_outcome)),
        ),
        (
            ("committed RepairAndCommitInterrupted".to_string(), None),
            None,
            Some((
                InputLifecycleState::Consumed,
                Some(crate::input_state::InputTerminalOutcome::Consumed)
            )),
        ),
        "a drive that is not given the owner commits the run as interrupted, and the steer ends \
         consumed with that commit"
    );
}

/// The same registration, followed by the store-owned drive a session
/// service runs outside a hosting claim, given the registration's owner: it
/// reads the same record and answers the open run to continue, with a
/// cursor that names the steer alone, and writes nothing.
#[tokio::test]
async fn the_store_owned_drive_given_the_owner_continues_the_mixed_run() {
    let store: Arc<dyn crate::store::RuntimeStore> =
        Arc::new(crate::store::InMemoryRuntimeStore::new());
    let killed = a_mixed_run_killed_at_a_committed_round(&store).await;
    let session_id = killed.session_id.clone();

    let next = Arc::new(
        MeerkatMachine::persistent_without_blobs(Arc::clone(&store)).expect("persistent machine"),
    );
    let _bindings = next
        .prepare_bindings(session_id.clone())
        .await
        .expect("prepare generated runtime bindings");
    let (outcome, _) =
        crate::recovery::recover_durable_tail_retaining_committed_whole_blob_under_owner(
            store.as_ref(),
            &session_id,
            &next,
        )
        .await
        .expect("the store-owned tail recovery answers under the owner");
    assert_eq!(
        (
            drive_answer(&outcome),
            standing_tail_run(&store, &session_id).await,
            next.resumable_run_id(&session_id).await,
        ),
        (
            ("continue".to_string(), Some(vec![killed.steer.clone()])),
            Some(killed.run.clone()),
            Some(killed.run.clone()),
        ),
        "given the owner, the store-owned drive continues the run the registration keeps marked \
         and writes nothing"
    );
}

/// What is read after a recycle of the session was asked for beside a run
/// its registration keeps marked, before the run resumes.
#[derive(Debug, PartialEq, Eq)]
struct AfterARecycle {
    /// Whether the recycle was refused.
    recycle_refused: bool,
    /// The run the registration keeps marked as resumable, if any.
    resumable_run: Option<RunId>,
    /// The inputs of the stored cursor recorded as discarded.
    recorded_as_discarded: Vec<InputId>,
    /// What a status read answers for the steer.
    steer_status: Option<Seed>,
    /// What the store holds for the steer.
    steer_stored: Option<Seed>,
    /// How the start's tail recovery under the hosting claim answers.
    drive: (String, Option<Vec<InputId>>),
    /// What the executor was asked to run within the row's bound.
    dispatched: Vec<(Option<RuntimeExecutionKind>, Vec<InputId>)>,
}

/// A run killed at a committed round, its next registration, a recycle of
/// the session before the run resumes, the start's tail recovery and the
/// loop. With `mixed` the run started with a waiting response progress and
/// a durable steer; without, with the steer alone.
async fn after_a_recycle_before_the_kept_run_resumes(
    mixed: bool,
) -> (AfterARecycle, RunId, InputId) {
    let store: Arc<dyn crate::store::RuntimeStore> =
        Arc::new(crate::store::InMemoryRuntimeStore::new());
    let (session_id, run, steer, discarded) = if mixed {
        let killed = a_mixed_run_killed_at_a_committed_round(&store).await;
        (
            killed.session_id,
            killed.run,
            killed.steer,
            vec![killed.progress],
        )
    } else {
        let crashed = DurableSteerRig::persistent(Arc::clone(&store)).await;
        let session_id = crashed.session_id.clone();
        let steer = peer_steer("a word from the peer");
        let steer_id = steer.id().clone();
        crashed.admit(steer).await;
        crashed.wait_for_apply_calls(1).await;
        let run = active_run(&crashed);
        super::next_request_recovery::observed_today::stand_continuable_run_tail(
            &store,
            &session_id,
            &run,
            std::slice::from_ref(&steer_id),
        )
        .await;
        std::mem::forget(crashed);
        (session_id, run, steer_id, Vec::new())
    };
    let runtime_id = MeerkatMachine::logical_runtime_id(&session_id);

    let next = Arc::new(
        MeerkatMachine::persistent_without_blobs(Arc::clone(&store)).expect("persistent machine"),
    );
    let _bindings = next
        .prepare_bindings(session_id.clone())
        .await
        .expect("prepare generated runtime bindings");
    assert_eq!(
        (
            next.resumable_run_id(&session_id).await,
            next.recovery_discarded_cursor_inputs(&session_id)
                .await
                .into_iter()
                .collect::<Vec<_>>(),
        ),
        (Some(run.clone()), discarded.clone()),
        "the registration keeps the run marked"
    );

    let recycle = crate::traits::RuntimeControlPlane::recycle(next.as_ref(), &runtime_id).await;
    let claim = next
        .hosting_authority()
        .grant(&session_id)
        .expect("this owner hosts the session");
    let (outcome, _) = crate::recovery::recover_durable_tail_under_hosting_claim(
        store.as_ref(),
        &session_id,
        &next,
        &claim,
        crate::recovery::DurableTailDriveRole::Host,
    )
    .await
    .expect("the start's tail recovery answers");
    let resumable_run = next.resumable_run_id(&session_id).await;
    let recorded_as_discarded = next
        .recovery_discarded_cursor_inputs(&session_id)
        .await
        .into_iter()
        .collect::<Vec<_>>();
    let rig =
        DurableSteerRig::with_adapter_for_session(Arc::clone(&next), session_id.clone()).await;
    let mut observable = rig.script.applies_observable.subscribe();
    let _ = tokio::time::timeout(
        Duration::from_secs(20),
        observable.wait_for(|applies| *applies >= 1),
    )
    .await;
    let after = AfterARecycle {
        recycle_refused: recycle.is_err(),
        resumable_run,
        recorded_as_discarded,
        steer_status: rig
            .stored(&steer)
            .await
            .map(|stored| (stored.seed.phase, stored.seed.last_run_id)),
        steer_stored: stored_row(&store, &session_id, &steer)
            .await
            .map(|stored| (stored.seed.phase, stored.seed.last_run_id)),
        drive: drive_answer(&outcome),
        dispatched: dispatches(&rig),
    };
    (after, run, steer)
}

/// A recycle of the session asked for after the registration that kept a run
/// marked, before the run resumes. The machine takes a recycle only while no
/// run is marked resumable, so this one is refused and changes nothing: the
/// record of the discarded input stands, the run stays marked, its steer
/// stays staged and bound to it in the live driver as in the store, the
/// drive still answers the open run to continue on the steer alone, and the
/// loop resumes the run with the steer.
///
/// A run of a durable steer alone reads the same, but for the record: the
/// row holds the two against each other.
#[tokio::test]
async fn a_recycle_asked_before_a_kept_mixed_run_resumes_is_refused_and_the_run_continues() {
    let (durable_only, durable_run, durable_steer) =
        after_a_recycle_before_the_kept_run_resumes(false).await;
    let (mixed, mixed_run, mixed_steer) = after_a_recycle_before_the_kept_run_resumes(true).await;
    assert_eq!(
        (
            durable_only.recorded_as_discarded.len(),
            mixed.recorded_as_discarded.len(),
            &mixed.resumable_run,
            &mixed.drive,
        ),
        (
            0,
            1,
            &Some(mixed_run.clone()),
            &("continue".to_string(), Some(vec![mixed_steer.clone()])),
        ),
        "after the refused recycle the mixed run is still marked, its record of the discarded \
         input stands, and the drive continues it on the steer alone"
    );
    // Everything else, with each run's own ids taken out.
    let shape = |after: &AfterARecycle, run: &RunId, steer: &InputId| {
        (
            after.recycle_refused,
            after.resumable_run.as_ref() == Some(run),
            after
                .steer_status
                .as_ref()
                .map(|(phase, last_run)| (*phase, last_run.as_ref() == Some(run))),
            after
                .steer_stored
                .as_ref()
                .map(|(phase, last_run)| (*phase, last_run.as_ref() == Some(run))),
            after.drive.0.clone(),
            after
                .dispatched
                .iter()
                .map(|(kind, inputs)| {
                    (
                        *kind == Some(RuntimeExecutionKind::ResumeRun),
                        inputs.as_slice() == std::slice::from_ref(steer),
                    )
                })
                .collect::<Vec<_>>(),
        )
    };
    let refused_and_resumed = (
        true,
        true,
        Some((InputLifecycleState::Staged, true)),
        Some((InputLifecycleState::Staged, true)),
        "continue".to_string(),
        vec![(true, true)],
    );
    assert_eq!(
        (
            shape(&mixed, &mixed_run, &mixed_steer),
            shape(&durable_only, &durable_run, &durable_steer),
        ),
        (refused_and_resumed.clone(), refused_and_resumed),
        "the recycle is refused beside a kept mixed run as beside a kept run of a durable steer \
         alone: the steer stays staged and bound, live and stored, and the loop resumes the run \
         with it"
    );
}

/// A new registration finds the stored cursor still naming the progress,
/// whose row an earlier registration deleted, and holds no record of that
/// discard: it marks no run, and the drive it is given commits the run as
/// interrupted. This is what a second restart meets before the continued
/// run has committed a round of its own.
#[tokio::test]
async fn a_later_registration_holds_no_record_and_the_run_is_committed_as_interrupted() {
    let store: Arc<dyn crate::store::RuntimeStore> =
        Arc::new(crate::store::InMemoryRuntimeStore::new());
    let killed = a_mixed_run_killed_at_a_committed_round(&store).await;
    let session_id = killed.session_id.clone();

    // The first restart: its registration discards the progress, and the
    // process dies before the continued run commits a round.
    let first = Arc::new(
        MeerkatMachine::persistent_without_blobs(Arc::clone(&store)).expect("persistent machine"),
    );
    let _bindings = first
        .prepare_bindings(session_id.clone())
        .await
        .expect("prepare generated runtime bindings");
    assert_eq!(
        after_the_registration(&store, &first, &killed).await,
        the_run_is_kept_for_its_durable_input(&killed),
        "the first restart keeps the run for its steer"
    );
    std::mem::forget(first);

    // The second restart.
    let second = Arc::new(
        MeerkatMachine::persistent_without_blobs(Arc::clone(&store)).expect("persistent machine"),
    );
    let _bindings = second
        .prepare_bindings(session_id.clone())
        .await
        .expect("prepare generated runtime bindings");
    let claim = second
        .hosting_authority()
        .grant(&session_id)
        .expect("this owner hosts the session");
    let (outcome, _) = crate::recovery::recover_durable_tail_under_hosting_claim(
        store.as_ref(),
        &session_id,
        &second,
        &claim,
        crate::recovery::DurableTailDriveRole::Host,
    )
    .await
    .expect("the start's tail recovery answers");
    assert_eq!(
        (
            second.resumable_run_id(&session_id).await,
            second
                .recovery_discarded_cursor_inputs(&session_id)
                .await
                .len(),
            drive_answer(&outcome),
            standing_tail_run(&store, &session_id).await,
        ),
        (
            None,
            0,
            ("committed RepairAndCommitInterrupted".to_string(), None),
            None,
        ),
        "the second restart marks no run and records nothing, and its drive commits the run as \
         interrupted"
    );
}
