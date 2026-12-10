//! A recycle asked for while a run is marked resumable.
//!
//! A durable session that is loaded again from its store marks the run its
//! last round commit left open as resumable; the run begins again once an
//! executor serves the session. A recycle rebuilds the driver from its ledger
//! and names no resumable run, so a recycle taken in between returns the
//! run's bound inputs to the queue while the mark still stands: the marked
//! run can no longer begin and no other run may start beside it.
//!
//! The machine therefore refuses a recycle while a run is marked resumable,
//! with no executor (phase Idle) and with one attached (phase Attached).
//! Every row here loads a session from a store in one test process, so the
//! restart it stands on is reconstructed.

use super::*;
use crate::SessionServiceRuntimeExt as _;
use meerkat_core::lifecycle::RuntimeExecutionKind;

/// What a durable run's round commit leaves in the store: a committed base
/// and the run's provisional tail, whose cursor binds `bound`.
async fn stand_resumable_run_tail(
    store: &Arc<dyn crate::store::RuntimeStore>,
    session_id: &SessionId,
    run_id: &RunId,
    bound: &[InputId],
) {
    let runtime_id = MeerkatMachine::logical_runtime_id(session_id);
    let mut session = meerkat_core::Session::with_id(session_id.clone());
    session.push(meerkat_core::types::Message::User(
        meerkat_core::types::UserMessage::text("batch prompt keeps the runtime busy".to_string()),
    ));
    store
        .commit_session_snapshot(
            &runtime_id,
            crate::store::SerializedSessionSnapshot {
                session_snapshot: serde_json::to_vec(&session).unwrap().into(),
            },
        )
        .await
        .expect("the session's committed base");
    let base = store
        .load_whole_blob_store_authority(&runtime_id)
        .await
        .expect("read the committed base")
        .expect("a committed base");
    session
        .set_run_cursor(&meerkat_core::SessionRunCursor::new(
            run_id.clone(),
            bound.to_vec(),
            0,
            meerkat_core::RunResumePoint::AwaitingModel,
        ))
        .expect("the run cursor is recorded");
    let candidate = crate::store::PreparedWholeBlobProvisionalTail::prepare_from_session(
        base,
        run_id.clone(),
        1,
        &session,
    )
    .expect("the round's candidate");
    store
        .write_prepared_whole_blob_provisional_tail(&runtime_id, candidate)
        .await
        .expect("the round commit's tail");
}

/// How often the runtime delivered `input_id`: turn starts plus boundary
/// applies.
fn deliveries(rig: &DurableSteerRig, input_id: &InputId) -> usize {
    contributions(&rig.script.primitives(), input_id)
        + rig
            .script
            .applied_durable()
            .iter()
            .filter(|applied| *applied == input_id)
            .count()
}

/// A session whose machine marks a run resumable, loaded with no executor.
struct Marked {
    store: Arc<dyn crate::store::RuntimeStore>,
    adapter: Arc<MeerkatMachine>,
    session_id: SessionId,
    /// The run the first runtime left open; the fresh one marks it resumable.
    marked_run: RunId,
    /// The marked run's own bound input.
    batch: InputId,
    /// A steer that waited beside the run.
    steer_id: InputId,
}

/// A persistent run is busy with its batch input and a steer waits beside
/// it; the store holds what the run's round commit leaves, so the run is
/// resumable. The first runtime is abandoned, as when its process dies, and
/// a fresh one loads the session with NO executor: the run is marked
/// resumable.
async fn load_a_session_with_a_marked_run() -> Marked {
    let store: Arc<dyn crate::store::RuntimeStore> =
        Arc::new(crate::store::InMemoryRuntimeStore::new());
    let crashed = DurableSteerRig::persistent(Arc::clone(&store)).await;
    let session_id = crashed.session_id.clone();
    let batch = crashed.start_busy_turn().await;
    let marked_run = crashed
        .script
        .active_run
        .lock()
        .unwrap()
        .clone()
        .expect("active run");
    stand_resumable_run_tail(
        &store,
        &session_id,
        &marked_run,
        std::slice::from_ref(&batch),
    )
    .await;
    let steer = peer_steer("waited beside the run that a recycle met marked");
    let steer_id = steer.id().clone();
    crashed.admit(steer).await;
    crashed.wait_for_waiting_delivery().await;
    tokio::time::sleep(Duration::from_millis(50)).await;
    // The first runtime is never driven again, as when its process dies with
    // the run open.
    std::mem::forget(crashed);

    let adapter = Arc::new(
        MeerkatMachine::persistent_without_blobs(Arc::clone(&store)).expect("persistent machine"),
    );
    adapter
        .register_session(session_id.clone())
        .await
        .expect("load the session with no executor");
    Marked {
        store,
        adapter,
        session_id,
        marked_run,
        batch,
        steer_id,
    }
}

