//! A recycle asked for while a run is marked resumable and has not begun.
//!
//! A durable session that is loaded again from its store marks the run its
//! last round commit left open as resumable; the run begins again once an
//! executor serves the session. A recycle rebuilds the driver from its ledger
//! and names no resumable run, so a recycle taken in between returns the
//! run's bound inputs to the queue while the mark still stands: the marked
//! run can no longer begin and no other run may start beside it.
//!
//! The machine therefore refuses a recycle while a run is marked resumable.
//! The rows here load a session with no executor, so the restart they stand
//! on is reconstructed in one test process.

use super::*;

/// What a durable run's round commit leaves in the store: a committed base
/// and the run's provisional tail, whose cursor binds `bound`.
async fn stand_resumable_run_tail(
    store: &Arc<dyn crate::store::RuntimeStore>,
    session_id: &SessionId,
    run_id: &RunId,
    bound: &[InputId],
) {
    let runtime_id = MeerkatMachine::logical_runtime_id(session_id);
    let mut session = meerkat_core::Session::with_id(session_id.clone());
    session.push(meerkat_core::types::Message::User(
        meerkat_core::types::UserMessage::text("batch prompt keeps the runtime busy".to_string()),
    ));
    store
        .commit_session_snapshot(
            &runtime_id,
            crate::store::SerializedSessionSnapshot {
                session_snapshot: serde_json::to_vec(&session).unwrap().into(),
            },
        )
        .await
        .expect("the session's committed base");
    let base = store
        .load_whole_blob_store_authority(&runtime_id)
        .await
        .expect("read the committed base")
        .expect("a committed base");
    session
        .set_run_cursor(&meerkat_core::SessionRunCursor::new(
            run_id.clone(),
            bound.to_vec(),
            0,
            meerkat_core::RunResumePoint::AwaitingModel,
        ))
        .expect("the run cursor is recorded");
    let candidate = crate::store::PreparedWholeBlobProvisionalTail::prepare_from_session(
        base,
        run_id.clone(),
        1,
        &session,
    )
    .expect("the round's candidate");
    store
        .write_prepared_whole_blob_provisional_tail(&runtime_id, candidate)
        .await
        .expect("the round commit's tail");
}

/// How often the runtime delivered `input_id`: turn starts plus boundary
/// applies.
fn deliveries(rig: &DurableSteerRig, input_id: &InputId) -> usize {
    contributions(&rig.script.primitives(), input_id)
        + rig
            .script
            .applied_durable()
            .iter()
            .filter(|applied| *applied == input_id)
            .count()
}

