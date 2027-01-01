---- MODULE recovery_joint ----
\* One physical session, two runs A and B and two equal prompts with
\* distinct input ids. A row's content never identifies its contributor.
\* Either row can be the one in the agreeing cursor. SessionDocument owns
\* classification and archive. MeerkatMachine judges the raw observations,
\* row plan, review and authorization. The store below models the atomic
\* boundary, version checks and a durable receipt, separately from reply.
\* TLA actions omit effect payloads, so the census uses the same generated
\* tail_row_action and tail_input_evidence operators as those payloads.
\* One competing version (including a receipt for A at sequence 1),
\* one independently published receipt for B, one receipt reread and
\* one lost response/restart. No fairness or unbounded progress claim.
EXTENDS RecoveryFixture
CONSTANT Defect
VARIABLES stage, shape, purpose, owned, physical, observed, observedClass,
          generation, observedVersion, review, otherReceipt, probe,
          boundary, lost, writes, confirmation

Sid == "sessionid_1"
RunA == "runid_1"
RunB == "runid_2"
Ids == {"first", "second"}
Other == CHOOSE i \in Ids : i # owned
Inputs == [i \in Ids |-> "same prompt"]
Cursor == shape # "completed"
CursorIds == IF Cursor THEN {owned} ELSE {}
\* The store supplies the bounded prefix comparison for A. Only a
\* verified prefix or matching receipt contributes input identities.
\* A matching receipt on its own cannot prove an exact recovery commit.
PriorEvents == {"PrecedesCandidate","MatchesCandidate","DivergesFromCandidate"}
Prior == IF observedVersion \in PriorEvents THEN observedVersion ELSE "NoPriorCommit"
LastSeq == IF Prior = "NoPriorCommit" THEN 0 ELSE 1
Covered == Prior \in {"MatchesCandidate","DivergesFromCandidate"}
ReceiptIds == IF Prior \in {"PrecedesCandidate","MatchesCandidate"} THEN {owned} ELSE {}
Open == shape = "open"
Stop == IF shape = "completed" THEN "EndTurn" ELSE "ToolUse"
Candidate == IF observedVersion = "head" THEN "replacement" ELSE "original"
Token == IF observedVersion = "rows" THEN "new-set" ELSE "set"
Revision == IF observedVersion = "rows" THEN 2 ELSE 1
Digests == [i \in Ids |-> ToString(<<Token,i>>)]
Phases == [i \in Ids |-> "Staged"]
\* The original id can have been staged again under B. The other prompt
\* belongs to B only when there really is an unrelated, redeliverable row.
Runs == [i \in IF Open THEN {owned} ELSE Ids |->
           IF Open \/ (shape = "completed" /\ i = owned) THEN RunA ELSE RunB]
Binding(i) == IF i \in DOMAIN Runs THEN Some(Runs[i]) ELSE None
NoMap == [i \in {} |-> None]
\* An independently delivered empty answer for A is never a proof for B.
Inspected == IF probe = "foreign" THEN RunA ELSE RunB
ProbeMap == IF probe = "pending" THEN NoMap
            ELSE [r \in {IF Defect = "miskey" THEN RunB ELSE Inspected} |->
                   probe \in {"empty","foreign","swapped"}]
RowAction(i, strict) ==
    tail_row_action(strict,RunA,Phases[i],Binding(i),Cursor,i \in CursorIds,
                    FALSE,FALSE,i \in ReceiptIds,TRUE,
                    IF i \in DOMAIN Runs /\ Runs[i] \in DOMAIN ProbeMap
                    THEN Some(ProbeMap[Runs[i]]) ELSE None)
Actions(strict) == [i \in Ids |-> RowAction(i,strict)]
\* Negative requests carry otherwise legal actions, with either the
\* other run's proof or the two inputs interchanged. Ask the generated
\* manifest checker even on these requests.
Submitted ==
    CASE probe = "foreign" -> [Actions(TRUE) EXCEPT ![Other] = "Requeue"]
      [] probe = "swapped" -> [Actions(TRUE) EXCEPT ![Other] = "Consume", ![owned] = "Requeue"]
      [] OTHER -> Actions(TRUE)
