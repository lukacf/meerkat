---- MODULE council_fork_joint ----
\* One council and two incarnations of one temporary mob. The single-slot
\* graph interleaves takeover, revoke, release, cleanup and job delivery.
\* Two-slot graphs add a hosted seat or a conflicting reservation beside
\* a local seat. They omit job delivery. One failed scope/receipt exchange,
\* one lost summary write, two committed attempts and one pending replay.
\* The council and fork variables are owned exclusively by generated actions.
\* The additional fields model observations on the two sides of those calls.
\* This is a finite safety search, with no fairness or eventual delivery claim.
EXTENDS model

CONSTANTS ForkedParticipantActivationRejectionValues, ForkedParticipantAttachDenialValues,
          ForkedParticipantCleanupRejectionValues, ForkedParticipantCleanupStateValues,
          ForkedParticipantExpiryIgnoreValues, ForkedParticipantReleaseRejectionValues,
          ForkedParticipantReservationRejectionValues, ForkedParticipantRevocationDenialValues,
          PendingReplayEffect, Defect
VARIABLES forkPhase, forkSteps, forkRequest, max_uses, use_count, fork_activation_id,
          active_attachment_id, granted_attachment_ids, cleanup_state
F == INSTANCE ForkLifecycle WITH phase <- forkPhase, model_step_count <- forkSteps,
                                 request_fingerprint <- forkRequest
fork == <<forkPhase, forkSteps, forkRequest, max_uses, use_count, fork_activation_id,
          active_attachment_id, granted_attachment_ids, cleanup_state>>

\* H is the second single-use fork owner. In the conflict graph the
\* request name was already held by another fingerprint and no reference
\* to that fork is present on the council's slot.
VARIABLES hPhase, hSteps, hRequest, hMax, hCount, hActivation, hAttachment, hGranted, hCleanup
H == INSTANCE ForkLifecycle WITH phase <- hPhase, model_step_count <- hSteps,
     request_fingerprint <- hRequest, max_uses <- hMax, use_count <- hCount,
     fork_activation_id <- hActivation, active_attachment_id <- hAttachment,
     granted_attachment_ids <- hGranted, cleanup_state <- hCleanup
otherFork == <<hPhase, hSteps, hRequest, hMax, hCount, hActivation, hAttachment, hGranted, hCleanup>>

VARIABLES layout, conflictSeen, scope, reply, persisted, fault, replayed
extra == <<layout, otherFork, conflictSeen, scope, reply, persisted, fault, replayed>>
pair == layout = "pair"
conflict == layout = "conflict"
single == layout \in {"single", "admission"}
ExactScope == <<"minted", "member", "session", "fence">>
HostSaved == persisted = "host-seat"

VARIABLES created, live, selected, selectedAt, stale, destroyed, destroyFailed, forkReceipt,
          wrongRelease, frozen, writeFailed, preSealRead, terminal, refused, delivered
target == <<created, live, selected, selectedAt, stale, destroyed, destroyFailed>>
slot == <<forkReceipt, wrongRelease>>
job == <<preSealRead, terminal, refused, delivered>>
VARIABLES attempt, registered, answer, cancelAt, localJoin, rival
handshake == <<attempt, registered, answer, cancelAt, localJoin, rival>>
joint == <<vars, extra, fork, target, slot, frozen, writeFailed, job, handshake>>
executor == IF layout = "admission" THEN registered ELSE "first"
owed == phase \in {"Concluded", "CleanupDebt"}

JointInit ==
    /\ Init /\ F!Init /\ H!Init
    /\ layout \in {"single", "pair", "conflict", "admission"}
    /\ attempt = "idle" /\ registered = "" /\ answer = <<>> /\ cancelAt = ""
    /\ localJoin = <<>> /\ rival = ""
    /\ conflictSeen = FALSE /\ scope = <<>> /\ reply = FALSE /\ persisted = ""
    /\ fault = "" /\ replayed = FALSE
    /\ created = "" /\ live = "" /\ selected = "" /\ selectedAt = 0 /\ stale = "" /\ destroyed = ""
    /\ destroyFailed = FALSE /\ forkReceipt = "" /\ wrongRelease = FALSE
    /\ frozen = "Unsealed" /\ writeFailed = FALSE
    /\ preSealRead = FALSE /\ terminal = None /\ refused = FALSE /\ delivered = None

\* Intent is persisted before the create. A crash can lose the returned
\* incarnation. A replacement under the same id can have an empty roster.
Open ==
    /\ OpenEmpty("request") \/ ClaimGrantPreparing("first", FALSE)
    /\ UNCHANGED <<fork, target, slot, frozen, writeFailed, job>>

