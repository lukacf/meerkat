---- MODULE order_seat_joint ----
\* One receiver in one mob incarnation. One generation change and one
\* same-generation session rebind use the actual recovered roster actions.
\* Two declarations of the same member (id and name), one exchange revision,
\* up to two pins. One proposed assignment, its two order records and one
\* interrupted relay pass. One principal's responsibility, one succession
\* slot, up to two uses and one lost first use reply. No expiry,
\* withdrawal of the exchange, grant changes, item races or handovers.
\*
\* Meta's local handoff and relay have no exported TLA modules. Check the
\* eligible, known references and paired observations here as contracts.
\* Both graph writes and the register's use and tenure are separate commits.
\* A member party is (fixed mob incarnation, identity, generation). Opaque
\* tokens below encode the varying generation, not a session or display name.
EXTENDS OrderSeatFixture
CONSTANT Defect
VARIABLES first, sample, admission, pin, decision, relay, lost, credited,
          useReply, recovered, tenure

Agent == "agentidentity_1"
StandsAt(runtime, gen) ==
    work_member_stands(destroy_admitted, phase = "Destroyed",
        member_placement, placed_members_with_work_orders, member_session_bindings,
        identity_to_runtime, identity_runtime_generations, member_restore_failures,
        member_state_markers, pending_session_ingress_detach_runtime_ids, live_runtime_ids,
        Agent, runtime, gen)
Ready == StandsAt("r1", 1) \/ StandsAt("r2", 2)
Opened == Ready /\ x_record = "Read" /\ d_image_known /\ t_phase = "Held"
Seat == IF identity_runtime_generations[Agent] = 1 THEN "old" ELSE "new"
Refs == {"id", "name"}
Sender == "liaison"
Receiver == "vault"
Exchange == <<XVars, first, sample>>
Orders == <<SVars, RVars, admission, pin, decision, relay, lost, credited>>
Register == <<DVars, TVars, useReply, recovered, tenure>>
joint == <<vars, Exchange, Orders, Register>>
InitialOffer == [refused |-> "", byId |-> "", byName |-> ""]
NoTenure == [seat |-> "", generation |-> 0, used |-> FALSE]

JointInit ==
    /\ Init /\ X!Init /\ S!Init /\ R!Init /\ D!Init /\ T!Init
    /\ first = "" /\ sample = "" /\ admission = InitialOffer
    /\ pin = "" /\ decision = "" /\ relay = "" /\ lost = "" /\ credited = ""
    /\ useReply = "" /\ recovered = FALSE /\ tenure = NoTenure

Roster ==
    /\ \/ RecoverRosterMemberRunning(Agent, "r1", 1, 1, "clerk", "TurnDriven", TRUE)
       \/ RecoverMemberSessionBindingFreshRunning(Agent, "r1", "session1", None)
       \/ /\ Opened
          /\ RecoverMemberSessionBindingReplacingRunning(
               Agent, identity_to_runtime[Agent], "session2", Some("session1"))
       \/ /\ Opened
          /\ RecoverRosterMemberResetRunning(Agent, "r1", 1, "r2", 2, 2)
    /\ UNCHANGED <<Exchange, Orders, Register>>

\* Two distinct row keys, same generation and receiver. Read order is free.
OpenTable ==
    /\ \/ X!OpenSpeaking(TRUE, TRUE, 2)
       \/ /\ x_record = "NotRead" /\ X!BeginRecordReadIdle
       \/ \E ref \in Refs :
            X!AdoptRowInForce(ref, ref, 1, "InForce", 0, "ops", Receiver,
                              "Members", {Sender}, ref, "SameHost", "")
       \/ /\ x_in_force_set = Refs /\ X!EndRecordRead(1, TRUE)
    /\ UNCHANGED <<vars, first, sample, Orders, Register>>

