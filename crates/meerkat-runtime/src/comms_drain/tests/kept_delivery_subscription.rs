//! A delivery the drain keeps at a failed admission, and the caller that
//! reads its run.
//!
//! A caller that injects an event with a subscription (a flow step to an
//! autonomous-host member does) holds the receiving end of a channel. The
//! sending end waits in the comms runtime until the drain takes it for the
//! delivery's admission. When that admission fails with a mechanism error
//! the delivery is kept: its claim is released and it stays the head of the
//! queue for a later attempt, which admits it and starts its run. The
//! caller's channel has to stay open for as long as the delivery is still
//! owed: a caller that reads a closed channel takes its work as failed while
//! the member still runs it.

use super::*;
use meerkat_core::lifecycle::core_executor::{CoreApplyOutput, CoreExecutor, CoreExecutorError};
use meerkat_core::lifecycle::run_primitive::{RunApplyBoundary, RunPrimitive};
use meerkat_core::lifecycle::run_receipt::RunBoundaryReceiptDraft;

/// How long the drain may idle. Far beyond the row's own bound, so a drain
/// that ends within that bound ended on the failed admission and not on an
/// idle timeout.
const IDLE: Duration = Duration::from_mins(10);
const BOUND: Duration = Duration::from_secs(30);

/// A comms runtime that serves a queue and holds the sender of one
/// subscription. It hands the sender out once, as the registry of the event
/// injector's subscribers does, and holds it again when the drain gives it
/// back.
struct SubscribedQueueRuntime {
    notify: Arc<tokio::sync::Notify>,
    queue: Arc<TestPeerIngressQueue>,
    subscriber: std::sync::Mutex<Option<tokio::sync::mpsc::Sender<meerkat_core::AgentEvent>>>,
    subscriber_lookups: std::sync::atomic::AtomicUsize,
    claim_attempts: std::sync::atomic::AtomicUsize,
}

impl SubscribedQueueRuntime {
    fn subscriber_lookups(&self) -> usize {
        self.subscriber_lookups
            .load(std::sync::atomic::Ordering::SeqCst)
    }

    fn claim_attempts(&self) -> usize {
        self.claim_attempts
            .load(std::sync::atomic::Ordering::SeqCst)
    }
}

#[async_trait::async_trait]
impl CommsRuntime for SubscribedQueueRuntime {
    fn inbox_notify(&self) -> Arc<tokio::sync::Notify> {
        self.notify.clone()
    }

    async fn claim_classified_inbox_interaction(
        &self,
    ) -> Result<Option<PeerIngressQueueClaim>, meerkat_core::agent::CommsCapabilityError> {
        self.claim_attempts
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        Ok(self.queue.claim())
    }

    fn interaction_subscriber(
        &self,
        _id: &InteractionId,
    ) -> Option<tokio::sync::mpsc::Sender<meerkat_core::AgentEvent>> {
        self.subscriber_lookups
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        self.subscriber.lock().expect("subscriber mutex").take()
    }

    fn return_interaction_subscriber(
        &self,
        _id: &InteractionId,
        subscriber: tokio::sync::mpsc::Sender<meerkat_core::AgentEvent>,
    ) {
        *self.subscriber.lock().expect("subscriber mutex") = Some(subscriber);
    }
}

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

