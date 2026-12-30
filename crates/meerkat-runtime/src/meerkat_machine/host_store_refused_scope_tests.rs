//! A session whose runtime scope a host store refuses is served again by the
//! same process once the host answers and the scope's writer is back.
//!
//! A host store realm refuses a scope once a batch of it failed after the
//! realm's memory changed: the host left the batch's outcome unknown, and
//! the realm gave the batch up. Every later call for that runtime answers
//! the refusal. Before, only a restart of the process, which opens the realm
//! again, served the session.
//!
//! The rows drive a whole machine over the host store and state what a caller
//! and the store see. In the rows that expect service the host is out for a
//! while: a batch is left in doubt and the writer's renews fail, so the
//! writer stops. Then the host answers, the writer acquires its fence again
//! under a later token, and from then on the batch in doubt can no longer
//! land. The session registers again, its work in doubt is settled by what
//! the host holds, and it takes input, with no restart. The rows cover the
//! three states a session can be in when its scope is refused: its
//! registration waits for a reload (a turn's own commit was left in doubt),
//! it is registered and ready (another writer of the scope met the refusal),
//! or it is not registered at all.
//!
//! Two rows state the limit. A batch left in doubt under a writer that never
//! stopped may still land for as long as that writer holds the batch's
//! token, so its scope stays refused in the same process, also after the
//! host answers. So does the scope of a batch the host refused outright
//! under such a writer. A last row states the other side of that: once the
//! writer has stopped and acquired its fence again, the scope of a batch the
//! host refused outright is served again.

#![allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]

use super::*;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use meerkat_core::host_store::{FenceTiming, FenceToken};
use meerkat_core::lifecycle::core_executor::{CoreApplyOutput, CoreExecutor, CoreExecutorError};
use meerkat_core::lifecycle::run_primitive::{RunApplyBoundary, RunPrimitive};
use meerkat_core::lifecycle::run_receipt::RunBoundaryReceiptDraft;
use meerkat_core::lifecycle::{InputId, RunId};
use tokio::sync::Notify;

use crate::identifiers::LogicalRuntimeId;
use crate::input_state::InputLifecycleState;
use crate::store::spi::test_host::{HostCall, TestHost};
use crate::store::spi::{SpiRealm, SpiRealmConfig, SpiRuntimeStore};
use crate::store::{RuntimeDeliveryAuthorityRecord, RuntimeStore};

/// Bound on one step of a row: it only turns a hang into a failure.
const STEP: Duration = Duration::from_secs(30);

/// The realm's retry budget in these rows: a few retries, so that a batch
/// whose outcome stays unknown is given up after two seconds.
const RETRY_BUDGET: Duration = Duration::from_secs(2);

/// How long a caller keeps asking for a registration before a row calls the
/// session unserved.
const SERVED_AGAIN_BOUND: Duration = Duration::from_secs(15);

/// How long the limit row keeps asking: three renews of the writer's token.
const STAYS_REFUSED_FOR: Duration = Duration::from_secs(3);

/// A machine over a host store realm, with the host the rows steer.
struct Rig {
    host: Arc<TestHost>,
    store: Arc<SpiRuntimeStore>,
    machine: Arc<MeerkatMachine>,
    /// The realm stays open for the whole row: no row reopens it.
    realm: Arc<SpiRealm>,
}

/// The host renews every second and its lease lasts three, so a writer stops
/// at its first failed renew, within about one second of the host going out,
/// and acquires again within about one second of the host answering.
async fn rig() -> Rig {
    let timing = FenceTiming::try_new(Duration::from_secs(1), Duration::from_secs(3))
        .expect("a renew interval inside the lease");
    let host = Arc::new(TestHost::with_timing(timing));
    let realm = SpiRealm::open(
        Arc::clone(&host) as _,
        SpiRealmConfig {
            commit_retry_budget: RETRY_BUDGET,
            ..SpiRealmConfig::default()
        },
    )
    .await
    .expect("the realm opens");
    let store = Arc::new(
        SpiRuntimeStore::open(Arc::clone(&realm))
            .await
            .expect("the runtime store opens"),
    );
    let machine = Arc::new(
        MeerkatMachine::persistent(
            Arc::clone(&store) as Arc<dyn RuntimeStore>,
            Arc::new(meerkat_store::MemoryBlobStore::new()),
        )
        .expect("persistent machine"),
    );
    Rig {
        host,
        store,
        machine,
        realm,
    }
}

