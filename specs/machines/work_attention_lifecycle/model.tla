---- MODULE model ----
EXTENDS TLC, Naturals, Sequences, FiniteSets

\* Generated semantic machine model for WorkAttentionLifecycleMachine.

CONSTANTS AttentionAttemptVerdictValues, AttentionBindingCreatorValues, AttentionContinuityCauseValues, AttentionDelegatedAuthorityValues, AttentionHandoverDeduplicationValues, AttentionReconciliationGrantValues, AttentionReconciliationScopeValues, AttentionRunTerminalValues, AttentionWeighingOriginValues, AttentionWeighingRecordValues, AttentionWeighingVerdictValues, AttentionWriteAttributionValues, BooleanValues, NatValues, WorkAttentionBindingKeyValues, WorkAttentionModeValues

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

VARIABLES phase, model_step_count, revision, paused_until_utc_ms, superseded_by_binding_key, terminal_at_utc_ms, weighing_record, weighed_item_revision, bound_claimed_at_utc_ms, weighing_starts, started_claimed_at_utc_ms, incomplete_end_starts, marked_item_revision, started_over_record, started_over_item_revision, own_writes_through_item_revision

vars == << phase, model_step_count, revision, paused_until_utc_ms, superseded_by_binding_key, terminal_at_utc_ms, weighing_record, weighed_item_revision, bound_claimed_at_utc_ms, weighing_starts, started_claimed_at_utc_ms, incomplete_end_starts, marked_item_revision, started_over_record, started_over_item_revision, own_writes_through_item_revision >>

