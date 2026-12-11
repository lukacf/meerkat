//! An input admission whose store refused the write before the write began:
//! another writer held the database for the whole busy wait, and the store
//! answered before it wrote a row.
//!
//! The persistent driver applies an admission to the live machine first and
//! writes its rows second. A write that fails leaves the live machine ahead
//! of the store, so the session is marked as needing a reload
//! (`admission_commit`). That is the answer for a write that may have
//! reached the store in part, or whose outcome is not known. A write that
//! did not begin is neither: nothing of the batch was written, the store
//! says so as a typed fact (`RuntimeStoreError::WriteNotBegun`), and the
//! driver still holds the exact rows. It writes them again in place, at
//! most twice more; a write that still has not begun then is a failed write
//! like any other.
//!
//! The rows cover both admission write paths: inline, and the owned child
//! task a store that declares a commit outcome deadline (the SQLite store)
//! writes in.
#![allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]

use super::lost_admission_ack_tests::{
    ANSWER_BOUND, AdmissionWritePath, RELOAD_BOUND, keyed_prompt, machine_over,
    registered_with_runtime_loop,
};
use super::*;

use crate::accept::AcceptOutcome;
use crate::store::{InMemoryRuntimeStore, RuntimeStoreError};

const FIRST_TEXT: &str = "an admission whose write did not begin";
const FIRST_KEY: &str = "admission-whose-write-did-not-begin";
const NEXT_TEXT: &str = "the admission after it";
const NEXT_KEY: &str = "admission-after-it";

/// SQLite's primary result code for a database that stayed locked
/// (`SQLITE_BUSY`). Written out because these rows build without the
/// SQLite store.
const SQLITE_BUSY: i32 = 5;

/// What the SQLite backend answers when a write transaction could not begin
/// inside the busy wait.
#[track_caller]
fn busy_where_the_write_begins() -> RuntimeStoreError {
    RuntimeStoreError::SqliteOperationFailed {
        primary_code: SQLITE_BUSY,
        extended_code: SQLITE_BUSY,
        path: "runtime.sqlite".to_string(),
        operation: "BEGIN IMMEDIATE",
        caller: std::panic::Location::caller(),
        message: "database is locked".to_string(),
    }
}

/// The store's typed fact for a write that did not begin, around `refusal`.
fn write_not_begun(refusal: &RuntimeStoreError) -> RuntimeStoreError {
    RuntimeStoreError::WriteNotBegun {
        refusal: Box::new(refusal.clone()),
    }
}

/// The ids of the inputs the store holds for the session, sorted.
async fn stored_input_ids(inner: &InMemoryRuntimeStore, session_id: &SessionId) -> Vec<String> {
    let mut ids: Vec<String> = inner
        .load_input_states_strict(&LogicalRuntimeId::for_session(session_id))
        .await
        .expect("read the store's inputs")
        .into_iter()
        .map(|row| row.state.input_id.to_string())
        .collect();
    ids.sort();
    ids
}

fn sorted(ids: &[&InputId]) -> Vec<String> {
    let mut ids: Vec<String> = ids.iter().map(|id| id.to_string()).collect();
    ids.sort();
    ids
}

/// Admit `input` and answer what the admission answered.
async fn admit(
    machine: &Arc<MeerkatMachine>,
    session_id: &SessionId,
    input: crate::Input,
) -> Result<AcceptOutcome, RuntimeDriverError> {
    tokio::time::timeout(
        ANSWER_BOUND,
        machine.accept_input_with_completion(session_id, input),
    )
    .await
    .expect("the admission answers")
    .map(|(outcome, _)| outcome)
}

/// What a session shows after an admission: what the admission answered,
/// whether the session needs a reload, and what the next admission answers.
#[derive(Debug, PartialEq)]
struct AfterAdmission {
    admission: String,
    reload_required: Option<(String, String)>,
    next_admission: String,
}

/// Admit one input, then another, and say what the session showed. The
/// answers are compared as text: they carry no id.
async fn admit_then_admit_again(
    machine: &Arc<MeerkatMachine>,
    session_id: &SessionId,
) -> AfterAdmission {
    let admission = admit(machine, session_id, keyed_prompt(FIRST_TEXT, FIRST_KEY)).await;
    let reload_required = machine
        .durability_reload_required(session_id)
        .await
        .map(|required| (required.operation, required.reason));
    let next_admission = admit(machine, session_id, keyed_prompt(NEXT_TEXT, NEXT_KEY)).await;
    AfterAdmission {
        admission: format!("{:?}", admission.map(|_| "admitted")),
        reload_required,
        next_admission: format!("{:?}", next_admission.map(|_| "admitted")),
    }
}

