---- MODULE starter_continuation_chain_audit ----
\* Hand-written bounded audit of the chain of job-end turns.
\*
\* The end of a background job the session's own agent started is admitted as
\* a turn of its own (the job-end continuation, asked by its own input
\* ResolveStarterJobEndAdmissionPlan and staged as a queued content turn).
\* Such turns can follow each other with no person or peer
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
\* The end of a governed starter's job starts its turn by another path: the
\* wake that hands the end over first reserves the turn's place in the same
\* chain (ReserveStarterJobEndedTurn) and settles the reservation once
\* (SettleStarterJobEndedTurnReservation). The Reserved arm adds one below
\* the bound while no run is in flight, opens the reservation and gives it
\* the next serial; the Withheld arm answers at the bound and changes
\* nothing. A settle is taken only while a reservation is open and only for
\* the serial asked last: committed, the Kept arm closes it and the place
\* stays (one governed job-end turn); not committed, the Released arm closes
\* it and gives the place back. Any other settle has no arm. A reservation
\* asked while one is still open takes a new place: the earlier one stays
\* counted and can no longer be settled (the machine cannot know whether
\* its wake committed). A content input's reset leaves the open
\* reservation its one place (ResetStarterContinuationChainHoldingReservation)
\* and nothing else.
\*
\* This audit keeps the generated MeerkatMachine model unchanged and drives
\* one session through the initialization, the registration, the placement
\* (Attached) and the start of a run (Running), and in every phase: the
\* five arms of the job-end admission input with a job-end continuation,
\* with and without a run in flight and an active turn boundary; every
\* other admission arm of the machine (all thirty-three) with a second
\* input of every admission input kind; the
\* chain reset for a prompt of an operator, a prompt of the system and a
\* continuation; the reservation, also while one is open and at the bound;
\* and the settle,
\* committed and not, of the reservation asked last and of the one asked
\* before it (a late settle). Neither input is governed (no authority
\* binding). A job-end turn is a job-end
\* continuation staged as a content turn, or a committed settle; the audit
\* counts them since the last reset (audit_turns_in_a_row), and the
\* reservations left unsettled since then (audit_unsettled_places).
\* Properties:
\*
\*   every generated invariant of ci.cfg (kept). Two of them are the
\*     machine's own statements of what this audit also holds
\*     (starter_continuation_chain_is_within_its_bound,
\*     open_starter_turn_reservation_holds_a_place): the whole-space run and
\*     the witness runs check them; a seeded-defect run leaves those two
\*     out, so that the defect is refused by the audit property that names
\*     what broke and not by the machine invariant its next state breaks
\*     first;
\*   AuditChainNeverAboveTheBound (invariant): the chain is never above
\*     eight;
\*   AuditChainNeverBelowZero (invariant): nor below zero;
\*   AuditChainCountsEveryJobEndTurn (invariant): at every state the chain
\*     is the job-end turns since the last reset, plus the open
\*     reservation's place, plus the places of the reservations left
\*     unsettled since that reset: no settle, repeated or late, frees the
\*     place of a turn that ran, and no turn runs without a place;
\*   AuditNoNinthJobEndTurnInARow (invariant): so there is no ninth job-end
\*     turn in a row before a content input's reset, with settles that
\*     committed nothing anywhere between;
\*   AuditJobEndArmsAnswerExactlyWhenDue (invariant): for every job-end
\*     request the turn arm is enabled exactly in Idle and Attached, below
\*     the bound, with no run in flight and no active turn boundary, and the
\*     withheld arm exactly at the bound; so below the bound with a turn
\*     active, and in Running, no arm admits it. The job-end admission is
\*     an input of its own, so no arm of ResolveAdmissionPlan can be asked
\*     it: that the runtime asks this input for a job-end continuation,
\*     and no other, is shown by the runtime's rows and not here;
\*   AuditChainCountsJobEndTurns (action property): a job-end turn adds one
\*     to the chain, and nothing but it and a reservation adds to it;
\*   AuditReservationArmsAnswerExactlyWhenDue (invariant): the Reserved arm
\*     is enabled exactly in Idle and Attached, below the bound, with no run
\*     in flight, and the Withheld arm exactly at the bound, whether or not
\*     a reservation is open;
\*   AuditReservationWithheldOnlyAtTheBound (action property): a
\*     reservation is withheld only at the bound and changes nothing;
\*   AuditReservationOnlyBelowTheBoundAndIdle (action property): a
\*     reservation is taken only so, adds one to the chain, opens and takes
\*     the next serial;
\*   AuditSettleArmsAnswerExactlyWhenDue (invariant): for the reservation
\*     asked last, the one before it and the one after it, committed and
\*     not: the Kept arm is enabled exactly for the open reservation asked
\*     last, committed, and the Released arm exactly for it, not committed;
\*     a settle with none open, or of another reservation, has no arm;
\*   AuditSettleOnlyTheOpenReservation (action property): a settle is taken
\*     only while one is open and only naming the one asked last;
\*   AuditSettleClosesAndGivesBackOnePlace (action property): every settle
\*     closes the reservation and stages no turn; Kept leaves the chain,
\*     Released takes one from it;
\*   AuditOnlyAReservationOpensAndASettleCloses (action property): nothing
\*     else opens or closes a reservation;
\*   AuditJobEndTurnOnlyBelowTheBound (action property): a job-end
\*     continuation is staged as a content turn only below the bound;
\*   AuditJobEndTurnOnlyWhileNoTurnIsActive (action property): and only in
\*     Idle or Attached, for a request with no run in flight and no active
\*     turn boundary;
\*   AuditWithheldOnlyAtTheBound (action property): a job-end continuation
\*     is admitted without a turn of its own only at the bound, and leaves
\*     the chain as it is;
\*   AuditChainFallsOnlyByAResetOrARelease (action property): only the
\*     reset and a released settle lower the chain: the reset to the open
\*     reservation's place (one or zero), the release by one;
\*   AuditResetArmsAnswerExactlyWhenDue (invariant): for either input and
\*     every input kind and origin, for an admitted input of a content kind
\*     whose origin is not the system the arm that restarts to zero is
\*     enabled exactly with no reservation open and the arm that leaves the
\*     open reservation's place exactly with one open; the Kept arm exactly
\*     for an admitted input otherwise; none for an input that was not
\*     admitted (read in the states of the first four steps, which hold
\*     every phase with and without an admitted input and an open
\*     reservation);
\*   AuditResetOnlyForAContentInputNotTheSystems (action property): a
\*     restarting arm is taken only for such an input, and the Kept arm only
\*     for another and leaves the chain as it is;
\*   AuditResetKeepsTheOpenPlace (action property): a reset leaves the
\*     reservation as it is and the chain at the open reservation's place.
\*
\* AuditWitness* operators are reachability goals the runner checks as
\* expected violations, so the properties are not vacuous. The eight job-end
\* turns a chain needs put the goals nine to thirteen steps deep, so the
\* runner looks for them in a narrow space (AuditPathSpec: one job-end
\* request and, as the second input, a prompt): every step of it is a step
\* of the whole space (AuditSpec), so what it reaches the whole space
\* reaches. With --mutants the runner also checks that twenty-seven seeded
\* defects are refused, each by the property it breaks: a turn arm without
\* its bound guard, a turn arm whose bound admits one more, a turn that
\* does not count, a turn admitted with an active turn boundary, a
\* withheld arm without its bound guard, a prompt admission that zeroes
\* the chain, a reset without its origin
\* guard, a reset without its kind guard, a Kept arm without its guard, a
\* reset for an input that was not admitted, a reservation without its
\* bound guard, one taken while a run is in flight, one that does not
\* count, a Withheld reservation arm without its bound guard, a Withheld
\* reservation arm that opens a reservation; a release
\* enabled whenever the chain is above zero (eight job-end turns, one
\* release of no reservation, a ninth: the trace this audit first found on
\* the release arm of an earlier text), a settle after its reservation was
\* kept, a committed settle with nothing open, the late settle of an
\* earlier reservation while a later one is open, a settle that can be
\* repeated, a release with nothing open at a chain of zero, a Kept arm
\* that answers a settle that committed nothing, a prompt admission that
\* closes the open reservation; and a content reset that forgets the open
\* reservation (refused by the count, and again by the ninth turn it leads
\* to: reset, eight turns and the kept settle, or reset, a turn, the
\* release and eight more), a holding reset arm without its guard, and a
\* reset that closes the open reservation.
\*
\* The whole-space run compares states by every machine variable but the
\* reservation serial, and by the sum of the audit's two counts; the
\* witness runs by the same machine variables and every audit variable (the
\* runner writes both views from the model's own variable list). The serial
\* only names the reservation asked last: the arms read it in one guard
\* (the settle names the one asked last) and add one to it, and the audit
\* names a settle's reservation relative to it, so two states that differ
\* in it alone have the same steps. The count invariant reads the two
\* counts only through their sum, and every step changes the sum by what
\* the step and the machine state decide (a job-end turn and a reservation
\* asked while one is open add one, a reset zeroes it), so two states that
\* differ only in how the sum splits have the same steps and the same
\* answer; that the turns alone never pass eight follows from that count
\* and the chain's bound. The audit's other variables name the last step
\* and whether the chain has been at the bound; every step writes them, the
\* properties read them primed, and only two witnesses read the last one
\* unprimed, in runs whose view holds it. So in the whole-space run two
\* states that differ in those alone have the same steps, and TLC still
\* checks every step it generates. The runner refuses the view when another
\* unprimed read appears.
\*
\* What the session machine does not say, so this audit cannot:
\*   - that a job's end was handed over, or that its turn was started: a
\*     reservation names no operation, and no arm writes anything about the
\*     end. One ended job is one turn because the delivery inbox claims one
\*     key per owner session and job id, once (one admission index entry,
\*     reserved and then applied, hand-written rows; one input under that
\*     admission key), and the delivery row's applied or refused status is
\*     the generated runtime-delivery machine's. Which end a wake hands
\*     over, that the wake's cursors move through that end only, and that a
\*     later end waits for the earlier delivery are runtime and carrier
\*     code. These are held by rows, not by this audit;
\*   - whether a wake that never settled had committed: its reservation
\*     stays counted and frees nothing. A wake that ended before settling
\*     does not block the next reservation below the bound; after a host
\*     dies between reserving and settling, the starter has one job-end
\*     turn fewer until a later content input. The limit is never exceeded;
\*   - that the wake states truly whether it committed, and settles the
\*     reservation it asked;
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
    audit_admission,         \* exact admission action and host observations
    audit_step,              \* the kind of the last audit step
    audit_step_active_turn,  \* the last job-end request named a run in flight
                             \* or an active turn boundary
    audit_step_restarts,     \* the last reset named a content kind whose
                             \* origin is not the system
    audit_step_own,          \* the last settle named the reservation that
                             \* was asked last
    audit_bound_reached,     \* the chain has been at the bound
    audit_turns_in_a_row,    \* job-end turns since the last reset
    audit_unsettled_places   \* reservations since the last reset that were
                             \* still open when the next one was asked

auditVars == <<audit_admission, audit_step, audit_step_active_turn, audit_step_restarts, audit_step_own, audit_bound_reached, audit_turns_in_a_row, audit_unsettled_places>>

\* The whole-space run compares states by AuditMachineView: every machine
\* variable but the reservation serial, and the sum of the audit's two
\* counts. The
\* witness runs compare them by AuditSerialFreeView: the same machine
\* variables and every audit variable. The runner writes both definitions
\* from the model's own variable list on every run (module
\* starter_continuation_chain_audit_view, which extends this one).

