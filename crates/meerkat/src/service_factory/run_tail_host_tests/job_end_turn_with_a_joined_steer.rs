//! A job-end turn with a peer's steer in it, across a power cut, on real
//! recovered sessions and both durable persistence profiles.
//!
//! A background job the agent started ends while the agent is idle, and the
//! runtime gives the agent a turn of its own for it: a continuation that is
//! ephemeral, so no restart keeps it. That turn makes a tool call; while it
//! holds there a peer's message is admitted as a steer and joins the run at
//! its next model boundary, and the model call after it answers with a tool
//! call, so that round's commit lists the steer. The run then waits on the
//! model and the power goes out.
//!
//! The store then holds a run whose tail names two inputs: the job-end
//! continuation, which recovery discards, and the peer's durable steer,
//! which it keeps. The run goes on without the discarded input, whose
//! content already stands in a committed round: the next host continues it
//! on the steer, from its last committed round, with every committed row
//! kept.
//!
//! What the row is for is the durable input. Its content reached the
//! transcript in a committed round, once; the restart must neither lose it
//! nor deliver it a second time.
//!
//! The turn that answers the steer is the continued run: the next host
//! asks the model for the request the cut interrupted, runs no committed
//! call again, and the steer's row ends consumed with that run's end.

use super::*;
use meerkat_runtime::input::{
    ContinuationInput, InputDurability, InputHeader, InputOrigin, InputVisibility, PeerConvention,
    PeerInput,
};

/// The continuation a job's end gives its starting agent, as its producer
/// builds it.
fn job_end_turn() -> Input {
    Input::Continuation(ContinuationInput::starter_job_ended(
        meerkat_core::types::SystemNoticeMessage::persisted_background_job(
            "shell",
            "job-1",
            meerkat_core::event::BackgroundJobTerminalStatus::Completed,
            "exit code 0".to_string(),
        ),
        Vec::new(),
    ))
}

/// A peer's message admitted as a steer: it joins a running run at the
/// run's next model boundary.
fn peer_steer(body: &str) -> Input {
    Input::Peer(PeerInput {
        directed_interaction_id: None,
        objective_id: None,
        system_prompts: Vec::new(),
        injected_context: Vec::new(),
        sender_taint: None,
        header: InputHeader {
            ingress_context: None,
            retained_resume: None,
            authority_association: None,
            id: meerkat_core::lifecycle::InputId::new(),
            timestamp: chrono::Utc::now(),
            source: InputOrigin::Peer {
                peer_id: "11111111-1111-4111-8111-111111111111".into(),
                display_identity: Some("analyst-rt".into()),
                runtime_id: None,
            },
            durability: InputDurability::Durable,
            visibility: InputVisibility::default(),
            idempotency_key: None,
            supersession_key: None,
            correlation_id: None,
            requester: None,
        },
        convention: Some(PeerConvention::Message),
        content: body.into(),
        payload: None,
        handling_mode: Some(meerkat_core::types::HandlingMode::Steer),
        in_reply_to: None,
    })
}

/// The stored row of `input`, if the store holds one.
async fn stored_row(
    start: &Start,
    id: &SessionId,
    input: &meerkat_core::InputId,
) -> Option<meerkat_runtime::input_state::StoredInputState> {
    start
        .runtime_store
        .load_input_state(&LogicalRuntimeId::for_session(id), input)
        .await
        .expect("read an input's row")
}