Evidence == tail_input_evidence(Some(Revision),Some(Token),Actions(FALSE))
ReviewToken == ToString(<<Candidate,observedVersion,owned,observed,Prior,LastSeq,ReceiptIds,
                         Revision,Digests,Submitted,ProbeMap>>)
Reviewed == IF Defect = "substituteReview" /\ review # None
            THEN Some(ReviewToken) ELSE review
profile == <<shape,purpose,owned,physical>>
drive == <<observed,observedClass,observedVersion,review,probe>>
ledger == <<generation,otherReceipt,boundary,lost,writes,confirmation>>
joint == <<vars,document,stage,profile,drive,ledger>>
NoResult == [kind |-> "none", target |-> "", candidate |-> "", class |-> "", run |-> "", versions |-> FALSE, late |-> FALSE,
             contributors |-> {}, requeued |-> {}, seq |-> 0]
IdleRow == [state |-> "Idle", current |-> "NoRun", lease |-> "none"]

\* The lifecycle target remains Stopped or Retired when that is the
\* persisted phase. A missing row is installed as Idle by the commit.
Target == IF physical.state = "MissingRow" THEN "Idle" ELSE physical.state
ReadRow == IF writes = 0 THEN physical ELSE [physical EXCEPT !.state = Target]

JointInit ==
    /\ Init /\ D!Init
    /\ stage = "boot" /\ generation = "original"
    /\ shape \in {"interrupted","completed","open"}
    /\ owned \in Ids
    /\ purpose \in IF shape = "interrupted" THEN {"ordinary","operator","archive"}
                    ELSE IF Open THEN {"ordinary","writer","archive","operatorProbe"} ELSE {"ordinary","archive"}
    /\ physical \in IF purpose # "archive" THEN {IdleRow}
                    ELSE [state : {"MissingRow","Idle","Retired","Stopped","Running"},
                          current : {"NoRun","CandidateRun","OtherRun"},
                          lease : {"mine","absent","other","none"}]
    /\ observed = IdleRow /\ observedClass = "" /\ observedVersion = "original"
    /\ review = None /\ probe = "pending" /\ otherReceipt = FALSE
    /\ boundary = NoResult /\ lost = FALSE /\ writes = 0 /\ confirmation = None

\* Recovery starts with a fresh authority, without a runtime entry.
\* Document recovery and run registration can occur in either order.
Boot ==
    /\ stage = "boot"
    /\ \/ /\ Initialize /\ UNCHANGED document
       \/ /\ RegisterSessionIdle(Sid,None,{}) /\ UNCHANGED document
       \/ /\ Sid \notin DOMAIN session_lifecycle_terminal
          /\ D!RecoverSessionLifecycleTerminal(Sid,"Active") /\ UNCHANGED vars
    /\ UNCHANGED <<stage,profile,drive,ledger>>

Start ==
    /\ stage = "boot" /\ session_id = Some(Sid)
    /\ Sid \in DOMAIN session_lifecycle_terminal
    /\ stage' = "observe"
    /\ UNCHANGED <<vars,document,profile,drive,ledger>>

