---- MODULE exclusivity ----
EXTENDS model
\* Generated companion: preserve the original model and its audit actions.
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:Hold " \o IF ((0..2) # {} /\ (BOOLEAN) # {} /\ (DecisionDigestValues) # {} /\ (DecisionPartyValues) # {} /\ (OptionDecisionPartyValues) # {} /\ (StringValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:Present " \o IF ((0..2) # {} /\ (BOOLEAN) # {} /\ (DecisionDigestValues) # {} /\ (DecisionPartyValues) # {} /\ (OptionDecisionDigestValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:Decide " \o IF ((0..2) # {} /\ (BOOLEAN) # {} /\ (DecisionDigestValues) # {} /\ (DecisionPartyValues) # {} /\ (InputSamples_Decide_carried_audience) # {} /\ (InputSamples_Decide_carried_complete) # {} /\ (InputSamples_Decide_carried_digest) # {} /\ (InputSamples_Decide_carried_link_served_digest) # {} /\ (OptionStringValues) # {} /\ (OptionU64Values) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:Review " \o IF ((0..2) # {} /\ (DecisionDigestValues) # {} /\ (DecisionPartyValues) # {} /\ (DurableDecisionReviewVerdictValues) # {} /\ (OptionStringValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:Withdraw " \o IF ((0..2) # {} /\ (BOOLEAN) # {} /\ (DecisionPartyValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:Expire " \o IF ((0..2) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:PlanExecutor " \o IF (TRUE) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:AuthorizeExecution " \o IF ((0..2) # {} /\ (BOOLEAN) # {} /\ (DecisionDigestValues) # {} /\ (StringValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:ObserveExecution " \o IF ((0..2) # {} /\ (DecisionDigestValues) # {} /\ (DurableDecisionObservationValues) # {} /\ (StringValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:SettleNotice " \o IF ((BOOLEAN) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:OweCleanup " \o IF (TRUE) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:SettleCleanup " \o IF (TRUE) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:SettleReply " \o IF ((DecisionDigestValues) # {}) THEN "eligible" ELSE "empty")

VARIABLE ambiguous_transition
exclusivity_vars == <<vars, ambiguous_transition>>
ExclusivityInit == Init /\ ambiguous_transition = FALSE

GuardEnabled_HoldHuman(arg_decision_id, now_ms, arg_deadline_at_ms, arg_operation_id, arg_reviewer) ==
    /\ phase = "Unheld"
    /\ (arg_decision_id # "")
    /\ (arg_operation_id # "")
    /\ (now_ms < arg_deadline_at_ms)
    /\ (arg_reviewer = None)

GuardEnabled_HoldReview(arg_decision_id, now_ms, arg_deadline_at_ms, arg_operation_id, arg_requester, arg_reviewer) ==
    /\ phase = "Unheld"
    /\ (arg_decision_id # "")
    /\ (arg_operation_id # "")
    /\ (now_ms < arg_deadline_at_ms)
    /\ (arg_reviewer # None)
    /\ (arg_reviewer # Some(arg_requester))

GuardEnabled_HoldRefusedWindow(now_ms, arg_deadline_at_ms) ==
    /\ phase = "Unheld"
    /\ (arg_deadline_at_ms <= now_ms)

GuardEnabled_HoldRefusedSelfReview(now_ms, arg_deadline_at_ms, arg_requester, arg_reviewer) ==
    /\ phase = "Unheld"
    /\ (now_ms < arg_deadline_at_ms)
    /\ (arg_reviewer = Some(arg_requester))

GuardEnabled_HoldReplayedOpen(arg_decision_id, arg_deadline_at_ms, arg_subject_digest, arg_operation_id, arg_request_digest, arg_requester, arg_approver_id, arg_reviewer, notice_routable) ==
    /\ phase = "Open"
    /\ (arg_decision_id = decision_id)
    /\ (arg_deadline_at_ms = deadline_at_ms)
    /\ (arg_subject_digest = subject_digest)
    /\ (arg_operation_id = operation_id)
    /\ (arg_request_digest = request_digest)
    /\ (arg_requester = requester)
    /\ (arg_approver_id = approver_id)
    /\ (arg_reviewer = reviewer)
    /\ (notice_routable = (notice # "NotRequired"))

GuardEnabled_HoldReplayedApproved(arg_decision_id, arg_deadline_at_ms, arg_subject_digest, arg_operation_id, arg_request_digest, arg_requester, arg_approver_id, arg_reviewer, notice_routable) ==
    /\ phase = "Approved"
    /\ (arg_decision_id = decision_id)
    /\ (arg_deadline_at_ms = deadline_at_ms)
    /\ (arg_subject_digest = subject_digest)
    /\ (arg_operation_id = operation_id)
    /\ (arg_request_digest = request_digest)
    /\ (arg_requester = requester)
    /\ (arg_approver_id = approver_id)
    /\ (arg_reviewer = reviewer)
    /\ (notice_routable = (notice # "NotRequired"))

GuardEnabled_HoldReplayedRejected(arg_decision_id, arg_deadline_at_ms, arg_subject_digest, arg_operation_id, arg_request_digest, arg_requester, arg_approver_id, arg_reviewer, notice_routable) ==
    /\ phase = "Rejected"
    /\ (arg_decision_id = decision_id)
    /\ (arg_deadline_at_ms = deadline_at_ms)
    /\ (arg_subject_digest = subject_digest)
    /\ (arg_operation_id = operation_id)
    /\ (arg_request_digest = request_digest)
    /\ (arg_requester = requester)
    /\ (arg_approver_id = approver_id)
    /\ (arg_reviewer = reviewer)
    /\ (notice_routable = (notice # "NotRequired"))

GuardEnabled_HoldReplayedExpired(arg_decision_id, arg_deadline_at_ms, arg_subject_digest, arg_operation_id, arg_request_digest, arg_requester, arg_approver_id, arg_reviewer, notice_routable) ==
    /\ phase = "Expired"
    /\ (arg_decision_id = decision_id)
    /\ (arg_deadline_at_ms = deadline_at_ms)
    /\ (arg_subject_digest = subject_digest)
    /\ (arg_operation_id = operation_id)
    /\ (arg_request_digest = request_digest)
    /\ (arg_requester = requester)
    /\ (arg_approver_id = approver_id)
    /\ (arg_reviewer = reviewer)
    /\ (notice_routable = (notice # "NotRequired"))

GuardEnabled_HoldReplayedWithdrawn(arg_decision_id, arg_deadline_at_ms, arg_subject_digest, arg_operation_id, arg_request_digest, arg_requester, arg_approver_id, arg_reviewer, notice_routable) ==
    /\ phase = "Withdrawn"
    /\ (arg_decision_id = decision_id)
    /\ (arg_deadline_at_ms = deadline_at_ms)
    /\ (arg_subject_digest = subject_digest)
    /\ (arg_operation_id = operation_id)
    /\ (arg_request_digest = request_digest)
    /\ (arg_requester = requester)
    /\ (arg_approver_id = approver_id)
    /\ (arg_reviewer = reviewer)
    /\ (notice_routable = (notice # "NotRequired"))

GuardEnabled_HoldReplayedExecuted(arg_decision_id, arg_deadline_at_ms, arg_subject_digest, arg_operation_id, arg_request_digest, arg_requester, arg_approver_id, arg_reviewer, notice_routable) ==
    /\ phase = "Executed"
    /\ (arg_decision_id = decision_id)
    /\ (arg_deadline_at_ms = deadline_at_ms)
    /\ (arg_subject_digest = subject_digest)
    /\ (arg_operation_id = operation_id)
    /\ (arg_request_digest = request_digest)
    /\ (arg_requester = requester)
    /\ (arg_approver_id = approver_id)
    /\ (arg_reviewer = reviewer)
    /\ (notice_routable = (notice # "NotRequired"))

GuardEnabled_HoldReplayedExecutionRefused(arg_decision_id, arg_deadline_at_ms, arg_subject_digest, arg_operation_id, arg_request_digest, arg_requester, arg_approver_id, arg_reviewer, notice_routable) ==
    /\ phase = "ExecutionRefused"
    /\ (arg_decision_id = decision_id)
    /\ (arg_deadline_at_ms = deadline_at_ms)
    /\ (arg_subject_digest = subject_digest)
    /\ (arg_operation_id = operation_id)
    /\ (arg_request_digest = request_digest)
    /\ (arg_requester = requester)
    /\ (arg_approver_id = approver_id)
    /\ (arg_reviewer = reviewer)
    /\ (notice_routable = (notice # "NotRequired"))

GuardEnabled_HoldConflictOpen(arg_decision_id, arg_deadline_at_ms, arg_subject_digest, arg_operation_id, arg_request_digest, arg_requester, arg_approver_id, arg_reviewer, notice_routable) ==
    /\ phase = "Open"
    /\ (IF (arg_decision_id # decision_id) THEN TRUE ELSE (IF (arg_deadline_at_ms # deadline_at_ms) THEN TRUE ELSE (IF (arg_subject_digest # subject_digest) THEN TRUE ELSE (IF (arg_operation_id # operation_id) THEN TRUE ELSE (IF (arg_request_digest # request_digest) THEN TRUE ELSE (IF (arg_requester # requester) THEN TRUE ELSE (IF (arg_approver_id # approver_id) THEN TRUE ELSE (IF (arg_reviewer # reviewer) THEN TRUE ELSE (notice_routable # (notice # "NotRequired"))))))))))

GuardEnabled_HoldConflictApproved(arg_decision_id, arg_deadline_at_ms, arg_subject_digest, arg_operation_id, arg_request_digest, arg_requester, arg_approver_id, arg_reviewer, notice_routable) ==
    /\ phase = "Approved"
    /\ (IF (arg_decision_id # decision_id) THEN TRUE ELSE (IF (arg_deadline_at_ms # deadline_at_ms) THEN TRUE ELSE (IF (arg_subject_digest # subject_digest) THEN TRUE ELSE (IF (arg_operation_id # operation_id) THEN TRUE ELSE (IF (arg_request_digest # request_digest) THEN TRUE ELSE (IF (arg_requester # requester) THEN TRUE ELSE (IF (arg_approver_id # approver_id) THEN TRUE ELSE (IF (arg_reviewer # reviewer) THEN TRUE ELSE (notice_routable # (notice # "NotRequired"))))))))))

GuardEnabled_HoldConflictRejected(arg_decision_id, arg_deadline_at_ms, arg_subject_digest, arg_operation_id, arg_request_digest, arg_requester, arg_approver_id, arg_reviewer, notice_routable) ==
    /\ phase = "Rejected"
    /\ (IF (arg_decision_id # decision_id) THEN TRUE ELSE (IF (arg_deadline_at_ms # deadline_at_ms) THEN TRUE ELSE (IF (arg_subject_digest # subject_digest) THEN TRUE ELSE (IF (arg_operation_id # operation_id) THEN TRUE ELSE (IF (arg_request_digest # request_digest) THEN TRUE ELSE (IF (arg_requester # requester) THEN TRUE ELSE (IF (arg_approver_id # approver_id) THEN TRUE ELSE (IF (arg_reviewer # reviewer) THEN TRUE ELSE (notice_routable # (notice # "NotRequired"))))))))))

GuardEnabled_HoldConflictExpired(arg_decision_id, arg_deadline_at_ms, arg_subject_digest, arg_operation_id, arg_request_digest, arg_requester, arg_approver_id, arg_reviewer, notice_routable) ==
    /\ phase = "Expired"
    /\ (IF (arg_decision_id # decision_id) THEN TRUE ELSE (IF (arg_deadline_at_ms # deadline_at_ms) THEN TRUE ELSE (IF (arg_subject_digest # subject_digest) THEN TRUE ELSE (IF (arg_operation_id # operation_id) THEN TRUE ELSE (IF (arg_request_digest # request_digest) THEN TRUE ELSE (IF (arg_requester # requester) THEN TRUE ELSE (IF (arg_approver_id # approver_id) THEN TRUE ELSE (IF (arg_reviewer # reviewer) THEN TRUE ELSE (notice_routable # (notice # "NotRequired"))))))))))

GuardEnabled_HoldConflictWithdrawn(arg_decision_id, arg_deadline_at_ms, arg_subject_digest, arg_operation_id, arg_request_digest, arg_requester, arg_approver_id, arg_reviewer, notice_routable) ==
    /\ phase = "Withdrawn"
    /\ (IF (arg_decision_id # decision_id) THEN TRUE ELSE (IF (arg_deadline_at_ms # deadline_at_ms) THEN TRUE ELSE (IF (arg_subject_digest # subject_digest) THEN TRUE ELSE (IF (arg_operation_id # operation_id) THEN TRUE ELSE (IF (arg_request_digest # request_digest) THEN TRUE ELSE (IF (arg_requester # requester) THEN TRUE ELSE (IF (arg_approver_id # approver_id) THEN TRUE ELSE (IF (arg_reviewer # reviewer) THEN TRUE ELSE (notice_routable # (notice # "NotRequired"))))))))))

GuardEnabled_HoldConflictExecuted(arg_decision_id, arg_deadline_at_ms, arg_subject_digest, arg_operation_id, arg_request_digest, arg_requester, arg_approver_id, arg_reviewer, notice_routable) ==
    /\ phase = "Executed"
    /\ (IF (arg_decision_id # decision_id) THEN TRUE ELSE (IF (arg_deadline_at_ms # deadline_at_ms) THEN TRUE ELSE (IF (arg_subject_digest # subject_digest) THEN TRUE ELSE (IF (arg_operation_id # operation_id) THEN TRUE ELSE (IF (arg_request_digest # request_digest) THEN TRUE ELSE (IF (arg_requester # requester) THEN TRUE ELSE (IF (arg_approver_id # approver_id) THEN TRUE ELSE (IF (arg_reviewer # reviewer) THEN TRUE ELSE (notice_routable # (notice # "NotRequired"))))))))))

GuardEnabled_HoldConflictExecutionRefused(arg_decision_id, arg_deadline_at_ms, arg_subject_digest, arg_operation_id, arg_request_digest, arg_requester, arg_approver_id, arg_reviewer, notice_routable) ==
    /\ phase = "ExecutionRefused"
    /\ (IF (arg_decision_id # decision_id) THEN TRUE ELSE (IF (arg_deadline_at_ms # deadline_at_ms) THEN TRUE ELSE (IF (arg_subject_digest # subject_digest) THEN TRUE ELSE (IF (arg_operation_id # operation_id) THEN TRUE ELSE (IF (arg_request_digest # request_digest) THEN TRUE ELSE (IF (arg_requester # requester) THEN TRUE ELSE (IF (arg_approver_id # approver_id) THEN TRUE ELSE (IF (arg_reviewer # reviewer) THEN TRUE ELSE (notice_routable # (notice # "NotRequired"))))))))))

GuardEnabled_PresentAtDeadline(now_ms) ==
    /\ phase = "Open"
    /\ (deadline_at_ms <= now_ms)

GuardEnabled_PresentRefusedSubjectChanged(digest, now_ms) ==
    /\ phase = "Open"
    /\ (now_ms < deadline_at_ms)
    /\ (digest # subject_digest)

GuardEnabled_PresentRefusedIncomplete(digest, complete, link_served_digest, now_ms) ==
    /\ phase = "Open"
    /\ (now_ms < deadline_at_ms)
    /\ (digest = subject_digest)
    /\ ~(presentation_complete(complete, link_served_digest, subject_digest))

GuardEnabled_PresentToApprover(audience, digest, complete, link_served_digest, presented_at_ms, now_ms) ==
    /\ phase = "Open"
    /\ (now_ms < deadline_at_ms)
    /\ (digest = subject_digest)
    /\ presentation_complete(complete, link_served_digest, subject_digest)
    /\ (stage = "Human")
    /\ (audience = approver_id)
    /\ (presented_at_ms # 0)

GuardEnabled_PresentRefusedUntimed(audience, digest, complete, link_served_digest, presented_at_ms, now_ms) ==
    /\ phase = "Open"
    /\ (now_ms < deadline_at_ms)
    /\ (digest = subject_digest)
    /\ presentation_complete(complete, link_served_digest, subject_digest)
    /\ (stage = "Human")
    /\ (audience = approver_id)
    /\ (presented_at_ms = 0)

GuardEnabled_PresentRefusedWrongApproverAudience(audience, digest, complete, link_served_digest, now_ms) ==
    /\ phase = "Open"
    /\ (now_ms < deadline_at_ms)
    /\ (digest = subject_digest)
    /\ presentation_complete(complete, link_served_digest, subject_digest)
    /\ (stage = "Human")
    /\ (audience # approver_id)

GuardEnabled_PresentToReviewer(audience, digest, complete, link_served_digest, now_ms) ==
    /\ phase = "Open"
    /\ (now_ms < deadline_at_ms)
    /\ (digest = subject_digest)
    /\ presentation_complete(complete, link_served_digest, subject_digest)
    /\ (stage = "Review")
    /\ (reviewer = Some(audience))

GuardEnabled_PresentRefusedWrongReviewerAudience(audience, digest, complete, link_served_digest, now_ms) ==
    /\ phase = "Open"
    /\ (now_ms < deadline_at_ms)
    /\ (digest = subject_digest)
    /\ presentation_complete(complete, link_served_digest, subject_digest)
    /\ (stage = "Review")
    /\ (reviewer # Some(audience))

GuardEnabled_PresentRefusedNotOpenApproved ==
    /\ phase = "Approved"

GuardEnabled_PresentRefusedNotOpenRejected ==
    /\ phase = "Rejected"

GuardEnabled_PresentRefusedNotOpenExpired ==
    /\ phase = "Expired"

GuardEnabled_PresentRefusedNotOpenWithdrawn ==
    /\ phase = "Withdrawn"

GuardEnabled_PresentRefusedNotOpenExecuted ==
    /\ phase = "Executed"

GuardEnabled_PresentRefusedNotOpenExecutionRefused ==
    /\ phase = "ExecutionRefused"

GuardEnabled_DecideAtDeadline(now_ms) ==
    /\ phase = "Open"
    /\ (deadline_at_ms <= now_ms)

GuardEnabled_DecideRefusedReviewStage(now_ms) ==
    /\ phase = "Open"
    /\ (now_ms < deadline_at_ms)
    /\ (stage = "Review")

GuardEnabled_DecideRefusedEvidenceRequired(arg_evidence_digest, now_ms) ==
    /\ phase = "Open"
    /\ (now_ms < deadline_at_ms)
    /\ (stage = "Human")
    /\ (arg_evidence_digest = None)

GuardEnabled_DecideRefusedSubjectChanged(digest, arg_evidence_digest, now_ms) ==
    /\ phase = "Open"
    /\ (now_ms < deadline_at_ms)
    /\ (stage = "Human")
    /\ (arg_evidence_digest # None)
    /\ (digest # subject_digest)

GuardEnabled_DecideRefusedNotEligible(arg_approver_id, digest, arg_evidence_digest, eligible, now_ms) ==
    /\ phase = "Open"
    /\ (now_ms < deadline_at_ms)
    /\ (stage = "Human")
    /\ (arg_evidence_digest # None)
    /\ (digest = subject_digest)
    /\ (IF (arg_approver_id # approver_id) THEN TRUE ELSE ~(eligible))

GuardEnabled_DecideRefusedSelfApproval(arg_approver_id, decider, digest, arg_evidence_digest, eligible, now_ms) ==
    /\ phase = "Open"
    /\ (now_ms < deadline_at_ms)
    /\ (stage = "Human")
    /\ (arg_evidence_digest # None)
    /\ (digest = subject_digest)
    /\ (arg_approver_id = approver_id)
    /\ eligible
    /\ (decider = requester)

GuardEnabled_DecideRefusedPresentationIncomplete(arg_approver_id, decider, digest, arg_evidence_digest, eligible, carried_presentation_at_ms, carried_audience, carried_digest, carried_complete, carried_link_served_digest, now_ms) ==
    /\ phase = "Open"
    /\ (now_ms < deadline_at_ms)
    /\ (stage = "Human")
    /\ (arg_evidence_digest # None)
    /\ (digest = subject_digest)
    /\ (arg_approver_id = approver_id)
    /\ eligible
    /\ (decider # requester)
    /\ (IF ((counted_carried_presentation(carried_presentation_at_ms, carried_audience, carried_digest, carried_complete, carried_link_served_digest, approver_id, subject_digest) = None) /\ (first_presented_to_approver_at_ms = None)) THEN TRUE ELSE (counted_carried_presentation(carried_presentation_at_ms, carried_audience, carried_digest, carried_complete, carried_link_served_digest, approver_id, subject_digest) = Some(0)))

GuardEnabled_DecideRefusedDecidedBeforePresentation(arg_approver_id, decider, digest, arg_evidence_digest, eligible, carried_presentation_at_ms, carried_audience, carried_digest, carried_complete, carried_link_served_digest, observed_at_ms, now_ms) ==
    /\ phase = "Open"
    /\ (now_ms < deadline_at_ms)
    /\ (stage = "Human")
    /\ (arg_evidence_digest # None)
    /\ (digest = subject_digest)
    /\ (arg_approver_id = approver_id)
    /\ eligible
    /\ (decider # requester)
    /\ (counted_carried_presentation(carried_presentation_at_ms, carried_audience, carried_digest, carried_complete, carried_link_served_digest, approver_id, subject_digest) # Some(0))
    /\ (IF (counted_carried_presentation(carried_presentation_at_ms, carried_audience, carried_digest, carried_complete, carried_link_served_digest, approver_id, subject_digest) # None) THEN TRUE ELSE (first_presented_to_approver_at_ms # None))
    /\ (IF (first_presented_to_approver_at_ms = None) THEN TRUE ELSE (observed_at_ms < (IF "value" \in DOMAIN first_presented_to_approver_at_ms THEN first_presented_to_approver_at_ms["value"] ELSE None)))
    /\ (IF (counted_carried_presentation(carried_presentation_at_ms, carried_audience, carried_digest, carried_complete, carried_link_served_digest, approver_id, subject_digest) = None) THEN TRUE ELSE (observed_at_ms < (IF "value" \in DOMAIN counted_carried_presentation(carried_presentation_at_ms, carried_audience, carried_digest, carried_complete, carried_link_served_digest, approver_id, subject_digest) THEN counted_carried_presentation(carried_presentation_at_ms, carried_audience, carried_digest, carried_complete, carried_link_served_digest, approver_id, subject_digest)["value"] ELSE None)))

GuardEnabled_DecideApproved(approve, arg_approver_id, decider, digest, arg_evidence_digest, eligible, carried_presentation_at_ms, carried_audience, carried_digest, carried_complete, carried_link_served_digest, observed_at_ms, now_ms) ==
    /\ phase = "Open"
    /\ (now_ms < deadline_at_ms)
    /\ (stage = "Human")
    /\ (arg_evidence_digest # None)
    /\ (digest = subject_digest)
    /\ (arg_approver_id = approver_id)
    /\ eligible
    /\ (decider # requester)
    /\ (counted_carried_presentation(carried_presentation_at_ms, carried_audience, carried_digest, carried_complete, carried_link_served_digest, approver_id, subject_digest) # Some(0))
    /\ (IF ((first_presented_to_approver_at_ms # None) /\ ((IF "value" \in DOMAIN first_presented_to_approver_at_ms THEN first_presented_to_approver_at_ms["value"] ELSE None) <= observed_at_ms)) THEN TRUE ELSE ((counted_carried_presentation(carried_presentation_at_ms, carried_audience, carried_digest, carried_complete, carried_link_served_digest, approver_id, subject_digest) # None) /\ ((IF "value" \in DOMAIN counted_carried_presentation(carried_presentation_at_ms, carried_audience, carried_digest, carried_complete, carried_link_served_digest, approver_id, subject_digest) THEN counted_carried_presentation(carried_presentation_at_ms, carried_audience, carried_digest, carried_complete, carried_link_served_digest, approver_id, subject_digest)["value"] ELSE None) <= observed_at_ms)))
    /\ approve

GuardEnabled_DecideRejected(approve, arg_approver_id, decider, digest, arg_evidence_digest, eligible, carried_presentation_at_ms, carried_audience, carried_digest, carried_complete, carried_link_served_digest, observed_at_ms, now_ms) ==
    /\ phase = "Open"
    /\ (now_ms < deadline_at_ms)
    /\ (stage = "Human")
    /\ (arg_evidence_digest # None)
    /\ (digest = subject_digest)
    /\ (arg_approver_id = approver_id)
    /\ eligible
    /\ (decider # requester)
    /\ (counted_carried_presentation(carried_presentation_at_ms, carried_audience, carried_digest, carried_complete, carried_link_served_digest, approver_id, subject_digest) # Some(0))
    /\ (IF ((first_presented_to_approver_at_ms # None) /\ ((IF "value" \in DOMAIN first_presented_to_approver_at_ms THEN first_presented_to_approver_at_ms["value"] ELSE None) <= observed_at_ms)) THEN TRUE ELSE ((counted_carried_presentation(carried_presentation_at_ms, carried_audience, carried_digest, carried_complete, carried_link_served_digest, approver_id, subject_digest) # None) /\ ((IF "value" \in DOMAIN counted_carried_presentation(carried_presentation_at_ms, carried_audience, carried_digest, carried_complete, carried_link_served_digest, approver_id, subject_digest) THEN counted_carried_presentation(carried_presentation_at_ms, carried_audience, carried_digest, carried_complete, carried_link_served_digest, approver_id, subject_digest)["value"] ELSE None) <= observed_at_ms)))
    /\ ~(approve)

GuardEnabled_DecideRefusedNotOpenApproved ==
    /\ phase = "Approved"

GuardEnabled_DecideRefusedNotOpenRejected ==
    /\ phase = "Rejected"

GuardEnabled_DecideRefusedNotOpenExpired ==
    /\ phase = "Expired"

GuardEnabled_DecideRefusedNotOpenWithdrawn ==
    /\ phase = "Withdrawn"

GuardEnabled_DecideRefusedNotOpenExecuted ==
    /\ phase = "Executed"

GuardEnabled_DecideRefusedNotOpenExecutionRefused ==
    /\ phase = "ExecutionRefused"

GuardEnabled_ReviewAtDeadline(now_ms) ==
    /\ phase = "Open"
    /\ (deadline_at_ms <= now_ms)

GuardEnabled_ReviewRefusedHumanStage(now_ms) ==
    /\ phase = "Open"
    /\ (now_ms < deadline_at_ms)
    /\ (stage = "Human")

GuardEnabled_ReviewRefusedWrongReviewer(arg_reviewer, now_ms) ==
    /\ phase = "Open"
    /\ (now_ms < deadline_at_ms)
    /\ (stage = "Review")
    /\ (reviewer # Some(arg_reviewer))

GuardEnabled_ReviewRefusedEvidenceRequired(arg_reviewer, arg_evidence_digest, now_ms) ==
    /\ phase = "Open"
    /\ (now_ms < deadline_at_ms)
    /\ (stage = "Review")
    /\ (reviewer = Some(arg_reviewer))
    /\ (arg_evidence_digest = None)

GuardEnabled_ReviewRefusedSubjectChanged(arg_reviewer, digest, arg_evidence_digest, now_ms) ==
    /\ phase = "Open"
    /\ (now_ms < deadline_at_ms)
    /\ (stage = "Review")
    /\ (reviewer = Some(arg_reviewer))
    /\ (arg_evidence_digest # None)
    /\ (digest # subject_digest)

GuardEnabled_ReviewRefusedPresentationIncomplete(arg_reviewer, digest, arg_evidence_digest, now_ms) ==
    /\ phase = "Open"
    /\ (now_ms < deadline_at_ms)
    /\ (stage = "Review")
    /\ (reviewer = Some(arg_reviewer))
    /\ (arg_evidence_digest # None)
    /\ (digest = subject_digest)
    /\ ~(presented_to_reviewer)

GuardEnabled_ReviewAllowed(verdict, arg_reviewer, digest, arg_evidence_digest, now_ms) ==
    /\ phase = "Open"
    /\ (now_ms < deadline_at_ms)
    /\ (stage = "Review")
    /\ (reviewer = Some(arg_reviewer))
    /\ (arg_evidence_digest # None)
    /\ (digest = subject_digest)
    /\ presented_to_reviewer
    /\ (verdict = "Allow")

GuardEnabled_ReviewDenied(verdict, arg_reviewer, digest, arg_evidence_digest, now_ms) ==
    /\ phase = "Open"
    /\ (now_ms < deadline_at_ms)
    /\ (stage = "Review")
    /\ (reviewer = Some(arg_reviewer))
    /\ (arg_evidence_digest # None)
    /\ (digest = subject_digest)
    /\ presented_to_reviewer
    /\ (verdict = "Deny")

GuardEnabled_ReviewEscalated(verdict, arg_reviewer, digest, arg_evidence_digest, now_ms) ==
    /\ phase = "Open"
    /\ (now_ms < deadline_at_ms)
    /\ (stage = "Review")
    /\ (reviewer = Some(arg_reviewer))
    /\ (arg_evidence_digest # None)
    /\ (digest = subject_digest)
    /\ presented_to_reviewer
    /\ (verdict = "Escalate")

GuardEnabled_ReviewRefusedNotOpenApproved ==
    /\ phase = "Approved"

GuardEnabled_ReviewRefusedNotOpenRejected ==
    /\ phase = "Rejected"

GuardEnabled_ReviewRefusedNotOpenExpired ==
    /\ phase = "Expired"

GuardEnabled_ReviewRefusedNotOpenWithdrawn ==
    /\ phase = "Withdrawn"

GuardEnabled_ReviewRefusedNotOpenExecuted ==
    /\ phase = "Executed"

GuardEnabled_ReviewRefusedNotOpenExecutionRefused ==
    /\ phase = "ExecutionRefused"

GuardEnabled_WithdrawAtDeadline(now_ms) ==
    /\ phase = "Open"
    /\ (deadline_at_ms <= now_ms)

GuardEnabled_WithdrawByHost(by_host, now_ms) ==
    /\ phase = "Open"
    /\ (now_ms < deadline_at_ms)
    /\ by_host

GuardEnabled_WithdrawByRequester(withdrawer, by_host, now_ms) ==
    /\ phase = "Open"
    /\ (now_ms < deadline_at_ms)
    /\ ~(by_host)
    /\ (withdrawer = requester)

GuardEnabled_WithdrawRefusedNotRequester(withdrawer, by_host, now_ms) ==
    /\ phase = "Open"
    /\ (now_ms < deadline_at_ms)
    /\ ~(by_host)
    /\ (withdrawer # requester)

GuardEnabled_WithdrawRefusedNotOpenApproved ==
    /\ phase = "Approved"

GuardEnabled_WithdrawRefusedNotOpenRejected ==
    /\ phase = "Rejected"

GuardEnabled_WithdrawRefusedNotOpenExpired ==
    /\ phase = "Expired"

GuardEnabled_WithdrawRefusedNotOpenWithdrawn ==
    /\ phase = "Withdrawn"

GuardEnabled_WithdrawRefusedNotOpenExecuted ==
    /\ phase = "Executed"

GuardEnabled_WithdrawRefusedNotOpenExecutionRefused ==
    /\ phase = "ExecutionRefused"

GuardEnabled_ExpireOpenDue(now_ms) ==
    /\ phase = "Open"
    /\ (deadline_at_ms <= now_ms)

GuardEnabled_ExpireOpenNotDue(now_ms) ==
    /\ phase = "Open"
    /\ (now_ms < deadline_at_ms)

GuardEnabled_ExpireApprovedDue(now_ms) ==
    /\ phase = "Approved"
    /\ (deadline_at_ms <= now_ms)
    /\ ~(permit_issued)

GuardEnabled_ExpireApprovedSettlementOwed(now_ms) ==
    /\ phase = "Approved"
    /\ (deadline_at_ms <= now_ms)
    /\ permit_issued

GuardEnabled_ExpireApprovedNotDue(now_ms) ==
    /\ phase = "Approved"
    /\ (now_ms < deadline_at_ms)

GuardEnabled_ExpireSettledRejected ==
    /\ phase = "Rejected"

GuardEnabled_ExpireSettledExpired ==
    /\ phase = "Expired"

GuardEnabled_ExpireSettledWithdrawn ==
    /\ phase = "Withdrawn"

GuardEnabled_ExpireSettledExecuted ==
    /\ phase = "Executed"

GuardEnabled_ExpireSettledExecutionRefused ==
    /\ phase = "ExecutionRefused"

GuardEnabled_PlanInspectReceipt ==
    /\ phase = "Approved"
    /\ permit_issued

GuardEnabled_PlanSeekAuthorization ==
    /\ phase = "Approved"
    /\ ~(permit_issued)

GuardEnabled_PlanDeliverNoticeRejected ==
    /\ phase = "Rejected"
    /\ (notice = "Owed")

GuardEnabled_PlanDeliverNoticeExpired ==
    /\ phase = "Expired"
    /\ (notice = "Owed")

GuardEnabled_PlanDeliverNoticeWithdrawn ==
    /\ phase = "Withdrawn"
    /\ (notice = "Owed")

GuardEnabled_PlanDeliverNoticeExecuted ==
    /\ phase = "Executed"
    /\ (notice = "Owed")

GuardEnabled_PlanDeliverNoticeExecutionRefused ==
    /\ phase = "ExecutionRefused"
    /\ (notice = "Owed")

GuardEnabled_PlanIdleOpen ==
    /\ phase = "Open"
    /\ (notice # "Owed")

GuardEnabled_PlanIdleRejected ==
    /\ phase = "Rejected"
    /\ (notice # "Owed")

GuardEnabled_PlanIdleExpired ==
    /\ phase = "Expired"
    /\ (notice # "Owed")

GuardEnabled_PlanIdleWithdrawn ==
    /\ phase = "Withdrawn"
    /\ (notice # "Owed")

GuardEnabled_PlanIdleExecuted ==
    /\ phase = "Executed"
    /\ (notice # "Owed")

GuardEnabled_PlanIdleExecutionRefused ==
    /\ phase = "ExecutionRefused"
    /\ (notice # "Owed")

GuardEnabled_AuthorizeExecution(arg_operation_id, arg_request_digest, approver_current, now_ms) ==
    /\ phase = "Approved"
    /\ (arg_operation_id = operation_id)
    /\ (arg_request_digest = request_digest)
    /\ (now_ms < deadline_at_ms)
    /\ approver_current
    /\ ~(permit_issued)

GuardEnabled_AuthorizeExecutionAtDeadline(arg_operation_id, arg_request_digest, now_ms) ==
    /\ phase = "Approved"
    /\ (arg_operation_id = operation_id)
    /\ (arg_request_digest = request_digest)
    /\ (deadline_at_ms <= now_ms)
    /\ ~(permit_issued)

GuardEnabled_AuthorizeExecutionRefusedSettlementOwed(arg_operation_id, arg_request_digest, approver_current, now_ms) ==
    /\ phase = "Approved"
    /\ (arg_operation_id = operation_id)
    /\ (arg_request_digest = request_digest)
    /\ (IF (deadline_at_ms <= now_ms) THEN TRUE ELSE approver_current)
    /\ permit_issued

GuardEnabled_AuthorizeExecutionRefusedBinding(arg_operation_id, arg_request_digest) ==
    /\ phase = "Approved"
    /\ (IF (arg_operation_id # operation_id) THEN TRUE ELSE (arg_request_digest # request_digest))

GuardEnabled_AuthorizeExecutionRefusedNotApprovedOpen ==
    /\ phase = "Open"

GuardEnabled_AuthorizeExecutionRefusedNotApprovedRejected ==
    /\ phase = "Rejected"

GuardEnabled_AuthorizeExecutionRefusedNotApprovedExpired ==
    /\ phase = "Expired"

GuardEnabled_AuthorizeExecutionRefusedNotApprovedWithdrawn ==
    /\ phase = "Withdrawn"

GuardEnabled_AuthorizeExecutionRefusedNotApprovedExecuted ==
    /\ phase = "Executed"

GuardEnabled_AuthorizeExecutionRefusedNotApprovedExecutionRefused ==
    /\ phase = "ExecutionRefused"

GuardEnabled_AwaitExecutionReceipt(observation, arg_operation_id, arg_request_digest) ==
    /\ phase = "Approved"
    /\ (observation = "Unavailable")
    /\ (arg_operation_id = operation_id)
    /\ (arg_request_digest = request_digest)
    /\ permit_issued

GuardEnabled_ObservationRefusedNotAuthorized(observation, arg_operation_id, arg_request_digest) ==
    /\ phase = "Approved"
    /\ (observation = "Unavailable")
    /\ (arg_operation_id = operation_id)
    /\ (arg_request_digest = request_digest)
    /\ ~(permit_issued)

GuardEnabled_ObservationRefusedNotApprovedOpen(observation) ==
    /\ phase = "Open"
    /\ (observation = "Unavailable")

GuardEnabled_ObservationRefusedNotApprovedRejected(observation) ==
    /\ phase = "Rejected"
    /\ (observation = "Unavailable")

GuardEnabled_ObservationRefusedNotApprovedExpired(observation) ==
    /\ phase = "Expired"
    /\ (observation = "Unavailable")

GuardEnabled_ObservationRefusedNotApprovedWithdrawn(observation) ==
    /\ phase = "Withdrawn"
    /\ (observation = "Unavailable")

GuardEnabled_ObservationRefusedNotApprovedExecuted(observation) ==
    /\ phase = "Executed"
    /\ (observation = "Unavailable")

GuardEnabled_ObservationRefusedNotApprovedExecutionRefused(observation) ==
    /\ phase = "ExecutionRefused"
    /\ (observation = "Unavailable")

GuardEnabled_ExecutionObservationMismatch(observation, arg_operation_id, arg_request_digest) ==
    /\ phase = "Approved"
    /\ (observation # "Committed")
    /\ (IF (arg_operation_id # operation_id) THEN TRUE ELSE (arg_request_digest # request_digest))

GuardEnabled_ReleaseExecution(observation, arg_operation_id, arg_request_digest, now_ms) ==
    /\ phase = "Approved"
    /\ (observation = "Absent")
    /\ (arg_operation_id = operation_id)
    /\ (arg_request_digest = request_digest)
    /\ permit_issued
    /\ (now_ms < deadline_at_ms)

GuardEnabled_ReleaseExecutionAtDeadline(observation, arg_operation_id, arg_request_digest, now_ms) ==
    /\ phase = "Approved"
    /\ (observation = "Absent")
    /\ (arg_operation_id = operation_id)
    /\ (arg_request_digest = request_digest)
    /\ permit_issued
    /\ (deadline_at_ms <= now_ms)

GuardEnabled_ReleaseExecutionRefusedNotAuthorized(observation, arg_operation_id, arg_request_digest) ==
    /\ phase = "Approved"
    /\ (observation = "Absent")
    /\ (arg_operation_id = operation_id)
    /\ (arg_request_digest = request_digest)
    /\ ~(permit_issued)

GuardEnabled_ReleaseExecutionRefusedNotApprovedOpen(observation) ==
    /\ phase = "Open"
    /\ (observation = "Absent")

GuardEnabled_ReleaseExecutionRefusedNotApprovedRejected(observation) ==
    /\ phase = "Rejected"
    /\ (observation = "Absent")

GuardEnabled_ReleaseExecutionRefusedNotApprovedExpired(observation) ==
    /\ phase = "Expired"
    /\ (observation = "Absent")

GuardEnabled_ReleaseExecutionRefusedNotApprovedWithdrawn(observation) ==
    /\ phase = "Withdrawn"
    /\ (observation = "Absent")

GuardEnabled_ReleaseExecutionRefusedNotApprovedExecuted(observation) ==
    /\ phase = "Executed"
    /\ (observation = "Absent")

GuardEnabled_ReleaseExecutionRefusedNotApprovedExecutionRefused(observation) ==
    /\ phase = "ExecutionRefused"
    /\ (observation = "Absent")

GuardEnabled_RecordExecuted(observation, arg_operation_id, arg_request_digest) ==
    /\ phase = "Approved"
    /\ (observation = "Committed")
    /\ (arg_operation_id = operation_id)
    /\ (arg_request_digest = request_digest)
    /\ permit_issued

GuardEnabled_RecordExecutedRefusedNotAuthorized(observation, arg_operation_id, arg_request_digest) ==
    /\ phase = "Approved"
    /\ (observation = "Committed")
    /\ (arg_operation_id = operation_id)
    /\ (arg_request_digest = request_digest)
    /\ ~(permit_issued)

GuardEnabled_RecordExecutedRefusedBinding(observation, arg_operation_id, arg_request_digest) ==
    /\ phase = "Approved"
    /\ (observation = "Committed")
    /\ (IF (arg_operation_id # operation_id) THEN TRUE ELSE (arg_request_digest # request_digest))

GuardEnabled_RecordExecutedReplayed(observation, arg_operation_id, arg_request_digest) ==
    /\ phase = "Executed"
    /\ (observation = "Committed")
    /\ (arg_operation_id = operation_id)
    /\ (arg_request_digest = request_digest)

GuardEnabled_RecordExecutedReplayRefusedBinding(observation, arg_operation_id, arg_request_digest) ==
    /\ phase = "Executed"
    /\ (observation = "Committed")
    /\ (IF (arg_operation_id # operation_id) THEN TRUE ELSE (arg_request_digest # request_digest))

GuardEnabled_RecordExecutedRefusedNotApprovedOpen(observation) ==
    /\ phase = "Open"
    /\ (observation = "Committed")

GuardEnabled_RecordExecutedRefusedNotApprovedRejected(observation) ==
    /\ phase = "Rejected"
    /\ (observation = "Committed")

GuardEnabled_RecordExecutedRefusedNotApprovedExpired(observation) ==
    /\ phase = "Expired"
    /\ (observation = "Committed")

GuardEnabled_RecordExecutedRefusedNotApprovedWithdrawn(observation) ==
    /\ phase = "Withdrawn"
    /\ (observation = "Committed")

GuardEnabled_RecordExecutedRefusedNotApprovedExecutionRefused(observation) ==
    /\ phase = "ExecutionRefused"
    /\ (observation = "Committed")

GuardEnabled_CloseRefused(observation, arg_operation_id, arg_request_digest, now_ms) ==
    /\ phase = "Approved"
    /\ (observation = "Refused")
    /\ (arg_operation_id = operation_id)
    /\ (arg_request_digest = request_digest)
    /\ (now_ms < deadline_at_ms)

GuardEnabled_CloseRefusedWithPermit(observation, arg_operation_id, arg_request_digest, now_ms) ==
    /\ phase = "Approved"
    /\ (observation = "Refused")
    /\ (arg_operation_id = operation_id)
    /\ (arg_request_digest = request_digest)
    /\ (deadline_at_ms <= now_ms)
    /\ permit_issued

GuardEnabled_CloseRefusedAtDeadline(observation, arg_operation_id, arg_request_digest, now_ms) ==
    /\ phase = "Approved"
    /\ (observation = "Refused")
    /\ (arg_operation_id = operation_id)
    /\ (arg_request_digest = request_digest)
    /\ (deadline_at_ms <= now_ms)
    /\ ~(permit_issued)

GuardEnabled_CloseRefusedNotApprovedOpen(observation) ==
    /\ phase = "Open"
    /\ (observation = "Refused")

GuardEnabled_CloseRefusedNotApprovedRejected(observation) ==
    /\ phase = "Rejected"
    /\ (observation = "Refused")

GuardEnabled_CloseRefusedNotApprovedExpired(observation) ==
    /\ phase = "Expired"
    /\ (observation = "Refused")

GuardEnabled_CloseRefusedNotApprovedWithdrawn(observation) ==
    /\ phase = "Withdrawn"
    /\ (observation = "Refused")

GuardEnabled_CloseRefusedNotApprovedExecuted(observation) ==
    /\ phase = "Executed"
    /\ (observation = "Refused")

GuardEnabled_CloseRefusedNotApprovedExecutionRefused(observation) ==
    /\ phase = "ExecutionRefused"
    /\ (observation = "Refused")

GuardEnabled_SettleNoticeDeliveredRejected(delivered) ==
    /\ phase = "Rejected"
    /\ (notice = "Owed")
    /\ delivered

GuardEnabled_SettleNoticeDeliveredExpired(delivered) ==
    /\ phase = "Expired"
    /\ (notice = "Owed")
    /\ delivered

GuardEnabled_SettleNoticeDeliveredWithdrawn(delivered) ==
    /\ phase = "Withdrawn"
    /\ (notice = "Owed")
    /\ delivered

GuardEnabled_SettleNoticeDeliveredExecuted(delivered) ==
    /\ phase = "Executed"
    /\ (notice = "Owed")
    /\ delivered

GuardEnabled_SettleNoticeDeliveredExecutionRefused(delivered) ==
    /\ phase = "ExecutionRefused"
    /\ (notice = "Owed")
    /\ delivered

GuardEnabled_SettleNoticeFailedRejected(delivered) ==
    /\ phase = "Rejected"
    /\ (notice = "Owed")
    /\ ~(delivered)

GuardEnabled_SettleNoticeFailedExpired(delivered) ==
    /\ phase = "Expired"
    /\ (notice = "Owed")
    /\ ~(delivered)

GuardEnabled_SettleNoticeFailedWithdrawn(delivered) ==
    /\ phase = "Withdrawn"
    /\ (notice = "Owed")
    /\ ~(delivered)

GuardEnabled_SettleNoticeFailedExecuted(delivered) ==
    /\ phase = "Executed"
    /\ (notice = "Owed")
    /\ ~(delivered)

GuardEnabled_SettleNoticeFailedExecutionRefused(delivered) ==
    /\ phase = "ExecutionRefused"
    /\ (notice = "Owed")
    /\ ~(delivered)

GuardEnabled_SettleNoticeReplayedRejected(delivered) ==
    /\ phase = "Rejected"
    /\ (IF ((notice = "Delivered") /\ delivered) THEN TRUE ELSE ((notice = "Failed") /\ ~(delivered)))

GuardEnabled_SettleNoticeReplayedExpired(delivered) ==
    /\ phase = "Expired"
    /\ (IF ((notice = "Delivered") /\ delivered) THEN TRUE ELSE ((notice = "Failed") /\ ~(delivered)))

GuardEnabled_SettleNoticeReplayedWithdrawn(delivered) ==
    /\ phase = "Withdrawn"
    /\ (IF ((notice = "Delivered") /\ delivered) THEN TRUE ELSE ((notice = "Failed") /\ ~(delivered)))

GuardEnabled_SettleNoticeReplayedExecuted(delivered) ==
    /\ phase = "Executed"
    /\ (IF ((notice = "Delivered") /\ delivered) THEN TRUE ELSE ((notice = "Failed") /\ ~(delivered)))

GuardEnabled_SettleNoticeReplayedExecutionRefused(delivered) ==
    /\ phase = "ExecutionRefused"
    /\ (IF ((notice = "Delivered") /\ delivered) THEN TRUE ELSE ((notice = "Failed") /\ ~(delivered)))

GuardEnabled_SettleNoticeRefusedRejected(delivered) ==
    /\ phase = "Rejected"
    /\ (IF (notice = "NotRequired") THEN TRUE ELSE (IF ((notice = "Delivered") /\ ~(delivered)) THEN TRUE ELSE ((notice = "Failed") /\ delivered)))

GuardEnabled_SettleNoticeRefusedExpired(delivered) ==
    /\ phase = "Expired"
    /\ (IF (notice = "NotRequired") THEN TRUE ELSE (IF ((notice = "Delivered") /\ ~(delivered)) THEN TRUE ELSE ((notice = "Failed") /\ delivered)))

GuardEnabled_SettleNoticeRefusedWithdrawn(delivered) ==
    /\ phase = "Withdrawn"
    /\ (IF (notice = "NotRequired") THEN TRUE ELSE (IF ((notice = "Delivered") /\ ~(delivered)) THEN TRUE ELSE ((notice = "Failed") /\ delivered)))

GuardEnabled_SettleNoticeRefusedExecuted(delivered) ==
    /\ phase = "Executed"
    /\ (IF (notice = "NotRequired") THEN TRUE ELSE (IF ((notice = "Delivered") /\ ~(delivered)) THEN TRUE ELSE ((notice = "Failed") /\ delivered)))

GuardEnabled_SettleNoticeRefusedExecutionRefused(delivered) ==
    /\ phase = "ExecutionRefused"
    /\ (IF (notice = "NotRequired") THEN TRUE ELSE (IF ((notice = "Delivered") /\ ~(delivered)) THEN TRUE ELSE ((notice = "Failed") /\ delivered)))

GuardEnabled_SettleNoticeRefusedNotEndedOpen ==
    /\ phase = "Open"

GuardEnabled_SettleNoticeRefusedNotEndedApproved ==
    /\ phase = "Approved"

GuardEnabled_AuthorizeExecutionRefusedApproverRevoked(arg_operation_id, arg_request_digest, approver_current, now_ms) ==
    /\ phase = "Approved"
    /\ (arg_operation_id = operation_id)
    /\ (arg_request_digest = request_digest)
    /\ (now_ms < deadline_at_ms)
    /\ ~(approver_current)
    /\ ~(permit_issued)

GuardEnabled_AuthorizeExecutionRefusedRevokedSettlementOwed(arg_operation_id, arg_request_digest, approver_current, now_ms) ==
    /\ phase = "Approved"
    /\ (arg_operation_id = operation_id)
    /\ (arg_request_digest = request_digest)
    /\ (now_ms < deadline_at_ms)
    /\ ~(approver_current)
    /\ permit_issued

GuardEnabled_OweCleanup ==
    /\ phase = "Approved"
    /\ permit_issued
    /\ (cleanup = "NotOwed")

GuardEnabled_OweCleanupReplayed ==
    /\ phase = "Approved"
    /\ permit_issued
    /\ (cleanup = "Owed")

GuardEnabled_OweCleanupRefusedNotAuthorized ==
    /\ phase = "Approved"
    /\ ~(permit_issued)

GuardEnabled_OweCleanupRefusedNotApprovedOpen ==
    /\ phase = "Open"

GuardEnabled_OweCleanupRefusedNotApprovedRejected ==
    /\ phase = "Rejected"

GuardEnabled_OweCleanupRefusedNotApprovedExpired ==
    /\ phase = "Expired"

GuardEnabled_OweCleanupRefusedNotApprovedWithdrawn ==
    /\ phase = "Withdrawn"

GuardEnabled_OweCleanupRefusedNotApprovedExecuted ==
    /\ phase = "Executed"

GuardEnabled_OweCleanupRefusedNotApprovedExecutionRefused ==
    /\ phase = "ExecutionRefused"

GuardEnabled_SettleCleanupExecuted ==
    /\ phase = "Executed"
    /\ (cleanup = "Owed")

GuardEnabled_SettleCleanupExecutionRefused ==
    /\ phase = "ExecutionRefused"
    /\ (cleanup = "Owed")

GuardEnabled_SettleCleanupExpired ==
    /\ phase = "Expired"
    /\ (cleanup = "Owed")

GuardEnabled_SettleCleanupRefusedNotOwedRejected ==
    /\ phase = "Rejected"
    /\ (cleanup # "Owed")

GuardEnabled_SettleCleanupRefusedNotOwedExpired ==
    /\ phase = "Expired"
    /\ (cleanup # "Owed")

GuardEnabled_SettleCleanupRefusedNotOwedWithdrawn ==
    /\ phase = "Withdrawn"
    /\ (cleanup # "Owed")

GuardEnabled_SettleCleanupRefusedNotOwedExecuted ==
    /\ phase = "Executed"
    /\ (cleanup # "Owed")

GuardEnabled_SettleCleanupRefusedNotOwedExecutionRefused ==
    /\ phase = "ExecutionRefused"
    /\ (cleanup # "Owed")

GuardEnabled_SettleCleanupRefusedNotEndedOpen ==
    /\ phase = "Open"

GuardEnabled_SettleCleanupRefusedNotEndedApproved ==
    /\ phase = "Approved"

GuardEnabled_SettleReply ==
    /\ phase = "Executed"
    /\ (reply_digest = None)

GuardEnabled_SettleReplyReplayed(digest) ==
    /\ phase = "Executed"
    /\ ((reply_digest # None) /\ ((IF "value" \in DOMAIN reply_digest THEN reply_digest["value"] ELSE None) = digest))

GuardEnabled_SettleReplyRefusedOther(digest) ==
    /\ phase = "Executed"
    /\ ((reply_digest # None) /\ ((IF "value" \in DOMAIN reply_digest THEN reply_digest["value"] ELSE None) # digest))

GuardEnabled_SettleReplyRefusedNotExecutedOpen ==
    /\ phase = "Open"

GuardEnabled_SettleReplyRefusedNotExecutedApproved ==
    /\ phase = "Approved"

GuardEnabled_SettleReplyRefusedNotExecutedRejected ==
    /\ phase = "Rejected"

GuardEnabled_SettleReplyRefusedNotExecutedExpired ==
    /\ phase = "Expired"

GuardEnabled_SettleReplyRefusedNotExecutedWithdrawn ==
    /\ phase = "Withdrawn"

GuardEnabled_SettleReplyRefusedNotExecutedExecutionRefused ==
    /\ phase = "ExecutionRefused"

Checked_HoldHuman(arg_decision_id, now_ms, arg_deadline_at_ms, arg_subject_digest, arg_operation_id, arg_request_digest, arg_requester, arg_approver_id, arg_reviewer, notice_routable) ==
    /\ GuardEnabled_HoldHuman(arg_decision_id, now_ms, arg_deadline_at_ms, arg_operation_id, arg_reviewer)
    /\ IF ((GuardEnabled_HoldReview(arg_decision_id, now_ms, arg_deadline_at_ms, arg_operation_id, arg_requester, arg_reviewer)) \/ (GuardEnabled_HoldRefusedWindow(now_ms, arg_deadline_at_ms)) \/ (GuardEnabled_HoldRefusedSelfReview(now_ms, arg_deadline_at_ms, arg_requester, arg_reviewer)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ HoldHuman(arg_decision_id, now_ms, arg_deadline_at_ms, arg_subject_digest, arg_operation_id, arg_request_digest, arg_requester, arg_approver_id, arg_reviewer, notice_routable)
            /\ ambiguous_transition' = FALSE

Checked_HoldReview(arg_decision_id, now_ms, arg_deadline_at_ms, arg_subject_digest, arg_operation_id, arg_request_digest, arg_requester, arg_approver_id, arg_reviewer, notice_routable) ==
    /\ GuardEnabled_HoldReview(arg_decision_id, now_ms, arg_deadline_at_ms, arg_operation_id, arg_requester, arg_reviewer)
    /\ IF ((GuardEnabled_HoldHuman(arg_decision_id, now_ms, arg_deadline_at_ms, arg_operation_id, arg_reviewer)) \/ (GuardEnabled_HoldRefusedWindow(now_ms, arg_deadline_at_ms)) \/ (GuardEnabled_HoldRefusedSelfReview(now_ms, arg_deadline_at_ms, arg_requester, arg_reviewer)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ HoldReview(arg_decision_id, now_ms, arg_deadline_at_ms, arg_subject_digest, arg_operation_id, arg_request_digest, arg_requester, arg_approver_id, arg_reviewer, notice_routable)
            /\ ambiguous_transition' = FALSE

Checked_HoldRefusedWindow(arg_decision_id, now_ms, arg_deadline_at_ms, arg_subject_digest, arg_operation_id, arg_request_digest, arg_requester, arg_approver_id, arg_reviewer, notice_routable) ==
    /\ GuardEnabled_HoldRefusedWindow(now_ms, arg_deadline_at_ms)
    /\ IF ((GuardEnabled_HoldHuman(arg_decision_id, now_ms, arg_deadline_at_ms, arg_operation_id, arg_reviewer)) \/ (GuardEnabled_HoldReview(arg_decision_id, now_ms, arg_deadline_at_ms, arg_operation_id, arg_requester, arg_reviewer)) \/ (GuardEnabled_HoldRefusedSelfReview(now_ms, arg_deadline_at_ms, arg_requester, arg_reviewer)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ HoldRefusedWindow(arg_decision_id, now_ms, arg_deadline_at_ms, arg_subject_digest, arg_operation_id, arg_request_digest, arg_requester, arg_approver_id, arg_reviewer, notice_routable)
            /\ ambiguous_transition' = FALSE

Checked_HoldRefusedSelfReview(arg_decision_id, now_ms, arg_deadline_at_ms, arg_subject_digest, arg_operation_id, arg_request_digest, arg_requester, arg_approver_id, arg_reviewer, notice_routable) ==
    /\ GuardEnabled_HoldRefusedSelfReview(now_ms, arg_deadline_at_ms, arg_requester, arg_reviewer)
    /\ IF ((GuardEnabled_HoldHuman(arg_decision_id, now_ms, arg_deadline_at_ms, arg_operation_id, arg_reviewer)) \/ (GuardEnabled_HoldReview(arg_decision_id, now_ms, arg_deadline_at_ms, arg_operation_id, arg_requester, arg_reviewer)) \/ (GuardEnabled_HoldRefusedWindow(now_ms, arg_deadline_at_ms)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ HoldRefusedSelfReview(arg_decision_id, now_ms, arg_deadline_at_ms, arg_subject_digest, arg_operation_id, arg_request_digest, arg_requester, arg_approver_id, arg_reviewer, notice_routable)
            /\ ambiguous_transition' = FALSE

Checked_HoldReplayedOpen(arg_decision_id, now_ms, arg_deadline_at_ms, arg_subject_digest, arg_operation_id, arg_request_digest, arg_requester, arg_approver_id, arg_reviewer, notice_routable) ==
    /\ GuardEnabled_HoldReplayedOpen(arg_decision_id, arg_deadline_at_ms, arg_subject_digest, arg_operation_id, arg_request_digest, arg_requester, arg_approver_id, arg_reviewer, notice_routable)
    /\ IF ((GuardEnabled_HoldConflictOpen(arg_decision_id, arg_deadline_at_ms, arg_subject_digest, arg_operation_id, arg_request_digest, arg_requester, arg_approver_id, arg_reviewer, notice_routable)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ HoldReplayedOpen(arg_decision_id, now_ms, arg_deadline_at_ms, arg_subject_digest, arg_operation_id, arg_request_digest, arg_requester, arg_approver_id, arg_reviewer, notice_routable)
            /\ ambiguous_transition' = FALSE

Checked_HoldReplayedApproved(arg_decision_id, now_ms, arg_deadline_at_ms, arg_subject_digest, arg_operation_id, arg_request_digest, arg_requester, arg_approver_id, arg_reviewer, notice_routable) ==
    /\ GuardEnabled_HoldReplayedApproved(arg_decision_id, arg_deadline_at_ms, arg_subject_digest, arg_operation_id, arg_request_digest, arg_requester, arg_approver_id, arg_reviewer, notice_routable)
    /\ IF ((GuardEnabled_HoldConflictApproved(arg_decision_id, arg_deadline_at_ms, arg_subject_digest, arg_operation_id, arg_request_digest, arg_requester, arg_approver_id, arg_reviewer, notice_routable)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ HoldReplayedApproved(arg_decision_id, now_ms, arg_deadline_at_ms, arg_subject_digest, arg_operation_id, arg_request_digest, arg_requester, arg_approver_id, arg_reviewer, notice_routable)
            /\ ambiguous_transition' = FALSE

Checked_HoldReplayedRejected(arg_decision_id, now_ms, arg_deadline_at_ms, arg_subject_digest, arg_operation_id, arg_request_digest, arg_requester, arg_approver_id, arg_reviewer, notice_routable) ==
    /\ GuardEnabled_HoldReplayedRejected(arg_decision_id, arg_deadline_at_ms, arg_subject_digest, arg_operation_id, arg_request_digest, arg_requester, arg_approver_id, arg_reviewer, notice_routable)
    /\ IF ((GuardEnabled_HoldConflictRejected(arg_decision_id, arg_deadline_at_ms, arg_subject_digest, arg_operation_id, arg_request_digest, arg_requester, arg_approver_id, arg_reviewer, notice_routable)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ HoldReplayedRejected(arg_decision_id, now_ms, arg_deadline_at_ms, arg_subject_digest, arg_operation_id, arg_request_digest, arg_requester, arg_approver_id, arg_reviewer, notice_routable)
            /\ ambiguous_transition' = FALSE

Checked_HoldReplayedExpired(arg_decision_id, now_ms, arg_deadline_at_ms, arg_subject_digest, arg_operation_id, arg_request_digest, arg_requester, arg_approver_id, arg_reviewer, notice_routable) ==
    /\ GuardEnabled_HoldReplayedExpired(arg_decision_id, arg_deadline_at_ms, arg_subject_digest, arg_operation_id, arg_request_digest, arg_requester, arg_approver_id, arg_reviewer, notice_routable)
    /\ IF ((GuardEnabled_HoldConflictExpired(arg_decision_id, arg_deadline_at_ms, arg_subject_digest, arg_operation_id, arg_request_digest, arg_requester, arg_approver_id, arg_reviewer, notice_routable)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ HoldReplayedExpired(arg_decision_id, now_ms, arg_deadline_at_ms, arg_subject_digest, arg_operation_id, arg_request_digest, arg_requester, arg_approver_id, arg_reviewer, notice_routable)
            /\ ambiguous_transition' = FALSE

Checked_HoldReplayedWithdrawn(arg_decision_id, now_ms, arg_deadline_at_ms, arg_subject_digest, arg_operation_id, arg_request_digest, arg_requester, arg_approver_id, arg_reviewer, notice_routable) ==
    /\ GuardEnabled_HoldReplayedWithdrawn(arg_decision_id, arg_deadline_at_ms, arg_subject_digest, arg_operation_id, arg_request_digest, arg_requester, arg_approver_id, arg_reviewer, notice_routable)
    /\ IF ((GuardEnabled_HoldConflictWithdrawn(arg_decision_id, arg_deadline_at_ms, arg_subject_digest, arg_operation_id, arg_request_digest, arg_requester, arg_approver_id, arg_reviewer, notice_routable)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ HoldReplayedWithdrawn(arg_decision_id, now_ms, arg_deadline_at_ms, arg_subject_digest, arg_operation_id, arg_request_digest, arg_requester, arg_approver_id, arg_reviewer, notice_routable)
            /\ ambiguous_transition' = FALSE

Checked_HoldReplayedExecuted(arg_decision_id, now_ms, arg_deadline_at_ms, arg_subject_digest, arg_operation_id, arg_request_digest, arg_requester, arg_approver_id, arg_reviewer, notice_routable) ==
    /\ GuardEnabled_HoldReplayedExecuted(arg_decision_id, arg_deadline_at_ms, arg_subject_digest, arg_operation_id, arg_request_digest, arg_requester, arg_approver_id, arg_reviewer, notice_routable)
    /\ IF ((GuardEnabled_HoldConflictExecuted(arg_decision_id, arg_deadline_at_ms, arg_subject_digest, arg_operation_id, arg_request_digest, arg_requester, arg_approver_id, arg_reviewer, notice_routable)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ HoldReplayedExecuted(arg_decision_id, now_ms, arg_deadline_at_ms, arg_subject_digest, arg_operation_id, arg_request_digest, arg_requester, arg_approver_id, arg_reviewer, notice_routable)
            /\ ambiguous_transition' = FALSE

Checked_HoldReplayedExecutionRefused(arg_decision_id, now_ms, arg_deadline_at_ms, arg_subject_digest, arg_operation_id, arg_request_digest, arg_requester, arg_approver_id, arg_reviewer, notice_routable) ==
    /\ GuardEnabled_HoldReplayedExecutionRefused(arg_decision_id, arg_deadline_at_ms, arg_subject_digest, arg_operation_id, arg_request_digest, arg_requester, arg_approver_id, arg_reviewer, notice_routable)
    /\ IF ((GuardEnabled_HoldConflictExecutionRefused(arg_decision_id, arg_deadline_at_ms, arg_subject_digest, arg_operation_id, arg_request_digest, arg_requester, arg_approver_id, arg_reviewer, notice_routable)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ HoldReplayedExecutionRefused(arg_decision_id, now_ms, arg_deadline_at_ms, arg_subject_digest, arg_operation_id, arg_request_digest, arg_requester, arg_approver_id, arg_reviewer, notice_routable)
            /\ ambiguous_transition' = FALSE

Checked_HoldConflictOpen(arg_decision_id, now_ms, arg_deadline_at_ms, arg_subject_digest, arg_operation_id, arg_request_digest, arg_requester, arg_approver_id, arg_reviewer, notice_routable) ==
    /\ GuardEnabled_HoldConflictOpen(arg_decision_id, arg_deadline_at_ms, arg_subject_digest, arg_operation_id, arg_request_digest, arg_requester, arg_approver_id, arg_reviewer, notice_routable)
    /\ IF ((GuardEnabled_HoldReplayedOpen(arg_decision_id, arg_deadline_at_ms, arg_subject_digest, arg_operation_id, arg_request_digest, arg_requester, arg_approver_id, arg_reviewer, notice_routable)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ HoldConflictOpen(arg_decision_id, now_ms, arg_deadline_at_ms, arg_subject_digest, arg_operation_id, arg_request_digest, arg_requester, arg_approver_id, arg_reviewer, notice_routable)
            /\ ambiguous_transition' = FALSE

Checked_HoldConflictApproved(arg_decision_id, now_ms, arg_deadline_at_ms, arg_subject_digest, arg_operation_id, arg_request_digest, arg_requester, arg_approver_id, arg_reviewer, notice_routable) ==
    /\ GuardEnabled_HoldConflictApproved(arg_decision_id, arg_deadline_at_ms, arg_subject_digest, arg_operation_id, arg_request_digest, arg_requester, arg_approver_id, arg_reviewer, notice_routable)
    /\ IF ((GuardEnabled_HoldReplayedApproved(arg_decision_id, arg_deadline_at_ms, arg_subject_digest, arg_operation_id, arg_request_digest, arg_requester, arg_approver_id, arg_reviewer, notice_routable)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ HoldConflictApproved(arg_decision_id, now_ms, arg_deadline_at_ms, arg_subject_digest, arg_operation_id, arg_request_digest, arg_requester, arg_approver_id, arg_reviewer, notice_routable)
            /\ ambiguous_transition' = FALSE

Checked_HoldConflictRejected(arg_decision_id, now_ms, arg_deadline_at_ms, arg_subject_digest, arg_operation_id, arg_request_digest, arg_requester, arg_approver_id, arg_reviewer, notice_routable) ==
    /\ GuardEnabled_HoldConflictRejected(arg_decision_id, arg_deadline_at_ms, arg_subject_digest, arg_operation_id, arg_request_digest, arg_requester, arg_approver_id, arg_reviewer, notice_routable)
    /\ IF ((GuardEnabled_HoldReplayedRejected(arg_decision_id, arg_deadline_at_ms, arg_subject_digest, arg_operation_id, arg_request_digest, arg_requester, arg_approver_id, arg_reviewer, notice_routable)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ HoldConflictRejected(arg_decision_id, now_ms, arg_deadline_at_ms, arg_subject_digest, arg_operation_id, arg_request_digest, arg_requester, arg_approver_id, arg_reviewer, notice_routable)
            /\ ambiguous_transition' = FALSE

Checked_HoldConflictExpired(arg_decision_id, now_ms, arg_deadline_at_ms, arg_subject_digest, arg_operation_id, arg_request_digest, arg_requester, arg_approver_id, arg_reviewer, notice_routable) ==
    /\ GuardEnabled_HoldConflictExpired(arg_decision_id, arg_deadline_at_ms, arg_subject_digest, arg_operation_id, arg_request_digest, arg_requester, arg_approver_id, arg_reviewer, notice_routable)
    /\ IF ((GuardEnabled_HoldReplayedExpired(arg_decision_id, arg_deadline_at_ms, arg_subject_digest, arg_operation_id, arg_request_digest, arg_requester, arg_approver_id, arg_reviewer, notice_routable)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ HoldConflictExpired(arg_decision_id, now_ms, arg_deadline_at_ms, arg_subject_digest, arg_operation_id, arg_request_digest, arg_requester, arg_approver_id, arg_reviewer, notice_routable)
            /\ ambiguous_transition' = FALSE

Checked_HoldConflictWithdrawn(arg_decision_id, now_ms, arg_deadline_at_ms, arg_subject_digest, arg_operation_id, arg_request_digest, arg_requester, arg_approver_id, arg_reviewer, notice_routable) ==
    /\ GuardEnabled_HoldConflictWithdrawn(arg_decision_id, arg_deadline_at_ms, arg_subject_digest, arg_operation_id, arg_request_digest, arg_requester, arg_approver_id, arg_reviewer, notice_routable)
    /\ IF ((GuardEnabled_HoldReplayedWithdrawn(arg_decision_id, arg_deadline_at_ms, arg_subject_digest, arg_operation_id, arg_request_digest, arg_requester, arg_approver_id, arg_reviewer, notice_routable)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ HoldConflictWithdrawn(arg_decision_id, now_ms, arg_deadline_at_ms, arg_subject_digest, arg_operation_id, arg_request_digest, arg_requester, arg_approver_id, arg_reviewer, notice_routable)
            /\ ambiguous_transition' = FALSE

Checked_HoldConflictExecuted(arg_decision_id, now_ms, arg_deadline_at_ms, arg_subject_digest, arg_operation_id, arg_request_digest, arg_requester, arg_approver_id, arg_reviewer, notice_routable) ==
    /\ GuardEnabled_HoldConflictExecuted(arg_decision_id, arg_deadline_at_ms, arg_subject_digest, arg_operation_id, arg_request_digest, arg_requester, arg_approver_id, arg_reviewer, notice_routable)
    /\ IF ((GuardEnabled_HoldReplayedExecuted(arg_decision_id, arg_deadline_at_ms, arg_subject_digest, arg_operation_id, arg_request_digest, arg_requester, arg_approver_id, arg_reviewer, notice_routable)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ HoldConflictExecuted(arg_decision_id, now_ms, arg_deadline_at_ms, arg_subject_digest, arg_operation_id, arg_request_digest, arg_requester, arg_approver_id, arg_reviewer, notice_routable)
            /\ ambiguous_transition' = FALSE

Checked_HoldConflictExecutionRefused(arg_decision_id, now_ms, arg_deadline_at_ms, arg_subject_digest, arg_operation_id, arg_request_digest, arg_requester, arg_approver_id, arg_reviewer, notice_routable) ==
    /\ GuardEnabled_HoldConflictExecutionRefused(arg_decision_id, arg_deadline_at_ms, arg_subject_digest, arg_operation_id, arg_request_digest, arg_requester, arg_approver_id, arg_reviewer, notice_routable)
    /\ IF ((GuardEnabled_HoldReplayedExecutionRefused(arg_decision_id, arg_deadline_at_ms, arg_subject_digest, arg_operation_id, arg_request_digest, arg_requester, arg_approver_id, arg_reviewer, notice_routable)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ HoldConflictExecutionRefused(arg_decision_id, now_ms, arg_deadline_at_ms, arg_subject_digest, arg_operation_id, arg_request_digest, arg_requester, arg_approver_id, arg_reviewer, notice_routable)
            /\ ambiguous_transition' = FALSE

Checked_PresentAtDeadline(audience, digest, complete, link_served_digest, presented_at_ms, now_ms) ==
    /\ GuardEnabled_PresentAtDeadline(now_ms)
    /\ IF ((GuardEnabled_PresentRefusedSubjectChanged(digest, now_ms)) \/ (GuardEnabled_PresentRefusedIncomplete(digest, complete, link_served_digest, now_ms)) \/ (GuardEnabled_PresentToApprover(audience, digest, complete, link_served_digest, presented_at_ms, now_ms)) \/ (GuardEnabled_PresentRefusedUntimed(audience, digest, complete, link_served_digest, presented_at_ms, now_ms)) \/ (GuardEnabled_PresentRefusedWrongApproverAudience(audience, digest, complete, link_served_digest, now_ms)) \/ (GuardEnabled_PresentToReviewer(audience, digest, complete, link_served_digest, now_ms)) \/ (GuardEnabled_PresentRefusedWrongReviewerAudience(audience, digest, complete, link_served_digest, now_ms)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ PresentAtDeadline(audience, digest, complete, link_served_digest, presented_at_ms, now_ms)
            /\ ambiguous_transition' = FALSE

Checked_PresentRefusedSubjectChanged(audience, digest, complete, link_served_digest, presented_at_ms, now_ms) ==
    /\ GuardEnabled_PresentRefusedSubjectChanged(digest, now_ms)
    /\ IF ((GuardEnabled_PresentAtDeadline(now_ms)) \/ (GuardEnabled_PresentRefusedIncomplete(digest, complete, link_served_digest, now_ms)) \/ (GuardEnabled_PresentToApprover(audience, digest, complete, link_served_digest, presented_at_ms, now_ms)) \/ (GuardEnabled_PresentRefusedUntimed(audience, digest, complete, link_served_digest, presented_at_ms, now_ms)) \/ (GuardEnabled_PresentRefusedWrongApproverAudience(audience, digest, complete, link_served_digest, now_ms)) \/ (GuardEnabled_PresentToReviewer(audience, digest, complete, link_served_digest, now_ms)) \/ (GuardEnabled_PresentRefusedWrongReviewerAudience(audience, digest, complete, link_served_digest, now_ms)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ PresentRefusedSubjectChanged(audience, digest, complete, link_served_digest, presented_at_ms, now_ms)
            /\ ambiguous_transition' = FALSE

Checked_PresentRefusedIncomplete(audience, digest, complete, link_served_digest, presented_at_ms, now_ms) ==
    /\ GuardEnabled_PresentRefusedIncomplete(digest, complete, link_served_digest, now_ms)
    /\ IF ((GuardEnabled_PresentAtDeadline(now_ms)) \/ (GuardEnabled_PresentRefusedSubjectChanged(digest, now_ms)) \/ (GuardEnabled_PresentToApprover(audience, digest, complete, link_served_digest, presented_at_ms, now_ms)) \/ (GuardEnabled_PresentRefusedUntimed(audience, digest, complete, link_served_digest, presented_at_ms, now_ms)) \/ (GuardEnabled_PresentRefusedWrongApproverAudience(audience, digest, complete, link_served_digest, now_ms)) \/ (GuardEnabled_PresentToReviewer(audience, digest, complete, link_served_digest, now_ms)) \/ (GuardEnabled_PresentRefusedWrongReviewerAudience(audience, digest, complete, link_served_digest, now_ms)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ PresentRefusedIncomplete(audience, digest, complete, link_served_digest, presented_at_ms, now_ms)
            /\ ambiguous_transition' = FALSE

Checked_PresentToApprover(audience, digest, complete, link_served_digest, presented_at_ms, now_ms) ==
    /\ GuardEnabled_PresentToApprover(audience, digest, complete, link_served_digest, presented_at_ms, now_ms)
    /\ IF ((GuardEnabled_PresentAtDeadline(now_ms)) \/ (GuardEnabled_PresentRefusedSubjectChanged(digest, now_ms)) \/ (GuardEnabled_PresentRefusedIncomplete(digest, complete, link_served_digest, now_ms)) \/ (GuardEnabled_PresentRefusedUntimed(audience, digest, complete, link_served_digest, presented_at_ms, now_ms)) \/ (GuardEnabled_PresentRefusedWrongApproverAudience(audience, digest, complete, link_served_digest, now_ms)) \/ (GuardEnabled_PresentToReviewer(audience, digest, complete, link_served_digest, now_ms)) \/ (GuardEnabled_PresentRefusedWrongReviewerAudience(audience, digest, complete, link_served_digest, now_ms)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ PresentToApprover(audience, digest, complete, link_served_digest, presented_at_ms, now_ms)
            /\ ambiguous_transition' = FALSE

Checked_PresentRefusedUntimed(audience, digest, complete, link_served_digest, presented_at_ms, now_ms) ==
    /\ GuardEnabled_PresentRefusedUntimed(audience, digest, complete, link_served_digest, presented_at_ms, now_ms)
    /\ IF ((GuardEnabled_PresentAtDeadline(now_ms)) \/ (GuardEnabled_PresentRefusedSubjectChanged(digest, now_ms)) \/ (GuardEnabled_PresentRefusedIncomplete(digest, complete, link_served_digest, now_ms)) \/ (GuardEnabled_PresentToApprover(audience, digest, complete, link_served_digest, presented_at_ms, now_ms)) \/ (GuardEnabled_PresentRefusedWrongApproverAudience(audience, digest, complete, link_served_digest, now_ms)) \/ (GuardEnabled_PresentToReviewer(audience, digest, complete, link_served_digest, now_ms)) \/ (GuardEnabled_PresentRefusedWrongReviewerAudience(audience, digest, complete, link_served_digest, now_ms)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ PresentRefusedUntimed(audience, digest, complete, link_served_digest, presented_at_ms, now_ms)
            /\ ambiguous_transition' = FALSE

Checked_PresentRefusedWrongApproverAudience(audience, digest, complete, link_served_digest, presented_at_ms, now_ms) ==
    /\ GuardEnabled_PresentRefusedWrongApproverAudience(audience, digest, complete, link_served_digest, now_ms)
    /\ IF ((GuardEnabled_PresentAtDeadline(now_ms)) \/ (GuardEnabled_PresentRefusedSubjectChanged(digest, now_ms)) \/ (GuardEnabled_PresentRefusedIncomplete(digest, complete, link_served_digest, now_ms)) \/ (GuardEnabled_PresentToApprover(audience, digest, complete, link_served_digest, presented_at_ms, now_ms)) \/ (GuardEnabled_PresentRefusedUntimed(audience, digest, complete, link_served_digest, presented_at_ms, now_ms)) \/ (GuardEnabled_PresentToReviewer(audience, digest, complete, link_served_digest, now_ms)) \/ (GuardEnabled_PresentRefusedWrongReviewerAudience(audience, digest, complete, link_served_digest, now_ms)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ PresentRefusedWrongApproverAudience(audience, digest, complete, link_served_digest, presented_at_ms, now_ms)
            /\ ambiguous_transition' = FALSE

Checked_PresentToReviewer(audience, digest, complete, link_served_digest, presented_at_ms, now_ms) ==
    /\ GuardEnabled_PresentToReviewer(audience, digest, complete, link_served_digest, now_ms)
    /\ IF ((GuardEnabled_PresentAtDeadline(now_ms)) \/ (GuardEnabled_PresentRefusedSubjectChanged(digest, now_ms)) \/ (GuardEnabled_PresentRefusedIncomplete(digest, complete, link_served_digest, now_ms)) \/ (GuardEnabled_PresentToApprover(audience, digest, complete, link_served_digest, presented_at_ms, now_ms)) \/ (GuardEnabled_PresentRefusedUntimed(audience, digest, complete, link_served_digest, presented_at_ms, now_ms)) \/ (GuardEnabled_PresentRefusedWrongApproverAudience(audience, digest, complete, link_served_digest, now_ms)) \/ (GuardEnabled_PresentRefusedWrongReviewerAudience(audience, digest, complete, link_served_digest, now_ms)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ PresentToReviewer(audience, digest, complete, link_served_digest, presented_at_ms, now_ms)
            /\ ambiguous_transition' = FALSE

Checked_PresentRefusedWrongReviewerAudience(audience, digest, complete, link_served_digest, presented_at_ms, now_ms) ==
    /\ GuardEnabled_PresentRefusedWrongReviewerAudience(audience, digest, complete, link_served_digest, now_ms)
    /\ IF ((GuardEnabled_PresentAtDeadline(now_ms)) \/ (GuardEnabled_PresentRefusedSubjectChanged(digest, now_ms)) \/ (GuardEnabled_PresentRefusedIncomplete(digest, complete, link_served_digest, now_ms)) \/ (GuardEnabled_PresentToApprover(audience, digest, complete, link_served_digest, presented_at_ms, now_ms)) \/ (GuardEnabled_PresentRefusedUntimed(audience, digest, complete, link_served_digest, presented_at_ms, now_ms)) \/ (GuardEnabled_PresentRefusedWrongApproverAudience(audience, digest, complete, link_served_digest, now_ms)) \/ (GuardEnabled_PresentToReviewer(audience, digest, complete, link_served_digest, now_ms)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ PresentRefusedWrongReviewerAudience(audience, digest, complete, link_served_digest, presented_at_ms, now_ms)
            /\ ambiguous_transition' = FALSE

Checked_PresentRefusedNotOpenApproved(audience, digest, complete, link_served_digest, presented_at_ms, now_ms) ==
    /\ PresentRefusedNotOpenApproved(audience, digest, complete, link_served_digest, presented_at_ms, now_ms)
    /\ ambiguous_transition' = FALSE

Checked_PresentRefusedNotOpenRejected(audience, digest, complete, link_served_digest, presented_at_ms, now_ms) ==
    /\ PresentRefusedNotOpenRejected(audience, digest, complete, link_served_digest, presented_at_ms, now_ms)
    /\ ambiguous_transition' = FALSE

Checked_PresentRefusedNotOpenExpired(audience, digest, complete, link_served_digest, presented_at_ms, now_ms) ==
    /\ PresentRefusedNotOpenExpired(audience, digest, complete, link_served_digest, presented_at_ms, now_ms)
    /\ ambiguous_transition' = FALSE

Checked_PresentRefusedNotOpenWithdrawn(audience, digest, complete, link_served_digest, presented_at_ms, now_ms) ==
    /\ PresentRefusedNotOpenWithdrawn(audience, digest, complete, link_served_digest, presented_at_ms, now_ms)
    /\ ambiguous_transition' = FALSE

Checked_PresentRefusedNotOpenExecuted(audience, digest, complete, link_served_digest, presented_at_ms, now_ms) ==
    /\ PresentRefusedNotOpenExecuted(audience, digest, complete, link_served_digest, presented_at_ms, now_ms)
    /\ ambiguous_transition' = FALSE

Checked_PresentRefusedNotOpenExecutionRefused(audience, digest, complete, link_served_digest, presented_at_ms, now_ms) ==
    /\ PresentRefusedNotOpenExecutionRefused(audience, digest, complete, link_served_digest, presented_at_ms, now_ms)
    /\ ambiguous_transition' = FALSE

Checked_DecideAtDeadline(approve, arg_approver_id, decider, digest, arg_evidence_digest, eligible, carried_presentation_at_ms, carried_audience, carried_digest, carried_complete, carried_link_served_digest, observed_at_ms, now_ms) ==
    /\ GuardEnabled_DecideAtDeadline(now_ms)
    /\ IF ((GuardEnabled_DecideRefusedReviewStage(now_ms)) \/ (GuardEnabled_DecideRefusedEvidenceRequired(arg_evidence_digest, now_ms)) \/ (GuardEnabled_DecideRefusedSubjectChanged(digest, arg_evidence_digest, now_ms)) \/ (GuardEnabled_DecideRefusedNotEligible(arg_approver_id, digest, arg_evidence_digest, eligible, now_ms)) \/ (GuardEnabled_DecideRefusedSelfApproval(arg_approver_id, decider, digest, arg_evidence_digest, eligible, now_ms)) \/ (GuardEnabled_DecideRefusedPresentationIncomplete(arg_approver_id, decider, digest, arg_evidence_digest, eligible, carried_presentation_at_ms, carried_audience, carried_digest, carried_complete, carried_link_served_digest, now_ms)) \/ (GuardEnabled_DecideRefusedDecidedBeforePresentation(arg_approver_id, decider, digest, arg_evidence_digest, eligible, carried_presentation_at_ms, carried_audience, carried_digest, carried_complete, carried_link_served_digest, observed_at_ms, now_ms)) \/ (GuardEnabled_DecideApproved(approve, arg_approver_id, decider, digest, arg_evidence_digest, eligible, carried_presentation_at_ms, carried_audience, carried_digest, carried_complete, carried_link_served_digest, observed_at_ms, now_ms)) \/ (GuardEnabled_DecideRejected(approve, arg_approver_id, decider, digest, arg_evidence_digest, eligible, carried_presentation_at_ms, carried_audience, carried_digest, carried_complete, carried_link_served_digest, observed_at_ms, now_ms)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ DecideAtDeadline(approve, arg_approver_id, decider, digest, arg_evidence_digest, eligible, carried_presentation_at_ms, carried_audience, carried_digest, carried_complete, carried_link_served_digest, observed_at_ms, now_ms)
            /\ ambiguous_transition' = FALSE

Checked_DecideRefusedReviewStage(approve, arg_approver_id, decider, digest, arg_evidence_digest, eligible, carried_presentation_at_ms, carried_audience, carried_digest, carried_complete, carried_link_served_digest, observed_at_ms, now_ms) ==
    /\ GuardEnabled_DecideRefusedReviewStage(now_ms)
    /\ IF ((GuardEnabled_DecideAtDeadline(now_ms)) \/ (GuardEnabled_DecideRefusedEvidenceRequired(arg_evidence_digest, now_ms)) \/ (GuardEnabled_DecideRefusedSubjectChanged(digest, arg_evidence_digest, now_ms)) \/ (GuardEnabled_DecideRefusedNotEligible(arg_approver_id, digest, arg_evidence_digest, eligible, now_ms)) \/ (GuardEnabled_DecideRefusedSelfApproval(arg_approver_id, decider, digest, arg_evidence_digest, eligible, now_ms)) \/ (GuardEnabled_DecideRefusedPresentationIncomplete(arg_approver_id, decider, digest, arg_evidence_digest, eligible, carried_presentation_at_ms, carried_audience, carried_digest, carried_complete, carried_link_served_digest, now_ms)) \/ (GuardEnabled_DecideRefusedDecidedBeforePresentation(arg_approver_id, decider, digest, arg_evidence_digest, eligible, carried_presentation_at_ms, carried_audience, carried_digest, carried_complete, carried_link_served_digest, observed_at_ms, now_ms)) \/ (GuardEnabled_DecideApproved(approve, arg_approver_id, decider, digest, arg_evidence_digest, eligible, carried_presentation_at_ms, carried_audience, carried_digest, carried_complete, carried_link_served_digest, observed_at_ms, now_ms)) \/ (GuardEnabled_DecideRejected(approve, arg_approver_id, decider, digest, arg_evidence_digest, eligible, carried_presentation_at_ms, carried_audience, carried_digest, carried_complete, carried_link_served_digest, observed_at_ms, now_ms)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ DecideRefusedReviewStage(approve, arg_approver_id, decider, digest, arg_evidence_digest, eligible, carried_presentation_at_ms, carried_audience, carried_digest, carried_complete, carried_link_served_digest, observed_at_ms, now_ms)
            /\ ambiguous_transition' = FALSE

Checked_DecideRefusedEvidenceRequired(approve, arg_approver_id, decider, digest, arg_evidence_digest, eligible, carried_presentation_at_ms, carried_audience, carried_digest, carried_complete, carried_link_served_digest, observed_at_ms, now_ms) ==
    /\ GuardEnabled_DecideRefusedEvidenceRequired(arg_evidence_digest, now_ms)
    /\ IF ((GuardEnabled_DecideAtDeadline(now_ms)) \/ (GuardEnabled_DecideRefusedReviewStage(now_ms)) \/ (GuardEnabled_DecideRefusedSubjectChanged(digest, arg_evidence_digest, now_ms)) \/ (GuardEnabled_DecideRefusedNotEligible(arg_approver_id, digest, arg_evidence_digest, eligible, now_ms)) \/ (GuardEnabled_DecideRefusedSelfApproval(arg_approver_id, decider, digest, arg_evidence_digest, eligible, now_ms)) \/ (GuardEnabled_DecideRefusedPresentationIncomplete(arg_approver_id, decider, digest, arg_evidence_digest, eligible, carried_presentation_at_ms, carried_audience, carried_digest, carried_complete, carried_link_served_digest, now_ms)) \/ (GuardEnabled_DecideRefusedDecidedBeforePresentation(arg_approver_id, decider, digest, arg_evidence_digest, eligible, carried_presentation_at_ms, carried_audience, carried_digest, carried_complete, carried_link_served_digest, observed_at_ms, now_ms)) \/ (GuardEnabled_DecideApproved(approve, arg_approver_id, decider, digest, arg_evidence_digest, eligible, carried_presentation_at_ms, carried_audience, carried_digest, carried_complete, carried_link_served_digest, observed_at_ms, now_ms)) \/ (GuardEnabled_DecideRejected(approve, arg_approver_id, decider, digest, arg_evidence_digest, eligible, carried_presentation_at_ms, carried_audience, carried_digest, carried_complete, carried_link_served_digest, observed_at_ms, now_ms)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ DecideRefusedEvidenceRequired(approve, arg_approver_id, decider, digest, arg_evidence_digest, eligible, carried_presentation_at_ms, carried_audience, carried_digest, carried_complete, carried_link_served_digest, observed_at_ms, now_ms)
            /\ ambiguous_transition' = FALSE

Checked_DecideRefusedSubjectChanged(approve, arg_approver_id, decider, digest, arg_evidence_digest, eligible, carried_presentation_at_ms, carried_audience, carried_digest, carried_complete, carried_link_served_digest, observed_at_ms, now_ms) ==
    /\ GuardEnabled_DecideRefusedSubjectChanged(digest, arg_evidence_digest, now_ms)
    /\ IF ((GuardEnabled_DecideAtDeadline(now_ms)) \/ (GuardEnabled_DecideRefusedReviewStage(now_ms)) \/ (GuardEnabled_DecideRefusedEvidenceRequired(arg_evidence_digest, now_ms)) \/ (GuardEnabled_DecideRefusedNotEligible(arg_approver_id, digest, arg_evidence_digest, eligible, now_ms)) \/ (GuardEnabled_DecideRefusedSelfApproval(arg_approver_id, decider, digest, arg_evidence_digest, eligible, now_ms)) \/ (GuardEnabled_DecideRefusedPresentationIncomplete(arg_approver_id, decider, digest, arg_evidence_digest, eligible, carried_presentation_at_ms, carried_audience, carried_digest, carried_complete, carried_link_served_digest, now_ms)) \/ (GuardEnabled_DecideRefusedDecidedBeforePresentation(arg_approver_id, decider, digest, arg_evidence_digest, eligible, carried_presentation_at_ms, carried_audience, carried_digest, carried_complete, carried_link_served_digest, observed_at_ms, now_ms)) \/ (GuardEnabled_DecideApproved(approve, arg_approver_id, decider, digest, arg_evidence_digest, eligible, carried_presentation_at_ms, carried_audience, carried_digest, carried_complete, carried_link_served_digest, observed_at_ms, now_ms)) \/ (GuardEnabled_DecideRejected(approve, arg_approver_id, decider, digest, arg_evidence_digest, eligible, carried_presentation_at_ms, carried_audience, carried_digest, carried_complete, carried_link_served_digest, observed_at_ms, now_ms)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ DecideRefusedSubjectChanged(approve, arg_approver_id, decider, digest, arg_evidence_digest, eligible, carried_presentation_at_ms, carried_audience, carried_digest, carried_complete, carried_link_served_digest, observed_at_ms, now_ms)
            /\ ambiguous_transition' = FALSE

Checked_DecideRefusedNotEligible(approve, arg_approver_id, decider, digest, arg_evidence_digest, eligible, carried_presentation_at_ms, carried_audience, carried_digest, carried_complete, carried_link_served_digest, observed_at_ms, now_ms) ==
    /\ GuardEnabled_DecideRefusedNotEligible(arg_approver_id, digest, arg_evidence_digest, eligible, now_ms)
    /\ IF ((GuardEnabled_DecideAtDeadline(now_ms)) \/ (GuardEnabled_DecideRefusedReviewStage(now_ms)) \/ (GuardEnabled_DecideRefusedEvidenceRequired(arg_evidence_digest, now_ms)) \/ (GuardEnabled_DecideRefusedSubjectChanged(digest, arg_evidence_digest, now_ms)) \/ (GuardEnabled_DecideRefusedSelfApproval(arg_approver_id, decider, digest, arg_evidence_digest, eligible, now_ms)) \/ (GuardEnabled_DecideRefusedPresentationIncomplete(arg_approver_id, decider, digest, arg_evidence_digest, eligible, carried_presentation_at_ms, carried_audience, carried_digest, carried_complete, carried_link_served_digest, now_ms)) \/ (GuardEnabled_DecideRefusedDecidedBeforePresentation(arg_approver_id, decider, digest, arg_evidence_digest, eligible, carried_presentation_at_ms, carried_audience, carried_digest, carried_complete, carried_link_served_digest, observed_at_ms, now_ms)) \/ (GuardEnabled_DecideApproved(approve, arg_approver_id, decider, digest, arg_evidence_digest, eligible, carried_presentation_at_ms, carried_audience, carried_digest, carried_complete, carried_link_served_digest, observed_at_ms, now_ms)) \/ (GuardEnabled_DecideRejected(approve, arg_approver_id, decider, digest, arg_evidence_digest, eligible, carried_presentation_at_ms, carried_audience, carried_digest, carried_complete, carried_link_served_digest, observed_at_ms, now_ms)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ DecideRefusedNotEligible(approve, arg_approver_id, decider, digest, arg_evidence_digest, eligible, carried_presentation_at_ms, carried_audience, carried_digest, carried_complete, carried_link_served_digest, observed_at_ms, now_ms)
            /\ ambiguous_transition' = FALSE

Checked_DecideRefusedSelfApproval(approve, arg_approver_id, decider, digest, arg_evidence_digest, eligible, carried_presentation_at_ms, carried_audience, carried_digest, carried_complete, carried_link_served_digest, observed_at_ms, now_ms) ==
    /\ GuardEnabled_DecideRefusedSelfApproval(arg_approver_id, decider, digest, arg_evidence_digest, eligible, now_ms)
    /\ IF ((GuardEnabled_DecideAtDeadline(now_ms)) \/ (GuardEnabled_DecideRefusedReviewStage(now_ms)) \/ (GuardEnabled_DecideRefusedEvidenceRequired(arg_evidence_digest, now_ms)) \/ (GuardEnabled_DecideRefusedSubjectChanged(digest, arg_evidence_digest, now_ms)) \/ (GuardEnabled_DecideRefusedNotEligible(arg_approver_id, digest, arg_evidence_digest, eligible, now_ms)) \/ (GuardEnabled_DecideRefusedPresentationIncomplete(arg_approver_id, decider, digest, arg_evidence_digest, eligible, carried_presentation_at_ms, carried_audience, carried_digest, carried_complete, carried_link_served_digest, now_ms)) \/ (GuardEnabled_DecideRefusedDecidedBeforePresentation(arg_approver_id, decider, digest, arg_evidence_digest, eligible, carried_presentation_at_ms, carried_audience, carried_digest, carried_complete, carried_link_served_digest, observed_at_ms, now_ms)) \/ (GuardEnabled_DecideApproved(approve, arg_approver_id, decider, digest, arg_evidence_digest, eligible, carried_presentation_at_ms, carried_audience, carried_digest, carried_complete, carried_link_served_digest, observed_at_ms, now_ms)) \/ (GuardEnabled_DecideRejected(approve, arg_approver_id, decider, digest, arg_evidence_digest, eligible, carried_presentation_at_ms, carried_audience, carried_digest, carried_complete, carried_link_served_digest, observed_at_ms, now_ms)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ DecideRefusedSelfApproval(approve, arg_approver_id, decider, digest, arg_evidence_digest, eligible, carried_presentation_at_ms, carried_audience, carried_digest, carried_complete, carried_link_served_digest, observed_at_ms, now_ms)
            /\ ambiguous_transition' = FALSE

Checked_DecideRefusedPresentationIncomplete(approve, arg_approver_id, decider, digest, arg_evidence_digest, eligible, carried_presentation_at_ms, carried_audience, carried_digest, carried_complete, carried_link_served_digest, observed_at_ms, now_ms) ==
    /\ GuardEnabled_DecideRefusedPresentationIncomplete(arg_approver_id, decider, digest, arg_evidence_digest, eligible, carried_presentation_at_ms, carried_audience, carried_digest, carried_complete, carried_link_served_digest, now_ms)
    /\ IF ((GuardEnabled_DecideAtDeadline(now_ms)) \/ (GuardEnabled_DecideRefusedReviewStage(now_ms)) \/ (GuardEnabled_DecideRefusedEvidenceRequired(arg_evidence_digest, now_ms)) \/ (GuardEnabled_DecideRefusedSubjectChanged(digest, arg_evidence_digest, now_ms)) \/ (GuardEnabled_DecideRefusedNotEligible(arg_approver_id, digest, arg_evidence_digest, eligible, now_ms)) \/ (GuardEnabled_DecideRefusedSelfApproval(arg_approver_id, decider, digest, arg_evidence_digest, eligible, now_ms)) \/ (GuardEnabled_DecideRefusedDecidedBeforePresentation(arg_approver_id, decider, digest, arg_evidence_digest, eligible, carried_presentation_at_ms, carried_audience, carried_digest, carried_complete, carried_link_served_digest, observed_at_ms, now_ms)) \/ (GuardEnabled_DecideApproved(approve, arg_approver_id, decider, digest, arg_evidence_digest, eligible, carried_presentation_at_ms, carried_audience, carried_digest, carried_complete, carried_link_served_digest, observed_at_ms, now_ms)) \/ (GuardEnabled_DecideRejected(approve, arg_approver_id, decider, digest, arg_evidence_digest, eligible, carried_presentation_at_ms, carried_audience, carried_digest, carried_complete, carried_link_served_digest, observed_at_ms, now_ms)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ DecideRefusedPresentationIncomplete(approve, arg_approver_id, decider, digest, arg_evidence_digest, eligible, carried_presentation_at_ms, carried_audience, carried_digest, carried_complete, carried_link_served_digest, observed_at_ms, now_ms)
            /\ ambiguous_transition' = FALSE

Checked_DecideRefusedDecidedBeforePresentation(approve, arg_approver_id, decider, digest, arg_evidence_digest, eligible, carried_presentation_at_ms, carried_audience, carried_digest, carried_complete, carried_link_served_digest, observed_at_ms, now_ms) ==
    /\ GuardEnabled_DecideRefusedDecidedBeforePresentation(arg_approver_id, decider, digest, arg_evidence_digest, eligible, carried_presentation_at_ms, carried_audience, carried_digest, carried_complete, carried_link_served_digest, observed_at_ms, now_ms)
    /\ IF ((GuardEnabled_DecideAtDeadline(now_ms)) \/ (GuardEnabled_DecideRefusedReviewStage(now_ms)) \/ (GuardEnabled_DecideRefusedEvidenceRequired(arg_evidence_digest, now_ms)) \/ (GuardEnabled_DecideRefusedSubjectChanged(digest, arg_evidence_digest, now_ms)) \/ (GuardEnabled_DecideRefusedNotEligible(arg_approver_id, digest, arg_evidence_digest, eligible, now_ms)) \/ (GuardEnabled_DecideRefusedSelfApproval(arg_approver_id, decider, digest, arg_evidence_digest, eligible, now_ms)) \/ (GuardEnabled_DecideRefusedPresentationIncomplete(arg_approver_id, decider, digest, arg_evidence_digest, eligible, carried_presentation_at_ms, carried_audience, carried_digest, carried_complete, carried_link_served_digest, now_ms)) \/ (GuardEnabled_DecideApproved(approve, arg_approver_id, decider, digest, arg_evidence_digest, eligible, carried_presentation_at_ms, carried_audience, carried_digest, carried_complete, carried_link_served_digest, observed_at_ms, now_ms)) \/ (GuardEnabled_DecideRejected(approve, arg_approver_id, decider, digest, arg_evidence_digest, eligible, carried_presentation_at_ms, carried_audience, carried_digest, carried_complete, carried_link_served_digest, observed_at_ms, now_ms)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ DecideRefusedDecidedBeforePresentation(approve, arg_approver_id, decider, digest, arg_evidence_digest, eligible, carried_presentation_at_ms, carried_audience, carried_digest, carried_complete, carried_link_served_digest, observed_at_ms, now_ms)
            /\ ambiguous_transition' = FALSE

Checked_DecideApproved(approve, arg_approver_id, decider, digest, arg_evidence_digest, eligible, carried_presentation_at_ms, carried_audience, carried_digest, carried_complete, carried_link_served_digest, observed_at_ms, now_ms) ==
    /\ GuardEnabled_DecideApproved(approve, arg_approver_id, decider, digest, arg_evidence_digest, eligible, carried_presentation_at_ms, carried_audience, carried_digest, carried_complete, carried_link_served_digest, observed_at_ms, now_ms)
    /\ IF ((GuardEnabled_DecideAtDeadline(now_ms)) \/ (GuardEnabled_DecideRefusedReviewStage(now_ms)) \/ (GuardEnabled_DecideRefusedEvidenceRequired(arg_evidence_digest, now_ms)) \/ (GuardEnabled_DecideRefusedSubjectChanged(digest, arg_evidence_digest, now_ms)) \/ (GuardEnabled_DecideRefusedNotEligible(arg_approver_id, digest, arg_evidence_digest, eligible, now_ms)) \/ (GuardEnabled_DecideRefusedSelfApproval(arg_approver_id, decider, digest, arg_evidence_digest, eligible, now_ms)) \/ (GuardEnabled_DecideRefusedPresentationIncomplete(arg_approver_id, decider, digest, arg_evidence_digest, eligible, carried_presentation_at_ms, carried_audience, carried_digest, carried_complete, carried_link_served_digest, now_ms)) \/ (GuardEnabled_DecideRefusedDecidedBeforePresentation(arg_approver_id, decider, digest, arg_evidence_digest, eligible, carried_presentation_at_ms, carried_audience, carried_digest, carried_complete, carried_link_served_digest, observed_at_ms, now_ms)) \/ (GuardEnabled_DecideRejected(approve, arg_approver_id, decider, digest, arg_evidence_digest, eligible, carried_presentation_at_ms, carried_audience, carried_digest, carried_complete, carried_link_served_digest, observed_at_ms, now_ms)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ DecideApproved(approve, arg_approver_id, decider, digest, arg_evidence_digest, eligible, carried_presentation_at_ms, carried_audience, carried_digest, carried_complete, carried_link_served_digest, observed_at_ms, now_ms)
            /\ ambiguous_transition' = FALSE

Checked_DecideRejected(approve, arg_approver_id, decider, digest, arg_evidence_digest, eligible, carried_presentation_at_ms, carried_audience, carried_digest, carried_complete, carried_link_served_digest, observed_at_ms, now_ms) ==
    /\ GuardEnabled_DecideRejected(approve, arg_approver_id, decider, digest, arg_evidence_digest, eligible, carried_presentation_at_ms, carried_audience, carried_digest, carried_complete, carried_link_served_digest, observed_at_ms, now_ms)
    /\ IF ((GuardEnabled_DecideAtDeadline(now_ms)) \/ (GuardEnabled_DecideRefusedReviewStage(now_ms)) \/ (GuardEnabled_DecideRefusedEvidenceRequired(arg_evidence_digest, now_ms)) \/ (GuardEnabled_DecideRefusedSubjectChanged(digest, arg_evidence_digest, now_ms)) \/ (GuardEnabled_DecideRefusedNotEligible(arg_approver_id, digest, arg_evidence_digest, eligible, now_ms)) \/ (GuardEnabled_DecideRefusedSelfApproval(arg_approver_id, decider, digest, arg_evidence_digest, eligible, now_ms)) \/ (GuardEnabled_DecideRefusedPresentationIncomplete(arg_approver_id, decider, digest, arg_evidence_digest, eligible, carried_presentation_at_ms, carried_audience, carried_digest, carried_complete, carried_link_served_digest, now_ms)) \/ (GuardEnabled_DecideRefusedDecidedBeforePresentation(arg_approver_id, decider, digest, arg_evidence_digest, eligible, carried_presentation_at_ms, carried_audience, carried_digest, carried_complete, carried_link_served_digest, observed_at_ms, now_ms)) \/ (GuardEnabled_DecideApproved(approve, arg_approver_id, decider, digest, arg_evidence_digest, eligible, carried_presentation_at_ms, carried_audience, carried_digest, carried_complete, carried_link_served_digest, observed_at_ms, now_ms)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ DecideRejected(approve, arg_approver_id, decider, digest, arg_evidence_digest, eligible, carried_presentation_at_ms, carried_audience, carried_digest, carried_complete, carried_link_served_digest, observed_at_ms, now_ms)
            /\ ambiguous_transition' = FALSE

Checked_DecideRefusedNotOpenApproved(approve, arg_approver_id, decider, digest, arg_evidence_digest, eligible, carried_presentation_at_ms, carried_audience, carried_digest, carried_complete, carried_link_served_digest, observed_at_ms, now_ms) ==
    /\ DecideRefusedNotOpenApproved(approve, arg_approver_id, decider, digest, arg_evidence_digest, eligible, carried_presentation_at_ms, carried_audience, carried_digest, carried_complete, carried_link_served_digest, observed_at_ms, now_ms)
    /\ ambiguous_transition' = FALSE

Checked_DecideRefusedNotOpenRejected(approve, arg_approver_id, decider, digest, arg_evidence_digest, eligible, carried_presentation_at_ms, carried_audience, carried_digest, carried_complete, carried_link_served_digest, observed_at_ms, now_ms) ==
    /\ DecideRefusedNotOpenRejected(approve, arg_approver_id, decider, digest, arg_evidence_digest, eligible, carried_presentation_at_ms, carried_audience, carried_digest, carried_complete, carried_link_served_digest, observed_at_ms, now_ms)
    /\ ambiguous_transition' = FALSE

Checked_DecideRefusedNotOpenExpired(approve, arg_approver_id, decider, digest, arg_evidence_digest, eligible, carried_presentation_at_ms, carried_audience, carried_digest, carried_complete, carried_link_served_digest, observed_at_ms, now_ms) ==
    /\ DecideRefusedNotOpenExpired(approve, arg_approver_id, decider, digest, arg_evidence_digest, eligible, carried_presentation_at_ms, carried_audience, carried_digest, carried_complete, carried_link_served_digest, observed_at_ms, now_ms)
    /\ ambiguous_transition' = FALSE

Checked_DecideRefusedNotOpenWithdrawn(approve, arg_approver_id, decider, digest, arg_evidence_digest, eligible, carried_presentation_at_ms, carried_audience, carried_digest, carried_complete, carried_link_served_digest, observed_at_ms, now_ms) ==
    /\ DecideRefusedNotOpenWithdrawn(approve, arg_approver_id, decider, digest, arg_evidence_digest, eligible, carried_presentation_at_ms, carried_audience, carried_digest, carried_complete, carried_link_served_digest, observed_at_ms, now_ms)
    /\ ambiguous_transition' = FALSE

Checked_DecideRefusedNotOpenExecuted(approve, arg_approver_id, decider, digest, arg_evidence_digest, eligible, carried_presentation_at_ms, carried_audience, carried_digest, carried_complete, carried_link_served_digest, observed_at_ms, now_ms) ==
    /\ DecideRefusedNotOpenExecuted(approve, arg_approver_id, decider, digest, arg_evidence_digest, eligible, carried_presentation_at_ms, carried_audience, carried_digest, carried_complete, carried_link_served_digest, observed_at_ms, now_ms)
    /\ ambiguous_transition' = FALSE

Checked_DecideRefusedNotOpenExecutionRefused(approve, arg_approver_id, decider, digest, arg_evidence_digest, eligible, carried_presentation_at_ms, carried_audience, carried_digest, carried_complete, carried_link_served_digest, observed_at_ms, now_ms) ==
    /\ DecideRefusedNotOpenExecutionRefused(approve, arg_approver_id, decider, digest, arg_evidence_digest, eligible, carried_presentation_at_ms, carried_audience, carried_digest, carried_complete, carried_link_served_digest, observed_at_ms, now_ms)
    /\ ambiguous_transition' = FALSE

Checked_ReviewAtDeadline(verdict, arg_reviewer, digest, arg_evidence_digest, now_ms) ==
    /\ GuardEnabled_ReviewAtDeadline(now_ms)
    /\ IF ((GuardEnabled_ReviewRefusedHumanStage(now_ms)) \/ (GuardEnabled_ReviewRefusedWrongReviewer(arg_reviewer, now_ms)) \/ (GuardEnabled_ReviewRefusedEvidenceRequired(arg_reviewer, arg_evidence_digest, now_ms)) \/ (GuardEnabled_ReviewRefusedSubjectChanged(arg_reviewer, digest, arg_evidence_digest, now_ms)) \/ (GuardEnabled_ReviewRefusedPresentationIncomplete(arg_reviewer, digest, arg_evidence_digest, now_ms)) \/ (GuardEnabled_ReviewAllowed(verdict, arg_reviewer, digest, arg_evidence_digest, now_ms)) \/ (GuardEnabled_ReviewDenied(verdict, arg_reviewer, digest, arg_evidence_digest, now_ms)) \/ (GuardEnabled_ReviewEscalated(verdict, arg_reviewer, digest, arg_evidence_digest, now_ms)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ReviewAtDeadline(verdict, arg_reviewer, digest, arg_evidence_digest, now_ms)
            /\ ambiguous_transition' = FALSE

Checked_ReviewRefusedHumanStage(verdict, arg_reviewer, digest, arg_evidence_digest, now_ms) ==
    /\ GuardEnabled_ReviewRefusedHumanStage(now_ms)
    /\ IF ((GuardEnabled_ReviewAtDeadline(now_ms)) \/ (GuardEnabled_ReviewRefusedWrongReviewer(arg_reviewer, now_ms)) \/ (GuardEnabled_ReviewRefusedEvidenceRequired(arg_reviewer, arg_evidence_digest, now_ms)) \/ (GuardEnabled_ReviewRefusedSubjectChanged(arg_reviewer, digest, arg_evidence_digest, now_ms)) \/ (GuardEnabled_ReviewRefusedPresentationIncomplete(arg_reviewer, digest, arg_evidence_digest, now_ms)) \/ (GuardEnabled_ReviewAllowed(verdict, arg_reviewer, digest, arg_evidence_digest, now_ms)) \/ (GuardEnabled_ReviewDenied(verdict, arg_reviewer, digest, arg_evidence_digest, now_ms)) \/ (GuardEnabled_ReviewEscalated(verdict, arg_reviewer, digest, arg_evidence_digest, now_ms)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ReviewRefusedHumanStage(verdict, arg_reviewer, digest, arg_evidence_digest, now_ms)
            /\ ambiguous_transition' = FALSE

Checked_ReviewRefusedWrongReviewer(verdict, arg_reviewer, digest, arg_evidence_digest, now_ms) ==
    /\ GuardEnabled_ReviewRefusedWrongReviewer(arg_reviewer, now_ms)
    /\ IF ((GuardEnabled_ReviewAtDeadline(now_ms)) \/ (GuardEnabled_ReviewRefusedHumanStage(now_ms)) \/ (GuardEnabled_ReviewRefusedEvidenceRequired(arg_reviewer, arg_evidence_digest, now_ms)) \/ (GuardEnabled_ReviewRefusedSubjectChanged(arg_reviewer, digest, arg_evidence_digest, now_ms)) \/ (GuardEnabled_ReviewRefusedPresentationIncomplete(arg_reviewer, digest, arg_evidence_digest, now_ms)) \/ (GuardEnabled_ReviewAllowed(verdict, arg_reviewer, digest, arg_evidence_digest, now_ms)) \/ (GuardEnabled_ReviewDenied(verdict, arg_reviewer, digest, arg_evidence_digest, now_ms)) \/ (GuardEnabled_ReviewEscalated(verdict, arg_reviewer, digest, arg_evidence_digest, now_ms)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ReviewRefusedWrongReviewer(verdict, arg_reviewer, digest, arg_evidence_digest, now_ms)
            /\ ambiguous_transition' = FALSE

Checked_ReviewRefusedEvidenceRequired(verdict, arg_reviewer, digest, arg_evidence_digest, now_ms) ==
    /\ GuardEnabled_ReviewRefusedEvidenceRequired(arg_reviewer, arg_evidence_digest, now_ms)
    /\ IF ((GuardEnabled_ReviewAtDeadline(now_ms)) \/ (GuardEnabled_ReviewRefusedHumanStage(now_ms)) \/ (GuardEnabled_ReviewRefusedWrongReviewer(arg_reviewer, now_ms)) \/ (GuardEnabled_ReviewRefusedSubjectChanged(arg_reviewer, digest, arg_evidence_digest, now_ms)) \/ (GuardEnabled_ReviewRefusedPresentationIncomplete(arg_reviewer, digest, arg_evidence_digest, now_ms)) \/ (GuardEnabled_ReviewAllowed(verdict, arg_reviewer, digest, arg_evidence_digest, now_ms)) \/ (GuardEnabled_ReviewDenied(verdict, arg_reviewer, digest, arg_evidence_digest, now_ms)) \/ (GuardEnabled_ReviewEscalated(verdict, arg_reviewer, digest, arg_evidence_digest, now_ms)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ReviewRefusedEvidenceRequired(verdict, arg_reviewer, digest, arg_evidence_digest, now_ms)
            /\ ambiguous_transition' = FALSE

Checked_ReviewRefusedSubjectChanged(verdict, arg_reviewer, digest, arg_evidence_digest, now_ms) ==
    /\ GuardEnabled_ReviewRefusedSubjectChanged(arg_reviewer, digest, arg_evidence_digest, now_ms)
    /\ IF ((GuardEnabled_ReviewAtDeadline(now_ms)) \/ (GuardEnabled_ReviewRefusedHumanStage(now_ms)) \/ (GuardEnabled_ReviewRefusedWrongReviewer(arg_reviewer, now_ms)) \/ (GuardEnabled_ReviewRefusedEvidenceRequired(arg_reviewer, arg_evidence_digest, now_ms)) \/ (GuardEnabled_ReviewRefusedPresentationIncomplete(arg_reviewer, digest, arg_evidence_digest, now_ms)) \/ (GuardEnabled_ReviewAllowed(verdict, arg_reviewer, digest, arg_evidence_digest, now_ms)) \/ (GuardEnabled_ReviewDenied(verdict, arg_reviewer, digest, arg_evidence_digest, now_ms)) \/ (GuardEnabled_ReviewEscalated(verdict, arg_reviewer, digest, arg_evidence_digest, now_ms)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ReviewRefusedSubjectChanged(verdict, arg_reviewer, digest, arg_evidence_digest, now_ms)
            /\ ambiguous_transition' = FALSE

Checked_ReviewRefusedPresentationIncomplete(verdict, arg_reviewer, digest, arg_evidence_digest, now_ms) ==
    /\ GuardEnabled_ReviewRefusedPresentationIncomplete(arg_reviewer, digest, arg_evidence_digest, now_ms)
    /\ IF ((GuardEnabled_ReviewAtDeadline(now_ms)) \/ (GuardEnabled_ReviewRefusedHumanStage(now_ms)) \/ (GuardEnabled_ReviewRefusedWrongReviewer(arg_reviewer, now_ms)) \/ (GuardEnabled_ReviewRefusedEvidenceRequired(arg_reviewer, arg_evidence_digest, now_ms)) \/ (GuardEnabled_ReviewRefusedSubjectChanged(arg_reviewer, digest, arg_evidence_digest, now_ms)) \/ (GuardEnabled_ReviewAllowed(verdict, arg_reviewer, digest, arg_evidence_digest, now_ms)) \/ (GuardEnabled_ReviewDenied(verdict, arg_reviewer, digest, arg_evidence_digest, now_ms)) \/ (GuardEnabled_ReviewEscalated(verdict, arg_reviewer, digest, arg_evidence_digest, now_ms)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ReviewRefusedPresentationIncomplete(verdict, arg_reviewer, digest, arg_evidence_digest, now_ms)
            /\ ambiguous_transition' = FALSE

Checked_ReviewAllowed(verdict, arg_reviewer, digest, arg_evidence_digest, now_ms) ==
    /\ GuardEnabled_ReviewAllowed(verdict, arg_reviewer, digest, arg_evidence_digest, now_ms)
    /\ IF ((GuardEnabled_ReviewAtDeadline(now_ms)) \/ (GuardEnabled_ReviewRefusedHumanStage(now_ms)) \/ (GuardEnabled_ReviewRefusedWrongReviewer(arg_reviewer, now_ms)) \/ (GuardEnabled_ReviewRefusedEvidenceRequired(arg_reviewer, arg_evidence_digest, now_ms)) \/ (GuardEnabled_ReviewRefusedSubjectChanged(arg_reviewer, digest, arg_evidence_digest, now_ms)) \/ (GuardEnabled_ReviewRefusedPresentationIncomplete(arg_reviewer, digest, arg_evidence_digest, now_ms)) \/ (GuardEnabled_ReviewDenied(verdict, arg_reviewer, digest, arg_evidence_digest, now_ms)) \/ (GuardEnabled_ReviewEscalated(verdict, arg_reviewer, digest, arg_evidence_digest, now_ms)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ReviewAllowed(verdict, arg_reviewer, digest, arg_evidence_digest, now_ms)
            /\ ambiguous_transition' = FALSE

Checked_ReviewDenied(verdict, arg_reviewer, digest, arg_evidence_digest, now_ms) ==
    /\ GuardEnabled_ReviewDenied(verdict, arg_reviewer, digest, arg_evidence_digest, now_ms)
    /\ IF ((GuardEnabled_ReviewAtDeadline(now_ms)) \/ (GuardEnabled_ReviewRefusedHumanStage(now_ms)) \/ (GuardEnabled_ReviewRefusedWrongReviewer(arg_reviewer, now_ms)) \/ (GuardEnabled_ReviewRefusedEvidenceRequired(arg_reviewer, arg_evidence_digest, now_ms)) \/ (GuardEnabled_ReviewRefusedSubjectChanged(arg_reviewer, digest, arg_evidence_digest, now_ms)) \/ (GuardEnabled_ReviewRefusedPresentationIncomplete(arg_reviewer, digest, arg_evidence_digest, now_ms)) \/ (GuardEnabled_ReviewAllowed(verdict, arg_reviewer, digest, arg_evidence_digest, now_ms)) \/ (GuardEnabled_ReviewEscalated(verdict, arg_reviewer, digest, arg_evidence_digest, now_ms)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ReviewDenied(verdict, arg_reviewer, digest, arg_evidence_digest, now_ms)
            /\ ambiguous_transition' = FALSE

Checked_ReviewEscalated(verdict, arg_reviewer, digest, arg_evidence_digest, now_ms) ==
    /\ GuardEnabled_ReviewEscalated(verdict, arg_reviewer, digest, arg_evidence_digest, now_ms)
    /\ IF ((GuardEnabled_ReviewAtDeadline(now_ms)) \/ (GuardEnabled_ReviewRefusedHumanStage(now_ms)) \/ (GuardEnabled_ReviewRefusedWrongReviewer(arg_reviewer, now_ms)) \/ (GuardEnabled_ReviewRefusedEvidenceRequired(arg_reviewer, arg_evidence_digest, now_ms)) \/ (GuardEnabled_ReviewRefusedSubjectChanged(arg_reviewer, digest, arg_evidence_digest, now_ms)) \/ (GuardEnabled_ReviewRefusedPresentationIncomplete(arg_reviewer, digest, arg_evidence_digest, now_ms)) \/ (GuardEnabled_ReviewAllowed(verdict, arg_reviewer, digest, arg_evidence_digest, now_ms)) \/ (GuardEnabled_ReviewDenied(verdict, arg_reviewer, digest, arg_evidence_digest, now_ms)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ReviewEscalated(verdict, arg_reviewer, digest, arg_evidence_digest, now_ms)
            /\ ambiguous_transition' = FALSE

Checked_ReviewRefusedNotOpenApproved(verdict, arg_reviewer, digest, arg_evidence_digest, now_ms) ==
    /\ ReviewRefusedNotOpenApproved(verdict, arg_reviewer, digest, arg_evidence_digest, now_ms)
    /\ ambiguous_transition' = FALSE

Checked_ReviewRefusedNotOpenRejected(verdict, arg_reviewer, digest, arg_evidence_digest, now_ms) ==
    /\ ReviewRefusedNotOpenRejected(verdict, arg_reviewer, digest, arg_evidence_digest, now_ms)
    /\ ambiguous_transition' = FALSE

Checked_ReviewRefusedNotOpenExpired(verdict, arg_reviewer, digest, arg_evidence_digest, now_ms) ==
    /\ ReviewRefusedNotOpenExpired(verdict, arg_reviewer, digest, arg_evidence_digest, now_ms)
    /\ ambiguous_transition' = FALSE

Checked_ReviewRefusedNotOpenWithdrawn(verdict, arg_reviewer, digest, arg_evidence_digest, now_ms) ==
    /\ ReviewRefusedNotOpenWithdrawn(verdict, arg_reviewer, digest, arg_evidence_digest, now_ms)
    /\ ambiguous_transition' = FALSE

Checked_ReviewRefusedNotOpenExecuted(verdict, arg_reviewer, digest, arg_evidence_digest, now_ms) ==
    /\ ReviewRefusedNotOpenExecuted(verdict, arg_reviewer, digest, arg_evidence_digest, now_ms)
    /\ ambiguous_transition' = FALSE

Checked_ReviewRefusedNotOpenExecutionRefused(verdict, arg_reviewer, digest, arg_evidence_digest, now_ms) ==
    /\ ReviewRefusedNotOpenExecutionRefused(verdict, arg_reviewer, digest, arg_evidence_digest, now_ms)
    /\ ambiguous_transition' = FALSE

Checked_WithdrawAtDeadline(withdrawer, by_host, now_ms) ==
    /\ GuardEnabled_WithdrawAtDeadline(now_ms)
    /\ IF ((GuardEnabled_WithdrawByHost(by_host, now_ms)) \/ (GuardEnabled_WithdrawByRequester(withdrawer, by_host, now_ms)) \/ (GuardEnabled_WithdrawRefusedNotRequester(withdrawer, by_host, now_ms)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ WithdrawAtDeadline(withdrawer, by_host, now_ms)
            /\ ambiguous_transition' = FALSE

Checked_WithdrawByHost(withdrawer, by_host, now_ms) ==
    /\ GuardEnabled_WithdrawByHost(by_host, now_ms)
    /\ IF ((GuardEnabled_WithdrawAtDeadline(now_ms)) \/ (GuardEnabled_WithdrawByRequester(withdrawer, by_host, now_ms)) \/ (GuardEnabled_WithdrawRefusedNotRequester(withdrawer, by_host, now_ms)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ WithdrawByHost(withdrawer, by_host, now_ms)
            /\ ambiguous_transition' = FALSE

Checked_WithdrawByRequester(withdrawer, by_host, now_ms) ==
    /\ GuardEnabled_WithdrawByRequester(withdrawer, by_host, now_ms)
    /\ IF ((GuardEnabled_WithdrawAtDeadline(now_ms)) \/ (GuardEnabled_WithdrawByHost(by_host, now_ms)) \/ (GuardEnabled_WithdrawRefusedNotRequester(withdrawer, by_host, now_ms)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ WithdrawByRequester(withdrawer, by_host, now_ms)
            /\ ambiguous_transition' = FALSE

Checked_WithdrawRefusedNotRequester(withdrawer, by_host, now_ms) ==
    /\ GuardEnabled_WithdrawRefusedNotRequester(withdrawer, by_host, now_ms)
    /\ IF ((GuardEnabled_WithdrawAtDeadline(now_ms)) \/ (GuardEnabled_WithdrawByHost(by_host, now_ms)) \/ (GuardEnabled_WithdrawByRequester(withdrawer, by_host, now_ms)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ WithdrawRefusedNotRequester(withdrawer, by_host, now_ms)
            /\ ambiguous_transition' = FALSE

Checked_WithdrawRefusedNotOpenApproved(withdrawer, by_host, now_ms) ==
    /\ WithdrawRefusedNotOpenApproved(withdrawer, by_host, now_ms)
    /\ ambiguous_transition' = FALSE

Checked_WithdrawRefusedNotOpenRejected(withdrawer, by_host, now_ms) ==
    /\ WithdrawRefusedNotOpenRejected(withdrawer, by_host, now_ms)
    /\ ambiguous_transition' = FALSE

Checked_WithdrawRefusedNotOpenExpired(withdrawer, by_host, now_ms) ==
    /\ WithdrawRefusedNotOpenExpired(withdrawer, by_host, now_ms)
    /\ ambiguous_transition' = FALSE

Checked_WithdrawRefusedNotOpenWithdrawn(withdrawer, by_host, now_ms) ==
    /\ WithdrawRefusedNotOpenWithdrawn(withdrawer, by_host, now_ms)
    /\ ambiguous_transition' = FALSE

Checked_WithdrawRefusedNotOpenExecuted(withdrawer, by_host, now_ms) ==
    /\ WithdrawRefusedNotOpenExecuted(withdrawer, by_host, now_ms)
    /\ ambiguous_transition' = FALSE

Checked_WithdrawRefusedNotOpenExecutionRefused(withdrawer, by_host, now_ms) ==
    /\ WithdrawRefusedNotOpenExecutionRefused(withdrawer, by_host, now_ms)
    /\ ambiguous_transition' = FALSE

Checked_ExpireOpenDue(now_ms) ==
    /\ GuardEnabled_ExpireOpenDue(now_ms)
    /\ IF ((GuardEnabled_ExpireOpenNotDue(now_ms)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ExpireOpenDue(now_ms)
            /\ ambiguous_transition' = FALSE

Checked_ExpireOpenNotDue(now_ms) ==
    /\ GuardEnabled_ExpireOpenNotDue(now_ms)
    /\ IF ((GuardEnabled_ExpireOpenDue(now_ms)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ExpireOpenNotDue(now_ms)
            /\ ambiguous_transition' = FALSE

Checked_ExpireApprovedDue(now_ms) ==
    /\ GuardEnabled_ExpireApprovedDue(now_ms)
    /\ IF ((GuardEnabled_ExpireApprovedSettlementOwed(now_ms)) \/ (GuardEnabled_ExpireApprovedNotDue(now_ms)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ExpireApprovedDue(now_ms)
            /\ ambiguous_transition' = FALSE

Checked_ExpireApprovedSettlementOwed(now_ms) ==
    /\ GuardEnabled_ExpireApprovedSettlementOwed(now_ms)
    /\ IF ((GuardEnabled_ExpireApprovedDue(now_ms)) \/ (GuardEnabled_ExpireApprovedNotDue(now_ms)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ExpireApprovedSettlementOwed(now_ms)
            /\ ambiguous_transition' = FALSE

Checked_ExpireApprovedNotDue(now_ms) ==
    /\ GuardEnabled_ExpireApprovedNotDue(now_ms)
    /\ IF ((GuardEnabled_ExpireApprovedDue(now_ms)) \/ (GuardEnabled_ExpireApprovedSettlementOwed(now_ms)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ExpireApprovedNotDue(now_ms)
            /\ ambiguous_transition' = FALSE

Checked_ExpireSettledRejected(now_ms) ==
    /\ ExpireSettledRejected(now_ms)
    /\ ambiguous_transition' = FALSE

Checked_ExpireSettledExpired(now_ms) ==
    /\ ExpireSettledExpired(now_ms)
    /\ ambiguous_transition' = FALSE

Checked_ExpireSettledWithdrawn(now_ms) ==
    /\ ExpireSettledWithdrawn(now_ms)
    /\ ambiguous_transition' = FALSE

Checked_ExpireSettledExecuted(now_ms) ==
    /\ ExpireSettledExecuted(now_ms)
    /\ ambiguous_transition' = FALSE

Checked_ExpireSettledExecutionRefused(now_ms) ==
    /\ ExpireSettledExecutionRefused(now_ms)
    /\ ambiguous_transition' = FALSE

Checked_PlanInspectReceipt ==
    /\ GuardEnabled_PlanInspectReceipt
    /\ IF ((GuardEnabled_PlanSeekAuthorization))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ PlanInspectReceipt
            /\ ambiguous_transition' = FALSE

Checked_PlanSeekAuthorization ==
    /\ GuardEnabled_PlanSeekAuthorization
    /\ IF ((GuardEnabled_PlanInspectReceipt))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ PlanSeekAuthorization
            /\ ambiguous_transition' = FALSE

Checked_PlanDeliverNoticeRejected ==
    /\ GuardEnabled_PlanDeliverNoticeRejected
    /\ IF ((GuardEnabled_PlanIdleRejected))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ PlanDeliverNoticeRejected
            /\ ambiguous_transition' = FALSE

Checked_PlanDeliverNoticeExpired ==
    /\ GuardEnabled_PlanDeliverNoticeExpired
    /\ IF ((GuardEnabled_PlanIdleExpired))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ PlanDeliverNoticeExpired
            /\ ambiguous_transition' = FALSE

Checked_PlanDeliverNoticeWithdrawn ==
    /\ GuardEnabled_PlanDeliverNoticeWithdrawn
    /\ IF ((GuardEnabled_PlanIdleWithdrawn))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ PlanDeliverNoticeWithdrawn
            /\ ambiguous_transition' = FALSE

Checked_PlanDeliverNoticeExecuted ==
    /\ GuardEnabled_PlanDeliverNoticeExecuted
    /\ IF ((GuardEnabled_PlanIdleExecuted))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ PlanDeliverNoticeExecuted
            /\ ambiguous_transition' = FALSE

Checked_PlanDeliverNoticeExecutionRefused ==
    /\ GuardEnabled_PlanDeliverNoticeExecutionRefused
    /\ IF ((GuardEnabled_PlanIdleExecutionRefused))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ PlanDeliverNoticeExecutionRefused
            /\ ambiguous_transition' = FALSE

Checked_PlanIdleOpen ==
    /\ PlanIdleOpen
    /\ ambiguous_transition' = FALSE

Checked_PlanIdleRejected ==
    /\ GuardEnabled_PlanIdleRejected
    /\ IF ((GuardEnabled_PlanDeliverNoticeRejected))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ PlanIdleRejected
            /\ ambiguous_transition' = FALSE

Checked_PlanIdleExpired ==
    /\ GuardEnabled_PlanIdleExpired
    /\ IF ((GuardEnabled_PlanDeliverNoticeExpired))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ PlanIdleExpired
            /\ ambiguous_transition' = FALSE

Checked_PlanIdleWithdrawn ==
    /\ GuardEnabled_PlanIdleWithdrawn
    /\ IF ((GuardEnabled_PlanDeliverNoticeWithdrawn))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ PlanIdleWithdrawn
            /\ ambiguous_transition' = FALSE

Checked_PlanIdleExecuted ==
    /\ GuardEnabled_PlanIdleExecuted
    /\ IF ((GuardEnabled_PlanDeliverNoticeExecuted))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ PlanIdleExecuted
            /\ ambiguous_transition' = FALSE

Checked_PlanIdleExecutionRefused ==
    /\ GuardEnabled_PlanIdleExecutionRefused
    /\ IF ((GuardEnabled_PlanDeliverNoticeExecutionRefused))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ PlanIdleExecutionRefused
            /\ ambiguous_transition' = FALSE

Checked_AuthorizeExecution(arg_operation_id, arg_request_digest, approver_current, now_ms) ==
    /\ GuardEnabled_AuthorizeExecution(arg_operation_id, arg_request_digest, approver_current, now_ms)
    /\ IF ((GuardEnabled_AuthorizeExecutionAtDeadline(arg_operation_id, arg_request_digest, now_ms)) \/ (GuardEnabled_AuthorizeExecutionRefusedSettlementOwed(arg_operation_id, arg_request_digest, approver_current, now_ms)) \/ (GuardEnabled_AuthorizeExecutionRefusedBinding(arg_operation_id, arg_request_digest)) \/ (GuardEnabled_AuthorizeExecutionRefusedApproverRevoked(arg_operation_id, arg_request_digest, approver_current, now_ms)) \/ (GuardEnabled_AuthorizeExecutionRefusedRevokedSettlementOwed(arg_operation_id, arg_request_digest, approver_current, now_ms)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ AuthorizeExecution(arg_operation_id, arg_request_digest, approver_current, now_ms)
            /\ ambiguous_transition' = FALSE

Checked_AuthorizeExecutionAtDeadline(arg_operation_id, arg_request_digest, approver_current, now_ms) ==
    /\ GuardEnabled_AuthorizeExecutionAtDeadline(arg_operation_id, arg_request_digest, now_ms)
    /\ IF ((GuardEnabled_AuthorizeExecution(arg_operation_id, arg_request_digest, approver_current, now_ms)) \/ (GuardEnabled_AuthorizeExecutionRefusedSettlementOwed(arg_operation_id, arg_request_digest, approver_current, now_ms)) \/ (GuardEnabled_AuthorizeExecutionRefusedBinding(arg_operation_id, arg_request_digest)) \/ (GuardEnabled_AuthorizeExecutionRefusedApproverRevoked(arg_operation_id, arg_request_digest, approver_current, now_ms)) \/ (GuardEnabled_AuthorizeExecutionRefusedRevokedSettlementOwed(arg_operation_id, arg_request_digest, approver_current, now_ms)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ AuthorizeExecutionAtDeadline(arg_operation_id, arg_request_digest, approver_current, now_ms)
            /\ ambiguous_transition' = FALSE

Checked_AuthorizeExecutionRefusedSettlementOwed(arg_operation_id, arg_request_digest, approver_current, now_ms) ==
    /\ GuardEnabled_AuthorizeExecutionRefusedSettlementOwed(arg_operation_id, arg_request_digest, approver_current, now_ms)
    /\ IF ((GuardEnabled_AuthorizeExecution(arg_operation_id, arg_request_digest, approver_current, now_ms)) \/ (GuardEnabled_AuthorizeExecutionAtDeadline(arg_operation_id, arg_request_digest, now_ms)) \/ (GuardEnabled_AuthorizeExecutionRefusedBinding(arg_operation_id, arg_request_digest)) \/ (GuardEnabled_AuthorizeExecutionRefusedApproverRevoked(arg_operation_id, arg_request_digest, approver_current, now_ms)) \/ (GuardEnabled_AuthorizeExecutionRefusedRevokedSettlementOwed(arg_operation_id, arg_request_digest, approver_current, now_ms)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ AuthorizeExecutionRefusedSettlementOwed(arg_operation_id, arg_request_digest, approver_current, now_ms)
            /\ ambiguous_transition' = FALSE

Checked_AuthorizeExecutionRefusedBinding(arg_operation_id, arg_request_digest, approver_current, now_ms) ==
    /\ GuardEnabled_AuthorizeExecutionRefusedBinding(arg_operation_id, arg_request_digest)
    /\ IF ((GuardEnabled_AuthorizeExecution(arg_operation_id, arg_request_digest, approver_current, now_ms)) \/ (GuardEnabled_AuthorizeExecutionAtDeadline(arg_operation_id, arg_request_digest, now_ms)) \/ (GuardEnabled_AuthorizeExecutionRefusedSettlementOwed(arg_operation_id, arg_request_digest, approver_current, now_ms)) \/ (GuardEnabled_AuthorizeExecutionRefusedApproverRevoked(arg_operation_id, arg_request_digest, approver_current, now_ms)) \/ (GuardEnabled_AuthorizeExecutionRefusedRevokedSettlementOwed(arg_operation_id, arg_request_digest, approver_current, now_ms)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ AuthorizeExecutionRefusedBinding(arg_operation_id, arg_request_digest, approver_current, now_ms)
            /\ ambiguous_transition' = FALSE

Checked_AuthorizeExecutionRefusedNotApprovedOpen(arg_operation_id, arg_request_digest, approver_current, now_ms) ==
    /\ AuthorizeExecutionRefusedNotApprovedOpen(arg_operation_id, arg_request_digest, approver_current, now_ms)
    /\ ambiguous_transition' = FALSE

Checked_AuthorizeExecutionRefusedNotApprovedRejected(arg_operation_id, arg_request_digest, approver_current, now_ms) ==
    /\ AuthorizeExecutionRefusedNotApprovedRejected(arg_operation_id, arg_request_digest, approver_current, now_ms)
    /\ ambiguous_transition' = FALSE

Checked_AuthorizeExecutionRefusedNotApprovedExpired(arg_operation_id, arg_request_digest, approver_current, now_ms) ==
    /\ AuthorizeExecutionRefusedNotApprovedExpired(arg_operation_id, arg_request_digest, approver_current, now_ms)
    /\ ambiguous_transition' = FALSE

Checked_AuthorizeExecutionRefusedNotApprovedWithdrawn(arg_operation_id, arg_request_digest, approver_current, now_ms) ==
    /\ AuthorizeExecutionRefusedNotApprovedWithdrawn(arg_operation_id, arg_request_digest, approver_current, now_ms)
    /\ ambiguous_transition' = FALSE

Checked_AuthorizeExecutionRefusedNotApprovedExecuted(arg_operation_id, arg_request_digest, approver_current, now_ms) ==
    /\ AuthorizeExecutionRefusedNotApprovedExecuted(arg_operation_id, arg_request_digest, approver_current, now_ms)
    /\ ambiguous_transition' = FALSE

Checked_AuthorizeExecutionRefusedNotApprovedExecutionRefused(arg_operation_id, arg_request_digest, approver_current, now_ms) ==
    /\ AuthorizeExecutionRefusedNotApprovedExecutionRefused(arg_operation_id, arg_request_digest, approver_current, now_ms)
    /\ ambiguous_transition' = FALSE

Checked_AwaitExecutionReceipt(observation, arg_operation_id, arg_request_digest, now_ms) ==
    /\ GuardEnabled_AwaitExecutionReceipt(observation, arg_operation_id, arg_request_digest)
    /\ IF ((GuardEnabled_ObservationRefusedNotAuthorized(observation, arg_operation_id, arg_request_digest)) \/ (GuardEnabled_ExecutionObservationMismatch(observation, arg_operation_id, arg_request_digest)) \/ (GuardEnabled_ReleaseExecution(observation, arg_operation_id, arg_request_digest, now_ms)) \/ (GuardEnabled_ReleaseExecutionAtDeadline(observation, arg_operation_id, arg_request_digest, now_ms)) \/ (GuardEnabled_ReleaseExecutionRefusedNotAuthorized(observation, arg_operation_id, arg_request_digest)) \/ (GuardEnabled_RecordExecuted(observation, arg_operation_id, arg_request_digest)) \/ (GuardEnabled_RecordExecutedRefusedNotAuthorized(observation, arg_operation_id, arg_request_digest)) \/ (GuardEnabled_RecordExecutedRefusedBinding(observation, arg_operation_id, arg_request_digest)) \/ (GuardEnabled_CloseRefused(observation, arg_operation_id, arg_request_digest, now_ms)) \/ (GuardEnabled_CloseRefusedWithPermit(observation, arg_operation_id, arg_request_digest, now_ms)) \/ (GuardEnabled_CloseRefusedAtDeadline(observation, arg_operation_id, arg_request_digest, now_ms)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ AwaitExecutionReceipt(observation, arg_operation_id, arg_request_digest, now_ms)
            /\ ambiguous_transition' = FALSE

Checked_ObservationRefusedNotAuthorized(observation, arg_operation_id, arg_request_digest, now_ms) ==
    /\ GuardEnabled_ObservationRefusedNotAuthorized(observation, arg_operation_id, arg_request_digest)
    /\ IF ((GuardEnabled_AwaitExecutionReceipt(observation, arg_operation_id, arg_request_digest)) \/ (GuardEnabled_ExecutionObservationMismatch(observation, arg_operation_id, arg_request_digest)) \/ (GuardEnabled_ReleaseExecution(observation, arg_operation_id, arg_request_digest, now_ms)) \/ (GuardEnabled_ReleaseExecutionAtDeadline(observation, arg_operation_id, arg_request_digest, now_ms)) \/ (GuardEnabled_ReleaseExecutionRefusedNotAuthorized(observation, arg_operation_id, arg_request_digest)) \/ (GuardEnabled_RecordExecuted(observation, arg_operation_id, arg_request_digest)) \/ (GuardEnabled_RecordExecutedRefusedNotAuthorized(observation, arg_operation_id, arg_request_digest)) \/ (GuardEnabled_RecordExecutedRefusedBinding(observation, arg_operation_id, arg_request_digest)) \/ (GuardEnabled_CloseRefused(observation, arg_operation_id, arg_request_digest, now_ms)) \/ (GuardEnabled_CloseRefusedWithPermit(observation, arg_operation_id, arg_request_digest, now_ms)) \/ (GuardEnabled_CloseRefusedAtDeadline(observation, arg_operation_id, arg_request_digest, now_ms)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ObservationRefusedNotAuthorized(observation, arg_operation_id, arg_request_digest, now_ms)
            /\ ambiguous_transition' = FALSE

Checked_ObservationRefusedNotApprovedOpen(observation, arg_operation_id, arg_request_digest, now_ms) ==
    /\ GuardEnabled_ObservationRefusedNotApprovedOpen(observation)
    /\ IF ((GuardEnabled_ReleaseExecutionRefusedNotApprovedOpen(observation)) \/ (GuardEnabled_RecordExecutedRefusedNotApprovedOpen(observation)) \/ (GuardEnabled_CloseRefusedNotApprovedOpen(observation)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ObservationRefusedNotApprovedOpen(observation, arg_operation_id, arg_request_digest, now_ms)
            /\ ambiguous_transition' = FALSE

Checked_ObservationRefusedNotApprovedRejected(observation, arg_operation_id, arg_request_digest, now_ms) ==
    /\ GuardEnabled_ObservationRefusedNotApprovedRejected(observation)
    /\ IF ((GuardEnabled_ReleaseExecutionRefusedNotApprovedRejected(observation)) \/ (GuardEnabled_RecordExecutedRefusedNotApprovedRejected(observation)) \/ (GuardEnabled_CloseRefusedNotApprovedRejected(observation)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ObservationRefusedNotApprovedRejected(observation, arg_operation_id, arg_request_digest, now_ms)
            /\ ambiguous_transition' = FALSE

Checked_ObservationRefusedNotApprovedExpired(observation, arg_operation_id, arg_request_digest, now_ms) ==
    /\ GuardEnabled_ObservationRefusedNotApprovedExpired(observation)
    /\ IF ((GuardEnabled_ReleaseExecutionRefusedNotApprovedExpired(observation)) \/ (GuardEnabled_RecordExecutedRefusedNotApprovedExpired(observation)) \/ (GuardEnabled_CloseRefusedNotApprovedExpired(observation)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ObservationRefusedNotApprovedExpired(observation, arg_operation_id, arg_request_digest, now_ms)
            /\ ambiguous_transition' = FALSE

Checked_ObservationRefusedNotApprovedWithdrawn(observation, arg_operation_id, arg_request_digest, now_ms) ==
    /\ GuardEnabled_ObservationRefusedNotApprovedWithdrawn(observation)
    /\ IF ((GuardEnabled_ReleaseExecutionRefusedNotApprovedWithdrawn(observation)) \/ (GuardEnabled_RecordExecutedRefusedNotApprovedWithdrawn(observation)) \/ (GuardEnabled_CloseRefusedNotApprovedWithdrawn(observation)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ObservationRefusedNotApprovedWithdrawn(observation, arg_operation_id, arg_request_digest, now_ms)
            /\ ambiguous_transition' = FALSE

Checked_ObservationRefusedNotApprovedExecuted(observation, arg_operation_id, arg_request_digest, now_ms) ==
    /\ GuardEnabled_ObservationRefusedNotApprovedExecuted(observation)
    /\ IF ((GuardEnabled_ReleaseExecutionRefusedNotApprovedExecuted(observation)) \/ (GuardEnabled_RecordExecutedReplayed(observation, arg_operation_id, arg_request_digest)) \/ (GuardEnabled_RecordExecutedReplayRefusedBinding(observation, arg_operation_id, arg_request_digest)) \/ (GuardEnabled_CloseRefusedNotApprovedExecuted(observation)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ObservationRefusedNotApprovedExecuted(observation, arg_operation_id, arg_request_digest, now_ms)
            /\ ambiguous_transition' = FALSE

Checked_ObservationRefusedNotApprovedExecutionRefused(observation, arg_operation_id, arg_request_digest, now_ms) ==
    /\ GuardEnabled_ObservationRefusedNotApprovedExecutionRefused(observation)
    /\ IF ((GuardEnabled_ReleaseExecutionRefusedNotApprovedExecutionRefused(observation)) \/ (GuardEnabled_RecordExecutedRefusedNotApprovedExecutionRefused(observation)) \/ (GuardEnabled_CloseRefusedNotApprovedExecutionRefused(observation)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ObservationRefusedNotApprovedExecutionRefused(observation, arg_operation_id, arg_request_digest, now_ms)
            /\ ambiguous_transition' = FALSE

Checked_ExecutionObservationMismatch(observation, arg_operation_id, arg_request_digest, now_ms) ==
    /\ GuardEnabled_ExecutionObservationMismatch(observation, arg_operation_id, arg_request_digest)
    /\ IF ((GuardEnabled_AwaitExecutionReceipt(observation, arg_operation_id, arg_request_digest)) \/ (GuardEnabled_ObservationRefusedNotAuthorized(observation, arg_operation_id, arg_request_digest)) \/ (GuardEnabled_ReleaseExecution(observation, arg_operation_id, arg_request_digest, now_ms)) \/ (GuardEnabled_ReleaseExecutionAtDeadline(observation, arg_operation_id, arg_request_digest, now_ms)) \/ (GuardEnabled_ReleaseExecutionRefusedNotAuthorized(observation, arg_operation_id, arg_request_digest)) \/ (GuardEnabled_RecordExecuted(observation, arg_operation_id, arg_request_digest)) \/ (GuardEnabled_RecordExecutedRefusedNotAuthorized(observation, arg_operation_id, arg_request_digest)) \/ (GuardEnabled_RecordExecutedRefusedBinding(observation, arg_operation_id, arg_request_digest)) \/ (GuardEnabled_CloseRefused(observation, arg_operation_id, arg_request_digest, now_ms)) \/ (GuardEnabled_CloseRefusedWithPermit(observation, arg_operation_id, arg_request_digest, now_ms)) \/ (GuardEnabled_CloseRefusedAtDeadline(observation, arg_operation_id, arg_request_digest, now_ms)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ExecutionObservationMismatch(observation, arg_operation_id, arg_request_digest, now_ms)
            /\ ambiguous_transition' = FALSE

Checked_ReleaseExecution(observation, arg_operation_id, arg_request_digest, now_ms) ==
    /\ GuardEnabled_ReleaseExecution(observation, arg_operation_id, arg_request_digest, now_ms)
    /\ IF ((GuardEnabled_AwaitExecutionReceipt(observation, arg_operation_id, arg_request_digest)) \/ (GuardEnabled_ObservationRefusedNotAuthorized(observation, arg_operation_id, arg_request_digest)) \/ (GuardEnabled_ExecutionObservationMismatch(observation, arg_operation_id, arg_request_digest)) \/ (GuardEnabled_ReleaseExecutionAtDeadline(observation, arg_operation_id, arg_request_digest, now_ms)) \/ (GuardEnabled_ReleaseExecutionRefusedNotAuthorized(observation, arg_operation_id, arg_request_digest)) \/ (GuardEnabled_RecordExecuted(observation, arg_operation_id, arg_request_digest)) \/ (GuardEnabled_RecordExecutedRefusedNotAuthorized(observation, arg_operation_id, arg_request_digest)) \/ (GuardEnabled_RecordExecutedRefusedBinding(observation, arg_operation_id, arg_request_digest)) \/ (GuardEnabled_CloseRefused(observation, arg_operation_id, arg_request_digest, now_ms)) \/ (GuardEnabled_CloseRefusedWithPermit(observation, arg_operation_id, arg_request_digest, now_ms)) \/ (GuardEnabled_CloseRefusedAtDeadline(observation, arg_operation_id, arg_request_digest, now_ms)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ReleaseExecution(observation, arg_operation_id, arg_request_digest, now_ms)
            /\ ambiguous_transition' = FALSE

Checked_ReleaseExecutionAtDeadline(observation, arg_operation_id, arg_request_digest, now_ms) ==
    /\ GuardEnabled_ReleaseExecutionAtDeadline(observation, arg_operation_id, arg_request_digest, now_ms)
    /\ IF ((GuardEnabled_AwaitExecutionReceipt(observation, arg_operation_id, arg_request_digest)) \/ (GuardEnabled_ObservationRefusedNotAuthorized(observation, arg_operation_id, arg_request_digest)) \/ (GuardEnabled_ExecutionObservationMismatch(observation, arg_operation_id, arg_request_digest)) \/ (GuardEnabled_ReleaseExecution(observation, arg_operation_id, arg_request_digest, now_ms)) \/ (GuardEnabled_ReleaseExecutionRefusedNotAuthorized(observation, arg_operation_id, arg_request_digest)) \/ (GuardEnabled_RecordExecuted(observation, arg_operation_id, arg_request_digest)) \/ (GuardEnabled_RecordExecutedRefusedNotAuthorized(observation, arg_operation_id, arg_request_digest)) \/ (GuardEnabled_RecordExecutedRefusedBinding(observation, arg_operation_id, arg_request_digest)) \/ (GuardEnabled_CloseRefused(observation, arg_operation_id, arg_request_digest, now_ms)) \/ (GuardEnabled_CloseRefusedWithPermit(observation, arg_operation_id, arg_request_digest, now_ms)) \/ (GuardEnabled_CloseRefusedAtDeadline(observation, arg_operation_id, arg_request_digest, now_ms)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ReleaseExecutionAtDeadline(observation, arg_operation_id, arg_request_digest, now_ms)
            /\ ambiguous_transition' = FALSE

Checked_ReleaseExecutionRefusedNotAuthorized(observation, arg_operation_id, arg_request_digest, now_ms) ==
    /\ GuardEnabled_ReleaseExecutionRefusedNotAuthorized(observation, arg_operation_id, arg_request_digest)
    /\ IF ((GuardEnabled_AwaitExecutionReceipt(observation, arg_operation_id, arg_request_digest)) \/ (GuardEnabled_ObservationRefusedNotAuthorized(observation, arg_operation_id, arg_request_digest)) \/ (GuardEnabled_ExecutionObservationMismatch(observation, arg_operation_id, arg_request_digest)) \/ (GuardEnabled_ReleaseExecution(observation, arg_operation_id, arg_request_digest, now_ms)) \/ (GuardEnabled_ReleaseExecutionAtDeadline(observation, arg_operation_id, arg_request_digest, now_ms)) \/ (GuardEnabled_RecordExecuted(observation, arg_operation_id, arg_request_digest)) \/ (GuardEnabled_RecordExecutedRefusedNotAuthorized(observation, arg_operation_id, arg_request_digest)) \/ (GuardEnabled_RecordExecutedRefusedBinding(observation, arg_operation_id, arg_request_digest)) \/ (GuardEnabled_CloseRefused(observation, arg_operation_id, arg_request_digest, now_ms)) \/ (GuardEnabled_CloseRefusedWithPermit(observation, arg_operation_id, arg_request_digest, now_ms)) \/ (GuardEnabled_CloseRefusedAtDeadline(observation, arg_operation_id, arg_request_digest, now_ms)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ReleaseExecutionRefusedNotAuthorized(observation, arg_operation_id, arg_request_digest, now_ms)
            /\ ambiguous_transition' = FALSE

Checked_ReleaseExecutionRefusedNotApprovedOpen(observation, arg_operation_id, arg_request_digest, now_ms) ==
    /\ GuardEnabled_ReleaseExecutionRefusedNotApprovedOpen(observation)
    /\ IF ((GuardEnabled_ObservationRefusedNotApprovedOpen(observation)) \/ (GuardEnabled_RecordExecutedRefusedNotApprovedOpen(observation)) \/ (GuardEnabled_CloseRefusedNotApprovedOpen(observation)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ReleaseExecutionRefusedNotApprovedOpen(observation, arg_operation_id, arg_request_digest, now_ms)
            /\ ambiguous_transition' = FALSE

Checked_ReleaseExecutionRefusedNotApprovedRejected(observation, arg_operation_id, arg_request_digest, now_ms) ==
    /\ GuardEnabled_ReleaseExecutionRefusedNotApprovedRejected(observation)
    /\ IF ((GuardEnabled_ObservationRefusedNotApprovedRejected(observation)) \/ (GuardEnabled_RecordExecutedRefusedNotApprovedRejected(observation)) \/ (GuardEnabled_CloseRefusedNotApprovedRejected(observation)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ReleaseExecutionRefusedNotApprovedRejected(observation, arg_operation_id, arg_request_digest, now_ms)
            /\ ambiguous_transition' = FALSE

Checked_ReleaseExecutionRefusedNotApprovedExpired(observation, arg_operation_id, arg_request_digest, now_ms) ==
    /\ GuardEnabled_ReleaseExecutionRefusedNotApprovedExpired(observation)
    /\ IF ((GuardEnabled_ObservationRefusedNotApprovedExpired(observation)) \/ (GuardEnabled_RecordExecutedRefusedNotApprovedExpired(observation)) \/ (GuardEnabled_CloseRefusedNotApprovedExpired(observation)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ReleaseExecutionRefusedNotApprovedExpired(observation, arg_operation_id, arg_request_digest, now_ms)
            /\ ambiguous_transition' = FALSE

Checked_ReleaseExecutionRefusedNotApprovedWithdrawn(observation, arg_operation_id, arg_request_digest, now_ms) ==
    /\ GuardEnabled_ReleaseExecutionRefusedNotApprovedWithdrawn(observation)
    /\ IF ((GuardEnabled_ObservationRefusedNotApprovedWithdrawn(observation)) \/ (GuardEnabled_RecordExecutedRefusedNotApprovedWithdrawn(observation)) \/ (GuardEnabled_CloseRefusedNotApprovedWithdrawn(observation)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ReleaseExecutionRefusedNotApprovedWithdrawn(observation, arg_operation_id, arg_request_digest, now_ms)
            /\ ambiguous_transition' = FALSE

Checked_ReleaseExecutionRefusedNotApprovedExecuted(observation, arg_operation_id, arg_request_digest, now_ms) ==
    /\ GuardEnabled_ReleaseExecutionRefusedNotApprovedExecuted(observation)
    /\ IF ((GuardEnabled_ObservationRefusedNotApprovedExecuted(observation)) \/ (GuardEnabled_RecordExecutedReplayed(observation, arg_operation_id, arg_request_digest)) \/ (GuardEnabled_RecordExecutedReplayRefusedBinding(observation, arg_operation_id, arg_request_digest)) \/ (GuardEnabled_CloseRefusedNotApprovedExecuted(observation)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ReleaseExecutionRefusedNotApprovedExecuted(observation, arg_operation_id, arg_request_digest, now_ms)
            /\ ambiguous_transition' = FALSE

Checked_ReleaseExecutionRefusedNotApprovedExecutionRefused(observation, arg_operation_id, arg_request_digest, now_ms) ==
    /\ GuardEnabled_ReleaseExecutionRefusedNotApprovedExecutionRefused(observation)
    /\ IF ((GuardEnabled_ObservationRefusedNotApprovedExecutionRefused(observation)) \/ (GuardEnabled_RecordExecutedRefusedNotApprovedExecutionRefused(observation)) \/ (GuardEnabled_CloseRefusedNotApprovedExecutionRefused(observation)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ReleaseExecutionRefusedNotApprovedExecutionRefused(observation, arg_operation_id, arg_request_digest, now_ms)
            /\ ambiguous_transition' = FALSE

Checked_RecordExecuted(observation, arg_operation_id, arg_request_digest, now_ms) ==
    /\ GuardEnabled_RecordExecuted(observation, arg_operation_id, arg_request_digest)
    /\ IF ((GuardEnabled_AwaitExecutionReceipt(observation, arg_operation_id, arg_request_digest)) \/ (GuardEnabled_ObservationRefusedNotAuthorized(observation, arg_operation_id, arg_request_digest)) \/ (GuardEnabled_ExecutionObservationMismatch(observation, arg_operation_id, arg_request_digest)) \/ (GuardEnabled_ReleaseExecution(observation, arg_operation_id, arg_request_digest, now_ms)) \/ (GuardEnabled_ReleaseExecutionAtDeadline(observation, arg_operation_id, arg_request_digest, now_ms)) \/ (GuardEnabled_ReleaseExecutionRefusedNotAuthorized(observation, arg_operation_id, arg_request_digest)) \/ (GuardEnabled_RecordExecutedRefusedNotAuthorized(observation, arg_operation_id, arg_request_digest)) \/ (GuardEnabled_RecordExecutedRefusedBinding(observation, arg_operation_id, arg_request_digest)) \/ (GuardEnabled_CloseRefused(observation, arg_operation_id, arg_request_digest, now_ms)) \/ (GuardEnabled_CloseRefusedWithPermit(observation, arg_operation_id, arg_request_digest, now_ms)) \/ (GuardEnabled_CloseRefusedAtDeadline(observation, arg_operation_id, arg_request_digest, now_ms)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RecordExecuted(observation, arg_operation_id, arg_request_digest, now_ms)
            /\ ambiguous_transition' = FALSE

Checked_RecordExecutedRefusedNotAuthorized(observation, arg_operation_id, arg_request_digest, now_ms) ==
    /\ GuardEnabled_RecordExecutedRefusedNotAuthorized(observation, arg_operation_id, arg_request_digest)
    /\ IF ((GuardEnabled_AwaitExecutionReceipt(observation, arg_operation_id, arg_request_digest)) \/ (GuardEnabled_ObservationRefusedNotAuthorized(observation, arg_operation_id, arg_request_digest)) \/ (GuardEnabled_ExecutionObservationMismatch(observation, arg_operation_id, arg_request_digest)) \/ (GuardEnabled_ReleaseExecution(observation, arg_operation_id, arg_request_digest, now_ms)) \/ (GuardEnabled_ReleaseExecutionAtDeadline(observation, arg_operation_id, arg_request_digest, now_ms)) \/ (GuardEnabled_ReleaseExecutionRefusedNotAuthorized(observation, arg_operation_id, arg_request_digest)) \/ (GuardEnabled_RecordExecuted(observation, arg_operation_id, arg_request_digest)) \/ (GuardEnabled_RecordExecutedRefusedBinding(observation, arg_operation_id, arg_request_digest)) \/ (GuardEnabled_CloseRefused(observation, arg_operation_id, arg_request_digest, now_ms)) \/ (GuardEnabled_CloseRefusedWithPermit(observation, arg_operation_id, arg_request_digest, now_ms)) \/ (GuardEnabled_CloseRefusedAtDeadline(observation, arg_operation_id, arg_request_digest, now_ms)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RecordExecutedRefusedNotAuthorized(observation, arg_operation_id, arg_request_digest, now_ms)
            /\ ambiguous_transition' = FALSE

Checked_RecordExecutedRefusedBinding(observation, arg_operation_id, arg_request_digest, now_ms) ==
    /\ GuardEnabled_RecordExecutedRefusedBinding(observation, arg_operation_id, arg_request_digest)
    /\ IF ((GuardEnabled_AwaitExecutionReceipt(observation, arg_operation_id, arg_request_digest)) \/ (GuardEnabled_ObservationRefusedNotAuthorized(observation, arg_operation_id, arg_request_digest)) \/ (GuardEnabled_ExecutionObservationMismatch(observation, arg_operation_id, arg_request_digest)) \/ (GuardEnabled_ReleaseExecution(observation, arg_operation_id, arg_request_digest, now_ms)) \/ (GuardEnabled_ReleaseExecutionAtDeadline(observation, arg_operation_id, arg_request_digest, now_ms)) \/ (GuardEnabled_ReleaseExecutionRefusedNotAuthorized(observation, arg_operation_id, arg_request_digest)) \/ (GuardEnabled_RecordExecuted(observation, arg_operation_id, arg_request_digest)) \/ (GuardEnabled_RecordExecutedRefusedNotAuthorized(observation, arg_operation_id, arg_request_digest)) \/ (GuardEnabled_CloseRefused(observation, arg_operation_id, arg_request_digest, now_ms)) \/ (GuardEnabled_CloseRefusedWithPermit(observation, arg_operation_id, arg_request_digest, now_ms)) \/ (GuardEnabled_CloseRefusedAtDeadline(observation, arg_operation_id, arg_request_digest, now_ms)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RecordExecutedRefusedBinding(observation, arg_operation_id, arg_request_digest, now_ms)
            /\ ambiguous_transition' = FALSE

Checked_RecordExecutedReplayed(observation, arg_operation_id, arg_request_digest, now_ms) ==
    /\ GuardEnabled_RecordExecutedReplayed(observation, arg_operation_id, arg_request_digest)
    /\ IF ((GuardEnabled_ObservationRefusedNotApprovedExecuted(observation)) \/ (GuardEnabled_ReleaseExecutionRefusedNotApprovedExecuted(observation)) \/ (GuardEnabled_RecordExecutedReplayRefusedBinding(observation, arg_operation_id, arg_request_digest)) \/ (GuardEnabled_CloseRefusedNotApprovedExecuted(observation)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RecordExecutedReplayed(observation, arg_operation_id, arg_request_digest, now_ms)
            /\ ambiguous_transition' = FALSE

Checked_RecordExecutedReplayRefusedBinding(observation, arg_operation_id, arg_request_digest, now_ms) ==
    /\ GuardEnabled_RecordExecutedReplayRefusedBinding(observation, arg_operation_id, arg_request_digest)
    /\ IF ((GuardEnabled_ObservationRefusedNotApprovedExecuted(observation)) \/ (GuardEnabled_ReleaseExecutionRefusedNotApprovedExecuted(observation)) \/ (GuardEnabled_RecordExecutedReplayed(observation, arg_operation_id, arg_request_digest)) \/ (GuardEnabled_CloseRefusedNotApprovedExecuted(observation)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RecordExecutedReplayRefusedBinding(observation, arg_operation_id, arg_request_digest, now_ms)
            /\ ambiguous_transition' = FALSE

Checked_RecordExecutedRefusedNotApprovedOpen(observation, arg_operation_id, arg_request_digest, now_ms) ==
    /\ GuardEnabled_RecordExecutedRefusedNotApprovedOpen(observation)
    /\ IF ((GuardEnabled_ObservationRefusedNotApprovedOpen(observation)) \/ (GuardEnabled_ReleaseExecutionRefusedNotApprovedOpen(observation)) \/ (GuardEnabled_CloseRefusedNotApprovedOpen(observation)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RecordExecutedRefusedNotApprovedOpen(observation, arg_operation_id, arg_request_digest, now_ms)
            /\ ambiguous_transition' = FALSE

Checked_RecordExecutedRefusedNotApprovedRejected(observation, arg_operation_id, arg_request_digest, now_ms) ==
    /\ GuardEnabled_RecordExecutedRefusedNotApprovedRejected(observation)
    /\ IF ((GuardEnabled_ObservationRefusedNotApprovedRejected(observation)) \/ (GuardEnabled_ReleaseExecutionRefusedNotApprovedRejected(observation)) \/ (GuardEnabled_CloseRefusedNotApprovedRejected(observation)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RecordExecutedRefusedNotApprovedRejected(observation, arg_operation_id, arg_request_digest, now_ms)
            /\ ambiguous_transition' = FALSE

Checked_RecordExecutedRefusedNotApprovedExpired(observation, arg_operation_id, arg_request_digest, now_ms) ==
    /\ GuardEnabled_RecordExecutedRefusedNotApprovedExpired(observation)
    /\ IF ((GuardEnabled_ObservationRefusedNotApprovedExpired(observation)) \/ (GuardEnabled_ReleaseExecutionRefusedNotApprovedExpired(observation)) \/ (GuardEnabled_CloseRefusedNotApprovedExpired(observation)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RecordExecutedRefusedNotApprovedExpired(observation, arg_operation_id, arg_request_digest, now_ms)
            /\ ambiguous_transition' = FALSE

Checked_RecordExecutedRefusedNotApprovedWithdrawn(observation, arg_operation_id, arg_request_digest, now_ms) ==
    /\ GuardEnabled_RecordExecutedRefusedNotApprovedWithdrawn(observation)
    /\ IF ((GuardEnabled_ObservationRefusedNotApprovedWithdrawn(observation)) \/ (GuardEnabled_ReleaseExecutionRefusedNotApprovedWithdrawn(observation)) \/ (GuardEnabled_CloseRefusedNotApprovedWithdrawn(observation)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RecordExecutedRefusedNotApprovedWithdrawn(observation, arg_operation_id, arg_request_digest, now_ms)
            /\ ambiguous_transition' = FALSE

Checked_RecordExecutedRefusedNotApprovedExecutionRefused(observation, arg_operation_id, arg_request_digest, now_ms) ==
    /\ GuardEnabled_RecordExecutedRefusedNotApprovedExecutionRefused(observation)
    /\ IF ((GuardEnabled_ObservationRefusedNotApprovedExecutionRefused(observation)) \/ (GuardEnabled_ReleaseExecutionRefusedNotApprovedExecutionRefused(observation)) \/ (GuardEnabled_CloseRefusedNotApprovedExecutionRefused(observation)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RecordExecutedRefusedNotApprovedExecutionRefused(observation, arg_operation_id, arg_request_digest, now_ms)
            /\ ambiguous_transition' = FALSE

Checked_CloseRefused(observation, arg_operation_id, arg_request_digest, now_ms) ==
    /\ GuardEnabled_CloseRefused(observation, arg_operation_id, arg_request_digest, now_ms)
    /\ IF ((GuardEnabled_AwaitExecutionReceipt(observation, arg_operation_id, arg_request_digest)) \/ (GuardEnabled_ObservationRefusedNotAuthorized(observation, arg_operation_id, arg_request_digest)) \/ (GuardEnabled_ExecutionObservationMismatch(observation, arg_operation_id, arg_request_digest)) \/ (GuardEnabled_ReleaseExecution(observation, arg_operation_id, arg_request_digest, now_ms)) \/ (GuardEnabled_ReleaseExecutionAtDeadline(observation, arg_operation_id, arg_request_digest, now_ms)) \/ (GuardEnabled_ReleaseExecutionRefusedNotAuthorized(observation, arg_operation_id, arg_request_digest)) \/ (GuardEnabled_RecordExecuted(observation, arg_operation_id, arg_request_digest)) \/ (GuardEnabled_RecordExecutedRefusedNotAuthorized(observation, arg_operation_id, arg_request_digest)) \/ (GuardEnabled_RecordExecutedRefusedBinding(observation, arg_operation_id, arg_request_digest)) \/ (GuardEnabled_CloseRefusedWithPermit(observation, arg_operation_id, arg_request_digest, now_ms)) \/ (GuardEnabled_CloseRefusedAtDeadline(observation, arg_operation_id, arg_request_digest, now_ms)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ CloseRefused(observation, arg_operation_id, arg_request_digest, now_ms)
            /\ ambiguous_transition' = FALSE

Checked_CloseRefusedWithPermit(observation, arg_operation_id, arg_request_digest, now_ms) ==
    /\ GuardEnabled_CloseRefusedWithPermit(observation, arg_operation_id, arg_request_digest, now_ms)
    /\ IF ((GuardEnabled_AwaitExecutionReceipt(observation, arg_operation_id, arg_request_digest)) \/ (GuardEnabled_ObservationRefusedNotAuthorized(observation, arg_operation_id, arg_request_digest)) \/ (GuardEnabled_ExecutionObservationMismatch(observation, arg_operation_id, arg_request_digest)) \/ (GuardEnabled_ReleaseExecution(observation, arg_operation_id, arg_request_digest, now_ms)) \/ (GuardEnabled_ReleaseExecutionAtDeadline(observation, arg_operation_id, arg_request_digest, now_ms)) \/ (GuardEnabled_ReleaseExecutionRefusedNotAuthorized(observation, arg_operation_id, arg_request_digest)) \/ (GuardEnabled_RecordExecuted(observation, arg_operation_id, arg_request_digest)) \/ (GuardEnabled_RecordExecutedRefusedNotAuthorized(observation, arg_operation_id, arg_request_digest)) \/ (GuardEnabled_RecordExecutedRefusedBinding(observation, arg_operation_id, arg_request_digest)) \/ (GuardEnabled_CloseRefused(observation, arg_operation_id, arg_request_digest, now_ms)) \/ (GuardEnabled_CloseRefusedAtDeadline(observation, arg_operation_id, arg_request_digest, now_ms)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ CloseRefusedWithPermit(observation, arg_operation_id, arg_request_digest, now_ms)
            /\ ambiguous_transition' = FALSE

Checked_CloseRefusedAtDeadline(observation, arg_operation_id, arg_request_digest, now_ms) ==
    /\ GuardEnabled_CloseRefusedAtDeadline(observation, arg_operation_id, arg_request_digest, now_ms)
    /\ IF ((GuardEnabled_AwaitExecutionReceipt(observation, arg_operation_id, arg_request_digest)) \/ (GuardEnabled_ObservationRefusedNotAuthorized(observation, arg_operation_id, arg_request_digest)) \/ (GuardEnabled_ExecutionObservationMismatch(observation, arg_operation_id, arg_request_digest)) \/ (GuardEnabled_ReleaseExecution(observation, arg_operation_id, arg_request_digest, now_ms)) \/ (GuardEnabled_ReleaseExecutionAtDeadline(observation, arg_operation_id, arg_request_digest, now_ms)) \/ (GuardEnabled_ReleaseExecutionRefusedNotAuthorized(observation, arg_operation_id, arg_request_digest)) \/ (GuardEnabled_RecordExecuted(observation, arg_operation_id, arg_request_digest)) \/ (GuardEnabled_RecordExecutedRefusedNotAuthorized(observation, arg_operation_id, arg_request_digest)) \/ (GuardEnabled_RecordExecutedRefusedBinding(observation, arg_operation_id, arg_request_digest)) \/ (GuardEnabled_CloseRefused(observation, arg_operation_id, arg_request_digest, now_ms)) \/ (GuardEnabled_CloseRefusedWithPermit(observation, arg_operation_id, arg_request_digest, now_ms)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ CloseRefusedAtDeadline(observation, arg_operation_id, arg_request_digest, now_ms)
            /\ ambiguous_transition' = FALSE

Checked_CloseRefusedNotApprovedOpen(observation, arg_operation_id, arg_request_digest, now_ms) ==
    /\ GuardEnabled_CloseRefusedNotApprovedOpen(observation)
    /\ IF ((GuardEnabled_ObservationRefusedNotApprovedOpen(observation)) \/ (GuardEnabled_ReleaseExecutionRefusedNotApprovedOpen(observation)) \/ (GuardEnabled_RecordExecutedRefusedNotApprovedOpen(observation)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ CloseRefusedNotApprovedOpen(observation, arg_operation_id, arg_request_digest, now_ms)
            /\ ambiguous_transition' = FALSE

Checked_CloseRefusedNotApprovedRejected(observation, arg_operation_id, arg_request_digest, now_ms) ==
    /\ GuardEnabled_CloseRefusedNotApprovedRejected(observation)
    /\ IF ((GuardEnabled_ObservationRefusedNotApprovedRejected(observation)) \/ (GuardEnabled_ReleaseExecutionRefusedNotApprovedRejected(observation)) \/ (GuardEnabled_RecordExecutedRefusedNotApprovedRejected(observation)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ CloseRefusedNotApprovedRejected(observation, arg_operation_id, arg_request_digest, now_ms)
            /\ ambiguous_transition' = FALSE

Checked_CloseRefusedNotApprovedExpired(observation, arg_operation_id, arg_request_digest, now_ms) ==
    /\ GuardEnabled_CloseRefusedNotApprovedExpired(observation)
    /\ IF ((GuardEnabled_ObservationRefusedNotApprovedExpired(observation)) \/ (GuardEnabled_ReleaseExecutionRefusedNotApprovedExpired(observation)) \/ (GuardEnabled_RecordExecutedRefusedNotApprovedExpired(observation)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ CloseRefusedNotApprovedExpired(observation, arg_operation_id, arg_request_digest, now_ms)
            /\ ambiguous_transition' = FALSE

Checked_CloseRefusedNotApprovedWithdrawn(observation, arg_operation_id, arg_request_digest, now_ms) ==
    /\ GuardEnabled_CloseRefusedNotApprovedWithdrawn(observation)
    /\ IF ((GuardEnabled_ObservationRefusedNotApprovedWithdrawn(observation)) \/ (GuardEnabled_ReleaseExecutionRefusedNotApprovedWithdrawn(observation)) \/ (GuardEnabled_RecordExecutedRefusedNotApprovedWithdrawn(observation)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ CloseRefusedNotApprovedWithdrawn(observation, arg_operation_id, arg_request_digest, now_ms)
            /\ ambiguous_transition' = FALSE

Checked_CloseRefusedNotApprovedExecuted(observation, arg_operation_id, arg_request_digest, now_ms) ==
    /\ GuardEnabled_CloseRefusedNotApprovedExecuted(observation)
    /\ IF ((GuardEnabled_ObservationRefusedNotApprovedExecuted(observation)) \/ (GuardEnabled_ReleaseExecutionRefusedNotApprovedExecuted(observation)) \/ (GuardEnabled_RecordExecutedReplayed(observation, arg_operation_id, arg_request_digest)) \/ (GuardEnabled_RecordExecutedReplayRefusedBinding(observation, arg_operation_id, arg_request_digest)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ CloseRefusedNotApprovedExecuted(observation, arg_operation_id, arg_request_digest, now_ms)
            /\ ambiguous_transition' = FALSE

Checked_CloseRefusedNotApprovedExecutionRefused(observation, arg_operation_id, arg_request_digest, now_ms) ==
    /\ GuardEnabled_CloseRefusedNotApprovedExecutionRefused(observation)
    /\ IF ((GuardEnabled_ObservationRefusedNotApprovedExecutionRefused(observation)) \/ (GuardEnabled_ReleaseExecutionRefusedNotApprovedExecutionRefused(observation)) \/ (GuardEnabled_RecordExecutedRefusedNotApprovedExecutionRefused(observation)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ CloseRefusedNotApprovedExecutionRefused(observation, arg_operation_id, arg_request_digest, now_ms)
            /\ ambiguous_transition' = FALSE

Checked_SettleNoticeDeliveredRejected(delivered) ==
    /\ GuardEnabled_SettleNoticeDeliveredRejected(delivered)
    /\ IF ((GuardEnabled_SettleNoticeFailedRejected(delivered)) \/ (GuardEnabled_SettleNoticeReplayedRejected(delivered)) \/ (GuardEnabled_SettleNoticeRefusedRejected(delivered)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ SettleNoticeDeliveredRejected(delivered)
            /\ ambiguous_transition' = FALSE

Checked_SettleNoticeDeliveredExpired(delivered) ==
    /\ GuardEnabled_SettleNoticeDeliveredExpired(delivered)
    /\ IF ((GuardEnabled_SettleNoticeFailedExpired(delivered)) \/ (GuardEnabled_SettleNoticeReplayedExpired(delivered)) \/ (GuardEnabled_SettleNoticeRefusedExpired(delivered)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ SettleNoticeDeliveredExpired(delivered)
            /\ ambiguous_transition' = FALSE

Checked_SettleNoticeDeliveredWithdrawn(delivered) ==
    /\ GuardEnabled_SettleNoticeDeliveredWithdrawn(delivered)
    /\ IF ((GuardEnabled_SettleNoticeFailedWithdrawn(delivered)) \/ (GuardEnabled_SettleNoticeReplayedWithdrawn(delivered)) \/ (GuardEnabled_SettleNoticeRefusedWithdrawn(delivered)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ SettleNoticeDeliveredWithdrawn(delivered)
            /\ ambiguous_transition' = FALSE

Checked_SettleNoticeDeliveredExecuted(delivered) ==
    /\ GuardEnabled_SettleNoticeDeliveredExecuted(delivered)
    /\ IF ((GuardEnabled_SettleNoticeFailedExecuted(delivered)) \/ (GuardEnabled_SettleNoticeReplayedExecuted(delivered)) \/ (GuardEnabled_SettleNoticeRefusedExecuted(delivered)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ SettleNoticeDeliveredExecuted(delivered)
            /\ ambiguous_transition' = FALSE

Checked_SettleNoticeDeliveredExecutionRefused(delivered) ==
    /\ GuardEnabled_SettleNoticeDeliveredExecutionRefused(delivered)
    /\ IF ((GuardEnabled_SettleNoticeFailedExecutionRefused(delivered)) \/ (GuardEnabled_SettleNoticeReplayedExecutionRefused(delivered)) \/ (GuardEnabled_SettleNoticeRefusedExecutionRefused(delivered)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ SettleNoticeDeliveredExecutionRefused(delivered)
            /\ ambiguous_transition' = FALSE

Checked_SettleNoticeFailedRejected(delivered) ==
    /\ GuardEnabled_SettleNoticeFailedRejected(delivered)
    /\ IF ((GuardEnabled_SettleNoticeDeliveredRejected(delivered)) \/ (GuardEnabled_SettleNoticeReplayedRejected(delivered)) \/ (GuardEnabled_SettleNoticeRefusedRejected(delivered)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ SettleNoticeFailedRejected(delivered)
            /\ ambiguous_transition' = FALSE

Checked_SettleNoticeFailedExpired(delivered) ==
    /\ GuardEnabled_SettleNoticeFailedExpired(delivered)
    /\ IF ((GuardEnabled_SettleNoticeDeliveredExpired(delivered)) \/ (GuardEnabled_SettleNoticeReplayedExpired(delivered)) \/ (GuardEnabled_SettleNoticeRefusedExpired(delivered)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ SettleNoticeFailedExpired(delivered)
            /\ ambiguous_transition' = FALSE

Checked_SettleNoticeFailedWithdrawn(delivered) ==
    /\ GuardEnabled_SettleNoticeFailedWithdrawn(delivered)
    /\ IF ((GuardEnabled_SettleNoticeDeliveredWithdrawn(delivered)) \/ (GuardEnabled_SettleNoticeReplayedWithdrawn(delivered)) \/ (GuardEnabled_SettleNoticeRefusedWithdrawn(delivered)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ SettleNoticeFailedWithdrawn(delivered)
            /\ ambiguous_transition' = FALSE

Checked_SettleNoticeFailedExecuted(delivered) ==
    /\ GuardEnabled_SettleNoticeFailedExecuted(delivered)
    /\ IF ((GuardEnabled_SettleNoticeDeliveredExecuted(delivered)) \/ (GuardEnabled_SettleNoticeReplayedExecuted(delivered)) \/ (GuardEnabled_SettleNoticeRefusedExecuted(delivered)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ SettleNoticeFailedExecuted(delivered)
            /\ ambiguous_transition' = FALSE

Checked_SettleNoticeFailedExecutionRefused(delivered) ==
    /\ GuardEnabled_SettleNoticeFailedExecutionRefused(delivered)
    /\ IF ((GuardEnabled_SettleNoticeDeliveredExecutionRefused(delivered)) \/ (GuardEnabled_SettleNoticeReplayedExecutionRefused(delivered)) \/ (GuardEnabled_SettleNoticeRefusedExecutionRefused(delivered)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ SettleNoticeFailedExecutionRefused(delivered)
            /\ ambiguous_transition' = FALSE

Checked_SettleNoticeReplayedRejected(delivered) ==
    /\ GuardEnabled_SettleNoticeReplayedRejected(delivered)
    /\ IF ((GuardEnabled_SettleNoticeDeliveredRejected(delivered)) \/ (GuardEnabled_SettleNoticeFailedRejected(delivered)) \/ (GuardEnabled_SettleNoticeRefusedRejected(delivered)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ SettleNoticeReplayedRejected(delivered)
            /\ ambiguous_transition' = FALSE

Checked_SettleNoticeReplayedExpired(delivered) ==
    /\ GuardEnabled_SettleNoticeReplayedExpired(delivered)
    /\ IF ((GuardEnabled_SettleNoticeDeliveredExpired(delivered)) \/ (GuardEnabled_SettleNoticeFailedExpired(delivered)) \/ (GuardEnabled_SettleNoticeRefusedExpired(delivered)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ SettleNoticeReplayedExpired(delivered)
            /\ ambiguous_transition' = FALSE

Checked_SettleNoticeReplayedWithdrawn(delivered) ==
    /\ GuardEnabled_SettleNoticeReplayedWithdrawn(delivered)
    /\ IF ((GuardEnabled_SettleNoticeDeliveredWithdrawn(delivered)) \/ (GuardEnabled_SettleNoticeFailedWithdrawn(delivered)) \/ (GuardEnabled_SettleNoticeRefusedWithdrawn(delivered)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ SettleNoticeReplayedWithdrawn(delivered)
            /\ ambiguous_transition' = FALSE

Checked_SettleNoticeReplayedExecuted(delivered) ==
    /\ GuardEnabled_SettleNoticeReplayedExecuted(delivered)
    /\ IF ((GuardEnabled_SettleNoticeDeliveredExecuted(delivered)) \/ (GuardEnabled_SettleNoticeFailedExecuted(delivered)) \/ (GuardEnabled_SettleNoticeRefusedExecuted(delivered)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ SettleNoticeReplayedExecuted(delivered)
            /\ ambiguous_transition' = FALSE

Checked_SettleNoticeReplayedExecutionRefused(delivered) ==
    /\ GuardEnabled_SettleNoticeReplayedExecutionRefused(delivered)
    /\ IF ((GuardEnabled_SettleNoticeDeliveredExecutionRefused(delivered)) \/ (GuardEnabled_SettleNoticeFailedExecutionRefused(delivered)) \/ (GuardEnabled_SettleNoticeRefusedExecutionRefused(delivered)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ SettleNoticeReplayedExecutionRefused(delivered)
            /\ ambiguous_transition' = FALSE

Checked_SettleNoticeRefusedRejected(delivered) ==
    /\ GuardEnabled_SettleNoticeRefusedRejected(delivered)
    /\ IF ((GuardEnabled_SettleNoticeDeliveredRejected(delivered)) \/ (GuardEnabled_SettleNoticeFailedRejected(delivered)) \/ (GuardEnabled_SettleNoticeReplayedRejected(delivered)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ SettleNoticeRefusedRejected(delivered)
            /\ ambiguous_transition' = FALSE

Checked_SettleNoticeRefusedExpired(delivered) ==
    /\ GuardEnabled_SettleNoticeRefusedExpired(delivered)
    /\ IF ((GuardEnabled_SettleNoticeDeliveredExpired(delivered)) \/ (GuardEnabled_SettleNoticeFailedExpired(delivered)) \/ (GuardEnabled_SettleNoticeReplayedExpired(delivered)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ SettleNoticeRefusedExpired(delivered)
            /\ ambiguous_transition' = FALSE

Checked_SettleNoticeRefusedWithdrawn(delivered) ==
    /\ GuardEnabled_SettleNoticeRefusedWithdrawn(delivered)
    /\ IF ((GuardEnabled_SettleNoticeDeliveredWithdrawn(delivered)) \/ (GuardEnabled_SettleNoticeFailedWithdrawn(delivered)) \/ (GuardEnabled_SettleNoticeReplayedWithdrawn(delivered)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ SettleNoticeRefusedWithdrawn(delivered)
            /\ ambiguous_transition' = FALSE

Checked_SettleNoticeRefusedExecuted(delivered) ==
    /\ GuardEnabled_SettleNoticeRefusedExecuted(delivered)
    /\ IF ((GuardEnabled_SettleNoticeDeliveredExecuted(delivered)) \/ (GuardEnabled_SettleNoticeFailedExecuted(delivered)) \/ (GuardEnabled_SettleNoticeReplayedExecuted(delivered)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ SettleNoticeRefusedExecuted(delivered)
            /\ ambiguous_transition' = FALSE

Checked_SettleNoticeRefusedExecutionRefused(delivered) ==
    /\ GuardEnabled_SettleNoticeRefusedExecutionRefused(delivered)
    /\ IF ((GuardEnabled_SettleNoticeDeliveredExecutionRefused(delivered)) \/ (GuardEnabled_SettleNoticeFailedExecutionRefused(delivered)) \/ (GuardEnabled_SettleNoticeReplayedExecutionRefused(delivered)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ SettleNoticeRefusedExecutionRefused(delivered)
            /\ ambiguous_transition' = FALSE

Checked_SettleNoticeRefusedNotEndedOpen(delivered) ==
    /\ SettleNoticeRefusedNotEndedOpen(delivered)
    /\ ambiguous_transition' = FALSE

Checked_SettleNoticeRefusedNotEndedApproved(delivered) ==
    /\ SettleNoticeRefusedNotEndedApproved(delivered)
    /\ ambiguous_transition' = FALSE

Checked_AuthorizeExecutionRefusedApproverRevoked(arg_operation_id, arg_request_digest, approver_current, now_ms) ==
    /\ GuardEnabled_AuthorizeExecutionRefusedApproverRevoked(arg_operation_id, arg_request_digest, approver_current, now_ms)
    /\ IF ((GuardEnabled_AuthorizeExecution(arg_operation_id, arg_request_digest, approver_current, now_ms)) \/ (GuardEnabled_AuthorizeExecutionAtDeadline(arg_operation_id, arg_request_digest, now_ms)) \/ (GuardEnabled_AuthorizeExecutionRefusedSettlementOwed(arg_operation_id, arg_request_digest, approver_current, now_ms)) \/ (GuardEnabled_AuthorizeExecutionRefusedBinding(arg_operation_id, arg_request_digest)) \/ (GuardEnabled_AuthorizeExecutionRefusedRevokedSettlementOwed(arg_operation_id, arg_request_digest, approver_current, now_ms)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ AuthorizeExecutionRefusedApproverRevoked(arg_operation_id, arg_request_digest, approver_current, now_ms)
            /\ ambiguous_transition' = FALSE

Checked_AuthorizeExecutionRefusedRevokedSettlementOwed(arg_operation_id, arg_request_digest, approver_current, now_ms) ==
    /\ GuardEnabled_AuthorizeExecutionRefusedRevokedSettlementOwed(arg_operation_id, arg_request_digest, approver_current, now_ms)
    /\ IF ((GuardEnabled_AuthorizeExecution(arg_operation_id, arg_request_digest, approver_current, now_ms)) \/ (GuardEnabled_AuthorizeExecutionAtDeadline(arg_operation_id, arg_request_digest, now_ms)) \/ (GuardEnabled_AuthorizeExecutionRefusedSettlementOwed(arg_operation_id, arg_request_digest, approver_current, now_ms)) \/ (GuardEnabled_AuthorizeExecutionRefusedBinding(arg_operation_id, arg_request_digest)) \/ (GuardEnabled_AuthorizeExecutionRefusedApproverRevoked(arg_operation_id, arg_request_digest, approver_current, now_ms)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ AuthorizeExecutionRefusedRevokedSettlementOwed(arg_operation_id, arg_request_digest, approver_current, now_ms)
            /\ ambiguous_transition' = FALSE

Checked_OweCleanup ==
    /\ GuardEnabled_OweCleanup
    /\ IF ((GuardEnabled_OweCleanupReplayed) \/ (GuardEnabled_OweCleanupRefusedNotAuthorized))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ OweCleanup
            /\ ambiguous_transition' = FALSE

Checked_OweCleanupReplayed ==
    /\ GuardEnabled_OweCleanupReplayed
    /\ IF ((GuardEnabled_OweCleanup) \/ (GuardEnabled_OweCleanupRefusedNotAuthorized))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ OweCleanupReplayed
            /\ ambiguous_transition' = FALSE

Checked_OweCleanupRefusedNotAuthorized ==
    /\ GuardEnabled_OweCleanupRefusedNotAuthorized
    /\ IF ((GuardEnabled_OweCleanup) \/ (GuardEnabled_OweCleanupReplayed))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ OweCleanupRefusedNotAuthorized
            /\ ambiguous_transition' = FALSE

Checked_OweCleanupRefusedNotApprovedOpen ==
    /\ OweCleanupRefusedNotApprovedOpen
    /\ ambiguous_transition' = FALSE

Checked_OweCleanupRefusedNotApprovedRejected ==
    /\ OweCleanupRefusedNotApprovedRejected
    /\ ambiguous_transition' = FALSE

Checked_OweCleanupRefusedNotApprovedExpired ==
    /\ OweCleanupRefusedNotApprovedExpired
    /\ ambiguous_transition' = FALSE

Checked_OweCleanupRefusedNotApprovedWithdrawn ==
    /\ OweCleanupRefusedNotApprovedWithdrawn
    /\ ambiguous_transition' = FALSE

Checked_OweCleanupRefusedNotApprovedExecuted ==
    /\ OweCleanupRefusedNotApprovedExecuted
    /\ ambiguous_transition' = FALSE

Checked_OweCleanupRefusedNotApprovedExecutionRefused ==
    /\ OweCleanupRefusedNotApprovedExecutionRefused
    /\ ambiguous_transition' = FALSE

Checked_SettleCleanupExecuted ==
    /\ GuardEnabled_SettleCleanupExecuted
    /\ IF ((GuardEnabled_SettleCleanupRefusedNotOwedExecuted))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ SettleCleanupExecuted
            /\ ambiguous_transition' = FALSE

Checked_SettleCleanupExecutionRefused ==
    /\ GuardEnabled_SettleCleanupExecutionRefused
    /\ IF ((GuardEnabled_SettleCleanupRefusedNotOwedExecutionRefused))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ SettleCleanupExecutionRefused
            /\ ambiguous_transition' = FALSE

Checked_SettleCleanupExpired ==
    /\ GuardEnabled_SettleCleanupExpired
    /\ IF ((GuardEnabled_SettleCleanupRefusedNotOwedExpired))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ SettleCleanupExpired
            /\ ambiguous_transition' = FALSE

Checked_SettleCleanupRefusedNotOwedRejected ==
    /\ SettleCleanupRefusedNotOwedRejected
    /\ ambiguous_transition' = FALSE

Checked_SettleCleanupRefusedNotOwedExpired ==
    /\ GuardEnabled_SettleCleanupRefusedNotOwedExpired
    /\ IF ((GuardEnabled_SettleCleanupExpired))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ SettleCleanupRefusedNotOwedExpired
            /\ ambiguous_transition' = FALSE

Checked_SettleCleanupRefusedNotOwedWithdrawn ==
    /\ SettleCleanupRefusedNotOwedWithdrawn
    /\ ambiguous_transition' = FALSE

Checked_SettleCleanupRefusedNotOwedExecuted ==
    /\ GuardEnabled_SettleCleanupRefusedNotOwedExecuted
    /\ IF ((GuardEnabled_SettleCleanupExecuted))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ SettleCleanupRefusedNotOwedExecuted
            /\ ambiguous_transition' = FALSE

Checked_SettleCleanupRefusedNotOwedExecutionRefused ==
    /\ GuardEnabled_SettleCleanupRefusedNotOwedExecutionRefused
    /\ IF ((GuardEnabled_SettleCleanupExecutionRefused))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ SettleCleanupRefusedNotOwedExecutionRefused
            /\ ambiguous_transition' = FALSE

Checked_SettleCleanupRefusedNotEndedOpen ==
    /\ SettleCleanupRefusedNotEndedOpen
    /\ ambiguous_transition' = FALSE

Checked_SettleCleanupRefusedNotEndedApproved ==
    /\ SettleCleanupRefusedNotEndedApproved
    /\ ambiguous_transition' = FALSE

Checked_SettleReply(digest) ==
    /\ GuardEnabled_SettleReply
    /\ IF ((GuardEnabled_SettleReplyReplayed(digest)) \/ (GuardEnabled_SettleReplyRefusedOther(digest)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ SettleReply(digest)
            /\ ambiguous_transition' = FALSE

Checked_SettleReplyReplayed(digest) ==
    /\ GuardEnabled_SettleReplyReplayed(digest)
    /\ IF ((GuardEnabled_SettleReply) \/ (GuardEnabled_SettleReplyRefusedOther(digest)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ SettleReplyReplayed(digest)
            /\ ambiguous_transition' = FALSE

Checked_SettleReplyRefusedOther(digest) ==
    /\ GuardEnabled_SettleReplyRefusedOther(digest)
    /\ IF ((GuardEnabled_SettleReply) \/ (GuardEnabled_SettleReplyReplayed(digest)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ SettleReplyRefusedOther(digest)
            /\ ambiguous_transition' = FALSE

Checked_SettleReplyRefusedNotExecutedOpen(digest) ==
    /\ SettleReplyRefusedNotExecutedOpen(digest)
    /\ ambiguous_transition' = FALSE

Checked_SettleReplyRefusedNotExecutedApproved(digest) ==
    /\ SettleReplyRefusedNotExecutedApproved(digest)
    /\ ambiguous_transition' = FALSE

Checked_SettleReplyRefusedNotExecutedRejected(digest) ==
    /\ SettleReplyRefusedNotExecutedRejected(digest)
    /\ ambiguous_transition' = FALSE

Checked_SettleReplyRefusedNotExecutedExpired(digest) ==
    /\ SettleReplyRefusedNotExecutedExpired(digest)
    /\ ambiguous_transition' = FALSE

Checked_SettleReplyRefusedNotExecutedWithdrawn(digest) ==
    /\ SettleReplyRefusedNotExecutedWithdrawn(digest)
    /\ ambiguous_transition' = FALSE

Checked_SettleReplyRefusedNotExecutedExecutionRefused(digest) ==
    /\ SettleReplyRefusedNotExecutedExecutionRefused(digest)
    /\ ambiguous_transition' = FALSE

ExclusivityTerminalStutter == TerminalStutter /\ UNCHANGED ambiguous_transition

ExclusivityNext ==
    \/ (phase = "Unheld") /\ \E arg_decision_id \in StringValues : \E now_ms \in 0..2 : \E arg_deadline_at_ms \in 0..2 : \E arg_subject_digest \in DecisionDigestValues : \E arg_operation_id \in StringValues : \E arg_request_digest \in DecisionDigestValues : \E arg_requester \in DecisionPartyValues : \E arg_approver_id \in DecisionPartyValues : \E arg_reviewer \in OptionDecisionPartyValues : \E notice_routable \in BOOLEAN : Checked_HoldHuman(arg_decision_id, now_ms, arg_deadline_at_ms, arg_subject_digest, arg_operation_id, arg_request_digest, arg_requester, arg_approver_id, arg_reviewer, notice_routable)
    \/ (phase = "Unheld") /\ \E arg_decision_id \in StringValues : \E now_ms \in 0..2 : \E arg_deadline_at_ms \in 0..2 : \E arg_subject_digest \in DecisionDigestValues : \E arg_operation_id \in StringValues : \E arg_request_digest \in DecisionDigestValues : \E arg_requester \in DecisionPartyValues : \E arg_approver_id \in DecisionPartyValues : \E arg_reviewer \in OptionDecisionPartyValues : \E notice_routable \in BOOLEAN : Checked_HoldReview(arg_decision_id, now_ms, arg_deadline_at_ms, arg_subject_digest, arg_operation_id, arg_request_digest, arg_requester, arg_approver_id, arg_reviewer, notice_routable)
    \/ (phase = "Unheld") /\ \E arg_decision_id \in StringValues : \E now_ms \in 0..2 : \E arg_deadline_at_ms \in 0..2 : \E arg_subject_digest \in DecisionDigestValues : \E arg_operation_id \in StringValues : \E arg_request_digest \in DecisionDigestValues : \E arg_requester \in DecisionPartyValues : \E arg_approver_id \in DecisionPartyValues : \E arg_reviewer \in OptionDecisionPartyValues : \E notice_routable \in BOOLEAN : Checked_HoldRefusedWindow(arg_decision_id, now_ms, arg_deadline_at_ms, arg_subject_digest, arg_operation_id, arg_request_digest, arg_requester, arg_approver_id, arg_reviewer, notice_routable)
    \/ (phase = "Unheld") /\ \E arg_decision_id \in StringValues : \E now_ms \in 0..2 : \E arg_deadline_at_ms \in 0..2 : \E arg_subject_digest \in DecisionDigestValues : \E arg_operation_id \in StringValues : \E arg_request_digest \in DecisionDigestValues : \E arg_requester \in DecisionPartyValues : \E arg_approver_id \in DecisionPartyValues : \E arg_reviewer \in OptionDecisionPartyValues : \E notice_routable \in BOOLEAN : Checked_HoldRefusedSelfReview(arg_decision_id, now_ms, arg_deadline_at_ms, arg_subject_digest, arg_operation_id, arg_request_digest, arg_requester, arg_approver_id, arg_reviewer, notice_routable)
    \/ (phase = "Open") /\ \E arg_decision_id \in StringValues : \E now_ms \in 0..2 : \E arg_deadline_at_ms \in 0..2 : \E arg_subject_digest \in DecisionDigestValues : \E arg_operation_id \in StringValues : \E arg_request_digest \in DecisionDigestValues : \E arg_requester \in DecisionPartyValues : \E arg_approver_id \in DecisionPartyValues : \E arg_reviewer \in OptionDecisionPartyValues : \E notice_routable \in BOOLEAN : Checked_HoldReplayedOpen(arg_decision_id, now_ms, arg_deadline_at_ms, arg_subject_digest, arg_operation_id, arg_request_digest, arg_requester, arg_approver_id, arg_reviewer, notice_routable)
    \/ (phase = "Approved") /\ \E arg_decision_id \in StringValues : \E now_ms \in 0..2 : \E arg_deadline_at_ms \in 0..2 : \E arg_subject_digest \in DecisionDigestValues : \E arg_operation_id \in StringValues : \E arg_request_digest \in DecisionDigestValues : \E arg_requester \in DecisionPartyValues : \E arg_approver_id \in DecisionPartyValues : \E arg_reviewer \in OptionDecisionPartyValues : \E notice_routable \in BOOLEAN : Checked_HoldReplayedApproved(arg_decision_id, now_ms, arg_deadline_at_ms, arg_subject_digest, arg_operation_id, arg_request_digest, arg_requester, arg_approver_id, arg_reviewer, notice_routable)
    \/ (phase = "Rejected") /\ \E arg_decision_id \in StringValues : \E now_ms \in 0..2 : \E arg_deadline_at_ms \in 0..2 : \E arg_subject_digest \in DecisionDigestValues : \E arg_operation_id \in StringValues : \E arg_request_digest \in DecisionDigestValues : \E arg_requester \in DecisionPartyValues : \E arg_approver_id \in DecisionPartyValues : \E arg_reviewer \in OptionDecisionPartyValues : \E notice_routable \in BOOLEAN : Checked_HoldReplayedRejected(arg_decision_id, now_ms, arg_deadline_at_ms, arg_subject_digest, arg_operation_id, arg_request_digest, arg_requester, arg_approver_id, arg_reviewer, notice_routable)
    \/ (phase = "Expired") /\ \E arg_decision_id \in StringValues : \E now_ms \in 0..2 : \E arg_deadline_at_ms \in 0..2 : \E arg_subject_digest \in DecisionDigestValues : \E arg_operation_id \in StringValues : \E arg_request_digest \in DecisionDigestValues : \E arg_requester \in DecisionPartyValues : \E arg_approver_id \in DecisionPartyValues : \E arg_reviewer \in OptionDecisionPartyValues : \E notice_routable \in BOOLEAN : Checked_HoldReplayedExpired(arg_decision_id, now_ms, arg_deadline_at_ms, arg_subject_digest, arg_operation_id, arg_request_digest, arg_requester, arg_approver_id, arg_reviewer, notice_routable)
    \/ (phase = "Withdrawn") /\ \E arg_decision_id \in StringValues : \E now_ms \in 0..2 : \E arg_deadline_at_ms \in 0..2 : \E arg_subject_digest \in DecisionDigestValues : \E arg_operation_id \in StringValues : \E arg_request_digest \in DecisionDigestValues : \E arg_requester \in DecisionPartyValues : \E arg_approver_id \in DecisionPartyValues : \E arg_reviewer \in OptionDecisionPartyValues : \E notice_routable \in BOOLEAN : Checked_HoldReplayedWithdrawn(arg_decision_id, now_ms, arg_deadline_at_ms, arg_subject_digest, arg_operation_id, arg_request_digest, arg_requester, arg_approver_id, arg_reviewer, notice_routable)
    \/ (phase = "Executed") /\ \E arg_decision_id \in StringValues : \E now_ms \in 0..2 : \E arg_deadline_at_ms \in 0..2 : \E arg_subject_digest \in DecisionDigestValues : \E arg_operation_id \in StringValues : \E arg_request_digest \in DecisionDigestValues : \E arg_requester \in DecisionPartyValues : \E arg_approver_id \in DecisionPartyValues : \E arg_reviewer \in OptionDecisionPartyValues : \E notice_routable \in BOOLEAN : Checked_HoldReplayedExecuted(arg_decision_id, now_ms, arg_deadline_at_ms, arg_subject_digest, arg_operation_id, arg_request_digest, arg_requester, arg_approver_id, arg_reviewer, notice_routable)
    \/ (phase = "ExecutionRefused") /\ \E arg_decision_id \in StringValues : \E now_ms \in 0..2 : \E arg_deadline_at_ms \in 0..2 : \E arg_subject_digest \in DecisionDigestValues : \E arg_operation_id \in StringValues : \E arg_request_digest \in DecisionDigestValues : \E arg_requester \in DecisionPartyValues : \E arg_approver_id \in DecisionPartyValues : \E arg_reviewer \in OptionDecisionPartyValues : \E notice_routable \in BOOLEAN : Checked_HoldReplayedExecutionRefused(arg_decision_id, now_ms, arg_deadline_at_ms, arg_subject_digest, arg_operation_id, arg_request_digest, arg_requester, arg_approver_id, arg_reviewer, notice_routable)
    \/ (phase = "Open") /\ \E arg_decision_id \in StringValues : \E now_ms \in 0..2 : \E arg_deadline_at_ms \in 0..2 : \E arg_subject_digest \in DecisionDigestValues : \E arg_operation_id \in StringValues : \E arg_request_digest \in DecisionDigestValues : \E arg_requester \in DecisionPartyValues : \E arg_approver_id \in DecisionPartyValues : \E arg_reviewer \in OptionDecisionPartyValues : \E notice_routable \in BOOLEAN : Checked_HoldConflictOpen(arg_decision_id, now_ms, arg_deadline_at_ms, arg_subject_digest, arg_operation_id, arg_request_digest, arg_requester, arg_approver_id, arg_reviewer, notice_routable)
    \/ (phase = "Approved") /\ \E arg_decision_id \in StringValues : \E now_ms \in 0..2 : \E arg_deadline_at_ms \in 0..2 : \E arg_subject_digest \in DecisionDigestValues : \E arg_operation_id \in StringValues : \E arg_request_digest \in DecisionDigestValues : \E arg_requester \in DecisionPartyValues : \E arg_approver_id \in DecisionPartyValues : \E arg_reviewer \in OptionDecisionPartyValues : \E notice_routable \in BOOLEAN : Checked_HoldConflictApproved(arg_decision_id, now_ms, arg_deadline_at_ms, arg_subject_digest, arg_operation_id, arg_request_digest, arg_requester, arg_approver_id, arg_reviewer, notice_routable)
    \/ (phase = "Rejected") /\ \E arg_decision_id \in StringValues : \E now_ms \in 0..2 : \E arg_deadline_at_ms \in 0..2 : \E arg_subject_digest \in DecisionDigestValues : \E arg_operation_id \in StringValues : \E arg_request_digest \in DecisionDigestValues : \E arg_requester \in DecisionPartyValues : \E arg_approver_id \in DecisionPartyValues : \E arg_reviewer \in OptionDecisionPartyValues : \E notice_routable \in BOOLEAN : Checked_HoldConflictRejected(arg_decision_id, now_ms, arg_deadline_at_ms, arg_subject_digest, arg_operation_id, arg_request_digest, arg_requester, arg_approver_id, arg_reviewer, notice_routable)
    \/ (phase = "Expired") /\ \E arg_decision_id \in StringValues : \E now_ms \in 0..2 : \E arg_deadline_at_ms \in 0..2 : \E arg_subject_digest \in DecisionDigestValues : \E arg_operation_id \in StringValues : \E arg_request_digest \in DecisionDigestValues : \E arg_requester \in DecisionPartyValues : \E arg_approver_id \in DecisionPartyValues : \E arg_reviewer \in OptionDecisionPartyValues : \E notice_routable \in BOOLEAN : Checked_HoldConflictExpired(arg_decision_id, now_ms, arg_deadline_at_ms, arg_subject_digest, arg_operation_id, arg_request_digest, arg_requester, arg_approver_id, arg_reviewer, notice_routable)
    \/ (phase = "Withdrawn") /\ \E arg_decision_id \in StringValues : \E now_ms \in 0..2 : \E arg_deadline_at_ms \in 0..2 : \E arg_subject_digest \in DecisionDigestValues : \E arg_operation_id \in StringValues : \E arg_request_digest \in DecisionDigestValues : \E arg_requester \in DecisionPartyValues : \E arg_approver_id \in DecisionPartyValues : \E arg_reviewer \in OptionDecisionPartyValues : \E notice_routable \in BOOLEAN : Checked_HoldConflictWithdrawn(arg_decision_id, now_ms, arg_deadline_at_ms, arg_subject_digest, arg_operation_id, arg_request_digest, arg_requester, arg_approver_id, arg_reviewer, notice_routable)
    \/ (phase = "Executed") /\ \E arg_decision_id \in StringValues : \E now_ms \in 0..2 : \E arg_deadline_at_ms \in 0..2 : \E arg_subject_digest \in DecisionDigestValues : \E arg_operation_id \in StringValues : \E arg_request_digest \in DecisionDigestValues : \E arg_requester \in DecisionPartyValues : \E arg_approver_id \in DecisionPartyValues : \E arg_reviewer \in OptionDecisionPartyValues : \E notice_routable \in BOOLEAN : Checked_HoldConflictExecuted(arg_decision_id, now_ms, arg_deadline_at_ms, arg_subject_digest, arg_operation_id, arg_request_digest, arg_requester, arg_approver_id, arg_reviewer, notice_routable)
    \/ (phase = "ExecutionRefused") /\ \E arg_decision_id \in StringValues : \E now_ms \in 0..2 : \E arg_deadline_at_ms \in 0..2 : \E arg_subject_digest \in DecisionDigestValues : \E arg_operation_id \in StringValues : \E arg_request_digest \in DecisionDigestValues : \E arg_requester \in DecisionPartyValues : \E arg_approver_id \in DecisionPartyValues : \E arg_reviewer \in OptionDecisionPartyValues : \E notice_routable \in BOOLEAN : Checked_HoldConflictExecutionRefused(arg_decision_id, now_ms, arg_deadline_at_ms, arg_subject_digest, arg_operation_id, arg_request_digest, arg_requester, arg_approver_id, arg_reviewer, notice_routable)
    \/ (phase = "Open") /\ \E audience \in DecisionPartyValues : \E digest \in DecisionDigestValues : \E complete \in BOOLEAN : \E link_served_digest \in OptionDecisionDigestValues : \E presented_at_ms \in 0..2 : \E now_ms \in 0..2 : Checked_PresentAtDeadline(audience, digest, complete, link_served_digest, presented_at_ms, now_ms)
    \/ (phase = "Open") /\ \E audience \in DecisionPartyValues : \E digest \in DecisionDigestValues : \E complete \in BOOLEAN : \E link_served_digest \in OptionDecisionDigestValues : \E presented_at_ms \in 0..2 : \E now_ms \in 0..2 : Checked_PresentRefusedSubjectChanged(audience, digest, complete, link_served_digest, presented_at_ms, now_ms)
    \/ (phase = "Open") /\ \E audience \in DecisionPartyValues : \E digest \in DecisionDigestValues : \E complete \in BOOLEAN : \E link_served_digest \in OptionDecisionDigestValues : \E presented_at_ms \in 0..2 : \E now_ms \in 0..2 : Checked_PresentRefusedIncomplete(audience, digest, complete, link_served_digest, presented_at_ms, now_ms)
    \/ (phase = "Open") /\ \E audience \in DecisionPartyValues : \E digest \in DecisionDigestValues : \E complete \in BOOLEAN : \E link_served_digest \in OptionDecisionDigestValues : \E presented_at_ms \in 0..2 : \E now_ms \in 0..2 : Checked_PresentToApprover(audience, digest, complete, link_served_digest, presented_at_ms, now_ms)
    \/ (phase = "Open") /\ \E audience \in DecisionPartyValues : \E digest \in DecisionDigestValues : \E complete \in BOOLEAN : \E link_served_digest \in OptionDecisionDigestValues : \E presented_at_ms \in 0..2 : \E now_ms \in 0..2 : Checked_PresentRefusedUntimed(audience, digest, complete, link_served_digest, presented_at_ms, now_ms)
    \/ (phase = "Open") /\ \E audience \in DecisionPartyValues : \E digest \in DecisionDigestValues : \E complete \in BOOLEAN : \E link_served_digest \in OptionDecisionDigestValues : \E presented_at_ms \in 0..2 : \E now_ms \in 0..2 : Checked_PresentRefusedWrongApproverAudience(audience, digest, complete, link_served_digest, presented_at_ms, now_ms)
    \/ (phase = "Open") /\ \E audience \in DecisionPartyValues : \E digest \in DecisionDigestValues : \E complete \in BOOLEAN : \E link_served_digest \in OptionDecisionDigestValues : \E presented_at_ms \in 0..2 : \E now_ms \in 0..2 : Checked_PresentToReviewer(audience, digest, complete, link_served_digest, presented_at_ms, now_ms)
    \/ (phase = "Open") /\ \E audience \in DecisionPartyValues : \E digest \in DecisionDigestValues : \E complete \in BOOLEAN : \E link_served_digest \in OptionDecisionDigestValues : \E presented_at_ms \in 0..2 : \E now_ms \in 0..2 : Checked_PresentRefusedWrongReviewerAudience(audience, digest, complete, link_served_digest, presented_at_ms, now_ms)
    \/ (phase = "Approved") /\ \E audience \in DecisionPartyValues : \E digest \in DecisionDigestValues : \E complete \in BOOLEAN : \E link_served_digest \in OptionDecisionDigestValues : \E presented_at_ms \in 0..2 : \E now_ms \in 0..2 : Checked_PresentRefusedNotOpenApproved(audience, digest, complete, link_served_digest, presented_at_ms, now_ms)
    \/ (phase = "Rejected") /\ \E audience \in DecisionPartyValues : \E digest \in DecisionDigestValues : \E complete \in BOOLEAN : \E link_served_digest \in OptionDecisionDigestValues : \E presented_at_ms \in 0..2 : \E now_ms \in 0..2 : Checked_PresentRefusedNotOpenRejected(audience, digest, complete, link_served_digest, presented_at_ms, now_ms)
    \/ (phase = "Expired") /\ \E audience \in DecisionPartyValues : \E digest \in DecisionDigestValues : \E complete \in BOOLEAN : \E link_served_digest \in OptionDecisionDigestValues : \E presented_at_ms \in 0..2 : \E now_ms \in 0..2 : Checked_PresentRefusedNotOpenExpired(audience, digest, complete, link_served_digest, presented_at_ms, now_ms)
    \/ (phase = "Withdrawn") /\ \E audience \in DecisionPartyValues : \E digest \in DecisionDigestValues : \E complete \in BOOLEAN : \E link_served_digest \in OptionDecisionDigestValues : \E presented_at_ms \in 0..2 : \E now_ms \in 0..2 : Checked_PresentRefusedNotOpenWithdrawn(audience, digest, complete, link_served_digest, presented_at_ms, now_ms)
    \/ (phase = "Executed") /\ \E audience \in DecisionPartyValues : \E digest \in DecisionDigestValues : \E complete \in BOOLEAN : \E link_served_digest \in OptionDecisionDigestValues : \E presented_at_ms \in 0..2 : \E now_ms \in 0..2 : Checked_PresentRefusedNotOpenExecuted(audience, digest, complete, link_served_digest, presented_at_ms, now_ms)
    \/ (phase = "ExecutionRefused") /\ \E audience \in DecisionPartyValues : \E digest \in DecisionDigestValues : \E complete \in BOOLEAN : \E link_served_digest \in OptionDecisionDigestValues : \E presented_at_ms \in 0..2 : \E now_ms \in 0..2 : Checked_PresentRefusedNotOpenExecutionRefused(audience, digest, complete, link_served_digest, presented_at_ms, now_ms)
    \/ (phase = "Open") /\ \E approve \in BOOLEAN : \E arg_approver_id \in DecisionPartyValues : \E decider \in DecisionPartyValues : \E digest \in DecisionDigestValues : \E arg_evidence_digest \in OptionStringValues : \E eligible \in BOOLEAN : \E carried_presentation_at_ms \in OptionU64Values : \E carried_audience \in InputSamples_Decide_carried_audience : \E carried_digest \in InputSamples_Decide_carried_digest : \E carried_complete \in InputSamples_Decide_carried_complete : \E carried_link_served_digest \in InputSamples_Decide_carried_link_served_digest : \E observed_at_ms \in 0..2 : \E now_ms \in 0..2 : Checked_DecideAtDeadline(approve, arg_approver_id, decider, digest, arg_evidence_digest, eligible, carried_presentation_at_ms, carried_audience, carried_digest, carried_complete, carried_link_served_digest, observed_at_ms, now_ms)
    \/ (phase = "Open") /\ \E approve \in BOOLEAN : \E arg_approver_id \in DecisionPartyValues : \E decider \in DecisionPartyValues : \E digest \in DecisionDigestValues : \E arg_evidence_digest \in OptionStringValues : \E eligible \in BOOLEAN : \E carried_presentation_at_ms \in OptionU64Values : \E carried_audience \in InputSamples_Decide_carried_audience : \E carried_digest \in InputSamples_Decide_carried_digest : \E carried_complete \in InputSamples_Decide_carried_complete : \E carried_link_served_digest \in InputSamples_Decide_carried_link_served_digest : \E observed_at_ms \in 0..2 : \E now_ms \in 0..2 : Checked_DecideRefusedReviewStage(approve, arg_approver_id, decider, digest, arg_evidence_digest, eligible, carried_presentation_at_ms, carried_audience, carried_digest, carried_complete, carried_link_served_digest, observed_at_ms, now_ms)
    \/ (phase = "Open") /\ \E approve \in BOOLEAN : \E arg_approver_id \in DecisionPartyValues : \E decider \in DecisionPartyValues : \E digest \in DecisionDigestValues : \E arg_evidence_digest \in OptionStringValues : \E eligible \in BOOLEAN : \E carried_presentation_at_ms \in OptionU64Values : \E carried_audience \in InputSamples_Decide_carried_audience : \E carried_digest \in InputSamples_Decide_carried_digest : \E carried_complete \in InputSamples_Decide_carried_complete : \E carried_link_served_digest \in InputSamples_Decide_carried_link_served_digest : \E observed_at_ms \in 0..2 : \E now_ms \in 0..2 : Checked_DecideRefusedEvidenceRequired(approve, arg_approver_id, decider, digest, arg_evidence_digest, eligible, carried_presentation_at_ms, carried_audience, carried_digest, carried_complete, carried_link_served_digest, observed_at_ms, now_ms)
    \/ (phase = "Open") /\ \E approve \in BOOLEAN : \E arg_approver_id \in DecisionPartyValues : \E decider \in DecisionPartyValues : \E digest \in DecisionDigestValues : \E arg_evidence_digest \in OptionStringValues : \E eligible \in BOOLEAN : \E carried_presentation_at_ms \in OptionU64Values : \E carried_audience \in InputSamples_Decide_carried_audience : \E carried_digest \in InputSamples_Decide_carried_digest : \E carried_complete \in InputSamples_Decide_carried_complete : \E carried_link_served_digest \in InputSamples_Decide_carried_link_served_digest : \E observed_at_ms \in 0..2 : \E now_ms \in 0..2 : Checked_DecideRefusedSubjectChanged(approve, arg_approver_id, decider, digest, arg_evidence_digest, eligible, carried_presentation_at_ms, carried_audience, carried_digest, carried_complete, carried_link_served_digest, observed_at_ms, now_ms)
    \/ (phase = "Open") /\ \E approve \in BOOLEAN : \E arg_approver_id \in DecisionPartyValues : \E decider \in DecisionPartyValues : \E digest \in DecisionDigestValues : \E arg_evidence_digest \in OptionStringValues : \E eligible \in BOOLEAN : \E carried_presentation_at_ms \in OptionU64Values : \E carried_audience \in InputSamples_Decide_carried_audience : \E carried_digest \in InputSamples_Decide_carried_digest : \E carried_complete \in InputSamples_Decide_carried_complete : \E carried_link_served_digest \in InputSamples_Decide_carried_link_served_digest : \E observed_at_ms \in 0..2 : \E now_ms \in 0..2 : Checked_DecideRefusedNotEligible(approve, arg_approver_id, decider, digest, arg_evidence_digest, eligible, carried_presentation_at_ms, carried_audience, carried_digest, carried_complete, carried_link_served_digest, observed_at_ms, now_ms)
    \/ (phase = "Open") /\ \E approve \in BOOLEAN : \E arg_approver_id \in DecisionPartyValues : \E decider \in DecisionPartyValues : \E digest \in DecisionDigestValues : \E arg_evidence_digest \in OptionStringValues : \E carried_presentation_at_ms \in OptionU64Values : \E carried_audience \in InputSamples_Decide_carried_audience : \E carried_digest \in InputSamples_Decide_carried_digest : \E carried_complete \in InputSamples_Decide_carried_complete : \E carried_link_served_digest \in InputSamples_Decide_carried_link_served_digest : \E observed_at_ms \in 0..2 : \E now_ms \in 0..2 : Checked_DecideRefusedSelfApproval(approve, arg_approver_id, decider, digest, arg_evidence_digest, TRUE, carried_presentation_at_ms, carried_audience, carried_digest, carried_complete, carried_link_served_digest, observed_at_ms, now_ms)
    \/ (phase = "Open") /\ \E approve \in BOOLEAN : \E arg_approver_id \in DecisionPartyValues : \E decider \in DecisionPartyValues : \E digest \in DecisionDigestValues : \E arg_evidence_digest \in OptionStringValues : \E carried_presentation_at_ms \in OptionU64Values : \E carried_audience \in InputSamples_Decide_carried_audience : \E carried_digest \in InputSamples_Decide_carried_digest : \E carried_complete \in InputSamples_Decide_carried_complete : \E carried_link_served_digest \in InputSamples_Decide_carried_link_served_digest : \E observed_at_ms \in 0..2 : \E now_ms \in 0..2 : Checked_DecideRefusedPresentationIncomplete(approve, arg_approver_id, decider, digest, arg_evidence_digest, TRUE, carried_presentation_at_ms, carried_audience, carried_digest, carried_complete, carried_link_served_digest, observed_at_ms, now_ms)
    \/ (phase = "Open") /\ \E approve \in BOOLEAN : \E arg_approver_id \in DecisionPartyValues : \E decider \in DecisionPartyValues : \E digest \in DecisionDigestValues : \E arg_evidence_digest \in OptionStringValues : \E carried_presentation_at_ms \in OptionU64Values : \E carried_audience \in InputSamples_Decide_carried_audience : \E carried_digest \in InputSamples_Decide_carried_digest : \E carried_complete \in InputSamples_Decide_carried_complete : \E carried_link_served_digest \in InputSamples_Decide_carried_link_served_digest : \E observed_at_ms \in 0..2 : \E now_ms \in 0..2 : Checked_DecideRefusedDecidedBeforePresentation(approve, arg_approver_id, decider, digest, arg_evidence_digest, TRUE, carried_presentation_at_ms, carried_audience, carried_digest, carried_complete, carried_link_served_digest, observed_at_ms, now_ms)
    \/ (phase = "Open") /\ \E arg_approver_id \in DecisionPartyValues : \E decider \in DecisionPartyValues : \E digest \in DecisionDigestValues : \E arg_evidence_digest \in OptionStringValues : \E carried_presentation_at_ms \in OptionU64Values : \E carried_audience \in InputSamples_Decide_carried_audience : \E carried_digest \in InputSamples_Decide_carried_digest : \E carried_complete \in InputSamples_Decide_carried_complete : \E carried_link_served_digest \in InputSamples_Decide_carried_link_served_digest : \E observed_at_ms \in 0..2 : \E now_ms \in 0..2 : Checked_DecideApproved(TRUE, arg_approver_id, decider, digest, arg_evidence_digest, TRUE, carried_presentation_at_ms, carried_audience, carried_digest, carried_complete, carried_link_served_digest, observed_at_ms, now_ms)
    \/ (phase = "Open") /\ \E arg_approver_id \in DecisionPartyValues : \E decider \in DecisionPartyValues : \E digest \in DecisionDigestValues : \E arg_evidence_digest \in OptionStringValues : \E carried_presentation_at_ms \in OptionU64Values : \E carried_audience \in InputSamples_Decide_carried_audience : \E carried_digest \in InputSamples_Decide_carried_digest : \E carried_complete \in InputSamples_Decide_carried_complete : \E carried_link_served_digest \in InputSamples_Decide_carried_link_served_digest : \E observed_at_ms \in 0..2 : \E now_ms \in 0..2 : Checked_DecideRejected(FALSE, arg_approver_id, decider, digest, arg_evidence_digest, TRUE, carried_presentation_at_ms, carried_audience, carried_digest, carried_complete, carried_link_served_digest, observed_at_ms, now_ms)
    \/ (phase = "Approved") /\ \E approve \in BOOLEAN : \E arg_approver_id \in DecisionPartyValues : \E decider \in DecisionPartyValues : \E digest \in DecisionDigestValues : \E arg_evidence_digest \in OptionStringValues : \E eligible \in BOOLEAN : \E carried_presentation_at_ms \in OptionU64Values : \E carried_audience \in InputSamples_Decide_carried_audience : \E carried_digest \in InputSamples_Decide_carried_digest : \E carried_complete \in InputSamples_Decide_carried_complete : \E carried_link_served_digest \in InputSamples_Decide_carried_link_served_digest : \E observed_at_ms \in 0..2 : \E now_ms \in 0..2 : Checked_DecideRefusedNotOpenApproved(approve, arg_approver_id, decider, digest, arg_evidence_digest, eligible, carried_presentation_at_ms, carried_audience, carried_digest, carried_complete, carried_link_served_digest, observed_at_ms, now_ms)
    \/ (phase = "Rejected") /\ \E approve \in BOOLEAN : \E arg_approver_id \in DecisionPartyValues : \E decider \in DecisionPartyValues : \E digest \in DecisionDigestValues : \E arg_evidence_digest \in OptionStringValues : \E eligible \in BOOLEAN : \E carried_presentation_at_ms \in OptionU64Values : \E carried_audience \in InputSamples_Decide_carried_audience : \E carried_digest \in InputSamples_Decide_carried_digest : \E carried_complete \in InputSamples_Decide_carried_complete : \E carried_link_served_digest \in InputSamples_Decide_carried_link_served_digest : \E observed_at_ms \in 0..2 : \E now_ms \in 0..2 : Checked_DecideRefusedNotOpenRejected(approve, arg_approver_id, decider, digest, arg_evidence_digest, eligible, carried_presentation_at_ms, carried_audience, carried_digest, carried_complete, carried_link_served_digest, observed_at_ms, now_ms)
    \/ (phase = "Expired") /\ \E approve \in BOOLEAN : \E arg_approver_id \in DecisionPartyValues : \E decider \in DecisionPartyValues : \E digest \in DecisionDigestValues : \E arg_evidence_digest \in OptionStringValues : \E eligible \in BOOLEAN : \E carried_presentation_at_ms \in OptionU64Values : \E carried_audience \in InputSamples_Decide_carried_audience : \E carried_digest \in InputSamples_Decide_carried_digest : \E carried_complete \in InputSamples_Decide_carried_complete : \E carried_link_served_digest \in InputSamples_Decide_carried_link_served_digest : \E observed_at_ms \in 0..2 : \E now_ms \in 0..2 : Checked_DecideRefusedNotOpenExpired(approve, arg_approver_id, decider, digest, arg_evidence_digest, eligible, carried_presentation_at_ms, carried_audience, carried_digest, carried_complete, carried_link_served_digest, observed_at_ms, now_ms)
    \/ (phase = "Withdrawn") /\ \E approve \in BOOLEAN : \E arg_approver_id \in DecisionPartyValues : \E decider \in DecisionPartyValues : \E digest \in DecisionDigestValues : \E arg_evidence_digest \in OptionStringValues : \E eligible \in BOOLEAN : \E carried_presentation_at_ms \in OptionU64Values : \E carried_audience \in InputSamples_Decide_carried_audience : \E carried_digest \in InputSamples_Decide_carried_digest : \E carried_complete \in InputSamples_Decide_carried_complete : \E carried_link_served_digest \in InputSamples_Decide_carried_link_served_digest : \E observed_at_ms \in 0..2 : \E now_ms \in 0..2 : Checked_DecideRefusedNotOpenWithdrawn(approve, arg_approver_id, decider, digest, arg_evidence_digest, eligible, carried_presentation_at_ms, carried_audience, carried_digest, carried_complete, carried_link_served_digest, observed_at_ms, now_ms)
    \/ (phase = "Executed") /\ \E approve \in BOOLEAN : \E arg_approver_id \in DecisionPartyValues : \E decider \in DecisionPartyValues : \E digest \in DecisionDigestValues : \E arg_evidence_digest \in OptionStringValues : \E eligible \in BOOLEAN : \E carried_presentation_at_ms \in OptionU64Values : \E carried_audience \in InputSamples_Decide_carried_audience : \E carried_digest \in InputSamples_Decide_carried_digest : \E carried_complete \in InputSamples_Decide_carried_complete : \E carried_link_served_digest \in InputSamples_Decide_carried_link_served_digest : \E observed_at_ms \in 0..2 : \E now_ms \in 0..2 : Checked_DecideRefusedNotOpenExecuted(approve, arg_approver_id, decider, digest, arg_evidence_digest, eligible, carried_presentation_at_ms, carried_audience, carried_digest, carried_complete, carried_link_served_digest, observed_at_ms, now_ms)
    \/ (phase = "ExecutionRefused") /\ \E approve \in BOOLEAN : \E arg_approver_id \in DecisionPartyValues : \E decider \in DecisionPartyValues : \E digest \in DecisionDigestValues : \E arg_evidence_digest \in OptionStringValues : \E eligible \in BOOLEAN : \E carried_presentation_at_ms \in OptionU64Values : \E carried_audience \in InputSamples_Decide_carried_audience : \E carried_digest \in InputSamples_Decide_carried_digest : \E carried_complete \in InputSamples_Decide_carried_complete : \E carried_link_served_digest \in InputSamples_Decide_carried_link_served_digest : \E observed_at_ms \in 0..2 : \E now_ms \in 0..2 : Checked_DecideRefusedNotOpenExecutionRefused(approve, arg_approver_id, decider, digest, arg_evidence_digest, eligible, carried_presentation_at_ms, carried_audience, carried_digest, carried_complete, carried_link_served_digest, observed_at_ms, now_ms)
    \/ (phase = "Open") /\ \E verdict \in DurableDecisionReviewVerdictValues : \E arg_reviewer \in DecisionPartyValues : \E digest \in DecisionDigestValues : \E arg_evidence_digest \in OptionStringValues : \E now_ms \in 0..2 : Checked_ReviewAtDeadline(verdict, arg_reviewer, digest, arg_evidence_digest, now_ms)
    \/ (phase = "Open") /\ \E verdict \in DurableDecisionReviewVerdictValues : \E arg_reviewer \in DecisionPartyValues : \E digest \in DecisionDigestValues : \E arg_evidence_digest \in OptionStringValues : \E now_ms \in 0..2 : Checked_ReviewRefusedHumanStage(verdict, arg_reviewer, digest, arg_evidence_digest, now_ms)
    \/ (phase = "Open") /\ \E verdict \in DurableDecisionReviewVerdictValues : \E arg_reviewer \in DecisionPartyValues : \E digest \in DecisionDigestValues : \E arg_evidence_digest \in OptionStringValues : \E now_ms \in 0..2 : Checked_ReviewRefusedWrongReviewer(verdict, arg_reviewer, digest, arg_evidence_digest, now_ms)
    \/ (phase = "Open") /\ \E verdict \in DurableDecisionReviewVerdictValues : \E arg_reviewer \in DecisionPartyValues : \E digest \in DecisionDigestValues : \E arg_evidence_digest \in OptionStringValues : \E now_ms \in 0..2 : Checked_ReviewRefusedEvidenceRequired(verdict, arg_reviewer, digest, arg_evidence_digest, now_ms)
    \/ (phase = "Open") /\ \E verdict \in DurableDecisionReviewVerdictValues : \E arg_reviewer \in DecisionPartyValues : \E digest \in DecisionDigestValues : \E arg_evidence_digest \in OptionStringValues : \E now_ms \in 0..2 : Checked_ReviewRefusedSubjectChanged(verdict, arg_reviewer, digest, arg_evidence_digest, now_ms)
    \/ (phase = "Open") /\ \E verdict \in DurableDecisionReviewVerdictValues : \E arg_reviewer \in DecisionPartyValues : \E digest \in DecisionDigestValues : \E arg_evidence_digest \in OptionStringValues : \E now_ms \in 0..2 : Checked_ReviewRefusedPresentationIncomplete(verdict, arg_reviewer, digest, arg_evidence_digest, now_ms)
    \/ (phase = "Open") /\ \E verdict \in DurableDecisionReviewVerdictValues : \E arg_reviewer \in DecisionPartyValues : \E digest \in DecisionDigestValues : \E arg_evidence_digest \in OptionStringValues : \E now_ms \in 0..2 : Checked_ReviewAllowed(verdict, arg_reviewer, digest, arg_evidence_digest, now_ms)
    \/ (phase = "Open") /\ \E verdict \in DurableDecisionReviewVerdictValues : \E arg_reviewer \in DecisionPartyValues : \E digest \in DecisionDigestValues : \E arg_evidence_digest \in OptionStringValues : \E now_ms \in 0..2 : Checked_ReviewDenied(verdict, arg_reviewer, digest, arg_evidence_digest, now_ms)
    \/ (phase = "Open") /\ \E verdict \in DurableDecisionReviewVerdictValues : \E arg_reviewer \in DecisionPartyValues : \E digest \in DecisionDigestValues : \E arg_evidence_digest \in OptionStringValues : \E now_ms \in 0..2 : Checked_ReviewEscalated(verdict, arg_reviewer, digest, arg_evidence_digest, now_ms)
    \/ (phase = "Approved") /\ \E verdict \in DurableDecisionReviewVerdictValues : \E arg_reviewer \in DecisionPartyValues : \E digest \in DecisionDigestValues : \E arg_evidence_digest \in OptionStringValues : \E now_ms \in 0..2 : Checked_ReviewRefusedNotOpenApproved(verdict, arg_reviewer, digest, arg_evidence_digest, now_ms)
    \/ (phase = "Rejected") /\ \E verdict \in DurableDecisionReviewVerdictValues : \E arg_reviewer \in DecisionPartyValues : \E digest \in DecisionDigestValues : \E arg_evidence_digest \in OptionStringValues : \E now_ms \in 0..2 : Checked_ReviewRefusedNotOpenRejected(verdict, arg_reviewer, digest, arg_evidence_digest, now_ms)
    \/ (phase = "Expired") /\ \E verdict \in DurableDecisionReviewVerdictValues : \E arg_reviewer \in DecisionPartyValues : \E digest \in DecisionDigestValues : \E arg_evidence_digest \in OptionStringValues : \E now_ms \in 0..2 : Checked_ReviewRefusedNotOpenExpired(verdict, arg_reviewer, digest, arg_evidence_digest, now_ms)
    \/ (phase = "Withdrawn") /\ \E verdict \in DurableDecisionReviewVerdictValues : \E arg_reviewer \in DecisionPartyValues : \E digest \in DecisionDigestValues : \E arg_evidence_digest \in OptionStringValues : \E now_ms \in 0..2 : Checked_ReviewRefusedNotOpenWithdrawn(verdict, arg_reviewer, digest, arg_evidence_digest, now_ms)
    \/ (phase = "Executed") /\ \E verdict \in DurableDecisionReviewVerdictValues : \E arg_reviewer \in DecisionPartyValues : \E digest \in DecisionDigestValues : \E arg_evidence_digest \in OptionStringValues : \E now_ms \in 0..2 : Checked_ReviewRefusedNotOpenExecuted(verdict, arg_reviewer, digest, arg_evidence_digest, now_ms)
    \/ (phase = "ExecutionRefused") /\ \E verdict \in DurableDecisionReviewVerdictValues : \E arg_reviewer \in DecisionPartyValues : \E digest \in DecisionDigestValues : \E arg_evidence_digest \in OptionStringValues : \E now_ms \in 0..2 : Checked_ReviewRefusedNotOpenExecutionRefused(verdict, arg_reviewer, digest, arg_evidence_digest, now_ms)
    \/ (phase = "Open") /\ \E withdrawer \in DecisionPartyValues : \E by_host \in BOOLEAN : \E now_ms \in 0..2 : Checked_WithdrawAtDeadline(withdrawer, by_host, now_ms)
    \/ (phase = "Open") /\ \E withdrawer \in DecisionPartyValues : \E now_ms \in 0..2 : Checked_WithdrawByHost(withdrawer, TRUE, now_ms)
    \/ (phase = "Open") /\ \E withdrawer \in DecisionPartyValues : \E now_ms \in 0..2 : Checked_WithdrawByRequester(withdrawer, FALSE, now_ms)
    \/ (phase = "Open") /\ \E withdrawer \in DecisionPartyValues : \E now_ms \in 0..2 : Checked_WithdrawRefusedNotRequester(withdrawer, FALSE, now_ms)
    \/ (phase = "Approved") /\ \E withdrawer \in DecisionPartyValues : \E by_host \in BOOLEAN : \E now_ms \in 0..2 : Checked_WithdrawRefusedNotOpenApproved(withdrawer, by_host, now_ms)
    \/ (phase = "Rejected") /\ \E withdrawer \in DecisionPartyValues : \E by_host \in BOOLEAN : \E now_ms \in 0..2 : Checked_WithdrawRefusedNotOpenRejected(withdrawer, by_host, now_ms)
    \/ (phase = "Expired") /\ \E withdrawer \in DecisionPartyValues : \E by_host \in BOOLEAN : \E now_ms \in 0..2 : Checked_WithdrawRefusedNotOpenExpired(withdrawer, by_host, now_ms)
    \/ (phase = "Withdrawn") /\ \E withdrawer \in DecisionPartyValues : \E by_host \in BOOLEAN : \E now_ms \in 0..2 : Checked_WithdrawRefusedNotOpenWithdrawn(withdrawer, by_host, now_ms)
    \/ (phase = "Executed") /\ \E withdrawer \in DecisionPartyValues : \E by_host \in BOOLEAN : \E now_ms \in 0..2 : Checked_WithdrawRefusedNotOpenExecuted(withdrawer, by_host, now_ms)
    \/ (phase = "ExecutionRefused") /\ \E withdrawer \in DecisionPartyValues : \E by_host \in BOOLEAN : \E now_ms \in 0..2 : Checked_WithdrawRefusedNotOpenExecutionRefused(withdrawer, by_host, now_ms)
    \/ (phase = "Open") /\ \E now_ms \in 0..2 : Checked_ExpireOpenDue(now_ms)
    \/ (phase = "Open") /\ \E now_ms \in 0..2 : Checked_ExpireOpenNotDue(now_ms)
    \/ (phase = "Approved") /\ \E now_ms \in 0..2 : Checked_ExpireApprovedDue(now_ms)
    \/ (phase = "Approved") /\ \E now_ms \in 0..2 : Checked_ExpireApprovedSettlementOwed(now_ms)
    \/ (phase = "Approved") /\ \E now_ms \in 0..2 : Checked_ExpireApprovedNotDue(now_ms)
    \/ (phase = "Rejected") /\ \E now_ms \in 0..2 : Checked_ExpireSettledRejected(now_ms)
    \/ (phase = "Expired") /\ \E now_ms \in 0..2 : Checked_ExpireSettledExpired(now_ms)
    \/ (phase = "Withdrawn") /\ \E now_ms \in 0..2 : Checked_ExpireSettledWithdrawn(now_ms)
    \/ (phase = "Executed") /\ \E now_ms \in 0..2 : Checked_ExpireSettledExecuted(now_ms)
    \/ (phase = "ExecutionRefused") /\ \E now_ms \in 0..2 : Checked_ExpireSettledExecutionRefused(now_ms)
    \/ Checked_PlanInspectReceipt
    \/ Checked_PlanSeekAuthorization
    \/ Checked_PlanDeliverNoticeRejected
    \/ Checked_PlanDeliverNoticeExpired
    \/ Checked_PlanDeliverNoticeWithdrawn
    \/ Checked_PlanDeliverNoticeExecuted
    \/ Checked_PlanDeliverNoticeExecutionRefused
    \/ Checked_PlanIdleOpen
    \/ Checked_PlanIdleRejected
    \/ Checked_PlanIdleExpired
    \/ Checked_PlanIdleWithdrawn
    \/ Checked_PlanIdleExecuted
    \/ Checked_PlanIdleExecutionRefused
    \/ (phase = "Approved") /\ \E arg_operation_id \in StringValues : \E arg_request_digest \in DecisionDigestValues : \E now_ms \in 0..2 : Checked_AuthorizeExecution(arg_operation_id, arg_request_digest, TRUE, now_ms)
    \/ (phase = "Approved") /\ \E arg_operation_id \in StringValues : \E arg_request_digest \in DecisionDigestValues : \E approver_current \in BOOLEAN : \E now_ms \in 0..2 : Checked_AuthorizeExecutionAtDeadline(arg_operation_id, arg_request_digest, approver_current, now_ms)
    \/ (phase = "Approved") /\ \E arg_operation_id \in StringValues : \E arg_request_digest \in DecisionDigestValues : \E approver_current \in BOOLEAN : \E now_ms \in 0..2 : Checked_AuthorizeExecutionRefusedSettlementOwed(arg_operation_id, arg_request_digest, approver_current, now_ms)
    \/ (phase = "Approved") /\ \E arg_operation_id \in StringValues : \E arg_request_digest \in DecisionDigestValues : \E approver_current \in BOOLEAN : \E now_ms \in 0..2 : Checked_AuthorizeExecutionRefusedBinding(arg_operation_id, arg_request_digest, approver_current, now_ms)
    \/ (phase = "Open") /\ \E arg_operation_id \in StringValues : \E arg_request_digest \in DecisionDigestValues : \E approver_current \in BOOLEAN : \E now_ms \in 0..2 : Checked_AuthorizeExecutionRefusedNotApprovedOpen(arg_operation_id, arg_request_digest, approver_current, now_ms)
    \/ (phase = "Rejected") /\ \E arg_operation_id \in StringValues : \E arg_request_digest \in DecisionDigestValues : \E approver_current \in BOOLEAN : \E now_ms \in 0..2 : Checked_AuthorizeExecutionRefusedNotApprovedRejected(arg_operation_id, arg_request_digest, approver_current, now_ms)
    \/ (phase = "Expired") /\ \E arg_operation_id \in StringValues : \E arg_request_digest \in DecisionDigestValues : \E approver_current \in BOOLEAN : \E now_ms \in 0..2 : Checked_AuthorizeExecutionRefusedNotApprovedExpired(arg_operation_id, arg_request_digest, approver_current, now_ms)
    \/ (phase = "Withdrawn") /\ \E arg_operation_id \in StringValues : \E arg_request_digest \in DecisionDigestValues : \E approver_current \in BOOLEAN : \E now_ms \in 0..2 : Checked_AuthorizeExecutionRefusedNotApprovedWithdrawn(arg_operation_id, arg_request_digest, approver_current, now_ms)
    \/ (phase = "Executed") /\ \E arg_operation_id \in StringValues : \E arg_request_digest \in DecisionDigestValues : \E approver_current \in BOOLEAN : \E now_ms \in 0..2 : Checked_AuthorizeExecutionRefusedNotApprovedExecuted(arg_operation_id, arg_request_digest, approver_current, now_ms)
    \/ (phase = "ExecutionRefused") /\ \E arg_operation_id \in StringValues : \E arg_request_digest \in DecisionDigestValues : \E approver_current \in BOOLEAN : \E now_ms \in 0..2 : Checked_AuthorizeExecutionRefusedNotApprovedExecutionRefused(arg_operation_id, arg_request_digest, approver_current, now_ms)
    \/ (phase = "Approved") /\ \E observation \in DurableDecisionObservationValues : \E arg_operation_id \in StringValues : \E arg_request_digest \in DecisionDigestValues : \E now_ms \in 0..2 : Checked_AwaitExecutionReceipt(observation, arg_operation_id, arg_request_digest, now_ms)
    \/ (phase = "Approved") /\ \E observation \in DurableDecisionObservationValues : \E arg_operation_id \in StringValues : \E arg_request_digest \in DecisionDigestValues : \E now_ms \in 0..2 : Checked_ObservationRefusedNotAuthorized(observation, arg_operation_id, arg_request_digest, now_ms)
    \/ (phase = "Open") /\ \E observation \in DurableDecisionObservationValues : \E arg_operation_id \in StringValues : \E arg_request_digest \in DecisionDigestValues : \E now_ms \in 0..2 : Checked_ObservationRefusedNotApprovedOpen(observation, arg_operation_id, arg_request_digest, now_ms)
    \/ (phase = "Rejected") /\ \E observation \in DurableDecisionObservationValues : \E arg_operation_id \in StringValues : \E arg_request_digest \in DecisionDigestValues : \E now_ms \in 0..2 : Checked_ObservationRefusedNotApprovedRejected(observation, arg_operation_id, arg_request_digest, now_ms)
    \/ (phase = "Expired") /\ \E observation \in DurableDecisionObservationValues : \E arg_operation_id \in StringValues : \E arg_request_digest \in DecisionDigestValues : \E now_ms \in 0..2 : Checked_ObservationRefusedNotApprovedExpired(observation, arg_operation_id, arg_request_digest, now_ms)
    \/ (phase = "Withdrawn") /\ \E observation \in DurableDecisionObservationValues : \E arg_operation_id \in StringValues : \E arg_request_digest \in DecisionDigestValues : \E now_ms \in 0..2 : Checked_ObservationRefusedNotApprovedWithdrawn(observation, arg_operation_id, arg_request_digest, now_ms)
    \/ (phase = "Executed") /\ \E observation \in DurableDecisionObservationValues : \E arg_operation_id \in StringValues : \E arg_request_digest \in DecisionDigestValues : \E now_ms \in 0..2 : Checked_ObservationRefusedNotApprovedExecuted(observation, arg_operation_id, arg_request_digest, now_ms)
    \/ (phase = "ExecutionRefused") /\ \E observation \in DurableDecisionObservationValues : \E arg_operation_id \in StringValues : \E arg_request_digest \in DecisionDigestValues : \E now_ms \in 0..2 : Checked_ObservationRefusedNotApprovedExecutionRefused(observation, arg_operation_id, arg_request_digest, now_ms)
    \/ (phase = "Approved") /\ \E observation \in DurableDecisionObservationValues : \E arg_operation_id \in StringValues : \E arg_request_digest \in DecisionDigestValues : \E now_ms \in 0..2 : Checked_ExecutionObservationMismatch(observation, arg_operation_id, arg_request_digest, now_ms)
    \/ (phase = "Approved") /\ \E observation \in DurableDecisionObservationValues : \E arg_operation_id \in StringValues : \E arg_request_digest \in DecisionDigestValues : \E now_ms \in 0..2 : Checked_ReleaseExecution(observation, arg_operation_id, arg_request_digest, now_ms)
    \/ (phase = "Approved") /\ \E observation \in DurableDecisionObservationValues : \E arg_operation_id \in StringValues : \E arg_request_digest \in DecisionDigestValues : \E now_ms \in 0..2 : Checked_ReleaseExecutionAtDeadline(observation, arg_operation_id, arg_request_digest, now_ms)
    \/ (phase = "Approved") /\ \E observation \in DurableDecisionObservationValues : \E arg_operation_id \in StringValues : \E arg_request_digest \in DecisionDigestValues : \E now_ms \in 0..2 : Checked_ReleaseExecutionRefusedNotAuthorized(observation, arg_operation_id, arg_request_digest, now_ms)
    \/ (phase = "Open") /\ \E observation \in DurableDecisionObservationValues : \E arg_operation_id \in StringValues : \E arg_request_digest \in DecisionDigestValues : \E now_ms \in 0..2 : Checked_ReleaseExecutionRefusedNotApprovedOpen(observation, arg_operation_id, arg_request_digest, now_ms)
    \/ (phase = "Rejected") /\ \E observation \in DurableDecisionObservationValues : \E arg_operation_id \in StringValues : \E arg_request_digest \in DecisionDigestValues : \E now_ms \in 0..2 : Checked_ReleaseExecutionRefusedNotApprovedRejected(observation, arg_operation_id, arg_request_digest, now_ms)
    \/ (phase = "Expired") /\ \E observation \in DurableDecisionObservationValues : \E arg_operation_id \in StringValues : \E arg_request_digest \in DecisionDigestValues : \E now_ms \in 0..2 : Checked_ReleaseExecutionRefusedNotApprovedExpired(observation, arg_operation_id, arg_request_digest, now_ms)
    \/ (phase = "Withdrawn") /\ \E observation \in DurableDecisionObservationValues : \E arg_operation_id \in StringValues : \E arg_request_digest \in DecisionDigestValues : \E now_ms \in 0..2 : Checked_ReleaseExecutionRefusedNotApprovedWithdrawn(observation, arg_operation_id, arg_request_digest, now_ms)
    \/ (phase = "Executed") /\ \E observation \in DurableDecisionObservationValues : \E arg_operation_id \in StringValues : \E arg_request_digest \in DecisionDigestValues : \E now_ms \in 0..2 : Checked_ReleaseExecutionRefusedNotApprovedExecuted(observation, arg_operation_id, arg_request_digest, now_ms)
    \/ (phase = "ExecutionRefused") /\ \E observation \in DurableDecisionObservationValues : \E arg_operation_id \in StringValues : \E arg_request_digest \in DecisionDigestValues : \E now_ms \in 0..2 : Checked_ReleaseExecutionRefusedNotApprovedExecutionRefused(observation, arg_operation_id, arg_request_digest, now_ms)
    \/ (phase = "Approved") /\ \E observation \in DurableDecisionObservationValues : \E arg_operation_id \in StringValues : \E arg_request_digest \in DecisionDigestValues : \E now_ms \in 0..2 : Checked_RecordExecuted(observation, arg_operation_id, arg_request_digest, now_ms)
    \/ (phase = "Approved") /\ \E observation \in DurableDecisionObservationValues : \E arg_operation_id \in StringValues : \E arg_request_digest \in DecisionDigestValues : \E now_ms \in 0..2 : Checked_RecordExecutedRefusedNotAuthorized(observation, arg_operation_id, arg_request_digest, now_ms)
    \/ (phase = "Approved") /\ \E observation \in DurableDecisionObservationValues : \E arg_operation_id \in StringValues : \E arg_request_digest \in DecisionDigestValues : \E now_ms \in 0..2 : Checked_RecordExecutedRefusedBinding(observation, arg_operation_id, arg_request_digest, now_ms)
    \/ (phase = "Executed") /\ \E observation \in DurableDecisionObservationValues : \E arg_operation_id \in StringValues : \E arg_request_digest \in DecisionDigestValues : \E now_ms \in 0..2 : Checked_RecordExecutedReplayed(observation, arg_operation_id, arg_request_digest, now_ms)
    \/ (phase = "Executed") /\ \E observation \in DurableDecisionObservationValues : \E arg_operation_id \in StringValues : \E arg_request_digest \in DecisionDigestValues : \E now_ms \in 0..2 : Checked_RecordExecutedReplayRefusedBinding(observation, arg_operation_id, arg_request_digest, now_ms)
    \/ (phase = "Open") /\ \E observation \in DurableDecisionObservationValues : \E arg_operation_id \in StringValues : \E arg_request_digest \in DecisionDigestValues : \E now_ms \in 0..2 : Checked_RecordExecutedRefusedNotApprovedOpen(observation, arg_operation_id, arg_request_digest, now_ms)
    \/ (phase = "Rejected") /\ \E observation \in DurableDecisionObservationValues : \E arg_operation_id \in StringValues : \E arg_request_digest \in DecisionDigestValues : \E now_ms \in 0..2 : Checked_RecordExecutedRefusedNotApprovedRejected(observation, arg_operation_id, arg_request_digest, now_ms)
    \/ (phase = "Expired") /\ \E observation \in DurableDecisionObservationValues : \E arg_operation_id \in StringValues : \E arg_request_digest \in DecisionDigestValues : \E now_ms \in 0..2 : Checked_RecordExecutedRefusedNotApprovedExpired(observation, arg_operation_id, arg_request_digest, now_ms)
    \/ (phase = "Withdrawn") /\ \E observation \in DurableDecisionObservationValues : \E arg_operation_id \in StringValues : \E arg_request_digest \in DecisionDigestValues : \E now_ms \in 0..2 : Checked_RecordExecutedRefusedNotApprovedWithdrawn(observation, arg_operation_id, arg_request_digest, now_ms)
    \/ (phase = "ExecutionRefused") /\ \E observation \in DurableDecisionObservationValues : \E arg_operation_id \in StringValues : \E arg_request_digest \in DecisionDigestValues : \E now_ms \in 0..2 : Checked_RecordExecutedRefusedNotApprovedExecutionRefused(observation, arg_operation_id, arg_request_digest, now_ms)
    \/ (phase = "Approved") /\ \E observation \in DurableDecisionObservationValues : \E arg_operation_id \in StringValues : \E arg_request_digest \in DecisionDigestValues : \E now_ms \in 0..2 : Checked_CloseRefused(observation, arg_operation_id, arg_request_digest, now_ms)
    \/ (phase = "Approved") /\ \E observation \in DurableDecisionObservationValues : \E arg_operation_id \in StringValues : \E arg_request_digest \in DecisionDigestValues : \E now_ms \in 0..2 : Checked_CloseRefusedWithPermit(observation, arg_operation_id, arg_request_digest, now_ms)
    \/ (phase = "Approved") /\ \E observation \in DurableDecisionObservationValues : \E arg_operation_id \in StringValues : \E arg_request_digest \in DecisionDigestValues : \E now_ms \in 0..2 : Checked_CloseRefusedAtDeadline(observation, arg_operation_id, arg_request_digest, now_ms)
    \/ (phase = "Open") /\ \E observation \in DurableDecisionObservationValues : \E arg_operation_id \in StringValues : \E arg_request_digest \in DecisionDigestValues : \E now_ms \in 0..2 : Checked_CloseRefusedNotApprovedOpen(observation, arg_operation_id, arg_request_digest, now_ms)
    \/ (phase = "Rejected") /\ \E observation \in DurableDecisionObservationValues : \E arg_operation_id \in StringValues : \E arg_request_digest \in DecisionDigestValues : \E now_ms \in 0..2 : Checked_CloseRefusedNotApprovedRejected(observation, arg_operation_id, arg_request_digest, now_ms)
    \/ (phase = "Expired") /\ \E observation \in DurableDecisionObservationValues : \E arg_operation_id \in StringValues : \E arg_request_digest \in DecisionDigestValues : \E now_ms \in 0..2 : Checked_CloseRefusedNotApprovedExpired(observation, arg_operation_id, arg_request_digest, now_ms)
    \/ (phase = "Withdrawn") /\ \E observation \in DurableDecisionObservationValues : \E arg_operation_id \in StringValues : \E arg_request_digest \in DecisionDigestValues : \E now_ms \in 0..2 : Checked_CloseRefusedNotApprovedWithdrawn(observation, arg_operation_id, arg_request_digest, now_ms)
    \/ (phase = "Executed") /\ \E observation \in DurableDecisionObservationValues : \E arg_operation_id \in StringValues : \E arg_request_digest \in DecisionDigestValues : \E now_ms \in 0..2 : Checked_CloseRefusedNotApprovedExecuted(observation, arg_operation_id, arg_request_digest, now_ms)
    \/ (phase = "ExecutionRefused") /\ \E observation \in DurableDecisionObservationValues : \E arg_operation_id \in StringValues : \E arg_request_digest \in DecisionDigestValues : \E now_ms \in 0..2 : Checked_CloseRefusedNotApprovedExecutionRefused(observation, arg_operation_id, arg_request_digest, now_ms)
    \/ Checked_SettleNoticeDeliveredRejected(TRUE)
    \/ Checked_SettleNoticeDeliveredExpired(TRUE)
    \/ Checked_SettleNoticeDeliveredWithdrawn(TRUE)
    \/ Checked_SettleNoticeDeliveredExecuted(TRUE)
    \/ Checked_SettleNoticeDeliveredExecutionRefused(TRUE)
    \/ Checked_SettleNoticeFailedRejected(FALSE)
    \/ Checked_SettleNoticeFailedExpired(FALSE)
    \/ Checked_SettleNoticeFailedWithdrawn(FALSE)
    \/ Checked_SettleNoticeFailedExecuted(FALSE)
    \/ Checked_SettleNoticeFailedExecutionRefused(FALSE)
    \/ (phase = "Rejected") /\ \E delivered \in BOOLEAN : Checked_SettleNoticeReplayedRejected(delivered)
    \/ (phase = "Expired") /\ \E delivered \in BOOLEAN : Checked_SettleNoticeReplayedExpired(delivered)
    \/ (phase = "Withdrawn") /\ \E delivered \in BOOLEAN : Checked_SettleNoticeReplayedWithdrawn(delivered)
    \/ (phase = "Executed") /\ \E delivered \in BOOLEAN : Checked_SettleNoticeReplayedExecuted(delivered)
    \/ (phase = "ExecutionRefused") /\ \E delivered \in BOOLEAN : Checked_SettleNoticeReplayedExecutionRefused(delivered)
    \/ (phase = "Rejected") /\ \E delivered \in BOOLEAN : Checked_SettleNoticeRefusedRejected(delivered)
    \/ (phase = "Expired") /\ \E delivered \in BOOLEAN : Checked_SettleNoticeRefusedExpired(delivered)
    \/ (phase = "Withdrawn") /\ \E delivered \in BOOLEAN : Checked_SettleNoticeRefusedWithdrawn(delivered)
    \/ (phase = "Executed") /\ \E delivered \in BOOLEAN : Checked_SettleNoticeRefusedExecuted(delivered)
    \/ (phase = "ExecutionRefused") /\ \E delivered \in BOOLEAN : Checked_SettleNoticeRefusedExecutionRefused(delivered)
    \/ (phase = "Open") /\ \E delivered \in BOOLEAN : Checked_SettleNoticeRefusedNotEndedOpen(delivered)
    \/ (phase = "Approved") /\ \E delivered \in BOOLEAN : Checked_SettleNoticeRefusedNotEndedApproved(delivered)
    \/ (phase = "Approved") /\ \E arg_operation_id \in StringValues : \E arg_request_digest \in DecisionDigestValues : \E now_ms \in 0..2 : Checked_AuthorizeExecutionRefusedApproverRevoked(arg_operation_id, arg_request_digest, FALSE, now_ms)
    \/ (phase = "Approved") /\ \E arg_operation_id \in StringValues : \E arg_request_digest \in DecisionDigestValues : \E now_ms \in 0..2 : Checked_AuthorizeExecutionRefusedRevokedSettlementOwed(arg_operation_id, arg_request_digest, FALSE, now_ms)
    \/ Checked_OweCleanup
    \/ Checked_OweCleanupReplayed
    \/ Checked_OweCleanupRefusedNotAuthorized
    \/ Checked_OweCleanupRefusedNotApprovedOpen
    \/ Checked_OweCleanupRefusedNotApprovedRejected
    \/ Checked_OweCleanupRefusedNotApprovedExpired
    \/ Checked_OweCleanupRefusedNotApprovedWithdrawn
    \/ Checked_OweCleanupRefusedNotApprovedExecuted
    \/ Checked_OweCleanupRefusedNotApprovedExecutionRefused
    \/ Checked_SettleCleanupExecuted
    \/ Checked_SettleCleanupExecutionRefused
    \/ Checked_SettleCleanupExpired
    \/ Checked_SettleCleanupRefusedNotOwedRejected
    \/ Checked_SettleCleanupRefusedNotOwedExpired
    \/ Checked_SettleCleanupRefusedNotOwedWithdrawn
    \/ Checked_SettleCleanupRefusedNotOwedExecuted
    \/ Checked_SettleCleanupRefusedNotOwedExecutionRefused
    \/ Checked_SettleCleanupRefusedNotEndedOpen
    \/ Checked_SettleCleanupRefusedNotEndedApproved
    \/ (phase = "Executed") /\ \E digest \in DecisionDigestValues : Checked_SettleReply(digest)
    \/ (phase = "Executed") /\ \E digest \in DecisionDigestValues : Checked_SettleReplyReplayed(digest)
    \/ (phase = "Executed") /\ \E digest \in DecisionDigestValues : Checked_SettleReplyRefusedOther(digest)
    \/ (phase = "Open") /\ \E digest \in DecisionDigestValues : Checked_SettleReplyRefusedNotExecutedOpen(digest)
    \/ (phase = "Approved") /\ \E digest \in DecisionDigestValues : Checked_SettleReplyRefusedNotExecutedApproved(digest)
    \/ (phase = "Rejected") /\ \E digest \in DecisionDigestValues : Checked_SettleReplyRefusedNotExecutedRejected(digest)
    \/ (phase = "Expired") /\ \E digest \in DecisionDigestValues : Checked_SettleReplyRefusedNotExecutedExpired(digest)
    \/ (phase = "Withdrawn") /\ \E digest \in DecisionDigestValues : Checked_SettleReplyRefusedNotExecutedWithdrawn(digest)
    \/ (phase = "ExecutionRefused") /\ \E digest \in DecisionDigestValues : Checked_SettleReplyRefusedNotExecutedExecutionRefused(digest)
    \/ ExclusivityTerminalStutter

\* Every explored input is checked against its sibling guards.
NoAmbiguousTransition == ~ambiguous_transition

ExclusivitySpec == ExclusivityInit /\ [][ExclusivityNext]_exclusivity_vars
THEOREM ExclusivitySpec => []NoAmbiguousTransition
=============================================================================