Create ==
    /\ phase = "Preparing" /\ claim_id = executor /\ live = ""
    /\ live' = "minted" /\ created' \in {"minted", ""}
    /\ UNCHANGED <<vars, fork, selected, selectedAt, stale, destroyed, destroyFailed, slot, frozen, writeFailed, job>>

Replace ==
    /\ live = "minted" /\ destroyed = ""
    /\ live' = "replacement"
    /\ UNCHANGED <<vars, fork, created, selected, selectedAt, stale, destroyed, destroyFailed, slot, frozen, writeFailed, job>>

\* A durable capability reference precedes seating. An attached source can
\* outlive the worker before the seat acknowledgement has been persisted.
Provision ==
    /\ phase = "Preparing" /\ claim_id = executor /\ created = "minted" /\ live = created
    /\ \/ F!ReserveEmpty("capability", 1)
       \/ F!ActivateReserved("capability", "activation")
       \/ F!AttachActiveGrant("seat", TRUE, FALSE)
    /\ UNCHANGED <<vars, target, slot, frozen, writeFailed, job>>

ProvisionOther ==
    /\ phase = "Preparing" /\ claim_id = "first" /\ created = "minted" /\ live = created
    /\ \/ /\ pair
          /\ \/ H!ReserveEmpty("host-capability", 1)
             \/ H!ActivateReserved("host-capability", "host-activation")
             \/ H!AttachActiveGrant("host-seat", TRUE, FALSE)
          /\ UNCHANGED conflictSeen
       \/ /\ conflict
          /\ \/ /\ H!ReserveEmpty("unrelated", 1) /\ UNCHANGED conflictSeen
             \/ /\ ~conflictSeen /\ H!ReserveReservedConflict("expected", 1)
                /\ conflictSeen' = TRUE
             \/ /\ conflictSeen /\ H!ActivateReserved("unrelated", "foreign-activation")
                /\ UNCHANGED conflictSeen
    /\ UNCHANGED <<vars, fork, target, slot, frozen, writeFailed, job, layout,
                   scope, reply, persisted, fault, replayed>>

Discuss ==
    /\ single \/ (pair /\ hPhase = "Attached")
    /\ forkPhase = "Attached" /\ claim_id = executor
    /\ \/ /\ live = created /\ StartDiscussionPreparing(executor, 1)
       \/ StartMergeRunning(executor, 1)
    /\ UNCHANGED <<fork, target, slot, frozen, writeFailed, job>>

\* Bound the pre-seal recovery cut to lost create acknowledgement or
\* attached-before-seat. A second worker can also take over after a seal.
Recover ==
    /\ single \/ (conflict /\ hPhase = "Active" /\ forkPhase = "Attached")
    /\ claim_id = "first"
    /\ \/ /\ live # "" /\ (created = "" \/ forkPhase = "Attached")
          /\ ClaimTakeoverPreparing("second", TRUE)
       \/ ClaimTakeoverConcluded("second", TRUE)
       \/ ClaimTakeoverCleanupDebt("second", TRUE)
    /\ UNCHANGED <<fork, target, slot, frozen, writeFailed, job>>

Seal ==
    /\ \/ /\ SealResultMerging(executor, 1) /\ frozen' = "Executed"
       \/ /\ SealInterruptedPreparing("second", 2) /\ frozen' = "CoordinatorInterrupted"
    /\ UNCHANGED <<fork, target, slot, writeFailed, job>>

\* Classification and the actual fenced destroy are separate. A match
\* cannot carry authority to a successor while the call is outstanding.
Observed == IF destroyed = "" THEN live ELSE ""
Classify ==
    /\ owed /\ selected = "" /\ cleanup_attempts < 2
    /\ selectedAt' = claim_epoch
    /\ \/ /\ \/ CleanupTargetMatchConcluded(created, Observed)
             \/ CleanupTargetMatchCleanupDebt(created, Observed)
          /\ selected' = live
       \/ /\ \/ CleanupTargetUnprovedConcluded(created, Observed)
             \/ CleanupTargetUnprovedCleanupDebt(created, Observed)
          /\ selected' = IF Defect = "roster" /\ created = "" /\ live = "replacement" THEN live
                         ELSE IF created = "minted" THEN "gone" ELSE "unproved"
    /\ UNCHANGED <<fork, created, live, stale, destroyed, destroyFailed, slot, frozen, writeFailed, job>>

Destroy ==
    /\ ~pair \/ HostSaved \/ (Defect = "prematureDestroy" /\ reply)
    /\ owed /\ selected \in {"minted", "replacement"} /\ destroyed = ""
    /\ \/ /\ ~destroyFailed /\ destroyFailed' = TRUE /\ UNCHANGED destroyed
       \/ /\ selected = live \/ Defect = "skipFence"
          /\ destroyed' = live /\ UNCHANGED destroyFailed
    /\ UNCHANGED <<vars, fork, created, live, selected, selectedAt, stale, slot, frozen, writeFailed, job>>

