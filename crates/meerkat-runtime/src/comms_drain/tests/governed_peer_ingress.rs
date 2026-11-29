//! The governed peer receive-admission seam: on a governed runtime, a peer
//! delivery whose sender the transport established is offered to the
//! installed `PeerIngressBinder` before admission, and admitted only as it
//! binds it.

use super::*;
use crate::input_admission_custody::{
    NativeInputAdmissionCompletion, NativeInputAdmissionCustody,
    NativeInputAdmissionSettlement as Settlement,
};
use crate::input_authority::tests::{TestIngress, bind_peer_delivery_for_test};
use crate::input_authority::{
    PeerIngressBindFuture, PeerIngressBindRefusal, PeerIngressBindRequest, PeerIngressBinder,
    PeerIngressBinding, PeerIngressClaimKind, PeerIngressOrigin,
};
use meerkat_authorization_contracts::evidence::EvidenceId;
use meerkat_core::PeerIngressSenderAuthentication as SenderAuthentication;
use meerkat_core::interaction::PeerIngressClaimTerminalOutcome as Terminal;

/// What the test binder answers one bind with.
#[derive(Clone, Copy, Debug)]
enum Answer {
    /// Bind under the requester the binder enrolled for this event key
    /// (`peer-requester` the first time): a verbatim re-bind.
    Bind,
    /// Bind under another requester than the one enrolled: a drifted re-bind.
    BindAs(&'static str),
    /// Bind naming another delivery's work.
    BindOtherWork,
    /// Bind, but change the input's content as well.
    BindAltered,
    Deny,
    NotReady,
    NotOffered,
    /// Wait until the test releases the bind, then bind.
    Stall,
    /// Not ready for this long from the bind's start: the binder waits it
    /// out with the request's waiter inside the same bind, then binds, or
    /// answers `NotReady` once the wait does not settle.
    HeldFor(Duration),
}

/// One bind the test binder was asked for.
#[derive(Clone, Debug)]
struct BindCall {
    session_id: SessionId,
    origin: PeerIngressOrigin,
    event_key: IdempotencyKey,
    delivery_work: EvidenceId,
    input_id: meerkat_core::lifecycle::InputId,
}

/// The host's custody of what a binding enrolled: the requester bound per
/// event key, and every settlement native admission made of it. Shared by a
/// binder and its successor across a restart, as a host's durable custody is.
#[derive(Default)]
struct Custody {
    enrolled: std::sync::Mutex<HashMap<String, &'static str>>,
    settlements: std::sync::Mutex<Vec<Settlement>>,
}

struct RecordingCustody(Arc<Custody>);

impl NativeInputAdmissionCustody for RecordingCustody {
    fn settle(self: Box<Self>, settlement: Settlement) -> Option<NativeInputAdmissionCompletion> {
        self.0
            .settlements
            .lock()
            .expect("settlements")
            .push(settlement);
        None
    }
}

/// A peer ingress binder over [`TestIngress`]'s controller: it binds Core's
/// exact input under an association that host admits, as each session's
/// queued answers say (`Bind` once they run out).
struct TestBinder {
    selection: meerkat_core::ControllerModelSelection,
    custody: Arc<Custody>,
    answers: std::sync::Mutex<HashMap<SessionId, VecDeque<Answer>>>,
    calls: std::sync::Mutex<Vec<BindCall>>,
    stalled: tokio::sync::Notify,
    release: tokio::sync::Notify,
}

impl TestBinder {
    fn new(selection: meerkat_core::ControllerModelSelection, custody: Arc<Custody>) -> Self {
        Self {
            selection,
            custody,
            answers: std::sync::Mutex::new(HashMap::new()),
            calls: std::sync::Mutex::new(Vec::new()),
            stalled: tokio::sync::Notify::new(),
            release: tokio::sync::Notify::new(),
        }
    }

    fn answer(&self, session_id: &SessionId, answers: impl IntoIterator<Item = Answer>) {
        self.answers
            .lock()
            .expect("answers")
            .entry(session_id.clone())
            .or_default()
            .extend(answers);
    }

    fn calls(&self) -> Vec<BindCall> {
        self.calls.lock().expect("calls").clone()
    }

    fn settlements(&self) -> Vec<Settlement> {
        self.custody
            .settlements
            .lock()
            .expect("settlements")
            .clone()
    }

    fn binding(
        &self,
        request: &PeerIngressBindRequest,
        requester: &'static str,
        work: EvidenceId,
    ) -> PeerIngressBinding {
        self.custody
            .enrolled
            .lock()
            .expect("enrolled")
            .entry(request.event_key.to_string())
            .or_insert(requester);
        PeerIngressBinding::new(bind_peer_delivery_for_test(
            request,
            requester,
            work,
            &self.selection,
        ))
        .with_admission_custody(Box::new(RecordingCustody(Arc::clone(&self.custody))))
    }

    fn enrolled_requester(&self, request: &PeerIngressBindRequest) -> &'static str {
        self.custody
            .enrolled
            .lock()
            .expect("enrolled")
            .get(&request.event_key.to_string())
            .copied()
            .unwrap_or("peer-requester")
    }
}

impl PeerIngressBinder for TestBinder {
    fn bind_peer_ingress(&self, request: PeerIngressBindRequest) -> PeerIngressBindFuture<'_> {
        Box::pin(async move {
            let answer = self
                .answers
                .lock()
                .expect("answers")
                .get_mut(&request.session_id)
                .and_then(VecDeque::pop_front)
                .unwrap_or(Answer::Bind);
            self.calls.lock().expect("calls").push(BindCall {
                session_id: request.session_id.clone(),
                origin: request.origin.clone(),
                event_key: request.event_key.clone(),
                delivery_work: request.delivery_work.clone(),
                input_id: request.input.id().clone(),
            });
            match answer {
                Answer::Bind => {
                    let requester = self.enrolled_requester(&request);
                    Ok(self.binding(&request, requester, request.delivery_work.clone()))
                }
                Answer::BindAs(requester) => {
                    Ok(self.binding(&request, requester, request.delivery_work.clone()))
                }
                Answer::BindOtherWork => {
                    let other = EvidenceId::new("peer-ingress-delivery:comms:another-delivery")
                        .expect("work id");
                    Ok(self.binding(&request, "peer-requester", other))
                }
                Answer::BindAltered => {
                    let binding =
                        self.binding(&request, "peer-requester", request.delivery_work.clone());
                    let (mut input, custody) = binding.into_parts();
                    if let crate::Input::Peer(peer) = &mut input {
                        peer.content = meerkat_core::types::ContentInput::Text(
                            "content the sender never sent".to_string(),
                        );
                    }
                    let binding = PeerIngressBinding::new(input);
                    Ok(match custody {
                        Some(custody) => binding.with_admission_custody(custody),
                        None => binding,
                    })
                }
                Answer::Deny => Err(PeerIngressBindRefusal::Denied),
                Answer::NotReady => Err(PeerIngressBindRefusal::NotReady(
                    meerkat_core::authorization::ControllerReadinessFailure::ExecutorUnavailable,
                )),
                Answer::NotOffered => Err(PeerIngressBindRefusal::NotOffered),
                Answer::Stall => {
                    self.stalled.notify_one();
                    self.release.notified().await;
                    let requester = self.enrolled_requester(&request);
                    Ok(self.binding(&request, requester, request.delivery_work.clone()))
                }
                Answer::HeldFor(hold) => {
                    let release_at = crate::tokio::time::Instant::now() + hold;
                    let waiter = request.not_now_waiter();
                    loop {
                        if crate::tokio::time::Instant::now() >= release_at {
                            let requester = self.enrolled_requester(&request);
                            break Ok(self.binding(
                                &request,
                                requester,
                                request.delivery_work.clone(),
                            ));
                        }
                        let wait = waiter
                            .wait_until_clear(meerkat_core::authorization::NotNowWait::until_clear(
                                move || crate::tokio::time::Instant::now() < release_at,
                            ))
                            .await;
                        if !wait.settled() {
                            break Err(PeerIngressBindRefusal::NotReady(
                                meerkat_core::authorization::ControllerReadinessFailure::SourceHeld,
                            ));
                        }
                    }
                }
            }
        })
    }
}

/// A governed machine (with [`TestIngress`] installed) and its peer binder.
struct Governed {
    adapter: Arc<MeerkatMachine>,
    binder: Arc<TestBinder>,
}

impl Governed {
    /// A storeless governed machine; the binder installed when
    /// `install_binder`.
    fn storeless(install_binder: bool) -> Self {
        let machine = MeerkatMachine::ephemeral();
        let host = Arc::new(TestIngress::isolated(machine.generated_auth_lease_handle()));
        let selection = host.selection().clone();
        let machine = machine
            .with_native_work_authorization_host(host)
            .expect("governed host");
        let binder = Arc::new(TestBinder::new(selection, Arc::default()));
        if install_binder {
            machine
                .install_peer_ingress_binder(binder.clone())
                .expect("binder installs before any session");
        }
        Self {
            adapter: Arc::new(machine),
            binder,
        }
    }

