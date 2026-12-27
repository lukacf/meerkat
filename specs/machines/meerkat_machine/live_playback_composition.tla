---- MODULE live_playback_composition ----
\* A bounded product of the generated MeerkatMachine and SessionDocument.
\* The runner derives volatile resets, namespaces the document and imports CI
\* invariants. All authority transitions below are generated actions.
EXTENDS PlaybackAuthorities
CONSTANT Defect

S == "session_1"
A == "A"
B == "B"
Empty == "empty"
ASSUME SessionLlmIdentityValuesDeep # {}
PlaybackIdentities == {CHOOSE identity \in SessionLlmIdentityValuesDeep : TRUE}
Identity == CHOOSE identity \in PlaybackIdentities : TRUE

\* Each channel has one distinct interaction, response and item. The saved
\* image is the projection of a successful store write onto that exact tuple.
\* stage models the close task, writer the session mutation guard. The guard
\* spans both generated steps of admission. lost records a failed close save.
VARIABLES stage, writer, saved, restarted, lost, bAdmitted
Harness == <<stage, writer, saved, restarted, lost, bAdmitted>>
AllState == <<vars, DocumentVars, Harness>>
Bound(c) == c \in DOMAIN live_channel_session_by_channel
Replaying == A \in live_close_replay_running_channels
Debt == A \in live_close_settlement_deferred_channels
Target == IF S \in DOMAIN doc_session_live_assistant_playback_response_id
          THEN doc_session_live_channel_id[S] ELSE Empty

PlaybackInit ==
    /\ Init /\ Doc!Init
    /\ stage = "new" /\ writer = Empty /\ saved = Empty
    /\ restarted = FALSE /\ lost = FALSE /\ bAdmitted = FALSE

\* The same registration sequence after a process restart. No provider
\* output handles or close tasks survive. Only the durable target carries.
Register ==
    /\ ( \/ model_step_count = 0 /\ Initialize
         \/ model_step_count = 1 /\ RegisterSessionIdle(S, None, {})
         \/ model_step_count = 2 /\ PrepareBindingsIdle("runtime_1", 1, Some(1), None, S, "Session") )
    /\ UNCHANGED <<DocumentVars, Harness>>

