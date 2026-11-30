//! The failing paths of a stop, an unregister and the sweep of a retired
//! runtime, on a session that commits to a store.
//!
//! Each of these ends sweeps the runtime's inputs and commits that sweep.
//! Two failures are told apart by where they fall:
//!
//! - the commit does not land: the store holds the inputs as they were, a
//!   registration loaded from it may still run them, and nothing is sent
//!   for them;
//! - the commit lands and the archival of the ended inputs then fails: the
//!   end is in the store and it has failed all the same.
//!
//! Either failure marks a registration that tracks its durability as
//! needing a durability reload. The rows state, for each end and each
//! failure, what the end answered, what was sent, what the store holds for
//! the input and whether an answer is still owed in memory
//! ([`a_stop_or_an_unregister_that_fails_on_a_store_backed_session`],
//! [`a_retired_sweep_that_fails_on_a_store_backed_session`]). The same two
//! failures of a destroy are in `pass_owned_by_the_end`.

use super::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Failure {
    /// The store refuses the end's commit.
    CommitDoesNotLand,
    /// The commit lands; the archival of the ended inputs fails.
    ArchivalAfterTheCommit,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FailingEnd {
    Stop,
    Unregister,
}

struct StoreBacked {
    store: Arc<crate::store::InMemoryRuntimeStore>,
    machine: Arc<MeerkatMachine>,
    session_id: SessionId,
    handle: Arc<dyn PeerInteractionHandle>,
    runtime: Arc<RecordingAnswers>,
}

impl StoreBacked {
    fn machine() -> (Arc<crate::store::InMemoryRuntimeStore>, Arc<MeerkatMachine>) {
        let store = Arc::new(crate::store::InMemoryRuntimeStore::new());
        let machine = Arc::new(
            MeerkatMachine::persistent_without_blobs(
                Arc::clone(&store) as Arc<dyn crate::store::RuntimeStore>
            )
            .expect("a store-backed machine"),
        );
        (store, machine)
    }

    /// The session `session_id`, registered on `machine`, with a recording
    /// runtime installed as the runtime its drain serves.
    async fn over(
        store: Arc<crate::store::InMemoryRuntimeStore>,
        machine: Arc<MeerkatMachine>,
        session_id: SessionId,
    ) -> Self {
        let handle = peer_handle(&machine, &session_id).await;
        let runtime = RecordingAnswers::installed(&machine, &session_id, &handle).await;
        Self {
            store,
            machine,
            session_id,
            handle,
            runtime,
        }
    }

    async fn idle() -> Self {
        let (store, machine) = Self::machine();
        let session_id = SessionId::new();
        machine
            .register_session(session_id.clone())
            .await
            .expect("register the session");
        Self::over(store, machine, session_id).await
    }

    /// Make the session's next end fail as `failure` names.
    async fn arm(&self, failure: Failure) {
        match failure {
            Failure::CommitDoesNotLand => self.store.fail_next_machine_lifecycle_commit(),
            Failure::ArchivalAfterTheCommit => {
                let driver = driver_of(&self.machine, &self.session_id).await;
                let mut guard = driver.lock().await;
                let crate::meerkat_machine::DriverEntry::Persistent(persistent) = &mut *guard
                else {
                    panic!("a store-backed machine drives its sessions persistently");
                };
                persistent.force_lifecycle_archive_failure_for_test = true;
            }
        }
    }

    /// The phase the store's own row of `input_id` holds.
    async fn store_row(&self, input_id: &InputId) -> Option<String> {
        crate::store::RuntimeStore::load_input_state(
            self.store.as_ref(),
            &MeerkatMachine::logical_runtime_id(&self.session_id),
            input_id,
        )
        .await
        .expect("read the input's row in the store")
        .map(|row| format!("{:?}", row.seed.phase))
    }
}

/// What a failed end left: (the end failed, answers sent, the phase in the
/// store's row, an answer still owed in memory).
type Left = (
    bool,
    Vec<(PeerCorrelationId, PeerId, PeerInputEndOutcome)>,
    Option<String>,
    bool,
);

/// A STOP OR AN UNREGISTER THAT FAILS. A store-backed session holds a
/// queued plain peer message; the runtime is stopped, or the session is
/// unregistered, and the sweep's commit does not land, or lands with its
/// archival failing after it.
///
/// - The commit does not land: nothing is sent, and the store holds the
///   message queued, as it was.
/// - The archival fails after the commit: the store holds the message
///   ended. The end failed before its pass, so nothing is sent, and the
///   answer the sweep made owed stays owed in memory, in a registration
///   that needs a durability reload.
#[tokio::test]
async fn a_stop_or_an_unregister_that_fails_on_a_store_backed_session() {
    let mut left: Vec<(FailingEnd, Failure, Left)> = Vec::new();
    for end in [FailingEnd::Stop, FailingEnd::Unregister] {
        for failure in [Failure::CommitDoesNotLand, Failure::ArchivalAfterTheCommit] {
            let session = StoreBacked::idle().await;
            let sender = PeerId::new();
            let message = PeerCorrelationId::new();
            let (input_id, _waiter) = admit(
                &session.machine,
                &session.session_id,
                &session.handle,
                Kind::Message,
                message,
                sender,
            )
            .await;
            let registration = session
                .machine
                .current_session_registration_witness(&session.session_id)
                .await
                .expect("the session is registered");
            session.arm(failure).await;
            let failed = match end {
                FailingEnd::Stop => tokio::time::timeout(
                    BOUND,
                    session
                        .machine
                        .stop_runtime_executor_until_terminal_if_current(
                            &registration,
                            "operator stop",
                        ),
                )
                .await
                .expect("the stop returns")
                .is_err(),
                FailingEnd::Unregister => tokio::time::timeout(
                    BOUND,
                    session
                        .machine
                        .unregister_session_registration_until_terminal_if_current(&registration),
                )
                .await
                .expect("the unregister returns")
                .is_err(),
            };
            left.push((
                end,
                failure,
                (
                    failed,
                    session.runtime.sent(),
                    session.store_row(&input_id).await,
                    session.handle.end_answer_owed(message).is_some(),
                ),
            ));
        }
    }
    let queued = Some("Queued".to_string());
    let abandoned = Some("Abandoned".to_string());
    assert_eq!(
        left,
        vec![
            (
                FailingEnd::Stop,
                Failure::CommitDoesNotLand,
                (true, Vec::new(), queued.clone(), true),
            ),
            (
                FailingEnd::Stop,
                Failure::ArchivalAfterTheCommit,
                (true, Vec::new(), abandoned.clone(), true),
            ),
            (
                FailingEnd::Unregister,
                Failure::CommitDoesNotLand,
                (true, Vec::new(), queued, false),
            ),
            (
                FailingEnd::Unregister,
                Failure::ArchivalAfterTheCommit,
                (true, Vec::new(), abandoned, true),
            ),
        ],
        "for each end and failure: (the end failed, answers sent, the phase in the store's row, \
         an answer still owed in memory)"
    );
}

/// THE SWEEP OF A RETIRED RUNTIME THAT FAILS. A committed round of a run
/// applied a plain peer message; the runtime is retired and the run is then
/// cancelled, so the record stands marked. The retired sweep ends the
/// session for the mark, and its commit does not land, or lands with its
/// archival failing after it.
///
/// - The commit does not land: nothing is sent. What the sweep made of the
///   mark stays in the memory of a registration that needs a durability
///   reload and applies no claim.
/// - The archival fails after the commit: the sweep failed, and its pass,
///   owed at the commit, sent the unfinished answer, once. The registration
///   needs a durability reload, and one that degraded only after a
///   committed end still applies the claim.
#[tokio::test]
async fn a_retired_sweep_that_fails_on_a_store_backed_session() {
    let mut left = Vec::new();
    for failure in [Failure::CommitDoesNotLand, Failure::ArchivalAfterTheCommit] {
        let (store, machine) = StoreBacked::machine();
        let session_id = SessionId::new();
        let (started, mut starts) = crate::tokio::sync::mpsc::unbounded_channel();
        let release = Arc::new(crate::tokio::sync::Semaphore::new(0));
        machine
            .register_session_with_executor(
                session_id.clone(),
                Box::new(super::retired_sweep_end::CancelledWhenReleased {
                    started,
                    release: Arc::clone(&release),
                }),
            )
            .await
            .expect("register the session with its executor");
        let session = StoreBacked::over(store, machine, session_id).await;
        let authority = authority_of(&session.machine, &session.session_id).await;
        let sender = PeerId::new();
        let message = PeerCorrelationId::new();
        let (input_id, _waiter) = admit(
            &session.machine,
            &session.session_id,
            &session.handle,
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
            let driver = driver_of(&session.machine, &session.session_id).await;
            let mut guard = tokio::time::timeout(BOUND, driver.lock())
                .await
                .expect("the driver is free while the run is in flight");
            let crate::meerkat_machine::DriverEntry::Persistent(persistent) = &mut *guard else {
                panic!("a store-backed machine drives its sessions persistently");
            };
            persistent
                .apply_input(&input_id, &run_id)
                .expect("a committed round applies the input");
        }
        let runtime_id = MeerkatMachine::logical_runtime_id(&session.session_id);
        crate::traits::RuntimeControlPlane::retire(session.machine.as_ref(), &runtime_id)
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
            (
                session.handle.end_answer_owed(message),
                session.runtime.sent(),
            ),
            (None, Vec::new()),
            "{failure:?} before the sweep: (an answer owed, answers sent)"
        );

        session.arm(failure).await;
        let failed = session
            .machine
            .abandon_retired_pending_inputs(&session.session_id, "retired cleanup")
            .await
            .is_err();
        let sent = session.runtime.sent();
        assert!(
            sent.iter()
                .all(|(interaction, peer, _)| (*interaction, *peer) == (message, sender)),
            "{failure:?}: every answer sent is the message's, to its sender: {sent:?}"
        );
        left.push((
            failure,
            failed,
            sent.into_iter()
                .map(|(_, _, outcome)| outcome)
                .collect::<Vec<_>>(),
            session.handle.end_answer_owed(message).is_some(),
        ));
    }
    assert_eq!(
        left,
        vec![
            (Failure::CommitDoesNotLand, true, Vec::new(), true),
            (
                Failure::ArchivalAfterTheCommit,
                true,
                vec![PeerInputEndOutcome::EndedUnfinished],
                false,
            ),
        ],
        "for each failure: (the sweep failed, the outcomes of the answers sent, an answer still \
         owed in memory)"
    );
}