ReadDocument ==
    /\ stage = "observe"
    /\ LET c == IF generation = "head" THEN "replacement" ELSE "original"
           k == IF Cursor THEN "Agrees" ELSE "Absent"
       IN \/ /\ D!ClassifyDurableTailRepairable(Sid,c,"VerifiedStrictDescendant",
                     "SingleRunId",Stop,0,0,FALSE,k,Open)
             /\ observedClass' = "InterruptedRepairableCandidate"
          \/ /\ D!ClassifyDurableTailContinuable(Sid,c,"VerifiedStrictDescendant",
                     "SingleRunId",Stop,0,0,FALSE,k,Open)
             /\ observedClass' = "ContinuableCandidate"
          \/ /\ D!ClassifyDurableTailCompleted(Sid,c,"VerifiedStrictDescendant",
                     "SingleRunId",Stop,0,0,FALSE,k,Open)
             /\ observedClass' = "CompletedCandidate"
    /\ observedVersion' = generation
    /\ observed' = IF Defect = "forceRetired" /\ purpose = "archive"
                   THEN [ReadRow EXCEPT !.state = "Retired"] ELSE ReadRow
    /\ stage' = IF writes = 0 THEN "census" ELSE "lookup"
    /\ probe' = "pending"
    /\ UNCHANGED <<vars,profile,ledger,review>>

Census ==
    /\ stage = "census"
    /\ RouteOperatorTailRepairIdle(Candidate,RunA,observedClass,Digests,
          Phases,Runs,Ids,Cursor,CursorIds,FALSE,{},ReceiptIds,
          Actions(FALSE),Some(Revision),Some(Token),NoMap)
    /\ stage' = IF purpose = "operator" THEN "probe" ELSE "authorize"
    /\ UNCHANGED <<document,profile,drive,ledger>>

\* Delivery of the other-run receipt can precede or follow its read,
\* the preview, fresh authorization or the actual store CAS.
Publish ==
    /\ purpose = "operator" /\ ~otherReceipt /\ stage \notin {"done","verified"}
    /\ otherReceipt' = TRUE
    /\ UNCHANGED <<vars,document,profile,drive,stage,generation,boundary,lost,writes,confirmation>>

Move ==
    /\ generation = "original" /\ writes = 0
    /\ stage \in {"observe","census","probe","authorize","prepared"}
    /\ generation' \in PriorEvents \cup
          (IF purpose = "archive" THEN {"head","rows","runtime","lease"}
           ELSE {"head","rows","runtime"})
    /\ UNCHANGED <<vars,document,profile,drive,stage,otherReceipt,boundary,lost,writes,confirmation>>

Probe ==
    /\ stage = "probe"
    /\ RowAction(Other,TRUE) = "InspectReceipts"
    /\ ClassifyOperatorTailRowIdle(Candidate,RunA,Other,Digests[Other],
             Phases[Other],Binding(Other),TRUE,Cursor,FALSE,FALSE,FALSE,
             FALSE,TRUE,None,FALSE)
    /\ probe' \in IF otherReceipt THEN {"present","unavailable","foreign"}
                  ELSE {"empty","unavailable","swapped"}
    /\ stage' = "checked"
    /\ UNCHANGED <<document,profile,observed,observedClass,observedVersion,review,ledger>>

Checked ==
    /\ stage = "checked"
    /\ ClassifyOperatorTailRowIdle(Candidate,RunA,Other,Digests[Other],
             Phases[Other],Binding(Other),TRUE,Cursor,FALSE,FALSE,FALSE,
             FALSE,TRUE,Some(Inspected),probe \in {"empty","foreign","swapped"})
    /\ stage' = "authorize"
    /\ UNCHANGED <<document,profile,drive,ledger>>

\* Both the preview and the apply are independently authorized over a
\* fresh census. A failed read supplies no proof of absence.
Repair(Arm(_,_,_,_,_,_,_,_,_,_,_,_,_,_,_,_,_,_,_,_,_,_,_)) ==
    Arm(Sid,Candidate,RunA,observedClass,observed.state,observed.current,LastSeq,
        Prior,Digests,Phases,Runs,Ids,Cursor,CursorIds,FALSE,{},
        ReceiptIds,Submitted,Some(Revision),Some(Token),ProbeMap,ReviewToken,Reviewed)

