//! The accept command's end when a step after the admission write fails:
//! the admission and the completion registered for the input are answered
//! beside the error to a caller inside the crate, and the released accept
//! functions keep answering the error alone.

use super::*;
use std::time::Duration;

use meerkat_core::lifecycle::core_executor::{CoreApplyOutput, CoreExecutor, CoreExecutorError};
use meerkat_core::lifecycle::run_primitive::{RunApplyBoundary, RunPrimitive};
use meerkat_core::lifecycle::run_receipt::RunBoundaryReceiptDraft;

use crate::completion::CompletionClass;
use crate::identifiers::IdempotencyKey;

/// An executor whose every run ends at once with no result.
struct EndingExecutor;

#[async_trait::async_trait]
impl CoreExecutor for EndingExecutor {
    async fn apply(
        &mut self,
        run_id: RunId,
        primitive: RunPrimitive,
    ) -> Result<CoreApplyOutput, CoreExecutorError> {
        Ok(CoreApplyOutput::with_untyped_snapshot(
            RunBoundaryReceiptDraft {
                run_id,
                boundary: RunApplyBoundary::RunStart,
                contributing_input_ids: primitive.contributing_input_ids().to_vec(),
                conversation_digest: None,
                message_count: 0,
            },
            None,
            None,
        ))
    }

    async fn cancel_after_boundary(&mut self, _reason: String) -> Result<(), CoreExecutorError> {
        Ok(())
    }

    async fn stop_runtime_executor(&mut self, _reason: String) -> Result<(), CoreExecutorError> {
        Ok(())
    }
}

/// A machine with one session whose executor ends every run.
async fn machine_with_ending_executor() -> (Arc<MeerkatMachine>, SessionId) {
    let machine = Arc::new(MeerkatMachine::ephemeral());
    let session_id = SessionId::new();
    machine
        .prepare_bindings(session_id.clone())
        .await
        .expect("the session's bindings are prepared");
    machine
        .ensure_session_with_executor(session_id.clone(), Box::new(EndingExecutor))
        .await
        .expect("the executor is registered");
    (machine, session_id)
}

fn keyed_prompt(text: &str, key: &str) -> Input {
    let mut input = Input::Prompt(crate::input::PromptInput::new(text, None));
    input.header_mut().idempotency_key = Some(IdempotencyKey::new(key));
    input
}

fn accept_command(session_id: &SessionId, input: Input) -> MeerkatMachineCommand {
    MeerkatMachineCommand::AcceptWithCompletion {
        session_id: session_id.clone(),
        input,
        register_completion: true,
        replay_policy: crate::accept::InputReplayPolicy::KeyOnly,
        admission_requirement: crate::accept::AdmissionRequirement::Any,
        member_residency: MemberResidencyExpectation::Unfenced,
        expected_attachment: None,
        peer_message_marks: meerkat_core::comms::PeerMessageMarks::default(),
        operator_notice: None,
    }
}

fn arm(machine: &MeerkatMachine, fault: TestAcceptFaultAfterAdmission) {
    machine.arm_test_accept_fault_after_admission(fault);
}

/// The command's end for one new keyed prompt with `fault` armed.
async fn end_of_accept_failing_at(
    machine: &MeerkatMachine,
    session_id: &SessionId,
    key: &str,
    fault: TestAcceptFaultAfterAdmission,
) -> AcceptCommandEnd {
    arm(machine, fault);
    machine
        .accept_command_end(
            accept_command(session_id, keyed_prompt("work", key)),
            None,
            "test accept",
        )
        .await
}

/// The parts of an end that must be "admitted, then failed" for a new
/// admission.
fn admitted_then_failed(
    end: AcceptCommandEnd,
) -> (
    InputId,
    Option<crate::completion::CompletionHandle>,
    RuntimeDriverError,
) {
    match end {
        AcceptCommandEnd::AdmittedThenFailed(AdmittedThenFailed {
            outcome: AcceptOutcome::Accepted { input_id, .. },
            completion,
            error,
            stored_end: _,
        }) => (input_id, completion, error),
        other => panic!(
            "an input admitted before a later step failed must end admitted-then-failed with its admission: {other:?}"
        ),
    }
}

