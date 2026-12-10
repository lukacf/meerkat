//! The stored row of an ephemeral input is never bound to its run.
//!
//! An ephemeral input is one a restart discards: recovery drops its row
//! when the input is unfinished. A run's provisional tail carries a cursor
//! that names the run's inputs, and a host continues the tail's run after a
//! restart only when the store holds every one of those inputs bound to
//! that run (Staged, Applied or AppliedPendingConsumption with the run as
//! its last run). A 0.9.19 host counts a stored row as bound whatever its
//! durability, then discards the ephemeral row: it keeps the run marked as
//! resumable with nothing left to resume it with, and the session serves no
//! further work.
//!
//! So the persistent driver never writes that bound row. The stored row of
//! an ephemeral input stays its admission row (Queued, no run) while its
//! turn runs, and becomes its terminal row with the run's last commit. The
//! live driver holds the input's real phase and run throughout, and a
//! status read answers from it. After a kill at a committed round every
//! host finds a cursor whose input is not bound: it closes the tail as an
//! interrupted run's, discards the queued ephemeral row and serves the work
//! queued behind it.
//!
//! The tail is stood by the rig, as in the neighbouring restart rows: the
//! scripted runner commits no session document, and it has no session
//! service, so a row calls the session's tail recovery itself where a start
//! calls it. Admission, staging, the row writes, the registration, both
//! recoveries and the loop are the runtime's own.

use super::*;

use crate::input_state::InputTerminalOutcome;
use meerkat_core::lifecycle::RuntimeExecutionKind;

/// A prompt a restart discards.
fn ephemeral_prompt(text: &str) -> Input {
    let mut input = queued_prompt(text);
    if let Input::Prompt(prompt) = &mut input {
        prompt.header.durability = crate::input::InputDurability::Ephemeral;
    }
    input
}

/// Progress on a request this session sent, as the comms bridge admits it:
/// ephemeral, on no lane of its choosing.
pub(super) fn ephemeral_response_progress() -> Input {
    Input::Peer(crate::input::PeerInput {
        directed_interaction_id: None,
        objective_id: None,
        system_prompts: Vec::new(),
        injected_context: Vec::new(),
        sender_taint: None,
        header: crate::input::InputHeader {
            ingress_context: None,
            retained_resume: None,
            authority_association: None,
            id: InputId::new(),
            timestamp: chrono::Utc::now(),
            source: crate::input::InputOrigin::Peer {
                peer_id: "peer-1".into(),
                display_identity: None,
                runtime_id: None,
            },
            durability: crate::input::InputDurability::Ephemeral,
            visibility: crate::input::InputVisibility::default(),
            idempotency_key: None,
            supersession_key: None,
            correlation_id: None,
            requester: None,
        },
        convention: Some(crate::input::PeerConvention::ResponseProgress {
            request_id: "request-1".to_string(),
            phase: crate::input::ResponseProgressPhase::InProgress,
        }),
        content: "the peer is working on it".into(),
        payload: None,
        handling_mode: None,
        in_reply_to: None,
    })
}

/// An input's phase and the run it is bound to.
type Seed = (InputLifecycleState, Option<RunId>);

/// The row the store holds for `input_id`.
pub(super) async fn stored_row(
    store: &Arc<dyn crate::store::RuntimeStore>,
    session_id: &SessionId,
    input_id: &InputId,
) -> Option<crate::input_state::StoredInputState> {
    store
        .load_input_state(&MeerkatMachine::logical_runtime_id(session_id), input_id)
        .await
        .expect("the input's stored row reads")
}

/// The run each stored input is bound to as a 0.9.19 host's recovery counts
/// it: every stored row in Staged, Applied or AppliedPendingConsumption
/// with a last run, whatever its durability.
pub(super) async fn bound_as_a_0_9_19_host_counts(
    store: &Arc<dyn crate::store::RuntimeStore>,
    session_id: &SessionId,
) -> Vec<(InputId, RunId)> {
    let snapshot = store
        .load_input_states_with_versions(&MeerkatMachine::logical_runtime_id(session_id))
        .await
        .expect("the store lists its input rows");
    let (rows, _revision, _token) = snapshot.into_parts();
    rows.into_iter()
        .filter_map(|(bundle, _digest)| {
            let bound_phase = matches!(
                bundle.seed.phase,
                InputLifecycleState::Staged
                    | InputLifecycleState::Applied
                    | InputLifecycleState::AppliedPendingConsumption
            );
            let run_id = bundle.seed.last_run_id?;
            bound_phase.then_some((bundle.state.input_id, run_id))
        })
        .collect()
}

