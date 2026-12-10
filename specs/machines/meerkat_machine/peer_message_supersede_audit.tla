---- MODULE peer_message_supersede_audit ----
\* Hand-written bounded audit of the latest-wins rule for peer messages: a
\* later peer message supersedes the earlier input its admission names only
\* when, at the later message's acceptance, that input is tracked, still
\* waits in a lane (no run has taken it), is not joined to a live boundary
\* and has the later message's batch key.
\*
\* The three admission arms ResolveAdmissionPlanRequestedQueue,
\* ResolveAdmissionPlanRequestedSteer and
\* ResolveAdmissionPlanDefaultPeerMessageOrRequest take the earlier input as
\* existing_superseded_input_id. Which earlier input is offered is the
\* driver's choice (it keys messages by sender and topic); the machine sees
\* only the id. An arm refuses an offer whose batch key differs from the new
\* input's, and it plans the existing action Supersede with that input as
\* target (admission_authorized_existing_actions and
\* admission_authorized_existing_targets) only for input_kind PeerMessage
\* whose offered input is in input_phases, in input_lane and not in
\* input_live_boundary_join_run, and never for an input id that is already
\* tracked. The acceptance of the planner (QueueAccepted, SteerAccepted)
\* applies the plan in its own step: when the target is still tracked, still
\* in a lane, not joined and of the planner's batch key, it ends the target
\* with the phase and the terminal kind Superseded and records superseded_by.
\* It removes the plan whether it applied it or not. SupersedeInput keeps its
\* name and its guards (the plan, the batch key, a target that waits in a
\* lane, a superseder that is tracked and waits in a lane); with the plan
\* gone at the acceptance no state enables it.
\*
\* The audit keeps the generated model's variables, Init, actions and
\* invariants unchanged. A deterministic prefix admits and accepts one
\* earlier peer message (AuditEarly), either into an idle registered session
\* (AuditPhaseName "idle") or beside a going run of a prompt
\* (AuditPhaseName "running"; the earlier message waits in the lane
\* AuditEarlyLaneName). TLC then explores a later input (AuditLate, of kind
\* AuditLateKindName and batch key AuditLateKeyName) through the three arms
\* in their Idle and Running forms, with every offer the driver could make
\* (none, the earlier input, an id the machine never admitted), at any step
\* and again after it is tracked; its acceptance; SupersedeInput in both
\* directions; a run taking any message (Prepare and StageForRun) and giving
\* it back to a lane; the live-boundary join of any message with its
\* resolutions; and the abandonment of any message. With AuditChainName
\* "three" a third, newest peer message of the later input's key arrives the
\* same way and may offer either of the other two.
\*
\* The TLC config is DERIVED from the generated ci.cfg on every run by
\* peer_message_supersede_audit.sh, so a DSL change never leaves the audit on
\* a stale constant block. The runner checks, per configuration:
\*   - AuditPlanOnlyForUnreadTracked (action property): a step that plans
\*     Supersede for an input names a target that, before the step, is
\*     tracked, waits in a lane, is not joined to a live boundary and has the
\*     new input's batch key, and the new input is a peer message;
\*   - AuditNoPlanWrittenForTracked (action property) and
\*     AuditNoPlanForTracked: no step writes a Supersede plan for an input
\*     that is already tracked, and no such plan stands for a tracked input
\*     (the plan lives only between the arm and the acceptance);
\*   - AuditSupersedeOnlyPlanned (action property): a step that ends an input
\*     as Superseded finds it tracked, waiting in a lane and not joined to a
\*     live boundary, under a Supersede plan of another input that names it;
\*   - AuditTakenNeverSuperseded and AuditJoinedNeverSuperseded (action
\*     properties): a step never ends as Superseded an input a run has
\*     taken, nor one joined to a live boundary;
\*   - AuditSupersederLiveAtStep (action property): the input that supersedes
\*     is, after the step, live or delivered and of the same batch key;
\*   - AuditSupersededOnlyAtAccept (action property): an input ends as
\*     Superseded only in the step that makes tracked the input whose plan
\*     named it, and it then names that input as its superseder, so
\*     SupersedeInput, offered at every step, never changes a state;
\*   - AuditSupersededEndsWhole: a Superseded input has the terminal kind
\*     Superseded, names the input that superseded it and waits in no lane;
\*   - AuditNeverDropped (action property): a tracked input stays tracked;
\*   - AuditNothingSuperseded, where the later input is a peer request or has
\*     another batch key: no message is ever Superseded;
\*   - AuditLateNeverAdmitted, where the later input has another batch key
\*     and offers the earlier input: its admission is refused, so it never
\*     gets an admitted lane;
\*   - witnesses (reachability, TLC must report the goal violated): a later
\*     message supersedes an unread earlier one through each arm, idle and
\*     running; a later message is admitted beside an earlier one a run has
\*     taken, and beside one joined to a live boundary; a later request that
\*     offers the earlier input is admitted; a later message of another key
\*     is admitted when it offers nothing;
\*   - stated limits, as witnesses: a replaced message is not given back when
\*     the message that replaced it later ends undelivered
\*     (AuditNeverBothLost), also along a chain of three, where the middle
\*     message ends superseded by the newest (AuditChainNeverAllLost); and a
\*     run takes the later message of a key while the earlier one still
\*     waits in a lane, for each pair of lanes
\*     (AuditLateNeverTakenBesideWaitingEarly): the machine orders the taking
\*     only across keys, the order within a key is the driver's;
\*   - seeded defects (--mutants), on a copy of the generated model: see the
\*     runner.
\* The canonical TLC lane (crates/xtask/tests/machine_verify_all_tlc_test.sh)
\* runs it with --mutants; run a deeper bound by hand with:
\*   specs/machines/meerkat_machine/peer_message_supersede_audit.sh 16 --mutants
\*
\* Scope limits: the Attached forms of the three arms and the Attached,
\* Retired and Stopped forms of the acceptance are not driven (their
\* generated bodies differ from the driven forms only in the phase); the
\* seeded defects edit every form. SupersedeInput's guards carry no seeded
\* defect: no state enables that action, so a cut guard changes no outcome.
\* The generated model has no crash action, so recovery is outside this
\* audit. The read arms that classify a Superseded input as ended are not
\* driven.
EXTENDS model

