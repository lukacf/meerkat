---- MODULE peer_send_record_audit ----
\* Hand-written bounded audit of the record a session keeps of its own peer
\* sends: for each send, the peer it went to and when
\* (peer_send_addressees_a/_b, peer_send_sent_at_ms_a/_b), and the last
\* state that peer reported for it (peer_send_last_states_a/_b). The record
\* is kept in two generations of bounded size; peer_sends_recording_b says
\* which one new sends go to. When the recording generation is full, the
\* other one is emptied and takes the next send.
\*
\* The generated ci.cfg sweep sets PeerCorrelationIdValues and PeerIdValues
\* to {}, so it never records a send: the four transition families of the
\* record (PeerSendRecordedRecordingA, PeerSendRecordedRecordingB,
\* PeerSendStateObservedInA, PeerSendStateObservedInB) never fire there.
\* This audit keeps the generated MeerkatMachine model unchanged and
\* explores, for one registered session, a few correlation ids and two
\* peers, in the Idle, Attached and Running phases: every record and every
\* observation, under every generated invariant plus:
\*
\*   AuditOneGeneration (invariant): no id is on record in both
\*     generations.
\*   AuditGenerationsWellFormed (invariant): in each generation, the ids
\*     with a sent-at time are exactly the ids with an addressee, and the
\*     ids with a last state are among them.
\*   AuditGenerationBound (invariant): no generation holds more ids than
\*     the generation size.
\*   AuditStateOnlyFromAddressee (action property): an observation step for
\*     an id is taken only for the peer recorded as its addressee.
\*   AuditEndNotWalkedBack (action property): once an id on record has a
\*     last state other than Queued or Running, no step gives it Queued,
\*     Running or no state while it stays on record.
\*   AuditRecordStable (action property): while an id stays on record, no
\*     step changes its addressee or its sent-at time.
\*   AuditDroppedOnlyByRollover (action property): an id on record leaves
\*     the record only in a step that moves the recording generation, and
\*     only from the generation that becomes the recording one (the one
\*     that step empties). No other step loses a send.
\*   AuditObservationWritesItsId (action property): an observation step
\*     for an id gives that id the reported state (also when an end is
\*     already on record: the later end replaces it) and leaves every
\*     other id's last state and place on record as they were.
\*   AuditPhaseKept (action property): a record or observation step leaves
\*     the lifecycle phase as it was.
\*
\* The machine orders ends only: Queued after Running is taken (a state
\* that is not an end is accepted whenever the last state is absent, Queued
\* or Running), and this audit neither forbids nor requires an order among
\* the two; AuditWitnessQueuedAfterRunning shows it is taken.
\*
\* New ids are recorded in a fixed order, because the model does not order
\* correlation ids: any order of five opaque ids reaches the same records.
\* An id recorded before may be recorded again; that step is refused while
\* the id is on record and taken once a rollover has dropped it.
\*
\* The scene's run is started by one arm, StartConversationRunAttached,
\* after EnsureSessionWithExecutorIdle. The other start arms (from
\* Initializing, from Idle with a binding, a start while Running) are not
\* driven: the Running forms of the four families are fired after that one
\* start only.
\*
\* AuditWitness* operators are reachability goals the runner checks as
\* expected violations, so the properties are not vacuous. The runner's
\* --mutants mode also checks that seeded model defects are refused.
\*
\* The generation size in the generated model is 256. The runner's
\* "generations" run uses a derived copy of the model in which that number
\* is 2 (the two recording families name it only in the comparison
\* `256 > Cardinality(DOMAIN ...)`, which the runner asserts by count), so
\* the second generation and both rollovers are reached by real steps; its
\* "rules" run uses the generated model as it is.
\*
\* What is fired and what is not: the Idle, Attached and Running forms of
\* the four families are fired (12 of 20 transitions). The Retired and
\* Stopped forms (8) are not fired: each family is one per-phase
\* transition, and those forms equal the fired ones but for the phase they
\* require and keep. That equality pins their guards and updates; it does
\* not show how an invariant that names a phase behaves when they fire.
\*
\* The TLC configs are DERIVED from the generated ci.cfg on every run by
\* peer_send_record_audit.sh. Run a deeper bound by hand with:
\*   specs/machines/meerkat_machine/peer_send_record_audit.sh 12
EXTENDS model

CONSTANTS
    AuditMaxSteps,        \* bound on model_step_count
    AuditCorrCount,       \* how many ids the run may record, in order
    AuditGenerationSize,  \* the generation size of the model the run uses
    AuditStates,          \* the states an observation may report
    AuditSentAts          \* the sent-at times a record may carry

VARIABLES
    audit_next,       \* index of the next id never recorded yet
    audit_walk,       \* progress of the first id through Queued, Running, Finished
    audit_last,       \* the last record or observation transition fired
    audit_rollovers,  \* how often a record moved the recording generation
    audit_first_left  \* the first id was on record and a step dropped it

