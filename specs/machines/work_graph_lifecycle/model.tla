---- MODULE model ----
EXTENDS TLC, Naturals, Sequences, FiniteSets

\* Generated semantic machine model for WorkGraphLifecycleMachine.

CONSTANTS BooleanValues, CancelledChildJoinPolicyValues, ChildJoinDispositionValues, FailedChildJoinPolicyValues, NatValues, SetOfWorkDependencyPathKeyValues, SetOfWorkEdgeKeyValues, SetOfWorkItemKeyValues, SetOfWorkOwnerKeyValues, WorkAdmissionDigestRefValues, WorkAdmissionKeyRefValues, WorkAudienceRefValues, WorkCloseStatusAdmissionKindValues, WorkCompletionPolicyMutationAdmissionKindValues, WorkCompletionPolicyValues, WorkConfirmationAdmissionKindValues, WorkConfirmationEvidenceObservationValues, WorkCreateCompletionPolicyAdmissionKindValues, WorkCreateStatusAdmissionKindValues, WorkDependencyPathKeyValues, WorkEdgeKeyValues, WorkEdgeKindValues, WorkEvidenceKindValues, WorkGraphErrorKindValues, WorkGraphPublicErrorClassValues, WorkItemKeyValues, WorkLifecycleStateValues, WorkOwnerKeyValues, WorkOwnerKindValues, WorkPolicyEscalationAdmissionKindValues, WorkPublicConfirmationAdmissionKindValues

None == [tag |-> "none", value |-> "none"]
Some(v) == [tag |-> "some", value |-> v]

SetOfWorkDependencyPathKeyValuesCi == {{}}
SetOfWorkEdgeKeyValuesCi == {{}}
SetOfWorkOwnerKeyValuesCi == {{}}
WorkDependencyPathKeyValuesCi == {}
WorkEdgeKeyValuesCi == {}
WorkOwnerKeyValuesCi == {}

SetOfWorkDependencyPathKeyValuesDeep == {{}, {[kind |-> "Blocks", from_item_key |-> "workitemkey_1", to_item_key |-> "workitemkey_1"]}, {[kind |-> "Blocks", from_item_key |-> "workitemkey_1", to_item_key |-> "workitemkey_1"], [kind |-> "Parent", from_item_key |-> "workitemkey_2", to_item_key |-> "workitemkey_2"]}}
SetOfWorkEdgeKeyValuesDeep == {{}, {[kind |-> "Blocks", from_item_key |-> "workitemkey_1", to_item_key |-> "workitemkey_1"]}, {[kind |-> "Blocks", from_item_key |-> "workitemkey_1", to_item_key |-> "workitemkey_1"], [kind |-> "Parent", from_item_key |-> "workitemkey_2", to_item_key |-> "workitemkey_2"]}}
SetOfWorkOwnerKeyValuesDeep == {{}, {[kind |-> "Principal", id |-> "alpha"]}, {[kind |-> "Principal", id |-> "alpha"], [kind |-> "Agent", id |-> "beta"]}}
WorkDependencyPathKeyValuesDeep == {[kind |-> "Blocks", from_item_key |-> "workitemkey_1", to_item_key |-> "workitemkey_1"], [kind |-> "Parent", from_item_key |-> "workitemkey_2", to_item_key |-> "workitemkey_2"]}
WorkEdgeKeyValuesDeep == {[kind |-> "Blocks", from_item_key |-> "workitemkey_1", to_item_key |-> "workitemkey_1"], [kind |-> "Parent", from_item_key |-> "workitemkey_2", to_item_key |-> "workitemkey_2"]}
WorkOwnerKeyValuesDeep == {[kind |-> "Principal", id |-> "alpha"], [kind |-> "Agent", id |-> "beta"]}

OptionU64Values == {None} \cup {Some(x) : x \in NatValues}
OptionWorkAdmissionDigestRefValues == {None} \cup {Some(x) : x \in WorkAdmissionDigestRefValues}
OptionWorkAdmissionKeyRefValues == {None} \cup {Some(x) : x \in WorkAdmissionKeyRefValues}
OptionWorkAudienceRefValues == {None} \cup {Some(x) : x \in WorkAudienceRefValues}
OptionWorkOwnerKeyValues == {None} \cup {Some(x) : x \in WorkOwnerKeyValues}
OptionWorkOwnerKindValues == {None} \cup {Some(x) : x \in WorkOwnerKindValues}

MapLookup(map, key) == IF key \in DOMAIN map THEN map[key] ELSE None
MapSet(map, key, value) == [x \in DOMAIN map \cup {key} |-> IF x = key THEN value ELSE map[x]]
MapIncrement(map, key, amount) == [x \in DOMAIN map \cup {key} |-> IF x = key THEN (IF key \in DOMAIN map THEN map[key] ELSE 0) + amount ELSE map[x]]
MapDecrement(map, key, amount) == [x \in DOMAIN map \cup {key} |-> IF x = key THEN (IF key \in DOMAIN map THEN map[key] ELSE 0) - amount ELSE map[x]]
MapRemove(map, key) == [x \in DOMAIN map \ {key} |-> map[x]]
StartsWith(seq, prefix) == /\ Len(prefix) <= Len(seq) /\ SubSeq(seq, 1, Len(prefix)) = prefix
SeqElements(seq) == {seq[i] : i \in 1..Len(seq)}
Count(seq, value) == Cardinality({i \in DOMAIN seq : seq[i] = value})
RECURSIVE SeqRemove(_, _)
SeqRemove(seq, value) == IF Len(seq) = 0 THEN <<>> ELSE IF Head(seq) = value THEN SeqRemove(Tail(seq), value) ELSE <<Head(seq)>> \o SeqRemove(Tail(seq), value)
RECURSIVE SeqRemoveAll(_, _)
SeqRemoveAll(seq, values) == IF Len(values) = 0 THEN seq ELSE SeqRemoveAll(SeqRemove(seq, Head(values)), Tail(values))

VARIABLES phase, model_step_count, revision, unresolved_blocker_count, topology_item_keys, topology_edge_keys, blocks_reachability, parent_reachability, claim_owner_key, claimed_at_utc_ms, lease_expires_at_utc_ms, due_at_utc_ms, not_before_utc_ms, snoozed_until_utc_ms, completion_policy, completion_supervisor_owner_key, completion_reviewer_quorum_threshold, terminal_at_utc_ms, evidence_count, host_confirmation_count, principal_confirmation_count, supervisor_confirmation_owner_keys, reviewer_confirmation_owner_keys, failed_child_join_policy, cancelled_child_join_policy, audience

vars == << phase, model_step_count, revision, unresolved_blocker_count, topology_item_keys, topology_edge_keys, blocks_reachability, parent_reachability, claim_owner_key, claimed_at_utc_ms, lease_expires_at_utc_ms, due_at_utc_ms, not_before_utc_ms, snoozed_until_utc_ms, completion_policy, completion_supervisor_owner_key, completion_reviewer_quorum_threshold, terminal_at_utc_ms, evidence_count, host_confirmation_count, principal_confirmation_count, supervisor_confirmation_owner_keys, reviewer_confirmation_owner_keys, failed_child_join_policy, cancelled_child_join_policy, audience >>