AuditSession == "sessionid_1"
AuditRuntime == "runtime_1"
AuditRun == "runid_1"
AuditJobEnd == "input_job_end"
AuditOther == "input_other"

\* The chain bound, written out as the two arms' guards read it.
AuditChainBound == 8

AuditLanes == {None, Some("Queue"), Some("Steer")}

\* A job-end continuation asked by its own input, under every activity
\* reading. That input carries no kind, lane, shape or silent-intent
\* answer: the runtime asks it only for a job-end continuation.
AuditJobEndRequests ==
    [input : {AuditJobEnd}, running : BOOLEAN, boundary : BOOLEAN]

\* The job-end requests of the narrow space: no active turn boundary, with
\* and without a run in flight.
AuditPathJobEndRequests ==
    {p \in AuditJobEndRequests : ~p.boundary}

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
AuditAdmit(Arm(_, _, _, _, _, _, _, _, _, _, _, _), name, p) ==
    /\ Arm(p.input, None, None, p.kind, p.lane, p.continuation, p.shape, p.silent, None,
        p.running, p.boundary, FALSE)
    /\ audit_admission' = [arm |-> name, phase |-> phase, input |-> p.input,
         kind |-> p.kind, lane |-> p.lane, continuation |-> p.continuation,
         shape |-> p.shape, silent |-> p.silent, running |-> p.running,
         boundary |-> p.boundary, without_wake |-> FALSE]

