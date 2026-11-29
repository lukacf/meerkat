---- MODULE starter_continuation_chain_audit ----
\* Hand-written bounded audit of the chain of job-end turns.
\*
\* The end of a background job the session's own agent started is admitted as
\* a turn of its own (a StarterJobEnded continuation staged as a queued
\* content turn). Such turns can follow each other with no person or peer
\* between them, so the machine counts them (starter_continuation_chain) and
\* bounds the chain at eight: at the bound the continuation is admitted as
\* the ordinary detached wake, which starts no turn of its own, until the
\* chain is reset. The driver applies ResetStarterContinuationChain after
\* every admission, with the admitted input's kind and origin, and neither
\* arm takes an input the machine holds no admitted plan for: the arm that
\* sets the chain to zero takes a content kind (prompt, peer message, peer
\* request, external event, flow step) whose origin is not the system, and
\* the Kept arm takes every other pair and changes nothing. A turn of its own
\* is admitted only while no turn is active: with a run in flight or an
\* active turn boundary, below the bound, no arm admits the continuation and
\* its producer keeps the completion and asks again.
\*
\* The end of a governed starter's job starts its turn by another path, and
\* reserves it in the same chain first (ReserveStarterJobEndedTurn): the
\* Reserved arm adds one below the bound while no run is in flight, and the
\* Withheld arm answers at the bound and changes nothing. A wake that
\* reserved a turn and then committed no new delivery gives its place back
\* (ReleaseStarterJobEndedTurn): the Released arm takes one from a chain
\* above zero, and the Kept arm answers a chain at zero (a content input
\* restarted it meanwhile) and changes nothing.
\*
\* This audit keeps the generated MeerkatMachine model unchanged and drives
\* one session through the initialization, the registration, the placement
\* (Attached) and the start of a run (Running), and in every phase: every
\* admission arm of the machine (all thirty-eight) with a job-end
\* continuation under every requested lane, with and without a silent
\* intent match, a run in flight and an active turn boundary; every
\* admission arm with a second input of every admission input kind; and the
\* chain reset for a prompt of an operator, a prompt of the system and a
\* continuation; and the reservation and the release. Neither input is
\* governed (no authority binding), and the
\* job-end continuation carries the one turn-append shape admission accepts
\* for it (Untyped). Properties:
\*
\*   every generated invariant of ci.cfg (kept);
\*   AuditChainNeverAboveTheBound (invariant): the chain is never above
\*     eight;
\*   AuditChainNeverBelowZero (invariant): nor below zero;
\*   AuditJobEndArmsAnswerExactlyWhenDue (invariant): for every job-end
\*     request the turn arm is enabled exactly in Idle and Attached, below
\*     the bound, with no run in flight and no active turn boundary, and the
\*     withheld arm exactly at the bound, whatever lane the request asks for;
\*   AuditJobEndAdmittedOnlyByItsArms (action property): no other admission
\*     arm takes a job-end request; with the invariant above: below the
\*     bound with a turn active, and in Running, no arm admits it;
\*   AuditChainCountsJobEndTurns (action property): a job-end turn adds one
\*     to the chain, and nothing but it and a reservation adds to it;
\*   AuditReservationArmsAnswerExactlyWhenDue (invariant): the Reserved arm
\*     is enabled exactly in Idle and Attached, below the bound, with no run
\*     in flight, and the Withheld arm exactly at the bound;
\*   AuditReservationOnlyBelowTheBoundAndIdle (action property): a
\*     reservation is taken only so, and adds one to the chain;
\*   AuditJobEndTurnOnlyBelowTheBound (action property): a job-end
\*     continuation is staged as a content turn only below the bound;
\*   AuditJobEndTurnOnlyWhileNoTurnIsActive (action property): and only in
\*     Idle or Attached, for a request with no run in flight and no active
\*     turn boundary;
\*   AuditWithheldOnlyAtTheBound (action property): a job-end continuation
\*     is admitted without a turn of its own only at the bound, and leaves
\*     the chain as it is;
\*   AuditChainFallsOnlyByAResetOrARelease (action property): only the
\*     reset and the release lower the chain: the reset sets it to zero, the
\*     release takes one from it;
\*   AuditReleaseArmsAnswerExactlyWhenDue (invariant): the Released arm is
\*     enabled exactly in Idle, Attached and Running with the chain above
\*     zero, and the Kept arm exactly there with the chain at zero;
\*   AuditReleaseGivesBackOnePlace (action property): a release is taken
\*     only from a chain above zero, takes one from it and stages no turn;
\*     the Kept arm is taken only at zero and leaves the chain there;
\*   AuditResetArmsAnswerExactlyWhenDue (invariant): for either input and
\*     every input kind and origin the zeroing arm is enabled exactly for
\*     an admitted input of a content kind whose origin is not the system,
\*     and the Kept arm exactly for an admitted input otherwise; neither
\*     for an input that was not admitted (read in the states of the first
\*     four steps, which hold every phase with and without an admitted
\*     input);
\*   AuditResetOnlyForAContentInputNotTheSystems (action property): the
\*     zeroing arm is taken only for such an input, and the Kept arm only
\*     for another and leaves the chain as it is.
\*
\* AuditWitness* operators are reachability goals the runner checks as
\* expected violations, so the properties are not vacuous. The eight job-end
\* turns a chain needs put the goals nine to thirteen steps deep, so the
\* runner looks for them in a narrow space (AuditPathSpec: one job-end
\* request and, as the second input, a prompt): every step of it is a step
\* of the whole space (AuditSpec), so what it reaches the whole space
\* reaches. With --mutants
\* the runner also checks that twenty seeded defects are refused, each by
\* the property it breaks: a turn arm without its bound guard, a turn arm
\* whose bound admits one more, a turn that does not count, a turn admitted
\* with an active turn boundary, a turn arm that refuses the steer lane, a
\* withheld arm without its bound guard, a prompt admission that zeroes the
\* chain, an ordinary continuation arm that also admits a job-end
\* continuation, a reset without its origin guard, a reset without its kind
\* guard, a Kept arm without its guard, a reset for an input that was not
\* admitted, a reservation without its bound guard, one taken while a run
\* is in flight, one that does not count, a Withheld reservation arm
\* without its bound guard, a release without its guard, a release that
\* gives nothing back, a release that empties the chain, and a Kept release
\* arm without its guard.
\*
\* The whole-space run compares states by the machine's variables alone
\* (AuditMachineView). The audit's own variables name the last step,
\* whether the chain has been at the bound and how many job-end turns
\* followed each other with no reset; every step writes them, the
\* properties read them primed, and only the history's own update and one
\* witness read the last two unprimed, in runs that do not use the view. So
\* two states that differ in them alone have the same steps, and TLC still
\* checks every step it generates. The runner refuses the view when another
\* unprimed read appears.
\*
\* What the session machine does not say, so this audit cannot:
\*   - that an end was already handed over, or that its turn was started: a
\*     reservation names no operation and reads neither the starter fact nor
\*     the resume answer. One ended job is one turn because the delivery
\*     inbox claims one key per owner session and job id, once; its
\*     admission index entry is reserved and then applied (those rows are
\*     hand-written), and the delivery row's applied or refused status is
\*     the generated runtime-delivery machine's. Which end a wake hands
\*     over, that the cursors move through that end only, and that a later
\*     end waits for the earlier delivery are runtime and carrier code.
\*     Rows hold all of it, not this audit;
\*   - whose place a release gives back: the Released arm reads the chain
\*     alone, so after eight job-end turns and one release the model admits
\*     a ninth with no reset between (the witness NinthTurnAfterARelease
\*     shows it). The runtime asks the release only for the wake that
\*     reserved, and only when that wake committed no new delivery; rows
\*     hold it;
\*   - that a reservation is asked only while no turn boundary is active:
\*     its arms read the bound and whether a run is in flight. Its only
\*     caller is the feed wake, which asks under the driver's lock for a
\*     driver it found quiescent, and states whether a run is in flight;
\*   - that the driver applies the reset after every admission and hands it
\*     the admitted input's own kind and origin.
\*
\* The TLC config is DERIVED from the generated ci.cfg on every run by
\* starter_continuation_chain_audit.sh.
EXTENDS model