\* After interrupted seating the slot appears acquired but unattached.
\* A replay still has its generated effect, even though the fork phase
\* does not change. The runner reads that effect from the generated contract.
Revoke ==
    /\ single /\ owed /\ exit_class = "CoordinatorInterrupted"
    /\ forkReceipt # "revoked"
    /\ \/ /\ F!RevokeAttached(TRUE) /\ forkReceipt' = "pending"
       \/ /\ forkReceipt = "pending" /\ F!RevokeRevocationPendingReplay(TRUE)
          /\ forkReceipt' = IF Defect = "pendingReplay" \/ PendingReplayEffect = "RevocationConverged"
                            THEN "revoked" ELSE "deferred"
       \/ /\ F!RevokeRevokedReplay(TRUE) \/ F!RevokeAlreadyTerminalExhausted(TRUE)
          /\ forkReceipt' = "revoked"
    /\ UNCHANGED <<vars, target, wrongRelease, frozen, writeFailed, job>>

\* The source can receive a release independently of cleanup, including
\* a delayed release after destroy or a mismatching attachment receipt.
Release ==
    /\ owed
    /\ \/ /\ F!ReleaseRevocationPending("seat") \/ F!ReleaseAttachedExhausts("seat")
          /\ forkReceipt' = IF single /\ exit_class = "Executed" THEN "released" ELSE forkReceipt
          /\ UNCHANGED wrongRelease
       \/ /\ ~wrongRelease /\ F!ReleaseAttachmentMismatchRevocationPendingAttached("other-seat")
          /\ wrongRelease' = TRUE
          /\ forkReceipt' = IF Defect = "wrongRelease" THEN "released" ELSE forkReceipt
    /\ UNCHANGED <<vars, target, frozen, writeFailed, job>>

Archive ==
    /\ F!CompleteCleanupPendingDebtRevoked \/ F!CompleteCleanupPendingDebtExhausted
    /\ UNCHANGED <<vars, target, slot, frozen, writeFailed, job>>

\* Local replay needs the source's exact attachment. Even loss of the
\* council summary after destruction cannot substitute a different seat.
\* The original actor can survive the loss of a hosted receipt with the
\* local seat already retired. The session binding has gone in this cut.
\* The local owner can still answer for its exact, previously granted seat.
RetiredLocalSeat ==
    /\ pair /\ owed /\ selected = "minted" /\ live = created /\ destroyed = ""
    /\ forkPhase = "Exhausted" /\ active_attachment_id = None

LocalReadback ==
    /\ Defect # "requireBinding" \/ ~RetiredLocalSeat
    /\ ~single /\ owed /\ selected # "" /\ forkReceipt = ""
    /\ F!ReleaseDuplicateConvergesExhausted("seat")
    /\ forkReceipt' = "released"
    /\ UNCHANGED <<vars, target, wrongRelease, frozen, writeFailed, job>>

\* The erroneous request-name fallback has a perfectly valid reference
\* to the other operation, so even a generated revoke could accept it.
BorrowReservation ==
    /\ conflict /\ owed /\ Defect = "foreignReservation" /\ H!RevokeActive(TRUE)
    /\ UNCHANGED <<vars, fork, target, slot, frozen, writeFailed, job, layout,
                   conflictSeen, scope, reply, persisted, fault, replayed>>

\* Hosted retirement is an actor barrier, represented by its exact scope
\* and a durable release at the hosted source. The coordinator has no direct
\* access to that source for replay. Only the same live actor can confirm.
ActorAvailable == pair /\ owed /\ selected = "minted" /\ live = created /\ destroyed = ""
HostBase == <<vars, fork, created, live, stale, destroyed, destroyFailed, wrongRelease,
              frozen, writeFailed, job, layout, conflictSeen>>
HostFrame == <<HostBase, selected, selectedAt, forkReceipt>>
\* Discard the actor handle and writer selection on either kind of loss.
\* ReadBarrier then requires a fresh Classify against the live incarnation.
LoseHandle == selected' = "" /\ selectedAt' = 0 /\ forkReceipt' = ""
SaveScope ==
    /\ ActorAvailable /\ scope = <<>> /\ hPhase = "Attached"
    /\ scope' = <<live, "member", "session", "fence">>
    /\ UNCHANGED <<HostFrame, otherFork, reply, persisted, fault, replayed>>