/// What is read of an input while its turn runs.
#[derive(Debug, PartialEq, Eq)]
struct DuringTheRun {
    /// What a status read of the input answers: the live driver's word.
    status_read: Option<Seed>,
    /// What the store holds for the input.
    stored_row: Option<Seed>,
    /// The inputs a 0.9.19 host's recovery would count as bound to a run.
    bound_for_a_0_9_19_host: Vec<(InputId, RunId)>,
}

async fn during_the_run(
    rig: &DurableSteerRig,
    store: &Arc<dyn crate::store::RuntimeStore>,
    input_id: &InputId,
) -> DuringTheRun {
    DuringTheRun {
        status_read: rig
            .stored(input_id)
            .await
            .map(|stored| (stored.seed.phase, stored.seed.last_run_id)),
        stored_row: stored_row(store, &rig.session_id, input_id)
            .await
            .map(|stored| (stored.seed.phase, stored.seed.last_run_id)),
        bound_for_a_0_9_19_host: bound_as_a_0_9_19_host_counts(store, &rig.session_id).await,
    }
}

/// How an input's stored row ends: its phase, its terminal, and whether it
/// names `run_id` as its last run.
type StoredEnd = (InputLifecycleState, Option<InputTerminalOutcome>, bool);

/// The stored row of `input_id` once it holds a terminal. A row that holds
/// none within the bound is returned as it stands.
async fn stored_end(
    store: &Arc<dyn crate::store::RuntimeStore>,
    session_id: &SessionId,
    input_id: &InputId,
    run_id: &RunId,
) -> Option<StoredEnd> {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    loop {
        let row = stored_row(store, session_id, input_id).await.map(|stored| {
            (
                stored.seed.phase,
                stored.seed.terminal_outcome,
                stored.seed.last_run_id.as_ref() == Some(run_id),
            )
        });
        let ended = row.as_ref().is_some_and(|row| row.1.is_some());
        if ended || tokio::time::Instant::now() >= deadline {
            return row;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
}

/// The run the scripted runner is inside.
pub(super) fn active_run(rig: &DurableSteerRig) -> RunId {
    rig.script
        .active_run
        .lock()
        .unwrap()
        .clone()
        .expect("active run")
}

/// From admission to its terminal row, the store never holds an ephemeral
/// input bound to its run, while a status read answers the live driver's
/// word; a durable input's row is bound as before; and both end with the
/// same terminal row.
async fn the_stored_row_of_an_ephemeral_input_is_not_bound_while_its_turn_runs(
    store: Arc<dyn crate::store::RuntimeStore>,
) {
    let rig = DurableSteerRig::persistent(Arc::clone(&store)).await;

    let ephemeral = ephemeral_prompt("an ephemeral prompt");
    let ephemeral_id = ephemeral.id().clone();
    rig.admit(ephemeral).await;
    rig.wait_for_apply_calls(1).await;
    let ephemeral_run = active_run(&rig);
    assert_eq!(
        stored_row(&store, &rig.session_id, &ephemeral_id)
            .await
            .and_then(|stored| stored.state.durability),
        Some(crate::input::InputDurability::Ephemeral),
        "the store holds the input's admission row, with its durability"
    );
    assert_eq!(
        during_the_run(&rig, &store, &ephemeral_id).await,
        DuringTheRun {
            status_read: Some((InputLifecycleState::Staged, Some(ephemeral_run.clone()))),
            stored_row: Some((InputLifecycleState::Queued, None)),
            bound_for_a_0_9_19_host: Vec::new(),
        },
        "while an ephemeral input's turn runs, a status read answers its live phase and run, \
         and the store holds its admission row: no host counts it as bound to the run"
    );

    // The turn ends: the terminal row is written with the run's last commit
    // and the live input is archived. A failed archive would degrade the
    // runtime, and the next admission below would be refused.
    rig.script.step(RunnerStep::Finish);
    rig.wait_for_phase(&ephemeral_id, InputLifecycleState::Consumed)
        .await;
    let ephemeral_end = stored_end(&store, &rig.session_id, &ephemeral_id, &ephemeral_run).await;

    // A durable input, the same way: its row is bound to its run as before.
    let durable = queued_prompt("a durable prompt");
    let durable_id = durable.id().clone();
    rig.admit(durable).await;
    rig.wait_for_apply_calls(2).await;
    let durable_run = active_run(&rig);
    assert_eq!(
        during_the_run(&rig, &store, &durable_id).await,
        DuringTheRun {
            status_read: Some((InputLifecycleState::Staged, Some(durable_run.clone()))),
            stored_row: Some((InputLifecycleState::Staged, Some(durable_run.clone()))),
            bound_for_a_0_9_19_host: vec![(durable_id.clone(), durable_run.clone())],
        },
        "a durable input's stored row is bound to its run while the turn runs"
    );
    rig.script.step(RunnerStep::Finish);
    rig.wait_for_phase(&durable_id, InputLifecycleState::Consumed)
        .await;
    let durable_end = stored_end(&store, &rig.session_id, &durable_id, &durable_run).await;

    assert_eq!(
        (ephemeral_end.clone(), ephemeral_end),
        (
            Some((
                InputLifecycleState::Consumed,
                Some(InputTerminalOutcome::Consumed),
                true
            )),
            durable_end
        ),
        "an ephemeral input's terminal row is the row a durable input ends with: consumed by \
         its run"
    );
}

#[tokio::test]
async fn the_stored_row_of_an_ephemeral_input_is_not_bound_while_its_turn_runs_in_memory() {
    the_stored_row_of_an_ephemeral_input_is_not_bound_while_its_turn_runs(Arc::new(
        crate::store::InMemoryRuntimeStore::new(),
    ))
    .await;
}

#[cfg(feature = "sqlite-store")]
#[tokio::test]
async fn the_stored_row_of_an_ephemeral_input_is_not_bound_while_its_turn_runs_on_sqlite() {
    let directory = tempfile::tempdir().unwrap();
    the_stored_row_of_an_ephemeral_input_is_not_bound_while_its_turn_runs(Arc::new(
        crate::store::SqliteRuntimeStore::new(directory.path().join("runtime.sqlite")).unwrap(),
    ))
    .await;
}

/// One dispatch an executor received: the kind its primitive carried and its
/// inputs.
type Dispatch = (Option<RuntimeExecutionKind>, Vec<InputId>);

/// The dispatches the scripted runner was asked to apply.
pub(super) fn dispatches(rig: &DurableSteerRig) -> Vec<Dispatch> {
    rig.script
        .primitive_metadata()
        .into_iter()
        .map(|(inputs, metadata)| {
            (
                metadata.and_then(|metadata| metadata.execution_kind),
                inputs,
            )
        })
        .collect()
}

/// The run whose provisional tail the store holds for the session.
pub(super) async fn standing_tail_run(
    store: &Arc<dyn crate::store::RuntimeStore>,
    session_id: &SessionId,
) -> Option<RunId> {
    store
        .load_whole_blob_provisional_tail(&MeerkatMachine::logical_runtime_id(session_id))
        .await
        .expect("the provisional tail reads")
        .map(|tail| tail.authority().run_id().clone())
}

/// The rows of the provisional tail the store holds for the session.
async fn standing_tail_rows(
    store: &Arc<dyn crate::store::RuntimeStore>,
    session_id: &SessionId,
) -> Vec<meerkat_core::types::Message> {
    let tail = store
        .load_whole_blob_provisional_tail(&MeerkatMachine::logical_runtime_id(session_id))
        .await
        .expect("the provisional tail reads")
        .expect("the run's tail stands");
    meerkat_core::Session::decode_whole_blob_document(tail.candidate_bytes())
        .expect("the tail's document decodes")
        .session()
        .messages()
        .to_vec()
}

/// The rows of the session's committed document.
async fn committed_rows(
    store: &Arc<dyn crate::store::RuntimeStore>,
    session_id: &SessionId,
) -> Vec<meerkat_core::types::Message> {
    store
        .load_committed_whole_blob_snapshot(&MeerkatMachine::logical_runtime_id(session_id))
        .await
        .expect("the committed document reads")
        .expect("the session has a committed document")
        .session()
        .messages()
        .to_vec()
}

/// What a new process holds of the killed run once its recoveries are done
/// and its loop has had a bound to start the queued work.
#[derive(Debug, PartialEq, Eq)]
struct AfterTheRestart {
    /// The run the registration keeps marked as resumable, if any.
    resumable_run: Option<RunId>,
    /// The inputs of the stored cursor the registration recorded as
    /// discarded: it records them only for a run it marks.
    recorded_discards: Vec<InputId>,
    /// Whether the driver still tracks the ephemeral input.
    ephemeral_in_the_driver: bool,
    /// Whether the store still holds the ephemeral input's row.
    ephemeral_row_in_the_store: bool,
    /// Whether the start's tail recovery closed the run's tail as an
    /// interrupted run's.
    closed_as_interrupted: bool,
    /// The run whose provisional tail still stands, if any.
    standing_tail: Option<RunId>,
    /// What the executor was asked to run.
    dispatched: Vec<Dispatch>,
}

/// The process dies while an ephemeral input's turn holds a round commit,
/// with a durable prompt queued behind it. The store was written by the
/// runtime's own admission and staging; only the tail is stood by the rig.
/// The next start marks no run resumable, closes the tail as an interrupted
/// run's, discards the ephemeral input and runs the queued prompt.
///
/// Every input the stored cursor names is discarded here, so the run has no
/// input to continue on. It is the registration that decides this: it marks
/// no run, so it records no discarded input, and the loop's resumed-run
/// admission, which is asked only about a marked run, never meets it.
async fn an_ephemeral_inputs_turn_killed_at_a_committed_round_is_closed_and_the_queue_runs(
    store: Arc<dyn crate::store::RuntimeStore>,
) {
    let crashed = DurableSteerRig::persistent(Arc::clone(&store)).await;
    let session_id = crashed.session_id.clone();

    let ephemeral = ephemeral_prompt("an ephemeral prompt");
    let ephemeral_id = ephemeral.id().clone();
    crashed.admit(ephemeral).await;
    crashed.wait_for_apply_calls(1).await;
    let crashed_run = active_run(&crashed);
    // The turn's round commit: the run's provisional tail, whose cursor
    // names the ephemeral input.
    super::next_request_recovery::observed_today::stand_continuable_run_tail(
        &store,
        &session_id,
        &crashed_run,
        std::slice::from_ref(&ephemeral_id),
    )
    .await;
    let kept_rows = standing_tail_rows(&store, &session_id).await;
    let behind = queued_prompt("queued behind the ephemeral turn");
    let behind_id = behind.id().clone();
    crashed.admit(behind).await;
    assert_eq!(
        crashed.phase(&behind_id).await,
        Some(InputLifecycleState::Queued),
        "the prompt waits behind the ephemeral input's turn"
    );
    assert_eq!(
        bound_as_a_0_9_19_host_counts(&store, &session_id).await,
        Vec::new(),
        "the store the process leaves holds no input bound to the run its cursor names"
    );
    // The first runtime is never driven again, as when its process dies with
    // the run open.
    std::mem::forget(crashed);

    // A new process. Its registration recovers the session's inputs; the
    // session's own tail recovery then runs, called here as the session
    // service calls it at a start; then the loop.
    let next = Arc::new(
        MeerkatMachine::persistent_without_blobs(Arc::clone(&store)).expect("persistent machine"),
    );
    let _bindings = next
        .prepare_bindings(session_id.clone())
        .await
        .expect("prepare generated runtime bindings");
    let resumable_run = next.resumable_run_id(&session_id).await;
    let recorded_discards: Vec<InputId> = next
        .recovery_discarded_cursor_inputs(&session_id)
        .await
        .into_iter()
        .collect();
    let tail_recovery = crate::recovery::recover_durable_tail(store.as_ref(), &session_id)
        .await
        .expect("the start's tail recovery answers");
    let closed_as_interrupted = matches!(
        tail_recovery,
        crate::recovery::DurableTailRecoveryOutcome::Committed {
            disposition:
                crate::meerkat_machine::dsl::DurableTailRecoveryDisposition::RepairAndCommitInterrupted,
            ..
        }
    );
    let rig =
        DurableSteerRig::with_adapter_for_session(Arc::clone(&next), session_id.clone()).await;
    // The loop has a bound to start the queued prompt's turn. What it holds
    // then is read whether or not the turn started.
    let mut observable = rig.script.applies_observable.subscribe();
    let _ = tokio::time::timeout(
        Duration::from_secs(5),
        observable.wait_for(|applies| *applies >= 1),
    )
    .await;
    let after = AfterTheRestart {
        resumable_run,
        recorded_discards,
        ephemeral_in_the_driver: rig.stored(&ephemeral_id).await.is_some(),
        ephemeral_row_in_the_store: stored_row(&store, &session_id, &ephemeral_id)
            .await
            .is_some(),
        closed_as_interrupted,
        standing_tail: standing_tail_run(&store, &session_id).await,
        dispatched: dispatches(&rig),
    };
    assert_eq!(
        after,
        AfterTheRestart {
            resumable_run: None,
            recorded_discards: Vec::new(),
            ephemeral_in_the_driver: false,
            ephemeral_row_in_the_store: false,
            closed_as_interrupted: true,
            standing_tail: None,
            dispatched: vec![(
                Some(RuntimeExecutionKind::ContentTurn),
                vec![behind_id.clone()]
            )],
        },
        "the killed run's only input was never stored as bound to it, so the next start marks \
         no run resumable and records no discarded input, closes the tail as an interrupted \
         run's, discards the ephemeral input and runs the prompt queued behind it (the tail \
         recovery answered \
         {tail_recovery:?})"
    );

    // Every row the run committed is kept, then one notice.
    let closed = committed_rows(&store, &session_id).await;
    assert_eq!(
        &closed[..kept_rows.len().min(closed.len())],
        kept_rows.as_slice(),
        "every row the killed run committed is kept"
    );
    assert_eq!(
        closed.len(),
        kept_rows.len() + 1,
        "the close appends one row: {closed:?}"
    );
    assert!(
        matches!(
            closed.last(),
            Some(meerkat_core::types::Message::SystemNotice(_))
        ),
        "the interrupted notice closes the run: {:?}",
        closed.last()
    );

    // The queued prompt's turn ends and the runtime goes on serving.
    rig.script.step(RunnerStep::Finish);
    rig.wait_for_phase(&behind_id, InputLifecycleState::Consumed)
        .await;
    assert_eq!(
        rig.adapter.resumable_run_id(&rig.session_id).await,
        None,
        "no run is marked resumable once the queued prompt has ended"
    );
}

#[tokio::test]
async fn an_ephemeral_inputs_turn_killed_at_a_committed_round_is_closed_and_the_queue_runs_in_memory()
 {
    an_ephemeral_inputs_turn_killed_at_a_committed_round_is_closed_and_the_queue_runs(Arc::new(
        crate::store::InMemoryRuntimeStore::new(),
    ))
    .await;
}

#[cfg(feature = "sqlite-store")]
#[tokio::test]
async fn an_ephemeral_inputs_turn_killed_at_a_committed_round_is_closed_and_the_queue_runs_on_sqlite()
 {
    let directory = tempfile::tempdir().unwrap();
    an_ephemeral_inputs_turn_killed_at_a_committed_round_is_closed_and_the_queue_runs(Arc::new(
        crate::store::SqliteRuntimeStore::new(directory.path().join("runtime.sqlite")).unwrap(),
    ))
    .await;
}

/// What is read of a peer's response progress, the ephemeral input the
/// product itself admits.
#[derive(Debug, PartialEq, Eq)]
struct ResponseProgressFacts {
    /// What the executor was asked to run while only the progress input
    /// was admitted: it wakes no idle session.
    dispatched_by_the_progress_alone: Vec<Vec<InputId>>,
    /// What the executor was asked to run once a prompt woke the session.
    dispatched_after_a_prompt: Vec<Vec<InputId>>,
    /// The progress input while the run that took it runs.
    progress: DuringTheRun,
}

/// A peer's response progress wakes no idle session; the next run takes it
/// in its steer batch, so the run's inputs, and with them the cursor of its
/// tail, name it. Its stored row is not bound to that run either.
#[tokio::test]
async fn a_peer_response_progress_input_joins_the_next_run_and_its_stored_row_is_not_bound() {
    let store: Arc<dyn crate::store::RuntimeStore> =
        Arc::new(crate::store::InMemoryRuntimeStore::new());
    let rig = DurableSteerRig::persistent(Arc::clone(&store)).await;

    let progress = ephemeral_response_progress();
    let progress_id = progress.id().clone();
    rig.admit(progress).await;
    let mut observable = rig.script.applies_observable.subscribe();
    let _ = tokio::time::timeout(
        Duration::from_millis(500),
        observable.wait_for(|applies| *applies >= 1),
    )
    .await;
    let dispatched_by_the_progress_alone = rig.script.primitives();

    let prompt = queued_prompt("a durable prompt");
    let prompt_id = prompt.id().clone();
    rig.admit(prompt).await;
    rig.wait_for_apply_calls(1).await;
    let run = active_run(&rig);
    let facts = ResponseProgressFacts {
        dispatched_by_the_progress_alone,
        dispatched_after_a_prompt: rig.script.primitives(),
        progress: during_the_run(&rig, &store, &progress_id).await,
    };
    assert_eq!(
        facts,
        ResponseProgressFacts {
            dispatched_by_the_progress_alone: Vec::new(),
            dispatched_after_a_prompt: vec![vec![progress_id.clone()]],
            progress: DuringTheRun {
                status_read: Some((InputLifecycleState::Staged, Some(run.clone()))),
                stored_row: Some((InputLifecycleState::Queued, None)),
                bound_for_a_0_9_19_host: Vec::new(),
            },
        },
        "a response progress input is bound to the run that takes it, and the store never \
         holds it bound (the prompt is {prompt_id})"
    );
}

/// A caller that submits a keyed ephemeral input again while its turn runs
/// is told the input's live state, the one a status read answers: the
/// store's row of the input is still its admission row.
#[tokio::test]
async fn a_duplicate_of_a_keyed_ephemeral_input_in_its_turn_is_answered_its_live_seed() {
    fn keyed_ephemeral_prompt() -> Input {
        let mut input = ephemeral_prompt("a keyed ephemeral prompt");
        if let Input::Prompt(prompt) = &mut input {
            prompt.header.idempotency_key =
                Some(crate::identifiers::IdempotencyKey::new("ephemeral-once"));
        }
        input
    }
    let store: Arc<dyn crate::store::RuntimeStore> =
        Arc::new(crate::store::InMemoryRuntimeStore::new());
    let rig = DurableSteerRig::persistent(Arc::clone(&store)).await;

    let first = keyed_ephemeral_prompt();
    let first_id = first.id().clone();
    rig.admit(first).await;
    rig.wait_for_apply_calls(1).await;
    let run = active_run(&rig);
    assert_eq!(
        stored_row(&store, &rig.session_id, &first_id)
            .await
            .map(|stored| (stored.seed.phase, stored.seed.last_run_id)),
        Some((InputLifecycleState::Queued, None)),
        "the store holds the keyed input's admission row while its turn runs"
    );

    let (outcome, _completion) = rig
        .adapter
        .accept_input_with_completion(&rig.session_id, keyed_ephemeral_prompt())
        .await
        .expect("the duplicate is answered");
    let answered = match &outcome {
        crate::accept::AcceptOutcome::Deduplicated {
            existing_id,
            existing_seed,
            ..
        } => Some((
            existing_id.clone(),
            existing_seed.phase,
            existing_seed.last_run_id.clone(),
        )),
        _ => None,
    };
    assert_eq!(
        answered,
        Some((first_id, InputLifecycleState::Staged, Some(run))),
        "the duplicate is told the input it repeats, in its live phase and run: {outcome:?}"
    );
}