CONSTANT AuditMaxSteps

VARIABLES
    audit_step,              \* the kind of the last audit step
    audit_step_active_turn,  \* the last job-end request named a run in flight
                             \* or an active turn boundary
    audit_step_restarts,     \* the last reset named a content kind whose
                             \* origin is not the system
    audit_bound_reached,     \* the chain has been at the bound
    audit_turns_in_a_row     \* job-end turns since the last reset

auditVars == <<audit_step, audit_step_active_turn, audit_step_restarts, audit_bound_reached, audit_turns_in_a_row>>

\* The states of the whole-space run, without the audit's own variables.
AuditMachineView == vars

AuditSession == "sessionid_1"
AuditRuntime == "runtime_1"
AuditRun == "runid_1"
AuditJobEnd == "input_job_end"
AuditOther == "input_other"

\* The chain bound, written out as the two arms' guards read it.
AuditChainBound == 8

AuditLanes == {None, Some("Queue"), Some("Steer")}

\* A job-end continuation under every requested lane, silent-intent answer
\* and activity reading.
AuditJobEndRequests ==
    [input : {AuditJobEnd}, kind : {"Continuation"}, continuation : {"StarterJobEnded"},
     lane : AuditLanes, shape : {"Untyped"}, silent : BOOLEAN, running : BOOLEAN,
     boundary : BOOLEAN]

