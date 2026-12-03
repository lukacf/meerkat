//! The host-owned continuity witness of the attention weighing ledger.
//!
//! # What it is for
//!
//! The weighing ledger lives in the WorkGraph store's file, inside the realm
//! state root. Everything in that root can be put back together from an older
//! moment. The ledger then reads consistent in itself. A turn that was
//! started after the copy was taken is unknown to it and would be started
//! again, and a turn that was completed (or withdrawn, or reconciled) after
//! the copy reads as still started and would be handed over again. Nothing
//! inside the root can tell.
//!
//! The witness is a small file OUTSIDE the root that remembers how far the
//! ledger got: which ledger it is, its epoch, how many starts it committed
//! and how many resolutions (the acts that take a record out of "started" or
//! "unresolved": a completion, a withdrawal, a reconciliation, and the end of
//! a turn whose run did not complete). It REPORTS
//! those raw values ([`AttentionContinuityReading`]). It decides nothing: the
//! machine compares them with the ledger's own and owns the meaning
//! (continuity is carried only when the witness names this ledger, its epoch
//! is the ledger's and both counts equal the ledger's).
//!
//! # Where it lives, and what that costs
//!
//! The host supplies a directory outside the realm state root
//! ([`AttentionWitnessLocation::outside`] refuses one that resolves inside
//! it, and never creates one). One file per store lives there, named from a
//! stable label of the store on this host (not from the ledger's identity:
//! a ledger created again must find the witness of the one before). The
//! trust boundary is the operator's: the witness is evidence only while its
//! directory is outside whatever the operator restores.
//!
//! The cost is availability, and it is deliberate. With no witness, or one
//! that is lost, unreadable, of an unknown version, of another store or
//! epoch, behind the ledger in starts, or unseated because it once read the
//! ledger behind itself, nothing starts automatically in the whole store
//! until the operator's declared restore re-seats it
//! ([`FileAttentionContinuityWitness::reseat`]). A host that cannot supply a
//! directory outside its restore boundary runs with automatic start closed.
//! wasm32 has no file witness.
//!
//! # Whose rules these are
//!
//! `WorkAttentionContinuityWitnessMachine` (catalog/dsl/
//! work_attention_continuity_witness.rs) owns every rule below: when a
//! witness is seated, what a reading settles, what an announcement or a
//! commit changes, when the witness unseats itself. This module is its
//! shell. The file holds exactly that machine's state; every call recovers
//! the machine from the file, asks it one input (a reading asks two,
//! `SettleStart` then `Observe`), writes the state the machine answers with
//! when it changed, and maps the machine's one effect to the caller's
//! answer. The functions named `say_*` are that mapping and nothing else.
//! The sections below describe the machine's rules as the ledger meets
//! them.
//!
//! Two things are outside the machine, and so here. A file that is torn,
//! unreadable or of an unknown version holds no state to recover: such a
//! witness names nothing, nothing is written over it but by the declared
//! restore, and a resolution's calls pass it by. And the mechanics of
//! keeping a state: the write by rename with its syncs and its read back,
//! the one-holder lock, the check that the directory is outside the root.
//!
//! Three small choices beside those are the shell's own, each said where it
//! stands. An empty ledger identity is handed to the machine as no
//! identity: no witness is of such a ledger. A pending start whose key does
//! not parse back into names the ledger can hold has no row that can be
//! asked for, and is handed over as a row that is not known. And an answer
//! of the machine that a call does not know is refused, with the state the
//! machine left kept.
//!
//! # What the file holds
//!
//! Two lines. The first is one JSON object in canonical form: the format's
//! name, its version, and the machine's state: its phase (seated or
//! unseated; a witness that was never written has no file), the ledger's
//! store identity (minted when the ledger is created and kept in its head,
//! so the witness binds THIS store), the ledger's epoch, the store-wide
//! counts of committed starts and of committed resolutions, how far
//! resolutions were announced, and at most one pending start: the key of
//! its attempt's binding (realm, namespace, binding) and the start count
//! the start brings that binding to. The second line is the SHA-256 of the
//! first. A file that is torn, truncated, extended, not canonical, of
//! another format, whose digest does not match or whose state the machine
//! does not hold is unreadable; it is never parsed loosely.
//!
//! Every write goes to a second name in the same directory, is synced,
//! renamed over the file, the directory is synced (on Unix), and the file is
//! read back and compared. One process holds the witness at a time (an
//! advisory lock on a third name, for the life of the handle).
//!
//! # How a witness comes to be
//!
//! Two ways and no third. `enroll` is the first half of the ledger's own
//! creation: inside the creating transaction, before its commit, the witness
//! is written for the identity the creation is about to commit, at the first
//! epoch with nothing counted. It refuses over a witness that holds any
//! start, resolution or intent, is of a later epoch, is unseated or cannot
//! be read, so a ledger created again never takes over the witness of the
//! one before (that ledger is then created closed); it writes over a witness
//! at zero in the first epoch, which is a creation that was cut before it
//! committed or a ledger nothing was ever started on.
//! `reseat` is the operator's declared restore. Nothing at open makes a
//! witness: a ledger found without one is closed, whatever its counts,
//! because "no witness and a ledger with nothing started" is also what a
//! lost witness beside a restored early copy looks like.
//!
//! One case this cannot see: the witness lost AND the root put back to
//! before its ledger existed. The next creation then enrolls a new witness.
//!
//! # The protocol
//!
//! A start, all inside or around the ledger's decide-and-write transaction:
//!
//! 1. `reading`, at the head of the transaction: a pending intent is settled
//!    against the ledger (below), then the values are reported.
//! 2. `intend_start`, once the machine accepted the start and before the
//!    ledger commits: the intent, naming the attempt, is made durable. If it
//!    cannot be, the start is not recorded.
//! 3. The ledger commits.
//! 4. `start_committed`: the intent is removed and the count raised. Only
//!    after this succeeded is anything handed over. If the transaction did
//!    not commit: `start_not_committed` removes the intent.
//!
//! One intent is pending at a time: starts are serialized by the store's
//! write transaction, and each begins by settling the one before.
//!
//! A resolution, inside and around the ledger's own transaction as well:
//!
//! 1. `reading`, at the head of the transaction, as for a start: the machine
//!    takes a resolution only while continuity is carried, so nothing is
//!    recorded, and nothing announced, on a ledger this witness does not
//!    carry (another ledger's witness, an unseated one, one behind or ahead).
//! 2. `intend_resolution`, once the machine accepted the resolution and
//!    before the ledger commits: the witness announces, durably, that
//!    resolutions are on their way up to the count this one brings. If it
//!    cannot, the resolution is not recorded now.
//! 3. The ledger commits.
//! 4. `resolutions_committed`: the witness counts it. A failure there undoes
//!    nothing: the announcement stands and the next `reading` counts it. If
//!    the transaction did not commit: `resolution_not_committed` withdraws
//!    the announcement, before the store's write serialization is released.
//!
//! The calls of a start and of a resolution carry no name of the ledger: the
//! `reading` at the head of the same transaction is what pairs the witness
//! with the ledger, and the ledger makes none of them without it.
//!
//! An announcement is always above what the witness holds: the ledger
//! counts on from where the witness is. One that is not (a resolution
//! announced at or below what is already announced, a start announced at or
//! below the starts already counted) comes from a ledger that is behind the
//! witness, and is itself the proof that the root was put back: the witness
//! refuses it and unseats itself, durably, whether or not a `reading` came
//! first. So resolutions recorded on a root that was put back cannot bring
//! the counts level again unnoticed. The same holds at the other end of a
//! resolution: `resolutions_committed` with a count above what was announced
//! is the commit of a resolution that was never announced. The witness
//! refuses it and unseats itself.
//!
//! Several resolutions may be announced before their counts arrive, so the
//! announcement is one high-water number beside the count. On a witness
//! that durably names nothing (absent, unseated, unreadable, of an unknown
//! version) these three write nothing and answer: no continuity is left to
//! protect there and only the declared restore opens that store. The ledger
//! does not reach them on such a witness: it reads first, and refuses.
//!
//! # What a `reading` settles
//!
//! Only when the witness is seated, names the ledger and is of its epoch:
//!
//! - A pending intent. The row of the intent's own binding counts exactly
//!   that start, and the ledger's committed starts are the witness's plus
//!   one: ROLL FORWARD (the intent is removed, the count raised). The row
//!   counts less (or is gone), and the committed starts are equal: ROLL BACK
//!   (the intent is removed). Anything else: the intent is LEFT.
//! - The resolutions. The ledger counts exactly what the witness
//!   announced: the witness's count becomes the ledger's count (the roll
//!   forward of an announced resolution).
//! - Anything else: the witness UNSEATS itself, durably. That is a ledger
//!   that counts FEWER resolutions than the witness announced, MORE than it
//!   ever announced, fewer starts than the witness counts, MORE starts
//!   than it counts once the pending intent was settled, or level counts
//!   with an intent the settling LEFT (the row of its binding holds its
//!   start or a later one while the ledger counts no start more than the
//!   witness). It names nothing from then on, until the declared restore. An
//!   announced
//!   resolution the ledger does not hold is ambiguous (below). A resolution
//!   the witness never heard announced, or a start it never counted, is a
//!   mismatch: every resolution and every start is announced before the
//!   ledger writes it, the declared restore sets the witness to the
//!   ledger's counts and an enrollment starts both at zero, so no history
//!   of this witness and this ledger has the ledger ahead. The witness is
//!   older than the ledger, or the ledger is of another lineage, and
//!   neither carries. A witness that only read "behind" and stayed seated
//!   would read level again, with no declared restore, if the root were
//!   later put back to its own counts.
//!   And without unseating, acts that continuity does not gate (a
//!   completion arriving late, an operator's reconciliation) could raise the
//!   ledger's count back to the witness's on a history that was rolled back.
//!
//! All of these follow the ledger's record and start nothing.
//!
//! # What cannot be told from what
//!
//! Rolling a start forward: an intent whose record the ledger holds one
//! start ahead of the witness can only be the kill between the ledger's
//! commit and the witness's (or a witness older by that one write, which is
//! the same knowledge). A root that was put back is older and cannot hold
//! the record.
//!
//! Rolling a start back: an intent with no record is EITHER a kill before
//! the ledger's commit OR a kill between the two commits followed by a root
//! put back to before the record. These cannot be told apart. The verdict is
//! the same for both, and it is safe for one reason that the wiring must
//! keep: NOTHING IS HANDED OVER BEFORE `start_committed` SUCCEEDED. In both
//! cases the turn never ran, so starting it is a first start.
//!
//! Counting a resolution: a ledger that counts exactly what the witness
//! announced cannot be a root that was put back past an announced
//! resolution.
//!
//! An announced resolution the ledger does not hold is EITHER a kill before
//! the ledger's commit OR a kill after it followed by a root put back to
//! before that resolution. These cannot be told apart, and here the second
//! is not harmless: the turn ended, and its record reads started again. So
//! the verdict for both is the closed one: the witness unseats itself. The
//! price is availability: a kill between `intend_resolution` and the
//! ledger's commit closes the store until the declared restore, with or
//! without a rollback.
//!
//! # Crash points
//!
//! The process is killed at the point named; the root and the witness are
//! both as the kill left them. "Equal" is what the machine calls carried.
//!
//! | Kill | Witness vs ledger | After the next `reading` |
//! |------|-------------------|--------------------------|
//! | before `intend_start`, or inside its write before the rename | equal | equal |
//! | after `intend_start`, before the ledger's commit (or the transaction failed and `start_not_committed` was lost) | intent, no record, starts equal | rolled back; equal; the turn is still owed and is started, a first start |
//! | after the ledger's commit, before `start_committed` (or inside its write) | intent, record, ledger one start ahead | rolled forward; equal; the record says started and nothing was handed over yet |
//! | after `start_committed` | equal | equal |
//! | after `intend_resolution`, before the ledger's commit | a resolution announced, the ledger does not hold it | unseated: closed until the declared restore |
//! | after the ledger's commit of a resolution, before `resolutions_committed` | a resolution announced, the ledger holds it | counted; equal |
//! | between `enroll` and the creation's commit | a witness at zero for an identity no ledger holds | the next creation writes over it |
//!
//! # Restore combinations
//!
//! | What was put back | Witness vs ledger | Verdict |
//! |-------------------|-------------------|---------|
//! | the root, to before a committed start; witness kept | the ledger counts fewer starts | unseated: names nothing until the declared restore |
//! | the root, to after a start and before its resolution; witness kept | the ledger counts fewer resolutions than the witness announced | unseated, and stays so when a late completion raises the ledger's count again |
//! | the root, to before several resolutions; witness kept; then as many resolutions recorded with no reading in between | the first of them announces a count the witness already holds | refused and unseated at that announcement; the counts come level and the next reading names nothing |
//! | the root, to before the record of a pending intent (kill between the commits, then the rollback); witness kept | intent, no record, starts equal | the kill before the ledger's commit, exactly: rolled back, equal. Safe because nothing was handed over |
//! | the root, further back than a pending intent's record; witness kept | intent, the ledger counts fewer starts | the intent is left; unseated |
//! | the root, to before a resolution, after a kill between that resolution's commit and the witness's count of it; witness kept | a resolution announced, the ledger does not hold it | the kill before the ledger's commit, exactly: unseated |
//! | the root, to before a declared restore; witness kept | epochs differ | not carried; nothing is settled, adopted or unseated across epochs |
//! | the root, to before its ledger existed; witness kept | no ledger; its creation enrolls | refused: the witness holds starts or resolutions. The new ledger is created closed |
//! | the root, to an early copy with nothing started; witness lost | no witness | names nothing: closed until the declared restore |
//! | the root, to a moment after which it recorded no start and no resolution; witness kept | equal | carried. Everything else the root lost is not witnessed: a mark, a claim, an item's change |
//! | the witness, to an older moment; root kept | the ledger counts more starts | unseated: closed until the declared restore, also when the root is later put back to the witness's counts |
//! | the witness, to before a resolution's announcement; root kept | the ledger counts a resolution the witness never heard announced | unseated: closed until the declared restore |
//! | the witness, to its intent for the start the ledger recorded last; root kept | intent, record, ledger one start ahead | rolled forward: the same knowledge as the kill between the commits |
//! | the witness, to an intent whose binding's row does not hold that start, while the ledger is one ahead by another binding's start; root kept | intent, no record, ledger one start ahead | left; unseated. One binding's record never stands in for another's |
//! | the witness lost, or its directory unreachable | absent | names nothing |
//! | a declared restore (the epoch raised) and no re-seat | epochs differ | not carried until `reseat` |
//! | both, to the same moment | equal | carried. UNDETECTABLE by construction, and outside the supported restore, which keeps the witness |
//! | the witness lost and the root to before its ledger existed | no ledger, no witness | the creation enrolls a new witness. NOT DETECTED |
//!
//! No row ends in a start unless the witness equals the ledger.
//!
//! # A filesystem that loses or reorders the rename
//!
//! Every lost write leaves the witness OLDER than the process believed. In
//! process, the read back after the rename refuses the step: a lost intent
//! records no start, a lost commit hands nothing over. After a power loss an
//! older witness is one of the rows above: behind in starts, an intent that
//! settles from the ledger, or behind in announced resolutions, which
//! unseats it. What is relied on: a
//! rename within one directory replaces the file whole (a reader sees the
//! old file or the new one), and a file that was synced and whose directory
//! was synced survives a power loss. A kill of the process alone loses
//! nothing that was written. On targets without a directory sync a lost
//! rename is again an older witness.
//!
//! # Locks
//!
//! The store's write serialization is taken first, the witness's own lock
//! second. The witness never calls the store but through the view it is
//! handed. `reading` WRITES when it settles, so it is called only under the
//! store's write serialization: from a concurrent read snapshot it could
//! roll back the intent of a transaction that has not committed yet, or
//! unseat the witness against a ledger that only looks behind.
//! `observed_reading` and `observe` never write and are the calls for every
//! other reader. They report the witness as it stands, with one exception
//! that keeps them from saying more than a reading would: while the witness
//! has announced a resolution it has not counted they name nothing, and say
//! so: the reading's `announcement_outstanding` is set (by these two calls
//! only, never by `reading`) beside the witness's own epoch, and `observe`
//! answers a condition of its own (`AnnouncementOutstanding`). The ledger's
//! reader compares that epoch with the ledger's: across epochs no reading
//! settles an announcement. After a kill between a resolution's
//! announcement and the ledger's commit the stored counts are level with
//! the ledger, and the next `reading` unseats the witness; a reader that
//! took the stored counts would call that pair carried. The same condition
//! is true for a moment on a healthy host, while a resolution is between
//! its announcement and its count: it means "not settled yet", not "closed",
//! and a reader that shows it keeps it apart from a witness that names
//! nothing for good. A third call that never writes, `start_pending`, says
//! whether the file holds the intent of a start that no reading has settled
//! yet: with one pending, the stored counts are not the last word (the
//! settling may roll the start forward or back, or unseat the witness), so a
//! reader takes them as final only when it answers `false`. Only a file that
//! is there, holds a state and has no start pending answers `false`; no
//! file, and a file that holds no state, answer `true`.

// The ledger holds a witness through the trait and calls it; the file
// witness itself is opened by the host's start, which is another change.
// Until then only the module's own rows open one, hence the allow.
#![allow(dead_code, unused_imports)]

use super::{
    AttentionAttemptId, AttentionContinuityReading, AttentionContinuityWitness,
    AttentionLedgerHeadFacts, AttentionLedgerView,
};

/// Why a witness does or does not name the ledger, for the log and the read
/// surface. It decides nothing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum AttentionWitnessCondition {
    /// The witness is seated and of this ledger. `pending` is its intent, if
    /// one is waiting to be settled.
    NamesLedger { pending: Option<AttentionAttemptId> },
    /// The witness is seated and of this ledger, and has announced a
    /// resolution it has not counted. It names nothing until a reading has
    /// settled that announcement: its counts as they stand may be level
    /// with a ledger that the reading unseats it for.
    AnnouncementOutstanding,
    /// The witness is of this ledger and unseated itself: it read a ledger
    /// that does not hold exactly its counts. Only the declared restore
    /// seats it again.
    Unseated,
    /// The directory holds no witness of this store.
    Absent,
    /// The witness cannot be reached.
    Unavailable { detail: String },
    /// The file is not a witness in canonical form with a matching digest.
    Unreadable { detail: String },
    /// A witness of a version this binary does not know.
    UnknownVersion { version: u64 },
    /// The witness is of another store's ledger.
    OtherStore { witness_store_identity: String },
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) use file::{
    AttentionWitnessHoldRefusal, AttentionWitnessLocation, FileAttentionContinuityWitness,
};

#[cfg(not(target_arch = "wasm32"))]
mod file {
    use std::fmt::Write as _;
    use std::fs;
    use std::io::{ErrorKind, Write as _};
    use std::path::{Path, PathBuf};
    use std::sync::{Mutex, MutexGuard, PoisonError};

    use serde::{Deserialize, Serialize};
    use sha2::{Digest, Sha256};

    use super::{
        AttentionAttemptId, AttentionContinuityReading, AttentionContinuityWitness,
        AttentionLedgerHeadFacts, AttentionLedgerView, AttentionWitnessCondition,
    };
    use crate::machines::work_attention_continuity_witness as witness_dsl;
    use crate::types::{WorkAttentionBindingId, WorkNamespace};

    /// The witness machine's state: all that a witness file holds.
    pub(super) type WitnessState = witness_dsl::WorkAttentionContinuityWitnessMachineState;
    pub(super) type WitnessInput = witness_dsl::WorkAttentionContinuityWitnessInput;
    pub(super) type WitnessEffect = witness_dsl::WorkAttentionContinuityWitnessEffect;
    type WitnessPhase = witness_dsl::WorkAttentionContinuityWitnessPhase;
    type WitnessCondition = witness_dsl::AttentionWitnessCondition;

    const WITNESS_FORMAT: &str = "meerkat-workgraph-attention-continuity-witness";
    const WITNESS_VERSION: u64 = 1;
    /// A witness holds a few numbers and one attempt. A file beyond this is
    /// not one.
    const WITNESS_MAX_BYTES: u64 = 1024 * 1024;

    /// The state of a witness that was never written.
    pub(super) fn absent_state() -> WitnessState {
        witness_dsl::WorkAttentionContinuityWitnessMachineAuthority::new()
            .state()
            .clone()
    }

    /// Ask the machine: recover it from `state` and apply one input. The
    /// answer is its next state and the one effect of the arm that took the
    /// input; an input no arm takes is the machine's refusal.
    pub(super) fn ask(
        state: &WitnessState,
        input: WitnessInput,
    ) -> Result<(WitnessState, WitnessEffect), String> {
        use witness_dsl::WorkAttentionContinuityWitnessMachineMutator as _;
        let mut authority =
            witness_dsl::WorkAttentionContinuityWitnessMachineAuthority::recover_from_state(
                state.clone(),
            )
            .map_err(|refusal| {
                format!("the witness's state is not one its machine holds: {refusal:?}")
            })?;
        let transition = authority
            .apply(input)
            .map_err(|refusal| format!("the witness machine refused: {refusal:?}"))?;
        let mut effects = transition.into_effects().into_iter();
        match (effects.next(), effects.next()) {
            (Some(effect), None) => Ok((authority.state().clone(), effect)),
            _ => Err("the witness machine did not give exactly one answer".to_string()),
        }
    }

    /// The ledger's identity as the machine takes it: none for a ledger that
    /// names no store. No witness is ever of such a ledger (a written
    /// witness names one, and a file whose identity is empty is
    /// unreadable), so it reads as another ledger.
    pub(super) fn ledger_identity(identity: &str) -> Option<witness_dsl::AttentionLedgerIdentity> {
        (!identity.is_empty()).then(|| witness_dsl::AttentionLedgerIdentity(identity.to_string()))
    }

    /// An attempt's binding as one key: the JSON array of its realm,
    /// namespace and binding id.
    pub(super) fn binding_key(
        attempt: &AttentionAttemptId,
    ) -> witness_dsl::AttentionAttemptBinding {
        witness_dsl::AttentionAttemptBinding(
            serde_json::Value::from(vec![
                attempt.realm_id.as_str(),
                attempt.namespace.as_str(),
                attempt.binding_id.as_str(),
            ])
            .to_string(),
        )
    }

    /// The pending start as an attempt, when its key holds names the ledger
    /// can hold.
    fn pending_attempt(state: &WitnessState) -> Option<AttentionAttemptId> {
        let key = state.pending_start.as_ref()?;
        let (realm_id, namespace, binding_id) =
            serde_json::from_str::<(String, String, String)>(&key.0).ok()?;
        Some(AttentionAttemptId {
            realm_id,
            namespace: WorkNamespace::new(namespace).ok()?,
            binding_id: WorkAttentionBindingId::new(binding_id).ok()?,
            starts: state.pending_start_count,
        })
    }

    fn values(state: &WitnessState) -> AttentionContinuityReading {
        AttentionContinuityReading {
            names_ledger: true,
            epoch: state.epoch,
            starts: state.starts,
            resolutions: state.resolutions,
            announcement_outstanding: false,
        }
    }

    /// What one call comes to: the state the machine leaves, which the file
    /// then holds, and the answer the caller gets. Every function below
    /// that returns one asks the machine and maps its effect; none of them
    /// decides anything, and none touches a file.
    #[derive(Debug)]
    pub(super) struct Said<T> {
        pub(super) after: WitnessState,
        pub(super) answer: T,
    }