    /// A persistent governed machine over `store`, under the controller
    /// `selection` (fresh when `None`), whose binder keeps `custody`.
    fn persistent(
        store: Arc<crate::store::InMemoryRuntimeStore>,
        selection: Option<meerkat_core::ControllerModelSelection>,
        custody: Arc<Custody>,
    ) -> Self {
        Self::try_persistent(store, selection, custody).expect("governed persistent machine")
    }

    /// [`Self::persistent`] under the controller `selection`, restarted over
    /// a `store` whose previous governed machine this test dropped. Dropping
    /// that machine does not release its execution custody of `store` at
    /// once: an admission hands its accepted-input boundary work to the
    /// process's machine cleanup runtime and answers before that work ends,
    /// and the work keeps a clone of the machine, so of its claim, until it
    /// ends on a thread of that runtime. Until the last holder drops the
    /// claim a second governed owner is refused `Busy`, so the restart waits,
    /// bounded, for the release; any other refusal fails at once.
    async fn restarted(
        store: Arc<crate::store::InMemoryRuntimeStore>,
        selection: meerkat_core::ControllerModelSelection,
        custody: Arc<Custody>,
    ) -> Self {
        tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                match Self::try_persistent(
                    Arc::clone(&store),
                    Some(selection.clone()),
                    Arc::clone(&custody),
                ) {
                    Err(crate::RuntimeDriverError::ControllerReadinessUnavailable {
                        reason: meerkat_core::authorization::ControllerReadinessFailure::Busy,
                    }) => tokio::time::sleep(Duration::from_millis(5)).await,
                    built => return built,
                }
            }
        })
        .await
        .expect("the dropped machine's execution custody of the store is released")
        .expect("governed persistent machine")
    }

    fn try_persistent(
        store: Arc<crate::store::InMemoryRuntimeStore>,
        selection: Option<meerkat_core::ControllerModelSelection>,
        custody: Arc<Custody>,
    ) -> Result<Self, crate::RuntimeDriverError> {
        let mut chosen = None;
        let machine =
            MeerkatMachine::persistent_governed_with_host_for_test(store, None, |machine| {
                let host = Arc::new(match selection {
                    Some(selection) => TestIngress::with_selection(
                        machine.generated_auth_lease_handle(),
                        selection,
                    ),
                    None => TestIngress::isolated(machine.generated_auth_lease_handle()),
                });
                chosen = Some(host.selection().clone());
                host as Arc<dyn crate::input_authority::NativeWorkAuthorizationHost>
            })?;
        let binder = Arc::new(TestBinder::new(
            chosen.expect("the host's selection"),
            custody,
        ));
        machine
            .install_peer_ingress_binder(binder.clone())
            .expect("binder installs before any session");
        Ok(Self {
            adapter: Arc::new(machine),
            binder,
        })
    }

    async fn session(&self) -> SessionId {
        let session_id = SessionId::new();
        self.register(&session_id).await;
        session_id
    }

    async fn register(&self, session_id: &SessionId) {
        self.adapter
            .register_session(session_id.clone())
            .await
            .expect("register session");
        self.adapter
            .support_governed_work_for_test(session_id)
            .await;
    }

    async fn input_count(&self, session_id: &SessionId) -> usize {
        self.adapter
            .meerkat_machine_spine_snapshot(session_id)
            .await
            .expect("registered session snapshot")
            .ledger
            .input_count
    }

    /// Drain `runtime`'s queue for `session_id` once, its items admitted by
    /// a transport that established their senders as `authentication`.
    async fn drain(
        &self,
        session_id: &SessionId,
        runtime: &Arc<OneShotPeerRequestRuntime>,
        authentication: SenderAuthentication,
    ) {
        runtime.queue.authenticate_senders(authentication);
        let drain = spawn_authorized_test_comms_drain(
            self.adapter.clone(),
            session_id.clone(),
            runtime.clone(),
            Duration::from_millis(10),
        )
        .await;
        tokio::time::timeout(Duration::from_secs(10), drain)
            .await
            .expect("the drain exits")
            .expect("the drain task does not panic");
    }
}

fn message_runtime(candidate: PeerInputCandidate) -> Arc<OneShotPeerRequestRuntime> {
    Arc::new(OneShotPeerRequestRuntime::with_complete_authority(
        candidate,
        Arc::new(CountingPeerInteractionHandle::default()),
    ))
}

fn terminal_response() -> PeerInputCandidate {
    response_candidate(
        PeerInputClass::ResponseTerminal,
        Some(meerkat_core::interaction::TerminalityClass::Terminal {
            disposition: meerkat_core::interaction::TerminalDisposition::Completed,
        }),
    )
}

fn progress_response() -> PeerInputCandidate {
    response_candidate(
        PeerInputClass::ResponseProgress,
        Some(meerkat_core::interaction::TerminalityClass::Progress),
    )
}

/// A message, a request, a terminal response and a progress response from
/// a sender the listener verified are each offered to the binder with the
/// delivery's facts, admitted as bound (the input id is Core's one id for
/// the delivery), and the binding's custody settles `Admitted`. The durable
/// classes' claims end `RuntimeAccepted`; the responses are volatile.
#[tokio::test]
async fn a_verified_peer_delivery_is_admitted_as_the_binder_binds_it() {
    for (candidate, durable) in [
        (actionable_message_candidate(0), true),
        (
            inbound_peer_request_candidate(PeerInputClass::ActionableRequest),
            true,
        ),
        (terminal_response(), false),
        (progress_response(), false),
    ] {
        let fixture = Governed::storeless(true);
        let session_id = fixture.session().await;
        let class = candidate.class();
        let sender = candidate.from_peer_id().expect("a sender");
        let runtime = message_runtime(candidate);

        fixture
            .drain(
                &session_id,
                &runtime,
                SenderAuthentication::SignatureVerified,
            )
            .await;

        let calls = fixture.binder.calls();
        assert_eq!(calls.len(), 1, "{class:?}: the delivery is offered once");
        let call = &calls[0];
        assert_eq!(call.session_id, session_id);
        let PeerIngressOrigin::Comms(origin) = &call.origin else {
            panic!("{class:?}: a comms origin: {:?}", call.origin);
        };
        assert_eq!(origin.sender, sender, "{class:?}: the verified sender");
        assert_eq!(
            origin.sender_authentication,
            SenderAuthentication::SignatureVerified
        );
        assert_eq!(origin.class, class);
        assert_eq!(
            matches!(origin.claim, PeerIngressClaimKind::Durable { .. }),
            durable,
            "{class:?}: the claim kind"
        );
        assert_eq!(
            call.input_id,
            crate::input_authority::delivery_input_id(&call.origin, &call.event_key),
            "{class:?}: Core hands the binder its one id for the delivery"
        );
        assert_eq!(
            fixture.input_count(&session_id).await,
            1,
            "{class:?}: the bound delivery is admitted"
        );
        assert_eq!(
            fixture.binder.settlements(),
            vec![Settlement::Admitted],
            "{class:?}: native admission settles the binding's custody"
        );
        if durable {
            assert!(
                matches!(
                    runtime.queue.committed_outcomes().as_slice(),
                    [Some(Terminal::RuntimeAccepted { input_id })] if *input_id == call.input_id
                ),
                "{class:?}: {:?}",
                runtime.queue.committed_outcomes()
            );
        }
        assert_eq!(runtime.queue.remaining(), 0);
    }
}

/// The binder's `Denied` ends a durable delivery `RuntimeRejected`, admits
/// nothing, and leaves no custody to settle.
#[tokio::test]
async fn a_denied_binding_ends_the_delivery_rejected() {
    let fixture = Governed::storeless(true);
    let session_id = fixture.session().await;
    fixture.binder.answer(&session_id, [Answer::Deny]);
    let runtime = message_runtime(actionable_message_candidate(0));

    fixture
        .drain(
            &session_id,
            &runtime,
            SenderAuthentication::SignatureVerified,
        )
        .await;

    assert_eq!(fixture.binder.calls().len(), 1);
    assert_eq!(fixture.input_count(&session_id).await, 0);
    assert!(
        matches!(
            runtime.queue.committed_outcomes().as_slice(),
            [Some(Terminal::RuntimeRejected { .. })]
        ),
        "{:?}",
        runtime.queue.committed_outcomes()
    );
    assert!(fixture.binder.settlements().is_empty());
}

/// A malformed binding (Core's input with more changed than the
/// association and the ingress observation), or one naming another
/// delivery's work, is refused for good: the delivery ends
/// `RuntimeRejected`, its custody settles `NotAdmitted`, and the session's
/// next delivery is offered and admitted.
#[tokio::test]
async fn a_malformed_binding_ends_rejected_and_the_next_delivery_is_admitted() {
    for malformed in [Answer::BindAltered, Answer::BindOtherWork] {
        let fixture = Governed::storeless(true);
        let session_id = fixture.session().await;
        fixture
            .binder
            .answer(&session_id, [malformed, Answer::Bind]);
        let runtime = message_runtime(actionable_message_candidate(0));
        runtime.queue.push(actionable_message_candidate(1));

        fixture
            .drain(
                &session_id,
                &runtime,
                SenderAuthentication::SignatureVerified,
            )
            .await;

        assert_eq!(fixture.binder.calls().len(), 2, "{malformed:?}");
        assert!(
            matches!(
                runtime.queue.committed_outcomes().as_slice(),
                [
                    Some(Terminal::RuntimeRejected { .. }),
                    Some(Terminal::RuntimeAccepted { .. })
                ]
            ),
            "{malformed:?}: {:?}",
            runtime.queue.committed_outcomes()
        );
        assert_eq!(fixture.input_count(&session_id).await, 1, "{malformed:?}");
        assert_eq!(
            fixture.binder.settlements(),
            vec![Settlement::NotAdmitted, Settlement::Admitted],
            "{malformed:?}"
        );
    }
}

