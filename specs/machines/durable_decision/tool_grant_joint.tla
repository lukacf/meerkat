---- MODULE tool_grant_joint ----
\* Bounded safety check of the tool_grant.issue executor seam. The runner
\* imports both generated models and their local invariants. Each machine
\* transition here is an ordinary generated action, including planning.
\*
\* One human decision, a routable notice, one window-only grant key, time
\* 1..3, decision deadline 2, grant lifetime 1. At most two permits, one
\* crash, one unavailable observation. No fairness or eventual delivery
\* claim. The clock is monotone. A writer is fenced before recovery reads
\* absence. Issue is one atomic insert at its admission reading. This does
\* not model the store implementation, run scope or the notification sink.
EXTENDS model

CONSTANTS ToolGrantEndReasonValues, ToolGrantIssueRefusalValues,
          ToolGrantRunIdValues, ToolGrantUseRefusalValues, Defect
VARIABLES grantPhase, grantSteps, grant_id, issued_at_ms, expires_at_ms,
          grantEnd, end_reason, run_scope
G == INSTANCE GrantLifecycle WITH phase <- grantPhase,
                                 model_step_count <- grantSteps,
                                 ended_at_ms <- grantEnd

\* The grant lifecycle omits the approval digest. StoredToolGrant persists
\* it beside that row. None on an issued row means a legacy, unverifiable
\* approval. The other issuer uses the SAME decision-derived grant ID.
VARIABLES retained, clock, worker, permits, cut, pending
grant == <<grantPhase, grantSteps, grant_id, issued_at_ms, expires_at_ms,
           grantEnd, end_reason, run_scope, retained>>
history == <<permits, cut, pending>>
joint == <<vars, grant, clock, worker, history>>
Exact == grantPhase # "Unissued" /\ grant_id = decision_id
         /\ retained = Some(request_digest)

JointInit ==
    /\ Init /\ G!Init
    /\ retained = None /\ clock = 1 /\ worker = "scan"
    /\ permits = 0 /\ cut = "none" /\ pending = "none"

Intake ==
    /\ worker = "scan"
    /\ \/ HoldHuman("alpha", clock, 2, "alpha", "issue", "alpha",
                    "alpha", "beta", None, TRUE)
       \/ DecideApproved(TRUE, "beta", "beta", "alpha", Some("alpha"), TRUE,
                         Some(1), Some("beta"), Some("alpha"), TRUE, None, 1, clock)
       \/ DecideRejected(FALSE, "beta", "beta", "alpha", Some("alpha"), TRUE,
                         Some(1), Some("beta"), Some("alpha"), TRUE, None, 1, clock)
       \/ WithdrawByRequester("alpha", FALSE, clock)
       \/ ExpireOpenDue(clock)
       \/ ExpireApprovedDue(clock)
    /\ UNCHANGED <<grant, clock, worker, history>>

Tick ==
    /\ clock < 3 /\ phase # "Unheld" /\ clock' = clock + 1
    /\ \/ UNCHANGED vars
       \/ ExpireApprovedSettlementOwed(clock + 1)
    /\ UNCHANGED <<grant, worker, history>>

GrantChange ==
    /\ \/ /\ phase \in {"Open", "Approved"}
          /\ G!Issue(decision_id, clock, clock + 1, 1, None)
          /\ retained' \in {Some("beta"), None}
       \/ /\ G!ExpireDue(clock) \/ G!RevokeActive(clock)
          /\ UNCHANGED retained
    /\ UNCHANGED <<vars, clock, worker, history>>

Plan ==
    /\ worker \in {"scan", "pending"}
    /\ \/ /\ permits < 2 /\ PlanSeekAuthorization /\ worker' = "seek"
       \/ /\ PlanInspectReceipt /\ worker' = "read"
       \/ /\ \/ PlanDeliverNoticeExecuted \/ PlanDeliverNoticeExecutionRefused
             \/ PlanDeliverNoticeExpired \/ PlanDeliverNoticeRejected
             \/ PlanDeliverNoticeWithdrawn
          /\ worker' = "notify"
    /\ UNCHANGED <<grant, clock, history>>

Authorize ==
    /\ worker = "seek"
    /\ \/ /\ AuthorizeExecution(operation_id, request_digest, TRUE, clock)
          /\ worker' = "live" /\ permits' = permits + 1
       \/ /\ \/ AuthorizeExecutionAtDeadline(operation_id, request_digest, TRUE, clock)
             \/ AuthorizeExecutionRefusedApproverRevoked(operation_id, request_digest, FALSE, clock)
          /\ worker' = "scan" /\ UNCHANGED permits
    /\ UNCHANGED <<grant, clock, cut, pending>>

\* A lost insert acknowledgement may be followed by a crash or a pending
\* read. On collision the owner checks the retained binding for a replay.
Attempt ==
    /\ worker = "live" /\ clock < deadline_at_ms
    /\ \/ /\ G!Issue(decision_id, clock, clock + 1, 1, None)
          /\ retained' = Some(request_digest) /\ worker' = "ack"
       \/ /\ \/ G!IssueRefusedIssuedActive(decision_id, clock, clock + 1, 1, None)
             \/ G!IssueRefusedIssuedExpired(decision_id, clock, clock + 1, 1, None)
             \/ G!IssueRefusedIssuedRevoked(decision_id, clock, clock + 1, 1, None)
          /\ UNCHANGED retained /\ worker' = "collision"
    /\ UNCHANGED <<vars, clock, history>>

