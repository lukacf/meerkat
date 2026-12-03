#![allow(clippy::expect_used)]

use meerkat_jobs::machines::detached_job::{
    DetachedJobInput, DetachedJobMachineAuthority, DetachedJobMachineMutator,
    DetachedJobMachineTransitionError, DetachedJobPhase,
};

fn submitted() -> DetachedJobMachineAuthority {
    let mut authority = DetachedJobMachineAuthority::new();
    DetachedJobMachineMutator::apply(
        &mut authority,
        DetachedJobInput::Submit {
            job_id: "job-1".into(),
            restart_class: meerkat_jobs::machines::detached_job::DetachedJobRestartClass::Adoptable,
        },
    )
    .expect("submit");
    authority
}

fn claim(authority: &mut DetachedJobMachineAuthority, attempt: &str, now: u64) {
    DetachedJobMachineMutator::apply(
        authority,
        DetachedJobInput::ClaimAttempt {
            attempt_id: attempt.into(),
            worker_id: format!("worker-{attempt}"),
            claimed_at_ms: now,
            lease_expires_at_ms: now + 100,
            runner_handle: format!("runner-{attempt}"),
        },
    )
    .expect("claim");
}

#[test]
fn recovery_is_identity_preserving_and_only_claim_mints_attempt_and_fence() {
    let mut authority = submitted();
    claim(&mut authority, "attempt-1", 1);
    let before_reopen = authority.state().clone();

    let reopened =
        DetachedJobMachineAuthority::recover_from_state(before_reopen.clone()).expect("recover");
    assert_eq!(reopened.state(), &before_reopen);

    let mut reopened = reopened;
    DetachedJobMachineMutator::apply(
        &mut reopened,
        DetachedJobInput::LeaseExpired {
            attempt_id: "attempt-1".into(),
            fence: 1,
            observed_at_ms: 102,
        },
    )
    .expect("lease expiry");
    assert_eq!(reopened.state().attempt_count, 1);
    assert_eq!(reopened.state().current_fence, 1);

    DetachedJobMachineMutator::apply(
        &mut reopened,
        DetachedJobInput::ScheduleRetry {
            retry_due_at_ms: 110,
        },
    )
    .expect("schedule retry");
    assert_eq!(reopened.state().attempt_count, 1);
    assert_eq!(reopened.state().current_fence, 1);

    claim(&mut reopened, "attempt-2", 110);
    assert_eq!(reopened.state().attempt_count, 2);
    assert_eq!(reopened.state().current_fence, 2);
}

#[test]
fn waiting_external_writes_preserve_the_waiting_phase() {
    let mut authority = submitted();
    claim(&mut authority, "attempt-1", 1);
    DetachedJobMachineMutator::apply(
        &mut authority,
        DetachedJobInput::WaitExternal {
            attempt_id: "attempt-1".into(),
            fence: 1,
            observed_at_ms: 55,
        },
    )
    .expect("wait");

    for input in [
        DetachedJobInput::RenewLease {
            attempt_id: "attempt-1".into(),
            fence: 1,
            heartbeat_at_ms: 50,
            lease_expires_at_ms: 150,
        },
        DetachedJobInput::ReportProgress {
            attempt_id: "attempt-1".into(),
            fence: 1,
            cursor: 1,
            observed_at_ms: 60,
        },
        DetachedJobInput::RecordCheckpoint {
            attempt_id: "attempt-1".into(),
            fence: 1,
            checkpoint_ref: "checkpoint:1".into(),
            observed_at_ms: 60,
        },
    ] {
        DetachedJobMachineMutator::apply(&mut authority, input).expect("waiting write");
        assert_eq!(
            authority.state().lifecycle_phase,
            DetachedJobPhase::WaitingExternal
        );
    }
}

#[test]
fn requested_cancellation_makes_complete_and_fail_inadmissible() {
    for phase in [DetachedJobPhase::Running, DetachedJobPhase::WaitingExternal] {
        let mut authority = submitted();
        claim(&mut authority, "attempt-1", 1);
        if phase == DetachedJobPhase::WaitingExternal {
            DetachedJobMachineMutator::apply(
                &mut authority,
                DetachedJobInput::WaitExternal {
                    attempt_id: "attempt-1".into(),
                    fence: 1,
                    observed_at_ms: 25,
                },
            )
            .expect("enter waiting external");
        }
        DetachedJobMachineMutator::apply(&mut authority, DetachedJobInput::RequestCancel {})
            .expect("request cancel");
        DetachedJobMachineMutator::apply(
            &mut authority,
            DetachedJobInput::RenewLease {
                attempt_id: "attempt-1".into(),
                fence: 1,
                heartbeat_at_ms: 50,
                lease_expires_at_ms: 200,
            },
        )
        .expect("renewal remains admissible so heartbeat can observe durable cancellation");
        let cancel_requested = authority.state().clone();
        assert_eq!(cancel_requested.heartbeat_at_ms, Some(50));
        assert_eq!(cancel_requested.lease_expires_at_ms, Some(200));

        for input in [
            DetachedJobInput::CompleteAttempt {
                attempt_id: "attempt-1".into(),
                fence: 1,
                completed_at_ms: 50,
            },
            DetachedJobInput::FailAttempt {
                attempt_id: "attempt-1".into(),
                fence: 1,
                failed_at_ms: 50,
            },
        ] {
            DetachedJobMachineMutator::apply(&mut authority, input)
                .expect_err("complete/fail cannot overtake committed cancellation intent");
            assert_eq!(authority.state(), &cancel_requested);
            assert_eq!(authority.state().lifecycle_phase, phase);
            assert!(authority.state().cancel_requested);
        }
    }
}

