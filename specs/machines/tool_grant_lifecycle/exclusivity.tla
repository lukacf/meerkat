---- MODULE exclusivity ----
EXTENDS model
\* Generated companion: preserve the original model and its audit actions.
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:Issue " \o IF ((0..2) # {} /\ (OptionToolGrantRunIdValues) # {} /\ (StringValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:Expire " \o IF ((0..2) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:Revoke " \o IF ((0..2) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:AdmitUse " \o IF ((0..2) # {} /\ (OptionToolGrantRunIdValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:EndRun " \o IF ((0..2) # {} /\ (ToolGrantRunIdValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:EndWithSubject " \o IF ((0..2) # {}) THEN "eligible" ELSE "empty")

VARIABLE ambiguous_transition
exclusivity_vars == <<vars, ambiguous_transition>>
ExclusivityInit == Init /\ ambiguous_transition = FALSE

GuardEnabled_Issue(arg_grant_id, now_ms, arg_expires_at_ms, max_lifetime_ms) ==
    /\ phase = "Unissued"
    /\ (arg_grant_id # "")
    /\ (now_ms < arg_expires_at_ms)
    /\ ((arg_expires_at_ms - now_ms) <= max_lifetime_ms)

GuardEnabled_IssueRefusedWindow(now_ms, arg_expires_at_ms, max_lifetime_ms) ==
    /\ phase = "Unissued"
    /\ (IF (arg_expires_at_ms <= now_ms) THEN TRUE ELSE ((arg_expires_at_ms - now_ms) > max_lifetime_ms))

GuardEnabled_IssueRefusedIssuedActive ==
    /\ phase = "Active"

GuardEnabled_IssueRefusedIssuedExpired ==
    /\ phase = "Expired"

GuardEnabled_IssueRefusedIssuedRevoked ==
    /\ phase = "Revoked"

GuardEnabled_ExpireDue(now_ms) ==
    /\ phase = "Active"
    /\ (expires_at_ms <= now_ms)

GuardEnabled_ExpireNotDue(now_ms) ==
    /\ phase = "Active"
    /\ (now_ms < expires_at_ms)

GuardEnabled_ExpireSettledExpired ==
    /\ phase = "Expired"

GuardEnabled_ExpireSettledRevoked ==
    /\ phase = "Revoked"

GuardEnabled_RevokeActive(now_ms) ==
    /\ phase = "Active"
    /\ (now_ms < expires_at_ms)

GuardEnabled_RevokeAfterDeadline(now_ms) ==
    /\ phase = "Active"
    /\ (expires_at_ms <= now_ms)

GuardEnabled_RevokeSettledExpired ==
    /\ phase = "Expired"

GuardEnabled_RevokeSettledRevoked ==
    /\ phase = "Revoked"

GuardEnabled_EndWithSubjectActive(now_ms) ==
    /\ phase = "Active"
    /\ (now_ms < expires_at_ms)

GuardEnabled_EndWithSubjectAfterDeadline(now_ms) ==
    /\ phase = "Active"
    /\ (expires_at_ms <= now_ms)

GuardEnabled_EndWithSubjectSettledExpired ==
    /\ phase = "Expired"

GuardEnabled_EndWithSubjectSettledRevoked ==
    /\ phase = "Revoked"

GuardEnabled_AdmitLive(now_ms, run_id) ==
    /\ phase = "Active"
    /\ (now_ms < expires_at_ms)
    /\ (IF (run_scope = None) THEN TRUE ELSE ((run_id # None) /\ (run_scope = run_id)))

GuardEnabled_AdmitDue(now_ms) ==
    /\ phase = "Active"
    /\ (expires_at_ms <= now_ms)

GuardEnabled_AdmitEndedExpired ==
    /\ phase = "Expired"

GuardEnabled_AdmitEndedRevoked ==
    /\ phase = "Revoked"
    /\ (end_reason = Some("Revoked"))

GuardEnabled_AdmitEndedRunEnded ==
    /\ phase = "RunEnded"

GuardEnabled_AdmitOtherRun(now_ms, run_id) ==
    /\ phase = "Active"
    /\ (now_ms < expires_at_ms)
    /\ ((run_scope # None) /\ (run_id # None) /\ (run_scope # run_id))

GuardEnabled_AdmitOutsideRun(now_ms, run_id) ==
    /\ phase = "Active"
    /\ (now_ms < expires_at_ms)
    /\ ((run_scope # None) /\ (run_id = None))

GuardEnabled_EndRunMatching(run_id, now_ms) ==
    /\ phase = "Active"
    /\ (now_ms < expires_at_ms)
    /\ (run_scope = Some(run_id))

GuardEnabled_EndRunAfterDeadline(run_id, now_ms) ==
    /\ phase = "Active"
    /\ (expires_at_ms <= now_ms)
    /\ (run_scope = Some(run_id))

GuardEnabled_EndRunOther(run_id) ==
    /\ phase = "Active"
    /\ (run_scope # Some(run_id))

GuardEnabled_EndRunSettledExpired ==
    /\ phase = "Expired"

GuardEnabled_EndRunSettledRevoked ==
    /\ phase = "Revoked"

GuardEnabled_EndRunSettledRunEnded ==
    /\ phase = "RunEnded"

GuardEnabled_IssueRefusedIssuedRunEnded ==
    /\ phase = "RunEnded"

GuardEnabled_ExpireSettledRunEnded ==
    /\ phase = "RunEnded"

GuardEnabled_RevokeSettledRunEnded ==
    /\ phase = "RunEnded"

GuardEnabled_AdmitEndedWithSubject ==
    /\ phase = "Revoked"
    /\ (end_reason = Some("SubjectEnded"))

GuardEnabled_EndWithSubjectSettledRunEnded ==
    /\ phase = "RunEnded"

Checked_Issue(arg_grant_id, now_ms, arg_expires_at_ms, max_lifetime_ms, arg_run_scope) ==
    /\ GuardEnabled_Issue(arg_grant_id, now_ms, arg_expires_at_ms, max_lifetime_ms)
    /\ IF ((GuardEnabled_IssueRefusedWindow(now_ms, arg_expires_at_ms, max_lifetime_ms)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ Issue(arg_grant_id, now_ms, arg_expires_at_ms, max_lifetime_ms, arg_run_scope)
            /\ ambiguous_transition' = FALSE

Checked_IssueRefusedWindow(arg_grant_id, now_ms, arg_expires_at_ms, max_lifetime_ms, arg_run_scope) ==
    /\ GuardEnabled_IssueRefusedWindow(now_ms, arg_expires_at_ms, max_lifetime_ms)
    /\ IF ((GuardEnabled_Issue(arg_grant_id, now_ms, arg_expires_at_ms, max_lifetime_ms)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ IssueRefusedWindow(arg_grant_id, now_ms, arg_expires_at_ms, max_lifetime_ms, arg_run_scope)
            /\ ambiguous_transition' = FALSE

Checked_IssueRefusedIssuedActive(arg_grant_id, now_ms, arg_expires_at_ms, max_lifetime_ms, arg_run_scope) ==
    /\ IssueRefusedIssuedActive(arg_grant_id, now_ms, arg_expires_at_ms, max_lifetime_ms, arg_run_scope)
    /\ ambiguous_transition' = FALSE

Checked_IssueRefusedIssuedExpired(arg_grant_id, now_ms, arg_expires_at_ms, max_lifetime_ms, arg_run_scope) ==
    /\ IssueRefusedIssuedExpired(arg_grant_id, now_ms, arg_expires_at_ms, max_lifetime_ms, arg_run_scope)
    /\ ambiguous_transition' = FALSE

Checked_IssueRefusedIssuedRevoked(arg_grant_id, now_ms, arg_expires_at_ms, max_lifetime_ms, arg_run_scope) ==
    /\ IssueRefusedIssuedRevoked(arg_grant_id, now_ms, arg_expires_at_ms, max_lifetime_ms, arg_run_scope)
    /\ ambiguous_transition' = FALSE

Checked_ExpireDue(now_ms) ==
    /\ GuardEnabled_ExpireDue(now_ms)
    /\ IF ((GuardEnabled_ExpireNotDue(now_ms)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ExpireDue(now_ms)
            /\ ambiguous_transition' = FALSE

Checked_ExpireNotDue(now_ms) ==
    /\ GuardEnabled_ExpireNotDue(now_ms)
    /\ IF ((GuardEnabled_ExpireDue(now_ms)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ExpireNotDue(now_ms)
            /\ ambiguous_transition' = FALSE

Checked_ExpireSettledExpired(now_ms) ==
    /\ ExpireSettledExpired(now_ms)
    /\ ambiguous_transition' = FALSE

Checked_ExpireSettledRevoked(now_ms) ==
    /\ ExpireSettledRevoked(now_ms)
    /\ ambiguous_transition' = FALSE

Checked_RevokeActive(now_ms) ==
    /\ GuardEnabled_RevokeActive(now_ms)
    /\ IF ((GuardEnabled_RevokeAfterDeadline(now_ms)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RevokeActive(now_ms)
            /\ ambiguous_transition' = FALSE

Checked_RevokeAfterDeadline(now_ms) ==
    /\ GuardEnabled_RevokeAfterDeadline(now_ms)
    /\ IF ((GuardEnabled_RevokeActive(now_ms)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RevokeAfterDeadline(now_ms)
            /\ ambiguous_transition' = FALSE

Checked_RevokeSettledExpired(now_ms) ==
    /\ RevokeSettledExpired(now_ms)
    /\ ambiguous_transition' = FALSE

Checked_RevokeSettledRevoked(now_ms) ==
    /\ RevokeSettledRevoked(now_ms)
    /\ ambiguous_transition' = FALSE

Checked_EndWithSubjectActive(now_ms) ==
    /\ GuardEnabled_EndWithSubjectActive(now_ms)
    /\ IF ((GuardEnabled_EndWithSubjectAfterDeadline(now_ms)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ EndWithSubjectActive(now_ms)
            /\ ambiguous_transition' = FALSE

Checked_EndWithSubjectAfterDeadline(now_ms) ==
    /\ GuardEnabled_EndWithSubjectAfterDeadline(now_ms)
    /\ IF ((GuardEnabled_EndWithSubjectActive(now_ms)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ EndWithSubjectAfterDeadline(now_ms)
            /\ ambiguous_transition' = FALSE

Checked_EndWithSubjectSettledExpired(now_ms) ==
    /\ EndWithSubjectSettledExpired(now_ms)
    /\ ambiguous_transition' = FALSE

Checked_EndWithSubjectSettledRevoked(now_ms) ==
    /\ EndWithSubjectSettledRevoked(now_ms)
    /\ ambiguous_transition' = FALSE

Checked_AdmitLive(now_ms, run_id) ==
    /\ GuardEnabled_AdmitLive(now_ms, run_id)
    /\ IF ((GuardEnabled_AdmitDue(now_ms)) \/ (GuardEnabled_AdmitOtherRun(now_ms, run_id)) \/ (GuardEnabled_AdmitOutsideRun(now_ms, run_id)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ AdmitLive(now_ms, run_id)
            /\ ambiguous_transition' = FALSE

Checked_AdmitDue(now_ms, run_id) ==
    /\ GuardEnabled_AdmitDue(now_ms)
    /\ IF ((GuardEnabled_AdmitLive(now_ms, run_id)) \/ (GuardEnabled_AdmitOtherRun(now_ms, run_id)) \/ (GuardEnabled_AdmitOutsideRun(now_ms, run_id)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ AdmitDue(now_ms, run_id)
            /\ ambiguous_transition' = FALSE

Checked_AdmitEndedExpired(now_ms, run_id) ==
    /\ AdmitEndedExpired(now_ms, run_id)
    /\ ambiguous_transition' = FALSE

Checked_AdmitEndedRevoked(now_ms, run_id) ==
    /\ GuardEnabled_AdmitEndedRevoked
    /\ IF ((GuardEnabled_AdmitEndedWithSubject))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ AdmitEndedRevoked(now_ms, run_id)
            /\ ambiguous_transition' = FALSE

Checked_AdmitEndedRunEnded(now_ms, run_id) ==
    /\ AdmitEndedRunEnded(now_ms, run_id)
    /\ ambiguous_transition' = FALSE

Checked_AdmitOtherRun(now_ms, run_id) ==
    /\ GuardEnabled_AdmitOtherRun(now_ms, run_id)
    /\ IF ((GuardEnabled_AdmitLive(now_ms, run_id)) \/ (GuardEnabled_AdmitDue(now_ms)) \/ (GuardEnabled_AdmitOutsideRun(now_ms, run_id)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ AdmitOtherRun(now_ms, run_id)
            /\ ambiguous_transition' = FALSE

Checked_AdmitOutsideRun(now_ms, run_id) ==
    /\ GuardEnabled_AdmitOutsideRun(now_ms, run_id)
    /\ IF ((GuardEnabled_AdmitLive(now_ms, run_id)) \/ (GuardEnabled_AdmitDue(now_ms)) \/ (GuardEnabled_AdmitOtherRun(now_ms, run_id)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ AdmitOutsideRun(now_ms, run_id)
            /\ ambiguous_transition' = FALSE

Checked_EndRunMatching(run_id, now_ms) ==
    /\ GuardEnabled_EndRunMatching(run_id, now_ms)
    /\ IF ((GuardEnabled_EndRunAfterDeadline(run_id, now_ms)) \/ (GuardEnabled_EndRunOther(run_id)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ EndRunMatching(run_id, now_ms)
            /\ ambiguous_transition' = FALSE

Checked_EndRunAfterDeadline(run_id, now_ms) ==
    /\ GuardEnabled_EndRunAfterDeadline(run_id, now_ms)
    /\ IF ((GuardEnabled_EndRunMatching(run_id, now_ms)) \/ (GuardEnabled_EndRunOther(run_id)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ EndRunAfterDeadline(run_id, now_ms)
            /\ ambiguous_transition' = FALSE

Checked_EndRunOther(run_id, now_ms) ==
    /\ GuardEnabled_EndRunOther(run_id)
    /\ IF ((GuardEnabled_EndRunMatching(run_id, now_ms)) \/ (GuardEnabled_EndRunAfterDeadline(run_id, now_ms)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ EndRunOther(run_id, now_ms)
            /\ ambiguous_transition' = FALSE

Checked_EndRunSettledExpired(run_id, now_ms) ==
    /\ EndRunSettledExpired(run_id, now_ms)
    /\ ambiguous_transition' = FALSE

Checked_EndRunSettledRevoked(run_id, now_ms) ==
    /\ EndRunSettledRevoked(run_id, now_ms)
    /\ ambiguous_transition' = FALSE

Checked_EndRunSettledRunEnded(run_id, now_ms) ==
    /\ EndRunSettledRunEnded(run_id, now_ms)
    /\ ambiguous_transition' = FALSE

Checked_IssueRefusedIssuedRunEnded(arg_grant_id, now_ms, arg_expires_at_ms, max_lifetime_ms, arg_run_scope) ==
    /\ IssueRefusedIssuedRunEnded(arg_grant_id, now_ms, arg_expires_at_ms, max_lifetime_ms, arg_run_scope)
    /\ ambiguous_transition' = FALSE

Checked_ExpireSettledRunEnded(now_ms) ==
    /\ ExpireSettledRunEnded(now_ms)
    /\ ambiguous_transition' = FALSE

Checked_RevokeSettledRunEnded(now_ms) ==
    /\ RevokeSettledRunEnded(now_ms)
    /\ ambiguous_transition' = FALSE

Checked_AdmitEndedWithSubject(now_ms, run_id) ==
    /\ GuardEnabled_AdmitEndedWithSubject
    /\ IF ((GuardEnabled_AdmitEndedRevoked))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ AdmitEndedWithSubject(now_ms, run_id)
            /\ ambiguous_transition' = FALSE

Checked_EndWithSubjectSettledRunEnded(now_ms) ==
    /\ EndWithSubjectSettledRunEnded(now_ms)
    /\ ambiguous_transition' = FALSE

ExclusivityTerminalStutter == TerminalStutter /\ UNCHANGED ambiguous_transition

ExclusivityNext ==
    \/ (phase = "Unissued") /\ \E arg_grant_id \in StringValues : \E now_ms \in 0..2 : \E arg_expires_at_ms \in 0..2 : \E max_lifetime_ms \in 0..2 : \E arg_run_scope \in OptionToolGrantRunIdValues : Checked_Issue(arg_grant_id, now_ms, arg_expires_at_ms, max_lifetime_ms, arg_run_scope)
    \/ (phase = "Unissued") /\ \E arg_grant_id \in StringValues : \E now_ms \in 0..2 : \E arg_expires_at_ms \in 0..2 : \E max_lifetime_ms \in 0..2 : \E arg_run_scope \in OptionToolGrantRunIdValues : Checked_IssueRefusedWindow(arg_grant_id, now_ms, arg_expires_at_ms, max_lifetime_ms, arg_run_scope)
    \/ (phase = "Active") /\ \E arg_grant_id \in StringValues : \E now_ms \in 0..2 : \E arg_expires_at_ms \in 0..2 : \E max_lifetime_ms \in 0..2 : \E arg_run_scope \in OptionToolGrantRunIdValues : Checked_IssueRefusedIssuedActive(arg_grant_id, now_ms, arg_expires_at_ms, max_lifetime_ms, arg_run_scope)
    \/ (phase = "Expired") /\ \E arg_grant_id \in StringValues : \E now_ms \in 0..2 : \E arg_expires_at_ms \in 0..2 : \E max_lifetime_ms \in 0..2 : \E arg_run_scope \in OptionToolGrantRunIdValues : Checked_IssueRefusedIssuedExpired(arg_grant_id, now_ms, arg_expires_at_ms, max_lifetime_ms, arg_run_scope)
    \/ (phase = "Revoked") /\ \E arg_grant_id \in StringValues : \E now_ms \in 0..2 : \E arg_expires_at_ms \in 0..2 : \E max_lifetime_ms \in 0..2 : \E arg_run_scope \in OptionToolGrantRunIdValues : Checked_IssueRefusedIssuedRevoked(arg_grant_id, now_ms, arg_expires_at_ms, max_lifetime_ms, arg_run_scope)
    \/ (phase = "Active") /\ \E now_ms \in 0..2 : Checked_ExpireDue(now_ms)
    \/ (phase = "Active") /\ \E now_ms \in 0..2 : Checked_ExpireNotDue(now_ms)
    \/ (phase = "Expired") /\ \E now_ms \in 0..2 : Checked_ExpireSettledExpired(now_ms)
    \/ (phase = "Revoked") /\ \E now_ms \in 0..2 : Checked_ExpireSettledRevoked(now_ms)
    \/ (phase = "Active") /\ \E now_ms \in 0..2 : Checked_RevokeActive(now_ms)
    \/ (phase = "Active") /\ \E now_ms \in 0..2 : Checked_RevokeAfterDeadline(now_ms)
    \/ (phase = "Expired") /\ \E now_ms \in 0..2 : Checked_RevokeSettledExpired(now_ms)
    \/ (phase = "Revoked") /\ \E now_ms \in 0..2 : Checked_RevokeSettledRevoked(now_ms)
    \/ (phase = "Active") /\ \E now_ms \in 0..2 : Checked_EndWithSubjectActive(now_ms)
    \/ (phase = "Active") /\ \E now_ms \in 0..2 : Checked_EndWithSubjectAfterDeadline(now_ms)
    \/ (phase = "Expired") /\ \E now_ms \in 0..2 : Checked_EndWithSubjectSettledExpired(now_ms)
    \/ (phase = "Revoked") /\ \E now_ms \in 0..2 : Checked_EndWithSubjectSettledRevoked(now_ms)
    \/ (phase = "Active") /\ \E now_ms \in 0..2 : \E run_id \in OptionToolGrantRunIdValues : Checked_AdmitLive(now_ms, run_id)
    \/ (phase = "Active") /\ \E now_ms \in 0..2 : \E run_id \in OptionToolGrantRunIdValues : Checked_AdmitDue(now_ms, run_id)
    \/ (phase = "Expired") /\ \E now_ms \in 0..2 : \E run_id \in OptionToolGrantRunIdValues : Checked_AdmitEndedExpired(now_ms, run_id)
    \/ (phase = "Revoked") /\ \E now_ms \in 0..2 : \E run_id \in OptionToolGrantRunIdValues : Checked_AdmitEndedRevoked(now_ms, run_id)
    \/ (phase = "RunEnded") /\ \E now_ms \in 0..2 : \E run_id \in OptionToolGrantRunIdValues : Checked_AdmitEndedRunEnded(now_ms, run_id)
    \/ (phase = "Active") /\ \E now_ms \in 0..2 : \E run_id \in OptionToolGrantRunIdValues : Checked_AdmitOtherRun(now_ms, run_id)
    \/ (phase = "Active") /\ \E now_ms \in 0..2 : \E run_id \in OptionToolGrantRunIdValues : Checked_AdmitOutsideRun(now_ms, run_id)
    \/ (phase = "Active") /\ \E run_id \in ToolGrantRunIdValues : \E now_ms \in 0..2 : Checked_EndRunMatching(run_id, now_ms)
    \/ (phase = "Active") /\ \E run_id \in ToolGrantRunIdValues : \E now_ms \in 0..2 : Checked_EndRunAfterDeadline(run_id, now_ms)
    \/ (phase = "Active") /\ \E run_id \in ToolGrantRunIdValues : \E now_ms \in 0..2 : Checked_EndRunOther(run_id, now_ms)
    \/ (phase = "Expired") /\ \E run_id \in ToolGrantRunIdValues : \E now_ms \in 0..2 : Checked_EndRunSettledExpired(run_id, now_ms)
    \/ (phase = "Revoked") /\ \E run_id \in ToolGrantRunIdValues : \E now_ms \in 0..2 : Checked_EndRunSettledRevoked(run_id, now_ms)
    \/ (phase = "RunEnded") /\ \E run_id \in ToolGrantRunIdValues : \E now_ms \in 0..2 : Checked_EndRunSettledRunEnded(run_id, now_ms)
    \/ (phase = "RunEnded") /\ \E arg_grant_id \in StringValues : \E now_ms \in 0..2 : \E arg_expires_at_ms \in 0..2 : \E max_lifetime_ms \in 0..2 : \E arg_run_scope \in OptionToolGrantRunIdValues : Checked_IssueRefusedIssuedRunEnded(arg_grant_id, now_ms, arg_expires_at_ms, max_lifetime_ms, arg_run_scope)
    \/ (phase = "RunEnded") /\ \E now_ms \in 0..2 : Checked_ExpireSettledRunEnded(now_ms)
    \/ (phase = "RunEnded") /\ \E now_ms \in 0..2 : Checked_RevokeSettledRunEnded(now_ms)
    \/ (phase = "Revoked") /\ \E now_ms \in 0..2 : \E run_id \in OptionToolGrantRunIdValues : Checked_AdmitEndedWithSubject(now_ms, run_id)
    \/ (phase = "RunEnded") /\ \E now_ms \in 0..2 : Checked_EndWithSubjectSettledRunEnded(now_ms)
    \/ ExclusivityTerminalStutter

\* Every explored input is checked against its sibling guards.
NoAmbiguousTransition == ~ambiguous_transition

ExclusivitySpec == ExclusivityInit /\ [][ExclusivityNext]_exclusivity_vars
THEOREM ExclusivitySpec => []NoAmbiguousTransition
=============================================================================
