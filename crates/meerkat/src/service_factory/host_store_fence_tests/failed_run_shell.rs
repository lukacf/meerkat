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
//!
//! One way is a failure that carries no terminal of the run's turn: a model
//! call whose authorization cannot be obtained. The runtime answers such a
//! failure by running the run's inputs again, and that stands for a run of
//! which nothing is committed. A run of which a round is committed is not
//! run again: the runtime settles it in the same process. The run's input
//! ends with the run, the run is closed as interrupted, with the call and
//! its result kept and a notice for the model, and the session keeps
//! serving: an input queued behind the run runs next.
//!
//! The last row is about the next start. The process ends with the run open
//! after its command ran, the next process's registration marks the run
//! resumable, and its host asks for the run's release to an ordinary
//! requeue. The release is refused and the run resumes from its tail, so the
//! command is not started again there either.

use super::unsettled_restart::{Durable, Process};
use super::*;

/// The call id of the run's first round, a call of Core's `shell` tool.
const SHELL_ROUND: &str = "shell-round-1";

/// The call id of the call the model asks for when it is asked again after
/// the failure.
const ASKED_AGAIN: &str = "shell-round-asked-again";

/// What every call id of these rows begins with: a request that carries it
/// shows the model a call of the command.
const ANY_CALL: &str = "shell-round-";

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

/// Queue the row's prompt for a new session of `process`: the session and
/// the input's waiter.
async fn queue_the_prompt(
    process: &Process,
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
    (session_id, completion.expect("a completion waiter"))
}

