//! A shell command that ran is not run again: the process custody class of
//! calls, on the fixture of the unsettled round commit.
//!
//! A real native agent with Core's `shell` tool runs a queued prompt over
//! the store checkpointer of a host store realm, under process custody. Its
//! one round asks for a call of `shell`. The round's first commit lands and
//! the command runs: it appends a line to `starts`, waits until the row lets
//! it go on, appends a line to `runs` and exits. The store then leaves one
//! commit of the runtime unsettled and applies nothing of it, so that the
//! round's result never reaches the store and the runtime's scope is
//! poisoned ([`LostSave`]): the round's commit that carries the call's
//! result, or the commit of the runtime's operations, which comes between
//! the command's end and that round's commit and is the save a call of
//! `shell` meets first. The run is still open in the store at its round's
//! first commit, and custody keeps the marker of the command's process,
//! which exited inside that run, until the run reaches a durable terminal.
//!
//! The run then resumes, and its round must answer the call as one whose
//! outcome is unknown, from that marker, without running the command again:
//! `starts` and `runs` hold one line each at the end.
//!
//! Custody's host incarnation is one per operating system process, and
//! these rows run in one process. So the restart of the first row is a
//! second runtime over the same store in the same incarnation: the marker
//! is read where a resumed run settles what its own process left, as in the
//! same-process row, and not where a later incarnation recovers an earlier
//! one's records. That path needs a second operating system process and has
//! its rows in `tests/tool_process_custody_restart.rs`. What the two rows
//! here set apart is the runtime's side: a new machine and a registration
//! built from the store, against the registration of the process whose save
//! was poisoned, loaded again in that process.

use super::unsettled_restart::{Durable, Process};
use super::*;

/// The call id of the run's one round, a call of Core's `shell` tool.
const SHELL_ROUND: &str = "shell-round-1";

/// What a resumed round answers a call whose process may have run.
const NOT_RUN_AGAIN: &str = "It was not run again; whether it took effect is unknown";

/// What custody answers a resumption of a run whose call a live owner
/// still runs.
const STILL_HELD: &str = "is still held by its owner in this host process";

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