attention_replaced_turn_owed(replaced_record, replaced_weighed_item_revision, item_revision) == (IF (replaced_record = "NeverWeighed") THEN TRUE ELSE ((IF (replaced_record = "Baselined") THEN TRUE ELSE (replaced_record = "Weighed")) /\ (replaced_weighed_item_revision < item_revision)))
attention_store_level(ledger_store_seen, store_sequence) == (ledger_store_seen = Some(store_sequence))
attention_continuity_carried(witness_names_ledger, witness_epoch, ledger_epoch, witness_starts, ledger_starts, witness_resolutions, ledger_resolutions) == (IF (witness_names_ledger = TRUE) THEN ((witness_epoch = ledger_epoch) /\ (witness_starts = ledger_starts) /\ (witness_resolutions = ledger_resolutions)) ELSE FALSE)
attention_claim_live(claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms) == (IF (claimed_at_utc_ms > 0) THEN (IF (lease_expires_at_utc_ms = 0) THEN TRUE ELSE (lease_expires_at_utc_ms > now_utc_ms)) ELSE FALSE)
attention_can_close_own_review_item(mode, delegated_authority) == ((IF (mode = "Review") THEN TRUE ELSE (mode = "Falsify")) /\ (delegated_authority = "CloseOwnReviewItem"))
attention_can_link(mode) == (mode = "Coordinate")
attention_can_create(mode) == (mode = "Coordinate")
attention_can_block(mode) == (mode = "Pursue")
attention_can_update(mode) == (IF (mode = "Pursue") THEN TRUE ELSE (mode = "Coordinate"))
attention_can_release(mode) == (mode = "Pursue")
attention_can_add_evidence(mode) == (mode # "Observe")
attention_can_get(mode) == (IF (mode = "Pursue") THEN TRUE ELSE (IF (mode = "Coordinate") THEN TRUE ELSE (IF (mode = "Review") THEN TRUE ELSE (IF (mode = "Falsify") THEN TRUE ELSE (IF (mode = "Judge") THEN TRUE ELSE (mode = "Observe"))))))
attention_is_adversarial(mode) == (IF (mode = "Review") THEN TRUE ELSE (IF (mode = "Falsify") THEN TRUE ELSE (mode = "Observe")))
attention_claim_stands(bound_at_utc_ms, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere) == (IF ((bound_at_utc_ms = 0) /\ (attention_claim_live(claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms) = FALSE) /\ (claimed_at_utc_ms = 0) /\ (claim_held_elsewhere = FALSE)) THEN TRUE ELSE ((bound_at_utc_ms # 0) /\ attention_claim_live(claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms) /\ (bound_at_utc_ms = claimed_at_utc_ms)))
attention_claim_not_lost(bound_at_utc_ms, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere) == (IF attention_claim_live(claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms) THEN TRUE ELSE ((bound_at_utc_ms = 0) /\ (claimed_at_utc_ms = 0) /\ (claim_held_elsewhere = FALSE)))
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
    /\ started_claimed_at_utc_ms = 0
    /\ incomplete_end_starts = 0
    /\ marked_item_revision = 0
    /\ started_over_record = "NoRecord"
    /\ started_over_item_revision = 0
    /\ own_writes_through_item_revision = 0

TerminalStutter ==
    /\ phase = "Superseded" \/ phase = "Stopped"
    /\ UNCHANGED vars

\* Named UNCHANGED frames. One definition per distinct frame; every action
\* that leaves those variables unchanged references the definition by name.
UnchangedFrame_051b2d005d33bf2f == UNCHANGED << revision, paused_until_utc_ms, superseded_by_binding_key, terminal_at_utc_ms, bound_claimed_at_utc_ms, weighing_starts, started_claimed_at_utc_ms, incomplete_end_starts, started_over_record, started_over_item_revision >>
UnchangedFrame_05b745b344c2d5be == UNCHANGED << revision, paused_until_utc_ms, superseded_by_binding_key, terminal_at_utc_ms, weighed_item_revision, bound_claimed_at_utc_ms, weighing_starts, started_claimed_at_utc_ms, marked_item_revision >>
UnchangedFrame_065d76bbc12b45c7 == UNCHANGED << revision, paused_until_utc_ms, superseded_by_binding_key, terminal_at_utc_ms, weighing_record, weighed_item_revision, bound_claimed_at_utc_ms, weighing_starts, started_claimed_at_utc_ms, marked_item_revision, started_over_record, started_over_item_revision, own_writes_through_item_revision >>
UnchangedFrame_180c954c1242d567 == UNCHANGED << revision, paused_until_utc_ms, superseded_by_binding_key, terminal_at_utc_ms, weighing_record, weighed_item_revision, weighing_starts, started_claimed_at_utc_ms, incomplete_end_starts, marked_item_revision, started_over_record, started_over_item_revision, own_writes_through_item_revision >>
UnchangedFrame_3ba99e497b8db985 == UNCHANGED << revision, paused_until_utc_ms, superseded_by_binding_key, terminal_at_utc_ms, weighing_record, weighed_item_revision, bound_claimed_at_utc_ms, weighing_starts, started_claimed_at_utc_ms, incomplete_end_starts, marked_item_revision, started_over_record, started_over_item_revision, own_writes_through_item_revision >>
UnchangedFrame_58b51e70bd003431 == UNCHANGED << revision, paused_until_utc_ms, superseded_by_binding_key, terminal_at_utc_ms, bound_claimed_at_utc_ms, weighing_starts, started_claimed_at_utc_ms, incomplete_end_starts, marked_item_revision, started_over_record, started_over_item_revision >>
UnchangedFrame_79c115b37baa9a72 == UNCHANGED << revision, paused_until_utc_ms, superseded_by_binding_key, terminal_at_utc_ms, weighed_item_revision, bound_claimed_at_utc_ms, weighing_starts, started_claimed_at_utc_ms, incomplete_end_starts, marked_item_revision, started_over_record, started_over_item_revision >>
UnchangedFrame_9398de72123106c1 == UNCHANGED << revision, paused_until_utc_ms, superseded_by_binding_key, terminal_at_utc_ms, bound_claimed_at_utc_ms, weighing_starts, started_claimed_at_utc_ms, incomplete_end_starts, marked_item_revision >>
UnchangedFrame_97805d45f9545930 == UNCHANGED << revision, paused_until_utc_ms, superseded_by_binding_key, terminal_at_utc_ms, bound_claimed_at_utc_ms, incomplete_end_starts, started_over_record, started_over_item_revision >>
UnchangedFrame_9a42bac4e251eaa8 == UNCHANGED << revision, paused_until_utc_ms, superseded_by_binding_key, terminal_at_utc_ms, bound_claimed_at_utc_ms, incomplete_end_starts, marked_item_revision >>
UnchangedFrame_a2debfb84cd916f3 == UNCHANGED << revision, paused_until_utc_ms, superseded_by_binding_key, terminal_at_utc_ms, weighing_starts, started_claimed_at_utc_ms, incomplete_end_starts, started_over_record, started_over_item_revision >>
UnchangedFrame_bb319e08ff976b26 == UNCHANGED << revision, paused_until_utc_ms, superseded_by_binding_key, terminal_at_utc_ms, bound_claimed_at_utc_ms, weighing_starts, started_claimed_at_utc_ms, incomplete_end_starts, marked_item_revision, started_over_record, started_over_item_revision, own_writes_through_item_revision >>
UnchangedFrame_c63c85dd0ea0fc2b == UNCHANGED << superseded_by_binding_key, terminal_at_utc_ms, weighing_record, weighed_item_revision, bound_claimed_at_utc_ms, weighing_starts, started_claimed_at_utc_ms, incomplete_end_starts, marked_item_revision, started_over_record, started_over_item_revision, own_writes_through_item_revision >>
UnchangedFrame_d0dee875e2bb6c07 == UNCHANGED << revision, paused_until_utc_ms, superseded_by_binding_key, terminal_at_utc_ms, bound_claimed_at_utc_ms, weighing_starts, started_claimed_at_utc_ms, started_over_record, started_over_item_revision >>
UnchangedFrame_d78a95310da9181d == UNCHANGED << superseded_by_binding_key, weighing_record, weighed_item_revision, bound_claimed_at_utc_ms, weighing_starts, started_claimed_at_utc_ms, incomplete_end_starts, marked_item_revision, started_over_record, started_over_item_revision, own_writes_through_item_revision >>
UnchangedFrame_e4a2eb892e3fa49b == UNCHANGED << revision, paused_until_utc_ms, superseded_by_binding_key, terminal_at_utc_ms, weighing_record, weighed_item_revision, bound_claimed_at_utc_ms, weighing_starts, started_claimed_at_utc_ms, incomplete_end_starts, started_over_record, started_over_item_revision, own_writes_through_item_revision >>
UnchangedFrame_ea045dc0c762e9fb == UNCHANGED << revision, paused_until_utc_ms, superseded_by_binding_key, terminal_at_utc_ms, bound_claimed_at_utc_ms, weighing_starts, started_claimed_at_utc_ms, incomplete_end_starts >>
UnchangedFrame_ed1406ed12df47ff == UNCHANGED << weighing_record, weighed_item_revision, bound_claimed_at_utc_ms, weighing_starts, started_claimed_at_utc_ms, incomplete_end_starts, marked_item_revision, started_over_record, started_over_item_revision, own_writes_through_item_revision >>
UnchangedFrame_f00f228bbbf7f236 == UNCHANGED << revision, paused_until_utc_ms, superseded_by_binding_key, terminal_at_utc_ms, weighing_record, weighed_item_revision, bound_claimed_at_utc_ms, weighing_starts, started_claimed_at_utc_ms, incomplete_end_starts, marked_item_revision, started_over_record, started_over_item_revision >>
UnchangedFrame_f738fe243854d7cc == UNCHANGED << revision, paused_until_utc_ms, superseded_by_binding_key, terminal_at_utc_ms, weighed_item_revision, bound_claimed_at_utc_ms, weighing_starts, started_claimed_at_utc_ms >>
UnchangedFrame_fc8c6e2d33b6f40c == UNCHANGED << revision, paused_until_utc_ms, superseded_by_binding_key, terminal_at_utc_ms, weighed_item_revision, bound_claimed_at_utc_ms, weighing_starts, started_claimed_at_utc_ms, marked_item_revision, started_over_record, started_over_item_revision >>
UnchangedFrame_fe0bb2467c34538a == UNCHANGED << revision, paused_until_utc_ms, superseded_by_binding_key, terminal_at_utc_ms, weighing_record, bound_claimed_at_utc_ms, weighing_starts, started_claimed_at_utc_ms, incomplete_end_starts, marked_item_revision, started_over_record, started_over_item_revision, own_writes_through_item_revision >>

PauseActive(expected_revision, until_utc_ms) ==
    /\ phase = "Active"
    /\ (revision = expected_revision)
    /\ phase' = "Paused"
    /\ model_step_count' = model_step_count + 1
    /\ revision' = (revision) + 1
    /\ paused_until_utc_ms' = until_utc_ms
    /\ UnchangedFrame_c63c85dd0ea0fc2b


PausePaused(expected_revision, until_utc_ms) ==
    /\ phase = "Paused"
    /\ (revision = expected_revision)
    /\ phase' = "Paused"
    /\ model_step_count' = model_step_count + 1
    /\ revision' = (revision) + 1
    /\ paused_until_utc_ms' = until_utc_ms
    /\ UnchangedFrame_c63c85dd0ea0fc2b


ResumePaused(expected_revision) ==
    /\ phase = "Paused"
    /\ (revision = expected_revision)
    /\ phase' = "Active"
    /\ model_step_count' = model_step_count + 1
    /\ revision' = (revision) + 1
    /\ paused_until_utc_ms' = None
    /\ UnchangedFrame_c63c85dd0ea0fc2b


SupersedeActive(expected_revision, arg_superseded_by_binding_key, at_utc_ms) ==
    /\ phase = "Active"
    /\ (revision = expected_revision)
    /\ phase' = "Superseded"
    /\ model_step_count' = model_step_count + 1
    /\ revision' = (revision) + 1
    /\ paused_until_utc_ms' = None
    /\ superseded_by_binding_key' = Some(arg_superseded_by_binding_key)
    /\ terminal_at_utc_ms' = Some(at_utc_ms)
    /\ UnchangedFrame_ed1406ed12df47ff


SupersedePaused(expected_revision, arg_superseded_by_binding_key, at_utc_ms) ==
    /\ phase = "Paused"
    /\ (revision = expected_revision)
    /\ phase' = "Superseded"
    /\ model_step_count' = model_step_count + 1
    /\ revision' = (revision) + 1
    /\ paused_until_utc_ms' = None
    /\ superseded_by_binding_key' = Some(arg_superseded_by_binding_key)
    /\ terminal_at_utc_ms' = Some(at_utc_ms)
    /\ UnchangedFrame_ed1406ed12df47ff


StopActive(expected_revision, at_utc_ms) ==
    /\ phase = "Active"
    /\ (revision = expected_revision)
    /\ phase' = "Stopped"
    /\ model_step_count' = model_step_count + 1
    /\ revision' = (revision) + 1
    /\ paused_until_utc_ms' = None
    /\ terminal_at_utc_ms' = Some(at_utc_ms)
    /\ UnchangedFrame_d78a95310da9181d


StopPaused(expected_revision, at_utc_ms) ==
    /\ phase = "Paused"
    /\ (revision = expected_revision)
    /\ phase' = "Stopped"
    /\ model_step_count' = model_step_count + 1
    /\ revision' = (revision) + 1
    /\ paused_until_utc_ms' = None
    /\ terminal_at_utc_ms' = Some(at_utc_ms)
    /\ UnchangedFrame_d78a95310da9181d


ClassifyEligibilityActive(now_utc_ms) ==
    /\ phase = "Active"
    /\ phase' = "Active"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_3ba99e497b8db985


ClassifyEligibilityPausedElapsed(now_utc_ms) ==
    /\ phase = "Paused"
    /\ ((paused_until_utc_ms # None) /\ ((IF "value" \in DOMAIN paused_until_utc_ms THEN paused_until_utc_ms["value"] ELSE None) <= now_utc_ms))
    /\ phase' = "Paused"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_3ba99e497b8db985


ClassifyEligibilityPausedPending(now_utc_ms) ==
    /\ phase = "Paused"
    /\ (IF (paused_until_utc_ms = None) THEN TRUE ELSE ((IF "value" \in DOMAIN paused_until_utc_ms THEN paused_until_utc_ms["value"] ELSE None) > now_utc_ms))
    /\ phase' = "Paused"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_3ba99e497b8db985


ClassifyEligibilitySuperseded(now_utc_ms) ==
    /\ phase = "Superseded"
    /\ phase' = "Superseded"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_3ba99e497b8db985


ClassifyEligibilityStopped(now_utc_ms) ==
    /\ phase = "Stopped"
    /\ phase' = "Stopped"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_3ba99e497b8db985


ClassifyAuthorityActive(mode, delegated_authority) ==
    /\ phase = "Active"
    /\ phase' = "Active"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_3ba99e497b8db985


ClassifyAuthorityPaused(mode, delegated_authority) ==
    /\ phase = "Paused"
    /\ phase' = "Paused"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_3ba99e497b8db985


ClassifyAuthoritySuperseded(mode, delegated_authority) ==
    /\ phase = "Superseded"
    /\ phase' = "Superseded"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_3ba99e497b8db985


ClassifyAuthorityStopped(mode, delegated_authority) ==
    /\ phase = "Stopped"
    /\ phase' = "Stopped"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_3ba99e497b8db985


ClassifyWeighingOptedOut(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding) ==
    /\ phase = "Active"
    /\ (turn_starts_enabled = FALSE)
    /\ phase' = "Active"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_3ba99e497b8db985


ClassifyWeighingContinuityNotCarried(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding) ==
    /\ phase = "Active"
    /\ (turn_starts_enabled = TRUE)
    /\ (continuity_carried = FALSE)
    /\ phase' = "Active"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_3ba99e497b8db985


ClassifyWeighingNoRecord(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding) ==
    /\ phase = "Active"
    /\ (turn_starts_enabled = TRUE)
    /\ (continuity_carried = TRUE)
    /\ (weighing_record = "NoRecord")
    /\ phase' = "Active"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_3ba99e497b8db985


ClassifyWeighingUntrusted(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding) ==
    /\ phase = "Active"
    /\ (turn_starts_enabled = TRUE)
    /\ (continuity_carried = TRUE)
    /\ (weighing_record # "NoRecord")
    /\ (IF (record_epoch # ledger_epoch) THEN TRUE ELSE (IF (record_names_binding = FALSE) THEN TRUE ELSE (item_revision < weighed_item_revision)))
    /\ phase' = "Active"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_3ba99e497b8db985


ClassifyWeighingUnresolved(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding) ==
    /\ phase = "Active"
    /\ (turn_starts_enabled = TRUE)
    /\ (continuity_carried = TRUE)
    /\ (record_epoch = ledger_epoch)
    /\ (record_names_binding = TRUE)
    /\ (weighed_item_revision <= item_revision)
    /\ (weighing_record = "Unresolved")
    /\ phase' = "Active"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_3ba99e497b8db985


ClassifyWeighingClaimLost(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding) ==
    /\ phase = "Active"
    /\ (turn_starts_enabled = TRUE)
    /\ (continuity_carried = TRUE)
    /\ (record_epoch = ledger_epoch)
    /\ (record_names_binding = TRUE)
    /\ (weighed_item_revision <= item_revision)
    /\ (weighing_record # "NoRecord")
    /\ (weighing_record # "Unresolved")
    /\ (attention_claim_not_lost(bound_claimed_at_utc_ms, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere) = FALSE)
    /\ phase' = "Active"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_3ba99e497b8db985


ClassifyWeighingClaimChanged(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding) ==
    /\ phase = "Active"
    /\ (turn_starts_enabled = TRUE)
    /\ (continuity_carried = TRUE)
    /\ (record_epoch = ledger_epoch)
    /\ (record_names_binding = TRUE)
    /\ (weighed_item_revision <= item_revision)
    /\ (weighing_record # "NoRecord")
    /\ (weighing_record # "Unresolved")
    /\ (weighing_record # "Started")
    /\ attention_claim_not_lost(bound_claimed_at_utc_ms, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere)
    /\ attention_claim_live(claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms)
    /\ (bound_claimed_at_utc_ms # claimed_at_utc_ms)
    /\ phase' = "Active"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_3ba99e497b8db985


ClassifyWeighingNeverWeighed(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding) ==
    /\ phase = "Active"
    /\ (turn_starts_enabled = TRUE)
    /\ (continuity_carried = TRUE)
    /\ (record_epoch = ledger_epoch)
    /\ (record_names_binding = TRUE)
    /\ (weighed_item_revision <= item_revision)
    /\ (weighing_record = "NeverWeighed")
    /\ attention_claim_not_lost(bound_claimed_at_utc_ms, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere)
    /\ attention_claim_stands(bound_claimed_at_utc_ms, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere)
    /\ phase' = "Active"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_3ba99e497b8db985


ClassifyWeighingStartedBehind(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding) ==
    /\ phase = "Active"
    /\ (turn_starts_enabled = TRUE)
    /\ (continuity_carried = TRUE)
    /\ (record_epoch = ledger_epoch)
    /\ (record_names_binding = TRUE)
    /\ (weighed_item_revision <= item_revision)
    /\ (weighing_record = "Started")
    /\ attention_claim_not_lost(bound_claimed_at_utc_ms, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere)
    /\ (weighed_item_revision < item_revision)
    /\ phase' = "Active"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_3ba99e497b8db985


ClassifyWeighingStartedCurrent(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding) ==
    /\ phase = "Active"
    /\ (turn_starts_enabled = TRUE)
    /\ (continuity_carried = TRUE)
    /\ (record_epoch = ledger_epoch)
    /\ (record_names_binding = TRUE)
    /\ (weighed_item_revision <= item_revision)
    /\ (weighing_record = "Started")
    /\ attention_claim_not_lost(bound_claimed_at_utc_ms, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere)
    /\ (weighed_item_revision >= item_revision)
    /\ phase' = "Active"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_3ba99e497b8db985


ClassifyWeighingBehind(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding) ==
    /\ phase = "Active"
    /\ (turn_starts_enabled = TRUE)
    /\ (continuity_carried = TRUE)
    /\ (record_epoch = ledger_epoch)
    /\ (record_names_binding = TRUE)
    /\ (weighed_item_revision <= item_revision)
    /\ (IF (weighing_record = "Baselined") THEN TRUE ELSE (weighing_record = "Weighed"))
    /\ attention_claim_not_lost(bound_claimed_at_utc_ms, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere)
    /\ attention_claim_stands(bound_claimed_at_utc_ms, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere)
    /\ (weighed_item_revision < item_revision)
    /\ (incomplete_end_starts = 0)
    /\ phase' = "Active"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_3ba99e497b8db985


ClassifyWeighingCurrent(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding) ==
    /\ phase = "Active"
    /\ (turn_starts_enabled = TRUE)
    /\ (continuity_carried = TRUE)
    /\ (record_epoch = ledger_epoch)
    /\ (record_names_binding = TRUE)
    /\ (weighed_item_revision <= item_revision)
    /\ (IF (weighing_record = "Baselined") THEN TRUE ELSE (weighing_record = "Weighed"))
    /\ attention_claim_not_lost(bound_claimed_at_utc_ms, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere)
    /\ attention_claim_stands(bound_claimed_at_utc_ms, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere)
    /\ (weighed_item_revision >= item_revision)
    /\ phase' = "Active"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_3ba99e497b8db985


ClassifyWeighingNotActivePaused(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding) ==
    /\ phase = "Paused"
    /\ phase' = "Paused"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_3ba99e497b8db985


ClassifyWeighingNotActiveSuperseded(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding) ==
    /\ phase = "Superseded"
    /\ phase' = "Superseded"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_3ba99e497b8db985


ClassifyWeighingNotActiveStopped(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding) ==
    /\ phase = "Stopped"
    /\ phase' = "Stopped"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_3ba99e497b8db985


ObserveContinuityCarriedActive(witness_names_ledger, witness_epoch, ledger_epoch, witness_starts, ledger_starts, witness_resolutions, ledger_resolutions, ledger_store_seen, store_sequence) ==
    /\ phase = "Active"
    /\ attention_continuity_carried(witness_names_ledger, witness_epoch, ledger_epoch, witness_starts, ledger_starts, witness_resolutions, ledger_resolutions)
    /\ attention_store_level(ledger_store_seen, store_sequence)
    /\ phase' = "Active"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_3ba99e497b8db985


ObserveContinuityCarriedPaused(witness_names_ledger, witness_epoch, ledger_epoch, witness_starts, ledger_starts, witness_resolutions, ledger_resolutions, ledger_store_seen, store_sequence) ==
    /\ phase = "Paused"
    /\ attention_continuity_carried(witness_names_ledger, witness_epoch, ledger_epoch, witness_starts, ledger_starts, witness_resolutions, ledger_resolutions)
    /\ attention_store_level(ledger_store_seen, store_sequence)
    /\ phase' = "Paused"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_3ba99e497b8db985


ObserveContinuityCarriedSuperseded(witness_names_ledger, witness_epoch, ledger_epoch, witness_starts, ledger_starts, witness_resolutions, ledger_resolutions, ledger_store_seen, store_sequence) ==
    /\ phase = "Superseded"
    /\ attention_continuity_carried(witness_names_ledger, witness_epoch, ledger_epoch, witness_starts, ledger_starts, witness_resolutions, ledger_resolutions)
    /\ attention_store_level(ledger_store_seen, store_sequence)
    /\ phase' = "Superseded"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_3ba99e497b8db985


ObserveContinuityCarriedStopped(witness_names_ledger, witness_epoch, ledger_epoch, witness_starts, ledger_starts, witness_resolutions, ledger_resolutions, ledger_store_seen, store_sequence) ==
    /\ phase = "Stopped"
    /\ attention_continuity_carried(witness_names_ledger, witness_epoch, ledger_epoch, witness_starts, ledger_starts, witness_resolutions, ledger_resolutions)
    /\ attention_store_level(ledger_store_seen, store_sequence)
    /\ phase' = "Stopped"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_3ba99e497b8db985


ObserveContinuityNotCarriedActive(witness_names_ledger, witness_epoch, ledger_epoch, witness_starts, ledger_starts, witness_resolutions, ledger_resolutions, ledger_store_seen, store_sequence) ==
    /\ phase = "Active"
    /\ (attention_continuity_carried(witness_names_ledger, witness_epoch, ledger_epoch, witness_starts, ledger_starts, witness_resolutions, ledger_resolutions) = FALSE)
    /\ phase' = "Active"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_3ba99e497b8db985


ObserveContinuityNotCarriedPaused(witness_names_ledger, witness_epoch, ledger_epoch, witness_starts, ledger_starts, witness_resolutions, ledger_resolutions, ledger_store_seen, store_sequence) ==
    /\ phase = "Paused"
    /\ (attention_continuity_carried(witness_names_ledger, witness_epoch, ledger_epoch, witness_starts, ledger_starts, witness_resolutions, ledger_resolutions) = FALSE)
    /\ phase' = "Paused"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_3ba99e497b8db985


ObserveContinuityNotCarriedSuperseded(witness_names_ledger, witness_epoch, ledger_epoch, witness_starts, ledger_starts, witness_resolutions, ledger_resolutions, ledger_store_seen, store_sequence) ==
    /\ phase = "Superseded"
    /\ (attention_continuity_carried(witness_names_ledger, witness_epoch, ledger_epoch, witness_starts, ledger_starts, witness_resolutions, ledger_resolutions) = FALSE)
    /\ phase' = "Superseded"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_3ba99e497b8db985


ObserveContinuityNotCarriedStopped(witness_names_ledger, witness_epoch, ledger_epoch, witness_starts, ledger_starts, witness_resolutions, ledger_resolutions, ledger_store_seen, store_sequence) ==
    /\ phase = "Stopped"
    /\ (attention_continuity_carried(witness_names_ledger, witness_epoch, ledger_epoch, witness_starts, ledger_starts, witness_resolutions, ledger_resolutions) = FALSE)
    /\ phase' = "Stopped"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_3ba99e497b8db985


ObserveContinuityStoreWrittenPastActive(witness_names_ledger, witness_epoch, ledger_epoch, witness_starts, ledger_starts, witness_resolutions, ledger_resolutions, ledger_store_seen, store_sequence) ==
    /\ phase = "Active"
    /\ attention_continuity_carried(witness_names_ledger, witness_epoch, ledger_epoch, witness_starts, ledger_starts, witness_resolutions, ledger_resolutions)
    /\ (attention_store_level(ledger_store_seen, store_sequence) = FALSE)
    /\ phase' = "Active"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_3ba99e497b8db985


ObserveContinuityStoreWrittenPastPaused(witness_names_ledger, witness_epoch, ledger_epoch, witness_starts, ledger_starts, witness_resolutions, ledger_resolutions, ledger_store_seen, store_sequence) ==
    /\ phase = "Paused"
    /\ attention_continuity_carried(witness_names_ledger, witness_epoch, ledger_epoch, witness_starts, ledger_starts, witness_resolutions, ledger_resolutions)
    /\ (attention_store_level(ledger_store_seen, store_sequence) = FALSE)
    /\ phase' = "Paused"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_3ba99e497b8db985


ObserveContinuityStoreWrittenPastSuperseded(witness_names_ledger, witness_epoch, ledger_epoch, witness_starts, ledger_starts, witness_resolutions, ledger_resolutions, ledger_store_seen, store_sequence) ==
    /\ phase = "Superseded"
    /\ attention_continuity_carried(witness_names_ledger, witness_epoch, ledger_epoch, witness_starts, ledger_starts, witness_resolutions, ledger_resolutions)
    /\ (attention_store_level(ledger_store_seen, store_sequence) = FALSE)
    /\ phase' = "Superseded"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_3ba99e497b8db985


ObserveContinuityStoreWrittenPastStopped(witness_names_ledger, witness_epoch, ledger_epoch, witness_starts, ledger_starts, witness_resolutions, ledger_resolutions, ledger_store_seen, store_sequence) ==
    /\ phase = "Stopped"
    /\ attention_continuity_carried(witness_names_ledger, witness_epoch, ledger_epoch, witness_starts, ledger_starts, witness_resolutions, ledger_resolutions)
    /\ (attention_store_level(ledger_store_seen, store_sequence) = FALSE)
    /\ phase' = "Stopped"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_3ba99e497b8db985


ClassifyAttemptOptedOut(attempt_starts, handover_target_is_recorded, deduplication, item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding) ==
    /\ phase = "Active"
    /\ (turn_starts_enabled = FALSE)
    /\ phase' = "Active"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_3ba99e497b8db985


ClassifyAttemptContinuityNotCarried(attempt_starts, handover_target_is_recorded, deduplication, item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding) ==
    /\ phase = "Active"
    /\ (turn_starts_enabled = TRUE)
    /\ (continuity_carried = FALSE)
    /\ phase' = "Active"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_3ba99e497b8db985


ClassifyAttemptUntrusted(attempt_starts, handover_target_is_recorded, deduplication, item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding) ==
    /\ phase = "Active"
    /\ (turn_starts_enabled = TRUE)
    /\ (continuity_carried = TRUE)
    /\ (IF (record_epoch # ledger_epoch) THEN TRUE ELSE (IF (record_names_binding = FALSE) THEN TRUE ELSE (item_revision < weighed_item_revision)))
    /\ phase' = "Active"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_3ba99e497b8db985


ClassifyAttemptNotTheStandingStart(attempt_starts, handover_target_is_recorded, deduplication, item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding) ==
    /\ phase = "Active"
    /\ (turn_starts_enabled = TRUE)
    /\ (continuity_carried = TRUE)
    /\ (record_epoch = ledger_epoch)
    /\ (record_names_binding = TRUE)
    /\ (weighed_item_revision <= item_revision)
    /\ (IF (weighing_record # "Started") THEN TRUE ELSE (weighing_starts # attempt_starts))
    /\ (weighing_record # "EndedIncomplete")
    /\ phase' = "Active"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_3ba99e497b8db985


ClassifyAttemptClaimLost(attempt_starts, handover_target_is_recorded, deduplication, item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding) ==
    /\ phase = "Active"
    /\ (turn_starts_enabled = TRUE)
    /\ (continuity_carried = TRUE)
    /\ (record_epoch = ledger_epoch)
    /\ (record_names_binding = TRUE)
    /\ (weighed_item_revision <= item_revision)
    /\ (weighing_record = "Started")
    /\ (weighing_starts = attempt_starts)
    /\ (attention_claim_not_lost(bound_claimed_at_utc_ms, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere) = FALSE)
    /\ phase' = "Active"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_3ba99e497b8db985


ClassifyAttemptAnotherTarget(attempt_starts, handover_target_is_recorded, deduplication, item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding) ==
    /\ phase = "Active"
    /\ (turn_starts_enabled = TRUE)
    /\ (continuity_carried = TRUE)
    /\ (record_epoch = ledger_epoch)
    /\ (record_names_binding = TRUE)
    /\ (weighed_item_revision <= item_revision)
    /\ (weighing_record = "Started")
    /\ (weighing_starts = attempt_starts)
    /\ attention_claim_not_lost(bound_claimed_at_utc_ms, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere)
    /\ (handover_target_is_recorded = FALSE)
    /\ phase' = "Active"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_3ba99e497b8db985


ClassifyAttemptDoNotResubmit(attempt_starts, handover_target_is_recorded, deduplication, item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding) ==
    /\ phase = "Active"
    /\ (turn_starts_enabled = TRUE)
    /\ (continuity_carried = TRUE)
    /\ (record_epoch = ledger_epoch)
    /\ (record_names_binding = TRUE)
    /\ (weighed_item_revision <= item_revision)
    /\ (weighing_record = "Started")
    /\ (weighing_starts = attempt_starts)
    /\ attention_claim_not_lost(bound_claimed_at_utc_ms, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere)
    /\ (handover_target_is_recorded = TRUE)
    /\ (deduplication = "NotStated")
    /\ phase' = "Active"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_3ba99e497b8db985


ClassifyAttemptHandOverAgain(attempt_starts, handover_target_is_recorded, deduplication, item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding) ==
    /\ phase = "Active"
    /\ (turn_starts_enabled = TRUE)
    /\ (continuity_carried = TRUE)
    /\ (record_epoch = ledger_epoch)
    /\ (record_names_binding = TRUE)
    /\ (weighed_item_revision <= item_revision)
    /\ (weighing_record = "Started")
    /\ (weighing_starts = attempt_starts)
    /\ attention_claim_not_lost(bound_claimed_at_utc_ms, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere)
    /\ (handover_target_is_recorded = TRUE)
    /\ (deduplication = "DurableForTheTarget")
    /\ phase' = "Active"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_3ba99e497b8db985


ClassifyAttemptNotActivePaused(attempt_starts, handover_target_is_recorded, deduplication, item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding) ==
    /\ phase = "Paused"
    /\ phase' = "Paused"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_3ba99e497b8db985


ClassifyAttemptNotActiveSuperseded(attempt_starts, handover_target_is_recorded, deduplication, item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding) ==
    /\ phase = "Superseded"
    /\ phase' = "Superseded"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_3ba99e497b8db985


ClassifyAttemptNotActiveStopped(attempt_starts, handover_target_is_recorded, deduplication, item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding) ==
    /\ phase = "Stopped"
    /\ phase' = "Stopped"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_3ba99e497b8db985


InitializeWeighingAtCreation(origin, item_revision, creator, mode, replaced_record, replaced_weighed_item_revision) ==
    /\ phase = "Active"
    /\ (weighing_record = "NoRecord")
    /\ (origin = "BindingCreated")
    /\ (item_revision > 0)
    /\ (IF (creator # "AnotherThanTheTarget") THEN TRUE ELSE (mode # "Pursue"))
    /\ (IF (creator # "NotStated") THEN TRUE ELSE (attention_replaced_turn_owed(replaced_record, replaced_weighed_item_revision, item_revision) = FALSE))
    /\ phase' = "Active"
    /\ model_step_count' = model_step_count + 1
    /\ weighing_record' = "Baselined"
    /\ weighed_item_revision' = item_revision
    /\ own_writes_through_item_revision' = 0
    /\ UnchangedFrame_58b51e70bd003431


InitializeWeighingOwed(origin, item_revision, creator, mode, replaced_record, replaced_weighed_item_revision) ==
    /\ phase = "Active"
    /\ (weighing_record = "NoRecord")
    /\ (origin = "BindingCreated")
    /\ (item_revision > 0)
    /\ (creator = "AnotherThanTheTarget")
    /\ (mode = "Pursue")
    /\ phase' = "Active"
    /\ model_step_count' = model_step_count + 1
    /\ weighing_record' = "NeverWeighed"
    /\ own_writes_through_item_revision' = 0
    /\ UnchangedFrame_79c115b37baa9a72


InitializeWeighingUnresolvedOverOwedWork(origin, item_revision, creator, mode, replaced_record, replaced_weighed_item_revision) ==
    /\ phase = "Active"
    /\ (weighing_record = "NoRecord")
    /\ (origin = "BindingCreated")
    /\ (item_revision > 0)
    /\ (creator = "NotStated")
    /\ attention_replaced_turn_owed(replaced_record, replaced_weighed_item_revision, item_revision)
    /\ phase' = "Active"
    /\ model_step_count' = model_step_count + 1
    /\ weighing_record' = "Unresolved"
    /\ own_writes_through_item_revision' = 0
    /\ UnchangedFrame_79c115b37baa9a72


InitializeWeighingUnresolved(origin, item_revision, creator, mode, replaced_record, replaced_weighed_item_revision) ==
    /\ phase = "Active"
    /\ (weighing_record = "NoRecord")
    /\ (origin = "EarlierStartUnresolved")
    /\ (item_revision > 0)
    /\ phase' = "Active"
    /\ model_step_count' = model_step_count + 1
    /\ weighing_record' = "Unresolved"
    /\ own_writes_through_item_revision' = 0
    /\ UnchangedFrame_79c115b37baa9a72


InitializeWeighingUnresolvedNotActivePaused(origin, item_revision, creator, mode, replaced_record, replaced_weighed_item_revision) ==
    /\ phase = "Paused"
    /\ (weighing_record = "NoRecord")
    /\ (origin = "EarlierStartUnresolved")
    /\ (item_revision > 0)
    /\ phase' = "Paused"
    /\ model_step_count' = model_step_count + 1
    /\ weighing_record' = "Unresolved"
    /\ own_writes_through_item_revision' = 0
    /\ UnchangedFrame_79c115b37baa9a72


InitializeWeighingUnresolvedNotActiveSuperseded(origin, item_revision, creator, mode, replaced_record, replaced_weighed_item_revision) ==
    /\ phase = "Superseded"
    /\ (weighing_record = "NoRecord")
    /\ (origin = "EarlierStartUnresolved")
    /\ (item_revision > 0)
    /\ phase' = "Superseded"
    /\ model_step_count' = model_step_count + 1
    /\ weighing_record' = "Unresolved"
    /\ own_writes_through_item_revision' = 0
    /\ UnchangedFrame_79c115b37baa9a72


InitializeWeighingUnresolvedNotActiveStopped(origin, item_revision, creator, mode, replaced_record, replaced_weighed_item_revision) ==
    /\ phase = "Stopped"
    /\ (weighing_record = "NoRecord")
    /\ (origin = "EarlierStartUnresolved")
    /\ (item_revision > 0)
    /\ phase' = "Stopped"
    /\ model_step_count' = model_step_count + 1
    /\ weighing_record' = "Unresolved"
    /\ own_writes_through_item_revision' = 0
    /\ UnchangedFrame_79c115b37baa9a72


ReconsiderReleasedDependency(expected_revision, item_revision, record_epoch, ledger_epoch, record_names_binding, continuity_carried, turn_starts_enabled, pursues, still_ready, latest_sequence, covered_sequence, started_sequence) ==
    /\ phase = "Active"
    /\ (revision = expected_revision)
    /\ (record_epoch = ledger_epoch)
    /\ (record_names_binding = TRUE)
    /\ (continuity_carried = TRUE)
    /\ (turn_starts_enabled = TRUE)
    /\ (pursues = TRUE)
    /\ (still_ready = TRUE)
    /\ (latest_sequence > covered_sequence)
    /\ (started_sequence = 0)
    /\ (IF (weighing_record = "Weighed") THEN TRUE ELSE (weighing_record = "Baselined"))
    /\ (weighed_item_revision = item_revision)
    /\ (incomplete_end_starts = 0)
    /\ (marked_item_revision = 0)
    /\ phase' = "Active"
    /\ model_step_count' = model_step_count + 1
    /\ weighing_record' = "NeverWeighed"
    /\ weighed_item_revision' = 0
    /\ UnchangedFrame_bb319e08ff976b26


RestoreReleasedDependencyActive(started_revision, recorded_own_revision, observed_item_revision, starts, prior, captured_sequence, covered_sequence, latest_sequence, record_epoch, ledger_epoch, record_names_binding, continuity_carried) ==
    /\ phase = "Active"
    /\ (record_epoch = ledger_epoch)
    /\ (record_names_binding = TRUE)
    /\ (continuity_carried = TRUE)
    /\ (weighing_record = "NeverWeighed")
    /\ ((weighing_starts = starts) /\ (starts > 0))
    /\ (IF (prior = "Weighed") THEN TRUE ELSE (prior = "Baselined"))
    /\ (started_revision > 0)
    /\ (started_revision <= observed_item_revision)
    /\ (IF (recorded_own_revision = 0) THEN TRUE ELSE (recorded_own_revision > started_revision))
    /\ (recorded_own_revision <= observed_item_revision)
    /\ (captured_sequence > covered_sequence)
    /\ (captured_sequence <= latest_sequence)
    /\ (incomplete_end_starts = 0)
    /\ (marked_item_revision = 0)
    /\ phase' = "Active"
    /\ model_step_count' = model_step_count + 1
    /\ weighing_record' = prior
    /\ weighed_item_revision' = IF (recorded_own_revision = 0) THEN started_revision ELSE recorded_own_revision
    /\ UnchangedFrame_bb319e08ff976b26


RestoreReleasedDependencyPaused(started_revision, recorded_own_revision, observed_item_revision, starts, prior, captured_sequence, covered_sequence, latest_sequence, record_epoch, ledger_epoch, record_names_binding, continuity_carried) ==
    /\ phase = "Paused"
    /\ (record_epoch = ledger_epoch)
    /\ (record_names_binding = TRUE)
    /\ (continuity_carried = TRUE)
    /\ (weighing_record = "NeverWeighed")
    /\ ((weighing_starts = starts) /\ (starts > 0))
    /\ (IF (prior = "Weighed") THEN TRUE ELSE (prior = "Baselined"))
    /\ (started_revision > 0)
    /\ (started_revision <= observed_item_revision)
    /\ (IF (recorded_own_revision = 0) THEN TRUE ELSE (recorded_own_revision > started_revision))
    /\ (recorded_own_revision <= observed_item_revision)
    /\ (captured_sequence > covered_sequence)
    /\ (captured_sequence <= latest_sequence)
    /\ (incomplete_end_starts = 0)
    /\ (marked_item_revision = 0)
    /\ phase' = "Paused"
    /\ model_step_count' = model_step_count + 1
    /\ weighing_record' = prior
    /\ weighed_item_revision' = IF (recorded_own_revision = 0) THEN started_revision ELSE recorded_own_revision
    /\ UnchangedFrame_bb319e08ff976b26


RestoreReleasedDependencySuperseded(started_revision, recorded_own_revision, observed_item_revision, starts, prior, captured_sequence, covered_sequence, latest_sequence, record_epoch, ledger_epoch, record_names_binding, continuity_carried) ==
    /\ phase = "Superseded"
    /\ (record_epoch = ledger_epoch)
    /\ (record_names_binding = TRUE)
    /\ (continuity_carried = TRUE)
    /\ (weighing_record = "NeverWeighed")
    /\ ((weighing_starts = starts) /\ (starts > 0))
    /\ (IF (prior = "Weighed") THEN TRUE ELSE (prior = "Baselined"))
    /\ (started_revision > 0)
    /\ (started_revision <= observed_item_revision)
    /\ (IF (recorded_own_revision = 0) THEN TRUE ELSE (recorded_own_revision > started_revision))
    /\ (recorded_own_revision <= observed_item_revision)
    /\ (captured_sequence > covered_sequence)
    /\ (captured_sequence <= latest_sequence)
    /\ (incomplete_end_starts = 0)
    /\ (marked_item_revision = 0)
    /\ phase' = "Superseded"
    /\ model_step_count' = model_step_count + 1
    /\ weighing_record' = prior
    /\ weighed_item_revision' = IF (recorded_own_revision = 0) THEN started_revision ELSE recorded_own_revision
    /\ UnchangedFrame_bb319e08ff976b26


RestoreReleasedDependencyStopped(started_revision, recorded_own_revision, observed_item_revision, starts, prior, captured_sequence, covered_sequence, latest_sequence, record_epoch, ledger_epoch, record_names_binding, continuity_carried) ==
    /\ phase = "Stopped"
    /\ (record_epoch = ledger_epoch)
    /\ (record_names_binding = TRUE)
    /\ (continuity_carried = TRUE)
    /\ (weighing_record = "NeverWeighed")
    /\ ((weighing_starts = starts) /\ (starts > 0))
    /\ (IF (prior = "Weighed") THEN TRUE ELSE (prior = "Baselined"))
    /\ (started_revision > 0)
    /\ (started_revision <= observed_item_revision)
    /\ (IF (recorded_own_revision = 0) THEN TRUE ELSE (recorded_own_revision > started_revision))
    /\ (recorded_own_revision <= observed_item_revision)
    /\ (captured_sequence > covered_sequence)
    /\ (captured_sequence <= latest_sequence)
    /\ (incomplete_end_starts = 0)
    /\ (marked_item_revision = 0)
    /\ phase' = "Stopped"
    /\ model_step_count' = model_step_count + 1
    /\ weighing_record' = prior
    /\ weighed_item_revision' = IF (recorded_own_revision = 0) THEN started_revision ELSE recorded_own_revision
    /\ UnchangedFrame_bb319e08ff976b26


MarkUnweighedClaimed(expected_revision, item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, record_epoch, ledger_epoch, record_names_binding, written_by, writer_is_the_bindings_target) ==
    /\ phase = "Active"
    /\ (record_epoch = ledger_epoch)
    /\ (record_names_binding = TRUE)
    /\ (weighed_item_revision <= item_revision)
    /\ (revision = expected_revision)
    /\ (weighing_record # "NoRecord")
    /\ (weighing_record # "Unresolved")
    /\ attention_claim_live(claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms)
    /\ (weighing_record # "Started")
    /\ (weighing_record # "EndedIncomplete")
    /\ (IF ((weighing_record # "Baselined") /\ (weighing_record # "Weighed")) THEN TRUE ELSE (item_revision > weighed_item_revision))
    /\ (incomplete_end_starts = 0)
    /\ phase' = "Active"
    /\ model_step_count' = model_step_count + 1
    /\ weighing_record' = "NeverWeighed"
    /\ weighed_item_revision' = 0
    /\ bound_claimed_at_utc_ms' = claimed_at_utc_ms
    /\ marked_item_revision' = 0
    /\ own_writes_through_item_revision' = 0
    /\ UnchangedFrame_a2debfb84cd916f3


MarkUnweighedUnclaimed(expected_revision, item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, record_epoch, ledger_epoch, record_names_binding, written_by, writer_is_the_bindings_target) ==
    /\ phase = "Active"
    /\ (record_epoch = ledger_epoch)
    /\ (record_names_binding = TRUE)
    /\ (weighed_item_revision <= item_revision)
    /\ (revision = expected_revision)
    /\ (weighing_record # "NoRecord")
    /\ (weighing_record # "Unresolved")
    /\ (attention_claim_live(claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms) = FALSE)
    /\ (weighing_record # "Started")
    /\ (weighing_record # "EndedIncomplete")
    /\ (IF ((weighing_record # "Baselined") /\ (weighing_record # "Weighed")) THEN TRUE ELSE (item_revision > weighed_item_revision))
    /\ (incomplete_end_starts = 0)
    /\ phase' = "Active"
    /\ model_step_count' = model_step_count + 1
    /\ weighing_record' = "NeverWeighed"
    /\ weighed_item_revision' = 0
    /\ marked_item_revision' = 0
    /\ own_writes_through_item_revision' = 0
    /\ UnchangedFrame_051b2d005d33bf2f


WeighPursuerWriteBaselinedActive(expected_revision, item_revision, written_item_revision, record_epoch, ledger_epoch, record_names_binding) ==
    /\ phase = "Active"
    /\ (record_epoch = ledger_epoch)
    /\ (record_names_binding = TRUE)
    /\ (revision = expected_revision)
    /\ (weighing_record = "Baselined")
    /\ (written_item_revision <= item_revision)
    /\ (written_item_revision = (weighed_item_revision + 1))
    /\ (marked_item_revision = 0)
    /\ phase' = "Active"
    /\ model_step_count' = model_step_count + 1
    /\ weighed_item_revision' = written_item_revision
    /\ UnchangedFrame_fe0bb2467c34538a


WeighPursuerWriteBaselinedPaused(expected_revision, item_revision, written_item_revision, record_epoch, ledger_epoch, record_names_binding) ==
    /\ phase = "Paused"
    /\ (record_epoch = ledger_epoch)
    /\ (record_names_binding = TRUE)
    /\ (revision = expected_revision)
    /\ (weighing_record = "Baselined")
    /\ (written_item_revision <= item_revision)
    /\ (written_item_revision = (weighed_item_revision + 1))
    /\ (marked_item_revision = 0)
    /\ phase' = "Paused"
    /\ model_step_count' = model_step_count + 1
    /\ weighed_item_revision' = written_item_revision
    /\ UnchangedFrame_fe0bb2467c34538a


WeighPursuerWriteWeighedActive(expected_revision, item_revision, written_item_revision, record_epoch, ledger_epoch, record_names_binding) ==
    /\ phase = "Active"
    /\ (record_epoch = ledger_epoch)
    /\ (record_names_binding = TRUE)
    /\ (revision = expected_revision)
    /\ (weighing_record = "Weighed")
    /\ (written_item_revision <= item_revision)
    /\ (written_item_revision = (weighed_item_revision + 1))
    /\ (marked_item_revision = 0)
    /\ phase' = "Active"
    /\ model_step_count' = model_step_count + 1
    /\ weighed_item_revision' = written_item_revision
    /\ UnchangedFrame_fe0bb2467c34538a


WeighPursuerWriteWeighedPaused(expected_revision, item_revision, written_item_revision, record_epoch, ledger_epoch, record_names_binding) ==
    /\ phase = "Paused"
    /\ (record_epoch = ledger_epoch)
    /\ (record_names_binding = TRUE)
    /\ (revision = expected_revision)
    /\ (weighing_record = "Weighed")
    /\ (written_item_revision <= item_revision)
    /\ (written_item_revision = (weighed_item_revision + 1))
    /\ (marked_item_revision = 0)
    /\ phase' = "Paused"
    /\ model_step_count' = model_step_count + 1
    /\ weighed_item_revision' = written_item_revision
    /\ UnchangedFrame_fe0bb2467c34538a


BindClaimActive(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, continuity_carried, record_epoch, ledger_epoch, record_names_binding) ==
    /\ phase = "Active"
    /\ (continuity_carried = TRUE)
    /\ (record_epoch = ledger_epoch)
    /\ (record_names_binding = TRUE)
    /\ (weighed_item_revision <= item_revision)
    /\ (weighing_record # "NoRecord")
    /\ (weighing_record # "Unresolved")
    /\ (weighing_record # "Started")
    /\ attention_claim_live(claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms)
    /\ (bound_claimed_at_utc_ms # claimed_at_utc_ms)
    /\ phase' = "Active"
    /\ model_step_count' = model_step_count + 1
    /\ bound_claimed_at_utc_ms' = claimed_at_utc_ms
    /\ UnchangedFrame_180c954c1242d567


TurnStartFirst(expected_revision, projected_item_revision, item_revision, offered_starts, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding, exchange_depth) ==
    /\ phase = "Active"
    /\ (exchange_depth <= 4)
    /\ (turn_starts_enabled = TRUE)
    /\ (continuity_carried = TRUE)
    /\ (record_epoch = ledger_epoch)
    /\ (record_names_binding = TRUE)
    /\ (weighed_item_revision <= item_revision)
    /\ (revision = expected_revision)
    /\ (projected_item_revision = item_revision)
    /\ (item_revision > 0)
    /\ attention_claim_stands(bound_claimed_at_utc_ms, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere)
    /\ (weighing_starts = offered_starts)
    /\ (IF (weighing_record = "NeverWeighed") THEN TRUE ELSE ((IF (weighing_record = "Baselined") THEN TRUE ELSE (weighing_record = "Weighed")) /\ (item_revision > weighed_item_revision)))
    /\ (incomplete_end_starts = 0)
    /\ phase' = "Active"
    /\ model_step_count' = model_step_count + 1
    /\ weighing_record' = "Started"
    /\ weighed_item_revision' = item_revision
    /\ weighing_starts' = (weighing_starts) + 1
    /\ started_claimed_at_utc_ms' = bound_claimed_at_utc_ms
    /\ marked_item_revision' = 0
    /\ own_writes_through_item_revision' = 0
    /\ UnchangedFrame_97805d45f9545930


TurnCompletedActive(item_revision, offered_starts, observed_item_revision, weighed_through_item_revision, continuity_carried, record_epoch, ledger_epoch, record_names_binding) ==
    /\ phase = "Active"
    /\ (continuity_carried = TRUE)
    /\ (record_epoch = ledger_epoch)
    /\ (record_names_binding = TRUE)
    /\ (weighed_item_revision <= observed_item_revision)
    /\ (weighing_record = "Started")
    /\ (weighed_item_revision = item_revision)
    /\ (weighing_starts = (offered_starts + 1))
    /\ (own_writes_through_item_revision = 0)
    /\ (marked_item_revision <= weighed_item_revision)
    /\ phase' = "Active"
    /\ model_step_count' = model_step_count + 1
    /\ weighing_record' = "Weighed"
    /\ weighed_item_revision' = item_revision
    /\ marked_item_revision' = 0
    /\ started_over_record' = "NoRecord"
    /\ started_over_item_revision' = 0
    /\ own_writes_through_item_revision' = 0
    /\ UnchangedFrame_ea045dc0c762e9fb


TurnCompletedPaused(item_revision, offered_starts, observed_item_revision, weighed_through_item_revision, continuity_carried, record_epoch, ledger_epoch, record_names_binding) ==
    /\ phase = "Paused"
    /\ (continuity_carried = TRUE)
    /\ (record_epoch = ledger_epoch)
    /\ (record_names_binding = TRUE)
    /\ (weighed_item_revision <= observed_item_revision)
    /\ (weighing_record = "Started")
    /\ (weighed_item_revision = item_revision)
    /\ (weighing_starts = (offered_starts + 1))
    /\ (own_writes_through_item_revision = 0)
    /\ (marked_item_revision <= weighed_item_revision)
    /\ phase' = "Paused"
    /\ model_step_count' = model_step_count + 1
    /\ weighing_record' = "Weighed"
    /\ weighed_item_revision' = item_revision
    /\ marked_item_revision' = 0
    /\ started_over_record' = "NoRecord"
    /\ started_over_item_revision' = 0
    /\ own_writes_through_item_revision' = 0
    /\ UnchangedFrame_ea045dc0c762e9fb


TurnCompletedSuperseded(item_revision, offered_starts, observed_item_revision, weighed_through_item_revision, continuity_carried, record_epoch, ledger_epoch, record_names_binding) ==
    /\ phase = "Superseded"
    /\ (continuity_carried = TRUE)
    /\ (record_epoch = ledger_epoch)
    /\ (record_names_binding = TRUE)
    /\ (weighed_item_revision <= observed_item_revision)
    /\ (weighing_record = "Started")
    /\ (weighed_item_revision = item_revision)
    /\ (weighing_starts = (offered_starts + 1))
    /\ (own_writes_through_item_revision = 0)
    /\ (marked_item_revision <= weighed_item_revision)
    /\ phase' = "Superseded"
    /\ model_step_count' = model_step_count + 1
    /\ weighing_record' = "Weighed"
    /\ weighed_item_revision' = item_revision
    /\ marked_item_revision' = 0
    /\ started_over_record' = "NoRecord"
    /\ started_over_item_revision' = 0
    /\ own_writes_through_item_revision' = 0
    /\ UnchangedFrame_ea045dc0c762e9fb


TurnCompletedStopped(item_revision, offered_starts, observed_item_revision, weighed_through_item_revision, continuity_carried, record_epoch, ledger_epoch, record_names_binding) ==
    /\ phase = "Stopped"
    /\ (continuity_carried = TRUE)
    /\ (record_epoch = ledger_epoch)
    /\ (record_names_binding = TRUE)
    /\ (weighed_item_revision <= observed_item_revision)
    /\ (weighing_record = "Started")
    /\ (weighed_item_revision = item_revision)
    /\ (weighing_starts = (offered_starts + 1))
    /\ (own_writes_through_item_revision = 0)
    /\ (marked_item_revision <= weighed_item_revision)
    /\ phase' = "Stopped"
    /\ model_step_count' = model_step_count + 1
    /\ weighing_record' = "Weighed"
    /\ weighed_item_revision' = item_revision
    /\ marked_item_revision' = 0
    /\ started_over_record' = "NoRecord"
    /\ started_over_item_revision' = 0
    /\ own_writes_through_item_revision' = 0
    /\ UnchangedFrame_ea045dc0c762e9fb


WithdrawTurnStartActive(item_revision, offered_starts, observed_item_revision, continuity_carried, record_epoch, ledger_epoch, record_names_binding, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere) ==
    /\ phase = "Active"
    /\ (continuity_carried = TRUE)
    /\ (record_epoch = ledger_epoch)
    /\ (record_names_binding = TRUE)
    /\ (weighed_item_revision <= observed_item_revision)
    /\ (weighing_record = "Started")
    /\ (weighed_item_revision = item_revision)
    /\ (weighing_starts = (offered_starts + 1))
    /\ (incomplete_end_starts = 0)
    /\ phase' = "Active"
    /\ model_step_count' = model_step_count + 1
    /\ weighing_record' = "NeverWeighed"
    /\ weighed_item_revision' = 0
    /\ marked_item_revision' = 0
    /\ own_writes_through_item_revision' = 0
    /\ UnchangedFrame_051b2d005d33bf2f


WithdrawTurnStartPaused(item_revision, offered_starts, observed_item_revision, continuity_carried, record_epoch, ledger_epoch, record_names_binding, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere) ==
    /\ phase = "Paused"
    /\ (continuity_carried = TRUE)
    /\ (record_epoch = ledger_epoch)
    /\ (record_names_binding = TRUE)
    /\ (weighed_item_revision <= observed_item_revision)
    /\ (weighing_record = "Started")
    /\ (weighed_item_revision = item_revision)
    /\ (weighing_starts = (offered_starts + 1))
    /\ (incomplete_end_starts = 0)
    /\ phase' = "Paused"
    /\ model_step_count' = model_step_count + 1
    /\ weighing_record' = "NeverWeighed"
    /\ weighed_item_revision' = 0
    /\ marked_item_revision' = 0
    /\ own_writes_through_item_revision' = 0
    /\ UnchangedFrame_051b2d005d33bf2f


WithdrawTurnStartSuperseded(item_revision, offered_starts, observed_item_revision, continuity_carried, record_epoch, ledger_epoch, record_names_binding, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere) ==
    /\ phase = "Superseded"
    /\ (continuity_carried = TRUE)
    /\ (record_epoch = ledger_epoch)
    /\ (record_names_binding = TRUE)
    /\ (weighed_item_revision <= observed_item_revision)
    /\ (weighing_record = "Started")
    /\ (weighed_item_revision = item_revision)
    /\ (weighing_starts = (offered_starts + 1))
    /\ (incomplete_end_starts = 0)
    /\ phase' = "Superseded"
    /\ model_step_count' = model_step_count + 1
    /\ weighing_record' = "NeverWeighed"
    /\ weighed_item_revision' = 0
    /\ marked_item_revision' = 0
    /\ own_writes_through_item_revision' = 0
    /\ UnchangedFrame_051b2d005d33bf2f


WithdrawTurnStartStopped(item_revision, offered_starts, observed_item_revision, continuity_carried, record_epoch, ledger_epoch, record_names_binding, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere) ==
    /\ phase = "Stopped"
    /\ (continuity_carried = TRUE)
    /\ (record_epoch = ledger_epoch)
    /\ (record_names_binding = TRUE)
    /\ (weighed_item_revision <= observed_item_revision)
    /\ (weighing_record = "Started")
    /\ (weighed_item_revision = item_revision)
    /\ (weighing_starts = (offered_starts + 1))
    /\ (incomplete_end_starts = 0)
    /\ phase' = "Stopped"
    /\ model_step_count' = model_step_count + 1
    /\ weighing_record' = "NeverWeighed"
    /\ weighed_item_revision' = 0
    /\ marked_item_revision' = 0
    /\ own_writes_through_item_revision' = 0
    /\ UnchangedFrame_051b2d005d33bf2f


ReconcileWeighingActive(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end) ==
    /\ phase = "Active"
    /\ (continuity_carried = TRUE)
    /\ (record_names_binding = TRUE)
    /\ (revision = expected_revision)
    /\ (weighing_record # "NoRecord")
    /\ (IF (weighing_record = "Started") THEN TRUE ELSE (IF (weighing_record = "Unresolved") THEN TRUE ELSE (IF (weighing_record = "EndedIncomplete") THEN TRUE ELSE (IF (record_epoch # ledger_epoch) THEN TRUE ELSE (item_revision < weighed_item_revision)))))
    /\ (IF (scope = "NamedRecord") THEN TRUE ELSE (IF ((weighing_record # "Started") /\ (weighing_record # "EndedIncomplete")) THEN TRUE ELSE (record_epoch # ledger_epoch)))
    /\ (acknowledges_incomplete_end = FALSE)
    /\ (grant = "HostOperator")
    /\ (fenced_item_revision = item_revision)
    /\ (item_revision > 0)
    /\ (weighing_starts = offered_starts)
    /\ phase' = "Active"
    /\ model_step_count' = model_step_count + 1
    /\ weighing_record' = "Baselined"
    /\ weighed_item_revision' = item_revision
    /\ marked_item_revision' = 0
    /\ started_over_record' = "NoRecord"
    /\ started_over_item_revision' = 0
    /\ own_writes_through_item_revision' = 0
    /\ UnchangedFrame_ea045dc0c762e9fb


ReconcileWeighingPaused(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end) ==
    /\ phase = "Paused"
    /\ (continuity_carried = TRUE)
    /\ (record_names_binding = TRUE)
    /\ (revision = expected_revision)
    /\ (weighing_record # "NoRecord")
    /\ (IF (weighing_record = "Started") THEN TRUE ELSE (IF (weighing_record = "Unresolved") THEN TRUE ELSE (IF (weighing_record = "EndedIncomplete") THEN TRUE ELSE (IF (record_epoch # ledger_epoch) THEN TRUE ELSE (item_revision < weighed_item_revision)))))
    /\ (IF (scope = "NamedRecord") THEN TRUE ELSE (IF ((weighing_record # "Started") /\ (weighing_record # "EndedIncomplete")) THEN TRUE ELSE (record_epoch # ledger_epoch)))
    /\ (acknowledges_incomplete_end = FALSE)
    /\ (grant = "HostOperator")
    /\ (fenced_item_revision = item_revision)
    /\ (item_revision > 0)
    /\ (weighing_starts = offered_starts)
    /\ phase' = "Paused"
    /\ model_step_count' = model_step_count + 1
    /\ weighing_record' = "Baselined"
    /\ weighed_item_revision' = item_revision
    /\ marked_item_revision' = 0
    /\ started_over_record' = "NoRecord"
    /\ started_over_item_revision' = 0
    /\ own_writes_through_item_revision' = 0
    /\ UnchangedFrame_ea045dc0c762e9fb


ReconcileWeighingSuperseded(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end) ==
    /\ phase = "Superseded"
    /\ (continuity_carried = TRUE)
    /\ (record_names_binding = TRUE)
    /\ (revision = expected_revision)
    /\ (weighing_record # "NoRecord")
    /\ (IF (weighing_record = "Started") THEN TRUE ELSE (IF (weighing_record = "Unresolved") THEN TRUE ELSE (IF (weighing_record = "EndedIncomplete") THEN TRUE ELSE (IF (record_epoch # ledger_epoch) THEN TRUE ELSE (item_revision < weighed_item_revision)))))
    /\ (IF (scope = "NamedRecord") THEN TRUE ELSE (IF ((weighing_record # "Started") /\ (weighing_record # "EndedIncomplete")) THEN TRUE ELSE (record_epoch # ledger_epoch)))
    /\ (acknowledges_incomplete_end = FALSE)
    /\ (grant = "HostOperator")
    /\ (fenced_item_revision = item_revision)
    /\ (item_revision > 0)
    /\ (weighing_starts = offered_starts)
    /\ phase' = "Superseded"
    /\ model_step_count' = model_step_count + 1
    /\ weighing_record' = "Baselined"
    /\ weighed_item_revision' = item_revision
    /\ marked_item_revision' = 0
    /\ started_over_record' = "NoRecord"
    /\ started_over_item_revision' = 0
    /\ own_writes_through_item_revision' = 0
    /\ UnchangedFrame_ea045dc0c762e9fb


ReconcileWeighingStopped(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end) ==
    /\ phase = "Stopped"
    /\ (continuity_carried = TRUE)
    /\ (record_names_binding = TRUE)
    /\ (revision = expected_revision)
    /\ (weighing_record # "NoRecord")
    /\ (IF (weighing_record = "Started") THEN TRUE ELSE (IF (weighing_record = "Unresolved") THEN TRUE ELSE (IF (weighing_record = "EndedIncomplete") THEN TRUE ELSE (IF (record_epoch # ledger_epoch) THEN TRUE ELSE (item_revision < weighed_item_revision)))))
    /\ (IF (scope = "NamedRecord") THEN TRUE ELSE (IF ((weighing_record # "Started") /\ (weighing_record # "EndedIncomplete")) THEN TRUE ELSE (record_epoch # ledger_epoch)))
    /\ (acknowledges_incomplete_end = FALSE)
    /\ (grant = "HostOperator")
    /\ (fenced_item_revision = item_revision)
    /\ (item_revision > 0)
    /\ (weighing_starts = offered_starts)
    /\ phase' = "Stopped"
    /\ model_step_count' = model_step_count + 1
    /\ weighing_record' = "Baselined"
    /\ weighed_item_revision' = item_revision
    /\ marked_item_revision' = 0
    /\ started_over_record' = "NoRecord"
    /\ started_over_item_revision' = 0
    /\ own_writes_through_item_revision' = 0
    /\ UnchangedFrame_ea045dc0c762e9fb


TurnEndedIncomplete(item_revision, offered_starts, observed_item_revision, terminal, stage_attempts, receipt_names_the_start, continuity_carried, record_epoch, ledger_epoch, record_names_binding, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere) ==
    /\ phase = "Active"
    /\ (continuity_carried = TRUE)
    /\ (record_epoch = ledger_epoch)
    /\ (record_names_binding = TRUE)
    /\ (weighed_item_revision <= observed_item_revision)
    /\ (weighing_record = "Started")
    /\ (weighed_item_revision = item_revision)
    /\ (weighing_starts = (offered_starts + 1))
    /\ (receipt_names_the_start = TRUE)
    /\ (terminal = "EndedWithoutCompleting")
    /\ (stage_attempts # 0)
    /\ (IF (marked_item_revision = 0) THEN TRUE ELSE (weighed_item_revision < marked_item_revision))
    /\ phase' = "Active"
    /\ model_step_count' = model_step_count + 1
    /\ weighing_record' = "EndedIncomplete"
    /\ incomplete_end_starts' = weighing_starts
    /\ started_over_record' = "NoRecord"
    /\ started_over_item_revision' = 0
    /\ own_writes_through_item_revision' = 0
    /\ UnchangedFrame_05b745b344c2d5be


TurnEndedNeverStaged(item_revision, offered_starts, observed_item_revision, terminal, stage_attempts, receipt_names_the_start, continuity_carried, record_epoch, ledger_epoch, record_names_binding, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere) ==
    /\ phase = "Active"
    /\ (continuity_carried = TRUE)
    /\ (record_epoch = ledger_epoch)
    /\ (record_names_binding = TRUE)
    /\ (weighed_item_revision <= observed_item_revision)
    /\ (weighing_record = "Started")
    /\ (weighed_item_revision = item_revision)
    /\ (weighing_starts = (offered_starts + 1))
    /\ (receipt_names_the_start = TRUE)
    /\ (terminal = "EndedWithoutCompleting")
    /\ (stage_attempts = 0)
    /\ (incomplete_end_starts = 0)
    /\ phase' = "Active"
    /\ model_step_count' = model_step_count + 1
    /\ weighing_record' = "NeverWeighed"
    /\ weighed_item_revision' = 0
    /\ marked_item_revision' = 0
    /\ own_writes_through_item_revision' = 0
    /\ UnchangedFrame_051b2d005d33bf2f


MarkAnothersWriteWhileStarted(expected_revision, item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, record_epoch, ledger_epoch, record_names_binding, written_by, writer_is_the_bindings_target) ==
    /\ phase = "Active"
    /\ (record_epoch = ledger_epoch)
    /\ (record_names_binding = TRUE)
    /\ (weighed_item_revision <= item_revision)
    /\ (revision = expected_revision)
    /\ (weighing_record = "Started")
    /\ (written_by = "AnotherThanAPursuer")
    /\ (writer_is_the_bindings_target = FALSE)
    /\ (item_revision > weighed_item_revision)
    /\ (item_revision > marked_item_revision)
    /\ (item_revision > own_writes_through_item_revision)
    /\ phase' = "Active"
    /\ model_step_count' = model_step_count + 1
    /\ marked_item_revision' = item_revision
    /\ UnchangedFrame_e4a2eb892e3fa49b


MarkAnothersWriteAfterIncompleteEnd(expected_revision, item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, record_epoch, ledger_epoch, record_names_binding, written_by, writer_is_the_bindings_target) ==
    /\ phase = "Active"
    /\ (record_epoch = ledger_epoch)
    /\ (record_names_binding = TRUE)
    /\ (weighed_item_revision <= item_revision)
    /\ (revision = expected_revision)
    /\ (weighing_record = "EndedIncomplete")
    /\ (written_by = "AnotherThanAPursuer")
    /\ (writer_is_the_bindings_target = FALSE)
    /\ (item_revision > weighed_item_revision)
    /\ (item_revision > marked_item_revision)
    /\ phase' = "Active"
    /\ model_step_count' = model_step_count + 1
    /\ marked_item_revision' = item_revision
    /\ UnchangedFrame_e4a2eb892e3fa49b


ClassifyWeighingEndedIncomplete(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding) ==
    /\ phase = "Active"
    /\ (turn_starts_enabled = TRUE)
    /\ (continuity_carried = TRUE)
    /\ (record_epoch = ledger_epoch)
    /\ (record_names_binding = TRUE)
    /\ (weighed_item_revision <= item_revision)
    /\ (weighing_record = "EndedIncomplete")
    /\ attention_claim_not_lost(bound_claimed_at_utc_ms, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere)
    /\ attention_claim_stands(bound_claimed_at_utc_ms, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere)
    /\ (marked_item_revision <= weighed_item_revision)
    /\ phase' = "Active"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_3ba99e497b8db985


ClassifyWeighingOwedAfterIncompleteEnd(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding) ==
    /\ phase = "Active"
    /\ (turn_starts_enabled = TRUE)
    /\ (continuity_carried = TRUE)
    /\ (record_epoch = ledger_epoch)
    /\ (record_names_binding = TRUE)
    /\ (weighed_item_revision <= item_revision)
    /\ (weighing_record = "EndedIncomplete")
    /\ attention_claim_not_lost(bound_claimed_at_utc_ms, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere)
    /\ attention_claim_stands(bound_claimed_at_utc_ms, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere)
    /\ (weighed_item_revision < marked_item_revision)
    /\ phase' = "Active"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_3ba99e497b8db985


TurnStartAfterIncompleteEnd(expected_revision, projected_item_revision, item_revision, offered_starts, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding, exchange_depth) ==
    /\ phase = "Active"
    /\ (exchange_depth <= 4)
    /\ (turn_starts_enabled = TRUE)
    /\ (continuity_carried = TRUE)
    /\ (record_epoch = ledger_epoch)
    /\ (record_names_binding = TRUE)
    /\ (weighed_item_revision <= item_revision)
    /\ (revision = expected_revision)
    /\ (projected_item_revision = item_revision)
    /\ (item_revision > 0)
    /\ attention_claim_stands(bound_claimed_at_utc_ms, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere)
    /\ (weighing_starts = offered_starts)
    /\ (weighing_record = "EndedIncomplete")
    /\ (weighed_item_revision < marked_item_revision)
    /\ (marked_item_revision <= item_revision)
    /\ phase' = "Active"
    /\ model_step_count' = model_step_count + 1
    /\ weighing_record' = "Started"
    /\ weighed_item_revision' = item_revision
    /\ weighing_starts' = (weighing_starts) + 1
    /\ started_claimed_at_utc_ms' = bound_claimed_at_utc_ms
    /\ started_over_record' = "EndedIncomplete"
    /\ started_over_item_revision' = weighed_item_revision
    /\ own_writes_through_item_revision' = 0
    /\ UnchangedFrame_9a42bac4e251eaa8


ClassifyAttemptEndedIncomplete(attempt_starts, handover_target_is_recorded, deduplication, item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding) ==
    /\ phase = "Active"
    /\ (turn_starts_enabled = TRUE)
    /\ (continuity_carried = TRUE)
    /\ (record_epoch = ledger_epoch)
    /\ (record_names_binding = TRUE)
    /\ (weighed_item_revision <= item_revision)
    /\ (weighing_record = "EndedIncomplete")
    /\ phase' = "Active"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_3ba99e497b8db985


ReconcileAcknowledgingIncompleteEndActive(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end) ==
    /\ phase = "Active"
    /\ (continuity_carried = TRUE)
    /\ (record_epoch = ledger_epoch)
    /\ (record_names_binding = TRUE)
    /\ (weighed_item_revision <= item_revision)
    /\ (revision = expected_revision)
    /\ (weighing_record = "EndedIncomplete")
    /\ (acknowledges_incomplete_end = TRUE)
    /\ (scope = "NamedRecord")
    /\ (grant = "HostOperator")
    /\ (fenced_item_revision = item_revision)
    /\ (item_revision > 0)
    /\ (incomplete_end_starts # 0)
    /\ (incomplete_end_starts = offered_starts)
    /\ (marked_item_revision = 0)
    /\ phase' = "Active"
    /\ model_step_count' = model_step_count + 1
    /\ weighing_record' = "Baselined"
    /\ weighed_item_revision' = item_revision
    /\ incomplete_end_starts' = 0
    /\ marked_item_revision' = 0
    /\ own_writes_through_item_revision' = 0
    /\ UnchangedFrame_d0dee875e2bb6c07


ReconcileAcknowledgingIncompleteEndPaused(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end) ==
    /\ phase = "Paused"
    /\ (continuity_carried = TRUE)
    /\ (record_epoch = ledger_epoch)
    /\ (record_names_binding = TRUE)
    /\ (weighed_item_revision <= item_revision)
    /\ (revision = expected_revision)
    /\ (weighing_record = "EndedIncomplete")
    /\ (acknowledges_incomplete_end = TRUE)
    /\ (scope = "NamedRecord")
    /\ (grant = "HostOperator")
    /\ (fenced_item_revision = item_revision)
    /\ (item_revision > 0)
    /\ (incomplete_end_starts # 0)
    /\ (incomplete_end_starts = offered_starts)
    /\ (marked_item_revision = 0)
    /\ phase' = "Paused"
    /\ model_step_count' = model_step_count + 1
    /\ weighing_record' = "Baselined"
    /\ weighed_item_revision' = item_revision
    /\ incomplete_end_starts' = 0
    /\ marked_item_revision' = 0
    /\ own_writes_through_item_revision' = 0
    /\ UnchangedFrame_d0dee875e2bb6c07


ReconcileAcknowledgingIncompleteEndSuperseded(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end) ==
    /\ phase = "Superseded"
    /\ (continuity_carried = TRUE)
    /\ (record_epoch = ledger_epoch)
    /\ (record_names_binding = TRUE)
    /\ (weighed_item_revision <= item_revision)
    /\ (revision = expected_revision)
    /\ (weighing_record = "EndedIncomplete")
    /\ (acknowledges_incomplete_end = TRUE)
    /\ (scope = "NamedRecord")
    /\ (grant = "HostOperator")
    /\ (fenced_item_revision = item_revision)
    /\ (item_revision > 0)
    /\ (incomplete_end_starts # 0)
    /\ (incomplete_end_starts = offered_starts)
    /\ (marked_item_revision = 0)
    /\ phase' = "Superseded"
    /\ model_step_count' = model_step_count + 1
    /\ weighing_record' = "Baselined"
    /\ weighed_item_revision' = item_revision
    /\ incomplete_end_starts' = 0
    /\ marked_item_revision' = 0
    /\ own_writes_through_item_revision' = 0
    /\ UnchangedFrame_d0dee875e2bb6c07


ReconcileAcknowledgingIncompleteEndStopped(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end) ==
    /\ phase = "Stopped"
    /\ (continuity_carried = TRUE)
    /\ (record_epoch = ledger_epoch)
    /\ (record_names_binding = TRUE)
    /\ (weighed_item_revision <= item_revision)
    /\ (revision = expected_revision)
    /\ (weighing_record = "EndedIncomplete")
    /\ (acknowledges_incomplete_end = TRUE)
    /\ (scope = "NamedRecord")
    /\ (grant = "HostOperator")
    /\ (fenced_item_revision = item_revision)
    /\ (item_revision > 0)
    /\ (incomplete_end_starts # 0)
    /\ (incomplete_end_starts = offered_starts)
    /\ (marked_item_revision = 0)
    /\ phase' = "Stopped"
    /\ model_step_count' = model_step_count + 1
    /\ weighing_record' = "Baselined"
    /\ weighed_item_revision' = item_revision
    /\ incomplete_end_starts' = 0
    /\ marked_item_revision' = 0
    /\ own_writes_through_item_revision' = 0
    /\ UnchangedFrame_d0dee875e2bb6c07


AcknowledgeIncompleteEndActive(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end) ==
    /\ phase = "Active"
    /\ (continuity_carried = TRUE)
    /\ (record_epoch = ledger_epoch)
    /\ (record_names_binding = TRUE)
    /\ (weighed_item_revision <= item_revision)
    /\ (revision = expected_revision)
    /\ (weighing_record # "EndedIncomplete")
    /\ (weighing_record # "Started")
    /\ (acknowledges_incomplete_end = TRUE)
    /\ (scope = "NamedRecord")
    /\ (grant = "HostOperator")
    /\ (fenced_item_revision = item_revision)
    /\ (item_revision > 0)
    /\ (incomplete_end_starts # 0)
    /\ (incomplete_end_starts = offered_starts)
    /\ (marked_item_revision = 0)
    /\ phase' = "Active"
    /\ model_step_count' = model_step_count + 1
    /\ weighing_record' = "Baselined"
    /\ weighed_item_revision' = item_revision
    /\ incomplete_end_starts' = 0
    /\ marked_item_revision' = 0
    /\ own_writes_through_item_revision' = 0
    /\ UnchangedFrame_d0dee875e2bb6c07


AcknowledgeIncompleteEndPaused(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end) ==
    /\ phase = "Paused"
    /\ (continuity_carried = TRUE)
    /\ (record_epoch = ledger_epoch)
    /\ (record_names_binding = TRUE)
    /\ (weighed_item_revision <= item_revision)
    /\ (revision = expected_revision)
    /\ (weighing_record # "EndedIncomplete")
    /\ (weighing_record # "Started")
    /\ (acknowledges_incomplete_end = TRUE)
    /\ (scope = "NamedRecord")
    /\ (grant = "HostOperator")
    /\ (fenced_item_revision = item_revision)
    /\ (item_revision > 0)
    /\ (incomplete_end_starts # 0)
    /\ (incomplete_end_starts = offered_starts)
    /\ (marked_item_revision = 0)
    /\ phase' = "Paused"
    /\ model_step_count' = model_step_count + 1
    /\ weighing_record' = "Baselined"
    /\ weighed_item_revision' = item_revision
    /\ incomplete_end_starts' = 0
    /\ marked_item_revision' = 0
    /\ own_writes_through_item_revision' = 0
    /\ UnchangedFrame_d0dee875e2bb6c07


AcknowledgeIncompleteEndSuperseded(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end) ==
    /\ phase = "Superseded"
    /\ (continuity_carried = TRUE)
    /\ (record_epoch = ledger_epoch)
    /\ (record_names_binding = TRUE)
    /\ (weighed_item_revision <= item_revision)
    /\ (revision = expected_revision)
    /\ (weighing_record # "EndedIncomplete")
    /\ (weighing_record # "Started")
    /\ (acknowledges_incomplete_end = TRUE)
    /\ (scope = "NamedRecord")
    /\ (grant = "HostOperator")
    /\ (fenced_item_revision = item_revision)
    /\ (item_revision > 0)
    /\ (incomplete_end_starts # 0)
    /\ (incomplete_end_starts = offered_starts)
    /\ (marked_item_revision = 0)
    /\ phase' = "Superseded"
    /\ model_step_count' = model_step_count + 1
    /\ weighing_record' = "Baselined"
    /\ weighed_item_revision' = item_revision
    /\ incomplete_end_starts' = 0
    /\ marked_item_revision' = 0
    /\ own_writes_through_item_revision' = 0
    /\ UnchangedFrame_d0dee875e2bb6c07


AcknowledgeIncompleteEndStopped(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end) ==
    /\ phase = "Stopped"
    /\ (continuity_carried = TRUE)
    /\ (record_epoch = ledger_epoch)
    /\ (record_names_binding = TRUE)
    /\ (weighed_item_revision <= item_revision)
    /\ (revision = expected_revision)
    /\ (weighing_record # "EndedIncomplete")
    /\ (weighing_record # "Started")
    /\ (acknowledges_incomplete_end = TRUE)
    /\ (scope = "NamedRecord")
    /\ (grant = "HostOperator")
    /\ (fenced_item_revision = item_revision)
    /\ (item_revision > 0)
    /\ (incomplete_end_starts # 0)
    /\ (incomplete_end_starts = offered_starts)
    /\ (marked_item_revision = 0)
    /\ phase' = "Stopped"
    /\ model_step_count' = model_step_count + 1
    /\ weighing_record' = "Baselined"
    /\ weighed_item_revision' = item_revision
    /\ incomplete_end_starts' = 0
    /\ marked_item_revision' = 0
    /\ own_writes_through_item_revision' = 0
    /\ UnchangedFrame_d0dee875e2bb6c07


TurnCompletedKeepingAnothersMarkActive(item_revision, offered_starts, observed_item_revision, weighed_through_item_revision, continuity_carried, record_epoch, ledger_epoch, record_names_binding) ==
    /\ phase = "Active"
    /\ (continuity_carried = TRUE)
    /\ (record_epoch = ledger_epoch)
    /\ (record_names_binding = TRUE)
    /\ (weighed_item_revision <= observed_item_revision)
    /\ (weighing_record = "Started")
    /\ (weighed_item_revision = item_revision)
    /\ (weighing_starts = (offered_starts + 1))
    /\ (own_writes_through_item_revision = 0)
    /\ (marked_item_revision > weighed_item_revision)
    /\ phase' = "Active"
    /\ model_step_count' = model_step_count + 1
    /\ weighing_record' = "Weighed"
    /\ weighed_item_revision' = item_revision
    /\ started_over_record' = "NoRecord"
    /\ started_over_item_revision' = 0
    /\ own_writes_through_item_revision' = 0
    /\ UnchangedFrame_9398de72123106c1


TurnCompletedKeepingAnothersMarkPaused(item_revision, offered_starts, observed_item_revision, weighed_through_item_revision, continuity_carried, record_epoch, ledger_epoch, record_names_binding) ==
    /\ phase = "Paused"
    /\ (continuity_carried = TRUE)
    /\ (record_epoch = ledger_epoch)
    /\ (record_names_binding = TRUE)
    /\ (weighed_item_revision <= observed_item_revision)
    /\ (weighing_record = "Started")
    /\ (weighed_item_revision = item_revision)
    /\ (weighing_starts = (offered_starts + 1))
    /\ (own_writes_through_item_revision = 0)
    /\ (marked_item_revision > weighed_item_revision)
    /\ phase' = "Paused"
    /\ model_step_count' = model_step_count + 1
    /\ weighing_record' = "Weighed"
    /\ weighed_item_revision' = item_revision
    /\ started_over_record' = "NoRecord"
    /\ started_over_item_revision' = 0
    /\ own_writes_through_item_revision' = 0
    /\ UnchangedFrame_9398de72123106c1


TurnCompletedKeepingAnothersMarkSuperseded(item_revision, offered_starts, observed_item_revision, weighed_through_item_revision, continuity_carried, record_epoch, ledger_epoch, record_names_binding) ==
    /\ phase = "Superseded"
    /\ (continuity_carried = TRUE)
    /\ (record_epoch = ledger_epoch)
    /\ (record_names_binding = TRUE)
    /\ (weighed_item_revision <= observed_item_revision)
    /\ (weighing_record = "Started")
    /\ (weighed_item_revision = item_revision)
    /\ (weighing_starts = (offered_starts + 1))
    /\ (own_writes_through_item_revision = 0)
    /\ (marked_item_revision > weighed_item_revision)
    /\ phase' = "Superseded"
    /\ model_step_count' = model_step_count + 1
    /\ weighing_record' = "Weighed"
    /\ weighed_item_revision' = item_revision
    /\ started_over_record' = "NoRecord"
    /\ started_over_item_revision' = 0
    /\ own_writes_through_item_revision' = 0
    /\ UnchangedFrame_9398de72123106c1


TurnCompletedKeepingAnothersMarkStopped(item_revision, offered_starts, observed_item_revision, weighed_through_item_revision, continuity_carried, record_epoch, ledger_epoch, record_names_binding) ==
    /\ phase = "Stopped"
    /\ (continuity_carried = TRUE)
    /\ (record_epoch = ledger_epoch)
    /\ (record_names_binding = TRUE)
    /\ (weighed_item_revision <= observed_item_revision)
    /\ (weighing_record = "Started")
    /\ (weighed_item_revision = item_revision)
    /\ (weighing_starts = (offered_starts + 1))
    /\ (own_writes_through_item_revision = 0)
    /\ (marked_item_revision > weighed_item_revision)
    /\ phase' = "Stopped"
    /\ model_step_count' = model_step_count + 1
    /\ weighing_record' = "Weighed"
    /\ weighed_item_revision' = item_revision
    /\ started_over_record' = "NoRecord"
    /\ started_over_item_revision' = 0
    /\ own_writes_through_item_revision' = 0
    /\ UnchangedFrame_9398de72123106c1


MarkAnothersWriteWhileTheMarkerStands(expected_revision, item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, record_epoch, ledger_epoch, record_names_binding, written_by, writer_is_the_bindings_target) ==
    /\ phase = "Active"
    /\ (record_epoch = ledger_epoch)
    /\ (record_names_binding = TRUE)
    /\ (weighed_item_revision <= item_revision)
    /\ (revision = expected_revision)
    /\ (IF (weighing_record = "Baselined") THEN TRUE ELSE (weighing_record = "Weighed"))
    /\ (incomplete_end_starts # 0)
    /\ (written_by = "AnotherThanAPursuer")
    /\ (writer_is_the_bindings_target = FALSE)
    /\ (item_revision > weighed_item_revision)
    /\ (item_revision > marked_item_revision)
    /\ phase' = "Active"
    /\ model_step_count' = model_step_count + 1
    /\ marked_item_revision' = item_revision
    /\ UnchangedFrame_e4a2eb892e3fa49b


ClassifyWeighingClosedWhileTheMarkerStands(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding) ==
    /\ phase = "Active"
    /\ (turn_starts_enabled = TRUE)
    /\ (continuity_carried = TRUE)
    /\ (record_epoch = ledger_epoch)
    /\ (record_names_binding = TRUE)
    /\ (weighed_item_revision <= item_revision)
    /\ (IF (weighing_record = "Baselined") THEN TRUE ELSE (weighing_record = "Weighed"))
    /\ attention_claim_not_lost(bound_claimed_at_utc_ms, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere)
    /\ attention_claim_stands(bound_claimed_at_utc_ms, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere)
    /\ (weighed_item_revision < item_revision)
    /\ (incomplete_end_starts # 0)
    /\ (marked_item_revision <= weighed_item_revision)
    /\ phase' = "Active"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_3ba99e497b8db985


ClassifyWeighingOwedWhileTheMarkerStands(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding) ==
    /\ phase = "Active"
    /\ (turn_starts_enabled = TRUE)
    /\ (continuity_carried = TRUE)
    /\ (record_epoch = ledger_epoch)
    /\ (record_names_binding = TRUE)
    /\ (weighed_item_revision <= item_revision)
    /\ (IF (weighing_record = "Baselined") THEN TRUE ELSE (weighing_record = "Weighed"))
    /\ attention_claim_not_lost(bound_claimed_at_utc_ms, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere)
    /\ attention_claim_stands(bound_claimed_at_utc_ms, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere)
    /\ (weighed_item_revision < item_revision)
    /\ (incomplete_end_starts # 0)
    /\ (weighed_item_revision < marked_item_revision)
    /\ phase' = "Active"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_3ba99e497b8db985


TurnStartWhileTheMarkerStands(expected_revision, projected_item_revision, item_revision, offered_starts, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding, exchange_depth) ==
    /\ phase = "Active"
    /\ (exchange_depth <= 4)
    /\ (turn_starts_enabled = TRUE)
    /\ (continuity_carried = TRUE)
    /\ (record_epoch = ledger_epoch)
    /\ (record_names_binding = TRUE)
    /\ (weighed_item_revision <= item_revision)
    /\ (revision = expected_revision)
    /\ (projected_item_revision = item_revision)
    /\ (item_revision > 0)
    /\ attention_claim_stands(bound_claimed_at_utc_ms, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere)
    /\ (weighing_starts = offered_starts)
    /\ (IF (weighing_record = "Baselined") THEN TRUE ELSE (weighing_record = "Weighed"))
    /\ (incomplete_end_starts # 0)
    /\ (weighed_item_revision < marked_item_revision)
    /\ (marked_item_revision <= item_revision)
    /\ phase' = "Active"
    /\ model_step_count' = model_step_count + 1
    /\ weighing_record' = "Started"
    /\ weighed_item_revision' = item_revision
    /\ weighing_starts' = (weighing_starts) + 1
    /\ started_claimed_at_utc_ms' = bound_claimed_at_utc_ms
    /\ started_over_record' = weighing_record
    /\ started_over_item_revision' = weighed_item_revision
    /\ own_writes_through_item_revision' = 0
    /\ UnchangedFrame_9a42bac4e251eaa8


WithdrawTurnStartRestoringTheMark(item_revision, offered_starts, observed_item_revision, continuity_carried, record_epoch, ledger_epoch, record_names_binding, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere) ==
    /\ phase = "Active"
    /\ (continuity_carried = TRUE)
    /\ (record_epoch = ledger_epoch)
    /\ (record_names_binding = TRUE)
    /\ (weighed_item_revision <= observed_item_revision)
    /\ (weighing_record = "Started")
    /\ (weighed_item_revision = item_revision)
    /\ (weighing_starts = (offered_starts + 1))
    /\ (incomplete_end_starts # 0)
    /\ (started_over_record # "NoRecord")
    /\ attention_claim_stands(bound_claimed_at_utc_ms, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere)
    /\ phase' = "Active"
    /\ model_step_count' = model_step_count + 1
    /\ weighing_record' = started_over_record
    /\ weighed_item_revision' = started_over_item_revision
    /\ started_over_record' = "NoRecord"
    /\ started_over_item_revision' = 0
    /\ own_writes_through_item_revision' = 0
    /\ UnchangedFrame_9398de72123106c1


WithdrawTurnStartUnderTheMarker(item_revision, offered_starts, observed_item_revision, continuity_carried, record_epoch, ledger_epoch, record_names_binding, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere) ==
    /\ phase = "Active"
    /\ (continuity_carried = TRUE)
    /\ (record_epoch = ledger_epoch)
    /\ (record_names_binding = TRUE)
    /\ (weighed_item_revision <= observed_item_revision)
    /\ (weighing_record = "Started")
    /\ (weighed_item_revision = item_revision)
    /\ (weighing_starts = (offered_starts + 1))
    /\ (incomplete_end_starts # 0)
    /\ (started_over_record # "NoRecord")
    /\ (attention_claim_stands(bound_claimed_at_utc_ms, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere) = FALSE)
    /\ phase' = "Active"
    /\ model_step_count' = model_step_count + 1
    /\ weighing_record' = started_over_record
    /\ weighed_item_revision' = started_over_item_revision
    /\ marked_item_revision' = 0
    /\ started_over_record' = "NoRecord"
    /\ started_over_item_revision' = 0
    /\ own_writes_through_item_revision' = 0
    /\ UnchangedFrame_ea045dc0c762e9fb


WithdrawTurnStartUnderTheMarkerNotActivePaused(item_revision, offered_starts, observed_item_revision, continuity_carried, record_epoch, ledger_epoch, record_names_binding, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere) ==
    /\ phase = "Paused"
    /\ (continuity_carried = TRUE)
    /\ (record_epoch = ledger_epoch)
    /\ (record_names_binding = TRUE)
    /\ (weighed_item_revision <= observed_item_revision)
    /\ (weighing_record = "Started")
    /\ (weighed_item_revision = item_revision)
    /\ (weighing_starts = (offered_starts + 1))
    /\ (incomplete_end_starts # 0)
    /\ (started_over_record # "NoRecord")
    /\ phase' = "Paused"
    /\ model_step_count' = model_step_count + 1
    /\ weighing_record' = started_over_record
    /\ weighed_item_revision' = started_over_item_revision
    /\ marked_item_revision' = 0
    /\ started_over_record' = "NoRecord"
    /\ started_over_item_revision' = 0
    /\ own_writes_through_item_revision' = 0
    /\ UnchangedFrame_ea045dc0c762e9fb


WithdrawTurnStartUnderTheMarkerNotActiveSuperseded(item_revision, offered_starts, observed_item_revision, continuity_carried, record_epoch, ledger_epoch, record_names_binding, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere) ==
    /\ phase = "Superseded"
    /\ (continuity_carried = TRUE)
    /\ (record_epoch = ledger_epoch)
    /\ (record_names_binding = TRUE)
    /\ (weighed_item_revision <= observed_item_revision)
    /\ (weighing_record = "Started")
    /\ (weighed_item_revision = item_revision)
    /\ (weighing_starts = (offered_starts + 1))
    /\ (incomplete_end_starts # 0)
    /\ (started_over_record # "NoRecord")
    /\ phase' = "Superseded"
    /\ model_step_count' = model_step_count + 1
    /\ weighing_record' = started_over_record
    /\ weighed_item_revision' = started_over_item_revision
    /\ marked_item_revision' = 0
    /\ started_over_record' = "NoRecord"
    /\ started_over_item_revision' = 0
    /\ own_writes_through_item_revision' = 0
    /\ UnchangedFrame_ea045dc0c762e9fb


WithdrawTurnStartUnderTheMarkerNotActiveStopped(item_revision, offered_starts, observed_item_revision, continuity_carried, record_epoch, ledger_epoch, record_names_binding, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere) ==
    /\ phase = "Stopped"
    /\ (continuity_carried = TRUE)
    /\ (record_epoch = ledger_epoch)
    /\ (record_names_binding = TRUE)
    /\ (weighed_item_revision <= observed_item_revision)
    /\ (weighing_record = "Started")
    /\ (weighed_item_revision = item_revision)
    /\ (weighing_starts = (offered_starts + 1))
    /\ (incomplete_end_starts # 0)
    /\ (started_over_record # "NoRecord")
    /\ phase' = "Stopped"
    /\ model_step_count' = model_step_count + 1
    /\ weighing_record' = started_over_record
    /\ weighed_item_revision' = started_over_item_revision
    /\ marked_item_revision' = 0
    /\ started_over_record' = "NoRecord"
    /\ started_over_item_revision' = 0
    /\ own_writes_through_item_revision' = 0
    /\ UnchangedFrame_ea045dc0c762e9fb


TurnEndedNeverStagedRestoringTheMark(item_revision, offered_starts, observed_item_revision, terminal, stage_attempts, receipt_names_the_start, continuity_carried, record_epoch, ledger_epoch, record_names_binding, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere) ==
    /\ phase = "Active"
    /\ (continuity_carried = TRUE)
    /\ (record_epoch = ledger_epoch)
    /\ (record_names_binding = TRUE)
    /\ (weighed_item_revision <= observed_item_revision)
    /\ (weighing_record = "Started")
    /\ (weighed_item_revision = item_revision)
    /\ (weighing_starts = (offered_starts + 1))
    /\ (receipt_names_the_start = TRUE)
    /\ (terminal = "EndedWithoutCompleting")
    /\ (stage_attempts = 0)
    /\ (incomplete_end_starts # 0)
    /\ (started_over_record # "NoRecord")
    /\ attention_claim_stands(bound_claimed_at_utc_ms, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere)
    /\ phase' = "Active"
    /\ model_step_count' = model_step_count + 1
    /\ weighing_record' = started_over_record
    /\ weighed_item_revision' = started_over_item_revision
    /\ started_over_record' = "NoRecord"
    /\ started_over_item_revision' = 0
    /\ own_writes_through_item_revision' = 0
    /\ UnchangedFrame_9398de72123106c1


TurnEndedNeverStagedUnderTheMarker(item_revision, offered_starts, observed_item_revision, terminal, stage_attempts, receipt_names_the_start, continuity_carried, record_epoch, ledger_epoch, record_names_binding, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere) ==
    /\ phase = "Active"
    /\ (continuity_carried = TRUE)
    /\ (record_epoch = ledger_epoch)
    /\ (record_names_binding = TRUE)
    /\ (weighed_item_revision <= observed_item_revision)
    /\ (weighing_record = "Started")
    /\ (weighed_item_revision = item_revision)
    /\ (weighing_starts = (offered_starts + 1))
    /\ (receipt_names_the_start = TRUE)
    /\ (terminal = "EndedWithoutCompleting")
    /\ (stage_attempts = 0)
    /\ (incomplete_end_starts # 0)
    /\ (started_over_record # "NoRecord")
    /\ (attention_claim_stands(bound_claimed_at_utc_ms, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere) = FALSE)
    /\ phase' = "Active"
    /\ model_step_count' = model_step_count + 1
    /\ weighing_record' = started_over_record
    /\ weighed_item_revision' = started_over_item_revision
    /\ marked_item_revision' = 0
    /\ started_over_record' = "NoRecord"
    /\ started_over_item_revision' = 0
    /\ own_writes_through_item_revision' = 0
    /\ UnchangedFrame_ea045dc0c762e9fb


TurnEndedIncompleteOverItsOwnMark(item_revision, offered_starts, observed_item_revision, terminal, stage_attempts, receipt_names_the_start, continuity_carried, record_epoch, ledger_epoch, record_names_binding, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere) ==
    /\ phase = "Active"
    /\ (continuity_carried = TRUE)
    /\ (record_epoch = ledger_epoch)
    /\ (record_names_binding = TRUE)
    /\ (weighed_item_revision <= observed_item_revision)
    /\ (weighing_record = "Started")
    /\ (weighed_item_revision = item_revision)
    /\ (weighing_starts = (offered_starts + 1))
    /\ (receipt_names_the_start = TRUE)
    /\ (terminal = "EndedWithoutCompleting")
    /\ (stage_attempts # 0)
    /\ (marked_item_revision # 0)
    /\ (marked_item_revision <= weighed_item_revision)
    /\ phase' = "Active"
    /\ model_step_count' = model_step_count + 1
    /\ weighing_record' = "EndedIncomplete"
    /\ incomplete_end_starts' = weighing_starts
    /\ marked_item_revision' = 0
    /\ started_over_record' = "NoRecord"
    /\ started_over_item_revision' = 0
    /\ own_writes_through_item_revision' = 0
    /\ UnchangedFrame_f738fe243854d7cc


ReconcileAcknowledgingIncompleteEndKeepingAnothersMarkActive(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end) ==
    /\ phase = "Active"
    /\ (continuity_carried = TRUE)
    /\ (record_epoch = ledger_epoch)
    /\ (record_names_binding = TRUE)
    /\ (weighed_item_revision <= item_revision)
    /\ (revision = expected_revision)
    /\ (weighing_record = "EndedIncomplete")
    /\ (acknowledges_incomplete_end = TRUE)
    /\ (scope = "NamedRecord")
    /\ (grant = "HostOperator")
    /\ (fenced_item_revision = item_revision)
    /\ (item_revision > 0)
    /\ (incomplete_end_starts # 0)
    /\ (incomplete_end_starts = offered_starts)
    /\ (marked_item_revision # 0)
    /\ phase' = "Active"
    /\ model_step_count' = model_step_count + 1
    /\ weighing_record' = "Baselined"
    /\ incomplete_end_starts' = 0
    /\ own_writes_through_item_revision' = 0
    /\ UnchangedFrame_fc8c6e2d33b6f40c


ReconcileAcknowledgingIncompleteEndKeepingAnothersMarkPaused(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end) ==
    /\ phase = "Paused"
    /\ (continuity_carried = TRUE)
    /\ (record_epoch = ledger_epoch)
    /\ (record_names_binding = TRUE)
    /\ (weighed_item_revision <= item_revision)
    /\ (revision = expected_revision)
    /\ (weighing_record = "EndedIncomplete")
    /\ (acknowledges_incomplete_end = TRUE)
    /\ (scope = "NamedRecord")
    /\ (grant = "HostOperator")
    /\ (fenced_item_revision = item_revision)
    /\ (item_revision > 0)
    /\ (incomplete_end_starts # 0)
    /\ (incomplete_end_starts = offered_starts)
    /\ (marked_item_revision # 0)
    /\ phase' = "Paused"
    /\ model_step_count' = model_step_count + 1
    /\ weighing_record' = "Baselined"
    /\ incomplete_end_starts' = 0
    /\ own_writes_through_item_revision' = 0
    /\ UnchangedFrame_fc8c6e2d33b6f40c


ReconcileAcknowledgingIncompleteEndKeepingAnothersMarkSuperseded(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end) ==
    /\ phase = "Superseded"
    /\ (continuity_carried = TRUE)
    /\ (record_epoch = ledger_epoch)
    /\ (record_names_binding = TRUE)
    /\ (weighed_item_revision <= item_revision)
    /\ (revision = expected_revision)
    /\ (weighing_record = "EndedIncomplete")
    /\ (acknowledges_incomplete_end = TRUE)
    /\ (scope = "NamedRecord")
    /\ (grant = "HostOperator")
    /\ (fenced_item_revision = item_revision)
    /\ (item_revision > 0)
    /\ (incomplete_end_starts # 0)
    /\ (incomplete_end_starts = offered_starts)
    /\ (marked_item_revision # 0)
    /\ phase' = "Superseded"
    /\ model_step_count' = model_step_count + 1
    /\ weighing_record' = "Baselined"
    /\ incomplete_end_starts' = 0
    /\ own_writes_through_item_revision' = 0
    /\ UnchangedFrame_fc8c6e2d33b6f40c


ReconcileAcknowledgingIncompleteEndKeepingAnothersMarkStopped(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end) ==
    /\ phase = "Stopped"
    /\ (continuity_carried = TRUE)
    /\ (record_epoch = ledger_epoch)
    /\ (record_names_binding = TRUE)
    /\ (weighed_item_revision <= item_revision)
    /\ (revision = expected_revision)
    /\ (weighing_record = "EndedIncomplete")
    /\ (acknowledges_incomplete_end = TRUE)
    /\ (scope = "NamedRecord")
    /\ (grant = "HostOperator")
    /\ (fenced_item_revision = item_revision)
    /\ (item_revision > 0)
    /\ (incomplete_end_starts # 0)
    /\ (incomplete_end_starts = offered_starts)
    /\ (marked_item_revision # 0)
    /\ phase' = "Stopped"
    /\ model_step_count' = model_step_count + 1
    /\ weighing_record' = "Baselined"
    /\ incomplete_end_starts' = 0
    /\ own_writes_through_item_revision' = 0
    /\ UnchangedFrame_fc8c6e2d33b6f40c


AcknowledgeIncompleteEndKeepingAnothersMarkActive(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end) ==
    /\ phase = "Active"
    /\ (continuity_carried = TRUE)
    /\ (record_epoch = ledger_epoch)
    /\ (record_names_binding = TRUE)
    /\ (weighed_item_revision <= item_revision)
    /\ (revision = expected_revision)
    /\ (weighing_record # "EndedIncomplete")
    /\ (weighing_record # "Started")
    /\ (acknowledges_incomplete_end = TRUE)
    /\ (scope = "NamedRecord")
    /\ (grant = "HostOperator")
    /\ (fenced_item_revision = item_revision)
    /\ (item_revision > 0)
    /\ (incomplete_end_starts # 0)
    /\ (incomplete_end_starts = offered_starts)
    /\ (marked_item_revision # 0)
    /\ phase' = "Active"
    /\ model_step_count' = model_step_count + 1
    /\ incomplete_end_starts' = 0
    /\ UnchangedFrame_065d76bbc12b45c7


AcknowledgeIncompleteEndKeepingAnothersMarkPaused(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end) ==
    /\ phase = "Paused"
    /\ (continuity_carried = TRUE)
    /\ (record_epoch = ledger_epoch)
    /\ (record_names_binding = TRUE)
    /\ (weighed_item_revision <= item_revision)
    /\ (revision = expected_revision)
    /\ (weighing_record # "EndedIncomplete")
    /\ (weighing_record # "Started")
    /\ (acknowledges_incomplete_end = TRUE)
    /\ (scope = "NamedRecord")
    /\ (grant = "HostOperator")
    /\ (fenced_item_revision = item_revision)
    /\ (item_revision > 0)
    /\ (incomplete_end_starts # 0)
    /\ (incomplete_end_starts = offered_starts)
    /\ (marked_item_revision # 0)
    /\ phase' = "Paused"
    /\ model_step_count' = model_step_count + 1
    /\ incomplete_end_starts' = 0
    /\ UnchangedFrame_065d76bbc12b45c7


AcknowledgeIncompleteEndKeepingAnothersMarkSuperseded(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end) ==
    /\ phase = "Superseded"
    /\ (continuity_carried = TRUE)
    /\ (record_epoch = ledger_epoch)
    /\ (record_names_binding = TRUE)
    /\ (weighed_item_revision <= item_revision)
    /\ (revision = expected_revision)
    /\ (weighing_record # "EndedIncomplete")
    /\ (weighing_record # "Started")
    /\ (acknowledges_incomplete_end = TRUE)
    /\ (scope = "NamedRecord")
    /\ (grant = "HostOperator")
    /\ (fenced_item_revision = item_revision)
    /\ (item_revision > 0)
    /\ (incomplete_end_starts # 0)
    /\ (incomplete_end_starts = offered_starts)
    /\ (marked_item_revision # 0)
    /\ phase' = "Superseded"
    /\ model_step_count' = model_step_count + 1
    /\ incomplete_end_starts' = 0
    /\ UnchangedFrame_065d76bbc12b45c7


AcknowledgeIncompleteEndKeepingAnothersMarkStopped(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end) ==
    /\ phase = "Stopped"
    /\ (continuity_carried = TRUE)
    /\ (record_epoch = ledger_epoch)
    /\ (record_names_binding = TRUE)
    /\ (weighed_item_revision <= item_revision)
    /\ (revision = expected_revision)
    /\ (weighing_record # "EndedIncomplete")
    /\ (weighing_record # "Started")
    /\ (acknowledges_incomplete_end = TRUE)
    /\ (scope = "NamedRecord")
    /\ (grant = "HostOperator")
    /\ (fenced_item_revision = item_revision)
    /\ (item_revision > 0)
    /\ (incomplete_end_starts # 0)
    /\ (incomplete_end_starts = offered_starts)
    /\ (marked_item_revision # 0)
    /\ phase' = "Stopped"
    /\ model_step_count' = model_step_count + 1
    /\ incomplete_end_starts' = 0
    /\ UnchangedFrame_065d76bbc12b45c7


AcknowledgeIncompleteEndAwaitsTheLaterStartActive(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end) ==
    /\ phase = "Active"
    /\ (continuity_carried = TRUE)
    /\ (record_epoch = ledger_epoch)
    /\ (record_names_binding = TRUE)
    /\ (weighed_item_revision <= item_revision)
    /\ (revision = expected_revision)
    /\ (weighing_record = "Started")
    /\ (acknowledges_incomplete_end = TRUE)
    /\ (scope = "NamedRecord")
    /\ (grant = "HostOperator")
    /\ (fenced_item_revision = item_revision)
    /\ (item_revision > 0)
    /\ (incomplete_end_starts # 0)
    /\ (incomplete_end_starts = offered_starts)
    /\ phase' = "Active"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_3ba99e497b8db985


AcknowledgeIncompleteEndAwaitsTheLaterStartPaused(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end) ==
    /\ phase = "Paused"
    /\ (continuity_carried = TRUE)
    /\ (record_epoch = ledger_epoch)
    /\ (record_names_binding = TRUE)
    /\ (weighed_item_revision <= item_revision)
    /\ (revision = expected_revision)
    /\ (weighing_record = "Started")
    /\ (acknowledges_incomplete_end = TRUE)
    /\ (scope = "NamedRecord")
    /\ (grant = "HostOperator")
    /\ (fenced_item_revision = item_revision)
    /\ (item_revision > 0)
    /\ (incomplete_end_starts # 0)
    /\ (incomplete_end_starts = offered_starts)
    /\ phase' = "Paused"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_3ba99e497b8db985


AcknowledgeIncompleteEndAwaitsTheLaterStartSuperseded(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end) ==
    /\ phase = "Superseded"
    /\ (continuity_carried = TRUE)
    /\ (record_epoch = ledger_epoch)
    /\ (record_names_binding = TRUE)
    /\ (weighed_item_revision <= item_revision)
    /\ (revision = expected_revision)
    /\ (weighing_record = "Started")
    /\ (acknowledges_incomplete_end = TRUE)
    /\ (scope = "NamedRecord")
    /\ (grant = "HostOperator")
    /\ (fenced_item_revision = item_revision)
    /\ (item_revision > 0)
    /\ (incomplete_end_starts # 0)
    /\ (incomplete_end_starts = offered_starts)
    /\ phase' = "Superseded"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_3ba99e497b8db985


AcknowledgeIncompleteEndAwaitsTheLaterStartStopped(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end) ==
    /\ phase = "Stopped"
    /\ (continuity_carried = TRUE)
    /\ (record_epoch = ledger_epoch)
    /\ (record_names_binding = TRUE)
    /\ (weighed_item_revision <= item_revision)
    /\ (revision = expected_revision)
    /\ (weighing_record = "Started")
    /\ (acknowledges_incomplete_end = TRUE)
    /\ (scope = "NamedRecord")
    /\ (grant = "HostOperator")
    /\ (fenced_item_revision = item_revision)
    /\ (item_revision > 0)
    /\ (incomplete_end_starts # 0)
    /\ (incomplete_end_starts = offered_starts)
    /\ phase' = "Stopped"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_3ba99e497b8db985


WeighPursuerWriteStartedActive(expected_revision, item_revision, written_item_revision, record_epoch, ledger_epoch, record_names_binding) ==
    /\ phase = "Active"
    /\ (record_epoch = ledger_epoch)
    /\ (record_names_binding = TRUE)
    /\ (revision = expected_revision)
    /\ (weighing_record = "Started")
    /\ (written_item_revision <= item_revision)
    /\ (IF ((own_writes_through_item_revision = 0) /\ (written_item_revision = (weighed_item_revision + 1))) THEN TRUE ELSE ((own_writes_through_item_revision # 0) /\ (written_item_revision = (own_writes_through_item_revision + 1))))
    /\ (marked_item_revision <= weighed_item_revision)
    /\ phase' = "Active"
    /\ model_step_count' = model_step_count + 1
    /\ own_writes_through_item_revision' = written_item_revision
    /\ UnchangedFrame_f00f228bbbf7f236


WeighPursuerWriteStartedPaused(expected_revision, item_revision, written_item_revision, record_epoch, ledger_epoch, record_names_binding) ==
    /\ phase = "Paused"
    /\ (record_epoch = ledger_epoch)
    /\ (record_names_binding = TRUE)
    /\ (revision = expected_revision)
    /\ (weighing_record = "Started")
    /\ (written_item_revision <= item_revision)
    /\ (IF ((own_writes_through_item_revision = 0) /\ (written_item_revision = (weighed_item_revision + 1))) THEN TRUE ELSE ((own_writes_through_item_revision # 0) /\ (written_item_revision = (own_writes_through_item_revision + 1))))
    /\ (marked_item_revision <= weighed_item_revision)
    /\ phase' = "Paused"
    /\ model_step_count' = model_step_count + 1
    /\ own_writes_through_item_revision' = written_item_revision
    /\ UnchangedFrame_f00f228bbbf7f236


TurnCompletedOverItsOwnWritesActive(item_revision, offered_starts, observed_item_revision, weighed_through_item_revision, continuity_carried, record_epoch, ledger_epoch, record_names_binding) ==
    /\ phase = "Active"
    /\ (continuity_carried = TRUE)
    /\ (record_epoch = ledger_epoch)
    /\ (record_names_binding = TRUE)
    /\ (weighed_item_revision <= observed_item_revision)
    /\ (weighing_record = "Started")
    /\ (weighed_item_revision = item_revision)
    /\ (weighing_starts = (offered_starts + 1))
    /\ (own_writes_through_item_revision # 0)
    /\ (own_writes_through_item_revision <= observed_item_revision)
    /\ (marked_item_revision <= weighed_item_revision)
    /\ phase' = "Active"
    /\ model_step_count' = model_step_count + 1
    /\ weighing_record' = "Weighed"
    /\ weighed_item_revision' = own_writes_through_item_revision
    /\ marked_item_revision' = 0
    /\ started_over_record' = "NoRecord"
    /\ started_over_item_revision' = 0
    /\ own_writes_through_item_revision' = 0
    /\ UnchangedFrame_ea045dc0c762e9fb


TurnCompletedOverItsOwnWritesPaused(item_revision, offered_starts, observed_item_revision, weighed_through_item_revision, continuity_carried, record_epoch, ledger_epoch, record_names_binding) ==
    /\ phase = "Paused"
    /\ (continuity_carried = TRUE)
    /\ (record_epoch = ledger_epoch)
    /\ (record_names_binding = TRUE)
    /\ (weighed_item_revision <= observed_item_revision)
    /\ (weighing_record = "Started")
    /\ (weighed_item_revision = item_revision)
    /\ (weighing_starts = (offered_starts + 1))
    /\ (own_writes_through_item_revision # 0)
    /\ (own_writes_through_item_revision <= observed_item_revision)
    /\ (marked_item_revision <= weighed_item_revision)
    /\ phase' = "Paused"
    /\ model_step_count' = model_step_count + 1
    /\ weighing_record' = "Weighed"
    /\ weighed_item_revision' = own_writes_through_item_revision
    /\ marked_item_revision' = 0
    /\ started_over_record' = "NoRecord"
    /\ started_over_item_revision' = 0
    /\ own_writes_through_item_revision' = 0
    /\ UnchangedFrame_ea045dc0c762e9fb


TurnCompletedOverItsOwnWritesSuperseded(item_revision, offered_starts, observed_item_revision, weighed_through_item_revision, continuity_carried, record_epoch, ledger_epoch, record_names_binding) ==
    /\ phase = "Superseded"
    /\ (continuity_carried = TRUE)
    /\ (record_epoch = ledger_epoch)
    /\ (record_names_binding = TRUE)
    /\ (weighed_item_revision <= observed_item_revision)
    /\ (weighing_record = "Started")
    /\ (weighed_item_revision = item_revision)
    /\ (weighing_starts = (offered_starts + 1))
    /\ (own_writes_through_item_revision # 0)
    /\ (own_writes_through_item_revision <= observed_item_revision)
    /\ (marked_item_revision <= weighed_item_revision)
    /\ phase' = "Superseded"
    /\ model_step_count' = model_step_count + 1
    /\ weighing_record' = "Weighed"
    /\ weighed_item_revision' = own_writes_through_item_revision
    /\ marked_item_revision' = 0
    /\ started_over_record' = "NoRecord"
    /\ started_over_item_revision' = 0
    /\ own_writes_through_item_revision' = 0
    /\ UnchangedFrame_ea045dc0c762e9fb


TurnCompletedOverItsOwnWritesStopped(item_revision, offered_starts, observed_item_revision, weighed_through_item_revision, continuity_carried, record_epoch, ledger_epoch, record_names_binding) ==
    /\ phase = "Stopped"
    /\ (continuity_carried = TRUE)
    /\ (record_epoch = ledger_epoch)
    /\ (record_names_binding = TRUE)
    /\ (weighed_item_revision <= observed_item_revision)
    /\ (weighing_record = "Started")
    /\ (weighed_item_revision = item_revision)
    /\ (weighing_starts = (offered_starts + 1))
    /\ (own_writes_through_item_revision # 0)
    /\ (own_writes_through_item_revision <= observed_item_revision)
    /\ (marked_item_revision <= weighed_item_revision)
    /\ phase' = "Stopped"
    /\ model_step_count' = model_step_count + 1
    /\ weighing_record' = "Weighed"
    /\ weighed_item_revision' = own_writes_through_item_revision
    /\ marked_item_revision' = 0
    /\ started_over_record' = "NoRecord"
    /\ started_over_item_revision' = 0
    /\ own_writes_through_item_revision' = 0
    /\ UnchangedFrame_ea045dc0c762e9fb


TurnCompletedOverItsOwnWritesKeepingAnothersMarkActive(item_revision, offered_starts, observed_item_revision, weighed_through_item_revision, continuity_carried, record_epoch, ledger_epoch, record_names_binding) ==
    /\ phase = "Active"
    /\ (continuity_carried = TRUE)
    /\ (record_epoch = ledger_epoch)
    /\ (record_names_binding = TRUE)
    /\ (weighed_item_revision <= observed_item_revision)
    /\ (weighing_record = "Started")
    /\ (weighed_item_revision = item_revision)
    /\ (weighing_starts = (offered_starts + 1))
    /\ (own_writes_through_item_revision # 0)
    /\ (own_writes_through_item_revision <= observed_item_revision)
    /\ (marked_item_revision > weighed_item_revision)
    /\ phase' = "Active"
    /\ model_step_count' = model_step_count + 1
    /\ weighing_record' = "Weighed"
    /\ weighed_item_revision' = own_writes_through_item_revision
    /\ started_over_record' = "NoRecord"
    /\ started_over_item_revision' = 0
    /\ own_writes_through_item_revision' = 0
    /\ UnchangedFrame_9398de72123106c1


TurnCompletedOverItsOwnWritesKeepingAnothersMarkPaused(item_revision, offered_starts, observed_item_revision, weighed_through_item_revision, continuity_carried, record_epoch, ledger_epoch, record_names_binding) ==
    /\ phase = "Paused"
    /\ (continuity_carried = TRUE)
    /\ (record_epoch = ledger_epoch)
    /\ (record_names_binding = TRUE)
    /\ (weighed_item_revision <= observed_item_revision)
    /\ (weighing_record = "Started")
    /\ (weighed_item_revision = item_revision)
    /\ (weighing_starts = (offered_starts + 1))
    /\ (own_writes_through_item_revision # 0)
    /\ (own_writes_through_item_revision <= observed_item_revision)
    /\ (marked_item_revision > weighed_item_revision)
    /\ phase' = "Paused"
    /\ model_step_count' = model_step_count + 1
    /\ weighing_record' = "Weighed"
    /\ weighed_item_revision' = own_writes_through_item_revision
    /\ started_over_record' = "NoRecord"
    /\ started_over_item_revision' = 0
    /\ own_writes_through_item_revision' = 0
    /\ UnchangedFrame_9398de72123106c1


TurnCompletedOverItsOwnWritesKeepingAnothersMarkSuperseded(item_revision, offered_starts, observed_item_revision, weighed_through_item_revision, continuity_carried, record_epoch, ledger_epoch, record_names_binding) ==
    /\ phase = "Superseded"
    /\ (continuity_carried = TRUE)
    /\ (record_epoch = ledger_epoch)
    /\ (record_names_binding = TRUE)
    /\ (weighed_item_revision <= observed_item_revision)
    /\ (weighing_record = "Started")
    /\ (weighed_item_revision = item_revision)
    /\ (weighing_starts = (offered_starts + 1))
    /\ (own_writes_through_item_revision # 0)
    /\ (own_writes_through_item_revision <= observed_item_revision)
    /\ (marked_item_revision > weighed_item_revision)
    /\ phase' = "Superseded"
    /\ model_step_count' = model_step_count + 1
    /\ weighing_record' = "Weighed"
    /\ weighed_item_revision' = own_writes_through_item_revision
    /\ started_over_record' = "NoRecord"
    /\ started_over_item_revision' = 0
    /\ own_writes_through_item_revision' = 0
    /\ UnchangedFrame_9398de72123106c1


TurnCompletedOverItsOwnWritesKeepingAnothersMarkStopped(item_revision, offered_starts, observed_item_revision, weighed_through_item_revision, continuity_carried, record_epoch, ledger_epoch, record_names_binding) ==
    /\ phase = "Stopped"
    /\ (continuity_carried = TRUE)
    /\ (record_epoch = ledger_epoch)
    /\ (record_names_binding = TRUE)
    /\ (weighed_item_revision <= observed_item_revision)
    /\ (weighing_record = "Started")
    /\ (weighed_item_revision = item_revision)
    /\ (weighing_starts = (offered_starts + 1))
    /\ (own_writes_through_item_revision # 0)
    /\ (own_writes_through_item_revision <= observed_item_revision)
    /\ (marked_item_revision > weighed_item_revision)
    /\ phase' = "Stopped"
    /\ model_step_count' = model_step_count + 1
    /\ weighing_record' = "Weighed"
    /\ weighed_item_revision' = own_writes_through_item_revision
    /\ started_over_record' = "NoRecord"
    /\ started_over_item_revision' = 0
    /\ own_writes_through_item_revision' = 0
    /\ UnchangedFrame_9398de72123106c1


MarkAnothersWriteWhileStartedPaused(expected_revision, item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, record_epoch, ledger_epoch, record_names_binding, written_by, writer_is_the_bindings_target) ==
    /\ phase = "Paused"
    /\ (record_epoch = ledger_epoch)
    /\ (record_names_binding = TRUE)
    /\ (weighed_item_revision <= item_revision)
    /\ (revision = expected_revision)
    /\ (weighing_record = "Started")
    /\ (written_by = "AnotherThanAPursuer")
    /\ (writer_is_the_bindings_target = FALSE)
    /\ (item_revision > weighed_item_revision)
    /\ (item_revision > marked_item_revision)
    /\ (item_revision > own_writes_through_item_revision)
    /\ phase' = "Paused"
    /\ model_step_count' = model_step_count + 1
    /\ marked_item_revision' = item_revision
    /\ UnchangedFrame_e4a2eb892e3fa49b


MarkAnothersWriteAfterIncompleteEndPaused(expected_revision, item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, record_epoch, ledger_epoch, record_names_binding, written_by, writer_is_the_bindings_target) ==
    /\ phase = "Paused"
    /\ (record_epoch = ledger_epoch)
    /\ (record_names_binding = TRUE)
    /\ (weighed_item_revision <= item_revision)
    /\ (revision = expected_revision)
    /\ (weighing_record = "EndedIncomplete")
    /\ (written_by = "AnotherThanAPursuer")
    /\ (writer_is_the_bindings_target = FALSE)
    /\ (item_revision > weighed_item_revision)
    /\ (item_revision > marked_item_revision)
    /\ phase' = "Paused"
    /\ model_step_count' = model_step_count + 1
    /\ marked_item_revision' = item_revision
    /\ UnchangedFrame_e4a2eb892e3fa49b


MarkAnothersWriteWhileTheMarkerStandsPaused(expected_revision, item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, record_epoch, ledger_epoch, record_names_binding, written_by, writer_is_the_bindings_target) ==
    /\ phase = "Paused"
    /\ (record_epoch = ledger_epoch)
    /\ (record_names_binding = TRUE)
    /\ (weighed_item_revision <= item_revision)
    /\ (revision = expected_revision)
    /\ (IF (weighing_record = "Baselined") THEN TRUE ELSE (weighing_record = "Weighed"))
    /\ (incomplete_end_starts # 0)
    /\ (written_by = "AnotherThanAPursuer")
    /\ (writer_is_the_bindings_target = FALSE)
    /\ (item_revision > weighed_item_revision)
    /\ (item_revision > marked_item_revision)
    /\ phase' = "Paused"
    /\ model_step_count' = model_step_count + 1
    /\ marked_item_revision' = item_revision
    /\ UnchangedFrame_e4a2eb892e3fa49b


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
    \/ (phase = "Active") /\ \E item_revision \in 0..2 : \E claimed_at_utc_ms \in 0..2 : \E lease_expires_at_utc_ms \in 0..2 : \E now_utc_ms \in 0..2 : \E claim_held_elsewhere \in BOOLEAN : \E continuity_carried \in BOOLEAN : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : \E record_names_binding \in BOOLEAN : ClassifyWeighingOptedOut(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, FALSE, continuity_carried, record_epoch, ledger_epoch, record_names_binding)
    \/ (phase = "Active") /\ \E item_revision \in 0..2 : \E claimed_at_utc_ms \in 0..2 : \E lease_expires_at_utc_ms \in 0..2 : \E now_utc_ms \in 0..2 : \E claim_held_elsewhere \in BOOLEAN : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : \E record_names_binding \in BOOLEAN : ClassifyWeighingContinuityNotCarried(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, TRUE, FALSE, record_epoch, ledger_epoch, record_names_binding)
    \/ (phase = "Active") /\ \E item_revision \in 0..2 : \E claimed_at_utc_ms \in 0..2 : \E lease_expires_at_utc_ms \in 0..2 : \E now_utc_ms \in 0..2 : \E claim_held_elsewhere \in BOOLEAN : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : \E record_names_binding \in BOOLEAN : ClassifyWeighingNoRecord(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, TRUE, TRUE, record_epoch, ledger_epoch, record_names_binding)
    \/ (phase = "Active") /\ \E item_revision \in 0..2 : \E claimed_at_utc_ms \in 0..2 : \E lease_expires_at_utc_ms \in 0..2 : \E now_utc_ms \in 0..2 : \E claim_held_elsewhere \in BOOLEAN : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : \E record_names_binding \in BOOLEAN : ClassifyWeighingUntrusted(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, TRUE, TRUE, record_epoch, ledger_epoch, record_names_binding)
    \/ (phase = "Active") /\ \E item_revision \in 0..2 : \E claimed_at_utc_ms \in 0..2 : \E lease_expires_at_utc_ms \in 0..2 : \E now_utc_ms \in 0..2 : \E claim_held_elsewhere \in BOOLEAN : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : ClassifyWeighingUnresolved(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, TRUE, TRUE, record_epoch, ledger_epoch, TRUE)
    \/ (phase = "Active") /\ \E item_revision \in 0..2 : \E claimed_at_utc_ms \in 0..2 : \E lease_expires_at_utc_ms \in 0..2 : \E now_utc_ms \in 0..2 : \E claim_held_elsewhere \in BOOLEAN : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : ClassifyWeighingClaimLost(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, TRUE, TRUE, record_epoch, ledger_epoch, TRUE)
    \/ (phase = "Active") /\ \E item_revision \in 0..2 : \E claimed_at_utc_ms \in 0..2 : \E lease_expires_at_utc_ms \in 0..2 : \E now_utc_ms \in 0..2 : \E claim_held_elsewhere \in BOOLEAN : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : ClassifyWeighingClaimChanged(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, TRUE, TRUE, record_epoch, ledger_epoch, TRUE)
    \/ (phase = "Active") /\ \E item_revision \in 0..2 : \E claimed_at_utc_ms \in 0..2 : \E lease_expires_at_utc_ms \in 0..2 : \E now_utc_ms \in 0..2 : \E claim_held_elsewhere \in BOOLEAN : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : ClassifyWeighingNeverWeighed(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, TRUE, TRUE, record_epoch, ledger_epoch, TRUE)
    \/ (phase = "Active") /\ \E item_revision \in 0..2 : \E claimed_at_utc_ms \in 0..2 : \E lease_expires_at_utc_ms \in 0..2 : \E now_utc_ms \in 0..2 : \E claim_held_elsewhere \in BOOLEAN : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : ClassifyWeighingStartedBehind(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, TRUE, TRUE, record_epoch, ledger_epoch, TRUE)
    \/ (phase = "Active") /\ \E item_revision \in 0..2 : \E claimed_at_utc_ms \in 0..2 : \E lease_expires_at_utc_ms \in 0..2 : \E now_utc_ms \in 0..2 : \E claim_held_elsewhere \in BOOLEAN : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : ClassifyWeighingStartedCurrent(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, TRUE, TRUE, record_epoch, ledger_epoch, TRUE)
    \/ (phase = "Active") /\ \E item_revision \in 0..2 : \E claimed_at_utc_ms \in 0..2 : \E lease_expires_at_utc_ms \in 0..2 : \E now_utc_ms \in 0..2 : \E claim_held_elsewhere \in BOOLEAN : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : ClassifyWeighingBehind(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, TRUE, TRUE, record_epoch, ledger_epoch, TRUE)
    \/ (phase = "Active") /\ \E item_revision \in 0..2 : \E claimed_at_utc_ms \in 0..2 : \E lease_expires_at_utc_ms \in 0..2 : \E now_utc_ms \in 0..2 : \E claim_held_elsewhere \in BOOLEAN : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : ClassifyWeighingCurrent(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, TRUE, TRUE, record_epoch, ledger_epoch, TRUE)
    \/ (phase = "Paused") /\ \E item_revision \in 0..2 : \E claimed_at_utc_ms \in 0..2 : \E lease_expires_at_utc_ms \in 0..2 : \E now_utc_ms \in 0..2 : \E claim_held_elsewhere \in BOOLEAN : \E turn_starts_enabled \in BOOLEAN : \E continuity_carried \in BOOLEAN : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : \E record_names_binding \in BOOLEAN : ClassifyWeighingNotActivePaused(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)
    \/ (phase = "Superseded") /\ \E item_revision \in 0..2 : \E claimed_at_utc_ms \in 0..2 : \E lease_expires_at_utc_ms \in 0..2 : \E now_utc_ms \in 0..2 : \E claim_held_elsewhere \in BOOLEAN : \E turn_starts_enabled \in BOOLEAN : \E continuity_carried \in BOOLEAN : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : \E record_names_binding \in BOOLEAN : ClassifyWeighingNotActiveSuperseded(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)
    \/ (phase = "Stopped") /\ \E item_revision \in 0..2 : \E claimed_at_utc_ms \in 0..2 : \E lease_expires_at_utc_ms \in 0..2 : \E now_utc_ms \in 0..2 : \E claim_held_elsewhere \in BOOLEAN : \E turn_starts_enabled \in BOOLEAN : \E continuity_carried \in BOOLEAN : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : \E record_names_binding \in BOOLEAN : ClassifyWeighingNotActiveStopped(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)
    \/ (phase = "Active") /\ \E witness_names_ledger \in BOOLEAN : \E witness_epoch \in 0..2 : \E ledger_epoch \in 0..2 : \E witness_starts \in 0..2 : \E ledger_starts \in 0..2 : \E witness_resolutions \in 0..2 : \E ledger_resolutions \in 0..2 : \E ledger_store_seen \in OptionU64Values : \E store_sequence \in 0..2 : ObserveContinuityCarriedActive(witness_names_ledger, witness_epoch, ledger_epoch, witness_starts, ledger_starts, witness_resolutions, ledger_resolutions, ledger_store_seen, store_sequence)
    \/ (phase = "Paused") /\ \E witness_names_ledger \in BOOLEAN : \E witness_epoch \in 0..2 : \E ledger_epoch \in 0..2 : \E witness_starts \in 0..2 : \E ledger_starts \in 0..2 : \E witness_resolutions \in 0..2 : \E ledger_resolutions \in 0..2 : \E ledger_store_seen \in OptionU64Values : \E store_sequence \in 0..2 : ObserveContinuityCarriedPaused(witness_names_ledger, witness_epoch, ledger_epoch, witness_starts, ledger_starts, witness_resolutions, ledger_resolutions, ledger_store_seen, store_sequence)
    \/ (phase = "Superseded") /\ \E witness_names_ledger \in BOOLEAN : \E witness_epoch \in 0..2 : \E ledger_epoch \in 0..2 : \E witness_starts \in 0..2 : \E ledger_starts \in 0..2 : \E witness_resolutions \in 0..2 : \E ledger_resolutions \in 0..2 : \E ledger_store_seen \in OptionU64Values : \E store_sequence \in 0..2 : ObserveContinuityCarriedSuperseded(witness_names_ledger, witness_epoch, ledger_epoch, witness_starts, ledger_starts, witness_resolutions, ledger_resolutions, ledger_store_seen, store_sequence)
    \/ (phase = "Stopped") /\ \E witness_names_ledger \in BOOLEAN : \E witness_epoch \in 0..2 : \E ledger_epoch \in 0..2 : \E witness_starts \in 0..2 : \E ledger_starts \in 0..2 : \E witness_resolutions \in 0..2 : \E ledger_resolutions \in 0..2 : \E ledger_store_seen \in OptionU64Values : \E store_sequence \in 0..2 : ObserveContinuityCarriedStopped(witness_names_ledger, witness_epoch, ledger_epoch, witness_starts, ledger_starts, witness_resolutions, ledger_resolutions, ledger_store_seen, store_sequence)
    \/ (phase = "Active") /\ \E witness_names_ledger \in BOOLEAN : \E witness_epoch \in 0..2 : \E ledger_epoch \in 0..2 : \E witness_starts \in 0..2 : \E ledger_starts \in 0..2 : \E witness_resolutions \in 0..2 : \E ledger_resolutions \in 0..2 : \E ledger_store_seen \in OptionU64Values : \E store_sequence \in 0..2 : ObserveContinuityNotCarriedActive(witness_names_ledger, witness_epoch, ledger_epoch, witness_starts, ledger_starts, witness_resolutions, ledger_resolutions, ledger_store_seen, store_sequence)
    \/ (phase = "Paused") /\ \E witness_names_ledger \in BOOLEAN : \E witness_epoch \in 0..2 : \E ledger_epoch \in 0..2 : \E witness_starts \in 0..2 : \E ledger_starts \in 0..2 : \E witness_resolutions \in 0..2 : \E ledger_resolutions \in 0..2 : \E ledger_store_seen \in OptionU64Values : \E store_sequence \in 0..2 : ObserveContinuityNotCarriedPaused(witness_names_ledger, witness_epoch, ledger_epoch, witness_starts, ledger_starts, witness_resolutions, ledger_resolutions, ledger_store_seen, store_sequence)
    \/ (phase = "Superseded") /\ \E witness_names_ledger \in BOOLEAN : \E witness_epoch \in 0..2 : \E ledger_epoch \in 0..2 : \E witness_starts \in 0..2 : \E ledger_starts \in 0..2 : \E witness_resolutions \in 0..2 : \E ledger_resolutions \in 0..2 : \E ledger_store_seen \in OptionU64Values : \E store_sequence \in 0..2 : ObserveContinuityNotCarriedSuperseded(witness_names_ledger, witness_epoch, ledger_epoch, witness_starts, ledger_starts, witness_resolutions, ledger_resolutions, ledger_store_seen, store_sequence)
    \/ (phase = "Stopped") /\ \E witness_names_ledger \in BOOLEAN : \E witness_epoch \in 0..2 : \E ledger_epoch \in 0..2 : \E witness_starts \in 0..2 : \E ledger_starts \in 0..2 : \E witness_resolutions \in 0..2 : \E ledger_resolutions \in 0..2 : \E ledger_store_seen \in OptionU64Values : \E store_sequence \in 0..2 : ObserveContinuityNotCarriedStopped(witness_names_ledger, witness_epoch, ledger_epoch, witness_starts, ledger_starts, witness_resolutions, ledger_resolutions, ledger_store_seen, store_sequence)
    \/ (phase = "Active") /\ \E witness_names_ledger \in BOOLEAN : \E witness_epoch \in 0..2 : \E ledger_epoch \in 0..2 : \E witness_starts \in 0..2 : \E ledger_starts \in 0..2 : \E witness_resolutions \in 0..2 : \E ledger_resolutions \in 0..2 : \E ledger_store_seen \in OptionU64Values : \E store_sequence \in 0..2 : ObserveContinuityStoreWrittenPastActive(witness_names_ledger, witness_epoch, ledger_epoch, witness_starts, ledger_starts, witness_resolutions, ledger_resolutions, ledger_store_seen, store_sequence)
    \/ (phase = "Paused") /\ \E witness_names_ledger \in BOOLEAN : \E witness_epoch \in 0..2 : \E ledger_epoch \in 0..2 : \E witness_starts \in 0..2 : \E ledger_starts \in 0..2 : \E witness_resolutions \in 0..2 : \E ledger_resolutions \in 0..2 : \E ledger_store_seen \in OptionU64Values : \E store_sequence \in 0..2 : ObserveContinuityStoreWrittenPastPaused(witness_names_ledger, witness_epoch, ledger_epoch, witness_starts, ledger_starts, witness_resolutions, ledger_resolutions, ledger_store_seen, store_sequence)
    \/ (phase = "Superseded") /\ \E witness_names_ledger \in BOOLEAN : \E witness_epoch \in 0..2 : \E ledger_epoch \in 0..2 : \E witness_starts \in 0..2 : \E ledger_starts \in 0..2 : \E witness_resolutions \in 0..2 : \E ledger_resolutions \in 0..2 : \E ledger_store_seen \in OptionU64Values : \E store_sequence \in 0..2 : ObserveContinuityStoreWrittenPastSuperseded(witness_names_ledger, witness_epoch, ledger_epoch, witness_starts, ledger_starts, witness_resolutions, ledger_resolutions, ledger_store_seen, store_sequence)
    \/ (phase = "Stopped") /\ \E witness_names_ledger \in BOOLEAN : \E witness_epoch \in 0..2 : \E ledger_epoch \in 0..2 : \E witness_starts \in 0..2 : \E ledger_starts \in 0..2 : \E witness_resolutions \in 0..2 : \E ledger_resolutions \in 0..2 : \E ledger_store_seen \in OptionU64Values : \E store_sequence \in 0..2 : ObserveContinuityStoreWrittenPastStopped(witness_names_ledger, witness_epoch, ledger_epoch, witness_starts, ledger_starts, witness_resolutions, ledger_resolutions, ledger_store_seen, store_sequence)
    \/ (phase = "Active") /\ \E attempt_starts \in 0..2 : \E handover_target_is_recorded \in BOOLEAN : \E deduplication \in AttentionHandoverDeduplicationValues : \E item_revision \in 0..2 : \E claimed_at_utc_ms \in 0..2 : \E lease_expires_at_utc_ms \in 0..2 : \E now_utc_ms \in 0..2 : \E claim_held_elsewhere \in BOOLEAN : \E continuity_carried \in BOOLEAN : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : \E record_names_binding \in BOOLEAN : ClassifyAttemptOptedOut(attempt_starts, handover_target_is_recorded, deduplication, item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, FALSE, continuity_carried, record_epoch, ledger_epoch, record_names_binding)
    \/ (phase = "Active") /\ \E attempt_starts \in 0..2 : \E handover_target_is_recorded \in BOOLEAN : \E deduplication \in AttentionHandoverDeduplicationValues : \E item_revision \in 0..2 : \E claimed_at_utc_ms \in 0..2 : \E lease_expires_at_utc_ms \in 0..2 : \E now_utc_ms \in 0..2 : \E claim_held_elsewhere \in BOOLEAN : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : \E record_names_binding \in BOOLEAN : ClassifyAttemptContinuityNotCarried(attempt_starts, handover_target_is_recorded, deduplication, item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, TRUE, FALSE, record_epoch, ledger_epoch, record_names_binding)
    \/ (phase = "Active") /\ \E attempt_starts \in 0..2 : \E handover_target_is_recorded \in BOOLEAN : \E deduplication \in AttentionHandoverDeduplicationValues : \E item_revision \in 0..2 : \E claimed_at_utc_ms \in 0..2 : \E lease_expires_at_utc_ms \in 0..2 : \E now_utc_ms \in 0..2 : \E claim_held_elsewhere \in BOOLEAN : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : \E record_names_binding \in BOOLEAN : ClassifyAttemptUntrusted(attempt_starts, handover_target_is_recorded, deduplication, item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, TRUE, TRUE, record_epoch, ledger_epoch, record_names_binding)
    \/ (phase = "Active") /\ \E attempt_starts \in 0..2 : \E handover_target_is_recorded \in BOOLEAN : \E deduplication \in AttentionHandoverDeduplicationValues : \E item_revision \in 0..2 : \E claimed_at_utc_ms \in 0..2 : \E lease_expires_at_utc_ms \in 0..2 : \E now_utc_ms \in 0..2 : \E claim_held_elsewhere \in BOOLEAN : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : ClassifyAttemptNotTheStandingStart(attempt_starts, handover_target_is_recorded, deduplication, item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, TRUE, TRUE, record_epoch, ledger_epoch, TRUE)
    \/ (phase = "Active") /\ \E attempt_starts \in 0..2 : \E handover_target_is_recorded \in BOOLEAN : \E deduplication \in AttentionHandoverDeduplicationValues : \E item_revision \in 0..2 : \E claimed_at_utc_ms \in 0..2 : \E lease_expires_at_utc_ms \in 0..2 : \E now_utc_ms \in 0..2 : \E claim_held_elsewhere \in BOOLEAN : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : ClassifyAttemptClaimLost(attempt_starts, handover_target_is_recorded, deduplication, item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, TRUE, TRUE, record_epoch, ledger_epoch, TRUE)
    \/ (phase = "Active") /\ \E attempt_starts \in 0..2 : \E deduplication \in AttentionHandoverDeduplicationValues : \E item_revision \in 0..2 : \E claimed_at_utc_ms \in 0..2 : \E lease_expires_at_utc_ms \in 0..2 : \E now_utc_ms \in 0..2 : \E claim_held_elsewhere \in BOOLEAN : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : ClassifyAttemptAnotherTarget(attempt_starts, FALSE, deduplication, item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, TRUE, TRUE, record_epoch, ledger_epoch, TRUE)
    \/ (phase = "Active") /\ \E attempt_starts \in 0..2 : \E deduplication \in AttentionHandoverDeduplicationValues : \E item_revision \in 0..2 : \E claimed_at_utc_ms \in 0..2 : \E lease_expires_at_utc_ms \in 0..2 : \E now_utc_ms \in 0..2 : \E claim_held_elsewhere \in BOOLEAN : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : ClassifyAttemptDoNotResubmit(attempt_starts, TRUE, deduplication, item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, TRUE, TRUE, record_epoch, ledger_epoch, TRUE)
    \/ (phase = "Active") /\ \E attempt_starts \in 0..2 : \E deduplication \in AttentionHandoverDeduplicationValues : \E item_revision \in 0..2 : \E claimed_at_utc_ms \in 0..2 : \E lease_expires_at_utc_ms \in 0..2 : \E now_utc_ms \in 0..2 : \E claim_held_elsewhere \in BOOLEAN : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : ClassifyAttemptHandOverAgain(attempt_starts, TRUE, deduplication, item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, TRUE, TRUE, record_epoch, ledger_epoch, TRUE)
    \/ (phase = "Paused") /\ \E attempt_starts \in 0..2 : \E handover_target_is_recorded \in BOOLEAN : \E deduplication \in AttentionHandoverDeduplicationValues : \E item_revision \in 0..2 : \E claimed_at_utc_ms \in 0..2 : \E lease_expires_at_utc_ms \in 0..2 : \E now_utc_ms \in 0..2 : \E claim_held_elsewhere \in BOOLEAN : \E turn_starts_enabled \in BOOLEAN : \E continuity_carried \in BOOLEAN : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : \E record_names_binding \in BOOLEAN : ClassifyAttemptNotActivePaused(attempt_starts, handover_target_is_recorded, deduplication, item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)
    \/ (phase = "Superseded") /\ \E attempt_starts \in 0..2 : \E handover_target_is_recorded \in BOOLEAN : \E deduplication \in AttentionHandoverDeduplicationValues : \E item_revision \in 0..2 : \E claimed_at_utc_ms \in 0..2 : \E lease_expires_at_utc_ms \in 0..2 : \E now_utc_ms \in 0..2 : \E claim_held_elsewhere \in BOOLEAN : \E turn_starts_enabled \in BOOLEAN : \E continuity_carried \in BOOLEAN : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : \E record_names_binding \in BOOLEAN : ClassifyAttemptNotActiveSuperseded(attempt_starts, handover_target_is_recorded, deduplication, item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)
    \/ (phase = "Stopped") /\ \E attempt_starts \in 0..2 : \E handover_target_is_recorded \in BOOLEAN : \E deduplication \in AttentionHandoverDeduplicationValues : \E item_revision \in 0..2 : \E claimed_at_utc_ms \in 0..2 : \E lease_expires_at_utc_ms \in 0..2 : \E now_utc_ms \in 0..2 : \E claim_held_elsewhere \in BOOLEAN : \E turn_starts_enabled \in BOOLEAN : \E continuity_carried \in BOOLEAN : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : \E record_names_binding \in BOOLEAN : ClassifyAttemptNotActiveStopped(attempt_starts, handover_target_is_recorded, deduplication, item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding)
    \/ (phase = "Active") /\ \E origin \in AttentionWeighingOriginValues : \E item_revision \in 0..2 : \E creator \in AttentionBindingCreatorValues : \E mode \in WorkAttentionModeValues : \E replaced_record \in AttentionWeighingRecordValues : \E replaced_weighed_item_revision \in 0..2 : InitializeWeighingAtCreation(origin, item_revision, creator, mode, replaced_record, replaced_weighed_item_revision)
    \/ (phase = "Active") /\ \E origin \in AttentionWeighingOriginValues : \E item_revision \in 0..2 : \E creator \in AttentionBindingCreatorValues : \E mode \in WorkAttentionModeValues : \E replaced_record \in AttentionWeighingRecordValues : \E replaced_weighed_item_revision \in 0..2 : InitializeWeighingOwed(origin, item_revision, creator, mode, replaced_record, replaced_weighed_item_revision)
    \/ (phase = "Active") /\ \E origin \in AttentionWeighingOriginValues : \E item_revision \in 0..2 : \E creator \in AttentionBindingCreatorValues : \E mode \in WorkAttentionModeValues : \E replaced_record \in AttentionWeighingRecordValues : \E replaced_weighed_item_revision \in 0..2 : InitializeWeighingUnresolvedOverOwedWork(origin, item_revision, creator, mode, replaced_record, replaced_weighed_item_revision)
    \/ (phase = "Active") /\ \E origin \in AttentionWeighingOriginValues : \E item_revision \in 0..2 : \E creator \in AttentionBindingCreatorValues : \E mode \in WorkAttentionModeValues : \E replaced_record \in AttentionWeighingRecordValues : \E replaced_weighed_item_revision \in 0..2 : InitializeWeighingUnresolved(origin, item_revision, creator, mode, replaced_record, replaced_weighed_item_revision)
    \/ (phase = "Paused") /\ \E origin \in AttentionWeighingOriginValues : \E item_revision \in 0..2 : \E creator \in AttentionBindingCreatorValues : \E mode \in WorkAttentionModeValues : \E replaced_record \in AttentionWeighingRecordValues : \E replaced_weighed_item_revision \in 0..2 : InitializeWeighingUnresolvedNotActivePaused(origin, item_revision, creator, mode, replaced_record, replaced_weighed_item_revision)
    \/ (phase = "Superseded") /\ \E origin \in AttentionWeighingOriginValues : \E item_revision \in 0..2 : \E creator \in AttentionBindingCreatorValues : \E mode \in WorkAttentionModeValues : \E replaced_record \in AttentionWeighingRecordValues : \E replaced_weighed_item_revision \in 0..2 : InitializeWeighingUnresolvedNotActiveSuperseded(origin, item_revision, creator, mode, replaced_record, replaced_weighed_item_revision)
    \/ (phase = "Stopped") /\ \E origin \in AttentionWeighingOriginValues : \E item_revision \in 0..2 : \E creator \in AttentionBindingCreatorValues : \E mode \in WorkAttentionModeValues : \E replaced_record \in AttentionWeighingRecordValues : \E replaced_weighed_item_revision \in 0..2 : InitializeWeighingUnresolvedNotActiveStopped(origin, item_revision, creator, mode, replaced_record, replaced_weighed_item_revision)
    \/ (phase = "Active") /\ \E expected_revision \in {revision} : \E item_revision \in 0..2 : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : \E latest_sequence \in 0..2 : \E covered_sequence \in 0..2 : \E started_sequence \in 0..2 : ReconsiderReleasedDependency(expected_revision, item_revision, record_epoch, ledger_epoch, TRUE, TRUE, TRUE, TRUE, TRUE, latest_sequence, covered_sequence, started_sequence)
    \/ (phase = "Active") /\ \E started_revision \in 0..2 : \E recorded_own_revision \in 0..2 : \E observed_item_revision \in 0..2 : \E starts \in 0..2 : \E prior \in AttentionWeighingRecordValues : \E captured_sequence \in 0..2 : \E covered_sequence \in 0..2 : \E latest_sequence \in 0..2 : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : RestoreReleasedDependencyActive(started_revision, recorded_own_revision, observed_item_revision, starts, prior, captured_sequence, covered_sequence, latest_sequence, record_epoch, ledger_epoch, TRUE, TRUE)
    \/ (phase = "Paused") /\ \E started_revision \in 0..2 : \E recorded_own_revision \in 0..2 : \E observed_item_revision \in 0..2 : \E starts \in 0..2 : \E prior \in AttentionWeighingRecordValues : \E captured_sequence \in 0..2 : \E covered_sequence \in 0..2 : \E latest_sequence \in 0..2 : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : RestoreReleasedDependencyPaused(started_revision, recorded_own_revision, observed_item_revision, starts, prior, captured_sequence, covered_sequence, latest_sequence, record_epoch, ledger_epoch, TRUE, TRUE)
    \/ (phase = "Superseded") /\ \E started_revision \in 0..2 : \E recorded_own_revision \in 0..2 : \E observed_item_revision \in 0..2 : \E starts \in 0..2 : \E prior \in AttentionWeighingRecordValues : \E captured_sequence \in 0..2 : \E covered_sequence \in 0..2 : \E latest_sequence \in 0..2 : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : RestoreReleasedDependencySuperseded(started_revision, recorded_own_revision, observed_item_revision, starts, prior, captured_sequence, covered_sequence, latest_sequence, record_epoch, ledger_epoch, TRUE, TRUE)
    \/ (phase = "Stopped") /\ \E started_revision \in 0..2 : \E recorded_own_revision \in 0..2 : \E observed_item_revision \in 0..2 : \E starts \in 0..2 : \E prior \in AttentionWeighingRecordValues : \E captured_sequence \in 0..2 : \E covered_sequence \in 0..2 : \E latest_sequence \in 0..2 : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : RestoreReleasedDependencyStopped(started_revision, recorded_own_revision, observed_item_revision, starts, prior, captured_sequence, covered_sequence, latest_sequence, record_epoch, ledger_epoch, TRUE, TRUE)
    \/ (phase = "Active") /\ \E expected_revision \in {revision} : \E item_revision \in 0..2 : \E claimed_at_utc_ms \in 0..2 : \E lease_expires_at_utc_ms \in 0..2 : \E now_utc_ms \in 0..2 : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : \E written_by \in AttentionWriteAttributionValues : \E writer_is_the_bindings_target \in BOOLEAN : MarkUnweighedClaimed(expected_revision, item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, record_epoch, ledger_epoch, TRUE, written_by, writer_is_the_bindings_target)
    \/ (phase = "Active") /\ \E expected_revision \in {revision} : \E item_revision \in 0..2 : \E claimed_at_utc_ms \in 0..2 : \E lease_expires_at_utc_ms \in 0..2 : \E now_utc_ms \in 0..2 : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : \E written_by \in AttentionWriteAttributionValues : \E writer_is_the_bindings_target \in BOOLEAN : MarkUnweighedUnclaimed(expected_revision, item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, record_epoch, ledger_epoch, TRUE, written_by, writer_is_the_bindings_target)
    \/ (phase = "Active") /\ \E expected_revision \in {revision} : \E item_revision \in 0..2 : \E written_item_revision \in 0..2 : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : WeighPursuerWriteBaselinedActive(expected_revision, item_revision, written_item_revision, record_epoch, ledger_epoch, TRUE)
    \/ (phase = "Paused") /\ \E expected_revision \in {revision} : \E item_revision \in 0..2 : \E written_item_revision \in 0..2 : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : WeighPursuerWriteBaselinedPaused(expected_revision, item_revision, written_item_revision, record_epoch, ledger_epoch, TRUE)
    \/ (phase = "Active") /\ \E expected_revision \in {revision} : \E item_revision \in 0..2 : \E written_item_revision \in 0..2 : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : WeighPursuerWriteWeighedActive(expected_revision, item_revision, written_item_revision, record_epoch, ledger_epoch, TRUE)
    \/ (phase = "Paused") /\ \E expected_revision \in {revision} : \E item_revision \in 0..2 : \E written_item_revision \in 0..2 : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : WeighPursuerWriteWeighedPaused(expected_revision, item_revision, written_item_revision, record_epoch, ledger_epoch, TRUE)
    \/ (phase = "Active") /\ \E item_revision \in 0..2 : \E claimed_at_utc_ms \in 0..2 : \E lease_expires_at_utc_ms \in 0..2 : \E now_utc_ms \in 0..2 : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : BindClaimActive(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, TRUE, record_epoch, ledger_epoch, TRUE)
    \/ (phase = "Active") /\ \E expected_revision \in {revision} : \E projected_item_revision \in 0..2 : \E item_revision \in 0..2 : \E offered_starts \in 0..2 : \E claimed_at_utc_ms \in 0..2 : \E lease_expires_at_utc_ms \in 0..2 : \E now_utc_ms \in 0..2 : \E claim_held_elsewhere \in BOOLEAN : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : \E exchange_depth \in 0..2 : TurnStartFirst(expected_revision, projected_item_revision, item_revision, offered_starts, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, TRUE, TRUE, record_epoch, ledger_epoch, TRUE, exchange_depth)
    \/ (phase = "Active") /\ \E item_revision \in 0..2 : \E offered_starts \in 0..2 : \E observed_item_revision \in 0..2 : \E weighed_through_item_revision \in 0..2 : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : TurnCompletedActive(item_revision, offered_starts, observed_item_revision, weighed_through_item_revision, TRUE, record_epoch, ledger_epoch, TRUE)
    \/ (phase = "Paused") /\ \E item_revision \in 0..2 : \E offered_starts \in 0..2 : \E observed_item_revision \in 0..2 : \E weighed_through_item_revision \in 0..2 : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : TurnCompletedPaused(item_revision, offered_starts, observed_item_revision, weighed_through_item_revision, TRUE, record_epoch, ledger_epoch, TRUE)
    \/ (phase = "Superseded") /\ \E item_revision \in 0..2 : \E offered_starts \in 0..2 : \E observed_item_revision \in 0..2 : \E weighed_through_item_revision \in 0..2 : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : TurnCompletedSuperseded(item_revision, offered_starts, observed_item_revision, weighed_through_item_revision, TRUE, record_epoch, ledger_epoch, TRUE)
    \/ (phase = "Stopped") /\ \E item_revision \in 0..2 : \E offered_starts \in 0..2 : \E observed_item_revision \in 0..2 : \E weighed_through_item_revision \in 0..2 : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : TurnCompletedStopped(item_revision, offered_starts, observed_item_revision, weighed_through_item_revision, TRUE, record_epoch, ledger_epoch, TRUE)
    \/ (phase = "Active") /\ \E item_revision \in 0..2 : \E offered_starts \in 0..2 : \E observed_item_revision \in 0..2 : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : \E claimed_at_utc_ms \in 0..2 : \E lease_expires_at_utc_ms \in 0..2 : \E now_utc_ms \in 0..2 : \E claim_held_elsewhere \in BOOLEAN : WithdrawTurnStartActive(item_revision, offered_starts, observed_item_revision, TRUE, record_epoch, ledger_epoch, TRUE, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere)
    \/ (phase = "Paused") /\ \E item_revision \in 0..2 : \E offered_starts \in 0..2 : \E observed_item_revision \in 0..2 : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : \E claimed_at_utc_ms \in 0..2 : \E lease_expires_at_utc_ms \in 0..2 : \E now_utc_ms \in 0..2 : \E claim_held_elsewhere \in BOOLEAN : WithdrawTurnStartPaused(item_revision, offered_starts, observed_item_revision, TRUE, record_epoch, ledger_epoch, TRUE, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere)
    \/ (phase = "Superseded") /\ \E item_revision \in 0..2 : \E offered_starts \in 0..2 : \E observed_item_revision \in 0..2 : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : \E claimed_at_utc_ms \in 0..2 : \E lease_expires_at_utc_ms \in 0..2 : \E now_utc_ms \in 0..2 : \E claim_held_elsewhere \in BOOLEAN : WithdrawTurnStartSuperseded(item_revision, offered_starts, observed_item_revision, TRUE, record_epoch, ledger_epoch, TRUE, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere)
    \/ (phase = "Stopped") /\ \E item_revision \in 0..2 : \E offered_starts \in 0..2 : \E observed_item_revision \in 0..2 : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : \E claimed_at_utc_ms \in 0..2 : \E lease_expires_at_utc_ms \in 0..2 : \E now_utc_ms \in 0..2 : \E claim_held_elsewhere \in BOOLEAN : WithdrawTurnStartStopped(item_revision, offered_starts, observed_item_revision, TRUE, record_epoch, ledger_epoch, TRUE, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere)
    \/ (phase = "Active") /\ \E expected_revision \in {revision} : \E item_revision \in 0..2 : \E fenced_item_revision \in 0..2 : \E offered_starts \in 0..2 : \E grant \in AttentionReconciliationGrantValues : \E scope \in AttentionReconciliationScopeValues : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : ReconcileWeighingActive(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, TRUE, record_epoch, ledger_epoch, TRUE, FALSE)
    \/ (phase = "Paused") /\ \E expected_revision \in {revision} : \E item_revision \in 0..2 : \E fenced_item_revision \in 0..2 : \E offered_starts \in 0..2 : \E grant \in AttentionReconciliationGrantValues : \E scope \in AttentionReconciliationScopeValues : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : ReconcileWeighingPaused(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, TRUE, record_epoch, ledger_epoch, TRUE, FALSE)
    \/ (phase = "Superseded") /\ \E expected_revision \in {revision} : \E item_revision \in 0..2 : \E fenced_item_revision \in 0..2 : \E offered_starts \in 0..2 : \E grant \in AttentionReconciliationGrantValues : \E scope \in AttentionReconciliationScopeValues : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : ReconcileWeighingSuperseded(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, TRUE, record_epoch, ledger_epoch, TRUE, FALSE)
    \/ (phase = "Stopped") /\ \E expected_revision \in {revision} : \E item_revision \in 0..2 : \E fenced_item_revision \in 0..2 : \E offered_starts \in 0..2 : \E grant \in AttentionReconciliationGrantValues : \E scope \in AttentionReconciliationScopeValues : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : ReconcileWeighingStopped(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, TRUE, record_epoch, ledger_epoch, TRUE, FALSE)
    \/ (phase = "Active") /\ \E item_revision \in 0..2 : \E offered_starts \in 0..2 : \E observed_item_revision \in 0..2 : \E terminal \in AttentionRunTerminalValues : \E stage_attempts \in 0..2 : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : \E claimed_at_utc_ms \in 0..2 : \E lease_expires_at_utc_ms \in 0..2 : \E now_utc_ms \in 0..2 : \E claim_held_elsewhere \in BOOLEAN : TurnEndedIncomplete(item_revision, offered_starts, observed_item_revision, terminal, stage_attempts, TRUE, TRUE, record_epoch, ledger_epoch, TRUE, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere)
    \/ (phase = "Active") /\ \E item_revision \in 0..2 : \E offered_starts \in 0..2 : \E observed_item_revision \in 0..2 : \E terminal \in AttentionRunTerminalValues : \E stage_attempts \in 0..2 : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : \E claimed_at_utc_ms \in 0..2 : \E lease_expires_at_utc_ms \in 0..2 : \E now_utc_ms \in 0..2 : \E claim_held_elsewhere \in BOOLEAN : TurnEndedNeverStaged(item_revision, offered_starts, observed_item_revision, terminal, stage_attempts, TRUE, TRUE, record_epoch, ledger_epoch, TRUE, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere)
    \/ (phase = "Active") /\ \E expected_revision \in {revision} : \E item_revision \in 0..2 : \E claimed_at_utc_ms \in 0..2 : \E lease_expires_at_utc_ms \in 0..2 : \E now_utc_ms \in 0..2 : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : \E written_by \in AttentionWriteAttributionValues : MarkAnothersWriteWhileStarted(expected_revision, item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, record_epoch, ledger_epoch, TRUE, written_by, FALSE)
    \/ (phase = "Active") /\ \E expected_revision \in {revision} : \E item_revision \in 0..2 : \E claimed_at_utc_ms \in 0..2 : \E lease_expires_at_utc_ms \in 0..2 : \E now_utc_ms \in 0..2 : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : \E written_by \in AttentionWriteAttributionValues : MarkAnothersWriteAfterIncompleteEnd(expected_revision, item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, record_epoch, ledger_epoch, TRUE, written_by, FALSE)
    \/ (phase = "Active") /\ \E item_revision \in 0..2 : \E claimed_at_utc_ms \in 0..2 : \E lease_expires_at_utc_ms \in 0..2 : \E now_utc_ms \in 0..2 : \E claim_held_elsewhere \in BOOLEAN : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : ClassifyWeighingEndedIncomplete(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, TRUE, TRUE, record_epoch, ledger_epoch, TRUE)
    \/ (phase = "Active") /\ \E item_revision \in 0..2 : \E claimed_at_utc_ms \in 0..2 : \E lease_expires_at_utc_ms \in 0..2 : \E now_utc_ms \in 0..2 : \E claim_held_elsewhere \in BOOLEAN : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : ClassifyWeighingOwedAfterIncompleteEnd(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, TRUE, TRUE, record_epoch, ledger_epoch, TRUE)
    \/ (phase = "Active") /\ \E expected_revision \in {revision} : \E projected_item_revision \in 0..2 : \E item_revision \in 0..2 : \E offered_starts \in 0..2 : \E claimed_at_utc_ms \in 0..2 : \E lease_expires_at_utc_ms \in 0..2 : \E now_utc_ms \in 0..2 : \E claim_held_elsewhere \in BOOLEAN : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : \E exchange_depth \in 0..2 : TurnStartAfterIncompleteEnd(expected_revision, projected_item_revision, item_revision, offered_starts, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, TRUE, TRUE, record_epoch, ledger_epoch, TRUE, exchange_depth)
    \/ (phase = "Active") /\ \E attempt_starts \in 0..2 : \E handover_target_is_recorded \in BOOLEAN : \E deduplication \in AttentionHandoverDeduplicationValues : \E item_revision \in 0..2 : \E claimed_at_utc_ms \in 0..2 : \E lease_expires_at_utc_ms \in 0..2 : \E now_utc_ms \in 0..2 : \E claim_held_elsewhere \in BOOLEAN : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : ClassifyAttemptEndedIncomplete(attempt_starts, handover_target_is_recorded, deduplication, item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, TRUE, TRUE, record_epoch, ledger_epoch, TRUE)
    \/ (phase = "Active") /\ \E expected_revision \in {revision} : \E item_revision \in 0..2 : \E fenced_item_revision \in 0..2 : \E offered_starts \in 0..2 : \E grant \in AttentionReconciliationGrantValues : \E scope \in AttentionReconciliationScopeValues : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : ReconcileAcknowledgingIncompleteEndActive(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, TRUE, record_epoch, ledger_epoch, TRUE, TRUE)
    \/ (phase = "Paused") /\ \E expected_revision \in {revision} : \E item_revision \in 0..2 : \E fenced_item_revision \in 0..2 : \E offered_starts \in 0..2 : \E grant \in AttentionReconciliationGrantValues : \E scope \in AttentionReconciliationScopeValues : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : ReconcileAcknowledgingIncompleteEndPaused(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, TRUE, record_epoch, ledger_epoch, TRUE, TRUE)
    \/ (phase = "Superseded") /\ \E expected_revision \in {revision} : \E item_revision \in 0..2 : \E fenced_item_revision \in 0..2 : \E offered_starts \in 0..2 : \E grant \in AttentionReconciliationGrantValues : \E scope \in AttentionReconciliationScopeValues : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : ReconcileAcknowledgingIncompleteEndSuperseded(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, TRUE, record_epoch, ledger_epoch, TRUE, TRUE)
    \/ (phase = "Stopped") /\ \E expected_revision \in {revision} : \E item_revision \in 0..2 : \E fenced_item_revision \in 0..2 : \E offered_starts \in 0..2 : \E grant \in AttentionReconciliationGrantValues : \E scope \in AttentionReconciliationScopeValues : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : ReconcileAcknowledgingIncompleteEndStopped(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, TRUE, record_epoch, ledger_epoch, TRUE, TRUE)
    \/ (phase = "Active") /\ \E expected_revision \in {revision} : \E item_revision \in 0..2 : \E fenced_item_revision \in 0..2 : \E offered_starts \in 0..2 : \E grant \in AttentionReconciliationGrantValues : \E scope \in AttentionReconciliationScopeValues : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : AcknowledgeIncompleteEndActive(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, TRUE, record_epoch, ledger_epoch, TRUE, TRUE)
    \/ (phase = "Paused") /\ \E expected_revision \in {revision} : \E item_revision \in 0..2 : \E fenced_item_revision \in 0..2 : \E offered_starts \in 0..2 : \E grant \in AttentionReconciliationGrantValues : \E scope \in AttentionReconciliationScopeValues : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : AcknowledgeIncompleteEndPaused(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, TRUE, record_epoch, ledger_epoch, TRUE, TRUE)
    \/ (phase = "Superseded") /\ \E expected_revision \in {revision} : \E item_revision \in 0..2 : \E fenced_item_revision \in 0..2 : \E offered_starts \in 0..2 : \E grant \in AttentionReconciliationGrantValues : \E scope \in AttentionReconciliationScopeValues : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : AcknowledgeIncompleteEndSuperseded(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, TRUE, record_epoch, ledger_epoch, TRUE, TRUE)
    \/ (phase = "Stopped") /\ \E expected_revision \in {revision} : \E item_revision \in 0..2 : \E fenced_item_revision \in 0..2 : \E offered_starts \in 0..2 : \E grant \in AttentionReconciliationGrantValues : \E scope \in AttentionReconciliationScopeValues : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : AcknowledgeIncompleteEndStopped(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, TRUE, record_epoch, ledger_epoch, TRUE, TRUE)
    \/ (phase = "Active") /\ \E item_revision \in 0..2 : \E offered_starts \in 0..2 : \E observed_item_revision \in 0..2 : \E weighed_through_item_revision \in 0..2 : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : TurnCompletedKeepingAnothersMarkActive(item_revision, offered_starts, observed_item_revision, weighed_through_item_revision, TRUE, record_epoch, ledger_epoch, TRUE)
    \/ (phase = "Paused") /\ \E item_revision \in 0..2 : \E offered_starts \in 0..2 : \E observed_item_revision \in 0..2 : \E weighed_through_item_revision \in 0..2 : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : TurnCompletedKeepingAnothersMarkPaused(item_revision, offered_starts, observed_item_revision, weighed_through_item_revision, TRUE, record_epoch, ledger_epoch, TRUE)
    \/ (phase = "Superseded") /\ \E item_revision \in 0..2 : \E offered_starts \in 0..2 : \E observed_item_revision \in 0..2 : \E weighed_through_item_revision \in 0..2 : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : TurnCompletedKeepingAnothersMarkSuperseded(item_revision, offered_starts, observed_item_revision, weighed_through_item_revision, TRUE, record_epoch, ledger_epoch, TRUE)
    \/ (phase = "Stopped") /\ \E item_revision \in 0..2 : \E offered_starts \in 0..2 : \E observed_item_revision \in 0..2 : \E weighed_through_item_revision \in 0..2 : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : TurnCompletedKeepingAnothersMarkStopped(item_revision, offered_starts, observed_item_revision, weighed_through_item_revision, TRUE, record_epoch, ledger_epoch, TRUE)
    \/ (phase = "Active") /\ \E expected_revision \in {revision} : \E item_revision \in 0..2 : \E claimed_at_utc_ms \in 0..2 : \E lease_expires_at_utc_ms \in 0..2 : \E now_utc_ms \in 0..2 : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : \E written_by \in AttentionWriteAttributionValues : MarkAnothersWriteWhileTheMarkerStands(expected_revision, item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, record_epoch, ledger_epoch, TRUE, written_by, FALSE)
    \/ (phase = "Active") /\ \E item_revision \in 0..2 : \E claimed_at_utc_ms \in 0..2 : \E lease_expires_at_utc_ms \in 0..2 : \E now_utc_ms \in 0..2 : \E claim_held_elsewhere \in BOOLEAN : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : ClassifyWeighingClosedWhileTheMarkerStands(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, TRUE, TRUE, record_epoch, ledger_epoch, TRUE)
    \/ (phase = "Active") /\ \E item_revision \in 0..2 : \E claimed_at_utc_ms \in 0..2 : \E lease_expires_at_utc_ms \in 0..2 : \E now_utc_ms \in 0..2 : \E claim_held_elsewhere \in BOOLEAN : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : ClassifyWeighingOwedWhileTheMarkerStands(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, TRUE, TRUE, record_epoch, ledger_epoch, TRUE)
    \/ (phase = "Active") /\ \E expected_revision \in {revision} : \E projected_item_revision \in 0..2 : \E item_revision \in 0..2 : \E offered_starts \in 0..2 : \E claimed_at_utc_ms \in 0..2 : \E lease_expires_at_utc_ms \in 0..2 : \E now_utc_ms \in 0..2 : \E claim_held_elsewhere \in BOOLEAN : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : \E exchange_depth \in 0..2 : TurnStartWhileTheMarkerStands(expected_revision, projected_item_revision, item_revision, offered_starts, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, TRUE, TRUE, record_epoch, ledger_epoch, TRUE, exchange_depth)
    \/ (phase = "Active") /\ \E item_revision \in 0..2 : \E offered_starts \in 0..2 : \E observed_item_revision \in 0..2 : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : \E claimed_at_utc_ms \in 0..2 : \E lease_expires_at_utc_ms \in 0..2 : \E now_utc_ms \in 0..2 : \E claim_held_elsewhere \in BOOLEAN : WithdrawTurnStartRestoringTheMark(item_revision, offered_starts, observed_item_revision, TRUE, record_epoch, ledger_epoch, TRUE, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere)
    \/ (phase = "Active") /\ \E item_revision \in 0..2 : \E offered_starts \in 0..2 : \E observed_item_revision \in 0..2 : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : \E claimed_at_utc_ms \in 0..2 : \E lease_expires_at_utc_ms \in 0..2 : \E now_utc_ms \in 0..2 : \E claim_held_elsewhere \in BOOLEAN : WithdrawTurnStartUnderTheMarker(item_revision, offered_starts, observed_item_revision, TRUE, record_epoch, ledger_epoch, TRUE, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere)
    \/ (phase = "Paused") /\ \E item_revision \in 0..2 : \E offered_starts \in 0..2 : \E observed_item_revision \in 0..2 : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : \E claimed_at_utc_ms \in 0..2 : \E lease_expires_at_utc_ms \in 0..2 : \E now_utc_ms \in 0..2 : \E claim_held_elsewhere \in BOOLEAN : WithdrawTurnStartUnderTheMarkerNotActivePaused(item_revision, offered_starts, observed_item_revision, TRUE, record_epoch, ledger_epoch, TRUE, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere)
    \/ (phase = "Superseded") /\ \E item_revision \in 0..2 : \E offered_starts \in 0..2 : \E observed_item_revision \in 0..2 : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : \E claimed_at_utc_ms \in 0..2 : \E lease_expires_at_utc_ms \in 0..2 : \E now_utc_ms \in 0..2 : \E claim_held_elsewhere \in BOOLEAN : WithdrawTurnStartUnderTheMarkerNotActiveSuperseded(item_revision, offered_starts, observed_item_revision, TRUE, record_epoch, ledger_epoch, TRUE, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere)
    \/ (phase = "Stopped") /\ \E item_revision \in 0..2 : \E offered_starts \in 0..2 : \E observed_item_revision \in 0..2 : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : \E claimed_at_utc_ms \in 0..2 : \E lease_expires_at_utc_ms \in 0..2 : \E now_utc_ms \in 0..2 : \E claim_held_elsewhere \in BOOLEAN : WithdrawTurnStartUnderTheMarkerNotActiveStopped(item_revision, offered_starts, observed_item_revision, TRUE, record_epoch, ledger_epoch, TRUE, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere)
    \/ (phase = "Active") /\ \E item_revision \in 0..2 : \E offered_starts \in 0..2 : \E observed_item_revision \in 0..2 : \E terminal \in AttentionRunTerminalValues : \E stage_attempts \in 0..2 : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : \E claimed_at_utc_ms \in 0..2 : \E lease_expires_at_utc_ms \in 0..2 : \E now_utc_ms \in 0..2 : \E claim_held_elsewhere \in BOOLEAN : TurnEndedNeverStagedRestoringTheMark(item_revision, offered_starts, observed_item_revision, terminal, stage_attempts, TRUE, TRUE, record_epoch, ledger_epoch, TRUE, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere)
    \/ (phase = "Active") /\ \E item_revision \in 0..2 : \E offered_starts \in 0..2 : \E observed_item_revision \in 0..2 : \E terminal \in AttentionRunTerminalValues : \E stage_attempts \in 0..2 : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : \E claimed_at_utc_ms \in 0..2 : \E lease_expires_at_utc_ms \in 0..2 : \E now_utc_ms \in 0..2 : \E claim_held_elsewhere \in BOOLEAN : TurnEndedNeverStagedUnderTheMarker(item_revision, offered_starts, observed_item_revision, terminal, stage_attempts, TRUE, TRUE, record_epoch, ledger_epoch, TRUE, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere)
    \/ (phase = "Active") /\ \E item_revision \in 0..2 : \E offered_starts \in 0..2 : \E observed_item_revision \in 0..2 : \E terminal \in AttentionRunTerminalValues : \E stage_attempts \in 0..2 : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : \E claimed_at_utc_ms \in 0..2 : \E lease_expires_at_utc_ms \in 0..2 : \E now_utc_ms \in 0..2 : \E claim_held_elsewhere \in BOOLEAN : TurnEndedIncompleteOverItsOwnMark(item_revision, offered_starts, observed_item_revision, terminal, stage_attempts, TRUE, TRUE, record_epoch, ledger_epoch, TRUE, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere)
    \/ (phase = "Active") /\ \E expected_revision \in {revision} : \E item_revision \in 0..2 : \E fenced_item_revision \in 0..2 : \E offered_starts \in 0..2 : \E grant \in AttentionReconciliationGrantValues : \E scope \in AttentionReconciliationScopeValues : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : ReconcileAcknowledgingIncompleteEndKeepingAnothersMarkActive(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, TRUE, record_epoch, ledger_epoch, TRUE, TRUE)
    \/ (phase = "Paused") /\ \E expected_revision \in {revision} : \E item_revision \in 0..2 : \E fenced_item_revision \in 0..2 : \E offered_starts \in 0..2 : \E grant \in AttentionReconciliationGrantValues : \E scope \in AttentionReconciliationScopeValues : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : ReconcileAcknowledgingIncompleteEndKeepingAnothersMarkPaused(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, TRUE, record_epoch, ledger_epoch, TRUE, TRUE)
    \/ (phase = "Superseded") /\ \E expected_revision \in {revision} : \E item_revision \in 0..2 : \E fenced_item_revision \in 0..2 : \E offered_starts \in 0..2 : \E grant \in AttentionReconciliationGrantValues : \E scope \in AttentionReconciliationScopeValues : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : ReconcileAcknowledgingIncompleteEndKeepingAnothersMarkSuperseded(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, TRUE, record_epoch, ledger_epoch, TRUE, TRUE)
    \/ (phase = "Stopped") /\ \E expected_revision \in {revision} : \E item_revision \in 0..2 : \E fenced_item_revision \in 0..2 : \E offered_starts \in 0..2 : \E grant \in AttentionReconciliationGrantValues : \E scope \in AttentionReconciliationScopeValues : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : ReconcileAcknowledgingIncompleteEndKeepingAnothersMarkStopped(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, TRUE, record_epoch, ledger_epoch, TRUE, TRUE)
    \/ (phase = "Active") /\ \E expected_revision \in {revision} : \E item_revision \in 0..2 : \E fenced_item_revision \in 0..2 : \E offered_starts \in 0..2 : \E grant \in AttentionReconciliationGrantValues : \E scope \in AttentionReconciliationScopeValues : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : AcknowledgeIncompleteEndKeepingAnothersMarkActive(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, TRUE, record_epoch, ledger_epoch, TRUE, TRUE)
    \/ (phase = "Paused") /\ \E expected_revision \in {revision} : \E item_revision \in 0..2 : \E fenced_item_revision \in 0..2 : \E offered_starts \in 0..2 : \E grant \in AttentionReconciliationGrantValues : \E scope \in AttentionReconciliationScopeValues : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : AcknowledgeIncompleteEndKeepingAnothersMarkPaused(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, TRUE, record_epoch, ledger_epoch, TRUE, TRUE)
    \/ (phase = "Superseded") /\ \E expected_revision \in {revision} : \E item_revision \in 0..2 : \E fenced_item_revision \in 0..2 : \E offered_starts \in 0..2 : \E grant \in AttentionReconciliationGrantValues : \E scope \in AttentionReconciliationScopeValues : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : AcknowledgeIncompleteEndKeepingAnothersMarkSuperseded(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, TRUE, record_epoch, ledger_epoch, TRUE, TRUE)
    \/ (phase = "Stopped") /\ \E expected_revision \in {revision} : \E item_revision \in 0..2 : \E fenced_item_revision \in 0..2 : \E offered_starts \in 0..2 : \E grant \in AttentionReconciliationGrantValues : \E scope \in AttentionReconciliationScopeValues : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : AcknowledgeIncompleteEndKeepingAnothersMarkStopped(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, TRUE, record_epoch, ledger_epoch, TRUE, TRUE)
    \/ (phase = "Active") /\ \E expected_revision \in {revision} : \E item_revision \in 0..2 : \E fenced_item_revision \in 0..2 : \E offered_starts \in 0..2 : \E grant \in AttentionReconciliationGrantValues : \E scope \in AttentionReconciliationScopeValues : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : AcknowledgeIncompleteEndAwaitsTheLaterStartActive(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, TRUE, record_epoch, ledger_epoch, TRUE, TRUE)
    \/ (phase = "Paused") /\ \E expected_revision \in {revision} : \E item_revision \in 0..2 : \E fenced_item_revision \in 0..2 : \E offered_starts \in 0..2 : \E grant \in AttentionReconciliationGrantValues : \E scope \in AttentionReconciliationScopeValues : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : AcknowledgeIncompleteEndAwaitsTheLaterStartPaused(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, TRUE, record_epoch, ledger_epoch, TRUE, TRUE)
    \/ (phase = "Superseded") /\ \E expected_revision \in {revision} : \E item_revision \in 0..2 : \E fenced_item_revision \in 0..2 : \E offered_starts \in 0..2 : \E grant \in AttentionReconciliationGrantValues : \E scope \in AttentionReconciliationScopeValues : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : AcknowledgeIncompleteEndAwaitsTheLaterStartSuperseded(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, TRUE, record_epoch, ledger_epoch, TRUE, TRUE)
    \/ (phase = "Stopped") /\ \E expected_revision \in {revision} : \E item_revision \in 0..2 : \E fenced_item_revision \in 0..2 : \E offered_starts \in 0..2 : \E grant \in AttentionReconciliationGrantValues : \E scope \in AttentionReconciliationScopeValues : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : AcknowledgeIncompleteEndAwaitsTheLaterStartStopped(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, TRUE, record_epoch, ledger_epoch, TRUE, TRUE)
    \/ (phase = "Active") /\ \E expected_revision \in {revision} : \E item_revision \in 0..2 : \E written_item_revision \in 0..2 : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : WeighPursuerWriteStartedActive(expected_revision, item_revision, written_item_revision, record_epoch, ledger_epoch, TRUE)
    \/ (phase = "Paused") /\ \E expected_revision \in {revision} : \E item_revision \in 0..2 : \E written_item_revision \in 0..2 : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : WeighPursuerWriteStartedPaused(expected_revision, item_revision, written_item_revision, record_epoch, ledger_epoch, TRUE)
    \/ (phase = "Active") /\ \E item_revision \in 0..2 : \E offered_starts \in 0..2 : \E observed_item_revision \in 0..2 : \E weighed_through_item_revision \in 0..2 : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : TurnCompletedOverItsOwnWritesActive(item_revision, offered_starts, observed_item_revision, weighed_through_item_revision, TRUE, record_epoch, ledger_epoch, TRUE)
    \/ (phase = "Paused") /\ \E item_revision \in 0..2 : \E offered_starts \in 0..2 : \E observed_item_revision \in 0..2 : \E weighed_through_item_revision \in 0..2 : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : TurnCompletedOverItsOwnWritesPaused(item_revision, offered_starts, observed_item_revision, weighed_through_item_revision, TRUE, record_epoch, ledger_epoch, TRUE)
    \/ (phase = "Superseded") /\ \E item_revision \in 0..2 : \E offered_starts \in 0..2 : \E observed_item_revision \in 0..2 : \E weighed_through_item_revision \in 0..2 : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : TurnCompletedOverItsOwnWritesSuperseded(item_revision, offered_starts, observed_item_revision, weighed_through_item_revision, TRUE, record_epoch, ledger_epoch, TRUE)
    \/ (phase = "Stopped") /\ \E item_revision \in 0..2 : \E offered_starts \in 0..2 : \E observed_item_revision \in 0..2 : \E weighed_through_item_revision \in 0..2 : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : TurnCompletedOverItsOwnWritesStopped(item_revision, offered_starts, observed_item_revision, weighed_through_item_revision, TRUE, record_epoch, ledger_epoch, TRUE)
    \/ (phase = "Active") /\ \E item_revision \in 0..2 : \E offered_starts \in 0..2 : \E observed_item_revision \in 0..2 : \E weighed_through_item_revision \in 0..2 : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : TurnCompletedOverItsOwnWritesKeepingAnothersMarkActive(item_revision, offered_starts, observed_item_revision, weighed_through_item_revision, TRUE, record_epoch, ledger_epoch, TRUE)
    \/ (phase = "Paused") /\ \E item_revision \in 0..2 : \E offered_starts \in 0..2 : \E observed_item_revision \in 0..2 : \E weighed_through_item_revision \in 0..2 : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : TurnCompletedOverItsOwnWritesKeepingAnothersMarkPaused(item_revision, offered_starts, observed_item_revision, weighed_through_item_revision, TRUE, record_epoch, ledger_epoch, TRUE)
    \/ (phase = "Superseded") /\ \E item_revision \in 0..2 : \E offered_starts \in 0..2 : \E observed_item_revision \in 0..2 : \E weighed_through_item_revision \in 0..2 : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : TurnCompletedOverItsOwnWritesKeepingAnothersMarkSuperseded(item_revision, offered_starts, observed_item_revision, weighed_through_item_revision, TRUE, record_epoch, ledger_epoch, TRUE)
    \/ (phase = "Stopped") /\ \E item_revision \in 0..2 : \E offered_starts \in 0..2 : \E observed_item_revision \in 0..2 : \E weighed_through_item_revision \in 0..2 : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : TurnCompletedOverItsOwnWritesKeepingAnothersMarkStopped(item_revision, offered_starts, observed_item_revision, weighed_through_item_revision, TRUE, record_epoch, ledger_epoch, TRUE)
    \/ (phase = "Paused") /\ \E expected_revision \in {revision} : \E item_revision \in 0..2 : \E claimed_at_utc_ms \in 0..2 : \E lease_expires_at_utc_ms \in 0..2 : \E now_utc_ms \in 0..2 : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : \E written_by \in AttentionWriteAttributionValues : MarkAnothersWriteWhileStartedPaused(expected_revision, item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, record_epoch, ledger_epoch, TRUE, written_by, FALSE)
    \/ (phase = "Paused") /\ \E expected_revision \in {revision} : \E item_revision \in 0..2 : \E claimed_at_utc_ms \in 0..2 : \E lease_expires_at_utc_ms \in 0..2 : \E now_utc_ms \in 0..2 : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : \E written_by \in AttentionWriteAttributionValues : MarkAnothersWriteAfterIncompleteEndPaused(expected_revision, item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, record_epoch, ledger_epoch, TRUE, written_by, FALSE)
    \/ (phase = "Paused") /\ \E expected_revision \in {revision} : \E item_revision \in 0..2 : \E claimed_at_utc_ms \in 0..2 : \E lease_expires_at_utc_ms \in 0..2 : \E now_utc_ms \in 0..2 : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : \E written_by \in AttentionWriteAttributionValues : MarkAnothersWriteWhileTheMarkerStandsPaused(expected_revision, item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, record_epoch, ledger_epoch, TRUE, written_by, FALSE)
    \/ TerminalStutter

live_has_no_terminal_time == (IF ((phase # "Active") /\ (phase # "Paused")) THEN TRUE ELSE (terminal_at_utc_ms = None))
paused_has_pause_state == (IF (phase = "Paused") THEN TRUE ELSE (paused_until_utc_ms = None))
superseded_records_successor == (IF (phase # "Superseded") THEN TRUE ELSE (superseded_by_binding_key # None))
unrecorded_carries_no_revision == (IF ((weighing_record # "NoRecord") /\ (weighing_record # "NeverWeighed") /\ (weighing_record # "Unresolved")) THEN TRUE ELSE (weighed_item_revision = 0))
unrecorded_is_unbound == (IF ((weighing_record # "NoRecord") /\ (weighing_record # "Unresolved")) THEN TRUE ELSE ((bound_claimed_at_utc_ms = 0) /\ (weighing_starts = 0)))
no_start_counted_means_no_start_claim == (IF (weighing_starts # 0) THEN TRUE ELSE (started_claimed_at_utc_ms = 0))
incomplete_end_names_a_counted_start == (incomplete_end_starts <= weighing_starts)
ended_incomplete_carries_its_marker == (IF (weighing_record # "EndedIncomplete") THEN TRUE ELSE (incomplete_end_starts # 0))
anothers_write_is_marked_only_past_a_start == (IF (marked_item_revision = 0) THEN TRUE ELSE (IF ((weighing_record = "Started") /\ (IF (marked_item_revision > weighed_item_revision) THEN TRUE ELSE (started_over_record # "NoRecord"))) THEN TRUE ELSE ((marked_item_revision > weighed_item_revision) /\ (IF (weighing_record = "EndedIncomplete") THEN TRUE ELSE (IF (weighing_record = "Baselined") THEN TRUE ELSE (weighing_record = "Weighed"))))))
only_a_start_under_the_marker_remembers_what_it_was_made_over == (IF ((started_over_record = "NoRecord") /\ (started_over_item_revision = 0)) THEN TRUE ELSE ((weighing_record = "Started") /\ (incomplete_end_starts # 0)))
a_start_under_the_marker_remembers_what_it_was_made_over == (IF (weighing_record # "Started") THEN TRUE ELSE (IF (incomplete_end_starts = 0) THEN TRUE ELSE (started_over_record # "NoRecord")))
own_writes_are_recorded_only_past_a_standing_start == (IF (own_writes_through_item_revision = 0) THEN TRUE ELSE ((weighing_record = "Started") /\ (own_writes_through_item_revision > weighed_item_revision)))
anothers_mark_past_a_start_is_past_the_turns_own_writes == (IF (own_writes_through_item_revision = 0) THEN TRUE ELSE (IF (marked_item_revision <= weighed_item_revision) THEN TRUE ELSE (marked_item_revision > own_writes_through_item_revision)))

CiStateConstraint == /\ model_step_count <= 6
DeepStateConstraint == /\ model_step_count <= 8

Spec == Init /\ [][Next]_vars

THEOREM Spec => []live_has_no_terminal_time
THEOREM Spec => []paused_has_pause_state
THEOREM Spec => []superseded_records_successor
THEOREM Spec => []unrecorded_carries_no_revision
THEOREM Spec => []unrecorded_is_unbound
THEOREM Spec => []no_start_counted_means_no_start_claim
THEOREM Spec => []incomplete_end_names_a_counted_start
THEOREM Spec => []ended_incomplete_carries_its_marker
THEOREM Spec => []anothers_write_is_marked_only_past_a_start
THEOREM Spec => []only_a_start_under_the_marker_remembers_what_it_was_made_over
THEOREM Spec => []a_start_under_the_marker_remembers_what_it_was_made_over
THEOREM Spec => []own_writes_are_recorded_only_past_a_standing_start
THEOREM Spec => []anothers_mark_past_a_start_is_past_the_turns_own_writes

=============================================================================
