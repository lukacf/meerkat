---- MODULE wait_timer_joint ----
\* One schedule and occurrence. A deadline timer names an evidence wait
\* or a proved orphan. A carrier names a stored wait, names an absent
\* wait, or cannot be decoded. A stored pointer can name this carrier,
\* a deleted predecessor, or a competing live carrier for the same wait.
\* Only the inspected schedule runs. The alternate's standing is fixed.
\* A late audience pass can arrive one millisecond before the seven-day
\* boundary or exactly at it. One crash of the wake worker loses replies
\* and retirement observations. It leaves all machine rows and recipient
\* admissions intact. The schedule driver and item writer remain independent.
\*
\* The recipient store is a set of durable keys, one per wait and recipient.
\* No new recipient generations, concurrent wait recreation, clock skew,
\* recurring schedules or fairness assumption. Progress checks establish
\* enabled recovery and reachable outcomes, not eventual service.
EXTENDS TimerFixture
CONSTANT Defect
VARIABLES binding, recorded, fired, closed, first, now, sample, observed,
          host, cut, receipts, replies, screen, retirement

DaySeven == 604800001
Recipients == {"Waiter", "Owner"}
Observations == {"denied", "absent", "cached", "unavailable", "unanswered", "mandate"}
Running == {"Dispatching", "AwaitingCompletion"}
subject == <<binding, recorded>>
StoredCarrier == binding = "storedCarrier"
OtherCarrier == StoredCarrier /\ recorded.id # s_schedule_id
Stale == OtherCarrier /\ ~recorded.live
Duplicate == OtherCarrier /\ recorded.live /\ recorded.target = s_target_binding_key
events == <<fired, closed, first>>
evidence == <<sample, observed>>
worker == <<host, cut, receipts, replies>>
history == <<screen, retirement>>
environment == <<subject, events, now, evidence, worker, history>>
joint == <<wait, schedule, occurrence, environment, probePhase>>

JointInit ==
    /\ W!Init /\ S!Init /\ O!Init
    /\ probePhase = "Waiting"
    /\ binding = "new" /\ recorded = W!None /\ fired = FALSE /\ closed = FALSE /\ first = "Waiting"
    /\ now = 1 /\ sample = [r \in Recipients |-> "none"] /\ observed = 0
    /\ host = "up" /\ cut = "none" /\ receipts = {} /\ replies = {}
    /\ screen = W!None /\ retirement = W!None

Plan ==
    /\ binding = "new" /\ binding' \in {"stored", "orphan", "missingCarrier", "unknownCarrier", "storedCarrier"}
    /\ IF binding' \in {"stored", "storedCarrier"} THEN W!Open(1, W!Some(0), FALSE) ELSE UNCHANGED wait
    \* Recording the new carrier may have failed. Neither the ID nor
    \* a live duplicate supplies a receipt for an unpaid wake.
    /\ IF binding' = "storedCarrier"
          THEN recorded' \in {[id |-> s_schedule_id, live |-> TRUE, target |-> s_target_binding_key],
                              [id |-> "A", live |-> FALSE, target |-> s_target_binding_key],
                              [id |-> "A", live |-> TRUE, target |-> s_target_binding_key]}
          ELSE recorded' = W!None
    /\ S!RecordPlanningWindowActive(1, 1)
    /\ O!PlanOccurrenceFromPending("occurrence-0", s_schedule_id, s_revision,
           0, s_trigger_key, s_target_binding_key, s_misfire_policy, "misfire:skip",
           s_overlap_policy, "overlap:skip_if_running", s_missing_target_policy,
           "missing_target:mark_misfired", O!None, 1, 1)
    /\ UNCHANGED <<events, now, evidence, worker, history>>

\* For the carrier case the deadline verdict belongs to the original
\* timer. Its later wake carrier can run or be screened before payment.
CarrierDebt ==
    /\ StoredCarrier /\ w_phase = "Waiting"
    /\ W!ObserveDeadlineTimedOut(now, TRUE)
    /\ first' = "TimedOut"
    /\ UNCHANGED <<schedule, occurrence, subject, fired, closed, now, evidence, worker, history>>

