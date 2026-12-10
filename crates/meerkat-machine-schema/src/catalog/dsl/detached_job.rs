use meerkat_machine_dsl::machine;

use super::OptionValueExt;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub enum DetachedJobRestartClass {
    Adoptable,
    CheckpointResumable,
    Replayable,
    #[default]
    NonResumable,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub enum DetachedJobTerminalKind {
    #[default]
    Succeeded,
    Failed,
    Cancelled,
    WorkerLost,
    NeedsAttention,
}

/// Why a queued job has not been claimed: the scope whose limit on running
/// jobs held it at its last capacity judgement. Only a queued job waits.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub enum DetachedJobCapacityWait {
    #[default]
    NotWaiting,
    Session,
    Mob,
    Realm,
}

/// Why a job's cancel was requested, where the request names a cause. A
/// record with no cause is an ordinary cancel request (a caller's, or one
/// made before this fact existed).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub enum DetachedJobCancelCause {
    /// The session the job was started from was archived.
    #[default]
    OriginSessionArchived,
}

/// Whether the host event of a job's end (`background_job_completed`) was
/// emitted. `Untracked` is what a record written before this fact existed
/// reads as: nothing is known of its event, so none is emitted on a guess.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub enum DetachedJobEndHostEvent {
    #[default]
    Untracked,
    NotEmitted,
    Emitted,
}