#[test]
fn checkpoint_and_wait_transitions_reject_observations_after_the_committed_lease() {
    let mut authority = submitted();
    claim(&mut authority, "attempt-1", 1);

    DetachedJobMachineMutator::apply(
        &mut authority,
        DetachedJobInput::RecordCheckpoint {
            attempt_id: "attempt-1".into(),
            fence: 1,
            checkpoint_ref: "checkpoint:late".into(),
            observed_at_ms: 102,
        },
    )
    .expect_err("checkpoint after the committed lease must be rejected");
    DetachedJobMachineMutator::apply(
        &mut authority,
        DetachedJobInput::WaitExternal {
            attempt_id: "attempt-1".into(),
            fence: 1,
            observed_at_ms: 102,
        },
    )
    .expect_err("external wait after the committed lease must be rejected");
    assert_eq!(authority.state().lifecycle_phase, DetachedJobPhase::Running);
}

#[test]
fn lease_renewal_is_monotonic_and_replayed_older_renewals_are_rejected() {
    let mut authority = submitted();
    claim(&mut authority, "attempt-1", 1);
    DetachedJobMachineMutator::apply(
        &mut authority,
        DetachedJobInput::RenewLease {
            attempt_id: "attempt-1".into(),
            fence: 1,
            heartbeat_at_ms: 50,
            lease_expires_at_ms: 200,
        },
    )
    .expect("first renewal");

    for input in [
        DetachedJobInput::RenewLease {
            attempt_id: "attempt-1".into(),
            fence: 1,
            heartbeat_at_ms: 40,
            lease_expires_at_ms: 250,
        },
        DetachedJobInput::RenewLease {
            attempt_id: "attempt-1".into(),
            fence: 1,
            heartbeat_at_ms: 60,
            lease_expires_at_ms: 150,
        },
    ] {
        DetachedJobMachineMutator::apply(&mut authority, input)
            .expect_err("heartbeat and lease expiry must never regress");
    }
    assert_eq!(authority.state().heartbeat_at_ms, Some(50));
    assert_eq!(authority.state().lease_expires_at_ms, Some(200));
}

#[test]
fn checkpoint_resumable_loss_cannot_schedule_a_retry_without_a_committed_checkpoint() {
    let mut authority = DetachedJobMachineAuthority::new();
    DetachedJobMachineMutator::apply(
        &mut authority,
        DetachedJobInput::Submit {
            job_id: "job-checkpoint".into(),
            restart_class:
                meerkat_jobs::machines::detached_job::DetachedJobRestartClass::CheckpointResumable,
        },
    )
    .expect("submit");
    claim(&mut authority, "attempt-1", 1);
    DetachedJobMachineMutator::apply(
        &mut authority,
        DetachedJobInput::LeaseExpired {
            attempt_id: "attempt-1".into(),
            fence: 1,
            observed_at_ms: 102,
        },
    )
    .expect("lease expiry");

    DetachedJobMachineMutator::apply(
        &mut authority,
        DetachedJobInput::ScheduleRetry {
            retry_due_at_ms: 110,
        },
    )
    .expect_err("checkpoint-resumable retry requires committed resume identity");
    assert_eq!(
        authority.state().lifecycle_phase,
        DetachedJobPhase::LossObserved
    );
    assert_eq!(authority.state().current_fence, 1);
}

#[test]
fn recovery_refuses_a_notification_sequenced_at_or_after_the_terminal_delivery() {
    let mut authority = submitted();
    claim(&mut authority, "attempt-1", 1);
    // A notification may carry the terminal delivery's own id: the two
    // `MarkDeliveryApplied` arms are told apart by sequence alone.
    DetachedJobMachineMutator::apply(
        &mut authority,
        DetachedJobInput::EmitNotification {
            attempt_id: "attempt-1".into(),
            fence: 1,
            notification_id: "terminal".into(),
            idempotency_key: "terminal:named".into(),
            runtime_delivery_id: "job-1:notification:terminal".into(),
            observed_at_ms: 2,
        },
    )
    .expect("emit");
    DetachedJobMachineMutator::apply(
        &mut authority,
        DetachedJobInput::CompleteAttempt {
            attempt_id: "attempt-1".into(),
            fence: 1,
            completed_at_ms: 3,
        },
    )
    .expect("complete");
    let committed = authority.state().clone();
    assert_eq!(committed.notification_sequences.get("terminal"), Some(&1));
    assert_eq!(committed.terminal_delivery_sequence, 2);
    DetachedJobMachineAuthority::recover_from_state(committed.clone())
        .expect("a committed terminal state recovers");

    let terminal_sequence = committed.terminal_delivery_sequence;
    for (position, sequence) in [("at", terminal_sequence), ("after", terminal_sequence + 1)] {
        let mut reordered = committed.clone();
        reordered
            .notification_sequences
            .insert("terminal".into(), sequence);
        let refused = DetachedJobMachineAuthority::recover_from_state(reordered).map(|_| ());
        assert!(
            matches!(
                refused,
                Err(
                    DetachedJobMachineTransitionError::RecoveredStateInvariantRejected {
                        invariant: "terminal_delivery_follows_every_notification",
                        ..
                    }
                )
            ),
            "a notification {position} the terminal delivery's sequence must be refused: \
             {refused:?}"
        );
    }
}