Restart ==
    /\ cut = "none" /\ worker \in {"live", "ack", "collision", "notify"}
    /\ cut' = worker /\ worker' = "scan"
    /\ UNCHANGED <<vars, grant, clock, permits, pending>>

\* A completed call can signal a transient failure before insert. A
\* definitive collision refuses the live call. Recovery only asks whether
\* THIS request committed. A different digest answers no, a missing one
\* cannot answer. Expiry and revocation never erase the receipt.
Receipt ==
    CASE worker = "live" -> "Absent"
      [] grantPhase = "Unissued" -> "Absent"
      [] retained = None -> "Unavailable"
      [] worker = "read" /\ Defect = "idOnly" -> "Committed"
      [] worker = "read" /\ Defect = "activeOnly" /\ grantPhase # "Active" -> "Absent"
      [] grant_id = decision_id /\ retained = Some(request_digest) -> "Committed"
      [] worker = "collision" -> "Refused"
      [] OTHER -> "Absent"

Observe(answer) ==
    \/ AwaitExecutionReceipt(answer, operation_id, request_digest, clock)
    \/ RecordExecuted(answer, operation_id, request_digest, clock)
    \/ ReleaseExecution(answer, operation_id, request_digest, clock)
    \/ ReleaseExecutionAtDeadline(answer, operation_id, request_digest, clock)
    \/ CloseRefused(answer, operation_id, request_digest, clock)
    \/ CloseRefusedWithPermit(answer, operation_id, request_digest, clock)

\* Retain the cut at which the one withheld observation occurred, so a
\* successful witness cannot satisfy the order by withholding an earlier
\* attempt's receipt. This history is never consulted by the adapter.
PendingCut ==
    CASE worker = "read" /\ cut = "ack" /\ grantPhase = "Expired" -> "late"
      [] worker = "read" /\ cut = "collision" /\ retained = None -> "legacy"
      [] OTHER -> "other"

Settle ==
    /\ worker \in {"live", "ack", "read", "collision"}
    /\ \E answer \in {Receipt, "Unavailable"} :
         /\ answer = "Unavailable" => pending = "none"
         /\ Observe(IF worker = "read" /\ Defect = "dropPending" /\ answer = "Unavailable"
                    THEN "Absent" ELSE answer)
         /\ pending' = IF answer = "Unavailable" THEN PendingCut ELSE pending
         /\ worker' = IF answer = "Unavailable" THEN "pending" ELSE "scan"
    /\ UNCHANGED <<grant, clock, permits, cut>>

Notify ==
    /\ worker = "notify"
    /\ \/ SettleNoticeDeliveredExecuted(TRUE) \/ SettleNoticeFailedExecuted(FALSE)
       \/ SettleNoticeDeliveredExecutionRefused(TRUE) \/ SettleNoticeFailedExecutionRefused(FALSE)
       \/ SettleNoticeDeliveredExpired(TRUE) \/ SettleNoticeFailedExpired(FALSE)
       \/ SettleNoticeDeliveredRejected(TRUE) \/ SettleNoticeFailedRejected(FALSE)
       \/ SettleNoticeDeliveredWithdrawn(TRUE) \/ SettleNoticeFailedWithdrawn(FALSE)
    /\ worker' = "scan"
    /\ UNCHANGED <<grant, clock, history>>

JointNext ==
    \/ Intake \/ Tick \/ GrantChange \/ Plan \/ Authorize
    \/ Attempt \/ Restart \/ Settle \/ Notify

JointSpec == JointInit /\ [][JointNext]_joint

GrantInvariants ==
    /\ G!unissued_is_empty /\ G!issued_window_is_nonempty
    /\ G!active_has_no_end /\ G!ended_grants_record_their_end
    /\ G!expiry_never_precedes_its_deadline /\ G!revocation_precedes_the_deadline
    /\ G!run_ended_records_its_end /\ G!run_scope_set_only_by_issue

ExecutionHasReceipt == phase = "Executed" => Exact
UnreadableKeepsPermit == worker = "pending" => permit_issued
ReceiptNeverLost == Exact => (phase = "Executed" \/ permit_issued)
IssueInWindow == Exact => (permits > 0 /\ issued_at_ms < deadline_at_ms)
WorkerOwnsPermit == worker \in {"live", "ack", "collision", "read"} => permit_issued
NoticeFollowsOutcome ==
    notice \in {"Delivered", "Failed"} => ((phase = "Executed") = Exact)

\* Each negative invariant must produce a concrete trace in a separate run.
NeverRetry == ~(cut = "live" /\ permits = 2 /\ phase = "Executed")
NeverLate == ~(pending = "late" /\ grantPhase = "Expired"
               /\ ended_at_ms = Some(3) /\ notice = "Delivered" /\ phase = "Executed")
NeverRevoked == ~(grantPhase = "Revoked" /\ ended_at_ms = Some(3)
                  /\ phase = "Executed" /\ notice = "Failed")
NeverConflict == ~(retained = Some("beta") /\ phase = "ExecutionRefused"
                   /\ permits = 1 /\ notice = "Delivered")
NeverOther == ~(cut = "collision" /\ retained = Some("beta")
                /\ phase = "Approved" /\ ~permit_issued)
NeverWithheld == ~(pending = "legacy" /\ clock = 3 /\ permit_issued /\ worker = "read")
NeverExpired == ~(cut = "live" /\ phase = "Expired" /\ notice = "Delivered")
NeverRenotify == ~(cut = "notify" /\ phase = "Executed" /\ notice = "Delivered")
====