auditVars == <<audit_next, audit_walk, audit_last, audit_rollovers, audit_first_left>>

AuditSession == "sessionid_1"
AuditRun == "runid_1"
AuditPeers == {"peer_1", "peer_2"}
AuditCorrSeq == <<"corr_1", "corr_2", "corr_3", "corr_4", "corr_5">>
AuditCorrs == {AuditCorrSeq[i] : i \in 1..AuditCorrCount}
AuditFirst == AuditCorrSeq[1]
AuditPrefixLength == 2

AuditPrefix ==
    \/ model_step_count = 0 /\ Initialize
       /\ UNCHANGED auditVars
    \/ model_step_count = 1 /\ RegisterSessionIdle(AuditSession, None, {})
       /\ UNCHANGED auditVars

\* The record of an id, read across both generations.
OnRecordA(c) == c \in DOMAIN peer_send_addressees_a
OnRecordB(c) == c \in DOMAIN peer_send_addressees_b
OnRecord(c) == OnRecordA(c) \/ OnRecordB(c)
RecordedAddressee(c) ==
    IF OnRecordA(c) THEN peer_send_addressees_a[c]
    ELSE IF OnRecordB(c) THEN peer_send_addressees_b[c]
    ELSE "no addressee"
RecordedSentAt(c) ==
    IF c \in DOMAIN peer_send_sent_at_ms_a THEN peer_send_sent_at_ms_a[c]
    ELSE IF c \in DOMAIN peer_send_sent_at_ms_b THEN peer_send_sent_at_ms_b[c]
    ELSE "no sent-at"
LastState(c) ==
    IF OnRecordA(c)
        THEN (IF c \in DOMAIN peer_send_last_states_a
                  THEN peer_send_last_states_a[c] ELSE "no state")
    ELSE IF OnRecordB(c)
        THEN (IF c \in DOMAIN peer_send_last_states_b
                  THEN peer_send_last_states_b[c] ELSE "no state")
    ELSE "no state"

\* The four families, in the three phases this audit fires. Each disjunct
\* also names itself in audit_last.
RecordedIn(c, p, t) ==
    \/ PeerSendRecordedRecordingAIdle(c, p, t) /\ audit_last' = "RecordedAIdle"
    \/ PeerSendRecordedRecordingAAttached(c, p, t) /\ audit_last' = "RecordedAAttached"
    \/ PeerSendRecordedRecordingARunning(c, p, t) /\ audit_last' = "RecordedARunning"
    \/ PeerSendRecordedRecordingBIdle(c, p, t) /\ audit_last' = "RecordedBIdle"
    \/ PeerSendRecordedRecordingBAttached(c, p, t) /\ audit_last' = "RecordedBAttached"
    \/ PeerSendRecordedRecordingBRunning(c, p, t) /\ audit_last' = "RecordedBRunning"

ObservedIn(c, p, s) ==
    \/ PeerSendStateObservedInAIdle(c, p, s) /\ audit_last' = "ObservedAIdle"
    \/ PeerSendStateObservedInAAttached(c, p, s) /\ audit_last' = "ObservedAAttached"
    \/ PeerSendStateObservedInARunning(c, p, s) /\ audit_last' = "ObservedARunning"
    \/ PeerSendStateObservedInBIdle(c, p, s) /\ audit_last' = "ObservedBIdle"
    \/ PeerSendStateObservedInBAttached(c, p, s) /\ audit_last' = "ObservedBAttached"
    \/ PeerSendStateObservedInBRunning(c, p, s) /\ audit_last' = "ObservedBRunning"

\* The same steps without the bookkeeping, for ENABLED and for the
\* properties.
Recorded(c, p, t) ==
    \/ PeerSendRecordedRecordingAIdle(c, p, t)
    \/ PeerSendRecordedRecordingAAttached(c, p, t)
    \/ PeerSendRecordedRecordingARunning(c, p, t)
    \/ PeerSendRecordedRecordingBIdle(c, p, t)
    \/ PeerSendRecordedRecordingBAttached(c, p, t)
    \/ PeerSendRecordedRecordingBRunning(c, p, t)

Observed(c, p, s) ==
    \/ PeerSendStateObservedInAIdle(c, p, s)
    \/ PeerSendStateObservedInAAttached(c, p, s)
    \/ PeerSendStateObservedInARunning(c, p, s)
    \/ PeerSendStateObservedInBIdle(c, p, s)
    \/ PeerSendStateObservedInBAttached(c, p, s)
    \/ PeerSendStateObservedInBRunning(c, p, s)