/// The machine's phase and the run it marks resumable, read from the
/// session's driver.
async fn phase_and_marked_run(
    adapter: &MeerkatMachine,
    session_id: &SessionId,
) -> (crate::runtime_state::RuntimeState, Option<RunId>) {
    let driver = {
        let sessions = adapter.sessions.read().await;
        Arc::clone(&sessions.get(session_id).expect("registered session").driver)
    };
    let entry = driver.lock().await;
    (entry.runtime_state(), entry.resumable_run_id())
}

/// Ask for a recycle and require the refusal that names the marked run.
async fn assert_the_recycle_is_refused_for_the_marked_run(marked: &Marked) {
    let runtime_id = MeerkatMachine::logical_runtime_id(&marked.session_id);
    let refusal = crate::traits::RuntimeControlPlane::recycle(marked.adapter.as_ref(), &runtime_id)
        .await
        .expect_err("a recycle is refused while a run is marked resumable");
    let crate::traits::RuntimeControlPlaneError::Internal(text) = &refusal else {
        panic!("a refused recycle answers the internal form, with its text: {refusal:?}");
    };
    assert!(
        text.contains("is marked resumable") && text.contains(&marked.marked_run.to_string()),
        "the refusal names its cause and the run: {text}"
    );
    assert_eq!(
        phase_and_marked_run(&marked.adapter, &marked.session_id)
            .await
            .1,
        Some(marked.marked_run.clone()),
        "the refused recycle left the run marked"
    );
}