/// Queue the row's prompt for a new session of `process` and wait, at most
/// [`ANSWER_DEADLINE`], until its run's command has started and custody
/// holds the record of its process: the session and the input's waiter.
async fn start_the_command(
    process: &Process,
    durable: &Durable,
) -> (
    meerkat_core::SessionId,
    meerkat_runtime::completion::CompletionHandle,
) {
    let (session_id, completion) = queue_the_prompt(process).await;
    let started_by = tokio::time::Instant::now() + ANSWER_DEADLINE;
    while lines(durable, "starts") == 0 && tokio::time::Instant::now() < started_by {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(
        lines(durable, "starts"),
        1,
        "the run's first round started the command"
    );
    // The command waits for the row's word, so its process lives: custody
    // holds its record, which is what a later release removes.
    let held = vec![("spawned".to_string(), SHELL_ROUND.to_string())];
    while custody_records(durable, &session_id) != held && tokio::time::Instant::now() < started_by
    {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(
        custody_records(durable, &session_id),
        held,
        "custody holds the record of the call's process while the command runs"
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
    // The counts above were read when the waiter was answered. Read once
    // more, with the input consumed and custody released, they exclude a
    // start that came after the answer.
    assert_eq!(
        (lines(durable, "starts"), lines(durable, "runs")),
        (1, 1),
        "the command is neither started nor run again after the run's terminal either"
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

/// One stored input of the session: its phase, how often it was staged for a
/// run, and its terminal.
type StoredInput = (InputLifecycleState, u32, Option<InputTerminalOutcome>);

/// A stored input that was staged `attempts` times and ended with its failed
/// run: abandoned under the reason that says neither that it ran nor that it
/// did not.
fn ended_with_the_run(attempts: u32) -> StoredInput {
    (
        InputLifecycleState::Abandoned,
        attempts,
        Some(InputTerminalOutcome::Abandoned {
            reason: InputAbandonReason::ResumedRunFailed,
        }),
    )
}

/// A stored input that was staged `attempts` times and ran to its end.
fn consumed(attempts: u32) -> StoredInput {
    (
        InputLifecycleState::Consumed,
        attempts,
        Some(InputTerminalOutcome::Consumed),
    )
}

/// The session's stored inputs once each reads a terminal, waited for at
/// most [`ANSWER_DEADLINE`]: the last reading either way. An input the
/// runtime runs again reads no terminal until that run ends, so what a row
/// reads after this wait, it reads after any such run.
async fn settled_inputs(
    process: &Process,
    session_id: &meerkat_core::SessionId,
) -> Vec<StoredInput> {
    let settled_by = tokio::time::Instant::now() + ANSWER_DEADLINE;
    loop {
        let stored: Vec<StoredInput> = process
            .runtime_store
            .load_input_states(&LogicalRuntimeId::for_session(session_id))
            .await
            .expect("the store serves the runtime")
            .iter()
            .filter_map(|row| match row {
                InputStateRow::Decoded(stored) => Some((
                    stored.seed.phase,
                    stored.seed.attempt_count,
                    stored.seed.terminal_outcome.clone(),
                )),
                _ => None,
            })
            .collect();
        let settled =
            !stored.is_empty() && stored.iter().all(|(_, _, terminal)| terminal.is_some());
        if settled || tokio::time::Instant::now() >= settled_by {
            return stored;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

/// The bodies of the notices in the session's committed transcript, as
/// `process` loads it.
async fn committed_notices(process: &Process, session_id: &meerkat_core::SessionId) -> Vec<String> {
    process
        .service
        .load_authoritative_session(session_id)
        .await
        .expect("read the committed session")
        .expect("the session is committed")
        .messages()
        .iter()
        .filter_map(|message| match message {
            meerkat_core::Message::SystemNotice(notice) => notice.body.clone(),
            _ => None,
        })
        .collect()
}

/// The rows a run leaves that was closed as interrupted after its command
/// ran: the prompt, the call, its result and the notice.
fn closed_run_rows() -> Vec<String> {
    vec![
        "user run it once".to_string(),
        "assistant tool use".to_string(),
        "tool results".to_string(),
        "notice Generic".to_string(),
    ]
}

/// What a run must leave that failed, after its command ran, with a failure
/// that carries no terminal of its turn: the runtime settles it in the same
/// process. The command started once and ran once, read after everything the
/// runtime does for the failure. The run's waiter is told once, terminally,
/// that its run failed, with the cause. The run's input, staged once, ends
/// with the run, and each of the `queued_behind` inputs behind it runs once
/// and is consumed. The model was asked `requests` times, and never from a
/// transcript without the call. The store holds no provisional tail: the
/// committed transcript keeps the prompt, the call and its result, and one
/// notice says that the run was closed. Custody holds no record of the
/// call's process past the run's terminal. No reload is asked of the
/// session's runtime.
async fn assert_closed_in_the_process_with_its_round_kept(
    process: &Process,
    durable: &Durable,
    session_id: &meerkat_core::SessionId,
    answer: &Result<CompletionOutcome, CompletionWaitError>,
    requests: usize,
    queued_behind: usize,
) {
    use meerkat_runtime::SessionServiceRuntimeExt as _;
    let stored = settled_inputs(process, session_id).await;
    assert_eq!(
        (lines(durable, "starts"), lines(durable, "runs")),
        (1, 1),
        "the command that ran is neither started nor run again"
    );
    assert!(
        matches!(
            answer,
            Ok(CompletionOutcome::AbandonedWithError { reason, error })
                if error.kind == meerkat_core::TurnTerminalCauseKind::RuntimeApplyFailure
                    && error.terminal
                    && reason.contains("operation authorization unavailable")
        ),
        "the run's waiter is told once, terminally, that its run failed, with the cause: \
         {answer:?}"
    );
    let mut ended = vec![ended_with_the_run(1)];
    ended.extend(std::iter::repeat_n(consumed(1), queued_behind));
    assert_eq!(
        stored, ended,
        "the run's input was staged once and ends with the run, and each input behind it ran \
         once"
    );
    let received = durable.control.model_requests();
    assert_eq!(
        received.len(),
        requests,
        "the model is asked for the round, for what follows it, and once for each input behind \
         the run"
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
    let runtime_id = LogicalRuntimeId::for_session(session_id);
    let closed_by = tokio::time::Instant::now() + ANSWER_DEADLINE;
    while process
        .runtime_store
        .load_whole_blob_provisional_tail(&runtime_id)
        .await
        .expect("the store serves the runtime")
        .is_some()
        && tokio::time::Instant::now() < closed_by
    {
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(
        process
            .runtime_store
            .load_whole_blob_provisional_tail(&runtime_id)
            .await
            .expect("the store serves the runtime")
            .is_none(),
        "the run's tail is closed in this process"
    );
    let committed = committed_rows_of(&process.service, session_id).await;
    assert_eq!(
        committed[..closed_run_rows().len().min(committed.len())],
        closed_run_rows()[..],
        "the committed transcript keeps the prompt, the call and its result, and a notice \
         closes the run: {committed:?}"
    );
    assert_eq!(
        committed.len(),
        closed_run_rows().len() + 2 * queued_behind,
        "after the closed run the transcript holds each input behind it and its answer: \
         {committed:?}"
    );
    let notices = committed_notices(process, session_id).await;
    assert!(
        matches!(notices.as_slice(), [notice]
            if notice.contains("closed the run as InterruptedByRecovery")
                && notice.contains("did not requeue its input")),
        "one notice says that the run was closed as interrupted and its input not queued \
         again: {notices:?}"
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
    let reload = process
        .machine
        .durability_reload_required(session_id)
        .await
        .map(|required| format!("{} / {}", required.operation, required.reason));
    assert_eq!(reload, None, "no reload is asked of the session's runtime");
    assert!(
        matches!(
            process.machine.runtime_state(session_id).await,
            Ok(meerkat_runtime::RuntimeState::Attached | meerkat_runtime::RuntimeState::Idle)
        ),
        "the session's runtime keeps serving: {:?}",
        process.machine.runtime_state(session_id).await
    );
    assert_eq!(
        (lines(durable, "starts"), lines(durable, "runs")),
        (1, 1),
        "the command is neither started nor run again after the run's terminal either"
    );
}

/// A prompt admitted to `process` after the failed run was closed is
/// answered in the same process, and the model is shown the call that ran,
/// its result and the notice.
async fn assert_a_later_prompt_is_answered(
    process: &Process,
    durable: &Durable,
    session_id: &meerkat_core::SessionId,
) {
    let (_, completion) = process
        .machine
        .accept_input_with_completion(
            session_id,
            Input::Prompt(PromptInput::new("what did you run", None)),
        )
        .await
        .expect("the runtime accepts a prompt after the failed run");
    let later = tokio::time::timeout(
        TURN_DEADLINE,
        completion.expect("a completion waiter").wait(),
    )
    .await
    .expect("the later prompt's waiter is answered");
    assert!(
        matches!(later, Ok(CompletionOutcome::Completed(_))),
        "a prompt after the failed run is answered: {later:?}"
    );
    let shown = durable
        .control
        .model_requests()
        .last()
        .map(ToString::to_string)
        .unwrap_or_default();
    assert!(
        shown.contains(SHELL_ROUND) && shown.contains("InterruptedByRecovery"),
        "the model is shown the call that ran, its result and the notice"
    );
    assert_eq!(
        (lines(durable, "starts"), lines(durable, "runs")),
        (1, 1),
        "the command is neither started nor run again by the later prompt"
    );
}

/// The request that carries the command's result cannot be authorized, and
/// the run ends with that failure and no terminal of its turn. The round is
/// committed, so the run's input is not run again: the runtime settles the
/// run in the same process, with the round kept, and the session keeps
/// serving. A prompt after it is answered there, with the model shown the
/// call, its result and the notice, and the command still started once.
///
/// The next start, by another process that takes the store over, finds
/// nothing to close: the committed transcript is as the first process left
/// it, with its one notice, and a prompt is answered.
#[tokio::test]
async fn a_command_that_ran_is_not_started_again_when_the_next_request_cannot_be_authorized() {
    let durable = Durable::new();
    offer_the_command(&durable);
    let mut script = vec![ModelStep::Shell(SHELL_ROUND), ModelStep::Unauthorized];
    script.extend([ModelStep::ShellUnlessShown(ASKED_AGAIN, ANY_CALL); 4]);
    let process = Process::open(&durable, AcquireMode::Exclusive, script).await;
    let (session_id, completion) = start_the_command(&process, &durable).await;
    let answer = finish_the_command(&durable, completion).await;
    assert_closed_in_the_process_with_its_round_kept(
        &process,
        &durable,
        &session_id,
        &answer,
        2,
        0,
    )
    .await;
    assert_a_later_prompt_is_answered(&process, &durable, &session_id).await;
    let left = committed_rows_of(&process.service, &session_id).await;

    let restarted = Process::open(
        &durable,
        AcquireMode::Takeover,
        vec![ModelStep::ShellUnlessShown(ASKED_AGAIN, ANY_CALL); 4],
    )
    .await;
    let session = restarted
        .service
        .load_authoritative_session(&session_id)
        .await
        .expect("read the committed session")
        .expect("the session is committed");
    restarted.materialize(session).await;
    let (_, completion) = restarted
        .machine
        .accept_input_with_completion(
            &session_id,
            Input::Prompt(PromptInput::new("and what then", None)),
        )
        .await
        .expect("the restarted runtime accepts a prompt");
    let later = tokio::time::timeout(
        TURN_DEADLINE,
        completion.expect("a completion waiter").wait(),
    )
    .await
    .expect("the later prompt's waiter is answered");
    assert!(
        matches!(later, Ok(CompletionOutcome::Completed(_))),
        "a prompt after the next start is answered: {later:?}"
    );
    let after = committed_rows_of(&restarted.service, &session_id).await;
    assert_eq!(
        after[..left.len().min(after.len())],
        left[..],
        "the next start changes nothing of what the first process committed: {after:?}"
    );
    assert_eq!(
        after.len(),
        left.len() + 2,
        "the next start adds the new prompt and its answer, and no second close: {after:?}"
    );
    assert_eq!(
        committed_notices(&restarted, &session_id).await.len(),
        1,
        "the run was closed once"
    );
    assert_eq!(
        (lines(&durable, "starts"), lines(&durable, "runs")),
        (1, 1),
        "the command is neither started nor run again after the next start"
    );
}

/// Every request after the command's round fails the same way, and the
/// model would ask for the command again each time it is asked from a
/// transcript without the call. The first failure ends the run, so no later
/// request is made for it, and the command is started once.
#[tokio::test]
async fn a_command_that_ran_is_started_once_when_no_later_request_can_be_authorized() {
    let durable = Durable::new();
    offer_the_command(&durable);
    let mut script = vec![ModelStep::Shell(SHELL_ROUND)];
    for _ in 0..4 {
        script.extend([ModelStep::Unauthorized, ModelStep::Shell(ASKED_AGAIN)]);
    }
    let process = Process::open(&durable, AcquireMode::Exclusive, script).await;
    let (session_id, completion) = start_the_command(&process, &durable).await;
    let answer = finish_the_command(&durable, completion).await;
    assert_closed_in_the_process_with_its_round_kept(
        &process,
        &durable,
        &session_id,
        &answer,
        2,
        0,
    )
    .await;
}

/// Two more prompts are queued behind the run while its command runs: the
/// caller of one waits for its answer, the caller of the other does not.
/// When the run fails after its round, it is closed, and both run next, each
/// once, with the model shown the call and its result: the caller that waits
/// is answered, and the other input's end is in its stored row.
#[tokio::test]
async fn inputs_queued_behind_a_run_that_fails_after_its_command_ran_run_next() {
    let durable = Durable::new();
    offer_the_command(&durable);
    let mut script = vec![ModelStep::Shell(SHELL_ROUND), ModelStep::Unauthorized];
    script.extend([ModelStep::ShellUnlessShown(ASKED_AGAIN, ANY_CALL); 4]);
    let process = Process::open(&durable, AcquireMode::Exclusive, script).await;
    let (session_id, completion) = start_the_command(&process, &durable).await;
    let (_, waited_for) = process
        .machine
        .accept_input_with_completion(
            &session_id,
            Input::Prompt(PromptInput::new("and then say so", None)),
        )
        .await
        .expect("the runtime accepts a prompt behind the run");
    let (_, not_waited_for) = process
        .machine
        .accept_input_with_completion(
            &session_id,
            Input::Prompt(PromptInput::new("and note it", None)),
        )
        .await
        .expect("the runtime accepts a second prompt behind the run");
    drop(not_waited_for);
    let answer = finish_the_command(&durable, completion).await;
    let told = tokio::time::timeout(
        TURN_DEADLINE,
        waited_for.expect("a completion waiter").wait(),
    )
    .await
    .expect("the waiter of the input behind the run is answered");
    assert!(
        matches!(&told, Ok(CompletionOutcome::Completed(_))),
        "the caller that waits is answered: its input ran after the failed run: {told:?}"
    );
    assert_closed_in_the_process_with_its_round_kept(
        &process,
        &durable,
        &session_id,
        &answer,
        4,
        2,
    )
    .await;
    assert_a_later_prompt_is_answered(&process, &durable, &session_id).await;
}

/// The control: the same failure at the run's first request, when no round
/// of the run is committed. The runtime runs the input again, as before,
/// and it completes on its second attempt. What the input's waiter is told
/// at its first attempt is not this row's subject.
#[tokio::test]
async fn a_run_with_no_round_committed_is_run_again_when_its_request_cannot_be_authorized() {
    let durable = Durable::new();
    offer_the_command(&durable);
    let process = Process::open(
        &durable,
        AcquireMode::Exclusive,
        vec![ModelStep::Unauthorized, ModelStep::Text],
    )
    .await;
    let (session_id, completion) = queue_the_prompt(&process).await;
    let _first_attempt = tokio::time::timeout(TURN_DEADLINE, completion.wait())
        .await
        .expect("the input's waiter is answered");
    assert_eq!(
        settled_inputs(&process, &session_id).await,
        vec![consumed(2)],
        "the input is run again and is consumed by its second attempt"
    );
    assert_eq!(
        durable.control.model_requests().len(),
        2,
        "the model is asked once for each attempt"
    );
    assert_eq!(
        committed_rows_of(&process.service, &session_id).await,
        vec![
            "user run it once".to_string(),
            "assistant probed".to_string()
        ],
        "the committed transcript holds the prompt once and the second attempt's answer"
    );
    assert_eq!(
        (lines(&durable, "starts"), lines(&durable, "runs")),
        (0, 0),
        "no command was asked for"
    );
}

/// The same promise for a tool that is not a command: the row's `probe`
/// tool, whose dispatches the fixture counts, stands for any call with an
/// effect outside the session. Every request after its round fails, and the
/// model asks for the tool again whenever it is asked again. The call is
/// dispatched once, and the run's input ends with the run.
#[tokio::test]
async fn a_tool_call_that_ran_is_not_dispatched_again_when_the_next_request_cannot_be_authorized() {
    let durable = Durable::new();
    let mut script = Vec::new();
    for _ in 0..4 {
        script.extend([ModelStep::Tools, ModelStep::Unauthorized]);
    }
    let process = Process::open(&durable, AcquireMode::Exclusive, script).await;
    let (session_id, completion) = queue_the_prompt(&process).await;
    let answer = tokio::time::timeout(TURN_DEADLINE, completion.wait())
        .await
        .expect("the input's waiter is answered");
    let stored = settled_inputs(&process, &session_id).await;
    assert_eq!(
        process.tools.dispatched.load(Ordering::SeqCst),
        1,
        "the call that ran is not dispatched again"
    );
    assert!(
        matches!(
            &answer,
            Ok(CompletionOutcome::AbandonedWithError { reason, error })
                if error.kind == meerkat_core::TurnTerminalCauseKind::RuntimeApplyFailure
                    && error.terminal
                    && reason.contains("operation authorization unavailable")
        ),
        "the run's waiter is told once, terminally, that its run failed, with the cause: \
         {answer:?}"
    );
    assert_eq!(
        stored,
        vec![ended_with_the_run(1)],
        "the run's input was staged once and ends with the run"
    );
    assert_eq!(
        process.client.requests.load(Ordering::SeqCst),
        2,
        "the model is asked for the round and for what follows it, and not again"
    );
}

// ---------------------------------------------------------------------------
// A release of the run at the next start
//
// The process ends with the run open: the command ran, the round's second
// commit landed with its result, and the model was asked again. The next
// process's registration marks the run resumable. Its host may resume the
// run, settle it (`MeerkatMachine::settle_retained_run`) or ask for its
// release to an ordinary requeue (`MeerkatMachine::release_resumable_run`).
// A release discards the run's tail and returns its input to its lane, so
// the prompt would begin again from a transcript without the call.
// ---------------------------------------------------------------------------

/// The first process of a row whose process ends with its run open, on a
/// runtime of its own. The run's command runs to its end, the round's second
/// commit lands with the result, and the model is asked again and never
/// answers. The process reports its session then, and goes on until its
/// runtime is shut down.
async fn run_until_the_model_is_asked_again(
    durable: Arc<Durable>,
    report: tokio::sync::oneshot::Sender<meerkat_core::SessionId>,
) {
    let process = Process::open(
        &durable,
        AcquireMode::Exclusive,
        vec![ModelStep::Shell(SHELL_ROUND), ModelStep::Hold],
    )
    .await;
    let (session_id, _completion) = start_the_command(&process, &durable).await;
    release_the_command(&durable);
    let asked_by = tokio::time::Instant::now() + ANSWER_DEADLINE;
    while durable.control.model_requests().len() < 2 && tokio::time::Instant::now() < asked_by {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let _ = report.send(session_id);
    std::future::pending::<()>().await;
}

/// What is read when the host of the next start asks for the release of a
/// run whose command ran.
#[derive(Debug, PartialEq, Eq)]
struct ReleaseAskedAtTheNextStart {
    /// Whether the release was refused, with a text that says the run is
    /// not released.
    refused: bool,
    /// Whether the registration still marks the run once the release was
    /// asked, and whether the run's tail still stands in the store.
    still_marked: bool,
    tail_stands: bool,
    /// The session's stored inputs once an executor was attached and each
    /// reads a terminal.
    inputs: Vec<StoredInput>,
    /// How often the command was started, and how often it ran to its end.
    starts: usize,
    runs: usize,
    /// How many requests the next start's model received that carried no
    /// call of the command: the prompt, asked from a transcript without it.
    asked_without_the_call: usize,
    /// The committed transcript.
    committed: Vec<String>,
}

/// The host of the next start asks for the release of the run whose command
/// ran. The release is refused and releases nothing: the registration keeps
/// the run marked and the store keeps its tail, with the call and its
/// result. Once an executor is attached the run resumes from that tail: the
/// model is shown the call and its result, the command is neither started
/// nor run again, and the run's input, staged once, is consumed.
///
/// A release that was taken discarded the run's tail and returned its input
/// to its lane: the prompt began again from a transcript without the call,
/// the model asked for the command again, and it ran a second time.
#[tokio::test]
async fn a_command_that_ran_is_not_started_again_when_its_run_is_released_at_the_next_start() {
    let durable = Durable::new();
    offer_the_command(&durable);
    let first_runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .expect("the first process's runtime");
    let (report, reported) = tokio::sync::oneshot::channel();
    drop(first_runtime.spawn(run_until_the_model_is_asked_again(
        Arc::clone(&durable),
        report,
    )));
    let session_id = tokio::time::timeout(TURN_DEADLINE, reported)
        .await
        .expect("the first process reports")
        .expect("the first process sends its report");
    assert_eq!(
        durable.control.model_requests().len(),
        2,
        "the first process's model was asked again after the command's round"
    );
    assert_eq!(
        (lines(&durable, "starts"), lines(&durable, "runs")),
        (1, 1),
        "the first process's run started the command once, and it ran to its end"
    );
    // The process ends as a crash ends it: every task of it ends where it is.
    first_runtime.shutdown_background();

    let next = Process::open(
        &durable,
        AcquireMode::Takeover,
        vec![ModelStep::ShellUnlessShown(ASKED_AGAIN, ANY_CALL); 4],
    )
    .await;
    let runtime_id = LogicalRuntimeId::for_session(&session_id);
    // The next start's registration, with no executor yet: it marks the run.
    next.machine
        .prepare_bindings(session_id.clone())
        .await
        .expect("the next start registers the session");
    let run = next
        .machine
        .resumable_run_id(&session_id)
        .await
        .expect("the next start's registration marks the open run resumable");
    let released = next.machine.release_resumable_run(&session_id, &run).await;
    let still_marked = next.machine.resumable_run_id(&session_id).await.as_ref() == Some(&run);
    let tail_stands = next
        .runtime_store
        .load_whole_blob_provisional_tail(&runtime_id)
        .await
        .expect("the store serves the runtime")
        .is_some_and(|tail| tail.authority().run_id() == &run);
    // The host attaches an executor, as a surface does at a start.
    let session = next
        .service
        .load_authoritative_session(&session_id)
        .await
        .expect("read the committed session")
        .expect("the session is committed");
    next.materialize(session).await;
    let inputs = settled_inputs(&next, &session_id).await;
    let asked_without_the_call = durable
        .control
        .model_requests()
        .iter()
        .skip(2)
        .filter(|request| !request.to_string().contains(ANY_CALL))
        .count();
    assert_eq!(
        ReleaseAskedAtTheNextStart {
            refused: matches!(
                &released,
                Err(meerkat_runtime::RuntimeDriverError::Internal(text))
                    if text.contains("is not released")
            ),
            still_marked,
            tail_stands,
            inputs,
            starts: lines(&durable, "starts"),
            runs: lines(&durable, "runs"),
            asked_without_the_call,
            committed: committed_rows_of(&next.service, &session_id).await,
        },
        ReleaseAskedAtTheNextStart {
            refused: true,
            still_marked: true,
            tail_stands: true,
            inputs: vec![consumed(1)],
            starts: 1,
            runs: 1,
            asked_without_the_call: 0,
            committed: vec![
                "user run it once".to_string(),
                "assistant tool use".to_string(),
                "tool results".to_string(),
                "assistant probed".to_string(),
            ],
        },
        "the release is refused and releases nothing, and the run resumes from its tail with \
         the call and its result (the release answered {released:?})"
    );
}
