---- MODULE model ----
EXTENDS TLC, Naturals, Sequences, FiniteSets

\* Generated semantic machine model for WorkAttentionLifecycleMachine.

CONSTANTS AttentionAttemptVerdictValues, AttentionBindingCreatorValues, AttentionDelegatedAuthorityValues, AttentionHandoverDeduplicationValues, AttentionReconciliationGrantValues, AttentionReconciliationScopeValues, AttentionRunTerminalValues, AttentionWeighingOriginValues, AttentionWeighingRecordValues, AttentionWeighingVerdictValues, AttentionWriteAttributionValues, BooleanValues, NatValues, WorkAttentionBindingKeyValues, WorkAttentionModeValues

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

VARIABLES phase, model_step_count, revision, paused_until_utc_ms, superseded_by_binding_key, terminal_at_utc_ms, weighing_record, weighed_item_revision, bound_claimed_at_utc_ms, weighing_starts, started_claimed_at_utc_ms, incomplete_end_starts, marked_item_revision

vars == << phase, model_step_count, revision, paused_until_utc_ms, superseded_by_binding_key, terminal_at_utc_ms, weighing_record, weighed_item_revision, bound_claimed_at_utc_ms, weighing_starts, started_claimed_at_utc_ms, incomplete_end_starts, marked_item_revision >>

attention_replaced_turn_owed(replaced_record, replaced_weighed_item_revision, item_revision) == (IF (replaced_record = "NeverWeighed") THEN TRUE ELSE ((IF (replaced_record = "Baselined") THEN TRUE ELSE (replaced_record = "Weighed")) /\ (replaced_weighed_item_revision < item_revision)))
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

TerminalStutter ==
    /\ phase = "Superseded" \/ phase = "Stopped"
    /\ UNCHANGED vars

\* Named UNCHANGED frames. One definition per distinct frame; every action
\* that leaves those variables unchanged references the definition by name.
UnchangedFrame_05b745b344c2d5be == UNCHANGED << revision, paused_until_utc_ms, superseded_by_binding_key, terminal_at_utc_ms, weighed_item_revision, bound_claimed_at_utc_ms, weighing_starts, started_claimed_at_utc_ms, marked_item_revision >>
UnchangedFrame_0a8cf94dd4ed702a == UNCHANGED << weighing_record, weighed_item_revision, bound_claimed_at_utc_ms, weighing_starts, started_claimed_at_utc_ms, incomplete_end_starts, marked_item_revision >>
UnchangedFrame_0c697508a29b4db2 == UNCHANGED << revision, paused_until_utc_ms, superseded_by_binding_key, terminal_at_utc_ms, weighing_record, weighed_item_revision, bound_claimed_at_utc_ms, weighing_starts, started_claimed_at_utc_ms, marked_item_revision >>
UnchangedFrame_1411458a46379a94 == UNCHANGED << revision, paused_until_utc_ms, superseded_by_binding_key, terminal_at_utc_ms, weighing_record, weighed_item_revision, bound_claimed_at_utc_ms, weighing_starts, started_claimed_at_utc_ms, incomplete_end_starts, marked_item_revision >>
UnchangedFrame_2895e6348eb26c92 == UNCHANGED << revision, paused_until_utc_ms, superseded_by_binding_key, terminal_at_utc_ms, weighing_record, weighed_item_revision, weighing_starts, started_claimed_at_utc_ms, incomplete_end_starts, marked_item_revision >>
UnchangedFrame_5aa5742c1ec280cd == UNCHANGED << revision, paused_until_utc_ms, superseded_by_binding_key, terminal_at_utc_ms, weighing_starts, started_claimed_at_utc_ms, incomplete_end_starts, marked_item_revision >>
UnchangedFrame_715695a3550d4416 == UNCHANGED << revision, paused_until_utc_ms, superseded_by_binding_key, terminal_at_utc_ms, weighing_record, weighed_item_revision, bound_claimed_at_utc_ms, weighing_starts, started_claimed_at_utc_ms, incomplete_end_starts >>
UnchangedFrame_799ea96a7569ffd0 == UNCHANGED << revision, paused_until_utc_ms, superseded_by_binding_key, terminal_at_utc_ms, weighed_item_revision, bound_claimed_at_utc_ms, weighing_starts, started_claimed_at_utc_ms, incomplete_end_starts, marked_item_revision >>
UnchangedFrame_9398de72123106c1 == UNCHANGED << revision, paused_until_utc_ms, superseded_by_binding_key, terminal_at_utc_ms, bound_claimed_at_utc_ms, weighing_starts, started_claimed_at_utc_ms, incomplete_end_starts, marked_item_revision >>
UnchangedFrame_9a42bac4e251eaa8 == UNCHANGED << revision, paused_until_utc_ms, superseded_by_binding_key, terminal_at_utc_ms, bound_claimed_at_utc_ms, incomplete_end_starts, marked_item_revision >>
UnchangedFrame_ad9f6bdbe04a3f55 == UNCHANGED << revision, paused_until_utc_ms, superseded_by_binding_key, terminal_at_utc_ms, weighing_record, bound_claimed_at_utc_ms, weighing_starts, started_claimed_at_utc_ms, incomplete_end_starts, marked_item_revision >>
UnchangedFrame_cdace9fd410b4fe6 == UNCHANGED << superseded_by_binding_key, terminal_at_utc_ms, weighing_record, weighed_item_revision, bound_claimed_at_utc_ms, weighing_starts, started_claimed_at_utc_ms, incomplete_end_starts, marked_item_revision >>
UnchangedFrame_dc18488faa21fb23 == UNCHANGED << revision, paused_until_utc_ms, superseded_by_binding_key, terminal_at_utc_ms, bound_claimed_at_utc_ms, weighing_starts, started_claimed_at_utc_ms >>
UnchangedFrame_ea045dc0c762e9fb == UNCHANGED << revision, paused_until_utc_ms, superseded_by_binding_key, terminal_at_utc_ms, bound_claimed_at_utc_ms, weighing_starts, started_claimed_at_utc_ms, incomplete_end_starts >>
UnchangedFrame_ed9c00cb7889068c == UNCHANGED << superseded_by_binding_key, weighing_record, weighed_item_revision, bound_claimed_at_utc_ms, weighing_starts, started_claimed_at_utc_ms, incomplete_end_starts, marked_item_revision >>
UnchangedFrame_f3376575f2cd69c2 == UNCHANGED << revision, paused_until_utc_ms, superseded_by_binding_key, terminal_at_utc_ms, bound_claimed_at_utc_ms, incomplete_end_starts >>

PauseActive(expected_revision, until_utc_ms) ==
    /\ phase = "Active"
    /\ (revision = expected_revision)
    /\ phase' = "Paused"
    /\ model_step_count' = model_step_count + 1
    /\ revision' = (revision) + 1
    /\ paused_until_utc_ms' = until_utc_ms
    /\ UnchangedFrame_cdace9fd410b4fe6


PausePaused(expected_revision, until_utc_ms) ==
    /\ phase = "Paused"
    /\ (revision = expected_revision)
    /\ phase' = "Paused"
    /\ model_step_count' = model_step_count + 1
    /\ revision' = (revision) + 1
    /\ paused_until_utc_ms' = until_utc_ms
    /\ UnchangedFrame_cdace9fd410b4fe6


