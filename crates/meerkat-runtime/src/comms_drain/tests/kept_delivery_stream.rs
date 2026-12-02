//! The reserved interaction stream of a delivery that is kept when its
//! admission failed.
//!
//! The drain takes a stream's sender out of the comms runtime when it routes
//! the delivery that carries the stream. When the admission then fails with
//! a mechanism error the delivery stays the queue's head, and the stream
//! must still end with what the run of the kept delivery answered.

use super::*;
use futures::StreamExt;
use meerkat_core::lifecycle::core_executor::{CoreApplyOutput, CoreExecutor, CoreExecutorError};
use meerkat_core::lifecycle::run_primitive::{RunApplyBoundary, RunPrimitive};
use meerkat_core::lifecycle::run_receipt::RunBoundaryReceiptDraft;

const BOUND: Duration = Duration::from_secs(30);

/// Executor that completes every run.
struct CompletingExecutor {
    session_id: SessionId,
}

#[async_trait::async_trait]
impl CoreExecutor for CompletingExecutor {
    async fn apply(
        &mut self,
        run_id: meerkat_core::lifecycle::RunId,
        primitive: RunPrimitive,
    ) -> Result<CoreApplyOutput, CoreExecutorError> {
        let result: meerkat_core::RunResult = serde_json::from_value(json!({
            "text": "noted",
            "session_id": self.session_id,
            "usage": meerkat_core::Usage::default(),
            "turns": 1,
            "tool_calls": 0,
        }))
        .expect("minimal RunResult");
        Ok(CoreApplyOutput::with_run_result(
            RunBoundaryReceiptDraft {
                run_id,
                boundary: RunApplyBoundary::RunStart,
                contributing_input_ids: primitive.contributing_input_ids().to_vec(),
                conversation_digest: None,
                message_count: 0,
            },
            None,
            result,
        ))
    }

    async fn cancel_after_boundary(&mut self, _reason: String) -> Result<(), CoreExecutorError> {
        Ok(())
    }

    async fn stop_runtime_executor(&mut self, _reason: String) -> Result<(), CoreExecutorError> {
        Ok(())
    }
}

fn completing_executor(session_id: &SessionId) -> Box<dyn CoreExecutor> {
    Box::new(CompletingExecutor {
        session_id: session_id.clone(),
    })
}

/// What the machine and the comms queue hold for the session's deliveries:
/// (inputs the runtime admitted, deliveries still queued, deliveries the
/// queue ended as accepted, deduplicated or rejected).
async fn admitted_queued_and_ended(
    adapter: &Arc<MeerkatMachine>,
    session_id: &SessionId,
    comms: &Arc<meerkat_comms::CommsRuntime>,
) -> (usize, usize, u64) {
    let admitted = adapter
        .meerkat_machine_spine_snapshot(session_id)
        .await
        .map_or(0, |snapshot| snapshot.ledger.input_count);
    let queue = CommsRuntime::peer_ingress_queue_snapshot(comms.as_ref())
        .await
        .expect("the comms runtime's queue snapshot");
    let ended = queue.terminal_outcomes.accepted
        + queue.terminal_outcomes.deduplicated
        + queue.terminal_outcomes.rejected;
    (admitted, queue.total_count, ended)
}

/// Drain the comms runtime's queue for the session until the drain exits.
async fn drain_until_it_exits(
    adapter: &Arc<MeerkatMachine>,
    session_id: &SessionId,
    comms: &Arc<meerkat_comms::CommsRuntime>,
) {
    let drain = spawn_authorized_test_comms_drain(
        adapter.clone(),
        session_id.clone(),
        comms.clone(),
        Duration::from_millis(50),
    )
    .await;
    tokio::time::timeout(BOUND, drain)
        .await
        .expect("the drain exits")
        .expect("the drain task does not panic");
}

/// Who owns the lifecycle of the stream a host input reserves.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum StreamOwner {
    /// The comms runtime holds no interaction stream handle: the stream is
    /// a channel only, and it ends when its channel closes.
    Transport,
    /// The comms runtime holds the session's interaction stream handle: the
    /// machine owns the stream's lifecycle, and a stream it abandons ends
    /// with a typed failure.
    Machine,
}