/// The steer's stored row once it holds a terminal. A row that holds none
/// within the deadline is returned as it stands.
async fn settled_steer(
    start: &Start,
    id: &SessionId,
    input: &meerkat_core::InputId,
) -> meerkat_runtime::input_state::StoredInputState {
    let deadline = tokio::time::Instant::now() + DEADLINE;
    loop {
        let row = stored_row(start, id, input)
            .await
            .expect("the steer's row is durable");
        if row.seed.terminal_outcome.is_some() || tokio::time::Instant::now() >= deadline {
            return row;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// How many committed rows carry a peer's notice.
fn peer_notices(rows: &[String]) -> usize {
    rows.iter().filter(|row| *row == "notice Comms").count()
}

async fn a_durable_steer_in_a_job_end_turn_is_delivered_once_across_a_power_cut(
    head_canonical: bool,
) {
    let root = TempDir::new().expect("temp");
    let stores = DiskStores::new(head_canonical, &root);
    let client = Arc::new(ScriptedModel::new());
    let first = stores.open(&root, &client);
    let id = materialize_session(&first, meerkat_core::Session::new()).await;

    client.push(Step::Tool);
    client.push(Step::Tool);
    client.push(Step::Held);
    client.hold_next_tool_call();
    let job_end = job_end_turn();
    let ended = job_end.id().clone();
    let (accepted, _waiter) = first
        .machine
        .accept_input_with_completion(&id, job_end)
        .await
        .expect("the runtime admits the job-end continuation");
    assert!(
        accepted.is_accepted(),
        "the job-end continuation is admitted: {accepted:?}"
    );
    tokio::time::timeout(DEADLINE, client.tool_entered.acquire())
        .await
        .expect("the job-end turn runs its tool")
        .expect("tool gate")
        .forget();
    let run = tail_run(&first, &id)
        .await
        .expect("the turn's round commit stands as the provisional tail");

    // The peer's steer waits at the run's next model boundary before the
    // tool is released: released earlier, the run can pass the boundary
    // first.
    let boundary = client
        .boundary
        .lock()
        .expect("boundary")
        .clone()
        .expect("the live agent's turn boundary");
    let steer = peer_steer("a word from the peer");
    let joined = steer.id().clone();
    let (accepted, _steer_waiter) = first
        .machine
        .accept_input_with_completion(&id, steer)
        .await
        .expect("the runtime admits the peer's steer");
    assert!(
        accepted.is_accepted(),
        "the peer's steer is admitted: {accepted:?}"
    );
    let deadline = tokio::time::Instant::now() + DEADLINE;
    while !boundary.has_waiting_delivery_for_test() {
        assert!(
            tokio::time::Instant::now() < deadline,
            "the steer's delivery never waited at the run's next model boundary"
        );
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    client.tool_release.add_permits(1);
    tokio::time::timeout(DEADLINE, client.entered.acquire())
        .await
        .expect("the run holds at its third model call, after the steer's round")
        .expect("model gate")
        .forget();
    let deadline = tokio::time::Instant::now() + DEADLINE;
    loop {
        let row = stored_row(&first, &id, &joined)
            .await
            .expect("the steer's row is durable");
        if row.seed.last_run_id.as_ref() == Some(&run) {
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "the steer never joined the job-end turn's run: {:?}",
            row.seed
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }

    // The power goes out while the run waits on the model.
    let after_the_cut = TempDir::new().expect("temp");
    let restarted = stores.power_cut_copy(&after_the_cut);
    let resumed_client = Arc::new(ScriptedModel::new());
    // The continued run takes this answer: the request the cut interrupted
    // is asked again by the next host.
    resumed_client.push(Step::Text("answer to the steer"));
    let second = restarted.open(&after_the_cut, &resumed_client);
    let steer_left = stored_row(&second, &id, &joined)
        .await
        .expect("the steer's row survives the cut");
    assert_eq!(
        (
            steer_left.seed.last_run_id.as_ref(),
            steer_left.seed.terminal_outcome.as_ref(),
            tail_run(&second, &id).await.as_ref(),
        ),
        (Some(&run), None, Some(&run)),
        "the power cut leaves the steer bound to the run, with no end, and the run's tail"
    );

    let opened =
        try_materialize_session(&second, restarted.stored_session(&second, &id).await).await;
    let steer_settled = settled_steer(&second, &id, &joined).await;
    let job_end_row = stored_row(&second, &id, &ended).await;
    let rows = committed_rows(&second, &id).await;
    let after = AfterTheRestart {
        opened: opened.is_ok(),
        resumable_run: second.machine.resumable_run_id(&id).await,
        standing_tail: tail_run(&second, &id).await,
        job_end_row_in_the_store: job_end_row.is_some(),
        steer_phase: steer_settled.seed.phase,
        steer_terminal: steer_settled.seed.terminal_outcome.clone(),
        model_requests: resumed_client.requests.load(Ordering::SeqCst),
        tool_runs: resumed_client.tool_runs.load(Ordering::SeqCst),
        peer_notices: peer_notices(&rows),
    };
    println!("OBS after the restart: {after:?}; committed rows: {rows:?}");
    assert_eq!(
        (
            after.opened,
            after.resumable_run.clone(),
            after.standing_tail.clone(),
            after.job_end_row_in_the_store,
            after.model_requests,
            after.tool_runs,
            after.peer_notices,
        ),
        (true, None, None, false, 1, 0, 1),
        "the next host opens the session, discards the job-end continuation and continues the \
         run on the steer: the model is asked for the interrupted request, no committed call \
         runs again, the run ends with no tail left and no run marked, and the transcript holds \
         the steer's notice once: {after:?}; rows {rows:?}"
    );
    assert_eq!(
        (&after.steer_phase, &after.steer_terminal),
        (
            &InputLifecycleState::Consumed,
            &Some(meerkat_runtime::InputTerminalOutcome::Consumed)
        ),
        "the steer is consumed with the end of the continued run: its content reached the \
         transcript in a committed round, so it is neither left bound to a run that is over nor \
         delivered again: {after:?}"
    );
    assert_eq!(
        rows,
        [
            "notice BackgroundJob".to_string(),
            "assistant tool use".to_string(),
            "tool results".to_string(),
            "notice Comms".to_string(),
            "assistant tool use".to_string(),
            "tool results".to_string(),
            "assistant answer to the steer".to_string(),
        ],
        "every committed row of the cut turn is kept, once: the job's record, the first tool \
         round, the steer's notice, the steer's tool round, then the continued run's answer"
    );

    // A later prompt runs once, and the steer's notice is still there once.
    resumed_client.push(Step::Text("answer to the later prompt"));
    let later = turn(&second, &id, "a later prompt").await;
    let rows = committed_rows(&second, &id).await;
    println!("OBS the later prompt: {later:?}; committed rows: {rows:?}");
    assert!(later.is_some(), "the later prompt's turn completes");
    assert_eq!(
        (
            peer_notices(&rows),
            resumed_client.requests.load(Ordering::SeqCst),
            second.machine.resumable_run_id(&id).await,
        ),
        (1, 2, None),
        "after the later turn the transcript holds the steer's notice once, the model was asked \
         for the continued run and for the later prompt, and no run is marked: {rows:?}"
    );
}

/// What the next host holds once it has opened the session.
#[derive(Debug)]
struct AfterTheRestart {
    opened: bool,
    resumable_run: Option<RunId>,
    standing_tail: Option<RunId>,
    job_end_row_in_the_store: bool,
    steer_phase: InputLifecycleState,
    steer_terminal: Option<meerkat_runtime::InputTerminalOutcome>,
    model_requests: usize,
    tool_runs: usize,
    peer_notices: usize,
}

#[tokio::test]
async fn a_durable_steer_in_a_job_end_turn_is_delivered_once_across_a_power_cut_head_canonical() {
    a_durable_steer_in_a_job_end_turn_is_delivered_once_across_a_power_cut(true).await;
}

#[tokio::test]
async fn a_durable_steer_in_a_job_end_turn_is_delivered_once_across_a_power_cut_whole_blob() {
    a_durable_steer_in_a_job_end_turn_is_delivered_once_across_a_power_cut(false).await;
}