fn prompt(text: &str) -> crate::Input {
    crate::Input::Prompt(crate::PromptInput::new(text, None))
}

struct ApplyGate {
    entered: Notify,
    release: Notify,
}

/// Counts the runs it applies and completes each. With a gate it holds every
/// run inside `apply` until the row releases it.
struct CountingExecutor {
    applies: Arc<AtomicUsize>,
    gate: Option<Arc<ApplyGate>>,
}

#[async_trait::async_trait]
impl CoreExecutor for CountingExecutor {
    async fn apply(
        &mut self,
        run_id: RunId,
        primitive: RunPrimitive,
    ) -> Result<CoreApplyOutput, CoreExecutorError> {
        self.applies.fetch_add(1, Ordering::AcqRel);
        if let Some(gate) = self.gate.as_ref() {
            gate.entered.notify_one();
            gate.release.notified().await;
        }
        Ok(CoreApplyOutput::with_untyped_snapshot(
            RunBoundaryReceiptDraft {
                run_id,
                boundary: RunApplyBoundary::RunStart,
                contributing_input_ids: primitive.contributing_input_ids().to_vec(),
                conversation_digest: None,
                message_count: 0,
            },
            None,
            None,
        ))
    }

    async fn cancel_after_boundary(&mut self, _reason: String) -> Result<(), CoreExecutorError> {
        Ok(())
    }

    async fn stop_runtime_executor(&mut self, _reason: String) -> Result<(), CoreExecutorError> {
        Ok(())
    }
}

/// An executor with no gate, counting on `applies`: what a registration that
/// follows the first one attaches.
fn free_executor(applies: &Arc<AtomicUsize>) -> Box<dyn CoreExecutor> {
    Box::new(CountingExecutor {
        applies: Arc::clone(applies),
        gate: None,
    })
}

/// A turn held inside its executor, with a completion waiter on its input.
struct HeldTurn {
    session_id: SessionId,
    runtime_id: LogicalRuntimeId,
    input_id: InputId,
    gate: Arc<ApplyGate>,
    applies: Arc<AtomicUsize>,
    completion: crate::completion::CompletionHandle,
}

/// Register a session with a runtime loop, admit one input and wait until
/// its run is held inside the executor.
async fn start_held_turn(machine: &Arc<MeerkatMachine>) -> HeldTurn {
    let session_id = SessionId::new();
    let applies = Arc::new(AtomicUsize::new(0));
    let gate = Arc::new(ApplyGate {
        entered: Notify::new(),
        release: Notify::new(),
    });
    machine
        .register_session_with_executor(
            session_id.clone(),
            Box::new(CountingExecutor {
                applies: Arc::clone(&applies),
                gate: Some(Arc::clone(&gate)),
            }),
        )
        .await
        .expect("register a session with a runtime loop");
    let input = prompt("a turn whose commit the host does not settle");
    let input_id = input.id().clone();
    let (outcome, completion) = machine
        .accept_input_with_completion(&session_id, input)
        .await
        .expect("admit the turn's input");
    assert!(
        matches!(outcome, crate::accept::AcceptOutcome::Accepted { .. }),
        "{outcome:?}"
    );
    tokio::time::timeout(STEP, gate.entered.notified())
        .await
        .expect("the run reaches its executor");
    HeldTurn {
        runtime_id: LogicalRuntimeId::for_session(&session_id),
        session_id,
        input_id,
        gate,
        applies,
        completion: completion.expect("the prompt keeps a completion waiter"),
    }
}

