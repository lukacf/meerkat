---- MODULE empty_resume_residency_audit ----
\* Hand-written bounded audit of the empty-resume retirement verdict.
\*
\* A recovered registration whose resume found nothing to run asks the
\* machine whether to retire it. The question has three inputs, and the
\* runtime applies exactly one of them per verdict:
\*
\*   ResolveEmptyResumeRetirement(queued_input_present), the released input.
\*     A Session-owned registration with nothing queued retires: that is the
\*     standalone recovery teardown. Queued input or a Composition-owned
\*     registration keeps it serving: the composition owns a mob member's
\*     residency, so an empty resume never unloads a seated member.
\*   KeepEmptyResumeForStarterJob, applied in its place while a job of the
\*     session's own agent is still owed its end's turn: a notice-only wake
\*     never unloads the registration an agent waits in for its own job.
\*   KeepEmptyResumeForCarriedJobEnd, applied in its place while a job end
\*     that a run carried is still taken by no completed run: a notice-only
\*     wake never unloads the registration whose next run is owed that end,
\*     and whose unregister would delete the carry.
\*
\* Each keep input has one arm in every phase, with no guard and no update.
\* Which fact is outstanding is the operations registry's own
\* classification; this model holds no emitted effect, so the verdict a
\* keep input answers (KeepServing) is pinned by the kernel's rows, and this
\* audit pins what the model can say: a keep input answers whoever owns the
\* registration, and it leaves the phase and the owner as they were. The
\* audit's step relation reaches Idle and Attached only, so it states both
\* for those two phases; the arms of the other three phases come from the
\* same per-phase declaration.
\*
\* The owner is typed machine state (residency_owner): a placement through
\* the composition's binding route claims the registration (PrepareBindings
\* with the Composition owner, sticky for the registration's lifetime), the
\* composition's boot recovery re-claims the exact recovered binding
\* (ClaimCompositionResidency), and a standalone placement never downgrades
\* it.
\*
\* This audit keeps the generated MeerkatMachine model unchanged and drives,
\* for one session and one runtime binding, the initialization, the
\* registration, the placement with either owner (the fresh binding and its
\* exact re-assertion), the composition's claim, the released verdict with
\* and without queued input, and the two keep inputs, in Idle and Attached.
\* Properties:
\*
\*   every generated invariant of ci.cfg (kept);
\*   AuditVerdictExactlyOne (invariant): in Idle and Attached exactly one
\*     arm of the released input answers each observation of queued input;
\*   AuditKeepInputsAnswer (invariant): in Idle and Attached each keep input
\*     is enabled, whoever owns the registration and whatever the released
\*     input would answer;
\*   AuditRetireOnlySessionOwned (action property): the Retire verdict fires
\*     only for a Session-owned registration with nothing queued;
\*   AuditKeepInputsLeaveOwnerAndPhase (action property): a keep input
\*     leaves the phase and the residency owner as they were;
\*   AuditPlacementOwnership (action property): a Composition placement
\*     leaves the registration Composition-owned; a Session placement leaves
\*     its owner as it was.
\*
\* AuditWitness* operators are reachability goals the runner checks as
\* expected violations, so the properties are not vacuous. With --mutants
\* the runner also checks that six seeded defects are refused: the Retire
\* verdict without its owner guard (an empty resume would unload a seated mob
\* member), each keep input answering only for a Composition-owned
\* registration (the runtime's one applied input would be refused for the
\* Session-owned registration it exists for: the agent that waits for its own
\* job, or the registration whose next run is owed a carried end), each keep
\* input moving the phase (a verdict that keeps the registration serving
\* would also detach it) and a placement that records no owner.
\*
\* The TLC config is DERIVED from the generated ci.cfg on every run by
\* empty_resume_residency_audit.sh.
EXTENDS model

CONSTANT AuditMaxSteps

AuditSession == "sessionid_1"
AuditRuntime == "runtime_1"
AuditOwners == {"Session", "Composition"}

\* The placement with either owner: the fresh binding (Idle to Attached) and
\* its exact re-assertion (the idempotent arm, which may still claim).
AuditPlace(owner) ==
    \/ PrepareBindingsIdle(AuditRuntime, 1, Some(1), None, AuditSession, owner)
    \/ PrepareBindingsIdempotentAttached(AuditRuntime, 1, Some(1), None, AuditSession, owner)

\* The composition's claim of the exact recovered binding.
AuditClaim == ClaimCompositionResidencyAttached(AuditSession, AuditRuntime, 1, Some(1))

AuditRetire(queued) ==
    \/ ResolveEmptyResumeRetirementRetireIdle(queued)
    \/ ResolveEmptyResumeRetirementRetireAttached(queued)

