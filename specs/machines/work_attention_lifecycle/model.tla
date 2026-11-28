---- MODULE model ----
EXTENDS TLC, Naturals, Sequences, FiniteSets

\* Generated semantic machine model for WorkAttentionLifecycleMachine.

CONSTANTS AttentionDelegatedAuthorityValues, AttentionWeighingRecordValues, AttentionWeighingVerdictValues, BooleanValues, NatValues, WorkAttentionBindingKeyValues, WorkAttentionModeValues

None == [tag |-> "none", value |-> "none"]
Some(v) == [tag |-> "some", value |-> v]

OptionU64Values == {None} \cup {Some(x) : x \in NatValues}
OptionWorkAttentionBindingKeyValues == {None} \cup {Some(x) : x \in WorkAttentionBindingKeyValues}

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

VARIABLES phase, model_step_count, revision, paused_until_utc_ms, superseded_by_binding_key, terminal_at_utc_ms, weighing_record, weighed_item_revision, bound_claimed_at_utc_ms, weighing_starts

vars == << phase, model_step_count, revision, paused_until_utc_ms, superseded_by_binding_key, terminal_at_utc_ms, weighing_record, weighed_item_revision, bound_claimed_at_utc_ms, weighing_starts >>

attention_claim_live(claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms) == ((claimed_at_utc_ms > 0) /\ (IF (lease_expires_at_utc_ms = 0) THEN TRUE ELSE (lease_expires_at_utc_ms > now_utc_ms)))
attention_can_close_own_review_item(mode, delegated_authority) == ((IF (mode = "Review") THEN TRUE ELSE (mode = "Falsify")) /\ (delegated_authority = "CloseOwnReviewItem"))
attention_can_link(mode) == (mode = "Coordinate")
attention_can_create(mode) == (mode = "Coordinate")
attention_can_block(mode) == (mode = "Pursue")
attention_can_update(mode) == (IF (mode = "Pursue") THEN TRUE ELSE (mode = "Coordinate"))
attention_can_release(mode) == (mode = "Pursue")
attention_can_add_evidence(mode) == (mode # "Observe")
attention_can_get(mode) == (IF (mode = "Pursue") THEN TRUE ELSE (IF (mode = "Coordinate") THEN TRUE ELSE (IF (mode = "Review") THEN TRUE ELSE (IF (mode = "Falsify") THEN TRUE ELSE (IF (mode = "Judge") THEN TRUE ELSE (mode = "Observe"))))))
attention_is_adversarial(mode) == (IF (mode = "Review") THEN TRUE ELSE (IF (mode = "Falsify") THEN TRUE ELSE (mode = "Observe")))
attention_claim_stands(bound_at_utc_ms, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms) == (IF ((bound_at_utc_ms = 0) /\ (attention_claim_live(claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms) = FALSE)) THEN TRUE ELSE ((bound_at_utc_ms # 0) /\ attention_claim_live(claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms) /\ (bound_at_utc_ms = claimed_at_utc_ms)))
attention_can_close_if_policy_allows(mode, delegated_authority) == ((delegated_authority = "CloseIfPolicyAllows") /\ (attention_is_adversarial(mode) = FALSE))
attention_can_link_derived_from(mode) == attention_can_link(mode)
attention_can_link_related(mode) == attention_can_link(mode)
attention_can_link_parent(mode) == attention_can_link(mode)

Init ==
    /\ phase = "Active"
    /\ model_step_count = 0
    /\ revision = 1
    /\ paused_until_utc_ms = None
    /\ superseded_by_binding_key = None
    /\ terminal_at_utc_ms = None
    /\ weighing_record = "NoRecord"
    /\ weighed_item_revision = 0
    /\ bound_claimed_at_utc_ms = 0
    /\ weighing_starts = 0

TerminalStutter ==
    /\ phase = "Superseded" \/ phase = "Stopped"
    /\ UNCHANGED vars

\* Named UNCHANGED frames. One definition per distinct frame; every action
\* that leaves those variables unchanged references the definition by name.
UnchangedFrame_020345f2e851ac87 == UNCHANGED << superseded_by_binding_key, terminal_at_utc_ms, weighing_record, weighed_item_revision, bound_claimed_at_utc_ms, weighing_starts >>
UnchangedFrame_44f8481633871454 == UNCHANGED << revision, paused_until_utc_ms, superseded_by_binding_key, terminal_at_utc_ms, bound_claimed_at_utc_ms >>
UnchangedFrame_5f82d43b1befede0 == UNCHANGED << revision, paused_until_utc_ms, superseded_by_binding_key, terminal_at_utc_ms, bound_claimed_at_utc_ms, weighing_starts >>
UnchangedFrame_7b062bcbbcd37783 == UNCHANGED << weighing_record, weighed_item_revision, bound_claimed_at_utc_ms, weighing_starts >>
UnchangedFrame_b893ba209cc9f139 == UNCHANGED << revision, paused_until_utc_ms, superseded_by_binding_key, terminal_at_utc_ms, weighing_record, weighed_item_revision, bound_claimed_at_utc_ms, weighing_starts >>
UnchangedFrame_bc4e37b5273664db == UNCHANGED << revision, paused_until_utc_ms, superseded_by_binding_key, terminal_at_utc_ms, weighing_record, weighed_item_revision, weighing_starts >>
UnchangedFrame_c49e6360aa54c3a4 == UNCHANGED << revision, paused_until_utc_ms, superseded_by_binding_key, terminal_at_utc_ms, weighing_starts >>
UnchangedFrame_d43dfe57f841e38d == UNCHANGED << revision, paused_until_utc_ms, superseded_by_binding_key, terminal_at_utc_ms, weighed_item_revision, bound_claimed_at_utc_ms, weighing_starts >>
UnchangedFrame_e3d128a9ef160661 == UNCHANGED << superseded_by_binding_key, weighing_record, weighed_item_revision, bound_claimed_at_utc_ms, weighing_starts >>

PauseActive(expected_revision, until_utc_ms) ==
    /\ phase = "Active"
    /\ (revision = expected_revision)
    /\ phase' = "Paused"
    /\ model_step_count' = model_step_count + 1
    /\ revision' = (revision) + 1
    /\ paused_until_utc_ms' = until_utc_ms
    /\ UnchangedFrame_020345f2e851ac87


PausePaused(expected_revision, until_utc_ms) ==
    /\ phase = "Paused"
    /\ (revision = expected_revision)
    /\ phase' = "Paused"
    /\ model_step_count' = model_step_count + 1
    /\ revision' = (revision) + 1
    /\ paused_until_utc_ms' = until_utc_ms
    /\ UnchangedFrame_020345f2e851ac87


ResumePaused(expected_revision) ==
    /\ phase = "Paused"
    /\ (revision = expected_revision)
    /\ phase' = "Active"
    /\ model_step_count' = model_step_count + 1
    /\ revision' = (revision) + 1
    /\ paused_until_utc_ms' = None
    /\ UnchangedFrame_020345f2e851ac87


SupersedeActive(expected_revision, arg_superseded_by_binding_key, at_utc_ms) ==
    /\ phase = "Active"
    /\ (revision = expected_revision)
    /\ phase' = "Superseded"
    /\ model_step_count' = model_step_count + 1
    /\ revision' = (revision) + 1
    /\ paused_until_utc_ms' = None
    /\ superseded_by_binding_key' = Some(arg_superseded_by_binding_key)
    /\ terminal_at_utc_ms' = Some(at_utc_ms)
    /\ UnchangedFrame_7b062bcbbcd37783


SupersedePaused(expected_revision, arg_superseded_by_binding_key, at_utc_ms) ==
    /\ phase = "Paused"
    /\ (revision = expected_revision)
    /\ phase' = "Superseded"
    /\ model_step_count' = model_step_count + 1
    /\ revision' = (revision) + 1
    /\ paused_until_utc_ms' = None
    /\ superseded_by_binding_key' = Some(arg_superseded_by_binding_key)
    /\ terminal_at_utc_ms' = Some(at_utc_ms)
    /\ UnchangedFrame_7b062bcbbcd37783


StopActive(expected_revision, at_utc_ms) ==
    /\ phase = "Active"
    /\ (revision = expected_revision)
    /\ phase' = "Stopped"
    /\ model_step_count' = model_step_count + 1
    /\ revision' = (revision) + 1
    /\ paused_until_utc_ms' = None
    /\ terminal_at_utc_ms' = Some(at_utc_ms)
    /\ UnchangedFrame_e3d128a9ef160661


StopPaused(expected_revision, at_utc_ms) ==
    /\ phase = "Paused"
    /\ (revision = expected_revision)
    /\ phase' = "Stopped"
    /\ model_step_count' = model_step_count + 1
    /\ revision' = (revision) + 1
    /\ paused_until_utc_ms' = None
    /\ terminal_at_utc_ms' = Some(at_utc_ms)
    /\ UnchangedFrame_e3d128a9ef160661


ClassifyEligibilityActive(now_utc_ms) ==
    /\ phase = "Active"
    /\ phase' = "Active"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_b893ba209cc9f139


ClassifyEligibilityPausedElapsed(now_utc_ms) ==
    /\ phase = "Paused"
    /\ ((paused_until_utc_ms # None) /\ ((IF "value" \in DOMAIN paused_until_utc_ms THEN paused_until_utc_ms["value"] ELSE None) <= now_utc_ms))
    /\ phase' = "Paused"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_b893ba209cc9f139


ClassifyEligibilityPausedPending(now_utc_ms) ==
    /\ phase = "Paused"
    /\ (IF (paused_until_utc_ms = None) THEN TRUE ELSE ((IF "value" \in DOMAIN paused_until_utc_ms THEN paused_until_utc_ms["value"] ELSE None) > now_utc_ms))
    /\ phase' = "Paused"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_b893ba209cc9f139


ClassifyEligibilitySuperseded(now_utc_ms) ==
    /\ phase = "Superseded"
    /\ phase' = "Superseded"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_b893ba209cc9f139


ClassifyEligibilityStopped(now_utc_ms) ==
    /\ phase = "Stopped"
    /\ phase' = "Stopped"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_b893ba209cc9f139


ClassifyAuthorityActive(mode, delegated_authority) ==
    /\ phase = "Active"
    /\ phase' = "Active"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_b893ba209cc9f139


ClassifyAuthorityPaused(mode, delegated_authority) ==
    /\ phase = "Paused"
    /\ phase' = "Paused"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_b893ba209cc9f139


ClassifyAuthoritySuperseded(mode, delegated_authority) ==
    /\ phase = "Superseded"
    /\ phase' = "Superseded"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_b893ba209cc9f139


ClassifyAuthorityStopped(mode, delegated_authority) ==
    /\ phase = "Stopped"
    /\ phase' = "Stopped"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_b893ba209cc9f139


ClassifyWeighingNoRecord(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms) ==
    /\ phase = "Active"
    /\ (weighing_record = "NoRecord")
    /\ phase' = "Active"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_b893ba209cc9f139


ClassifyWeighingClaimLost(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms) ==
    /\ phase = "Active"
    /\ (weighing_record # "NoRecord")
    /\ (bound_claimed_at_utc_ms # 0)
    /\ (attention_claim_live(claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms) = FALSE)
    /\ phase' = "Active"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_b893ba209cc9f139


ClassifyWeighingClaimChanged(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms) ==
    /\ phase = "Active"
    /\ (weighing_record # "NoRecord")
    /\ attention_claim_live(claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms)
    /\ (bound_claimed_at_utc_ms # claimed_at_utc_ms)
    /\ phase' = "Active"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_b893ba209cc9f139


ClassifyWeighingNeverWeighed(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms) ==
    /\ phase = "Active"
    /\ (weighing_record = "NeverWeighed")
    /\ attention_claim_stands(bound_claimed_at_utc_ms, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms)
    /\ phase' = "Active"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_b893ba209cc9f139


ClassifyWeighingStartedBehind(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms) ==
    /\ phase = "Active"
    /\ (weighing_record = "Started")
    /\ attention_claim_stands(bound_claimed_at_utc_ms, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms)
    /\ (weighed_item_revision < item_revision)
    /\ phase' = "Active"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_b893ba209cc9f139


ClassifyWeighingStartedCurrent(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms) ==
    /\ phase = "Active"
    /\ (weighing_record = "Started")
    /\ attention_claim_stands(bound_claimed_at_utc_ms, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms)
    /\ (weighed_item_revision >= item_revision)
    /\ phase' = "Active"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_b893ba209cc9f139


ClassifyWeighingBehind(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms) ==
    /\ phase = "Active"
    /\ (IF (weighing_record = "Baselined") THEN TRUE ELSE (weighing_record = "Weighed"))
    /\ attention_claim_stands(bound_claimed_at_utc_ms, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms)
    /\ (weighed_item_revision < item_revision)
    /\ phase' = "Active"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_b893ba209cc9f139


ClassifyWeighingCurrent(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms) ==
    /\ phase = "Active"
    /\ (IF (weighing_record = "Baselined") THEN TRUE ELSE (weighing_record = "Weighed"))
    /\ attention_claim_stands(bound_claimed_at_utc_ms, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms)
    /\ (weighed_item_revision >= item_revision)
    /\ phase' = "Active"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_b893ba209cc9f139


ClassifyWeighingNotActivePaused(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms) ==
    /\ phase = "Paused"
    /\ phase' = "Paused"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_b893ba209cc9f139


ClassifyWeighingNotActiveSuperseded(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms) ==
    /\ phase = "Superseded"
    /\ phase' = "Superseded"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_b893ba209cc9f139


ClassifyWeighingNotActiveStopped(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms) ==
    /\ phase = "Stopped"
    /\ phase' = "Stopped"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_b893ba209cc9f139


MarkUnweighedClaimed(expected_revision, item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms) ==
    /\ phase = "Active"
    /\ (revision = expected_revision)
    /\ attention_claim_live(claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms)
    /\ (weighing_record # "Started")
    /\ (IF ((weighing_record # "Baselined") /\ (weighing_record # "Weighed")) THEN TRUE ELSE (item_revision > weighed_item_revision))
    /\ phase' = "Active"
    /\ model_step_count' = model_step_count + 1
    /\ weighing_record' = "NeverWeighed"
    /\ weighed_item_revision' = 0
    /\ bound_claimed_at_utc_ms' = claimed_at_utc_ms
    /\ UnchangedFrame_c49e6360aa54c3a4


MarkUnweighedUnclaimed(expected_revision, item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms) ==
    /\ phase = "Active"
    /\ (revision = expected_revision)
    /\ (attention_claim_live(claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms) = FALSE)
    /\ (weighing_record # "Started")
    /\ (IF ((weighing_record # "Baselined") /\ (weighing_record # "Weighed")) THEN TRUE ELSE (item_revision > weighed_item_revision))
    /\ phase' = "Active"
    /\ model_step_count' = model_step_count + 1
    /\ weighing_record' = "NeverWeighed"
    /\ weighed_item_revision' = 0
    /\ UnchangedFrame_5f82d43b1befede0


BindClaimActive(claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms) ==
    /\ phase = "Active"
    /\ (weighing_record # "NoRecord")
    /\ attention_claim_live(claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms)
    /\ (bound_claimed_at_utc_ms # claimed_at_utc_ms)
    /\ phase' = "Active"
    /\ model_step_count' = model_step_count + 1
    /\ bound_claimed_at_utc_ms' = claimed_at_utc_ms
    /\ UnchangedFrame_bc4e37b5273664db


TurnStartFirst(expected_revision, projected_item_revision, item_revision, offered_starts, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms) ==
    /\ phase = "Active"
    /\ (revision = expected_revision)
    /\ (projected_item_revision = item_revision)
    /\ (item_revision > 0)
    /\ attention_claim_stands(bound_claimed_at_utc_ms, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms)
    /\ (weighing_starts = offered_starts)
    /\ (IF (weighing_record = "NeverWeighed") THEN TRUE ELSE ((IF (weighing_record = "Baselined") THEN TRUE ELSE (weighing_record = "Weighed")) /\ (item_revision > weighed_item_revision)))
    /\ phase' = "Active"
    /\ model_step_count' = model_step_count + 1
    /\ weighing_record' = "Started"
    /\ weighed_item_revision' = item_revision
    /\ weighing_starts' = (weighing_starts) + 1
    /\ UnchangedFrame_44f8481633871454


TurnCompletedActive(expected_revision, item_revision, offered_starts) ==
    /\ phase = "Active"
    /\ (revision = expected_revision)
    /\ (weighing_record = "Started")
    /\ (weighed_item_revision = item_revision)
    /\ (weighing_starts > offered_starts)
    /\ phase' = "Active"
    /\ model_step_count' = model_step_count + 1
    /\ weighing_record' = "Weighed"
    /\ UnchangedFrame_d43dfe57f841e38d


Next ==
    \/ (phase = "Active") /\ \E expected_revision \in {revision} : \E until_utc_ms \in OptionU64Values : PauseActive(expected_revision, until_utc_ms)
    \/ (phase = "Paused") /\ \E expected_revision \in {revision} : \E until_utc_ms \in OptionU64Values : PausePaused(expected_revision, until_utc_ms)
    \/ (phase = "Paused") /\ \E expected_revision \in {revision} : ResumePaused(expected_revision)
    \/ (phase = "Active") /\ \E expected_revision \in {revision} : \E arg_superseded_by_binding_key \in WorkAttentionBindingKeyValues : \E at_utc_ms \in 0..2 : SupersedeActive(expected_revision, arg_superseded_by_binding_key, at_utc_ms)
    \/ (phase = "Paused") /\ \E expected_revision \in {revision} : \E arg_superseded_by_binding_key \in WorkAttentionBindingKeyValues : \E at_utc_ms \in 0..2 : SupersedePaused(expected_revision, arg_superseded_by_binding_key, at_utc_ms)
    \/ (phase = "Active") /\ \E expected_revision \in {revision} : \E at_utc_ms \in 0..2 : StopActive(expected_revision, at_utc_ms)
    \/ (phase = "Paused") /\ \E expected_revision \in {revision} : \E at_utc_ms \in 0..2 : StopPaused(expected_revision, at_utc_ms)
    \/ (phase = "Active") /\ \E now_utc_ms \in 0..2 : ClassifyEligibilityActive(now_utc_ms)
    \/ (phase = "Paused") /\ \E now_utc_ms \in 0..2 : ClassifyEligibilityPausedElapsed(now_utc_ms)
    \/ (phase = "Paused") /\ \E now_utc_ms \in 0..2 : ClassifyEligibilityPausedPending(now_utc_ms)
    \/ (phase = "Superseded") /\ \E now_utc_ms \in 0..2 : ClassifyEligibilitySuperseded(now_utc_ms)
    \/ (phase = "Stopped") /\ \E now_utc_ms \in 0..2 : ClassifyEligibilityStopped(now_utc_ms)
    \/ (phase = "Active") /\ \E mode \in WorkAttentionModeValues : \E delegated_authority \in AttentionDelegatedAuthorityValues : ClassifyAuthorityActive(mode, delegated_authority)
    \/ (phase = "Paused") /\ \E mode \in WorkAttentionModeValues : \E delegated_authority \in AttentionDelegatedAuthorityValues : ClassifyAuthorityPaused(mode, delegated_authority)
    \/ (phase = "Superseded") /\ \E mode \in WorkAttentionModeValues : \E delegated_authority \in AttentionDelegatedAuthorityValues : ClassifyAuthoritySuperseded(mode, delegated_authority)
    \/ (phase = "Stopped") /\ \E mode \in WorkAttentionModeValues : \E delegated_authority \in AttentionDelegatedAuthorityValues : ClassifyAuthorityStopped(mode, delegated_authority)
    \/ (phase = "Active") /\ \E item_revision \in 0..2 : \E claimed_at_utc_ms \in 0..2 : \E lease_expires_at_utc_ms \in 0..2 : \E now_utc_ms \in 0..2 : ClassifyWeighingNoRecord(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms)
    \/ (phase = "Active") /\ \E item_revision \in 0..2 : \E claimed_at_utc_ms \in 0..2 : \E lease_expires_at_utc_ms \in 0..2 : \E now_utc_ms \in 0..2 : ClassifyWeighingClaimLost(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms)
    \/ (phase = "Active") /\ \E item_revision \in 0..2 : \E claimed_at_utc_ms \in 0..2 : \E lease_expires_at_utc_ms \in 0..2 : \E now_utc_ms \in 0..2 : ClassifyWeighingClaimChanged(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms)
    \/ (phase = "Active") /\ \E item_revision \in 0..2 : \E claimed_at_utc_ms \in 0..2 : \E lease_expires_at_utc_ms \in 0..2 : \E now_utc_ms \in 0..2 : ClassifyWeighingNeverWeighed(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms)
    \/ (phase = "Active") /\ \E item_revision \in 0..2 : \E claimed_at_utc_ms \in 0..2 : \E lease_expires_at_utc_ms \in 0..2 : \E now_utc_ms \in 0..2 : ClassifyWeighingStartedBehind(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms)
    \/ (phase = "Active") /\ \E item_revision \in 0..2 : \E claimed_at_utc_ms \in 0..2 : \E lease_expires_at_utc_ms \in 0..2 : \E now_utc_ms \in 0..2 : ClassifyWeighingStartedCurrent(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms)
    \/ (phase = "Active") /\ \E item_revision \in 0..2 : \E claimed_at_utc_ms \in 0..2 : \E lease_expires_at_utc_ms \in 0..2 : \E now_utc_ms \in 0..2 : ClassifyWeighingBehind(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms)
    \/ (phase = "Active") /\ \E item_revision \in 0..2 : \E claimed_at_utc_ms \in 0..2 : \E lease_expires_at_utc_ms \in 0..2 : \E now_utc_ms \in 0..2 : ClassifyWeighingCurrent(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms)
    \/ (phase = "Paused") /\ \E item_revision \in 0..2 : \E claimed_at_utc_ms \in 0..2 : \E lease_expires_at_utc_ms \in 0..2 : \E now_utc_ms \in 0..2 : ClassifyWeighingNotActivePaused(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms)
    \/ (phase = "Superseded") /\ \E item_revision \in 0..2 : \E claimed_at_utc_ms \in 0..2 : \E lease_expires_at_utc_ms \in 0..2 : \E now_utc_ms \in 0..2 : ClassifyWeighingNotActiveSuperseded(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms)
    \/ (phase = "Stopped") /\ \E item_revision \in 0..2 : \E claimed_at_utc_ms \in 0..2 : \E lease_expires_at_utc_ms \in 0..2 : \E now_utc_ms \in 0..2 : ClassifyWeighingNotActiveStopped(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms)
    \/ (phase = "Active") /\ \E expected_revision \in {revision} : \E item_revision \in 0..2 : \E claimed_at_utc_ms \in 0..2 : \E lease_expires_at_utc_ms \in 0..2 : \E now_utc_ms \in 0..2 : MarkUnweighedClaimed(expected_revision, item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms)
    \/ (phase = "Active") /\ \E expected_revision \in {revision} : \E item_revision \in 0..2 : \E claimed_at_utc_ms \in 0..2 : \E lease_expires_at_utc_ms \in 0..2 : \E now_utc_ms \in 0..2 : MarkUnweighedUnclaimed(expected_revision, item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms)
    \/ (phase = "Active") /\ \E claimed_at_utc_ms \in 0..2 : \E lease_expires_at_utc_ms \in 0..2 : \E now_utc_ms \in 0..2 : BindClaimActive(claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms)
    \/ (phase = "Active") /\ \E expected_revision \in {revision} : \E projected_item_revision \in 0..2 : \E item_revision \in 0..2 : \E offered_starts \in 0..2 : \E claimed_at_utc_ms \in 0..2 : \E lease_expires_at_utc_ms \in 0..2 : \E now_utc_ms \in 0..2 : TurnStartFirst(expected_revision, projected_item_revision, item_revision, offered_starts, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms)
    \/ (phase = "Active") /\ \E expected_revision \in {revision} : \E item_revision \in 0..2 : \E offered_starts \in 0..2 : TurnCompletedActive(expected_revision, item_revision, offered_starts)
    \/ TerminalStutter

live_has_no_terminal_time == (IF ((phase # "Active") /\ (phase # "Paused")) THEN TRUE ELSE (terminal_at_utc_ms = None))
paused_has_pause_state == (IF (phase = "Paused") THEN TRUE ELSE (paused_until_utc_ms = None))
superseded_records_successor == (IF (phase # "Superseded") THEN TRUE ELSE (superseded_by_binding_key # None))
unrecorded_carries_no_revision == (IF ((weighing_record # "NoRecord") /\ (weighing_record # "NeverWeighed")) THEN TRUE ELSE (weighed_item_revision = 0))
unrecorded_is_unbound == (IF (weighing_record # "NoRecord") THEN TRUE ELSE ((bound_claimed_at_utc_ms = 0) /\ (weighing_starts = 0)))

CiStateConstraint == /\ model_step_count <= 6
DeepStateConstraint == /\ model_step_count <= 8

Spec == Init /\ [][Next]_vars

THEOREM Spec => []live_has_no_terminal_time
THEOREM Spec => []paused_has_pause_state
THEOREM Spec => []superseded_records_successor
THEOREM Spec => []unrecorded_carries_no_revision
THEOREM Spec => []unrecorded_is_unbound

=============================================================================