\* One arm of the job-end admission input applied to a job-end request; no
\* authority binding, no batch key, nothing superseded, with a wake.
AuditJobEndAdmit(Arm(_, _, _, _, _, _, _), name, p) ==
    /\ Arm(p.input, None, None, None, p.running, p.boundary, FALSE)
    /\ audit_admission' = [arm |-> name, phase |-> phase, input |-> p.input,
         running |-> p.running, boundary |-> p.boundary, without_wake |-> FALSE]

\* The arm that gives a job-end continuation a turn of its own.
AuditTurnArms(p) ==
    \/ AuditJobEndAdmit(ResolveAdmissionPlanStarterJobEndedContinuationIdle, "ResolveAdmissionPlanStarterJobEndedContinuationIdle", p)
    \/ AuditJobEndAdmit(ResolveAdmissionPlanStarterJobEndedContinuationAttached, "ResolveAdmissionPlanStarterJobEndedContinuationAttached", p)

\* The arm that admits it as the ordinary detached wake.
AuditWithheldArms(p) ==
    \/ AuditJobEndAdmit(ResolveAdmissionPlanStarterJobEndedContinuationWithheldIdle, "ResolveAdmissionPlanStarterJobEndedContinuationWithheldIdle", p)
    \/ AuditJobEndAdmit(ResolveAdmissionPlanStarterJobEndedContinuationWithheldAttached, "ResolveAdmissionPlanStarterJobEndedContinuationWithheldAttached", p)
    \/ AuditJobEndAdmit(ResolveAdmissionPlanStarterJobEndedContinuationWithheldRunning, "ResolveAdmissionPlanStarterJobEndedContinuationWithheldRunning", p)