/// A cancel requested because the job's origin session was archived records
/// that cause with the request, where it ends the job at once and where an
/// attempt must first acknowledge it. A caller's own cancel records none.
#[test]
fn a_cancel_for_an_archived_origin_records_its_cause_and_a_plain_cancel_records_none() {
    use meerkat_jobs::machines::detached_job::DetachedJobCancelCause;

    let mut queued = submitted();
    DetachedJobMachineMutator::apply(
        &mut queued,
        DetachedJobInput::RequestCancelForArchivedOrigin,
    )
    .expect("a queued job's cancel for an archived origin");
    assert_eq!(queued.state().lifecycle_phase, DetachedJobPhase::Cancelled);
    assert!(queued.state().cancel_requested);
    assert_eq!(
        queued.state().cancel_cause,
        Some(DetachedJobCancelCause::OriginSessionArchived),
        "a queued job ended for its archived origin holds no cause"
    );

    let mut running = submitted();
    claim(&mut running, "attempt-1", 1);
    DetachedJobMachineMutator::apply(
        &mut running,
        DetachedJobInput::RequestCancelForArchivedOrigin,
    )
    .expect("a running job's cancel for an archived origin");
    assert_eq!(running.state().lifecycle_phase, DetachedJobPhase::Running);
    assert!(running.state().cancel_requested);
    assert_eq!(
        running.state().cancel_cause,
        Some(DetachedJobCancelCause::OriginSessionArchived),
        "a running job asked to end for its archived origin holds no cause"
    );
    DetachedJobMachineMutator::apply(
        &mut running,
        DetachedJobInput::AcknowledgeCancel {
            attempt_id: "attempt-1".into(),
            fence: 1,
            acknowledged_at_ms: 50,
        },
    )
    .expect("the attempt acknowledges the cancel");
    assert_eq!(running.state().lifecycle_phase, DetachedJobPhase::Cancelled);
    assert_eq!(
        running.state().cancel_cause,
        Some(DetachedJobCancelCause::OriginSessionArchived),
        "the acknowledged cancel lost its cause"
    );

    let mut plain_queued = submitted();
    DetachedJobMachineMutator::apply(&mut plain_queued, DetachedJobInput::RequestCancel {})
        .expect("a queued job's plain cancel");
    assert_eq!(
        plain_queued.state().lifecycle_phase,
        DetachedJobPhase::Cancelled
    );
    assert_eq!(
        plain_queued.state().cancel_cause,
        None,
        "a caller's cancel of a queued job was given a cause"
    );

    let mut plain_running = submitted();
    claim(&mut plain_running, "attempt-1", 1);
    DetachedJobMachineMutator::apply(&mut plain_running, DetachedJobInput::RequestCancel {})
        .expect("a running job's plain cancel");
    assert!(plain_running.state().cancel_requested);
    assert_eq!(
        plain_running.state().cancel_cause,
        None,
        "a caller's cancel of a running job was given a cause"
    );
}

/// The request that first asks for the cancel decides the recorded cause:
/// a later request of the other kind is answered as already requested and
/// changes nothing.
#[test]
fn the_first_cancel_request_decides_the_recorded_cause() {
    use meerkat_jobs::machines::detached_job::DetachedJobCancelCause;

    let mut caller_first = submitted();
    claim(&mut caller_first, "attempt-1", 1);
    DetachedJobMachineMutator::apply(&mut caller_first, DetachedJobInput::RequestCancel {})
        .expect("the caller's cancel");
    let after_caller = caller_first.state().clone();
    DetachedJobMachineMutator::apply(
        &mut caller_first,
        DetachedJobInput::RequestCancelForArchivedOrigin,
    )
    .expect("the archive's request of an already requested cancel");
    assert_eq!(
        caller_first.state(),
        &after_caller,
        "a later request for an archived origin changed a caller's cancel"
    );
    assert_eq!(caller_first.state().cancel_cause, None);

    let mut archive_first = submitted();
    claim(&mut archive_first, "attempt-1", 1);
    DetachedJobMachineMutator::apply(
        &mut archive_first,
        DetachedJobInput::RequestCancelForArchivedOrigin,
    )
    .expect("the archive's request");
    let after_archive = archive_first.state().clone();
    DetachedJobMachineMutator::apply(&mut archive_first, DetachedJobInput::RequestCancel {})
        .expect("a caller's request of an already requested cancel");
    assert_eq!(
        archive_first.state(),
        &after_archive,
        "a caller's later cancel changed the recorded cause"
    );
    assert_eq!(
        archive_first.state().cancel_cause,
        Some(DetachedJobCancelCause::OriginSessionArchived)
    );
}