/// The marked run has resumed under `rig`: it carries its own bound input,
/// and once every run the runtime starts is finished, the run's input and
/// the steer that waited beside it were each delivered exactly once.
async fn assert_the_marked_run_resumed_and_each_input_is_delivered_once(
    rig: &DurableSteerRig,
    marked: &Marked,
) {
    assert_eq!(
        rig.script.applied_runs.lock().unwrap().clone(),
        vec![marked.marked_run.clone()],
        "the marked run resumes under its own id"
    );
    assert_eq!(
        rig.script.primitives(),
        vec![vec![marked.batch.clone()]],
        "the resumed run carries its own bound input"
    );

    // One boundary of the resumed run, then every run the runtime starts is
    // finished until both inputs are consumed. The scripted runner commits no
    // session document, so the hand-stood tail leaves the store before the
    // run's terminal.
    tokio::time::sleep(Duration::from_millis(300)).await;
    rig.script
        .step_and_wait(RunnerStep::BoundaryThenToolCalls)
        .await;
    let runtime_id = MeerkatMachine::logical_runtime_id(&marked.session_id);
    let tail = marked
        .store
        .load_whole_blob_provisional_tail(&runtime_id)
        .await
        .expect("read the provisional tail")
        .expect("the run's tail stands")
        .authority()
        .clone();
    assert!(
        marked
            .store
            .discard_whole_blob_provisional_tail(&runtime_id, &tail)
            .await
            .expect("discard the tail")
    );
    let mut finished = 0;
    tokio::time::timeout(Duration::from_secs(20), async {
        loop {
            if rig.phase(&marked.steer_id).await == Some(InputLifecycleState::Consumed)
                && rig.phase(&marked.batch).await == Some(InputLifecycleState::Consumed)
            {
                return;
            }
            if *rig.script.applies_observable.borrow() > finished {
                rig.script.step(RunnerStep::Finish);
                finished += 1;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("the runtime consumes the run's input and the steer");
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert_eq!(
        deliveries(rig, &marked.steer_id),
        1,
        "the steer is delivered exactly once"
    );
    assert_eq!(
        deliveries(rig, &marked.batch),
        1,
        "the run's own input is delivered exactly once"
    );
}

/// Phase Idle: the session is loaded with no executor and its run is marked
/// resumable. A recycle asked for now is refused, with a text that names the
/// cause and the run, and changes nothing: once an executor attaches the SAME
/// run resumes with its own input, and the steer is delivered exactly once.
#[tokio::test]
async fn recycle_while_a_run_is_marked_resumable_is_refused_and_the_run_resumes() {
    let marked = load_a_session_with_a_marked_run().await;
    assert_eq!(
        phase_and_marked_run(&marked.adapter, &marked.session_id).await,
        (
            crate::runtime_state::RuntimeState::Idle,
            Some(marked.marked_run.clone())
        ),
        "no executor: the machine is idle and marks the run resumable"
    );

    assert_the_recycle_is_refused_for_the_marked_run(&marked).await;

    let rig = DurableSteerRig::with_adapter_for_session(
        Arc::clone(&marked.adapter),
        marked.session_id.clone(),
    )
    .await;
    rig.wait_for_apply_calls(1).await;
    assert_the_marked_run_resumed_and_each_input_is_delivered_once(&rig, &marked).await;
}

/// A resumed-run admission that answers only once the row lets it.
#[derive(Default)]
struct HeldAdmission {
    asked: Notify,
    release: Notify,
}

#[async_trait::async_trait]
impl crate::resumed_run_admission::ResumedRunAdmission for HeldAdmission {
    async fn admit_resumed_run(
        &self,
        _request: &crate::resumed_run_admission::ResumedRunAdmissionRequest,
    ) -> crate::resumed_run_admission::ResumedRunAdmissionDecision {
        self.asked.notify_one();
        self.release.notified().await;
        crate::resumed_run_admission::ResumedRunAdmissionDecision::Continue
    }
}

/// Phase Attached: an executor is attached and the run is still marked
/// resumable, because the registration's resumed-run admission has not
/// answered yet. A recycle asked for now is refused the same way and changes
/// nothing: once the admission answers, the SAME run resumes and both inputs
/// are delivered exactly once.
#[tokio::test]
async fn recycle_with_an_attached_executor_beside_a_marked_run_is_refused_and_the_run_resumes() {
    let marked = load_a_session_with_a_marked_run().await;
    let admission = Arc::new(HeldAdmission::default());
    let registration = marked
        .adapter
        .current_session_registration_witness(&marked.session_id)
        .await
        .expect("the session is registered");
    marked
        .adapter
        .bind_resumed_run_admission(&registration, admission.clone())
        .await
        .expect("bind the admission before the executor attaches");

    let rig = DurableSteerRig::with_adapter_for_session(
        Arc::clone(&marked.adapter),
        marked.session_id.clone(),
    )
    .await;
    tokio::time::timeout(Duration::from_secs(20), admission.asked.notified())
        .await
        .expect("the loop asks the admission before it resumes the run");
    assert_eq!(
        phase_and_marked_run(&marked.adapter, &marked.session_id).await,
        (
            crate::runtime_state::RuntimeState::Attached,
            Some(marked.marked_run.clone())
        ),
        "an executor is attached and the run is still marked resumable"
    );
    assert_eq!(
        rig.script.apply_calls.load(Ordering::SeqCst),
        0,
        "the run has not resumed while its admission is asked"
    );

    assert_the_recycle_is_refused_for_the_marked_run(&marked).await;

    admission.release.notify_one();
    rig.wait_for_apply_calls(1).await;
    assert_the_marked_run_resumed_and_each_input_is_delivered_once(&rig, &marked).await;
}

/// The handler names the marked run only for the machine's own refusal of
/// the recycle. With a run marked resumable, the machine's refusal text is
/// attributed to the mark (the machine takes the recycle once the run is
/// released, asked on a fork); any other failure text is not, though the
/// mark stands, so the caller reads that failure's own text.
#[tokio::test]
async fn only_the_machines_own_refusal_of_a_recycle_is_attributed_to_the_marked_run() {
    let marked = load_a_session_with_a_marked_run().await;
    let authority = {
        let sessions = marked.adapter.sessions.read().await;
        let driver = Arc::clone(
            &sessions
                .get(&marked.session_id)
                .expect("registered session")
                .driver,
        );
        drop(sessions);
        driver.lock().await.shared_dsl_authority()
    };
    let machine_refusal = MeerkatMachine::preview_dsl_input_on_shared_authority(
        &authority,
        crate::meerkat_machine::dsl::MeerkatMachineInput::Recycle,
        "Recycle",
    )
    .expect_err("the machine refuses the recycle beside the marked run");

    assert_eq!(
        MeerkatMachine::recycle_refused_for_marked_run(&authority, &machine_refusal),
        Some(marked.marked_run.clone()),
        "the machine's own refusal is the mark's: it names the run"
    );
    assert_eq!(
        MeerkatMachine::recycle_refused_for_marked_run(
            &authority,
            "the session's registration is being unregistered"
        ),
        None,
        "another failure is not attributed to the mark while the mark stands"
    );
    assert_eq!(
        phase_and_marked_run(&marked.adapter, &marked.session_id)
            .await
            .1,
        Some(marked.marked_run.clone()),
        "asking changed nothing: the run is still marked"
    );
}

/// A recycle the machine refuses for its phase keeps the machine's own text.
/// A stop of the session with no executor settles the marked run and leaves
/// the machine stopped, where it takes no recycle: the answer is the
/// machine's refusal, with no sentence about a marked run.
#[tokio::test]
async fn recycle_refused_for_its_phase_answers_the_machines_own_text() {
    let marked = load_a_session_with_a_marked_run().await;
    marked
        .adapter
        .stop_runtime_executor(&marked.session_id, "stop before the recycle")
        .await
        .expect("stop the session with no executor");
    assert_eq!(
        phase_and_marked_run(&marked.adapter, &marked.session_id).await,
        (crate::runtime_state::RuntimeState::Stopped, None),
        "the stop settled the marked run and left the machine stopped"
    );

    let runtime_id = MeerkatMachine::logical_runtime_id(&marked.session_id);
    let refusal = crate::traits::RuntimeControlPlane::recycle(marked.adapter.as_ref(), &runtime_id)
        .await
        .expect_err("a stopped machine takes no recycle");
    let crate::traits::RuntimeControlPlaneError::Internal(text) = &refusal else {
        panic!("a refused recycle answers the internal form, with its text: {refusal:?}");
    };
    assert!(
        text.starts_with("DSL authority (Recycle)") && !text.contains("marked resumable"),
        "the answer is the machine's own text: {text}"
    );
}

/// CONTROL, phase Idle: a session with no executor and NO marked run. A
/// queued input waits; the recycle is taken and carries it over, and the
/// next run delivers it once.
#[tokio::test]
async fn recycle_with_no_marked_run_and_no_executor_is_taken() {
    let adapter = Arc::new(MeerkatMachine::ephemeral());
    let session_id = SessionId::new();
    adapter
        .register_session(session_id.clone())
        .await
        .expect("register the session with no executor");
    let steer = peer_steer("queued across a recycle with no marked run");
    let steer_id = steer.id().clone();
    let (outcome, _completion) = adapter
        .accept_input_with_completion(&session_id, steer)
        .await
        .expect("steer accepted");
    assert!(outcome.is_accepted());

    let runtime_id = MeerkatMachine::logical_runtime_id(&session_id);
    let report = crate::traits::RuntimeControlPlane::recycle(adapter.as_ref(), &runtime_id)
        .await
        .expect("a recycle with no run marked resumable is taken");
    assert_eq!(report.inputs_transferred, 1);

    let rig = DurableSteerRig::with_adapter_for_session(adapter, session_id).await;
    rig.wait_for_apply_calls(1).await;
    assert_eq!(
        rig.script.primitives(),
        vec![vec![steer_id.clone()]],
        "the next run starts with the recycled input"
    );
    rig.script.step(RunnerStep::Finish);
    rig.wait_for_phase(&steer_id, InputLifecycleState::Consumed)
        .await;
    assert_eq!(deliveries(&rig, &steer_id), 1);
}

/// CONTROL, phase Attached: an executor is attached, no run is current and
/// none is marked resumable. The recycle is taken, and an input admitted
/// after it still starts a run.
#[tokio::test]
async fn recycle_with_no_marked_run_and_an_attached_executor_is_taken() {
    let rig = DurableSteerRig::ephemeral().await;
    let runtime_id = MeerkatMachine::logical_runtime_id(&rig.session_id);
    let report = crate::traits::RuntimeControlPlane::recycle(rig.adapter.as_ref(), &runtime_id)
        .await
        .expect("a recycle with an attached executor and no marked run is taken");
    assert_eq!(report.inputs_transferred, 0);

    let batch = rig.start_busy_turn().await;
    assert_eq!(
        rig.script.primitives(),
        vec![vec![batch.clone()]],
        "an input admitted after the recycle starts a run"
    );
    rig.script.step(RunnerStep::Finish);
    rig.wait_for_phase(&batch, InputLifecycleState::Consumed)
        .await;
}

// What a recycle asked for beside a marked run leaves of the run's input,
// and what runs afterwards. The three scenes below were first read on the
// code that took such a recycle.

/// An input's phase and the run it is bound to.
type Seed = (InputLifecycleState, Option<RunId>);

/// A run of one durable steer whose process died at a committed round, and
/// the next process's registration of the session, with no executor yet.
struct KeptSteerRun {
    store: Arc<dyn crate::store::RuntimeStore>,
    next: Arc<MeerkatMachine>,
    session_id: SessionId,
    run: RunId,
    steer: InputId,
}

/// Register `session_id` on a new machine over `store`, as a process does at
/// its start.
async fn register_on_a_new_machine(
    store: &Arc<dyn crate::store::RuntimeStore>,
    session_id: &SessionId,
) -> Arc<MeerkatMachine> {
    let next = Arc::new(
        MeerkatMachine::persistent_without_blobs(Arc::clone(store)).expect("persistent machine"),
    );
    let _bindings = next
        .prepare_bindings(session_id.clone())
        .await
        .expect("prepare generated runtime bindings");
    next
}

async fn a_run_of_one_durable_steer_kept_at_the_next_registration() -> KeptSteerRun {
    let store: Arc<dyn crate::store::RuntimeStore> =
        Arc::new(crate::store::InMemoryRuntimeStore::new());
    let crashed = DurableSteerRig::persistent(Arc::clone(&store)).await;
    let session_id = crashed.session_id.clone();
    let steer = peer_steer("a word from the peer");
    let steer_id = steer.id().clone();
    crashed.admit(steer).await;
    crashed.wait_for_apply_calls(1).await;
    let run = crashed
        .script
        .active_run
        .lock()
        .unwrap()
        .clone()
        .expect("active run");
    stand_resumable_run_tail(&store, &session_id, &run, std::slice::from_ref(&steer_id)).await;
    // The first runtime is never driven again, as when its process dies with
    // the run open.
    std::mem::forget(crashed);
    let next = register_on_a_new_machine(&store, &session_id).await;
    assert_eq!(
        next.resumable_run_id(&session_id).await,
        Some(run.clone()),
        "the next registration marks the run resumable"
    );
    KeptSteerRun {
        store,
        next,
        session_id,
        run,
        steer: steer_id,
    }
}

/// What the store holds for `input_id`.
async fn stored_seed(
    store: &Arc<dyn crate::store::RuntimeStore>,
    session_id: &SessionId,
    input_id: &InputId,
) -> Option<Seed> {
    store
        .load_input_state(&MeerkatMachine::logical_runtime_id(session_id), input_id)
        .await
        .expect("the input's stored row reads")
        .map(|stored| (stored.seed.phase, stored.seed.last_run_id))
}

/// What a status read answers for `input_id`.
async fn live_seed(
    machine: &MeerkatMachine,
    session_id: &SessionId,
    input_id: &InputId,
) -> Option<Seed> {
    machine
        .input_state(session_id, input_id)
        .await
        .expect("the status read answers")
        .map(|stored| (stored.seed.phase, stored.seed.last_run_id))
}

/// How the start's tail recovery answers under the session's hosting claim.
async fn hosted_tail_recovery(
    store: &Arc<dyn crate::store::RuntimeStore>,
    machine: &Arc<MeerkatMachine>,
    session_id: &SessionId,
) -> &'static str {
    let claim = machine
        .hosting_authority()
        .grant(session_id)
        .expect("this owner hosts the session");
    let (outcome, _) = crate::recovery::recover_durable_tail_under_hosting_claim(
        store.as_ref(),
        session_id,
        machine,
        &claim,
        crate::recovery::DurableTailDriveRole::Host,
    )
    .await
    .expect("the start's tail recovery answers");
    match outcome {
        crate::recovery::DurableTailRecoveryOutcome::Committed { .. } => "committed",
        crate::recovery::DurableTailRecoveryOutcome::AlreadyAligned { .. } => "already aligned",
        crate::recovery::DurableTailRecoveryOutcome::Held => "held",
        crate::recovery::DurableTailRecoveryOutcome::Refused => "refused",
        crate::recovery::DurableTailRecoveryOutcome::Continue { .. } => "continue",
    }
}

/// Each run the executor was asked for: whether it was asked as a resumed
/// run, and its inputs.
fn asked_runs(rig: &DurableSteerRig) -> Vec<(bool, Vec<InputId>)> {
    rig.script
        .primitive_metadata()
        .into_iter()
        .map(|(inputs, metadata)| {
            (
                metadata.and_then(|metadata| metadata.execution_kind)
                    == Some(RuntimeExecutionKind::ResumeRun),
                inputs,
            )
        })
        .collect()
}

/// Whether the executor was asked for `applies` runs within `seconds`.
async fn asked_within(rig: &DurableSteerRig, applies: usize, seconds: u64) -> bool {
    let mut observable = rig.script.applies_observable.subscribe();
    tokio::time::timeout(
        Duration::from_secs(seconds),
        observable.wait_for(|seen| *seen >= applies),
    )
    .await
    .is_ok()
}

/// What is read after a recycle was asked for beside a marked run.
#[derive(Debug, PartialEq, Eq)]
struct AfterTheRecycleWasAsked {
    /// Whether the recycle was taken.
    recycle_taken: bool,
    /// The run the machine keeps marked resumable.
    marked_run: Option<RunId>,
    /// What a status read answers for the run's input, and what the store
    /// holds for it.
    live: Option<Seed>,
    stored: Option<Seed>,
    /// How the start's tail recovery answers.
    tail_recovery: &'static str,
    /// Whether the executor was asked for a run within the row's bound of its
    /// attachment, and the runs it was asked for.
    asked: bool,
    runs: Vec<(bool, Vec<InputId>)>,
}

/// A recycle asked for beside a marked run leaves the run's input as the
/// store holds it: a status read and the stored row both answer the input
/// staged and bound to the run, the run stays marked, the start's tail
/// recovery continues it, and once an executor attaches the run is asked
/// for again, as a resumed run, with its own input.
///
/// When such a recycle was taken, the status read answered the input queued
/// while its stored row stayed staged and bound, and the executor was asked
/// for nothing.
#[tokio::test]
async fn a_recycle_asked_beside_a_marked_run_leaves_its_input_bound_and_the_run_resumes() {
    let kept = a_run_of_one_durable_steer_kept_at_the_next_registration().await;
    let runtime_id = MeerkatMachine::logical_runtime_id(&kept.session_id);
    let recycle =
        crate::traits::RuntimeControlPlane::recycle(kept.next.as_ref(), &runtime_id).await;
    let marked_run = kept.next.resumable_run_id(&kept.session_id).await;
    let live = live_seed(&kept.next, &kept.session_id, &kept.steer).await;
    let stored = stored_seed(&kept.store, &kept.session_id, &kept.steer).await;
    let tail_recovery = hosted_tail_recovery(&kept.store, &kept.next, &kept.session_id).await;
    let rig =
        DurableSteerRig::with_adapter_for_session(Arc::clone(&kept.next), kept.session_id.clone())
            .await;
    let asked = asked_within(&rig, 1, 20).await;
    let bound = Some((InputLifecycleState::Staged, Some(kept.run.clone())));
    assert_eq!(
        AfterTheRecycleWasAsked {
            recycle_taken: recycle.is_ok(),
            marked_run,
            live,
            stored,
            tail_recovery,
            asked,
            runs: asked_runs(&rig),
        },
        AfterTheRecycleWasAsked {
            recycle_taken: false,
            marked_run: Some(kept.run.clone()),
            live: bound.clone(),
            stored: bound,
            tail_recovery: "continue",
            asked: true,
            runs: vec![(true, vec![kept.steer.clone()])],
        },
        "the recycle is not taken, the run's input reads as the store holds it, and the marked \
         run resumes with it (the recycle answered {recycle:?})"
    );
}

/// What is read once a next prompt was admitted after a recycle was asked
/// for beside a marked run.
#[derive(Debug, PartialEq, Eq)]
struct ANextPromptAfterTheRecycle {
    /// Whether the marked run was asked for again within the row's bound.
    marked_run_resumed: bool,
    /// The phases the run's input and the next prompt end in.
    steer: Option<InputLifecycleState>,
    prompt: Option<InputLifecycleState>,
    /// The runs the executor was asked for.
    runs: Vec<(bool, Vec<InputId>)>,
}

/// A next prompt admitted after a recycle was asked for beside a marked run
/// is run: the marked run resumes and ends, and the prompt then starts a run
/// of its own.
///
/// When such a recycle was taken, the prompt waited behind the marked run,
/// which nothing resumed.
#[tokio::test]
async fn a_next_prompt_after_a_recycle_was_asked_beside_a_marked_run_is_run() {
    let kept = a_run_of_one_durable_steer_kept_at_the_next_registration().await;
    let runtime_id = MeerkatMachine::logical_runtime_id(&kept.session_id);
    let _ = crate::traits::RuntimeControlPlane::recycle(kept.next.as_ref(), &runtime_id).await;
    let _ = hosted_tail_recovery(&kept.store, &kept.next, &kept.session_id).await;
    let rig =
        DurableSteerRig::with_adapter_for_session(Arc::clone(&kept.next), kept.session_id.clone())
            .await;
    let marked_run_resumed = asked_within(&rig, 1, 20).await;
    let prompt = queued_prompt("a next prompt");
    let prompt_id = prompt.id().clone();
    rig.admit(prompt).await;
    if marked_run_resumed {
        // The scripted runner commits no session document, so the hand-stood
        // tail leaves the store before the run's terminal.
        super::waits_across_a_restart::discard_the_stood_tail_of(&kept.store, &kept.session_id)
            .await;
    }
    // Every run the runtime starts is finished until the prompt is consumed.
    let mut finished = 0;
    let _ = tokio::time::timeout(Duration::from_secs(20), async {
        loop {
            let phase = rig.stored(&prompt_id).await.map(|stored| stored.seed.phase);
            if phase == Some(InputLifecycleState::Consumed) {
                return;
            }
            if *rig.script.applies_observable.borrow() > finished {
                rig.script.step(RunnerStep::Finish);
                finished += 1;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await;
    assert_eq!(
        ANextPromptAfterTheRecycle {
            marked_run_resumed,
            steer: rig
                .stored(&kept.steer)
                .await
                .map(|stored| stored.seed.phase),
            prompt: rig.stored(&prompt_id).await.map(|stored| stored.seed.phase),
            runs: asked_runs(&rig),
        },
        ANextPromptAfterTheRecycle {
            marked_run_resumed: true,
            steer: Some(InputLifecycleState::Consumed),
            prompt: Some(InputLifecycleState::Consumed),
            runs: vec![
                (true, vec![kept.steer.clone()]),
                (false, vec![prompt_id.clone()]),
            ],
        },
        "the marked run resumes and ends, and the next prompt then runs"
    );
}

/// CONTROL, as before: a restart after a recycle was asked for beside a
/// marked run. The next registration reads the stored row, marks the run
/// and resumes it, whether or not the recycle was taken.
#[tokio::test]
async fn a_restart_after_a_recycle_was_asked_beside_a_marked_run_resumes_the_run() {
    let kept = a_run_of_one_durable_steer_kept_at_the_next_registration().await;
    let runtime_id = MeerkatMachine::logical_runtime_id(&kept.session_id);
    let _ = crate::traits::RuntimeControlPlane::recycle(kept.next.as_ref(), &runtime_id).await;
    // The process ends: its machine is never driven again.
    let KeptSteerRun {
        store,
        next,
        session_id,
        run,
        steer,
    } = kept;
    std::mem::forget(next);
    let restarted = register_on_a_new_machine(&store, &session_id).await;
    let marked_run = restarted.resumable_run_id(&session_id).await;
    let live = live_seed(&restarted, &session_id, &steer).await;
    let stored = stored_seed(&store, &session_id, &steer).await;
    let tail_recovery = hosted_tail_recovery(&store, &restarted, &session_id).await;
    let rig =
        DurableSteerRig::with_adapter_for_session(Arc::clone(&restarted), session_id.clone()).await;
    let asked = asked_within(&rig, 1, 20).await;
    let bound = Some((InputLifecycleState::Staged, Some(run.clone())));
    assert_eq!(
        (
            marked_run,
            live,
            stored,
            tail_recovery,
            asked,
            asked_runs(&rig)
        ),
        (
            Some(run),
            bound.clone(),
            bound,
            "continue",
            true,
            vec![(true, vec![steer])],
        ),
        "the restart's registration reads the stored row, and the run resumes with its input"
    );
}

/// What is read when the refusal's advice is taken.
#[derive(Debug, PartialEq, Eq)]
struct ReleasedThenRecycled {
    /// Whether the recycle asked for beside the mark was refused.
    refused_beside_the_mark: bool,
    /// The inputs the release returned to their lanes.
    released: Vec<InputId>,
    /// The run the machine marks resumable after the release, and whether
    /// the run's provisional tail still stands in the store.
    marked_run: Option<RunId>,
    tail_stands: bool,
    /// The inputs the recycle asked for after the release carried over, when
    /// it was taken.
    carried_over: Option<usize>,
    /// The runs the executor was asked for, and how often the run's input
    /// was delivered.
    runs: Vec<(bool, Vec<InputId>)>,
    deliveries: usize,
}

/// The refusal's advice, taken: the marked run is released, which discards
/// its provisional tail and returns its input to its lane; the recycle asked
/// for again is taken and carries that input over; and once an executor
/// attaches the input starts a run of its own, not a resumed one, and is
/// delivered once.
#[tokio::test]
async fn a_recycle_is_taken_once_the_marked_run_is_released_and_its_input_runs_once() {
    let kept = a_run_of_one_durable_steer_kept_at_the_next_registration().await;
    let runtime_id = MeerkatMachine::logical_runtime_id(&kept.session_id);
    let refused_beside_the_mark =
        crate::traits::RuntimeControlPlane::recycle(kept.next.as_ref(), &runtime_id)
            .await
            .is_err();
    let released = kept
        .next
        .release_resumable_run(&kept.session_id, &kept.run)
        .await
        .expect("the marked run is released");
    let marked_run = kept.next.resumable_run_id(&kept.session_id).await;
    let tail_stands = kept
        .store
        .load_whole_blob_provisional_tail(&runtime_id)
        .await
        .expect("the provisional tail reads")
        .is_some();
    let recycle =
        crate::traits::RuntimeControlPlane::recycle(kept.next.as_ref(), &runtime_id).await;
    let rig =
        DurableSteerRig::with_adapter_for_session(Arc::clone(&kept.next), kept.session_id.clone())
            .await;
    if asked_within(&rig, 1, 20).await {
        rig.script.step(RunnerStep::Finish);
        rig.wait_for_phase(&kept.steer, InputLifecycleState::Consumed)
            .await;
    }
    assert_eq!(
        ReleasedThenRecycled {
            refused_beside_the_mark,
            released,
            marked_run,
            tail_stands,
            carried_over: recycle
                .as_ref()
                .ok()
                .map(|report| report.inputs_transferred),
            runs: asked_runs(&rig),
            deliveries: deliveries(&rig, &kept.steer),
        },
        ReleasedThenRecycled {
            refused_beside_the_mark: true,
            released: vec![kept.steer.clone()],
            marked_run: None,
            tail_stands: false,
            carried_over: Some(1),
            runs: vec![(false, vec![kept.steer.clone()])],
            deliveries: 1,
        },
        "the released run's input goes back to its lane, the recycle is taken and the input \
         then runs once as a run of its own (the recycle answered {recycle:?})"
    );
}
