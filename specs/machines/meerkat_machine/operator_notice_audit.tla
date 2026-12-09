---- MODULE operator_notice_audit ----
\* Hand-written bounded audit of the urgent operator notice and of the
\* acknowledgement of an input.
\*
\* A queued prompt of a host origin (the operator's own send, or the system
\* origin a keyed host send is delivered with) can be admitted as an urgent
\* notice (AdmitUrgentOperatorNotice): the machine records it
\* (input_operator_notice, Pending) and gives it the next notice sequence,
\* which sorts before every other admission sequence, so the member's next
\* run takes it first and two notices keep the order they were admitted in.
\* A notice keeps that sequence while it waits: a deferral behind the backlog
\* (DeferInputBehindBacklog) and a staging refusal
\* (ResolveUnstageableQueuedInput) leave it, and it takes no front-of-backlog
\* token (PrioritizeInput). It waits in the Queue lane: the machine refuses
\* to change the lane of a notice (ChangeLane). A notice is Told once a turn
\* showed it: a run applied it (inside MarkApplied) or its member
\* acknowledged it; Told never
\* goes back, also when the run fails and the notice waits again. The
\* session's member acknowledges an input a run of the session took, or a
\* notice a turn showed (AcknowledgeInput): one fact for every kind of input,
\* the set input_acknowledged. A runtime that does not serve acknowledges
\* nothing. Recovery re-enters both facts from a stored row
\* (RecoverOperatorNotice, RecoverInputAcknowledgement).
\*
\* This audit keeps the generated MeerkatMachine model unchanged and explores,
\* for one session, one run and three queued inputs (an external event and two
\* prompts): the notice admission of every input under every origin, staging,
\* apply, consumption, a staged rollback, the return of an applied input to
\* the queue, the run's endings, the deferral of every queued input behind
\* the backlog, the staging refusal of every queued input, a front-of-backlog
\* token for every input, a lane change of every notice to either lane, every
\* answer of the acknowledgement for every input
\* while the runtime serves and after it was destroyed, and the recovery
\* re-entry of the facts the machine holds. Properties:
\*
\*   AuditNoticeOrigin (invariant): an input the machine holds as a notice was
\*     admitted with the operator's or the system's origin, never a peer's, a
\*     flow's or an external one. The audit records the origin each notice
\*     admission step was taken with, so a model that ignores the origin
\*     cannot hide it.
\*   AuditNoticeOffAQueuedPrompt (action property): an input becomes a notice
\*     only while it is a prompt queued in the Queue lane.
\*   AuditTold (action property): a notice becomes Told only in a step that
\*     applies it or acknowledges it, and a Told notice never becomes Pending
\*     again.
\*   AuditAcknowledged (action property): an input enters the acknowledged set
\*     only while the runtime serves and only when a run took it (staged,
\*     applied, or consumed) or it is a Told notice, and an acknowledged input
\*     stays acknowledged, through recovery too.
\*   AuditNotToldNeverForAToldNotice (invariant): no "not told" answer was
\*     given for a notice that was Told when it was asked.
\*   AuditNoticeKeepsItsPlace (action property): the admission sequence of a
\*     notice never changes: not by a deferral, a staging refusal, a rollback,
\*     a return to the queue, a front token or a recovery.
\*   AuditNoticesBeforeOrdinaryWork (invariant): every notice sorts before
\*     every input that is not a notice, a deferred and a prioritized one
\*     included.
\*   AuditNoticesKeepSendOrder (action property): a newly admitted notice
\*     sorts after every notice admitted before it.
\*   AuditNoticeKeepsTheQueueLane (invariant): a notice that stands in a lane
\*     stands in the Queue lane.
\*
\* NotAuditWitness* operators are reachability goals the runner checks as
\* expected violations, so the properties are not vacuous. The runner's
\* --mutants mode also checks that seeded model defects are refused; the
\* runner lists them.
\*
\* The TLC config is DERIVED from the generated ci.cfg on every run by
\* operator_notice_audit.sh. Run a deeper bound by hand with:
\*   specs/machines/meerkat_machine/operator_notice_audit.sh 16 --mutants
\*
\* Scope limits: the generated model has no crash action and the audit does
\* not archive an input, so a restart is covered by the meerkat-runtime rows
\* an_acknowledgement_and_a_told_notice_read_the_same_after_a_restart and
\* pending_notices_keep_their_place_across_a_restart_ahead_of_a_later_notice;
\* here recovery re-enters the facts the machine already holds, with the
\* sequence the input holds. The refusal of the mark at admission (a prompt
\* whose origin is not the host's, steer handling, a supersession key), the
\* order the runtime loop stages queued inputs in (ascending admission
\* sequence) and the abandonment of unfinished inputs when a runtime is
\* destroyed are shell behavior, covered by the meerkat-runtime rows of
\* urgent_operator_notice_tests and of the driver's operator_notice_tests.
\* The audit steps a lane change only for an input that is a notice. The
\* machine refuses it, so no lane change is taken on the generated model;
\* the runner's seeded defect shows that it is the machine's guard that
\* refuses it. A staged or an applied input returns to the lane its step
\* names: the runtime names the machine's recovery lane of the input, and
\* the audit names the Queue lane.
\* The deferral's other arms (an input that is no longer queued or tracked)
\* change no sequence and are not stepped here. No input exists here before
\* the runtime is initialized, so the "closed" answer of a runtime that has
\* not started is not stepped; the one of a destroyed runtime is.
EXTENDS model

\* Upper bound on model_step_count, including the deterministic prefix.
CONSTANT AuditMaxSteps

\* The origin each input's notice admission step was taken with ("none"
\* before any).
VARIABLE audit_admit_origin
\* The inputs a deferral behind the backlog was applied to.
VARIABLE audit_deferred
\* The inputs a staging refusal was resolved for.
VARIABLE audit_refused_at_staging
\* The inputs an acknowledgement was answered "closed" for.
VARIABLE audit_closed
\* Whether a "not told" answer was given for a notice that was Told.
VARIABLE audit_not_told_for_a_told_notice

