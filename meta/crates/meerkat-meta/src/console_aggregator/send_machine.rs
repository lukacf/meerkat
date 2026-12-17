//! One lifecycle for an operator's input, through native admission.
//! Its absolute frame revision is also the store's compare token.
//! Replaying a held input requires the existing scoped claim and key.
//! A turn finishing is a different event, owned by the runtime.
#![allow(
    clippy::assign_op_pattern,
    reason = "The DSL emits complete assignments for generated counters"
)]

use meerkat_machine_dsl::machine;

machine! {
    machine ConsoleSendMachine {
        version: 1,
        rust: "meerkat_meta" / "console_send",
        state {
            send_phase: SendState,
            revision: u64,
        }
        init(Requested) { revision = 0, }
        terminal [Delivered, DeliveryFailed]
        phase SendState {
            Requested,
            AcceptedPersisted,
            Dispatching,
            Delivered,
            DeliveryFailed,
            Submitted,
        }
        input SendInput {
            Reserve { expected_revision: u64 },
            Begin { expected_revision: u64 },
            Resume { expected_revision: u64, pre_submission: bool },
            ClearHold { expected_revision:u64 },
            Bound { expected_revision: u64 },
            Accept { expected_revision: u64 },
            Refuse { expected_revision: u64 },
            Hold { expected_revision: u64 },
            Ambiguous { expected_revision: u64 },
            NativeAdmission { expected_revision: u64 },
            AbsentKeyed { expected_revision: u64 },
            AbsentAfterSubmit { expected_revision: u64, unresolved_here: bool },
            RefuseBeforeEntry { expected_revision: u64 },
        }
        effect SendPlan {
            AppendAndEmit,
            TakeHold,
            RecordAndDispatch,
            ResumeDispatch,
            RecordAndEmit,
            RecordHold,
            RecordUnresolved,
            RecordBinding,
            DispatchAgain,
            AwaitEvidence,
            RecordFailure,
        }
        disposition TakeHold => local seam SurfaceResultAlignment,
        disposition AppendAndEmit => local seam SurfaceResultAlignment,
        disposition ResumeDispatch => local seam SurfaceResultAlignment,
        disposition RecordAndDispatch => local seam SurfaceResultAlignment,
        disposition RecordAndEmit => local seam SurfaceResultAlignment,
        disposition RecordHold => local seam SurfaceResultAlignment,
        disposition RecordUnresolved => local seam SurfaceResultAlignment,
        disposition RecordBinding => local seam SurfaceResultAlignment,
        disposition DispatchAgain => local seam SurfaceResultAlignment,
        disposition AwaitEvidence => local seam SurfaceResultAlignment,
        disposition RecordFailure => local seam SurfaceResultAlignment,
        invariant requested_is_unstored {
            self.send_phase != Phase::Requested || self.revision == 0
        }
        invariant stored_has_revision {
            self.send_phase == Phase::Requested || self.revision > 0
        }
        invariant settlement_follows_reservation {
            (self.send_phase != Phase::Delivered && self.send_phase != Phase::DeliveryFailed) || self.revision > 1
        }
        transition Persist {
            on input Reserve { expected_revision }
            guard { self.send_phase == Phase::Requested && expected_revision == self.revision }
            update { self.revision = self.revision + 1; }
            to AcceptedPersisted
            emit AppendAndEmit
        }
        transition ConsumeHold {
            on input ClearHold { expected_revision }
            guard { self.send_phase == Phase::AcceptedPersisted && self.revision == expected_revision }
            update { self.revision = self.revision + 1; }
            to AcceptedPersisted
            emit TakeHold
        }
        // A previous gateway could start the dispatch and stop with
        // the hold still present. It can be consumed in either phase.
        transition ConsumeInterruptedHold {
            on input ClearHold { expected_revision }
            guard { self.send_phase == Phase::Dispatching && self.revision == expected_revision }
            update { self.revision = self.revision + 1; }
            to Dispatching
            emit TakeHold
        }
        // Claim the recorded revision and consume its hold in one write.
        transition ResumeGoverned {
            on input Resume { expected_revision, pre_submission }
            guard { (self.send_phase == Phase::AcceptedPersisted || self.send_phase == Phase::Dispatching)
                    && expected_revision == self.revision && pre_submission }
            update { self.revision = self.revision + 1; }
            to Dispatching
            emit ResumeDispatch
        }
        transition Start {
            on input Begin { expected_revision }
            guard { self.send_phase == Phase::AcceptedPersisted && expected_revision == self.revision }
            update { self.revision = self.revision + 1; }
            to Dispatching
            emit RecordAndDispatch
        }
        transition Submit {
            on input Bound { expected_revision }
            guard { self.send_phase == Phase::Dispatching && expected_revision == self.revision }
            update { self.revision = self.revision + 1; }
            to Submitted
            emit RecordBinding
        }
        transition Admitted {
            on input Accept { expected_revision }
            guard { (self.send_phase == Phase::Dispatching || self.send_phase == Phase::Submitted)
                && expected_revision == self.revision }
            update { self.revision = self.revision + 1; }
            to Delivered
            emit RecordAndEmit
        }
        transition Refused {
            on input Refuse { expected_revision }
            guard { (self.send_phase == Phase::Dispatching || self.send_phase == Phase::Submitted)
                && expected_revision == self.revision }
            update { self.revision = self.revision + 1; }
            to DeliveryFailed
            emit RecordFailure
        }
        transition HeldBeforeBinding {
            on input Hold { expected_revision }
            guard { self.send_phase == Phase::Dispatching && expected_revision == self.revision }
            update { self.revision = self.revision + 1; }
            to AcceptedPersisted
            emit RecordHold
        }
        transition LostAnswer {
            on input Ambiguous { expected_revision }
            guard { self.send_phase == Phase::Submitted && expected_revision == self.revision }
            update { self.revision = self.revision + 1; }
            to Submitted
            emit RecordUnresolved
        }
        transition RecoverAdmission {
            on input NativeAdmission { expected_revision }
            guard { (self.send_phase == Phase::AcceptedPersisted || self.send_phase == Phase::Dispatching
                    || self.send_phase == Phase::Submitted) && expected_revision == self.revision }
            update { self.revision = self.revision + 1; }
            to Delivered
            emit RecordAndEmit
        }
        transition RecoverAccepted {
            on input AbsentKeyed { expected_revision }
            guard { self.send_phase == Phase::AcceptedPersisted && expected_revision == self.revision }
            to AcceptedPersisted
            emit DispatchAgain
        }
        transition RecoverDispatch {
            on input AbsentKeyed { expected_revision }
            guard { self.send_phase == Phase::Dispatching && expected_revision == self.revision }
            to Dispatching
            emit DispatchAgain
        }
        transition AwaitLocalSubmission {
            on input AbsentAfterSubmit { expected_revision, unresolved_here }
            guard { self.send_phase == Phase::Submitted && unresolved_here && expected_revision == self.revision }
            to Submitted
            emit AwaitEvidence
        }
        transition AbsentAfterRestart {
            on input AbsentAfterSubmit { expected_revision, unresolved_here }
            guard { self.send_phase == Phase::Submitted && !unresolved_here && expected_revision == self.revision }
            update { self.revision = self.revision + 1; }
            to DeliveryFailed
            emit RecordFailure
        }
        transition RefusedBeforeEntry {
            on input RefuseBeforeEntry { expected_revision }
            guard { self.send_phase == Phase::AcceptedPersisted && expected_revision == self.revision }
            update { self.revision = self.revision + 1; }
            to DeliveryFailed
            emit RecordFailure
        }
    }
}
