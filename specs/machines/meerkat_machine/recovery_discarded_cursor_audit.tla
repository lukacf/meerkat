---- MODULE recovery_discarded_cursor_audit ----
\* Hand-written bounded audit of the record a registration keeps of the
\* inputs its input recovery discarded while the stored cursor of the run it
\* marked resumable still names them (recovery_discarded_cursor_inputs,
\* written only by RecordRecoveryDiscardedCursorInput in the Initializing,
\* Idle and Attached phases).
\*
\* The generated ci.cfg sweep sets RunIdValues and StringValues to {}, so it
\* never marks a run resumable and never names an input: the three arms
\* never fire there. This audit keeps the generated MeerkatMachine model
\* unchanged and explores, for one session, two runs and two inputs, every
\* order of: the mark, its release and its settlement, the record, the
\* recovery of an input into the machine, the attachment of an executor, and
\* the start and the resume of a marked run; under every generated invariant
\* plus:
\*
\*   AuditRecordOnlyForTheMarkedRunAndAnUntrackedInput (action property): a
\*     record step is taken only for the run that is marked resumable and
\*     only for an input the machine does not track.
\*   AuditRecordKeepsItsPhaseAndItsRun (action property): a record step
\*     leaves the lifecycle phase, the mark, the current run and the tracked
\*     inputs as they were.
\*   AuditRecordAddsItsInput (action property): after a record step its
\*     input is on record.
\*   AuditRecordOnlyGrows (action property): no step of the explored space
\*     takes an input off the record.
\*
\* AuditWitness* operators are reachability goals the runner checks as
\* expected violations, so the properties are not vacuous. The runner's
\* --mutants mode also checks that seeded model defects are refused.
\*
\* What this audit shows and what it does not:
\*   - The three arms are the only ones that write the record; the runner
\*     counts the writers in the generated model on every run and fails when
\*     there is another.
\*   - The record is kept across the release and the settlement of the mark
\*     and across the resume of the marked run (witnesses), and by
\*     AuditRecordOnlyGrows across every other step of the space, a mark of
\*     the other run included: the record is not keyed by run.
\*   - The rule is one-way. The machine refuses to record an input it
\*     tracks; it does not refuse to track an input that is on record
\*     (AuditWitnessRecordedThenTracked recovers one). Whether that can
\*     happen is decided outside the machine, by who recovers and admits
\*     inputs.
\*   - In the Initializing phase the machine tracks no input (no arm of the
\*     generated model writes input_phases there), so the Initializing arm's
\*     refusal of a tracked input has no reachable state and is not shown.
\*     Its guard line equals the one of the Idle and Attached arms.
\*   - Who reads the record, and what the recovery drive does with it, is
\*     outside the machine and outside this audit.
\*
\* The TLC config is DERIVED from the generated ci.cfg on every run by
\* recovery_discarded_cursor_audit.sh. Run a deeper bound by hand with:
\*   specs/machines/meerkat_machine/recovery_discarded_cursor_audit.sh 9
EXTENDS model

CONSTANTS
    AuditMaxSteps  \* bound on model_step_count

VARIABLES
    audit_step  \* what the last step was: "new" (a record of an input not
                \* yet on record), "again" (a record of an input already on
                \* record) or "other"

auditVars == <<audit_step>>

AuditSession == "sessionid_1"
AuditRunKept == "runid_1"
AuditRunOther == "runid_2"
AuditRuns == {AuditRunKept, AuditRunOther}
AuditFirst == "input_1"
AuditSecond == "input_2"
AuditInputs == {AuditFirst, AuditSecond}

AuditTracked(i) == i \in DOMAIN input_phases
AuditOnRecord(i) == i \in recovery_discarded_cursor_inputs

\* The record step, in the three phases that have it.
AuditRecord(r, i) ==
    \/ RecordRecoveryDiscardedCursorInputInitializing(r, i)
    \/ RecordRecoveryDiscardedCursorInputIdle(r, i)
    \/ RecordRecoveryDiscardedCursorInputAttached(r, i)

AuditMark(r) ==
    \/ MarkRunResumableInitializing(r)
    \/ MarkRunResumableIdle(r)
    \/ MarkRunResumableAttached(r)

AuditRelease(r) ==
    \/ ReleaseResumableRunInitializing(r)
    \/ ReleaseResumableRunIdle(r)
    \/ ReleaseResumableRunAttached(r)

AuditSettle(r) ==
    \/ SettleResumableRunInitializing(r, "ResumeRefused")
    \/ SettleResumableRunIdle(r, "ResumeRefused")
    \/ SettleResumableRunAttached(r, "ResumeRefused")

AuditAdmissionSequence(i) == IF i = AuditFirst THEN 1 ELSE 2

\* The recovery of a queued input into the machine, by the generated
\* recovery arms: after the second step the machine tracks the input.
AuditRecover(i) ==
    \/ RecoverAdmittedInputIdle(i, "Prompt", "RunStart", "ContentTurn", None, "Queue")
    \/ RecoverInputLifecycleIdle(i, "Queued", None, None, None, None, 0, 0,
          None, None, Some(AuditAdmissionSequence(i)), None, Some("Queue"), Some("Queue"),
          Some("RunStart"), Some("ContentTurn"), None, TRUE, None)

