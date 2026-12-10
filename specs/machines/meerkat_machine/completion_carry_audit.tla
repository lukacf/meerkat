---- MODULE completion_carry_audit ----
\* Hand-written bounded audit of the carry of job ends: the three members
\* completion_agent_applied_cursor (what completed runs have taken),
\* completion_agent_carried_cursor (how far a boundary has placed ends in a
\* request) and completion_agent_carried_run (the run whose requests hold the
\* ends between the two), and the eight arms that read and move them: the
\* told-through classification, the carry, the commit that takes, and the
\* outstanding-carry classification the empty-resume verdict asks.
\*
\* The generated ci.cfg sweep sets RunIdValues to {}, so it draws none of the
\* three inputs that name a run and those arms never fire there. This audit
\* keeps the generated MeerkatMachine model unchanged and explores, for one
\* registered session, two runs and three feed sequences, in the Idle and
\* Attached phases: both classification arms, both carry arms, both commit
\* arms, both outstanding-carry arms, the direct advance of the applied
\* cursor and the recovery of stored cursors, under every generated
\* invariant plus:
\*
\*   AuditOneArmAnswers (invariant): in the registered session, for each run
\*     exactly one classification arm and exactly one commit arm is enabled,
\*     and for each run and sequence exactly one carry arm: the machine
\*     always answers, and by one arm.
\*   AuditUntakenEndIsListedToEveryOtherRun (invariant): a run that does not
\*     carry lists from the applied cursor, so an end above the applied
\*     cursor is listed by that run's first boundary, whichever run was told
\*     it before. The listing start is read as the generated arms answer it:
\*     the arm that is enabled, and the model's own
\*     agent_completion_told_reach.
\*   AuditCarrierListsEachEndOnce (invariant): the run that carries lists
\*     from the larger of the two cursors, so it is told each end once.
\*   AuditClassificationExact (action property): the carried-by-this-run arm
\*     answers only for the run that carries, the other arm only for a run
\*     that does not, and neither moves a member.
\*   AuditAppliedRisesOnlyByTakeAdvanceOrRecovery (action property): the
\*     applied cursor changes only upward, and only by the commit of the run
\*     that carries (to the carried cursor), the direct advance or the
\*     recovery.
\*   AuditCursorsNeverFall (action property): no step lowers the applied
\*     cursor or the carried cursor.
\*   AuditCarryTakesNothing (action property): a carry leaves the applied
\*     cursor alone, raises the carried cursor to at least its sequence, and
\*     makes its run the run that carries.
\*   AuditCommitClosesTheCarry (action property): the taking commit is the
\*     commit of the run that carries, closes the carry and leaves the
\*     applied cursor at or above the carried cursor.
\*   AuditOtherRunsCommitMovesNothing (action property): a commit of a run
\*     that does not carry moves no member.
\*   AuditCarrierChangesOnlyByItsArms (action property): the run that
\*     carries changes only by another run's carry or by its own commit.
\*   AuditOwedExactlyWhileAnEndIsCarriedAndNotTaken (invariant): the
\*     outstanding-carry question is always answered, by one arm; the owed
\*     arm answers exactly while the carried cursor is above the applied
\*     cursor, and then a run carries. So a registration is kept from the
\*     first carry of an end until a completed run's commit, the direct
\*     advance or the recovery has taken it, and no longer.
\*   AuditOutstandingAnswerMovesNothing (action property): neither
\*     outstanding-carry arm moves a member.
\*
\* AuditWitness* operators are reachability goals the runner checks as
\* expected violations, so the properties are not vacuous. The runner's
\* --mutants mode also checks that seeded model defects are refused: a commit
\* that takes for any run, a carry that lowers the carried cursor, a commit
\* that lowers the applied cursor, a commit that keeps the carry open, a
\* take-over that keeps the earlier carrier, swapped classification arms, a
\* same-run carry that answers for any run, swapped outstanding-carry arms
\* and an owed answer that takes the end.
\*
\* The TLC config is DERIVED from the generated ci.cfg on every run by
\* completion_carry_audit.sh. Run a deeper bound by hand with:
\*   specs/machines/meerkat_machine/completion_carry_audit.sh 10
EXTENDS model