/// Wait, at most [`ANSWER_DEADLINE`], until the command has started.
async fn wait_until_started(durable: &Durable) {
    let started_by = tokio::time::Instant::now() + ANSWER_DEADLINE;
    while lines(durable, "starts") == 0 && tokio::time::Instant::now() < started_by {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

/// The custody records of the session's tool processes as they are on
/// disk, by path: each record's bytes.
fn custody_records(
    durable: &Durable,
    session_id: &meerkat_core::SessionId,
) -> Vec<(std::path::PathBuf, Vec<u8>)> {
    let dir =
        crate::process_custody::custody_root(&durable.runtime_root()).join(session_id.to_string());
    let mut records: Vec<_> = std::fs::read_dir(dir)
        .map(|entries| {
            entries
                .filter_map(Result::ok)
                .map(|entry| entry.path())
                .filter(|path| {
                    path.extension().and_then(|extension| extension.to_str()) == Some("json")
                })
                .filter_map(|path| std::fs::read(&path).ok().map(|bytes| (path, bytes)))
                .collect()
        })
        .unwrap_or_default();
    records.sort();
    records
}

/// The session's one custody record: its phase, and the run it names.
fn the_custody_record(
    durable: &Durable,
    session_id: &meerkat_core::SessionId,
) -> (String, meerkat_core::lifecycle::RunId) {
    let records = custody_records(durable, session_id);
    assert_eq!(
        records.len(),
        1,
        "custody holds one record for the session's one call"
    );
    let record: serde_json::Value = records
        .first()
        .map(|(_, bytes)| serde_json::from_slice(bytes).expect("a custody record is JSON"))
        .expect("custody holds a record");
    let phase = record
        .get("phase")
        .and_then(serde_json::Value::as_str)
        .unwrap_or_default()
        .to_string();
    let run = serde_json::from_value(record.get("run_id").cloned().unwrap_or_default())
        .expect("the record names the run its process was spawned in");
    (phase, run)
}

/// The run that applied the session's one input, as the store holds it.
async fn applied_by(
    process: &Process,
    session_id: &meerkat_core::SessionId,
) -> Vec<meerkat_core::lifecycle::RunId> {
    process
        .runtime_store
        .load_input_states(&LogicalRuntimeId::for_session(session_id))
        .await
        .expect("the store serves the runtime")
        .iter()
        .filter_map(|row| match row {
            InputStateRow::Decoded(stored) => stored.seed.last_run_id.clone(),
            _ => None,
        })
        .collect()
}

/// Wait, at most [`TURN_DEADLINE`], until the session's one input reads
/// consumed in the process's store; the last reading either way.
async fn wait_until_consumed(
    process: &Process,
    session_id: &meerkat_core::SessionId,
) -> Option<Vec<Option<InputLifecycleState>>> {
    let started = tokio::time::Instant::now();
    loop {
        let phases = input_phases_in(process.runtime_store.as_ref(), session_id).await;
        if phases.as_deref() == Some([Some(InputLifecycleState::Consumed)].as_slice())
            || started.elapsed() >= TURN_DEADLINE
        {
            return phases;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

/// What the resumed run must leave, whichever way it resumed: its input is
/// consumed once, by the run that started the command; the command started
/// once and ran once; and the model was told that the call's outcome is
/// unknown.
async fn assert_resumed_without_a_second_run(
    process: &Process,
    durable: &Durable,
    session_id: &meerkat_core::SessionId,
    run: &meerkat_core::lifecycle::RunId,
) {
    let phases = wait_until_consumed(process, session_id).await;
    assert_eq!(
        phases,
        Some(vec![Some(InputLifecycleState::Consumed)]),
        "the resumed run completes, and its input is consumed once"
    );
    assert_eq!(
        (lines(durable, "starts"), lines(durable, "runs")),
        (1, 1),
        "the command that ran is neither started nor run again"
    );
    let requests = durable.control.model_requests();
    let last = requests.last().map(ToString::to_string).unwrap_or_default();
    assert!(
        last.contains(SHELL_ROUND) && last.contains(NOT_RUN_AGAIN),
        "the model is told the call's outcome is unknown ({} requests): {last}",
        requests.len()
    );
    assert_eq!(
        applied_by(process, session_id).await,
        vec![run.clone()],
        "the one input was applied by the run that started the command, under its own id"
    );
}

/// Queue the row's prompt for a new session of `process` and wait until its
/// run's command has started: the session and the input's waiter.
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
    wait_until_started(durable).await;
    (session_id, completion)
}

/// The image keeps this response out of the cursor. The command runs
/// first and the sibling must wait for the only dispatch permit.
pub(super) fn image_shell_response(
    control: &FenceControl,
    usage: meerkat_core::TurnUsage,
) -> meerkat_llm_core::LlmStream<'static> {
    use meerkat_core::AssistantBlock;
    let command = control.shell_command().expect("the row offers a command");
    let shell = |id: &str| AssistantBlock::ToolUse {
        id: id.to_string(),
        name: "shell".into(),
        args: serde_json::value::to_raw_value(&json!({"command": command, "timeout_secs": 60}))
            .expect("shell arguments"),
        meta: None,
    };
    Box::pin(stream::iter(vec![
        Ok(LlmEvent::AssistantOutput {
            blocks: vec![
                AssistantBlock::Image {
                    image_id: meerkat_core::AssistantImageId::new(uuid::Uuid::new_v4()),
                    blob_ref: meerkat_core::BlobRef {
                        blob_id: meerkat_core::BlobId::new("unstaged-image"),
                        media_type: "image/png".to_string(),
                    },
                    media_type: meerkat_core::MediaType::new("image/png"),
                    width: 8,
                    height: 8,
                    revised_prompt: meerkat_core::RevisedPromptDisposition::NotRequested,
                    meta: meerkat_core::ProviderImageMetadata::NotEmitted,
                },
                shell(SHELL_ROUND),
                shell("waiting-sibling"),
            ],
        }),
        Ok(LlmEvent::UsageUpdate { usage }),
        Ok(LlmEvent::Done {
            outcome: LlmDoneOutcome::success(meerkat_core::StopReason::ToolUse),
        }),
    ]))
}

/// The writer stops while the first shell still holds its permit. The
/// sibling reaches the closed dispatch fence and the run is suspended
/// without a tail. When the same run asks the model again, the first
/// call's exact key still belongs to the process that exited here.
#[tokio::test]
async fn a_fence_gap_before_the_first_image_round_commits_does_not_repeat_its_shell() {
    let durable = Durable::new();
    offer_the_command(&durable);
    let process = Process::open(
        &durable,
        AcquireMode::Exclusive,
        vec![
            ModelStep::ShellImageWithSibling,
            ModelStep::Shell(SHELL_ROUND),
            ModelStep::Text,
        ],
    )
    .await;
    let _ = durable.control.realm.set(Arc::downgrade(&process.realm));
    let (session_id, completion) = start_the_command(&process, &durable).await;
    assert_eq!(
        lines(&durable, "starts"),
        1,
        "the first shell owns the only permit"
    );
    let (phase, run) = the_custody_record(&durable, &session_id);
    assert_eq!(phase, "spawned");

    // Close the window before the first call releases its permit. The
    // next dispatch must wait even if the batch persists operations later.
    durable.control.fail_acquires.store(true, Ordering::SeqCst);
    durable
        .control
        .hang_next_renew
        .store(true, Ordering::SeqCst);
    durable.control.wait_until_stopped().await;
    release_the_command(&durable);
    assert!(
        durable.control.writer_stopped(),
        "the timed-out renew closed the window"
    );
    let answer = tokio::time::timeout(ANSWER_DEADLINE, completion.wait())
        .await
        .expect("the waiter observes suspension");
    assert!(
        matches!(answer, Err(CompletionWaitError::RequeuedAcrossStop { .. })),
        "the input stays pending during the gap: {answer:?}"
    );
    assert!(durable.control.writer_stopped());
    assert_eq!(
        tokio::time::timeout(
            ANSWER_DEADLINE,
            process.machine.resumable_run_id(&session_id)
        )
        .await
        .expect("read the suspended run id")
        .as_ref(),
        Some(&run)
    );
    assert!(
        tokio::time::timeout(
            ANSWER_DEADLINE,
            process
                .runtime_store
                .load_whole_blob_provisional_tail(&LogicalRuntimeId::for_session(&session_id)),
        )
        .await
        .expect("the provisional tail read answered")
        .expect("read the suspended run's tail")
        .is_none(),
        "the image prevented the first commit"
    );
    assert_eq!(durable.control.model_requests().len(), 1);
    assert_eq!(
        the_custody_record(&durable, &session_id),
        ("exited".to_string(), run.clone())
    );
    assert_eq!(
        (lines(&durable, "starts"), lines(&durable, "runs")),
        (1, 1),
        "the sibling never started"
    );

    durable.control.fail_acquires.store(false, Ordering::SeqCst);
    tokio::time::timeout(
        TURN_DEADLINE + ANSWER_DEADLINE,
        assert_resumed_without_a_second_run(&process, &durable, &session_id, &run),
    )
    .await
    .expect("the resumed run and its final store reads answered");
    assert_eq!(
        durable.control.model_requests().len(),
        3,
        "one regeneration and one final answer"
    );
}

/// Which of the runtime's commits the store leaves unsettled once the
/// command has ended, applying nothing of it. Either way the round's result
/// is not in the store, and the run stays open at its round's first commit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LostSave {
    /// The round's commit that carries the call's result. The runtime's
    /// operations, committed before it, land. The session is torn down and
    /// the waiter is told its input stays queued.
    TheRoundsResult,
    /// The runtime's operations, which it commits between the command's end
    /// and the round's commit. The scope is poisoned before that commit,
    /// which is then refused; the runtime stops serving the session and the
    /// waiter is told that it must be loaded again.
    TheOperations,
}

impl LostSave {
    /// The commit the store leaves unsettled.
    fn commit(self) -> CommitOf {
        match self {
            Self::TheRoundsResult => CommitOf::Round,
            Self::TheOperations => CommitOf::Operations,
        }
    }

    /// How the answer to the input's waiter begins, in `Debug` form.
    fn waiter_is_answered(self) -> &'static str {
        match self {
            Self::TheRoundsResult => "Err(RequeuedAcrossStop",
            Self::TheOperations => "Err(AuthorityUnavailable",
        }
    }
}

/// Let the command run to its end while the store leaves the commit `lost`
/// names unsettled, applying nothing of it: the waiter's answer, in `Debug`
/// form, when one came, and each poisoned scope.
async fn finish_the_command_and_lose_its_result(
    process: &Process,
    durable: &Durable,
    completion: meerkat_runtime::completion::CompletionHandle,
    lost: LostSave,
) -> (Option<String>, Vec<String>) {
    durable
        .control
        .unsettle_next_commit_of(lost.commit(), false);
    release_the_command(durable);
    let answer = tokio::time::timeout(ANSWER_DEADLINE, completion.wait())
        .await
        .ok()
        .map(|answer| format!("{answer:?}"));
    let poisoned_by = tokio::time::Instant::now() + ANSWER_DEADLINE;
    while process.realm.poisoned_scopes().is_empty() && tokio::time::Instant::now() < poisoned_by {
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let poisoned = process
        .realm
        .poisoned_scopes()
        .into_iter()
        .map(|scope| scope.id.to_string())
        .collect();
    (answer, poisoned)
}

/// What the first half of the resumption rows must leave: the command ran
/// once, the waiter was answered as the lost save answers it, the runtime's
/// scope alone is poisoned, and custody holds the marker of the command's
/// process for the run. Returns that run.
fn assert_ran_once_and_unsettled(
    durable: &Durable,
    session_id: &meerkat_core::SessionId,
    answer: Option<&str>,
    poisoned: &[String],
    lost: LostSave,
) -> meerkat_core::lifecycle::RunId {
    assert_eq!(
        (lines(durable, "starts"), lines(durable, "runs")),
        (1, 1),
        "the round's command ran once before its result was lost"
    );
    assert!(
        answer.is_some_and(|answer| answer.starts_with(lost.waiter_is_answered())),
        "the waiter is answered {} ({lost:?}): {answer:?}",
        lost.waiter_is_answered()
    );
    assert!(
        matches!(poisoned, [scope] if scope.starts_with("rt:")),
        "the runtime's scope alone is poisoned, by the unsettled batch: {poisoned:?}"
    );
    let (phase, run) = the_custody_record(durable, session_id);
    assert_eq!(
        phase, "exited",
        "custody keeps the marker of the command's process: its run has no durable terminal"
    );
    run
}

/// What the first process of the restart row did before it ended.
#[derive(Debug)]
struct RanOnce {
    session_id: meerkat_core::SessionId,
    /// The input's waiter's answer, in `Debug` form, when one came.
    answer: Option<String>,
    /// Each poisoned scope.
    poisoned: Vec<String>,
}

/// The first process of a restart row, on a runtime of its own: the run's
/// round commits, its command runs to its end, and the store leaves the
/// commit `lost` names unsettled and applies nothing of it. It reports once
/// the input's waiter is answered and the poison is in place, then lives on
/// until its runtime is shut down.
async fn command_then_unsettled(
    durable: Arc<Durable>,
    lost: LostSave,
    report: tokio::sync::oneshot::Sender<RanOnce>,
) {
    let process = Process::open(
        &durable,
        AcquireMode::Exclusive,
        vec![ModelStep::Shell(SHELL_ROUND)],
    )
    .await;
    let (session_id, completion) = start_the_command(&process, &durable).await;
    let (answer, poisoned) =
        finish_the_command_and_lose_its_result(&process, &durable, completion, lost).await;
    let _ = report.send(RanOnce {
        session_id,
        answer,
        poisoned,
    });
    std::future::pending::<()>().await;
}

/// The restart, for either lost save: the first process ends as a crash ends
/// it, the store answers again, and a second runtime over the same store
/// opens the session. Its registration resumes the run from the round's
/// first commit under the same run id. The call is answered as one whose
/// outcome is unknown, from the marker custody kept, and the command is not
/// run again; the model is told so and answers, and the input is consumed
/// once, by that run.
async fn not_run_again_at_the_restart(lost: LostSave) {
    let durable = Durable::new();
    offer_the_command(&durable);
    let first_runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .expect("the first process's runtime");
    let (report, reported) = tokio::sync::oneshot::channel();
    drop(first_runtime.spawn(command_then_unsettled(Arc::clone(&durable), lost, report)));
    let first = tokio::time::timeout(TURN_DEADLINE, reported)
        .await
        .expect("the first process reports")
        .expect("the first process sends its report");
    // The crash: every task of the first process ends where it is.
    first_runtime.shutdown_background();
    let run = assert_ran_once_and_unsettled(
        &durable,
        &first.session_id,
        first.answer.as_deref(),
        &first.poisoned,
        lost,
    );
    // The store answers again, and a restart opens the session.
    durable.control.settle_nothing();
    let second = Process::open(&durable, AcquireMode::Takeover, Vec::new()).await;
    let tail_run = second
        .runtime_store
        .load_whole_blob_provisional_tail(&LogicalRuntimeId::for_session(&first.session_id))
        .await
        .expect("the restart reads the run's tail")
        .map(|tail| tail.authority().run_id().clone());
    assert_eq!(
        tail_run.as_ref(),
        Some(&run),
        "the store holds the tail of the run that started the command, from its round's first \
         commit"
    );
    let session = second
        .service
        .load_authoritative_session(&first.session_id)
        .await
        .expect("read the committed session")
        .expect("the session is committed");
    second.materialize(session).await;
    assert_resumed_without_a_second_run(&second, &durable, &first.session_id, &run).await;
}

/// The restart after the round's result was lost: the store left the
/// round's commit that carries the call's result unsettled.
#[tokio::test]
async fn a_shell_command_that_ran_is_answered_uncertain_and_not_run_again_at_the_restart() {
    not_run_again_at_the_restart(LostSave::TheRoundsResult).await;
}

/// The restart after the runtime's operations were lost: the store left the
/// commit of the runtime's operations unsettled, which comes between the
/// command's end and the round's commit, so the round's commit was refused.
/// This is the save a call of `shell` meets first once it has ended.
#[tokio::test]
async fn a_shell_command_whose_runtime_lost_its_operations_is_not_run_again_at_the_restart() {
    not_run_again_at_the_restart(LostSave::TheOperations).await;
}

/// The step the same-process rows wait on: the session's registration is
/// loaded again in the process whose save was poisoned, once its writer has
/// its fence back. The process reads the committed session, which recovers
/// the runtime's scope. It reloads the registration, which has waited for a
/// reload since its own discard was refused while the scope was poisoned,
/// as the host that owns a registration does. And it materializes the
/// session, as a restart does. A materialization takes an existing
/// registration as it is, so without the reload it is refused.
async fn load_the_registration_again(process: &Process, session_id: &meerkat_core::SessionId) {
    let session = process
        .service
        .load_authoritative_session(session_id)
        .await
        .expect("the same process reads the committed session once its writer re-acquired")
        .expect("the session is committed");
    process.reload_a_waiting_registration(session_id).await;
    process.materialize(session).await;
}

/// The same, in one process, for either lost save. The writer is interrupted
/// until it stops, the store answers again and the writer re-acquires its
/// fence; the process then loads the session's registration again. The run
/// resumes from the round's first commit under the same run id, and what
/// the restart gives is what this gives: the call is answered as one whose
/// outcome is unknown, from the marker custody kept, the command is not run
/// again, and the input is consumed once, by that run.
///
/// What it guards is the registration that comes up in place of the one
/// whose save was poisoned. A resumed round reads its run's interrupted
/// calls from the evidence bound to the session's registration. That
/// evidence is bound two ways: an agent build under the runtime root binds
/// the session's custody, and a pending attachment that finds none bound
/// asks the machine's evidence source. The row's process has both, as the
/// runtime-backed service composes them. A registration that comes up with
/// no evidence bound fails the row either way: where the machine has no
/// source, the run is answered that it has no interrupted call and the
/// command runs again, so `starts` and `runs` hold a second line; where it
/// has one, the round is not dispatched and the input is never consumed.
async fn not_run_again_in_the_same_process(lost: LostSave) {
    let durable = Durable::new();
    offer_the_command(&durable);
    let process = Process::open(
        &durable,
        AcquireMode::Exclusive,
        vec![ModelStep::Shell(SHELL_ROUND)],
    )
    .await;
    let (session_id, completion) = start_the_command(&process, &durable).await;
    let (answer, poisoned) =
        finish_the_command_and_lose_its_result(&process, &durable, completion, lost).await;
    let run =
        assert_ran_once_and_unsettled(&durable, &session_id, answer.as_deref(), &poisoned, lost);
    // The writer is interrupted until it stops; the store answers again, and
    // the writer re-acquires.
    durable.control.fail_renews.store(true, Ordering::SeqCst);
    let stopped_by = tokio::time::Instant::now() + STOP_DEADLINE;
    while process.realm.lease_is_live() && tokio::time::Instant::now() < stopped_by {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(
        !process.realm.lease_is_live(),
        "the interrupted writer stopped"
    );
    durable.control.settle_nothing();
    durable.control.fail_renews.store(false, Ordering::SeqCst);
    let resumed_by = tokio::time::Instant::now() + STOP_DEADLINE;
    while !process.realm.lease_is_live() && tokio::time::Instant::now() < resumed_by {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(
        process.realm.lease_is_live() && process.realm.realm_poisoned().is_none(),
        "the writer re-acquired its fence and met no other writer: {:?}",
        process.realm.realm_poisoned()
    );
    assert_eq!(
        the_custody_record(&durable, &session_id),
        ("exited".to_string(), run.clone()),
        "the marker of the command's process is still there when the registration is loaded again"
    );
    load_the_registration_again(&process, &session_id).await;
    assert_resumed_without_a_second_run(&process, &durable, &session_id, &run).await;
}

/// The same process after the round's result was lost.
#[tokio::test]
async fn a_shell_command_that_ran_is_answered_uncertain_and_not_run_again_in_the_same_process() {
    not_run_again_in_the_same_process(LostSave::TheRoundsResult).await;
}

/// The same process after the runtime's operations were lost, the save a
/// call of `shell` meets first once it has ended.
#[tokio::test]
async fn a_shell_command_whose_runtime_lost_its_operations_is_not_run_again_in_the_same_process() {
    not_run_again_in_the_same_process(LostSave::TheOperations).await;
}

/// A resumption is refused while the run still executes in the process. The
/// command has started and waits; its process is held by the call that runs
/// it. Asked for the calls of that run as a run that resumes, the runtime
/// answers an error and settles nothing: the call's custody record is
/// byte for byte what it was, and the command is neither stopped nor
/// counted as run. Let go, the command runs to its end once, the call is
/// answered with its own result, and the run completes.
#[tokio::test]
async fn a_shell_command_still_running_refuses_the_resumption_of_its_run_and_settles_nothing() {
    let durable = Durable::new();
    offer_the_command(&durable);
    let process = Process::open(
        &durable,
        AcquireMode::Exclusive,
        vec![ModelStep::Shell(SHELL_ROUND)],
    )
    .await;
    let (session_id, completion) = start_the_command(&process, &durable).await;
    assert_eq!(
        (lines(&durable, "starts"), lines(&durable, "runs")),
        (1, 0),
        "the command has started and waits"
    );
    let before = custody_records(&durable, &session_id);
    let (phase, run) = the_custody_record(&durable, &session_id);
    assert_eq!(
        phase, "spawned",
        "custody holds the record of the running command's process"
    );
    let refused = process
        .machine
        .resumed_run_interrupted_tool_calls(&session_id, &run)
        .await
        .map(|calls| calls.len())
        .map_err(|error| error.to_string());
    assert!(
        refused
            .as_ref()
            .is_err_and(|error| error.contains(STILL_HELD)),
        "a run whose call still runs here does not resume: {refused:?}"
    );
    assert_eq!(
        custody_records(&durable, &session_id),
        before,
        "the refusal settles nothing: the call's record is what it was"
    );
    assert_eq!(
        (lines(&durable, "starts"), lines(&durable, "runs")),
        (1, 0),
        "the refusal neither stops the command nor counts it as run"
    );
    release_the_command(&durable);
    let answer = tokio::time::timeout(ANSWER_DEADLINE, completion.wait())
        .await
        .ok()
        .map(|answer| format!("{answer:?}"));
    assert!(
        answer
            .as_deref()
            .is_some_and(|answer| answer.starts_with("Ok(")),
        "the run completes: {answer:?}"
    );
    assert_eq!(
        (lines(&durable, "starts"), lines(&durable, "runs")),
        (1, 1),
        "the command ran to its end once"
    );
    let requests = durable.control.model_requests();
    let last = requests.last().map(ToString::to_string).unwrap_or_default();
    assert!(
        last.contains(SHELL_ROUND) && !last.contains(NOT_RUN_AGAIN),
        "the call is answered with its own result ({} requests): {last}",
        requests.len()
    );
}
