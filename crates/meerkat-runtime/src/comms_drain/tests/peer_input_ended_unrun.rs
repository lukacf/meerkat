//! The drain's part in the outcome of an accepted peer input that ended
//! before a run finished with it.
//!
//! Receiver: the drain records a plain message's verified sender with the
//! machine (a request's requester is recorded already), and when the runtime
//! ends such an input the answer the machine holds as owed is sent once,
//! with the outcome the machine decided: by the input's completion bridge
//! while the session's handles are open, and by the registration's teardown
//! before it closes them. An input a run took and finished is settled and
//! never answered.
//!
//! Sender: the answer for a plain message is admitted only as a failed
//! terminal reply that names a typed outcome, from the peer the message was
//! sent to, once, and becomes one notice of the sender's own runtime that
//! names that peer and no interaction id, in the words of that outcome.

use super::*;
use meerkat_core::PeerInputEndOutcome;
use meerkat_core::PeerInputEndOutcome::{EndedUnfinished, EndedWithoutRun};
use meerkat_core::interaction::PeerIngressClaimTerminalOutcome as Terminal;
use meerkat_core::lifecycle::core_executor::{CoreApplyOutput, CoreExecutor, CoreExecutorError};
use meerkat_core::lifecycle::run_primitive::{RunApplyBoundary, RunPrimitive};
use meerkat_core::lifecycle::run_receipt::RunBoundaryReceiptDraft;

const BOUND: Duration = Duration::from_secs(30);

/// A comms runtime that serves a fixed queue and answers an ended input as
/// the production runtime does: the machine names the peer the answer is
/// owed to and the outcome, the entry is claimed, and only then is the frame
/// "sent" (recorded here with the peer it went to and the outcome it
/// carried).
struct AnsweringRuntime {
    notify: Arc<tokio::sync::Notify>,
    queue: Arc<TestPeerIngressQueue>,
    peer_handle: Arc<dyn meerkat_core::handles::PeerInteractionHandle>,
    answers: std::sync::Mutex<Vec<(InteractionId, PeerId, PeerInputEndOutcome)>>,
    /// Answers claimed and handed to the transport.
    claimed: std::sync::atomic::AtomicUsize,
    /// A transport the row answers when it chooses: a claimed answer's send
    /// waits for one permit. `None` answers at once.
    transport: Option<Arc<tokio::sync::Semaphore>>,
}

impl AnsweringRuntime {
    fn new(
        candidates: impl IntoIterator<Item = PeerInputCandidate>,
        peer_handle: Arc<dyn meerkat_core::handles::PeerInteractionHandle>,
    ) -> Arc<Self> {
        Self::over(candidates, peer_handle, None)
    }

    /// The same runtime with its transport parked until the row adds a
    /// permit to `transport`.
    fn with_a_parked_transport(
        candidates: impl IntoIterator<Item = PeerInputCandidate>,
        peer_handle: Arc<dyn meerkat_core::handles::PeerInteractionHandle>,
        transport: Arc<tokio::sync::Semaphore>,
    ) -> Arc<Self> {
        Self::over(candidates, peer_handle, Some(transport))
    }

    fn over(
        candidates: impl IntoIterator<Item = PeerInputCandidate>,
        peer_handle: Arc<dyn meerkat_core::handles::PeerInteractionHandle>,
        transport: Option<Arc<tokio::sync::Semaphore>>,
    ) -> Arc<Self> {
        Arc::new(Self {
            notify: Arc::new(tokio::sync::Notify::new()),
            queue: TestPeerIngressQueue::new(candidates),
            peer_handle,
            answers: std::sync::Mutex::new(Vec::new()),
            claimed: std::sync::atomic::AtomicUsize::new(0),
            transport,
        })
    }

    fn answers(&self) -> Vec<(InteractionId, PeerId, PeerInputEndOutcome)> {
        self.answers.lock().expect("answers mutex").clone()
    }

    fn claimed(&self) -> usize {
        self.claimed.load(std::sync::atomic::Ordering::SeqCst)
    }
}

#[async_trait::async_trait]
impl CommsRuntime for AnsweringRuntime {
    fn inbox_notify(&self) -> Arc<tokio::sync::Notify> {
        self.notify.clone()
    }

    fn peer_interaction_handle(
        &self,
    ) -> Option<Arc<dyn meerkat_core::handles::PeerInteractionHandle>> {
        Some(self.peer_handle.clone())
    }

    fn peer_request_response_authority_handle(
        &self,
    ) -> Option<Arc<dyn meerkat_core::handles::PeerInteractionHandle>> {
        Some(self.peer_handle.clone())
    }

    async fn claim_classified_inbox_interaction(
        &self,
    ) -> Result<Option<PeerIngressQueueClaim>, meerkat_core::agent::CommsCapabilityError> {
        Ok(self.queue.claim())
    }