\* The two seat reads are not atomic. Reset may occur between them or
\* after publication. A second apply can repair a mixed or stale pair.
ApplyTable ==
    /\ Ready
    /\ \/ /\ x_pinned_revision = 0 \/ (Seat = "new" /\ "old" \in {x_accepting_seat[i] : i \in DOMAIN x_accepting_seat})
          /\ X!BeginApply(1, FALSE, FALSE)
          /\ UNCHANGED <<sample, first>>
       \/ /\ \E ref \in Refs :
                X!DeclareRowKept(ref, ref, "", "ops", Receiver, "Members", {Sender}, ref, ref, TRUE)
          /\ UNCHANGED <<sample, first>>
       \/ /\ x_phase = "Declaring" /\ x_declared_pairs = Refs /\ first = ""
          /\ first' \in Refs /\ sample' = Seat /\ UNCHANGED XVars
       \/ /\ first # ""
          /\ X!PinUnchanged([i \in Refs |-> IF i = first THEN sample ELSE Seat],
                  [i \in {Sender} |-> "senderSeat"],
                  [i \in Refs \cup {Sender} |-> IF i = Sender THEN "ops" ELSE Receiver],
                  [i \in Refs \cup {Sender} |-> i],
                  [i \in {"ops", Receiver} |-> 1], [i \in {"ops", Receiver} |-> 1])
          /\ first' = "" /\ sample' = ""
    /\ UNCHANGED <<vars, Orders, Register>>

\* A counterpart pins the row generation. This action exercises the
\* exchange's offering-seat admission and the sending graph's offer.
Send ==
    /\ X!ClassifyUseAdmittedIdle("id", "id", 1, "ops", "Offers",
                                Sender, "id", Sender, "senderSeat")
    /\ S!OfferToCounterpart(TRUE, "Member", FALSE, 1, None, TRUE, TRUE,
                            "Pinned", "Counterpart", "Present", "NotAsked", "Hold")
    /\ UNCHANGED <<vars, first, sample, RVars, admission, pin, decision, relay, lost, credited, Register>>

\* Both classifications are reads under the same exchange guard. Their
\* generated action guards must be enabled on this exact snapshot.
Applied(ref) == ENABLED X!ClassifyOfferAppliedIdle(Receiver, ref, ref)
PairAgrees == x_accepting_seat["id"] = x_accepting_seat["name"]
OfferAnswer ==
    IF ~PairAgrees /\ Defect # "idOnly" THEN "NotApplied"
    ELSE IF x_accepting_seat["id"] = Seat THEN "AppliedToAnsweredSeat"
    ELSE "AppliedToAnotherSeat"
Receive ==
    /\ Ready /\ s_phase = "Offered" /\ r_phase = "Absent"
    /\ Applied("id") /\ Applied("name")
    /\ X!ClassifyUseAdmittedIdle("id", "id", 1, Receiver, "CarriedIn",
                                "id", Sender, "id", Seat)
    /\ \/ /\ R!OfferToAppliedMember(TRUE, "Counterpart", FALSE, 1, None, TRUE, TRUE,
                                    "Pinned", "Member", "Present", OfferAnswer, "Hold")
          /\ pin' = Seat
          /\ admission' = [refused |-> "", byId |-> x_accepting_seat["id"], byName |-> x_accepting_seat["name"]]
       \/ /\ admission = InitialOffer
          /\ \/ R!OfferMemberNotApplied(TRUE, "Counterpart", FALSE, 1, None, TRUE, TRUE,
                                      "Pinned", "Member", "Present", OfferAnswer, "Hold")
             \/ R!OfferMemberAppliedElsewhere(TRUE, "Counterpart", FALSE, 1, None, TRUE, TRUE,
                                             "Pinned", "Member", "Present", OfferAnswer, "Hold")
          /\ admission' = [admission EXCEPT !.refused = OfferAnswer] /\ UNCHANGED pin
    /\ UNCHANGED <<vars, first, sample, SVars, decision, relay, lost, credited, Register>>

