---- MODULE exclusivity ----
EXTENDS model
\* Generated companion: preserve the original model and its audit actions.
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:ExpectCensus " \o IF ((BOOLEAN) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:BeginPass " \o IF (TRUE) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:FinishPass " \o IF (TRUE) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:DeclareRestored " \o IF (TRUE) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:RegisterHostHandle " \o IF (TRUE) THEN "eligible" ELSE "empty")

VARIABLE ambiguous_transition
exclusivity_vars == <<vars, ambiguous_transition>>
ExclusivityInit == Init /\ ambiguous_transition = FALSE

GuardEnabled_ExpectCensusOwed(owed) ==
    /\ phase = "Unrestored"
    /\ (owed = TRUE)
    /\ (census_complete = FALSE)

GuardEnabled_ExpectCensusOwedComplete(owed) ==
    /\ phase = "Unrestored"
    /\ (owed = TRUE)
    /\ (census_complete = TRUE)

GuardEnabled_ExpectCensusNotOwed(owed) ==
    /\ phase = "Unrestored"
    /\ (owed = FALSE)
    /\ (IF (census_complete = TRUE) THEN TRUE ELSE (host_inserted = FALSE))

GuardEnabled_ExpectCensusNotOwedHostInserts(owed) ==
    /\ phase = "Unrestored"
    /\ (owed = FALSE)
    /\ ((census_complete = FALSE) /\ (host_inserted = TRUE))

GuardEnabled_ExpectCensusAttempted ==
    /\ phase = "Attempted"

GuardEnabled_ExpectCensusRestored ==
    /\ phase = "Restored"

GuardEnabled_BeginPassFirst ==
    /\ phase = "Unrestored"
    /\ (census_owed = TRUE)

GuardEnabled_BeginPassNoCensusOwed ==
    /\ phase = "Unrestored"
    /\ (census_owed = FALSE)

GuardEnabled_BeginPassAgain ==
    /\ phase = "Attempted"

GuardEnabled_BeginPassRestored ==
    /\ phase = "Restored"

GuardEnabled_FinishPassCompletesCensus ==
    /\ phase = "Attempted"
    /\ (census_complete = FALSE)

GuardEnabled_FinishPassCensusComplete ==
    /\ phase = "Attempted"
    /\ (census_complete = TRUE)

GuardEnabled_FinishPassUnrestored ==
    /\ phase = "Unrestored"

GuardEnabled_FinishPassRestored ==
    /\ phase = "Restored"

GuardEnabled_DeclareRestoredUnrestored ==
    /\ phase = "Unrestored"
    /\ (census_complete = FALSE)

GuardEnabled_DeclareRestoredUnrestoredComplete ==
    /\ phase = "Unrestored"
    /\ (census_complete = TRUE)

GuardEnabled_DeclareRestoredAttempted ==
    /\ phase = "Attempted"
    /\ (census_complete = FALSE)

GuardEnabled_DeclareRestoredAttemptedComplete ==
    /\ phase = "Attempted"
    /\ (census_complete = TRUE)

GuardEnabled_DeclareRestoredRestored ==
    /\ phase = "Restored"

GuardEnabled_RegisterHostHandleUnrestored ==
    /\ phase = "Unrestored"
    /\ (census_complete = FALSE)

GuardEnabled_RegisterHostHandleUnrestoredComplete ==
    /\ phase = "Unrestored"
    /\ (census_complete = TRUE)

GuardEnabled_RegisterHostHandleAttempted ==
    /\ phase = "Attempted"
    /\ (census_complete = FALSE)

GuardEnabled_RegisterHostHandleAttemptedComplete ==
    /\ phase = "Attempted"
    /\ (census_complete = TRUE)

GuardEnabled_RegisterHostHandleRestored ==
    /\ phase = "Restored"