    async fn send_peer_input_end_answer(
        &self,
        in_reply_to: InteractionId,
    ) -> Result<meerkat_core::comms::SendReceipt, SendError> {
        let corr_id = meerkat_core::PeerCorrelationId::from_uuid(in_reply_to.0);
        let Some(owed) = self.peer_handle.end_answer_owed(corr_id) else {
            return Err(SendError::Validation("no answer is owed".to_string()));
        };
        self.peer_handle
            .end_answer_claimed(corr_id, owed.addressee)
            .map_err(|error| SendError::Validation(error.to_string()))?;
        self.claimed
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        // The frame is with the transport from here.
        if let Some(transport) = &self.transport
            && let Ok(answered) = transport.acquire().await
        {
            answered.forget();
        }
        self.answers.lock().expect("answers mutex").push((
            in_reply_to,
            owed.addressee,
            owed.outcome,
        ));
        Ok(meerkat_core::comms::SendReceipt::PeerResponseSent {
            envelope_id: Uuid::new_v4(),
            in_reply_to,
            delivery: meerkat_core::comms::PeerDeliveryOutcome::Queued,
        })
    }
}

async fn peer_handle(
    adapter: &Arc<MeerkatMachine>,
    session_id: &SessionId,
) -> Arc<dyn meerkat_core::handles::PeerInteractionHandle> {
    Arc::clone(
        adapter
            .prepare_bindings(session_id.clone())
            .await
            .expect("the session's bindings")
            .peer_interaction(),
    )
}

