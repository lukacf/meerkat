---- MODULE job_recipient_joint ----
\* Generated participants: two DetachedJob instances and one RuntimeDelivery
\* inbox. Each has one claim and one possible success. Explore either two
\* jobs sharing the local "terminal" id or a job with an optional earlier
\* notification. The projector, job acknowledgements and recipient hosts
\* run independently. Keep every generated local invariant.
\*
\* The store atomically pairs the producer transition with outbox bytes
\* and the inbox transition with submission bytes. Audience symbols stand
\* for the four immutable target encodings in JobDeliveryTargets. "empty"
\* exercises an explicitly empty input, without enabling production writers.
\* One member incarnation has serving sessions A, B, then possibly A again.
\* The peer is a separate fixed subscriber on host P. Assume stable custody
\* per session at entry and sink idempotency within (session, job, source
\* sequence, subscription). Track effects separately from the latest
\* attempt. Authorization or review can fail before a duplicate reaches
\* that sink. Model one initial preparation at a time per inbox head.
\* Before binding, abstract host routing to passes with at least one
\* eligible host (all-skipped passes stutter). Exclude cold-claim races.
\* Model one dropped projection reply and one dropped sink reply. Neither
\* reply loss changes committed facts. No fairness, timeouts, roster lease,
\* admission through other producers, migration or old reader execution.
\* Include an already-bound, pre-upgrade member with no session evidence.
\* No progress guarantee under that hold or a permanent repoint.
EXTENDS DeliveryFixture
CONSTANT Defect
VARIABLES pair, outbox, inbox, receipts, lostInsert, moves, route, effects,
          replies, lostSink, staleEntry, heldAfterLoss, latest,
          prepared, heldBeforeBind, heldLegacy
jobs == <<leftVars, rightVars>>
projection == <<inbox, receipts, lostInsert>>
preparation == <<prepared, heldBeforeBind, heldLegacy>>
application == <<moves, route, effects, replies, lostSink, staleEntry, heldAfterLoss, latest>>
drain == <<preparation, application>>
joint == <<jobs, vars, pair, outbox, projection, drain>>

L == "left"
R == "right"
N == "left:notification:n"
EmptyMap == [i \in {} |-> None]
LegacyTarget == "subscription-only"
NoPrep == [row |-> "", address |-> "", checkedAt |-> ""]
NoRoute == [row |-> "", who |-> "", at |-> ""]
NoLoss == [dest |-> NoRoute, epoch |-> 0]
Current == IF moves = 1 THEN "B" ELSE "A"
Serving(who) == IF who = "peer" THEN "P" ELSE Current
Source(d) ==
    CASE d = N -> left_notification_sequences["n"]
      [] d = L -> left_terminal_delivery_sequence
      [] OTHER -> right_terminal_delivery_sequence
Acknowledged(d) ==
    CASE d = N -> "n" \in left_notification_applied
      [] d = L -> left_terminal_delivery_applied
      [] OTHER -> right_terminal_delivery_applied
HeadRows == {d \in delivery_ids : delivery_sequences[d] = applied_cursor + 1}
Bound == DOMAIN delivery_recipient_bindings
Binding(d) == delivery_recipient_bindings[d]
Open(d) == DOMAIN Binding(d) \ DOMAIN recipient_outcomes[d]
Expected(audience) ==
    CASE audience = "empty" -> {}
      [] audience = "mixed" -> {"origin", "peer"}
      [] OTHER -> {"origin"}
Decoded(audience) ==
    CASE Defect = "inventOrigin" /\ audience = "empty" -> {"origin"}
      [] Defect = "dropLegacy" /\ audience = "legacy" -> {}
      [] audience = "empty" -> {}
      [] audience = "mixed" -> {"origin", "peer"}
      [] audience \in {"implicit", "legacy"} -> {"origin"}
Targets(d, session) ==
    [who \in Decoded(inbox[d]) |-> IF who = "origin" THEN session ELSE "P"]
Attempt(d, who, session) == [row |-> d, who |-> who, at |-> session]

JointInit ==
    /\ Left!Init /\ Right!Init /\ Init
    /\ pair \in BOOLEAN
    /\ outbox = EmptyMap /\ inbox = EmptyMap
    /\ receipts = {} /\ lostInsert = ""
    /\ heldLegacy = FALSE
    /\ prepared = NoPrep /\ heldBeforeBind = FALSE /\ latest = EmptyMap
    /\ moves = 0 /\ route = NoRoute /\ effects = {}
    /\ replies = {} /\ lostSink = NoLoss /\ staleEntry = FALSE /\ heldAfterLoss = FALSE