/// A `NotReady` binding admits nothing and keeps the durable delivery as
/// the session's FIFO head, unrefused: the later delivery behind it is not
/// offered. Once the binder binds, the head is admitted first and the later
/// delivery after it.
#[tokio::test]
async fn a_not_ready_binding_keeps_the_delivery_at_the_head_until_bound() {
    let fixture = Governed::storeless(true);
    let session_id = fixture.session().await;
    fixture.binder.answer(&session_id, [Answer::NotReady]);
    let head = actionable_message_candidate(0);
    let head_id = head.interaction.id;
    let runtime = message_runtime(head);
    runtime.queue.push(actionable_message_candidate(1));

    fixture
        .drain(
            &session_id,
            &runtime,
            SenderAuthentication::SignatureVerified,
        )
        .await;

    assert_eq!(fixture.binder.calls().len(), 1);
    assert!(runtime.queue.committed_outcomes().is_empty());
    assert_eq!(
        runtime.queue.remaining(),
        2,
        "the head is kept, not refused"
    );
    assert_eq!(fixture.input_count(&session_id).await, 0);

    fixture
        .drain(
            &session_id,
            &runtime,
            SenderAuthentication::SignatureVerified,
        )
        .await;

    let calls = fixture.binder.calls();
    assert_eq!(calls.len(), 3);
    let interaction = |call: &BindCall| match &call.origin {
        PeerIngressOrigin::Comms(origin) => origin.interaction_id,
        other => panic!("a comms origin: {other:?}"),
    };
    assert_eq!(interaction(&calls[0]), head_id);
    assert_eq!(
        interaction(&calls[1]),
        head_id,
        "the head is offered again first"
    );
    assert_ne!(interaction(&calls[2]), head_id);
    assert!(
        matches!(
            runtime.queue.committed_outcomes().as_slice(),
            [
                Some(Terminal::RuntimeAccepted { .. }),
                Some(Terminal::RuntimeAccepted { .. })
            ]
        ),
        "{:?}",
        runtime.queue.committed_outcomes()
    );
    assert_eq!(fixture.input_count(&session_id).await, 2);
}

/// A plain external event has no sender, and a delivery whose sender an
/// open-auth listener only claimed was not established: neither is offered
/// to the binder, and the governed runtime refuses them as before.
#[tokio::test]
async fn deliveries_without_an_established_sender_are_never_offered() {
    for (candidate, authentication) in [
        (
            host_event_candidate(InteractionId(Uuid::new_v4())),
            SenderAuthentication::SignatureVerified,
        ),
        (
            actionable_message_candidate(0),
            SenderAuthentication::Unverified,
        ),
    ] {
        let fixture = Governed::storeless(true);
        let session_id = fixture.session().await;
        let runtime = message_runtime(candidate);

        fixture.drain(&session_id, &runtime, authentication).await;

        assert!(
            fixture.binder.calls().is_empty(),
            "{authentication:?}: never offered"
        );
        assert_eq!(fixture.input_count(&session_id).await, 0);
        assert!(
            matches!(
                runtime.queue.committed_outcomes().as_slice(),
                [Some(Terminal::RuntimeRejected { .. })]
            ),
            "{authentication:?}: {:?}",
            runtime.queue.committed_outcomes()
        );
    }
}

/// Without a binder a governed runtime refuses a verified delivery as
/// before, and a binder that answers `NotOffered` leaves it to that same
/// refusal. An ungoverned runtime admits it unbound, and refuses a binder.
#[tokio::test]
async fn without_a_binding_a_governed_runtime_refuses_and_an_ungoverned_one_admits() {
    let unbound = Governed::storeless(false);
    let session_id = unbound.session().await;
    let runtime = message_runtime(actionable_message_candidate(0));
    unbound
        .drain(
            &session_id,
            &runtime,
            SenderAuthentication::SignatureVerified,
        )
        .await;
    assert!(unbound.binder.calls().is_empty());
    assert_eq!(unbound.input_count(&session_id).await, 0);
    assert!(matches!(
        runtime.queue.committed_outcomes().as_slice(),
        [Some(Terminal::RuntimeRejected { .. })]
    ));

    let not_offered = Governed::storeless(true);
    let session_id = not_offered.session().await;
    not_offered.binder.answer(&session_id, [Answer::NotOffered]);
    let runtime = message_runtime(actionable_message_candidate(0));
    not_offered
        .drain(
            &session_id,
            &runtime,
            SenderAuthentication::SignatureVerified,
        )
        .await;
    assert_eq!(not_offered.binder.calls().len(), 1);
    assert_eq!(not_offered.input_count(&session_id).await, 0);
    assert!(matches!(
        runtime.queue.committed_outcomes().as_slice(),
        [Some(Terminal::RuntimeRejected { .. })]
    ));

    let ungoverned = Arc::new(MeerkatMachine::ephemeral());
    let binder = Arc::new(TestBinder::new(
        TestIngress::isolated(ungoverned.generated_auth_lease_handle())
            .selection()
            .clone(),
        Arc::default(),
    ));
    assert_eq!(
        ungoverned.install_peer_ingress_binder(binder.clone()),
        Err(crate::PeerIngressBinderInstallRefused::Ungoverned)
    );
    let session_id = SessionId::new();
    ungoverned
        .register_session(session_id.clone())
        .await
        .expect("register session");
    let runtime = message_runtime(actionable_message_candidate(0));
    runtime
        .queue
        .authenticate_senders(SenderAuthentication::SignatureVerified);
    let drain = spawn_authorized_test_comms_drain(
        ungoverned.clone(),
        session_id.clone(),
        runtime.clone(),
        Duration::from_millis(10),
    )
    .await;
    tokio::time::timeout(Duration::from_secs(10), drain)
        .await
        .expect("the drain exits")
        .expect("the drain task does not panic");
    assert!(binder.calls().is_empty());
    assert!(matches!(
        runtime.queue.committed_outcomes().as_slice(),
        [Some(Terminal::RuntimeAccepted { .. })]
    ));
}

/// A redelivery bound verbatim deduplicates onto the first admission; one
/// bound under another requester is refused as a replay conflict, for good:
/// it ends `RuntimeRejected` and admits nothing more.
#[tokio::test]
async fn a_redelivery_deduplicates_and_a_drifted_rebind_is_refused() {
    let fixture = Governed::storeless(true);
    let session_id = fixture.session().await;
    let delivery = actionable_message_candidate(0);
    fixture.binder.answer(
        &session_id,
        [
            Answer::Bind,
            Answer::Bind,
            Answer::BindAs("another-requester"),
        ],
    );
    let runtime = message_runtime(delivery.clone());
    runtime.queue.push(delivery.clone());
    runtime.queue.push(delivery);

    fixture
        .drain(
            &session_id,
            &runtime,
            SenderAuthentication::SignatureVerified,
        )
        .await;

    assert_eq!(fixture.binder.calls().len(), 3);
    let outcomes = runtime.queue.committed_outcomes();
    assert!(
        matches!(
            outcomes.as_slice(),
            [
                Some(Terminal::RuntimeAccepted { .. }),
                Some(Terminal::RuntimeDeduplicated { .. }),
                Some(Terminal::RuntimeRejected { .. })
            ]
        ),
        "{outcomes:?}"
    );
    assert_eq!(fixture.input_count(&session_id).await, 1, "admitted once");
}