Retire ==
    /\ ActorAvailable /\ scope = ExactScope /\ ~reply /\ ~HostSaved
    /\ \/ /\ H!ReleaseAttachedExhausts("host-seat")
          /\ \/ /\ reply' = TRUE /\ UNCHANGED <<fault, selected, selectedAt, forkReceipt>>
             \/ /\ fault = "" /\ fault' = "reply" /\ reply' = FALSE /\ LoseHandle
       \/ /\ Defect = "wrongScope" /\ H!ReleaseAttachmentMismatchAttached("other-seat")
          /\ reply' = TRUE /\ UNCHANGED <<fault, selected, selectedAt, forkReceipt>>
    /\ UNCHANGED <<HostBase, scope, persisted, replayed>>

Unavailable ==
    /\ ActorAvailable /\ scope = ExactScope /\ fault = "" /\ hPhase = "Attached"
    /\ phase = "Concluded" /\ fault' = "outage"
    /\ UNCHANGED <<HostFrame, otherFork, reply, scope, persisted, replayed>>

SaveRelease ==
    /\ pair /\ owed /\ reply /\ ~HostSaved
    /\ persisted' = "host-seat" /\ reply' = FALSE
    /\ UNCHANGED <<HostFrame, otherFork, scope, fault, replayed>>

LoseReleaseWrite ==
    /\ pair /\ owed /\ reply /\ ~HostSaved /\ fault = ""
    /\ fault' = "write" /\ reply' = FALSE /\ LoseHandle
    /\ UNCHANGED <<HostBase, otherFork, scope, persisted, replayed>>

\* A durable scope alone is insufficient. The matching actor must replay
\* a completed barrier for this incarnation, member, session and fence.
ReadBarrier ==
    /\ ActorAvailable /\ scope = ExactScope /\ ~reply /\ ~HostSaved /\ ~replayed
    /\ hPhase = "Exhausted" /\ hGranted = {"host-seat"} /\ hActivation = "host-activation"
    /\ reply' = TRUE /\ replayed' = TRUE
    /\ UNCHANGED <<HostFrame, otherFork, scope, persisted, fault>>

\* Actual facts for the generated cleanup owner. A classified successor
\* satisfies the mob obligation only. Absence of a capability reference
\* does not remove the corresponding acquisition from the retained slots.
Gone == created = "minted" /\ live = "replacement"
Closed == destroyed # "" \/ selected = "gone"
Acquired == IF forkPhase = "Empty" THEN {} ELSE IF single THEN {"0"} ELSE {"0", "1"}
Seated == IF pair THEN {"0", "1"} ELSE IF conflict \/ exit_class = "Executed" THEN {"0"} ELSE {}
References == IF conflict THEN {"0"} ELSE Acquired
Hosted == IF pair THEN {"1"} ELSE {}
HostReceipts == IF HostSaved THEN {"1"} ELSE {}
Released == (IF forkReceipt = "released" THEN {"0"} ELSE {}) \cup HostReceipts
Revoked == IF forkReceipt = "revoked" THEN {"0"} ELSE {}

\* Mutate the owner's inputs at the boundary. An empty summary by itself
\* must not settle a partially covered council.
ForgeSuccessor == Defect = "creditSuccessor" /\ pair /\ selected = "gone"
DropSecond == Defect = "omitSlot" /\ conflict
OmitDebt == Defect = "ignoreDebt" /\ forkReceipt = "pending"
Report(Arm(_, _, _, _, _, _, _, _, _, _, _, _, _, _, _), owner, epoch) ==
    LET acquired == IF DropSecond THEN {"0"} ELSE Acquired
        hosts == IF ForgeSuccessor THEN Hosted ELSE HostReceipts
        released == IF ForgeSuccessor THEN Released \cup Hosted ELSE Released
        revoked == IF OmitDebt THEN {"0"} ELSE Revoked
    IN Arm(owner, epoch, acquired, Seated, References, Hosted, hosts,
           released, revoked, Cardinality(released) + Cardinality(revoked),
           FALSE, Closed, destroyFailed /\ ~Closed, FALSE, created = "")

Commit(owner, epoch) ==
    \/ Report(RecordCleanupSettledConcluded, owner, epoch)
    \/ Report(RecordCleanupSettledAfterDebt, owner, epoch)
    \/ Report(RecordCleanupDebtConcluded, owner, epoch)
    \/ Report(RecordCleanupDebtRetry, owner, epoch)
    \/ Report(RecordCleanupFencedConcluded, owner, epoch)
    \/ Report(RecordCleanupFencedCleanupDebt, owner, epoch)