Operator ==
    /\ stage = "authorize" /\ purpose = "operator"
    /\ \/ /\ Repair(AuthorizeStrandedTailRepairPreviewIdle)
          /\ review' = Some(ReviewToken) /\ stage' = "observe"
       \/ /\ Repair(AuthorizeStrandedTailRepairIdle)
          /\ stage' = "prepared" /\ UNCHANGED review
       \/ /\ Repair(AuthorizeStrandedTailRepairRefuseIdle)
          /\ stage' = "refused" /\ UNCHANGED review
       \/ /\ Repair(AuthorizeStrandedTailRepairHoldIdle)
          /\ stage' = "held" /\ UNCHANGED review
    /\ UNCHANGED <<document,profile,observed,observedClass,observedVersion,probe,ledger>>

Ordinary(Arm(_,_,_,_,_,_,_,_,_,_)) ==
    Arm(Sid,Candidate,RunA,observedClass,observed.state,observed.current,LastSeq,
        Prior,Evidence,IF purpose = "writer" THEN "ExclusiveWriter" ELSE "NotProven")

Recover ==
    /\ stage = "authorize" /\ purpose \in {"ordinary","writer","operatorProbe"}
    /\ \/ /\ Ordinary(AuthorizeDurableTailRecoveryRefusePriorCommitIdle)
          /\ stage' = "refused"
       \/ /\ Ordinary(AuthorizeDurableTailRecoveryHoldInputEvidenceIdle)
          /\ stage' = "held"
       \/ /\ Ordinary(AuthorizeDurableTailRecoveryContinueIdle)
          /\ stage' = IF purpose = "operatorProbe" THEN "notHeld" ELSE "continue"
       \/ /\ \/ Ordinary(AuthorizeDurableTailRecoveryCommitCompletedRetainInputsIdle)
             \/ Ordinary(AuthorizeDurableTailRecoveryRepairContinuableRetiredIdle)
             \/ Ordinary(AuthorizeDurableTailRecoveryRepairIdle)
          /\ stage' = "prepared"
    /\ UNCHANGED <<document,profile,drive,ledger>>

Lifecycle ==
    IF observed.state \in {"Running","Stopped"} THEN "NonQuiescent" ELSE observed.state
Raw == IF observed.state = "MissingRow" THEN None ELSE Some(observed.state)
Lease ==
    CASE observed.lease = "mine" -> Some(Sid)
      [] observed.lease = "other" -> Some(IF Defect = "wrongLease" THEN Sid ELSE "sessionid_2")
      [] OTHER -> None
Archive(Arm(_,_,_,_,_,_,_,_,_,_,_,_)) ==
    Arm(Sid,Candidate,RunA,observedClass,Lifecycle,observed.current,LastSeq,
        Prior,Evidence,Lease,observed.lease = "absent",Raw)

ArchiveDrive ==
    /\ stage = "authorize" /\ purpose = "archive"
    /\ \/ /\ Archive(AuthorizeArchiveTailRecoveryCommitIdle)
          /\ stage' = "prepared"
       \/ /\ Archive(AuthorizeArchiveTailRecoveryRefuseIdle)
          /\ stage' = "refused"
       \/ /\ Archive(AuthorizeArchiveTailRecoveryHoldIdle)
          /\ stage' = "held"
    /\ UNCHANGED <<document,profile,drive,ledger>>

\* The document archive follows durable recovery. A volatile grant to
\* repair the run alone never changes the document's archive state.
ArchiveDocument ==
    /\ stage \in {"reply","verified"} /\ purpose = "archive"
    /\ D!ArchiveSessionDocumentActive(Sid,TRUE,TRUE,
        CASE physical.lease = "absent" -> "Absent"
          [] physical.state = "Retired" -> "QuiescentTerminal"
          [] OTHER -> "RetirementRequired")
    /\ stage' = "archived"
    /\ UNCHANGED <<vars,profile,drive,ledger>>

