---- MODULE instruction_placement_joint ----
\* Bounded contract audit. EXTENDS the generated MobMachine and instantiates
\* SessionDocumentMachine as D. The host and mob are fixed, with one member,
\* one durable session, two member incarnations and two host bindings.
\* Materialize the session and placement from recovery signals, then explore
\* delivery, a revoke, retirement, host replacement and fresh/resumed runs.
\*
\* The request table models bridge custody. A prepared snapshot and its
\* placement are immutable. Up to two attempts, one worker restart and one
\* outstanding answer per attempt. A second preparation may replace a
\* worker while the original answer is in flight. Actor turns serialize
\* prepare/bind and authorize/record. No model of
\* sender authentication, physical transport, journal IO or liveness.
EXTENDS PlacementFixture
CONSTANTS Defect, Goal
VARIABLES requests, receipt, attempts, active, restarted, released, fault, hit, turn
bridge == <<requests, receipt, attempts, active, restarted, released, fault, hit, turn>>
joint == <<vars, document, bridge>>
JointView == <<[vars EXCEPT ![MobStep] = 0], [document EXCEPT ![DocumentStep] = 0], bridge>>

Mob == "mobid_1"
Host == "hostid_1"
Agent == "agentidentity_1"
Sid == "sessionid_1"
Supervisor == "owner_session"
Slot == "instruction"
Dispose == "RuntimeReleasedOnlyHostOwned"
Empty == [x \in {} |-> None]
Seated == Agent \in DOMAIN identity_to_runtime
Owed == Agent \in DOMAIN member_instruction_owed
Bound == Host \in DOMAIN host_bind_phase /\ host_bind_phase[Host] = "Bound"
Seeded == Sid \in DOMAIN session_instruction_owner
Current == Seated /\ member_state_markers[identity_to_runtime[Agent]] = "Active"
Routable == Current /\ Bound /\ current_placed_spawn_host_binding_generations[Agent] = host_binding_generations[Host]
Placement ==
    [mob |-> Mob, agent |-> Agent, runtime |-> identity_to_runtime[Agent], session |-> member_session_bindings[Agent],
     host |-> member_placement[Agent], binding |-> current_placed_spawn_host_binding_generations[Agent],
     generation |-> identity_runtime_generations[Agent], fence |-> identity_runtime_fence_tokens[Agent]]
Snapshot ==
    [revision |-> operator_instruction_revision, effect |-> operator_instruction_effect,
     digest |-> operator_instruction_digest, bytes |-> operator_instruction_body_bytes]
Target == session_instruction_target_generation[Sid]
Effective == session_instruction_effective_effect[Sid]
TargetActive == Slot \in DOMAIN session_instruction_target_effect[Sid]
                /\ session_instruction_target_effect[Sid][Slot] = "Active"

JointInit ==
    /\ Init /\ D!Init
    /\ requests = Empty /\ receipt = Empty /\ attempts = 0 /\ active = 0
    /\ restarted = FALSE /\ released = FALSE /\ fault = "" /\ hit = FALSE /\ turn = [kind |-> "idle"]

\* Recovery of a committed spawn includes the actual generated debt reset.
\* Reuse the session, member name and instruction generation across reseating.
BindHost ==
    /\ ~Bound
    /\ LET g == IF Host \in DOMAIN host_binding_generation_highwater THEN 2 ELSE 1
       IN RecoverHostBindingRunning(Host, "public_key", "endpoint", g, g, 7, 7, "engine",
              TRUE, FALSE, FALSE, FALSE, FALSE, FALSE, {}, FALSE, None, FALSE)

Seat ==
    /\ Bound /\ Seeded /\ ~Seated
    /\ Agent \notin DOMAIN current_placed_spawn_ids
    /\ LET g == IF Agent \in DOMAIN identity_runtime_generations THEN 2 ELSE 1
       IN RecoverCommittedPlacedSpawnRunning(
              IF g = 1 THEN "spawn_A" ELSE "spawn_B", Agent,
              IF g = 1 THEN "runtime_A" ELSE "runtime_B", g, 10 + g,
              Host, host_binding_generations[Host], Sid, [peer_id |-> "member_peer"],
              "profile", "TurnDriven", FALSE, IF g = 1 THEN "op_A" ELSE "op_B", Supervisor, FALSE)

ReplaceHost ==
    \/ /\ Current /\ Bound /\ host_binding_generations[Host] = 1
       /\ RevokeHost(Host, 1)
    \/ /\ Current /\ Bound /\ host_binding_generations[Host] = 2
       /\ PromoteCommittedPlacedSpawnCarrierBindingRunning(current_placed_spawn_ids[Agent],
            Agent, Placement.generation, Placement.fence, Host, 1, 2)

StartRelease ==
    /\ Routable /\ Placement.generation = 1 /\ operator_instruction_generation > 0
    /\ RecoverRosterMemberRetiringRunning(Agent, identity_to_runtime[Agent],
           Placement.fence, Placement.generation, Some(Sid), Some(Host))

