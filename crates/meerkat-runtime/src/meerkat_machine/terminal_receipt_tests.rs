//! Terminal-receipt read and wait over the runtime's own input lifecycle.
#![allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]

use super::*;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use chrono::Utc;
use meerkat_core::lifecycle::core_executor::{CoreApplyOutput, CoreExecutor, CoreExecutorError};
use meerkat_core::lifecycle::run_primitive::RunApplyBoundary;
use meerkat_core::lifecycle::run_primitive::RunPrimitive;
use meerkat_core::lifecycle::run_receipt::RunBoundaryReceiptDraft;

use crate::completion::{CompletionClass, CompletionOutcome};
use crate::input_state::InputTerminalOutcome;
use crate::terminal_status::{
    InputTerminalReceipt, InputTerminalReceiptObservation, InputTerminalReceiptRead,
    InputTerminalReceiptScope, InputTerminalReceiptSummary, InputTerminalReceiptWait,
    InteractionSelector, Sourced, TerminalWitnessSource,
};

const BOUND: Duration = Duration::from_secs(30);

/// Executor whose every apply waits for one permit, records its batch, and
/// answers with a real `RunResult` (or a scripted retryable failure).
struct GatedResultExecutor {
    session_id: SessionId,
    permits: Arc<crate::tokio::sync::Semaphore>,
    batches: Arc<std::sync::Mutex<Vec<(RunId, Vec<InputId>)>>>,
    calls: Arc<AtomicUsize>,
    failing_calls: Vec<usize>,
    /// Calls that end at an external callback boundary instead of a result.
    callback_calls: Vec<usize>,
}

/// Build the `RunResult` through serde so optional fields another change
/// adds to it keep their defaults here.
fn run_result(session_id: &SessionId, text: &str) -> meerkat_core::RunResult {
    serde_json::from_value(serde_json::json!({
        "text": text,
        "session_id": session_id,
        "usage": meerkat_core::Usage::default(),
        "turns": 1,
        "tool_calls": 0,
    }))
    .expect("minimal RunResult")
}

#[async_trait::async_trait]
impl CoreExecutor for GatedResultExecutor {
    async fn apply(
        &mut self,
        run_id: RunId,
        primitive: RunPrimitive,
    ) -> Result<CoreApplyOutput, CoreExecutorError> {
        let call = self.calls.fetch_add(1, Ordering::SeqCst) + 1;
        let contributors = primitive.contributing_input_ids().to_vec();
        self.batches
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push((run_id.clone(), contributors.clone()));
        self.permits
            .acquire()
            .await
            .map_err(|_| CoreExecutorError::Stopped)?
            .forget();
        if self.failing_calls.contains(&call) {
            return Err(CoreExecutorError::apply_failed_unknown(format!(
                "scripted failure {call}"
            )));
        }
        if self.callback_calls.contains(&call) {
            return Ok(CoreApplyOutput::with_callback_pending(
                RunBoundaryReceiptDraft {
                    run_id,
                    boundary: RunApplyBoundary::RunStart,
                    contributing_input_ids: contributors,
                    conversation_digest: None,
                    message_count: 0,
                },
                None,
                format!("callback-call-marker-{call}"),
                "external-tool-marker",
                serde_json::json!({ "argument": "callback-argument-marker" }),
            ));
        }
        Ok(CoreApplyOutput::with_run_result(
            RunBoundaryReceiptDraft {
                run_id,
                boundary: RunApplyBoundary::RunStart,
                contributing_input_ids: contributors,
                conversation_digest: None,
                message_count: 0,
            },
            None,
            run_result(&self.session_id, &format!("answer-{call}")),
        ))
    }

    async fn cancel_after_boundary(&mut self, _reason: String) -> Result<(), CoreExecutorError> {
        Ok(())
    }

    async fn stop_runtime_executor(&mut self, _reason: String) -> Result<(), CoreExecutorError> {
        Ok(())
    }
}

struct Harness {
    machine: Arc<MeerkatMachine>,
    session_id: SessionId,
    permits: Arc<crate::tokio::sync::Semaphore>,
    batches: Arc<std::sync::Mutex<Vec<(RunId, Vec<InputId>)>>>,
}

impl Harness {
    async fn new(machine: MeerkatMachine, failing_calls: Vec<usize>) -> Self {
        Self::scripted(machine, failing_calls, Vec::new()).await
    }

    /// A harness whose `callback_calls` end at an external callback boundary.
    async fn with_callbacks(machine: MeerkatMachine, callback_calls: Vec<usize>) -> Self {
        Self::scripted(machine, Vec::new(), callback_calls).await
    }

    async fn scripted(
        machine: MeerkatMachine,
        failing_calls: Vec<usize>,
        callback_calls: Vec<usize>,
    ) -> Self {
        let machine = Arc::new(machine);
        let session_id = SessionId::new();
        let permits = Arc::new(crate::tokio::sync::Semaphore::new(0));
        let batches = Arc::new(std::sync::Mutex::new(Vec::new()));
        machine
            .register_session_with_executor(
                session_id.clone(),
                Box::new(GatedResultExecutor {
                    session_id: session_id.clone(),
                    permits: Arc::clone(&permits),
                    batches: Arc::clone(&batches),
                    calls: Arc::new(AtomicUsize::new(0)),
                    failing_calls,
                    callback_calls,
                }),
            )
            .await
            .expect("register gated executor");
        Self {
            machine,
            session_id,
            permits,
            batches,
        }
    }