CONSTANT AuditMaxSteps

VARIABLES
    audit_took,           \* the carrying run's commit raised the applied cursor
    audit_took_over,      \* a run's carry took over a carry no run had committed
    audit_other_commit,   \* a commit of another run found a carry open
    audit_advanced_past   \* the advance or the recovery passed the carried cursor while a run carried

auditVars == <<audit_took, audit_took_over, audit_other_commit, audit_advanced_past>>

AuditSession == "sessionid_1"
AuditRuns == {"runid_1", "runid_2"}
AuditSequences == 1..3
AuditPrefixLength == 2

AuditApplied == completion_agent_applied_cursor
AuditCarried == completion_agent_carried_cursor
AuditCarrier == completion_agent_carried_run
AuditMembers == <<completion_agent_applied_cursor, completion_agent_carried_cursor,
                  completion_agent_carried_run>>

AuditPrefix ==
    \/ model_step_count = 0 /\ Initialize
       /\ UNCHANGED auditVars
    \/ model_step_count = 1 /\ RegisterSessionIdle(AuditSession, None, {})
       /\ UNCHANGED auditVars

ClassifyCarried(r) ==
    \/ ClassifyAgentCompletionToldThroughCarriedByThisRunIdle(r)
    \/ ClassifyAgentCompletionToldThroughCarriedByThisRunAttached(r)
ClassifyNotCarried(r) ==
    \/ ClassifyAgentCompletionToldThroughNotCarriedByThisRunIdle(r)
    \/ ClassifyAgentCompletionToldThroughNotCarriedByThisRunAttached(r)
CarrySame(r, s) ==
    \/ CarryAgentCompletionCursorSameRunIdle(r, s)
    \/ CarryAgentCompletionCursorSameRunAttached(r, s)
CarryNew(r, s) ==
    \/ CarryAgentCompletionCursorNewRunIdle(r, s)
    \/ CarryAgentCompletionCursorNewRunAttached(r, s)
CommitCarried(r) ==
    \/ CommitAgentCarriedCompletionsCarriedIdle(r)
    \/ CommitAgentCarriedCompletionsCarriedAttached(r)
CommitNothing(r) ==
    \/ CommitAgentCarriedCompletionsNothingCarriedIdle(r)
    \/ CommitAgentCarriedCompletionsNothingCarriedAttached(r)
OutstandingOwed ==
    \/ ClassifyAgentCompletionCarryOutstandingOwedIdle
    \/ ClassifyAgentCompletionCarryOutstandingOwedAttached
OutstandingSettled ==
    \/ ClassifyAgentCompletionCarryOutstandingSettledIdle
    \/ ClassifyAgentCompletionCarryOutstandingSettledAttached
Advance(s) ==
    \/ AdvanceAgentCompletionCursorIdle(s)
    \/ AdvanceAgentCompletionCursorAttached(s)
Recover(s) ==
    \/ RecoverCompletionConsumerCursorsIdle(s, 0, 0)
    \/ RecoverCompletionConsumerCursorsAttached(s, 0, 0)

KeepHistory == UNCHANGED auditVars

