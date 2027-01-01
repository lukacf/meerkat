---- MODULE durable_decision_audit ----
\* Hand-written bounded audit of the generated DurableDecisionMachine model.
\*
\* One durable decision holds one operation until an attested party decides
\* it, it is withdrawn, or its deadline passes; the operation's owner then
\* executes the held request at most once, under an execution permit. The
\* generated model is one decision record; this audit keeps it unchanged and
\* drives it with every input in every phase, through wrappers that read
\* each step's input and record what the step did.
\*
\* The environment. One binding is held: the requester "alpha" asks to run
\* operation "alpha" with request digest "alpha", whose subject digest is
\* "alpha", for the approver id "beta"; "beta" is also the named reviewer of
\* a review-stage hold. A hold may name no reviewer, the reviewer, or the
\* requester as its own reviewer (refused), under either deadline (1 or 2)
\* and either notice route; a later hold that differs from the sealed one in
\* any of them is a conflict, an equal one a replay. A human decision is
\* valid or has exactly one defect (no evidence, a stale digest, another
\* approver id, an ineligible decider, the requester as decider). A valid
\* one carries no presentation or one shown at 0, 1 or 2 (0 is no reading),
\* and its ingress observed it at any time in 0..2, before, at or after each
\* presentation; one with a defect carries a presentation shown at 1,
\* observed at 1. A carried presentation shows every part; the valid one
\* also carries, at 1 and observed at 1, a summary whose link served the
\* held subject's rendering, and each that does not count: shown to another
\* audience, of another subject, a summary with no link, or one whose link
\* served another rendering. A presentation shows every canonical part, or is a
\* summary that shows none, with a link to the full presentation that served
\* the held subject's rendering or another one, or with no link; it is
\* complete when it shows every part or its link served the held subject. A
\* complete presentation of the held subject to the
\* approver was shown at 0, 1 or 2, any other at 1, whatever clock reading
\* records it; the first presentation is the earliest reading. A review
\* verdict is the
\* reviewer's or another party's, with or without evidence, for the held or
\* a stale digest. A timed input carries a clock reading in 0..2. Any input
\* may arrive in any phase. The machine reads no clock, so readings may repeat
\* or go back. The owner commits the held request under an outstanding
\* permit at most once (AuditCommit: its commit refuses a permit at or after
\* the permit's deadline, so the commit is made before it); after its commit
\* it never asks for, releases or refuses a permit again. Its receipt may
\* still be unreadable before it records the execution. An authorization
\* carries the host's answer for the
\* approver who decided: still current, or no longer current. Any other
\* party's input, a deadline observation and a replayed settlement may still
\* arrive. The owner may open a cleanup, settle it, and settle a reply (with
\* the held digest or another) in any phase and order: the machine decides.
\*
\* Properties. Each step property is checked on every step by its wrapper,
\* which records the property in audit_broken when the step breaks it; the
\* invariant of the same name requires that it never was:
\*
\*   AuditTerminalsLatch: an ended decision (Rejected, Expired, Withdrawn,
\*     Executed, ExecutionRefused) never moves again; only its owed notice,
\*     its owed cleanup and an executed decision's reply settle.
\*   AuditApprovalIsAttested: an approval comes only from an open decision,
\*     before its deadline, by an attested decision bound to the held
\*     subject digest: a human acting for the sealed approver id, eligible,
\*     not the requester, shown a complete presentation (carried, when it
\*     counts, or recorded); or the sealed reviewer, shown one; with its
\*     evidence and
\*     decision time recorded (I-C7).
\*   AuditRejectionIsAttested: the same for a rejection, which also ends it.
\*   AuditExecutedOnlyFromApprovedWithHeldBinding: an execution is recorded
\*     only on an approved decision with an outstanding permit, for the held
\*     operation and request, and it clears the permit (I-C4).
\*   AuditExpiryOnlyAtTheDeadline: an open or approved decision expires only
\*     on a reading at or after its deadline, which it records.
\*   AuditApprovedExpiresOnlyWithoutPermit: an approved decision expires only
\*     with no permit outstanding, or by the release that clears it.
\*   AuditWithdrawOnlyOpenByRequesterOrHost: only an open decision is
\*     withdrawn, before its deadline, by its requester or the host.
\*   AuditSealedFieldsNeverChange: once held, the binding (decision id,
\*     deadline, subject, operation, request, requester, approver id,
\*     reviewer) and the notice route never change.
\*   AuditNoticeOwedOnceAtTheEnd: the notice of a routable requester becomes
\*     owed exactly when the decision ends, never earlier, and only its
\*     receipt settles it.
\*   AuditNoPermitAtOrAfterDeadline: a permit is issued only by an
\*     authorization of the held binding on an approved decision before its
\*     deadline.
\*   AuditReleaseClearsPermit: a release of an outstanding permit clears it.
\*   AuditDecisionFollowsPresentation: a human decision is decided only when
\*     its ingress observed it at or after the approver's first presentation
\*     (the earliest the audit saw recorded, or the one the decision
\*     carries when it counts, a complete presentation of the held subject
\*     to the approver id read from the input's facts, a time of 0 being
\*     none), and is refused for the order only when observed before it.
\*   AuditPermitOnlyForCurrentApprover: a permit is issued, or issued again,
\*     only for an approver who is still current. For one who is no longer
\*     current, an authorization of the held binding on an approved decision
\*     before its deadline ends the decision refused when no permit is
\*     outstanding, and changes nothing while one is: the owner settles it
\*     first, and a commit made under it still settles as executed.
\*   AuditCleanupOwedUnderPermit: a cleanup is opened only by the owner
\*     holding its permit on an approved decision, from nothing owed.
\*   AuditCleanupSettledAfterTheEnd: an owed cleanup is never dropped, a
\*     settled one never reopens (settling it again is refused), and a
\*     cleanup settles only by its settlement once the decision ended
\*     (executed, refused or expired).
\*   AuditReplySettledOnce: an executed decision's reply settles once, by
\*     its settlement, to the digest it names, and never changes after.
\*   AuditPlanIsReadOnly: planning changes only the model step counter.
\*   AuditUnknownReceiptPreservesDecision: an unavailable receipt or one
\*     for another operation or request changes no decision field.
\* and four state invariants:
\*   AuditOutstandingPermitBlocksRetry: with a permit the owner can report
\*     an unavailable receipt at any reading. Even a current approver cannot
\*     authorize another attempt until the owner settles the permit.
\*   AuditPlanMatchesDecision: every held decision enables exactly the
\*     planner arm for its outstanding work. A permit requires inspection,
\*     an approval without one requires authorization, and an ended decision
\*     with an owed notice requires delivery. The rest are idle.
\*   AuditCommittedIsSettleable: once the owner committed, the decision is
\*     Executed, or Approved with the permit still outstanding, so the commit
\*     is always settled as executed: no expiry, refusal or lost permit
\*     orphans it.
\*   AuditFirstPresentationIsTheEarliest: the machine's first presentation
\*     time is the earliest approver presentation the audit saw, recorded or
\*     carried, in whatever order the presentations arrived. The audit reads
\*     a recorded one from the input itself (a complete presentation of the
\*     held subject, at a reading other than 0, to the approver id of an
\*     open human-stage decision before its deadline), never from the arm
\*     that fired.
\*
\* Reachability (the runner): every wrapper fires in the bounded space,
\* checked from TLC's coverage, and twenty-eight scenarios are checked as
\* expected violations of their negations: a human approval executed and its
\* notice delivered; an execution retried after a release; an approval
\* closed by the owner's permanent refusal; a review escalated and then
\* approved by the human; a stale digest refused and then an approval; a
\* decision at the deadline that records the expiry; a decision refused
\* after a withdrawal; a self-approval refused and then another approver's;
\* a replayed settlement after the commit; a replayed and a conflicting
\* hold; a permit outstanding across the deadline settled as executed; a
\* release after the deadline that records the expiry; an authorization at
\* the deadline refused; a decision observed before the first presentation
\* refused and then an approval; an approval observed in the same
\* millisecond as the first presentation; an approver no longer current
\* whose decision ends refused with no permit; an approver no longer
\* current while a permit is outstanding, whose commit still settles as
\* executed; a cleanup opened under the permit and settled after the
\* execution, and after an expiry; an executed decision's reply settled,
\* then another refused; a summary whose link served the held subject's
\* rendering recorded as the approver's presentation, then an approval; and
\* a decision carrying a presentation that does not count, with none
\* recorded, refused as incomplete, then an approval. The planner can seek
\* authorization after release, inspect a commit across the deadline, plan
\* delivery after execution and go idle after delivery. A receipt can be
\* unavailable before a commit or at the deadline after it. With --mutants the
\* runner seeds one defect per property into a copy of the generated model
\* and requires TLC to refuse each with that property.
\*
\* The executor's obligations. The machine records that a permit is
\* outstanding, not who holds it or whether a commit landed under it. The
\* owner wrappers below encode what the operation's owner must keep, and the
\* audit assumes it: one executor per decision (one owner drives the permit
\* and AuditCommit); after the commit its observation of this binding is
\* Committed or Unavailable; and settlement first after a restart (the owner
\* reads its own commit record before it releases). AuditCommittedIsSettleable
\* holds only under them: a release after the commit orphans it (hold,
\* approve, authorize, commit, release). DecisionExecutionPermit and the
\* settlement calls of DurableDecisionService state the same obligations,
\* and DecisionExecutorLoop keeps them.
\*
\* The TLC config is DERIVED from the generated ci.cfg on every run by
\* durable_decision_audit.sh:
\*   specs/machines/durable_decision/durable_decision_audit.sh 6 --mutants
EXTENDS model

CONSTANT AuditMaxSteps

\* The held binding's values, and the other value of each key type.
AuditHeld == "alpha"
AuditOther == "beta"
AuditRequester == "alpha"
AuditApprover == "beta"
AuditReviewer == "beta"
AuditEvidence == Some("alpha")
AuditTimes == 0..2
\* The readings a presentation is shown at: a decision observed at a time in
\* AuditTimes falls before, at or after each. A time of 0 is no reading.
AuditShownTimes == 1..2

VARIABLES
    audit_committed,        \* the owner committed the held request under a permit
    audit_broken,           \* the step properties some step broke
    audit_seen,             \* the scenario marks the witnesses read
    audit_first_presented   \* the earliest approver presentation time accepted

auditVars == << audit_committed, audit_broken, audit_seen, audit_first_presented >>

AuditInit ==
    /\ Init
    /\ audit_committed = FALSE
    /\ audit_broken = {}
    /\ audit_seen = {}
    /\ audit_first_presented = None

\* --- inputs -----------------------------------------------------------

AuditHoldInputs ==
    { [decision_id |-> AuditHeld, now_ms |-> n, deadline_at_ms |-> d,
       subject_digest |-> AuditHeld, operation_id |-> AuditHeld,
       request_digest |-> AuditHeld, requester |-> AuditRequester,
       approver_id |-> AuditApprover, reviewer |-> r, notice_routable |-> b] :
      n \in AuditTimes, d \in 1..2,
      r \in {None, Some(AuditReviewer), Some(AuditRequester)}, b \in BOOLEAN }

\* What a presentation shows: every canonical part, or a summary of none
\* with a link to the full presentation that served the held subject's
\* rendering or another one, or with no link.
AuditPresentShapes ==
    { [complete |-> TRUE, link |-> None],
      [complete |-> FALSE, link |-> None],
      [complete |-> FALSE, link |-> Some(AuditHeld)],
      [complete |-> FALSE, link |-> Some(AuditOther)] }

\* Whether a presentation is complete for the held subject: it showed every
\* canonical part, or its link served the held subject's rendering.
AuditCompleteFor(complete, link, subject) == complete \/ link = Some(subject)

\* A complete presentation of the held subject to the approver is shown at
\* 0 (no reading) or at a reading; any other presentation records no time,
\* so it is shown at 1.
AuditPresentInputs ==
    UNION { { [audience |-> a, digest |-> g, complete |-> s.complete,
               link_served_digest |-> s.link, presented_at_ms |-> p, now_ms |-> n] :
              p \in IF a = AuditApprover /\ g = AuditHeld
                       /\ AuditCompleteFor(s.complete, s.link, AuditHeld)
                    THEN AuditTimes ELSE {1},
              n \in AuditTimes } :
            <<a, g, s>> \in {AuditRequester, AuditApprover} \X {AuditHeld, AuditOther}
                             \X AuditPresentShapes }

AuditValidDecision ==
    [approver_id |-> AuditApprover, decider |-> AuditApprover,
     digest |-> AuditHeld, evidence_digest |-> AuditEvidence, eligible |-> TRUE]

\* A valid human decision, and the same with exactly one defect.
AuditDecideShapes ==
    { AuditValidDecision,
      [AuditValidDecision EXCEPT !.evidence_digest = None],
      [AuditValidDecision EXCEPT !.digest = AuditOther],
      [AuditValidDecision EXCEPT !.approver_id = AuditRequester],
      [AuditValidDecision EXCEPT !.eligible = FALSE],
      [AuditValidDecision EXCEPT !.decider = AuditRequester] }

\* What a presentation a decision carries shows, and to whom: a complete
\* presentation of the held subject to the approver (every part shown, or a
\* summary whose link served the held subject's rendering), or one that
\* does not count (shown to another audience, of another subject, a summary
\* with no link, or one whose link served another rendering).
AuditCountedFacts ==
    [audience |-> Some(AuditApprover), digest |-> Some(AuditHeld),
     complete |-> TRUE, link |-> None]
AuditCarriedFacts ==
    { AuditCountedFacts,
      [AuditCountedFacts EXCEPT !.complete = FALSE, !.link = Some(AuditHeld)],
      [AuditCountedFacts EXCEPT !.audience = Some(AuditRequester)],
      [AuditCountedFacts EXCEPT !.digest = Some(AuditOther)],
      [AuditCountedFacts EXCEPT !.complete = FALSE],
      [AuditCountedFacts EXCEPT !.complete = FALSE, !.link = Some(AuditOther)] }
\* A decision that carries no presentation carries none of its facts.
AuditNoCarriedFacts == [audience |-> None, digest |-> None, complete |-> FALSE, link |-> None]

\* The valid decision carries no presentation, a complete one at 0 (no
\* reading), or a complete one shown at either reading, and was observed at
\* any time: before, at or after each presentation. It also carries, once
\* each, at 1 and observed at 1, a summary whose link served the held
\* subject's rendering and each presentation that does not count. A
\* decision with a defect is refused whatever its times, so it carries a
\* complete presentation it was observed at.
AuditDecideTimes(s) ==
    IF s = AuditValidDecision
    THEN { [carried |-> c, observed |-> o,
            facts |-> IF c = None THEN AuditNoCarriedFacts ELSE AuditCountedFacts] :
           c \in {None} \cup {Some(t) : t \in AuditTimes}, o \in AuditTimes }
         \cup { [carried |-> Some(1), observed |-> 1, facts |-> f] :
                f \in AuditCarriedFacts \ {AuditCountedFacts} }
    ELSE { [carried |-> Some(1), observed |-> 1, facts |-> AuditCountedFacts] }

AuditDecideInputs ==
    UNION { { [approve |-> a, approver_id |-> s.approver_id, decider |-> s.decider,
               digest |-> s.digest, evidence_digest |-> s.evidence_digest,
               eligible |-> s.eligible, carried_presentation_at_ms |-> t.carried,
               carried_audience |-> t.facts.audience, carried_digest |-> t.facts.digest,
               carried_complete |-> t.facts.complete,
               carried_link_served_digest |-> t.facts.link,
               observed_at_ms |-> t.observed, now_ms |-> n] :
              a \in BOOLEAN, t \in AuditDecideTimes(s), n \in AuditTimes } :
            s \in AuditDecideShapes }

\* The reviewer's verdict, and the same by another party, without evidence,
\* or for a stale digest.
AuditReviewShapes ==
    LET valid == [reviewer |-> AuditReviewer, digest |-> AuditHeld,
                  evidence_digest |-> AuditEvidence]
    IN { valid,
         [valid EXCEPT !.reviewer = AuditRequester],
         [valid EXCEPT !.evidence_digest = None],
         [valid EXCEPT !.digest = AuditOther] }

AuditReviewInputs ==
    { [verdict |-> v, reviewer |-> s.reviewer, digest |-> s.digest,
       evidence_digest |-> s.evidence_digest, now_ms |-> n] :
      v \in DurableDecisionReviewVerdictValues, s \in AuditReviewShapes,
      n \in AuditTimes }

AuditWithdrawInputs ==
    { [withdrawer |-> w, by_host |-> h, now_ms |-> n] :
      w \in {AuditRequester, AuditApprover}, h \in BOOLEAN, n \in AuditTimes }

AuditClockInputs == { [now_ms |-> n] : n \in AuditTimes }

\* Every observation may name the held binding, another operation or another
\* request. Once the owner committed it can still fail to read its receipt,
\* but never attests absence or refusal for that operation.
AuditExecutionInputs ==
    { [observation |-> o, operation_id |-> op, request_digest |-> g, now_ms |-> n] :
      o \in DurableDecisionObservationValues, n \in AuditTimes,
      <<op, g>> \in {<<AuditHeld, AuditHeld>>, <<AuditOther, AuditHeld>>,
                     <<AuditHeld, AuditOther>>} }

\* An authorization also carries the host's answer for the approver who
\* decided: still current, or no longer current.
AuditAuthorizeInputs ==
    { [operation_id |-> AuditHeld, request_digest |-> g, approver_current |-> c,
       now_ms |-> n] :
      g \in {AuditHeld, AuditOther}, c \in BOOLEAN, n \in AuditTimes }

AuditNoticeInputs == { [delivered |-> b] : b \in BOOLEAN }

\* A reply settles by its digest: the held one, or another.
AuditReplyInputs == { [digest |-> d] : d \in {AuditHeld, AuditOther} }

\* The input of an arm that takes no fields: no property reads one.
AuditNoInput == [none |-> TRUE]

\* One application of a generated arm to an input record, per input.
HoldArm(Arm(_, _, _, _, _, _, _, _, _, _), in) ==
    Arm(in.decision_id, in.now_ms, in.deadline_at_ms, in.subject_digest,
        in.operation_id, in.request_digest, in.requester, in.approver_id,
        in.reviewer, in.notice_routable)
PresentArm(Arm(_, _, _, _, _, _), in) ==
    Arm(in.audience, in.digest, in.complete, in.link_served_digest, in.presented_at_ms,
        in.now_ms)
DecideArm(Arm(_, _, _, _, _, _, _, _, _, _, _, _, _), in) ==
    Arm(in.approve, in.approver_id, in.decider, in.digest, in.evidence_digest,
        in.eligible, in.carried_presentation_at_ms, in.carried_audience,
        in.carried_digest, in.carried_complete, in.carried_link_served_digest,
        in.observed_at_ms, in.now_ms)
ReviewArm(Arm(_, _, _, _, _), in) ==
    Arm(in.verdict, in.reviewer, in.digest, in.evidence_digest, in.now_ms)
WithdrawArm(Arm(_, _, _), in) == Arm(in.withdrawer, in.by_host, in.now_ms)
ExpireArm(Arm(_), in) == Arm(in.now_ms)
AuthorizeExecutionArm(Arm(_, _, _, _), in) ==
    Arm(in.operation_id, in.request_digest, in.approver_current, in.now_ms)
ObserveExecutionArm(Arm(_, _, _, _), in) ==
    /\ Arm(in.observation, in.operation_id, in.request_digest, in.now_ms)
    /\ (audit_committed /\ in.operation_id = operation_id /\ in.request_digest = request_digest)
        => in.observation \in {"Committed", "Unavailable"}
SettleNoticeArm(Arm(_), in) == Arm(in.delivered)
SettleReplyArm(Arm(_), in) == Arm(in.digest)

\* --- step properties --------------------------------------------------
\* Each reads the step's input record, the state before (unprimed) and the
\* state after (primed). The input record of a kind has only its own fields,
\* so each property reads a field only after checking the kind.

AuditEnded(p) == p \in {"Rejected", "Expired", "Withdrawn", "Executed", "ExecutionRefused"}

AuditLatchKept ==
    AuditEnded(phase) =>
        /\ phase' = phase
        /\ stage' = stage
        /\ first_presented_to_approver_at_ms' = first_presented_to_approver_at_ms
        /\ presented_to_reviewer' = presented_to_reviewer
        /\ evidence_digest' = evidence_digest
        /\ decided_at_ms' = decided_at_ms
        /\ ended_at_ms' = ended_at_ms
        /\ permit_issued' = permit_issued
        /\ executed_request_digest' = executed_request_digest
        /\ \/ notice' = notice
           \/ notice = "Owed" /\ notice' \in {"Delivered", "Failed"}

\* The presentation a decision carries, when it counts: its facts make it a
\* complete presentation of the held subject to the approver id, read from
\* the input itself and never from the arm that fired. Read only for a
\* Decide input.
AuditCountedCarried(in) ==
    IF /\ in.carried_presentation_at_ms # None
       /\ in.carried_audience = Some(approver_id)
       /\ in.carried_digest = Some(subject_digest)
       /\ AuditCompleteFor(in.carried_complete, in.carried_link_served_digest,
                           subject_digest)
    THEN in.carried_presentation_at_ms
    ELSE None

\* The attestation an approval and a rejection share.
AuditDecisionAttested(kind, in) ==
    /\ kind \in {"Decide", "Review"}
    /\ phase = "Open"
    /\ in.now_ms < deadline_at_ms
    /\ in.evidence_digest # None
    /\ in.digest = subject_digest
    /\ evidence_digest' = in.evidence_digest
    /\ decided_at_ms' = Some(in.now_ms)
    /\ IF kind = "Decide"
       THEN (/\ stage = "Human"
             /\ in.approver_id = approver_id
             /\ in.eligible
             /\ in.decider # requester
             /\ (AuditCountedCarried(in) # None
                 \/ first_presented_to_approver_at_ms # None))
       ELSE (/\ stage = "Review"
             /\ reviewer = Some(in.reviewer)
             /\ presented_to_reviewer)

AuditApprovalAttested(kind, in) ==
    (phase # "Approved" /\ phase' = "Approved") =>
        /\ AuditDecisionAttested(kind, in)
        /\ IF kind = "Decide" THEN in.approve ELSE in.verdict = "Allow"

AuditRejectionAttested(kind, in) ==
    (phase # "Rejected" /\ phase' = "Rejected") =>
        /\ AuditDecisionAttested(kind, in)
        /\ IF kind = "Decide" THEN ~in.approve ELSE in.verdict = "Deny"
        /\ ended_at_ms' = Some(in.now_ms)

AuditExecutionBound(kind, in) ==
    (phase # "Executed" /\ phase' = "Executed") =>
        /\ kind = "ObserveExecution"
        /\ in.observation = "Committed"
        /\ phase = "Approved"
        /\ permit_issued
        /\ in.operation_id = operation_id
        /\ in.request_digest = request_digest
        /\ executed_request_digest' = Some(request_digest)
        /\ ~permit_issued'

AuditExpiryAtDeadline(kind, in) ==
    (phase # "Expired" /\ phase' = "Expired") =>
        /\ kind # "SettleNotice"
        /\ phase \in {"Open", "Approved"}
        /\ deadline_at_ms <= in.now_ms
        /\ ended_at_ms' = Some(in.now_ms)

AuditHeldObservation(in) ==
    in.operation_id = operation_id /\ in.request_digest = request_digest

AuditApprovedExpiryWithoutPermit(kind, in) ==
    (phase = "Approved" /\ phase' = "Expired" /\ permit_issued)
        => (kind = "ObserveExecution" /\ in.observation = "Absent" /\ AuditHeldObservation(in))

AuditWithdrawal(kind, in) ==
    (phase # "Withdrawn" /\ phase' = "Withdrawn") =>
        /\ kind = "Withdraw"
        /\ phase = "Open"
        /\ in.now_ms < deadline_at_ms
        /\ (in.by_host \/ in.withdrawer = requester)

AuditSealedKept ==
    phase # "Unheld" =>
        /\ decision_id' = decision_id
        /\ deadline_at_ms' = deadline_at_ms
        /\ subject_digest' = subject_digest
        /\ operation_id' = operation_id
        /\ request_digest' = request_digest
        /\ requester' = requester
        /\ approver_id' = approver_id
        /\ reviewer' = reviewer
        /\ (notice' = "NotRequired") = (notice = "NotRequired")

AuditNoticeKept(kind) ==
    /\ (~AuditEnded(phase) /\ AuditEnded(phase'))
           => notice' = (IF notice = "NotDue" THEN "Owed" ELSE notice)
    /\ (phase # "Unheld" /\ ~AuditEnded(phase')) => notice' = notice
    /\ (AuditEnded(phase) /\ notice' # notice) => (kind = "SettleNotice" /\ notice = "Owed")

AuditPermitBeforeDeadline(arm, in) ==
    /\ (~permit_issued /\ permit_issued') => arm = "AuthorizeExecution"
    /\ arm = "AuthorizeExecution" =>
           /\ phase = "Approved"
           /\ in.now_ms < deadline_at_ms
           /\ in.operation_id = operation_id
           /\ in.request_digest = request_digest
           /\ permit_issued'

AuditReleaseClears(kind, in) ==
    (kind = "ObserveExecution" /\ in.observation = "Absent" /\ AuditHeldObservation(in)
        /\ phase = "Approved" /\ permit_issued) => ~permit_issued'

\* A permit is issued, or issued again, only for an approver who is still
\* current. For one who is no longer current, an authorization of the held
\* binding on an approved decision before its deadline ends the decision
\* refused when no permit is outstanding, and changes nothing while one is.
AuditApproverCurrentKept(kind, arm, in) ==
    kind = "AuthorizeExecution" =>
        /\ (~permit_issued /\ permit_issued') => in.approver_current
        /\ arm = "AuthorizeExecution" => in.approver_current
        /\ (/\ ~in.approver_current
            /\ phase = "Approved"
            /\ in.operation_id = operation_id
            /\ in.request_digest = request_digest
            /\ in.now_ms < deadline_at_ms)
           => IF permit_issued
              THEN /\ phase' = "Approved"
                   /\ permit_issued'
              ELSE /\ phase' = "ExecutionRefused"
                   /\ ended_at_ms' = Some(in.now_ms)

\* A cleanup is opened only by the owner holding its permit on an approved
\* decision, from nothing owed.
AuditCleanupOpenedUnderPermit(kind) ==
    (cleanup # "Owed" /\ cleanup' = "Owed") =>
        /\ kind = "OweCleanup"
        /\ phase = "Approved"
        /\ permit_issued
        /\ cleanup = "NotOwed"

\* An owed cleanup is never dropped, a settled one never reopens, and a
\* cleanup settles only by its settlement, once the decision ended.
AuditCleanupKeptUntilTheEnd(kind) ==
    /\ cleanup = "Owed" => cleanup' \in {"Owed", "Settled"}
    /\ cleanup = "Settled" => cleanup' = "Settled"
    /\ (cleanup # "Settled" /\ cleanup' = "Settled") =>
           /\ kind = "SettleCleanup"
           /\ phase \in {"Executed", "ExecutionRefused", "Expired"}

\* An executed decision's reply settles once, by its settlement, to the
\* digest it names; a settled reply never changes.
AuditReplyKeptOnce(kind, in) ==
    /\ reply_digest # None => reply_digest' = reply_digest
    /\ (reply_digest = None /\ reply_digest' # None) =>
           /\ kind = "SettleReply"
           /\ phase = "Executed"
           /\ reply_digest' = Some(in.digest)

\* The generated vars tuple places model_step_count second. Compare the
\* complete tuple so a new decision field is covered automatically.
AuditDecisionUnchanged == vars' = [vars EXCEPT ![2] = model_step_count + 1]

AuditUnknownReceiptKept(kind, in) ==
    (kind = "ObserveExecution" /\ (in.observation = "Unavailable" \/ ~AuditHeldObservation(in)))
        => AuditDecisionUnchanged

\* The time of a present optional time. It never names the option's value
\* field: TLC compares record fields in the order their names were first
\* seen, and the model's None must keep comparing its tag first.
AuditTimeOf(time) == CHOOSE t \in AuditTimes : Some(t) = time

\* The earlier of two optional presentation times.
AuditEarliest(a, b) ==
    IF a = None THEN b
    ELSE IF b = None THEN a
    ELSE IF AuditTimeOf(b) < AuditTimeOf(a) THEN b ELSE a

\* The presentation a decision carries, when it counts and its time is a
\* reading (0 is none). Read only for a Decide input.
AuditTimedCarried(in) ==
    IF AuditCountedCarried(in) # None
       /\ AuditTimeOf(AuditCountedCarried(in)) > 0
    THEN AuditCountedCarried(in)
    ELSE None

\* The approver's first presentation as a human decision sees it: the
\* earliest the audit saw recorded, or the one the decision carries. Read
\* only for a Decide input.
AuditFirstShown(in) == AuditEarliest(audit_first_presented, AuditTimedCarried(in))

\* A presentation the approver's first presentation time comes from, read
\* from the input itself and never from the arm that fired: on an open
\* human-stage decision before its deadline, a complete presentation of
\* the held subject to the approver id (every part shown, or a summary
\* whose link served the held subject's rendering), shown at a reading
\* other than 0.
AuditApproverPresentation(kind, in) ==
    /\ kind = "Present"
    /\ phase = "Open"
    /\ stage = "Human"
    /\ in.now_ms < deadline_at_ms
    /\ in.audience = approver_id
    /\ in.digest = subject_digest
    /\ AuditCompleteFor(in.complete, in.link_served_digest, subject_digest)
    /\ in.presented_at_ms > 0

AuditPresentationOrderKept(kind, arm, in) ==
    /\ (kind = "Decide" /\ phase = "Open" /\ phase' \in {"Approved", "Rejected"})
           => /\ AuditFirstShown(in) # None
              /\ AuditTimeOf(AuditFirstShown(in)) <= in.observed_at_ms
    /\ arm = "DecideRefusedDecidedBeforePresentation"
           => /\ AuditFirstShown(in) # None
              /\ in.observed_at_ms < AuditTimeOf(AuditFirstShown(in))

\* The earliest approver presentation after the step: a recorded one, or
\* the one a decision that the step decided carried.
AuditFirstPresentedAfter(kind, in) ==
    IF AuditApproverPresentation(kind, in)
    THEN AuditEarliest(audit_first_presented, Some(in.presented_at_ms))
    ELSE IF kind = "Decide" /\ phase = "Open" /\ phase' \in {"Approved", "Rejected"}
         THEN AuditFirstShown(in)
         ELSE audit_first_presented

AuditBreaks(kind, arm, in) ==
    (IF AuditLatchKept THEN {} ELSE {"TerminalsLatch"})
    \cup (IF AuditApprovalAttested(kind, in) THEN {} ELSE {"ApprovalIsAttested"})
    \cup (IF AuditRejectionAttested(kind, in) THEN {} ELSE {"RejectionIsAttested"})
    \cup (IF AuditExecutionBound(kind, in) THEN {}
          ELSE {"ExecutedOnlyFromApprovedWithHeldBinding"})
    \cup (IF AuditExpiryAtDeadline(kind, in) THEN {} ELSE {"ExpiryOnlyAtTheDeadline"})
    \cup (IF AuditApprovedExpiryWithoutPermit(kind, in) THEN {}
          ELSE {"ApprovedExpiresOnlyWithoutPermit"})
    \cup (IF AuditWithdrawal(kind, in) THEN {} ELSE {"WithdrawOnlyOpenByRequesterOrHost"})
    \cup (IF AuditSealedKept THEN {} ELSE {"SealedFieldsNeverChange"})
    \cup (IF AuditNoticeKept(kind) THEN {} ELSE {"NoticeOwedOnceAtTheEnd"})
    \cup (IF AuditPermitBeforeDeadline(arm, in) THEN {} ELSE {"NoPermitAtOrAfterDeadline"})
    \cup (IF AuditReleaseClears(kind, in) THEN {} ELSE {"ReleaseClearsPermit"})
    \cup (IF AuditPresentationOrderKept(kind, arm, in) THEN {}
          ELSE {"DecisionFollowsPresentation"})
    \cup (IF AuditApproverCurrentKept(kind, arm, in) THEN {}
          ELSE {"PermitOnlyForCurrentApprover"})
    \cup (IF AuditCleanupOpenedUnderPermit(kind) THEN {} ELSE {"CleanupOwedUnderPermit"})
    \cup (IF AuditCleanupKeptUntilTheEnd(kind) THEN {} ELSE {"CleanupSettledAfterTheEnd"})
    \cup (IF AuditReplyKeptOnce(kind, in) THEN {} ELSE {"ReplySettledOnce"})
    \cup (IF kind # "PlanExecutor" \/ AuditDecisionUnchanged THEN {} ELSE {"PlanIsReadOnly"})
    \cup (IF AuditUnknownReceiptKept(kind, in) THEN {} ELSE {"UnknownReceiptPreservesDecision"})

\* The scenario marks a step leaves for the witnesses.
AuditMarks(arm, in) ==
    (IF arm = "ReleaseExecution" THEN {"Released"} ELSE {})
    \cup (IF arm \in {"PresentRefusedSubjectChanged", "DecideRefusedSubjectChanged",
                      "ReviewRefusedSubjectChanged"}
          THEN {"StaleRefused"} ELSE {})
    \cup (IF arm = "DecideAtDeadline" THEN {"DecideExpired"} ELSE {})
    \cup (IF arm = "DecideRefusedNotOpen" /\ phase = "Withdrawn"
          THEN {"DecideRefusedWithdrawn"} ELSE {})
    \cup (IF arm = "DecideRefusedSelfApproval" THEN {"SelfApprovalRefused"} ELSE {})
    \cup (IF arm = "RecordExecutedReplayed" /\ audit_committed THEN {"RecordReplayed"} ELSE {})
    \cup (IF arm \in {"HoldReplayed", "HoldConflict"} THEN {arm} ELSE {})
    \cup (IF arm = "ExpireApprovedSettlementOwed" THEN {"ExpiryHeldOff"} ELSE {})
    \cup (IF arm = "ReleaseExecutionAtDeadline" THEN {"LateRelease"} ELSE {})
    \cup (IF arm \in {"AuthorizeExecutionAtDeadline", "AuthorizeExecutionRefusedSettlementOwed"}
          /\ deadline_at_ms <= in.now_ms THEN {"LateAuthorizeRefused"} ELSE {})
    \cup (IF arm = "DecideRefusedDecidedBeforePresentation"
          THEN {"DecidedBeforePresentationRefused"} ELSE {})
    \cup (IF arm = "DecideApproved" /\ AuditFirstShown(in) # None
              /\ in.observed_at_ms = AuditTimeOf(AuditFirstShown(in))
          THEN {"ApprovedAtThePresentation"} ELSE {})
    \cup (IF arm = "AuthorizeExecutionRefusedApproverRevoked"
          THEN {"ApproverRevokedRefused"} ELSE {})
    \cup (IF arm = "AuthorizeExecutionRefusedRevokedSettlementOwed"
          THEN {"RevokedSettlementOwed"} ELSE {})
    \cup (IF arm = "SettleReplyRefusedOther" THEN {"ReplyRefused"} ELSE {})
    \cup (IF arm = "PresentToApprover" /\ ~in.complete THEN {"LinkedPresented"} ELSE {})
    \cup (IF arm = "DecideRefusedPresentationIncomplete"
              /\ in.carried_presentation_at_ms # None
              /\ AuditCountedCarried(in) = None
          THEN {"UncountedCarriedRefused"} ELSE {})

\* Every wrapper ends with this step: the step properties it broke, the
\* marks it left and the earliest approver presentation accepted.
AuditStep(kind, arm, in) ==
    /\ audit_broken' = audit_broken \cup AuditBreaks(kind, arm, in)
    /\ audit_seen' = audit_seen \cup AuditMarks(arm, in)
    /\ audit_first_presented' = AuditFirstPresentedAfter(kind, in)
    /\ UNCHANGED audit_committed

\* --- the owner's commit -----------------------------------------------

\* The owner commits the held request under the outstanding permit, once.
AuditCommit ==
    /\ ~audit_committed
    /\ phase = "Approved"
    /\ permit_issued
    /\ audit_committed' = TRUE
    /\ UNCHANGED << vars, audit_broken, audit_seen, audit_first_presented >>

\* --- one wrapper per generated arm (a per-phase arm's phases share one) -
\* The owner never asks for, releases or refuses a permit after its commit.

AuditHoldHuman(in) ==
    /\ HoldArm(HoldHuman, in)
    /\ AuditStep("Hold", "HoldHuman", in)

AuditHoldReview(in) ==
    /\ HoldArm(HoldReview, in)
    /\ AuditStep("Hold", "HoldReview", in)

AuditHoldRefusedWindow(in) ==
    /\ HoldArm(HoldRefusedWindow, in)
    /\ AuditStep("Hold", "HoldRefusedWindow", in)

AuditHoldRefusedSelfReview(in) ==
    /\ HoldArm(HoldRefusedSelfReview, in)
    /\ AuditStep("Hold", "HoldRefusedSelfReview", in)

AuditHoldReplayed(in) ==
    /\ \/ HoldArm(HoldReplayedOpen, in)
       \/ HoldArm(HoldReplayedApproved, in)
       \/ HoldArm(HoldReplayedRejected, in)
       \/ HoldArm(HoldReplayedExpired, in)
       \/ HoldArm(HoldReplayedWithdrawn, in)
       \/ HoldArm(HoldReplayedExecuted, in)
       \/ HoldArm(HoldReplayedExecutionRefused, in)
    /\ AuditStep("Hold", "HoldReplayed", in)

AuditHoldConflict(in) ==
    /\ \/ HoldArm(HoldConflictOpen, in)
       \/ HoldArm(HoldConflictApproved, in)
       \/ HoldArm(HoldConflictRejected, in)
       \/ HoldArm(HoldConflictExpired, in)
       \/ HoldArm(HoldConflictWithdrawn, in)
       \/ HoldArm(HoldConflictExecuted, in)
       \/ HoldArm(HoldConflictExecutionRefused, in)
    /\ AuditStep("Hold", "HoldConflict", in)

AuditPresentAtDeadline(in) ==
    /\ PresentArm(PresentAtDeadline, in)
    /\ AuditStep("Present", "PresentAtDeadline", in)

AuditPresentRefusedSubjectChanged(in) ==
    /\ PresentArm(PresentRefusedSubjectChanged, in)
    /\ AuditStep("Present", "PresentRefusedSubjectChanged", in)

AuditPresentRefusedIncomplete(in) ==
    /\ PresentArm(PresentRefusedIncomplete, in)
    /\ AuditStep("Present", "PresentRefusedIncomplete", in)

AuditPresentToApprover(in) ==
    /\ PresentArm(PresentToApprover, in)
    /\ AuditStep("Present", "PresentToApprover", in)

AuditPresentRefusedUntimed(in) ==
    /\ PresentArm(PresentRefusedUntimed, in)
    /\ AuditStep("Present", "PresentRefusedUntimed", in)

AuditPresentRefusedWrongApproverAudience(in) ==
    /\ PresentArm(PresentRefusedWrongApproverAudience, in)
    /\ AuditStep("Present", "PresentRefusedWrongApproverAudience", in)

AuditPresentToReviewer(in) ==
    /\ PresentArm(PresentToReviewer, in)
    /\ AuditStep("Present", "PresentToReviewer", in)

AuditPresentRefusedWrongReviewerAudience(in) ==
    /\ PresentArm(PresentRefusedWrongReviewerAudience, in)
    /\ AuditStep("Present", "PresentRefusedWrongReviewerAudience", in)

AuditPresentRefusedNotOpen(in) ==
    /\ \/ PresentArm(PresentRefusedNotOpenApproved, in)
       \/ PresentArm(PresentRefusedNotOpenRejected, in)
       \/ PresentArm(PresentRefusedNotOpenExpired, in)
       \/ PresentArm(PresentRefusedNotOpenWithdrawn, in)
       \/ PresentArm(PresentRefusedNotOpenExecuted, in)
       \/ PresentArm(PresentRefusedNotOpenExecutionRefused, in)
    /\ AuditStep("Present", "PresentRefusedNotOpen", in)

AuditDecideAtDeadline(in) ==
    /\ DecideArm(DecideAtDeadline, in)
    /\ AuditStep("Decide", "DecideAtDeadline", in)

AuditDecideRefusedReviewStage(in) ==
    /\ DecideArm(DecideRefusedReviewStage, in)
    /\ AuditStep("Decide", "DecideRefusedReviewStage", in)

AuditDecideRefusedEvidenceRequired(in) ==
    /\ DecideArm(DecideRefusedEvidenceRequired, in)
    /\ AuditStep("Decide", "DecideRefusedEvidenceRequired", in)

AuditDecideRefusedSubjectChanged(in) ==
    /\ DecideArm(DecideRefusedSubjectChanged, in)
    /\ AuditStep("Decide", "DecideRefusedSubjectChanged", in)

AuditDecideRefusedNotEligible(in) ==
    /\ DecideArm(DecideRefusedNotEligible, in)
    /\ AuditStep("Decide", "DecideRefusedNotEligible", in)

AuditDecideRefusedSelfApproval(in) ==
    /\ DecideArm(DecideRefusedSelfApproval, in)
    /\ AuditStep("Decide", "DecideRefusedSelfApproval", in)

AuditDecideRefusedPresentationIncomplete(in) ==
    /\ DecideArm(DecideRefusedPresentationIncomplete, in)
    /\ AuditStep("Decide", "DecideRefusedPresentationIncomplete", in)

AuditDecideRefusedDecidedBeforePresentation(in) ==
    /\ DecideArm(DecideRefusedDecidedBeforePresentation, in)
    /\ AuditStep("Decide", "DecideRefusedDecidedBeforePresentation", in)

AuditDecideApproved(in) ==
    /\ DecideArm(DecideApproved, in)
    /\ AuditStep("Decide", "DecideApproved", in)

AuditDecideRejected(in) ==
    /\ DecideArm(DecideRejected, in)
    /\ AuditStep("Decide", "DecideRejected", in)

AuditDecideRefusedNotOpen(in) ==
    /\ \/ DecideArm(DecideRefusedNotOpenApproved, in)
       \/ DecideArm(DecideRefusedNotOpenRejected, in)
       \/ DecideArm(DecideRefusedNotOpenExpired, in)
       \/ DecideArm(DecideRefusedNotOpenWithdrawn, in)
       \/ DecideArm(DecideRefusedNotOpenExecuted, in)
       \/ DecideArm(DecideRefusedNotOpenExecutionRefused, in)
    /\ AuditStep("Decide", "DecideRefusedNotOpen", in)

AuditReviewAtDeadline(in) ==
    /\ ReviewArm(ReviewAtDeadline, in)
    /\ AuditStep("Review", "ReviewAtDeadline", in)

AuditReviewRefusedHumanStage(in) ==
    /\ ReviewArm(ReviewRefusedHumanStage, in)
    /\ AuditStep("Review", "ReviewRefusedHumanStage", in)

AuditReviewRefusedWrongReviewer(in) ==
    /\ ReviewArm(ReviewRefusedWrongReviewer, in)
    /\ AuditStep("Review", "ReviewRefusedWrongReviewer", in)

AuditReviewRefusedEvidenceRequired(in) ==
    /\ ReviewArm(ReviewRefusedEvidenceRequired, in)
    /\ AuditStep("Review", "ReviewRefusedEvidenceRequired", in)

AuditReviewRefusedSubjectChanged(in) ==
    /\ ReviewArm(ReviewRefusedSubjectChanged, in)
    /\ AuditStep("Review", "ReviewRefusedSubjectChanged", in)

AuditReviewRefusedPresentationIncomplete(in) ==
    /\ ReviewArm(ReviewRefusedPresentationIncomplete, in)
    /\ AuditStep("Review", "ReviewRefusedPresentationIncomplete", in)

AuditReviewAllowed(in) ==
    /\ ReviewArm(ReviewAllowed, in)
    /\ AuditStep("Review", "ReviewAllowed", in)

AuditReviewDenied(in) ==
    /\ ReviewArm(ReviewDenied, in)
    /\ AuditStep("Review", "ReviewDenied", in)

AuditReviewEscalated(in) ==
    /\ ReviewArm(ReviewEscalated, in)
    /\ AuditStep("Review", "ReviewEscalated", in)

AuditReviewRefusedNotOpen(in) ==
    /\ \/ ReviewArm(ReviewRefusedNotOpenApproved, in)
       \/ ReviewArm(ReviewRefusedNotOpenRejected, in)
       \/ ReviewArm(ReviewRefusedNotOpenExpired, in)
       \/ ReviewArm(ReviewRefusedNotOpenWithdrawn, in)
       \/ ReviewArm(ReviewRefusedNotOpenExecuted, in)
       \/ ReviewArm(ReviewRefusedNotOpenExecutionRefused, in)
    /\ AuditStep("Review", "ReviewRefusedNotOpen", in)

AuditWithdrawAtDeadline(in) ==
    /\ WithdrawArm(WithdrawAtDeadline, in)
    /\ AuditStep("Withdraw", "WithdrawAtDeadline", in)

AuditWithdrawByHost(in) ==
    /\ WithdrawArm(WithdrawByHost, in)
    /\ AuditStep("Withdraw", "WithdrawByHost", in)

AuditWithdrawByRequester(in) ==
    /\ WithdrawArm(WithdrawByRequester, in)
    /\ AuditStep("Withdraw", "WithdrawByRequester", in)

AuditWithdrawRefusedNotRequester(in) ==
    /\ WithdrawArm(WithdrawRefusedNotRequester, in)
    /\ AuditStep("Withdraw", "WithdrawRefusedNotRequester", in)

AuditWithdrawRefusedNotOpen(in) ==
    /\ \/ WithdrawArm(WithdrawRefusedNotOpenApproved, in)
       \/ WithdrawArm(WithdrawRefusedNotOpenRejected, in)
       \/ WithdrawArm(WithdrawRefusedNotOpenExpired, in)
       \/ WithdrawArm(WithdrawRefusedNotOpenWithdrawn, in)
       \/ WithdrawArm(WithdrawRefusedNotOpenExecuted, in)
       \/ WithdrawArm(WithdrawRefusedNotOpenExecutionRefused, in)
    /\ AuditStep("Withdraw", "WithdrawRefusedNotOpen", in)

AuditExpireOpenDue(in) ==
    /\ ExpireArm(ExpireOpenDue, in)
    /\ AuditStep("Expire", "ExpireOpenDue", in)

AuditExpireOpenNotDue(in) ==
    /\ ExpireArm(ExpireOpenNotDue, in)
    /\ AuditStep("Expire", "ExpireOpenNotDue", in)

AuditExpireApprovedDue(in) ==
    /\ ExpireArm(ExpireApprovedDue, in)
    /\ AuditStep("Expire", "ExpireApprovedDue", in)

AuditExpireApprovedSettlementOwed(in) ==
    /\ ExpireArm(ExpireApprovedSettlementOwed, in)
    /\ AuditStep("Expire", "ExpireApprovedSettlementOwed", in)

AuditExpireApprovedNotDue(in) ==
    /\ ExpireArm(ExpireApprovedNotDue, in)
    /\ AuditStep("Expire", "ExpireApprovedNotDue", in)

AuditExpireSettled(in) ==
    /\ \/ ExpireArm(ExpireSettledRejected, in)
       \/ ExpireArm(ExpireSettledExpired, in)
       \/ ExpireArm(ExpireSettledWithdrawn, in)
       \/ ExpireArm(ExpireSettledExecuted, in)
       \/ ExpireArm(ExpireSettledExecutionRefused, in)
    /\ AuditStep("Expire", "ExpireSettled", in)

\* These are the generated planner actions. The model exposes the selected
\* arm. The Rust tests check its emitted effect and decision id.
AuditPlanInspectReceipt ==
    /\ PlanInspectReceipt
    /\ AuditStep("PlanExecutor", "PlanInspectReceipt", AuditNoInput)

AuditPlanSeekAuthorization ==
    /\ PlanSeekAuthorization
    /\ AuditStep("PlanExecutor", "PlanSeekAuthorization", AuditNoInput)

AuditPlanDeliverNotice ==
    /\ \/ PlanDeliverNoticeRejected
       \/ PlanDeliverNoticeExpired
       \/ PlanDeliverNoticeWithdrawn
       \/ PlanDeliverNoticeExecuted
       \/ PlanDeliverNoticeExecutionRefused
    /\ AuditStep("PlanExecutor", "PlanDeliverNotice", AuditNoInput)

AuditPlanIdle ==
    /\ \/ PlanIdleOpen
       \/ PlanIdleRejected
       \/ PlanIdleExpired
       \/ PlanIdleWithdrawn
       \/ PlanIdleExecuted
       \/ PlanIdleExecutionRefused
    /\ AuditStep("PlanExecutor", "PlanIdle", AuditNoInput)

AuditAuthorizeExecution(in) ==
    /\ ~audit_committed
    /\ AuthorizeExecutionArm(AuthorizeExecution, in)
    /\ AuditStep("AuthorizeExecution", "AuthorizeExecution", in)

AuditAuthorizeExecutionAtDeadline(in) ==
    /\ ~audit_committed
    /\ AuthorizeExecutionArm(AuthorizeExecutionAtDeadline, in)
    /\ AuditStep("AuthorizeExecution", "AuthorizeExecutionAtDeadline", in)

AuditAuthorizeExecutionRefusedSettlementOwed(in) ==
    /\ ~audit_committed
    /\ AuthorizeExecutionArm(AuthorizeExecutionRefusedSettlementOwed, in)
    /\ AuditStep("AuthorizeExecution", "AuthorizeExecutionRefusedSettlementOwed", in)

AuditAuthorizeExecutionRefusedBinding(in) ==
    /\ ~audit_committed
    /\ AuthorizeExecutionArm(AuthorizeExecutionRefusedBinding, in)
    /\ AuditStep("AuthorizeExecution", "AuthorizeExecutionRefusedBinding", in)

AuditAuthorizeExecutionRefusedNotApproved(in) ==
    /\ ~audit_committed
    /\ \/ AuthorizeExecutionArm(AuthorizeExecutionRefusedNotApprovedOpen, in)
       \/ AuthorizeExecutionArm(AuthorizeExecutionRefusedNotApprovedRejected, in)
       \/ AuthorizeExecutionArm(AuthorizeExecutionRefusedNotApprovedExpired, in)
       \/ AuthorizeExecutionArm(AuthorizeExecutionRefusedNotApprovedWithdrawn, in)
       \/ AuthorizeExecutionArm(AuthorizeExecutionRefusedNotApprovedExecuted, in)
       \/ AuthorizeExecutionArm(AuthorizeExecutionRefusedNotApprovedExecutionRefused, in)
    /\ AuditStep("AuthorizeExecution", "AuthorizeExecutionRefusedNotApproved", in)

AuditAuthorizeExecutionRefusedApproverRevoked(in) ==
    /\ ~audit_committed
    /\ AuthorizeExecutionArm(AuthorizeExecutionRefusedApproverRevoked, in)
    /\ AuditStep("AuthorizeExecution", "AuthorizeExecutionRefusedApproverRevoked", in)

AuditAuthorizeExecutionRefusedRevokedSettlementOwed(in) ==
    /\ ~audit_committed
    /\ AuthorizeExecutionArm(AuthorizeExecutionRefusedRevokedSettlementOwed, in)
    /\ AuditStep("AuthorizeExecution", "AuthorizeExecutionRefusedRevokedSettlementOwed", in)

AuditAwaitExecutionReceipt(in) ==
    /\ ObserveExecutionArm(AwaitExecutionReceipt, in)
    /\ AuditStep("ObserveExecution", "AwaitExecutionReceipt", in)

AuditObservationRefusedNotAuthorized(in) ==
    /\ ObserveExecutionArm(ObservationRefusedNotAuthorized, in)
    /\ AuditStep("ObserveExecution", "ObservationRefusedNotAuthorized", in)

AuditObservationRefusedNotApproved(in) ==
    /\ \/ ObserveExecutionArm(ObservationRefusedNotApprovedOpen, in)
       \/ ObserveExecutionArm(ObservationRefusedNotApprovedRejected, in)
       \/ ObserveExecutionArm(ObservationRefusedNotApprovedExpired, in)
       \/ ObserveExecutionArm(ObservationRefusedNotApprovedWithdrawn, in)
       \/ ObserveExecutionArm(ObservationRefusedNotApprovedExecuted, in)
       \/ ObserveExecutionArm(ObservationRefusedNotApprovedExecutionRefused, in)
    /\ AuditStep("ObserveExecution", "ObservationRefusedNotApproved", in)

AuditExecutionObservationMismatch(in) ==
    /\ ObserveExecutionArm(ExecutionObservationMismatch, in)
    /\ AuditStep("ObserveExecution", "ExecutionObservationMismatch", in)

AuditReleaseExecution(in) ==
    /\ ObserveExecutionArm(ReleaseExecution, in)
    /\ AuditStep("ObserveExecution", "ReleaseExecution", in)

AuditReleaseExecutionAtDeadline(in) ==
    /\ ObserveExecutionArm(ReleaseExecutionAtDeadline, in)
    /\ AuditStep("ObserveExecution", "ReleaseExecutionAtDeadline", in)

AuditReleaseExecutionRefusedNotAuthorized(in) ==
    /\ ObserveExecutionArm(ReleaseExecutionRefusedNotAuthorized, in)
    /\ AuditStep("ObserveExecution", "ReleaseExecutionRefusedNotAuthorized", in)

AuditReleaseExecutionRefusedNotApproved(in) ==
    /\ \/ ObserveExecutionArm(ReleaseExecutionRefusedNotApprovedOpen, in)
       \/ ObserveExecutionArm(ReleaseExecutionRefusedNotApprovedRejected, in)
       \/ ObserveExecutionArm(ReleaseExecutionRefusedNotApprovedExpired, in)
       \/ ObserveExecutionArm(ReleaseExecutionRefusedNotApprovedWithdrawn, in)
       \/ ObserveExecutionArm(ReleaseExecutionRefusedNotApprovedExecuted, in)
       \/ ObserveExecutionArm(ReleaseExecutionRefusedNotApprovedExecutionRefused, in)
    /\ AuditStep("ObserveExecution", "ReleaseExecutionRefusedNotApproved", in)

AuditRecordExecuted(in) ==
    /\ ObserveExecutionArm(RecordExecuted, in)
    /\ AuditStep("ObserveExecution", "RecordExecuted", in)

AuditRecordExecutedRefusedNotAuthorized(in) ==
    /\ ObserveExecutionArm(RecordExecutedRefusedNotAuthorized, in)
    /\ AuditStep("ObserveExecution", "RecordExecutedRefusedNotAuthorized", in)

AuditRecordExecutedRefusedBinding(in) ==
    /\ ObserveExecutionArm(RecordExecutedRefusedBinding, in)
    /\ AuditStep("ObserveExecution", "RecordExecutedRefusedBinding", in)

AuditRecordExecutedReplayed(in) ==
    /\ ObserveExecutionArm(RecordExecutedReplayed, in)
    /\ AuditStep("ObserveExecution", "RecordExecutedReplayed", in)

AuditRecordExecutedReplayRefusedBinding(in) ==
    /\ ObserveExecutionArm(RecordExecutedReplayRefusedBinding, in)
    /\ AuditStep("ObserveExecution", "RecordExecutedReplayRefusedBinding", in)

AuditRecordExecutedRefusedNotApproved(in) ==
    /\ \/ ObserveExecutionArm(RecordExecutedRefusedNotApprovedOpen, in)
       \/ ObserveExecutionArm(RecordExecutedRefusedNotApprovedRejected, in)
       \/ ObserveExecutionArm(RecordExecutedRefusedNotApprovedExpired, in)
       \/ ObserveExecutionArm(RecordExecutedRefusedNotApprovedWithdrawn, in)
       \/ ObserveExecutionArm(RecordExecutedRefusedNotApprovedExecutionRefused, in)
    /\ AuditStep("ObserveExecution", "RecordExecutedRefusedNotApproved", in)

AuditCloseRefused(in) ==
    /\ ObserveExecutionArm(CloseRefused, in)
    /\ AuditStep("ObserveExecution", "CloseRefused", in)

AuditCloseRefusedWithPermit(in) ==
    /\ ObserveExecutionArm(CloseRefusedWithPermit, in)
    /\ AuditStep("ObserveExecution", "CloseRefusedWithPermit", in)

AuditCloseRefusedAtDeadline(in) ==
    /\ ObserveExecutionArm(CloseRefusedAtDeadline, in)
    /\ AuditStep("ObserveExecution", "CloseRefusedAtDeadline", in)

AuditCloseRefusedNotApproved(in) ==
    /\ \/ ObserveExecutionArm(CloseRefusedNotApprovedOpen, in)
       \/ ObserveExecutionArm(CloseRefusedNotApprovedRejected, in)
       \/ ObserveExecutionArm(CloseRefusedNotApprovedExpired, in)
       \/ ObserveExecutionArm(CloseRefusedNotApprovedWithdrawn, in)
       \/ ObserveExecutionArm(CloseRefusedNotApprovedExecuted, in)
       \/ ObserveExecutionArm(CloseRefusedNotApprovedExecutionRefused, in)
    /\ AuditStep("ObserveExecution", "CloseRefusedNotApproved", in)

AuditSettleNoticeDelivered(in) ==
    /\ \/ SettleNoticeArm(SettleNoticeDeliveredRejected, in)
       \/ SettleNoticeArm(SettleNoticeDeliveredExpired, in)
       \/ SettleNoticeArm(SettleNoticeDeliveredWithdrawn, in)
       \/ SettleNoticeArm(SettleNoticeDeliveredExecuted, in)
       \/ SettleNoticeArm(SettleNoticeDeliveredExecutionRefused, in)
    /\ AuditStep("SettleNotice", "SettleNoticeDelivered", in)

AuditSettleNoticeFailed(in) ==
    /\ \/ SettleNoticeArm(SettleNoticeFailedRejected, in)
       \/ SettleNoticeArm(SettleNoticeFailedExpired, in)
       \/ SettleNoticeArm(SettleNoticeFailedWithdrawn, in)
       \/ SettleNoticeArm(SettleNoticeFailedExecuted, in)
       \/ SettleNoticeArm(SettleNoticeFailedExecutionRefused, in)
    /\ AuditStep("SettleNotice", "SettleNoticeFailed", in)

AuditSettleNoticeReplayed(in) ==
    /\ \/ SettleNoticeArm(SettleNoticeReplayedRejected, in)
       \/ SettleNoticeArm(SettleNoticeReplayedExpired, in)
       \/ SettleNoticeArm(SettleNoticeReplayedWithdrawn, in)
       \/ SettleNoticeArm(SettleNoticeReplayedExecuted, in)
       \/ SettleNoticeArm(SettleNoticeReplayedExecutionRefused, in)
    /\ AuditStep("SettleNotice", "SettleNoticeReplayed", in)

AuditSettleNoticeRefused(in) ==
    /\ \/ SettleNoticeArm(SettleNoticeRefusedRejected, in)
       \/ SettleNoticeArm(SettleNoticeRefusedExpired, in)
       \/ SettleNoticeArm(SettleNoticeRefusedWithdrawn, in)
       \/ SettleNoticeArm(SettleNoticeRefusedExecuted, in)
       \/ SettleNoticeArm(SettleNoticeRefusedExecutionRefused, in)
    /\ AuditStep("SettleNotice", "SettleNoticeRefused", in)

AuditSettleNoticeRefusedNotEnded(in) ==
    /\ \/ SettleNoticeArm(SettleNoticeRefusedNotEndedOpen, in)
       \/ SettleNoticeArm(SettleNoticeRefusedNotEndedApproved, in)
    /\ AuditStep("SettleNotice", "SettleNoticeRefusedNotEnded", in)

AuditOweCleanup ==
    /\ OweCleanup
    /\ AuditStep("OweCleanup", "OweCleanup", AuditNoInput)

AuditOweCleanupReplayed ==
    /\ OweCleanupReplayed
    /\ AuditStep("OweCleanup", "OweCleanupReplayed", AuditNoInput)

AuditOweCleanupRefusedNotAuthorized ==
    /\ OweCleanupRefusedNotAuthorized
    /\ AuditStep("OweCleanup", "OweCleanupRefusedNotAuthorized", AuditNoInput)

AuditOweCleanupRefusedNotApproved ==
    /\ \/ OweCleanupRefusedNotApprovedOpen
       \/ OweCleanupRefusedNotApprovedRejected
       \/ OweCleanupRefusedNotApprovedExpired
       \/ OweCleanupRefusedNotApprovedWithdrawn
       \/ OweCleanupRefusedNotApprovedExecuted
       \/ OweCleanupRefusedNotApprovedExecutionRefused
    /\ AuditStep("OweCleanup", "OweCleanupRefusedNotApproved", AuditNoInput)

AuditSettleCleanup ==
    /\ \/ SettleCleanupExecuted
       \/ SettleCleanupExecutionRefused
       \/ SettleCleanupExpired
    /\ AuditStep("SettleCleanup", "SettleCleanup", AuditNoInput)

AuditSettleCleanupRefusedNotOwed ==
    /\ \/ SettleCleanupRefusedNotOwedRejected
       \/ SettleCleanupRefusedNotOwedExpired
       \/ SettleCleanupRefusedNotOwedWithdrawn
       \/ SettleCleanupRefusedNotOwedExecuted
       \/ SettleCleanupRefusedNotOwedExecutionRefused
    /\ AuditStep("SettleCleanup", "SettleCleanupRefusedNotOwed", AuditNoInput)

AuditSettleCleanupRefusedNotEnded ==
    /\ \/ SettleCleanupRefusedNotEndedOpen
       \/ SettleCleanupRefusedNotEndedApproved
    /\ AuditStep("SettleCleanup", "SettleCleanupRefusedNotEnded", AuditNoInput)

AuditSettleReply(in) ==
    /\ SettleReplyArm(SettleReply, in)
    /\ AuditStep("SettleReply", "SettleReply", in)

AuditSettleReplyReplayed(in) ==
    /\ SettleReplyArm(SettleReplyReplayed, in)
    /\ AuditStep("SettleReply", "SettleReplyReplayed", in)

AuditSettleReplyRefusedOther(in) ==
    /\ SettleReplyArm(SettleReplyRefusedOther, in)
    /\ AuditStep("SettleReply", "SettleReplyRefusedOther", in)

AuditSettleReplyRefusedNotExecuted(in) ==
    /\ \/ SettleReplyArm(SettleReplyRefusedNotExecutedOpen, in)
       \/ SettleReplyArm(SettleReplyRefusedNotExecutedApproved, in)
       \/ SettleReplyArm(SettleReplyRefusedNotExecutedRejected, in)
       \/ SettleReplyArm(SettleReplyRefusedNotExecutedExpired, in)
       \/ SettleReplyArm(SettleReplyRefusedNotExecutedWithdrawn, in)
       \/ SettleReplyArm(SettleReplyRefusedNotExecutedExecutionRefused, in)
    /\ AuditStep("SettleReply", "SettleReplyRefusedNotExecuted", in)

AuditNext ==
    \/ \E in \in AuditHoldInputs : AuditHoldHuman(in)
    \/ \E in \in AuditHoldInputs : AuditHoldReview(in)
    \/ \E in \in AuditHoldInputs : AuditHoldRefusedWindow(in)
    \/ \E in \in AuditHoldInputs : AuditHoldRefusedSelfReview(in)
    \/ \E in \in AuditHoldInputs : AuditHoldReplayed(in)
    \/ \E in \in AuditHoldInputs : AuditHoldConflict(in)
    \/ \E in \in AuditPresentInputs : AuditPresentAtDeadline(in)
    \/ \E in \in AuditPresentInputs : AuditPresentRefusedSubjectChanged(in)
    \/ \E in \in AuditPresentInputs : AuditPresentRefusedIncomplete(in)
    \/ \E in \in AuditPresentInputs : AuditPresentToApprover(in)
    \/ \E in \in AuditPresentInputs : AuditPresentRefusedUntimed(in)
    \/ \E in \in AuditPresentInputs : AuditPresentRefusedWrongApproverAudience(in)
    \/ \E in \in AuditPresentInputs : AuditPresentToReviewer(in)
    \/ \E in \in AuditPresentInputs : AuditPresentRefusedWrongReviewerAudience(in)
    \/ \E in \in AuditPresentInputs : AuditPresentRefusedNotOpen(in)
    \/ \E in \in AuditDecideInputs : AuditDecideAtDeadline(in)
    \/ \E in \in AuditDecideInputs : AuditDecideRefusedReviewStage(in)
    \/ \E in \in AuditDecideInputs : AuditDecideRefusedEvidenceRequired(in)
    \/ \E in \in AuditDecideInputs : AuditDecideRefusedSubjectChanged(in)
    \/ \E in \in AuditDecideInputs : AuditDecideRefusedNotEligible(in)
    \/ \E in \in AuditDecideInputs : AuditDecideRefusedSelfApproval(in)
    \/ \E in \in AuditDecideInputs : AuditDecideRefusedPresentationIncomplete(in)
    \/ \E in \in AuditDecideInputs : AuditDecideRefusedDecidedBeforePresentation(in)
    \/ \E in \in AuditDecideInputs : AuditDecideApproved(in)
    \/ \E in \in AuditDecideInputs : AuditDecideRejected(in)
    \/ \E in \in AuditDecideInputs : AuditDecideRefusedNotOpen(in)
    \/ \E in \in AuditReviewInputs : AuditReviewAtDeadline(in)
    \/ \E in \in AuditReviewInputs : AuditReviewRefusedHumanStage(in)
    \/ \E in \in AuditReviewInputs : AuditReviewRefusedWrongReviewer(in)
    \/ \E in \in AuditReviewInputs : AuditReviewRefusedEvidenceRequired(in)
    \/ \E in \in AuditReviewInputs : AuditReviewRefusedSubjectChanged(in)
    \/ \E in \in AuditReviewInputs : AuditReviewRefusedPresentationIncomplete(in)
    \/ \E in \in AuditReviewInputs : AuditReviewAllowed(in)
    \/ \E in \in AuditReviewInputs : AuditReviewDenied(in)
    \/ \E in \in AuditReviewInputs : AuditReviewEscalated(in)
    \/ \E in \in AuditReviewInputs : AuditReviewRefusedNotOpen(in)
    \/ \E in \in AuditWithdrawInputs : AuditWithdrawAtDeadline(in)
    \/ \E in \in AuditWithdrawInputs : AuditWithdrawByHost(in)
    \/ \E in \in AuditWithdrawInputs : AuditWithdrawByRequester(in)
    \/ \E in \in AuditWithdrawInputs : AuditWithdrawRefusedNotRequester(in)
    \/ \E in \in AuditWithdrawInputs : AuditWithdrawRefusedNotOpen(in)
    \/ \E in \in AuditClockInputs : AuditExpireOpenDue(in)
    \/ \E in \in AuditClockInputs : AuditExpireOpenNotDue(in)
    \/ \E in \in AuditClockInputs : AuditExpireApprovedDue(in)
    \/ \E in \in AuditClockInputs : AuditExpireApprovedSettlementOwed(in)
    \/ \E in \in AuditClockInputs : AuditExpireApprovedNotDue(in)
    \/ \E in \in AuditClockInputs : AuditExpireSettled(in)
    \/ AuditPlanInspectReceipt
    \/ AuditPlanSeekAuthorization
    \/ AuditPlanDeliverNotice
    \/ AuditPlanIdle
    \/ \E in \in AuditAuthorizeInputs : AuditAuthorizeExecution(in)
    \/ \E in \in AuditAuthorizeInputs : AuditAuthorizeExecutionAtDeadline(in)
    \/ \E in \in AuditAuthorizeInputs : AuditAuthorizeExecutionRefusedSettlementOwed(in)
    \/ \E in \in AuditAuthorizeInputs : AuditAuthorizeExecutionRefusedBinding(in)
    \/ \E in \in AuditAuthorizeInputs : AuditAuthorizeExecutionRefusedNotApproved(in)
    \/ \E in \in AuditAuthorizeInputs : AuditAuthorizeExecutionRefusedApproverRevoked(in)
    \/ \E in \in AuditAuthorizeInputs : AuditAuthorizeExecutionRefusedRevokedSettlementOwed(in)
    \/ \E in \in AuditExecutionInputs : AuditAwaitExecutionReceipt(in)
    \/ \E in \in AuditExecutionInputs : AuditObservationRefusedNotAuthorized(in)
    \/ \E in \in AuditExecutionInputs : AuditObservationRefusedNotApproved(in)
    \/ \E in \in AuditExecutionInputs : AuditExecutionObservationMismatch(in)
    \/ \E in \in AuditExecutionInputs : AuditReleaseExecution(in)
    \/ \E in \in AuditExecutionInputs : AuditReleaseExecutionAtDeadline(in)
    \/ \E in \in AuditExecutionInputs : AuditReleaseExecutionRefusedNotAuthorized(in)
    \/ \E in \in AuditExecutionInputs : AuditReleaseExecutionRefusedNotApproved(in)
    \/ \E in \in AuditExecutionInputs : AuditRecordExecuted(in)
    \/ \E in \in AuditExecutionInputs : AuditRecordExecutedRefusedNotAuthorized(in)
    \/ \E in \in AuditExecutionInputs : AuditRecordExecutedRefusedBinding(in)
    \/ \E in \in AuditExecutionInputs : AuditRecordExecutedReplayed(in)
    \/ \E in \in AuditExecutionInputs : AuditRecordExecutedReplayRefusedBinding(in)
    \/ \E in \in AuditExecutionInputs : AuditRecordExecutedRefusedNotApproved(in)
    \/ \E in \in AuditExecutionInputs : AuditCloseRefused(in)
    \/ \E in \in AuditExecutionInputs : AuditCloseRefusedWithPermit(in)
    \/ \E in \in AuditExecutionInputs : AuditCloseRefusedAtDeadline(in)
    \/ \E in \in AuditExecutionInputs : AuditCloseRefusedNotApproved(in)
    \/ \E in \in AuditNoticeInputs : AuditSettleNoticeDelivered(in)
    \/ \E in \in AuditNoticeInputs : AuditSettleNoticeFailed(in)
    \/ \E in \in AuditNoticeInputs : AuditSettleNoticeReplayed(in)
    \/ \E in \in AuditNoticeInputs : AuditSettleNoticeRefused(in)
    \/ \E in \in AuditNoticeInputs : AuditSettleNoticeRefusedNotEnded(in)
    \/ AuditOweCleanup
    \/ AuditOweCleanupReplayed
    \/ AuditOweCleanupRefusedNotAuthorized
    \/ AuditOweCleanupRefusedNotApproved
    \/ AuditSettleCleanup
    \/ AuditSettleCleanupRefusedNotOwed
    \/ AuditSettleCleanupRefusedNotEnded
    \/ \E in \in AuditReplyInputs : AuditSettleReply(in)
    \/ \E in \in AuditReplyInputs : AuditSettleReplyReplayed(in)
    \/ \E in \in AuditReplyInputs : AuditSettleReplyRefusedOther(in)
    \/ \E in \in AuditReplyInputs : AuditSettleReplyRefusedNotExecuted(in)
    \/ AuditCommit

AuditSpec == AuditInit /\ [][AuditNext]_<<vars, auditVars>>

AuditStateConstraint == model_step_count <= AuditMaxSteps

\* --- properties ---------------------------------------------------------

AuditTerminalsLatch == "TerminalsLatch" \notin audit_broken
AuditApprovalIsAttested == "ApprovalIsAttested" \notin audit_broken
AuditRejectionIsAttested == "RejectionIsAttested" \notin audit_broken
AuditExecutedOnlyFromApprovedWithHeldBinding ==
    "ExecutedOnlyFromApprovedWithHeldBinding" \notin audit_broken
AuditExpiryOnlyAtTheDeadline == "ExpiryOnlyAtTheDeadline" \notin audit_broken
AuditApprovedExpiresOnlyWithoutPermit == "ApprovedExpiresOnlyWithoutPermit" \notin audit_broken
AuditWithdrawOnlyOpenByRequesterOrHost == "WithdrawOnlyOpenByRequesterOrHost" \notin audit_broken
AuditSealedFieldsNeverChange == "SealedFieldsNeverChange" \notin audit_broken
AuditNoticeOwedOnceAtTheEnd == "NoticeOwedOnceAtTheEnd" \notin audit_broken
AuditNoPermitAtOrAfterDeadline == "NoPermitAtOrAfterDeadline" \notin audit_broken
AuditReleaseClearsPermit == "ReleaseClearsPermit" \notin audit_broken
AuditDecisionFollowsPresentation == "DecisionFollowsPresentation" \notin audit_broken
AuditPermitOnlyForCurrentApprover == "PermitOnlyForCurrentApprover" \notin audit_broken
AuditCleanupOwedUnderPermit == "CleanupOwedUnderPermit" \notin audit_broken
AuditCleanupSettledAfterTheEnd == "CleanupSettledAfterTheEnd" \notin audit_broken
AuditReplySettledOnce == "ReplySettledOnce" \notin audit_broken
AuditPlanIsReadOnly == "PlanIsReadOnly" \notin audit_broken
AuditUnknownReceiptPreservesDecision == "UnknownReceiptPreservesDecision" \notin audit_broken

\* Check the generated alternatives directly, including after a commit
\* when the owner no longer requests a permit in the exploration.
AuditOutstandingPermitBlocksRetry ==
    permit_issued => \A n \in AuditTimes :
        /\ ENABLED AwaitExecutionReceipt("Unavailable", operation_id, request_digest, n)
        /\ ENABLED AuthorizeExecutionRefusedSettlementOwed(operation_id, request_digest, TRUE, n)
        /\ ~ENABLED AuthorizeExecution(operation_id, request_digest, TRUE, n)

\* Test enablement even when no planner step fired. This catches missing
\* choices as well as extra ones, including after the owner's commit.
AuditPlanMatchesDecision ==
    /\ (ENABLED AuditPlanInspectReceipt) = (phase = "Approved" /\ permit_issued)
    /\ (ENABLED AuditPlanSeekAuthorization) = (phase = "Approved" /\ ~permit_issued)
    /\ (ENABLED AuditPlanDeliverNotice) = (AuditEnded(phase) /\ notice = "Owed")
    /\ (ENABLED AuditPlanIdle) = (phase = "Open" \/ (AuditEnded(phase) /\ notice # "Owed"))

AuditCommittedIsSettleable ==
    audit_committed => (phase = "Executed" \/ (phase = "Approved" /\ permit_issued))

AuditFirstPresentationIsTheEarliest ==
    first_presented_to_approver_at_ms = audit_first_presented

\* --- reachability goals, each checked as an expected violation of its
\* negation ---------------------------------------------------------------

\* A human approval, authorized, committed and recorded, and its notice
\* delivered.
AuditWitnessHumanApprovalExecutedAndNoticed ==
    audit_committed /\ phase = "Executed" /\ notice = "Delivered" /\ reviewer = None
\* A permit released (no commit), authorized again, then committed and
\* recorded.
AuditWitnessRetriedAfterRelease ==
    audit_committed /\ phase = "Executed" /\ "Released" \in audit_seen
\* An approval the owner refused permanently.
AuditWitnessExecutionRefused == phase = "ExecutionRefused"
\* A review escalated to the human, who approved.
AuditWitnessEscalatedThenHumanApproved ==
    phase = "Approved" /\ reviewer # None /\ stage = "Human"
\* A stale digest refused, then an approval.
AuditWitnessStaleDigestThenApproved == phase = "Approved" /\ "StaleRefused" \in audit_seen
\* A decision at the deadline records the expiry.
AuditWitnessDecideAtDeadlineExpires == phase = "Expired" /\ "DecideExpired" \in audit_seen
\* A decision refused after the withdrawal.
AuditWitnessWithdrawnThenDecideRefused == "DecideRefusedWithdrawn" \in audit_seen
\* The requester's own decision refused, then the approver's.
AuditWitnessSelfApprovalThenAnotherApproves ==
    phase = "Approved" /\ "SelfApprovalRefused" \in audit_seen
\* After the commit and its record, a replayed record changes nothing.
AuditWitnessCommitThenRecordReplayed == "RecordReplayed" \in audit_seen
\* A replayed hold and a conflicting one, both refused to change anything.
AuditWitnessHoldReplayedAndConflicting == {"HoldReplayed", "HoldConflict"} \subseteq audit_seen
\* A deadline observation held off by the outstanding permit, then the
\* commit settled as executed.
AuditWitnessPermitAcrossDeadlineExecuted ==
    audit_committed /\ phase = "Executed" /\ "ExpiryHeldOff" \in audit_seen
\* A release at or after the deadline records the expiry.
AuditWitnessReleaseAfterDeadlineExpires == phase = "Expired" /\ "LateRelease" \in audit_seen
\* An authorization at or after the deadline refused.
AuditWitnessAuthorizeAtDeadlineRefused == "LateAuthorizeRefused" \in audit_seen
\* A decision observed before the first presentation refused, then an
\* approval.
AuditWitnessDecidedBeforePresentationRefused ==
    phase = "Approved" /\ "DecidedBeforePresentationRefused" \in audit_seen
\* An approval observed in the same millisecond as the first presentation.
AuditWitnessApprovedAtThePresentation ==
    phase = "Approved" /\ "ApprovedAtThePresentation" \in audit_seen
\* An approver no longer current at the authorization: no permit, and the
\* decision ends refused.
AuditWitnessApproverRevokedEndsRefused ==
    phase = "ExecutionRefused" /\ "ApproverRevokedRefused" \in audit_seen
\* An approver no longer current while a permit is outstanding: no new
\* permit, and the commit made under the outstanding one settles as
\* executed.
AuditWitnessRevokedPermitSettledExecuted ==
    audit_committed /\ phase = "Executed" /\ "RevokedSettlementOwed" \in audit_seen
\* A cleanup opened under the permit, owed through the commit and settled
\* after the execution.
AuditWitnessCleanupSettledAfterExecution ==
    audit_committed /\ phase = "Executed" /\ cleanup = "Settled"
\* A cleanup opened under the permit, owed through a release at the
\* deadline (the expiry), and settled after it.
AuditWitnessCleanupSettledAfterExpiry == phase = "Expired" /\ cleanup = "Settled"
\* An executed decision's reply settled, then another reply refused.
AuditWitnessReplySettledThenAnotherRefused ==
    phase = "Executed" /\ reply_digest # None /\ "ReplyRefused" \in audit_seen
\* A summary whose link served the held subject's rendering, recorded as the
\* approver's presentation, then an approval.
AuditWitnessLinkedPresentationThenApproved ==
    phase = "Approved" /\ "LinkedPresented" \in audit_seen
\* A decision carrying a presentation that does not count, with none
\* recorded, refused as incomplete, then an approval.
AuditWitnessUncountedCarriedThenApproved ==
    phase = "Approved" /\ "UncountedCarriedRefused" \in audit_seen

\* Check the next available action without adding planner history to the
\* state space. The coverage run also requires each action to fire.
AuditWitnessReleasedPlansAuthorization ==
    "Released" \in audit_seen /\ ENABLED AuditPlanSeekAuthorization
AuditWitnessCommittedPlansInspectionAcrossDeadline ==
    audit_committed /\ "ExpiryHeldOff" \in audit_seen /\ ENABLED AuditPlanInspectReceipt
AuditWitnessExecutedPlansNotice ==
    audit_committed /\ phase = "Executed" /\ ENABLED AuditPlanDeliverNotice
AuditWitnessDeliveredPlansIdle ==
    notice = "Delivered" /\ ENABLED AuditPlanIdle
AuditWitnessUnreadableBeforeCommit ==
    /\ ~audit_committed
    /\ ENABLED AwaitExecutionReceipt("Unavailable", operation_id, request_digest, 0)
    /\ ENABLED AuthorizeExecutionRefusedSettlementOwed(operation_id, request_digest, TRUE, 0)
AuditWitnessUnreadableAfterCommitAtDeadline ==
    /\ audit_committed
    /\ ENABLED AwaitExecutionReceipt("Unavailable", operation_id, request_digest, deadline_at_ms)
    /\ ENABLED PlanInspectReceipt

\* TLC tests invariants on a successor even when its state constraint
\* will keep it off the queue. Only count a witness inside the step bound.
AuditMissed(scenario) == AuditStateConstraint => ~scenario

NotAuditWitnessHumanApprovalExecutedAndNoticed ==
    AuditMissed(AuditWitnessHumanApprovalExecutedAndNoticed)
NotAuditWitnessRetriedAfterRelease == AuditMissed(AuditWitnessRetriedAfterRelease)
NotAuditWitnessExecutionRefused == AuditMissed(AuditWitnessExecutionRefused)
NotAuditWitnessEscalatedThenHumanApproved == AuditMissed(AuditWitnessEscalatedThenHumanApproved)
NotAuditWitnessStaleDigestThenApproved == AuditMissed(AuditWitnessStaleDigestThenApproved)
NotAuditWitnessDecideAtDeadlineExpires == AuditMissed(AuditWitnessDecideAtDeadlineExpires)
NotAuditWitnessWithdrawnThenDecideRefused == AuditMissed(AuditWitnessWithdrawnThenDecideRefused)
NotAuditWitnessSelfApprovalThenAnotherApproves ==
    AuditMissed(AuditWitnessSelfApprovalThenAnotherApproves)
NotAuditWitnessCommitThenRecordReplayed == AuditMissed(AuditWitnessCommitThenRecordReplayed)
NotAuditWitnessHoldReplayedAndConflicting == AuditMissed(AuditWitnessHoldReplayedAndConflicting)
NotAuditWitnessPermitAcrossDeadlineExecuted ==
    AuditMissed(AuditWitnessPermitAcrossDeadlineExecuted)
NotAuditWitnessReleaseAfterDeadlineExpires == AuditMissed(AuditWitnessReleaseAfterDeadlineExpires)
NotAuditWitnessAuthorizeAtDeadlineRefused == AuditMissed(AuditWitnessAuthorizeAtDeadlineRefused)
NotAuditWitnessDecidedBeforePresentationRefused ==
    AuditMissed(AuditWitnessDecidedBeforePresentationRefused)
NotAuditWitnessApprovedAtThePresentation == AuditMissed(AuditWitnessApprovedAtThePresentation)
NotAuditWitnessApproverRevokedEndsRefused == AuditMissed(AuditWitnessApproverRevokedEndsRefused)
NotAuditWitnessRevokedPermitSettledExecuted ==
    AuditMissed(AuditWitnessRevokedPermitSettledExecuted)
NotAuditWitnessCleanupSettledAfterExecution ==
    AuditMissed(AuditWitnessCleanupSettledAfterExecution)
NotAuditWitnessCleanupSettledAfterExpiry == AuditMissed(AuditWitnessCleanupSettledAfterExpiry)
NotAuditWitnessReplySettledThenAnotherRefused ==
    AuditMissed(AuditWitnessReplySettledThenAnotherRefused)
NotAuditWitnessLinkedPresentationThenApproved ==
    AuditMissed(AuditWitnessLinkedPresentationThenApproved)
NotAuditWitnessUncountedCarriedThenApproved ==
    AuditMissed(AuditWitnessUncountedCarriedThenApproved)
NotAuditWitnessReleasedPlansAuthorization == AuditMissed(AuditWitnessReleasedPlansAuthorization)
NotAuditWitnessCommittedPlansInspectionAcrossDeadline ==
    AuditMissed(AuditWitnessCommittedPlansInspectionAcrossDeadline)
NotAuditWitnessExecutedPlansNotice == AuditMissed(AuditWitnessExecutedPlansNotice)
NotAuditWitnessDeliveredPlansIdle == AuditMissed(AuditWitnessDeliveredPlansIdle)
NotAuditWitnessUnreadableBeforeCommit == AuditMissed(AuditWitnessUnreadableBeforeCommit)
NotAuditWitnessUnreadableAfterCommitAtDeadline ==
    AuditMissed(AuditWitnessUnreadableAfterCommitAtDeadline)
====