Intake ==
    /\ \/ /\ UNCHANGED rightVars
          /\ \/ Left!SubmitQueued(L, "Adoptable")
             \/ Left!ClaimQueued("run", "worker", 1, 10, "handle")
       \/ /\ pair /\ UNCHANGED leftVars
          /\ \/ Right!SubmitQueued(R, "Adoptable")
             \/ Right!ClaimQueued("run", "worker", 1, 10, "handle")
    /\ UNCHANGED <<vars, pair, outbox, projection, drain>>

Produce ==
    /\ \/ /\ ~pair /\ UNCHANGED rightVars
          /\ Left!EmitRunningNotification("run", 1, "n", "key", N, 2)
          /\ \E a \in {"empty", "legacy"} : outbox' = MapSet(outbox, N, a)
       \/ /\ UNCHANGED rightVars
          /\ Left!CompleteRunningAttempt("run", 1, 3)
          /\ \E a \in (IF pair \/ N \in DOMAIN outbox THEN {"implicit"}
                        ELSE {"empty", "legacy", "implicit", "mixed"}) :
               outbox' = MapSet(outbox, left_job_id, a)
       \/ /\ pair /\ UNCHANGED leftVars
          /\ Right!CompleteRunningAttempt("run", 1, 3)
          /\ outbox' = MapSet(outbox, right_job_id, "implicit")
    /\ UNCHANGED <<vars, pair, projection, drain>>

\* Project the first pending entry per job. An exact replay after a lost
\* result uses the original sequence and original outbox bytes.
Project ==
    /\ \E d \in DOMAIN outbox :
         /\ ~Acknowledged(d) /\ d \notin receipts
         /\ (d = L /\ N \in DOMAIN outbox) => Acknowledged(N)
         /\ \/ /\ CommitNewDelivery(d, Source(d))
               /\ inbox' = MapSet(inbox, d, outbox[d])
            \/ /\ d \in DOMAIN inbox /\ inbox[d] = outbox[d]
               /\ ReuseCommittedDelivery(d, Source(d))
               /\ UNCHANGED inbox
         /\ receipts' = receipts \cup {d}
    /\ UNCHANGED <<jobs, pair, outbox, lostInsert, drain>>

LoseInsert ==
    /\ lostInsert = "" /\ lostInsert' \in receipts
    /\ receipts' = receipts \ {lostInsert'}
    /\ UNCHANGED <<jobs, vars, pair, outbox, inbox, drain>>

ProducerAck ==
    /\ \E d \in DOMAIN outbox :
         /\ d \in receipts \/ (Defect = "crossAck" /\ pair /\ {L, R} \cap receipts # {})
         /\ CASE d = L -> Left!ApplySucceededDelivery("terminal", Source(d)) /\ UNCHANGED rightVars
              [] d = R -> Right!ApplySucceededDelivery("terminal", Source(d)) /\ UNCHANGED leftVars
              [] OTHER -> /\ UNCHANGED rightVars
                          /\ \/ Left!ApplyRunningNotificationDelivery("n", Source(d))
                             \/ Left!ApplySucceededNotificationDelivery("n", Source(d))
         /\ receipts' = receipts \ {d}
    /\ UNCHANGED <<vars, pair, outbox, inbox, lostInsert, drain>>

Repoint ==
    /\ moves < 2 /\ moves' = moves + 1
    /\ UNCHANGED <<jobs, vars, pair, outbox, projection, preparation, route,
                   effects, replies, lostSink, staleEntry, heldAfterLoss, latest>>

\* The session woken for this pass can differ from the roster read in
\* job_delivery.rs. A held preparation leaves the inbox unchanged.
Prepare ==
    /\ prepared = NoPrep
    /\ \E d \in HeadRows \ Bound :
         /\ Expected(inbox[d]) # {}
         /\ prepared' = [row |-> d, address |-> Current, checkedAt |-> ""]
    /\ UNCHANGED <<jobs, vars, pair, outbox, projection, heldBeforeBind, heldLegacy, application>>

\* Read-only verdicts use the enabled generated transition against the
\* snapshot. Do not advance the generated step count on every held retry.
AddressVerdict(query(_,_,_,_)) ==
    ENABLED query(prepared.row, delivery_sequences[prepared.row],
                  Some(prepared.address), Current)
CheckAddress ==
    /\ prepared # NoPrep /\ prepared.checkedAt = ""
    /\ \/ /\ AddressVerdict(PrepareDeliveryAddress) \/ Defect = "skipPreCheck"
          /\ prepared' = [prepared EXCEPT !.checkedAt = Current]
          /\ UNCHANGED heldBeforeBind
       \/ /\ AddressVerdict(HoldDeliveryAddress)
          /\ prepared' = NoPrep
          /\ heldBeforeBind' = (heldBeforeBind \/
              (prepared.row = L /\ prepared.address = "A" /\ moves = 1))
    /\ UNCHANGED <<jobs, vars, pair, outbox, projection, heldLegacy, application>>