/// After a restart the host re-binds a delivery the store admitted, and
/// ended, with the association it enrolled: the redelivery deduplicates.
/// A re-bind naming another requester is refused as a replay conflict
/// although no live row holds the first admission any more: the store
/// still names its input under another qualified key.
#[tokio::test]
async fn after_a_restart_an_ended_delivery_deduplicates_and_a_drifted_rebind_is_refused() {
    let store = Arc::new(crate::store::InMemoryRuntimeStore::new());
    let custody = Arc::<Custody>::default();
    let session_id = SessionId::new();
    let delivery = actionable_message_candidate(0);
    let (selection, admitted) = {
        let first = Governed::persistent(Arc::clone(&store), None, Arc::clone(&custody));
        first.register(&session_id).await;
        let runtime = message_runtime(delivery.clone());
        first
            .drain(
                &session_id,
                &runtime,
                SenderAuthentication::SignatureVerified,
            )
            .await;
        let outcomes = runtime.queue.committed_outcomes();
        let [Some(Terminal::RuntimeAccepted { input_id })] = outcomes.as_slice() else {
            panic!("the delivery is admitted: {outcomes:?}");
        };
        (first.binder.selection.clone(), input_id.clone())
    };
    // The admitted input ends, as its run's commit would end it.
    let runtime_id = MeerkatMachine::logical_runtime_id(&session_id);
    {
        use crate::store::RuntimeStore;
        let mut ended = store
            .load_input_state(&runtime_id, &admitted)
            .await
            .expect("read the admitted row")
            .expect("the admitted row");
        ended.seed.phase = crate::input_state::InputLifecycleState::Consumed;
        ended.seed.terminal_outcome = Some(crate::input_state::InputTerminalOutcome::Consumed);
        ended.seed.recovery_lane = None;
        ended.seed.last_run_id = Some(meerkat_core::lifecycle::RunId::new());
        ended.seed.last_boundary_sequence = Some(1);
        store
            .persist_input_state(
                &runtime_id,
                &crate::input_state::InputStatePersistenceRecord::from_machine_snapshot(ended)
                    .expect("an ended row"),
            )
            .await
            .expect("end the admitted input");
    }

    let restarted = Governed::restarted(Arc::clone(&store), selection, custody).await;
    restarted.register(&session_id).await;
    restarted.binder.answer(
        &session_id,
        [Answer::Bind, Answer::BindAs("another-requester")],
    );
    let runtime = message_runtime(delivery.clone());
    runtime.queue.push(delivery);
    restarted
        .drain(
            &session_id,
            &runtime,
            SenderAuthentication::SignatureVerified,
        )
        .await;

    let outcomes = runtime.queue.committed_outcomes();
    assert!(
        matches!(
            outcomes.as_slice(),
            [
                Some(Terminal::RuntimeDeduplicated { .. }),
                Some(Terminal::RuntimeRejected { .. })
            ]
        ),
        "{outcomes:?}"
    );
    use crate::store::RuntimeStore;
    let row = store
        .load_input_state(&runtime_id, &admitted)
        .await
        .expect("read the admitted row")
        .expect("the admitted row");
    assert_eq!(
        row.seed.terminal_outcome,
        Some(crate::input_state::InputTerminalOutcome::Consumed),
        "the ended row is not written over"
    );
}

/// A binder that stalls for one session holds back only that session: the
/// drain awaits it holding no session or runtime lock (another admission
/// to the same session completes meanwhile), and another session's delivery
/// is admitted while it stalls. Released, the stalled delivery is admitted.
#[tokio::test]
async fn a_stalled_binder_holds_back_only_its_own_session() {
    let fixture = Governed::storeless(true);
    let stalled_session = fixture.session().await;
    let other_session = fixture.session().await;
    fixture.binder.answer(&stalled_session, [Answer::Stall]);
    let stalled_runtime = message_runtime(actionable_message_candidate(0));
    stalled_runtime
        .queue
        .authenticate_senders(SenderAuthentication::SignatureVerified);
    let stalled_drain = spawn_authorized_test_comms_drain(
        fixture.adapter.clone(),
        stalled_session.clone(),
        stalled_runtime.clone(),
        Duration::from_millis(10),
    )
    .await;
    tokio::time::timeout(Duration::from_secs(10), fixture.binder.stalled.notified())
        .await
        .expect("the stalled session's bind is in flight");

    // Nothing of the stalled session is locked across the await.
    let refused = tokio::time::timeout(
        Duration::from_secs(5),
        fixture.adapter.accept_input_with_completion(
            &stalled_session,
            crate::Input::Prompt(crate::input::PromptInput::new("unbound", None)),
        ),
    )
    .await
    .expect("the stalled session admits other work meanwhile");
    assert!(refused.is_err(), "an unbound input is refused as before");
    tokio::time::timeout(
        Duration::from_secs(5),
        fixture
            .adapter
            .runtime_state(&MeerkatMachine::logical_runtime_id(&stalled_session)),
    )
    .await
    .expect("the stalled session's runtime answers meanwhile")
    .expect("runtime state");

    let other_runtime = message_runtime(actionable_message_candidate(1));
    fixture
        .drain(
            &other_session,
            &other_runtime,
            SenderAuthentication::SignatureVerified,
        )
        .await;
    assert_eq!(fixture.input_count(&other_session).await, 1);
    assert_eq!(fixture.input_count(&stalled_session).await, 0);

    fixture.binder.release.notify_one();
    tokio::time::timeout(Duration::from_secs(10), stalled_drain)
        .await
        .expect("the released drain exits")
        .expect("the drain task does not panic");
    assert_eq!(fixture.input_count(&stalled_session).await, 1);
    assert!(matches!(
        stalled_runtime.queue.committed_outcomes().as_slice(),
        [Some(Terminal::RuntimeAccepted { .. })]
    ));
}

fn supervisor_delivery_input(session_id: &SessionId) -> crate::Input {
    peer_input_from_delivery_payload(
        session_id,
        PeerId::parse(PEER_ID_SUPERVISOR).expect("supervisor peer id"),
        BridgeDeliveryPayload {
            objective_id: None,
            system_prompt: None,
            injected_context: Vec::new(),
            transient_turn_context: None,
            supervisor: supervisor_bridge_spec(),
            epoch: 1,
            protocol_version: SUPERVISOR_BRIDGE_PROTOCOL_VERSION,
            input_id: Uuid::new_v4().to_string(),
            transcript_interaction_id: None,
            content: meerkat_core::types::ContentInput::Text("member work".to_string()),
            handling_mode: HandlingMode::Queue,
            expected_member: None,
            turn: None,
            outcome_tracking: None,
            bounded_result_spec: None,
        },
    )
    .expect("the delivery lowers")
}

/// A supervisor-bridge member delivery: a supervisor the transport did not
/// establish is never offered (it keeps the unbound path, which a governed
/// runtime refuses); an established one is offered as a supervisor origin
/// and its binding is admitted under the delivery's residency, its custody
/// settled `Admitted`; a binder that does not answer within the bridge's
/// bound leaves the delivery pending.
#[tokio::test]
async fn a_supervisor_delivery_is_bound_only_from_an_established_supervisor() {
    let fixture = Governed::storeless(true);
    let session_id = fixture.session().await;
    let supervisor = PeerId::parse(PEER_ID_SUPERVISOR).expect("supervisor peer id");

    let forged = bind_supervisor_member_delivery(
        &fixture.adapter,
        &session_id,
        SenderAuthentication::Unverified,
        supervisor,
        InteractionId(Uuid::new_v4()),
        false,
        supervisor_delivery_input(&session_id),
        None,
    )
    .await;
    assert!(matches!(forged, GovernedPeerBind::Unbound(_)));
    assert!(fixture.binder.calls().is_empty(), "never offered");

    for tracked in [false, true] {
        let input = supervisor_delivery_input(&session_id);
        let payload_input_id = input.id().clone();
        let GovernedPeerBind::Bound { input, custody } = bind_supervisor_member_delivery(
            &fixture.adapter,
            &session_id,
            SenderAuthentication::SignatureVerified,
            supervisor,
            InteractionId(Uuid::new_v4()),
            tracked,
            input,
            None,
        )
        .await
        else {
            panic!("tracked {tracked}: an established supervisor's delivery is bound");
        };
        let call = fixture.binder.calls().pop().expect("offered");
        assert!(
            matches!(
                &call.origin,
                PeerIngressOrigin::SupervisorDelivery(origin)
                    if origin.supervisor == supervisor && origin.tracked == tracked
            ),
            "{:?}",
            call.origin
        );
        assert_eq!(
            call.input_id, payload_input_id,
            "tracked {tracked}: a supervisor delivery keeps its payload input id"
        );
        let (outcome, _) = fixture
            .adapter
            .accept_governed_peer_input(
                &session_id,
                input,
                crate::meerkat_machine_types::MemberResidencyExpectation::PeerOnly,
                Some(custody),
            )
            .await
            .expect("the bound delivery is admitted");
        assert!(
            matches!(
                &outcome,
                crate::accept::AcceptOutcome::Accepted { input_id, .. }
                    if *input_id == payload_input_id
            ),
            "tracked {tracked}: the supervisor reads its own payload id back: {outcome:?}"
        );
    }
    assert_eq!(
        fixture.binder.settlements(),
        vec![Settlement::Admitted, Settlement::Admitted]
    );

    fixture.binder.answer(&session_id, [Answer::Stall]);
    let started = std::time::Instant::now();
    let pending = bind_supervisor_member_delivery(
        &fixture.adapter,
        &session_id,
        SenderAuthentication::SignatureVerified,
        supervisor,
        InteractionId(Uuid::new_v4()),
        false,
        supervisor_delivery_input(&session_id),
        None,
    )
    .await;
    assert!(matches!(pending, GovernedPeerBind::Pending(_)));
    assert!(started.elapsed() < Duration::from_secs(5), "bounded");
}