auditVars == <<audit_admit_origin, audit_deferred, audit_refused_at_staging, audit_closed, audit_not_told_for_a_told_notice>>

AuditSession == "sessionid_1"
AuditRun == "runid_1"
AuditEvent == "input_event"
AuditA == "input_a"
AuditB == "input_b"
AuditInputs == {AuditEvent, AuditA, AuditB}
AuditPrefixLength == 8

\* An operator prompt admitted to the Queue lane by default.
AuditPromptAdmission(input) ==
    ResolveAdmissionPlanDefaultQueueKindIdle(input, None, None, "Prompt", None, "Ordinary", "InTurnEligible", FALSE, None, FALSE, FALSE, FALSE)

\* An external event admitted to the Queue lane: queued work that is not a
\* prompt.
AuditEventAdmission ==
    ResolveAdmissionPlanRequestedQueueIdle(AuditEvent, None, None, "ExternalEvent", Some("Queue"), "Ordinary", "InTurnEligible", FALSE, None, FALSE, FALSE, FALSE)

\* A single deterministic prefix reaches the interesting state: a registered
\* session with three inputs queued in the Queue lane, the event first.
\* Everything after it is explored exhaustively.
AuditPrefix ==
    \/ model_step_count = 0 /\ Initialize
    \/ model_step_count = 1 /\ RegisterSessionIdle(AuditSession, None, {})
    \/ model_step_count = 2 /\ AuditEventAdmission
    \/ model_step_count = 3 /\ QueueAcceptedIdle(AuditEvent)
    \/ model_step_count = 4 /\ AuditPromptAdmission(AuditA)
    \/ model_step_count = 5 /\ QueueAcceptedIdle(AuditA)
    \/ model_step_count = 6 /\ AuditPromptAdmission(AuditB)
    \/ model_step_count = 7 /\ QueueAcceptedIdle(AuditB)

AdmitAs(input, origin) ==
    \/ AdmitUrgentOperatorNoticeIdle(input, origin)
    \/ AdmitUrgentOperatorNoticeRunning(input, origin)

AuditIsNotice(input) == input \in DOMAIN input_operator_notice

AuditStanding(input) ==
    IF input \in DOMAIN input_operator_notice THEN input_operator_notice[input] ELSE "None"

AuditPhaseOf(input) ==
    IF input \in DOMAIN input_phases THEN input_phases[input] ELSE "None"

\* Recovery re-enters the standing the notice's stored row carries: here the
\* standing the machine holds, without a sequence and with the sequence the
\* input holds.
AuditRecoverNotice(input) ==
    /\ AuditIsNotice(input)
    /\ \/ RecoverOperatorNoticeIdle(input, input_operator_notice[input], None)
       \/ RecoverOperatorNoticeRunning(input, input_operator_notice[input], None)
       \/ /\ input \in DOMAIN input_admission_seq
          /\ \/ RecoverOperatorNoticeIdle(input, input_operator_notice[input], Some(input_admission_seq[input]))
             \/ RecoverOperatorNoticeRunning(input, input_operator_notice[input], Some(input_admission_seq[input]))