/// A queued job held for capacity that is ended for its archived origin
/// leaves the queue as a caller's cancel leaves it: the hold is given up
/// with the phase, and the cause is recorded.
#[test]
fn a_held_queued_job_ended_for_its_archived_origin_gives_up_its_hold() {
    use meerkat_jobs::machines::detached_job::{DetachedJobCancelCause, DetachedJobCapacityWait};

    let mut held = submitted();
    DetachedJobMachineMutator::apply(
        &mut held,
        DetachedJobInput::HoldForCapacity {
            scope: DetachedJobCapacityWait::Session,
        },
    )
    .expect("the queue holds the job");
    assert_eq!(held.state().capacity_wait, DetachedJobCapacityWait::Session);
    DetachedJobMachineMutator::apply(&mut held, DetachedJobInput::RequestCancelForArchivedOrigin)
        .expect("a held job's cancel for an archived origin");
    assert_eq!(held.state().lifecycle_phase, DetachedJobPhase::Cancelled);
    assert_eq!(
        held.state().capacity_wait,
        DetachedJobCapacityWait::NotWaiting,
        "a job that left the queue still waits for capacity"
    );
    assert_eq!(
        held.state().cancel_cause,
        Some(DetachedJobCancelCause::OriginSessionArchived)
    );
}

/// A record an earlier build could leave: a lost job whose cancel was
/// requested and that was given a retry all the same. The machine no longer
/// takes that step, so the record is rebuilt from the lost job's state.
fn retry_scheduled_despite_a_cancel_request(
    lost: &DetachedJobMachineAuthority,
) -> DetachedJobMachineAuthority {
    let mut state = lost.state().clone();
    assert_eq!(state.lifecycle_phase, DetachedJobPhase::LossObserved);
    assert!(state.cancel_requested);
    state.lifecycle_phase = DetachedJobPhase::RetryScheduled;
    state.retry_due_at_ms = Some(110);
    DetachedJobMachineAuthority::recover_from_state(state)
        .expect("an earlier build's record recovers")
}

/// A cancel request stands until the job ends: a lost job whose cancel was
/// requested is refused a retry, and the refusal changes nothing. The plain
/// cancel request then ends it. A lost job with no cancel request is given
/// its retry as before.
#[test]
fn a_lost_job_whose_cancel_was_requested_is_refused_a_retry() {
    let lose = |authority: &mut DetachedJobMachineAuthority| {
        DetachedJobMachineMutator::apply(
            authority,
            DetachedJobInput::LeaseExpired {
                attempt_id: "attempt-1".into(),
                fence: 1,
                observed_at_ms: 102,
            },
        )
        .expect("the lease expires");
    };

    let mut asked = submitted();
    claim(&mut asked, "attempt-1", 1);
    DetachedJobMachineMutator::apply(&mut asked, DetachedJobInput::RequestCancel {})
        .expect("the cancel request");
    lose(&mut asked);
    let lost = asked.state().clone();
    DetachedJobMachineMutator::apply(
        &mut asked,
        DetachedJobInput::ScheduleRetry {
            retry_due_at_ms: 110,
        },
    )
    .expect_err("a job whose cancel was requested is not retried");
    assert_eq!(asked.state(), &lost, "a refused retry changed the job");
    DetachedJobMachineMutator::apply(&mut asked, DetachedJobInput::RequestCancel {})
        .expect("the request ends the lost job");
    assert_eq!(asked.state().lifecycle_phase, DetachedJobPhase::Cancelled);

    let mut unasked = submitted();
    claim(&mut unasked, "attempt-1", 1);
    lose(&mut unasked);
    DetachedJobMachineMutator::apply(
        &mut unasked,
        DetachedJobInput::ScheduleRetry {
            retry_due_at_ms: 110,
        },
    )
    .expect("a lost job with no cancel request is given its retry");
    assert_eq!(
        unasked.state().lifecycle_phase,
        DetachedJobPhase::RetryScheduled
    );
}