/// A write that did not begin `refusals` times and then began is written
/// again in place: the admission is admitted, the store holds the input
/// once, the session needs no reload, and the next admission is admitted.
async fn a_write_that_did_not_begin_is_written_again(
    write_path: AdmissionWritePath,
    refusals: usize,
) {
    let inner = InMemoryRuntimeStore::new();
    let machine = machine_over(&inner, write_path);
    let session_id = registered_with_runtime_loop(&machine).await;
    let refusal = busy_where_the_write_begins();
    // The session has a runtime loop, which takes the admitted input up and
    // writes for it as soon as the admission lets the driver go. The count
    // is of the admission's own write, which is over with the attempt the
    // store takes, and not of everything the store is asked for.
    inner.count_next_atomic_input_write();
    inner.refuse_next_atomic_input_persists((0..refusals).map(|_| write_not_begun(&refusal)));

    let input = keyed_prompt(FIRST_TEXT, FIRST_KEY);
    let input_id = input.id().clone();
    let admitted = admit(&machine, &session_id, input).await;
    assert!(
        matches!(
            &admitted,
            Ok(AcceptOutcome::Accepted { input_id: admitted_id, .. }) if admitted_id == &input_id
        ),
        "{write_path:?}, {refusals} refusals: the admission is admitted once its write began: \
         {admitted:?}"
    );
    assert_eq!(
        inner.counted_atomic_input_write_attempts(),
        refusals + 1,
        "{write_path:?}: the store was asked once for each refusal and once more"
    );
    assert_eq!(
        stored_input_ids(&inner, &session_id).await,
        sorted(&[&input_id]),
        "{write_path:?}: the store holds the input once"
    );
    assert!(
        machine.is_durability_ready(&session_id).await,
        "{write_path:?}: the session needs no reload: {:?}",
        machine.durability_reload_required(&session_id).await
    );

    let next = keyed_prompt(NEXT_TEXT, NEXT_KEY);
    let next_id = next.id().clone();
    let next_admitted = admit(&machine, &session_id, next).await;
    assert!(
        matches!(
            &next_admitted,
            Ok(AcceptOutcome::Accepted { input_id: admitted_id, .. }) if admitted_id == &next_id
        ),
        "{write_path:?}: the next admission is admitted: {next_admitted:?}"
    );
    assert_eq!(
        stored_input_ids(&inner, &session_id).await,
        sorted(&[&input_id, &next_id]),
        "{write_path:?}: the store holds both inputs"
    );
}

#[tokio::test]
async fn a_write_that_did_not_begin_once_is_written_again_inline() {
    a_write_that_did_not_begin_is_written_again(AdmissionWritePath::Inline, 1).await;
}

#[tokio::test]
async fn a_write_that_did_not_begin_once_is_written_again_owned_child() {
    a_write_that_did_not_begin_is_written_again(AdmissionWritePath::OwnedChild, 1).await;
}

#[tokio::test]
async fn a_write_that_did_not_begin_twice_is_written_again_inline() {
    a_write_that_did_not_begin_is_written_again(AdmissionWritePath::Inline, 2).await;
}

#[tokio::test]
async fn a_write_that_did_not_begin_twice_is_written_again_owned_child() {
    a_write_that_did_not_begin_is_written_again(AdmissionWritePath::OwnedChild, 2).await;
}

/// The attempts are bounded. A write that did not begin three times is a
/// failed write: the session shows exactly what it shows when the store
/// answers the same backend error once without the typed fact. The store
/// was asked three times and holds nothing.
async fn a_write_that_never_begins_degrades_as_a_failed_write_does(write_path: AdmissionWritePath) {
    let refusal = busy_where_the_write_begins();

    let inner = InMemoryRuntimeStore::new();
    let machine = machine_over(&inner, write_path);
    let session_id = registered_with_runtime_loop(&machine).await;
    inner.count_next_atomic_input_write();
    inner.refuse_next_atomic_input_persists((0..3).map(|_| write_not_begun(&refusal)));
    let never_begun = admit_then_admit_again(&machine, &session_id).await;
    assert_eq!(
        inner.counted_atomic_input_write_attempts(),
        3,
        "{write_path:?}: one write and two further attempts, no more"
    );
    assert!(
        stored_input_ids(&inner, &session_id).await.is_empty(),
        "{write_path:?}: nothing was written"
    );

    let control_inner = InMemoryRuntimeStore::new();
    let control_machine = machine_over(&control_inner, write_path);
    let control_session = registered_with_runtime_loop(&control_machine).await;
    control_inner.refuse_next_atomic_input_persists([refusal.clone()]);
    let failed_write = admit_then_admit_again(&control_machine, &control_session).await;

    assert_eq!(
        never_begun.reload_required,
        Some((
            "admission_commit".to_string(),
            format!("atomic admission delta persist failed: {refusal}")
        )),
        "{write_path:?}: the session needs a reload for the failed admission write"
    );
    assert_eq!(
        never_begun, failed_write,
        "{write_path:?}: a write that never began degrades the session as a failed write does"
    );
}

#[tokio::test]
async fn a_write_that_never_begins_degrades_as_a_failed_write_does_inline() {
    a_write_that_never_begins_degrades_as_a_failed_write_does(AdmissionWritePath::Inline).await;
}

#[tokio::test]
async fn a_write_that_never_begins_degrades_as_a_failed_write_does_owned_child() {
    a_write_that_never_begins_degrades_as_a_failed_write_does(AdmissionWritePath::OwnedChild).await;
}