VARIABLE audit_admission

AuditNoAdmission == audit_admission' = None

\* This receipt is part of each actual successor, not a PrintT candidate.
AuditRecordedAdmission(Arm(_, _, _, _, _, _, _, _, _, _, _, _), name,
                       input, binding, key, kind, lane, continuation, shape,
                       silent, existing, running, boundary, without_wake) ==
    /\ Arm(input, binding, key, kind, lane, continuation, shape, silent, existing,
           running, boundary, without_wake)
    /\ audit_admission' =
         [arm |-> name, phase |-> phase, input |-> input, binding |-> binding,
          key |-> key, kind |-> kind, lane |-> lane, continuation |-> continuation,
          shape |-> shape, silent |-> silent, existing |-> existing,
          running |-> running, boundary |-> boundary, without_wake |-> without_wake]

\* Upper bound on model_step_count, including the deterministic prefix.
CONSTANT AuditMaxSteps

\* "idle" or "running": the session's state when the earlier message arrives.
CONSTANT AuditPhaseName

\* "Queue" or "Steer": the lane the earlier message waits in (running only).
CONSTANT AuditEarlyLaneName

\* The batch keys of the earlier and of the later input: "none" for no key.
CONSTANT AuditEarlyKeyName
CONSTANT AuditLateKeyName

\* "PeerMessage" or "PeerRequest": the later input's kind.
CONSTANT AuditLateKindName

\* "all", or one of "queue", "steer", "default": the arms the later input's
\* admission may take.
CONSTANT AuditArmName

\* "any", "early" or "none": what the later input's admission may offer.
CONSTANT AuditOfferName

\* "two" or "three": with "three" a third, newest peer message of the later
\* input's key arrives too and may offer either of the other two.
CONSTANT AuditChainName

AuditRun == "runid_1"
AuditSession == "sessionid_1"
AuditBatch == "input_batch"
AuditEarly == "input_early"
AuditLate == "input_late"
AuditNewest == "input_newest"
AuditGhost == "input_ghost"
AuditMessages == {AuditEarly, AuditLate, AuditNewest}
AuditLanes == {"Queue", "Steer"}
AuditIsRunning == AuditPhaseName = "running"
AuditPrefixLength == IF AuditIsRunning THEN 10 ELSE 4

