---- MODULE dormant_demand ----
EXTENDS model
\* One persisted store, one generated hosted-set census with optional
\* interruption, one retry of a failed stop probe. At most two unloads
\* with one timeout and resumption each, one actor replacement by reload,
\* one delayed read and one replayed reply. The serialized actor and its
\* exit are abstract. No external file replacement, channel loss, launch,
\* startup obligations, actor internals or unbounded liveness claim.
CONSTANT Defect, MobHostedSetRefusalValues
VARIABLES physical, intent, stage, retry, observer, evidence
VARIABLES setPhase, setSteps, census_owed, census_complete, host_inserted, all_mobs_known
VARIABLES snapshot, second, replay
Set == INSTANCE hosted WITH phase <- setPhase, model_step_count <- setSteps
hostVars == <<setPhase, setSteps, census_owed, census_complete, host_inserted, all_mobs_known>>
adapter == <<physical, intent, stage, retry, observer, evidence>>
history == <<snapshot, second, replay>>
joint == <<vars, adapter, hostVars, history>>

JointInit ==
    /\ Init /\ Set!Init
    /\ physical \in BOOLEAN
    /\ intent \in {"Lookup", "Demand"}
    /\ stage = "Census"
    /\ retry = FALSE /\ observer = FALSE /\ evidence = "None"
    /\ snapshot = [status |-> "None", number |-> 0, stopped |-> FALSE] /\ second = FALSE /\ replay = "None"

\* One persistent root, no concurrent host inserts. An interrupted pass
\* can revisit the listed store. A duplicate census retains its begin.
Census ==
    /\ stage = "Census"
    /\ UNCHANGED <<physical, intent, retry, observer, evidence, history>>
    /\ \/ /\ ~census_owed /\ Set!ExpectCensusOwed(TRUE)
          /\ UNCHANGED <<vars, stage>>
       \/ /\ Set!BeginPassFirst /\ UNCHANGED <<vars, stage>>
       \/ /\ setPhase = "Attempted" /\ begin = 0
          /\ CensusDormant(1) /\ UNCHANGED <<hostVars, stage>>
       \/ /\ begin = 1 /\ setSteps = 2 /\ Set!BeginPassAgain
          /\ CensusDormant(2) /\ UNCHANGED stage
       \/ /\ begin = 1 /\ Set!FinishPassCompletesCensus
          /\ UNCHANGED vars /\ stage' = "Ask"
       \/ /\ Defect = "skipCensus" /\ begin = 0
          /\ Set!FinishPassCompletesCensus /\ UNCHANGED vars /\ stage' = "Ask"

ReadFact ==
    \/ ReadStopDormantStopped(physical)
    \/ ReadStopDormantNotStopped(physical)
    \/ ReadStopDormantKnown(physical)

Observe ==
    /\ ~observer /\ stage \in {"Ask", "Probe"} /\ ReadFact
    /\ observer' = TRUE
    /\ UNCHANGED <<physical, intent, stage, retry, evidence>>

Request(t) ==
    \/ /\ RequestLoadDormant(t, begin + 1) /\ stage' = "Load"
    \/ /\ RequestLoadDormantDemand(t, begin + 1) /\ stage' = "Load"
    \/ /\ RequestLoadDormantStopped(t, begin + 1) /\ stage' = "Refused"
    \/ /\ RequestLoadDormantStopUnread(t, begin + 1) /\ stage' = "Probe"

Ask ==
    /\ stage = "Ask"
    /\ Request(IF Defect = "substitute" /\ evidence = "Failed"
                THEN "Lookup" ELSE intent)
    /\ UNCHANGED <<physical, intent, retry, observer, evidence>>

Probe ==
    /\ stage = "Probe"
    /\ UNCHANGED <<physical, intent, retry, observer>>
    /\ \/ /\ ReadFact /\ evidence' = "Read" /\ stage' = "Ask"
       \/ /\ UNCHANGED vars /\ evidence' = "Failed"
          /\ stage' = IF Defect = "substitute" THEN "Ask" ELSE "Unavailable"
       \/ /\ Defect = "assumeRunning"
          /\ ReadStopDormantNotStopped(FALSE) /\ evidence' = "Read"
          /\ stage' = "Ask"

Retry ==
    /\ stage = "Unavailable" /\ ~retry
    /\ intent' \in {"Lookup", "Demand"} /\ retry' = TRUE
    /\ stage' = "Ask" /\ evidence' = "None"
    /\ UNCHANGED <<vars, physical, observer>>

\* The original actor can answer before the timer, close just as the
\* timer wins, or close after the timer. In every case only its actual
\* answer permits Busy in this timeout model. An idle admission is distinct
\* from actor exit. Channel loss and actor refusal are outside these bounds.
held == <<physical, intent, retry, observer, evidence>>
Move(a,b) == /\ stage = a /\ stage' = b /\ UNCHANGED held
LoadActor ==
    /\ Move("Load","Serving")
    /\ ResolveLoadManaged("Managed", "StoreUnavailable")
