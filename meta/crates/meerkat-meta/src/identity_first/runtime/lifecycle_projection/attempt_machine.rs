//! Retry policy for one journal effect. A new projection replays the
//! effect with the same identity. A wait for budget consumes no attempt.
//! The projection supplies timers and permits and owns the work itself.
#![allow(
    clippy::assign_op_pattern,
    reason = "The DSL emits complete assignments for generated counters"
)]

use meerkat_machine_dsl::machine;

machine! {
    machine LifecycleAttemptMachine {
        version: 1,
        rust: "meerkat_meta" / "lifecycle_attempt",
        state {
            attempt_phase: AttemptPhase,
            allowance: u64,
            attempts: u64,
        }
        init(Idle) { allowance = 0, attempts = 0, }
        terminal [Answered, Exhausted, Busy, Cancelled]
        phase AttemptPhase {
            Idle,
            Running,
            Waiting,
            Answered,
            Exhausted,
            Busy,
            Cancelled,
        }
        input AttemptInput {
            Start { budget: u64 },
            Answer,
            Fail,
            Denied,
            Admitted,
            WaitElapsed,
            Stop,
        }
        effect AttemptEffect {
            TryRun,
            RetryAfterPause,
            WaitForBudget,
            Accept,
            RecordFailure,
            RecordBusy,
            LeaveForReplay,
        }
        disposition TryRun => local seam SurfaceResultAlignment,
        disposition RetryAfterPause => local seam SurfaceResultAlignment,
        disposition WaitForBudget => local seam SurfaceResultAlignment,
        disposition Accept => local seam SurfaceResultAlignment,
        disposition RecordFailure => local seam SurfaceResultAlignment,
        disposition RecordBusy => local seam SurfaceResultAlignment,
        disposition LeaveForReplay => local seam SurfaceResultAlignment,
        invariant never_overspend {
            self.attempts <= self.allowance
        }
        invariant exhaustion_requires_attempts {
            self.attempt_phase != Phase::Exhausted || (self.attempts == self.allowance && self.attempts > 0)
        }
        invariant unadmitted_work_has_credit {
            (self.attempt_phase != Phase::Busy && self.attempt_phase != Phase::Waiting && self.attempt_phase != Phase::Cancelled)
                || self.attempts < self.allowance
        }
        transition StartRun {
            on input Start { budget }
            guard { self.attempt_phase == Phase::Idle && budget > 0 }
            update { self.allowance = budget; }
            to Running
            emit TryRun
        }
        transition GotAnswer {
            on input Answer
            guard { self.attempt_phase == Phase::Running && self.attempts < self.allowance }
            update { self.attempts = self.attempts + 1; }
            to Answered
            emit Accept
        }
        transition Retry {
            on input Fail
            guard { self.attempt_phase == Phase::Running && self.attempts + 1 < self.allowance }
            update { self.attempts = self.attempts + 1; }
            to Running
            emit RetryAfterPause
        }
        transition LastFailure {
            on input Fail
            guard { self.attempt_phase == Phase::Running && self.attempts + 1 == self.allowance }
            update { self.attempts = self.attempts + 1; }
            to Exhausted
            emit RecordFailure
        }
        transition NotAdmitted {
            on input Denied
            guard { self.attempt_phase == Phase::Running }
            to Waiting
            emit WaitForBudget
        }
        transition Reserved {
            on input Admitted
            guard { self.attempt_phase == Phase::Waiting }
            to Running
            emit TryRun
        }
        transition NoBudget {
            on input WaitElapsed
            guard { self.attempt_phase == Phase::Waiting }
            to Busy
            emit RecordBusy
        }
        transition Interrupted {
            on input Stop
            guard { self.attempt_phase == Phase::Waiting }
            to Cancelled
            emit LeaveForReplay
        }
    }
}
