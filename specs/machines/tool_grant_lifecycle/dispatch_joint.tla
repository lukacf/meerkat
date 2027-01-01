---- MODULE dispatch_joint ----
\* One generated MeerkatMachine session, two successive runs, one pending
\* monitor_start dispatch, and two generated ToolGrantLifecycle machines.
\* A is the bound shell grant, B the called name's grant. In the family
\* layout A alone covers both names. A and B each issue at most once,
\* window-only or scoped to the then current run. Time advances from 1
\* to the exclusive deadline 2. The two subjects can change independently.
\*
\* The build and first turn use generated setup transitions. From the first
\* tool call onward grant writes, row reads, time, cancellation, replacement
\* and commit race. No symmetry reduction, fairness or depth cutoff.
\* Each listing is atomic. Versions are full owner rows without the model
\* step counter. Rows never revert. Rechecking the earlier subject proves
\* coexistence at the last listing. Later changes to the last subject do
\* not undo that snapshot. Commit checks the run and clock after the reads.
\* The two fixed subjects stay alive. A refusal writes an observed end
\* only on unchanged rows. This omits I/O errors and conflict retries.
EXTENDS model
CONSTANTS ToolGrantEndReasonValues, ToolGrantIssueRefusalValues,
          ToolGrantRunIdValues, ToolGrantUseRefusalValues, Defect

VARIABLES aPhase, aSteps, aId, aStart, aExpiry, aEnd, aReason, aRun,
          bPhase, bSteps, bId, bStart, bExpiry, bEnd, bReason, bRun
A == INSTANCE GrantLifecycle WITH phase <- aPhase, model_step_count <- aSteps,
     grant_id <- aId, issued_at_ms <- aStart, expires_at_ms <- aExpiry,
     ended_at_ms <- aEnd, end_reason <- aReason, run_scope <- aRun
B == INSTANCE GrantLifecycle WITH phase <- bPhase, model_step_count <- bSteps,
     grant_id <- bId, issued_at_ms <- bStart, expires_at_ms <- bExpiry,
     ended_at_ms <- bEnd, end_reason <- bReason, run_scope <- bRun

\* Each observation is a copy of the corresponding generated owner state.
\* A changed last subject can still be adjudicated from the observed row.
VARIABLES xPhase, xSteps, xId, xStart, xExpiry, xEnd, xReason, xRun,
          yPhase, ySteps, yId, yStart, yExpiry, yEnd, yReason, yRun
X == INSTANCE GrantLifecycle WITH phase <- xPhase, model_step_count <- xSteps,
     grant_id <- xId, issued_at_ms <- xStart, expires_at_ms <- xExpiry,
     ended_at_ms <- xEnd, end_reason <- xReason, run_scope <- xRun
Y == INSTANCE GrantLifecycle WITH phase <- yPhase, model_step_count <- ySteps,
     grant_id <- yId, issued_at_ms <- yStart, expires_at_ms <- yExpiry,
     ended_at_ms <- yEnd, end_reason <- yReason, run_scope <- yRun

VARIABLES family, wall, callRun, gateRead, first, listed, snapshot,
          nonOverlap, result, evidence
aRow == <<aPhase, aId, aStart, aExpiry, aEnd, aReason, aRun>>
bRow == <<bPhase, bId, bStart, bExpiry, bEnd, bReason, bRun>>
aVars == <<aRow, aSteps>>
bVars == <<bRow, bSteps>>
seenA == <<xPhase, xId, xStart, xExpiry, xEnd, xReason, xRun>>
seenB == <<yPhase, yId, yStart, yExpiry, yEnd, yReason, yRun>>
xVars == <<seenA, xSteps>>
yVars == <<seenB, ySteps>>
reads == <<callRun, gateRead, first, listed, xVars, yVars, snapshot>>
history == <<result, evidence>>
audit == <<family, wall, reads, nonOverlap, history>>
joint == <<vars, aVars, bVars, audit>>
Session == "sessionid_1"
Names == {"shell", "monitor_start"}
Gate == <<tool_grant_gated_names, active_visibility_revision>>
Ready == phase = "Running" /\ turn_phase = "WaitingForOps"
Current == Ready /\ callRun = current_run_id
Pending == callRun # None /\ result = "pending"
Observe == result = "pending" /\ model_step_count >= 7