Dispatch ==
    /\ ~StoredCarrier \/ w_phase # "Waiting"
    /\ s_phase = "Active" /\ o_schedule_revision = s_revision
    /\ \/ O!ClaimPending("claimowner_1", now, 2, "claimtoken_1", "Unrecorded")
       \/ O!DispatchStartedFromClaimed(O!Some("correlationid_1"), now)
       \/ /\ o_receipt_stage = O!Some("DispatchStarted")
          /\ O!DispatchAcceptedFromDispatching("Accepted", now)
       \/ /\ o_receipt_stage = O!Some("DispatchAccepted")
          /\ O!AwaitCompletionFromDispatching(now)
       \/ /\ fired /\ O!CompleteFromDispatchingOrAwaiting(now)
    /\ UNCHANGED <<wait, schedule, environment>>

Close ==
    /\ binding = "stored" /\ ~closed /\ now = 1
    /\ W!ObserveItemClosedWaiting(now) \/ W!ObserveItemClosedTimedOut(now)
    /\ closed' = TRUE /\ first' = IF fired THEN first ELSE "ItemClosed"
    /\ UNCHANGED <<schedule, occurrence, subject, fired, now, evidence, worker, history>>

Fire ==
    /\ o_phase \in Running /\ o_receipt_stage = O!Some("DispatchAccepted") /\ ~fired
    /\ IF binding = "stored" THEN
           W!ObserveDeadlineTimedOut(now, TRUE) \/ W!ObserveDeadlineItemClosed(now, TRUE)
       ELSE UNCHANGED wait
    /\ fired' = TRUE
    /\ first' = IF closed \/ binding # "stored" THEN first ELSE "TimedOut"
    /\ UNCHANGED <<schedule, occurrence, subject, closed, now, evidence, worker, history>>

Age ==
    /\ o_phase = "Completed" /\ now < DaySeven
    /\ now' = IF now = 1 THEN DaySeven - 1 ELSE DaySeven
    /\ UNCHANGED <<wait, schedule, occurrence, subject, events, evidence, worker, history>>

WaiterPaid == w_waiter_wake_delivered \/ w_waiter_wake_owner_not_found \/ w_waiter_wake_undeliverable
OwnerPaid == w_owner_wake_delivered \/ w_owner_wake_owner_not_found \/ w_owner_wake_undeliverable
Owed(r) == IF r = "Waiter" THEN w_waiter_wake # W!None /\ ~WaiterPaid
           ELSE w_owner_wake # W!None /\ ~OwnerPaid
Admitted(r) == <<r, 1>> \in receipts
Online == host # "down"

\* The waiter is a session and the holder is a stable member key.
\* Keep their observations separate from the machine's reports.
Form(r) == IF r = "Owner" THEN "Member" ELSE "Session"
AtAge == ENABLED Probe!WakeAgeReached(1, now)
BeforeAge == ENABLED Probe!WakeAgeBefore(1, now)
Denied(x) ==
    /\ x = "denied" \/ (Defect = "guessDenied" /\ x = "unavailable")
    /\ ENABLED Probe!DecideWakeDenied("Owner", "Member", "Ready", "Withheld", TRUE, TRUE, AtAge)
    /\ ENABLED Probe!WakeObservationHolderRefused("HolderNotGivenItem", TRUE)
    /\ ENABLED Probe!DecideWakeReportRefused("Owner", "Member", "Refused", "Withheld", TRUE, TRUE, AtAge)
Absent(x) ==
    /\ x \in {"absent", "cached"}
    /\ LET current == x = "absent" \/ Defect = "staleAbsence" IN
         /\ ENABLED Probe!WakeObservationOwnerMissing("RecipientMobUnknown", TRUE)
         /\ ENABLED Probe!DecideWakeReportAbsent("Owner", "Member", "Absent", "Given", current, TRUE, AtAge)
Retain(x) ==
    \/ /\ x = "unavailable" /\ Defect # "guessDenied"
       /\ ENABLED Probe!DecideWakeRetry("Owner", "Member", "Ready", "Unavailable", TRUE, TRUE, AtAge)
       /\ ENABLED Probe!WakeObservationRetry("NotWakeableNow", TRUE)
    \/ /\ x = "cached" /\ Defect # "staleAbsence"
       /\ ENABLED Probe!DecideWakeRetain("Owner", "Member", "Absent", "Given", FALSE, TRUE, AtAge)
    \/ /\ x = "unanswered"
       /\ ENABLED Probe!DecideWakeUnanswered("Owner", "Member", "Unanswered", "Given", TRUE, TRUE, AtAge)
    \/ /\ x = "mandate"
       /\ ENABLED Probe!DecideWakeBlocked("Owner", "Member", "Ready", "Given", TRUE, FALSE, AtAge)

ReportDenial ==
    \/ /\ AtAge /\ W!NeverDeliveredHereOwnerWakeEndedTimedOut("Owner", now)
    \/ /\ BeforeAge /\ W!NeverDeliveredHereOwnerWakeTooEarlyTimedOut("Owner", now)