/// A host input reserves an interaction stream and the host holds the
/// stream's consumer. The runtime is stopped while the input waits in the
/// queue, so an admission of it fails with a mechanism error and the
/// delivery stays the queue's head. Once the runtime is brought back the
/// delivery is admitted and its run completes. Returns the interaction's id
/// and what the consumer then reads from its stream.
async fn the_stream_end_a_kept_host_input_reads(
    owner: StreamOwner,
) -> (InteractionId, Option<AgentEvent>) {
    let adapter = Arc::new(MeerkatMachine::ephemeral());
    let session_id = SessionId::new();
    adapter
        .register_session_with_executor(session_id.clone(), completing_executor(&session_id))
        .await
        .expect("register the session with its executor");
    let name = format!("kept-delivery-stream-{}", Uuid::new_v4().simple());
    let comms =
        Arc::new(meerkat_comms::CommsRuntime::inproc_only(&name).expect("the comms runtime"));
    adapter
        .test_install_session_peer_comms_handle_on_runtime(&session_id, comms.as_ref())
        .await
        .expect("the session's peer comms handle installs on the comms runtime");
    if owner == StreamOwner::Machine {
        let bindings = adapter
            .prepare_bindings(session_id.clone())
            .await
            .expect("the session's bindings");
        comms.install_interaction_stream_handle(Arc::clone(bindings.interaction_stream()));
    }

    let (receipt, mut stream) = CommsRuntime::send_and_stream(
        comms.as_ref(),
        CommsCommand::Input {
            session_id: session_id.clone(),
            body: "build failed".to_string(),
            blocks: None,
            handling_mode: HandlingMode::Queue,
            source: meerkat_core::InputSource::Rpc,
            stream: meerkat_core::InputStreamMode::ReserveInteraction,
            allow_self_session: true,
        },
    )
    .await
    .expect("the host input is queued with its stream reserved");
    let meerkat_core::SendReceipt::InputAccepted {
        interaction_id,
        stream_reserved: true,
    } = receipt
    else {
        panic!("{owner:?}: the input is accepted with a reserved stream: {receipt:?}");
    };

    adapter
        .stop_runtime_executor(&session_id, "host stop")
        .await
        .expect("the runtime stops");
    drain_until_it_exits(&adapter, &session_id, &comms).await;
    assert_eq!(
        admitted_queued_and_ended(&adapter, &session_id, &comms).await,
        (0, 1, 0),
        "{owner:?}: (inputs admitted, deliveries queued, deliveries ended) where the admission \
         failed at a stopped runtime: the delivery is kept"
    );

    adapter
        .ensure_session_with_executor(session_id.clone(), completing_executor(&session_id))
        .await
        .expect("the runtime is brought back with an executor");
    drain_until_it_exits(&adapter, &session_id, &comms).await;
    assert_eq!(
        admitted_queued_and_ended(&adapter, &session_id, &comms).await,
        (1, 0, 1),
        "{owner:?}: (inputs admitted, deliveries queued, deliveries ended) with the runtime \
         brought back: the kept delivery is admitted"
    );

    let terminal = tokio::time::timeout(BOUND, stream.next())
        .await
        .expect("the stream's consumer reads the end of its stream within the bound")
        .map(|envelope| envelope.payload);
    (interaction_id, terminal)
}

/// A kept host input whose stream is a channel only: once the input is
/// admitted and its run completes, the consumer reads the completion of
/// that interaction, not a stream that closed without a terminal event.
#[tokio::test]
async fn a_kept_host_input_with_a_transport_only_stream_ends_it_with_the_completion() {
    let (interaction_id, terminal) =
        the_stream_end_a_kept_host_input_reads(StreamOwner::Transport).await;
    assert!(
        matches!(
            &terminal,
            Some(AgentEvent::InteractionComplete { interaction_id: completed, .. })
                if *completed == interaction_id
        ),
        "the consumer reads the completion of its interaction, not a failure and not a \
         stream that closed without a terminal event: {terminal:?}"
    );
}

/// A kept host input whose stream the machine owns: once the input is
/// admitted and its run completes, the consumer reads the completion of
/// that interaction, not the typed failure of a stream the machine
/// abandoned because the run's terminal event had no sender to go to.
#[tokio::test]
async fn a_kept_host_input_with_a_machine_owned_stream_ends_it_with_the_completion() {
    let (interaction_id, terminal) =
        the_stream_end_a_kept_host_input_reads(StreamOwner::Machine).await;
    assert!(
        matches!(
            &terminal,
            Some(AgentEvent::InteractionComplete { interaction_id: completed, .. })
                if *completed == interaction_id
        ),
        "the consumer reads the completion of its interaction, not the failure of an \
         abandoned stream: {terminal:?}"
    );
}

/// A comms runtime double that holds one queued host event and the sender
/// of that event's stream. Its queue is the drain tests' own, which can be
/// told to refuse the commit of a claim, as the comms queue does when it
/// cannot authorize one. It records what the drain tells it about the
/// stream.
struct UncommittedClaimRuntime {
    notify: Arc<tokio::sync::Notify>,
    queue: Arc<TestPeerIngressQueue>,
    subscriber: std::sync::Mutex<Option<tokio::sync::mpsc::Sender<AgentEvent>>>,
    abandonments:
        std::sync::Mutex<Vec<(InteractionId, meerkat_core::InteractionStreamAbandonReason)>>,
}