JointInit ==
    /\ Init /\ A!Init /\ B!Init
    /\ family \in BOOLEAN /\ wall = 1
    /\ X!Init /\ Y!Init
    /\ callRun = None /\ gateRead = <<{}, 0>> /\ first = "" /\ listed = {}
    /\ snapshot = {} /\ nonOverlap = FALSE
    /\ result = "pending" /\ evidence = {}

Start(r) ==
    /\ current_run_id = Some(r)
    /\ StartConversationRunRunning(r, "ConversationTurn", "conversation", FALSE, FALSE, 0)
Setup ==
    /\ \/ /\ model_step_count = 0 /\ Initialize
       \/ /\ model_step_count = 1 /\ RegisterSessionIdle(Session, None, {})
       \/ /\ model_step_count = 2 /\ ReplaceToolGrantGateIdle(Names, {}, FALSE, {}, {})
       \/ /\ model_step_count = 3 /\ PrepareIdle(Session, "alpha")
       \/ /\ model_step_count = 4 /\ Start("alpha")
       \/ /\ model_step_count = 5 /\ PrimitiveAppliedConversation("alpha")
       \/ /\ model_step_count = 6 /\ LlmReturnedToolCallsPositive("alpha", 1)
    /\ UNCHANGED <<aVars, bVars, audit>>

\* The delayed call keeps its original run through replacement. EndRun
\* notification can be delayed or lost independently of the turn change.
Turn ==
    /\ Observe
    /\ \/ /\ Ready /\ RunCancelled("alpha")
       \/ CancelRunningToIdle("alpha")
       \/ PrepareIdleRetainingUnsettledCompletion(Session, "beta")
       \/ Start("beta")
       \/ PrimitiveAppliedConversation("beta")
       \/ LlmReturnedToolCallsPositive("beta", 1)
    /\ UNCHANGED <<aVars, bVars, audit>>

ReplaceGate ==
    /\ Observe /\ Ready /\ tool_grant_gated_names = Names /\ Pending
    /\ ReplaceToolGrantGateRunning({"shell"}, {}, FALSE, {}, {})
    /\ UNCHANGED <<aVars, bVars, audit>>

\* The family case additionally permits one revision-only change.
\* Matching names do not prove the build revision stayed current.
ChangeRevision ==
    /\ family /\ Pending /\ Ready
    /\ \/ /\ next_staged_visibility_revision = 0
          /\ StageVisibilityFilterRunning(active_filter, filter_visibility_witnesses)
       \/ /\ staged_visibility_revision > active_visibility_revision
          /\ CommitVisibilityFilterRunning(staged_filter, staged_visibility_revision)
    /\ UNCHANGED <<aVars, bVars, audit>>

Tick ==
    /\ Observe /\ wall = 1 /\ wall' = 2
    /\ UNCHANGED <<vars, aVars, bVars, family, reads, nonOverlap, history>>

Scopes == IF Ready THEN {None, current_run_id} ELSE {None}
RunClosed == current_run_id # Some("alpha") \/ turn_phase = "Cancelled"
ChangeA ==
    /\ \/ /\ Observe /\ \E scope \in Scopes : A!Issue("shell", wall, 2, 1, scope)
       \/ A!RevokeActive(wall)
       \/ /\ Observe /\ A!ExpireDue(wall)
       \/ /\ Observe /\ RunClosed /\ A!EndRunMatching("alpha", wall)
    /\ UNCHANGED <<vars, bVars, audit>>