\* The cleanup writer captured the claim at lookup. Its final write can
\* fail before commit. The hosted graph then reloads the durable receipt
\* and must ask the local fork owner about its released attachment again.
Cleanup ==
    /\ ~reply /\ owed /\ cleanup_attempts < 2 /\ selected # ""
    /\ \/ /\ ~writeFailed /\ writeFailed' = TRUE
          /\ UNCHANGED <<vars, stale>>
          /\ IF single THEN UNCHANGED <<selected, selectedAt, forkReceipt>>
             ELSE /\ destroyed # "" /\ selected' = "" /\ selectedAt' = 0 /\ forkReceipt' = ""
       \/ /\ LET epoch == IF Defect = "rebindClaim" THEN claim_epoch ELSE selectedAt
             IN Commit(IF epoch = 1 THEN "first" ELSE "second", epoch)
          /\ stale' = IF selectedAt = claim_epoch THEN stale
                      ELSE IF cleanup_attempts' = cleanup_attempts THEN "fenced" ELSE "accepted"
          /\ selected' = "" /\ selectedAt' = 0 /\ UNCHANGED <<writeFailed, forkReceipt>>
    /\ UNCHANGED <<fork, created, live, destroyed, destroyFailed, wrongRelease, frozen, job>>

\* A failed pre-seal write cannot supply a detached terminal. The second
\* coordinator can still take the original claim and seal its interruption.
BeforeSeal ==
    /\ ~preSealRead /\ forkPhase = "Attached" /\ ClassifyRecoveryPreparing
    /\ preSealRead' = TRUE
    /\ terminal' = IF Defect = "earlyTerminal" THEN Some(<<"task failure", 0>>) ELSE None
    /\ UNCHANGED <<fork, target, slot, frozen, writeFailed, refused, delivered>>

\* Model record_terminal and mark_settled at their individual CAS points.
\* The tuple is a collision-free digest abstraction. Its cleanup snapshot
\* can be older than the latest receipt, even on the first relink.
Outcome == <<exit_class, cleanup_attempts>>
Record ==
    /\ terminal.tag = "none"
    /\ ClassifyRecoveryConcluded \/ ClassifyRecoveryCleanupDebt \/ ClassifyRecoverySettled
    /\ terminal' = Some(IF Defect = "taskError" /\ writeFailed /\ exit_class = "Executed"
                         THEN <<"task failure", cleanup_attempts>> ELSE Outcome)
    /\ UNCHANGED <<fork, target, slot, frozen, writeFailed, preSealRead, refused, delivered>>

Acknowledge ==
    /\ terminal.tag = "some" /\ delivered.tag = "none"
    /\ \/ /\ ~refused
          /\ refused' = TRUE
          /\ delivered' = IF Defect = "otherJob" THEN Some(<<"joined", terminal.value>>) ELSE None
       \/ /\ delivered' = Some(<<"original", IF Defect = "resnapshot" THEN Outcome ELSE terminal.value>>)
          /\ UNCHANGED refused
    /\ UNCHANGED <<vars, fork, target, slot, frozen, writeFailed, preSealRead, terminal>>

CouncilNext ==
    \/ Open \/ Create \/ Replace \/ Provision \/ Discuss \/ Recover \/ Seal
    \/ Classify \/ Destroy \/ Revoke \/ Release \/ LocalReadback \/ Cleanup
    \/ /\ single /\ (Archive \/ BeforeSeal \/ Record \/ Acknowledge)

\* Detached admission cut. One reserved call, one local same-fingerprint
\* caller, one insert CAS loser. The store binds "original" on OpenEmpty.
\* A failed write can leave either the old row or the generated successor.
\* Registration, receiver cancellation and reply are separate observations
\* outside the generated state. No scheduler, lease clock or crash detector
\* is modeled. Recovery below requires an external coordinator and expiry.
frame == <<fork, target, slot, frozen, writeFailed, job>>
Recorded == <<"Recorded", "council", "original">>
InFlight == <<"InFlight", "council", "">>
Unconfirmed == <<"Unconfirmed", "council", "">>
Inline == <<"Inline", "council", "">>

ReserveCall ==
    /\ attempt = "idle" /\ attempt' = "reserved"
    /\ UNCHANGED <<vars, registered, answer, cancelAt, localJoin, rival, frame>>

