---- MODULE ManualHold ----
EXTENDS model

\* An explicit hold can be lifted even if a separate gate prevents work.
\* Ask the generated relation itself, so deleting the route is detectable.
\* The runner checks the prefix of vars before taking the remaining frame.
Reopen == Next /\ phase' = "Open"
Intact ==
    /\ revision' = revision + 1
    /\ model_step_count' = model_step_count + 1
    /\ UNCHANGED SubSeq(vars, 4, Len(vars))
CanResume == phase = "Blocked" => ENABLED (Reopen /\ Intact)
NoBypass ==
    phase = "Blocked" =>
        /\ ~ENABLED (Reopen /\ ~Intact)
        /\ ~ENABLED (Next /\ phase' = "InProgress")

Worker == [kind |-> "Agent", id |-> "beta"]
FirstClaim == ClaimOpen(revision, Worker, 0, Some(2), TRUE)
Take(t, joined) == ClaimOpen(revision, Worker, t, None, joined)
Fresh == CreateOpen(None, None, None, "SelfAttest", None, None, 0,
                    "RequireSuccess", "RequireSuccess", None, None)
Held(due, start, snooze, deps) ==
    CreateBlocked(due, start, snooze, "HostConfirmed", None, None, deps,
                  "RequireSuccess", "RequireSuccess", None, None)
HeldCases ==
    {<<None, None, None, 0>>, <<Some(2), None, None, 0>>,
     <<None, Some(2), None, 0>>, <<None, None, Some(2), 0>>,
     <<None, None, None, 1>>}
Direct(c) == Held(c[1], c[2], c[3], c[4])

\* Test each entrance independently. A vanished entrance must not turn
\* the conditional recovery checks into vacuous successes.
Entries ==
    /\ phase = "Absent" => (ENABLED Fresh /\ \A c \in HeldCases : ENABLED Direct(c))
    /\ (phase = "Open" /\ revision = 1) =>
           (ENABLED BlockOpen(revision) /\ ENABLED FirstClaim)
    /\ (phase = "InProgress" /\ revision = 2) => ENABLED BlockInProgress(revision)
    /\ (phase = "Blocked" /\ evidence_count = 0) =>
           ENABLED AddEvidenceBlocked(revision, "SelfAttest", None)

ClaimGates ==
    phase = "Open" =>
        /\ ~ENABLED Take(2, FALSE)
        /\ (ENABLED Take(0, TRUE)) =
           (unresolved_blocker_count = 0 /\ due_at_utc_ms = None /\
            not_before_utc_ms = None /\ snoozed_until_utc_ms = None)
        /\ (ENABLED Take(2, TRUE)) = (unresolved_blocker_count = 0)
        /\ (ENABLED (Next /\ phase' = "InProgress")) = (unresolved_blocker_count = 0)

\* In this scenario an operator always requests recovery, any independent
\* blocker completes, time advances to 2 and a worker requests a new claim.
\* No fairness is assumed of a real operator or a real dependency.
Finished == phase = "InProgress" /\ model_step_count >= 3 /\ claim_owner_key = Some(Worker)
Journey ==
    \/ /\ phase = "Absent" /\ (Fresh \/ \E c \in HeldCases : Direct(c))
    \/ /\ phase = "Open" /\ revision = 1 /\ (BlockOpen(revision) \/ FirstClaim)
    \/ /\ phase = "InProgress" /\ revision = 2 /\ BlockInProgress(revision)
    \/ /\ phase = "Blocked" /\ evidence_count = 0
       /\ AddEvidenceBlocked(revision, "SelfAttest", None)
    \/ /\ phase = "Blocked" /\ Reopen
    \/ /\ phase = "Open" /\ revision > 1 /\ unresolved_blocker_count > 0
       /\ RefreshEligibilityOpen(0)
    \/ /\ phase = "Open" /\ revision > 1 /\ Take(2, TRUE)
    \/ /\ Finished /\ UNCHANGED vars

\* Every step in the focused scenario must also be a generated step.
UsesGeneratedSteps == [][Next]_vars
RecoverySpec == Init /\ [][Journey]_vars /\ WF_vars(Journey)
EventuallyWorking == <>Finished
====
