//! The drain's part in the outcome of an accepted peer input that ended
//! without a run.
//!
//! Receiver: the drain records a plain message's verified sender with the
//! machine (a request's requester is recorded already), and when the runtime
//! ends such an input the answer the machine holds as owed is sent once: by
//! the input's completion bridge while the session's handles are open, and by
//! the registration's teardown before it closes them. An input a run took is
//! settled and never answered.
//!
//! Sender: the answer for a plain message is admitted only as a failed
//! terminal reply from the peer the message was sent to, once, and becomes
//! one notice of the sender's own runtime that names that peer and no id.

use super::*;
use meerkat_core::lifecycle::core_executor::{CoreApplyOutput, CoreExecutor, CoreExecutorError};
use meerkat_core::lifecycle::run_primitive::{RunApplyBoundary, RunPrimitive};
use meerkat_core::lifecycle::run_receipt::RunBoundaryReceiptDraft;

const BOUND: Duration = Duration::from_secs(30);

/// A comms runtime that serves a fixed queue and answers an unrun end as the
/// production runtime does: the machine names the peer the answer is owed to,
/// the entry is claimed, and only then is the frame "sent" (recorded here
/// with the peer it went to).
struct AnsweringRuntime {
    notify: Arc<tokio::sync::Notify>,
    queue: Arc<TestPeerIngressQueue>,
    peer_handle: Arc<dyn meerkat_core::handles::PeerInteractionHandle>,
    answers: std::sync::Mutex<Vec<(InteractionId, PeerId)>>,
}

impl AnsweringRuntime {
    fn new(
        candidates: impl IntoIterator<Item = PeerInputCandidate>,
        peer_handle: Arc<dyn meerkat_core::handles::PeerInteractionHandle>,
    ) -> Arc<Self> {
        Arc::new(Self {
            notify: Arc::new(tokio::sync::Notify::new()),
            queue: TestPeerIngressQueue::new(candidates),
            peer_handle,
            answers: std::sync::Mutex::new(Vec::new()),
        })
    }

    fn answers(&self) -> Vec<(InteractionId, PeerId)> {
        self.answers.lock().expect("answers mutex").clone()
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

    async fn send_peer_input_ended_unrun(
        &self,
        in_reply_to: InteractionId,
    ) -> Result<meerkat_core::comms::SendReceipt, SendError> {
        let corr_id = meerkat_core::PeerCorrelationId::from_uuid(in_reply_to.0);
        let Some(addressee) = self.peer_handle.unrun_answer_owed(corr_id) else {
            return Err(SendError::Validation("no answer is owed".to_string()));
        };
        self.peer_handle
            .unrun_answer_claimed(corr_id, addressee)
            .map_err(|error| SendError::Validation(error.to_string()))?;
        self.answers
            .lock()
            .expect("answers mutex")
            .push((in_reply_to, addressee));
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
}

/// A peer request and a plain peer message are accepted by the drain and
/// stay queued (the session has no executor, so no run takes them). The
/// runtime then ends both without a run. Each sender is answered exactly
/// once, with the answer addressed to the peer ingress verified for its
/// input: the request's requester and the message's sender. A second end of
/// the same runtime (a destroy after a retire) answers nobody again.
#[tokio::test]
async fn an_accepted_request_and_message_the_runtime_ends_unrun_are_each_answered_once() {
    for end in [End::Reset, End::Unregister, End::RetireThenDestroy] {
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
        }

        let mut answers = runtime.answers();
        answers.sort_by_key(|(interaction, _)| *interaction != request_id);
        assert_eq!(
            answers,
            vec![(request_id, requester), (message_id, sender)],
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
                handle.unrun_answer_owed(meerkat_core::PeerCorrelationId::from_uuid(request_id.0)),
                handle.unrun_answer_owed(meerkat_core::PeerCorrelationId::from_uuid(message_id.0)),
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

/// A plain message a run takes is not answered: when its input ends, the
/// bridge settles the message's sender record and sends nothing.
#[tokio::test]
async fn a_message_a_run_takes_is_settled_and_not_answered() {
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
        (runtime.answers(), handle.unrun_answer_owed(corr_id)),
        (Vec::new(), None),
        "(answers sent, answer owed) for a message a run took"
    );
    drain.abort();
}

/// A terminal reply as ingress classes it: from `responder`, labelled
/// `label`, in reply to `in_reply_to`, with `status`.
fn terminal_reply(
    responder: PeerId,
    label: &str,
    in_reply_to: InteractionId,
    status: meerkat_core::interaction::ResponseStatus,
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
                result: json!({ "outcome": "ended_without_run" }),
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

/// The exact text a sender's model is shown.
const NOTICE: &str = "A message you sent to reviewer was accepted by its runtime and then ended \
                      without a run. reviewer did not process it and will not.";

/// The sender's drain is handed, in order: a failed terminal from a peer the
/// message was not sent to; a completed terminal from the addressee; the
/// addressee's failed terminal (the answer); the same answer again; and a
/// failed terminal for an id that names no send. Only the third is admitted.
/// The session is shown exactly one notice, with the text of [`NOTICE`]: it
/// names the addressee as ingress labelled it and carries no id.
#[tokio::test]
async fn the_answer_for_a_sent_message_becomes_one_notice_naming_the_addressee_and_no_id() {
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
    let runtime = AnsweringRuntime::new(
        [
            terminal_reply(bystander, "bystander", send, Failed),
            terminal_reply(addressee, "reviewer", send, Completed),
            terminal_reply(addressee, "reviewer", send, Failed),
            terminal_reply(addressee, "reviewer", send, Failed),
            terminal_reply(addressee, "reviewer", unknown, Failed),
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
        vec![NOTICE.to_string()],
        "everything the session's runs were shown"
    );
    for id in [
        send.to_string(),
        unknown.to_string(),
        addressee.to_string(),
        bystander.to_string(),
    ] {
        assert!(
            !NOTICE.contains(&id) && !shown[0].contains(&id),
            "the notice carries no id ({id})"
        );
    }
    assert_eq!(
        crate::input::peer_message_ended_unrun_notice("reviewer"),
        NOTICE,
        "the notice's text"
    );
    assert!(
        handle
            .message_unrun_answer_arrived(corr_id, addressee)
            .is_err(),
        "the answered send is no longer on record"
    );
    assert_eq!(
        admitted_inputs(&adapter, &session_id).await,
        1,
        "one input was admitted: the notice; no frame became session input"
    );
    drain.abort();
}