AuditKey(name) == IF name = "none" THEN None ELSE Some(name)

AuditOffers ==
    IF AuditOfferName = "none" THEN {None}
    ELSE IF AuditOfferName = "early" THEN {Some(AuditEarly)}
    ELSE {None, Some(AuditEarly), Some(AuditGhost)}

AuditArmAllowed(arm) == AuditArmName = "all" \/ AuditArmName = arm

\* One admission through the three arms, Idle and Running forms, under every
\* turn-append shape and every value of the three runtime observations.
AuditAdmission(input, key_name, kind, existing) ==
    \E shape \in AdmissionTurnAppendShapeValues : \E running \in BOOLEAN : \E boundary \in BOOLEAN : \E without_wake \in BOOLEAN :
        \/ /\ AuditArmAllowed("queue")
           /\ \/ AuditRecordedAdmission(ResolveAdmissionPlanRequestedQueueIdle, "ResolveAdmissionPlanRequestedQueueIdle", input, None, AuditKey(key_name), kind, Some("Queue"), "Ordinary", shape, FALSE, existing, running, boundary, without_wake)
              \/ AuditRecordedAdmission(ResolveAdmissionPlanRequestedQueueRunning, "ResolveAdmissionPlanRequestedQueueRunning", input, None, AuditKey(key_name), kind, Some("Queue"), "Ordinary", shape, FALSE, existing, running, boundary, without_wake)
        \/ /\ AuditArmAllowed("steer")
           /\ \/ AuditRecordedAdmission(ResolveAdmissionPlanRequestedSteerIdle, "ResolveAdmissionPlanRequestedSteerIdle", input, None, AuditKey(key_name), kind, Some("Steer"), "Ordinary", shape, FALSE, existing, running, boundary, without_wake)
              \/ AuditRecordedAdmission(ResolveAdmissionPlanRequestedSteerRunning, "ResolveAdmissionPlanRequestedSteerRunning", input, None, AuditKey(key_name), kind, Some("Steer"), "Ordinary", shape, FALSE, existing, running, boundary, without_wake)
        \/ /\ AuditArmAllowed("default")
           /\ \/ AuditRecordedAdmission(ResolveAdmissionPlanDefaultPeerMessageOrRequestIdle, "ResolveAdmissionPlanDefaultPeerMessageOrRequestIdle", input, None, AuditKey(key_name), kind, None, "Ordinary", shape, FALSE, existing, running, boundary, without_wake)
              \/ AuditRecordedAdmission(ResolveAdmissionPlanDefaultPeerMessageOrRequestRunning, "ResolveAdmissionPlanDefaultPeerMessageOrRequestRunning", input, None, AuditKey(key_name), kind, None, "Ordinary", shape, FALSE, existing, running, boundary, without_wake)

AuditAccept(input) ==
    \/ QueueAcceptedIdle(input)
    \/ QueueAcceptedRunning(input)
    \/ SteerAcceptedIdle(input)
    \/ SteerAcceptedRunning(input)