\* Every other admission arm of the machine. The runner fails when the
\* generated model holds an admission arm this module does not name.
AuditOtherArms(p) ==
    \/ AuditAdmit(ResolveAdmissionPlanRequestedTerminalQueueIdle, "ResolveAdmissionPlanRequestedTerminalQueueIdle", p)
    \/ AuditAdmit(ResolveAdmissionPlanRequestedTerminalQueueAttached, "ResolveAdmissionPlanRequestedTerminalQueueAttached", p)
    \/ AuditAdmit(ResolveAdmissionPlanRequestedTerminalQueueRunning, "ResolveAdmissionPlanRequestedTerminalQueueRunning", p)
    \/ AuditAdmit(ResolveAdmissionPlanRequestedTerminalSteerIdle, "ResolveAdmissionPlanRequestedTerminalSteerIdle", p)
    \/ AuditAdmit(ResolveAdmissionPlanRequestedTerminalSteerAttached, "ResolveAdmissionPlanRequestedTerminalSteerAttached", p)
    \/ AuditAdmit(ResolveAdmissionPlanRequestedTerminalSteerRunning, "ResolveAdmissionPlanRequestedTerminalSteerRunning", p)
    \/ AuditAdmit(ResolveAdmissionPlanRequestedQueueIdle, "ResolveAdmissionPlanRequestedQueueIdle", p)
    \/ AuditAdmit(ResolveAdmissionPlanRequestedQueueAttached, "ResolveAdmissionPlanRequestedQueueAttached", p)
    \/ AuditAdmit(ResolveAdmissionPlanRequestedQueueRunning, "ResolveAdmissionPlanRequestedQueueRunning", p)
    \/ AuditAdmit(ResolveAdmissionPlanRequestedSteerIdle, "ResolveAdmissionPlanRequestedSteerIdle", p)
    \/ AuditAdmit(ResolveAdmissionPlanRequestedSteerAttached, "ResolveAdmissionPlanRequestedSteerAttached", p)
    \/ AuditAdmit(ResolveAdmissionPlanRequestedSteerRunning, "ResolveAdmissionPlanRequestedSteerRunning", p)
    \/ AuditAdmit(ResolveAdmissionPlanDefaultQueueKindIdle, "ResolveAdmissionPlanDefaultQueueKindIdle", p)
    \/ AuditAdmit(ResolveAdmissionPlanDefaultQueueKindAttached, "ResolveAdmissionPlanDefaultQueueKindAttached", p)
    \/ AuditAdmit(ResolveAdmissionPlanDefaultQueueKindRunning, "ResolveAdmissionPlanDefaultQueueKindRunning", p)
    \/ AuditAdmit(ResolveAdmissionPlanDefaultPeerMessageOrRequestIdle, "ResolveAdmissionPlanDefaultPeerMessageOrRequestIdle", p)
    \/ AuditAdmit(ResolveAdmissionPlanDefaultPeerMessageOrRequestAttached, "ResolveAdmissionPlanDefaultPeerMessageOrRequestAttached", p)
    \/ AuditAdmit(ResolveAdmissionPlanDefaultPeerMessageOrRequestRunning, "ResolveAdmissionPlanDefaultPeerMessageOrRequestRunning", p)
    \/ AuditAdmit(ResolveAdmissionPlanPeerResponseProgressIdle, "ResolveAdmissionPlanPeerResponseProgressIdle", p)
    \/ AuditAdmit(ResolveAdmissionPlanPeerResponseProgressAttached, "ResolveAdmissionPlanPeerResponseProgressAttached", p)
    \/ AuditAdmit(ResolveAdmissionPlanPeerResponseProgressRunning, "ResolveAdmissionPlanPeerResponseProgressRunning", p)
    \/ AuditAdmit(ResolveAdmissionPlanDefaultPeerResponseTerminalIdle, "ResolveAdmissionPlanDefaultPeerResponseTerminalIdle", p)
    \/ AuditAdmit(ResolveAdmissionPlanDefaultPeerResponseTerminalAttached, "ResolveAdmissionPlanDefaultPeerResponseTerminalAttached", p)
    \/ AuditAdmit(ResolveAdmissionPlanDefaultPeerResponseTerminalRunning, "ResolveAdmissionPlanDefaultPeerResponseTerminalRunning", p)
    \/ AuditAdmit(ResolveAdmissionPlanDefaultContinuationIdle, "ResolveAdmissionPlanDefaultContinuationIdle", p)
    \/ AuditAdmit(ResolveAdmissionPlanDefaultContinuationAttached, "ResolveAdmissionPlanDefaultContinuationAttached", p)
    \/ AuditAdmit(ResolveAdmissionPlanDefaultContinuationRunning, "ResolveAdmissionPlanDefaultContinuationRunning", p)
    \/ AuditAdmit(ResolveAdmissionPlanWorkgraphAttentionContinuationIdle, "ResolveAdmissionPlanWorkgraphAttentionContinuationIdle", p)
    \/ AuditAdmit(ResolveAdmissionPlanWorkgraphAttentionContinuationAttached, "ResolveAdmissionPlanWorkgraphAttentionContinuationAttached", p)
    \/ AuditAdmit(ResolveAdmissionPlanWorkgraphAttentionContinuationRunning, "ResolveAdmissionPlanWorkgraphAttentionContinuationRunning", p)
    \/ AuditAdmit(ResolveAdmissionPlanOperationIdle, "ResolveAdmissionPlanOperationIdle", p)
    \/ AuditAdmit(ResolveAdmissionPlanOperationAttached, "ResolveAdmissionPlanOperationAttached", p)
    \/ AuditAdmit(ResolveAdmissionPlanOperationRunning, "ResolveAdmissionPlanOperationRunning", p)