ResumePaused(expected_revision) ==
    /\ phase = "Paused"
    /\ (revision = expected_revision)
    /\ phase' = "Active"
    /\ model_step_count' = model_step_count + 1
    /\ revision' = (revision) + 1
    /\ paused_until_utc_ms' = None
    /\ UnchangedFrame_cdace9fd410b4fe6


SupersedeActive(expected_revision, arg_superseded_by_binding_key, at_utc_ms) ==
    /\ phase = "Active"
    /\ (revision = expected_revision)
    /\ phase' = "Superseded"
    /\ model_step_count' = model_step_count + 1
    /\ revision' = (revision) + 1
    /\ paused_until_utc_ms' = None
    /\ superseded_by_binding_key' = Some(arg_superseded_by_binding_key)
    /\ terminal_at_utc_ms' = Some(at_utc_ms)
    /\ UnchangedFrame_0a8cf94dd4ed702a


SupersedePaused(expected_revision, arg_superseded_by_binding_key, at_utc_ms) ==
    /\ phase = "Paused"
    /\ (revision = expected_revision)
    /\ phase' = "Superseded"
    /\ model_step_count' = model_step_count + 1
    /\ revision' = (revision) + 1
    /\ paused_until_utc_ms' = None
    /\ superseded_by_binding_key' = Some(arg_superseded_by_binding_key)
    /\ terminal_at_utc_ms' = Some(at_utc_ms)
    /\ UnchangedFrame_0a8cf94dd4ed702a


StopActive(expected_revision, at_utc_ms) ==
    /\ phase = "Active"
    /\ (revision = expected_revision)
    /\ phase' = "Stopped"
    /\ model_step_count' = model_step_count + 1
    /\ revision' = (revision) + 1
    /\ paused_until_utc_ms' = None
    /\ terminal_at_utc_ms' = Some(at_utc_ms)
    /\ UnchangedFrame_ed9c00cb7889068c


StopPaused(expected_revision, at_utc_ms) ==
    /\ phase = "Paused"
    /\ (revision = expected_revision)
    /\ phase' = "Stopped"
    /\ model_step_count' = model_step_count + 1
    /\ revision' = (revision) + 1
    /\ paused_until_utc_ms' = None
    /\ terminal_at_utc_ms' = Some(at_utc_ms)
    /\ UnchangedFrame_ed9c00cb7889068c


ClassifyEligibilityActive(now_utc_ms) ==
    /\ phase = "Active"
    /\ phase' = "Active"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_1411458a46379a94