/// The class of the completion a waiter reads once its input ends.
async fn completion_class(completion: crate::completion::CompletionHandle) -> CompletionClass {
    tokio::time::timeout(Duration::from_secs(5), completion.wait())
        .await
        .expect("the admitted input ends and its waiter is answered")
        .expect("the waiter is answered with a completion, not a wait error")
        .class()
}

async fn assert_the_completion_is_answered_after_a_failure_at(
    fault: TestAcceptFaultAfterAdmission,
    expected_error: &str,
) {
    let (machine, session_id) = machine_with_ending_executor().await;
    let end = end_of_accept_failing_at(&machine, &session_id, "delivery-1", fault).await;
    let (input_id, completion, error) = admitted_then_failed(end);
    assert!(
        error.to_string().contains(expected_error),
        "the command's own error is answered beside the admission: {error}"
    );
    let stored = machine
        .input_state(&session_id, &input_id)
        .await
        .expect("the admitted input's row is read");
    assert!(stored.is_some(), "the input stands admitted");
    let completion =
        completion.expect("the completion registered before the failure is answered with it");
    assert_eq!(
        completion_class(completion).await,
        CompletionClass::CompletedWithoutResult,
        "the input's run ends and the completion says so"
    );
}

#[tokio::test]
async fn an_accept_failing_at_its_stage_answers_the_admission_and_the_completion() {
    assert_the_completion_is_answered_after_a_failure_at(
        TestAcceptFaultAfterAdmission::Stage,
        "stage failed after admission",
    )
    .await;
}

#[tokio::test]
async fn an_accept_failing_at_its_effect_facts_answers_the_admission_and_the_completion() {
    assert_the_completion_is_answered_after_a_failure_at(
        TestAcceptFaultAfterAdmission::EffectFacts,
        "emitted invalid runtime effect facts",
    )
    .await;
}

#[tokio::test]
async fn an_accept_failing_at_its_commit_answers_the_admission_and_the_completion() {
    assert_the_completion_is_answered_after_a_failure_at(
        TestAcceptFaultAfterAdmission::Commit,
        "effect dispatch failed after admission",
    )
    .await;
}

/// The read of the admitted seed's terminality comes before any completion
/// is registered. The command answers the admission and no completion:
/// whether the input can still end is what was not read.
#[tokio::test]
async fn an_accept_failing_at_the_seed_read_answers_the_admission_and_no_completion() {
    let (machine, session_id) = machine_with_ending_executor().await;
    let end = end_of_accept_failing_at(
        &machine,
        &session_id,
        "delivery-1",
        TestAcceptFaultAfterAdmission::SeedTerminality,
    )
    .await;
    let (input_id, completion, error) = admitted_then_failed(end);
    assert!(
        error
            .to_string()
            .contains("injected accept failure after admission"),
        "the seed read's error is answered beside the admission: {error}"
    );
    assert!(
        completion.is_none(),
        "no completion is registered for an input whose terminality was not read"
    );
    assert!(
        machine
            .input_state(&session_id, &input_id)
            .await
            .expect("the admitted input's row is read")
            .is_some(),
        "the input stands admitted"
    );
}

/// A second delivery under the key of an input admitted before is a
/// duplicate. When the read of the earlier seed's terminality fails, the
/// command answers that earlier admission and no completion.
#[tokio::test]
async fn a_duplicate_failing_at_the_seed_read_answers_the_earlier_admission() {
    let (machine, session_id) = machine_with_ending_executor().await;
    let first = machine
        .accept_command_end(
            accept_command(&session_id, keyed_prompt("work", "delivery-1")),
            None,
            "test accept",
        )
        .await;
    let first_id = match first {
        AcceptCommandEnd::Answered {
            outcome: AcceptOutcome::Accepted { input_id, .. },
            ..
        } => input_id,
        other => panic!("the first delivery is admitted: {other:?}"),
    };
    let second = end_of_accept_failing_at(
        &machine,
        &session_id,
        "delivery-1",
        TestAcceptFaultAfterAdmission::SeedTerminality,
    )
    .await;
    match second {
        AcceptCommandEnd::AdmittedThenFailed(AdmittedThenFailed {
            outcome: AcceptOutcome::Deduplicated { existing_id, .. },
            completion: None,
            ..
        }) => assert_eq!(existing_id, first_id),
        other => panic!(
            "a duplicate whose seed read failed must answer the earlier admission and no completion: {other:?}"
        ),
    }
}

