//! The pass that sends what an end made owed is owned by the end.
//!
//! A destroy and the sweep of a retired runtime are ends of a session: each
//! can make an answer owed for a peer input, and each runs the pass that
//! sends what the machine holds as owed. These rows hold that pass to the
//! end itself and not to the future that called it:
//!
//! - a destroy whose step fails after its durable commit still runs its
//!   pass: the archival of the inputs it ended
//!   ([`a_destroy_whose_archival_fails_after_its_commit_sends_what_it_owes`])
//!   and the session's own transition
//!   ([`a_destroy_whose_session_transition_is_not_applied_sends_what_it_owes`]);
//! - a destroy whose task ends before it answers starts its pass as the
//!   task's state is dropped
//!   ([`a_destroy_whose_task_ends_before_it_answers_still_sends_what_it_owes`]);
//! - a destroy and a retired sweep whose caller is dropped while the pass is
//!   sending still send
//!   ([`a_destroy_whose_caller_is_dropped_still_sends_what_it_owes`],
//!   [`a_retired_sweep_whose_caller_is_dropped_still_sends_what_it_owes`]),
//!   and so does each whose caller is dropped while the end itself is in
//!   flight, waiting for its store commit
//!   ([`a_destroy_whose_caller_is_dropped_before_its_commit_still_sends_what_it_owes`],
//!   [`a_retired_sweep_whose_caller_is_dropped_before_its_commit_still_sends_what_it_owes`]);
//! - a pass takes its list of what is owed under the session's mutation
//!   gate, so one that starts while a later end stands between its
//!   abandonment in memory and its store commit sends nothing for that end
//!   ([`a_pass_that_starts_before_a_later_ends_commit_sends_nothing_for_that_end`]);
//!   its wait for the gate counts in its bound, and a pass that waits past
//!   it sends nothing and leaves what is owed
//!   ([`a_pass_that_waits_for_the_gate_past_its_bound_sends_nothing_and_leaves_what_is_owed`]);
//! - a pass that meets a held gate on a degraded session waits for it only
//!   where its claims still apply: after a committed end it waits
//!   ([`a_pass_that_meets_a_held_gate_after_a_committed_end_waits_and_answers_the_sender`]),
//!   and on a session that needs an ordinary reload it ends at once
//!   ([`a_pass_that_meets_a_held_gate_on_a_session_needing_an_ordinary_reload_ends_at_once`]);
//! - a destroy whose durable commit does not land sends nothing: the store
//!   holds its inputs as they were, and a registration loaded from it may
//!   still run them
//!   ([`a_destroy_whose_commit_fails_sends_nothing_and_refuses_the_claim`]);
//! - one owed pass is one pass, whether its end releases it, drops it, or
//!   does both, and a pass never owed is none
//!   ([`an_owed_pass_runs_once_whether_released_dropped_or_both`]);
//! - a registration whose archival failed after a committed end needs a
//!   durability reload and still applies the claim of an owed answer, and
//!   no other input; the end's pass ran once
//!   ([`a_registration_degraded_after_a_committed_end_applies_the_claim_and_nothing_else`]).

use super::retired_sweep_end::CancelledWhenReleased;
use super::*;

/// How long a row waits for an answer that a detached pass sends.
const PASS_WAIT: Duration = Duration::from_secs(5);

/// How long a row gives a detached pass to run before it reads that none
/// did.
const PASS_SETTLE: Duration = Duration::from_millis(300);

type Sent = Vec<(PeerCorrelationId, PeerId, PeerInputEndOutcome)>;

/// The runtime a session's drain serves, with the production sender's order:
/// it reads what is owed, claims the entry, and only then awaits the
/// transport. The transport reports each claimed answer on `claimed` and
/// does not return before `gate` has a permit; then the frame is "sent" and
/// recorded.
struct GatedTransport {
    notify: Arc<crate::tokio::sync::Notify>,
    peer_handle: Arc<dyn PeerInteractionHandle>,
    claimed: crate::tokio::sync::mpsc::UnboundedSender<PeerCorrelationId>,
    gate: Arc<crate::tokio::sync::Semaphore>,
    sent: std::sync::Mutex<Sent>,
}

impl GatedTransport {
    /// Install a gated runtime as the runtime the session's drain serves.
    async fn installed(
        machine: &Arc<MeerkatMachine>,
        session_id: &SessionId,
        peer_handle: &Arc<dyn PeerInteractionHandle>,
    ) -> (
        Arc<Self>,
        crate::tokio::sync::mpsc::UnboundedReceiver<PeerCorrelationId>,
    ) {
        let (claimed, claims) = crate::tokio::sync::mpsc::unbounded_channel();
        let runtime = Arc::new(Self {
            notify: Arc::new(crate::tokio::sync::Notify::new()),
            peer_handle: Arc::clone(peer_handle),
            claimed,
            gate: Arc::new(crate::tokio::sync::Semaphore::new(0)),
            sent: std::sync::Mutex::new(Vec::new()),
        });
        machine
            .test_authorize_direct_comms_drain_runtime(session_id, runtime.clone())
            .await
            .expect("the drain's runtime is installed");
        (runtime, claims)
    }