/// The binder is installed once, after the host, before any session: a
/// second install is refused typed and the first binder keeps serving; an
/// install once a session is registered is refused typed and the runtime
/// stays without a binder, so its deliveries take today's refusal.
#[tokio::test]
async fn a_binder_installs_once_and_only_before_any_session() {
    let fixture = Governed::storeless(true);
    let second = Arc::new(TestBinder::new(
        fixture.binder.selection.clone(),
        Arc::default(),
    ));
    assert_eq!(
        fixture.adapter.install_peer_ingress_binder(second.clone()),
        Err(crate::PeerIngressBinderInstallRefused::AlreadyInstalled)
    );
    let session_id = fixture.session().await;
    let runtime = message_runtime(actionable_message_candidate(0));
    fixture
        .drain(
            &session_id,
            &runtime,
            SenderAuthentication::SignatureVerified,
        )
        .await;
    assert_eq!(fixture.binder.calls().len(), 1, "the first binder serves");
    assert!(
        second.calls().is_empty(),
        "the refused binder is never asked"
    );
    assert!(matches!(
        runtime.queue.committed_outcomes().as_slice(),
        [Some(Terminal::RuntimeAccepted { .. })]
    ));

    let late = Governed::storeless(false);
    let session_id = late.session().await;
    assert_eq!(
        late.adapter
            .install_peer_ingress_binder(late.binder.clone()),
        Err(crate::PeerIngressBinderInstallRefused::SessionsRegistered)
    );
    assert!(!late.adapter.has_peer_ingress_binder());
    let runtime = message_runtime(actionable_message_candidate(0));
    late.drain(
        &session_id,
        &runtime,
        SenderAuthentication::SignatureVerified,
    )
    .await;
    assert!(late.binder.calls().is_empty(), "nothing was installed");
    assert!(matches!(
        runtime.queue.committed_outcomes().as_slice(),
        [Some(Terminal::RuntimeRejected { .. })]
    ));
}

/// A runtime with no binder treats every governed delivery exactly as a
/// binder answering `NotOffered`: Core admits Core's own projection unbound
/// (its id included, nothing Core derived for a binding), and a governed
/// runtime refuses it. A comms delivery ends `RuntimeRejected` either way, and
/// a supervisor delivery takes its unbound path with its input unchanged.
#[tokio::test]
async fn no_binder_is_exactly_the_not_offered_path() {
    let mut outcomes = Vec::new();
    for install in [false, true] {
        let fixture = Governed::storeless(install);
        let session_id = fixture.session().await;
        if install {
            fixture
                .binder
                .answer(&session_id, [Answer::NotOffered, Answer::NotOffered]);
        }
        let runtime = message_runtime(actionable_message_candidate(0));
        fixture
            .drain(
                &session_id,
                &runtime,
                SenderAuthentication::SignatureVerified,
            )
            .await;
        assert_eq!(
            fixture.input_count(&session_id).await,
            0,
            "install {install}"
        );
        assert!(fixture.binder.settlements().is_empty());
        let terminal = match runtime.queue.committed_outcomes().as_slice() {
            [Some(Terminal::RuntimeRejected { .. })] => "rejected",
            other => panic!("install {install}: {other:?}"),
        };

        let input = supervisor_delivery_input(&session_id);
        let projected = serde_json::to_vec(&input).expect("encode the projection");
        let GovernedPeerBind::Unbound(unbound) = bind_supervisor_member_delivery(
            &fixture.adapter,
            &session_id,
            SenderAuthentication::SignatureVerified,
            PeerId::parse(PEER_ID_SUPERVISOR).expect("supervisor peer id"),
            InteractionId(Uuid::new_v4()),
            false,
            input,
            None,
        )
        .await
        else {
            panic!("install {install}: the supervisor delivery is not bound");
        };
        assert_eq!(
            serde_json::to_vec(&unbound).expect("encode the unbound input"),
            projected,
            "install {install}: the unbound path admits Core's own projection"
        );
        outcomes.push((terminal, fixture.binder.calls().len()));
    }
    assert_eq!(outcomes, vec![("rejected", 0), ("rejected", 2)]);
}

/// A supervisor delivery the binder could not bind now is answered as a
/// rejected delivery typed `NotReady`, with the member runtime's state and the
/// cause in its reason, so the mob layer or the sender can tell it is
/// retryable with the same input id.
#[tokio::test]
async fn a_pending_supervisor_binding_is_rejected_typed_not_ready() {
    let fixture = Governed::storeless(true);
    let session_id = fixture.session().await;
    let response = governed_pending_delivery_rejection(
        &fixture.adapter,
        &session_id,
        "payload-input",
        &crate::RuntimeDriverError::ControllerReadinessUnavailable {
            reason: meerkat_core::authorization::ControllerReadinessFailure::ExecutorUnavailable,
        },
    )
    .await;
    assert_eq!(response.input_id, "payload-input");
    assert_eq!(response.canonical_input_id, None);
    let BridgeDeliveryOutcome::Rejected { cause, reason } = &response.outcome else {
        panic!("a rejected delivery: {response:?}");
    };
    assert!(
        matches!(cause, BridgeDeliveryRejectionCause::NotReady { .. }),
        "{cause:?}"
    );
    assert!(reason.contains("not ready"), "{reason}");
}

/// A governed supervisor delivery is admitted under its key's qualification
/// and keeps its payload input id as its input id. Its tracked read
/// (`tracked_delivery_input_state`) finds it by that id, live and from the
/// store after a restart, because the row's own retained association
/// qualifies the payload id to its admission key. Another id, and another
/// session, name nothing. The by-key reads keep only the machine binding, as
/// on every runtime: the payload id is no binding of a governed row.
#[tokio::test]
async fn a_governed_supervisor_delivery_is_read_by_its_payload_id() {
    use crate::service_ext::SessionServiceRuntimeExt as _;

    let store = Arc::new(crate::store::InMemoryRuntimeStore::new());
    let custody = Arc::<Custody>::default();
    let session_id = SessionId::new();
    let supervisor = PeerId::parse(PEER_ID_SUPERVISOR).expect("supervisor peer id");
    let other_id = Uuid::new_v4().to_string();
    let (selection, payload_input_id) = {
        let first = Governed::persistent(Arc::clone(&store), None, Arc::clone(&custody));
        first.register(&session_id).await;
        let input = supervisor_delivery_input(&session_id);
        let payload_input_id = input.id().clone();
        let GovernedPeerBind::Bound { input, custody } = bind_supervisor_member_delivery(
            &first.adapter,
            &session_id,
            SenderAuthentication::SignatureVerified,
            supervisor,
            InteractionId(Uuid::new_v4()),
            true,
            input,
            None,
        )
        .await
        else {
            panic!("an established supervisor's delivery is bound");
        };
        first
            .adapter
            .accept_governed_peer_input(
                &session_id,
                input,
                crate::meerkat_machine_types::MemberResidencyExpectation::PeerOnly,
                Some(custody),
            )
            .await
            .expect("the bound delivery is admitted");
        let id = payload_input_id.to_string();
        let live = first
            .adapter
            .tracked_delivery_input_state(&session_id, &id)
            .await
            .expect("live tracked read")
            .expect("the payload id reads the live governed row");
        assert_eq!(live.state.input_id, payload_input_id);
        assert!(
            live.state
                .idempotency_key
                .as_ref()
                .is_some_and(|admitted| admitted.0 != id),
            "admitted under the key's qualification"
        );
        assert!(live.admitted_under_idempotency_key(&id));
        assert!(!live.admitted_under_idempotency_key(&other_id));
        assert!(
            first
                .adapter
                .tracked_delivery_input_state(&session_id, &other_id)
                .await
                .expect("live tracked read")
                .is_none(),
            "another id names nothing"
        );
        assert!(
            first
                .adapter
                .input_state_by_idempotency_key(&session_id, &id)
                .await
                .expect("live key read")
                .is_none(),
            "the payload id is no binding of the governed row"
        );
        assert!(matches!(
            first
                .adapter
                .tracked_delivery_input_state(&session_id, "not-an-input-id")
                .await,
            Err(crate::RuntimeDriverError::ValidationFailed { .. })
        ));
        (first.binder.selection.clone(), payload_input_id)
    };

    let restarted = Governed::restarted(Arc::clone(&store), selection, custody).await;
    let id = payload_input_id.to_string();
    let durable = restarted
        .adapter
        .tracked_delivery_input_state(&session_id, &id)
        .await
        .expect("durable tracked read")
        .expect("the payload id reads the stored governed row");
    assert_eq!(durable.state.input_id, payload_input_id);
    assert!(durable.admitted_under_idempotency_key(&id));
    assert!(
        restarted
            .adapter
            .durable_input_state_by_idempotency_key(&session_id, &id)
            .await
            .expect("durable-only key read")
            .is_none(),
        "the payload id is no indexed key of the governed row"
    );
    assert!(
        restarted
            .adapter
            .tracked_delivery_input_state(&session_id, &other_id)
            .await
            .expect("durable tracked read")
            .is_none(),
        "another id names nothing"
    );
}

/// A row admitted without an association is admitted only under its own
/// key: never under the qualification a governed row's association would
/// give the same key.
#[test]
fn an_ungoverned_row_is_admitted_only_under_its_own_key() {
    let input_id = meerkat_core::lifecycle::InputId::new();
    let key = input_id.to_string();
    let mut stored = crate::input_state::StoredInputState::new_accepted(input_id.clone());
    stored.state.idempotency_key = Some(IdempotencyKey::new(key.clone()));
    assert!(!crate::input_authority::governed_row_admitted_under(
        &stored.state,
        &key
    ));
    assert!(stored.admitted_under_idempotency_key(&key), "its own key");
    stored.state.idempotency_key = Some(IdempotencyKey::new(format!(
        "local-governed-v1:{}",
        "00".repeat(32)
    )));
    assert!(!stored.admitted_under_idempotency_key(&key));
}

