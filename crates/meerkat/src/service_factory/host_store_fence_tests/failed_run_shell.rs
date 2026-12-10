//! A shell command that ran is not started again by a failed run.
//!
//! A real native agent with Core's `shell` tool runs a queued prompt over
//! the store checkpointer of a host store realm, under process custody. Its
//! first round asks for a call of `shell`. The round's first commit lands
//! and the command runs: it appends a line to `starts`, waits until the row
//! lets it go on, appends a line to `runs` and exits. Then the run fails,
//! one way per row.
//!
//! Whatever the way, the command is neither started nor run again: `starts`
//! and `runs` hold one line each at the end. The model of every row answers
//! a request that follows the failure with a second call of the command, as
//! a model does that is asked the same prompt from a transcript without the
//! call. So a run that began again from its prompt would show as a second
//! line.

use super::unsettled_restart::{Durable, Process};
use super::*;

/// The call id of the run's first round, a call of Core's `shell` tool.
const SHELL_ROUND: &str = "shell-round-1";

/// The call id of the call the model asks for when it is asked again after
/// the failure.
const ASKED_AGAIN: &str = "shell-round-asked-again";

/// Where the row's command keeps its files, under what outlives a process.
fn command_dir(durable: &Durable) -> std::path::PathBuf {
    durable.temp.path().join("command")
}

/// Offer Core's `shell` tool to the row's agents, with a command that
/// appends a line to `starts`, waits until `release` exists, and appends a
/// line to `runs`.
fn offer_the_command(durable: &Durable) {
    let dir = command_dir(durable);
    std::fs::create_dir_all(&dir).expect("the command's directory");
    durable.control.offer_shell(format!(
        "echo started >> '{starts}'; while [ ! -e '{release}' ]; do sleep 0.05; done; \
         echo ran >> '{runs}'",
        starts = dir.join("starts").display(),
        release = dir.join("release").display(),
        runs = dir.join("runs").display(),
    ));
}

/// How many lines the command's file `name` holds: one for each start
/// (`starts`), or for each run that came to its end (`runs`).
fn lines(durable: &Durable, name: &str) -> usize {
    std::fs::read_to_string(command_dir(durable).join(name))
        .map(|text| text.lines().count())
        .unwrap_or(0)
}

/// Let the command go on to its end.
fn release_the_command(durable: &Durable) {
    std::fs::write(command_dir(durable).join("release"), b"").expect("the release file");
}