machine! {
    machine DetachedJobMachine {
        version: 1,
        rust: "self" / "catalog::dsl::detached_job",

        state {
            lifecycle_phase: DetachedJobPhase,
            job_id: String,
            restart_class: Enum<DetachedJobRestartClass>,
            attempt_count: u64,
            current_attempt_id: Option<String>,
            current_fence: u64,
            current_worker_id: Option<String>,
            lease_expires_at_ms: Option<u64>,
            heartbeat_at_ms: Option<u64>,
            checkpoint_ref: Option<String>,
            runner_handle: Option<String>,
            progress_cursor: u64,
            lease_expired: bool,
            retry_due_at_ms: Option<u64>,
            cancel_requested: bool,
            delivery_sequence: u64,
            notification_ids: Set<String>,
            notification_idempotency_keys: Set<String>,
            notification_id_by_key: Map<String, String>,
            notification_delivery_ids: Map<String, String>,
            notification_sequences: Map<String, u64>,
            notification_applied: Set<String>,
            terminal_kind: Option<Enum<DetachedJobTerminalKind>>,
            terminal_delivery_sequence: u64,
            terminal_delivery_applied: bool,
            capacity_wait: Enum<DetachedJobCapacityWait>,
            cancel_cause: Option<Enum<DetachedJobCancelCause>>,
            // The delivery of the job's end to the session that owns it, as
            // far as it outlives that session's registration: whether the
            // end's host event was emitted, and whether a run of the agent
            // that completed took the end. A registration built later reads
            // both, so an end is emitted once and a taken end is told to no
            // later run. Every transition that commits a terminal phase
            // writes the event as not emitted: an end committed by this
            // machine cannot have been emitted before, also when the
            // record was claimed by a release that held no such fact and
            // so read as untracked until its end.
            end_host_event: Enum<DetachedJobEndHostEvent>,
            end_taken_by_completed_run: bool,
        }

        init(Unsubmitted) {
            job_id = "",
            restart_class = DetachedJobRestartClass::NonResumable,
            attempt_count = 0,
            current_attempt_id = None,
            current_fence = 0,
            current_worker_id = None,
            lease_expires_at_ms = None,
            heartbeat_at_ms = None,
            checkpoint_ref = None,
            runner_handle = None,
            progress_cursor = 0,
            lease_expired = false,
            retry_due_at_ms = None,
            cancel_requested = false,
            delivery_sequence = 0,
            notification_ids = EmptySet,
            notification_idempotency_keys = EmptySet,
            notification_id_by_key = EmptyMap,
            notification_delivery_ids = EmptyMap,
            notification_sequences = EmptyMap,
            notification_applied = EmptySet,
            terminal_kind = None,
            terminal_delivery_sequence = 0,
            terminal_delivery_applied = false,
            capacity_wait = DetachedJobCapacityWait::NotWaiting,
            cancel_cause = None,
            end_host_event = DetachedJobEndHostEvent::NotEmitted,
            end_taken_by_completed_run = false,
        }

        terminal [Succeeded, Failed, Cancelled, WorkerLost, NeedsAttention]

        phase DetachedJobPhase {
            Unsubmitted,
            Queued,
            Claimed,
            Running,
            WaitingExternal,
            LossObserved,
            RetryScheduled,
            Succeeded,
            Failed,
            Cancelled,
            WorkerLost,
            NeedsAttention,
        }

        input DetachedJobInput {
            Submit {
                job_id: String,
                restart_class: Enum<DetachedJobRestartClass>,
            },
            ClaimAttempt {
                attempt_id: String,
                worker_id: String,
                claimed_at_ms: u64,
                lease_expires_at_ms: u64,
                runner_handle: String,
            },
            RenewLease {
                attempt_id: String,
                fence: u64,
                heartbeat_at_ms: u64,
                lease_expires_at_ms: u64,
            },
            ReportProgress {
                attempt_id: String,
                fence: u64,
                cursor: u64,
                observed_at_ms: u64,
            },
            EmitNotification {
                attempt_id: String,
                fence: u64,
                notification_id: String,
                idempotency_key: String,
                runtime_delivery_id: String,
                observed_at_ms: u64,
            },
            RecordCheckpoint {
                attempt_id: String,
                fence: u64,
                checkpoint_ref: String,
                observed_at_ms: u64,
            },
            WaitExternal {
                attempt_id: String,
                fence: u64,
                observed_at_ms: u64,
            },
            ResumeRunning {
                attempt_id: String,
                fence: u64,
                observed_at_ms: u64,
            },
            CompleteAttempt {
                attempt_id: String,
                fence: u64,
                completed_at_ms: u64,
            },
            FailAttempt {
                attempt_id: String,
                fence: u64,
                failed_at_ms: u64,
            },
            RequestCancel {},
            AcknowledgeCancel {
                attempt_id: String,
                fence: u64,
                acknowledged_at_ms: u64,
            },
            LeaseExpired {
                attempt_id: String,
                fence: u64,
                observed_at_ms: u64,
            },
            ScheduleRetry {
                retry_due_at_ms: u64,
            },
            ClassifyWorkerLoss {
                observed_at_ms: u64,
            },
            MarkNeedsAttention {
                observed_at_ms: u64,
            },
            MarkDeliveryApplied {
                delivery_id: String,
                delivery_sequence: u64,
            },
            HoldForCapacity {
                scope: Enum<DetachedJobCapacityWait>,
            },
            RequestCancelForArchivedOrigin,
            RecordEndHostEventEmitted,
            RecordEndTakenByCompletedRun,
        }

        effect DetachedJobEffect {
            JobSubmitted { job_id: String },
            AttemptClaimed {
                attempt_id: String,
                attempt_count: u64,
                fence: u64,
                lease_expires_at_ms: u64,
                resume_checkpoint: Option<String>,
            },
            LeaseRenewed {
                lease_expires_at_ms: u64,
            },
            ProgressAccepted {
                cursor: u64,
            },
            NotificationCommitted {
                notification_id: String,
                idempotency_key: String,
                runtime_delivery_id: String,
                delivery_sequence: u64,
            },
            NotificationSuppressed {
                notification_id: String,
                idempotency_key: String,
                runtime_delivery_id: String,
                delivery_sequence: u64,
            },
            CheckpointAccepted {
                checkpoint_ref: String,
            },
            ExternalWaitAccepted,
            RunningResumed,
            CancelRequested,
            LeaseExpiryRecorded,
            RetryScheduled {
                retry_due_at_ms: u64,
            },
            TerminalCommitted {
                job_id: String,
                terminal_kind: Enum<DetachedJobTerminalKind>,
                delivery_sequence: u64,
            },
            DeliveryApplied {
                delivery_id: String,
                delivery_sequence: u64,
            },
            CapacityHoldRecorded {
                scope: Enum<DetachedJobCapacityWait>,
            },
            EndHostEventRecorded,
            EndHostEventRecordedBefore,
            EndHostEventUntracked,
            EndTakenByCompletedRunRecorded,
        }

        invariant fence_tracks_claim_count {
            self.current_fence == self.attempt_count
        }

        invariant no_attempt_has_no_attempt_authority {
            self.attempt_count != 0
                || (
                    self.current_attempt_id == None
                    && self.current_worker_id == None
                    && self.lease_expires_at_ms == None
                    && self.heartbeat_at_ms == None
                    && self.runner_handle == None
                )
        }

        invariant checkpoint_requires_attempt {
            self.checkpoint_ref == None || self.attempt_count > 0
        }

        invariant active_execution_requires_attempt_authority {
            (
                self.lifecycle_phase != Phase::Running
                && self.lifecycle_phase != Phase::WaitingExternal
                && self.lifecycle_phase != Phase::LossObserved
                && self.lifecycle_phase != Phase::RetryScheduled
            )
            || (
                self.current_attempt_id != None
                && self.current_worker_id != None
                && self.lease_expires_at_ms != None
                && self.runner_handle != None
                && self.current_fence > 0
            )
        }

        invariant terminal_requires_delivery {
            (
                self.lifecycle_phase != Phase::Succeeded
                && self.lifecycle_phase != Phase::Failed
                && self.lifecycle_phase != Phase::Cancelled
                && self.lifecycle_phase != Phase::WorkerLost
                && self.lifecycle_phase != Phase::NeedsAttention
            )
            || (
                self.terminal_kind != None
                    && self.terminal_delivery_sequence > 0
                    && self.terminal_delivery_sequence <= self.delivery_sequence
            )
        }

        invariant notification_identity_and_sequence_cardinality_match {
            self.notification_ids.len() == self.notification_idempotency_keys.len()
                && self.notification_id_by_key.keys() == self.notification_idempotency_keys
                && self.notification_delivery_ids.keys() == self.notification_ids
                && self.notification_sequences.keys() == self.notification_ids
        }

        invariant applied_notifications_are_committed {
            self.notification_applied.len() <= self.notification_ids.len()
        }

        invariant nonterminal_has_no_terminal_delivery {
            (
                self.lifecycle_phase == Phase::Succeeded
                || self.lifecycle_phase == Phase::Failed
                || self.lifecycle_phase == Phase::Cancelled
                || self.lifecycle_phase == Phase::WorkerLost
                || self.lifecycle_phase == Phase::NeedsAttention
            )
            || (
                self.terminal_kind == None
                && self.terminal_delivery_sequence == 0
                && self.terminal_delivery_applied == false
            )
        }

        // Every notification is sequenced before the terminal delivery, so
        // the terminal and notification `MarkDeliveryApplied` arms are told
        // apart by sequence, even for a notification that carries the
        // terminal delivery's id.
        invariant terminal_delivery_follows_every_notification {
            self.terminal_kind == None
                || for_all(id in self.notification_sequences.keys(),
                    self.notification_sequences.get_cloned(id).get("value") < self.terminal_delivery_sequence)
        }

        // Only a queued job waits for capacity: every transition that leaves
        // the queue clears the scope it waited on.
        invariant capacity_wait_only_while_queued {
            self.capacity_wait == DetachedJobCapacityWait::NotWaiting
                || self.lifecycle_phase == Phase::Queued
        }

        // A cancel's cause is recorded only with the cancel request it names.
        invariant cancel_cause_requires_a_cancel_request {
            self.cancel_cause == None || self.cancel_requested
        }

        // A job's end is emitted to the host and taken by a completed run
        // only once the job has ended.
        invariant end_delivery_facts_require_a_terminal_phase {
            (
                self.lifecycle_phase == Phase::Succeeded
                || self.lifecycle_phase == Phase::Failed
                || self.lifecycle_phase == Phase::Cancelled
                || self.lifecycle_phase == Phase::WorkerLost
                || self.lifecycle_phase == Phase::NeedsAttention
            )
            || (
                self.end_host_event != DetachedJobEndHostEvent::Emitted
                && self.end_taken_by_completed_run == false
            )
        }

        disposition JobSubmitted => local seam SurfaceResultAlignment,
        disposition AttemptClaimed => local seam SurfaceResultAlignment,
        disposition LeaseRenewed => local seam SurfaceResultAlignment,
        disposition ProgressAccepted => local seam SurfaceResultAlignment,
        disposition NotificationCommitted => routed [RuntimeDeliveryMachine] seam NoOwnerRealization,
        disposition NotificationSuppressed => local seam SurfaceResultAlignment,
        disposition CheckpointAccepted => local seam SurfaceResultAlignment,
        disposition ExternalWaitAccepted => local seam SurfaceResultAlignment,
        disposition RunningResumed => local seam SurfaceResultAlignment,
        disposition CancelRequested => local seam SurfaceResultAlignment,
        disposition LeaseExpiryRecorded => local seam SurfaceResultAlignment,
        disposition RetryScheduled => local seam SurfaceResultAlignment,
        disposition TerminalCommitted => routed [RuntimeDeliveryMachine] seam NoOwnerRealization,
        disposition DeliveryApplied => local seam SurfaceResultAlignment,
        disposition CapacityHoldRecorded => local seam SurfaceResultAlignment,
        disposition EndHostEventRecorded => local seam SurfaceResultAlignment,
        disposition EndHostEventRecordedBefore => local seam SurfaceResultAlignment,
        disposition EndHostEventUntracked => local seam SurfaceResultAlignment,
        disposition EndTakenByCompletedRunRecorded => local seam SurfaceResultAlignment,

        transition SubmitQueued {
            on input Submit { job_id, restart_class }
            guard {
                self.lifecycle_phase == Phase::Unsubmitted
                && job_id != ""
            }
            update {
                self.job_id = job_id;
                self.restart_class = restart_class;
            }
            to Queued
            emit JobSubmitted { job_id: self.job_id }
        }

        transition ClaimQueued {
            on input ClaimAttempt {
                attempt_id,
                worker_id,
                claimed_at_ms,
                lease_expires_at_ms,
                runner_handle
            }
            guard {
                self.lifecycle_phase == Phase::Queued
                && attempt_id != ""
                && worker_id != ""
                && runner_handle != ""
                && lease_expires_at_ms > claimed_at_ms
            }
            update {
                self.attempt_count += 1;
                self.current_fence += 1;
                self.current_attempt_id = Some(attempt_id);
                self.current_worker_id = Some(worker_id);
                self.lease_expires_at_ms = Some(lease_expires_at_ms);
                self.heartbeat_at_ms = Some(claimed_at_ms);
                self.runner_handle = Some(runner_handle);
                self.lease_expired = false;
                self.retry_due_at_ms = None;
                self.cancel_requested = false;
                self.cancel_cause = None;
                self.capacity_wait = DetachedJobCapacityWait::NotWaiting;
                self.end_host_event = DetachedJobEndHostEvent::NotEmitted;
            }
            to Running
            emit AttemptClaimed {
                attempt_id: attempt_id,
                attempt_count: self.attempt_count,
                fence: self.current_fence,
                lease_expires_at_ms: lease_expires_at_ms,
                resume_checkpoint: self.checkpoint_ref
            }
        }

        transition ClaimRetryScheduled {
            on input ClaimAttempt {
                attempt_id,
                worker_id,
                claimed_at_ms,
                lease_expires_at_ms,
                runner_handle
            }
            guard {
                self.lifecycle_phase == Phase::RetryScheduled
                && attempt_id != ""
                && worker_id != ""
                && runner_handle != ""
                && self.retry_due_at_ms != None
                && claimed_at_ms >= self.retry_due_at_ms.get("value")
                && lease_expires_at_ms > claimed_at_ms
                && attempt_id != self.current_attempt_id.get("value")
            }
            update {
                self.attempt_count += 1;
                self.current_fence += 1;
                self.current_attempt_id = Some(attempt_id);
                self.current_worker_id = Some(worker_id);
                self.lease_expires_at_ms = Some(lease_expires_at_ms);
                self.heartbeat_at_ms = Some(claimed_at_ms);
                self.runner_handle = Some(runner_handle);
                self.lease_expired = false;
                self.retry_due_at_ms = None;
                self.cancel_requested = false;
                self.cancel_cause = None;
                self.end_host_event = DetachedJobEndHostEvent::NotEmitted;
            }
            to Running
            emit AttemptClaimed {
                attempt_id: attempt_id,
                attempt_count: self.attempt_count,
                fence: self.current_fence,
                lease_expires_at_ms: lease_expires_at_ms,
                resume_checkpoint: self.checkpoint_ref
            }
        }

        transition RenewRunningLease {
            on input RenewLease {
                attempt_id,
                fence,
                heartbeat_at_ms,
                lease_expires_at_ms
            }
            guard {
                self.lifecycle_phase == Phase::Running
                && self.current_attempt_id == Some(attempt_id)
                && self.current_fence == fence
                && self.lease_expired == false
                && self.lease_expires_at_ms != None
                && self.heartbeat_at_ms != None
                && heartbeat_at_ms > self.heartbeat_at_ms.get("value")
                && lease_expires_at_ms > heartbeat_at_ms
                && lease_expires_at_ms > self.lease_expires_at_ms.get("value")
            }
            update {
                self.heartbeat_at_ms = Some(heartbeat_at_ms);
                self.lease_expires_at_ms = Some(lease_expires_at_ms);
            }
            to Running
            emit LeaseRenewed { lease_expires_at_ms: lease_expires_at_ms }
        }

        transition RenewExternalWaitLease {
            on input RenewLease {
                attempt_id,
                fence,
                heartbeat_at_ms,
                lease_expires_at_ms
            }
            guard {
                self.lifecycle_phase == Phase::WaitingExternal
                && self.current_attempt_id == Some(attempt_id)
                && self.current_fence == fence
                && self.lease_expired == false
                && self.lease_expires_at_ms != None
                && self.heartbeat_at_ms != None
                && heartbeat_at_ms > self.heartbeat_at_ms.get("value")
                && lease_expires_at_ms > heartbeat_at_ms
                && lease_expires_at_ms > self.lease_expires_at_ms.get("value")
            }
            update {
                self.heartbeat_at_ms = Some(heartbeat_at_ms);
                self.lease_expires_at_ms = Some(lease_expires_at_ms);
            }
            to WaitingExternal
            emit LeaseRenewed { lease_expires_at_ms: lease_expires_at_ms }
        }

        transition ReportRunningProgress {
            on input ReportProgress {
                attempt_id,
                fence,
                cursor,
                observed_at_ms
            }
            guard {
                self.lifecycle_phase == Phase::Running
                && self.current_attempt_id == Some(attempt_id)
                && self.current_fence == fence
                && self.lease_expired == false
                && self.lease_expires_at_ms != None
                && observed_at_ms <= self.lease_expires_at_ms.get("value")
                && cursor > self.progress_cursor
            }
            update {
                self.progress_cursor = cursor;
            }
            to Running
            emit ProgressAccepted { cursor: cursor }
        }

        transition ReportExternalWaitProgress {
            on input ReportProgress {
                attempt_id,
                fence,
                cursor,
                observed_at_ms
            }
            guard {
                self.lifecycle_phase == Phase::WaitingExternal
                && self.current_attempt_id == Some(attempt_id)
                && self.current_fence == fence
                && self.lease_expired == false
                && self.lease_expires_at_ms != None
                && observed_at_ms <= self.lease_expires_at_ms.get("value")
                && cursor > self.progress_cursor
            }
            update {
                self.progress_cursor = cursor;
            }
            to WaitingExternal
            emit ProgressAccepted { cursor: cursor }
        }

        transition EmitRunningNotification {
            on input EmitNotification {
                attempt_id,
                fence,
                notification_id,
                idempotency_key,
                runtime_delivery_id,
                observed_at_ms
            }
            guard {
                self.lifecycle_phase == Phase::Running
                && self.current_attempt_id == Some(attempt_id)
                && self.current_fence == fence
                && self.lease_expired == false
                && self.lease_expires_at_ms != None
                && observed_at_ms <= self.lease_expires_at_ms.get("value")
                && notification_id != ""
                && idempotency_key != ""
                && runtime_delivery_id != ""
                && self.notification_ids.contains(notification_id) == false
                && self.notification_idempotency_keys.contains(idempotency_key) == false
                && self.delivery_sequence < u64::MAX
            }
            update {
                self.delivery_sequence += 1;
                self.notification_ids.insert(notification_id);
                self.notification_idempotency_keys.insert(idempotency_key);
                self.notification_id_by_key.insert(idempotency_key, notification_id);
                self.notification_delivery_ids.insert(notification_id, runtime_delivery_id);
                self.notification_sequences.insert(notification_id, self.delivery_sequence);
            }
            to Running
            emit NotificationCommitted {
                notification_id: notification_id,
                idempotency_key: idempotency_key,
                runtime_delivery_id: runtime_delivery_id,
                delivery_sequence: self.delivery_sequence
            }
        }

        transition EmitExternalWaitNotification {
            on input EmitNotification {
                attempt_id,
                fence,
                notification_id,
                idempotency_key,
                runtime_delivery_id,
                observed_at_ms
            }
            guard {
                self.lifecycle_phase == Phase::WaitingExternal
                && self.current_attempt_id == Some(attempt_id)
                && self.current_fence == fence
                && self.lease_expired == false
                && self.lease_expires_at_ms != None
                && observed_at_ms <= self.lease_expires_at_ms.get("value")
                && notification_id != ""
                && idempotency_key != ""
                && runtime_delivery_id != ""
                && self.notification_ids.contains(notification_id) == false
                && self.notification_idempotency_keys.contains(idempotency_key) == false
                && self.delivery_sequence < u64::MAX
            }
            update {
                self.delivery_sequence += 1;
                self.notification_ids.insert(notification_id);
                self.notification_idempotency_keys.insert(idempotency_key);
                self.notification_id_by_key.insert(idempotency_key, notification_id);
                self.notification_delivery_ids.insert(notification_id, runtime_delivery_id);
                self.notification_sequences.insert(notification_id, self.delivery_sequence);
            }
            to WaitingExternal
            emit NotificationCommitted {
                notification_id: notification_id,
                idempotency_key: idempotency_key,
                runtime_delivery_id: runtime_delivery_id,
                delivery_sequence: self.delivery_sequence
            }
        }

        transition SuppressRunningNotificationReplay {
            on input EmitNotification {
                attempt_id,
                fence,
                notification_id,
                idempotency_key,
                runtime_delivery_id,
                observed_at_ms
            }
            guard {
                self.lifecycle_phase == Phase::Running
                && self.current_attempt_id == Some(attempt_id)
                && self.current_fence == fence
                && self.lease_expired == false
                && self.lease_expires_at_ms != None
                && observed_at_ms <= self.lease_expires_at_ms.get("value")
                && notification_id != ""
                && runtime_delivery_id != ""
                && self.notification_idempotency_keys.contains(idempotency_key)
            }
            update {}
            to Running
            emit NotificationSuppressed {
                notification_id: self.notification_id_by_key.get_cloned(idempotency_key).get("value"),
                idempotency_key: idempotency_key,
                runtime_delivery_id: self.notification_delivery_ids.get_cloned(
                    self.notification_id_by_key.get_cloned(idempotency_key).get("value")
                ).get("value"),
                delivery_sequence: self.notification_sequences.get_cloned(
                    self.notification_id_by_key.get_cloned(idempotency_key).get("value")
                ).get("value")
            }
        }

        transition SuppressExternalWaitNotificationReplay {
            on input EmitNotification {
                attempt_id,
                fence,
                notification_id,
                idempotency_key,
                runtime_delivery_id,
                observed_at_ms
            }
            guard {
                self.lifecycle_phase == Phase::WaitingExternal
                && self.current_attempt_id == Some(attempt_id)
                && self.current_fence == fence
                && self.lease_expired == false
                && self.lease_expires_at_ms != None
                && observed_at_ms <= self.lease_expires_at_ms.get("value")
                && notification_id != ""
                && runtime_delivery_id != ""
                && self.notification_idempotency_keys.contains(idempotency_key)
            }
            update {}
            to WaitingExternal
            emit NotificationSuppressed {
                notification_id: self.notification_id_by_key.get_cloned(idempotency_key).get("value"),
                idempotency_key: idempotency_key,
                runtime_delivery_id: self.notification_delivery_ids.get_cloned(
                    self.notification_id_by_key.get_cloned(idempotency_key).get("value")
                ).get("value"),
                delivery_sequence: self.notification_sequences.get_cloned(
                    self.notification_id_by_key.get_cloned(idempotency_key).get("value")
                ).get("value")
            }
        }

        transition RecordRunningCheckpoint {
            on input RecordCheckpoint {
                attempt_id,
                fence,
                checkpoint_ref,
                observed_at_ms
            }
            guard {
                self.lifecycle_phase == Phase::Running
                && self.current_attempt_id == Some(attempt_id)
                && self.current_fence == fence
                && self.lease_expired == false
                && self.lease_expires_at_ms != None
                && observed_at_ms <= self.lease_expires_at_ms.get("value")
                && checkpoint_ref != ""
            }
            update {
                self.checkpoint_ref = Some(checkpoint_ref);
            }
            to Running
            emit CheckpointAccepted { checkpoint_ref: checkpoint_ref }
        }

        transition RecordExternalWaitCheckpoint {
            on input RecordCheckpoint {
                attempt_id,
                fence,
                checkpoint_ref,
                observed_at_ms
            }
            guard {
                self.lifecycle_phase == Phase::WaitingExternal
                && self.current_attempt_id == Some(attempt_id)
                && self.current_fence == fence
                && self.lease_expired == false
                && self.lease_expires_at_ms != None
                && observed_at_ms <= self.lease_expires_at_ms.get("value")
                && checkpoint_ref != ""
            }
            update {
                self.checkpoint_ref = Some(checkpoint_ref);
            }
            to WaitingExternal
            emit CheckpointAccepted { checkpoint_ref: checkpoint_ref }
        }

        transition WaitExternalFromRunning {
            on input WaitExternal { attempt_id, fence, observed_at_ms }
            guard {
                self.lifecycle_phase == Phase::Running
                && self.current_attempt_id == Some(attempt_id)
                && self.current_fence == fence
                && self.lease_expired == false
                && self.lease_expires_at_ms != None
                && observed_at_ms <= self.lease_expires_at_ms.get("value")
            }
            update {}
            to WaitingExternal
            emit ExternalWaitAccepted
        }

        transition ResumeRunningFromExternal {
            on input ResumeRunning { attempt_id, fence, observed_at_ms }
            guard {
                self.lifecycle_phase == Phase::WaitingExternal
                && self.current_attempt_id == Some(attempt_id)
                && self.current_fence == fence
                && self.lease_expired == false
                && self.lease_expires_at_ms != None
                && observed_at_ms <= self.lease_expires_at_ms.get("value")
            }
            update {}
            to Running
            emit RunningResumed
        }

        transition RequestCancelRunning {
            on input RequestCancel {}
            guard {
                self.lifecycle_phase == Phase::Running
                && self.cancel_requested == false
            }
            update {
                self.cancel_requested = true;
            }
            to Running
            emit CancelRequested
        }

        transition RequestCancelWaitingExternal {
            on input RequestCancel {}
            guard {
                self.lifecycle_phase == Phase::WaitingExternal
                && self.cancel_requested == false
            }
            update {
                self.cancel_requested = true;
            }
            to WaitingExternal
            emit CancelRequested
        }

        transition RequestCancelAlreadyRequestedRunning {
            on input RequestCancel {}
            guard {
                self.lifecycle_phase == Phase::Running
                && self.cancel_requested
            }
            update {}
            to Running
            emit CancelRequested
        }

        transition RequestCancelAlreadyRequestedWaitingExternal {
            on input RequestCancel {}
            guard {
                self.lifecycle_phase == Phase::WaitingExternal
                && self.cancel_requested
            }
            update {}
            to WaitingExternal
            emit CancelRequested
        }

        transition RequestCancelAlreadyCancelled {
            on input RequestCancel {}
            guard {
                self.lifecycle_phase == Phase::Cancelled
            }
            update {}
            to Cancelled
            emit CancelRequested
        }

        transition RequestCancelQueued {
            on input RequestCancel {}
            guard {
                self.lifecycle_phase == Phase::Queued
            }
            update {
                self.cancel_requested = true;
                self.terminal_kind = Some(DetachedJobTerminalKind::Cancelled);
                self.terminal_delivery_sequence = self.delivery_sequence + 1;
                self.delivery_sequence += 1;
                self.capacity_wait = DetachedJobCapacityWait::NotWaiting;
                self.end_host_event = DetachedJobEndHostEvent::NotEmitted;
            }
            to Cancelled
            emit TerminalCommitted {
                job_id: self.job_id,
                terminal_kind: DetachedJobTerminalKind::Cancelled,
                delivery_sequence: self.terminal_delivery_sequence
            }
        }

        transition RequestCancelRetryScheduled {
            on input RequestCancel {}
            guard {
                self.lifecycle_phase == Phase::RetryScheduled
            }
            update {
                self.cancel_requested = true;
                self.terminal_kind = Some(DetachedJobTerminalKind::Cancelled);
                self.terminal_delivery_sequence = self.delivery_sequence + 1;
                self.delivery_sequence += 1;
                self.end_host_event = DetachedJobEndHostEvent::NotEmitted;
            }
            to Cancelled
            emit TerminalCommitted {
                job_id: self.job_id,
                terminal_kind: DetachedJobTerminalKind::Cancelled,
                delivery_sequence: self.terminal_delivery_sequence
            }
        }

        transition RequestCancelLossObserved {
            on input RequestCancel {}
            guard {
                self.lifecycle_phase == Phase::LossObserved
            }
            update {
                self.cancel_requested = true;
                self.terminal_kind = Some(DetachedJobTerminalKind::Cancelled);
                self.terminal_delivery_sequence = self.delivery_sequence + 1;
                self.delivery_sequence += 1;
                self.end_host_event = DetachedJobEndHostEvent::NotEmitted;
            }
            to Cancelled
            emit TerminalCommitted {
                job_id: self.job_id,
                terminal_kind: DetachedJobTerminalKind::Cancelled,
                delivery_sequence: self.terminal_delivery_sequence
            }
        }

        transition LeaseExpiresRunning {
            on input LeaseExpired { attempt_id, fence, observed_at_ms }
            guard {
                self.lifecycle_phase == Phase::Running
                && self.current_attempt_id == Some(attempt_id)
                && self.current_fence == fence
                && self.lease_expired == false
                && self.lease_expires_at_ms != None
                && observed_at_ms > self.lease_expires_at_ms.get("value")
            }
            update {
                self.lease_expired = true;
            }
            to LossObserved
            emit LeaseExpiryRecorded
        }

        transition LeaseExpiresWaitingExternal {
            on input LeaseExpired { attempt_id, fence, observed_at_ms }
            guard {
                self.lifecycle_phase == Phase::WaitingExternal
                && self.current_attempt_id == Some(attempt_id)
                && self.current_fence == fence
                && self.lease_expired == false
                && self.lease_expires_at_ms != None
                && observed_at_ms > self.lease_expires_at_ms.get("value")
            }
            update {
                self.lease_expired = true;
            }
            to LossObserved
            emit LeaseExpiryRecorded
        }

        // A cancel request stands until the job ends: a lost job whose
        // cancel was requested is not retried. Its request ends it
        // (`RequestCancelLossObserved`).
        transition ScheduleRetryAfterLoss {
            on input ScheduleRetry { retry_due_at_ms }
            guard {
                self.lifecycle_phase == Phase::LossObserved
                && self.lease_expired
                && self.cancel_requested == false
                && self.restart_class != DetachedJobRestartClass::NonResumable
                && (
                    self.restart_class != DetachedJobRestartClass::CheckpointResumable
                    || self.checkpoint_ref != None
                )
                && self.lease_expires_at_ms != None
                && retry_due_at_ms > self.lease_expires_at_ms.get("value")
            }
            update {
                self.retry_due_at_ms = Some(retry_due_at_ms);
            }
            to RetryScheduled
            emit RetryScheduled { retry_due_at_ms: retry_due_at_ms }
        }

        // A lost job whose cancel was requested ends as cancelled, by its
        // request (`RequestCancelLossObserved`), and never as a lost worker.
        transition ClassifyNonResumableWorkerLoss {
            on input ClassifyWorkerLoss { observed_at_ms }
            guard {
                self.lifecycle_phase == Phase::LossObserved
                && self.lease_expired
                && self.cancel_requested == false
                && self.restart_class == DetachedJobRestartClass::NonResumable
                && self.lease_expires_at_ms != None
                && observed_at_ms > self.lease_expires_at_ms.get("value")
            }
            update {
                self.terminal_kind = Some(DetachedJobTerminalKind::WorkerLost);
                self.terminal_delivery_sequence = self.delivery_sequence + 1;
                self.delivery_sequence += 1;
                self.end_host_event = DetachedJobEndHostEvent::NotEmitted;
            }
            to WorkerLost
            emit TerminalCommitted {
                job_id: self.job_id,
                terminal_kind: DetachedJobTerminalKind::WorkerLost,
                delivery_sequence: self.terminal_delivery_sequence
            }
        }

        transition CompleteRunningAttempt {
            on input CompleteAttempt { attempt_id, fence, completed_at_ms }
            guard {
                self.lifecycle_phase == Phase::Running
                && self.cancel_requested == false
                && self.current_attempt_id == Some(attempt_id)
                && self.current_fence == fence
                && self.lease_expired == false
                && self.lease_expires_at_ms != None
                && completed_at_ms <= self.lease_expires_at_ms.get("value")
            }
            update {
                self.terminal_kind = Some(DetachedJobTerminalKind::Succeeded);
                self.terminal_delivery_sequence = self.delivery_sequence + 1;
                self.delivery_sequence += 1;
                self.end_host_event = DetachedJobEndHostEvent::NotEmitted;
            }
            to Succeeded
            emit TerminalCommitted {
                job_id: self.job_id,
                terminal_kind: DetachedJobTerminalKind::Succeeded,
                delivery_sequence: self.terminal_delivery_sequence
            }
        }

        transition CompleteWaitingExternalAttempt {
            on input CompleteAttempt { attempt_id, fence, completed_at_ms }
            guard {
                self.lifecycle_phase == Phase::WaitingExternal
                && self.cancel_requested == false
                && self.current_attempt_id == Some(attempt_id)
                && self.current_fence == fence
                && self.lease_expired == false
                && self.lease_expires_at_ms != None
                && completed_at_ms <= self.lease_expires_at_ms.get("value")
            }
            update {
                self.terminal_kind = Some(DetachedJobTerminalKind::Succeeded);
                self.terminal_delivery_sequence = self.delivery_sequence + 1;
                self.delivery_sequence += 1;
                self.end_host_event = DetachedJobEndHostEvent::NotEmitted;
            }
            to Succeeded
            emit TerminalCommitted {
                job_id: self.job_id,
                terminal_kind: DetachedJobTerminalKind::Succeeded,
                delivery_sequence: self.terminal_delivery_sequence
            }
        }

        transition FailRunningAttempt {
            on input FailAttempt { attempt_id, fence, failed_at_ms }
            guard {
                self.lifecycle_phase == Phase::Running
                && self.cancel_requested == false
                && self.current_attempt_id == Some(attempt_id)
                && self.current_fence == fence
                && self.lease_expired == false
                && self.lease_expires_at_ms != None
                && failed_at_ms <= self.lease_expires_at_ms.get("value")
            }
            update {
                self.terminal_kind = Some(DetachedJobTerminalKind::Failed);
                self.terminal_delivery_sequence = self.delivery_sequence + 1;
                self.delivery_sequence += 1;
                self.end_host_event = DetachedJobEndHostEvent::NotEmitted;
            }
            to Failed
            emit TerminalCommitted {
                job_id: self.job_id,
                terminal_kind: DetachedJobTerminalKind::Failed,
                delivery_sequence: self.terminal_delivery_sequence
            }
        }

        transition FailWaitingExternalAttempt {
            on input FailAttempt { attempt_id, fence, failed_at_ms }
            guard {
                self.lifecycle_phase == Phase::WaitingExternal
                && self.cancel_requested == false
                && self.current_attempt_id == Some(attempt_id)
                && self.current_fence == fence
                && self.lease_expired == false
                && self.lease_expires_at_ms != None
                && failed_at_ms <= self.lease_expires_at_ms.get("value")
            }
            update {
                self.terminal_kind = Some(DetachedJobTerminalKind::Failed);
                self.terminal_delivery_sequence = self.delivery_sequence + 1;
                self.delivery_sequence += 1;
                self.end_host_event = DetachedJobEndHostEvent::NotEmitted;
            }
            to Failed
            emit TerminalCommitted {
                job_id: self.job_id,
                terminal_kind: DetachedJobTerminalKind::Failed,
                delivery_sequence: self.terminal_delivery_sequence
            }
        }

        transition AcknowledgeRunningCancel {
            on input AcknowledgeCancel { attempt_id, fence, acknowledged_at_ms }
            guard {
                self.lifecycle_phase == Phase::Running
                && self.cancel_requested
                && self.current_attempt_id == Some(attempt_id)
                && self.current_fence == fence
                && self.lease_expired == false
                && self.lease_expires_at_ms != None
                && acknowledged_at_ms <= self.lease_expires_at_ms.get("value")
            }
            update {
                self.terminal_kind = Some(DetachedJobTerminalKind::Cancelled);
                self.terminal_delivery_sequence = self.delivery_sequence + 1;
                self.delivery_sequence += 1;
                self.end_host_event = DetachedJobEndHostEvent::NotEmitted;
            }
            to Cancelled
            emit TerminalCommitted {
                job_id: self.job_id,
                terminal_kind: DetachedJobTerminalKind::Cancelled,
                delivery_sequence: self.terminal_delivery_sequence
            }
        }

        transition AcknowledgeWaitingExternalCancel {
            on input AcknowledgeCancel { attempt_id, fence, acknowledged_at_ms }
            guard {
                self.lifecycle_phase == Phase::WaitingExternal
                && self.cancel_requested
                && self.current_attempt_id == Some(attempt_id)
                && self.current_fence == fence
                && self.lease_expired == false
                && self.lease_expires_at_ms != None
                && acknowledged_at_ms <= self.lease_expires_at_ms.get("value")
            }
            update {
                self.terminal_kind = Some(DetachedJobTerminalKind::Cancelled);
                self.terminal_delivery_sequence = self.delivery_sequence + 1;
                self.delivery_sequence += 1;
                self.end_host_event = DetachedJobEndHostEvent::NotEmitted;
            }
            to Cancelled
            emit TerminalCommitted {
                job_id: self.job_id,
                terminal_kind: DetachedJobTerminalKind::Cancelled,
                delivery_sequence: self.terminal_delivery_sequence
            }
        }

        transition MarkQueuedNeedsAttention {
            on input MarkNeedsAttention { observed_at_ms }
            guard {
                self.lifecycle_phase == Phase::Queued
                && observed_at_ms > 0
            }
            update {
                self.terminal_kind = Some(DetachedJobTerminalKind::NeedsAttention);
                self.terminal_delivery_sequence = self.delivery_sequence + 1;
                self.delivery_sequence += 1;
                self.capacity_wait = DetachedJobCapacityWait::NotWaiting;
                self.end_host_event = DetachedJobEndHostEvent::NotEmitted;
            }
            to NeedsAttention
            emit TerminalCommitted {
                job_id: self.job_id,
                terminal_kind: DetachedJobTerminalKind::NeedsAttention,
                delivery_sequence: self.terminal_delivery_sequence
            }
        }

        transition MarkRunningNeedsAttention {
            on input MarkNeedsAttention { observed_at_ms }
            guard {
                self.lifecycle_phase == Phase::Running
                && observed_at_ms > 0
            }
            update {
                self.terminal_kind = Some(DetachedJobTerminalKind::NeedsAttention);
                self.terminal_delivery_sequence = self.delivery_sequence + 1;
                self.delivery_sequence += 1;
                self.end_host_event = DetachedJobEndHostEvent::NotEmitted;
            }
            to NeedsAttention
            emit TerminalCommitted {
                job_id: self.job_id,
                terminal_kind: DetachedJobTerminalKind::NeedsAttention,
                delivery_sequence: self.terminal_delivery_sequence
            }
        }

        transition MarkWaitingExternalNeedsAttention {
            on input MarkNeedsAttention { observed_at_ms }
            guard {
                self.lifecycle_phase == Phase::WaitingExternal
                && observed_at_ms > 0
            }
            update {
                self.terminal_kind = Some(DetachedJobTerminalKind::NeedsAttention);
                self.terminal_delivery_sequence = self.delivery_sequence + 1;
                self.delivery_sequence += 1;
                self.end_host_event = DetachedJobEndHostEvent::NotEmitted;
            }
            to NeedsAttention
            emit TerminalCommitted {
                job_id: self.job_id,
                terminal_kind: DetachedJobTerminalKind::NeedsAttention,
                delivery_sequence: self.terminal_delivery_sequence
            }
        }

        // A lost job whose cancel was requested ends as cancelled, by its
        // request (`RequestCancelLossObserved`), and is not marked as
        // needing attention.
        transition MarkLossObservedNeedsAttention {
            on input MarkNeedsAttention { observed_at_ms }
            guard {
                self.lifecycle_phase == Phase::LossObserved
                && self.cancel_requested == false
                && observed_at_ms > 0
            }
            update {
                self.terminal_kind = Some(DetachedJobTerminalKind::NeedsAttention);
                self.terminal_delivery_sequence = self.delivery_sequence + 1;
                self.delivery_sequence += 1;
                self.end_host_event = DetachedJobEndHostEvent::NotEmitted;
            }
            to NeedsAttention
            emit TerminalCommitted {
                job_id: self.job_id,
                terminal_kind: DetachedJobTerminalKind::NeedsAttention,
                delivery_sequence: self.terminal_delivery_sequence
            }
        }

        transition MarkRetryScheduledNeedsAttention {
            on input MarkNeedsAttention { observed_at_ms }
            guard {
                self.lifecycle_phase == Phase::RetryScheduled
                && observed_at_ms > 0
            }
            update {
                self.terminal_kind = Some(DetachedJobTerminalKind::NeedsAttention);
                self.terminal_delivery_sequence = self.delivery_sequence + 1;
                self.delivery_sequence += 1;
                self.end_host_event = DetachedJobEndHostEvent::NotEmitted;
            }
            to NeedsAttention
            emit TerminalCommitted {
                job_id: self.job_id,
                terminal_kind: DetachedJobTerminalKind::NeedsAttention,
                delivery_sequence: self.terminal_delivery_sequence
            }
        }

        transition ApplySucceededDelivery {
            on input MarkDeliveryApplied { delivery_id, delivery_sequence }
            guard {
                self.lifecycle_phase == Phase::Succeeded
                && delivery_id == "terminal"
                && self.terminal_delivery_applied == false
                && delivery_sequence == self.terminal_delivery_sequence
            }
            update {
                self.terminal_delivery_applied = true;
            }
            to Succeeded
            emit DeliveryApplied { delivery_id: delivery_id, delivery_sequence: delivery_sequence }
        }

        transition ApplyFailedDelivery {
            on input MarkDeliveryApplied { delivery_id, delivery_sequence }
            guard {
                self.lifecycle_phase == Phase::Failed
                && delivery_id == "terminal"
                && self.terminal_delivery_applied == false
                && delivery_sequence == self.terminal_delivery_sequence
            }
            update {
                self.terminal_delivery_applied = true;
            }
            to Failed
            emit DeliveryApplied { delivery_id: delivery_id, delivery_sequence: delivery_sequence }
        }

        transition ApplyCancelledDelivery {
            on input MarkDeliveryApplied { delivery_id, delivery_sequence }
            guard {
                self.lifecycle_phase == Phase::Cancelled
                && delivery_id == "terminal"
                && self.terminal_delivery_applied == false
                && delivery_sequence == self.terminal_delivery_sequence
            }
            update {
                self.terminal_delivery_applied = true;
            }
            to Cancelled
            emit DeliveryApplied { delivery_id: delivery_id, delivery_sequence: delivery_sequence }
        }

        transition ApplyWorkerLostDelivery {
            on input MarkDeliveryApplied { delivery_id, delivery_sequence }
            guard {
                self.lifecycle_phase == Phase::WorkerLost
                && delivery_id == "terminal"
                && self.terminal_delivery_applied == false
                && delivery_sequence == self.terminal_delivery_sequence
            }
            update {
                self.terminal_delivery_applied = true;
            }
            to WorkerLost
            emit DeliveryApplied { delivery_id: delivery_id, delivery_sequence: delivery_sequence }
        }

        transition ApplyNeedsAttentionDelivery {
            on input MarkDeliveryApplied { delivery_id, delivery_sequence }
            guard {
                self.lifecycle_phase == Phase::NeedsAttention
                && delivery_id == "terminal"
                && self.terminal_delivery_applied == false
                && delivery_sequence == self.terminal_delivery_sequence
            }
            update {
                self.terminal_delivery_applied = true;
            }
            to NeedsAttention
            emit DeliveryApplied { delivery_id: delivery_id, delivery_sequence: delivery_sequence }
        }

        transition ObserveSucceededDeliveryAlreadyApplied {
            on input MarkDeliveryApplied { delivery_id, delivery_sequence }
            guard {
                self.lifecycle_phase == Phase::Succeeded
                && delivery_id == "terminal"
                && self.terminal_delivery_applied
                && delivery_sequence == self.terminal_delivery_sequence
            }
            update {}
            to Succeeded
            emit DeliveryApplied { delivery_id: delivery_id, delivery_sequence: delivery_sequence }
        }

        transition ObserveFailedDeliveryAlreadyApplied {
            on input MarkDeliveryApplied { delivery_id, delivery_sequence }
            guard {
                self.lifecycle_phase == Phase::Failed
                && delivery_id == "terminal"
                && self.terminal_delivery_applied
                && delivery_sequence == self.terminal_delivery_sequence
            }
            update {}
            to Failed
            emit DeliveryApplied { delivery_id: delivery_id, delivery_sequence: delivery_sequence }
        }

        transition ObserveCancelledDeliveryAlreadyApplied {
            on input MarkDeliveryApplied { delivery_id, delivery_sequence }
            guard {
                self.lifecycle_phase == Phase::Cancelled
                && delivery_id == "terminal"
                && self.terminal_delivery_applied
                && delivery_sequence == self.terminal_delivery_sequence
            }
            update {}
            to Cancelled
            emit DeliveryApplied { delivery_id: delivery_id, delivery_sequence: delivery_sequence }
        }

        transition ObserveWorkerLostDeliveryAlreadyApplied {
            on input MarkDeliveryApplied { delivery_id, delivery_sequence }
            guard {
                self.lifecycle_phase == Phase::WorkerLost
                && delivery_id == "terminal"
                && self.terminal_delivery_applied
                && delivery_sequence == self.terminal_delivery_sequence
            }
            update {}
            to WorkerLost
            emit DeliveryApplied { delivery_id: delivery_id, delivery_sequence: delivery_sequence }
        }

        transition ObserveNeedsAttentionDeliveryAlreadyApplied {
            on input MarkDeliveryApplied { delivery_id, delivery_sequence }
            guard {
                self.lifecycle_phase == Phase::NeedsAttention
                && delivery_id == "terminal"
                && self.terminal_delivery_applied
                && delivery_sequence == self.terminal_delivery_sequence
            }
            update {}
            to NeedsAttention
            emit DeliveryApplied { delivery_id: delivery_id, delivery_sequence: delivery_sequence }
        }

        transition ApplyRunningNotificationDelivery {
            on input MarkDeliveryApplied { delivery_id, delivery_sequence }
            guard {
                self.lifecycle_phase == Phase::Running
                && self.notification_ids.contains(delivery_id)
                && self.notification_applied.contains(delivery_id) == false
                && self.notification_sequences.get_cloned(delivery_id).get("value") == delivery_sequence
            }
            update {
                self.notification_applied.insert(delivery_id);
            }
            to Running
            emit DeliveryApplied { delivery_id: delivery_id, delivery_sequence: delivery_sequence }
        }

        transition ApplyWaitingExternalNotificationDelivery {
            on input MarkDeliveryApplied { delivery_id, delivery_sequence }
            guard {
                self.lifecycle_phase == Phase::WaitingExternal
                && self.notification_ids.contains(delivery_id)
                && self.notification_applied.contains(delivery_id) == false
                && self.notification_sequences.get_cloned(delivery_id).get("value") == delivery_sequence
            }
            update {
                self.notification_applied.insert(delivery_id);
            }
            to WaitingExternal
            emit DeliveryApplied { delivery_id: delivery_id, delivery_sequence: delivery_sequence }
        }

        transition ApplyLossObservedNotificationDelivery {
            on input MarkDeliveryApplied { delivery_id, delivery_sequence }
            guard {
                self.lifecycle_phase == Phase::LossObserved
                && self.notification_ids.contains(delivery_id)
                && self.notification_applied.contains(delivery_id) == false
                && self.notification_sequences.get_cloned(delivery_id).get("value") == delivery_sequence
            }
            update {
                self.notification_applied.insert(delivery_id);
            }
            to LossObserved
            emit DeliveryApplied { delivery_id: delivery_id, delivery_sequence: delivery_sequence }
        }

        transition ApplyRetryScheduledNotificationDelivery {
            on input MarkDeliveryApplied { delivery_id, delivery_sequence }
            guard {
                self.lifecycle_phase == Phase::RetryScheduled
                && self.notification_ids.contains(delivery_id)
                && self.notification_applied.contains(delivery_id) == false
                && self.notification_sequences.get_cloned(delivery_id).get("value") == delivery_sequence
            }
            update {
                self.notification_applied.insert(delivery_id);
            }
            to RetryScheduled
            emit DeliveryApplied { delivery_id: delivery_id, delivery_sequence: delivery_sequence }
        }

        transition ApplySucceededNotificationDelivery {
            on input MarkDeliveryApplied { delivery_id, delivery_sequence }
            guard {
                self.lifecycle_phase == Phase::Succeeded
                && self.notification_ids.contains(delivery_id)
                && self.notification_applied.contains(delivery_id) == false
                && self.notification_sequences.get_cloned(delivery_id).get("value") == delivery_sequence
            }
            update {
                self.notification_applied.insert(delivery_id);
            }
            to Succeeded
            emit DeliveryApplied { delivery_id: delivery_id, delivery_sequence: delivery_sequence }
        }

        transition ApplyFailedNotificationDelivery {
            on input MarkDeliveryApplied { delivery_id, delivery_sequence }
            guard {
                self.lifecycle_phase == Phase::Failed
                && self.notification_ids.contains(delivery_id)
                && self.notification_applied.contains(delivery_id) == false
                && self.notification_sequences.get_cloned(delivery_id).get("value") == delivery_sequence
            }
            update {
                self.notification_applied.insert(delivery_id);
            }
            to Failed
            emit DeliveryApplied { delivery_id: delivery_id, delivery_sequence: delivery_sequence }
        }

        transition ApplyCancelledNotificationDelivery {
            on input MarkDeliveryApplied { delivery_id, delivery_sequence }
            guard {
                self.lifecycle_phase == Phase::Cancelled
                && self.notification_ids.contains(delivery_id)
                && self.notification_applied.contains(delivery_id) == false
                && self.notification_sequences.get_cloned(delivery_id).get("value") == delivery_sequence
            }
            update {
                self.notification_applied.insert(delivery_id);
            }
            to Cancelled
            emit DeliveryApplied { delivery_id: delivery_id, delivery_sequence: delivery_sequence }
        }

        transition ApplyWorkerLostNotificationDelivery {
            on input MarkDeliveryApplied { delivery_id, delivery_sequence }
            guard {
                self.lifecycle_phase == Phase::WorkerLost
                && self.notification_ids.contains(delivery_id)
                && self.notification_applied.contains(delivery_id) == false
                && self.notification_sequences.get_cloned(delivery_id).get("value") == delivery_sequence
            }
            update {
                self.notification_applied.insert(delivery_id);
            }
            to WorkerLost
            emit DeliveryApplied { delivery_id: delivery_id, delivery_sequence: delivery_sequence }
        }

        transition ApplyNeedsAttentionNotificationDelivery {
            on input MarkDeliveryApplied { delivery_id, delivery_sequence }
            guard {
                self.lifecycle_phase == Phase::NeedsAttention
                && self.notification_ids.contains(delivery_id)
                && self.notification_applied.contains(delivery_id) == false
                && self.notification_sequences.get_cloned(delivery_id).get("value") == delivery_sequence
            }
            update {
                self.notification_applied.insert(delivery_id);
            }
            to NeedsAttention
            emit DeliveryApplied { delivery_id: delivery_id, delivery_sequence: delivery_sequence }
        }

        transition ObserveRunningNotificationDeliveryAlreadyApplied {
            on input MarkDeliveryApplied { delivery_id, delivery_sequence }
            guard {
                self.lifecycle_phase == Phase::Running
                && self.notification_ids.contains(delivery_id)
                && self.notification_applied.contains(delivery_id)
                && self.notification_sequences.get_cloned(delivery_id).get("value") == delivery_sequence
            }
            update {}
            to Running
            emit DeliveryApplied { delivery_id: delivery_id, delivery_sequence: delivery_sequence }
        }

        transition ObserveWaitingExternalNotificationDeliveryAlreadyApplied {
            on input MarkDeliveryApplied { delivery_id, delivery_sequence }
            guard {
                self.lifecycle_phase == Phase::WaitingExternal
                && self.notification_ids.contains(delivery_id)
                && self.notification_applied.contains(delivery_id)
                && self.notification_sequences.get_cloned(delivery_id).get("value") == delivery_sequence
            }
            update {}
            to WaitingExternal
            emit DeliveryApplied { delivery_id: delivery_id, delivery_sequence: delivery_sequence }
        }

        transition ObserveLossObservedNotificationDeliveryAlreadyApplied {
            on input MarkDeliveryApplied { delivery_id, delivery_sequence }
            guard {
                self.lifecycle_phase == Phase::LossObserved
                && self.notification_ids.contains(delivery_id)
                && self.notification_applied.contains(delivery_id)
                && self.notification_sequences.get_cloned(delivery_id).get("value") == delivery_sequence
            }
            update {}
            to LossObserved
            emit DeliveryApplied { delivery_id: delivery_id, delivery_sequence: delivery_sequence }
        }

        transition ObserveRetryScheduledNotificationDeliveryAlreadyApplied {
            on input MarkDeliveryApplied { delivery_id, delivery_sequence }
            guard {
                self.lifecycle_phase == Phase::RetryScheduled
                && self.notification_ids.contains(delivery_id)
                && self.notification_applied.contains(delivery_id)
                && self.notification_sequences.get_cloned(delivery_id).get("value") == delivery_sequence
            }
            update {}
            to RetryScheduled
            emit DeliveryApplied { delivery_id: delivery_id, delivery_sequence: delivery_sequence }
        }

        transition ObserveSucceededNotificationDeliveryAlreadyApplied {
            on input MarkDeliveryApplied { delivery_id, delivery_sequence }
            guard {
                self.lifecycle_phase == Phase::Succeeded
                && self.notification_ids.contains(delivery_id)
                && self.notification_applied.contains(delivery_id)
                && self.notification_sequences.get_cloned(delivery_id).get("value") == delivery_sequence
            }
            update {}
            to Succeeded
            emit DeliveryApplied { delivery_id: delivery_id, delivery_sequence: delivery_sequence }
        }

        transition ObserveFailedNotificationDeliveryAlreadyApplied {
            on input MarkDeliveryApplied { delivery_id, delivery_sequence }
            guard {
                self.lifecycle_phase == Phase::Failed
                && self.notification_ids.contains(delivery_id)
                && self.notification_applied.contains(delivery_id)
                && self.notification_sequences.get_cloned(delivery_id).get("value") == delivery_sequence
            }
            update {}
            to Failed
            emit DeliveryApplied { delivery_id: delivery_id, delivery_sequence: delivery_sequence }
        }

        transition ObserveCancelledNotificationDeliveryAlreadyApplied {
            on input MarkDeliveryApplied { delivery_id, delivery_sequence }
            guard {
                self.lifecycle_phase == Phase::Cancelled
                && self.notification_ids.contains(delivery_id)
                && self.notification_applied.contains(delivery_id)
                && self.notification_sequences.get_cloned(delivery_id).get("value") == delivery_sequence
            }
            update {}
            to Cancelled
            emit DeliveryApplied { delivery_id: delivery_id, delivery_sequence: delivery_sequence }
        }

        transition ObserveWorkerLostNotificationDeliveryAlreadyApplied {
            on input MarkDeliveryApplied { delivery_id, delivery_sequence }
            guard {
                self.lifecycle_phase == Phase::WorkerLost
                && self.notification_ids.contains(delivery_id)
                && self.notification_applied.contains(delivery_id)
                && self.notification_sequences.get_cloned(delivery_id).get("value") == delivery_sequence
            }
            update {}
            to WorkerLost
            emit DeliveryApplied { delivery_id: delivery_id, delivery_sequence: delivery_sequence }
        }

        transition ObserveNeedsAttentionNotificationDeliveryAlreadyApplied {
            on input MarkDeliveryApplied { delivery_id, delivery_sequence }
            guard {
                self.lifecycle_phase == Phase::NeedsAttention
                && self.notification_ids.contains(delivery_id)
                && self.notification_applied.contains(delivery_id)
                && self.notification_sequences.get_cloned(delivery_id).get("value") == delivery_sequence
            }
            update {}
            to NeedsAttention
            emit DeliveryApplied { delivery_id: delivery_id, delivery_sequence: delivery_sequence }
        }

        // A queued job that a limit on running jobs holds back records the
        // scope of that limit. The job stays queued; the claim clears it.
        transition HoldQueuedForCapacity {
            on input HoldForCapacity { scope }
            guard {
                self.lifecycle_phase == Phase::Queued
                && scope != DetachedJobCapacityWait::NotWaiting
            }
            update {
                self.capacity_wait = scope;
            }
            to Queued
            emit CapacityHoldRecorded { scope: scope }
        }

        // `RequestCancelForArchivedOrigin` is `RequestCancel` with a cause:
        // the same guards, phases and effects as the `RequestCancel` arms.
        // The request that sets `cancel_requested` also records the cause;
        // a job whose cancel was already requested keeps the cause (or the
        // absence of one) that first request left, which is why the arms
        // for a retry-scheduled and a loss-observed job are split by it.
        transition RequestCancelForArchivedOriginRunning {
            on input RequestCancelForArchivedOrigin
            guard {
                self.lifecycle_phase == Phase::Running
                && self.cancel_requested == false
            }
            update {
                self.cancel_requested = true;
                self.cancel_cause = Some(DetachedJobCancelCause::OriginSessionArchived);
            }
            to Running
            emit CancelRequested
        }

        transition RequestCancelForArchivedOriginWaitingExternal {
            on input RequestCancelForArchivedOrigin
            guard {
                self.lifecycle_phase == Phase::WaitingExternal
                && self.cancel_requested == false
            }
            update {
                self.cancel_requested = true;
                self.cancel_cause = Some(DetachedJobCancelCause::OriginSessionArchived);
            }
            to WaitingExternal
            emit CancelRequested
        }

        transition RequestCancelForArchivedOriginAlreadyRequestedRunning {
            on input RequestCancelForArchivedOrigin
            guard {
                self.lifecycle_phase == Phase::Running
                && self.cancel_requested
            }
            update {}
            to Running
            emit CancelRequested
        }

        transition RequestCancelForArchivedOriginAlreadyRequestedWaitingExternal {
            on input RequestCancelForArchivedOrigin
            guard {
                self.lifecycle_phase == Phase::WaitingExternal
                && self.cancel_requested
            }
            update {}
            to WaitingExternal
            emit CancelRequested
        }

        transition RequestCancelForArchivedOriginAlreadyCancelled {
            on input RequestCancelForArchivedOrigin
            guard {
                self.lifecycle_phase == Phase::Cancelled
            }
            update {}
            to Cancelled
            emit CancelRequested
        }

        transition RequestCancelForArchivedOriginQueued {
            on input RequestCancelForArchivedOrigin
            guard {
                self.lifecycle_phase == Phase::Queued
            }
            update {
                self.cancel_requested = true;
                self.cancel_cause = Some(DetachedJobCancelCause::OriginSessionArchived);
                self.terminal_kind = Some(DetachedJobTerminalKind::Cancelled);
                self.terminal_delivery_sequence = self.delivery_sequence + 1;
                self.delivery_sequence += 1;
                self.capacity_wait = DetachedJobCapacityWait::NotWaiting;
                self.end_host_event = DetachedJobEndHostEvent::NotEmitted;
            }
            to Cancelled
            emit TerminalCommitted {
                job_id: self.job_id,
                terminal_kind: DetachedJobTerminalKind::Cancelled,
                delivery_sequence: self.terminal_delivery_sequence
            }
        }

        transition RequestCancelForArchivedOriginRetryScheduled {
            on input RequestCancelForArchivedOrigin
            guard {
                self.lifecycle_phase == Phase::RetryScheduled
                && self.cancel_requested == false
            }
            update {
                self.cancel_requested = true;
                self.cancel_cause = Some(DetachedJobCancelCause::OriginSessionArchived);
                self.terminal_kind = Some(DetachedJobTerminalKind::Cancelled);
                self.terminal_delivery_sequence = self.delivery_sequence + 1;
                self.delivery_sequence += 1;
                self.end_host_event = DetachedJobEndHostEvent::NotEmitted;
            }
            to Cancelled
            emit TerminalCommitted {
                job_id: self.job_id,
                terminal_kind: DetachedJobTerminalKind::Cancelled,
                delivery_sequence: self.terminal_delivery_sequence
            }
        }

        transition RequestCancelForArchivedOriginLossObserved {
            on input RequestCancelForArchivedOrigin
            guard {
                self.lifecycle_phase == Phase::LossObserved
                && self.cancel_requested == false
            }
            update {
                self.cancel_requested = true;
                self.cancel_cause = Some(DetachedJobCancelCause::OriginSessionArchived);
                self.terminal_kind = Some(DetachedJobTerminalKind::Cancelled);
                self.terminal_delivery_sequence = self.delivery_sequence + 1;
                self.delivery_sequence += 1;
                self.end_host_event = DetachedJobEndHostEvent::NotEmitted;
            }
            to Cancelled
            emit TerminalCommitted {
                job_id: self.job_id,
                terminal_kind: DetachedJobTerminalKind::Cancelled,
                delivery_sequence: self.terminal_delivery_sequence
            }
        }

        // A job whose cancel was requested before its worker was lost is
        // ended the same way, and keeps what that earlier request recorded.
        transition RequestCancelForArchivedOriginAlreadyRequestedRetryScheduled {
            on input RequestCancelForArchivedOrigin
            guard {
                self.lifecycle_phase == Phase::RetryScheduled
                && self.cancel_requested
            }
            update {
                self.terminal_kind = Some(DetachedJobTerminalKind::Cancelled);
                self.terminal_delivery_sequence = self.delivery_sequence + 1;
                self.delivery_sequence += 1;
                self.end_host_event = DetachedJobEndHostEvent::NotEmitted;
            }
            to Cancelled
            emit TerminalCommitted {
                job_id: self.job_id,
                terminal_kind: DetachedJobTerminalKind::Cancelled,
                delivery_sequence: self.terminal_delivery_sequence
            }
        }

        transition RequestCancelForArchivedOriginAlreadyRequestedLossObserved {
            on input RequestCancelForArchivedOrigin
            guard {
                self.lifecycle_phase == Phase::LossObserved
                && self.cancel_requested
            }
            update {
                self.terminal_kind = Some(DetachedJobTerminalKind::Cancelled);
                self.terminal_delivery_sequence = self.delivery_sequence + 1;
                self.delivery_sequence += 1;
                self.end_host_event = DetachedJobEndHostEvent::NotEmitted;
            }
            to Cancelled
            emit TerminalCommitted {
                job_id: self.job_id,
                terminal_kind: DetachedJobTerminalKind::Cancelled,
                delivery_sequence: self.terminal_delivery_sequence
            }
        }

        transition RecordSucceededEndHostEventEmitted {
            on input RecordEndHostEventEmitted
            guard {
                self.lifecycle_phase == Phase::Succeeded
                && self.end_host_event == DetachedJobEndHostEvent::NotEmitted
            }
            update {
                self.end_host_event = DetachedJobEndHostEvent::Emitted;
            }
            to Succeeded
            emit EndHostEventRecorded
        }

        transition ObserveSucceededEndHostEventRecordedBefore {
            on input RecordEndHostEventEmitted
            guard {
                self.lifecycle_phase == Phase::Succeeded
                && self.end_host_event == DetachedJobEndHostEvent::Emitted
            }
            update {}
            to Succeeded
            emit EndHostEventRecordedBefore
        }

        transition ObserveSucceededEndHostEventUntracked {
            on input RecordEndHostEventEmitted
            guard {
                self.lifecycle_phase == Phase::Succeeded
                && self.end_host_event == DetachedJobEndHostEvent::Untracked
            }
            update {}
            to Succeeded
            emit EndHostEventUntracked
        }

        transition RecordFailedEndHostEventEmitted {
            on input RecordEndHostEventEmitted
            guard {
                self.lifecycle_phase == Phase::Failed
                && self.end_host_event == DetachedJobEndHostEvent::NotEmitted
            }
            update {
                self.end_host_event = DetachedJobEndHostEvent::Emitted;
            }
            to Failed
            emit EndHostEventRecorded
        }

        transition ObserveFailedEndHostEventRecordedBefore {
            on input RecordEndHostEventEmitted
            guard {
                self.lifecycle_phase == Phase::Failed
                && self.end_host_event == DetachedJobEndHostEvent::Emitted
            }
            update {}
            to Failed
            emit EndHostEventRecordedBefore
        }

        transition ObserveFailedEndHostEventUntracked {
            on input RecordEndHostEventEmitted
            guard {
                self.lifecycle_phase == Phase::Failed
                && self.end_host_event == DetachedJobEndHostEvent::Untracked
            }
            update {}
            to Failed
            emit EndHostEventUntracked
        }

        transition RecordCancelledEndHostEventEmitted {
            on input RecordEndHostEventEmitted
            guard {
                self.lifecycle_phase == Phase::Cancelled
                && self.end_host_event == DetachedJobEndHostEvent::NotEmitted
            }
            update {
                self.end_host_event = DetachedJobEndHostEvent::Emitted;
            }
            to Cancelled
            emit EndHostEventRecorded
        }

        transition ObserveCancelledEndHostEventRecordedBefore {
            on input RecordEndHostEventEmitted
            guard {
                self.lifecycle_phase == Phase::Cancelled
                && self.end_host_event == DetachedJobEndHostEvent::Emitted
            }
            update {}
            to Cancelled
            emit EndHostEventRecordedBefore
        }

        transition ObserveCancelledEndHostEventUntracked {
            on input RecordEndHostEventEmitted
            guard {
                self.lifecycle_phase == Phase::Cancelled
                && self.end_host_event == DetachedJobEndHostEvent::Untracked
            }
            update {}
            to Cancelled
            emit EndHostEventUntracked
        }

        transition RecordWorkerLostEndHostEventEmitted {
            on input RecordEndHostEventEmitted
            guard {
                self.lifecycle_phase == Phase::WorkerLost
                && self.end_host_event == DetachedJobEndHostEvent::NotEmitted
            }
            update {
                self.end_host_event = DetachedJobEndHostEvent::Emitted;
            }
            to WorkerLost
            emit EndHostEventRecorded
        }

        transition ObserveWorkerLostEndHostEventRecordedBefore {
            on input RecordEndHostEventEmitted
            guard {
                self.lifecycle_phase == Phase::WorkerLost
                && self.end_host_event == DetachedJobEndHostEvent::Emitted
            }
            update {}
            to WorkerLost
            emit EndHostEventRecordedBefore
        }

        transition ObserveWorkerLostEndHostEventUntracked {
            on input RecordEndHostEventEmitted
            guard {
                self.lifecycle_phase == Phase::WorkerLost
                && self.end_host_event == DetachedJobEndHostEvent::Untracked
            }
            update {}
            to WorkerLost
            emit EndHostEventUntracked
        }

        transition RecordNeedsAttentionEndHostEventEmitted {
            on input RecordEndHostEventEmitted
            guard {
                self.lifecycle_phase == Phase::NeedsAttention
                && self.end_host_event == DetachedJobEndHostEvent::NotEmitted
            }
            update {
                self.end_host_event = DetachedJobEndHostEvent::Emitted;
            }
            to NeedsAttention
            emit EndHostEventRecorded
        }

        transition ObserveNeedsAttentionEndHostEventRecordedBefore {
            on input RecordEndHostEventEmitted
            guard {
                self.lifecycle_phase == Phase::NeedsAttention
                && self.end_host_event == DetachedJobEndHostEvent::Emitted
            }
            update {}
            to NeedsAttention
            emit EndHostEventRecordedBefore
        }

        transition ObserveNeedsAttentionEndHostEventUntracked {
            on input RecordEndHostEventEmitted
            guard {
                self.lifecycle_phase == Phase::NeedsAttention
                && self.end_host_event == DetachedJobEndHostEvent::Untracked
            }
            update {}
            to NeedsAttention
            emit EndHostEventUntracked
        }

        transition RecordSucceededEndTakenByCompletedRun {
            on input RecordEndTakenByCompletedRun
            guard {
                self.lifecycle_phase == Phase::Succeeded
                && self.end_taken_by_completed_run == false
            }
            update {
                self.end_taken_by_completed_run = true;
            }
            to Succeeded
            emit EndTakenByCompletedRunRecorded
        }

        transition ObserveSucceededEndTakenByCompletedRunBefore {
            on input RecordEndTakenByCompletedRun
            guard {
                self.lifecycle_phase == Phase::Succeeded
                && self.end_taken_by_completed_run == true
            }
            update {}
            to Succeeded
            emit EndTakenByCompletedRunRecorded
        }

        transition RecordFailedEndTakenByCompletedRun {
            on input RecordEndTakenByCompletedRun
            guard {
                self.lifecycle_phase == Phase::Failed
                && self.end_taken_by_completed_run == false
            }
            update {
                self.end_taken_by_completed_run = true;
            }
            to Failed
            emit EndTakenByCompletedRunRecorded
        }

        transition ObserveFailedEndTakenByCompletedRunBefore {
            on input RecordEndTakenByCompletedRun
            guard {
                self.lifecycle_phase == Phase::Failed
                && self.end_taken_by_completed_run == true
            }
            update {}
            to Failed
            emit EndTakenByCompletedRunRecorded
        }

        transition RecordCancelledEndTakenByCompletedRun {
            on input RecordEndTakenByCompletedRun
            guard {
                self.lifecycle_phase == Phase::Cancelled
                && self.end_taken_by_completed_run == false
            }
            update {
                self.end_taken_by_completed_run = true;
            }
            to Cancelled
            emit EndTakenByCompletedRunRecorded
        }

        transition ObserveCancelledEndTakenByCompletedRunBefore {
            on input RecordEndTakenByCompletedRun
            guard {
                self.lifecycle_phase == Phase::Cancelled
                && self.end_taken_by_completed_run == true
            }
            update {}
            to Cancelled
            emit EndTakenByCompletedRunRecorded
        }

        transition RecordWorkerLostEndTakenByCompletedRun {
            on input RecordEndTakenByCompletedRun
            guard {
                self.lifecycle_phase == Phase::WorkerLost
                && self.end_taken_by_completed_run == false
            }
            update {
                self.end_taken_by_completed_run = true;
            }
            to WorkerLost
            emit EndTakenByCompletedRunRecorded
        }

        transition ObserveWorkerLostEndTakenByCompletedRunBefore {
            on input RecordEndTakenByCompletedRun
            guard {
                self.lifecycle_phase == Phase::WorkerLost
                && self.end_taken_by_completed_run == true
            }
            update {}
            to WorkerLost
            emit EndTakenByCompletedRunRecorded
        }

        transition RecordNeedsAttentionEndTakenByCompletedRun {
            on input RecordEndTakenByCompletedRun
            guard {
                self.lifecycle_phase == Phase::NeedsAttention
                && self.end_taken_by_completed_run == false
            }
            update {
                self.end_taken_by_completed_run = true;
            }
            to NeedsAttention
            emit EndTakenByCompletedRunRecorded
        }

        transition ObserveNeedsAttentionEndTakenByCompletedRunBefore {
            on input RecordEndTakenByCompletedRun
            guard {
                self.lifecycle_phase == Phase::NeedsAttention
                && self.end_taken_by_completed_run == true
            }
            update {}
            to NeedsAttention
            emit EndTakenByCompletedRunRecorded
        }
    }
}