\* The second input is asked through ResolveAdmissionPlan, whose arms are
\* the other arms; the job-end arms are another input's.
AuditAnyArm(p) == AuditOtherArms(p)

\* The reservation of a governed starter's turn, and its answer at the bound.
AuditReserveArms(running) ==
    \/ ReserveStarterJobEndedTurnReservedIdle(running)
    \/ ReserveStarterJobEndedTurnReservedAttached(running)
AuditReserveWithheldArms(running) ==
    \/ ReserveStarterJobEndedTurnWithheldIdle(running)
    \/ ReserveStarterJobEndedTurnWithheldAttached(running)
    \/ ReserveStarterJobEndedTurnWithheldRunning(running)

\* The settle of a reservation by the wake that asked it: committed (the
\* place stays) and not committed (the place is given back).
AuditSettleKeptArms(r, c) ==
    \/ SettleStarterJobEndedTurnReservationKeptIdle(r, c)
    \/ SettleStarterJobEndedTurnReservationKeptAttached(r, c)
    \/ SettleStarterJobEndedTurnReservationKeptRunning(r, c)
AuditSettleReleasedArms(r, c) ==
    \/ SettleStarterJobEndedTurnReservationReleasedIdle(r, c)
    \/ SettleStarterJobEndedTurnReservationReleasedAttached(r, c)
    \/ SettleStarterJobEndedTurnReservationReleasedRunning(r, c)