Release ==
    /\ Seated /\ ~Current /\ ~released
    /\ ResolveMemberInstructionReleaseAuthorizedRunning(Agent, Sid, Dispose)
    /\ (D!ReleaseInstructionTarget(Sid, Mob) \/ D!ReleaseInstructionTargetAlreadyUnowned(Sid, Mob))
    /\ released' = TRUE
    /\ UNCHANGED <<requests, receipt, attempts, active, restarted, fault, hit, turn>>

Unseat ==
    /\ Seated /\ released
    /\ ObserveMemberRetirementArchivedPlacedLiveRunning(Agent, identity_to_runtime[Agent],
           Placement.fence, Placement.generation, Some(Sid), Dispose, FALSE)
    /\ released' = FALSE
    /\ UNCHANGED <<document, requests, receipt, attempts, active, restarted, fault, hit, turn>>

MobStepOnly ==
    /\ \/ RecoverOwnerBridgeSessionRunning(Supervisor, FALSE, FALSE)
       \/ BindHost
       \/ Seat
       \/ ReplaceHost
       \/ StartRelease
       \/ \E cleanup \in pending_placed_carrier_cleanup : ResolvePlacedCarrierCleanupActiveRunning(cleanup)
       \/ SetOperatorInstructionNewRunning(Slot, 1, "digest", 1, "Mob", "", None)
       \/ /\ operator_instruction_generation = 1
          /\ RevokeOperatorInstructionAdvanceRunning(Slot, 2)
    /\ UNCHANGED <<document, bridge>>

Seed ==
    /\ ~Seeded
    /\ D!RecoverSessionInstructionState(Sid, "Unowned", "", 0, 0)
    /\ UNCHANGED <<vars, bridge>>

\* The DSL preparation effect projects the current generation and member
\* session. The placed route adds the incarnation before transport.
Nonce(i) == IF i = 1 THEN "first" ELSE "second"

Prepare ==
    /\ (active = 0 \/ ~restarted) /\ attempts < 2 /\ Routable
    /\ PrepareMemberInstructionDeliveryDeliverRunning(Agent)
    /\ attempts' = attempts + 1 /\ active' = attempts + 1
    /\ restarted' = (restarted \/ active # 0)
    /\ hit' = (hit \/ (Goal = "Retry" /\ active = 1 /\ 1 \in DOMAIN receipt))
    /\ requests' = MapSet(requests, attempts + 1,
          [member |-> Placement, gen |-> operator_instruction_generation, body |-> Snapshot])
    /\ turn' = [kind |-> "bind"]
    /\ UNCHANGED <<document, receipt, released, fault>>

Bind ==
    /\ BindMemberInstructionAttemptRunning(Agent, Nonce(attempts))
    /\ turn' = [kind |-> "idle"]
    /\ UNCHANGED <<document, requests, receipt, attempts, active, restarted, released, fault, hit>>

Remove(i) ==
    /\ active' = IF i = active THEN 0 ELSE active
    /\ requests' = MapRemove(requests, i)
    /\ receipt' = MapRemove(receipt, i)
    /\ UNCHANGED <<attempts, restarted, released>>

Lose(i) ==
    /\ i \in DOMAIN receipt /\ Remove(i)
    /\ hit' = (hit \/ (Goal = "Lost" /\ i = 1 /\ active = 1 /\ Target = receipt[i]))
    /\ UNCHANGED <<vars, document, fault, turn>>

\* A relay may still deliver the old request. The target must be resident
\* under the exact route. A duplicate can report the higher generation it
\* actually holds. Record this observation before any further interleaving.
Commit(i, r) ==
    /\ i \notin DOMAIN receipt /\ Routable /\ r.member = Placement
    /\ LET b == r.body
       IN \/ D!RecordInstructionTargetAdvance(Sid, Mob, r.gen, b.revision, b.effect, b.digest, b.bytes, TRUE)
          \/ D!RecordInstructionTargetAlreadyRecorded(Sid, Mob, r.gen, b.revision, b.effect, b.digest, b.bytes, TRUE)
    /\ receipt' = MapSet(receipt, i, session_instruction_target_generation'[Sid])
    /\ UNCHANGED <<vars, requests, attempts, active, restarted, released, fault, hit, turn>>