\* The deterministic prefix. Running: a registered session runs one
\* runtime-loop run of a prompt with the earlier input's batch key, at a
\* model boundary, and the earlier peer message is admitted (offering
\* nothing) and accepted into its lane. Idle: the earlier peer message is
\* admitted and accepted into the Queue lane of an idle registered session.
AuditPrefix ==
    \/ model_step_count = 0 /\ Initialize /\ AuditNoAdmission
    \/ model_step_count = 1 /\ RegisterSessionIdle(AuditSession, None, {}) /\ AuditNoAdmission
    \/ ~AuditIsRunning /\ model_step_count = 2 /\ AuditRecordedAdmission(ResolveAdmissionPlanDefaultPeerMessageOrRequestIdle, "ResolveAdmissionPlanDefaultPeerMessageOrRequestIdle", AuditEarly, None, AuditKey(AuditEarlyKeyName), "PeerMessage", None, "Ordinary", "InTurnEligible", FALSE, None, FALSE, FALSE, FALSE)
    \/ ~AuditIsRunning /\ model_step_count = 3 /\ QueueAcceptedIdle(AuditEarly) /\ AuditNoAdmission
    \/ AuditIsRunning /\ model_step_count = 2 /\ AuditRecordedAdmission(ResolveAdmissionPlanDefaultQueueKindIdle, "ResolveAdmissionPlanDefaultQueueKindIdle", AuditBatch, None, AuditKey(AuditEarlyKeyName), "Prompt", None, "Ordinary", "InTurnEligible", FALSE, None, FALSE, FALSE, FALSE)
    \/ AuditIsRunning /\ model_step_count = 3 /\ QueueAcceptedIdle(AuditBatch) /\ AuditNoAdmission
    \/ AuditIsRunning /\ model_step_count = 4 /\ PrepareIdle(AuditSession, AuditRun) /\ AuditNoAdmission
    \/ AuditIsRunning /\ model_step_count = 5 /\ StageForRunRunning(AuditBatch, AuditRun) /\ AuditNoAdmission
    \/ AuditIsRunning /\ model_step_count = 6 /\ StartConversationRunRunning(AuditRun, "ConversationTurn", "conversation", FALSE, FALSE, 0) /\ AuditNoAdmission
    \/ AuditIsRunning /\ model_step_count = 7 /\ PrimitiveAppliedConversation(AuditRun) /\ AuditNoAdmission
    \/ AuditIsRunning /\ AuditEarlyLaneName = "Steer" /\ model_step_count = 8 /\ AuditRecordedAdmission(ResolveAdmissionPlanRequestedSteerRunning, "ResolveAdmissionPlanRequestedSteerRunning", AuditEarly, None, AuditKey(AuditEarlyKeyName), "PeerMessage", Some("Steer"), "Ordinary", "InTurnEligible", FALSE, None, TRUE, TRUE, FALSE)
    \/ AuditIsRunning /\ AuditEarlyLaneName = "Steer" /\ model_step_count = 9 /\ SteerAcceptedRunning(AuditEarly) /\ AuditNoAdmission
    \/ AuditIsRunning /\ AuditEarlyLaneName = "Queue" /\ model_step_count = 8 /\ AuditRecordedAdmission(ResolveAdmissionPlanRequestedQueueRunning, "ResolveAdmissionPlanRequestedQueueRunning", AuditEarly, None, AuditKey(AuditEarlyKeyName), "PeerMessage", Some("Queue"), "Ordinary", "InTurnEligible", FALSE, None, TRUE, TRUE, FALSE)
    \/ AuditIsRunning /\ AuditEarlyLaneName = "Queue" /\ model_step_count = 9 /\ QueueAcceptedRunning(AuditEarly) /\ AuditNoAdmission

AuditLateArrival ==
    \/ \E existing \in AuditOffers : AuditAdmission(AuditLate, AuditLateKeyName, AuditLateKindName, existing)
    \/ (AuditAccept(AuditLate) /\ AuditNoAdmission)
    \/ /\ AuditChainName = "three"
       /\ \/ \E existing \in {None, Some(AuditEarly), Some(AuditLate)} :
                AuditAdmission(AuditNewest, AuditLateKeyName, "PeerMessage", existing)
          \/ (AuditAccept(AuditNewest) /\ AuditNoAdmission)

AuditSupersede ==
    \E target \in AuditMessages : \E by \in AuditMessages :
        /\ target # by
        /\ \/ SupersedeInputIdle(target, by)
           \/ SupersedeInputRunning(target, by)

\* A run takes an input: the idle session prepares a run, and a waiting input
\* is staged into the run.
AuditTaking ==
    \/ PrepareIdle(AuditSession, AuditRun)
    \/ \E input \in AuditMessages : StageForRunRunning(input, AuditRun)

\* A run gives a staged input back to a lane.
AuditReturning ==
    \E input \in AuditMessages : \E lane \in AuditLanes :
        \/ ResolveStagedRollbackQueuedIdle(input, lane)
        \/ ResolveStagedRollbackQueuedRunning(input, lane)

\* A message ends undelivered.
AuditEnding ==
    \E input \in AuditMessages :
        \/ AbandonInputIdle(input, "Cancelled", 1)
        \/ AbandonInputRunning(input, "Cancelled", 1)