\* The job-end requests of the narrow space: no requested lane, no silent
\* intent match, no active turn boundary, with and without a run in flight.
AuditPathJobEndRequests ==
    {p \in AuditJobEndRequests : p.lane = None /\ ~p.silent /\ ~p.boundary}

\* A second input that takes every other admission arm: each admission
\* input kind as an ordinary request with no requested lane, a WorkGraph
\* attention continuation, and a prompt and a terminal peer response under
\* each requested lane; each with the turn-append shape admission accepts
\* for its kind and no turn active.
AuditContentKinds == {"Prompt", "PeerMessage", "PeerRequest", "ExternalEvent", "FlowStep"}
AuditOtherRequest(k, c, l) ==
    [input |-> AuditOther, kind |-> k, continuation |-> c, lane |-> l,
     shape |-> (IF k \in AuditContentKinds THEN "InTurnEligible" ELSE "Untyped"),
     silent |-> FALSE, running |-> FALSE, boundary |-> FALSE]
AuditOtherRequests ==
    {AuditOtherRequest(k, "Ordinary", None) : k \in AdmissionInputKindValues}
        \cup {AuditOtherRequest("Continuation", "WorkgraphAttention", None)}
        \cup {AuditOtherRequest(k, "Ordinary", l) :
                k \in {"Prompt", "PeerResponseTerminal"}, l \in {Some("Queue"), Some("Steer")}}

\* One admission arm applied to a request; no authority binding, no batch
\* key, nothing superseded, with a wake.
AuditAdmit(Arm(_, _, _, _, _, _, _, _, _, _, _, _), p) ==
    Arm(p.input, None, None, p.kind, p.lane, p.continuation, p.shape, p.silent, None,
        p.running, p.boundary, FALSE)

\* The arm that gives a job-end continuation a turn of its own.
AuditTurnArms(p) ==
    \/ AuditAdmit(ResolveAdmissionPlanStarterJobEndedContinuationIdle, p)
    \/ AuditAdmit(ResolveAdmissionPlanStarterJobEndedContinuationAttached, p)

\* The arm that admits it as the ordinary detached wake.
AuditWithheldArms(p) ==
    \/ AuditAdmit(ResolveAdmissionPlanStarterJobEndedContinuationWithheldIdle, p)
    \/ AuditAdmit(ResolveAdmissionPlanStarterJobEndedContinuationWithheldAttached, p)
    \/ AuditAdmit(ResolveAdmissionPlanStarterJobEndedContinuationWithheldRunning, p)