/// Control: the released accept functions carry no completion beside an
/// error, so an input admitted before a later step failed still answers the
/// error alone there, and a later admission under its key answers the
/// duplicate.
#[tokio::test]
async fn a_released_accept_answers_the_error_alone_and_a_retry_by_key_the_duplicate() {
    let (machine, session_id) = machine_with_ending_executor().await;
    arm(&machine, TestAcceptFaultAfterAdmission::Stage);
    let error = machine
        .accept_input_with_completion(&session_id, keyed_prompt("work", "delivery-1"))
        .await
        .expect_err("the released accept answers the error of the failed step");
    assert!(
        error.to_string().contains("stage failed after admission"),
        "{error}"
    );
    let (retried, _completion) = machine
        .accept_input_with_completion(&session_id, keyed_prompt("work", "delivery-1"))
        .await
        .expect("a later admission under the same key is answered");
    assert!(
        retried.is_deduplicated(),
        "the first delivery stood admitted, so the retry is its duplicate: {retried:?}"
    );
}

/// Control: a command refused before its admission write admitted nothing
/// and ends `Failed`, with no admission and no completion.
#[tokio::test]
async fn an_accept_refused_before_its_admission_write_ends_failed() {
    let machine = Arc::new(MeerkatMachine::ephemeral());
    let unknown_session = SessionId::new();
    let end = machine
        .accept_command_end(
            accept_command(&unknown_session, keyed_prompt("work", "delivery-1")),
            None,
            "test accept",
        )
        .await;
    assert!(
        matches!(
            end,
            AcceptCommandEnd::Failed(RuntimeDriverError::NotReady { .. })
        ),
        "a session the machine does not hold admits nothing: {end:?}"
    );
}

/// The end of the accept of a new keyed prompt that ran to its end.
async fn accepted(
    machine: &MeerkatMachine,
    session_id: &SessionId,
    key: &str,
) -> (InputId, Option<crate::completion::CompletionHandle>) {
    match machine
        .accept_command_end(
            accept_command(session_id, keyed_prompt("work", key)),
            None,
            "test accept",
        )
        .await
    {
        AcceptCommandEnd::Answered {
            outcome: AcceptOutcome::Accepted { input_id, .. },
            completion,
            ..
        } => (input_id, completion),
        other => panic!("the delivery is admitted: {other:?}"),
    }
}

/// The end of a second delivery under `key`, which must be a duplicate
/// answered no completion and, until the machine is asked, no stored end.
async fn duplicate_answered_no_completion(
    machine: &MeerkatMachine,
    session_id: &SessionId,
    key: &str,
) -> AcceptCommandEnd {
    let end = machine
        .accept_command_end(
            accept_command(session_id, keyed_prompt("work", key)),
            None,
            "test accept",
        )
        .await;
    assert!(
        matches!(
            &end,
            AcceptCommandEnd::Answered {
                outcome: AcceptOutcome::Deduplicated { .. },
                completion: None,
                stored_end: None,
            }
        ),
        "a duplicate of an input that has ended is answered no completion, and no stored \
         end before the machine is asked: {end:?}"
    );
    end
}

/// Wait until every input the session admitted has ended.
async fn every_admitted_input_has_ended(machine: &MeerkatMachine, session_id: &SessionId) {
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            match machine.meerkat_machine_spine_snapshot(session_id).await {
                Some(snapshot) if snapshot.ledger.non_terminal_count == 0 => break,
                _ => tokio::time::sleep(Duration::from_millis(5)).await,
            }
        }
    })
    .await
    .expect("the admitted inputs end within the bound");
}