\* The generated verdict decides whether this answer goes to Record.
\* Include corrupt wire observations even though the transport also checks
\* the generation. The independent check uses only the request history,
\* observed target and current placement, never the machine's nonce maps.
Authorize(i, r, observed, admitted) ==
    /\ i \in DOMAIN receipt
    /\ LET p == r.member
           sent == IF Defect = "StampCurrent" THEN r.gen ELSE observed
           exact == observed = r.gen /\ receipt[i] = r.gen
           valid == exact /\ i = active /\ Routable /\ Placement = p
       IN /\ IF admitted
             THEN AuthorizeMemberInstructionFeedbackCurrentRunning(
                     p.agent, Nonce(i), p.session, sent, p.mob, Mob, p.runtime,
                     p.generation, p.fence, Some(p.host), Some(p.binding))
             ELSE AuthorizeMemberInstructionFeedbackStaleRunning(
                     p.agent, Nonce(i), p.session, sent, p.mob, Mob, p.runtime,
                     p.generation, p.fence, Some(p.host), Some(p.binding))
          /\ fault' = IF admitted # valid THEN "feedback" ELSE fault
          /\ hit' = (hit \/ (~admitted /\ exact /\ Owed /\
                  CASE Goal = "Released" -> released
                    [] Goal = "Replaced" -> Routable /\ i = active /\ Placement.binding = p.binding
                          /\ Placement.generation # p.generation /\ r.gen = member_instruction_owed[Agent]
                    [] Goal = "Rebound" -> Routable /\ i = active /\ r.gen = member_instruction_owed[Agent]
                          /\ Placement.binding # p.binding /\ Placement.generation = p.generation
                    [] OTHER -> FALSE))
          /\ IF admitted
             THEN /\ turn' = [kind |-> "record", index |-> i, generation |-> sent]
                  /\ UNCHANGED <<requests, receipt, attempts, active, restarted, released>>
             ELSE /\ turn' = [kind |-> "idle"]
                  /\ Remove(i)
    /\ UNCHANGED document

Record(i, r, sent) ==
    /\ \/ RecordMemberInstructionTargetCurrentRunning(r.member.agent, r.member.session, sent)
       \/ RecordMemberInstructionTargetSupersededRunning(r.member.agent, r.member.session, sent)
       \/ RecordMemberInstructionTargetNotOwedRunning(r.member.agent, r.member.session, sent)
       \/ RecordMemberInstructionTargetStaleSessionRunning(r.member.agent, r.member.session, sent)
    /\ LET settled == Owed /\ Agent \notin DOMAIN member_instruction_owed'
           valid == i = active /\ Routable /\ Placement = r.member
                    /\ sent = r.gen /\ receipt[i] = r.gen /\ r.gen = member_instruction_owed[Agent]
                    /\ Target = r.gen /\ session_instruction_owner_mob[Sid] = Mob
       IN /\ fault' = IF settled /\ ~valid THEN "feedback" ELSE fault
          /\ hit' = (hit \/ (Goal = "Recorded" /\ settled)
                         \/ (Goal = "Superseded" /\ Owed /\ r.gen < member_instruction_owed[Agent] /\ ~settled))
    /\ Remove(i)
    /\ turn' = [kind |-> "idle"]
    /\ UNCHANGED document

Run(kind) ==
    /\ Seeded /\ Seated
    /\ LET start == IF Defect = "Resume" THEN "FreshRun" ELSE kind
       IN \/ D!ResolveRunStartInstructionsApply(Sid, start, "MidConversation")
          \/ D!ResolveRunStartInstructionsNoChange(Sid, start, "MidConversation")
    /\ LET changed == Effective # session_instruction_effective_effect'[Sid]
           applied == Slot \in DOMAIN session_instruction_effective_effect'[Sid]
           invalid == IF kind = "ResumeRun" THEN changed ELSE applied # TargetActive
       IN /\ fault' = IF invalid THEN "run" ELSE fault
          /\ hit' = (hit \/ (Goal = "Applied" /\ changed /\ applied)
                        \/ (Goal = "Revoked" /\ changed /\ ~applied /\ Target = 2))
    /\ UNCHANGED <<vars, requests, receipt, attempts, active, restarted, released, turn>>

Idle ==
    \/ MobStepOnly \/ Seed \/ Release \/ Unseat \/ Prepare
    \/ \E i \in DOMAIN requests :
         \/ Lose(i)
         \/ Commit(i, requests[i])
         \/ \E g \in 0..3, admitted \in BOOLEAN : Authorize(i, requests[i], g, admitted)
    \/ \E kind \in {"FreshRun", "ResumeRun"} : Run(kind)
JointNext ==
    \/ /\ turn.kind = "idle" /\ Idle
    \/ /\ turn.kind = "bind" /\ Bind
    \/ /\ turn.kind = "record" /\ Record(turn.index, requests[turn.index], turn.generation)
JointSpec == JointInit /\ [][JointNext]_joint

ExactFeedback == fault # "feedback"
DebtConserved ==
    (Seated /\ operator_instruction_generation > 0) =>
       IF Owed THEN member_instruction_owed[Agent] = operator_instruction_generation
       ELSE Agent \in DOMAIN member_instruction_recorded
            /\ member_instruction_recorded[Agent] = operator_instruction_generation
TargetReleased == released => Target = 0 /\ session_instruction_owner[Sid] = "Unowned"
RunBoundary == fault # "run"
\* For retry and loss, hit records the first committed response at the
\* crash or drop. Require the second attempt to earn credit for that same
\* target without replacement or a new write. The late first response can
\* still be in flight after a crash.
RecoveredCredit ==
    /\ Routable /\ Placement.generation = 1 /\ Placement.binding = 1
    /\ Target = 1 /\ attempts = 2 /\ active = 0
    /\ Agent \in DOMAIN member_instruction_recorded /\ member_instruction_recorded[Agent] = 1
    /\ IF Goal = "Retry" THEN 1 \in DOMAIN receipt ELSE ~restarted

Unreached == ~(hit /\ (Goal \in {"Retry", "Lost"} => RecoveredCredit))
====