\* The reservations a settle step names: the one asked last, and the one
\* asked before it (the late settle of an earlier wake).
AuditSettleNames ==
    {starter_turn_reservation_serial}
        \cup (IF starter_turn_reservation_serial > 0
              THEN {starter_turn_reservation_serial - 1} ELSE {})

\* The place an open reservation holds in the chain.
AuditOpenPlace == IF starter_turn_reservation_open THEN 1 ELSE 0

\* The reset input restarts the chain for a content kind whose origin is not
\* the system, written out as the two arms' guards read it.
AuditRestarts(kind, origin) == kind \in AuditContentKinds /\ origin # "System"

\* The arms that restart the chain (to zero with no reservation open; to
\* the open reservation's one place with one open), and the arm that keeps
\* it.
AuditResetToZeroArms(input, kind, origin) ==
    \/ ResetStarterContinuationChainIdle(input, kind, origin)
    \/ ResetStarterContinuationChainAttached(input, kind, origin)
    \/ ResetStarterContinuationChainRunning(input, kind, origin)
AuditResetHoldingArms(input, kind, origin) ==
    \/ ResetStarterContinuationChainHoldingReservationIdle(input, kind, origin)
    \/ ResetStarterContinuationChainHoldingReservationAttached(input, kind, origin)
    \/ ResetStarterContinuationChainHoldingReservationRunning(input, kind, origin)
AuditResetArms(input, kind, origin) ==
    AuditResetToZeroArms(input, kind, origin) \/ AuditResetHoldingArms(input, kind, origin)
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
    /\ step = "job_end"
    /\ AuditJobEnd \in DOMAIN input_runtime_execution_kind'
    /\ input_runtime_execution_kind'[AuditJobEnd] = "ContentTurn"

\* A job-end turn is a job-end continuation staged as a content turn, or a
\* committed settle (one governed turn).
AuditHistoryOwn(step, active, restarts, own) ==
    /\ IF step \in {"job_end", "other"} THEN TRUE ELSE audit_admission' = None
    /\ audit_step' = step
    /\ audit_step_active_turn' = active
    /\ audit_step_restarts' = restarts
    /\ audit_step_own' = own
    /\ audit_bound_reached' =
         (audit_bound_reached \/ starter_continuation_chain' = AuditChainBound)
    /\ audit_turns_in_a_row' =
         (IF step = "reset" THEN 0
          ELSE IF AuditStagedAJobEndTurn(step) \/ step = "settle_kept"
               THEN audit_turns_in_a_row + 1
          ELSE audit_turns_in_a_row)
    /\ audit_unsettled_places' =
         (IF step = "reset" THEN 0
          ELSE IF step = "reserve" /\ starter_turn_reservation_open
               THEN audit_unsettled_places + 1
          ELSE audit_unsettled_places)

AuditHistory(step, active, restarts) == AuditHistoryOwn(step, active, restarts, FALSE)

\* The audit's steps over a set of job-end requests and a set of requests of
\* the second input.
AuditStepsOver(job_end_requests, other_requests) ==
    \/ AuditLifecycle /\ AuditHistory("lifecycle", FALSE, FALSE)
    \/ \E p \in job_end_requests :
        /\ AuditTurnArms(p) \/ AuditWithheldArms(p)
        /\ AuditHistory("job_end", p.running \/ p.boundary, FALSE)
    \/ \E p \in other_requests : AuditAnyArm(p) /\ AuditHistory("other", FALSE, FALSE)
    \/ \E running \in BOOLEAN :
        AuditReserveArms(running) /\ AuditHistory("reserve", running, FALSE)
    \/ \E running \in BOOLEAN :
        AuditReserveWithheldArms(running)
            /\ AuditHistory("reserve_withheld", running, FALSE)
    \/ \E r \in AuditSettleNames, c \in BOOLEAN :
        LET own == (r = starter_turn_reservation_serial) IN
        \/ AuditSettleKeptArms(r, c)
             /\ AuditHistoryOwn("settle_kept", FALSE, FALSE, own)
        \/ AuditSettleReleasedArms(r, c)
             /\ AuditHistoryOwn("settle_released", FALSE, FALSE, own)
    \/ \E r \in AuditResetSteps :
        \/ /\ AuditResetArms(AuditOther, r[1], r[2])
           /\ AuditHistory("reset", FALSE, AuditRestarts(r[1], r[2]))
        \/ /\ AuditResetKeptArms(AuditOther, r[1], r[2])
           /\ AuditHistory("reset_kept", FALSE, AuditRestarts(r[1], r[2]))

AuditInit ==
    /\ Init
    /\ audit_admission = None
    /\ audit_step = "init"
    /\ audit_step_active_turn = FALSE
    /\ audit_step_restarts = FALSE
    /\ audit_step_own = FALSE
    /\ audit_bound_reached = FALSE
    /\ audit_turns_in_a_row = 0
    /\ audit_unsettled_places = 0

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

AuditJobEndStep == audit_step' = "job_end"

\* A job-end admission that stages the continuation as a content turn.
AuditJobEndTurnStep == AuditStagedAJobEndTurn(audit_step')

\* A job-end admission that stages no turn of its own.
AuditJobEndWithheldStep ==
    /\ AuditJobEndStep
    /\ ~AuditJobEndTurnStep

AuditChainNeverAboveTheBound == starter_continuation_chain <= AuditChainBound

AuditChainNeverBelowZero == starter_continuation_chain >= 0

\* The chain is the job-end turns since the last reset, the place of the
\* open reservation and the places of the reservations left unsettled since
\* that reset, at every state: no settle, repeated or late, frees the place
\* of a turn that ran, and no turn runs without a place.
AuditChainCountsEveryJobEndTurn ==
    starter_continuation_chain =
        audit_turns_in_a_row + AuditOpenPlace + audit_unsettled_places

\* So there is no ninth job-end turn in a row before a content input's
\* reset: the count above and the chain's bound give it at every state (the
\* places of unsettled reservations are never negative). It is also read
\* directly, in every run.
AuditNoNinthJobEndTurnInARow == audit_turns_in_a_row <= AuditChainBound

AuditJobEndArmsAnswerExactlyWhenDue ==
    \A p \in AuditJobEndRequests :
        /\ (ENABLED AuditTurnArms(p)) =
             (/\ phase \in {"Idle", "Attached"}
              /\ ~p.running
              /\ ~p.boundary
              /\ starter_continuation_chain < AuditChainBound)
        /\ (ENABLED AuditWithheldArms(p)) =
             (/\ phase \in {"Idle", "Attached", "Running"}
              /\ p.running = (phase = "Running")
              /\ starter_continuation_chain >= AuditChainBound)

AuditAdmissionRuntimeMatchesPhase ==
    [][audit_step' \in {"job_end", "other"} =>
         audit_admission'.running = (audit_admission'.phase = "Running")
      ]_<<vars, auditVars>>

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
         /\ starter_turn_reservation_open'
         /\ starter_turn_reservation_serial' = starter_turn_reservation_serial + 1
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
         \/ (audit_step' = "reset" /\ starter_continuation_chain' = AuditOpenPlace)
         \/ (audit_step' = "settle_released"
               /\ starter_continuation_chain' = starter_continuation_chain - 1)
      ]_<<vars, auditVars>>

AuditReservationWithheldOnlyAtTheBound ==
    [][audit_step' = "reserve_withheld" =>
         /\ starter_continuation_chain = AuditChainBound
         /\ starter_continuation_chain' = starter_continuation_chain
         /\ starter_turn_reservation_open' = starter_turn_reservation_open
         /\ starter_turn_reservation_serial' = starter_turn_reservation_serial
      ]_<<vars, auditVars>>

AuditSettleArmsAnswerExactlyWhenDue ==
    \A r \in AuditSettleNames \cup {starter_turn_reservation_serial + 1}, c \in BOOLEAN :
        LET due == /\ phase \in {"Idle", "Attached", "Running"}
                   /\ starter_turn_reservation_open
                   /\ r = starter_turn_reservation_serial
        IN /\ (ENABLED AuditSettleKeptArms(r, c)) = (due /\ c)
           /\ (ENABLED AuditSettleReleasedArms(r, c)) =
                (due /\ ~c /\ starter_continuation_chain > 0)

AuditSettleStep == audit_step' \in {"settle_kept", "settle_released"}

AuditSettleOnlyTheOpenReservation ==
    [][AuditSettleStep => (starter_turn_reservation_open /\ audit_step_own')
      ]_<<vars, auditVars>>

AuditSettleClosesAndGivesBackOnePlace ==
    [][/\ AuditSettleStep =>
            /\ ~starter_turn_reservation_open'
            /\ input_runtime_execution_kind' = input_runtime_execution_kind
       /\ audit_step' = "settle_kept" =>
            starter_continuation_chain' = starter_continuation_chain
       /\ audit_step' = "settle_released" =>
            /\ starter_continuation_chain > 0
            /\ starter_continuation_chain' = starter_continuation_chain - 1
      ]_<<vars, auditVars>>

\* Only a reservation opens one, and only a settle closes it.
AuditOnlyAReservationOpensAndASettleCloses ==
    [][starter_turn_reservation_open' # starter_turn_reservation_open =>
         \/ (audit_step' = "reserve" /\ starter_turn_reservation_open')
         \/ (AuditSettleStep /\ ~starter_turn_reservation_open')
      ]_<<vars, auditVars>>

\* A reset leaves the open reservation open and its one place in the chain.
AuditResetKeepsTheOpenPlace ==
    [][audit_step' = "reset" =>
         /\ starter_turn_reservation_open' = starter_turn_reservation_open
         /\ starter_continuation_chain' = AuditOpenPlace
      ]_<<vars, auditVars>>

\* The reset arms read the phase, whether the input was admitted, the kind
\* and the origin only, so they are read in the states of the first four
\* steps (each phase is entered within three, and an input admitted within
\* one more), not in every state.
AuditResetArmsAnswerExactlyWhenDue ==
    model_step_count <= 4 =>
        \A input \in {AuditOther, AuditJobEnd} :
            \A kind \in AdmissionInputKindValues, origin \in AdmissionInputOriginKindValues :
                /\ (ENABLED AuditResetToZeroArms(input, kind, origin)) =
                     (/\ phase \in {"Idle", "Attached", "Running"}
                      /\ AuditAdmitted(input)
                      /\ AuditRestarts(kind, origin)
                      /\ ~starter_turn_reservation_open)
                /\ (ENABLED AuditResetHoldingArms(input, kind, origin)) =
                     (/\ phase \in {"Idle", "Attached", "Running"}
                      /\ AuditAdmitted(input)
                      /\ AuditRestarts(kind, origin)
                      /\ starter_turn_reservation_open)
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
\* Eight reservations in a row, none settled: each takes a new place (a wake
\* that ended before it settled does not block the next below the bound),
\* and the ninth is withheld.
AuditWitnessNinthReservationWithheldStep ==
    audit_step' = "reserve_withheld" /\ audit_unsettled_places' = AuditChainBound - 1
\* A later reservation is kept while an earlier one was never settled; in
\* the state that leaves, a late settle of the earlier one has no arm
\* (AuditSettleArmsAnswerExactlyWhenDue).
AuditWitnessKeptAfterAnUnsettledReservationStep ==
    audit_step' = "settle_kept" /\ audit_unsettled_places' > 0
\* A content input's reset then restores those places: the reservation
\* still open keeps its one place across it.
AuditWitnessResetRestoresUnsettledPlacesStep ==
    /\ audit_step' = "reset"
    /\ audit_unsettled_places = AuditChainBound - 1
    /\ starter_turn_reservation_open
    /\ starter_continuation_chain' = 1
\* After the bound and a release the chain reaches the bound again by a
\* job-end turn: eight in a row with a settle that committed nothing between.
AuditWitnessBoundAgainAfterAReleaseStep ==
    AuditJobEndTurnStep /\ audit_bound_reached /\ starter_continuation_chain' = AuditChainBound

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
NotAuditWitnessNinthReservationWithheld ==
    [][~AuditWitnessNinthReservationWithheldStep]_<<vars, auditVars>>
NotAuditWitnessKeptAfterAnUnsettledReservation ==
    [][~AuditWitnessKeptAfterAnUnsettledReservationStep]_<<vars, auditVars>>
NotAuditWitnessResetRestoresUnsettledPlaces ==
    [][~AuditWitnessResetRestoresUnsettledPlacesStep]_<<vars, auditVars>>
NotAuditWitnessBoundAgainAfterARelease ==
    [][~AuditWitnessBoundAgainAfterAReleaseStep]_<<vars, auditVars>>
====