BeginUnload == Move("Serving","Question") /\ RequestUnloadManaged
AskActor ==
    /\ stage \in {"Question","Resume","RetryBusy"}
    /\ UNCHANGED <<vars, held>>
    /\ stage' \in (IF stage = "Question" THEN {"AnsweredBusy","ClosedIdle"}
                    ELSE {"ResumeBusy","ResumeIdle"})
Timeout ==
    /\ stage \in {"Question","AnsweredBusy","ClosedIdle"}
    /\ UNCHANGED held
    /\ stage' = CASE stage = "ClosedIdle" -> "LateClosed"
                    [] stage = "AnsweredBusy" -> "LostBusy"
                    [] OTHER -> "Unknown"
    /\ IF Defect = "timeoutBusy"
       THEN ResolveUnloadBusy("Busy","Unread") ELSE UNCHANGED vars
Reconcile ==
    \/ /\ Move("LostBusy","RetryBusy") /\ UNCHANGED vars
    \/ /\ Move("Unknown","Resume") /\ UNCHANGED vars
    \/ /\ stage \in {"Unknown","Resume"} /\ stage' = "LateClosed"
       /\ UNCHANGED <<vars, held>>
    \/ /\ Defect # "stall" /\ Move("LateClosed","ResumedShutdown") /\ UNCHANGED vars
    \/ /\ Move("ResumeIdle","AnsweredShutdown") /\ UNCHANGED vars
    \/ /\ Move("ClosedIdle","Shutdown") /\ UNCHANGED vars
\* At most two unloads. The load's begin identifies the actor in this
\* model. A new unload or resumption takes a different opaque token.
Ticket == <<second, stage \in {"Resume","RetryBusy","ResumeBusy","ResumeIdle",
                                "ResumedShutdown","ResumedEnd","AnsweredShutdown","AnsweredEnd"}>>
Resolve(actor, token, outcome, observed) ==
    IF (actor = begin \/ Defect = "ignoreActor") /\
       (token = Ticket \/ Defect = "ignoreAttempt")
    THEN ResolveUnloadBusy(outcome, observed) \/ ResolveUnloadClosed(outcome, observed)
    ELSE UNCHANGED vars
RestoreBusy ==
    /\ (Move("AnsweredBusy","Restored") \/ Move("ResumeBusy","ResumedServing"))
    /\ Resolve(begin, Ticket, "Busy", "Unread")
ActorEnds ==
    /\ (Move("Shutdown","Ended") \/ Move("ResumedShutdown","ResumedEnd")
        \/ Move("AnsweredShutdown","AnsweredEnd"))
    /\ UNCHANGED vars
Retire ==
    /\ (stage \in {"Ended","ResumedEnd","AnsweredEnd"} \/ (Defect = "earlyRetire" /\ stage = "Shutdown"))
    /\ stage' = CASE stage = "Ended" -> "Retired"
                    [] stage \in {"ResumedEnd","AnsweredEnd"} -> "ResumedRetired"
                    [] OTHER -> "TooEarly"
    /\ UNCHANGED held
    /\ Resolve(begin, Ticket, "Closed",
               IF stage = "ResumedEnd" THEN "Unread"
               ELSE IF physical THEN "Stopped" ELSE "NotStopped")

\* A second caller captures a physical read before a load. It can
\* publish before the load or after an entire actor lifetime. Only the
\* same generated begin may consume the observation.
Capture ==
    /\ stage \in {"Ask","Probe"} /\ begin = 1 /\ snapshot.status = "None"
    /\ snapshot' = [status |-> "Open", number |-> begin, stopped |-> physical]
    /\ UNCHANGED <<vars, adapter, second, replay>>
Publish ==
    /\ snapshot.status = "Open" /\ phase = "Dormant"
    /\ stage \in {"Ask","Probe","Retired","ResumedRetired"}
    /\ UNCHANGED <<adapter, second, replay>>
    /\ IF snapshot.number = begin \/ Defect = "pathOnly"
       THEN /\ snapshot' = [snapshot EXCEPT !.status = "Published"]
            /\ (ReadStopDormantStopped(snapshot.stopped) \/
                ReadStopDormantNotStopped(snapshot.stopped) \/
                ReadStopDormantKnown(snapshot.stopped))
       ELSE /\ UNCHANGED vars /\ snapshot' = [snapshot EXCEPT !.status = "Discarded"]

\* One stop is possible after the load. A resumed shutdown can leave
\* the stop unread in the dormant record, so the next demand must probe.
Stop ==
    /\ stage = "Serving" /\ ~physical /\ physical' = TRUE
    /\ UNCHANGED <<vars, intent, stage, retry, observer, evidence, history>>
MoreWork ==
    /\ ~second /\ second' = TRUE /\ UNCHANGED <<snapshot, replay, physical, retry, observer>>
    /\ \/ /\ stage \in {"Retired","ResumedRetired"}
          /\ stage' = "Ask" /\ intent' \in {"Lookup","Demand"}
          /\ evidence' = "None" /\ UNCHANGED vars
       \/ /\ stage \in {"Restored","ResumedServing"}
          /\ stage' = "Question" /\ RequestUnloadManaged
          /\ UNCHANGED <<evidence, intent>>