ClassifyEligibilityPausedElapsed(now_utc_ms) ==
    /\ phase = "Paused"
    /\ ((paused_until_utc_ms # None) /\ ((IF "value" \in DOMAIN paused_until_utc_ms THEN paused_until_utc_ms["value"] ELSE None) <= now_utc_ms))
    /\ phase' = "Paused"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_1411458a46379a94


ClassifyEligibilityPausedPending(now_utc_ms) ==
    /\ phase = "Paused"
    /\ (IF (paused_until_utc_ms = None) THEN TRUE ELSE ((IF "value" \in DOMAIN paused_until_utc_ms THEN paused_until_utc_ms["value"] ELSE None) > now_utc_ms))
    /\ phase' = "Paused"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_1411458a46379a94


ClassifyEligibilitySuperseded(now_utc_ms) ==
    /\ phase = "Superseded"
    /\ phase' = "Superseded"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_1411458a46379a94


ClassifyEligibilityStopped(now_utc_ms) ==
    /\ phase = "Stopped"
    /\ phase' = "Stopped"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_1411458a46379a94


ClassifyAuthorityActive(mode, delegated_authority) ==
    /\ phase = "Active"
    /\ phase' = "Active"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_1411458a46379a94


ClassifyAuthorityPaused(mode, delegated_authority) ==
    /\ phase = "Paused"
    /\ phase' = "Paused"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_1411458a46379a94


ClassifyAuthoritySuperseded(mode, delegated_authority) ==
    /\ phase = "Superseded"
    /\ phase' = "Superseded"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_1411458a46379a94


ClassifyAuthorityStopped(mode, delegated_authority) ==
    /\ phase = "Stopped"
    /\ phase' = "Stopped"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_1411458a46379a94


ClassifyWeighingOptedOut(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding) ==
    /\ phase = "Active"
    /\ (turn_starts_enabled = FALSE)
    /\ phase' = "Active"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_1411458a46379a94


ClassifyWeighingContinuityNotCarried(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding) ==
    /\ phase = "Active"
    /\ (turn_starts_enabled = TRUE)
    /\ (continuity_carried = FALSE)
    /\ phase' = "Active"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_1411458a46379a94


ClassifyWeighingNoRecord(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding) ==
    /\ phase = "Active"
    /\ (turn_starts_enabled = TRUE)
    /\ (continuity_carried = TRUE)
    /\ (weighing_record = "NoRecord")
    /\ phase' = "Active"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_1411458a46379a94


ClassifyWeighingUntrusted(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding) ==
    /\ phase = "Active"
    /\ (turn_starts_enabled = TRUE)
    /\ (continuity_carried = TRUE)
    /\ (weighing_record # "NoRecord")
    /\ (IF (record_epoch # ledger_epoch) THEN TRUE ELSE (IF (record_names_binding = FALSE) THEN TRUE ELSE (item_revision < weighed_item_revision)))
    /\ phase' = "Active"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_1411458a46379a94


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
    /\ UnchangedFrame_1411458a46379a94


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
    /\ UnchangedFrame_1411458a46379a94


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
    /\ UnchangedFrame_1411458a46379a94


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
    /\ UnchangedFrame_1411458a46379a94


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
    /\ UnchangedFrame_1411458a46379a94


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
    /\ UnchangedFrame_1411458a46379a94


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
    /\ phase' = "Active"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_1411458a46379a94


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
    /\ UnchangedFrame_1411458a46379a94


ClassifyWeighingNotActivePaused(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding) ==
    /\ phase = "Paused"
    /\ phase' = "Paused"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_1411458a46379a94


ClassifyWeighingNotActiveSuperseded(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding) ==
    /\ phase = "Superseded"
    /\ phase' = "Superseded"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_1411458a46379a94


ClassifyWeighingNotActiveStopped(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding) ==
    /\ phase = "Stopped"
    /\ phase' = "Stopped"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_1411458a46379a94


ObserveContinuityCarriedActive(witness_names_ledger, witness_epoch, ledger_epoch, witness_starts, ledger_starts, witness_resolutions, ledger_resolutions) ==
    /\ phase = "Active"
    /\ attention_continuity_carried(witness_names_ledger, witness_epoch, ledger_epoch, witness_starts, ledger_starts, witness_resolutions, ledger_resolutions)
    /\ phase' = "Active"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_1411458a46379a94


ObserveContinuityCarriedPaused(witness_names_ledger, witness_epoch, ledger_epoch, witness_starts, ledger_starts, witness_resolutions, ledger_resolutions) ==
    /\ phase = "Paused"
    /\ attention_continuity_carried(witness_names_ledger, witness_epoch, ledger_epoch, witness_starts, ledger_starts, witness_resolutions, ledger_resolutions)
    /\ phase' = "Paused"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_1411458a46379a94


ObserveContinuityCarriedSuperseded(witness_names_ledger, witness_epoch, ledger_epoch, witness_starts, ledger_starts, witness_resolutions, ledger_resolutions) ==
    /\ phase = "Superseded"
    /\ attention_continuity_carried(witness_names_ledger, witness_epoch, ledger_epoch, witness_starts, ledger_starts, witness_resolutions, ledger_resolutions)
    /\ phase' = "Superseded"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_1411458a46379a94


ObserveContinuityCarriedStopped(witness_names_ledger, witness_epoch, ledger_epoch, witness_starts, ledger_starts, witness_resolutions, ledger_resolutions) ==
    /\ phase = "Stopped"
    /\ attention_continuity_carried(witness_names_ledger, witness_epoch, ledger_epoch, witness_starts, ledger_starts, witness_resolutions, ledger_resolutions)
    /\ phase' = "Stopped"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_1411458a46379a94


ObserveContinuityNotCarriedActive(witness_names_ledger, witness_epoch, ledger_epoch, witness_starts, ledger_starts, witness_resolutions, ledger_resolutions) ==
    /\ phase = "Active"
    /\ (attention_continuity_carried(witness_names_ledger, witness_epoch, ledger_epoch, witness_starts, ledger_starts, witness_resolutions, ledger_resolutions) = FALSE)
    /\ phase' = "Active"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_1411458a46379a94


ObserveContinuityNotCarriedPaused(witness_names_ledger, witness_epoch, ledger_epoch, witness_starts, ledger_starts, witness_resolutions, ledger_resolutions) ==
    /\ phase = "Paused"
    /\ (attention_continuity_carried(witness_names_ledger, witness_epoch, ledger_epoch, witness_starts, ledger_starts, witness_resolutions, ledger_resolutions) = FALSE)
    /\ phase' = "Paused"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_1411458a46379a94


ObserveContinuityNotCarriedSuperseded(witness_names_ledger, witness_epoch, ledger_epoch, witness_starts, ledger_starts, witness_resolutions, ledger_resolutions) ==
    /\ phase = "Superseded"
    /\ (attention_continuity_carried(witness_names_ledger, witness_epoch, ledger_epoch, witness_starts, ledger_starts, witness_resolutions, ledger_resolutions) = FALSE)
    /\ phase' = "Superseded"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_1411458a46379a94


ObserveContinuityNotCarriedStopped(witness_names_ledger, witness_epoch, ledger_epoch, witness_starts, ledger_starts, witness_resolutions, ledger_resolutions) ==
    /\ phase = "Stopped"
    /\ (attention_continuity_carried(witness_names_ledger, witness_epoch, ledger_epoch, witness_starts, ledger_starts, witness_resolutions, ledger_resolutions) = FALSE)
    /\ phase' = "Stopped"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_1411458a46379a94


ClassifyAttemptOptedOut(attempt_starts, handover_target_is_recorded, deduplication, item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding) ==
    /\ phase = "Active"
    /\ (turn_starts_enabled = FALSE)
    /\ phase' = "Active"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_1411458a46379a94


ClassifyAttemptContinuityNotCarried(attempt_starts, handover_target_is_recorded, deduplication, item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding) ==
    /\ phase = "Active"
    /\ (turn_starts_enabled = TRUE)
    /\ (continuity_carried = FALSE)
    /\ phase' = "Active"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_1411458a46379a94


ClassifyAttemptUntrusted(attempt_starts, handover_target_is_recorded, deduplication, item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding) ==
    /\ phase = "Active"
    /\ (turn_starts_enabled = TRUE)
    /\ (continuity_carried = TRUE)
    /\ (IF (record_epoch # ledger_epoch) THEN TRUE ELSE (IF (record_names_binding = FALSE) THEN TRUE ELSE (item_revision < weighed_item_revision)))
    /\ phase' = "Active"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_1411458a46379a94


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
    /\ UnchangedFrame_1411458a46379a94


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
    /\ UnchangedFrame_1411458a46379a94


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
    /\ UnchangedFrame_1411458a46379a94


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
    /\ UnchangedFrame_1411458a46379a94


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
    /\ UnchangedFrame_1411458a46379a94


ClassifyAttemptNotActivePaused(attempt_starts, handover_target_is_recorded, deduplication, item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding) ==
    /\ phase = "Paused"
    /\ phase' = "Paused"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_1411458a46379a94


ClassifyAttemptNotActiveSuperseded(attempt_starts, handover_target_is_recorded, deduplication, item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding) ==
    /\ phase = "Superseded"
    /\ phase' = "Superseded"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_1411458a46379a94


ClassifyAttemptNotActiveStopped(attempt_starts, handover_target_is_recorded, deduplication, item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding) ==
    /\ phase = "Stopped"
    /\ phase' = "Stopped"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_1411458a46379a94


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
    /\ UnchangedFrame_9398de72123106c1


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
    /\ UnchangedFrame_799ea96a7569ffd0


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
    /\ UnchangedFrame_799ea96a7569ffd0


InitializeWeighingUnresolved(origin, item_revision, creator, mode, replaced_record, replaced_weighed_item_revision) ==
    /\ phase = "Active"
    /\ (weighing_record = "NoRecord")
    /\ (origin = "EarlierStartUnresolved")
    /\ (item_revision > 0)
    /\ phase' = "Active"
    /\ model_step_count' = model_step_count + 1
    /\ weighing_record' = "Unresolved"
    /\ UnchangedFrame_799ea96a7569ffd0


InitializeWeighingUnresolvedNotActivePaused(origin, item_revision, creator, mode, replaced_record, replaced_weighed_item_revision) ==
    /\ phase = "Paused"
    /\ (weighing_record = "NoRecord")
    /\ (origin = "EarlierStartUnresolved")
    /\ (item_revision > 0)
    /\ phase' = "Paused"
    /\ model_step_count' = model_step_count + 1
    /\ weighing_record' = "Unresolved"
    /\ UnchangedFrame_799ea96a7569ffd0


InitializeWeighingUnresolvedNotActiveSuperseded(origin, item_revision, creator, mode, replaced_record, replaced_weighed_item_revision) ==
    /\ phase = "Superseded"
    /\ (weighing_record = "NoRecord")
    /\ (origin = "EarlierStartUnresolved")
    /\ (item_revision > 0)
    /\ phase' = "Superseded"
    /\ model_step_count' = model_step_count + 1
    /\ weighing_record' = "Unresolved"
    /\ UnchangedFrame_799ea96a7569ffd0


InitializeWeighingUnresolvedNotActiveStopped(origin, item_revision, creator, mode, replaced_record, replaced_weighed_item_revision) ==
    /\ phase = "Stopped"
    /\ (weighing_record = "NoRecord")
    /\ (origin = "EarlierStartUnresolved")
    /\ (item_revision > 0)
    /\ phase' = "Stopped"
    /\ model_step_count' = model_step_count + 1
    /\ weighing_record' = "Unresolved"
    /\ UnchangedFrame_799ea96a7569ffd0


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
    /\ phase' = "Active"
    /\ model_step_count' = model_step_count + 1
    /\ weighing_record' = "NeverWeighed"
    /\ weighed_item_revision' = 0
    /\ bound_claimed_at_utc_ms' = claimed_at_utc_ms
    /\ UnchangedFrame_5aa5742c1ec280cd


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
    /\ phase' = "Active"
    /\ model_step_count' = model_step_count + 1
    /\ weighing_record' = "NeverWeighed"
    /\ weighed_item_revision' = 0
    /\ UnchangedFrame_9398de72123106c1


WeighPursuerWriteBaselinedActive(expected_revision, item_revision, written_item_revision, record_epoch, ledger_epoch, record_names_binding) ==
    /\ phase = "Active"
    /\ (record_epoch = ledger_epoch)
    /\ (record_names_binding = TRUE)
    /\ (revision = expected_revision)
    /\ (weighing_record = "Baselined")
    /\ (written_item_revision <= item_revision)
    /\ (written_item_revision = (weighed_item_revision + 1))
    /\ phase' = "Active"
    /\ model_step_count' = model_step_count + 1
    /\ weighed_item_revision' = written_item_revision
    /\ UnchangedFrame_ad9f6bdbe04a3f55


WeighPursuerWriteBaselinedPaused(expected_revision, item_revision, written_item_revision, record_epoch, ledger_epoch, record_names_binding) ==
    /\ phase = "Paused"
    /\ (record_epoch = ledger_epoch)
    /\ (record_names_binding = TRUE)
    /\ (revision = expected_revision)
    /\ (weighing_record = "Baselined")
    /\ (written_item_revision <= item_revision)
    /\ (written_item_revision = (weighed_item_revision + 1))
    /\ phase' = "Paused"
    /\ model_step_count' = model_step_count + 1
    /\ weighed_item_revision' = written_item_revision
    /\ UnchangedFrame_ad9f6bdbe04a3f55


WeighPursuerWriteWeighedActive(expected_revision, item_revision, written_item_revision, record_epoch, ledger_epoch, record_names_binding) ==
    /\ phase = "Active"
    /\ (record_epoch = ledger_epoch)
    /\ (record_names_binding = TRUE)
    /\ (revision = expected_revision)
    /\ (weighing_record = "Weighed")
    /\ (written_item_revision <= item_revision)
    /\ (written_item_revision = (weighed_item_revision + 1))
    /\ phase' = "Active"
    /\ model_step_count' = model_step_count + 1
    /\ weighed_item_revision' = written_item_revision
    /\ UnchangedFrame_ad9f6bdbe04a3f55


WeighPursuerWriteWeighedPaused(expected_revision, item_revision, written_item_revision, record_epoch, ledger_epoch, record_names_binding) ==
    /\ phase = "Paused"
    /\ (record_epoch = ledger_epoch)
    /\ (record_names_binding = TRUE)
    /\ (revision = expected_revision)
    /\ (weighing_record = "Weighed")
    /\ (written_item_revision <= item_revision)
    /\ (written_item_revision = (weighed_item_revision + 1))
    /\ phase' = "Paused"
    /\ model_step_count' = model_step_count + 1
    /\ weighed_item_revision' = written_item_revision
    /\ UnchangedFrame_ad9f6bdbe04a3f55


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
    /\ UnchangedFrame_2895e6348eb26c92


TurnStartFirst(expected_revision, projected_item_revision, item_revision, offered_starts, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding) ==
    /\ phase = "Active"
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
    /\ phase' = "Active"
    /\ model_step_count' = model_step_count + 1
    /\ weighing_record' = "Started"
    /\ weighed_item_revision' = item_revision
    /\ weighing_starts' = (weighing_starts) + 1
    /\ started_claimed_at_utc_ms' = bound_claimed_at_utc_ms
    /\ UnchangedFrame_9a42bac4e251eaa8


TurnCompletedActive(item_revision, offered_starts, observed_item_revision, weighed_through_item_revision, continuity_carried, record_epoch, ledger_epoch, record_names_binding) ==
    /\ phase = "Active"
    /\ (continuity_carried = TRUE)
    /\ (record_epoch = ledger_epoch)
    /\ (record_names_binding = TRUE)
    /\ (weighed_item_revision <= observed_item_revision)
    /\ (weighing_record = "Started")
    /\ (weighed_item_revision = item_revision)
    /\ (weighing_starts = (offered_starts + 1))
    /\ (weighed_through_item_revision >= item_revision)
    /\ (weighed_through_item_revision <= observed_item_revision)
    /\ phase' = "Active"
    /\ model_step_count' = model_step_count + 1
    /\ weighing_record' = "Weighed"
    /\ weighed_item_revision' = weighed_through_item_revision
    /\ marked_item_revision' = 0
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
    /\ (weighed_through_item_revision >= item_revision)
    /\ (weighed_through_item_revision <= observed_item_revision)
    /\ phase' = "Paused"
    /\ model_step_count' = model_step_count + 1
    /\ weighing_record' = "Weighed"
    /\ weighed_item_revision' = weighed_through_item_revision
    /\ marked_item_revision' = 0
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
    /\ (weighed_through_item_revision >= item_revision)
    /\ (weighed_through_item_revision <= observed_item_revision)
    /\ phase' = "Superseded"
    /\ model_step_count' = model_step_count + 1
    /\ weighing_record' = "Weighed"
    /\ weighed_item_revision' = weighed_through_item_revision
    /\ marked_item_revision' = 0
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
    /\ (weighed_through_item_revision >= item_revision)
    /\ (weighed_through_item_revision <= observed_item_revision)
    /\ phase' = "Stopped"
    /\ model_step_count' = model_step_count + 1
    /\ weighing_record' = "Weighed"
    /\ weighed_item_revision' = weighed_through_item_revision
    /\ marked_item_revision' = 0
    /\ UnchangedFrame_ea045dc0c762e9fb


WithdrawTurnStartActive(item_revision, offered_starts, observed_item_revision, continuity_carried, record_epoch, ledger_epoch, record_names_binding) ==
    /\ phase = "Active"
    /\ (continuity_carried = TRUE)
    /\ (record_epoch = ledger_epoch)
    /\ (record_names_binding = TRUE)
    /\ (weighed_item_revision <= observed_item_revision)
    /\ (weighing_record = "Started")
    /\ (weighed_item_revision = item_revision)
    /\ (weighing_starts = (offered_starts + 1))
    /\ phase' = "Active"
    /\ model_step_count' = model_step_count + 1
    /\ weighing_record' = "NeverWeighed"
    /\ weighed_item_revision' = 0
    /\ marked_item_revision' = 0
    /\ UnchangedFrame_ea045dc0c762e9fb


WithdrawTurnStartPaused(item_revision, offered_starts, observed_item_revision, continuity_carried, record_epoch, ledger_epoch, record_names_binding) ==
    /\ phase = "Paused"
    /\ (continuity_carried = TRUE)
    /\ (record_epoch = ledger_epoch)
    /\ (record_names_binding = TRUE)
    /\ (weighed_item_revision <= observed_item_revision)
    /\ (weighing_record = "Started")
    /\ (weighed_item_revision = item_revision)
    /\ (weighing_starts = (offered_starts + 1))
    /\ phase' = "Paused"
    /\ model_step_count' = model_step_count + 1
    /\ weighing_record' = "NeverWeighed"
    /\ weighed_item_revision' = 0
    /\ marked_item_revision' = 0
    /\ UnchangedFrame_ea045dc0c762e9fb


WithdrawTurnStartSuperseded(item_revision, offered_starts, observed_item_revision, continuity_carried, record_epoch, ledger_epoch, record_names_binding) ==
    /\ phase = "Superseded"
    /\ (continuity_carried = TRUE)
    /\ (record_epoch = ledger_epoch)
    /\ (record_names_binding = TRUE)
    /\ (weighed_item_revision <= observed_item_revision)
    /\ (weighing_record = "Started")
    /\ (weighed_item_revision = item_revision)
    /\ (weighing_starts = (offered_starts + 1))
    /\ phase' = "Superseded"
    /\ model_step_count' = model_step_count + 1
    /\ weighing_record' = "NeverWeighed"
    /\ weighed_item_revision' = 0
    /\ marked_item_revision' = 0
    /\ UnchangedFrame_ea045dc0c762e9fb


WithdrawTurnStartStopped(item_revision, offered_starts, observed_item_revision, continuity_carried, record_epoch, ledger_epoch, record_names_binding) ==
    /\ phase = "Stopped"
    /\ (continuity_carried = TRUE)
    /\ (record_epoch = ledger_epoch)
    /\ (record_names_binding = TRUE)
    /\ (weighed_item_revision <= observed_item_revision)
    /\ (weighing_record = "Started")
    /\ (weighed_item_revision = item_revision)
    /\ (weighing_starts = (offered_starts + 1))
    /\ phase' = "Stopped"
    /\ model_step_count' = model_step_count + 1
    /\ weighing_record' = "NeverWeighed"
    /\ weighed_item_revision' = 0
    /\ marked_item_revision' = 0
    /\ UnchangedFrame_ea045dc0c762e9fb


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
    /\ UnchangedFrame_ea045dc0c762e9fb


TurnEndedIncomplete(item_revision, offered_starts, observed_item_revision, terminal, stage_attempts, receipt_names_the_start, continuity_carried, record_epoch, ledger_epoch, record_names_binding) ==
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
    /\ phase' = "Active"
    /\ model_step_count' = model_step_count + 1
    /\ weighing_record' = "EndedIncomplete"
    /\ incomplete_end_starts' = weighing_starts
    /\ UnchangedFrame_05b745b344c2d5be


TurnEndedNeverStaged(item_revision, offered_starts, observed_item_revision, terminal, stage_attempts, receipt_names_the_start, continuity_carried, record_epoch, ledger_epoch, record_names_binding) ==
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
    /\ phase' = "Active"
    /\ model_step_count' = model_step_count + 1
    /\ weighing_record' = "NeverWeighed"
    /\ weighed_item_revision' = 0
    /\ marked_item_revision' = 0
    /\ UnchangedFrame_ea045dc0c762e9fb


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
    /\ phase' = "Active"
    /\ model_step_count' = model_step_count + 1
    /\ marked_item_revision' = item_revision
    /\ UnchangedFrame_715695a3550d4416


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
    /\ UnchangedFrame_715695a3550d4416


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
    /\ UnchangedFrame_1411458a46379a94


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
    /\ UnchangedFrame_1411458a46379a94


TurnStartAfterIncompleteEnd(expected_revision, projected_item_revision, item_revision, offered_starts, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch, record_names_binding) ==
    /\ phase = "Active"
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
    /\ marked_item_revision' = 0
    /\ UnchangedFrame_f3376575f2cd69c2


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
    /\ UnchangedFrame_1411458a46379a94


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
    /\ phase' = "Active"
    /\ model_step_count' = model_step_count + 1
    /\ weighing_record' = "Baselined"
    /\ weighed_item_revision' = item_revision
    /\ incomplete_end_starts' = 0
    /\ marked_item_revision' = 0
    /\ UnchangedFrame_dc18488faa21fb23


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
    /\ phase' = "Paused"
    /\ model_step_count' = model_step_count + 1
    /\ weighing_record' = "Baselined"
    /\ weighed_item_revision' = item_revision
    /\ incomplete_end_starts' = 0
    /\ marked_item_revision' = 0
    /\ UnchangedFrame_dc18488faa21fb23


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
    /\ phase' = "Superseded"
    /\ model_step_count' = model_step_count + 1
    /\ weighing_record' = "Baselined"
    /\ weighed_item_revision' = item_revision
    /\ incomplete_end_starts' = 0
    /\ marked_item_revision' = 0
    /\ UnchangedFrame_dc18488faa21fb23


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
    /\ phase' = "Stopped"
    /\ model_step_count' = model_step_count + 1
    /\ weighing_record' = "Baselined"
    /\ weighed_item_revision' = item_revision
    /\ incomplete_end_starts' = 0
    /\ marked_item_revision' = 0
    /\ UnchangedFrame_dc18488faa21fb23


AcknowledgeIncompleteEndActive(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end) ==
    /\ phase = "Active"
    /\ (continuity_carried = TRUE)
    /\ (record_epoch = ledger_epoch)
    /\ (record_names_binding = TRUE)
    /\ (weighed_item_revision <= item_revision)
    /\ (revision = expected_revision)
    /\ (weighing_record # "EndedIncomplete")
    /\ (acknowledges_incomplete_end = TRUE)
    /\ (scope = "NamedRecord")
    /\ (grant = "HostOperator")
    /\ (fenced_item_revision = item_revision)
    /\ (item_revision > 0)
    /\ (incomplete_end_starts # 0)
    /\ (incomplete_end_starts = offered_starts)
    /\ phase' = "Active"
    /\ model_step_count' = model_step_count + 1
    /\ incomplete_end_starts' = 0
    /\ UnchangedFrame_0c697508a29b4db2


AcknowledgeIncompleteEndPaused(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end) ==
    /\ phase = "Paused"
    /\ (continuity_carried = TRUE)
    /\ (record_epoch = ledger_epoch)
    /\ (record_names_binding = TRUE)
    /\ (weighed_item_revision <= item_revision)
    /\ (revision = expected_revision)
    /\ (weighing_record # "EndedIncomplete")
    /\ (acknowledges_incomplete_end = TRUE)
    /\ (scope = "NamedRecord")
    /\ (grant = "HostOperator")
    /\ (fenced_item_revision = item_revision)
    /\ (item_revision > 0)
    /\ (incomplete_end_starts # 0)
    /\ (incomplete_end_starts = offered_starts)
    /\ phase' = "Paused"
    /\ model_step_count' = model_step_count + 1
    /\ incomplete_end_starts' = 0
    /\ UnchangedFrame_0c697508a29b4db2


AcknowledgeIncompleteEndSuperseded(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end) ==
    /\ phase = "Superseded"
    /\ (continuity_carried = TRUE)
    /\ (record_epoch = ledger_epoch)
    /\ (record_names_binding = TRUE)
    /\ (weighed_item_revision <= item_revision)
    /\ (revision = expected_revision)
    /\ (weighing_record # "EndedIncomplete")
    /\ (acknowledges_incomplete_end = TRUE)
    /\ (scope = "NamedRecord")
    /\ (grant = "HostOperator")
    /\ (fenced_item_revision = item_revision)
    /\ (item_revision > 0)
    /\ (incomplete_end_starts # 0)
    /\ (incomplete_end_starts = offered_starts)
    /\ phase' = "Superseded"
    /\ model_step_count' = model_step_count + 1
    /\ incomplete_end_starts' = 0
    /\ UnchangedFrame_0c697508a29b4db2


AcknowledgeIncompleteEndStopped(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, continuity_carried, record_epoch, ledger_epoch, record_names_binding, acknowledges_incomplete_end) ==
    /\ phase = "Stopped"
    /\ (continuity_carried = TRUE)
    /\ (record_epoch = ledger_epoch)
    /\ (record_names_binding = TRUE)
    /\ (weighed_item_revision <= item_revision)
    /\ (revision = expected_revision)
    /\ (weighing_record # "EndedIncomplete")
    /\ (acknowledges_incomplete_end = TRUE)
    /\ (scope = "NamedRecord")
    /\ (grant = "HostOperator")
    /\ (fenced_item_revision = item_revision)
    /\ (item_revision > 0)
    /\ (incomplete_end_starts # 0)
    /\ (incomplete_end_starts = offered_starts)
    /\ phase' = "Stopped"
    /\ model_step_count' = model_step_count + 1
    /\ incomplete_end_starts' = 0
    /\ UnchangedFrame_0c697508a29b4db2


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
    \/ (phase = "Active") /\ \E witness_names_ledger \in BOOLEAN : \E witness_epoch \in 0..2 : \E ledger_epoch \in 0..2 : \E witness_starts \in 0..2 : \E ledger_starts \in 0..2 : \E witness_resolutions \in 0..2 : \E ledger_resolutions \in 0..2 : ObserveContinuityCarriedActive(witness_names_ledger, witness_epoch, ledger_epoch, witness_starts, ledger_starts, witness_resolutions, ledger_resolutions)
    \/ (phase = "Paused") /\ \E witness_names_ledger \in BOOLEAN : \E witness_epoch \in 0..2 : \E ledger_epoch \in 0..2 : \E witness_starts \in 0..2 : \E ledger_starts \in 0..2 : \E witness_resolutions \in 0..2 : \E ledger_resolutions \in 0..2 : ObserveContinuityCarriedPaused(witness_names_ledger, witness_epoch, ledger_epoch, witness_starts, ledger_starts, witness_resolutions, ledger_resolutions)
    \/ (phase = "Superseded") /\ \E witness_names_ledger \in BOOLEAN : \E witness_epoch \in 0..2 : \E ledger_epoch \in 0..2 : \E witness_starts \in 0..2 : \E ledger_starts \in 0..2 : \E witness_resolutions \in 0..2 : \E ledger_resolutions \in 0..2 : ObserveContinuityCarriedSuperseded(witness_names_ledger, witness_epoch, ledger_epoch, witness_starts, ledger_starts, witness_resolutions, ledger_resolutions)
    \/ (phase = "Stopped") /\ \E witness_names_ledger \in BOOLEAN : \E witness_epoch \in 0..2 : \E ledger_epoch \in 0..2 : \E witness_starts \in 0..2 : \E ledger_starts \in 0..2 : \E witness_resolutions \in 0..2 : \E ledger_resolutions \in 0..2 : ObserveContinuityCarriedStopped(witness_names_ledger, witness_epoch, ledger_epoch, witness_starts, ledger_starts, witness_resolutions, ledger_resolutions)
    \/ (phase = "Active") /\ \E witness_names_ledger \in BOOLEAN : \E witness_epoch \in 0..2 : \E ledger_epoch \in 0..2 : \E witness_starts \in 0..2 : \E ledger_starts \in 0..2 : \E witness_resolutions \in 0..2 : \E ledger_resolutions \in 0..2 : ObserveContinuityNotCarriedActive(witness_names_ledger, witness_epoch, ledger_epoch, witness_starts, ledger_starts, witness_resolutions, ledger_resolutions)
    \/ (phase = "Paused") /\ \E witness_names_ledger \in BOOLEAN : \E witness_epoch \in 0..2 : \E ledger_epoch \in 0..2 : \E witness_starts \in 0..2 : \E ledger_starts \in 0..2 : \E witness_resolutions \in 0..2 : \E ledger_resolutions \in 0..2 : ObserveContinuityNotCarriedPaused(witness_names_ledger, witness_epoch, ledger_epoch, witness_starts, ledger_starts, witness_resolutions, ledger_resolutions)
    \/ (phase = "Superseded") /\ \E witness_names_ledger \in BOOLEAN : \E witness_epoch \in 0..2 : \E ledger_epoch \in 0..2 : \E witness_starts \in 0..2 : \E ledger_starts \in 0..2 : \E witness_resolutions \in 0..2 : \E ledger_resolutions \in 0..2 : ObserveContinuityNotCarriedSuperseded(witness_names_ledger, witness_epoch, ledger_epoch, witness_starts, ledger_starts, witness_resolutions, ledger_resolutions)
    \/ (phase = "Stopped") /\ \E witness_names_ledger \in BOOLEAN : \E witness_epoch \in 0..2 : \E ledger_epoch \in 0..2 : \E witness_starts \in 0..2 : \E ledger_starts \in 0..2 : \E witness_resolutions \in 0..2 : \E ledger_resolutions \in 0..2 : ObserveContinuityNotCarriedStopped(witness_names_ledger, witness_epoch, ledger_epoch, witness_starts, ledger_starts, witness_resolutions, ledger_resolutions)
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
    \/ (phase = "Active") /\ \E expected_revision \in {revision} : \E item_revision \in 0..2 : \E claimed_at_utc_ms \in 0..2 : \E lease_expires_at_utc_ms \in 0..2 : \E now_utc_ms \in 0..2 : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : \E written_by \in AttentionWriteAttributionValues : \E writer_is_the_bindings_target \in BOOLEAN : MarkUnweighedClaimed(expected_revision, item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, record_epoch, ledger_epoch, TRUE, written_by, writer_is_the_bindings_target)
    \/ (phase = "Active") /\ \E expected_revision \in {revision} : \E item_revision \in 0..2 : \E claimed_at_utc_ms \in 0..2 : \E lease_expires_at_utc_ms \in 0..2 : \E now_utc_ms \in 0..2 : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : \E written_by \in AttentionWriteAttributionValues : \E writer_is_the_bindings_target \in BOOLEAN : MarkUnweighedUnclaimed(expected_revision, item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, record_epoch, ledger_epoch, TRUE, written_by, writer_is_the_bindings_target)
    \/ (phase = "Active") /\ \E expected_revision \in {revision} : \E item_revision \in 0..2 : \E written_item_revision \in 0..2 : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : WeighPursuerWriteBaselinedActive(expected_revision, item_revision, written_item_revision, record_epoch, ledger_epoch, TRUE)
    \/ (phase = "Paused") /\ \E expected_revision \in {revision} : \E item_revision \in 0..2 : \E written_item_revision \in 0..2 : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : WeighPursuerWriteBaselinedPaused(expected_revision, item_revision, written_item_revision, record_epoch, ledger_epoch, TRUE)
    \/ (phase = "Active") /\ \E expected_revision \in {revision} : \E item_revision \in 0..2 : \E written_item_revision \in 0..2 : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : WeighPursuerWriteWeighedActive(expected_revision, item_revision, written_item_revision, record_epoch, ledger_epoch, TRUE)
    \/ (phase = "Paused") /\ \E expected_revision \in {revision} : \E item_revision \in 0..2 : \E written_item_revision \in 0..2 : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : WeighPursuerWriteWeighedPaused(expected_revision, item_revision, written_item_revision, record_epoch, ledger_epoch, TRUE)
    \/ (phase = "Active") /\ \E item_revision \in 0..2 : \E claimed_at_utc_ms \in 0..2 : \E lease_expires_at_utc_ms \in 0..2 : \E now_utc_ms \in 0..2 : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : BindClaimActive(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, TRUE, record_epoch, ledger_epoch, TRUE)
    \/ (phase = "Active") /\ \E expected_revision \in {revision} : \E projected_item_revision \in 0..2 : \E item_revision \in 0..2 : \E offered_starts \in 0..2 : \E claimed_at_utc_ms \in 0..2 : \E lease_expires_at_utc_ms \in 0..2 : \E now_utc_ms \in 0..2 : \E claim_held_elsewhere \in BOOLEAN : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : TurnStartFirst(expected_revision, projected_item_revision, item_revision, offered_starts, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, TRUE, TRUE, record_epoch, ledger_epoch, TRUE)
    \/ (phase = "Active") /\ \E item_revision \in 0..2 : \E offered_starts \in 0..2 : \E observed_item_revision \in 0..2 : \E weighed_through_item_revision \in 0..2 : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : TurnCompletedActive(item_revision, offered_starts, observed_item_revision, weighed_through_item_revision, TRUE, record_epoch, ledger_epoch, TRUE)
    \/ (phase = "Paused") /\ \E item_revision \in 0..2 : \E offered_starts \in 0..2 : \E observed_item_revision \in 0..2 : \E weighed_through_item_revision \in 0..2 : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : TurnCompletedPaused(item_revision, offered_starts, observed_item_revision, weighed_through_item_revision, TRUE, record_epoch, ledger_epoch, TRUE)
    \/ (phase = "Superseded") /\ \E item_revision \in 0..2 : \E offered_starts \in 0..2 : \E observed_item_revision \in 0..2 : \E weighed_through_item_revision \in 0..2 : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : TurnCompletedSuperseded(item_revision, offered_starts, observed_item_revision, weighed_through_item_revision, TRUE, record_epoch, ledger_epoch, TRUE)
    \/ (phase = "Stopped") /\ \E item_revision \in 0..2 : \E offered_starts \in 0..2 : \E observed_item_revision \in 0..2 : \E weighed_through_item_revision \in 0..2 : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : TurnCompletedStopped(item_revision, offered_starts, observed_item_revision, weighed_through_item_revision, TRUE, record_epoch, ledger_epoch, TRUE)
    \/ (phase = "Active") /\ \E item_revision \in 0..2 : \E offered_starts \in 0..2 : \E observed_item_revision \in 0..2 : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : WithdrawTurnStartActive(item_revision, offered_starts, observed_item_revision, TRUE, record_epoch, ledger_epoch, TRUE)
    \/ (phase = "Paused") /\ \E item_revision \in 0..2 : \E offered_starts \in 0..2 : \E observed_item_revision \in 0..2 : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : WithdrawTurnStartPaused(item_revision, offered_starts, observed_item_revision, TRUE, record_epoch, ledger_epoch, TRUE)
    \/ (phase = "Superseded") /\ \E item_revision \in 0..2 : \E offered_starts \in 0..2 : \E observed_item_revision \in 0..2 : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : WithdrawTurnStartSuperseded(item_revision, offered_starts, observed_item_revision, TRUE, record_epoch, ledger_epoch, TRUE)
    \/ (phase = "Stopped") /\ \E item_revision \in 0..2 : \E offered_starts \in 0..2 : \E observed_item_revision \in 0..2 : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : WithdrawTurnStartStopped(item_revision, offered_starts, observed_item_revision, TRUE, record_epoch, ledger_epoch, TRUE)
    \/ (phase = "Active") /\ \E expected_revision \in {revision} : \E item_revision \in 0..2 : \E fenced_item_revision \in 0..2 : \E offered_starts \in 0..2 : \E grant \in AttentionReconciliationGrantValues : \E scope \in AttentionReconciliationScopeValues : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : ReconcileWeighingActive(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, TRUE, record_epoch, ledger_epoch, TRUE, FALSE)
    \/ (phase = "Paused") /\ \E expected_revision \in {revision} : \E item_revision \in 0..2 : \E fenced_item_revision \in 0..2 : \E offered_starts \in 0..2 : \E grant \in AttentionReconciliationGrantValues : \E scope \in AttentionReconciliationScopeValues : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : ReconcileWeighingPaused(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, TRUE, record_epoch, ledger_epoch, TRUE, FALSE)
    \/ (phase = "Superseded") /\ \E expected_revision \in {revision} : \E item_revision \in 0..2 : \E fenced_item_revision \in 0..2 : \E offered_starts \in 0..2 : \E grant \in AttentionReconciliationGrantValues : \E scope \in AttentionReconciliationScopeValues : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : ReconcileWeighingSuperseded(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, TRUE, record_epoch, ledger_epoch, TRUE, FALSE)
    \/ (phase = "Stopped") /\ \E expected_revision \in {revision} : \E item_revision \in 0..2 : \E fenced_item_revision \in 0..2 : \E offered_starts \in 0..2 : \E grant \in AttentionReconciliationGrantValues : \E scope \in AttentionReconciliationScopeValues : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : ReconcileWeighingStopped(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, TRUE, record_epoch, ledger_epoch, TRUE, FALSE)
    \/ (phase = "Active") /\ \E item_revision \in 0..2 : \E offered_starts \in 0..2 : \E observed_item_revision \in 0..2 : \E terminal \in AttentionRunTerminalValues : \E stage_attempts \in 0..2 : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : TurnEndedIncomplete(item_revision, offered_starts, observed_item_revision, terminal, stage_attempts, TRUE, TRUE, record_epoch, ledger_epoch, TRUE)
    \/ (phase = "Active") /\ \E item_revision \in 0..2 : \E offered_starts \in 0..2 : \E observed_item_revision \in 0..2 : \E terminal \in AttentionRunTerminalValues : \E stage_attempts \in 0..2 : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : TurnEndedNeverStaged(item_revision, offered_starts, observed_item_revision, terminal, stage_attempts, TRUE, TRUE, record_epoch, ledger_epoch, TRUE)
    \/ (phase = "Active") /\ \E expected_revision \in {revision} : \E item_revision \in 0..2 : \E claimed_at_utc_ms \in 0..2 : \E lease_expires_at_utc_ms \in 0..2 : \E now_utc_ms \in 0..2 : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : \E written_by \in AttentionWriteAttributionValues : MarkAnothersWriteWhileStarted(expected_revision, item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, record_epoch, ledger_epoch, TRUE, written_by, FALSE)
    \/ (phase = "Active") /\ \E expected_revision \in {revision} : \E item_revision \in 0..2 : \E claimed_at_utc_ms \in 0..2 : \E lease_expires_at_utc_ms \in 0..2 : \E now_utc_ms \in 0..2 : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : \E written_by \in AttentionWriteAttributionValues : MarkAnothersWriteAfterIncompleteEnd(expected_revision, item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, record_epoch, ledger_epoch, TRUE, written_by, FALSE)
    \/ (phase = "Active") /\ \E item_revision \in 0..2 : \E claimed_at_utc_ms \in 0..2 : \E lease_expires_at_utc_ms \in 0..2 : \E now_utc_ms \in 0..2 : \E claim_held_elsewhere \in BOOLEAN : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : ClassifyWeighingEndedIncomplete(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, TRUE, TRUE, record_epoch, ledger_epoch, TRUE)
    \/ (phase = "Active") /\ \E item_revision \in 0..2 : \E claimed_at_utc_ms \in 0..2 : \E lease_expires_at_utc_ms \in 0..2 : \E now_utc_ms \in 0..2 : \E claim_held_elsewhere \in BOOLEAN : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : ClassifyWeighingOwedAfterIncompleteEnd(item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, TRUE, TRUE, record_epoch, ledger_epoch, TRUE)
    \/ (phase = "Active") /\ \E expected_revision \in {revision} : \E projected_item_revision \in 0..2 : \E item_revision \in 0..2 : \E offered_starts \in 0..2 : \E claimed_at_utc_ms \in 0..2 : \E lease_expires_at_utc_ms \in 0..2 : \E now_utc_ms \in 0..2 : \E claim_held_elsewhere \in BOOLEAN : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : TurnStartAfterIncompleteEnd(expected_revision, projected_item_revision, item_revision, offered_starts, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, TRUE, TRUE, record_epoch, ledger_epoch, TRUE)
    \/ (phase = "Active") /\ \E attempt_starts \in 0..2 : \E handover_target_is_recorded \in BOOLEAN : \E deduplication \in AttentionHandoverDeduplicationValues : \E item_revision \in 0..2 : \E claimed_at_utc_ms \in 0..2 : \E lease_expires_at_utc_ms \in 0..2 : \E now_utc_ms \in 0..2 : \E claim_held_elsewhere \in BOOLEAN : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : ClassifyAttemptEndedIncomplete(attempt_starts, handover_target_is_recorded, deduplication, item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere, TRUE, TRUE, record_epoch, ledger_epoch, TRUE)
    \/ (phase = "Active") /\ \E expected_revision \in {revision} : \E item_revision \in 0..2 : \E fenced_item_revision \in 0..2 : \E offered_starts \in 0..2 : \E grant \in AttentionReconciliationGrantValues : \E scope \in AttentionReconciliationScopeValues : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : ReconcileAcknowledgingIncompleteEndActive(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, TRUE, record_epoch, ledger_epoch, TRUE, TRUE)
    \/ (phase = "Paused") /\ \E expected_revision \in {revision} : \E item_revision \in 0..2 : \E fenced_item_revision \in 0..2 : \E offered_starts \in 0..2 : \E grant \in AttentionReconciliationGrantValues : \E scope \in AttentionReconciliationScopeValues : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : ReconcileAcknowledgingIncompleteEndPaused(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, TRUE, record_epoch, ledger_epoch, TRUE, TRUE)
    \/ (phase = "Superseded") /\ \E expected_revision \in {revision} : \E item_revision \in 0..2 : \E fenced_item_revision \in 0..2 : \E offered_starts \in 0..2 : \E grant \in AttentionReconciliationGrantValues : \E scope \in AttentionReconciliationScopeValues : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : ReconcileAcknowledgingIncompleteEndSuperseded(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, TRUE, record_epoch, ledger_epoch, TRUE, TRUE)
    \/ (phase = "Stopped") /\ \E expected_revision \in {revision} : \E item_revision \in 0..2 : \E fenced_item_revision \in 0..2 : \E offered_starts \in 0..2 : \E grant \in AttentionReconciliationGrantValues : \E scope \in AttentionReconciliationScopeValues : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : ReconcileAcknowledgingIncompleteEndStopped(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, TRUE, record_epoch, ledger_epoch, TRUE, TRUE)
    \/ (phase = "Active") /\ \E expected_revision \in {revision} : \E item_revision \in 0..2 : \E fenced_item_revision \in 0..2 : \E offered_starts \in 0..2 : \E grant \in AttentionReconciliationGrantValues : \E scope \in AttentionReconciliationScopeValues : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : AcknowledgeIncompleteEndActive(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, TRUE, record_epoch, ledger_epoch, TRUE, TRUE)
    \/ (phase = "Paused") /\ \E expected_revision \in {revision} : \E item_revision \in 0..2 : \E fenced_item_revision \in 0..2 : \E offered_starts \in 0..2 : \E grant \in AttentionReconciliationGrantValues : \E scope \in AttentionReconciliationScopeValues : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : AcknowledgeIncompleteEndPaused(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, TRUE, record_epoch, ledger_epoch, TRUE, TRUE)
    \/ (phase = "Superseded") /\ \E expected_revision \in {revision} : \E item_revision \in 0..2 : \E fenced_item_revision \in 0..2 : \E offered_starts \in 0..2 : \E grant \in AttentionReconciliationGrantValues : \E scope \in AttentionReconciliationScopeValues : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : AcknowledgeIncompleteEndSuperseded(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, TRUE, record_epoch, ledger_epoch, TRUE, TRUE)
    \/ (phase = "Stopped") /\ \E expected_revision \in {revision} : \E item_revision \in 0..2 : \E fenced_item_revision \in 0..2 : \E offered_starts \in 0..2 : \E grant \in AttentionReconciliationGrantValues : \E scope \in AttentionReconciliationScopeValues : \E record_epoch \in 0..2 : \E ledger_epoch \in 0..2 : AcknowledgeIncompleteEndStopped(expected_revision, item_revision, fenced_item_revision, offered_starts, grant, scope, TRUE, record_epoch, ledger_epoch, TRUE, TRUE)
    \/ TerminalStutter

live_has_no_terminal_time == (IF ((phase # "Active") /\ (phase # "Paused")) THEN TRUE ELSE (terminal_at_utc_ms = None))
paused_has_pause_state == (IF (phase = "Paused") THEN TRUE ELSE (paused_until_utc_ms = None))
superseded_records_successor == (IF (phase # "Superseded") THEN TRUE ELSE (superseded_by_binding_key # None))
unrecorded_carries_no_revision == (IF ((weighing_record # "NoRecord") /\ (weighing_record # "NeverWeighed") /\ (weighing_record # "Unresolved")) THEN TRUE ELSE (weighed_item_revision = 0))
unrecorded_is_unbound == (IF ((weighing_record # "NoRecord") /\ (weighing_record # "Unresolved")) THEN TRUE ELSE ((bound_claimed_at_utc_ms = 0) /\ (weighing_starts = 0)))
no_start_counted_means_no_start_claim == (IF (weighing_starts # 0) THEN TRUE ELSE (started_claimed_at_utc_ms = 0))
incomplete_end_names_a_counted_start == (incomplete_end_starts <= weighing_starts)
ended_incomplete_stands_at_its_own_start == (IF (weighing_record # "EndedIncomplete") THEN TRUE ELSE ((incomplete_end_starts = weighing_starts) /\ (weighing_starts # 0)))
anothers_write_is_marked_only_past_a_start == (IF (marked_item_revision = 0) THEN TRUE ELSE ((IF (weighing_record = "Started") THEN TRUE ELSE (weighing_record = "EndedIncomplete")) /\ (marked_item_revision > weighed_item_revision)))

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
THEOREM Spec => []ended_incomplete_stands_at_its_own_start
THEOREM Spec => []anothers_write_is_marked_only_past_a_start

=============================================================================