Party == IF Seat = pin \/ Defect = "currentHolder" THEN "Pinned" ELSE "Other"
Decide ==
    /\ pin # ""
    /\ \/ X!ClassifyUseAdmittedIdle("id", "id", 1, Receiver, "Holds", "id", Sender, "id", pin)
       \/ X!ClassifyUseAdmittedDeclaring("id", "id", 1, Receiver, "Holds", "id", Sender, "id", pin)
    /\ \/ /\ R!AcceptAssignHeld("Acceptor", 1, 1, TRUE, TRUE, Party, "Pinned", "Proposed", 1, "Hold")
          /\ decision' = Seat
       \/ /\ R!CloseHeldCompleted("Acceptor", 2, 1, "InProgress", "Holder", None, TRUE, TRUE,
                                  Party, "Completed", 1, "Hold")
          /\ decision' = Seat
       \/ /\ Seat # pin
          /\ \/ R!Withdraw("Offerer", 1, 1)
             \/ /\ s_phase = "Accepted"
                /\ R!SeverSeatEndedAcross("Offerer", "Counterpart", FALSE, 2, 1, "InProgress",
                                          "Holder", None, TRUE, TRUE, "Ended", "Pinned", 1)
          /\ UNCHANGED decision
    /\ UNCHANGED <<vars, first, sample, SVars, admission, pin, relay, lost, credited, Register>>

\* A pass reads the counterpart by original pair key. Losing this answer
\* does not undo the recorded decision. A close can overtake acceptance.
Observe ==
    /\ relay = ""
    /\ \/ /\ s_phase = "Offered" /\ r_phase \in {"Accepted", "Closed"}
          /\ relay' = "Accept"
       \/ /\ s_phase = "Offered" /\ r_phase = "Withdrawn" /\ relay' = "Decline"
       \/ /\ s_phase = "Accepted" /\ r_phase = "Severed" /\ relay' = "Sever"
       \/ /\ s_phase = "Accepted" /\ (r_phase = "Closed" \/ Defect = "guessedClose")
          /\ relay' = "Close"
    /\ UNCHANGED <<vars, Exchange, SVars, RVars, admission, pin, decision, lost, credited, Register>>

Interrupt ==
    /\ relay # "" /\ lost = "" /\ lost' = relay /\ relay' = ""
    /\ UNCHANGED <<vars, Exchange, SVars, RVars, admission, pin, decision, credited, Register>>

Feedback ==
    /\ relay # ""
    /\ X!ClassifyUseAdmittedIdle("id", "id", 1, "ops", "CarriedBack",
                                Sender, "id", Sender, "senderSeat")
    /\ \/ /\ relay = "Accept"
          /\ S!AcceptMirrored("Acceptor", 1, 1, TRUE, TRUE, "Pinned", "NotAsked", "Proposed", 1, "Hold")
       \/ /\ relay = "Decline" /\ S!Decline("Acceptor", 1, 1)
       \/ /\ relay = "Close"
          /\ S!CloseMirrored("Acceptor", 2, 1, "NotRead", "NoClaim", None, TRUE, TRUE,
                             "Pinned", "Completed", 1, "NotAsked")
       \/ /\ relay = "Sever"
          /\ S!SeverMirrored("Acceptor", "Counterpart", FALSE, 2, 1, "NotRead", "NoClaim",
                             None, TRUE, TRUE, "NotAsked", "Pinned", 1)
    /\ relay' = "" /\ credited' = IF Defect = "retarget" THEN Seat ELSE pin
    /\ UNCHANGED <<vars, first, sample, RVars, admission, pin, decision, lost, Register>>

\* The declared succession is from a principal to this same receiver.
\* Row A was declared for generation 1. B may supersede A on seat end
\* or after use, including with exactly the same successor seat.
Slot == "handoff"
OpenRegister ==
    /\ \/ /\ T!Open(TRUE, "Principal", TRUE, "NotAsked", TRUE) /\ UNCHANGED DVars
       \/ /\ \/ D!OpenRun(TRUE, 1)
             \/ D!BeginRecordReadNotRead
             \/ D!AdoptRow("A", Slot, "Succession", Receiver, "inc", "old", 1, FALSE)
             \/ /\ d_declared_set = {"A"} /\ D!EndRecordRead(1, TRUE, "Speaks")
          /\ UNCHANGED TVars
    /\ UNCHANGED <<vars, Exchange, Orders, useReply, recovered, tenure>>