\* The first unload was on actor 2. A replay can name that actor's
\* previous attempt, or be misdirected to its successor's current attempt.
\* An inapplicable reply leaves the exact current unload outstanding.
Replay ==
    /\ second /\ stage \in {"Question","Resume","AnsweredBusy","ClosedIdle"}
    /\ replay = "None" /\ UNCHANGED <<adapter, snapshot, second>>
    /\ IF begin = 2
       THEN /\ replay' = "OldAttempt"
            /\ Resolve(2, <<FALSE,FALSE>>, "Busy", "Unread")
       ELSE /\ replay' = "OldActor"
            /\ Resolve(2, Ticket, "Closed", "Unread")

Ordinary == Observe \/ Ask \/ Probe \/ Retry \/ LoadActor \/ BeginUnload \/ AskActor
             \/ Timeout \/ Reconcile \/ RestoreBusy \/ ActorEnds \/ Retire
JointNext ==
    \/ Census
    \/ /\ UNCHANGED hostVars
       /\ \/ /\ Ordinary /\ UNCHANGED history
          \/ Capture \/ Publish \/ Stop \/ MoreWork \/ Replay

HostedInvariants ==
    /\ Set!a_restored_set_has_its_census
    /\ Set!a_pass_is_begun_only_where_a_census_is_owed
    /\ Set!all_mobs_are_known_exactly_when_none_can_still_turn_up
ListedBeforeWork ==
    stage # "Census" => setPhase = "Restored" /\ census_complete /\ all_mobs_known /\ begin > 0
ReadIsCurrent ==
    phase = "Dormant" /\ stop # "Unread" => (stop = "Stopped") = physical
PendingHolds == stage \in {"Question","AnsweredBusy","ClosedIdle","Unknown",
                             "Resume","LateClosed","Shutdown","Ended",
                             "LostBusy","RetryBusy","ResumeBusy","ResumeIdle",
                             "ResumedShutdown","ResumedEnd","AnsweredShutdown","AnsweredEnd"}
                => phase = "Unloading" /\ ~served
ExitFirst == stage = "TooEarly" => phase # "Dormant"
SettlementEnabled ==
    /\ (stage \in {"Ended","ResumedEnd","AnsweredEnd"} => ENABLED Retire)
    /\ (stage \in {"AnsweredBusy","ResumeBusy"} => ENABLED RestoreBusy)
    /\ (stage \in {"Retired","ResumedRetired"} => phase = "Dormant")
    /\ (stage \in {"Restored","ResumedServing"} => phase = "Managed" /\ served)
\* Enabledness of a forward action excludes apparent progress by a
\* concurrent observer or replay alone. Every timeout path has an answer
\* within this finite workload if the environment supplies that answer.
CanProgress ==
    /\ (stage = "Census" => ENABLED Census)
    /\ (stage \in {"LostBusy","Unknown","LateClosed","ResumeIdle","ClosedIdle"}
        => ENABLED Reconcile)
    /\ (stage \in {"Question","RetryBusy","Resume"} => ENABLED AskActor)
    /\ (stage \in {"Shutdown","ResumedShutdown","AnsweredShutdown"} => ENABLED ActorEnds)
    /\ (stage = "Serving" => ENABLED BeginUnload)
    /\ (stage = "Load" => ENABLED LoadActor)
NeverDiscarded == ~(snapshot.status = "Discarded" /\ ~snapshot.stopped /\ physical
                    /\ stage = "Refused" /\ evidence = "Read" /\ second)
NeverOldAttempt == ~(replay = "OldAttempt" /\ stage = "ResumedRetired")
NeverOldActor == ~(replay = "OldActor" /\ stage = "ResumedServing")
NeverRelisted == ~(setSteps = 4 /\ stage = "Load" /\ intent = "Demand")
NeverLost == stage # "LateClosed"
NeverRecovered == stage # "Resume"
NeverServed == stage # "ResumedServing"
NeverRetired == stage # "ResumedRetired"
JointSpec == JointInit /\ [][JointNext]_joint
DemandRespected ==
    stage = "Load" /\ intent = "Demand"
        => ~physical /\ stop = "NotStopped" /\ evidence # "Failed"
AnswersExist == stage = "Ask" => ENABLED Ask
RefusalExact == stage = "Refused" => intent = "Demand" /\ physical
UnknownRetained == stage = "Unavailable" => phase = "Dormant" /\ begin \in {1,2}
NeverUnknown == stage # "Unavailable"
NeverRetry == ~(retry /\ ~observer /\ evidence = "Read" /\ intent = "Demand" /\ stage = "Load")
NeverStopped == ~(retry /\ ~observer /\ evidence = "Read" /\ stage = "Refused")
NeverLookup == ~(retry /\ intent = "Lookup" /\ physical /\ stage = "Load")
NeverRace == ~(observer /\ stage = "Probe" /\ stop # "Unread")
====
