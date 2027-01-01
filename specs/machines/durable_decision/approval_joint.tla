---- MODULE approval_joint ----
\* Bounded approval-backed child issuance, joining the generated grant model
\* (vars) and decision model (decision). The runner imports the grant audit's
\* value constructors. The controller is a real plain child of a different
\* parent. The approved child has the rule-bearing parent. Their records,
\* revocations and the decision survive a crash. The branch abstracts one
\* keyed host resource, the worker is volatile.
\*
\* One human decision, one attempt, one crash, one withheld receipt. Clock
\* 1..3, child window and decision deadline end at 2. One fixed authority,
\* generation and lineage. Assume atomic journal writes, fenced recovery
\* reads and valid derivation of the two child restrictions. The other
\* issuer models a competing store at the same decision-derived child ID.
\* No identity churn, admission or running branch work, notification sink,
\* journal replay algorithm or liveness claim. Cleanup of executed work is
\* explored after its window ends.
EXTENDS ApprovalFixture
CONSTANT Defect
VARIABLES clock, worker, branch, cut, pending
host == <<clock, worker, branch, cut, pending>>
joint == <<vars, decision, host>>

ControlParent == "control-parent"
Controller == "controller"
Child == "c1"
Presented == AuditOtherDigest
\* Two different decisions may present exactly the same subject. The
\* digests represent the complete sealed evidence for this and another
\* consent. Neither is the digest of the displayed subject.
Consent == "consent_a"
OtherConsent == "consent_b"
ControlInput == AuditIssueOf(Controller, None, AuditRestrictions(0, 4), AuditDigest)
ControlRecord == [AuditChild(ControlInput) EXCEPT !.parent = Some(ControlParent)]
ControllerLive == Controller \in DOMAIN records /\ Controller \notin revoked
HasChild == Child \in DOMAIN records
HeldApproval == [AuditValidApproval EXCEPT
    !.decision_id = decision_id, !.approver_id = approver_id,
    !.request_digest = request_digest, !.consent_digest = Some(Consent)]
OwnController ==
    /\ Controller \in DOMAIN records
    /\ records[Controller].parent = Some(ControlParent)
    /\ records[Controller].grantee = AuditBranch /\ records[Controller].approval = None
BoundChild ==
    /\ HasChild
    /\ records[Child].parent = Some(AuditParentId)
    /\ records[Child].issuer = AuditOwner /\ records[Child].grantee = AuditBranch
    /\ records[Child].approval = Some(HeldApproval)
Legacy == HasChild /\ records[Child].approval.tag = "some"
          /\ records[Child].approval.value.consent_digest = None

JointInit ==
    /\ Init /\ D!Init
    /\ clock = 1 /\ worker = "scan" /\ branch = FALSE /\ cut = "none" /\ pending = "none"

Bootstrap ==
    /\ \/ Configure(AuditRoot, AuditNamespace, AuditGeneration, AuditIncarnation)
       \/ IssueRoot(AuditRoot, AuditParent(Some(AuditRule("Refused"))))
       \/ /\ AuditParentId \in DOMAIN records
          /\ IssueRoot(AuditRoot, [AuditParent(None) EXCEPT !.id = ControlParent])
    /\ UNCHANGED <<decision, host>>

Start ==
    /\ ControlParent \in DOMAIN records /\ worker = "scan"
    /\ \/ D!HoldHuman(AuditDecision, clock, 2, Presented, AuditOperation, AuditDigest,
                      AuditRequester, AuditApprover, None, TRUE)
       \/ D!DecideApproved(TRUE, AuditApprover, AuditApprover, Presented,
                           Some(AuditDigest), TRUE, Some(1), Some(AuditApprover),
                           Some(Presented), TRUE, None, 1, clock)
       \/ D!ExpireOpenDue(clock)
       \/ D!ExpireApprovedDue(clock)
    /\ UNCHANGED <<vars, host>>