AuditLiveBoundary ==
    \E input \in AuditMessages :
        \/ JoinLiveBoundaryDurableAppendRunning(AuditRun, input)
        \/ \E lane \in AuditLanes : \E observation \in LiveBoundaryJoinObservationValues :
            \/ ResolveLiveBoundaryDurableAppendJoinNotAppliedRunning(AuditRun, input, lane, observation)
            \/ ResolveLiveBoundaryDurableAppendJoinAppliedDiscardedRunning(AuditRun, input, lane, observation)
            \/ ResolveLiveBoundaryDurableAppendJoinAppliedRetainedRunning(AuditRun, input, lane, observation)
        \/ LiveBoundaryUnavailableRunning(input)

AuditBody ==
    \/ AuditLateArrival
    \/ (AuditSupersede /\ AuditNoAdmission)
    \/ (AuditTaking /\ AuditNoAdmission)
    \/ (AuditReturning /\ AuditNoAdmission)
    \/ (AuditEnding /\ AuditNoAdmission)
    \/ (AuditLiveBoundary /\ AuditNoAdmission)

AuditNext ==
    \/ AuditPrefix
    \/ (model_step_count >= AuditPrefixLength /\ AuditBody)

AuditInit == Init /\ audit_admission = None
AuditSpec == AuditInit /\ [][AuditNext]_<<vars, audit_admission>>

AuditAdmissionRuntimeMatchesPhase ==
    audit_admission = None
    \/ audit_admission.running = (audit_admission.phase = "Running")

\* The safety search identifies states by the complete generated machine
\* state and the receipt's phase check. No action reads the previous receipt:
\* every action replaces it or clears it. All other checked properties and
\* the step bound read only vars. Equal views therefore have equal projected
\* successors and equal checked properties, without restricting any argument,
\* action or bound. Keep the boolean: a kernel-refused runtime/phase pair must
\* remain distinguishable from a valid receipt for the same machine state.
\* Witness configurations do not select this view; their full receipts are
\* still checked against each actual predecessor by audit_admission_trace.py.
AuditSafetyView == <<vars, AuditAdmissionRuntimeMatchesPhase>>

AuditStateConstraint == model_step_count <= AuditMaxSteps

AuditKeyOf(input) ==
    IF input \in DOMAIN input_authority_batch_keys
        THEN Some(input_authority_batch_keys[input])
        ELSE None

AuditPhaseIs(input, name) ==
    /\ input \in DOMAIN input_phases
    /\ input_phases[input] = name

AuditTaken(input) ==
    /\ input \in DOMAIN input_phases
    /\ input_phases[input] \in {"Staged", "Applied", "AppliedPendingConsumption"}

AuditPlansSupersede(input) ==
    /\ input \in DOMAIN admission_authorized_existing_actions
    /\ admission_authorized_existing_actions[input] = "Supersede"

AuditPlanTarget(input) ==
    IF input \in DOMAIN admission_authorized_existing_targets
        THEN Some(admission_authorized_existing_targets[input])
        ELSE None