/// Only the typed fact is written again. A write that failed in any other
/// way may have reached the store, so the store is asked once and the
/// session degrades: the same backend error without the fact, a failed
/// write, and an internal error.
#[tokio::test]
async fn a_write_that_failed_any_other_way_is_not_written_again() {
    let failures = [
        busy_where_the_write_begins(),
        RuntimeStoreError::WriteFailed("the commit failed".to_string()),
        RuntimeStoreError::Internal("the write task ended".to_string()),
    ];
    for write_path in [AdmissionWritePath::Inline, AdmissionWritePath::OwnedChild] {
        for failure in &failures {
            let inner = InMemoryRuntimeStore::new();
            let machine = machine_over(&inner, write_path);
            let session_id = registered_with_runtime_loop(&machine).await;
            inner.count_next_atomic_input_write();
            inner.refuse_next_atomic_input_persists([failure.clone()]);

            let admitted = admit(&machine, &session_id, keyed_prompt(FIRST_TEXT, FIRST_KEY)).await;
            assert!(
                matches!(
                    admitted,
                    Err(RuntimeDriverError::RecoveryRepairBlocked { .. })
                ),
                "{write_path:?}, {failure}: the admission refuses typed: {admitted:?}"
            );
            assert_eq!(
                inner.counted_atomic_input_write_attempts(),
                1,
                "{write_path:?}, {failure}: the store was asked once"
            );
            let required = machine
                .durability_reload_required(&session_id)
                .await
                .expect("a failed admission write degrades the session");
            assert_eq!(required.operation, "admission_commit");
        }
    }
}

/// The way out of a session that a failed admission write has marked: the
/// reload of the degraded registration settles within its bound and
/// replaces the registration with a cold successor that is ready. The store
/// holds nothing of an input whose write never began, so the same input sent
/// again, under the same idempotency key, is admitted as a new input and
/// stored once.
async fn a_reload_after_a_write_that_never_began_admits_the_input_again(
    write_path: AdmissionWritePath,
) {
    let inner = InMemoryRuntimeStore::new();
    let machine = machine_over(&inner, write_path);
    let session_id = registered_with_runtime_loop(&machine).await;
    let witness = machine
        .current_session_registration_witness(&session_id)
        .await
        .expect("exact registration");
    let refusal = busy_where_the_write_begins();
    inner.refuse_next_atomic_input_persists((0..3).map(|_| write_not_begun(&refusal)));

    let refused = admit(&machine, &session_id, keyed_prompt(FIRST_TEXT, FIRST_KEY)).await;
    assert!(
        refused.is_err(),
        "{write_path:?}: an admission whose write never began is not answered as admitted: \
         {refused:?}"
    );
    let required = machine
        .durability_reload_required(&session_id)
        .await
        .expect("the row is about a session the failed write has marked");
    assert_eq!(required.operation, "admission_commit");
    // The row is about the reload, whatever the number of attempts before
    // it: refusals the driver did not ask for are dropped.
    inner.clear_atomic_input_persist_refusals();

    let disposition = tokio::time::timeout(
        RELOAD_BOUND,
        machine.recover_or_discard_reload_required_registration_if_current(&witness),
    )
    .await
    .expect("the reload settles")
    .expect("the reload runs");
    assert_eq!(
        disposition,
        ReloadRequiredRegistrationDisposition::Discarded,
        "{write_path:?}: the reload replaces the degraded registration"
    );
    assert_ne!(
        machine
            .current_session_registration_witness(&session_id)
            .await
            .expect("the cold successor is registered"),
        witness,
        "{write_path:?}: the reload publishes a distinct successor"
    );
    assert!(
        machine.is_durability_ready(&session_id).await,
        "{write_path:?}: the cold install is ready"
    );
    assert!(
        stored_input_ids(&inner, &session_id).await.is_empty(),
        "{write_path:?}: the store holds nothing of the input"
    );

    let again = keyed_prompt(FIRST_TEXT, FIRST_KEY);
    let again_id = again.id().clone();
    let resubmitted = admit(&machine, &session_id, again).await;
    assert!(
        matches!(
            &resubmitted,
            Ok(AcceptOutcome::Accepted { input_id, .. }) if input_id == &again_id
        ),
        "{write_path:?}: the input sent again is admitted as a new input: {resubmitted:?}"
    );
    assert_eq!(
        stored_input_ids(&inner, &session_id).await,
        sorted(&[&again_id]),
        "{write_path:?}: the store holds the input once"
    );
}

#[tokio::test]
async fn a_reload_after_a_write_that_never_began_admits_the_input_again_inline() {
    a_reload_after_a_write_that_never_began_admits_the_input_again(AdmissionWritePath::Inline)
        .await;
}

#[tokio::test]
async fn a_reload_after_a_write_that_never_began_admits_the_input_again_owned_child() {
    a_reload_after_a_write_that_never_began_admits_the_input_again(AdmissionWritePath::OwnedChild)
        .await;
}
