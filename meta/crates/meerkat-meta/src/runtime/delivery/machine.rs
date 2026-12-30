//! The lifetime of Meta's outbound module calls only. Core owns the mob,
//! its members and native delivery. A host withdrawal revokes the old reply
//! address. It is never evidence that an external adapter has returned.
//!
//! Call numbers are unique within this process. Only the completion path
//! holds a Dispatch with which to return one. Callers can drop their waits
//! without issuing any machine input.

use meerkat_machine_dsl::machine;

machine! {
    machine AdapterCallsMachine {
        version: 1,
        rust: "meerkat_meta" / "adapter_calls",
        state {
            lifecycle_phase: Intake,
            in_flight: Set<u64>,
            withdrawn: Set<u64>,
            // Evidence from the native connection owner, never inferred
            // from a caller's status or an adapter's receipt.
            all_closes_settled: bool,
        }
        init(Open) {
            in_flight = EmptySet,
            withdrawn = EmptySet,
            all_closes_settled = true,
        }
        // Shutdown observations may be repeated after settlement.
        terminal []
        phase Intake { Open, Closing, Settled }
        input CallInput {
            Start { call: u64 },
            Withdraw { call: u64 },
            Finish { call: u64, entered: bool, closed: bool },
            Close,
            Snapshot,
        }
        effect CallEffect {
            Invoke,
            WakeWithWithdrawal,
            Record,
            ReleaseQuota,
            SuppressReply,
            HoldClaims,
            Outstanding { count: u64 },
            Drained,
            MissingCloseEvidence,
        }
        disposition Invoke => local seam OwnerRealizationOnly,
        disposition WakeWithWithdrawal => local seam SurfaceResultAlignment,
        disposition Record => local seam SurfaceResultAlignment,
        disposition ReleaseQuota => local seam OwnerRealizationOnly,
        disposition SuppressReply => local seam OwnerRealizationOnly,
        disposition HoldClaims => local seam OwnerRealizationOnly,
        disposition Outstanding => local seam SurfaceResultAlignment,
        disposition Drained => local seam SurfaceResultAlignment,
        disposition MissingCloseEvidence => local seam SurfaceResultAlignment,

        invariant bounded_adapter_calls {
            self.in_flight.len() <= 32
        }
        invariant withdrawal_keeps_custody {
            for_all(id in self.withdrawn, self.in_flight.contains(id))
        }
        invariant settlement_requires_all_returns {
            self.lifecycle_phase != Phase::Settled || self.in_flight == EmptySet
        }
        invariant settlement_requires_confirmed_closes {
            self.lifecycle_phase != Phase::Settled || self.all_closes_settled
        }
        transition Reserve {
            on input Start { call }
            guard { self.lifecycle_phase == Phase::Open && 32 > self.in_flight.len()
                && !self.in_flight.contains(call) }
            update { self.in_flight.insert(call); }
            to Open
            emit Invoke
        }
        // per_phase keeps the phase of each generated transition. A reply
        // or withdrawal during shutdown cannot reopen intake.
        transition WithdrawReply {
            per_phase [Open, Closing]
            on input Withdraw { call }
            guard { self.in_flight.contains(call) && !self.withdrawn.contains(call) }
            update { self.withdrawn.insert(call); }
            to Open
            emit WakeWithWithdrawal
        }
        transition Returned {
            per_phase [Open, Closing]
            on input Finish { call, entered, closed }
            guard { self.in_flight.contains(call) && !self.withdrawn.contains(call) && entered }
            update {
                self.in_flight.remove(call);
                self.all_closes_settled = self.all_closes_settled && closed;
            }
            to Open
            emit Record
        }
        transition NoAttempt {
            per_phase [Open, Closing]
            on input Finish { call, entered, closed }
            guard { self.in_flight.contains(call) && !self.withdrawn.contains(call) && !entered }
            update {
                self.in_flight.remove(call);
                self.all_closes_settled = self.all_closes_settled && closed;
            }
            to Open
            emit ReleaseQuota
        }
        transition ReturnedAfterWithdrawal {
            per_phase [Open, Closing]
            on input Finish { call, entered, closed }
            guard { self.withdrawn.contains(call) }
            update {
                self.withdrawn.remove(call);
                self.in_flight.remove(call);
                self.all_closes_settled = self.all_closes_settled && closed;
            }
            to Open
            emit SuppressReply
        }
        transition BeginDrain {
            on input Close
            guard { self.lifecycle_phase != Phase::Settled }
            to Closing
            emit HoldClaims
        }
        transition ReportPending {
            on input Snapshot
            guard { self.lifecycle_phase == Phase::Closing && self.in_flight.len() > 0 }
            to Closing
            emit Outstanding { count: self.in_flight.len() }
        }
        transition ReportUnsettledClose {
            on input Snapshot
            guard { self.lifecycle_phase == Phase::Closing && self.in_flight == EmptySet
                && !self.all_closes_settled }
            to Closing
            emit MissingCloseEvidence
        }
        transition ReportSettled {
            on input Snapshot
            guard { self.lifecycle_phase != Phase::Open && self.in_flight == EmptySet
                && self.all_closes_settled }
            to Settled
            emit Drained
        }
    }
}
