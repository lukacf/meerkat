//! One synchronous attempt to install a discovered module, including retries.
//! ModuleProcess owns physical cleanup. This owner can advance after a failed
//! attempt only once its process was reaped or handed to retained cleanup.
//! A ready line is evidence for trying the swap, never a published replacement.
//! A new call must observe the same module's retained children before the
//! first attempt. Returning to the caller cannot discharge that obligation.

#![allow(
    clippy::assign_op_pattern,
    reason = "The DSL emits complete assignments for generated counters"
)]

use meerkat_machine_dsl::machine;

machine! {
    machine ModuleStartMachine {
        version: 1,
        rust: "meerkat_meta" / "module_start",
        state {
            start_phase: StartPhase,
            attempt: u64,
            budget: u64,
            report_limit: u64,
            restart_ready: bool,
        }
        init(Inspecting) {
            attempt = 0, budget = 0, report_limit = 1, restart_ready = false,
        }
        terminal [Installed, Refused, Blocked]
        phase StartPhase {
            Inspecting, Idle, Blocked, Calling, StoppingAttempt, Backoff, CheckingPrior,
            ReleasingPrior, Discarding, Publishing, Installed, Refused,
        }

        input StartInput {
            Inspect { retained: bool },
            Probe,
            Once,
            OnFailure { retries: u64, report_limit: u64 },
            Always { retries: u64, report_limit: u64 },
            Ready,
            AttemptFailed,
            CleanupOutstanding,
            AttemptStopped,
            AttemptStillOwned,
            Waited,
            Prior { present: bool },
            PriorReleased,
            PriorStillOwned,
            // The start no longer holds the candidate. A failed termination
            // transfers custody to retained cleanup until a confirmed reap.
            DiscardSettled,
            Published,
        }
        // Zero or more reporting effects followed by one executor instruction.
        effect StartEffect {
            ReadPolicy,
            CleanupBlocked,
            Starting,
            Healthy,
            Failed,
            Restarting,
            Stopped,
            FetchTools,
            Spawn,
            EndAttempt,
            Wait,
            CheckPrior,
            EndPrior,
            Discard { replacement: bool },
            Publish,
            Accept,
            Reject,
        }

        disposition ReadPolicy => local seam OwnerRealizationPlusFeedback,
        disposition CleanupBlocked => local seam SurfaceResultAlignment,
        disposition Starting => local seam SurfaceResultAlignment,
        disposition Healthy => local seam SurfaceResultAlignment,
        disposition Failed => local seam SurfaceResultAlignment,
        disposition Restarting => local seam SurfaceResultAlignment,
        disposition Stopped => local seam SurfaceResultAlignment,
        disposition FetchTools => local seam OwnerRealizationPlusFeedback,
        disposition Spawn => local seam OwnerRealizationPlusFeedback,
        disposition EndAttempt => local seam OwnerRealizationPlusFeedback,
        disposition Wait => local seam OwnerRealizationPlusFeedback,
        disposition CheckPrior => local seam OwnerRealizationPlusFeedback,
        disposition EndPrior => local seam OwnerRealizationPlusFeedback,
        disposition Discard => local seam OwnerRealizationPlusFeedback,
        disposition Publish => local seam OwnerRealizationPlusFeedback,
        disposition Accept => local seam SurfaceResultAlignment,
        disposition Reject => local seam SurfaceResultAlignment,

        helper retry_available(attempt: u64, budget: u64, report_limit: u64) -> bool {
            attempt <= budget && attempt < report_limit
        }
        invariant every_attempt_has_a_number {
            (self.start_phase == Phase::Inspecting
                || self.start_phase == Phase::Idle
                || self.start_phase == Phase::Blocked) == (self.attempt == 0)
        }
        invariant only_a_successful_restart_awaits_stop {
            self.start_phase != Phase::StoppingAttempt || self.restart_ready
        }
        invariant no_wait_without_budget {
            self.start_phase != Phase::Backoff || retry_available(self.attempt, self.budget, self.report_limit)
        }
        invariant reportable_attempt {
            self.attempt <= self.report_limit
        }

        transition CheckCleanup {
            on input Inspect { retained }
            guard { self.start_phase == Phase::Inspecting && !retained }
            to Idle
            emit ReadPolicy
        }
        transition RefuseRetainedChild {
            on input Inspect { retained }
            guard { self.start_phase == Phase::Inspecting && retained }
            to Blocked
            emit CleanupBlocked
        }
        transition Probe {
            on input Probe
            guard { self.start_phase == Phase::Idle }
            update { self.attempt = 1; }
            to Calling
            emit Starting
            emit FetchTools
        }
        transition Once {
            on input Once
            guard { self.start_phase == Phase::Idle }
            update { self.attempt = 1; }
            to Calling
            emit Starting
            emit Spawn
        }
        transition OnFailure {
            on input OnFailure { retries, report_limit }
            guard { self.start_phase == Phase::Idle && report_limit > 0 }
            update { self.attempt = 1; self.budget = retries; self.report_limit = report_limit; }
            to Calling
            emit Starting
            emit Spawn
        }
        transition Always {
            on input Always { retries, report_limit }
            guard { self.start_phase == Phase::Idle && report_limit > 0 }
            update { self.attempt = 1; self.budget = retries; self.report_limit = report_limit; self.restart_ready = true; }
            to Calling
            emit Starting
            emit Spawn
        }
        transition RestartReady {
            on input Ready
            guard { self.start_phase == Phase::Calling && self.restart_ready && retry_available(self.attempt, self.budget, self.report_limit) }
            update {}
            to StoppingAttempt
            emit Healthy
            emit Restarting
            emit EndAttempt
        }
        transition KeepCandidate {
            on input Ready
            guard { self.start_phase == Phase::Calling && (!self.restart_ready || !retry_available(self.attempt, self.budget, self.report_limit)) }
            update {}
            to CheckingPrior
            emit CheckPrior
        }
        transition RetryFailed {
            on input AttemptFailed
            guard { self.start_phase == Phase::Calling && retry_available(self.attempt, self.budget, self.report_limit) }
            update {}
            to Backoff
            emit Failed
            emit Restarting
            emit Wait
        }
        transition DeclineFailed {
            on input AttemptFailed
            guard { self.start_phase == Phase::Calling && !retry_available(self.attempt, self.budget, self.report_limit) }
            update {}
            to Refused
            emit Failed
            emit Stopped
            emit Reject
        }
        transition RestartAfterStop {
            on input AttemptStopped
            guard { self.start_phase == Phase::StoppingAttempt }
            update {}
            to Backoff
            emit Wait
        }
        // A failed wait can follow a successful kill. A previous ready
        // line cannot authorize publication or a new attempt in that case.
        transition AbandonUnconfirmedAttempt {
            on input AttemptStillOwned
            guard { self.start_phase == Phase::StoppingAttempt }
            to Discarding
            emit Failed
            emit Discard { replacement: false }
        }
        // The failed start has already returned its physical obligation
        // to retained cleanup. Do not retry beside an unconfirmed child.
        transition RejectUnsettledStart {
            on input CleanupOutstanding
            guard { self.start_phase == Phase::Calling }
            to Refused
            emit Failed
            emit Stopped
            emit Reject
        }
        transition AfterBackoff {
            on input Waited
            guard { self.start_phase == Phase::Backoff && retry_available(self.attempt, self.budget, self.report_limit) }
            update { self.attempt = self.attempt + 1; }
            to Calling
            emit Spawn
        }
        transition ReserveVacant {
            on input Prior { present }
            guard { self.start_phase == Phase::CheckingPrior && !present }
            update {}
            to Publishing
            emit Publish
        }
        transition RetirePrevious {
            on input Prior { present }
            guard { self.start_phase == Phase::CheckingPrior && present }
            update {}
            to ReleasingPrior
            emit EndPrior
        }
        transition ReserveAfterRetirement {
            on input PriorReleased
            guard { self.start_phase == Phase::ReleasingPrior }
            update {}
            to Publishing
            emit Publish
        }
        transition AbortReplacement {
            on input PriorStillOwned
            guard { self.start_phase == Phase::ReleasingPrior }
            update {}
            to Discarding
            emit Failed
            emit Discard { replacement: true }
        }
        transition CandidateReturned {
            on input DiscardSettled
            guard { self.start_phase == Phase::Discarding }
            update {}
            to Refused
            emit Stopped
            emit Reject
        }
        transition ConfirmPublication {
            on input Published
            guard { self.start_phase == Phase::Publishing }
            update {}
            to Installed
            emit Healthy
            emit Accept
        }
    }
}