claim_time_window_eligible(arg_due_at_utc_ms, arg_not_before_utc_ms, arg_snoozed_until_utc_ms, now_utc_ms) == ((IF (arg_due_at_utc_ms = None) THEN TRUE ELSE ((IF "value" \in DOMAIN arg_due_at_utc_ms THEN arg_due_at_utc_ms["value"] ELSE None) <= now_utc_ms)) /\ (IF (arg_not_before_utc_ms = None) THEN TRUE ELSE ((IF "value" \in DOMAIN arg_not_before_utc_ms THEN arg_not_before_utc_ms["value"] ELSE None) <= now_utc_ms)) /\ (IF (arg_snoozed_until_utc_ms = None) THEN TRUE ELSE ((IF "value" \in DOMAIN arg_snoozed_until_utc_ms THEN arg_snoozed_until_utc_ms["value"] ELSE None) <= now_utc_ms)))
confirmation_denies_self_attest_empty(arg_completion_policy, supplied_evidence_kind) == ((arg_completion_policy = "SelfAttest") /\ (supplied_evidence_kind = "Empty"))
confirmation_denies_supervisor_mismatch(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key) == ((arg_completion_policy = "Supervisor") /\ (requested_principal_owner_key # None) /\ (IF (arg_completion_supervisor_owner_key = None) THEN TRUE ELSE ((IF "value" \in DOMAIN requested_principal_owner_key THEN requested_principal_owner_key["value"] ELSE None) # (IF "value" \in DOMAIN arg_completion_supervisor_owner_key THEN arg_completion_supervisor_owner_key["value"] ELSE None))))
confirmation_denies_principal_kind_mismatch(arg_completion_policy, requested_principal_owner_key, requested_principal_kind) == ((arg_completion_policy = "PrincipalConfirmed") /\ (requested_principal_owner_key # None) /\ (IF (requested_principal_kind = None) THEN TRUE ELSE ((IF "value" \in DOMAIN requested_principal_kind THEN requested_principal_kind["value"] ELSE None) # "Principal")))
confirmation_denies_principal_required(arg_completion_policy, requested_principal_owner_key) == ((IF (arg_completion_policy = "PrincipalConfirmed") THEN TRUE ELSE (IF (arg_completion_policy = "Supervisor") THEN TRUE ELSE (arg_completion_policy = "ReviewerQuorum"))) /\ (requested_principal_owner_key = None))
evidence_kind_owner_key_present(evidence_kind, confirming_owner_key) == (IF (evidence_kind = "SupervisorConfirmation") THEN (confirming_owner_key # None) ELSE (IF (evidence_kind = "ReviewerConfirmation") THEN (confirming_owner_key # None) ELSE TRUE))
completion_policy_is_satisfied(policy, supervisor_owner_key, reviewer_quorum_threshold, arg_host_confirmation_count, arg_principal_confirmation_count, arg_supervisor_confirmation_owner_keys, arg_reviewer_confirmation_owner_keys) == (IF (policy = "SelfAttest") THEN TRUE ELSE (IF (policy = "HostConfirmed") THEN (arg_host_confirmation_count > 0) ELSE (IF (policy = "PrincipalConfirmed") THEN (arg_principal_confirmation_count > 0) ELSE (IF (policy = "Supervisor") THEN ((supervisor_owner_key # None) /\ ((IF "value" \in DOMAIN supervisor_owner_key THEN supervisor_owner_key["value"] ELSE None) \in arg_supervisor_confirmation_owner_keys)) ELSE ((reviewer_quorum_threshold # None) /\ (Cardinality(arg_reviewer_confirmation_owner_keys) >= (IF "value" \in DOMAIN reviewer_quorum_threshold THEN reviewer_quorum_threshold["value"] ELSE None)))))))
completion_policy_payload_valid(policy, supervisor_owner_key, reviewer_quorum_threshold) == (IF (policy = "Supervisor") THEN ((supervisor_owner_key # None) /\ (reviewer_quorum_threshold = None)) ELSE (IF (policy = "ReviewerQuorum") THEN ((supervisor_owner_key = None) /\ (reviewer_quorum_threshold # None) /\ ((IF "value" \in DOMAIN reviewer_quorum_threshold THEN reviewer_quorum_threshold["value"] ELSE None) > 0)) ELSE ((supervisor_owner_key = None) /\ (reviewer_quorum_threshold = None))))
confirmation_denies_evidence_kind(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind) == (IF (arg_completion_policy = "HostConfirmed") THEN (supplied_evidence_kind # "HostConfirmation") ELSE (IF (arg_completion_policy = "PrincipalConfirmed") THEN ((confirmation_denies_principal_required(arg_completion_policy, requested_principal_owner_key) = FALSE) /\ (confirmation_denies_principal_kind_mismatch(arg_completion_policy, requested_principal_owner_key, requested_principal_kind) = FALSE) /\ (supplied_evidence_kind # "PrincipalConfirmation")) ELSE (IF (arg_completion_policy = "Supervisor") THEN ((confirmation_denies_principal_required(arg_completion_policy, requested_principal_owner_key) = FALSE) /\ (confirmation_denies_supervisor_mismatch(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key) = FALSE) /\ (supplied_evidence_kind # "SupervisorConfirmation")) ELSE (IF (arg_completion_policy = "ReviewerQuorum") THEN ((confirmation_denies_principal_required(arg_completion_policy, requested_principal_owner_key) = FALSE) /\ (supplied_evidence_kind # "ReviewerConfirmation")) ELSE FALSE))))
completion_policy_escalation_admissible(current_policy, current_reviewer_quorum_threshold, requested_policy, requested_supervisor_owner_key, requested_reviewer_quorum_threshold) == (completion_policy_payload_valid(requested_policy, requested_supervisor_owner_key, requested_reviewer_quorum_threshold) /\ (IF ((current_policy = "SelfAttest") /\ (requested_policy # "SelfAttest")) THEN TRUE ELSE ((current_policy = "ReviewerQuorum") /\ (requested_policy = "ReviewerQuorum") /\ (current_reviewer_quorum_threshold # None) /\ (requested_reviewer_quorum_threshold # None) /\ ((IF "value" \in DOMAIN requested_reviewer_quorum_threshold THEN requested_reviewer_quorum_threshold["value"] ELSE None) > (IF "value" \in DOMAIN current_reviewer_quorum_threshold THEN current_reviewer_quorum_threshold["value"] ELSE None)))))
confirmation_admits(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind) == ((confirmation_denies_principal_required(arg_completion_policy, requested_principal_owner_key) = FALSE) /\ (confirmation_denies_principal_kind_mismatch(arg_completion_policy, requested_principal_owner_key, requested_principal_kind) = FALSE) /\ (confirmation_denies_supervisor_mismatch(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key) = FALSE) /\ (confirmation_denies_self_attest_empty(arg_completion_policy, supplied_evidence_kind) = FALSE) /\ (confirmation_denies_evidence_kind(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind) = FALSE))

Init ==
    /\ phase = "Absent"
    /\ model_step_count = 0
    /\ revision = 0
    /\ unresolved_blocker_count = 0
    /\ topology_item_keys = {}
    /\ topology_edge_keys = {}
    /\ blocks_reachability = {}
    /\ parent_reachability = {}
    /\ claim_owner_key = None
    /\ claimed_at_utc_ms = None
    /\ lease_expires_at_utc_ms = None
    /\ due_at_utc_ms = None
    /\ not_before_utc_ms = None
    /\ snoozed_until_utc_ms = None
    /\ completion_policy = "SelfAttest"
    /\ completion_supervisor_owner_key = None
    /\ completion_reviewer_quorum_threshold = None
    /\ terminal_at_utc_ms = None
    /\ evidence_count = 0
    /\ host_confirmation_count = 0
    /\ principal_confirmation_count = 0
    /\ supervisor_confirmation_owner_keys = {}
    /\ reviewer_confirmation_owner_keys = {}
    /\ failed_child_join_policy = "RequireSuccess"
    /\ cancelled_child_join_policy = "RequireSuccess"
    /\ audience = None

TerminalStutter ==
    /\ phase = "Completed" \/ phase = "Cancelled" \/ phase = "Failed"
    /\ UNCHANGED vars

\* Named UNCHANGED frames. One definition per distinct frame; every action
\* that leaves those variables unchanged references the definition by name.
UnchangedFrame_08977eb8f64650a5 == UNCHANGED << revision, unresolved_blocker_count, topology_item_keys, topology_edge_keys, blocks_reachability, parent_reachability, claim_owner_key, claimed_at_utc_ms, lease_expires_at_utc_ms, due_at_utc_ms, not_before_utc_ms, snoozed_until_utc_ms, completion_policy, completion_supervisor_owner_key, completion_reviewer_quorum_threshold, terminal_at_utc_ms, evidence_count, host_confirmation_count, principal_confirmation_count, supervisor_confirmation_owner_keys, reviewer_confirmation_owner_keys, failed_child_join_policy, cancelled_child_join_policy, audience >>
UnchangedFrame_100dcca075d89ec6 == UNCHANGED << topology_item_keys, topology_edge_keys, blocks_reachability, parent_reachability, claim_owner_key, claimed_at_utc_ms, lease_expires_at_utc_ms, completion_policy, completion_supervisor_owner_key, completion_reviewer_quorum_threshold, terminal_at_utc_ms, evidence_count, host_confirmation_count, principal_confirmation_count, supervisor_confirmation_owner_keys, reviewer_confirmation_owner_keys, failed_child_join_policy, cancelled_child_join_policy, audience >>
UnchangedFrame_2c72a9c9f706d66e == UNCHANGED << unresolved_blocker_count, topology_item_keys, topology_edge_keys, blocks_reachability, parent_reachability, claim_owner_key, claimed_at_utc_ms, lease_expires_at_utc_ms, due_at_utc_ms, not_before_utc_ms, snoozed_until_utc_ms, completion_policy, completion_supervisor_owner_key, completion_reviewer_quorum_threshold, terminal_at_utc_ms, evidence_count, host_confirmation_count, principal_confirmation_count, supervisor_confirmation_owner_keys, reviewer_confirmation_owner_keys, failed_child_join_policy, cancelled_child_join_policy >>
UnchangedFrame_3ea69973acb84a3a == UNCHANGED << topology_item_keys, topology_edge_keys, blocks_reachability, parent_reachability, claim_owner_key, claimed_at_utc_ms, lease_expires_at_utc_ms, due_at_utc_ms, not_before_utc_ms, snoozed_until_utc_ms, completion_policy, completion_supervisor_owner_key, completion_reviewer_quorum_threshold, terminal_at_utc_ms, evidence_count, host_confirmation_count, principal_confirmation_count, supervisor_confirmation_owner_keys, reviewer_confirmation_owner_keys, failed_child_join_policy, cancelled_child_join_policy, audience >>
UnchangedFrame_7b6d60c9347d006e == UNCHANGED << unresolved_blocker_count, topology_item_keys, topology_edge_keys, blocks_reachability, parent_reachability, due_at_utc_ms, not_before_utc_ms, snoozed_until_utc_ms, completion_policy, completion_supervisor_owner_key, completion_reviewer_quorum_threshold, terminal_at_utc_ms, evidence_count, host_confirmation_count, principal_confirmation_count, supervisor_confirmation_owner_keys, reviewer_confirmation_owner_keys, failed_child_join_policy, cancelled_child_join_policy, audience >>
UnchangedFrame_7e76dc53b07bb58e == UNCHANGED << topology_item_keys, topology_edge_keys, blocks_reachability, parent_reachability, claim_owner_key, claimed_at_utc_ms, lease_expires_at_utc_ms, terminal_at_utc_ms, evidence_count, host_confirmation_count, principal_confirmation_count, supervisor_confirmation_owner_keys, reviewer_confirmation_owner_keys, audience >>
UnchangedFrame_a4ebdae9c5aa0a2c == UNCHANGED << unresolved_blocker_count, topology_item_keys, topology_edge_keys, blocks_reachability, parent_reachability, claim_owner_key, claimed_at_utc_ms, lease_expires_at_utc_ms, due_at_utc_ms, not_before_utc_ms, snoozed_until_utc_ms, completion_policy, completion_supervisor_owner_key, completion_reviewer_quorum_threshold, terminal_at_utc_ms, evidence_count, host_confirmation_count, principal_confirmation_count, supervisor_confirmation_owner_keys, reviewer_confirmation_owner_keys, failed_child_join_policy, cancelled_child_join_policy, audience >>
UnchangedFrame_b2ceccbfe10ceee6 == UNCHANGED << unresolved_blocker_count, topology_item_keys, topology_edge_keys, blocks_reachability, parent_reachability, claim_owner_key, claimed_at_utc_ms, lease_expires_at_utc_ms, due_at_utc_ms, not_before_utc_ms, snoozed_until_utc_ms, completion_policy, completion_supervisor_owner_key, completion_reviewer_quorum_threshold, terminal_at_utc_ms, failed_child_join_policy, cancelled_child_join_policy, audience >>
UnchangedFrame_bbd7e789219a204c == UNCHANGED << unresolved_blocker_count, topology_item_keys, topology_edge_keys, blocks_reachability, parent_reachability, due_at_utc_ms, not_before_utc_ms, snoozed_until_utc_ms, completion_policy, completion_supervisor_owner_key, completion_reviewer_quorum_threshold, evidence_count, host_confirmation_count, principal_confirmation_count, supervisor_confirmation_owner_keys, reviewer_confirmation_owner_keys, failed_child_join_policy, cancelled_child_join_policy, audience >>
UnchangedFrame_eb9d435ac576f676 == UNCHANGED << unresolved_blocker_count, topology_item_keys, topology_edge_keys, blocks_reachability, parent_reachability, claim_owner_key, claimed_at_utc_ms, lease_expires_at_utc_ms, due_at_utc_ms, not_before_utc_ms, snoozed_until_utc_ms, terminal_at_utc_ms, evidence_count, host_confirmation_count, principal_confirmation_count, supervisor_confirmation_owner_keys, reviewer_confirmation_owner_keys, failed_child_join_policy, cancelled_child_join_policy, audience >>

CreateOpen(arg_due_at_utc_ms, arg_not_before_utc_ms, arg_snoozed_until_utc_ms, arg_completion_policy, arg_completion_supervisor_owner_key, arg_completion_reviewer_quorum_threshold, arg_unresolved_blocker_count, arg_failed_child_join_policy, arg_cancelled_child_join_policy, admission_key, admission_request_digest) ==
    /\ phase = "Absent"
    /\ completion_policy_payload_valid(arg_completion_policy, arg_completion_supervisor_owner_key, arg_completion_reviewer_quorum_threshold)
    /\ (IF ((admission_key = None) /\ (admission_request_digest = None)) THEN TRUE ELSE ((admission_key # None) /\ (admission_request_digest # None)))
    /\ phase' = "Open"
    /\ model_step_count' = model_step_count + 1
    /\ revision' = 1
    /\ unresolved_blocker_count' = arg_unresolved_blocker_count
    /\ due_at_utc_ms' = arg_due_at_utc_ms
    /\ not_before_utc_ms' = arg_not_before_utc_ms
    /\ snoozed_until_utc_ms' = arg_snoozed_until_utc_ms
    /\ completion_policy' = arg_completion_policy
    /\ completion_supervisor_owner_key' = arg_completion_supervisor_owner_key
    /\ completion_reviewer_quorum_threshold' = arg_completion_reviewer_quorum_threshold
    /\ failed_child_join_policy' = arg_failed_child_join_policy
    /\ cancelled_child_join_policy' = arg_cancelled_child_join_policy
    /\ UnchangedFrame_7e76dc53b07bb58e


CreateBlocked(arg_due_at_utc_ms, arg_not_before_utc_ms, arg_snoozed_until_utc_ms, arg_completion_policy, arg_completion_supervisor_owner_key, arg_completion_reviewer_quorum_threshold, arg_unresolved_blocker_count, arg_failed_child_join_policy, arg_cancelled_child_join_policy, admission_key, admission_request_digest) ==
    /\ phase = "Absent"
    /\ completion_policy_payload_valid(arg_completion_policy, arg_completion_supervisor_owner_key, arg_completion_reviewer_quorum_threshold)
    /\ (IF ((admission_key = None) /\ (admission_request_digest = None)) THEN TRUE ELSE ((admission_key # None) /\ (admission_request_digest # None)))
    /\ phase' = "Blocked"
    /\ model_step_count' = model_step_count + 1
    /\ revision' = 1
    /\ unresolved_blocker_count' = arg_unresolved_blocker_count
    /\ due_at_utc_ms' = arg_due_at_utc_ms
    /\ not_before_utc_ms' = arg_not_before_utc_ms
    /\ snoozed_until_utc_ms' = arg_snoozed_until_utc_ms
    /\ completion_policy' = arg_completion_policy
    /\ completion_supervisor_owner_key' = arg_completion_supervisor_owner_key
    /\ completion_reviewer_quorum_threshold' = arg_completion_reviewer_quorum_threshold
    /\ failed_child_join_policy' = arg_failed_child_join_policy
    /\ cancelled_child_join_policy' = arg_cancelled_child_join_policy
    /\ UnchangedFrame_7e76dc53b07bb58e


UpdateOpen(expected_revision, arg_due_at_utc_ms, arg_not_before_utc_ms, arg_snoozed_until_utc_ms, arg_completion_policy, arg_completion_supervisor_owner_key, arg_completion_reviewer_quorum_threshold, arg_unresolved_blocker_count) ==
    /\ phase = "Open"
    /\ (revision = expected_revision)
    /\ completion_policy_payload_valid(arg_completion_policy, arg_completion_supervisor_owner_key, arg_completion_reviewer_quorum_threshold)
    /\ ((arg_completion_policy = completion_policy) /\ (arg_completion_supervisor_owner_key = completion_supervisor_owner_key) /\ (arg_completion_reviewer_quorum_threshold = completion_reviewer_quorum_threshold))
    /\ phase' = "Open"
    /\ model_step_count' = model_step_count + 1
    /\ revision' = (revision) + 1
    /\ unresolved_blocker_count' = arg_unresolved_blocker_count
    /\ due_at_utc_ms' = arg_due_at_utc_ms
    /\ not_before_utc_ms' = arg_not_before_utc_ms
    /\ snoozed_until_utc_ms' = arg_snoozed_until_utc_ms
    /\ UnchangedFrame_100dcca075d89ec6


UpdateInProgress(expected_revision, arg_due_at_utc_ms, arg_not_before_utc_ms, arg_snoozed_until_utc_ms, arg_completion_policy, arg_completion_supervisor_owner_key, arg_completion_reviewer_quorum_threshold, arg_unresolved_blocker_count) ==
    /\ phase = "InProgress"
    /\ (revision = expected_revision)
    /\ completion_policy_payload_valid(arg_completion_policy, arg_completion_supervisor_owner_key, arg_completion_reviewer_quorum_threshold)
    /\ ((arg_completion_policy = completion_policy) /\ (arg_completion_supervisor_owner_key = completion_supervisor_owner_key) /\ (arg_completion_reviewer_quorum_threshold = completion_reviewer_quorum_threshold))
    /\ phase' = "InProgress"
    /\ model_step_count' = model_step_count + 1
    /\ revision' = (revision) + 1
    /\ unresolved_blocker_count' = arg_unresolved_blocker_count
    /\ due_at_utc_ms' = arg_due_at_utc_ms
    /\ not_before_utc_ms' = arg_not_before_utc_ms
    /\ snoozed_until_utc_ms' = arg_snoozed_until_utc_ms
    /\ UnchangedFrame_100dcca075d89ec6


UpdateBlocked(expected_revision, arg_due_at_utc_ms, arg_not_before_utc_ms, arg_snoozed_until_utc_ms, arg_completion_policy, arg_completion_supervisor_owner_key, arg_completion_reviewer_quorum_threshold, arg_unresolved_blocker_count) ==
    /\ phase = "Blocked"
    /\ (revision = expected_revision)
    /\ completion_policy_payload_valid(arg_completion_policy, arg_completion_supervisor_owner_key, arg_completion_reviewer_quorum_threshold)
    /\ ((arg_completion_policy = completion_policy) /\ (arg_completion_supervisor_owner_key = completion_supervisor_owner_key) /\ (arg_completion_reviewer_quorum_threshold = completion_reviewer_quorum_threshold))
    /\ phase' = "Blocked"
    /\ model_step_count' = model_step_count + 1
    /\ revision' = (revision) + 1
    /\ unresolved_blocker_count' = arg_unresolved_blocker_count
    /\ due_at_utc_ms' = arg_due_at_utc_ms
    /\ not_before_utc_ms' = arg_not_before_utc_ms
    /\ snoozed_until_utc_ms' = arg_snoozed_until_utc_ms
    /\ UnchangedFrame_100dcca075d89ec6


PolicyEscalateOpenAdmitted(expected_revision, requested_completion_policy, requested_completion_supervisor_owner_key, requested_completion_reviewer_quorum_threshold) ==
    /\ phase = "Open"
    /\ (revision = expected_revision)
    /\ completion_policy_escalation_admissible(completion_policy, completion_reviewer_quorum_threshold, requested_completion_policy, requested_completion_supervisor_owner_key, requested_completion_reviewer_quorum_threshold)
    /\ phase' = "Open"
    /\ model_step_count' = model_step_count + 1
    /\ revision' = (revision) + 1
    /\ completion_policy' = requested_completion_policy
    /\ completion_supervisor_owner_key' = requested_completion_supervisor_owner_key
    /\ completion_reviewer_quorum_threshold' = requested_completion_reviewer_quorum_threshold
    /\ UnchangedFrame_eb9d435ac576f676


PolicyEscalateOpenDenied(expected_revision, requested_completion_policy, requested_completion_supervisor_owner_key, requested_completion_reviewer_quorum_threshold) ==
    /\ phase = "Open"
    /\ (revision = expected_revision)
    /\ (completion_policy_escalation_admissible(completion_policy, completion_reviewer_quorum_threshold, requested_completion_policy, requested_completion_supervisor_owner_key, requested_completion_reviewer_quorum_threshold) = FALSE)
    /\ phase' = "Open"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


PolicyEscalateInProgressAdmitted(expected_revision, requested_completion_policy, requested_completion_supervisor_owner_key, requested_completion_reviewer_quorum_threshold) ==
    /\ phase = "InProgress"
    /\ (revision = expected_revision)
    /\ completion_policy_escalation_admissible(completion_policy, completion_reviewer_quorum_threshold, requested_completion_policy, requested_completion_supervisor_owner_key, requested_completion_reviewer_quorum_threshold)
    /\ phase' = "InProgress"
    /\ model_step_count' = model_step_count + 1
    /\ revision' = (revision) + 1
    /\ completion_policy' = requested_completion_policy
    /\ completion_supervisor_owner_key' = requested_completion_supervisor_owner_key
    /\ completion_reviewer_quorum_threshold' = requested_completion_reviewer_quorum_threshold
    /\ UnchangedFrame_eb9d435ac576f676


PolicyEscalateInProgressDenied(expected_revision, requested_completion_policy, requested_completion_supervisor_owner_key, requested_completion_reviewer_quorum_threshold) ==
    /\ phase = "InProgress"
    /\ (revision = expected_revision)
    /\ (completion_policy_escalation_admissible(completion_policy, completion_reviewer_quorum_threshold, requested_completion_policy, requested_completion_supervisor_owner_key, requested_completion_reviewer_quorum_threshold) = FALSE)
    /\ phase' = "InProgress"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


PolicyEscalateBlockedAdmitted(expected_revision, requested_completion_policy, requested_completion_supervisor_owner_key, requested_completion_reviewer_quorum_threshold) ==
    /\ phase = "Blocked"
    /\ (revision = expected_revision)
    /\ completion_policy_escalation_admissible(completion_policy, completion_reviewer_quorum_threshold, requested_completion_policy, requested_completion_supervisor_owner_key, requested_completion_reviewer_quorum_threshold)
    /\ phase' = "Blocked"
    /\ model_step_count' = model_step_count + 1
    /\ revision' = (revision) + 1
    /\ completion_policy' = requested_completion_policy
    /\ completion_supervisor_owner_key' = requested_completion_supervisor_owner_key
    /\ completion_reviewer_quorum_threshold' = requested_completion_reviewer_quorum_threshold
    /\ UnchangedFrame_eb9d435ac576f676


PolicyEscalateBlockedDenied(expected_revision, requested_completion_policy, requested_completion_supervisor_owner_key, requested_completion_reviewer_quorum_threshold) ==
    /\ phase = "Blocked"
    /\ (revision = expected_revision)
    /\ (completion_policy_escalation_admissible(completion_policy, completion_reviewer_quorum_threshold, requested_completion_policy, requested_completion_supervisor_owner_key, requested_completion_reviewer_quorum_threshold) = FALSE)
    /\ phase' = "Blocked"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClaimOpen(expected_revision, owner_key, now_utc_ms, arg_lease_expires_at_utc_ms, child_join_satisfied) ==
    /\ phase = "Open"
    /\ (revision = expected_revision)
    /\ (unresolved_blocker_count = 0)
    /\ child_join_satisfied
    /\ (IF (arg_lease_expires_at_utc_ms = None) THEN TRUE ELSE ((IF "value" \in DOMAIN arg_lease_expires_at_utc_ms THEN arg_lease_expires_at_utc_ms["value"] ELSE None) > now_utc_ms))
    /\ (IF (due_at_utc_ms = None) THEN TRUE ELSE ((IF "value" \in DOMAIN due_at_utc_ms THEN due_at_utc_ms["value"] ELSE None) <= now_utc_ms))
    /\ (IF (not_before_utc_ms = None) THEN TRUE ELSE ((IF "value" \in DOMAIN not_before_utc_ms THEN not_before_utc_ms["value"] ELSE None) <= now_utc_ms))
    /\ (IF (snoozed_until_utc_ms = None) THEN TRUE ELSE ((IF "value" \in DOMAIN snoozed_until_utc_ms THEN snoozed_until_utc_ms["value"] ELSE None) <= now_utc_ms))
    /\ phase' = "InProgress"
    /\ model_step_count' = model_step_count + 1
    /\ revision' = (revision) + 1
    /\ claim_owner_key' = Some(owner_key)
    /\ claimed_at_utc_ms' = Some(now_utc_ms)
    /\ lease_expires_at_utc_ms' = arg_lease_expires_at_utc_ms
    /\ UnchangedFrame_7b6d60c9347d006e


ClaimExpiredInProgress(expected_revision, owner_key, now_utc_ms, arg_lease_expires_at_utc_ms, child_join_satisfied) ==
    /\ phase = "InProgress"
    /\ (revision = expected_revision)
    /\ (claim_owner_key # None)
    /\ (lease_expires_at_utc_ms # None)
    /\ (IF (lease_expires_at_utc_ms = None) THEN FALSE ELSE ((IF "value" \in DOMAIN lease_expires_at_utc_ms THEN lease_expires_at_utc_ms["value"] ELSE None) <= now_utc_ms))
    /\ (unresolved_blocker_count = 0)
    /\ child_join_satisfied
    /\ (IF (arg_lease_expires_at_utc_ms = None) THEN TRUE ELSE ((IF "value" \in DOMAIN arg_lease_expires_at_utc_ms THEN arg_lease_expires_at_utc_ms["value"] ELSE None) > now_utc_ms))
    /\ (IF (due_at_utc_ms = None) THEN TRUE ELSE ((IF "value" \in DOMAIN due_at_utc_ms THEN due_at_utc_ms["value"] ELSE None) <= now_utc_ms))
    /\ (IF (not_before_utc_ms = None) THEN TRUE ELSE ((IF "value" \in DOMAIN not_before_utc_ms THEN not_before_utc_ms["value"] ELSE None) <= now_utc_ms))
    /\ (IF (snoozed_until_utc_ms = None) THEN TRUE ELSE ((IF "value" \in DOMAIN snoozed_until_utc_ms THEN snoozed_until_utc_ms["value"] ELSE None) <= now_utc_ms))
    /\ phase' = "InProgress"
    /\ model_step_count' = model_step_count + 1
    /\ revision' = (revision) + 1
    /\ claim_owner_key' = Some(owner_key)
    /\ claimed_at_utc_ms' = Some(now_utc_ms)
    /\ lease_expires_at_utc_ms' = arg_lease_expires_at_utc_ms
    /\ UnchangedFrame_7b6d60c9347d006e


ReleaseInProgress(expected_revision) ==
    /\ phase = "InProgress"
    /\ ((revision = expected_revision) /\ (claim_owner_key # None))
    /\ phase' = "Open"
    /\ model_step_count' = model_step_count + 1
    /\ revision' = (revision) + 1
    /\ claim_owner_key' = None
    /\ claimed_at_utc_ms' = None
    /\ lease_expires_at_utc_ms' = None
    /\ UnchangedFrame_7b6d60c9347d006e


ObserveLeaseExpiryInProgress(expected_revision, observed_at_utc_ms) ==
    /\ phase = "InProgress"
    /\ (revision = expected_revision)
    /\ (claim_owner_key # None)
    /\ (lease_expires_at_utc_ms # None)
    /\ ((IF "value" \in DOMAIN lease_expires_at_utc_ms THEN lease_expires_at_utc_ms["value"] ELSE None) <= observed_at_utc_ms)
    /\ phase' = "Open"
    /\ model_step_count' = model_step_count + 1
    /\ revision' = (revision) + 1
    /\ claim_owner_key' = None
    /\ claimed_at_utc_ms' = None
    /\ lease_expires_at_utc_ms' = None
    /\ UnchangedFrame_7b6d60c9347d006e


ObserveReadinessOpen(expected_revision, observed_at_utc_ms, child_join_satisfied) ==
    /\ phase = "Open"
    /\ (revision = expected_revision)
    /\ (unresolved_blocker_count = 0)
    /\ child_join_satisfied
    /\ (IF (due_at_utc_ms = None) THEN TRUE ELSE ((IF "value" \in DOMAIN due_at_utc_ms THEN due_at_utc_ms["value"] ELSE None) <= observed_at_utc_ms))
    /\ (IF (not_before_utc_ms = None) THEN TRUE ELSE ((IF "value" \in DOMAIN not_before_utc_ms THEN not_before_utc_ms["value"] ELSE None) <= observed_at_utc_ms))
    /\ (IF (snoozed_until_utc_ms = None) THEN TRUE ELSE ((IF "value" \in DOMAIN snoozed_until_utc_ms THEN snoozed_until_utc_ms["value"] ELSE None) <= observed_at_utc_ms))
    /\ phase' = "Open"
    /\ model_step_count' = model_step_count + 1
    /\ revision' = (revision) + 1
    /\ UnchangedFrame_a4ebdae9c5aa0a2c


UnblockBlocked(expected_revision) ==
    /\ phase = "Blocked"
    /\ (revision = expected_revision)
    /\ phase' = "Open"
    /\ model_step_count' = model_step_count + 1
    /\ revision' = (revision) + 1
    /\ UnchangedFrame_a4ebdae9c5aa0a2c


BlockOpen(expected_revision) ==
    /\ phase = "Open"
    /\ (revision = expected_revision)
    /\ phase' = "Blocked"
    /\ model_step_count' = model_step_count + 1
    /\ revision' = (revision) + 1
    /\ claim_owner_key' = None
    /\ claimed_at_utc_ms' = None
    /\ lease_expires_at_utc_ms' = None
    /\ UnchangedFrame_7b6d60c9347d006e


BlockInProgress(expected_revision) ==
    /\ phase = "InProgress"
    /\ (revision = expected_revision)
    /\ phase' = "Blocked"
    /\ model_step_count' = model_step_count + 1
    /\ revision' = (revision) + 1
    /\ claim_owner_key' = None
    /\ claimed_at_utc_ms' = None
    /\ lease_expires_at_utc_ms' = None
    /\ UnchangedFrame_7b6d60c9347d006e


BlockBlocked(expected_revision) ==
    /\ phase = "Blocked"
    /\ (revision = expected_revision)
    /\ phase' = "Blocked"
    /\ model_step_count' = model_step_count + 1
    /\ revision' = (revision) + 1
    /\ claim_owner_key' = None
    /\ claimed_at_utc_ms' = None
    /\ lease_expires_at_utc_ms' = None
    /\ UnchangedFrame_7b6d60c9347d006e


RefreshEligibilityOpen(arg_unresolved_blocker_count) ==
    /\ phase = "Open"
    /\ phase' = "Open"
    /\ model_step_count' = model_step_count + 1
    /\ revision' = (revision) + 1
    /\ unresolved_blocker_count' = arg_unresolved_blocker_count
    /\ UnchangedFrame_3ea69973acb84a3a


RefreshEligibilityInProgress(arg_unresolved_blocker_count) ==
    /\ phase = "InProgress"
    /\ phase' = "InProgress"
    /\ model_step_count' = model_step_count + 1
    /\ revision' = (revision) + 1
    /\ unresolved_blocker_count' = arg_unresolved_blocker_count
    /\ UnchangedFrame_3ea69973acb84a3a


RefreshEligibilityBlocked(arg_unresolved_blocker_count) ==
    /\ phase = "Blocked"
    /\ phase' = "Blocked"
    /\ model_step_count' = model_step_count + 1
    /\ revision' = (revision) + 1
    /\ unresolved_blocker_count' = arg_unresolved_blocker_count
    /\ UnchangedFrame_3ea69973acb84a3a


ValidateLink(kind, from_item_key, to_item_key, edge_key, reverse_path_key) ==
    /\ phase = "Absent"
    /\ (from_item_key \in topology_item_keys)
    /\ (to_item_key \in topology_item_keys)
    /\ (from_item_key # to_item_key)
    /\ ((edge_key \in topology_edge_keys) = FALSE)
    /\ (IF (kind # "Blocks") THEN TRUE ELSE ((reverse_path_key \in blocks_reachability) = FALSE))
    /\ (IF (kind # "Parent") THEN TRUE ELSE ((reverse_path_key \in parent_reachability) = FALSE))
    /\ phase' = "Absent"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


CloseOpenCompleted(expected_revision, at_utc_ms) ==
    /\ phase = "Open"
    /\ (revision = expected_revision)
    /\ completion_policy_is_satisfied(completion_policy, completion_supervisor_owner_key, completion_reviewer_quorum_threshold, host_confirmation_count, principal_confirmation_count, supervisor_confirmation_owner_keys, reviewer_confirmation_owner_keys)
    /\ phase' = "Completed"
    /\ model_step_count' = model_step_count + 1
    /\ revision' = (revision) + 1
    /\ claim_owner_key' = None
    /\ claimed_at_utc_ms' = None
    /\ lease_expires_at_utc_ms' = None
    /\ terminal_at_utc_ms' = Some(at_utc_ms)
    /\ UnchangedFrame_bbd7e789219a204c


CloseInProgressCompleted(expected_revision, at_utc_ms) ==
    /\ phase = "InProgress"
    /\ (revision = expected_revision)
    /\ completion_policy_is_satisfied(completion_policy, completion_supervisor_owner_key, completion_reviewer_quorum_threshold, host_confirmation_count, principal_confirmation_count, supervisor_confirmation_owner_keys, reviewer_confirmation_owner_keys)
    /\ phase' = "Completed"
    /\ model_step_count' = model_step_count + 1
    /\ revision' = (revision) + 1
    /\ claim_owner_key' = None
    /\ claimed_at_utc_ms' = None
    /\ lease_expires_at_utc_ms' = None
    /\ terminal_at_utc_ms' = Some(at_utc_ms)
    /\ UnchangedFrame_bbd7e789219a204c


CloseBlockedCompleted(expected_revision, at_utc_ms) ==
    /\ phase = "Blocked"
    /\ (revision = expected_revision)
    /\ completion_policy_is_satisfied(completion_policy, completion_supervisor_owner_key, completion_reviewer_quorum_threshold, host_confirmation_count, principal_confirmation_count, supervisor_confirmation_owner_keys, reviewer_confirmation_owner_keys)
    /\ phase' = "Completed"
    /\ model_step_count' = model_step_count + 1
    /\ revision' = (revision) + 1
    /\ claim_owner_key' = None
    /\ claimed_at_utc_ms' = None
    /\ lease_expires_at_utc_ms' = None
    /\ terminal_at_utc_ms' = Some(at_utc_ms)
    /\ UnchangedFrame_bbd7e789219a204c


CloseOpenCancelled(expected_revision, at_utc_ms) ==
    /\ phase = "Open"
    /\ (revision = expected_revision)
    /\ phase' = "Cancelled"
    /\ model_step_count' = model_step_count + 1
    /\ revision' = (revision) + 1
    /\ claim_owner_key' = None
    /\ claimed_at_utc_ms' = None
    /\ lease_expires_at_utc_ms' = None
    /\ terminal_at_utc_ms' = Some(at_utc_ms)
    /\ UnchangedFrame_bbd7e789219a204c


CloseInProgressCancelled(expected_revision, at_utc_ms) ==
    /\ phase = "InProgress"
    /\ (revision = expected_revision)
    /\ phase' = "Cancelled"
    /\ model_step_count' = model_step_count + 1
    /\ revision' = (revision) + 1
    /\ claim_owner_key' = None
    /\ claimed_at_utc_ms' = None
    /\ lease_expires_at_utc_ms' = None
    /\ terminal_at_utc_ms' = Some(at_utc_ms)
    /\ UnchangedFrame_bbd7e789219a204c


CloseBlockedCancelled(expected_revision, at_utc_ms) ==
    /\ phase = "Blocked"
    /\ (revision = expected_revision)
    /\ phase' = "Cancelled"
    /\ model_step_count' = model_step_count + 1
    /\ revision' = (revision) + 1
    /\ claim_owner_key' = None
    /\ claimed_at_utc_ms' = None
    /\ lease_expires_at_utc_ms' = None
    /\ terminal_at_utc_ms' = Some(at_utc_ms)
    /\ UnchangedFrame_bbd7e789219a204c


CloseOpenFailed(expected_revision, at_utc_ms) ==
    /\ phase = "Open"
    /\ (revision = expected_revision)
    /\ phase' = "Failed"
    /\ model_step_count' = model_step_count + 1
    /\ revision' = (revision) + 1
    /\ claim_owner_key' = None
    /\ claimed_at_utc_ms' = None
    /\ lease_expires_at_utc_ms' = None
    /\ terminal_at_utc_ms' = Some(at_utc_ms)
    /\ UnchangedFrame_bbd7e789219a204c


CloseInProgressFailed(expected_revision, at_utc_ms) ==
    /\ phase = "InProgress"
    /\ (revision = expected_revision)
    /\ phase' = "Failed"
    /\ model_step_count' = model_step_count + 1
    /\ revision' = (revision) + 1
    /\ claim_owner_key' = None
    /\ claimed_at_utc_ms' = None
    /\ lease_expires_at_utc_ms' = None
    /\ terminal_at_utc_ms' = Some(at_utc_ms)
    /\ UnchangedFrame_bbd7e789219a204c


CloseBlockedFailed(expected_revision, at_utc_ms) ==
    /\ phase = "Blocked"
    /\ (revision = expected_revision)
    /\ phase' = "Failed"
    /\ model_step_count' = model_step_count + 1
    /\ revision' = (revision) + 1
    /\ claim_owner_key' = None
    /\ claimed_at_utc_ms' = None
    /\ lease_expires_at_utc_ms' = None
    /\ terminal_at_utc_ms' = Some(at_utc_ms)
    /\ UnchangedFrame_bbd7e789219a204c


AddEvidenceOpen(expected_revision, evidence_kind, confirming_owner_key) ==
    /\ phase = "Open"
    /\ (revision = expected_revision)
    /\ evidence_kind_owner_key_present(evidence_kind, confirming_owner_key)
    /\ phase' = "Open"
    /\ model_step_count' = model_step_count + 1
    /\ revision' = (revision) + 1
    /\ evidence_count' = (evidence_count) + 1
    /\ host_confirmation_count' = IF (evidence_kind = "HostConfirmation") THEN (host_confirmation_count) + 1 ELSE host_confirmation_count
    /\ principal_confirmation_count' = IF (evidence_kind = "PrincipalConfirmation") THEN (principal_confirmation_count) + 1 ELSE principal_confirmation_count
    /\ supervisor_confirmation_owner_keys' = IF (evidence_kind = "SupervisorConfirmation") THEN (supervisor_confirmation_owner_keys \cup {(IF "value" \in DOMAIN confirming_owner_key THEN confirming_owner_key["value"] ELSE None)}) ELSE supervisor_confirmation_owner_keys
    /\ reviewer_confirmation_owner_keys' = IF (evidence_kind = "ReviewerConfirmation") THEN (reviewer_confirmation_owner_keys \cup {(IF "value" \in DOMAIN confirming_owner_key THEN confirming_owner_key["value"] ELSE None)}) ELSE reviewer_confirmation_owner_keys
    /\ UnchangedFrame_b2ceccbfe10ceee6


AddEvidenceInProgress(expected_revision, evidence_kind, confirming_owner_key) ==
    /\ phase = "InProgress"
    /\ (revision = expected_revision)
    /\ evidence_kind_owner_key_present(evidence_kind, confirming_owner_key)
    /\ phase' = "InProgress"
    /\ model_step_count' = model_step_count + 1
    /\ revision' = (revision) + 1
    /\ evidence_count' = (evidence_count) + 1
    /\ host_confirmation_count' = IF (evidence_kind = "HostConfirmation") THEN (host_confirmation_count) + 1 ELSE host_confirmation_count
    /\ principal_confirmation_count' = IF (evidence_kind = "PrincipalConfirmation") THEN (principal_confirmation_count) + 1 ELSE principal_confirmation_count
    /\ supervisor_confirmation_owner_keys' = IF (evidence_kind = "SupervisorConfirmation") THEN (supervisor_confirmation_owner_keys \cup {(IF "value" \in DOMAIN confirming_owner_key THEN confirming_owner_key["value"] ELSE None)}) ELSE supervisor_confirmation_owner_keys
    /\ reviewer_confirmation_owner_keys' = IF (evidence_kind = "ReviewerConfirmation") THEN (reviewer_confirmation_owner_keys \cup {(IF "value" \in DOMAIN confirming_owner_key THEN confirming_owner_key["value"] ELSE None)}) ELSE reviewer_confirmation_owner_keys
    /\ UnchangedFrame_b2ceccbfe10ceee6


AddEvidenceBlocked(expected_revision, evidence_kind, confirming_owner_key) ==
    /\ phase = "Blocked"
    /\ (revision = expected_revision)
    /\ evidence_kind_owner_key_present(evidence_kind, confirming_owner_key)
    /\ phase' = "Blocked"
    /\ model_step_count' = model_step_count + 1
    /\ revision' = (revision) + 1
    /\ evidence_count' = (evidence_count) + 1
    /\ host_confirmation_count' = IF (evidence_kind = "HostConfirmation") THEN (host_confirmation_count) + 1 ELSE host_confirmation_count
    /\ principal_confirmation_count' = IF (evidence_kind = "PrincipalConfirmation") THEN (principal_confirmation_count) + 1 ELSE principal_confirmation_count
    /\ supervisor_confirmation_owner_keys' = IF (evidence_kind = "SupervisorConfirmation") THEN (supervisor_confirmation_owner_keys \cup {(IF "value" \in DOMAIN confirming_owner_key THEN confirming_owner_key["value"] ELSE None)}) ELSE supervisor_confirmation_owner_keys
    /\ reviewer_confirmation_owner_keys' = IF (evidence_kind = "ReviewerConfirmation") THEN (reviewer_confirmation_owner_keys \cup {(IF "value" \in DOMAIN confirming_owner_key THEN confirming_owner_key["value"] ELSE None)}) ELSE reviewer_confirmation_owner_keys
    /\ UnchangedFrame_b2ceccbfe10ceee6


AddEvidenceCompleted(expected_revision, evidence_kind, confirming_owner_key) ==
    /\ phase = "Completed"
    /\ (revision = expected_revision)
    /\ evidence_kind_owner_key_present(evidence_kind, confirming_owner_key)
    /\ phase' = "Completed"
    /\ model_step_count' = model_step_count + 1
    /\ revision' = (revision) + 1
    /\ evidence_count' = (evidence_count) + 1
    /\ host_confirmation_count' = IF (evidence_kind = "HostConfirmation") THEN (host_confirmation_count) + 1 ELSE host_confirmation_count
    /\ principal_confirmation_count' = IF (evidence_kind = "PrincipalConfirmation") THEN (principal_confirmation_count) + 1 ELSE principal_confirmation_count
    /\ supervisor_confirmation_owner_keys' = IF (evidence_kind = "SupervisorConfirmation") THEN (supervisor_confirmation_owner_keys \cup {(IF "value" \in DOMAIN confirming_owner_key THEN confirming_owner_key["value"] ELSE None)}) ELSE supervisor_confirmation_owner_keys
    /\ reviewer_confirmation_owner_keys' = IF (evidence_kind = "ReviewerConfirmation") THEN (reviewer_confirmation_owner_keys \cup {(IF "value" \in DOMAIN confirming_owner_key THEN confirming_owner_key["value"] ELSE None)}) ELSE reviewer_confirmation_owner_keys
    /\ UnchangedFrame_b2ceccbfe10ceee6


AddEvidenceCancelled(expected_revision, evidence_kind, confirming_owner_key) ==
    /\ phase = "Cancelled"
    /\ (revision = expected_revision)
    /\ evidence_kind_owner_key_present(evidence_kind, confirming_owner_key)
    /\ phase' = "Cancelled"
    /\ model_step_count' = model_step_count + 1
    /\ revision' = (revision) + 1
    /\ evidence_count' = (evidence_count) + 1
    /\ host_confirmation_count' = IF (evidence_kind = "HostConfirmation") THEN (host_confirmation_count) + 1 ELSE host_confirmation_count
    /\ principal_confirmation_count' = IF (evidence_kind = "PrincipalConfirmation") THEN (principal_confirmation_count) + 1 ELSE principal_confirmation_count
    /\ supervisor_confirmation_owner_keys' = IF (evidence_kind = "SupervisorConfirmation") THEN (supervisor_confirmation_owner_keys \cup {(IF "value" \in DOMAIN confirming_owner_key THEN confirming_owner_key["value"] ELSE None)}) ELSE supervisor_confirmation_owner_keys
    /\ reviewer_confirmation_owner_keys' = IF (evidence_kind = "ReviewerConfirmation") THEN (reviewer_confirmation_owner_keys \cup {(IF "value" \in DOMAIN confirming_owner_key THEN confirming_owner_key["value"] ELSE None)}) ELSE reviewer_confirmation_owner_keys
    /\ UnchangedFrame_b2ceccbfe10ceee6


AddEvidenceFailed(expected_revision, evidence_kind, confirming_owner_key) ==
    /\ phase = "Failed"
    /\ (revision = expected_revision)
    /\ evidence_kind_owner_key_present(evidence_kind, confirming_owner_key)
    /\ phase' = "Failed"
    /\ model_step_count' = model_step_count + 1
    /\ revision' = (revision) + 1
    /\ evidence_count' = (evidence_count) + 1
    /\ host_confirmation_count' = IF (evidence_kind = "HostConfirmation") THEN (host_confirmation_count) + 1 ELSE host_confirmation_count
    /\ principal_confirmation_count' = IF (evidence_kind = "PrincipalConfirmation") THEN (principal_confirmation_count) + 1 ELSE principal_confirmation_count
    /\ supervisor_confirmation_owner_keys' = IF (evidence_kind = "SupervisorConfirmation") THEN (supervisor_confirmation_owner_keys \cup {(IF "value" \in DOMAIN confirming_owner_key THEN confirming_owner_key["value"] ELSE None)}) ELSE supervisor_confirmation_owner_keys
    /\ reviewer_confirmation_owner_keys' = IF (evidence_kind = "ReviewerConfirmation") THEN (reviewer_confirmation_owner_keys \cup {(IF "value" \in DOMAIN confirming_owner_key THEN confirming_owner_key["value"] ELSE None)}) ELSE reviewer_confirmation_owner_keys
    /\ UnchangedFrame_b2ceccbfe10ceee6


ClassifyPublicErrorNotFoundAbsent(kind) ==
    /\ phase = "Absent"
    /\ (IF (kind = "NotFound") THEN TRUE ELSE (kind = "AttentionNotFound"))
    /\ phase' = "Absent"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyPublicErrorNotFoundOpen(kind) ==
    /\ phase = "Open"
    /\ (IF (kind = "NotFound") THEN TRUE ELSE (kind = "AttentionNotFound"))
    /\ phase' = "Open"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyPublicErrorNotFoundInProgress(kind) ==
    /\ phase = "InProgress"
    /\ (IF (kind = "NotFound") THEN TRUE ELSE (kind = "AttentionNotFound"))
    /\ phase' = "InProgress"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyPublicErrorNotFoundBlocked(kind) ==
    /\ phase = "Blocked"
    /\ (IF (kind = "NotFound") THEN TRUE ELSE (kind = "AttentionNotFound"))
    /\ phase' = "Blocked"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyPublicErrorNotFoundCompleted(kind) ==
    /\ phase = "Completed"
    /\ (IF (kind = "NotFound") THEN TRUE ELSE (kind = "AttentionNotFound"))
    /\ phase' = "Completed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyPublicErrorNotFoundCancelled(kind) ==
    /\ phase = "Cancelled"
    /\ (IF (kind = "NotFound") THEN TRUE ELSE (kind = "AttentionNotFound"))
    /\ phase' = "Cancelled"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyPublicErrorNotFoundFailed(kind) ==
    /\ phase = "Failed"
    /\ (IF (kind = "NotFound") THEN TRUE ELSE (kind = "AttentionNotFound"))
    /\ phase' = "Failed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyPublicErrorConflictAbsent(kind) ==
    /\ phase = "Absent"
    /\ (IF (kind = "StaleRevision") THEN TRUE ELSE (kind = "Conflict"))
    /\ phase' = "Absent"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyPublicErrorConflictOpen(kind) ==
    /\ phase = "Open"
    /\ (IF (kind = "StaleRevision") THEN TRUE ELSE (kind = "Conflict"))
    /\ phase' = "Open"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyPublicErrorConflictInProgress(kind) ==
    /\ phase = "InProgress"
    /\ (IF (kind = "StaleRevision") THEN TRUE ELSE (kind = "Conflict"))
    /\ phase' = "InProgress"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyPublicErrorConflictBlocked(kind) ==
    /\ phase = "Blocked"
    /\ (IF (kind = "StaleRevision") THEN TRUE ELSE (kind = "Conflict"))
    /\ phase' = "Blocked"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyPublicErrorConflictCompleted(kind) ==
    /\ phase = "Completed"
    /\ (IF (kind = "StaleRevision") THEN TRUE ELSE (kind = "Conflict"))
    /\ phase' = "Completed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyPublicErrorConflictCancelled(kind) ==
    /\ phase = "Cancelled"
    /\ (IF (kind = "StaleRevision") THEN TRUE ELSE (kind = "Conflict"))
    /\ phase' = "Cancelled"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyPublicErrorConflictFailed(kind) ==
    /\ phase = "Failed"
    /\ (IF (kind = "StaleRevision") THEN TRUE ELSE (kind = "Conflict"))
    /\ phase' = "Failed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyPublicErrorInvalidTransitionAbsent(kind) ==
    /\ phase = "Absent"
    /\ (kind = "InvalidTransition")
    /\ phase' = "Absent"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyPublicErrorInvalidTransitionOpen(kind) ==
    /\ phase = "Open"
    /\ (kind = "InvalidTransition")
    /\ phase' = "Open"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyPublicErrorInvalidTransitionInProgress(kind) ==
    /\ phase = "InProgress"
    /\ (kind = "InvalidTransition")
    /\ phase' = "InProgress"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyPublicErrorInvalidTransitionBlocked(kind) ==
    /\ phase = "Blocked"
    /\ (kind = "InvalidTransition")
    /\ phase' = "Blocked"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyPublicErrorInvalidTransitionCompleted(kind) ==
    /\ phase = "Completed"
    /\ (kind = "InvalidTransition")
    /\ phase' = "Completed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyPublicErrorInvalidTransitionCancelled(kind) ==
    /\ phase = "Cancelled"
    /\ (kind = "InvalidTransition")
    /\ phase' = "Cancelled"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyPublicErrorInvalidTransitionFailed(kind) ==
    /\ phase = "Failed"
    /\ (kind = "InvalidTransition")
    /\ phase' = "Failed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyPublicErrorInvalidArgumentsAbsent(kind) ==
    /\ phase = "Absent"
    /\ (IF (kind = "InvalidInput") THEN TRUE ELSE (IF (kind = "InvalidTimestampMillis") THEN TRUE ELSE (IF (kind = "AttentionTargetRealmMismatch") THEN TRUE ELSE (kind = "UnpairedAdmissionIdentity"))))
    /\ phase' = "Absent"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyPublicErrorInvalidArgumentsOpen(kind) ==
    /\ phase = "Open"
    /\ (IF (kind = "InvalidInput") THEN TRUE ELSE (IF (kind = "InvalidTimestampMillis") THEN TRUE ELSE (IF (kind = "AttentionTargetRealmMismatch") THEN TRUE ELSE (kind = "UnpairedAdmissionIdentity"))))
    /\ phase' = "Open"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyPublicErrorInvalidArgumentsInProgress(kind) ==
    /\ phase = "InProgress"
    /\ (IF (kind = "InvalidInput") THEN TRUE ELSE (IF (kind = "InvalidTimestampMillis") THEN TRUE ELSE (IF (kind = "AttentionTargetRealmMismatch") THEN TRUE ELSE (kind = "UnpairedAdmissionIdentity"))))
    /\ phase' = "InProgress"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyPublicErrorInvalidArgumentsBlocked(kind) ==
    /\ phase = "Blocked"
    /\ (IF (kind = "InvalidInput") THEN TRUE ELSE (IF (kind = "InvalidTimestampMillis") THEN TRUE ELSE (IF (kind = "AttentionTargetRealmMismatch") THEN TRUE ELSE (kind = "UnpairedAdmissionIdentity"))))
    /\ phase' = "Blocked"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyPublicErrorInvalidArgumentsCompleted(kind) ==
    /\ phase = "Completed"
    /\ (IF (kind = "InvalidInput") THEN TRUE ELSE (IF (kind = "InvalidTimestampMillis") THEN TRUE ELSE (IF (kind = "AttentionTargetRealmMismatch") THEN TRUE ELSE (kind = "UnpairedAdmissionIdentity"))))
    /\ phase' = "Completed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyPublicErrorInvalidArgumentsCancelled(kind) ==
    /\ phase = "Cancelled"
    /\ (IF (kind = "InvalidInput") THEN TRUE ELSE (IF (kind = "InvalidTimestampMillis") THEN TRUE ELSE (IF (kind = "AttentionTargetRealmMismatch") THEN TRUE ELSE (kind = "UnpairedAdmissionIdentity"))))
    /\ phase' = "Cancelled"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyPublicErrorInvalidArgumentsFailed(kind) ==
    /\ phase = "Failed"
    /\ (IF (kind = "InvalidInput") THEN TRUE ELSE (IF (kind = "InvalidTimestampMillis") THEN TRUE ELSE (IF (kind = "AttentionTargetRealmMismatch") THEN TRUE ELSE (kind = "UnpairedAdmissionIdentity"))))
    /\ phase' = "Failed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyPublicErrorCapabilityUnavailableAbsent(kind) ==
    /\ phase = "Absent"
    /\ (kind = "UnsupportedBackend")
    /\ phase' = "Absent"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyPublicErrorCapabilityUnavailableOpen(kind) ==
    /\ phase = "Open"
    /\ (kind = "UnsupportedBackend")
    /\ phase' = "Open"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyPublicErrorCapabilityUnavailableInProgress(kind) ==
    /\ phase = "InProgress"
    /\ (kind = "UnsupportedBackend")
    /\ phase' = "InProgress"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyPublicErrorCapabilityUnavailableBlocked(kind) ==
    /\ phase = "Blocked"
    /\ (kind = "UnsupportedBackend")
    /\ phase' = "Blocked"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyPublicErrorCapabilityUnavailableCompleted(kind) ==
    /\ phase = "Completed"
    /\ (kind = "UnsupportedBackend")
    /\ phase' = "Completed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyPublicErrorCapabilityUnavailableCancelled(kind) ==
    /\ phase = "Cancelled"
    /\ (kind = "UnsupportedBackend")
    /\ phase' = "Cancelled"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyPublicErrorCapabilityUnavailableFailed(kind) ==
    /\ phase = "Failed"
    /\ (kind = "UnsupportedBackend")
    /\ phase' = "Failed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyPublicErrorStoreErrorAbsent(kind) ==
    /\ phase = "Absent"
    /\ (IF (kind = "Store") THEN TRUE ELSE (IF (kind = "BackingStoreUnavailable") THEN TRUE ELSE (IF (kind = "NamespaceAssignmentRequired") THEN TRUE ELSE (IF (kind = "SchemaMismatch") THEN TRUE ELSE (IF (kind = "AttentionMarkNotMade") THEN TRUE ELSE (kind = "CommitNotKnown"))))))
    /\ phase' = "Absent"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyPublicErrorStoreErrorOpen(kind) ==
    /\ phase = "Open"
    /\ (IF (kind = "Store") THEN TRUE ELSE (IF (kind = "BackingStoreUnavailable") THEN TRUE ELSE (IF (kind = "NamespaceAssignmentRequired") THEN TRUE ELSE (IF (kind = "SchemaMismatch") THEN TRUE ELSE (IF (kind = "AttentionMarkNotMade") THEN TRUE ELSE (kind = "CommitNotKnown"))))))
    /\ phase' = "Open"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyPublicErrorStoreErrorInProgress(kind) ==
    /\ phase = "InProgress"
    /\ (IF (kind = "Store") THEN TRUE ELSE (IF (kind = "BackingStoreUnavailable") THEN TRUE ELSE (IF (kind = "NamespaceAssignmentRequired") THEN TRUE ELSE (IF (kind = "SchemaMismatch") THEN TRUE ELSE (IF (kind = "AttentionMarkNotMade") THEN TRUE ELSE (kind = "CommitNotKnown"))))))
    /\ phase' = "InProgress"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyPublicErrorStoreErrorBlocked(kind) ==
    /\ phase = "Blocked"
    /\ (IF (kind = "Store") THEN TRUE ELSE (IF (kind = "BackingStoreUnavailable") THEN TRUE ELSE (IF (kind = "NamespaceAssignmentRequired") THEN TRUE ELSE (IF (kind = "SchemaMismatch") THEN TRUE ELSE (IF (kind = "AttentionMarkNotMade") THEN TRUE ELSE (kind = "CommitNotKnown"))))))
    /\ phase' = "Blocked"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyPublicErrorStoreErrorCompleted(kind) ==
    /\ phase = "Completed"
    /\ (IF (kind = "Store") THEN TRUE ELSE (IF (kind = "BackingStoreUnavailable") THEN TRUE ELSE (IF (kind = "NamespaceAssignmentRequired") THEN TRUE ELSE (IF (kind = "SchemaMismatch") THEN TRUE ELSE (IF (kind = "AttentionMarkNotMade") THEN TRUE ELSE (kind = "CommitNotKnown"))))))
    /\ phase' = "Completed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyPublicErrorStoreErrorCancelled(kind) ==
    /\ phase = "Cancelled"
    /\ (IF (kind = "Store") THEN TRUE ELSE (IF (kind = "BackingStoreUnavailable") THEN TRUE ELSE (IF (kind = "NamespaceAssignmentRequired") THEN TRUE ELSE (IF (kind = "SchemaMismatch") THEN TRUE ELSE (IF (kind = "AttentionMarkNotMade") THEN TRUE ELSE (kind = "CommitNotKnown"))))))
    /\ phase' = "Cancelled"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyPublicErrorStoreErrorFailed(kind) ==
    /\ phase = "Failed"
    /\ (IF (kind = "Store") THEN TRUE ELSE (IF (kind = "BackingStoreUnavailable") THEN TRUE ELSE (IF (kind = "NamespaceAssignmentRequired") THEN TRUE ELSE (IF (kind = "SchemaMismatch") THEN TRUE ELSE (IF (kind = "AttentionMarkNotMade") THEN TRUE ELSE (kind = "CommitNotKnown"))))))
    /\ phase' = "Failed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyTerminalityTerminalCompleted ==
    /\ phase = "Completed"
    /\ phase' = "Completed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyTerminalityTerminalCancelled ==
    /\ phase = "Cancelled"
    /\ phase' = "Cancelled"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyTerminalityTerminalFailed ==
    /\ phase = "Failed"
    /\ phase' = "Failed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyTerminalityLiveAbsent ==
    /\ phase = "Absent"
    /\ phase' = "Absent"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyTerminalityLiveOpen ==
    /\ phase = "Open"
    /\ phase' = "Open"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyTerminalityLiveInProgress ==
    /\ phase = "InProgress"
    /\ phase' = "InProgress"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyTerminalityLiveBlocked ==
    /\ phase = "Blocked"
    /\ phase' = "Blocked"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyReadinessOpenOpen(now_utc_ms, child_join_satisfied) ==
    /\ phase = "Open"
    /\ phase' = "Open"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyReadinessInProgressInProgress(now_utc_ms, child_join_satisfied) ==
    /\ phase = "InProgress"
    /\ phase' = "InProgress"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyReadinessNotClaimableAbsent(now_utc_ms, child_join_satisfied) ==
    /\ phase = "Absent"
    /\ phase' = "Absent"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyReadinessNotClaimableBlocked(now_utc_ms, child_join_satisfied) ==
    /\ phase = "Blocked"
    /\ phase' = "Blocked"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyReadinessNotClaimableCompleted(now_utc_ms, child_join_satisfied) ==
    /\ phase = "Completed"
    /\ phase' = "Completed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyReadinessNotClaimableCancelled(now_utc_ms, child_join_satisfied) ==
    /\ phase = "Cancelled"
    /\ phase' = "Cancelled"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyReadinessNotClaimableFailed(now_utc_ms, child_join_satisfied) ==
    /\ phase = "Failed"
    /\ phase' = "Failed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyChildJoinAbsent(active_child_count, failed_child_count, cancelled_child_count) ==
    /\ phase = "Absent"
    /\ phase' = "Absent"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyChildJoinOpen(active_child_count, failed_child_count, cancelled_child_count) ==
    /\ phase = "Open"
    /\ phase' = "Open"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyChildJoinInProgress(active_child_count, failed_child_count, cancelled_child_count) ==
    /\ phase = "InProgress"
    /\ phase' = "InProgress"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyChildJoinBlocked(active_child_count, failed_child_count, cancelled_child_count) ==
    /\ phase = "Blocked"
    /\ phase' = "Blocked"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyChildJoinCompleted(active_child_count, failed_child_count, cancelled_child_count) ==
    /\ phase = "Completed"
    /\ phase' = "Completed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyChildJoinCancelled(active_child_count, failed_child_count, cancelled_child_count) ==
    /\ phase = "Cancelled"
    /\ phase' = "Cancelled"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyChildJoinFailed(active_child_count, failed_child_count, cancelled_child_count) ==
    /\ phase = "Failed"
    /\ phase' = "Failed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyBlockerSatisfactionAbsent(blocker_present, blocker_lifecycle_phase) ==
    /\ phase = "Absent"
    /\ phase' = "Absent"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyBlockerSatisfactionOpen(blocker_present, blocker_lifecycle_phase) ==
    /\ phase = "Open"
    /\ phase' = "Open"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyBlockerSatisfactionInProgress(blocker_present, blocker_lifecycle_phase) ==
    /\ phase = "InProgress"
    /\ phase' = "InProgress"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyBlockerSatisfactionBlocked(blocker_present, blocker_lifecycle_phase) ==
    /\ phase = "Blocked"
    /\ phase' = "Blocked"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyBlockerSatisfactionCompleted(blocker_present, blocker_lifecycle_phase) ==
    /\ phase = "Completed"
    /\ phase' = "Completed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyBlockerSatisfactionCancelled(blocker_present, blocker_lifecycle_phase) ==
    /\ phase = "Cancelled"
    /\ phase' = "Cancelled"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyBlockerSatisfactionFailed(blocker_present, blocker_lifecycle_phase) ==
    /\ phase = "Failed"
    /\ phase' = "Failed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyCreateStatusAdmissionOpenAbsent(requested_status) ==
    /\ phase = "Absent"
    /\ (requested_status = "Open")
    /\ phase' = "Absent"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyCreateStatusAdmissionOpenOpen(requested_status) ==
    /\ phase = "Open"
    /\ (requested_status = "Open")
    /\ phase' = "Open"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyCreateStatusAdmissionOpenInProgress(requested_status) ==
    /\ phase = "InProgress"
    /\ (requested_status = "Open")
    /\ phase' = "InProgress"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyCreateStatusAdmissionOpenBlocked(requested_status) ==
    /\ phase = "Blocked"
    /\ (requested_status = "Open")
    /\ phase' = "Blocked"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyCreateStatusAdmissionOpenCompleted(requested_status) ==
    /\ phase = "Completed"
    /\ (requested_status = "Open")
    /\ phase' = "Completed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyCreateStatusAdmissionOpenCancelled(requested_status) ==
    /\ phase = "Cancelled"
    /\ (requested_status = "Open")
    /\ phase' = "Cancelled"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyCreateStatusAdmissionOpenFailed(requested_status) ==
    /\ phase = "Failed"
    /\ (requested_status = "Open")
    /\ phase' = "Failed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyCreateStatusAdmissionBlockedAbsent(requested_status) ==
    /\ phase = "Absent"
    /\ (requested_status = "Blocked")
    /\ phase' = "Absent"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyCreateStatusAdmissionBlockedOpen(requested_status) ==
    /\ phase = "Open"
    /\ (requested_status = "Blocked")
    /\ phase' = "Open"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyCreateStatusAdmissionBlockedInProgress(requested_status) ==
    /\ phase = "InProgress"
    /\ (requested_status = "Blocked")
    /\ phase' = "InProgress"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyCreateStatusAdmissionBlockedBlocked(requested_status) ==
    /\ phase = "Blocked"
    /\ (requested_status = "Blocked")
    /\ phase' = "Blocked"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyCreateStatusAdmissionBlockedCompleted(requested_status) ==
    /\ phase = "Completed"
    /\ (requested_status = "Blocked")
    /\ phase' = "Completed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyCreateStatusAdmissionBlockedCancelled(requested_status) ==
    /\ phase = "Cancelled"
    /\ (requested_status = "Blocked")
    /\ phase' = "Cancelled"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyCreateStatusAdmissionBlockedFailed(requested_status) ==
    /\ phase = "Failed"
    /\ (requested_status = "Blocked")
    /\ phase' = "Failed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyCreateStatusAdmissionDeniedAbsentAbsent(requested_status) ==
    /\ phase = "Absent"
    /\ (requested_status = "Absent")
    /\ phase' = "Absent"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyCreateStatusAdmissionDeniedAbsentOpen(requested_status) ==
    /\ phase = "Open"
    /\ (requested_status = "Absent")
    /\ phase' = "Open"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyCreateStatusAdmissionDeniedAbsentInProgress(requested_status) ==
    /\ phase = "InProgress"
    /\ (requested_status = "Absent")
    /\ phase' = "InProgress"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyCreateStatusAdmissionDeniedAbsentBlocked(requested_status) ==
    /\ phase = "Blocked"
    /\ (requested_status = "Absent")
    /\ phase' = "Blocked"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyCreateStatusAdmissionDeniedAbsentCompleted(requested_status) ==
    /\ phase = "Completed"
    /\ (requested_status = "Absent")
    /\ phase' = "Completed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyCreateStatusAdmissionDeniedAbsentCancelled(requested_status) ==
    /\ phase = "Cancelled"
    /\ (requested_status = "Absent")
    /\ phase' = "Cancelled"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyCreateStatusAdmissionDeniedAbsentFailed(requested_status) ==
    /\ phase = "Failed"
    /\ (requested_status = "Absent")
    /\ phase' = "Failed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyCreateStatusAdmissionDeniedInProgressAbsent(requested_status) ==
    /\ phase = "Absent"
    /\ (requested_status = "InProgress")
    /\ phase' = "Absent"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyCreateStatusAdmissionDeniedInProgressOpen(requested_status) ==
    /\ phase = "Open"
    /\ (requested_status = "InProgress")
    /\ phase' = "Open"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyCreateStatusAdmissionDeniedInProgressInProgress(requested_status) ==
    /\ phase = "InProgress"
    /\ (requested_status = "InProgress")
    /\ phase' = "InProgress"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyCreateStatusAdmissionDeniedInProgressBlocked(requested_status) ==
    /\ phase = "Blocked"
    /\ (requested_status = "InProgress")
    /\ phase' = "Blocked"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyCreateStatusAdmissionDeniedInProgressCompleted(requested_status) ==
    /\ phase = "Completed"
    /\ (requested_status = "InProgress")
    /\ phase' = "Completed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyCreateStatusAdmissionDeniedInProgressCancelled(requested_status) ==
    /\ phase = "Cancelled"
    /\ (requested_status = "InProgress")
    /\ phase' = "Cancelled"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyCreateStatusAdmissionDeniedInProgressFailed(requested_status) ==
    /\ phase = "Failed"
    /\ (requested_status = "InProgress")
    /\ phase' = "Failed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyCreateStatusAdmissionDeniedCompletedAbsent(requested_status) ==
    /\ phase = "Absent"
    /\ (requested_status = "Completed")
    /\ phase' = "Absent"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyCreateStatusAdmissionDeniedCompletedOpen(requested_status) ==
    /\ phase = "Open"
    /\ (requested_status = "Completed")
    /\ phase' = "Open"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyCreateStatusAdmissionDeniedCompletedInProgress(requested_status) ==
    /\ phase = "InProgress"
    /\ (requested_status = "Completed")
    /\ phase' = "InProgress"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyCreateStatusAdmissionDeniedCompletedBlocked(requested_status) ==
    /\ phase = "Blocked"
    /\ (requested_status = "Completed")
    /\ phase' = "Blocked"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyCreateStatusAdmissionDeniedCompletedCompleted(requested_status) ==
    /\ phase = "Completed"
    /\ (requested_status = "Completed")
    /\ phase' = "Completed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyCreateStatusAdmissionDeniedCompletedCancelled(requested_status) ==
    /\ phase = "Cancelled"
    /\ (requested_status = "Completed")
    /\ phase' = "Cancelled"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyCreateStatusAdmissionDeniedCompletedFailed(requested_status) ==
    /\ phase = "Failed"
    /\ (requested_status = "Completed")
    /\ phase' = "Failed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyCreateStatusAdmissionDeniedCancelledAbsent(requested_status) ==
    /\ phase = "Absent"
    /\ (requested_status = "Cancelled")
    /\ phase' = "Absent"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyCreateStatusAdmissionDeniedCancelledOpen(requested_status) ==
    /\ phase = "Open"
    /\ (requested_status = "Cancelled")
    /\ phase' = "Open"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyCreateStatusAdmissionDeniedCancelledInProgress(requested_status) ==
    /\ phase = "InProgress"
    /\ (requested_status = "Cancelled")
    /\ phase' = "InProgress"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyCreateStatusAdmissionDeniedCancelledBlocked(requested_status) ==
    /\ phase = "Blocked"
    /\ (requested_status = "Cancelled")
    /\ phase' = "Blocked"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyCreateStatusAdmissionDeniedCancelledCompleted(requested_status) ==
    /\ phase = "Completed"
    /\ (requested_status = "Cancelled")
    /\ phase' = "Completed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyCreateStatusAdmissionDeniedCancelledCancelled(requested_status) ==
    /\ phase = "Cancelled"
    /\ (requested_status = "Cancelled")
    /\ phase' = "Cancelled"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyCreateStatusAdmissionDeniedCancelledFailed(requested_status) ==
    /\ phase = "Failed"
    /\ (requested_status = "Cancelled")
    /\ phase' = "Failed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyCreateStatusAdmissionDeniedFailedAbsent(requested_status) ==
    /\ phase = "Absent"
    /\ (requested_status = "Failed")
    /\ phase' = "Absent"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyCreateStatusAdmissionDeniedFailedOpen(requested_status) ==
    /\ phase = "Open"
    /\ (requested_status = "Failed")
    /\ phase' = "Open"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyCreateStatusAdmissionDeniedFailedInProgress(requested_status) ==
    /\ phase = "InProgress"
    /\ (requested_status = "Failed")
    /\ phase' = "InProgress"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyCreateStatusAdmissionDeniedFailedBlocked(requested_status) ==
    /\ phase = "Blocked"
    /\ (requested_status = "Failed")
    /\ phase' = "Blocked"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyCreateStatusAdmissionDeniedFailedCompleted(requested_status) ==
    /\ phase = "Completed"
    /\ (requested_status = "Failed")
    /\ phase' = "Completed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyCreateStatusAdmissionDeniedFailedCancelled(requested_status) ==
    /\ phase = "Cancelled"
    /\ (requested_status = "Failed")
    /\ phase' = "Cancelled"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyCreateStatusAdmissionDeniedFailedFailed(requested_status) ==
    /\ phase = "Failed"
    /\ (requested_status = "Failed")
    /\ phase' = "Failed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyCreateCompletionPolicyAdmissionSelfAttestAbsent(arg_completion_policy) ==
    /\ phase = "Absent"
    /\ (arg_completion_policy = "SelfAttest")
    /\ phase' = "Absent"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyCreateCompletionPolicyAdmissionSelfAttestOpen(arg_completion_policy) ==
    /\ phase = "Open"
    /\ (arg_completion_policy = "SelfAttest")
    /\ phase' = "Open"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyCreateCompletionPolicyAdmissionSelfAttestInProgress(arg_completion_policy) ==
    /\ phase = "InProgress"
    /\ (arg_completion_policy = "SelfAttest")
    /\ phase' = "InProgress"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyCreateCompletionPolicyAdmissionSelfAttestBlocked(arg_completion_policy) ==
    /\ phase = "Blocked"
    /\ (arg_completion_policy = "SelfAttest")
    /\ phase' = "Blocked"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyCreateCompletionPolicyAdmissionSelfAttestCompleted(arg_completion_policy) ==
    /\ phase = "Completed"
    /\ (arg_completion_policy = "SelfAttest")
    /\ phase' = "Completed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyCreateCompletionPolicyAdmissionSelfAttestCancelled(arg_completion_policy) ==
    /\ phase = "Cancelled"
    /\ (arg_completion_policy = "SelfAttest")
    /\ phase' = "Cancelled"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyCreateCompletionPolicyAdmissionSelfAttestFailed(arg_completion_policy) ==
    /\ phase = "Failed"
    /\ (arg_completion_policy = "SelfAttest")
    /\ phase' = "Failed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyCreateCompletionPolicyAdmissionHostConfirmedAbsent(arg_completion_policy) ==
    /\ phase = "Absent"
    /\ (arg_completion_policy = "HostConfirmed")
    /\ phase' = "Absent"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyCreateCompletionPolicyAdmissionHostConfirmedOpen(arg_completion_policy) ==
    /\ phase = "Open"
    /\ (arg_completion_policy = "HostConfirmed")
    /\ phase' = "Open"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyCreateCompletionPolicyAdmissionHostConfirmedInProgress(arg_completion_policy) ==
    /\ phase = "InProgress"
    /\ (arg_completion_policy = "HostConfirmed")
    /\ phase' = "InProgress"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyCreateCompletionPolicyAdmissionHostConfirmedBlocked(arg_completion_policy) ==
    /\ phase = "Blocked"
    /\ (arg_completion_policy = "HostConfirmed")
    /\ phase' = "Blocked"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyCreateCompletionPolicyAdmissionHostConfirmedCompleted(arg_completion_policy) ==
    /\ phase = "Completed"
    /\ (arg_completion_policy = "HostConfirmed")
    /\ phase' = "Completed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyCreateCompletionPolicyAdmissionHostConfirmedCancelled(arg_completion_policy) ==
    /\ phase = "Cancelled"
    /\ (arg_completion_policy = "HostConfirmed")
    /\ phase' = "Cancelled"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyCreateCompletionPolicyAdmissionHostConfirmedFailed(arg_completion_policy) ==
    /\ phase = "Failed"
    /\ (arg_completion_policy = "HostConfirmed")
    /\ phase' = "Failed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyCreateCompletionPolicyAdmissionPrincipalConfirmedAbsent(arg_completion_policy) ==
    /\ phase = "Absent"
    /\ (arg_completion_policy = "PrincipalConfirmed")
    /\ phase' = "Absent"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyCreateCompletionPolicyAdmissionPrincipalConfirmedOpen(arg_completion_policy) ==
    /\ phase = "Open"
    /\ (arg_completion_policy = "PrincipalConfirmed")
    /\ phase' = "Open"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyCreateCompletionPolicyAdmissionPrincipalConfirmedInProgress(arg_completion_policy) ==
    /\ phase = "InProgress"
    /\ (arg_completion_policy = "PrincipalConfirmed")
    /\ phase' = "InProgress"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyCreateCompletionPolicyAdmissionPrincipalConfirmedBlocked(arg_completion_policy) ==
    /\ phase = "Blocked"
    /\ (arg_completion_policy = "PrincipalConfirmed")
    /\ phase' = "Blocked"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyCreateCompletionPolicyAdmissionPrincipalConfirmedCompleted(arg_completion_policy) ==
    /\ phase = "Completed"
    /\ (arg_completion_policy = "PrincipalConfirmed")
    /\ phase' = "Completed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyCreateCompletionPolicyAdmissionPrincipalConfirmedCancelled(arg_completion_policy) ==
    /\ phase = "Cancelled"
    /\ (arg_completion_policy = "PrincipalConfirmed")
    /\ phase' = "Cancelled"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyCreateCompletionPolicyAdmissionPrincipalConfirmedFailed(arg_completion_policy) ==
    /\ phase = "Failed"
    /\ (arg_completion_policy = "PrincipalConfirmed")
    /\ phase' = "Failed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyCreateCompletionPolicyAdmissionSupervisorAbsent(arg_completion_policy) ==
    /\ phase = "Absent"
    /\ (arg_completion_policy = "Supervisor")
    /\ phase' = "Absent"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyCreateCompletionPolicyAdmissionSupervisorOpen(arg_completion_policy) ==
    /\ phase = "Open"
    /\ (arg_completion_policy = "Supervisor")
    /\ phase' = "Open"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyCreateCompletionPolicyAdmissionSupervisorInProgress(arg_completion_policy) ==
    /\ phase = "InProgress"
    /\ (arg_completion_policy = "Supervisor")
    /\ phase' = "InProgress"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyCreateCompletionPolicyAdmissionSupervisorBlocked(arg_completion_policy) ==
    /\ phase = "Blocked"
    /\ (arg_completion_policy = "Supervisor")
    /\ phase' = "Blocked"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyCreateCompletionPolicyAdmissionSupervisorCompleted(arg_completion_policy) ==
    /\ phase = "Completed"
    /\ (arg_completion_policy = "Supervisor")
    /\ phase' = "Completed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyCreateCompletionPolicyAdmissionSupervisorCancelled(arg_completion_policy) ==
    /\ phase = "Cancelled"
    /\ (arg_completion_policy = "Supervisor")
    /\ phase' = "Cancelled"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyCreateCompletionPolicyAdmissionSupervisorFailed(arg_completion_policy) ==
    /\ phase = "Failed"
    /\ (arg_completion_policy = "Supervisor")
    /\ phase' = "Failed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyCreateCompletionPolicyAdmissionReviewerQuorumAbsent(arg_completion_policy) ==
    /\ phase = "Absent"
    /\ (arg_completion_policy = "ReviewerQuorum")
    /\ phase' = "Absent"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyCreateCompletionPolicyAdmissionReviewerQuorumOpen(arg_completion_policy) ==
    /\ phase = "Open"
    /\ (arg_completion_policy = "ReviewerQuorum")
    /\ phase' = "Open"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyCreateCompletionPolicyAdmissionReviewerQuorumInProgress(arg_completion_policy) ==
    /\ phase = "InProgress"
    /\ (arg_completion_policy = "ReviewerQuorum")
    /\ phase' = "InProgress"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyCreateCompletionPolicyAdmissionReviewerQuorumBlocked(arg_completion_policy) ==
    /\ phase = "Blocked"
    /\ (arg_completion_policy = "ReviewerQuorum")
    /\ phase' = "Blocked"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyCreateCompletionPolicyAdmissionReviewerQuorumCompleted(arg_completion_policy) ==
    /\ phase = "Completed"
    /\ (arg_completion_policy = "ReviewerQuorum")
    /\ phase' = "Completed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyCreateCompletionPolicyAdmissionReviewerQuorumCancelled(arg_completion_policy) ==
    /\ phase = "Cancelled"
    /\ (arg_completion_policy = "ReviewerQuorum")
    /\ phase' = "Cancelled"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyCreateCompletionPolicyAdmissionReviewerQuorumFailed(arg_completion_policy) ==
    /\ phase = "Failed"
    /\ (arg_completion_policy = "ReviewerQuorum")
    /\ phase' = "Failed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyCloseStatusAdmissionCompletedAbsent(requested_status) ==
    /\ phase = "Absent"
    /\ (requested_status = "Completed")
    /\ phase' = "Absent"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyCloseStatusAdmissionCompletedOpen(requested_status) ==
    /\ phase = "Open"
    /\ (requested_status = "Completed")
    /\ phase' = "Open"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyCloseStatusAdmissionCompletedInProgress(requested_status) ==
    /\ phase = "InProgress"
    /\ (requested_status = "Completed")
    /\ phase' = "InProgress"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyCloseStatusAdmissionCompletedBlocked(requested_status) ==
    /\ phase = "Blocked"
    /\ (requested_status = "Completed")
    /\ phase' = "Blocked"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyCloseStatusAdmissionCompletedCompleted(requested_status) ==
    /\ phase = "Completed"
    /\ (requested_status = "Completed")
    /\ phase' = "Completed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyCloseStatusAdmissionCompletedCancelled(requested_status) ==
    /\ phase = "Cancelled"
    /\ (requested_status = "Completed")
    /\ phase' = "Cancelled"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyCloseStatusAdmissionCompletedFailed(requested_status) ==
    /\ phase = "Failed"
    /\ (requested_status = "Completed")
    /\ phase' = "Failed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyCloseStatusAdmissionCancelledAbsent(requested_status) ==
    /\ phase = "Absent"
    /\ (requested_status = "Cancelled")
    /\ phase' = "Absent"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyCloseStatusAdmissionCancelledOpen(requested_status) ==
    /\ phase = "Open"
    /\ (requested_status = "Cancelled")
    /\ phase' = "Open"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyCloseStatusAdmissionCancelledInProgress(requested_status) ==
    /\ phase = "InProgress"
    /\ (requested_status = "Cancelled")
    /\ phase' = "InProgress"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyCloseStatusAdmissionCancelledBlocked(requested_status) ==
    /\ phase = "Blocked"
    /\ (requested_status = "Cancelled")
    /\ phase' = "Blocked"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyCloseStatusAdmissionCancelledCompleted(requested_status) ==
    /\ phase = "Completed"
    /\ (requested_status = "Cancelled")
    /\ phase' = "Completed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyCloseStatusAdmissionCancelledCancelled(requested_status) ==
    /\ phase = "Cancelled"
    /\ (requested_status = "Cancelled")
    /\ phase' = "Cancelled"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyCloseStatusAdmissionCancelledFailed(requested_status) ==
    /\ phase = "Failed"
    /\ (requested_status = "Cancelled")
    /\ phase' = "Failed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyCloseStatusAdmissionFailedAbsent(requested_status) ==
    /\ phase = "Absent"
    /\ (requested_status = "Failed")
    /\ phase' = "Absent"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyCloseStatusAdmissionFailedOpen(requested_status) ==
    /\ phase = "Open"
    /\ (requested_status = "Failed")
    /\ phase' = "Open"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyCloseStatusAdmissionFailedInProgress(requested_status) ==
    /\ phase = "InProgress"
    /\ (requested_status = "Failed")
    /\ phase' = "InProgress"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyCloseStatusAdmissionFailedBlocked(requested_status) ==
    /\ phase = "Blocked"
    /\ (requested_status = "Failed")
    /\ phase' = "Blocked"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyCloseStatusAdmissionFailedCompleted(requested_status) ==
    /\ phase = "Completed"
    /\ (requested_status = "Failed")
    /\ phase' = "Completed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyCloseStatusAdmissionFailedCancelled(requested_status) ==
    /\ phase = "Cancelled"
    /\ (requested_status = "Failed")
    /\ phase' = "Cancelled"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyCloseStatusAdmissionFailedFailed(requested_status) ==
    /\ phase = "Failed"
    /\ (requested_status = "Failed")
    /\ phase' = "Failed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyCloseStatusAdmissionDeniedAbsentAbsent(requested_status) ==
    /\ phase = "Absent"
    /\ (requested_status = "Absent")
    /\ phase' = "Absent"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyCloseStatusAdmissionDeniedAbsentOpen(requested_status) ==
    /\ phase = "Open"
    /\ (requested_status = "Absent")
    /\ phase' = "Open"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyCloseStatusAdmissionDeniedAbsentInProgress(requested_status) ==
    /\ phase = "InProgress"
    /\ (requested_status = "Absent")
    /\ phase' = "InProgress"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyCloseStatusAdmissionDeniedAbsentBlocked(requested_status) ==
    /\ phase = "Blocked"
    /\ (requested_status = "Absent")
    /\ phase' = "Blocked"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyCloseStatusAdmissionDeniedAbsentCompleted(requested_status) ==
    /\ phase = "Completed"
    /\ (requested_status = "Absent")
    /\ phase' = "Completed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyCloseStatusAdmissionDeniedAbsentCancelled(requested_status) ==
    /\ phase = "Cancelled"
    /\ (requested_status = "Absent")
    /\ phase' = "Cancelled"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyCloseStatusAdmissionDeniedAbsentFailed(requested_status) ==
    /\ phase = "Failed"
    /\ (requested_status = "Absent")
    /\ phase' = "Failed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyCloseStatusAdmissionDeniedOpenAbsent(requested_status) ==
    /\ phase = "Absent"
    /\ (requested_status = "Open")
    /\ phase' = "Absent"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyCloseStatusAdmissionDeniedOpenOpen(requested_status) ==
    /\ phase = "Open"
    /\ (requested_status = "Open")
    /\ phase' = "Open"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyCloseStatusAdmissionDeniedOpenInProgress(requested_status) ==
    /\ phase = "InProgress"
    /\ (requested_status = "Open")
    /\ phase' = "InProgress"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyCloseStatusAdmissionDeniedOpenBlocked(requested_status) ==
    /\ phase = "Blocked"
    /\ (requested_status = "Open")
    /\ phase' = "Blocked"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyCloseStatusAdmissionDeniedOpenCompleted(requested_status) ==
    /\ phase = "Completed"
    /\ (requested_status = "Open")
    /\ phase' = "Completed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyCloseStatusAdmissionDeniedOpenCancelled(requested_status) ==
    /\ phase = "Cancelled"
    /\ (requested_status = "Open")
    /\ phase' = "Cancelled"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyCloseStatusAdmissionDeniedOpenFailed(requested_status) ==
    /\ phase = "Failed"
    /\ (requested_status = "Open")
    /\ phase' = "Failed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyCloseStatusAdmissionDeniedInProgressAbsent(requested_status) ==
    /\ phase = "Absent"
    /\ (requested_status = "InProgress")
    /\ phase' = "Absent"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyCloseStatusAdmissionDeniedInProgressOpen(requested_status) ==
    /\ phase = "Open"
    /\ (requested_status = "InProgress")
    /\ phase' = "Open"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyCloseStatusAdmissionDeniedInProgressInProgress(requested_status) ==
    /\ phase = "InProgress"
    /\ (requested_status = "InProgress")
    /\ phase' = "InProgress"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyCloseStatusAdmissionDeniedInProgressBlocked(requested_status) ==
    /\ phase = "Blocked"
    /\ (requested_status = "InProgress")
    /\ phase' = "Blocked"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyCloseStatusAdmissionDeniedInProgressCompleted(requested_status) ==
    /\ phase = "Completed"
    /\ (requested_status = "InProgress")
    /\ phase' = "Completed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyCloseStatusAdmissionDeniedInProgressCancelled(requested_status) ==
    /\ phase = "Cancelled"
    /\ (requested_status = "InProgress")
    /\ phase' = "Cancelled"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyCloseStatusAdmissionDeniedInProgressFailed(requested_status) ==
    /\ phase = "Failed"
    /\ (requested_status = "InProgress")
    /\ phase' = "Failed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyCloseStatusAdmissionDeniedBlockedAbsent(requested_status) ==
    /\ phase = "Absent"
    /\ (requested_status = "Blocked")
    /\ phase' = "Absent"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyCloseStatusAdmissionDeniedBlockedOpen(requested_status) ==
    /\ phase = "Open"
    /\ (requested_status = "Blocked")
    /\ phase' = "Open"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyCloseStatusAdmissionDeniedBlockedInProgress(requested_status) ==
    /\ phase = "InProgress"
    /\ (requested_status = "Blocked")
    /\ phase' = "InProgress"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyCloseStatusAdmissionDeniedBlockedBlocked(requested_status) ==
    /\ phase = "Blocked"
    /\ (requested_status = "Blocked")
    /\ phase' = "Blocked"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyCloseStatusAdmissionDeniedBlockedCompleted(requested_status) ==
    /\ phase = "Completed"
    /\ (requested_status = "Blocked")
    /\ phase' = "Completed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyCloseStatusAdmissionDeniedBlockedCancelled(requested_status) ==
    /\ phase = "Cancelled"
    /\ (requested_status = "Blocked")
    /\ phase' = "Cancelled"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyCloseStatusAdmissionDeniedBlockedFailed(requested_status) ==
    /\ phase = "Failed"
    /\ (requested_status = "Blocked")
    /\ phase' = "Failed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyPublicConfirmationAdmissionSelfAttestAbsent(arg_completion_policy) ==
    /\ phase = "Absent"
    /\ (arg_completion_policy = "SelfAttest")
    /\ phase' = "Absent"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyPublicConfirmationAdmissionSelfAttestOpen(arg_completion_policy) ==
    /\ phase = "Open"
    /\ (arg_completion_policy = "SelfAttest")
    /\ phase' = "Open"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyPublicConfirmationAdmissionSelfAttestInProgress(arg_completion_policy) ==
    /\ phase = "InProgress"
    /\ (arg_completion_policy = "SelfAttest")
    /\ phase' = "InProgress"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyPublicConfirmationAdmissionSelfAttestBlocked(arg_completion_policy) ==
    /\ phase = "Blocked"
    /\ (arg_completion_policy = "SelfAttest")
    /\ phase' = "Blocked"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyPublicConfirmationAdmissionSelfAttestCompleted(arg_completion_policy) ==
    /\ phase = "Completed"
    /\ (arg_completion_policy = "SelfAttest")
    /\ phase' = "Completed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyPublicConfirmationAdmissionSelfAttestCancelled(arg_completion_policy) ==
    /\ phase = "Cancelled"
    /\ (arg_completion_policy = "SelfAttest")
    /\ phase' = "Cancelled"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyPublicConfirmationAdmissionSelfAttestFailed(arg_completion_policy) ==
    /\ phase = "Failed"
    /\ (arg_completion_policy = "SelfAttest")
    /\ phase' = "Failed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyPublicConfirmationAdmissionHostConfirmedAbsent(arg_completion_policy) ==
    /\ phase = "Absent"
    /\ (arg_completion_policy = "HostConfirmed")
    /\ phase' = "Absent"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyPublicConfirmationAdmissionHostConfirmedOpen(arg_completion_policy) ==
    /\ phase = "Open"
    /\ (arg_completion_policy = "HostConfirmed")
    /\ phase' = "Open"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyPublicConfirmationAdmissionHostConfirmedInProgress(arg_completion_policy) ==
    /\ phase = "InProgress"
    /\ (arg_completion_policy = "HostConfirmed")
    /\ phase' = "InProgress"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyPublicConfirmationAdmissionHostConfirmedBlocked(arg_completion_policy) ==
    /\ phase = "Blocked"
    /\ (arg_completion_policy = "HostConfirmed")
    /\ phase' = "Blocked"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyPublicConfirmationAdmissionHostConfirmedCompleted(arg_completion_policy) ==
    /\ phase = "Completed"
    /\ (arg_completion_policy = "HostConfirmed")
    /\ phase' = "Completed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyPublicConfirmationAdmissionHostConfirmedCancelled(arg_completion_policy) ==
    /\ phase = "Cancelled"
    /\ (arg_completion_policy = "HostConfirmed")
    /\ phase' = "Cancelled"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyPublicConfirmationAdmissionHostConfirmedFailed(arg_completion_policy) ==
    /\ phase = "Failed"
    /\ (arg_completion_policy = "HostConfirmed")
    /\ phase' = "Failed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyPublicConfirmationAdmissionPrincipalConfirmedAbsent(arg_completion_policy) ==
    /\ phase = "Absent"
    /\ (arg_completion_policy = "PrincipalConfirmed")
    /\ phase' = "Absent"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyPublicConfirmationAdmissionPrincipalConfirmedOpen(arg_completion_policy) ==
    /\ phase = "Open"
    /\ (arg_completion_policy = "PrincipalConfirmed")
    /\ phase' = "Open"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyPublicConfirmationAdmissionPrincipalConfirmedInProgress(arg_completion_policy) ==
    /\ phase = "InProgress"
    /\ (arg_completion_policy = "PrincipalConfirmed")
    /\ phase' = "InProgress"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyPublicConfirmationAdmissionPrincipalConfirmedBlocked(arg_completion_policy) ==
    /\ phase = "Blocked"
    /\ (arg_completion_policy = "PrincipalConfirmed")
    /\ phase' = "Blocked"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyPublicConfirmationAdmissionPrincipalConfirmedCompleted(arg_completion_policy) ==
    /\ phase = "Completed"
    /\ (arg_completion_policy = "PrincipalConfirmed")
    /\ phase' = "Completed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyPublicConfirmationAdmissionPrincipalConfirmedCancelled(arg_completion_policy) ==
    /\ phase = "Cancelled"
    /\ (arg_completion_policy = "PrincipalConfirmed")
    /\ phase' = "Cancelled"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyPublicConfirmationAdmissionPrincipalConfirmedFailed(arg_completion_policy) ==
    /\ phase = "Failed"
    /\ (arg_completion_policy = "PrincipalConfirmed")
    /\ phase' = "Failed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyPublicConfirmationAdmissionSupervisorAbsent(arg_completion_policy) ==
    /\ phase = "Absent"
    /\ (arg_completion_policy = "Supervisor")
    /\ phase' = "Absent"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyPublicConfirmationAdmissionSupervisorOpen(arg_completion_policy) ==
    /\ phase = "Open"
    /\ (arg_completion_policy = "Supervisor")
    /\ phase' = "Open"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyPublicConfirmationAdmissionSupervisorInProgress(arg_completion_policy) ==
    /\ phase = "InProgress"
    /\ (arg_completion_policy = "Supervisor")
    /\ phase' = "InProgress"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyPublicConfirmationAdmissionSupervisorBlocked(arg_completion_policy) ==
    /\ phase = "Blocked"
    /\ (arg_completion_policy = "Supervisor")
    /\ phase' = "Blocked"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyPublicConfirmationAdmissionSupervisorCompleted(arg_completion_policy) ==
    /\ phase = "Completed"
    /\ (arg_completion_policy = "Supervisor")
    /\ phase' = "Completed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyPublicConfirmationAdmissionSupervisorCancelled(arg_completion_policy) ==
    /\ phase = "Cancelled"
    /\ (arg_completion_policy = "Supervisor")
    /\ phase' = "Cancelled"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyPublicConfirmationAdmissionSupervisorFailed(arg_completion_policy) ==
    /\ phase = "Failed"
    /\ (arg_completion_policy = "Supervisor")
    /\ phase' = "Failed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyPublicConfirmationAdmissionReviewerQuorumAbsent(arg_completion_policy) ==
    /\ phase = "Absent"
    /\ (arg_completion_policy = "ReviewerQuorum")
    /\ phase' = "Absent"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyPublicConfirmationAdmissionReviewerQuorumOpen(arg_completion_policy) ==
    /\ phase = "Open"
    /\ (arg_completion_policy = "ReviewerQuorum")
    /\ phase' = "Open"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyPublicConfirmationAdmissionReviewerQuorumInProgress(arg_completion_policy) ==
    /\ phase = "InProgress"
    /\ (arg_completion_policy = "ReviewerQuorum")
    /\ phase' = "InProgress"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyPublicConfirmationAdmissionReviewerQuorumBlocked(arg_completion_policy) ==
    /\ phase = "Blocked"
    /\ (arg_completion_policy = "ReviewerQuorum")
    /\ phase' = "Blocked"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyPublicConfirmationAdmissionReviewerQuorumCompleted(arg_completion_policy) ==
    /\ phase = "Completed"
    /\ (arg_completion_policy = "ReviewerQuorum")
    /\ phase' = "Completed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyPublicConfirmationAdmissionReviewerQuorumCancelled(arg_completion_policy) ==
    /\ phase = "Cancelled"
    /\ (arg_completion_policy = "ReviewerQuorum")
    /\ phase' = "Cancelled"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyPublicConfirmationAdmissionReviewerQuorumFailed(arg_completion_policy) ==
    /\ phase = "Failed"
    /\ (arg_completion_policy = "ReviewerQuorum")
    /\ phase' = "Failed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyCompletionPolicyMutationAdmissionUnchangedAbsent(requested_completion_policy, requested_completion_supervisor_owner_key, requested_completion_reviewer_quorum_threshold) ==
    /\ phase = "Absent"
    /\ ((requested_completion_policy = completion_policy) /\ (requested_completion_supervisor_owner_key = completion_supervisor_owner_key) /\ (requested_completion_reviewer_quorum_threshold = completion_reviewer_quorum_threshold))
    /\ phase' = "Absent"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyCompletionPolicyMutationAdmissionUnchangedOpen(requested_completion_policy, requested_completion_supervisor_owner_key, requested_completion_reviewer_quorum_threshold) ==
    /\ phase = "Open"
    /\ ((requested_completion_policy = completion_policy) /\ (requested_completion_supervisor_owner_key = completion_supervisor_owner_key) /\ (requested_completion_reviewer_quorum_threshold = completion_reviewer_quorum_threshold))
    /\ phase' = "Open"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyCompletionPolicyMutationAdmissionUnchangedInProgress(requested_completion_policy, requested_completion_supervisor_owner_key, requested_completion_reviewer_quorum_threshold) ==
    /\ phase = "InProgress"
    /\ ((requested_completion_policy = completion_policy) /\ (requested_completion_supervisor_owner_key = completion_supervisor_owner_key) /\ (requested_completion_reviewer_quorum_threshold = completion_reviewer_quorum_threshold))
    /\ phase' = "InProgress"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyCompletionPolicyMutationAdmissionUnchangedBlocked(requested_completion_policy, requested_completion_supervisor_owner_key, requested_completion_reviewer_quorum_threshold) ==
    /\ phase = "Blocked"
    /\ ((requested_completion_policy = completion_policy) /\ (requested_completion_supervisor_owner_key = completion_supervisor_owner_key) /\ (requested_completion_reviewer_quorum_threshold = completion_reviewer_quorum_threshold))
    /\ phase' = "Blocked"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyCompletionPolicyMutationAdmissionUnchangedCompleted(requested_completion_policy, requested_completion_supervisor_owner_key, requested_completion_reviewer_quorum_threshold) ==
    /\ phase = "Completed"
    /\ ((requested_completion_policy = completion_policy) /\ (requested_completion_supervisor_owner_key = completion_supervisor_owner_key) /\ (requested_completion_reviewer_quorum_threshold = completion_reviewer_quorum_threshold))
    /\ phase' = "Completed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyCompletionPolicyMutationAdmissionUnchangedCancelled(requested_completion_policy, requested_completion_supervisor_owner_key, requested_completion_reviewer_quorum_threshold) ==
    /\ phase = "Cancelled"
    /\ ((requested_completion_policy = completion_policy) /\ (requested_completion_supervisor_owner_key = completion_supervisor_owner_key) /\ (requested_completion_reviewer_quorum_threshold = completion_reviewer_quorum_threshold))
    /\ phase' = "Cancelled"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyCompletionPolicyMutationAdmissionUnchangedFailed(requested_completion_policy, requested_completion_supervisor_owner_key, requested_completion_reviewer_quorum_threshold) ==
    /\ phase = "Failed"
    /\ ((requested_completion_policy = completion_policy) /\ (requested_completion_supervisor_owner_key = completion_supervisor_owner_key) /\ (requested_completion_reviewer_quorum_threshold = completion_reviewer_quorum_threshold))
    /\ phase' = "Failed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyCompletionPolicyMutationAdmissionChangedAbsent(requested_completion_policy, requested_completion_supervisor_owner_key, requested_completion_reviewer_quorum_threshold) ==
    /\ phase = "Absent"
    /\ (IF (requested_completion_policy # completion_policy) THEN TRUE ELSE (IF (requested_completion_supervisor_owner_key # completion_supervisor_owner_key) THEN TRUE ELSE (requested_completion_reviewer_quorum_threshold # completion_reviewer_quorum_threshold)))
    /\ phase' = "Absent"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyCompletionPolicyMutationAdmissionChangedOpen(requested_completion_policy, requested_completion_supervisor_owner_key, requested_completion_reviewer_quorum_threshold) ==
    /\ phase = "Open"
    /\ (IF (requested_completion_policy # completion_policy) THEN TRUE ELSE (IF (requested_completion_supervisor_owner_key # completion_supervisor_owner_key) THEN TRUE ELSE (requested_completion_reviewer_quorum_threshold # completion_reviewer_quorum_threshold)))
    /\ phase' = "Open"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyCompletionPolicyMutationAdmissionChangedInProgress(requested_completion_policy, requested_completion_supervisor_owner_key, requested_completion_reviewer_quorum_threshold) ==
    /\ phase = "InProgress"
    /\ (IF (requested_completion_policy # completion_policy) THEN TRUE ELSE (IF (requested_completion_supervisor_owner_key # completion_supervisor_owner_key) THEN TRUE ELSE (requested_completion_reviewer_quorum_threshold # completion_reviewer_quorum_threshold)))
    /\ phase' = "InProgress"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyCompletionPolicyMutationAdmissionChangedBlocked(requested_completion_policy, requested_completion_supervisor_owner_key, requested_completion_reviewer_quorum_threshold) ==
    /\ phase = "Blocked"
    /\ (IF (requested_completion_policy # completion_policy) THEN TRUE ELSE (IF (requested_completion_supervisor_owner_key # completion_supervisor_owner_key) THEN TRUE ELSE (requested_completion_reviewer_quorum_threshold # completion_reviewer_quorum_threshold)))
    /\ phase' = "Blocked"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyCompletionPolicyMutationAdmissionChangedCompleted(requested_completion_policy, requested_completion_supervisor_owner_key, requested_completion_reviewer_quorum_threshold) ==
    /\ phase = "Completed"
    /\ (IF (requested_completion_policy # completion_policy) THEN TRUE ELSE (IF (requested_completion_supervisor_owner_key # completion_supervisor_owner_key) THEN TRUE ELSE (requested_completion_reviewer_quorum_threshold # completion_reviewer_quorum_threshold)))
    /\ phase' = "Completed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyCompletionPolicyMutationAdmissionChangedCancelled(requested_completion_policy, requested_completion_supervisor_owner_key, requested_completion_reviewer_quorum_threshold) ==
    /\ phase = "Cancelled"
    /\ (IF (requested_completion_policy # completion_policy) THEN TRUE ELSE (IF (requested_completion_supervisor_owner_key # completion_supervisor_owner_key) THEN TRUE ELSE (requested_completion_reviewer_quorum_threshold # completion_reviewer_quorum_threshold)))
    /\ phase' = "Cancelled"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyCompletionPolicyMutationAdmissionChangedFailed(requested_completion_policy, requested_completion_supervisor_owner_key, requested_completion_reviewer_quorum_threshold) ==
    /\ phase = "Failed"
    /\ (IF (requested_completion_policy # completion_policy) THEN TRUE ELSE (IF (requested_completion_supervisor_owner_key # completion_supervisor_owner_key) THEN TRUE ELSE (requested_completion_reviewer_quorum_threshold # completion_reviewer_quorum_threshold)))
    /\ phase' = "Failed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyConfirmationAdmissionPrincipalRequiredAbsent(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind) ==
    /\ phase = "Absent"
    /\ confirmation_denies_principal_required(arg_completion_policy, requested_principal_owner_key)
    /\ phase' = "Absent"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyConfirmationAdmissionPrincipalRequiredOpen(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind) ==
    /\ phase = "Open"
    /\ confirmation_denies_principal_required(arg_completion_policy, requested_principal_owner_key)
    /\ phase' = "Open"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyConfirmationAdmissionPrincipalRequiredInProgress(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind) ==
    /\ phase = "InProgress"
    /\ confirmation_denies_principal_required(arg_completion_policy, requested_principal_owner_key)
    /\ phase' = "InProgress"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyConfirmationAdmissionPrincipalRequiredBlocked(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind) ==
    /\ phase = "Blocked"
    /\ confirmation_denies_principal_required(arg_completion_policy, requested_principal_owner_key)
    /\ phase' = "Blocked"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyConfirmationAdmissionPrincipalRequiredCompleted(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind) ==
    /\ phase = "Completed"
    /\ confirmation_denies_principal_required(arg_completion_policy, requested_principal_owner_key)
    /\ phase' = "Completed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyConfirmationAdmissionPrincipalRequiredCancelled(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind) ==
    /\ phase = "Cancelled"
    /\ confirmation_denies_principal_required(arg_completion_policy, requested_principal_owner_key)
    /\ phase' = "Cancelled"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyConfirmationAdmissionPrincipalRequiredFailed(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind) ==
    /\ phase = "Failed"
    /\ confirmation_denies_principal_required(arg_completion_policy, requested_principal_owner_key)
    /\ phase' = "Failed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyConfirmationAdmissionPrincipalKindMismatchAbsent(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind) ==
    /\ phase = "Absent"
    /\ confirmation_denies_principal_kind_mismatch(arg_completion_policy, requested_principal_owner_key, requested_principal_kind)
    /\ phase' = "Absent"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyConfirmationAdmissionPrincipalKindMismatchOpen(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind) ==
    /\ phase = "Open"
    /\ confirmation_denies_principal_kind_mismatch(arg_completion_policy, requested_principal_owner_key, requested_principal_kind)
    /\ phase' = "Open"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyConfirmationAdmissionPrincipalKindMismatchInProgress(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind) ==
    /\ phase = "InProgress"
    /\ confirmation_denies_principal_kind_mismatch(arg_completion_policy, requested_principal_owner_key, requested_principal_kind)
    /\ phase' = "InProgress"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyConfirmationAdmissionPrincipalKindMismatchBlocked(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind) ==
    /\ phase = "Blocked"
    /\ confirmation_denies_principal_kind_mismatch(arg_completion_policy, requested_principal_owner_key, requested_principal_kind)
    /\ phase' = "Blocked"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyConfirmationAdmissionPrincipalKindMismatchCompleted(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind) ==
    /\ phase = "Completed"
    /\ confirmation_denies_principal_kind_mismatch(arg_completion_policy, requested_principal_owner_key, requested_principal_kind)
    /\ phase' = "Completed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyConfirmationAdmissionPrincipalKindMismatchCancelled(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind) ==
    /\ phase = "Cancelled"
    /\ confirmation_denies_principal_kind_mismatch(arg_completion_policy, requested_principal_owner_key, requested_principal_kind)
    /\ phase' = "Cancelled"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyConfirmationAdmissionPrincipalKindMismatchFailed(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind) ==
    /\ phase = "Failed"
    /\ confirmation_denies_principal_kind_mismatch(arg_completion_policy, requested_principal_owner_key, requested_principal_kind)
    /\ phase' = "Failed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyConfirmationAdmissionSupervisorMismatchAbsent(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind) ==
    /\ phase = "Absent"
    /\ confirmation_denies_supervisor_mismatch(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key)
    /\ phase' = "Absent"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyConfirmationAdmissionSupervisorMismatchOpen(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind) ==
    /\ phase = "Open"
    /\ confirmation_denies_supervisor_mismatch(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key)
    /\ phase' = "Open"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyConfirmationAdmissionSupervisorMismatchInProgress(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind) ==
    /\ phase = "InProgress"
    /\ confirmation_denies_supervisor_mismatch(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key)
    /\ phase' = "InProgress"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyConfirmationAdmissionSupervisorMismatchBlocked(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind) ==
    /\ phase = "Blocked"
    /\ confirmation_denies_supervisor_mismatch(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key)
    /\ phase' = "Blocked"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyConfirmationAdmissionSupervisorMismatchCompleted(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind) ==
    /\ phase = "Completed"
    /\ confirmation_denies_supervisor_mismatch(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key)
    /\ phase' = "Completed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyConfirmationAdmissionSupervisorMismatchCancelled(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind) ==
    /\ phase = "Cancelled"
    /\ confirmation_denies_supervisor_mismatch(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key)
    /\ phase' = "Cancelled"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyConfirmationAdmissionSupervisorMismatchFailed(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind) ==
    /\ phase = "Failed"
    /\ confirmation_denies_supervisor_mismatch(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key)
    /\ phase' = "Failed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyConfirmationAdmissionSelfAttestEmptyAbsent(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind) ==
    /\ phase = "Absent"
    /\ confirmation_denies_self_attest_empty(arg_completion_policy, supplied_evidence_kind)
    /\ phase' = "Absent"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyConfirmationAdmissionSelfAttestEmptyOpen(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind) ==
    /\ phase = "Open"
    /\ confirmation_denies_self_attest_empty(arg_completion_policy, supplied_evidence_kind)
    /\ phase' = "Open"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyConfirmationAdmissionSelfAttestEmptyInProgress(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind) ==
    /\ phase = "InProgress"
    /\ confirmation_denies_self_attest_empty(arg_completion_policy, supplied_evidence_kind)
    /\ phase' = "InProgress"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyConfirmationAdmissionSelfAttestEmptyBlocked(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind) ==
    /\ phase = "Blocked"
    /\ confirmation_denies_self_attest_empty(arg_completion_policy, supplied_evidence_kind)
    /\ phase' = "Blocked"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyConfirmationAdmissionSelfAttestEmptyCompleted(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind) ==
    /\ phase = "Completed"
    /\ confirmation_denies_self_attest_empty(arg_completion_policy, supplied_evidence_kind)
    /\ phase' = "Completed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyConfirmationAdmissionSelfAttestEmptyCancelled(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind) ==
    /\ phase = "Cancelled"
    /\ confirmation_denies_self_attest_empty(arg_completion_policy, supplied_evidence_kind)
    /\ phase' = "Cancelled"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyConfirmationAdmissionSelfAttestEmptyFailed(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind) ==
    /\ phase = "Failed"
    /\ confirmation_denies_self_attest_empty(arg_completion_policy, supplied_evidence_kind)
    /\ phase' = "Failed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyConfirmationAdmissionEvidenceKindAbsent(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind) ==
    /\ phase = "Absent"
    /\ confirmation_denies_evidence_kind(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind)
    /\ phase' = "Absent"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyConfirmationAdmissionEvidenceKindOpen(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind) ==
    /\ phase = "Open"
    /\ confirmation_denies_evidence_kind(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind)
    /\ phase' = "Open"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyConfirmationAdmissionEvidenceKindInProgress(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind) ==
    /\ phase = "InProgress"
    /\ confirmation_denies_evidence_kind(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind)
    /\ phase' = "InProgress"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyConfirmationAdmissionEvidenceKindBlocked(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind) ==
    /\ phase = "Blocked"
    /\ confirmation_denies_evidence_kind(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind)
    /\ phase' = "Blocked"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyConfirmationAdmissionEvidenceKindCompleted(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind) ==
    /\ phase = "Completed"
    /\ confirmation_denies_evidence_kind(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind)
    /\ phase' = "Completed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyConfirmationAdmissionEvidenceKindCancelled(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind) ==
    /\ phase = "Cancelled"
    /\ confirmation_denies_evidence_kind(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind)
    /\ phase' = "Cancelled"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyConfirmationAdmissionEvidenceKindFailed(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind) ==
    /\ phase = "Failed"
    /\ confirmation_denies_evidence_kind(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind)
    /\ phase' = "Failed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyConfirmationAdmissionAdmittedAbsent(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind) ==
    /\ phase = "Absent"
    /\ confirmation_admits(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind)
    /\ phase' = "Absent"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyConfirmationAdmissionAdmittedOpen(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind) ==
    /\ phase = "Open"
    /\ confirmation_admits(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind)
    /\ phase' = "Open"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyConfirmationAdmissionAdmittedInProgress(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind) ==
    /\ phase = "InProgress"
    /\ confirmation_admits(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind)
    /\ phase' = "InProgress"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyConfirmationAdmissionAdmittedBlocked(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind) ==
    /\ phase = "Blocked"
    /\ confirmation_admits(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind)
    /\ phase' = "Blocked"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyConfirmationAdmissionAdmittedCompleted(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind) ==
    /\ phase = "Completed"
    /\ confirmation_admits(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind)
    /\ phase' = "Completed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyConfirmationAdmissionAdmittedCancelled(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind) ==
    /\ phase = "Cancelled"
    /\ confirmation_admits(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind)
    /\ phase' = "Cancelled"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


ClassifyConfirmationAdmissionAdmittedFailed(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind) ==
    /\ phase = "Failed"
    /\ confirmation_admits(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind)
    /\ phase' = "Failed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


CreateOpenRejectedUnpairedAdmission(arg_due_at_utc_ms, arg_not_before_utc_ms, arg_snoozed_until_utc_ms, arg_completion_policy, arg_completion_supervisor_owner_key, arg_completion_reviewer_quorum_threshold, arg_unresolved_blocker_count, arg_failed_child_join_policy, arg_cancelled_child_join_policy, admission_key, admission_request_digest) ==
    /\ phase = "Absent"
    /\ (IF ((admission_key # None) /\ (admission_request_digest = None)) THEN TRUE ELSE ((admission_key = None) /\ (admission_request_digest # None)))
    /\ phase' = "Absent"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


CreateBlockedRejectedUnpairedAdmission(arg_due_at_utc_ms, arg_not_before_utc_ms, arg_snoozed_until_utc_ms, arg_completion_policy, arg_completion_supervisor_owner_key, arg_completion_reviewer_quorum_threshold, arg_unresolved_blocker_count, arg_failed_child_join_policy, arg_cancelled_child_join_policy, admission_key, admission_request_digest) ==
    /\ phase = "Absent"
    /\ (IF ((admission_key # None) /\ (admission_request_digest = None)) THEN TRUE ELSE ((admission_key = None) /\ (admission_request_digest # None)))
    /\ phase' = "Absent"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_08977eb8f64650a5


SetAudienceOpen(expected_revision, arg_audience) ==
    /\ phase = "Open"
    /\ (revision = expected_revision)
    /\ phase' = "Open"
    /\ model_step_count' = model_step_count + 1
    /\ revision' = (revision) + 1
    /\ audience' = arg_audience
    /\ UnchangedFrame_2c72a9c9f706d66e


SetAudienceInProgress(expected_revision, arg_audience) ==
    /\ phase = "InProgress"
    /\ (revision = expected_revision)
    /\ phase' = "InProgress"
    /\ model_step_count' = model_step_count + 1
    /\ revision' = (revision) + 1
    /\ audience' = arg_audience
    /\ UnchangedFrame_2c72a9c9f706d66e


SetAudienceBlocked(expected_revision, arg_audience) ==
    /\ phase = "Blocked"
    /\ (revision = expected_revision)
    /\ phase' = "Blocked"
    /\ model_step_count' = model_step_count + 1
    /\ revision' = (revision) + 1
    /\ audience' = arg_audience
    /\ UnchangedFrame_2c72a9c9f706d66e


SetAudienceCompleted(expected_revision, arg_audience) ==
    /\ phase = "Completed"
    /\ (revision = expected_revision)
    /\ phase' = "Completed"
    /\ model_step_count' = model_step_count + 1
    /\ revision' = (revision) + 1
    /\ audience' = arg_audience
    /\ UnchangedFrame_2c72a9c9f706d66e


SetAudienceCancelled(expected_revision, arg_audience) ==
    /\ phase = "Cancelled"
    /\ (revision = expected_revision)
    /\ phase' = "Cancelled"
    /\ model_step_count' = model_step_count + 1
    /\ revision' = (revision) + 1
    /\ audience' = arg_audience
    /\ UnchangedFrame_2c72a9c9f706d66e


SetAudienceFailed(expected_revision, arg_audience) ==
    /\ phase = "Failed"
    /\ (revision = expected_revision)
    /\ phase' = "Failed"
    /\ model_step_count' = model_step_count + 1
    /\ revision' = (revision) + 1
    /\ audience' = arg_audience
    /\ UnchangedFrame_2c72a9c9f706d66e


Next ==
    \/ (phase = "Absent") /\ \E arg_due_at_utc_ms \in OptionU64Values : \E arg_not_before_utc_ms \in OptionU64Values : \E arg_snoozed_until_utc_ms \in OptionU64Values : \E arg_completion_policy \in WorkCompletionPolicyValues : \E arg_completion_supervisor_owner_key \in OptionWorkOwnerKeyValues : \E arg_completion_reviewer_quorum_threshold \in OptionU64Values : \E arg_unresolved_blocker_count \in 0..2 : \E arg_failed_child_join_policy \in FailedChildJoinPolicyValues : \E arg_cancelled_child_join_policy \in CancelledChildJoinPolicyValues : \E admission_key \in OptionWorkAdmissionKeyRefValues : \E admission_request_digest \in OptionWorkAdmissionDigestRefValues : CreateOpen(arg_due_at_utc_ms, arg_not_before_utc_ms, arg_snoozed_until_utc_ms, arg_completion_policy, arg_completion_supervisor_owner_key, arg_completion_reviewer_quorum_threshold, arg_unresolved_blocker_count, arg_failed_child_join_policy, arg_cancelled_child_join_policy, admission_key, admission_request_digest)
    \/ (phase = "Absent") /\ \E arg_due_at_utc_ms \in OptionU64Values : \E arg_not_before_utc_ms \in OptionU64Values : \E arg_snoozed_until_utc_ms \in OptionU64Values : \E arg_completion_policy \in WorkCompletionPolicyValues : \E arg_completion_supervisor_owner_key \in OptionWorkOwnerKeyValues : \E arg_completion_reviewer_quorum_threshold \in OptionU64Values : \E arg_unresolved_blocker_count \in 0..2 : \E arg_failed_child_join_policy \in FailedChildJoinPolicyValues : \E arg_cancelled_child_join_policy \in CancelledChildJoinPolicyValues : \E admission_key \in OptionWorkAdmissionKeyRefValues : \E admission_request_digest \in OptionWorkAdmissionDigestRefValues : CreateBlocked(arg_due_at_utc_ms, arg_not_before_utc_ms, arg_snoozed_until_utc_ms, arg_completion_policy, arg_completion_supervisor_owner_key, arg_completion_reviewer_quorum_threshold, arg_unresolved_blocker_count, arg_failed_child_join_policy, arg_cancelled_child_join_policy, admission_key, admission_request_digest)
    \/ (phase = "Open") /\ \E expected_revision \in {revision} : \E arg_due_at_utc_ms \in OptionU64Values : \E arg_not_before_utc_ms \in OptionU64Values : \E arg_snoozed_until_utc_ms \in OptionU64Values : \E arg_completion_policy \in WorkCompletionPolicyValues : \E arg_completion_supervisor_owner_key \in OptionWorkOwnerKeyValues : \E arg_completion_reviewer_quorum_threshold \in OptionU64Values : \E arg_unresolved_blocker_count \in 0..2 : UpdateOpen(expected_revision, arg_due_at_utc_ms, arg_not_before_utc_ms, arg_snoozed_until_utc_ms, arg_completion_policy, arg_completion_supervisor_owner_key, arg_completion_reviewer_quorum_threshold, arg_unresolved_blocker_count)
    \/ (phase = "InProgress") /\ \E expected_revision \in {revision} : \E arg_due_at_utc_ms \in OptionU64Values : \E arg_not_before_utc_ms \in OptionU64Values : \E arg_snoozed_until_utc_ms \in OptionU64Values : \E arg_completion_policy \in WorkCompletionPolicyValues : \E arg_completion_supervisor_owner_key \in OptionWorkOwnerKeyValues : \E arg_completion_reviewer_quorum_threshold \in OptionU64Values : \E arg_unresolved_blocker_count \in 0..2 : UpdateInProgress(expected_revision, arg_due_at_utc_ms, arg_not_before_utc_ms, arg_snoozed_until_utc_ms, arg_completion_policy, arg_completion_supervisor_owner_key, arg_completion_reviewer_quorum_threshold, arg_unresolved_blocker_count)
    \/ (phase = "Blocked") /\ \E expected_revision \in {revision} : \E arg_due_at_utc_ms \in OptionU64Values : \E arg_not_before_utc_ms \in OptionU64Values : \E arg_snoozed_until_utc_ms \in OptionU64Values : \E arg_completion_policy \in WorkCompletionPolicyValues : \E arg_completion_supervisor_owner_key \in OptionWorkOwnerKeyValues : \E arg_completion_reviewer_quorum_threshold \in OptionU64Values : \E arg_unresolved_blocker_count \in 0..2 : UpdateBlocked(expected_revision, arg_due_at_utc_ms, arg_not_before_utc_ms, arg_snoozed_until_utc_ms, arg_completion_policy, arg_completion_supervisor_owner_key, arg_completion_reviewer_quorum_threshold, arg_unresolved_blocker_count)
    \/ (phase = "Open") /\ \E expected_revision \in {revision} : \E requested_completion_policy \in WorkCompletionPolicyValues : \E requested_completion_supervisor_owner_key \in OptionWorkOwnerKeyValues : \E requested_completion_reviewer_quorum_threshold \in OptionU64Values : PolicyEscalateOpenAdmitted(expected_revision, requested_completion_policy, requested_completion_supervisor_owner_key, requested_completion_reviewer_quorum_threshold)
    \/ (phase = "Open") /\ \E expected_revision \in {revision} : \E requested_completion_policy \in WorkCompletionPolicyValues : \E requested_completion_supervisor_owner_key \in OptionWorkOwnerKeyValues : \E requested_completion_reviewer_quorum_threshold \in OptionU64Values : PolicyEscalateOpenDenied(expected_revision, requested_completion_policy, requested_completion_supervisor_owner_key, requested_completion_reviewer_quorum_threshold)
    \/ (phase = "InProgress") /\ \E expected_revision \in {revision} : \E requested_completion_policy \in WorkCompletionPolicyValues : \E requested_completion_supervisor_owner_key \in OptionWorkOwnerKeyValues : \E requested_completion_reviewer_quorum_threshold \in OptionU64Values : PolicyEscalateInProgressAdmitted(expected_revision, requested_completion_policy, requested_completion_supervisor_owner_key, requested_completion_reviewer_quorum_threshold)
    \/ (phase = "InProgress") /\ \E expected_revision \in {revision} : \E requested_completion_policy \in WorkCompletionPolicyValues : \E requested_completion_supervisor_owner_key \in OptionWorkOwnerKeyValues : \E requested_completion_reviewer_quorum_threshold \in OptionU64Values : PolicyEscalateInProgressDenied(expected_revision, requested_completion_policy, requested_completion_supervisor_owner_key, requested_completion_reviewer_quorum_threshold)
    \/ (phase = "Blocked") /\ \E expected_revision \in {revision} : \E requested_completion_policy \in WorkCompletionPolicyValues : \E requested_completion_supervisor_owner_key \in OptionWorkOwnerKeyValues : \E requested_completion_reviewer_quorum_threshold \in OptionU64Values : PolicyEscalateBlockedAdmitted(expected_revision, requested_completion_policy, requested_completion_supervisor_owner_key, requested_completion_reviewer_quorum_threshold)
    \/ (phase = "Blocked") /\ \E expected_revision \in {revision} : \E requested_completion_policy \in WorkCompletionPolicyValues : \E requested_completion_supervisor_owner_key \in OptionWorkOwnerKeyValues : \E requested_completion_reviewer_quorum_threshold \in OptionU64Values : PolicyEscalateBlockedDenied(expected_revision, requested_completion_policy, requested_completion_supervisor_owner_key, requested_completion_reviewer_quorum_threshold)
    \/ (phase = "Open") /\ \E expected_revision \in {revision} : \E owner_key \in WorkOwnerKeyValues : \E now_utc_ms \in 0..2 : \E arg_lease_expires_at_utc_ms \in OptionU64Values : ClaimOpen(expected_revision, owner_key, now_utc_ms, arg_lease_expires_at_utc_ms, TRUE)
    \/ (phase = "InProgress") /\ \E expected_revision \in {revision} : \E owner_key \in WorkOwnerKeyValues : \E now_utc_ms \in 0..2 : \E arg_lease_expires_at_utc_ms \in OptionU64Values : ClaimExpiredInProgress(expected_revision, owner_key, now_utc_ms, arg_lease_expires_at_utc_ms, TRUE)
    \/ (phase = "InProgress") /\ \E expected_revision \in {revision} : ReleaseInProgress(expected_revision)
    \/ (phase = "InProgress") /\ \E expected_revision \in {revision} : \E observed_at_utc_ms \in 0..2 : ObserveLeaseExpiryInProgress(expected_revision, observed_at_utc_ms)
    \/ (phase = "Open") /\ \E expected_revision \in {revision} : \E observed_at_utc_ms \in 0..2 : ObserveReadinessOpen(expected_revision, observed_at_utc_ms, TRUE)
    \/ (phase = "Blocked") /\ \E expected_revision \in {revision} : UnblockBlocked(expected_revision)
    \/ (phase = "Open") /\ \E expected_revision \in {revision} : BlockOpen(expected_revision)
    \/ (phase = "InProgress") /\ \E expected_revision \in {revision} : BlockInProgress(expected_revision)
    \/ (phase = "Blocked") /\ \E expected_revision \in {revision} : BlockBlocked(expected_revision)
    \/ (phase = "Open") /\ \E arg_unresolved_blocker_count \in 0..2 : RefreshEligibilityOpen(arg_unresolved_blocker_count)
    \/ (phase = "InProgress") /\ \E arg_unresolved_blocker_count \in 0..2 : RefreshEligibilityInProgress(arg_unresolved_blocker_count)
    \/ (phase = "Blocked") /\ \E arg_unresolved_blocker_count \in 0..2 : RefreshEligibilityBlocked(arg_unresolved_blocker_count)
    \/ (phase = "Absent") /\ \E kind \in WorkEdgeKindValues : \E from_item_key \in WorkItemKeyValues : \E to_item_key \in WorkItemKeyValues : \E edge_key \in WorkEdgeKeyValues : \E reverse_path_key \in WorkDependencyPathKeyValues : ValidateLink(kind, from_item_key, to_item_key, edge_key, reverse_path_key)
    \/ (phase = "Open") /\ \E expected_revision \in {revision} : \E at_utc_ms \in 0..2 : CloseOpenCompleted(expected_revision, at_utc_ms)
    \/ (phase = "InProgress") /\ \E expected_revision \in {revision} : \E at_utc_ms \in 0..2 : CloseInProgressCompleted(expected_revision, at_utc_ms)
    \/ (phase = "Blocked") /\ \E expected_revision \in {revision} : \E at_utc_ms \in 0..2 : CloseBlockedCompleted(expected_revision, at_utc_ms)
    \/ (phase = "Open") /\ \E expected_revision \in {revision} : \E at_utc_ms \in 0..2 : CloseOpenCancelled(expected_revision, at_utc_ms)
    \/ (phase = "InProgress") /\ \E expected_revision \in {revision} : \E at_utc_ms \in 0..2 : CloseInProgressCancelled(expected_revision, at_utc_ms)
    \/ (phase = "Blocked") /\ \E expected_revision \in {revision} : \E at_utc_ms \in 0..2 : CloseBlockedCancelled(expected_revision, at_utc_ms)
    \/ (phase = "Open") /\ \E expected_revision \in {revision} : \E at_utc_ms \in 0..2 : CloseOpenFailed(expected_revision, at_utc_ms)
    \/ (phase = "InProgress") /\ \E expected_revision \in {revision} : \E at_utc_ms \in 0..2 : CloseInProgressFailed(expected_revision, at_utc_ms)
    \/ (phase = "Blocked") /\ \E expected_revision \in {revision} : \E at_utc_ms \in 0..2 : CloseBlockedFailed(expected_revision, at_utc_ms)
    \/ (phase = "Open") /\ \E expected_revision \in {revision} : \E evidence_kind \in WorkEvidenceKindValues : \E confirming_owner_key \in OptionWorkOwnerKeyValues : AddEvidenceOpen(expected_revision, evidence_kind, confirming_owner_key)
    \/ (phase = "InProgress") /\ \E expected_revision \in {revision} : \E evidence_kind \in WorkEvidenceKindValues : \E confirming_owner_key \in OptionWorkOwnerKeyValues : AddEvidenceInProgress(expected_revision, evidence_kind, confirming_owner_key)
    \/ (phase = "Blocked") /\ \E expected_revision \in {revision} : \E evidence_kind \in WorkEvidenceKindValues : \E confirming_owner_key \in OptionWorkOwnerKeyValues : AddEvidenceBlocked(expected_revision, evidence_kind, confirming_owner_key)
    \/ (phase = "Completed") /\ \E expected_revision \in {revision} : \E evidence_kind \in WorkEvidenceKindValues : \E confirming_owner_key \in OptionWorkOwnerKeyValues : AddEvidenceCompleted(expected_revision, evidence_kind, confirming_owner_key)
    \/ (phase = "Cancelled") /\ \E expected_revision \in {revision} : \E evidence_kind \in WorkEvidenceKindValues : \E confirming_owner_key \in OptionWorkOwnerKeyValues : AddEvidenceCancelled(expected_revision, evidence_kind, confirming_owner_key)
    \/ (phase = "Failed") /\ \E expected_revision \in {revision} : \E evidence_kind \in WorkEvidenceKindValues : \E confirming_owner_key \in OptionWorkOwnerKeyValues : AddEvidenceFailed(expected_revision, evidence_kind, confirming_owner_key)
    \/ (phase = "Absent") /\ \E kind \in WorkGraphErrorKindValues : ClassifyPublicErrorNotFoundAbsent(kind)
    \/ (phase = "Open") /\ \E kind \in WorkGraphErrorKindValues : ClassifyPublicErrorNotFoundOpen(kind)
    \/ (phase = "InProgress") /\ \E kind \in WorkGraphErrorKindValues : ClassifyPublicErrorNotFoundInProgress(kind)
    \/ (phase = "Blocked") /\ \E kind \in WorkGraphErrorKindValues : ClassifyPublicErrorNotFoundBlocked(kind)
    \/ (phase = "Completed") /\ \E kind \in WorkGraphErrorKindValues : ClassifyPublicErrorNotFoundCompleted(kind)
    \/ (phase = "Cancelled") /\ \E kind \in WorkGraphErrorKindValues : ClassifyPublicErrorNotFoundCancelled(kind)
    \/ (phase = "Failed") /\ \E kind \in WorkGraphErrorKindValues : ClassifyPublicErrorNotFoundFailed(kind)
    \/ (phase = "Absent") /\ \E kind \in WorkGraphErrorKindValues : ClassifyPublicErrorConflictAbsent(kind)
    \/ (phase = "Open") /\ \E kind \in WorkGraphErrorKindValues : ClassifyPublicErrorConflictOpen(kind)
    \/ (phase = "InProgress") /\ \E kind \in WorkGraphErrorKindValues : ClassifyPublicErrorConflictInProgress(kind)
    \/ (phase = "Blocked") /\ \E kind \in WorkGraphErrorKindValues : ClassifyPublicErrorConflictBlocked(kind)
    \/ (phase = "Completed") /\ \E kind \in WorkGraphErrorKindValues : ClassifyPublicErrorConflictCompleted(kind)
    \/ (phase = "Cancelled") /\ \E kind \in WorkGraphErrorKindValues : ClassifyPublicErrorConflictCancelled(kind)
    \/ (phase = "Failed") /\ \E kind \in WorkGraphErrorKindValues : ClassifyPublicErrorConflictFailed(kind)
    \/ (phase = "Absent") /\ \E kind \in WorkGraphErrorKindValues : ClassifyPublicErrorInvalidTransitionAbsent(kind)
    \/ (phase = "Open") /\ \E kind \in WorkGraphErrorKindValues : ClassifyPublicErrorInvalidTransitionOpen(kind)
    \/ (phase = "InProgress") /\ \E kind \in WorkGraphErrorKindValues : ClassifyPublicErrorInvalidTransitionInProgress(kind)
    \/ (phase = "Blocked") /\ \E kind \in WorkGraphErrorKindValues : ClassifyPublicErrorInvalidTransitionBlocked(kind)
    \/ (phase = "Completed") /\ \E kind \in WorkGraphErrorKindValues : ClassifyPublicErrorInvalidTransitionCompleted(kind)
    \/ (phase = "Cancelled") /\ \E kind \in WorkGraphErrorKindValues : ClassifyPublicErrorInvalidTransitionCancelled(kind)
    \/ (phase = "Failed") /\ \E kind \in WorkGraphErrorKindValues : ClassifyPublicErrorInvalidTransitionFailed(kind)
    \/ (phase = "Absent") /\ \E kind \in WorkGraphErrorKindValues : ClassifyPublicErrorInvalidArgumentsAbsent(kind)
    \/ (phase = "Open") /\ \E kind \in WorkGraphErrorKindValues : ClassifyPublicErrorInvalidArgumentsOpen(kind)
    \/ (phase = "InProgress") /\ \E kind \in WorkGraphErrorKindValues : ClassifyPublicErrorInvalidArgumentsInProgress(kind)
    \/ (phase = "Blocked") /\ \E kind \in WorkGraphErrorKindValues : ClassifyPublicErrorInvalidArgumentsBlocked(kind)
    \/ (phase = "Completed") /\ \E kind \in WorkGraphErrorKindValues : ClassifyPublicErrorInvalidArgumentsCompleted(kind)
    \/ (phase = "Cancelled") /\ \E kind \in WorkGraphErrorKindValues : ClassifyPublicErrorInvalidArgumentsCancelled(kind)
    \/ (phase = "Failed") /\ \E kind \in WorkGraphErrorKindValues : ClassifyPublicErrorInvalidArgumentsFailed(kind)
    \/ (phase = "Absent") /\ \E kind \in WorkGraphErrorKindValues : ClassifyPublicErrorCapabilityUnavailableAbsent(kind)
    \/ (phase = "Open") /\ \E kind \in WorkGraphErrorKindValues : ClassifyPublicErrorCapabilityUnavailableOpen(kind)
    \/ (phase = "InProgress") /\ \E kind \in WorkGraphErrorKindValues : ClassifyPublicErrorCapabilityUnavailableInProgress(kind)
    \/ (phase = "Blocked") /\ \E kind \in WorkGraphErrorKindValues : ClassifyPublicErrorCapabilityUnavailableBlocked(kind)
    \/ (phase = "Completed") /\ \E kind \in WorkGraphErrorKindValues : ClassifyPublicErrorCapabilityUnavailableCompleted(kind)
    \/ (phase = "Cancelled") /\ \E kind \in WorkGraphErrorKindValues : ClassifyPublicErrorCapabilityUnavailableCancelled(kind)
    \/ (phase = "Failed") /\ \E kind \in WorkGraphErrorKindValues : ClassifyPublicErrorCapabilityUnavailableFailed(kind)
    \/ (phase = "Absent") /\ \E kind \in WorkGraphErrorKindValues : ClassifyPublicErrorStoreErrorAbsent(kind)
    \/ (phase = "Open") /\ \E kind \in WorkGraphErrorKindValues : ClassifyPublicErrorStoreErrorOpen(kind)
    \/ (phase = "InProgress") /\ \E kind \in WorkGraphErrorKindValues : ClassifyPublicErrorStoreErrorInProgress(kind)
    \/ (phase = "Blocked") /\ \E kind \in WorkGraphErrorKindValues : ClassifyPublicErrorStoreErrorBlocked(kind)
    \/ (phase = "Completed") /\ \E kind \in WorkGraphErrorKindValues : ClassifyPublicErrorStoreErrorCompleted(kind)
    \/ (phase = "Cancelled") /\ \E kind \in WorkGraphErrorKindValues : ClassifyPublicErrorStoreErrorCancelled(kind)
    \/ (phase = "Failed") /\ \E kind \in WorkGraphErrorKindValues : ClassifyPublicErrorStoreErrorFailed(kind)
    \/ ClassifyTerminalityTerminalCompleted
    \/ ClassifyTerminalityTerminalCancelled
    \/ ClassifyTerminalityTerminalFailed
    \/ ClassifyTerminalityLiveAbsent
    \/ ClassifyTerminalityLiveOpen
    \/ ClassifyTerminalityLiveInProgress
    \/ ClassifyTerminalityLiveBlocked
    \/ (phase = "Open") /\ \E now_utc_ms \in 0..2 : \E child_join_satisfied \in BOOLEAN : ClassifyReadinessOpenOpen(now_utc_ms, child_join_satisfied)
    \/ (phase = "InProgress") /\ \E now_utc_ms \in 0..2 : \E child_join_satisfied \in BOOLEAN : ClassifyReadinessInProgressInProgress(now_utc_ms, child_join_satisfied)
    \/ (phase = "Absent") /\ \E now_utc_ms \in 0..2 : \E child_join_satisfied \in BOOLEAN : ClassifyReadinessNotClaimableAbsent(now_utc_ms, child_join_satisfied)
    \/ (phase = "Blocked") /\ \E now_utc_ms \in 0..2 : \E child_join_satisfied \in BOOLEAN : ClassifyReadinessNotClaimableBlocked(now_utc_ms, child_join_satisfied)
    \/ (phase = "Completed") /\ \E now_utc_ms \in 0..2 : \E child_join_satisfied \in BOOLEAN : ClassifyReadinessNotClaimableCompleted(now_utc_ms, child_join_satisfied)
    \/ (phase = "Cancelled") /\ \E now_utc_ms \in 0..2 : \E child_join_satisfied \in BOOLEAN : ClassifyReadinessNotClaimableCancelled(now_utc_ms, child_join_satisfied)
    \/ (phase = "Failed") /\ \E now_utc_ms \in 0..2 : \E child_join_satisfied \in BOOLEAN : ClassifyReadinessNotClaimableFailed(now_utc_ms, child_join_satisfied)
    \/ (phase = "Absent") /\ \E active_child_count \in 0..2 : \E failed_child_count \in 0..2 : \E cancelled_child_count \in 0..2 : ClassifyChildJoinAbsent(active_child_count, failed_child_count, cancelled_child_count)
    \/ (phase = "Open") /\ \E active_child_count \in 0..2 : \E failed_child_count \in 0..2 : \E cancelled_child_count \in 0..2 : ClassifyChildJoinOpen(active_child_count, failed_child_count, cancelled_child_count)
    \/ (phase = "InProgress") /\ \E active_child_count \in 0..2 : \E failed_child_count \in 0..2 : \E cancelled_child_count \in 0..2 : ClassifyChildJoinInProgress(active_child_count, failed_child_count, cancelled_child_count)
    \/ (phase = "Blocked") /\ \E active_child_count \in 0..2 : \E failed_child_count \in 0..2 : \E cancelled_child_count \in 0..2 : ClassifyChildJoinBlocked(active_child_count, failed_child_count, cancelled_child_count)
    \/ (phase = "Completed") /\ \E active_child_count \in 0..2 : \E failed_child_count \in 0..2 : \E cancelled_child_count \in 0..2 : ClassifyChildJoinCompleted(active_child_count, failed_child_count, cancelled_child_count)
    \/ (phase = "Cancelled") /\ \E active_child_count \in 0..2 : \E failed_child_count \in 0..2 : \E cancelled_child_count \in 0..2 : ClassifyChildJoinCancelled(active_child_count, failed_child_count, cancelled_child_count)
    \/ (phase = "Failed") /\ \E active_child_count \in 0..2 : \E failed_child_count \in 0..2 : \E cancelled_child_count \in 0..2 : ClassifyChildJoinFailed(active_child_count, failed_child_count, cancelled_child_count)
    \/ (phase = "Absent") /\ \E blocker_present \in BOOLEAN : \E blocker_lifecycle_phase \in WorkLifecycleStateValues : ClassifyBlockerSatisfactionAbsent(blocker_present, blocker_lifecycle_phase)
    \/ (phase = "Open") /\ \E blocker_present \in BOOLEAN : \E blocker_lifecycle_phase \in WorkLifecycleStateValues : ClassifyBlockerSatisfactionOpen(blocker_present, blocker_lifecycle_phase)
    \/ (phase = "InProgress") /\ \E blocker_present \in BOOLEAN : \E blocker_lifecycle_phase \in WorkLifecycleStateValues : ClassifyBlockerSatisfactionInProgress(blocker_present, blocker_lifecycle_phase)
    \/ (phase = "Blocked") /\ \E blocker_present \in BOOLEAN : \E blocker_lifecycle_phase \in WorkLifecycleStateValues : ClassifyBlockerSatisfactionBlocked(blocker_present, blocker_lifecycle_phase)
    \/ (phase = "Completed") /\ \E blocker_present \in BOOLEAN : \E blocker_lifecycle_phase \in WorkLifecycleStateValues : ClassifyBlockerSatisfactionCompleted(blocker_present, blocker_lifecycle_phase)
    \/ (phase = "Cancelled") /\ \E blocker_present \in BOOLEAN : \E blocker_lifecycle_phase \in WorkLifecycleStateValues : ClassifyBlockerSatisfactionCancelled(blocker_present, blocker_lifecycle_phase)
    \/ (phase = "Failed") /\ \E blocker_present \in BOOLEAN : \E blocker_lifecycle_phase \in WorkLifecycleStateValues : ClassifyBlockerSatisfactionFailed(blocker_present, blocker_lifecycle_phase)
    \/ (phase = "Absent") /\ \E requested_status \in WorkLifecycleStateValues : ClassifyCreateStatusAdmissionOpenAbsent(requested_status)
    \/ (phase = "Open") /\ \E requested_status \in WorkLifecycleStateValues : ClassifyCreateStatusAdmissionOpenOpen(requested_status)
    \/ (phase = "InProgress") /\ \E requested_status \in WorkLifecycleStateValues : ClassifyCreateStatusAdmissionOpenInProgress(requested_status)
    \/ (phase = "Blocked") /\ \E requested_status \in WorkLifecycleStateValues : ClassifyCreateStatusAdmissionOpenBlocked(requested_status)
    \/ (phase = "Completed") /\ \E requested_status \in WorkLifecycleStateValues : ClassifyCreateStatusAdmissionOpenCompleted(requested_status)
    \/ (phase = "Cancelled") /\ \E requested_status \in WorkLifecycleStateValues : ClassifyCreateStatusAdmissionOpenCancelled(requested_status)
    \/ (phase = "Failed") /\ \E requested_status \in WorkLifecycleStateValues : ClassifyCreateStatusAdmissionOpenFailed(requested_status)
    \/ (phase = "Absent") /\ \E requested_status \in WorkLifecycleStateValues : ClassifyCreateStatusAdmissionBlockedAbsent(requested_status)
    \/ (phase = "Open") /\ \E requested_status \in WorkLifecycleStateValues : ClassifyCreateStatusAdmissionBlockedOpen(requested_status)
    \/ (phase = "InProgress") /\ \E requested_status \in WorkLifecycleStateValues : ClassifyCreateStatusAdmissionBlockedInProgress(requested_status)
    \/ (phase = "Blocked") /\ \E requested_status \in WorkLifecycleStateValues : ClassifyCreateStatusAdmissionBlockedBlocked(requested_status)
    \/ (phase = "Completed") /\ \E requested_status \in WorkLifecycleStateValues : ClassifyCreateStatusAdmissionBlockedCompleted(requested_status)
    \/ (phase = "Cancelled") /\ \E requested_status \in WorkLifecycleStateValues : ClassifyCreateStatusAdmissionBlockedCancelled(requested_status)
    \/ (phase = "Failed") /\ \E requested_status \in WorkLifecycleStateValues : ClassifyCreateStatusAdmissionBlockedFailed(requested_status)
    \/ (phase = "Absent") /\ \E requested_status \in WorkLifecycleStateValues : ClassifyCreateStatusAdmissionDeniedAbsentAbsent(requested_status)
    \/ (phase = "Open") /\ \E requested_status \in WorkLifecycleStateValues : ClassifyCreateStatusAdmissionDeniedAbsentOpen(requested_status)
    \/ (phase = "InProgress") /\ \E requested_status \in WorkLifecycleStateValues : ClassifyCreateStatusAdmissionDeniedAbsentInProgress(requested_status)
    \/ (phase = "Blocked") /\ \E requested_status \in WorkLifecycleStateValues : ClassifyCreateStatusAdmissionDeniedAbsentBlocked(requested_status)
    \/ (phase = "Completed") /\ \E requested_status \in WorkLifecycleStateValues : ClassifyCreateStatusAdmissionDeniedAbsentCompleted(requested_status)
    \/ (phase = "Cancelled") /\ \E requested_status \in WorkLifecycleStateValues : ClassifyCreateStatusAdmissionDeniedAbsentCancelled(requested_status)
    \/ (phase = "Failed") /\ \E requested_status \in WorkLifecycleStateValues : ClassifyCreateStatusAdmissionDeniedAbsentFailed(requested_status)
    \/ (phase = "Absent") /\ \E requested_status \in WorkLifecycleStateValues : ClassifyCreateStatusAdmissionDeniedInProgressAbsent(requested_status)
    \/ (phase = "Open") /\ \E requested_status \in WorkLifecycleStateValues : ClassifyCreateStatusAdmissionDeniedInProgressOpen(requested_status)
    \/ (phase = "InProgress") /\ \E requested_status \in WorkLifecycleStateValues : ClassifyCreateStatusAdmissionDeniedInProgressInProgress(requested_status)
    \/ (phase = "Blocked") /\ \E requested_status \in WorkLifecycleStateValues : ClassifyCreateStatusAdmissionDeniedInProgressBlocked(requested_status)
    \/ (phase = "Completed") /\ \E requested_status \in WorkLifecycleStateValues : ClassifyCreateStatusAdmissionDeniedInProgressCompleted(requested_status)
    \/ (phase = "Cancelled") /\ \E requested_status \in WorkLifecycleStateValues : ClassifyCreateStatusAdmissionDeniedInProgressCancelled(requested_status)
    \/ (phase = "Failed") /\ \E requested_status \in WorkLifecycleStateValues : ClassifyCreateStatusAdmissionDeniedInProgressFailed(requested_status)
    \/ (phase = "Absent") /\ \E requested_status \in WorkLifecycleStateValues : ClassifyCreateStatusAdmissionDeniedCompletedAbsent(requested_status)
    \/ (phase = "Open") /\ \E requested_status \in WorkLifecycleStateValues : ClassifyCreateStatusAdmissionDeniedCompletedOpen(requested_status)
    \/ (phase = "InProgress") /\ \E requested_status \in WorkLifecycleStateValues : ClassifyCreateStatusAdmissionDeniedCompletedInProgress(requested_status)
    \/ (phase = "Blocked") /\ \E requested_status \in WorkLifecycleStateValues : ClassifyCreateStatusAdmissionDeniedCompletedBlocked(requested_status)
    \/ (phase = "Completed") /\ \E requested_status \in WorkLifecycleStateValues : ClassifyCreateStatusAdmissionDeniedCompletedCompleted(requested_status)
    \/ (phase = "Cancelled") /\ \E requested_status \in WorkLifecycleStateValues : ClassifyCreateStatusAdmissionDeniedCompletedCancelled(requested_status)
    \/ (phase = "Failed") /\ \E requested_status \in WorkLifecycleStateValues : ClassifyCreateStatusAdmissionDeniedCompletedFailed(requested_status)
    \/ (phase = "Absent") /\ \E requested_status \in WorkLifecycleStateValues : ClassifyCreateStatusAdmissionDeniedCancelledAbsent(requested_status)
    \/ (phase = "Open") /\ \E requested_status \in WorkLifecycleStateValues : ClassifyCreateStatusAdmissionDeniedCancelledOpen(requested_status)
    \/ (phase = "InProgress") /\ \E requested_status \in WorkLifecycleStateValues : ClassifyCreateStatusAdmissionDeniedCancelledInProgress(requested_status)
    \/ (phase = "Blocked") /\ \E requested_status \in WorkLifecycleStateValues : ClassifyCreateStatusAdmissionDeniedCancelledBlocked(requested_status)
    \/ (phase = "Completed") /\ \E requested_status \in WorkLifecycleStateValues : ClassifyCreateStatusAdmissionDeniedCancelledCompleted(requested_status)
    \/ (phase = "Cancelled") /\ \E requested_status \in WorkLifecycleStateValues : ClassifyCreateStatusAdmissionDeniedCancelledCancelled(requested_status)
    \/ (phase = "Failed") /\ \E requested_status \in WorkLifecycleStateValues : ClassifyCreateStatusAdmissionDeniedCancelledFailed(requested_status)
    \/ (phase = "Absent") /\ \E requested_status \in WorkLifecycleStateValues : ClassifyCreateStatusAdmissionDeniedFailedAbsent(requested_status)
    \/ (phase = "Open") /\ \E requested_status \in WorkLifecycleStateValues : ClassifyCreateStatusAdmissionDeniedFailedOpen(requested_status)
    \/ (phase = "InProgress") /\ \E requested_status \in WorkLifecycleStateValues : ClassifyCreateStatusAdmissionDeniedFailedInProgress(requested_status)
    \/ (phase = "Blocked") /\ \E requested_status \in WorkLifecycleStateValues : ClassifyCreateStatusAdmissionDeniedFailedBlocked(requested_status)
    \/ (phase = "Completed") /\ \E requested_status \in WorkLifecycleStateValues : ClassifyCreateStatusAdmissionDeniedFailedCompleted(requested_status)
    \/ (phase = "Cancelled") /\ \E requested_status \in WorkLifecycleStateValues : ClassifyCreateStatusAdmissionDeniedFailedCancelled(requested_status)
    \/ (phase = "Failed") /\ \E requested_status \in WorkLifecycleStateValues : ClassifyCreateStatusAdmissionDeniedFailedFailed(requested_status)
    \/ (phase = "Absent") /\ \E arg_completion_policy \in WorkCompletionPolicyValues : ClassifyCreateCompletionPolicyAdmissionSelfAttestAbsent(arg_completion_policy)
    \/ (phase = "Open") /\ \E arg_completion_policy \in WorkCompletionPolicyValues : ClassifyCreateCompletionPolicyAdmissionSelfAttestOpen(arg_completion_policy)
    \/ (phase = "InProgress") /\ \E arg_completion_policy \in WorkCompletionPolicyValues : ClassifyCreateCompletionPolicyAdmissionSelfAttestInProgress(arg_completion_policy)
    \/ (phase = "Blocked") /\ \E arg_completion_policy \in WorkCompletionPolicyValues : ClassifyCreateCompletionPolicyAdmissionSelfAttestBlocked(arg_completion_policy)
    \/ (phase = "Completed") /\ \E arg_completion_policy \in WorkCompletionPolicyValues : ClassifyCreateCompletionPolicyAdmissionSelfAttestCompleted(arg_completion_policy)
    \/ (phase = "Cancelled") /\ \E arg_completion_policy \in WorkCompletionPolicyValues : ClassifyCreateCompletionPolicyAdmissionSelfAttestCancelled(arg_completion_policy)
    \/ (phase = "Failed") /\ \E arg_completion_policy \in WorkCompletionPolicyValues : ClassifyCreateCompletionPolicyAdmissionSelfAttestFailed(arg_completion_policy)
    \/ (phase = "Absent") /\ \E arg_completion_policy \in WorkCompletionPolicyValues : ClassifyCreateCompletionPolicyAdmissionHostConfirmedAbsent(arg_completion_policy)
    \/ (phase = "Open") /\ \E arg_completion_policy \in WorkCompletionPolicyValues : ClassifyCreateCompletionPolicyAdmissionHostConfirmedOpen(arg_completion_policy)
    \/ (phase = "InProgress") /\ \E arg_completion_policy \in WorkCompletionPolicyValues : ClassifyCreateCompletionPolicyAdmissionHostConfirmedInProgress(arg_completion_policy)
    \/ (phase = "Blocked") /\ \E arg_completion_policy \in WorkCompletionPolicyValues : ClassifyCreateCompletionPolicyAdmissionHostConfirmedBlocked(arg_completion_policy)
    \/ (phase = "Completed") /\ \E arg_completion_policy \in WorkCompletionPolicyValues : ClassifyCreateCompletionPolicyAdmissionHostConfirmedCompleted(arg_completion_policy)
    \/ (phase = "Cancelled") /\ \E arg_completion_policy \in WorkCompletionPolicyValues : ClassifyCreateCompletionPolicyAdmissionHostConfirmedCancelled(arg_completion_policy)
    \/ (phase = "Failed") /\ \E arg_completion_policy \in WorkCompletionPolicyValues : ClassifyCreateCompletionPolicyAdmissionHostConfirmedFailed(arg_completion_policy)
    \/ (phase = "Absent") /\ \E arg_completion_policy \in WorkCompletionPolicyValues : ClassifyCreateCompletionPolicyAdmissionPrincipalConfirmedAbsent(arg_completion_policy)
    \/ (phase = "Open") /\ \E arg_completion_policy \in WorkCompletionPolicyValues : ClassifyCreateCompletionPolicyAdmissionPrincipalConfirmedOpen(arg_completion_policy)
    \/ (phase = "InProgress") /\ \E arg_completion_policy \in WorkCompletionPolicyValues : ClassifyCreateCompletionPolicyAdmissionPrincipalConfirmedInProgress(arg_completion_policy)
    \/ (phase = "Blocked") /\ \E arg_completion_policy \in WorkCompletionPolicyValues : ClassifyCreateCompletionPolicyAdmissionPrincipalConfirmedBlocked(arg_completion_policy)
    \/ (phase = "Completed") /\ \E arg_completion_policy \in WorkCompletionPolicyValues : ClassifyCreateCompletionPolicyAdmissionPrincipalConfirmedCompleted(arg_completion_policy)
    \/ (phase = "Cancelled") /\ \E arg_completion_policy \in WorkCompletionPolicyValues : ClassifyCreateCompletionPolicyAdmissionPrincipalConfirmedCancelled(arg_completion_policy)
    \/ (phase = "Failed") /\ \E arg_completion_policy \in WorkCompletionPolicyValues : ClassifyCreateCompletionPolicyAdmissionPrincipalConfirmedFailed(arg_completion_policy)
    \/ (phase = "Absent") /\ \E arg_completion_policy \in WorkCompletionPolicyValues : ClassifyCreateCompletionPolicyAdmissionSupervisorAbsent(arg_completion_policy)
    \/ (phase = "Open") /\ \E arg_completion_policy \in WorkCompletionPolicyValues : ClassifyCreateCompletionPolicyAdmissionSupervisorOpen(arg_completion_policy)
    \/ (phase = "InProgress") /\ \E arg_completion_policy \in WorkCompletionPolicyValues : ClassifyCreateCompletionPolicyAdmissionSupervisorInProgress(arg_completion_policy)
    \/ (phase = "Blocked") /\ \E arg_completion_policy \in WorkCompletionPolicyValues : ClassifyCreateCompletionPolicyAdmissionSupervisorBlocked(arg_completion_policy)
    \/ (phase = "Completed") /\ \E arg_completion_policy \in WorkCompletionPolicyValues : ClassifyCreateCompletionPolicyAdmissionSupervisorCompleted(arg_completion_policy)
    \/ (phase = "Cancelled") /\ \E arg_completion_policy \in WorkCompletionPolicyValues : ClassifyCreateCompletionPolicyAdmissionSupervisorCancelled(arg_completion_policy)
    \/ (phase = "Failed") /\ \E arg_completion_policy \in WorkCompletionPolicyValues : ClassifyCreateCompletionPolicyAdmissionSupervisorFailed(arg_completion_policy)
    \/ (phase = "Absent") /\ \E arg_completion_policy \in WorkCompletionPolicyValues : ClassifyCreateCompletionPolicyAdmissionReviewerQuorumAbsent(arg_completion_policy)
    \/ (phase = "Open") /\ \E arg_completion_policy \in WorkCompletionPolicyValues : ClassifyCreateCompletionPolicyAdmissionReviewerQuorumOpen(arg_completion_policy)
    \/ (phase = "InProgress") /\ \E arg_completion_policy \in WorkCompletionPolicyValues : ClassifyCreateCompletionPolicyAdmissionReviewerQuorumInProgress(arg_completion_policy)
    \/ (phase = "Blocked") /\ \E arg_completion_policy \in WorkCompletionPolicyValues : ClassifyCreateCompletionPolicyAdmissionReviewerQuorumBlocked(arg_completion_policy)
    \/ (phase = "Completed") /\ \E arg_completion_policy \in WorkCompletionPolicyValues : ClassifyCreateCompletionPolicyAdmissionReviewerQuorumCompleted(arg_completion_policy)
    \/ (phase = "Cancelled") /\ \E arg_completion_policy \in WorkCompletionPolicyValues : ClassifyCreateCompletionPolicyAdmissionReviewerQuorumCancelled(arg_completion_policy)
    \/ (phase = "Failed") /\ \E arg_completion_policy \in WorkCompletionPolicyValues : ClassifyCreateCompletionPolicyAdmissionReviewerQuorumFailed(arg_completion_policy)
    \/ (phase = "Absent") /\ \E requested_status \in WorkLifecycleStateValues : ClassifyCloseStatusAdmissionCompletedAbsent(requested_status)
    \/ (phase = "Open") /\ \E requested_status \in WorkLifecycleStateValues : ClassifyCloseStatusAdmissionCompletedOpen(requested_status)
    \/ (phase = "InProgress") /\ \E requested_status \in WorkLifecycleStateValues : ClassifyCloseStatusAdmissionCompletedInProgress(requested_status)
    \/ (phase = "Blocked") /\ \E requested_status \in WorkLifecycleStateValues : ClassifyCloseStatusAdmissionCompletedBlocked(requested_status)
    \/ (phase = "Completed") /\ \E requested_status \in WorkLifecycleStateValues : ClassifyCloseStatusAdmissionCompletedCompleted(requested_status)
    \/ (phase = "Cancelled") /\ \E requested_status \in WorkLifecycleStateValues : ClassifyCloseStatusAdmissionCompletedCancelled(requested_status)
    \/ (phase = "Failed") /\ \E requested_status \in WorkLifecycleStateValues : ClassifyCloseStatusAdmissionCompletedFailed(requested_status)
    \/ (phase = "Absent") /\ \E requested_status \in WorkLifecycleStateValues : ClassifyCloseStatusAdmissionCancelledAbsent(requested_status)
    \/ (phase = "Open") /\ \E requested_status \in WorkLifecycleStateValues : ClassifyCloseStatusAdmissionCancelledOpen(requested_status)
    \/ (phase = "InProgress") /\ \E requested_status \in WorkLifecycleStateValues : ClassifyCloseStatusAdmissionCancelledInProgress(requested_status)
    \/ (phase = "Blocked") /\ \E requested_status \in WorkLifecycleStateValues : ClassifyCloseStatusAdmissionCancelledBlocked(requested_status)
    \/ (phase = "Completed") /\ \E requested_status \in WorkLifecycleStateValues : ClassifyCloseStatusAdmissionCancelledCompleted(requested_status)
    \/ (phase = "Cancelled") /\ \E requested_status \in WorkLifecycleStateValues : ClassifyCloseStatusAdmissionCancelledCancelled(requested_status)
    \/ (phase = "Failed") /\ \E requested_status \in WorkLifecycleStateValues : ClassifyCloseStatusAdmissionCancelledFailed(requested_status)
    \/ (phase = "Absent") /\ \E requested_status \in WorkLifecycleStateValues : ClassifyCloseStatusAdmissionFailedAbsent(requested_status)
    \/ (phase = "Open") /\ \E requested_status \in WorkLifecycleStateValues : ClassifyCloseStatusAdmissionFailedOpen(requested_status)
    \/ (phase = "InProgress") /\ \E requested_status \in WorkLifecycleStateValues : ClassifyCloseStatusAdmissionFailedInProgress(requested_status)
    \/ (phase = "Blocked") /\ \E requested_status \in WorkLifecycleStateValues : ClassifyCloseStatusAdmissionFailedBlocked(requested_status)
    \/ (phase = "Completed") /\ \E requested_status \in WorkLifecycleStateValues : ClassifyCloseStatusAdmissionFailedCompleted(requested_status)
    \/ (phase = "Cancelled") /\ \E requested_status \in WorkLifecycleStateValues : ClassifyCloseStatusAdmissionFailedCancelled(requested_status)
    \/ (phase = "Failed") /\ \E requested_status \in WorkLifecycleStateValues : ClassifyCloseStatusAdmissionFailedFailed(requested_status)
    \/ (phase = "Absent") /\ \E requested_status \in WorkLifecycleStateValues : ClassifyCloseStatusAdmissionDeniedAbsentAbsent(requested_status)
    \/ (phase = "Open") /\ \E requested_status \in WorkLifecycleStateValues : ClassifyCloseStatusAdmissionDeniedAbsentOpen(requested_status)
    \/ (phase = "InProgress") /\ \E requested_status \in WorkLifecycleStateValues : ClassifyCloseStatusAdmissionDeniedAbsentInProgress(requested_status)
    \/ (phase = "Blocked") /\ \E requested_status \in WorkLifecycleStateValues : ClassifyCloseStatusAdmissionDeniedAbsentBlocked(requested_status)
    \/ (phase = "Completed") /\ \E requested_status \in WorkLifecycleStateValues : ClassifyCloseStatusAdmissionDeniedAbsentCompleted(requested_status)
    \/ (phase = "Cancelled") /\ \E requested_status \in WorkLifecycleStateValues : ClassifyCloseStatusAdmissionDeniedAbsentCancelled(requested_status)
    \/ (phase = "Failed") /\ \E requested_status \in WorkLifecycleStateValues : ClassifyCloseStatusAdmissionDeniedAbsentFailed(requested_status)
    \/ (phase = "Absent") /\ \E requested_status \in WorkLifecycleStateValues : ClassifyCloseStatusAdmissionDeniedOpenAbsent(requested_status)
    \/ (phase = "Open") /\ \E requested_status \in WorkLifecycleStateValues : ClassifyCloseStatusAdmissionDeniedOpenOpen(requested_status)
    \/ (phase = "InProgress") /\ \E requested_status \in WorkLifecycleStateValues : ClassifyCloseStatusAdmissionDeniedOpenInProgress(requested_status)
    \/ (phase = "Blocked") /\ \E requested_status \in WorkLifecycleStateValues : ClassifyCloseStatusAdmissionDeniedOpenBlocked(requested_status)
    \/ (phase = "Completed") /\ \E requested_status \in WorkLifecycleStateValues : ClassifyCloseStatusAdmissionDeniedOpenCompleted(requested_status)
    \/ (phase = "Cancelled") /\ \E requested_status \in WorkLifecycleStateValues : ClassifyCloseStatusAdmissionDeniedOpenCancelled(requested_status)
    \/ (phase = "Failed") /\ \E requested_status \in WorkLifecycleStateValues : ClassifyCloseStatusAdmissionDeniedOpenFailed(requested_status)
    \/ (phase = "Absent") /\ \E requested_status \in WorkLifecycleStateValues : ClassifyCloseStatusAdmissionDeniedInProgressAbsent(requested_status)
    \/ (phase = "Open") /\ \E requested_status \in WorkLifecycleStateValues : ClassifyCloseStatusAdmissionDeniedInProgressOpen(requested_status)
    \/ (phase = "InProgress") /\ \E requested_status \in WorkLifecycleStateValues : ClassifyCloseStatusAdmissionDeniedInProgressInProgress(requested_status)
    \/ (phase = "Blocked") /\ \E requested_status \in WorkLifecycleStateValues : ClassifyCloseStatusAdmissionDeniedInProgressBlocked(requested_status)
    \/ (phase = "Completed") /\ \E requested_status \in WorkLifecycleStateValues : ClassifyCloseStatusAdmissionDeniedInProgressCompleted(requested_status)
    \/ (phase = "Cancelled") /\ \E requested_status \in WorkLifecycleStateValues : ClassifyCloseStatusAdmissionDeniedInProgressCancelled(requested_status)
    \/ (phase = "Failed") /\ \E requested_status \in WorkLifecycleStateValues : ClassifyCloseStatusAdmissionDeniedInProgressFailed(requested_status)
    \/ (phase = "Absent") /\ \E requested_status \in WorkLifecycleStateValues : ClassifyCloseStatusAdmissionDeniedBlockedAbsent(requested_status)
    \/ (phase = "Open") /\ \E requested_status \in WorkLifecycleStateValues : ClassifyCloseStatusAdmissionDeniedBlockedOpen(requested_status)
    \/ (phase = "InProgress") /\ \E requested_status \in WorkLifecycleStateValues : ClassifyCloseStatusAdmissionDeniedBlockedInProgress(requested_status)
    \/ (phase = "Blocked") /\ \E requested_status \in WorkLifecycleStateValues : ClassifyCloseStatusAdmissionDeniedBlockedBlocked(requested_status)
    \/ (phase = "Completed") /\ \E requested_status \in WorkLifecycleStateValues : ClassifyCloseStatusAdmissionDeniedBlockedCompleted(requested_status)
    \/ (phase = "Cancelled") /\ \E requested_status \in WorkLifecycleStateValues : ClassifyCloseStatusAdmissionDeniedBlockedCancelled(requested_status)
    \/ (phase = "Failed") /\ \E requested_status \in WorkLifecycleStateValues : ClassifyCloseStatusAdmissionDeniedBlockedFailed(requested_status)
    \/ (phase = "Absent") /\ \E arg_completion_policy \in WorkCompletionPolicyValues : ClassifyPublicConfirmationAdmissionSelfAttestAbsent(arg_completion_policy)
    \/ (phase = "Open") /\ \E arg_completion_policy \in WorkCompletionPolicyValues : ClassifyPublicConfirmationAdmissionSelfAttestOpen(arg_completion_policy)
    \/ (phase = "InProgress") /\ \E arg_completion_policy \in WorkCompletionPolicyValues : ClassifyPublicConfirmationAdmissionSelfAttestInProgress(arg_completion_policy)
    \/ (phase = "Blocked") /\ \E arg_completion_policy \in WorkCompletionPolicyValues : ClassifyPublicConfirmationAdmissionSelfAttestBlocked(arg_completion_policy)
    \/ (phase = "Completed") /\ \E arg_completion_policy \in WorkCompletionPolicyValues : ClassifyPublicConfirmationAdmissionSelfAttestCompleted(arg_completion_policy)
    \/ (phase = "Cancelled") /\ \E arg_completion_policy \in WorkCompletionPolicyValues : ClassifyPublicConfirmationAdmissionSelfAttestCancelled(arg_completion_policy)
    \/ (phase = "Failed") /\ \E arg_completion_policy \in WorkCompletionPolicyValues : ClassifyPublicConfirmationAdmissionSelfAttestFailed(arg_completion_policy)
    \/ (phase = "Absent") /\ \E arg_completion_policy \in WorkCompletionPolicyValues : ClassifyPublicConfirmationAdmissionHostConfirmedAbsent(arg_completion_policy)
    \/ (phase = "Open") /\ \E arg_completion_policy \in WorkCompletionPolicyValues : ClassifyPublicConfirmationAdmissionHostConfirmedOpen(arg_completion_policy)
    \/ (phase = "InProgress") /\ \E arg_completion_policy \in WorkCompletionPolicyValues : ClassifyPublicConfirmationAdmissionHostConfirmedInProgress(arg_completion_policy)
    \/ (phase = "Blocked") /\ \E arg_completion_policy \in WorkCompletionPolicyValues : ClassifyPublicConfirmationAdmissionHostConfirmedBlocked(arg_completion_policy)
    \/ (phase = "Completed") /\ \E arg_completion_policy \in WorkCompletionPolicyValues : ClassifyPublicConfirmationAdmissionHostConfirmedCompleted(arg_completion_policy)
    \/ (phase = "Cancelled") /\ \E arg_completion_policy \in WorkCompletionPolicyValues : ClassifyPublicConfirmationAdmissionHostConfirmedCancelled(arg_completion_policy)
    \/ (phase = "Failed") /\ \E arg_completion_policy \in WorkCompletionPolicyValues : ClassifyPublicConfirmationAdmissionHostConfirmedFailed(arg_completion_policy)
    \/ (phase = "Absent") /\ \E arg_completion_policy \in WorkCompletionPolicyValues : ClassifyPublicConfirmationAdmissionPrincipalConfirmedAbsent(arg_completion_policy)
    \/ (phase = "Open") /\ \E arg_completion_policy \in WorkCompletionPolicyValues : ClassifyPublicConfirmationAdmissionPrincipalConfirmedOpen(arg_completion_policy)
    \/ (phase = "InProgress") /\ \E arg_completion_policy \in WorkCompletionPolicyValues : ClassifyPublicConfirmationAdmissionPrincipalConfirmedInProgress(arg_completion_policy)
    \/ (phase = "Blocked") /\ \E arg_completion_policy \in WorkCompletionPolicyValues : ClassifyPublicConfirmationAdmissionPrincipalConfirmedBlocked(arg_completion_policy)
    \/ (phase = "Completed") /\ \E arg_completion_policy \in WorkCompletionPolicyValues : ClassifyPublicConfirmationAdmissionPrincipalConfirmedCompleted(arg_completion_policy)
    \/ (phase = "Cancelled") /\ \E arg_completion_policy \in WorkCompletionPolicyValues : ClassifyPublicConfirmationAdmissionPrincipalConfirmedCancelled(arg_completion_policy)
    \/ (phase = "Failed") /\ \E arg_completion_policy \in WorkCompletionPolicyValues : ClassifyPublicConfirmationAdmissionPrincipalConfirmedFailed(arg_completion_policy)
    \/ (phase = "Absent") /\ \E arg_completion_policy \in WorkCompletionPolicyValues : ClassifyPublicConfirmationAdmissionSupervisorAbsent(arg_completion_policy)
    \/ (phase = "Open") /\ \E arg_completion_policy \in WorkCompletionPolicyValues : ClassifyPublicConfirmationAdmissionSupervisorOpen(arg_completion_policy)
    \/ (phase = "InProgress") /\ \E arg_completion_policy \in WorkCompletionPolicyValues : ClassifyPublicConfirmationAdmissionSupervisorInProgress(arg_completion_policy)
    \/ (phase = "Blocked") /\ \E arg_completion_policy \in WorkCompletionPolicyValues : ClassifyPublicConfirmationAdmissionSupervisorBlocked(arg_completion_policy)
    \/ (phase = "Completed") /\ \E arg_completion_policy \in WorkCompletionPolicyValues : ClassifyPublicConfirmationAdmissionSupervisorCompleted(arg_completion_policy)
    \/ (phase = "Cancelled") /\ \E arg_completion_policy \in WorkCompletionPolicyValues : ClassifyPublicConfirmationAdmissionSupervisorCancelled(arg_completion_policy)
    \/ (phase = "Failed") /\ \E arg_completion_policy \in WorkCompletionPolicyValues : ClassifyPublicConfirmationAdmissionSupervisorFailed(arg_completion_policy)
    \/ (phase = "Absent") /\ \E arg_completion_policy \in WorkCompletionPolicyValues : ClassifyPublicConfirmationAdmissionReviewerQuorumAbsent(arg_completion_policy)
    \/ (phase = "Open") /\ \E arg_completion_policy \in WorkCompletionPolicyValues : ClassifyPublicConfirmationAdmissionReviewerQuorumOpen(arg_completion_policy)
    \/ (phase = "InProgress") /\ \E arg_completion_policy \in WorkCompletionPolicyValues : ClassifyPublicConfirmationAdmissionReviewerQuorumInProgress(arg_completion_policy)
    \/ (phase = "Blocked") /\ \E arg_completion_policy \in WorkCompletionPolicyValues : ClassifyPublicConfirmationAdmissionReviewerQuorumBlocked(arg_completion_policy)
    \/ (phase = "Completed") /\ \E arg_completion_policy \in WorkCompletionPolicyValues : ClassifyPublicConfirmationAdmissionReviewerQuorumCompleted(arg_completion_policy)
    \/ (phase = "Cancelled") /\ \E arg_completion_policy \in WorkCompletionPolicyValues : ClassifyPublicConfirmationAdmissionReviewerQuorumCancelled(arg_completion_policy)
    \/ (phase = "Failed") /\ \E arg_completion_policy \in WorkCompletionPolicyValues : ClassifyPublicConfirmationAdmissionReviewerQuorumFailed(arg_completion_policy)
    \/ (phase = "Absent") /\ \E requested_completion_policy \in WorkCompletionPolicyValues : \E requested_completion_supervisor_owner_key \in OptionWorkOwnerKeyValues : \E requested_completion_reviewer_quorum_threshold \in OptionU64Values : ClassifyCompletionPolicyMutationAdmissionUnchangedAbsent(requested_completion_policy, requested_completion_supervisor_owner_key, requested_completion_reviewer_quorum_threshold)
    \/ (phase = "Open") /\ \E requested_completion_policy \in WorkCompletionPolicyValues : \E requested_completion_supervisor_owner_key \in OptionWorkOwnerKeyValues : \E requested_completion_reviewer_quorum_threshold \in OptionU64Values : ClassifyCompletionPolicyMutationAdmissionUnchangedOpen(requested_completion_policy, requested_completion_supervisor_owner_key, requested_completion_reviewer_quorum_threshold)
    \/ (phase = "InProgress") /\ \E requested_completion_policy \in WorkCompletionPolicyValues : \E requested_completion_supervisor_owner_key \in OptionWorkOwnerKeyValues : \E requested_completion_reviewer_quorum_threshold \in OptionU64Values : ClassifyCompletionPolicyMutationAdmissionUnchangedInProgress(requested_completion_policy, requested_completion_supervisor_owner_key, requested_completion_reviewer_quorum_threshold)
    \/ (phase = "Blocked") /\ \E requested_completion_policy \in WorkCompletionPolicyValues : \E requested_completion_supervisor_owner_key \in OptionWorkOwnerKeyValues : \E requested_completion_reviewer_quorum_threshold \in OptionU64Values : ClassifyCompletionPolicyMutationAdmissionUnchangedBlocked(requested_completion_policy, requested_completion_supervisor_owner_key, requested_completion_reviewer_quorum_threshold)
    \/ (phase = "Completed") /\ \E requested_completion_policy \in WorkCompletionPolicyValues : \E requested_completion_supervisor_owner_key \in OptionWorkOwnerKeyValues : \E requested_completion_reviewer_quorum_threshold \in OptionU64Values : ClassifyCompletionPolicyMutationAdmissionUnchangedCompleted(requested_completion_policy, requested_completion_supervisor_owner_key, requested_completion_reviewer_quorum_threshold)
    \/ (phase = "Cancelled") /\ \E requested_completion_policy \in WorkCompletionPolicyValues : \E requested_completion_supervisor_owner_key \in OptionWorkOwnerKeyValues : \E requested_completion_reviewer_quorum_threshold \in OptionU64Values : ClassifyCompletionPolicyMutationAdmissionUnchangedCancelled(requested_completion_policy, requested_completion_supervisor_owner_key, requested_completion_reviewer_quorum_threshold)
    \/ (phase = "Failed") /\ \E requested_completion_policy \in WorkCompletionPolicyValues : \E requested_completion_supervisor_owner_key \in OptionWorkOwnerKeyValues : \E requested_completion_reviewer_quorum_threshold \in OptionU64Values : ClassifyCompletionPolicyMutationAdmissionUnchangedFailed(requested_completion_policy, requested_completion_supervisor_owner_key, requested_completion_reviewer_quorum_threshold)
    \/ (phase = "Absent") /\ \E requested_completion_policy \in WorkCompletionPolicyValues : \E requested_completion_supervisor_owner_key \in OptionWorkOwnerKeyValues : \E requested_completion_reviewer_quorum_threshold \in OptionU64Values : ClassifyCompletionPolicyMutationAdmissionChangedAbsent(requested_completion_policy, requested_completion_supervisor_owner_key, requested_completion_reviewer_quorum_threshold)
    \/ (phase = "Open") /\ \E requested_completion_policy \in WorkCompletionPolicyValues : \E requested_completion_supervisor_owner_key \in OptionWorkOwnerKeyValues : \E requested_completion_reviewer_quorum_threshold \in OptionU64Values : ClassifyCompletionPolicyMutationAdmissionChangedOpen(requested_completion_policy, requested_completion_supervisor_owner_key, requested_completion_reviewer_quorum_threshold)
    \/ (phase = "InProgress") /\ \E requested_completion_policy \in WorkCompletionPolicyValues : \E requested_completion_supervisor_owner_key \in OptionWorkOwnerKeyValues : \E requested_completion_reviewer_quorum_threshold \in OptionU64Values : ClassifyCompletionPolicyMutationAdmissionChangedInProgress(requested_completion_policy, requested_completion_supervisor_owner_key, requested_completion_reviewer_quorum_threshold)
    \/ (phase = "Blocked") /\ \E requested_completion_policy \in WorkCompletionPolicyValues : \E requested_completion_supervisor_owner_key \in OptionWorkOwnerKeyValues : \E requested_completion_reviewer_quorum_threshold \in OptionU64Values : ClassifyCompletionPolicyMutationAdmissionChangedBlocked(requested_completion_policy, requested_completion_supervisor_owner_key, requested_completion_reviewer_quorum_threshold)
    \/ (phase = "Completed") /\ \E requested_completion_policy \in WorkCompletionPolicyValues : \E requested_completion_supervisor_owner_key \in OptionWorkOwnerKeyValues : \E requested_completion_reviewer_quorum_threshold \in OptionU64Values : ClassifyCompletionPolicyMutationAdmissionChangedCompleted(requested_completion_policy, requested_completion_supervisor_owner_key, requested_completion_reviewer_quorum_threshold)
    \/ (phase = "Cancelled") /\ \E requested_completion_policy \in WorkCompletionPolicyValues : \E requested_completion_supervisor_owner_key \in OptionWorkOwnerKeyValues : \E requested_completion_reviewer_quorum_threshold \in OptionU64Values : ClassifyCompletionPolicyMutationAdmissionChangedCancelled(requested_completion_policy, requested_completion_supervisor_owner_key, requested_completion_reviewer_quorum_threshold)
    \/ (phase = "Failed") /\ \E requested_completion_policy \in WorkCompletionPolicyValues : \E requested_completion_supervisor_owner_key \in OptionWorkOwnerKeyValues : \E requested_completion_reviewer_quorum_threshold \in OptionU64Values : ClassifyCompletionPolicyMutationAdmissionChangedFailed(requested_completion_policy, requested_completion_supervisor_owner_key, requested_completion_reviewer_quorum_threshold)
    \/ (phase = "Absent") /\ \E arg_completion_policy \in WorkCompletionPolicyValues : \E arg_completion_supervisor_owner_key \in OptionWorkOwnerKeyValues : \E requested_principal_owner_key \in OptionWorkOwnerKeyValues : \E requested_principal_kind \in OptionWorkOwnerKindValues : \E supplied_evidence_kind \in WorkConfirmationEvidenceObservationValues : ClassifyConfirmationAdmissionPrincipalRequiredAbsent(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind)
    \/ (phase = "Open") /\ \E arg_completion_policy \in WorkCompletionPolicyValues : \E arg_completion_supervisor_owner_key \in OptionWorkOwnerKeyValues : \E requested_principal_owner_key \in OptionWorkOwnerKeyValues : \E requested_principal_kind \in OptionWorkOwnerKindValues : \E supplied_evidence_kind \in WorkConfirmationEvidenceObservationValues : ClassifyConfirmationAdmissionPrincipalRequiredOpen(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind)
    \/ (phase = "InProgress") /\ \E arg_completion_policy \in WorkCompletionPolicyValues : \E arg_completion_supervisor_owner_key \in OptionWorkOwnerKeyValues : \E requested_principal_owner_key \in OptionWorkOwnerKeyValues : \E requested_principal_kind \in OptionWorkOwnerKindValues : \E supplied_evidence_kind \in WorkConfirmationEvidenceObservationValues : ClassifyConfirmationAdmissionPrincipalRequiredInProgress(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind)
    \/ (phase = "Blocked") /\ \E arg_completion_policy \in WorkCompletionPolicyValues : \E arg_completion_supervisor_owner_key \in OptionWorkOwnerKeyValues : \E requested_principal_owner_key \in OptionWorkOwnerKeyValues : \E requested_principal_kind \in OptionWorkOwnerKindValues : \E supplied_evidence_kind \in WorkConfirmationEvidenceObservationValues : ClassifyConfirmationAdmissionPrincipalRequiredBlocked(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind)
    \/ (phase = "Completed") /\ \E arg_completion_policy \in WorkCompletionPolicyValues : \E arg_completion_supervisor_owner_key \in OptionWorkOwnerKeyValues : \E requested_principal_owner_key \in OptionWorkOwnerKeyValues : \E requested_principal_kind \in OptionWorkOwnerKindValues : \E supplied_evidence_kind \in WorkConfirmationEvidenceObservationValues : ClassifyConfirmationAdmissionPrincipalRequiredCompleted(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind)
    \/ (phase = "Cancelled") /\ \E arg_completion_policy \in WorkCompletionPolicyValues : \E arg_completion_supervisor_owner_key \in OptionWorkOwnerKeyValues : \E requested_principal_owner_key \in OptionWorkOwnerKeyValues : \E requested_principal_kind \in OptionWorkOwnerKindValues : \E supplied_evidence_kind \in WorkConfirmationEvidenceObservationValues : ClassifyConfirmationAdmissionPrincipalRequiredCancelled(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind)
    \/ (phase = "Failed") /\ \E arg_completion_policy \in WorkCompletionPolicyValues : \E arg_completion_supervisor_owner_key \in OptionWorkOwnerKeyValues : \E requested_principal_owner_key \in OptionWorkOwnerKeyValues : \E requested_principal_kind \in OptionWorkOwnerKindValues : \E supplied_evidence_kind \in WorkConfirmationEvidenceObservationValues : ClassifyConfirmationAdmissionPrincipalRequiredFailed(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind)
    \/ (phase = "Absent") /\ \E arg_completion_policy \in WorkCompletionPolicyValues : \E arg_completion_supervisor_owner_key \in OptionWorkOwnerKeyValues : \E requested_principal_owner_key \in OptionWorkOwnerKeyValues : \E requested_principal_kind \in OptionWorkOwnerKindValues : \E supplied_evidence_kind \in WorkConfirmationEvidenceObservationValues : ClassifyConfirmationAdmissionPrincipalKindMismatchAbsent(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind)
    \/ (phase = "Open") /\ \E arg_completion_policy \in WorkCompletionPolicyValues : \E arg_completion_supervisor_owner_key \in OptionWorkOwnerKeyValues : \E requested_principal_owner_key \in OptionWorkOwnerKeyValues : \E requested_principal_kind \in OptionWorkOwnerKindValues : \E supplied_evidence_kind \in WorkConfirmationEvidenceObservationValues : ClassifyConfirmationAdmissionPrincipalKindMismatchOpen(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind)
    \/ (phase = "InProgress") /\ \E arg_completion_policy \in WorkCompletionPolicyValues : \E arg_completion_supervisor_owner_key \in OptionWorkOwnerKeyValues : \E requested_principal_owner_key \in OptionWorkOwnerKeyValues : \E requested_principal_kind \in OptionWorkOwnerKindValues : \E supplied_evidence_kind \in WorkConfirmationEvidenceObservationValues : ClassifyConfirmationAdmissionPrincipalKindMismatchInProgress(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind)
    \/ (phase = "Blocked") /\ \E arg_completion_policy \in WorkCompletionPolicyValues : \E arg_completion_supervisor_owner_key \in OptionWorkOwnerKeyValues : \E requested_principal_owner_key \in OptionWorkOwnerKeyValues : \E requested_principal_kind \in OptionWorkOwnerKindValues : \E supplied_evidence_kind \in WorkConfirmationEvidenceObservationValues : ClassifyConfirmationAdmissionPrincipalKindMismatchBlocked(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind)
    \/ (phase = "Completed") /\ \E arg_completion_policy \in WorkCompletionPolicyValues : \E arg_completion_supervisor_owner_key \in OptionWorkOwnerKeyValues : \E requested_principal_owner_key \in OptionWorkOwnerKeyValues : \E requested_principal_kind \in OptionWorkOwnerKindValues : \E supplied_evidence_kind \in WorkConfirmationEvidenceObservationValues : ClassifyConfirmationAdmissionPrincipalKindMismatchCompleted(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind)
    \/ (phase = "Cancelled") /\ \E arg_completion_policy \in WorkCompletionPolicyValues : \E arg_completion_supervisor_owner_key \in OptionWorkOwnerKeyValues : \E requested_principal_owner_key \in OptionWorkOwnerKeyValues : \E requested_principal_kind \in OptionWorkOwnerKindValues : \E supplied_evidence_kind \in WorkConfirmationEvidenceObservationValues : ClassifyConfirmationAdmissionPrincipalKindMismatchCancelled(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind)
    \/ (phase = "Failed") /\ \E arg_completion_policy \in WorkCompletionPolicyValues : \E arg_completion_supervisor_owner_key \in OptionWorkOwnerKeyValues : \E requested_principal_owner_key \in OptionWorkOwnerKeyValues : \E requested_principal_kind \in OptionWorkOwnerKindValues : \E supplied_evidence_kind \in WorkConfirmationEvidenceObservationValues : ClassifyConfirmationAdmissionPrincipalKindMismatchFailed(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind)
    \/ (phase = "Absent") /\ \E arg_completion_policy \in WorkCompletionPolicyValues : \E arg_completion_supervisor_owner_key \in OptionWorkOwnerKeyValues : \E requested_principal_owner_key \in OptionWorkOwnerKeyValues : \E requested_principal_kind \in OptionWorkOwnerKindValues : \E supplied_evidence_kind \in WorkConfirmationEvidenceObservationValues : ClassifyConfirmationAdmissionSupervisorMismatchAbsent(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind)
    \/ (phase = "Open") /\ \E arg_completion_policy \in WorkCompletionPolicyValues : \E arg_completion_supervisor_owner_key \in OptionWorkOwnerKeyValues : \E requested_principal_owner_key \in OptionWorkOwnerKeyValues : \E requested_principal_kind \in OptionWorkOwnerKindValues : \E supplied_evidence_kind \in WorkConfirmationEvidenceObservationValues : ClassifyConfirmationAdmissionSupervisorMismatchOpen(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind)
    \/ (phase = "InProgress") /\ \E arg_completion_policy \in WorkCompletionPolicyValues : \E arg_completion_supervisor_owner_key \in OptionWorkOwnerKeyValues : \E requested_principal_owner_key \in OptionWorkOwnerKeyValues : \E requested_principal_kind \in OptionWorkOwnerKindValues : \E supplied_evidence_kind \in WorkConfirmationEvidenceObservationValues : ClassifyConfirmationAdmissionSupervisorMismatchInProgress(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind)
    \/ (phase = "Blocked") /\ \E arg_completion_policy \in WorkCompletionPolicyValues : \E arg_completion_supervisor_owner_key \in OptionWorkOwnerKeyValues : \E requested_principal_owner_key \in OptionWorkOwnerKeyValues : \E requested_principal_kind \in OptionWorkOwnerKindValues : \E supplied_evidence_kind \in WorkConfirmationEvidenceObservationValues : ClassifyConfirmationAdmissionSupervisorMismatchBlocked(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind)
    \/ (phase = "Completed") /\ \E arg_completion_policy \in WorkCompletionPolicyValues : \E arg_completion_supervisor_owner_key \in OptionWorkOwnerKeyValues : \E requested_principal_owner_key \in OptionWorkOwnerKeyValues : \E requested_principal_kind \in OptionWorkOwnerKindValues : \E supplied_evidence_kind \in WorkConfirmationEvidenceObservationValues : ClassifyConfirmationAdmissionSupervisorMismatchCompleted(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind)
    \/ (phase = "Cancelled") /\ \E arg_completion_policy \in WorkCompletionPolicyValues : \E arg_completion_supervisor_owner_key \in OptionWorkOwnerKeyValues : \E requested_principal_owner_key \in OptionWorkOwnerKeyValues : \E requested_principal_kind \in OptionWorkOwnerKindValues : \E supplied_evidence_kind \in WorkConfirmationEvidenceObservationValues : ClassifyConfirmationAdmissionSupervisorMismatchCancelled(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind)
    \/ (phase = "Failed") /\ \E arg_completion_policy \in WorkCompletionPolicyValues : \E arg_completion_supervisor_owner_key \in OptionWorkOwnerKeyValues : \E requested_principal_owner_key \in OptionWorkOwnerKeyValues : \E requested_principal_kind \in OptionWorkOwnerKindValues : \E supplied_evidence_kind \in WorkConfirmationEvidenceObservationValues : ClassifyConfirmationAdmissionSupervisorMismatchFailed(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind)
    \/ (phase = "Absent") /\ \E arg_completion_policy \in WorkCompletionPolicyValues : \E arg_completion_supervisor_owner_key \in OptionWorkOwnerKeyValues : \E requested_principal_owner_key \in OptionWorkOwnerKeyValues : \E requested_principal_kind \in OptionWorkOwnerKindValues : \E supplied_evidence_kind \in WorkConfirmationEvidenceObservationValues : ClassifyConfirmationAdmissionSelfAttestEmptyAbsent(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind)
    \/ (phase = "Open") /\ \E arg_completion_policy \in WorkCompletionPolicyValues : \E arg_completion_supervisor_owner_key \in OptionWorkOwnerKeyValues : \E requested_principal_owner_key \in OptionWorkOwnerKeyValues : \E requested_principal_kind \in OptionWorkOwnerKindValues : \E supplied_evidence_kind \in WorkConfirmationEvidenceObservationValues : ClassifyConfirmationAdmissionSelfAttestEmptyOpen(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind)
    \/ (phase = "InProgress") /\ \E arg_completion_policy \in WorkCompletionPolicyValues : \E arg_completion_supervisor_owner_key \in OptionWorkOwnerKeyValues : \E requested_principal_owner_key \in OptionWorkOwnerKeyValues : \E requested_principal_kind \in OptionWorkOwnerKindValues : \E supplied_evidence_kind \in WorkConfirmationEvidenceObservationValues : ClassifyConfirmationAdmissionSelfAttestEmptyInProgress(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind)
    \/ (phase = "Blocked") /\ \E arg_completion_policy \in WorkCompletionPolicyValues : \E arg_completion_supervisor_owner_key \in OptionWorkOwnerKeyValues : \E requested_principal_owner_key \in OptionWorkOwnerKeyValues : \E requested_principal_kind \in OptionWorkOwnerKindValues : \E supplied_evidence_kind \in WorkConfirmationEvidenceObservationValues : ClassifyConfirmationAdmissionSelfAttestEmptyBlocked(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind)
    \/ (phase = "Completed") /\ \E arg_completion_policy \in WorkCompletionPolicyValues : \E arg_completion_supervisor_owner_key \in OptionWorkOwnerKeyValues : \E requested_principal_owner_key \in OptionWorkOwnerKeyValues : \E requested_principal_kind \in OptionWorkOwnerKindValues : \E supplied_evidence_kind \in WorkConfirmationEvidenceObservationValues : ClassifyConfirmationAdmissionSelfAttestEmptyCompleted(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind)
    \/ (phase = "Cancelled") /\ \E arg_completion_policy \in WorkCompletionPolicyValues : \E arg_completion_supervisor_owner_key \in OptionWorkOwnerKeyValues : \E requested_principal_owner_key \in OptionWorkOwnerKeyValues : \E requested_principal_kind \in OptionWorkOwnerKindValues : \E supplied_evidence_kind \in WorkConfirmationEvidenceObservationValues : ClassifyConfirmationAdmissionSelfAttestEmptyCancelled(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind)
    \/ (phase = "Failed") /\ \E arg_completion_policy \in WorkCompletionPolicyValues : \E arg_completion_supervisor_owner_key \in OptionWorkOwnerKeyValues : \E requested_principal_owner_key \in OptionWorkOwnerKeyValues : \E requested_principal_kind \in OptionWorkOwnerKindValues : \E supplied_evidence_kind \in WorkConfirmationEvidenceObservationValues : ClassifyConfirmationAdmissionSelfAttestEmptyFailed(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind)
    \/ (phase = "Absent") /\ \E arg_completion_policy \in WorkCompletionPolicyValues : \E arg_completion_supervisor_owner_key \in OptionWorkOwnerKeyValues : \E requested_principal_owner_key \in OptionWorkOwnerKeyValues : \E requested_principal_kind \in OptionWorkOwnerKindValues : \E supplied_evidence_kind \in WorkConfirmationEvidenceObservationValues : ClassifyConfirmationAdmissionEvidenceKindAbsent(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind)
    \/ (phase = "Open") /\ \E arg_completion_policy \in WorkCompletionPolicyValues : \E arg_completion_supervisor_owner_key \in OptionWorkOwnerKeyValues : \E requested_principal_owner_key \in OptionWorkOwnerKeyValues : \E requested_principal_kind \in OptionWorkOwnerKindValues : \E supplied_evidence_kind \in WorkConfirmationEvidenceObservationValues : ClassifyConfirmationAdmissionEvidenceKindOpen(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind)
    \/ (phase = "InProgress") /\ \E arg_completion_policy \in WorkCompletionPolicyValues : \E arg_completion_supervisor_owner_key \in OptionWorkOwnerKeyValues : \E requested_principal_owner_key \in OptionWorkOwnerKeyValues : \E requested_principal_kind \in OptionWorkOwnerKindValues : \E supplied_evidence_kind \in WorkConfirmationEvidenceObservationValues : ClassifyConfirmationAdmissionEvidenceKindInProgress(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind)
    \/ (phase = "Blocked") /\ \E arg_completion_policy \in WorkCompletionPolicyValues : \E arg_completion_supervisor_owner_key \in OptionWorkOwnerKeyValues : \E requested_principal_owner_key \in OptionWorkOwnerKeyValues : \E requested_principal_kind \in OptionWorkOwnerKindValues : \E supplied_evidence_kind \in WorkConfirmationEvidenceObservationValues : ClassifyConfirmationAdmissionEvidenceKindBlocked(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind)
    \/ (phase = "Completed") /\ \E arg_completion_policy \in WorkCompletionPolicyValues : \E arg_completion_supervisor_owner_key \in OptionWorkOwnerKeyValues : \E requested_principal_owner_key \in OptionWorkOwnerKeyValues : \E requested_principal_kind \in OptionWorkOwnerKindValues : \E supplied_evidence_kind \in WorkConfirmationEvidenceObservationValues : ClassifyConfirmationAdmissionEvidenceKindCompleted(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind)
    \/ (phase = "Cancelled") /\ \E arg_completion_policy \in WorkCompletionPolicyValues : \E arg_completion_supervisor_owner_key \in OptionWorkOwnerKeyValues : \E requested_principal_owner_key \in OptionWorkOwnerKeyValues : \E requested_principal_kind \in OptionWorkOwnerKindValues : \E supplied_evidence_kind \in WorkConfirmationEvidenceObservationValues : ClassifyConfirmationAdmissionEvidenceKindCancelled(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind)
    \/ (phase = "Failed") /\ \E arg_completion_policy \in WorkCompletionPolicyValues : \E arg_completion_supervisor_owner_key \in OptionWorkOwnerKeyValues : \E requested_principal_owner_key \in OptionWorkOwnerKeyValues : \E requested_principal_kind \in OptionWorkOwnerKindValues : \E supplied_evidence_kind \in WorkConfirmationEvidenceObservationValues : ClassifyConfirmationAdmissionEvidenceKindFailed(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind)
    \/ (phase = "Absent") /\ \E arg_completion_policy \in WorkCompletionPolicyValues : \E arg_completion_supervisor_owner_key \in OptionWorkOwnerKeyValues : \E requested_principal_owner_key \in OptionWorkOwnerKeyValues : \E requested_principal_kind \in OptionWorkOwnerKindValues : \E supplied_evidence_kind \in WorkConfirmationEvidenceObservationValues : ClassifyConfirmationAdmissionAdmittedAbsent(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind)
    \/ (phase = "Open") /\ \E arg_completion_policy \in WorkCompletionPolicyValues : \E arg_completion_supervisor_owner_key \in OptionWorkOwnerKeyValues : \E requested_principal_owner_key \in OptionWorkOwnerKeyValues : \E requested_principal_kind \in OptionWorkOwnerKindValues : \E supplied_evidence_kind \in WorkConfirmationEvidenceObservationValues : ClassifyConfirmationAdmissionAdmittedOpen(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind)
    \/ (phase = "InProgress") /\ \E arg_completion_policy \in WorkCompletionPolicyValues : \E arg_completion_supervisor_owner_key \in OptionWorkOwnerKeyValues : \E requested_principal_owner_key \in OptionWorkOwnerKeyValues : \E requested_principal_kind \in OptionWorkOwnerKindValues : \E supplied_evidence_kind \in WorkConfirmationEvidenceObservationValues : ClassifyConfirmationAdmissionAdmittedInProgress(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind)
    \/ (phase = "Blocked") /\ \E arg_completion_policy \in WorkCompletionPolicyValues : \E arg_completion_supervisor_owner_key \in OptionWorkOwnerKeyValues : \E requested_principal_owner_key \in OptionWorkOwnerKeyValues : \E requested_principal_kind \in OptionWorkOwnerKindValues : \E supplied_evidence_kind \in WorkConfirmationEvidenceObservationValues : ClassifyConfirmationAdmissionAdmittedBlocked(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind)
    \/ (phase = "Completed") /\ \E arg_completion_policy \in WorkCompletionPolicyValues : \E arg_completion_supervisor_owner_key \in OptionWorkOwnerKeyValues : \E requested_principal_owner_key \in OptionWorkOwnerKeyValues : \E requested_principal_kind \in OptionWorkOwnerKindValues : \E supplied_evidence_kind \in WorkConfirmationEvidenceObservationValues : ClassifyConfirmationAdmissionAdmittedCompleted(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind)
    \/ (phase = "Cancelled") /\ \E arg_completion_policy \in WorkCompletionPolicyValues : \E arg_completion_supervisor_owner_key \in OptionWorkOwnerKeyValues : \E requested_principal_owner_key \in OptionWorkOwnerKeyValues : \E requested_principal_kind \in OptionWorkOwnerKindValues : \E supplied_evidence_kind \in WorkConfirmationEvidenceObservationValues : ClassifyConfirmationAdmissionAdmittedCancelled(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind)
    \/ (phase = "Failed") /\ \E arg_completion_policy \in WorkCompletionPolicyValues : \E arg_completion_supervisor_owner_key \in OptionWorkOwnerKeyValues : \E requested_principal_owner_key \in OptionWorkOwnerKeyValues : \E requested_principal_kind \in OptionWorkOwnerKindValues : \E supplied_evidence_kind \in WorkConfirmationEvidenceObservationValues : ClassifyConfirmationAdmissionAdmittedFailed(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind)
    \/ (phase = "Absent") /\ \E arg_due_at_utc_ms \in OptionU64Values : \E arg_not_before_utc_ms \in OptionU64Values : \E arg_snoozed_until_utc_ms \in OptionU64Values : \E arg_completion_policy \in WorkCompletionPolicyValues : \E arg_completion_supervisor_owner_key \in OptionWorkOwnerKeyValues : \E arg_completion_reviewer_quorum_threshold \in OptionU64Values : \E arg_unresolved_blocker_count \in 0..2 : \E arg_failed_child_join_policy \in FailedChildJoinPolicyValues : \E arg_cancelled_child_join_policy \in CancelledChildJoinPolicyValues : \E admission_key \in OptionWorkAdmissionKeyRefValues : \E admission_request_digest \in OptionWorkAdmissionDigestRefValues : CreateOpenRejectedUnpairedAdmission(arg_due_at_utc_ms, arg_not_before_utc_ms, arg_snoozed_until_utc_ms, arg_completion_policy, arg_completion_supervisor_owner_key, arg_completion_reviewer_quorum_threshold, arg_unresolved_blocker_count, arg_failed_child_join_policy, arg_cancelled_child_join_policy, admission_key, admission_request_digest)
    \/ (phase = "Absent") /\ \E arg_due_at_utc_ms \in OptionU64Values : \E arg_not_before_utc_ms \in OptionU64Values : \E arg_snoozed_until_utc_ms \in OptionU64Values : \E arg_completion_policy \in WorkCompletionPolicyValues : \E arg_completion_supervisor_owner_key \in OptionWorkOwnerKeyValues : \E arg_completion_reviewer_quorum_threshold \in OptionU64Values : \E arg_unresolved_blocker_count \in 0..2 : \E arg_failed_child_join_policy \in FailedChildJoinPolicyValues : \E arg_cancelled_child_join_policy \in CancelledChildJoinPolicyValues : \E admission_key \in OptionWorkAdmissionKeyRefValues : \E admission_request_digest \in OptionWorkAdmissionDigestRefValues : CreateBlockedRejectedUnpairedAdmission(arg_due_at_utc_ms, arg_not_before_utc_ms, arg_snoozed_until_utc_ms, arg_completion_policy, arg_completion_supervisor_owner_key, arg_completion_reviewer_quorum_threshold, arg_unresolved_blocker_count, arg_failed_child_join_policy, arg_cancelled_child_join_policy, admission_key, admission_request_digest)
    \/ (phase = "Open") /\ \E expected_revision \in {revision} : \E arg_audience \in OptionWorkAudienceRefValues : SetAudienceOpen(expected_revision, arg_audience)
    \/ (phase = "InProgress") /\ \E expected_revision \in {revision} : \E arg_audience \in OptionWorkAudienceRefValues : SetAudienceInProgress(expected_revision, arg_audience)
    \/ (phase = "Blocked") /\ \E expected_revision \in {revision} : \E arg_audience \in OptionWorkAudienceRefValues : SetAudienceBlocked(expected_revision, arg_audience)
    \/ (phase = "Completed") /\ \E expected_revision \in {revision} : \E arg_audience \in OptionWorkAudienceRefValues : SetAudienceCompleted(expected_revision, arg_audience)
    \/ (phase = "Cancelled") /\ \E expected_revision \in {revision} : \E arg_audience \in OptionWorkAudienceRefValues : SetAudienceCancelled(expected_revision, arg_audience)
    \/ (phase = "Failed") /\ \E expected_revision \in {revision} : \E arg_audience \in OptionWorkAudienceRefValues : SetAudienceFailed(expected_revision, arg_audience)
    \/ TerminalStutter

absent_has_zero_revision == (IF (phase # "Absent") THEN TRUE ELSE (revision = 0))
live_has_positive_revision == (IF (phase = "Absent") THEN TRUE ELSE (revision > 0))
topology_snapshot_is_stateless == (IF (topology_item_keys = {}) THEN TRUE ELSE (IF (topology_edge_keys = {}) THEN TRUE ELSE (phase = "Absent")))
terminal_has_terminal_time == (IF ((phase # "Completed") /\ (phase # "Cancelled") /\ (phase # "Failed")) THEN TRUE ELSE (terminal_at_utc_ms # None))
claim_only_in_progress == (IF (claim_owner_key = None) THEN TRUE ELSE (phase = "InProgress"))
blocked_has_no_claim == (IF (phase # "Blocked") THEN TRUE ELSE (claim_owner_key = None))
terminal_has_no_claim == (IF ((phase # "Completed") /\ (phase # "Cancelled") /\ (phase # "Failed")) THEN TRUE ELSE (claim_owner_key = None))
supervisor_policy_has_owner == (IF (completion_policy # "Supervisor") THEN TRUE ELSE (completion_supervisor_owner_key # None))
non_supervisor_policy_has_no_owner == (IF (completion_policy = "Supervisor") THEN TRUE ELSE (completion_supervisor_owner_key = None))
reviewer_quorum_policy_has_positive_threshold == (IF (completion_policy # "ReviewerQuorum") THEN TRUE ELSE ((completion_reviewer_quorum_threshold # None) /\ ((IF "value" \in DOMAIN completion_reviewer_quorum_threshold THEN completion_reviewer_quorum_threshold["value"] ELSE None) > 0)))
non_reviewer_quorum_policy_has_no_threshold == (IF (completion_policy = "ReviewerQuorum") THEN TRUE ELSE (completion_reviewer_quorum_threshold = None))

CiStateConstraint == /\ model_step_count <= 5 /\ Cardinality(topology_item_keys) <= 1 /\ Cardinality(topology_edge_keys) <= 1 /\ Cardinality(blocks_reachability) <= 1 /\ Cardinality(parent_reachability) <= 1 /\ Cardinality(supervisor_confirmation_owner_keys) <= 1 /\ Cardinality(reviewer_confirmation_owner_keys) <= 1
DeepStateConstraint == /\ model_step_count <= 8 /\ Cardinality(topology_item_keys) <= 2 /\ Cardinality(topology_edge_keys) <= 2 /\ Cardinality(blocks_reachability) <= 2 /\ Cardinality(parent_reachability) <= 2 /\ Cardinality(supervisor_confirmation_owner_keys) <= 2 /\ Cardinality(reviewer_confirmation_owner_keys) <= 2

Spec == Init /\ [][Next]_vars

THEOREM Spec => []absent_has_zero_revision
THEOREM Spec => []live_has_positive_revision
THEOREM Spec => []topology_snapshot_is_stateless
THEOREM Spec => []terminal_has_terminal_time
THEOREM Spec => []claim_only_in_progress
THEOREM Spec => []blocked_has_no_claim
THEOREM Spec => []terminal_has_no_claim
THEOREM Spec => []supervisor_policy_has_owner
THEOREM Spec => []non_supervisor_policy_has_no_owner
THEOREM Spec => []reviewer_quorum_policy_has_positive_threshold
THEOREM Spec => []non_reviewer_quorum_policy_has_no_threshold

=============================================================================