/// Governed origins on the drain: an in-process delivery from governed work
/// is offered with its origin, a binding of it must keep the original
/// requester, and Core's own binder keeps it.
mod governed_origin {
    use super::*;
    use crate::input_authority::{
        GovernedPeerOrigin, OriginalRequesterPeerBinder, PeerServiceBasis, PeerServiceFuture,
        PeerServiceGrant, PeerServiceRefusal, PeerServiceRequest,
    };
    use meerkat_authorization_contracts::constraints::{
        AudienceRef, ExecutionRestrictions, ResourceDomain,
    };
    use meerkat_authorization_contracts::evidence::{EvidenceDigest, HistoricalEvidenceRef};
    use meerkat_authorization_contracts::protocol::ContractRequirements;
    use meerkat_authorization_contracts::resource::ResourceRef;
    use meerkat_authorization_contracts::work_association::{
        GrantLineageRef, InputAuthorityAssociation, InputAuthorityAssociationCandidate,
        NativeWorkTarget, OriginalWorkRef, QualifiedIngressNamespace, WorkAuthorityBasis,
    };

    /// A principal in the domain the drain fixtures' host admits.
    fn principal(value: &str) -> meerkat_core::PrincipalRef {
        meerkat_core::PrincipalRef::in_domain(
            meerkat_core::PrincipalKind::ServiceAccount,
            value,
            meerkat_core::TrustDomainId::new("native-test").expect("domain"),
        )
        .expect("qualified")
    }

    fn id(value: &str) -> EvidenceId {
        EvidenceId::new(value).expect("fixture id")
    }

    fn evidence(value: &str) -> HistoricalEvidenceRef {
        HistoricalEvidenceRef {
            resource: ResourceRef {
                domain: ResourceDomain {
                    authority: principal("owner"),
                    namespace: "fixture".into(),
                },
                resource_id: value.into(),
            },
            revision: id("r1"),
            digest: EvidenceDigest::from_array([7; 32]),
        }
    }

    fn lineage(grant: &str) -> GrantLineageRef {
        GrantLineageRef {
            root_authority: principal("grant-owner"),
            authority_namespace: id("controller"),
            authority_generation: 1,
            authority_incarnation: serde_json::from_value(serde_json::json!(
                "00000000-0000-4000-8000-000000000001"
            ))
            .expect("fixture incarnation data"),
            grant_id: id(grant),
            issued_revision: 1,
        }
    }

    fn work(name: &str) -> OriginalWorkRef {
        OriginalWorkRef {
            authority: principal("ingress"),
            work: id(name),
        }
    }

    /// The requester's admitted work on the sending agent. The fixtures'
    /// host admits a peer work whose ingress actor is `ingress`, so the
    /// sending agent is that principal here.
    fn sender_association(
        selection: &meerkat_core::ControllerModelSelection,
    ) -> InputAuthorityAssociation {
        InputAuthorityAssociation::new(InputAuthorityAssociationCandidate {
            requester: principal("caller"),
            ingress_actor: principal("chat"),
            represented_subject: None,
            original_authentication: evidence("caller-authentication"),
            logical_executor: principal("ingress"),
            target: NativeWorkTarget {
                logical_owner: principal("native-owner"),
                logical_runtime: id("sender-runtime"),
                context: id("context"),
                context_generation: 1,
                audience: AudienceRef::Principal {
                    principal: principal("audience"),
                },
            },
            original_work: work("caller-question"),
            root_event: evidence("caller-event"),
            contributing_work: vec![work("caller-source")],
            authority_basis: WorkAuthorityBasis::GrantLineage {
                lineage: vec![lineage("caller-delegation")],
            },
            controller_grant_lineage: vec![lineage("controller-leaf")],
            controller_model: Some(selection.clone()),
            controller_ceiling: ExecutionRestrictions::unrestricted(),
            admitted_ceiling: ExecutionRestrictions::unrestricted(),
            source_observations: Vec::new(),
            ingress_namespace: QualifiedIngressNamespace {
                realm: meerkat_core::connection::RealmId::parse("native-test").expect("realm"),
                ingress: ResourceDomain {
                    authority: principal("ingress"),
                    namespace: "prompts".into(),
                },
                occurrence_scope: id("caller-occurrence"),
            },
            contract: ContractRequirements::local_governed_v1(),
        })
        .expect("the sending work's claims")
    }

    fn sender_origin(selection: &meerkat_core::ControllerModelSelection) -> GovernedPeerOrigin {
        GovernedPeerOrigin::from_associations([&sender_association(selection)])
            .expect("one staged original")
    }

    /// A controller transport of `selection` that is never called.
    struct Controller(meerkat_core::ControllerModelSelection);

    #[async_trait::async_trait]
    impl meerkat_core::AgentLlmClient for Controller {
        fn controller_model_selection(&self) -> Option<meerkat_core::ControllerModelSelection> {
            Some(self.0.clone())
        }
        async fn stream_response(
            &self,
            _: &[meerkat_core::Message],
            _: &[Arc<meerkat_core::ToolDef>],
            _: u32,
            _: Option<f32>,
            _: Option<&meerkat_core::ProviderParamsOverride>,
        ) -> Result<meerkat_core::LlmStreamResult, meerkat_core::AgentError> {
            Err(meerkat_core::AgentError::ConfigError(
                "drain fixture never calls a model".into(),
            ))
        }
        fn provider(&self) -> meerkat_core::Provider {
            self.0.provider()
        }
        fn model(&self) -> &str {
            self.0.model()
        }
    }

    /// The receiving side of the fixtures' host, over a first-writer-wins
    /// custody of originals: the receiving agent (`executor`) serves the
    /// requester under the basis grant it currently answers with.
    struct ReceivingHost {
        selection: meerkat_core::ControllerModelSelection,
        basis: std::sync::Mutex<&'static str>,
        enrolled: std::sync::Mutex<HashMap<String, InputAuthorityAssociation>>,
    }

    impl ReceivingHost {
        fn new(selection: meerkat_core::ControllerModelSelection) -> Arc<Self> {
            Arc::new(Self {
                selection,
                basis: std::sync::Mutex::new("owner-delegation"),
                enrolled: std::sync::Mutex::new(HashMap::new()),
            })
        }

        fn enrolled(&self) -> Vec<InputAuthorityAssociation> {
            self.enrolled
                .lock()
                .expect("enrolled")
                .values()
                .cloned()
                .collect()
        }
    }

    impl PeerServiceBasis for ReceivingHost {
        fn basis_for<'a>(&'a self, request: &'a PeerServiceRequest) -> PeerServiceFuture<'a> {
            let basis = *self.basis.lock().expect("basis");
            Box::pin(async move {
                Ok(PeerServiceGrant::new(
                    principal("executor"),
                    WorkAuthorityBasis::GrantLineage {
                        lineage: vec![lineage(basis)],
                    },
                    NativeWorkTarget {
                        logical_owner: principal("native-owner"),
                        logical_runtime: id(&request.runtime_id.to_string()),
                        context: id("context"),
                        context_generation: 1,
                        audience: AudienceRef::Principal {
                            principal: principal("audience"),
                        },
                    },
                    vec![lineage("controller-leaf")],
                    ExecutionRestrictions::unrestricted(),
                    ExecutionRestrictions::unrestricted(),
                    meerkat_core::ControllerModelClient::new(
                        self.selection.clone(),
                        Arc::new(Controller(self.selection.clone())),
                    ),
                ))
            })
        }

        fn enroll(
            &self,
            request: &PeerServiceRequest,
            association: &InputAuthorityAssociation,
        ) -> Result<
            Option<Box<dyn crate::input_admission_custody::NativeInputAdmissionCustody>>,
            PeerServiceRefusal,
        > {
            let mut enrolled = self.enrolled.lock().expect("enrolled");
            match enrolled.get(request.delivery_work.as_str()) {
                Some(first) if first != association => Err(PeerServiceRefusal::EnrollmentConflict),
                Some(_) => Ok(None),
                None => {
                    enrolled.insert(
                        request.delivery_work.as_str().to_owned(),
                        association.clone(),
                    );
                    Ok(None)
                }
            }
        }
    }

    /// A storeless governed machine with Core's binder over `host`
    /// installed, keeping its records `retention`.
    fn core_bound(retention: Duration) -> (Arc<MeerkatMachine>, Arc<ReceivingHost>) {
        let machine = MeerkatMachine::ephemeral();
        let ingress = Arc::new(TestIngress::isolated(machine.generated_auth_lease_handle()));
        let host = ReceivingHost::new(ingress.selection().clone());
        let machine = machine
            .with_native_work_authorization_host(ingress)
            .expect("governed host");
        machine
            .install_peer_ingress_binder(Arc::new(
                OriginalRequesterPeerBinder::new(Arc::clone(&host) as Arc<dyn PeerServiceBasis>)
                    .with_custody_retention(retention),
            ))
            .expect("binder installs before any session");
        (Arc::new(machine), host)
    }

