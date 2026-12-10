---- MODULE exclusivity ----
EXTENDS model
\* Generated companion: preserve the original model and its audit actions.
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:Bind " \o IF ((OptionWorkAdmissionDigestRefValues) # {} /\ (OptionWorkAdmissionKeyRefValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:ClassifyAdmissionReplay " \o IF ((WorkAdmissionDigestRefValues) # {} /\ (WorkAdmissionKeyRefValues) # {}) THEN "eligible" ELSE "empty")

VARIABLE ambiguous_transition
exclusivity_vars == <<vars, ambiguous_transition>>
ExclusivityInit == Init /\ ambiguous_transition = FALSE

GuardEnabled_BindKeyed(arg_admission_key, arg_request_digest) ==
    /\ phase = "Absent"
    /\ ((arg_admission_key # None) /\ (arg_request_digest # None))

GuardEnabled_BindUnkeyed(arg_admission_key, arg_request_digest) ==
    /\ phase = "Absent"
    /\ ((arg_admission_key = None) /\ (arg_request_digest = None))

GuardEnabled_ClassifyAdmissionReplayExactUnkeyed(requested_admission_key, requested_request_digest) ==
    /\ phase = "Unkeyed"
    /\ ((admission_key = Some(requested_admission_key)) /\ (request_digest = Some(requested_request_digest)))

GuardEnabled_ClassifyAdmissionReplayExactAdmitted(requested_admission_key, requested_request_digest) ==
    /\ phase = "Admitted"
    /\ ((admission_key = Some(requested_admission_key)) /\ (request_digest = Some(requested_request_digest)))

GuardEnabled_ClassifyAdmissionReplayConflictUnkeyed(requested_admission_key, requested_request_digest) ==
    /\ phase = "Unkeyed"
    /\ ((admission_key = Some(requested_admission_key)) /\ (request_digest # Some(requested_request_digest)))

GuardEnabled_ClassifyAdmissionReplayConflictAdmitted(requested_admission_key, requested_request_digest) ==
    /\ phase = "Admitted"
    /\ ((admission_key = Some(requested_admission_key)) /\ (request_digest # Some(requested_request_digest)))

GuardEnabled_ClassifyAdmissionReplayKeyMismatchAbsent(requested_admission_key) ==
    /\ phase = "Absent"
    /\ (admission_key # Some(requested_admission_key))

GuardEnabled_ClassifyAdmissionReplayKeyMismatchUnkeyed(requested_admission_key) ==
    /\ phase = "Unkeyed"
    /\ (admission_key # Some(requested_admission_key))

GuardEnabled_ClassifyAdmissionReplayKeyMismatchAdmitted(requested_admission_key) ==
    /\ phase = "Admitted"
    /\ (admission_key # Some(requested_admission_key))

Checked_BindKeyed(arg_admission_key, arg_request_digest) ==
    /\ GuardEnabled_BindKeyed(arg_admission_key, arg_request_digest)
    /\ IF ((GuardEnabled_BindUnkeyed(arg_admission_key, arg_request_digest)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ BindKeyed(arg_admission_key, arg_request_digest)
            /\ ambiguous_transition' = FALSE

Checked_BindUnkeyed(arg_admission_key, arg_request_digest) ==
    /\ GuardEnabled_BindUnkeyed(arg_admission_key, arg_request_digest)
    /\ IF ((GuardEnabled_BindKeyed(arg_admission_key, arg_request_digest)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ BindUnkeyed(arg_admission_key, arg_request_digest)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyAdmissionReplayExactUnkeyed(requested_admission_key, requested_request_digest) ==
    /\ GuardEnabled_ClassifyAdmissionReplayExactUnkeyed(requested_admission_key, requested_request_digest)
    /\ IF ((GuardEnabled_ClassifyAdmissionReplayConflictUnkeyed(requested_admission_key, requested_request_digest)) \/ (GuardEnabled_ClassifyAdmissionReplayKeyMismatchUnkeyed(requested_admission_key)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyAdmissionReplayExactUnkeyed(requested_admission_key, requested_request_digest)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyAdmissionReplayExactAdmitted(requested_admission_key, requested_request_digest) ==
    /\ GuardEnabled_ClassifyAdmissionReplayExactAdmitted(requested_admission_key, requested_request_digest)
    /\ IF ((GuardEnabled_ClassifyAdmissionReplayConflictAdmitted(requested_admission_key, requested_request_digest)) \/ (GuardEnabled_ClassifyAdmissionReplayKeyMismatchAdmitted(requested_admission_key)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyAdmissionReplayExactAdmitted(requested_admission_key, requested_request_digest)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyAdmissionReplayConflictUnkeyed(requested_admission_key, requested_request_digest) ==
    /\ GuardEnabled_ClassifyAdmissionReplayConflictUnkeyed(requested_admission_key, requested_request_digest)
    /\ IF ((GuardEnabled_ClassifyAdmissionReplayExactUnkeyed(requested_admission_key, requested_request_digest)) \/ (GuardEnabled_ClassifyAdmissionReplayKeyMismatchUnkeyed(requested_admission_key)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyAdmissionReplayConflictUnkeyed(requested_admission_key, requested_request_digest)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyAdmissionReplayConflictAdmitted(requested_admission_key, requested_request_digest) ==
    /\ GuardEnabled_ClassifyAdmissionReplayConflictAdmitted(requested_admission_key, requested_request_digest)
    /\ IF ((GuardEnabled_ClassifyAdmissionReplayExactAdmitted(requested_admission_key, requested_request_digest)) \/ (GuardEnabled_ClassifyAdmissionReplayKeyMismatchAdmitted(requested_admission_key)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyAdmissionReplayConflictAdmitted(requested_admission_key, requested_request_digest)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyAdmissionReplayKeyMismatchAbsent(requested_admission_key, requested_request_digest) ==
    /\ ClassifyAdmissionReplayKeyMismatchAbsent(requested_admission_key, requested_request_digest)
    /\ ambiguous_transition' = FALSE

Checked_ClassifyAdmissionReplayKeyMismatchUnkeyed(requested_admission_key, requested_request_digest) ==
    /\ GuardEnabled_ClassifyAdmissionReplayKeyMismatchUnkeyed(requested_admission_key)
    /\ IF ((GuardEnabled_ClassifyAdmissionReplayExactUnkeyed(requested_admission_key, requested_request_digest)) \/ (GuardEnabled_ClassifyAdmissionReplayConflictUnkeyed(requested_admission_key, requested_request_digest)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyAdmissionReplayKeyMismatchUnkeyed(requested_admission_key, requested_request_digest)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyAdmissionReplayKeyMismatchAdmitted(requested_admission_key, requested_request_digest) ==
    /\ GuardEnabled_ClassifyAdmissionReplayKeyMismatchAdmitted(requested_admission_key)
    /\ IF ((GuardEnabled_ClassifyAdmissionReplayExactAdmitted(requested_admission_key, requested_request_digest)) \/ (GuardEnabled_ClassifyAdmissionReplayConflictAdmitted(requested_admission_key, requested_request_digest)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyAdmissionReplayKeyMismatchAdmitted(requested_admission_key, requested_request_digest)
            /\ ambiguous_transition' = FALSE

ExclusivityNext ==
    \/ (phase = "Absent") /\ \E arg_admission_key \in OptionWorkAdmissionKeyRefValues : \E arg_request_digest \in OptionWorkAdmissionDigestRefValues : Checked_BindKeyed(arg_admission_key, arg_request_digest)
    \/ (phase = "Absent") /\ \E arg_admission_key \in OptionWorkAdmissionKeyRefValues : \E arg_request_digest \in OptionWorkAdmissionDigestRefValues : Checked_BindUnkeyed(arg_admission_key, arg_request_digest)
    \/ (phase = "Unkeyed") /\ \E requested_admission_key \in WorkAdmissionKeyRefValues : \E requested_request_digest \in WorkAdmissionDigestRefValues : Checked_ClassifyAdmissionReplayExactUnkeyed(requested_admission_key, requested_request_digest)
    \/ (phase = "Admitted") /\ \E requested_admission_key \in WorkAdmissionKeyRefValues : \E requested_request_digest \in WorkAdmissionDigestRefValues : Checked_ClassifyAdmissionReplayExactAdmitted(requested_admission_key, requested_request_digest)
    \/ (phase = "Unkeyed") /\ \E requested_admission_key \in WorkAdmissionKeyRefValues : \E requested_request_digest \in WorkAdmissionDigestRefValues : Checked_ClassifyAdmissionReplayConflictUnkeyed(requested_admission_key, requested_request_digest)
    \/ (phase = "Admitted") /\ \E requested_admission_key \in WorkAdmissionKeyRefValues : \E requested_request_digest \in WorkAdmissionDigestRefValues : Checked_ClassifyAdmissionReplayConflictAdmitted(requested_admission_key, requested_request_digest)
    \/ (phase = "Absent") /\ \E requested_admission_key \in WorkAdmissionKeyRefValues : \E requested_request_digest \in WorkAdmissionDigestRefValues : Checked_ClassifyAdmissionReplayKeyMismatchAbsent(requested_admission_key, requested_request_digest)
    \/ (phase = "Unkeyed") /\ \E requested_admission_key \in WorkAdmissionKeyRefValues : \E requested_request_digest \in WorkAdmissionDigestRefValues : Checked_ClassifyAdmissionReplayKeyMismatchUnkeyed(requested_admission_key, requested_request_digest)
    \/ (phase = "Admitted") /\ \E requested_admission_key \in WorkAdmissionKeyRefValues : \E requested_request_digest \in WorkAdmissionDigestRefValues : Checked_ClassifyAdmissionReplayKeyMismatchAdmitted(requested_admission_key, requested_request_digest)

\* Every explored input is checked against its sibling guards.
NoAmbiguousTransition == ~ambiguous_transition

ExclusivitySpec == ExclusivityInit /\ [][ExclusivityNext]_exclusivity_vars
THEOREM ExclusivitySpec => []NoAmbiguousTransition
=============================================================================
