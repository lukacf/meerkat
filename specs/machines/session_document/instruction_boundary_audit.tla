---- MODULE instruction_boundary_audit ----
\* Hand-written audit of the operator-instruction region of the generated
\* SessionDocumentMachine model.
\*
\* The machine holds every operator-instruction fact it decides from, per
\* session and per slot: the owner and the mob a mob owner is, the target
\* generation, the recorded target and the slots in effect (revision,
\* effect, digest and body bytes per slot), and the entry-sequence
\* high-water. This audit drives the generated arms directly, as the shell
\* does (one session, two slots, revisions 1..2, a small and a budget-sized
\* body, two mobs, every run start, all three lowerings, folds at and after
\* a run's first request, session writes, mob records, rebinds and releases,
\* interleaved, before and after a mob seats the session as a member's),
\* and checks the machine's own state. The audit's few variables model only
\* the run around the session: whether a run is open, whether its first
\* request was sent, which
\* slots an application revoked, which mob released the target, and the
\* session's binding fact (its metadata names a mob member binding: set
\* once, when a mob seats the session, and never cleared).
\*
\* Invariants (each a property of the last step, through audit_breach, or of
\* the state):
\*
\*   AuditEffectiveChangesOnlyAtRunStart: the slots in effect change only by
\*     an application at a FreshRun start or by a fold at a run's first
\*     request; never mid-turn, never on ResumeRun or NoRun, never by a
\*     write, a record, a rebind or a release.
\*   AuditEffectiveHoldsOnlyActiveSlots: the slots in effect are Active
\*     slots only, as the shell re-seeds them from the session's entry rows
\*     before every operation: an applied revoke leaves its slot out of
\*     effect, exactly as a slot no entry named, so the machine the audit
\*     drives without re-seeding is the machine the shell runs.
\*   AuditPendingMatchesMemberSlots: the generated pending predicate
\*     agrees with comparing the target's active slots with the entries
\*     in effect, including a member's mid-run replacement.
\*   AuditApplicationReachesTheTarget: after an application or a run-start
\*     fold, nothing is pending.
\*   AuditOneEntryPerRunStart: one run start mints at most one entry,
\*     whatever the number of writes and records before it (coalescing).
\*   AuditAppliedRevokeStaysAbsent: a slot an application took out of effect
\*     stays out until a later write, record, rebind or release changes its
\*     target slot.
\*   AuditMidRunFoldKeepsEffective: a fold after a run's first request
\*     leaves the slots in effect unchanged.
\*   AuditSessionWriteNeverLowersRevision: a session write never replaces a
\*     slot's record with a lower or equal revision.
\*   AuditNothingAppliesWithoutALowering: nothing applies on a wire that
\*     carries no entry.
\*   AuditFreshRunStartLeavesNothingPending: after a fresh run start on a
\*     lowering that carries an entry nothing is pending, whatever the
\*     transcript holds: a leading-prefix-only model takes its changes at
\*     the run start, as a mid-conversation model does, and waits for no
\*     compaction.
\*   AuditMobTargetBoundUntilReleased: a mob-owned target changes its owner
\*     only when its own mob releases it; another mob's record or release
\*     and a rebind leave it alone.
\*   AuditReleaseEmptiesTheTarget: the owning mob's release leaves the
\*     target unowned and empty.
\*   AuditUnownedRunStartRevokesWhatIsInEffect: an unowned target is empty,
\*     so a fresh run start that can lower an entry leaves nothing in
\*     effect: a released mob's instructions are revoked there.
\*   AuditRebindStartsFromTheRightTarget: an attach starts the mob from
\*     what is in effect; a new owner of an unowned target starts from an
\*     empty one.
\*   AuditTargetWithinBudget: the target's Active bodies never exceed the
\*     active budget.
\*   AuditMemberSessionTakesNoHostWrite: a mob member's session takes no
\*     write and no adoption of its own host: its target and owner stay as
\*     they were.
\*   AuditOnlyAMemberSessionTargetIsTakenOver: a mob record takes a
\*     session-owned target only on a mob member's session, whose host
\*     wrote it before the mob seated the session (an attach); any other
\*     session-owned target refuses the record.
\*
\* The witnesses (NotAuditWitness*, expected violations, checked in one TLC
\* run each): an application happened, an applied revoke, a mob-owned
\* target in effect, an edit pending on a busy member,
\* a target another mob bound after its owning mob
\* released it, a released mob's instructions revoked at a run start, and a
\* record that took over a member's session-owned target (an attach).
\* The runner's --mutants mode seeds fourteen defects into a copy of the
\* generated model and requires TLC to refuse each with the invariant it
\* targets, run as the only invariant: apply on ResumeRun, keep a revoked
\* slot in effect at an application, apply a mid-run fold from the target,
\* accept a stale session write, hide a pending replacement, apply on a wire
\* that carries no entry, defer a leading-prefix-only model again, accept
\* another mob's record, let a rebind take a mob-owned target (its
\* ownership guard dropped), record a session write over the active budget,
\* keep a released mob's instructions at a run start, keep the target on a
\* release, accept a host write on a member's session (its binding guard
\* dropped), and take over a session-owned target no mob seated (the
\* takeover's binding guard dropped).
\*
\* The TLC config is DERIVED from the generated ci.cfg on every run by
\* instruction_boundary_audit.sh (its constants, its invariants and its
\* step constraint, unchanged):
\*   specs/machines/session_document/instruction_boundary_audit.sh --mutants
EXTENDS model

AuditSession == CHOOSE s \in SessionIdValues : TRUE
AuditSlots == {"a", "b"}
AuditRevisions == 1..2
AuditMobs == {"m1", "m2"}
AuditBudget == 1048576
\* The bodies a write or a snapshot may carry: a small one and one that
\* fills the whole active budget.
AuditBodies == {[digest |-> "dx", bytes |-> 1], [digest |-> "dy", bytes |-> AuditBudget]}

AuditNoSlots == [x \in {} |-> None]
AuditEmptySlots == [revision |-> AuditNoSlots, effect |-> AuditNoSlots, digest |-> AuditNoSlots, bytes |-> AuditNoSlots]
AuditActiveSlot(s, r, body) ==
    [revision |-> (s :> r), effect |-> (s :> "Active"), digest |-> (s :> body.digest),
     bytes |-> (s :> body.bytes)]
AuditAbsentSlot(s, r) ==
    [revision |-> (s :> r), effect |-> (s :> "Absent"), digest |-> (s :> ""), bytes |-> (s :> 0)]
AuditJoin(x, y) ==
    [revision |-> x.revision @@ y.revision, effect |-> x.effect @@ y.effect,
     digest |-> x.digest @@ y.digest, bytes |-> x.bytes @@ y.bytes]
\* The member snapshots a mob may deliver: empty, one Active slot, its edit, a revoke,
\* and two Active slots over the active budget.
AuditSnapshots ==
    { AuditEmptySlots,
      AuditActiveSlot("a", 1, [digest |-> "dx", bytes |-> 1]),
      AuditActiveSlot("a", 2, [digest |-> "dy", bytes |-> AuditBudget]),
      AuditAbsentSlot("a", 2),
      AuditJoin(AuditActiveSlot("a", 2, [digest |-> "dy", bytes |-> AuditBudget]),
           AuditActiveSlot("b", 1, [digest |-> "dx", bytes |-> 1])) }

VARIABLES in_run, run_start_open, revoked_applied, released_from, rebound,
          revoked_after_release, member_bound, adopted, audit_breach

audit_vars ==
    << in_run, run_start_open, revoked_applied, released_from, rebound,
       revoked_after_release, member_bound, adopted, audit_breach >>
audit_all_vars == << vars, audit_vars >>

AuditSeeded == AuditSession \in DOMAIN session_instruction_owner

AuditOwner == session_instruction_owner[AuditSession]
AuditOwnerMob == session_instruction_owner_mob[AuditSession]
AuditOwnerNext == session_instruction_owner'[AuditSession]
AuditOwnerMobNext == session_instruction_owner_mob'[AuditSession]
AuditEntrySequence == session_instruction_entry_sequence[AuditSession]
AuditEntrySequenceNext == session_instruction_entry_sequence'[AuditSession]
AuditTarget ==
    [revision |-> session_instruction_target_revision[AuditSession],
     effect |-> session_instruction_target_effect[AuditSession],
     digest |-> session_instruction_target_digest[AuditSession],
     bytes |-> session_instruction_target_bytes[AuditSession]]
AuditTargetNext ==
    [revision |-> session_instruction_target_revision'[AuditSession],
     effect |-> session_instruction_target_effect'[AuditSession],
     digest |-> session_instruction_target_digest'[AuditSession],
     bytes |-> session_instruction_target_bytes'[AuditSession]]
AuditEffective ==
    [revision |-> session_instruction_effective_revision[AuditSession],
     effect |-> session_instruction_effective_effect[AuditSession],
     digest |-> session_instruction_effective_digest[AuditSession],
     bytes |-> session_instruction_effective_bytes[AuditSession]]
AuditEffectiveNext ==
    [revision |-> session_instruction_effective_revision'[AuditSession],
     effect |-> session_instruction_effective_effect'[AuditSession],
     digest |-> session_instruction_effective_digest'[AuditSession],
     bytes |-> session_instruction_effective_bytes'[AuditSession]]

\* One slot of a slot set; the empty tuple when the set does not name it.
AuditSlotOf(set, s) ==
    IF s \in DOMAIN set.revision
    THEN << set.revision[s], set.effect[s], set.digest[s], set.bytes[s] >>
    ELSE << >>
AuditActiveIn(set, s) == s \in DOMAIN set.effect /\ set.effect[s] = "Active"
AuditPendingIn(t, e) ==
    instruction_change_pending(t.revision, t.effect, t.digest, e.revision, e.effect, e.digest)

AuditEffectiveChanged == AuditEffectiveNext # AuditEffective
\* A mob-owned target whose owner this step changes.
AuditMobTargetTaken == AuditOwner = "Mob" /\ (AuditOwnerNext # AuditOwner \/ AuditOwnerMobNext # AuditOwnerMob)
\* Slots a step took out of effect, kept until their target slot changes.
AuditRevokedNext ==
    [s \in AuditSlots |->
        IF AuditSlotOf(AuditTargetNext, s) # AuditSlotOf(AuditTarget, s)
        THEN FALSE
        ELSE revoked_applied[s] \/ (AuditActiveIn(AuditEffective, s) /\ ~AuditActiveIn(AuditEffectiveNext, s))]

\* A step at an unowned target, after a release, that leaves nothing in
\* effect of what was.
AuditRevokesAfterRelease ==
    /\ released_from # ""
    /\ AuditOwner = "Unowned"
    /\ \E s \in AuditSlots : AuditActiveIn(AuditEffective, s)
    /\ ~\E s \in AuditSlots : AuditActiveIn(AuditEffectiveNext, s)

AuditInit ==
    /\ Init
    /\ in_run = FALSE
    /\ run_start_open = FALSE
    /\ revoked_applied = [s \in AuditSlots |-> FALSE]
    /\ released_from = ""
    /\ rebound = FALSE
    /\ revoked_after_release = FALSE
    /\ member_bound = FALSE
    /\ adopted = FALSE
    /\ audit_breach = {}

\* The shell recovers the session once (here, a session no target was ever
\* recorded for: the first recovery step empties both slot sets).
AuditSeed ==
    /\ ~AuditSeeded
    /\ RecoverSessionInstructionState(AuditSession, "Unowned", "", 0, 0)
    /\ UNCHANGED << in_run, run_start_open, revoked_applied, released_from, rebound,
                    revoked_after_release, member_bound, adopted >>
    /\ audit_breach' = {}

\* A mob seats the session as a member's (a spawn, or an attach of the
\* host's session): the session's metadata names the member binding from
\* then on.
AuditBind ==
    /\ AuditSeeded
    /\ ~member_bound
    /\ member_bound' = TRUE
    /\ UNCHANGED << vars, in_run, run_start_open, revoked_applied, released_from,
                    rebound, revoked_after_release, adopted >>
    /\ audit_breach' = {}

\* A session host writes one slot: an activation of a body at a revision,
\* or a revoke at a revision.
AuditWrite(s, r, eff, dig, byt) ==
    /\ AuditSeeded
    /\ \/ SetSessionInstructionNew(AuditSession, s, r, eff, dig, byt, member_bound)
       \/ SetSessionInstructionAdvance(AuditSession, s, r, eff, dig, byt, member_bound)
       \/ SetSessionInstructionActiveBudgetExceeded(AuditSession, s, r, eff, dig, byt, member_bound)
       \/ SetSessionInstructionDuplicate(AuditSession, s, r, eff, dig, byt, member_bound)
       \/ SetSessionInstructionStale(AuditSession, s, r, eff, dig, byt, member_bound)
       \/ SetSessionInstructionConflict(AuditSession, s, r, eff, dig, byt, member_bound)
       \/ SetSessionInstructionOwnedByMob(AuditSession, s, r, eff, dig, byt, member_bound)
       \/ SetSessionInstructionSlotLimitExceeded(AuditSession, s, r, eff, dig, byt, member_bound)
       \/ SetSessionInstructionUnknownSlot(AuditSession, s, r, eff, dig, byt, member_bound)
       \/ SetSessionInstructionMemberSession(AuditSession, s, r, eff, dig, byt, member_bound)
    /\ revoked_applied' = AuditRevokedNext
    /\ UNCHANGED << in_run, run_start_open, released_from, rebound,
                    revoked_after_release, member_bound, adopted >>
    /\ audit_breach' =
           (IF AuditEffectiveChanged THEN {"EffectiveChangedOutsideRunStart"} ELSE {})
           \cup (IF /\ AuditSlotOf(AuditTargetNext, s) # AuditSlotOf(AuditTarget, s)
                    /\ s \in DOMAIN AuditTarget.revision
                    /\ AuditTargetNext.revision[s] <= AuditTarget.revision[s]
                 THEN {"SessionWriteLoweredRevision"} ELSE {})
           \cup (IF AuditMobTargetTaken THEN {"MobTargetTakenWithoutRelease"} ELSE {})
           \cup (IF member_bound /\ (AuditTargetNext # AuditTarget \/ AuditOwnerNext # AuditOwner)
                 THEN {"MemberSessionTookAHostWrite"} ELSE {})

\* A mob delivers a whole member snapshot at a generation.
AuditRecord(m, g, snap) ==
    /\ AuditSeeded
    /\ \/ RecordInstructionTargetAdvance(AuditSession, m, g, snap.revision, snap.effect, snap.digest, snap.bytes, member_bound)
       \/ RecordInstructionTargetActiveBudgetExceeded(AuditSession, m, g, snap.revision, snap.effect, snap.digest, snap.bytes, member_bound)
       \/ RecordInstructionTargetSlotLimitExceeded(AuditSession, m, g, snap.revision, snap.effect, snap.digest, snap.bytes, member_bound)
       \/ RecordInstructionTargetAlreadyRecorded(AuditSession, m, g, snap.revision, snap.effect, snap.digest, snap.bytes, member_bound)
       \/ RecordInstructionTargetOwnedBySession(AuditSession, m, g, snap.revision, snap.effect, snap.digest, snap.bytes, member_bound)
       \/ RecordInstructionTargetOwnedByOtherMob(AuditSession, m, g, snap.revision, snap.effect, snap.digest, snap.bytes, member_bound)
       \/ RecordInstructionTargetAdopt(AuditSession, m, g, snap.revision, snap.effect, snap.digest, snap.bytes, member_bound)
       \/ RecordInstructionTargetAdoptActiveBudgetExceeded(AuditSession, m, g, snap.revision, snap.effect, snap.digest, snap.bytes, member_bound)
       \/ RecordInstructionTargetAdoptSlotLimitExceeded(AuditSession, m, g, snap.revision, snap.effect, snap.digest, snap.bytes, member_bound)
    /\ revoked_applied' = AuditRevokedNext
    /\ rebound' = (rebound \/ (released_from \notin {"", m} /\ AuditOwnerNext = "Mob" /\ AuditOwnerMobNext = m))
    /\ adopted' = (adopted \/ (AuditOwner = "Session" /\ AuditOwnerNext = "Mob"))
    /\ UNCHANGED << in_run, run_start_open, released_from, revoked_after_release,
                    member_bound >>
    /\ audit_breach' =
           (IF AuditEffectiveChanged THEN {"EffectiveChangedOutsideRunStart"} ELSE {})
           \cup (IF AuditMobTargetTaken THEN {"MobTargetTakenWithoutRelease"} ELSE {})
           \cup (IF AuditOwner = "Session" /\ AuditOwnerNext # "Session" /\ ~member_bound
                 THEN {"UnboundSessionTargetTakenOver"} ELSE {})

\* An explicit attach or a standalone adoption rebinds the owner.
AuditRebind(owner, m) ==
    /\ AuditSeeded
    /\ \/ RebindInstructionOwner(AuditSession, owner, m, member_bound)
       \/ RebindInstructionOwnerUnowned(AuditSession, owner, m, member_bound)
       \/ RebindInstructionOwnerMemberSession(AuditSession, owner, m, member_bound)
    /\ revoked_applied' = AuditRevokedNext
    /\ UNCHANGED << in_run, run_start_open, released_from, rebound,
                    revoked_after_release, member_bound, adopted >>
    /\ audit_breach' =
           (IF AuditEffectiveChanged THEN {"EffectiveChangedOutsideRunStart"} ELSE {})
           \cup (IF AuditMobTargetTaken THEN {"MobTargetTakenWithoutRelease"} ELSE {})
           \cup (IF \/ (AuditOwner = "Unowned" /\ AuditTargetNext # AuditEmptySlots)
                    \/ (AuditOwner # "Unowned" /\ AuditTargetNext # AuditEffectiveNext)
                 THEN {"RebindStartedFromTheWrongTarget"} ELSE {})
           \cup (IF member_bound /\ owner = "Session" /\ AuditOwnerNext # AuditOwner
                 THEN {"MemberSessionTookAHostWrite"} ELSE {})

\* A mob releases a member's target (a retire, a destroy).
AuditRelease(m) ==
    /\ AuditSeeded
    /\ \/ ReleaseInstructionTarget(AuditSession, m)
       \/ ReleaseInstructionTargetAlreadyUnowned(AuditSession, m)
       \/ ReleaseInstructionTargetOwnedByOtherMob(AuditSession, m)
       \/ ReleaseInstructionTargetOwnedBySession(AuditSession, m)
    /\ released_from' = IF AuditOwner = "Mob" /\ AuditOwnerNext = "Unowned" THEN AuditOwnerMob ELSE released_from
    /\ revoked_applied' = AuditRevokedNext
    /\ UNCHANGED << in_run, run_start_open, rebound, revoked_after_release,
                    member_bound, adopted >>
    /\ audit_breach' =
           (IF AuditEffectiveChanged THEN {"EffectiveChangedOutsideRunStart"} ELSE {})
           \cup (IF AuditMobTargetTaken /\ AuditOwnerMob # m THEN {"MobTargetTakenWithoutRelease"} ELSE {})
           \cup (IF /\ AuditOwner = "Mob"
                    /\ AuditOwnerMob = m
                    /\ (AuditOwnerNext # "Unowned" \/ AuditTargetNext # AuditEmptySlots)
                 THEN {"ReleaseKeptTarget"} ELSE {})

\* A turn starts: the shell resolves the run start before any input of the
\* run is appended. Every lowering that carries an entry takes one, whatever
\* the transcript holds: the entry is appended at its tail, and the model
\* request of a leading-prefix-only model places it inside the leading
\* System prefix.
AuditRunStart(kind, lowering) ==
    /\ AuditSeeded
    /\ ~in_run
    /\ LET lowers == lowering # "Unavailable"
           \* An unowned target is empty: a fresh run start that can lower an
           \* entry leaves nothing in effect.
           kept == IF /\ AuditOwner = "Unowned"
                      /\ kind = "FreshRun"
                      /\ lowers
                      /\ \E s \in AuditSlots : AuditActiveIn(AuditEffectiveNext, s)
                   THEN {"ReleasedInstructionsKept"} ELSE {}
           \* A fresh run start on a lowering that carries an entry leaves
           \* nothing pending.
           left_pending == IF /\ kind = "FreshRun"
                              /\ lowers
                              /\ AuditPendingIn(AuditTargetNext, AuditEffectiveNext)
                           THEN {"FreshRunStartLeftPending"} ELSE {}
       IN \/ /\ ResolveRunStartInstructionsApply(AuditSession, kind, lowering)
             /\ audit_breach' =
                    (IF kind # "FreshRun" THEN {"EffectiveChangedOutsideRunStart"} ELSE {})
                    \cup (IF AuditPendingIn(AuditTargetNext, AuditEffectiveNext)
                          THEN {"ApplicationLeftPending"} ELSE {})
                    \cup (IF lowering = "Unavailable"
                          THEN {"AppliedWithoutLowering"} ELSE {})
                    \cup (IF AuditEntrySequenceNext > AuditEntrySequence + 1
                          THEN {"SeveralEntriesAtOneRunStart"} ELSE {})
                    \cup (IF AuditMobTargetTaken THEN {"MobTargetTakenWithoutRelease"} ELSE {})
                    \cup kept
          \/ /\ \/ ResolveRunStartInstructionsNoChange(AuditSession, kind, lowering)
                \/ ResolveRunStartInstructionsDeferredUnavailable(AuditSession, kind, lowering)
             /\ audit_breach' =
                    (IF AuditEffectiveChanged THEN {"EffectiveChangedOutsideRunStart"} ELSE {})
                    \cup (IF AuditMobTargetTaken THEN {"MobTargetTakenWithoutRelease"} ELSE {})
                    \cup kept
                    \cup left_pending
    /\ revoked_applied' = AuditRevokedNext
    /\ revoked_after_release' = (revoked_after_release \/ AuditRevokesAfterRelease)
    /\ in_run' = (kind # "NoRun")
    /\ run_start_open' = (kind = "FreshRun")
    /\ UNCHANGED << released_from, rebound, member_bound, adopted >>

\* A compaction folds the entry rows at a request boundary of the open run;
\* it is a run-start fold only at the run's first request.
AuditFold(lowering) ==
    /\ AuditSeeded
    /\ in_run
    /\ LET at_start == run_start_open
       IN \/ /\ AuthorizeInstructionFoldAtRunStart(AuditSession, at_start, lowering)
             /\ audit_breach' =
                    (IF ~at_start /\ AuditEffectiveChanged
                     THEN {"MidRunFoldChangedEffective", "EffectiveChangedOutsideRunStart"}
                     ELSE {})
                    \cup (IF AuditPendingIn(AuditTargetNext, AuditEffectiveNext)
                          THEN {"ApplicationLeftPending"} ELSE {})
                    \cup (IF AuditMobTargetTaken THEN {"MobTargetTakenWithoutRelease"} ELSE {})
          \/ /\ AuthorizeInstructionFoldEffective(AuditSession, at_start, lowering)
             /\ audit_breach' =
                    (IF AuditEffectiveChanged
                     THEN {"MidRunFoldChangedEffective", "EffectiveChangedOutsideRunStart"}
                     ELSE {})
                    \cup (IF AuditMobTargetTaken THEN {"MobTargetTakenWithoutRelease"} ELSE {})
    /\ revoked_applied' = AuditRevokedNext
    /\ revoked_after_release' = (revoked_after_release \/ AuditRevokesAfterRelease)
    /\ UNCHANGED << in_run, run_start_open, released_from, rebound, member_bound,
                    adopted >>

\* The open run sends its first request; a later fold is mid-run.
AuditFirstRequest ==
    /\ in_run
    /\ run_start_open
    /\ run_start_open' = FALSE
    /\ UNCHANGED << vars, in_run, revoked_applied, released_from, rebound,
                    revoked_after_release, member_bound, adopted >>
    /\ audit_breach' = {}

AuditRunEnd ==
    /\ in_run
    /\ in_run' = FALSE
    /\ run_start_open' = FALSE
    /\ UNCHANGED << vars, revoked_applied, released_from, rebound,
                    revoked_after_release, member_bound, adopted >>
    /\ audit_breach' = {}

AuditNext ==
    \/ AuditSeed
    \/ AuditBind
    \/ \E s \in AuditSlots, r \in AuditRevisions, body \in AuditBodies :
           AuditWrite(s, r, "Active", body.digest, body.bytes)
    \/ \E s \in AuditSlots, r \in AuditRevisions : AuditWrite(s, r, "Absent", "", 0)
    \/ \E m \in AuditMobs, g \in 1..2, snap \in AuditSnapshots : AuditRecord(m, g, snap)
    \/ AuditRebind("Session", "")
    \/ \E m \in AuditMobs : AuditRebind("Mob", m)
    \/ \E m \in AuditMobs : AuditRelease(m)
    \/ \E kind \in InstructionRunStartValues, lowering \in InstructionLoweringValues :
           AuditRunStart(kind, lowering)
    \/ \E lowering \in InstructionLoweringValues : AuditFold(lowering)
    \/ AuditFirstRequest
    \/ AuditRunEnd

AuditSpec == AuditInit /\ [][AuditNext]_audit_all_vars

AuditEffectiveChangesOnlyAtRunStart ==
    "EffectiveChangedOutsideRunStart" \notin audit_breach
AuditEffectiveHoldsOnlyActiveSlots ==
    AuditSeeded => \A s \in DOMAIN AuditEffective.effect : AuditEffective.effect[s] = "Active"
\* Compare the actual active entries, independently of the helper
\* used by the generated run-start arms. A withdrawn entry and an
\* absent one are both out of effect.
ActiveEntries(slots) ==
    [s \in {key \in DOMAIN slots.effect : slots.effect[key] = "Active"} |->
        <<slots.revision[s], slots.digest[s]>>]
AuditPendingMatchesMemberSlots ==
    (AuditSeeded /\ member_bound /\ AuditOwner = "Mob") =>
        AuditPendingIn(AuditTarget, AuditEffective) =
            (ActiveEntries(AuditTarget) # ActiveEntries(AuditEffective))
AuditApplicationReachesTheTarget == "ApplicationLeftPending" \notin audit_breach
AuditOneEntryPerRunStart == "SeveralEntriesAtOneRunStart" \notin audit_breach
AuditAppliedRevokeStaysAbsent ==
    AuditSeeded => \A s \in AuditSlots : revoked_applied[s] => ~AuditActiveIn(AuditEffective, s)
AuditMidRunFoldKeepsEffective == "MidRunFoldChangedEffective" \notin audit_breach
AuditSessionWriteNeverLowersRevision == "SessionWriteLoweredRevision" \notin audit_breach
AuditNothingAppliesWithoutALowering == "AppliedWithoutLowering" \notin audit_breach
AuditFreshRunStartLeavesNothingPending == "FreshRunStartLeftPending" \notin audit_breach
AuditMobTargetBoundUntilReleased == "MobTargetTakenWithoutRelease" \notin audit_breach
AuditReleaseEmptiesTheTarget == "ReleaseKeptTarget" \notin audit_breach
AuditUnownedRunStartRevokesWhatIsInEffect == "ReleasedInstructionsKept" \notin audit_breach
AuditRebindStartsFromTheRightTarget == "RebindStartedFromTheWrongTarget" \notin audit_breach
AuditTargetWithinBudget ==
    AuditSeeded =>
        session_document_instruction_active_bytes(AuditTarget.effect, AuditTarget.bytes) <= AuditBudget
AuditMemberSessionTakesNoHostWrite == "MemberSessionTookAHostWrite" \notin audit_breach
AuditOnlyAMemberSessionTargetIsTakenOver == "UnboundSessionTargetTakenOver" \notin audit_breach

\* Reachability goals, checked as expected violations.
AuditWitnessApplied == AuditSeeded /\ \E s \in AuditSlots : AuditActiveIn(AuditEffective, s)
NotAuditWitnessApplied == ~AuditWitnessApplied
AuditWitnessRevokeApplied == \E s \in AuditSlots : revoked_applied[s]
NotAuditWitnessRevokeApplied == ~AuditWitnessRevokeApplied
AuditWitnessMobOwnedEffective ==
    /\ AuditSeeded
    /\ AuditOwner = "Mob"
    /\ \E s \in AuditSlots : AuditActiveIn(AuditEffective, s)
NotAuditWitnessMobOwnedEffective == ~AuditWitnessMobOwnedEffective
AuditWitnessBusyMemberEdit ==
    /\ AuditSeeded /\ member_bound /\ AuditOwner = "Mob"
    /\ in_run /\ ~run_start_open
    /\ AuditSlotOf(AuditEffective, "a") = <<1, "Active", "dx", 1>>
    /\ AuditSlotOf(AuditTarget, "a") = <<2, "Active", "dy", AuditBudget>>
    /\ AuditPendingIn(AuditTarget, AuditEffective)
NotAuditWitnessBusyMemberEdit == ~AuditWitnessBusyMemberEdit
AuditWitnessReboundAfterRelease == rebound
NotAuditWitnessReboundAfterRelease == ~AuditWitnessReboundAfterRelease
AuditWitnessReleasedInstructionsRevoked == revoked_after_release
NotAuditWitnessReleasedInstructionsRevoked == ~AuditWitnessReleasedInstructionsRevoked
AuditWitnessAdopted == adopted
NotAuditWitnessAdopted == ~AuditWitnessAdopted
====
