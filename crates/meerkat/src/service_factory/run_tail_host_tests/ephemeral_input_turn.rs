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