\* Safety (action property): a step that gives an input the plan Supersede
\* (or moves its target) names a target that before the step is tracked,
\* waits in a lane and is not joined to a live boundary, and that carries the
\* new input's batch key; and only a peer message gets such a plan.
AuditPlanOnlyForUnreadTrackedStep ==
    \A input \in AuditMessages :
        ( /\ AuditPlansSupersede(input)'
          /\ (~AuditPlansSupersede(input) \/ AuditPlanTarget(input)' # AuditPlanTarget(input)) )
            => \E target \in AuditMessages \cup {AuditGhost, AuditBatch} :
                /\ AuditPlanTarget(input)' = Some(target)
                /\ target \in DOMAIN input_phases
                /\ target \in DOMAIN input_lane
                /\ target \notin DOMAIN input_live_boundary_join_run
                /\ AuditKeyOf(target) = AuditKeyOf(input)'
                /\ input \in {AuditLate, AuditNewest}
                /\ (input = AuditNewest \/ AuditLateKindName = "PeerMessage")

AuditPlanOnlyForUnreadTracked == [][AuditPlanOnlyForUnreadTrackedStep]_vars

\* Safety (action property): a step that ends an input as Superseded finds
\* it tracked, waiting in a lane and not joined to a live boundary, under a
\* Supersede plan of another input that names it. An input that ended
\* another way (delivered or abandoned) waits in no lane, so it keeps its
\* end.
AuditSupersedeOnlyPlannedStep ==
    \A input \in AuditMessages :
        ( /\ ~AuditPhaseIs(input, "Superseded")
          /\ AuditPhaseIs(input, "Superseded")' )
            => /\ input \in DOMAIN input_phases
               /\ input \in DOMAIN input_lane
               /\ input \notin DOMAIN input_live_boundary_join_run
               /\ \E by \in AuditMessages :
                    /\ by # input
                    /\ AuditPlansSupersede(by)
                    /\ AuditPlanTarget(by) = Some(input)

AuditSupersedeOnlyPlanned == [][AuditSupersedeOnlyPlannedStep]_vars

\* Safety (action property): a step never ends as Superseded an input a run
\* has taken (Staged, Applied or AppliedPendingConsumption before the step).
AuditTakenNeverSupersededStep ==
    \A input \in AuditMessages :
        ( /\ ~AuditPhaseIs(input, "Superseded")
          /\ AuditPhaseIs(input, "Superseded")' )
            => ~AuditTaken(input)

AuditTakenNeverSuperseded == [][AuditTakenNeverSupersededStep]_vars

\* Safety (action property): a step never ends as Superseded an input that
\* is joined to a live boundary before the step.
AuditJoinedNeverSupersededStep ==
    \A input \in AuditMessages :
        ( /\ ~AuditPhaseIs(input, "Superseded")
          /\ AuditPhaseIs(input, "Superseded")' )
            => input \notin DOMAIN input_live_boundary_join_run

AuditJoinedNeverSuperseded == [][AuditJoinedNeverSupersededStep]_vars

\* Safety: a Superseded input keeps its terminal outcome whole.
AuditSupersededEndsWhole ==
    \A input \in AuditMessages :
        AuditPhaseIs(input, "Superseded")
            => /\ input \in DOMAIN input_terminal_kind
               /\ input_terminal_kind[input] = "Superseded"
               /\ input \in DOMAIN input_superseded_by
               /\ input_superseded_by[input] \in AuditMessages \ {input}
               /\ input \notin DOMAIN input_lane

\* Safety (action property): a tracked input is never dropped.
AuditNeverDroppedStep ==
    \A input \in AuditMessages :
        input \in DOMAIN input_phases => (input \in DOMAIN input_phases)'

AuditNeverDropped == [][AuditNeverDroppedStep]_vars

\* Safety, for a later peer request and for a later input of another batch
\* key: nothing is superseded.
AuditNothingSuperseded ==
    \A input \in AuditMessages : ~AuditPhaseIs(input, "Superseded")

\* Safety, for a later input of another batch key that offers the earlier
\* input: the admission is refused, so the later input is never tracked.
AuditLateNeverAdmitted == AuditLate \notin DOMAIN admission_authorized_lanes

AuditLive(input) ==
    /\ input \in DOMAIN input_phases
    /\ input_phases[input] \in {"Queued", "Staged", "Applied", "AppliedPendingConsumption"}

AuditDelivered(input) == AuditPhaseIs(input, "Consumed")

\* Safety (action property): a step that ends an input as Superseded leaves
\* it naming, as the input that superseded it, another message of the same
\* batch key that after the step is live (tracked and waiting, or with a
\* run) or delivered. The superseder is read after the step: the step that
\* supersedes is the one that makes it tracked.
AuditSupersederLiveAtStepStep ==
    \A input \in AuditMessages :
        ( /\ ~AuditPhaseIs(input, "Superseded")
          /\ AuditPhaseIs(input, "Superseded")' )
            => \E by \in AuditMessages :
                /\ by # input
                /\ (input \in DOMAIN input_superseded_by)'
                /\ input_superseded_by'[input] = by
                /\ (AuditLive(by) \/ AuditDelivered(by))'
                /\ AuditKeyOf(by)' = AuditKeyOf(input)

AuditSupersederLiveAtStep == [][AuditSupersederLiveAtStepStep]_vars

\* Safety (action property): an input ends as Superseded only in the step
\* that makes tracked (its acceptance) the input whose Supersede plan named
\* it, and after the step it names that input as the one that superseded
\* it. No later step supersedes: SupersedeInput, which the audit offers in
\* both directions at every step, never changes a state.
AuditSupersededOnlyAtAcceptStep ==
    \A input \in AuditMessages :
        ( /\ ~AuditPhaseIs(input, "Superseded")
          /\ AuditPhaseIs(input, "Superseded")' )
            => \E by \in AuditMessages :
                /\ by # input
                /\ by \notin DOMAIN input_phases
                /\ (by \in DOMAIN input_phases)'
                /\ AuditPlansSupersede(by)
                /\ AuditPlanTarget(by) = Some(input)
                /\ (input \in DOMAIN input_superseded_by)'
                /\ input_superseded_by'[input] = by

AuditSupersededOnlyAtAccept == [][AuditSupersededOnlyAtAcceptStep]_vars

\* Safety: no Supersede plan stands for a tracked input. The plan lives only
\* between the admission arm that writes it and the acceptance of the input
\* it was written for.
AuditNoPlanForTracked ==
    \A input \in AuditMessages :
        AuditPlansSupersede(input) => input \notin DOMAIN input_phases

\* Safety (action property): no step writes a Supersede plan for an input
\* that is already tracked (a second admission of the same id offers an
\* earlier input in vain).
AuditNoPlanWrittenForTrackedStep ==
    \A input \in AuditMessages :
        ( /\ input \in DOMAIN input_phases
          /\ ~AuditPlansSupersede(input)
          /\ AuditPlansSupersede(input)' )
            => FALSE

AuditNoPlanWrittenForTracked == [][AuditNoPlanWrittenForTrackedStep]_vars

\* Safety, used by the seeded defects of the acceptance's tracked test: an id
\* the machine never admitted never gets a phase.
AuditGhostNeverTracked == AuditGhost \notin DOMAIN input_phases

\* Reachability goals, never safety properties.
AuditEarlyNeverSuperseded ==
    ~ ( /\ AuditPhaseIs(AuditEarly, "Superseded")
        /\ AuditEarly \in DOMAIN input_superseded_by
        /\ input_superseded_by[AuditEarly] = AuditLate )

AuditLateNeverBesideTakenEarly ==
    ~ (AuditTaken(AuditEarly) /\ AuditPhaseIs(AuditLate, "Queued"))

AuditLateNeverBesideJoinedEarly ==
    ~ (AuditEarly \in DOMAIN input_live_boundary_join_run /\ AuditPhaseIs(AuditLate, "Queued"))

AuditLateNeverQueued == ~ AuditPhaseIs(AuditLate, "Queued")

\* A stated limit, shown reachable: a replaced message is not given back when
\* the message that replaced it later ends undelivered.
AuditNeverBothLost ==
    ~ ( /\ AuditPhaseIs(AuditEarly, "Superseded")
        /\ AuditEarly \in DOMAIN input_superseded_by
        /\ input_superseded_by[AuditEarly] = AuditLate
        /\ AuditPhaseIs(AuditLate, "Abandoned") )

\* The same limit along a chain of three: the middle message ends superseded
\* by the newest, and the newest's later end gives nothing back.
AuditChainNeverAllLost ==
    ~ ( /\ AuditPhaseIs(AuditEarly, "Superseded")
        /\ AuditEarly \in DOMAIN input_superseded_by
        /\ input_superseded_by[AuditEarly] = AuditLate
        /\ AuditPhaseIs(AuditLate, "Superseded")
        /\ AuditLate \in DOMAIN input_superseded_by
        /\ input_superseded_by[AuditLate] = AuditNewest
        /\ AuditPhaseIs(AuditNewest, "Abandoned") )

\* A stated limit of the machine, shown reachable for every pair of lanes: a
\* run takes the later message while the earlier one of the same key still
\* waits in a lane. The order in which two messages of one key are taken is
\* the driver's; the machine orders the taking only across keys.
AuditLateNeverTakenBesideWaitingEarly ==
    ~ ( /\ AuditTaken(AuditLate)
        /\ AuditPhaseIs(AuditEarly, "Queued")
        /\ AuditEarly \in DOMAIN input_lane )
====