Tick ==
    /\ decisionPhase # "Unheld" /\ clock < 3 /\ clock' = clock + 1
    /\ \/ UNCHANGED decision
       \/ D!ExpireApprovedSettlementOwed(clock + 1)
    /\ UNCHANGED <<vars, worker, branch, cut, pending>>

Permit ==
    /\ \/ /\ worker = "scan" /\ cleanup = "NotOwed"
          /\ D!PlanSeekAuthorization /\ worker' = "seek"
       \/ /\ worker = "seek"
          /\ D!AuthorizeExecution(operation_id, request_digest, TRUE, clock)
          /\ worker' = "permit"
       \/ /\ worker = "permit"
          /\ IF Defect = "skipDebt" THEN UNCHANGED decision ELSE D!OweCleanup
          /\ worker' = "ready"
       \/ /\ worker \in {"scan", "waiting"}
          /\ D!PlanInspectReceipt /\ worker' = "read"
    /\ UNCHANGED <<vars, clock, branch, cut, pending>>

OpenBranch ==
    /\ worker = "ready" /\ ~branch /\ branch' = TRUE /\ worker' = "branch"
    /\ UNCHANGED <<vars, decision, clock, cut, pending>>

IssueController ==
    /\ worker = "branch"
    /\ IssueChild(AuditOwner, ControlRecord, AuditDerived(ControlInput),
                  <<records[ControlParent]>>, clock, AuditDigest)
    /\ worker' = "controller"
    /\ UNCHANGED <<decision, clock, branch, cut, pending>>

\* An exact issue and two same-key collisions. Only the consent digest
\* varies. A legacy approval carries no verifiable consent at all.
IssueApproval ==
    /\ worker = "controller" /\ OwnController /\ clock < deadline_at_ms
    /\ \E sealed \in {Some(Consent), Some(OtherConsent), None} :
         LET approval == [HeldApproval EXCEPT !.consent_digest = sealed]
             input == AuditIssueOf(Child, Some(approval), AuditChildRestrictions, request_digest)
         IN /\ IssueChild(AuditOwner, AuditChild(input), AuditDerived(input),
                          <<records[AuditParentId]>>, clock, input.terms)
            /\ worker' = IF sealed = Some(Consent) THEN "ack" ELSE "collision"
    /\ UNCHANGED <<decision, clock, branch, cut, pending>>

RevokeGrant ==
    /\ HasChild
    /\ \E id \in {AuditParentId, Child} : RevokeNew(AuditRoot, records[id])
    /\ UNCHANGED <<decision, host>>

Crash ==
    /\ cut = "none" /\ worker \in {"ready", "branch", "controller", "ack", "collision", "undo"}
    /\ cut' = worker /\ worker' = "scan"
    /\ UNCHANGED <<vars, decision, clock, branch, pending>>

\* A controller is a prerequisite, never the receipt. Retained approved
\* children prove issuance even when a fresh use would be refused.
Receipt ==
    CASE Defect = "controllerOnly" /\ worker = "read" /\ ControllerLive -> "Committed"
      [] ~HasChild -> "Absent"
      [] Legacy -> "Unavailable"
      [] Defect = "skipSubject" /\ worker = "read" -> "Committed"
      [] ~BoundChild -> IF worker = "collision" THEN "Refused" ELSE "Absent"
      [] Defect = "usableOnly" /\ worker = "read" /\
            (Child \in revoked \/ AuditParentId \in revoked \/
             ~lifetime_current(records[Child].restrictions, clock)) -> "Absent"
      [] OTHER -> "Committed"

Observe(answer) ==
    \/ D!AwaitExecutionReceipt(answer, operation_id, request_digest, clock)
    \/ D!RecordExecuted(answer, operation_id, request_digest, clock)
    \/ D!ReleaseExecution(answer, operation_id, request_digest, clock)
    \/ D!ReleaseExecutionAtDeadline(answer, operation_id, request_digest, clock)
    \/ D!CloseRefused(answer, operation_id, request_digest, clock)
    \/ D!CloseRefusedWithPermit(answer, operation_id, request_digest, clock)