\* Every other admission arm of the machine. The runner fails when the
\* generated model holds an admission arm this module does not name.
AuditOtherArms(p) ==
    \/ AuditAdmit(ResolveAdmissionPlanRequestedTerminalQueueIdle, p)
    \/ AuditAdmit(ResolveAdmissionPlanRequestedTerminalQueueAttached, p)
    \/ AuditAdmit(ResolveAdmissionPlanRequestedTerminalQueueRunning, p)
    \/ AuditAdmit(ResolveAdmissionPlanRequestedTerminalSteerIdle, p)
    \/ AuditAdmit(ResolveAdmissionPlanRequestedTerminalSteerAttached, p)
    \/ AuditAdmit(ResolveAdmissionPlanRequestedTerminalSteerRunning, p)
    \/ AuditAdmit(ResolveAdmissionPlanRequestedQueueIdle, p)
    \/ AuditAdmit(ResolveAdmissionPlanRequestedQueueAttached, p)
    \/ AuditAdmit(ResolveAdmissionPlanRequestedQueueRunning, p)
    \/ AuditAdmit(ResolveAdmissionPlanRequestedSteerIdle, p)
    \/ AuditAdmit(ResolveAdmissionPlanRequestedSteerAttached, p)
    \/ AuditAdmit(ResolveAdmissionPlanRequestedSteerRunning, p)
    \/ AuditAdmit(ResolveAdmissionPlanDefaultQueueKindIdle, p)
    \/ AuditAdmit(ResolveAdmissionPlanDefaultQueueKindAttached, p)
    \/ AuditAdmit(ResolveAdmissionPlanDefaultQueueKindRunning, p)
    \/ AuditAdmit(ResolveAdmissionPlanDefaultPeerMessageOrRequestIdle, p)
    \/ AuditAdmit(ResolveAdmissionPlanDefaultPeerMessageOrRequestAttached, p)
    \/ AuditAdmit(ResolveAdmissionPlanDefaultPeerMessageOrRequestRunning, p)
    \/ AuditAdmit(ResolveAdmissionPlanPeerResponseProgressIdle, p)
    \/ AuditAdmit(ResolveAdmissionPlanPeerResponseProgressAttached, p)
    \/ AuditAdmit(ResolveAdmissionPlanPeerResponseProgressRunning, p)
    \/ AuditAdmit(ResolveAdmissionPlanDefaultPeerResponseTerminalIdle, p)
    \/ AuditAdmit(ResolveAdmissionPlanDefaultPeerResponseTerminalAttached, p)
    \/ AuditAdmit(ResolveAdmissionPlanDefaultPeerResponseTerminalRunning, p)
    \/ AuditAdmit(ResolveAdmissionPlanDefaultContinuationIdle, p)
    \/ AuditAdmit(ResolveAdmissionPlanDefaultContinuationAttached, p)
    \/ AuditAdmit(ResolveAdmissionPlanDefaultContinuationRunning, p)
    \/ AuditAdmit(ResolveAdmissionPlanWorkgraphAttentionContinuationIdle, p)
    \/ AuditAdmit(ResolveAdmissionPlanWorkgraphAttentionContinuationAttached, p)
    \/ AuditAdmit(ResolveAdmissionPlanWorkgraphAttentionContinuationRunning, p)
    \/ AuditAdmit(ResolveAdmissionPlanOperationIdle, p)
    \/ AuditAdmit(ResolveAdmissionPlanOperationAttached, p)
    \/ AuditAdmit(ResolveAdmissionPlanOperationRunning, p)

AuditAnyArm(p) == AuditTurnArms(p) \/ AuditWithheldArms(p) \/ AuditOtherArms(p)

\* The reservation of a governed starter's turn, and its answer at the bound.
AuditReserveArms(running) ==
    \/ ReserveStarterJobEndedTurnReservedIdle(running)
    \/ ReserveStarterJobEndedTurnReservedAttached(running)