\* The roster can move again while routing. Bind the checked snapshot,
\* then verify again before entry. Empty manifests bypass routing.
Enroll ==
    /\ \E d \in HeadRows \ Bound :
         /\ Expected(inbox[d]) = {} \/ (prepared.row = d /\ prepared.checkedAt # "")
         /\ Defect # "skipEmpty" \/ Decoded(inbox[d]) # {}
         /\ BindNewDeliveryRecipients(d, delivery_sequences[d], Targets(d, prepared.address))
    /\ prepared' = NoPrep
    /\ UNCHANGED <<jobs, pair, outbox, projection, heldBeforeBind, heldLegacy, application>>

\* Seed a released enrollment through the same generated bind. This
\* subscription-only target is independent of the legacy audience codec.
RecoverReleased ==
    /\ prepared = NoPrep /\ L \in HeadRows \ Bound /\ inbox[L] = "mixed"
    /\ BindNewDeliveryRecipients(L, delivery_sequences[L], Targets(L, LegacyTarget))
    /\ UNCHANGED <<jobs, pair, outbox, projection, drain>>

\* Different hosts may service either open recipient first. Routing is a
\* snapshot. The member can move after routing and before the sink call.
Route ==
    /\ route = NoRoute
    /\ \E d \in HeadRows \cap Bound : \E who \in Open(d) :
         /\ ~(\E reply \in replies : reply.dest.who = who)
         /\ route' = Attempt(d, who,
              IF Defect = "movePeer" THEN Current ELSE Serving(who))
    /\ UNCHANGED <<jobs, vars, pair, outbox, projection, preparation, latest, moves, effects, replies, lostSink, staleEntry, heldAfterLoss>>

\* Session symbols stand for canonical encodings of this recipient's
\* immutable subscription. Direct peers have no legacy member encoding.
RouteVerdict(query(_,_,_,_,_,_,_)) ==
    ENABLED query(route.row, delivery_sequences[route.row], route.who,
                  Binding(route.row)[route.who],
                  IF route.who = "origin" THEN Some(LegacyTarget) ELSE None,
                  route.at, Serving(route.who))

DiscardRoute ==
    /\ route # NoRoute
    /\ \/ /\ RouteVerdict(HoldLegacyDeliveryRecipient)
          /\ heldLegacy' = TRUE
       \/ /\ RouteVerdict(HoldRepointedDeliveryRecipient)
          /\ UNCHANGED heldLegacy
    /\ route' = NoRoute
    \* Trace evidence only: a reply was lost in A, then B observed the hold
    \* while its independent peer still had no effect or disposition.
    /\ heldAfterLoss' = (heldAfterLoss \/
          (lostSink = [dest |-> Attempt(L, "origin", "A"), epoch |-> 0]
           /\ moves = 1 /\ route = Attempt(L, "origin", "B")
           /\ "peer" \in Open(L) /\ Attempt(L, "peer", "P") \notin effects))
    /\ UNCHANGED <<jobs, vars, pair, outbox, projection, prepared, heldBeforeBind, latest, moves, effects, replies, lostSink, staleEntry>>

