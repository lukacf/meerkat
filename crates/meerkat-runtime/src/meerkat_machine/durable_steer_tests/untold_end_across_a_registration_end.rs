//! What the end of a registration leaves of a background operation's end
//! that the agent has not been told.
//!
//! An operation of an idle session ends. The runtime's own wake for it is
//! dispatched and finishes. The rig has no agent, so nothing applies the
//! end: its entry in the session's completion feed stays above the agent's
//! applied cursor. The registration then ends, and the next start over the
//! same store is read.
//!
//! - After a crash (the runtime is abandoned and writes no unregister): the
//!   store keeps the session's operations snapshot. The next start's feed
//!   holds the end's entry above the agent's applied cursor, and its
//!   registry holds the operation. The runtime's injected cursor comes back
//!   with them, so the next start is not woken a second time.
//! - After a graceful stop that requeues: the same must hold. An end the
//!   agent was not told must not leave with the registration that received
//!   it.
//!
//! Between the registration's end and the next start, the store's boot scan
//! does not list the runtime as holding recovery work: the session was
//! woken for the end, so the kept snapshot owes none.
//!
//! Each row reads its scene for an operation the session's own agent
//! started (its wake is a job-end turn) and for any other operation (its
//! wake is the ordinary detached wake).
//!
//! What these rows do not show: a model request. What the agent's boundary
//! does with the entry it finds above its cursor is not shown here.

use super::job_end_turn_killed_at_a_committed_round::dispatches;
use super::*;

use meerkat_core::lifecycle::RuntimeExecutionKind;
use meerkat_core::ops::{OperationId, OperationResult};
use meerkat_core::ops_lifecycle::{
    CompletionCursorConsumer, OperationKind, OperationSpec, OpsLifecycleRegistry,
};

/// Register a background operation in the session's registry and end it.
/// With `started_by_the_agent`, it holds the fact that the session's own
/// agent started it for the job `job-1`.
fn end_an_operation(
    registry: &crate::ops_lifecycle::RuntimeOpsLifecycleRegistry,
    session_id: &SessionId,
    started_by_the_agent: bool,
) -> OperationId {
    let id = OperationId::new();
    registry
        .register_operation(OperationSpec {
            id: id.clone(),
            kind: OperationKind::BackgroundToolOp,
            owner_session_id: session_id.clone(),
            display_name: "shell background job job-1".into(),
            source_label: "test".into(),
            operation_source: None,
            child_session_id: None,
            expect_peer_channel: false,
        })
        .expect("the operation is registered");
    registry
        .provisioning_succeeded(&id)
        .expect("the operation runs");
    if started_by_the_agent {
        registry
            .declare_operation_starter_job(&id, "job-1")
            .expect("the starter fact");
    }
    registry
        .complete_operation(
            &id,
            OperationResult {
                id: id.clone(),
                content: "exit code 0".into(),
                is_error: false,
                duration_ms: 1,
                tokens_used: 0,
            },
        )
        .expect("the operation ends");
    id
}

/// What a registration holds of an ended operation.
#[derive(Debug, PartialEq, Eq)]
struct Held {
    /// The sequence of the operation's entry in the completion feed.
    feed_entry: Option<u64>,
    agent_applied_cursor: Option<u64>,
    runtime_injected_cursor: Option<u64>,
    registry_holds_the_operation: bool,
}

async fn held(
    machine: &Arc<MeerkatMachine>,
    session_id: &SessionId,
    operation: &OperationId,
) -> Held {
    let Some(registry) = machine.ops_lifecycle_registry(session_id).await else {
        return Held {
            feed_entry: None,
            agent_applied_cursor: None,
            runtime_injected_cursor: None,
            registry_holds_the_operation: false,
        };
    };
    Held {
        feed_entry: registry.completion_feed().and_then(|feed| {
            feed.list_since(0)
                .entries
                .iter()
                .find(|entry| &entry.operation_id == operation)
                .map(|entry| entry.seq)
        }),
        agent_applied_cursor: registry
            .completion_cursor(CompletionCursorConsumer::AgentApplied)
            .ok()
            .flatten(),
        runtime_injected_cursor: registry
            .completion_cursor(CompletionCursorConsumer::RuntimeInjected)
            .ok()
            .flatten(),
        registry_holds_the_operation: registry
            .snapshot(operation)
            .is_ok_and(|snapshot| snapshot.is_some()),
    }
}