/// Wait until `condition` holds, for at most one step.
async fn eventually<F, Fut>(what: &str, mut condition: F)
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = bool>,
{
    let deadline = tokio::time::Instant::now() + STEP;
    while !condition().await {
        assert!(tokio::time::Instant::now() < deadline, "{what}");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

/// What becomes of the scope's writer while the host leaves a batch in doubt.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Writer {
    /// The host is out: every renew and every acquire fails too, so the
    /// writer's lease runs out and it stops.
    Interrupted,
    /// The renews go on succeeding: the writer never stops and goes on
    /// holding the token the batch carries.
    NeverStopped,
}

/// The host answers the next batch `Indeterminate`, having applied it when
/// `applied`, and every retry and head read after it `Unavailable`: the
/// realm gives the batch up with its outcome unknown and refuses the batch's
/// scope. With an interrupted writer the host answers no renew and no
/// acquire either.
fn leave_the_next_batch_in_doubt(host: &TestHost, applied: bool, writer: Writer) {
    let mut faults = host.faults.lock().unwrap();
    if applied {
        faults.indeterminate_after_apply = 1;
        faults.landed_retry_unavailable = 1000;
    } else {
        faults.indeterminate_without_apply = 1;
        faults.unavailable = 1000;
    }
    faults.load_head_unavailable = 1000;
    if writer == Writer::Interrupted {
        faults.renew_unavailable = 1000;
        faults.acquire_unavailable = 1000;
    }
}

/// The host refuses the next batch outright, without applying it.
fn refuse_the_next_batch(host: &TestHost) {
    host.faults.lock().unwrap().conflict = 1;
}

/// The host fails the writer's next renew, once, and answers every other
/// call: the writer stops at that renew and acquires its fence again at its
/// next tick.
fn fail_the_next_renew(host: &TestHost) {
    host.faults.lock().unwrap().renew_unavailable = 1;
}

/// The host answers every call again.
fn let_the_host_answer(host: &TestHost) {
    let mut faults = host.faults.lock().unwrap();
    faults.indeterminate_after_apply = 0;
    faults.indeterminate_without_apply = 0;
    faults.landed_retry_unavailable = 0;
    faults.unavailable = 0;
    faults.conflict = 0;
    faults.load_head_unavailable = 0;
    faults.renew_unavailable = 0;
    faults.acquire_unavailable = 0;
}

/// Wait until the scope's writer has stopped: a renew of it failed while the
/// host was out. A host that answered again before that renew would leave
/// the writer live under the token the batch in doubt carries.
async fn the_writer_has_stopped(realm: &Arc<SpiRealm>) {
    eventually("the writer stops while the host is out", || {
        let realm = Arc::clone(realm);
        async move { !realm.lease_is_live() }
    })
    .await;
}

/// Wait until the scope's writer holds its fence under a token above `held`,
/// the token it held when the refused scope's batch was sent: it stopped and
/// acquired again, and that batch can no longer land.
async fn the_writer_is_back(realm: &Arc<SpiRealm>, held: FenceToken) {
    let deadline = tokio::time::Instant::now() + STEP;
    while !(realm.lease_is_live() && realm.fence() > held) {
        assert!(
            tokio::time::Instant::now() < deadline,
            "the writer acquires its fence again once the host answers; its lease is live: {}, \
             its token: {} (it held {held} when the scope's batch was sent), the realm is lost: \
             {:?}",
            realm.lease_is_live(),
            realm.fence(),
            realm.realm_poisoned()
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

/// The commit ids of the batches the host was sent since the calls were last
/// taken, each once, in order.
fn batches_sent(host: &TestHost) -> Vec<String> {
    let mut ids: Vec<String> = Vec::new();
    for call in host.take_calls() {
        if let HostCall::Commit { commit_id, .. } = call
            && !ids.contains(&commit_id)
        {
            ids.push(commit_id);
        }
    }
    ids
}

/// Release the held turn onto a host that leaves its commit in doubt, and
/// wait for the turn's typed end: its waiter is answered, the realm refuses
/// the runtime's scope, and the session's registration waits for a reload.
/// Checks that the one batch in doubt was the only batch sent, and that the
/// host holds it exactly when `applied`. With an interrupted writer it
/// returns once that writer has stopped.
async fn end_the_turn_with_its_commit_in_doubt(
    rig: &Rig,
    turn: HeldTurn,
    applied: bool,
    writer: Writer,
) -> EndedTurn {
    let HeldTurn {
        session_id,
        runtime_id,
        input_id,
        gate,
        applies,
        completion,
    } = turn;
    let landed_before = rig.host.commit_count();
    let held = rig.realm.fence();
    let _ = rig.host.take_calls();
    leave_the_next_batch_in_doubt(&rig.host, applied, writer);
    gate.release.notify_one();
    let waited = tokio::time::timeout(STEP, completion.wait())
        .await
        .expect("the turn's waiter is answered");
    assert!(
        waited.is_err(),
        "a turn whose commit has no known outcome is not told as completed: {waited:?}"
    );
    eventually("the session's registration waits for a reload", || {
        let machine = Arc::clone(&rig.machine);
        let session_id = session_id.clone();
        async move {
            machine
                .durability_reload_required(&session_id)
                .await
                .is_some()
        }
    })
    .await;
    assert!(
        rig.store.refuses_runtime_until_reopen(&runtime_id),
        "the realm refuses the scope of the batch in doubt"
    );
    let sent = batches_sent(&rig.host);
    assert_eq!(
        sent.len(),
        1,
        "the turn's commit is the one batch the host was sent: {sent:?}"
    );
    assert_eq!(
        rig.host.commit_count(),
        landed_before + u64::from(applied),
        "the host holds the batch in doubt only when it applied it"
    );
    if writer == Writer::Interrupted {
        the_writer_has_stopped(&rig.realm).await;
    }
    EndedTurn {
        session_id,
        runtime_id,
        input_id,
        applies,
        held,
    }
}

/// A turn that ended with its commit in doubt.
struct EndedTurn {
    session_id: SessionId,
    runtime_id: LogicalRuntimeId,
    input_id: InputId,
    applies: Arc<AtomicUsize>,
    /// The token the writer held when the batch in doubt was sent.
    held: FenceToken,
}

/// Wait until the session's runtime loop has handed its executor back, so
/// that a registration is judged by the store and not by a loop still on its
/// way out.
async fn the_loop_has_handed_its_executor_back(machine: &MeerkatMachine, session_id: &SessionId) {
    let slot = machine
        .sessions
        .read()
        .await
        .get(session_id)
        .expect("registered session entry")
        .runtime_loop_teardown
        .clone()
        .expect("the runtime loop's teardown slot");
    eventually("the loop hands its executor back", || {
        let slot = Arc::clone(&slot);
        async move { slot.exit_handoff_is_settled() }
    })
    .await;
}

/// Register the session again with a fresh executor, as its next turn does,
/// and keep asking until the registration is taken or the bound passes. A
/// refused attempt answers each distinct refusal it met, in order.
async fn register_again(
    machine: &Arc<MeerkatMachine>,
    session_id: &SessionId,
    applies: &Arc<AtomicUsize>,
) -> Result<(), Vec<String>> {
    let deadline = tokio::time::Instant::now() + SERVED_AGAIN_BOUND;
    let mut refusals: Vec<String> = Vec::new();
    loop {
        match tokio::time::timeout(
            STEP,
            machine.ensure_session_with_executor(session_id.clone(), free_executor(applies)),
        )
        .await
        .expect("a registration answers")
        {
            Ok(()) => return Ok(()),
            Err(refusal) => {
                let refusal = refusal.to_string();
                if refusals.last() != Some(&refusal) {
                    refusals.push(refusal);
                }
            }
        }
        if tokio::time::Instant::now() >= deadline {
            return Err(refusals);
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

/// Admit one input and wait for its run to complete.
async fn a_turn_completes(machine: &Arc<MeerkatMachine>, session_id: &SessionId, text: &str) {
    let (outcome, completion) = machine
        .accept_input_with_completion(session_id, prompt(text))
        .await
        .expect("the session admits input");
    assert!(
        matches!(outcome, crate::accept::AcceptOutcome::Accepted { .. }),
        "{outcome:?}"
    );
    let outcome = tokio::time::timeout(
        STEP,
        completion
            .expect("the prompt keeps a completion waiter")
            .wait(),
    )
    .await
    .expect("the turn ends")
    .expect("the waiter gets the turn's outcome");
    assert!(
        matches!(
            outcome,
            crate::completion::CompletionOutcome::Completed(_)
                | crate::completion::CompletionOutcome::CompletedWithoutResult
        ),
        "the turn completes: {outcome:?}"
    );
}

async fn stored_phase(
    store: &SpiRuntimeStore,
    runtime_id: &LogicalRuntimeId,
    input_id: &InputId,
) -> InputLifecycleState {
    RuntimeStore::load_input_state(store, runtime_id, input_id)
        .await
        .expect("read the input from the store")
        .expect("the input stays durably admitted")
        .seed
        .phase
}

async fn registration_is_draining(machine: &MeerkatMachine, session_id: &SessionId) -> bool {
    machine
        .session_dsl_state(session_id)
        .await
        .is_ok_and(|state| {
            state.registration_phase == crate::meerkat_machine::dsl::RegistrationPhase::Draining
        })
}

/// The rig's own ground: a turn over the host store commits, its input is
/// consumed in the store, and the realm refuses nothing.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_turn_over_the_host_store_commits() {
    let rig = rig().await;
    let turn = start_held_turn(&rig.machine).await;
    let landed_before = rig.host.commit_count();
    turn.gate.release.notify_one();
    let outcome = tokio::time::timeout(STEP, turn.completion.wait())
        .await
        .expect("the turn ends")
        .expect("the waiter gets the turn's outcome");
    assert!(
        matches!(
            outcome,
            crate::completion::CompletionOutcome::Completed(_)
                | crate::completion::CompletionOutcome::CompletedWithoutResult
        ),
        "the turn completes: {outcome:?}"
    );
    assert_eq!(turn.applies.load(Ordering::Acquire), 1);
    assert!(
        rig.host.commit_count() > landed_before,
        "the turn's commit reached the host"
    );
    assert_eq!(
        stored_phase(&rig.store, &turn.runtime_id, &turn.input_id).await,
        InputLifecycleState::Consumed
    );
    assert!(rig.machine.is_durability_ready(&turn.session_id).await);
    assert!(!rig.store.refuses_runtime_until_reopen(&turn.runtime_id));
}

/// The body of the two rows below. The host is out while a turn commits: the
/// commit is left in doubt and the writer stops. The host answers again, the
/// writer acquires its fence again, and the session's next registration is
/// taken in the same process: the realm serves the scope, the turn in doubt
/// is settled by what the host holds, and the session takes a further turn.
/// The session stays registered throughout.
async fn a_turn_in_doubt_is_settled_by_the_host_without_a_restart(applied: bool) {
    let rig = rig().await;
    let turn = start_held_turn(&rig.machine).await;
    let turn =
        end_the_turn_with_its_commit_in_doubt(&rig, turn, applied, Writer::Interrupted).await;
    assert!(
        rig.machine.contains_session(&turn.session_id).await,
        "the session stays registered while its registration waits"
    );

    let_the_host_answer(&rig.host);
    the_writer_is_back(&rig.realm, turn.held).await;
    let registered = register_again(&rig.machine, &turn.session_id, &turn.applies).await;
    assert!(
        rig.machine.contains_session(&turn.session_id).await,
        "the session stays registered whatever its registration was answered"
    );
    assert!(
        registered.is_ok(),
        "the session registers again in the same process once the host answers; refused with: {registered:?}"
    );
    assert!(
        rig.machine.is_durability_ready(&turn.session_id).await,
        "the new registration is ready"
    );
    assert!(
        !rig.store.refuses_runtime_until_reopen(&turn.runtime_id),
        "the realm serves the scope again"
    );

    // The host's rows decide the turn in doubt: a batch it holds stands, and
    // the turn is not run again; a batch it never held leaves the input to
    // run again.
    a_turn_completes(&rig.machine, &turn.session_id, "a further turn").await;
    assert_eq!(
        stored_phase(&rig.store, &turn.runtime_id, &turn.input_id).await,
        InputLifecycleState::Consumed,
        "the turn in doubt is consumed in the store"
    );
    let expected_applies = if applied { 2 } else { 3 };
    assert_eq!(
        turn.applies.load(Ordering::Acquire),
        expected_applies,
        "the turn in doubt ran {} and the further turn once",
        if applied { "once" } else { "again" }
    );
    assert!(rig.machine.contains_session(&turn.session_id).await);
}

/// The host applied the turn's batch and left its outcome unknown while it
/// was out. Once the host answers and the writer is back, the session
/// registers again in the same process, the batch stands, and the turn is
/// not run a second time.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_turn_whose_commit_the_host_applied_and_left_in_doubt_is_served_again_without_a_restart()
{
    a_turn_in_doubt_is_settled_by_the_host_without_a_restart(true).await;
}

/// The turn's batch never reached the host, which was out. Once the host
/// answers and the writer is back, the session registers again in the same
/// process and the turn runs again.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_turn_whose_commit_never_reached_the_host_is_served_again_without_a_restart() {
    a_turn_in_doubt_is_settled_by_the_host_without_a_restart(false).await;
}

/// While the host does not answer, every registration of the session is
/// refused the same way, the second and the third as the first, and none of
/// them starts to unregister it: the session stays registered, waiting for
/// its reload and not draining. Once the host answers and the writer is
/// back, the registration is taken.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_refused_scope_answers_every_registration_alike_while_the_host_does_not_answer() {
    let rig = rig().await;
    let turn = start_held_turn(&rig.machine).await;
    let turn = end_the_turn_with_its_commit_in_doubt(&rig, turn, true, Writer::Interrupted).await;
    the_loop_has_handed_its_executor_back(&rig.machine, &turn.session_id).await;

    let mut refusals = Vec::new();
    for attempt in 1..=3 {
        let refused = tokio::time::timeout(
            STEP,
            rig.machine.ensure_session_with_executor(
                turn.session_id.clone(),
                free_executor(&turn.applies),
            ),
        )
        .await
        .expect("a registration answers")
        .expect_err("the host does not answer, so no registration is taken");
        assert!(
            rig.machine.contains_session(&turn.session_id).await,
            "the session stays registered after refused registration {attempt}"
        );
        assert!(
            rig.machine
                .durability_reload_required(&turn.session_id)
                .await
                .is_some(),
            "the registration still waits for its reload after refused registration {attempt}"
        );
        assert!(
            !registration_is_draining(&rig.machine, &turn.session_id).await,
            "refused registration {attempt} started to unregister a session that waits for its reload: {refused}"
        );
        refusals.push(refused);
    }
    assert!(
        refusals
            .iter()
            .all(|refusal| std::mem::discriminant(refusal) == std::mem::discriminant(&refusals[0])),
        "every refusal is of one kind: {refusals:?}"
    );

    let_the_host_answer(&rig.host);
    the_writer_is_back(&rig.realm, turn.held).await;
    let registered = register_again(&rig.machine, &turn.session_id, &turn.applies).await;
    assert!(
        registered.is_ok(),
        "the session registers once the host answers; refused with: {registered:?}"
    );
    a_turn_completes(&rig.machine, &turn.session_id, "a further turn").await;
}

/// A session whose registration waits for its reload is asked to unregister
/// while the host does not answer, and the unregister is refused. The
/// refused unregister does not keep the session from being served: once the
/// host answers and the writer is back, the session registers again in the
/// same process and takes a turn.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_session_whose_unregister_was_refused_registers_again_once_the_host_answers() {
    let rig = rig().await;
    let turn = start_held_turn(&rig.machine).await;
    let turn = end_the_turn_with_its_commit_in_doubt(&rig, turn, true, Writer::Interrupted).await;
    the_loop_has_handed_its_executor_back(&rig.machine, &turn.session_id).await;

    let unregistered = tokio::time::timeout(STEP, rig.machine.unregister_session(&turn.session_id))
        .await
        .expect("the unregister answers");
    assert!(
        unregistered.is_err(),
        "a session that waits for its reload is not unregistered while the host does not answer"
    );
    assert!(
        rig.machine.contains_session(&turn.session_id).await,
        "the session stays registered after its refused unregister"
    );
    let draining = registration_is_draining(&rig.machine, &turn.session_id).await;

    let_the_host_answer(&rig.host);
    the_writer_is_back(&rig.realm, turn.held).await;
    let registered = register_again(&rig.machine, &turn.session_id, &turn.applies).await;
    assert!(
        registered.is_ok(),
        "the session registers once the host answers (its phase was draining after the refused unregister: {draining}); refused with: {registered:?}"
    );
    a_turn_completes(&rig.machine, &turn.session_id, "a further turn").await;
}

/// The limit. The host leaves a turn's commit in doubt while the writer goes
/// on renewing: the writer never stops and holds the token the batch
/// carries, so the batch may still land. The host answers every call again,
/// and the scope stays refused in the same process: no registration is
/// taken, however often it is asked for, while the writer holds that token.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_scope_in_doubt_under_a_writer_that_never_stopped_stays_refused() {
    let rig = rig().await;
    let turn = start_held_turn(&rig.machine).await;
    let turn = end_the_turn_with_its_commit_in_doubt(&rig, turn, true, Writer::NeverStopped).await;
    the_loop_has_handed_its_executor_back(&rig.machine, &turn.session_id).await;
    let_the_host_answer(&rig.host);

    let deadline = tokio::time::Instant::now() + STAYS_REFUSED_FOR;
    let mut asked = 0;
    while tokio::time::Instant::now() < deadline {
        let answer = tokio::time::timeout(
            STEP,
            rig.machine.ensure_session_with_executor(
                turn.session_id.clone(),
                free_executor(&turn.applies),
            ),
        )
        .await
        .expect("a registration answers");
        asked += 1;
        assert!(
            answer.is_err(),
            "registration {asked} was taken while the batch in doubt may still land"
        );
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    assert!(
        rig.realm.lease_is_live() && rig.realm.fence() == turn.held,
        "the writer never stopped: it holds the token the batch in doubt carries"
    );
    assert!(
        rig.store.refuses_runtime_until_reopen(&turn.runtime_id),
        "the realm goes on refusing the scope"
    );
    assert!(
        rig.machine.contains_session(&turn.session_id).await,
        "the session stays registered"
    );
    assert_eq!(
        turn.applies.load(Ordering::Acquire),
        1,
        "nothing ran on the refused scope"
    );
}

/// A delivery authority write for `runtime_id` that the host refuses
/// outright, applying nothing, while the writer goes on renewing: the
/// realm's memory had changed, so it refuses the runtime's scope. Returns the
/// token the refused batch carried.
async fn the_host_refuses_a_write_of(rig: &Rig, runtime_id: &LogicalRuntimeId) -> FenceToken {
    let held = rig.realm.fence();
    let landed_before = rig.host.commit_count();
    refuse_the_next_batch(&rig.host);
    let refused = rig
        .store
        .compare_and_swap_runtime_delivery_authority(
            runtime_id,
            None,
            RuntimeDeliveryAuthorityRecord::from_parts(1, br#"{"state":1}"#.to_vec()),
            None,
        )
        .await;
    assert!(refused.is_err(), "the host refuses the batch: {refused:?}");
    assert_eq!(
        rig.host.commit_count(),
        landed_before,
        "the host applied nothing of the refused batch"
    );
    assert!(
        rig.store.refuses_runtime_until_reopen(runtime_id),
        "the realm refuses the scope of the refused batch"
    );
    held
}

/// The same limit for a batch the host refused outright. The host refuses a
/// batch of the scope, applying nothing, while the writer goes on renewing:
/// the realm's memory had changed, so it refuses the scope, under the token
/// the refused batch carried. The host answers every other call, and the
/// scope stays refused in the same process: no registration of the session
/// is taken while the writer holds that token.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_scope_whose_batch_the_host_refused_under_a_writer_that_never_stopped_stays_refused() {
    let rig = rig().await;
    let session_id = SessionId::new();
    let runtime_id = LogicalRuntimeId::for_session(&session_id);
    let held = the_host_refuses_a_write_of(&rig, &runtime_id).await;

    let applies = Arc::new(AtomicUsize::new(0));
    let deadline = tokio::time::Instant::now() + STAYS_REFUSED_FOR;
    let mut asked = 0;
    while tokio::time::Instant::now() < deadline {
        let answer = tokio::time::timeout(
            STEP,
            rig.machine
                .register_session_with_executor(session_id.clone(), free_executor(&applies)),
        )
        .await
        .expect("a registration answers");
        asked += 1;
        assert!(
            answer.is_err(),
            "registration {asked} was taken under the token the refused batch carried"
        );
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    assert!(
        rig.realm.lease_is_live() && rig.realm.fence() == held,
        "the writer never stopped: it holds the token the refused batch carried"
    );
    assert!(
        rig.store.refuses_runtime_until_reopen(&runtime_id),
        "the realm goes on refusing the scope"
    );
    assert!(
        !rig.machine.contains_session(&session_id).await,
        "no registration of the session was taken"
    );
    assert_eq!(
        applies.load(Ordering::Acquire),
        0,
        "nothing ran on the refused scope"
    );
}

/// The other side of the limit above. The host refuses a batch of the scope
/// outright, applying nothing, and the realm refuses the scope. Then one
/// renew of the writer fails: the writer stops and acquires its fence again
/// under a later token, so the refused batch can never land and the host's
/// rows are the scope's state. The session's registration is taken in the
/// same process and it runs a turn.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_scope_whose_batch_the_host_refused_is_served_again_after_the_writers_next_acquire() {
    let rig = rig().await;
    let session_id = SessionId::new();
    let runtime_id = LogicalRuntimeId::for_session(&session_id);
    let held = the_host_refuses_a_write_of(&rig, &runtime_id).await;
    fail_the_next_renew(&rig.host);
    the_writer_is_back(&rig.realm, held).await;

    let applies = Arc::new(AtomicUsize::new(0));
    let registered = tokio::time::timeout(
        STEP,
        rig.machine
            .register_session_with_executor(session_id.clone(), free_executor(&applies)),
    )
    .await
    .expect("a registration answers");
    assert!(
        registered.is_ok(),
        "the session registers in the same process once the writer holds a later token than the refused batch carried: {registered:?}"
    );
    assert!(
        !rig.store.refuses_runtime_until_reopen(&runtime_id),
        "the realm serves the scope again"
    );
    a_turn_completes(&rig.machine, &session_id, "a first turn").await;
    assert_eq!(applies.load(Ordering::Acquire), 1);
}

/// A delivery authority write for `runtime_id`, sent while the host is out:
/// the batch never reaches the host, its outcome stays unknown, the writer
/// stops, and the realm refuses the runtime's scope. Returns the token the
/// writer held when the batch was sent.
async fn another_writer_is_interrupted(rig: &Rig, runtime_id: &LogicalRuntimeId) -> FenceToken {
    let held = rig.realm.fence();
    leave_the_next_batch_in_doubt(&rig.host, false, Writer::Interrupted);
    let interrupted = tokio::time::timeout(
        STEP,
        rig.store.compare_and_swap_runtime_delivery_authority(
            runtime_id,
            None,
            RuntimeDeliveryAuthorityRecord::from_parts(1, br#"{"state":1}"#.to_vec()),
            None,
        ),
    )
    .await
    .expect("the interrupted write answers");
    assert!(
        interrupted.is_err(),
        "a write the host never answered is not told as written: {interrupted:?}"
    );
    assert!(
        rig.store.refuses_runtime_until_reopen(runtime_id),
        "the realm refuses the scope of the interrupted write"
    );
    the_writer_has_stopped(&rig.realm).await;
    held
}

/// A session that is not registered, on a scope another writer of it left
/// refused: a delivery authority write the host never answered. Once the
/// host answers and the writer is back, the session's registration is taken
/// in the same process and it runs a turn.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_session_that_was_not_registered_registers_on_a_scope_the_realm_refused() {
    let rig = rig().await;
    let session_id = SessionId::new();
    let runtime_id = LogicalRuntimeId::for_session(&session_id);
    let held = another_writer_is_interrupted(&rig, &runtime_id).await;
    assert!(!rig.machine.contains_session(&session_id).await);
    let_the_host_answer(&rig.host);
    the_writer_is_back(&rig.realm, held).await;

    let applies = Arc::new(AtomicUsize::new(0));
    let registered = tokio::time::timeout(
        STEP,
        rig.machine
            .register_session_with_executor(session_id.clone(), free_executor(&applies)),
    )
    .await
    .expect("a registration answers");
    assert!(
        registered.is_ok(),
        "the session registers in the same process on a scope the realm refused: {registered:?}"
    );
    assert!(
        !rig.store.refuses_runtime_until_reopen(&runtime_id),
        "the realm serves the scope again"
    );
    a_turn_completes(&rig.machine, &session_id, "a first turn").await;
    assert_eq!(applies.load(Ordering::Acquire), 1);
}

/// A session that is registered and ready, on a scope another writer of it
/// left refused while the host was out. Once the host answers and the
/// writer is back, at most one call of the session is refused for it: after
/// that the session registers again in the same process and takes input.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_registered_session_takes_input_again_on_a_scope_another_writer_left_refused() {
    let rig = rig().await;
    let turn = start_held_turn(&rig.machine).await;
    turn.gate.release.notify_one();
    tokio::time::timeout(STEP, turn.completion.wait())
        .await
        .expect("the turn ends")
        .expect("the waiter gets the turn's outcome");

    let held = another_writer_is_interrupted(&rig, &turn.runtime_id).await;
    assert!(
        rig.machine.is_durability_ready(&turn.session_id).await,
        "the session's own registration met no failed write"
    );
    let_the_host_answer(&rig.host);
    the_writer_is_back(&rig.realm, held).await;

    // The first call after the refusal may be refused itself; no later one.
    let first = rig
        .machine
        .accept_input_with_completion(&turn.session_id, prompt("a turn on the refused scope"))
        .await;
    assert!(
        rig.machine.contains_session(&turn.session_id).await,
        "the session stays registered"
    );
    match first {
        Ok((outcome, completion)) => {
            assert!(
                matches!(outcome, crate::accept::AcceptOutcome::Accepted { .. }),
                "{outcome:?}"
            );
            tokio::time::timeout(
                STEP,
                completion
                    .expect("the prompt keeps a completion waiter")
                    .wait(),
            )
            .await
            .expect("the turn ends")
            .expect("the waiter gets the turn's outcome");
        }
        Err(_) => {
            let registered = register_again(&rig.machine, &turn.session_id, &turn.applies).await;
            assert!(
                rig.machine.contains_session(&turn.session_id).await,
                "the session stays registered whatever its registration was answered"
            );
            assert!(
                registered.is_ok(),
                "the session registers again in the same process; refused with: {registered:?}"
            );
            a_turn_completes(
                &rig.machine,
                &turn.session_id,
                "a turn after the refused one",
            )
            .await;
        }
    }
    assert!(
        !rig.store.refuses_runtime_until_reopen(&turn.runtime_id),
        "the realm serves the scope again"
    );
    assert!(rig.machine.is_durability_ready(&turn.session_id).await);
}