\* The durable document write and the runtime retirement are separate.
\* Restart after the document write or deliver its reply. A retry reads
\* the persisted document lifecycle and a fresh runtime observation.
ArchiveReply ==
    /\ stage = "archived"
    /\ \/ /\ stage' = "done" /\ UNCHANGED <<vars,document,lost>>
       \/ /\ ~lost /\ ResetOwners /\ stage' = "reloadArchive" /\ lost' = TRUE
    /\ UNCHANGED <<profile,drive,generation,otherReceipt,boundary,writes,confirmation>>

ReloadArchive ==
    /\ stage = "reloadArchive"
    /\ D!RecoverSessionLifecycleTerminal(Sid,
            IF Defect = "reviveOnRestart" THEN "Active" ELSE "Archived")
    /\ stage' = "retryArchive"
    /\ UNCHANGED <<vars,profile,drive,ledger>>

RetryArchive ==
    /\ stage = "retryArchive"
    /\ \E runtime \in {"Absent","QuiescentTerminal","RetirementRequired"} :
        \/ /\ D!ArchiveSessionDocumentAlreadyArchived(Sid,TRUE,TRUE,runtime)
           /\ stage' = "alreadyArchived"
        \/ /\ D!ArchiveSessionDocumentCompleteRetire(Sid,TRUE,TRUE,runtime)
           /\ stage' = "retirePending"
    /\ UNCHANGED <<vars,profile,drive,ledger>>

FinalActions == Actions(purpose = "operator")
Consume == {i \in Ids : FinalActions[i] = "Consume"}
Requeue == {i \in Ids : FinalActions[i] = "Requeue"}
SameSnapshot == observedVersion = generation
Conflict == (~SameSnapshot /\ ~(Defect = "staleRows" /\ generation = "rows"))
            \/ (Requeue # {} /\ otherReceipt /\ Defect # "staleReceipts")

\* Store contract. Exact source, range, row and lifecycle CAS, the sealed
\* map of successors and the absence of receipts for each requeued run
\* are checked in one transaction. No external writer step inside it.
Commit ==
    /\ stage = "prepared" /\ boundary.kind = "none"
    /\ \/ /\ Conflict /\ stage' = "conflict" /\ UNCHANGED <<boundary,writes>>
       \/ /\ ~Conflict
          /\ writes' = writes + 1
          /\ boundary' = [kind |-> purpose, run |-> RunA, candidate |-> Candidate,
                          target |-> Target,
                          class |-> observedClass, versions |-> SameSnapshot,
                          late |-> otherReceipt, contributors |-> Consume,
                          requeued |-> IF Defect = "requeueAfterCommit" THEN {} ELSE Requeue,
                          seq |-> recovered_boundary_sequence]
          /\ stage' = "reply"
    /\ UNCHANGED <<vars,document,profile,drive,generation,otherReceipt,lost,confirmation>>

\* A crash may lose the answer, not the boundary's contributors or inputs.
\* Restart both owners from generated Init, retaining the physical result.
Restart ==
    /\ stage \in {"prepared","reply"} /\ ~lost
    /\ ResetOwners /\ stage' = "boot" /\ lost' = TRUE
    /\ observed' = IdleRow /\ observedClass' = "" /\ observedVersion' = "original"
    /\ probe' = "pending"
    /\ UNCHANGED <<profile,generation,review,otherReceipt,boundary,writes,confirmation>>

\* On restart both owners are fresh. ReadDocument has classified the
\* source again. The outcome must be tied to this source, run, target
\* and contributors even if a receipt for B arrived in the meantime.
StoredReply ==
    [run |-> boundary.run, candidate |-> boundary.candidate, class |-> boundary.class,
     ids |-> boundary.contributors, seq |-> boundary.seq, target |-> boundary.target]
Reread ==
    /\ stage = "lookup"
    /\ confirmation' \in {None, Some(StoredReply),
          Some([StoredReply EXCEPT !.run = RunB]),
          Some([StoredReply EXCEPT !.ids = {Other}]),
          Some([StoredReply EXCEPT !.seq = @ + 1]),
          Some([StoredReply EXCEPT !.candidate = "different-head"]),
          Some([StoredReply EXCEPT !.target = IF @ = "Idle" THEN "Stopped" ELSE "Idle"])}
    /\ stage' = "restored"
    /\ UNCHANGED <<vars,document,profile,drive,generation,otherReceipt,boundary,lost,writes>>