\* Record the point of the withheld read. A later revocation after
\* settlement must not satisfy the recovery-after-revocation witness.
ReadCut ==
    CASE worker = "read" /\ {AuditParentId, Child} \subseteq revoked -> "revoked"
      [] worker = "read" /\ clock >= 2 -> "late"
      [] OTHER -> "early"

Settle ==
    /\ worker \in {"ack", "read", "collision", "controller", "branch"}
    /\ \E answer \in {Receipt, "Unavailable"} :
         /\ answer = "Unavailable" => pending = "none"
         /\ Observe(answer)
         /\ worker' = IF answer = "Unavailable" THEN "waiting" ELSE "scan"
         /\ pending' = IF answer = "Unavailable" THEN ReadCut ELSE pending
    /\ UNCHANGED <<vars, branch, clock, cut>>

\* The branch retirement and controller revocation precede settlement.
\* A crash can lose the owner's knowledge that undo succeeded. Re-read
\* durable state before settling, even if no side effect remains.
Due ==
    /\ cleanup = "Owed"
    /\ \/ decisionPhase \in {"Expired", "ExecutionRefused"}
       \/ /\ decisionPhase = "Executed" /\ BoundChild
          /\ ~lifetime_current(records[Child].restrictions, clock)

Undo ==
    /\ Due /\ worker = "scan"
    /\ \/ /\ branch /\ branch' = FALSE /\ UNCHANGED vars
       \/ /\ ~branch /\ ControllerLive /\ UNCHANGED branch
          /\ RevokeNew(AuditOwner, records[Controller])
    /\ worker' = IF ~branch \/ ~ControllerLive THEN "undo" ELSE "scan"
    /\ UNCHANGED <<decision, clock, cut, pending>>

Finish ==
    /\ Due /\ worker \in {"scan", "undo"}
    /\ Defect = "earlySettlement" \/ (~branch /\ ~ControllerLive)
    /\ D!SettleCleanupExecuted \/ D!SettleCleanupExpired \/ D!SettleCleanupExecutionRefused
    /\ worker' = "scan"
    /\ UNCHANGED <<vars, branch, clock, cut, pending>>

JointNext ==
    \/ Bootstrap \/ Start \/ Tick \/ Permit \/ OpenBranch \/ IssueController
    \/ IssueApproval \/ RevokeGrant \/ Crash \/ Settle \/ Undo \/ Finish
JointSpec == JointInit /\ [][JointNext]_joint

CleanupPrecedesEffects == (branch \/ ControllerLive) => cleanup # "NotOwed"
ExecutionRequiresChild == decisionPhase = "Executed" => BoundChild
IssuedChildSurvives == BoundChild => (permit_issued \/ decisionPhase = "Executed")
UnreadableKeepsPermit == worker = "waiting" => permit_issued
LegacyIsUnknown == Legacy => permit_issued
SettledAfterUndo == cleanup = "Settled" => (~branch /\ ~ControllerLive)

NeverBranch == ~(cut = "branch" /\ decisionPhase = "Expired" /\ cleanup = "Settled")
NeverController == ~(cut = "controller" /\ decisionPhase = "Expired" /\ cleanup = "Settled")
NeverExact == ~(decisionPhase = "Executed" /\ ended_at_ms = Some(1) /\ ControllerLive)
NeverRevoked == ~(cut = "ack" /\ pending = "revoked" /\ ended_at_ms = Some(1) /\
                 decisionPhase = "Executed" /\ cleanup = "Settled")
NeverLate == ~(cut = "ack" /\ pending = "late" /\ ended_at_ms = Some(3) /\
              Child \notin revoked /\ AuditParentId \notin revoked /\
              decisionPhase = "Executed" /\ cleanup = "Settled")
NeverOther == ~(cut = "collision" /\ ~Legacy /\ decisionPhase = "Expired" /\ cleanup = "Settled")
NeverLegacy == ~(cut = "collision" /\ Legacy /\ pending = "late" /\ worker = "read")
NeverUndo == ~(cut = "undo" /\ decisionPhase = "Executed" /\ cleanup = "Settled")
====
