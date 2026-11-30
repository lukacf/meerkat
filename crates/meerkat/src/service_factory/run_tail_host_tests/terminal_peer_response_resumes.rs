//! A run that a peer's terminal response started, across a restart, on real
//! recovered sessions and both durable persistence profiles.
//!
//! A peer answers a request the session's agent made. The answer is admitted
//! as a terminal peer response of the kind that starts a run of its own: the
//! runtime appends its notice and runs a content turn. That run makes one
//! tool call, commits the round and waits on the model when the power goes
//! out. The next host opens the session the way `rkat resume` does, and its
//! registration resumes the run from the tail the round commit left.
//!
//! The resumed run is the response's own run, continued: it asks the model
//! once more, keeps its notice and its tool round once, completes once, and
//! the response is consumed.

use super::*;
use meerkat_runtime::SessionServiceRuntimeExt as _;
use meerkat_runtime::input::{
    InputDurability, InputHeader, InputOrigin, InputVisibility, PeerConvention, PeerInput,
};

/// The header of an input a peer sent.
fn peer_header() -> InputHeader {
    InputHeader {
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
    }
}

/// A terminal peer response of the kind that starts a run of its own: a
/// completed answer to a request, carrying the answer as its payload.
fn terminal_peer_response() -> Input {
    Input::Peer(PeerInput {
        directed_interaction_id: None,
        objective_id: None,
        system_prompts: Vec::new(),
        injected_context: Vec::new(),
        sender_taint: None,
        header: peer_header(),
        convention: Some(PeerConvention::ResponseTerminal {
            request_id: "22222222-2222-4222-8222-222222222222".into(),
            status: meerkat_runtime::ResponseTerminalStatus::Completed,
        }),
        content: String::new().into(),
        payload: Some(serde_json::json!({
            "request_intent": "checksum_token",
            "request_subject": "alpha beta gamma",
            "token": "birch seventeen"
        })),
        handling_mode: None,
        in_reply_to: None,
    })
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
        header: peer_header(),
        convention: Some(PeerConvention::Message),
        content: body.into(),
        payload: None,
        handling_mode: Some(meerkat_core::types::HandlingMode::Steer),
        in_reply_to: None,
    })
}

/// The stored row of `input`.
async fn stored_row(
    start: &Start,
    id: &SessionId,
    input: &meerkat_core::InputId,
) -> meerkat_runtime::input_state::StoredInputState {
    start
        .runtime_store
        .load_input_state(&LogicalRuntimeId::for_session(id), input)
        .await
        .expect("read the response's row")
        .expect("the response's row is durable")
}

