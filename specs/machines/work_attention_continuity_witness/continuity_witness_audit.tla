---- MODULE continuity_witness_audit ----
\* Hand-written bounded audit of the generated
\* WorkAttentionContinuityWitnessMachine model, driven by one attention
\* weighing ledger, the process that writes it, and a root that can be put
\* back from an older copy.
\*
\* The ledger is a head (its identity, its epoch, its committed starts and
\* resolutions) and one row per binding (the starts of that binding). The
\* process follows the protocol of
\* crates/meerkat-workgraph/src/store/attention_weighing/witness.rs: every
\* act begins with a reading (the generated SettleStart on the row of the
\* pending start's own binding, then the generated Observe, as one act);
\* a start and a resolution are taken only under a reading that is carried,
\* are announced to the witness, committed by the ledger and then confirmed
\* to the witness, or withdrawn when the ledger did not commit; the ledger's
\* creation enrolls the witness before it commits; the declared restore
\* raises the ledger's epoch and then seats the witness again. The process
\* may be killed between any two of these, and what it held in memory is
\* gone. While no act is under way the root may be copied once and later
\* put back from that copy (also to before its ledger existed: the next
\* creation then makes a ledger of a new identity), and one write may reach
\* the ledger that the witness never heard of, a resolution it never heard
\* announced or a start it never counted (a witness older by that one write,
\* or a ledger of another lineage).
\*
\* "Carried" is the comparison WorkAttentionLifecycleMachine makes of what a
\* reading reports and the ledger's own values: the reading names the ledger
\* (the arm that answered it is one that answers "names"), its epoch is the
\* ledger's and both counts are level. The audit takes "names" from the arm
\* that answered, never from the witness's state: that a reading names only
\* the witness's own ledger, and only while the witness is seated, is the
\* machine's to show (AuditACarriedReadingIsOfTheWitnesssOwnLedger).
\*
\* Properties:
\*
\*   AuditACarriedReadingIsOfTheWitnesssOwnLedger: a carried reading is of
\*     a witness that is seated on the very ledger that was read.
\*   AuditCarriedLedgerHoldsEveryConfirmedStart: a carried reading is of a
\*     ledger that holds every start the witness confirmed since it was
\*     last seated (by its confirmation, or rolled forward by a reading).
\*   AuditCarriedLedgerHoldsEveryAnnouncedResolution: a carried reading is
\*     of a ledger that holds every resolution it committed after
\*     announcing it to the witness.
\*   AuditCarriedLedgerHoldsNoResolutionNeverAnnounced: a carried reading
\*     is of a ledger that holds no resolution but those it committed after
\*     announcing them, since the witness was last seated; but for an
\*     unannounced resolution that arrived while an announcement was
\*     outstanding (the third limit below).
\*   AuditUnseatedOnlyByAMismatchOrACutResolution: the witness is unseated
\*     only after a mismatch (the root was put back, or a resolution reached
\*     the ledger unannounced), or after a kill between a resolution's
\*     announcement and the ledger's commit. No other kill closes the store.
\*   AuditAReadingApartIsFinalUntilADeclaredRestore: once a reading of
\*     this ledger at this epoch ended not carried, no later reading is
\*     carried until the declared restore: not when the root is put back to
\*     the witness's own counts, not when the ledger comes level again.
\*   AuditAReadingAfterAKillAloneIsCarried: with no put-back, no resolution
\*     cut before its commit, no declared restore cut before its re-seat and
\*     no unannounced resolution, every reading is carried, whatever was
\*     killed before it.
\*   AuditUnseatedLeavesOnlyByADeclaredRestore (an action property): an
\*     unseated witness is seated again by the declared restore only.
\*   AuditCountsFallOnlyByADeclaredRestore (an action property): a seated
\*     witness's counts of starts and of resolutions never fall but by the
\*     declared restore.
\*   AuditEpochAndLedgerMoveOnlyByASeat (an action property): the witness's
\*     epoch and the ledger it names change only by an enrollment or the
\*     declared restore.
\*   AuditAnEnrollmentLeavesNothingCounted (an action property): a witness
\*     just enrolled is seated at the first epoch with nothing counted,
\*     announced or pending.
\*   AuditAReadingAcrossEpochsOrLedgersWritesNothing (an action property): a
\*     reading of another ledger, or of this ledger at another epoch,
\*     settles, counts and unseats nothing.
\*
\* What the first three do not say, on purpose (each is reached by a
\* scenario below, so it stays a stated limit): a start the ledger committed
\* and the witness never confirmed (a kill between the two commits) that the
\* root then lost reads exactly as a start that was never recorded, and is
\* carried; a resolution the witness never heard announced that the root
\* lost again before any reading is not missed; and a resolution the witness
\* never heard announced that reaches the ledger where an announced one was
\* cut before its commit reads as the announced one, and is carried: the
\* announcement is a count and names no record.
\*
\* Reachability (the runner): each scenario below is checked as an expected
\* violation of its negation. With --mutants the runner seeds one defect at
\* a time into a copy of the generated model and requires TLC to refuse each
\* with the property it breaks.
\*
\* The audit is of the machine alone. It has no file: an unreadable or torn
\* witness, a lost or older witness file and the write mechanics are the
\* rows of the file witness in meerkat-workgraph.
\*
\* The TLC config is DERIVED from the generated ci.cfg on every run by
\* continuity_witness_audit.sh:
\*   specs/machines/work_attention_continuity_witness/continuity_witness_audit.sh 20 --mutants
EXTENDS model

CONSTANTS AuditMaxSteps

\* The bindings whose starts the ledger counts, the highest count of starts
\* the ledger reaches, the highest epoch (one declared restore), and the
\* identities a creation mints, in order (a creation that was cut used one).
AuditBindings == {"alpha", "beta"}
AuditMaxStarts == 2
AuditMaxEpoch == 2
AuditIdentities == << "alpha", "beta" >>

VARIABLES
    ledger,        \* the root's ledger: exists, identity, epoch, starts, resolutions, row
    minted,        \* how many identities creations have minted
    copy,          \* the older copy of the root, once taken
    copy_state,    \* "none", "taken", or "used" (put back)
    flight,        \* what the process is in the middle of: kind, binding, count
    settled_as,    \* which way the last reading's SettleStart went
    g_confirmed_starts,     \* starts the witness confirmed since it was last seated
    g_announced_resolutions, \* resolutions the ledger committed after announcing them, since then
    g_high_starts,          \* the most starts this ledger ever held, since then
    g_high_resolutions,     \* the most resolutions this ledger ever held, since then
    g_put_back,             \* the root was put back since then
    g_resolution_cut,       \* a kill came between a resolution's announcement and its commit
    g_restore_cut,          \* a kill came between a declared restore's epoch and its re-seat
    g_unannounced,          \* a write reached the ledger that the witness never heard of: "none",
                            \* a resolution "beyond" every announcement or "under" one that was
                            \* outstanding, or a "start"
    g_read_apart            \* a reading of this ledger at this epoch ended not carried

auditVars == << ledger, minted, copy, copy_state, flight, settled_as, g_confirmed_starts,
                g_announced_resolutions, g_high_starts, g_high_resolutions, g_put_back,
                g_resolution_cut, g_restore_cut, g_unannounced, g_read_apart >>
settledGhosts == << g_confirmed_starts, g_announced_resolutions, g_high_starts, g_high_resolutions,
                    g_put_back, g_resolution_cut, g_restore_cut, g_unannounced >>
ghostVars == << settledGhosts, g_read_apart >>
copyVars == << copy, copy_state >>

AuditNoLedger ==
    [exists |-> FALSE, identity |-> "none", epoch |-> 0, starts |-> 0, resolutions |-> 0,
     row |-> [b \in AuditBindings |-> 0]]
\* `names` is set by a reading alone: whether the arm that answered it is
\* one that names the ledger.
AuditIdle == [kind |-> "idle", binding |-> "none", count |-> 0, names |-> FALSE]
AuditIn(kind) == [kind |-> kind, binding |-> "none", count |-> 0, names |-> FALSE]
AuditRead(names) == [kind |-> "read", binding |-> "none", count |-> 0, names |-> names]

AuditInit ==
    /\ Init
    /\ ledger = AuditNoLedger
    /\ minted = 0
    /\ copy = AuditNoLedger
    /\ copy_state = "none"
    /\ flight = AuditIdle
    /\ settled_as = "none"
    /\ g_confirmed_starts = 0
    /\ g_announced_resolutions = 0
    /\ g_high_starts = 0
    /\ g_high_resolutions = 0
    /\ g_put_back = FALSE
    /\ g_resolution_cut = FALSE
    /\ g_restore_cut = FALSE
    /\ g_unannounced = "none"
    /\ g_read_apart = FALSE

\* The ledger's identity as the calls hand it to the witness.
AuditLedgerIdentity == Some(ledger.identity)

\* What WorkAttentionLifecycleMachine calls carried.
AuditCarried ==
    /\ ledger.exists
    /\ flight.kind = "read"
    /\ flight.names
    /\ epoch = ledger.epoch
    /\ starts = ledger.starts
    /\ resolutions = ledger.resolutions

\* A witness seated anew begins a new history: what was confirmed, announced
\* and lost before is the seat's own baseline.
AuditGhostsAtASeat(of_ledger) ==
    /\ g_confirmed_starts' = of_ledger.starts
    /\ g_announced_resolutions' = of_ledger.resolutions
    /\ g_high_starts' = of_ledger.starts
    /\ g_high_resolutions' = of_ledger.resolutions
    /\ g_put_back' = FALSE
    /\ g_resolution_cut' = FALSE
    /\ g_restore_cut' = FALSE
    /\ g_unannounced' = "none"
    /\ g_read_apart' = FALSE

\* ---- the creation -----------------------------------------------------------

\* The first half of a creation: the witness is enrolled for the identity
\* the creation is about to commit. Over a witness the machine does not
\* enroll over there is no such step (AuditCreationRefused).
AuditCreationEnrolls ==
    /\ flight.kind = "idle"
    /\ ~ledger.exists
    /\ minted < Len(AuditIdentities)
    /\ LET identity == AuditIdentities[minted + 1] IN
        /\ \/ EnrollNew(Some(identity))
           \/ EnrollOverACutCreation(Some(identity))
        /\ flight' = [kind |-> "creating", binding |-> identity, count |-> 0, names |-> FALSE]
    /\ minted' = minted + 1
    /\ AuditGhostsAtASeat(AuditNoLedger)
    /\ UNCHANGED << ledger, copyVars, settled_as >>

\* The creation commits the ledger the witness was enrolled for.
AuditCreationCommits ==
    /\ flight.kind = "creating"
    /\ ledger' = [AuditNoLedger EXCEPT !.exists = TRUE, !.identity = flight.binding, !.epoch = 1]
    /\ flight' = AuditIdle
    /\ UNCHANGED << vars, minted, copyVars, settled_as, ghostVars >>

\* A creation beside a witness that holds something, is of a later epoch or
\* is unseated: the enrollment is refused, and the ledger is created with no
\* witness of its own (created closed).
AuditCreationRefused ==
    /\ flight.kind = "idle"
    /\ ~ledger.exists
    /\ minted < Len(AuditIdentities)
    /\ phase # "Absent"
    /\ ~(phase = "Seated" /\ witness_at_zero(epoch, starts, resolutions_intended, pending_start_count))
    /\ ledger' = [AuditNoLedger EXCEPT !.exists = TRUE, !.identity = AuditIdentities[minted + 1], !.epoch = 1]
    /\ minted' = minted + 1
    /\ UNCHANGED << vars, copyVars, flight, settled_as, ghostVars >>

\* ---- the reading at the head of every act -----------------------------------

\* The row of the pending start's own binding, as the ledger's view hands
\* it over: unknown when nothing is pending; a row that counts no start may
\* be there or not.
AuditRowStarts == IF pending_start = None THEN 0 ELSE ledger.row[pending_start.value]
AuditRowKnownChoices ==
    IF pending_start = None THEN {FALSE}
    ELSE IF AuditRowStarts > 0 THEN {TRUE} ELSE {TRUE, FALSE}

AuditReadingSettles ==
    /\ flight.kind = "idle"
    /\ ledger.exists
    /\ \E row_known \in AuditRowKnownChoices :
        \/ /\ SettleStartRolledForward(AuditLedgerIdentity, ledger.epoch, ledger.starts, row_known, AuditRowStarts)
           /\ settled_as' = "RolledForward"
           /\ g_confirmed_starts' = ledger.starts
        \/ /\ SettleStartRolledBack(AuditLedgerIdentity, ledger.epoch, ledger.starts, row_known, AuditRowStarts)
           /\ settled_as' = "RolledBack"
           /\ UNCHANGED g_confirmed_starts
        \/ /\ SettleStartLeft(AuditLedgerIdentity, ledger.epoch, ledger.starts, row_known, AuditRowStarts)
           /\ settled_as' = "Left"
           /\ UNCHANGED g_confirmed_starts
        \/ /\ \/ SettleStartNothingPending(AuditLedgerIdentity, ledger.epoch, ledger.starts, row_known, AuditRowStarts)
              \/ SettleStartAnotherEpoch(AuditLedgerIdentity, ledger.epoch, ledger.starts, row_known, AuditRowStarts)
              \/ SettleStartAnotherLedger(AuditLedgerIdentity, ledger.epoch, ledger.starts, row_known, AuditRowStarts)
              \/ SettleStartNotSeatedAbsent(AuditLedgerIdentity, ledger.epoch, ledger.starts, row_known, AuditRowStarts)
              \/ SettleStartNotSeatedUnseated(AuditLedgerIdentity, ledger.epoch, ledger.starts, row_known, AuditRowStarts)
           /\ settled_as' = "none"
           /\ UNCHANGED g_confirmed_starts
    /\ flight' = AuditIn("settled")
    /\ UNCHANGED << ledger, minted, copyVars, g_announced_resolutions, g_high_starts,
                    g_high_resolutions, g_put_back, g_resolution_cut, g_restore_cut, g_unannounced, g_read_apart >>

\* The second half of the same reading: nothing comes between the two.
AuditReadingObserves ==
    /\ flight.kind = "settled"
    \* The two arms whose answer is "names", and the eight whose answer is
    \* not: which one took the reading is all the audit knows of the answer.
    /\ \/ /\ \/ ObserveCountsTheLedger(AuditLedgerIdentity, ledger.epoch, ledger.starts, ledger.resolutions)
             \/ ObserveAnotherEpoch(AuditLedgerIdentity, ledger.epoch, ledger.starts, ledger.resolutions)
          /\ flight' = AuditRead(TRUE)
       \/ /\ \/ ObserveUnseatsOnAStartLeftPending(AuditLedgerIdentity, ledger.epoch, ledger.starts, ledger.resolutions)
             \/ ObserveUnseatsOnAnAnnouncedResolutionTheLedgerLacks(AuditLedgerIdentity, ledger.epoch, ledger.starts, ledger.resolutions)
             \/ ObserveUnseatsOnAResolutionNeverAnnounced(AuditLedgerIdentity, ledger.epoch, ledger.starts, ledger.resolutions)
             \/ ObserveUnseatsOnStartsTheLedgerLacks(AuditLedgerIdentity, ledger.epoch, ledger.starts, ledger.resolutions)
             \/ ObserveUnseatsOnAStartNeverCounted(AuditLedgerIdentity, ledger.epoch, ledger.starts, ledger.resolutions)
             \/ ObserveAnotherLedger(AuditLedgerIdentity, ledger.epoch, ledger.starts, ledger.resolutions)
             \/ ObserveUnseated(AuditLedgerIdentity, ledger.epoch, ledger.starts, ledger.resolutions)
             \/ ObserveAbsent(AuditLedgerIdentity, ledger.epoch, ledger.starts, ledger.resolutions)
          /\ flight' = AuditRead(FALSE)
    \* A reading of the witness's own ledger at its epoch that does not end
    \* carried.
    /\ g_read_apart' =
        (g_read_apart \/ (/\ phase = "Seated"
                          /\ store_identity = AuditLedgerIdentity
                          /\ epoch = ledger.epoch
                          /\ ~(/\ flight'.names
                               /\ epoch' = ledger.epoch
                               /\ starts' = ledger.starts
                               /\ resolutions' = ledger.resolutions)))
    /\ UNCHANGED << ledger, minted, copyVars, settled_as, settledGhosts >>

\* ---- a start ---------------------------------------------------------------

\* Under a carried reading the start of one binding is announced, for the
\* count it brings that binding to and the count it brings the ledger to.
AuditStartAnnounced ==
    /\ flight.kind = "read"
    /\ AuditCarried
    /\ ledger.starts < AuditMaxStarts
    /\ \E binding \in AuditBindings :
        LET count == ledger.row[binding] + 1 IN
        \/ /\ IntendStartAnnounced(binding, count, ledger.starts + 1)
           /\ flight' = [kind |-> "start_announced", binding |-> binding, count |-> count,
                          names |-> FALSE]
        \/ /\ IntendStartPutBack(binding, count, ledger.starts + 1)
           /\ flight' = AuditIdle
    /\ UNCHANGED << ledger, minted, copyVars, settled_as, ghostVars >>

AuditStartCommitted ==
    /\ flight.kind = "start_announced"
    /\ ledger' = [ledger EXCEPT !.starts = @ + 1, !.row[flight.binding] = flight.count]
    /\ flight' = [flight EXCEPT !.kind = "start_committed", !.names = FALSE]
    /\ g_high_starts' = IF ledger.starts + 1 > g_high_starts THEN ledger.starts + 1 ELSE g_high_starts
    /\ UNCHANGED << vars, minted, copyVars, settled_as, g_confirmed_starts, g_announced_resolutions,
                    g_high_resolutions, g_put_back, g_resolution_cut, g_restore_cut, g_unannounced, g_read_apart >>

AuditStartConfirmed ==
    /\ flight.kind = "start_committed"
    /\ \/ /\ StartCommittedCounted(flight.binding, flight.count, ledger.starts)
          /\ g_confirmed_starts' = ledger.starts
       \/ /\ StartCommittedAlreadyCounted(flight.binding, flight.count, ledger.starts)
          /\ UNCHANGED g_confirmed_starts
    /\ flight' = AuditIdle
    /\ UNCHANGED << ledger, minted, copyVars, settled_as, g_announced_resolutions, g_high_starts,
                    g_high_resolutions, g_put_back, g_resolution_cut, g_restore_cut, g_unannounced, g_read_apart >>

\* The ledger's transaction did not commit and the process lives.
AuditStartNotCommitted ==
    /\ flight.kind = "start_announced"
    /\ \/ StartNotCommittedWithdrawn(flight.binding, flight.count)
       \/ StartNotCommittedNothingToWithdraw(flight.binding, flight.count)
    /\ flight' = AuditIdle
    /\ UNCHANGED << ledger, minted, copyVars, settled_as, ghostVars >>

\* ---- a resolution -----------------------------------------------------------

\* Under a carried reading the resolution of a started record is announced.
AuditResolutionAnnounced ==
    /\ flight.kind = "read"
    /\ AuditCarried
    /\ ledger.resolutions < ledger.starts
    /\ \/ /\ IntendResolutionAnnounced(ledger.resolutions + 1)
          /\ flight' = AuditIn("resolution_announced")
       \/ /\ IntendResolutionPutBack(ledger.resolutions + 1)
          /\ flight' = AuditIdle
    /\ UNCHANGED << ledger, minted, copyVars, settled_as, ghostVars >>

AuditResolutionCommitted ==
    /\ flight.kind = "resolution_announced"
    /\ ledger' = [ledger EXCEPT !.resolutions = @ + 1]
    /\ flight' = AuditIn("resolution_committed")
    /\ g_announced_resolutions' = ledger.resolutions + 1
    /\ g_high_resolutions' = IF ledger.resolutions + 1 > g_high_resolutions THEN ledger.resolutions + 1 ELSE g_high_resolutions
    /\ UNCHANGED << vars, minted, copyVars, settled_as, g_confirmed_starts, g_high_starts,
                    g_put_back, g_resolution_cut, g_restore_cut, g_unannounced, g_read_apart >>

AuditResolutionConfirmed ==
    /\ flight.kind = "resolution_committed"
    /\ \/ ResolutionCommittedCounted(ledger.resolutions)
       \/ ResolutionCommittedRefusedAsNeverAnnounced(ledger.resolutions)
       \/ ResolutionCommittedAlreadyCounted(ledger.resolutions)
    /\ flight' = AuditIdle
    /\ UNCHANGED << ledger, minted, copyVars, settled_as, ghostVars >>

AuditResolutionNotCommitted ==
    /\ flight.kind = "resolution_announced"
    /\ \/ ResolutionNotCommittedWithdrawn(ledger.resolutions + 1)
       \/ ResolutionNotCommittedNothingToWithdraw(ledger.resolutions + 1)
    /\ flight' = AuditIdle
    /\ UNCHANGED << ledger, minted, copyVars, settled_as, ghostVars >>

\* ---- the declared restore ---------------------------------------------------

\* The ledger raises its epoch and commits; the witness is seated after.
AuditRestoreDeclared ==
    /\ flight.kind = "idle"
    /\ ledger.exists
    /\ ledger.epoch < AuditMaxEpoch
    /\ ledger' = [ledger EXCEPT !.epoch = @ + 1]
    /\ flight' = AuditIn("restore_declared")
    /\ UNCHANGED << vars, minted, copyVars, settled_as, ghostVars >>

AuditRestoreReseats ==
    /\ flight.kind = "restore_declared"
    /\ \/ ReseatWhereNoWitnessWas(AuditLedgerIdentity, ledger.epoch, ledger.starts, ledger.resolutions)
       \/ ReseatASeatedWitness(AuditLedgerIdentity, ledger.epoch, ledger.starts, ledger.resolutions)
       \/ ReseatAnUnseatedWitness(AuditLedgerIdentity, ledger.epoch, ledger.starts, ledger.resolutions)
    /\ flight' = AuditIdle
    /\ AuditGhostsAtASeat(ledger)
    /\ UNCHANGED << ledger, minted, copyVars, settled_as >>

\* ---- what happens to the process and to the root ----------------------------

\* The process is killed, or ends the act it read for: what it was in the
\* middle of is gone, and the root and the witness are as it left them.
AuditKill ==
    /\ flight.kind \in {"creating", "read", "start_announced", "start_committed",
                        "resolution_announced", "resolution_committed", "restore_declared"}
    /\ flight' = AuditIdle
    /\ g_resolution_cut' = (g_resolution_cut \/ flight.kind = "resolution_announced")
    /\ g_restore_cut' = (g_restore_cut \/ flight.kind = "restore_declared")
    /\ UNCHANGED << vars, ledger, minted, copyVars, settled_as, g_confirmed_starts,
                    g_announced_resolutions, g_high_starts, g_high_resolutions, g_put_back,
                    g_unannounced, g_read_apart >>

\* The root is copied, once, between acts.
AuditCopyTaken ==
    /\ flight.kind = "idle"
    /\ copy_state = "none"
    /\ copy' = ledger
    /\ copy_state' = "taken"
    /\ UNCHANGED << vars, ledger, minted, flight, settled_as, ghostVars >>

\* The root is put back from the copy, between acts; the witness is kept.
AuditRootPutBack ==
    /\ flight.kind = "idle"
    /\ copy_state = "taken"
    /\ copy # ledger
    /\ ledger' = copy
    /\ copy_state' = "used"
    /\ g_put_back' = TRUE
    /\ UNCHANGED << vars, minted, copy, flight, settled_as, g_confirmed_starts,
                    g_announced_resolutions, g_high_starts, g_high_resolutions, g_resolution_cut,
                    g_restore_cut, g_unannounced, g_read_apart >>

\* A resolution reaches the ledger that the witness never heard announced.
AuditUnannouncedResolution ==
    /\ flight.kind = "idle"
    /\ ledger.exists
    /\ g_unannounced = "none"
    /\ ledger.resolutions < ledger.starts
    /\ ledger' = [ledger EXCEPT !.resolutions = @ + 1]
    /\ g_unannounced' = IF resolutions_intended > ledger.resolutions THEN "under" ELSE "beyond"
    /\ g_high_resolutions' = IF ledger.resolutions + 1 > g_high_resolutions THEN ledger.resolutions + 1 ELSE g_high_resolutions
    /\ UNCHANGED << vars, minted, copyVars, flight, settled_as, g_confirmed_starts,
                    g_announced_resolutions, g_high_starts, g_put_back, g_resolution_cut,
                    g_restore_cut, g_read_apart >>

\* A start reaches the ledger that the witness never counted.
AuditUnannouncedStart ==
    /\ flight.kind = "idle"
    /\ ledger.exists
    /\ g_unannounced = "none"
    /\ ledger.starts < AuditMaxStarts
    /\ \E binding \in AuditBindings :
        ledger' = [ledger EXCEPT !.starts = @ + 1, !.row[binding] = @ + 1]
    /\ g_unannounced' = "start"
    /\ g_high_starts' = IF ledger.starts + 1 > g_high_starts THEN ledger.starts + 1 ELSE g_high_starts
    /\ UNCHANGED << vars, minted, copyVars, flight, settled_as, g_confirmed_starts,
                    g_announced_resolutions, g_high_resolutions, g_put_back, g_resolution_cut,
                    g_restore_cut, g_read_apart >>

AuditNext ==
    \/ AuditCreationEnrolls
    \/ AuditCreationCommits
    \/ AuditCreationRefused
    \/ AuditReadingSettles
    \/ AuditReadingObserves
    \/ AuditStartAnnounced
    \/ AuditStartCommitted
    \/ AuditStartConfirmed
    \/ AuditStartNotCommitted
    \/ AuditResolutionAnnounced
    \/ AuditResolutionCommitted
    \/ AuditResolutionConfirmed
    \/ AuditResolutionNotCommitted
    \/ AuditRestoreDeclared
    \/ AuditRestoreReseats
    \/ AuditKill
    \/ AuditCopyTaken
    \/ AuditRootPutBack
    \/ AuditUnannouncedResolution
    \/ AuditUnannouncedStart

AuditSpec == AuditInit /\ [][AuditNext]_<<vars, auditVars>>

\* The bound is on the machine's own steps; every other step is bounded by
\* the ledger's counts, the one copy, the one declared restore and the
\* identities a creation can mint.
AuditStateConstraint == model_step_count <= AuditMaxSteps

\* ---- properties -------------------------------------------------------------

\* A reading has just ended and nothing came after it.
AuditReadingEnded == flight.kind = "read"

AuditACarriedReadingIsOfTheWitnesssOwnLedger ==
    (AuditReadingEnded /\ AuditCarried)
        => (phase = "Seated" /\ store_identity = AuditLedgerIdentity)

AuditCarriedLedgerHoldsEveryConfirmedStart ==
    (AuditReadingEnded /\ AuditCarried) => ledger.starts >= g_confirmed_starts

AuditCarriedLedgerHoldsEveryAnnouncedResolution ==
    (AuditReadingEnded /\ AuditCarried) => ledger.resolutions >= g_announced_resolutions

AuditCarriedLedgerHoldsNoResolutionNeverAnnounced ==
    (AuditReadingEnded /\ AuditCarried /\ g_unannounced # "under")
        => ledger.resolutions <= g_announced_resolutions

AuditUnseatedOnlyByAMismatchOrACutResolution ==
    phase = "Unseated" => (g_put_back \/ g_unannounced # "none" \/ g_resolution_cut)

AuditAReadingApartIsFinalUntilADeclaredRestore ==
    (AuditReadingEnded /\ AuditCarried) => ~g_read_apart

AuditAReadingAfterAKillAloneIsCarried ==
    (AuditReadingEnded /\ ~g_put_back /\ ~g_resolution_cut /\ ~g_restore_cut /\ g_unannounced = "none")
        => AuditCarried

AuditUnseatedLeavesOnlyByADeclaredRestore ==
    [][(phase = "Unseated" /\ phase' # "Unseated") => flight.kind = "restore_declared"]_<<vars, auditVars>>

AuditCountsFallOnlyByADeclaredRestore ==
    [][(phase = "Seated" /\ phase' = "Seated" /\ (starts' < starts \/ resolutions' < resolutions))
        => flight.kind = "restore_declared"]_<<vars, auditVars>>

\* The step that enrolls: the first half of a creation.
AuditEnrollmentStep == flight.kind = "idle" /\ flight'.kind = "creating"

AuditEpochAndLedgerMoveOnlyByASeat ==
    [][(epoch' # epoch \/ store_identity' # store_identity)
        => (flight.kind = "restore_declared" \/ AuditEnrollmentStep)]_<<vars, auditVars>>

AuditAnEnrollmentLeavesNothingCounted ==
    [][AuditEnrollmentStep
        => (/\ phase' = "Seated"
            /\ epoch' = 1
            /\ starts' = 0
            /\ resolutions' = 0
            /\ resolutions_intended' = 0
            /\ pending_start' = None
            /\ pending_start_count' = 0)]_<<vars, auditVars>>

\* The two steps of a reading.
AuditReadingStep ==
    \/ (flight.kind = "idle" /\ flight'.kind = "settled")
    \/ (flight.kind = "settled" /\ flight'.kind = "read")

AuditAReadingAcrossEpochsOrLedgersWritesNothing ==
    [][(AuditReadingStep /\ (store_identity # AuditLedgerIdentity \/ epoch # ledger.epoch))
        => UNCHANGED << phase, store_identity, epoch, starts, resolutions, resolutions_intended,
                        pending_start, pending_start_count, g_read_apart >>]_<<vars, auditVars>>

\* ---- reachability -----------------------------------------------------------

\* A kill between the ledger's commit of a start and the witness's: the next
\* reading rolls the start forward and is carried.
AuditWitnessStartRolledForwardAfterAKill ==
    AuditReadingEnded /\ AuditCarried /\ settled_as = "RolledForward" /\ ~g_put_back

\* A kill between a start's announcement and the ledger's commit: the next
\* reading rolls the start back and is carried.
AuditWitnessStartRolledBackAfterAKill ==
    AuditReadingEnded /\ AuditCarried /\ settled_as = "RolledBack" /\ ~g_put_back

\* A stated limit. A start the ledger committed and the witness never
\* confirmed, then lost by the root: rolled back as a start never recorded,
\* and carried on a ledger that once held more starts.
AuditWitnessUnconfirmedStartPutBackIsCarried ==
    AuditReadingEnded /\ AuditCarried /\ settled_as = "RolledBack" /\ ledger.starts < g_high_starts

\* The root put back to before a start the witness confirmed: unseated.
AuditWitnessPutBackOfAConfirmedStartUnseats ==
    phase = "Unseated" /\ g_put_back /\ ~g_resolution_cut /\ g_unannounced = "none"
        /\ ledger.starts < g_confirmed_starts /\ pending_start = None

\* The root put back further than the record of a pending start: the start
\* is left, and the witness unseated.
AuditWitnessPutBackBehindAPendingStartUnseats ==
    phase = "Unseated" /\ g_put_back /\ ~g_resolution_cut /\ g_unannounced = "none"
        /\ pending_start # None

\* The root put back to before a resolution it committed after announcing
\* it: unseated.
AuditWitnessPutBackOfAnAnnouncedResolutionUnseats ==
    phase = "Unseated" /\ g_put_back /\ ~g_resolution_cut /\ g_unannounced = "none"
        /\ ledger.starts >= g_confirmed_starts /\ ledger.resolutions < g_announced_resolutions

\* A kill between a resolution's announcement and the ledger's commit, with
\* no put-back at all: unseated. The store is closed until the declared
\* restore (the availability price the module's doc names).
AuditWitnessResolutionCutBeforeItsCommitUnseats ==
    phase = "Unseated" /\ ~g_put_back /\ g_unannounced = "none" /\ g_resolution_cut

\* A kill between the ledger's commit of a resolution and the witness's
\* count of it: the reading under way counts it.
AuditWitnessResolutionCountedAfterAKill ==
    /\ flight.kind = "settled"
    /\ phase = "Seated"
    /\ ~g_put_back
    /\ resolutions < resolutions_intended
    /\ ledger.resolutions = resolutions_intended

\* A ledger that counts a resolution the witness never heard announced,
\* with no put-back and no kill: a mismatch, and the witness is unseated.
AuditWitnessUnannouncedResolutionUnseats ==
    phase = "Unseated" /\ g_unannounced = "beyond" /\ ~g_put_back /\ ~g_resolution_cut
        /\ ledger.resolutions > g_announced_resolutions

\* A ledger that counts a start the witness never counted, nothing
\* pending, with no put-back and no kill: a mismatch, and the witness is
\* unseated.
AuditWitnessUnannouncedStartUnseats ==
    phase = "Unseated" /\ g_unannounced = "start" /\ ~g_put_back /\ ~g_resolution_cut
        /\ ledger.starts > starts

\* The witness met a ledger that counts a start it never counted, and the
\* root was then put back to the witness's own counts: level by the counts,
\* and the reading names nothing.
AuditWitnessPutBackToTheCountsOfAnUnseatedWitnessIsNotCarried ==
    /\ AuditReadingEnded
    /\ phase = "Unseated"
    /\ g_unannounced = "start"
    /\ g_put_back
    /\ store_identity = AuditLedgerIdentity
    /\ epoch = ledger.epoch
    /\ starts = ledger.starts
    /\ resolutions = ledger.resolutions

\* A stated limit. A start announced and cut before the ledger's commit,
\* then a start of the same binding that the witness never counted: the
\* row holds the announced count, the reading rolls it forward, and is
\* carried. The announcement names a binding and a count, not a write.
AuditWitnessUnannouncedStartUnderACutAnnouncementIsCarried ==
    AuditReadingEnded /\ AuditCarried /\ g_unannounced = "start" /\ ~g_put_back

\* A stated limit. A resolution announced and cut before the ledger's
\* commit, then a resolution the witness never heard announced: the ledger
\* counts what was announced, the reading counts it, and is carried. The
\* announcement is a count and names no record.
AuditWitnessUnannouncedResolutionUnderACutAnnouncementIsCarried ==
    AuditReadingEnded /\ AuditCarried /\ g_unannounced = "under" /\ ~g_put_back
        /\ ledger.resolutions > g_announced_resolutions

\* A stated limit. A resolution the witness never heard announced, lost by
\* the root before any reading: carried on a ledger that once held more
\* resolutions.
AuditWitnessUnannouncedResolutionPutBackIsCarried ==
    AuditReadingEnded /\ AuditCarried /\ ledger.resolutions < g_high_resolutions

\* The root put back to a moment after which it recorded no start and no
\* resolution: carried.
AuditWitnessPutBackToTheSameCountsIsCarried ==
    AuditReadingEnded /\ AuditCarried /\ g_put_back /\ g_unannounced = "none"
        /\ ledger.starts = g_high_starts /\ ledger.resolutions = g_high_resolutions

\* The declared restore is under way on an unseated witness.
AuditWitnessDeclaredRestoreOfAnUnseatedWitness ==
    flight.kind = "restore_declared" /\ phase = "Unseated"

\* After the declared restore a reading is carried again, at the new epoch.
AuditWitnessCarriedAfterADeclaredRestore ==
    AuditReadingEnded /\ AuditCarried /\ ledger.epoch = AuditMaxEpoch

\* A declared restore cut before its re-seat: the epochs are apart, and a
\* reading of a seated witness that names the ledger is not carried.
AuditWitnessEpochsApartAreNotCarried ==
    /\ AuditReadingEnded
    /\ phase = "Seated"
    /\ store_identity = AuditLedgerIdentity
    /\ epoch # ledger.epoch
    /\ starts = ledger.starts
    /\ resolutions = ledger.resolutions

\* A creation that was cut after its enrollment: the next creation enrolls
\* over the witness at zero.
AuditWitnessCutCreationIsEnrolledOver ==
    /\ ledger.exists
    /\ minted = 2
    /\ copy_state = "none"
    /\ phase = "Seated"
    /\ store_identity = AuditLedgerIdentity

\* A ledger of another identity whose epoch and counts are level with a
\* witness's (the root put back to before its ledger existed, a new ledger
\* created closed beside the witness, and a start that reached it): the
\* reading does not name it, and is not carried.
AuditWitnessALevelLedgerOfAnotherIdentityIsNotCarried ==
    /\ AuditReadingEnded
    /\ ~AuditCarried
    /\ phase = "Seated"
    /\ store_identity # AuditLedgerIdentity
    /\ ledger.exists
    /\ epoch = ledger.epoch
    /\ starts = ledger.starts
    /\ resolutions = ledger.resolutions
    /\ starts > 0

\* The root put back to before its ledger existed, beside a witness that
\* counts a start: the new ledger's creation does not enroll over it.
AuditWitnessCreationOverACountedWitnessIsRefused ==
    /\ ledger.exists
    /\ minted = 2
    /\ store_identity # AuditLedgerIdentity
    /\ phase = "Seated"
    /\ starts > 0

NotAuditWitnessStartRolledForwardAfterAKill == ~AuditWitnessStartRolledForwardAfterAKill
NotAuditWitnessStartRolledBackAfterAKill == ~AuditWitnessStartRolledBackAfterAKill
NotAuditWitnessUnconfirmedStartPutBackIsCarried == ~AuditWitnessUnconfirmedStartPutBackIsCarried
NotAuditWitnessPutBackOfAConfirmedStartUnseats == ~AuditWitnessPutBackOfAConfirmedStartUnseats
NotAuditWitnessPutBackBehindAPendingStartUnseats == ~AuditWitnessPutBackBehindAPendingStartUnseats
NotAuditWitnessPutBackOfAnAnnouncedResolutionUnseats == ~AuditWitnessPutBackOfAnAnnouncedResolutionUnseats
NotAuditWitnessResolutionCutBeforeItsCommitUnseats == ~AuditWitnessResolutionCutBeforeItsCommitUnseats
NotAuditWitnessResolutionCountedAfterAKill == ~AuditWitnessResolutionCountedAfterAKill
NotAuditWitnessUnannouncedResolutionUnseats == ~AuditWitnessUnannouncedResolutionUnseats
NotAuditWitnessUnannouncedStartUnseats == ~AuditWitnessUnannouncedStartUnseats
NotAuditWitnessPutBackToTheCountsOfAnUnseatedWitnessIsNotCarried ==
    ~AuditWitnessPutBackToTheCountsOfAnUnseatedWitnessIsNotCarried
NotAuditWitnessUnannouncedStartUnderACutAnnouncementIsCarried ==
    ~AuditWitnessUnannouncedStartUnderACutAnnouncementIsCarried
NotAuditWitnessUnannouncedResolutionUnderACutAnnouncementIsCarried ==
    ~AuditWitnessUnannouncedResolutionUnderACutAnnouncementIsCarried
NotAuditWitnessUnannouncedResolutionPutBackIsCarried == ~AuditWitnessUnannouncedResolutionPutBackIsCarried
NotAuditWitnessPutBackToTheSameCountsIsCarried == ~AuditWitnessPutBackToTheSameCountsIsCarried
NotAuditWitnessDeclaredRestoreOfAnUnseatedWitness == ~AuditWitnessDeclaredRestoreOfAnUnseatedWitness
NotAuditWitnessCarriedAfterADeclaredRestore == ~AuditWitnessCarriedAfterADeclaredRestore
NotAuditWitnessEpochsApartAreNotCarried == ~AuditWitnessEpochsApartAreNotCarried
NotAuditWitnessCutCreationIsEnrolledOver == ~AuditWitnessCutCreationIsEnrolledOver
NotAuditWitnessALevelLedgerOfAnotherIdentityIsNotCarried ==
    ~AuditWitnessALevelLedgerOfAnotherIdentityIsNotCarried
NotAuditWitnessCreationOverACountedWitnessIsRefused == ~AuditWitnessCreationOverACountedWitnessIsRefused

=============================================================================