/// Wait until `ready` holds, within the bound.
async fn until(what: &str, ready: impl AsyncFn() -> bool) {
    tokio::time::timeout(BOUND, async {
        while !ready().await {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("timed out waiting until {what}"));
}

async fn admitted_inputs(adapter: &Arc<MeerkatMachine>, session_id: &SessionId) -> usize {
    adapter
        .meerkat_machine_spine_snapshot(session_id)
        .await
        .map_or(0, |snapshot| snapshot.ledger.input_count)
}

/// How the runtime ends the two queued peer inputs of the receiver row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum End {
    /// The session lives on and its handles stay open: each input's
    /// completion bridge answers.
    Reset,
    /// The registration is torn down: the teardown answers before it closes
    /// the session's handles.
    Unregister,
    /// The runtime is retired and then destroyed: the second end finds
    /// nothing queued and nothing owed.
    RetireThenDestroy,
    /// The runtime is destroyed with both inputs queued: the destroy
    /// abandons them before the machine is destroyed, and what it owes is
    /// still answered.
    Destroy,
}

/// A peer request and a plain peer message are accepted by the drain and
/// stay queued (the session has no executor, so no run takes them). The
/// runtime then ends both without a run. Each sender is answered exactly
/// once, with the answer addressed to the peer ingress verified for its
/// input (the request's requester and the message's sender) and saying that
/// the input ended without a run. A second end of the same runtime (a
/// destroy after a retire) answers nobody again, and a destroy alone
/// answers what it owes.
#[tokio::test]
async fn an_accepted_request_and_message_the_runtime_ends_unrun_are_each_answered_once() {
    for end in [
        End::Reset,
        End::Unregister,
        End::RetireThenDestroy,
        End::Destroy,
    ] {
        let adapter = Arc::new(MeerkatMachine::ephemeral());
        let session_id = SessionId::new();
        adapter
            .register_session(session_id.clone())
            .await
            .expect("register session");
        let handle = peer_handle(&adapter, &session_id).await;

        let request = inbound_peer_request_candidate(PeerInputClass::ActionableRequest);
        let message = actionable_message_candidate(1);
        let request_id = request.interaction.id;
        let message_id = message.interaction.id;
        let requester = request.from_peer_id().expect("the request's sender");
        let sender = message.from_peer_id().expect("the message's sender");
        let runtime = AnsweringRuntime::new([request, message], handle.clone());
        let drain = spawn_authorized_test_comms_drain(
            adapter.clone(),
            session_id.clone(),
            runtime.clone(),
            Duration::from_mins(1),
        )
        .await;
        until("the drain admitted both inputs", async || {
            admitted_inputs(&adapter, &session_id).await == 2
        })
        .await;
        assert_eq!(
            runtime.answers(),
            Vec::new(),
            "{end:?}: nothing is answered while the inputs are queued"
        );

        match end {
            End::Reset => {
                let runtime_id = MeerkatMachine::logical_runtime_id(&session_id);
                let report =
                    crate::traits::RuntimeControlPlane::reset(adapter.as_ref(), &runtime_id)
                        .await
                        .expect("reset");
                assert_eq!(report.inputs_abandoned, 2);
                until("both answers were sent", async || {
                    runtime.answers().len() == 2
                })
                .await;
            }
            End::Unregister => {
                let witness = adapter
                    .current_session_registration_witness(&session_id)
                    .await
                    .expect("the session is registered");
                tokio::time::timeout(
                    BOUND,
                    adapter.unregister_session_registration_until_terminal_if_current(&witness),
                )
                .await
                .expect("the unregister returns")
                .expect("the unregister succeeds");
                // No wait: the teardown itself sent what was owed before it
                // closed the session's handles.
            }
            End::RetireThenDestroy => {
                let runtime_id = MeerkatMachine::logical_runtime_id(&session_id);
                let retired =
                    crate::traits::RuntimeControlPlane::retire(adapter.as_ref(), &runtime_id)
                        .await
                        .expect("retire");
                assert_eq!(retired.inputs_abandoned, 2);
                until("both answers were sent", async || {
                    runtime.answers().len() == 2
                })
                .await;
                let destroyed =
                    crate::traits::RuntimeControlPlane::destroy(adapter.as_ref(), &runtime_id)
                        .await
                        .expect("destroy");
                assert_eq!(
                    destroyed.inputs_abandoned, 0,
                    "the destroy after the retire finds nothing left to end"
                );
            }
            End::Destroy => {
                let runtime_id = MeerkatMachine::logical_runtime_id(&session_id);
                let destroyed =
                    crate::traits::RuntimeControlPlane::destroy(adapter.as_ref(), &runtime_id)
                        .await
                        .expect("destroy");
                assert_eq!(destroyed.inputs_abandoned, 2);
                until("both answers were sent", async || {
                    runtime.answers().len() == 2
                })
                .await;
            }
        }

        let mut answers = runtime.answers();
        answers.sort_by_key(|(interaction, _, _)| *interaction != request_id);
        assert_eq!(
            answers,
            vec![
                (request_id, requester, EndedWithoutRun),
                (message_id, sender, EndedWithoutRun)
            ],
            "{end:?}: (the request answered to its requester, the message to its sender)"
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert_eq!(
            runtime.answers().len(),
            2,
            "{end:?}: neither input is answered a second time"
        );
        assert_eq!(
            (
                handle.end_answer_owed(meerkat_core::PeerCorrelationId::from_uuid(request_id.0)),
                handle.end_answer_owed(meerkat_core::PeerCorrelationId::from_uuid(message_id.0)),
            ),
            (None, None),
            "{end:?}: nothing stays owed"
        );
        drain.abort();
    }
}

/// Executor that completes every run and records, per run, the text the
/// provider would be shown for it.
struct RecordingExecutor {
    session_id: SessionId,
    shown: Arc<std::sync::Mutex<Vec<String>>>,
}

#[async_trait::async_trait]
impl CoreExecutor for RecordingExecutor {
    async fn apply(
        &mut self,
        run_id: meerkat_core::lifecycle::RunId,
        primitive: RunPrimitive,
    ) -> Result<CoreApplyOutput, CoreExecutorError> {
        let contributors = primitive.contributing_input_ids().to_vec();
        self.shown
            .lock()
            .expect("shown mutex")
            .push(primitive.model_projection_content_input().text_content());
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
                contributing_input_ids: contributors,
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

async fn recording_session(
    adapter: &Arc<MeerkatMachine>,
) -> (SessionId, Arc<std::sync::Mutex<Vec<String>>>) {
    let session_id = SessionId::new();
    let shown = Arc::new(std::sync::Mutex::new(Vec::new()));
    adapter
        .register_session_with_executor(
            session_id.clone(),
            Box::new(RecordingExecutor {
                session_id: session_id.clone(),
                shown: Arc::clone(&shown),
            }),
        )
        .await
        .expect("register the session with its executor");
    (session_id, shown)
}

/// A plain message a run takes and finishes with is not answered: when its
/// input ends consumed, the bridge settles the message's sender record and
/// sends nothing.
#[tokio::test]
async fn a_message_a_run_takes_and_finishes_is_settled_and_not_answered() {
    let adapter = Arc::new(MeerkatMachine::ephemeral());
    let (session_id, shown) = recording_session(&adapter).await;
    let handle = peer_handle(&adapter, &session_id).await;
    let message = actionable_message_candidate(7);
    let corr_id = meerkat_core::PeerCorrelationId::from_uuid(message.interaction.id.0);
    let sender = message.from_peer_id().expect("the message's sender");
    let runtime = AnsweringRuntime::new([message], handle.clone());
    let drain = spawn_authorized_test_comms_drain(
        adapter.clone(),
        session_id.clone(),
        runtime.clone(),
        Duration::from_mins(1),
    )
    .await;
    until("a run took the message", async || {
        shown
            .lock()
            .expect("shown mutex")
            .iter()
            .any(|text| text.contains("DONE 7"))
    })
    .await;
    // The record is refused a second time while it stands, so the record is
    // made again only once the bridge settled it.
    until(
        "the bridge settled the message's sender record",
        async || handle.message_received(corr_id, sender).is_ok(),
    )
    .await;
    assert_eq!(
        (runtime.answers(), handle.end_answer_owed(corr_id)),
        (Vec::new(), None),
        "(answers sent, answer owed) for a message a run took"
    );
    drain.abort();
}

/// Executor whose every apply waits for one permit and ends as stopped when
/// the gate closes: a run takes an input and holds it.
struct HoldingExecutor {
    gate: Arc<tokio::sync::Semaphore>,
    taken: Arc<std::sync::Mutex<usize>>,
}

#[async_trait::async_trait]
impl CoreExecutor for HoldingExecutor {
    async fn apply(
        &mut self,
        _run_id: meerkat_core::lifecycle::RunId,
        primitive: RunPrimitive,
    ) -> Result<CoreApplyOutput, CoreExecutorError> {
        *self.taken.lock().expect("taken mutex") += primitive.contributing_input_ids().len();
        let _permit = self
            .gate
            .acquire()
            .await
            .map_err(|_| CoreExecutorError::Stopped)?;
        Err(CoreExecutorError::Stopped)
    }

    async fn cancel_after_boundary(&mut self, _reason: String) -> Result<(), CoreExecutorError> {
        Ok(())
    }

    async fn stop_runtime_executor(&mut self, _reason: String) -> Result<(), CoreExecutorError> {
        Ok(())
    }
}

/// TAKEN, THEN ENDED. A run takes the first plain message and holds it; a
/// second one waits in the queue behind it. The registration is then torn
/// down. Each sender is answered exactly once: the one whose message a run
/// held is told it ended unfinished, never that it ended without a run, and
/// the one whose message no run took is told it ended without a run.
#[tokio::test]
async fn a_message_a_run_held_is_answered_as_unfinished_and_one_behind_it_as_unrun() {
    let adapter = Arc::new(MeerkatMachine::ephemeral());
    let session_id = SessionId::new();
    let gate = Arc::new(tokio::sync::Semaphore::new(0));
    let taken = Arc::new(std::sync::Mutex::new(0));
    adapter
        .register_session_with_executor(
            session_id.clone(),
            Box::new(HoldingExecutor {
                gate: Arc::clone(&gate),
                taken: Arc::clone(&taken),
            }),
        )
        .await
        .expect("register the session with its executor");
    let handle = peer_handle(&adapter, &session_id).await;
    let held = message_under(InteractionId(Uuid::new_v4()), PeerId::new(), "held");
    let behind = message_under(InteractionId(Uuid::new_v4()), PeerId::new(), "behind");
    let held_answer = (
        held.interaction.id,
        held.from_peer_id().expect("the held message's sender"),
        EndedUnfinished,
    );
    let behind_answer = (
        behind.interaction.id,
        behind.from_peer_id().expect("the second message's sender"),
        EndedWithoutRun,
    );
    let runtime = AnsweringRuntime::new([held], handle.clone());
    let drain = spawn_authorized_test_comms_drain(
        adapter.clone(),
        session_id.clone(),
        runtime.clone(),
        Duration::from_mins(1),
    )
    .await;
    until("a run took the first message", async || {
        *taken.lock().expect("taken mutex") == 1
    })
    .await;
    runtime.queue.push(behind);
    runtime.notify.notify_one();
    until("the drain admitted the second message", async || {
        admitted_inputs(&adapter, &session_id).await == 2
    })
    .await;
    assert_eq!(
        runtime.answers(),
        Vec::new(),
        "nothing is answered while the run holds one message and the other is queued"
    );

    let witness = adapter
        .current_session_registration_witness(&session_id)
        .await
        .expect("the session is registered");
    let unregistering = {
        let adapter = Arc::clone(&adapter);
        tokio::spawn(async move {
            adapter
                .unregister_session_registration_until_terminal_if_current(&witness)
                .await
        })
    };
    tokio::time::sleep(Duration::from_millis(200)).await;
    gate.close();
    tokio::time::timeout(BOUND, unregistering)
        .await
        .expect("the unregister returns")
        .expect("the unregister does not panic")
        .expect("the unregister succeeds");
    tokio::time::sleep(Duration::from_millis(100)).await;

    let mut answers = runtime.answers();
    answers.sort_by_key(|(interaction, _, _)| *interaction != held_answer.0);
    assert_eq!(
        answers,
        vec![held_answer, behind_answer],
        "(the message a run held, the message no run took): each answered once, each with \
         its own outcome"
    );
    drain.abort();
}

/// A terminal reply as ingress classes it: from `responder`, labelled
/// `label`, in reply to `in_reply_to`, with `status` and `result`.
fn terminal_reply(
    responder: PeerId,
    label: &str,
    in_reply_to: InteractionId,
    status: meerkat_core::interaction::ResponseStatus,
    result: serde_json::Value,
) -> PeerInputCandidate {
    let id = InteractionId(Uuid::new_v4());
    let disposition = match status {
        meerkat_core::interaction::ResponseStatus::Completed => {
            meerkat_core::interaction::TerminalDisposition::Completed
        }
        _ => meerkat_core::interaction::TerminalDisposition::Failed,
    };
    PeerInputCandidate {
        interaction: InboxInteraction {
            objective_id: None,
            sender_taint: None,
            id,
            from_route: Some(responder),
            from: label.to_string(),
            content: InteractionContent::Response {
                in_reply_to,
                status,
                result,
                blocks: None,
            },
            rendered_text: String::new(),
            handling_mode: HandlingMode::Queue,
            render_metadata: None,
        },
        ingress: PeerIngressFact::peer(
            id,
            PeerInputClass::ResponseTerminal,
            meerkat_core::PeerIngressKind::Response,
            Some(meerkat_core::PeerIngressAuthDecision::Required),
            PeerIngressIdentity::new(
                responder,
                label,
                PeerIngressConvention::Response {
                    in_reply_to,
                    status,
                },
            ),
        ),
        lifecycle_peer: None,
        response_terminality: Some(meerkat_core::interaction::TerminalityClass::Terminal {
            disposition,
        }),
    }
}

/// The exact text a sender's model is shown for a message that ended without
/// a run.
const NOTICE_UNRUN: &str = "A message you sent to reviewer was accepted by its runtime and then \
                            ended without a run. reviewer did not process it and will not.";

/// The exact text a sender's model is shown for a message that was taken up
/// and ended unfinished. It shares no claim with [`NOTICE_UNRUN`]: it does
/// not say that no run took the message or that it was not processed.
const NOTICE_UNFINISHED: &str = "A message you sent to reviewer was accepted by its runtime and \
                                 taken up there, and it ended before a run finished with it. \
                                 reviewer may have processed it in part; its runtime will not \
                                 take it up again.";

/// The sender's drain is handed, in order: a failed terminal with the typed
/// result from a peer the message was not sent to; a completed terminal from
/// the addressee; the addressee's failed terminal with a result that names no
/// outcome, then one whose result is an array, then one that names an outcome
/// this version does not know; the addressee's failed terminal with the typed
/// result (the answer); the same answer again; and the typed answer for an id
/// that names no send. Only the answer is admitted, and the frames refused
/// before it leave the send on record for it. The session is shown exactly
/// one notice, with the exact text for that outcome: it names the addressee
/// as ingress labelled it and carries no interaction id (and, the addressee
/// having a label here, no peer id either).
async fn the_answer_for_a_sent_message_becomes_one_notice(
    outcome: PeerInputEndOutcome,
    notice: &str,
) {
    let adapter = Arc::new(MeerkatMachine::ephemeral());
    let (session_id, shown) = recording_session(&adapter).await;
    let handle = peer_handle(&adapter, &session_id).await;
    let addressee = PeerId::new();
    let bystander = PeerId::new();
    let send = InteractionId(Uuid::new_v4());
    let corr_id = meerkat_core::PeerCorrelationId::from_uuid(send.0);
    handle
        .message_sent(corr_id, addressee)
        .expect("the send is recorded");

    use meerkat_core::interaction::ResponseStatus::{Completed, Failed};
    let unknown = InteractionId(Uuid::new_v4());
    let typed = outcome.answer_result();
    let outcome_name = typed["outcome"].clone();
    let runtime = AnsweringRuntime::new(
        [
            terminal_reply(bystander, "bystander", send, Failed, typed.clone()),
            terminal_reply(addressee, "reviewer", send, Completed, typed.clone()),
            terminal_reply(
                addressee,
                "reviewer",
                send,
                Failed,
                json!({ "error": "the tool failed" }),
            ),
            terminal_reply(addressee, "reviewer", send, Failed, json!([outcome_name])),
            terminal_reply(
                addressee,
                "reviewer",
                send,
                Failed,
                json!({ "outcome": "ended_some_other_way" }),
            ),
            terminal_reply(addressee, "reviewer", send, Failed, typed.clone()),
            terminal_reply(addressee, "reviewer", send, Failed, typed.clone()),
            terminal_reply(addressee, "reviewer", unknown, Failed, typed),
        ],
        handle.clone(),
    );
    let drain = spawn_authorized_test_comms_drain(
        adapter.clone(),
        session_id.clone(),
        runtime.clone(),
        Duration::from_mins(1),
    )
    .await;
    until("the drain handled every frame", async || {
        runtime.queue.remaining() == 0
    })
    .await;
    until("the session was shown the notice", async || {
        !shown.lock().expect("shown mutex").is_empty()
    })
    .await;
    tokio::time::sleep(Duration::from_millis(200)).await;

    let shown = shown.lock().expect("shown mutex").clone();
    assert_eq!(
        shown,
        vec![notice.to_string()],
        "{outcome:?}: everything the session's runs were shown"
    );
    for id in [
        send.to_string(),
        unknown.to_string(),
        addressee.to_string(),
        bystander.to_string(),
    ] {
        assert!(
            !notice.contains(&id) && !shown[0].contains(&id),
            "{outcome:?}: the notice carries neither interaction id nor peer id ({id})"
        );
    }
    assert_eq!(
        outcome.message_sender_notice("reviewer"),
        notice,
        "{outcome:?}: the notice's text"
    );
    assert!(
        handle
            .message_end_answer_arrived(corr_id, addressee)
            .is_err(),
        "{outcome:?}: the answered send is no longer on record"
    );
    assert_eq!(
        admitted_inputs(&adapter, &session_id).await,
        1,
        "{outcome:?}: one input was admitted: the notice; no frame became session input"
    );
    drain.abort();
}

#[tokio::test]
async fn the_answer_for_a_sent_message_becomes_one_notice_naming_the_addressee_and_no_id() {
    the_answer_for_a_sent_message_becomes_one_notice(EndedWithoutRun, NOTICE_UNRUN).await;
}

/// The second outcome has words of its own: the notice for a message that
/// was taken up and ended unfinished never uses the sentence for one that
/// ended without a run.
#[tokio::test]
async fn the_answer_for_a_message_that_ended_unfinished_becomes_a_notice_in_its_own_words() {
    the_answer_for_a_sent_message_becomes_one_notice(EndedUnfinished, NOTICE_UNFINISHED).await;
    for claim in ["without a run", "did not process it"] {
        assert!(
            NOTICE_UNRUN.contains(claim) && !NOTICE_UNFINISHED.contains(claim),
            "only the unrun notice says {claim:?}"
        );
    }
}

/// A plain message from `sender`, labelled `label`, under the interaction id
/// `id`.
fn message_under(id: InteractionId, sender: PeerId, label: &str) -> PeerInputCandidate {
    PeerInputCandidate {
        interaction: InboxInteraction {
            objective_id: None,
            sender_taint: None,
            id,
            from_route: Some(sender),
            from: label.to_string(),
            content: InteractionContent::Message {
                body: format!("from {label}"),
                blocks: None,
                in_reply_to: None,
            },
            rendered_text: format!("from {label}"),
            handling_mode: HandlingMode::Queue,
            render_metadata: None,
        },
        ingress: PeerIngressFact::peer(
            id,
            PeerInputClass::ActionableMessage,
            meerkat_core::PeerIngressKind::Message,
            Some(meerkat_core::PeerIngressAuthDecision::Required),
            PeerIngressIdentity::new(sender, label, PeerIngressConvention::Message),
        ),
        lifecycle_peer: None,
        response_terminality: None,
    }
}

/// A request from `requester`, labelled `label`, under the interaction id
/// `id`.
fn request_under(id: InteractionId, requester: PeerId, label: &str) -> PeerInputCandidate {
    PeerInputCandidate {
        interaction: InboxInteraction {
            objective_id: None,
            sender_taint: None,
            id,
            from_route: Some(requester),
            from: label.to_string(),
            content: InteractionContent::Request {
                intent: "review".to_string(),
                params: json!({ "from": label }),
                blocks: None,
            },
            rendered_text: String::new(),
            handling_mode: HandlingMode::Queue,
            render_metadata: None,
        },
        ingress: PeerIngressFact::peer(
            id,
            PeerInputClass::ActionableRequest,
            meerkat_core::PeerIngressKind::Request,
            Some(meerkat_core::PeerIngressAuthDecision::Required),
            PeerIngressIdentity::new(
                requester,
                label,
                PeerIngressConvention::Request {
                    request_id: id.to_string(),
                    intent: "review".to_string(),
                },
            ),
        ),
        lifecycle_peer: None,
        response_terminality: None,
    }
}

/// RECIPIENT ISOLATION. An interaction id that a queued peer input holds is
/// the id of that input's sender alone, whichever of the two kinds the input
/// is. Two peers reuse one id: the first's input (a message, then in a
/// second pass a request) is admitted and recorded; the second peer's
/// request and message under the same id are refused before admission, so
/// nothing of them is admitted and no record of them is made; the first
/// peer's own redelivery is admitted as the duplicate it is. When the
/// runtime then ends the one admitted input without a run, exactly one
/// answer is sent, to the first peer. The second peer, whose candidates were
/// refused before admission, is answered nothing, and nobody is answered
/// twice. What the second peer does get is the released refusal: each of its
/// two durable deliveries is committed as rejected by the runtime, which is
/// how its sends fail.
#[tokio::test]
async fn an_id_reused_across_two_peers_answers_only_the_peer_whose_input_held_it() {
    for first_is_request in [false, true] {
        let adapter = Arc::new(MeerkatMachine::ephemeral());
        let session_id = SessionId::new();
        adapter
            .register_session(session_id.clone())
            .await
            .expect("register session");
        let handle = peer_handle(&adapter, &session_id).await;
        let first = PeerId::new();
        let second = PeerId::new();
        let id = InteractionId(Uuid::new_v4());
        let corr_id = meerkat_core::PeerCorrelationId::from_uuid(id.0);
        let of_first = |label: &str| {
            if first_is_request {
                request_under(id, first, label)
            } else {
                message_under(id, first, label)
            }
        };
        let runtime = AnsweringRuntime::new(
            [
                of_first("first"),
                request_under(id, second, "second"),
                message_under(id, second, "second"),
                of_first("first"),
            ],
            handle.clone(),
        );
        let drain = spawn_authorized_test_comms_drain(
            adapter.clone(),
            session_id.clone(),
            runtime.clone(),
            Duration::from_mins(1),
        )
        .await;
        until("the drain handled the four candidates", async || {
            runtime.queue.remaining() == 0
        })
        .await;
        tokio::time::sleep(Duration::from_millis(100)).await;
        let on_record = if first_is_request {
            (handle.resolve_response_addressee(corr_id, first).ok()
                == Some(meerkat_core::PeerResponseAddresseeVerdict::Requester))
            .then_some(first)
        } else {
            handle.inbound_message_sender(corr_id)
        };
        assert_eq!(
            (admitted_inputs(&adapter, &session_id).await, on_record),
            (1, Some(first)),
            "first is a request {first_is_request}: (inputs admitted, the peer on record under \
             the id)"
        );
        let committed = runtime.queue.committed_outcomes();
        assert_eq!(
            committed
                .iter()
                .filter(|outcome| matches!(outcome, Some(Terminal::RuntimeRejected { .. })))
                .count(),
            2,
            "first is a request {first_is_request}: the second peer's two deliveries were \
             committed as rejected by the runtime: {committed:?}"
        );

        let runtime_id = MeerkatMachine::logical_runtime_id(&session_id);
        let report = crate::traits::RuntimeControlPlane::reset(adapter.as_ref(), &runtime_id)
            .await
            .expect("reset");
        assert_eq!(report.inputs_abandoned, 1);
        until("the answer was sent", async || {
            !runtime.answers().is_empty()
        })
        .await;
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert_eq!(
            runtime.answers(),
            vec![(id, first, EndedWithoutRun)],
            "first is a request {first_is_request}: the one answer goes to the peer whose input \
             held the id"
        );
        drain.abort();
    }
}

/// The hold on an id ends with its reason. A peer's message holds its id
/// until its input ended and its sender record ended with it (or, where an
/// answer is owed for it, until that answer was claimed): once a run took
/// the message and finished with it, the machine ended the record at the
/// input's end, and another peer's message under the same id is admitted
/// as any message is, and nobody is answered anything.
///
/// This is the row that drives the machine's arm for a message whose input
/// ended with nothing owed, and it ends the input consumed. No row ends a
/// message's input superseded or coalesced.
#[tokio::test]
async fn an_id_is_free_for_another_peer_once_the_message_that_held_it_ended_and_was_settled() {
    let adapter = Arc::new(MeerkatMachine::ephemeral());
    let (session_id, shown) = recording_session(&adapter).await;
    let handle = peer_handle(&adapter, &session_id).await;
    let first = PeerId::new();
    let second = PeerId::new();
    let id = InteractionId(Uuid::new_v4());
    let corr_id = meerkat_core::PeerCorrelationId::from_uuid(id.0);
    let runtime = AnsweringRuntime::new([message_under(id, first, "first")], handle.clone());
    let drain = spawn_authorized_test_comms_drain(
        adapter.clone(),
        session_id.clone(),
        runtime.clone(),
        Duration::from_mins(1),
    )
    .await;
    let was_shown = async |body: &str| {
        shown
            .lock()
            .expect("shown mutex")
            .iter()
            .any(|text| text.contains(body))
    };
    until("a run took the first peer's message", async || {
        was_shown("from first").await
    })
    .await;
    until(
        "the first peer's record under the id was settled",
        async || handle.inbound_message_sender(corr_id).is_none(),
    )
    .await;

    runtime.queue.push(message_under(id, second, "second"));
    runtime.notify.notify_one();
    until("a run took the second peer's message", async || {
        was_shown("from second").await
    })
    .await;
    assert_eq!(
        (
            admitted_inputs(&adapter, &session_id).await,
            runtime.answers(),
        ),
        (2, Vec::new()),
        "(inputs admitted under the one id, answers sent)"
    );
    drain.abort();
}

/// A delivery admitted with nothing to wait for has no input left whose end
/// could end the sender record it made. Where the drain starts no bridge it
/// ends that record itself. A bridge it starts for a stream subscriber
/// alone, with no completion, ends it the same way, so the id does not stay
/// held for that sender until the registration ends. Nothing is owed,
/// nobody is answered, and no terminal event is made up for the subscriber.
///
/// The row calls the bridge as the drain does. No peer delivery reaches the
/// bridge this way today (a stream subscriber is a local reservation under
/// the sender's own envelope id): the row holds the bridge to what the
/// drain's other branch does.
#[tokio::test]
async fn a_bridge_with_no_completion_to_wait_for_ends_the_sender_record_of_its_delivery() {
    let adapter = Arc::new(MeerkatMachine::ephemeral());
    let (session_id, _shown) = recording_session(&adapter).await;
    let handle = peer_handle(&adapter, &session_id).await;
    let sender = PeerId::new();
    let id = InteractionId(Uuid::new_v4());
    let corr_id = meerkat_core::PeerCorrelationId::from_uuid(id.0);
    let runtime = AnsweringRuntime::new([], handle.clone());
    handle
        .message_received(corr_id, sender)
        .expect("the message's sender is recorded");
    assert_eq!(
        handle.inbound_message_sender(corr_id),
        Some(sender),
        "before the bridge: the sender on record under the id"
    );

    let (subscriber, mut events) = mpsc::channel::<AgentEvent>(1);
    let comms_runtime: Arc<dyn CommsRuntime> = runtime.clone();
    spawn_completion_bridge(
        Some(comms_runtime),
        id,
        Some(subscriber),
        None,
        None,
        Some(PeerInputEnd {
            session_id: session_id.clone(),
            settles_message_from: Some(sender),
        }),
    );
    until(
        "the bridge ended the sender record of a delivery with no completion",
        async || handle.inbound_message_sender(corr_id).is_none(),
    )
    .await;
    assert_eq!(
        (
            runtime.answers(),
            handle.end_answer_owed(corr_id),
            events.try_recv().is_ok(),
        ),
        (Vec::new(), None, false),
        "(answers sent, owed under the id, a terminal event handed to the subscriber)"
    );
}

/// THE OBSERVER'S SEND IS COUNTED FOR THE SESSION. A plain peer message is
/// accepted and stays queued; a reset ends it while the session lives on,
/// so no pass of an end sends its answer: the observer of the input's own
/// end claims it and hands it to the transport, which the row parks.
///
/// - While that send is with the transport, a caller that waits for the
///   session's sends in flight still waits.
/// - Once the transport answers, the wait ends and the answer was sent,
///   once.
#[tokio::test]
async fn an_answer_the_observer_of_an_inputs_end_is_sending_is_counted_for_the_session() {
    let adapter = Arc::new(MeerkatMachine::ephemeral());
    let session_id = SessionId::new();
    adapter
        .register_session(session_id.clone())
        .await
        .expect("register session");
    let handle = peer_handle(&adapter, &session_id).await;
    let message = actionable_message_candidate(1);
    let message_id = message.interaction.id;
    let sender = message.from_peer_id().expect("the message's sender");
    let transport = Arc::new(tokio::sync::Semaphore::new(0));
    let runtime = AnsweringRuntime::with_a_parked_transport(
        [message],
        handle.clone(),
        Arc::clone(&transport),
    );
    let drain = spawn_authorized_test_comms_drain(
        adapter.clone(),
        session_id.clone(),
        runtime.clone(),
        Duration::from_mins(1),
    )
    .await;
    until("the drain admitted the message", async || {
        admitted_inputs(&adapter, &session_id).await == 1
    })
    .await;

    let runtime_id = MeerkatMachine::logical_runtime_id(&session_id);
    crate::traits::RuntimeControlPlane::reset(adapter.as_ref(), &runtime_id)
        .await
        .expect("reset");
    until("the observer claimed the answer", async || {
        runtime.claimed() == 1
    })
    .await;

    let still_waiting = tokio::time::timeout(
        Duration::from_millis(300),
        adapter.wait_owed_peer_end_answer_sends(&session_id),
    )
    .await
    .is_err();
    transport.add_permits(1);
    let settled = tokio::time::timeout(BOUND, adapter.wait_owed_peer_end_answer_sends(&session_id))
        .await
        .is_ok();
    until("the transport answered the send", async || {
        runtime.answers().len() == 1
    })
    .await;
    assert_eq!(
        (still_waiting, settled, runtime.answers()),
        (true, true, vec![(message_id, sender, EndedWithoutRun)]),
        "(a waiter for the session's sends in flight still waits while the observer's send is \
         with the transport, the wait ended once the transport answered, answers sent)"
    );
    drain.abort();
}

/// A loop that stops by itself, and the path of its watcher.
mod latest_brief;
mod loop_stops_by_itself;
