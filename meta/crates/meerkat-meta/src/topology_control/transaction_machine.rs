//! Durable choices for one operator change. Local intent and the pair
//! coordinator already own journals with different payloads. Both use
//! this protocol. Each I/O step is fenced by its journal owner.
use meerkat_machine_dsl::machine;

machine! {
    machine TopologyTransactionMachine {
        version: 1,
        rust: "meerkat_meta" / "topology_transaction",
        state {
            transaction_phase: TransactionPhase,
            bilateral: bool,
            both_observed: bool,
        }
        init(Vacant) { bilateral = false, both_observed = false, }
        terminal [Applied, RolledBack, Unchanged]
        phase TransactionPhase {
            Vacant,
            Applying,
            RollingBack,
            Committed,
            Reconciling,
            Applied,
            RolledBack,
            Unchanged,
        }
        input TransactionInput {
            Plan { paired:bool, changed:bool },
            Actuated { left:bool, right:bool },
            Restart,
            Reconciled { left:bool, right:bool },
            JournalCommitted,
        }
        effect TransactionEffect {
            NoChange,
            JournalThenApply,
            JournalThenUndo,
            Undo,
            CommitBoth,
            Converge,
            ReportApplied,
            ReportRollback,
            KeepPending,
        }
        disposition NoChange => local seam SurfaceResultAlignment,
        disposition JournalThenApply => local seam SurfaceResultAlignment,
        disposition JournalThenUndo => local seam SurfaceResultAlignment,
        disposition Undo => local seam SurfaceResultAlignment,
        disposition CommitBoth => local seam SurfaceResultAlignment,
        disposition Converge => local seam SurfaceResultAlignment,
        disposition ReportApplied => local seam SurfaceResultAlignment,
        disposition ReportRollback => local seam SurfaceResultAlignment,
        disposition KeepPending => local seam SurfaceResultAlignment,
        invariant commit_is_bilateral {
            (self.transaction_phase != Phase::Committed && self.transaction_phase != Phase::Reconciling)
                || (self.bilateral && self.both_observed)
        }
        invariant no_partial_result {
            !self.bilateral || (self.transaction_phase != Phase::Applied && self.transaction_phase != Phase::RolledBack)
                || self.both_observed
        }
        invariant compensation_before_commit {
            self.transaction_phase != Phase::RollingBack || !self.both_observed
        }
        transition UnchangedPlan {
            on input Plan { paired, changed }
            guard { self.transaction_phase == Phase::Vacant && !changed }
            update { self.bilateral = paired; }
            to Unchanged
            emit NoChange
        }
        transition NewPlan {
            on input Plan { paired, changed }
            guard { self.transaction_phase == Phase::Vacant && changed }
            update { self.bilateral = paired; }
            to Applying
            emit JournalThenApply
        }
        transition LocalSuccess {
            on input Actuated { left, right }
            guard { self.transaction_phase == Phase::Applying && !self.bilateral && left }
            to Applied
            emit ReportApplied
        }
        transition BilateralSuccess {
            on input Actuated { left, right }
            guard { self.transaction_phase == Phase::Applying && self.bilateral && left && right }
            update { self.both_observed = true; }
            to Committed
            emit CommitBoth
        }
        transition ApplyFailed {
            on input Actuated { left, right }
            guard { self.transaction_phase == Phase::Applying && (!left || (self.bilateral && !right)) }
            to RollingBack
            emit JournalThenUndo
        }
        transition InterruptedApply {
            on input Restart
            guard { self.transaction_phase == Phase::Applying }
            to RollingBack
            emit JournalThenUndo
        }
        transition InterruptedUndo {
            on input Restart
            guard { self.transaction_phase == Phase::RollingBack }
            to RollingBack
            emit Undo
        }
        transition InterruptedCommit {
            on input Restart
            guard { self.transaction_phase == Phase::Committed }
            to Reconciling
            emit Converge
        }
        transition CommittedPair {
            on input JournalCommitted
            guard { self.transaction_phase == Phase::Committed }
            to Applied
            emit ReportApplied
        }
        transition Undone {
            on input Reconciled { left, right }
            guard { self.transaction_phase == Phase::RollingBack && left && (!self.bilateral || right) }
            update { self.both_observed = self.bilateral; }
            to RolledBack
            emit ReportRollback
        }
        transition UndoIncomplete {
            on input Reconciled { left, right }
            guard { self.transaction_phase == Phase::RollingBack && (!left || (self.bilateral && !right)) }
            to RollingBack
            emit KeepPending
        }
        transition Restored {
            on input Reconciled { left, right }
            guard { self.transaction_phase == Phase::Reconciling && left && right }
            to Applied
            emit ReportApplied
        }
        transition RestorationIncomplete {
            on input Reconciled { left, right }
            guard { self.transaction_phase == Phase::Reconciling && (!left || !right) }
            to Committed
            emit KeepPending
        }
    }
}
