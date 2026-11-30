//! A retire whose later step fails still sends what it made owed.
//!
//! The retire's durable step turns every marked record into an owed answer.
//! The steps after it (the session's own commit, an archive's handoffs and
//! post-commit obligation, the removal of a recovered registration, the
//! publication of the inputs it ended) can fail, and the first such failure
//! is the retire's answer. The retirement stands all the same, so what it
//! made owed is sent before that answer is returned.
//!
//! The row retires a registration that stands in the process, under an
//! archive lease. A retire that archives a session with no registration in
//! the process runs on one the archive loaded from the store, and removes
//! it again before the pass when no step failed: the pass then finds no
//! registration and sends nothing, and that registration holds no peer
//! record. That is stated from the source alone, and the `unanswered_ends`
//! module lists it.

use super::session_ends::{interrupted_after_a_committed_round, record_left};
use super::*;

/// Fails the archive's post-commit obligation: a step of the retire that
/// comes after its durable step.
struct FailingArchiveHook;

#[async_trait::async_trait]
impl crate::meerkat_machine::MachineSessionArchivePostCommitHook for FailingArchiveHook {
    async fn after_runtime_retire_commit(
        &self,
    ) -> Result<(), crate::traits::RuntimeControlPlaneError> {
        Err(crate::traits::RuntimeControlPlaneError::Internal(
            "the archive's post-commit obligation failed".to_string(),
        ))
    }
}

/// AN INTERRUPT, THEN A RETIRE THAT FAILS AFTER ITS DURABLE STEP. The record
/// stands, marked. The session is retired under an archive lease whose
/// post-commit obligation fails: the retire answers that failure, and the
/// marked record, which the retire made the owed unfinished answer, is sent
/// all the same, once, to the peer the input came from.
#[tokio::test]
async fn an_interrupted_input_is_answered_once_by_a_retire_whose_later_step_fails() {
    for kind in [Kind::Request, Kind::Message] {
        let (machine, session_id, handle, runtime, authority, interaction, sender) =
            interrupted_after_a_committed_round(kind).await;
        let lease = machine
            .prepare_session_archive_lease(&session_id)
            .await
            .expect("prepare the archive lease")
            .expect("the registered session has an archive lease");
        let retired = tokio::time::timeout(
            BOUND,
            machine.retire_session_with_archive_lease_and_post_commit_hook_before(
                lease,
                Arc::new(FailingArchiveHook),
                meerkat_core::time_compat::Instant::now()
                    + meerkat_core::time_compat::Duration::from_secs(30),
            ),
        )
        .await
        .expect("the retire returns");
        assert!(
            matches!(
                &retired,
                Err(crate::traits::RuntimeControlPlaneError::Internal(reason))
                    if reason.contains("post-commit obligation failed")
            ),
            "{kind:?}: the failed step is the retire's answer: {retired:?}"
        );
        assert_eq!(
            (
                runtime.sent(),
                handle.end_answer_owed(interaction),
                is_marked(&authority, interaction),
                record_left(&handle, kind, interaction),
            ),
            (
                vec![(interaction, sender, PeerInputEndOutcome::EndedUnfinished)],
                None,
                false,
                false,
            ),
            "{kind:?} at the failed retire: (answers sent, still owed, marked, the record left)"
        );
    }
}