\* The scene around the record: the runtime initializes, the session
\* registers, an executor attaches, a run starts (only the marked one can
\* while a mark stands) and the marked run resumes.
AuditScene ==
    \/ Initialize
    \/ RegisterSessionIdle(AuditSession, None, {})
    \/ EnsureSessionWithExecutorIdle(AuditSession)
    \/ \E r \in AuditRuns :
        \/ AuditMark(r)
        \/ AuditRelease(r)
        \/ AuditSettle(r)
        \/ PrepareIdle(AuditSession, r)
        \/ PrepareAttached(AuditSession, r)
        \/ ResumeRunRunning(r)
    \/ \E i \in AuditInputs : AuditRecover(i)

\* Every record is tried in every state, for both runs and both inputs: the
\* generated guards decide which are taken.
AuditNext ==
    \/ AuditScene /\ audit_step' = "other"
    \/ \E r \in AuditRuns :
        \E i \in AuditInputs :
            /\ AuditRecord(r, i)
            /\ audit_step' = IF AuditOnRecord(i) THEN "again" ELSE "new"

AuditInit ==
    /\ Init
    /\ audit_step = "other"

AuditSpec == AuditInit /\ [][AuditNext]_<<vars, auditVars>>

AuditStateConstraint == model_step_count <= AuditMaxSteps

AuditRecordOnlyForTheMarkedRunAndAnUntrackedInput ==
    [][\A r \in AuditRuns :
         \A i \in AuditInputs :
             AuditRecord(r, i)
                 => (resumable_run_id = Some(r) /\ ~AuditTracked(i))]_<<vars, auditVars>>

AuditRecordKeepsItsPhaseAndItsRun ==
    [][(\E r \in AuditRuns : \E i \in AuditInputs : AuditRecord(r, i))
           => /\ phase \in {"Initializing", "Idle", "Attached"}
              /\ phase' = phase
              /\ resumable_run_id' = resumable_run_id
              /\ current_run_id' = current_run_id
              /\ input_phases' = input_phases]_<<vars, auditVars>>

AuditRecordAddsItsInput ==
    [][\A r \in AuditRuns :
         \A i \in AuditInputs :
             AuditRecord(r, i) => AuditOnRecord(i)']_<<vars, auditVars>>

AuditRecordOnlyGrows ==
    [][recovery_discarded_cursor_inputs \subseteq recovery_discarded_cursor_inputs']_<<vars, auditVars>>

\* Reachability goals, each checked as an expected violation of its negation.
\* A record step was just taken in each of its three phases (a record step
\* keeps its phase, so the phase after it names the arm).
AuditWitnessFired(p) == audit_step # "other" /\ phase = p
\* An input already on record was recorded again: the step is taken and the
\* record is as it was.
AuditWitnessRepeatedRecord == audit_step = "again"
\* Both inputs are on record.
AuditWitnessTwoOnRecord == recovery_discarded_cursor_inputs = AuditInputs
\* A run is marked: a record for it is taken and none for the other run.
AuditWitnessOtherRunRefused ==
    /\ resumable_run_id = Some(AuditRunKept)
    /\ \E i \in AuditInputs : ENABLED AuditRecord(AuditRunKept, i)
    /\ \A i \in AuditInputs : ~ENABLED AuditRecord(AuditRunOther, i)
\* The mark is gone (released or settled) with an input on record: the
\* record stands and no record step is taken for any run.
AuditWitnessUnmarkedRefused ==
    /\ recovery_discarded_cursor_inputs # {}
    /\ resumable_run_id = None
    /\ phase \in {"Idle", "Attached"}
    /\ \A r \in AuditRuns : \A i \in AuditInputs : ~ENABLED AuditRecord(r, i)
\* A run is marked and the machine tracks one of the two inputs: the record
\* of the tracked one is refused and the record of the other is taken.
AuditWitnessTrackedRefused(p) ==
    /\ phase = p
    /\ resumable_run_id = Some(AuditRunKept)
    /\ AuditTracked(AuditSecond) /\ ~AuditTracked(AuditFirst)
    /\ ~ENABLED AuditRecord(AuditRunKept, AuditSecond)
    /\ ENABLED AuditRecord(AuditRunKept, AuditFirst)
\* The marked run resumed and the record made under its mark stands.
AuditWitnessKeptAcrossResume ==
    /\ phase = "Running"
    /\ current_run_id = Some(AuditRunKept)
    /\ resumable_run_id = None
    /\ recovery_discarded_cursor_inputs # {}
\* An input on record was recovered into the machine afterwards: the machine
\* takes it (the rule is one-way).
AuditWitnessRecordedThenTracked ==
    \E i \in AuditInputs : AuditOnRecord(i) /\ AuditTracked(i)

NotAuditWitnessFiredInitializing == ~AuditWitnessFired("Initializing")
NotAuditWitnessFiredIdle == ~AuditWitnessFired("Idle")
NotAuditWitnessFiredAttached == ~AuditWitnessFired("Attached")
NotAuditWitnessRepeatedRecord == ~AuditWitnessRepeatedRecord
NotAuditWitnessTwoOnRecord == ~AuditWitnessTwoOnRecord
NotAuditWitnessOtherRunRefused == ~AuditWitnessOtherRunRefused
NotAuditWitnessUnmarkedRefused == ~AuditWitnessUnmarkedRefused
NotAuditWitnessTrackedRefusedIdle == ~AuditWitnessTrackedRefused("Idle")
NotAuditWitnessTrackedRefusedAttached == ~AuditWitnessTrackedRefused("Attached")
NotAuditWitnessKeptAcrossResume == ~AuditWitnessKeptAcrossResume
NotAuditWitnessRecordedThenTracked == ~AuditWitnessRecordedThenTracked
====