AuditReserveWithheldArms(running) ==
    \/ ReserveStarterJobEndedTurnWithheldIdle(running)
    \/ ReserveStarterJobEndedTurnWithheldAttached(running)
    \/ ReserveStarterJobEndedTurnWithheldRunning(running)

\* The release of a reserved place, and its answer for a chain at zero.
AuditReleaseArms ==
    \/ ReleaseStarterJobEndedTurnReleasedIdle
    \/ ReleaseStarterJobEndedTurnReleasedAttached
    \/ ReleaseStarterJobEndedTurnReleasedRunning
AuditReleaseKeptArms ==
    \/ ReleaseStarterJobEndedTurnKeptIdle
    \/ ReleaseStarterJobEndedTurnKeptAttached
    \/ ReleaseStarterJobEndedTurnKeptRunning

\* The reset input restarts the chain for a content kind whose origin is not
\* the system, written out as the two arms' guards read it.
AuditRestarts(kind, origin) == kind \in AuditContentKinds /\ origin # "System"

\* The arm that sets the chain to zero, and the arm that keeps it.
AuditResetArms(input, kind, origin) ==
    \/ ResetStarterContinuationChainIdle(input, kind, origin)
    \/ ResetStarterContinuationChainAttached(input, kind, origin)
    \/ ResetStarterContinuationChainRunning(input, kind, origin)
AuditResetKeptArms(input, kind, origin) ==
    \/ ResetStarterContinuationChainKeptIdle(input, kind, origin)
    \/ ResetStarterContinuationChainKeptAttached(input, kind, origin)
    \/ ResetStarterContinuationChainKeptRunning(input, kind, origin)

\* The machine holds an admitted plan for the input.
AuditAdmitted(input) == input \in DOMAIN admission_authorized_plans

\* The reset inputs the audit takes as steps, for the second input once it
\* is admitted: a prompt of an operator, a
\* prompt of the system and a continuation of an operator. The invariant
\* AuditResetArmsAnswerExactlyWhenDue reads the arms for every kind and
\* origin.
AuditResetSteps ==
    {<<"Prompt", "Operator">>, <<"Prompt", "System">>, <<"Continuation", "Operator">>}

AuditLifecycle ==
    \/ Initialize
    \/ RegisterSessionIdle(AuditSession, None, {})
    \/ PrepareBindingsIdle(AuditRuntime, 1, Some(1), None, AuditSession, "Session")
    \/ PrepareIdle(AuditSession, AuditRun)
    \/ PrepareAttached(AuditSession, AuditRun)

\* A step of that kind staged the job-end continuation as a content turn (a
\* turn of its own), read from what the step staged, whatever arm took it.
AuditStagedAJobEndTurn(step) ==
    /\ step \in {"job_end", "job_end_by_another_arm"}
    /\ AuditJobEnd \in DOMAIN input_runtime_execution_kind'
    /\ input_runtime_execution_kind'[AuditJobEnd] = "ContentTurn"

