//! An ephemeral input's turn on real sessions and both durable persistence
//! profiles: its stored row is never bound to its run.
//!
//! An ephemeral input is one a restart discards. The store keeps the row
//! its admission wrote (queued, no run) while its turn runs, through the
//! session's own round commits, and the terminal row with the run's last
//! commit. A power cut at a committed round therefore leaves a tail whose
//! cursor names an input the store does not hold as bound: the next host
//! closes the run as interrupted, discards the ephemeral input and runs the
//! prompt queued behind it.
//!
//! A run that holds an ephemeral input beside a durable one is different:
//! the next host discards the ephemeral input and continues the run on the
//! durable one, from its committed rounds. Its record of that discard is
//! live only, so a second power cut before the continued run has committed
//! a round of its own closes the run as interrupted.

use super::*;
use meerkat_runtime::SessionServiceRuntimeExt as _;
use meerkat_runtime::input::{InputDurability, PromptInput};

/// A prompt a restart discards.
fn ephemeral_prompt(text: &str) -> Input {
    let mut prompt = PromptInput::new(text, None);
    prompt.header.durability = InputDurability::Ephemeral;
    Input::Prompt(prompt)
}

/// A prompt the store keeps.
fn durable_prompt(text: &str) -> Input {
    Input::Prompt(PromptInput::new(text, None))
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
        .expect("read the input's row")
}