/// Queue the row's prompt for a new session of `process` and wait, at most
/// [`ANSWER_DEADLINE`], until its run's command has started: the session
/// and the input's waiter.
async fn start_the_command(
    process: &Process,
    durable: &Durable,
) -> (
    meerkat_core::SessionId,
    meerkat_runtime::completion::CompletionHandle,
) {
    let session_id = process.materialize(meerkat_core::Session::new()).await;
    let (_, completion) = process
        .machine
        .accept_input_with_completion(
            &session_id,
            Input::Prompt(PromptInput::new("run it once", None)),
        )
        .await
        .expect("the runtime accepts the prompt");
    let completion = completion.expect("a completion waiter");
    let started_by = tokio::time::Instant::now() + ANSWER_DEADLINE;
    while lines(durable, "starts") == 0 && tokio::time::Instant::now() < started_by {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(
        lines(durable, "starts"),
        1,
        "the run's first round started the command"
    );
    (session_id, completion)
}

/// The custody records of the session's tool processes as they are on disk:
/// each record's phase and the id of the call that spawned its process.
fn custody_records(
    durable: &Durable,
    session_id: &meerkat_core::SessionId,
) -> Vec<(String, String)> {
    let dir =
        crate::process_custody::custody_root(&durable.runtime_root()).join(session_id.to_string());
    let mut paths: Vec<_> = std::fs::read_dir(dir)
        .map(|entries| {
            entries
                .filter_map(Result::ok)
                .map(|entry| entry.path())
                .filter(|path| {
                    path.extension().and_then(|extension| extension.to_str()) == Some("json")
                })
                .collect()
        })
        .unwrap_or_default();
    paths.sort();
    paths
        .iter()
        .filter_map(|path| std::fs::read(path).ok())
        .map(|bytes| {
            let record: serde_json::Value =
                serde_json::from_slice(&bytes).expect("a custody record is JSON");
            let text = |name: &str| {
                record
                    .get(name)
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or_default()
                    .to_string()
            };
            (text("phase"), text("tool_call_id"))
        })
        .collect()
}

/// Each stored input of the session: its phase and how often it was staged
/// for a run.
async fn stored_inputs(
    process: &Process,
    session_id: &meerkat_core::SessionId,
) -> Vec<(InputLifecycleState, u32)> {
    process
        .runtime_store
        .load_input_states(&LogicalRuntimeId::for_session(session_id))
        .await
        .expect("the store serves the runtime")
        .iter()
        .filter_map(|row| match row {
            InputStateRow::Decoded(stored) => Some((stored.seed.phase, stored.seed.attempt_count)),
            _ => None,
        })
        .collect()
}

/// Let the command run to its end and wait, at most [`TURN_DEADLINE`], for
/// the answer of the input's waiter.
async fn finish_the_command(
    durable: &Durable,
    completion: meerkat_runtime::completion::CompletionHandle,
) -> Result<CompletionOutcome, CompletionWaitError> {
    release_the_command(durable);
    tokio::time::timeout(TURN_DEADLINE, completion.wait())
        .await
        .expect("the input's waiter is answered")
}

/// What a run that failed at a model call after its command ran must leave:
/// its waiter is told the failure, under `cause`; the command started once
/// and ran once; every request after the first carried the call, so the
/// model was never asked again from a transcript without it; the input was
/// staged once and is consumed with the failed run; the committed
/// transcript keeps the prompt, the call and its result; and process
/// custody holds no record of the call's process past the run's terminal.
async fn assert_failed_without_a_second_start(
    process: &Process,
    durable: &Durable,
    session_id: &meerkat_core::SessionId,
    answer: &Result<CompletionOutcome, CompletionWaitError>,
    cause: meerkat_core::TurnTerminalCauseKind,
    requests: usize,
) {
    assert!(
        matches!(
            answer,
            Ok(CompletionOutcome::AbandonedWithError { error, .. })
                if error.kind == cause && error.terminal
        ),
        "the input's waiter is told the run's failure, {cause:?}: {answer:?}"
    );
    assert_eq!(
        (lines(durable, "starts"), lines(durable, "runs")),
        (1, 1),
        "the command that ran is neither started nor run again"
    );
    let received = durable.control.model_requests();
    assert_eq!(
        received.len(),
        requests,
        "the model is asked for the round, and then until the run fails"
    );
    assert!(
        received
            .iter()
            .skip(1)
            .all(|request| request.to_string().contains(SHELL_ROUND)),
        "every request after the first carries the call that ran"
    );
    assert!(
        received
            .iter()
            .all(|request| !request.to_string().contains(ASKED_AGAIN)),
        "the model never answered with a second call of the command"
    );
    assert_eq!(
        stored_inputs(process, session_id).await,
        vec![(InputLifecycleState::Consumed, 1)],
        "the input was staged once and is consumed with the failed run"
    );
    assert_eq!(
        committed_rows_of(&process.service, session_id).await,
        vec![
            "user run it once".to_string(),
            "assistant tool use".to_string(),
            "tool results".to_string(),
        ],
        "the committed transcript keeps the prompt, the call and its result"
    );
    let released_by = tokio::time::Instant::now() + ANSWER_DEADLINE;
    while !custody_records(durable, session_id).is_empty()
        && tokio::time::Instant::now() < released_by
    {
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(
        custody_records(durable, session_id),
        Vec::new(),
        "custody keeps no record of the call's process past the run's terminal"
    );
}

/// The provider refuses the request that carries the command's result, with
/// an error the agent's loop does not retry. The run ends in a terminal
/// failure, its input consumed, and the transcript keeps the call and its
/// result: nothing begins the prompt again, so the command is not started
/// again.
#[tokio::test]
async fn a_command_that_ran_is_not_started_again_when_the_provider_refuses_the_next_request() {
    let durable = Durable::new();
    offer_the_command(&durable);
    let process = Process::open(
        &durable,
        AcquireMode::Exclusive,
        vec![
            ModelStep::Shell(SHELL_ROUND),
            ModelStep::Refused,
            ModelStep::Shell(ASKED_AGAIN),
            ModelStep::Text,
        ],
    )
    .await;
    let (session_id, completion) = start_the_command(&process, &durable).await;
    let answer = finish_the_command(&durable, completion).await;
    assert_failed_without_a_second_start(
        &process,
        &durable,
        &session_id,
        &answer,
        meerkat_core::TurnTerminalCauseKind::LlmFailure,
        2,
    )
    .await;
}

/// The provider answers the request that carries the command's result as
/// overloaded until the agent's retries are spent. Every retry carries the
/// call and its result; the run then ends in a terminal failure, its input
/// consumed, and nothing begins the prompt again.
#[tokio::test]
async fn a_command_that_ran_is_not_started_again_when_the_retries_of_the_next_request_are_spent() {
    // One attempt and the default policy's retries, all of them overloaded.
    let attempts = 1 + usize::try_from(meerkat_core::retry::RetryPolicy::default().max_retries)
        .expect("the retry count fits");
    let mut script = vec![ModelStep::Shell(SHELL_ROUND)];
    script.extend(std::iter::repeat_n(ModelStep::Overloaded, attempts));
    script.extend([ModelStep::Shell(ASKED_AGAIN), ModelStep::Text]);
    let durable = Durable::new();
    offer_the_command(&durable);
    let process = Process::open(&durable, AcquireMode::Exclusive, script).await;
    let (session_id, completion) = start_the_command(&process, &durable).await;
    let answer = finish_the_command(&durable, completion).await;
    assert_failed_without_a_second_start(
        &process,
        &durable,
        &session_id,
        &answer,
        meerkat_core::TurnTerminalCauseKind::RetryExhausted,
        1 + attempts,
    )
    .await;
}

/// The store refuses, as invalid, every commit that carries a round from
/// the moment the command has started, so the commit that carries the
/// command's result never lands. The run is not failed and its prompt is
/// not begun again: the session's runtime must reload, the input's waiter
/// is told that the input stays admitted and runs once the runtime reloads,
/// the model is not asked again, and process custody keeps the record of
/// the command's process for the run's resumption.
#[tokio::test]
async fn a_command_whose_result_cannot_be_saved_is_held_for_a_reload_with_its_custody_record() {
    let durable = Durable::new();
    offer_the_command(&durable);
    let process = Process::open(
        &durable,
        AcquireMode::Exclusive,
        vec![
            ModelStep::Shell(SHELL_ROUND),
            ModelStep::Shell(ASKED_AGAIN),
            ModelStep::Text,
        ],
    )
    .await;
    let (session_id, completion) = start_the_command(&process, &durable).await;
    durable.control.refuse_round_commits();
    let answer = finish_the_command(&durable, completion).await;
    assert!(
        matches!(
            &answer,
            Err(CompletionWaitError::AuthorityUnavailable(reason))
                if reason.contains("must reload")
                    && reason.contains("the input stays durably admitted")
        ),
        "the waiter is told the runtime must reload and its input stays admitted: {answer:?}"
    );
    assert_eq!(
        (lines(&durable, "starts"), lines(&durable, "runs")),
        (1, 1),
        "the command that ran is neither started nor run again"
    );
    assert_eq!(
        durable.control.model_requests().len(),
        1,
        "the model is not asked again in this process"
    );
    assert!(
        !process.realm.poisoned_scopes().is_empty(),
        "the store refuses the session's runtime until its realm is reopened"
    );
    // The owner of the command's process marks its record once the call is
    // over, which the waiter's answer does not wait for.
    let kept = vec![("exited".to_string(), SHELL_ROUND.to_string())];
    let marked_by = tokio::time::Instant::now() + ANSWER_DEADLINE;
    while custody_records(&durable, &session_id) != kept && tokio::time::Instant::now() < marked_by
    {
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(
        custody_records(&durable, &session_id),
        kept,
        "custody keeps the record of the command's process: its run has no durable terminal"
    );
}
