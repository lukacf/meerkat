//! A run continued after a restart on the input it kept, suspended for a
//! store fence gap before a round commit of its own, resumes in the same
//! process, end to end.
//!
//! A first process starts one run with a peer's waiting response progress
//! (an input a restart discards) and a durable peer steer. The run commits a
//! tool round and waits on the model when the process ends as a crash ends
//! it. A restart over the same store registers the session: it keeps the run
//! for the steer, discards the progress and records that discard on its live
//! runtime, and the run continues on the steer. Its first model call stops
//! the writer, with acquires failing for 18 s, so the continued run is
//! suspended before it has committed a round of its own: the store's tail
//! still holds the cursor that names the progress. Once the fence is back
//! the same process resumes the run on the actor it ran on, and seeds that
//! actor again from the store's tail. That read is given the runtime owner,
//! whose record says the progress was discarded, so the run goes on: the
//! committed round is kept, no tool runs again, the model is asked once more
//! and the steer is answered once.

use super::unsettled_restart::{Durable, Process};
use super::*;

/// A peer's input, as the comms bridge admits it.
fn peer_input(
    durability: meerkat_runtime::input::InputDurability,
    convention: meerkat_runtime::input::PeerConvention,
    handling_mode: Option<meerkat_core::types::HandlingMode>,
    content: &str,
) -> Input {
    let header = meerkat_runtime::input::InputHeader {
        source: meerkat_runtime::input::InputOrigin::Peer {
            peer_id: "11111111-1111-4111-8111-111111111111".into(),
            display_identity: Some("analyst-rt".into()),
            runtime_id: None,
        },
        durability,
        ..PromptInput::new("unused", None).header
    };
    Input::Peer(meerkat_runtime::input::PeerInput {
        directed_interaction_id: None,
        objective_id: None,
        system_prompts: Vec::new(),
        injected_context: Vec::new(),
        sender_taint: None,
        header,
        convention: Some(convention),
        content: content.into(),
        payload: None,
        handling_mode,
        in_reply_to: None,
    })
}

/// What the first process did before it ended.
#[derive(Debug)]
struct FirstProcess {
    session_id: meerkat_core::SessionId,
    progress: meerkat_core::InputId,
    steer: meerkat_core::InputId,
    /// The run whose round commit stands as the provisional tail.
    run: Option<meerkat_core::RunId>,
    model_requests: usize,
    dispatched: usize,
}

