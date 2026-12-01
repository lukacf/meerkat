//! The failing paths of a stop, an unregister, a retire of a runtime with no
//! loop attached and the sweep of a retired runtime, on a session that
//! commits to a store.
//!
//! Each of these ends sweeps the runtime's inputs and commits that sweep,
//! and each still runs its pass when it fails. The failures are told apart
//! by where they fall:
//!
//! - the sweep's commit does not land: the store holds the inputs as they
//!   were, a registration loaded from it may still run them, and nothing is
//!   sent for them. The registration needs a durability reload and refuses
//!   the claim of an answer its sweep left in memory;
//! - the commit lands and the archival of the ended inputs then fails: the
//!   end is in the store and it has failed all the same. The registration
//!   needs a durability reload too, but having degraded only after a
//!   committed end it still applies the claim, so the answer is sent, once;
//! - a commit of the end before its sweep does not land (an unregister and
//!   a retire commit before they sweep): nothing was swept and nothing is
//!   owed;
//! - a commit of an unregister after its sweep's does not land: the end is
//!   in the store, the registration needs an ordinary durability reload and
//!   refuses the claim, and nothing is sent.
//!
//! The rows state, for each end and each failure, the step the end's error
//! names, what was sent, what the store holds for the input, whether an
//! answer is still owed in memory, and that a claim tried afterwards is
//! refused
//! ([`a_stop_an_unregister_or_a_retire_that_fails_on_a_store_backed_session`],
//! [`a_retired_sweep_that_fails_on_a_store_backed_session`]). The same two
//! failures of a destroy are in `pass_owned_by_the_end`.
//!
//! A sweep of a retired runtime is refused before it starts while the
//! runtime does not read as retired yet, which on a store-backed session
//! lasts from a cancelled run's mark until that run's terminal commit is
//! published: it ends nothing and sends nothing
//! ([`a_retired_sweep_before_the_cancelled_runs_commit_is_refused_and_ends_nothing`]).
//! The sweep rows' setup waits for that commit
//! ([`the_retired_sweep_rows_setup_waits_for_the_cancelled_runs_commit`]).