/// That a job whose cancel was requested ends as cancelled is the
/// machine's own fact, not the order of its callers: once its worker is
/// lost it is not classified as a lost worker and not marked as needing
/// attention, and neither refusal changes it. Its cancel request ends it.
/// A lost job with no cancel request is classified and marked as before.
#[test]
fn a_lost_job_whose_cancel_was_requested_ends_only_as_cancelled() {
    let lost_job = |cancel_requested: bool| {
        let mut authority = DetachedJobMachineAuthority::new();
        DetachedJobMachineMutator::apply(
            &mut authority,
            DetachedJobInput::Submit {
                job_id: "job-1".into(),
                restart_class:
                    meerkat_jobs::machines::detached_job::DetachedJobRestartClass::NonResumable,
            },
        )
        .expect("submit");
        claim(&mut authority, "attempt-1", 1);
        if cancel_requested {
            DetachedJobMachineMutator::apply(&mut authority, DetachedJobInput::RequestCancel {})
                .expect("the cancel request");
        }
        DetachedJobMachineMutator::apply(
            &mut authority,
            DetachedJobInput::LeaseExpired {
                attempt_id: "attempt-1".into(),
                fence: 1,
                observed_at_ms: 102,
            },
        )
        .expect("the lease expires");
        authority
    };

    let mut asked = lost_job(true);
    let lost = asked.state().clone();
    let mut refused = Vec::new();
    for (name, input) in [
        (
            "ClassifyWorkerLoss",
            DetachedJobInput::ClassifyWorkerLoss {
                observed_at_ms: 103,
            },
        ),
        (
            "MarkNeedsAttention",
            DetachedJobInput::MarkNeedsAttention {
                observed_at_ms: 103,
            },
        ),
    ] {
        let mut probe = DetachedJobMachineAuthority::recover_from_state(lost.clone())
            .expect("the lost job recovers");
        let answer = DetachedJobMachineMutator::apply(&mut probe, input);
        refused.push((
            name,
            answer.is_err(),
            probe.state().lifecycle_phase,
            probe.state() == &lost,
        ));
    }
    assert_eq!(
        refused,
        vec![
            (
                "ClassifyWorkerLoss",
                true,
                DetachedJobPhase::LossObserved,
                true
            ),
            (
                "MarkNeedsAttention",
                true,
                DetachedJobPhase::LossObserved,
                true
            ),
        ],
        "a lost job whose cancel was requested is refused both, unchanged (input, refused, \
         phase, state unchanged)"
    );
    DetachedJobMachineMutator::apply(&mut asked, DetachedJobInput::RequestCancel {})
        .expect("the request ends the lost job");
    assert_eq!(asked.state().lifecycle_phase, DetachedJobPhase::Cancelled);

    let mut classified = lost_job(false);
    DetachedJobMachineMutator::apply(
        &mut classified,
        DetachedJobInput::ClassifyWorkerLoss {
            observed_at_ms: 103,
        },
    )
    .expect("a lost job with no cancel request is classified");
    assert_eq!(
        classified.state().lifecycle_phase,
        DetachedJobPhase::WorkerLost
    );
    let mut marked = lost_job(false);
    DetachedJobMachineMutator::apply(
        &mut marked,
        DetachedJobInput::MarkNeedsAttention {
            observed_at_ms: 103,
        },
    )
    .expect("a lost job with no cancel request is marked");
    assert_eq!(
        marked.state().lifecycle_phase,
        DetachedJobPhase::NeedsAttention
    );
}

/// A claim starts an attempt with the record's cancel request cleared, and
/// the cause goes with the request it named: after the claim no record
/// holds a cause without a cancel request.
#[test]
fn a_claim_that_clears_the_cancel_request_clears_its_cause() {
    let mut authority = submitted();
    claim(&mut authority, "attempt-1", 1);
    DetachedJobMachineMutator::apply(
        &mut authority,
        DetachedJobInput::RequestCancelForArchivedOrigin,
    )
    .expect("the archive's request");
    assert!(authority.state().cancel_cause.is_some());
    DetachedJobMachineMutator::apply(
        &mut authority,
        DetachedJobInput::LeaseExpired {
            attempt_id: "attempt-1".into(),
            fence: 1,
            observed_at_ms: 102,
        },
    )
    .expect("the lease expires");
    let mut authority = retry_scheduled_despite_a_cancel_request(&authority);
    claim(&mut authority, "attempt-2", 110);
    assert!(
        authority.state().cancel_requested || authority.state().cancel_cause.is_none(),
        "a record holds a cancel cause without a cancel request"
    );
}

/// The other order where the later request ends the job at once: the job
/// is asked to end for its archived origin while it runs, its worker is
/// lost, and a caller's plain cancel then ends it, from the observed loss or
/// from a scheduled retry. It ends as cancelled and keeps the cause.
#[test]
fn the_archives_earlier_cause_is_kept_when_a_callers_cancel_ends_the_lost_job() {
    use meerkat_jobs::machines::detached_job::DetachedJobCancelCause;

    for through_retry in [false, true] {
        let mut authority = submitted();
        claim(&mut authority, "attempt-1", 1);
        DetachedJobMachineMutator::apply(
            &mut authority,
            DetachedJobInput::RequestCancelForArchivedOrigin,
        )
        .expect("the archive's request");
        DetachedJobMachineMutator::apply(
            &mut authority,
            DetachedJobInput::LeaseExpired {
                attempt_id: "attempt-1".into(),
                fence: 1,
                observed_at_ms: 102,
            },
        )
        .expect("the lease expires");
        if through_retry {
            authority = retry_scheduled_despite_a_cancel_request(&authority);
        }
        DetachedJobMachineMutator::apply(&mut authority, DetachedJobInput::RequestCancel {})
            .expect("the caller's cancel ends the lost job");
        assert_eq!(
            authority.state().lifecycle_phase,
            DetachedJobPhase::Cancelled,
            "through a retry: {through_retry}"
        );
        assert_eq!(
            authority.state().cancel_cause,
            Some(DetachedJobCancelCause::OriginSessionArchived),
            "through a retry: {through_retry}: the caller's later cancel dropped the cause"
        );
    }
}