/// The first process, on a runtime of its own: it admits the progress, which
/// wakes nothing, and the steer, which starts one run with both, and reports
/// once that run waits on its second model call, its tool round committed.
/// It then lives on until its runtime is shut down.
async fn first_process(durable: Arc<Durable>, report: tokio::sync::oneshot::Sender<FirstProcess>) {
    let process = Process::open(
        &durable,
        AcquireMode::Exclusive,
        vec![ModelStep::Tools, ModelStep::Hold],
    )
    .await;
    let session_id = process.materialize(meerkat_core::Session::new()).await;
    let progress = peer_input(
        meerkat_runtime::input::InputDurability::Ephemeral,
        meerkat_runtime::input::PeerConvention::ResponseProgress {
            request_id: "22222222-2222-4222-8222-222222222222".into(),
            phase: meerkat_runtime::input::ResponseProgressPhase::InProgress,
        },
        None,
        "the peer is working on it",
    );
    let progress_id = progress.id().clone();
    let steer = peer_input(
        meerkat_runtime::input::InputDurability::Durable,
        meerkat_runtime::input::PeerConvention::Message,
        Some(meerkat_core::types::HandlingMode::Steer),
        "a word from the peer",
    );
    let steer_id = steer.id().clone();
    for input in [progress, steer] {
        let (accepted, _waiter) = process
            .machine
            .accept_input_with_completion(&session_id, input)
            .await
            .expect("the runtime admits the input");
        assert!(
            accepted.is_accepted(),
            "the input is admitted: {accepted:?}"
        );
    }
    let entered_by = tokio::time::Instant::now() + ANSWER_DEADLINE;
    while process.client.requests.load(Ordering::SeqCst) < 2
        && tokio::time::Instant::now() < entered_by
    {
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let run = process
        .runtime_store
        .load_whole_blob_provisional_tail(&LogicalRuntimeId::for_session(&session_id))
        .await
        .expect("the first process reads the run's tail")
        .map(|tail| tail.authority().run_id().clone());
    let _ = report.send(FirstProcess {
        session_id,
        progress: progress_id,
        steer: steer_id,
        run,
        model_requests: process.client.requests.load(Ordering::SeqCst),
        dispatched: process.tools.dispatched.load(Ordering::SeqCst),
    });
    std::future::pending::<()>().await;
}

/// The inputs the cursor of an open run's tail names, when the same-process
/// read answers the tail as one to continue.
fn cursor_inputs(
    continuation: Option<meerkat_runtime::recovery::OpenRunContinuation>,
) -> Option<Vec<meerkat_core::InputId>> {
    continuation.and_then(|continuation| {
        continuation
            .candidate
            .try_run_cursor()
            .expect("the tail's cursor reads")
            .map(|cursor| cursor.bound_input_ids)
    })
}

/// What is read of the continued run in the gap and after it.
#[derive(Debug, PartialEq, Eq)]
struct ThroughTheGap {
    /// What the first process did: its model requests and tool calls.
    before_the_crash: (usize, usize),
    /// Whether the restarted writer was stopped by the continued run's first
    /// model call.
    writer_stopped_by_the_first_model_call: bool,
    /// Ten seconds into the gap: the run the runtime keeps marked, the
    /// stored phases, and the restarted process's model requests.
    marked_in_the_gap: Option<meerkat_core::RunId>,
    pending_in_the_gap: bool,
    model_requests_in_the_gap: usize,
    /// Ten seconds into the gap: the inputs the same-process read of the
    /// open run answers from the store alone, and under the runtime owner.
    open_run_from_the_store_alone: Option<Vec<meerkat_core::InputId>>,
    open_run_under_the_owner: Option<Vec<meerkat_core::InputId>>,
    /// The steer's stored phase once the fence is back and the run ended.
    steer_after_the_gap: Option<InputLifecycleState>,
    /// Whether the store still holds the progress input's row.
    progress_row_in_the_store: bool,
    /// The restarted process's model requests and tool calls, in all.
    after_the_restart: (usize, usize),
    /// Whether the writer's window is open again.
    writer_resumed: bool,
    /// The session's committed rows.
    rows: Vec<String>,
}

#[tokio::test]
async fn a_run_continued_on_its_durable_steer_suspended_for_a_fence_gap_resumes_on_the_steer() {
    let control = Arc::new(FenceControl {
        stop: Stop::TimedOutRenew(Reacquire::FailsFor(FENCE_GAP)),
        ..FenceControl::default()
    });
    let durable = Arc::new(Durable {
        host: Arc::new(FenceHost::new(Arc::clone(&control))),
        control,
        store: Arc::new(MemoryStore::new()),
        blobs: Arc::new(MemoryBlobStore::new()),
        temp: TempDir::new().expect("temp"),
    });
    let first_runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .expect("the first process's runtime");
    let (report, reported) = tokio::sync::oneshot::channel();
    drop(first_runtime.spawn(first_process(Arc::clone(&durable), report)));
    let first = tokio::time::timeout(TURN_DEADLINE, reported)
        .await
        .expect("the first process reports")
        .expect("the first process sends its report");
    // The crash: every task of the first process ends where it is.
    first_runtime.shutdown_background();
    eprintln!("first process: {first:#?}");
    let run = first
        .run
        .clone()
        .expect("the run's round commit stands as the provisional tail");

    // The restart: the continued run's first model call stops the writer.
    let second = Process::open(
        &durable,
        AcquireMode::Takeover,
        vec![ModelStep::StopThenOverloaded],
    )
    .await;
    let _ = durable.control.realm.set(Arc::downgrade(&second.realm));
    let session = second
        .service
        .load_authoritative_session(&first.session_id)
        .await
        .expect("read the committed session")
        .expect("the session is committed");
    second.materialize(session).await;
    let stopped_by = tokio::time::Instant::now() + ANSWER_DEADLINE;
    while (second.client.requests.load(Ordering::SeqCst) < 1 || second.realm.lease_is_live())
        && tokio::time::Instant::now() < stopped_by
    {
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let writer_stopped_by_the_first_model_call =
        second.client.requests.load(Ordering::SeqCst) == 1 && !second.realm.lease_is_live();
    tokio::time::sleep(DISPATCH_WAIT_BOUND * 2).await;
    let marked_in_the_gap = second.machine.resumable_run_id(&first.session_id).await;
    let pending_in_the_gap =
        all_pending(&input_phases_in(second.runtime_store.as_ref(), &first.session_id).await);
    let model_requests_in_the_gap = second.client.requests.load(Ordering::SeqCst);
    let open_run_from_the_store_alone = cursor_inputs(
        meerkat_runtime::recovery::observe_open_run_continuation(
            second.runtime_store.as_ref(),
            &first.session_id,
        )
        .await
        .expect("the same-process read answers from the store alone"),
    );
    let open_run_under_the_owner = cursor_inputs(
        meerkat_runtime::recovery::observe_open_run_continuation_under_owner(
            second.runtime_store.as_ref(),
            &first.session_id,
            &second.machine,
        )
        .await
        .expect("the same-process read answers under the owner"),
    );

    // The fence comes back and the run ends.
    let runtime_id = LogicalRuntimeId::for_session(&first.session_id);
    let ended_by = tokio::time::Instant::now() + TURN_DEADLINE;
    let steer_after_the_gap = loop {
        let phase = second
            .runtime_store
            .load_input_state(&runtime_id, &first.steer)
            .await
            .ok()
            .flatten()
            .map(|row| row.seed.phase);
        if phase == Some(InputLifecycleState::Consumed) || tokio::time::Instant::now() >= ended_by {
            break phase;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    };
    let read = ThroughTheGap {
        before_the_crash: (first.model_requests, first.dispatched),
        writer_stopped_by_the_first_model_call,
        marked_in_the_gap,
        pending_in_the_gap,
        model_requests_in_the_gap,
        open_run_from_the_store_alone,
        open_run_under_the_owner,
        steer_after_the_gap,
        progress_row_in_the_store: second
            .runtime_store
            .load_input_state(&runtime_id, &first.progress)
            .await
            .expect("read the progress input's row")
            .is_some(),
        after_the_restart: (
            second.client.requests.load(Ordering::SeqCst),
            second.tools.dispatched.load(Ordering::SeqCst),
        ),
        writer_resumed: second.realm.lease_is_live(),
        rows: committed_rows_of(&second.service, &first.session_id).await,
    };
    assert_eq!(
        read,
        ThroughTheGap {
            before_the_crash: (2, 1),
            writer_stopped_by_the_first_model_call: true,
            marked_in_the_gap: Some(run),
            pending_in_the_gap: true,
            model_requests_in_the_gap: 1,
            open_run_from_the_store_alone: None,
            open_run_under_the_owner: Some(vec![first.steer.clone()]),
            steer_after_the_gap: Some(InputLifecycleState::Consumed),
            progress_row_in_the_store: false,
            after_the_restart: (2, 0),
            writer_resumed: true,
            rows: vec![
                "notice Comms".to_string(),
                "notice Comms".to_string(),
                "assistant tool use".to_string(),
                "tool results".to_string(),
                "assistant probed".to_string(),
            ],
        },
        "the continued run is suspended in the gap before a round commit of its own, the \
         store's tail still naming the discarded progress; once the fence is back the same \
         process resumes it on the steer: the committed round is kept, no tool runs again, the \
         model is asked once more and the steer is consumed once"
    );
}