ReplaceRow ==
    /\ Ready /\ d_declared_set = {"A"}
    /\ D!DeclareReplacing("B", Slot, "Succession", Receiver, "inc", Seat,
                          "Seated", Seat # "old", FALSE, "NotEnded")
    /\ UNCHANGED <<vars, Exchange, Orders, TVars, useReply, recovered, tenure>>

ImagePlace(row) ==
    IF ~d_image_known THEN "NoImage"
    ELSE IF row \in d_image THEN "Present"
    ELSE IF row \in d_used_rows THEN "Used"
    ELSE IF row \in d_declared_set THEN "Omitted" ELSE "Absent"

\* Each declared seat is in this incarnation. The only end in the bound
\* is the recorded change from generation one to generation two.
RowRead(row, ended) ==
    D!work_row_read(d_speaking = "Speaks", Ready, d_row_authority[row] = Seat,
                    FALSE, ended, FALSE, ImagePlace(row))
SeatEnded(row) == d_row_authority[row] = "old" /\ identity_runtime_generations[Agent] = 2
ReadRow(row) == RowRead(row, SeatEnded(row))
Choice(reading) == D!work_row_choice("Succession", FALSE, reading)

\* A second request can spend the replacement before the first one
\* resumes. It never supplies a reply to the original request.
Use ==
    /\ Ready /\ d_phase = "Read" /\ t_version = 1
    /\ LET row == d_slot_row[Slot] IN
        /\ row = "A" \/ useReply # ""
        /\ Choice(ReadRow(row)) = "Select"
        /\ T!TakeOverNeedsTheUse("Neither", "Member", 1, TRUE, "Succeeds", "NotAsked", FALSE)
        /\ D!UseRow(row, Slot)
    /\ UNCHANGED <<vars, Exchange, Orders, useReply, recovered, tenure>>

Write ==
    /\ D!WriteWritten
    /\ IF "A" \in d_open_used THEN useReply' \in {"lost", "written"}
       ELSE UNCHANGED useReply
    /\ UNCHANGED <<vars, Exchange, Orders, TVars, recovered, tenure>>

\* Resolve the current generation from the published image. The negative
\* controls substitute the current generation for the requested one, or
\* supply a stale observation of the seat end and bind the replacement.
Take ==
    /\ useReply # "" /\ d_phase = "Read"
    /\ LET current == d_slot_row[Slot]
           observed == d_row_generation[current]
           requested == IF Defect = "staleUse" THEN observed ELSE 1
           heldSeat == IF Defect = "staleSeat" THEN Seat ELSE "old"
           read == RowRead(current, SeatEnded(current) /\ Defect # "staleSeat")
       IN
        /\ d_row_authority[current] = "old"
        /\ Choice(read) = "RememberUsed"
        /\ D!work_used_generation(read, observed, requested)
        /\ IF heldSeat = "old" THEN StandsAt("r1", 1) ELSE StandsAt("r2", 2)
        /\ \/ /\ useReply = "written"
              /\ T!TakeOver("Neither", "Member", 1, TRUE, "Succeeds", "Written", FALSE)
           \/ /\ useReply = "lost"
              /\ ENABLED D!UseAlreadyUsed(current, Slot)
              /\ T!TakeOverOnAWrittenUse("Neither", "Member", 1, TRUE, "Used", "NotAsked", FALSE)
        /\ tenure' = [seat |-> Seat, generation |-> observed, used |-> current \in d_used_rows]
    /\ recovered' = (useReply = "lost")
    /\ UNCHANGED <<vars, Exchange, Orders, DVars, useReply>>

JointNext ==
    \/ Roster
    \/ /\ ~Opened /\ (OpenTable \/ OpenRegister)
    \/ /\ Opened
       /\ \/ ApplyTable \/ Send \/ Receive \/ Decide \/ Observe \/ Interrupt \/ Feedback
          \/ ReplaceRow \/ Use \/ Write \/ Take

JointSpec == JointInit /\ [][JointNext]_joint

\* Feed observed overlap, restriction and clock facts to the load's
\* own grant and succession operators before starting the joint search.
GrantReads ==
    LET conflict == D!work_grants_conflict(FALSE, TRUE, FALSE, TRUE, TRUE, TRUE)
        inverse == D!work_grants_conflict(TRUE, FALSE, FALSE, TRUE, TRUE, TRUE)
        separate == D!work_grants_conflict(TRUE, TRUE, FALSE, FALSE, TRUE, TRUE)
        bare == D!work_grants_conflict(FALSE, FALSE, FALSE, TRUE, TRUE, TRUE)
    IN
      /\ conflict /\ inverse /\ ~separate /\ ~bare
      /\ D!work_grant_read("InForce", conflict, TRUE) = "Unknown"
      /\ D!work_grant_read("InForce", separate, TRUE) = "Expired"
      /\ D!work_grant_read("SeatEnded", conflict, TRUE) = "SeatEnded"
      /\ D!work_row_choice("Grant", FALSE, "Unknown") = "StopUnknown"
      /\ D!work_row_choice("Succession", TRUE, "Used") = "Skip"
      /\ D!work_row_choice("Succession", TRUE, "InForce") = "Select"

\* Independently observe live runtime/generation agreement, and test
\* the original request against actual row generations after each write.
HostReads ==
    /\ model_step_count = 0 => GrantReads
    /\ Ready = (Agent \in DOMAIN member_session_bindings)
    /\ ~StandsAt("r1", 2) /\ ~StandsAt("r2", 1)
    /\ Ready => (StandsAt("r1", 1) = (identity_runtime_generations[Agent] = 1))
    /\ Ready => (StandsAt("r2", 2) = (identity_runtime_generations[Agent] = 2))
    /\ Opened /\ d_phase = "Read" =>
        LET row == d_slot_row[Slot]
            reading == ReadRow(row)
            generation == d_row_generation[row]
        IN
          /\ (Choice(reading) = "Select") =
              (row \in d_image /\ d_row_authority[row] = Seat)
          /\ (Choice(reading) = "RememberUsed") =
              (row \in d_used_rows /\ d_row_authority[row] = Seat)
          /\ D!work_used_generation(reading, generation, 1) =
              (row = "A" /\ row \in d_used_rows /\ Seat = "old")

OfferSound ==
    /\ (r_phase = "Absent") = (pin = "")
    /\ (pin # "" => admission.byId = pin /\ admission.byName = pin)
SeatBound == decision \in {"", pin} /\ credited \in {"", pin}
ProvenFeedback ==
    /\ (s_phase = "Accepted" => r_phase \in {"Accepted", "Closed", "Severed"})
    /\ (s_phase = "Closed" => r_phase = "Closed")
    /\ (s_phase = "Severed" => r_phase = "Severed")
    /\ (s_phase = "Declined" => r_phase = "Withdrawn")
ExactUse ==
    IF t_version = 2 THEN tenure = [seat |-> "old", generation |-> 1, used |-> TRUE]
    ELSE tenure = NoTenure

Reachability ==
    /\ admission.refused = "NotApplied" => PrintT("ReachedSplit")
    /\ admission.refused = "AppliedToAnotherSeat" => PrintT("ReachedRefused")
    /\ Ready /\ member_session_bindings[Agent] = "session2" /\ Seat = "old"
       /\ decision = "old" => PrintT("ReachedRebound")
    /\ recovered => PrintT("ReachedRecovered")
    /\ s_phase = "Offered" /\ r_phase = "Accepted" /\ lost = "Accept"
       /\ pin = "old" /\ x_accepting_seat["id"] = "new" /\ x_accepting_seat["name"] = "new"
       => PrintT("ReachedAwaitingAccept")
    /\ s_phase = "Accepted" /\ r_phase = "Closed" /\ lost = "Close"
       /\ pin = "old" /\ x_accepting_seat["id"] = "new" /\ x_accepting_seat["name"] = "new"
       => PrintT("ReachedAwaitingClose")
    /\ s_phase = "Closed" /\ lost = "Close" /\ pin = "old" /\ Seat = "new" => PrintT("ReachedClosed")
    /\ s_phase = "Severed" /\ lost = "Accept" /\ pin = "old" /\ x_accepting_seat["id"] = "new"
       => PrintT("ReachedSevered")
    /\ useReply = "written" /\ "B" \in d_used_rows /\ tenure = NoTenure /\ Seat = "old"
       => PrintT("ReachedReplaced")
    /\ recovered /\ s_phase = "Severed" /\ lost = "Accept" /\ credited = tenure.seat => PrintT("ReachedJoined")
====