Open(c) == ResolveLiveOpenAdmissionAcceptedAttached(S, c, Identity, None)
StartClose ==
    /\ ( \/ stage = "new" /\ Open(A) /\ stage' = "live"
         \/ stage = "live" /\ BeginLiveCloseReplayAttached(S, A) /\ stage' = "begun"
         \/ stage = "begun" /\ RecordLiveCloseClosedAttached(S, A, 1) /\ stage' = "closed"
         \/ stage = "closed" /\ DeferLiveCloseSettlementAttached(S, A) /\ stage' = "queued" )
    /\ UNCHANGED <<DocumentVars, writer, saved, restarted, lost, bAdmitted>>

\* B may bind while A still has custody. A stale image after a cold
\* registration instead goes through recovery under the open lease.
OpenReplacement ==
    /\ stage \in {"queued", "applied", "refused", "settled", "resolved", "ended",
                  "failed", "interrupted", "repaired", "restored"}
    /\ ~Bound(B)
    /\ (stage # "restored" \/ Defect = "skipRecovery")
    /\ Open(B)
    /\ UNCHANGED <<DocumentVars, Harness>>

BeginWrite(c) ==
    /\ Target = Empty /\ saved = Empty
    /\ IF c = A THEN stage = "queued" ELSE Bound(B)
    /\ Doc!AdmitLiveInteractionTranscript(S, c, c)
    /\ writer' = c
    /\ UNCHANGED <<vars, stage, saved, restarted, lost, bAdmitted>>

CommitWrite ==
    /\ writer # Empty
    /\ Doc!AdmitLiveAssistantPlaybackTarget(S, writer, writer, writer, writer, 0)
    /\ saved' = writer /\ writer' = Empty
    /\ stage' = IF writer = A THEN "applied" ELSE stage
    /\ bAdmitted' = (bAdmitted \/ writer = B)
    /\ UNCHANGED <<vars, restarted, lost>>

\* Refusal is observed without mutating either machine. A late projection
\* that persisted before a handle binding error still takes the applied path.
RefuseLateA ==
    /\ stage = "queued" /\ Target = B
    /\ stage' = "refused"
    /\ UNCHANGED <<vars, DocumentVars, writer, saved, restarted, lost, bAdmitted>>

Settle(c) == Doc!ResolveLiveAssistantPlaybackOnChannelClose(S, c, c, c, c, 0)
FinalCheck ==
    /\ stage \in {"applied", "refused"}
    /\ IF (Target = A /\ Defect # "skipFinal") \/ (Target = B /\ Defect = "wrongOwner")
       THEN /\ Settle(Target) /\ saved' = Empty
       ELSE UNCHANGED <<DocumentVars, saved>>
    /\ stage' = IF stage = "refused" THEN "unrecorded" ELSE "settled"
    /\ UNCHANGED <<vars, writer, restarted, lost, bAdmitted>>

\* A failed store commit discards the volatile mutation. The last saved
\* image remains authoritative and no successful settlement is reported.
SaveFails ==
    /\ stage = "applied" /\ Target = A
    /\ Settle(A) /\ lost' = TRUE
    /\ stage' = IF Defect = "forgiveFailure" THEN "settled" ELSE "failed"
    /\ UNCHANGED <<vars, writer, saved, restarted, bAdmitted>>

Finish ==
    /\ ( \/ stage \in {"settled", "unrecorded"} /\ ResolveLiveCloseSettlementAttached(S, A)
            /\ stage' = IF stage = "unrecorded" THEN "rejected" ELSE "resolved"
         \/ stage \in {"resolved", "rejected"}
            /\ EndLiveCloseReplayChannelGoneAttached(S, A,
                  IF stage = "rejected" THEN "RowsUnrecorded" ELSE "Clean")
            /\ stage' = "ended"
         \/ stage = "failed" /\ EndLiveCloseReplayChannelGoneAttached(S, A, "Interrupted")
            /\ stage' = "interrupted" )
    /\ UNCHANGED <<DocumentVars, writer, saved, restarted, lost, bAdmitted>>

Restart ==
    /\ ~restarted /\ saved = A /\ ~Bound(B)
    /\ ResetVolatile /\ Doc!ResetVolatile
    /\ restarted' = TRUE /\ stage' = "cold"
    /\ UNCHANGED <<writer, saved, lost, bAdmitted>>

Recover ==
    /\ stage = "cold" /\ saved = A
    /\ Doc!RecoverLiveAssistantPlaybackTarget(S, saved, saved, saved, saved, 0)
    /\ stage' = "restored"
    /\ UNCHANGED <<vars, writer, saved, restarted, lost, bAdmitted>>

Repair ==
    /\ stage = "restored" /\ ~Bound(B) /\ ~Replaying /\ ~Debt
    /\ Settle(A) /\ saved' = Empty /\ stage' = "repaired"
    /\ UNCHANGED <<vars, writer, restarted, lost, bAdmitted>>

PlaybackNext ==
    \/ Register
    \/ /\ model_step_count >= 3
       /\ IF writer # Empty THEN CommitWrite
          ELSE (StartClose \/ OpenReplacement \/ BeginWrite(A) \/ BeginWrite(B)
                \/ RefuseLateA \/ FinalCheck \/ SaveFails \/ Finish \/ Restart \/ Recover \/ Repair)

PlaybackSpec == PlaybackInit /\ [][PlaybackNext]_AllState

ReplacementOwnsSlot ==
    /\ (bAdmitted => (saved = B /\ Target = B /\ Bound(B)))
RetiredOwnerGone ==
    /\ (stage \in {"resolved", "rejected", "ended"} /\ ~lost => saved # A)
FailureKeepsDebt ==
    /\ (lost /\ ~restarted => Debt)
ReopenAfterRepair ==
    /\ (restarted /\ Bound(B) => saved # A)
CommittedImageMatches ==
    /\ (stage # "cold" /\ (~lost \/ restarted) => Target = saved)

NeverCloseFirst == ~(stage = "ended" /\ bAdmitted /\ ~restarted /\ live_close_replay_outcome_by_channel[A] = "Clean")
NeverReplacementFirst == ~(stage = "ended" /\ bAdmitted /\ live_close_replay_outcome_by_channel[A] = "RowsUnrecorded")
NeverOverlap == ~(stage = "applied" /\ Bound(B) /\ Replaying /\ Debt /\ saved = A)
NeverReload == ~(stage = "repaired" /\ bAdmitted /\ ~lost)
NeverFailedReload == ~(stage = "repaired" /\ bAdmitted /\ lost)
NeverInterrupted == ~(stage = "interrupted" /\ Debt /\ saved = A)
====