    fn batches(&self) -> Vec<(RunId, Vec<InputId>)> {
        self.batches
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    async fn wait_for_applies(&self, count: usize) {
        tokio::time::timeout(BOUND, async {
            while self.batches().len() < count {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .expect("executor apply starts");
    }

    async fn accept(&self, key: &str) -> InputId {
        let input = keyed_external_event(key);
        let input_id = input.id().clone();
        let outcome = <MeerkatMachine as SessionServiceRuntimeExt>::accept_input(
            &self.machine,
            &self.session_id,
            input,
        )
        .await
        .expect("accept keyed external event");
        assert!(outcome.is_accepted());
        input_id
    }

    async fn read(&self, selector: InteractionSelector) -> Sourced<InputTerminalReceiptRead> {
        self.machine
            .input_terminal_receipt(&self.session_id, selector)
            .await
            .expect("terminal receipt read")
            .expect("input is known")
    }

    async fn waiter_count(&self) -> usize {
        let completions = {
            let sessions = self.machine.sessions.read().await;
            sessions
                .get(&self.session_id)
                .expect("registered session")
                .completions
                .clone()
        };
        completions.lock().await.debug_waiter_count()
    }

    async fn wait_resolved(&self, input_id: &InputId) -> Sourced<InputTerminalReceiptRead> {
        match tokio::time::timeout(
            BOUND,
            self.machine
                .wait_input_terminal_receipt(&self.session_id, input_id),
        )
        .await
        .expect("receipt wait resolves")
        .expect("receipt wait succeeds")
        {
            Some(InputTerminalReceiptWait::Resolved(read)) => read,
            other => panic!("expected a resolved receipt, got {other:?}"),
        }
    }
}

fn keyed_external_event(key: &str) -> Input {
    Input::ExternalEvent(crate::input::ExternalEventInput {
        objective_id: None,
        header: crate::input::InputHeader {
            ingress_context: None,
            retained_resume: None,
            authority_association: None,
            id: InputId::new(),
            timestamp: Utc::now(),
            source: crate::input::InputOrigin::External {
                source_name: "terminal-receipt-test".into(),
            },
            durability: crate::input::InputDurability::Durable,
            visibility: crate::input::InputVisibility::default(),
            idempotency_key: Some(crate::identifiers::IdempotencyKey::new(key)),
            supersession_key: None,
            correlation_id: None,
            requester: None,
        },
        event_type: "terminal_receipt".into(),
        payload: serde_json::json!({ "key": key }),
        blocks: None,
        handling_mode: meerkat_core::types::HandlingMode::Queue,
        render_metadata: None,
    })
}

fn finalized(read: &InputTerminalReceiptRead) -> &crate::terminal_status::InputTerminalReceipt {
    match read {
        InputTerminalReceiptRead::Finalized(receipt) => receipt,
        other => panic!("expected a finalized receipt, got {other:?}"),
    }
}

fn completed_text(outcome: &CompletionOutcome) -> &str {
    match outcome {
        CompletionOutcome::Completed(result) => &result.text,
        other => panic!("expected a completed outcome, got {other:?}"),
    }
}

fn sorted(mut ids: Vec<InputId>) -> Vec<InputId> {
    ids.sort_by_key(|a| a.0);
    ids
}

/// The body-free observation of one input.
async fn observe(
    machine: &MeerkatMachine,
    session_id: &SessionId,
    selector: InteractionSelector,
) -> Sourced<InputTerminalReceiptObservation> {
    machine
        .input_terminal_receipt_observation(session_id, selector)
        .await
        .expect("terminal receipt observation")
        .expect("input is known")
}

fn summary(observation: &InputTerminalReceiptObservation) -> &InputTerminalReceiptSummary {
    match observation {
        InputTerminalReceiptObservation::Finalized(summary) => summary,
        other => panic!("expected a finalized observation, got {other:?}"),
    }
}

/// The summary carries exactly the receipt's identities, and the class of
/// its outcome.
fn assert_summarizes(summary: &InputTerminalReceiptSummary, receipt: &InputTerminalReceipt) {
    assert_eq!(summary.input_id(), receipt.input_id());
    assert_eq!(summary.terminal(), receipt.terminal());
    assert_eq!(summary.attempt_count(), receipt.attempt_count());
    assert_eq!(summary.scope(), receipt.scope());
    assert_eq!(summary.run_id(), receipt.run_id());
    assert_eq!(summary.owner_input_id(), receipt.owner_input_id());
    assert_eq!(summary.recipient_input_ids(), receipt.recipient_input_ids());
    assert_eq!(summary.class(), receipt.outcome().class());
}

/// Two queued inputs that one run consumes read the same run, the same
/// canonical recipient set and the same outcome, each under its own input id,
/// by both the id and the idempotency-key selector. A waiter armed before
/// the run stays pending while the run is gated, resolves after release, and
/// leaves no registration behind.
#[tokio::test]
async fn batched_inputs_share_one_run_receipt_and_waiters_resolve_after_release() {
    let harness = Harness::new(MeerkatMachine::ephemeral(), Vec::new()).await;
    let head = harness.accept("receipt-head").await;
    harness.wait_for_applies(1).await;
    let x = harness.accept("receipt-x").await;
    let y = harness.accept("receipt-y").await;

    let pending = harness.read(InteractionSelector::InputId(x.clone())).await;
    assert_eq!(pending.source, TerminalWitnessSource::LiveRuntime);
    match &pending.report {
        InputTerminalReceiptRead::Pending {
            input_id,
            terminal: None,
            ..
        } => assert_eq!(input_id, &x),
        other => panic!("queued input reads pending, got {other:?}"),
    }

    let baseline = harness.waiter_count().await;
    let machine = Arc::clone(&harness.machine);
    let session_id = harness.session_id.clone();
    let armed_x = x.clone();
    let waiter = tokio::spawn(async move {
        machine
            .wait_input_terminal_receipt(&session_id, &armed_x)
            .await
    });
    tokio::time::timeout(BOUND, async {
        while harness.waiter_count().await <= baseline {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("waiter registers while the input is pending");
    assert!(!waiter.is_finished(), "a gated input must not resolve");

    // A dropped waiter unregisters itself.
    let dropped = tokio::time::timeout(
        Duration::from_millis(50),
        harness
            .machine
            .wait_input_terminal_receipt(&harness.session_id, &y),
    )
    .await;
    assert!(dropped.is_err(), "pending wait must not resolve");
    assert_eq!(harness.waiter_count().await, baseline + 1);

    harness.permits.add_permits(2);
    let resolved = match tokio::time::timeout(BOUND, waiter)
        .await
        .expect("armed waiter resolves")
        .expect("waiter task joins")
        .expect("waiter succeeds")
    {
        Some(InputTerminalReceiptWait::Resolved(read)) => read,
        other => panic!("expected resolved, got {other:?}"),
    };
    assert_eq!(resolved.source, TerminalWitnessSource::LiveRuntime);

    let batches = harness.batches();
    assert_eq!(batches.len(), 2, "head run plus one batched run");
    assert_eq!(batches[0].1, vec![head.clone()]);
    assert_eq!(
        sorted(batches[1].1.clone()),
        sorted(vec![x.clone(), y.clone()]),
        "queued external events fold into one run"
    );
    let batch_run = batches[1].0.clone();
    let recipients = sorted(vec![x.clone(), y.clone()]);

    for (input_id, key) in [(&x, "receipt-x"), (&y, "receipt-y")] {
        for selector in [
            InteractionSelector::InputId(input_id.clone()),
            InteractionSelector::IdempotencyKey(key.to_string()),
        ] {
            let read = harness.read(selector).await;
            let receipt = finalized(&read.report);
            assert_eq!(receipt.input_id(), input_id);
            assert_eq!(receipt.terminal(), &InputTerminalOutcome::Consumed);
            assert_eq!(
                receipt.scope(),
                &InputTerminalReceiptScope::Run {
                    run_id: batch_run.clone()
                }
            );
            assert_eq!(receipt.run_id(), Some(&batch_run));
            assert_eq!(receipt.recipient_input_ids(), recipients.as_slice());
            assert_eq!(receipt.owner_input_id(), &recipients[0]);
            assert_eq!(completed_text(receipt.outcome()), "answer-2");
            assert_eq!(receipt.attempt_count(), 1);
        }
    }
    let armed = finalized(&resolved.report);
    assert_eq!(armed.input_id(), &x);
    assert_eq!(armed.recipient_input_ids(), recipients.as_slice());

    let head_read = harness
        .read(InteractionSelector::InputId(head.clone()))
        .await;
    let head_receipt = finalized(&head_read.report);
    assert_eq!(
        head_receipt.recipient_input_ids(),
        std::slice::from_ref(&head)
    );
    assert_eq!(completed_text(head_receipt.outcome()), "answer-1");

    // A wait on an already-resolved input returns at once.
    let again = harness.wait_resolved(&y).await;
    assert_eq!(finalized(&again.report).run_id(), Some(&batch_run));
    assert_eq!(harness.waiter_count().await, baseline);
}

/// A failed attempt the machine requeues is not the input's terminal: the
/// waiter re-arms and resolves only with the later run, carrying that run's
/// id and the second attempt.
#[tokio::test]
async fn requeued_attempt_does_not_resolve_the_wait() {
    let harness = Harness::new(MeerkatMachine::ephemeral(), vec![1]).await;
    let x = harness.accept("retry-x").await;
    let machine = Arc::clone(&harness.machine);
    let session_id = harness.session_id.clone();
    let armed = x.clone();
    let waiter = tokio::spawn(async move {
        machine
            .wait_input_terminal_receipt(&session_id, &armed)
            .await
    });
    harness.wait_for_applies(1).await;
    harness.permits.add_permits(1);
    // The machine requeues the failed attempt and stages the retry, which
    // parks on the next permit: the input is still owed a terminal.
    harness.wait_for_applies(2).await;
    let retry = harness.read(InteractionSelector::InputId(x.clone())).await;
    assert!(
        matches!(
            retry.report,
            InputTerminalReceiptRead::Pending {
                terminal: None,
                attempt_count: 2,
                ..
            }
        ),
        "retry is pending on its second attempt: {retry:?}"
    );
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert!(
        !waiter.is_finished(),
        "a requeued attempt must not resolve the terminal wait"
    );
    harness.permits.add_permits(1);
    let resolved = match tokio::time::timeout(BOUND, waiter)
        .await
        .expect("retry resolves the waiter")
        .expect("waiter joins")
        .expect("waiter succeeds")
    {
        Some(InputTerminalReceiptWait::Resolved(read)) => read,
        other => panic!("expected resolved, got {other:?}"),
    };
    let receipt = finalized(&resolved.report);
    let second_run = harness.batches()[1].0.clone();
    assert_eq!(receipt.run_id(), Some(&second_run));
    assert_eq!(receipt.attempt_count(), 2);
    assert_eq!(completed_text(receipt.outcome()), "answer-2");
}

/// Retiring a runtime with a queued input finalizes a runtime-termination
/// receipt: no run answered it.
#[tokio::test]
async fn retired_queued_input_reads_runtime_termination_receipt() {
    let machine = Arc::new(MeerkatMachine::ephemeral());
    let session_id = SessionId::new();
    machine
        .register_session(session_id.clone())
        .await
        .expect("register session");
    let input = keyed_external_event("retired-x");
    let x = input.id().clone();
    <MeerkatMachine as SessionServiceRuntimeExt>::accept_input(&machine, &session_id, input)
        .await
        .expect("accept");
    <MeerkatMachine as SessionServiceRuntimeExt>::retire_runtime(&machine, &session_id)
        .await
        .expect("retire abandons the queued input");
    let read =
        match tokio::time::timeout(BOUND, machine.wait_input_terminal_receipt(&session_id, &x))
            .await
            .expect("retired receipt wait resolves")
            .expect("wait succeeds")
        {
            Some(InputTerminalReceiptWait::Resolved(read)) => read,
            other => panic!("expected resolved, got {other:?}"),
        };
    let receipt = finalized(&read.report);
    assert_eq!(
        receipt.scope(),
        &InputTerminalReceiptScope::RuntimeTermination
    );
    assert_eq!(receipt.run_id(), None);
    assert!(matches!(
        receipt.terminal(),
        InputTerminalOutcome::Abandoned { .. }
    ));
    assert!(
        matches!(
            receipt.outcome(),
            CompletionOutcome::RuntimeTerminated { .. }
        ),
        "runtime termination carries its typed outcome: {:?}",
        receipt.outcome()
    );
}

/// A coalesced input never gets a receipt; the reader types it instead of
/// reporting a lost receipt.
#[tokio::test]
async fn coalesced_input_reads_terminal_without_receipt() {
    let machine = Arc::new(MeerkatMachine::ephemeral());
    let session_id = SessionId::new();
    machine
        .register_session(session_id.clone())
        .await
        .expect("register session");
    let first = response_progress("first");
    let first_id = first.id().clone();
    <MeerkatMachine as SessionServiceRuntimeExt>::accept_input(&machine, &session_id, first)
        .await
        .expect("accept first");
    let second = response_progress("second");
    let second_id = second.id().clone();
    <MeerkatMachine as SessionServiceRuntimeExt>::accept_input(&machine, &session_id, second)
        .await
        .expect("accept second");

    let read = machine
        .input_terminal_receipt(&session_id, InteractionSelector::InputId(first_id.clone()))
        .await
        .expect("read")
        .expect("known input");
    match &read.report {
        InputTerminalReceiptRead::TerminalWithoutReceipt {
            input_id, terminal, ..
        } => {
            assert_eq!(input_id, &first_id);
            assert_eq!(
                terminal,
                &InputTerminalOutcome::Coalesced {
                    aggregate_id: second_id
                }
            );
        }
        other => panic!("expected a receipt-less terminal, got {other:?}"),
    }
    // The exact completion reader gives the same verdict for the same row
    // through its typed error: terminal, no receipt, no public completion.
    let legacy = <MeerkatMachine as SessionServiceRuntimeExt>::input_terminal_completion(
        &machine,
        &session_id,
        &first_id,
    )
    .await;
    match legacy {
        Err(RuntimeDriverError::InputTerminalWithoutReceipt { input_id, terminal }) => {
            assert_eq!(input_id, first_id);
            assert!(matches!(terminal, InputTerminalOutcome::Coalesced { .. }));
        }
        other => panic!("both readers classify a coalesced row alike, got {other:?}"),
    }
    let waited = tokio::time::timeout(
        BOUND,
        machine.wait_input_terminal_receipt(&session_id, &first_id),
    )
    .await
    .expect("receipt-less terminal wait returns")
    .expect("wait succeeds");
    assert!(matches!(
        waited,
        Some(InputTerminalReceiptWait::Resolved(Sourced {
            report: InputTerminalReceiptRead::TerminalWithoutReceipt { .. },
            ..
        }))
    ));
}

/// Response-progress peer input: a second one with the same supersession key
/// coalesces the first while it is still queued.
fn response_progress(label: &str) -> Input {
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
            timestamp: Utc::now(),
            source: crate::input::InputOrigin::Peer {
                peer_id: "peer-1".into(),
                display_identity: None,
                runtime_id: None,
            },
            durability: crate::input::InputDurability::Durable,
            visibility: crate::input::InputVisibility::default(),
            idempotency_key: None,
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

async fn session_completions(
    machine: &MeerkatMachine,
    session_id: &SessionId,
) -> SharedCompletionRegistry {
    let sessions = machine.sessions.read().await;
    sessions
        .get(session_id)
        .expect("registered session")
        .completions
        .clone()
}

async fn registered_waiter_count(machine: &MeerkatMachine, session_id: &SessionId) -> usize {
    session_completions(machine, session_id)
        .await
        .lock()
        .await
        .debug_waiter_count()
}

async fn registered_observer_count(machine: &MeerkatMachine, session_id: &SessionId) -> usize {
    session_completions(machine, session_id)
        .await
        .lock()
        .await
        .debug_receipt_less_observer_count()
}

/// Bound for "the wait returned because the transition woke it", well below
/// any caller bound, so a waiter that is never woken fails the test.
const PROMPT: Duration = Duration::from_secs(5);

/// Coalescing terminalizes a queued input inside a later admission and
/// stages no receipt. A waiter armed on that input before the admission is
/// woken at the admission's commit and returns the receipt-less terminal at
/// once instead of sleeping until its caller's bound.
#[tokio::test]
async fn waiter_armed_before_coalescing_returns_promptly_with_terminal_without_receipt() {
    let machine = Arc::new(MeerkatMachine::ephemeral());
    let session_id = SessionId::new();
    machine
        .register_session(session_id.clone())
        .await
        .expect("register session");
    let first = response_progress("first");
    let first_id = first.id().clone();
    <MeerkatMachine as SessionServiceRuntimeExt>::accept_input(&machine, &session_id, first)
        .await
        .expect("accept first");

    let baseline = registered_waiter_count(&machine, &session_id).await;
    let waiter = {
        let machine = Arc::clone(&machine);
        let session_id = session_id.clone();
        let first_id = first_id.clone();
        tokio::spawn(async move {
            machine
                .wait_input_terminal_receipt(&session_id, &first_id)
                .await
        })
    };
    tokio::time::timeout(BOUND, async {
        while registered_waiter_count(&machine, &session_id).await <= baseline {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("waiter arms while the input is queued");
    assert!(!waiter.is_finished(), "a queued input must not resolve");

    let second = response_progress("second");
    let second_id = second.id().clone();
    <MeerkatMachine as SessionServiceRuntimeExt>::accept_input(&machine, &session_id, second)
        .await
        .expect("accept the coalescing input");

    let waited = tokio::time::timeout(PROMPT, waiter)
        .await
        .expect("coalescing wakes the armed waiter")
        .expect("waiter joins")
        .expect("wait succeeds");
    match waited {
        Some(InputTerminalReceiptWait::Resolved(Sourced {
            source: TerminalWitnessSource::LiveRuntime,
            report:
                InputTerminalReceiptRead::TerminalWithoutReceipt {
                    input_id, terminal, ..
                },
        })) => {
            assert_eq!(input_id, first_id);
            assert_eq!(
                terminal,
                InputTerminalOutcome::Coalesced {
                    aggregate_id: second_id
                }
            );
        }
        other => panic!("expected a live receipt-less terminal, got {other:?}"),
    }
    assert_eq!(
        registered_waiter_count(&machine, &session_id).await,
        baseline,
        "the woken waiter leaves no registration behind"
    );
    assert_eq!(
        registered_observer_count(&machine, &session_id).await,
        0,
        "the woken observer leaves no registration behind"
    );
}

/// Member-host boot revival silently cancels the interrupted predecessor's
/// inputs: `Abandoned { Cancelled }` with no receipt and no interaction
/// terminal. That is a machine transition, not a lost receipt, so the reader
/// types it, and a waiter armed before the revival returns it promptly.
#[tokio::test]
async fn boot_revival_abandonment_reads_terminal_without_receipt() {
    let machine = Arc::new(MeerkatMachine::ephemeral());
    let session_id = SessionId::new();
    machine
        .register_session(session_id.clone())
        .await
        .expect("register predecessor session");
    let input = keyed_external_event("revived-x");
    let x = input.id().clone();
    <MeerkatMachine as SessionServiceRuntimeExt>::accept_input(&machine, &session_id, input)
        .await
        .expect("queue the predecessor input");

    let baseline = registered_waiter_count(&machine, &session_id).await;
    let waiter = {
        let machine = Arc::clone(&machine);
        let session_id = session_id.clone();
        let x = x.clone();
        tokio::spawn(async move { machine.wait_input_terminal_receipt(&session_id, &x).await })
    };
    tokio::time::timeout(BOUND, async {
        while registered_waiter_count(&machine, &session_id).await <= baseline {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("waiter arms on the predecessor input");

    let permits = Arc::new(crate::tokio::sync::Semaphore::new(0));
    let batches = Arc::new(std::sync::Mutex::new(Vec::new()));
    let mut pending = match machine
        .ensure_session_with_executor_factory(session_id.clone(), {
            let session_id = session_id.clone();
            move |_| {
                Box::new(GatedResultExecutor {
                    session_id: session_id.clone(),
                    permits: Arc::clone(&permits),
                    batches: Arc::clone(&batches),
                    calls: Arc::new(AtomicUsize::new(0)),
                    failing_calls: Vec::new(),
                    callback_calls: Vec::new(),
                }) as Box<dyn CoreExecutor>
            }
        })
        .await
        .expect("prepare the replacement attachment")
    {
        EnsureRuntimeExecutorAttachment::Pending(pending) => pending,
        EnsureRuntimeExecutorAttachment::Existing(witness) => {
            panic!("replacement fixture unexpectedly found {witness:?}")
        }
    };
    let mut publication = pending
        .try_commit_with_retained_publication_lease_under_runtime_turn_finalization_boundary()
        .await
        .expect("retain the replacement publication boundary");
    assert_eq!(
        publication
            .abandon_recovered_predecessor_inputs()
            .await
            .expect("silently abandon the predecessor input"),
        1
    );

    let cancelled = InputTerminalOutcome::Abandoned {
        reason: crate::input_state::InputAbandonReason::Cancelled,
    };
    let waited = tokio::time::timeout(PROMPT, waiter)
        .await
        .expect("boot revival wakes the armed waiter")
        .expect("waiter joins")
        .expect("boot revival is not a lost receipt");
    match waited {
        Some(InputTerminalReceiptWait::Resolved(Sourced {
            report:
                InputTerminalReceiptRead::TerminalWithoutReceipt {
                    input_id, terminal, ..
                },
            ..
        })) => {
            assert_eq!(input_id, x);
            assert_eq!(terminal, cancelled);
        }
        other => panic!("expected a receipt-less terminal, got {other:?}"),
    }
    let read = machine
        .input_terminal_receipt(&session_id, InteractionSelector::InputId(x.clone()))
        .await
        .expect("boot revival abandonment reads")
        .expect("known input");
    assert!(
        matches!(
            &read.report,
            InputTerminalReceiptRead::TerminalWithoutReceipt { terminal, .. } if terminal == &cancelled
        ),
        "unexpected read {read:?}"
    );
    // The exact completion reader classifies the same row the same way.
    match <MeerkatMachine as SessionServiceRuntimeExt>::input_terminal_completion(
        &machine,
        &session_id,
        &x,
    )
    .await
    {
        Err(RuntimeDriverError::InputTerminalWithoutReceipt { input_id, terminal }) => {
            assert_eq!(input_id, x);
            assert_eq!(terminal, cancelled);
        }
        other => panic!("both readers classify boot revival alike, got {other:?}"),
    }

    let witness = publication
        .commit_with(|_| Ok(()))
        .await
        .expect("publish the replacement after predecessor abandonment");
    machine
        .unregister_executor_attachment_if_current(&witness)
        .await
        .expect("clean replacement attachment");
}

/// An unknown input reads the same through the read and the wait, whether
/// or not the session is registered: `Ok(None)` for a known session that
/// holds no such input, `NotReady` for an unregistered session on a
/// store-less machine, and `NotFound` for a never-admitted session on a
/// persistent machine. A pending durable row with no live registration
/// detaches instead of waiting.
#[tokio::test]
async fn unknown_input_reads_the_same_through_read_and_wait_with_or_without_registration() {
    async fn wait(
        machine: &MeerkatMachine,
        session_id: &SessionId,
        input_id: &InputId,
    ) -> Result<Option<InputTerminalReceiptWait>, RuntimeDriverError> {
        tokio::time::timeout(
            BOUND,
            machine.wait_input_terminal_receipt(session_id, input_id),
        )
        .await
        .expect("a wait with nothing to wait on returns at once")
    }
    async fn read(
        machine: &MeerkatMachine,
        session_id: &SessionId,
        input_id: &InputId,
    ) -> Result<Option<Sourced<InputTerminalReceiptRead>>, RuntimeDriverError> {
        machine
            .input_terminal_receipt(session_id, InteractionSelector::InputId(input_id.clone()))
            .await
    }

    // Store-less machine.
    let ephemeral = MeerkatMachine::ephemeral();
    let unregistered = SessionId::new();
    let unknown = InputId::new();
    assert!(matches!(
        read(&ephemeral, &unregistered, &unknown).await,
        Err(RuntimeDriverError::NotReady { .. })
    ));
    assert!(matches!(
        wait(&ephemeral, &unregistered, &unknown).await,
        Err(RuntimeDriverError::NotReady { .. })
    ));
    assert!(matches!(
        ephemeral.session_input_states(&unregistered).await,
        Err(RuntimeDriverError::NotReady { .. })
    ));
    let session_id = SessionId::new();
    ephemeral
        .register_session(session_id.clone())
        .await
        .expect("register session");
    let empty = ephemeral.session_input_states(&session_id).await.unwrap();
    assert_eq!(empty.source, TerminalWitnessSource::LiveRuntime);
    assert!(empty.report.is_empty());
    assert!(
        read(&ephemeral, &session_id, &unknown)
            .await
            .expect("read")
            .is_none()
    );
    assert!(
        wait(&ephemeral, &session_id, &unknown)
            .await
            .expect("wait")
            .is_none()
    );
    assert!(
        ephemeral
            .input_terminal_receipt(
                &session_id,
                InteractionSelector::IdempotencyKey("never-admitted".into())
            )
            .await
            .expect("key read")
            .is_none()
    );

    // Persistent machine: the same store read registered and unregistered.
    let store: Arc<dyn crate::store::RuntimeStore> =
        Arc::new(crate::store::InMemoryRuntimeStore::new());
    let attached =
        MeerkatMachine::persistent_without_blobs(Arc::clone(&store)).expect("persistent machine");
    let session_id = SessionId::new();
    attached
        .register_session(session_id.clone())
        .await
        .expect("register persistent session");
    let queued = keyed_external_event("queued-x");
    let queued_id = queued.id().clone();
    <MeerkatMachine as SessionServiceRuntimeExt>::accept_input(&attached, &session_id, queued)
        .await
        .expect("queue a durable input");
    let live_inputs = attached.session_input_states(&session_id).await.unwrap();
    assert_eq!(live_inputs.source, TerminalWitnessSource::LiveRuntime);
    assert_eq!(live_inputs.report.len(), 1);
    assert_eq!(live_inputs.report[0].state.input_id, queued_id);
    assert!(
        read(&attached, &session_id, &unknown)
            .await
            .expect("read")
            .is_none()
    );
    assert!(
        wait(&attached, &session_id, &unknown)
            .await
            .expect("wait")
            .is_none()
    );

    let detached =
        MeerkatMachine::persistent_without_blobs(Arc::clone(&store)).expect("persistent machine");
    // A durable observation does not claim that the still-attached owner has
    // stopped admitting or that its pending row is settled.
    let durable_inputs = detached.session_input_states(&session_id).await.unwrap();
    assert_eq!(durable_inputs.source, TerminalWitnessSource::DurableStore);
    assert_eq!(durable_inputs.report.len(), 1);
    assert_eq!(durable_inputs.report[0].state.input_id, queued_id);
    assert_eq!(
        durable_inputs.report[0].seed.phase,
        live_inputs.report[0].seed.phase
    );
    assert!(
        read(&detached, &session_id, &unknown)
            .await
            .expect("read")
            .is_none()
    );
    assert!(
        wait(&detached, &session_id, &unknown)
            .await
            .expect("wait")
            .is_none()
    );
    let never_admitted = SessionId::new();
    assert!(matches!(
        read(&detached, &never_admitted, &unknown).await,
        Err(RuntimeDriverError::NotFound { .. })
    ));
    assert!(matches!(
        wait(&detached, &never_admitted, &unknown).await,
        Err(RuntimeDriverError::NotFound { .. })
    ));
    assert!(matches!(
        detached.session_input_states(&never_admitted).await,
        Err(RuntimeDriverError::NotFound { .. })
    ));
    match wait(&detached, &session_id, &queued_id).await {
        Ok(Some(InputTerminalReceiptWait::Detached(Sourced {
            source: TerminalWitnessSource::DurableStore,
            report: InputTerminalReceiptRead::Pending { input_id, .. },
        }))) => assert_eq!(input_id, queued_id),
        other => panic!("a pending row with no live registration detaches, got {other:?}"),
    }
    let before_close = attached.session_input_states(&session_id).await.unwrap();
    assert_eq!(before_close.report.len(), 1);
    assert_eq!(before_close.report[0].state.input_id, queued_id);
    super::tests::unregister_until_terminal(&attached, &session_id)
        .await
        .unwrap();
    let closed_inputs = attached.session_input_states(&session_id).await.unwrap();
    assert_eq!(closed_inputs.source, TerminalWitnessSource::DurableStore);
    assert_eq!(closed_inputs.report.len(), 1);
    assert_eq!(closed_inputs.report[0].state.input_id, queued_id);
}

/// A finalized receipt survives restart: a fresh machine over the same store
/// reads it by key without registering the session, and it equals the read
/// the attached machine made before the restart.
#[cfg(all(not(target_arch = "wasm32"), feature = "sqlite-store"))]
#[tokio::test]
async fn finalized_receipt_is_read_from_the_store_after_restart() {
    let dir = tempfile::TempDir::new().expect("temp dir");
    let path = dir.path().join("runtime.sqlite3");
    let store = Arc::new(crate::store::SqliteRuntimeStore::new(path.clone()).expect("store"))
        as Arc<dyn crate::store::RuntimeStore>;
    let harness = Harness::new(
        MeerkatMachine::persistent(
            Arc::clone(&store),
            Arc::new(meerkat_store::MemoryBlobStore::new()),
        )
        .expect("persistent machine"),
        Vec::new(),
    )
    .await;
    let x = harness.accept("restart-x").await;
    harness.permits.add_permits(1);
    let live = harness.wait_resolved(&x).await;
    let live_receipt = finalized(&live.report).clone();
    assert_eq!(completed_text(live_receipt.outcome()), "answer-1");
    let live_inputs = harness
        .machine
        .session_input_states(&harness.session_id)
        .await
        .unwrap();
    assert_eq!(live_inputs.source, TerminalWitnessSource::LiveRuntime);
    assert_eq!(live_inputs.report.len(), 1);
    assert_eq!(live_inputs.report[0].state.input_id, x);
    let session_id = harness.session_id.clone();
    super::tests::unregister_until_terminal(&harness.machine, &session_id)
        .await
        .unwrap();
    drop(harness);
    drop(store);

    let restarted_store = Arc::new(crate::store::SqliteRuntimeStore::new(path).expect("reopen"))
        as Arc<dyn crate::store::RuntimeStore>;
    let restarted = MeerkatMachine::persistent(
        restarted_store,
        Arc::new(meerkat_store::MemoryBlobStore::new()),
    )
    .expect("persistent machine");
    let inputs = restarted.session_input_states(&session_id).await.unwrap();
    assert_eq!(inputs.source, TerminalWitnessSource::DurableStore);
    assert_eq!(inputs.report.len(), 1);
    assert_eq!(inputs.report[0].state.input_id, x);
    assert_eq!(
        inputs.report[0].seed.phase,
        live_inputs.report[0].seed.phase
    );
    let read = restarted
        .input_terminal_receipt(
            &session_id,
            InteractionSelector::IdempotencyKey("restart-x".into()),
        )
        .await
        .expect("durable read")
        .expect("durable input");
    assert_eq!(read.source, TerminalWitnessSource::DurableStore);
    let durable = finalized(&read.report);
    assert_eq!(durable.input_id(), &x);
    assert_eq!(durable.run_id(), live_receipt.run_id());
    assert_eq!(
        durable.recipient_input_ids(),
        live_receipt.recipient_input_ids()
    );
    assert_eq!(durable.terminal(), live_receipt.terminal());
    assert_eq!(completed_text(durable.outcome()), "answer-1");

    let waited = restarted
        .wait_input_terminal_receipt(&session_id, &x)
        .await
        .expect("unregistered wait");
    match waited {
        Some(InputTerminalReceiptWait::Resolved(read)) => {
            assert_eq!(read.source, TerminalWitnessSource::DurableStore);
            assert_eq!(finalized(&read.report).run_id(), live_receipt.run_id());
        }
        other => panic!("expected a resolved durable receipt, got {other:?}"),
    }
    assert!(
        restarted
            .input_terminal_receipt(
                &session_id,
                InteractionSelector::IdempotencyKey("restart-unknown".into())
            )
            .await
            .expect("unknown key read")
            .is_none()
    );
}

/// Even when a damaged durable row has a valid live counterpart, a complete
/// census must refuse rather than hide it or return only the other good row.
#[cfg(all(not(target_arch = "wasm32"), feature = "sqlite-store"))]
#[tokio::test]
async fn session_input_states_refuse_corrupt_rows_without_repair_or_registration() {
    let dir = tempfile::TempDir::new().unwrap();
    let path = dir.path().join("runtime.sqlite3");
    let store = Arc::new(crate::store::SqliteRuntimeStore::new(path.clone()).unwrap())
        as Arc<dyn crate::store::RuntimeStore>;
    let attached = MeerkatMachine::persistent_without_blobs(store.clone()).unwrap();
    let session_id = SessionId::new();
    attached.register_session(session_id.clone()).await.unwrap();
    let mut ids = Vec::new();
    for key in ["census-good", "census-corrupt"] {
        let input = keyed_external_event(key);
        ids.push(input.id().clone());
        let outcome = <MeerkatMachine as SessionServiceRuntimeExt>::accept_input(
            &attached,
            &session_id,
            input,
        )
        .await
        .unwrap();
        assert!(outcome.is_accepted());
    }
    let before = attached.session_input_states(&session_id).await.unwrap();
    assert_eq!(
        sorted(
            before
                .report
                .iter()
                .map(|row| row.state.input_id.clone())
                .collect()
        ),
        sorted(ids.clone())
    );
    let runtime_id = LogicalRuntimeId::for_session(&session_id);
    let connection = rusqlite::Connection::open(path).unwrap();
    let damaged = b"{invalid input row";
    assert_eq!(
        connection
            .execute(
                "UPDATE runtime_input_states SET state_json=?3 WHERE runtime_id=?1 AND input_id=?2",
                rusqlite::params![
                    runtime_id.to_string(),
                    ids[1].to_string(),
                    damaged.as_slice()
                ],
            )
            .unwrap(),
        1
    );
    let detached = MeerkatMachine::persistent_without_blobs(store).unwrap();
    for machine in [&attached, &detached] {
        assert!(matches!(
            machine.session_input_states(&session_id).await,
            Err(RuntimeDriverError::Internal(_))
        ));
    }
    assert!(!detached.sessions.read().await.contains_key(&session_id));
    let retained: Vec<u8> = connection
        .query_row(
            "SELECT state_json FROM runtime_input_states WHERE runtime_id=?1 AND input_id=?2",
            rusqlite::params![runtime_id.to_string(), ids[1].to_string()],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(retained, damaged);
}

/// The body-free observation of each input carries exactly its receipt's
/// identities (the input, its terminal and attempts, the batch's scope,
/// owner and recipients) and its outcome's class, by id and by key; a queued
/// input is observed pending, and no result text is observed.
#[tokio::test]
async fn the_observation_carries_each_receipts_identities_and_its_outcomes_class() {
    let harness = Harness::new(MeerkatMachine::ephemeral(), Vec::new()).await;
    let head = harness.accept("observed-head").await;
    harness.wait_for_applies(1).await;
    let x = harness.accept("observed-x").await;
    let y = harness.accept("observed-y").await;

    let queued = observe(
        &harness.machine,
        &harness.session_id,
        InteractionSelector::InputId(x.clone()),
    )
    .await;
    match &queued.report {
        InputTerminalReceiptObservation::Pending {
            input_id,
            terminal: None,
            ..
        } => assert_eq!(input_id, &x),
        other => panic!("a queued input is observed pending, got {other:?}"),
    }
    assert!(!queued.report.is_resolved());

    harness.permits.add_permits(2);
    let mut summaries = Vec::new();
    for input in [&head, &x, &y] {
        let read = harness.wait_resolved(input).await;
        let receipt = finalized(&read.report);
        let observed = observe(
            &harness.machine,
            &harness.session_id,
            InteractionSelector::InputId(input.clone()),
        )
        .await;
        assert_eq!(observed.source, read.source);
        let summary = summary(&observed.report);
        assert_summarizes(summary, receipt);
        assert_eq!(summary.class(), CompletionClass::Completed);
        let text = format!("{observed:?}");
        assert!(!text.contains("answer-"), "no result text: {text}");
        summaries.push(summary.clone());
    }
    let (x_summary, y_summary) = (&summaries[1], &summaries[2]);
    assert_eq!(x_summary.run_id(), y_summary.run_id(), "one run's batch");
    assert_eq!(x_summary.owner_input_id(), y_summary.owner_input_id());
    assert_eq!(
        x_summary.recipient_input_ids(),
        sorted(vec![x.clone(), y.clone()]).as_slice()
    );
    assert_eq!(
        x_summary.recipient_input_ids(),
        y_summary.recipient_input_ids()
    );
    assert_ne!(
        summaries[0].run_id(),
        x_summary.run_id(),
        "the head ran alone"
    );

    let by_key = observe(
        &harness.machine,
        &harness.session_id,
        InteractionSelector::IdempotencyKey("observed-x".into()),
    )
    .await;
    assert_eq!(summary(&by_key.report), x_summary);
}

/// A run that ends at an external callback boundary finalizes its input's
/// receipt: the observation is finalized (not pending) with the callback
/// class (not completed), and carries none of the pending call.
#[tokio::test]
async fn a_callback_pending_receipt_is_observed_as_its_class_without_the_call() {
    let harness = Harness::with_callbacks(MeerkatMachine::ephemeral(), vec![1]).await;
    let x = harness.accept("callback-x").await;
    harness.wait_for_applies(1).await;
    let before = observe(
        &harness.machine,
        &harness.session_id,
        InteractionSelector::InputId(x.clone()),
    )
    .await;
    assert!(
        matches!(
            before.report,
            InputTerminalReceiptObservation::Pending { .. }
        ),
        "an input still in its run is observed pending: {before:?}"
    );

    harness.permits.add_permits(1);
    let read = harness.wait_resolved(&x).await;
    let receipt = finalized(&read.report);
    assert!(
        matches!(receipt.outcome(), CompletionOutcome::CallbackPending { .. }),
        "the run ended at its callback boundary: {:?}",
        receipt.outcome()
    );
    let observed = observe(
        &harness.machine,
        &harness.session_id,
        InteractionSelector::InputId(x.clone()),
    )
    .await;
    assert!(observed.report.is_resolved(), "finalized, not pending");
    let summary = summary(&observed.report);
    assert_summarizes(summary, receipt);
    assert_eq!(summary.class(), CompletionClass::CallbackPending);
    assert_ne!(summary.class(), CompletionClass::Completed);
    let text = format!("{observed:?}");
    for marker in [
        "callback-call-marker",
        "external-tool-marker",
        "callback-argument-marker",
    ] {
        assert!(!text.contains(marker), "{marker} left in {text}");
    }
}

/// A retired runtime's queued input is observed with its runtime-termination
/// scope and class; a coalesced input is observed exactly as the receipt
/// read reports its receipt-less terminal.
#[tokio::test]
async fn runtime_termination_and_receipt_less_terminals_are_observed_as_read() {
    let machine = Arc::new(MeerkatMachine::ephemeral());
    let session_id = SessionId::new();
    machine
        .register_session(session_id.clone())
        .await
        .expect("register session");
    let first = response_progress("observed-first");
    let first_id = first.id().clone();
    <MeerkatMachine as SessionServiceRuntimeExt>::accept_input(&machine, &session_id, first)
        .await
        .expect("accept first");
    let second = response_progress("observed-second");
    let second_id = second.id().clone();
    <MeerkatMachine as SessionServiceRuntimeExt>::accept_input(&machine, &session_id, second)
        .await
        .expect("accept second");
    let read = machine
        .input_terminal_receipt(&session_id, InteractionSelector::InputId(first_id.clone()))
        .await
        .expect("read")
        .expect("known input");
    let observed = observe(
        &machine,
        &session_id,
        InteractionSelector::InputId(first_id.clone()),
    )
    .await;
    match (&read.report, &observed.report) {
        (
            InputTerminalReceiptRead::TerminalWithoutReceipt {
                input_id,
                terminal,
                last_run_id,
                attempt_count,
            },
            InputTerminalReceiptObservation::TerminalWithoutReceipt {
                input_id: observed_input,
                terminal: observed_terminal,
                last_run_id: observed_run,
                attempt_count: observed_attempts,
            },
        ) => {
            assert_eq!(observed_input, input_id);
            assert_eq!(observed_terminal, terminal);
            assert_eq!(observed_run, last_run_id);
            assert_eq!(observed_attempts, attempt_count);
            assert_eq!(
                observed_terminal,
                &InputTerminalOutcome::Coalesced {
                    aggregate_id: second_id
                }
            );
        }
        other => panic!("a coalesced input is observed as read, got {other:?}"),
    }

    let input = keyed_external_event("observed-retired");
    let retired = input.id().clone();
    <MeerkatMachine as SessionServiceRuntimeExt>::accept_input(&machine, &session_id, input)
        .await
        .expect("accept");
    <MeerkatMachine as SessionServiceRuntimeExt>::retire_runtime(&machine, &session_id)
        .await
        .expect("retire abandons the queued inputs");
    let read = match tokio::time::timeout(
        BOUND,
        machine.wait_input_terminal_receipt(&session_id, &retired),
    )
    .await
    .expect("retired receipt wait resolves")
    .expect("wait succeeds")
    {
        Some(InputTerminalReceiptWait::Resolved(read)) => read,
        other => panic!("expected resolved, got {other:?}"),
    };
    let receipt = finalized(&read.report);
    let observed = observe(
        &machine,
        &session_id,
        InteractionSelector::InputId(retired.clone()),
    )
    .await;
    let summary = summary(&observed.report);
    assert_summarizes(summary, receipt);
    assert_eq!(
        summary.scope(),
        &InputTerminalReceiptScope::RuntimeTermination
    );
    assert_eq!(summary.run_id(), None);
    assert_eq!(summary.class(), CompletionClass::RuntimeTerminated);
}

/// After a restart, a fresh machine over the same store observes from the
/// store exactly what the attached machine observed. A batch whose recipient
/// row is damaged or lost is refused by the observation exactly as the
/// receipt read refuses it: both readers share the batch load and its
/// validation, and neither answers from the owner row alone.
#[cfg(all(not(target_arch = "wasm32"), feature = "sqlite-store"))]
#[tokio::test]
async fn the_observation_survives_restart_and_refuses_a_broken_batch_as_the_receipt_does() {
    let dir = tempfile::TempDir::new().expect("temp dir");
    let path = dir.path().join("runtime.sqlite3");
    let store = Arc::new(crate::store::SqliteRuntimeStore::new(path.clone()).expect("store"))
        as Arc<dyn crate::store::RuntimeStore>;
    let harness = Harness::new(
        MeerkatMachine::persistent(
            Arc::clone(&store),
            Arc::new(meerkat_store::MemoryBlobStore::new()),
        )
        .expect("persistent machine"),
        Vec::new(),
    )
    .await;
    let _head = harness.accept("broken-head").await;
    harness.wait_for_applies(1).await;
    let x = harness.accept("broken-x").await;
    let y = harness.accept("broken-y").await;
    harness.permits.add_permits(2);
    harness.wait_resolved(&x).await;
    harness.wait_resolved(&y).await;
    let live = observe(
        &harness.machine,
        &harness.session_id,
        InteractionSelector::InputId(x.clone()),
    )
    .await;
    let live_summary = summary(&live.report).clone();
    assert_eq!(
        live_summary.recipient_input_ids(),
        sorted(vec![x.clone(), y.clone()]).as_slice()
    );
    let owner = live_summary.owner_input_id().clone();
    let other = live_summary
        .recipient_input_ids()
        .iter()
        .find(|recipient| **recipient != owner)
        .expect("a second recipient")
        .clone();
    let session_id = harness.session_id.clone();
    super::tests::unregister_until_terminal(&harness.machine, &session_id)
        .await
        .expect("unregister");
    drop(harness);
    drop(store);

    let restarted = MeerkatMachine::persistent(
        Arc::new(crate::store::SqliteRuntimeStore::new(path.clone()).expect("reopen"))
            as Arc<dyn crate::store::RuntimeStore>,
        Arc::new(meerkat_store::MemoryBlobStore::new()),
    )
    .expect("persistent machine");
    let durable = observe(
        &restarted,
        &session_id,
        InteractionSelector::InputId(x.clone()),
    )
    .await;
    assert_eq!(durable.source, TerminalWitnessSource::DurableStore);
    assert_eq!(summary(&durable.report), &live_summary);

    let both = async |restarted: &MeerkatMachine| {
        let selector = || InteractionSelector::InputId(owner.clone());
        (
            restarted
                .input_terminal_receipt_observation(&session_id, selector())
                .await
                .map(drop),
            restarted
                .input_terminal_receipt(&session_id, selector())
                .await
                .map(drop),
        )
    };
    let runtime_id = LogicalRuntimeId::for_session(&session_id);
    let connection = rusqlite::Connection::open(&path).expect("open the store file");
    let original: Vec<u8> = connection
        .query_row(
            "SELECT state_json FROM runtime_input_states WHERE runtime_id=?1 AND input_id=?2",
            rusqlite::params![runtime_id.to_string(), other.to_string()],
            |row| row.get(0),
        )
        .expect("the other recipient's row");
    assert_eq!(
        connection
            .execute(
                "UPDATE runtime_input_states SET state_json=?3 WHERE runtime_id=?1 AND input_id=?2",
                rusqlite::params![
                    runtime_id.to_string(),
                    other.to_string(),
                    b"{damaged recipient row".as_slice()
                ],
            )
            .expect("damage the recipient row"),
        1
    );
    match both(&restarted).await {
        (Err(RuntimeDriverError::Internal(observed)), Err(RuntimeDriverError::Internal(read))) => {
            assert_eq!(observed, read, "one batch load, one refusal");
        }
        other => panic!("a damaged recipient row is refused by both readers, got {other:?}"),
    }
    assert_eq!(
        connection
            .execute(
                "UPDATE runtime_input_states SET state_json=?3 WHERE runtime_id=?1 AND input_id=?2",
                rusqlite::params![runtime_id.to_string(), other.to_string(), original],
            )
            .expect("restore the recipient row"),
        1
    );
    assert_eq!(
        summary(
            &observe(
                &restarted,
                &session_id,
                InteractionSelector::InputId(owner.clone())
            )
            .await
            .report
        )
        .owner_input_id(),
        &owner,
        "the restored batch is observed again"
    );
    assert_eq!(
        connection
            .execute(
                "DELETE FROM runtime_input_states WHERE runtime_id=?1 AND input_id=?2",
                rusqlite::params![runtime_id.to_string(), other.to_string()],
            )
            .expect("lose the recipient row"),
        1
    );
    match both(&restarted).await {
        (
            Err(RuntimeDriverError::RecoveryCorruption { reason: observed }),
            Err(RuntimeDriverError::RecoveryCorruption { reason: read }),
        ) => {
            assert_eq!(observed, read, "one batch validation, one refusal");
            assert!(observed.contains(&other.to_string()), "{observed}");
        }
        other => panic!("a lost recipient row is refused by both readers, got {other:?}"),
    }
}

/// Executor whose apply answers at once with a `RunResult` that carries a
/// reasoning effort report, as a run that sent a request with a level does.
#[cfg(all(not(target_arch = "wasm32"), feature = "sqlite-store"))]
struct LevelReportExecutor {
    session_id: SessionId,
}

/// The run result of a turn that ran with a level, built through serde like
/// [`run_result`], with the report in its documented shape.
#[cfg(all(not(target_arch = "wasm32"), feature = "sqlite-store"))]
fn run_result_with_level_report(session_id: &SessionId, text: &str) -> meerkat_core::RunResult {
    serde_json::from_value(serde_json::json!({
        "text": text,
        "session_id": session_id,
        "usage": meerkat_core::Usage::default(),
        "turns": 1,
        "tool_calls": 0,
        "reasoning_effort": {
            "requested": "high",
            "sent": [{
                "level": "high",
                "provider": "openai",
                "model": "test-openai-default",
                "route": {"backend": "openai_api", "api": "responses"},
                "fields": ["reasoning.effort"],
                "facts": "catalog",
                "decided_by": "request",
                "requests": 1
            }]
        },
    }))
    .expect("RunResult with a level report")
}

#[cfg(all(not(target_arch = "wasm32"), feature = "sqlite-store"))]
#[async_trait::async_trait]
impl CoreExecutor for LevelReportExecutor {
    async fn apply(
        &mut self,
        run_id: RunId,
        primitive: RunPrimitive,
    ) -> Result<CoreApplyOutput, CoreExecutorError> {
        let contributors = primitive.contributing_input_ids().to_vec();
        Ok(CoreApplyOutput::with_run_result(
            RunBoundaryReceiptDraft {
                run_id,
                boundary: RunApplyBoundary::RunStart,
                contributing_input_ids: contributors,
                conversation_digest: None,
                message_count: 0,
            },
            None,
            run_result_with_level_report(&self.session_id, "answer-with-level"),
        ))
    }

    async fn cancel_after_boundary(&mut self, _reason: String) -> Result<(), CoreExecutorError> {
        Ok(())
    }

    async fn stop_runtime_executor(&mut self, _reason: String) -> Result<(), CoreExecutorError> {
        Ok(())
    }
}

/// Remove the level's report from every run result under `value`, the way a
/// decoder whose run result has no such member drops it: an object that has
/// a run result's own members loses its `reasoning_effort` key. Returns how
/// many reports were removed.
#[cfg(all(not(target_arch = "wasm32"), feature = "sqlite-store"))]
fn drop_level_reports(value: &mut serde_json::Value) -> usize {
    match value {
        serde_json::Value::Object(object) => {
            let is_run_result = ["text", "session_id", "usage", "turns", "tool_calls"]
                .iter()
                .all(|member| object.contains_key(*member));
            let mut dropped = 0;
            if is_run_result && object.remove("reasoning_effort").is_some() {
                dropped += 1;
            }
            dropped + object.values_mut().map(drop_level_reports).sum::<usize>()
        }
        serde_json::Value::Array(items) => items.iter_mut().map(drop_level_reports).sum(),
        _ => 0,
    }
}

/// A turn that ran with a reasoning effort level, finished and finalized,
/// leaves a stored input row whose run result holds the level's report. An
/// earlier release's run result has no member for the report: its decoder
/// drops the member, and its row check recomputes the row's digests from
/// what it decoded. So the stored row must verify without the report: with
/// the report removed the way that decoder drops it, the row decodes, passes
/// the row check, and a machine over the store reads the session's inputs
/// and the input's finalized receipt from it. The turn's own answer and the
/// stored row as written keep the report.
#[cfg(all(not(target_arch = "wasm32"), feature = "sqlite-store"))]
#[tokio::test]
async fn a_finished_level_turns_stored_row_verifies_without_its_report() {
    let dir = tempfile::TempDir::new().expect("temp dir");
    let path = dir.path().join("runtime.sqlite3");
    let store = Arc::new(crate::store::SqliteRuntimeStore::new(path.clone()).expect("store"))
        as Arc<dyn crate::store::RuntimeStore>;
    let machine = Arc::new(
        MeerkatMachine::persistent(
            Arc::clone(&store),
            Arc::new(meerkat_store::MemoryBlobStore::new()),
        )
        .expect("persistent machine"),
    );
    let session_id = SessionId::new();
    machine
        .register_session_with_executor(
            session_id.clone(),
            Box::new(LevelReportExecutor {
                session_id: session_id.clone(),
            }),
        )
        .await
        .expect("register the executor");
    let input = keyed_external_event("level-turn");
    let input_id = input.id().clone();
    let outcome =
        <MeerkatMachine as SessionServiceRuntimeExt>::accept_input(&machine, &session_id, input)
            .await
            .expect("accept the turn's input");
    assert!(outcome.is_accepted());
    let live = match tokio::time::timeout(
        BOUND,
        machine.wait_input_terminal_receipt(&session_id, &input_id),
    )
    .await
    .expect("the receipt wait resolves")
    .expect("the receipt wait succeeds")
    {
        Some(InputTerminalReceiptWait::Resolved(read)) => read,
        other => panic!("expected a resolved receipt, got {other:?}"),
    };
    match finalized(&live.report).outcome() {
        CompletionOutcome::Completed(result) => assert!(
            result.reasoning_effort.is_some(),
            "the turn's own answer keeps the level's report"
        ),
        other => panic!("expected a completed outcome, got {other:?}"),
    }
    super::tests::unregister_until_terminal(&machine, &session_id)
        .await
        .expect("unregister the session");
    drop(machine);
    drop(store);

    let runtime_id = LogicalRuntimeId::for_session(&session_id);
    let connection = rusqlite::Connection::open(&path).expect("open the store's file");
    let written: Vec<u8> = connection
        .query_row(
            "SELECT state_json FROM runtime_input_states WHERE runtime_id=?1 AND input_id=?2",
            rusqlite::params![runtime_id.to_string(), input_id.to_string()],
            |row| row.get(0),
        )
        .expect("the turn's stored input row");
    let mut row: serde_json::Value =
        serde_json::from_slice(&written).expect("the stored row is JSON");
    assert!(
        serde_json::from_value::<crate::input_state::StoredInputState>(row.clone()).is_ok(),
        "the row as written decodes"
    );
    let dropped = drop_level_reports(&mut row);
    assert!(
        dropped >= 1,
        "the stored row holds the level's report in its run result: {row}"
    );
    // What an earlier release's decoder sees, checked by this release's row
    // check: every other type under the outcome is the same in both.
    let decoded = serde_json::from_value::<crate::input_state::StoredInputState>(row.clone());
    assert!(
        decoded.is_ok(),
        "the stored row without its report decodes and passes the row check: {:?}",
        decoded.err().map(|error| error.to_string())
    );

    // The same through the store: the row as that decoder would read it.
    assert_eq!(
        connection
            .execute(
                "UPDATE runtime_input_states SET state_json=?3 WHERE runtime_id=?1 AND input_id=?2",
                rusqlite::params![
                    runtime_id.to_string(),
                    input_id.to_string(),
                    serde_json::to_vec(&row).expect("the row encodes")
                ],
            )
            .expect("write the row without its report"),
        1
    );
    drop(connection);
    let reopened = MeerkatMachine::persistent(
        Arc::new(crate::store::SqliteRuntimeStore::new(path).expect("reopen"))
            as Arc<dyn crate::store::RuntimeStore>,
        Arc::new(meerkat_store::MemoryBlobStore::new()),
    )
    .expect("persistent machine");
    let inputs = reopened
        .session_input_states(&session_id)
        .await
        .expect("every stored input of the session decodes");
    assert_eq!(inputs.source, TerminalWitnessSource::DurableStore);
    assert_eq!(inputs.report.len(), 1);
    let read = reopened
        .input_terminal_receipt(&session_id, InteractionSelector::InputId(input_id.clone()))
        .await
        .expect("the durable read of the input's receipt")
        .expect("the input is known");
    assert_eq!(
        completed_text(finalized(&read.report).outcome()),
        "answer-with-level"
    );
}
