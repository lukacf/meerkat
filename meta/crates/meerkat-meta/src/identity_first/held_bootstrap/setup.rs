//! One held bootstrap, from the setup prelude through host settlement.
//! The roster and its surfaces are evidence held by the pass. Activation
//! of an individual member still belongs to Core.

use meerkat_machine_dsl::machine;

machine! {
    machine HeldSetupMachine {
        version: 1,
        rust: "meerkat_meta" / "held_setup",
        state {
            lifecycle_phase: SetupPhase,
            // An abort can be public while the original callback is still
            // running. Only the invocation can give it back or report loss.
            callback_owed: bool,
        }
        init(Collecting) {
            callback_owed = false,
        }
        // Observers continue to poll the elected outcome after settlement.
        terminal []
        phase SetupPhase { Collecting, Prepared, Calling, Aborted, Activated }
        input SetupInput {
            Poll { expired: bool, abandoned: bool },
            Census { expired: bool, expected: u64, arrived: u64, missing: bool, ended: bool },
            StartHost { expired: bool },
            Answer { expired: bool, accepted: bool },
            HostLost { expired: bool },
        }
        effect SetupEffect {
            Wait,
            PrepareInventory,
            AskHost,
            MissingMember,
            IncompletePass,
            Deadline,
            CallerGone,
            HostRefused,
            HostInterrupted,
            Activate,
            Elected,
            Joined,
        }
        disposition Wait => local seam OwnerRealizationPlusFeedback,
        disposition PrepareInventory => local seam OwnerRealizationPlusFeedback,
        disposition AskHost => local seam OwnerRealizationPlusFeedback,
        disposition MissingMember => local seam SurfaceResultAlignment,
        disposition IncompletePass => local seam SurfaceResultAlignment,
        disposition Deadline => local seam SurfaceResultAlignment,
        disposition CallerGone => local seam SurfaceResultAlignment,
        disposition HostRefused => local seam SurfaceResultAlignment,
        disposition HostInterrupted => local seam SurfaceResultAlignment,
        disposition Activate => local seam SurfaceResultAlignment,
        disposition Elected => local seam SurfaceResultAlignment,
        disposition Joined => local seam SurfaceResultAlignment,

        invariant completion_is_owed_while_calling {
            self.lifecycle_phase != Phase::Calling || self.callback_owed
        }
        invariant no_outstanding_call_at_activation {
            self.lifecycle_phase != Phase::Activated || !self.callback_owed
        }
        invariant no_outstanding_call_before_invocation {
            (self.lifecycle_phase != Phase::Collecting && self.lifecycle_phase != Phase::Prepared)
                || !self.callback_owed
        }

        transition Observe {
            per_phase [Collecting, Prepared, Calling]
            on input Poll { expired, abandoned }
            guard { !expired && !abandoned }
            to Collecting
            emit Wait
        }
        transition Expired {
            on input Poll { expired, abandoned }
            guard { self.lifecycle_phase == Phase::Collecting || self.lifecycle_phase == Phase::Prepared
                || self.lifecycle_phase == Phase::Calling }
            guard { expired }
            to Aborted
            emit Deadline
        }
        transition Dropped {
            on input Poll { expired, abandoned }
            guard { self.lifecycle_phase == Phase::Collecting || self.lifecycle_phase == Phase::Prepared
                || self.lifecycle_phase == Phase::Calling }
            guard { !expired && abandoned }
            to Aborted
            emit CallerGone
        }
        transition ReadOnly {
            per_phase [Aborted, Activated]
            on input Poll { expired, abandoned }
            to Aborted
            emit Elected
        }

        transition InventoryAfterAbort {
            on input Census { expired, expected, arrived, missing, ended }
            guard { self.lifecycle_phase == Phase::Aborted }
            to Aborted
            emit Elected
        }
        transition LateInventory {
            on input Census { expired, expected, arrived, missing, ended }
            guard { self.lifecycle_phase == Phase::Collecting && expired }
            to Aborted
            emit Deadline
        }
        transition MemberSettledWithoutArrival {
            on input Census { expired, expected, arrived, missing, ended }
            guard { self.lifecycle_phase == Phase::Collecting && !expired && missing }
            to Aborted
            emit MissingMember
        }
        transition Incomplete {
            on input Census { expired, expected, arrived, missing, ended }
            guard { self.lifecycle_phase == Phase::Collecting && !expired && !missing
                && arrived < expected && ended }
            to Aborted
            emit IncompletePass
        }
        transition AwaitArrivals {
            on input Census { expired, expected, arrived, missing, ended }
            guard { self.lifecycle_phase == Phase::Collecting && !expired && !missing
                && arrived < expected && !ended }
            to Collecting
            emit Wait
        }
        transition AllHeld {
            on input Census { expired, expected, arrived, missing, ended }
            guard { self.lifecycle_phase == Phase::Collecting && !expired && !missing && arrived == expected }
            to Prepared
            emit PrepareInventory
        }
        // Copying a large roster may take us past the deadline. Recheck
        // just before invocation so an unstarted callback is never owed.
        transition LostBeforeHost {
            on input StartHost { expired }
            guard { self.lifecycle_phase == Phase::Aborted }
            to Aborted
            emit Elected
        }
        transition LateBeforeHost {
            on input StartHost { expired }
            guard { self.lifecycle_phase == Phase::Prepared && expired }
            to Aborted
            emit Deadline
        }
        transition BeginHost {
            on input StartHost { expired }
            guard { self.lifecycle_phase == Phase::Prepared && !expired }
            update { self.callback_owed = true; }
            to Calling
            emit AskHost
        }

        // A dropped invocation or an unwinding host is neither an answer
        // nor the loss of the caller waiting for the roster.
        transition Interrupted {
            on input HostLost { expired }
            guard { self.lifecycle_phase == Phase::Calling && !expired }
            update { self.callback_owed = false; }
            to Aborted
            emit HostInterrupted
        }
        transition InterruptedLate {
            on input HostLost { expired }
            guard { self.lifecycle_phase == Phase::Calling && expired }
            update { self.callback_owed = false; }
            to Aborted
            emit Deadline
        }
        transition InterruptedAfterAbort {
            on input HostLost { expired }
            guard { self.lifecycle_phase == Phase::Aborted && self.callback_owed }
            update { self.callback_owed = false; }
            to Aborted
            emit Joined
        }

        transition Accepted {
            on input Answer { expired, accepted }
            guard { self.lifecycle_phase == Phase::Calling && !expired && accepted }
            update { self.callback_owed = false; }
            to Activated
            emit Activate
        }
        transition Refused {
            on input Answer { expired, accepted }
            guard { self.lifecycle_phase == Phase::Calling && !expired && !accepted }
            update { self.callback_owed = false; }
            to Aborted
            emit HostRefused
        }
        transition Late {
            on input Answer { expired, accepted }
            guard { self.lifecycle_phase == Phase::Calling && expired }
            update { self.callback_owed = false; }
            to Aborted
            emit Deadline
        }
        transition ReturnedAfterAbort {
            on input Answer { expired, accepted }
            guard { self.lifecycle_phase == Phase::Aborted && self.callback_owed }
            update { self.callback_owed = false; }
            to Aborted
            emit Joined
        }
    }
}