use super::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Failure {
    /// The store refuses the first commit the end makes.
    CommitDoesNotLand,
    /// The store lets that many commits of the end land and refuses the
    /// next. An unregister and a retire of a runtime with no loop attached
    /// commit before their sweep; the row's cases name the count after
    /// which the refused commit is the sweep's own.
    CommitDoesNotLandAfter(usize),
    /// The commit lands; the archival of the ended inputs fails.
    ArchivalAfterTheCommit,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FailingEnd {
    Stop,
    Unregister,
    /// A retire of a runtime with no loop attached, which sweeps its
    /// pending inputs itself.
    Retire,
}

pub(super) struct StoreBacked {
    pub(super) store: Arc<crate::store::InMemoryRuntimeStore>,
    pub(super) machine: Arc<MeerkatMachine>,
    pub(super) session_id: SessionId,
    pub(super) handle: Arc<dyn PeerInteractionHandle>,
    pub(super) runtime: Arc<RecordingAnswers>,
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
            Failure::CommitDoesNotLandAfter(landing) => {
                self.store.fail_machine_lifecycle_commit_after(landing);
            }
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

/// What a failed end left: (the step the end's error names, the outcomes of
/// the answers sent, the phase in the store's row, an answer still owed in
/// memory, a claim of the message's answer tried by the row afterwards is
/// refused).
type Left = (
    Option<String>,
    Vec<PeerInputEndOutcome>,
    Option<String>,
    bool,
    bool,
);

/// The step a failed end's error names: the operation after which the
/// registration needs its reload, or the whole text where it names none.
fn failed_step(error: &str) -> String {
    error
        .split_once("after `")
        .and_then(|(_, rest)| rest.split_once('`'))
        .map_or_else(|| error.to_string(), |(step, _)| step.to_string())
}

/// How long a row waits for an answer a detached pass sends, and gives one
/// to run before it reads that none did.
const PASS_WAIT: Duration = Duration::from_secs(5);
const PASS_SETTLE: Duration = Duration::from_millis(300);

/// A STOP, AN UNREGISTER OR A RETIRE THAT FAILS. A store-backed session
/// holds a queued plain peer message; the runtime is stopped, the session is
/// unregistered, or the runtime, which has no loop attached, is retired and
/// sweeps its pending inputs itself. The sweep's commit does not land, or
/// lands with its archival failing after it. Either way the end has failed
/// and its pass still runs: the stop's cleanup runs it whatever the cleanup
/// answered, the unregister's is the teardown's own and starts as the failed
/// teardown lets go of it, and the retire runs its own.
///
/// - A commit does not land. For the stop the first commit is the sweep's;
///   an unregister and a retire commit before their sweep, so the row fails
///   the first commit of each and then the sweep's own. Where a commit
///   before the sweep fails, nothing was swept: the store holds the message
///   queued and nothing is owed. Where the sweep's own commit fails, the
///   store holds the message queued as it was, and the answer the sweep
///   made owed stays in the memory of a registration that needs a
///   durability reload and refuses the claim. Nothing is sent in either.
/// - The archival fails after the commit: the store holds the message
///   ended. The registration degraded only after a committed end, so the
///   claim is applied and the answer is sent, once. The retire reaches that
///   state through the driver's committing abandonment, which every caller
///   of it shares: before that state existed such a retire left the
///   registration refusing the claim, and nothing was sent.
/// - A commit of the unregister after its sweep's does not land: the store
///   holds the message ended, and the registration needs an ordinary
///   durability reload, since a commit of its own is missing. It refuses the
///   claim, so nothing is sent though the end is in the store, and the
///   answer is discarded with the registration at the reload.
#[tokio::test]
async fn a_stop_an_unregister_or_a_retire_that_fails_on_a_store_backed_session() {
    let mut left: Vec<(FailingEnd, Failure, Left)> = Vec::new();
    for end in [FailingEnd::Stop, FailingEnd::Unregister, FailingEnd::Retire] {
        let failures: &[Failure] = match end {
            // A stop's first commit is its sweep's.
            FailingEnd::Stop => &[Failure::CommitDoesNotLand, Failure::ArchivalAfterTheCommit],
            // An unregister commits four times before its drain's sweep
            // does: the fifth commit is the sweep's own, the sixth follows
            // it.
            FailingEnd::Unregister => &[
                Failure::CommitDoesNotLand,
                Failure::CommitDoesNotLandAfter(4),
                Failure::CommitDoesNotLandAfter(5),
                Failure::ArchivalAfterTheCommit,
            ],
            // A retire commits once before its sweep does.
            FailingEnd::Retire => &[
                Failure::CommitDoesNotLand,
                Failure::CommitDoesNotLandAfter(1),
                Failure::ArchivalAfterTheCommit,
            ],
        };
        for &failure in failures {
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
                .err()
                .map(|error| failed_step(&error.to_string())),
                FailingEnd::Unregister => tokio::time::timeout(
                    BOUND,
                    session
                        .machine
                        .unregister_session_registration_until_terminal_if_current(&registration),
                )
                .await
                .expect("the unregister returns")
                .err()
                .map(|error| failed_step(&error.to_string())),
                FailingEnd::Retire => crate::traits::RuntimeControlPlane::retire(
                    session.machine.as_ref(),
                    &MeerkatMachine::logical_runtime_id(&session.session_id),
                )
                .await
                .err()
                .map(|error| failed_step(&error.to_string())),
            };
            // An unregister's pass is detached where the teardown failed:
            // wait for an answer where one is to come, and give a pass time
            // to run where none is.
            match failure {
                Failure::ArchivalAfterTheCommit => {
                    let _ = tokio::time::timeout(PASS_WAIT, async {
                        while session.runtime.sent().is_empty() {
                            tokio::time::sleep(Duration::from_millis(5)).await;
                        }
                    })
                    .await;
                }
                Failure::CommitDoesNotLand | Failure::CommitDoesNotLandAfter(_) => {}
            }
            tokio::time::sleep(PASS_SETTLE).await;
            let sent = session.runtime.sent();
            assert!(
                sent.iter()
                    .all(|(interaction, peer, _)| (*interaction, *peer) == (message, sender)),
                "{end:?}/{failure:?}: every answer sent is the message's, to its sender: {sent:?}"
            );
            let owed = session.handle.end_answer_owed(message).is_some();
            left.push((
                end,
                failure,
                (
                    failed,
                    sent.into_iter().map(|(_, _, outcome)| outcome).collect(),
                    session.store_row(&input_id).await,
                    owed,
                    session.handle.end_answer_claimed(message, sender).is_err(),
                ),
            ));
        }
    }
    let queued = Some("Queued".to_string());
    let abandoned = Some("Abandoned".to_string());
    let unrun = vec![PeerInputEndOutcome::EndedWithoutRun];
    let step = |name: &str| Some(name.to_string());
    assert_eq!(
        left,
        vec![
            (
                FailingEnd::Stop,
                Failure::CommitDoesNotLand,
                (
                    step("lifecycle_commit"),
                    Vec::new(),
                    queued.clone(),
                    true,
                    true,
                ),
            ),
            (
                FailingEnd::Stop,
                Failure::ArchivalAfterTheCommit,
                (
                    step("stop_terminal_archive"),
                    unrun.clone(),
                    abandoned.clone(),
                    false,
                    true,
                ),
            ),
            (
                FailingEnd::Unregister,
                Failure::CommitDoesNotLand,
                (
                    step("ordinary_lifecycle_commit"),
                    Vec::new(),
                    queued.clone(),
                    false,
                    true,
                ),
            ),
            (
                FailingEnd::Unregister,
                Failure::CommitDoesNotLandAfter(4),
                (
                    step("lifecycle_commit"),
                    Vec::new(),
                    queued.clone(),
                    true,
                    true,
                ),
            ),
            (
                FailingEnd::Unregister,
                Failure::CommitDoesNotLandAfter(5),
                (
                    step("ordinary_lifecycle_commit"),
                    Vec::new(),
                    abandoned.clone(),
                    true,
                    true,
                ),
            ),
            (
                FailingEnd::Unregister,
                Failure::ArchivalAfterTheCommit,
                (
                    step("stop_terminal_archive"),
                    unrun.clone(),
                    abandoned.clone(),
                    false,
                    true,
                ),
            ),
            (
                FailingEnd::Retire,
                Failure::CommitDoesNotLand,
                (
                    step("lifecycle_commit"),
                    Vec::new(),
                    queued.clone(),
                    false,
                    true,
                ),
            ),
            (
                FailingEnd::Retire,
                Failure::CommitDoesNotLandAfter(1),
                (
                    step("abandon_pending_inputs_commit"),
                    Vec::new(),
                    queued,
                    true,
                    true,
                ),
            ),
            (
                FailingEnd::Retire,
                Failure::ArchivalAfterTheCommit,
                (
                    step("abandon_pending_inputs_archive"),
                    unrun,
                    abandoned,
                    false,
                    true,
                ),
            ),
        ],
        "for each end and failure: (the step the end's error names, the outcomes of the answers \
         sent, the phase in the store's row, an answer still owed in memory, a claim tried \
         afterwards is refused)"
    );
}

/// A store-backed session whose runtime is retired and whose machine holds a
/// plain peer message's record marked: a committed round of a run applied
/// the message, the runtime was retired and the run was then cancelled.
/// Nothing is owed or sent for the message yet; the sweep of the retired
/// runtime ends the session for the mark.
pub(super) struct RetiredWithAMarkedRecord {
    pub(super) session: StoreBacked,
    pub(super) sender: PeerId,
    pub(super) message: PeerCorrelationId,
}

impl RetiredWithAMarkedRecord {
    /// The setup the rows use: the record is marked and the cancelled run
    /// has settled ([`Self::settled`]), so the next commit the store sees is
    /// the row's own.
    pub(super) async fn new() -> Self {
        let (retired, _held) = Self::marked(false).await;
        retired.settled().await;
        retired
    }

    /// The setup up to the mark. A store-backed runtime reads as running
    /// from the cancelled run's mark until that run's terminal commit is
    /// published, and a sweep is refused before it starts until then. With
    /// `hold_the_runs_commit` that commit is held where it starts and the
    /// hold is returned: the record stands marked and the runtime still
    /// reads as running until the hold is released.
    async fn marked(
        hold_the_runs_commit: bool,
    ) -> (
        Self,
        Option<crate::store::memory::HeldMachineLifecycleCommit>,
    ) {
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
        // The retire has committed; the next lifecycle commit is the
        // cancelled run's terminal commit.
        let held = hold_the_runs_commit.then(|| session.store.hold_next_machine_lifecycle_commit());
        release.add_permits(1);
        tokio::time::timeout(BOUND, async {
            while !is_marked(&authority, message) {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .expect("the cancelled run marks the record");
        if let Some(held) = &held {
            tokio::time::timeout(BOUND, held.reached())
                .await
                .expect("the cancelled run reaches its terminal commit");
        }
        assert_eq!(
            (
                session.handle.end_answer_owed(message),
                session.runtime.sent(),
            ),
            (None, Vec::new()),
            "before the sweep: (an answer owed, answers sent)"
        );
        (
            Self {
                session,
                sender,
                message,
            },
            held,
        )
    }

    /// Wait until the cancelled run's terminal commit is published: the
    /// runtime then reads as retired and a sweep is no longer refused
    /// before it starts.
    async fn settled(&self) {
        tokio::time::timeout(BOUND, async {
            while self
                .session
                .machine
                .existing_session_runtime_state(&self.session.session_id)
                .await
                != Some(crate::RuntimeState::Retired)
            {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .expect("the cancelled run settles and the runtime reads as retired");
    }

    /// Sweep the retired runtime; the error's text where it fails.
    async fn sweep(&self) -> Option<String> {
        self.session
            .machine
            .abandon_retired_pending_inputs(&self.session.session_id, "retired cleanup")
            .await
            .err()
            .map(|error| error.to_string())
    }
}

/// THE SETUP WAITS FOR THE CANCELLED RUN'S COMMIT. The cancelled run has
/// marked the record and its terminal commit is held, to be released a
/// moment later: the runtime still reads as running, and a sweep started
/// now is refused before it starts ("Runtime not ready: running"), ending
/// nothing. The rows' setup therefore waits until the runtime reads as
/// retired ([`RetiredWithAMarkedRecord::settled`]). With that wait the
/// sweep that follows is the retired runtime's: it ends the session for the
/// mark and sends the unfinished answer, once.
#[tokio::test]
async fn the_retired_sweep_rows_setup_waits_for_the_cancelled_runs_commit() {
    let (retired, held) = RetiredWithAMarkedRecord::marked(true).await;
    let held = held.expect("the cancelled run's terminal commit is held");
    let releasing = tokio::spawn(async move {
        tokio::time::sleep(PASS_SETTLE).await;
        held.release();
    });
    retired.settled().await;
    let swept = retired.sweep().await;
    tokio::time::timeout(BOUND, releasing)
        .await
        .expect("the held commit is released")
        .expect("the releasing task is not dropped");
    assert_eq!(
        (swept, retired.session.runtime.sent()),
        (
            None,
            vec![(
                retired.message,
                retired.sender,
                PeerInputEndOutcome::EndedUnfinished
            )],
        ),
        "(the sweep's error, answers sent)"
    );
}

/// A SWEEP BEFORE THE CANCELLED RUN'S COMMIT IS REFUSED. The cancelled run
/// has marked the record and its terminal commit is held: the runtime still
/// reads as running. A sweep of the retired runtime started now is refused
/// before it starts: it ends no input, makes nothing owed and sends nothing.
/// Once the commit is published the runtime reads as retired, and the sweep
/// ends the session for the mark and sends the unfinished answer, once.
#[tokio::test]
async fn a_retired_sweep_before_the_cancelled_runs_commit_is_refused_and_ends_nothing() {
    let (retired, held) = RetiredWithAMarkedRecord::marked(true).await;
    let held = held.expect("the cancelled run's terminal commit is held");
    let refused = retired.sweep().await;
    let after_the_refusal = (
        retired
            .session
            .handle
            .end_answer_owed(retired.message)
            .is_some(),
        retired.session.runtime.sent(),
    );

    held.release();
    retired.settled().await;
    let swept = retired.sweep().await;
    assert_eq!(
        (
            refused,
            after_the_refusal,
            swept,
            retired.session.runtime.sent(),
        ),
        (
            Some("Runtime not ready: running".to_string()),
            (false, Vec::new()),
            None,
            vec![(
                retired.message,
                retired.sender,
                PeerInputEndOutcome::EndedUnfinished
            )],
        ),
        "(the sweep's error while the run's commit is held, (an answer owed, answers sent) after \
         it, the sweep's error once the commit is published, answers sent)"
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
        let RetiredWithAMarkedRecord {
            session,
            sender,
            message,
        } = RetiredWithAMarkedRecord::new().await;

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