Checked_ExpectCensusOwed(owed) ==
    /\ GuardEnabled_ExpectCensusOwed(owed)
    /\ IF ((GuardEnabled_ExpectCensusOwedComplete(owed)) \/ (GuardEnabled_ExpectCensusNotOwed(owed)) \/ (GuardEnabled_ExpectCensusNotOwedHostInserts(owed)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ExpectCensusOwed(owed)
            /\ ambiguous_transition' = FALSE

Checked_ExpectCensusOwedComplete(owed) ==
    /\ GuardEnabled_ExpectCensusOwedComplete(owed)
    /\ IF ((GuardEnabled_ExpectCensusOwed(owed)) \/ (GuardEnabled_ExpectCensusNotOwed(owed)) \/ (GuardEnabled_ExpectCensusNotOwedHostInserts(owed)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ExpectCensusOwedComplete(owed)
            /\ ambiguous_transition' = FALSE

Checked_ExpectCensusNotOwed(owed) ==
    /\ GuardEnabled_ExpectCensusNotOwed(owed)
    /\ IF ((GuardEnabled_ExpectCensusOwed(owed)) \/ (GuardEnabled_ExpectCensusOwedComplete(owed)) \/ (GuardEnabled_ExpectCensusNotOwedHostInserts(owed)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ExpectCensusNotOwed(owed)
            /\ ambiguous_transition' = FALSE

Checked_ExpectCensusNotOwedHostInserts(owed) ==
    /\ GuardEnabled_ExpectCensusNotOwedHostInserts(owed)
    /\ IF ((GuardEnabled_ExpectCensusOwed(owed)) \/ (GuardEnabled_ExpectCensusOwedComplete(owed)) \/ (GuardEnabled_ExpectCensusNotOwed(owed)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ExpectCensusNotOwedHostInserts(owed)
            /\ ambiguous_transition' = FALSE

Checked_ExpectCensusAttempted(owed) ==
    /\ ExpectCensusAttempted(owed)
    /\ ambiguous_transition' = FALSE

Checked_ExpectCensusRestored(owed) ==
    /\ ExpectCensusRestored(owed)
    /\ ambiguous_transition' = FALSE

Checked_BeginPassFirst ==
    /\ GuardEnabled_BeginPassFirst
    /\ IF ((GuardEnabled_BeginPassNoCensusOwed))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ BeginPassFirst
            /\ ambiguous_transition' = FALSE

Checked_BeginPassNoCensusOwed ==
    /\ GuardEnabled_BeginPassNoCensusOwed
    /\ IF ((GuardEnabled_BeginPassFirst))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ BeginPassNoCensusOwed
            /\ ambiguous_transition' = FALSE

Checked_BeginPassAgain ==
    /\ BeginPassAgain
    /\ ambiguous_transition' = FALSE

Checked_BeginPassRestored ==
    /\ BeginPassRestored
    /\ ambiguous_transition' = FALSE

Checked_FinishPassCompletesCensus ==
    /\ GuardEnabled_FinishPassCompletesCensus
    /\ IF ((GuardEnabled_FinishPassCensusComplete))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ FinishPassCompletesCensus
            /\ ambiguous_transition' = FALSE

Checked_FinishPassCensusComplete ==
    /\ GuardEnabled_FinishPassCensusComplete
    /\ IF ((GuardEnabled_FinishPassCompletesCensus))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ FinishPassCensusComplete
            /\ ambiguous_transition' = FALSE

Checked_FinishPassUnrestored ==
    /\ FinishPassUnrestored
    /\ ambiguous_transition' = FALSE

Checked_FinishPassRestored ==
    /\ FinishPassRestored
    /\ ambiguous_transition' = FALSE

Checked_DeclareRestoredUnrestored ==
    /\ GuardEnabled_DeclareRestoredUnrestored
    /\ IF ((GuardEnabled_DeclareRestoredUnrestoredComplete))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ DeclareRestoredUnrestored
            /\ ambiguous_transition' = FALSE

Checked_DeclareRestoredUnrestoredComplete ==
    /\ GuardEnabled_DeclareRestoredUnrestoredComplete
    /\ IF ((GuardEnabled_DeclareRestoredUnrestored))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ DeclareRestoredUnrestoredComplete
            /\ ambiguous_transition' = FALSE

Checked_DeclareRestoredAttempted ==
    /\ GuardEnabled_DeclareRestoredAttempted
    /\ IF ((GuardEnabled_DeclareRestoredAttemptedComplete))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ DeclareRestoredAttempted
            /\ ambiguous_transition' = FALSE

Checked_DeclareRestoredAttemptedComplete ==
    /\ GuardEnabled_DeclareRestoredAttemptedComplete
    /\ IF ((GuardEnabled_DeclareRestoredAttempted))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ DeclareRestoredAttemptedComplete
            /\ ambiguous_transition' = FALSE

Checked_DeclareRestoredRestored ==
    /\ DeclareRestoredRestored
    /\ ambiguous_transition' = FALSE

Checked_RegisterHostHandleUnrestored ==
    /\ GuardEnabled_RegisterHostHandleUnrestored
    /\ IF ((GuardEnabled_RegisterHostHandleUnrestoredComplete))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RegisterHostHandleUnrestored
            /\ ambiguous_transition' = FALSE

Checked_RegisterHostHandleUnrestoredComplete ==
    /\ GuardEnabled_RegisterHostHandleUnrestoredComplete
    /\ IF ((GuardEnabled_RegisterHostHandleUnrestored))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RegisterHostHandleUnrestoredComplete
            /\ ambiguous_transition' = FALSE

Checked_RegisterHostHandleAttempted ==
    /\ GuardEnabled_RegisterHostHandleAttempted
    /\ IF ((GuardEnabled_RegisterHostHandleAttemptedComplete))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RegisterHostHandleAttempted
            /\ ambiguous_transition' = FALSE

Checked_RegisterHostHandleAttemptedComplete ==
    /\ GuardEnabled_RegisterHostHandleAttemptedComplete
    /\ IF ((GuardEnabled_RegisterHostHandleAttempted))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RegisterHostHandleAttemptedComplete
            /\ ambiguous_transition' = FALSE

Checked_RegisterHostHandleRestored ==
    /\ RegisterHostHandleRestored
    /\ ambiguous_transition' = FALSE

ExclusivityNext ==
    \/ Checked_ExpectCensusOwed(TRUE)
    \/ Checked_ExpectCensusOwedComplete(TRUE)
    \/ Checked_ExpectCensusNotOwed(FALSE)
    \/ Checked_ExpectCensusNotOwedHostInserts(FALSE)
    \/ (phase = "Attempted") /\ \E owed \in BOOLEAN : Checked_ExpectCensusAttempted(owed)
    \/ (phase = "Restored") /\ \E owed \in BOOLEAN : Checked_ExpectCensusRestored(owed)
    \/ Checked_BeginPassFirst
    \/ Checked_BeginPassNoCensusOwed
    \/ Checked_BeginPassAgain
    \/ Checked_BeginPassRestored
    \/ Checked_FinishPassCompletesCensus
    \/ Checked_FinishPassCensusComplete
    \/ Checked_FinishPassUnrestored
    \/ Checked_FinishPassRestored
    \/ Checked_DeclareRestoredUnrestored
    \/ Checked_DeclareRestoredUnrestoredComplete
    \/ Checked_DeclareRestoredAttempted
    \/ Checked_DeclareRestoredAttemptedComplete
    \/ Checked_DeclareRestoredRestored
    \/ Checked_RegisterHostHandleUnrestored
    \/ Checked_RegisterHostHandleUnrestoredComplete
    \/ Checked_RegisterHostHandleAttempted
    \/ Checked_RegisterHostHandleAttemptedComplete
    \/ Checked_RegisterHostHandleRestored

\* Every explored input is checked against its sibling guards.
NoAmbiguousTransition == ~ambiguous_transition

ExclusivitySpec == ExclusivityInit /\ [][ExclusivityNext]_exclusivity_vars
THEOREM ExclusivitySpec => []NoAmbiguousTransition
=============================================================================