/// The first request decides the cause also where the later request ends
/// the job at once. A caller cancels a running job, its worker is lost, and
/// the job is then ended for its archived origin, from the observed loss or
/// from a scheduled retry: the job ends as cancelled and keeps no cause.
#[test]
fn a_callers_earlier_cancel_keeps_no_cause_when_the_archive_ends_the_lost_job() {
    for through_retry in [false, true] {
        let mut authority = submitted();
        claim(&mut authority, "attempt-1", 1);
        DetachedJobMachineMutator::apply(&mut authority, DetachedJobInput::RequestCancel {})
            .expect("the caller's cancel");
        DetachedJobMachineMutator::apply(
            &mut authority,
            DetachedJobInput::LeaseExpired {
                attempt_id: "attempt-1".into(),
                fence: 1,
                observed_at_ms: 102,
            },
        )
        .expect("the lease expires");
        if through_retry {
            authority = retry_scheduled_despite_a_cancel_request(&authority);
        }
        assert!(authority.state().cancel_requested);
        DetachedJobMachineMutator::apply(
            &mut authority,
            DetachedJobInput::RequestCancelForArchivedOrigin,
        )
        .expect("the archive's request ends the lost job");
        assert_eq!(
            authority.state().lifecycle_phase,
            DetachedJobPhase::Cancelled,
            "through a retry: {through_retry}"
        );
        assert_eq!(
            authority.state().cancel_cause,
            None,
            "through a retry: {through_retry}: the archive's later request replaced the \
             caller's earlier cancel"
        );
    }
}

fn ended() -> DetachedJobMachineAuthority {
    let mut authority = submitted();
    claim(&mut authority, "attempt-1", 1);
    DetachedJobMachineMutator::apply(
        &mut authority,
        DetachedJobInput::CompleteAttempt {
            attempt_id: "attempt-1".into(),
            fence: 1,
            completed_at_ms: 2,
        },
    )
    .expect("complete");
    authority
}

/// The two facts of a job's end that outlive the session registration that
/// told it. Neither can be recorded before the job has ended. The host event
/// is recorded once: the first claim answers that it recorded it, every later
/// claim that it was recorded before. The take by a completed run is recorded
/// once and stays.
#[test]
fn the_end_host_event_is_recorded_once_and_only_for_an_ended_job() {
    use meerkat_jobs::machines::detached_job::{DetachedJobEffect, DetachedJobEndHostEvent};

    let mut running = submitted();
    claim(&mut running, "attempt-1", 1);
    assert!(
        DetachedJobMachineMutator::apply(&mut running, DetachedJobInput::RecordEndHostEventEmitted)
            .is_err(),
        "a job that has not ended has no end whose event could be emitted"
    );
    assert!(
        DetachedJobMachineMutator::apply(
            &mut running,
            DetachedJobInput::RecordEndTakenByCompletedRun
        )
        .is_err(),
        "a job that has not ended has no end a run could take"
    );

    let mut authority = ended();
    assert_eq!(
        authority.state().end_host_event,
        DetachedJobEndHostEvent::NotEmitted
    );
    assert!(!authority.state().end_taken_by_completed_run);

    let first = DetachedJobMachineMutator::apply(
        &mut authority,
        DetachedJobInput::RecordEndHostEventEmitted,
    )
    .expect("the first claim");
    assert_eq!(first.effects(), &[DetachedJobEffect::EndHostEventRecorded]);
    assert_eq!(
        authority.state().end_host_event,
        DetachedJobEndHostEvent::Emitted
    );
    let again = DetachedJobMachineMutator::apply(
        &mut authority,
        DetachedJobInput::RecordEndHostEventEmitted,
    )
    .expect("a later claim");
    assert_eq!(
        again.effects(),
        &[DetachedJobEffect::EndHostEventRecordedBefore],
        "a second claim of one end's host event was answered as the first"
    );

    for _ in 0..2 {
        let taken = DetachedJobMachineMutator::apply(
            &mut authority,
            DetachedJobInput::RecordEndTakenByCompletedRun,
        )
        .expect("the take is recorded");
        assert_eq!(
            taken.effects(),
            &[DetachedJobEffect::EndTakenByCompletedRunRecorded]
        );
        assert!(authority.state().end_taken_by_completed_run);
    }
    assert_eq!(
        authority.state().end_host_event,
        DetachedJobEndHostEvent::Emitted,
        "recording the take moved the host event fact"
    );
}