\* This is the store witness comparison, separate from the generated
\* prior-commit classifier. Unavailable or conflicting evidence cannot
\* complete a pending archive or authorize another repair.
ExactWitness ==
    /\ confirmation.tag = "some"
    /\ confirmation.value.candidate = Candidate
    /\ confirmation.value.class = observedClass
    /\ confirmation.value.run = RunA
    /\ confirmation.value.ids = {owned}
    /\ confirmation.value.seq = LastSeq + 1
    /\ confirmation.value.target = observed.state

Reobserve ==
    /\ stage = "restored"
    /\ \/ /\ ExactWitness
          /\ IF purpose = "operator"
             THEN RouteOperatorTailRepairIdle(Candidate,RunA,observedClass,
                   NoMap,NoMap,NoMap,{},FALSE,{},FALSE,{},{},NoMap,None,None,NoMap)
             ELSE UNCHANGED vars
          /\ confirmation' = IF Defect = "postCommitProbe" /\ otherReceipt
                              THEN Some([StoredReply EXCEPT !.run = RunB, !.ids = {Other}])
                              ELSE confirmation
          /\ stage' = "verified"
       \/ /\ ~ExactWitness
          /\ stage' = IF Defect = "acceptStale" /\ purpose = "archive"
                         /\ confirmation # None /\ confirmation.value.target # observed.state
                      THEN "verified" ELSE "unverified"
          /\ UNCHANGED <<vars,confirmation>>
    /\ UNCHANGED <<document,profile,drive,generation,otherReceipt,boundary,lost,writes>>

Finish ==
    /\ purpose # "archive"
    /\ stage \in {"reply","verified"}
    /\ stage' = "done"
    /\ UNCHANGED <<vars,document,profile,drive,ledger>>

JointNext ==
    \/ Boot \/ Start \/ ReadDocument \/ Census \/ Probe \/ Checked
    \/ Publish \/ Move \/ Operator \/ Recover \/ ArchiveDrive \/ ArchiveDocument
    \/ ArchiveReply \/ ReloadArchive \/ RetryArchive
    \/ Commit \/ Restart \/ Reread \/ Reobserve \/ Finish
    \/ /\ stage \in {"held","refused","continue","notHeld","done","conflict","unverified",
                     "alreadyArchived","retirePending"}
       /\ UNCHANGED joint
JointSpec == JointInit /\ [][JointNext]_joint