\* Recovery re-enters the acknowledgement an input's stored row carries.
AuditRecoverAcknowledgement(input) ==
    /\ input \in input_acknowledged
    /\ \/ RecoverInputAcknowledgementIdle(input)
       \/ RecoverInputAcknowledgementRunning(input)

\* The answers of the acknowledgement that are neither "not told" nor
\* "closed".
AuditAcknowledgeOther(input) ==
    \/ AcknowledgeInputIdle(input)
    \/ AcknowledgeInputRunning(input)
    \/ AcknowledgeInputAlreadyAcknowledgedIdle(input)
    \/ AcknowledgeInputAlreadyAcknowledgedRunning(input)
    \/ AcknowledgeInputAlreadyAcknowledgedDestroyed(input)
    \/ AcknowledgeInputUntrackedIdle(input)
    \/ AcknowledgeInputUntrackedRunning(input)
    \/ AcknowledgeInputUntrackedDestroyed(input)

AuditAcknowledgeNotTold(input) ==
    \/ AcknowledgeInputNotToldIdle(input)
    \/ AcknowledgeInputNotToldRunning(input)
    \/ AcknowledgeInputNotToldDestroyed(input)

AuditAcknowledgeClosed(input) ==
    AcknowledgeInputClosedDestroyed(input)

\* The deferral of a failed batch behind the queued work.
AuditDefer(input) ==
    \/ DeferInputBehindBacklogIdle(input, None)
    \/ DeferInputBehindBacklogRunning(input, None)

\* The resolution of a queued input the staging authority refused.
AuditRefuseAtStaging(input) ==
    \/ ResolveUnstageableQueuedInputDeferredIdle(input, "Queue")
    \/ ResolveUnstageableQueuedInputDeferredRunning(input, "Queue")

\* A lane change of a notice, to either lane. The machine refuses it, so
\* this step is never taken on the generated model; the runner's seeded
\* defect takes the guard away, and the step then breaks
\* AuditNoticeKeepsTheQueueLane.
AuditChangeLaneOfANotice(input) ==
    /\ AuditIsNotice(input)
    /\ \E lane \in {"Queue", "Steer"} :
        \/ ChangeLaneIdle(input, lane)
        \/ ChangeLaneRunning(input, lane)

\* The run: one run takes queued inputs, applies them as the runtime does (a
\* staged input is applied, an applied one becomes pending consumption and is
\* consumed), returns a staged or an applied input to the queue, and ends.
\* Every input may ask for a front-of-backlog token, and the runtime may be
\* destroyed. The audit binds no runtime, so its destroy is the unbound arm;
\* the bound one is listed with it and never fires.
AuditRunSteps ==
    \/ PrepareIdle(AuditSession, AuditRun)
    \/ \E input \in AuditInputs :
        \/ StageForRunRunning(input, AuditRun)
        \/ AuditPhaseOf(input) = "Staged" /\ MarkAppliedRunning(input)
        \/ AuditPhaseOf(input) = "Applied" /\ MarkAppliedPendingConsumptionRunning(input)
        \/ AuditPhaseOf(input) = "AppliedPendingConsumption" /\ ConsumeInputRunning(input)
        \/ ResolveStagedRollbackQueuedRunning(input, "Queue")
        \/ ReplayAppliedRunContributorRunning(input, AuditRun, "Queue")
        \/ ReplayAppliedRunContributorIdle(input, AuditRun, "Queue")
        \/ CommitRunningToIdle(input, AuditRun)
        \/ PrioritizeInputIdle(input)
        \/ PrioritizeInputRunning(input)
    \/ FailRunningToIdle(AuditRun)
    \/ CancelRunningToIdle(AuditRun)
    \/ RollbackRunRunningToIdle(AuditRun)
    \/ Destroy(AuditSession)
    \/ DestroyUnbound(AuditSession)