/// [`stored_row`] once the row holds a terminal. A row that holds none
/// within the deadline is returned as it stands.
async fn settled_row(
    start: &Start,
    id: &SessionId,
    input: &meerkat_core::InputId,
) -> meerkat_runtime::input_state::StoredInputState {
    let deadline = tokio::time::Instant::now() + DEADLINE;
    loop {
        let row = stored_row(start, id, input).await;
        if row.seed.terminal_outcome.is_some() || tokio::time::Instant::now() >= deadline {
            return row;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// The final receipt of `input` as the host reads it, serialized and waited
/// for within a short bound; `null` when it has none by then.
async fn final_receipt(
    start: &Start,
    id: &SessionId,
    input: &meerkat_core::InputId,
) -> serde_json::Value {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    loop {
        match start.machine.input_terminal_completion(id, input).await {
            Ok(Some(receipt)) => {
                return serde_json::to_value(&receipt).expect("the receipt serializes");
            }
            Ok(None) if tokio::time::Instant::now() >= deadline => {
                return serde_json::Value::Null;
            }
            Ok(None) => tokio::time::sleep(Duration::from_millis(20)).await,
            Err(error) => return serde_json::Value::String(format!("unreadable: {error}")),
        }
    }
}

/// A peer's terminal response starts a run of its own; the run commits a
/// tool round and waits on the model when the power goes out. The next host
/// resumes that run from its tail: it asks the model once more and
/// completes, the response is consumed, and the committed transcript holds
/// the response's notice and the tool round once, then the answer.
async fn a_run_a_terminal_peer_response_started_continues_from_its_tail_after_a_restart(
    head_canonical: bool,
) {
    let root = TempDir::new().expect("temp");
    let stores = DiskStores::new(head_canonical, &root);
    let client = Arc::new(ScriptedModel::new());
    let first = stores.open(&root, &client);
    let id = materialize_session(&first, meerkat_core::Session::new()).await;

    // The peer's answer arrives: its run makes one tool call, commits that
    // round and waits on the model.
    client.push(Step::Tool);
    client.push(Step::Held);
    let response = terminal_peer_response();
    let answered = response.id().clone();
    let (accepted, _waiter) = first
        .machine
        .accept_input_with_completion(&id, response)
        .await
        .expect("the runtime admits the peer's answer");
    assert!(
        accepted.is_accepted(),
        "the peer's answer is admitted: {accepted:?}"
    );
    tokio::time::timeout(DEADLINE, client.entered.acquire())
        .await
        .expect("the response's run reaches its second model call")
        .expect("model gate")
        .forget();
    let run = tail_run(&first, &id)
        .await
        .expect("the run's round commit stands as the provisional tail");

    // The power goes out while the run waits on the model.
    let after_the_cut = TempDir::new().expect("temp");
    let restarted = stores.power_cut_copy(&after_the_cut);
    let resumed_client = Arc::new(ScriptedModel::new());
    resumed_client.push(Step::Text("answer after the restart"));
    let second = restarted.open(&after_the_cut, &resumed_client);
    let left_by_the_cut = stored_row(&second, &id, &answered).await;
    assert_eq!(
        (
            left_by_the_cut.seed.last_run_id.as_ref(),
            left_by_the_cut.seed.terminal_outcome.as_ref(),
        ),
        (Some(&run), None),
        "the power cut leaves the response bound to its run, with no end"
    );

    // The next host opens the session, and its registration resumes the run.
    let opened =
        try_materialize_session(&second, restarted.stored_session(&second, &id).await).await;
    let settled = settled_row(&second, &id, &answered).await;
    let receipt = final_receipt(&second, &id, &answered).await;
    assert_eq!(
        (
            settled.seed.phase,
            settled.seed.terminal_outcome,
            resumed_client.requests.load(Ordering::SeqCst),
        ),
        (
            InputLifecycleState::Consumed,
            Some(meerkat_runtime::InputTerminalOutcome::Consumed),
            1,
        ),
        "the restart resumes the response's run from its tail: it asks the model once more and \
         the response is consumed; the response's final receipt reads {receipt}"
    );
    opened.expect("the next host opens the session");
    let rows = committed_rows(&second, &id).await;
    assert_eq!(
        rows,
        [
            "notice Comms".to_string(),
            "assistant tool use".to_string(),
            "tool results".to_string(),
            "assistant answer after the restart".to_string(),
        ],
        "the run completes once, with no interrupted-run notice. The response's content is not \
         applied a second time: its notice stands once, and the committed tool round once"
    );
    assert_eq!(
        (
            client.tool_runs.load(Ordering::SeqCst),
            resumed_client.tool_runs.load(Ordering::SeqCst),
        ),
        (1, 0),
        "no effect of the committed round is made again: its tool ran once, before the cut, \
         and the resumed run ran no tool"
    );
    assert_eq!(
        tail_run(&second, &id).await,
        None,
        "the completed run leaves no provisional tail"
    );
}

#[tokio::test]
async fn a_run_a_terminal_peer_response_started_continues_from_its_tail_after_a_restart_head_canonical()
 {
    a_run_a_terminal_peer_response_started_continues_from_its_tail_after_a_restart(true).await;
}

#[tokio::test]
async fn a_run_a_terminal_peer_response_started_continues_from_its_tail_after_a_restart_whole_blob()
{
    a_run_a_terminal_peer_response_started_continues_from_its_tail_after_a_restart(false).await;
}

/// The same run with a peer's steer in it. The response's run holds in its
/// first tool call while a peer's message is admitted as a steer and waits
/// at the run's next model boundary; the run reaches that boundary, the
/// steer joins it, and the model call after it answers with a tool call, so
/// that round's commit lists the steer. The run then waits on the model and
/// the power goes out. The next host resumes the run with both inputs bound
/// to it: it asks the model once more and completes, and the response and
/// the steer are consumed with it.
async fn a_run_a_terminal_peer_response_started_and_a_peers_steer_joined_continues_after_a_restart(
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
    let response = terminal_peer_response();
    let answered = response.id().clone();
    let (accepted, _waiter) = first
        .machine
        .accept_input_with_completion(&id, response)
        .await
        .expect("the runtime admits the peer's answer");
    assert!(
        accepted.is_accepted(),
        "the peer's answer is admitted: {accepted:?}"
    );
    tokio::time::timeout(DEADLINE, client.tool_entered.acquire())
        .await
        .expect("the response's run runs its tool")
        .expect("tool gate")
        .forget();
    let run = tail_run(&first, &id)
        .await
        .expect("the run's round commit stands as the provisional tail");

    // The peer's steer waits at the run's next model boundary before the
    // tool is released: released earlier, the run can pass the boundary
    // first.
    let boundary = client
        .boundary
        .lock()
        .expect("boundary")
        .clone()
        .expect("the live agent's turn boundary");
    let steer = peer_steer("a second word from the peer");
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
        let row = stored_row(&first, &id, &joined).await;
        if row.seed.last_run_id.as_ref() == Some(&run) {
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "the steer never joined the response's run: {:?}",
            row.seed
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }

    // The power goes out while the run waits on the model.
    let after_the_cut = TempDir::new().expect("temp");
    let restarted = stores.power_cut_copy(&after_the_cut);
    let resumed_client = Arc::new(ScriptedModel::new());
    resumed_client.push(Step::Text("answer after the restart"));
    let second = restarted.open(&after_the_cut, &resumed_client);
    let response_left = stored_row(&second, &id, &answered).await;
    let steer_left = stored_row(&second, &id, &joined).await;
    assert_eq!(
        (
            response_left.seed.last_run_id.as_ref(),
            response_left.seed.terminal_outcome.as_ref(),
            steer_left.seed.last_run_id.as_ref(),
            steer_left.seed.terminal_outcome.as_ref(),
        ),
        (Some(&run), None, Some(&run), None),
        "the power cut leaves the response and the steer bound to the run, with no end"
    );

    let opened =
        try_materialize_session(&second, restarted.stored_session(&second, &id).await).await;
    let response_settled = settled_row(&second, &id, &answered).await;
    let steer_settled = settled_row(&second, &id, &joined).await;
    let receipt = final_receipt(&second, &id, &answered).await;
    assert_eq!(
        (
            response_settled.seed.phase,
            response_settled.seed.terminal_outcome,
            steer_settled.seed.phase,
            steer_settled.seed.terminal_outcome,
            resumed_client.requests.load(Ordering::SeqCst),
        ),
        (
            InputLifecycleState::Consumed,
            Some(meerkat_runtime::InputTerminalOutcome::Consumed),
            InputLifecycleState::Consumed,
            Some(meerkat_runtime::InputTerminalOutcome::Consumed),
            1,
        ),
        "the restart resumes the response's run from its tail: it asks the model once more, and \
         the response and the steer are consumed; the response's final receipt reads {receipt}"
    );
    opened.expect("the next host opens the session");
    let rows = committed_rows(&second, &id).await;
    assert_eq!(
        rows,
        [
            "notice Comms".to_string(),
            "assistant tool use".to_string(),
            "tool results".to_string(),
            "notice Comms".to_string(),
            "assistant tool use".to_string(),
            "tool results".to_string(),
            "assistant answer after the restart".to_string(),
        ],
        "the run completes once: the response's notice, the first tool round, the steer's \
         notice, the steer's tool round, then the answer, with no interrupted-run notice. \
         Neither input's content is applied a second time"
    );
    assert_eq!(
        (
            client.tool_runs.load(Ordering::SeqCst),
            resumed_client.tool_runs.load(Ordering::SeqCst),
        ),
        (2, 0),
        "no effect of a committed round is made again: the two rounds' tools ran once each, \
         before the cut, and the resumed run ran no tool"
    );
    assert_eq!(
        tail_run(&second, &id).await,
        None,
        "the completed run leaves no provisional tail"
    );
}

#[tokio::test]
async fn a_run_a_terminal_peer_response_started_and_a_peers_steer_joined_continues_after_a_restart_head_canonical()
 {
    a_run_a_terminal_peer_response_started_and_a_peers_steer_joined_continues_after_a_restart(true)
        .await;
}

#[tokio::test]
async fn a_run_a_terminal_peer_response_started_and_a_peers_steer_joined_continues_after_a_restart_whole_blob()
 {
    a_run_a_terminal_peer_response_started_and_a_peers_steer_joined_continues_after_a_restart(
        false,
    )
    .await;
}