#[async_trait::async_trait]
impl CommsRuntime for UncommittedClaimRuntime {
    fn inbox_notify(&self) -> Arc<tokio::sync::Notify> {
        self.notify.clone()
    }

    async fn claim_classified_inbox_interaction(
        &self,
    ) -> Result<Option<PeerIngressQueueClaim>, meerkat_core::agent::CommsCapabilityError> {
        Ok(self.queue.claim())
    }

    fn interaction_subscriber(
        &self,
        _id: &InteractionId,
    ) -> Option<tokio::sync::mpsc::Sender<AgentEvent>> {
        self.subscriber.lock().expect("subscriber mutex").take()
    }

    fn return_interaction_subscriber(
        &self,
        _id: &InteractionId,
        subscriber: tokio::sync::mpsc::Sender<AgentEvent>,
    ) {
        *self.subscriber.lock().expect("subscriber mutex") = Some(subscriber);
    }

    fn mark_interaction_complete(&self, _id: &InteractionId) {}

    fn abandon_interaction_stream(
        &self,
        id: &InteractionId,
        reason: meerkat_core::InteractionStreamAbandonReason,
    ) {
        self.abandonments
            .lock()
            .expect("abandonments mutex")
            .push((*id, reason));
    }
}

/// Drain the double's queue for the session until the drain exits.
async fn drain_the_double_until_it_exits(
    adapter: &Arc<MeerkatMachine>,
    session_id: &SessionId,
    runtime: &Arc<UncommittedClaimRuntime>,
) {
    let drain = spawn_authorized_test_comms_drain(
        adapter.clone(),
        session_id.clone(),
        runtime.clone(),
        Duration::from_millis(50),
    )
    .await;
    tokio::time::timeout(BOUND, drain)
        .await
        .expect("the drain exits")
        .expect("the drain task does not panic");
}

/// (inputs the runtime admitted, inputs that have not ended).
async fn admitted_and_unended(
    adapter: &Arc<MeerkatMachine>,
    session_id: &SessionId,
) -> (usize, usize) {
    adapter
        .meerkat_machine_spine_snapshot(session_id)
        .await
        .map_or((0, 0), |snapshot| {
            (
                snapshot.ledger.input_count,
                snapshot.ledger.non_terminal_count,
            )
        })
}