/// How an input's stored row ends: its phase and terminal, once it holds a
/// terminal. A row that holds none within the deadline, or no row, is
/// returned as it stands.
async fn stored_end(
    start: &Start,
    id: &SessionId,
    input: &meerkat_core::InputId,
) -> Option<(
    InputLifecycleState,
    Option<meerkat_runtime::InputTerminalOutcome>,
)> {
    let deadline = tokio::time::Instant::now() + DEADLINE;
    loop {
        let row = stored_row(start, id, input)
            .await
            .map(|row| (row.seed.phase, row.seed.terminal_outcome));
        let ended = row.as_ref().is_some_and(|row| row.1.is_some());
        if ended || tokio::time::Instant::now() >= deadline {
            return row;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// Admit `input` on `start`'s runtime.
async fn admit(start: &Start, id: &SessionId, input: Input) -> meerkat_core::InputId {
    let input_id = input.id().clone();
    let (accepted, _waiter) = start
        .machine
        .accept_input_with_completion(id, input)
        .await
        .expect("the runtime admits the input");
    assert!(
        accepted.is_accepted(),
        "the input is admitted: {accepted:?}"
    );
    input_id
}

/// The consumed end of a stored row.
fn consumed() -> Option<(
    InputLifecycleState,
    Option<meerkat_runtime::InputTerminalOutcome>,
)> {
    Some((
        InputLifecycleState::Consumed,
        Some(meerkat_runtime::InputTerminalOutcome::Consumed),
    ))
}

/// An ephemeral input's turn makes a tool call and answers. Through the
/// session's round commits its stored row stays the queued row of its
/// admission while a status read answers its run; the turn's last commit
/// writes its terminal row, and the session goes on to run a durable
/// prompt.
async fn an_ephemeral_inputs_turn_completes_with_its_stored_row_never_bound(head_canonical: bool) {
    let root = TempDir::new().expect("temp");
    let stores = DiskStores::new(head_canonical, &root);
    let client = Arc::new(ScriptedModel::new());
    let start = stores.open(&root, &client);
    let id = materialize_session(&start, meerkat_core::Session::new()).await;

    client.push(Step::Tool);
    client.push(Step::Held);
    let ephemeral = admit(&start, &id, ephemeral_prompt("an ephemeral prompt")).await;
    tokio::time::timeout(DEADLINE, client.entered.acquire())
        .await
        .expect("the ephemeral input's run reaches its second model call")
        .expect("model gate")
        .forget();
    let run = tail_run(&start, &id)
        .await
        .expect("the run's round commit stands as the provisional tail");
    let status_read = start
        .machine
        .input_state(&id, &ephemeral)
        .await
        .expect("the status read answers")
        .and_then(|read| read.seed.last_run_id);
    let stored = stored_row(&start, &id, &ephemeral)
        .await
        .map(|row| (row.seed.phase, row.seed.last_run_id));
    assert_eq!(
        (status_read, stored),
        (Some(run.clone()), Some((InputLifecycleState::Queued, None))),
        "after a committed round a status read answers the input's run, and the store holds \
         the queued row of its admission: it never holds the ephemeral input bound to the run"
    );

    // The held model call answers: the run's last commit writes the
    // terminal row.
    client.release.add_permits(1);
    assert_eq!(
        stored_end(&start, &id, &ephemeral).await,
        consumed(),
        "the ephemeral input ends consumed by its run, in the store"
    );

    // The session goes on: a durable prompt runs and is consumed.
    client.push(Step::Text("the durable turn's answer"));
    let durable = admit(&start, &id, durable_prompt("a durable prompt")).await;
    assert_eq!(
        stored_end(&start, &id, &durable).await,
        consumed(),
        "a durable prompt admitted after the ephemeral turn runs and is consumed"
    );
    assert_eq!(
        committed_rows(&start, &id).await,
        [
            "user an ephemeral prompt".to_string(),
            "assistant tool use".to_string(),
            "tool results".to_string(),
            "assistant held answer".to_string(),
            "user a durable prompt".to_string(),
            "assistant the durable turn's answer".to_string(),
        ],
        "both turns are committed once, in order"
    );
    assert_eq!(
        (
            tail_run(&start, &id).await,
            start.machine.resumable_run_id(&id).await,
            client.tool_runs.load(Ordering::SeqCst),
        ),
        (None, None, 1),
        "no tail stands, no run is marked resumable, and the one tool ran once"
    );
}

#[tokio::test]
async fn an_ephemeral_inputs_turn_completes_with_its_stored_row_never_bound_head_canonical() {
    an_ephemeral_inputs_turn_completes_with_its_stored_row_never_bound(true).await;
}

#[tokio::test]
async fn an_ephemeral_inputs_turn_completes_with_its_stored_row_never_bound_whole_blob() {
    an_ephemeral_inputs_turn_completes_with_its_stored_row_never_bound(false).await;
}

/// What the next host holds once it has opened the session a power cut left
/// with an ephemeral input's run at a committed round.
#[derive(Debug, PartialEq, Eq)]
struct AfterTheCut {
    /// How the stored row of the prompt queued behind the run ends.
    queued_prompt: Option<(
        InputLifecycleState,
        Option<meerkat_runtime::InputTerminalOutcome>,
    )>,
    /// Whether the store still holds the ephemeral input's row.
    ephemeral_row_in_the_store: bool,
    /// The run the next host keeps marked as resumable, if any.
    resumable_run: Option<RunId>,
    /// The run whose provisional tail still stands, if any.
    standing_tail: Option<RunId>,
    /// The model requests the next host made.
    model_requests: usize,
    /// The tools the next host ran.
    tool_runs: usize,
}

/// The power goes out while an ephemeral input's run holds a committed tool
/// round, with a durable prompt queued behind it. The next host opens the
/// session: no run is marked resumable, the run is closed as interrupted
/// with its rows kept, the ephemeral input is discarded and the queued
/// prompt runs.
async fn an_ephemeral_inputs_run_cut_at_a_committed_round_is_closed_and_the_queued_prompt_runs(
    head_canonical: bool,
) {
    let root = TempDir::new().expect("temp");
    let stores = DiskStores::new(head_canonical, &root);
    let client = Arc::new(ScriptedModel::new());
    let first = stores.open(&root, &client);
    let id = materialize_session(&first, meerkat_core::Session::new()).await;

    client.push(Step::Tool);
    client.push(Step::Held);
    let ephemeral = admit(&first, &id, ephemeral_prompt("an ephemeral prompt")).await;
    tokio::time::timeout(DEADLINE, client.entered.acquire())
        .await
        .expect("the ephemeral input's run reaches its second model call")
        .expect("model gate")
        .forget();
    let run = tail_run(&first, &id)
        .await
        .expect("the run's round commit stands as the provisional tail");
    let behind = admit(&first, &id, durable_prompt("queued behind the run")).await;

    // The power goes out while the run waits on the model.
    let after_the_cut = TempDir::new().expect("temp");
    let restarted = stores.power_cut_copy(&after_the_cut);
    let next_client = Arc::new(ScriptedModel::new());
    next_client.push(Step::Text("the queued prompt's answer"));
    let second = restarted.open(&after_the_cut, &next_client);
    assert_eq!(
        (
            tail_run(&second, &id).await,
            stored_row(&second, &id, &ephemeral)
                .await
                .map(|row| (row.seed.phase, row.seed.last_run_id)),
        ),
        (Some(run.clone()), Some((InputLifecycleState::Queued, None))),
        "the power cut leaves the run's tail, and the ephemeral input not bound to that run"
    );

    let opened =
        try_materialize_session(&second, restarted.stored_session(&second, &id).await).await;
    let after = AfterTheCut {
        queued_prompt: stored_end(&second, &id, &behind).await,
        ephemeral_row_in_the_store: stored_row(&second, &id, &ephemeral).await.is_some(),
        resumable_run: second.machine.resumable_run_id(&id).await,
        standing_tail: tail_run(&second, &id).await,
        model_requests: next_client.requests.load(Ordering::SeqCst),
        tool_runs: next_client.tool_runs.load(Ordering::SeqCst),
    };
    assert_eq!(
        after,
        AfterTheCut {
            queued_prompt: consumed(),
            ephemeral_row_in_the_store: false,
            resumable_run: None,
            standing_tail: None,
            model_requests: 1,
            tool_runs: 0,
        },
        "the next host marks no run resumable, discards the ephemeral input, and runs the \
         prompt queued behind the killed run: one model request, no tool"
    );
    opened.expect("the next host opens the session");
    let rows = committed_rows(&second, &id).await;
    assert_eq!(
        (
            &rows[..rows.len().min(3)],
            rows.get(3).map(|row| row.starts_with("notice ")),
            &rows[rows.len().min(4)..],
        ),
        (
            [
                "user an ephemeral prompt".to_string(),
                "assistant tool use".to_string(),
                "tool results".to_string(),
            ]
            .as_slice(),
            Some(true),
            [
                "user queued behind the run".to_string(),
                "assistant the queued prompt's answer".to_string(),
            ]
            .as_slice(),
        ),
        "the killed run is closed as interrupted: its committed round is kept, one notice \
         follows, then the queued prompt's turn: {rows:?}"
    );
    assert_eq!(
        client.tool_runs.load(Ordering::SeqCst),
        1,
        "the committed round's tool ran once, before the cut"
    );
}

#[tokio::test]
async fn an_ephemeral_inputs_run_cut_at_a_committed_round_is_closed_and_the_queued_prompt_runs_head_canonical()
 {
    an_ephemeral_inputs_run_cut_at_a_committed_round_is_closed_and_the_queued_prompt_runs(true)
        .await;
}

#[tokio::test]
async fn an_ephemeral_inputs_run_cut_at_a_committed_round_is_closed_and_the_queued_prompt_runs_whole_blob()
 {
    an_ephemeral_inputs_run_cut_at_a_committed_round_is_closed_and_the_queued_prompt_runs(false)
        .await;
}

/// Progress on a request this session sent, as the comms bridge admits it:
/// ephemeral, with no handling mode of its own.
fn response_progress() -> Input {
    Input::Peer(meerkat_runtime::input::PeerInput {
        directed_interaction_id: None,
        objective_id: None,
        system_prompts: Vec::new(),
        injected_context: Vec::new(),
        sender_taint: None,
        header: meerkat_runtime::input::InputHeader {
            ingress_context: None,
            retained_resume: None,
            authority_association: None,
            id: meerkat_core::lifecycle::InputId::new(),
            timestamp: chrono::Utc::now(),
            source: meerkat_runtime::input::InputOrigin::Peer {
                peer_id: "11111111-1111-4111-8111-111111111111".into(),
                display_identity: Some("analyst-rt".into()),
                runtime_id: None,
            },
            durability: InputDurability::Ephemeral,
            visibility: meerkat_runtime::input::InputVisibility::default(),
            idempotency_key: None,
            supersession_key: None,
            correlation_id: None,
            requester: None,
        },
        convention: Some(meerkat_runtime::input::PeerConvention::ResponseProgress {
            request_id: "22222222-2222-4222-8222-222222222222".into(),
            phase: meerkat_runtime::input::ResponseProgressPhase::InProgress,
        }),
        content: "the peer is working on it".into(),
        payload: None,
        handling_mode: None,
        in_reply_to: None,
    })
}

/// What is read of a run with a durable input and a peer's response
/// progress beside it, before and after a power cut at a committed round.
#[derive(Debug, PartialEq, Eq)]
struct MixedRun {
    /// Whether a status read answered the run for the progress input before
    /// the cut: the run holds it.
    progress_bound_to_the_run: bool,
    /// The progress input's stored row before the cut: its phase and whether
    /// it names the run.
    progress_stored_before_the_cut: Option<(InputLifecycleState, bool)>,
    /// How the durable input's stored row ends on the next host.
    durable_input: Option<(
        InputLifecycleState,
        Option<meerkat_runtime::InputTerminalOutcome>,
    )>,
    /// Whether the store still holds the progress input's row afterwards.
    progress_row_in_the_store: bool,
    /// The run the next host keeps marked as resumable, if any.
    resumable_run: Option<RunId>,
    /// The run whose provisional tail still stands, if any.
    standing_tail: Option<RunId>,
    /// The model requests the next host made.
    model_requests: usize,
    /// The tools the next host ran.
    tool_runs: usize,
    /// The session's committed rows on the next host.
    rows: Vec<String>,
}

/// A peer's response progress arrives while a durable prompt's run is in a
/// tool round. The run does not take it: the progress waits on its lane for
/// the next run, a status read answers no run for it, and the run's cursor
/// never names it. The run commits another tool round and waits on the
/// model when the power goes out. The durable prompt is served once: the
/// next host continues its run from the tail, asks the model once more and
/// completes it, with no tool run again and no interrupted notice; the
/// waiting progress is discarded.
async fn a_response_progress_arriving_during_a_durable_run_is_not_taken_and_the_run_continues(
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
    let durable = admit(&first, &id, durable_prompt("a durable prompt")).await;
    tokio::time::timeout(DEADLINE, client.tool_entered.acquire())
        .await
        .expect("the durable prompt's run runs its tool")
        .expect("tool gate")
        .forget();
    let run = tail_run(&first, &id)
        .await
        .expect("the run's round commit stands as the provisional tail");

    // The peer's progress arrives while the tool runs.
    let progress = admit(&first, &id, response_progress()).await;
    client.tool_release.add_permits(1);
    tokio::time::timeout(DEADLINE, client.entered.acquire())
        .await
        .expect("the run holds at its third model call")
        .expect("model gate")
        .forget();
    let progress_bound_to_the_run = first
        .machine
        .input_state(&id, &progress)
        .await
        .expect("the status read answers")
        .and_then(|read| read.seed.last_run_id)
        .as_ref()
        == Some(&run);
    let progress_stored_before_the_cut = stored_row(&first, &id, &progress)
        .await
        .map(|row| (row.seed.phase, row.seed.last_run_id.as_ref() == Some(&run)));

    // The power goes out while the run waits on the model.
    let after_the_cut = TempDir::new().expect("temp");
    let restarted = stores.power_cut_copy(&after_the_cut);
    let next_client = Arc::new(ScriptedModel::new());
    next_client.push(Step::Text("answer after the restart"));
    let second = restarted.open(&after_the_cut, &next_client);
    let opened =
        try_materialize_session(&second, restarted.stored_session(&second, &id).await).await;
    let read = MixedRun {
        progress_bound_to_the_run,
        progress_stored_before_the_cut,
        durable_input: stored_end(&second, &id, &durable).await,
        progress_row_in_the_store: stored_row(&second, &id, &progress).await.is_some(),
        resumable_run: second.machine.resumable_run_id(&id).await,
        standing_tail: tail_run(&second, &id).await,
        model_requests: next_client.requests.load(Ordering::SeqCst),
        tool_runs: next_client.tool_runs.load(Ordering::SeqCst),
        rows: committed_rows(&second, &id).await,
    };
    assert_eq!(
        read,
        MixedRun {
            progress_bound_to_the_run: false,
            progress_stored_before_the_cut: Some((InputLifecycleState::Queued, false)),
            durable_input: consumed(),
            progress_row_in_the_store: false,
            resumable_run: None,
            standing_tail: None,
            model_requests: 1,
            tool_runs: 0,
            rows: vec![
                "user a durable prompt".to_string(),
                "assistant tool use".to_string(),
                "tool results".to_string(),
                "assistant tool use".to_string(),
                "tool results".to_string(),
                "assistant answer after the restart".to_string(),
            ],
        },
        "the durable prompt is served once: its run continues from the tail and completes, \
         and the progress that waited beside it is discarded (the session opened: {}; the \
         tools before the cut: {})",
        opened.is_ok(),
        client.tool_runs.load(Ordering::SeqCst)
    );
    opened.expect("the next host opens the session");
}

#[tokio::test]
async fn a_response_progress_arriving_during_a_durable_run_is_not_taken_and_the_run_continues_head_canonical()
 {
    a_response_progress_arriving_during_a_durable_run_is_not_taken_and_the_run_continues(true)
        .await;
}

#[tokio::test]
async fn a_response_progress_arriving_during_a_durable_run_is_not_taken_and_the_run_continues_whole_blob()
 {
    a_response_progress_arriving_during_a_durable_run_is_not_taken_and_the_run_continues(false)
        .await;
}

/// A peer's message admitted as a steer: durable.
fn durable_peer_steer(body: &str) -> Input {
    Input::Peer(meerkat_runtime::input::PeerInput {
        directed_interaction_id: None,
        objective_id: None,
        system_prompts: Vec::new(),
        injected_context: Vec::new(),
        sender_taint: None,
        header: meerkat_runtime::input::InputHeader {
            ingress_context: None,
            retained_resume: None,
            authority_association: None,
            id: meerkat_core::lifecycle::InputId::new(),
            timestamp: chrono::Utc::now(),
            source: meerkat_runtime::input::InputOrigin::Peer {
                peer_id: "11111111-1111-4111-8111-111111111111".into(),
                display_identity: Some("analyst-rt".into()),
                runtime_id: None,
            },
            durability: InputDurability::Durable,
            visibility: meerkat_runtime::input::InputVisibility::default(),
            idempotency_key: None,
            supersession_key: None,
            correlation_id: None,
            requester: None,
        },
        convention: Some(meerkat_runtime::input::PeerConvention::Message),
        content: body.into(),
        payload: None,
        handling_mode: Some(meerkat_core::types::HandlingMode::Steer),
        in_reply_to: None,
    })
}

/// What is read of the session once a waiting response progress and a
/// durable peer steer have both been admitted and a run holds a committed
/// tool round, and after the power cut that follows.
#[derive(Debug, PartialEq, Eq)]
struct ProgressAndSteer {
    /// Whether a status read answered the standing run for the progress
    /// input, and for the steer, before the cut.
    bound_to_the_run_before_the_cut: (bool, bool),
    /// The steer's stored row before the cut: its phase and whether it
    /// names the run.
    steer_stored_before_the_cut: Option<(InputLifecycleState, bool)>,
    /// The progress input's stored row before the cut, likewise.
    progress_stored_before_the_cut: Option<(InputLifecycleState, bool)>,
    /// How the steer's stored row ends on the next host.
    steer: Option<(
        InputLifecycleState,
        Option<meerkat_runtime::InputTerminalOutcome>,
    )>,
    /// Whether the store still holds the progress input's row afterwards.
    progress_row_in_the_store: bool,
    /// The run the next host keeps marked as resumable, if any.
    resumable_run: Option<RunId>,
    /// The run whose provisional tail still stands, if any.
    standing_tail: Option<RunId>,
    /// The model requests the next host made.
    model_requests: usize,
    /// The tools the next host ran.
    tool_runs: usize,
    /// The session's committed rows on the next host.
    rows: Vec<String>,
}

/// A peer's response progress waits at an idle session (it wakes nothing),
/// then a durable peer steer arrives and one run starts with both. That run
/// commits a tool round and waits on the model when the power goes out. Its
/// cursor names an input the next host discards and one it keeps, so the
/// run continues on the input it keeps: the next host opens the session,
/// discards the progress, keeps the committed round, runs no tool again,
/// asks the model once and the durable steer is answered once.
async fn a_run_holding_a_response_progress_and_a_durable_steer_continues_on_the_steer(
    head_canonical: bool,
) {
    let root = TempDir::new().expect("temp");
    let stores = DiskStores::new(head_canonical, &root);
    let client = Arc::new(ScriptedModel::new());
    let first = stores.open(&root, &client);
    let id = materialize_session(&first, meerkat_core::Session::new()).await;

    client.push(Step::Tool);
    client.push(Step::Held);
    let progress = admit(&first, &id, response_progress()).await;
    let steer = admit(&first, &id, durable_peer_steer("a word from the peer")).await;
    tokio::time::timeout(DEADLINE, client.entered.acquire())
        .await
        .expect("a run reaches its second model call")
        .expect("model gate")
        .forget();
    let run = tail_run(&first, &id)
        .await
        .expect("the run's round commit stands as the provisional tail");
    let names_the_run = |read: Option<meerkat_runtime::input_state::StoredInputState>| {
        read.and_then(|read| read.seed.last_run_id).as_ref() == Some(&run)
    };
    let bound_to_the_run_before_the_cut = (
        names_the_run(
            first
                .machine
                .input_state(&id, &progress)
                .await
                .expect("the status read answers"),
        ),
        names_the_run(
            first
                .machine
                .input_state(&id, &steer)
                .await
                .expect("the status read answers"),
        ),
    );
    let steer_stored_before_the_cut = stored_row(&first, &id, &steer)
        .await
        .map(|row| (row.seed.phase, row.seed.last_run_id.as_ref() == Some(&run)));
    let progress_stored_before_the_cut = stored_row(&first, &id, &progress)
        .await
        .map(|row| (row.seed.phase, row.seed.last_run_id.as_ref() == Some(&run)));

    // The power goes out while the run waits on the model.
    let after_the_cut = TempDir::new().expect("temp");
    let restarted = stores.power_cut_copy(&after_the_cut);
    let next_client = Arc::new(ScriptedModel::new());
    next_client.push(Step::Text("answer after the restart"));
    next_client.push(Step::Text("a second answer"));
    let second = restarted.open(&after_the_cut, &next_client);
    let opened =
        try_materialize_session(&second, restarted.stored_session(&second, &id).await).await;
    let read = ProgressAndSteer {
        bound_to_the_run_before_the_cut,
        steer_stored_before_the_cut,
        progress_stored_before_the_cut,
        steer: stored_end(&second, &id, &steer).await,
        progress_row_in_the_store: stored_row(&second, &id, &progress).await.is_some(),
        resumable_run: second.machine.resumable_run_id(&id).await,
        standing_tail: tail_run(&second, &id).await,
        model_requests: next_client.requests.load(Ordering::SeqCst),
        tool_runs: next_client.tool_runs.load(Ordering::SeqCst),
        rows: committed_rows(&second, &id).await,
    };
    assert_eq!(
        read,
        ProgressAndSteer {
            bound_to_the_run_before_the_cut: (true, true),
            steer_stored_before_the_cut: Some((InputLifecycleState::Staged, true)),
            progress_stored_before_the_cut: Some((InputLifecycleState::Queued, false)),
            steer: consumed(),
            progress_row_in_the_store: false,
            resumable_run: None,
            standing_tail: None,
            model_requests: 1,
            tool_runs: 0,
            rows: vec![
                "notice Comms".to_string(),
                "notice Comms".to_string(),
                "assistant tool use".to_string(),
                "tool results".to_string(),
                "assistant answer after the restart".to_string(),
            ],
        },
        "the run that held both continues on the durable steer: its committed round is kept, \
         no tool runs again, the model is asked once and the steer is answered once (the \
         session opened: {}; the tools before the cut: {})",
        opened.is_ok(),
        client.tool_runs.load(Ordering::SeqCst)
    );
    opened.expect("the next host opens the session");
}

#[tokio::test]
async fn a_run_holding_a_response_progress_and_a_durable_steer_continues_on_the_steer_head_canonical()
 {
    a_run_holding_a_response_progress_and_a_durable_steer_continues_on_the_steer(true).await;
}

#[tokio::test]
async fn a_run_holding_a_response_progress_and_a_durable_steer_continues_on_the_steer_whole_blob() {
    a_run_holding_a_response_progress_and_a_durable_steer_continues_on_the_steer(false).await;
}

/// A peer's message admitted as a steer, as an input a restart discards.
fn ephemeral_peer_steer(body: &str) -> Input {
    let mut steer = durable_peer_steer(body);
    if let Input::Peer(peer) = &mut steer {
        peer.header.durability = InputDurability::Ephemeral;
    }
    steer
}

/// What is read of a durable prompt's run that an ephemeral steer joined,
/// before and after a power cut at a committed round.
#[derive(Debug, PartialEq, Eq)]
struct JoinedByAnEphemeralSteer {
    /// Whether a status read answered the run for the steer before the cut:
    /// the run took it.
    steer_bound_to_the_run: bool,
    /// The steer's stored row before the cut: its phase and whether it names
    /// the run.
    steer_stored_before_the_cut: Option<(InputLifecycleState, bool)>,
    /// How the durable prompt's stored row ends on the next host.
    durable_prompt: Option<(
        InputLifecycleState,
        Option<meerkat_runtime::InputTerminalOutcome>,
    )>,
    /// Whether the store still holds the steer's row afterwards.
    steer_row_in_the_store: bool,
    /// The run the next host keeps marked as resumable, if any.
    resumable_run: Option<RunId>,
    /// The run whose provisional tail still stands, if any.
    standing_tail: Option<RunId>,
    /// The model requests the next host made.
    model_requests: usize,
    /// The tools the next host ran.
    tool_runs: usize,
    /// The session's committed rows on the next host.
    rows: Vec<String>,
}

/// A durable prompt's run holds in its first tool call while an ephemeral
/// steer is admitted and waits at the run's next model boundary; the run
/// reaches that boundary, the steer joins it, and the model call after it
/// answers with a tool call, so that round's commit lists the steer. The
/// run then waits on the model and the power goes out. The run's cursor
/// names an input the next host discards and one it keeps, so the run
/// continues on the input it keeps: the next host opens the session,
/// discards the steer, keeps the committed rounds (the steer's notice
/// among them), runs no tool again, asks the model once and the durable
/// prompt is answered once.
async fn a_durable_prompts_run_joined_by_an_ephemeral_steer_continues_on_the_prompt(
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
    let durable = admit(&first, &id, durable_prompt("a durable prompt")).await;
    tokio::time::timeout(DEADLINE, client.tool_entered.acquire())
        .await
        .expect("the durable prompt's run runs its tool")
        .expect("tool gate")
        .forget();
    let run = tail_run(&first, &id)
        .await
        .expect("the run's round commit stands as the provisional tail");

    // The steer waits at the run's next model boundary before the tool is
    // released: released earlier, the run can pass the boundary first.
    let boundary = client
        .boundary
        .lock()
        .expect("boundary")
        .clone()
        .expect("the live agent's turn boundary");
    let steer = admit(
        &first,
        &id,
        ephemeral_peer_steer("an ephemeral word from the peer"),
    )
    .await;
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
    let steer_bound_to_the_run = first
        .machine
        .input_state(&id, &steer)
        .await
        .expect("the status read answers")
        .and_then(|read| read.seed.last_run_id)
        .as_ref()
        == Some(&run);
    let steer_stored_before_the_cut = stored_row(&first, &id, &steer)
        .await
        .map(|row| (row.seed.phase, row.seed.last_run_id.as_ref() == Some(&run)));

    // The power goes out while the run waits on the model.
    let after_the_cut = TempDir::new().expect("temp");
    let restarted = stores.power_cut_copy(&after_the_cut);
    let next_client = Arc::new(ScriptedModel::new());
    next_client.push(Step::Text("answer after the restart"));
    next_client.push(Step::Text("a second answer"));
    let second = restarted.open(&after_the_cut, &next_client);
    let opened =
        try_materialize_session(&second, restarted.stored_session(&second, &id).await).await;
    let read = JoinedByAnEphemeralSteer {
        steer_bound_to_the_run,
        steer_stored_before_the_cut,
        durable_prompt: stored_end(&second, &id, &durable).await,
        steer_row_in_the_store: stored_row(&second, &id, &steer).await.is_some(),
        resumable_run: second.machine.resumable_run_id(&id).await,
        standing_tail: tail_run(&second, &id).await,
        model_requests: next_client.requests.load(Ordering::SeqCst),
        tool_runs: next_client.tool_runs.load(Ordering::SeqCst),
        rows: committed_rows(&second, &id).await,
    };
    assert_eq!(
        read,
        JoinedByAnEphemeralSteer {
            steer_bound_to_the_run: true,
            steer_stored_before_the_cut: Some((InputLifecycleState::Queued, false)),
            durable_prompt: consumed(),
            steer_row_in_the_store: false,
            resumable_run: None,
            standing_tail: None,
            model_requests: 1,
            tool_runs: 0,
            rows: vec![
                "user a durable prompt".to_string(),
                "assistant tool use".to_string(),
                "tool results".to_string(),
                "notice Comms".to_string(),
                "assistant tool use".to_string(),
                "tool results".to_string(),
                "assistant answer after the restart".to_string(),
            ],
        },
        "the run continues on the durable prompt: its committed rounds are kept, no tool runs \
         again, the model is asked once and the prompt is answered once (the session opened: \
         {}; the tools before the cut: {})",
        opened.is_ok(),
        client.tool_runs.load(Ordering::SeqCst)
    );
    opened.expect("the next host opens the session");
}

#[tokio::test]
async fn a_durable_prompts_run_joined_by_an_ephemeral_steer_continues_on_the_prompt_head_canonical()
{
    a_durable_prompts_run_joined_by_an_ephemeral_steer_continues_on_the_prompt(true).await;
}

#[tokio::test]
async fn a_durable_prompts_run_joined_by_an_ephemeral_steer_continues_on_the_prompt_whole_blob() {
    a_durable_prompts_run_joined_by_an_ephemeral_steer_continues_on_the_prompt(false).await;
}

/// What the third host holds once it has opened the session a second power
/// cut left with a run the second host had continued on its durable steer.
#[derive(Debug, PartialEq, Eq)]
struct AfterTheSecondCut {
    /// What the second host held when the power went out again: the run it
    /// kept marked as resumable, the model requests it made, the tools it
    /// ran, and whether the store still held the progress input's row.
    second_host: (Option<RunId>, usize, usize, bool),
    /// How the steer's stored row ends on the third host.
    steer: Option<(
        InputLifecycleState,
        Option<meerkat_runtime::InputTerminalOutcome>,
    )>,
    /// The run the third host keeps marked as resumable, if any.
    resumable_run: Option<RunId>,
    /// The run whose provisional tail still stands, if any.
    standing_tail: Option<RunId>,
    /// The model requests the third host made.
    model_requests: usize,
    /// The tools the third host ran.
    tool_runs: usize,
    /// The session's committed rows on the third host.
    rows: Vec<String>,
}

/// One run starts with a waiting response progress and a durable peer steer,
/// commits a tool round and waits on the model when the power goes out. The
/// second host continues it on the steer and the power goes out again.
///
/// - Before the continued run commits a round of its own, the stored cursor
///   is still the one that names the progress, whose row the second host
///   deleted, and the third host knows nothing of that discard: it closes the
///   run as interrupted with its committed round kept, and the steer ends
///   consumed with that close. The model is not asked for it again.
/// - After the continued run committed a round of its own, the stored cursor
///   names the steer alone: the third host continues the run again, runs no
///   tool again, asks the model once and the steer is answered once.
async fn a_run_continued_on_its_durable_steer_meets_a_second_power_cut(
    head_canonical: bool,
    continued_run_committed_a_round: bool,
) {
    let root = TempDir::new().expect("temp");
    let stores = DiskStores::new(head_canonical, &root);
    let client = Arc::new(ScriptedModel::new());
    let first = stores.open(&root, &client);
    let id = materialize_session(&first, meerkat_core::Session::new()).await;

    client.push(Step::Tool);
    client.push(Step::Held);
    let progress = admit(&first, &id, response_progress()).await;
    let steer = admit(&first, &id, durable_peer_steer("a word from the peer")).await;
    tokio::time::timeout(DEADLINE, client.entered.acquire())
        .await
        .expect("a run reaches its second model call")
        .expect("model gate")
        .forget();
    let run = tail_run(&first, &id)
        .await
        .expect("the run's round commit stands as the provisional tail");

    // The power goes out while the run waits on the model. The second host
    // continues the run, which holds at a model call of its own.
    let after_the_cut = TempDir::new().expect("temp");
    let restarted = stores.power_cut_copy(&after_the_cut);
    let second_client = Arc::new(ScriptedModel::new());
    if continued_run_committed_a_round {
        second_client.push(Step::Tool);
    }
    second_client.push(Step::Held);
    let second = restarted.open(&after_the_cut, &second_client);
    let second_opened =
        try_materialize_session(&second, restarted.stored_session(&second, &id).await).await;
    let second_held = tokio::time::timeout(DEADLINE, second_client.entered.acquire())
        .await
        .map(|permit| permit.expect("model gate").forget())
        .is_ok();
    let second_host = (
        second.machine.resumable_run_id(&id).await,
        second_client.requests.load(Ordering::SeqCst),
        second_client.tool_runs.load(Ordering::SeqCst),
        stored_row(&second, &id, &progress).await.is_some(),
    );
    assert!(
        second_held && tail_run(&second, &id).await.as_ref() == Some(&run),
        "the second host continues the run, which holds at a model call with its tail \
         standing (the session opened: {}; the second host: {second_host:?})",
        second_opened.is_ok()
    );

    // The power goes out again.
    let after_the_second_cut = TempDir::new().expect("temp");
    let restarted_again = restarted.power_cut_copy(&after_the_second_cut);
    let third_client = Arc::new(ScriptedModel::new());
    third_client.push(Step::Text("answer after the second restart"));
    third_client.push(Step::Text("a second answer"));
    let third = restarted_again.open(&after_the_second_cut, &third_client);
    let opened =
        try_materialize_session(&third, restarted_again.stored_session(&third, &id).await).await;
    let read = AfterTheSecondCut {
        second_host,
        steer: stored_end(&third, &id, &steer).await,
        resumable_run: third.machine.resumable_run_id(&id).await,
        standing_tail: tail_run(&third, &id).await,
        model_requests: third_client.requests.load(Ordering::SeqCst),
        tool_runs: third_client.tool_runs.load(Ordering::SeqCst),
        rows: committed_rows(&third, &id).await,
    };
    let expected = if continued_run_committed_a_round {
        AfterTheSecondCut {
            second_host: (None, 2, 1, false),
            steer: consumed(),
            resumable_run: None,
            standing_tail: None,
            model_requests: 1,
            tool_runs: 0,
            rows: vec![
                "notice Comms".to_string(),
                "notice Comms".to_string(),
                "assistant tool use".to_string(),
                "tool results".to_string(),
                "assistant tool use".to_string(),
                "tool results".to_string(),
                "assistant answer after the second restart".to_string(),
            ],
        }
    } else {
        AfterTheSecondCut {
            second_host: (None, 1, 0, false),
            steer: consumed(),
            resumable_run: None,
            standing_tail: None,
            model_requests: 0,
            tool_runs: 0,
            rows: vec![
                "notice Comms".to_string(),
                "notice Comms".to_string(),
                "assistant tool use".to_string(),
                "tool results".to_string(),
                "notice Generic".to_string(),
            ],
        }
    };
    assert_eq!(
        read,
        expected,
        "after the second power cut (the continued run committed a round of its own: \
         {continued_run_committed_a_round}; the session opened: {}; the tools before the first \
         cut: {})",
        opened.is_ok(),
        client.tool_runs.load(Ordering::SeqCst)
    );
    opened.expect("the third host opens the session");
}

#[tokio::test]
async fn a_second_power_cut_before_the_continued_runs_own_round_closes_the_run_head_canonical() {
    a_run_continued_on_its_durable_steer_meets_a_second_power_cut(true, false).await;
}

#[tokio::test]
async fn a_second_power_cut_before_the_continued_runs_own_round_closes_the_run_whole_blob() {
    a_run_continued_on_its_durable_steer_meets_a_second_power_cut(false, false).await;
}

#[tokio::test]
async fn a_second_power_cut_after_the_continued_runs_own_round_continues_it_again_head_canonical() {
    a_run_continued_on_its_durable_steer_meets_a_second_power_cut(true, true).await;
}

#[tokio::test]
async fn a_second_power_cut_after_the_continued_runs_own_round_continues_it_again_whole_blob() {
    a_run_continued_on_its_durable_steer_meets_a_second_power_cut(false, true).await;
}