    async fn governed_session(adapter: &MeerkatMachine) -> SessionId {
        let session_id = SessionId::new();
        adapter
            .register_session(session_id.clone())
            .await
            .expect("register session");
        adapter.support_governed_work_for_test(&session_id).await;
        session_id
    }

    async fn drain(
        adapter: &Arc<MeerkatMachine>,
        session_id: &SessionId,
        runtime: &Arc<OneShotPeerRequestRuntime>,
        authentication: SenderAuthentication,
    ) {
        runtime.queue.authenticate_senders(authentication);
        let drain = spawn_authorized_test_comms_drain(
            adapter.clone(),
            session_id.clone(),
            runtime.clone(),
            Duration::from_millis(10),
        )
        .await;
        tokio::time::timeout(Duration::from_secs(10), drain)
            .await
            .expect("the drain exits")
            .expect("the drain task does not panic");
    }

    /// The association a session admitted input `input_id` under.
    async fn admitted(
        adapter: &MeerkatMachine,
        session_id: &SessionId,
        input_id: &meerkat_core::lifecycle::InputId,
    ) -> InputAuthorityAssociation {
        let stored = crate::service_ext::SessionServiceRuntimeExt::input_state(
            adapter, session_id, input_id,
        )
        .await
        .expect("input read")
        .expect("admitted row");
        stored
            .state
            .authority_contributors
            .iter()
            .find(|own| own.input_id() == input_id)
            .expect("the row's own original")
            .association()
            .clone()
    }

    /// An in-process delivery that governed work sent is offered to the
    /// binder with that work's origin. The fixture's binder binds every
    /// delivery under a requester of its own: Core refuses that binding as
    /// malformed, so nothing is admitted under another requester, and its
    /// custody settles `NotAdmitted`.
    #[tokio::test]
    async fn an_in_process_delivery_offers_the_binder_its_governed_origin() {
        let fixture = Governed::storeless(true);
        let session_id = fixture.session().await;
        let origin = sender_origin(&fixture.binder.selection);
        let runtime = message_runtime(actionable_message_candidate(0));
        runtime
            .queue
            .carry_governed_origin(Some(origin.to_send_origin()));

        fixture
            .drain(&session_id, &runtime, SenderAuthentication::InProcess)
            .await;

        let calls = fixture.binder.calls();
        let [call] = calls.as_slice() else {
            panic!("one offer: {calls:?}");
        };
        let PeerIngressOrigin::Comms(comms) = &call.origin else {
            panic!("a comms origin: {:?}", call.origin);
        };
        assert_eq!(comms.sender_authentication, SenderAuthentication::InProcess);
        assert_eq!(comms.governed_origin.as_ref(), Some(&origin));
        assert_eq!(
            fixture.input_count(&session_id).await,
            0,
            "a binding under another requester than the sending work's is never admitted"
        );
        assert!(
            matches!(
                runtime.queue.committed_outcomes().as_slice(),
                [Some(Terminal::RuntimeRejected { .. })]
            ),
            "{:?}",
            runtime.queue.committed_outcomes()
        );
        assert_eq!(fixture.binder.settlements(), vec![Settlement::NotAdmitted]);
    }

    /// Only an in-process sender carries a governed origin: what a queue
    /// item names for a sender the listener verified is no origin, and its
    /// delivery is bound and admitted as before.
    #[tokio::test]
    async fn a_governed_origin_is_offered_only_for_an_in_process_sender() {
        let fixture = Governed::storeless(true);
        let session_id = fixture.session().await;
        let runtime = message_runtime(actionable_message_candidate(0));
        runtime.queue.carry_governed_origin(Some(
            sender_origin(&fixture.binder.selection).to_send_origin(),
        ));

        fixture
            .drain(
                &session_id,
                &runtime,
                SenderAuthentication::SignatureVerified,
            )
            .await;

        let calls = fixture.binder.calls();
        let [call] = calls.as_slice() else {
            panic!("one offer: {calls:?}");
        };
        let PeerIngressOrigin::Comms(comms) = &call.origin else {
            panic!("a comms origin: {:?}", call.origin);
        };
        assert_eq!(comms.governed_origin, None);
        assert_eq!(fixture.input_count(&session_id).await, 1);
    }

    /// Core's binder admits a governed in-process delivery for the sending
    /// work's requester, with the sending agent as ingress actor and every
    /// work of the sending work as a contributor, and a delivery without an
    /// origin is refused (`origin_unverifiable`), admitting nothing.
    #[tokio::test]
    async fn the_original_requester_binder_admits_a_governed_delivery_for_its_requester() {
        let (adapter, host) = core_bound(crate::input_authority::DEFAULT_PEER_CUSTODY_RETENTION);
        let session_id = governed_session(&adapter).await;
        let origin = sender_origin(&host.selection);
        let runtime = message_runtime(actionable_message_candidate(0));
        runtime
            .queue
            .carry_governed_origin(Some(origin.to_send_origin()));
        drain(
            &adapter,
            &session_id,
            &runtime,
            SenderAuthentication::InProcess,
        )
        .await;
        let outcomes = runtime.queue.committed_outcomes();
        let [Some(Terminal::RuntimeAccepted { input_id })] = outcomes.as_slice() else {
            panic!("admitted: {outcomes:?}");
        };
        let claims = admitted(&adapter, &session_id, input_id)
            .await
            .candidate()
            .clone();
        assert_eq!(claims.requester, principal("caller"));
        assert_eq!(claims.ingress_actor, principal("ingress"));
        assert!(
            claims.contributing_work == vec![work("caller-question"), work("caller-source")],
            "every work of the sending work narrows the receiving work"
        );

        // The same session then gets a delivery over the network: a sender
        // the listener verified, which carries no origin.
        runtime.queue.carry_governed_origin(None);
        runtime.queue.push(actionable_message_candidate(1));
        drain(
            &adapter,
            &session_id,
            &runtime,
            SenderAuthentication::SignatureVerified,
        )
        .await;
        assert!(
            matches!(
                runtime.queue.committed_outcomes().as_slice(),
                [
                    Some(Terminal::RuntimeAccepted { .. }),
                    Some(Terminal::RuntimeRejected { .. })
                ]
            ),
            "a delivery without an origin is refused: {:?}",
            runtime.queue.committed_outcomes()
        );
        assert_eq!(
            adapter
                .meerkat_machine_spine_snapshot(&session_id)
                .await
                .expect("snapshot")
                .ledger
                .input_count,
            1
        );
    }

    /// A redelivery of an admitted delivery within the binder's custody
    /// retention is bound verbatim and deduplicates onto the first admission.
    /// After the record expired, a redelivery minted from changed delegation
    /// differs from the first enrollment: the host's first-writer-wins
    /// custody refuses it (`enrollment_conflict`), the redelivery ends
    /// rejected, and the first admission and its enrollment stand unchanged.
    #[tokio::test]
    async fn rebind_after_custody_eviction_with_changed_delegation_leaves_the_first_admission_and_enrollment_unchanged()
     {
        for retention in [
            crate::input_authority::DEFAULT_PEER_CUSTODY_RETENTION,
            Duration::ZERO,
        ] {
            let (adapter, host) = core_bound(retention);
            let session_id = governed_session(&adapter).await;
            let candidate = actionable_message_candidate(0);
            let runtime = message_runtime(candidate.clone());
            runtime
                .queue
                .carry_governed_origin(Some(sender_origin(&host.selection).to_send_origin()));
            drain(
                &adapter,
                &session_id,
                &runtime,
                SenderAuthentication::InProcess,
            )
            .await;
            let outcomes = runtime.queue.committed_outcomes();
            let [Some(Terminal::RuntimeAccepted { input_id })] = outcomes.as_slice() else {
                panic!("{retention:?}: admitted: {outcomes:?}");
            };
            let input_id = input_id.clone();
            let first = admitted(&adapter, &session_id, &input_id).await;
            assert!(
                host.enrolled() == vec![first.clone()],
                "{retention:?}: the host enrolled exactly the admission"
            );

            // The receiver's delegation is reissued, and the same delivery
            // arrives again.
            *host.basis.lock().expect("basis") = "reissued-owner-delegation";
            runtime.queue.push(candidate.clone());
            drain(
                &adapter,
                &session_id,
                &runtime,
                SenderAuthentication::InProcess,
            )
            .await;
            let outcomes = runtime.queue.committed_outcomes();
            if retention.is_zero() {
                assert!(
                    matches!(
                        outcomes.as_slice(),
                        [
                            Some(Terminal::RuntimeAccepted { .. }),
                            Some(Terminal::RuntimeRejected { .. })
                        ]
                    ),
                    "after eviction the differing re-bind is refused: {outcomes:?}"
                );
            } else {
                assert!(
                    matches!(
                        outcomes.as_slice(),
                        [
                            Some(Terminal::RuntimeAccepted { .. }),
                            Some(Terminal::RuntimeDeduplicated { existing_id, .. })
                        ] if *existing_id == input_id
                    ),
                    "within retention the verbatim re-bind deduplicates: {outcomes:?}"
                );
            }
            assert!(
                admitted(&adapter, &session_id, &input_id).await == first,
                "{retention:?}: the first admission is unchanged"
            );
            assert!(
                host.enrolled() == vec![first.clone()],
                "{retention:?}: the first enrollment is unchanged"
            );
            assert_eq!(
                adapter
                    .meerkat_machine_spine_snapshot(&session_id)
                    .await
                    .expect("snapshot")
                    .ledger
                    .input_count,
                1,
                "{retention:?}: one admission"
            );
        }
    }
}

