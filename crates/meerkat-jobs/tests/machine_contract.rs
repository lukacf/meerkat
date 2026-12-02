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
        15,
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