ChangeB ==
    /\ ~family
    /\ \/ /\ Observe /\ \E scope \in Scopes : B!Issue("monitor_start", wall, 2, 1, scope)
          /\ nonOverlap' = (aPhase = "Revoked" /\ xPhase = "Active")
       \/ /\ \/ B!RevokeActive(wall)
             \/ /\ Observe /\ B!ExpireDue(wall)
             \/ /\ Observe /\ RunClosed /\ B!EndRunMatching("alpha", wall)
          /\ UNCHANGED nonOverlap
    /\ UNCHANGED <<vars, aVars, family, wall, reads, history>>

Begin ==
    /\ Observe /\ Ready /\ callRun = None /\ tool_grant_gated_names = Names
    /\ callRun' = current_run_id /\ gateRead' = Gate
    /\ UNCHANGED <<vars, aVars, bVars, family, wall, first, listed, xVars, yVars, snapshot, nonOverlap, history>>

\* Independent audit of the real owners at the last listing. This history
\* is never consulted by the handoff.
AtListing ==
    {x \in {"bound", "called", "scope"} :
       CASE x = "bound" -> aPhase = "Active"
         [] x = "called" -> family \/ bPhase = "Active"
         [] OTHER -> aRun \in {None, callRun} /\ (family \/ bRun \in {None, callRun})}
List(k) ==
    /\ Pending /\ k \notin listed
    /\ listed' = listed \cup {k}
    /\ first' = IF listed = {} THEN k ELSE first
    /\ snapshot' = IF family \/ listed # {} THEN AtListing ELSE {}
    /\ UNCHANGED <<vars, aVars, bVars, family, wall, callRun, gateRead, nonOverlap, history>>
ReadA ==
    /\ List("A")
    /\ xPhase' = aPhase /\ xSteps' = aSteps /\ xId' = aId /\ xStart' = aStart
    /\ xExpiry' = aExpiry /\ xEnd' = aEnd /\ xReason' = aReason /\ xRun' = aRun
    /\ UNCHANGED yVars
ReadB ==
    /\ ~family /\ List("B")
    /\ yPhase' = bPhase /\ ySteps' = bSteps /\ yId' = bId /\ yStart' = bStart
    /\ yExpiry' = bExpiry /\ yEnd' = bEnd /\ yReason' = bReason /\ yRun' = bRun
    /\ UNCHANGED xVars

\* Generated use leaves alone provide the grant verdict. An unissued key
\* has no row to admit. An invalidated read never gets to propose an end.
UseA(t, ok) ==
    \/ /\ A!AdmitLive(t, callRun) /\ ok
    \/ /\ ~ok
       /\ \/ /\ aPhase = "Unissued" /\ UNCHANGED aVars
          \/ A!AdmitDue(t, callRun) \/ A!AdmitEndedExpired(t, callRun)
          \/ A!AdmitEndedRevoked(t, callRun) \/ A!AdmitEndedRunEnded(t, callRun)
          \/ A!AdmitOtherRun(t, callRun)
UseB(t, ok) ==
    \/ /\ B!AdmitLive(t, callRun) /\ ok
    \/ /\ ~ok
       /\ \/ /\ bPhase = "Unissued" /\ UNCHANGED bVars
          \/ B!AdmitDue(t, callRun) \/ B!AdmitEndedExpired(t, callRun)
          \/ B!AdmitEndedRevoked(t, callRun) \/ B!AdmitEndedRunEnded(t, callRun)
          \/ B!AdmitOtherRun(t, callRun)

Revalidated ==
    \/ family
    \/ IF first = "A" THEN seenA = aRow ELSE seenB = bRow
    \/ Defect = "split" /\ nonOverlap
    \/ Defect = "staleVersion" /\ ~nonOverlap

\* The generated query has no state effect except its model step. The
\* independent Current predicate below audits both phase and identity.
RunWitness == callRun.tag = "some" /\ CheckToolGrantRun(callRun.value, TRUE)
SkipRun ==
    \/ Defect = "oldRun"
    \/ Defect = "endSuccessor" /\ aRun = Some("beta")
    \/ Defect = "phaseOnly" /\ Ready /\ xRun = callRun