/// A persistent run is busy with its batch input and a steer waits beside
/// it; the store holds what the run's round commit leaves, so the run is
/// resumable. The first runtime is abandoned, as when its process dies, and
/// a fresh one loads the session with NO executor: the run is marked
/// resumable and has not begun.
///
/// A recycle asked for now is refused, with a text that names the cause, and
/// changes nothing: once an executor attaches the SAME run resumes with its
/// own input, and the steer is delivered exactly once.
#[tokio::test]
async fn recycle_while_a_run_is_marked_resumable_is_refused_and_the_run_resumes() {
    let store: Arc<dyn crate::store::RuntimeStore> =
        Arc::new(crate::store::InMemoryRuntimeStore::new());
    let crashed = DurableSteerRig::persistent(Arc::clone(&store)).await;
    let session_id = crashed.session_id.clone();
    let batch = crashed.start_busy_turn().await;
    let crashed_run = crashed
        .script
        .active_run
        .lock()
        .unwrap()
        .clone()
        .expect("active run");
    stand_resumable_run_tail(
        &store,
        &session_id,
        &crashed_run,
        std::slice::from_ref(&batch),
    )
    .await;
    let steer = peer_steer("waited beside the run that a recycle met marked");
    let steer_id = steer.id().clone();
    crashed.admit(steer).await;
    crashed.wait_for_waiting_delivery().await;
    tokio::time::sleep(Duration::from_millis(50)).await;
    // The first runtime is never driven again, as when its process dies with
    // the run open.
    std::mem::forget(crashed);

    let adapter = Arc::new(
        MeerkatMachine::persistent_without_blobs(Arc::clone(&store)).expect("persistent machine"),
    );
    adapter
        .register_session(session_id.clone())
        .await
        .expect("load the session with no executor");

    let runtime_id = MeerkatMachine::logical_runtime_id(&session_id);
    let refusal = crate::traits::RuntimeControlPlane::recycle(adapter.as_ref(), &runtime_id)
        .await
        .expect_err("a recycle is refused while a run is marked resumable and has not begun");
    let crate::traits::RuntimeControlPlaneError::Internal(text) = &refusal else {
        panic!("a refused recycle answers the internal form, with its text: {refusal:?}");
    };
    assert!(
        text.contains("marked resumable") && text.contains(&crashed_run.to_string()),
        "the refusal names its cause and the run: {text}"
    );

    // The refusal changed nothing: an executor attaches and the SAME run
    // resumes with its own bound input.
    let rig = DurableSteerRig::with_adapter_for_session(adapter, session_id).await;
    rig.wait_for_apply_calls(1).await;
    assert_eq!(
        rig.script.applied_runs.lock().unwrap().clone(),
        vec![crashed_run.clone()],
        "the marked run resumes under its own id"
    );
    assert_eq!(
        rig.script.primitives(),
        vec![vec![batch.clone()]],
        "the resumed run carries its own bound input"
    );

    // One boundary of the resumed run, then every run the runtime starts is
    // finished until the steer is consumed. The scripted runner commits no
    // session document, so the hand-stood tail leaves the store before the
    // run's terminal.
    tokio::time::sleep(Duration::from_millis(300)).await;
    rig.script
        .step_and_wait(RunnerStep::BoundaryThenToolCalls)
        .await;
    let tail = store
        .load_whole_blob_provisional_tail(&runtime_id)
        .await
        .expect("read the provisional tail")
        .expect("the run's tail stands")
        .authority()
        .clone();
    assert!(
        store
            .discard_whole_blob_provisional_tail(&runtime_id, &tail)
            .await
            .expect("discard the tail")
    );
    let mut finished = 0;
    tokio::time::timeout(Duration::from_secs(20), async {
        loop {
            if rig.phase(&steer_id).await == Some(InputLifecycleState::Consumed)
                && rig.phase(&batch).await == Some(InputLifecycleState::Consumed)
            {
                return;
            }
            if *rig.script.applies_observable.borrow() > finished {
                rig.script.step(RunnerStep::Finish);
                finished += 1;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("the runtime consumes the run's input and the steer");
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert_eq!(
        deliveries(&rig, &steer_id),
        1,
        "the steer is delivered exactly once"
    );
    assert_eq!(
        deliveries(&rig, &batch),
        1,
        "the run's own input is delivered exactly once"
    );
}

/// CONTROL, phase Idle: a session with no executor and NO marked run. A
/// queued input waits; the recycle is taken and carries it over, and the
/// next run delivers it once.
#[tokio::test]
async fn recycle_with_no_marked_run_and_no_executor_is_taken() {
    let adapter = Arc::new(MeerkatMachine::ephemeral());
    let session_id = SessionId::new();
    adapter
        .register_session(session_id.clone())
        .await
        .expect("register the session with no executor");
    let steer = peer_steer("queued across a recycle with no marked run");
    let steer_id = steer.id().clone();
    let (outcome, _completion) = adapter
        .accept_input_with_completion(&session_id, steer)
        .await
        .expect("steer accepted");
    assert!(outcome.is_accepted());

    let runtime_id = MeerkatMachine::logical_runtime_id(&session_id);
    let report = crate::traits::RuntimeControlPlane::recycle(adapter.as_ref(), &runtime_id)
        .await
        .expect("a recycle with no run marked resumable is taken");
    assert_eq!(report.inputs_transferred, 1);

    let rig = DurableSteerRig::with_adapter_for_session(adapter, session_id).await;
    rig.wait_for_apply_calls(1).await;
    assert_eq!(
        rig.script.primitives(),
        vec![vec![steer_id.clone()]],
        "the next run starts with the recycled input"
    );
    rig.script.step(RunnerStep::Finish);
    rig.wait_for_phase(&steer_id, InputLifecycleState::Consumed)
        .await;
    assert_eq!(deliveries(&rig, &steer_id), 1);
}

/// CONTROL, phase Attached: an executor is attached, no run is current and
/// none is marked resumable. The recycle is taken, and an input admitted
/// after it still starts a run.
#[tokio::test]
async fn recycle_with_no_marked_run_and_an_attached_executor_is_taken() {
    let rig = DurableSteerRig::ephemeral().await;
    let runtime_id = MeerkatMachine::logical_runtime_id(&rig.session_id);
    let report = crate::traits::RuntimeControlPlane::recycle(rig.adapter.as_ref(), &runtime_id)
        .await
        .expect("a recycle with an attached executor and no marked run is taken");
    assert_eq!(report.inputs_transferred, 0);

    let batch = rig.start_busy_turn().await;
    assert_eq!(
        rig.script.primitives(),
        vec![vec![batch.clone()]],
        "an input admitted after the recycle starts a run"
    );
    rig.script.step(RunnerStep::Finish);
    rig.wait_for_phase(&batch, InputLifecycleState::Consumed)
        .await;
}
