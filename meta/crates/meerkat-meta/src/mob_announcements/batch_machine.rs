//! One sealed announcement and the obligations it carries. Commits are
//! evidence of an inbox write. Only a matching admission can start handling.
//! The store compares the revision and consumes the entire accepted step
//! under the caller's native fence.
use meerkat_machine_dsl::machine;

machine! {
    machine AnnouncementBatchMachine {
        version: 1,
        rust: "meerkat_meta" / "announcement_batch",
        state {
            batch_phase: BatchPhase,
            owes: bool,
            successor_owes: bool,
        }
        init(Sealed) { owes = true, successor_owes = false, }
        terminal [Delivered, Refused, Stranded, Cancelled, Blocked, Expired]
        phase BatchPhase {
            Sealed,
            Submitting,
            Committed,
            Delivered,
            Refused,
            Stranded,
            Cancelled,
            Blocked,
            Expired,
            Unverified,
            Unconfirmed,
        }
        input BatchInput {
            Check { wanted:bool, paused:bool, due:bool, quiet:bool, attempted:bool },
            Begin,
            Resume,
            Retry,
            Cancel,
            CancelAbsent,
            Release,
            ReleaseAbsent,
            Commit,
            Admit { same_id: bool, same_digest: bool },
            Refuse { same_id: bool, same_digest: bool },
            Strand { same_id: bool, same_digest: bool, successor:bool },
            Contradiction,
            Expire,
            ExpireAbsent,
            Reopen,
            LostCommit,
            LostAdmission,
            Late,
        }
        effect BatchEffect {
            CancelDue,
            WaitForQuiet,
            ExpiryDue,
            Sleep,
            NextRound,
            Prepare,
            Submit,
            Watch,
            CancelItems,
            ReleaseItems,
            BlockItems,
            ExpireItems,
            Reopened,
            MissingCommit,
            MissingAdmission,
            AdmitItems,
            RefuseItems,
            StrandItems,
            Transfer,
            Note,
        }
        disposition CancelDue => local seam SurfaceResultAlignment,
        disposition WaitForQuiet => local seam SurfaceResultAlignment,
        disposition ExpiryDue => local seam SurfaceResultAlignment,
        disposition Sleep => local seam SurfaceResultAlignment,
        disposition NextRound => local seam SurfaceResultAlignment,
        disposition Prepare => local seam SurfaceResultAlignment,
        disposition Submit => local seam SurfaceResultAlignment,
        disposition Watch => local seam SurfaceResultAlignment,
        disposition CancelItems => local seam SurfaceResultAlignment,
        disposition ReleaseItems => local seam SurfaceResultAlignment,
        disposition BlockItems => local seam SurfaceResultAlignment,
        disposition ExpireItems => local seam SurfaceResultAlignment,
        disposition Reopened => local seam SurfaceResultAlignment,
        disposition MissingCommit => local seam SurfaceResultAlignment,
        disposition MissingAdmission => local seam SurfaceResultAlignment,
        disposition AdmitItems => local seam SurfaceResultAlignment,
        disposition RefuseItems => local seam SurfaceResultAlignment,
        disposition StrandItems => local seam SurfaceResultAlignment,
        disposition Transfer => local seam SurfaceResultAlignment,
        disposition Note => local seam SurfaceResultAlignment,
        invariant single_owner {
            !(self.owes && self.successor_owes)
        }
        invariant outstanding_owns {
            self.owes == (self.batch_phase == Phase::Sealed || self.batch_phase == Phase::Submitting
                || self.batch_phase == Phase::Committed)
        }
        invariant transfer_requires_stranding {
            !self.successor_owes || self.batch_phase == Phase::Stranded
        }
        transition WithdrawSealed {
            on input Check { wanted, paused, due, quiet, attempted }
            guard { self.batch_phase == Phase::Sealed && !wanted }
            to Sealed
            emit CancelDue
        }
        transition WaitForQuietSealed {
            on input Check { wanted, paused, due, quiet, attempted }
            guard { self.batch_phase == Phase::Sealed && wanted && due && !quiet }
            to Sealed
            emit WaitForQuiet
        }
        transition RetentionSealed {
            on input Check { wanted, paused, due, quiet, attempted }
            guard { self.batch_phase == Phase::Sealed && wanted && due && quiet }
            to Sealed
            emit ExpiryDue
        }
        transition PausedSealed {
            on input Check { wanted, paused, due, quiet, attempted }
            guard { self.batch_phase == Phase::Sealed && wanted && !due && paused }
            to Sealed
            emit Sleep
        }
        transition AttemptedSealed {
            on input Check { wanted, paused, due, quiet, attempted }
            guard { self.batch_phase == Phase::Sealed && wanted && !due && !paused && attempted }
            to Sealed
            emit NextRound
        }
        transition ReadySealed {
            on input Check { wanted, paused, due, quiet, attempted }
            guard { self.batch_phase == Phase::Sealed && wanted && !due && !paused && !attempted }
            to Sealed
            emit Prepare
        }
        transition WithdrawSubmitting {
            on input Check { wanted, paused, due, quiet, attempted }
            guard { self.batch_phase == Phase::Submitting && !wanted }
            to Submitting
            emit CancelDue
        }
        transition WaitForQuietSubmitting {
            on input Check { wanted, paused, due, quiet, attempted }
            guard { self.batch_phase == Phase::Submitting && wanted && due && !quiet }
            to Submitting
            emit WaitForQuiet
        }
        transition RetentionSubmitting {
            on input Check { wanted, paused, due, quiet, attempted }
            guard { self.batch_phase == Phase::Submitting && wanted && due && quiet }
            to Submitting
            emit ExpiryDue
        }
        transition PausedSubmitting {
            on input Check { wanted, paused, due, quiet, attempted }
            guard { self.batch_phase == Phase::Submitting && wanted && !due && paused }
            to Submitting
            emit Sleep
        }
        transition AttemptedSubmitting {
            on input Check { wanted, paused, due, quiet, attempted }
            guard { self.batch_phase == Phase::Submitting && wanted && !due && !paused && attempted }
            to Submitting
            emit NextRound
        }
        transition ReadySubmitting {
            on input Check { wanted, paused, due, quiet, attempted }
            guard { self.batch_phase == Phase::Submitting && wanted && !due && !paused && !attempted }
            to Submitting
            emit Prepare
        }
        transition BeginBatch {
            on input Begin
            guard { self.batch_phase == Phase::Sealed }
            to Submitting
            emit Submit
        }
        transition ResumeBatch {
            on input Resume
            guard { self.batch_phase == Phase::Sealed }
            to Submitting
            emit Watch
        }
        transition RetryBatch {
            on input Retry
            guard { self.batch_phase == Phase::Submitting }
            to Submitting
            emit Submit
        }
        transition CancelBatch {
            on input Cancel
            guard { self.batch_phase == Phase::Sealed }
            update { self.owes = false; }
            to Cancelled
            emit CancelItems
        }
        transition CancelAbsentBatch {
            on input CancelAbsent
            guard { self.batch_phase == Phase::Submitting }
            update { self.owes = false; }
            to Cancelled
            emit CancelItems
        }
        transition ReleaseBatch {
            on input Release
            guard { self.batch_phase == Phase::Sealed }
            update { self.owes = false; }
            to Cancelled
            emit ReleaseItems
        }
        transition ReleaseAbsentBatch {
            on input ReleaseAbsent
            guard { self.batch_phase == Phase::Submitting }
            update { self.owes = false; }
            to Cancelled
            emit ReleaseItems
        }
        transition CommitBatch {
            on input Commit
            guard { self.batch_phase == Phase::Submitting }
            to Committed
            emit Watch
        }
        transition ContradictionBatch {
            on input Contradiction
            guard { (self.batch_phase == Phase::Sealed || self.batch_phase == Phase::Submitting || self.batch_phase == Phase::Committed) }
            update { self.owes = false; }
            to Blocked
            emit BlockItems
        }
        transition ExpireBatch {
            on input Expire
            guard { self.batch_phase == Phase::Sealed }
            update { self.owes = false; }
            to Expired
            emit ExpireItems
        }
        transition ExpireAbsentBatch {
            on input ExpireAbsent
            guard { self.batch_phase == Phase::Submitting }
            update { self.owes = false; }
            to Expired
            emit ExpireItems
        }
        transition ReopenBatch {
            on input Reopen
            guard { self.batch_phase == Phase::Submitting }
            to Sealed
            emit Reopened
        }
        transition LostCommitBatch {
            on input LostCommit
            guard { self.batch_phase == Phase::Submitting }
            update { self.owes = false; }
            to Unverified
            emit MissingCommit
        }
        transition LostAdmissionBatch {
            on input LostAdmission
            guard { self.batch_phase == Phase::Committed }
            update { self.owes = false; }
            to Unconfirmed
            emit MissingAdmission
        }
        transition ConflictingAdmit {
            on input Admit { same_id, same_digest }
            guard { self.batch_phase == Phase::Committed && (!same_id || !same_digest) }
            update { self.owes = false; }
            to Blocked
            emit BlockItems
        }
        transition DirectAdmitBatch {
            on input Admit { same_id, same_digest }
            guard { self.batch_phase == Phase::Submitting }
            update { self.owes = false; }
            to Delivered
            emit AdmitItems
        }
        transition AdmitBatch {
            on input Admit { same_id, same_digest }
            guard { self.batch_phase == Phase::Committed && same_id && same_digest }
            update { self.owes = false; }
            to Delivered
            emit AdmitItems
        }
        transition ConflictingRefuse {
            on input Refuse { same_id, same_digest }
            guard { self.batch_phase == Phase::Committed && (!same_id || !same_digest) }
            update { self.owes = false; }
            to Blocked
            emit BlockItems
        }
        transition DirectRefuseBatch {
            on input Refuse { same_id, same_digest }
            guard { self.batch_phase == Phase::Submitting }
            update { self.owes = false; }
            to Refused
            emit RefuseItems
        }
        transition RefuseBatch {
            on input Refuse { same_id, same_digest }
            guard { self.batch_phase == Phase::Committed && same_id && same_digest }
            update { self.owes = false; }
            to Refused
            emit RefuseItems
        }
        transition ConflictingStrand {
            on input Strand { same_id, same_digest, successor }
            guard { self.batch_phase == Phase::Committed && (!same_id || !same_digest) }
            update { self.owes = false; }
            to Blocked
            emit BlockItems
        }
        transition DirectStrandBatch {
            on input Strand { same_id, same_digest, successor }
            guard { self.batch_phase == Phase::Submitting
                && !successor }
            update { self.owes = false; }
            to Stranded
            emit StrandItems
        }
        transition StrandBatch {
            on input Strand { same_id, same_digest, successor }
            guard { self.batch_phase == Phase::Committed && same_id && same_digest
                && !successor }
            update { self.owes = false; }
            to Stranded
            emit StrandItems
        }
        transition DirectPassToSuccessor {
            on input Strand { same_id, same_digest, successor }
            guard { self.batch_phase == Phase::Submitting
                && successor }
            update { self.owes = false; self.successor_owes = true; }
            to Stranded
            emit Transfer
        }
        transition PassToSuccessor {
            on input Strand { same_id, same_digest, successor }
            guard { self.batch_phase == Phase::Committed && same_id && same_digest
                && successor }
            update { self.owes = false; self.successor_owes = true; }
            to Stranded
            emit Transfer
        }
        transition LateUnverified {
            on input Late
            guard { self.batch_phase == Phase::Unverified }
            to Unverified
            emit Note
        }
        transition LateUnconfirmed {
            on input Late
            guard { self.batch_phase == Phase::Unconfirmed }
            to Unconfirmed
            emit Note
        }
    }
}