    fn sent(&self) -> Sent {
        self.sent
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    /// What was sent once something was, or nothing after [`PASS_WAIT`].
    async fn sent_within_the_wait(&self) -> Sent {
        let _ = tokio::time::timeout(PASS_WAIT, async {
            while self.sent().is_empty() {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await;
        self.sent()
    }
}

#[async_trait::async_trait]
impl meerkat_core::agent::CommsRuntime for GatedTransport {
    fn inbox_notify(&self) -> Arc<crate::tokio::sync::Notify> {
        self.notify.clone()
    }

    fn peer_interaction_handle(&self) -> Option<Arc<dyn PeerInteractionHandle>> {
        Some(self.peer_handle.clone())
    }

    async fn send_peer_input_end_answer(
        &self,
        in_reply_to: meerkat_core::InteractionId,
    ) -> Result<meerkat_core::comms::SendReceipt, meerkat_core::comms::SendError> {
        let corr_id = PeerCorrelationId::from_uuid(in_reply_to.0);
        let Some(owed) = self.peer_handle.end_answer_owed(corr_id) else {
            return Err(meerkat_core::comms::SendError::Validation(
                "no answer is owed".to_string(),
            ));
        };
        self.peer_handle
            .end_answer_claimed(corr_id, owed.addressee)
            .map_err(|error| meerkat_core::comms::SendError::Validation(error.to_string()))?;
        // The transport: the entry is claimed by now, as in production.
        let _ = self.claimed.send(corr_id);
        if let Ok(permit) = self.gate.acquire().await {
            permit.forget();
        }
        self.sent
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push((corr_id, owed.addressee, owed.outcome));
        Ok(meerkat_core::comms::SendReceipt::PeerResponseSent {
            envelope_id: uuid::Uuid::new_v4(),
            in_reply_to,
            delivery: meerkat_core::comms::PeerDeliveryOutcome::Queued,
        })
    }
}

/// A mob-side consumer of the session's signals that refuses every one, so
/// the session's own transition of an end is not applied.
struct RefusingSignals;

/// The mob's instance in the seam composition the rows' consumers stand in
/// for.
fn mob_instance_id() -> &'static meerkat_machine_schema::identity::MachineInstanceId {
    static ID: std::sync::OnceLock<meerkat_machine_schema::identity::MachineInstanceId> =
        std::sync::OnceLock::new();
    ID.get_or_init(|| {
        meerkat_machine_schema::identity::MachineInstanceId::parse("mob")
            .expect("canonical instance id")
    })
}

#[async_trait::async_trait]
impl crate::composition::SignalConsumerSurface for RefusingSignals {
    fn instance_id(&self) -> &meerkat_machine_schema::identity::MachineInstanceId {
        mob_instance_id()
    }

    async fn receive_signal(
        &self,
        _variant: meerkat_machine_schema::identity::SignalVariantId,
        _projected_fields: Vec<(
            meerkat_machine_schema::identity::FieldId,
            crate::composition::OwnedFieldValue,
        )>,
    ) -> Result<(), crate::composition::ConsumerError> {
        Err(crate::composition::ConsumerError::new(
            "refused_signal",
            "the row's consumer refuses every signal",
        ))
    }
}

async fn refuse_the_sessions_signals(machine: &MeerkatMachine, session_id: &SessionId) {
    consume_the_sessions_signals_with(machine, session_id, RefusingSignals).await;
}

async fn consume_the_sessions_signals_with<C>(
    machine: &MeerkatMachine,
    session_id: &SessionId,
    consumer: C,
) where
    C: crate::composition::SignalConsumerSurface + 'static,
{
    let schema = meerkat_machine_schema::catalog::meerkat_mob_seam_composition();
    let table = crate::composition::RouteTable::from_schema(&schema).expect("catalog routes");
    let dispatcher: crate::composition::CatalogCompositionSignalDispatcher<
        crate::meerkat_machine::composition::MeerkatSeamSignal,
    > = crate::composition::CatalogCompositionSignalDispatcher::new(schema.name.clone(), table)
        .with_consumer(Arc::new(consumer));
    machine
        .set_session_composition_signal_dispatcher_for_test(session_id, Arc::new(dispatcher))
        .await;
}

/// A mob-side consumer of the session's signals that panics, so the task
/// that applies the session's own transition of an end ends there.
struct PanickingSignals;

#[async_trait::async_trait]
impl crate::composition::SignalConsumerSurface for PanickingSignals {
    fn instance_id(&self) -> &meerkat_machine_schema::identity::MachineInstanceId {
        mob_instance_id()
    }

    async fn receive_signal(
        &self,
        _variant: meerkat_machine_schema::identity::SignalVariantId,
        _projected_fields: Vec<(
            meerkat_machine_schema::identity::FieldId,
            crate::composition::OwnedFieldValue,
        )>,
    ) -> Result<(), crate::composition::ConsumerError> {
        panic!("the row's consumer ends the task that asked it")
    }
}

async fn destroy(machine: &Arc<MeerkatMachine>, session_id: &SessionId) -> Result<usize, String> {
    let runtime_id = MeerkatMachine::logical_runtime_id(session_id);
    crate::traits::RuntimeControlPlane::destroy(machine.as_ref(), &runtime_id)
        .await
        .map(|report| report.inputs_abandoned)
        .map_err(|error| error.to_string())
}

/// A DESTROY WHOSE ARCHIVAL FAILS AFTER ITS COMMIT. A store-backed session
/// holds a queued peer message. Its destroy abandons the message and commits
/// that durably; the archival of the ended input then fails, and the destroy
/// answers that failure. The message's end is in the store, so its sender is
/// owed the answer and is sent it, once, although the destroy failed.
#[tokio::test]
async fn a_destroy_whose_archival_fails_after_its_commit_sends_what_it_owes() {
    let store = Arc::new(crate::store::InMemoryRuntimeStore::new());
    let machine = Arc::new(
        MeerkatMachine::persistent_without_blobs(
            Arc::clone(&store) as Arc<dyn crate::store::RuntimeStore>
        )
        .expect("a store-backed machine"),
    );
    let (session_id, handle) = idle_session(&machine).await;
    let runtime = RecordingAnswers::installed(&machine, &session_id, &handle).await;
    let sender = PeerId::new();
    let message = PeerCorrelationId::new();
    let (_input, _waiter) = admit(
        &machine,
        &session_id,
        &handle,
        Kind::Message,
        message,
        sender,
    )
    .await;
    {
        let driver = driver_of(&machine, &session_id).await;
        let mut guard = driver.lock().await;
        let crate::meerkat_machine::DriverEntry::Persistent(persistent) = &mut *guard else {
            panic!("a store-backed machine drives its sessions persistently");
        };
        persistent.force_lifecycle_archive_failure_for_test = true;
    }

    let destroyed = destroy(&machine, &session_id).await;
    assert!(
        matches!(&destroyed, Err(error) if error.contains("destroy_terminal_archive")),
        "the failed archival is the destroy's answer: {destroyed:?}"
    );
    assert_eq!(
        (runtime.sent(), handle.end_answer_owed(message)),
        (
            vec![(message, sender, PeerInputEndOutcome::EndedWithoutRun)],
            None,
        ),
        "after the destroy whose archival failed: (answers sent, still owed for the message)"
    );
}

/// A DESTROY WHOSE SESSION TRANSITION IS NOT APPLIED. The session's signals
/// are refused, so the destroy's own transition fails after the destroy
/// committed, and the destroy answers that failure. The queued peer message
/// it ended is answered all the same, once.
#[tokio::test]
async fn a_destroy_whose_session_transition_is_not_applied_sends_what_it_owes() {
    let machine = Arc::new(MeerkatMachine::ephemeral());
    let (session_id, handle) = idle_session(&machine).await;
    let runtime = RecordingAnswers::installed(&machine, &session_id, &handle).await;
    let sender = PeerId::new();
    let message = PeerCorrelationId::new();
    let (_input, _waiter) = admit(
        &machine,
        &session_id,
        &handle,
        Kind::Message,
        message,
        sender,
    )
    .await;
    refuse_the_sessions_signals(&machine, &session_id).await;

    let destroyed = destroy(&machine, &session_id).await;
    assert!(
        matches!(&destroyed, Err(error) if error.contains("the row's consumer refuses every signal")),
        "the refused signal is the destroy's answer: {destroyed:?}"
    );
    assert_eq!(
        (runtime.sent(), handle.end_answer_owed(message)),
        (
            vec![(message, sender, PeerInputEndOutcome::EndedWithoutRun)],
            None,
        ),
        "after the destroy whose transition was not applied: (answers sent, still owed for the \
         message)"
    );
}

/// A DESTROY WHOSE TASK ENDS BEFORE IT ANSWERS. The consumer of the
/// session's signals panics, so the destroy's task ends after the destroy
/// committed and before it answered: its caller is told that the task
/// ended. The pass the destroy owed is started as the task's state is
/// dropped, and the queued peer message it ended is answered, once.
#[tokio::test]
async fn a_destroy_whose_task_ends_before_it_answers_still_sends_what_it_owes() {
    let machine = Arc::new(MeerkatMachine::ephemeral());
    let (session_id, handle) = idle_session(&machine).await;
    let runtime = RecordingAnswers::installed(&machine, &session_id, &handle).await;
    let sender = PeerId::new();
    let message = PeerCorrelationId::new();
    let (_input, _waiter) = admit(
        &machine,
        &session_id,
        &handle,
        Kind::Message,
        message,
        sender,
    )
    .await;
    consume_the_sessions_signals_with(&machine, &session_id, PanickingSignals).await;

    let destroyed = destroy(&machine, &session_id).await;
    assert!(
        matches!(&destroyed, Err(error) if error.contains("the runtime destroy task ended before it answered")),
        "the ended task is the destroy's answer: {destroyed:?}"
    );
    let _ = tokio::time::timeout(PASS_WAIT, async {
        while runtime.sent().is_empty() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await;
    tokio::time::sleep(PASS_SETTLE).await;
    assert_eq!(
        (runtime.sent(), handle.end_answer_owed(message)),
        (
            vec![(message, sender, PeerInputEndOutcome::EndedWithoutRun)],
            None,
        ),
        "after the destroy whose task ended: (answers sent, still owed for the message)"
    );
}

/// A DESTROY WHOSE CALLER IS DROPPED. The destroy's pass has claimed the
/// answer for a queued peer message and awaits the transport when the future
/// that called the destroy is dropped. The transport then returns: the
/// answer is sent, once. The pass is the destroy's, not its caller's.
#[tokio::test]
async fn a_destroy_whose_caller_is_dropped_still_sends_what_it_owes() {
    let machine = Arc::new(MeerkatMachine::ephemeral());
    let (session_id, handle) = idle_session(&machine).await;
    let (runtime, mut claims) = GatedTransport::installed(&machine, &session_id, &handle).await;
    let sender = PeerId::new();
    let message = PeerCorrelationId::new();
    let (_input, _waiter) = admit(
        &machine,
        &session_id,
        &handle,
        Kind::Message,
        message,
        sender,
    )
    .await;

    let caller = tokio::spawn({
        let machine = Arc::clone(&machine);
        let session_id = session_id.clone();
        async move { destroy(&machine, &session_id).await }
    });
    let claimed = tokio::time::timeout(BOUND, claims.recv())
        .await
        .expect("the destroy's pass reaches the transport")
        .expect("the transport reports the claimed answer");
    assert_eq!(claimed, message, "the answer the pass claimed");
    caller.abort();
    let dropped = caller.await;
    assert!(
        dropped.as_ref().is_err_and(|error| error.is_cancelled()),
        "the destroy's caller is dropped while the pass awaits the transport: {dropped:?}"
    );
    runtime.gate.add_permits(1);

    assert_eq!(
        runtime.sent_within_the_wait().await,
        vec![(message, sender, PeerInputEndOutcome::EndedWithoutRun)],
        "answers sent after the transport returned, with the destroy's caller gone"
    );
}

/// A RETIRED SWEEP WHOSE CALLER IS DROPPED. A committed round of a run
/// applied a peer message; the runtime is retired, the run is cancelled and
/// the record stands marked. The retired sweep ends the session for the
/// mark and its pass claims the answer; the future that called the sweep is
/// dropped while the pass awaits the transport. The transport then returns:
/// the answer is sent, once. The pass is the sweep's, not its caller's.
#[tokio::test]
async fn a_retired_sweep_whose_caller_is_dropped_still_sends_what_it_owes() {
    let machine = Arc::new(MeerkatMachine::ephemeral());
    let session_id = SessionId::new();
    let (started, mut starts) = crate::tokio::sync::mpsc::unbounded_channel();
    let release = Arc::new(crate::tokio::sync::Semaphore::new(0));
    machine
        .register_session_with_executor(
            session_id.clone(),
            Box::new(CancelledWhenReleased {
                started,
                release: Arc::clone(&release),
            }),
        )
        .await
        .expect("register the session with its executor");
    let handle = peer_handle(&machine, &session_id).await;
    let (runtime, mut claims) = GatedTransport::installed(&machine, &session_id, &handle).await;
    let authority = authority_of(&machine, &session_id).await;
    let sender = PeerId::new();
    let message = PeerCorrelationId::new();
    let (input_id, _waiter) = admit(
        &machine,
        &session_id,
        &handle,
        Kind::Message,
        message,
        sender,
    )
    .await;
    let (run_id, _taken) = tokio::time::timeout(BOUND, starts.recv())
        .await
        .expect("a run takes the input")
        .expect("the executor reports its run");
    {
        let driver = driver_of(&machine, &session_id).await;
        let mut guard = tokio::time::timeout(BOUND, driver.lock())
            .await
            .expect("the driver is free while the run is in flight");
        match &mut *guard {
            crate::meerkat_machine::DriverEntry::Ephemeral(driver) => driver
                .apply_input(&input_id, &run_id)
                .expect("a committed round applies the input"),
            _ => panic!("expected the ephemeral driver"),
        }
    }
    let runtime_id = MeerkatMachine::logical_runtime_id(&session_id);
    crate::traits::RuntimeControlPlane::retire(machine.as_ref(), &runtime_id)
        .await
        .expect("retire");
    release.add_permits(1);
    tokio::time::timeout(BOUND, async {
        while !is_marked(&authority, message) {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("the cancelled run marks the record");
    assert_eq!(
        (handle.end_answer_owed(message), runtime.sent()),
        (None, Vec::new()),
        "before the sweep: (an answer owed, answers sent)"
    );

    let caller = tokio::spawn({
        let machine = Arc::clone(&machine);
        let session_id = session_id.clone();
        async move {
            machine
                .abandon_retired_pending_inputs(&session_id, "retired cleanup")
                .await
                .map_err(|error| error.to_string())
        }
    });
    let claimed = tokio::time::timeout(BOUND, claims.recv())
        .await
        .expect("the sweep's pass reaches the transport")
        .expect("the transport reports the claimed answer");
    assert_eq!(claimed, message, "the answer the pass claimed");
    caller.abort();
    let dropped = caller.await;
    assert!(
        dropped.as_ref().is_err_and(|error| error.is_cancelled()),
        "the sweep's caller is dropped while the pass awaits the transport: {dropped:?}"
    );
    runtime.gate.add_permits(1);

    assert_eq!(
        runtime.sent_within_the_wait().await,
        vec![(message, sender, PeerInputEndOutcome::EndedUnfinished)],
        "answers sent after the transport returned, with the sweep's caller gone"
    );
}

/// THE CONTROL: A DESTROY WHOSE COMMIT FAILS. The store refuses the
/// destroy's durable commit. The store then holds the queued peer message as
/// it was, and a registration loaded from it may still run it: nothing is
/// sent, at the destroy or after it. The registration needs a durability
/// reload, and one degraded by a commit that did not land refuses the claim
/// of the answer its sweep left in memory, like every other input.
#[tokio::test]
async fn a_destroy_whose_commit_fails_sends_nothing_and_refuses_the_claim() {
    let store = Arc::new(crate::store::InMemoryRuntimeStore::new());
    let machine = Arc::new(
        MeerkatMachine::persistent_without_blobs(
            Arc::clone(&store) as Arc<dyn crate::store::RuntimeStore>
        )
        .expect("a store-backed machine"),
    );
    let (session_id, handle) = idle_session(&machine).await;
    let runtime = RecordingAnswers::installed(&machine, &session_id, &handle).await;
    let sender = PeerId::new();
    let message = PeerCorrelationId::new();
    let (input_id, _waiter) = admit(
        &machine,
        &session_id,
        &handle,
        Kind::Message,
        message,
        sender,
    )
    .await;

    store.fail_next_machine_lifecycle_commit();
    let destroyed = destroy(&machine, &session_id).await;
    assert!(
        matches!(&destroyed, Err(error) if error.contains("destroy persist failed")),
        "the refused commit is the destroy's answer: {destroyed:?}"
    );
    tokio::time::sleep(PASS_SETTLE).await;
    let row = crate::store::RuntimeStore::load_input_state(
        store.as_ref(),
        &MeerkatMachine::logical_runtime_id(&session_id),
        &input_id,
    )
    .await
    .expect("read the message's row in the store")
    .map(|row| format!("{:?}", row.seed.phase));
    let claim = handle
        .end_answer_claimed(message, sender)
        .map_err(|error| error.to_string());
    assert!(
        matches!(&claim, Err(error) if error.contains("durability reload required")),
        "a registration degraded by a commit that did not land refuses the claim: {claim:?}"
    );
    assert_eq!(
        (
            runtime.sent(),
            row,
            handle.end_answer_owed(message).is_some(),
        ),
        (Vec::new(), Some("Queued".to_string()), true),
        "after the destroy whose commit failed: (answers sent, the message's row in the store, \
         the sweep's answer still held in memory)"
    );
}

/// DEGRADED AFTER A COMMITTED END: ONLY THE CLAIM IS APPLIED, AND THE PASS
/// RUNS ONCE. A store-backed session's destroy commits and its archival
/// fails, so the registration needs a durability reload. The transport
/// refuses the answer before the claim, so the answer stays owed and every
/// pass over it asks the transport once.
///
/// - The destroy's pass ran once.
/// - Every other input of the session's peer handle is refused for the
///   reload the registration needs: a new message's record and a new
///   request's record, by name.
/// - The claim of the owed answer is applied, once.
#[tokio::test]
async fn a_registration_degraded_after_a_committed_end_applies_the_claim_and_nothing_else() {
    let store = Arc::new(crate::store::InMemoryRuntimeStore::new());
    let machine = Arc::new(
        MeerkatMachine::persistent_without_blobs(
            Arc::clone(&store) as Arc<dyn crate::store::RuntimeStore>
        )
        .expect("a store-backed machine"),
    );
    let (session_id, handle) = idle_session(&machine).await;
    let runtime = RefusingBeforeTheClaim::installed(&machine, &session_id, &handle).await;
    let sender = PeerId::new();
    let message = PeerCorrelationId::new();
    let (_input, _waiter) = admit(
        &machine,
        &session_id,
        &handle,
        Kind::Message,
        message,
        sender,
    )
    .await;
    fail_the_next_archival(&machine, &session_id).await;

    let destroyed = destroy(&machine, &session_id).await;
    assert!(
        matches!(&destroyed, Err(error) if error.contains("destroy_terminal_archive")),
        "the failed archival is the destroy's answer: {destroyed:?}"
    );
    fn refused<T, E: std::fmt::Display>(answer: Result<T, E>) -> bool {
        answer
            .err()
            .is_some_and(|error| error.to_string().contains("durability reload required"))
    }
    assert_eq!(
        (
            runtime.passes().await,
            handle.end_answer_owed(message).is_some(),
            refused(handle.message_received(PeerCorrelationId::new(), sender)),
            refused(handle.request_received(
                PeerCorrelationId::new(),
                meerkat_core::types::HandlingMode::Queue,
                sender,
            )),
        ),
        (1, true, true, true),
        "after the destroy whose archival failed: (passes run, the answer still owed, a new \
         message's record refused for the reload, a new request's record refused for it)"
    );
    assert_eq!(
        (
            handle
                .end_answer_claimed(message, sender)
                .map_err(|error| error.to_string()),
            handle.end_answer_owed(message),
            handle.end_answer_claimed(message, sender).is_err(),
        ),
        (Ok(()), None, true),
        "(the claim of the owed answer, what is owed after it, a second claim refused)"
    );
}

/// Make the session's next archival of ended inputs fail, after the commit
/// it follows.
async fn fail_the_next_archival(machine: &Arc<MeerkatMachine>, session_id: &SessionId) {
    let driver = driver_of(machine, session_id).await;
    let mut guard = driver.lock().await;
    let crate::meerkat_machine::DriverEntry::Persistent(persistent) = &mut *guard else {
        panic!("a store-backed machine drives its sessions persistently");
    };
    persistent.force_lifecycle_archive_failure_for_test = true;
}

/// A store-backed machine, its store, and one idle session that accepted a
/// plain peer message from `sender`.
struct StoreBackedWithAMessage {
    store: Arc<crate::store::InMemoryRuntimeStore>,
    machine: Arc<MeerkatMachine>,
    session_id: SessionId,
    handle: Arc<dyn PeerInteractionHandle>,
    runtime: Arc<RecordingAnswers>,
    sender: PeerId,
    message: PeerCorrelationId,
    input_id: InputId,
}

impl StoreBackedWithAMessage {
    async fn new() -> Self {
        let store = Arc::new(crate::store::InMemoryRuntimeStore::new());
        let machine = Arc::new(
            MeerkatMachine::persistent_without_blobs(
                Arc::clone(&store) as Arc<dyn crate::store::RuntimeStore>
            )
            .expect("a store-backed machine"),
        );
        let (session_id, handle) = idle_session(&machine).await;
        let runtime = RecordingAnswers::installed(&machine, &session_id, &handle).await;
        let sender = PeerId::new();
        let message = PeerCorrelationId::new();
        let (input_id, _waiter) = admit(
            &machine,
            &session_id,
            &handle,
            Kind::Message,
            message,
            sender,
        )
        .await;
        Self {
            store,
            machine,
            session_id,
            handle,
            runtime,
            sender,
            message,
            input_id,
        }
    }

    /// The phase the store's own row of the message holds.
    async fn store_row(&self) -> Option<String> {
        crate::store::RuntimeStore::load_input_state(
            self.store.as_ref(),
            &MeerkatMachine::logical_runtime_id(&self.session_id),
            &self.input_id,
        )
        .await
        .expect("read the message's row in the store")
        .map(|row| format!("{:?}", row.seed.phase))
    }

    /// Start a destroy in a task of its own: its caller.
    fn destroy_in_a_task(&self) -> tokio::task::JoinHandle<Result<usize, String>> {
        tokio::spawn({
            let machine = Arc::clone(&self.machine);
            let session_id = self.session_id.clone();
            async move { destroy(&machine, &session_id).await }
        })
    }
}

/// A PASS THAT STARTS WHILE A LATER END IS BETWEEN ITS ABANDONMENT AND ITS
/// COMMIT. A destroy has abandoned a queued peer message in memory, which
/// makes its answer owed there, and waits for its store commit. A pass of
/// another end starts in between. The pass takes its list under the
/// session's mutation gate, which the destroy holds, so it does not see the
/// destroy's entry before the destroy has finished. The commit then fails:
/// the store holds the message queued and the registration needs a
/// durability reload. The pass then either ends on that degradation while
/// the destroy still holds the gate, with no list, or gets the gate first
/// and has its claim refused; the row does not tell the two apart, and each
/// has a row of its own
/// ([`a_pass_that_meets_a_held_gate_on_a_session_needing_an_ordinary_reload_ends_at_once`],
/// [`a_destroy_whose_commit_fails_sends_nothing_and_refuses_the_claim`]).
/// Either way nothing is sent for an end the store does not hold.
#[tokio::test]
async fn a_pass_that_starts_before_a_later_ends_commit_sends_nothing_for_that_end() {
    let session = StoreBackedWithAMessage::new().await;
    let held = session.store.hold_next_machine_lifecycle_commit();
    session.store.fail_next_machine_lifecycle_commit();
    let destroying = session.destroy_in_a_task();
    tokio::time::timeout(BOUND, held.reached())
        .await
        .expect("the destroy reaches its store commit");
    assert!(
        session.handle.end_answer_owed(session.message).is_some(),
        "the destroy's abandonment made the answer owed in memory before its commit"
    );

    let mut pass = session
        .machine
        .owed_peer_end_answer_pass(&session.session_id)
        .await;
    pass.owe();
    let passing = tokio::spawn(async move { pass.release().await });
    tokio::time::sleep(PASS_SETTLE).await;
    let sent_before_the_commit_answered = session.runtime.sent();

    held.release();
    let destroyed = tokio::time::timeout(BOUND, destroying)
        .await
        .expect("the destroy returns")
        .expect("the destroy's caller is not dropped");
    tokio::time::timeout(BOUND, passing)
        .await
        .expect("the pass returns")
        .expect("the pass's task is not dropped");
    assert!(
        matches!(&destroyed, Err(error) if error.contains("destroy persist failed")),
        "the refused commit is the destroy's answer: {destroyed:?}"
    );
    assert_eq!(
        (
            sent_before_the_commit_answered,
            session.runtime.sent(),
            session.store_row().await,
        ),
        (Vec::new(), Vec::new(), Some("Queued".to_string())),
        "(answers sent while the destroy waited for its commit, answers sent after the commit \
         failed, the message's row in the store)"
    );
}

/// A PASS WHOSE WAIT FOR THE GATE OUTLASTS ITS BOUND. Another holder keeps
/// the session's mutation gate for longer than the pass's bound. The pass
/// waits for the gate to take its list, the bound is reached, and the pass
/// ends: it has asked the transport for nothing, and what was owed is
/// still owed. Once the gate is free the next pass sends.
#[tokio::test]
async fn a_pass_that_waits_for_the_gate_past_its_bound_sends_nothing_and_leaves_what_is_owed() {
    let machine = Arc::new(MeerkatMachine::ephemeral());
    let (session_id, handle) = idle_session(&machine).await;
    let runtime = RefusingBeforeTheClaim::installed(&machine, &session_id, &handle).await;
    let sender = PeerId::new();
    let message = PeerCorrelationId::new();
    let (_input, _waiter) = admit(
        &machine,
        &session_id,
        &handle,
        Kind::Message,
        message,
        sender,
    )
    .await;
    destroy(&machine, &session_id)
        .await
        .expect("the destroy succeeds");
    let after_the_destroy = runtime.passes().await;

    let gate = machine
        .session_mutation_gate(&session_id)
        .await
        .expect("the session's mutation gate");
    let held = gate
        .lock_settled(crate::meerkat_machine::session_mutation_gate::SettledGateWait::TestFixture)
        .await;
    let mut pass = machine.owed_peer_end_answer_pass(&session_id).await;
    pass.owe();
    tokio::time::timeout(BOUND, pass.release())
        .await
        .expect("the pass ends at its bound");
    let while_the_gate_was_held = runtime.passes().await;
    let still_owed = handle.end_answer_owed(message).is_some();

    drop(held);
    let mut pass = machine.owed_peer_end_answer_pass(&session_id).await;
    pass.owe();
    pass.release().await;
    let after_the_gate_was_free = runtime.passes().await;

    assert_eq!(
        (
            after_the_destroy,
            while_the_gate_was_held,
            still_owed,
            after_the_gate_was_free,
        ),
        (1, 1, true, 2),
        "the transport was asked: (by the destroy's pass, by the pass that waited for the gate \
         past its bound), the answer still owed after it, (by the next pass, the gate free)"
    );
}

/// A store-backed session whose destroy ended a queued plain peer message,
/// with a transport that refuses every answer before it claims it: the
/// destroy succeeded, its own pass asked the transport once, and the answer
/// is still owed.
async fn destroyed_with_its_answer_left_owed() -> (
    Arc<MeerkatMachine>,
    SessionId,
    Arc<dyn PeerInteractionHandle>,
    Arc<RefusingBeforeTheClaim>,
    PeerCorrelationId,
) {
    let store = Arc::new(crate::store::InMemoryRuntimeStore::new());
    let machine = Arc::new(
        MeerkatMachine::persistent_without_blobs(store as Arc<dyn crate::store::RuntimeStore>)
            .expect("a store-backed machine"),
    );
    let (session_id, handle) = idle_session(&machine).await;
    let runtime = RefusingBeforeTheClaim::installed(&machine, &session_id, &handle).await;
    let message = PeerCorrelationId::new();
    let (_input, _waiter) = admit(
        &machine,
        &session_id,
        &handle,
        Kind::Message,
        message,
        PeerId::new(),
    )
    .await;
    let destroyed = destroy(&machine, &session_id).await;
    assert_eq!(
        (destroyed.is_ok(), handle.end_answer_owed(message).is_some()),
        (true, true),
        "(the destroy succeeded, its answer is still owed)"
    );
    (machine, session_id, handle, runtime, message)
}

/// A PASS THAT MEETS A HELD GATE ON A SESSION THAT NEEDS AN ORDINARY RELOAD.
/// Another holder keeps the session's mutation gate, and the session has
/// degraded by a failure that followed no committed end. Every claim would
/// be refused there, so the pass does not wait: it ends at once, well
/// inside its bound, has asked the transport for nothing, and what was owed
/// is still owed.
#[tokio::test]
async fn a_pass_that_meets_a_held_gate_on_a_session_needing_an_ordinary_reload_ends_at_once() {
    let (machine, session_id, handle, runtime, message) =
        destroyed_with_its_answer_left_owed().await;
    let after_the_destroy = runtime.passes().await;

    let gate = machine
        .session_mutation_gate(&session_id)
        .await
        .expect("the session's mutation gate");
    let held = gate
        .lock_settled(crate::meerkat_machine::session_mutation_gate::SettledGateWait::TestFixture)
        .await;
    assert!(
        machine
            .force_session_durability_reload_required_for_test(&session_id)
            .await,
        "the session degrades by a failure that followed no committed end"
    );
    let mut pass = machine.owed_peer_end_answer_pass(&session_id).await;
    pass.owe();
    let ended_at_once = tokio::time::timeout(Duration::from_secs(2), pass.release())
        .await
        .is_ok();
    let while_the_gate_was_held = runtime.passes().await;
    let still_owed = handle.end_answer_owed(message).is_some();
    drop(held);

    assert_eq!(
        (
            after_the_destroy,
            ended_at_once,
            while_the_gate_was_held,
            still_owed,
        ),
        (1, true, 1, true),
        "(the transport was asked by the destroy's pass, the pass that met the held gate ended \
         within two seconds, the transport was asked by then, the answer is still owed)"
    );
}

/// A PASS THAT MEETS A HELD GATE AFTER A COMMITTED END. A destroy ends a
/// queued peer message; its commit lands and the archival after it fails,
/// so the session needs a durability reload and still applies the claim of
/// the answer it owes. A third holder was already waiting for the session's
/// mutation gate and gets it as the destroy lets go, before the destroy's
/// pass asks for it. The pass waits for the gate: no later pass comes
/// before the registration is discarded at its reload. While the holder
/// keeps the gate nothing is sent and the destroy has not answered; once
/// the holder lets go, inside the pass's bound, the pass takes its list and
/// the sender is answered, once.
#[tokio::test]
async fn a_pass_that_meets_a_held_gate_after_a_committed_end_waits_and_answers_the_sender() {
    let session = StoreBackedWithAMessage::new().await;
    fail_the_next_archival(&session.machine, &session.session_id).await;
    let held_commit = session.store.hold_next_machine_lifecycle_commit();
    let destroying = session.destroy_in_a_task();
    tokio::time::timeout(BOUND, held_commit.reached())
        .await
        .expect("the destroy reaches its store commit");

    // The third holder queues for the gate while the destroy holds it across
    // its commit, so the gate is handed to it as the destroy lets go.
    let gate = session
        .machine
        .session_mutation_gate(&session.session_id)
        .await
        .expect("the session's mutation gate");
    let (got_the_gate, mut holding) = crate::tokio::sync::mpsc::unbounded_channel();
    let let_go = Arc::new(crate::tokio::sync::Semaphore::new(0));
    let third_holder = tokio::spawn({
        let let_go = Arc::clone(&let_go);
        async move {
            let held = gate
                .lock_settled(
                    crate::meerkat_machine::session_mutation_gate::SettledGateWait::TestFixture,
                )
                .await;
            let _ = got_the_gate.send(());
            if let Ok(permit) = let_go.acquire().await {
                permit.forget();
            }
            drop(held);
        }
    });
    tokio::time::sleep(PASS_SETTLE).await;
    assert!(
        holding.try_recv().is_err(),
        "the destroy holds the gate across its commit: the third holder waits behind it"
    );

    held_commit.release();
    tokio::time::timeout(BOUND, holding.recv())
        .await
        .expect("the third holder gets the gate as the destroy lets go")
        .expect("the third holder reports the gate");
    tokio::time::sleep(PASS_SETTLE).await;
    let sent_while_the_gate_was_held = session.runtime.sent();
    let the_destroy_waited_for_its_pass = !destroying.is_finished();

    let_go.add_permits(1);
    let destroyed = tokio::time::timeout(BOUND, destroying)
        .await
        .expect("the destroy returns once its pass has run")
        .expect("the destroy's caller is not dropped");
    tokio::time::timeout(BOUND, third_holder)
        .await
        .expect("the third holder ends")
        .expect("the third holder's task is not dropped");
    assert_eq!(
        (
            sent_while_the_gate_was_held,
            the_destroy_waited_for_its_pass,
            destroyed.is_err(),
            session.runtime.sent(),
            session.handle.end_answer_owed(session.message),
            session.store_row().await,
        ),
        (
            Vec::new(),
            true,
            true,
            vec![(
                session.message,
                session.sender,
                PeerInputEndOutcome::EndedWithoutRun
            )],
            None,
            Some("Abandoned".to_string()),
        ),
        "(answers sent while the third holder kept the gate, the destroy was still waiting for \
         its pass then, the destroy failed, answers sent once the holder let go, still owed for \
         the message, the message's row in the store)"
    );
}

/// A DESTROY WHOSE CALLER IS DROPPED WHILE THE DESTROY IS IN FLIGHT. The
/// destroy's task waits for its store commit when the future that called
/// the destroy is dropped. The commit then lands: the destroy goes on in
/// its own task, and the pass it owes at that commit sends the answer for
/// the queued peer message it ended, once.
#[tokio::test]
async fn a_destroy_whose_caller_is_dropped_before_its_commit_still_sends_what_it_owes() {
    let session = StoreBackedWithAMessage::new().await;
    let held = session.store.hold_next_machine_lifecycle_commit();
    let caller = session.destroy_in_a_task();
    tokio::time::timeout(BOUND, held.reached())
        .await
        .expect("the destroy reaches its store commit");
    caller.abort();
    let dropped = caller.await;
    assert!(
        dropped.as_ref().is_err_and(|error| error.is_cancelled()),
        "the destroy's caller is dropped while the destroy waits for its commit: {dropped:?}"
    );
    assert_eq!(
        session.runtime.sent(),
        Vec::new(),
        "answers sent before the commit landed"
    );

    held.release();
    let _ = tokio::time::timeout(PASS_WAIT, async {
        while session.runtime.sent().is_empty() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await;
    tokio::time::sleep(PASS_SETTLE).await;
    assert_eq!(
        (
            session.runtime.sent(),
            session.handle.end_answer_owed(session.message),
            session.store_row().await,
        ),
        (
            vec![(
                session.message,
                session.sender,
                PeerInputEndOutcome::EndedWithoutRun
            )],
            None,
            Some("Abandoned".to_string()),
        ),
        "after the commit landed, with the destroy's caller gone: (answers sent, still owed for \
         the message, the message's row in the store)"
    );
}

/// A RETIRED SWEEP WHOSE CALLER IS DROPPED WHILE THE SWEEP IS IN FLIGHT. A
/// retired runtime's machine holds a peer message's record marked. The
/// sweep's durable step runs in work of its own, which holds the pass, and
/// waits for its store commit when the future that called the sweep is
/// dropped. The commit then lands: the pass is owed there, nobody is left to
/// take it back, and it starts as the work's result is dropped. The
/// unfinished answer is sent, once.
#[tokio::test]
async fn a_retired_sweep_whose_caller_is_dropped_before_its_commit_still_sends_what_it_owes() {
    let super::failing_ends::RetiredWithAMarkedRecord {
        session,
        sender,
        message,
    } = super::failing_ends::RetiredWithAMarkedRecord::new().await;
    let held = session.store.hold_next_machine_lifecycle_commit();
    let caller = tokio::spawn({
        let machine = Arc::clone(&session.machine);
        let session_id = session.session_id.clone();
        async move {
            machine
                .abandon_retired_pending_inputs(&session_id, "retired cleanup")
                .await
                .map_err(|error| error.to_string())
        }
    });
    tokio::time::timeout(BOUND, held.reached())
        .await
        .expect("the sweep reaches its store commit");
    caller.abort();
    let dropped = caller.await;
    assert!(
        dropped.as_ref().is_err_and(|error| error.is_cancelled()),
        "the sweep's caller is dropped while the sweep waits for its commit: {dropped:?}"
    );
    assert_eq!(
        session.runtime.sent(),
        Vec::new(),
        "answers sent before the commit landed"
    );

    held.release();
    let _ = tokio::time::timeout(PASS_WAIT, async {
        while session.runtime.sent().is_empty() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await;
    tokio::time::sleep(PASS_SETTLE).await;
    assert_eq!(
        (
            session.runtime.sent(),
            session.handle.end_answer_owed(message),
        ),
        (
            vec![(message, sender, PeerInputEndOutcome::EndedUnfinished)],
            None,
        ),
        "after the commit landed, with the sweep's caller gone: (answers sent, still owed for \
         the message)"
    );
}

/// A runtime whose transport refuses every answer before it claims it, so
/// the answer stays owed: each pass over it asks this runtime once, and the
/// count of asks is the count of passes.
struct RefusingBeforeTheClaim {
    notify: Arc<crate::tokio::sync::Notify>,
    peer_handle: Arc<dyn PeerInteractionHandle>,
    asked: std::sync::atomic::AtomicUsize,
}

impl RefusingBeforeTheClaim {
    async fn installed(
        machine: &Arc<MeerkatMachine>,
        session_id: &SessionId,
        peer_handle: &Arc<dyn PeerInteractionHandle>,
    ) -> Arc<Self> {
        let runtime = Arc::new(Self {
            notify: Arc::new(crate::tokio::sync::Notify::new()),
            peer_handle: Arc::clone(peer_handle),
            asked: std::sync::atomic::AtomicUsize::new(0),
        });
        machine
            .test_authorize_direct_comms_drain_runtime(session_id, runtime.clone())
            .await
            .expect("the drain's runtime is installed");
        runtime
    }

    /// The passes run so far, read once any detached one had time to run.
    async fn passes(&self) -> usize {
        tokio::time::sleep(PASS_SETTLE).await;
        self.asked.load(std::sync::atomic::Ordering::SeqCst)
    }
}

#[async_trait::async_trait]
impl meerkat_core::agent::CommsRuntime for RefusingBeforeTheClaim {
    fn inbox_notify(&self) -> Arc<crate::tokio::sync::Notify> {
        self.notify.clone()
    }

    fn peer_interaction_handle(&self) -> Option<Arc<dyn PeerInteractionHandle>> {
        Some(self.peer_handle.clone())
    }

    async fn send_peer_input_end_answer(
        &self,
        _in_reply_to: meerkat_core::InteractionId,
    ) -> Result<meerkat_core::comms::SendReceipt, meerkat_core::comms::SendError> {
        self.asked.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        Err(meerkat_core::comms::SendError::Validation(
            "the row's transport refuses before the claim".to_string(),
        ))
    }
}

/// THE PASS RUNS ONCE. An end releases its pass and then drops it; a caller
/// that goes away drops it without a release. Either way one owed pass is
/// one pass, and a pass that was never owed is none. The answer here stays
/// owed (its transport refuses before the claim), so every pass that runs
/// asks the transport once and the asks count the passes: the destroy's own
/// (its task releases the pass and then drops it), then one released and
/// dropped by the row, one only dropped, and one never owed.
#[tokio::test]
async fn an_owed_pass_runs_once_whether_released_dropped_or_both() {
    let machine = Arc::new(MeerkatMachine::ephemeral());
    let (session_id, handle) = idle_session(&machine).await;
    let runtime = RefusingBeforeTheClaim::installed(&machine, &session_id, &handle).await;
    let sender = PeerId::new();
    let message = PeerCorrelationId::new();
    let (_input, _waiter) = admit(
        &machine,
        &session_id,
        &handle,
        Kind::Message,
        message,
        sender,
    )
    .await;

    destroy(&machine, &session_id)
        .await
        .expect("the destroy succeeds");
    let after_the_destroy = runtime.passes().await;

    let mut pass = machine.owed_peer_end_answer_pass(&session_id).await;
    pass.owe();
    pass.release().await;
    let after_a_release = runtime.passes().await;
    drop(pass);
    let after_the_drop_that_follows = runtime.passes().await;

    let mut pass = machine.owed_peer_end_answer_pass(&session_id).await;
    pass.owe();
    drop(pass);
    let after_a_drop_alone = runtime.passes().await;

    let mut pass = machine.owed_peer_end_answer_pass(&session_id).await;
    pass.release().await;
    drop(pass);
    let after_one_never_owed = runtime.passes().await;

    assert_eq!(
        (
            after_the_destroy,
            after_a_release,
            after_the_drop_that_follows,
            after_a_drop_alone,
            after_one_never_owed,
            handle.end_answer_owed(message).is_some(),
        ),
        (1, 2, 2, 3, 3, true),
        "passes run: (after the destroy, after a release, after the drop that follows it, after \
         a drop alone, after a pass never owed), and the answer still owed"
    );
}