    impl<T> Said<Result<T, String>> {
        /// The machine refused: the state is as it was.
        fn refused(before: &WitnessState, refusal: String) -> Self {
            Self {
                after: before.clone(),
                answer: Err(refusal),
            }
        }
    }

    /// A reading: the machine's `SettleStart`, then its `Observe`, with the
    /// ledger's head and the row of the pending start's own binding.
    pub(super) fn say_reading(
        before: &WitnessState,
        head: &AttentionLedgerHeadFacts,
        row_starts: Option<u64>,
    ) -> Said<Result<AttentionContinuityReading, String>> {
        let settled = ask(
            before,
            WitnessInput::SettleStart {
                ledger_identity: ledger_identity(&head.store_identity),
                ledger_epoch: head.epoch,
                ledger_starts: head.committed_starts,
                row_known: row_starts.is_some(),
                row_starts: row_starts.unwrap_or(0),
            },
        )
        .and_then(|(settled, _)| {
            ask(
                &settled,
                WitnessInput::Observe {
                    ledger_identity: ledger_identity(&head.store_identity),
                    ledger_epoch: head.epoch,
                    ledger_starts: head.committed_starts,
                    ledger_resolutions: head.committed_resolutions,
                },
            )
        });
        match settled {
            Ok((
                after,
                WitnessEffect::WitnessObserved {
                    condition: WitnessCondition::Names,
                },
            )) => {
                let answer = Ok(values(&after));
                Said { after, answer }
            }
            Ok((after, _)) => Said {
                after,
                answer: Ok(AttentionContinuityReading::names_nothing()),
            },
            Err(refusal) => Said::refused(before, refusal),
        }
    }

    /// What the witness is to this ledger, as it stands: the machine's
    /// `Describe`. Nothing changes.
    pub(super) fn say_what_it_is(
        state: &WitnessState,
        head: &AttentionLedgerHeadFacts,
    ) -> (AttentionContinuityReading, AttentionWitnessCondition) {
        let nothing = AttentionContinuityReading::names_nothing();
        let described = ask(
            state,
            WitnessInput::Describe {
                ledger_identity: ledger_identity(&head.store_identity),
            },
        );
        let condition = match described {
            Ok((_, WitnessEffect::WitnessObserved { condition })) => condition,
            Ok(_) => {
                return (
                    nothing,
                    AttentionWitnessCondition::Unavailable {
                        detail: "the witness machine did not describe the witness".to_string(),
                    },
                );
            }
            Err(detail) => return (nothing, AttentionWitnessCondition::Unavailable { detail }),
        };
        match condition {
            WitnessCondition::Names => (
                values(state),
                AttentionWitnessCondition::NamesLedger {
                    pending: pending_attempt(state),
                },
            ),
            // Nothing is named, and the reading says why, so that a reader
            // keeps "not settled yet" apart from "closed". It carries the
            // witness's own epoch and no count: whether that epoch is the
            // ledger's is the reader's comparison (in another epoch no
            // reading settles the announcement, so it is not "not settled
            // yet" there).
            WitnessCondition::AnnouncementOutstanding => (
                AttentionContinuityReading {
                    epoch: state.epoch,
                    announcement_outstanding: true,
                    ..nothing
                },
                AttentionWitnessCondition::AnnouncementOutstanding,
            ),
            WitnessCondition::Unseated => (nothing, AttentionWitnessCondition::Unseated),
            WitnessCondition::OtherLedger => (
                nothing,
                AttentionWitnessCondition::OtherStore {
                    witness_store_identity: state
                        .store_identity
                        .as_ref()
                        .map(|identity| identity.0.clone())
                        .unwrap_or_default(),
                },
            ),
            WitnessCondition::Absent => (nothing, AttentionWitnessCondition::Absent),
        }
    }

    /// One bracket or seating call: ask the machine `input`; `taken` are
    /// the effects that answer `Ok`, `put_back` the one that unseats the
    /// witness and refuses.
    fn say(
        before: &WitnessState,
        input: WitnessInput,
        taken: &[WitnessEffect],
        put_back: Option<(WitnessEffect, String)>,
    ) -> Said<Result<(), String>> {
        match ask(before, input) {
            Ok((after, effect)) if taken.contains(&effect) => Said {
                after,
                answer: Ok(()),
            },
            Ok((after, effect)) => match put_back {
                Some((unseating, refusal)) if unseating == effect => Said {
                    after,
                    answer: Err(refusal),
                },
                // An answer this call does not know is refused. The state
                // the machine left is still the witness's state: the shell
                // does not decide that an arm did not happen.
                _ => Said {
                    after,
                    answer: Err(format!(
                        "the witness machine answered {effect:?}, which the call does not take"
                    )),
                },
            },
            Err(refusal) => Said::refused(before, refusal),
        }
    }

    pub(super) fn say_intend_start(
        before: &WitnessState,
        attempt: &AttentionAttemptId,
        ledger_starts_after: u64,
    ) -> Said<Result<(), String>> {
        say(
            before,
            WitnessInput::IntendStart {
                binding: binding_key(attempt),
                attempt_count: attempt.starts,
                ledger_starts_after,
            },
            &[WitnessEffect::StartAnnounced],
            Some((
                WitnessEffect::StartRefusedAsPutBack,
                format!(
                    "the start would be the ledger's {ledger_starts_after} and the witness counts {} starts: the ledger is behind its witness, which is unseated until the declared restore",
                    before.starts
                ),
            )),
        )
    }

    pub(super) fn say_start_committed(
        before: &WitnessState,
        attempt: &AttentionAttemptId,
        ledger_starts_after: u64,
    ) -> Said<Result<(), String>> {
        say(
            before,
            WitnessInput::StartCommitted {
                binding: binding_key(attempt),
                attempt_count: attempt.starts,
                ledger_starts_after,
            },
            &[
                WitnessEffect::StartCounted,
                WitnessEffect::StartAlreadyCounted,
            ],
            None,
        )
    }

    pub(super) fn say_start_not_committed(
        before: &WitnessState,
        attempt: &AttentionAttemptId,
    ) -> Said<Result<(), String>> {
        say(
            before,
            WitnessInput::StartNotCommitted {
                binding: binding_key(attempt),
                attempt_count: attempt.starts,
            },
            &[
                WitnessEffect::StartWithdrawn,
                WitnessEffect::StartNothingToWithdraw,
            ],
            None,
        )
    }

    pub(super) fn say_intend_resolution(
        before: &WitnessState,
        ledger_resolutions_after: u64,
    ) -> Said<Result<(), String>> {
        say(
            before,
            WitnessInput::IntendResolution {
                ledger_resolutions_after,
            },
            &[
                WitnessEffect::ResolutionAnnounced,
                WitnessEffect::ResolutionPassedBy,
            ],
            Some((
                WitnessEffect::ResolutionRefusedAsPutBack,
                format!(
                    "the resolution would be the ledger's {ledger_resolutions_after} and the witness holds {} announced: the ledger is behind its witness, which is unseated until the declared restore",
                    before.resolutions_intended
                ),
            )),
        )
    }

    pub(super) fn say_resolutions_committed(
        before: &WitnessState,
        ledger_resolutions_after: u64,
    ) -> Said<Result<(), String>> {
        say(
            before,
            WitnessInput::ResolutionCommitted {
                ledger_resolutions_after,
            },
            &[
                WitnessEffect::ResolutionCounted,
                WitnessEffect::ResolutionAlreadyCounted,
                WitnessEffect::ResolutionPassedBy,
            ],
            Some((
                WitnessEffect::ResolutionRefusedAsNeverAnnounced,
                format!(
                    "the ledger committed its resolution {ledger_resolutions_after} and the witness heard {} announced: a resolution that was never announced, and the witness is unseated until the declared restore",
                    before.resolutions_intended
                ),
            )),
        )
    }

    pub(super) fn say_resolution_not_committed(
        before: &WitnessState,
        ledger_resolutions_after: u64,
    ) -> Said<Result<(), String>> {
        say(
            before,
            WitnessInput::ResolutionNotCommitted {
                ledger_resolutions_after,
            },
            &[
                WitnessEffect::ResolutionWithdrawn,
                WitnessEffect::ResolutionNothingToWithdraw,
                WitnessEffect::ResolutionPassedBy,
            ],
            None,
        )
    }

    pub(super) fn say_enroll(
        before: &WitnessState,
        store_identity: &str,
    ) -> Said<Result<(), String>> {
        say(
            before,
            WitnessInput::Enroll {
                store_identity: ledger_identity(store_identity),
            },
            &[WitnessEffect::Enrolled],
            None,
        )
    }

    pub(super) fn say_reseat(
        before: &WitnessState,
        head: &AttentionLedgerHeadFacts,
    ) -> Said<Result<(), String>> {
        say(
            before,
            WitnessInput::Reseat {
                store_identity: ledger_identity(&head.store_identity),
                epoch: head.epoch,
                starts: head.committed_starts,
                resolutions: head.committed_resolutions,
            },
            &[WitnessEffect::Reseated],
            None,
        )
    }

    /// The first line of the file: the format's name and version, and the
    /// machine's state.
    #[derive(Debug, Serialize, Deserialize)]
    #[serde(deny_unknown_fields)]
    struct WitnessFileBody {
        format: String,
        version: u64,
        state: WitnessState,
    }

    /// The two members every version of the format begins with.
    #[derive(Debug, Deserialize)]
    struct WitnessProbe {
        format: String,
        version: u64,
    }

    fn digest_hex(bytes: &[u8]) -> String {
        let mut hex = String::with_capacity(64);
        for byte in Sha256::digest(bytes) {
            // Writing into a String does not fail.
            let _ = write!(hex, "{byte:02x}");
        }
        hex
    }

    fn encode_body(state: &WitnessState) -> Result<String, String> {
        serde_json::to_string(&WitnessFileBody {
            format: WITNESS_FORMAT.to_string(),
            version: WITNESS_VERSION,
            state: state.clone(),
        })
        .map_err(|error| error.to_string())
    }

    fn encode(state: &WitnessState) -> Result<Vec<u8>, String> {
        let line = encode_body(state)?;
        let digest = digest_hex(line.as_bytes());
        Ok(format!("{line}\n{digest}\n").into_bytes())
    }

    /// What the witness file says.
    #[derive(Debug, PartialEq)]
    enum WitnessRead {
        Absent,
        Unavailable { detail: String },
        Unreadable { detail: String },
        UnknownVersion { version: u64 },
        Current(WitnessState),
    }

    /// Read the bytes of a witness file. Strict in every step: the digest is
    /// checked before anything is parsed, the state must be one the machine
    /// holds, and the body must be exactly what this binary would have
    /// written for it.
    fn decode(bytes: &[u8]) -> WitnessRead {
        let unreadable = |detail: &str| WitnessRead::Unreadable {
            detail: detail.to_string(),
        };
        let Ok(text) = std::str::from_utf8(bytes) else {
            return unreadable("the file is not UTF-8");
        };
        let Some(text) = text.strip_suffix('\n') else {
            return unreadable("the file does not end with a line end");
        };
        let Some((line, digest)) = text.split_once('\n') else {
            return unreadable("the file has no digest line");
        };
        if digest_hex(line.as_bytes()) != digest {
            return unreadable("the digest does not match the body");
        }
        let Ok(probe) = serde_json::from_str::<WitnessProbe>(line) else {
            return unreadable("the body names no format and version");
        };
        if probe.format != WITNESS_FORMAT {
            return unreadable("the body is of another format");
        }
        if probe.version != WITNESS_VERSION {
            return WitnessRead::UnknownVersion {
                version: probe.version,
            };
        }
        let state = match serde_json::from_str::<WitnessFileBody>(line) {
            Ok(body) => body.state,
            Err(error) => return unreadable(&format!("the body is not a witness: {error}")),
        };
        // A file is written only for a witness that was written: the absent
        // state has none. And the identity a witness names is never empty.
        if state.lifecycle_phase == WitnessPhase::Absent {
            return unreadable("the file holds the state of a witness that was never written");
        }
        if state
            .store_identity
            .as_ref()
            .is_some_and(|identity| identity.0.is_empty())
        {
            return unreadable("the store identity is empty");
        }
        if let Err(refusal) =
            witness_dsl::WorkAttentionContinuityWitnessMachineAuthority::recover_from_state(
                state.clone(),
            )
        {
            return unreadable(&format!(
                "the state is not one the witness machine holds: {refusal:?}"
            ));
        }
        if encode_body(&state).ok().as_deref() != Some(line) {
            return unreadable("the body is not in canonical form");
        }
        WitnessRead::Current(state)
    }