/// The machine finalizes a host input's admission and the queue then does
/// not commit the delivery's claim: the admission stands, with its
/// completion, and the delivery is still the queue's head. The drain
/// bridges the stream's sender to that completion there and gives nothing
/// back, so the stream's consumer reads the completion of its interaction
/// when the admitted input's run ends. Once the queue commits claims, the
/// head is claimed and its admission is answered as a duplicate of the one
/// that stands; the stream is not abandoned there.
#[tokio::test]
async fn a_host_input_whose_claim_is_not_committed_ends_its_stream_with_the_completion() {
    let adapter = Arc::new(MeerkatMachine::ephemeral());
    let session_id = SessionId::new();
    adapter
        .register_session_with_executor(session_id.clone(), completing_executor(&session_id))
        .await
        .expect("register the session with its executor");
    let interaction_id = InteractionId(Uuid::new_v4());
    let (sender, mut consumer) = tokio::sync::mpsc::channel::<AgentEvent>(8);
    let runtime = Arc::new(UncommittedClaimRuntime {
        notify: Arc::new(tokio::sync::Notify::new()),
        queue: TestPeerIngressQueue::new([host_event_candidate(interaction_id)]),
        subscriber: std::sync::Mutex::new(Some(sender)),
        abandonments: std::sync::Mutex::new(Vec::new()),
    });

    runtime.queue.refuse_commits(true);
    drain_the_double_until_it_exits(&adapter, &session_id, &runtime).await;
    assert_eq!(
        (
            admitted_and_unended(&adapter, &session_id).await.0,
            runtime.queue.remaining()
        ),
        (1, 1),
        "(inputs admitted, deliveries queued) where the queue did not commit the claim: the \
         admission stands and the delivery is still queued"
    );
    tokio::time::timeout(BOUND, async {
        while admitted_and_unended(&adapter, &session_id).await.1 != 0 {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("the admitted input's run ends within the bound");

    runtime.queue.refuse_commits(false);
    drain_the_double_until_it_exits(&adapter, &session_id, &runtime).await;
    assert_eq!(
        (
            admitted_and_unended(&adapter, &session_id).await.0,
            runtime.queue.remaining()
        ),
        (1, 0),
        "(inputs admitted, deliveries queued) with the claim committed: the delivery ends as \
         a duplicate of the admission that stands"
    );

    let terminal = tokio::time::timeout(BOUND, consumer.recv())
        .await
        .expect("the stream's consumer reads the end of its stream within the bound");
    assert!(
        matches!(
            &terminal,
            Some(AgentEvent::InteractionComplete { interaction_id: completed, .. })
                if *completed == interaction_id
        ),
        "the consumer reads the completion of its interaction, not a stream that closed \
         without a terminal event: {terminal:?}"
    );
    assert_eq!(
        *runtime.abandonments.lock().expect("abandonments mutex"),
        Vec::new(),
        "the drain abandons no stream of a run that completed"
    );
}

/// Executor that holds every run until it is released, then completes it.
struct HeldExecutor {
    session_id: SessionId,
    release: Arc<tokio::sync::Notify>,
}

#[async_trait::async_trait]
impl CoreExecutor for HeldExecutor {
    async fn apply(
        &mut self,
        run_id: meerkat_core::lifecycle::RunId,
        primitive: RunPrimitive,
    ) -> Result<CoreApplyOutput, CoreExecutorError> {
        self.release.notified().await;
        CompletingExecutor {
            session_id: self.session_id.clone(),
        }
        .apply(run_id, primitive)
        .await
    }

    async fn cancel_after_boundary(&mut self, _reason: String) -> Result<(), CoreExecutorError> {
        Ok(())
    }

    async fn stop_runtime_executor(&mut self, _reason: String) -> Result<(), CoreExecutorError> {
        Ok(())
    }
}

/// The same uncommitted claim, with the head claimed while the admitted
/// input's run is still going: the duplicate is answered with a completion
/// of its own and the lookup hands out no sender, so a bridge starts that
/// holds a completion and no sender. The bridge that holds the sender owns
/// the stream's end: when the run ends the consumer reads the completion of
/// its interaction and then the end of its channel, and the drain abandons
/// no stream.
#[tokio::test]
async fn a_duplicate_answered_while_the_run_goes_on_abandons_no_stream() {
    const LINE: &str = "completion bridge has no interaction subscriber for terminal event";
    let (logs, _guard) = peer_attachment_lines::capture_logs();
    let adapter = Arc::new(MeerkatMachine::ephemeral());
    let session_id = SessionId::new();
    let release = Arc::new(tokio::sync::Notify::new());
    adapter
        .register_session_with_executor(
            session_id.clone(),
            Box::new(HeldExecutor {
                session_id: session_id.clone(),
                release: release.clone(),
            }),
        )
        .await
        .expect("register the session with its executor");
    let interaction_id = InteractionId(Uuid::new_v4());
    let (sender, mut consumer) = tokio::sync::mpsc::channel::<AgentEvent>(8);
    let runtime = Arc::new(UncommittedClaimRuntime {
        notify: Arc::new(tokio::sync::Notify::new()),
        queue: TestPeerIngressQueue::new([host_event_candidate(interaction_id)]),
        subscriber: std::sync::Mutex::new(Some(sender)),
        abandonments: std::sync::Mutex::new(Vec::new()),
    });

    runtime.queue.refuse_commits(true);
    drain_the_double_until_it_exits(&adapter, &session_id, &runtime).await;
    runtime.queue.refuse_commits(false);
    drain_the_double_until_it_exits(&adapter, &session_id, &runtime).await;
    assert_eq!(
        (
            admitted_and_unended(&adapter, &session_id).await,
            runtime.queue.remaining()
        ),
        ((1, 1), 0),
        "((inputs admitted, inputs not ended), deliveries queued) with the claim committed \
         while the run goes on: one admission stands and its run has not ended"
    );

    release.notify_one();
    let terminal = tokio::time::timeout(BOUND, consumer.recv())
        .await
        .expect("the stream's consumer reads the end of its stream within the bound");
    assert!(
        matches!(
            &terminal,
            Some(AgentEvent::InteractionComplete { interaction_id: completed, .. })
                if *completed == interaction_id
        ),
        "the consumer reads the completion of its interaction: {terminal:?}"
    );
    let after = tokio::time::timeout(BOUND, consumer.recv())
        .await
        .expect("the stream's channel closes within the bound");
    assert!(
        after.is_none(),
        "the consumer reads nothing after the completion: {after:?}"
    );
    // The bridge without a sender writes its line when its completion
    // resolves; whatever it does to the stream it has done by then.
    tokio::time::timeout(BOUND, async {
        loop {
            let seen = String::from_utf8_lossy(&logs.lock().expect("log buffer lock"))
                .lines()
                .any(|line| line.contains(LINE));
            if seen {
                break;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("the bridge that holds no sender ends within the bound");
    tokio::task::yield_now().await;
    assert_eq!(
        *runtime.abandonments.lock().expect("abandonments mutex"),
        Vec::new(),
        "the drain abandons no stream of a run that completed"
    );
}

/// The same last step in the terminal response arm, on a runtime that
/// holds no peer interaction authority: a terminal response delivered again
/// while the run of the response's input is still going is answered as a
/// duplicate with a completion, and the lookup hands out no sender. The
/// bridge that holds the request's sender owns the stream's end: when the
/// run ends the consumer of the request's stream reads its completion and
/// then the end of its channel, and the drain abandons no stream.
#[tokio::test]
async fn a_duplicate_terminal_response_while_the_run_goes_on_abandons_no_stream() {
    const LINE: &str = "completion bridge has no interaction subscriber for terminal event";
    let (logs, _guard) = peer_attachment_lines::capture_logs();
    let adapter = Arc::new(MeerkatMachine::ephemeral());
    let session_id = SessionId::new();
    let release = Arc::new(tokio::sync::Notify::new());
    adapter
        .register_session_with_executor(
            session_id.clone(),
            Box::new(HeldExecutor {
                session_id: session_id.clone(),
                release: release.clone(),
            }),
        )
        .await
        .expect("register the session with its executor");
    let response = response_candidate(
        PeerInputClass::ResponseTerminal,
        Some(meerkat_core::interaction::TerminalityClass::Terminal {
            disposition: meerkat_core::interaction::TerminalDisposition::Completed,
        }),
    );
    let InteractionContent::Response {
        in_reply_to: request_id,
        ..
    } = response.interaction.content.clone()
    else {
        panic!("the candidate is a response");
    };
    let (sender, mut consumer) = tokio::sync::mpsc::channel::<AgentEvent>(8);
    let runtime = Arc::new(UncommittedClaimRuntime {
        notify: Arc::new(tokio::sync::Notify::new()),
        queue: TestPeerIngressQueue::new([response.clone(), response]),
        subscriber: std::sync::Mutex::new(Some(sender)),
        abandonments: std::sync::Mutex::new(Vec::new()),
    });

    drain_the_double_until_it_exits(&adapter, &session_id, &runtime).await;
    assert_eq!(
        (
            admitted_and_unended(&adapter, &session_id).await,
            runtime.queue.remaining()
        ),
        ((1, 1), 0),
        "((inputs admitted, inputs not ended), deliveries queued) with both deliveries \
         handed off while the run goes on: one admission stands and its run has not ended"
    );

    release.notify_one();
    let terminal = tokio::time::timeout(BOUND, consumer.recv())
        .await
        .expect("the stream's consumer reads the end of its stream within the bound");
    assert!(
        matches!(
            &terminal,
            Some(AgentEvent::InteractionComplete { interaction_id: completed, .. })
                if *completed == request_id
        ),
        "the consumer reads the completion of its request: {terminal:?}"
    );
    let after = tokio::time::timeout(BOUND, consumer.recv())
        .await
        .expect("the stream's channel closes within the bound");
    assert!(
        after.is_none(),
        "the consumer reads nothing after the completion: {after:?}"
    );
    tokio::time::timeout(BOUND, async {
        loop {
            let seen = String::from_utf8_lossy(&logs.lock().expect("log buffer lock"))
                .lines()
                .any(|line| line.contains(LINE));
            if seen {
                break;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("the bridge that holds no sender ends within the bound");
    tokio::task::yield_now().await;
    assert_eq!(
        *runtime.abandonments.lock().expect("abandonments mutex"),
        Vec::new(),
        "the drain abandons no stream of a run that completed"
    );
}

use crate::meerkat_machine::TestAcceptFaultAfterAdmission as AcceptFault;

/// A host input reserves an interaction stream and the host holds the
/// stream's consumer. The accept command admits the input and then fails
/// at `fault`. The queue is drained, the admitted input's run ends, and the
/// queue is drained once more: the point where a delivery that had been
/// kept would be claimed again and answered as a duplicate of an input that
/// has ended, with no completion. Returns the interaction's id, what the
/// machine and the queue hold after the first drain (inputs admitted,
/// deliveries queued, deliveries ended), and what the consumer then reads
/// from its stream.
async fn the_stream_end_of_a_host_input_whose_accept_fails_after_admission(
    owner: StreamOwner,
    fault: AcceptFault,
) -> (InteractionId, (usize, usize, u64), Option<AgentEvent>) {
    let adapter = Arc::new(MeerkatMachine::ephemeral());
    let session_id = SessionId::new();
    adapter
        .register_session_with_executor(session_id.clone(), completing_executor(&session_id))
        .await
        .expect("register the session with its executor");
    let name = format!("accept-fails-after-admission-{}", Uuid::new_v4().simple());
    let comms =
        Arc::new(meerkat_comms::CommsRuntime::inproc_only(&name).expect("the comms runtime"));
    adapter
        .test_install_session_peer_comms_handle_on_runtime(&session_id, comms.as_ref())
        .await
        .expect("the session's peer comms handle installs on the comms runtime");
    if owner == StreamOwner::Machine {
        let bindings = adapter
            .prepare_bindings(session_id.clone())
            .await
            .expect("the session's bindings");
        comms.install_interaction_stream_handle(Arc::clone(bindings.interaction_stream()));
    }

    let (receipt, mut stream) = CommsRuntime::send_and_stream(
        comms.as_ref(),
        CommsCommand::Input {
            session_id: session_id.clone(),
            body: "build failed".to_string(),
            blocks: None,
            handling_mode: HandlingMode::Queue,
            source: meerkat_core::InputSource::Rpc,
            stream: meerkat_core::InputStreamMode::ReserveInteraction,
            allow_self_session: true,
        },
    )
    .await
    .expect("the host input is queued with its stream reserved");
    let meerkat_core::SendReceipt::InputAccepted {
        interaction_id,
        stream_reserved: true,
    } = receipt
    else {
        panic!("{owner:?}: the input is accepted with a reserved stream: {receipt:?}");
    };

    adapter.arm_test_accept_fault_after_admission(fault);
    drain_until_it_exits(&adapter, &session_id, &comms).await;
    let after_first_drain = admitted_queued_and_ended(&adapter, &session_id, &comms).await;

    tokio::time::timeout(BOUND, async {
        while admitted_and_unended(&adapter, &session_id).await != (1, 0) {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("the admitted input's run ends within the bound");
    drain_until_it_exits(&adapter, &session_id, &comms).await;

    let terminal = tokio::time::timeout(BOUND, stream.next())
        .await
        .expect("the stream's consumer reads the end of its stream within the bound")
        .map(|envelope| envelope.payload);
    (interaction_id, after_first_drain, terminal)
}

/// The steps of the accept command that fail after a completion was
/// registered for the admitted input.
const FAULTS_AFTER_THE_COMPLETION_IS_REGISTERED: [AcceptFault; 3] = [
    AcceptFault::Stage,
    AcceptFault::EffectFacts,
    AcceptFault::Commit,
];

/// A host input whose accept fails after the input was admitted, with a
/// stream that is a channel only: the claim is finalized by the admission,
/// the stream's sender is bridged to the admission's completion, and the
/// consumer reads the completion of its interaction, not a stream that
/// closed without a terminal event.
#[tokio::test]
async fn a_host_input_whose_accept_fails_after_admission_ends_its_transport_only_stream_with_the_completion()
 {
    for fault in FAULTS_AFTER_THE_COMPLETION_IS_REGISTERED {
        let (interaction_id, after_first_drain, terminal) =
            the_stream_end_of_a_host_input_whose_accept_fails_after_admission(
                StreamOwner::Transport,
                fault,
            )
            .await;
        assert!(
            matches!(
                &terminal,
                Some(AgentEvent::InteractionComplete { interaction_id: completed, .. })
                    if *completed == interaction_id
            ),
            "{fault:?}: the consumer reads the completion of its interaction, not a stream \
             that closed without a terminal event: {terminal:?}"
        );
        assert_eq!(
            after_first_drain,
            (1, 0, 1),
            "{fault:?}: (inputs admitted, deliveries queued, deliveries ended) after the \
             accept that failed: the claim is finalized by the admission, not kept"
        );
    }
}

/// The same with a stream the machine owns: the consumer reads the
/// completion of its interaction, not the typed failure of a stream the
/// machine abandoned.
#[tokio::test]
async fn a_host_input_whose_accept_fails_after_admission_ends_its_machine_owned_stream_with_the_completion()
 {
    for fault in FAULTS_AFTER_THE_COMPLETION_IS_REGISTERED {
        let (interaction_id, after_first_drain, terminal) =
            the_stream_end_of_a_host_input_whose_accept_fails_after_admission(
                StreamOwner::Machine,
                fault,
            )
            .await;
        assert!(
            matches!(
                &terminal,
                Some(AgentEvent::InteractionComplete { interaction_id: completed, .. })
                    if *completed == interaction_id
            ),
            "{fault:?}: the consumer reads the completion of its interaction, not the failure \
             of an abandoned stream: {terminal:?}"
        );
        assert_eq!(
            after_first_drain,
            (1, 0, 1),
            "{fault:?}: (inputs admitted, deliveries queued, deliveries ended) after the \
             accept that failed: the claim is finalized by the admission, not kept"
        );
    }
}

/// The one failure after admission that comes before any completion is
/// registered: the read of the admitted seed's terminality. The claim is
/// still finalized by the admission and not kept. No completion is
/// answered for it, since whether the input can still end is what was not
/// read, so the stream's sender is ended as for any admission without a
/// completion: the consumer of a stream the machine owns reads the typed
/// failure of an abandoned stream, never a guessed completion, although
/// the input's run then completes.
#[tokio::test]
async fn a_host_input_whose_accept_fails_at_the_seed_read_is_finalized_and_its_stream_is_abandoned()
{
    let (interaction_id, after_first_drain, terminal) =
        the_stream_end_of_a_host_input_whose_accept_fails_after_admission(
            StreamOwner::Machine,
            AcceptFault::SeedTerminality,
        )
        .await;
    assert_eq!(
        after_first_drain,
        (1, 0, 1),
        "(inputs admitted, deliveries queued, deliveries ended) after the accept that failed \
         at the seed read: the claim is finalized by the admission, not kept"
    );
    assert!(
        matches!(
            &terminal,
            Some(AgentEvent::InteractionFailed { interaction_id: failed, .. })
                if *failed == interaction_id
        ) && format!("{terminal:?}").contains("TerminalDeliveryFailed"),
        "the consumer reads the typed failure of a stream abandoned for want of a \
         completion: {terminal:?}"
    );
}

/// Where an ended input's row is read from when its delivery is claimed
/// again.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum EndedRowHolder {
    /// The machine has no store: its live driver holds the row.
    LiveDriver,
    /// The machine has a runtime store.
    RuntimeStore,
}

fn machine_holding_ended_rows_in(holder: EndedRowHolder) -> Arc<MeerkatMachine> {
    match holder {
        EndedRowHolder::LiveDriver => Arc::new(MeerkatMachine::ephemeral()),
        EndedRowHolder::RuntimeStore => Arc::new(
            MeerkatMachine::persistent_without_blobs(Arc::new(
                crate::store::InMemoryRuntimeStore::new(),
            ))
            .expect("a machine with a runtime store"),
        ),
    }
}

/// A host input reserves an interaction stream and the host holds the
/// stream's consumer. Its admission write lands and the accept reads an
/// error in the write's place, as it does for a commit whose
/// acknowledgement was lost: the accept cannot say whether the input was
/// admitted, the delivery is kept and the stream's sender is given back.
/// The admitted input then runs to its end before the delivery is claimed
/// again, so that claim is answered as a duplicate of an input that has
/// ended, with no completion to wait for. Returns the interaction's id and
/// what the consumer then reads from its stream.
async fn the_stream_end_of_a_kept_host_input_whose_run_ended_before_its_claim(
    owner: StreamOwner,
    holder: EndedRowHolder,
) -> (InteractionId, Option<AgentEvent>) {
    let adapter = machine_holding_ended_rows_in(holder);
    let session_id = SessionId::new();
    adapter
        .register_session_with_executor(session_id.clone(), completing_executor(&session_id))
        .await
        .expect("register the session with its executor");
    let name = format!("duplicate-of-ended-input-{}", Uuid::new_v4().simple());
    let comms =
        Arc::new(meerkat_comms::CommsRuntime::inproc_only(&name).expect("the comms runtime"));
    adapter
        .test_install_session_peer_comms_handle_on_runtime(&session_id, comms.as_ref())
        .await
        .expect("the session's peer comms handle installs on the comms runtime");
    if owner == StreamOwner::Machine {
        let bindings = adapter
            .prepare_bindings(session_id.clone())
            .await
            .expect("the session's bindings");
        comms.install_interaction_stream_handle(Arc::clone(bindings.interaction_stream()));
    }

    let (receipt, mut stream) = CommsRuntime::send_and_stream(
        comms.as_ref(),
        CommsCommand::Input {
            session_id: session_id.clone(),
            body: "build failed".to_string(),
            blocks: None,
            handling_mode: HandlingMode::Queue,
            source: meerkat_core::InputSource::Rpc,
            stream: meerkat_core::InputStreamMode::ReserveInteraction,
            allow_self_session: true,
        },
    )
    .await
    .expect("the host input is queued with its stream reserved");
    let meerkat_core::SendReceipt::InputAccepted {
        interaction_id,
        stream_reserved: true,
    } = receipt
    else {
        panic!("{owner:?} {holder:?}: the input is accepted with a reserved stream: {receipt:?}");
    };

    adapter.arm_test_accept_fault_after_admission(AcceptFault::WriteAnswer);
    drain_until_it_exits(&adapter, &session_id, &comms).await;
    assert_eq!(
        admitted_queued_and_ended(&adapter, &session_id, &comms).await,
        (1, 1, 0),
        "{owner:?} {holder:?}: (inputs admitted, deliveries queued, deliveries ended) where \
         the admission write landed and its answer was an error: the input is in the session \
         and the delivery is kept"
    );

    // The accept failed before it asked the runtime to wake for the input,
    // so another input's admission does: the runtime then runs what its
    // queue holds. In a machine with a store a completed input leaves the
    // live ledger once its terminal receipt is committed, so the wait does
    // not count rows: it reads the waking input's own completion and then
    // that no admitted input is left unended.
    let (_, carry_on) = adapter
        .accept_input_with_completion(
            &session_id,
            crate::Input::Prompt(crate::input::PromptInput::new("carry on", None)),
        )
        .await
        .expect("another input is admitted and wakes the runtime");
    tokio::time::timeout(
        BOUND,
        carry_on
            .expect("a new prompt is answered a completion")
            .wait(),
    )
    .await
    .expect("the waking input's run ends within the bound")
    .expect("the waking input's waiter is answered a completion");
    let mut last_read = (0, 0);
    let ended = tokio::time::timeout(BOUND, async {
        loop {
            last_read = admitted_and_unended(&adapter, &session_id).await;
            if last_read.1 == 0 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await;
    assert!(
        ended.is_ok(),
        "{owner:?} {holder:?}: the admitted inputs' runs end within the bound; (inputs \
         admitted, inputs not ended) last read {last_read:?}"
    );

    drain_until_it_exits(&adapter, &session_id, &comms).await;
    let queue = CommsRuntime::peer_ingress_queue_snapshot(comms.as_ref())
        .await
        .expect("the comms runtime's queue snapshot");
    assert_eq!(
        (
            queue.total_count,
            queue.terminal_outcomes.accepted,
            queue.terminal_outcomes.deduplicated,
            queue.terminal_outcomes.rejected,
        ),
        (0, 0, 1, 0),
        "{owner:?} {holder:?}: (deliveries queued, ended accepted, ended deduplicated, ended \
         rejected) with the kept delivery claimed again: it ends as a duplicate of the input \
         that stands"
    );

    let terminal = tokio::time::timeout(BOUND, stream.next())
        .await
        .expect("the stream's consumer reads the end of its stream within the bound")
        .map(|envelope| envelope.payload);
    (interaction_id, terminal)
}

/// A kept delivery that is claimed again after its admitted input's run
/// has ended is a duplicate of an ended input. The drain reads what the
/// machine holds for that input's end and sends it on the stream's sender:
/// the consumer of a stream that is a channel only reads the completion of
/// its interaction, not a stream that closed without a terminal event.
async fn assert_a_transport_only_stream_ends_with_the_completion(holder: EndedRowHolder) {
    let (interaction_id, terminal) =
        the_stream_end_of_a_kept_host_input_whose_run_ended_before_its_claim(
            StreamOwner::Transport,
            holder,
        )
        .await;
    assert!(
        matches!(
            &terminal,
            Some(AgentEvent::InteractionComplete { interaction_id: completed, .. })
                if *completed == interaction_id
        ),
        "{holder:?}: the consumer reads the completion of its interaction, not a stream \
         that closed without a terminal event: {terminal:?}"
    );
}

/// The same with a stream the machine owns: the consumer reads the
/// completion of its interaction, not the typed failure of a stream the
/// machine abandoned for a run that completed.
async fn assert_a_machine_owned_stream_ends_with_the_completion(holder: EndedRowHolder) {
    let (interaction_id, terminal) =
        the_stream_end_of_a_kept_host_input_whose_run_ended_before_its_claim(
            StreamOwner::Machine,
            holder,
        )
        .await;
    assert!(
        matches!(
            &terminal,
            Some(AgentEvent::InteractionComplete { interaction_id: completed, .. })
                if *completed == interaction_id
        ),
        "{holder:?}: the consumer reads the completion of its interaction, not the \
         failure of an abandoned stream: {terminal:?}"
    );
}

#[tokio::test]
async fn a_kept_delivery_claimed_after_its_run_ended_ends_its_transport_only_stream_with_the_completion()
 {
    assert_a_transport_only_stream_ends_with_the_completion(EndedRowHolder::LiveDriver).await;
}

#[tokio::test]
async fn a_kept_delivery_claimed_after_its_run_ended_ends_its_machine_owned_stream_with_the_completion()
 {
    assert_a_machine_owned_stream_ends_with_the_completion(EndedRowHolder::LiveDriver).await;
}

/// The same two where the machine has a runtime store, so the ended
/// input's row is read through the store's side of the reader.
#[tokio::test]
async fn a_kept_delivery_claimed_after_its_run_ended_ends_its_transport_only_stream_from_the_store()
{
    assert_a_transport_only_stream_ends_with_the_completion(EndedRowHolder::RuntimeStore).await;
}

#[tokio::test]
async fn a_kept_delivery_claimed_after_its_run_ended_ends_its_machine_owned_stream_from_the_store()
{
    assert_a_machine_owned_stream_ends_with_the_completion(EndedRowHolder::RuntimeStore).await;
}
