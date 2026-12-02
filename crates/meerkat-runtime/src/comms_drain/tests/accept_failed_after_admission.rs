//! Deliveries whose accept command fails after their input stood admitted,
//! outside the durable queue claim: a volatile peer delivery, an untracked
//! supervisor member delivery and a directed turn. Each is answered by the
//! admission of its input, with the completion registered before the
//! failure, where its caller got the command's error alone before.
//!
//! These rows drive the accept each delivery makes and the function that
//! turns the command's end into the delivery's answer. The bridge command
//! handlers around them (the supervisor's authorization, the response send,
//! the watcher's own admission) are not run here.

use super::*;
use meerkat_core::lifecycle::core_executor::{CoreApplyOutput, CoreExecutor, CoreExecutorError};
use meerkat_core::lifecycle::run_primitive::{RunApplyBoundary, RunPrimitive};
use meerkat_core::lifecycle::run_receipt::RunBoundaryReceiptDraft;

use crate::completion::CompletionClass;
use crate::meerkat_machine::{AcceptCommandEnd, TestAcceptFaultAfterAdmission as AcceptFault};

const BOUND: Duration = Duration::from_secs(30);

/// An executor whose every run ends at once with no result.
struct EndingExecutor;

#[async_trait::async_trait]
impl CoreExecutor for EndingExecutor {
    async fn apply(
        &mut self,
        run_id: meerkat_core::lifecycle::RunId,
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
    let adapter = Arc::new(MeerkatMachine::ephemeral());
    let session_id = SessionId::new();
    adapter
        .register_session_with_executor(session_id.clone(), Box::new(EndingExecutor))
        .await
        .expect("register the session with its executor");
    (adapter, session_id)
}

fn delivery_input(text: &str) -> crate::Input {
    crate::Input::Prompt(crate::input::PromptInput::new(text, None))
}

/// The class of the completion a waiter reads once its input ends.
async fn completion_class(completion: crate::CompletionHandle) -> CompletionClass {
    tokio::time::timeout(BOUND, completion.wait())
        .await
        .expect("the admitted input ends and its waiter is answered within the bound")
        .expect("the waiter is answered with a completion, not a wait error")
        .class()
}

/// A volatile peer delivery whose accept fails after its input stood
/// admitted is answered with the admission's completion, which the drain
/// bridges; it got the accept's error before, and the delivery, which
/// keeps nothing to retry, ended with no completion.
#[tokio::test]
async fn a_volatile_delivery_whose_accept_fails_after_admission_answers_the_completion() {
    let (adapter, session_id) = machine_with_ending_executor().await;
    adapter.arm_test_accept_fault_after_admission(AcceptFault::Stage);
    let completion = match accept_routed_peer_ingress(
        &adapter,
        RoutedPeerIngressClaim::Volatile,
        &session_id,
        delivery_input("volatile work"),
        None,
        None,
    )
    .await
    {
        Ok(admission) => admission.completion,
        Err(error) => panic!(
            "an input that stood admitted answers its admission's completion, not the \
             accept's error: {error}"
        ),
    };
    let completion = completion.expect("the completion registered before the failure");
    assert_eq!(
        completion_class(completion).await,
        CompletionClass::CompletedWithoutResult
    );
}

/// Control: a volatile delivery whose accept admitted nothing still
/// answers the accept's error.
#[tokio::test]
async fn a_volatile_delivery_refused_before_admission_answers_the_error() {
    let adapter = Arc::new(MeerkatMachine::ephemeral());
    let unknown_session = SessionId::new();
    let result = accept_routed_peer_ingress(
        &adapter,
        RoutedPeerIngressClaim::Volatile,
        &unknown_session,
        delivery_input("volatile work"),
        None,
        None,
    )
    .await;
    assert!(
        matches!(result, Err(RoutedPeerIngressError::Kept(_))),
        "a session the machine does not hold admits nothing"
    );
}

/// An untracked supervisor member delivery whose accept fails after its
/// input stood admitted is answered accepted with the canonical input id,
/// like one whose accept ran to its end; the supervisor read "deliver
/// member input failed" before, for an input the session held.
#[tokio::test]
async fn a_member_delivery_whose_accept_fails_after_admission_is_answered_accepted() {
    let (adapter, session_id) = machine_with_ending_executor().await;
    adapter.arm_test_accept_fault_after_admission(AcceptFault::Stage);
    let end = adapter
        .accept_input_end_for_member_residency(&session_id, delivery_input("placed work"), None)
        .await;
    let (outcome, _completion) =
        match admission_of_accept_end(end, &session_id, "a supervisor member delivery") {
            Ok(admission) => admission,
            Err(error) => panic!(
                "an input that stood admitted is answered by its admission, not the accept's \
                 error: {error}"
            ),
        };
    let crate::accept::AcceptOutcome::Accepted {
        input_id: admitted, ..
    } = &outcome
    else {
        panic!("the delivery's input is a new admission: {outcome:?}");
    };
    let admitted = admitted.to_string();
    let answer = member_delivery_answer("payload-input".to_string(), outcome);
    assert_eq!(answer.input_id, "payload-input");
    assert_eq!(answer.canonical_input_id, Some(admitted));
    assert!(
        matches!(answer.outcome, BridgeDeliveryOutcome::Accepted),
        "the supervisor is answered accepted: {answer:?}"
    );
}

/// A directed turn whose accept fails after its input stood admitted is
/// admitted to its watcher with the admission's completion, which the
/// watcher waits on; the turn got the accept's error before.
#[tokio::test]
async fn a_directed_turn_whose_accept_fails_after_admission_keeps_its_completion_for_the_watcher() {
    let (adapter, session_id) = machine_with_ending_executor().await;
    adapter.arm_test_accept_fault_after_admission(AcceptFault::Stage);
    let end = adapter
        .accept_input_end_for_member_residency(&session_id, delivery_input("directed work"), None)
        .await;
    let (outcome, completion) = match directed_turn_admission_of(end, &session_id) {
        Ok(admission) => admission,
        Err(error) => panic!(
            "a turn the session holds is admitted to its watcher, not answered the accept's \
             error: {error}"
        ),
    };
    assert!(outcome.is_accepted(), "{outcome:?}");
    let completion = completion.expect("the completion the watcher waits on");
    assert_eq!(
        completion_class(completion).await,
        CompletionClass::CompletedWithoutResult
    );
}

/// The watcher reads a turn admitted with no completion as one the runtime
/// proved had already ended. An accept that failed at the read of the
/// admitted seed's terminality registered no completion and proved nothing
/// of the kind: the turn is answered an error, on the path on which
/// its durable Pending is retained for recovery, although its input stands
/// admitted.
#[tokio::test]
async fn a_directed_turn_whose_accept_fails_at_the_seed_read_is_not_admitted_as_ended() {
    let (adapter, session_id) = machine_with_ending_executor().await;
    adapter.arm_test_accept_fault_after_admission(AcceptFault::SeedTerminality);
    let end = adapter
        .accept_input_end_for_member_residency(&session_id, delivery_input("directed work"), None)
        .await;
    assert!(
        matches!(
            &end,
            AcceptCommandEnd::AdmittedThenFailed(failed) if failed.completion.is_none()
        ),
        "the input stands admitted with no completion: {end:?}"
    );
    assert!(
        directed_turn_admission_of(end, &session_id).is_err(),
        "a turn with no completion and no proof that it ended is not admitted to the watcher"
    );
}

/// The turn's arm reads three errors of an accept as a refusal that admitted
/// nothing, cancels the turn's durable Pending and answers the turn
/// rejected: a stale authority, a validation failure and a replay conflict.
/// A turn whose input stands admitted with no completion is answered an
/// error too, and the accept's own error can be one of the three (the
/// boundary cancel plan answers a stale authority after the admission). It
/// must never be read as that refusal: the session holds the turn's input.
#[tokio::test]
async fn a_directed_turn_admitted_with_no_completion_is_never_read_as_a_refusal() {
    let expected_member = BridgeMemberIncarnation {
        mob_id: "mob".to_string(),
        agent_identity: "worker".to_string(),
        host_id: "host".to_string(),
        binding_generation: 1,
        member_session_id: "session-g1".to_string(),
        generation: 1,
        fence_token: 11,
    };
    let errors_read_as_a_refusal = [
        crate::RuntimeDriverError::StaleAuthority {
            reason: "the runtime attachment was lost on the way to a boundary cancel".to_string(),
        },
        crate::RuntimeDriverError::ValidationFailed {
            reason: "a validation failure after the admission".to_string(),
        },
        crate::RuntimeDriverError::InputIdempotencyConflict {
            existing_id: meerkat_core::lifecycle::InputId::new(),
        },
    ];
    for error in errors_read_as_a_refusal {
        assert!(
            definite_no_effect_delivery_rejection(&error, None, &expected_member).is_some(),
            "control: the turn's arm reads {error} of an accept that admitted nothing as a \
             refusal with no effect"
        );
        let (adapter, session_id) = machine_with_ending_executor().await;
        adapter.arm_test_accept_fault_after_admission(AcceptFault::SeedTerminality);
        let end = adapter
            .accept_input_end_for_member_residency(
                &session_id,
                delivery_input("directed work"),
                None,
            )
            .await;
        let AcceptCommandEnd::AdmittedThenFailed(mut failed) = end else {
            panic!("the input stands admitted and its accept failed: {end:?}");
        };
        assert!(failed.completion.is_none(), "no completion was registered");
        let accept_error = error.to_string();
        failed.error = error;
        let answered = match directed_turn_admission_of(
            AcceptCommandEnd::AdmittedThenFailed(failed),
            &session_id,
        ) {
            Err(answered) => answered,
            Ok((outcome, _)) => panic!(
                "a turn admitted with no completion is not admitted to the watcher: {outcome:?}"
            ),
        };
        assert!(
            definite_no_effect_delivery_rejection(&answered, None, &expected_member).is_none(),
            "the error a turn admitted with no completion is answered is not one the turn's \
             arm reads as a refusal that admitted nothing: {answered}"
        );
        assert!(
            answered.to_string().contains(&accept_error),
            "the answered error carries the accept's own error: {answered}"
        );
    }
}