AuditBody ==
    \/ EnsureSessionWithExecutorIdle(AuditSession) /\ KeepHistory
    \/ (\E r \in AuditRuns : ClassifyCarried(r) \/ ClassifyNotCarried(r)) /\ KeepHistory
    \/ (OutstandingOwed \/ OutstandingSettled) /\ KeepHistory
    \/ (\E r \in AuditRuns : \E s \in AuditSequences : CarrySame(r, s)) /\ KeepHistory
    \/ (\E r \in AuditRuns : \E s \in AuditSequences : CarryNew(r, s))
       /\ audit_took_over' = (audit_took_over
                                \/ (AuditCarrier # None /\ AuditApplied < AuditCarried))
       /\ UNCHANGED <<audit_took, audit_other_commit, audit_advanced_past>>
    \/ (\E r \in AuditRuns : CommitCarried(r))
       /\ audit_took' = (audit_took \/ AuditApplied < AuditCarried)
       /\ UNCHANGED <<audit_took_over, audit_other_commit, audit_advanced_past>>
    \/ (\E r \in AuditRuns : CommitNothing(r))
       /\ audit_other_commit' = (audit_other_commit \/ AuditCarrier # None)
       /\ UNCHANGED <<audit_took, audit_took_over, audit_advanced_past>>
    \/ (\E s \in AuditSequences : Advance(s) \/ Recover(s))
       /\ audit_advanced_past' = (audit_advanced_past
                                    \/ (AuditCarrier # None
                                        /\ completion_agent_applied_cursor' > AuditCarried))
       /\ UNCHANGED <<audit_took, audit_took_over, audit_other_commit>>

AuditNext ==
    \/ AuditPrefix
    \/ (model_step_count >= AuditPrefixLength /\ AuditBody)

AuditInit ==
    /\ Init
    /\ audit_took = FALSE
    /\ audit_took_over = FALSE
    /\ audit_other_commit = FALSE
    /\ audit_advanced_past = FALSE

AuditSpec == AuditInit /\ [][AuditNext]_<<vars, auditVars>>

AuditStateConstraint == model_step_count <= AuditMaxSteps

AuditServing == session_id = Some(AuditSession) /\ phase \in {"Idle", "Attached"}

\* Exactly one of two conditions holds.
ExactlyOneOf(a, b) == (a \/ b) /\ ~(a /\ b)

AuditOneArmAnswers ==
    AuditServing
        => \A r \in AuditRuns :
            /\ ExactlyOneOf(ENABLED ClassifyCarried(r), ENABLED ClassifyNotCarried(r))
            /\ ExactlyOneOf(ENABLED CommitCarried(r), ENABLED CommitNothing(r))
            /\ \A s \in AuditSequences :
                ExactlyOneOf(ENABLED CarrySame(r, s), ENABLED CarryNew(r, s))

\* Where a boundary of the run lists from, as the generated arms answer it:
\* the arm that is enabled, with the model's own reach of the two cursors.
AuditListsFrom(r) ==
    IF ENABLED ClassifyCarried(r)
    THEN agent_completion_told_reach(AuditApplied, AuditCarried)
    ELSE AuditApplied

AuditUntakenEndIsListedToEveryOtherRun ==
    AuditServing
        => \A r \in AuditRuns : (AuditCarrier # Some(r)) => AuditListsFrom(r) = AuditApplied

AuditCarrierListsEachEndOnce ==
    AuditServing
        => \A r \in AuditRuns :
            (AuditCarrier = Some(r))
                => (AuditListsFrom(r) >= AuditCarried /\ AuditListsFrom(r) >= AuditApplied)

AuditClassificationExact ==
    [][\A r \in AuditRuns :
         /\ ClassifyCarried(r) => (AuditCarrier = Some(r) /\ UNCHANGED AuditMembers)
         /\ ClassifyNotCarried(r) => (AuditCarrier # Some(r) /\ UNCHANGED AuditMembers)]_<<vars, auditVars>>

AuditAppliedRisesOnlyByTakeAdvanceOrRecovery ==
    [][(completion_agent_applied_cursor' # completion_agent_applied_cursor)
         => /\ completion_agent_applied_cursor' > completion_agent_applied_cursor
            /\ \/ \E r \in AuditRuns :
                    /\ CommitCarried(r)
                    /\ AuditCarrier = Some(r)
                    /\ completion_agent_applied_cursor' = AuditCarried
               \/ \E s \in AuditSequences :
                    /\ (Advance(s) \/ Recover(s))
                    /\ completion_agent_applied_cursor' = s]_<<vars, auditVars>>

AuditCursorsNeverFall ==
    [][/\ completion_agent_applied_cursor' >= completion_agent_applied_cursor
       /\ completion_agent_carried_cursor' >= completion_agent_carried_cursor]_<<vars, auditVars>>

AuditCarryTakesNothing ==
    [][\A r \in AuditRuns : \A s \in AuditSequences :
         (CarrySame(r, s) \/ CarryNew(r, s))
             => /\ completion_agent_applied_cursor' = completion_agent_applied_cursor
                /\ completion_agent_carried_cursor' >= s
                /\ completion_agent_carried_run' = Some(r)]_<<vars, auditVars>>

AuditCommitClosesTheCarry ==
    [][\A r \in AuditRuns :
         CommitCarried(r)
             => /\ AuditCarrier = Some(r)
                /\ completion_agent_carried_run' = None
                /\ completion_agent_applied_cursor' >= AuditCarried
                /\ completion_agent_carried_cursor' = AuditCarried]_<<vars, auditVars>>

AuditOtherRunsCommitMovesNothing ==
    [][\A r \in AuditRuns :
         CommitNothing(r) => (AuditCarrier # Some(r) /\ UNCHANGED AuditMembers)]_<<vars, auditVars>>

AuditCarrierChangesOnlyByItsArms ==
    [][(completion_agent_carried_run' # completion_agent_carried_run)
         => \/ \E r \in AuditRuns : \E s \in AuditSequences :
                 CarryNew(r, s) /\ completion_agent_carried_run' = Some(r)
            \/ \E r \in AuditRuns :
                 CommitCarried(r) /\ completion_agent_carried_run' = None]_<<vars, auditVars>>

AuditOwedExactlyWhileAnEndIsCarriedAndNotTaken ==
    AuditServing
        => /\ ExactlyOneOf(ENABLED OutstandingOwed, ENABLED OutstandingSettled)
           /\ (ENABLED OutstandingOwed) = (AuditApplied < AuditCarried)
           /\ (AuditApplied < AuditCarried) => AuditCarrier # None

AuditOutstandingAnswerMovesNothing ==
    [][(OutstandingOwed \/ OutstandingSettled) => UNCHANGED AuditMembers]_<<vars, auditVars>>

\* Reachability goals, each checked as an expected violation of its negation.
\* The run that carried committed, and the applied cursor rose to its carry.
AuditWitnessTook == audit_took /\ AuditCarrier = None /\ AuditApplied = AuditCarried
\* A run's carry took over a carry no run had committed.
AuditWitnessTookOver == audit_took_over
\* An end is told again: a run carries ends above the applied cursor, and the
\* other run lists from the applied cursor.
AuditWitnessToldAgain ==
    \E r \in AuditRuns :
        /\ AuditCarrier # None
        /\ AuditCarrier # Some(r)
        /\ AuditApplied < AuditCarried
        /\ AuditListsFrom(r) = AuditApplied
\* A commit of another run found a carry open, and moved nothing.
AuditWitnessOtherCommit == audit_other_commit /\ AuditCarrier # None
\* The advance or the recovery passed the carried cursor while a run carried:
\* that run lists from the applied cursor's value.
AuditWitnessAdvancedPast == audit_advanced_past
\* An end is owed: a run carried it and no completed run took it.
AuditWitnessOwed == AuditServing /\ ENABLED OutstandingOwed
\* An owed end was taken: after the carrying run's commit raised the applied
\* cursor the settled arm answers.
AuditWitnessOwedThenTaken == audit_took /\ AuditServing /\ ENABLED OutstandingSettled

NotAuditWitnessTook == ~AuditWitnessTook
NotAuditWitnessTookOver == ~AuditWitnessTookOver
NotAuditWitnessToldAgain == ~AuditWitnessToldAgain
NotAuditWitnessOtherCommit == ~AuditWitnessOtherCommit
NotAuditWitnessAdvancedPast == ~AuditWitnessAdvancedPast
NotAuditWitnessOwed == ~AuditWitnessOwed
NotAuditWitnessOwedThenTaken == ~AuditWitnessOwedThenTaken
====