ReportAbsence ==
    \/ /\ AtAge /\ W!OwnerNotFoundOwnerWakeEndedTimedOut("Owner", now)
    \/ /\ BeforeAge /\ W!OwnerNotFoundOwnerWakeTooEarlyTimedOut("Owner", now)

\* A lost acknowledgement is indistinguishable from no admission to
\* the restored worker. It must still ask for current audience evidence.
MayObserve == Online /\ Owed("Owner") /\ "Owner" \notin replies /\ now > 1 /\ observed < now
Observe(x) ==
    /\ MayObserve
    /\ ~(Defect = "loseRetry" /\ x = "unavailable")
    /\ ~(Defect = "skipLost" /\ Admitted("Owner"))
    /\ sample' = [sample EXCEPT !["Owner"] = x] /\ observed' = now
    /\ cut' = IF cut = "lost" /\ x = "unavailable" THEN "lostOutage" ELSE cut
    /\ \/ /\ Denied(x) /\ ReportDenial
       \/ /\ Absent(x) /\ ReportAbsence
       \/ /\ Retain(x) /\ UNCHANGED wait
    /\ UNCHANGED <<schedule, occurrence, subject, events, now, host, receipts, replies, history>>

\* A fresh answer can follow a failed observation even under the same
\* clock. The existing recipient admission key survives a lost reply.
Admit(r, given) ==
    /\ Online /\ Owed(r) /\ r \notin replies
    /\ \/ ENABLED Probe!DecideWakeDeliver(r, Form(r), "Ready",
             IF given \/ (Defect = "guessGranted" /\ r = "Owner") THEN "Given" ELSE "Unavailable",
             TRUE, TRUE, AtAge)
       \/ /\ ~given /\ Defect # "dropReduced"
          /\ ENABLED Probe!DecideWakeReduced(r, Form(r), "Ready", "Unavailable", TRUE, TRUE, AtAge)
    /\ receipts' = receipts \cup {<<r, IF Defect = "rekey" /\ Admitted(r) THEN 2 ELSE 1>>}
    /\ replies' = replies \cup {r}
    /\ sample' = IF given THEN sample ELSE [sample EXCEPT ![r] = "reduced"]
    /\ UNCHANGED <<wait, schedule, occurrence, subject, events, now, observed, host, cut, history>>

Record(r) ==
    /\ Online /\ r \in replies
    /\ \/ W!RecordWaiterWakeDeliveredTimedOut(r)
       \/ W!RecordWaiterWakeDeliveredItemClosed(r)
       \/ W!RecordOwnerWakeDeliveredTimedOut(r)
    /\ replies' = replies \ {r}
    /\ UNCHANGED <<schedule, occurrence, subject, events, now, evidence, host, cut, receipts, history>>

Crash ==
    /\ host = "up" /\ (Owed("Waiter") \/ Owed("Owner"))
    /\ host' = "down" /\ replies' = {} /\ screen' = W!None
    /\ cut' = IF "Owner" \in replies THEN "lost"
              ELSE IF sample["Owner"] = "unavailable" /\ observed = DaySeven /\ Owed("Owner")
                   THEN "incomplete" ELSE "other"
    /\ UNCHANGED <<wait, schedule, occurrence, subject, events, now, evidence, receipts, retirement>>

Restore ==
    /\ host = "down" /\ host' = "restored"
    /\ UNCHANGED <<wait, schedule, occurrence, subject, events, now, evidence, cut, receipts, replies, history>>

\* The store recenses this exact schedule inside deletion. A successful
\* "missing" reading is distinct from a temporary read failure. Even an
\* orphan requires a completed occurrence under the inspected revision.
Settled ==
    \/ ENABLED W!PermitWaitTimerRetirementTimedOut
    \/ ENABLED W!PermitWaitTimerRetirementItemClosed
    \/ ENABLED W!PermitWaitTimerRetirementSatisfied