/// A duplicate of an input that has ended is answered no completion, since
/// nothing is left to wait for. Asked, the machine answers what it holds
/// for that input's end: the outcome its run answered.
#[tokio::test]
async fn a_duplicate_of_an_ended_input_reads_the_end_the_machine_holds() {
    let (machine, session_id) = machine_with_ending_executor().await;
    let (_, completion) = accepted(&machine, &session_id, "delivery-1").await;
    let completion = completion.expect("a new admission's completion");
    assert_eq!(
        completion_class(completion).await,
        CompletionClass::CompletedWithoutResult
    );
    every_admitted_input_has_ended(&machine, &session_id).await;

    let end = duplicate_answered_no_completion(&machine, &session_id, "delivery-1").await;
    let end = machine.read_stored_end_of_duplicate(&session_id, end).await;
    match end {
        AcceptCommandEnd::Answered {
            stored_end: Some(stored),
            completion: None,
            ..
        } => assert_eq!(stored.class(), CompletionClass::CompletedWithoutResult),
        other => panic!(
            "the end the machine holds for the ended input is read, and it is a value, not \
             a completion: {other:?}"
        ),
    }
}

/// A duplicate whose accept failed at the read of the earlier seed's
/// terminality is answered the earlier admission and no completion: whether
/// that input had ended is what was not read. Where it had, the machine
/// holds its end, and the same read answers it beside the error.
#[tokio::test]
async fn a_duplicate_failing_at_the_seed_read_reads_the_end_the_machine_holds() {
    let (machine, session_id) = machine_with_ending_executor().await;
    let (first_id, completion) = accepted(&machine, &session_id, "delivery-1").await;
    let completion = completion.expect("a new admission's completion");
    assert_eq!(
        completion_class(completion).await,
        CompletionClass::CompletedWithoutResult
    );
    every_admitted_input_has_ended(&machine, &session_id).await;

    let end = end_of_accept_failing_at(
        &machine,
        &session_id,
        "delivery-1",
        TestAcceptFaultAfterAdmission::SeedTerminality,
    )
    .await;
    let end = machine.read_stored_end_of_duplicate(&session_id, end).await;
    match end {
        AcceptCommandEnd::AdmittedThenFailed(AdmittedThenFailed {
            outcome: AcceptOutcome::Deduplicated { existing_id, .. },
            completion: None,
            stored_end: Some(stored),
            ..
        }) => {
            assert_eq!(existing_id, first_id);
            assert_eq!(stored.class(), CompletionClass::CompletedWithoutResult);
        }
        other => panic!(
            "the end the machine holds for the earlier input is read beside the error of the \
             seed read: {other:?}"
        ),
    }
}

/// Control: the released accept functions answer a duplicate of an ended
/// input with no completion, as documented, whatever the machine holds for
/// its end.
#[tokio::test]
async fn a_released_accept_of_a_duplicate_of_an_ended_input_answers_no_completion() {
    let (machine, session_id) = machine_with_ending_executor().await;
    let (_, completion) = accepted(&machine, &session_id, "delivery-1").await;
    let completion = completion.expect("a new admission's completion");
    completion_class(completion).await;
    every_admitted_input_has_ended(&machine, &session_id).await;

    let (outcome, completion) = machine
        .accept_input_with_completion(&session_id, keyed_prompt("work", "delivery-1"))
        .await
        .expect("the duplicate is answered");
    assert!(outcome.is_deduplicated(), "{outcome:?}");
    assert!(
        completion.is_none(),
        "no completion is answered for an input that has ended"
    );
}

/// An input cancelled while it waited never ran, and the machine still
/// holds an end for it: the termination it recorded. The duplicate reads
/// that end as it is stored; nothing is made of it.
#[tokio::test]
async fn a_duplicate_of_an_input_cancelled_while_it_waited_reads_the_stored_termination() {
    let machine = Arc::new(MeerkatMachine::ephemeral());
    let session_id = SessionId::new();
    machine
        .register_session(session_id.clone())
        .await
        .expect("a session with no executor: its inputs wait");
    let (input_id, _completion) = accepted(&machine, &session_id, "delivery-1").await;
    assert!(
        machine
            .cancel_input_if_present(&session_id, &input_id, "withdrawn")
            .await
            .expect("the waiting input is cancelled"),
        "the input was waiting and is cancelled"
    );

    let end = duplicate_answered_no_completion(&machine, &session_id, "delivery-1").await;
    let end = machine.read_stored_end_of_duplicate(&session_id, end).await;
    match end {
        AcceptCommandEnd::Answered {
            stored_end: Some(crate::completion::CompletionOutcome::RuntimeTerminated { reason, .. }),
            completion: None,
            ..
        } => assert_eq!(reason, "withdrawn"),
        other => panic!(
            "the termination the machine recorded for the cancelled input is read as it is \
             stored: {other:?}"
        ),
    }
}