Insert ==
    /\ attempt = "reserved" /\ (cancelAt = "" \/ Defect # "cancelDrops")
    /\ \/ /\ OpenEmpty("request") /\ attempt' \in {"confirmed", "uncertain"}
       \/ /\ ENABLED OpenEmpty("request") /\ UNCHANGED vars /\ attempt' = "uncertain"
    /\ UNCHANGED <<registered, answer, cancelAt, localJoin, rival, frame>>

\* The owner may have lost the claim acknowledgment, lost the claim to
\* another writer, or already found the winner's sealed outcome.
OwnClaim ==
    /\ attempt = "confirmed"
    /\ \/ /\ ClaimGrantPreparing("first", FALSE) /\ attempt' \in {"claimed", "failed"}
       \/ /\ ENABLED ClaimGrantPreparing("first", FALSE) /\ UNCHANGED vars /\ attempt' = "failed"
       \/ /\ ClaimBusyPreparing("first", FALSE) /\ attempt' = "failed"
       \/ /\ OpenReplayConcluded("request") /\ attempt' = "replayed"
    /\ UNCHANGED <<registered, answer, cancelAt, localJoin, rival, frame>>

Register ==
    /\ attempt = "claimed" /\ registered = "" /\ registered' = "first"
    /\ UNCHANGED <<vars, attempt, answer, cancelAt, localJoin, rival, frame>>

\* Keep the sender decision observable even when the receiver has gone.
Publish ==
    /\ answer = <<>>
    /\ \/ /\ registered = "first" /\ (Defect # "waitPublished" \/ owed) /\ answer' = Recorded
       \/ /\ attempt = "replayed" /\ answer' = Inline
       \/ /\ attempt \in {"failed", "uncertain"}
          /\ answer' = CASE Defect = "promiseAmbiguous" -> Recorded
                         [] Defect = "omitRetryId" -> <<"Unconfirmed", "", "">>
                         [] OTHER -> Unconfirmed
       \/ /\ Defect = "afterClaim" /\ attempt = "claimed" /\ registered = "" /\ answer' = Recorded
       \/ /\ Defect = "earlyPromise" /\ attempt = "confirmed" /\ answer' = Recorded
    /\ UNCHANGED <<vars, attempt, registered, cancelAt, localJoin, rival, frame>>

CancelReceiver ==
    /\ attempt # "idle" /\ cancelAt = "" /\ answer = <<>> /\ cancelAt' = attempt
    /\ UNCHANGED <<vars, attempt, registered, answer, localJoin, rival, frame>>

\* A local reservation is visible even before the insert completes.
CanJoin == localJoin = <<>> /\ attempt \in {"reserved", "confirmed", "claimed"} /\ frozen = "Unsealed"
LocalJoin ==
    /\ CanJoin /\ Defect # "waitForSeal"
    /\ localJoin' = IF Defect = "promiseJoin" THEN Recorded ELSE InFlight
    /\ UNCHANGED <<vars, attempt, registered, answer, cancelAt, rival, frame>>

\* On insert conflict the loser reloads and replays Open. It can claim
\* execution but never acquires the original caller's job. Bound the
\* competing claim to Preparing and the sealed replay to Concluded.
Contend ==
    /\ \/ /\ rival = "" /\ attempt \in {"confirmed", "claimed"}
          /\ OpenReplayPreparing("request") /\ rival' = "checking"
       \/ /\ rival = "checking" /\ ClaimGrantPreparing("joined", FALSE) /\ rival' = "claimed"
       \/ /\ rival = "checking" /\ ClaimBusyPreparing("joined", FALSE) /\ rival' = "denied"
       \/ /\ rival \in {"", "checking"} /\ OpenReplayConcluded("request") /\ rival' = "inline"
    /\ UNCHANGED <<attempt, registered, answer, cancelAt, localJoin, frame>>

RegisterRival ==
    /\ rival = "claimed" /\ Defect # "waitRival" /\ registered = "" /\ registered' = "joined"
    /\ rival' = IF Defect = "promiseLoser" THEN "Recorded" ELSE "InFlight"
    /\ UNCHANGED <<vars, attempt, answer, cancelAt, localJoin, frame>>

RecoverAdmission ==
    /\ answer = Unconfirmed /\ registered = ""
    /\ \/ /\ ClaimGrantPreparing("second", FALSE) \/ ClaimTakeoverPreparing("second", TRUE)
          /\ claim_id \in {"", "first"} /\ UNCHANGED frozen
       \/ /\ SealInterruptedPreparing("second", claim_epoch) /\ frozen' = "CoordinatorInterrupted"
    /\ UNCHANGED <<handshake, fork, target, slot, writeFailed, job>>

Deliver == (cancelAt = "" \/ Defect # "abandonDelivery") /\ Acknowledge

AdmissionNext ==
    \/ ReserveCall \/ Insert \/ OwnClaim \/ Register \/ Publish \/ CancelReceiver \/ LocalJoin
    \/ Contend \/ RegisterRival \/ RecoverAdmission
    \/ /\ registered # "" /\ (Create \/ Provision \/ Discuss \/ Seal) /\ UNCHANGED handshake
    \/ /\ answer # <<>> /\ (Record \/ Deliver) /\ UNCHANGED handshake

OrdinaryNext ==
    \/ /\ CouncilNext /\ UNCHANGED extra
    \/ ProvisionOther \/ BorrowReservation
    \/ SaveScope \/ Retire \/ Unavailable \/ SaveRelease \/ LoseReleaseWrite \/ ReadBarrier

JointNext ==
    \/ /\ layout # "admission" /\ OrdinaryNext /\ UNCHANGED handshake
    \/ /\ layout = "admission" /\ AdmissionNext /\ UNCHANGED extra
JointSpec == JointInit /\ [][JointNext]_joint

ForkInvariants ==
    /\ F!reserved_capability_has_positive_max_uses /\ F!use_count_within_max_uses
    /\ F!granted_attachments_match_use_count /\ F!active_holder_is_a_granted_attachment
    /\ F!attachment_only_while_attached /\ F!attached_phase_holds_one_attachment
    /\ F!terminal_capability_is_detached /\ F!cleanup_complete_requires_detached_terminal
    /\ F!deferred_cleanup_requires_attachment /\ F!empty_record_has_no_capability_facts
    /\ F!pre_activation_record_has_no_grants /\ F!usable_capability_has_fork_activation

OtherForkInvariants ==
    /\ H!reserved_capability_has_positive_max_uses /\ H!use_count_within_max_uses
    /\ H!granted_attachments_match_use_count /\ H!active_holder_is_a_granted_attachment
    /\ H!attachment_only_while_attached /\ H!attached_phase_holds_one_attachment
    /\ H!terminal_capability_is_detached /\ H!cleanup_complete_requires_detached_terminal
    /\ H!deferred_cleanup_requires_attachment /\ H!empty_record_has_no_capability_facts
    /\ H!pre_activation_record_has_no_grants /\ H!usable_capability_has_fork_activation

LocalReplayEnabled ==
    RetiredLocalSeat /\ forkReceipt = "" /\ "seat" \in granted_attachment_ids
        => ENABLED LocalReadback

StoredBeforeDestroy == pair /\ destroyed # "" => HostSaved
ForeignReservationIntact == conflict /\ hActivation = "foreign-activation" => hPhase = "Active"
ExactHostReceipt ==
    HostSaved => /\ pair /\ scope = ExactScope /\ hPhase = "Exhausted"
                 /\ hGranted = {"host-seat"} /\ hAttachment = None /\ hActivation = "host-activation"

ExactDestroy == destroyed # "" => created # "" /\ created = destroyed
ExactRelease ==
    forkReceipt \in {"released", "revoked"} =>
        /\ forkPhase \in {"Revoked", "Exhausted"} /\ active_attachment_id = None
        /\ granted_attachment_ids = {"seat"} /\ fork_activation_id = "activation"
ClaimFenced == stale # "accepted"
SettlementHasEvidence ==
    phase = "Settled" =>
        /\ created = "minted" /\ (destroyed = created \/ Gone)
        /\ ~conflict /\ forkReceipt \in {"released", "revoked"}
        /\ (pair => HostSaved)
StableOutcome ==
    /\ exit_class = frozen
    /\ terminal.tag = "some" => frozen # "Unsealed" /\ terminal.value[1] = frozen
ExactDelivery == delivered.tag = "some" => delivered = Some(<<"original", terminal.value>>)

TruthfulPromise ==
    answer = Recorded => /\ attempt = "claimed" /\ registered = "first"
                          /\ claim_id = "first" /\ claim_epoch = 1 /\ request_fingerprint = "request"
ExactAdmission ==
    /\ answer # <<>> /\ attempt \in {"uncertain", "failed"} => answer = Unconfirmed
    /\ answer = Inline \/ rival = "inline" => frozen # "Unsealed"
    /\ registered # "" => registered = claim_id /\ claim_epoch = 1
JoinHasNoJob == localJoin \in {<<>>, InFlight} /\ rival # "Recorded"
JoinCanAnswer ==
    layout = "admission" =>
        /\ CanJoin => ENABLED LocalJoin
        /\ rival = "claimed" => ENABLED RegisterRival
CanPublish ==
    layout = "admission" /\ answer = <<>> /\
    (registered = "first" \/ attempt \in {"replayed", "failed", "uncertain"}) => ENABLED Publish
CancellationKeepsOwner ==
    layout = "admission" /\ cancelAt # "" =>
        /\ attempt = "reserved" => ENABLED Insert
        /\ attempt = "confirmed" /\ phase = "Preparing" => ENABLED OwnClaim
        /\ attempt = "claimed" /\ registered = "" => ENABLED Register
        /\ registered # "" /\ phase = "Preparing" /\ live = "" => ENABLED Create
        /\ owed /\ answer # <<>> /\ terminal = None => ENABLED Record
        /\ terminal.tag = "some" /\ delivered = None => ENABLED Deliver

Reachability ==
    /\ answer = Recorded /\ cancelAt = "" /\ phase = "Preparing" /\ live = "" => PrintT("ReachedRegisteredReply")
    /\ cancelAt = "reserved" /\ answer = Recorded /\ delivered.tag = "some" => PrintT("ReachedCancelledDelivery")
    /\ cancelAt = "claimed" /\ answer = Recorded /\ refused /\ delivered.tag = "some"
       => PrintT("ReachedCancelledClaim")
    /\ attempt = "reserved" /\ localJoin = InFlight => PrintT("ReachedReservedJoin")
    /\ attempt = "uncertain" /\ answer = Unconfirmed /\ phase = "Empty" => PrintT("ReachedAbsentInsert")
    /\ attempt = "uncertain" /\ answer = Unconfirmed /\ delivered.tag = "some" => PrintT("ReachedRecoveredInsert")
    /\ attempt = "failed" /\ answer = Unconfirmed /\ claim_epoch = 2 /\ delivered.tag = "some"
       => PrintT("ReachedRecoveredClaim")
    /\ rival = "InFlight" /\ answer = Unconfirmed /\ delivered.tag = "some" => PrintT("ReachedLoserExecutes")
    /\ rival = "denied" /\ answer = Recorded => PrintT("ReachedLoserDenied")
    /\ rival = "InFlight" /\ answer = Inline /\ delivered.tag = "some" => PrintT("ReachedSealDuringClaim")
    /\ rival = "inline" /\ answer = Recorded => PrintT("ReachedInlineReplay")
    /\ RetiredLocalSeat /\ fault = "write" /\ ~replayed /\ forkReceipt = ""
       => PrintT("ReachedRetiredLocalReplay")
    /\ stale = "fenced" /\ phase = "Settled" /\ claim_epoch = 2 /\ delivered.tag = "some"
       => PrintT("ReachedFencedRetry")
    /\ preSealRead /\ frozen = "CoordinatorInterrupted" /\ refused /\ delivered.tag = "some"
       => PrintT("ReachedBoundJob")
    /\ selected = "unproved" /\ created = "" /\ live = "replacement" /\ phase = "CleanupDebt"
       => PrintT("ReachedLostCreate")
    /\ selected = "minted" /\ live = "replacement" /\ phase = "CleanupDebt"
       => PrintT("ReachedReplacedAfterCheck")
    /\ wrongRelease /\ destroyFailed /\ destroyed = "" /\ forkReceipt = "deferred" /\ phase = "CleanupDebt"
       /\ forkPhase = "RevocationPendingAttached" => PrintT("ReachedPendingReplay")
    /\ forkPhase = "Revoked" /\ phase = "Settled" /\ cleanup_state = "Pending"
       /\ cleanup_attempts = 2 /\ wrongRelease => PrintT("ReachedReleaseAfterDebt")
    /\ writeFailed /\ destroyFailed /\ frozen = "Executed" /\ phase = "CleanupDebt"
       /\ delivered.tag = "some" /\ claim_epoch = 2 => PrintT("ReachedSealedDebt")
    /\ writeFailed /\ phase = "Settled" /\ delivered.tag = "some" /\ terminal.value[2] = 0
       /\ cleanup_state = "Complete" => PrintT("ReachedOriginalDigest")
    /\ pair /\ phase = "Settled" /\ replayed /\ fault = "reply" => PrintT("ReachedLostHostReply")
    /\ pair /\ phase = "Settled" /\ replayed /\ fault = "write" => PrintT("ReachedLostHostWrite")
    /\ pair /\ phase = "Settled" /\ HostSaved /\ writeFailed /\ destroyed = "minted"
       => PrintT("ReachedPersistedHost")
    /\ pair /\ phase = "CleanupDebt" /\ fault = "outage" /\ hPhase = "Attached"
       /\ live = "minted" /\ destroyed = "" => PrintT("ReachedUnavailableHost")
    /\ pair /\ phase = "CleanupDebt" /\ Gone /\ selected = "gone"
       /\ hPhase = "Attached" /\ forkReceipt = "released"
       => PrintT("ReachedSuccessorStillAttached")
    /\ conflict /\ phase = "CleanupDebt" /\ conflictSeen /\ hPhase = "Active"
       /\ forkReceipt = "released" /\ destroyed = "minted" => PrintT("ReachedMissingReference")
    /\ pair /\ phase = "Settled" /\ HostSaved /\ forkReceipt = "released" /\ destroyed = "minted"
       => PrintT("ReachedBothSlots")
====