\* Re-present the exact stored binding to the generated machine even on
\* retry. Re-observe the serving session separately. A stale route cannot
\* admit work and a new route cannot move an unresolved effect.
Enter ==
    /\ route # NoRoute
    /\ LET d == route.row
           who == route.who
           pinned == IF "origin" \in DOMAIN Binding(d) THEN Binding(d)["origin"] ELSE ""
       IN /\ ObserveBoundDeliveryRecipients(d, delivery_sequences[d], Targets(d, pinned))
          /\ \/ RouteVerdict(AdmitDeliveryRecipientRoute)
             \* The controls deliberately dispatch through a generated hold.
             \/ /\ Defect = "allowLegacy"
                /\ RouteVerdict(HoldLegacyDeliveryRecipient)
             \/ /\ \/ (Defect = "retrySuccessor" /\ lostSink.dest.row = d
                        /\ lostSink.dest.who = who /\ route.at # lostSink.dest.at)
                   \/ (Defect = "movePeer" /\ who = "peer")
                   \/ (Defect = "staleRoute" /\ route.at = Binding(d)[who])
                /\ RouteVerdict(HoldRepointedDeliveryRecipient)
          /\ \E outcome \in DeliveryRecipientOutcomeValues :
               LET result == [dest |-> route, result |-> outcome]
               IN /\ latest' = MapSet(latest, <<d, who>>, result)
                  \* falseReceipt returns Applied without the corresponding effect.
                  /\ effects' = IF outcome = "Applied" /\ Defect # "falseReceipt"
                                THEN effects \cup {route} ELSE effects
                  /\ replies' = replies \cup {result}
    /\ staleEntry' = (staleEntry \/ (route.who = "origin" /\ route.at # Current))
    /\ route' = NoRoute
    /\ UNCHANGED <<jobs, pair, outbox, projection, preparation, moves, lostSink, heldAfterLoss>>

LoseEffectReply ==
    /\ lostSink = NoLoss
    /\ \E reply \in replies :
         /\ reply.result = "Applied"
         /\ lostSink' = [dest |-> reply.dest, epoch |-> moves] /\ replies' = replies \ {reply}
    /\ UNCHANGED <<jobs, vars, pair, outbox, projection, preparation, latest, moves, route, effects, staleEntry, heldAfterLoss>>

Settle ==
    /\ \E reply \in replies :
         LET d == reply.dest.row
             \* creditPrior ignores the latest non-success after a lost Applied.
             outcome == IF Defect = "creditPrior" /\ reply.dest \in effects
                        THEN "Applied" ELSE reply.result
         IN /\ SettlePendingDeliveryRecipient(d, delivery_sequences[d],
                         reply.dest.who, reply.dest.at, outcome)
            /\ replies' = replies \ {reply}
    /\ UNCHANGED <<jobs, pair, outbox, projection, preparation, latest, moves, route, effects, lostSink, staleEntry, heldAfterLoss>>

Finish ==
    /\ \E d \in HeadRows :
         \/ FinishSettledDeliveryRecipients(d, delivery_sequences[d])
         \/ /\ Defect = "producerAdvance" /\ Acknowledged(d)
            /\ AcknowledgeNextDelivery(d, delivery_sequences[d])
    /\ UNCHANGED <<jobs, pair, outbox, projection, drain>>

JointNext ==
    \/ Intake \/ Produce \/ Project \/ LoseInsert \/ ProducerAck \/ Repoint
    \/ Prepare \/ CheckAddress \/ Enroll \/ RecoverReleased
    \/ Route \/ DiscardRoute \/ Enter \/ LoseEffectReply \/ Settle \/ Finish
JointSpec == JointInit /\ [][JointNext]_joint

AcknowledgedOnlyAfterCommit ==
    /\ delivery_ids = DOMAIN inbox
    /\ \A d \in DOMAIN outbox : Acknowledged(d) => d \in delivery_ids
    /\ \A d \in delivery_ids : delivery_source_sequences[d] = Source(d) /\ inbox[d] = outbox[d]
ExactAudience ==
    \A d \in Bound : DOMAIN Binding(d) = Expected(outbox[d])
\* No fairness assumption: check that both edges are *enabled* at an
\* empty head, even with neither recipient host scheduled.
EmptyCanAdvance ==
    \A d \in HeadRows : outbox[d] = "empty" =>
        IF d \in Bound THEN ENABLED Finish ELSE ENABLED Enroll
OnlyGroupsAdvance ==
    \A d \in delivery_ids :
        delivery_sequences[d] <= applied_cursor => d \in DOMAIN recipient_group_outcomes
OneSessionPerEffect ==
    \A a, b \in effects : a.row = b.row /\ a.who = b.who => a.at = b.at
KnownSessionOnly ==
    \A d \in Bound : \A who \in DOMAIN Binding(d) :
        Binding(d)[who] = LegacyTarget => <<d, who>> \notin DOMAIN latest
ExactBoundSession ==
    /\ \A a \in effects : Binding(a.row)[a.who] = a.at
    /\ \A d \in Bound : "peer" \in DOMAIN Binding(d) => Binding(d)["peer"] = "P"
ValidatedPreparation == prepared.checkedAt # "" => prepared.address = prepared.checkedAt
CurrentAtEntry == ~staleEntry
SettlementHasEvidence ==
    \A d \in Bound : \A who \in DOMAIN recipient_outcomes[d] :
        LET attempt == Attempt(d, who, Binding(d)[who])
            outcome == recipient_outcomes[d][who]
        IN /\ <<d, who>> \in DOMAIN latest
           /\ latest[<<d, who>>] = [dest |-> attempt, result |-> outcome]
           /\ outcome = "Applied" => attempt \in effects

LostThen(outcome) ==
    /\ lostSink.dest = Attempt(L, "origin", "A") /\ lostSink.dest \in effects
    /\ moves = 0 /\ L \in DOMAIN recipient_group_outcomes
    /\ recipient_outcomes[L]["origin"] = outcome

\* Each mark must occur in a completed exhaustive safety run.
Reachability ==
    /\ N \in Bound /\ outbox[N] = "empty" /\ applied_cursor = 2
       /\ Cardinality(effects) = 1 => PrintT("ReachedEmptyThenOrigin")
    /\ N \in Bound /\ outbox[N] = "legacy" /\ applied_cursor = 2
       /\ Cardinality(effects) = 2 => PrintT("ReachedLegacyOrigin")
    /\ pair /\ applied_cursor = 2 /\ delivery_sequences[R] = 1
       /\ Cardinality(effects) = 2 => PrintT("ReachedDistinctJobs")
    /\ lostInsert # "" /\ Acknowledged(lostInsert) => PrintT("ReachedLostInsert")
    /\ lostSink # NoLoss /\ lostSink.dest.row \in DOMAIN recipient_group_outcomes
       /\ recipient_outcomes[lostSink.dest.row][lostSink.dest.who] = "Applied"
       => PrintT("ReachedLostEffect")
    /\ LostThen("Refused") => PrintT("ReachedLostThenRefused")
    /\ LostThen("OperationAuthorizationUnavailable") => PrintT("ReachedLostThenUnavailable")
    /\ L \in DOMAIN recipient_group_outcomes /\ Attempt(L, "origin", "B") \in effects
       => PrintT("ReachedRepointBeforeBind")
    /\ heldBeforeBind /\ moves = 1 /\ L \in DOMAIN recipient_group_outcomes
       /\ recipient_outcomes[L]["origin"] = "Applied" /\ Binding(L)["origin"] = "B"
       => PrintT("ReachedHoldBeforeBind")
    /\ heldAfterLoss /\ moves = 1 /\ L \in HeadRows /\ "origin" \in Open(L)
       /\ "peer" \in DOMAIN recipient_outcomes[L] /\ recipient_outcomes[L]["peer"] = "Applied"
       /\ replies = {} => PrintT("ReachedRepointAfterLoss")
    /\ heldAfterLoss /\ moves = 2 /\ L \in DOMAIN recipient_group_outcomes
       /\ recipient_group_outcomes[L] = "AllApplied" => PrintT("ReachedReturnToOriginal")
    /\ L \in Bound /\ "origin" \in Open(L) /\ "peer" \in DOMAIN recipient_outcomes[L]
       /\ recipient_outcomes[L]["peer"] = "Applied" => PrintT("ReachedPeerFirst")
    /\ L \in Bound /\ "peer" \in Open(L) /\ "origin" \in DOMAIN recipient_outcomes[L]
       /\ recipient_outcomes[L]["origin"] = "Applied" => PrintT("ReachedOriginFirst")
    /\ L \in DOMAIN recipient_group_outcomes /\ recipient_group_outcomes[L] = "Mixed"
       => PrintT("ReachedMixed")
    /\ heldLegacy /\ L \in HeadRows /\ "origin" \in Open(L)
       /\ "peer" \in DOMAIN recipient_outcomes[L] /\ recipient_outcomes[L]["peer"] = "Applied"
       /\ Binding(L)["origin"] = LegacyTarget => PrintT("ReachedLegacyHeld")
====
