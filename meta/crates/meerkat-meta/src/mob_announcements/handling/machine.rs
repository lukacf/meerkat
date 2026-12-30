//! Handling starts at admission. Core owns the input and its receipt,
//! AnnouncementBatchMachine owns delivery. Only this machine may propose a
//! handling read, apply it to a durable record and direct the resulting
//! item movements after admission. Each command is local to one transaction.

#![allow(
    clippy::assign_op_pattern,
    reason = "The DSL emits complete assignments for generated counters"
)]

use meerkat_machine_dsl::machine;

machine! {
    machine AnnouncementHandlingMachine {
        version: 1,
        rust: "meerkat_meta" / "announcement_handling",
        state {
            lifecycle_phase: HandlingPhase,
            held_cause: bool,
            remaining: u64,
        }
        init(Pending) { held_cause = false, remaining = 0, }
        terminal [Proposed, Settled]
        phase HandlingPhase {
            Pending, Reading, Deferred, Proposed, Committing,
            Handled, Unverified, Unknown, Inspecting, Unhandled, Settled,
        }
        input HandlingInput {
            Success { opaque: bool, resumed: bool },
            Failure { opaque: bool, resumed: bool },
            OutcomeUnknown,
            CallbackPending,
            Unavailable,
            Unsupported,
            PendingReceipt,
            Consumed,
            Absorbed,
            Retired,
            Stopped,
            Destroyed,
            Cancelled,
            Exhausted,
            NeverExecuted,
            RequeueExpired,
            Reset,
            ToolProcessInterrupted,
            ResumeRefused,
            ResumedRunFailed,
            BeginProbe { peer: bool, limit: u64 },
            Recheck { expired: bool },
            BeginCommit,
            RecordHandled,
            RecordUnverified,
            RecordUnknown,
            Again,
            RecordFailure { held: bool },
            Gone,
            NotRetained,
            Report,
            Hold,
            Redeliver { count: u64, limit: u64 },
            Finish,
        }
        effect HandlingEffect {
            Confirmed,
            Opaque,
            Failed,
            HeldFailure,
            Wait,
            Unverified,
            Read,
            Follow,
            Repeat,
            Unchanged,
            Accept,
            Save,
            Schedule,
            InspectItems,
            Skip,
            Gap,
            HoldItem,
            Requeue,
        }
        disposition Confirmed => local seam SurfaceResultAlignment,
        disposition Opaque => local seam SurfaceResultAlignment,
        disposition Failed => local seam SurfaceResultAlignment,
        disposition HeldFailure => local seam SurfaceResultAlignment,
        disposition Wait => local seam OwnerRealizationPlusFeedback,
        disposition Unverified => local seam SurfaceResultAlignment,
        disposition Read => local seam OwnerRealizationPlusFeedback,
        disposition Follow => local seam OwnerRealizationPlusFeedback,
        disposition Repeat => local seam SurfaceResultAlignment,
        disposition Unchanged => local seam SurfaceResultAlignment,
        disposition Accept => local seam OwnerRealizationPlusFeedback,
        disposition Save => local seam OwnerRealizationOnly,
        disposition Schedule => local seam OwnerRealizationOnly,
        disposition InspectItems => local seam OwnerRealizationPlusFeedback,
        disposition Skip => local seam OwnerRealizationOnly,
        disposition Gap => local seam OwnerRealizationOnly,
        disposition HoldItem => local seam OwnerRealizationOnly,
        disposition Requeue => local seam OwnerRealizationOnly,

        invariant holds_require_failure {
            !self.held_cause || self.lifecycle_phase == Phase::Inspecting
        }

        // A probe consults one peer or follows a bounded local chain.
        // The observation cannot replenish the remaining reads.
        transition ProbePeer {
            on input BeginProbe { peer, limit }
            guard { self.lifecycle_phase == Phase::Pending && peer }
            update { self.remaining = 0; }
            to Reading
            emit Read
        }
        transition ProbeLocal {
            on input BeginProbe { peer, limit }
            guard { self.lifecycle_phase == Phase::Pending && !peer }
            update { self.remaining = limit; }
            to Reading
            emit Read
        }

        // The observed outcome can qualify a receipt. A receipt can predate
        // the final outcome, and an unrecognized one can never certify success.
        transition SuccessWithoutConflict {
            on input Success { opaque, resumed }
            guard { self.lifecycle_phase == Phase::Reading }
            guard { !opaque && !resumed }
            to Proposed
            emit Confirmed
        }
        transition SuccessBesideUnknown {
            on input Success { opaque, resumed }
            guard { self.lifecycle_phase == Phase::Reading }
            guard { opaque }
            to Proposed
            emit Opaque
        }
        transition SuccessBesideResumeFailure {
            on input Success { opaque, resumed }
            guard { self.lifecycle_phase == Phase::Reading }
            guard { !opaque && resumed }
            to Proposed
            emit Opaque
        }
        transition FailureWithoutConflict {
            on input Failure { opaque, resumed }
            guard { self.lifecycle_phase == Phase::Reading }
            guard { !opaque && !resumed }
            to Proposed
            emit Failed
        }
        transition FailureBesideUnknown {
            on input Failure { opaque, resumed }
            guard { self.lifecycle_phase == Phase::Reading }
            guard { opaque }
            to Proposed
            emit Opaque
        }
        transition FailureBesideResumeFailure {
            on input Failure { opaque, resumed }
            guard { self.lifecycle_phase == Phase::Reading }
            guard { !opaque && resumed }
            to Proposed
            emit HeldFailure
        }
        transition RecoveryUncertain {
            on input OutcomeUnknown
            guard { self.lifecycle_phase == Phase::Reading }
            to Proposed
            emit HeldFailure
        }
        transition WaitForCallback {
            on input CallbackPending
            guard { self.lifecycle_phase == Phase::Reading }
            to Deferred
            emit Wait
        }
        transition RecheckReceipt {
            on input Unavailable
            guard { self.lifecycle_phase == Phase::Reading }
            to Deferred
            emit Wait
        }
        transition UnsupportedEvidence {
            on input Unsupported
            guard { self.lifecycle_phase == Phase::Reading }
            to Proposed
            emit Opaque
        }
        transition AwaitReceipt {
            on input PendingReceipt
            guard { self.lifecycle_phase == Phase::Reading }
            to Deferred
            emit Wait
        }
        // The following inputs require positive evidence of no receipt.
        transition ConsumedOnAdmission {
            on input Consumed
            guard { self.lifecycle_phase == Phase::Reading }
            to Proposed
            emit Unverified
        }
        transition AfterRetired {
            on input Retired
            guard { self.lifecycle_phase == Phase::Reading }
            to Proposed
            emit Failed
        }
        transition AfterStopped {
            on input Stopped
            guard { self.lifecycle_phase == Phase::Reading }
            to Proposed
            emit Failed
        }
        transition AfterDestroyed {
            on input Destroyed
            guard { self.lifecycle_phase == Phase::Reading }
            to Proposed
            emit Failed
        }
        transition AfterCancelled {
            on input Cancelled
            guard { self.lifecycle_phase == Phase::Reading }
            to Proposed
            emit Failed
        }
        transition AfterExhausted {
            on input Exhausted
            guard { self.lifecycle_phase == Phase::Reading }
            to Proposed
            emit Failed
        }
        transition AfterNeverExecuted {
            on input NeverExecuted
            guard { self.lifecycle_phase == Phase::Reading }
            to Proposed
            emit Failed
        }
        transition AfterRequeueExpired {
            on input RequeueExpired
            guard { self.lifecycle_phase == Phase::Reading }
            to Proposed
            emit Failed
        }
        transition AfterReset {
            on input Reset
            guard { self.lifecycle_phase == Phase::Reading }
            to Proposed
            emit HeldFailure
        }
        transition AfterToolProcessInterrupted {
            on input ToolProcessInterrupted
            guard { self.lifecycle_phase == Phase::Reading }
            to Proposed
            emit HeldFailure
        }
        transition AfterResumeRefused {
            on input ResumeRefused
            guard { self.lifecycle_phase == Phase::Reading }
            to Proposed
            emit HeldFailure
        }
        transition AfterResumedRunFailed {
            on input ResumedRunFailed
            guard { self.lifecycle_phase == Phase::Reading }
            to Proposed
            emit HeldFailure
        }
        transition FollowLocal {
            on input Absorbed
            guard { self.lifecycle_phase == Phase::Reading && self.remaining > 0 }
            update { self.remaining = self.remaining - 1; }
            to Reading
            emit Follow
        }
        transition StopChain {
            on input Absorbed
            guard { self.lifecycle_phase == Phase::Reading && self.remaining == 0 }
            to Proposed
            emit Opaque
        }
        transition RetentionPassed {
            on input Recheck { expired }
            guard { self.lifecycle_phase == Phase::Deferred }
            guard { expired }
            to Proposed
            emit Opaque
        }
        transition TryAgain {
            on input Recheck { expired }
            guard { self.lifecycle_phase == Phase::Deferred }
            guard { !expired }
            to Proposed
            emit Repeat
        }
        // Commit a HandlingRead command against the current durable record.
        // A duplicate cannot reissue an item effect or extend the deadline.
        transition ObserveFinal {
            on input BeginCommit
            guard { self.lifecycle_phase == Phase::Handled || self.lifecycle_phase == Phase::Unverified || self.lifecycle_phase == Phase::Unknown || self.lifecycle_phase == Phase::Unhandled }
            update { self.held_cause = false; }
            to Settled
            emit Unchanged
        }
        transition ObservePending {
            on input BeginCommit
            guard { self.lifecycle_phase == Phase::Pending }
            to Committing
            emit Accept
        }
        transition RecordHandled {
            on input RecordHandled
            guard { self.lifecycle_phase == Phase::Committing }
            to Handled
            emit Save
        }
        transition RecordUnverified {
            on input RecordUnverified
            guard { self.lifecycle_phase == Phase::Committing }
            to Unverified
            emit Save
        }
        transition RecordUnknown {
            on input RecordUnknown
            guard { self.lifecycle_phase == Phase::Committing }
            to Unknown
            emit Save
        }
        transition Reschedule {
            on input Again
            guard { self.lifecycle_phase == Phase::Committing }
            to Pending
            emit Schedule
        }
        transition ReopenOwedItems {
            on input RecordFailure { held }
            guard { self.lifecycle_phase == Phase::Committing }
            update { self.held_cause = held; }
            to Inspecting
            emit InspectItems
        }
        // One command per owed row. Policy is resolved by the source or plain
        // profile. Only a fresh unhandled receipt may initiate redelivery.
        transition ItemGone {
            on input Gone
            guard { self.lifecycle_phase == Phase::Inspecting }
            to Inspecting
            emit Skip
        }
        transition RecordGap {
            on input NotRetained
            guard { self.lifecycle_phase == Phase::Inspecting }
            to Inspecting
            emit Gap
        }
        transition ReportOnly {
            on input Report
            guard { self.lifecycle_phase == Phase::Inspecting }
            to Inspecting
            emit Skip
        }
        transition OperatorOnly {
            on input Hold
            guard { self.lifecycle_phase == Phase::Inspecting }
            to Inspecting
            emit HoldItem
        }
        transition ReplayUnsafeOrExhausted {
            on input Redeliver { count, limit }
            guard { self.lifecycle_phase == Phase::Inspecting }
            guard { self.held_cause || count >= limit }
            to Inspecting
            emit HoldItem
        }
        transition OweAgain {
            on input Redeliver { count, limit }
            guard { self.lifecycle_phase == Phase::Inspecting }
            guard { !self.held_cause && count < limit }
            to Inspecting
            emit Requeue
        }
        transition ItemsApplied {
            on input Finish
            guard { self.lifecycle_phase == Phase::Inspecting }
            update { self.held_cause = false; }
            to Unhandled
            emit Save
        }
    }
}