AuditBody ==
    \/ \E input \in AuditInputs : \E origin \in AdmissionInputOriginKindValues :
        /\ AdmitAs(input, origin)
        /\ audit_admit_origin' = [audit_admit_origin EXCEPT ![input] = origin]
        /\ UNCHANGED <<audit_deferred, audit_refused_at_staging, audit_closed, audit_not_told_for_a_told_notice>>
    \/ \E input \in AuditInputs :
        /\ AuditDefer(input)
        /\ audit_deferred' = audit_deferred \cup {input}
        /\ UNCHANGED <<audit_admit_origin, audit_refused_at_staging, audit_closed, audit_not_told_for_a_told_notice>>
    \/ \E input \in AuditInputs :
        /\ AuditRefuseAtStaging(input)
        /\ audit_refused_at_staging' = audit_refused_at_staging \cup {input}
        /\ UNCHANGED <<audit_admit_origin, audit_deferred, audit_closed, audit_not_told_for_a_told_notice>>
    \/ \E input \in AuditInputs :
        /\ AuditAcknowledgeNotTold(input)
        /\ audit_not_told_for_a_told_notice' =
            (audit_not_told_for_a_told_notice \/ AuditStanding(input) = "Told")
        /\ UNCHANGED <<audit_admit_origin, audit_deferred, audit_refused_at_staging, audit_closed>>
    \/ \E input \in AuditInputs :
        /\ AuditAcknowledgeClosed(input)
        /\ audit_closed' = audit_closed \cup {input}
        /\ UNCHANGED <<audit_admit_origin, audit_deferred, audit_refused_at_staging, audit_not_told_for_a_told_notice>>
    \/ /\ \/ AuditRunSteps
          \/ \E input \in AuditInputs :
              \/ AuditAcknowledgeOther(input)
              \/ AuditRecoverNotice(input)
              \/ AuditRecoverAcknowledgement(input)
              \/ AuditChangeLaneOfANotice(input)
       /\ UNCHANGED auditVars

AuditNext ==
    \/ AuditPrefix /\ UNCHANGED auditVars
    \/ (model_step_count >= AuditPrefixLength /\ AuditBody)

AuditInit ==
    /\ Init
    /\ audit_admit_origin = [input \in AuditInputs |-> "none"]
    /\ audit_deferred = {}
    /\ audit_refused_at_staging = {}
    /\ audit_closed = {}
    /\ audit_not_told_for_a_told_notice = FALSE

AuditSpec == AuditInit /\ [][AuditNext]_<<vars, auditVars>>

AuditStateConstraint == model_step_count <= AuditMaxSteps

\* Safety: a notice was admitted with a host origin.
AuditNoticeOrigin ==
    \A input \in AuditInputs :
        AuditIsNotice(input) => audit_admit_origin[input] \in {"Operator", "System"}