Screen(reason) ==
    /\ Online /\ screen = W!None
    /\ CASE reason = "settled" -> binding = "stored" /\
             (Settled \/ (Defect = "dropOwner" /\ WaiterPaid))
         [] reason = "missing" -> binding = "orphan"
         [] reason = "carrier" ->
              binding \in {"missingCarrier", "unknownCarrier"} \/
                (StoredCarrier /\ (Settled \/ (Defect = "pointerMismatch" /\ OtherCarrier /\ w_phase # "Waiting")))
         [] OTHER -> binding \in {"stored", "orphan"} /\ o_phase = "Completed"
    /\ screen' = W!Some([reason |-> reason, revision |-> s_revision, phase |-> o_phase])
    /\ UNCHANGED <<wait, schedule, occurrence, subject, events, now, evidence, worker, retirement>>

RetryRead ==
    /\ screen.tag = "some" /\ screen.value.reason = "unreadable"
    /\ screen' = W!None
    /\ UNCHANGED <<wait, schedule, occurrence, subject, events, now, evidence, worker, retirement>>

Replace ==
    /\ screen.tag = "some" /\ o_phase = "Completed" /\ s_revision = 1
    /\ screen.value.reason # "unreadable"
    /\ S!ReviseActive(s_trigger_key, "target-1", s_misfire_policy, s_overlap_policy,
           s_missing_target_policy, s_planning_horizon_days, s_planning_horizon_occurrences, now)
    /\ UNCHANGED <<wait, occurrence, environment>>

Permit(p, settled) ==
    ENABLED S!PermitWaitTimerRetirementActive(settled, p = "Pending", p = "Claimed",
           p = "Dispatching", p = "AwaitingCompletion", p = "Completed")
Retire ==
    /\ Online /\ screen.tag = "some"
    /\ screen.value.reason # "unreadable" \/ Defect = "guessOrphan"
    /\ s_revision = screen.value.revision \/ Defect = "ignoreRevision"
    \* A carrier whose binding cannot be decoded supplies neither release
    \* evidence nor a successful lookup of a missing wait.
    /\ binding # "unknownCarrier" \/ Defect = "assumeReleased"
    /\ Permit(IF Defect = "staleCensus" /\ screen.value.phase = "Claimed" /\ screen.value.reason = "settled"
              THEN screen.value.phase ELSE o_phase,
              screen.value.reason \in {"settled", "carrier"})
    /\ S!DeleteActive(now)
    /\ IF o_phase = "Completed" THEN UNCHANGED occurrence
       ELSE O!SupersedePendingOrLive(s_revision + 1, now)
    /\ retirement' = W!Some([phase |-> o_phase, revision |-> s_revision])
    /\ UNCHANGED <<wait, subject, events, now, evidence, worker, screen>>

JointNext ==
    /\ UNCHANGED probePhase
    /\ \/ Plan
       \/ /\ binding # "new" /\ s_phase = "Active"
          /\ \/ CarrierDebt \/ Dispatch \/ Close \/ Fire \/ Age
             \/ \E x \in Observations: Observe(x)
             \/ \E r \in Recipients: Admit(r, TRUE) \/ Admit(r, FALSE) \/ Record(r)
             \/ Crash \/ Restore
             \/ \E reason \in {"settled", "missing", "unreadable", "carrier"}: Screen(reason)
             \/ RetryRead \/ Replace \/ Retire

JointSpec == JointInit /\ [][JointNext]_joint

OneVerdict ==
    /\ w_phase = first
    /\ (first = "TimedOut") => (w_owner_wake = W!Some("DeadlinePassed") /\ w_waiter_wake = w_owner_wake)
    /\ (first = "ItemClosed") => (w_waiter_wake = W!Some("ItemClosedFirst") /\ w_owner_wake = W!None)
EvidenceRequired ==
    /\ sample["Owner"] # "reduced"
    /\ ~w_waiter_wake_owner_not_found /\ ~w_waiter_wake_undeliverable
    /\ w_owner_wake_undeliverable => (sample["Owner"] = "denied" /\ observed = DaySeven)
    /\ w_owner_wake_owner_not_found => (sample["Owner"] = "absent" /\ observed = DaySeven)
    /\ (sample["Owner"] = "unavailable" /\ ~w_owner_wake_delivered) => Owed("Owner")
    /\ (cut = "incomplete" /\ ~w_owner_wake_delivered) => Owed("Owner")
PaidOnlyOnce ==
    /\ receipts \subseteq {<<r, 1>> : r \in Recipients}
    /\ w_waiter_wake_delivered => Admitted("Waiter")
    /\ w_owner_wake_delivered => Admitted("Owner")
CarrierRequiresSettlement ==
    (StoredCarrier /\ retirement.tag = "some") =>
      (Settled /\ w_phase # "Waiting" /\ WaiterPaid /\ ~Owed("Owner"))
CarrierRequiresBinding == binding = "unknownCarrier" => retirement = W!None
PositiveOrphanEvidence ==
    retirement.tag = "some" =>
        (screen.value.reason \in {"settled", "carrier"} \/
          (screen.value.reason = "missing" /\ binding = "orphan" /\ retirement.value.phase = "Completed"))
WaitDebtProtected ==
    (binding = "stored" /\ s_phase = "Deleted") =>
      (w_phase # "Waiting" /\ WaiterPaid /\ ~Owed("Owner"))
NoRunningDeletion == retirement = W!None \/ retirement.value.phase \notin Running
NoReplacementDeletion == retirement = W!None \/ retirement.value.revision = screen.value.revision
CanRecover ==
    /\ (Online /\ StoredCarrier /\ s_phase = "Active" /\ WaiterPaid /\ OwnerPaid /\
        screen = W!None) => ENABLED Screen("carrier")
    /\ MayObserve => (\A x \in Observations: ENABLED Observe(x))
    /\ (Online /\ s_phase = "Active" /\ binding = "stored" /\ WaiterPaid /\
        ~Owed("Owner") /\ screen = W!None) => ENABLED Screen("settled")
    /\ (Online /\ Owed("Waiter") /\ "Waiter" \notin replies) => (ENABLED Admit("Waiter", TRUE) /\ ENABLED Admit("Waiter", FALSE))
    /\ (Online /\ Owed("Owner") /\ "Owner" \notin replies) => ENABLED Admit("Owner", TRUE)
    /\ (s_phase = "Active" /\ s_revision = 1 /\ o_phase = "Completed" /\
       screen.tag = "some" /\ screen.value.reason \in {"settled", "missing"}) => ENABLED Retire

ProtectedCarrier ==
    /\ s_phase = "Active" /\ o_phase = "Claimed" /\ Online
    /\ WaiterPaid /\ Owed("Owner") /\ screen = W!None
    /\ ~ENABLED Screen("carrier")
ReleasedAfterPayment ==
    /\ s_phase = "Deleted" /\ retirement.value.phase = "Claimed"
    /\ w_waiter_wake_delivered /\ w_owner_wake_delivered
NeverStaleUnpaid == ~(Stale /\ ProtectedCarrier)
NeverStaleSettled == ~(Stale /\ ReleasedAfterPayment)
NeverDuplicateUnpaid == ~(Duplicate /\ ProtectedCarrier)
NeverDuplicateSettled == ~(Duplicate /\ ReleasedAfterPayment)
NeverReleasedCarrier == ~(binding = "missingCarrier" /\ s_phase = "Deleted" /\ o_phase = "Superseded")
NeverUnknownCarrier == ~(binding = "unknownCarrier" /\ s_revision = 1 /\ screen.tag = "some"
                         /\ o_phase = "Completed" /\ ~ENABLED Retire)
NeverTimeoutFirst == ~(closed /\ fired /\ first = "TimedOut" /\ s_phase = "Deleted")
NeverCloseFirst == ~(closed /\ fired /\ first = "ItemClosed" /\ s_phase = "Deleted")
NeverRecovery == ~(cut = "incomplete" /\ host = "restored" /\ w_owner_wake_delivered /\ s_phase = "Deleted")
NeverRedrive == ~(cut = "lost" /\ host = "restored" /\ w_owner_wake_delivered /\ s_phase = "Deleted")
NeverLostOutage == ~(cut = "lostOutage" /\ sample["Owner"] = "unavailable" /\ observed = DaySeven
                     /\ w_owner_wake_delivered /\ s_phase = "Deleted")
NeverReduced == ~(sample["Waiter"] = "reduced" /\ w_waiter_wake_delivered /\ Owed("Owner")
                  /\ sample["Owner"] = "unavailable")
NeverEarlyDenied == ~(observed = DaySeven - 1 /\ sample["Owner"] = "denied" /\ Owed("Owner"))
NeverAgedDenied == ~w_owner_wake_undeliverable
NeverAgedAbsent == ~w_owner_wake_owner_not_found
NeverDispatchRace == ~(screen.tag = "some" /\ screen.value.phase = "Claimed" /\ o_phase = "Dispatching")
NeverGuardedFinish == ~(screen.tag = "some" /\ screen.value.phase = "Claimed" /\ o_phase = "Completed" /\ s_phase = "Deleted")
NeverClaimedDelete == ~(o_phase = "Superseded" /\ retirement.value.phase = "Claimed")
NeverOrphan == ~(binding = "orphan" /\ s_phase = "Deleted")
NeverReplacement == ~(screen.tag = "some" /\ screen.value.revision # s_revision /\ s_phase = "Active")
====