/// A binder whose decision is not ready for a short while waits it out with
/// the request's waiter inside its one bind call, then decides again: the
/// durable delivery is offered once and admitted once, never released to
/// the FIFO head and offered again.
///
/// RED before the waiter waits: the binder answers `NotReady`, the claim is
/// kept and the next drain offers it again.
#[tokio::test]
async fn a_binder_waiting_out_not_now_inside_its_bind_is_offered_once() {
    let fixture = Governed::storeless(true);
    let session_id = fixture.session().await;
    fixture
        .binder
        .answer(&session_id, [Answer::HeldFor(Duration::from_millis(100))]);
    let runtime = message_runtime(actionable_message_candidate(0));

    for _ in 0..2 {
        fixture
            .drain(
                &session_id,
                &runtime,
                SenderAuthentication::SignatureVerified,
            )
            .await;
    }

    assert_eq!(
        fixture.binder.calls().len(),
        1,
        "the delivery is offered once"
    );
    assert_eq!(fixture.input_count(&session_id).await, 1, "admitted once");
    assert!(
        matches!(
            runtime.queue.committed_outcomes().as_slice(),
            [Some(Terminal::RuntimeAccepted { .. })]
        ),
        "{:?}",
        runtime.queue.committed_outcomes()
    );
    assert_eq!(fixture.binder.settlements(), vec![Settlement::Admitted]);
}

/// A volatile delivery whose binding is pending for a moment (a held turn
/// boundary, a held source) is parked by Core and offered again within its
/// one deadline: it is admitted once, not dropped.
///
/// RED on the base: a volatile delivery keeps nothing to retry, so the
/// pending answer drops it and nothing is admitted.
#[tokio::test]
async fn a_volatile_delivery_meeting_a_brief_not_ready_is_admitted_once() {
    let fixture = Governed::storeless(true);
    let session_id = fixture.session().await;
    fixture.binder.answer(&session_id, [Answer::NotReady]);
    let runtime = message_runtime(terminal_response());

    fixture
        .drain(
            &session_id,
            &runtime,
            SenderAuthentication::SignatureVerified,
        )
        .await;

    assert_eq!(
        fixture.input_count(&session_id).await,
        1,
        "the parked volatile delivery is admitted once"
    );
    assert_eq!(
        fixture.binder.calls().len(),
        2,
        "offered again after the pending answer"
    );
    assert_eq!(fixture.binder.settlements(), vec![Settlement::Admitted]);
}

/// The input a governed submission made under `raw_key` and `association`,
/// read by the key, and whether a read by `other`'s id finds anything.
async fn by_key_and_by_id(
    machine: &MeerkatMachine,
    session_id: &SessionId,
    raw_key: &str,
    association: &meerkat_authorization_contracts::work_association::InputAuthorityAssociation,
    other: &meerkat_core::lifecycle::InputId,
) -> (Option<meerkat_core::lifecycle::InputId>, bool) {
    let by_key = machine
        .governed_input_by_key(session_id, raw_key, association)
        .await
        .expect("the read by key")
        .map(|read| read.report.input_id().clone());
    let by_id = machine
        .input_terminal_receipt_observation(
            session_id,
            crate::terminal_status::InteractionSelector::InputId(other.clone()),
        )
        .await
        .expect("the read by id")
        .is_some();
    (by_key, by_id)
}

/// A governed submission is read by its key. B (the same raw key and
/// association as A, another input id) deduplicates onto A before any row of
/// its own is written, so a read by B's id misses, while the read by key
/// observes A: live, and from the store after a restart.
///
/// RED before the read by key exists: it answers `Ok(None)`.
#[tokio::test]
async fn a_governed_submission_is_read_by_its_key_live_and_after_a_restart() {
    let store = Arc::new(crate::store::InMemoryRuntimeStore::new());
    let custody = Arc::<Custody>::default();
    let session_id = SessionId::new();
    let supervisor = PeerId::parse(PEER_ID_SUPERVISOR).expect("supervisor peer id");
    let interaction = InteractionId(Uuid::new_v4());
    let a = supervisor_delivery_input(&session_id);
    let a_id = a.id().clone();
    let raw_key = a
        .header()
        .idempotency_key
        .clone()
        .expect("the delivery's raw key")
        .0;
    let mut b = a.clone();
    b.header_mut().id = meerkat_core::lifecycle::InputId::new();
    let b_id = b.id().clone();

    let first = Governed::persistent(Arc::clone(&store), None, Arc::clone(&custody));
    first.register(&session_id).await;
    let mut association = None;
    for (input, deduplicated) in [(a, false), (b, true)] {
        let GovernedPeerBind::Bound { input, custody } = bind_supervisor_member_delivery(
            &first.adapter,
            &session_id,
            SenderAuthentication::SignatureVerified,
            supervisor,
            interaction,
            true,
            input,
            None,
        )
        .await
        else {
            panic!("an established supervisor's delivery is bound");
        };
        let bound = input
            .header()
            .authority_association
            .clone()
            .expect("a bound association");
        if let Some(first) = &association {
            assert_eq!(first, &bound, "both are bound under one association");
        } else {
            association = Some(bound);
        }
        let (outcome, _) = first
            .adapter
            .accept_governed_peer_input(
                &session_id,
                input,
                crate::meerkat_machine_types::MemberResidencyExpectation::PeerOnly,
                Some(custody),
            )
            .await
            .expect("admission answers");
        if deduplicated {
            assert!(
                matches!(
                    &outcome,
                    crate::accept::AcceptOutcome::Deduplicated { existing_id, .. }
                        if *existing_id == a_id
                ),
                "B deduplicates onto A: {outcome:?}"
            );
        } else {
            assert!(
                matches!(&outcome, crate::accept::AcceptOutcome::Accepted { input_id, .. } if *input_id == a_id),
                "A is admitted: {outcome:?}"
            );
        }
    }
    let association = association.expect("the association");
    let selection = first.binder.selection.clone();

    assert_eq!(
        by_key_and_by_id(&first.adapter, &session_id, &raw_key, &association, &b_id).await,
        (Some(a_id.clone()), false),
        "live: the key observes A; B's id names nothing"
    );

    drop(first);
    let restarted = Governed::restarted(Arc::clone(&store), selection, custody).await;
    assert_eq!(
        by_key_and_by_id(
            &restarted.adapter,
            &session_id,
            &raw_key,
            &association,
            &b_id
        )
        .await,
        (Some(a_id), false),
        "after a restart over the same store: the key still observes A; B's id still names nothing"
    );
}

/// A plain message that is not admitted keeps no sender record and is owed
/// no answer. The drain records a message's verified sender with the machine
/// before it hands the message to the runtime; a binding refused for good
/// ends the delivery by the released refusal and the record ends with it,
/// and a binding that cannot be answered now keeps the delivery for a later
/// attempt, which records the sender again when it admits the message.
#[tokio::test]
async fn a_message_not_admitted_keeps_no_sender_record_and_is_owed_no_answer() {
    for answer in [Answer::Deny, Answer::NotReady] {
        let fixture = Governed::storeless(true);
        let session_id = fixture.session().await;
        let handle = Arc::clone(
            fixture
                .adapter
                .prepare_bindings(session_id.clone())
                .await
                .expect("the session's bindings")
                .peer_interaction(),
        );
        fixture.binder.answer(&session_id, [answer]);
        let candidate = actionable_message_candidate(0);
        let corr_id = meerkat_core::PeerCorrelationId::from_uuid(candidate.interaction.id.0);
        let sender = candidate.from_peer_id().expect("the message's sender");
        let runtime = Arc::new(OneShotPeerRequestRuntime::with_complete_authority(
            candidate,
            handle.clone(),
        ));

        fixture
            .drain(
                &session_id,
                &runtime,
                SenderAuthentication::SignatureVerified,
            )
            .await;
        assert_eq!(
            (
                fixture.input_count(&session_id).await,
                handle.inbound_message_sender(corr_id),
                handle.unrun_answer_owed(corr_id),
            ),
            (0, None, None),
            "{answer:?}: (inputs admitted, the sender on record, an answer owed)"
        );
        if matches!(answer, Answer::Deny) {
            assert!(
                matches!(
                    runtime.queue.committed_outcomes().as_slice(),
                    [Some(Terminal::RuntimeRejected { .. })]
                ),
                "the refusal before admission is the released one: {:?}",
                runtime.queue.committed_outcomes()
            );
            continue;
        }
        assert_eq!(
            runtime.queue.remaining(),
            1,
            "the delivery is kept for a later attempt"
        );
        fixture
            .drain(
                &session_id,
                &runtime,
                SenderAuthentication::SignatureVerified,
            )
            .await;
        assert_eq!(
            (
                fixture.input_count(&session_id).await,
                handle.inbound_message_sender(corr_id),
            ),
            (1, Some(sender)),
            "the later attempt admits the message and records its sender"
        );
    }
}