\* Safety (action property): an input becomes a notice only while it is a
\* prompt queued in the Queue lane.
AuditNoticeOffAQueuedPromptStep ==
    \A input \in AuditInputs :
        (~AuditIsNotice(input) /\ AuditIsNotice(input)')
            => /\ AuditPhaseOf(input) = "Queued"
               /\ input \in DOMAIN input_lane
               /\ input_lane[input] = "Queue"
               /\ input \in DOMAIN input_is_prompt
               /\ input_is_prompt[input] = TRUE

AuditNoticeOffAQueuedPrompt == [][AuditNoticeOffAQueuedPromptStep]_<<vars, auditVars>>

\* Safety (action property): a notice becomes Told only in a step that
\* applies it or acknowledges it, and a Told notice never becomes Pending
\* again.
AuditToldStep ==
    \A input \in AuditInputs :
        /\ (AuditStanding(input) # "Told" /\ AuditStanding(input)' = "Told")
            => \/ AuditPhaseOf(input)' = "Applied"
               \/ (input \notin input_acknowledged /\ input \in input_acknowledged')
        /\ (AuditStanding(input) = "Told") => (AuditStanding(input)' = "Told")

AuditTold == [][AuditToldStep]_<<vars, auditVars>>

AuditTakenPhases == {"Staged", "Applied", "AppliedPendingConsumption", "Consumed"}

\* Safety (action property): an input enters the acknowledged set only while
\* the runtime serves, and only when a run took it or it is a Told notice;
\* an acknowledged input stays acknowledged.
AuditAcknowledgedStep ==
    \A input \in AuditInputs :
        /\ (input \notin input_acknowledged /\ input \in input_acknowledged')
            => /\ phase \notin {"Initializing", "Destroyed"}
               /\ \/ AuditPhaseOf(input) \in AuditTakenPhases
                  \/ AuditStanding(input) = "Told"
        /\ (input \in input_acknowledged) => (input \in input_acknowledged')

AuditAcknowledged == [][AuditAcknowledgedStep]_<<vars, auditVars>>

\* Safety: no "not told" answer was given for a notice that was Told.
AuditNotToldNeverForAToldNotice == ~audit_not_told_for_a_told_notice

\* Safety (action property): the admission sequence of a notice never
\* changes.
AuditNoticeKeepsItsPlaceStep ==
    \A input \in AuditInputs :
        ( /\ AuditIsNotice(input)
          /\ AuditIsNotice(input)'
          /\ input \in DOMAIN input_admission_seq
          /\ input \in DOMAIN input_admission_seq' )
            => input_admission_seq'[input] = input_admission_seq[input]

AuditNoticeKeepsItsPlace == [][AuditNoticeKeepsItsPlaceStep]_<<vars, auditVars>>

\* Safety: every notice sorts before every input that is not a notice.
AuditNoticesBeforeOrdinaryWork ==
    \A notice \in AuditInputs : \A other \in AuditInputs :
        ( /\ AuditIsNotice(notice)
          /\ ~AuditIsNotice(other)
          /\ notice \in DOMAIN input_admission_seq
          /\ other \in DOMAIN input_admission_seq )
            => input_admission_seq[notice] < input_admission_seq[other]

\* Safety (action property): a newly admitted notice sorts after every notice
\* admitted before it.
AuditNoticesKeepSendOrderStep ==
    \A later \in AuditInputs : \A earlier \in AuditInputs :
        ( /\ ~AuditIsNotice(later)
          /\ AuditIsNotice(later)'
          /\ AuditIsNotice(earlier)
          /\ earlier \in DOMAIN input_admission_seq )
            => input_admission_seq[earlier] < input_admission_seq'[later]

AuditNoticesKeepSendOrder == [][AuditNoticesKeepSendOrderStep]_<<vars, auditVars>>

\* Safety: a notice that stands in a lane stands in the Queue lane.
AuditNoticeKeepsTheQueueLane ==
    \A input \in AuditInputs :
        (AuditIsNotice(input) /\ input \in DOMAIN input_lane)
            => input_lane[input] = "Queue"

\* Reachability goals, each checked as an expected violation of its negation.
\* A notice is told and acknowledged.
AuditWitnessToldAndAcknowledged ==
    AuditStanding(AuditA) = "Told" /\ AuditA \in input_acknowledged
\* A notice is told and not acknowledged.
AuditWitnessToldNotAcknowledged ==
    AuditStanding(AuditB) = "Told" /\ AuditB \notin input_acknowledged
\* Two notices: the prompt admitted later became a notice first and sorts
\* first, so the order is the order of the notices, not of the prompts.
AuditWitnessTwoNoticesInSendOrder ==
    /\ AuditIsNotice(AuditA)
    /\ AuditIsNotice(AuditB)
    /\ AuditA \in DOMAIN input_admission_seq
    /\ AuditB \in DOMAIN input_admission_seq
    /\ input_admission_seq[AuditB] < input_admission_seq[AuditA]
\* An input that is not a notice is acknowledged: the acknowledgement is not
\* the notice's alone.
AuditWitnessOrdinaryInputAcknowledged ==
    ~AuditIsNotice(AuditEvent) /\ AuditEvent \in input_acknowledged
\* A deferral was applied to a queued notice, and to an input that is not a
\* notice: the property about a notice's place is checked across the step it
\* is about.
AuditWitnessNoticeDeferred ==
    /\ AuditIsNotice(AuditA)
    /\ AuditA \in audit_deferred
    /\ AuditEvent \in audit_deferred
\* A staging refusal was resolved for a queued notice.
AuditWitnessNoticeRefusedAtStaging ==
    AuditIsNotice(AuditA) /\ AuditA \in audit_refused_at_staging
\* A notice a turn showed waits in the queue again and is acknowledged.
AuditWitnessToldNoticeWaitsAgainAcknowledged ==
    /\ AuditStanding(AuditA) = "Told"
    /\ AuditPhaseOf(AuditA) = "Queued"
    /\ AuditA \in input_acknowledged
\* A destroyed runtime answered "closed" for an input a run had taken.
AuditWitnessClosedAfterDestroy ==
    AuditEvent \in audit_closed

NotAuditWitnessToldAndAcknowledged == ~AuditWitnessToldAndAcknowledged
NotAuditWitnessToldNotAcknowledged == ~AuditWitnessToldNotAcknowledged
NotAuditWitnessTwoNoticesInSendOrder == ~AuditWitnessTwoNoticesInSendOrder
NotAuditWitnessOrdinaryInputAcknowledged == ~AuditWitnessOrdinaryInputAcknowledged
NotAuditWitnessNoticeDeferred == ~AuditWitnessNoticeDeferred
NotAuditWitnessNoticeRefusedAtStaging == ~AuditWitnessNoticeRefusedAtStaging
NotAuditWitnessToldNoticeWaitsAgainAcknowledged == ~AuditWitnessToldNoticeWaitsAgainAcknowledged
NotAuditWitnessClosedAfterDestroy == ~AuditWitnessClosedAfterDestroy
====