AuditKeepServing(queued) ==
    \/ ResolveEmptyResumeRetirementKeepServingIdle(queued)
    \/ ResolveEmptyResumeRetirementKeepServingAttached(queued)

AuditKeepForStarterJob ==
    \/ KeepEmptyResumeForStarterJobIdle
    \/ KeepEmptyResumeForStarterJobAttached

AuditKeepForCarriedJobEnd ==
    \/ KeepEmptyResumeForCarriedJobEndIdle
    \/ KeepEmptyResumeForCarriedJobEndAttached

AuditNext ==
    \/ Initialize
    \/ RegisterSessionIdle(AuditSession, None, {})
    \/ \E owner \in AuditOwners : AuditPlace(owner)
    \/ AuditClaim
    \/ \E queued \in BOOLEAN : AuditRetire(queued) \/ AuditKeepServing(queued)
    \/ AuditKeepForStarterJob
    \/ AuditKeepForCarriedJobEnd

AuditSpec == Init /\ [][AuditNext]_vars

AuditStateConstraint == model_step_count <= AuditMaxSteps

\* Exactly one arm of the released input answers each observation.
AuditVerdictExactlyOne ==
    phase \in {"Idle", "Attached"} =>
        \A queued \in BOOLEAN :
            (ENABLED AuditRetire(queued)) # (ENABLED AuditKeepServing(queued))

\* Each keep input answers in Idle and Attached, whoever owns the
\* registration.
AuditKeepInputsAnswer ==
    phase \in {"Idle", "Attached"} =>
        /\ ENABLED AuditKeepForStarterJob
        /\ ENABLED AuditKeepForCarriedJobEnd

\* The Retire verdict fires only for a Session-owned registration with
\* nothing queued.
AuditRetireOnlySessionOwned ==
    [][\A queued \in BOOLEAN :
         AuditRetire(queued) => (~queued /\ residency_owner = "Session")
      ]_vars

\* A keep input leaves the phase and the residency owner as they were.
AuditKeepInputsLeaveOwnerAndPhase ==
    [][(AuditKeepForStarterJob \/ AuditKeepForCarriedJobEnd)
         => (phase' = phase /\ residency_owner' = residency_owner)
      ]_vars

\* A Composition placement claims the registration; a Session placement never
\* downgrades it.
AuditPlacementOwnership ==
    [][\A owner \in AuditOwners :
         AuditPlace(owner) =>
             residency_owner' = (IF owner = "Composition" THEN "Composition" ELSE residency_owner)
      ]_vars

\* Reachability goals (step goals), each checked as an expected violation of
\* its negation.
\* A Session-owned registration with nothing queued retires.
AuditWitnessSessionOwnedRetiresStep ==
    residency_owner = "Session" /\ ResolveEmptyResumeRetirementRetireAttached(FALSE)
\* A Composition-owned registration with nothing queued keeps serving.
AuditWitnessCompositionKeepsServingStep ==
    residency_owner = "Composition" /\ ResolveEmptyResumeRetirementKeepServingAttached(FALSE)
\* Queued input keeps a Session-owned registration serving.
AuditWitnessQueuedKeepsServingStep ==
    residency_owner = "Session" /\ ResolveEmptyResumeRetirementKeepServingAttached(TRUE)
\* The starter job's keep input answers for a Session-owned registration with
\* nothing queued: the state in which the released input would retire it.
AuditWitnessStarterJobKeepsServingStep ==
    /\ residency_owner = "Session"
    /\ ENABLED ResolveEmptyResumeRetirementRetireAttached(FALSE)
    /\ KeepEmptyResumeForStarterJobAttached
\* The carried end's keep input answers for a Session-owned registration with
\* nothing queued: the state in which the released input would retire it.
AuditWitnessCarriedJobEndKeepsServingStep ==
    /\ residency_owner = "Session"
    /\ ENABLED ResolveEmptyResumeRetirementRetireAttached(FALSE)
    /\ KeepEmptyResumeForCarriedJobEndAttached
\* The composition's claim moves a Session-owned binding to Composition.
AuditWitnessCompositionClaimedStep ==
    residency_owner = "Session" /\ AuditClaim

NotAuditWitnessSessionOwnedRetires == [][~AuditWitnessSessionOwnedRetiresStep]_vars
NotAuditWitnessCompositionKeepsServing == [][~AuditWitnessCompositionKeepsServingStep]_vars
NotAuditWitnessQueuedKeepsServing == [][~AuditWitnessQueuedKeepsServingStep]_vars
NotAuditWitnessStarterJobKeepsServing == [][~AuditWitnessStarterJobKeepsServingStep]_vars
NotAuditWitnessCarriedJobEndKeepsServing == [][~AuditWitnessCarriedJobEndKeepsServingStep]_vars
NotAuditWitnessCompositionClaimed == [][~AuditWitnessCompositionClaimedStep]_vars
====