/// How the registration that received the end comes to its own end.
#[derive(Clone, Copy, Debug)]
enum RegistrationEnd {
    /// The runtime is abandoned, as when its process dies.
    Crash,
    /// A graceful stop that requeues queued inputs.
    GracefulStop,
}

/// What is read of an operation's end across the end of the registration
/// that received it.
#[derive(Debug, PartialEq, Eq)]
struct AcrossARegistrationEnd {
    /// The kinds of the dispatches the first registration's executor
    /// received: the runtime's own wake for the ended operation.
    wake_dispatched: Vec<Option<RuntimeExecutionKind>>,
    held_before_the_end: Held,
    /// Whether the store's snapshot of the session's operations came to
    /// hold the end's entry and the injected cursor before the end.
    snapshot_stored_before_the_end: bool,
    /// Once the registration has ended and before the next start: whether
    /// the store's snapshot still holds the end's entry, and whether the
    /// store's boot scan lists the runtime as holding recovery work.
    snapshot_kept_after_the_end: bool,
    listed_for_recovery_after_the_end: Option<bool>,
    held_at_the_next_start: Held,
    /// How many dispatches the next start's executor received.
    dispatched_at_the_next_start: usize,
}

async fn an_operation_ends_then(
    end: RegistrationEnd,
    started_by_the_agent: bool,
) -> AcrossARegistrationEnd {
    let store: Arc<dyn crate::store::RuntimeStore> =
        Arc::new(crate::store::InMemoryRuntimeStore::new());
    let rig = DurableSteerRig::persistent(Arc::clone(&store)).await;
    let session_id = rig.session_id.clone();
    let runtime_id = MeerkatMachine::logical_runtime_id(&session_id);

    // The operation ends; the runtime's own wake is dispatched and finishes.
    let registry = rig
        .adapter
        .ops_lifecycle_registry(&session_id)
        .await
        .expect("a registered session has its ops registry");
    let operation = end_an_operation(&registry, &session_id, started_by_the_agent);
    drop(registry);
    rig.wait_for_apply_calls(1).await;
    let wake = dispatches(&rig)
        .first()
        .and_then(|(_, inputs)| inputs.first().cloned())
        .expect("the wake carries an input");
    rig.script.step(RunnerStep::Finish);
    rig.wait_for_phase(&wake, InputLifecycleState::Consumed)
        .await;
    let snapshot_stored_before_the_end = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let stored = store
                .load_ops_lifecycle(&runtime_id)
                .await
                .ok()
                .flatten()
                .is_some_and(|snapshot| {
                    snapshot
                        .completion_entries
                        .iter()
                        .any(|entry| entry.operation_id == operation)
                        && snapshot.cursors.runtime_last_injected_seq >= 1
                });
            if stored {
                return;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .is_ok();
    let wake_dispatched = dispatches(&rig).into_iter().map(|(kind, _)| kind).collect();
    let held_before_the_end = held(&rig.adapter, &session_id, &operation).await;

    // The registration ends.
    match end {
        RegistrationEnd::Crash => std::mem::forget(rig),
        RegistrationEnd::GracefulStop => {
            let registration = rig
                .adapter
                .current_session_registration_witness(&session_id)
                .await
                .expect("the session is registered");
            let stopped = tokio::time::timeout(
                Duration::from_secs(20),
                rig.adapter
                    .unregister_session_registration_until_terminal_with_queued_inputs_if_current(
                        &registration,
                        crate::UnregisterQueuedInputs::Requeue {
                            max_age: Duration::from_mins(10),
                        },
                    ),
            )
            .await
            .expect("the stop answers");
            assert!(
                matches!(stopped, Ok(true)),
                "the graceful stop ends the registration: {stopped:?}"
            );
        }
    }

    // What the store holds once the registration has ended: the session's
    // operations snapshot with the end's entry, and whether a boot scan
    // lists the runtime as holding recovery work.
    let snapshot_kept_after_the_end = store
        .load_ops_lifecycle(&runtime_id)
        .await
        .ok()
        .flatten()
        .is_some_and(|snapshot| {
            snapshot
                .completion_entries
                .iter()
                .any(|entry| entry.operation_id == operation)
        });
    let listed_for_recovery_after_the_end = store
        .list_runtimes_with_recovery_work()
        .await
        .ok()
        .map(|listed| listed.contains(&runtime_id));

    // The next start, in a new process, over the same store.
    let next_machine = Arc::new(
        MeerkatMachine::persistent_without_blobs(Arc::clone(&store)).expect("persistent machine"),
    );
    let next =
        DurableSteerRig::with_adapter_for_session(Arc::clone(&next_machine), session_id.clone())
            .await;
    // Room for a wake the next start would dispatch.
    tokio::time::sleep(Duration::from_millis(700)).await;

    AcrossARegistrationEnd {
        wake_dispatched,
        held_before_the_end,
        snapshot_stored_before_the_end,
        snapshot_kept_after_the_end,
        listed_for_recovery_after_the_end,
        held_at_the_next_start: held(&next_machine, &session_id, &operation).await,
        dispatched_at_the_next_start: dispatches(&next).len(),
    }
}

/// What must be read across the registration's end, whichever way it ends:
/// before it and at the next start the feed holds the end's entry above the
/// agent's applied cursor, the registry holds the operation, and the next
/// start is not woken again for an end the runtime already injected. In
/// between, the store keeps the snapshot, and a boot scan does not list the
/// runtime: the session was woken for the end, so the snapshot owes no work.
fn kept(wake: RuntimeExecutionKind) -> AcrossARegistrationEnd {
    let untold = || Held {
        feed_entry: Some(1),
        agent_applied_cursor: Some(0),
        runtime_injected_cursor: Some(1),
        registry_holds_the_operation: true,
    };
    AcrossARegistrationEnd {
        wake_dispatched: vec![Some(wake)],
        held_before_the_end: untold(),
        snapshot_stored_before_the_end: true,
        snapshot_kept_after_the_end: true,
        listed_for_recovery_after_the_end: Some(false),
        held_at_the_next_start: untold(),
        dispatched_at_the_next_start: 0,
    }
}

/// CONTROL, green before and after: the registration that received the end
/// dies by a crash. The store keeps the session's operations snapshot, so
/// the next start's feed holds the end's entry above the agent's applied
/// cursor and its registry holds the operation.
#[tokio::test]
async fn an_end_the_agent_was_not_told_is_kept_across_a_crash() {
    let job = an_operation_ends_then(RegistrationEnd::Crash, true).await;
    let other = an_operation_ends_then(RegistrationEnd::Crash, false).await;
    eprintln!("an operation the agent started: {job:#?}");
    eprintln!("another operation: {other:#?}");
    assert_eq!(job, kept(RuntimeExecutionKind::ContentTurn));
    assert_eq!(other, kept(RuntimeExecutionKind::ResumePending));
}

/// The registration that received the end is stopped gracefully. The end
/// was not told, so it must be kept as a crash keeps it: the next start's
/// feed holds the end's entry above the agent's applied cursor and its
/// registry holds the operation.
///
/// RED without the cure: the unregister deletes the session's operations
/// snapshot, so the next start's feed is empty, its registry does not hold
/// the operation, and the end is told to nobody.
#[tokio::test]
async fn an_end_the_agent_was_not_told_is_kept_across_a_graceful_stop() {
    let job = an_operation_ends_then(RegistrationEnd::GracefulStop, true).await;
    let other = an_operation_ends_then(RegistrationEnd::GracefulStop, false).await;
    eprintln!("an operation the agent started: {job:#?}");
    eprintln!("another operation: {other:#?}");
    assert_eq!(job, kept(RuntimeExecutionKind::ContentTurn));
    assert_eq!(other, kept(RuntimeExecutionKind::ResumePending));
}