/// A response-progress peer input under `key`. A later one in the same
/// supersession window coalesces it while it is still queued.
fn keyed_response_progress(label: &str, key: &str) -> Input {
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
            durability: crate::input::InputDurability::Durable,
            visibility: crate::input::InputVisibility::default(),
            idempotency_key: Some(IdempotencyKey::new(key)),
            supersession_key: Some(crate::identifiers::SupersessionKey::new("same-window")),
            correlation_id: None,
            requester: None,
        },
        convention: Some(crate::input::PeerConvention::ResponseProgress {
            request_id: format!("request-{label}"),
            phase: crate::input::ResponseProgressPhase::InProgress,
        }),
        content: format!("progress {label}").into(),
        payload: None,
        handling_mode: None,
        in_reply_to: None,
    })
}

/// Control: an input that was coalesced into a later one ended with no
/// receipt, so the machine holds no outcome for it. Nothing is guessed for
/// its duplicate: the end stays without a stored end.
#[tokio::test]
async fn a_duplicate_of_a_coalesced_input_reads_no_stored_end() {
    let machine = Arc::new(MeerkatMachine::ephemeral());
    let session_id = SessionId::new();
    machine
        .register_session(session_id.clone())
        .await
        .expect("a session with no executor: its inputs wait");
    for (label, key) in [("first", "delivery-1"), ("second", "delivery-2")] {
        let end = machine
            .accept_command_end(
                accept_command(&session_id, keyed_response_progress(label, key)),
                None,
                "test accept",
            )
            .await;
        assert!(
            matches!(
                &end,
                AcceptCommandEnd::Answered {
                    outcome: AcceptOutcome::Accepted { .. },
                    ..
                }
            ),
            "the {label} progress input is admitted: {end:?}"
        );
    }

    let end = machine
        .accept_command_end(
            accept_command(&session_id, keyed_response_progress("first", "delivery-1")),
            None,
            "test accept",
        )
        .await;
    match &end {
        AcceptCommandEnd::Answered {
            outcome: AcceptOutcome::Deduplicated { existing_seed, .. },
            completion: None,
            stored_end: None,
        } => assert!(
            matches!(
                existing_seed.terminal_outcome,
                Some(crate::input_state::InputTerminalOutcome::Coalesced { .. })
            ),
            "the first progress input was coalesced into the second: {existing_seed:?}"
        ),
        other => panic!("a duplicate of the coalesced input is answered no completion: {other:?}"),
    }
    let end = machine.read_stored_end_of_duplicate(&session_id, end).await;
    assert!(
        matches!(
            &end,
            AcceptCommandEnd::Answered {
                stored_end: None,
                completion: None,
                ..
            }
        ),
        "no outcome is held for an input that ended without a receipt, and none is made: {end:?}"
    );
}

/// Control: an end that is no duplicate is not asked for a stored end.
#[tokio::test]
async fn an_end_that_is_no_duplicate_is_returned_as_it_is() {
    let (machine, session_id) = machine_with_ending_executor().await;
    let end = machine
        .accept_command_end(
            accept_command(&session_id, keyed_prompt("work", "delivery-1")),
            None,
            "test accept",
        )
        .await;
    let end = machine.read_stored_end_of_duplicate(&session_id, end).await;
    assert!(
        matches!(
            &end,
            AcceptCommandEnd::Answered {
                outcome: AcceptOutcome::Accepted { .. },
                completion: Some(_),
                stored_end: None,
            }
        ),
        "{end:?}"
    );
}