AuditHistory(step, active, restarts) ==
    /\ audit_step' = step
    /\ audit_step_active_turn' = active
    /\ audit_step_restarts' = restarts
    /\ audit_bound_reached' =
         (audit_bound_reached \/ starter_continuation_chain' = AuditChainBound)
    /\ audit_turns_in_a_row' =
         (IF step = "reset" THEN 0
          ELSE IF AuditStagedAJobEndTurn(step) THEN audit_turns_in_a_row + 1
          ELSE audit_turns_in_a_row)

\* The audit's steps over a set of job-end requests and a set of requests of
\* the second input. A job-end request taken by any arm but its own two is
\* recorded as such.
AuditStepsOver(job_end_requests, other_requests) ==
    \/ AuditLifecycle /\ AuditHistory("lifecycle", FALSE, FALSE)
    \/ \E p \in job_end_requests :
        \/ /\ AuditTurnArms(p) \/ AuditWithheldArms(p)
           /\ AuditHistory("job_end", p.running \/ p.boundary, FALSE)
        \/ /\ AuditOtherArms(p)
           /\ AuditHistory("job_end_by_another_arm", p.running \/ p.boundary, FALSE)
    \/ \E p \in other_requests : AuditAnyArm(p) /\ AuditHistory("other", FALSE, FALSE)
    \/ \E running \in BOOLEAN :
        AuditReserveArms(running) /\ AuditHistory("reserve", running, FALSE)
    \/ AuditReleaseArms /\ AuditHistory("release", FALSE, FALSE)
    \/ AuditReleaseKeptArms /\ AuditHistory("release_kept", FALSE, FALSE)
    \/ \E r \in AuditResetSteps :
        \/ /\ AuditResetArms(AuditOther, r[1], r[2])
           /\ AuditHistory("reset", FALSE, AuditRestarts(r[1], r[2]))
        \/ /\ AuditResetKeptArms(AuditOther, r[1], r[2])
           /\ AuditHistory("reset_kept", FALSE, AuditRestarts(r[1], r[2]))

AuditInit ==
    /\ Init
    /\ audit_step = "init"
    /\ audit_step_active_turn = FALSE
    /\ audit_step_restarts = FALSE
    /\ audit_bound_reached = FALSE
    /\ audit_turns_in_a_row = 0

\* The whole space.
AuditNext == AuditStepsOver(AuditJobEndRequests, AuditOtherRequests)
AuditSpec == AuditInit /\ [][AuditNext]_<<vars, auditVars>>

\* The narrow space of the witness runs and of the two seeded defects that
\* show only at the bound: its requests are requests of the whole space, so
\* each of its steps is a step of AuditNext. Its second input is a prompt
\* with no requested lane: the reset is taken only for an admitted input.
AuditPathOtherRequests == {AuditOtherRequest("Prompt", "Ordinary", None)}
AuditPathNext == AuditStepsOver(AuditPathJobEndRequests, AuditPathOtherRequests)
AuditPathSpec == AuditInit /\ [][AuditPathNext]_<<vars, auditVars>>

AuditStateConstraint == model_step_count <= AuditMaxSteps

AuditJobEndStep == audit_step' \in {"job_end", "job_end_by_another_arm"}

\* A job-end admission that stages the continuation as a content turn.
AuditJobEndTurnStep == AuditStagedAJobEndTurn(audit_step')

\* A job-end admission that stages no turn of its own.
AuditJobEndWithheldStep ==
    /\ AuditJobEndStep
    /\ ~AuditJobEndTurnStep

AuditChainNeverAboveTheBound == starter_continuation_chain <= AuditChainBound

AuditChainNeverBelowZero == starter_continuation_chain >= 0

AuditJobEndArmsAnswerExactlyWhenDue ==
    \A p \in AuditJobEndRequests :
        /\ (ENABLED AuditTurnArms(p)) =
             (/\ phase \in {"Idle", "Attached"}
              /\ ~p.silent
              /\ ~p.running
              /\ ~p.boundary
              /\ starter_continuation_chain < AuditChainBound)
        /\ (ENABLED AuditWithheldArms(p)) =
             (/\ phase \in {"Idle", "Attached", "Running"}
              /\ ~p.silent
              /\ starter_continuation_chain >= AuditChainBound)

AuditJobEndAdmittedOnlyByItsArms ==
    [][audit_step' # "job_end_by_another_arm"]_<<vars, auditVars>>

AuditChainCountsJobEndTurns ==
    [][/\ AuditJobEndTurnStep => starter_continuation_chain' = starter_continuation_chain + 1
       /\ starter_continuation_chain' > starter_continuation_chain =>
            (AuditJobEndTurnStep \/ audit_step' = "reserve")
      ]_<<vars, auditVars>>

AuditReservationArmsAnswerExactlyWhenDue ==
    \A running \in BOOLEAN :
        /\ (ENABLED AuditReserveArms(running)) =
             (/\ phase \in {"Idle", "Attached"}
              /\ ~running
              /\ starter_continuation_chain < AuditChainBound)
        /\ (ENABLED AuditReserveWithheldArms(running)) =
             (/\ phase \in {"Idle", "Attached", "Running"}
              /\ starter_continuation_chain >= AuditChainBound)

AuditReservationOnlyBelowTheBoundAndIdle ==
    [][audit_step' = "reserve" =>
         /\ starter_continuation_chain < AuditChainBound
         /\ starter_continuation_chain' = starter_continuation_chain + 1
         /\ ~audit_step_active_turn'
         /\ phase \in {"Idle", "Attached"}
      ]_<<vars, auditVars>>

AuditJobEndTurnOnlyBelowTheBound ==
    [][AuditJobEndTurnStep => starter_continuation_chain < AuditChainBound]_<<vars, auditVars>>

AuditJobEndTurnOnlyWhileNoTurnIsActive ==
    [][AuditJobEndTurnStep => (~audit_step_active_turn' /\ phase \in {"Idle", "Attached"})
      ]_<<vars, auditVars>>

AuditWithheldOnlyAtTheBound ==
    [][AuditJobEndWithheldStep =>
         /\ starter_continuation_chain = AuditChainBound
         /\ starter_continuation_chain' = starter_continuation_chain
      ]_<<vars, auditVars>>

AuditChainFallsOnlyByAResetOrARelease ==
    [][starter_continuation_chain' < starter_continuation_chain =>
         \/ (audit_step' = "reset" /\ starter_continuation_chain' = 0)
         \/ (audit_step' = "release"
               /\ starter_continuation_chain' = starter_continuation_chain - 1)
      ]_<<vars, auditVars>>

AuditReleaseArmsAnswerExactlyWhenDue ==
    /\ (ENABLED AuditReleaseArms) =
         (/\ phase \in {"Idle", "Attached", "Running"}
          /\ starter_continuation_chain > 0)
    /\ (ENABLED AuditReleaseKeptArms) =
         (/\ phase \in {"Idle", "Attached", "Running"}
          /\ starter_continuation_chain = 0)

AuditReleaseGivesBackOnePlace ==
    [][/\ audit_step' = "release" =>
            /\ starter_continuation_chain > 0
            /\ starter_continuation_chain' = starter_continuation_chain - 1
            /\ input_runtime_execution_kind' = input_runtime_execution_kind
       /\ audit_step' = "release_kept" =>
            /\ starter_continuation_chain = 0
            /\ starter_continuation_chain' = 0
            /\ input_runtime_execution_kind' = input_runtime_execution_kind
      ]_<<vars, auditVars>>

\* The reset arms read the phase, whether the input was admitted, the kind
\* and the origin only, so they are read in the states of the first four
\* steps (each phase is entered within three, and an input admitted within
\* one more), not in every state.
AuditResetArmsAnswerExactlyWhenDue ==
    model_step_count <= 4 =>
        \A input \in {AuditOther, AuditJobEnd} :
            \A kind \in AdmissionInputKindValues, origin \in AdmissionInputOriginKindValues :
                /\ (ENABLED AuditResetArms(input, kind, origin)) =
                     (/\ phase \in {"Idle", "Attached", "Running"}
                      /\ AuditAdmitted(input)
                      /\ AuditRestarts(kind, origin))
                /\ (ENABLED AuditResetKeptArms(input, kind, origin)) =
                     (/\ phase \in {"Idle", "Attached", "Running"}
                      /\ AuditAdmitted(input)
                      /\ ~AuditRestarts(kind, origin))

AuditResetOnlyForAContentInputNotTheSystems ==
    [][/\ audit_step' = "reset" => audit_step_restarts'
       /\ audit_step' = "reset_kept" =>
            (/\ ~audit_step_restarts'
             /\ starter_continuation_chain' = starter_continuation_chain)
      ]_<<vars, auditVars>>

\* Reachability goals (step goals), each checked as an expected violation of
\* its negation.
\* The eighth job-end turn in a row brings the chain to the bound.
AuditWitnessChainReachesTheBoundStep ==
    AuditJobEndTurnStep /\ starter_continuation_chain' = AuditChainBound
\* A reservation brings the chain to the bound.
AuditWitnessReservationReachesTheBoundStep ==
    audit_step' = "reserve" /\ starter_continuation_chain' = AuditChainBound
\* A placed (Attached) session admits a job-end turn.
AuditWitnessTurnWhileAttachedStep ==
    AuditJobEndTurnStep /\ phase = "Attached"
\* At the bound the continuation is admitted with no turn of its own.
AuditWitnessWithheldAtTheBoundStep ==
    AuditJobEndWithheldStep /\ phase \in {"Idle", "Attached"}
\* The same while a run is in flight.
AuditWitnessWithheldWhileRunningStep ==
    AuditJobEndWithheldStep /\ phase = "Running"
\* The reset takes the chain from the bound to zero.
AuditWitnessResetFromTheBoundStep ==
    /\ audit_step' = "reset"
    /\ starter_continuation_chain = AuditChainBound
    /\ starter_continuation_chain' = 0
\* A reset input that is not due leaves the chain at the bound.
AuditWitnessResetKeptAtTheBoundStep ==
    /\ audit_step' = "reset_kept"
    /\ starter_continuation_chain = AuditChainBound
    /\ starter_continuation_chain' = AuditChainBound
\* After the bound and a reset a job-end turn is admitted again.
AuditWitnessTurnAfterResetStep ==
    AuditJobEndTurnStep /\ audit_bound_reached /\ starter_continuation_chain' = 1
\* A release gives a place back at the bound.
AuditWitnessReleaseFromTheBoundStep ==
    /\ audit_step' = "release"
    /\ starter_continuation_chain = AuditChainBound
\* The same while a run is in flight.
AuditWitnessReleaseWhileRunningStep ==
    audit_step' = "release" /\ phase = "Running"
\* A release asked for a chain at zero changes nothing.
AuditWitnessReleaseKeptAtZeroStep ==
    audit_step' = "release_kept" /\ phase \in {"Idle", "Attached"}
\* A ninth job-end turn in a row with no reset between: a release gave back
\* a place that a job-end turn had taken. The machine does not say whose
\* place a release gives back (see the header).
AuditWitnessNinthTurnAfterAReleaseStep ==
    AuditJobEndTurnStep /\ audit_turns_in_a_row' > AuditChainBound

NotAuditWitnessChainReachesTheBound ==
    [][~AuditWitnessChainReachesTheBoundStep]_<<vars, auditVars>>
NotAuditWitnessReservationReachesTheBound ==
    [][~AuditWitnessReservationReachesTheBoundStep]_<<vars, auditVars>>
NotAuditWitnessTurnWhileAttached ==
    [][~AuditWitnessTurnWhileAttachedStep]_<<vars, auditVars>>
NotAuditWitnessWithheldAtTheBound ==
    [][~AuditWitnessWithheldAtTheBoundStep]_<<vars, auditVars>>
NotAuditWitnessWithheldWhileRunning ==
    [][~AuditWitnessWithheldWhileRunningStep]_<<vars, auditVars>>
NotAuditWitnessResetFromTheBound ==
    [][~AuditWitnessResetFromTheBoundStep]_<<vars, auditVars>>
NotAuditWitnessResetKeptAtTheBound ==
    [][~AuditWitnessResetKeptAtTheBoundStep]_<<vars, auditVars>>
NotAuditWitnessTurnAfterReset ==
    [][~AuditWitnessTurnAfterResetStep]_<<vars, auditVars>>
NotAuditWitnessReleaseFromTheBound ==
    [][~AuditWitnessReleaseFromTheBoundStep]_<<vars, auditVars>>
NotAuditWitnessReleaseWhileRunning ==
    [][~AuditWitnessReleaseWhileRunningStep]_<<vars, auditVars>>
NotAuditWitnessReleaseKeptAtZero ==
    [][~AuditWitnessReleaseKeptAtZeroStep]_<<vars, auditVars>>
NotAuditWitnessNinthTurnAfterARelease ==
    [][~AuditWitnessNinthTurnAfterAReleaseStep]_<<vars, auditVars>>
====