/// A record written before the fact existed reads as untracked. Its claim
/// answers that nothing is known and leaves it so: no event is emitted on a
/// guess. An attempt claimed now makes the job's end tracked, whichever
/// release submitted the job.
#[test]
fn an_untracked_record_answers_untracked_until_an_attempt_is_claimed_now() {
    use meerkat_jobs::machines::detached_job::{DetachedJobEffect, DetachedJobEndHostEvent};

    let mut earlier = ended().state().clone();
    earlier.end_host_event = DetachedJobEndHostEvent::Untracked;
    let mut authority = DetachedJobMachineAuthority::recover_from_state(earlier)
        .expect("recover an earlier record");
    let answer = DetachedJobMachineMutator::apply(
        &mut authority,
        DetachedJobInput::RecordEndHostEventEmitted,
    )
    .expect("the claim is answered");
    assert_eq!(
        answer.effects(),
        &[DetachedJobEffect::EndHostEventUntracked]
    );
    assert_eq!(
        authority.state().end_host_event,
        DetachedJobEndHostEvent::Untracked,
        "a claim turned an untracked record into a known one"
    );

    let mut queued = submitted().state().clone();
    queued.end_host_event = DetachedJobEndHostEvent::Untracked;
    let mut authority =
        DetachedJobMachineAuthority::recover_from_state(queued).expect("recover an earlier record");
    claim(&mut authority, "attempt-1", 1);
    assert_eq!(
        authority.state().end_host_event,
        DetachedJobEndHostEvent::NotEmitted,
        "an attempt claimed now left the job's end untracked"
    );
}