RolloverCount ==
    /\ audit_rollovers' =
        IF peer_sends_recording_b' # peer_sends_recording_b
            THEN audit_rollovers + 1 ELSE audit_rollovers
    /\ audit_first_left' =
        (audit_first_left \/ (OnRecord(AuditFirst) /\ ~OnRecord(AuditFirst)'))

\* The first id's walk through Queued, Running and Finished, in that order.
WalkAfter(c, s) ==
    IF c # AuditFirst THEN audit_walk
    ELSE IF audit_walk = 0 /\ s = "Queued" THEN 1
    ELSE IF audit_walk = 1 /\ s = "Running" THEN 2
    ELSE IF audit_walk = 2 /\ s = "Finished" THEN 3
    ELSE audit_walk

AuditBody ==
    \* The scene: an executor attaches, and a run starts.
    \/ EnsureSessionWithExecutorIdle(AuditSession) /\ UNCHANGED auditVars
    \/ StartConversationRunAttached(AuditRun, "ConversationTurn", "conversation", FALSE, FALSE, 0)
       /\ UNCHANGED auditVars
    \* A send of the next id never recorded yet.
    \/ /\ audit_next <= AuditCorrCount
       /\ \E p \in AuditPeers, t \in AuditSentAts : RecordedIn(AuditCorrSeq[audit_next], p, t)
       /\ audit_next' = audit_next + 1
       /\ RolloverCount
       /\ UNCHANGED audit_walk
    \* A send under an id that was recorded before: refused while the id is
    \* on record, taken again once a rollover has dropped it.
    \/ /\ \E i \in 1..(audit_next - 1), p \in AuditPeers, t \in AuditSentAts :
            RecordedIn(AuditCorrSeq[i], p, t)
       /\ RolloverCount
       /\ UNCHANGED <<audit_next, audit_walk>>
    \* A peer reports a state for an id.
    \/ \E c \in AuditCorrs, p \in AuditPeers, s \in AuditStates :
        /\ ObservedIn(c, p, s)
        /\ audit_walk' = WalkAfter(c, s)
        /\ UNCHANGED <<audit_next, audit_rollovers, audit_first_left>>

AuditNext ==
    \/ AuditPrefix
    \/ (model_step_count >= AuditPrefixLength /\ AuditBody)

AuditInit ==
    /\ Init
    /\ audit_next = 1
    /\ audit_walk = 0
    /\ audit_last = "none"
    /\ audit_rollovers = 0
    /\ audit_first_left = FALSE

AuditSpec == AuditInit /\ [][AuditNext]_<<vars, auditVars>>

AuditStateConstraint == model_step_count <= AuditMaxSteps

AuditOneGeneration ==
    \A c \in AuditCorrs : ~(OnRecordA(c) /\ OnRecordB(c))

AuditGenerationsWellFormed ==
    /\ DOMAIN peer_send_sent_at_ms_a = DOMAIN peer_send_addressees_a
    /\ DOMAIN peer_send_sent_at_ms_b = DOMAIN peer_send_addressees_b
    /\ DOMAIN peer_send_last_states_a \subseteq DOMAIN peer_send_addressees_a
    /\ DOMAIN peer_send_last_states_b \subseteq DOMAIN peer_send_addressees_b

AuditGenerationBound ==
    /\ Cardinality(DOMAIN peer_send_addressees_a) <= AuditGenerationSize
    /\ Cardinality(DOMAIN peer_send_addressees_b) <= AuditGenerationSize

AuditStateOnlyFromAddressee ==
    [][\A c \in AuditCorrs, p \in AuditPeers :
         (\E s \in AuditStates : Observed(c, p, s))
             => (OnRecord(c) /\ RecordedAddressee(c) = p)]_<<vars, auditVars>>

AuditEnded(s) == s \notin {"no state", "Queued", "Running"}

AuditEndNotWalkedBack ==
    [][\A c \in AuditCorrs :
         (OnRecord(c) /\ AuditEnded(LastState(c)) /\ OnRecord(c)')
             => AuditEnded(LastState(c)')]_<<vars, auditVars>>

AuditRecordStable ==
    [][\A c \in AuditCorrs :
         (OnRecord(c) /\ OnRecord(c)')
             => /\ RecordedAddressee(c)' = RecordedAddressee(c)
                /\ RecordedSentAt(c)' = RecordedSentAt(c)]_<<vars, auditVars>>

\* A step that moves the recording generation empties the generation that
\* becomes the recording one. No other step drops an id, and that step
\* drops none from the generation it leaves.
AuditDroppedOnlyByRollover ==
    [][\A c \in AuditCorrs :
         (OnRecord(c) /\ ~OnRecord(c)')
             => /\ peer_sends_recording_b' # peer_sends_recording_b
                /\ IF peer_sends_recording_b' THEN OnRecordB(c) ELSE OnRecordA(c)]_<<vars, auditVars>>

AuditObservationWritesItsId ==
    [][\A c \in AuditCorrs, p \in AuditPeers, s \in AuditStates :
         Observed(c, p, s)
             => /\ LastState(c)' = s
                /\ \A d \in AuditCorrs \ {c} :
                     /\ LastState(d)' = LastState(d)
                     /\ OnRecordA(d)' = OnRecordA(d)
                     /\ OnRecordB(d)' = OnRecordB(d)]_<<vars, auditVars>>

AuditPhaseKept ==
    [][((\E c \in AuditCorrs, p \in AuditPeers, t \in AuditSentAts : Recorded(c, p, t))
        \/ (\E c \in AuditCorrs, p \in AuditPeers, s \in AuditStates : Observed(c, p, s)))
           => phase' = phase]_<<vars, auditVars>>

\* Reachability goals, each checked as an expected violation of its negation.
\* The first id went Queued, Running, Finished from its addressee; now a
\* Queued for it is refused and another end is still taken.
AuditWitnessEndKept ==
    /\ audit_walk = 3
    /\ OnRecord(AuditFirst) /\ LastState(AuditFirst) = "Finished"
    /\ ~ENABLED Observed(AuditFirst, RecordedAddressee(AuditFirst), "Queued")
    /\ ENABLED Observed(AuditFirst, RecordedAddressee(AuditFirst), "RunFailed")
\* After that walk another end was reported and is the state on record: a
\* later end replaces an earlier one.
AuditWitnessEndReplaced ==
    audit_walk = 3 /\ OnRecord(AuditFirst) /\ LastState(AuditFirst) = "RunFailed"
\* Queued is taken after Running: the machine orders ends only.
AuditWitnessQueuedAfterRunning ==
    /\ OnRecord(AuditFirst) /\ LastState(AuditFirst) = "Running"
    /\ ENABLED Observed(AuditFirst, RecordedAddressee(AuditFirst), "Queued")
\* An id is on record and no state for it is taken from the other peer.
AuditWitnessOtherPeerRefused ==
    /\ OnRecord(AuditFirst)
    /\ \A p \in AuditPeers \ {RecordedAddressee(AuditFirst)}, s \in AuditStates :
         ~ENABLED Observed(AuditFirst, p, s)
    /\ \E s \in AuditStates : ENABLED Observed(AuditFirst, RecordedAddressee(AuditFirst), s)
\* An id is on record and a second record of it is refused.
AuditWitnessSecondRecordRefused ==
    /\ OnRecord(AuditFirst)
    /\ \A p \in AuditPeers, t \in AuditSentAts : ~ENABLED Recorded(AuditFirst, p, t)
\* The recording generation moved from A to B and back to A.
AuditWitnessBothRollovers == audit_rollovers >= 2 /\ ~peer_sends_recording_b
\* A step dropped the first id from the record (audit_first_left is set by
\* the step that drops it), and it is on record again.
AuditWitnessRecordedAgain == audit_first_left /\ OnRecord(AuditFirst)
\* Each fired transition, by name.
AuditWitnessFired(name) == audit_last = name

NotAuditWitnessEndKept == ~AuditWitnessEndKept
NotAuditWitnessEndReplaced == ~AuditWitnessEndReplaced
NotAuditWitnessQueuedAfterRunning == ~AuditWitnessQueuedAfterRunning
NotAuditWitnessOtherPeerRefused == ~AuditWitnessOtherPeerRefused
NotAuditWitnessSecondRecordRefused == ~AuditWitnessSecondRecordRefused
NotAuditWitnessBothRollovers == ~AuditWitnessBothRollovers
NotAuditWitnessRecordedAgain == ~AuditWitnessRecordedAgain
NotAuditWitnessRecordedAIdle == ~AuditWitnessFired("RecordedAIdle")
NotAuditWitnessRecordedAAttached == ~AuditWitnessFired("RecordedAAttached")
NotAuditWitnessRecordedARunning == ~AuditWitnessFired("RecordedARunning")
NotAuditWitnessRecordedBIdle == ~AuditWitnessFired("RecordedBIdle")
NotAuditWitnessRecordedBAttached == ~AuditWitnessFired("RecordedBAttached")
NotAuditWitnessRecordedBRunning == ~AuditWitnessFired("RecordedBRunning")
NotAuditWitnessObservedAIdle == ~AuditWitnessFired("ObservedAIdle")
NotAuditWitnessObservedAAttached == ~AuditWitnessFired("ObservedAAttached")
NotAuditWitnessObservedARunning == ~AuditWitnessFired("ObservedARunning")
NotAuditWitnessObservedBIdle == ~AuditWitnessFired("ObservedBIdle")
NotAuditWitnessObservedBAttached == ~AuditWitnessFired("ObservedBAttached")
NotAuditWitnessObservedBRunning == ~AuditWitnessFired("ObservedBRunning")
====