PhysicalObservation ==
    observedClass # "" =>
        observed = IF stage \in {"lookup","restored","verified","unverified"}
                       \/ (stage \in {"archived","done"} /\ confirmation # None)
                   THEN ReadRow ELSE physical
PriorFence ==
    Covered => writes = 0 /\ stage \notin {"prepared","continue","notHeld"}

ArchiveAuthority ==
    /\ purpose = "archive" /\ stage = "prepared" =>
        /\ physical.lease \in {"mine","absent"}
        /\ physical.current = "NoRun"
        /\ physical.state # "Running"
        /\ (physical.state = "Stopped" => physical.lease = "mine")
    /\ Sid \in DOMAIN session_lifecycle_terminal =>
        (session_lifecycle_terminal[Sid] = "Archived") =
            (purpose = "archive" /\ stage \in {"archived","done","retryArchive",
                                               "alreadyArchived","retirePending"})
ExactReview ==
    (stage = "prepared" /\ purpose = "operator") => review = Some(ReviewToken)
RetainsCommitted ==
    /\ stage = "verified" \/ (stage = "done" /\ confirmation # None) =>
        /\ writes = 1 /\ lost
        /\ confirmation = Some(StoredReply)
        /\ observed.state = boundary.target
    /\ stage = "unverified" =>
        /\ writes = 1 /\ lost
        /\ session_lifecycle_terminal[Sid] = "Active"
ProofIdentity ==
    (purpose = "operator" /\ probe \in {"foreign","swapped"}) =>
        stage \notin {"prepared","observe"}
ReceiptFence ==
    /\ (stage = "prepared" /\ purpose = "operator") => probe = "empty"
    /\ boundary.kind = "operator" => ~boundary.late
CurrentVersions == writes # 0 => boundary.versions
OneBoundary ==
    /\ writes \in {0,1}
    /\ (boundary.kind # "none") =>
        /\ writes = 1 /\ boundary.run = RunA
        /\ boundary.seq = (IF generation = "PrecedesCandidate" THEN 2 ELSE 1)
        /\ boundary.contributors = {owned}
        /\ boundary.requeued = IF purpose = "operator" THEN {Other} ELSE {}
        /\ (shape = "interrupted" => purpose = "operator")
    /\ stage = "prepared" =>
        /\ turn_terminal_run_id = Some(RunA)
        /\ recovered_boundary_sequence = LastSeq + 1
        /\ Inputs[owned] = Inputs[Other]
    /\ stage = "continue" => purpose = "ordinary" /\ Open
    /\ purpose = "operatorProbe" => writes = 0 /\ stage # "prepared"

Reachability ==
    /\ stage = "retirePending" /\ physical.state = "Stopped" /\ lost /\ writes = 1
         => PrintT("ReachedCompleteRetire")
    /\ stage = "alreadyArchived" /\ physical.state = "Retired" /\ lost /\ writes = 1
         => PrintT("ReachedAlreadyArchived")
    /\ stage = "verified" /\ purpose = "ordinary" /\ boundary.seq = 2
         => PrintT("ReachedOrdinaryReplay")
    /\ stage = "verified" /\ purpose = "operator" /\ boundary.seq = 2
         => PrintT("ReachedOperatorReplay")
    /\ purpose = "archive" /\ Open /\ stage = "refused" /\ Covered
          /\ physical.current = "NoRun" /\ physical.lease = "mine"
          /\ physical.state # "Running" =>
          PrintT("Reached" \o Prior \o physical.state)
    /\ purpose = "archive" /\ Open /\ stage = "done" /\ confirmation # None
          /\ boundary.seq = 2 => PrintT("ReachedPrefixReplay" \o physical.state)
    /\ purpose = "archive" /\ shape = "completed" /\ stage = "verified"
          /\ physical.state = "Stopped" => PrintT("ReachedCompletedStopped")
    /\ purpose = "archive" /\ shape = "interrupted" /\ stage = "held"
          /\ physical.state = "Retired" => PrintT("ReachedInterruptedRetired")
    /\ purpose = "archive" /\ stage = "refused" /\ physical.current = "CandidateRun"
          /\ physical.lease = "mine" /\ physical.state = "Idle" /\ ~Covered
          => PrintT("ReachedCandidateRun")
    /\ stage = "refused" /\ purpose = "ordinary" /\ Covered =>
          PrintT("ReachedOrdinary" \o Prior)
    /\ stage = "refused" /\ purpose = "operator" /\ Covered /\ review # None =>
          PrintT("ReachedOperator" \o Prior)
    /\ stage = "refused" /\ purpose = "archive" /\ lost /\ Covered
          /\ physical.lease = "mine" /\ physical.state = "Idle"
          => PrintT("ReachedAfterCrash" \o Prior)
    /\ stage = "conflict" /\ generation \in PriorEvents /\ ~SameSnapshot /\ ~otherReceipt
          => PrintT("ReachedReceiptRace")
    /\ stage = "unverified" /\ purpose = "archive" =>
        IF confirmation = None THEN PrintT("ReachedNoWitness")
        ELSE CASE confirmation.value.seq # boundary.seq -> PrintT("ReachedWrongSequence")
               [] confirmation.value.ids # boundary.contributors -> PrintT("ReachedWrongIds")
               [] confirmation.value.run # boundary.run -> PrintT("ReachedWrongReceipt")
               [] confirmation.value.target # boundary.target -> PrintT("ReachedWrongTarget")
               [] confirmation.value.candidate # boundary.candidate -> PrintT("ReachedWrongHead")
               [] OTHER -> FALSE
    /\ stage = "verified" /\ purpose = "operator" /\ otherReceipt /\ ~boundary.late /\ writes = 1
         => PrintT("ReachedLaterReceipt")
    /\ stage = "held" /\ probe = "foreign" /\ otherReceipt
         => PrintT("ReachedWrongRun")
    /\ stage = "held" /\ probe = "swapped" => PrintT("ReachedSwapped")
    /\ stage = "done" /\ purpose = "archive" /\ physical.state = "Stopped" /\ lost
         => PrintT("ReachedStopped")
    /\ stage = "done" /\ purpose = "archive" /\ physical.lease = "absent"
          /\ physical.state = "MissingRow" => PrintT("ReachedAbsent")
    /\ stage = "held" /\ purpose = "archive" /\ shape = "interrupted"
         => PrintT("ReachedArchiveHeld")
    /\ stage = "refused" /\ purpose = "archive" /\ physical.lease = "other"
          /\ physical.current = "NoRun" /\ physical.state = "Idle" => PrintT("ReachedForeignLease")
    /\ stage = "refused" /\ physical.current = "OtherRun" /\ physical.lease = "mine"
          /\ physical.state = "Idle" => PrintT("ReachedOtherRun")
    /\ stage = "conflict" /\ generation = "lease" => PrintT("ReachedLeaseChange")
    /\ stage = "done" /\ purpose = "writer" /\ Open => PrintT("ReachedWriter")
    /\ stage = "done" /\ purpose = "archive" /\ physical.state = "Idle" /\ Open
         => PrintT("ReachedArchiveIdle")
    /\ stage = "done" /\ purpose = "archive" /\ physical.state = "Retired"
         => PrintT("ReachedArchiveRetired")
    /\ stage = "refused" /\ physical.state = "Stopped" /\ physical.lease = "absent"
          /\ physical.current = "NoRun" => PrintT("ReachedStoppedWithoutLease")
    /\ stage = "observe" /\ review # None => PrintT("ReachedPreview")
    /\ stage = "done" /\ boundary.kind = "operator" => PrintT("ReachedRepaired")
    /\ stage = "held" /\ purpose = "ordinary" => PrintT("ReachedHeld")
    /\ stage = "held" /\ probe = "present" => PrintT("ReachedReceipted")
    /\ stage = "held" /\ probe = "unavailable" => PrintT("ReachedUnavailable")
    /\ stage = "refused" /\ review # None /\ review # Some(ReviewToken)
         => PrintT("ReachedStaleReview")
    /\ stage = "conflict" /\ otherReceipt /\ SameSnapshot /\ probe = "empty"
         => PrintT("ReachedLateReceipt")
    /\ stage = "conflict" /\ generation = "rows" /\ ~SameSnapshot
         => PrintT("ReachedStaleRows")
    /\ stage = "restored" /\ lost /\ boundary.kind = "operator"
         => PrintT("ReachedLostReply")
    /\ stage = "prepared" /\ lost /\ purpose = "operator" => PrintT("ReachedRestarted")
    /\ stage = "continue" => PrintT("ReachedContinue")
    /\ stage = "notHeld" /\ Open => PrintT("ReachedNotHeld")
    /\ stage = "refused" /\ review # None /\ observedVersion = "head"
        /\ review # Some(ReviewToken) => PrintT("ReachedReplacedCandidate")
    /\ stage = "conflict" /\ generation = "runtime" /\ purpose = "archive"
         => PrintT("ReachedStaleRuntime")
    /\ stage = "done" /\ shape = "completed" => PrintT("ReachedCompleted")
====