/// An end that this machine commits is tracked, whichever release claimed
/// the job. A record that a release without the fact wrote reads as
/// untracked; every transition that commits a terminal phase writes the host
/// event as not emitted over it, because an end committed here cannot have
/// been emitted before. The end's one event is then claimed like any other.
/// A record whose end an earlier release committed stays untracked (the row
/// above).
#[test]
fn an_end_committed_now_is_tracked_whichever_release_claimed_the_job() {
    use meerkat_jobs::machines::detached_job::{
        DetachedJobEffect, DetachedJobEndHostEvent, DetachedJobRestartClass,
    };

    fn step(authority: &mut DetachedJobMachineAuthority, input: DetachedJobInput, what: &str) {
        DetachedJobMachineMutator::apply(authority, input).expect(what);
    }
    fn running() -> DetachedJobMachineAuthority {
        let mut authority = submitted();
        claim(&mut authority, "attempt-1", 1);
        authority
    }
    fn waiting() -> DetachedJobMachineAuthority {
        let mut authority = running();
        step(
            &mut authority,
            DetachedJobInput::WaitExternal {
                attempt_id: "attempt-1".into(),
                fence: 1,
                observed_at_ms: 2,
            },
            "wait for an external event",
        );
        authority
    }
    fn loss_observed() -> DetachedJobMachineAuthority {
        let mut authority = running();
        step(
            &mut authority,
            DetachedJobInput::LeaseExpired {
                attempt_id: "attempt-1".into(),
                fence: 1,
                observed_at_ms: 102,
            },
            "the lease expires",
        );
        authority
    }
    fn retry_scheduled() -> DetachedJobMachineAuthority {
        let mut authority = loss_observed();
        step(
            &mut authority,
            DetachedJobInput::ScheduleRetry {
                retry_due_at_ms: 110,
            },
            "schedule the retry",
        );
        authority
    }
    fn non_resumable_loss_observed() -> DetachedJobMachineAuthority {
        let mut authority = DetachedJobMachineAuthority::new();
        step(
            &mut authority,
            DetachedJobInput::Submit {
                job_id: "job-1".into(),
                restart_class: DetachedJobRestartClass::NonResumable,
            },
            "submit",
        );
        claim(&mut authority, "attempt-1", 1);
        step(
            &mut authority,
            DetachedJobInput::LeaseExpired {
                attempt_id: "attempt-1".into(),
                fence: 1,
                observed_at_ms: 102,
            },
            "the lease expires",
        );
        authority
    }
    fn cancel_requested(mut authority: DetachedJobMachineAuthority) -> DetachedJobMachineAuthority {
        step(
            &mut authority,
            DetachedJobInput::RequestCancel {},
            "request the cancel",
        );
        authority
    }
    fn cancel_requested_then_lost() -> DetachedJobMachineAuthority {
        let mut authority = cancel_requested(running());
        step(
            &mut authority,
            DetachedJobInput::LeaseExpired {
                attempt_id: "attempt-1".into(),
                fence: 1,
                observed_at_ms: 102,
            },
            "the lease expires",
        );
        authority
    }
    fn cancel_requested_then_retry_scheduled() -> DetachedJobMachineAuthority {
        let mut authority = cancel_requested_then_lost();
        step(
            &mut authority,
            DetachedJobInput::ScheduleRetry {
                retry_due_at_ms: 110,
            },
            "schedule the retry",
        );
        authority
    }
    let complete = || DetachedJobInput::CompleteAttempt {
        attempt_id: "attempt-1".into(),
        fence: 1,
        completed_at_ms: 3,
    };
    let fail = || DetachedJobInput::FailAttempt {
        attempt_id: "attempt-1".into(),
        fence: 1,
        failed_at_ms: 3,
    };
    let acknowledge = || DetachedJobInput::AcknowledgeCancel {
        attempt_id: "attempt-1".into(),
        fence: 1,
        acknowledged_at_ms: 3,
    };
    let attention = || DetachedJobInput::MarkNeedsAttention { observed_at_ms: 3 };

    // Each transition that commits a terminal phase: the state before it and
    // the input that takes it.
    let commits: Vec<(&str, DetachedJobMachineAuthority, DetachedJobInput)> = vec![
        (
            "RequestCancelQueued",
            submitted(),
            DetachedJobInput::RequestCancel {},
        ),
        (
            "RequestCancelRetryScheduled",
            retry_scheduled(),
            DetachedJobInput::RequestCancel {},
        ),
        (
            "RequestCancelLossObserved",
            loss_observed(),
            DetachedJobInput::RequestCancel {},
        ),
        (
            "RequestCancelForArchivedOriginQueued",
            submitted(),
            DetachedJobInput::RequestCancelForArchivedOrigin,
        ),
        (
            "RequestCancelForArchivedOriginRetryScheduled",
            retry_scheduled(),
            DetachedJobInput::RequestCancelForArchivedOrigin,
        ),
        (
            "RequestCancelForArchivedOriginLossObserved",
            loss_observed(),
            DetachedJobInput::RequestCancelForArchivedOrigin,
        ),
        (
            "RequestCancelForArchivedOriginAlreadyRequestedRetryScheduled",
            cancel_requested_then_retry_scheduled(),
            DetachedJobInput::RequestCancelForArchivedOrigin,
        ),
        (
            "RequestCancelForArchivedOriginAlreadyRequestedLossObserved",
            cancel_requested_then_lost(),
            DetachedJobInput::RequestCancelForArchivedOrigin,
        ),
        (
            "ClassifyNonResumableWorkerLoss",
            non_resumable_loss_observed(),
            DetachedJobInput::ClassifyWorkerLoss {
                observed_at_ms: 103,
            },
        ),
        ("CompleteRunningAttempt", running(), complete()),
        ("CompleteWaitingExternalAttempt", waiting(), complete()),
        ("FailRunningAttempt", running(), fail()),
        ("FailWaitingExternalAttempt", waiting(), fail()),
        (
            "AcknowledgeRunningCancel",
            cancel_requested(running()),
            acknowledge(),
        ),
        (
            "AcknowledgeWaitingExternalCancel",
            cancel_requested(waiting()),
            acknowledge(),
        ),
        ("MarkQueuedNeedsAttention", submitted(), attention()),
        ("MarkRunningNeedsAttention", running(), attention()),
        ("MarkWaitingExternalNeedsAttention", waiting(), attention()),
        (
            "MarkLossObservedNeedsAttention",
            loss_observed(),
            attention(),
        ),
        (
            "MarkRetryScheduledNeedsAttention",
            retry_scheduled(),
            attention(),
        ),
    ];
    assert_eq!(
        commits.len(),
        20,
        "every transition that commits a terminal phase"
    );

    for (transition, before, input) in commits {
        // The record as a release without the fact left it: not ended, and
        // nothing held of its end's host event.
        let mut earlier = before.state().clone();
        earlier.end_host_event = DetachedJobEndHostEvent::Untracked;
        let mut authority = DetachedJobMachineAuthority::recover_from_state(earlier)
            .expect("recover an earlier release's record");
        let committed = DetachedJobMachineMutator::apply(&mut authority, input).expect(transition);
        assert!(
            committed
                .effects()
                .iter()
                .any(|effect| matches!(effect, DetachedJobEffect::TerminalCommitted { .. })),
            "{transition}: the step committed no terminal phase: {:?}",
            committed.effects()
        );
        assert_eq!(
            authority.state().end_host_event,
            DetachedJobEndHostEvent::NotEmitted,
            "{transition}: an end committed now was left untracked"
        );
        let first = DetachedJobMachineMutator::apply(
            &mut authority,
            DetachedJobInput::RecordEndHostEventEmitted,
        )
        .expect("the first claim");
        assert_eq!(
            first.effects(),
            &[DetachedJobEffect::EndHostEventRecorded],
            "{transition}: the end's one event was not claimed"
        );
        let again = DetachedJobMachineMutator::apply(
            &mut authority,
            DetachedJobInput::RecordEndHostEventEmitted,
        )
        .expect("a later claim");
        assert_eq!(
            again.effects(),
            &[DetachedJobEffect::EndHostEventRecordedBefore],
            "{transition}: the end's event was claimed twice"
        );
    }
}