ValidRead ==
    /\ Revalidated
    /\ (SkipRun \/ ENABLED RunWitness)

GateMatches ==
    \/ gateRead = Gate
    \/ Defect = "oldGate"
    \/ Defect = "oldRevision" /\ gateRead[1] = tool_grant_gated_names

AtCommit ==
    snapshot \cup
    {x \in {"current", "gate", "inTime", "newer", "earlier", "cancelled",
            "replaced", "changed", "afterReads", "lateRevoke", "earlierChanged", "aActive", "newerB", "revision"} :
       CASE x = "current" -> Current
         [] x = "gate" -> tool_grant_gated_names = Names /\ active_visibility_revision = 0
         [] x = "inTime" -> wall < xExpiry /\ (family \/ wall < yExpiry)
         [] x = "newer" -> callRun = Some("alpha") /\ aRun = Some("beta") /\ aPhase = "Active"
         [] x = "newerB" -> callRun = Some("alpha") /\ bRun = Some("beta") /\ bPhase = "Active"
         [] x = "earlier" -> callRun = Some("beta") /\ aRun = Some("alpha") /\ aPhase = "Active"
         [] x = "cancelled" -> turn_phase = "Cancelled"
         [] x = "replaced" -> Ready /\ current_run_id = Some("beta") /\ callRun = Some("alpha")
         [] x = "changed" -> gateRead[1] # tool_grant_gated_names
         [] x = "revision" -> gateRead[1] = tool_grant_gated_names /\ gateRead[2] # active_visibility_revision
         [] x = "aActive" -> aPhase = "Active"
         [] x = "earlierChanged" -> ~family /\ ((first = "A" /\ seenA # aRow) \/ (first = "B" /\ seenB # bRow))
         [] x = "lateRevoke" -> first = "B" /\ aPhase = "Revoked" /\ xPhase = "Active"
         [] OTHER -> first = "A" /\ xPhase = "Active" /\ "bound" \in snapshot /\ aPhase = "Revoked" /\ yPhase = "Active"}

Commit ==
    /\ Pending /\ "A" \in listed /\ (family \/ "B" \in listed)
    /\ evidence' = AtCommit
    /\ IF ValidRead THEN
           /\ IF SkipRun THEN UNCHANGED vars ELSE RunWitness
           /\ \E okA, okB \in BOOLEAN :
             LET t == IF Defect = "oldClock" THEN 1 ELSE wall IN
             /\ IF Defect = "omitBound" THEN /\ okA /\ UNCHANGED aVars
                ELSE IF seenA = aRow THEN UseA(t, okA)
                ELSE /\ okA = (ENABLED X!AdmitLive(t, callRun)) /\ UNCHANGED aVars
             /\ IF family \/ ~okA \/ Defect = "omitCalled" THEN /\ okB /\ UNCHANGED bVars
                ELSE IF seenB = bRow THEN UseB(t, okB)
                ELSE /\ okB = (ENABLED Y!AdmitLive(t, callRun)) /\ UNCHANGED bVars
             /\ result' = IF ~(okA /\ okB) THEN "refused"
                          ELSE IF GateMatches THEN "entered" ELSE "invalidated"
       ELSE /\ result' = "invalidated" /\ UNCHANGED <<vars, aVars, bVars>>
    /\ UNCHANGED <<family, wall, reads, nonOverlap>>

JointNext ==
    \/ Setup \/ Turn \/ ReplaceGate \/ ChangeRevision \/ Tick \/ ChangeA \/ ChangeB
    \/ Begin \/ ReadA \/ ReadB \/ Commit
JointSpec == JointInit /\ [][JointNext]_joint

AInvariants ==
    /\ A!unissued_is_empty /\ A!issued_window_is_nonempty /\ A!active_has_no_end
    /\ A!ended_grants_record_their_end /\ A!expiry_never_precedes_its_deadline
    /\ A!revocation_precedes_the_deadline /\ A!run_ended_records_its_end /\ A!run_scope_set_only_by_issue
BInvariants ==
    /\ B!unissued_is_empty /\ B!issued_window_is_nonempty /\ B!active_has_no_end
    /\ B!ended_grants_record_their_end /\ B!expiry_never_precedes_its_deadline
    /\ B!revocation_precedes_the_deadline /\ B!run_ended_records_its_end /\ B!run_scope_set_only_by_issue
CheckedEarlier == result = "entered" => "earlierChanged" \notin evidence
BoundRequired == result = "entered" => "bound" \in evidence
CalledRequired == result = "entered" => "called" \in evidence
CurrentAtEntry == result = "entered" => "current" \in evidence
GateAtEntry == result = "entered" => "gate" \in evidence
BeforeDeadline == result = "entered" => "inTime" \in evidence
ScopeAtEntry == result = "entered" => "scope" \in evidence
SuccessorIntact ==
    /\ ("newer" \in evidence => aPhase # "RunEnded")
    /\ ("newerB" \in evidence => bPhase # "RunEnded")
NoSplitEntry == nonOverlap => result # "entered"

NeverBoth == ~(~family /\ result = "entered" /\ aRun = callRun /\ bRun = callRun)
NeverLateRevoke == ~(result = "entered" /\ "lateRevoke" \in evidence)
NeverCancelled == ~(result = "invalidated" /\ "cancelled" \in evidence /\ "bound" \in evidence)
NeverFamily == ~(family /\ result = "entered")
NeverNonOverlap == ~(nonOverlap /\ yPhase = "Active" /\ result = "invalidated" /\ "current" \in evidence)
NeverRevoked == ~(result = "invalidated" /\ "afterReads" \in evidence /\ "gate" \in evidence /\ "current" \in evidence)
NeverAfter == ~(result = "entered" /\ "aActive" \in evidence /\ aPhase = "Revoked")
NeverDelayed == ~(result = "invalidated" /\ "replaced" \in evidence /\ "newer" \in evidence /\ xRun = Some("beta") /\ "gate" \in evidence)
NeverForward == ~(result = "refused" /\ "earlier" \in evidence /\ aPhase = "RunEnded")
NeverRevision == ~(result = "invalidated" /\ "revision" \in evidence /\ "current" \in evidence)
NeverStale == ~(family /\ result = "invalidated" /\ "replaced" \in evidence
                /\ xRun = callRun /\ xPhase = "Active" /\ "inTime" \in evidence /\ "gate" \in evidence)
NeverReplacedGate == ~(result = "invalidated" /\ "changed" \in evidence /\ "current" \in evidence)
NeverDue == ~(result = "refused" /\ aPhase = "Expired" /\ "bound" \in evidence)
\* Reachability is checked in the full safety walk. PrintT returns TRUE.
\* The runner requires every marker and a clean completion separately.
ProgressWitnesses ==
    /\ (NeverBoth \/ PrintT("dispatch_joint witness Both"))
    /\ (NeverLateRevoke \/ PrintT("dispatch_joint witness LateRevoke"))
    /\ (NeverCancelled \/ PrintT("dispatch_joint witness Cancelled"))
    /\ (NeverFamily \/ PrintT("dispatch_joint witness Family"))
    /\ (NeverNonOverlap \/ PrintT("dispatch_joint witness NonOverlap"))
    /\ (NeverRevoked \/ PrintT("dispatch_joint witness Revoked"))
    /\ (NeverAfter \/ PrintT("dispatch_joint witness After"))
    /\ (NeverDelayed \/ PrintT("dispatch_joint witness Delayed"))
    /\ (NeverForward \/ PrintT("dispatch_joint witness Forward"))
    /\ (NeverRevision \/ PrintT("dispatch_joint witness Revision"))
    /\ (NeverStale \/ PrintT("dispatch_joint witness Stale"))
    /\ (NeverReplacedGate \/ PrintT("dispatch_joint witness ReplacedGate"))
    /\ (NeverDue \/ PrintT("dispatch_joint witness Due"))
====