fn completing_executor(session_id: &SessionId) -> CompletingExecutor {
    CompletingExecutor {
        session_id: session_id.clone(),
    }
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

/// An event is injected with a subscription through the injector the real
/// comms runtime hands out, as a flow step to an autonomous-host member is.
/// The runtime is stopped while the event waits in the queue, so an
/// admission of it fails with a mechanism error and the delivery stays the
/// queue's head. The subscription is still open then. Once the runtime is
/// brought back the delivery is admitted and its run completes: the
/// subscription reads the completion of that interaction, not a stream that
/// closed without a terminal event.
#[tokio::test]
async fn an_event_admitted_after_a_failed_admission_ends_its_subscription_with_the_completion() {
    let adapter = Arc::new(MeerkatMachine::ephemeral());
    let session_id = SessionId::new();
    adapter
        .register_session_with_executor(
            session_id.clone(),
            Box::new(completing_executor(&session_id)),
        )
        .await
        .expect("register the session with its executor");
    let name = format!("kept-delivery-subscription-{}", Uuid::new_v4().simple());
    let comms =
        Arc::new(meerkat_comms::CommsRuntime::inproc_only(&name).expect("the comms runtime"));
    adapter
        .test_install_session_peer_comms_handle_on_runtime(&session_id, comms.as_ref())
        .await
        .expect("the session's peer comms handle installs on the comms runtime");

    let mut subscription = comms
        .interaction_event_injector()
        .inject_with_subscription(
            meerkat_core::types::ContentInput::Text("build failed".to_string()),
            meerkat_core::PlainEventSource::Rpc,
            HandlingMode::Queue,
            None,
        )
        .expect("the event is queued with its subscription");

    adapter
        .stop_runtime_executor(&session_id, "host stop")
        .await
        .expect("the runtime stops");
    drain_until_it_exits(&adapter, &session_id, &comms).await;
    assert_eq!(
        admitted_queued_and_ended(&adapter, &session_id, &comms).await,
        (0, 1, 0),
        "(inputs admitted, deliveries queued, deliveries ended) after an admission that \
         failed at a stopped runtime: the delivery is kept"
    );
    assert!(
        matches!(
            subscription.events.try_recv(),
            Err(tokio::sync::mpsc::error::TryRecvError::Empty)
        ),
        "the subscription of a delivery that is kept for a later attempt stays open"
    );

    adapter
        .ensure_session_with_executor(
            session_id.clone(),
            Box::new(completing_executor(&session_id)),
        )
        .await
        .expect("the runtime is brought back with an executor");
    drain_until_it_exits(&adapter, &session_id, &comms).await;
    assert_eq!(
        admitted_queued_and_ended(&adapter, &session_id, &comms).await,
        (1, 0, 1),
        "(inputs admitted, deliveries queued, deliveries ended) after the later admission"
    );

    let terminal = tokio::time::timeout(BOUND, subscription.events.recv())
        .await
        .expect("the subscription reads the end of its run within the bound");
    assert!(
        matches!(
            &terminal,
            Some(AgentEvent::InteractionComplete { interaction_id: completed, .. })
                if *completed == subscription.id
        ),
        "the subscription reads the completion of its interaction, not a stream that closed \
         without a terminal event: {terminal:?}"
    );
}

/// The admission of a subscribed delivery fails with a mechanism error: the
/// session needs a durability reload, so nothing is admitted until then and
/// the delivery is kept. The subscription's channel is still open
/// afterwards: the delivery is still owed, and the caller is still the
/// reader of the run it starts.
#[tokio::test]
async fn a_subscription_stays_open_while_its_kept_delivery_is_still_owed() {
    let store = Arc::new(crate::store::InMemoryRuntimeStore::new());
    let adapter = Arc::new(
        MeerkatMachine::persistent_without_blobs(
            Arc::clone(&store) as Arc<dyn crate::store::RuntimeStore>
        )
        .expect("a store-backed machine"),
    );
    let session_id = SessionId::new();
    adapter
        .register_session(session_id.clone())
        .await
        .expect("register the session");

    let (sender, mut events) = tokio::sync::mpsc::channel::<meerkat_core::AgentEvent>(8);
    let runtime = Arc::new(SubscribedQueueRuntime {
        notify: Arc::new(tokio::sync::Notify::new()),
        queue: TestPeerIngressQueue::new(Vec::new()),
        subscriber: std::sync::Mutex::new(Some(sender)),
        subscriber_lookups: std::sync::atomic::AtomicUsize::new(0),
        claim_attempts: std::sync::atomic::AtomicUsize::new(0),
    });
    let drain = spawn_authorized_test_comms_drain(
        adapter.clone(),
        session_id.clone(),
        runtime.clone(),
        IDLE,
    )
    .await;
    // The drain is up and idle: it has asked the empty queue once and waits
    // for the inbox.
    tokio::time::timeout(BOUND, async {
        while runtime.claim_attempts() == 0 {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("the drain starts and asks the queue");

    // From here the session admits nothing: a mechanism failure, not a
    // refusal of the delivery.
    assert!(
        adapter
            .force_session_durability_reload_required_for_test(&session_id)
            .await,
        "the store-backed session takes the reload requirement"
    );
    runtime
        .queue
        .push(host_event_candidate(InteractionId(Uuid::new_v4())));
    runtime.notify.notify_waiters();

    tokio::time::timeout(BOUND, drain)
        .await
        .expect("the drain ends the pass whose admission failed, long before it could idle out")
        .expect("the drain task does not panic");

    assert!(
        runtime.subscriber_lookups() >= 1,
        "the drain looked the subscription's sender up for the admission that failed"
    );
    // The delivery was neither refused nor admitted: no claim of it was
    // committed, and it is still the queue's head.
    let outcomes = runtime.queue.committed_outcomes();
    assert!(
        outcomes.is_empty() && runtime.queue.remaining() == 1,
        "a delivery whose admission failed is kept as the queue's head: {outcomes:?}, {} left \
         in the queue",
        runtime.queue.remaining()
    );
    assert!(
        matches!(
            events.try_recv(),
            Err(tokio::sync::mpsc::error::TryRecvError::Empty)
        ),
        "the subscription of a delivery that is kept for a later attempt stays open: its \
         caller still reads the run the delivery starts"
    );
}