    fn read_witness(file: &Path) -> WitnessRead {
        let metadata = match fs::symlink_metadata(file) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == ErrorKind::NotFound => return WitnessRead::Absent,
            Err(error) => {
                return WitnessRead::Unavailable {
                    detail: format!("the witness cannot be inspected: {error}"),
                };
            }
        };
        if !metadata.is_file() {
            return WitnessRead::Unreadable {
                detail: "the witness is not a regular file".to_string(),
            };
        }
        if metadata.len() > WITNESS_MAX_BYTES {
            return WitnessRead::Unreadable {
                detail: "the witness is larger than any witness".to_string(),
            };
        }
        match fs::read(file) {
            Ok(bytes) => decode(&bytes),
            Err(error) if error.kind() == ErrorKind::NotFound => WitnessRead::Absent,
            Err(error) => WitnessRead::Unavailable {
                detail: format!("the witness cannot be read: {error}"),
            },
        }
    }

    /// Where a store's witness lives: a file in a host-supplied directory
    /// outside the root that is restored.
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub(crate) struct AttentionWitnessLocation {
        directory: PathBuf,
        file: PathBuf,
    }

    impl AttentionWitnessLocation {
        /// The witness of the store labelled `store_label` in
        /// `witness_directory`. The directory must be absolute and exist (it
        /// is never created here: a missing directory may be an unmounted
        /// volume), and must not resolve to the restored root or inside it.
        /// The label is the store's stable name on this host, the same on
        /// every start; the file's name is derived from it.
        pub(crate) fn outside(
            restored_root: &Path,
            witness_directory: &Path,
            store_label: &str,
        ) -> Result<Self, String> {
            if store_label.is_empty() {
                return Err("the store has no label".to_string());
            }
            if !witness_directory.is_absolute() {
                return Err("the witness directory is not an absolute path".to_string());
            }
            let directory = fs::canonicalize(witness_directory)
                .map_err(|error| format!("the witness directory cannot be resolved: {error}"))?;
            if !directory.is_dir() {
                return Err("the witness directory is not a directory".to_string());
            }
            let root = fs::canonicalize(restored_root)
                .map_err(|error| format!("the restored root cannot be resolved: {error}"))?;
            if directory.starts_with(&root) {
                return Err(format!(
                    "the witness directory {} is inside the restored root {}",
                    directory.display(),
                    root.display()
                ));
            }
            let label = digest_hex(store_label.as_bytes());
            let file = directory.join(format!("attention-continuity-{}.witness", &label[..32]));
            Ok(Self { directory, file })
        }

        /// The witness file.
        pub(crate) fn file(&self) -> &Path {
            &self.file
        }

        fn sibling(&self, suffix: &str) -> PathBuf {
            let mut name = self.file.clone().into_os_string();
            name.push(suffix);
            PathBuf::from(name)
        }
    }

    /// The witness of one store as a file, held by this process. It is the
    /// shell of `WorkAttentionContinuityWitnessMachine`: the file holds that
    /// machine's state, every call recovers the machine from it, asks it,
    /// and writes the state it answers with. It keeps no rule of its own.
    ///
    /// It is safe to use after a panic inside one of its calls, which is
    /// what the trait's unwind bounds ask: it holds no count in memory,
    /// every call reads the state from the file and replaces the file whole
    /// by a rename, so a panic leaves the file a state some call wrote
    /// completely; and the step lock guards nothing but the order of the
    /// steps, so it is taken over poison on purpose.
    #[derive(Debug)]
    pub(crate) struct FileAttentionContinuityWitness {
        location: AttentionWitnessLocation,
        /// Serializes this process's steps. Taken after the store's write
        /// serialization, never before it.
        steps: Mutex<()>,
        /// The advisory lock that keeps a second process off the witness.
        _held: fs::File,
        #[cfg(test)]
        lose_next_rename: std::sync::atomic::AtomicBool,
    }

    /// The file witnesses that stores of this process were given, each by
    /// its address and the file it is: what a later host start on the same
    /// handle is compared with. An entry lives as long as its witness.
    static GIVEN_TO_STORES: Mutex<Vec<(usize, PathBuf)>> = Mutex::new(Vec::new());

    fn given_to_stores() -> MutexGuard<'static, Vec<(usize, PathBuf)>> {
        GIVEN_TO_STORES
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    impl Drop for FileAttentionContinuityWitness {
        fn drop(&mut self) {
            let address = std::ptr::from_ref(self).addr();
            given_to_stores().retain(|(given, _)| *given != address);
        }
    }

    impl FileAttentionContinuityWitness {
        /// Take hold of the witness at `location`. The file need not exist,
        /// and opening never makes one. An `Err` says why the witness cannot
        /// be held; the host then runs with none.
        pub(crate) fn open(location: AttentionWitnessLocation) -> Result<Self, String> {
            let held = fs::OpenOptions::new()
                .read(true)
                .write(true)
                .create(true)
                .truncate(false)
                .open(location.sibling(".lock"))
                .map_err(|error| format!("the witness's lock cannot be opened: {error}"))?;
            match held.try_lock() {
                Ok(()) => {}
                Err(fs::TryLockError::WouldBlock) => {
                    return Err("another holder has the witness open".to_string());
                }
                Err(fs::TryLockError::Error(error)) => {
                    return Err(format!("the witness's lock cannot be taken: {error}"));
                }
            }
            Ok(Self {
                location,
                steps: Mutex::new(()),
                _held: held,
                #[cfg(test)]
                lose_next_rename: std::sync::atomic::AtomicBool::new(false),
            })
        }

        fn step(&self) -> MutexGuard<'_, ()> {
            self.steps.lock().unwrap_or_else(PoisonError::into_inner)
        }

        fn read(&self) -> WitnessRead {
            read_witness(&self.location.file)
        }

        /// The machine's state as the file holds it: the absent state where
        /// no file is, and an error where the file holds no state to
        /// recover (it is torn, unreadable, of an unknown version or cannot
        /// be reached). That last case is the one the machine cannot own.
        fn state(&self) -> Result<WitnessState, WitnessRead> {
            match self.read() {
                WitnessRead::Current(state) => Ok(state),
                WitnessRead::Absent => Ok(absent_state()),
                no_state => Err(no_state),
            }
        }

        /// The same, for a step that answers with a reason.
        fn state_for_step(&self) -> Result<WitnessState, String> {
            self.state().map_err(|no_state| match no_state {
                WitnessRead::Unavailable { detail } | WitnessRead::Unreadable { detail } => detail,
                WitnessRead::UnknownVersion { version } => {
                    format!("the witness is of the unknown version {version}")
                }
                WitnessRead::Absent | WitnessRead::Current(_) => {
                    "the witness holds no state".to_string()
                }
            })
        }

        /// The same, for a resolution's step: `None` where the file is torn,
        /// unreadable or of an unknown version. Such a witness names nothing
        /// until a declared restore writes it anew, and a resolution passes
        /// it by. A witness that cannot be reached is an error: it may name
        /// the ledger.
        fn state_for_resolution(&self) -> Result<Option<WitnessState>, String> {
            match self.state() {
                Ok(state) => Ok(Some(state)),
                Err(WitnessRead::Unavailable { detail }) => Err(detail),
                Err(_) => Ok(None),
            }
        }

        fn rename_into_place(&self, next: &Path) -> std::io::Result<()> {
            #[cfg(test)]
            if self
                .lose_next_rename
                .swap(false, std::sync::atomic::Ordering::SeqCst)
            {
                // A filesystem that reports the rename and does not do it.
                return Ok(());
            }
            fs::rename(next, &self.location.file)
        }

        /// Replace the witness: written under a second name, synced, renamed
        /// over the file, the directory synced, and the file read back and
        /// compared. Called with the step lock held.
        fn write(&self, state: &WitnessState) -> Result<(), String> {
            let failed = |what: &str, error: &dyn std::fmt::Display| format!("{what}: {error}");
            let bytes = encode(state).map_err(|error| failed("encoding the witness", &error))?;
            let next = self.location.sibling(".next");
            let mut file = fs::OpenOptions::new()
                .write(true)
                .create(true)
                .truncate(true)
                .open(&next)
                .map_err(|error| failed("opening the next witness", &error))?;
            file.write_all(&bytes)
                .map_err(|error| failed("writing the next witness", &error))?;
            file.sync_all()
                .map_err(|error| failed("syncing the next witness", &error))?;
            drop(file);
            self.rename_into_place(&next)
                .map_err(|error| failed("renaming the next witness into place", &error))?;
            sync_directory(&self.location.directory)
                .map_err(|error| failed("syncing the witness directory", &error))?;
            match fs::read(&self.location.file) {
                Ok(written) if written == bytes => Ok(()),
                Ok(_) => Err("the witness does not read back as it was written".to_string()),
                Err(error) => Err(failed("reading the witness back", &error)),
            }
        }

        /// Keep what the machine said: write its state when it differs from
        /// the one that was read, and give its answer. A state that cannot
        /// be written is an error whatever the answer was.
        fn keep(
            &self,
            before: &WitnessState,
            said: Said<Result<(), String>>,
        ) -> Result<(), String> {
            let written = if said.after == *before {
                Ok(())
            } else {
                self.write(&said.after)
            };
            if before.lifecycle_phase == WitnessPhase::Seated
                && said.after.lifecycle_phase == WitnessPhase::Unseated
            {
                tracing::warn!(
                    witness_starts = before.starts,
                    witness_resolutions_announced = before.resolutions_intended,
                    written = written.is_ok(),
                    "a call of the attention weighing ledger does not fit what its continuity witness holds (an announcement at or below it, or the commit of a resolution that was never announced); the witness is unseated until the declared restore"
                );
            }
            said.answer.and(written)
        }

        /// The witness's raw values after its machine settled against
        /// `ledger`: the pending start first, then the counts, one write
        /// for both. It writes when the machine's state changed: call it
        /// only under the store's write serialization (the first call after
        /// a restart is the open-time check). A witness whose state cannot
        /// be written names nothing.
        pub(crate) fn reading(
            &self,
            ledger: &dyn AttentionLedgerView,
        ) -> AttentionContinuityReading {
            let _step = self.step();
            let nothing = AttentionContinuityReading::names_nothing();
            let Ok(before) = self.state() else {
                return nothing;
            };
            let head = ledger.head();
            // The row of the pending start's own binding: a raw reading. A
            // pending start whose key does not parse back into names the
            // ledger can hold has no row that can be asked for, and is
            // handed to the machine as a row that is not known: rolled back
            // on level starts, left otherwise. This shell writes the key
            // itself, so such a key comes only from another build's rules
            // for names.
            let row_starts = pending_attempt(&before).and_then(|attempt| {
                ledger.binding_starts(&attempt.realm_id, &attempt.namespace, &attempt.binding_id)
            });
            let said = say_reading(&before, &head, row_starts);
            if said.after != before
                && let Err(detail) = self.write(&said.after)
            {
                tracing::warn!(
                    %detail,
                    "the attention continuity witness could not write what its machine settled; it names nothing"
                );
                return nothing;
            }
            if before.lifecycle_phase == WitnessPhase::Seated
                && said.after.lifecycle_phase == WitnessPhase::Unseated
            {
                tracing::warn!(
                    witness_starts = said.after.starts,
                    ledger_starts = head.committed_starts,
                    witness_resolutions_announced = said.after.resolutions_intended,
                    ledger_resolutions = head.committed_resolutions,
                    "the attention weighing ledger and its continuity witness do not agree (the ledger is behind the witness, or counts a resolution that was never announced); the witness is unseated until the declared restore"
                );
            }
            match said.answer {
                Ok(reading) => reading,
                Err(detail) => {
                    tracing::warn!(
                        %detail,
                        "the attention continuity witness's machine gave no reading; the witness names nothing"
                    );
                    nothing
                }
            }
        }

        /// The witness's raw values as they are stored, and why it does or
        /// does not name the ledger (the machine's `Describe`). It never
        /// writes and settles nothing: the call for the read surface and
        /// the log.
        pub(crate) fn observe(
            &self,
            ledger: &dyn AttentionLedgerView,
        ) -> (AttentionContinuityReading, AttentionWitnessCondition) {
            let _step = self.step();
            let nothing = AttentionContinuityReading::names_nothing();
            match self.state() {
                Ok(state) => say_what_it_is(&state, &ledger.head()),
                Err(WitnessRead::Unreadable { detail }) => {
                    (nothing, AttentionWitnessCondition::Unreadable { detail })
                }
                Err(WitnessRead::UnknownVersion { version }) => (
                    nothing,
                    AttentionWitnessCondition::UnknownVersion { version },
                ),
                Err(WitnessRead::Unavailable { detail }) => {
                    (nothing, AttentionWitnessCondition::Unavailable { detail })
                }
                Err(WitnessRead::Absent | WitnessRead::Current(_)) => {
                    (nothing, AttentionWitnessCondition::Absent)
                }
            }
        }

        /// The stored values alone: `observe` without its reason.
        pub(crate) fn observed_reading(
            &self,
            ledger: &dyn AttentionLedgerView,
        ) -> AttentionContinuityReading {
            self.observe(ledger).0
        }

        /// Whether the file holds the intent of a start that no settling has
        /// rolled forward or back: the pending start of the stored state,
        /// read and nothing more. It asks the machine nothing that could
        /// change the state and writes nothing, so it is a call for a
        /// reader outside the store's write serialization. `false` says
        /// that a settling reading would find no start to settle, and only
        /// a file that is there, holds a state and has no pending start
        /// says it. Everything else answers `true`, and the caller then
        /// asks the settling reading: a file that holds no state to recover
        /// (torn, unreadable, of an unknown version, out of reach) cannot
        /// say; and NO FILE answers `true` as well, because the store asks
        /// this only after a read that found a witness naming the ledger,
        /// so a file that is not there now went away between the two reads
        /// (removed, or its volume out of reach), and what the first read
        /// saw is no longer what a settling reading would find.
        pub(crate) fn start_pending(&self) -> bool {
            let _step = self.step();
            match self.read() {
                WitnessRead::Current(state) => state.pending_start.is_some(),
                _ => true,
            }
        }

        /// Step 2 of a start: the machine's `IntendStart`. An `Err` means
        /// the start is not recorded: the machine refused the announcement,
        /// or its state could not be written. A start the witness already
        /// counts unseats it.
        pub(crate) fn intend_start(
            &self,
            attempt: &AttentionAttemptId,
            ledger_starts_after: u64,
        ) -> Result<(), String> {
            let _step = self.step();
            let before = self.state_for_step()?;
            self.keep(
                &before,
                say_intend_start(&before, attempt, ledger_starts_after),
            )
        }

        /// Step 4 of a start: the machine's `StartCommitted`. After an `Err`
        /// nothing is handed over.
        pub(crate) fn start_committed(
            &self,
            attempt: &AttentionAttemptId,
            ledger_starts_after: u64,
        ) -> Result<(), String> {
            let _step = self.step();
            let before = self.state_for_step()?;
            self.keep(
                &before,
                say_start_committed(&before, attempt, ledger_starts_after),
            )
        }

        /// The transaction did not commit: the machine's `StartNotCommitted`.
        /// When the removal cannot be written the announcement stays, and
        /// the next reading rolls it back.
        pub(crate) fn start_not_committed(
            &self,
            attempt: &AttentionAttemptId,
        ) -> Result<(), String> {
            let _step = self.step();
            let before = self.state_for_step()?;
            self.keep(&before, say_start_not_committed(&before, attempt))
        }

        /// Step 1 of a resolution: the machine's `IntendResolution`. After an
        /// `Err` the resolution is not recorded now. A count the witness
        /// already holds announced unseats it.
        pub(crate) fn intend_resolution(
            &self,
            ledger_resolutions_after: u64,
        ) -> Result<(), String> {
            let _step = self.step();
            let Some(before) = self.state_for_resolution()? else {
                return Ok(());
            };
            self.keep(
                &before,
                say_intend_resolution(&before, ledger_resolutions_after),
            )
        }

        /// Step 3 of a resolution: the machine's `ResolutionCommitted`. A
        /// failure to write undoes nothing: the announcement stands, and
        /// the next reading counts what the ledger holds. A count above
        /// what was announced is refused and unseats the witness.
        pub(crate) fn resolutions_committed(
            &self,
            ledger_resolutions_after: u64,
        ) -> Result<(), String> {
            let _step = self.step();
            let Some(before) = self.state_for_resolution()? else {
                return Ok(());
            };
            self.keep(
                &before,
                say_resolutions_committed(&before, ledger_resolutions_after),
            )
        }

        /// The resolution's transaction did not commit: the machine's
        /// `ResolutionNotCommitted`. Call it before the store's write
        /// serialization is released: a reading that runs first sees an
        /// announced resolution the ledger does not hold, and unseats.
        pub(crate) fn resolution_not_committed(
            &self,
            ledger_resolutions_after: u64,
        ) -> Result<(), String> {
            let _step = self.step();
            let Some(before) = self.state_for_resolution()? else {
                return Ok(());
            };
            self.keep(
                &before,
                say_resolution_not_committed(&before, ledger_resolutions_after),
            )
        }

        /// The first half of the ledger's creation, inside its transaction
        /// and before its commit: the machine's `Enroll`, for the identity
        /// the creation is about to commit. The machine takes it where no
        /// witness exists and over a witness at zero in the first epoch (a
        /// creation that was cut before it committed, or a ledger nothing
        /// was ever started on), and refuses it over any other. A witness
        /// file that holds no state to recover is refused as well: that is
        /// the witness of a ledger that was in use, the new ledger is
        /// created closed, and only the declared restore replaces it.
        pub(crate) fn enroll(&self, store_identity: &str) -> Result<(), String> {
            let _step = self.step();
            let before = self.state_for_step().map_err(|detail| {
                format!(
                    "a witness is there and cannot be read ({detail}); only the declared restore replaces it"
                )
            })?;
            self.keep(&before, say_enroll(&before, store_identity))
                .map_err(|detail| {
                    format!(
                        "{detail}: the creation names no store, or a witness of a ledger that was in use is there (epoch {}, {} starts, {} resolutions announced); only the declared restore replaces it",
                        before.epoch, before.starts, before.resolutions_intended
                    )
                })
        }

        /// The declared restore's call, after it raised the ledger's epoch:
        /// the machine's `Reseat` with the ledger's head. The witness then
        /// holds (this identity, this epoch, the ledger's counts), seated,
        /// whatever it held: the machine's answer does not depend on the
        /// state before, so a file that holds no state to recover is written
        /// over, and the file is written even when it already says so. It is
        /// the operator's statement that this ledger is the current one, and
        /// the only way a witness that is absent, unseated, of another store
        /// or epoch, or behind comes to name the ledger again.
        pub(crate) fn reseat(&self, head: &AttentionLedgerHeadFacts) -> Result<(), String> {
            let _step = self.step();
            let before = self.state().unwrap_or_else(|_| absent_state());
            let said = say_reseat(&before, head);
            said.answer?;
            self.write(&said.after)
        }

        #[cfg(test)]
        pub(super) fn lose_next_rename(&self) {
            self.lose_next_rename
                .store(true, std::sync::atomic::Ordering::SeqCst);
        }
    }

    /// Why a store was not given the host's file witness.
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub(crate) enum AttentionWitnessHoldRefusal {
        /// The place the host names does not pass the check (no label, a
        /// directory that is not absolute, does not exist or lies inside
        /// the restored root), or the witness there cannot be held (its
        /// lock cannot be opened, or another holder has it).
        Place { detail: String },
        /// This store handle already holds the file witness of another
        /// place, and keeps it.
        AnotherPlace { held: PathBuf, named: PathBuf },
        /// This store handle already holds a witness this entry did not
        /// give it, and keeps it.
        AnotherWitness,
        /// The store did not take the witness.
        Store { detail: String },
    }

    impl std::fmt::Display for AttentionWitnessHoldRefusal {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            match self {
                Self::Place { detail } | Self::Store { detail } => f.write_str(detail),
                Self::AnotherPlace { held, named } => write!(
                    f,
                    "this store holds the witness {} and keeps it; the host's start names {}",
                    held.display(),
                    named.display()
                ),
                Self::AnotherWitness => f.write_str(
                    "this store holds a continuity witness that is not a file witness of the host's start, and keeps it",
                ),
            }
        }
    }

    impl crate::store::SqliteWorkGraphStore {
        /// The host's start: take hold of this store's file witness in the
        /// host's directory and give it to the store. `state_root` is the
        /// root that is restored, `witness_directory` a directory outside it
        /// that exists, `store_label` the store's stable name on this host.
        /// An `Err` says why the store holds no witness; its ledger then
        /// starts nothing. A store takes one witness, once, and keeps it.
        /// On a handle that already holds one (a host that starts several
        /// times in one process over one handle) the place the call names
        /// is resolved and checked as on the first call, and compared with
        /// the place of the witness the handle holds: the same place
        /// answers `Ok` and opens nothing; another place, a place that does
        /// not pass the check, or a handle whose witness is not one this
        /// entry gave it, is an error, and the store keeps the witness it
        /// has. This is the text form of
        /// `try_hold_file_attention_continuity_witness`.
        pub(crate) fn hold_file_attention_continuity_witness(
            &self,
            state_root: &Path,
            witness_directory: &Path,
            store_label: &str,
        ) -> Result<(), String> {
            self.try_hold_file_attention_continuity_witness(
                state_root,
                witness_directory,
                store_label,
            )
            .map_err(|refusal| refusal.to_string())
        }

        /// The same, with the refusal as a value: a caller tells a place
        /// that differs from one that does not pass the check without
        /// reading a sentence. A second call from another thread, made
        /// while the first has opened the witness and the store has not
        /// taken it yet, is refused as a place another holder has
        /// (`Place`), though it names the same place; asked again it is Ok.
        pub(crate) fn try_hold_file_attention_continuity_witness(
            &self,
            state_root: &Path,
            witness_directory: &Path,
            store_label: &str,
        ) -> Result<(), AttentionWitnessHoldRefusal> {
            let location =
                AttentionWitnessLocation::outside(state_root, witness_directory, store_label)
                    .map_err(|detail| AttentionWitnessHoldRefusal::Place { detail })?;
            if let Some(held) = self.attention_continuity_witness() {
                let address = std::ptr::from_ref(held).cast::<()>().addr();
                let given = given_to_stores();
                return match given.iter().find(|(witness, _)| *witness == address) {
                    Some((_, file)) if *file == location.file => Ok(()),
                    Some((_, file)) => Err(AttentionWitnessHoldRefusal::AnotherPlace {
                        held: file.clone(),
                        named: location.file,
                    }),
                    None => Err(AttentionWitnessHoldRefusal::AnotherWitness),
                };
            }
            let witness = std::sync::Arc::new(
                FileAttentionContinuityWitness::open(location.clone())
                    .map_err(|detail| AttentionWitnessHoldRefusal::Place { detail })?,
            );
            // Noted before the store takes it: a start on this handle from
            // another thread finds the place as soon as it finds the witness.
            // A witness the store does not take is dropped, and its note
            // with it.
            given_to_stores().push((std::sync::Arc::as_ptr(&witness).addr(), location.file));
            self.hold_attention_continuity_witness(witness)
                .map_err(|error| AttentionWitnessHoldRefusal::Store {
                    detail: error.to_string(),
                })
        }
    }

    impl AttentionContinuityWitness for FileAttentionContinuityWitness {
        fn reading(&self, ledger: &dyn AttentionLedgerView) -> AttentionContinuityReading {
            Self::reading(self, ledger)
        }

        fn observed_reading(&self, ledger: &dyn AttentionLedgerView) -> AttentionContinuityReading {
            Self::observed_reading(self, ledger)
        }

        fn start_pending(&self) -> bool {
            Self::start_pending(self)
        }

        fn intend_start(
            &self,
            attempt: &AttentionAttemptId,
            ledger_starts_after: u64,
        ) -> Result<(), String> {
            Self::intend_start(self, attempt, ledger_starts_after)
        }

        fn start_committed(
            &self,
            attempt: &AttentionAttemptId,
            ledger_starts_after: u64,
        ) -> Result<(), String> {
            Self::start_committed(self, attempt, ledger_starts_after)
        }

        fn start_not_committed(&self, attempt: &AttentionAttemptId) {
            if let Err(detail) = Self::start_not_committed(self, attempt) {
                tracing::warn!(
                    %detail,
                    "the attention continuity witness could not remove the intent of a start that did not commit; the next reading settles it"
                );
            }
        }

        fn intend_resolution(&self, ledger_resolutions_after: u64) -> Result<(), String> {
            Self::intend_resolution(self, ledger_resolutions_after)
        }

        fn resolutions_committed(&self, ledger_resolutions_after: u64) -> Result<(), String> {
            Self::resolutions_committed(self, ledger_resolutions_after)
        }

        fn resolution_not_committed(&self, ledger_resolutions_after: u64) {
            if let Err(detail) = Self::resolution_not_committed(self, ledger_resolutions_after) {
                tracing::warn!(
                    %detail,
                    "the attention continuity witness could not withdraw the announcement of a resolution that did not commit; the next reading unseats it"
                );
            }
        }

        fn enroll(&self, store_identity: &str) -> Result<(), String> {
            Self::enroll(self, store_identity)
        }

        fn reseat(&self, head: &AttentionLedgerHeadFacts) -> Result<(), String> {
            Self::reseat(self, head)
        }
    }

    #[cfg(unix)]
    fn sync_directory(directory: &Path) -> std::io::Result<()> {
        fs::File::open(directory)?.sync_all()
    }

    #[cfg(not(unix))]
    fn sync_directory(_directory: &Path) -> std::io::Result<()> {
        // No directory handle to sync here. A rename that is lost with the
        // power leaves an older witness, which does not match.
        Ok(())
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
#[allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]
mod tests {
    //! Every row of the module's crash and restore tables, with the ledger's
    //! side played by plain values: a kill is the witness handle dropped and
    //! opened again, a rollback of the root is an older copy of the ledger's
    //! values, a rollback of the witness is an older copy of its file. Files
    //! live in temporary directories only. "Carried" is the machine's
    //! reading of the values, played here by `Ledger::carried_by`.

    use std::collections::BTreeMap;
    use std::fs;
    use std::path::PathBuf;
    use std::sync::{Arc, Mutex};

    use chrono::Utc;
    use sha2::{Digest, Sha256};

    use super::super::{
        AttentionLedgerCreation, AttentionTurnEnd, AttentionTurnStartDecision,
        AttentionTurnStartOffer,
    };
    use super::*;
    use crate::machines::work_attention_lifecycle::{
        AttentionRunTerminal, AttentionWeighingRecord,
    };
    use crate::{
        AttentionDelegatedAuthority, AttentionProjectionPolicy, BreakGlassAttentionReassignRequest,
        GoalAttentionTarget, GoalCreateRequest, SqliteWorkGraphStore, UpdateWorkItemRequest,
        WorkAttentionBinding, WorkAttentionBindingId, WorkAttentionMode, WorkCompletionPolicy,
        WorkGraphService, WorkItem, WorkNamespace,
    };

    /// The ledger's side: the head's four members and each binding's count.
    #[derive(Debug, Clone)]
    struct Ledger {
        identity: String,
        epoch: u64,
        committed: u64,
        resolutions: u64,
        rows: BTreeMap<String, u64>,
    }

    impl Ledger {
        fn new(identity: &str) -> Self {
            Self {
                identity: identity.to_string(),
                epoch: 1,
                committed: 0,
                resolutions: 0,
                rows: BTreeMap::from([("a".to_string(), 0), ("b".to_string(), 0)]),
            }
        }

        fn facts(&self) -> AttentionLedgerHeadFacts {
            AttentionLedgerHeadFacts {
                store_identity: self.identity.clone(),
                epoch: self.epoch,
                committed_starts: self.committed,
                committed_resolutions: self.resolutions,
                enrolled: true,
            }
        }

        /// The attempt the next start of `binding` would be.
        fn next_attempt(&self, binding: &str) -> AttentionAttemptId {
            attempt(binding, self.rows[binding] + 1)
        }

        /// The ledger's commit of a start.
        fn record_start(&mut self, binding: &str) {
            *self.rows.get_mut(binding).unwrap() += 1;
            self.committed += 1;
        }

        /// The ledger's commit of a completion, a withdrawal, a
        /// reconciliation or an incomplete end.
        fn record_resolution(&mut self) {
            self.resolutions += 1;
        }

        fn declare_restored(&mut self) {
            self.epoch += 1;
        }

        /// What the machine compares: the witness's values against this
        /// ledger's own.
        fn carried_by(&self, reading: AttentionContinuityReading) -> bool {
            reading.names_ledger
                && reading.epoch == self.epoch
                && reading.starts == self.committed
                && reading.resolutions == self.resolutions
        }
    }

    impl AttentionLedgerView for Ledger {
        fn head(&self) -> AttentionLedgerHeadFacts {
            self.facts()
        }

        fn binding_starts(
            &self,
            realm_id: &str,
            namespace: &WorkNamespace,
            binding_id: &WorkAttentionBindingId,
        ) -> Option<u64> {
            if realm_id != "realm" || namespace != &WorkNamespace::default_namespace() {
                return None;
            }
            self.rows.get(binding_id.as_str()).copied()
        }
    }

    fn attempt(binding: &str, starts: u64) -> AttentionAttemptId {
        AttentionAttemptId {
            realm_id: "realm".to_string(),
            namespace: WorkNamespace::default_namespace(),
            binding_id: WorkAttentionBindingId::new(binding).unwrap(),
            starts,
        }
    }

    fn values(epoch: u64, starts: u64, resolutions: u64) -> AttentionContinuityReading {
        AttentionContinuityReading {
            names_ledger: true,
            epoch,
            starts,
            resolutions,
            announcement_outstanding: false,
        }
    }

    const NOTHING: AttentionContinuityReading = AttentionContinuityReading::names_nothing();
    /// What the read that settles nothing answers while an announced
    /// resolution is not counted, for a witness of the first epoch: nothing
    /// is named, and it says why and of which epoch the witness is.
    const OUTSTANDING: AttentionContinuityReading = AttentionContinuityReading {
        epoch: 1,
        announcement_outstanding: true,
        ..NOTHING
    };

    /// A restored root and, beside it, the host's witness directory.
    struct Scene {
        _dir: tempfile::TempDir,
        root: PathBuf,
        witness_directory: PathBuf,
    }

    impl Scene {
        fn new() -> Self {
            let dir = tempfile::tempdir().unwrap();
            let root = dir.path().join("root");
            let witness_directory = dir.path().join("witness");
            fs::create_dir(&root).unwrap();
            fs::create_dir(&witness_directory).unwrap();
            Self {
                _dir: dir,
                root,
                witness_directory,
            }
        }

        fn location(&self) -> AttentionWitnessLocation {
            AttentionWitnessLocation::outside(&self.root, &self.witness_directory, "store").unwrap()
        }

        fn file(&self) -> PathBuf {
            self.location().file().to_path_buf()
        }

        fn bytes(&self) -> Vec<u8> {
            fs::read(self.file()).unwrap()
        }

        /// A process starting: it takes hold of the witness.
        fn open(&self) -> FileAttentionContinuityWitness {
            FileAttentionContinuityWitness::open(self.location()).unwrap()
        }

        /// A ledger and its witness as the ledger's creation leaves them.
        fn created(&self) -> (Ledger, FileAttentionContinuityWitness) {
            let ledger = Ledger::new("store-1");
            let witness = self.open();
            witness.enroll(&ledger.identity).unwrap();
            (ledger, witness)
        }
    }

    /// One whole start: the reading, the intent, the ledger's commit, the
    /// witness's commit.
    fn start(
        witness: &FileAttentionContinuityWitness,
        ledger: &mut Ledger,
        binding: &str,
    ) -> AttentionAttemptId {
        assert!(ledger.carried_by(witness.reading(ledger)));
        let attempt = ledger.next_attempt(binding);
        witness
            .intend_start(&attempt, ledger.committed + 1)
            .unwrap();
        ledger.record_start(binding);
        witness.start_committed(&attempt, ledger.committed).unwrap();
        attempt
    }

    /// One whole resolution: the announcement, the ledger's commit, the
    /// witness's count.
    fn resolve(witness: &FileAttentionContinuityWitness, ledger: &mut Ledger) {
        witness.intend_resolution(ledger.resolutions + 1).unwrap();
        ledger.record_resolution();
        witness.resolutions_committed(ledger.resolutions).unwrap();
    }

    /// A file of two lines whose digest is right for whatever the body is.
    fn sealed(body: &str) -> Vec<u8> {
        let mut digest = String::new();
        for byte in Sha256::digest(body.as_bytes()) {
            digest.push_str(&format!("{byte:02x}"));
        }
        format!("{body}\n{digest}\n").into_bytes()
    }

    /// The body this version writes for a seated witness of epoch 1 with
    /// no resolution announced beyond its count: the machine's state under
    /// the format's name and version. `pending` is `"null"` or a
    /// `pending_line`.
    fn body_of(identity: &str, starts: u64, resolutions: u64, pending: &str) -> String {
        let pending = if pending == "null" {
            "\"pending_start\":null,\"pending_start_count\":0".to_string()
        } else {
            pending.to_string()
        };
        format!(
            "{{\"format\":\"meerkat-workgraph-attention-continuity-witness\",\"version\":1,\"state\":{{\"lifecycle_phase\":\"seated\",\"store_identity\":\"{identity}\",\"epoch\":1,\"starts\":{starts},\"resolutions\":{resolutions},\"resolutions_intended\":{resolutions},{pending}}}}}"
        )
    }

    /// The same body with resolutions announced up to `intended`.
    fn announcing(body: &str, intended: u64) -> String {
        let (before, after) = body.split_once("\"resolutions_intended\":").unwrap();
        let (_, rest) = after.split_once(',').unwrap();
        format!("{before}\"resolutions_intended\":{intended},{rest}")
    }

    /// The two members of a pending start: the key of its binding (the JSON
    /// array of realm, namespace and binding id, as a string) and its count.
    fn pending_line(binding: &str, starts: u64) -> String {
        format!(
            "\"pending_start\":\"[\\\"realm\\\",\\\"default\\\",\\\"{binding}\\\"]\",\"pending_start_count\":{starts}"
        )
    }

    fn unseated(body: &str) -> String {
        body.replacen(
            "\"lifecycle_phase\":\"seated\"",
            "\"lifecycle_phase\":\"unseated\"",
            1,
        )
    }

    // ---- the positive case -------------------------------------------------

    #[test]
    fn a_clean_stop_reopens_with_the_ledgers_values() {
        let scene = Scene::new();
        let (mut ledger, witness) = scene.created();
        start(&witness, &mut ledger, "a");
        resolve(&witness, &mut ledger);
        start(&witness, &mut ledger, "b");
        start(&witness, &mut ledger, "a");
        let stopped = scene.bytes();
        drop(witness);

        let witness = scene.open();
        assert_eq!(witness.reading(&ledger), values(1, 3, 1));
        assert!(ledger.carried_by(witness.reading(&ledger)));
        // Reading a witness that equals the ledger writes nothing.
        assert_eq!(scene.bytes(), stopped);
        // And the next start and resolution go through.
        assert_eq!(start(&witness, &mut ledger, "b"), attempt("b", 2));
        resolve(&witness, &mut ledger);
        assert_eq!(witness.reading(&ledger), values(1, 4, 2));
    }

    #[test]
    fn the_file_is_two_lines_a_canonical_body_and_its_digest() {
        let scene = Scene::new();
        let (mut ledger, witness) = scene.created();
        assert_eq!(scene.bytes(), sealed(&body_of("store-1", 0, 0, "null")));
        start(&witness, &mut ledger, "a");
        resolve(&witness, &mut ledger);
        witness
            .intend_start(&attempt("b", 1), ledger.committed + 1)
            .unwrap();
        assert_eq!(
            scene.bytes(),
            sealed(&body_of("store-1", 1, 1, &pending_line("b", 1)))
        );
    }

    // ---- crash points of a start ---------------------------------------------

    #[test]
    fn a_kill_before_the_intent_or_inside_its_write_leaves_the_witness_equal() {
        let scene = Scene::new();
        let (mut ledger, witness) = scene.created();
        let created = scene.bytes();
        drop(witness);
        // The write was begun and killed before its rename: the second name
        // holds a torn file. It is not the witness and is never read.
        let mut next = scene.file().into_os_string();
        next.push(".next");
        fs::write(&next, b"{\"format\":\"meerkat-workgra").unwrap();

        let witness = scene.open();
        assert_eq!(witness.reading(&ledger), values(1, 0, 0));
        assert_eq!(scene.bytes(), created);
        start(&witness, &mut ledger, "a");
    }

    #[test]
    fn a_kill_after_the_intent_is_rolled_back_at_open_and_the_turn_starts_once() {
        let scene = Scene::new();
        let (mut ledger, witness) = scene.created();
        start(&witness, &mut ledger, "b");
        let before = scene.bytes();
        witness
            .intend_start(&attempt("a", 1), ledger.committed + 1)
            .unwrap();
        // Killed before the ledger's commit.
        drop(witness);

        let witness = scene.open();
        // Observing settles nothing.
        assert_eq!(
            witness.observe(&ledger),
            (
                values(1, 1, 0),
                AttentionWitnessCondition::NamesLedger {
                    pending: Some(attempt("a", 1)),
                }
            )
        );
        assert_ne!(scene.bytes(), before);
        // The reading does: the intent is withdrawn, nothing is counted.
        assert_eq!(witness.reading(&ledger), values(1, 1, 0));
        assert_eq!(scene.bytes(), before);
        assert!(ledger.carried_by(witness.reading(&ledger)));
        // The turn is still owed and its start is the first one.
        assert_eq!(start(&witness, &mut ledger, "a"), attempt("a", 1));
    }

    #[test]
    fn a_kill_after_the_ledgers_commit_is_rolled_forward_at_open() {
        let scene = Scene::new();
        let (mut ledger, witness) = scene.created();
        start(&witness, &mut ledger, "b");
        witness
            .intend_start(&attempt("a", 1), ledger.committed + 1)
            .unwrap();
        ledger.record_start("a");
        // Killed between the ledger's commit and the witness's.
        drop(witness);

        let witness = scene.open();
        // Unsettled, the stored count is one short of the ledger's.
        let stored = witness.observed_reading(&ledger);
        assert_eq!(stored, values(1, 1, 0));
        assert!(!ledger.carried_by(stored));
        // The cut does not close the store: the reading rolls forward.
        assert_eq!(witness.reading(&ledger), values(1, 2, 0));
        assert!(ledger.carried_by(witness.reading(&ledger)));
        assert_eq!(scene.bytes(), sealed(&body_of("store-1", 2, 0, "null")));
    }

    #[test]
    fn a_start_another_decision_rolled_forward_still_commits() {
        let scene = Scene::new();
        let (mut ledger, witness) = scene.created();
        let first = attempt("a", 1);
        witness.intend_start(&first, 1).unwrap();
        ledger.record_start("a");
        // Before the first start's own commit call, the next decision's
        // transaction reads the witness and settles the intent.
        assert_eq!(witness.reading(&ledger), values(1, 1, 0));
        let rolled_forward = scene.bytes();
        // It announces its own start.
        let second = attempt("b", 1);
        witness.intend_start(&second, 2).unwrap();
        let announced = scene.bytes();
        // The first start's commit call arrives late and has nothing to do.
        witness.start_committed(&first, 1).unwrap();
        assert_eq!(scene.bytes(), announced);
        assert_ne!(announced, rolled_forward);
        ledger.record_start("b");
        witness.start_committed(&second, 2).unwrap();
        assert_eq!(witness.reading(&ledger), values(1, 2, 0));
        // A commit call that was already made has nothing to do either.
        witness.start_committed(&second, 2).unwrap();
        assert_eq!(scene.bytes(), sealed(&body_of("store-1", 2, 0, "null")));
    }

    #[test]
    fn a_transaction_that_did_not_commit_withdraws_its_own_intent_only() {
        let scene = Scene::new();
        let (ledger, witness) = scene.created();
        let created = scene.bytes();
        witness.intend_start(&attempt("a", 1), 1).unwrap();
        let announced = scene.bytes();

        // Another attempt's call leaves this intent.
        for other in [attempt("b", 1), attempt("a", 2)] {
            witness.start_not_committed(&other).unwrap();
            assert_eq!(scene.bytes(), announced);
        }
        witness.start_not_committed(&attempt("a", 1)).unwrap();
        assert_eq!(scene.bytes(), created);
        assert_eq!(witness.reading(&ledger), values(1, 0, 0));
        // With nothing pending the call does nothing.
        witness.start_not_committed(&attempt("a", 1)).unwrap();
        assert_eq!(scene.bytes(), created);
    }

    #[test]
    fn an_intent_is_refused_out_of_order() {
        let scene = Scene::new();
        let (mut ledger, witness) = scene.created();
        start(&witness, &mut ledger, "a");
        let counted = scene.bytes();

        // Further ahead than the next start the witness counts: the witness
        // is behind, and stays as it is.
        for ledger_starts_after in [3, 9] {
            assert!(
                witness
                    .intend_start(&attempt("b", 1), ledger_starts_after)
                    .is_err()
            );
        }
        // An attempt that names no start.
        assert!(witness.intend_start(&attempt("b", 0), 2).is_err());
        assert_eq!(scene.bytes(), counted);

        // While another intent is pending.
        witness.intend_start(&attempt("b", 1), 2).unwrap();
        let announced = scene.bytes();
        assert!(witness.intend_start(&attempt("a", 2), 2).is_err());
        assert!(witness.intend_start(&attempt("b", 1), 2).is_err());
        assert_eq!(scene.bytes(), announced);
    }

    #[test]
    fn a_commit_is_refused_unless_it_is_the_pending_intents_or_already_counted() {
        let scene = Scene::new();
        let (mut ledger, witness) = scene.created();
        start(&witness, &mut ledger, "a");
        let counted = scene.bytes();

        // No intent, and the witness does not count that start.
        assert!(witness.start_committed(&attempt("b", 1), 2).is_err());
        assert_eq!(scene.bytes(), counted);

        witness.intend_start(&attempt("b", 1), 2).unwrap();
        let announced = scene.bytes();
        // Another attempt than the pending one, which the witness does not
        // count.
        assert!(witness.start_committed(&attempt("a", 2), 2).is_err());
        assert!(witness.start_committed(&attempt("b", 2), 2).is_err());
        // The pending attempt under another count than the next.
        assert!(witness.start_committed(&attempt("b", 1), 3).is_err());
        assert!(witness.start_committed(&attempt("b", 1), 1).is_err());
        assert_eq!(scene.bytes(), announced);
        // A start the witness counts already has nothing left to commit,
        // whatever is pending: the call answers and writes nothing.
        witness.start_committed(&attempt("a", 1), 1).unwrap();
        assert_eq!(scene.bytes(), announced);
        witness.start_committed(&attempt("b", 1), 2).unwrap();
        assert_eq!(scene.bytes(), sealed(&body_of("store-1", 2, 0, "null")));
    }

    // ---- resolutions -----------------------------------------------------------

    #[test]
    fn a_resolution_is_announced_then_counted_and_out_of_order_calls_keep_the_larger_count() {
        let scene = Scene::new();
        let (mut ledger, witness) = scene.created();
        start(&witness, &mut ledger, "a");
        let started = body_of("store-1", 1, 0, "null");

        // Announced before the ledger's commit, counted after it, with no
        // reading in between.
        witness.intend_resolution(1).unwrap();
        assert_eq!(scene.bytes(), sealed(&announcing(&started, 1)));
        // While the announcement is not counted the read that settles
        // nothing names nothing, and says why.
        assert_eq!(witness.observed_reading(&ledger), OUTSTANDING);
        assert_eq!(
            witness.observe(&ledger),
            (
                OUTSTANDING,
                AttentionWitnessCondition::AnnouncementOutstanding
            )
        );
        ledger.record_resolution();
        witness.resolutions_committed(1).unwrap();
        assert_eq!(scene.bytes(), sealed(&body_of("store-1", 1, 1, "null")));
        assert_eq!(witness.observed_reading(&ledger), values(1, 1, 1));

        // Two resolutions commit one after the other; their counts arrive
        // the other way round.
        witness.intend_resolution(2).unwrap();
        ledger.record_resolution();
        witness.intend_resolution(3).unwrap();
        ledger.record_resolution();
        assert_eq!(
            scene.bytes(),
            sealed(&announcing(&body_of("store-1", 1, 1, "null"), 3))
        );
        witness.resolutions_committed(3).unwrap();
        let counted = scene.bytes();
        assert_eq!(counted, sealed(&body_of("store-1", 1, 3, "null")));
        witness.resolutions_committed(2).unwrap();
        witness.resolutions_committed(3).unwrap();
        witness.resolutions_committed(0).unwrap();
        assert_eq!(scene.bytes(), counted);
        assert_eq!(witness.reading(&ledger), values(1, 1, 3));
        assert!(ledger.carried_by(witness.reading(&ledger)));
    }

    #[test]
    fn a_kill_after_the_ledgers_commit_of_a_resolution_is_counted_at_open() {
        let scene = Scene::new();
        let (mut ledger, witness) = scene.created();
        start(&witness, &mut ledger, "a");
        witness.intend_resolution(1).unwrap();
        ledger.record_resolution();
        // Killed between the ledger's commit and the witness's count.
        drop(witness);

        let witness = scene.open();
        // The announcement is not counted yet: the read that settles
        // nothing names nothing until a reading has settled it.
        assert_eq!(
            witness.observe(&ledger),
            (
                OUTSTANDING,
                AttentionWitnessCondition::AnnouncementOutstanding
            )
        );
        // The ledger holds the announced resolution: the cut does not close
        // the store.
        assert_eq!(witness.reading(&ledger), values(1, 1, 1));
        assert!(ledger.carried_by(witness.reading(&ledger)));
        assert_eq!(scene.bytes(), sealed(&body_of("store-1", 1, 1, "null")));
    }

    #[test]
    fn a_kill_between_the_announcement_and_the_ledgers_commit_closes_the_store() {
        let scene = Scene::new();
        let (mut ledger, witness) = scene.created();
        start(&witness, &mut ledger, "a");
        witness.intend_resolution(1).unwrap();
        // Killed before the ledger's commit. No rollback: the root is as the
        // kill left it, and holds no resolution.
        drop(witness);

        let witness = scene.open();
        // The stored counts are level with the ledger's own. The read that
        // settles nothing does not name the ledger on them: a resolution
        // was announced and is not counted, and the reading that settles
        // unseats the witness. The read writes nothing.
        let killed = scene.bytes();
        assert_eq!(witness.observed_reading(&ledger), OUTSTANDING);
        assert_eq!(
            witness.observe(&ledger),
            (
                OUTSTANDING,
                AttentionWitnessCondition::AnnouncementOutstanding
            )
        );
        assert_eq!(scene.bytes(), killed);
        assert_eq!(witness.reading(&ledger), NOTHING);
        assert_eq!(
            scene.bytes(),
            sealed(&unseated(&announcing(&body_of("store-1", 1, 0, "null"), 1)))
        );
        assert_eq!(
            witness.observe(&ledger),
            (NOTHING, AttentionWitnessCondition::Unseated)
        );
        assert!(witness.intend_start(&attempt("b", 1), 2).is_err());
        // The declared restore reopens it.
        ledger.declare_restored();
        witness.reseat(&ledger.facts()).unwrap();
        assert_eq!(witness.reading(&ledger), values(2, 1, 0));
        assert!(ledger.carried_by(witness.reading(&ledger)));
        start(&witness, &mut ledger, "b");
    }

    #[test]
    fn a_resolution_whose_transaction_did_not_commit_is_withdrawn() {
        let scene = Scene::new();
        let (mut ledger, witness) = scene.created();
        start(&witness, &mut ledger, "a");
        let started = scene.bytes();

        // The transaction fails; the store withdraws the announcement before
        // it releases its write serialization, so no reading sees it.
        witness.intend_resolution(1).unwrap();
        witness.resolution_not_committed(1).unwrap();
        assert_eq!(scene.bytes(), started);
        assert_eq!(witness.reading(&ledger), values(1, 1, 0));
        assert!(ledger.carried_by(witness.reading(&ledger)));

        // Only the newest announcement is withdrawn, and never one the
        // witness counts.
        witness.intend_resolution(1).unwrap();
        ledger.record_resolution();
        witness.intend_resolution(2).unwrap();
        let two_announced = scene.bytes();
        witness.resolution_not_committed(1).unwrap();
        assert_eq!(scene.bytes(), two_announced);
        witness.resolution_not_committed(3).unwrap();
        assert_eq!(scene.bytes(), two_announced);
        witness.resolution_not_committed(2).unwrap();
        assert_eq!(
            scene.bytes(),
            sealed(&announcing(&body_of("store-1", 1, 0, "null"), 1))
        );
        witness.resolutions_committed(1).unwrap();
        let counted = scene.bytes();
        witness.resolution_not_committed(1).unwrap();
        assert_eq!(scene.bytes(), counted);
        assert_eq!(witness.reading(&ledger), values(1, 1, 1));
    }

    #[test]
    fn a_withdrawal_that_comes_after_a_reading_finds_the_witness_unseated() {
        let scene = Scene::new();
        let (mut ledger, witness) = scene.created();
        start(&witness, &mut ledger, "a");
        // The order the store must not allow: the failed transaction's
        // withdrawal arrives after another transaction's reading.
        witness.intend_resolution(1).unwrap();
        assert_eq!(witness.reading(&ledger), NOTHING);
        let closed = scene.bytes();
        witness.resolution_not_committed(1).unwrap();
        assert_eq!(scene.bytes(), closed);
        assert_eq!(witness.reading(&ledger), NOTHING);
    }

    #[test]
    fn a_ledger_that_counts_a_resolution_never_announced_unseats_the_witness() {
        let scene = Scene::new();
        let (mut ledger, witness) = scene.created();
        start(&witness, &mut ledger, "a");
        let started = body_of("store-1", 1, 0, "null");
        // The ledger counts a resolution the witness was never told of.
        // Every resolution is announced first, so this witness is older
        // than the ledger or the ledger is another's: a mismatch, which
        // carries nothing. A read that settles nothing leaves it as it is.
        ledger.record_resolution();
        assert_eq!(witness.observed_reading(&ledger), values(1, 1, 0));
        assert_eq!(scene.bytes(), sealed(&started));
        // The reading unseats the witness, durably, and keeps its counts.
        assert_eq!(witness.reading(&ledger), NOTHING);
        let closed = sealed(&unseated(&started));
        assert_eq!(scene.bytes(), closed);
        assert_eq!(
            witness.observe(&ledger),
            (NOTHING, AttentionWitnessCondition::Unseated)
        );
        // Nothing but the declared restore opens it: not a reopening, not a
        // ledger that comes level again, not a resolution's own calls.
        drop(witness);
        let witness = scene.open();
        assert_eq!(witness.reading(&ledger), NOTHING);
        witness.intend_resolution(2).unwrap();
        witness.resolutions_committed(1).unwrap();
        assert_eq!(scene.bytes(), closed);
        ledger.declare_restored();
        witness.reseat(&ledger.facts()).unwrap();
        assert_eq!(witness.reading(&ledger), values(2, 1, 1));
        assert!(ledger.carried_by(witness.reading(&ledger)));
    }

    #[test]
    fn a_resolution_passes_by_a_witness_that_durably_names_nothing() {
        // Absent.
        let scene = Scene::new();
        let witness = scene.open();
        witness.intend_resolution(1).unwrap();
        witness.resolutions_committed(1).unwrap();
        witness.resolution_not_committed(1).unwrap();
        assert!(!scene.file().exists());
        drop(witness);

        // Unseated, unreadable, of an unknown version: nothing is written
        // and nothing is refused.
        let (_ledger, witness) = scene.created();
        for written in [
            sealed(&unseated(&body_of("store-1", 0, 0, "null"))),
            b"torn".to_vec(),
            sealed(&body_of("store-1", 0, 0, "null").replacen("\"version\":1", "\"version\":2", 1)),
        ] {
            fs::write(scene.file(), &written).unwrap();
            witness.intend_resolution(1).unwrap();
            witness.resolutions_committed(1).unwrap();
            witness.resolution_not_committed(1).unwrap();
            assert_eq!(scene.bytes(), written);
        }

        // A seated witness whose announcement cannot be written refuses the
        // resolution: it is not recorded now.
        let scene = Scene::new();
        let (ledger, witness) = scene.created();
        let created = scene.bytes();
        witness.lose_next_rename();
        assert!(witness.intend_resolution(1).is_err());
        assert_eq!(scene.bytes(), created);
        assert!(ledger.carried_by(witness.reading(&ledger)));
    }

    // ---- an announcement the witness already holds ------------------------------

    #[test]
    fn resolutions_recorded_on_a_root_that_was_put_back_do_not_bring_the_counts_level() {
        let scene = Scene::new();
        let (mut ledger, witness) = scene.created();
        start(&witness, &mut ledger, "a");
        start(&witness, &mut ledger, "b");
        resolve(&witness, &mut ledger);
        // The copy is taken here; two resolutions follow it.
        let copy = ledger.clone();
        resolve(&witness, &mut ledger);
        resolve(&witness, &mut ledger);
        let counted = body_of("store-1", 2, 3, "null");
        assert_eq!(scene.bytes(), sealed(&counted));
        drop(witness);

        // The root is put back. No reading follows. Acts that continuity
        // does not gate record two resolutions again.
        let mut ledger = copy;
        let witness = scene.open();
        // The first announces a count the witness already holds: refused,
        // and the witness unseats itself.
        assert!(witness.intend_resolution(ledger.resolutions + 1).is_err());
        assert_eq!(scene.bytes(), sealed(&unseated(&counted)));
        // The store answers that one with an error; tried again it passes
        // the unseated witness by, and so does the second.
        resolve(&witness, &mut ledger);
        resolve(&witness, &mut ledger);
        // The counts are level again, on a history that was rolled back.
        assert_eq!((ledger.committed, ledger.resolutions), (2, 3));
        assert_eq!(witness.reading(&ledger), NOTHING);
        assert_eq!(
            witness.observe(&ledger),
            (NOTHING, AttentionWitnessCondition::Unseated)
        );
        assert_eq!(scene.bytes(), sealed(&unseated(&counted)));
        drop(witness);
        let witness = scene.open();
        assert_eq!(witness.reading(&ledger), NOTHING);
    }

    #[test]
    fn an_announcement_at_or_below_what_the_witness_holds_unseats_it() {
        // A resolution, at the announced count and below it.
        for announced in [3, 2, 1, 0] {
            let scene = Scene::new();
            let (mut ledger, witness) = scene.created();
            resolve(&witness, &mut ledger);
            resolve(&witness, &mut ledger);
            witness.intend_resolution(3).unwrap();
            let before = announcing(&body_of("store-1", 0, 2, "null"), 3);
            assert_eq!(scene.bytes(), sealed(&before));
            assert!(witness.intend_resolution(announced).is_err());
            assert_eq!(scene.bytes(), sealed(&unseated(&before)), "{announced}");
        }
        // The next one above it is taken.
        let scene = Scene::new();
        let (mut ledger, witness) = scene.created();
        resolve(&witness, &mut ledger);
        witness.intend_resolution(2).unwrap();
        witness.intend_resolution(3).unwrap();
        assert_eq!(
            scene.bytes(),
            sealed(&announcing(&body_of("store-1", 0, 1, "null"), 3))
        );

        // A start, at the counted starts and below them, with and without
        // an intent pending.
        for (ledger_starts_after, pending) in [(2, false), (1, false), (0, false), (2, true)] {
            let scene = Scene::new();
            let (mut ledger, witness) = scene.created();
            start(&witness, &mut ledger, "a");
            start(&witness, &mut ledger, "a");
            let mut before = body_of("store-1", 2, 0, "null");
            if pending {
                witness.intend_start(&attempt("b", 1), 3).unwrap();
                before = body_of("store-1", 2, 0, &pending_line("b", 1));
            }
            assert_eq!(scene.bytes(), sealed(&before));
            assert!(
                witness
                    .intend_start(&attempt("b", 1), ledger_starts_after)
                    .is_err()
            );
            assert_eq!(
                scene.bytes(),
                sealed(&unseated(&before)),
                "{ledger_starts_after} {pending}"
            );
        }
    }

    #[test]
    fn the_commit_of_a_resolution_that_was_never_announced_is_refused_and_unseats() {
        // Nothing announced beyond the count; and one announcement
        // outstanding, with the commit of the count after it.
        for outstanding in [false, true] {
            let scene = Scene::new();
            let (mut ledger, witness) = scene.created();
            start(&witness, &mut ledger, "a");
            start(&witness, &mut ledger, "b");
            resolve(&witness, &mut ledger);
            let mut held = body_of("store-1", 2, 1, "null");
            if outstanding {
                witness.intend_resolution(2).unwrap();
                held = announcing(&held, 2);
            }
            assert_eq!(scene.bytes(), sealed(&held));
            // A count the witness already counts changes nothing.
            witness.resolutions_committed(1).unwrap();
            assert_eq!(scene.bytes(), sealed(&held));

            // The commit of a count above what was announced: that
            // resolution was never announced. Refused, and the witness
            // unseated with its counts kept.
            let never_announced = if outstanding { 3 } else { 2 };
            let refusal = witness.resolutions_committed(never_announced).unwrap_err();
            assert!(refusal.contains("never announced"), "{refusal}");
            let closed = sealed(&unseated(&held));
            assert_eq!(scene.bytes(), closed);

            // It names nothing from then on, whether or not the ledger holds
            // the resolution, and a resolution's calls pass it by.
            assert_eq!(witness.reading(&ledger), NOTHING);
            ledger.record_resolution();
            assert_eq!(witness.reading(&ledger), NOTHING);
            witness.intend_resolution(never_announced + 1).unwrap();
            witness.resolutions_committed(never_announced + 1).unwrap();
            assert_eq!(scene.bytes(), closed);
        }
    }

    // ---- restore combinations ----------------------------------------------

    #[test]
    fn a_root_from_before_a_committed_start_unseats_the_witness() {
        let scene = Scene::new();
        let (mut ledger, witness) = scene.created();
        let before = ledger.clone();
        start(&witness, &mut ledger, "a");
        let counted = body_of("store-1", 1, 0, "null");
        assert_eq!(scene.bytes(), sealed(&counted));
        drop(witness);

        // The root is put back; the witness is kept.
        let ledger = before;
        let witness = scene.open();
        // Observing shows the stored values and unseats nothing.
        let stored = witness.observed_reading(&ledger);
        assert_eq!(stored, values(1, 1, 0));
        assert!(!ledger.carried_by(stored));
        assert_eq!(scene.bytes(), sealed(&counted));
        // The reading unseats, durably.
        assert_eq!(witness.reading(&ledger), NOTHING);
        assert_eq!(scene.bytes(), sealed(&unseated(&counted)));
        assert_eq!(
            witness.observe(&ledger),
            (NOTHING, AttentionWitnessCondition::Unseated)
        );
        // Nothing is announced, committed or counted on an unseated witness.
        assert!(witness.intend_start(&attempt("a", 1), 1).is_err());
        assert!(witness.intend_start(&attempt("a", 1), 2).is_err());
        assert!(witness.start_committed(&attempt("a", 1), 1).is_err());
        // A resolution passes an unseated witness by.
        witness.intend_resolution(1).unwrap();
        witness.resolutions_committed(1).unwrap();
        assert_eq!(scene.bytes(), sealed(&unseated(&counted)));
        // And a reading leaves it as it is, whatever the ledger has become:
        // level in starts again, and ahead in resolutions.
        let mut later = ledger;
        later.record_start("a");
        later.record_resolution();
        assert_eq!(witness.reading(&later), NOTHING);
        assert_eq!(scene.bytes(), sealed(&unseated(&counted)));
    }

    #[test]
    fn a_root_from_before_a_resolution_unseats_the_witness_for_good() {
        let scene = Scene::new();
        let (mut ledger, witness) = scene.created();
        start(&witness, &mut ledger, "a");
        let before_completion = ledger.clone();
        // The turn completes. No reading follows: the store goes quiet.
        resolve(&witness, &mut ledger);
        drop(witness);

        // The root is put back to before the completion. No start is lost:
        // identity, epoch and starts are all equal, and the record reads
        // started again.
        let mut ledger = before_completion;
        let witness = scene.open();
        let stored = witness.observed_reading(&ledger);
        assert_eq!(stored, values(1, 1, 1));
        assert!(!ledger.carried_by(stored));
        assert_eq!(witness.reading(&ledger), NOTHING);
        assert_eq!(
            scene.bytes(),
            sealed(&unseated(&body_of("store-1", 1, 1, "null")))
        );
        drop(witness);

        // An act continuity does not gate raises the ledger's count back to
        // the witness's: a completion arriving late, a reconciliation. The
        // counts are equal again, on a history that was rolled back.
        ledger.record_resolution();
        let witness = scene.open();
        witness.resolutions_committed(ledger.resolutions).unwrap();
        assert_eq!(witness.reading(&ledger), NOTHING);
        assert_eq!(witness.observed_reading(&ledger), NOTHING);
        assert!(!ledger.carried_by(witness.reading(&ledger)));
        // Only the declared restore seats it again.
        ledger.declare_restored();
        witness.reseat(&ledger.facts()).unwrap();
        assert_eq!(witness.reading(&ledger), values(2, 1, 1));
        assert!(ledger.carried_by(witness.reading(&ledger)));
    }

    #[test]
    fn a_kill_before_the_witness_counts_a_resolution_then_a_root_from_before_it_is_closed() {
        // The ledger commits a completion and the process is killed before
        // the witness counts it. Before any reading the root is put back to
        // before that completion. The witness's count and the root's are
        // equal again, and the record reads started though the turn ended.
        // The announcement is what is left of it: the ledger does not hold
        // an announced resolution.
        let scene = Scene::new();
        let (mut ledger, witness) = scene.created();
        start(&witness, &mut ledger, "a");
        let before_completion = ledger.clone();
        witness.intend_resolution(1).unwrap();
        ledger.record_resolution();
        drop(witness);

        let mut ledger = before_completion;
        let witness = scene.open();
        // Equal by the counts alone, and the read that settles nothing
        // does not name the ledger on them. Not carried:
        assert_eq!(witness.observed_reading(&ledger), OUTSTANDING);
        assert_eq!(witness.reading(&ledger), NOTHING);
        assert!(!ledger.carried_by(witness.reading(&ledger)));
        assert_eq!(
            witness.observe(&ledger),
            (NOTHING, AttentionWitnessCondition::Unseated)
        );
        // It is the file of the kill before the ledger's commit, byte for
        // byte, and ends as that does.
        assert_eq!(
            scene.bytes(),
            sealed(&unseated(&announcing(&body_of("store-1", 1, 0, "null"), 1)))
        );
        // The declared restore reopens it.
        ledger.declare_restored();
        witness.reseat(&ledger.facts()).unwrap();
        assert!(ledger.carried_by(witness.reading(&ledger)));
    }

    #[test]
    fn a_root_from_before_the_record_of_a_pending_intent_reads_as_the_kill_before_it() {
        let scene = Scene::new();
        let (mut ledger, witness) = scene.created();
        start(&witness, &mut ledger, "b");
        let before_intent = scene.bytes();
        witness
            .intend_start(&attempt("a", 1), ledger.committed + 1)
            .unwrap();
        let before_record = ledger.clone();
        ledger.record_start("a");
        // Killed between the two commits: nothing was handed over. Then the
        // root is put back to before the record.
        drop(witness);
        let ledger = before_record;

        // This is the kill before the ledger's commit, byte for byte, and
        // settles as that does: the intent is withdrawn. It is safe for the
        // one reason that nothing is handed over before the witness's
        // commit: the turn never ran.
        let witness = scene.open();
        assert_eq!(witness.reading(&ledger), values(1, 1, 0));
        assert!(ledger.carried_by(witness.reading(&ledger)));
        assert_eq!(scene.bytes(), before_intent);
    }

    #[test]
    fn a_root_from_further_back_than_a_pending_intent_leaves_it_and_unseats() {
        let scene = Scene::new();
        let (mut ledger, witness) = scene.created();
        let before_everything = ledger.clone();
        start(&witness, &mut ledger, "b");
        witness
            .intend_start(&attempt("a", 1), ledger.committed + 1)
            .unwrap();
        let announced = body_of("store-1", 1, 0, &pending_line("a", 1));
        assert_eq!(scene.bytes(), sealed(&announced));
        ledger.record_start("a");
        drop(witness);

        let ledger = before_everything;
        let witness = scene.open();
        assert_eq!(witness.reading(&ledger), NOTHING);
        // The intent is neither rolled forward nor back.
        assert_eq!(scene.bytes(), sealed(&unseated(&announced)));
    }

    #[test]
    fn a_declared_restore_does_not_match_until_the_reseat_and_a_root_from_before_it_never_does() {
        let scene = Scene::new();
        let (mut ledger, witness) = scene.created();
        start(&witness, &mut ledger, "a");
        resolve(&witness, &mut ledger);
        let before = ledger.clone();

        ledger.declare_restored();
        let reading = witness.reading(&ledger);
        assert_eq!(reading, values(1, 1, 1));
        assert!(!ledger.carried_by(reading));

        witness.reseat(&ledger.facts()).unwrap();
        assert_eq!(witness.reading(&ledger), values(2, 1, 1));
        assert!(ledger.carried_by(witness.reading(&ledger)));
        start(&witness, &mut ledger, "a");
        let reseated = scene.bytes();
        drop(witness);

        // The root from before the declaration, under the re-seated witness.
        // Its counts are lower as well; nothing is unseated across epochs.
        let witness = scene.open();
        let reading = witness.reading(&before);
        assert_eq!(reading, values(2, 2, 1));
        assert!(!before.carried_by(reading));
        assert_eq!(scene.bytes(), reseated);
    }

    #[test]
    fn nothing_is_settled_or_adopted_across_epochs() {
        let scene = Scene::new();
        let (mut ledger, witness) = scene.created();
        witness.intend_start(&attempt("a", 1), 1).unwrap();
        let announced = scene.bytes();
        // Either settlement would fit by row and count, and the ledger
        // counts more resolutions; the epoch is another.
        ledger.declare_restored();
        ledger.record_resolution();
        assert_eq!(witness.reading(&ledger), values(1, 0, 0));
        assert_eq!(scene.bytes(), announced);
        ledger.record_start("a");
        assert_eq!(witness.reading(&ledger), values(1, 0, 0));
        assert_eq!(scene.bytes(), announced);
        // The re-seat drops the intent with the rest.
        witness.reseat(&ledger.facts()).unwrap();
        assert_eq!(witness.reading(&ledger), values(2, 1, 1));
        assert_eq!(
            witness.observe(&ledger).1,
            AttentionWitnessCondition::NamesLedger { pending: None }
        );
    }

    #[test]
    fn an_outstanding_announcement_is_reported_with_the_witnesss_own_epoch() {
        let scene = Scene::new();
        let (mut ledger, witness) = scene.created();
        start(&witness, &mut ledger, "a");
        witness.intend_resolution(1).unwrap();
        let announced = scene.bytes();
        // At the ledger's epoch the read names nothing, says that an
        // announcement is outstanding, and carries the witness's epoch,
        // which is the ledger's.
        let stored = witness.observed_reading(&ledger);
        assert_eq!(stored, OUTSTANDING);
        assert_eq!(stored.epoch, ledger.epoch);

        // A declared restore that was cut before its re-seat: the ledger is
        // of the next epoch. The read reports the witness as it stands, of
        // its own epoch, and compares nothing: a reader that sets the two
        // epochs side by side does not take this for "not settled yet",
        // because no reading settles an announcement across epochs.
        ledger.declare_restored();
        let stored = witness.observed_reading(&ledger);
        assert_eq!(stored, OUTSTANDING);
        assert_ne!(stored.epoch, ledger.epoch);
        assert!(!ledger.carried_by(stored));
        assert_eq!(
            witness.observe(&ledger),
            (
                OUTSTANDING,
                AttentionWitnessCondition::AnnouncementOutstanding
            )
        );
        // The reading that settles settles nothing there and unseats
        // nothing.
        assert_eq!(witness.reading(&ledger), values(1, 1, 0));
        assert_eq!(scene.bytes(), announced);

        // Asked about another ledger the witness names nothing and sets
        // nothing.
        assert_eq!(witness.observed_reading(&Ledger::new("store-2")), NOTHING);
        // The re-seat ends the announcement with the rest.
        witness.reseat(&ledger.facts()).unwrap();
        assert_eq!(witness.observed_reading(&ledger), values(2, 1, 0));
        // And an unseated witness names nothing and sets nothing: its
        // announcement was cut, and the reading that settles closed it.
        witness.intend_resolution(1).unwrap();
        assert_eq!(
            witness.observed_reading(&ledger),
            AttentionContinuityReading {
                epoch: 2,
                ..OUTSTANDING
            }
        );
        assert_eq!(witness.reading(&ledger), NOTHING);
        assert_eq!(witness.observed_reading(&ledger), NOTHING);
    }

    #[test]
    fn a_pending_start_is_told_from_the_stored_state_and_asking_writes_nothing() {
        let scene = Scene::new();
        // No witness file: it cannot say, so it answers that a start may be
        // pending (the store asks only after it read a witness, so a file
        // that is not there went away in between). Asking makes no file.
        let witness = scene.open();
        assert!(witness.start_pending());
        assert!(!scene.file().exists());
        {
            let through_the_trait: &dyn AttentionContinuityWitness = &witness;
            assert!(through_the_trait.start_pending());
        }
        assert!(!scene.file().exists());
        drop(witness);

        let (mut ledger, witness) = scene.created();
        let asked = |witness: &FileAttentionContinuityWitness, pending: bool| {
            let before = scene.bytes();
            assert_eq!(witness.start_pending(), pending);
            assert_eq!(scene.bytes(), before, "asking wrote the file");
        };
        asked(&witness, false);

        // Announced and not settled: pending, in both cuts of a kill.
        witness.intend_start(&attempt("a", 1), 1).unwrap();
        asked(&witness, true);
        // The read that settles nothing leaves it pending: it reports the
        // stored counts, which are not the last word.
        assert_eq!(witness.observed_reading(&ledger), values(1, 0, 0));
        asked(&witness, true);
        drop(witness);
        // Killed before the ledger's commit: still pending when the process
        // starts again, until a reading rolls it back.
        let witness = scene.open();
        asked(&witness, true);
        assert_eq!(witness.reading(&ledger), values(1, 0, 0));
        asked(&witness, false);

        // Killed after the ledger's commit: pending until a reading rolls
        // it forward.
        witness.intend_start(&attempt("a", 1), 1).unwrap();
        ledger.record_start("a");
        drop(witness);
        let witness = scene.open();
        asked(&witness, true);
        assert_eq!(witness.reading(&ledger), values(1, 1, 0));
        asked(&witness, false);

        // Committed and counted, or withdrawn: nothing pending.
        start(&witness, &mut ledger, "b");
        asked(&witness, false);
        witness.intend_start(&attempt("b", 2), 3).unwrap();
        asked(&witness, true);
        witness.start_not_committed(&attempt("b", 2)).unwrap();
        asked(&witness, false);

        // A start the settling leaves and unseats over stays pending: the
        // witness says so and names nothing.
        witness.intend_start(&attempt("b", 2), 3).unwrap();
        let mut ahead = ledger.clone();
        ahead.record_start("a");
        ahead.record_start("a");
        assert_eq!(witness.reading(&ahead), NOTHING);
        asked(&witness, true);

        // A file that holds no state to recover cannot say: asked, it
        // answers that a start may be pending, and still writes nothing.
        let torn = b"not a witness".to_vec();
        fs::write(scene.file(), &torn).unwrap();
        assert!(witness.start_pending());
        assert_eq!(scene.bytes(), torn);
        // Through the trait the store calls, the same answers, and the
        // same bytes before and after.
        let through_the_trait: &dyn AttentionContinuityWitness = &witness;
        assert!(through_the_trait.start_pending());
        assert_eq!(scene.bytes(), torn);
        witness.reseat(&ledger.facts()).unwrap();
        let reseated = scene.bytes();
        assert!(!through_the_trait.start_pending());
        assert_eq!(scene.bytes(), reseated);
        // The file goes away after it was read: asked now, the witness
        // cannot say, and no file is made.
        fs::remove_file(scene.file()).unwrap();
        assert!(through_the_trait.start_pending());
        assert!(witness.start_pending());
        assert!(!scene.file().exists());
    }

    #[test]
    fn a_ledger_of_another_identity_is_not_named_and_changes_nothing() {
        let scene = Scene::new();
        let (mut ledger, witness) = scene.created();
        start(&witness, &mut ledger, "a");
        witness.intend_start(&attempt("b", 1), 2).unwrap();
        let before = scene.bytes();

        // The same epoch, and counts and rows that would settle the intent
        // or unseat the witness.
        let mut other = Ledger::new("store-2");
        assert_eq!(witness.reading(&other), NOTHING);
        other.record_start("a");
        assert_eq!(witness.reading(&other), NOTHING);
        other.record_start("b");
        assert_eq!(witness.reading(&other), NOTHING);
        assert_eq!(
            witness.observe(&other),
            (
                NOTHING,
                AttentionWitnessCondition::OtherStore {
                    witness_store_identity: "store-1".to_string(),
                }
            )
        );
        assert_eq!(scene.bytes(), before);
        // A ledger that names no store is named by no witness.
        let nameless = Ledger::new("");
        assert_eq!(witness.reading(&nameless), NOTHING);
        assert_eq!(witness.observed_reading(&nameless), NOTHING);
        assert!(witness.reseat(&nameless.facts()).is_err());
        assert!(witness.enroll(&nameless.identity).is_err());
        assert_eq!(scene.bytes(), before);
    }

    #[test]
    fn a_root_that_lost_no_start_and_no_resolution_reads_equal_whatever_else_it_lost() {
        let scene = Scene::new();
        let (mut ledger, witness) = scene.created();
        start(&witness, &mut ledger, "a");
        resolve(&witness, &mut ledger);
        // The copy is taken after the last start and resolution. What the
        // root records afterwards and loses with the rollback (a mark, a
        // claim, an item's change) is neither: the witness has no word on
        // it.
        let copy = ledger.clone();
        drop(witness);

        let witness = scene.open();
        assert_eq!(witness.reading(&copy), values(1, 1, 1));
        assert!(copy.carried_by(witness.reading(&copy)));
    }

    #[test]
    fn an_older_witness_behind_in_starts_is_unseated_and_a_root_put_back_to_it_is_not_carried() {
        let scene = Scene::new();
        let (mut ledger, witness) = scene.created();
        start(&witness, &mut ledger, "a");
        let older = scene.bytes();
        let older_body = body_of("store-1", 1, 0, "null");
        assert_eq!(older, sealed(&older_body));
        let root_then = ledger.clone();
        start(&witness, &mut ledger, "b");
        start(&witness, &mut ledger, "a");
        drop(witness);

        fs::write(scene.file(), &older).unwrap();
        let witness = scene.open();
        // The read that settles nothing reports the witness as it stands,
        // behind, and writes nothing.
        let stored = witness.observed_reading(&ledger);
        assert_eq!(stored, values(1, 1, 0));
        assert!(!ledger.carried_by(stored));
        assert_eq!(scene.bytes(), older);
        // The reading unseats it: nothing is pending, and no history of
        // this witness and this ledger has the ledger ahead in starts.
        assert_eq!(witness.reading(&ledger), NOTHING);
        let closed = sealed(&unseated(&older_body));
        assert_eq!(scene.bytes(), closed);
        assert!(
            witness
                .intend_start(&attempt("b", 2), ledger.committed + 1)
                .is_err()
        );
        // The root is then put back to the witness's own counts. Level by
        // the counts, and not carried: the witness met the newer ledger and
        // says so until the declared restore.
        assert_eq!(witness.observed_reading(&root_then), NOTHING);
        assert_eq!(witness.reading(&root_then), NOTHING);
        assert_eq!(scene.bytes(), closed);
    }

    #[test]
    fn an_older_witness_that_lost_only_its_last_commit_is_rolled_forward() {
        let scene = Scene::new();
        let (mut ledger, witness) = scene.created();
        start(&witness, &mut ledger, "b");
        witness.intend_start(&attempt("a", 1), 2).unwrap();
        let at_intent = scene.bytes();
        ledger.record_start("a");
        witness.start_committed(&attempt("a", 1), 2).unwrap();
        let at_commit = scene.bytes();
        drop(witness);

        // The same knowledge as the kill between the two commits.
        fs::write(scene.file(), &at_intent).unwrap();
        let witness = scene.open();
        assert_eq!(witness.reading(&ledger), values(1, 2, 0));
        assert_eq!(scene.bytes(), at_commit);
        drop(witness);

        // One start later it is an older witness like any other: the row of
        // the intent's binding counts another start than the intent's.
        let mut later = ledger.clone();
        later.record_start("a");
        fs::write(scene.file(), &at_intent).unwrap();
        let witness = scene.open();
        // The intent is left, and the ledger is ahead in starts with no
        // pending start that explains it: unseated, the intent kept.
        assert_eq!(witness.reading(&later), NOTHING);
        assert_eq!(
            scene.bytes(),
            sealed(&unseated(&body_of("store-1", 1, 0, &pending_line("a", 1))))
        );
    }

    #[test]
    fn one_bindings_record_does_not_stand_in_for_anothers_missing_one() {
        let scene = Scene::new();
        let (mut ledger, witness) = scene.created();
        // An intent for a that never reached the ledger and was withdrawn.
        witness.intend_start(&attempt("a", 1), 1).unwrap();
        let at_intent = scene.bytes();
        witness.start_not_committed(&attempt("a", 1)).unwrap();
        // Then a start of b.
        start(&witness, &mut ledger, "b");
        drop(witness);

        // The witness is put back to a's intent. The ledger is one start
        // ahead of it, which is what rolling forward asks of the counts, and
        // the start it holds is b's. The intent is read against the row of
        // its own binding: a's row holds no start, so nothing is rolled
        // forward. Nor back: the counts differ.
        let left_and_unseated = sealed(&unseated(&body_of("store-1", 0, 0, &pending_line("a", 1))));
        fs::write(scene.file(), &at_intent).unwrap();
        let witness = scene.open();
        // The intent is left, and the ledger stays ahead in starts: the
        // witness is unseated, with the intent it could not settle.
        assert_eq!(witness.reading(&ledger), NOTHING);
        assert_eq!(scene.bytes(), left_and_unseated);

        // The other way round: the row of the intent's binding holds its
        // start and the counts are equal (a start is missing elsewhere).
        // Neither movement fits. The counts are level and the intent is
        // left: no history has that pair, and a witness that named the
        // ledger on it would refuse every later start. Unseated.
        fs::write(scene.file(), &at_intent).unwrap();
        let mut odd = ledger.clone();
        odd.rows.insert("a".to_string(), 1);
        odd.committed = 0;
        assert_eq!(witness.reading(&odd), NOTHING);
        assert_eq!(scene.bytes(), left_and_unseated);
        // And a row beyond the intent's start is not its record: left, and
        // the ledger ahead in starts unseats.
        fs::write(scene.file(), &at_intent).unwrap();
        let mut beyond = ledger.clone();
        beyond.rows.insert("a".to_string(), 2);
        beyond.committed = 1;
        assert_eq!(witness.reading(&beyond), NOTHING);
        assert_eq!(scene.bytes(), left_and_unseated);
    }

    #[test]
    fn an_intent_whose_binding_has_no_row_is_rolled_back_when_the_counts_are_equal() {
        let scene = Scene::new();
        let (mut ledger, witness) = scene.created();
        witness.intend_start(&attempt("a", 1), 1).unwrap();
        // The root is put back to before the binding existed.
        ledger.rows.remove("a");
        assert_eq!(witness.reading(&ledger), values(1, 0, 0));
        assert_eq!(scene.bytes(), sealed(&body_of("store-1", 0, 0, "null")));
    }

    #[test]
    fn both_put_back_to_one_moment_read_equal_which_is_the_stated_limit() {
        let scene = Scene::new();
        let (mut ledger, witness) = scene.created();
        let root_copy = ledger.clone();
        let witness_copy = scene.bytes();
        start(&witness, &mut ledger, "a");
        resolve(&witness, &mut ledger);
        drop(witness);

        // Undetectable by construction: the supported restore keeps the
        // witness, and this is the reason it must.
        fs::write(scene.file(), witness_copy).unwrap();
        let witness = scene.open();
        assert!(root_copy.carried_by(witness.reading(&root_copy)));
    }

    // ---- how a witness comes to be -------------------------------------------

    #[test]
    fn a_ledger_found_without_a_witness_is_closed_whatever_its_counts() {
        let scene = Scene::new();
        // A restored early copy: the ledger exists and nothing was started.
        // The witness is missing. This is also what a first activation
        // would look like, and it is not taken for one.
        let mut ledger = Ledger::new("store-1");
        let witness = scene.open();
        assert_eq!(witness.reading(&ledger), NOTHING);
        assert_eq!(
            witness.observe(&ledger),
            (NOTHING, AttentionWitnessCondition::Absent)
        );
        // Opening, reading and observing never make a witness, and nothing
        // can be announced, committed or counted without one.
        assert!(witness.intend_start(&attempt("a", 1), 1).is_err());
        assert!(witness.start_committed(&attempt("a", 1), 1).is_err());
        assert!(witness.start_committed(&attempt("a", 1), 0).is_err());
        assert!(witness.start_not_committed(&attempt("a", 1)).is_err());
        assert!(!scene.file().exists());
        drop(witness);

        // The same with starts: a witness that was lost.
        let witness = scene.open();
        ledger.record_start("a");
        assert_eq!(witness.reading(&ledger), NOTHING);
        assert!(!scene.file().exists());
        // The operator's declared restore is the way back.
        ledger.declare_restored();
        witness.reseat(&ledger.facts()).unwrap();
        assert_eq!(witness.reading(&ledger), values(2, 1, 0));
        start(&witness, &mut ledger, "a");
    }

    #[test]
    fn a_creation_that_was_cut_is_written_over_by_the_next() {
        let scene = Scene::new();
        // The creation wrote the witness for the identity it was about to
        // commit and was killed before it committed. No ledger holds it.
        let cut = Ledger::new("store-cut");
        let witness = scene.open();
        witness.enroll(&cut.identity).unwrap();
        assert_eq!(scene.bytes(), sealed(&body_of("store-cut", 0, 0, "null")));
        drop(witness);

        // The next start finds no ledger and creates one, under a new
        // identity.
        let mut ledger = Ledger::new("store-1");
        let witness = scene.open();
        witness.enroll(&ledger.identity).unwrap();
        assert_eq!(scene.bytes(), sealed(&body_of("store-1", 0, 0, "null")));
        // The same creation twice writes the same file.
        witness.enroll(&ledger.identity).unwrap();
        assert_eq!(scene.bytes(), sealed(&body_of("store-1", 0, 0, "null")));
        start(&witness, &mut ledger, "a");
    }

    #[test]
    fn a_creation_over_the_witness_of_a_ledger_that_was_in_use_is_refused() {
        // The root is put back to before its ledger existed, and the store
        // creates a ledger again. The witness is kept, and says no.
        let again = Ledger::new("store-2");

        let scene = Scene::new();
        let (mut ledger, witness) = scene.created();
        start(&witness, &mut ledger, "a");
        let live = scene.bytes();
        assert!(witness.enroll(&again.identity).is_err());
        // Not even for the same identity.
        assert!(witness.enroll("store-1").is_err());
        assert_eq!(scene.bytes(), live);

        // A resolution and no start left to see (the counts are separate).
        let scene = Scene::new();
        let (ledger, witness) = scene.created();
        fs::write(scene.file(), sealed(&body_of("store-1", 0, 1, "null"))).unwrap();
        assert!(witness.enroll(&again.identity).is_err());
        // An announced resolution and nothing counted.
        fs::write(
            scene.file(),
            sealed(&announcing(&body_of("store-1", 0, 0, "null"), 1)),
        )
        .unwrap();
        assert!(witness.enroll(&again.identity).is_err());
        // An intent: a start was announced under it.
        witness.reseat(&ledger.facts()).unwrap();
        witness.intend_start(&attempt("a", 1), 1).unwrap();
        let announced = scene.bytes();
        assert!(witness.enroll(&again.identity).is_err());
        assert_eq!(scene.bytes(), announced);
        // A witness at zero of a later epoch (a ledger that was re-seated
        // by a declared restore), an unseated witness, a witness that cannot
        // be read, and one of an unknown version.
        for written in [
            sealed(&body_of("store-1", 0, 0, "null").replacen("\"epoch\":1", "\"epoch\":2", 1)),
            sealed(&unseated(&body_of("store-1", 0, 0, "null"))),
            b"torn".to_vec(),
            sealed(&body_of("store-1", 0, 0, "null").replacen("\"version\":1", "\"version\":2", 1)),
        ] {
            fs::write(scene.file(), &written).unwrap();
            assert!(witness.enroll(&again.identity).is_err());
            assert_eq!(scene.bytes(), written);
        }
    }

    #[test]
    fn a_creation_is_refused_for_an_identity_that_names_no_store() {
        let scene = Scene::new();
        let witness = scene.open();
        assert!(witness.enroll("").is_err());
        assert!(!scene.file().exists());
    }

    // ---- a filesystem that loses the rename ------------------------------------

    #[test]
    fn a_rename_the_filesystem_lost_is_refused_at_the_read_back() {
        let scene = Scene::new();
        let (mut ledger, witness) = scene.created();
        let created = scene.bytes();

        // The intent's rename is lost: the step is refused, so the start is
        // not recorded, and the witness is the older one.
        witness.lose_next_rename();
        assert!(witness.intend_start(&attempt("a", 1), 1).is_err());
        assert_eq!(scene.bytes(), created);
        assert!(ledger.carried_by(witness.reading(&ledger)));

        // The commit's rename is lost: the step is refused, so nothing is
        // handed over, and the older witness still holds the intent.
        witness.intend_start(&attempt("b", 1), 1).unwrap();
        let announced = scene.bytes();
        ledger.record_start("b");
        witness.lose_next_rename();
        assert!(witness.start_committed(&attempt("b", 1), 1).is_err());
        assert_eq!(scene.bytes(), announced);

        // A reading that cannot write what it settled names nothing.
        witness.lose_next_rename();
        assert_eq!(witness.reading(&ledger), NOTHING);
        assert_eq!(scene.bytes(), announced);
        // The next one settles.
        assert_eq!(witness.reading(&ledger), values(1, 1, 0));

        // A resolution's announcement whose rename is lost says so: the
        // resolution is not recorded.
        witness.lose_next_rename();
        assert!(witness.intend_resolution(1).is_err());
        assert!(ledger.carried_by(witness.reading(&ledger)));
        // Its count whose rename is lost says so, and the next reading
        // counts it from the ledger.
        witness.intend_resolution(1).unwrap();
        ledger.record_resolution();
        witness.lose_next_rename();
        assert!(witness.resolutions_committed(1).is_err());
        assert_eq!(witness.observed_reading(&ledger), OUTSTANDING);
        assert_eq!(witness.reading(&ledger), values(1, 1, 1));
        // Its withdrawal whose rename is lost says so.
        witness.intend_resolution(2).unwrap();
        witness.lose_next_rename();
        assert!(witness.resolution_not_committed(2).is_err());
        witness.resolution_not_committed(2).unwrap();

        // A withdrawal, a re-seat and a creation whose rename is lost say so.
        witness.intend_start(&attempt("a", 1), 2).unwrap();
        witness.lose_next_rename();
        assert!(witness.start_not_committed(&attempt("a", 1)).is_err());
        witness.lose_next_rename();
        assert!(witness.reseat(&ledger.facts()).is_err());
        let scene = Scene::new();
        let witness = scene.open();
        witness.lose_next_rename();
        assert!(witness.enroll("store-1").is_err());
        assert!(!scene.file().exists());
    }

    // ---- the file is read strictly -----------------------------------------

    #[test]
    fn a_torn_or_damaged_witness_names_nothing_at_every_byte() {
        let scene = Scene::new();
        let (mut ledger, witness) = scene.created();
        start(&witness, &mut ledger, "a");
        resolve(&witness, &mut ledger);
        witness.intend_start(&attempt("b", 1), 2).unwrap();
        ledger.record_start("b");
        let whole = scene.bytes();

        let assert_unreadable = |bytes: &[u8], what: &str| {
            fs::write(scene.file(), bytes).unwrap();
            let (reading, condition) = witness.observe(&ledger);
            assert_eq!(reading, NOTHING, "{what}");
            assert!(
                matches!(condition, AttentionWitnessCondition::Unreadable { .. }),
                "{what}: {condition:?}"
            );
            assert_eq!(witness.reading(&ledger), NOTHING, "{what}");
            assert!(witness.intend_start(&attempt("a", 2), 3).is_err(), "{what}");
            assert!(
                witness.start_committed(&attempt("b", 1), 2).is_err(),
                "{what}"
            );
            assert!(
                witness.start_not_committed(&attempt("b", 1)).is_err(),
                "{what}"
            );
            // Nothing wrote over it.
            assert_eq!(scene.bytes(), bytes, "{what}");
        };
        // Truncated at every length, the empty file included.
        for length in 0..whole.len() {
            assert_unreadable(&whole[..length], &format!("truncated to {length}"));
        }
        // One bit flipped at every position.
        for position in 0..whole.len() {
            let mut damaged = whole.clone();
            damaged[position] ^= 0x01;
            assert_unreadable(&damaged, &format!("bit flipped at {position}"));
        }
        // Extended.
        let mut extended = whole.clone();
        extended.push(b'\n');
        assert_unreadable(&extended, "one more line end");
        let mut doubled = whole.clone();
        doubled.extend_from_slice(&whole);
        assert_unreadable(&doubled, "the file twice");

        // The whole file is the witness again, and its intent settles.
        fs::write(scene.file(), &whole).unwrap();
        assert_eq!(witness.reading(&ledger), values(1, 2, 1));
    }

    #[test]
    fn the_declared_restore_writes_over_a_file_that_holds_no_state() {
        let scene = Scene::new();
        let (ledger, witness) = scene.created();
        let seated = sealed(&body_of("store-1", 0, 0, "null"));
        assert_eq!(scene.bytes(), seated);
        let unknown_version =
            sealed(&body_of("store-1", 0, 0, "null").replacen("\"version\":1", "\"version\":2", 1));
        for no_state in [b"torn".to_vec(), Vec::new(), unknown_version] {
            fs::write(scene.file(), &no_state).unwrap();
            assert_eq!(witness.reading(&ledger), NOTHING);
            // Nothing but the declared restore writes over it.
            assert!(witness.enroll("store-1").is_err());
            assert!(witness.intend_start(&attempt("a", 1), 1).is_err());
            witness.intend_resolution(1).unwrap();
            assert_eq!(scene.bytes(), no_state);
            // The declared restore does, whatever the file held.
            witness.reseat(&ledger.facts()).unwrap();
            assert_eq!(scene.bytes(), seated);
            assert_eq!(witness.reading(&ledger), values(1, 0, 0));
        }
    }

    #[test]
    fn a_witness_larger_than_any_witness_is_not_read() {
        let scene = Scene::new();
        let (ledger, witness) = scene.created();
        let mut huge = scene.bytes();
        huge.resize(1024 * 1024 + 1, b' ');
        fs::write(scene.file(), &huge).unwrap();
        assert_eq!(
            witness.observe(&ledger),
            (
                NOTHING,
                AttentionWitnessCondition::Unreadable {
                    detail: "the witness is larger than any witness".to_string()
                }
            )
        );
        assert_eq!(witness.reading(&ledger), NOTHING);
        assert_eq!(scene.bytes().len(), huge.len());
    }

    #[test]
    fn a_file_of_another_format_says_so() {
        let scene = Scene::new();
        let (ledger, witness) = scene.created();
        let other = sealed(&body_of("store-1", 0, 0, "null").replacen(
            "meerkat-workgraph-attention-continuity-witness",
            "meerkat-workgraph-another-witness",
            1,
        ));
        fs::write(scene.file(), &other).unwrap();
        assert_eq!(
            witness.observe(&ledger),
            (
                NOTHING,
                AttentionWitnessCondition::Unreadable {
                    detail: "the body is of another format".to_string()
                }
            )
        );
        assert_eq!(scene.bytes(), other);
    }

    #[test]
    fn a_witness_that_cannot_be_reached_names_nothing_and_refuses_every_call() {
        let scene = Scene::new();
        let (mut ledger, witness) = scene.created();
        start(&witness, &mut ledger, "a");
        // The witness's directory is gone and a file stands in its place:
        // the witness can be neither read nor said to be absent.
        remove_files(&scene.witness_directory);
        fs::remove_dir(&scene.witness_directory).unwrap();
        fs::write(&scene.witness_directory, b"not a directory").unwrap();

        assert!(matches!(
            witness.observe(&ledger),
            (NOTHING, AttentionWitnessCondition::Unavailable { .. })
        ));
        assert_eq!(witness.reading(&ledger), NOTHING);
        // It may name the ledger, so nothing passes it by: a start's calls
        // and a resolution's calls are refused, and so are the two seats.
        assert!(witness.intend_start(&attempt("b", 1), 2).is_err());
        assert!(witness.start_committed(&attempt("b", 1), 2).is_err());
        assert!(witness.start_not_committed(&attempt("b", 1)).is_err());
        assert!(witness.intend_resolution(1).is_err());
        assert!(witness.resolutions_committed(1).is_err());
        assert!(witness.resolution_not_committed(1).is_err());
        assert!(witness.enroll("store-1").is_err());
        assert!(witness.reseat(&ledger.facts()).is_err());
    }

    #[test]
    fn a_body_with_the_right_digest_is_still_read_strictly() {
        let scene = Scene::new();
        let (ledger, witness) = scene.created();
        let good = body_of("store-1", 0, 0, "null");
        assert_eq!(scene.bytes(), sealed(&good));

        let cases: Vec<(&str, String)> = vec![
            ("not canonical: a space", good.replacen(':', ": ", 1)),
            (
                "another format's name",
                good.replacen(
                    "meerkat-workgraph-attention-continuity-witness",
                    "meerkat-workgraph-another-witness",
                    1,
                ),
            ),
            (
                "an unknown member",
                good.replacen("\"epoch\"", "\"extra\":1,\"epoch\"", 1),
            ),
            (
                "a member twice",
                good.replacen("\"epoch\":1", "\"epoch\":1,\"epoch\":1", 1),
            ),
            ("the epoch missing", good.replacen("\"epoch\":1,", "", 1)),
            (
                "the resolutions missing",
                good.replacen("\"resolutions\":0,", "", 1),
            ),
            (
                "the announced resolutions missing",
                good.replacen("\"resolutions_intended\":0,", "", 1),
            ),
            (
                "fewer resolutions announced than counted",
                announcing(&body_of("store-1", 0, 2, "null"), 1),
            ),
            (
                "the phase missing",
                good.replacen("\"lifecycle_phase\":\"seated\",", "", 1),
            ),
            (
                "a phase that is none",
                good.replacen("\"lifecycle_phase\":\"seated\"", "\"lifecycle_phase\":\"gone\"", 1),
            ),
            (
                "the phase of a witness that was never written",
                "{\"format\":\"meerkat-workgraph-attention-continuity-witness\",\"version\":1,\"state\":{\"lifecycle_phase\":\"absent\",\"store_identity\":null,\"epoch\":0,\"starts\":0,\"resolutions\":0,\"resolutions_intended\":0,\"pending_start\":null,\"pending_start_count\":0}}"
                    .to_string(),
            ),
            (
                "a written witness that names no ledger",
                good.replacen("\"store_identity\":\"store-1\"", "\"store_identity\":null", 1),
            ),
            (
                "the pending start missing",
                good.replacen(",\"pending_start\":null", "", 1),
            ),
            (
                "a count of a pending start with no pending start",
                good.replacen("\"pending_start_count\":0", "\"pending_start_count\":1", 1),
            ),
            (
                "the state missing",
                "{\"format\":\"meerkat-workgraph-attention-continuity-witness\",\"version\":1}"
                    .to_string(),
            ),
            (
                "a member beside the state",
                good.replacen(",\"state\":", ",\"extra\":1,\"state\":", 1),
            ),
            (
                "another format",
                good.replacen("continuity-witness", "continuity-witnesz", 1),
            ),
            ("no store identity", body_of("", 0, 0, "null")),
            (
                "a pending intent that names no start",
                body_of("store-1", 0, 0, &pending_line("a", 0)),
            ),
            (
                "a count that is not a count",
                good.replacen("\"starts\":0", "\"starts\":-1", 1),
            ),
            ("not an object", "[]".to_string()),
            (
                "the members as a sequence",
                "[\"meerkat-workgraph-attention-continuity-witness\",1,[\"seated\",\"store-1\",1,0,0,0,null,0]]"
                    .to_string(),
            ),
        ];
        for (what, body) in cases {
            let written = sealed(&body);
            fs::write(scene.file(), &written).unwrap();
            let (reading, condition) = witness.observe(&ledger);
            assert_eq!(reading, NOTHING, "{what}");
            assert!(
                matches!(condition, AttentionWitnessCondition::Unreadable { .. }),
                "{what}: {condition:?}"
            );
            assert_eq!(witness.reading(&ledger), NOTHING, "{what}");
        }
        // A directory under the witness's name is not a witness.
        fs::remove_file(scene.file()).unwrap();
        fs::create_dir(scene.file()).unwrap();
        assert!(matches!(
            witness.observe(&ledger).1,
            AttentionWitnessCondition::Unreadable { .. }
        ));
        assert!(witness.enroll(&ledger.identity).is_err());
    }

    #[test]
    fn a_witness_of_an_unknown_version_names_nothing_and_is_not_written_over() {
        let scene = Scene::new();
        let (ledger, witness) = scene.created();
        for version in [0, 2, 77] {
            // The same members as this version: only the number differs.
            let written = sealed(&body_of("store-1", 0, 0, "null").replacen(
                "\"version\":1",
                &format!("\"version\":{version}"),
                1,
            ));
            fs::write(scene.file(), &written).unwrap();
            assert_eq!(
                witness.observe(&ledger),
                (
                    NOTHING,
                    AttentionWitnessCondition::UnknownVersion { version }
                )
            );
            assert_eq!(witness.reading(&ledger), NOTHING);
            assert!(witness.intend_start(&attempt("a", 1), 1).is_err());
            assert!(witness.enroll(&ledger.identity).is_err());
            assert_eq!(scene.bytes(), written);
        }
    }

    #[test]
    fn a_pending_intent_whose_names_the_ledger_cannot_hold_has_no_row() {
        let scene = Scene::new();
        let (ledger, witness) = scene.created();
        // A canonical file whose intent names a binding id no ledger row can
        // carry. It has no row: with equal counts it is rolled back.
        let written = sealed(&body_of("store-1", 0, 0, &pending_line("", 1)));
        fs::write(scene.file(), &written).unwrap();
        assert_eq!(
            witness.observe(&ledger).1,
            AttentionWitnessCondition::NamesLedger { pending: None }
        );
        assert_eq!(witness.reading(&ledger), values(1, 0, 0));
        assert_eq!(scene.bytes(), sealed(&body_of("store-1", 0, 0, "null")));
        // With the ledger one ahead it is left: nothing is rolled forward
        // for a row that is not there. The ledger then counts a start the
        // witness never counted, and the witness is unseated with the
        // intent it could not settle.
        fs::write(scene.file(), &written).unwrap();
        let mut ahead = ledger;
        ahead.record_start("a");
        assert_eq!(witness.reading(&ahead), NOTHING);
        assert_eq!(
            scene.bytes(),
            sealed(&unseated(&body_of("store-1", 0, 0, &pending_line("", 1))))
        );
    }

    // ---- several starts at once ------------------------------------------------

    #[test]
    fn starts_and_resolutions_from_many_threads_end_equal_and_every_call_goes_through() {
        const THREADS: usize = 8;
        const ROUNDS: u64 = 6;
        let scene = Scene::new();
        let mut ledger = Ledger::new("store-1");
        let bindings: Vec<String> = (0..THREADS)
            .map(|index| format!("binding-{index}"))
            .collect();
        ledger.rows = bindings
            .iter()
            .map(|binding| (binding.clone(), 0))
            .collect();
        let witness = Arc::new(scene.open());
        witness.enroll(&ledger.identity).unwrap();
        // The lock is the store's write serialization: the reading, the
        // intent and the ledger's commits happen under it; the witness's
        // commit of a start and its count of a resolution happen after it is
        // released, while the next thread's reading runs.
        let ledger = Arc::new(Mutex::new(ledger));

        let threads: Vec<_> = bindings
            .into_iter()
            .map(|binding| {
                let witness = Arc::clone(&witness);
                let ledger = Arc::clone(&ledger);
                std::thread::spawn(move || {
                    for round in 1..=ROUNDS {
                        let attempt = attempt(&binding, round);
                        let ledger_starts_after = {
                            let mut ledger = ledger.lock().unwrap();
                            let reading = witness.reading(&*ledger);
                            assert!(ledger.carried_by(reading), "{reading:?} {ledger:?}");
                            let ledger_starts_after = ledger.committed + 1;
                            witness.intend_start(&attempt, ledger_starts_after).unwrap();
                            ledger.record_start(&binding);
                            ledger_starts_after
                        };
                        witness
                            .start_committed(&attempt, ledger_starts_after)
                            .unwrap();
                        let ledger_resolutions_after = {
                            let mut ledger = ledger.lock().unwrap();
                            let ledger_resolutions_after = ledger.resolutions + 1;
                            witness.intend_resolution(ledger_resolutions_after).unwrap();
                            ledger.record_resolution();
                            ledger_resolutions_after
                        };
                        witness
                            .resolutions_committed(ledger_resolutions_after)
                            .unwrap();
                    }
                })
            })
            .collect();
        for thread in threads {
            thread.join().unwrap();
        }

        let ledger = ledger.lock().unwrap();
        let total = THREADS as u64 * ROUNDS;
        assert_eq!(ledger.committed, total);
        assert_eq!(ledger.resolutions, total);
        assert_eq!(witness.reading(&*ledger), values(1, total, total));
        assert_eq!(
            scene.bytes(),
            sealed(&body_of("store-1", total, total, "null"))
        );
    }

    // ---- under the real store ---------------------------------------------------

    /// A stored head as a view with no rows: what `observe` needs.
    struct HeadOnly(AttentionLedgerHeadFacts);

    impl AttentionLedgerView for HeadOnly {
        fn head(&self) -> AttentionLedgerHeadFacts {
            self.0.clone()
        }

        fn binding_starts(
            &self,
            _realm_id: &str,
            _namespace: &WorkNamespace,
            _binding_id: &WorkAttentionBindingId,
        ) -> Option<u64> {
            None
        }
    }

    /// One process over the store's file and the witness's file.
    struct Process {
        store: Arc<SqliteWorkGraphStore>,
        service: WorkGraphService,
        witness: Arc<FileAttentionContinuityWitness>,
    }

    impl Process {
        /// A process starting: it takes hold of the witness in the host's
        /// directory and hands it to the store over the file in the root.
        fn start(scene: &Scene) -> Self {
            let witness = Arc::new(scene.open());
            let store =
                Arc::new(SqliteWorkGraphStore::open(scene.root.join("workgraph.sqlite")).unwrap());
            store
                .hold_attention_continuity_witness(witness.clone())
                .unwrap();
            let service =
                WorkGraphService::with_scope(store.clone(), "realm", WorkNamespace::default());
            Self {
                store,
                service,
                witness,
            }
        }

        fn head(&self) -> AttentionLedgerHeadFacts {
            self.store.attention_ledger_head().unwrap()
        }

        /// The witness's file as it stands against the ledger's head.
        fn stored(&self) -> (AttentionContinuityReading, AttentionWitnessCondition) {
            self.witness.observe(&HeadOnly(self.head()))
        }

        async fn goal(&self, title: &str) -> (WorkItem, WorkAttentionBinding) {
            let goal = self
                .service
                .create_goal(GoalCreateRequest {
                    failed_child_join_policy: Default::default(),
                    cancelled_child_join_policy: Default::default(),
                    priority: Default::default(),
                    labels: Default::default(),
                    due_at: None,
                    not_before: None,
                    snoozed_until: None,
                    external_refs: Vec::new(),
                    evidence_refs: Vec::new(),
                    status: None,
                    realm_id: None,
                    namespace: None,
                    title: title.to_string(),
                    description: None,
                    target: GoalAttentionTarget::Session {
                        session_id: meerkat_core::SessionId::new(),
                    },
                    mode: WorkAttentionMode::Pursue,
                    completion_policy: WorkCompletionPolicy::SelfAttest,
                    delegated_authority: AttentionDelegatedAuthority::CloseIfPolicyAllows,
                    projection_policy: AttentionProjectionPolicy::default(),
                })
                .await
                .unwrap();
            (goal.item, goal.attention)
        }

        /// A write that raises the item's revision, so that a turn is owed.
        async fn move_item(&self, item: &WorkItem) -> WorkItem {
            let current = self.service.get(None, None, item.id.clone()).await.unwrap();
            self.service
                .update(UpdateWorkItemRequest {
                    id: current.id.clone(),
                    realm_id: None,
                    namespace: None,
                    expected_revision: current.revision,
                    title: Some(format!("{} (moved)", current.title)),
                    description: None,
                    priority: None,
                    completion_policy: None,
                    labels: None,
                    due_at: None,
                    not_before: None,
                    snoozed_until: None,
                    external_refs: Vec::new(),
                })
                .await
                .unwrap()
        }

        fn decide(
            &self,
            binding: &WorkAttentionBinding,
            item: &WorkItem,
            offered_starts: u64,
        ) -> AttentionTurnStartDecision {
            self.store
                .decide_attention_turn_start_at(
                    &binding.work_ref.realm_id,
                    &binding.work_ref.namespace,
                    &binding.binding_id,
                    AttentionTurnStartOffer {
                        expected_binding_revision: binding.machine_state.revision,
                        projected_item_revision: item.revision,
                        offered_starts,
                        turn_starts_enabled: true,
                        handover_target: "the member's session".to_string(),
                    },
                    Utc::now(),
                )
                .unwrap()
        }

        /// The item moves, the binding is marked and its turn is started.
        async fn start_a_turn(
            &self,
            binding: &WorkAttentionBinding,
            item: &WorkItem,
            offered_starts: u64,
        ) -> WorkItem {
            let item = self.move_item(item).await;
            self.store
                .mark_attention_unweighed_at(
                    &binding.work_ref.realm_id,
                    &binding.work_ref.namespace,
                    &binding.binding_id,
                    binding.machine_state.revision,
                    // A plain mark: the rows say nothing of who wrote.
                    super::super::AttentionWriteAttribution::NotStated,
                    Utc::now(),
                )
                .unwrap();
            assert_eq!(
                self.decide(binding, &item, offered_starts),
                AttentionTurnStartDecision::Started {
                    starts: offered_starts + 1
                }
            );
            item
        }

        fn complete(&self, binding: &WorkAttentionBinding, item: &WorkItem, offered_starts: u64) {
            self.store
                .complete_attention_turn(
                    &binding.work_ref.realm_id,
                    &binding.work_ref.namespace,
                    &binding.binding_id,
                    item.revision,
                    offered_starts,
                    // The turn wrote nothing: it weighed through the
                    // revision it was started for.
                    item.revision,
                )
                .unwrap();
        }
    }

    fn copy_files(from: &std::path::Path, to: &std::path::Path) {
        for entry in fs::read_dir(from).unwrap() {
            let entry = entry.unwrap();
            if entry.file_type().unwrap().is_file() {
                fs::copy(entry.path(), to.join(entry.file_name())).unwrap();
            }
        }
    }

    fn remove_files(directory: &std::path::Path) {
        for entry in fs::read_dir(directory).unwrap() {
            let entry = entry.unwrap();
            if entry.file_type().unwrap().is_file() {
                fs::remove_file(entry.path()).unwrap();
            }
        }
    }

    /// THE FILE WITNESS UNDER THE REAL STORE. The ledger's creation enrolls
    /// it; a start and its completion reach it through the store's own
    /// calls; a process that is stopped and started again over the same two
    /// directories starts the next turn with no operator; and the root put
    /// back from a copy, with the witness's directory left alone, starts
    /// nothing until the declared restore.
    #[tokio::test]
    async fn the_file_witness_under_the_real_store_carries_a_restart_and_closes_on_a_root_put_back()
    {
        let scene = Scene::new();
        let process = Process::start(&scene);
        assert_eq!(
            process.witness.observed_reading(&Ledger::new("any")),
            NOTHING
        );
        assert!(!scene.file().exists());

        // The creation enrolls the witness for the identity it commits.
        assert_eq!(
            process.store.ensure_attention_weighing_ledger().unwrap(),
            AttentionLedgerCreation::CreatedEnrolled
        );
        let head = process.head();
        assert_eq!(
            scene.bytes(),
            sealed(&body_of(&head.store_identity, 0, 0, "null"))
        );
        assert_eq!(
            process.stored(),
            (
                values(1, 0, 0),
                AttentionWitnessCondition::NamesLedger { pending: None }
            )
        );

        // A turn starts and ends: both reach the file through the store.
        let (item, binding) = process.goal("carried by the file witness").await;
        let item = process.start_a_turn(&binding, &item, 0).await;
        assert_eq!(
            scene.bytes(),
            sealed(&body_of(&head.store_identity, 1, 0, "null"))
        );
        process.complete(&binding, &item, 0);
        assert_eq!(
            scene.bytes(),
            sealed(&body_of(&head.store_identity, 1, 1, "null"))
        );
        let head = process.head();
        assert_eq!((head.committed_starts, head.committed_resolutions), (1, 1));

        // The root is copied here, between two turns.
        let aside = tempfile::tempdir().unwrap();
        copy_files(&scene.root, aside.path());
        drop(process);

        // The process starts again over the same root and the same witness
        // directory. The next turn starts with no operator, and ends.
        let process = Process::start(&scene);
        let item = process.start_a_turn(&binding, &item, 1).await;
        process.complete(&binding, &item, 1);
        assert_eq!(
            scene.bytes(),
            sealed(&body_of(&head.store_identity, 2, 2, "null"))
        );
        drop(process);

        // The root is put back from the copy. The witness's directory is not
        // part of it. Nothing is declared.
        remove_files(&scene.root);
        copy_files(aside.path(), &scene.root);
        let process = Process::start(&scene);
        let head = process.head();
        assert_eq!((head.committed_starts, head.committed_resolutions), (1, 1));
        // From inside, the root reads as it did after the first turn, and
        // its item moves: the second turn would start a second time.
        let item = process.move_item(&item).await;
        assert_eq!(
            process.decide(&binding, &item, 1),
            AttentionTurnStartDecision::ContinuityNotCarried
        );
        // The witness unseated itself in its file.
        assert_eq!(
            process.stored(),
            (NOTHING, AttentionWitnessCondition::Unseated)
        );
        assert_eq!(
            scene.bytes(),
            sealed(&unseated(&body_of(&head.store_identity, 2, 2, "null")))
        );
        drop(process);

        // It stays closed over a restart, for every binding of the store.
        let process = Process::start(&scene);
        assert_eq!(
            process.decide(&binding, &item, 1),
            AttentionTurnStartDecision::ContinuityNotCarried
        );
        let (other_item, other) = process.goal("another binding of the same store").await;
        let other_item = process.move_item(&other_item).await;
        assert_eq!(
            process.decide(&other, &other_item, 0),
            AttentionTurnStartDecision::ContinuityNotCarried
        );

        // The operator's declared restore seats the witness on the ledger
        // as it is: its new epoch, its counts.
        assert_eq!(
            process.store.declare_attention_ledger_restored().unwrap(),
            Some(2)
        );
        assert_eq!(
            process.stored(),
            (
                values(2, 1, 1),
                AttentionWitnessCondition::NamesLedger { pending: None }
            )
        );
        // Continuity is carried again; the record is of the older epoch and
        // is the reconciliation's.
        assert_eq!(
            process.decide(&binding, &item, 1),
            AttentionTurnStartDecision::Untrusted
        );
    }

    // ---- a turn that ended incomplete, under the real store -------------------

    /// A started turn whose run ended without completing, with a request
    /// staged: what its caller reads from the runtime's receipt.
    fn ended_incomplete(item: &WorkItem) -> AttentionTurnEnd {
        AttentionTurnEnd {
            item_revision: item.revision,
            offered_starts: 0,
            terminal: AttentionRunTerminal::EndedWithoutCompleting,
            stage_attempts: 1,
            receipt_names_the_start: true,
        }
    }

    /// One process over a new store and witness, with one turn started and
    /// not ended, and a copy of the root as it then stands.
    struct StartedTurn {
        scene: Scene,
        process: Process,
        root_before_the_end: tempfile::TempDir,
        identity: String,
        item: WorkItem,
        binding: WorkAttentionBinding,
        /// The witness's body with the start counted and nothing else.
        started: String,
    }

    impl StartedTurn {
        async fn new() -> Self {
            let scene = Scene::new();
            let process = Process::start(&scene);
            assert_eq!(
                process.store.ensure_attention_weighing_ledger().unwrap(),
                AttentionLedgerCreation::CreatedEnrolled
            );
            let identity = process.head().store_identity;
            let (item, binding) = process.goal("a turn that ends incomplete").await;
            let item = process.start_a_turn(&binding, &item, 0).await;
            let started = body_of(&identity, 1, 0, "null");
            assert_eq!(scene.bytes(), sealed(&started));
            let root_before_the_end = tempfile::tempdir().unwrap();
            copy_files(&scene.root, root_before_the_end.path());
            Self {
                scene,
                process,
                root_before_the_end,
                identity,
                item,
                binding,
                started,
            }
        }

        fn record_the_end(
            &self,
        ) -> Result<super::super::AttentionWeighing, super::super::AttentionLedgerError> {
            self.process.store.record_attention_turn_ended(
                &self.binding.work_ref.realm_id,
                &self.binding.work_ref.namespace,
                &self.binding.binding_id,
                &ended_incomplete(&self.item),
            )
        }

        fn counts(&self) -> (u64, u64) {
            let head = self.process.head();
            (head.committed_starts, head.committed_resolutions)
        }

        /// The process ends, the root is put back to the copy made before
        /// the end was recorded, and a process starts over it and the
        /// witness's directory as it is.
        fn restart_over_the_root_before_the_end(self) -> Self {
            let Self {
                scene,
                process,
                root_before_the_end,
                identity,
                item,
                binding,
                started,
            } = self;
            drop(process);
            remove_files(&scene.root);
            copy_files(root_before_the_end.path(), &scene.root);
            let process = Process::start(&scene);
            Self {
                scene,
                process,
                root_before_the_end,
                identity,
                item,
                binding,
                started,
            }
        }
    }

    /// THE INCOMPLETE END IS A RESOLUTION. The store announces it to the
    /// file witness before the ledger writes it and tells it the count
    /// after; the count of starts does not move; an announcement that
    /// cannot be kept records nothing; and the record that is left starts
    /// nothing while the witness carries the ledger.
    #[tokio::test]
    async fn an_incomplete_end_under_the_real_store_is_announced_and_counted_and_moves_no_start() {
        let turn = StartedTurn::new().await;
        assert_eq!(turn.counts(), (1, 0));

        // The announcement cannot be written: the end is not recorded, and
        // neither the ledger nor the witness moved.
        turn.process.witness.lose_next_rename();
        assert!(turn.record_the_end().is_err());
        assert_eq!(turn.counts(), (1, 0));
        assert_eq!(turn.scene.bytes(), sealed(&turn.started));
        assert_eq!(
            turn.process.decide(&turn.binding, &turn.item, 0),
            AttentionTurnStartDecision::AlreadyStarted
        );

        // Recorded: one resolution more in the ledger and in the witness,
        // no start more in either, and nothing left announced.
        let ended = turn.record_the_end().unwrap();
        assert_eq!(ended.record, AttentionWeighingRecord::EndedIncomplete);
        assert_eq!((ended.starts, ended.incomplete_end_starts), (1, 1));
        assert_eq!(turn.counts(), (1, 1));
        assert_eq!(
            turn.scene.bytes(),
            sealed(&body_of(&turn.identity, 1, 1, "null"))
        );
        assert_eq!(
            turn.process.stored(),
            (
                values(1, 1, 1),
                AttentionWitnessCondition::NamesLedger { pending: None }
            )
        );
        // The witness carries the ledger and the record says why nothing
        // starts: the end, not the continuity.
        assert_eq!(
            turn.process.decide(&turn.binding, &turn.item, 1),
            AttentionTurnStartDecision::EndedIncomplete
        );
        // The same end offered again is refused and announces nothing.
        assert!(turn.record_the_end().is_err());
        assert_eq!(turn.counts(), (1, 1));
        assert_eq!(
            turn.scene.bytes(),
            sealed(&body_of(&turn.identity, 1, 1, "null"))
        );

        // A process that is stopped and started again reads the same.
        let StartedTurn {
            scene,
            process,
            item,
            binding,
            identity,
            ..
        } = turn;
        drop(process);
        let process = Process::start(&scene);
        assert_eq!(
            process.decide(&binding, &item, 1),
            AttentionTurnStartDecision::EndedIncomplete
        );
        assert_eq!(scene.bytes(), sealed(&body_of(&identity, 1, 1, "null")));
    }

    /// A KILL BETWEEN THE LEDGER'S COMMIT OF THE END AND THE WITNESS'S COUNT
    /// OF IT. The witness holds the announcement and the ledger holds the
    /// end: the next act's reading counts it, and the store is not closed.
    #[tokio::test]
    async fn a_kill_after_the_ledgers_commit_of_an_incomplete_end_is_counted_by_the_next_act() {
        let turn = StartedTurn::new().await;
        turn.record_the_end().unwrap();
        let StartedTurn {
            scene,
            process,
            item,
            binding,
            identity,
            started,
            ..
        } = turn;
        drop(process);
        // The witness as the kill left it: the end announced, not counted.
        fs::write(scene.file(), sealed(&announcing(&started, 1))).unwrap();

        let process = Process::start(&scene);
        // Until an act settles it, the read that settles nothing says that
        // an announcement is outstanding, and writes nothing.
        assert_eq!(
            process.stored(),
            (
                OUTSTANDING,
                AttentionWitnessCondition::AnnouncementOutstanding
            )
        );
        assert_eq!(scene.bytes(), sealed(&announcing(&started, 1)));
        // The next decision settles it: the ledger holds what was
        // announced. The record says ended incomplete; continuity is
        // carried.
        assert_eq!(
            process.decide(&binding, &item, 1),
            AttentionTurnStartDecision::EndedIncomplete
        );
        assert_eq!(scene.bytes(), sealed(&body_of(&identity, 1, 1, "null")));
    }

    /// THE ROOT PUT BACK TO BEFORE THE INCOMPLETE END. From inside, the
    /// root reads as it did while the turn was outstanding: the record
    /// says started, and the end that was recorded is gone. The witness
    /// counted that end: it does not carry this ledger, for any binding,
    /// until the declared restore; and after it the record is of an older
    /// epoch, takes no end and no start, and is the reconciliation's.
    #[tokio::test]
    async fn a_root_from_before_an_incomplete_end_is_not_carried_and_a_restore_leaves_it_closed() {
        let turn = StartedTurn::new().await;
        turn.record_the_end().unwrap();
        let counted = body_of(&turn.identity, 1, 1, "null");
        assert_eq!(turn.scene.bytes(), sealed(&counted));

        let turn = turn.restart_over_the_root_before_the_end();
        assert_eq!(turn.counts(), (1, 0));
        // Nothing is decided on it, and the end cannot be recorded a second
        // time over the lost one: the store refuses before it announces.
        assert_eq!(
            turn.process.decide(&turn.binding, &turn.item, 0),
            AttentionTurnStartDecision::ContinuityNotCarried
        );
        assert!(turn.record_the_end().is_err());
        assert_eq!(turn.counts(), (1, 0));
        let closed = sealed(&unseated(&counted));
        assert_eq!(turn.scene.bytes(), closed);
        assert_eq!(
            turn.process.stored(),
            (NOTHING, AttentionWitnessCondition::Unseated)
        );
        // Every binding of the store is closed with it.
        let (other_item, other) = turn.process.goal("another binding of the same store").await;
        let other_item = turn.process.move_item(&other_item).await;
        assert_eq!(
            turn.process.decide(&other, &other_item, 0),
            AttentionTurnStartDecision::ContinuityNotCarried
        );

        // THE DECLARED RESTORE seats the witness on the ledger as it is.
        // The record of the turn is of the older epoch: it is trusted by
        // nothing, the end is refused on it and nothing is announced.
        assert_eq!(
            turn.process
                .store
                .declare_attention_ledger_restored()
                .unwrap(),
            Some(2)
        );
        assert_eq!(
            turn.process.stored(),
            (
                values(2, 1, 0),
                AttentionWitnessCondition::NamesLedger { pending: None }
            )
        );
        let reseated = turn.scene.bytes();
        assert_eq!(
            turn.process.decide(&turn.binding, &turn.item, 0),
            AttentionTurnStartDecision::Untrusted
        );
        assert!(turn.record_the_end().is_err());
        assert_eq!(turn.counts(), (1, 0));
        assert_eq!(turn.scene.bytes(), reseated);
    }

    /// A KILL BETWEEN THE ANNOUNCEMENT OF THE END AND THE LEDGER'S COMMIT.
    /// The witness holds an announcement the ledger does not hold. It
    /// cannot be told from the root put back to before the end, so it
    /// closes the store the same way.
    #[tokio::test]
    async fn a_kill_before_the_ledgers_commit_of_an_incomplete_end_closes_the_store() {
        let turn = StartedTurn::new().await;
        let StartedTurn {
            scene,
            process,
            item,
            binding,
            started,
            ..
        } = turn;
        drop(process);
        // The witness as the kill left it: the end announced. The ledger
        // never wrote it.
        fs::write(scene.file(), sealed(&announcing(&started, 1))).unwrap();

        let process = Process::start(&scene);
        assert_eq!(
            process.decide(&binding, &item, 0),
            AttentionTurnStartDecision::ContinuityNotCarried
        );
        assert_eq!(scene.bytes(), sealed(&unseated(&announcing(&started, 1))));
    }

    /// A BINDING THAT REPLACES ONE WHOSE START ENDED INCOMPLETE starts
    /// nothing: its first record is unresolved, whoever made it. The
    /// replacement announces nothing to the witness and moves no count.
    #[tokio::test]
    async fn a_binding_that_replaces_one_whose_turn_ended_incomplete_begins_unresolved() {
        let turn = StartedTurn::new().await;
        turn.record_the_end().unwrap();
        let counted = sealed(&body_of(&turn.identity, 1, 1, "null"));
        assert_eq!(turn.scene.bytes(), counted);

        let reassigned = turn
            .process
            .service
            .break_glass_reassign_attention(BreakGlassAttentionReassignRequest {
                binding_id: turn.binding.binding_id.clone(),
                realm_id: None,
                namespace: None,
                expected_revision: turn.binding.machine_state.revision,
                target: GoalAttentionTarget::Session {
                    session_id: meerkat_core::SessionId::new(),
                },
                principal: "operator".to_string(),
                reason: "the row replaces the binding".to_string(),
            })
            .await
            .unwrap();
        let replacement = reassigned.attention;
        let item = turn.process.move_item(&turn.item).await;
        assert_eq!(
            turn.process.decide(&replacement, &item, 0),
            AttentionTurnStartDecision::Unresolved
        );
        assert_eq!(turn.counts(), (1, 1));
        assert_eq!(turn.scene.bytes(), counted);
    }

    #[test]
    fn the_store_takes_hold_of_its_file_witness_at_the_hosts_start() {
        let scene = Scene::new();
        let open_store =
            || Arc::new(SqliteWorkGraphStore::open(scene.root.join("workgraph.sqlite")).unwrap());

        // A directory inside the root, a missing one, a store with no label:
        // the store holds nothing and its ledger is created closed.
        let store = open_store();
        let inside = scene.root.join("witness");
        fs::create_dir(&inside).unwrap();
        for (directory, label) in [
            (inside, "store"),
            (scene.witness_directory.join("missing"), "store"),
            (scene.witness_directory.clone(), ""),
        ] {
            assert!(
                store
                    .hold_file_attention_continuity_witness(&scene.root, &directory, label)
                    .is_err()
            );
        }
        assert!(matches!(
            store.ensure_attention_weighing_ledger().unwrap(),
            AttentionLedgerCreation::CreatedClosed { .. }
        ));
        assert!(!scene.file().exists());
        drop(store);
        remove_files(&scene.root);

        // The host's directory: the store holds the file witness, and the
        // ledger's creation enrolls it.
        let store = open_store();
        store
            .hold_file_attention_continuity_witness(&scene.root, &scene.witness_directory, "store")
            .unwrap();
        assert_eq!(
            store.ensure_attention_weighing_ledger().unwrap(),
            AttentionLedgerCreation::CreatedEnrolled
        );
        let head = store.attention_ledger_head().unwrap();
        assert_eq!(
            scene.bytes(),
            sealed(&body_of(&head.store_identity, 0, 0, "null"))
        );
        // A store takes one witness, once, and keeps it: the host's start
        // on the same handle again, for the same place, answers Ok. For
        // another place, or one that does not pass the check, it is an
        // error. None of them touches anything (not even a lock is made).
        let entries = || {
            let mut names: Vec<_> = fs::read_dir(&scene.witness_directory)
                .unwrap()
                .map(|entry| entry.unwrap().file_name())
                .collect();
            names.sort();
            names
        };
        let before = (entries(), scene.bytes());
        assert_eq!(
            store.hold_file_attention_continuity_witness(
                &scene.root,
                &scene.witness_directory,
                "store"
            ),
            Ok(())
        );
        let place_of = |label: &str| {
            AttentionWitnessLocation::outside(&scene.root, &scene.witness_directory, label)
                .unwrap()
                .file()
                .to_path_buf()
        };
        assert_eq!(
            store.try_hold_file_attention_continuity_witness(
                &scene.root,
                &scene.witness_directory,
                "another store",
            ),
            Err(AttentionWitnessHoldRefusal::AnotherPlace {
                held: place_of("store"),
                named: place_of("another store"),
            })
        );
        for (directory, label) in [
            (scene.witness_directory.join("missing"), "store"),
            (scene.root.join("witness"), "store"),
            (scene.witness_directory.clone(), ""),
        ] {
            assert!(matches!(
                store.try_hold_file_attention_continuity_witness(&scene.root, &directory, label),
                Err(AttentionWitnessHoldRefusal::Place { .. })
            ));
            assert!(
                store
                    .hold_file_attention_continuity_witness(&scene.root, &directory, label)
                    .is_err()
            );
        }
        assert_eq!((entries(), scene.bytes()), before);
        // A handle that holds a witness this entry did not give it keeps
        // that one too.
        let other = Arc::new(SqliteWorkGraphStore::open(scene.root.join("other.sqlite")).unwrap());
        let not_given = FileAttentionContinuityWitness::open(
            AttentionWitnessLocation::outside(&scene.root, &scene.witness_directory, "not given")
                .unwrap(),
        )
        .unwrap();
        other
            .hold_attention_continuity_witness(Arc::new(not_given))
            .unwrap();
        assert_eq!(
            other.try_hold_file_attention_continuity_witness(
                &scene.root,
                &scene.witness_directory,
                "not given",
            ),
            Err(AttentionWitnessHoldRefusal::AnotherWitness)
        );
        drop(other);
        // The witness it holds is still the one its ledger reads.
        assert_eq!(
            store.ensure_attention_weighing_ledger().unwrap(),
            AttentionLedgerCreation::Existed
        );
        // A second handle over the same file cannot take hold of the witness
        // the first one holds.
        let second = open_store();
        assert!(
            second
                .hold_file_attention_continuity_witness(
                    &scene.root,
                    &scene.witness_directory,
                    "store"
                )
                .is_err()
        );
        drop(store);
        second
            .hold_file_attention_continuity_witness(&scene.root, &scene.witness_directory, "store")
            .unwrap();
    }

    // ---- the machine against the rules it took over ------------------------------

    /// THE DIFFERENTIAL'S REFERENCE. The witness's rules as this module held
    /// them in its own code before the machine existed (the file witness of
    /// commit cbc0451c24), kept here in their own logic and used by nothing
    /// but the row below. A file is `None` where there is none.
    ///
    /// FIVE RULES DIFFER from that commit, by rulings and a review made
    /// after the machine took the rules over, and each is marked where it
    /// stands: a reading of a ledger that counts MORE resolutions than the
    /// witness announced unseats the witness, and so does the commit of a
    /// resolution above what was announced, which is refused (at that
    /// commit both took the higher count); a reading of a ledger that
    /// counts MORE starts than the witness, once the pending start was
    /// settled, unseats it (it stayed seated and read behind); so does a
    /// reading of level counts with a start the settling left pending (it
    /// named the ledger); and the description names nothing while an
    /// announced resolution is not counted (it named the ledger).
    mod rules_before_the_machine {
        #[derive(Debug, Clone, PartialEq, Eq)]
        pub(super) struct Body {
            pub(super) identity: String,
            pub(super) epoch: u64,
            pub(super) starts: u64,
            pub(super) resolutions: u64,
            pub(super) resolutions_intended: u64,
            pub(super) seated: bool,
            /// The pending intent: the key of its binding, and its start
            /// count.
            pub(super) pending: Option<(String, u64)>,
        }

        /// The ledger's head as a call hands it in.
        #[derive(Debug, Clone)]
        pub(super) struct Head {
            pub(super) identity: String,
            pub(super) epoch: u64,
            pub(super) starts: u64,
            pub(super) resolutions: u64,
        }

        /// What `observe` said of a witness.
        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        pub(super) enum Seen {
            Absent,
            OtherStore,
            Unseated,
            Outstanding,
            Names,
        }

        enum Settlement {
            RollForward,
            RollBack,
            Leave,
        }

        fn settlement(
            witness_starts: u64,
            intent_starts: u64,
            ledger_starts: u64,
            row_starts: Option<u64>,
        ) -> Settlement {
            let recorded = row_starts == Some(intent_starts);
            let not_recorded = row_starts.is_none_or(|row_starts| row_starts < intent_starts);
            if recorded && witness_starts.checked_add(1) == Some(ledger_starts) {
                Settlement::RollForward
            } else if not_recorded && witness_starts == ledger_starts {
                Settlement::RollBack
            } else {
                Settlement::Leave
            }
        }

        fn settled(body: &Body, head: &Head, pending_row_starts: Option<u64>) -> Body {
            let mut next = body.clone();
            if let Some((_, intent_starts)) = &body.pending {
                match settlement(body.starts, *intent_starts, head.starts, pending_row_starts) {
                    Settlement::RollForward => {
                        next.starts = head.starts;
                        next.pending = None;
                    }
                    Settlement::RollBack => next.pending = None,
                    Settlement::Leave => {}
                }
            }
            if head.resolutions == next.resolutions_intended {
                next.resolutions = head.resolutions;
                // Fewer starts than counted, as at that commit. MORE
                // starts than counted: A RULE THAT DIFFERS (it was: the
                // witness stays seated).
                // Level counts with a start the settling left pending: A
                // RULE THAT DIFFERS (it was: the ledger is named).
                if next.starts != head.starts || next.pending.is_some() {
                    next.seated = false;
                }
            } else {
                // Fewer than announced, as at that commit. MORE than
                // announced: THE RULE THAT DIFFERS (it was: both counts
                // become the ledger's).
                next.seated = false;
            }
            next
        }

        fn seated(file: &Option<Body>) -> Option<&Body> {
            file.as_ref().filter(|body| body.seated)
        }

        /// `reading`: the file afterwards, and the values it reported
        /// (epoch, starts, resolutions), `None` for "names nothing".
        pub(super) fn reading(
            file: &Option<Body>,
            head: &Head,
            pending_row_starts: Option<u64>,
        ) -> (Option<Body>, Option<(u64, u64, u64)>) {
            let Some(body) = file else {
                return (None, None);
            };
            if !body.seated || body.identity != head.identity {
                return (file.clone(), None);
            }
            if body.epoch != head.epoch {
                return (
                    file.clone(),
                    Some((body.epoch, body.starts, body.resolutions)),
                );
            }
            let next = settled(body, head, pending_row_starts);
            let values = next
                .seated
                .then_some((next.epoch, next.starts, next.resolutions));
            (Some(next), values)
        }

        pub(super) fn observe(file: &Option<Body>, head: &Head) -> Seen {
            match file {
                None => Seen::Absent,
                Some(body) if body.identity != head.identity => Seen::OtherStore,
                Some(body) if !body.seated => Seen::Unseated,
                // A RULE THAT DIFFERS (it was: the ledger is named).
                Some(body) if body.resolutions < body.resolutions_intended => Seen::Outstanding,
                Some(_) => Seen::Names,
            }
        }

        pub(super) fn intend_start(
            file: &Option<Body>,
            binding: &str,
            attempt_starts: u64,
            ledger_starts_after: u64,
        ) -> (Option<Body>, bool) {
            let Some(body) = seated(file) else {
                return (file.clone(), false);
            };
            if ledger_starts_after <= body.starts {
                return (
                    Some(Body {
                        seated: false,
                        ..body.clone()
                    }),
                    false,
                );
            }
            if body.pending.is_some()
                || attempt_starts == 0
                || body.starts.checked_add(1) != Some(ledger_starts_after)
            {
                return (file.clone(), false);
            }
            (
                Some(Body {
                    pending: Some((binding.to_string(), attempt_starts)),
                    ..body.clone()
                }),
                true,
            )
        }

        pub(super) fn start_committed(
            file: &Option<Body>,
            binding: &str,
            attempt_starts: u64,
            ledger_starts_after: u64,
        ) -> (Option<Body>, bool) {
            let Some(body) = seated(file) else {
                return (file.clone(), false);
            };
            if body.pending == Some((binding.to_string(), attempt_starts)) {
                if body.starts.checked_add(1) != Some(ledger_starts_after) {
                    return (file.clone(), false);
                }
                return (
                    Some(Body {
                        starts: ledger_starts_after,
                        pending: None,
                        ..body.clone()
                    }),
                    true,
                );
            }
            (file.clone(), body.starts >= ledger_starts_after)
        }

        pub(super) fn start_not_committed(
            file: &Option<Body>,
            binding: &str,
            attempt_starts: u64,
        ) -> (Option<Body>, bool) {
            let Some(body) = seated(file) else {
                return (file.clone(), false);
            };
            if body.pending != Some((binding.to_string(), attempt_starts)) {
                return (file.clone(), true);
            }
            (
                Some(Body {
                    pending: None,
                    ..body.clone()
                }),
                true,
            )
        }

        pub(super) fn intend_resolution(
            file: &Option<Body>,
            ledger_resolutions_after: u64,
        ) -> (Option<Body>, bool) {
            let Some(body) = seated(file) else {
                return (file.clone(), true);
            };
            if ledger_resolutions_after <= body.resolutions_intended {
                return (
                    Some(Body {
                        seated: false,
                        ..body.clone()
                    }),
                    false,
                );
            }
            (
                Some(Body {
                    resolutions_intended: ledger_resolutions_after,
                    ..body.clone()
                }),
                true,
            )
        }

        pub(super) fn resolutions_committed(
            file: &Option<Body>,
            ledger_resolutions_after: u64,
        ) -> (Option<Body>, bool) {
            let Some(body) = seated(file) else {
                return (file.clone(), true);
            };
            if ledger_resolutions_after <= body.resolutions {
                return (file.clone(), true);
            }
            if ledger_resolutions_after > body.resolutions_intended {
                // THE RULE THAT DIFFERS (it was: both counts become the
                // committed one, and the call answered Ok).
                return (
                    Some(Body {
                        seated: false,
                        ..body.clone()
                    }),
                    false,
                );
            }
            (
                Some(Body {
                    resolutions: ledger_resolutions_after,
                    ..body.clone()
                }),
                true,
            )
        }

        pub(super) fn resolution_not_committed(
            file: &Option<Body>,
            ledger_resolutions_after: u64,
        ) -> (Option<Body>, bool) {
            let Some(body) = seated(file) else {
                return (file.clone(), true);
            };
            if body.resolutions_intended != ledger_resolutions_after
                || ledger_resolutions_after <= body.resolutions
            {
                return (file.clone(), true);
            }
            (
                Some(Body {
                    resolutions_intended: ledger_resolutions_after - 1,
                    ..body.clone()
                }),
                true,
            )
        }

        pub(super) fn enroll(file: &Option<Body>, identity: &str) -> (Option<Body>, bool) {
            if identity.is_empty() {
                return (file.clone(), false);
            }
            let at_zero = |body: &Body| {
                body.seated
                    && body.epoch == 1
                    && body.starts == 0
                    && body.resolutions_intended == 0
                    && body.pending.is_none()
            };
            if file.as_ref().is_some_and(|body| !at_zero(body)) {
                return (file.clone(), false);
            }
            (
                Some(Body {
                    identity: identity.to_string(),
                    epoch: 1,
                    starts: 0,
                    resolutions: 0,
                    resolutions_intended: 0,
                    seated: true,
                    pending: None,
                }),
                true,
            )
        }

        pub(super) fn reseat(file: &Option<Body>, head: &Head) -> (Option<Body>, bool) {
            if head.identity.is_empty() {
                return (file.clone(), false);
            }
            (
                Some(Body {
                    identity: head.identity.clone(),
                    epoch: head.epoch,
                    starts: head.starts,
                    resolutions: head.resolutions,
                    resolutions_intended: head.resolutions,
                    seated: true,
                    pending: None,
                }),
                true,
            )
        }
    }

    /// The machine's state for a file of the rules before it.
    fn machine_state(file: &Option<rules_before_the_machine::Body>) -> super::file::WitnessState {
        use crate::machines::work_attention_continuity_witness as witness_dsl;
        let mut state = super::file::absent_state();
        if let Some(body) = file {
            state.lifecycle_phase = if body.seated {
                witness_dsl::WorkAttentionContinuityWitnessPhase::Seated
            } else {
                witness_dsl::WorkAttentionContinuityWitnessPhase::Unseated
            };
            state.store_identity =
                Some(witness_dsl::AttentionLedgerIdentity(body.identity.clone()));
            state.epoch = body.epoch;
            state.starts = body.starts;
            state.resolutions = body.resolutions;
            state.resolutions_intended = body.resolutions_intended;
            state.pending_start = body
                .pending
                .as_ref()
                .map(|(binding, _)| witness_dsl::AttentionAttemptBinding(binding.clone()));
            state.pending_start_count = body.pending.as_ref().map_or(0, |(_, starts)| *starts);
        }
        state
    }

    /// THE DIFFERENTIAL. Every witness file of a small complete domain (no
    /// file; seated and unseated; two epochs; counts of starts, of
    /// resolutions and of announced resolutions up to two; no pending
    /// start, and one of each of three attempts) and every call on it (a
    /// reading and an observation against every ledger head of three
    /// identities, two epochs and counts up to three, with every row; each
    /// bracket of a start and of a resolution with every count up to four;
    /// an enrollment for each identity; a re-seat on each head) is put
    /// through the rules as the file witness held them before the machine
    /// and through the machine. The state afterwards and the answer are
    /// equal in every one.
    #[test]
    fn the_machine_and_the_rules_before_it_agree_on_every_state_and_every_call() {
        use super::file::{
            binding_key, say_enroll, say_intend_resolution, say_intend_start, say_reading,
            say_reseat, say_resolution_not_committed, say_resolutions_committed,
            say_start_committed, say_start_not_committed, say_what_it_is,
        };
        use rules_before_the_machine as rules;

        let pendings = [attempt("a", 1), attempt("a", 2), attempt("b", 1)];
        let mut files: Vec<Option<rules::Body>> = vec![None];
        for seated in [true, false] {
            for epoch in [1, 2] {
                for starts in 0..=2 {
                    for resolutions in 0..=2 {
                        for resolutions_intended in resolutions..=2 {
                            for pending in [None, Some(0), Some(1), Some(2)] {
                                files.push(Some(rules::Body {
                                    identity: "s1".to_string(),
                                    epoch,
                                    starts,
                                    resolutions,
                                    resolutions_intended,
                                    seated,
                                    pending: pending.map(|index: usize| {
                                        (binding_key(&pendings[index]).0, pendings[index].starts)
                                    }),
                                }));
                            }
                        }
                    }
                }
            }
        }
        let mut heads = Vec::new();
        for identity in ["s1", "s2", ""] {
            for epoch in [1, 2] {
                for starts in 0..=3 {
                    for resolutions in 0..=3 {
                        heads.push(rules::Head {
                            identity: identity.to_string(),
                            epoch,
                            starts,
                            resolutions,
                        });
                    }
                }
            }
        }
        let facts = |head: &rules::Head| AttentionLedgerHeadFacts {
            store_identity: head.identity.clone(),
            epoch: head.epoch,
            committed_starts: head.starts,
            committed_resolutions: head.resolutions,
            enrolled: true,
        };
        let mut calls = 0_u64;
        let mut agree = |what: &str,
                         file: &Option<rules::Body>,
                         before: (Option<rules::Body>, bool),
                         said: super::file::Said<Result<(), String>>| {
            assert_eq!(said.after, machine_state(&before.0), "{what} on {file:?}");
            assert_eq!(said.answer.is_ok(), before.1, "{what} on {file:?}");
            calls += 1;
        };
        let mut readings = 0_u64;
        // The readings of a ledger that counts MORE resolutions than the
        // witness announced (same ledger, same epoch, the witness seated):
        // how many there are, in how many the witness takes the ledger's
        // count and stays seated, and in how many of those the reading is
        // then level with the ledger in both counts. Since the ruling that
        // such a ledger unseats the witness the last two are none (they
        // were 3,600 and 1,380 while the reading took the ledger's count).
        let mut above_the_announced = (0_u64, 0_u64, 0_u64);
        // The readings of a ledger that holds exactly the announced
        // resolutions and still counts MORE starts than the witness once
        // the pending start was settled (same ledger, same epoch, the
        // witness seated): how many there are, and in how many the witness
        // stays seated. Since such a ledger unseats the witness the second
        // is none (it was every one of them while the witness stayed seated
        // and read behind).
        let mut starts_never_counted = (0_u64, 0_u64);
        // The readings of a ledger whose counts are both level with the
        // witness's while the settling left a start pending (same ledger,
        // same epoch, the witness seated): how many there are, and in how
        // many the witness stays seated. None stays (every one did while
        // such a reading named the ledger).
        let mut left_pending_on_level_counts = (0_u64, 0_u64);

        for file in &files {
            let state = machine_state(file);
            for head in &heads {
                for row in [None, Some(0), Some(1), Some(2), Some(3)] {
                    let (file_after, reported) = rules::reading(file, head, row);
                    let said = say_reading(&state, &facts(head), row);
                    assert_eq!(
                        said.after,
                        machine_state(&file_after),
                        "a reading of {head:?} with row {row:?} on {file:?}"
                    );
                    assert_eq!(
                        said.answer,
                        Ok(
                            reported.map_or(NOTHING, |(epoch, starts, resolutions)| values(
                                epoch,
                                starts,
                                resolutions
                            ))
                        ),
                        "a reading of {head:?} with row {row:?} on {file:?}"
                    );
                    readings += 1;
                    if let Some(body) = file
                        && body.seated
                        && body.identity == head.identity
                        && body.epoch == head.epoch
                        && head.resolutions > body.resolutions_intended
                    {
                        above_the_announced.0 += 1;
                        if let Some(after) = &file_after
                            && after.seated
                        {
                            assert_eq!(after.resolutions, head.resolutions);
                            above_the_announced.1 += 1;
                            if after.starts == head.starts {
                                above_the_announced.2 += 1;
                            }
                        }
                    }
                    if let Some(body) = file
                        && body.seated
                        && body.identity == head.identity
                        && body.epoch == head.epoch
                        && head.resolutions == body.resolutions_intended
                        && let Some(after) = &file_after
                        && after.starts < head.starts
                    {
                        starts_never_counted.0 += 1;
                        if after.seated {
                            starts_never_counted.1 += 1;
                        }
                    }
                    if let Some(body) = file
                        && body.seated
                        && body.identity == head.identity
                        && body.epoch == head.epoch
                        && head.resolutions == body.resolutions_intended
                        && let Some(after) = &file_after
                        && after.starts == head.starts
                        && after.pending.is_some()
                    {
                        left_pending_on_level_counts.0 += 1;
                        if after.seated {
                            left_pending_on_level_counts.1 += 1;
                        }
                    }
                }
                let (reading, condition) = say_what_it_is(&state, &facts(head));
                let seen = match condition {
                    AttentionWitnessCondition::Absent => rules::Seen::Absent,
                    AttentionWitnessCondition::OtherStore { .. } => rules::Seen::OtherStore,
                    AttentionWitnessCondition::Unseated => rules::Seen::Unseated,
                    AttentionWitnessCondition::AnnouncementOutstanding => rules::Seen::Outstanding,
                    AttentionWitnessCondition::NamesLedger { .. } => rules::Seen::Names,
                    other => panic!("an observation of {head:?} on {file:?} said {other:?}"),
                };
                assert_eq!(
                    seen,
                    rules::observe(file, head),
                    "observing {head:?} on {file:?}"
                );
                assert_eq!(reading.names_ledger, seen == rules::Seen::Names);
                assert_eq!(
                    reading.announcement_outstanding,
                    seen == rules::Seen::Outstanding
                );
                agree(
                    "a re-seat",
                    file,
                    rules::reseat(file, head),
                    say_reseat(&state, &facts(head)),
                );
            }
            for binding in ["a", "b"] {
                for count in 0..=2 {
                    let attempt = attempt(binding, count);
                    let key = binding_key(&attempt).0;
                    for after in 0..=4 {
                        agree(
                            "a start's announcement",
                            file,
                            rules::intend_start(file, &key, count, after),
                            say_intend_start(&state, &attempt, after),
                        );
                        agree(
                            "a start's commit",
                            file,
                            rules::start_committed(file, &key, count, after),
                            say_start_committed(&state, &attempt, after),
                        );
                    }
                    agree(
                        "a start that did not commit",
                        file,
                        rules::start_not_committed(file, &key, count),
                        say_start_not_committed(&state, &attempt),
                    );
                }
            }
            for after in 0..=4 {
                agree(
                    "a resolution's announcement",
                    file,
                    rules::intend_resolution(file, after),
                    say_intend_resolution(&state, after),
                );
                agree(
                    "a resolution's commit",
                    file,
                    rules::resolutions_committed(file, after),
                    say_resolutions_committed(&state, after),
                );
                agree(
                    "a resolution that did not commit",
                    file,
                    rules::resolution_not_committed(file, after),
                    say_resolution_not_committed(&state, after),
                );
            }
            for identity in ["s1", "s2", ""] {
                agree(
                    "an enrollment",
                    file,
                    rules::enroll(file, identity),
                    say_enroll(&state, identity),
                );
            }
        }
        // The size of what was compared, so that a narrowed domain shows.
        assert_eq!(files.len(), 289);
        assert_eq!(readings, 289 * 96 * 5);
        assert_eq!(above_the_announced, (4800, 0, 0));
        assert_eq!(starts_never_counted, (1332, 0));
        assert_eq!(left_pending_on_level_counts, (288, 0));
        assert_eq!(calls, 289 * (96 + 2 * 3 * (2 * 5 + 1) + 5 * 3 + 3));
    }

    // ---- holding and placing the witness -------------------------------------

    #[test]
    fn a_second_holder_is_refused_while_the_first_lives() {
        let scene = Scene::new();
        let (ledger, first) = scene.created();
        assert!(FileAttentionContinuityWitness::open(scene.location()).is_err());
        drop(first);
        let witness = scene.open();
        assert!(ledger.carried_by(witness.reading(&ledger)));
    }

    #[test]
    fn a_witness_directory_inside_the_restored_root_is_refused() {
        let scene = Scene::new();
        let inside = scene.root.join("witness");
        fs::create_dir(&inside).unwrap();
        let refused = |directory: &std::path::Path, label: &str| {
            AttentionWitnessLocation::outside(&scene.root, directory, label).is_err()
        };
        assert!(refused(&inside, "store"));
        assert!(refused(&scene.root, "store"));
        #[cfg(unix)]
        {
            // A name outside the root that resolves into it.
            let link = scene.witness_directory.join("link");
            std::os::unix::fs::symlink(&inside, &link).unwrap();
            assert!(refused(&link, "store"));
        }
        // A relative name that does resolve from the test's directory (the
        // crate's): it is refused for being relative.
        assert!(refused(std::path::Path::new("src"), "store"));
        assert!(refused(&scene.witness_directory.join("missing"), "store"));
        assert!(refused(&scene.witness_directory, ""));
        // A file is not a directory.
        let file = scene.witness_directory.join("file");
        fs::write(&file, b"").unwrap();
        assert!(refused(&file, "store"));
        // Nothing was created by asking.
        assert!(!scene.witness_directory.join("missing").exists());

        // One file per store label, the same file for the same label, and a
        // label that is no file name is still one.
        let one = scene.location();
        let other =
            AttentionWitnessLocation::outside(&scene.root, &scene.witness_directory, "../x/..")
                .unwrap();
        assert_eq!(one, scene.location());
        assert_ne!(one.file(), other.file());
        assert_eq!(other.file().parent(), one.file().parent());
    }

    #[test]
    fn the_trait_object_is_the_file_witness() {
        let scene = Scene::new();
        let mut ledger = Ledger::new("store-1");
        let witness: Arc<dyn AttentionContinuityWitness> = Arc::new(scene.open());
        witness.enroll(&ledger.identity).unwrap();
        assert_eq!(witness.reading(&ledger), values(1, 0, 0));
        witness.intend_start(&attempt("a", 1), 1).unwrap();
        witness.start_not_committed(&attempt("a", 1));
        witness.intend_start(&attempt("a", 1), 1).unwrap();
        ledger.record_start("a");
        witness.start_committed(&attempt("a", 1), 1).unwrap();
        witness.intend_resolution(1).unwrap();
        witness.resolution_not_committed(1);
        witness.intend_resolution(1).unwrap();
        ledger.record_resolution();
        witness.resolutions_committed(1).unwrap();
        assert_eq!(witness.observed_reading(&ledger), values(1, 1, 1));
        ledger.declare_restored();
        witness.reseat(&ledger.facts()).unwrap();
        assert_eq!(witness.reading(&ledger), values(2, 1, 1));
    }

    #[test]
    fn a_host_without_a_witness_names_nothing() {
        let nothing = AttentionContinuityReading::names_nothing();
        assert_eq!(
            nothing,
            AttentionContinuityReading {
                names_ledger: false,
                ..values(0, 0, 0)
            }
        );
        assert!(!Ledger::new("store-1").carried_by(nothing));
    }
}
